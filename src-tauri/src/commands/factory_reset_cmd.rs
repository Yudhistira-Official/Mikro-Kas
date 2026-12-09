//! Factory Reset — hapus semua data transaksi, produk, customer, supplier, dll.
//! HANYA ADMIN yang bisa akses.
//!
//! Slice 3: reset juga mengembalikan perangkat ke Phase 1 (`setup_completed = 0`),
//! mencabut sesi/perangkat LAN, dan men-seed ulang admin default. `server_instance_id`
//! sengaja DIPERTAHANKAN agar identitas Server tetap stabil setelah reset.

use crate::commands::user_cmd::{require_admin, AuthState};
use crate::db::{self, DbState};
use rusqlite::Connection;
use tauri::{AppHandle, State};

/// Tabel operasional yang di-drop saat factory reset.
///
/// `users`, `toko`, `app_runtime_config`, `lan_sessions`, dan `lan_paired_devices`
/// sengaja TIDAK ada di sini: keempatnya dibersihkan/di-reset secara eksplisit
/// (`reseed_default_admin`, `reset_runtime_config`, `clear_lan_state`).
/// `kasir_pin` juga dipertahankan agar akses admin/supervisor tidak terkunci setelah reset.
const TABLES_TO_DROP: &[&str] = &[
    "tukar_tambah_header",
    "tukar_tambah_item",
    "transfer_stok",
    "transfer_stok_item",
    "stock_opname",
    "adjustment_stock",
    "stock_adjustment",
    "stock_adjustment_audit",
    "serial",
    "stok_gudang",
    "perakitan_item",
    "bom",
    "perakitan",
    "point_log",
    "deposit_log",
    "deposit",
    "pembelian_item",
    "pembelian",
    "pengiriman_item",
    "pengiriman",
    "penjualan_harian",
    "retur_jual_item",
    "retur_jual",
    "retur_beli_item",
    "retur_beli",
    "komisi_sales",
    "sales",
    "customer",
    "supplier",
    "harga_supplier",
    "produk",
    "kategori",
    "level_pelanggan",
    "harga_pelanggan",
    "multi_harga",
    "promo_rule",
    "promocategory_product_mapping",
    "hpp_batch",
    "cojurnals",
    "coa",
    "transaksi",
    "transaksi_item",
    "hutang_piutang",
    "pinjaman",
    "shift",
    "cashbox_pecahan",
    "cashbox_transaction",
    "log_activity",
    "backup_restore_log",
    "qris_profile",
    "printer_settings",
    "window_mode_settings",
    "theme_settings",
    "nomor_settings",
    "pajak_setting",
    "user_role",
    "kampanye_promo",
    "rekening_pembayaran",
    "bank_account",
    // Di-drop terpisah karena urutan historisnya (lihat `factory_reset_db`).
    "gudang",
    "hardware_settings",
];

/// True bila tabel ada di database (dicek lewat `sqlite_master`).
///
/// Dipakai agar DB lama/uji minimal tanpa sebagian tabel tetap bisa di-reset.
fn table_exists(conn: &Connection, table: &str) -> bool {
    conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        rusqlite::params![table],
        |row| row.get::<_, i64>(0),
    )
    .map(|count| count > 0)
    .unwrap_or(false)
}

/// Hapus seluruh baris tabel bila tabelnya ada.
fn clear_table_if_exists(conn: &Connection, table: &str) -> Result<(), String> {
    if !table_exists(conn, table) {
        return Ok(());
    }
    conn.execute(&format!("DELETE FROM {table}"), [])
        .map_err(|e| format!("Gagal membersihkan tabel {table}: {e}"))?;
    Ok(())
}

/// Cabut seluruh sesi autentikasi LAN dan pairing perangkat.
///
/// Side effects: `DELETE FROM lan_sessions` dan `DELETE FROM lan_paired_devices`
/// (bila tabelnya ada). Tabel tidak di-drop agar skema tetap utuh.
fn clear_lan_state(conn: &Connection) -> Result<(), String> {
    clear_table_if_exists(conn, "lan_sessions")?;
    clear_table_if_exists(conn, "lan_paired_devices")?;
    Ok(())
}

/// Kembalikan `app_runtime_config` ke kondisi Phase 1.
///
/// Returns:
/// - `Ok(())` bila baris `id = 1` diperbarui.
/// - `Err(String)` bila baris config tidak ditemukan.
///
/// Side effects:
/// - `mode = 'standalone'`, seluruh kredensial sesi/server menjadi NULL,
///   `setup_completed = 0`, dan flag onboarding/checklist kembali 0.
/// - `server_instance_id` TIDAK disentuh (identitas Server harus stabil).
fn reset_runtime_config(conn: &Connection) -> Result<(), String> {
    let updated = conn
        .execute(
            "UPDATE app_runtime_config
             SET mode = 'standalone', server_ip = NULL, paired_server_name = NULL,
                 device_secret = NULL, session_token = NULL, session_expires_at = NULL,
                 cached_user_json = NULL, last_catalog_sync_at = NULL,
                 setup_completed = 0, setup_checklist_dismissed = 0,
                 onboarding_tutorial_completed = 0, updated_at = datetime('now')
             WHERE id = 1",
            [],
        )
        .map_err(|e| format!("Gagal mereset konfigurasi runtime: {e}"))?;
    if updated == 0 {
        return Err("Konfigurasi runtime tidak ditemukan".to_string());
    }
    Ok(())
}

/// Hapus semua user lalu seed ulang admin default (`admin`/`admin`).
///
/// Catatan: `db::ensure_setup_state` adalah jalur resmi boot — ia memanggil
/// `db::seed_default_admin` saat baris admin hilang dan memaksa `setup_completed = 0`
/// sehingga login LAN tetap terblokir sampai wizard Phase 1 dijalankan.
fn reseed_default_admin(conn: &Connection) -> Result<(), String> {
    // Pertanyaan keamanan lebih dulu (FK ke `users`); nama kolom historis ikut dibersihkan.
    clear_table_if_exists(conn, "security_questions")?;
    clear_table_if_exists(conn, "user_security_questions")?;
    clear_table_if_exists(conn, "users")?;
    db::ensure_setup_state(conn);
    Ok(())
}

/// Inti factory reset yang bisa diuji tanpa Tauri.
///
/// Parameters:
/// - `conn`: koneksi SQLite aplikasi.
///
/// Returns:
/// - `Ok(())` bila seluruh langkah berhasil.
/// - `Err(String)` berisi langkah pertama yang gagal (FK tetap dinyalakan kembali).
///
/// Side effects:
/// - `DROP TABLE` seluruh `TABLES_TO_DROP`, `DELETE` sesi/perangkat LAN,
///   reset `app_runtime_config`, hapus semua user, dan seed ulang admin default.
pub(crate) fn factory_reset_db(conn: &Connection) -> Result<(), String> {
    // FK dimatikan agar urutan DROP tidak terhalang referensi antar tabel.
    conn.execute("PRAGMA foreign_keys = OFF", [])
        .map_err(|e| format!("Gagal disable FK: {e}"))?;

    let mut reset_error: Option<String> = None;
    for table in TABLES_TO_DROP {
        if let Err(e) = conn.execute(&format!("DROP TABLE IF EXISTS {table}"), []) {
            reset_error = Some(format!("Gagal drop table {table}: {e}"));
            break;
        }
    }

    // Identitas perangkat: cabut sesi LAN → reset config → seed ulang admin.
    if reset_error.is_none() {
        reset_error = clear_lan_state(conn)
            .and_then(|_| reset_runtime_config(conn))
            .and_then(|_| reseed_default_admin(conn))
            .err();
    }

    // FK harus selalu kembali ON, termasuk saat salah satu langkah gagal.
    conn.execute("PRAGMA foreign_keys = ON", [])
        .map_err(|e| format!("Gagal enable FK: {e}"))?;

    match reset_error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

/// Reset pabrik: drop semua tabel operasional, cabut sesi LAN, dan kembali ke Phase 1.
///
/// Parameters:
/// - `app`: handle Tauri untuk menghentikan listener jaringan setelah lock DB dilepas.
/// - `state`: shared connection SQLite.
/// - `auth`: sesi login lokal yang ikut dikosongkan (semua user dihapus).
///
/// Returns:
/// - `Ok(String)` pesan sukses untuk frontend (bentuk respons tidak berubah).
/// - `Err(String)` bila bukan admin atau salah satu langkah reset gagal.
#[tauri::command]
pub fn factory_reset(
    app: AppHandle,
    state: State<DbState>,
    auth: State<AuthState>,
) -> Result<String, String> {
    require_admin(&auth)?;

    // Semua penulisan DB di bawah satu lock; lock dilepas sebelum efek jaringan.
    {
        let conn = state
            .0
            .lock()
            .map_err(|e| format!("Failed to lock database: {e}"))?;
        factory_reset_db(&conn)?;
    }

    // Semua user dihapus: sesi login lokal harus berakhir.
    if let Ok(mut guard) = auth.0.lock() {
        *guard = None;
    }

    // Efek jaringan dijalankan SETELAH mutex DB dilepas agar tidak deadlock.
    crate::lan_client::ws_client::stop(&app);
    #[cfg(not(target_os = "android"))]
    crate::lan_server::stop_lan_server(&app);

    Ok("Reset pabrik berhasil! Semua data sudah direset. Silakan login ulang.".to_string())
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use super::{factory_reset_db, table_exists};
    use rusqlite::{params, Connection};

    /// Nilai `server_instance_id` yang harus bertahan melewati factory reset.
    const SERVER_ID: &str = "11111111-1111-4111-8111-111111111111";

    fn count(conn: &Connection, table: &str) -> i64 {
        conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }

    fn test_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE app_runtime_config (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                mode TEXT NOT NULL DEFAULT 'standalone',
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
                updated_at TEXT NOT NULL DEFAULT (datetime('now')),
                setup_completed INTEGER NOT NULL DEFAULT 0,
                server_instance_id TEXT,
                onboarding_tutorial_completed INTEGER NOT NULL DEFAULT 0,
                setup_checklist_dismissed INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE users (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                username TEXT UNIQUE NOT NULL,
                password_hash TEXT NOT NULL,
                nama_lengkap TEXT,
                role TEXT NOT NULL DEFAULT 'kasir',
                is_active INTEGER DEFAULT 1,
                created_at TEXT DEFAULT (datetime('now')),
                updated_at TEXT DEFAULT (datetime('now'))
            );
            CREATE TABLE security_questions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                pertanyaan TEXT NOT NULL,
                jawaban TEXT NOT NULL,
                urutan INTEGER NOT NULL DEFAULT 1
            );
            CREATE TABLE lan_paired_devices (
                device_id TEXT PRIMARY KEY,
                device_name TEXT NOT NULL,
                device_type TEXT NOT NULL,
                device_secret_hash TEXT,
                last_ip TEXT,
                last_seen_at TEXT NOT NULL DEFAULT (datetime('now')),
                revoked_at TEXT,
                created_at TEXT NOT NULL DEFAULT (datetime('now'))
            );
            CREATE TABLE lan_sessions (
                token_hash TEXT PRIMARY KEY,
                user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                device_id TEXT NOT NULL,
                device_type TEXT NOT NULL,
                role TEXT NOT NULL,
                expires_at TEXT NOT NULL,
                revoked_at TEXT,
                created_at TEXT NOT NULL DEFAULT (datetime('now'))
            );
            CREATE TABLE produk (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                nama TEXT NOT NULL
            );
            CREATE TABLE kategori (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                nama TEXT NOT NULL
            );
            CREATE TABLE transaksi (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                total INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE nomor_settings (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                tipe TEXT NOT NULL
            );
            CREATE TABLE pajak_setting (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                ppn_persen REAL NOT NULL DEFAULT 0
            );
            CREATE TABLE user_role (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                nama TEXT
            );",
        )
        .unwrap();

        // Kondisi perangkat Server yang sudah beroperasi.
        conn.execute(
            "INSERT INTO app_runtime_config
                (id, mode, server_ip, device_secret, paired_server_name, session_token,
                 cached_user_json, session_expires_at, last_catalog_sync_at,
                 setup_completed, setup_checklist_dismissed, onboarding_tutorial_completed,
                 server_instance_id, device_id, device_name)
             VALUES (1, 'server', '192.168.1.5', 'secret-lama', 'Toko Server', 'token-lama',
                 '{\"id\":1}', '2099-01-01 00:00:00', '2026-01-01 00:00:00',
                 1, 1, 1, ?1, 'dev-server', 'PC Server')",
            params![SERVER_ID],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO users (username, password_hash, nama_lengkap, role, is_active)
             VALUES ('admin', ?1, 'Administrator', 'admin', 1)",
            params![bcrypt::hash("rahasia", 4).unwrap()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO users (username, password_hash, nama_lengkap, role, is_active)
             VALUES ('kasir1', 'hash-lama', 'Kasir Satu', 'kasir', 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO security_questions (user_id, pertanyaan, jawaban)
             VALUES (1, 'Warna favorit?', 'biru')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO lan_paired_devices (device_id, device_name, device_type)
             VALUES ('dev-a', 'HP Kasir', 'client_mobile')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO lan_sessions (token_hash, user_id, device_id, device_type, role, expires_at)
             VALUES ('hash-token', 1, 'dev-a', 'client_mobile', 'admin', '2099-01-01 00:00:00')",
            [],
        )
        .unwrap();
        conn.execute("INSERT INTO produk (nama) VALUES ('Teh')", [])
            .unwrap();
        conn.execute("INSERT INTO kategori (nama) VALUES ('Minuman')", [])
            .unwrap();
        conn.execute("INSERT INTO transaksi (total) VALUES (1000)", [])
            .unwrap();
        conn.execute("INSERT INTO nomor_settings (tipe) VALUES ('jual')", [])
            .unwrap();
        conn
    }

    #[test]
    fn factory_reset_db_menghapus_data_dan_kembali_ke_phase_satu() {
        let conn = test_db();
        factory_reset_db(&conn).unwrap();

        // Tabel operasional hilang seluruhnya.
        for table in [
            "produk",
            "kategori",
            "transaksi",
            "nomor_settings",
            "pajak_setting",
            "user_role",
        ] {
            assert!(!table_exists(&conn, table), "{table} harus di-drop");
        }

        // Sesi & perangkat LAN dibersihkan, tetapi tabelnya tetap ada.
        for table in ["lan_sessions", "lan_paired_devices"] {
            assert!(table_exists(&conn, table), "{table} tidak boleh di-drop");
            assert_eq!(count(&conn, table), 0, "{table} harus kosong");
        }
        assert_eq!(count(&conn, "security_questions"), 0);

        // Runtime config kembali ke Phase 1; identitas Server dipertahankan.
        let (mode, flag, dismissed, tutorial, server_id): (
            String,
            i64,
            i64,
            i64,
            Option<String>,
        ) = conn
            .query_row(
                "SELECT mode, setup_completed, setup_checklist_dismissed,
                        onboarding_tutorial_completed, server_instance_id
                 FROM app_runtime_config WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!(mode, "standalone");
        assert_eq!(flag, 0, "wizard Phase 1 harus muncul lagi");
        assert_eq!(dismissed, 0);
        assert_eq!(tutorial, 0);
        assert_eq!(server_id.as_deref(), Some(SERVER_ID), "identitas Server wajib bertahan");

        // Hanya admin default yang tersisa dan password default berlaku.
        assert_eq!(count(&conn, "users"), 1);
        let (username, hash): (String, String) = conn
            .query_row("SELECT username, password_hash FROM users", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(username, "admin");
        assert!(bcrypt::verify("admin", &hash).unwrap());
    }

    #[test]
    fn factory_reset_db_aman_dijalankan_berulang() {
        let conn = test_db();
        factory_reset_db(&conn).unwrap();
        factory_reset_db(&conn).unwrap();

        assert_eq!(count(&conn, "users"), 1);
        let (mode, flag, server_id): (String, i64, Option<String>) = conn
            .query_row(
                "SELECT mode, setup_completed, server_instance_id
                 FROM app_runtime_config WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(mode, "standalone");
        assert_eq!(flag, 0);
        assert_eq!(server_id.as_deref(), Some(SERVER_ID));
    }
}
