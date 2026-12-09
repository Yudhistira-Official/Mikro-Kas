use crate::commands::lan_server_cmd::reject_client_write;
use crate::db::DbState;
/// PPN (Pajak Pertambahan Nilai) settings and calculation
/// Modes: non (0%), exclude (added on top), include (extracted from price)
use rusqlite::params;
use serde::{Deserialize, Serialize};
use tauri::State;

#[derive(Debug, Serialize, Deserialize)]
pub struct PajakSetting {
    pub ppn_mode: String, // "non", "exclude", "include"
    pub ppn_persen: f64,
}

#[derive(Debug, Serialize)]
pub struct PpnResult {
    pub ppn_amount: f64,
    pub taxable_amount: f64,
    pub grand_total: f64,
}

/// Get current PPN setting
#[tauri::command]
pub fn get_pajak_setting(state: State<DbState>) -> Result<PajakSetting, String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    conn.query_row(
        "SELECT ppn_mode, ppn_persen FROM pajak_setting WHERE id = 1",
        [],
        |row| {
            Ok(PajakSetting {
                ppn_mode: row.get(0)?,
                ppn_persen: row.get(1)?,
            })
        },
    )
    .map_err(|e| e.to_string())
}

/// Update PPN mode and rate
#[tauri::command]
pub fn update_pajak_setting(
    state: State<DbState>,
    ppn_mode: String,
    ppn_persen: f64,
) -> Result<(), String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    update_pajak_setting_internal(&conn, &ppn_mode, ppn_persen)
}

/// Validasi lalu simpan setelan PPN (jalur tulis yang sama dipakai command).
///
/// Parameters:
/// - `conn`: koneksi SQLite.
/// - `ppn_mode`: `"non"`, `"exclude"`, atau `"include"`.
/// - `ppn_persen`: tarif PPN 0-100.
///
/// Returns:
/// - `Ok(())` bila tersimpan.
/// - `Err(String)` bila perangkat Client, mode/persen tidak valid, atau penulisan gagal.
fn update_pajak_setting_internal(
    conn: &rusqlite::Connection,
    ppn_mode: &str,
    ppn_persen: f64,
) -> Result<(), String> {
    reject_client_write(conn)?;
    if !["non", "exclude", "include"].contains(&ppn_mode) {
        return Err("Mode PPN tidak valid (non/exclude/include)".into());
    }
    if ppn_persen < 0.0 || ppn_persen > 100.0 {
        return Err("PPN persen harus 0-100".into());
    }
    conn.execute(
        "UPDATE pajak_setting SET ppn_mode = ?1, ppn_persen = ?2, updated_at = datetime('now') WHERE id = 1",
        params![ppn_mode, ppn_persen],
    ).map_err(|e| e.to_string())?;
    Ok(())
}

/// Calculate PPN from subtotal based on current setting
/// - non: ppn=0
/// - exclude: ppn = subtotal_taxable * persen/100 (added on top)
/// - include: ppn = subtotal_taxable - subtotal_taxable/(1+persen/100) (extracted)
#[tauri::command]
pub fn hitung_ppn(state: State<DbState>, subtotal_taxable: f64) -> Result<PpnResult, String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    let setting = conn
        .query_row(
            "SELECT ppn_mode, ppn_persen FROM pajak_setting WHERE id = 1",
            [],
            |row| {
                Ok(PajakSetting {
                    ppn_mode: row.get(0)?,
                    ppn_persen: row.get(1)?,
                })
            },
        )
        .map_err(|e| e.to_string())?;

    let (ppn_amount, grand_total) = match setting.ppn_mode.as_str() {
        "exclude" => {
            let ppn = subtotal_taxable * (setting.ppn_persen / 100.0);
            (ppn, subtotal_taxable + ppn)
        }
        "include" => {
            let ppn = subtotal_taxable - subtotal_taxable / (1.0 + setting.ppn_persen / 100.0);
            (ppn, subtotal_taxable)
        }
        _ => (0.0, subtotal_taxable), // "non"
    };

    Ok(PpnResult {
        ppn_amount,
        taxable_amount: subtotal_taxable,
        grand_total,
    })
}

#[cfg(test)]
mod tests {
    use super::update_pajak_setting_internal;
    use rusqlite::Connection;

    /// Pesan baku penolakan tulis dari perangkat Client (lihat `lan_server_cmd`).
    const CLIENT_WRITE_ERR: &str = "Perubahan ini hanya dapat dilakukan di Server Kasir.";

    /// DB uji minimal: `pajak_setting` + `app_runtime_config` untuk menguji guard mode.
    fn setup_test_db(mode: &str) -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE pajak_setting (
                id INTEGER PRIMARY KEY DEFAULT 1,
                ppn_mode TEXT NOT NULL DEFAULT 'non',
                ppn_persen REAL NOT NULL DEFAULT 11.0,
                updated_at TEXT DEFAULT (datetime('now'))
            );
            INSERT INTO pajak_setting (id, ppn_mode, ppn_persen) VALUES (1, 'non', 11.0);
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

    /// Baca (ppn_mode, ppn_persen) baris id = 1.
    fn read_setting(conn: &Connection) -> (String, f64) {
        conn.query_row(
            "SELECT ppn_mode, ppn_persen FROM pajak_setting WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
    }

    #[test]
    fn update_pajak_setting_rejects_client_modes() {
        for mode in ["client_pc", "client_mobile"] {
            let conn = setup_test_db(mode);
            assert_eq!(
                update_pajak_setting_internal(&conn, "include", 12.0).unwrap_err(),
                CLIENT_WRITE_ERR,
                "mode {mode}"
            );
            // Penolakan tidak boleh mengubah baris yang ada.
            assert_eq!(read_setting(&conn), ("non".to_string(), 11.0), "mode {mode}");
        }
    }

    #[test]
    fn update_pajak_setting_allowed_for_server_roles() {
        for mode in ["standalone", "server"] {
            let conn = setup_test_db(mode);
            update_pajak_setting_internal(&conn, "include", 12.0).unwrap();
            assert_eq!(read_setting(&conn), ("include".to_string(), 12.0), "mode {mode}");
        }
    }

    #[test]
    fn update_pajak_setting_still_validates_input() {
        let conn = setup_test_db("standalone");
        assert_eq!(
            update_pajak_setting_internal(&conn, "salah", 11.0).unwrap_err(),
            "Mode PPN tidak valid (non/exclude/include)"
        );
        assert_eq!(
            update_pajak_setting_internal(&conn, "non", 101.0).unwrap_err(),
            "PPN persen harus 0-100"
        );
    }
}
