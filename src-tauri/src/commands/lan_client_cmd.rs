//! Command IPC Client LAN (Client PC & Client Mobile Admin).

use crate::commands::user_cmd::{AuthState, User};
use crate::db::DbState;
use crate::lan_client::sync::{self, OfflineQueueStatus, SyncBatchResult};
use crate::lan_client::{
    self, normalize_endpoint_url, CachedSessionVerdict, CatalogSyncSummary, ClientError,
    ClientErrorCode, ClientTransactionInput, ClientTransactionResult, LanLoginResponse, LowStockItem,
    MonitoringSummary, MonitoringTopProduct, MonitoringTransactionDetail,
    MonitoringTransactionsPage,
    PairingVerifyResult, RuntimeSnapshot, ServerHealthResponse, ServerPairingResponse,
    ServerSessionUser, MAX_ENDPOINT_CANDIDATES,
};
use rusqlite::OptionalExtension;
use serde_json::Value;
use std::future::Future;
use tauri::{AppHandle, Manager, State};

fn snapshot(state: &DbState) -> Result<RuntimeSnapshot, String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    RuntimeSnapshot::read(&conn)
}

/// Cari endpoint alternatif yang sehat setelah endpoint aktif gagal jaringan.
///
/// Parameters:
/// - `app`: AppHandle untuk restart listener WS bila sedang aktif; `None` pada test.
/// - `state`: DB state untuk menyimpan pemenang failover.
/// - `runtime`: snapshot berisi daftar endpoint yang diketahui.
/// - `failed_url`: endpoint yang baru saja gagal (dikecualikan).
///
/// Returns:
/// - `Some(url)` bila ada alternatif sehat; `active_endpoint_url` sudah diperbarui.
/// - `None` bila tidak ada kandidat atau semua alternatif gagal.
///
/// Side effects:
/// - Menulis `active_endpoint_url`, `server_ip`, `server_port` bila failover sukses.
/// - Me-restart listener WS yang sedang berjalan agar langsung memakai URL baru.
async fn failover_endpoint(
    app: Option<&AppHandle>,
    state: &DbState,
    runtime: &RuntimeSnapshot,
    failed_url: &str,
) -> Option<String> {
    let alternates: Vec<String> = runtime
        .all_endpoints()
        .into_iter()
        .filter(|url| url != failed_url)
        .collect();
    if alternates.is_empty() {
        return None;
    }
    let (winner, _) = lan_client::probe_endpoints_and_select(&alternates, None, true)
        .await
        .ok()?;
    {
        let conn = state.0.lock().ok()?;
        if let Err(error) = lan_client::update_active_endpoint(&conn, &winner) {
            eprintln!("LAN_CLIENT: gagal menyimpan failover endpoint: {error}");
            return None;
        }
    }
    if let Some(app) = app {
        if let (Ok(ws_url), Ok(token)) =
            (lan_client::http_to_ws_url(&winner), runtime.token())
        {
            if let Err(error) =
                lan_client::ws_client::restart_if_running(app, ws_url, token.to_string())
            {
                eprintln!("LAN_CLIENT: gagal restart WS setelah failover: {error}");
            }
        }
    }
    Some(winner)
}

/// True hanya untuk kegagalan transport/timeout; status HTTP apa pun tidak retry.
///
/// Parameters:
/// - `error`: error klien LAN dari percobaan pertama.
fn is_retryable_transport_error(error: &ClientError) -> bool {
    error.status.is_none()
}

/// Jalankan permintaan sekali, lalu retry satu kali ke endpoint alternatif hanya
/// untuk kegagalan transport (`status == None`).
///
/// Parameters:
/// - `app`: AppHandle untuk restart WS saat failover; `None` pada test murni.
/// - `request`: closure yang menerima URL owning dan menghasilkan future permintaan.
///
/// Returns:
/// - Hasil permintaan pertama bila sukses; hasil retry bila sukses; error terakhir.
/// - Error HTTP (401/403/429/5xx) TIDAK pernah memicu failover.
async fn with_failover<T, F, Fut>(
    app: Option<&AppHandle>,
    state: &DbState,
    runtime: &RuntimeSnapshot,
    base_url: &str,
    mut request: F,
) -> Result<T, ClientError>
where
    F: FnMut(String) -> Fut,
    Fut: Future<Output = Result<T, ClientError>>,
{
    match request(base_url.to_string()).await {
        Ok(value) => Ok(value),
        Err(error) if is_retryable_transport_error(&error) => {
            if let Some(winner) = failover_endpoint(app, state, runtime, base_url).await {
                request(winner).await
            } else {
                Err(error)
            }
        }
        Err(error) => Err(error),
    }
}

/// Validasi dan normalisasi alamat Server dari QR/input manual.
///
/// Parameters:
/// - `server_ip`: URL penuh (`http://`/`https://`) atau host/IP mentah.
/// - `port`: port default untuk host tanpa skema; `0` dibolehkan untuk URL penuh.
///
/// Returns:
/// - `Ok(String)` origin bersih tanpa trailing slash.
/// - `Err(ClientError::invalid_payload)` bila alamat kosong/malformed.
fn validate_server_address(server_ip: &str, port: u16) -> Result<String, ClientError> {
    let default_port = if port > 0 { Some(port) } else { None };
    normalize_endpoint_url(server_ip, default_port)
}

/// Nama perangkat efektif: input pengguna bila ada, selain itu nama perangkat runtime.
fn resolve_device_name(runtime: &RuntimeSnapshot, device_name: Option<&str>) -> String {
    device_name
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| runtime.device_name.clone())
}

/// Simpan endpoint pemenang + kandidat + kredensial setelah pairing sukses.
///
/// Side effects:
/// - Menulis `active_endpoint_url`, `server_endpoints_json`, `server_ip`,
///   `server_port`, `paired_server_name`, `device_secret`, dan mode client.
fn persist_pairing(
    state: &DbState,
    winner_url: &str,
    endpoints: &[String],
    response: &ServerPairingResponse,
) -> Result<(), ClientError> {
    let conn = state
        .0
        .lock()
        .map_err(|e| ClientError::invalid_payload(format!("Gagal mengunci database: {e}")))?;
    lan_client::save_pairing_with_endpoints(
        &conn,
        winner_url,
        endpoints,
        &response.store_name,
        &response.device_secret,
    )
    .map_err(ClientError::invalid_payload)
}

/// Terima respons pairing: tolak bila Server tidak memasangkan, lalu simpan kredensial.
fn finish_pairing(
    state: &DbState,
    winner_url: &str,
    endpoints: &[String],
    response: ServerPairingResponse,
) -> Result<PairingVerifyResult, ClientError> {
    if !response.paired {
        return Err(ClientError::device_rejected(
            "Server menolak pairing perangkat",
        ));
    }
    persist_pairing(state, winner_url, endpoints, &response)?;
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
    let base_url = validate_server_address(&server_ip, port).map_err(|error| error.message)?;
    if !matches!(mode.as_str(), "client_pc" | "client_mobile") {
        return Err(format!("Mode client tidak valid: {mode}"));
    }
    let health = lan_client::test_connection(&base_url)
        .await
        .map_err(|e| e.message)?;
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    lan_client::save_connection_with_endpoint(&conn, &base_url, &mode, &health.store_name)?;
    Ok(health)
}

#[tauri::command]
pub async fn probe_server_health(
    server_ip: String,
    port: u16,
) -> Result<ServerHealthResponse, ClientError> {
    // Probe non-saving: tidak menyentuh database sama sekali.
    // Menerima URL penuh (port diabaikan) ataupun IP/host + port.
    let base_url = validate_server_address(&server_ip, port)?;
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

    // Probe semua kandidat (maksimal 6 URL) dan langsung pakai pemenang sehat.
    let endpoints = lan_client::dedupe_candidate_endpoints(
        &payload.server_ip,
        port,
        &payload.candidates,
        &payload.endpoints,
        MAX_ENDPOINT_CANDIDATES,
    );
    let (winner_url, _health) = lan_client::probe_endpoints_and_select(
        &endpoints,
        payload.server_id.as_deref(),
        allow_unverified_server.unwrap_or(false),
    )
    .await?;

    let response = lan_client::verify_pairing(
        &winner_url,
        &payload.pairing_token,
        &runtime.device_id,
        &device_name,
    )
    .await?;
    finish_pairing(&state, &winner_url, &endpoints, response)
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
    let base_url = validate_server_address(&server_ip, port)?;
    let pairing_token = pairing_token.trim();
    if pairing_token.is_empty() {
        return Err(ClientError::invalid_payload("Token pairing wajib diisi"));
    }
    let runtime = snapshot(&state).map_err(ClientError::invalid_payload)?;
    let device_name = resolve_device_name(&runtime, device_name.as_deref());

    // Input manual tidak membawa `server_id`; health probe tetap memastikan
    // alamat benar-benar Server MikroKas sebelum verifikasi token.
    let (winner_url, _health) = lan_client::probe_endpoints_and_select(
        &[base_url.clone()],
        None,
        allow_unverified_server.unwrap_or(false),
    )
    .await?;

    let response = lan_client::verify_pairing(
        &winner_url,
        pairing_token,
        &runtime.device_id,
        &device_name,
    )
    .await?;
    finish_pairing(&state, &winner_url, &[winner_url.clone()], response)
}

#[tauri::command]
pub async fn lan_login(
    app: AppHandle,
    state: State<'_, DbState>,
    auth: State<'_, AuthState>,
    username: String,
    password: String,
) -> Result<LanLoginResponse, String> {
    let runtime = snapshot(&state)?;
    let username = username.trim().to_string();
    let response = {
        let runtime = runtime.clone();
        with_failover(Some(&app), &state, &runtime, &runtime.base_url()?, |base_url| {
            let runtime = runtime.clone();
            let username = username.clone();
            let password = password.clone();
            async move {
                let mut attempt = runtime;
                attempt.active_endpoint_url = Some(base_url);
                lan_client::login(&attempt, &username, &password).await
            }
        })
        .await
        .map_err(|error| error.message)?
    };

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
             active_endpoint_url = NULL, server_endpoints_json = NULL,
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
    let token = runtime.token()?.to_string();
    let payload = with_failover(Some(&app), &state, &runtime, &runtime.base_url()?, |base_url| {
        let token = token.clone();
        async move { lan_client::fetch_catalog(&base_url, &token).await }
    })
    .await;
    let payload = match payload {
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
    app: AppHandle,
    state: State<'_, DbState>,
    input: ClientTransactionInput,
) -> Result<ClientTransactionResult, String> {
    let (uuid, payload) = lan_client::build_transaction_payload(&input)?;
    let runtime = snapshot(&state)?;
    let token = runtime.token()?.to_string();

    // Transport error mencoba failover dulu sebelum transaksi dimasukkan antrean offline.
    let response = with_failover(Some(&app), &state, &runtime, &runtime.base_url()?, |base_url| {
        let token = token.clone();
        let payload = payload.clone();
        async move { lan_client::post_transaction(&base_url, &token, &payload).await }
    })
    .await;
    match response {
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
    app: AppHandle,
    state: State<'_, DbState>,
    tanggal: Option<String>,
) -> Result<MonitoringSummary, String> {
    let runtime = snapshot(&state)?;
    let token = runtime.token()?.to_string();
    with_failover(Some(&app), &state, &runtime, &runtime.base_url()?, |base_url| {
        let token = token.clone();
        let tanggal = tanggal.clone();
        async move { lan_client::fetch_monitoring_summary(&base_url, &token, tanggal.as_deref()).await }
    })
    .await
    .map_err(|error| error.message)
}

/// Ambil produk terlaris untuk tab Ringkasan monitoring.
///
/// Parameters:
/// - `tanggal`: tanggal `YYYY-MM-DD`; `None` berarti hari ini di server.
/// - `limit`: jumlah item maksimum; `None` berarti default server (5).
///
/// Returns:
/// - `Ok(Vec<MonitoringTopProduct>)` terurut qty DESC.
/// - `Err(String)` pesan kesalahan ramah dari client LAN.
///
/// Side effects:
/// - HTTP GET ke server LAN (dengan failover endpoint seperti monitoring lain);
///   dapat memperbarui endpoint aktif bila failover berhasil.
#[tauri::command]
pub async fn fetch_monitoring_top_products(
    app: AppHandle,
    state: State<'_, DbState>,
    tanggal: Option<String>,
    limit: Option<u32>,
) -> Result<Vec<MonitoringTopProduct>, String> {
    let runtime = snapshot(&state)?;
    let token = runtime.token()?.to_string();
    with_failover(Some(&app), &state, &runtime, &runtime.base_url()?, |base_url| {
        let token = token.clone();
        let tanggal = tanggal.clone();
        async move {
            lan_client::fetch_top_products(&base_url, &token, tanggal.as_deref(), limit).await
        }
    })
    .await
    .map_err(|error| error.message)
}

#[tauri::command]
pub async fn fetch_monitoring_transactions(
    app: AppHandle,
    state: State<'_, DbState>,
    tanggal: Option<String>,
    kasir_id: Option<i64>,
) -> Result<MonitoringTransactionsPage, String> {
    let runtime = snapshot(&state)?;
    let token = runtime.token()?.to_string();
    with_failover(Some(&app), &state, &runtime, &runtime.base_url()?, |base_url| {
        let token = token.clone();
        let tanggal = tanggal.clone();
        async move {
            lan_client::fetch_monitoring_transactions(&base_url, &token, tanggal.as_deref(), kasir_id)
                .await
        }
    })
    .await
    .map_err(|error| error.message)
}

#[tauri::command]
pub async fn fetch_monitoring_transaction_detail(
    app: AppHandle,
    state: State<'_, DbState>,
    transaksi_id: i64,
) -> Result<MonitoringTransactionDetail, String> {
    let runtime = snapshot(&state)?;
    let token = runtime.token()?.to_string();
    with_failover(Some(&app), &state, &runtime, &runtime.base_url()?, |base_url| {
        let token = token.clone();
        async move { lan_client::fetch_monitoring_detail(&base_url, &token, transaksi_id).await }
    })
    .await
    .map_err(|error| error.message)
}

#[tauri::command]
pub async fn fetch_monitoring_low_stock(
    app: AppHandle,
    state: State<'_, DbState>,
) -> Result<Vec<LowStockItem>, String> {
    let runtime = snapshot(&state)?;
    let token = runtime.token()?.to_string();
    with_failover(Some(&app), &state, &runtime, &runtime.base_url()?, |base_url| {
        let token = token.clone();
        async move { lan_client::fetch_low_stock(&base_url, &token).await }
    })
    .await
    .map_err(|error| error.message)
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

#[cfg(test)]
mod tests {
    use super::is_retryable_transport_error;
    use crate::lan_client::{ClientError, ClientErrorCode};

    /// Hanya `status == None` yang boleh memicu failover; semua status HTTP tidak.
    #[test]
    fn failover_gating_only_allows_transport_errors() {
        let transport = ClientError::network("jaringan putus");
        assert_eq!(transport.status, None);
        assert_eq!(transport.code, ClientErrorCode::ServerUnreachable);
        assert!(is_retryable_transport_error(&transport));

        for status in [400, 401, 403, 429, 500] {
            let http_error = ClientError::http(status, "kesalahan HTTP");
            assert_eq!(http_error.status, Some(status));
            assert!(
                !is_retryable_transport_error(&http_error),
                "status {status} tidak boleh failover"
            );
        }
    }
}
