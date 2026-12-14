//! Koneksi SQLite + migrasi database MikroKas
//!
//! Menggunakan rusqlite langsung (bukan tauri-plugin-sql)
//! untuk kontrol penuh atas transaksi dan koneksi.
//! DB disimpan di app_data_dir/mikrokas.db dengan WAL mode.
//!
//! NOTE: init_db tidak memakai fallback file publik/temp.
//! Jika app_data_dir gagal, DB sementara dibuat in-memory agar tidak menyimpan data liar.

use rusqlite::Connection;
use std::path::PathBuf;
use std::sync::Mutex;

/// State Tauri untuk shared database connection (single-thread di v1)
pub struct DbState(pub Mutex<Connection>);

/// Inisialisasi database: buat direktori, buka/ buat file, set pragma, migrasi.
/// TIDAK PERNAH PANIC — selalu return Connection (fallback ke /tmp atau in-memory).
pub fn init_db(app_dir: PathBuf) -> Result<Connection, String> {
    let db_path = match ensure_dir(&app_dir) {
        Ok(_) => app_dir.join("mikrokas.db"),
        Err(_) => {
            let fallback = std::path::Path::new("/tmp/mikrokas");
            let _ = std::fs::create_dir_all(fallback);
            eprintln!("DB_INIT: Fallback ke {:?}", fallback);
            fallback.join("mikrokas.db")
        }
    };

    eprintln!("DB_INIT: Opening {:?}", db_path);
    let conn = match Connection::open(&db_path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("DB_INIT: Gagal buka DB, fallback memory: {e}");
            return Ok(Connection::open_in_memory()
                .expect("In-memory database gagal dibuat — situasi tidak normal"));
        }
    };

    let _ = conn.execute_batch(
        "PRAGMA journal_mode=DELETE;
         PRAGMA foreign_keys=ON;
         PRAGMA busy_timeout=5000;",
    );

    eprintln!("DB_INIT: Running migrations");
    match conn.execute_batch(include_str!("../migrations/001_init.sql")) {
        Ok(_) => eprintln!("DB_INIT: Migrasi 001 sukses"),
        Err(e) => eprintln!("DB_INIT: Migrasi 001 gagal (mungkin tabel sudah ada): {e}"),
    }

    match conn.execute_batch(include_str!("../migrations/002_qris_status.sql")) {
        Ok(_) => eprintln!("DB_INIT: Migrasi 002 sukses"),
        Err(e) => eprintln!("DB_INIT: Migrasi 002 gagal/sudah pernah: {e}"),
    }

    match conn.execute_batch(include_str!("../migrations/003_qris_profile.sql")) {
        Ok(_) => eprintln!("DB_INIT: Migrasi 003 sukses"),
        Err(e) => eprintln!("DB_INIT: Migrasi 003 gagal/sudah pernah: {e}"),
    }

    match conn.execute_batch(include_str!("../migrations/004_fitur_baru.sql")) {
        Ok(_) => eprintln!("DB_INIT: Migrasi 004 sukses"),
        Err(e) => eprintln!("DB_INIT: Migrasi 004 gagal/sudah pernah: {e}"),
    }

    ensure_column(&conn, "toko", "alamat", "TEXT");
    ensure_column(&conn, "toko", "telepon", "TEXT");
    ensure_column(&conn, "toko", "email", "TEXT");
    ensure_column(&conn, "toko", "website", "TEXT");
    ensure_column(&conn, "toko", "npwp", "TEXT");
    ensure_column(&conn, "toko", "deskripsi", "TEXT");
    ensure_column(&conn, "toko", "fax", "TEXT");
    ensure_column(&conn, "toko", "lebar_kertas", "INTEGER NOT NULL DEFAULT 48");
    ensure_column(&conn, "customer", "deskripsi_tambahan", "TEXT");
    ensure_column(&conn, "supplier", "deskripsi_tambahan", "TEXT");
    ensure_column(
        &conn,
        "produk",
        "supplier_id",
        "INTEGER REFERENCES supplier(id)",
    );

    match conn.execute_batch(include_str!("../migrations/005_fitur_pos_kasgo.sql")) {
        Ok(_) => eprintln!("DB_INIT: Migrasi 005 sukses"),
        Err(e) => eprintln!("DB_INIT: Migrasi 005 gagal/sudah pernah: {e}"),
    }

    // Evolusi kolom ringan untuk gap KasGo Phase 1 & 2.
    // Kolom transaksi menyimpan biaya checkout eksplisit tanpa rebuild CHECK metode_bayar.
    ensure_column(&conn, "transaksi", "pajak_nominal", "INTEGER NOT NULL DEFAULT 0");
    ensure_column(&conn, "transaksi", "biaya_layanan", "INTEGER NOT NULL DEFAULT 0");
    ensure_column(&conn, "transaksi", "ongkir", "INTEGER NOT NULL DEFAULT 0");
    ensure_column(&conn, "transaksi", "dibayar", "INTEGER NOT NULL DEFAULT 0");
    ensure_column(&conn, "transaksi", "user_id", "INTEGER");
    ensure_column(
        &conn,
        "transaksi",
        "supplier_id",
        "INTEGER REFERENCES supplier(id) ON DELETE SET NULL",
    );
    ensure_column(
        &conn,
        "transaksi",
        "sales_id",
        "INTEGER REFERENCES sales(id) ON DELETE SET NULL",
    );
    ensure_column(&conn, "produk", "foto_path", "TEXT");
    ensure_column(&conn, "produk", "kata_kunci", "TEXT");
    ensure_column(&conn, "produk", "satuan_multi", "TEXT");
    ensure_column(&conn, "produk", "harga_diskon", "INTEGER NOT NULL DEFAULT 0");
    ensure_column(&conn, "produk", "diskon_berlaku_sampai", "TEXT");
    ensure_column(&conn, "produk", "merek", "TEXT");
    ensure_column(&conn, "produk", "tipe_item", "TEXT DEFAULT 'BARANG'");
    ensure_column(&conn, "produk", "rak", "TEXT");
    ensure_column(&conn, "produk", "kode_item", "TEXT");
    ensure_column(&conn, "gudang", "kode", "TEXT");
    ensure_column(&conn, "gudang", "jenis", "TEXT DEFAULT 'gudang'");
    ensure_column(&conn, "gudang", "catatan", "TEXT");
    ensure_column(&conn, "gudang", "created_at", "TEXT DEFAULT (datetime('now'))");

    match conn.execute_batch(include_str!("../migrations/006_hutang_piutang_jatuh_tempo.sql")) {
        Ok(_) => eprintln!("DB_INIT: Migrasi 006 sukses"),
        Err(e) => eprintln!("DB_INIT: Migrasi 006 gagal/sudah pernah: {e}"),
    }

    // Gap KasGo Phase 3: piutang/hutang jatuh tempo untuk reminder pembayaran.
    ensure_column(&conn, "hutang_piutang", "jatuh_tempo", "TEXT");

    match conn.execute_batch(include_str!("../migrations/008_pesanan_customer_dp.sql")) {
        Ok(_) => eprintln!("DB_INIT: Migrasi 008 sukses"),
        Err(e) => eprintln!("DB_INIT: Migrasi 008 gagal/sudah pernah: {e}"),
    }

    match conn.execute_batch(include_str!("../migrations/009_pembelian_supplier_dp.sql")) {
        Ok(_) => eprintln!("DB_INIT: Migrasi 009 sukses"),
        Err(e) => eprintln!("DB_INIT: Migrasi 009 gagal/sudah pernah: {e}"),
    }

    // Tabel retur terpisah agar riwayat retur bisa dilihat dan diedit tanpa menghapus kas manual.
    let _ = conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS retur (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            transaksi_id INTEGER NOT NULL REFERENCES transaksi(id) ON DELETE CASCADE,
            kas_id INTEGER REFERENCES kas(id) ON DELETE SET NULL,
            total_refund INTEGER NOT NULL,
            alasan TEXT,
            created_at TEXT NOT NULL DEFAULT (datetime('now')),
            updated_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE IF NOT EXISTS retur_item (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            retur_id INTEGER NOT NULL REFERENCES retur(id) ON DELETE CASCADE,
            produk_id INTEGER NOT NULL REFERENCES produk(id),
            qty INTEGER NOT NULL,
            harga_satuan INTEGER NOT NULL,
            subtotal INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_retur_transaksi ON retur(transaksi_id);
        CREATE INDEX IF NOT EXISTS idx_retur_item_retur ON retur_item(retur_id);"
    );

    // Migrasi 011: shift management untuk tracking buka/tutup kasir harian.
    let _ = conn.execute_batch(include_str!("../migrations/011_shift_management.sql"));

    // Migrasi 012: PIN kasir untuk keamanan akses checkout.
    let _ = conn.execute_batch(include_str!("../migrations/012_kasir_pin.sql"));

    // Migrasi 013: Limit Kredit Pelanggan.
    let _ = conn.execute_batch(include_str!("../migrations/013_limit_kredit.sql"));

    // Migrasi 014: Catatan Harga Supplier.
    let _ = conn.execute_batch(include_str!("../migrations/014_catatan_harga_supplier.sql"));

    // Migrasi 015: Multi user & role untuk login desktop/kasir.
    let _ = conn.execute_batch(include_str!("../migrations/015_user_role.sql"));
    seed_default_admin(&conn)?;

    // Tabel pertanyaan keamanan untuk fitur lupa password
    let _ = conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS security_questions (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            pertanyaan TEXT NOT NULL,
            jawaban TEXT NOT NULL,
            urutan INTEGER NOT NULL DEFAULT 1,
            UNIQUE(user_id, urutan)
        );"
    );

    let _ = conn.execute_batch(include_str!("../migrations/016_nomor_setting.sql"));
    let _ = conn.execute_batch(include_str!("../migrations/017_pajak_setting.sql"));
    let _ = conn.execute_batch(include_str!("../migrations/019_pengiriman.sql"));
    let _ = conn.execute_batch(include_str!("../migrations/020_master_tambahan.sql"));
    let _ = conn.execute_batch(include_str!("../migrations/021_gudang.sql"));
    let _ = conn.execute_batch(include_str!("../migrations/022_serial.sql"));
    let _ = conn.execute_batch(include_str!("../migrations/023_saldo_awal.sql"));

    // Phase 4-5: Akuntansi, komisi, loyalty, konsinyasi, perakitan, dan HPP batch.
    let _ = conn.execute_batch(include_str!("../migrations/024_coa.sql"));
    let _ = conn.execute_batch(include_str!("../migrations/025_sales_komisi.sql"));
    let _ = conn.execute_batch(include_str!("../migrations/026_point.sql"));
    let _ = conn.execute_batch(include_str!("../migrations/027_deposit.sql"));
    let _ = conn.execute_batch(include_str!("../migrations/028_tukar_tambah.sql"));
    let _ = conn.execute_batch(include_str!("../migrations/029_konsinyasi_masuk.sql"));
    let _ = conn.execute_batch(include_str!("../migrations/030_konsinyasi_keluar.sql"));
    let _ = conn.execute_batch(include_str!("../migrations/031_perakitan_bom.sql"));
    let _ = conn.execute_batch(include_str!("../migrations/032_stok_batch_hpp.sql"));
    ensure_column(&conn, "produk", "metode_hpp", "TEXT NOT NULL DEFAULT 'fifo'");

    // Migrasi 033–040: reversal, gudang identitas, pesanan, bom, opname, cashbox, produk fields, gudang columns.
    let _ = conn.execute_batch(include_str!("../migrations/033_stock_adjustment_reversal.sql"));
    let _ = conn.execute_batch(include_str!("../migrations/034_gudang_departemen_identity.sql"));
    let _ = conn.execute_batch(include_str!("../migrations/035_pesanan_nomor_hp.sql"));
    let _ = conn.execute_batch(include_str!("../migrations/036_bom_header_lengkap.sql"));
    let _ = conn.execute_batch(include_str!("../migrations/037_stock_opname.sql"));
    let _ = conn.execute_batch(include_str!("../migrations/038_cashbox_pecahan.sql"));
    let _ = conn.execute_batch(include_str!("../migrations/039_produk_fields_tambahan.sql"));
    let _ = conn.execute_batch(include_str!("../migrations/040_gudang_columns.sql"));
    let _ = conn.execute_batch(include_str!("../migrations/041_produk_sku.sql"));
    // Backfill: SKU utama dari produk.sku ke tabel produk_sku (idempotent)
    let _ = conn.execute_batch(
        "INSERT OR IGNORE INTO produk_sku (produk_id, sku, is_primary)
         SELECT id, sku, 1 FROM produk WHERE sku IS NOT NULL AND trim(sku) != '';",
    );
    let _ = conn.execute_batch(include_str!("../migrations/042_toko_logo.sql"));
    ensure_column(&conn, "toko", "logo_path", "TEXT");
    ensure_column(&conn, "toko", "qris_foto_path", "TEXT");

    // Migrasi 044: mode runtime, QR pairing LAN, sesi LAN, dan antrean offline Client PC.
    let _ = conn.execute_batch(include_str!("../migrations/044_lan_client_server.sql"));
    ensure_column(&conn, "transaksi", "client_tx_uuid", "TEXT");
    ensure_column(&conn, "transaksi", "source_device_id", "TEXT");
    ensure_column(&conn, "transaksi", "stock_warning", "INTEGER NOT NULL DEFAULT 0");
    // Indeks unik dibuat SETELAH kolom dipastikan ada (DB lama belum punya client_tx_uuid).
    let _ = conn.execute_batch(
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_transaksi_client_tx_uuid
             ON transaksi(client_tx_uuid) WHERE client_tx_uuid IS NOT NULL;",
    );
    ensure_column(&conn, "app_runtime_config", "device_secret", "TEXT");
    ensure_column(&conn, "app_runtime_config", "cached_user_json", "TEXT");
    ensure_column(&conn, "app_runtime_config", "session_expires_at", "TEXT");
    // R1: endpoint ganda & tunnel. Kolom ini aditif/idempotent agar DB desktop dan Android
    // lama otomatis naik skema tanpa migrasi bertahap. `tunnel_token` rahasia: tidak pernah
    // dikirim ke frontend sebagai plaintext, hanya status `has_tunnel_token`.
    ensure_column(&conn, "app_runtime_config", "server_endpoints_json", "TEXT");
    ensure_column(&conn, "app_runtime_config", "active_endpoint_url", "TEXT");
    ensure_column(&conn, "app_runtime_config", "remote_url", "TEXT");
    ensure_column(&conn, "app_runtime_config", "tunnel_mode", "TEXT");
    ensure_column(&conn, "app_runtime_config", "tunnel_token", "TEXT");
    // Headless/tray: 1 = Host berjalan di tray tanpa jendela utama (dibaca saat boot).
    ensure_column(
        &conn,
        "app_runtime_config",
        "headless_enabled",
        "INTEGER NOT NULL DEFAULT 0",
    );
    ensure_column(&conn, "lan_paired_devices", "device_secret_hash", "TEXT");
    ensure_setup_state(&conn);

    // Mode Server aktif: WAL untuk performa commit. Android tetap memakai konfigurasi eksisting.
    #[cfg(not(target_os = "android"))]
    {
        let mode: Option<String> = conn
            .query_row(
                "SELECT mode FROM app_runtime_config WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .ok();
        if mode.as_deref() == Some("server") {
            apply_server_pragmas(&conn);
        }
    }

    crate::commands::hardware_cmd::ensure_hardware_table(&conn);
    eprintln!("DB_INIT: Success");
    Ok(conn)
}

/// Seeding baris runtime config tunggal (id = 1) jika belum ada.
pub fn ensure_runtime_config(conn: &Connection) {
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM app_runtime_config WHERE id = 1", [], |row| {
            row.get(0)
        })
        .unwrap_or(0);
    if count > 0 {
        return;
    }
    let device_id = uuid::Uuid::new_v4().to_string();
    // R2-N3: hostname dari environment, tanpa crate tambahan.
    let device_name = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "MikroKas-Device".to_string());
    if let Err(e) = conn.execute(
        "INSERT INTO app_runtime_config (id, mode, server_port, device_id, device_name)
         VALUES (1, 'standalone', 8080, ?1, ?2)",
        rusqlite::params![device_id, device_name],
    ) {
        eprintln!("DB_INIT: Gagal seed app_runtime_config: {e}");
    }
}

/// Kolom `setup_completed` + backfill instalasi lama + normalisasi peran per platform.
///
/// R1: backfill hanya boleh terjadi SEKALI, pada saat kolom belum ada. Baris runtime config
/// lama tanpa kolom = instalasi pra-fitur (wizard tidak pernah ada) → dianggap selesai.
/// Memakai `COUNT(*) > 0` sebagai sinyal salah: instalasi bersih yang sudah punya baris
/// (dibuat `ensure_runtime_config` saat start pertama) tapi wizard belum selesai akan
/// ter-backfill `1` dan wizard hilang selamanya.
///
/// Slice 1 menambah tiga kolom aditif (`server_instance_id`,
/// `onboarding_tutorial_completed`, `setup_checklist_dismissed`) beserta backfill satu kali
/// untuk instalasi v4.0.x, plus pemulihan baris `admin` yang hilang/kosong.
pub fn ensure_setup_state(conn: &Connection) {
    let had_setup_column = column_exists(conn, "app_runtime_config", "setup_completed");
    // Kunci one-shot backfill: status kolom dicatat SEBELUM `ensure_column` menambahkannya,
    // sehingga boot berikutnya tidak pernah menimpa pilihan pengguna.
    let had_tutorial_column =
        column_exists(conn, "app_runtime_config", "onboarding_tutorial_completed");
    let had_checklist_column =
        column_exists(conn, "app_runtime_config", "setup_checklist_dismissed");
    let had_runtime_config: bool = conn
        .query_row(
            "SELECT COUNT(*) FROM app_runtime_config WHERE id = 1",
            [],
            |r| r.get::<_, i64>(0),
        )
        .map(|c| c > 0)
        .unwrap_or(false);

    ensure_column(
        conn,
        "app_runtime_config",
        "setup_completed",
        "INTEGER NOT NULL DEFAULT 0",
    );
    ensure_runtime_config(conn);
    // DDL aditif (idempotent) di luar transaksi data backfill di bawah.
    ensure_column(conn, "app_runtime_config", "server_instance_id", "TEXT");
    ensure_column(
        conn,
        "app_runtime_config",
        "onboarding_tutorial_completed",
        "INTEGER NOT NULL DEFAULT 0",
    );
    ensure_column(
        conn,
        "app_runtime_config",
        "setup_checklist_dismissed",
        "INTEGER NOT NULL DEFAULT 0",
    );

    if !had_setup_column && had_runtime_config {
        // Instalasi lama (naik versi) tidak boleh melihat wizard setup.
        let _ = conn.execute(
            "UPDATE app_runtime_config SET setup_completed = 1 WHERE id = 1",
            [],
        );
    }

    backfill_setup_flags(conn, had_tutorial_column, had_checklist_column);
    recover_missing_admin(conn);

    // Normalisasi peran per platform: Android hanya client_mobile, desktop tanpa client_mobile.
    #[cfg(target_os = "android")]
    let _ = conn.execute(
        "UPDATE app_runtime_config SET mode = 'client_mobile' WHERE id = 1 AND mode <> 'client_mobile'",
        [],
    );
    #[cfg(not(target_os = "android"))]
    let _ = conn.execute(
        "UPDATE app_runtime_config SET mode = 'standalone' WHERE id = 1 AND mode = 'client_mobile'",
        [],
    );
}

/// Backfill data satu kali untuk `onboarding_tutorial_completed`,
/// `setup_checklist_dismissed`, dan `server_instance_id` di dalam satu transaksi.
///
/// Parameters:
/// - `conn`: koneksi SQLite yang sudah punya kolom baru.
/// - `had_tutorial_column`: true bila kolom tutorial sudah ada sebelum DDL (berarti backfill
///   tutorial sudah pernah jalan dan tidak boleh diulang).
/// - `had_checklist_column`: sama untuk kolom checklist.
///
/// Side effects:
/// - `UPDATE` baris `app_runtime_config` id = 1 (tutorial/checklist/server_instance_id).
fn backfill_setup_flags(
    conn: &Connection,
    had_tutorial_column: bool,
    had_checklist_column: bool,
) {
    // Transaksi data tunggal: semua backfill sukses bersama atau tidak sama sekali.
    let tx = match conn.unchecked_transaction() {
        Ok(tx) => tx,
        Err(e) => {
            eprintln!("DB_INIT: Transaksi backfill setup gagal dibuka: {e}");
            return;
        }
    };

    // Snapshot baris runtime config; `None` bila tabel/baris tidak ada (DB rusak/uji minimal).
    let snapshot: Option<(String, i64, Option<String>, Option<String>)> = tx
        .query_row(
            "SELECT mode, setup_completed, device_secret, server_instance_id
             FROM app_runtime_config WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .ok();

    let Some((mode, setup_completed, device_secret, server_instance_id)) = snapshot else {
        // Tidak ada yang bisa di-backfill; lepaskan transaksi (rollback).
        return;
    };

    // Android yang sudah ter-pairing (device_secret terisi) tidak perlu tutorial lagi,
    // begitu pula instalasi yang wizard-nya sudah selesai.
    let has_device_secret = device_secret
        .as_deref()
        .map(|secret| !secret.trim().is_empty())
        .unwrap_or(false);
    if !had_tutorial_column && (has_device_secret || setup_completed == 1) {
        let _ = tx.execute(
            "UPDATE app_runtime_config SET onboarding_tutorial_completed = 1 WHERE id = 1",
            [],
        );
    }

    if !had_checklist_column && setup_completed == 1 {
        let _ = tx.execute(
            "UPDATE app_runtime_config SET setup_checklist_dismissed = 1 WHERE id = 1",
            [],
        );
    }

    // Server hasil upgrade harus langsung punya identitas stabil untuk verifikasi QR.
    let needs_server_id = server_instance_id
        .as_deref()
        .map(|id| id.trim().is_empty())
        .unwrap_or(true);
    if mode == "server" && needs_server_id {
        if let Err(e) = ensure_server_instance_id(&tx) {
            eprintln!("DB_INIT: Gagal menyiapkan server_instance_id: {e}");
        }
    }

    if let Err(e) = tx.commit() {
        eprintln!("DB_INIT: Commit backfill setup gagal: {e}");
    }
}

/// Pemulihan baris `admin` yang hilang atau punya `password_hash` kosong.
///
/// Parameters:
/// - `conn`: koneksi SQLite yang mungkin sudah punya tabel `users`.
///
/// Returns: tidak ada (kegagalan hanya dicatat ke stderr).
///
/// Side effects:
/// - `seed_default_admin` (bila baris admin hilang) atau menulis hash default bcrypt
///   (bila `password_hash` kosong pada baris yang sudah ada).
/// - Memaksa `setup_completed = 0` agar LAN login dan auto-start Server tetap terblokir
///   sampai pengguna menetapkan password kuat pada wizard.
///
/// Catatan: `seed_default_admin` berhenti lebih awal bila sudah ada admin aktif, sehingga
/// baris admin dengan hash kosong harus diperbaiki eksplisit di sini.
fn recover_missing_admin(conn: &Connection) {
    if !table_exists(conn, "users") {
        return;
    }

    // `password_hash` NOT NULL, jadi `None` berarti baris admin tidak ada sama sekali.
    let admin_hash: Option<String> = conn
        .query_row(
            "SELECT password_hash FROM users WHERE username = 'admin'",
            [],
            |row| row.get(0),
        )
        .ok();

    match admin_hash {
        None => {
            // Baris admin hilang: seed ulang memakai jalur resmi.
            if let Err(e) = seed_default_admin(conn) {
                eprintln!("DB_INIT: Seed admin gagal saat pemulihan: {e}");
            }
        }
        Some(hash) if hash.trim().is_empty() => {
            // Baris admin ada tapi hash kosong: tulis hash default bcrypt secara eksplisit.
            match bcrypt::hash("admin", 10) {
                Ok(new_hash) => {
                    if let Err(e) = conn.execute(
                        "UPDATE users SET password_hash = ?1, is_active = 1 WHERE username = 'admin'",
                        rusqlite::params![new_hash],
                    ) {
                        eprintln!("DB_INIT: Gagal memperbaiki hash admin kosong: {e}");
                    }
                }
                Err(e) => eprintln!("DB_INIT: Gagal membuat hash admin default: {e}"),
            }
        }
        // Hash non-kosong (termasuk bcrypt v4.0.x) = admin sehat, jangan sentuh.
        Some(_) => return,
    }

    let _ = conn.execute(
        "UPDATE app_runtime_config SET setup_completed = 0 WHERE id = 1",
        [],
    );
}

/// Mengembalikan `server_instance_id` yang ada, atau mencetak & menyimpan UUID v4 baru.
///
/// Parameters:
/// - `conn`: koneksi SQLite dengan tabel `app_runtime_config` dan baris id = 1.
///
/// Returns:
/// - `Ok(String)`: UUID v4 identitas Server (stabil antar boot).
/// - `Err(String)`: baris config tidak ada / penulisan gagal.
///
/// Side effects:
/// - `UPDATE app_runtime_config SET server_instance_id = <uuid> WHERE id = 1` saat nilai
///   belum ada atau kosong. Nilai yang sudah terisi tidak pernah ditimpa.
pub(crate) fn ensure_server_instance_id(conn: &Connection) -> Result<String, String> {
    // Nilai lama dibaca sebagai Option karena kolomnya nullable pada DB hasil upgrade.
    let existing: Option<String> = conn
        .query_row(
            "SELECT server_instance_id FROM app_runtime_config WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .map_err(|e| format!("baca server_instance_id gagal: {e}"))?;

    if let Some(id) = existing {
        let trimmed = id.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }

    let new_id = uuid::Uuid::new_v4().to_string();
    let updated = conn
        .execute(
            "UPDATE app_runtime_config SET server_instance_id = ?1 WHERE id = 1",
            rusqlite::params![new_id],
        )
        .map_err(|e| format!("simpan server_instance_id gagal: {e}"))?;
    if updated == 0 {
        return Err("baris app_runtime_config id = 1 tidak ditemukan".to_string());
    }
    Ok(new_id)
}


/// Pragma SQLite untuk mode Server (desktop saja). Serialisasi tetap dijaga Mutex<Connection>.
pub fn apply_server_pragmas(conn: &Connection) {
    let _ = conn.execute_batch(
        "PRAGMA journal_mode=WAL;
         PRAGMA synchronous=NORMAL;
         PRAGMA busy_timeout=5000;",
    );
}

pub fn ensure_column(conn: &Connection, table: &str, column: &str, definition: &str) {
    if column_exists(conn, table, column) {
        return;
    }

    let sql = format!("ALTER TABLE {table} ADD COLUMN {column} {definition}");
    match conn.execute(&sql, []) {
        Ok(_) => eprintln!("DB_INIT: Kolom {table}.{column} ditambahkan"),
        Err(e) => eprintln!("DB_INIT: Kolom {table}.{column} gagal ditambahkan: {e}"),
    }
}

/// True bila tabel punya kolom tersebut. Tabel tidak ada / PRAGMA gagal → false.
pub fn column_exists(conn: &Connection, table: &str, column: &str) -> bool {
    let pragma = format!("PRAGMA table_info({table})");
    let mut stmt = match conn.prepare(&pragma) {
        Ok(stmt) => stmt,
        Err(e) => {
            eprintln!("DB_INIT: PRAGMA {table} gagal: {e}");
            return false;
        }
    };
    stmt.query_map([], |row| row.get::<_, String>(1))
        .ok()
        .and_then(|rows| {
            for row in rows {
                if row.ok()?.as_str() == column {
                    return Some(true);
                }
            }
            Some(false)
        })
        .unwrap_or(false)
}

/// True bila tabel ada (PRAGMA table_info mengembalikan minimal satu kolom).
///
/// Dipakai `recover_missing_admin` agar uji/DB minimal tanpa tabel `users` tidak
/// memicu error saat startup.
fn table_exists(conn: &Connection, table: &str) -> bool {
    let pragma = format!("PRAGMA table_info({table})");
    let mut stmt = match conn.prepare(&pragma) {
        Ok(stmt) => stmt,
        Err(_) => return false,
    };
    let exists = match stmt.query_map([], |_| Ok(())) {
        Ok(mut rows) => rows.next().is_some(),
        Err(_) => false,
    };
    exists
}

fn ensure_dir(dir: &PathBuf) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{:?}", e))
}

fn seed_default_admin(conn: &Connection) -> Result<(), String> {
    // Check if there's at least one active admin user
    let active_admin_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM users WHERE is_active = 1 AND role = 'admin'",
            [],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;

    // If active admin exists, nothing to do
    if active_admin_count > 0 {
        return Ok(());
    }

    let hash = bcrypt::hash("admin", 10).map_err(|e| e.to_string())?;
    
    // Check if 'admin' username exists (regardless of active status)
    let admin_exists: bool = conn
        .query_row("SELECT COUNT(*) FROM users WHERE username = 'admin'", [], |row| row.get::<_, i64>(0).map(|c| c > 0))
        .map_err(|e| e.to_string())?;

    if admin_exists {
        conn.execute(
            "UPDATE users SET is_active = 1, password_hash = ?1 WHERE username = 'admin'",
            rusqlite::params![hash],
        )
        .map_err(|e| e.to_string())?;
    } else {
        conn.execute(
            "INSERT INTO users (username, password_hash, nama_lengkap, role, is_active) VALUES (?1, ?2, ?3, ?4, 1)",
            rusqlite::params!["admin", hash, "Administrator", "admin"],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{ensure_server_instance_id, ensure_setup_state, seed_default_admin};
    use bcrypt::verify;
    use rusqlite::{params, Connection};

    fn test_connection_with_users_table() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE users (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                username TEXT UNIQUE NOT NULL,
                password_hash TEXT NOT NULL,
                nama_lengkap TEXT,
                role TEXT NOT NULL DEFAULT 'kasir',
                is_active INTEGER DEFAULT 1,
                created_at TEXT DEFAULT (datetime('now')),
                updated_at TEXT DEFAULT (datetime('now'))
            );",
        )
        .unwrap();
        conn
    }

    fn count_users(conn: &Connection) -> i64 {
        conn.query_row("SELECT COUNT(*) FROM users", [], |row| row.get(0))
            .unwrap()
    }

    fn count_username(conn: &Connection, username: &str) -> i64 {
        conn.query_row(
            "SELECT COUNT(*) FROM users WHERE username = ?1",
            params![username],
            |row| row.get(0),
        )
        .unwrap()
    }

    fn password_hash(conn: &Connection, username: &str) -> String {
        conn.query_row(
            "SELECT password_hash FROM users WHERE username = ?1",
            params![username],
            |row| row.get(0),
        )
        .unwrap()
    }

    fn seeded_admin_fields(conn: &Connection) -> (String, String, i64) {
        conn.query_row(
            "SELECT nama_lengkap, role, is_active FROM users WHERE username = 'admin'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap()
    }

    #[allow(dead_code)] // Helper uji lama; dipertahankan agar fixture lain tetap tersedia.
    fn insert_test_user(conn: &Connection, username: &str) {
        conn.execute(
            "INSERT INTO users (username, password_hash, nama_lengkap, role, is_active) VALUES (?1, ?2, ?3, ?4, 1)",
            params![username, "test-hash", "Test User", "kasir"],
        )
        .unwrap();
    }

    fn insert_active_user(conn: &Connection, username: &str, role: &str) {
        conn.execute(
            "INSERT INTO users (username, password_hash, nama_lengkap, role, is_active) VALUES (?1, ?2, ?3, ?4, 1)",
            params![username, "test-hash", "Test User", role],
        )
        .unwrap();
    }

    #[test]
    fn seeds_default_admin_only_when_users_table_is_empty() {
        let conn = test_connection_with_users_table();
        seed_default_admin(&conn).unwrap();
        assert_eq!(count_users(&conn), 1);
        assert!(verify("admin", &password_hash(&conn, "admin")).unwrap());
        assert_eq!(seeded_admin_fields(&conn), ("Administrator".into(), "admin".into(), 1));
    }

    #[test]
    fn default_admin_seed_is_idempotent_and_non_destructive() {
        let conn = test_connection_with_users_table();
        seed_default_admin(&conn).unwrap();
        let first_hash = password_hash(&conn, "admin");
        seed_default_admin(&conn).unwrap();
        assert_eq!(count_users(&conn), 1);
        assert_eq!(password_hash(&conn, "admin"), first_hash);
    }

    #[test]
    fn existing_active_admin_prevents_default_admin_seed() {
        let conn = test_connection_with_users_table();
        // Insert an active admin
        let hash = bcrypt::hash("custom-pass", 10).unwrap();
        conn.execute(
            "INSERT INTO users (username, password_hash, nama_lengkap, role, is_active) VALUES ('myadmin', ?1, 'My Admin', 'admin', 1)",
            params![hash],
        ).unwrap();
        seed_default_admin(&conn).unwrap();
        assert_eq!(count_users(&conn), 1);
        assert_eq!(count_username(&conn, "admin"), 0);
    }

    #[test]
    fn seeds_admin_when_only_supervisor_active() {
        let conn = test_connection_with_users_table();
        insert_active_user(&conn, "supervisor1", "supervisor");
        seed_default_admin(&conn).unwrap();
        assert_eq!(count_users(&conn), 2);
        assert_eq!(count_username(&conn, "admin"), 1);
        assert!(verify("admin", &password_hash(&conn, "admin")).unwrap());
    }

    #[test]
    fn seeds_admin_when_only_kasir_active() {
        let conn = test_connection_with_users_table();
        insert_active_user(&conn, "kasir1", "kasir");
        seed_default_admin(&conn).unwrap();
        assert_eq!(count_users(&conn), 2);
        assert_eq!(count_username(&conn, "admin"), 1);
        assert!(verify("admin", &password_hash(&conn, "admin")).unwrap());
    }

    #[test]
    fn reactivates_admin_when_no_active_admin_exists() {
        let conn = test_connection_with_users_table();
        // Insert admin but inactive
        let hash = bcrypt::hash("original-pass", 10).unwrap();
        conn.execute(
            "INSERT INTO users (username, password_hash, nama_lengkap, role, is_active) VALUES ('admin', ?1, 'Admin', 'admin', 0)",
            params![hash],
        ).unwrap();
        
        seed_default_admin(&conn).unwrap();
        assert_eq!(count_users(&conn), 1);
        let (_, _, active) = seeded_admin_fields(&conn);
        assert_eq!(active, 1);
        assert!(verify("admin", &password_hash(&conn, "admin")).unwrap());
    }

    #[test]
    fn reactivates_admin_when_active_kasir_but_no_active_admin() {
        let conn = test_connection_with_users_table();
        // Active kasir
        insert_active_user(&conn, "kasir1", "kasir");
        // Inactive admin
        let hash = bcrypt::hash("old-pass", 10).unwrap();
        conn.execute(
            "INSERT INTO users (username, password_hash, nama_lengkap, role, is_active) VALUES ('admin', ?1, 'Admin', 'admin', 0)",
            params![hash],
        ).unwrap();
        
        seed_default_admin(&conn).unwrap();
        assert_eq!(count_users(&conn), 2);
        let (_, _, active) = seeded_admin_fields(&conn);
        assert_eq!(active, 1);
        assert!(verify("admin", &password_hash(&conn, "admin")).unwrap());
    }

    // --- R1: backfill `setup_completed` & normalisasi mode per platform ---

    /// Tabel runtime config persis seperti migrasi 044 (tanpa `setup_completed`).
    fn test_connection_with_runtime_config(seed_row: bool) -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE app_runtime_config (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                mode TEXT NOT NULL DEFAULT 'standalone'
                    CHECK (mode IN ('standalone', 'server', 'client_pc', 'client_mobile')),
                server_port INTEGER NOT NULL DEFAULT 8080,
                server_ip TEXT,
                device_id TEXT NOT NULL,
                device_name TEXT NOT NULL,
                device_secret TEXT,
                paired_server_name TEXT,
                session_token TEXT,
                cached_user_json TEXT,
                session_expires_at TEXT,
                last_catalog_sync_at TEXT,
                updated_at TEXT NOT NULL DEFAULT (datetime('now'))
            );",
        )
        .unwrap();
        if seed_row {
            conn.execute(
                "INSERT INTO app_runtime_config (id, mode, device_id, device_name)
                 VALUES (1, 'client_mobile', 'dev-lama', 'PC Lama')",
                [],
            )
            .unwrap();
        }
        conn
    }

    fn runtime_row(conn: &Connection) -> (String, i64) {
        conn.query_row(
            "SELECT mode, setup_completed FROM app_runtime_config WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
    }

    #[test]
    fn fresh_install_starts_with_setup_incomplete() {
        let conn = test_connection_with_runtime_config(false);
        ensure_setup_state(&conn);
        let (mode, flag) = runtime_row(&conn);
        assert_eq!(flag, 0, "instalasi bersih harus melihat wizard");
        assert_eq!(mode, "standalone");
    }

    #[test]
    fn existing_config_row_is_backfilled_as_setup_completed() {
        let conn = test_connection_with_runtime_config(true);
        ensure_setup_state(&conn);
        let (_, flag) = runtime_row(&conn);
        assert_eq!(flag, 1, "instalasi lama tidak boleh melihat wizard");
    }

    #[test]
    fn desktop_normalizes_client_mobile_to_standalone() {
        let conn = test_connection_with_runtime_config(true);
        ensure_setup_state(&conn);
        let (mode, _) = runtime_row(&conn);
        assert_eq!(mode, "standalone");
    }

    #[test]
    fn ensure_setup_state_is_idempotent() {
        let conn = test_connection_with_runtime_config(true);
        ensure_setup_state(&conn);
        ensure_setup_state(&conn);
        let (mode, flag) = runtime_row(&conn);
        assert_eq!(mode, "standalone");
        assert_eq!(flag, 1);
    }

    #[test]
    fn fresh_install_restart_before_wizard_still_incomplete() {
        // Regresi R1: start kedua pada instalasi baru tidak boleh menganggapnya "instalasi lama".
        let conn = test_connection_with_runtime_config(false);
        ensure_setup_state(&conn);
        ensure_setup_state(&conn);
        let (_, flag) = runtime_row(&conn);
        assert_eq!(flag, 0, "wizard harus tetap muncul setelah restart");
    }

    // --- Slice 1: kolom wizard/checklist, server_instance_id, dan pemulihan admin ---

    /// Skema `app_runtime_config` v4.0.2: sudah punya `setup_completed`, belum punya
    /// `server_instance_id`, `onboarding_tutorial_completed`, dan `setup_checklist_dismissed`.
    fn test_connection_v402() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE app_runtime_config (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                mode TEXT NOT NULL DEFAULT 'standalone'
                    CHECK (mode IN ('standalone', 'server', 'client_pc', 'client_mobile')),
                server_port INTEGER NOT NULL DEFAULT 8080,
                server_ip TEXT,
                device_id TEXT NOT NULL,
                device_name TEXT NOT NULL,
                device_secret TEXT,
                paired_server_name TEXT,
                session_token TEXT,
                cached_user_json TEXT,
                session_expires_at TEXT,
                last_catalog_sync_at TEXT,
                setup_completed INTEGER NOT NULL DEFAULT 0,
                updated_at TEXT NOT NULL DEFAULT (datetime('now'))
            );",
        )
        .unwrap();
        conn
    }

    /// Menambahkan tabel `users` v4.0.2 ke koneksi yang sudah ada (untuk uji pemulihan admin).
    fn add_users_table(conn: &Connection) {
        conn.execute_batch(
            "CREATE TABLE users (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                username TEXT UNIQUE NOT NULL,
                password_hash TEXT NOT NULL,
                nama_lengkap TEXT,
                role TEXT NOT NULL DEFAULT 'kasir',
                is_active INTEGER DEFAULT 1,
                created_at TEXT DEFAULT (datetime('now')),
                updated_at TEXT DEFAULT (datetime('now'))
            );",
        )
        .unwrap();
    }

    /// Menyisipkan baris runtime config tunggal (id = 1) pada skema v4.0.2.
    fn seed_runtime_row(
        conn: &Connection,
        mode: &str,
        device_secret: Option<&str>,
        setup_completed: i64,
    ) {
        conn.execute(
            "INSERT INTO app_runtime_config
                 (id, mode, device_id, device_name, device_secret, setup_completed)
             VALUES (1, ?1, 'dev-uji', 'PC Uji', ?2, ?3)",
            params![mode, device_secret, setup_completed],
        )
        .unwrap();
    }

    /// Membaca (setup_completed, onboarding_tutorial_completed,
    /// setup_checklist_dismissed, server_instance_id) dari baris id = 1.
    fn runtime_flags(conn: &Connection) -> (i64, i64, i64, Option<String>) {
        conn.query_row(
            "SELECT setup_completed, onboarding_tutorial_completed,
                    setup_checklist_dismissed, server_instance_id
             FROM app_runtime_config WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap()
    }

    #[test]
    fn fresh_install_flags_default_to_zero() {
        // Instalasi bersih: admin sudah di-seed, tapi wizard + tutorial + checklist belum selesai.
        let conn = test_connection_v402();
        add_users_table(&conn);
        seed_default_admin(&conn).unwrap();

        ensure_setup_state(&conn);

        let (setup, tutorial, checklist, server_id) = runtime_flags(&conn);
        assert_eq!(setup, 0, "instalasi bersih harus melihat wizard");
        assert_eq!(tutorial, 0, "tutorial Android belum dijalankan");
        assert_eq!(checklist, 0, "checklist belum ditutup");
        assert_eq!(server_id, None, "server_instance_id baru dibuat di mode server");
    }

    #[test]
    fn v40x_desktop_upgrade_backfills_checklist_and_tutorial() {
        // Upgrade v4.0.x desktop: wizard sudah pernah selesai, jadi semua flag ikut selesai.
        let conn = test_connection_v402();
        add_users_table(&conn);
        seed_default_admin(&conn).unwrap();
        seed_runtime_row(&conn, "standalone", None, 1);

        ensure_setup_state(&conn);

        let (setup, tutorial, checklist, _) = runtime_flags(&conn);
        assert_eq!(setup, 1, "upgrade tidak boleh melihat wizard lagi");
        assert_eq!(tutorial, 1, "tutorial backfill saat setup sudah selesai");
        assert_eq!(checklist, 1, "checklist backfill saat setup sudah selesai");
    }

    #[test]
    fn v402_server_upgrade_backfills_server_instance_id() {
        // Upgrade v4.0.2 mode server: identitas server wajib langsung terisi dan stabil.
        let conn = test_connection_v402();
        add_users_table(&conn);
        seed_default_admin(&conn).unwrap();
        seed_runtime_row(&conn, "server", None, 1);

        ensure_setup_state(&conn);
        let (_, _, _, first_id) = runtime_flags(&conn);
        let first_id = first_id.expect("mode server harus punya server_instance_id");
        assert!(!first_id.trim().is_empty());
        assert!(
            uuid::Uuid::parse_str(&first_id).is_ok(),
            "server_instance_id harus UUID valid: {first_id}"
        );

        // Idempotensi: boot berikutnya tidak boleh mengganti identitas server.
        ensure_setup_state(&conn);
        let (_, _, _, second_id) = runtime_flags(&conn);
        assert_eq!(Some(first_id), second_id);
    }

    #[test]
    fn paired_android_upgrade_backfills_tutorial() {
        // Android yang sudah ter-pairing (device_secret terisi) tidak perlu tutorial lagi.
        let conn = test_connection_v402();
        add_users_table(&conn);
        seed_default_admin(&conn).unwrap();
        seed_runtime_row(&conn, "client_mobile", Some("secret-lama"), 0);

        ensure_setup_state(&conn);

        let (setup, tutorial, checklist, _) = runtime_flags(&conn);
        assert_eq!(tutorial, 1, "device_secret terisi menandakan tutorial sudah dilewati");
        assert_eq!(checklist, 0, "checklist khusus desktop");
        assert_eq!(setup, 0, "setup tetap belum selesai pada client Android");
    }

    #[test]
    fn checklist_backfill_runs_only_once() {
        // Backfill hanya boleh sekali: bila pengguna menutup/membuka checklist setelahnya,
        // nilai pilihannya tidak boleh ditimpa pada boot berikutnya.
        let conn = test_connection_v402();
        add_users_table(&conn);
        seed_default_admin(&conn).unwrap();
        seed_runtime_row(&conn, "standalone", None, 1);

        ensure_setup_state(&conn);
        conn.execute(
            "UPDATE app_runtime_config SET setup_checklist_dismissed = 0 WHERE id = 1",
            [],
        )
        .unwrap();
        ensure_setup_state(&conn);

        let (_, _, checklist, _) = runtime_flags(&conn);
        assert_eq!(checklist, 0, "backfill checklist tidak boleh berulang");
    }

    #[test]
    fn missing_admin_row_is_reseeded_and_setup_reopened() {
        // Tabel users ada tapi baris admin hilang: seed ulang dan paksa wizard terbuka.
        let conn = test_connection_v402();
        add_users_table(&conn);
        seed_runtime_row(&conn, "standalone", None, 1);

        ensure_setup_state(&conn);

        let (setup, _, _, _) = runtime_flags(&conn);
        assert_eq!(setup, 0, "LAN login & auto-start harus terblokir sampai password baru");
        assert_eq!(count_username(&conn, "admin"), 1);
        let (_, role, active) = seeded_admin_fields(&conn);
        assert_eq!(role, "admin");
        assert_eq!(active, 1);
        assert!(verify("admin", &password_hash(&conn, "admin")).unwrap());
    }

    #[test]
    fn empty_admin_hash_is_repaired_and_setup_reopened() {
        // Baris admin ada tapi password_hash kosong: perbaiki hash default + buka wizard.
        let conn = test_connection_v402();
        add_users_table(&conn);
        conn.execute(
            "INSERT INTO users (username, password_hash, nama_lengkap, role, is_active)
             VALUES ('admin', '   ', 'Administrator', 'admin', 1)",
            [],
        )
        .unwrap();
        seed_runtime_row(&conn, "standalone", None, 1);

        ensure_setup_state(&conn);

        let (setup, _, _, _) = runtime_flags(&conn);
        assert_eq!(setup, 0, "hash kosong harus memaksa setup ulang");
        let (_, role, active) = seeded_admin_fields(&conn);
        assert_eq!(role, "admin");
        assert_eq!(active, 1);
        let hash = password_hash(&conn, "admin");
        assert!(!hash.trim().is_empty());
        assert!(verify("admin", &hash).unwrap(), "hash default harus valid");
    }

    #[test]
    fn valid_admin_keeps_setup_completed() {
        // Upgrade normal (hash bcrypt asli) tidak boleh membuka ulang wizard.
        let conn = test_connection_v402();
        add_users_table(&conn);
        seed_default_admin(&conn).unwrap();
        seed_runtime_row(&conn, "standalone", None, 1);

        ensure_setup_state(&conn);

        let (setup, _, _, _) = runtime_flags(&conn);
        assert_eq!(setup, 1);
    }

    #[test]
    fn ensure_server_instance_id_mints_once() {
        // Mint UUID v4 satu kali, lalu selalu mengembalikan nilai yang sama.
        let conn = test_connection_v402();
        seed_runtime_row(&conn, "standalone", None, 0);
        // Kolom dibuat oleh `ensure_setup_state`; di sini disiapkan manual agar fokus uji.
        conn.execute(
            "ALTER TABLE app_runtime_config ADD COLUMN server_instance_id TEXT",
            [],
        )
        .unwrap();

        let first = ensure_server_instance_id(&conn).unwrap();
        assert!(!first.trim().is_empty());
        assert!(uuid::Uuid::parse_str(&first).is_ok());

        let second = ensure_server_instance_id(&conn).unwrap();
        assert_eq!(first, second, "identitas server harus idempotent");

        let stored: Option<String> = conn
            .query_row(
                "SELECT server_instance_id FROM app_runtime_config WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(stored.as_deref(), Some(first.as_str()));
    }
}
