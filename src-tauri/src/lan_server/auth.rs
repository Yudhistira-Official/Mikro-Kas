//! Helper autentikasi LAN: hashing, token acak, rate limit, pairing, dan login.

use super::ApiError;
use chrono::Utc;
use rand::RngCore;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const PAIRING_TTL_SECONDS: i64 = 300;
pub const SESSION_TTL_HOURS: i64 = 24;
pub const METODE_BAYAR_VALID: [&str; 4] = ["tunai", "qris", "transfer", "lainnya"];

/// Normalisasi metode bayar REST/WS ke huruf kecil sesuai CHECK constraint SQLite.
pub fn normalize_metode_bayar(value: &str) -> Result<String, ApiError> {
    let normalized = value.trim().to_ascii_lowercase();
    if METODE_BAYAR_VALID.contains(&normalized.as_str()) {
        Ok(normalized)
    } else {
        Err(ApiError::bad_request(format!(
            "metode_bayar tidak dikenal: {value}"
        )))
    }
}

pub fn sha256_hex(value: &str) -> String {
    let digest = Sha256::digest(value.trim().as_bytes());
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Token acak hex dengan prefix (`pr_` pairing, `ds_` device secret, `mk_` sesi).
pub fn random_token(prefix: &str, bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::rngs::OsRng.fill_bytes(&mut buf);
    let mut out = String::with_capacity(prefix.len() + bytes * 2);
    out.push_str(prefix);
    for byte in buf {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Cek kedaluwarsa untuk timestamp SQLite (`YYYY-MM-DD HH:MM:SS`) atau RFC3339.
pub fn is_expired(expires_at: &str) -> bool {
    let value = expires_at.trim();
    if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S") {
        return dt <= Utc::now().naive_utc();
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(value) {
        return dt.with_timezone(&Utc) <= Utc::now();
    }
    // Format tak dikenal: anggap kedaluwarsa agar aman.
    true
}

/// Jendela geser rate limit (5 menit) dan batas kegagalan per IP.
const RATE_WINDOW: Duration = Duration::from_secs(300);
const RATE_MAX_FAILURES: usize = 10;

/// Rate limiter in-memory: maksimal 10 percobaan gagal per IP per 5 menit.
pub struct RateLimiter {
    attempts: Mutex<HashMap<String, Vec<Instant>>>,
}

impl RateLimiter {
    pub fn new() -> Self {
        Self {
            attempts: Mutex::new(HashMap::new()),
        }
    }

    fn prune_at(entries: &mut Vec<Instant>, now: Instant) {
        entries.retain(|instant| now.saturating_duration_since(*instant) < RATE_WINDOW);
    }

    /// Cek izin pada waktu sekarang; `Err(detik)` = berapa lama klien harus menunggu.
    pub fn allow(&self, ip: &str) -> Result<(), u64> {
        self.allow_at(ip, Instant::now())
    }

    /// Varian deterministik untuk unit test (waktu acuan dapat dikendalikan).
    pub(crate) fn allow_at(&self, ip: &str, now: Instant) -> Result<(), u64> {
        let mut map = match self.attempts.lock() {
            Ok(map) => map,
            Err(_) => return Err(1),
        };
        let entries = map.entry(ip.to_string()).or_default();
        Self::prune_at(entries, now);
        if entries.len() < RATE_MAX_FAILURES {
            return Ok(());
        }
        // Kegagalan tertua menentukan kapan slot pertama kembali bebas.
        let oldest = match entries.first() {
            Some(instant) => *instant,
            None => return Ok(()),
        };
        let elapsed = now.saturating_duration_since(oldest).as_secs();
        Err(RATE_WINDOW.as_secs().saturating_sub(elapsed).max(1))
    }

    pub fn record_failure(&self, ip: &str) {
        self.record_failure_at(ip, Instant::now());
    }

    /// Catat kegagalan pada waktu tertentu (dipakai unit test sliding window).
    pub(crate) fn record_failure_at(&self, ip: &str, now: Instant) {
        if let Ok(mut map) = self.attempts.lock() {
            let entries = map.entry(ip.to_string()).or_default();
            Self::prune_at(entries, now);
            entries.push(now);
        }
    }
}

impl Default for RateLimiter {
    fn default() -> Self {
        Self::new()
    }
}

/// Jendela throttle endpoint publik (60 detik) dan batas request per IP.
const THROTTLE_WINDOW: Duration = Duration::from_secs(60);
const THROTTLE_MAX_REQUESTS: usize = 120;

/// Throttle request in-memory untuk endpoint publik (semua request dihitung).
///
/// Berbeda dari `RateLimiter` yang hanya menghitung kegagalan autentikasi,
/// throttle ini membatasi laju request sukses agar satu peer LAN tidak bisa
/// membanjiri endpoint publik dan menahan mutex DB.
pub struct RequestThrottle {
    hits: Mutex<HashMap<String, Vec<Instant>>>,
}

impl RequestThrottle {
    pub fn new() -> Self {
        Self {
            hits: Mutex::new(HashMap::new()),
        }
    }

    fn prune_at(entries: &mut Vec<Instant>, now: Instant) {
        entries.retain(|instant| now.saturating_duration_since(*instant) < THROTTLE_WINDOW);
    }

    /// Catat satu request dan tolak bila melewati batas jendela.
    ///
    /// Returns:
    /// - `Ok(())` bila request masih di bawah batas (request sudah dicatat).
    /// - `Err(detik)` bila batas terlampaui; request yang ditolak tidak dicatat.
    pub fn check_and_record(&self, ip: &str) -> Result<(), u64> {
        self.check_and_record_at(ip, Instant::now())
    }

    /// Varian deterministik untuk unit test (waktu acuan dapat dikendalikan).
    pub(crate) fn check_and_record_at(&self, ip: &str, now: Instant) -> Result<(), u64> {
        let mut map = match self.hits.lock() {
            Ok(map) => map,
            Err(_) => return Err(1),
        };
        let entries = map.entry(ip.to_string()).or_default();
        Self::prune_at(entries, now);
        if entries.len() >= THROTTLE_MAX_REQUESTS {
            // Request tertua menentukan kapan slot pertama kembali bebas.
            let oldest = match entries.first() {
                Some(instant) => *instant,
                None => return Err(1),
            };
            let elapsed = now.saturating_duration_since(oldest).as_secs();
            return Err(THROTTLE_WINDOW.as_secs().saturating_sub(elapsed).max(1));
        }
        entries.push(now);
        Ok(())
    }
}

impl Default for RequestThrottle {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone)]
pub struct SessionAuth {
    pub user_id: i64,
    pub device_id: String,
    #[allow(dead_code)]
    pub device_type: String,
    pub role: String,
}

/// Verifikasi Bearer token terhadap `lan_sessions` + status perangkat.
pub fn authenticate(conn: &Connection, token: &str) -> Result<SessionAuth, ApiError> {
    let token = token.trim();
    if token.is_empty() {
        return Err(ApiError::unauthorized("Token tidak ada"));
    }
    let token_hash = sha256_hex(token);
    let row: Option<(i64, String, String, String)> = conn
        .query_row(
            "SELECT s.user_id, s.device_id, s.device_type, s.role
             FROM lan_sessions s
             JOIN users u ON u.id = s.user_id
             WHERE s.token_hash = ?1
               AND s.revoked_at IS NULL
               AND s.expires_at > datetime('now')
               AND u.is_active = 1",
            params![token_hash],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()
        .map_err(|e| ApiError::internal(e.to_string()))?;

    let (user_id, device_id, device_type, role) =
        row.ok_or_else(|| ApiError::unauthorized("Sesi tidak valid atau sudah berakhir"))?;

    let device: Option<Option<String>> = conn
        .query_row(
            "SELECT revoked_at FROM lan_paired_devices WHERE device_id = ?1",
            params![device_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| ApiError::internal(e.to_string()))?;

    match device {
        Some(Some(_)) => return Err(ApiError::unauthorized("Perangkat sudah dicabut")),
        None if device_type == "client_mobile" => {
            return Err(ApiError::unauthorized("Perangkat belum dipasangkan"));
        }
        _ => {}
    }

    Ok(SessionAuth {
        user_id,
        device_id,
        device_type,
        role,
    })
}

/// Cabut perangkat + semua sesi aktifnya dalam satu transaksi DB.
pub fn revoke_device_records(conn: &mut Connection, device_id: &str) -> Result<usize, ApiError> {
    let tx = conn
        .transaction()
        .map_err(|e| ApiError::internal(e.to_string()))?;
    tx.execute(
        "UPDATE lan_paired_devices SET revoked_at = datetime('now')
         WHERE device_id = ?1 AND revoked_at IS NULL",
        params![device_id],
    )
    .map_err(|e| ApiError::internal(e.to_string()))?;
    let revoked = tx
        .execute(
            "UPDATE lan_sessions SET revoked_at = datetime('now')
             WHERE device_id = ?1 AND revoked_at IS NULL",
            params![device_id],
        )
        .map_err(|e| ApiError::internal(e.to_string()))?;
    tx.commit().map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(revoked)
}

pub fn store_name(conn: &Connection) -> String {
    conn.query_row("SELECT nama_toko FROM toko WHERE id = 1", [], |row| {
        row.get::<_, String>(0)
    })
    .unwrap_or_else(|_| "MikroKas".to_string())
}

#[derive(Debug, Deserialize)]
pub struct PairingVerifyRequest {
    pub pairing_token: String,
    pub device_id: String,
    pub device_name: String,
}

#[derive(Debug, Serialize)]
pub struct PairingVerifyResponse {
    pub paired: bool,
    pub device_secret: String,
    pub store_name: String,
    pub server_version: String,
}

fn clean_ip(client_ip: Option<&str>) -> Option<&str> {
    client_ip.map(str::trim).filter(|ip| !ip.is_empty())
}

/// Validasi token pairing (single-use, TTL 5 menit) dan terbitkan device_secret.
pub fn verify_pairing(
    conn: &Connection,
    req: &PairingVerifyRequest,
    client_ip: Option<&str>,
) -> Result<PairingVerifyResponse, ApiError> {
    let device_id = req.device_id.trim();
    let device_name = req.device_name.trim();
    if device_id.is_empty() || device_name.is_empty() {
        return Err(ApiError::bad_request("device_id dan device_name wajib diisi"));
    }
    let token_hash = sha256_hex(&req.pairing_token);

    let row: Option<(String, Option<String>)> = conn
        .query_row(
            "SELECT expires_at, used_at FROM lan_pairing_tokens WHERE token_hash = ?1",
            params![token_hash],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|e| ApiError::internal(e.to_string()))?;

    let (expires_at, used_at) =
        row.ok_or_else(|| ApiError::bad_request("Token pairing tidak valid"))?;
    if used_at.is_some() {
        return Err(ApiError::bad_request("Token pairing sudah dipakai"));
    }
    if is_expired(&expires_at) {
        return Err(ApiError::bad_request("Token pairing sudah kedaluwarsa"));
    }

    let device_secret = random_token("ds_", 32);
    let device_secret_hash = sha256_hex(&device_secret);

    conn.execute(
        "INSERT INTO lan_paired_devices
             (device_id, device_name, device_type, device_secret_hash, last_ip, last_seen_at, revoked_at)
         VALUES (?1, ?2, 'client_mobile', ?3, ?4, datetime('now'), NULL)
         ON CONFLICT(device_id) DO UPDATE SET
             device_name = excluded.device_name,
             device_type = 'client_mobile',
             device_secret_hash = excluded.device_secret_hash,
             last_ip = excluded.last_ip,
             last_seen_at = datetime('now'),
             revoked_at = NULL",
        params![device_id, device_name, device_secret_hash, clean_ip(client_ip)],
    )
    .map_err(|e| ApiError::internal(e.to_string()))?;

    conn.execute(
        "UPDATE lan_pairing_tokens
         SET used_at = datetime('now'), used_by_device_id = ?2
         WHERE token_hash = ?1 AND used_at IS NULL",
        params![token_hash, device_id],
    )
    .map_err(|e| ApiError::internal(e.to_string()))?;

    Ok(PairingVerifyResponse {
        paired: true,
        device_secret,
        store_name: store_name(conn),
        server_version: SERVER_VERSION.to_string(),
    })
}

/// Invalidasi semua token pairing yang masih aktif (dipanggil sebelum QR baru dibuat).
pub fn invalidate_active_pairing_tokens(conn: &Connection) -> Result<usize, ApiError> {
    conn.execute(
        "UPDATE lan_pairing_tokens SET used_at = datetime('now') WHERE used_at IS NULL",
        [],
    )
    .map_err(|e| ApiError::internal(e.to_string()))
}

/// Buat token pairing baru (128-bit) dengan TTL 5 menit.
pub fn create_pairing_token(
    conn: &Connection,
    created_by_user_id: Option<i64>,
    ttl_seconds: i64,
) -> Result<(String, String), ApiError> {
    invalidate_active_pairing_tokens(conn)?;
    let token = random_token("pr_", 16);
    let token_hash = sha256_hex(&token);
    let expires = Utc::now() + chrono::Duration::seconds(ttl_seconds.max(1));
    let expires_sql = expires.format("%Y-%m-%d %H:%M:%S").to_string();
    conn.execute(
        "INSERT INTO lan_pairing_tokens (token_hash, created_by_user_id, expires_at)
         VALUES (?1, ?2, ?3)",
        params![token_hash, created_by_user_id, expires_sql],
    )
    .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok((token, expires.to_rfc3339()))
}

#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
    pub device_id: String,
    pub device_name: String,
    pub device_type: String,
    #[serde(default)]
    pub device_secret: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct LoginUser {
    pub id: i64,
    pub username: String,
    pub nama_lengkap: Option<String>,
    pub role: String,
}

#[derive(Debug, Serialize)]
pub struct LoginResponse {
    pub token: String,
    pub expires_at: String,
    pub user: LoginUser,
}

/// Login LAN: username + password (bcrypt), tanpa PIN.
pub fn login_lan(
    conn: &Connection,
    req: &LoginRequest,
    client_ip: Option<&str>,
) -> Result<LoginResponse, ApiError> {
    let device_id = req.device_id.trim();
    let device_name = req.device_name.trim();
    if device_id.is_empty() || device_name.is_empty() {
        return Err(ApiError::bad_request("device_id dan device_name wajib diisi"));
    }
    if !matches!(req.device_type.as_str(), "client_pc" | "client_mobile") {
        return Err(ApiError::bad_request("device_type tidak valid"));
    }

    // Gerbang keamanan LAN: wizard wajib selesai dan password default pabrik tidak boleh
    // dipakai. Alasan spesifik hanya dicatat server-side; klien selalu mendapat 401 generik.
    let setup_completed: i64 = conn
        .query_row(
            "SELECT setup_completed FROM app_runtime_config WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap_or(0);
    if setup_completed == 0 {
        eprintln!(
            "LAN_AUTH: login ditolak, setup_completed = 0 (user '{}')",
            req.username.trim()
        );
        return Err(ApiError::unauthorized("Username atau password salah"));
    }
    if crate::commands::user_cmd::bootstrap_password_requires_change(
        req.username.trim(),
        &req.password,
    ) {
        eprintln!("LAN_AUTH: login ditolak, password admin masih default ('admin')");
        return Err(ApiError::unauthorized("Username atau password salah"));
    }

    let row: Option<(i64, String, String, Option<String>, String, i64)> = conn
        .query_row(
            "SELECT id, username, password_hash, nama_lengkap, role, is_active
             FROM users WHERE username = ?1",
            params![req.username.trim()],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )
        .optional()
        .map_err(|e| ApiError::internal(e.to_string()))?;

    let (user_id, username, password_hash, nama_lengkap, role, is_active) =
        row.ok_or_else(|| ApiError::unauthorized("Username atau password salah"))?;
    if is_active == 0 {
        return Err(ApiError::unauthorized("User tidak aktif"));
    }
    if !bcrypt::verify(&req.password, &password_hash)
        .map_err(|e| ApiError::internal(e.to_string()))?
    {
        return Err(ApiError::unauthorized("Username atau password salah"));
    }

    if req.device_type == "client_mobile" {
        if !matches!(role.as_str(), "admin" | "supervisor") {
            return Err(ApiError::forbidden(
                "Hanya akun admin/supervisor yang boleh login dari HP",
            ));
        }
        let paired: Option<(Option<String>, Option<String>)> = conn
            .query_row(
                "SELECT device_secret_hash, revoked_at FROM lan_paired_devices
                 WHERE device_id = ?1",
                params![device_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|e| ApiError::internal(e.to_string()))?;
        match paired {
            None => return Err(ApiError::forbidden("Perangkat belum dipasangkan (pairing)")),
            Some((_, Some(_))) => return Err(ApiError::forbidden("Akses perangkat sudah dicabut")),
            Some((None, None)) => {
                return Err(ApiError::forbidden("Perangkat belum memiliki device_secret"))
            }
            Some((Some(hash), None)) => {
                let secret = req
                    .device_secret
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| ApiError::forbidden("device_secret wajib dikirim"))?;
                if sha256_hex(secret) != hash {
                    return Err(ApiError::forbidden("device_secret tidak cocok"));
                }
            }
        }
    } else {
        if !matches!(role.as_str(), "kasir" | "admin" | "supervisor") {
            return Err(ApiError::forbidden("Role tidak diizinkan login dari Client PC"));
        }
        // Client PC mendapat akses lewat kredensial; pendaftaran perangkat di-upsert.
        conn.execute(
            "INSERT INTO lan_paired_devices
                 (device_id, device_name, device_type, last_ip, last_seen_at, revoked_at)
             VALUES (?1, ?2, 'client_pc', ?3, datetime('now'), NULL)
             ON CONFLICT(device_id) DO UPDATE SET
                 device_name = excluded.device_name,
                 device_type = 'client_pc',
                 last_ip = excluded.last_ip,
                 last_seen_at = datetime('now'),
                 revoked_at = NULL",
            params![device_id, device_name, clean_ip(client_ip)],
        )
        .map_err(|e| ApiError::internal(e.to_string()))?;
    }

    let token = random_token("mk_", 32);
    let token_hash = sha256_hex(&token);
    let expires = Utc::now() + chrono::Duration::hours(SESSION_TTL_HOURS);
    let expires_sql = expires.format("%Y-%m-%d %H:%M:%S").to_string();

    conn.execute(
        "INSERT INTO lan_sessions
             (token_hash, user_id, device_id, device_type, role, expires_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            token_hash,
            user_id,
            device_id,
            req.device_type,
            role,
            expires_sql
        ],
    )
    .map_err(|e| ApiError::internal(e.to_string()))?;

    conn.execute(
        "UPDATE lan_paired_devices
         SET last_seen_at = datetime('now'), last_ip = COALESCE(?2, last_ip)
         WHERE device_id = ?1",
        params![device_id, clean_ip(client_ip)],
    )
    .map_err(|e| ApiError::internal(e.to_string()))?;

    Ok(LoginResponse {
        token,
        expires_at: expires.to_rfc3339(),
        user: LoginUser {
            id: user_id,
            username,
            nama_lengkap,
            role,
        },
    })
}
