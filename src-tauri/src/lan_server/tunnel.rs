//! Manajer Cloudflare Tunnel khusus desktop.
//!
//! Modul ini hanya dikompilasi pada target non-Android. Proses `cloudflared`
//! dijalankan sebagai child process dengan pip stdout/stderr yang terus dikuras
//! oleh thread latar belakang, sehingga child tidak pernah memblokir karena pipe
//! penuh. Token tunnel hanya dipakai sebagai argumen proses dan TIDAK PERNAH
//! ditulis ke log, DTO, atau pesan error.
#![cfg(not(target_os = "android"))]

use crate::db::DbState;
use crate::lan_types::TunnelStatusView;
use rusqlite::Connection;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use tauri::{AppHandle, Manager};

/// Nama file biner cloudflared di direktori data aplikasi maupun di PATH.
const CLOUDFLARED_FILE_NAME: &str = if cfg!(target_os = "windows") {
    "cloudflared.exe"
} else {
    "cloudflared"
};

/// Minimum ukuran biner hasil unduhan (1 MB) untuk menolak halaman error HTML.
const MIN_BINARY_BYTES: usize = 1_000_000;

/// Timeout klien HTTP saat mengunduh biner resmi (detik).
const DOWNLOAD_TIMEOUT_SECONDS: u64 = 120;

/// Batas tunggu URL quick tunnel muncul di output cloudflared (detik).
const QUICK_URL_WAIT_SECONDS: u64 = 25;

/// Jeda verifikasi bahwa proses named tunnel tidak langsung keluar (ms).
const NAMED_STARTUP_CHECK_MS: u64 = 1_500;

/// Status runtime proses cloudflared yang dipakai IPC desktop.
struct TunnelInner {
    /// Child process yang sedang hidup; `None` bila tidak ada tunnel berproses.
    child: Option<Child>,
    /// Status hidup: `stopped` | `starting` | `running` | `error`.
    status: String,
    /// Mode aktif: `off` | `quick` | `named` | `custom`; kosong = belum disetel,
    /// sehingga `build_tunnel_status` boleh memakai mode tersimpan di DB.
    mode: String,
    /// URL eksternal hasil quick tunnel / named tunnel.
    public_url: Option<String>,
    /// Pesan error terakhir (tanpa token).
    last_error: Option<String>,
}

impl Default for TunnelInner {
    fn default() -> Self {
        Self {
            child: None,
            status: "stopped".to_string(),
            mode: String::new(),
            public_url: None,
            last_error: None,
        }
    }
}

/// Managed state Tauri untuk siklus hidup cloudflared (quick/named tunnel).
///
/// `Drop` memastikan tidak ada proses `cloudflared` yatim saat aplikasi tutup.
#[derive(Default)]
pub struct TunnelHandle {
    inner: Mutex<TunnelInner>,
}

impl Drop for TunnelHandle {
    fn drop(&mut self) {
        // State Tauri dilepas saat event loop selesai. Hentikan child secara paksa
        // dan tunggu agar tidak ada proses orphan pada Windows maupun Unix.
        let mut guard = self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(child) = guard.child.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
        guard.child = None;
    }
}

/// Kunci mutex dengan pemulihan poison supaya IPC tidak panik saat Drop.
fn inner_lock(handle: &TunnelHandle) -> MutexGuard<'_, TunnelInner> {
    handle.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Konfigurasi tunnel dari DB tanpa mengekspos token ke DTO mana pun.
pub(crate) struct TunnelDbConfig {
    /// Mode tersimpan (`off`/`quick`/`named`/`custom`).
    pub mode: String,
    /// URL remote tersimpan (boleh ada walaupun tunnel tidak berjalan).
    pub remote_url: Option<String>,
    /// True bila token tersimpan; token mentah hanya dipakai command start.
    pub has_tunnel_token: bool,
    /// Token mentah untuk menjalankan named tunnel (internal, bukan Serialize).
    pub tunnel_token: Option<String>,
}

/// Baca konfigurasi tunnel dari `app_runtime_config` baris id = 1.
///
/// Parameters:
/// - `conn`: koneksi SQLite dengan tabel `app_runtime_config`.
///
/// Returns:
/// - `Ok(TunnelDbConfig)` dengan mode ternormalisasi (default `off`).
/// - `Err(String)` bila tabel/baris tidak ada atau query gagal.
///
/// Side effects: tidak ada (baca saja). Kolom lama yang belum ada dibaca sebagai NULL.
pub(crate) fn read_tunnel_db_config(conn: &Connection) -> Result<TunnelDbConfig, String> {
    if !crate::db::column_exists(conn, "app_runtime_config", "mode") {
        return Err("Tabel app_runtime_config tidak ditemukan".to_string());
    }
    // DB uji minimal / instalasi lama mungkin belum punya kolom tunnel.
    let column_or_null = |name: &str| {
        if crate::db::column_exists(conn, "app_runtime_config", name) {
            name.to_string()
        } else {
            "NULL".to_string()
        }
    };
    let remote_column = column_or_null("remote_url");
    let mode_column = column_or_null("tunnel_mode");
    let token_column = column_or_null("tunnel_token");
    let token_flag = if token_column == "NULL" {
        "0".to_string()
    } else {
        "tunnel_token IS NOT NULL AND TRIM(tunnel_token) <> ''".to_string()
    };
    let query = format!(
        "SELECT {mode_column}, {remote_column}, {token_column}, {token_flag}
         FROM app_runtime_config WHERE id = 1"
    );
    conn.query_row(&query, [], |row| {
        let mode: Option<String> = row.get(0)?;
        Ok(TunnelDbConfig {
            mode: mode
                .map(|value| value.trim().to_ascii_lowercase())
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "off".to_string()),
            remote_url: row.get(1)?,
            tunnel_token: row.get(2)?,
            has_tunnel_token: row.get::<_, i64>(3)? != 0,
        })
    })
    .map_err(|e| format!("Gagal membaca konfigurasi tunnel: {e}"))
}

/// Cari biner cloudflared di app_data/bin lalu di PATH.
///
/// Parameters:
/// - `app`: AppHandle Tauri untuk resolver direktori data aplikasi.
///
/// Returns:
/// - `Some(PathBuf)` path biner pertama yang benar-benar berupa file.
/// - `None` bila tidak ditemukan di kedua lokasi.
///
/// Side effects: tidak ada; hanya pemeriksaan filesystem dan environment.
pub fn resolve_cloudflared_binary(app: &AppHandle) -> Option<PathBuf> {
    // Lokasi terpasang aplikasi lebih diprioritaskan daripada PATH sistem.
    if let Ok(data_dir) = app.path().app_data_dir() {
        let bundled = data_dir.join("bin").join(CLOUDFLARED_FILE_NAME);
        if bundled.is_file() {
            return Some(bundled);
        }
    }
    if let Some(path_value) = std::env::var_os("PATH") {
        for directory in std::env::split_paths(&path_value) {
            let candidate = directory.join(CLOUDFLARED_FILE_NAME);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// URL unduhan biner resmi cloudflared untuk OS/arch saat ini.
///
/// Returns:
/// - `Some(&'static str)` URL rilis terbaru untuk platform yang didukung.
/// - `None` untuk platform lain, disertai pesan panduan instalasi manual.
fn official_download_url() -> Option<&'static str> {
    if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        Some("https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-windows-amd64.exe")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-linux-amd64")
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        Some("https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-linux-arm64")
    } else {
        None
    }
}

/// Pastikan biner cloudflared tersedia, unduh rilis resmi bila belum ada.
///
/// Parameters:
/// - `app`: AppHandle Tauri untuk direktori data aplikasi.
///
/// Returns:
/// - `Ok(PathBuf)` path biner yang sudah terpasang (atau baru diunduh).
/// - `Err(String)` bila unduhan gagal, ukuran mencurigakan, atau platform tidak didukung.
///
/// Side effects:
/// - Menulis `<app_data>/bin/cloudflared.tmp` lalu rename ke nama biner final.
/// - Menandai biner executable (0o755) pada Unix.
pub async fn ensure_cloudflared_binary(app: &AppHandle) -> Result<PathBuf, String> {
    if let Some(existing) = resolve_cloudflared_binary(app) {
        return Ok(existing);
    }
    let url = official_download_url().ok_or_else(|| {
        "Platform ini belum didukung unduhan otomatis. Pasang cloudflared manual lalu letakkan di PATH, atau gunakan komputer Windows/Linux x64/ARM64.".to_string()
    })?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(DOWNLOAD_TIMEOUT_SECONDS))
        .build()
        .map_err(|e| format!("Gagal menyiapkan klien unduhan cloudflared: {e}"))?;
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("Gagal menghubungi server unduhan cloudflared: {e}"))?
        .error_for_status()
        .map_err(|e| format!("Unduhan cloudflared ditolak server: {e}"))?;
    let bytes = response
        .bytes()
        .await
        .map_err(|e| format!("Gagal membaca berkas cloudflared: {e}"))?;
    if bytes.len() <= MIN_BINARY_BYTES {
        return Err("Berkas cloudflared yang terunduh terlalu kecil. Periksa koneksi internet atau pasang manual via PATH.".to_string());
    }

    let bin_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Gagal menentukan direktori data aplikasi: {e}"))?
        .join("bin");
    std::fs::create_dir_all(&bin_dir)
        .map_err(|e| format!("Gagal membuat direktori bin cloudflared: {e}"))?;
    // Tulis ke .tmp dulu agar biner lama tidak rusak bila unduhan terputus.
    let temporary = bin_dir.join("cloudflared.tmp");
    std::fs::write(&temporary, bytes.as_ref())
        .map_err(|e| format!("Gagal menulis biner cloudflared sementara: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("Gagal menandai cloudflared sebagai executable: {e}"))?;
    }
    let target = bin_dir.join(CLOUDFLARED_FILE_NAME);
    std::fs::rename(&temporary, &target)
        .map_err(|e| format!("Gagal memasang biner cloudflared: {e}"))?;
    Ok(target)
}

/// Ekstrak URL quick tunnel dari satu baris output cloudflared.
///
/// Parameters:
/// - `line`: satu baris stdout/stderr cloudflared (boleh mengandung tabel ASCII).
///
/// Returns:
/// - `Some(String)` origin `https://<subdomain>.trycloudflare.com` huruf kecil,
///   tanpa trailing slash atau tanda baca.
/// - `None` bila baris tidak memuat URL quick tunnel yang valid.
///
/// Side effects: tidak ada; fungsi murni yang mudah diuji.
pub(crate) fn extract_trycloudflare_url(line: &str) -> Option<String> {
    const SCHEME: &str = "https://";
    const SUFFIX: &str = ".trycloudflare.com";
    //.cloudflared menuliskan URL dalam huruf kecil; normalisasi case agar aman.
    let lowered = line.to_ascii_lowercase();
    let mut search_from = 0usize;
    while let Some(relative) = lowered[search_from..].find(SCHEME) {
        let start = search_from + relative;
        let subdomain_start = start + SCHEME.len();
        let mut cursor = subdomain_start;
        while let Some(byte) = lowered.as_bytes().get(cursor) {
            if byte.is_ascii_alphanumeric() || *byte == b'-' {
                cursor += 1;
            } else {
                break;
            }
        }
        let subdomain = &lowered[subdomain_start..cursor];
        if !subdomain.is_empty() && lowered[cursor..].starts_with(SUFFIX) {
            let after_host = cursor + SUFFIX.len();
            // Tolak host turunan seperti `x.trycloudflare.com.evil.id`.
            let boundary_ok = lowered
                .as_bytes()
                .get(after_host)
                .map_or(true, |byte| {
                    !(byte.is_ascii_alphanumeric() || *byte == b'-' || *byte == b'.')
                });
            if boundary_ok {
                return Some(format!("{SCHEME}{subdomain}{SUFFIX}"));
            }
        }
        search_from = subdomain_start;
    }
    None
}

/// Validasi dan normalisasi URL remote menjadi origin HTTP(S) bersih.
///
/// Parameters:
/// - `raw`: teks URL remote dari UI/DB.
///
/// Returns:
/// - `Ok(String)` origin tanpa trailing slash, mis. `https://kasir.toko.id`.
/// - `Err(String)` pesan Indonesia bila kosong, mengandung spasi/karakter kontrol,
///   skema bukan HTTP(S), host invalid, atau ada path/query/fragment.
///
/// Side effects: tidak ada; memakai normalizer endpoint yang sama dengan Client.
pub(crate) fn validate_remote_url(raw: &str) -> Result<String, String> {
    if raw.trim().is_empty() {
        return Err("URL remote wajib diisi".to_string());
    }
    // Spasi/karakter kontrol (termasuk di ujung) ditolak, bukan diam-diam dibuang.
    if raw
        .chars()
        .any(|character| character.is_whitespace() || character.is_control())
    {
        return Err("URL remote tidak boleh mengandung spasi atau karakter kontrol".to_string());
    }
    crate::lan_client::normalize_endpoint_url(raw, None).map_err(|_| {
        "URL remote harus berupa origin http:// atau https:// yang valid, tanpa path, query, atau fragment".to_string()
    })
}

/// Susun perintah cloudflared untuk mode quick/named tanpa membocorkan token.
///
/// Parameters:
/// - `binary`: path biner cloudflared.
/// - `mode`: `quick` atau `named`.
/// - `local_port`: port LAN Server yang diteruskan pada mode quick.
/// - `tunnel_token`: token named tunnel (hanya dipakai sebagai argumen proses).
///
/// Returns:
/// - `Ok(Command)` dengan stdin null, stdout/stderr piped, dan CREATE_NO_WINDOW di Windows.
/// - `Err(String)` bila mode tidak dikenal.
///
/// Side effects: tidak ada; perintah belum dijalankan.
fn build_command(
    binary: &Path,
    mode: &str,
    local_port: u16,
    tunnel_token: Option<&str>,
) -> Result<Command, String> {
    let mut command = Command::new(binary);
    command.arg("tunnel").arg("--no-autoupdate");
    match mode {
        "quick" => {
            command
                .arg("--url")
                .arg(format!("http://127.0.0.1:{local_port}"));
        }
        "named" => {
            command.arg("run").arg("--token");
            // Token tidak pernah diprint/ddilog; hanya argumen proses child.
            if let Some(token) = tunnel_token {
                command.arg(token);
            }
        }
        other => return Err(format!("Mode tunnel tidak dikenal: {other}")),
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: jangan memunculkan jendela CMD hitam di desktop.
        command.creation_flags(0x0800_0000);
    }
    Ok(command)
}

/// Kuras satu pipe cloudflared di thread latar belakang.
///
/// Parameters:
/// - `stream`: stdout/stderr child yang dipindahkan ke thread ini.
/// - `url_tx`: pengirim opsional untuk kandidat URL quick tunnel.
///
/// Returns: tidak ada; thread berhenti saat pipe mencapai EOF.
///
/// Side effects: membaca pipe terus-menerus agar child tidak memblokir karena
/// buffer penuh, bahkan setelah URL quick tunnel ditemukan.
fn drain_stream<R: std::io::Read + Send + 'static>(
    stream: R,
    url_tx: Option<tokio::sync::mpsc::Sender<String>>,
) {
    let _ = std::thread::Builder::new()
        .name("mikrokas-cloudflared-output".to_string())
        .spawn(move || {
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if let Some(sender) = &url_tx {
                            if let Some(url) = extract_trycloudflare_url(&line) {
                                // Receiver bisa hilang setelah timeout; tetap lanjut
                                // menguras pipe supaya cloudflared tidak hang.
                                let _ = sender.blocking_send(url);
                            }
                        }
                    }
                }
            }
        });
}

/// Hentikan dan tunggu child process tunnel apa pun (tanpa mengubah status).
fn terminate_child(app: &AppHandle) {
    let Some(handle) = app.try_state::<TunnelHandle>() else {
        return;
    };
    let mut guard = inner_lock(&handle);
    if let Some(child) = guard.child.as_mut() {
        let _ = child.kill();
        let _ = child.wait();
    }
    guard.child = None;
}

/// True bila child cloudflared sudah keluar sendiri (dan sudah di-reap).
fn child_exited(app: &AppHandle) -> bool {
    let Some(handle) = app.try_state::<TunnelHandle>() else {
        return true;
    };
    let mut guard = inner_lock(&handle);
    let Some(child) = guard.child.as_mut() else {
        return true;
    };
    match child.try_wait() {
        Ok(Some(_)) | Err(_) => {
            guard.child = None;
            true
        }
        Ok(None) => false,
    }
}

/// Simpan status error runtime dan bersihkan child bila masih hidup.
fn set_tunnel_error(app: &AppHandle, message: &str) {
    terminate_child(app);
    if let Some(handle) = app.try_state::<TunnelHandle>() {
        let mut guard = inner_lock(&handle);
        guard.status = "error".to_string();
        guard.last_error = Some(message.to_string());
        guard.public_url = None;
    }
}

/// Bangun status tunnel dari DB menggunakan koneksi yang sudah tersedia.
fn status_view(app: &AppHandle) -> Result<TunnelStatusView, String> {
    let state = app.state::<DbState>();
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    Ok(build_tunnel_status(app, &conn))
}

/// Hentikan tunnel aktif, bersihkan URL/error, dan tandai mode `off`.
///
/// Parameters:
/// - `app`: AppHandle Tauri yang mengelola [`TunnelHandle`].
///
/// Returns: tidak ada.
///
/// Side effects: mematikan child cloudflared, mengubah status runtime menjadi `stopped`.
pub fn stop_tunnel(app: &AppHandle) {
    terminate_child(app);
    if let Some(handle) = app.try_state::<TunnelHandle>() {
        let mut guard = inner_lock(&handle);
        guard.status = "stopped".to_string();
        guard.mode = "off".to_string();
        guard.public_url = None;
        guard.last_error = None;
    }
}

/// Gabungkan status runtime tunnel dengan konfigurasi tersimpan di DB.
///
/// Parameters:
/// - `app`: AppHandle Tauri (binary resolver, state, dan status LAN Server).
/// - `conn`: koneksi SQLite untuk membaca `tunnel_mode`/`remote_url`/token flag.
///
/// Returns:
/// - `TunnelStatusView` tanpa token mentah; `has_tunnel_token` hanya boolean.
///
/// Side effects:
/// - Memeriksa `try_wait()` child; bila sudah keluar, membersihkannya dan
///   menandai status `error` (dari `running`/`starting`) atau `stopped`.
pub fn build_tunnel_status(app: &AppHandle, conn: &Connection) -> TunnelStatusView {
    let db_config = read_tunnel_db_config(conn).unwrap_or(TunnelDbConfig {
        mode: "off".to_string(),
        remote_url: None,
        has_tunnel_token: false,
        tunnel_token: None,
    });
    let binary_path = resolve_cloudflared_binary(app).map(|path| path.to_string_lossy().into_owned());
    let installed = binary_path.is_some();

    let (mut status, mut mode, mut public_url, mut last_error): (
        String,
        String,
        Option<String>,
        Option<String>,
    ) = match app.try_state::<TunnelHandle>() {
        None => ("stopped".to_string(), "off".to_string(), None, None),
        Some(handle) => {
            let mut guard = inner_lock(&handle);
            if let Some(child) = guard.child.as_mut() {
                if matches!(child.try_wait(), Ok(Some(_)) | Err(_)) {
                    guard.child = None;
                    if guard.status == "running" || guard.status == "starting" {
                        guard.status = "error".to_string();
                        guard.last_error =
                            Some("Proses cloudflared berhenti tidak terduga.".to_string());
                    } else {
                        guard.status = "stopped".to_string();
                    }
                }
            }
            // Mode runtime kosong (belum ada aksi user) -> pakai mode tersimpan di DB.
            let live_mode = guard.mode.clone();
            (
                guard.status.clone(),
                if live_mode.is_empty() {
                    db_config.mode.clone()
                } else {
                    live_mode
                },
                guard.public_url.clone(),
                guard.last_error.clone(),
            )
        }
    };

    // Custom tunnel tidak punya child process: URL remote selalu tercermin
    // agar QR pairing tetap menyertakannya, dengan status mengikuti LAN Server.
    if mode == "custom" {
        if let Some(url) = db_config.remote_url.clone() {
            public_url = Some(url);
            if status != "error" {
                let lan_running = app
                    .try_state::<crate::lan_server::LanServerHandle>()
                    .and_then(|handle| handle.running_port())
                    .is_some();
                status = if lan_running { "running" } else { "stopped" }.to_string();
            }
        }
    }

    TunnelStatusView {
        installed,
        binary_path,
        status,
        mode,
        public_url,
        remote_url: db_config.remote_url,
        has_tunnel_token: db_config.has_tunnel_token,
        last_error,
    }
}

/// Tetapkan mode runtime setelah konfigurasi tunnel disimpan.
///
/// Parameters:
/// - `app`: AppHandle Tauri yang mengelola [`TunnelHandle`].
/// - `mode`: mode hasil normalisasi (`off`/`quick`/`named`/`custom`).
///
/// Returns: tidak ada.
///
/// Side effects: mode baru tercermin di `TunnelStatusView` tanpa menjalankan proses.
pub(crate) fn set_runtime_mode(app: &AppHandle, mode: &str) {
    if let Some(handle) = app.try_state::<TunnelHandle>() {
        let mut guard = inner_lock(&handle);
        guard.mode = mode.trim().to_ascii_lowercase();
        guard.status = "stopped".to_string();
        guard.public_url = None;
        guard.last_error = None;
    }
}

/// Jalankan atau hentikan tunnel sesuai mode yang diminta.
///
/// Parameters:
/// - `app`: AppHandle Tauri untuk state, binary resolver, dan DB.
/// - `mode`: `off` | `quick` | `named` | `custom`.
/// - `local_port`: port LAN Server aktif (dipakai mode quick).
/// - `remote_url`: URL remote untuk mode `named`/`custom`.
/// - `tunnel_token`: token named tunnel; TIDAK pernah dicatat ke log/DTO.
///
/// Returns:
/// - `Ok(TunnelStatusView)` bila tunnel berhasil disiapkan/dijalankan.
/// - `Err(String)` bila prasyarat/validasi gagal atau cloudflared keluar lebih awal.
///
/// Side effects:
/// - Menghentikan tunnel lama lebih dulu, lalu menjalankan/menyimpan status baru.
pub async fn start_tunnel(
    app: &AppHandle,
    mode: &str,
    local_port: u16,
    remote_url: Option<String>,
    tunnel_token: Option<String>,
) -> Result<TunnelStatusView, String> {
    // Satu tunnel aktif per aplikasi: hentikan yang lama sebelum yang baru.
    stop_tunnel(app);
    let mode = mode.trim().to_ascii_lowercase();

    if mode == "off" {
        return status_view(app);
    }

    if mode == "custom" {
        // Tanpa child process: cukup simpan URL tervalidasi di state runtime.
        let url = remote_url
            .as_deref()
            .ok_or_else(|| "Mode custom memerlukan remote_url".to_string())
            .and_then(validate_remote_url)?;
        if let Some(handle) = app.try_state::<TunnelHandle>() {
            let mut guard = inner_lock(&handle);
            guard.status = "running".to_string();
            guard.mode = "custom".to_string();
            guard.public_url = Some(url);
            guard.last_error = None;
        }
        return status_view(app);
    }

    if mode != "quick" && mode != "named" {
        return Err(format!(
            "Mode tunnel tidak valid: {mode}. Pilih off, quick, named, atau custom."
        ));
    }

    let binary = resolve_cloudflared_binary(app).ok_or_else(|| {
        "Cloudflare Tunnel belum terpasang. Klik tombol 'Pasang Cloudflare Tunnel' terlebih dahulu.".to_string()
    })?;

    if mode == "named" {
        let token = tunnel_token
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| "Token tunnel wajib diisi untuk mode named".to_string())?;
        let url = remote_url
            .as_deref()
            .ok_or_else(|| "Mode named memerlukan remote_url".to_string())
            .and_then(validate_remote_url)?;

        let mut command = build_command(&binary, "named", local_port, Some(token))?;
        let mut child = command
            .spawn()
            .map_err(|e| format!("Gagal menjalankan cloudflared: {e}"))?;
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        // Output tetap dikuras walau tidak dipakai, agar pipe tidak penuh.
        if let Some(stream) = stdout {
            drain_stream(stream, None);
        }
        if let Some(stream) = stderr {
            drain_stream(stream, None);
        }
        if let Some(handle) = app.try_state::<TunnelHandle>() {
            let mut guard = inner_lock(&handle);
            guard.child = Some(child);
            guard.status = "starting".to_string();
            guard.mode = "named".to_string();
            guard.public_url = Some(url);
            guard.last_error = None;
        }

        tokio::time::sleep(Duration::from_millis(NAMED_STARTUP_CHECK_MS)).await;
        if child_exited(app) {
            let message = "cloudflared berhenti segera setelah dijalankan. Periksa token tunnel dan koneksi internet.";
            set_tunnel_error(app, message);
            return Err(message.to_string());
        }
        if let Some(handle) = app.try_state::<TunnelHandle>() {
            let mut guard = inner_lock(&handle);
            guard.status = "running".to_string();
            guard.last_error = None;
        }
        return status_view(app);
    }

    // Mode quick: tunggu URL trycloudflare.com muncul di output proses.
    let mut command = build_command(&binary, "quick", local_port, None)?;
    let mut child = command
        .spawn()
        .map_err(|e| format!("Gagal menjalankan cloudflared: {e}"))?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let (url_tx, mut url_rx) = tokio::sync::mpsc::channel::<String>(4);
    if let Some(stream) = stdout {
        drain_stream(stream, Some(url_tx.clone()));
    }
    if let Some(stream) = stderr {
        drain_stream(stream, Some(url_tx.clone()));
    }
    drop(url_tx);
    if let Some(handle) = app.try_state::<TunnelHandle>() {
        let mut guard = inner_lock(&handle);
        guard.child = Some(child);
        guard.status = "starting".to_string();
        guard.mode = "quick".to_string();
        guard.public_url = None;
        guard.last_error = None;
    }

    let mut ticker = tokio::time::interval(Duration::from_millis(250));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let outcome = tokio::time::timeout(Duration::from_secs(QUICK_URL_WAIT_SECONDS), async {
        loop {
            tokio::select! {
                maybe_url = url_rx.recv() => break maybe_url,
                _ = ticker.tick() => {
                    if child_exited(app) {
                        break None;
                    }
                }
            }
        }
    })
    .await;

    match outcome {
        Ok(Some(url)) => {
            if let Some(handle) = app.try_state::<TunnelHandle>() {
                let mut guard = inner_lock(&handle);
                guard.status = "running".to_string();
                guard.public_url = Some(url);
                guard.last_error = None;
            }
            status_view(app)
        }
        Ok(None) => {
            let message = "cloudflared berhenti sebelum URL quick tunnel tersedia. Periksa koneksi internet dan coba lagi.";
            set_tunnel_error(app, message);
            Err(message.to_string())
        }
        Err(_) => {
            let message = "Waktu tunggu URL quick tunnel habis (25 detik). Periksa koneksi internet dan coba lagi.";
            set_tunnel_error(app, message);
            Err(message.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{extract_trycloudflare_url, validate_remote_url};

    #[test]
    fn quick_tunnel_url_is_extracted_from_cloudflared_table_line() {
        let line = "|  https://foo-bar-123.trycloudflare.com  |";
        assert_eq!(
            extract_trycloudflare_url(line),
            Some("https://foo-bar-123.trycloudflare.com".to_string())
        );
    }

    #[test]
    fn quick_tunnel_url_ignores_unrelated_and_malformed_lines() {
        assert_eq!(
            extract_trycloudflare_url("https://kasir.toko.id"),
            None,
            "bukan trycloudflare"
        );
        assert_eq!(
            extract_trycloudflare_url("https://.trycloudflare.com"),
            None,
            "subdomain kosong"
        );
        assert_eq!(
            extract_trycloudflare_url("https://foo.trycloudflare.com.evil.id"),
            None,
            "host turunan harus ditolak"
        );
    }

    #[test]
    fn remote_url_is_validated_and_normalized() {
        assert_eq!(
            validate_remote_url("https://kasir.toko.id/"),
            Ok("https://kasir.toko.id".to_string())
        );
        assert_eq!(
            validate_remote_url("http://192.168.1.10:8080"),
            Ok("http://192.168.1.10:8080".to_string())
        );
        for invalid in [
            "javascript:alert(1)",
            "ftp://toko.id",
            "https://kasir.toko.id/path",
            "https://kasir.toko.id?x=1",
            "https://ka sir.toko.id",
            "",
        ] {
            assert!(validate_remote_url(invalid).is_err(), "{invalid} harus ditolak");
        }
    }
}
