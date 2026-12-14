//! Control endpoint lokal (127.0.0.1) untuk CLI `mikrokas-host`.
//!
//! Desain: `docs/designs/host-headless-cli-design.md` §5. Endpoint ini terpisah
//! dari LAN Server: bind loopback pada port acak, token acak per proses, dan
//! setiap request wajib header [`CONTROL_HEADER`].
//!
//! Semua route bersifat read-only terhadap database. Satu-satunya tulisan
//! adalah token pairing sementara pada `GET /qr` (bukan data toko).

use std::net::TcpListener;

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use rusqlite::OptionalExtension;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use crate::commands::lan_server_cmd::{self, LanServerStatusView};
use crate::db::DbState;

/// Nama file penanda control endpoint di `app_data_dir()`.
pub const CONTROL_FILE: &str = "host_control.json";

/// Header wajib pada setiap request control endpoint.
pub const CONTROL_HEADER: &str = "X-MikroKas-Control";

/// State bersama handler: handle aplikasi + token proses ini.
#[derive(Clone)]
struct ControlState {
    app: AppHandle,
    token: String,
}

/// Cek header `X-MikroKas-Control` terhadap token proses (murni, tanpa I/O).
///
/// Parameters:
/// - `headers`: header request masuk.
/// - `token`: token yang ditulis ke `host_control.json`.
///
/// Returns:
/// - `true` bila header ada dan nilainya sama persis dengan `token`.
/// - `false` bila header hilang, bukan teks valid, atau token kosong/berbeda.
///
/// Side effects: tidak ada; dipakai middleware dan unit test.
pub fn control_token_matches(headers: &HeaderMap, token: &str) -> bool {
    let expected = token.trim();
    if expected.is_empty() {
        return false;
    }
    headers
        .get(CONTROL_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.trim() == expected)
        .unwrap_or(false)
}

/// Tentukan port efektif `POST /start` (murni, tanpa I/O).
///
/// Parameters:
/// - `configured`: `server_port` tersimpan dari `app_runtime_config`.
/// - `requested`: port opsional dari query string CLI (`?port=`).
///
/// Returns:
/// - Port yang diminta bila > 0, selain itu `configured` di-clamp ke 1..=65535.
///
/// Side effects: tidak ada.
fn resolve_start_port(configured: i64, requested: Option<u16>) -> u16 {
    if let Some(port) = requested.filter(|port| *port > 0) {
        return port;
    }
    configured.clamp(1, u16::MAX as i64) as u16
}

/// Jalankan control endpoint: tulis `host_control.json` lalu serve di thread sendiri.
///
/// Parameters:
/// - `app`: handle aplikasi (dipakai handler untuk akses `DbState`/LAN state).
///
/// Returns:
/// - `Ok(port)`: port loopback tempat endpoint melayani.
/// - `Err(String)`: bind/file gagal atau thread tidak bisa dibuat.
///
/// Side effects:
/// - Menulis `host_control.json` (mode 0600 di Unix) di `app_data_dir()`.
/// - Menjalankan thread dengan runtime Tokio sampai proses berakhir.
pub fn spawn(app: AppHandle) -> Result<u16, String> {
    let token = uuid::Uuid::new_v4().to_string();
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .map_err(|e| format!("gagal bind 127.0.0.1: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("gagal membaca port lokal: {e}"))?
        .port();
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("gagal set nonblocking: {e}"))?;
    write_control_file(&app, port, &token)?;

    let state = ControlState {
        app,
        token: token.clone(),
    };
    let router = Router::new()
        .route("/status", get(handle_status))
        .route("/start", post(handle_start))
        .route("/stop", post(handle_stop))
        .route("/qr", get(handle_qr))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            require_control_token,
        ))
        .with_state(state);

    std::thread::Builder::new()
        .name("mikrokas-host-control".to_string())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(e) => {
                    crate::logger::log(&format!("HOST_CONTROL: gagal membuat runtime: {e}"));
                    return;
                }
            };
            runtime.block_on(async move {
                let listener = match tokio::net::TcpListener::from_std(listener) {
                    Ok(listener) => listener,
                    Err(e) => {
                        crate::logger::log(&format!("HOST_CONTROL: listener tidak valid: {e}"));
                        return;
                    }
                };
                if let Err(e) = axum::serve(listener, router).await {
                    crate::logger::log(&format!("HOST_CONTROL: berhenti dengan error: {e}"));
                }
            });
        })
        .map_err(|e| format!("gagal menjalankan thread control: {e}"))?;
    Ok(port)
}

/// Tulis `{ port, token, pid }` ke `app_data_dir()/host_control.json`.
///
/// Returns:
/// - `Ok(PathBuf)` bila file tertulis (dan 0600 di Unix).
/// - `Err(String)` bila direktori/file tidak bisa dibuat.
///
/// Side effects: membuat direktori data bila perlu dan menulis file token.
fn write_control_file(app: &AppHandle, port: u16, token: &str) -> Result<std::path::PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("app_data_dir tidak tersedia: {e}"))?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("gagal membuat direktori data: {e}"))?;
    let path = dir.join(CONTROL_FILE);
    let payload = json!({ "port": port, "token": token, "pid": std::process::id() });
    let bytes = serde_json::to_vec_pretty(&payload).map_err(|e| e.to_string())?;
    std::fs::write(&path, bytes).map_err(|e| format!("gagal menulis {CONTROL_FILE}: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("gagal mengatur izin {CONTROL_FILE}: {e}"))?;
    }
    Ok(path)
}

/// Middleware token: tolak request tanpa header yang cocok dengan 401.
async fn require_control_token(
    State(state): State<ControlState>,
    headers: HeaderMap,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if control_token_matches(&headers, &state.token) {
        next.run(request).await
    } else {
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "Token kontrol tidak cocok; jalankan ulang aplikasi" })),
        )
            .into_response()
    }
}

/// `GET /status` → status LAN Server + mode/setup/endpoints (read-only).
async fn handle_status(State(state): State<ControlState>) -> Response {
    match status_payload(&state.app) {
        Ok(payload) => Json(payload).into_response(),
        Err(e) => error_response(e),
    }
}

/// `POST /start[?port=N]` → nyalakan LAN Server tanpa menulis `server_port`.
async fn handle_start(
    State(state): State<ControlState>,
    Query(query): Query<StartQuery>,
) -> Response {
    match start_server(&state.app, query.port) {
        Ok((running, port)) => Json(json!({ "running": running, "port": port })).into_response(),
        Err(e) => error_response(e),
    }
}

/// `POST /stop` → hentikan LAN Server + tunnel aktif.
async fn handle_stop(State(state): State<ControlState>) -> Response {
    crate::lan_server::stop_lan_server(&state.app);
    crate::lan_server::tunnel::stop_tunnel(&state.app);
    Json(json!({ "running": false })).into_response()
}

/// `GET /qr` → payload pairing + PNG base64 (token pairing sementara).
async fn handle_qr(State(state): State<ControlState>) -> Response {
    match lan_server_cmd::generate_pairing_qr_control(&state.app) {
        Ok(qr) => Json(qr).into_response(),
        Err(e) => error_response(e),
    }
}

/// Query opsional `POST /start?port=N`.
#[derive(Debug, Default, serde::Deserialize)]
struct StartQuery {
    port: Option<u16>,
}

/// Susun payload `/status` dari `build_status` + kolom config yang dibutuhkan CLI.
fn status_payload(app: &AppHandle) -> Result<Value, String> {
    let status: LanServerStatusView = lan_server_cmd::build_status(app);
    let (mode, setup_completed) = read_runtime_flags(app)?;
    let mut value = serde_json::to_value(&status).map_err(|e| e.to_string())?;
    if let Some(object) = value.as_object_mut() {
        object.insert("mode".to_string(), json!(mode));
        object.insert("setup_completed".to_string(), json!(setup_completed));
        object.insert(
            "endpoints".to_string(),
            json!(status_endpoints(&status)),
        );
    }
    Ok(value)
}

/// Endpoint LAN aktif (`http://<ip>:<port>`) untuk ditampilkan CLI.
fn status_endpoints(status: &LanServerStatusView) -> Vec<String> {
    let Some(port) = status.port else {
        return Vec::new();
    };
    lan_server_cmd::build_qr_endpoints(&status.local_ips, port as i64, None)
}

/// Baca `mode` + `setup_completed` tanpa memicu seed/`ensure_*` (read-only).
fn read_runtime_flags(app: &AppHandle) -> Result<(String, bool), String> {
    let state = app
        .try_state::<DbState>()
        .ok_or_else(|| "state database belum siap".to_string())?;
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    let row: Option<(String, i64)> = conn
        .query_row(
            "SELECT mode, setup_completed FROM app_runtime_config WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    Ok(row
        .map(|(mode, setup)| (mode, setup != 0))
        .unwrap_or_else(|| ("standalone".to_string(), false)))
}

/// Nyalakan LAN Server pada port tersimpan (atau port permintaan CLI).
///
/// Returns:
/// - `Ok((true, port_aktif))` bila server berjalan (idempoten).
/// - `Err(String)` bila prasyarat server gagal atau bind ditolak.
///
/// Side effects:
/// - Memanggil `lan_server::start_lan_server`; `server_port` di DB TIDAK diubah.
fn start_server(app: &AppHandle, requested_port: Option<u16>) -> Result<(bool, u16), String> {
    let configured = {
        let state = app
            .try_state::<DbState>()
            .ok_or_else(|| "state database belum siap".to_string())?;
        let conn = state.0.lock().map_err(|e| e.to_string())?;
        lan_server_cmd::read_server_port(&conn)
    };
    let port = resolve_start_port(configured, requested_port);
    let actual = crate::lan_server::start_lan_server(app, port)?;
    Ok((true, actual))
}

/// Response error JSON standar control endpoint.
fn error_response(message: String) -> Response {
    (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": message }))).into_response()
}

#[cfg(test)]
mod tests {
    use super::{control_token_matches, resolve_start_port, CONTROL_HEADER};
    use crate::commands::lan_server_cmd::read_server_port;
    use axum::http::{HeaderMap, HeaderValue};
    use rusqlite::{params, Connection};

    /// DB uji minimal: kolom config yang dipakai control endpoint.
    fn test_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE app_runtime_config (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                mode TEXT NOT NULL DEFAULT 'server',
                server_port INTEGER NOT NULL DEFAULT 8080,
                server_ip TEXT,
                setup_completed INTEGER NOT NULL DEFAULT 0,
                server_instance_id TEXT,
                updated_at TEXT NOT NULL DEFAULT (datetime('now'))
            );",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO app_runtime_config (id, mode, server_port)
             VALUES (1, 'server', 9091)",
            params![],
        )
        .unwrap();
        conn
    }

    /// Snapshot seluruh kolom yang bisa berubah agar tulisan tak sengaja terdeteksi.
    fn row_snapshot(conn: &Connection) -> (String, i64, Option<String>, String) {
        conn.query_row(
            "SELECT mode, server_port, server_ip, updated_at
             FROM app_runtime_config WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap()
    }

    fn headers(value: Option<&str>) -> HeaderMap {
        let mut map = HeaderMap::new();
        if let Some(value) = value {
            map.insert(CONTROL_HEADER, HeaderValue::from_str(value).unwrap());
        }
        map
    }

    #[test]
    fn control_token_matches_accepts_exact_token() {
        let token = "6f1c9a8e-3a6d-4a1c-9f4c-1f0f0c0d0e0f";
        assert!(control_token_matches(&headers(Some(token)), token));
    }

    #[test]
    fn control_token_matches_rejects_missing_or_wrong_token() {
        let token = "token-benar";
        assert!(!control_token_matches(&headers(None), token));
        assert!(!control_token_matches(&headers(Some("token-salah")), token));
        // Token kosong tidak boleh lolos walaupun header juga kosong.
        assert!(!control_token_matches(&headers(Some("")), ""));
    }

    #[test]
    fn read_server_port_reads_without_writing_row() {
        let conn = test_db();
        let before = row_snapshot(&conn);
        assert_eq!(read_server_port(&conn), 9091);
        assert_eq!(row_snapshot(&conn), before, "server_port tidak boleh berubah");
    }

    #[test]
    fn resolve_start_port_prefers_requested_then_clamps_configured() {
        assert_eq!(resolve_start_port(8080, None), 8080);
        assert_eq!(resolve_start_port(8080, Some(9091)), 9091);
        assert_eq!(resolve_start_port(0, None), 1);
        assert_eq!(resolve_start_port(70000, None), 65535);
        // Port 0 dari query diabaikan (bukan permintaan valid).
        assert_eq!(resolve_start_port(8080, Some(0)), 8080);
    }
}
