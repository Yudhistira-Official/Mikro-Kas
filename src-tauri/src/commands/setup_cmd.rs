//! Setup awal (first-run wizard): menetapkan peran perangkat + data toko/password admin.
//!
//! Spesifikasi: `docs/designs/device-role-first-run-setup-design.md` §5.3.
//! Guard wajib: command ini hanya boleh jalan sekali (`setup_completed = 0`).

use crate::commands::lan_server_cmd::{self, RuntimeConfig};
use crate::db::{self, DbState};
#[cfg(not(target_os = "android"))]
use rusqlite::params;
use rusqlite::Connection;
use serde::Deserialize;
use tauri::{AppHandle, State};

#[derive(Debug, Deserialize)]
// Android hanya membaca `mode`; field lain dipakai jalur desktop.
#[cfg_attr(target_os = "android", allow(dead_code))]
pub struct SetupInput {
    pub mode: String,
    pub server_port: Option<u16>,
    pub nama_toko: Option<String>,
    pub admin_password: Option<String>,
}

#[cfg_attr(target_os = "android", allow(dead_code))]
fn validate_admin_password(password: &str) -> Result<(), String> {
    if password.chars().count() < 6 {
        return Err("Password admin minimal 6 karakter".to_string());
    }
    if password.eq_ignore_ascii_case("admin") {
        return Err("Password admin tidak boleh 'admin'".to_string());
    }
    Ok(())
}

/// Inti logika: guard + validasi + tulis, dalam satu transaksi logis di bawah satu lock.
/// Mengembalikan mode yang ditetapkan.
fn apply_setup(conn: &Connection, input: &SetupInput) -> Result<String, String> {
    let already: i64 = {
        db::ensure_setup_state(conn);
        conn.query_row(
            "SELECT setup_completed FROM app_runtime_config WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?
    };
    if already != 0 {
        return Err("Setup awal sudah selesai".to_string());
    }

    let mode = input.mode.trim().to_ascii_lowercase();

    #[cfg(target_os = "android")]
    {
        // Android tidak menulis toko/password: data toko berasal dari server setelah pairing.
        if mode != "client_mobile" {
            return Err(lan_server_cmd::mode_error(&mode));
        }
        conn.execute(
            "UPDATE app_runtime_config
             SET mode = 'client_mobile', setup_completed = 1, updated_at = datetime('now')
             WHERE id = 1",
            [],
        )
        .map_err(|e| e.to_string())?;
        Ok(mode)
    }

    #[cfg(not(target_os = "android"))]
    {
        if !lan_server_cmd::mode_allowed(&mode) {
            return Err(lan_server_cmd::mode_error(&mode));
        }
        let needs_toko = mode != "client_pc";
        let nama = input.nama_toko.as_deref().map(str::trim).unwrap_or("");
        let password = input.admin_password.as_deref().unwrap_or("");
        if needs_toko {
            if nama.is_empty() {
                return Err("Nama toko wajib diisi".to_string());
            }
            validate_admin_password(password)?;
        }

        // Satu transaksi: gagal di tengah tidak meninggalkan flag=1 dengan password lama.
        if needs_toko {
            db::ensure_column(conn, "toko", "logo_path", "TEXT");
        }
        let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;

        if needs_toko {
            tx.execute(
                "INSERT INTO toko (id, nama_toko) VALUES (1, ?1)
                 ON CONFLICT(id) DO UPDATE SET nama_toko = excluded.nama_toko",
                params![nama],
            )
            .map_err(|e| format!("Gagal menyimpan nama toko: {e}"))?;

            let hash = bcrypt::hash(password, 10).map_err(|e| e.to_string())?;
            let updated = tx
                .execute(
                    "UPDATE users SET password_hash = ?1, updated_at = datetime('now')
                     WHERE username = 'admin'",
                    params![hash],
                )
                .map_err(|e| format!("Gagal memperbarui password admin: {e}"))?;
            if updated == 0 {
                return Err("User admin tidak ditemukan".to_string());
            }
        }

        tx.execute(
            "UPDATE app_runtime_config
             SET mode = ?1, server_port = COALESCE(?2, server_port),
                 setup_completed = 1, updated_at = datetime('now')
             WHERE id = 1",
            params![mode, input.server_port.map(|p| p as i64)],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;

        if mode == "server" {
            db::apply_server_pragmas(conn);
        }
        Ok(mode)
    }
}

#[tauri::command]
pub fn complete_initial_setup(
    app: AppHandle,
    state: State<DbState>,
    input: SetupInput,
) -> Result<RuntimeConfig, String> {
    let (mode, port) = {
        let conn = state.0.lock().map_err(|e| e.to_string())?;
        let mode = apply_setup(&conn, &input)?;
        let config = lan_server_cmd::read_runtime_config(&conn)?;
        (mode, config.server_port as u16)
    };

    // Kegagalan start server bukan kegagalan setup (port bentrok dsb.): flag sudah 1,
    // server bisa dinyalakan dari /jaringan. UI membaca get_lan_server_status.
    #[cfg(not(target_os = "android"))]
    if mode == "server" {
        if let Err(e) = crate::lan_server::start_lan_server(&app, port) {
            eprintln!("SETUP: gagal menyalakan server LAN: {e}");
        }
    }
    #[cfg(target_os = "android")]
    let _ = (&app, mode, port);

    let conn = state.0.lock().map_err(|e| e.to_string())?;
    lan_server_cmd::read_runtime_config(&conn)
}

/// Tandai tutorial onboarding sudah selesai/dilewati (`onboarding_tutorial_completed = 1`).
///
/// Parameters:
/// - `conn`: koneksi SQLite dengan tabel `app_runtime_config`.
///
/// Returns:
/// - `Ok(())` bila baris `id = 1` diperbarui.
/// - `Err(String)` bila tabel/baris tidak tersedia.
///
/// Side effects:
/// - Mengubah `onboarding_tutorial_completed` (dan `updated_at`) saja.
///   `setup_completed` sengaja tidak disentuh.
pub fn mark_onboarding_tutorial_completed_db(conn: &Connection) -> Result<(), String> {
    db::ensure_setup_state(conn);
    let updated = conn
        .execute(
            "UPDATE app_runtime_config
             SET onboarding_tutorial_completed = 1, updated_at = datetime('now')
             WHERE id = 1",
            [],
        )
        .map_err(|e| e.to_string())?;
    if updated == 0 {
        return Err("Konfigurasi runtime tidak ditemukan".to_string());
    }
    Ok(())
}

#[tauri::command]
pub fn mark_onboarding_tutorial_completed(state: State<DbState>) -> Result<(), String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    mark_onboarding_tutorial_completed_db(&conn)
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use super::{apply_setup, mark_onboarding_tutorial_completed_db, validate_admin_password, SetupInput};
    use rusqlite::Connection;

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
                setup_completed INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE toko (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                nama_toko TEXT NOT NULL,
                qris_statis TEXT,
                created_at TEXT NOT NULL DEFAULT (datetime('now'))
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
            );",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO users (username, password_hash, nama_lengkap, role, is_active)
             VALUES ('admin', ?1, 'Administrator', 'admin', 1)",
            [bcrypt::hash("admin", 4).unwrap()],
        )
        .unwrap();
        conn
    }

    fn input(mode: &str, nama: Option<&str>, pass: Option<&str>) -> SetupInput {
        SetupInput {
            mode: mode.to_string(),
            server_port: None,
            nama_toko: nama.map(str::to_string),
            admin_password: pass.map(str::to_string),
        }
    }

    fn setup_flag(conn: &Connection) -> i64 {
        conn.query_row(
            "SELECT setup_completed FROM app_runtime_config WHERE id = 1",
            [],
            |r| r.get(0),
        )
        .unwrap()
    }

    #[test]
    fn guard_menolak_setup_kedua() {
        let conn = test_db();
        let first =
            apply_setup(&conn, &input("standalone", Some("Toko A"), Some("rahasia"))).unwrap();
        assert_eq!(first, "standalone");
        assert_eq!(setup_flag(&conn), 1);

        let err = apply_setup(
            &conn,
            &input("standalone", Some("Toko B"), Some("rahasia2")),
        )
        .unwrap_err();
        assert!(err.contains("sudah selesai"), "pesan: {err}");
    }

    #[test]
    fn desktop_menolak_client_mobile() {
        let conn = test_db();
        let err = apply_setup(&conn, &input("client_mobile", None, None)).unwrap_err();
        assert!(err.contains("client_mobile"), "pesan: {err}");
        assert_eq!(setup_flag(&conn), 0);
    }

    #[test]
    fn standalone_wajib_nama_toko_dan_password_kuat() {
        let conn = test_db();
        assert!(apply_setup(&conn, &input("standalone", None, Some("rahasia"))).is_err());
        assert!(apply_setup(&conn, &input("standalone", Some("   "), Some("rahasia"))).is_err());
        assert!(apply_setup(&conn, &input("standalone", Some("Toko A"), None)).is_err());
        let err =
            apply_setup(&conn, &input("standalone", Some("Toko A"), Some("12345"))).unwrap_err();
        assert!(err.contains("minimal 6"), "pesan: {err}");
        assert_eq!(setup_flag(&conn), 0);
    }

    #[test]
    fn validasi_password() {
        assert!(validate_admin_password("12345").is_err());
        assert!(validate_admin_password("admin").is_err());
        assert!(validate_admin_password("ADMIN").is_err());
        assert!(validate_admin_password("admin123").is_ok());
        assert!(validate_admin_password("123456").is_ok());
    }

    #[test]
    fn standalone_sukses_menulis_toko_password_dan_flag() {
        let conn = test_db();
        apply_setup(&conn, &input("standalone", Some("Toko A"), Some("rahasia"))).unwrap();

        let nama: String = conn
            .query_row("SELECT nama_toko FROM toko WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(nama, "Toko A");

        let hash: String = conn
            .query_row(
                "SELECT password_hash FROM users WHERE username = 'admin'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(bcrypt::verify("rahasia", &hash).unwrap());
        assert!(!bcrypt::verify("admin", &hash).unwrap());

        let (mode, port, flag): (String, i64, i64) = conn
            .query_row(
                "SELECT mode, server_port, setup_completed FROM app_runtime_config WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(mode, "standalone");
        assert_eq!(port, 8080);
        assert_eq!(flag, 1);
    }

    #[test]
    fn server_menyimpan_port_dan_mode() {
        let conn = test_db();
        let mut inp = input("server", Some("Toko Server"), Some("rahasia"));
        inp.server_port = Some(9090);
        apply_setup(&conn, &inp).unwrap();

        let (mode, port): (String, i64) = conn
            .query_row(
                "SELECT mode, server_port FROM app_runtime_config WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(mode, "server");
        assert_eq!(port, 9090);
    }

    #[test]
    fn client_pc_tidak_menulis_toko_atau_password() {
        let conn = test_db();
        let before: String = conn
            .query_row(
                "SELECT password_hash FROM users WHERE username = 'admin'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        apply_setup(&conn, &input("client_pc", None, None)).unwrap();

        let after: String = conn
            .query_row(
                "SELECT password_hash FROM users WHERE username = 'admin'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(before, after);
        let toko: i64 = conn
            .query_row("SELECT COUNT(*) FROM toko", [], |r| r.get(0))
            .unwrap();
        assert_eq!(toko, 0);
        assert_eq!(setup_flag(&conn), 1);
    }

    #[test]
    fn mark_onboarding_tutorial_completed_sets_flag_without_touching_setup() {
        let conn = test_db();
        // Siapkan skema runtime lengkap (kolom onboarding_* ditambahkan idempotent).
        crate::db::ensure_setup_state(&conn);
        conn.execute(
            "UPDATE app_runtime_config SET setup_completed = 1 WHERE id = 1",
            [],
        )
        .unwrap();

        let before: i64 = conn
            .query_row(
                "SELECT onboarding_tutorial_completed FROM app_runtime_config WHERE id = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(before, 0, "flag tutorial harus mulai dari 0");

        mark_onboarding_tutorial_completed_db(&conn).unwrap();

        let (tutorial, setup): (i64, i64) = conn
            .query_row(
                "SELECT onboarding_tutorial_completed, setup_completed
                 FROM app_runtime_config WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(tutorial, 1, "tutorial harus ditandai selesai");
        assert_eq!(setup, 1, "setup_completed tidak boleh berubah");
    }
}
