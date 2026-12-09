//! Manajer Cloudflare Tunnel khusus desktop.
//!
//! Modul ini hanya dikompilasi pada target non-Android. Proses `cloudflared`
//! dijalankan sebagai child process dengan pip stdout/stderr yang terus dikuras
//! oleh thread latar belakang, sehingga child tidak pernah memblokir karena pipe
//! penuh. Token tunnel hanya dikirim lewat environment variable `TUNNEL_TOKEN`
//! dan TIDAK PERNAH ditulis ke argv, log, DTO, atau pesan error.
#![cfg(not(target_os = "android"))]

use crate::db::DbState;
use crate::lan_types::TunnelStatusView;
use rusqlite::Connection;
use std::io::{BufRead, BufReader, Write};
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
    pub(crate) public_url: Option<String>,
    /// Pesan error terakhir (tanpa token).
    pub(crate) last_error: Option<String>,
    /// Counter monotonic untuk membatalkan start lama yang tertunda.
    generation: u64,
}

impl Default for TunnelInner {
    fn default() -> Self {
        Self {
            child: None,
            status: "stopped".to_string(),
            mode: String::new(),
            public_url: None,
            last_error: None,
            generation: 0,
        }
    }
}

/// Managed state Tauri untuk siklus hidup cloudflared (quick/named tunnel).
///
/// `Drop` memastikan tidak ada proses `cloudflared` yatim saat aplikasi tutup.
#[derive(Default)]
pub struct TunnelHandle {
    inner: Mutex<TunnelInner>,
    /// Serialisasi operasi start agar dua start tidak saling menggantikan child.
    start_lock: tokio::sync::Mutex<()>,
    /// Serialisasi unduhan biner agar tidak ada dua penulis file bersamaan.
    install_lock: tokio::sync::Mutex<()>,
}

impl Drop for TunnelHandle {
    fn drop(&mut self) {
        // Ambil child lalu LEPASKAN mutex sebelum kill/wait yang memblokir.
        let child = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .child
            .take();
        if let Some(mut child) = child {
            let _ = child.kill();
            let _ = child.wait();
        }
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
/// - Menulis `<app_data>/bin/cloudflared.<uuid>.tmp` lalu rename atomik ke nama final.
/// - Menandai biner executable (0o755) pada Unix; file temporer dihapus bila gagal.
pub async fn ensure_cloudflared_binary(app: &AppHandle) -> Result<PathBuf, String> {
    if let Some(existing) = resolve_cloudflared_binary(app) {
        return Ok(existing);
    }
    // Serialisasi unduhan: dua pemanggil tidak boleh menulis biner bersamaan.
    let handle = app
        .try_state::<TunnelHandle>()
        .ok_or_else(|| "State tunnel tidak tersedia".to_string())?;
    let _install_guard = handle.install_lock.lock().await;
    // Cek ulang setelah mutex: pemanggil lain mungkin baru saja memasang biner.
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
    write_binary_atomically(&bin_dir, bytes.as_ref())
}

/// Tulis biner ke file temporer unik lalu pindahkan ke path final secara atomik.
///
/// Parameters:
/// - `bin_dir`: direktori tujuan pemasangan biner.
/// - `bytes`: isi biner cloudflared yang sudah divalidasi.
///
/// Returns:
/// - `Ok(PathBuf)` path biner final setelah rename.
/// - `Err(String)` bila create/write/sync/chmod/rename gagal.
///
/// Side effects:
/// - Membuat `cloudflared.<uuid>.tmp` dengan `create_new(true)`, menulis +
///   `sync_all`, menandai 0o755 pada Unix, lalu `fs::rename`.
/// - File temporer SELALU dihapus pada jalur gagal.
fn write_binary_atomically(bin_dir: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
    let final_path = bin_dir.join(CLOUDFLARED_FILE_NAME);
    let temporary = bin_dir.join(format!("cloudflared.{}.tmp", uuid::Uuid::new_v4()));
    let outcome = (|| -> Result<(), String> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|e| format!("Gagal membuat berkas sementara cloudflared: {e}"))?;
        file.write_all(bytes)
            .map_err(|e| format!("Gagal menulis biner cloudflared: {e}"))?;
        file.sync_all()
            .map_err(|e| format!("Gagal menyinkronkan biner cloudflared: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| format!("Gagal menandai cloudflared sebagai executable: {e}"))?;
        }
        std::fs::rename(&temporary, &final_path)
            .map_err(|e| format!("Gagal memasang biner cloudflared: {e}"))?;
        Ok(())
    })();
    if outcome.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    outcome.map(|()| final_path)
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
/// - `tunnel_token`: token named tunnel (hanya lewat env `TUNNEL_TOKEN`, bukan argv).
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
            command.arg("run");
            // Token lewat environment variable agar tidak terlihat di ps/process list.
            if let Some(token) = tunnel_token {
                command.env("TUNNEL_TOKEN", token);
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

/// Ambil child dan naikkan generation tanpa menahan mutex saat kill/wait.
///
/// Returns: child yang diambil (None bila tidak ada / state tidak tersedia).
///
/// Side effects: status `stopped`, mode `off`, URL/error dibersihkan, generation +1.
fn take_child_for_stop(app: &AppHandle) -> Option<Child> {
    let handle = app.try_state::<TunnelHandle>()?;
    let mut guard = inner_lock(&handle);
    guard.generation = guard.generation.wrapping_add(1);
    guard.status = "stopped".to_string();
    guard.mode = "off".to_string();
    guard.public_url = None;
    guard.last_error = None;
    guard.child.take()
}

/// Matikan dan tunggu child di luar mutex (dipakai caller sinkron).
fn kill_and_wait(mut child: Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// Terapkan status baru HANYA bila generation masih sama.
///
/// Parameters:
/// - `inner`: state runtime tunnel yang sudah dikunci.
/// - `my_gen`: generation yang dicatat saat start dimulai.
/// - `mode`/`status`/`public_url`/`last_error`: nilai baru yang akan ditulis.
///
/// Returns: `true` bila commit dilakukan, `false` bila sesi sudah usang.
///
/// Side effects: tidak ada I/O; murni mutasi state bersyarat (mudah diuji).
fn commit_if_current(
    inner: &mut TunnelInner,
    my_gen: u64,
    mode: &str,
    status: &str,
    public_url: Option<String>,
    last_error: Option<String>,
) -> bool {
    if inner.generation != my_gen {
        return false;
    }
    inner.mode = mode.to_string();
    inner.status = status.to_string();
    inner.public_url = public_url;
    inner.last_error = last_error;
    true
}

/// True bila child cloudflared sudah keluar sendiri; generasi usang = abort.
fn child_exited(app: &AppHandle, my_gen: u64) -> bool {
    let Some(handle) = app.try_state::<TunnelHandle>() else {
        return true;
    };
    let mut guard = inner_lock(&handle);
    // Stop/start lain sudah menggantikan sesi: jangan menyentuh child barunya.
    if guard.generation != my_gen {
        return true;
    }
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

/// Simpan status error HANYA untuk sesi aktif, lalu matikan child via spawn_blocking.
async fn set_tunnel_error(app: &AppHandle, my_gen: u64, message: &str) {
    let child = {
        let Some(handle) = app.try_state::<TunnelHandle>() else {
            return;
        };
        let mut guard = inner_lock(&handle);
        if guard.generation != my_gen {
            return;
        }
        guard.status = "error".to_string();
        guard.last_error = Some(message.to_string());
        guard.public_url = None;
        guard.child.take()
    };
    if let Some(child) = child {
        let _ = tokio::task::spawn_blocking(move || kill_and_wait(child)).await;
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
    if let Some(child) = take_child_for_stop(app) {
        kill_and_wait(child);
    }
}

/// Varian async: `kill()`/`wait()` berjalan di `spawn_blocking` agar runtime tidak stall.
///
/// Parameters:
/// - `app`: AppHandle Tauri yang mengelola [`TunnelHandle`].
///
/// Returns: tidak ada.
///
/// Side effects: sama dengan [`stop_tunnel`], tanpa memblokir thread async.
pub async fn stop_tunnel_async(app: &AppHandle) {
    if let Some(child) = take_child_for_stop(app) {
        let _ = tokio::task::spawn_blocking(move || kill_and_wait(child)).await;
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

    let (mut status, mode, mut public_url, last_error): (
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
    // Serialisasi start: dua start paralel tidak boleh saling menggantikan child.
    let handle = app
        .try_state::<TunnelHandle>()
        .ok_or_else(|| "State tunnel tidak tersedia".to_string())?;
    let _start_guard = handle.start_lock.lock().await;
    // Hentikan sesi lama, lalu buat generation baru milik sesi ini.
    stop_tunnel_async(app).await;
    let my_gen = {
        let mut guard = inner_lock(&handle);
        guard.generation = guard.generation.wrapping_add(1);
        guard.generation
    };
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
        let committed = {
            let mut guard = inner_lock(&handle);
            commit_if_current(&mut guard, my_gen, "custom", "running", Some(url), None)
        };
        if !committed {
            return Err("Start tunnel dibatalkan karena konfigurasi berubah.".to_string());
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
        // Simpan child HANYA bila sesi masih aktif; jika tidak, matikan di
        // spawn_blocking (di luar mutex) dan batalkan tanpa mengubah state.
        let mut child_slot = Some(child);
        let accepted = {
            let mut guard = inner_lock(&handle);
            if guard.generation != my_gen {
                false
            } else {
                guard.child = child_slot.take();
                guard.status = "starting".to_string();
                guard.mode = "named".to_string();
                guard.public_url = Some(url);
                guard.last_error = None;
                true
            }
        };
        if !accepted {
            if let Some(stale) = child_slot.take() {
                let _ = tokio::task::spawn_blocking(move || kill_and_wait(stale)).await;
            }
            return Err("Start tunnel dibatalkan karena tunnel dihentikan.".to_string());
        }

        tokio::time::sleep(Duration::from_millis(NAMED_STARTUP_CHECK_MS)).await;
        if child_exited(app, my_gen) {
            let message = "cloudflared berhenti segera setelah dijalankan. Periksa token tunnel dan koneksi internet.";
            set_tunnel_error(app, my_gen, message).await;
            return Err(message.to_string());
        }
        let committed = {
            let mut guard = inner_lock(&handle);
            let current_url = guard.public_url.clone();
            commit_if_current(&mut guard, my_gen, "named", "running", current_url, None)
        };
        if !committed {
            return Err("Start tunnel dibatalkan karena tunnel dihentikan.".to_string());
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
    let mut child_slot = Some(child);
    let accepted = {
        let mut guard = inner_lock(&handle);
        if guard.generation != my_gen {
            false
        } else {
            guard.child = child_slot.take();
            guard.status = "starting".to_string();
            guard.mode = "quick".to_string();
            guard.public_url = None;
            guard.last_error = None;
            true
        }
    };
    if !accepted {
        if let Some(stale) = child_slot.take() {
            let _ = tokio::task::spawn_blocking(move || kill_and_wait(stale)).await;
        }
        return Err("Start tunnel dibatalkan karena tunnel dihentikan.".to_string());
    }

    let mut ticker = tokio::time::interval(Duration::from_millis(250));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let outcome = tokio::time::timeout(Duration::from_secs(QUICK_URL_WAIT_SECONDS), async {
        loop {
            tokio::select! {
                maybe_url = url_rx.recv() => break maybe_url,
                _ = ticker.tick() => {
                    if child_exited(app, my_gen) {
                        break None;
                    }
                }
            }
        }
    })
    .await;

    match outcome {
        Ok(Some(url)) => {
            let committed = {
                let mut guard = inner_lock(&handle);
                commit_if_current(&mut guard, my_gen, "quick", "running", Some(url), None)
            };
            if !committed {
                return Err("Start tunnel dibatalkan karena tunnel dihentikan.".to_string());
            }
            status_view(app)
        }
        Ok(None) => {
            let message = "cloudflared berhenti sebelum URL quick tunnel tersedia. Periksa koneksi internet dan coba lagi.";
            set_tunnel_error(app, my_gen, message).await;
            Err(message.to_string())
        }
        Err(_) => {
            let message = "Waktu tunggu URL quick tunnel habis (25 detik). Periksa koneksi internet dan coba lagi.";
            set_tunnel_error(app, my_gen, message).await;
            Err(message.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        build_command, commit_if_current, extract_trycloudflare_url, validate_remote_url,
        write_binary_atomically, TunnelInner, CLOUDFLARED_FILE_NAME,
    };
    use std::path::Path;

    #[test]
    fn stale_generation_cannot_overwrite_status_or_public_url() {
        let mut inner = TunnelInner::default();
        inner.generation = 7;
        inner.status = "starting".to_string();
        inner.mode = "quick".to_string();

        // Sesi lama (generation 6) mencoba publish URL basi setelah di-stop.
        assert!(!commit_if_current(
            &mut inner,
            6,
            "quick",
            "running",
            Some("https://stale.trycloudflare.com".to_string()),
            None,
        ));
        assert_eq!(inner.status, "starting");
        assert_eq!(inner.public_url, None, "URL basi tidak boleh menang");

        // Sesi aktif generation 7 masih boleh commit.
        assert!(commit_if_current(
            &mut inner,
            7,
            "quick",
            "running",
            Some("https://fresh.trycloudflare.com".to_string()),
            None,
        ));
        assert_eq!(inner.status, "running");
        assert_eq!(
            inner.public_url.as_deref(),
            Some("https://fresh.trycloudflare.com")
        );
    }

    #[test]
    fn named_tunnel_command_uses_token_env_and_not_argv() {
        let token = "token-rahasia-named";
        let command = build_command(Path::new("cloudflared"), "named", 8080, Some(token))
            .expect("perintah named valid");
        let args: Vec<String> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args, vec!["tunnel", "--no-autoupdate", "run"]);
        assert!(
            !args.iter().any(|arg| arg.contains(token)),
            "token tidak boleh terlihat di argv/ps"
        );
        let token_env: Vec<_> = command
            .get_envs()
            .filter(|(key, _)| *key == "TUNNEL_TOKEN")
            .collect();
        assert_eq!(token_env.len(), 1, "TUNNEL_TOKEN wajib di-set tepat sekali");
        assert_eq!(
            token_env[0]
                .1
                .map(|value| value.to_string_lossy().into_owned())
                .as_deref(),
            Some(token)
        );
    }

    #[test]
    fn atomic_binary_write_commits_and_cleans_temp_on_failure() {
        let base = std::env::temp_dir().join(format!(
            "mikrokas_tunnel_install_{}_{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let bin_dir = base.join("bin");
        std::fs::create_dir_all(&bin_dir).expect("temp bin dir");
        let payload = vec![7u8; 2048];

        // Happy path: biner final terbentuk, tidak ada sisa .tmp.
        let installed = write_binary_atomically(&bin_dir, &payload).expect("install sukses");
        assert_eq!(installed, bin_dir.join(CLOUDFLARED_FILE_NAME));
        assert_eq!(std::fs::read(&installed).expect("baca biner"), payload);
        let temp_leftovers = |dir: &Path| -> usize {
            std::fs::read_dir(dir)
                .map(|entries| {
                    entries
                        .filter_map(Result::ok)
                        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
                        .count()
                })
                .unwrap_or(0)
        };
        assert_eq!(temp_leftovers(&bin_dir), 0, "temp dihapus setelah rename");

        // Failure path: rename ke direktori gagal, temp tetap dibersihkan.
        std::fs::remove_file(&installed).expect("hapus biner");
        std::fs::create_dir(&installed).expect("buat direktori penghalang rename");
        assert!(write_binary_atomically(&bin_dir, &payload).is_err());
        assert_eq!(temp_leftovers(&bin_dir), 0, "temp dihapus pada kegagalan");

        let _ = std::fs::remove_dir_all(&base);
    }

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
