//! Command IPC untuk mode runtime, LAN Server, QR pairing, dan perangkat terhubung.

use crate::commands::user_cmd::{
    require_admin, require_admin_internal, require_admin_when_logged_in, AuthState, User,
};
use crate::db::{self, DbState};
// DTO LAN dipakai bersama desktop & Android; jangan pernah merujuk `crate::lan_server` di sini
// agar `lan_server_cmd.rs` tetap bisa dikompilasi untuk target Android.
use crate::lan_types::{
    FirewallFixResult, InboundAttemptSummary, NetworkInterface, TunnelStatusView,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
// Validasi IP hanya dipakai jalur desktop; import digerbangi agar build Android bebas warning.
#[cfg(not(target_os = "android"))]
use std::net::Ipv4Addr;
#[cfg(not(target_os = "android"))]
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

/// Pesan baku saat LAN Server diminta di luar mode Host/Server.
pub(crate) const SERVER_MODE_REQUIRED: &str = "Server LAN hanya berjalan di mode Host/Server.";

/// Guard murni: LAN Server hanya boleh berjalan saat runtime mode `server`.
///
/// Parameters:
/// - `mode`: mode runtime dari `app_runtime_config.mode`.
///
/// Returns:
/// - `Ok(())` bila mode `server` (case-insensitive, spasi diabaikan).
/// - `Err(String)` berisi [`SERVER_MODE_REQUIRED`] untuk mode lain.
///
/// Side effects: tidak ada; dipakai command, tray, control endpoint, dan unit test.
pub(crate) fn server_mode_guard(mode: &str) -> Result<(), String> {
    if mode.trim().eq_ignore_ascii_case("server") {
        Ok(())
    } else {
        Err(SERVER_MODE_REQUIRED.to_string())
    }
}

/// Baca `mode` runtime dari `app_runtime_config` id = 1 (read-only).
///
/// Returns:
/// - Mode ter-trim lowercase; fallback `"standalone"` bila tabel/baris belum ada.
///
/// Side effects: hanya SELECT; tidak memanggil `ensure_runtime_config`.
pub(crate) fn read_runtime_mode(conn: &Connection) -> String {
    conn.query_row(
        "SELECT mode FROM app_runtime_config WHERE id = 1",
        [],
        |row| row.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
    .map(|mode| mode.trim().to_ascii_lowercase())
    .filter(|mode| !mode.is_empty())
    .unwrap_or_else(|| "standalone".to_string())
}

/// Tolak start LAN Server bila mode runtime bukan `server`.
///
/// Parameters:
/// - `conn`: koneksi SQLite untuk membaca mode runtime.
///
/// Returns:
/// - `Ok(())` di mode `server`; `Err(SERVER_MODE_REQUIRED)` di mode lain.
///
/// Side effects: hanya SELECT.
pub(crate) fn ensure_server_mode(conn: &Connection) -> Result<(), String> {
    server_mode_guard(&read_runtime_mode(conn))
}

/// Sembunyikan `last_lan_error` pada mode non-server agar Client PC tidak
/// menampilkan error server yang sudah basi.
///
/// Parameters:
/// - `mode`: mode runtime saat ini.
/// - `error`: pesan error terakhir dari state LAN Server.
///
/// Returns:
/// - `error` hanya bila mode `server`; selain itu `None`.
///
/// Side effects: tidak ada (murni).
pub(crate) fn visible_last_lan_error(mode: &str, error: Option<String>) -> Option<String> {
    if server_mode_guard(mode).is_ok() {
        error
    } else {
        None
    }
}

/// Nama platform target kompilasi untuk kontrak `FirewallFixResult`.
///
/// Returns:
/// - `"windows"` | `"linux"` | `"macos"` | `"android"` (target lain dipetakan "linux").
///
/// Side effects:
/// - Tidak ada; murni pembacaan konstanta target compile-time.
pub(crate) fn platform_name() -> &'static str {
    match std::env::consts::OS {
        "windows" => "windows",
        "android" => "android",
        "macos" => "macos",
        _ => "linux",
    }
}

/// Hasil standar untuk platform yang tidak mendukung perbaikan otomatis.
///
/// Parameters:
/// - `_port`: port yang diminta (tidak dipakai; hanya menjaga keseragaman call site).
///
/// Returns:
/// - `FirewallFixResult` dengan `supported = false` dan pesan manual Bahasa Indonesia.
///
/// Side effects:
/// - Tidak ada; tidak menjalankan proses atau menyentuh state.
#[cfg(not(target_os = "windows"))]
fn unsupported_firewall_result(_port: u16) -> FirewallFixResult {
    FirewallFixResult {
        supported: false,
        platform: platform_name().to_string(),
        rule_exists: false,
        applied: false,
        message: "Perbaikan otomatis hanya tersedia di Windows. Di Linux/macOS, izinkan port lewat firewall sistem Anda.".to_string(),
    }
}

/// Periksa apakah aturan firewall MikroKas untuk `port` sudah ada (Windows saja).
///
/// Parameters:
/// - `port`: port TCP LAN Server yang diperiksa.
///
/// Returns:
/// - `Ok(true)` bila `netsh ... show rule` sukses dan output menyebut aturan.
/// - `Ok(false)` bila perintah sukses tetapi aturan tidak ada.
/// - `Err(String)` bila `netsh` gagal dijalankan atau keluar non-nol (mis. netsh
///   rusak/terblokir). Pemanggil memperlakukan ini sebagai "status tidak pasti"
///   agar tidak memicu penambahan aturan duplikat yang tidak perlu.
///
/// Side effects:
/// - Menjalankan `netsh.exe` tanpa elevasi (hanya baca); tidak mengubah apa pun.
#[cfg(target_os = "windows")]
fn firewall_rule_exists(port: u16) -> Result<bool, String> {
    let rule_name = format!("name=MikroKas LAN Server (TCP {port})");
    let output = std::process::Command::new("netsh")
        .args(["advfirewall", "firewall", "show", "rule", &rule_name])
        .output()
        .map_err(|e| format!("Gagal memeriksa aturan firewall: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "Pemeriksaan aturan firewall gagal (kode {:?})",
            output.status.code()
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(!stdout.trim().is_empty() && !stdout.contains("No rules match"))
}

/// Jalur blocking perbaikan firewall Windows (dipanggil dari `spawn_blocking`).
///
/// Parameters:
/// - `port`: port TCP LAN Server milik perangkat ini (sudah divalidasi bukan 0).
///
/// Returns:
/// - `Ok(FirewallFixResult)` dengan status akhir aturan dan pesan pengguna.
/// - `Err(String)` bila proses elevasi tidak bisa dijalankan.
///
/// Side effects:
/// - Menjalankan `netsh show rule` (baca), lalu bila aturan belum ada menjalankan
///   PowerShell `Start-Process ... -Verb RunAs` sehingga prompt UAC muncul;
///   pengguna yang membatalkan UAC menghasilkan exit non-nol.
#[cfg(target_os = "windows")]
fn apply_firewall_rule_blocking(port: u16) -> Result<FirewallFixResult, String> {
    let platform = platform_name().to_string();
    let exists = match firewall_rule_exists(port) {
        Ok(exists) => exists,
        // Status tidak pasti: jangan langsung jalankan jalur elevasi (bisa
        // menghasilkan aturan duplikat); minta pengguna mencoba lagi.
        Err(_) => {
            return Ok(FirewallFixResult {
                supported: true,
                platform,
                rule_exists: false,
                applied: false,
                message: "Status aturan firewall belum bisa diperiksa. Silakan coba lagi sebentar lagi.".to_string(),
            })
        }
    };
    if exists {
        return Ok(FirewallFixResult {
            supported: true,
            platform,
            rule_exists: true,
            applied: false,
            message: format!(
                "Aturan firewall untuk port {port} sudah aktif. Perangkat lain di jaringan bisa terhubung."
            ),
        });
    }
    // Elevasi lewat PowerShell: Start-Process -Verb RunAs memicu prompt UAC.
    let ps_script = format!(
        "$p = Start-Process -FilePath 'netsh.exe' -ArgumentList 'advfirewall firewall add rule name=\"MikroKas LAN Server (TCP {port})\" dir=in action=allow protocol=TCP localport={port} profile=private,public' -Verb RunAs -Wait -PassThru; exit $p.ExitCode"
    );
    let status = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &ps_script])
        .status()
        .map_err(|e| format!("Gagal menjalankan perbaikan firewall: {e}"))?;
    // Status baca pasca-aksi tidak menentukan pesan: kegagalan baca cukup berarti
    // `rule_exists = false` dan `applied` mengikuti exit proses elevasi.
    let rule_exists_after = firewall_rule_exists(port).unwrap_or(false);
    if status.success() {
        Ok(FirewallFixResult {
            supported: true,
            platform,
            rule_exists: rule_exists_after,
            applied: true,
            message: "Aturan firewall berhasil ditambahkan. Sekarang perangkat lain di jaringan bisa terhubung.".to_string(),
        })
    } else {
        // Umumnya pengguna membatalkan prompt UAC (semua exit non-nol ditafsirkan sama).
        Ok(FirewallFixResult {
            supported: true,
            platform,
            rule_exists: rule_exists_after,
            applied: false,
            message: "Izin administrator dibatalkan. Aturan firewall belum ditambahkan.".to_string(),
        })
    }
}

/// Tambahkan aturan inbound firewall untuk port LAN Server dengan satu klik.
///
/// Parameters:
/// - `port`: port TCP LAN Server milik perangkat ini.
///
/// Returns:
/// - `Ok(FirewallFixResult)` berisi `supported`/`rule_exists`/`applied` dan
///   pesan Bahasa Indonesia siap tampil ke pengguna awam.
/// - `Err(String)` bila `port == 0` atau proses elevasi gagal dijalankan.
///
/// Side effects:
/// - Windows: pekerjaan blocking (netsh + prompt UAC) dijalankan di
///   `tokio::task::spawn_blocking` agar thread utama Tauri tidak macet selama
///   prompt UAC terbuka.
/// - Non-Windows/Android: tidak menjalankan proses apa pun.
#[tauri::command]
pub async fn apply_firewall_rule(port: u16) -> Result<FirewallFixResult, String> {
    if port == 0 {
        return Err("Port tidak valid".to_string());
    }
    #[cfg(not(target_os = "windows"))]
    {
        Ok(unsupported_firewall_result(port))
    }
    #[cfg(target_os = "windows")]
    {
        tokio::task::spawn_blocking(move || apply_firewall_rule_blocking(port))
            .await
            .map_err(|e| format!("Perbaikan firewall gagal dijalankan: {e}"))?
    }
}

/// Batas port TCP yang boleh dipakai LAN Server (port istimewa < 1024 ditolak).
const SERVER_PORT_MIN: u16 = 1024;
const SERVER_PORT_MAX: u16 = 65535;

/// Tulis mode runtime + port/IP opsional ke `app_runtime_config` (id = 1).
///
/// Parameters:
/// - `conn`: koneksi SQLite dengan tabel `app_runtime_config`.
/// - `mode`: peran perangkat (`standalone`/`server`/`client_pc`/`client_mobile`).
/// - `server_port`: port server baru; `None` mempertahankan nilai lama.
/// - `server_ip`: IP server baru; `None` tidak mengubah, teks kosong menghapus (NULL).
///
/// Returns:
/// - `Ok(())` bila validasi lolos dan UPDATE berhasil.
/// - `Err(String)` bila mode tidak valid di platform ini atau port di luar batas.
///
/// Side effects:
/// - Hanya `UPDATE app_runtime_config` (aman dipanggil di dalam `unchecked_transaction`).
/// - Tidak menyentuh pragma, AppHandle, atau state jaringan.
pub(crate) fn apply_mode_db(
    conn: &Connection,
    mode: &str,
    server_port: Option<u16>,
    server_ip: Option<&str>,
) -> Result<(), String> {
    let mode = mode.trim().to_ascii_lowercase();
    if !mode_allowed(&mode) {
        return Err(mode_error(&mode));
    }
    if let Some(port) = server_port {
        if !(SERVER_PORT_MIN..=SERVER_PORT_MAX).contains(&port) {
            return Err(format!(
                "Port server harus di antara {SERVER_PORT_MIN} dan {SERVER_PORT_MAX} (diberikan: {port})"
            ));
        }
    }
    db::ensure_runtime_config(conn);

    // `None` = pertahankan IP lama; `Some(None)` = kosongkan (NULL); `Some(Some(ip))` = set.
    let server_ip_update: Option<Option<String>> = server_ip.map(|ip| {
        let trimmed = ip.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    });

    match server_ip_update {
        Some(new_ip) => conn.execute(
            "UPDATE app_runtime_config
             SET mode = ?1, server_port = COALESCE(?2, server_port), server_ip = ?3,
                 updated_at = datetime('now')
             WHERE id = 1",
            params![mode, server_port.map(|p| p as i64), new_ip],
        ),
        None => conn.execute(
            "UPDATE app_runtime_config
             SET mode = ?1, server_port = COALESCE(?2, server_port), updated_at = datetime('now')
             WHERE id = 1",
            params![mode, server_port.map(|p| p as i64)],
        ),
    }
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Apakah perangkat ini berperan sebagai Client (bukan Server Kasir)?
///
/// Parameters:
/// - `conn`: koneksi SQLite; boleh berupa DB uji minimal tanpa `app_runtime_config`.
///
/// Returns:
/// - `Ok(true)` untuk mode `client_pc`/`client_mobile`.
/// - `Ok(false)` untuk mode Server/standalone, baris id = 1 tidak ada, atau tabel tidak ada.
#[allow(dead_code)] // Consumed by T3.1/T3.2 (write guards on Client devices).
pub(crate) fn is_client_mode(conn: &Connection) -> Result<bool, String> {
    // DB uji minimal di modul command lain tidak punya tabel ini; perlakukan sebagai non-client
    // agar unit test mereka tidak ikut gagal.
    if !db::column_exists(conn, "app_runtime_config", "mode") {
        return Ok(false);
    }
    let mode: Option<String> = conn
        .query_row(
            "SELECT mode FROM app_runtime_config WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    Ok(matches!(
        mode.as_deref(),
        Some("client_mobile") | Some("client_pc")
    ))
}

/// Tolak operasi tulis dari perangkat Client agar perubahan data hanya terjadi di Server Kasir.
///
/// Parameters:
/// - `conn`: koneksi SQLite untuk memeriksa mode runtime.
///
/// Returns:
/// - `Ok(())` bila perangkat bukan Client.
/// - `Err(String)` berisi pesan Indonesia baku bila perangkat Client.
#[allow(dead_code)] // Consumed by T3.1/T3.2 (write guards on Client devices).
pub(crate) fn reject_client_write(conn: &Connection) -> Result<(), String> {
    if is_client_mode(conn)? {
        return Err("Perubahan ini hanya dapat dilakukan di Server Kasir.".to_string());
    }
    Ok(())
}

#[derive(Debug, Serialize)]
pub struct RuntimeConfig {
    pub mode: String,
    /// Platform hasil kompilasi (`android`/`desktop`), sumber kebenaran tunggal di Rust.
    pub platform_os: String,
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
    /// True bila tutorial onboarding sudah pernah diselesaikan/dilewati.
    pub onboarding_tutorial_completed: bool,
    /// True bila checklist setup di dashboard sudah disembunyikan pengguna.
    pub setup_checklist_dismissed: bool,
    /// Endpoint aktif pemenang pairing/failover di perangkat Client.
    pub active_endpoint_url: Option<String>,
    /// Kandidat endpoint tersimpan (JSON array aslinya tidak diekspos mentah).
    pub server_endpoints: Vec<String>,
    /// URL remote custom/named yang disimpan di mode Server.
    pub remote_url: Option<String>,
    /// Mode tunnel: `off`/`quick`/`named`/`custom`.
    pub tunnel_mode: String,
    /// True bila token tunnel tersimpan; token mentah TIDAK pernah dikirim ke JS.
    pub has_tunnel_token: bool,
    /// True bila Host harus mulai di tray (tanpa jendela utama) pada boot berikutnya.
    /// Berlaku setelah aplikasi dijalankan ulang; tray proses berjalan tidak berubah.
    pub headless_enabled: bool,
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
    /// Token pairing sekali pakai (dimasukkan juga ke `payload_json`).
    pub pairing_token: String,
    /// Kandidat IP Server (maksimal 3, fisik dulu) agar klien bisa mencoba berurutan.
    pub candidate_ips: Vec<String>,
    /// Semua endpoint yang dimasukkan ke QR (LAN dulu, lalu remote HTTPS), maksimal 6.
    pub endpoints: Vec<String>,
    /// URL remote aktif yang ikut dimasukkan ke QR (None bila tidak ada tunnel aktif).
    pub remote_url: Option<String>,
    /// URL health check untuk QR uji konektivitas (`http://<ip>:<port>/api/health`).
    pub health_url: String,
    /// Identitas stabil Server (UUID) untuk verifikasi bahwa klien terhubung ke server yang benar.
    pub server_id: String,
}

#[derive(Debug, Serialize)]
pub struct LanServerStatusView {
    pub running: bool,
    pub port: Option<u16>,
    pub local_ips: Vec<String>,
    pub primary_ip: Option<String>,
    pub connected_ws_clients: usize,
    pub paired_devices_count: i64,
    /// Adapter jaringan terperingkat (desktop) atau kosong (Android).
    pub interfaces: Vec<NetworkInterface>,
    /// Ringkasan percobaan masuk sejak QR terakhir untuk diagnosis firewall.
    pub inbound_attempts: InboundAttemptSummary,
    /// Pesan kegagalan start LAN Server terakhir, bila ada.
    pub last_lan_error: Option<String>,
    /// Status Cloudflare Tunnel (DTO aman tanpa token mentah).
    pub tunnel: TunnelStatusView,
}

/// Baca konfigurasi runtime untuk frontend.
///
/// Kolom endpoint/tunnel bersifat opsional pada DB uji minimal; bila belum ada,
/// dibaca sebagai `NULL` agar kompatibel dengan skema lama.
pub(crate) fn read_runtime_config(conn: &Connection) -> Result<RuntimeConfig, String> {
    db::ensure_runtime_config(conn);
    let has_table = db::column_exists(conn, "app_runtime_config", "mode");
    if !has_table {
        return Err("Tabel app_runtime_config tidak ditemukan".to_string());
    }
    let column_or_null = |name: &str| {
        if db::column_exists(conn, "app_runtime_config", name) {
            name.to_string()
        } else {
            "NULL".to_string()
        }
    };
    let active_url = column_or_null("active_endpoint_url");
    let endpoints_json = column_or_null("server_endpoints_json");
    let remote_url = column_or_null("remote_url");
    let tunnel_mode = column_or_null("tunnel_mode");
    let tunnel_token_flag = if db::column_exists(conn, "app_runtime_config", "tunnel_token") {
        "tunnel_token IS NOT NULL AND TRIM(tunnel_token) <> ''"
    } else {
        "0"
    };
    // Kolom headless hanya ada setelah toggle /jaringan pernah disimpan (DB lama: false).
    let headless_flag = if db::column_exists(conn, "app_runtime_config", "headless_enabled") {
        "headless_enabled != 0"
    } else {
        "0"
    };
    let query = format!(
        "SELECT mode, server_port, server_ip, device_id, device_name, paired_server_name,
                last_catalog_sync_at, session_expires_at,
                device_secret IS NOT NULL AND TRIM(device_secret) <> '',
                session_token IS NOT NULL AND TRIM(session_token) <> '', setup_completed,
                onboarding_tutorial_completed, setup_checklist_dismissed,
                {active_url}, {endpoints_json}, {remote_url}, {tunnel_mode}, {tunnel_token_flag},
                {headless_flag}
         FROM app_runtime_config WHERE id = 1"
    );
    conn.query_row(
        &query,
        [],
        |row| {
            let raw_endpoints: Option<String> = row.get(14)?;
            let server_endpoints = raw_endpoints
                .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
                .unwrap_or_default();
            let tunnel_mode: Option<String> = row.get(16)?;
            Ok(RuntimeConfig {
                mode: row.get(0)?,
                // Identitas platform dihitung saat kompilasi: satu-satunya sumber kebenaran.
                platform_os: if cfg!(target_os = "android") {
                    "android"
                } else {
                    "desktop"
                }
                .to_string(),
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
                onboarding_tutorial_completed: row.get::<_, i64>(11)? != 0,
                setup_checklist_dismissed: row.get::<_, i64>(12)? != 0,
                active_endpoint_url: row.get(13)?,
                server_endpoints,
                remote_url: row.get(15)?,
                tunnel_mode: tunnel_mode
                    .map(|value| value.trim().to_ascii_lowercase())
                    .filter(|value| !value.is_empty())
                    .unwrap_or_else(|| "off".to_string()),
                has_tunnel_token: row.get::<_, i64>(17)? != 0,
                headless_enabled: row.get::<_, i64>(18)? != 0,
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

/// Guard 1C: masuk/keluar mode `server` setelah setup butuh sesi admin aktif.
///
/// Parameters:
/// - `conn`: koneksi SQLite (membaca mode saat ini + `setup_completed`).
/// - `auth`: state sesi lokal; sesi anonim tidak dianggap admin.
/// - `target_mode`: mode tujuan (`standalone`/`server`/`client_pc`/`client_mobile`).
///
/// Returns:
/// - `Ok(())` bila perubahan tidak menyentuh Host, atau wizard belum selesai,
///   atau ada sesi admin aktif.
/// - `Err("Masuk sebagai admin untuk mengubah mode Host.")` bila butuh admin.
///
/// Side effects:
/// - Hanya SELECT; tidak mengubah DB.
pub(crate) fn guard_mode_change(
    conn: &Connection,
    auth: &AuthState,
    target_mode: &str,
) -> Result<(), String> {
    let target = target_mode.trim().to_ascii_lowercase();
    let row: Option<(String, i64)> = conn
        .query_row(
            "SELECT mode, setup_completed FROM app_runtime_config WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    // DB sangat lama tanpa kolom setup_completed: anggap sudah setup (aman).
    let (current, setup_completed) = row.unwrap_or_else(|| ("standalone".to_string(), 1));
    // Re-apply mode yang sama (mis. retry `server` dengan port baru) bukan
    // masuk/keluar Host, jadi tidak boleh butuh admin (first-run bind-recovery).
    if target == current {
        return Ok(());
    }
    let touches_host = target == "server" || current == "server";
    if !touches_host || setup_completed == 0 {
        return Ok(());
    }
    if require_admin_internal(auth).is_ok() {
        return Ok(());
    }
    Err("Masuk sebagai admin untuk mengubah mode Host.".to_string())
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

    // Tulis mode/port hanya di DB (apply_mode_db), lalu efek samping jaringan dijalankan
    // SETELAH commit dan di luar mutex DB.
    {
        let conn = state.0.lock().map_err(|e| e.to_string())?;
        guard_mode_change(&conn, auth.inner(), &mode)?;
        apply_mode_db(&conn, &mode, server_port, None)?;

        #[cfg(not(target_os = "android"))]
        if mode == "server" {
            db::apply_server_pragmas(&conn);
        }

        hydrate_if_client_pc(&conn, &auth, &mode);
    }

    // Baca konfigurasi terbaru setelah commit agar port yang dipakai start akurat.
    let config = {
        let conn = state.0.lock().map_err(|e| e.to_string())?;
        read_runtime_config(&conn)?
    };

    #[cfg(not(target_os = "android"))]
    if mode == "server" {
        // Server dinyalakan setelah commit; kegagalan prasyarat (mis. password default)
        // tidak membatalkan perubahan mode — halaman /jaringan menampilkan langkah gagal.
        let port = config.server_port.max(1) as u16;
        if let Err(e) = crate::lan_server::start_lan_server(&app, port) {
            eprintln!("LAN_SERVER: gagal start setelah set_runtime_mode: {e}");
        }
    } else {
        crate::lan_server::stop_lan_server(&app);
        // Mode keluar dari Host/Server: error server lama tidak relevan lagi.
        crate::lan_server::clear_last_lan_error(&app);
    }
    #[cfg(target_os = "android")]
    let _ = &app;

    Ok(config)
}

/// Baca `server_port` tersimpan dari `app_runtime_config` (read-only).
///
/// Parameters:
/// - `conn`: koneksi SQLite dengan tabel `app_runtime_config`.
///
/// Returns:
/// - `server_port` baris id = 1, atau 8080 bila baris/tabel tidak terbaca.
///
/// Side effects: hanya SELECT; `server_port` tidak pernah ditulis. Dipakai
/// control endpoint (`POST /start`) yang wajib bebas tulisan DB.
pub(crate) fn read_server_port(conn: &Connection) -> i64 {
    conn.query_row(
        "SELECT server_port FROM app_runtime_config WHERE id = 1",
        [],
        |row| row.get::<_, i64>(0),
    )
    .unwrap_or(8080)
}

/// Baca `server_instance_id` yang SUDAH ada tanpa membuat baru (read-only).
///
/// Parameters:
/// - `conn`: koneksi SQLite dengan tabel `app_runtime_config`.
///
/// Returns:
/// - `Ok(String)`: UUID identitas Server yang tersimpan (ter-trim).
/// - `Err(String)`: pesan Indonesia baku bila identitas belum ada.
///
/// Side effects: hanya SELECT; tidak memanggil `ensure_server_instance_id`
/// sehingga tidak pernah menulis kolom `server_instance_id`.
#[cfg(not(target_os = "android"))]
pub(crate) fn read_server_instance_id(conn: &Connection) -> Result<String, String> {
    let existing: Option<String> = conn
        .query_row(
            "SELECT server_instance_id FROM app_runtime_config WHERE id = 1",
            [],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()
        .map_err(|e| format!("baca server_instance_id gagal: {e}"))?
        .flatten();
    existing
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
        .ok_or_else(|| "Jalankan aplikasi sekali untuk menyiapkan identitas server.".to_string())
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

/// Status LAN Server untuk control endpoint lokal (`GET /status`).
///
/// Read-only: hanya membaca state server, adapter, dan tunnel.
pub(crate) fn build_status(app: &AppHandle) -> LanServerStatusView {
    let running_port = running_port(app);

    // `last_lan_error` hanya relevan di mode server; Client PC tidak boleh
    // menampilkan error server basi dari mode sebelumnya.
    let runtime_mode = app
        .try_state::<DbState>()
        .and_then(|state| {
            let conn = state.0.lock().ok()?;
            Some(read_runtime_mode(&conn))
        })
        .unwrap_or_else(|| "standalone".to_string());

    // Desktop: deteksi adapter sekali, lalu turunkan `local_ips`/`primary_ip` dari hasil
    // yang sama agar ketiga field (interfaces, local_ips, primary_ip) selalu konsisten.
    #[cfg(not(target_os = "android"))]
    let (interfaces, local_ips, primary_ip, inbound_attempts, last_lan_error) = {
        let interfaces = crate::lan_server::detect_ranked_interfaces();
        let local_ips: Vec<String> = interfaces.iter().map(|iface| iface.ip.clone()).collect();
        let primary_ip = local_ips.first().cloned();
        let (inbound_attempts, last_lan_error) =
            match app.try_state::<crate::lan_server::LanServerState>() {
                Some(state) => (state.inbound_attempts_summary(), state.last_error()),
                None => (InboundAttemptSummary::default(), None),
            };
        (
            interfaces,
            local_ips,
            primary_ip,
            inbound_attempts,
            visible_last_lan_error(&runtime_mode, last_lan_error),
        )
    };

    // Android: tidak ada LAN Server/tunnel; kembalikan default aman eksplisit.
    #[cfg(target_os = "android")]
    let (interfaces, local_ips, primary_ip, inbound_attempts, last_lan_error) = (
        Vec::new(),
        Vec::new(),
        None,
        InboundAttemptSummary::default(),
        None,
    );
    #[cfg(target_os = "android")]
    let tunnel = {
        let mut view = TunnelStatusView::default();
        view.mode = "off".to_string();
        view.status = "stopped".to_string();
        view
    };

    #[cfg(not(target_os = "android"))]
    let tunnel = {
        let state = app.state::<DbState>();
        let locked = state.0.lock();
        match locked {
            Ok(conn) => crate::lan_server::tunnel::build_tunnel_status(app, &conn),
            Err(_) => TunnelStatusView {
                mode: "off".to_string(),
                status: "stopped".to_string(),
                ..TunnelStatusView::default()
            },
        }
    };

    LanServerStatusView {
        running: running_port.is_some(),
        port: running_port,
        local_ips,
        primary_ip,
        connected_ws_clients: connected_ws_clients(app),
        paired_devices_count: paired_devices_count(app),
        interfaces,
        inbound_attempts,
        last_lan_error,
        tunnel,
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
            // Client PC / standalone tidak boleh membuka port server.
            ensure_server_mode(&conn)?;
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
        // Stop eksplisit pengguna: bersihkan juga proses MikroKas yatim di port
        // server agar port benar-benar bebas untuk start berikutnya.
        let _terminated = crate::lan_server::stop_lan_server_thorough(&app);
    }
    Ok(build_status(&app))
}

/// Simpan konfigurasi akses remote (mode, URL, token) ke DB baris id = 1.
///
/// Parameters:
/// - `conn`: koneksi SQLite dengan tabel `app_runtime_config`.
/// - `mode`: `off` | `quick` | `named` | `custom` (case-insensitive).
/// - `remote_url`: URL origin HTTP(S) opsional; wajib untuk `named`/`custom`.
/// - `tunnel_token`: token tunnel; hanya ditimpa bila non-kosong.
/// - `clear_tunnel_token`: bila true (dan tidak ada token baru), token dihapus.
///
/// Returns:
/// - `Ok(())` bila validasi dan UPDATE berhasil.
/// - `Err(String)` bila mode/URL invalid atau penulisan DB gagal.
///
/// Side effects: menulis `tunnel_mode`, `remote_url`, dan mungkin `tunnel_token`.
#[cfg(not(target_os = "android"))]
pub(crate) fn save_remote_access_config_db(
    conn: &Connection,
    mode: &str,
    remote_url: Option<&str>,
    tunnel_token: Option<&str>,
    clear_tunnel_token: bool,
) -> Result<(), String> {
    let mode = mode.trim().to_ascii_lowercase();
    if !matches!(mode.as_str(), "off" | "quick" | "named" | "custom") {
        return Err(format!(
            "Mode tunnel tidak valid: {mode}. Pilih off, quick, named, atau custom."
        ));
    }
    let validated_url = match remote_url {
        Some(raw) => Some(crate::lan_server::tunnel::validate_remote_url(raw)?),
        None => None,
    };
    if matches!(mode.as_str(), "named" | "custom") && validated_url.is_none() {
        return Err(format!("Mode {mode} memerlukan remote_url yang valid."));
    }
    db::ensure_runtime_config(conn);
    // Token tidak pernah dikirim ke frontend; hanya status keberadaannya yang diekspos.
    if let Some(token) = tunnel_token.map(str::trim).filter(|value| !value.is_empty()) {
        conn.execute(
            "UPDATE app_runtime_config
             SET tunnel_mode = ?1, remote_url = ?2, tunnel_token = ?3,
                 updated_at = datetime('now')
             WHERE id = 1",
            params![mode, validated_url, token],
        )
    } else if clear_tunnel_token {
        conn.execute(
            "UPDATE app_runtime_config
             SET tunnel_mode = ?1, remote_url = ?2, tunnel_token = NULL,
                 updated_at = datetime('now')
             WHERE id = 1",
            params![mode, validated_url],
        )
    } else {
        // Tanpa token baru dan tanpa permintaan hapus, token lama dipertahankan.
        conn.execute(
            "UPDATE app_runtime_config
             SET tunnel_mode = ?1, remote_url = ?2, updated_at = datetime('now')
             WHERE id = 1",
            params![mode, validated_url],
        )
    }
    .map_err(|e| format!("Gagal menyimpan konfigurasi tunnel: {e}"))?;
    Ok(())
}

/// Pasang biner cloudflared resmi ke direktori data aplikasi (tanpa cek admin).
///
/// Parameters:
/// - `app`: handle aplikasi untuk resolver/penyimpanan biner dan status tunnel.
///
/// Returns:
/// - `Ok(TunnelStatusView)` status tunnel terbaru setelah biner tersedia.
/// - `Err(String)` bila unduhan/pemasangan gagal.
///
/// Side effects: mengunduh dan menulis `<app_data>/bin/cloudflared` bila belum ada.
#[cfg(not(target_os = "android"))]
pub(crate) async fn ensure_cloudflared_internal(
    app: &AppHandle,
) -> Result<TunnelStatusView, String> {
    let _installed_path = crate::lan_server::tunnel::ensure_cloudflared_binary(app).await?;
    tunnel_status_internal(app)
}

/// Pasang biner cloudflared resmi ke direktori data aplikasi (admin only).
#[tauri::command]
pub async fn ensure_cloudflared_binary(
    app: AppHandle,
    auth: State<'_, AuthState>,
) -> Result<TunnelStatusView, String> {
    require_admin(&auth)?;
    #[cfg(not(target_os = "android"))]
    {
        ensure_cloudflared_internal(&app).await
    }
    #[cfg(target_os = "android")]
    {
        let _ = app;
        Err("Cloudflare Tunnel hanya tersedia di desktop".to_string())
    }
}

/// Status tunnel terkini tanpa memerlukan sesi admin (internal).
///
/// Parameters:
/// - `app`: handle aplikasi (akses `DbState` + state tunnel).
///
/// Returns:
/// - `Ok(TunnelStatusView)` DTO aman tanpa token mentah.
/// - `Err(String)` bila state database belum siap atau lock gagal.
///
/// Side effects: hanya membaca DB. `build_tunnel_status` boleh membersihkan
/// child cloudflared yang sudah keluar dari state runtime.
#[cfg(not(target_os = "android"))]
pub(crate) fn tunnel_status_internal(app: &AppHandle) -> Result<TunnelStatusView, String> {
    let state = app
        .try_state::<DbState>()
        .ok_or_else(|| "state database belum siap".to_string())?;
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    Ok(crate::lan_server::tunnel::build_tunnel_status(app, &conn))
}

/// Simpan konfigurasi tunnel lalu hentikan proses lama (internal, tanpa AuthState).
///
/// Parameters:
/// - `app`: handle aplikasi.
/// - `mode`: `off`/`quick`/`named`/`custom`.
/// - `remote_url`: URL untuk `named`/`custom`.
/// - `tunnel_token`: token named tunnel (opsional; token lama dipertahankan bila kosong).
/// - `clear_tunnel_token`: hapus token tersimpan bila tidak ada token baru.
///
/// Returns:
/// - `Ok(TunnelStatusView)` status setelah konfigurasi tersimpan (tunnel berhenti).
/// - `Err(String)` bila validasi/penulisan DB gagal.
///
/// Side effects:
/// - Menulis kolom `tunnel_mode`, `remote_url`, dan mungkin `tunnel_token` pada
///   `app_runtime_config` baris id = 1. Ini konfigurasi tunnel, BUKAN data toko.
/// - Mematikan child cloudflared lama (`tunnel::stop_tunnel`) dan mengatur mode runtime.
///
/// Dipakai command Tauri (sesi admin) dan control endpoint lokal (token kontrol).
#[cfg(not(target_os = "android"))]
pub(crate) fn save_remote_config_internal(
    app: &AppHandle,
    mode: &str,
    remote_url: Option<&str>,
    tunnel_token: Option<&str>,
    clear_tunnel_token: bool,
) -> Result<TunnelStatusView, String> {
    let state = app
        .try_state::<DbState>()
        .ok_or_else(|| "state database belum siap".to_string())?;
    {
        let conn = state.0.lock().map_err(|e| e.to_string())?;
        save_remote_access_config_db(&conn, mode, remote_url, tunnel_token, clear_tunnel_token)?;
    }
    // Konfigurasi berubah: proses lama harus dimatikan sebelum status dibaca.
    let normalized_mode = mode.trim().to_ascii_lowercase();
    crate::lan_server::tunnel::stop_tunnel(app);
    crate::lan_server::tunnel::set_runtime_mode(app, &normalized_mode);
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    Ok(crate::lan_server::tunnel::build_tunnel_status(app, &conn))
}

/// Jalankan tunnel pada port LAN Server aktif memakai konfigurasi tersimpan (internal).
///
/// Parameters:
/// - `app`: handle aplikasi.
/// - `mode`: override mode opsional; `None` memakai `tunnel_mode` dari DB.
///
/// Returns:
/// - `Ok(TunnelStatusView)` status setelah tunnel dijalankan.
/// - `Err(String)` bila LAN Server belum berjalan atau cloudflared gagal mulai.
///
/// Side effects: menjalankan child cloudflared / menandai status runtime (lihat
/// `tunnel::start_tunnel`); tidak menulis DB.
#[cfg(not(target_os = "android"))]
pub(crate) async fn start_remote_tunnel_internal(
    app: &AppHandle,
    mode: Option<&str>,
) -> Result<TunnelStatusView, String> {
    let active_port = app
        .try_state::<crate::lan_server::LanServerHandle>()
        .and_then(|handle| handle.running_port())
        .ok_or_else(|| "LAN Server belum berjalan. Nyalakan Server terlebih dahulu.".to_string())?;
    let (configured_mode, remote_url, tunnel_token) = {
        let state = app
            .try_state::<DbState>()
            .ok_or_else(|| "state database belum siap".to_string())?;
        let conn = state.0.lock().map_err(|e| e.to_string())?;
        let config = crate::lan_server::tunnel::read_tunnel_db_config(&conn)?;
        (config.mode, config.remote_url, config.tunnel_token)
    };
    let requested_mode = mode
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty())
        .unwrap_or(configured_mode);
    // Quick/named butuh biner cloudflared. Pasang otomatis bila belum ada agar
    // TUI/CLI `tunnel start` tidak harus memanggil tombol "Pasang" terpisah.
    let normalized_mode = requested_mode.trim().to_ascii_lowercase();
    if matches!(normalized_mode.as_str(), "quick" | "named")
        && crate::lan_server::tunnel::resolve_cloudflared_binary(app).is_none()
    {
        crate::lan_server::tunnel::ensure_cloudflared_binary(app)
            .await
            .map_err(|e| {
                format!(
                    "Cloudflare Tunnel belum terpasang dan pemasangan otomatis gagal: {e}. \
                     Pasang cloudflared manual ke PATH atau ulangi setelah koneksi internet stabil."
                )
            })?;
    }
    crate::lan_server::tunnel::start_tunnel(
        app,
        &requested_mode,
        active_port,
        remote_url,
        tunnel_token,
    )
    .await
}

/// Hentikan tunnel aktif lalu kembalikan status terbaru (internal, tanpa AuthState).
///
/// Returns:
/// - `Ok(TunnelStatusView)` status setelah proses dihentikan.
/// - `Err(String)` bila state database tidak bisa dibaca.
///
/// Side effects: mematikan child cloudflared (`tunnel::stop_tunnel`).
#[cfg(not(target_os = "android"))]
pub(crate) fn stop_remote_tunnel_internal(app: &AppHandle) -> Result<TunnelStatusView, String> {
    crate::lan_server::tunnel::stop_tunnel(app);
    tunnel_status_internal(app)
}

/// Jalankan remote tunnel pada port LAN Server yang sedang aktif (admin only).
#[tauri::command]
pub async fn start_remote_tunnel(
    app: AppHandle,
    state: State<'_, DbState>,
    auth: State<'_, AuthState>,
    mode: Option<String>,
) -> Result<TunnelStatusView, String> {
    require_admin(&auth)?;
    #[cfg(not(target_os = "android"))]
    {
        let _ = state;
        start_remote_tunnel_internal(&app, mode.as_deref()).await
    }
    #[cfg(target_os = "android")]
    {
        let _ = (app, state, mode);
        Err("Remote tunnel hanya tersedia di desktop".to_string())
    }
}

/// Hentikan proses remote tunnel yang sedang berjalan (admin only).
#[tauri::command]
pub fn stop_remote_tunnel(
    app: AppHandle,
    state: State<'_, DbState>,
    auth: State<'_, AuthState>,
) -> Result<TunnelStatusView, String> {
    require_admin(&auth)?;
    #[cfg(not(target_os = "android"))]
    {
        let _ = state;
        stop_remote_tunnel_internal(&app)
    }
    #[cfg(target_os = "android")]
    {
        let _ = (app, state);
        Err("Remote tunnel hanya tersedia di desktop".to_string())
    }
}

/// Tulis pilihan headless (tray) ke `app_runtime_config` baris id = 1.
///
/// Parameters:
/// - `conn`: koneksi SQLite dengan tabel `app_runtime_config`.
/// - `enabled`: `true` → Host mulai di tray pada boot berikutnya.
///
/// Returns:
/// - `Ok(())` bila kolom dipastikan ada dan UPDATE berhasil.
/// - `Err(String)` bila penulisan DB gagal (baris id = 1 hilang, DB read-only).
///
/// Side effects:
/// - `ensure_column` (idempotent) untuk `headless_enabled`.
/// - `UPDATE app_runtime_config SET headless_enabled, updated_at`.
pub(crate) fn set_headless_enabled_db(conn: &Connection, enabled: bool) -> Result<(), String> {
    db::ensure_column(
        conn,
        "app_runtime_config",
        "headless_enabled",
        "INTEGER NOT NULL DEFAULT 0",
    );
    let updated = conn
        .execute(
            "UPDATE app_runtime_config SET headless_enabled = ?1, updated_at = datetime('now')
             WHERE id = 1",
            params![if enabled { 1i64 } else { 0i64 }],
        )
        .map_err(|e| format!("Gagal menyimpan pengaturan headless: {e}"))?;
    if updated == 0 {
        return Err("baris app_runtime_config id = 1 tidak ditemukan".to_string());
    }
    Ok(())
}

/// Simpan toggle "Jalankan Host di tray (headless)" dari halaman /jaringan (admin only).
///
/// Parameters:
/// - `app`: handle aplikasi untuk mengakses `DbState`.
/// - `auth`: sesi lokal; wajib admin aktif.
/// - `enabled`: nilai toggle.
///
/// Returns:
/// - `Ok(())` bila tersimpan.
/// - `Err(String)` bila bukan admin atau penulisan DB gagal.
///
/// Side effects:
/// - Menulis `headless_enabled`/`updated_at`. Tray proses yang sedang berjalan
///   tidak berubah: nilai baru berlaku saat aplikasi dijalankan ulang, karena
///   tray dan perilaku tutup-jendela ditentukan sekali saat boot.
#[tauri::command]
pub fn set_headless_enabled(
    app: AppHandle,
    auth: State<AuthState>,
    enabled: bool,
) -> Result<(), String> {
    require_admin(&auth)?;
    let state = app.state::<DbState>();
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    set_headless_enabled_db(&conn, enabled)
}

/// Simpan pengaturan akses remote tanpa mengirim token mentah ke frontend (admin only).
#[tauri::command]
pub fn save_remote_access_config(
    app: AppHandle,
    state: State<'_, DbState>,
    auth: State<'_, AuthState>,
    mode: String,
    remote_url: Option<String>,
    tunnel_token: Option<String>,
    clear_tunnel_token: Option<bool>,
) -> Result<TunnelStatusView, String> {
    require_admin(&auth)?;
    #[cfg(not(target_os = "android"))]
    {
        let _ = state;
        save_remote_config_internal(
            &app,
            &mode,
            remote_url.as_deref(),
            tunnel_token.as_deref(),
            clear_tunnel_token.unwrap_or(false),
        )
    }
    #[cfg(target_os = "android")]
    {
        let _ = (app, state, mode, remote_url, tunnel_token, clear_tunnel_token);
        Err("Konfigurasi remote tunnel hanya tersedia di desktop".to_string())
    }
}

#[tauri::command]
pub fn generate_pairing_qr(
    app: AppHandle,
    state: State<DbState>,
    auth: State<AuthState>,
    server_ip: Option<String>,
) -> Result<PairingQrResponse, String> {
    #[cfg(not(target_os = "android"))]
    {
        return generate_pairing_qr_desktop(&app, state.inner(), auth.inner(), server_ip);
    }
    #[cfg(target_os = "android")]
    {
        let _ = (app, state, auth, server_ip);
        Err("QR pairing hanya tersedia pada mode Server di desktop".into())
    }
}

/// Validasi IP Server pilihan untuk QR pairing (murni, tanpa I/O).
///
/// Parameters:
/// - `ip`: teks IP yang diminta pengguna (boleh kosong untuk memakai peringkat teratas).
/// - `detected`: adapter hasil `detect_ranked_interfaces()`.
///
/// Returns:
/// - `Ok(String)`: IP ter-trim bila ada di `detected`, atau IPv4 privat valid
///   (RFC1918 `10/8`, `172.16/12`, `192.168/16`, atau CGNAT `100.64/10`).
/// - `Err(String)`: IP tidak valid, loopback, unspecified, link-local, multicast,
///   broadcast, publik, IPv6, atau teks rusak.
#[cfg(not(target_os = "android"))]
fn validate_selected_server_ip(ip: &str, detected: &[NetworkInterface]) -> Result<String, String> {
    let trimmed = ip.trim();
    if trimmed.is_empty() {
        return Err("IP server tidak boleh kosong".to_string());
    }
    // IP yang benar-benar terdeteksi pada adapter perangkat selalu diterima.
    if detected.iter().any(|iface| iface.ip == trimmed) {
        return Ok(trimmed.to_string());
    }
    let addr =
        Ipv4Addr::from_str(trimmed).map_err(|_| format!("IP tidak valid: {trimmed}"))?;
    if is_allowed_private_override(addr) {
        Ok(trimmed.to_string())
    } else {
        Err(format!("IP {trimmed} bukan IP privat LAN yang diizinkan"))
    }
}

/// True bila `addr` termasuk rentang IPv4 privat yang aman dipakai LAN (RFC1918/CGNAT).
#[cfg(not(target_os = "android"))]
fn is_allowed_private_override(addr: Ipv4Addr) -> bool {
    // Tolak alamat khusus yang tidak masuk akal sebagai IP Server LAN.
    if addr.is_loopback()
        || addr.is_unspecified()
        || addr.is_link_local()
        || addr.is_multicast()
        || addr.is_broadcast()
    {
        return false;
    }
    let octets = addr.octets();
    let rfc1918 = octets[0] == 10
        || (octets[0] == 172 && (16..=31).contains(&octets[1]))
        || (octets[0] == 192 && octets[1] == 168);
    // CGNAT 100.64.0.0/10 (second octet 64..=127) lazim pada jaringan toko/ISP.
    let cgnat = octets[0] == 100 && (64..=127).contains(&octets[1]);
    rfc1918 || cgnat
}

/// Susun endpoint QR: maksimal 3 LAN URL lebih dulu, lalu URL remote sekali.
///
/// Parameters:
/// - `lan_ips`: kandidat IP LAN hasil `select_candidate_ips`.
/// - `port`: port LAN Server aktif.
/// - `remote_url`: URL eksternal aktif bila ada (sudah tervalidasi).
///
/// Returns:
/// - `Vec<String>` URL unik dengan LAN di depan, maksimal
///   [`crate::lan_client::MAX_ENDPOINT_CANDIDATES`] entri.
///
/// Side effects: tidak ada; fungsi murni untuk unit test dan QR payload.
#[cfg(not(target_os = "android"))]
pub(crate) fn build_qr_endpoints(
    lan_ips: &[String],
    port: i64,
    remote_url: Option<&str>,
) -> Vec<String> {
    let cap = crate::lan_client::MAX_ENDPOINT_CANDIDATES;
    let mut out: Vec<String> = Vec::new();
    for ip in lan_ips {
        let ip = ip.trim();
        if ip.is_empty() {
            continue;
        }
        let url = format!("http://{}:{}", ip, port);
        if !out.contains(&url) {
            out.push(url);
            if out.len() >= 3 {
                break;
            }
        }
    }
    if out.len() < cap {
        if let Some(url) = remote_url.map(str::trim).map(|raw| raw.trim_end_matches('/')) {
            if !url.is_empty() && !out.iter().any(|existing| existing == url) {
                out.push(url.to_string());
            }
        }
    }
    out
}

#[cfg(not(target_os = "android"))]
fn generate_pairing_qr_desktop(
    app: &AppHandle,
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

    let interfaces = crate::lan_server::detect_ranked_interfaces();
    let selected_ip = match server_ip.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(ip) => validate_selected_server_ip(ip, &interfaces)?,
        None => interfaces
            .first()
            .map(|iface| iface.ip.clone())
            .ok_or_else(|| "Tidak ada IPv4 LAN aktif yang terdeteksi".to_string())?,
    };

    let conn = state.0.lock().map_err(|e| e.to_string())?;
    db::ensure_runtime_config(&conn);
    // Identitas server wajib ada agar klien bisa memverifikasi server yang benar.
    let server_id = db::ensure_server_instance_id(&conn)?;
    let configured_port: i64 = conn
        .query_row("SELECT server_port FROM app_runtime_config WHERE id = 1", [], |row| {
            row.get(0)
        })
        .unwrap_or(8080);
    // Port aktif yang sedang berjalan menang atas DB: setelah fallback port,
    // QR/health_url/endpoints wajib menunjuk listener yang benar-benar hidup.
    let port: i64 = running_port(app)
        .map(i64::from)
        .unwrap_or(configured_port);

    let (pairing_token, expires_at) = crate::lan_server::auth::create_pairing_token(
        &conn,
        user_id,
        crate::lan_server::auth::PAIRING_TTL_SECONDS,
    )
    .map_err(|e| e.message)?;
    // URL eksternal aktif diambil dari status tunnel live; mode custom memakai
    // remote_url tersimpan walaupun tidak ada child process cloudflared.
    let tunnel_view = crate::lan_server::tunnel::build_tunnel_status(app, &conn);
    let active_remote_url = if tunnel_view.status == "running" {
        tunnel_view.public_url.clone()
    } else if tunnel_view.mode == "custom" {
        tunnel_view.remote_url.clone()
    } else {
        None
    };
    drop(conn);

    // Kandidat IP: pilihan pengguna lebih dulu, lalu fisik, lalu adapter virtual (maks 3).
    let candidate_ips = crate::lan_server::select_candidate_ips(&interfaces, Some(&selected_ip), 3);
    let endpoints = build_qr_endpoints(&candidate_ips, port, active_remote_url.as_deref());
    let health_url = format!("http://{}:{}/api/health", selected_ip, port);

    let payload = serde_json::json!({
        "app": "mikrokas",
        "server_ip": selected_ip,
        "port": port,
        "pairing_token": pairing_token,
        "candidates": &candidate_ips,
        "endpoints": &endpoints,
        "remote_url": &active_remote_url,
        "server_id": &server_id,
    });
    let payload_json = serde_json::to_string(&payload).map_err(|e| e.to_string())?;
    let qr_png_base64 = crate::qris::generate_qr_image_base64(&payload_json)
        .map_err(|e| format!("Gagal membuat QR: {e:?}"))?;

    // QR baru = baseline baru: buang hitungan percobaan pra-QR agar diagnosis firewall bersih.
    if let Some(lan_state) = app.try_state::<crate::lan_server::LanServerState>() {
        lan_state.reset_inbound_attempts();
    }

    Ok(PairingQrResponse {
        payload_json,
        qr_png_base64,
        expires_at,
        ttl_seconds: crate::lan_server::auth::PAIRING_TTL_SECONDS,
        server_ip: selected_ip,
        port,
        pairing_token,
        candidate_ips,
        endpoints,
        remote_url: active_remote_url,
        health_url,
        server_id,
    })
}

/// Bangun payload QR pairing untuk control endpoint lokal (`GET /qr`).
///
/// Parameters:
/// - `app`: handle aplikasi (akses `DbState` dan status tunnel live).
///
/// Returns:
/// - `Ok(PairingQrResponse)`: payload QR + PNG base64 + endpoint.
/// - `Err(String)`: tidak ada IP LAN, `server_instance_id` belum ada, atau
///   pembuatan token/QR gagal.
///
/// Side effects:
/// - Hanya SELECT untuk identitas server & port (TIDAK memanggil
///   `ensure_server_instance_id`).
/// - Menulis satu token pairing sementara (`lan_pairing_tokens`, TTL 5 menit)
///   dan me-reset hitungan percobaan masuk pra-QR (state memori).
#[cfg(not(target_os = "android"))]
pub fn generate_pairing_qr_control(app: &AppHandle) -> Result<PairingQrResponse, String> {
    let interfaces = crate::lan_server::detect_ranked_interfaces();
    let selected_ip = interfaces
        .first()
        .map(|iface| iface.ip.clone())
        .ok_or_else(|| "Tidak ada IPv4 LAN aktif yang terdeteksi".to_string())?;

    let state = app.state::<DbState>();
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    // Read-only: CLI tidak boleh menyiapkan identitas server sendiri.
    let server_id = read_server_instance_id(&conn)?;
    let configured_port = read_server_port(&conn);
    // Utamakan port server yang benar-benar berjalan (mis. hasil fallback port).
    let port: i64 = running_port(app)
        .map(i64::from)
        .unwrap_or(configured_port);
    let (pairing_token, expires_at) = crate::lan_server::auth::create_pairing_token(
        &conn,
        None,
        crate::lan_server::auth::PAIRING_TTL_SECONDS,
    )
    .map_err(|e| e.message)?;
    let tunnel_view = crate::lan_server::tunnel::build_tunnel_status(app, &conn);
    let active_remote_url = if tunnel_view.status == "running" {
        tunnel_view.public_url.clone()
    } else if tunnel_view.mode == "custom" {
        tunnel_view.remote_url.clone()
    } else {
        None
    };
    drop(conn);

    let candidate_ips = crate::lan_server::select_candidate_ips(&interfaces, Some(&selected_ip), 3);
    let endpoints = build_qr_endpoints(&candidate_ips, port, active_remote_url.as_deref());
    let health_url = format!("http://{}:{}/api/health", selected_ip, port);

    let payload = serde_json::json!({
        "app": "mikrokas",
        "server_ip": selected_ip,
        "port": port,
        "pairing_token": pairing_token,
        "candidates": &candidate_ips,
        "endpoints": &endpoints,
        "remote_url": &active_remote_url,
        "server_id": &server_id,
    });
    let payload_json = serde_json::to_string(&payload).map_err(|e| e.to_string())?;
    let qr_png_base64 = crate::qris::generate_qr_image_base64(&payload_json)
        .map_err(|e| format!("Gagal membuat QR: {e:?}"))?;

    // QR baru = baseline baru, sama seperti jalur GUI.
    if let Some(lan_state) = app.try_state::<crate::lan_server::LanServerState>() {
        lan_state.reset_inbound_attempts();
    }

    Ok(PairingQrResponse {
        payload_json,
        qr_png_base64,
        expires_at,
        ttl_seconds: crate::lan_server::auth::PAIRING_TTL_SECONDS,
        server_ip: selected_ip,
        port,
        pairing_token,
        candidate_ips,
        endpoints,
        remote_url: active_remote_url,
        health_url,
        server_id,
    })
}

/// Ganti `server_instance_id` Server dengan UUID v4 baru (desktop only).
///
/// Parameters:
/// - `conn`: koneksi SQLite; tabel/baris `app_runtime_config` dipastikan ada lebih dulu.
///
/// Returns:
/// - `Ok(String)`: UUID v4 baru yang sudah dipersist ke baris id = 1.
/// - `Err(String)`: baris config tidak ada atau penulisan gagal.
///
/// Side effects:
/// - `ensure_setup_state` (idempotent) lalu `UPDATE app_runtime_config.server_instance_id`.
#[cfg(not(target_os = "android"))]
pub(crate) fn regenerate_server_instance_id_db(conn: &Connection) -> Result<String, String> {
    db::ensure_setup_state(conn);
    let new_id = uuid::Uuid::new_v4().to_string();
    let updated = conn
        .execute(
            "UPDATE app_runtime_config SET server_instance_id = ?1, updated_at = datetime('now')
             WHERE id = 1",
            params![new_id],
        )
        .map_err(|e| format!("simpan server_instance_id gagal: {e}"))?;
    if updated == 0 {
        return Err("baris app_runtime_config id = 1 tidak ditemukan".to_string());
    }
    Ok(new_id)
}

/// Regenerasi identitas Server dari halaman /jaringan (admin only).
///
/// Returns:
/// - `Ok(String)`: UUID v4 baru.
/// - `Err(String)`: bukan admin, atau dipanggil di Android (tidak didukung).
#[tauri::command]
pub fn regenerate_server_instance_id(
    state: State<DbState>,
    auth: State<AuthState>,
) -> Result<String, String> {
    require_admin(&auth)?;
    #[cfg(not(target_os = "android"))]
    {
        let conn = state.0.lock().map_err(|e| e.to_string())?;
        regenerate_server_instance_id_db(&conn)
    }
    #[cfg(target_os = "android")]
    {
        let _ = state;
        Err("Identitas server hanya tersedia pada perangkat desktop.".to_string())
    }
}

/// Query daftar perangkat terpasang yang belum dicabut (`revoked_at IS NULL`).
///
/// Parameters:
/// - `conn`: koneksi SQLite dengan tabel `lan_paired_devices`.
///
/// Returns:
/// - `Ok(Vec<PairedDevice>)` urut `last_seen_at DESC`; semua `connected = false`
///   (pemanggil mengisi status live dari registry WebSocket).
/// - `Err(String)` bila query gagal.
///
/// Side effects: hanya SELECT; perangkat yang sudah dicabut tidak dikembalikan.
fn query_paired_devices(conn: &Connection) -> Result<Vec<PairedDevice>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT device_id, device_name, device_type, last_ip, last_seen_at,
                    revoked_at, created_at
             FROM lan_paired_devices
             WHERE revoked_at IS NULL
             ORDER BY last_seen_at DESC, created_at DESC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| {
            Ok(PairedDevice {
                device_id: row.get(0)?,
                device_name: row.get(1)?,
                device_type: row.get(2)?,
                last_ip: row.get(3)?,
                last_seen_at: row.get(4)?,
                revoked_at: row.get(5)?,
                created_at: row.get(6)?,
                connected: false,
            })
        })
        .map_err(|e| e.to_string())?;

    let mut devices = Vec::new();
    for row in rows {
        devices.push(row.map_err(|e| e.to_string())?);
    }
    Ok(devices)
}

#[tauri::command]
pub fn list_paired_devices(
    app: AppHandle,
    auth: State<AuthState>,
) -> Result<Vec<PairedDevice>, String> {
    require_admin_when_logged_in(auth.inner())?;
    let state = app.state::<DbState>();
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    let mut devices = query_paired_devices(&conn)?;
    for device in &mut devices {
        device.connected = is_device_connected(&app, &device.device_id);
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

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use super::{
        apply_firewall_rule, apply_mode_db, ensure_server_mode, guard_mode_change, is_client_mode,
        platform_name, query_paired_devices, read_runtime_config, read_runtime_mode,
        read_server_instance_id, read_server_port, regenerate_server_instance_id_db,
        reject_client_write, server_mode_guard, set_headless_enabled_db,
        validate_selected_server_ip, visible_last_lan_error, SERVER_MODE_REQUIRED,
    };
    use crate::commands::user_cmd::{AuthState, User};
    use crate::lan_types::NetworkInterface;
    use rusqlite::{params, Connection};
    use std::sync::Mutex;

    /// DB uji minimal dengan skema `app_runtime_config` lengkap (kolom Slice 1 disertakan).
    fn test_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE app_runtime_config (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                mode TEXT NOT NULL DEFAULT 'standalone'
                    CHECK (mode IN ('standalone', 'server', 'client_pc', 'client_mobile')),
                server_port INTEGER NOT NULL DEFAULT 8080,
                server_ip TEXT,
                device_id TEXT NOT NULL,
                device_name TEXT NOT NULL,
                device_secret TEXT,
                paired_server_name TEXT,
                session_token TEXT,
                cached_user_json TEXT,
                session_expires_at TEXT,
                last_catalog_sync_at TEXT,
                updated_at TEXT NOT NULL DEFAULT (datetime('now')),
                setup_completed INTEGER NOT NULL DEFAULT 0,
                server_instance_id TEXT,
                onboarding_tutorial_completed INTEGER NOT NULL DEFAULT 0,
                setup_checklist_dismissed INTEGER NOT NULL DEFAULT 0,
                server_endpoints_json TEXT,
                active_endpoint_url TEXT,
                remote_url TEXT,
                tunnel_mode TEXT,
                tunnel_token TEXT
            );",
        )
        .unwrap();
        conn
    }

    /// Sisipkan baris id = 1 dengan mode tertentu (kolom lain memakai default).
    fn insert_row(conn: &Connection, mode: &str) {
        conn.execute(
            "INSERT INTO app_runtime_config (id, mode, device_id, device_name)
             VALUES (1, ?1, 'dev-test', 'Perangkat Uji')",
            params![mode],
        )
        .unwrap();
    }

    /// Baca (mode, server_port, server_ip) baris id = 1.
    fn read_row(conn: &Connection) -> (String, i64, Option<String>) {
        conn.query_row(
            "SELECT mode, server_port, server_ip FROM app_runtime_config WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap()
    }

    #[test]
    fn is_client_mode_true_only_for_client_roles() {
        for (mode, expected) in [
            ("standalone", false),
            ("server", false),
            ("client_pc", true),
            ("client_mobile", true),
        ] {
            let conn = test_db();
            insert_row(&conn, mode);
            assert_eq!(is_client_mode(&conn).unwrap(), expected, "mode {mode}");
        }
    }

    #[test]
    fn is_client_mode_false_when_table_missing() {
        // DB uji minimal modul command lain tidak punya app_runtime_config sama sekali.
        let conn = Connection::open_in_memory().unwrap();
        assert!(!is_client_mode(&conn).unwrap());
    }

    #[test]
    fn reject_client_write_blocks_client_roles_only() {
        for mode in ["standalone", "server"] {
            let conn = test_db();
            insert_row(&conn, mode);
            assert!(reject_client_write(&conn).is_ok(), "mode {mode} harus lolos");
        }
        for mode in ["client_pc", "client_mobile"] {
            let conn = test_db();
            insert_row(&conn, mode);
            let err = reject_client_write(&conn).unwrap_err();
            assert_eq!(
                err,
                "Perubahan ini hanya dapat dilakukan di Server Kasir.",
                "mode {mode}"
            );
        }
    }

    /// Kolom `headless_enabled` belum ada di `test_db` (mensimulasikan DB lama).
    fn read_headless(conn: &Connection) -> i64 {
        conn.query_row(
            "SELECT headless_enabled FROM app_runtime_config WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap()
    }

    #[test]
    fn set_headless_enabled_db_adds_column_and_is_idempotent() {
        let conn = test_db();
        insert_row(&conn, "server");
        assert!(!crate::db::column_exists(
            &conn,
            "app_runtime_config",
            "headless_enabled"
        ));

        set_headless_enabled_db(&conn, true).unwrap();
        assert_eq!(read_headless(&conn), 1);

        // Panggilan berikutnya tidak boleh gagal karena kolom sudah ada.
        set_headless_enabled_db(&conn, false).unwrap();
        assert_eq!(read_headless(&conn), 0);
    }

    #[test]
    fn set_headless_enabled_db_errors_without_config_row() {
        let conn = test_db();
        assert!(set_headless_enabled_db(&conn, true).is_err());
    }

    #[test]
    fn apply_mode_db_updates_mode_port_and_ip_inside_transaction() {
        let conn = test_db();
        insert_row(&conn, "standalone");
        // Harus aman dipanggil di dalam unchecked_transaction (hanya operasi SQL).
        let tx = conn.unchecked_transaction().unwrap();
        apply_mode_db(&tx, "server", Some(9090), Some("192.168.1.10")).unwrap();
        tx.commit().unwrap();

        let (mode, port, ip) = read_row(&conn);
        assert_eq!(mode, "server");
        assert_eq!(port, 9090);
        assert_eq!(ip.as_deref(), Some("192.168.1.10"));
    }

    #[test]
    fn apply_mode_db_clears_blank_ip_but_keeps_none() {
        let conn = test_db();
        insert_row(&conn, "server");
        conn.execute(
            "UPDATE app_runtime_config SET server_ip = '10.0.0.5', server_port = 8080 WHERE id = 1",
            [],
        )
        .unwrap();

        // `None` tidak mengubah IP/port lama.
        apply_mode_db(&conn, "server", None, None).unwrap();
        let (_, port, ip) = read_row(&conn);
        assert_eq!(port, 8080);
        assert_eq!(ip.as_deref(), Some("10.0.0.5"));

        // Teks kosong menghapus IP (NULL).
        apply_mode_db(&conn, "server", None, Some("   ")).unwrap();
        let (_, _, ip) = read_row(&conn);
        assert_eq!(ip, None);
    }

    #[test]
    fn apply_mode_db_rejects_invalid_mode_and_out_of_range_port() {
        let conn = test_db();
        insert_row(&conn, "standalone");

        assert!(apply_mode_db(&conn, "bogus", None, None).is_err());
        assert!(apply_mode_db(&conn, "server", Some(80), None).is_err());
        assert!(apply_mode_db(&conn, "server", Some(0), None).is_err());

        // Penolakan tidak boleh mengubah baris.
        let (mode, _, _) = read_row(&conn);
        assert_eq!(mode, "standalone");
    }

    #[test]
    fn validate_selected_server_ip_accepts_detected_and_private_overrides() {
        let detected = vec![NetworkInterface {
            name: "Wi-Fi".to_string(),
            ip: "192.168.1.20".to_string(),
            is_virtual: false,
            is_primary: true,
        }];
        // IP hasil deteksi selalu diterima (meski bukan rentang privat murni).
        assert_eq!(
            validate_selected_server_ip("192.168.1.20", &detected).unwrap(),
            "192.168.1.20"
        );
        for ip in [
            "10.1.2.3",
            "172.16.0.1",
            "172.31.255.254",
            "192.168.0.10",
            "100.64.0.1",
            "100.127.255.254",
        ] {
            assert_eq!(
                validate_selected_server_ip(ip, &detected).unwrap(),
                ip,
                "{ip} harus diterima"
            );
        }
    }

    #[test]
    fn validate_selected_server_ip_rejects_non_lan_addresses() {
        let detected: Vec<NetworkInterface> = Vec::new();
        for ip in [
            "127.0.0.1",     // loopback
            "0.0.0.0",       // unspecified
            "169.254.1.1",   // link-local
            "224.0.0.1",     // multicast
            "255.255.255.255", // broadcast
            "8.8.8.8",       // publik
            "172.15.0.1",    // di bawah 172.16/12
            "172.32.0.1",    // di atas 172.16/12
            "100.63.255.255", // di bawah CGNAT
            "100.128.0.0",   // di atas CGNAT
            "::1",           // IPv6
            "not-an-ip",     // teks rusak
            "",              // kosong
        ] {
            assert!(
                validate_selected_server_ip(ip, &detected).is_err(),
                "{ip} harus ditolak"
            );
        }
    }

    #[test]
    fn read_runtime_config_exposes_platform_and_setup_flags() {
        let conn = test_db();
        conn.execute(
            "INSERT INTO app_runtime_config
                (id, mode, device_id, device_name, setup_completed,
                 onboarding_tutorial_completed, setup_checklist_dismissed,
                 active_endpoint_url, server_endpoints_json, remote_url, tunnel_mode, tunnel_token)
             VALUES (1, 'standalone', 'dev-test', 'Perangkat Uji', 1, 0, 1,
                     'http://192.168.1.10:8080',
                     '[\"http://192.168.1.10:8080\",\"https://toko.trycloudflare.com\"]',
                     'https://kasir.toko.id', 'named', 'rahasia-tunnel')",
            [],
        )
        .unwrap();

        let config = read_runtime_config(&conn).unwrap();
        assert_eq!(config.platform_os, "desktop");
        assert!(!config.onboarding_tutorial_completed);
        assert!(config.setup_checklist_dismissed);
        assert_eq!(config.active_endpoint_url.as_deref(), Some("http://192.168.1.10:8080"));
        assert_eq!(config.server_endpoints.len(), 2);
        assert_eq!(config.remote_url.as_deref(), Some("https://kasir.toko.id"));
        assert_eq!(config.tunnel_mode, "named");
        assert!(config.has_tunnel_token);
        let serialized = serde_json::to_value(&config).unwrap();
        assert!(serialized.get("tunnel_token").is_none(), "token tidak boleh bocor ke JS");
    }

    #[test]
    fn read_runtime_config_headless_flag_defaults_false_and_reads_column() {
        let conn = test_db();
        insert_row(&conn, "server");

        // DB lama tanpa kolom `headless_enabled`: dibaca false, bukan error.
        assert!(!read_runtime_config(&conn).unwrap().headless_enabled);

        set_headless_enabled_db(&conn, true).unwrap();
        assert!(read_runtime_config(&conn).unwrap().headless_enabled);

        set_headless_enabled_db(&conn, false).unwrap();
        assert!(!read_runtime_config(&conn).unwrap().headless_enabled);
    }

    #[test]
    fn regenerate_server_instance_id_replaces_with_new_uuid_v4() {
        let conn = test_db();
        let old = "11111111-1111-4111-8111-111111111111";
        conn.execute(
            "INSERT INTO app_runtime_config (id, mode, device_id, device_name, server_instance_id)
             VALUES (1, 'server', 'dev-test', 'Perangkat Uji', ?1)",
            params![old],
        )
        .unwrap();

        let new_id = regenerate_server_instance_id_db(&conn).unwrap();
        assert_ne!(new_id, old, "identitas server harus berubah");
        let parsed = uuid::Uuid::parse_str(&new_id).unwrap();
        assert_eq!(parsed.get_version_num(), 4, "harus UUID v4: {new_id}");

        let persisted: String = conn
            .query_row(
                "SELECT server_instance_id FROM app_runtime_config WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(persisted, new_id, "nilai baru harus tersimpan");
    }

    /// `platform_name()` harus menyebut OS target kompilasi saat ini persis
    /// seperti kontrak DTO (`windows`/`linux`/`macos`/`android`).
    #[test]
    fn platform_name_matches_current_target() {
        let expected = if cfg!(target_os = "windows") {
            "windows"
        } else if cfg!(target_os = "android") {
            "android"
        } else if cfg!(target_os = "macos") {
            "macos"
        } else {
            "linux"
        };
        assert_eq!(platform_name(), expected);
        assert!(["windows", "linux", "macos", "android"].contains(&platform_name()));
    }

    /// Di luar Windows perbaikan otomatis tidak didukung: hasil harus jujur
    /// (`supported=false`, belum diterapkan) dengan pesan Bahasa Indonesia ramah.
    #[cfg(not(target_os = "windows"))]
    #[test]
    fn apply_firewall_rule_unsupported_outside_windows() {
        // Aman di test: jalur non-Windows tidak menjalankan proses/IO apa pun,
        // sehingga tidak butuh runtime Tokio aktif.
        let result = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime uji")
            .block_on(apply_firewall_rule(39281))
            .expect("hasil firewall non-Windows");
        assert!(!result.supported);
        assert!(!result.applied);
        assert!(!result.rule_exists);
        assert_eq!(result.platform, platform_name());
        assert!(
            result.message.contains("hanya tersedia di Windows"),
            "pesan ramah untuk pengguna awam: {}",
            result.message
        );
    }

    /// AuthState tanpa sesi (anonim di layar Login).
    fn anonymous() -> AuthState {
        AuthState(Mutex::new(None))
    }

    /// AuthState dengan sesi admin aktif.
    fn admin() -> AuthState {
        AuthState(Mutex::new(Some(User {
            id: 1,
            username: "admin".to_string(),
            nama_lengkap: None,
            role: "admin".to_string(),
            is_active: true,
            must_change_password: false,
        })))
    }

    #[test]
    fn guard_mode_change_requires_admin_to_enter_or_leave_host_after_setup() {
        // Client → Host tanpa admin ditolak.
        let conn = test_db();
        insert_row(&conn, "client_pc");
        conn.execute(
            "UPDATE app_runtime_config SET setup_completed = 1 WHERE id = 1",
            [],
        )
        .unwrap();
        let err = guard_mode_change(&conn, &anonymous(), "server").unwrap_err();
        assert_eq!(err, "Masuk sebagai admin untuk mengubah mode Host.");

        // Client → Standalone tanpa admin diterima (jalur pemulihan).
        assert!(guard_mode_change(&conn, &anonymous(), "standalone").is_ok());

        // Dengan sesi admin, Client → Host diterima.
        assert!(guard_mode_change(&conn, &admin(), "server").is_ok());

        // Host → Standalone tanpa admin ditolak (mematikan Host butuh admin).
        let host = test_db();
        insert_row(&host, "server");
        host.execute(
            "UPDATE app_runtime_config SET setup_completed = 1 WHERE id = 1",
            [],
        )
        .unwrap();
        let err = guard_mode_change(&host, &anonymous(), "standalone").unwrap_err();
        assert_eq!(err, "Masuk sebagai admin untuk mengubah mode Host.");
        assert!(guard_mode_change(&host, &admin(), "standalone").is_ok());
    }

    #[test]
    fn guard_mode_change_allows_host_during_first_run() {
        let conn = test_db();
        insert_row(&conn, "standalone"); // setup_completed default 0
        assert!(
            guard_mode_change(&conn, &anonymous(), "server").is_ok(),
            "first-run semua mode boleh lewat wizard"
        );
    }

    #[test]
    fn guard_mode_change_allows_reapplying_same_host_mode_without_admin() {
        let conn = test_db();
        insert_row(&conn, "server");
        conn.execute(
            "UPDATE app_runtime_config SET setup_completed = 1 WHERE id = 1",
            [],
        )
        .unwrap();
        assert!(
            guard_mode_change(&conn, &anonymous(), "server").is_ok(),
            "retry mode server (mis. port baru) bukan masuk/keluar Host"
        );
    }

    /// Baca `server_instance_id` mentah (None bila NULL).
    fn read_server_id(conn: &Connection) -> Option<String> {
        conn.query_row(
            "SELECT server_instance_id FROM app_runtime_config WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap()
    }

    #[test]
    fn read_server_instance_id_errors_when_null_without_writing() {
        let conn = test_db();
        insert_row(&conn, "server");
        let err = read_server_instance_id(&conn).unwrap_err();
        assert_eq!(
            err, "Jalankan aplikasi sekali untuk menyiapkan identitas server.",
            "CLI/control tidak boleh membuat identitas server sendiri"
        );
        assert_eq!(
            read_server_id(&conn),
            None,
            "identitas server tidak boleh dibuat oleh jalur read-only"
        );
    }

    #[test]
    fn read_server_instance_id_returns_existing_value() {
        let conn = test_db();
        insert_row(&conn, "server");
        conn.execute(
            "UPDATE app_runtime_config SET server_instance_id = 'srv-123' WHERE id = 1",
            [],
        )
        .unwrap();
        assert_eq!(read_server_instance_id(&conn).unwrap(), "srv-123");
    }

    #[test]
    fn query_paired_devices_excludes_revoked_devices() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE lan_paired_devices (
                device_id TEXT PRIMARY KEY,
                device_name TEXT NOT NULL,
                device_type TEXT NOT NULL,
                device_secret_hash TEXT,
                last_ip TEXT,
                last_seen_at TEXT NOT NULL DEFAULT (datetime('now')),
                revoked_at TEXT,
                created_at TEXT NOT NULL DEFAULT (datetime('now'))
            );",
        )
        .unwrap();
        conn.execute_batch(
            "INSERT INTO lan_paired_devices
                (device_id, device_name, device_type, last_ip, last_seen_at, revoked_at)
             VALUES
                ('hp-aktif', 'HP Aktif', 'client_mobile', '192.168.1.30',
                 '2026-12-14 10:00:00', NULL),
                ('hp-dicabut', 'HP Dicabut', 'client_mobile', '192.168.1.31',
                 '2026-12-14 11:00:00', '2026-12-14 12:00:00');",
        )
        .unwrap();

        let devices = query_paired_devices(&conn).unwrap();
        assert_eq!(devices.len(), 1, "perangkat dicabut tidak boleh tampil");
        assert_eq!(devices[0].device_id, "hp-aktif");
        assert_eq!(devices[0].device_name, "HP Aktif");
    }

    #[test]
    fn read_server_port_is_read_only() {
        let conn = test_db();
        insert_row(&conn, "server");
        conn.execute(
            "UPDATE app_runtime_config SET server_port = 9191 WHERE id = 1",
            [],
        )
        .unwrap();
        assert_eq!(read_server_port(&conn), 9191);
        let port: i64 = conn
            .query_row(
                "SELECT server_port FROM app_runtime_config WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(port, 9191, "server_port tidak boleh berubah");
    }

    #[test]
    fn server_mode_guard_allows_only_server_mode() {
        assert!(server_mode_guard("server").is_ok());
        assert!(server_mode_guard(" Server ").is_ok());
        for mode in ["standalone", "client_pc", "client_mobile", "", "bogus"] {
            let err = server_mode_guard(mode).unwrap_err();
            assert_eq!(err, SERVER_MODE_REQUIRED, "mode {mode}");
        }
        assert_eq!(
            SERVER_MODE_REQUIRED,
            "Server LAN hanya berjalan di mode Host/Server."
        );
    }

    #[test]
    fn ensure_server_mode_reads_runtime_mode_from_db() {
        let conn = test_db();
        insert_row(&conn, "server");
        assert!(ensure_server_mode(&conn).is_ok());

        conn.execute("UPDATE app_runtime_config SET mode = 'client_pc' WHERE id = 1", [])
            .unwrap();
        assert_eq!(ensure_server_mode(&conn).unwrap_err(), SERVER_MODE_REQUIRED);

        conn.execute("UPDATE app_runtime_config SET mode = 'standalone' WHERE id = 1", [])
            .unwrap();
        assert_eq!(ensure_server_mode(&conn).unwrap_err(), SERVER_MODE_REQUIRED);

        // Tanpa baris config: fallback standalone → ditolak.
        let empty = test_db();
        assert_eq!(read_runtime_mode(&empty), "standalone");
        assert_eq!(ensure_server_mode(&empty).unwrap_err(), SERVER_MODE_REQUIRED);
    }

    #[test]
    fn visible_last_lan_error_hidden_outside_server_mode() {
        let error = Some("Gagal membuka port 25567".to_string());
        assert_eq!(
            visible_last_lan_error("server", error.clone()),
            error,
            "mode server tetap menampilkan error"
        );
        for mode in ["client_pc", "standalone", "client_mobile"] {
            assert_eq!(
                visible_last_lan_error(mode, error.clone()),
                None,
                "mode {mode} tidak boleh menampilkan error server"
            );
        }
    }
}
