//! Command IPC untuk mode runtime, LAN Server, QR pairing, dan perangkat terhubung.

use crate::commands::user_cmd::{
    require_admin, require_admin_internal, require_admin_when_logged_in, AuthState, User,
};
use crate::db::{self, DbState};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::net::Ipv4Addr;
use std::str::FromStr;
use tauri::{AppHandle, Manager, State};

// Peran perangkat ditegakkan per platform: Android hanya client_mobile, desktop tanpa client_mobile.
#[cfg(not(target_os = "android"))]
const MODE_VALID: [&str; 3] = ["standalone", "server", "client_pc"];
#[cfg(target_os = "android")]
const MODE_VALID: [&str; 1] = ["client_mobile"];

pub(crate) fn mode_allowed(mode: &str) -> bool {
    MODE_VALID.contains(&mode)
}

pub(crate) fn mode_error(mode: &str) -> String {
    format!(
        "Mode tidak valid di platform ini: {mode}. Mode yang diizinkan: {}",
        MODE_VALID.join(", ")
    )
}

#[derive(Debug, Serialize)]
pub struct RuntimeConfig {
    pub mode: String,
    pub server_port: i64,
    pub server_ip: Option<String>,
    pub device_id: String,
    pub device_name: String,
    pub paired_server_name: Option<String>,
    pub last_catalog_sync_at: Option<String>,
    pub session_expires_at: Option<String>,
    pub has_device_secret: bool,
    pub has_session_token: bool,
    pub setup_completed: bool,
}

#[derive(Debug, Serialize)]
pub struct PairedDevice {
    pub device_id: String,
    pub device_name: String,
    pub device_type: String,
    pub last_ip: Option<String>,
    pub last_seen_at: String,
    pub revoked_at: Option<String>,
    pub created_at: String,
    pub connected: bool,
}

#[derive(Debug, Serialize)]
pub struct PairingQrResponse {
    pub payload_json: String,
    pub qr_png_base64: String,
    pub expires_at: String,
    pub ttl_seconds: i64,
    pub server_ip: String,
    pub port: i64,
}

#[derive(Debug, Serialize)]
pub struct LanServerStatusView {
    pub running: bool,
    pub port: Option<u16>,
    pub local_ips: Vec<String>,
    pub primary_ip: Option<String>,
    pub connected_ws_clients: usize,
    pub paired_devices_count: i64,
}

pub(crate) fn read_runtime_config(conn: &Connection) -> Result<RuntimeConfig, String> {
    db::ensure_runtime_config(conn);
    conn.query_row(
        "SELECT mode, server_port, server_ip, device_id, device_name, paired_server_name,
                last_catalog_sync_at, session_expires_at,
                device_secret IS NOT NULL, session_token IS NOT NULL, setup_completed
         FROM app_runtime_config WHERE id = 1",
        [],
        |row| {
            Ok(RuntimeConfig {
                mode: row.get(0)?,
                server_port: row.get(1)?,
                server_ip: row.get(2)?,
                device_id: row.get(3)?,
                device_name: row.get(4)?,
                paired_server_name: row.get(5)?,
                last_catalog_sync_at: row.get(6)?,
                session_expires_at: row.get(7)?,
                has_device_secret: row.get::<_, i64>(8)? != 0,
                has_session_token: row.get::<_, i64>(9)? != 0,
                setup_completed: row.get::<_, i64>(10)? != 0,
            })
        },
    )
    .map_err(|e| e.to_string())
}

fn is_expired_timestamp(value: &str) -> bool {
    let value = value.trim();
    if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S") {
        return dt <= chrono::Utc::now().naive_utc();
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(value) {
        return dt.with_timezone(&chrono::Utc) <= chrono::Utc::now();
    }
    true
}

/// R2-N1: hidrasi `AuthState` Rust dari cache sesi Client PC yang masih valid.
pub fn restore_cached_lan_session(conn: &Connection, auth: &AuthState) {
    restore_session_from_cache(conn, auth);
}

fn hydrate_if_client_pc(conn: &Connection, auth: &AuthState, mode: &str) {
    if mode != "client_pc" {
        return;
    }
    restore_session_from_cache(conn, auth);
}

fn restore_session_from_cache(conn: &Connection, auth: &AuthState) {
    let already_logged_in = auth
        .0
        .lock()
        .map(|guard| guard.is_some())
        .unwrap_or(true);
    if already_logged_in {
        return;
    }

    let row: Option<(Option<String>, Option<String>)> = conn
        .query_row(
            "SELECT cached_user_json, session_expires_at FROM app_runtime_config WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .ok()
        .flatten();

    let Some((Some(cached_json), Some(expires_at))) = row else {
        return;
    };
    if is_expired_timestamp(&expires_at) {
        return;
    }
    if let Ok(user) = serde_json::from_str::<User>(&cached_json) {
        if user.is_active {
            if let Ok(mut guard) = auth.0.lock() {
                *guard = Some(user);
            }
        }
    }
}

#[tauri::command]
pub fn get_runtime_config(
    state: State<DbState>,
    auth: State<AuthState>,
) -> Result<RuntimeConfig, String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    db::ensure_runtime_config(&conn);
    let config = read_runtime_config(&conn)?;
    hydrate_if_client_pc(&conn, &auth, &config.mode);
    Ok(config)
}

#[tauri::command]
pub fn set_runtime_mode(
    app: AppHandle,
    state: State<DbState>,
    auth: State<AuthState>,
    mode: String,
    server_port: Option<u16>,
) -> Result<RuntimeConfig, String> {
    require_admin_when_logged_in(auth.inner())?;
    let mode = mode.trim().to_ascii_lowercase();
    if !mode_allowed(&mode) {
        return Err(mode_error(&mode));
    }
    {
        let conn = state.0.lock().map_err(|e| e.to_string())?;
        db::ensure_runtime_config(&conn);
        conn.execute(
            "UPDATE app_runtime_config
             SET mode = ?1, server_port = COALESCE(?2, server_port), updated_at = datetime('now')
             WHERE id = 1",
            params![mode, server_port.map(|p| p as i64)],
        )
        .map_err(|e| e.to_string())?;

        #[cfg(not(target_os = "android"))]
        if mode == "server" {
            db::apply_server_pragmas(&conn);
        }

        hydrate_if_client_pc(&conn, &auth, &mode);
    }

    #[cfg(not(target_os = "android"))]
    if mode != "server" {
        crate::lan_server::stop_lan_server(&app);
    }
    #[cfg(target_os = "android")]
    let _ = &app;

    let conn = state.0.lock().map_err(|e| e.to_string())?;
    read_runtime_config(&conn)
}

fn paired_devices_count(app: &AppHandle) -> i64 {
    let state = app.state::<DbState>();
    let conn = match state.0.lock() {
        Ok(conn) => conn,
        Err(_) => return 0,
    };
    conn.query_row(
        "SELECT COUNT(*) FROM lan_paired_devices WHERE revoked_at IS NULL",
        [],
        |row| row.get(0),
    )
    .unwrap_or(0)
}

fn build_status(app: &AppHandle) -> LanServerStatusView {
    let local_ips = lan_local_ips();
    let primary_ip = local_ips.first().cloned();
    let running_port = running_port(app);
    LanServerStatusView {
        running: running_port.is_some(),
        port: running_port,
        local_ips,
        primary_ip,
        connected_ws_clients: connected_ws_clients(app),
        paired_devices_count: paired_devices_count(app),
    }
}

fn lan_local_ips() -> Vec<String> {
    #[cfg(not(target_os = "android"))]
    {
        return crate::lan_server::detect_local_ipv4();
    }
    #[cfg(target_os = "android")]
    {
        Vec::new()
    }
}

fn running_port(app: &AppHandle) -> Option<u16> {
    #[cfg(not(target_os = "android"))]
    {
        use tauri::Manager;
        return app
            .try_state::<crate::lan_server::LanServerHandle>()
            .and_then(|handle| handle.running_port());
    }
    #[cfg(target_os = "android")]
    {
        let _ = app;
        None
    }
}

fn connected_ws_clients(app: &AppHandle) -> usize {
    #[cfg(not(target_os = "android"))]
    {
        use tauri::Manager;
        return app
            .try_state::<crate::lan_server::LanServerState>()
            .map(|state| state.registry.connected_count())
            .unwrap_or(0);
    }
    #[cfg(target_os = "android")]
    {
        let _ = app;
        0
    }
}

#[tauri::command]
pub fn get_lan_server_status(app: AppHandle) -> LanServerStatusView {
    build_status(&app)
}

#[tauri::command]
pub fn start_lan_server(
    app: AppHandle,
    auth: State<AuthState>,
    port: Option<u16>,
) -> Result<LanServerStatusView, String> {
    require_admin_when_logged_in(auth.inner())?;
    #[cfg(not(target_os = "android"))]
    {
        let configured_port = {
            let state = app.state::<DbState>();
            let conn = state.0.lock().map_err(|e| e.to_string())?;
            read_runtime_config(&conn)?.server_port
        };
        let target_port = port.unwrap_or(configured_port.max(1) as u16);
        let actual_port = crate::lan_server::start_lan_server(&app, target_port)?;
        // Simpan port aktual agar QR pairing dan restart berikutnya memakai port yang benar.
        {
            let state = app.state::<DbState>();
            let conn = state.0.lock().map_err(|e| e.to_string())?;
            conn.execute(
                "UPDATE app_runtime_config SET server_port = ?1, updated_at = datetime('now')
                 WHERE id = 1",
                params![actual_port as i64],
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(build_status(&app))
    }
    #[cfg(target_os = "android")]
    {
        let _ = (app, port);
        Err("LAN Server hanya tersedia di desktop (Windows/Linux/macOS)".into())
    }
}

#[tauri::command]
pub fn stop_lan_server(app: AppHandle, auth: State<AuthState>) -> Result<LanServerStatusView, String> {
    require_admin_when_logged_in(auth.inner())?;
    #[cfg(not(target_os = "android"))]
    {
        crate::lan_server::stop_lan_server(&app);
    }
    Ok(build_status(&app))
}

#[tauri::command]
pub fn generate_pairing_qr(
    state: State<DbState>,
    auth: State<AuthState>,
    server_ip: Option<String>,
) -> Result<PairingQrResponse, String> {
    #[cfg(not(target_os = "android"))]
    {
        return generate_pairing_qr_desktop(state.inner(), auth.inner(), server_ip);
    }
    #[cfg(target_os = "android")]
    {
        let _ = (state, auth, server_ip);
        Err("QR pairing hanya tersedia pada mode Server di desktop".into())
    }
}

#[cfg(not(target_os = "android"))]
fn generate_pairing_qr_desktop(
    state: &DbState,
    auth: &AuthState,
    server_ip: Option<String>,
) -> Result<PairingQrResponse, String> {
    require_admin_internal(auth)?;
    let user_id = auth
        .0
        .lock()
        .map_err(|e| e.to_string())?
        .as_ref()
        .map(|user| user.id);

    let local_ips = lan_local_ips();
    let selected_ip = match server_ip.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(ip) => {
            Ipv4Addr::from_str(ip).map_err(|_| format!("IP tidak valid: {ip}"))?;
            if !local_ips.is_empty() && !local_ips.iter().any(|local| local == ip) {
                return Err(format!("IP {ip} bukan IP LAN perangkat ini"));
            }
            ip.to_string()
        }
        None => local_ips
            .first()
            .cloned()
            .ok_or_else(|| "Tidak ada IPv4 LAN aktif yang terdeteksi".to_string())?,
    };

    let conn = state.0.lock().map_err(|e| e.to_string())?;
    db::ensure_runtime_config(&conn);
    let port: i64 = conn
        .query_row("SELECT server_port FROM app_runtime_config WHERE id = 1", [], |row| {
            row.get(0)
        })
        .unwrap_or(8080);

    let (pairing_token, expires_at) = crate::lan_server::auth::create_pairing_token(
        &conn,
        user_id,
        crate::lan_server::auth::PAIRING_TTL_SECONDS,
    )
    .map_err(|e| e.message)?;

    let payload = serde_json::json!({
        "app": "mikrokas",
        "server_ip": selected_ip,
        "port": port,
        "pairing_token": pairing_token,
    });
    let payload_json = serde_json::to_string(&payload).map_err(|e| e.to_string())?;
    let qr_png_base64 = crate::qris::generate_qr_image_base64(&payload_json)
        .map_err(|e| format!("Gagal membuat QR: {e:?}"))?;

    Ok(PairingQrResponse {
        payload_json,
        qr_png_base64,
        expires_at,
        ttl_seconds: crate::lan_server::auth::PAIRING_TTL_SECONDS,
        server_ip: selected_ip,
        port,
    })
}

#[tauri::command]
pub fn list_paired_devices(
    app: AppHandle,
    auth: State<AuthState>,
) -> Result<Vec<PairedDevice>, String> {
    require_admin_when_logged_in(auth.inner())?;
    let state = app.state::<DbState>();
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare(
            "SELECT device_id, device_name, device_type, last_ip, last_seen_at,
                    revoked_at, created_at
             FROM lan_paired_devices ORDER BY last_seen_at DESC, created_at DESC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, String>(6)?,
            ))
        })
        .map_err(|e| e.to_string())?;

    let mut devices = Vec::new();
    for row in rows {
        let (device_id, device_name, device_type, last_ip, last_seen_at, revoked_at, created_at) =
            row.map_err(|e| e.to_string())?;
        let connected = is_device_connected(&app, &device_id);
        devices.push(PairedDevice {
            device_id,
            device_name,
            device_type,
            last_ip,
            last_seen_at,
            revoked_at,
            created_at,
            connected,
        });
    }
    Ok(devices)
}

fn is_device_connected(app: &AppHandle, device_id: &str) -> bool {
    #[cfg(not(target_os = "android"))]
    {
        use tauri::Manager;
        return app
            .try_state::<crate::lan_server::LanServerState>()
            .map(|state| state.registry.is_connected(device_id))
            .unwrap_or(false);
    }
    #[cfg(target_os = "android")]
    {
        let _ = (app, device_id);
        false
    }
}

#[tauri::command]
pub fn revoke_paired_device(
    app: AppHandle,
    state: State<DbState>,
    auth: State<AuthState>,
    device_id: String,
) -> Result<(), String> {
    require_admin(&auth)?;
    let device_id = device_id.trim().to_string();
    if device_id.is_empty() {
        return Err("device_id wajib diisi".into());
    }

    #[cfg(not(target_os = "android"))]
    {
        let mut conn = state.0.lock().map_err(|e| e.to_string())?;
        crate::lan_server::auth::revoke_device_records(&mut conn, &device_id)
            .map_err(|e| e.message)?;
        drop(conn);
        use tauri::Manager;
        if let Some(lan_state) = app.try_state::<crate::lan_server::LanServerState>() {
            lan_state.registry.disconnect(&device_id);
        }
    }
    #[cfg(target_os = "android")]
    {
        let mut conn = state.0.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        tx.execute(
            "UPDATE lan_paired_devices SET revoked_at = datetime('now')
             WHERE device_id = ?1 AND revoked_at IS NULL",
            params![device_id],
        )
        .map_err(|e| e.to_string())?;
        tx.execute(
            "UPDATE lan_sessions SET revoked_at = datetime('now')
             WHERE device_id = ?1 AND revoked_at IS NULL",
            params![device_id],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        let _ = &app;
    }

    Ok(())
}
