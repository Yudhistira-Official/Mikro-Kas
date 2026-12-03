//! Client LAN MikroKas: HTTP `reqwest`, antrean offline, dan listener WebSocket.
//!
//! Modul ini dikompilasi lintas target (desktop & Android) dan tidak memakai
//! `axum`/`tower-http`. Semua permintaan LAN dieksekusi di socket native Rust
//! sehingga WebView Android tidak perlu cleartext.

pub mod sync;
pub mod ws_client;

#[cfg(test)]
mod tests;

use crate::commands::user_cmd::{AuthState, User};
use base64::Engine;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;
use std::time::Duration;

pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
pub const HEALTH_TIMEOUT: Duration = Duration::from_secs(4);
pub const LOGO_MAX_BYTES: usize = 200 * 1024;
pub const METODE_BAYAR_VALID: [&str; 4] = ["tunai", "qris", "transfer", "lainnya"];

/// Kesalahan klien LAN: `status = None` berarti gagal jaringan/timeout.
#[derive(Debug, Clone)]
pub struct ClientError {
    pub status: Option<u16>,
    pub message: String,
}

impl ClientError {
    pub fn network(message: impl Into<String>) -> Self {
        Self {
            status: None,
            message: message.into(),
        }
    }

    pub fn message(message: impl Into<String>) -> Self {
        Self::network(message)
    }

    pub fn http(status: u16, message: impl Into<String>) -> Self {
        Self {
            status: Some(status),
            message: message.into(),
        }
    }

    pub fn is_auth(&self) -> bool {
        matches!(self.status, Some(401) | Some(403))
    }

    pub fn is_client_error(&self) -> bool {
        matches!(self.status, Some(status) if (400..500).contains(&status))
    }
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ClientError {}

/// Snapshot konfigurasi runtime LAN dari `app_runtime_config`.
#[derive(Debug, Clone)]
pub struct RuntimeSnapshot {
    pub mode: String,
    pub server_ip: Option<String>,
    pub server_port: i64,
    pub device_id: String,
    pub device_name: String,
    pub device_secret: Option<String>,
    pub paired_server_name: Option<String>,
    pub session_token: Option<String>,
}

impl RuntimeSnapshot {
    pub fn read(conn: &Connection) -> Result<Self, String> {
        crate::db::ensure_runtime_config(conn);
        conn.query_row(
            "SELECT mode, server_ip, server_port, device_id, device_name, device_secret,
                    paired_server_name, session_token
             FROM app_runtime_config WHERE id = 1",
            [],
            |row| {
                Ok(Self {
                    mode: row.get(0)?,
                    server_ip: row.get(1)?,
                    server_port: row.get(2)?,
                    device_id: row.get(3)?,
                    device_name: row.get(4)?,
                    device_secret: row.get(5)?,
                    paired_server_name: row.get(6)?,
                    session_token: row.get(7)?,
                })
            },
        )
        .map_err(|e| e.to_string())
    }

    pub fn base_url(&self) -> Result<String, String> {
        let ip = self
            .server_ip
            .as_deref()
            .map(str::trim)
            .filter(|ip| !ip.is_empty())
            .ok_or_else(|| "Server LAN belum dikonfigurasi".to_string())?;
        Ok(format!("http://{ip}:{}", self.server_port))
    }

    pub fn ws_url(&self) -> Result<String, String> {
        let ip = self
            .server_ip
            .as_deref()
            .map(str::trim)
            .filter(|ip| !ip.is_empty())
            .ok_or_else(|| "Server LAN belum dikonfigurasi".to_string())?;
        Ok(format!("ws://{ip}:{}/ws/events", self.server_port))
    }

    pub fn token(&self) -> Result<&str, String> {
        self.session_token
            .as_deref()
            .map(str::trim)
            .filter(|token| !token.is_empty())
            .ok_or_else(|| "Sesi LAN belum aktif, silakan login".to_string())
    }
}

fn http_client(timeout: Duration) -> Result<reqwest::Client, ClientError> {
    reqwest::Client::builder()
        .timeout(timeout)
        .build()
        .map_err(|e| ClientError::network(format!("Gagal membuat HTTP client: {e}")))
}

async fn parse_response(response: reqwest::Response) -> Result<Value, ClientError> {
    let status = response.status().as_u16();
    let text = response
        .text()
        .await
        .map_err(|e| ClientError::network(format!("Gagal membaca respons: {e}")))?;
    if !(200..300).contains(&status) {
        let message = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|value| {
                value
                    .get("error")
                    .and_then(|error| error.as_str())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| text.chars().take(300).collect());
        return Err(ClientError::http(status, message));
    }
    serde_json::from_str(&text)
        .map_err(|e| ClientError::network(format!("Respons JSON tidak valid: {e}")))
}

async fn get_json(
    base_url: &str,
    token: Option<&str>,
    path: &str,
) -> Result<Value, ClientError> {
    let client = http_client(REQUEST_TIMEOUT)?;
    let mut request = client.get(format!("{base_url}{path}"));
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    let response = request
        .send()
        .await
        .map_err(|e| ClientError::network(format!("Gagal menghubungi server: {e}")))?;
    parse_response(response).await
}

async fn post_json(
    base_url: &str,
    token: Option<&str>,
    path: &str,
    payload: &Value,
) -> Result<Value, ClientError> {
    let client = http_client(REQUEST_TIMEOUT)?;
    let mut request = client.post(format!("{base_url}{path}")).json(payload);
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    let response = request
        .send()
        .await
        .map_err(|e| ClientError::network(format!("Gagal menghubungi server: {e}")))?;
    parse_response(response).await
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerHealthResponse {
    pub status: String,
    pub app: String,
    pub version: String,
    pub store_name: String,
    pub server_time: String,
}

/// Uji `GET /api/health` dengan timeout 4 detik.
pub async fn test_connection(base_url: &str) -> Result<ServerHealthResponse, ClientError> {
    let client = http_client(HEALTH_TIMEOUT)?;
    let response = client
        .get(format!("{base_url}/api/health"))
        .send()
        .await
        .map_err(|e| ClientError::network(format!("Gagal menghubungi server: {e}")))?;
    let value = parse_response(response).await?;
    serde_json::from_value(value)
        .map_err(|e| ClientError::network(format!("Respons health tidak valid: {e}")))
}

/// Simpan IP/port server + mode setelah uji koneksi sukses.
pub fn save_connection(
    conn: &Connection,
    server_ip: &str,
    server_port: u16,
    mode: &str,
    store_name: &str,
) -> Result<(), String> {
    if !matches!(mode, "client_pc" | "client_mobile") {
        return Err(format!("Mode client tidak valid: {mode}"));
    }
    crate::db::ensure_runtime_config(conn);
    conn.execute(
        "UPDATE app_runtime_config
         SET server_ip = ?1, server_port = ?2, mode = ?3, paired_server_name = ?4,
             updated_at = datetime('now')
         WHERE id = 1",
        params![server_ip, server_port as i64, mode, store_name],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

#[derive(Debug, Clone, Deserialize)]
pub struct PairingQrPayload {
    pub server_ip: String,
    pub port: i64,
    pub pairing_token: String,
    #[serde(default)]
    pub app: Option<String>,
}

pub fn parse_pairing_payload(payload_json: &str) -> Result<PairingQrPayload, String> {
    let payload: PairingQrPayload =
        serde_json::from_str(payload_json).map_err(|e| format!("Payload QR tidak valid: {e}"))?;
    if payload.server_ip.trim().is_empty() || payload.pairing_token.trim().is_empty() {
        return Err("Payload QR tidak lengkap".into());
    }
    if payload.port <= 0 || payload.port > u16::MAX as i64 {
        return Err("Port pada QR tidak valid".into());
    }
    if payload
        .app
        .as_deref()
        .is_some_and(|app| !app.eq_ignore_ascii_case("mikrokas"))
    {
        return Err("QR bukan milik aplikasi MikroKas".into());
    }
    Ok(payload)
}

#[derive(Debug, Clone, Deserialize)]
pub struct ServerPairingResponse {
    pub paired: bool,
    pub device_secret: String,
    pub store_name: String,
    pub server_version: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PairingVerifyResult {
    pub paired: bool,
    pub store_name: String,
    pub server_version: String,
}

/// `POST /api/pairing/verify` — menerbitkan `device_secret`.
pub async fn verify_pairing(
    base_url: &str,
    pairing_token: &str,
    device_id: &str,
    device_name: &str,
) -> Result<ServerPairingResponse, ClientError> {
    let payload = json!({
        "pairing_token": pairing_token,
        "device_id": device_id,
        "device_name": device_name,
    });
    let value = post_json(base_url, None, "/api/pairing/verify", &payload).await?;
    serde_json::from_value(value)
        .map_err(|e| ClientError::network(format!("Respons pairing tidak valid: {e}")))
}

pub fn save_pairing(
    conn: &Connection,
    server_ip: &str,
    server_port: i64,
    store_name: &str,
    device_secret: &str,
) -> Result<(), String> {
    crate::db::ensure_runtime_config(conn);
    conn.execute(
        "UPDATE app_runtime_config
         SET server_ip = ?1, server_port = ?2, paired_server_name = ?3, device_secret = ?4,
             mode = 'client_mobile', updated_at = datetime('now')
         WHERE id = 1",
        params![server_ip, server_port, store_name, device_secret],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerLoginUser {
    pub id: i64,
    pub username: String,
    #[serde(default)]
    pub nama_lengkap: Option<String>,
    pub role: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ServerLoginResponse {
    pub token: String,
    pub expires_at: String,
    pub user: ServerLoginUser,
}

#[derive(Debug, Clone, Serialize)]
pub struct LanLoginResponse {
    pub user: ServerLoginUser,
    pub expires_at: String,
    pub paired_server_name: Option<String>,
}

/// `POST /api/auth/login` dengan `username + password` dan `device_secret`.
pub async fn login(
    snapshot: &RuntimeSnapshot,
    username: &str,
    password: &str,
) -> Result<ServerLoginResponse, ClientError> {
    let base_url = snapshot
        .base_url()
        .map_err(ClientError::message)?;
    let device_type = if snapshot.mode == "client_mobile" {
        "client_mobile"
    } else {
        "client_pc"
    };
    let payload = json!({
        "username": username,
        "password": password,
        "device_id": snapshot.device_id,
        "device_name": snapshot.device_name,
        "device_type": device_type,
        "device_secret": snapshot.device_secret,
    });
    let value = post_json(&base_url, None, "/api/auth/login", &payload).await?;
    serde_json::from_value(value)
        .map_err(|e| ClientError::network(format!("Respons login tidak valid: {e}")))
}

/// Simpan token + cache user dan hidrasi `AuthState` Rust.
pub fn save_login(
    conn: &Connection,
    auth: &AuthState,
    response: &ServerLoginResponse,
    paired_server_name: Option<&str>,
) -> Result<(), String> {
    let user = User {
        id: response.user.id,
        username: response.user.username.clone(),
        nama_lengkap: response.user.nama_lengkap.clone(),
        role: response.user.role.clone(),
        is_active: true,
        must_change_password: false,
    };
    let cached = serde_json::to_string(&user).map_err(|e| e.to_string())?;
    crate::db::ensure_runtime_config(conn);
    conn.execute(
        "UPDATE app_runtime_config
         SET session_token = ?1, cached_user_json = ?2, session_expires_at = ?3,
             paired_server_name = COALESCE(?4, paired_server_name),
             updated_at = datetime('now')
         WHERE id = 1",
        params![
            response.token,
            cached,
            response.expires_at,
            paired_server_name
        ],
    )
    .map_err(|e| e.to_string())?;

    let mut guard = auth.0.lock().map_err(|e| e.to_string())?;
    *guard = Some(user);
    Ok(())
}

/// `POST /api/auth/logout` best-effort; kegagalan jaringan tidak fatal.
pub async fn logout(base_url: &str, token: &str) -> Result<(), ClientError> {
    let client = http_client(REQUEST_TIMEOUT)?;
    match client
        .post(format!("{base_url}/api/auth/logout"))
        .bearer_auth(token)
        .send()
        .await
    {
        Ok(_) => Ok(()),
        Err(e) => Err(ClientError::network(e.to_string())),
    }
}

/// Bersihkan sesi lokal (token, cache user) tanpa menghapus pairing.
pub fn clear_session(conn: &Connection, auth: &AuthState) -> Result<(), String> {
    conn.execute(
        "UPDATE app_runtime_config
         SET session_token = NULL, cached_user_json = NULL, session_expires_at = NULL,
             updated_at = datetime('now')
         WHERE id = 1",
        [],
    )
    .map_err(|e| e.to_string())?;
    let mut guard = auth.0.lock().map_err(|e| e.to_string())?;
    *guard = None;
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct CatalogSyncSummary {
    pub synced_at: String,
    pub kategori_count: usize,
    pub produk_count: usize,
    pub logo_cached: bool,
}

pub async fn fetch_catalog(base_url: &str, token: &str) -> Result<Value, ClientError> {
    get_json(base_url, Some(token), "/api/catalog/sync").await
}

fn text(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(|item| item.as_str())
        .map(str::to_string)
}

fn integer(value: &Value, key: &str, fallback: i64) -> i64 {
    value
        .get(key)
        .and_then(|item| item.as_i64())
        .unwrap_or(fallback)
}

/// Upsert katalog ke SQLite lokal. Wajib `ON CONFLICT(id) DO UPDATE` agar FK
/// `produk.kategori_id` tidak rusak seperti `INSERT OR REPLACE`.
pub fn apply_catalog(
    conn: &mut Connection,
    payload: &Value,
    logo_dir: Option<&Path>,
) -> Result<CatalogSyncSummary, String> {
    let synced_at = text(payload, "synced_at")
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| chrono::Utc::now().to_rfc3339());

    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let mut logo_cached = false;

    if let Some(toko) = payload.get("toko") {
        let nama = text(toko, "nama_toko").unwrap_or_else(|| "MikroKas".into());
        tx.execute(
            "INSERT INTO toko (id, nama_toko) VALUES (1, ?1)
             ON CONFLICT(id) DO UPDATE SET nama_toko = excluded.nama_toko",
            params![nama],
        )
        .map_err(|e| e.to_string())?;
        tx.execute(
            "UPDATE toko SET qris_statis = ?1, alamat = ?2, telepon = ?3, email = ?4,
                    website = ?5, npwp = ?6, deskripsi = ?7
             WHERE id = 1",
            params![
                text(toko, "qris_statis"),
                text(toko, "alamat"),
                text(toko, "telepon"),
                text(toko, "email"),
                text(toko, "website"),
                text(toko, "npwp"),
                text(toko, "deskripsi"),
            ],
        )
        .map_err(|e| e.to_string())?;

        if let (Some(encoded), Some(dir)) = (text(toko, "logo_base64"), logo_dir) {
            if !encoded.is_empty() {
                if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(encoded) {
                    if bytes.len() <= LOGO_MAX_BYTES {
                        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                        let path = dir.join("synced_logo.png");
                        if std::fs::write(&path, &bytes).is_ok() {
                            tx.execute(
                                "UPDATE toko SET logo_path = ?1 WHERE id = 1",
                                params![path.to_string_lossy().to_string()],
                            )
                            .map_err(|e| e.to_string())?;
                            logo_cached = true;
                        }
                    }
                }
            }
        }
    }

    let mut kategori_count = 0usize;
    if let Some(items) = payload.get("kategori").and_then(|value| value.as_array()) {
        for item in items {
            let Some(id) = item.get("id").and_then(|value| value.as_i64()) else {
                continue;
            };
            let Some(nama) = text(item, "nama") else {
                continue;
            };
            tx.execute(
                "INSERT INTO kategori (id, nama) VALUES (?1, ?2)
                 ON CONFLICT(id) DO UPDATE SET nama = excluded.nama",
                params![id, nama],
            )
            .map_err(|e| e.to_string())?;
            kategori_count += 1;
        }
    }

    let mut produk_count = 0usize;
    if let Some(items) = payload.get("produk").and_then(|value| value.as_array()) {
        for item in items {
            let Some(id) = item.get("id").and_then(|value| value.as_i64()) else {
                continue;
            };
            let Some(nama) = text(item, "nama") else {
                continue;
            };
            tx.execute(
                "INSERT INTO produk
                     (id, kategori_id, nama, sku, kata_kunci, satuan, harga_beli, harga_jual,
                      stok, stok_minimum, harga_diskon, diskon_berlaku_sampai, satuan_multi,
                      merek, tipe_item, rak, kode_item, is_active)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, 1)
                 ON CONFLICT(id) DO UPDATE SET
                     kategori_id = excluded.kategori_id,
                     nama = excluded.nama,
                     sku = excluded.sku,
                     kata_kunci = excluded.kata_kunci,
                     satuan = excluded.satuan,
                     harga_beli = excluded.harga_beli,
                     harga_jual = excluded.harga_jual,
                     stok = excluded.stok,
                     stok_minimum = excluded.stok_minimum,
                     harga_diskon = excluded.harga_diskon,
                     diskon_berlaku_sampai = excluded.diskon_berlaku_sampai,
                     satuan_multi = excluded.satuan_multi,
                     merek = excluded.merek,
                     tipe_item = excluded.tipe_item,
                     rak = excluded.rak,
                     kode_item = excluded.kode_item,
                     is_active = 1,
                     updated_at = datetime('now')",
                params![
                    id,
                    item.get("kategori_id").and_then(|value| value.as_i64()),
                    nama,
                    text(item, "sku"),
                    text(item, "kata_kunci"),
                    text(item, "satuan").unwrap_or_else(|| "pcs".into()),
                    integer(item, "harga_beli", 0),
                    integer(item, "harga_jual", 0),
                    integer(item, "stok", 0),
                    integer(item, "stok_minimum", 0),
                    integer(item, "harga_diskon", 0),
                    text(item, "diskon_berlaku_sampai"),
                    text(item, "satuan_multi"),
                    text(item, "merek"),
                    text(item, "tipe_item"),
                    text(item, "rak"),
                    text(item, "kode_item"),
                ],
            )
            .map_err(|e| e.to_string())?;
            produk_count += 1;
        }
    }

    tx.execute(
        "UPDATE app_runtime_config SET last_catalog_sync_at = ?1, updated_at = datetime('now')
         WHERE id = 1",
        params![synced_at],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;

    Ok(CatalogSyncSummary {
        synced_at,
        kategori_count,
        produk_count,
        logo_cached,
    })
}

#[derive(Debug, Clone, Deserialize)]
pub struct ClientItemInput {
    pub produk_id: i64,
    pub qty: i64,
    #[serde(default)]
    pub satuan_pilihan: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ClientTransactionInput {
    #[serde(default)]
    pub client_tx_uuid: Option<String>,
    pub items: Vec<ClientItemInput>,
    pub metode_bayar: String,
    #[serde(default)]
    pub catatan: Option<String>,
    #[serde(default)]
    pub dibayar: Option<i64>,
    #[serde(default)]
    pub diskon_nominal: Option<i64>,
    #[serde(default)]
    pub pajak_nominal: Option<i64>,
    #[serde(default)]
    pub biaya_layanan: Option<i64>,
    #[serde(default)]
    pub ongkir: Option<i64>,
    #[serde(default)]
    pub customer_id: Option<i64>,
    #[serde(default)]
    pub sales_id: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ClientTransactionResult {
    pub client_tx_uuid: String,
    pub transaksi_id: i64,
    pub total: i64,
    pub already_synced: bool,
    pub stock_warning: bool,
    pub queued_offline: bool,
}

pub fn normalize_metode_bayar(value: &str) -> Result<String, String> {
    let normalized = value.trim().to_ascii_lowercase();
    if METODE_BAYAR_VALID.contains(&normalized.as_str()) {
        Ok(normalized)
    } else {
        Err(format!("Metode bayar tidak dikenal: {value}"))
    }
}

/// Bangun payload `POST /api/transactions` (UUID baru bila belum ada).
pub fn build_transaction_payload(
    input: &ClientTransactionInput,
) -> Result<(String, Value), String> {
    if input.items.is_empty() {
        return Err("items wajib berisi minimal 1 item".into());
    }
    if input.items.iter().any(|item| item.qty <= 0) {
        return Err("Qty item harus lebih besar dari 0".into());
    }
    let metode = normalize_metode_bayar(&input.metode_bayar)?;
    let uuid = input
        .client_tx_uuid
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let items: Vec<Value> = input
        .items
        .iter()
        .map(|item| {
            json!({
                "produk_id": item.produk_id,
                "qty": item.qty,
                "satuan_pilihan": item.satuan_pilihan,
            })
        })
        .collect();
    let payload = json!({
        "client_tx_uuid": uuid,
        "items": items,
        "metode_bayar": metode,
        "catatan": input.catatan,
        "dibayar": input.dibayar,
        "diskon_nominal": input.diskon_nominal,
        "pajak_nominal": input.pajak_nominal,
        "biaya_layanan": input.biaya_layanan,
        "ongkir": input.ongkir,
        "customer_id": input.customer_id,
        "sales_id": input.sales_id,
    });
    Ok((uuid, payload))
}

pub async fn post_transaction(
    base_url: &str,
    token: &str,
    payload: &Value,
) -> Result<Value, ClientError> {
    post_json(base_url, Some(token), "/api/transactions", payload).await
}

// ---------------------------------------------------------------------------
// Monitoring (khusus admin/supervisor di server)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitoringMetode {
    pub metode: String,
    pub jumlah: i64,
    pub total: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitoringSummary {
    pub tanggal: String,
    pub total_penjualan: i64,
    pub jumlah_transaksi: i64,
    #[serde(default)]
    pub metode_bayar: Vec<MonitoringMetode>,
    pub low_stock_count: i64,
    pub out_of_stock_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitoringTransactionItem {
    pub id: i64,
    pub no_nota: i64,
    pub total: i64,
    pub metode_bayar: String,
    #[serde(default)]
    pub kasir_nama: Option<String>,
    #[serde(default)]
    pub source_device_id: Option<String>,
    #[serde(default)]
    pub stock_warning: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitoringTransactionsPage {
    #[serde(default)]
    pub items: Vec<MonitoringTransactionItem>,
    pub total: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LowStockItem {
    pub id: i64,
    pub nama: String,
    #[serde(default)]
    pub sku: Option<String>,
    pub stok: i64,
    pub stok_minimum: i64,
    pub status: String,
}

pub async fn fetch_monitoring_summary(
    base_url: &str,
    token: &str,
    tanggal: Option<&str>,
) -> Result<MonitoringSummary, ClientError> {
    let path = match tanggal.map(str::trim).filter(|value| !value.is_empty()) {
        Some(tanggal) => format!("/api/monitoring/summary?tanggal={tanggal}"),
        None => "/api/monitoring/summary".to_string(),
    };
    let value = get_json(base_url, Some(token), &path).await?;
    serde_json::from_value(value)
        .map_err(|e| ClientError::network(format!("Respons ringkasan tidak valid: {e}")))
}

pub async fn fetch_monitoring_transactions(
    base_url: &str,
    token: &str,
    tanggal: Option<&str>,
    kasir_id: Option<i64>,
) -> Result<MonitoringTransactionsPage, ClientError> {
    let mut query = Vec::new();
    if let Some(tanggal) = tanggal.map(str::trim).filter(|value| !value.is_empty()) {
        query.push(format!("tanggal={tanggal}"));
    }
    if let Some(kasir) = kasir_id {
        query.push(format!("kasir_id={kasir}"));
    }
    let path = if query.is_empty() {
        "/api/monitoring/transactions".to_string()
    } else {
        format!("/api/monitoring/transactions?{}", query.join("&"))
    };
    let value = get_json(base_url, Some(token), &path).await?;
    serde_json::from_value(value)
        .map_err(|e| ClientError::network(format!("Respons transaksi tidak valid: {e}")))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitoringDetailItem {
    pub id: i64,
    pub produk_id: i64,
    pub produk_nama: String,
    pub qty: i64,
    pub harga_satuan: i64,
    pub subtotal: i64,
}

/// Header detail selaras `models::transaksi::Transaksi` + metadata LAN.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitoringDetailHeader {
    pub id: i64,
    #[serde(default)]
    pub no_nota: i64,
    pub tipe: String,
    pub total: i64,
    pub metode_bayar: String,
    #[serde(default)]
    pub catatan: Option<String>,
    pub tanggal: String,
    pub created_at: String,
    #[serde(default)]
    pub pajak_nominal: i64,
    #[serde(default)]
    pub biaya_layanan: i64,
    #[serde(default)]
    pub ongkir: i64,
    #[serde(default)]
    pub dibayar: i64,
    #[serde(default)]
    pub user_id: Option<i64>,
    #[serde(default)]
    pub kasir_nama: Option<String>,
    #[serde(default)]
    pub source_device_id: Option<String>,
    #[serde(default)]
    pub stock_warning: bool,
    #[serde(default)]
    pub client_tx_uuid: Option<String>,
    #[serde(default)]
    pub supplier_id: Option<i64>,
    #[serde(default)]
    pub supplier_nama: Option<String>,
    #[serde(default)]
    pub sales_id: Option<i64>,
    #[serde(default)]
    pub sales_nama: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub sisa: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitoringTransactionDetail {
    pub header: MonitoringDetailHeader,
    pub items: Vec<MonitoringDetailItem>,
}

pub async fn fetch_monitoring_detail(
    base_url: &str,
    token: &str,
    transaksi_id: i64,
) -> Result<MonitoringTransactionDetail, ClientError> {
    let value = get_json(
        base_url,
        Some(token),
        &format!("/api/monitoring/transactions/{transaksi_id}"),
    )
    .await?;
    serde_json::from_value(value)
        .map_err(|e| ClientError::network(format!("Detail transaksi tidak valid: {e}")))
}

pub async fn fetch_low_stock(
    base_url: &str,
    token: &str,
) -> Result<Vec<LowStockItem>, ClientError> {
    let value = get_json(base_url, Some(token), "/api/monitoring/low-stock").await?;
    let items = value
        .get("items")
        .cloned()
        .unwrap_or_else(|| Value::Array(Vec::new()));
    serde_json::from_value(items)
        .map_err(|e| ClientError::network(format!("Respons stok tidak valid: {e}")))
}

enum WorkerOutcome {
    Idle,
    NetworkError,
    Batch(sync::SyncBatchResult),
}

/// Backoff eksponensial 5s -> 15s -> 30s -> 60s (maksimum).
fn next_backoff(current: Duration) -> Duration {
    if current < Duration::from_secs(15) {
        Duration::from_secs(15)
    } else if current < Duration::from_secs(30) {
        Duration::from_secs(30)
    } else {
        Duration::from_secs(60)
    }
}

/// Estimasi total transaksi offline dari cache `produk` lokal.
///
/// Produk yang tidak ada di cache dianggap 0 (fallback), sehingga UI tetap
/// menampilkan nominal wajar sebelum antrean tersinkron ke Server.
pub fn estimate_offline_total(conn: &Connection, input: &ClientTransactionInput) -> i64 {
    let mut subtotal: i64 = 0;
    for item in &input.items {
        if item.qty <= 0 {
            continue;
        }
        let harga: Option<i64> = conn
            .query_row(
                "SELECT CASE
                     WHEN COALESCE(harga_diskon,0) > 0
                      AND (diskon_berlaku_sampai IS NULL OR diskon_berlaku_sampai >= date('now'))
                     THEN harga_diskon ELSE harga_jual END
                 FROM produk WHERE id = ?1",
                params![item.produk_id],
                |row| row.get(0),
            )
            .optional()
            .ok()
            .flatten();
        if let Some(harga) = harga {
            subtotal = subtotal.saturating_add(harga.saturating_mul(item.qty));
        }
    }
    let diskon = input.diskon_nominal.unwrap_or(0).max(0).min(subtotal);
    subtotal
        .saturating_sub(diskon)
        .saturating_add(input.pajak_nominal.unwrap_or(0).max(0))
        .saturating_add(input.biaya_layanan.unwrap_or(0).max(0))
        .saturating_add(input.ongkir.unwrap_or(0).max(0))
        .max(0)
}

/// Worker latar belakang Client PC dengan jeda adaptif + emit `lan-sync-status`.
pub fn spawn_offline_sync_worker(app: tauri::AppHandle) {
    std::thread::Builder::new()
        .name("mikrokas-lan-sync".to_string())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(_) => return,
            };
            let mut backoff = Duration::from_secs(5);
            let mut delay = Duration::from_secs(5);
            loop {
                std::thread::sleep(delay);
                let app = app.clone();
                let outcome = runtime.block_on(async move {
                    use tauri::{Emitter, Manager};

                    let Some(state) = app.try_state::<crate::db::DbState>() else {
                        return WorkerOutcome::Idle;
                    };
                    let snapshot = {
                        let Ok(conn) = state.0.lock() else {
                            return WorkerOutcome::Idle;
                        };
                        RuntimeSnapshot::read(&conn)
                    };
                    let Ok(snapshot) = snapshot else {
                        return WorkerOutcome::Idle;
                    };
                    if snapshot.mode != "client_pc" || snapshot.token().is_err() {
                        return WorkerOutcome::Idle;
                    }
                    let has_pending = {
                        let Ok(conn) = state.0.lock() else {
                            return WorkerOutcome::Idle;
                        };
                        sync::count_pending(&conn).unwrap_or(0) > 0
                    };
                    if !has_pending {
                        return WorkerOutcome::Idle;
                    }
                    match sync_offline_queue(&state, snapshot).await {
                        Ok(batch) => {
                            if batch.processed > 0 {
                                let _ = app.emit("lan-sync-status", &batch);
                            }
                            WorkerOutcome::Batch(batch)
                        }
                        Err(_) => WorkerOutcome::NetworkError,
                    }
                });
                delay = match outcome {
                    WorkerOutcome::Idle => Duration::from_secs(15),
                    WorkerOutcome::NetworkError => {
                        backoff = next_backoff(backoff);
                        backoff
                    }
                    WorkerOutcome::Batch(batch) => {
                        if batch.synced > 0 {
                            backoff = Duration::from_secs(5);
                            Duration::from_secs(5)
                        } else if batch.processed == 0 {
                            Duration::from_secs(15)
                        } else if batch.auth_required {
                            // Jangan hammer Server saat sesi butuh login ulang.
                            Duration::from_secs(60)
                        } else {
                            backoff = next_backoff(backoff);
                            backoff
                        }
                    }
                };
            }
        })
        .ok();
}

/// Sinkronisasi antrean offline dengan pengirim transaksi nyata.
pub async fn sync_offline_queue(
    state: &crate::db::DbState,
    snapshot: RuntimeSnapshot,
) -> Result<sync::SyncBatchResult, String> {
    let base_url = snapshot.base_url()?;
    let token = snapshot.token()?.to_string();
    sync::process_pending_with_async(state, move |payload_json| {
        let base_url = base_url.clone();
        let token = token.clone();
        async move {
            // JSON korup = kesalahan permanen (400) agar baris ditandai FAILED
            // dan item PENDING_SYNC berikutnya tetap diproses FIFO.
            let payload: Value = serde_json::from_str(&payload_json)
                .map_err(|e| ClientError::http(400, format!("Payload antrean rusak: {e}")))?;
            let response = post_transaction(&base_url, &token, &payload).await?;
            let transaksi_id = response
                .get("transaksi_id")
                .and_then(|value| value.as_i64())
                .unwrap_or(0);
            Ok(sync::SyncOutcome { transaksi_id })
        }
    })
    .await
}
