//! Control endpoint lokal (127.0.0.1) untuk CLI `mikrokas-host`.
//!
//! Desain: `docs/designs/host-headless-cli-design.md` §5. Endpoint ini terpisah
//! dari LAN Server: bind loopback pada port acak, token acak per proses, dan
//! setiap request wajib header [`CONTROL_HEADER`].
//!
//! Semua route yang menyentuh data toko bersifat read-only. Tulisan yang
//! diizinkan hanya dua, keduanya bukan data toko:
//! - token pairing sementara pada `GET /qr`;
//! - konfigurasi tunnel pada `POST /tunnel/start` (`tunnel_mode`, `remote_url`,
//!   dan `tunnel_token` di `app_runtime_config` — konfigurasi tunnel, bukan data
//!   toko). Autentikasi endpoint ini adalah token kontrol, bukan sesi admin.

use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use rusqlite::OptionalExtension;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use crate::commands::lan_server_cmd::{self, LanServerStatusView};
use crate::db::DbState;
use crate::lan_types::TunnelStatusView;

/// Nama file penanda control endpoint di `app_data_dir()`.
pub const CONTROL_FILE: &str = "host_control.json";

/// Header wajib pada setiap request control endpoint.
pub const CONTROL_HEADER: &str = "X-MikroKas-Control";

/// Isi `host_control.json` milik proses Host yang mungkin sudah berjalan.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub(crate) struct ExistingInstance {
    pub(crate) port: u16,
    pub(crate) token: String,
    /// PID proses pemilik control endpoint; None untuk file format lama.
    #[serde(default)]
    pub(crate) pid: Option<u32>,
}

/// Parse isi `host_control.json` dengan validasi pertahanan header injection.
///
/// Parameters:
/// - `text`: isi file JSON `host_control.json`.
///
/// Returns:
/// - `Some(ExistingInstance)` bila JSON valid, port > 0, token ASCII terlihat.
/// - `None` bila file rusak/tidak valid.
///
/// Side effects: tidak ada (murni).
pub(crate) fn parse_control_file(text: &str) -> Option<ExistingInstance> {
    let file: ExistingInstance = serde_json::from_str(text).ok()?;
    if file.port == 0 {
        return None;
    }
    let token = file.token.trim();
    if token.is_empty() || !token.chars().all(|ch| ch.is_ascii_graphic()) {
        return None;
    }
    Some(file)
}

/// Keputusan keluar dari proses baru karena instance lain masih hidup.
///
/// Parameters:
/// - `own_pid`: PID proses yang baru mulai.
/// - `file`: isi control file milik instance lain.
/// - `status_ok`: true bila `GET /status` ke endpoint tersebut sukses (200).
///
/// Returns:
/// - `true` bila endpoint hidup dan pemiliknya BUKAN proses ini.
/// - `false` bila endpoint mati atau PID sama dengan proses ini.
///
/// Side effects: tidak ada (murni).
pub(crate) fn should_exit_for_existing_instance(
    own_pid: u32,
    file: &ExistingInstance,
    status_ok: bool,
) -> bool {
    if !status_ok {
        return false;
    }
    file.pid.map(|pid| pid != own_pid).unwrap_or(true)
}

/// Ambil kode status dari baris pertama respons HTTP (murni).
///
/// Parameters:
/// - `response`: teks respons HTTP mentah (minimal baris status).
///
/// Returns:
/// - `Some(u16)` kode status (mis. 200/401) bila baris status valid.
///
/// Side effects: tidak ada (murni).
fn parse_http_status_code(response: &str) -> Option<u16> {
    let line = response.lines().next()?.trim();
    let mut parts = line.split_whitespace();
    let version = parts.next()?;
    if !version.starts_with("HTTP/") {
        return None;
    }
    parts.next()?.parse::<u16>().ok()
}

/// Kirim request HTTP/1.1 minimal ke control endpoint loopback, kembalikan status.
///
/// Parameters:
/// - `port`: port loopback dari control file.
/// - `method`: `"GET"` atau `"POST"`.
/// - `path`: path endpoint, mis. `/status` atau `/show`.
/// - `token`: token header `X-MikroKas-Control`.
///
/// Returns:
/// - `Ok(status_code)` bila baris status respons terbaca.
/// - `Err(String)` bila koneksi/IO gagal atau respons tidak valid.
///
/// Side effects: membuka koneksi TCP singkat ke 127.0.0.1; tidak menulis state.
fn http_request_status(port: u16, method: &str, path: &str, token: &str) -> Result<u16, String> {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_millis(500))
        .map_err(|e| format!("tidak bisa menghubungi 127.0.0.1:{port}: {e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(1000)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(1000)));

    let request = format!(
        "{method} {path} HTTP/1.1\r\n\
         Host: 127.0.0.1:{port}\r\n\
         {CONTROL_HEADER}: {token}\r\n\
         Accept: application/json\r\n\
         Content-Length: 0\r\n\
         Connection: close\r\n\r\n"
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|e| format!("gagal mengirim request: {e}"))?;
    stream
        .flush()
        .map_err(|e| format!("gagal flush request: {e}"))?;

    let mut buffer = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => {
                buffer.extend_from_slice(&chunk[..read]);
                if buffer.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::TimedOut => break,
            Err(e) => return Err(format!("gagal membaca respons: {e}")),
        }
    }
    let text = String::from_utf8_lossy(&buffer);
    parse_http_status_code(&text).ok_or_else(|| "respons HTTP tidak valid".to_string())
}

/// Cari instance MikroKas lain yang control endpoint-nya masih hidup.
///
/// Parameters:
/// - `app_data_dir`: direktori data aplikasi tempat `host_control.json` berada.
///
/// Returns:
/// - `Some(ExistingInstance)` bila file menunjuk endpoint hidup milik proses
///   lain (PID berbeda dari proses ini).
/// - `None` bila file tidak ada, rusak, mati, atau milik proses ini sendiri.
///
/// Side effects: membaca file dan melakukan probe `GET /status` singkat.
pub(crate) fn find_live_existing_instance(app_data_dir: &Path) -> Option<ExistingInstance> {
    let path = app_data_dir.join(CONTROL_FILE);
    let text = std::fs::read_to_string(path).ok()?;
    let info = parse_control_file(&text)?;
    if info.pid == Some(std::process::id()) {
        return None;
    }
    let status_ok = http_request_status(info.port, "GET", "/status", &info.token)
        .map(|status| status == 200)
        .unwrap_or(false);
    if should_exit_for_existing_instance(std::process::id(), &info, status_ok) {
        Some(info)
    } else {
        None
    }
}

/// Tampilkan jendela instance Host yang sudah hidup lalu kembalikan info-nya.
///
/// Parameters:
/// - `app_data_dir`: direktori data aplikasi (lokasi `host_control.json`).
///
/// Returns:
/// - `Some(ExistingInstance)` bila ada instance hidup dan `POST /show` telah
///   dicoba (berhasil atau tidak, proses baru tetap harus keluar).
/// - `None` bila tidak ada instance hidup; pemanggil lanjut boot normal.
///
/// Side effects:
/// - Mengirim `POST /show` ke control endpoint instance lama (token-protected).
/// - Menulis log hasil probe/attach.
pub(crate) fn attach_to_existing_instance(app_data_dir: &Path) -> Option<ExistingInstance> {
    let existing = find_live_existing_instance(app_data_dir)?;
    match http_request_status(existing.port, "POST", "/show", &existing.token) {
        Ok(status) if (200..300).contains(&status) => {
            crate::logger::log(&format!(
                "APP: instance lain aktif (PID {:?}, port kontrol {}); jendela ditampilkan",
                existing.pid, existing.port
            ));
        }
        Ok(status) => {
            crate::logger::log(&format!(
                "APP: instance lain aktif (PID {:?}) tetapi POST /show dibalas HTTP {status}",
                existing.pid
            ));
        }
        Err(e) => {
            crate::logger::log(&format!(
                "APP: instance lain aktif (PID {:?}) tetapi POST /show gagal: {e}",
                existing.pid
            ));
        }
    }
    Some(existing)
}

/// State bersama handler: handle aplikasi + token proses ini.
#[derive(Clone)]
struct ControlState {
    app: AppHandle,
    token: String,
}

/// Cek header `X-MikroKas-Control` terhadap token proses (murni, tanpa I/O).
///
/// Parameters:
/// - `headers`: header request masuk.
/// - `token`: token yang ditulis ke `host_control.json`.
///
/// Returns:
/// - `true` bila header ada dan nilainya sama persis dengan `token`.
/// - `false` bila header hilang, bukan teks valid, atau token kosong/berbeda.
///
/// Side effects: tidak ada; dipakai middleware dan unit test.
///
/// Perbandingan dilakukan constant-time (lihat [`constant_time_eq`]) agar waktu
/// respons tidak membocorkan berapa byte awal token yang sudah benar.
pub fn control_token_matches(headers: &HeaderMap, token: &str) -> bool {
    let expected = token.trim();
    if expected.is_empty() {
        return false;
    }
    let Some(value) = headers
        .get(CONTROL_HEADER)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    constant_time_eq(value.trim().as_bytes(), expected.as_bytes())
}

/// Bandingkan dua byte-slice tanpa keluar lebih awal saat byte berbeda.
///
/// Parameters:
/// - `left`, `right`: byte yang dibandingkan (boleh beda panjang).
///
/// Returns:
/// - `true` bila panjang dan seluruh byte identik.
///
/// Side effects: tidak ada. Selisih panjang dilipat ke akumulator, bukan
/// `return false` dini, dan loop selalu menempuh panjang terpanjang sehingga
/// jumlah iterasi hanya bergantung pada panjang, bukan isi token.
fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    // XOR panjang: nol hanya bila panjang sama. `usize` penuh, bukan cast ke u8,
    // supaya selisih kelipatan 256 tidak salah dianggap sama.
    let mut diff = left.len() ^ right.len();
    let len = left.len().max(right.len());
    for index in 0..len {
        // Byte di luar batas dibaca sebagai 0; tidak ada panic.
        let l = left.get(index).copied().unwrap_or(0);
        let r = right.get(index).copied().unwrap_or(0);
        diff |= usize::from(l ^ r);
    }
    diff == 0
}

/// Tentukan port efektif `POST /start` (murni, tanpa I/O).
///
/// Parameters:
/// - `configured`: `server_port` tersimpan dari `app_runtime_config`.
/// - `requested`: port opsional dari query string CLI (`?port=`).
///
/// Returns:
/// - Port yang diminta bila > 0, selain itu `configured` di-clamp ke 1..=65535.
///
/// Side effects: tidak ada.
fn resolve_start_port(configured: i64, requested: Option<u16>) -> u16 {
    if let Some(port) = requested.filter(|port| *port > 0) {
        return port;
    }
    configured.clamp(1, u16::MAX as i64) as u16
}

/// Jalankan control endpoint: tulis `host_control.json` lalu serve di thread sendiri.
///
/// Parameters:
/// - `app`: handle aplikasi (dipakai handler untuk akses `DbState`/LAN state).
///
/// Returns:
/// - `Ok(port)`: port loopback tempat endpoint melayani.
/// - `Err(String)`: bind/file gagal atau thread tidak bisa dibuat.
///
/// Side effects:
/// - Menulis `host_control.json` (mode 0600 di Unix) di `app_data_dir()`.
/// - Menjalankan thread dengan runtime Tokio sampai proses berakhir.
pub fn spawn(app: AppHandle) -> Result<u16, String> {
    let token = uuid::Uuid::new_v4().to_string();
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .map_err(|e| format!("gagal bind 127.0.0.1: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("gagal membaca port lokal: {e}"))?
        .port();
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("gagal set nonblocking: {e}"))?;
    write_control_file(&app, port, &token)?;

    let state = ControlState {
        app,
        token: token.clone(),
    };
    let router = Router::new()
        .route("/status", get(handle_status))
        .route("/show", post(handle_show))
        .route("/start", post(handle_start))
        .route("/stop", post(handle_stop))
        .route("/qr", get(handle_qr))
        .route("/tunnel", get(handle_tunnel_status))
        .route("/tunnel/start", post(handle_tunnel_start))
        .route("/tunnel/stop", post(handle_tunnel_stop))
        .route("/tunnel/install", post(handle_tunnel_install))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            require_control_token,
        ))
        .with_state(state);

    std::thread::Builder::new()
        .name("mikrokas-host-control".to_string())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(e) => {
                    crate::logger::log(&format!("HOST_CONTROL: gagal membuat runtime: {e}"));
                    return;
                }
            };
            runtime.block_on(async move {
                let listener = match tokio::net::TcpListener::from_std(listener) {
                    Ok(listener) => listener,
                    Err(e) => {
                        crate::logger::log(&format!("HOST_CONTROL: listener tidak valid: {e}"));
                        return;
                    }
                };
                if let Err(e) = axum::serve(listener, router).await {
                    crate::logger::log(&format!("HOST_CONTROL: berhenti dengan error: {e}"));
                }
            });
        })
        .map_err(|e| format!("gagal menjalankan thread control: {e}"))?;
    Ok(port)
}

/// Tulis `{ port, token, pid }` ke `app_data_dir()/host_control.json`.
///
/// Returns:
/// - `Ok(PathBuf)` bila file tertulis (dan 0600 di Unix).
/// - `Err(String)` bila direktori/file tidak bisa dibuat.
///
/// Side effects: membuat direktori data bila perlu dan menulis file token.
fn write_control_file(app: &AppHandle, port: u16, token: &str) -> Result<std::path::PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("app_data_dir tidak tersedia: {e}"))?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("gagal membuat direktori data: {e}"))?;
    let path = dir.join(CONTROL_FILE);
    let payload = json!({ "port": port, "token": token, "pid": std::process::id() });
    let bytes = serde_json::to_vec_pretty(&payload).map_err(|e| e.to_string())?;
    write_private_file(&path, &bytes)?;
    Ok(path)
}

/// Tulis `bytes` ke `path` dengan izin 0600 sejak file dibuat (Unix).
///
/// Parameters:
/// - `path`: tujuan tulis (file lama ditimpa).
/// - `bytes`: isi file.
///
/// Returns:
/// - `Ok(())` bila seluruh byte tertulis.
/// - `Err(String)` bila file tidak bisa dibuka/ditulis.
///
/// Side effects: membuat/menimpa file. Di Unix file dibuka dengan `mode(0o600)`
/// sehingga tidak pernah ada jendela waktu di mana token sudah tertulis tetapi
/// masih bisa dibaca pengguna lain (pola lama `write` lalu `chmod`). `chmod`
/// susulan lewat handle menutup kasus file lama yang dibuat versi sebelumnya
/// dengan izin lebih longgar. Windows tetap memakai `fs::write` (ACL, bukan mode).
fn write_private_file(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
            .map_err(|e| format!("gagal membuka {CONTROL_FILE}: {e}"))?;
        file.write_all(bytes)
            .map_err(|e| format!("gagal menulis {CONTROL_FILE}: {e}"))?;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("gagal mengatur izin {CONTROL_FILE}: {e}"))?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, bytes).map_err(|e| format!("gagal menulis {CONTROL_FILE}: {e}"))
    }
}

/// Keputusan otorisasi control endpoint (murni, tanpa I/O).
///
/// Parameters:
/// - `headers`: header request masuk.
/// - `token`: token proses.
///
/// Returns:
/// - `Ok(())` bila [`control_token_matches`] menerima header → request dilanjutkan.
/// - `Err(Response)` berstatus 401 berisi pesan siap kirim.
///
/// Side effects: tidak ada. Dipisah dari middleware agar jalur penolakan bisa
/// diuji tanpa menjalankan server HTTP atau membuat `AppHandle`.
fn authorize_control(headers: &HeaderMap, token: &str) -> Result<(), Response> {
    if control_token_matches(headers, token) {
        return Ok(());
    }
    Err((
        StatusCode::UNAUTHORIZED,
        Json(json!({ "error": "Token kontrol tidak cocok; jalankan ulang aplikasi" })),
    )
        .into_response())
}

/// Middleware token: tolak request tanpa header yang cocok dengan 401.
async fn require_control_token(
    State(state): State<ControlState>,
    headers: HeaderMap,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    match authorize_control(&headers, &state.token) {
        Ok(()) => next.run(request).await,
        Err(response) => response,
    }
}

/// `GET /status` → status LAN Server + mode/setup/endpoints (read-only).
async fn handle_status(State(state): State<ControlState>) -> Response {
    match status_payload(&state.app) {
        Ok(payload) => Json(payload).into_response(),
        Err(e) => error_response(e),
    }
}

/// `POST /show` → tampilkan/fokuskan jendela utama instance yang sedang hidup.
async fn handle_show(State(state): State<ControlState>) -> Response {
    crate::show_main_window(&state.app);
    Json(json!({ "shown": true })).into_response()
}

/// `POST /start[?port=N]` → nyalakan LAN Server tanpa menulis `server_port`.
async fn handle_start(
    State(state): State<ControlState>,
    Query(query): Query<StartQuery>,
) -> Response {
    match start_server(&state.app, query.port) {
        Ok((running, port)) => Json(json!({ "running": running, "port": port })).into_response(),
        Err(e) => error_response(e),
    }
}

/// `POST /stop` → hentikan LAN Server + tunnel aktif + proses MikroKas yatim.
async fn handle_stop(State(state): State<ControlState>) -> Response {
    let terminated = crate::lan_server::stop_lan_server_thorough(&state.app);
    Json(json!({ "running": false, "terminated": terminated })).into_response()
}

/// `GET /qr` → payload pairing + PNG base64 (token pairing sementara).
async fn handle_qr(State(state): State<ControlState>) -> Response {
    match lan_server_cmd::generate_pairing_qr_control(&state.app) {
        Ok(qr) => Json(qr).into_response(),
        Err(e) => error_response(e),
    }
}

/// `GET /tunnel` → mode/status/url/flag token tunnel (read-only).
async fn handle_tunnel_status(State(state): State<ControlState>) -> Response {
    match tunnel_payload(&state.app) {
        Ok(payload) => Json(payload).into_response(),
        Err(e) => error_response(e),
    }
}

/// `POST /tunnel/start?mode=quick|named|custom[&url=..][&token=..]`.
///
/// Side effects (sengaja didokumentasikan):
/// - Menulis konfigurasi tunnel ke `app_runtime_config` (`tunnel_mode`,
///   `remote_url`, dan `tunnel_token` bila dikirim) — konfigurasi tunnel, BUKAN
///   data toko. Mode `named`/`custom` wajib menyertakan `url`.
/// - Menjalankan child `cloudflared` pada port LAN Server yang aktif.
async fn handle_tunnel_start(
    State(state): State<ControlState>,
    Query(query): Query<TunnelStartQuery>,
) -> Response {
    let mode = match validate_tunnel_start_mode(query.mode.as_deref()) {
        Ok(mode) => mode,
        Err(message) => return bad_request_response(message),
    };
    let url = query
        .url
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if tunnel_start_requires_url(&mode) && url.is_none() {
        return bad_request_response(format!("Mode {mode} memerlukan parameter url."));
    }
    let token = query
        .token
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if let Err(message) =
        lan_server_cmd::save_remote_config_internal(&state.app, &mode, url, token, false)
    {
        return error_response(message);
    }
    match lan_server_cmd::start_remote_tunnel_internal(&state.app, Some(&mode)).await {
        Ok(view) => Json(tunnel_payload_from(&view)).into_response(),
        Err(message) => error_response(message),
    }
}

/// `POST /tunnel/stop` → hentikan proses tunnel, lalu kembalikan status.
async fn handle_tunnel_stop(State(state): State<ControlState>) -> Response {
    match lan_server_cmd::stop_remote_tunnel_internal(&state.app) {
        Ok(view) => Json(tunnel_payload_from(&view)).into_response(),
        Err(message) => error_response(message),
    }
}

/// `POST /tunnel/install` → unduh/pasang biner cloudflared resmi, lalu status.
///
/// Side effects: menulis `<app_data>/bin/cloudflared` bila belum ada.
async fn handle_tunnel_install(State(state): State<ControlState>) -> Response {
    match lan_server_cmd::ensure_cloudflared_internal(&state.app).await {
        Ok(view) => Json(tunnel_payload_from(&view)).into_response(),
        Err(message) => error_response(message),
    }
}

/// Query `POST /tunnel/start`.
#[derive(Debug, Default, serde::Deserialize)]
struct TunnelStartQuery {
    mode: Option<String>,
    url: Option<String>,
    token: Option<String>,
}

/// Validasi mode `POST /tunnel/start` (murni, tanpa I/O).
///
/// Returns:
/// - `Ok(mode)` ternormalisasi untuk `quick`/`named`/`custom`.
/// - `Err(String)` untuk `off`, mode kosong, atau nilai lain.
fn validate_tunnel_start_mode(mode: Option<&str>) -> Result<String, String> {
    let mode = mode.map(str::trim).unwrap_or("").to_ascii_lowercase();
    if matches!(mode.as_str(), "quick" | "named" | "custom") {
        return Ok(mode);
    }
    Err(format!(
        "Mode tunnel tidak valid: {mode}. Pilih quick, named, atau custom."
    ))
}

/// True bila mode membutuhkan `url` pada `POST /tunnel/start` (named/custom).
fn tunnel_start_requires_url(mode: &str) -> bool {
    matches!(mode, "named" | "custom")
}

/// Bentuk respons tunnel control endpoint (murni, tanpa I/O).
///
/// `url` memakai URL publik aktif; bila tunnel belum berjalan, URL remote
/// tersimpan dipakai agar pengguna tetap melihat konfigurasinya.
fn tunnel_payload_from(view: &TunnelStatusView) -> Value {
    json!({
        "tunnel_mode": view.mode,
        "running": view.status == "running",
        "url": view.public_url.clone().or_else(|| view.remote_url.clone()),
        "has_token": view.has_tunnel_token,
    })
}

/// Baca status tunnel lewat helper internal (tanpa sesi admin).
fn tunnel_payload(app: &AppHandle) -> Result<Value, String> {
    let view = lan_server_cmd::tunnel_status_internal(app)?;
    Ok(tunnel_payload_from(&view))
}

/// Response 400 standar untuk parameter tunnel yang tidak valid.
fn bad_request_response(message: String) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({ "error": message }))).into_response()
}

/// Query opsional `POST /start?port=N`.
#[derive(Debug, Default, serde::Deserialize)]
struct StartQuery {
    port: Option<u16>,
}

/// Susun payload `/status` dari `build_status` + kolom config yang dibutuhkan CLI.
fn status_payload(app: &AppHandle) -> Result<Value, String> {
    let status: LanServerStatusView = lan_server_cmd::build_status(app);
    let (mode, setup_completed) = read_runtime_flags(app)?;
    let mut value = serde_json::to_value(&status).map_err(|e| e.to_string())?;
    if let Some(object) = value.as_object_mut() {
        object.insert("mode".to_string(), json!(mode));
        object.insert("setup_completed".to_string(), json!(setup_completed));
        object.insert(
            "endpoints".to_string(),
            json!(status_endpoints(&status)),
        );
    }
    Ok(value)
}

/// Endpoint LAN aktif (`http://<ip>:<port>`) untuk ditampilkan CLI.
fn status_endpoints(status: &LanServerStatusView) -> Vec<String> {
    let Some(port) = status.port else {
        return Vec::new();
    };
    lan_server_cmd::build_qr_endpoints(&status.local_ips, port as i64, None)
}

/// Baca `mode` + `setup_completed` tanpa memicu seed/`ensure_*` (read-only).
fn read_runtime_flags(app: &AppHandle) -> Result<(String, bool), String> {
    let state = app
        .try_state::<DbState>()
        .ok_or_else(|| "state database belum siap".to_string())?;
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    let row: Option<(String, i64)> = conn
        .query_row(
            "SELECT mode, setup_completed FROM app_runtime_config WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    Ok(row
        .map(|(mode, setup)| (mode, setup != 0))
        .unwrap_or_else(|| ("standalone".to_string(), false)))
}

/// Nyalakan LAN Server pada port tersimpan (atau port permintaan CLI).
///
/// Returns:
/// - `Ok((true, port_aktif))` bila server berjalan (idempoten).
/// - `Err(String)` bila prasyarat server gagal atau bind ditolak.
///
/// Side effects:
/// - Memanggil `lan_server::start_lan_server`. `server_port` di DB hanya
///   diubah oleh `start_lan_server` bila port fallback dipakai (port diminta
///   yang tersedia tidak menulis DB); endpoint ini sendiri tetap read-only
///   terhadap kolom konfigurasi lain.
fn start_server(app: &AppHandle, requested_port: Option<u16>) -> Result<(bool, u16), String> {
    let configured = {
        let state = app
            .try_state::<DbState>()
            .ok_or_else(|| "state database belum siap".to_string())?;
        let conn = state.0.lock().map_err(|e| e.to_string())?;
        // Client PC / standalone tidak boleh membuka port server.
        lan_server_cmd::ensure_server_mode(&conn)?;
        lan_server_cmd::read_server_port(&conn)
    };
    let port = resolve_start_port(configured, requested_port);
    let actual = crate::lan_server::start_lan_server(app, port)?;
    Ok((true, actual))
}

/// Response error JSON standar control endpoint.
fn error_response(message: String) -> Response {
    (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": message }))).into_response()
}

#[cfg(test)]
mod tests {
    use super::{
        authorize_control, constant_time_eq, control_token_matches,
        find_live_existing_instance, parse_control_file, parse_http_status_code,
        resolve_start_port, should_exit_for_existing_instance, tunnel_payload_from,
        tunnel_start_requires_url, validate_tunnel_start_mode, write_private_file,
        ExistingInstance, CONTROL_FILE, CONTROL_HEADER,
    };
    use crate::commands::lan_server_cmd::{
        ensure_server_mode, read_server_port, SERVER_MODE_REQUIRED,
    };
    use crate::lan_types::TunnelStatusView;
    use axum::http::{HeaderMap, HeaderValue, StatusCode};
    use rusqlite::{params, Connection};

    /// DB uji minimal: kolom config yang dipakai control endpoint.
    fn test_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE app_runtime_config (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                mode TEXT NOT NULL DEFAULT 'server',
                server_port INTEGER NOT NULL DEFAULT 8080,
                server_ip TEXT,
                setup_completed INTEGER NOT NULL DEFAULT 0,
                server_instance_id TEXT,
                updated_at TEXT NOT NULL DEFAULT (datetime('now'))
            );",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO app_runtime_config (id, mode, server_port)
             VALUES (1, 'server', 9091)",
            params![],
        )
        .unwrap();
        conn
    }

    /// Snapshot seluruh kolom yang bisa berubah agar tulisan tak sengaja terdeteksi.
    fn row_snapshot(conn: &Connection) -> (String, i64, Option<String>, String) {
        conn.query_row(
            "SELECT mode, server_port, server_ip, updated_at
             FROM app_runtime_config WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap()
    }

    fn headers(value: Option<&str>) -> HeaderMap {
        let mut map = HeaderMap::new();
        if let Some(value) = value {
            map.insert(CONTROL_HEADER, HeaderValue::from_str(value).unwrap());
        }
        map
    }

    #[test]
    fn control_token_matches_accepts_exact_token() {
        let token = "6f1c9a8e-3a6d-4a1c-9f4c-1f0f0c0d0e0f";
        assert!(control_token_matches(&headers(Some(token)), token));
    }

    #[test]
    fn control_token_matches_rejects_missing_or_wrong_token() {
        let token = "token-benar";
        assert!(!control_token_matches(&headers(None), token));
        assert!(!control_token_matches(&headers(Some("token-salah")), token));
        // Token kosong tidak boleh lolos walaupun header juga kosong.
        assert!(!control_token_matches(&headers(Some("")), ""));
    }

    /// Kasus terdekat: beda satu byte terakhir, prefix, dan panjang berbeda.
    /// Menutup jalur constant-time di [`constant_time_eq`].
    #[test]
    fn control_token_matches_rejects_near_miss_tokens() {
        let token = "0123456789abcdef";
        assert!(!control_token_matches(&headers(Some("0123456789abcdee")), token));
        assert!(!control_token_matches(&headers(Some("0123456789abcde")), token));
        assert!(!control_token_matches(&headers(Some("z123456789abcdef")), token));
        assert!(control_token_matches(&headers(Some(token)), token));
    }

    #[test]
    fn constant_time_eq_handles_all_lengths() {
        assert!(constant_time_eq(b"abcdef", b"abcdef"));
        assert!(!constant_time_eq(b"abcdef", b"abcdeg"));
        assert!(!constant_time_eq(b"abcdef", b"abcde"));
        assert!(!constant_time_eq(b"abcde", b"abcdef"));
        assert!(!constant_time_eq(b"abcdef", b"zbcdef"));
        assert!(!constant_time_eq(b"", b"a"));
        assert!(constant_time_eq(b"", b""));
    }

    /// F6: jalur penolakan middleware (401) tanpa menjalankan server HTTP.
    #[test]
    fn authorize_control_returns_401_for_missing_or_wrong_token() {
        let token = "token-benar";
        let missing = authorize_control(&headers(None), token).expect_err("header hilang harus 401");
        assert_eq!(missing.status(), StatusCode::UNAUTHORIZED);
        let wrong =
            authorize_control(&headers(Some("token-salah")), token).expect_err("token salah harus 401");
        assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);
        assert!(authorize_control(&headers(Some(token)), token).is_ok());
    }

    /// F3: file token harus 0600 sejak dibuat, juga saat menimpa file lama.
    #[cfg(unix)]
    #[test]
    fn write_private_file_creates_token_with_0600() {
        use std::os::unix::fs::PermissionsExt;

        let path = std::env::temp_dir().join(format!(
            "mikrokas-host-control-{}.json",
            uuid::Uuid::new_v4()
        ));

        write_private_file(&path, b"{\"token\":\"baru\"}").unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "file token baru harus 0600 sejak dibuat");
        assert_eq!(std::fs::read(&path).unwrap(), b"{\"token\":\"baru\"}");

        // File lama ber-0644 (versi sebelumnya) harus ikut dipersempit saat ditimpa.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_private_file(&path, b"{\"token\":\"lagi\"}").unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "file token lama harus dipersempit ke 0600");

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn read_server_port_reads_without_writing_row() {
        let conn = test_db();
        let before = row_snapshot(&conn);
        assert_eq!(read_server_port(&conn), 9091);
        assert_eq!(row_snapshot(&conn), before, "server_port tidak boleh berubah");
    }

    #[test]
    fn resolve_start_port_prefers_requested_then_clamps_configured() {
        assert_eq!(resolve_start_port(8080, None), 8080);
        assert_eq!(resolve_start_port(8080, Some(9091)), 9091);
        assert_eq!(resolve_start_port(0, None), 1);
        assert_eq!(resolve_start_port(70000, None), 65535);
        // Port 0 dari query diabaikan (bukan permintaan valid).
        assert_eq!(resolve_start_port(8080, Some(0)), 8080);
    }

    #[test]
    fn start_endpoint_rejects_non_server_mode() {
        // Mode server: lolos guard.
        let server = test_db();
        assert!(ensure_server_mode(&server).is_ok());

        // Client PC / standalone: ditolak sebelum mencoba bind port.
        for mode in ["client_pc", "standalone"] {
            let conn = test_db();
            conn.execute(
                "UPDATE app_runtime_config SET mode = ?1 WHERE id = 1",
                params![mode],
            )
            .unwrap();
            let err = ensure_server_mode(&conn).unwrap_err();
            assert_eq!(err, SERVER_MODE_REQUIRED, "mode {mode}");
        }
    }

    #[test]
    fn validate_tunnel_start_mode_accepts_known_modes_only() {
        assert_eq!(validate_tunnel_start_mode(Some(" quick ")).unwrap(), "quick");
        assert_eq!(validate_tunnel_start_mode(Some("NAMED")).unwrap(), "named");
        assert_eq!(validate_tunnel_start_mode(Some("custom")).unwrap(), "custom");
        // `off` bukan aksi start; endpoint stop dipakai untuk mematikan tunnel.
        assert!(validate_tunnel_start_mode(Some("off")).is_err());
        assert!(validate_tunnel_start_mode(Some("chat")).is_err());
        assert!(validate_tunnel_start_mode(None).is_err());
        assert!(validate_tunnel_start_mode(Some("")).is_err());
    }

    #[test]
    fn tunnel_start_requires_url_only_for_named_and_custom() {
        assert!(!tunnel_start_requires_url("quick"));
        assert!(tunnel_start_requires_url("named"));
        assert!(tunnel_start_requires_url("custom"));
        // Mode di luar daftar tidak meminta URL; validasi mode yang menolaknya.
        assert!(!tunnel_start_requires_url("off"));
    }

    #[test]
    fn tunnel_payload_from_maps_status_url_and_token_flag() {
        let running = TunnelStatusView {
            installed: true,
            binary_path: Some("/data/bin/cloudflared".to_string()),
            status: "running".to_string(),
            mode: "quick".to_string(),
            public_url: Some("https://abc.trycloudflare.com".to_string()),
            remote_url: None,
            has_tunnel_token: true,
            last_error: None,
        };
        let payload = tunnel_payload_from(&running);
        assert_eq!(payload["tunnel_mode"], "quick");
        assert_eq!(payload["running"], true);
        assert_eq!(payload["url"], "https://abc.trycloudflare.com");
        assert_eq!(payload["has_token"], true);
        // Field internal (binary_path/last_error) tidak ikut ke CLI.
        assert!(payload.get("binary_path").is_none());

        // Tunnel berhenti: `running` false dan URL tersimpan tetap terlihat.
        let stopped = TunnelStatusView {
            status: "stopped".to_string(),
            mode: "named".to_string(),
            public_url: None,
            remote_url: Some("https://kasir.toko.id".to_string()),
            ..TunnelStatusView::default()
        };
        let payload = tunnel_payload_from(&stopped);
        assert_eq!(payload["running"], false);
        assert_eq!(payload["url"], "https://kasir.toko.id");
        assert_eq!(payload["has_token"], false);
    }

    #[test]
    fn parse_control_file_validates_port_token_and_pid() {
        let valid = parse_control_file(
            r#"{"port": 41234, "token": "abc-123_XYZ", "pid": 777}"#,
        )
        .expect("file kontrol valid");
        assert_eq!(
            valid,
            ExistingInstance {
                port: 41234,
                token: "abc-123_XYZ".to_string(),
                pid: Some(777),
            }
        );
        // File format lama tanpa pid tetap diterima.
        let legacy = parse_control_file(r#"{"port": 41234, "token": "abc"}"#)
            .expect("format lama valid");
        assert_eq!(legacy.pid, None);
        assert!(parse_control_file(r#"{"port": 0, "token": "abc"}"#).is_none());
        assert!(parse_control_file(r#"{"port": 1234, "token": ""}"#).is_none());
        assert!(parse_control_file("{\"port\":1234,\"token\":\"a\r\nX: y\"}").is_none());
        assert!(parse_control_file("bukan json").is_none());
    }

    #[test]
    fn should_exit_only_when_live_and_owned_by_other_process() {
        let other = ExistingInstance {
            port: 4000,
            token: "tok".to_string(),
            pid: Some(200),
        };
        assert!(should_exit_for_existing_instance(100, &other, true));
        assert!(!should_exit_for_existing_instance(100, &other, false));
        let same = ExistingInstance {
            pid: Some(100),
            ..other.clone()
        };
        assert!(!should_exit_for_existing_instance(100, &same, true));
        // PID tidak tercatat: endpoint hidup tetap dianggap instance lain.
        let legacy = ExistingInstance {
            pid: None,
            ..other
        };
        assert!(should_exit_for_existing_instance(100, &legacy, true));
    }

    #[test]
    fn parse_http_status_reads_status_line_only() {
        assert_eq!(parse_http_status_code("HTTP/1.1 200 OK\r\n\r\n"), Some(200));
        assert_eq!(parse_http_status_code("HTTP/1.0 401 Unauthorized"), Some(401));
        assert_eq!(parse_http_status_code("garbage"), None);
        assert_eq!(parse_http_status_code("HTTP/1.1 abc"), None);
        assert_eq!(parse_http_status_code(""), None);
    }

    #[test]
    fn find_live_existing_instance_probes_status_and_requires_matching_token() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock control");
        let port = listener.local_addr().unwrap().port();
        let token = "token-uji-123";
        let token_clone = token.to_string();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut buffer = [0u8; 2048];
            let read = stream.read(&mut buffer).unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..read]).to_string();
            let authorized = request.contains(&format!("X-MikroKas-Control: {token_clone}"));
            let response = if authorized {
                "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}"
            } else {
                "HTTP/1.1 401 Unauthorized\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}"
            };
            let _ = stream.write_all(response.as_bytes());
        });

        let dir = std::env::temp_dir().join(format!(
            "mikrokas-host-control-probe-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(CONTROL_FILE);
        std::fs::write(
            &path,
            format!(r#"{{"port": {port}, "token": "{token}", "pid": 999999}}"#),
        )
        .unwrap();

        let found = find_live_existing_instance(&dir).expect("instance hidup terdeteksi");
        assert_eq!(found.port, port);
        assert_eq!(found.token, token);
        handle.join().expect("thread mock selesai");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
