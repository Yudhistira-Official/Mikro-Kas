//! REST API MikroKas Server (Axum).

use super::auth::{self, LoginRequest, PairingVerifyRequest, SessionAuth};
use super::events::LanEvent;
use super::{with_db, ApiError, LanServerState};
use axum::http::HeaderMap;
use axum::{
    extract::{ConnectInfo, Path, Query, State},
    routing::{get, post},
    Json, Router,
};
use base64::Engine;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};

/// Payload `/api/health` (tanpa daftar antarmuka/log inbound agar tidak bocor ke LAN).
///
/// Parameters:
/// - `conn`: koneksi SQLite untuk membaca nama toko dan `server_instance_id`.
///
/// Returns:
/// - JSON `{status, app, version, store_name, server_id, server_time}`.
pub(crate) fn health_payload(conn: &Connection) -> Result<Value, ApiError> {
    let store_name = auth::store_name(conn);
    // Kolom bisa belum ada pada DB sangat lama; health tetap harus menjawab.
    let server_id: Option<String> = conn
        .query_row(
            "SELECT server_instance_id FROM app_runtime_config WHERE id = 1",
            [],
            |row| row.get::<_, Option<String>>(0),
        )
        .ok()
        .flatten();
    Ok(json!({
        "status": "ok",
        "app": "mikrokas",
        "version": auth::SERVER_VERSION,
        "store_name": store_name,
        "server_id": server_id,
        "server_time": chrono::Utc::now().to_rfc3339(),
    }))
}

/// Pastikan wizard setup selesai sebelum pairing diterima (HTTP 503 bila belum).
pub(crate) fn ensure_setup_completed(conn: &Connection) -> Result<(), ApiError> {
    let setup_completed: i64 = conn
        .query_row(
            "SELECT setup_completed FROM app_runtime_config WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap_or(0);
    if setup_completed == 0 {
        return Err(ApiError::service_unavailable(
            "Server belum menyelesaikan pengaturan awal",
        ));
    }
    Ok(())
}

/// Verifikasi pairing setelah gerbang setup awal (dipisah agar bisa diuji tanpa Axum).
pub(crate) fn verify_pairing_gated(
    conn: &Connection,
    req: &PairingVerifyRequest,
    client_ip: Option<&str>,
) -> Result<auth::PairingVerifyResponse, ApiError> {
    ensure_setup_completed(conn)?;
    auth::verify_pairing(conn, req, client_ip)
}

pub fn build_router(state: LanServerState) -> Router {
    let cors = tower_http::cors::CorsLayer::permissive();
    Router::new()
        .route("/api/health", get(health))
        .route("/api/pairing/verify", post(pairing_verify))
        .route("/api/auth/login", post(login))
        .route("/api/auth/logout", post(logout))
        .route("/api/catalog/sync", get(catalog_sync))
        .route("/api/catalog/public", get(catalog_public))
        .route("/api/transactions", post(create_transaction))
        .route("/api/monitoring/summary", get(monitoring_summary))
        .route("/api/monitoring/top-products", get(monitoring_top_products))
        .route("/api/monitoring/transactions", get(monitoring_transactions))
        .route(
            "/api/monitoring/transactions/:id",
            get(monitoring_transaction_detail),
        )
        .route("/api/monitoring/low-stock", get(monitoring_low_stock))
        .route("/api/sales/transactions", get(sales_transactions))
        .route("/api/sales/transactions/:id", get(sales_transaction_detail))
        .route("/api/sales/riwayat", get(sales_riwayat))
        .route("/api/sales/dashboard", get(sales_dashboard))
        .route("/ws/events", get(super::ws::ws_handler))
        .layer(cors)
        .with_state(state)
}

pub fn bearer_token(headers: &HeaderMap) -> Result<String, ApiError> {
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| {
            value
                .strip_prefix("Bearer ")
                .or_else(|| value.strip_prefix("bearer "))
        })
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .map(str::to_string)
        .ok_or_else(|| ApiError::unauthorized("Header Authorization: Bearer <token> wajib"))
}

pub async fn authenticate_headers(
    state: &LanServerState,
    headers: &HeaderMap,
) -> Result<SessionAuth, ApiError> {
    let token = bearer_token(headers)?;
    with_db(&state.app, move |conn| auth::authenticate(conn, &token)).await
}

fn require_role(session: &SessionAuth, allowed: &[&str]) -> Result<(), ApiError> {
    if allowed.contains(&session.role.as_str()) {
        Ok(())
    } else {
        Err(ApiError::forbidden("Role tidak diizinkan untuk endpoint ini"))
    }
}

async fn health(
    State(state): State<LanServerState>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
) -> Result<Json<Value>, ApiError> {
    // Hanya catat IP + endpoint; daftar antarmuka & log tidak pernah diekspos di sini.
    state.record_inbound_attempt(&addr.ip().to_string(), "health");
    let payload = with_db(&state.app, |conn| health_payload(conn)).await?;
    Ok(Json(payload))
}

async fn pairing_verify(
    State(state): State<LanServerState>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Json(req): Json<PairingVerifyRequest>,
) -> Result<Json<Value>, ApiError> {
    let ip = addr.ip().to_string();
    state.record_inbound_attempt(&ip, "pairing_verify");
    if let Err(retry_after) = state.rate.allow(&ip) {
        return Err(ApiError::too_many_requests_with_retry(
            "Terlalu banyak percobaan pairing. Coba lagi beberapa menit.",
            retry_after,
        ));
    }
    let ip_for_auth = ip.clone();
    let result = with_db(&state.app, move |conn| {
        verify_pairing_gated(conn, &req, Some(ip_for_auth.as_str()))
    })
    .await;
    // 503 = server belum siap, bukan percobaan brute force; jangan masuk hitungan rate limit.
    if let Err(err) = &result {
        if err.status != 503 {
            state.rate.record_failure(&ip);
        }
    }
    let paired = result?;
    Ok(Json(json!(paired)))
}

async fn login(
    State(state): State<LanServerState>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Json(req): Json<LoginRequest>,
) -> Result<Json<Value>, ApiError> {
    let ip = addr.ip().to_string();
    // Login rutin sengaja TIDAK dicatat ke InboundAttemptTracker (hanya health/pairing).
    if let Err(retry_after) = state.rate.allow(&ip) {
        return Err(ApiError::too_many_requests_with_retry(
            "Terlalu banyak percobaan login. Coba lagi beberapa menit.",
            retry_after,
        ));
    }
    let ip_for_auth = ip.clone();
    let result = with_db(&state.app, move |conn| {
        auth::login_lan(conn, &req, Some(ip_for_auth.as_str()))
    })
    .await;
    if result.is_err() {
        state.rate.record_failure(&ip);
    }
    let login = result?;
    Ok(Json(json!(login)))
}

async fn logout(
    State(state): State<LanServerState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let token = bearer_token(&headers)?;
    let token_for_auth = token.clone();
    with_db(&state.app, move |conn| {
        auth::authenticate(conn, &token_for_auth)
    })
    .await?;
    let token_hash = auth::sha256_hex(&token);
    with_db(&state.app, move |conn| {
        conn.execute(
            "UPDATE lan_sessions SET revoked_at = datetime('now')
             WHERE token_hash = ?1 AND revoked_at IS NULL",
            params![token_hash],
        )
        .map_err(|e| ApiError::internal(e.to_string()))?;
        Ok(())
    })
    .await?;
    Ok(Json(json!({ "logged_out": true })))
}

#[derive(Debug, Deserialize)]
struct CatalogSyncQuery {
    #[serde(default)]
    since: Option<String>,
}

/// Normalisasi `?since` ke UTC `%Y-%m-%d %H:%M:%S`; `None` bila kosong/`None`.
pub(crate) fn parse_since(value: Option<&str>) -> Result<Option<String>, ApiError> {
    let Some(raw) = value.map(str::trim).filter(|text| !text.is_empty()) else {
        return Ok(None);
    };
    if let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(raw) {
        return Ok(Some(
            parsed
                .with_timezone(&chrono::Utc)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string(),
        ));
    }
    if let Ok(parsed) = chrono::NaiveDateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S") {
        // Tanpa offset dianggap UTC agar selaras dengan `datetime('now')` SQLite.
        return Ok(Some(parsed.format("%Y-%m-%d %H:%M:%S").to_string()));
    }
    Err(ApiError::bad_request(format!(
        "Format since tidak valid (RFC3339 atau YYYY-MM-DD HH:MM:SS): {raw}"
    )))
}

async fn catalog_sync(
    State(state): State<LanServerState>,
    headers: HeaderMap,
    Query(query): Query<CatalogSyncQuery>,
) -> Result<Json<Value>, ApiError> {
    let session = authenticate_headers(&state, &headers).await?;
    require_role(&session, &["kasir", "admin", "supervisor"])?;
    let since = parse_since(query.since.as_deref())?;
    let user_id = session.user_id;

    let payload = with_db(&state.app, move |conn| {
        Ok(json!({
            "synced_at": chrono::Utc::now().to_rfc3339(),
            // Aditif: identitas live user agar Client PC bisa memvalidasi ulang
            // role/is_active cache sesi pada reconnect. Klien lama mengabaikannya.
            "user": catalog_user_payload(conn, user_id)?,
            "toko": toko_payload(conn)?,
            "kategori": kategori_payload(conn)?,
            "produk": produk_payload(conn, since.as_deref())?,
        }))
    })
    .await?;
    Ok(Json(payload))
}

/// Identitas live user untuk payload `/api/catalog/sync` (field aditif `user`).
///
/// Parameters:
/// - `conn`: koneksi SQLite Server.
/// - `user_id`: id user dari sesi Bearer yang sudah diautentikasi.
///
/// Returns:
/// - Objek `{id, username, role, is_active}` dengan `is_active` boolean.
/// - `null` bila baris user sudah dihapus (klien wajib fail closed).
pub(crate) fn catalog_user_payload(conn: &Connection, user_id: i64) -> Result<Value, ApiError> {
    let row: Option<(i64, String, String, i64)> = conn
        .query_row(
            "SELECT id, username, role, is_active FROM users WHERE id = ?1",
            params![user_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(match row {
        Some((id, username, role, is_active)) => json!({
            "id": id,
            "username": username,
            "role": role,
            "is_active": is_active != 0,
        }),
        None => Value::Null,
    })
}

fn toko_payload(conn: &Connection) -> Result<Value, ApiError> {
    let logo_base64: Option<String> = conn
        .query_row("SELECT logo_path FROM toko WHERE id = 1", [], |row| {
            row.get::<_, Option<String>>(0)
        })
        .optional()
        .map_err(|e| ApiError::internal(e.to_string()))?
        .flatten()
        .and_then(|path| {
            let meta = std::fs::metadata(&path).ok()?;
            if meta.len() > (crate::lan_client::LOGO_MAX_BYTES as u64) {
                return None;
            }
            let bytes = std::fs::read(&path).ok()?;
            Some(base64::engine::general_purpose::STANDARD.encode(bytes))
        });

    let toko = conn
        .query_row(
            "SELECT id, nama_toko, qris_statis, alamat, telepon, email, website, npwp, deskripsi
             FROM toko WHERE id = 1",
            [],
            |row| {
                // Path filesystem lokal Server tidak pernah diekspos ke client.
                Ok(json!({
                    "nama_toko": row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    "qris_statis": row.get::<_, Option<String>>(2)?,
                    "alamat": row.get::<_, Option<String>>(3)?,
                    "telepon": row.get::<_, Option<String>>(4)?,
                    "email": row.get::<_, Option<String>>(5)?,
                    "website": row.get::<_, Option<String>>(6)?,
                    "npwp": row.get::<_, Option<String>>(7)?,
                    "deskripsi": row.get::<_, Option<String>>(8)?,
                    "logo_base64": Value::Null,
                }))
            },
        )
        .optional()
        .map_err(|e| ApiError::internal(e.to_string()))?;

    let mut toko = toko.unwrap_or_else(|| json!({
        "nama_toko": "MikroKas",
        "qris_statis": Value::Null,
        "alamat": Value::Null,
        "telepon": Value::Null,
        "email": Value::Null,
        "website": Value::Null,
        "npwp": Value::Null,
        "deskripsi": Value::Null,
        "logo_base64": Value::Null,
    }));
    if let Some(logo) = logo_base64 {
        toko["logo_base64"] = Value::String(logo);
    }
    // logo_path & qris_foto_path TIDAK pernah diekspos ke client.
    Ok(toko)
}

fn kategori_payload(conn: &Connection) -> Result<Value, ApiError> {
    let mut stmt = conn
        .prepare("SELECT id, nama FROM kategori ORDER BY nama")
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let rows = stmt
        .query_map([], |row| {
            Ok(json!({
                "id": row.get::<_, i64>(0)?,
                "nama": row.get::<_, String>(1)?,
            }))
        })
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| ApiError::internal(e.to_string()))?);
    }
    Ok(Value::Array(out))
}

/// Proyeksi kolom produk yang boleh dikirim ke klien.
#[derive(Clone, Copy)]
pub(super) enum ProdukProjection {
    /// Payload sinkronisasi penuh (termasuk harga beli/stok) — khusus sesi Bearer.
    Full,
    /// Payload publik Cek Harga: hanya field aman.
    Public,
}

/// Petakan satu baris produk ke JSON sesuai proyeksi.
///
/// Parameters:
/// - `row`: baris hasil SELECT 17 kolom di `produk_rows`.
/// - `projection`: `Full` (sinkronisasi) atau `Public` (endpoint publik).
///
/// Returns:
/// - Objek JSON; `Public` hanya memuat `id`, `nama`, `sku`, `satuan`,
///   `harga_jual`, `harga_diskon`, `diskon_berlaku_sampai`.
fn map_produk_row(
    row: &rusqlite::Row<'_>,
    projection: ProdukProjection,
) -> rusqlite::Result<Value> {
    match projection {
        ProdukProjection::Full => Ok(json!({
                "id": row.get::<_, i64>(0)?,
                "kategori_id": row.get::<_, Option<i64>>(1)?,
                "nama": row.get::<_, String>(2)?,
                "sku": row.get::<_, Option<String>>(3)?,
                "kata_kunci": row.get::<_, Option<String>>(4)?,
                "satuan": row.get::<_, String>(5)?,
                "harga_beli": row.get::<_, i64>(6)?,
                "harga_jual": row.get::<_, i64>(7)?,
                "stok": row.get::<_, i64>(8)?,
                "stok_minimum": row.get::<_, i64>(9)?,
                "harga_diskon": row.get::<_, i64>(10)?,
                "diskon_berlaku_sampai": row.get::<_, Option<String>>(11)?,
                "satuan_multi": row.get::<_, Option<String>>(12)?,
                "merek": row.get::<_, Option<String>>(13)?,
                "tipe_item": row.get::<_, Option<String>>(14)?,
                "rak": row.get::<_, Option<String>>(15)?,
                "kode_item": row.get::<_, Option<String>>(16)?,
            })),
        ProdukProjection::Public => Ok(json!({
                "id": row.get::<_, i64>(0)?,
                "nama": row.get::<_, String>(2)?,
                "sku": row.get::<_, Option<String>>(3)?,
                "satuan": row.get::<_, String>(5)?,
                "harga_jual": row.get::<_, i64>(7)?,
                "harga_diskon": row.get::<_, i64>(10)?,
                "diskon_berlaku_sampai": row.get::<_, Option<String>>(11)?,
            })),
    }
}

/// Ambil baris produk aktif dengan proyeksi tertentu.
///
/// Parameters:
/// - `conn`: koneksi SQLite.
/// - `since`: filter `updated_at` (hanya untuk sinkronisasi penuh).
/// - `limit`: batas baris (sudah di-clamp pemanggil) atau `None` tanpa batas.
/// - `projection`: proyeksi field yang dihasilkan.
///
/// Returns:
/// - `Vec<Value>` objek produk terurut `nama`.
fn produk_rows(
    conn: &Connection,
    since: Option<&str>,
    limit: Option<i64>,
    projection: ProdukProjection,
) -> Result<Vec<Value>, ApiError> {
    let mut sql = String::from(
        "SELECT id, kategori_id, nama, sku, kata_kunci, satuan, harga_beli, harga_jual,
                stok, stok_minimum, COALESCE(harga_diskon,0), diskon_berlaku_sampai,
                satuan_multi, merek, tipe_item, rak, kode_item
         FROM produk WHERE is_active = 1",
    );
    if since.is_some() {
        sql.push_str(" AND updated_at >= ?1");
    }
    sql.push_str(" ORDER BY nama");
    if let Some(limit) = limit {
        // LIMIT diinterpolasi hanya setelah clamp numerik oleh pemanggil.
        sql.push_str(&format!(" LIMIT {limit}"));
    }
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let map_row = |row: &rusqlite::Row<'_>| map_produk_row(row, projection);
    let rows = match since {
        Some(since) => stmt.query_map(params![since], map_row),
        None => stmt.query_map([], map_row),
    }
    .map_err(|e| ApiError::internal(e.to_string()))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| ApiError::internal(e.to_string()))?);
    }
    Ok(out)
}

pub(super) fn produk_payload(conn: &Connection, since: Option<&str>) -> Result<Value, ApiError> {
    Ok(Value::Array(produk_rows(
        conn,
        since,
        None,
        ProdukProjection::Full,
    )?))
}

/// Batas maksimum produk pada endpoint publik Cek Harga.
pub(crate) const PUBLIC_CATALOG_MAX_LIMIT: i64 = 2000;

/// Daftar SKU/barcode satu produk (fallback ke SKU utama bila tabel belum ada).
///
/// Parameters:
/// - `conn`: koneksi SQLite.
/// - `produk_id`: id produk.
/// - `primary`: SKU utama dari kolom `produk.sku`.
///
/// Returns:
/// - `Vec<String>` unik; selalu array (kosong bila produk tanpa SKU).
/// Ambil semua SKU/barcode untuk sekumpulan produk dalam SATU query.
///
/// Parameters:
/// - `conn`: koneksi SQLite.
/// - `produk_ids`: id produk pada halaman ini.
///
/// Returns:
/// - `HashMap<produk_id, Vec<sku>>` terurut `is_primary DESC, id ASC`; id tanpa
///   baris tidak muncul (pemanggil memakai fallback SKU utama).
fn load_skus_for_products(conn: &Connection, produk_ids: &[i64]) -> HashMap<i64, Vec<String>> {
    let mut map: HashMap<i64, Vec<String>> = HashMap::new();
    if produk_ids.is_empty() {
        return map;
    }
    let placeholders = (1..=produk_ids.len())
        .map(|index| format!("?{index}"))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "SELECT produk_id, sku FROM produk_sku WHERE produk_id IN ({placeholders})
         ORDER BY produk_id, is_primary DESC, id ASC"
    );
    let Ok(mut stmt) = conn.prepare(&sql) else {
        return map;
    };
    let Ok(rows) =
        stmt.query_map(rusqlite::params_from_iter(produk_ids.iter()), |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })
    else {
        return map;
    };
    for (produk_id, sku) in rows.flatten() {
        let list = map.entry(produk_id).or_default();
        if !list.iter().any(|existing| existing == &sku) {
            list.push(sku);
        }
    }
    map
}

/// Payload `GET /api/catalog/public` dengan batas default.
///
/// Parameters:
/// - `conn`: koneksi SQLite Server.
///
/// Returns:
/// - JSON `{synced_at, toko:{nama_toko}, produk:[...], has_more}`.
/// - `Err(503)` bila wizard setup awal belum selesai.
///
/// Side effects:
/// - Hanya SELECT; tidak mengubah DB.
pub(crate) fn public_price_list_payload(conn: &Connection) -> Result<Value, ApiError> {
    public_price_list_payload_with_limit(conn, PUBLIC_CATALOG_MAX_LIMIT)
}

/// Bangun payload harga publik (tanpa token) dengan batas eksplisit.
///
/// Parameters:
/// - `conn`: koneksi SQLite Server.
/// - `limit`: jumlah maksimum produk; di-clamp ke `1..=2000`.
///
/// Returns:
/// - JSON `{synced_at, toko:{nama_toko}, produk:[...], has_more}`.
///
/// Side effects:
/// - Hanya SELECT; tidak mengubah DB.
pub(crate) fn public_price_list_payload_with_limit(
    conn: &Connection,
    limit: i64,
) -> Result<Value, ApiError> {
    ensure_setup_completed(conn)?;
    let limit = limit.clamp(1, PUBLIC_CATALOG_MAX_LIMIT);
    // Ambil limit+1 untuk menghitung `has_more` tanpa COUNT terpisah.
    let rows = produk_rows(
        conn,
        None,
        Some(limit.saturating_add(1)),
        ProdukProjection::Public,
    )?;
    let has_more = rows.len() as i64 > limit;
    let mut items: Vec<Value> = rows.into_iter().take(limit as usize).collect();
    // Cek keberadaan tabel SEKALI per payload (bukan per baris) lalu ambil semua
    // SKU dalam satu query agar tidak N+1 di dalam mutex DB.
    let sku_map = if crate::db::column_exists(conn, "produk_sku", "sku") {
        let produk_ids: Vec<i64> = items
            .iter()
            .filter_map(|item| item.get("id").and_then(Value::as_i64))
            .collect();
        load_skus_for_products(conn, &produk_ids)
    } else {
        HashMap::new()
    };
    for item in items.iter_mut() {
        let produk_id = item.get("id").and_then(Value::as_i64).unwrap_or(0);
        let primary = item.get("sku").and_then(Value::as_str).map(str::to_string);
        let mut skus = sku_map.get(&produk_id).cloned().unwrap_or_default();
        if skus.is_empty() {
            if let Some(primary) = primary
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                skus.push(primary.to_string());
            }
        }
        let harga_jual = item.get("harga_jual").and_then(Value::as_i64).unwrap_or(0);
        let harga_diskon = item.get("harga_diskon").and_then(Value::as_i64).unwrap_or(0);
        let sampai = item
            .get("diskon_berlaku_sampai")
            .and_then(Value::as_str)
            .map(str::to_string);
        let harga_efektif = crate::commands::lan_client_cmd::effective_price(
            harga_jual,
            harga_diskon,
            sampai.as_deref(),
        );
        item["skus"] = json!(skus);
        item["harga_efektif"] = json!(harga_efektif);
    }
    Ok(json!({
        "synced_at": chrono::Utc::now().to_rfc3339(),
        "toko": { "nama_toko": auth::store_name(conn) },
        "produk": items,
        "has_more": has_more,
    }))
}

/// True bila peer berada di loopback atau rentang privat LAN (RFC1918/CGNAT/ULA).
fn is_private_peer(peer: IpAddr) -> bool {
    match peer {
        IpAddr::V4(addr) => {
            if addr.is_loopback() {
                return true;
            }
            let octets = addr.octets();
            octets[0] == 10
                || (octets[0] == 172 && (16..=31).contains(&octets[1]))
                || (octets[0] == 192 && octets[1] == 168)
                || (octets[0] == 100 && (64..=127).contains(&octets[1]))
        }
        IpAddr::V6(addr) => {
            // Listener dual-stack bisa memberi peer IPv4-mapped (`::ffff:a.b.c.d`).
            if let Some(mapped) = addr.to_ipv4_mapped() {
                return is_private_peer(IpAddr::V4(mapped));
            }
            let segments = addr.segments();
            addr.is_loopback()
                || (segments[0] & 0xfe00) == 0xfc00 // fc00::/7 unique local
                || (segments[0] & 0xffc0) == 0xfe80 // fe80::/10 link local
        }
    }
}

/// Gerbang endpoint publik: tolak peer non-LAN dan tunnel aktif (403).
///
/// Parameters:
/// - `conn`: koneksi SQLite (membaca `tunnel_mode`).
/// - `peer`: alamat IP pengirim request.
///
/// Returns:
/// - `Ok(())` bila peer privat/loopback dan tunnel `off`.
/// - `Err(403)` bila peer publik atau tunnel aktif.
///
/// Side effects:
/// - Hanya SELECT; tidak mengubah DB.
pub(crate) fn public_catalog_gate(conn: &Connection, peer: IpAddr) -> Result<(), ApiError> {
    if !is_private_peer(peer) {
        return Err(ApiError::forbidden(
            "Daftar harga publik hanya tersedia di jaringan lokal",
        ));
    }
    let tunnel_mode: String = if crate::db::column_exists(conn, "app_runtime_config", "tunnel_mode")
    {
        conn.query_row(
            "SELECT COALESCE(NULLIF(TRIM(tunnel_mode), ''), 'off')
             FROM app_runtime_config WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap_or_else(|_| "off".to_string())
    } else {
        "off".to_string()
    };
    if !tunnel_mode.eq_ignore_ascii_case("off") {
        return Err(ApiError::forbidden(
            "Daftar harga publik ditutup saat tunnel aktif",
        ));
    }
    Ok(())
}

/// Throttle endpoint publik: hitung request dan petakan batas ke 429 + Retry-After.
///
/// Parameters:
/// - `throttle`: throttle request khusus endpoint publik.
/// - `ip`: alamat peer.
///
/// Returns:
/// - `Ok(())` bila request masih di bawah batas (sudah dicatat).
/// - `Err(429)` dengan `retry_after_seconds` bila batas terlampaui.
pub(crate) fn public_catalog_throttle(
    throttle: &auth::RequestThrottle,
    ip: &str,
) -> Result<(), ApiError> {
    throttle.check_and_record(ip).map_err(|retry_after| {
        ApiError::too_many_requests_with_retry(
            "Terlalu banyak permintaan daftar harga. Coba lagi beberapa menit.",
            retry_after,
        )
    })
}

#[derive(Debug, Deserialize)]
struct PublicCatalogQuery {
    #[serde(default)]
    limit: Option<i64>,
}

/// Handler `GET /api/catalog/public` — read-only, tanpa Bearer token.
///
/// Parameters:
/// - `State`: state LAN server (DB + throttle request publik).
/// - `ConnectInfo`: alamat peer; non-LAN ditolak 403.
/// - `Query`: `limit` opsional (default & maks 2000).
///
/// Returns:
/// - JSON `{synced_at, toko:{nama_toko}, produk:[...], has_more}`.
///
/// Side effects:
/// - Hanya SELECT + throttle request in-memory; tidak mengubah DB.
async fn catalog_public(
    State(state): State<LanServerState>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Query(query): Query<PublicCatalogQuery>,
) -> Result<Json<Value>, ApiError> {
    let peer = addr.ip();
    let ip = peer.to_string();
    // Gerbang tunnel/non-LAN lebih dulu: jangan buka throttle untuk peer asing.
    with_db(&state.app, move |conn| public_catalog_gate(conn, peer)).await?;
    public_catalog_throttle(&state.public_rate, &ip)?;
    let payload = match query.limit {
        Some(limit) => {
            let limit = limit.clamp(1, PUBLIC_CATALOG_MAX_LIMIT);
            with_db(&state.app, move |conn| {
                public_price_list_payload_with_limit(conn, limit)
            })
            .await?
        }
        None => {
            with_db(&state.app, |conn| public_price_list_payload(conn)).await?
        }
    };
    Ok(Json(payload))
}

#[derive(Debug, Deserialize)]
pub struct LanItemRequest {
    pub produk_id: i64,
    pub qty: i64,
    #[serde(default)]
    pub satuan_pilihan: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CreateTransactionRequest {
    #[serde(default)]
    pub client_tx_uuid: Option<String>,
    pub items: Vec<LanItemRequest>,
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

async fn create_transaction(
    State(state): State<LanServerState>,
    headers: HeaderMap,
    Json(req): Json<CreateTransactionRequest>,
) -> Result<Json<Value>, ApiError> {
    let session = authenticate_headers(&state, &headers).await?;
    require_role(&session, &["kasir", "admin", "supervisor"])?;
    if req.items.is_empty() {
        return Err(ApiError::bad_request("items wajib berisi minimal 1 item"));
    }
    let metode = auth::normalize_metode_bayar(&req.metode_bayar)?;
    let metode_for_db = metode.clone();
    let items: Vec<crate::models::transaksi::ItemInput> = req
        .items
        .iter()
        .map(|item| crate::models::transaksi::ItemInput {
            produk_id: item.produk_id,
            qty: item.qty,
            satuan_pilihan: item.satuan_pilihan.clone(),
            harga_beli: None,
        })
        .collect();
    let produk_ids: Vec<i64> = req.items.iter().map(|item| item.produk_id).collect();
    let user_id = session.user_id;
    let device_id = session.device_id.clone();

    let (sale, kasir_nama, depleted) = with_db(&state.app, move |conn| {
        let sale = crate::commands::transaksi_cmd::create_sale_transaction(
            conn,
            &items,
            &metode_for_db,
            req.catatan.clone(),
            req.diskon_nominal,
            req.customer_id,
            req.pajak_nominal,
            req.biaya_layanan,
            req.ongkir,
            req.sales_id,
            req.dibayar,
            Some(user_id),
            crate::commands::transaksi_cmd::SaleOptions {
                require_stock: false,
                client_tx_uuid: req.client_tx_uuid.as_deref(),
                source_device_id: Some(device_id.as_str()),
            },
        )?;

        let kasir_nama: String = conn
            .query_row(
                "SELECT COALESCE(NULLIF(nama_lengkap,''), username) FROM users WHERE id = ?1",
                params![user_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| ApiError::internal(e.to_string()))?
            .unwrap_or_default();

        let mut depleted = Vec::new();
        if !sale.already_synced {
            let mut seen = Vec::new();
            for produk_id in produk_ids {
                if seen.contains(&produk_id) {
                    continue;
                }
                seen.push(produk_id);
                if let Ok((id, nama, stok, stok_minimum)) = conn.query_row(
                    "SELECT id, nama, stok, COALESCE(stok_minimum,0) FROM produk WHERE id = ?1",
                    params![produk_id],
                    |row| {
                        Ok((
                            row.get::<_, i64>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, i64>(2)?,
                            row.get::<_, i64>(3)?,
                        ))
                    },
                ) {
                    if stok <= stok_minimum {
                        depleted.push(json!({
                            "produk_id": id,
                            "nama": nama,
                            "stok": stok,
                            "stok_minimum": stok_minimum,
                            "status": if stok <= 0 { "habis" } else { "menipis" },
                        }));
                    }
                }
            }
        }
        Ok((sale, kasir_nama, depleted))
    })
    .await?;

    if !sale.already_synced {
        state.bus.publish(LanEvent::new(
            "transaction.created",
            json!({
                "transaksi_id": sale.transaksi_id,
                "total": sale.total,
                "metode_bayar": metode,
                "kasir_nama": kasir_nama,
                "source_device_id": session.device_id,
                "stock_warning": sale.stock_warning,
            }),
        ));
        for data in depleted {
            state.bus.publish(LanEvent::new("stock.updated", data));
        }
    }

    Ok(Json(json!({
        "transaksi_id": sale.transaksi_id,
        "total": sale.total,
        "already_synced": sale.already_synced,
        "stock_warning": sale.stock_warning,
    })))
}

#[derive(Debug, Deserialize)]
struct TanggalQuery {
    #[serde(default)]
    tanggal: Option<String>,
}

fn tanggal_or_today(value: Option<String>) -> String {
    value
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| chrono::Local::now().format("%Y-%m-%d").to_string())
}

/// Handler `GET /api/monitoring/summary` (admin/supervisor saja).
///
/// Parameters:
/// - Query `tanggal` (default hari ini di server).
///
/// Returns:
/// - JSON ringkasan lengkap dari `monitoring_summary_payload`.
///
/// Side effects:
/// - Hanya autentikasi sesi + SELECT; tidak mengubah DB.
async fn monitoring_summary(
    State(state): State<LanServerState>,
    headers: HeaderMap,
    Query(query): Query<TanggalQuery>,
) -> Result<Json<Value>, ApiError> {
    let session = authenticate_headers(&state, &headers).await?;
    require_role(&session, &["admin", "supervisor"])?;
    let tanggal = tanggal_or_today(query.tanggal);
    let payload = with_db(&state.app, move |conn| {
        monitoring_summary_payload(conn, &tanggal)
    })
    .await?;
    Ok(Json(payload))
}

/// Query agregat satu nilai i64 untuk tanggal tertentu (helper internal).
fn sum_i64_for_date(conn: &Connection, sql: &str, tanggal: &str) -> Result<i64, ApiError> {
    conn.query_row(sql, params![tanggal], |row| row.get(0))
        .map_err(|e| ApiError::internal(e.to_string()))
}

/// Bangun payload ringkasan monitoring murni dari koneksi (tanpa Axum/State).
///
/// Parameters:
/// - `conn`: koneksi SQLite server.
/// - `tanggal`: tanggal `YYYY-MM-DD`.
///
/// Returns:
/// - `Ok(Value)` payload berisi field lama (`total_penjualan`,
///   `jumlah_transaksi`, `metode_bayar`, `low_stock_count`,
///   `out_of_stock_count`) plus `penjualan_kotor`, `penjualan_bersih`,
///   `laba_kotor`, `laba_bersih`, `retur`, `pengeluaran`,
///   `rata_rata_transaksi`, `margin_persen`.
///
/// Side effects:
/// - Hanya SELECT terparameterisasi; tidak mengubah DB.
///
/// Catatan semantik (cermin `commands/dashboard_cmd.rs` satu tanggal):
/// - `retur` = SUM(total_refund) (`get_total_retur`); modal memakai
///   `harga_beli` produk saat ini (`get_keuntungan_penjualan`).
/// - `pengeluaran` = `total_pengeluaran_kas` (`get_ringkasan`): pembelian
///   + kas pengeluaran, persis variabel "Pengeluaran" Dashboard desktop.
pub(crate) fn monitoring_summary_payload(
    conn: &Connection,
    tanggal: &str,
) -> Result<Value, ApiError> {
    let (total_penjualan, jumlah_transaksi): (i64, i64) = conn
        .query_row(
            "SELECT COALESCE(SUM(total),0), COUNT(*) FROM transaksi
             WHERE tipe = 'penjualan' AND date(tanggal) = ?1",
            params![tanggal],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|e| ApiError::internal(e.to_string()))?;

    let mut stmt = conn
        .prepare(
            "SELECT metode_bayar, COUNT(*), COALESCE(SUM(total),0) FROM transaksi
             WHERE tipe = 'penjualan' AND date(tanggal) = ?1
             GROUP BY metode_bayar ORDER BY metode_bayar",
        )
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let rows = stmt
        .query_map(params![tanggal], |row| {
            Ok(json!({
                "metode": row.get::<_, String>(0)?,
                "jumlah": row.get::<_, i64>(1)?,
                "total": row.get::<_, i64>(2)?,
            }))
        })
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let mut metode = Vec::new();
    for row in rows {
        metode.push(row.map_err(|e| ApiError::internal(e.to_string()))?);
    }
    drop(stmt);

    let low_stock_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM produk
             WHERE is_active = 1 AND stok > 0 AND stok <= COALESCE(stok_minimum,0)",
            [],
            |row| row.get(0),
        )
        .unwrap_or(0);
    let out_of_stock_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM produk WHERE is_active = 1 AND stok <= 0",
            [],
            |row| row.get(0),
        )
        .unwrap_or(0);

    // Metrik turunan ala Dashboard desktop (satu tanggal memakai date(...) = ?1
    // setara rentang [tanggal 00:00:00, tanggal 23:59:59] pada command desktop).
    let penjualan_kotor = total_penjualan;
    let retur = sum_i64_for_date(
        conn,
        "SELECT COALESCE(SUM(total_refund),0) FROM retur WHERE date(created_at) = ?1",
        tanggal,
    )?;
    let penjualan_bersih = penjualan_kotor - retur;
    let total_modal = sum_i64_for_date(
        conn,
        "SELECT COALESCE(SUM(p.harga_beli * ti.qty),0)
         FROM transaksi_item ti
         JOIN transaksi t ON t.id = ti.transaksi_id
         JOIN produk p ON p.id = ti.produk_id
         WHERE t.tipe = 'penjualan' AND date(t.tanggal) = ?1",
        tanggal,
    )?;
    let laba_kotor = penjualan_kotor - total_modal;
    // "Pengeluaran" Dashboard = total_pengeluaran_kas (get_ringkasan):
    // pembelian/kulakan + pengeluaran kas manual.
    let pembelian = sum_i64_for_date(
        conn,
        "SELECT COALESCE(SUM(total),0) FROM transaksi
         WHERE tipe = 'pembelian' AND date(tanggal) = ?1",
        tanggal,
    )?;
    let kas_pengeluaran = sum_i64_for_date(
        conn,
        "SELECT COALESCE(SUM(jumlah),0) FROM kas
         WHERE tipe = 'pengeluaran' AND date(tanggal) = ?1",
        tanggal,
    )?;
    let pengeluaran = pembelian + kas_pengeluaran;
    let laba_bersih = laba_kotor - pengeluaran;
    // Rata-rata dan margin memakai basis PENJUALAN BERSIH agar identik dengan
    // Dashboard desktop: Dashboard.jsx:203-208 memakai `netSales` untuk
    // `avgOrderValue` dan `profitMargin`, bukan penjualan kotor.
    let rata_rata_transaksi = if jumlah_transaksi > 0 {
        // Math.round ala Dashboard.jsx:208 (pembulatan ke rupiah terdekat).
        (penjualan_bersih as f64 / jumlah_transaksi as f64).round() as i64
    } else {
        0
    };
    let margin_persen = if penjualan_bersih == 0 {
        0.0
    } else {
        ((laba_kotor as f64 / penjualan_bersih as f64) * 1000.0).round() / 10.0
    };

    Ok(json!({
        "tanggal": tanggal,
        "total_penjualan": total_penjualan,
        "jumlah_transaksi": jumlah_transaksi,
        "metode_bayar": metode,
        "low_stock_count": low_stock_count,
        "out_of_stock_count": out_of_stock_count,
        "penjualan_kotor": penjualan_kotor,
        "penjualan_bersih": penjualan_bersih,
        "laba_kotor": laba_kotor,
        "laba_bersih": laba_bersih,
        "retur": retur,
        "pengeluaran": pengeluaran,
        "rata_rata_transaksi": rata_rata_transaksi,
        "margin_persen": margin_persen,
    }))
}

#[derive(Debug, Deserialize)]
struct TopProductsQuery {
    #[serde(default)]
    tanggal: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
}

/// Handler `GET /api/monitoring/top-products` (admin/supervisor saja).
///
/// Parameters:
/// - Query `tanggal` (default hari ini di server) dan `limit` (default 5).
///
/// Returns:
/// - JSON `{"items":[{"produk_id","nama","qty","total"}]}` terurut qty DESC.
///
/// Side effects:
/// - Hanya autentikasi sesi + SELECT; tidak mengubah DB.
async fn monitoring_top_products(
    State(state): State<LanServerState>,
    headers: HeaderMap,
    Query(query): Query<TopProductsQuery>,
) -> Result<Json<Value>, ApiError> {
    let session = authenticate_headers(&state, &headers).await?;
    require_role(&session, &["admin", "supervisor"])?;
    let tanggal = tanggal_or_today(query.tanggal);
    let limit = query.limit.unwrap_or(5).clamp(1, 500);
    let payload = with_db(&state.app, move |conn| {
        monitoring_top_products_payload(conn, &tanggal, limit)
    })
    .await?;
    Ok(Json(payload))
}

/// Bangun payload produk terlaris murni dari koneksi (tanpa Axum/State).
///
/// Parameters:
/// - `conn`: koneksi SQLite server.
/// - `tanggal`: tanggal `YYYY-MM-DD`.
/// - `limit`: jumlah maksimum item (pemanggil sudah me-clamp ke rentang aman).
///
/// Returns:
/// - `Ok(Value)` berbentuk `{"items":[...]}` cermin `get_produk_terlaris`
///   desktop untuk satu tanggal, terurut total qty DESC.
///
/// Side effects:
/// - Hanya SELECT terparameterisasi; tidak mengubah DB.
pub(crate) fn monitoring_top_products_payload(
    conn: &Connection,
    tanggal: &str,
    limit: i64,
) -> Result<Value, ApiError> {
    // LIMIT diinterpolasi hanya setelah clamp numerik oleh handler/test pemanggil
    // (pola yang sama dengan monitoring_transactions/low_stock di file ini).
    let mut stmt = conn
        .prepare(&format!(
            "SELECT p.id, p.nama, SUM(ti.qty) AS total_qty, SUM(ti.subtotal) AS total_revenue
             FROM transaksi_item ti
             JOIN produk p ON p.id = ti.produk_id
             JOIN transaksi t ON t.id = ti.transaksi_id
             WHERE t.tipe = 'penjualan' AND date(t.tanggal) = ?1
             GROUP BY p.id
             ORDER BY total_qty DESC, p.nama ASC
             LIMIT {limit}"
        ))
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let rows = stmt
        .query_map(params![tanggal], |row| {
            Ok(json!({
                "produk_id": row.get::<_, i64>(0)?,
                "nama": row.get::<_, String>(1)?,
                "qty": row.get::<_, i64>(2)?,
                "total": row.get::<_, i64>(3)?,
            }))
        })
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let mut items = Vec::new();
    for row in rows {
        items.push(row.map_err(|e| ApiError::internal(e.to_string()))?);
    }
    Ok(json!({ "items": items }))
}

#[derive(Debug, Deserialize)]
struct TransactionsQuery {
    #[serde(default)]
    tanggal: Option<String>,
    #[serde(default)]
    kasir_id: Option<i64>,
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
}

fn map_monitoring_transaction(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": row.get::<_, i64>(0)?,
        "no_nota": row.get::<_, i64>(1)?,
        "total": row.get::<_, i64>(2)?,
        "metode_bayar": row.get::<_, String>(3)?,
        "kasir_nama": row.get::<_, Option<String>>(4)?,
        "source_device_id": row.get::<_, Option<String>>(5)?,
        "stock_warning": row.get::<_, i64>(6)? != 0,
        "created_at": row.get::<_, String>(7)?,
    }))
}

async fn monitoring_transactions(
    State(state): State<LanServerState>,
    headers: HeaderMap,
    Query(query): Query<TransactionsQuery>,
) -> Result<Json<Value>, ApiError> {
    let session = authenticate_headers(&state, &headers).await?;
    require_role(&session, &["admin", "supervisor"])?;
    let tanggal = tanggal_or_today(query.tanggal);
    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let offset = query.offset.unwrap_or(0).max(0);
    let kasir_id = query.kasir_id;

    let payload = with_db(&state.app, move |conn| {
        let mut sql = String::from(
            "WITH Ranked AS (
                 SELECT id, ROW_NUMBER() OVER (
                     PARTITION BY strftime('%Y-%m', tanggal) ORDER BY id ASC
                 ) AS no_nota
                 FROM transaksi
             )
             SELECT t.id, r.no_nota, t.total, t.metode_bayar,
                    COALESCE(NULLIF(u.nama_lengkap,''), u.username) AS kasir_nama,
                    t.source_device_id, COALESCE(t.stock_warning,0), t.created_at
             FROM transaksi t
             JOIN Ranked r ON r.id = t.id
             LEFT JOIN users u ON u.id = t.user_id
             WHERE t.tipe = 'penjualan' AND date(t.tanggal) = ?1",
        );
        if kasir_id.is_some() {
            sql.push_str(" AND t.user_id = ?2");
        }
        sql.push_str(&format!(" ORDER BY t.id DESC LIMIT {limit} OFFSET {offset}"));

        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| ApiError::internal(e.to_string()))?;
        let mapped = if let Some(kasir) = kasir_id {
            stmt.query_map(params![tanggal, kasir], map_monitoring_transaction)
        } else {
            stmt.query_map(params![tanggal], map_monitoring_transaction)
        }
        .map_err(|e| ApiError::internal(e.to_string()))?;
        let mut items = Vec::new();
        for row in mapped {
            items.push(row.map_err(|e| ApiError::internal(e.to_string()))?);
        }
        drop(stmt);

        let total: i64 = if let Some(kasir) = kasir_id {
            conn.query_row(
                "SELECT COUNT(*) FROM transaksi
                 WHERE tipe = 'penjualan' AND date(tanggal) = ?1 AND user_id = ?2",
                params![tanggal, kasir],
                |row| row.get(0),
            )
        } else {
            conn.query_row(
                "SELECT COUNT(*) FROM transaksi
                 WHERE tipe = 'penjualan' AND date(tanggal) = ?1",
                params![tanggal],
                |row| row.get(0),
            )
        }
        .map_err(|e| ApiError::internal(e.to_string()))?;

        Ok(json!({ "items": items, "total": total }))
    })
    .await?;
    Ok(Json(payload))
}

/// Bangun detail transaksi (header + item) dari koneksi SQLite.
///
/// Parameters:
/// - `conn`: koneksi SQLite Host.
/// - `transaksi_id`: id transaksi.
///
/// Returns:
/// - `Ok(Value)` `{header, items}`; `Err(404)` bila transaksi tidak ada.
///
/// Side effects: hanya SELECT terparameterisasi.
fn transaction_detail_payload(conn: &Connection, transaksi_id: i64) -> Result<Value, ApiError> {
    let header = conn
        .query_row(
            "WITH Ranked AS (
                 SELECT id, ROW_NUMBER() OVER (
                     PARTITION BY strftime('%Y-%m', tanggal) ORDER BY id ASC
                 ) AS no_nota
                 FROM transaksi
             )
             SELECT t.id, r.no_nota, t.tipe, t.total, t.metode_bayar, t.catatan,
                    t.tanggal, t.created_at, COALESCE(t.pajak_nominal,0),
                    COALESCE(t.biaya_layanan,0), COALESCE(t.ongkir,0),
                    COALESCE(t.dibayar,0), t.user_id,
                    COALESCE(NULLIF(u.nama_lengkap,''), u.username),
                    t.source_device_id, COALESCE(t.stock_warning,0), t.client_tx_uuid,
                    t.supplier_id, s.nama, t.sales_id, sl.nama
             FROM transaksi t
             JOIN Ranked r ON r.id = t.id
             LEFT JOIN users u ON u.id = t.user_id
             LEFT JOIN supplier s ON s.id = t.supplier_id
             LEFT JOIN sales sl ON sl.id = t.sales_id
             WHERE t.id = ?1",
            params![transaksi_id],
            |row| {
                Ok(json!({
                    "id": row.get::<_, i64>(0)?,
                    "no_nota": row.get::<_, i64>(1)?,
                    "tipe": row.get::<_, String>(2)?,
                    "total": row.get::<_, i64>(3)?,
                    "metode_bayar": row.get::<_, String>(4)?,
                    "catatan": row.get::<_, Option<String>>(5)?,
                    "tanggal": row.get::<_, String>(6)?,
                    "created_at": row.get::<_, String>(7)?,
                    "pajak_nominal": row.get::<_, i64>(8)?,
                    "biaya_layanan": row.get::<_, i64>(9)?,
                    "ongkir": row.get::<_, i64>(10)?,
                    "dibayar": row.get::<_, i64>(11)?,
                    "user_id": row.get::<_, Option<i64>>(12)?,
                    "kasir_nama": row.get::<_, Option<String>>(13)?,
                    "source_device_id": row.get::<_, Option<String>>(14)?,
                    "stock_warning": row.get::<_, i64>(15)? != 0,
                    "client_tx_uuid": row.get::<_, Option<String>>(16)?,
                    "supplier_id": row.get::<_, Option<i64>>(17)?,
                    "supplier_nama": row.get::<_, Option<String>>(18)?,
                    "sales_id": row.get::<_, Option<i64>>(19)?,
                    "sales_nama": row.get::<_, Option<String>>(20)?,
                    "status": Value::Null,
                    "sisa": Value::Null,
                }))
            },
        )
        .optional()
        .map_err(|e| ApiError::internal(e.to_string()))?
        .ok_or_else(|| ApiError::not_found(format!("Transaksi #{transaksi_id} tidak ditemukan")))?;

    let mut stmt = conn
        .prepare(
            "SELECT ti.id, ti.produk_id, COALESCE(p.nama,''), ti.qty, ti.harga_satuan, ti.subtotal
             FROM transaksi_item ti
             LEFT JOIN produk p ON p.id = ti.produk_id
             WHERE ti.transaksi_id = ?1 ORDER BY ti.id",
        )
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let rows = stmt
        .query_map(params![transaksi_id], |row| {
            Ok(json!({
                "id": row.get::<_, i64>(0)?,
                "produk_id": row.get::<_, i64>(1)?,
                "produk_nama": row.get::<_, String>(2)?,
                "qty": row.get::<_, i64>(3)?,
                "harga_satuan": row.get::<_, i64>(4)?,
                "subtotal": row.get::<_, i64>(5)?,
            }))
        })
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let mut items = Vec::new();
    for row in rows {
        items.push(row.map_err(|e| ApiError::internal(e.to_string()))?);
    }
    Ok(json!({ "header": header, "items": items }))
}

async fn monitoring_transaction_detail(
    State(state): State<LanServerState>,
    headers: HeaderMap,
    Path(transaksi_id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let session = authenticate_headers(&state, &headers).await?;
    require_role(&session, &["admin", "supervisor"])?;
    let payload = with_db(&state.app, move |conn| {
        transaction_detail_payload(conn, transaksi_id)
    })
    .await?;
    Ok(Json(payload))
}

/// `GET /api/sales/transactions/:id` — detail transaksi Host untuk Client PC.
///
/// Side effects: autentikasi sesi + SELECT.
async fn sales_transaction_detail(
    State(state): State<LanServerState>,
    headers: HeaderMap,
    Path(transaksi_id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    authenticate_headers(&state, &headers).await?;
    let payload = with_db(&state.app, move |conn| {
        transaction_detail_payload(conn, transaksi_id)
    })
    .await?;
    Ok(Json(payload))
}

#[derive(Debug, Deserialize)]
struct LimitQuery {
    #[serde(default)]
    limit: Option<i64>,
}

async fn monitoring_low_stock(
    State(state): State<LanServerState>,
    headers: HeaderMap,
    Query(query): Query<LimitQuery>,
) -> Result<Json<Value>, ApiError> {
    let session = authenticate_headers(&state, &headers).await?;
    require_role(&session, &["admin", "supervisor"])?;
    let limit = query.limit.unwrap_or(100).clamp(1, 500);

    let payload = with_db(&state.app, move |conn| {
        let mut stmt = conn
            .prepare(&format!(
                "SELECT id, nama, sku, stok, COALESCE(stok_minimum,0) FROM produk
                 WHERE is_active = 1 AND stok <= COALESCE(stok_minimum,0)
                 ORDER BY stok ASC, nama ASC LIMIT {limit}"
            ))
            .map_err(|e| ApiError::internal(e.to_string()))?;
        let rows = stmt
            .query_map([], |row| {
                let stok: i64 = row.get(3)?;
                Ok(json!({
                    "id": row.get::<_, i64>(0)?,
                    "nama": row.get::<_, String>(1)?,
                    "sku": row.get::<_, Option<String>>(2)?,
                    "stok": stok,
                    "stok_minimum": row.get::<_, i64>(4)?,
                    "status": if stok <= 0 { "habis" } else { "menipis" },
                }))
            })
            .map_err(|e| ApiError::internal(e.to_string()))?;
        let mut items = Vec::new();
        for row in rows {
            items.push(row.map_err(|e| ApiError::internal(e.to_string()))?);
        }
        Ok(json!({ "items": items }))
    })
    .await?;
    Ok(Json(payload))
}

// ---------------------------------------------------------------------------
// Sinkronisasi penjualan/dashboard untuk Client PC (Host = sumber kebenaran)
// ---------------------------------------------------------------------------

/// Query endpoint penjualan Client PC (semua field opsional).
#[derive(Debug, Deserialize)]
struct SalesQuery {
    #[serde(default)]
    tipe: Option<String>,
    #[serde(default)]
    dari: Option<String>,
    #[serde(default)]
    sampai: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
}

/// Normalisasi rentang tanggal query; default hari ini (waktu lokal Host).
fn sales_range(dari: Option<String>, sampai: Option<String>) -> (String, String) {
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let normalize = |value: Option<String>, fallback: &str| {
        value
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| fallback.to_string())
    };
    (normalize(dari, &today), normalize(sampai, &today))
}

/// `GET /api/sales/transactions` — daftar transaksi Host untuk Client PC.
///
/// Returns: array JSON dengan bentuk sama seperti `list_transaksi` lokal.
/// Side effects: autentikasi sesi + SELECT.
async fn sales_transactions(
    State(state): State<LanServerState>,
    headers: HeaderMap,
    Query(query): Query<SalesQuery>,
) -> Result<Json<Value>, ApiError> {
    authenticate_headers(&state, &headers).await?;
    let SalesQuery { tipe, dari, sampai, limit, offset } = query;
    let rows = with_db(&state.app, move |conn| {
        crate::commands::transaksi_cmd::list_transaksi_with_conn(
            conn,
            tipe.as_deref(),
            dari.as_deref(),
            sampai.as_deref(),
            limit,
            offset,
        )
        .map_err(ApiError::internal)
    })
    .await?;
    Ok(Json(json!(rows)))
}

/// `GET /api/sales/riwayat` — daftar penjualan + statistik ringkas periode.
///
/// Returns: `{ items: [...], stats: { jumlah, total_omzet } }`.
/// Side effects: autentikasi sesi + SELECT.
async fn sales_riwayat(
    State(state): State<LanServerState>,
    headers: HeaderMap,
    Query(query): Query<SalesQuery>,
) -> Result<Json<Value>, ApiError> {
    authenticate_headers(&state, &headers).await?;
    let (dari, sampai) = sales_range(query.dari, query.sampai);
    let limit = query.limit.unwrap_or(100).clamp(1, 500);
    let payload = with_db(&state.app, move |conn| {
        let items = crate::commands::transaksi_cmd::list_transaksi_with_conn(
            conn,
            Some("penjualan"),
            Some(&dari),
            Some(&sampai),
            Some(limit),
            None,
        )
        .map_err(ApiError::internal)?;
        let sampai_time = format!("{} 23:59:59", sampai);
        let (jumlah, total_omzet): (i64, i64) = conn
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(total),0) FROM transaksi
                 WHERE tipe='penjualan' AND tanggal BETWEEN ?1 AND ?2",
                params![&dari, &sampai_time],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(|e| ApiError::internal(e.to_string()))?;
        Ok(json!({
            "items": items,
            "stats": { "jumlah": jumlah, "total_omzet": total_omzet },
        }))
    })
    .await?;
    Ok(Json(payload))
}

/// Bangun payload dashboard penjualan untuk rentang tanggal (murni dari conn).
///
/// Parameters:
/// - `conn`: koneksi SQLite Host.
/// - `dari`/`sampai`: rentang tanggal `YYYY-MM-DD` inklusif.
/// - `limit`: batas produk terlaris.
///
/// Returns:
/// - `Ok(Value)` dengan field `ringkasan`, `harian`, `terlaris`,
///   `transaksi_count`, `keuntungan`, `retur`, `recent`.
///
/// Side effects: hanya SELECT terparameterisasi.
fn dashboard_sales_payload(
    conn: &Connection,
    dari: &str,
    sampai: &str,
    limit: i64,
) -> Result<Value, String> {
    let sampai_time = format!("{} 23:59:59", sampai);
    let sum = |sql: &str| -> Result<i64, String> {
        conn.query_row(sql, params![dari, &sampai_time], |row| row.get(0))
            .map_err(|e| e.to_string())
    };
    let total_penjualan = sum(
        "SELECT COALESCE(SUM(total),0) FROM transaksi
         WHERE tipe='penjualan' AND tanggal BETWEEN ?1 AND ?2",
    )?;
    let total_pembelian = sum(
        "SELECT COALESCE(SUM(total),0) FROM transaksi
         WHERE tipe='pembelian' AND tanggal BETWEEN ?1 AND ?2",
    )?;
    let total_pengeluaran_manual = sum(
        "SELECT COALESCE(SUM(jumlah),0) FROM kas
         WHERE tipe='pengeluaran' AND tanggal BETWEEN ?1 AND ?2",
    )?;

    let mut stmt = conn
        .prepare(
            "SELECT date(tanggal) AS hari, SUM(total) AS total
             FROM transaksi
             WHERE tipe='penjualan' AND tanggal BETWEEN ?1 AND ?2
             GROUP BY date(tanggal)
             ORDER BY hari ASC",
        )
        .map_err(|e| e.to_string())?;
    let harian: Vec<Value> = stmt
        .query_map(params![dari, &sampai_time], |row| {
            Ok(json!({
                "hari": row.get::<_, String>(0)?,
                "total": row.get::<_, i64>(1)?,
            }))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    drop(stmt);

    let terlaris_sql = format!(
        "SELECT p.nama, SUM(ti.qty) AS total_qty, SUM(ti.subtotal) AS total_revenue
         FROM transaksi_item ti
         JOIN produk p ON p.id = ti.produk_id
         JOIN transaksi t ON t.id = ti.transaksi_id
         WHERE t.tipe = 'penjualan' AND t.tanggal BETWEEN ?1 AND ?2
         GROUP BY p.id
         ORDER BY total_qty DESC
         LIMIT {}",
        limit.max(1)
    );
    let mut stmt = conn.prepare(&terlaris_sql).map_err(|e| e.to_string())?;
    let terlaris: Vec<Value> = stmt
        .query_map(params![dari, &sampai_time], |row| {
            Ok(json!({
                "nama": row.get::<_, String>(0)?,
                "total_qty": row.get::<_, i64>(1)?,
                "total_revenue": row.get::<_, i64>(2)?,
            }))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    drop(stmt);

    let transaksi_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM transaksi
             WHERE tipe='penjualan' AND tanggal BETWEEN ?1 AND ?2",
            params![dari, &sampai_time],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    let total_modal = sum(
        "SELECT COALESCE(SUM(p.harga_beli * ti.qty), 0)
         FROM transaksi_item ti
         JOIN transaksi t ON t.id = ti.transaksi_id
         JOIN produk p ON p.id = ti.produk_id
         WHERE t.tipe = 'penjualan' AND t.tanggal BETWEEN ?1 AND ?2",
    )?;
    let (total_retur, jumlah_retur): (i64, i64) = conn
        .query_row(
            "SELECT COALESCE(SUM(total_refund),0), COUNT(*) FROM retur
             WHERE created_at BETWEEN ?1 AND ?2",
            params![dari, &sampai_time],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|e| e.to_string())?;

    let recent_sql = "SELECT id, tipe, total, metode_bayar, tanggal FROM transaksi
         UNION ALL
         SELECT id, tipe, jumlah AS total, kategori AS metode_bayar, tanggal FROM kas WHERE tipe='pengeluaran'
         ORDER BY tanggal DESC LIMIT 5";
    let mut stmt = conn.prepare(recent_sql).map_err(|e| e.to_string())?;
    let recent: Vec<Value> = stmt
        .query_map([], |row| {
            Ok(json!({
                "id": row.get::<_, i64>(0)?,
                "tipe": row.get::<_, String>(1)?,
                "total": row.get::<_, i64>(2)?,
                "metode_bayar": row.get::<_, String>(3)?,
                "tanggal": row.get::<_, String>(4)?,
            }))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;

    Ok(json!({
        "ringkasan": {
            "total_penjualan": total_penjualan,
            "total_pembelian": total_pembelian,
            "total_pemasukan_kas": total_penjualan,
            "total_pengeluaran_kas": total_pembelian + total_pengeluaran_manual,
        },
        "harian": harian,
        "terlaris": terlaris,
        "transaksi_count": transaksi_count,
        "keuntungan": {
            "total_penjualan": total_penjualan,
            "total_modal": total_modal,
            "total_keuntungan": total_penjualan - total_modal,
        },
        "retur": { "total_retur": total_retur, "jumlah_retur": jumlah_retur },
        "recent": recent,
    }))
}

/// `GET /api/sales/dashboard` — agregat dashboard Host untuk Client PC.
///
/// Returns: `{ ringkasan, harian, terlaris, transaksi_count, keuntungan,
/// retur, recent }` untuk rentang `dari`..`sampai`.
/// Side effects: autentikasi sesi + SELECT.
async fn sales_dashboard(
    State(state): State<LanServerState>,
    headers: HeaderMap,
    Query(query): Query<SalesQuery>,
) -> Result<Json<Value>, ApiError> {
    authenticate_headers(&state, &headers).await?;
    let (dari, sampai) = sales_range(query.dari, query.sampai);
    let limit = query.limit.unwrap_or(1000).clamp(1, 2000);
    let payload = with_db(&state.app, move |conn| {
        dashboard_sales_payload(conn, &dari, &sampai, limit).map_err(ApiError::internal)
    })
    .await?;
    Ok(Json(payload))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn test_db(label: &str) -> Connection {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "mikrokas_routes_test_{label}_{}_{stamp}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let conn = crate::db::init_db(dir).expect("init_db test");
        conn.execute(
            "INSERT OR REPLACE INTO toko (id, nama_toko) VALUES (1, 'Toko Uji')",
            [],
        )
        .expect("seed toko");
        conn
    }

    /// Payload dashboard Host harus mencerminkan transaksi di DB Host.
    #[test]
    fn dashboard_payload_and_sales_query_use_host_db() {
        let conn = test_db("sales_dashboard");
        conn.execute(
            "INSERT INTO produk (id, nama, satuan, harga_beli, harga_jual, stok, is_active)
             VALUES (1, 'Kopi', 'pcs', 5000, 10000, 10, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO transaksi (tipe, total, metode_bayar, tanggal)
             VALUES ('penjualan', 20000, 'tunai', '2026-12-16 10:00:00')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO transaksi_item (transaksi_id, produk_id, qty, harga_satuan, subtotal)
             VALUES (1, 1, 2, 10000, 20000)",
            [],
        )
        .unwrap();

        let payload = dashboard_sales_payload(&conn, "2026-12-16", "2026-12-16", 100).unwrap();
        assert_eq!(payload["ringkasan"]["total_penjualan"], 20000);
        assert_eq!(payload["transaksi_count"], 1);
        assert_eq!(payload["keuntungan"]["total_modal"], 10000);
        assert_eq!(payload["keuntungan"]["total_keuntungan"], 10000);
        assert_eq!(payload["terlaris"][0]["nama"], "Kopi");
        assert_eq!(payload["terlaris"][0]["total_qty"], 2);

        let rows = crate::commands::transaksi_cmd::list_transaksi_with_conn(
            &conn,
            Some("penjualan"),
            Some("2026-12-16"),
            Some("2026-12-16"),
            Some(10),
            None,
        )
        .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].total, 20000);
        assert_eq!(rows[0].metode_bayar, "tunai");
    }
}
