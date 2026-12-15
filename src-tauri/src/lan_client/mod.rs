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
use std::time::{Duration, Instant};

/// Batas waktu permintaan biasa (`GET`/`POST` API). R1: dinaikkan dari 5s ke 15s
/// agar koneksi HTTPS/Tunnel yang lebih lambat tidak gagal prematur.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
/// Batas waktu health probe per endpoint. R1: dinaikkan dari 4s ke 15s agar
/// endpoint Tailscale (100.x) yang lambat tetap sempat menjawab; probing
/// paralel + short-circuit mencegah total tunggu 15s saat endpoint utama sehat.
pub const HEALTH_TIMEOUT: Duration = Duration::from_secs(15);
pub const LOGO_MAX_BYTES: usize = 200 * 1024;
pub const METODE_BAYAR_VALID: [&str; 4] = ["tunai", "qris", "transfer", "lainnya"];

/// Kode error terstruktur klien LAN.
///
/// Frontend memetakan kode ini ke pesan STE Indonesia dan aksi pemulihan
/// (lihat `src/content/androidOnboardingCopy.js` pada Slice 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientErrorCode {
    /// Server tidak dapat dihubungi di seluruh kandidat IP.
    ServerUnreachable,
    /// Kandidat health menjawab, tetapi `server_id` bukan Server yang dituju.
    WrongServer,
    /// Server tidak mengirim `server_id` dan klien belum diizinkan menerimanya.
    UnverifiedServer,
    /// Permintaan melewati batas waktu jaringan (`HEALTH_TIMEOUT`/`REQUEST_TIMEOUT`).
    NetworkTimeout,
    /// Server membalas HTTP 429 beserta `retry_after_seconds`.
    RateLimited,
    /// Token sesi sudah kedaluwarsa di Server.
    TokenExpired,
    /// Token sesi tidak valid atau sudah dicabut.
    TokenInvalid,
    /// Perangkat ditolak/dicabut oleh Server.
    DeviceRejected,
    /// Payload/parameter dari klien tidak valid.
    InvalidPayload,
}

impl ClientErrorCode {
    /// Nama kode stabil untuk JSON dan log, mis. `server_unreachable`.
    #[allow(dead_code)] // Dipakai unit test + pemetaan pesan frontend (Slice 2).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ServerUnreachable => "server_unreachable",
            Self::WrongServer => "wrong_server",
            Self::UnverifiedServer => "unverified_server",
            Self::NetworkTimeout => "network_timeout",
            Self::RateLimited => "rate_limited",
            Self::TokenExpired => "token_expired",
            Self::TokenInvalid => "token_invalid",
            Self::DeviceRejected => "device_rejected",
            Self::InvalidPayload => "invalid_payload",
        }
    }
}

/// Kesalahan klien LAN.
///
/// Serialisasi ke JS menghasilkan JSON terstruktur:
/// `{ "code": "...", "message": "...", "attempted_ips": [...], "retry_after_seconds": N }`.
/// `status` hanya dipakai percabangan internal Rust dan tidak dikirim ke frontend.
#[derive(Debug, Clone, Serialize)]
pub struct ClientError {
    /// Kode terstruktur untuk pemetaan pesan/recovery di frontend.
    pub code: ClientErrorCode,
    pub message: String,
    /// IP kandidat yang sudah dicoba saat probing; kosong bila tidak relevan.
    pub attempted_ips: Vec<String>,
    /// Detik sampai klien boleh mencoba lagi (hanya HTTP 429).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_after_seconds: Option<u64>,
    /// Status HTTP asal error (`None` = gagal jaringan/timeout).
    #[serde(skip)]
    pub status: Option<u16>,
}

/// Petakan status HTTP + pesan Server ke kode error terstruktur.
///
/// Aturan utama:
/// - `429` → `rate_limited` (dengan `retry_after_seconds` dari body Server).
/// - `503` → `server_unreachable` (Server belum menyelesaikan setup awal);
///   `unverified_server` HANYA berasal dari `evaluate_server_id` saat
///   `server_id` yang diharapkan tidak dikirim `/api/health`.
/// - `401` dengan kata `kadaluarsa`/`expired` → `token_expired`, selain itu `token_invalid`.
/// - `403` → `device_rejected` (perangkat dicabut/ditolak).
/// - `400`/`404` → `invalid_payload`/`wrong_server`.
pub fn classify_error_code(status: u16, message: &str) -> ClientErrorCode {
    let lower = message.to_ascii_lowercase();
    match status {
        429 => ClientErrorCode::RateLimited,
        503 => ClientErrorCode::ServerUnreachable,
        401 => {
            if lower.contains("kadaluarsa") || lower.contains("expired") {
                ClientErrorCode::TokenExpired
            } else {
                ClientErrorCode::TokenInvalid
            }
        }
        403 => ClientErrorCode::DeviceRejected,
        400 => ClientErrorCode::InvalidPayload,
        404 => ClientErrorCode::WrongServer,
        408 | 504 => ClientErrorCode::NetworkTimeout,
        _ => ClientErrorCode::ServerUnreachable,
    }
}

impl ClientError {
    /// Error dengan kode eksplisit tanpa status HTTP.
    pub fn new(code: ClientErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            attempted_ips: Vec::new(),
            retry_after_seconds: None,
            status: None,
        }
    }

    /// Gagal jaringan umum: server tidak terjangkau.
    pub fn network(message: impl Into<String>) -> Self {
        Self::new(ClientErrorCode::ServerUnreachable, message)
    }

    /// Alias lama `network` agar pemanggil lama tetap kompatibel.
    pub fn message(message: impl Into<String>) -> Self {
        Self::network(message)
    }

    /// Error HTTP dari Server; kode diturunkan dari status + pesan.
    pub fn http(status: u16, message: impl Into<String>) -> Self {
        Self::http_with_retry(status, message, None)
    }

    /// Error HTTP dengan `retry_after_seconds` opsional (dipakai HTTP 429).
    pub fn http_with_retry(
        status: u16,
        message: impl Into<String>,
        retry_after_seconds: Option<u64>,
    ) -> Self {
        let message = message.into();
        let code = classify_error_code(status, &message);
        Self {
            code,
            message,
            attempted_ips: Vec::new(),
            // Hanya HTTP 429 yang membawa hitung mundur; status lain mengabaikannya.
            retry_after_seconds: if code == ClientErrorCode::RateLimited {
                retry_after_seconds
            } else {
                None
            },
            status: Some(status),
        }
    }

    /// Server tidak dapat dihubungi di semua kandidat IP.
    pub fn server_unreachable(message: impl Into<String>) -> Self {
        Self::new(ClientErrorCode::ServerUnreachable, message)
    }

    /// Server terjangkau, tetapi bukan Server Kasir yang dituju.
    pub fn wrong_server(message: impl Into<String>) -> Self {
        Self::new(ClientErrorCode::WrongServer, message)
    }

    /// Server terjangkau, tetapi tidak mengirim identitas `server_id`.
    pub fn unverified_server(message: impl Into<String>) -> Self {
        Self::new(ClientErrorCode::UnverifiedServer, message)
    }

    /// Permintaan melewati batas waktu jaringan.
    pub fn network_timeout(message: impl Into<String>) -> Self {
        Self::new(ClientErrorCode::NetworkTimeout, message)
    }

    /// Server membatasi laju permintaan (HTTP 429).
    #[allow(dead_code)] // Konstruktor eksplisit untuk pemetaan error frontend (Slice 2).
    pub fn rate_limited(message: impl Into<String>, retry_after_seconds: u64) -> Self {
        Self {
            code: ClientErrorCode::RateLimited,
            message: message.into(),
            attempted_ips: Vec::new(),
            retry_after_seconds: Some(retry_after_seconds.max(1)),
            status: Some(429),
        }
    }

    /// Token sesi sudah kedaluwarsa.
    #[allow(dead_code)] // Konstruktor eksplisit untuk pemetaan error frontend (Slice 2).
    pub fn token_expired(message: impl Into<String>) -> Self {
        Self::new(ClientErrorCode::TokenExpired, message)
    }

    /// Token sesi tidak valid/dicabut.
    #[allow(dead_code)] // Konstruktor eksplisit untuk pemetaan error frontend (Slice 2).
    pub fn token_invalid(message: impl Into<String>) -> Self {
        Self::new(ClientErrorCode::TokenInvalid, message)
    }

    /// Perangkat ditolak/dicabut oleh Server.
    pub fn device_rejected(message: impl Into<String>) -> Self {
        Self::new(ClientErrorCode::DeviceRejected, message)
    }

    /// Payload/parameter klien tidak valid.
    pub fn invalid_payload(message: impl Into<String>) -> Self {
        Self::new(ClientErrorCode::InvalidPayload, message)
    }

    /// Lampirkan daftar IP kandidat yang sudah dicoba (untuk pesan diagnostik).
    pub fn with_attempted_ips(mut self, attempted_ips: Vec<String>) -> Self {
        self.attempted_ips = attempted_ips;
        self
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
    /// IP/host legacy (kompatibel UI lama); boleh berisi URL penuh.
    pub server_ip: Option<String>,
    pub server_port: i64,
    pub device_id: String,
    pub device_name: String,
    pub device_secret: Option<String>,
    pub paired_server_name: Option<String>,
    pub session_token: Option<String>,
    /// Semua kandidat endpoint (LAN + remote) hasil decode `server_endpoints_json`.
    pub server_endpoints: Vec<String>,
    /// Endpoint pemenang pairing/failover terakhir.
    pub active_endpoint_url: Option<String>,
    /// Identitas Server untuk verifikasi failover (kolom opsional).
    #[allow(dead_code)]
    pub server_instance_id: Option<String>,
}

impl RuntimeSnapshot {
    /// Baca snapshot runtime dengan aman terhadap DB lama yang belum punya
    /// kolom endpoint baru (kolom dibaca sebagai `NULL` bila tidak ada).
    ///
    /// Returns:
    /// - `Ok(Self)` bila baris id = 1 ada.
    /// - `Err(String)` bila query gagal.
    ///
    /// Side effects: memanggil `ensure_runtime_config` (seed baris bila kosong).
    pub fn read(conn: &Connection) -> Result<Self, String> {
        crate::db::ensure_runtime_config(conn);
        let endpoints_column = if crate::db::column_exists(
            conn,
            "app_runtime_config",
            "server_endpoints_json",
        ) {
            "server_endpoints_json"
        } else {
            "NULL"
        };
        let active_column = if crate::db::column_exists(conn, "app_runtime_config", "active_endpoint_url")
        {
            "active_endpoint_url"
        } else {
            "NULL"
        };
        let instance_column =
            if crate::db::column_exists(conn, "app_runtime_config", "server_instance_id") {
                "server_instance_id"
            } else {
                "NULL"
            };
        let query = format!(
            "SELECT mode, server_ip, server_port, device_id, device_name, device_secret,
                    paired_server_name, session_token, {endpoints_column}, {active_column},
                    {instance_column}
             FROM app_runtime_config WHERE id = 1"
        );
        conn.query_row(
            &query,
            [],
            |row| {
                let raw_endpoints: Option<String> = row.get(8)?;
                let server_endpoints = raw_endpoints
                    .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|url| normalize_endpoint_url(&url, None).ok())
                    .collect();
                let active_endpoint_url: Option<String> = row.get(9)?;
                Ok(Self {
                    mode: row.get(0)?,
                    server_ip: row.get(1)?,
                    server_port: row.get(2)?,
                    device_id: row.get(3)?,
                    device_name: row.get(4)?,
                    device_secret: row.get(5)?,
                    paired_server_name: row.get(6)?,
                    session_token: row.get(7)?,
                    server_endpoints,
                    active_endpoint_url,
                    server_instance_id: row.get(10)?,
                })
            },
        )
        .map_err(|e| e.to_string())
    }

    /// URL dasar untuk permintaan HTTP: active endpoint → endpoint tersimpan →
    /// fallback `server_ip`/`server_port`.
    ///
    /// Bila `server_ip` sudah mengandung `http://`/`https://`, nilai itu
    /// dikembalikan apa adanya (tanpa menambah skema/port).
    pub fn base_url(&self) -> Result<String, String> {
        if let Some(active) = self
            .active_endpoint_url
            .as_deref()
            .map(str::trim)
            .filter(|url| !url.is_empty())
        {
            return normalize_endpoint_url(active, None)
                .map_err(|error| error.message);
        }
        if let Some(endpoint) = self.server_endpoints.first() {
            return Ok(endpoint.clone());
        }
        let ip = self
            .server_ip
            .as_deref()
            .map(str::trim)
            .filter(|ip| !ip.is_empty())
            .ok_or_else(|| "Server LAN belum dikonfigurasi".to_string())?;
        let default_port = u16::try_from(self.server_port).ok().filter(|port| *port > 0);
        normalize_endpoint_url(ip, default_port).map_err(|error| error.message)
    }

    /// Semua endpoint unik yang diketahui, diurutkan: active → tersimpan → fallback.
    pub fn all_endpoints(&self) -> Vec<String> {
        let mut result: Vec<String> = Vec::new();
        let mut push = |raw: &str, default_port: Option<u16>| {
            if let Ok(url) = normalize_endpoint_url(raw, default_port) {
                if !result.contains(&url) {
                    result.push(url);
                }
            }
        };
        if let Some(active) = self.active_endpoint_url.as_deref() {
            push(active, None);
        }
        for endpoint in &self.server_endpoints {
            push(endpoint, None);
        }
        if let Some(ip) = self
            .server_ip
            .as_deref()
            .map(str::trim)
            .filter(|ip| !ip.is_empty())
        {
            let default_port = u16::try_from(self.server_port).ok().filter(|port| *port > 0);
            push(ip, default_port);
        }
        result
    }

    /// URL WebSocket events berdasarkan skema base URL (ws untuk HTTP, wss untuk HTTPS).
    pub fn ws_url(&self) -> Result<String, String> {
        http_to_ws_url(&self.base_url()?)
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
        .map_err(|e| ClientError::server_unreachable(format!("Gagal membuat HTTP client: {e}")))
}

/// Petakan error `reqwest` ke `network_timeout` atau `server_unreachable`.
///
/// Parameters:
/// - `context`: awalan pesan Indonesia, mis. `"Gagal menghubungi server"`.
/// - `error`: error transport dari `reqwest`.
fn network_error(context: &str, error: reqwest::Error) -> ClientError {
    if error.is_timeout() {
        ClientError::network_timeout(format!("{context}: {error}"))
    } else {
        ClientError::server_unreachable(format!("{context}: {error}"))
    }
}

async fn parse_response(response: reqwest::Response) -> Result<Value, ClientError> {
    let status = response.status().as_u16();
    let text = response
        .text()
        .await
        .map_err(|e| ClientError::server_unreachable(format!("Gagal membaca respons: {e}")))?;
    if !(200..300).contains(&status) {
        let parsed = serde_json::from_str::<Value>(&text).ok();
        let message = parsed
            .as_ref()
            .and_then(|value| {
                value
                    .get("error")
                    .and_then(|error| error.as_str())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| text.chars().take(300).collect());
        // HTTP 429 dari LAN Server menyertakan hitung mundur di body JSON.
        let retry_after_seconds = parsed.as_ref().and_then(|value| {
            value
                .get("retry_after_seconds")
                .and_then(|seconds| seconds.as_u64())
        });
        return Err(ClientError::http_with_retry(
            status,
            message,
            retry_after_seconds,
        ));
    }
    serde_json::from_str(&text)
        .map_err(|e| ClientError::server_unreachable(format!("Respons JSON tidak valid: {e}")))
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
        .map_err(|e| network_error("Gagal menghubungi server", e))?;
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
        .map_err(|e| network_error("Gagal menghubungi server", e))?;
    parse_response(response).await
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerHealthResponse {
    pub status: String,
    pub app: String,
    pub version: String,
    pub store_name: String,
    /// Identitas stabil Server (UUID); `None` untuk Server versi lama (v4.0.x).
    #[serde(default)]
    pub server_id: Option<String>,
    pub server_time: String,
}

/// Uji `GET /api/health` dengan timeout 4 detik.
pub async fn test_connection(base_url: &str) -> Result<ServerHealthResponse, ClientError> {
    let client = http_client(HEALTH_TIMEOUT)?;
    let response = client
        .get(format!("{base_url}/api/health"))
        .send()
        .await
        .map_err(|e| network_error("Gagal menghubungi server", e))?;
    let value = parse_response(response).await?;
    serde_json::from_value(value)
        .map_err(|e| ClientError::server_unreachable(format!("Respons health tidak valid: {e}")))
}

/// Simpan koneksi aktif beserta endpoint penuhnya (valid untuk HTTP/HTTPS).
///
/// Parameters:
/// - `conn`: koneksi SQLite dengan tabel `app_runtime_config`.
/// - `base_url`: origin tervalidasi (`http://`/`https://`).
/// - `mode`: `client_pc`/`client_mobile`.
/// - `store_name`: nama toko Server untuk UI legacy.
///
/// Returns:
/// - `Ok(())` bila UPDATE berhasil.
/// - `Err(String)` bila mode/URL tidak valid atau query gagal.
///
/// Side effects:
/// - Menulis `active_endpoint_url`, `server_endpoints_json`, `server_ip`,
///   `server_port`, `paired_server_name`, `mode`, `updated_at`.
pub fn save_connection_with_endpoint(
    conn: &Connection,
    base_url: &str,
    mode: &str,
    store_name: &str,
) -> Result<(), String> {
    if !matches!(mode, "client_pc" | "client_mobile") {
        return Err(format!("Mode client tidak valid: {mode}"));
    }
    let winner = normalize_endpoint_url(base_url, None)
        .map_err(|error| error.message)?;
    let (host, port) = endpoint_host_port(&winner)?;
    let endpoints_json = serde_json::to_string(&[winner.clone()]).map_err(|e| e.to_string())?;

    ensure_endpoint_columns(conn);
    crate::db::ensure_runtime_config(conn);
    conn.execute(
        "UPDATE app_runtime_config
         SET server_ip = ?1, server_port = ?2, mode = ?3, paired_server_name = ?4,
             active_endpoint_url = ?5, server_endpoints_json = ?6,
             updated_at = datetime('now')
         WHERE id = 1",
        params![host, port, mode, store_name, winner, endpoints_json],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Simpan IP/port server + mode setelah uji koneksi sukses (API legacy).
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
    /// Kandidat IP tambahan dari Server (maksimal 4, fisik dulu).
    #[serde(default)]
    pub candidates: Vec<String>,
    /// Endpoint penuh tambahan (LAN/HTTPS) dari QR generasi baru; kompatibel
    /// dengan QR v4.0.x/v4.1 yang tidak memiliki field ini.
    #[serde(default)]
    pub endpoints: Vec<String>,
    /// Identitas stabil Server (UUID) untuk memastikan klien terhubung ke Server benar.
    #[serde(default)]
    pub server_id: Option<String>,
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

/// Batas maksimum kandidat IP yang diprobe agar pairing tetap cepat.
pub const MAX_CANDIDATE_IPS: usize = 4;

/// Bersihkan daftar kandidat IP sebelum probing.
///
/// Parameters:
/// - `primary_ip`: IP utama dari QR (selalu dicoba lebih dulu).
/// - `candidates`: IP tambahan dari QR/Server.
/// - `max_count`: batas jumlah kandidat (dipaksa maksimal [`MAX_CANDIDATE_IPS`]).
///
/// Returns:
/// - `Vec<String>` unik, tanpa spasi kosong, urut prioritas, maksimal 4 entri.
pub fn dedupe_candidate_ips(
    primary_ip: &str,
    candidates: &[String],
    max_count: usize,
) -> Vec<String> {
    let limit = max_count.min(MAX_CANDIDATE_IPS);
    let mut result: Vec<String> = Vec::new();
    if limit == 0 {
        return result;
    }
    let ordered = std::iter::once(primary_ip).chain(candidates.iter().map(String::as_str));
    for raw in ordered {
        let trimmed = raw.trim();
        if trimmed.is_empty() || result.iter().any(|existing| existing == trimmed) {
            continue;
        }
        result.push(trimmed.to_string());
        if result.len() >= limit {
            break;
        }
    }
    result
}

/// Gabungkan endpoint penuh + IP utama + kandidat IP menjadi daftar unik terurut.
///
/// Parameters:
/// - `primary_ip`: alamat utama QR/manual (boleh IP mentah atau URL penuh).
/// - `port`: port default untuk alamat tanpa skema; diabaikan untuk URL penuh.
/// - `candidates`: kandidat IP tambahan dari QR.
/// - `endpoints`: kandidat URL penuh dari QR generasi baru (boleh HTTPS).
/// - `max_count`: batas jumlah endpoint (dibatasi keras [`MAX_ENDPOINT_CANDIDATES`]).
///
/// Returns:
/// - `Vec<String>` URL tervalidasi, dedupe, LAN lebih dulu lalu external/HTTPS,
///   masing-masing mempertahankan urutan asal, maksimal 6 entri.
/// - Entri invalid dilewati (QR lama tetap kompatibel).
///
/// Side effects: tidak ada.
pub fn dedupe_candidate_endpoints(
    primary_ip: &str,
    port: u16,
    candidates: &[String],
    endpoints: &[String],
    max_count: usize,
) -> Vec<String> {
    let default_port = if port > 0 { Some(port) } else { None };
    let mut lan = Vec::new();
    let mut external = Vec::new();

    let mut push = |raw: &str, use_default_port: bool| {
        let port = if use_default_port { default_port } else { None };
        if let Ok(url) = normalize_endpoint_url(raw, port) {
            // Prioritas ditentukan dari URL hasil normalisasi, bukan teks mentah
            // (IP tanpa skema tetap terdeteksi sebagai LAN).
            let list = if is_local_lan_endpoint(&url) {
                &mut lan
            } else {
                &mut external
            };
            if !list.contains(&url) {
                list.push(url);
            }
        }
    };

    // Endpoint penuh dari QR lebih dulu, lalu primary/candidates legacy.
    for raw in endpoints {
        push(raw, false);
    }
    push(primary_ip, true);
    for raw in candidates {
        push(raw, true);
    }

    let mut result = lan;
    result.extend(external);
    result.truncate(max_count.min(MAX_ENDPOINT_CANDIDATES));
    result
}

/// Batas keras jumlah endpoint unik yang diprobe (LAN + remote).
///
/// `MAX_CANDIDATE_IPS` sengaja dipertahankan pada 4 untuk kompatibilitas QR lama;
/// endpoint baru memakai batas ini agar hingga 6 URL bisa diuji tanpa waiting lama.
pub const MAX_ENDPOINT_CANDIDATES: usize = 6;

/// Normalisasi satu URL endpoint atau host/IP mentah menjadi origin bersih.
///
/// Parameters:
/// - `raw`: URL lengkap (`https://host[:port]`, `http://host[:port]`) atau host/IP
///   tanpa skema. Spasi/karakter kontrol, path, query, dan fragment ditolak.
/// - `default_port`: port yang dipakai HANYA untuk input tanpa skema; diabaikan
///   untuk URL lengkap (port implisit tetap 80/443 sesuai skema).
///
/// Returns:
/// - `Ok(String)` origin tanpa trailing slash, mis. `https://abc.trycloudflare.com`.
/// - `Err(ClientError::invalid_payload)` bila input kosong/malformed/skema bukan HTTP.
pub fn normalize_endpoint_url(raw: &str, default_port: Option<u16>) -> Result<String, ClientError> {
    let invalid = || ClientError::invalid_payload(format!("Alamat endpoint tidak valid: {raw}"));
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|character| character.is_whitespace() || character.is_control())
    {
        return Err(invalid());
    }

    let (scheme, authority) = match trimmed.split_once("://") {
        Some((scheme, authority)) => {
            let scheme = scheme.to_ascii_lowercase();
            if scheme != "http" && scheme != "https" {
                return Err(invalid());
            }
            (scheme, authority.to_string())
        }
        None => {
            let port = default_port.filter(|port| *port > 0).ok_or_else(invalid)?;
            ("http".to_string(), format!("{trimmed}:{port}"))
        }
    };

    let authority = authority.trim_end_matches('/');
    if authority.is_empty()
        || authority.contains('/')
        || authority.contains('?')
        || authority.contains('#')
        || authority.contains('@')
    {
        return Err(invalid());
    }
    if authority.starts_with('[') || authority.contains(']') {
        // IPv6 literal tidak dipakai QR/UI; tolak daripada menghasilkan URL ambigu.
        return Err(invalid());
    }

    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port_text)) => {
            let port: u16 = port_text.parse().map_err(|_| invalid())?;
            if port == 0 {
                return Err(invalid());
            }
            (host, Some(port))
        }
        None => (authority, None),
    };
    if host.is_empty() || host.contains(':') {
        return Err(invalid());
    }

    match port {
        Some(port) => Ok(format!("{scheme}://{host}:{port}")),
        None => Ok(format!("{scheme}://{host}")),
    }
}

/// Ubah origin HTTP(S) menjadi URL WebSocket events.
///
/// Parameters:
/// - `base_url`: origin yang sudah dinormalisasi (atau host mentah + port implisit).
///
/// Returns:
/// - `Ok(String)` `wss://host[:port]/ws/events` untuk HTTPS, `ws://...` untuk HTTP.
/// - `Err(String)` bila `base_url` tidak valid.
///
/// Side effects: tidak ada; murni transformasi string.
pub fn http_to_ws_url(base_url: &str) -> Result<String, String> {
    let origin = normalize_endpoint_url(base_url, None)
        .map_err(|error| error.message)?;
    if let Some(rest) = origin.strip_prefix("https://") {
        Ok(format!("wss://{rest}/ws/events"))
    } else if let Some(rest) = origin.strip_prefix("http://") {
        Ok(format!("ws://{rest}/ws/events"))
    } else {
        Err("Skema endpoint tidak didukung".to_string())
    }
}

/// True bila endpoint adalah LAN lokal (HTTP + IP privat/CGNAT/localhost).
///
/// Dipakai untuk mengurutkan prioritas: LAN lebih cepat dan lebih murah daripada
/// relay HTTPS, sehingga harus menang bila keduanya sehat.
pub fn is_local_lan_endpoint(url: &str) -> bool {
    let trimmed = url.trim();
    let Some((scheme, authority)) = trimmed.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("http") {
        return false;
    }
    let host = authority
        .split_once('@')
        .map(|(_, rest)| rest)
        .unwrap_or(authority)
        .split(':')
        .next()
        .unwrap_or_default()
        .trim_end_matches('/');
    if host.eq_ignore_ascii_case("localhost") || host.starts_with("127.") || host == "::1" {
        return true;
    }
    let octets: Vec<u16> = host.split('.').map(|part| part.parse().unwrap_or(999)).collect();
    if octets.len() != 4 {
        return false;
    }
    let [first, second, _, _] = [octets[0], octets[1], octets[2], octets[3]];
    (first == 10)
        || (first == 172 && (16..=31).contains(&second))
        || (first == 192 && second == 168)
        || (first == 100 && (64..=127).contains(&second))
}

/// Pisahkan host dan port efektif dari sebuah endpoint.
///
/// Parameters:
/// - `url`: origin HTTP(S); port implisit 443 untuk HTTPS dan 80 untuk HTTP.
///
/// Returns:
/// - `Ok((host, port))` untuk disimpan ke kolom legacy `server_ip`/`server_port`.
/// - `Err(String)` bila URL tidak valid.
pub fn endpoint_host_port(url: &str) -> Result<(String, u16), String> {
    let origin = normalize_endpoint_url(url, None).map_err(|error| error.message)?;
    let separator = origin.find("://").map(|index| index + 3).unwrap_or(0);
    let (scheme, authority) = origin.split_at(separator);
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port_text)) => {
            let port: u16 = port_text
                .parse()
                .map_err(|_| format!("Port endpoint tidak valid: {url}"))?;
            (host.to_string(), port)
        }
        None => {
            let default = if scheme.starts_with("https") { 443 } else { 80 };
            (authority.to_string(), default)
        }
    };
    Ok((host, port))
}

/// Keputusan kecocokan `server_id` untuk satu kandidat health.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerIdDecision {
    /// Kandidat diterima (cocok, atau Server lama tanpa `server_id`).
    Accept,
    /// `server_id` berbeda: lewati kandidat ini.
    Mismatch,
    /// Server tidak mengirim `server_id` dan belum diizinkan menerimanya.
    Unverified,
}

/// Terapkan aturan 4 kasus `server_id` pada hasil health satu kandidat.
///
/// Parameters:
/// - `expected`: `server_id` dari QR (`None` untuk QR v4.0.x / input manual).
/// - `actual`: `server_id` dari `/api/health` (`None` untuk Server lama).
/// - `allow_unverified`: izinkan Server tanpa `server_id` (konfirmasi pengguna).
///
/// Returns:
/// - `Accept` bila cocok atau `expected` kosong.
/// - `Mismatch` bila keduanya ada tetapi berbeda.
/// - `Unverified` bila `expected` ada, `actual` kosong, dan belum diizinkan.
pub fn evaluate_server_id(
    expected: Option<&str>,
    actual: Option<&str>,
    allow_unverified: bool,
) -> ServerIdDecision {
    let expected = expected.map(str::trim).filter(|value| !value.is_empty());
    let actual = actual.map(str::trim).filter(|value| !value.is_empty());
    match (expected, actual) {
        (Some(expected), Some(actual)) if expected == actual => ServerIdDecision::Accept,
        (Some(_), Some(_)) => ServerIdDecision::Mismatch,
        (Some(_), None) => {
            if allow_unverified {
                ServerIdDecision::Accept
            } else {
                ServerIdDecision::Unverified
            }
        }
        // QR lama/manual tidak membawa identitas: percayai health response langsung.
        (None, _) => ServerIdDecision::Accept,
    }
}

/// Health yang diterima beserta indeks prioritas endpoint-nya.
#[derive(Debug, Clone)]
struct AcceptedEndpoint {
    index: usize,
    url: String,
    health: ServerHealthResponse,
}

/// Pilih health terbaik: LAN lebih diutamakan, lalu indeks terkecil (prioritas QR).
fn choose_accepted(accepts: &[AcceptedEndpoint]) -> Option<AcceptedEndpoint> {
    accepts
        .iter()
        .filter(|candidate| is_local_lan_endpoint(&candidate.url))
        .min_by_key(|candidate| candidate.index)
        .cloned()
        .or_else(|| accepts.iter().min_by_key(|candidate| candidate.index).cloned())
}

/// Probe banyak endpoint secara paralel dengan short-circuit cepat.
///
/// Parameters:
/// - `endpoints`: URL origin (`http://`/`https://`) berurutan sesuai prioritas.
/// - `expected_server_id`: `server_id` dari QR (`None` = legacy/manual).
/// - `allow_unverified_server`: izinkan Server tanpa `server_id`.
///
/// Returns:
/// - `Ok((url, health))` segera setelah winner sah ditemukan; probe lain di-abort.
/// - `Err(ClientError)` berstruktur dengan prioritas `wrong_server` >
///   `unverified_server` > `network_timeout` > `server_unreachable`, dan
///   `attempted_ips` berisi semua endpoint yang dicoba.
///
/// Aturan short-circuit:
/// - index 0 yang `Accept` langsung menang.
/// - LAN yang `Accept` menang setelah probe ber-indeks lebih rendah selesai
///   atau setelah tungu 300ms.
/// - Remote yang `Accept` memberi jendela kasih 1.2 detik agar LAN sempat menang;
///   bila tidak ada LAN sehat dalam jendela itu, remote langsung dipilih.
///
/// Side effects: hanya `GET /api/health`; tidak menulis database.
pub async fn probe_endpoints_and_select(
    endpoints: &[String],
    expected_server_id: Option<&str>,
    allow_unverified_server: bool,
) -> Result<(String, ServerHealthResponse), ClientError> {
    let urls: Vec<String> = endpoints
        .iter()
        .filter_map(|raw| normalize_endpoint_url(raw, None).ok())
        .collect();
    if urls.is_empty() {
        return Err(ClientError::invalid_payload("Alamat server tidak valid"));
    }

    // Probe semua kandidat sekaligas; QUEUE hasilnya dan ambil keputusan segera
    // setelah satu health sah masuk (bukan menunggu 15 detik semua kandidat).
    let mut probes = tokio::task::JoinSet::new();
    for (index, url) in urls.iter().cloned().enumerate() {
        probes.spawn(async move {
            let result = test_connection(&url).await;
            (index, url, result)
        });
    }

    let mut results: Vec<Option<Result<ServerHealthResponse, ClientError>>> = vec![None; urls.len()];
    let mut completed = vec![false; urls.len()];
    let mut accepts: Vec<AcceptedEndpoint> = Vec::new();
    let mut deadline: Option<Instant> = None;
    let mut finalized: Option<AcceptedEndpoint> = None;

    while !probes.is_empty() {
        // Tanpa keputusan, tunggu maksimal sedikit lebih lama dari HEALTH_TIMEOUT;
        // setiap task sendiri sudah punya timeout 15 detik.
        let wait = deadline
            .map(|limit| limit.saturating_duration_since(Instant::now()))
            .unwrap_or(HEALTH_TIMEOUT + Duration::from_secs(2));
        if wait.is_zero() {
            break;
        }
        match tokio::time::timeout(wait, probes.join_next()).await {
            Ok(Some(joined)) => {
                if let Ok((index, url, result)) = joined {
                    completed[index] = true;
                    if let Ok(health) = &result {
                        if evaluate_server_id(
                            expected_server_id,
                            health.server_id.as_deref(),
                            allow_unverified_server,
                        ) == ServerIdDecision::Accept
                        {
                            accepts.push(AcceptedEndpoint {
                                index,
                                url: url.clone(),
                                health: health.clone(),
                            });
                        }
                    }
                    results[index] = Some(result);
                }
            }
            // deadline habis atau semua task selesai: keluar dan ambil keputusan terbaik.
            Ok(None) | Err(_) => break,
        }

        let Some(winner) = choose_accepted(&accepts) else {
            continue;
        };
        if winner.index == 0 {
            finalized = Some(winner);
            break;
        }
        let lan_winner = is_local_lan_endpoint(&winner.url);
        let earlier_pending = (0..winner.index).any(|index| !completed[index]);
        let lan_pending = !lan_winner
            && urls
                .iter()
                .enumerate()
                .any(|(index, url)| !completed[index] && is_local_lan_endpoint(url));

        if !lan_winner && lan_pending {
            // Semua LAN sudah selesai/gagal: tidak perlu memakai jendela kasih penuh.
            let all_lan_done = urls
                .iter()
                .enumerate()
                .all(|(index, url)| completed[index] || !is_local_lan_endpoint(url));
            if all_lan_done {
                finalized = Some(winner);
                break;
            }
        }
        if !earlier_pending && !lan_pending {
            finalized = Some(winner);
            break;
        }

        let window = if !lan_winner && lan_pending {
            Duration::from_millis(1200)
        } else {
            Duration::from_millis(300)
        };
        let next_deadline = Instant::now() + window;
        deadline = Some(match deadline {
            Some(existing) => existing.min(next_deadline),
            None => next_deadline,
        });
    }

    // Batalkan probe yang masih berjalan agar klien tidak menunggu sisa timeout.
    probes.abort_all();
    if let Some(winner) = finalized.or_else(|| choose_accepted(&accepts)) {
        return Ok((winner.url, winner.health));
    }

    let mut saw_mismatch = false;
    let mut saw_unverified = false;
    let mut saw_timeout = false;
    for result in results.into_iter().flatten() {
        match result {
            Ok(health) => {
                match evaluate_server_id(
                    expected_server_id,
                    health.server_id.as_deref(),
                    allow_unverified_server,
                ) {
                    ServerIdDecision::Accept => {}
                    ServerIdDecision::Mismatch => saw_mismatch = true,
                    ServerIdDecision::Unverified => saw_unverified = true,
                }
            }
            Err(error) => {
                if error.code == ClientErrorCode::NetworkTimeout {
                    saw_timeout = true;
                }
            }
        }
    }

    let error = if saw_mismatch {
        ClientError::wrong_server(
            "Server yang terjangkau bukan Server Kasir yang dituju. Pastikan QR berasal dari Server yang benar.",
        )
    } else if saw_unverified {
        ClientError::unverified_server(
            "Server tidak mengirim identitas. Periksa kembali alamat Server atau konfirmasi Server tanpa identitas.",
        )
    } else if saw_timeout {
        ClientError::network_timeout(format!(
            "Server tidak merespons dalam batas waktu {} detik.",
            HEALTH_TIMEOUT.as_secs()
        ))
    } else {
        ClientError::server_unreachable("Server tidak dapat dihubungi pada semua kandidat IP.")
    };
    Err(error.with_attempted_ips(urls))
}

/// Probe kandidat IP legacy (Tanpa field `endpoints`) memakai engine yang sama.
///
/// Parameters/returns mengikuti [`probe_endpoints_and_select`]; `port` dipakai
/// sebagai default untuk kandidat berupa host/IP mentah.
pub async fn probe_candidates_and_select(
    primary_ip: &str,
    candidates: &[String],
    expected_server_id: Option<&str>,
    allow_unverified_server: bool,
    port: u16,
) -> Result<(String, ServerHealthResponse), ClientError> {
    let urls = dedupe_candidate_endpoints(primary_ip, port, candidates, &[], MAX_ENDPOINT_CANDIDATES);
    probe_endpoints_and_select(&urls, expected_server_id, allow_unverified_server).await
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

/// Pastikan kolom endpoint tersedia pada DB minimal (idempotent).
fn ensure_endpoint_columns(conn: &Connection) {
    crate::db::ensure_column(conn, "app_runtime_config", "active_endpoint_url", "TEXT");
    crate::db::ensure_column(conn, "app_runtime_config", "server_endpoints_json", "TEXT");
}

/// Simpan hasil pairing beserta seluruh kandidat endpoint.
///
/// Parameters:
/// - `conn`: koneksi SQLite dengan tabel `app_runtime_config`.
/// - `winner_url`: endpoint pemenang health probe (URL penuh).
/// - `endpoints`: kandidat lain; otomatis di-dedupe dengan `winner_url` di urutan pertama.
/// - `store_name` / `device_secret`: kredensial pairing dari Server.
///
/// Returns:
/// - `Ok(())` bila UPDATE berhasil.
/// - `Err(String)` bila `winner_url` tidak valid atau query gagal.
///
/// Side effects:
/// - Menulis `active_endpoint_url`, `server_endpoints_json`, `server_ip`/`server_port`
///   (extract host/port untuk UI legacy), `paired_server_name`, `device_secret`,
///   `mode = 'client_mobile'`, `updated_at`. Tidak pernah mencatat secret ke log.
pub fn save_pairing_with_endpoints(
    conn: &Connection,
    winner_url: &str,
    endpoints: &[String],
    store_name: &str,
    device_secret: &str,
) -> Result<(), String> {
    let winner = normalize_endpoint_url(winner_url, None)
        .map_err(|error| error.message)?;
    let mut all: Vec<String> = vec![winner.clone()];
    for endpoint in endpoints {
        if let Ok(url) = normalize_endpoint_url(endpoint, None) {
            if !all.contains(&url) {
                all.push(url);
            }
        }
    }
    all.truncate(MAX_ENDPOINT_CANDIDATES);
    let endpoints_json = serde_json::to_string(&all).map_err(|e| e.to_string())?;
    let (host, port) = endpoint_host_port(&winner)?;

    ensure_endpoint_columns(conn);
    crate::db::ensure_runtime_config(conn);
    conn.execute(
        "UPDATE app_runtime_config
         SET server_ip = ?1, server_port = ?2, paired_server_name = ?3, device_secret = ?4,
             mode = 'client_mobile', active_endpoint_url = ?5, server_endpoints_json = ?6,
             updated_at = datetime('now')
         WHERE id = 1",
        params![
            host,
            port,
            store_name,
            device_secret,
            winner,
            endpoints_json
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// API pairing lama (IP + port) tetap didukung; diterjemahkan ke endpoint tunggal.
pub fn save_pairing(
    conn: &Connection,
    server_ip: &str,
    server_port: i64,
    store_name: &str,
    device_secret: &str,
) -> Result<(), String> {
    let default_port = u16::try_from(server_port).ok().filter(|port| *port > 0);
    let winner = normalize_endpoint_url(server_ip, default_port)
        .map_err(|error| error.message)?;
    save_pairing_with_endpoints(conn, &winner, &[winner.clone()], store_name, device_secret)
}

/// Simpan endpoint pemenang failover tanpa mengubah kredensial pairing.
///
/// Parameters:
/// - `conn`: koneksi SQLite terbuka.
/// - `active_url`: URL endpoint baru yang sehat.
///
/// Returns:
/// - `Ok(())` bila update berhasil.
/// - `Err(String)` bila URL invalid atau query gagal.
///
/// Side effects:
/// - Menulis `active_endpoint_url`, `server_ip`, `server_port`, `updated_at`.
pub fn update_active_endpoint(conn: &Connection, active_url: &str) -> Result<(), String> {
    let winner = normalize_endpoint_url(active_url, None)
        .map_err(|error| error.message)?;
    let (host, port) = endpoint_host_port(&winner)?;
    ensure_endpoint_columns(conn);
    conn.execute(
        "UPDATE app_runtime_config
         SET active_endpoint_url = ?1, server_ip = ?2, server_port = ?3,
             updated_at = datetime('now')
         WHERE id = 1",
        params![winner, host, port],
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

/// Identitas live user dari payload `/api/catalog/sync` (field aditif `user`).
///
/// Dipakai Client PC untuk memvalidasi ulang `role`/`is_active` cache sesi
/// pada reconnect pertama yang sukses.
#[derive(Debug, Clone, Deserialize)]
pub struct ServerSessionUser {
    pub id: i64,
    /// Nama user live; dikirim Server untuk diagnostik (klien memakai id/role/is_active).
    #[allow(dead_code)]
    pub username: String,
    pub role: String,
    /// `None` untuk Server lama yang belum mengirim `is_active` (dianggap aktif).
    #[serde(default)]
    pub is_active: Option<bool>,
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

/// Keputusan validasi sesi cache Client PC terhadap identitas Server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CachedSessionVerdict {
    /// Role sama dan user masih aktif di Server.
    Valid,
    /// User atau perangkat sudah dinonaktifkan/dicabut di Server.
    Revoked,
    /// Role user berubah (demoted/promoted) di Server.
    RoleChanged,
}

impl CachedSessionVerdict {
    /// True bila sesi cache masih boleh dipakai.
    pub fn is_valid(self) -> bool {
        matches!(self, Self::Valid)
    }

    /// Kode error fail-closed yang dikirim ke frontend (`None` bila valid).
    #[allow(dead_code)] // Dipakai unit test + UI fail-closed (Slice 2).
    pub fn error_code(self) -> Option<ClientErrorCode> {
        match self {
            Self::Valid => None,
            Self::Revoked => Some(ClientErrorCode::DeviceRejected),
            Self::RoleChanged => Some(ClientErrorCode::TokenInvalid),
        }
    }
}

/// Bandingkan user cache Client PC dengan identitas terbaru dari Server.
///
/// Parameters:
/// - `cached_role` / `cached_is_active`: isi `cached_user_json`.
/// - `server_role` / `server_is_active`: identitas hasil autentikasi Server.
///
/// Returns:
/// - `Valid` bila role sama dan kedua sisi aktif.
/// - `Revoked` bila salah satu sisi nonaktif.
/// - `RoleChanged` bila role berbeda (demoted/promoted).
pub fn evaluate_cached_session(
    cached_role: &str,
    cached_is_active: bool,
    server_role: &str,
    server_is_active: bool,
) -> CachedSessionVerdict {
    if !cached_is_active || !server_is_active {
        return CachedSessionVerdict::Revoked;
    }
    if cached_role.trim() != server_role.trim() {
        return CachedSessionVerdict::RoleChanged;
    }
    CachedSessionVerdict::Valid
}

/// Terapkan keputusan validasi sesi: hapus token + cache user bila tidak valid.
///
/// Side effects:
/// - `clear_session` (NULL kolom sesi di `app_runtime_config` dan `AuthState = None`).
pub fn enforce_cached_session(
    conn: &Connection,
    auth: &AuthState,
    verdict: CachedSessionVerdict,
) -> Result<(), String> {
    if verdict.is_valid() {
        return Ok(());
    }
    clear_session(conn, auth)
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

/// Ambil daftar harga publik dari Host tanpa Bearer token (Cek Harga pra-login).
///
/// Parameters:
/// - `base_url`: origin Server LAN (tanpa trailing slash).
///
/// Returns:
/// - `Ok(Value)` payload `{synced_at, toko:{nama_toko}, produk:[...], has_more}`.
/// - `Err(ClientError)` untuk kegagalan transport atau HTTP (mis. 403/429/503).
///
/// Side effects:
/// - HTTP GET read-only; tidak menulis apa pun.
pub async fn fetch_public_catalog(base_url: &str) -> Result<Value, ClientError> {
    get_json(base_url, None, "/api/catalog/public").await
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

/// Ringkasan monitoring satu tanggal seperti Dashboard desktop.
///
/// Field lama (`total_penjualan`, `jumlah_transaksi`, `metode_bayar`,
/// `low_stock_count`, `out_of_stock_count`) dipertahankan persis untuk
/// kompatibilitas mundur. Field baru bersifat aditif dengan
/// `#[serde(default)]` sehingga respons server lama tetap ter-parse
/// (field baru menjadi 0).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitoringSummary {
    pub tanggal: String,
    pub total_penjualan: i64,
    pub jumlah_transaksi: i64,
    #[serde(default)]
    pub metode_bayar: Vec<MonitoringMetode>,
    pub low_stock_count: i64,
    pub out_of_stock_count: i64,
    /// Penjualan kotor: SUM(total) transaksi `penjualan` tanggal itu.
    #[serde(default)]
    pub penjualan_kotor: i64,
    /// Penjualan bersih: `penjualan_kotor` dikurangi `retur`.
    #[serde(default)]
    pub penjualan_bersih: i64,
    /// Laba kotor: kotor dikurangi modal (harga_beli saat ini x qty terjual).
    #[serde(default)]
    pub laba_kotor: i64,
    /// Laba bersih: `laba_kotor` dikurangi `pengeluaran` (semantik Dashboard).
    #[serde(default)]
    pub laba_bersih: i64,
    /// Total refund retur pada tanggal itu.
    #[serde(default)]
    pub retur: i64,
    /// Pengeluaran dashboard: total pembelian + kas pengeluaran tanggal itu.
    #[serde(default)]
    pub pengeluaran: i64,
    /// Rata-rata transaksi ala Dashboard: `penjualan_bersih / jumlah_transaksi` (0 bila kosong).
    #[serde(default)]
    pub rata_rata_transaksi: i64,
    /// Margin persen ala Dashboard: `laba_kotor / penjualan_bersih * 100`, 1 desimal (0.0 bila bersih 0).
    #[serde(default)]
    pub margin_persen: f64,
}

/// Satu produk terlaris untuk tab Ringkasan monitoring.
///
/// Returns dari endpoint `GET /api/monitoring/top-products` (cermin
/// `get_produk_terlaris` desktop): `qty` dan `total` adalah agregat
/// transaksi penjualan pada tanggal yang diminta.
///
/// Side effects:
/// - Tipe data polos; tidak menyentuh jaringan atau DB.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitoringTopProduct {
    /// Id produk di database server.
    pub produk_id: i64,
    /// Nama produk.
    pub nama: String,
    /// Total qty terjual pada tanggal itu.
    pub qty: i64,
    /// Total revenue (SUM subtotal) pada tanggal itu.
    pub total: i64,
}

/// Pembungkus respons `{"items": [...]}` dari endpoint top-products.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct MonitoringTopProductsPage {
    /// Daftar produk terlaris, terurut qty tertinggi lebih dulu.
    #[serde(default)]
    items: Vec<MonitoringTopProduct>,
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

/// Ambil produk terlaris dari endpoint monitoring server.
///
/// Parameters:
/// - `base_url`: alamat dasar server LAN.
/// - `token`: bearer token sesi (role admin/supervisor di server).
/// - `tanggal`: tanggal `YYYY-MM-DD`; `None`/kosong berarti hari ini di server.
/// - `limit`: jumlah item maksimum; `None` berarti default server (5).
///
/// Returns:
/// - `Ok(Vec<MonitoringTopProduct>)` terurut qty DESC.
/// - `Err(ClientError)` bila jaringan/HTTP/respons tidak valid.
///
/// Side effects:
/// - Satu request GET; tidak mengubah state lokal mana pun.
pub async fn fetch_top_products(
    base_url: &str,
    token: &str,
    tanggal: Option<&str>,
    limit: Option<u32>,
) -> Result<Vec<MonitoringTopProduct>, ClientError> {
    let mut query = Vec::new();
    if let Some(tanggal) = tanggal.map(str::trim).filter(|value| !value.is_empty()) {
        query.push(format!("tanggal={tanggal}"));
    }
    if let Some(limit) = limit {
        query.push(format!("limit={limit}"));
    }
    let path = if query.is_empty() {
        "/api/monitoring/top-products".to_string()
    } else {
        format!("/api/monitoring/top-products?{}", query.join("&"))
    };
    let value = get_json(base_url, Some(token), &path).await?;
    let page: MonitoringTopProductsPage = serde_json::from_value(value)
        .map_err(|e| ClientError::network(format!("Respons produk terlaris tidak valid: {e}")))?;
    Ok(page.items)
}

/// Ambil detail transaksi Host untuk Client PC.
///
/// Parameters:
/// - `base_url`/`token`: origin Host dan bearer sesi LAN.
/// - `transaksi_id`: id transaksi Host.
///
/// Returns: `Ok(Value)` `{header, items}`.
/// Side effects: satu request GET read-only ke Host.
pub async fn fetch_sales_transaction_detail(
    base_url: &str,
    token: &str,
    transaksi_id: i64,
) -> Result<Value, ClientError> {
    get_json(
        base_url,
        Some(token),
        &format!("/api/sales/transactions/{transaksi_id}"),
    )
    .await
}

/// Ambil daftar transaksi Host untuk Client PC.
///
/// Parameters:
/// - `base_url`/`token`: origin Host dan bearer sesi LAN.
/// - `tipe`: filter `penjualan`/`pembelian` (opsional).
/// - `dari`/`sampai`: rentang tanggal `YYYY-MM-DD` (opsional).
/// - `limit`/`offset`: pagination (opsional).
///
/// Returns:
/// - `Ok(Value)` array JSON berbentuk sama dengan `list_transaksi` lokal.
/// - `Err(ClientError)` untuk kegagalan jaringan/HTTP/respons.
///
/// Side effects: satu request GET read-only ke Host.
pub async fn fetch_sales_transactions(
    base_url: &str,
    token: &str,
    tipe: Option<&str>,
    dari: Option<&str>,
    sampai: Option<&str>,
    limit: Option<i64>,
    offset: Option<i64>,
) -> Result<Value, ClientError> {
    let mut query = Vec::new();
    if let Some(tipe) = tipe.map(str::trim).filter(|value| !value.is_empty()) {
        query.push(format!("tipe={tipe}"));
    }
    if let Some(dari) = dari.map(str::trim).filter(|value| !value.is_empty()) {
        query.push(format!("dari={dari}"));
    }
    if let Some(sampai) = sampai.map(str::trim).filter(|value| !value.is_empty()) {
        query.push(format!("sampai={sampai}"));
    }
    if let Some(limit) = limit {
        query.push(format!("limit={limit}"));
    }
    if let Some(offset) = offset {
        query.push(format!("offset={offset}"));
    }
    let path = if query.is_empty() {
        "/api/sales/transactions".to_string()
    } else {
        format!("/api/sales/transactions?{}", query.join("&"))
    };
    get_json(base_url, Some(token), &path).await
}

/// Ambil agregat dashboard Host untuk rentang tanggal (Client PC).
///
/// Returns: `Ok(Value)` `{ringkasan,harian,terlaris,transaksi_count,keuntungan,retur,recent}`.
/// Side effects: satu request GET read-only ke Host.
pub async fn fetch_sales_dashboard(
    base_url: &str,
    token: &str,
    dari: &str,
    sampai: &str,
    limit: Option<i64>,
) -> Result<Value, ClientError> {
    let mut query = vec![format!("dari={dari}"), format!("sampai={sampai}")];
    if let Some(limit) = limit {
        query.push(format!("limit={limit}"));
    }
    get_json(
        base_url,
        Some(token),
        &format!("/api/sales/dashboard?{}", query.join("&")),
    )
    .await
}

/// Ambil daftar penjualan + statistik periode dari Host (Client PC).
///
/// Returns: `Ok(Value)` `{items:[...], stats:{jumlah,total_omzet}}`.
/// Side effects: satu request GET read-only ke Host.
pub async fn fetch_sales_riwayat(
    base_url: &str,
    token: &str,
    dari: &str,
    sampai: &str,
    limit: Option<i64>,
) -> Result<Value, ClientError> {
    let mut query = vec![format!("dari={dari}"), format!("sampai={sampai}")];
    if let Some(limit) = limit {
        query.push(format!("limit={limit}"));
    }
    get_json(
        base_url,
        Some(token),
        &format!("/api/sales/riwayat?{}", query.join("&")),
    )
    .await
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
