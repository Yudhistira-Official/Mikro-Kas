use crate::commands::lan_server_cmd::reject_client_write;
use crate::db::DbState;
/// Transaction number settings and generator
/// Generates unique formatted numbers per transaction type with optional monthly/yearly reset
use chrono::{Datelike, Local};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use tauri::State;

#[derive(Debug, Serialize)]
pub struct NomorSetting {
    pub id: i64,
    pub tipe: String,
    pub prefix: String,
    pub digit_run: i64,
    pub current_number: i64,
    pub reset_period: String,
}

#[derive(Debug, Deserialize)]
pub struct UpdateNomorSettingRequest {
    pub tipe: String,
    pub prefix: String,
    pub digit_run: i64,
    pub reset_period: String,
}

/// List all transaction number settings
#[tauri::command]
pub fn list_nomor_settings(state: State<DbState>) -> Result<Vec<NomorSetting>, String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    let mut stmt = conn.prepare(
        "SELECT id, tipe, prefix, digit_run, current_number, reset_period FROM nomor_settings ORDER BY tipe ASC"
    ).map_err(|e| e.to_string())?;

    let rows = stmt
        .query_map([], |row| {
            Ok(NomorSetting {
                id: row.get(0)?,
                tipe: row.get(1)?,
                prefix: row.get(2)?,
                digit_run: row.get(3)?,
                current_number: row.get(4)?,
                reset_period: row.get(5)?,
            })
        })
        .map_err(|e| e.to_string())?;

    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

/// Update prefix/digit/reset setting for one transaction type
#[tauri::command]
pub fn update_nomor_setting(
    state: State<DbState>,
    req: UpdateNomorSettingRequest,
) -> Result<(), String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    update_nomor_setting_internal(&conn, &req)
}

/// Validasi lalu simpan setelan nomor transaksi (jalur tulis yang sama dipakai command).
///
/// Parameters:
/// - `conn`: koneksi SQLite.
/// - `req`: tipe transaksi + prefix/digit/reset period.
///
/// Returns:
/// - `Ok(())` bila tersimpan.
/// - `Err(String)` bila perangkat Client, input tidak valid, atau penulisan gagal.
fn update_nomor_setting_internal(
    conn: &rusqlite::Connection,
    req: &UpdateNomorSettingRequest,
) -> Result<(), String> {
    reject_client_write(conn)?;
    if req.digit_run < 1 || req.digit_run > 12 {
        return Err("Digit nomor harus 1-12".into());
    }
    if !["none", "monthly", "yearly"].contains(&req.reset_period.as_str()) {
        return Err("Reset period tidak valid".into());
    }
    conn.execute(
        "UPDATE nomor_settings SET prefix = ?1, digit_run = ?2, reset_period = ?3 WHERE tipe = ?4",
        params![req.prefix, req.digit_run, req.reset_period, req.tipe],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Generate next number for transaction type and increment current_number atomically
#[tauri::command]
pub fn generate_nomor(state: State<DbState>, tipe: String) -> Result<String, String> {
    let mut conn = state.0.lock().map_err(|e| e.to_string())?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let now = Local::now();
    let year = now.year();
    let month = now.month() as i64;

    let setting = tx.query_row(
        "SELECT prefix, digit_run, current_number, reset_period, last_reset_year, last_reset_month FROM nomor_settings WHERE tipe = ?1",
        params![tipe],
        |row| Ok((
            row.get::<_, String>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, i64>(4)?,
            row.get::<_, i64>(5)?,
        ))
    ).map_err(|_| "Setting nomor tidak ditemukan".to_string())?;

    let (prefix, digit_run, current, reset_period, last_year, last_month) = setting;
    let should_reset = match reset_period.as_str() {
        "monthly" => last_year != year as i64 || last_month != month,
        "yearly" => last_year != year as i64,
        _ => false,
    };
    let next = if should_reset { 1 } else { current + 1 };

    tx.execute(
        "UPDATE nomor_settings SET current_number = ?1, last_reset_year = ?2, last_reset_month = ?3 WHERE tipe = ?4",
        params![next, year, month, tipe],
    ).map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;

    Ok(format!(
        "{}{}{:0width$}",
        prefix,
        now.format("%Y%m"),
        next,
        width = digit_run as usize
    ))
}

#[cfg(test)]
mod tests {
    use super::{update_nomor_setting_internal, UpdateNomorSettingRequest};
    use rusqlite::Connection;

    /// Pesan baku penolakan tulis dari perangkat Client (lihat `lan_server_cmd`).
    const CLIENT_WRITE_ERR: &str = "Perubahan ini hanya dapat dilakukan di Server Kasir.";

    /// DB uji minimal: `nomor_settings` + `app_runtime_config` untuk menguji guard mode.
    fn setup_test_db(mode: &str) -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE nomor_settings (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                tipe TEXT UNIQUE NOT NULL,
                prefix TEXT NOT NULL DEFAULT '',
                digit_run INTEGER NOT NULL DEFAULT 4,
                current_number INTEGER NOT NULL DEFAULT 0,
                reset_period TEXT NOT NULL DEFAULT 'none',
                last_reset_year INTEGER DEFAULT 0,
                last_reset_month INTEGER DEFAULT 0,
                created_at TEXT DEFAULT (datetime('now'))
            );
            INSERT INTO nomor_settings (tipe, prefix, digit_run, reset_period)
                VALUES ('jual', 'INV', 4, 'monthly');
            CREATE TABLE app_runtime_config (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                mode TEXT NOT NULL
            );",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO app_runtime_config (id, mode) VALUES (1, ?1)",
            [mode],
        )
        .unwrap();
        conn
    }

    /// Request ubahan untuk tipe `jual`.
    fn req_jual() -> UpdateNomorSettingRequest {
        UpdateNomorSettingRequest {
            tipe: "jual".into(),
            prefix: "FKT".into(),
            digit_run: 5,
            reset_period: "yearly".into(),
        }
    }

    /// Baca (prefix, digit_run, reset_period) baris tipe `jual`.
    fn read_jual(conn: &Connection) -> (String, i64, String) {
        conn.query_row(
            "SELECT prefix, digit_run, reset_period FROM nomor_settings WHERE tipe = 'jual'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap()
    }

    #[test]
    fn update_nomor_setting_rejects_client_modes() {
        for mode in ["client_pc", "client_mobile"] {
            let conn = setup_test_db(mode);
            assert_eq!(
                update_nomor_setting_internal(&conn, &req_jual()).unwrap_err(),
                CLIENT_WRITE_ERR,
                "mode {mode}"
            );
            // Penolakan tidak boleh mengubah baris yang ada.
            assert_eq!(
                read_jual(&conn),
                ("INV".to_string(), 4, "monthly".to_string()),
                "mode {mode}"
            );
        }
    }

    #[test]
    fn update_nomor_setting_allowed_for_server_roles() {
        for mode in ["standalone", "server"] {
            let conn = setup_test_db(mode);
            update_nomor_setting_internal(&conn, &req_jual()).unwrap();
            assert_eq!(
                read_jual(&conn),
                ("FKT".to_string(), 5, "yearly".to_string()),
                "mode {mode}"
            );
        }
    }

    #[test]
    fn update_nomor_setting_still_validates_input() {
        let conn = setup_test_db("standalone");
        let mut req = req_jual();
        req.digit_run = 0;
        assert_eq!(
            update_nomor_setting_internal(&conn, &req).unwrap_err(),
            "Digit nomor harus 1-12"
        );
        let mut req = req_jual();
        req.reset_period = "weekly".into();
        assert_eq!(
            update_nomor_setting_internal(&conn, &req).unwrap_err(),
            "Reset period tidak valid"
        );
    }
}
