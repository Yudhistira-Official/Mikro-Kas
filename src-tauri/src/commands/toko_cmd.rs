use crate::commands::lan_server_cmd::reject_client_write;
use crate::db::DbState;
use crate::lan_client::LOGO_MAX_BYTES;
use crate::logger;
use crate::models::toko::{Toko, TokoInput};
use rusqlite::params;
use tauri::{AppHandle, Manager, State};

/// Batas ukuran foto QRIS statis (2 MB). Foto ini hanya disimpan lokal dan
/// tidak ikut disinkronkan ke katalog LAN, jadi batasnya terpisah dari logo.
const QRIS_FOTO_MAX_BYTES: usize = 2 * 1024 * 1024;

/// Pastikan kolom media toko tersedia pada DB lama.
///
/// `updated_at` ikut dipastikan karena upsert foto QRIS memakainya sebagai jejak waktu.
fn ensure_toko_logo(conn: &rusqlite::Connection) {
    crate::db::ensure_column(conn, "toko", "logo_path", "TEXT");
    crate::db::ensure_column(conn, "toko", "updated_at", "TEXT");
}

/// Validasi ukuran logo terhadap batas bersama katalog LAN (`lan_client::LOGO_MAX_BYTES`).
///
/// Parameters:
/// - `bytes_len`: panjang byte logo setelah decode base64.
///
/// Returns:
/// - `Ok(())` bila 1..=200 KB.
/// - `Err(String)` berisi pesan Indonesia bila kosong atau melebihi 200 KB.
fn validate_logo_size(bytes_len: usize) -> Result<(), String> {
    if bytes_len == 0 {
        return Err("File logo kosong".into());
    }
    if bytes_len > LOGO_MAX_BYTES {
        return Err(format!(
            "Ukuran logo maksimal 200 KB ({} byte)",
            LOGO_MAX_BYTES
        ));
    }
    Ok(())
}

fn map_toko(row: &rusqlite::Row<'_>) -> rusqlite::Result<Toko> {
    Ok(Toko {
        id: row.get(0)?,
        nama_toko: row.get(1)?,
        qris_statis: row.get(2)?,
        qris_foto_path: row.get(3)?,
        logo_path: row.get(4).ok().flatten(),
        created_at: row.get(5)?,
        alamat: row.get(6).ok(),
        telepon: row.get(7).ok(),
        email: row.get(8).ok(),
        website: row.get(9).ok(),
        npwp: row.get(10).ok(),
        deskripsi: row.get(11).ok(),
    })
}

const TOKO_SELECT: &str = "SELECT id, nama_toko, qris_statis, qris_foto_path, logo_path, created_at,
        alamat, telepon, email, website, npwp, deskripsi
     FROM toko WHERE id = 1";

#[tauri::command]
pub fn get_toko(state: State<DbState>) -> Result<Option<Toko>, String> {
    logger::log("COMMAND: get_toko dipanggil");
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    ensure_toko_logo(&conn);
    let mut stmt = conn.prepare(TOKO_SELECT).map_err(|e| {
        logger::log(&format!("COMMAND: get_toko prepare error = {e}"));
        e.to_string()
    })?;
    let toko = stmt.query_row([], map_toko).ok();
    logger::log(&format!(
        "COMMAND: get_toko selesai, toko_found = {:?}",
        toko.is_some()
    ));
    Ok(toko)
}

#[tauri::command]
pub fn save_toko(state: State<DbState>, input: TokoInput) -> Result<Toko, String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    save_toko_internal(&conn, input)
}

/// Simpan identitas toko ke baris id = 1 (jalur tulis yang sama dipakai command).
///
/// Parameters:
/// - `conn`: koneksi SQLite.
/// - `input`: data toko dari form.
///
/// Returns:
/// - `Ok(Toko)` baris toko terbaru.
/// - `Err(String)` bila perangkat Client atau penulisan gagal.
fn save_toko_internal(conn: &rusqlite::Connection, input: TokoInput) -> Result<Toko, String> {
    ensure_toko_logo(conn);
    reject_client_write(conn)?;
    conn.execute(
        "INSERT INTO toko (id, nama_toko, qris_statis, qris_foto_path, logo_path, alamat, telepon, email, website, npwp, deskripsi)
         VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT(id) DO UPDATE SET
           nama_toko=excluded.nama_toko,
           qris_statis=excluded.qris_statis,
           qris_foto_path=excluded.qris_foto_path,
           logo_path=COALESCE(excluded.logo_path, toko.logo_path),
           alamat=excluded.alamat,
           telepon=excluded.telepon,
           email=excluded.email,
           website=excluded.website,
           npwp=excluded.npwp,
           deskripsi=excluded.deskripsi",
        params![
            input.nama_toko,
            input.qris_statis,
            input.qris_foto_path,
            input.logo_path,
            input.alamat,
            input.telepon,
            input.email,
            input.website,
            input.npwp,
            input.deskripsi
        ],
    )
    .map_err(|e| e.to_string())?;
    let mut stmt = conn.prepare(TOKO_SELECT).map_err(|e| e.to_string())?;
    stmt.query_row([], map_toko)
        .map_err(|e| format!("Gagal membaca toko: {e}"))
}

/// Simpan gambar QRIS toko (base64, tanpa prefix data-URL).
#[tauri::command]
pub fn save_toko_foto(
    app: AppHandle,
    state: State<DbState>,
    foto_base64: String,
) -> Result<String, String> {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(foto_base64.trim())
        .map_err(|e| format!("Base64 foto tidak valid: {e}"))?;
    if bytes.len() > QRIS_FOTO_MAX_BYTES {
        return Err("Ukuran gambar QRIS melebihi 2MB".into());
    }
    // Tolak lebih awal agar perangkat Client tidak menulis file lokal sama sekali.
    {
        let conn = state.0.lock().map_err(|e| e.to_string())?;
        ensure_toko_logo(&conn);
        reject_client_write(&conn)?;
    }
    let app_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Gagal akses app_data_dir: {e}"))?;
    let foto_dir = app_dir.join("store_photos");
    std::fs::create_dir_all(&foto_dir).map_err(|e| format!("Gagal buat dir foto: {e}"))?;
    let file_path = foto_dir.join("qris.jpg");
    std::fs::write(&file_path, bytes).map_err(|e| format!("Gagal simpan foto QRIS: {e}"))?;
    let path = file_path.to_string_lossy().to_string();
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    upsert_toko_qris_foto(&conn, &path)?;
    Ok(path)
}

/// Simpan path foto QRIS ke baris toko id = 1, membuat barisnya bila belum ada.
///
/// Parameters:
/// - `conn`: koneksi SQLite.
/// - `path`: path absolut file foto QRIS.
///
/// Returns:
/// - `Ok(())` bila baris dibuat/diperbarui.
/// - `Err(String)` bila perangkat Client atau penulisan gagal.
///
/// Side effects:
/// - Membuat `toko` id = 1 dengan `nama_toko = 'Toko Saya'` bila belum ada.
/// - Baris yang sudah ada hanya diubah pada `qris_foto_path` dan `updated_at`.
fn upsert_toko_qris_foto(conn: &rusqlite::Connection, path: &str) -> Result<(), String> {
    ensure_toko_logo(conn);
    reject_client_write(conn)?;
    conn.execute(
        "INSERT INTO toko (id, nama_toko, qris_foto_path, updated_at)
         VALUES (1, 'Toko Saya', ?1, datetime('now'))
         ON CONFLICT(id) DO UPDATE SET
           qris_foto_path = excluded.qris_foto_path,
           updated_at = datetime('now')",
        [path],
    )
    .map_err(|e| format!("Gagal menyimpan path foto QRIS: {e}"))?;
    Ok(())
}

/// Simpan logo perusahaan (base64). Dipakai di Data Perusahaan & Login.
#[tauri::command]
pub fn save_toko_logo(
    app: AppHandle,
    state: State<DbState>,
    foto_base64: String,
) -> Result<String, String> {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(foto_base64.trim())
        .map_err(|e| format!("Base64 logo tidak valid: {e}"))?;
    // Batas logo memakai konstanta bersama katalog LAN (200 KB), bukan 2 MB lokal.
    validate_logo_size(bytes.len())?;
    // Tolak lebih awal agar perangkat Client tidak menulis file lokal sama sekali.
    {
        let conn = state.0.lock().map_err(|e| e.to_string())?;
        ensure_toko_logo(&conn);
        reject_client_write(&conn)?;
    }
    let app_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Gagal akses app_data_dir: {e}"))?;
    let foto_dir = app_dir.join("store_photos");
    std::fs::create_dir_all(&foto_dir).map_err(|e| format!("Gagal buat dir logo: {e}"))?;
    // Deteksi ekstensi sederhana dari magic bytes
    let ext = if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
        "png"
    } else if bytes.starts_with(&[0x47, 0x49, 0x46]) {
        "gif"
    } else if bytes.len() > 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "webp"
    } else {
        "jpg"
    };
    let file_path = foto_dir.join(format!("logo.{ext}"));
    std::fs::write(&file_path, &bytes).map_err(|e| format!("Gagal simpan logo: {e}"))?;
    let path = file_path.to_string_lossy().to_string();
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    apply_toko_logo_path(&conn, &path)?;
    Ok(path)
}

/// Tulis path logo ke baris toko id = 1 (jalur tulis yang sama dipakai command).
///
/// Parameters:
/// - `conn`: koneksi SQLite.
/// - `path`: path absolut file logo.
///
/// Returns:
/// - `Ok(())` bila path tersimpan.
/// - `Err(String)` bila perangkat Client atau penulisan gagal.
fn apply_toko_logo_path(conn: &rusqlite::Connection, path: &str) -> Result<(), String> {
    ensure_toko_logo(conn);
    reject_client_write(conn)?;
    // Pastikan baris toko ada
    let _ = conn.execute(
        "INSERT INTO toko (id, nama_toko) VALUES (1, 'Toko')
         ON CONFLICT(id) DO NOTHING",
        [],
    );
    conn.execute("UPDATE toko SET logo_path = ?1 WHERE id = 1", [path])
        .map_err(|e| format!("Gagal menyimpan path logo: {e}"))?;
    Ok(())
}

/// Hapus logo perusahaan (file + kolom DB).
#[tauri::command]
pub fn clear_toko_logo(state: State<DbState>) -> Result<(), String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    ensure_toko_logo(&conn);
    let path: Option<String> = conn
        .query_row("SELECT logo_path FROM toko WHERE id = 1", [], |row| row.get(0))
        .ok()
        .flatten();
    if let Some(p) = path {
        let _ = std::fs::remove_file(&p);
    }
    conn.execute("UPDATE toko SET logo_path = NULL WHERE id = 1", [])
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        apply_toko_logo_path, save_toko_internal, upsert_toko_qris_foto, validate_logo_size,
        TokoInput,
    };
    use rusqlite::Connection;

    /// Pesan baku penolakan tulis dari perangkat Client (lihat `lan_server_cmd`).
    const CLIENT_WRITE_ERR: &str = "Perubahan ini hanya dapat dilakukan di Server Kasir.";

    /// DB uji minimal: tabel `toko` dan opsional `app_runtime_config` untuk menguji guard mode.
    ///
    /// `toko` sengaja dibuat tanpa kolom `logo_path` agar `ensure_toko_logo` ikut teruji.
    fn setup_test_db(mode: Option<&str>) -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE toko (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                nama_toko TEXT NOT NULL,
                qris_statis TEXT,
                qris_foto_path TEXT,
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                alamat TEXT,
                telepon TEXT,
                email TEXT,
                website TEXT,
                npwp TEXT,
                deskripsi TEXT
            );",
        )
        .unwrap();
        if let Some(mode) = mode {
            conn.execute_batch(
                "CREATE TABLE app_runtime_config (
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
        }
        conn
    }

    /// Input toko minimal untuk menguji jalur tulis `save_toko`.
    fn toko_input(nama: &str) -> TokoInput {
        TokoInput {
            nama_toko: nama.into(),
            qris_statis: None,
            qris_foto_path: None,
            logo_path: None,
            alamat: None,
            telepon: None,
            email: None,
            website: None,
            npwp: None,
            deskripsi: None,
        }
    }

    /// Baca (nama_toko, qris_foto_path) baris id = 1.
    fn read_nama_dan_qris(conn: &Connection) -> (String, Option<String>) {
        conn.query_row(
            "SELECT nama_toko, qris_foto_path FROM toko WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
    }

    #[test]
    fn upsert_qris_foto_creates_row_when_toko_missing() {
        let conn = setup_test_db(Some("standalone"));
        upsert_toko_qris_foto(&conn, "/data/qris.jpg").unwrap();

        let (nama, path) = read_nama_dan_qris(&conn);
        assert_eq!(nama, "Toko Saya");
        assert_eq!(path.as_deref(), Some("/data/qris.jpg"));
    }

    #[test]
    fn upsert_qris_foto_preserves_existing_nama_toko() {
        let conn = setup_test_db(Some("standalone"));
        conn.execute(
            "INSERT INTO toko (id, nama_toko) VALUES (1, 'Warung Budi')",
            [],
        )
        .unwrap();

        upsert_toko_qris_foto(&conn, "/data/qris2.jpg").unwrap();

        let (nama, path) = read_nama_dan_qris(&conn);
        assert_eq!(nama, "Warung Budi");
        assert_eq!(path.as_deref(), Some("/data/qris2.jpg"));
    }

    #[test]
    fn validate_logo_size_uses_shared_logo_max_bytes() {
        let max = crate::lan_client::LOGO_MAX_BYTES;
        assert_eq!(max, 200 * 1024);
        assert!(validate_logo_size(1).is_ok());
        assert!(validate_logo_size(max).is_ok());

        let err = validate_logo_size(max + 1).unwrap_err();
        assert!(err.contains("200 KB"), "pesan harus menyebut 200 KB: {err}");
        assert_eq!(validate_logo_size(0).unwrap_err(), "File logo kosong");
    }

    #[test]
    fn toko_writes_reject_client_modes() {
        for mode in ["client_pc", "client_mobile"] {
            let conn = setup_test_db(Some(mode));
            assert_eq!(
                save_toko_internal(&conn, toko_input("Toko")).unwrap_err(),
                CLIENT_WRITE_ERR,
                "save_toko mode {mode}"
            );
            assert_eq!(
                upsert_toko_qris_foto(&conn, "/data/qris.jpg").unwrap_err(),
                CLIENT_WRITE_ERR,
                "save_toko_foto mode {mode}"
            );
            assert_eq!(
                apply_toko_logo_path(&conn, "/data/logo.png").unwrap_err(),
                CLIENT_WRITE_ERR,
                "save_toko_logo mode {mode}"
            );

            // Penolakan tidak boleh menyisakan tulisan apa pun.
            let count: i64 = conn
                .query_row("SELECT COUNT(*) FROM toko", [], |row| row.get(0))
                .unwrap();
            assert_eq!(count, 0, "mode {mode} tidak boleh menulis baris toko");
        }
    }

    #[test]
    fn toko_writes_allowed_for_server_roles() {
        for mode in ["standalone", "server"] {
            let conn = setup_test_db(Some(mode));
            save_toko_internal(&conn, toko_input("Toko Server")).unwrap();
            upsert_toko_qris_foto(&conn, "/data/qris.jpg").unwrap();
            apply_toko_logo_path(&conn, "/data/logo.png").unwrap();

            let (nama, path) = read_nama_dan_qris(&conn);
            assert_eq!(nama, "Toko Server", "mode {mode}");
            assert_eq!(path.as_deref(), Some("/data/qris.jpg"), "mode {mode}");
        }
    }
}
