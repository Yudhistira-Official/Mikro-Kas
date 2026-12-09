//! Command IPC Client LAN (Client PC & Client Mobile Admin).

use crate::commands::user_cmd::{AuthState, User};
use crate::db::DbState;
use crate::lan_client::sync::{self, OfflineQueueStatus, SyncBatchResult};
use crate::lan_client::{
    self, CachedSessionVerdict, CatalogSyncSummary, ClientError, ClientErrorCode,
    ClientTransactionInput, ClientTransactionResult, LanLoginResponse, LowStockItem,
    MonitoringSummary, MonitoringTransactionDetail, MonitoringTransactionsPage,
    PairingVerifyResult, RuntimeSnapshot, ServerHealthResponse, ServerPairingResponse,
    ServerSessionUser,
};
use rusqlite::OptionalExtension;
use serde_json::Value;
use tauri::{AppHandle, Manager, State};

fn snapshot(state: &DbState) -> Result<RuntimeSnapshot, String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    RuntimeSnapshot::read(&conn)
}

/// Validasi alamat Server dari QR/input manual.
///
/// Parameters:
/// - `server_ip`: alamat mentah dari pengguna/QR.
///
/// Returns:
/// - `Ok(String)` alamat yang sudah di-trim.
/// - `Err(ClientError)` `invalid_payload` bila kosong atau mengandung skema/path.
fn validate_server_address(server_ip: &str) -> Result<String, ClientError> {
    let trimmed = server_ip.trim();
    if trimmed.is_empty() || trimmed.contains("://") || trimmed.contains('/') {
        return Err(ClientError::invalid_payload("Alamat server tidak valid"));
    }
    Ok(trimmed.to_string())
}

/// Nama perangkat efektif: input pengguna bila ada, selain itu nama perangkat runtime.
fn resolve_device_name(runtime: &RuntimeSnapshot, device_name: Option<&str>) -> String {
    device_name
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| runtime.device_name.clone())
}

/// Simpan IP pemenang + kredensial perangkat setelah pairing sukses.
///
/// Side effects:
/// - Menulis `server_ip`, `server_port`, `paired_server_name`, `device_secret`,
///   dan `mode = 'client_mobile'` ke `app_runtime_config`.
fn persist_pairing(
    state: &DbState,
    server_ip: &str,
    port: i64,
    response: &ServerPairingResponse,
) -> Result<(), ClientError> {
    let conn = state
        .0
        .lock()
        .map_err(|e| ClientError::invalid_payload(format!("Gagal mengunci database: {e}")))?;
    lan_client::save_pairing(
        &conn,
        server_ip,
        port,
        &response.store_name,
        &response.device_secret,
    )
    .map_err(ClientError::invalid_payload)
}

/// Terima respons pairing: tolak bila Server tidak memasangkan, lalu simpan kredensial.
fn finish_pairing(
    state: &DbState,
    server_ip: &str,
    port: i64,
    response: ServerPairingResponse,
) -> Result<PairingVerifyResult, ClientError> {
    if !response.paired {
        return Err(ClientError::device_rejected(
            "Server menolak pairing perangkat",
        ));
    }
    persist_pairing(state, server_ip, port, &response)?;
    Ok(PairingVerifyResult {
        paired: true,
        store_name: response.store_name,
        server_version: response.server_version,
    })
}

/// Baca user cache Client PC dari `app_runtime_config.cached_user_json`.
///
/// Returns:
/// - `Ok(None)` bila belum pernah login atau JSON cache rusak.
fn cached_user(state: &DbState) -> Result<Option<User>, ClientError> {
    let conn = state
        .0
        .lock()
        .map_err(|e| ClientError::invalid_payload(format!("Gagal mengunci database: {e}")))?;
    let raw: Option<String> = conn
        .query_row(
            "SELECT cached_user_json FROM app_runtime_config WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| ClientError::invalid_payload(format!("Gagal membaca cache sesi: {e}")))?
        .flatten();
    Ok(raw.and_then(|json| serde_json::from_str::<User>(&json).ok()))
}

/// Fail closed: hapus token + cache user lokal setelah Server menolak sesi.
fn fail_closed_session(
    state: &DbState,
    auth: &AuthState,
    verdict: CachedSessionVerdict,
) -> Result<(), ClientError> {
    let conn = state
        .0
        .lock()
        .map_err(|e| ClientError::invalid_payload(format!("Gagal mengunci database: {e}")))?;
    lan_client::enforce_cached_session(&conn, auth, verdict).map_err(ClientError::invalid_payload)
}

/// Terapkan identitas live Server pada sesi cache Client PC (fail closed).
///
/// Parameters:
/// - `state`: DB state; sesi cache dibaca dan dibersihkan di sini.
/// - `auth`: `AuthState` Rust yang ikut dibersihkan saat sesi tidak sah.
/// - `payload`: payload `/api/catalog/sync` (field aditif `user`).
///
/// Returns:
/// - `Ok(())` bila field `user` tidak ada (Server lama) atau identitas cocok.
/// - `Err(ClientError)` bila user dihapus (`user: null`), nonaktif, atau role
///   berubah; token/cache/AuthState sudah dibersihkan sebelum error dikembalikan.
pub(crate) fn revalidate_cached_user(
    state: &DbState,
    auth: &AuthState,
    payload: &Value,
) -> Result<(), ClientError> {
    let Some(user_value) = payload.get("user") else {
        // Server lama tanpa field `user`: autentikasi 401/403 tetap fail closed.
        return Ok(());
    };
    let Some(cached) = cached_user(state)? else {
        // Belum ada sesi cache yang perlu divalidasi.
        return Ok(());
    };

    // `user: null` (atau bentuk tak dikenal) berarti baris user sudah dihapus.
    let parsed = user_value
        .is_object()
        .then(|| serde_json::from_value::<ServerSessionUser>(user_value.clone()).ok())
        .flatten();
    let Some(server_user) = parsed else {
        return fail_closed_with(
            state,
            auth,
            CachedSessionVerdict::Revoked,
            "Akun pengguna sudah tidak ada di Server. Silakan login ulang.",
        );
    };

    // Identitas live harus merujuk baris user yang sama dengan cache sesi.
    if server_user.id != cached.id {
        return fail_closed_with(
            state,
            auth,
            CachedSessionVerdict::Revoked,
            "Sesi pengguna tidak cocok dengan Server. Silakan login ulang.",
        );
    }

    let verdict = lan_client::evaluate_cached_session(
        &cached.role,
        cached.is_active,
        &server_user.role,
        server_user.is_active.unwrap_or(true),
    );
    if verdict.is_valid() {
        return Ok(());
    }
    let message = match verdict {
        CachedSessionVerdict::RoleChanged => {
            "Role pengguna berubah di Server. Silakan login ulang."
        }
        _ => "Akun pengguna tidak aktif lagi di Server. Silakan login ulang.",
    };
    fail_closed_with(state, auth, verdict, message)
}

/// Bersihkan sesi lokal lalu kembalikan error terstruktur (fail closed).
fn fail_closed_with(
    state: &DbState,
    auth: &AuthState,
    verdict: CachedSessionVerdict,
    message: &str,
) -> Result<(), ClientError> {
    fail_closed_session(state, auth, verdict)?;
    Err(ClientError::new(
        verdict
            .error_code()
            .unwrap_or(ClientErrorCode::TokenInvalid),
        message,
    ))
}

fn transaction_result(response: &Value, uuid: String) -> ClientTransactionResult {
    ClientTransactionResult {
        client_tx_uuid: uuid,
        transaksi_id: response
            .get("transaksi_id")
            .and_then(|value| value.as_i64())
            .unwrap_or(0),
        total: response
            .get("total")
            .and_then(|value| value.as_i64())
            .unwrap_or(0),
        already_synced: response
            .get("already_synced")
            .and_then(|value| value.as_bool())
            .unwrap_or(false),
        stock_warning: response
            .get("stock_warning")
            .and_then(|value| value.as_bool())
            .unwrap_or(false),
        queued_offline: false,
    }
}

#[tauri::command]
pub async fn test_and_save_server_connection(
    state: State<'_, DbState>,
    server_ip: String,
    port: u16,
    mode: String,
) -> Result<ServerHealthResponse, String> {
    let server_ip = server_ip.trim().to_string();
    if server_ip.is_empty() || server_ip.contains("://") || server_ip.contains('/') {
        return Err("Alamat server tidak valid".into());
    }
    if port == 0 {
        return Err("Port server tidak valid".into());
    }
    if !matches!(mode.as_str(), "client_pc" | "client_mobile") {
        return Err(format!("Mode client tidak valid: {mode}"));
    }
    let base_url = format!("http://{server_ip}:{port}");
    let health = lan_client::test_connection(&base_url)
        .await
        .map_err(|e| e.message)?;
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    lan_client::save_connection(&conn, &server_ip, port, &mode, &health.store_name)?;
    Ok(health)
}

#[tauri::command]
pub async fn probe_server_health(
    server_ip: String,
    port: u16,
) -> Result<ServerHealthResponse, ClientError> {
    // Probe non-saving: tidak menyentuh database sama sekali.
    let server_ip = validate_server_address(&server_ip)?;
    if port == 0 {
        return Err(ClientError::invalid_payload("Port server tidak valid"));
    }
    let base_url = format!("http://{server_ip}:{port}");
    lan_client::test_connection(&base_url).await
}

#[tauri::command]
pub async fn verify_mobile_pairing_qr(
    state: State<'_, DbState>,
    payload_json: String,
    device_name: Option<String>,
    allow_unverified_server: Option<bool>,
) -> Result<PairingVerifyResult, ClientError> {
    let payload = lan_client::parse_pairing_payload(&payload_json)
        .map_err(ClientError::invalid_payload)?;
    let runtime = snapshot(&state).map_err(ClientError::invalid_payload)?;
    let device_name = resolve_device_name(&runtime, device_name.as_deref());
    let port = payload.port as u16;

    // Coba semua kandidat IP (maksimal 4) dan pilih Server pertama yang sah.
    let (server_ip, _health) = lan_client::probe_candidates_and_select(
        &payload.server_ip,
        &payload.candidates,
        payload.server_id.as_deref(),
        allow_unverified_server.unwrap_or(false),
        port,
    )
    .await?;

    let base_url = format!("http://{server_ip}:{port}");
    let response = lan_client::verify_pairing(
        &base_url,
        &payload.pairing_token,
        &runtime.device_id,
        &device_name,
    )
    .await?;
    finish_pairing(&state, &server_ip, payload.port, response)
}

#[tauri::command]
pub async fn verify_mobile_pairing_manual(
    state: State<'_, DbState>,
    server_ip: String,
    port: u16,
    pairing_token: String,
    device_name: Option<String>,
    allow_unverified_server: Option<bool>,
) -> Result<PairingVerifyResult, ClientError> {
    let server_ip = validate_server_address(&server_ip)?;
    if port == 0 {
        return Err(ClientError::invalid_payload("Port server tidak valid"));
    }
    let pairing_token = pairing_token.trim();
    if pairing_token.is_empty() {
        return Err(ClientError::invalid_payload("Token pairing wajib diisi"));
    }
    let runtime = snapshot(&state).map_err(ClientError::invalid_payload)?;
    let device_name = resolve_device_name(&runtime, device_name.as_deref());

    // Input manual tidak membawa `server_id`; health probe tetap memastikan
    // alamat benar-benar Server MikroKas sebelum verifikasi token.
    let (server_ip, _health) = lan_client::probe_candidates_and_select(
        &server_ip,
        &[],
        None,
        allow_unverified_server.unwrap_or(false),
        port,
    )
    .await?;

    let base_url = format!("http://{server_ip}:{port}");
    let response = lan_client::verify_pairing(
        &base_url,
        pairing_token,
        &runtime.device_id,
        &device_name,
    )
    .await?;
    finish_pairing(&state, &server_ip, port as i64, response)
}

#[tauri::command]
pub async fn lan_login(
    state: State<'_, DbState>,
    auth: State<'_, AuthState>,
    username: String,
    password: String,
) -> Result<LanLoginResponse, String> {
    let runtime = snapshot(&state)?;
    let response = lan_client::login(&runtime, username.trim(), &password)
        .await
        .map_err(|e| e.message)?;

    {
        let conn = state.0.lock().map_err(|e| e.to_string())?;
        lan_client::save_login(
            &conn,
            &auth,
            &response,
            runtime.paired_server_name.as_deref(),
        )?;
    }
    Ok(LanLoginResponse {
        user: response.user,
        expires_at: response.expires_at,
        paired_server_name: runtime.paired_server_name,
    })
}

async fn logout_impl(app: &AppHandle, state: &DbState, auth: &AuthState) -> Result<(), String> {
    let runtime = snapshot(state)?;
    if let (Ok(base_url), Ok(token)) = (runtime.base_url(), runtime.token()) {
        let _ = lan_client::logout(&base_url, token).await;
    }
    lan_client::ws_client::stop(app);
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    lan_client::clear_session(&conn, auth)
}

#[tauri::command]
pub async fn lan_logout(
    app: AppHandle,
    state: State<'_, DbState>,
    auth: State<'_, AuthState>,
) -> Result<(), String> {
    logout_impl(&app, state.inner(), auth.inner()).await
}

#[tauri::command]
pub async fn disconnect_lan_server(
    app: AppHandle,
    state: State<'_, DbState>,
    auth: State<'_, AuthState>,
) -> Result<(), String> {
    logout_impl(&app, state.inner(), auth.inner()).await?;
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    conn.execute(
        "UPDATE app_runtime_config
         SET server_ip = NULL, device_secret = NULL, paired_server_name = NULL,
             updated_at = datetime('now')
         WHERE id = 1",
        [],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub async fn sync_catalog_from_server(
    app: AppHandle,
    state: State<'_, DbState>,
    auth: State<'_, AuthState>,
) -> Result<CatalogSyncSummary, String> {
    let runtime = snapshot(&state)?;
    let base_url = runtime.base_url()?;
    let token = runtime.token()?.to_string();
    let payload = match lan_client::fetch_catalog(&base_url, &token).await {
        Ok(payload) => payload,
        Err(error) => {
            // Reconnect pertama yang ditolak Server (401/403) berarti sesi/perangkat
            // sudah dicabut atau kedaluwarsa: hapus cache sesi agar fail closed.
            if error.is_auth() {
                if let Err(clear_error) =
                    fail_closed_session(&state, &auth, CachedSessionVerdict::Revoked)
                {
                    eprintln!(
                        "LAN_CLIENT: gagal membersihkan sesi setelah '{}': {}",
                        error.message, clear_error.message
                    );
                }
            }
            return Err(error.message);
        }
    };

    // Revalidasi role/is_active user cache terhadap identitas live Server.
    revalidate_cached_user(&state, &auth, &payload).map_err(|e| e.message)?;

    let logo_dir = app
        .path()
        .app_data_dir()
        .ok()
        .map(|dir| dir.join("store_photos"));

    let mut conn = state.0.lock().map_err(|e| e.to_string())?;
    lan_client::apply_catalog(&mut conn, &payload, logo_dir.as_deref())
}

#[tauri::command]
pub async fn submit_client_transaction(
    state: State<'_, DbState>,
    input: ClientTransactionInput,
) -> Result<ClientTransactionResult, String> {
    let (uuid, payload) = lan_client::build_transaction_payload(&input)?;
    let runtime = snapshot(&state)?;
    let base_url = runtime.base_url()?;
    let token = runtime.token()?.to_string();

    match lan_client::post_transaction(&base_url, &token, &payload).await {
        Ok(response) => Ok(transaction_result(&response, uuid)),
        Err(error) => {
            let queueable = error.status.is_none()
                || matches!(error.status, Some(status) if status >= 500);
            if !queueable {
                return Err(error.message);
            }
            let payload_json = serde_json::to_string(&payload).map_err(|e| e.to_string())?;
            let conn = state.0.lock().map_err(|e| e.to_string())?;
            sync::enqueue(&conn, &uuid, &payload_json)?;
            // Estimasi dari cache lokal agar struk/UI tidak menampilkan total 0.
            let total = lan_client::estimate_offline_total(&conn, &input);
            Ok(ClientTransactionResult {
                client_tx_uuid: uuid,
                transaksi_id: 0,
                total,
                already_synced: false,
                stock_warning: false,
                queued_offline: true,
            })
        }
    }
}

#[tauri::command]
pub fn get_offline_queue_status(state: State<'_, DbState>) -> Result<OfflineQueueStatus, String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    sync::queue_status(&conn)
}

#[tauri::command]
pub async fn trigger_offline_sync(state: State<'_, DbState>) -> Result<SyncBatchResult, String> {
    let runtime = snapshot(&state)?;
    if runtime.base_url().is_err() || runtime.token().is_err() {
        return Ok(SyncBatchResult {
            auth_required: true,
            last_error: Some("Server/sesi LAN belum siap, silakan login ulang".into()),
            ..SyncBatchResult::default()
        });
    }
    lan_client::sync_offline_queue(&state, runtime).await
}

#[tauri::command]
pub async fn fetch_monitoring_summary(
    state: State<'_, DbState>,
    tanggal: Option<String>,
) -> Result<MonitoringSummary, String> {
    let runtime = snapshot(&state)?;
    let base_url = runtime.base_url()?;
    let token = runtime.token()?;
    lan_client::fetch_monitoring_summary(&base_url, token, tanggal.as_deref())
        .await
        .map_err(|e| e.message)
}

#[tauri::command]
pub async fn fetch_monitoring_transactions(
    state: State<'_, DbState>,
    tanggal: Option<String>,
    kasir_id: Option<i64>,
) -> Result<MonitoringTransactionsPage, String> {
    let runtime = snapshot(&state)?;
    let base_url = runtime.base_url()?;
    let token = runtime.token()?;
    lan_client::fetch_monitoring_transactions(&base_url, token, tanggal.as_deref(), kasir_id)
        .await
        .map_err(|e| e.message)
}

#[tauri::command]
pub async fn fetch_monitoring_transaction_detail(
    state: State<'_, DbState>,
    transaksi_id: i64,
) -> Result<MonitoringTransactionDetail, String> {
    let runtime = snapshot(&state)?;
    let base_url = runtime.base_url()?;
    let token = runtime.token()?;
    lan_client::fetch_monitoring_detail(&base_url, token, transaksi_id)
        .await
        .map_err(|e| e.message)
}

#[tauri::command]
pub async fn fetch_monitoring_low_stock(
    state: State<'_, DbState>,
) -> Result<Vec<LowStockItem>, String> {
    let runtime = snapshot(&state)?;
    let base_url = runtime.base_url()?;
    let token = runtime.token()?;
    lan_client::fetch_low_stock(&base_url, token)
        .await
        .map_err(|e| e.message)
}

#[tauri::command]
pub fn connect_monitoring_ws(
    app: AppHandle,
    state: State<'_, DbState>,
) -> Result<(), String> {
    let runtime = snapshot(&state)?;
    let url = runtime.ws_url()?;
    let token = runtime.token()?.to_string();
    lan_client::ws_client::start(&app, url, token)
}

#[tauri::command]
pub fn disconnect_monitoring_ws(app: AppHandle) -> Result<(), String> {
    lan_client::ws_client::stop(&app);
    Ok(())
}
