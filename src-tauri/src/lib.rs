//! MikroKas — Tauri Rust core
//!
//! Semua business logic dan akses SQLite berada di sisi Rust.
//! Frontend React memanggil command melalui Tauri IPC.

mod commands;
mod db;
#[cfg(not(target_os = "android"))]
mod host_control;
#[cfg(not(target_os = "android"))]
mod lan_server;
mod lan_client;
// DTO LAN dipakai bersama desktop & Android: deklarasi wajib tanpa cfg agar
// build Android tidak pernah merujuk modul `lan_server` yang khusus desktop.
pub mod lan_types;
mod logger;
mod models;
mod pdf_plugin;
mod qris;

use std::sync::atomic::{AtomicBool, Ordering};

use tauri::Manager;

/// True bila proses ini berjalan dalam mode tray/headless.
///
/// Diisi sekali saat `.setup` dari flag `--headless`/`--tray` atau kolom
/// `app_runtime_config.headless_enabled`. Dipakai `on_window_event` untuk
/// memutuskan apakah `CloseRequested` menutup jendela atau hanya menyembunyikannya.
static TRAY_MODE_ACTIVE: AtomicBool = AtomicBool::new(false);

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Wajib paling awal: reqwest 0.13 (lewat tauri-plugin-updater) memakai
    // `rustls-no-provider` dan panic bila tidak ada provider global. Reqwest 0.12 kita
    // memasangnya sendiri, jadi tanpa ini hasilnya balapan thread dan SIGABRT acak.
    // Err berarti provider sudah terpasang — abaikan.
    let _ = rustls::crypto::ring::default_provider().install_default();

    // Mode headless/tray: `--headless` dengan alias `--tray` (design §4.1).
    let headless_flag = std::env::args()
        .skip(1)
        .any(|arg| arg == "--headless" || arg == "--tray");

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(pdf_plugin::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(move |app| {
            // Fallback jika app_data_dir gagal (misal Android environment blm siap)
            let app_dir = app
                .path()
                .app_data_dir()
                .unwrap_or_else(|_| std::path::PathBuf::from("/tmp/mikrokas"));
            logger::init_logger(app_dir.clone());
            logger::log("APP: setup dimulai");

            // Single-instance: bila Host (TUI/tray/GUI) lain sudah hidup dan
            // control endpoint-nya merespons, minta ia menampilkan jendela lalu
            // keluar SEBELUM menyentuh DB, server, tray, atau control file.
            #[cfg(not(target_os = "android"))]
            if let Some(existing) = host_control::attach_to_existing_instance(&app_dir) {
                logger::log(&format!(
                    "APP: instance lain sudah berjalan (PID {:?}); proses baru keluar",
                    existing.pid
                ));
                app.handle().exit(0);
                return Ok(());
            }

            let conn = db::init_db(app_dir).map_err(anyhow::Error::msg)?;
            let runtime_mode: String = conn
                .query_row(
                    "SELECT mode FROM app_runtime_config WHERE id = 1",
                    [],
                    |row| row.get(0),
                )
                .unwrap_or_else(|_| "standalone".to_string());

            // Mode tray: flag CLI atau pilihan tersimpan dari halaman /jaringan.
            // `db::init_db` di atas sudah memastikan kolomnya ada; guard tetap dipakai
            // agar DB uji/minimal tanpa kolom itu tidak menggagalkan boot.
            let headless_stored: i64 =
                if db::column_exists(&conn, "app_runtime_config", "headless_enabled") {
                    conn.query_row(
                        "SELECT headless_enabled FROM app_runtime_config WHERE id = 1",
                        [],
                        |row| row.get(0),
                    )
                    .unwrap_or(0)
                } else {
                    0
                };
            // Design §4.3: opsi tersimpan hanya berlaku di mode `server` — client PC
            // tidak menjalankan Host, jadi tidak perlu tray. Flag CLI selalu menang
            // agar `mikrokas-host start` bisa memaksa mode headless.
            let tray_mode = resolve_tray_mode(headless_flag, headless_stored, &runtime_mode);
            // Diset sebelum jendela bisa ditutup agar `CloseRequested` langsung konsisten.
            TRAY_MODE_ACTIVE.store(tray_mode, Ordering::Relaxed);

            let auth_state = commands::user_cmd::AuthState(std::sync::Mutex::new(None));
            // R2-N1: Client PC yang restart offline tetap punya AuthState Rust.
            if runtime_mode == "client_pc" {
                commands::lan_server_cmd::restore_cached_lan_session(&conn, &auth_state);
            }

            app.manage(db::DbState(std::sync::Mutex::new(conn)));
            app.manage(auth_state);
            app.manage(lan_client::ws_client::MonitoringWsHandle::default());
            // Worker selalu hidup; tiap tick memeriksa mode & token sebelum menyinkronkan,
            // sehingga pergantian mode ke `client_pc` ikut terlayani tanpa restart.
            lan_client::spawn_offline_sync_worker(app.handle().clone());

            app.manage(commands::update_cmd::UpdateState::default());
            spawn_update_auto_checker(app.handle().clone());

            #[cfg(not(target_os = "android"))]
            {
                app.manage(lan_server::LanServerState::new(app.handle().clone()));
                app.manage(lan_server::LanServerHandle::default());
                // TunnelHandle::drop ikut mematikan cloudflared saat state dilepas;
                // RunEvent::Exit di bawah memastikan hal itu terjadi sebelum proses keluar.
                app.manage(lan_server::tunnel::TunnelHandle::default());
                // Control endpoint lokal (CLI `mikrokas-host`): harus hidup di semua
                // mode desktop, termasuk saat jendela disembunyikan/ditutup di tray.
                match host_control::spawn(app.handle().clone()) {
                    Ok(port) => logger::log(&format!("HOST_CONTROL: aktif di 127.0.0.1:{port}")),
                    Err(e) => logger::log(&format!("HOST_CONTROL: gagal start: {e}")),
                }
                if runtime_mode == "server" {
                    // Baca mode/port/flag setup dalam satu query di bawah mutex DB, lalu
                    // pastikan identitas server terisi SEBELUM lock dilepas.
                    let (port, setup_completed) = {
                        let state = app.state::<db::DbState>();
                        let conn = state.0.lock().map_err(|e| anyhow::Error::msg(e.to_string()))?;
                        let (mode, port, setup_completed): (String, i64, i64) = conn
                            .query_row(
                                "SELECT mode, server_port, setup_completed
                                 FROM app_runtime_config WHERE id = 1",
                                [],
                                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                            )
                            .unwrap_or_else(|_| ("standalone".to_string(), 8080, 0));
                        // Upgrade v4.0.x mode server wajib langsung punya server_instance_id;
                        // kegagalan dicatat, bukan panic, agar app tetap bisa dibuka.
                        if mode == "server" {
                            if let Err(e) = db::ensure_server_instance_id(&conn) {
                                logger::log(&format!(
                                    "LAN_SERVER: gagal menyiapkan server_instance_id: {e}"
                                ));
                            }
                        }
                        (port, setup_completed)
                    };
                    // Auto-start hanya setelah wizard selesai: LAN login & pairing harus
                    // tetap terblokir pada instalasi yang belum menyetel password.
                    if setup_completed == 1 {
                        match lan_server::start_lan_server(app.handle(), port.max(1) as u16) {
                            Ok(actual) => {
                                logger::log(&format!("LAN_SERVER: aktif di port {actual}"))
                            }
                            Err(e) => {
                                logger::log(&format!("LAN_SERVER: gagal start otomatis: {e}"))
                            }
                        }
                    } else {
                        logger::log(
                            "LAN_SERVER: auto-start ditunda sampai setup wizard selesai",
                        );
                    }
                }
            }

            // Mode tray: buat tray icon lebih dulu, lalu sembunyikan jendela utama.
            // Kegagalan tray (mis. desktop tanpa AppIndicator di Linux) dicatat, bukan
            // panic — dan jendela TETAP terlihat: menyembunyikannya tanpa tray membuat
            // proses tanpa jendela dan tanpa cara membukanya kembali.
            #[cfg(not(target_os = "android"))]
            if tray_mode {
                match setup_tray(app.handle()) {
                    Ok(()) => {
                        logger::log("TRAY: aktif (mode headless)");
                        if let Some(window) = app.get_webview_window("main") {
                            if let Err(e) = window.hide() {
                                logger::log(&format!("TRAY: gagal menyembunyikan jendela: {e}"));
                            }
                        }
                    }
                    Err(e) => {
                        logger::log(&format!("TRAY: gagal dibuat: {e}"));
                        // Tanpa tray tidak ada jalan kembali ke jendela; batalkan mode
                        // tray agar `CloseRequested` menutup jendela seperti biasa.
                        TRAY_MODE_ACTIVE.store(false, Ordering::Relaxed);
                    }
                }
            }
            #[cfg(target_os = "android")]
            let _ = tray_mode;

            // Jendela utama dibuat tersembunyi (`visible: false` di tauri.conf.json)
            // agar `--headless` tidak sempat menampilkan GUI sebelum tray siap.
            // Tampilkan di luar mode tray aktif (desktop normal + Android); bila tray
            // gagal dibuat, TRAY_MODE_ACTIVE sudah direset ke false di atas.
            #[cfg(not(target_os = "android"))]
            let show_window = !TRAY_MODE_ACTIVE.load(Ordering::Relaxed);
            #[cfg(target_os = "android")]
            let show_window = true;
            if show_window {
                if let Some(window) = app.get_webview_window("main") {
                    if let Err(e) = window.show() {
                        logger::log(&format!("APP: gagal menampilkan jendela utama: {e}"));
                    }
                }
            }

            // Client yang restart dengan sesi cache tetap tersambung realtime
            // ke Host tanpa menunggu pengguna membuka halaman tertentu.
            if let Err(e) =
                commands::lan_client_cmd::start_client_ws_if_not_running(app.handle())
            {
                logger::log(&format!("LAN_CLIENT: gagal start WS saat boot: {e}"));
            }
            logger::log("APP: setup selesai");
            Ok(())
        })
        // Mode tray: menutup jendela hanya menyembunyikan, proses (dan LAN Server)
        // tetap hidup. Mode normal mempertahankan perilaku lama (tutup = keluar).
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if TRAY_MODE_ACTIVE.load(Ordering::Relaxed) {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            // Profil toko
            commands::toko_cmd::get_toko,
            commands::toko_cmd::save_toko,
            commands::toko_cmd::save_toko_foto,
            commands::toko_cmd::save_toko_logo,
            commands::toko_cmd::clear_toko_logo,
            // Kategori produk
            commands::kategori_cmd::list_kategori,
            commands::kategori_cmd::create_kategori,
            commands::kategori_cmd::update_kategori,
            commands::kategori_cmd::delete_kategori,
            // Produk
            commands::produk_cmd::list_produk,
            commands::produk_cmd::list_produk_kasir,
            commands::produk_cmd::get_produk,
            commands::produk_cmd::create_produk,
            commands::produk_cmd::update_produk,
            commands::produk_cmd::delete_produk,
            commands::produk_cmd::list_produk_low_stock,
            commands::produk_cmd::adjust_stock,
            commands::produk_cmd::list_stock_adjustments,
            commands::produk_cmd::reverse_stock_adjustment,
            commands::produk_cmd::import_produk_csv,
            commands::produk_cmd::import_produk_xlsx,
            commands::produk_cmd::save_produk_foto,
            commands::produk_cmd::delete_produk_foto,
            commands::produk_cmd::get_ringkasan_inventori,
            commands::produk_cmd::list_laporan_inventori,
            // Penjualan / pembelian
            commands::transaksi_cmd::buat_transaksi_penjualan,
            commands::transaksi_cmd::buat_transaksi_pembelian,
            commands::transaksi_cmd::list_transaksi,
            commands::transaksi_cmd::list_laporan_produk_terjual,
            commands::transaksi_cmd::list_laporan_pembelian_detail,
            commands::pin_cmd::set_kasir_pin,
            commands::pin_cmd::verify_kasir_pin,
            commands::pin_cmd::list_kasir_pins,
            commands::pin_cmd::delete_kasir_pin,
            commands::shift_cmd::list_shift,
            commands::shift_cmd::buka_shift,
            commands::shift_cmd::tutup_shift,
            commands::shift_cmd::get_shift_cash_count,
            commands::dashboard_cmd::get_total_retur,
            commands::transaksi_cmd::get_transaksi_detail,
            commands::transaksi_cmd::edit_transaksi_penjualan,
            commands::transaksi_cmd::delete_transaksi_penjualan,
            // Dashboard
            commands::dashboard_cmd::get_ringkasan,
            commands::dashboard_cmd::get_penjualan_harian,
            commands::dashboard_cmd::get_produk_terlaris,
            commands::dashboard_cmd::get_keuntungan_penjualan,
            commands::dashboard_cmd::list_keuntungan_per_transaksi,
            commands::dashboard_cmd::get_transaksi_count,
            commands::dashboard_cmd::get_recent_transactions,
            // Kas manual
            commands::kas_cmd::list_kas,
            commands::kas_cmd::create_kas,
            commands::kas_cmd::delete_kas,
            commands::kas_cmd::get_ringkasan_kas,
            // QRIS dinamis
            commands::qris_cmd::generate_qris_dinamis,
            commands::qris_cmd::list_qris_log,
            commands::qris_cmd::cek_status_qris,
            commands::qris_cmd::konfirmasi_bayar_qris,
            commands::qris_cmd::expire_qris,
            commands::qris_cmd::prune_old_qris_logs,
            // QRIS profile
            commands::qris_profile_cmd::list_qris_profile,
            commands::qris_profile_cmd::save_qris_profile,
            commands::qris_profile_cmd::set_active_qris_profile,
            commands::qris_profile_cmd::delete_qris_profile,
            commands::qris_profile_cmd::get_active_qris_profile,
            // QRIS utility
            commands::qris_util_cmd::validate_qris_string,
            commands::qris_util_cmd::parse_qris,
            commands::qris_util_cmd::generate_qris_with_fee,
            // File operations: simpan & buka file
            commands::file_cmd::simpan_pdf,
            // Debug log
            commands::log_cmd::read_log,
            commands::log_cmd::write_log,
            commands::log_cmd::copy_log_to_downloads,
            // Customer
            commands::customer_cmd::list_customer,
            commands::customer_cmd::create_customer,
            commands::customer_cmd::import_customer_csv,
            commands::customer_cmd::get_laporan_pelanggan,
            commands::customer_cmd::update_customer,
            commands::customer_cmd::delete_customer,
            commands::customer_cmd::get_customer,
            // Pesanan Customer
            commands::pesanan_cmd::list_pesanan_customer,
            commands::pesanan_cmd::create_pesanan_customer,
            commands::pesanan_cmd::get_pesanan_customer,
            commands::pesanan_cmd::update_status_pesanan_customer,
            commands::pesanan_cmd::delete_pesanan_customer,
            // Supplier
            commands::supplier_cmd::list_supplier,
            commands::supplier_cmd::get_supplier,
            commands::supplier_cmd::create_supplier,
            commands::supplier_cmd::update_supplier,
            commands::supplier_cmd::delete_supplier,
            // Catatan Harga Supplier
            commands::harga_supplier_cmd::list_catatan_harga_supplier,
            commands::harga_supplier_cmd::create_catatan_harga_supplier,
            commands::harga_supplier_cmd::delete_catatan_harga_supplier,
            // Hutang/Piutang
            commands::hutang_piutang_cmd::list_hutang_piutang,
            commands::hutang_piutang_cmd::create_hutang_piutang,
            commands::hutang_piutang_cmd::bayar_hutang_piutang,
            commands::hutang_piutang_cmd::delete_hutang_piutang,
            // Cashbox
            commands::cashbox_cmd::list_cashbox,
            commands::cashbox_cmd::create_cashbox,
            commands::cashbox_cmd::mutasi_cashbox,
            commands::cashbox_cmd::list_cashbox_mutasi,
            // Retur penjualan
            commands::transaksi_cmd::retur_penjualan,
            commands::transaksi_cmd::list_retur,
            commands::transaksi_cmd::get_retur_detail,
            commands::transaksi_cmd::update_retur_penjualan,
            // Daftar Penjualan Sales
            commands::transaksi_cmd::list_penjualan_sales,
            commands::transaksi_cmd::summary_penjualan_sales,
            // Backup/Restore
            commands::file_cmd::backup_database,
            commands::file_cmd::backup_database_to,
            commands::file_cmd::export_database_base64,
            commands::file_cmd::restore_database,
            commands::file_cmd::restore_database_base64,
            // Multi User & Role
            commands::user_cmd::create_user,
            commands::user_cmd::login_user,
            commands::user_cmd::get_current_user,
            commands::user_cmd::logout_user,
            commands::user_cmd::list_users,
            commands::user_cmd::deactivate_user,
            commands::user_cmd::reset_password,
            commands::user_cmd::update_user,
            commands::user_cmd::log_user_action,
            // Security questions (lupa password)
            commands::user_cmd::set_security_questions,
            commands::user_cmd::get_security_questions_admin,
            commands::user_cmd::get_security_questions_public,
            commands::user_cmd::verify_security_answers,
            // Transaction numbering
            commands::nomor_cmd::list_nomor_settings,
            commands::nomor_cmd::update_nomor_setting,
            commands::nomor_cmd::generate_nomor,
            // PPN settings
            commands::pajak_cmd::get_pajak_setting,
            commands::pajak_cmd::update_pajak_setting,
            commands::pajak_cmd::hitung_ppn,
            // Phase 2: Master data
            commands::master_cmd::list_master_bank,
            commands::master_cmd::list_master_ekspedisi,
            commands::master_cmd::list_master_merek,
            commands::master_cmd::create_master_bank,
            commands::master_cmd::create_master_ekspedisi,
            commands::master_cmd::create_master_merek,
            // Phase 3: Multi gudang
            commands::gudang_cmd::list_gudang,
            commands::gudang_cmd::create_gudang,
            commands::gudang_cmd::update_gudang,
            commands::gudang_cmd::delete_gudang,
            commands::gudang_cmd::hapus_gudang_permanen,
            commands::gudang_cmd::get_stok_per_gudang,
            commands::gudang_cmd::transfer_stok,
            commands::gudang_cmd::list_transfer_stok,
            // Phase 3: Serial number
            commands::serial_cmd::list_serial,
            commands::serial_cmd::check_serial_number,
            commands::serial_cmd::add_serial,
            commands::serial_cmd::update_serial_status,
            commands::serial_cmd::delete_serial,
            commands::serial_cmd::finalize_serial_transaction,
            // Phase 4-5: Akuntansi double-entry
            commands::akuntansi_cmd::list_coa,
            commands::akuntansi_cmd::create_coa,
            commands::akuntansi_cmd::create_jurnal_manual,
            commands::akuntansi_cmd::get_neraca_saldo,
            commands::akuntansi_cmd::cek_jurnal_tidak_seimbang,
            // Phase 4-5: Sales & komisi
            commands::sales_cmd::list_sales,
            commands::sales_cmd::create_sales,
            commands::sales_cmd::update_sales,
            commands::sales_cmd::delete_sales,
            commands::sales_cmd::list_komisi_terutang,
            commands::sales_cmd::bayar_komisi,
            // Phase 4-5: Point loyalty
            commands::point_cmd::get_point_setting,
            commands::point_cmd::update_point_setting,
            commands::point_cmd::get_saldo_point,
            commands::point_cmd::tukar_point,
            // Phase 4-5: Deposit
            commands::deposit_cmd::get_or_create_deposit,
            commands::deposit_cmd::top_up_deposit,
            commands::deposit_cmd::gunakan_deposit,
            commands::deposit_cmd::list_deposit_log,
            // Phase 4-5: Tukar tambah
            commands::tukar_tambah_cmd::create_tukar_tambah,
            commands::tukar_tambah_cmd::list_tukar_tambah,
            // Phase 4-5: Konsinyasi
            commands::konsinyasi_cmd::create_konsinyasi_masuk,
            commands::konsinyasi_cmd::list_konsinyasi_masuk,
            commands::konsinyasi_cmd::list_konsinyasi_masuk_item,
            commands::konsinyasi_cmd::create_konsinyasi_keluar,
            commands::konsinyasi_cmd::list_konsinyasi_keluar,
            commands::konsinyasi_cmd::list_konsinyasi_keluar_item,
            // Phase 4-5: Perakitan & BOM
            commands::perakitan_cmd::create_bom,
            commands::perakitan_cmd::list_bom,
            commands::perakitan_cmd::proses_perakitan,
            // Phase 4-5: HPP batch FIFO/LIFO
            commands::hpp_cmd::add_stok_batch,
            commands::hpp_cmd::hitung_hpp_fifo,
            commands::hpp_cmd::hitung_hpp_lifo,
            // Phase 4-5: Maintenance
            commands::maintenance_cmd::maintenance_database,
            // Phase 1-2: Printer, display, pricing, export, pengiriman
            commands::printer_cmd::build_struk_text,
            commands::printer_cmd::print_struk,
             commands::hardware_cmd::get_hardware_settings,
             commands::hardware_cmd::set_hardware_settings,
             commands::hardware_cmd::test_print_struk,
             commands::hardware_cmd::list_serial_scanner_ports,
             commands::hardware_cmd::read_serial_barcode,
            commands::printer_cmd::list_printer_candidates,
            commands::customer_display_cmd::get_customer_display_data,
            commands::pricing_cmd::hitung_diskon_bertingkat,
            commands::pricing_cmd::get_harga_jual,
            commands::import_export_cmd::export_produk_csv,
            commands::import_export_cmd::export_customer_csv,
            commands::import_export_cmd::export_supplier_csv,
            commands::pengiriman_cmd::create_pengiriman,
            commands::pengiriman_cmd::update_pengiriman_status,
            commands::pengiriman_cmd::list_pengiriman,
            // Stock opname
            commands::stock_opname_cmd::create_stock_opname,
            commands::stock_opname_cmd::list_stock_opname,
            commands::stock_opname_cmd::get_stock_opname,
            commands::stock_opname_cmd::export_stock_opname_docx,
            // Page header stats (full DB counts, not paginated length)
            commands::stats_cmd::get_produk_stats,
            commands::stats_cmd::get_customer_stats,
            commands::stats_cmd::get_supplier_stats,
            commands::stats_cmd::get_sales_stats,
            commands::stats_cmd::get_gudang_stats,
            commands::stats_cmd::get_transaksi_penjualan_stats,
            commands::stats_cmd::get_pesanan_stats,
            commands::stats_cmd::get_pengiriman_stats,
            commands::stats_cmd::get_stock_opname_stats,
            commands::stats_cmd::get_pembelian_page_stats,
            commands::stats_cmd::get_konsinyasi_stats,
            // Factory reset command (admin only)
            commands::factory_reset_cmd::factory_reset,
            // Mode runtime & LAN Server / QR pairing / perangkat
            commands::lan_server_cmd::get_runtime_config,
            commands::lan_server_cmd::set_runtime_mode,
            commands::lan_server_cmd::get_lan_server_status,
            commands::lan_server_cmd::start_lan_server,
            commands::lan_server_cmd::stop_lan_server,
            commands::lan_server_cmd::generate_pairing_qr,
            commands::lan_server_cmd::list_paired_devices,
            commands::lan_server_cmd::revoke_paired_device,
            commands::lan_server_cmd::regenerate_server_instance_id,
            // Headless/tray: toggle "Jalankan Host di tray" di halaman /jaringan
            commands::lan_server_cmd::set_headless_enabled,
            // Cloudflare Tunnel / akses remote
            commands::lan_server_cmd::ensure_cloudflared_binary,
            commands::lan_server_cmd::start_remote_tunnel,
            commands::lan_server_cmd::stop_remote_tunnel,
            commands::lan_server_cmd::save_remote_access_config,
            commands::lan_server_cmd::apply_firewall_rule,
            // Setup awal (first-run wizard)
            commands::setup_cmd::complete_initial_setup,
            commands::setup_cmd::mark_onboarding_tutorial_completed,
            commands::setup_cmd::dismiss_setup_checklist,
            commands::setup_cmd::reset_client_pc_device_config,
            // Client LAN: koneksi, pairing, login, katalog, transaksi offline, monitoring, WS
            commands::lan_client_cmd::test_and_save_server_connection,
            commands::lan_client_cmd::probe_server_health,
            commands::lan_client_cmd::verify_mobile_pairing_qr,
            commands::lan_client_cmd::verify_mobile_pairing_manual,
            commands::lan_client_cmd::lan_login,
            commands::lan_client_cmd::lan_logout,
            commands::lan_client_cmd::disconnect_lan_server,
            commands::lan_client_cmd::sync_catalog_from_server,
            commands::lan_client_cmd::submit_client_transaction,
            commands::lan_client_cmd::get_offline_queue_status,
            commands::lan_client_cmd::trigger_offline_sync,
            commands::lan_client_cmd::fetch_monitoring_summary,
            commands::lan_client_cmd::fetch_monitoring_top_products,
            commands::lan_client_cmd::fetch_monitoring_transactions,
            commands::lan_client_cmd::fetch_monitoring_transaction_detail,
            commands::lan_client_cmd::fetch_monitoring_low_stock,
            commands::lan_client_cmd::get_public_price_list,
            commands::lan_client_cmd::fetch_client_sales_dashboard,
            commands::lan_client_cmd::fetch_client_sales_riwayat,
            commands::lan_client_cmd::fetch_client_sales_transactions,
            commands::lan_client_cmd::fetch_client_transaction_detail,
            commands::lan_client_cmd::connect_monitoring_ws,
            commands::lan_client_cmd::disconnect_monitoring_ws,
            // Auto update aplikasi & info versi LAN
            commands::update_cmd::get_app_version,
            commands::update_cmd::check_app_update,
            commands::update_cmd::get_update_state,
            commands::update_cmd::install_app_update,
            commands::update_cmd::restart_app,
            commands::update_cmd::get_lan_version_info,
        ])
        .build(tauri::generate_context!())
        .expect("error while building MikroKas");

    // Pastikan cloudflared tidak hidup setelah aplikasi keluar. `TunnelHandle::drop`
    // juga mematikan child sebagai cadangan bila event loop berhenti di jalur lain.
    app.run(|app_handle, event| {
        if let tauri::RunEvent::Exit = event {
            #[cfg(not(target_os = "android"))]
            lan_server::tunnel::stop_tunnel(app_handle);
            #[cfg(target_os = "android")]
            let _ = app_handle;
        }
    });
}

/// Cek update otomatis: tunda 45 detik pertama, lalu ulang tiap 6 jam.
///
/// Crate ini tidak punya runtime Tokio global, jadi pakai thread + runtime
/// sendiri (pola `lan_client::spawn_offline_sync_worker`), bukan
/// `tokio::time::interval` telanjang.
#[cfg(not(target_os = "android"))]
fn spawn_update_auto_checker(app: tauri::AppHandle) {
    std::thread::Builder::new()
        .name("mikrokas-update-check".to_string())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    logger::log(&format!("UPDATE: runtime gagal dibuat: {error}"));
                    return;
                }
            };
            std::thread::sleep(std::time::Duration::from_secs(45));
            loop {
                logger::log("UPDATE: cek otomatis");
                runtime.block_on(commands::update_cmd::run_check(&app, true));
                std::thread::sleep(std::time::Duration::from_secs(6 * 60 * 60));
            }
        })
        .ok();
}

#[cfg(target_os = "android")]
fn spawn_update_auto_checker(_app: tauri::AppHandle) {}

/// Tentukan apakah proses berjalan dalam mode tray/headless (design §4.1 & §4.3).
///
/// Parameters:
/// - `headless_flag`: `--headless`/`--tray` ada di argumen CLI.
/// - `headless_stored`: nilai `app_runtime_config.headless_enabled` (0 = mati).
/// - `runtime_mode`: `app_runtime_config.mode` (`standalone`/`server`/`client_pc`).
///
/// Returns:
/// - `true` bila flag CLI ada, atau opsi tersimpan aktif **dan** mode `server`.
///   Client PC tidak menjalankan Host, jadi toggle tersimpan diabaikan di sana.
///
/// Side effects: tidak ada (murni); dipakai `.setup` dan unit test.
fn resolve_tray_mode(headless_flag: bool, headless_stored: i64, runtime_mode: &str) -> bool {
    headless_flag || (headless_stored != 0 && runtime_mode == "server")
}

/// Tampilkan dan fokuskan jendela utama (dipakai menu & klik ganda tray).
///
/// Side effects: memanggil `show`/`unminimize`/`set_focus` pada jendela `main`;
/// tidak melakukan apa pun bila jendela tidak ada (mis. sudah dihancurkan).
#[cfg(not(target_os = "android"))]
pub(crate) fn show_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Port LAN Server tersimpan untuk menu tray "Mulai Server".
///
/// Returns:
/// - `server_port` dari `app_runtime_config` (minimal 1), fallback 8080 bila
///   DB belum siap atau baris config tidak terbaca.
///
/// Side effects: hanya SELECT; tidak mengubah `server_port`.
#[cfg(not(target_os = "android"))]
fn tray_server_port(app: &tauri::AppHandle) -> u16 {
    let port = app
        .try_state::<db::DbState>()
        .and_then(|state| {
            let conn = state.0.lock().ok()?;
            conn.query_row(
                "SELECT server_port FROM app_runtime_config WHERE id = 1",
                [],
                |row| row.get::<_, i64>(0),
            )
            .ok()
        })
        .unwrap_or(8080);
    port.max(1) as u16
}

/// Mode runtime tersimpan untuk menu tray "Mulai Server".
///
/// Returns:
/// - `mode` dari `app_runtime_config` baris id = 1 (ter-trim lowercase),
///   fallback `"standalone"` bila DB belum siap atau baris tidak terbaca.
///
/// Side effects: hanya SELECT; tidak mengubah state.
#[cfg(not(target_os = "android"))]
fn tray_runtime_mode(app: &tauri::AppHandle) -> String {
    app.try_state::<db::DbState>()
        .and_then(|state| {
            let conn = state.0.lock().ok()?;
            conn.query_row(
                "SELECT mode FROM app_runtime_config WHERE id = 1",
                [],
                |row| row.get::<_, String>(0),
            )
            .ok()
        })
        .map(|mode| mode.trim().to_ascii_lowercase())
        .unwrap_or_else(|| "standalone".to_string())
}

/// Buat tray icon + menu untuk mode headless (design §4.2).
///
/// Parameters:
/// - `app`: handle aplikasi; ikon memakai `default_window_icon()`.
///
/// Returns:
/// - `Ok(())` bila tray terpasang (handle disimpan tabel resource Tauri, jadi
///   aman dilepas di sini).
/// - `Err(tauri::Error)` bila platform menolak pembuatan tray.
///
/// Side effects:
/// - Mendaftarkan tray icon ke system tray.
/// - Menu: tampilkan jendela, mulai/hentikan LAN Server, keluar aplikasi.
#[cfg(not(target_os = "android"))]
fn setup_tray(app: &tauri::AppHandle) -> tauri::Result<()> {
    use tauri::menu::{Menu, MenuItem};
    use tauri::tray::{TrayIconBuilder, TrayIconEvent};

    let show_item =
        MenuItem::with_id(app, "show_window", "Tampilkan MikroKas", true, None::<&str>)?;
    let start_item = MenuItem::with_id(app, "start_server", "Mulai Server", true, None::<&str>)?;
    let stop_item = MenuItem::with_id(app, "stop_server", "Hentikan Server", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit_app", "Keluar", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show_item, &start_item, &stop_item, &quit_item])?;

    let mut builder = TrayIconBuilder::with_id("mikrokas-tray")
        .tooltip("MikroKas")
        .menu(&menu)
        // Klik kiri tidak membuka menu: klik ganda tray menampilkan jendela.
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show_window" => show_main_window(app),
            "start_server" => {
                // Client PC / standalone tidak boleh menjalankan LAN Server.
                let mode = tray_runtime_mode(app);
                if let Err(e) = crate::commands::lan_server_cmd::server_mode_guard(&mode) {
                    logger::log(&format!("LAN_SERVER: tray gagal start: {e}"));
                } else {
                    let port = tray_server_port(app);
                    match crate::lan_server::start_lan_server(app, port) {
                        Ok(actual) => {
                            logger::log(&format!("LAN_SERVER: tray start di port {actual}"))
                        }
                        Err(e) => logger::log(&format!("LAN_SERVER: tray gagal start: {e}")),
                    }
                }
            }
            "stop_server" => {
                let terminated = crate::lan_server::stop_lan_server_thorough(app);
                logger::log(&format!(
                    "LAN_SERVER: dihentikan dari tray{}",
                    if terminated.is_empty() {
                        String::new()
                    } else {
                        format!("; proses dibersihkan: {}", terminated.join(", "))
                    }
                ));
            }
            "quit_app" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            // `DoubleClick` hanya dikirim di Windows; di Linux tray tetap punya menu.
            if let TrayIconEvent::DoubleClick { .. } = event {
                show_main_window(tray.app_handle());
            }
        });

    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }
    builder.build(app)?;
    Ok(())
}

#[cfg(test)]
mod tray_mode_tests {
    use super::resolve_tray_mode;
    use crate::commands::lan_server_cmd::server_mode_guard;

    #[test]
    fn tray_mulai_server_ditolak_di_mode_non_server() {
        // Menu tray "Mulai Server" memakai guard yang sama dengan command.
        assert!(server_mode_guard("server").is_ok());
        assert!(server_mode_guard("client_pc").is_err());
        assert!(server_mode_guard("standalone").is_err());
    }

    /// Flag CLI selalu menang, termasuk di mode non-server.
    #[test]
    fn flag_cli_selalu_mengaktifkan_tray() {
        assert!(resolve_tray_mode(true, 0, "standalone"));
        assert!(resolve_tray_mode(true, 0, "client_pc"));
        assert!(resolve_tray_mode(true, 0, "server"));
    }

    /// Design §4.3: opsi tersimpan hanya berlaku bila mode `server`.
    #[test]
    fn opsi_tersimpan_hanya_berlaku_di_mode_server() {
        assert!(resolve_tray_mode(false, 1, "server"));
        assert!(!resolve_tray_mode(false, 1, "standalone"));
        assert!(!resolve_tray_mode(false, 1, "client_pc"));
        assert!(!resolve_tray_mode(false, 0, "server"));
    }
}

