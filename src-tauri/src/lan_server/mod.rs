//! Embedded MikroKas LAN Server (Axum HTTP + WebSocket).
//!
//! Seluruh modul hanya dikompilasi untuk target non-Android. Handler mengakses
//! `DbState` secara serial lewat `spawn_blocking`, sehingga `Mutex<Connection>`
//! yang sudah ada tetap menjadi satu-satunya jalur tulis SQLite.

pub mod auth;
pub mod events;
pub mod port_cleanup;
pub mod routes;
#[cfg(not(target_os = "android"))]
pub mod tunnel;
pub mod ws;

#[cfg(test)]
mod tests;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};
use tokio::sync::oneshot;

use crate::db::DbState;
use crate::lan_types::{InboundAttemptEntry, InboundAttemptSummary, NetworkInterface};

#[derive(Debug, Clone, Serialize)]
pub struct ApiError {
    pub status: u16,
    pub message: String,
    /// Detik sampai klien boleh mencoba lagi. Hanya diisi untuk HTTP 429 agar
    /// klien Android/PC bisa menampilkan hitung mundur; `None` tidak diserialisasi.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_after_seconds: Option<u64>,
}

impl ApiError {
    fn new(status: u16, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
            retry_after_seconds: None,
        }
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(400, message)
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(401, message)
    }

    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(403, message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(404, message)
    }

    // Dipertahankan untuk kompatibilitas; handler kini memakai varian dengan retry.
    #[allow(dead_code)]
    pub fn too_many_requests(message: impl Into<String>) -> Self {
        Self::new(429, message)
    }

    /// HTTP 429 dengan `retry_after_seconds` terisi (rate limiter LAN).
    pub fn too_many_requests_with_retry(message: impl Into<String>, retry_after_seconds: u64) -> Self {
        Self {
            status: 429,
            message: message.into(),
            retry_after_seconds: Some(retry_after_seconds.max(1)),
        }
    }

    pub fn service_unavailable(message: impl Into<String>) -> Self {
        Self::new(503, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(500, message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        // Bentuk lama `{ "error": ... }` dipertahankan; field retry hanya aditif.
        let mut body = serde_json::json!({ "error": self.message });
        if let Some(seconds) = self.retry_after_seconds {
            body["retry_after_seconds"] = serde_json::json!(seconds);
        }
        (status, Json(body)).into_response()
    }
}

/// Validasi transaksi -> 400; kegagalan DB/internal -> 500.
impl From<crate::commands::transaksi_cmd::SaleError> for ApiError {
    fn from(error: crate::commands::transaksi_cmd::SaleError) -> Self {
        use crate::commands::transaksi_cmd::SaleError;
        match error {
            SaleError::BadRequest(message) => ApiError::bad_request(message),
            SaleError::Internal(message) => ApiError::internal(message),
        }
    }
}

/// State yang dibagi ke seluruh handler Axum dan command IPC server.
#[derive(Clone)]
pub struct LanServerState {
    pub app: AppHandle,
    pub bus: Arc<events::LanEventBus>,
    pub registry: Arc<events::WsClientRegistry>,
    pub rate: Arc<auth::RateLimiter>,
    /// Throttle request endpoint publik (semua request dihitung, bukan hanya gagal).
    pub public_rate: Arc<auth::RequestThrottle>,
    /// Pengamat percobaan masuk (health/pairing) untuk diagnosis firewall di /jaringan.
    pub inbound: Arc<InboundAttemptTracker>,
    /// Kesalahan terakhir saat menyalakan LAN Server, dibaca halaman /jaringan.
    pub last_lan_error: Arc<LastLanError>,
}

impl LanServerState {
    pub fn new(app: AppHandle) -> Self {
        Self {
            app,
            bus: Arc::new(events::LanEventBus::new()),
            registry: Arc::new(events::WsClientRegistry::default()),
            rate: Arc::new(auth::RateLimiter::new()),
            public_rate: Arc::new(auth::RequestThrottle::new()),
            inbound: Arc::new(InboundAttemptTracker::new()),
            last_lan_error: Arc::new(LastLanError::default()),
        }
    }

    /// Catat satu percobaan masuk (`health` / `pairing_verify`) ke tracker in-memory.
    pub fn record_inbound_attempt(&self, ip: &str, endpoint: &str) {
        self.inbound.record_inbound_attempt(ip, endpoint);
    }

    /// Ringkasan percobaan masuk sejak QR terakhir dibuat (khusus IPC desktop).
    #[allow(dead_code)] // Dikonsumsi lan_server_cmd/LanNetwork pada T1.3.
    pub fn inbound_attempts_summary(&self) -> InboundAttemptSummary {
        self.inbound.inbound_attempts_summary()
    }

    /// Reset penghitung setelah QR pairing baru dibuat.
    #[allow(dead_code)] // Dikonsumsi generate_pairing_qr pada T1.3.
    pub fn reset_inbound_attempts(&self) {
        self.inbound.reset_inbound_attempts()
    }

    /// Simpan/bersihkan pesan kegagalan start terakhir.
    pub fn set_last_error(&self, err: Option<String>) {
        self.last_lan_error.set(err);
    }

    /// Pesan kegagalan start terakhir (None bila start sukses).
    #[allow(dead_code)] // Dibaca LanServerStatusView pada T1.3.
    pub fn last_error(&self) -> Option<String> {
        self.last_lan_error.get()
    }
}

/// Slot error start LAN Server yang bisa dibagi lewat `Arc` (state Tauri harus `Clone`).
#[derive(Default)]
pub struct LastLanError {
    inner: Mutex<Option<String>>,
}

impl LastLanError {
    pub fn set(&self, err: Option<String>) {
        if let Ok(mut guard) = self.inner.lock() {
            *guard = err;
        }
    }

    pub fn get(&self) -> Option<String> {
        self.inner.lock().ok().and_then(|guard| guard.clone())
    }
}

/// Jalankan closure DB di thread blocking agar runtime async tidak terblokir.
pub async fn with_db<T, F>(app: &AppHandle, f: F) -> Result<T, ApiError>
where
    T: Send + 'static,
    F: FnOnce(&mut Connection) -> Result<T, ApiError> + Send + 'static,
{
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        let state = app.state::<DbState>();
        let mut guard = state
            .0
            .lock()
            .map_err(|e| ApiError::internal(e.to_string()))?;
        f(&mut guard)
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))?
}

struct RunningServer {
    port: u16,
    shutdown: Option<oneshot::Sender<()>>,
}

/// Managed state untuk siklus hidup server (start/stop bersih).
#[derive(Default)]
pub struct LanServerHandle {
    inner: Mutex<Option<RunningServer>>,
    /// Port yang gagal di-bind karena sudah dipakai (AddrInUse) pada start
    /// terakhir. Disimpan agar stop eksplisit ikut membersihkan proses
    /// MikroKas yatim di port konflik walau server sudah fallback ke port lain.
    conflict_ports: Mutex<Vec<u16>>,
}

impl LanServerHandle {
    pub fn running_port(&self) -> Option<u16> {
        self.inner
            .lock()
            .ok()
            .and_then(|guard| guard.as_ref().map(|run| run.port))
    }

    /// Port konflik yang diingat dari percobaan start terakhir (salinan).
    pub fn conflict_ports(&self) -> Vec<u16> {
        self.conflict_ports
            .lock()
            .ok()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    /// Simpan daftar port konflik dari percobaan start terakhir.
    pub fn set_conflict_ports(&self, ports: Vec<u16>) {
        if let Ok(mut guard) = self.conflict_ports.lock() {
            *guard = ports;
        }
    }

    /// Kosongkan daftar port konflik (dipanggil saat stop).
    pub fn clear_conflict_ports(&self) {
        if let Ok(mut guard) = self.conflict_ports.lock() {
            guard.clear();
        }
    }
}

/// Kata kunci nama adapter virtual/VPN (dicocokkan substring, case-insensitive).
const VIRTUAL_NAME_HINTS: [&str; 23] = [
    "mumu",
    "vethernet",
    "hyper-v",
    "wsl",
    "virtualbox",
    "vbox",
    "docker",
    "vmware",
    "vmnet",
    "wireguard",
    "wg",
    "tailscale",
    "zerotier",
    "tap",
    "tun",
    "utun",
    "br-",
    "virbr",
    "veth",
    "loopback",
    "npcap",
    "hamachi",
    "radmin",
];

/// Klasifikasi adapter virtual/VPN dari nama dan subnet yang lazim dipakai.
///
/// Klasifikasi HANYA memengaruhi urutan kandidat; adapter tidak pernah dibuang.
fn is_virtual_adapter(name: &str, ip: &Ipv4Addr) -> bool {
    let lower = name.to_ascii_lowercase();
    if VIRTUAL_NAME_HINTS.iter().any(|hint| lower.contains(hint)) {
        return true;
    }
    let octets = ip.octets();
    // Docker default bridge 172.17.0.0/16 dan VirtualBox host-only 192.168.56.0/24.
    (octets[0] == 172 && octets[1] == 17) || (octets[0] == 192 && octets[1] == 168 && octets[2] == 56)
}

/// Peringkatkan adapter mentah OS menjadi kandidat IP QR pairing.
///
/// Parameters:
/// - `raw`: pasangan `(nama adapter, IP)` dari `local_ip_address::list_afinet_netifas()`.
/// - `default_route_ip`: IP default route (`local_ip_address::local_ip()`), bila ada.
///
/// Returns:
/// - `Vec<NetworkInterface>` unik per IP; index 0 selalu `is_primary = true`.
///
/// Urutan: (1) fisik yang cocok default route, (2) fisik lain, (3) virtual/VPN.
/// Bila semua adapter virtual, peringkat teratas tetap `is_primary = true` sambil
/// mempertahankan `is_virtual = true`.
pub fn rank_interfaces(
    raw: Vec<(String, IpAddr)>,
    default_route_ip: Option<IpAddr>,
) -> Vec<NetworkInterface> {
    let default_route = default_route_ip.map(|ip| ip.to_string());
    let mut interfaces: Vec<NetworkInterface> = Vec::new();

    for (name, ip) in raw {
        // Filter sama dengan deteksi lama: hanya IPv4 unicast yang bisa dipakai klien LAN.
        let IpAddr::V4(v4) = ip else { continue };
        if v4.is_loopback() || v4.is_link_local() {
            continue;
        }
        let candidate = NetworkInterface {
            ip: v4.to_string(),
            is_virtual: is_virtual_adapter(&name, &v4),
            name,
            is_primary: false,
        };
        match interfaces.iter_mut().find(|existing| existing.ip == candidate.ip) {
            // IP duplikat (umum pada adapter virtual): pertahankan nama fisik.
            Some(existing) => {
                if existing.is_virtual && !candidate.is_virtual {
                    *existing = candidate;
                }
            }
            None => interfaces.push(candidate),
        }
    }

    let priority = |iface: &NetworkInterface| -> u8 {
        if !iface.is_virtual && default_route.as_deref() == Some(iface.ip.as_str()) {
            0
        } else if !iface.is_virtual {
            1
        } else {
            2
        }
    };
    interfaces.sort_by(|a, b| {
        priority(a)
            .cmp(&priority(b))
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
            .then_with(|| a.ip.cmp(&b.ip))
    });

    if let Some(first) = interfaces.first_mut() {
        first.is_primary = true;
    }
    interfaces
}

/// Deteksi adapter OS lalu peringkatkan (dipakai IPC /jaringan dan QR pairing).
pub fn detect_ranked_interfaces() -> Vec<NetworkInterface> {
    let raw = local_ip_address::list_afinet_netifas().unwrap_or_default();
    let default_route_ip = local_ip_address::local_ip().ok();
    rank_interfaces(raw, default_route_ip)
}

/// Semua IPv4 LAN non-loopback/non-link-local dalam urutan peringkat (proyeksi lama).
#[allow(dead_code)] // Proyeksi legacy; T1.3 memakai detect_ranked_interfaces/select_candidate_ips.
pub fn detect_local_ipv4() -> Vec<String> {
    detect_ranked_interfaces()
        .into_iter()
        .map(|iface| iface.ip)
        .collect()
}

/// True bila IP berada di rentang CGNAT `100.64.0.0/10` (lazim dipakai Tailscale).
fn is_tailscale_cgnat(ip: &str) -> bool {
    let Ok(addr) = ip.trim().parse::<Ipv4Addr>() else {
        return false;
    };
    let octets = addr.octets();
    octets[0] == 100 && (64..=127).contains(&octets[1])
}

/// Susun kandidat IP QR (maksimal `max_count`) tanpa menggeser adapter fisik.
///
/// Parameters:
/// - `ranked`: hasil `rank_interfaces`/`detect_ranked_interfaces`.
/// - `selected_ip`: IP pilihan pengguna; bila ada, selalu di posisi pertama.
/// - `max_count`: batas jumlah kandidat (biasanya 3-4).
///
/// Returns:
/// - `Vec<String>` unik; fisik dulu, tetapi satu slot disisihkan untuk IP
///   virtual Tailscale (`100.64/10`) bila ada agar QR tetap memuat jalur VPN
///   walau ada beberapa adapter fisik.
#[allow(dead_code)] // Dikonsumsi generate_pairing_qr pada T1.3.
pub fn select_candidate_ips(
    ranked: &[NetworkInterface],
    selected_ip: Option<&str>,
    max_count: usize,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if max_count == 0 {
        return out;
    }
    let push = |ip: &str, out: &mut Vec<String>| {
        if out.len() < max_count && !out.iter().any(|existing| existing == ip) {
            out.push(ip.to_string());
        }
    };

    if let Some(selected) = selected_ip.map(str::trim).filter(|ip| !ip.is_empty()) {
        push(selected, &mut out);
    } else if let Some(primary) = ranked.first() {
        push(&primary.ip, &mut out);
    }

    // Sisihkan satu slot untuk Tailscale bila ada dan belum terpilih: tanpa ini
    // multi-NIC fisik (Wi-Fi + Ethernet) menghabiskan kuota sebelum adapter VPN.
    let tailscale_ip = ranked
        .iter()
        .find(|iface| {
            iface.is_virtual
                && is_tailscale_cgnat(&iface.ip)
                && !out.iter().any(|existing| existing == &iface.ip)
        })
        .map(|iface| iface.ip.as_str());
    let physical_limit = if tailscale_ip.is_some() && max_count >= 2 {
        max_count - 1
    } else {
        max_count
    };

    // Fisik dulu agar multi-NIC tidak kehilangan adapter asli karena virtual NIC.
    for iface in ranked.iter().filter(|iface| !iface.is_virtual) {
        if out.len() >= physical_limit {
            break;
        }
        push(&iface.ip, &mut out);
    }
    if let Some(tailscale_ip) = tailscale_ip {
        push(tailscale_ip, &mut out);
    }
    for iface in ranked.iter().filter(|iface| iface.is_virtual) {
        push(&iface.ip, &mut out);
    }
    out
}

/// Kapasitas ring buffer percobaan masuk terbaru.
const INBOUND_RECENT_CAPACITY: usize = 10;
/// Jendela dedupe per-IP agar retry cepat tidak membanjiri ring buffer.
const INBOUND_DEDUPE_WINDOW: Duration = Duration::from_secs(1);

#[derive(Default)]
struct InboundTrackerInner {
    /// Entri terbaru lebih dulu (newest-first) agar UI tidak perlu membalik.
    recent: VecDeque<InboundAttemptEntry>,
    distinct_ips: HashSet<String>,
    attempts_since_qr: u64,
    /// Waktu percobaan terakhir per IP untuk dedupe 1 detik.
    last_seen: HashMap<String, Instant>,
}

/// Pengamat percobaan masuk in-memory (health/pairing) untuk diagnosis firewall.
///
/// Tidak pernah menulis DB dan tidak diekspos lewat HTTP; hanya IPC desktop.
pub struct InboundAttemptTracker {
    inner: Mutex<InboundTrackerInner>,
}

impl InboundAttemptTracker {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(InboundTrackerInner::default()),
        }
    }

    /// Catat percobaan masuk pada waktu sekarang.
    pub fn record_inbound_attempt(&self, ip: &str, endpoint: &str) {
        self.record_inbound_attempt_at(ip, endpoint, Instant::now());
    }

    /// Varian deterministik untuk unit test (waktu dedupe dapat dikendalikan).
    pub(crate) fn record_inbound_attempt_at(&self, ip: &str, endpoint: &str, now: Instant) {
        let mut inner = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        // Pangkas jejak dedupe yang sudah lewat jendela agar map tetap kecil.
        inner
            .last_seen
            .retain(|_, seen| now.saturating_duration_since(*seen) < INBOUND_DEDUPE_WINDOW);
        if inner.last_seen.contains_key(ip) {
            return;
        }
        inner.last_seen.insert(ip.to_string(), now);
        inner.distinct_ips.insert(ip.to_string());
        inner.attempts_since_qr = inner.attempts_since_qr.saturating_add(1);
        inner.recent.push_front(InboundAttemptEntry {
            ip: ip.to_string(),
            endpoint: endpoint.to_string(),
            at: chrono::Utc::now().to_rfc3339(),
        });
        while inner.recent.len() > INBOUND_RECENT_CAPACITY {
            inner.recent.pop_back();
        }
    }

    /// Snapshot ringkasan (maksimal 10 entri terbaru + penghitung sejak QR).
    #[allow(dead_code)] // Diekspos lewat LanServerState pada T1.3.
    pub fn inbound_attempts_summary(&self) -> InboundAttemptSummary {
        let inner = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        InboundAttemptSummary {
            recent: inner.recent.iter().cloned().collect(),
            distinct_ips_since_qr: inner.distinct_ips.len(),
            attempts_since_qr_generated: inner.attempts_since_qr,
        }
    }

    /// Reset total saat QR pairing baru dibuat: entri pra-QR tidak lagi relevan.
    #[allow(dead_code)] // Dipanggil generate_pairing_qr pada T1.3.
    pub fn reset_inbound_attempts(&self) {
        let mut inner = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        *inner = InboundTrackerInner::default();
    }
}

impl Default for InboundAttemptTracker {
    fn default() -> Self {
        Self::new()
    }
}

/// Validasi prasyarat menyalakan LAN Server (murni, tanpa side effect).
///
/// Parameters:
/// - `conn`: koneksi SQLite dengan tabel `app_runtime_config` dan `users`.
///
/// Returns:
/// - `Ok(())` bila mode `server`, wizard selesai, dan admin aktif dengan password
///   non-default; `Err(String)` berisi pesan Indonesia yang menjelaskan kegagalan.
pub(crate) fn validate_server_start_preconditions(conn: &Connection) -> Result<(), String> {
    let (mode, setup_completed): (String, i64) = conn
        .query_row(
            "SELECT mode, setup_completed FROM app_runtime_config WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|e| format!("Gagal membaca konfigurasi runtime: {e}"))?;
    if mode != "server" {
        return Err(format!(
            "Mode aplikasi '{mode}' bukan 'server'. Aktifkan Mode Server terlebih dahulu."
        ));
    }
    if setup_completed != 1 {
        return Err(
            "Pengaturan awal belum selesai. Selesaikan wizard setup sebelum menyalakan Server."
                .to_string(),
        );
    }

    let admin: Option<(String, i64)> = conn
        .query_row(
            "SELECT password_hash, is_active FROM users WHERE username = 'admin'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|e| format!("Gagal membaca akun admin: {e}"))?;
    let Some((password_hash, is_active)) = admin else {
        return Err("Akun admin tidak ditemukan. Pulihkan akun admin terlebih dahulu.".to_string());
    };
    if is_active != 1 {
        return Err("Akun admin tidak aktif. Aktifkan akun admin terlebih dahulu.".to_string());
    }
    let password_hash = password_hash.trim();
    if password_hash.is_empty() {
        return Err("Password admin kosong. Setel password admin terlebih dahulu.".to_string());
    }
    // Password default pabrik tidak boleh dipakai membuka Server ke jaringan.
    match bcrypt::verify("admin", password_hash) {
        Ok(true) => Err(
            "Password admin masih default ('admin'). Ganti password admin sebelum menyalakan Server."
                .to_string(),
        ),
        Ok(false) => Ok(()),
        Err(e) => Err(format!("Hash password admin tidak valid: {e}")),
    }
}

/// Batas maksimum percobaan port fallback saat port diminta sudah dipakai.
pub const MAX_PORT_FALLBACK_ATTEMPTS: u16 = 50;

/// True bila error bind berarti alamat/port sudah dipakai proses lain.
///
/// Parameters:
/// - `err`: error dari `TcpListener::bind`.
///
/// Returns:
/// - `true` untuk `ErrorKind::AddrInUse` atau kode OS 10048 (Windows),
///   98 (Linux), 48 (macOS/BSD).
///
/// Side effects: tidak ada (murni).
pub(crate) fn is_addr_in_use_error(err: &std::io::Error) -> bool {
    if err.kind() == std::io::ErrorKind::AddrInUse {
        return true;
    }
    matches!(err.raw_os_error(), Some(10048) | Some(98) | Some(48))
}

/// Susun daftar port kandidat berurutan mulai `requested` sampai batas 65535.
///
/// Parameters:
/// - `requested`: port yang diminta pengguna/konfigurasi.
/// - `max_attempts`: jumlah maksimum kandidat (minimal 1).
///
/// Returns:
/// - `Vec<u16>` berisi `requested`, `requested + 1`, ... tanpa melewati 65535.
///
/// Side effects: tidak ada (murni).
pub(crate) fn port_fallback_candidates(requested: u16, max_attempts: u16) -> Vec<u16> {
    let attempts = max_attempts.max(1);
    let mut candidates = Vec::with_capacity(attempts as usize);
    let mut port = requested;
    loop {
        candidates.push(port);
        if candidates.len() >= attempts as usize || port == u16::MAX {
            break;
        }
        port += 1;
    }
    candidates
}

/// Bind TCP listener pada `host`, mencoba port berikutnya bila port terpakai.
///
/// Parameters:
/// - `host`: alamat IP untuk bind (`0.0.0.0` di server produksi).
/// - `requested`: port yang diminta.
/// - `max_attempts`: jumlah percobaan berurutan (mis. 50).
///
/// Returns:
/// - `Ok((listener, actual_port))` pada port pertama yang berhasil di-bind.
/// - `Err(String)` untuk error selain address-in-use, atau bila seluruh
///   kandidat pada rentang gagal (pesan memuat rentang + error OS terakhir).
///
/// Side effects: membuka satu socket TCP dan memegangnya pada listener hasil.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn bind_listener_with_fallback(
    host: IpAddr,
    requested: u16,
    max_attempts: u16,
) -> Result<(TcpListener, u16), String> {
    bind_listener_with_fallback_detailed(host, requested, max_attempts).0
}

/// Varian [`bind_listener_with_fallback`] yang juga melaporkan port konflik.
///
/// Parameters:
/// - sama dengan [`bind_listener_with_fallback`].
///
/// Returns:
/// - `(result, conflict_ports)`: hasil bind (Ok/Err) dan daftar port yang
///   gagal karena `AddrInUse` selama percobaan. Saat error non-AddrInUse,
///   port yang gagal tetap dimasukkan bila daftar konflik kosong? Tidak —
///   daftar konflik hanya berisi port yang benar-benar terpakai; pemanggil
///   dapat menambahkan port permintaan sendiri saat start gagal.
///
/// Side effects: sama dengan [`bind_listener_with_fallback`].
pub(crate) fn bind_listener_with_fallback_detailed(
    host: IpAddr,
    requested: u16,
    max_attempts: u16,
) -> (Result<(TcpListener, u16), String>, Vec<u16>) {
    let candidates = port_fallback_candidates(requested, max_attempts);
    let first = *candidates.first().unwrap_or(&requested);
    let last = *candidates.last().unwrap_or(&requested);
    let mut conflicts: Vec<u16> = Vec::new();
    let mut last_in_use_error: Option<(u16, std::io::Error)> = None;

    for candidate in candidates {
        match TcpListener::bind((host, candidate)) {
            Ok(listener) => return (Ok((listener, candidate)), conflicts),
            Err(err) if is_addr_in_use_error(&err) => {
                if !conflicts.contains(&candidate) {
                    conflicts.push(candidate);
                }
                last_in_use_error = Some((candidate, err));
            }
            Err(err) => {
                return (
                    Err(format!("Gagal membuka port {candidate}: {err}")),
                    conflicts,
                );
            }
        }
    }

    let (last_port, last_err) = match last_in_use_error {
        Some((port, err)) => (port, err.to_string()),
        None => (last, "port tidak tersedia".to_string()),
    };
    (
        Err(format!(
            "Gagal membuka port pada rentang {first}-{last} (port {last_port} terakhir gagal): {last_err}"
        )),
        conflicts,
    )
}

/// Susun daftar port unik untuk stop thorough: aktif + konfigurasi + konflik.
///
/// Parameters:
/// - `running`: port server yang sedang berjalan di proses ini (bila ada).
/// - `configured`: port dari `app_runtime_config.server_port` (bila ada).
/// - `conflicts`: port yang tercatat gagal karena AddrInUse saat start.
///
/// Returns:
/// - `Vec<u16>` unik berurutan (running, configured, lalu conflicts), tanpa 0.
///
/// Side effects: tidak ada (murni); dipakai stop_lan_server_thorough & unit test.
pub(crate) fn collect_stop_ports(
    running: Option<u16>,
    configured: Option<u16>,
    conflicts: &[u16],
) -> Vec<u16> {
    let mut ports: Vec<u16> = Vec::new();
    for port in running
        .into_iter()
        .chain(configured)
        .chain(conflicts.iter().copied())
    {
        if port > 0 && !ports.contains(&port) {
            ports.push(port);
        }
    }
    ports
}

/// Mulai Axum server di thread + runtime Tokio terpisah. Idempotent.
///
/// Side effects:
/// - Membuka port TCP dan menjalankan thread server.
/// - Menyimpan/membersihkan `LanServerState.last_lan_error`.
/// - Bila fallback memakai port berbeda, menyimpan port aktual ke
///   `app_runtime_config.server_port` (best-effort) agar boot/tray/QR setuju.
pub fn start_lan_server(app: &AppHandle, port: u16) -> Result<u16, String> {
    let handle = app.state::<LanServerHandle>();
    let mut guard = handle.inner.lock().map_err(|e| e.to_string())?;
    if let Some(running) = guard.as_ref() {
        // Idempotent: kembalikan port yang BENAR-BENAR aktif, bukan port permintaan.
        return Ok(running.port);
    }

    let state = app.state::<LanServerState>().inner().clone();

    // Validasi DB singkat: mutex DB WAJIB dilepas sebelum bind/await jaringan.
    let validation = {
        let db = app.state::<DbState>();
        let conn = db.0.lock().map_err(|e| e.to_string())?;
        validate_server_start_preconditions(&conn)
    };
    if let Err(err) = validation {
        state.set_last_error(Some(err.clone()));
        return Err(err);
    }

    let (bind_result, conflict_ports) = bind_listener_with_fallback_detailed(
        IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        port,
        MAX_PORT_FALLBACK_ATTEMPTS,
    );
    // Simpan port konflik walau start gagal: stop thorough tetap bisa
    // membersihkan proses MikroKas yatim yang memegang port lama.
    let remembered = if conflict_ports.is_empty() && bind_result.is_err() {
        vec![port]
    } else {
        conflict_ports
    };
    handle.set_conflict_ports(remembered);

    let (std_listener, _bind_port) = match bind_result {
        Ok(result) => result,
        Err(err) => {
            state.set_last_error(Some(err.clone()));
            return Err(err);
        }
    };
    if let Err(e) = std_listener.set_nonblocking(true) {
        let err = format!("Gagal set nonblocking: {e}");
        state.set_last_error(Some(err.clone()));
        return Err(err);
    }
    let actual_port = match std_listener.local_addr() {
        Ok(addr) => addr.port(),
        Err(e) => {
            let err = format!("Gagal membaca alamat lokal: {e}");
            state.set_last_error(Some(err.clone()));
            return Err(err);
        }
    };

    // Port fallback harus dipersist agar boot/tray/setup/control/QR/restart
    // semuanya memakai port yang benar-benar aktif. Best-effort: jangan gagalkan
    // server yang sudah ter-bind hanya karena DB sedang tidak bisa ditulis.
    if actual_port != port {
        if let Some(db) = app.try_state::<DbState>() {
            if let Ok(conn) = db.0.lock() {
                let _ = conn.execute(
                    "UPDATE app_runtime_config SET server_port = ?1, updated_at = datetime('now')
                     WHERE id = 1",
                    rusqlite::params![actual_port as i64],
                );
            }
        }
    }

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let router = routes::build_router(state.clone());

    std::thread::Builder::new()
        .name("mikrokas-lan-server".to_string())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                // Server LAN melayani 1-3 klien toko; worker sebanyak core
                // hanya memboros memori. 2 worker cukup dan hemat resource.
                .worker_threads(2)
                .build()
            {
                Ok(runtime) => runtime,
                Err(e) => {
                    eprintln!("LAN_SERVER: gagal membuat runtime: {e}");
                    return;
                }
            };
            runtime.block_on(async move {
                let listener = match tokio::net::TcpListener::from_std(std_listener) {
                    Ok(listener) => listener,
                    Err(e) => {
                        eprintln!("LAN_SERVER: listener tidak valid: {e}");
                        return;
                    }
                };
                let result = axum::serve(
                    listener,
                    // ConnectInfo wajib agar handler bisa mencatat IP klien.
                    router.into_make_service_with_connect_info::<SocketAddr>(),
                )
                .with_graceful_shutdown(async move {
                    let _ = shutdown_rx.await;
                })
                .await;
                if let Err(e) = result {
                    eprintln!("LAN_SERVER: berhenti dengan error: {e}");
                }
            });
        })
        .map_err(|e| format!("Gagal menjalankan thread server: {e}"))?;

    state.set_last_error(None);
    *guard = Some(RunningServer {
        port: actual_port,
        shutdown: Some(shutdown_tx),
    });
    Ok(actual_port)
}

/// Bersihkan pesan kegagalan start terakhir (dipakai saat stop / pindah mode).
///
/// Parameters:
/// - `app`: handle aplikasi; bila state LAN belum terpasang, no-op.
///
/// Side effects: mengosongkan `LanServerState.last_lan_error` bila state ada.
pub fn clear_last_lan_error(app: &AppHandle) {
    if let Some(state) = app.try_state::<LanServerState>() {
        state.set_last_error(None);
    }
}

/// Hentikan server (graceful shutdown). Mengembalikan true bila server memang berjalan.
pub fn stop_lan_server(app: &AppHandle) -> bool {
    // Server dihentikan: error start lama tidak relevan lagi.
    clear_last_lan_error(app);
    let handle = match app.try_state::<LanServerHandle>() {
        Some(handle) => handle,
        None => return false,
    };
    // Stop selalu mengosongkan ingatan port konflik (dipakai stop thorough
    // sebelum memanggil fungsi ini).
    handle.clear_conflict_ports();
    let mut guard = match handle.inner.lock() {
        Ok(guard) => guard,
        Err(_) => return false,
    };
    if let Some(mut running) = guard.take() {
        if let Some(tx) = running.shutdown.take() {
            let _ = tx.send(());
        }
        true
    } else {
        false
    }
}

/// Hentikan server + tunnel lalu bersihkan proses MikroKas yatim di port terkait.
///
/// Parameters:
/// - `app`: handle aplikasi.
///
/// Returns:
/// - `Vec<String>` deskripsi proses MikroKas lain yang dihentikan paksa
///   (kosong bila tidak ada orphan atau proses non-MikroKas).
///
/// Side effects:
/// - Menghentikan server in-process dan child cloudflared.
/// - Mematikan proses MikroKas lain yang LISTEN pada port aktif/terkonfigurasi
///   (proses non-MikroKas tidak pernah disentuh).
pub fn stop_lan_server_thorough(app: &AppHandle) -> Vec<String> {
    let mut running: Option<u16> = None;
    let mut conflicts: Vec<u16> = Vec::new();
    if let Some(handle) = app.try_state::<LanServerHandle>() {
        running = handle.running_port();
        conflicts = handle.conflict_ports();
    }
    let configured: Option<u16> = app.try_state::<DbState>().and_then(|state| {
        let conn = state.0.lock().ok()?;
        let value: Option<i64> = conn
            .query_row(
                "SELECT server_port FROM app_runtime_config WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .ok();
        value.and_then(|raw| u16::try_from(raw).ok()).filter(|port| *port > 0)
    });
    let ports = collect_stop_ports(running, configured, &conflicts);

    stop_lan_server(app);
    // Server mati berarti tunnel tidak punya target: hentikan juga.
    tunnel::stop_tunnel(app);
    port_cleanup::terminate_mikrokas_listeners_on_ports(&ports)
}
