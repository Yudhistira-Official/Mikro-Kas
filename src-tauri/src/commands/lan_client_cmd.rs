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
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use serde_json::Value;
use std::future::Future;
use tauri::{AppHandle, Manager, State};

fn snapshot(state: &DbState) -> Result<RuntimeSnapshot, String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    RuntimeSnapshot::read(&conn)
}

/// Satu baris daftar harga publik untuk Cek Harga.
#[derive(Debug, Clone, Serialize)]
pub struct PublicPriceItem {
    pub id: i64,
    pub nama: String,
    pub sku: Option<String>,
    pub skus: Vec<String>,
    pub satuan: String,
    pub harga_jual: i64,
    pub harga_diskon: i64,
    pub diskon_berlaku_sampai: Option<String>,
    /// Harga final setelah diskon (dihitung backend dengan satu aturan).
    pub harga_efektif: i64,
}

/// Hasil `get_public_price_list`: sumber data + status cache + peringatan.
#[derive(Debug, Clone, Serialize)]
pub struct PublicPriceList {
    /// `"server"` bila dari Host; `"local"` bila dari DB lokal/cache.
    pub origin: String,
    /// True bila data berasal dari cache atau Client belum terkonfigurasi.
    pub stale: bool,
    pub produk: Vec<PublicPriceItem>,
    pub warning: Option<String>,
    pub synced_at: Option<String>,
    /// True bila daftar terpotong batas (2000) dan masih ada produk lain.
    pub has_more: bool,
}

/// Hitung harga final satu produk dengan satu aturan untuk Host dan Client.
///
/// Parameters:
/// - `harga_jual`: harga normal (>= 0).
/// - `harga_diskon`: harga setelah diskon; `<= 0` atau `>= harga_jual` = tanpa diskon.
/// - `diskon_berlaku_sampai`: tanggal `YYYY-MM-DD` (inklusif, waktu lokal).
///   `None`/kosong = tanpa kedaluwarsa; format tidak valid = dianggap kedaluwarsa.
///
/// Returns:
/// - `harga_diskon` bila diskon valid dan belum kedaluwarsa; selain itu `harga_jual`.
pub(crate) fn effective_price(
    harga_jual: i64,
    harga_diskon: i64,
    diskon_berlaku_sampai: Option<&str>,
) -> i64 {
    if harga_diskon <= 0 || harga_diskon >= harga_jual {
        return harga_jual;
    }
    let Some(raw) = diskon_berlaku_sampai
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return harga_diskon;
    };
    match chrono::NaiveDate::parse_from_str(raw, "%Y-%m-%d") {
        Ok(until) => {
            let today = chrono::Local::now().date_naive();
            // Batas akhir inklusif: diskon masih berlaku pada hari `until`.
            if today <= until {
                harga_diskon
            } else {
                harga_jual
            }
        }
        // Format tak dikenal = kedaluwarsa (fail closed).
        Err(_) => harga_jual,
    }
}

/// Daftar SKU/barcode satu produk dari cache lokal.
fn local_product_skus(conn: &Connection, produk_id: i64, primary: Option<&str>) -> Vec<String> {
    let mut skus: Vec<String> = Vec::new();
    if crate::db::column_exists(conn, "produk_sku", "sku") {
        if let Ok(mut stmt) = conn.prepare(
            "SELECT sku FROM produk_sku WHERE produk_id = ?1 ORDER BY is_primary DESC, id ASC",
        ) {
            if let Ok(rows) = stmt.query_map(rusqlite::params![produk_id], |row| {
                row.get::<_, String>(0)
            }) {
                for sku in rows.flatten() {
                    if !skus.iter().any(|existing| existing == &sku) {
                        skus.push(sku);
                    }
                }
            }
        }
    }
    if skus.is_empty() {
        if let Some(primary) = primary.map(str::trim).filter(|value| !value.is_empty()) {
            skus.push(primary.to_string());
        }
    }
    skus
}

/// Batas cache harga lokal (sama dengan batas endpoint publik).
const LOCAL_PRICE_LIMIT: i64 = 2000;

/// Baca daftar harga dari cache lokal (`produk` aktif, maks 2000).
fn local_price_items(conn: &Connection) -> Vec<PublicPriceItem> {
    let sql = format!(
        "SELECT id, nama, sku, satuan, harga_jual, COALESCE(harga_diskon,0),
                diskon_berlaku_sampai
         FROM produk WHERE is_active = 1 ORDER BY nama LIMIT {LOCAL_PRICE_LIMIT}"
    );
    let mut stmt = match conn.prepare(&sql) {
        Ok(stmt) => stmt,
        Err(_) => return Vec::new(),
    };
    let rows = match stmt.query_map([], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, i64>(4)?,
            row.get::<_, i64>(5)?,
            row.get::<_, Option<String>>(6)?,
        ))
    }) {
        Ok(rows) => rows,
        Err(_) => return Vec::new(),
    };
    let mut items = Vec::new();
    for row in rows.flatten() {
        let (id, nama, sku, satuan, harga_jual, harga_diskon, sampai) = row;
        let skus = local_product_skus(conn, id, sku.as_deref());
        let harga_efektif = effective_price(harga_jual, harga_diskon, sampai.as_deref());
        items.push(PublicPriceItem {
            id,
            nama,
            sku,
            skus,
            satuan,
            harga_jual,
            harga_diskon,
            diskon_berlaku_sampai: sampai,
            harga_efektif,
        });
    }
    items
}

/// Petakan array `produk` dari payload Host ke DTO command.
fn parse_server_items(payload: &Value) -> Vec<PublicPriceItem> {
    let Some(rows) = payload.get("produk").and_then(Value::as_array) else {
        return Vec::new();
    };
    rows.iter()
        .filter_map(|row| {
            let id = row.get("id").and_then(Value::as_i64)?;
            let nama = row.get("nama").and_then(Value::as_str)?.to_string();
            let sku = row.get("sku").and_then(Value::as_str).map(str::to_string);
            let skus = row
                .get("skus")
                .and_then(Value::as_array)
                .map(|array| {
                    array
                        .iter()
                        .filter_map(|value| value.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let satuan = row
                .get("satuan")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let harga_jual = row.get("harga_jual").and_then(Value::as_i64).unwrap_or(0);
            let harga_diskon = row.get("harga_diskon").and_then(Value::as_i64).unwrap_or(0);
            let diskon_berlaku_sampai = row
                .get("diskon_berlaku_sampai")
                .and_then(Value::as_str)
                .map(str::to_string);
            let harga_efektif = row
                .get("harga_efektif")
                .and_then(Value::as_i64)
                .unwrap_or_else(|| {
                    effective_price(
                        harga_jual,
                        harga_diskon,
                        diskon_berlaku_sampai.as_deref(),
                    )
                });
            Some(PublicPriceItem {
                id,
                nama,
                sku,
                skus,
                satuan,
                harga_jual,
                harga_diskon,
                diskon_berlaku_sampai,
                harga_efektif,
            })
        })
        .collect()
}

/// Waktu sinkron katalog terakhir dari runtime config (untuk badge cache).
fn cached_synced_at(conn: &Connection) -> Option<String> {
    if !crate::db::column_exists(conn, "app_runtime_config", "last_catalog_sync_at") {
        return None;
    }
    conn.query_row(
        "SELECT last_catalog_sync_at FROM app_runtime_config WHERE id = 1",
        [],
        |row| row.get::<_, Option<String>>(0),
    )
    .ok()
    .flatten()
}

/// Tentukan sumber daftar harga tanpa I/O jaringan (mudah diuji).
///
/// Parameters:
/// - `conn`: koneksi SQLite lokal (cache produk + waktu sinkron).
/// - `snapshot`: snapshot runtime (mode + endpoint).
/// - `server`: hasil `fetch_public_catalog` bila Client punya alamat; `None` bila
///   tidak dicoba (mode lokal atau Client belum dikonfigurasi).
///
/// Returns:
/// - `PublicPriceList` sesuai urutan: Host sukses → cache → lokal murni.
///
/// Side effects:
/// - Hanya SELECT; tidak mengubah DB.
pub(crate) fn resolve_price_list(
    conn: &Connection,
    snapshot: &RuntimeSnapshot,
    server: Option<Result<Value, ClientError>>,
) -> PublicPriceList {
    let is_client = matches!(snapshot.mode.as_str(), "client_pc" | "client_mobile");
    let synced_at = cached_synced_at(conn);
    if !is_client {
        let produk = local_price_items(conn);
        return PublicPriceList {
            origin: "local".to_string(),
            stale: false,
            has_more: produk.len() as i64 >= LOCAL_PRICE_LIMIT,
            produk,
            warning: None,
            synced_at,
        };
    }
    if snapshot.all_endpoints().is_empty() {
        let produk = local_price_items(conn);
        return PublicPriceList {
            origin: "local".to_string(),
            stale: true,
            has_more: produk.len() as i64 >= LOCAL_PRICE_LIMIT,
            produk,
            warning: Some(
                "Client belum dikonfigurasi. Atur IP Server atau ganti mode.".to_string(),
            ),
            synced_at,
        };
    }
    match server {
        Some(Ok(payload)) => PublicPriceList {
            origin: "server".to_string(),
            stale: false,
            has_more: payload
                .get("has_more")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            produk: parse_server_items(&payload),
            warning: None,
            synced_at: payload
                .get("synced_at")
                .and_then(Value::as_str)
                .map(str::to_string),
        },
        Some(Err(error)) => {
            let produk = local_price_items(conn);
            let warning = if produk.is_empty() {
                "Host tidak terjangkau dan belum ada cache.".to_string()
            } else {
                error.message
            };
            PublicPriceList {
                origin: "local".to_string(),
                stale: true,
                has_more: produk.len() as i64 >= LOCAL_PRICE_LIMIT,
                produk,
                warning: Some(warning),
                synced_at,
            }
        }
        None => {
            let produk = local_price_items(conn);
            let warning = if produk.is_empty() {
                "Host tidak terjangkau dan belum ada cache.".to_string()
            } else {
                "Host tidak terjangkau. Menampilkan cache terakhir.".to_string()
            };
            PublicPriceList {
                origin: "local".to_string(),
                stale: true,
                has_more: produk.len() as i64 >= LOCAL_PRICE_LIMIT,
                produk,
                warning: Some(warning),
                synced_at,
            }
        }
    }
}

/// Ambil daftar harga untuk Cek Harga: Host bila Client terhubung, selain itu lokal.
///
/// Parameters:
/// - `state`: DB state lokal.
///
/// Returns:
/// - `PublicPriceList` dengan `origin`, `stale`, `produk`, `warning`, `synced_at`.
/// - `Err(String)` hanya bila snapshot runtime gagal dibaca.
///
/// Side effects:
/// - HTTP GET read-only ke Host (dengan failover endpoint) pada mode Client.
#[tauri::command]
pub async fn get_public_price_list(
    state: State<'_, DbState>,
) -> Result<PublicPriceList, String> {
    let runtime = snapshot(&state)?;
    let is_client = matches!(runtime.mode.as_str(), "client_pc" | "client_mobile");
    let server = if is_client {
        match runtime.base_url() {
            Ok(base_url) => Some(
                with_failover(None, state.inner(), &runtime, &base_url, |url| async move {
                    lan_client::fetch_public_catalog(&url).await
                })
                .await,
            ),
            Err(_) => None,
        }
    } else {
        None
    };
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    Ok(resolve_price_list(&conn, &runtime, server))
}

/// Urutan kandidat failover round-robin mulai setelah endpoint yang gagal.
///
/// Parameters:
/// - `endpoints`: daftar endpoint unik berurutan (mis. `RuntimeSnapshot::all_endpoints`).
/// - `failed_url`: endpoint yang baru gagal; dikecualikan dari hasil.
///
/// Returns:
/// - `Vec<String>` endpoint selain `failed_url`, dimulai dari entri setelah
///   `failed_url` lalu melilit ke awal. Bila `failed_url` tidak ada di daftar,
///   urutan dimulai dari indeks 0.
///
/// Side effects: tidak ada (murni); dipakai `failover_endpoint` dan unit test.
fn failover_round_robin(endpoints: &[String], failed_url: &str) -> Vec<String> {
    let len = endpoints.len();
    if len == 0 {
        return Vec::new();
    }
    let start = endpoints
        .iter()
        .position(|url| url == failed_url)
        .map(|index| index + 1)
        .unwrap_or(0);
    let mut ordered = Vec::with_capacity(len.saturating_sub(1));
    for offset in 0..len {
        let url = &endpoints[(start + offset) % len];
        if url != failed_url && !ordered.contains(url) {
            ordered.push(url.clone());
        }
    }
    ordered
}

/// Cari endpoint alternatif yang sehat setelah endpoint aktif gagal jaringan.
///
/// Kandidat dicoba berurutan secara round-robin mulai setelah `failed_url`
/// (bukan paralel) agar urutan prioritas deterministik dan berputar.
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
    let candidates = failover_round_robin(&runtime.all_endpoints(), failed_url);
    let mut winner: Option<String> = None;
    for candidate in candidates {
        if lan_client::test_connection(&candidate).await.is_ok() {
            winner = Some(candidate);
            break;
        }
    }
    let winner = winner?;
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
            let token = token.to_string();
            if lan_client::ws_client::is_running(app) {
                if let Err(error) =
                    lan_client::ws_client::restart_if_running(app, ws_url, token)
                {
                    eprintln!("LAN_CLIENT: gagal restart WS setelah failover: {error}");
                }
            } else if let Err(error) = lan_client::ws_client::start(app, ws_url, token) {
                eprintln!("LAN_CLIENT: gagal start WS setelah failover: {error}");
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
    // Setelah login sukses, klien (PC/Android) wajib langsung menerima event
    // realtime dari Host tanpa menunggu halaman monitoring dibuka.
    if let Err(error) = ensure_client_ws(&app) {
        eprintln!("LAN_CLIENT: gagal memulai WS setelah login: {error}");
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

    let summary = {
        let mut conn = state.0.lock().map_err(|e| e.to_string())?;
        lan_client::apply_catalog(&mut conn, &payload, logo_dir.as_deref())?
    };
    if let Err(error) = start_client_ws_if_not_running(&app) {
        eprintln!("LAN_CLIENT: gagal memastikan WS aktif setelah sync katalog: {error}");
    }
    Ok(summary)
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

/// Pastikan listener WS client berjalan untuk mode client dengan sesi valid.
///
/// Parameters:
/// - `app`: AppHandle Tauri untuk membaca `DbState` dan mengelola `MonitoringWsHandle`.
///
/// Returns:
/// - `Ok(true)` bila listener WS dimulai/diganti dengan token terbaru.
/// - `Ok(false)` bila bukan mode client, belum pairing, atau belum login.
/// - `Err(String)` bila URL/token/thread listener gagal dibuat.
///
/// Side effects:
/// - Memulai (atau mengganti) thread listener WS yang meneruskan `lan-event`.
pub fn ensure_client_ws(app: &AppHandle) -> Result<bool, String> {
    let Some(state) = app.try_state::<DbState>() else {
        return Ok(false);
    };
    let runtime = {
        let conn = state.0.lock().map_err(|e| e.to_string())?;
        RuntimeSnapshot::read(&conn)?
    };
    let has_secret = runtime
        .device_secret
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .is_some();
    let token = runtime.token().ok().map(str::to_string);
    if !lan_client::ws_client::should_start_client_ws(
        &runtime.mode,
        has_secret,
        token.is_some(),
    ) {
        return Ok(false);
    }
    let token = token.unwrap_or_default();
    let url = runtime.ws_url()?;
    lan_client::ws_client::start(app, url, token)?;
    Ok(true)
}

/// Mulai listener WS hanya bila belum berjalan (reconnect / setelah sync katalog).
pub fn start_client_ws_if_not_running(app: &AppHandle) -> Result<(), String> {
    if lan_client::ws_client::is_running(app) {
        return Ok(());
    }
    ensure_client_ws(app).map(|_| ())
}

/// Ambil agregat dashboard dari Host untuk Client PC (sumber data tunggal Host).
///
/// Parameters:
/// - `dari`/`sampai`: rentang tanggal `YYYY-MM-DD`.
/// - `limit`: batas produk terlaris (opsional).
///
/// Returns:
/// - `Ok(Value)` payload `{ringkasan,harian,terlaris,transaksi_count,keuntungan,retur,recent}`.
/// - `Err(String)` bila sesi/endpoint belum siap atau Host gagal dihubungi.
///
/// Side effects: HTTP GET read-only ke Host (dengan failover endpoint).
#[tauri::command]
pub async fn fetch_client_sales_dashboard(
    app: AppHandle,
    state: State<'_, DbState>,
    dari: String,
    sampai: String,
    limit: Option<i64>,
) -> Result<Value, String> {
    let runtime = snapshot(&state)?;
    let token = runtime.token()?.to_string();
    with_failover(Some(&app), &state, &runtime, &runtime.base_url()?, |base_url| {
        let token = token.clone();
        let dari = dari.clone();
        let sampai = sampai.clone();
        async move {
            lan_client::fetch_sales_dashboard(&base_url, &token, &dari, &sampai, limit).await
        }
    })
    .await
    .map_err(|error| error.message)
}

/// Ambil daftar penjualan + statistik periode dari Host untuk Client PC.
///
/// Side effects: HTTP GET read-only ke Host (dengan failover endpoint).
#[tauri::command]
pub async fn fetch_client_sales_riwayat(
    app: AppHandle,
    state: State<'_, DbState>,
    dari: String,
    sampai: String,
    limit: Option<i64>,
) -> Result<Value, String> {
    let runtime = snapshot(&state)?;
    let token = runtime.token()?.to_string();
    with_failover(Some(&app), &state, &runtime, &runtime.base_url()?, |base_url| {
        let token = token.clone();
        let dari = dari.clone();
        let sampai = sampai.clone();
        async move {
            lan_client::fetch_sales_riwayat(&base_url, &token, &dari, &sampai, limit).await
        }
    })
    .await
    .map_err(|error| error.message)
}

/// Ambil daftar transaksi Host untuk Client PC (filter tipe/tanggal).
///
/// Side effects: HTTP GET read-only ke Host (dengan failover endpoint).
/// Ambil detail satu transaksi Host untuk Client PC.
///
/// Side effects: HTTP GET read-only ke Host (dengan failover endpoint).
#[tauri::command]
pub async fn fetch_client_transaction_detail(
    app: AppHandle,
    state: State<'_, DbState>,
    transaksi_id: i64,
) -> Result<Value, String> {
    let runtime = snapshot(&state)?;
    let token = runtime.token()?.to_string();
    with_failover(Some(&app), &state, &runtime, &runtime.base_url()?, |base_url| {
        let token = token.clone();
        async move {
            lan_client::fetch_sales_transaction_detail(&base_url, &token, transaksi_id).await
        }
    })
    .await
    .map_err(|error| error.message)
}

#[tauri::command]
pub async fn fetch_client_sales_transactions(
    app: AppHandle,
    state: State<'_, DbState>,
    tipe: Option<String>,
    dari: Option<String>,
    sampai: Option<String>,
    limit: Option<i64>,
    offset: Option<i64>,
) -> Result<Value, String> {
    let runtime = snapshot(&state)?;
    let token = runtime.token()?.to_string();
    with_failover(Some(&app), &state, &runtime, &runtime.base_url()?, |base_url| {
        let token = token.clone();
        let tipe = tipe.clone();
        let dari = dari.clone();
        let sampai = sampai.clone();
        async move {
            lan_client::fetch_sales_transactions(
                &base_url,
                &token,
                tipe.as_deref(),
                dari.as_deref(),
                sampai.as_deref(),
                limit,
                offset,
            )
            .await
        }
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
    use super::{
        effective_price, failover_endpoint, failover_round_robin, is_retryable_transport_error,
        resolve_price_list, PublicPriceItem,
    };
    use crate::db::DbState;
    use crate::lan_client::{ClientError, ClientErrorCode, RuntimeSnapshot};
    use rusqlite::Connection;
    use std::sync::Mutex;

    #[test]
    fn failover_round_robin_starts_after_failed_endpoint() {
        let endpoints: Vec<String> = ["http://a", "http://b", "http://c"]
            .iter()
            .map(|url| url.to_string())
            .collect();
        assert_eq!(
            failover_round_robin(&endpoints, "http://b"),
            vec!["http://c".to_string(), "http://a".to_string()]
        );
        assert_eq!(
            failover_round_robin(&endpoints, "http://c"),
            vec!["http://a".to_string(), "http://b".to_string()]
        );
        assert_eq!(
            failover_round_robin(&endpoints, "http://a"),
            vec!["http://b".to_string(), "http://c".to_string()]
        );
        // Endpoint gagal tidak dikenal: coba semua dari awal.
        assert_eq!(
            failover_round_robin(&endpoints, "http://x"),
            vec!["http://a".to_string(), "http://b".to_string(), "http://c".to_string()]
        );
        assert!(failover_round_robin(&[], "http://a").is_empty());
        assert!(failover_round_robin(&endpoints, "http://a")
            .iter()
            .all(|url| url != "http://a"));
    }

    /// Mock `GET /api/health` sehat untuk menguji failover sekuensial.
    async fn spawn_mock_health() -> (String, tokio::task::JoinHandle<()>) {
        use tokio::io::AsyncWriteExt;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock health");
        let address = listener.local_addr().expect("local addr");
        let handle = tokio::spawn(async move {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            let body = r#"{"status":"ok","app":"mikrokas","version":"4.1.0","store_name":"Toko Uji","server_id":"srv-uji","server_time":"2026-12-09T00:00:00Z"}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes()).await;
        });
        (format!("http://{address}"), handle)
    }

    /// Port loopback yang ditutup: koneksi langsung ditolak (transport error).
    async fn closed_loopback_url() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind closed port");
        let address = listener.local_addr().expect("local addr");
        drop(listener);
        format!("http://{address}")
    }

    #[tokio::test]
    async fn failover_endpoint_tries_round_robin_sequentially_and_saves_winner() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE app_runtime_config (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                server_ip TEXT,
                server_port INTEGER,
                updated_at TEXT
            );
            INSERT INTO app_runtime_config (id, updated_at) VALUES (1, '2026-01-01 00:00:00');",
        )
        .unwrap();
        let state = DbState(Mutex::new(conn));

        let dead = closed_loopback_url().await;
        let (healthy, healthy_task) = spawn_mock_health().await;
        let runtime = snapshot_for("client_mobile", &[&dead, &healthy]);

        let winner = failover_endpoint(None, &state, &runtime, &dead).await;
        assert_eq!(winner.as_deref(), Some(healthy.as_str()));
        {
            let conn = state.0.lock().unwrap();
            let active: Option<String> = conn
                .query_row(
                    "SELECT active_endpoint_url FROM app_runtime_config WHERE id = 1",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(active.as_deref(), Some(healthy.as_str()));
        }
        healthy_task.abort();
    }

    #[tokio::test]
    async fn failover_endpoint_returns_none_when_all_alternates_fail() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE app_runtime_config (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                server_ip TEXT,
                server_port INTEGER,
                updated_at TEXT
            );
            INSERT INTO app_runtime_config (id, updated_at) VALUES (1, '2026-01-01 00:00:00');",
        )
        .unwrap();
        let state = DbState(Mutex::new(conn));

        let dead_a = closed_loopback_url().await;
        let dead_b = closed_loopback_url().await;
        let runtime = snapshot_for("client_mobile", &[&dead_a, &dead_b]);

        assert!(failover_endpoint(None, &state, &runtime, &dead_a).await.is_none());
    }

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

    /// DB uji minimal: tabel `produk` + waktu sinkron katalog.
    fn test_db(with_product: bool) -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE produk (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                nama TEXT NOT NULL,
                sku TEXT,
                satuan TEXT NOT NULL DEFAULT 'pcs',
                harga_jual INTEGER NOT NULL DEFAULT 0,
                harga_diskon INTEGER,
                diskon_berlaku_sampai TEXT,
                is_active INTEGER NOT NULL DEFAULT 1
            );
            CREATE TABLE app_runtime_config (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                last_catalog_sync_at TEXT
            );
            INSERT INTO app_runtime_config (id, last_catalog_sync_at)
            VALUES (1, '2026-12-01 10:00:00');",
        )
        .unwrap();
        if with_product {
            conn.execute(
                "INSERT INTO produk (nama, sku, harga_jual, harga_diskon, diskon_berlaku_sampai)
                 VALUES ('Kopi', 'K1', 15000, 12000, '2999-12-31')",
                [],
            )
            .unwrap();
        }
        conn
    }

    /// Snapshot runtime minimal untuk pengujian murni.
    fn snapshot_for(mode: &str, endpoints: &[&str]) -> RuntimeSnapshot {
        RuntimeSnapshot {
            mode: mode.to_string(),
            server_ip: None,
            server_port: 8080,
            device_id: "dev-uji".to_string(),
            device_name: "Perangkat Uji".to_string(),
            device_secret: None,
            paired_server_name: None,
            session_token: None,
            server_endpoints: endpoints.iter().map(|url| url.to_string()).collect(),
            active_endpoint_url: None,
            server_instance_id: None,
        }
    }

    #[test]
    fn effective_price_applies_valid_discount_and_handles_expiry() {
        let today = chrono::Local::now().date_naive();
        let future = (today + chrono::Days::new(2))
            .format("%Y-%m-%d")
            .to_string();
        let past = (today - chrono::Days::new(2))
            .format("%Y-%m-%d")
            .to_string();
        let today_text = today.format("%Y-%m-%d").to_string();

        assert_eq!(effective_price(15_000, 12_000, Some(&future)), 12_000);
        assert_eq!(
            effective_price(15_000, 12_000, Some(&today_text)),
            12_000,
            "batas akhir inklusif"
        );
        assert_eq!(effective_price(15_000, 12_000, Some(&past)), 15_000);
        assert_eq!(effective_price(15_000, 12_000, None), 12_000);
        assert_eq!(effective_price(15_000, 12_000, Some("")), 12_000);
        assert_eq!(
            effective_price(15_000, 12_000, Some("bukan-tanggal")),
            15_000,
            "format invalid = kedaluwarsa"
        );
        assert_eq!(effective_price(15_000, 0, None), 15_000);
        assert_eq!(effective_price(15_000, 20_000, None), 15_000);
    }

    #[test]
    fn resolve_price_list_prefers_server_payload_when_client_has_address() {
        let conn = test_db(true);
        let snapshot = snapshot_for("client_pc", &["http://192.168.1.10:8080"]);
        let payload = serde_json::json!({
            "synced_at": "2026-12-12T00:00:00Z",
            "toko": { "nama_toko": "Toko Uji" },
            "produk": [{
                "id": 9,
                "nama": "Dari Host",
                "sku": null,
                "skus": [],
                "satuan": "pcs",
                "harga_jual": 5000,
                "harga_diskon": 0,
                "diskon_berlaku_sampai": null,
                "harga_efektif": 5000
            }],
            "has_more": true
        });

        let result = resolve_price_list(&conn, &snapshot, Some(Ok(payload)));
        assert_eq!(result.origin, "server");
        assert!(!result.stale);
        assert!(result.has_more, "has_more dari Host wajib diteruskan");
        assert!(result.warning.is_none());
        assert_eq!(result.produk.len(), 1);
        assert_eq!(result.produk[0].nama, "Dari Host");
        assert_eq!(result.synced_at.as_deref(), Some("2026-12-12T00:00:00Z"));
    }

    #[test]
    fn resolve_price_list_falls_back_to_cache_and_reports_warning() {
        let conn = test_db(true);
        let snapshot = snapshot_for("client_pc", &["http://192.168.1.10:8080"]);

        let result = resolve_price_list(
            &conn,
            &snapshot,
            Some(Err(ClientError::network("jaringan putus"))),
        );
        assert_eq!(result.origin, "local");
        assert!(result.stale);
        assert_eq!(result.warning.as_deref(), Some("jaringan putus"));
        assert!(!result.has_more, "cache 1 item tidak terpotong");
        assert_eq!(result.produk.len(), 1, "cache lokal dipakai");
        assert_eq!(result.produk[0].harga_efektif, 12_000);
        assert_eq!(result.synced_at.as_deref(), Some("2026-12-01 10:00:00"));
    }

    #[test]
    fn resolve_price_list_flags_unconfigured_client() {
        let conn = test_db(true);
        let snapshot = snapshot_for("client_pc", &[]);
        let result = resolve_price_list(&conn, &snapshot, None);
        assert_eq!(result.origin, "local");
        assert!(result.stale);
        assert_eq!(
            result.warning.as_deref(),
            Some("Client belum dikonfigurasi. Atur IP Server atau ganti mode.")
        );
        assert!(!result.has_more);
    }

    #[test]
    fn resolve_price_list_serves_local_data_for_standalone_and_server() {
        for mode in ["standalone", "server"] {
            let conn = test_db(true);
            let snapshot = snapshot_for(mode, &[]);
            let result = resolve_price_list(&conn, &snapshot, None);
            assert_eq!(result.origin, "local", "mode {mode}");
            assert!(!result.stale, "mode {mode}");
            assert!(result.warning.is_none(), "mode {mode}");
            assert!(!result.has_more, "mode {mode}");
            assert_eq!(result.produk.len(), 1, "mode {mode}");
        }
    }

    #[test]
    fn resolve_price_list_reports_empty_cache_when_host_unreachable() {
        let conn = test_db(false);
        let snapshot = snapshot_for("client_pc", &["http://192.168.1.10:8080"]);
        let result = resolve_price_list(
            &conn,
            &snapshot,
            Some(Err(ClientError::network_timeout("timeout"))),
        );
        assert!(result.produk.is_empty());
        assert!(result.stale);
        assert!(!result.has_more);
        assert_eq!(
            result.warning.as_deref(),
            Some("Host tidak terjangkau dan belum ada cache.")
        );
    }

    #[test]
    fn parse_server_items_computes_missing_effective_price() {
        let payload = serde_json::json!({
            "produk": [{
                "id": 3,
                "nama": "Teh",
                "sku": "T1",
                "skus": ["T1"],
                "satuan": "pcs",
                "harga_jual": 8000,
                "harga_diskon": 6000,
                "diskon_berlaku_sampai": null
            }]
        });
        let items = super::parse_server_items(&payload);
        assert_eq!(items.len(), 1);
        let expected = PublicPriceItem {
            id: 3,
            nama: "Teh".to_string(),
            sku: Some("T1".to_string()),
            skus: vec!["T1".to_string()],
            satuan: "pcs".to_string(),
            harga_jual: 8000,
            harga_diskon: 6000,
            diskon_berlaku_sampai: None,
            harga_efektif: 6000,
        };
        assert_eq!(items[0].harga_efektif, expected.harga_efektif);
    }
}
