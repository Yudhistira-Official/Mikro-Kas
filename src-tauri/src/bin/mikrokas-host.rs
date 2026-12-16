//! CLI `mikrokas-host` — kontrol MikroKas Host tanpa membuka jendela.
//!
//! Desain: `docs/designs/host-headless-cli-design.md` §6. Binary ini TIDAK
//! pernah membuka SQLite: semua aksi dikirim ke control endpoint lokal
//! (`host_control.rs`) lewat HTTP loopback dengan header token.
//!
//! Pemakaian:
//! ```text
//! mikrokas-host                       menu interaktif (TUI)
//! mikrokas-host start [--port N] [--tray]
//! mikrokas-host stop
//! mikrokas-host status [--json]
//! mikrokas-host qr [--png <path>] [--ascii]
//! mikrokas-host tunnel status
//! mikrokas-host tunnel start --mode quick|named|custom [--url URL] [--token TOKEN]
//! mikrokas-host tunnel stop
//! mikrokas-host tunnel install
//! ```
//!
//! Tanpa argumen CLI membuka TUI layar penuh (raw mode + alternate screen,
//! `crossterm`) seperti agent harness di terminal. Subcommand tetap ada untuk
//! skrip: exit code dan output tidak berubah.
//!
//! Parsing arg manual, HTTP memakai `std::net::TcpStream` + `serde_json`, QR
//! terminal memakai `qrcode` (EC level `L`) yang digambar ulang lewat renderer
//! `qr2term` (blok setengah Unicode + warna terbalik).

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command as ProcessCommand, Stdio};
use std::time::{Duration, Instant, SystemTime};

use base64::Engine as _;
use crossterm::cursor::{Hide, MoveTo, Show};
use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use crossterm::style::{Attribute, Print, SetAttribute};
use crossterm::terminal::{
    self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen,
};
use crossterm::{execute, queue};
use serde_json::Value;

/// Header wajib pada setiap request control endpoint (sama dengan WP-B).
const CONTROL_HEADER: &str = "X-MikroKas-Control";

/// Nama file penanda control endpoint di `app_data_dir()` (sama dengan WP-B).
const CONTROL_FILE: &str = "host_control.json";

/// Identifier Tauri; menentukan nama direktori data aplikasi.
const APP_IDENTIFIER: &str = "com.yudhis.mikrokas";

/// Batas waktu membuka koneksi ke control endpoint (loopback, harus cepat).
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

/// Batas waktu baca/tulis setelah koneksi terbuka. Cukup panjang untuk unduhan
/// biner cloudflared (timeout unduhan 120 detik) lewat `POST /tunnel/install`.
const IO_TIMEOUT: Duration = Duration::from_secs(150);

/// Batas waktu menunggu aplikasi headless siap menerima perintah (design §6.2).
const STARTUP_TIMEOUT: Duration = Duration::from_secs(15);

/// Jeda antar-poll saat menunggu control endpoint siap.
const POLL_INTERVAL: Duration = Duration::from_millis(200);

// ---------------------------------------------------------------------------
// Model argumen
// ---------------------------------------------------------------------------

/// Perintah yang dikenali CLI beserta opsinya.
#[derive(Debug, PartialEq, Eq)]
enum Command {
    Start { port: Option<u16>, tray: bool },
    Stop,
    Status { json: bool },
    Qr { png: Option<PathBuf>, ascii: bool },
    Tunnel { action: TunnelAction },
    /// Tanpa argumen perintah: TUI layar penuh. `tray` diteruskan ke spawn
    /// supaya `mikrokas-host --tray` tetap memilih tray saat mulai dari menu.
    Tui { tray: bool },
    Help,
}

/// Aksi subperintah `tunnel` (`tunnel status|start|stop`).
#[derive(Debug, Clone, PartialEq, Eq)]
enum TunnelAction {
    /// `tunnel status`: baca `GET /tunnel` (read-only).
    Status,
    /// `tunnel start`: simpan konfigurasi + jalankan tunnel lewat `/tunnel/start`.
    Start {
        /// `quick` | `named` | `custom`.
        mode: String,
        /// URL untuk mode `named`/`custom`.
        url: Option<String>,
        /// Token named tunnel (opsional; token tersimpan dipertahankan bila kosong).
        token: Option<String>,
    },
    /// `tunnel stop`: hentikan proses cloudflared lewat `/tunnel/stop`.
    Stop,
    /// `tunnel install`: unduh/pasang biner cloudflared lewat `/tunnel/install`.
    Install,
}

/// Hasil parsing argumen: satu perintah + override file kontrol opsional.
#[derive(Debug, PartialEq, Eq)]
struct Cli {
    command: Command,
    /// `--control-file <path>`: dipakai unit test dan pemakaian manual.
    control_file: Option<PathBuf>,
}

/// Parse argumen CLI (tanpa `argv[0]`).
///
/// Parameters:
/// - `args`: argumen mentah setelah nama program.
///
/// Returns:
/// - `Ok(Cli)` bila perintah dan opsinya valid.
/// - `Err(String)` bila perintah tidak dikenal, nilai opsi hilang, port tidak
///   valid, atau opsi dipakai pada perintah yang tidak mendukungnya.
///
/// Side effects: tidak ada (murni), sehingga mudah diuji.
fn parse_args(args: &[String]) -> Result<Cli, String> {
    let mut name: Option<String> = None;
    let mut subcommand: Option<String> = None;
    let mut control_file: Option<PathBuf> = None;
    let mut port: Option<u16> = None;
    let mut png: Option<PathBuf> = None;
    let mut mode: Option<String> = None;
    let mut url: Option<String> = None;
    let mut token: Option<String> = None;
    let mut json = false;
    let mut tray = false;
    let mut ascii = false;

    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        match arg {
            "--help" | "-h" => return Ok(Cli { command: Command::Help, control_file }),
            "--control-file" => {
                control_file = Some(PathBuf::from(take_value(args, &mut index, arg)?));
            }
            "--port" => port = Some(parse_port(&take_value(args, &mut index, arg)?)?),
            "--png" => png = Some(PathBuf::from(take_value(args, &mut index, arg)?)),
            "--mode" => mode = Some(take_value(args, &mut index, arg)?),
            "--url" => url = Some(take_value(args, &mut index, arg)?),
            "--token" => token = Some(take_value(args, &mut index, arg)?),
            "--json" => json = true,
            "--tray" => tray = true,
            "--ascii" => ascii = true,
            flag if flag.starts_with('-') => {
                return Err(format!("opsi tidak dikenal: {flag}"));
            }
            other => {
                // Kata kedua hanya sah sebagai subperintah `tunnel`.
                if name.is_none() {
                    name = Some(other.to_string());
                } else if name.as_deref() == Some("tunnel") && subcommand.is_none() {
                    subcommand = Some(other.to_string());
                } else {
                    return Err(format!("perintah ganda: {other}"));
                }
            }
        }
        index += 1;
    }

    // Tanpa perintah: buka menu interaktif (bukan error) agar ramah pengguna.
    // `help` eksplisit tetap mencetak bantuan untuk skrip/dokumentasi.
    let command = match name.as_deref() {
        None => Command::Tui { tray },
        Some("help") => Command::Help,
        Some("start") => {
            if mode.is_some() || url.is_some() || token.is_some() {
                return Err("perintah `start` tidak menerima --mode/--url/--token".to_string());
            }
            Command::Start { port, tray }
        }
        Some("stop") => {
            if json || tray || ascii || png.is_some() || port.is_some() || mode.is_some() || url.is_some() || token.is_some() {
                return Err("perintah `stop` tidak menerima opsi tambahan".to_string());
            }
            Command::Stop
        }
        Some("status") => {
            if tray || ascii || png.is_some() || port.is_some() || mode.is_some() || url.is_some() || token.is_some() {
                return Err("perintah `status` hanya menerima --json".to_string());
            }
            Command::Status { json }
        }
        Some("qr") => {
            if json || tray || port.is_some() || mode.is_some() || url.is_some() || token.is_some() {
                return Err("perintah `qr` hanya menerima --png dan --ascii".to_string());
            }
            Command::Qr { png, ascii }
        }
        Some("tunnel") => {
            if json || tray || ascii || png.is_some() || port.is_some() {
                return Err("perintah `tunnel` tidak menerima opsi tersebut".to_string());
            }
            Command::Tunnel {
                action: parse_tunnel_action(subcommand.as_deref(), mode, url, token)?,
            }
        }
        Some(other) => return Err(format!("perintah tidak dikenal: {other}")),
    };
    Ok(Cli { command, control_file })
}

/// Susun aksi `tunnel` dari subperintah + opsinya (murni, mudah diuji).
///
/// Parameters:
/// - `sub`: kata setelah `tunnel` (`status`/`start`/`stop`).
/// - `mode`, `url`, `token`: nilai `--mode`/`--url`/`--token` (jika ada).
///
/// Returns:
/// - `Ok(TunnelAction)` bila kombinasi valid; `start` wajib punya `--mode`,
///   dan `named`/`custom` wajib punya `--url`.
/// - `Err(String)` untuk subperintah tidak dikenal atau opsi berlebih.
fn parse_tunnel_action(
    sub: Option<&str>,
    mode: Option<String>,
    url: Option<String>,
    token: Option<String>,
) -> Result<TunnelAction, String> {
    match sub {
        Some("status") => {
            if mode.is_some() || url.is_some() || token.is_some() {
                return Err("`tunnel status` tidak menerima --mode/--url/--token".to_string());
            }
            Ok(TunnelAction::Status)
        }
        Some("stop") => {
            if mode.is_some() || url.is_some() || token.is_some() {
                return Err("`tunnel stop` tidak menerima --mode/--url/--token".to_string());
            }
            Ok(TunnelAction::Stop)
        }
        Some("install") => {
            if mode.is_some() || url.is_some() || token.is_some() {
                return Err("`tunnel install` tidak menerima --mode/--url/--token".to_string());
            }
            Ok(TunnelAction::Install)
        }
        Some("start") => {
            let mode = mode
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    "`tunnel start` membutuhkan --mode quick|named|custom".to_string()
                })?
                .to_ascii_lowercase();
            validate_tunnel_mode(&mode)?;
            let url = url
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty());
            let token = token
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty());
            if tunnel_mode_needs_url(&mode) && url.is_none() {
                return Err(format!("mode {mode} membutuhkan --url"));
            }
            Ok(TunnelAction::Start { mode, url, token })
        }
        Some(other) => Err(format!("subperintah tunnel tidak dikenal: {other}")),
        None => Err("`tunnel` membutuhkan subperintah: status|start|stop|install".to_string()),
    }
}

/// Validasi mode tunnel yang bisa dijalankan (`off` bukan aksi start).
fn validate_tunnel_mode(mode: &str) -> Result<(), String> {
    match mode {
        "quick" | "named" | "custom" => Ok(()),
        other => Err(format!(
            "mode tunnel tidak valid: {other}. Pilih quick, named, atau custom."
        )),
    }
}

/// True bila mode membutuhkan `--url` (`named`/`custom`).
fn tunnel_mode_needs_url(mode: &str) -> bool {
    matches!(mode, "named" | "custom")
}

/// Ambil nilai opsi yang membutuhkan argumen berikutnya, lalu majukan `index`.
///
/// Returns:
/// - `Ok(String)`: nilai setelah `flag`.
/// - `Err(String)`: `flag` berada di akhir argumen tanpa nilai.
fn take_value(args: &[String], index: &mut usize, flag: &str) -> Result<String, String> {
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("{flag} membutuhkan nilai"))
}

/// Validasi port CLI: harus 1..=65535 (0 bukan port yang bisa dipakai).
fn parse_port(value: &str) -> Result<u16, String> {
    let port: u16 = value
        .trim()
        .parse()
        .map_err(|_| format!("port tidak valid: {value}"))?;
    if port == 0 {
        return Err("port harus di antara 1 dan 65535".to_string());
    }
    Ok(port)
}

// ---------------------------------------------------------------------------
// Lokasi file kontrol
// ---------------------------------------------------------------------------

/// Path `host_control.json`: override eksplisit, atau `app_data_dir()` Tauri.
///
/// Parameters:
/// - `override_path`: nilai `--control-file` bila ada.
///
/// Returns:
/// - `Ok(PathBuf)` path file kontrol yang akan dibaca.
/// - `Err(String)` bila direktori data tidak bisa ditentukan dari environment.
fn control_file_path(override_path: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(path) = override_path {
        return Ok(path.to_path_buf());
    }
    Ok(app_data_dir()?.join(CONTROL_FILE))
}

/// `app_data_dir()` Tauri untuk identifier [`APP_IDENTIFIER`] di Windows:
/// `%APPDATA%\com.yudhis.mikrokas`.
#[cfg(windows)]
fn app_data_dir() -> Result<PathBuf, String> {
    let appdata = std::env::var_os("APPDATA").map(PathBuf::from);
    windows_app_data_dir(appdata.as_deref())
        .ok_or_else(|| "APPDATA tidak di-set; pakai --control-file".to_string())
}

/// `app_data_dir()` Tauri untuk identifier [`APP_IDENTIFIER`] di Linux/macOS:
/// `$XDG_DATA_HOME/com.yudhis.mikrokas` atau `$HOME/.local/share/com.yudhis.mikrokas`.
#[cfg(not(windows))]
fn app_data_dir() -> Result<PathBuf, String> {
    let xdg = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
    let home = std::env::var_os("HOME").map(PathBuf::from);
    unix_app_data_dir(xdg.as_deref(), home.as_deref())
        .ok_or_else(|| "HOME/XDG_DATA_HOME tidak di-set; pakai --control-file".to_string())
}

/// Helper murni (Windows): `<appdata>/com.yudhis.mikrokas`.
///
/// Dipisah dari pembacaan environment agar kedua aturan platform bisa diuji
/// di mesin mana pun; di Linux fungsi ini hanya dipakai unit test.
#[cfg_attr(not(windows), allow(dead_code))]
fn windows_app_data_dir(appdata: Option<&Path>) -> Option<PathBuf> {
    appdata
        .filter(|path| !path.as_os_str().is_empty())
        .map(|path| path.join(APP_IDENTIFIER))
}

/// Helper murni (Linux): XDG lebih dulu, lalu `$HOME/.local/share`.
///
/// Returns:
/// - `Some(dir)` bila salah satu sumber tersedia dan tidak kosong.
/// - `None` bila keduanya kosong (pemanggil menampilkan pesan `--control-file`).
///
/// Di Windows fungsi ini hanya dipakai unit test.
#[cfg_attr(windows, allow(dead_code))]
fn unix_app_data_dir(xdg_data_home: Option<&Path>, home: Option<&Path>) -> Option<PathBuf> {
    if let Some(xdg) = xdg_data_home.filter(|path| !path.as_os_str().is_empty()) {
        return Some(xdg.join(APP_IDENTIFIER));
    }
    home.filter(|path| !path.as_os_str().is_empty())
        .map(|path| path.join(".local").join("share").join(APP_IDENTIFIER))
}

// ---------------------------------------------------------------------------
// File kontrol
// ---------------------------------------------------------------------------

/// Isi `host_control.json` yang ditulis `host_control::spawn` (WP-B).
#[derive(Debug, Clone, serde::Deserialize)]
struct ControlFile {
    port: u16,
    token: String,
    /// PID proses aplikasi; hanya untuk diagnosis, tidak dipakai CLI.
    #[serde(default)]
    #[allow(dead_code)]
    pid: Option<u32>,
}

/// Baca dan validasi `host_control.json`.
///
/// Returns:
/// - `Ok(ControlFile)` bila file ada, JSON valid, port > 0, token aman.
/// - `Err(String)` dengan pesan yang bisa langsung dicetak ke pengguna.
fn read_control_file(path: &Path) -> Result<ControlFile, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("gagal membaca {}: {e}", path.display()))?;
    parse_control_file(&text)
}

/// Parse isi file kontrol (murni) + validasi pertahanan header injection.
///
/// Token hanya boleh karakter ASCII yang terlihat; token berisi CR/LF bisa
/// menyuntikkan header HTTP lain ke request loopback.
fn parse_control_file(text: &str) -> Result<ControlFile, String> {
    let file: ControlFile =
        serde_json::from_str(text).map_err(|e| format!("{CONTROL_FILE} tidak valid: {e}"))?;
    if file.port == 0 {
        return Err(format!("{CONTROL_FILE} tidak valid: port 0"));
    }
    let token = file.token.trim();
    if token.is_empty() {
        return Err(format!("{CONTROL_FILE} tidak valid: token kosong"));
    }
    if !token.chars().all(|c| c.is_ascii_graphic()) {
        return Err(format!("{CONTROL_FILE} tidak valid: token mengandung karakter aneh"));
    }
    Ok(file)
}

// ---------------------------------------------------------------------------
// HTTP loopback minimal
// ---------------------------------------------------------------------------

/// Respons HTTP sederhana: status code + body teks.
#[derive(Debug)]
struct HttpResponse {
    status: u16,
    body: String,
}

/// Kirim satu request HTTP/1.1 ke control endpoint di `127.0.0.1:<port>`.
///
/// Parameters:
/// - `port`: port loopback dari `host_control.json`.
/// - `method`: `"GET"` atau `"POST"`.
/// - `path`: path + query, mis. `/start?port=8080`.
/// - `token`: token proses ini untuk header [`CONTROL_HEADER`].
///
/// Returns:
/// - `Ok(HttpResponse)` bila respons terbaca (status apa pun).
/// - `Err(String)` bila koneksi/IO gagal (mis. aplikasi belum berjalan).
///
/// Side effects: membuka koneksi TCP ke loopback; `Connection: close` agar
/// server menutup stream setelah respons sehingga `read_to_end` selesai.
fn http_request(port: u16, method: &str, path: &str, token: &str) -> Result<HttpResponse, String> {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&address, CONNECT_TIMEOUT)
        .map_err(|e| format!("tidak bisa menghubungi 127.0.0.1:{port}: {e}"))?;
    stream
        .set_read_timeout(Some(IO_TIMEOUT))
        .map_err(|e| format!("gagal set timeout baca: {e}"))?;
    stream
        .set_write_timeout(Some(IO_TIMEOUT))
        .map_err(|e| format!("gagal set timeout tulis: {e}"))?;

    // `Content-Length: 0` wajib: semua perintah CLI tidak mengirim body.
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
    stream.flush().map_err(|e| format!("gagal flush request: {e}"))?;

    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .map_err(|e| format!("gagal membaca respons: {e}"))?;
    parse_http_response(&raw)
}

/// Parse respons HTTP mentah (status line, header, body).
///
/// Mendukung body dengan `Content-Length` (dipakai Axum untuk JSON) dan
/// fallback `Transfer-Encoding: chunked`.
fn parse_http_response(raw: &[u8]) -> Result<HttpResponse, String> {
    let split = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| "respons HTTP tidak lengkap".to_string())?;
    let head = String::from_utf8_lossy(&raw[..split]);
    let mut lines = head.split("\r\n");
    let status_line = lines.next().ok_or_else(|| "respons HTTP kosong".to_string())?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .ok_or_else(|| format!("status line tidak valid: {status_line}"))?
        .parse::<u16>()
        .map_err(|_| format!("status HTTP tidak valid: {status_line}"))?;

    let mut chunked = false;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("transfer-encoding")
                && value.to_ascii_lowercase().contains("chunked")
            {
                chunked = true;
            }
        }
    }

    let body_bytes = &raw[split + 4..];
    let body = if chunked {
        String::from_utf8_lossy(&decode_chunked(body_bytes)?).into_owned()
    } else {
        String::from_utf8_lossy(body_bytes).into_owned()
    };
    Ok(HttpResponse { status, body })
}

/// Decode body `Transfer-Encoding: chunked`.
///
/// Returns:
/// - `Ok(Vec<u8>)` isi gabungan semua chunk (chunk 0 menandai akhir).
/// - `Err(String)` bila format chunk rusak/terpotong.
fn decode_chunked(body: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut rest = body;
    loop {
        let line_end = rest
            .windows(2)
            .position(|window| window == b"\r\n")
            .ok_or_else(|| "chunked body terpotong".to_string())?;
        let size_line = String::from_utf8_lossy(&rest[..line_end]);
        // Ekstensi chunk (`;name=value`) diabaikan.
        let size_text = size_line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_text, 16)
            .map_err(|_| format!("ukuran chunk tidak valid: {size_text}"))?;
        rest = &rest[line_end + 2..];
        if size == 0 {
            break;
        }
        if rest.len() < size + 2 {
            return Err("chunked body terpotong".to_string());
        }
        out.extend_from_slice(&rest[..size]);
        rest = &rest[size + 2..];
    }
    Ok(out)
}

/// Parse body respons sebagai JSON.
fn json_body(response: &HttpResponse) -> Result<Value, String> {
    serde_json::from_str(&response.body).map_err(|e| format!("respons bukan JSON valid: {e}"))
}

/// Ambil pesan `error` dari respons non-200 (format WP-B: `{"error": "..."}`).
fn error_message(response: &HttpResponse) -> String {
    serde_json::from_str::<Value>(&response.body)
        .ok()
        .and_then(|value| {
            value
                .get("error")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| format!("control endpoint menjawab HTTP {}", response.status))
}

/// Ubah respons menjadi JSON sukses atau pesan error yang siap dicetak.
fn ensure_success(response: &HttpResponse) -> Result<Value, String> {
    if response.status == 200 {
        json_body(response)
    } else {
        Err(error_message(response))
    }
}

/// Path `POST /start`, menyertakan `?port=` hanya bila pengguna memintanya.
fn start_path(port: Option<u16>) -> String {
    match port {
        Some(port) => format!("/start?port={port}"),
        None => "/start".to_string(),
    }
}

// ---------------------------------------------------------------------------
// Menjalankan aplikasi headless
// ---------------------------------------------------------------------------

/// Path executable GUI di direktori yang sama dengan CLI ini.
///
/// Returns:
/// - `Ok(PathBuf)` bila `mikrokas`/`mikrokas.exe` ada di samping CLI.
/// - `Err(String)` bila path executable tidak diketahui atau file tidak ada.
fn gui_executable() -> Result<PathBuf, String> {
    let current = std::env::current_exe()
        .map_err(|e| format!("tidak bisa membaca path executable CLI: {e}"))?;
    let directory = current
        .parent()
        .ok_or_else(|| "direktori executable CLI tidak diketahui".to_string())?;
    let name = if cfg!(windows) { "mikrokas.exe" } else { "mikrokas" };
    let candidate = directory.join(name);
    if !candidate.exists() {
        return Err(format!(
            "executable aplikasi tidak ditemukan: {}",
            candidate.display()
        ));
    }
    Ok(candidate)
}

/// Jalankan aplikasi GUI dalam mode headless (`--headless`, alias `--tray`).
///
/// Parameters:
/// - `out`: tujuan pesan status (stdout CLI atau buffer TUI).
/// - `tray`: `true` memakai `--tray`; selain itu `--headless`.
///
/// Side effects: membuat proses anak yang hidup mandiri (stdio dibuang), lalu
/// langsung kembali tanpa menunggu proses selesai.
fn spawn_gui<W: Write>(out: &mut W, tray: bool) -> Result<(), String> {
    let executable = gui_executable()?;
    let flag = if tray { "--tray" } else { "--headless" };
    ProcessCommand::new(&executable)
        .arg(flag)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("gagal menjalankan {}: {e}", executable.display()))?;
    writeln!(out, "Menjalankan {} {flag} ...", executable.display())
        .map_err(|e| format!("gagal menulis output: {e}"))?;
    Ok(())
}

/// Hasil pemeriksaan `host_control.json` sebelum memulai server.
#[derive(Debug)]
enum ControlProbe {
    /// `GET /status` menjawab 200: aplikasi hidup dan port ini boleh dipakai.
    Alive(ControlFile),
    /// Endpoint menjawab tetapi `/status` bukan 200 (mis. token salah / 500):
    /// jangan spawn; coba `POST /start` dan laporkan hasil aslinya.
    Rejected(ControlFile),
    /// File ada tetapi endpoint tidak menjawab: file basi dari proses lama.
    Dead(String),
}

/// Cek apakah control endpoint yang tercantum di `path` benar-benar hidup.
///
/// Returns:
/// - `Alive`: port+token terbukti melayani `/status`.
/// - `Rejected`: koneksi berhasil tetapi respons bukan 200.
/// - `Dead`: file tidak terbaca/valid atau koneksi gagal (file basi).
fn probe_control(path: &Path) -> ControlProbe {
    let control = match read_control_file(path) {
        Ok(control) => control,
        Err(message) => return ControlProbe::Dead(message),
    };
    match http_request(control.port, "GET", "/status", &control.token) {
        Ok(response) if response.status == 200 => ControlProbe::Alive(control),
        Ok(_response) => ControlProbe::Rejected(control),
        Err(message) => ControlProbe::Dead(message),
    }
}

/// Path karantina control file basi: `<file>.stale`.
fn stale_control_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".stale");
    PathBuf::from(name)
}

/// Singkirkan control file basi agar aplikasi baru bisa menulis file segar.
///
/// Returns:
/// - `Ok(())` bila file lama sudah dipindah/dihapus (atau memang tidak ada).
/// - `Err(String)` bila file lama masih ada dan tidak bisa disingkirkan.
///
/// Side effects: me-rename (atau menghapus) `path` bila ada.
fn quarantine_stale_control<W: Write>(out: &mut W, path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Ok(());
    }
    let stale = stale_control_path(path);
    // Windows menolak rename bila tujuan sudah ada; buang salinan lama dulu.
    let _ = std::fs::remove_file(&stale);
    match std::fs::rename(path, &stale) {
        Ok(()) => {
            let _ = writeln!(out, "Control file lama dipindahkan ke {}", stale.display());
            Ok(())
        }
        Err(rename_error) => {
            std::fs::remove_file(path).map_err(|remove_error| {
                format!(
                    "control file lama tidak bisa disingkirkan (rename: {rename_error}; \
                     hapus: {remove_error}); hapus {} lalu coba lagi",
                    path.display()
                )
            })?;
            let _ = writeln!(out, "Control file lama dihapus (rename gagal: {rename_error})");
            Ok(())
        }
    }
}

/// Apakah control file lebih baru dari waktu `after`?
///
/// File basi sudah dikarantina sebelum spawn; pemeriksaan mtime ini mencegah
/// port lama dipakai bila file lama sempat muncul lagi.
fn control_file_is_fresh(path: &Path, after: SystemTime) -> bool {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .map(|modified| modified >= after)
        .unwrap_or(false)
}

/// Tunggu control file **baru** (mtime setelah spawn) yang menjawab `/status`.
///
/// Returns:
/// - `Ok(ControlFile)` berisi port+token dari file baru yang sudah hidup.
/// - `Err(String)` setelah [`STARTUP_TIMEOUT`] dengan pesan actionable.
///
/// Side effects: polling file kontrol + koneksi loopback setiap
/// [`POLL_INTERVAL`] sampai batas waktu.
fn wait_for_fresh_control(path: &Path, fresh_after: SystemTime) -> Result<ControlFile, String> {
    let deadline = Instant::now() + STARTUP_TIMEOUT;
    let mut last_error = "control file baru belum muncul".to_string();
    while Instant::now() < deadline {
        if control_file_is_fresh(path, fresh_after) {
            match read_control_file(path) {
                Ok(control) => match http_request(control.port, "GET", "/status", &control.token) {
                    Ok(response) if response.status == 200 => return Ok(control),
                    Ok(response) => last_error = error_message(&response),
                    Err(e) => last_error = e,
                },
                Err(e) => last_error = e,
            }
        } else {
            last_error = "control file masih yang lama / belum ditulis ulang".to_string();
        }
        std::thread::sleep(POLL_INTERVAL);
    }
    Err(format!(
        "GUI tidak menulis control file baru. Pastikan mikrokas.exe di folder yang sama \
         adalah build terbaru yang mendukung --headless/--tray. ({last_error})"
    ))
}

// ---------------------------------------------------------------------------
// Perintah
// ---------------------------------------------------------------------------

/// `start`: nyalakan server; spawn aplikasi headless bila belum berjalan.
///
/// Alur anti-port-basi:
/// 1. Bila `host_control.json` ada, probe `GET /status`.
/// 2. Hidup → jangan spawn; cukup `POST /start` (token salah → error, bukan spawn).
/// 3. Mati → karantina file lama (`.stale`) supaya port lama tidak pernah dipakai.
/// 4. Spawn GUI, tunggu file **baru** (mtime setelah spawn) + `/status` 200.
///
/// Side effects:
/// - Bila perlu: menjalankan proses `mikrokas --headless`/`--tray`.
/// - Meminta control endpoint menyalakan LAN Server (DB tidak diubah CLI).
fn cmd_start<W: Write>(
    out: &mut W,
    path: &Path,
    port: Option<u16>,
    tray: bool,
) -> Result<(), String> {
    // 1) Bila control file ada, pastikan endpoint-nya benar-benar hidup.
    if path.exists() {
        match probe_control(path) {
            ControlProbe::Alive(control) => {
                // Aplikasi sudah jalan: jangan spawn; cukup minta mulai server.
                let response =
                    http_request(control.port, "POST", &start_path(port), &control.token)?;
                let value = ensure_success(&response)?;
                return print_started(out, &value, path);
            }
            ControlProbe::Rejected(control) => {
                // Endpoint hidup (menjawab) tetapi `/status` bukan 200. Jangan
                // spawn; coba `POST /start` dan laporkan hasil aslinya
                // (mis. token salah / server gagal bind).
                let response =
                    http_request(control.port, "POST", &start_path(port), &control.token)?;
                let value = ensure_success(&response)?;
                return print_started(out, &value, path);
            }
            ControlProbe::Dead(message) => {
                // File basi: port lama sudah mati. Singkirkan sebelum spawn.
                writeln!(
                    out,
                    "Control file lama tidak merespons ({message}); menyingkirkannya..."
                )
                .map_err(|e| format!("gagal menulis output: {e}"))?;
                quarantine_stale_control(out, path)?;
            }
        }
    }

    // 2) Spawn GUI headless, lalu tunggu file kontrol BARU (bukan port lama).
    let fresh_after = SystemTime::now();
    spawn_gui(out, tray)?;
    let control = wait_for_fresh_control(path, fresh_after)?;
    let response = http_request(control.port, "POST", &start_path(port), &control.token)?;
    let value = ensure_success(&response)?;
    print_started(out, &value, path)
}

/// Cetak `Host aktif di <alamat>` memakai `/status` (IP LAN, bukan loopback).
fn print_started<W: Write>(
    out: &mut W,
    start_response: &Value,
    path: &Path,
) -> Result<(), String> {
    let started_port = start_response.get("port").and_then(Value::as_u64);
    let status = fetch_status(path).ok();

    let address = status
        .as_ref()
        .and_then(host_address)
        .unwrap_or_else(|| {
            let port = started_port.unwrap_or(0);
            format!("http://127.0.0.1:{port}")
        });
    writeln!(out, "Host aktif di {address}").map_err(|e| format!("gagal menulis output: {e}"))?;

    // Endpoint tambahan (mis. IP kandidat lain) membantu bila LAN multi-adapter.
    if let Some(status) = status.as_ref() {
        let extras: Vec<&str> = status
            .get("endpoints")
            .and_then(Value::as_array)
            .map(|list| list.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        for endpoint in extras.into_iter().filter(|endpoint| *endpoint != address) {
            writeln!(out, "  - {endpoint}")
                .map_err(|e| format!("gagal menulis output: {e}"))?;
        }
    }
    Ok(())
}

/// Alamat utama dari payload `/status`: endpoint pertama, lalu `primary_ip:port`.
fn host_address(status: &Value) -> Option<String> {
    if let Some(first) = status
        .get("endpoints")
        .and_then(Value::as_array)
        .and_then(|list| list.first())
        .and_then(Value::as_str)
    {
        return Some(first.to_string());
    }
    let ip = status.get("primary_ip").and_then(Value::as_str)?;
    let port = status.get("port").and_then(Value::as_u64)?;
    Some(format!("http://{ip}:{port}"))
}

/// `stop`: hentikan LAN Server + tunnel; aplikasi tetap hidup.
fn cmd_stop<W: Write>(out: &mut W, path: &Path) -> Result<(), String> {
    let control = read_control_file(path)?;
    let response = http_request(control.port, "POST", "/stop", &control.token)?;
    let value = ensure_success(&response)?;
    let running = value
        .get("running")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    writeln!(
        out,
        "Server {}",
        if running { "masih berjalan" } else { "dihentikan" }
    )
    .map_err(|e| format!("gagal menulis output: {e}"))?;

    // Proses MikroKas yatim yang ikut dibersihkan (bila ada) ditampilkan jelas.
    let terminated = terminated_descriptions(&value);
    if !terminated.is_empty() {
        writeln!(
            out,
            "Proses MikroKas di port dibersihkan: {}",
            terminated.join(", ")
        )
        .map_err(|e| format!("gagal menulis output: {e}"))?;
    }

    // Status terbaru bersifat informatif; kegagalan di sini tidak fatal.
    if let Ok(response) = http_request(control.port, "GET", "/status", &control.token) {
        if let Ok(status) = json_body(&response) {
            print_status(out, &status)?;
        }
    }
    Ok(())
}

/// Ambil daftar deskripsi proses dari field `terminated` respons `/stop`.
///
/// Parameters:
/// - `value`: body JSON respons `POST /stop`.
///
/// Returns:
/// - `Vec<String>` deskripsi proses (kosong bila field tidak ada/bukan array).
///
/// Side effects: tidak ada (murni).
fn terminated_descriptions(value: &Value) -> Vec<String> {
    value
        .get("terminated")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// `status`: cetak status server; `--json` mencetak body mentah.
fn cmd_status<W: Write>(out: &mut W, path: &Path, json: bool) -> Result<(), String> {
    let control = read_control_file(path)?;
    let response = http_request(control.port, "GET", "/status", &control.token)?;
    let value = ensure_success(&response)?;
    if json {
        writeln!(out, "{}", response.body.trim())
            .map_err(|e| format!("gagal menulis output: {e}"))?;
    } else {
        print_status(out, &value)?;
    }
    Ok(())
}

/// Path control endpoint untuk status tunnel (`GET`).
const TUNNEL_STATUS_PATH: &str = "/tunnel";

/// Path control endpoint untuk menghentikan tunnel (`POST`).
const TUNNEL_STOP_PATH: &str = "/tunnel/stop";

/// Path control endpoint untuk memasang biner cloudflared (`POST`).
const TUNNEL_INSTALL_PATH: &str = "/tunnel/install";

/// Path `POST /tunnel/start` dengan query ter-encode.
///
/// Parameters:
/// - `mode`: `quick` | `named` | `custom`.
/// - `url`, `token`: hanya disertakan bila diisi.
///
/// Returns:
/// - `String` path + query siap dikirim ke control endpoint.
///
/// Side effects: tidak ada (murni).
fn tunnel_start_path(mode: &str, url: Option<&str>, token: Option<&str>) -> String {
    let mut path = format!("/tunnel/start?mode={}", encode_query_value(mode));
    if let Some(url) = url {
        path.push_str(&format!("&url={}", encode_query_value(url)));
    }
    if let Some(token) = token {
        path.push_str(&format!("&token={}", encode_query_value(token)));
    }
    path
}

/// Percent-encode satu nilai query (RFC 3986 unreserved dibiarkan).
///
/// Token tunnel/URL HTTPS bisa memuat `:` `/` `+`, yang wajib di-encode agar
/// query axum tidak terpotong. Hanya karakter unreserved dibiarkan apa adanya.
fn encode_query_value(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char);
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

/// `tunnel`: baca/ganti status remote tunnel lewat control endpoint.
///
/// Parameters:
/// - `out`: tujuan output (stdout CLI atau buffer TUI).
/// - `path`: path `host_control.json`.
/// - `action`: aksi `status`/`start`/`stop`.
///
/// Returns:
/// - `Ok(())` bila endpoint menjawab 200 (status dicetak ke `out`).
/// - `Err(String)` pesan actionable (aplikasi mati, mode/URL ditolak, dll).
///
/// Side effects: `start` menulis konfigurasi tunnel (bukan data toko) dan
/// menjalankan cloudflared di server; `stop` mematikan proses tunnel.
fn cmd_tunnel<W: Write>(out: &mut W, path: &Path, action: TunnelAction) -> Result<(), String> {
    let control = read_control_file(path)?;
    let (method, request_path) = match &action {
        TunnelAction::Status => ("GET", TUNNEL_STATUS_PATH.to_string()),
        TunnelAction::Stop => ("POST", TUNNEL_STOP_PATH.to_string()),
        TunnelAction::Install => ("POST", TUNNEL_INSTALL_PATH.to_string()),
        TunnelAction::Start { mode, url, token } => (
            "POST",
            tunnel_start_path(mode, url.as_deref(), token.as_deref()),
        ),
    };
    let response = http_request(control.port, method, &request_path, &control.token)?;
    let value = ensure_success(&response)?;
    print_tunnel_status(out, &value)
}

/// Tampilkan payload `/tunnel` dalam format mudah dibaca.
fn print_tunnel_status<W: Write>(out: &mut W, tunnel: &Value) -> Result<(), String> {
    let write = |out: &mut W, line: String| -> Result<(), String> {
        writeln!(out, "{line}").map_err(|e| format!("gagal menulis output: {e}"))
    };
    let mode = tunnel
        .get("tunnel_mode")
        .and_then(Value::as_str)
        .unwrap_or("off");
    let running = tunnel
        .get("running")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let has_token = tunnel
        .get("has_token")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    write(out, "MikroKas Tunnel".to_string())?;
    write(
        out,
        format!("Status  : {}", if running { "AKTIF" } else { "NONAKTIF" }),
    )?;
    write(out, format!("Mode    : {mode}"))?;
    match tunnel.get("url").and_then(Value::as_str) {
        Some(url) => write(out, format!("URL     : {url}"))?,
        None => write(out, "URL     : -".to_string())?,
    }
    write(
        out,
        format!(
            "Token   : {}",
            if has_token { "tersimpan" } else { "belum ada" }
        ),
    )?;
    Ok(())
}

/// Ambil payload `GET /status` sebagai JSON.
///
/// Dipakai `cmd_status`, `print_started`, dan header TUI agar ketiganya
/// memakai jalur baca yang sama (file kontrol → HTTP → validasi status).
///
/// Returns:
/// - `Ok(Value)` payload `/status` bila endpoint menjawab 200.
/// - `Err(String)` bila file kontrol/HTTP/JSON gagal (mis. aplikasi mati).
fn fetch_status(path: &Path) -> Result<Value, String> {
    let control = read_control_file(path)?;
    let response = http_request(control.port, "GET", "/status", &control.token)?;
    ensure_success(&response)
}

/// Tampilkan payload `/status` dalam format yang mudah dibaca.
fn print_status<W: Write>(out: &mut W, status: &Value) -> Result<(), String> {
    let running = status
        .get("running")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mode = status.get("mode").and_then(Value::as_str).unwrap_or("-");
    let setup = status
        .get("setup_completed")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let write = |out: &mut W, line: String| -> Result<(), String> {
        writeln!(out, "{line}").map_err(|e| format!("gagal menulis output: {e}"))
    };
    write(out, "MikroKas Host".to_string())?;
    write(
        out,
        format!("Status  : {}", if running { "AKTIF" } else { "NONAKTIF" }),
    )?;
    write(out, format!("Mode    : {mode}"))?;
    write(
        out,
        format!("Setup   : {}", if setup { "selesai" } else { "belum" }),
    )?;
    match status.get("port").and_then(Value::as_u64) {
        Some(port) => write(out, format!("Port    : {port}"))?,
        None => write(out, "Port    : -".to_string())?,
    }

    let endpoints: Vec<&str> = status
        .get("endpoints")
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if endpoints.is_empty() {
        write(out, "Alamat  : -".to_string())?;
    } else {
        write(out, "Alamat  :".to_string())?;
        for endpoint in endpoints {
            write(out, format!("  - {endpoint}"))?;
        }
    }

    if let Some(clients) = status.get("connected_ws_clients").and_then(Value::as_u64) {
        write(out, format!("Client  : {clients} terhubung"))?;
    }
    if let Some(error) = status.get("last_lan_error").and_then(Value::as_str) {
        write(out, format!("Error   : {error}"))?;
    }
    Ok(())
}

/// `qr`: tampilkan info + QR terminal, dan/atau simpan PNG dari endpoint `/qr`.
///
/// Mode output:
/// - default: info + QR terminal (blok setengah + warna terbalik).
/// - `--ascii`: hanya QR terminal.
/// - `--png <path>`: simpan PNG + info (tanpa QR terminal).
/// - `--png` + `--ascii`: simpan PNG + QR terminal (tanpa info).
fn cmd_qr<W: Write>(
    out: &mut W,
    path: &Path,
    png: Option<PathBuf>,
    ascii_only: bool,
) -> Result<(), String> {
    let control = read_control_file(path)?;
    let response = http_request(control.port, "GET", "/qr", &control.token)?;
    let value = ensure_success(&response)?;
    let payload = value
        .get("payload_json")
        .and_then(Value::as_str)
        .ok_or_else(|| "respons /qr tidak memuat payload_json".to_string())?;

    if let Some(target) = png.as_deref() {
        let encoded = value
            .get("qr_png_base64")
            .and_then(Value::as_str)
            .ok_or_else(|| "respons /qr tidak memuat qr_png_base64".to_string())?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|e| format!("PNG base64 tidak valid: {e}"))?;
        if let Some(parent) = target.parent().filter(|parent| !parent.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("gagal membuat direktori {}: {e}", parent.display()))?;
        }
        std::fs::write(target, &bytes)
            .map_err(|e| format!("gagal menulis {}: {e}", target.display()))?;
        writeln!(out, "PNG QR disimpan di {}", target.display())
            .map_err(|e| format!("gagal menulis output: {e}"))?;
    }

    if !ascii_only {
        print_qr_info(out, &value)?;
    }
    if png.is_none() || ascii_only {
        let qr = render_terminal_qr(payload)?;
        // String `qr2term` sudah diakhiri newline; tulis apa adanya supaya
        // tidak ada baris kosong tambahan di terminal.
        write!(out, "{qr}").map_err(|e| format!("gagal menulis output: {e}"))?;
    }
    Ok(())
}

/// Info ringkas pairing dari payload `/qr`.
fn print_qr_info<W: Write>(out: &mut W, qr: &Value) -> Result<(), String> {
    let write = |out: &mut W, line: String| -> Result<(), String> {
        writeln!(out, "{line}").map_err(|e| format!("gagal menulis output: {e}"))
    };
    write(out, "MikroKas Pairing Android".to_string())?;
    if let Some(endpoints) = qr.get("endpoints").and_then(Value::as_array) {
        for endpoint in endpoints.iter().filter_map(Value::as_str) {
            write(out, format!("Endpoint: {endpoint}"))?;
        }
    }
    if let Some(ip) = qr.get("server_ip").and_then(Value::as_str) {
        if let Some(port) = qr.get("port").and_then(Value::as_u64) {
            write(out, format!("Alamat  : http://{ip}:{port}"))?;
        }
    }
    if let Some(ttl) = qr.get("ttl_seconds").and_then(Value::as_i64) {
        // Token pairing berumur pendek (default 5 menit, design §5.3).
        write(out, format!("Berlaku : {} menit", (ttl / 60).max(1)))?;
    }
    if let Some(expires) = qr.get("expires_at").and_then(Value::as_str) {
        write(out, format!("Kedaluwarsa: {expires}"))?;
    }
    write(out, "Scan QR di bawah dari layar Client Android.".to_string())?;
    Ok(())
}

/// Lebar quiet zone terminal (modul) di kiri/kanan/atas/bawah QR.
///
/// Standar menyarankan 4, tetapi 2 sudah dipakai `qr2term` dan terbukti terpindai
/// di terminal; 2 modul menghemat 4 kolom dibanding quiet zone standar.
const TERMINAL_QUIET_ZONE_MODULES: usize = 2;

/// Render `payload_json` menjadi QR terminal yang lebih ringkas.
///
/// Dua perubahan dibanding `qr2term::generate_qr_string`:
/// - EC level `L` (qr2term memakai default `M`). Untuk payload pairing yang sama,
///   versi QR turun 1-2 tingkat sehingga grid modul lebih kecil; koreksi galat `L`
///   cukup untuk layar (bukan media cetak).
/// - Matriks dirender sendiri lewat `qr2term::matrix::Matrix` + quiet zone 2
///   modul, sehingga lebar = modul QR + 4 kolom.
///
/// Renderer `qr2term` yang sama dipakai untuk menggambar (blok setengah `▄` +
/// warna terbalik), jadi pola yang terbukti terpindai di Windows
/// Terminal/PowerShell/CMD tidak berubah.
///
/// Parameters:
/// - `payload`: string yang dikodekan menjadi QR (payload pairing dari `/qr`).
///
/// Returns:
/// - `Ok(String)` QR multi-baris berisi escape ANSI, siap dicetak apa adanya.
/// - `Err(String)` pesan actionable bila payload tidak bisa dikodekan.
///
/// Side effects: tidak ada; pencetakan ditangani pemanggil lewat writer `out`.
fn render_terminal_qr(payload: &str) -> Result<String, String> {
    use qrcode::{EcLevel, QrCode};
    use qr2term::matrix::Matrix;
    use qr2term::render::{QrLight, Renderer};

    let code = QrCode::with_error_correction_level(payload.as_bytes(), EcLevel::L).map_err(
        |error| {
            format!(
                "QR pairing gagal dibuat: {error} (payload {} byte). Pastikan `payload_json` \
                 dari endpoint /qr valid; mulai ulang server lalu coba lagi.",
                payload.len()
            )
        },
    )?;
    let mut matrix = Matrix::new(code.to_colors());
    matrix.surround(TERMINAL_QUIET_ZONE_MODULES, QrLight);

    let mut buffer: Vec<u8> = Vec::new();
    Renderer::default()
        .render(&matrix, &mut buffer)
        .map_err(|error| format!("gagal merender QR terminal: {error}"))?;
    String::from_utf8(buffer).map_err(|error| format!("QR terminal bukan UTF-8: {error}"))
}

/// Cetak bantuan singkat.
fn print_help() {
    println!("mikrokas-host - kontrol MikroKas Host (desktop)");
    println!();
    println!("Pemakaian:");
    println!("  mikrokas-host                    TUI layar penuh (menu interaktif)");
    println!("  mikrokas-host start [--port N] [--tray]");
    println!("  mikrokas-host stop");
    println!("  mikrokas-host status [--json]");
    println!("  mikrokas-host qr [--png <path>] [--ascii]");
    println!("  mikrokas-host tunnel status");
    println!("  mikrokas-host tunnel start --mode quick|named|custom [--url URL] [--token TOKEN]");
    println!("  mikrokas-host tunnel stop");
    println!("  mikrokas-host tunnel install");
    println!();
    println!("TUI: panah atas/bawah pilih, Enter jalankan, 1-7 aksi, r segarkan, q keluar.");
    println!("Keluar menutup TUI; Simpan di Tray menutup TUI sambil memastikan Host tetap di tray.");
    println!("Mode headless: server berjalan di tray; antarmuka di terminal (TUI).");
    println!("Opsi global:");
    println!("  --control-file <path>  pakai file kontrol lain (uji/manual)");
    println!("  -h, --help             tampilkan bantuan");
}

// ---------------------------------------------------------------------------
// TUI layar penuh (crossterm)
// ---------------------------------------------------------------------------

/// Item menu berurutan; indeks sama dengan aksi di [`MENU_ACTIONS`].
///
/// `Keluar` sengaja tetap di nomor 5 dan `Tunnel` di nomor 6 agar pintasan
/// lama tidak berubah; `Simpan di Tray` ditambahkan sebagai item ke-7.
/// Bedanya: `Keluar` hanya menutup TUI (Host ikut mati bila belum berjalan),
/// `Simpan di Tray` menutup TUI sambil memastikan Host tetap berjalan di tray.
const MENU_ITEMS: [&str; 7] = [
    "Mulai server",
    "Hentikan server",
    "Status",
    "QR pairing",
    "Keluar",
    "Tunnel",
    "Simpan di Tray (Host tetap jalan)",
];

/// Aksi untuk tiap item menu (indeks sejajar [`MENU_ITEMS`]).
const MENU_ACTIONS: [TuiAction; 7] = [
    TuiAction::Start,
    TuiAction::Stop,
    TuiAction::Status,
    TuiAction::Qr,
    TuiAction::Exit,
    TuiAction::Tunnel,
    TuiAction::KeepInTray,
];

/// Pesan setelah TUI ditutup lewat menu "Simpan di Tray".
const TRAY_MESSAGE: &str =
    "Host tetap berjalan di tray. Jalankan `mikrokas-host` lagi untuk membuka TUI.";

/// Pilihan menu / aksi yang bisa dijalankan TUI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TuiAction {
    Start,
    Stop,
    Status,
    Qr,
    Exit,
    /// Buka submenu tunnel (status/start quick/start named/start custom/stop).
    Tunnel,
    /// Tutup TUI sambil memastikan Host GUI tetap berjalan di tray.
    KeepInTray,
    Invalid,
}

/// Tombol yang sudah diterjemahkan dari event terminal.
#[derive(Debug, PartialEq, Eq)]
enum TuiKey {
    Up,
    Down,
    Enter,
    Quit,
    Refresh,
    /// Angka 1..7: pilih item sekaligus jalankan.
    Select(usize),
    Ignored,
}

/// Parse satu baris input menu (murni: trim + abaikan besar/kecil huruf).
///
/// Parameters:
/// - `line`: teks pilihan (di TUI: satu karakter tombol).
///
/// Returns:
/// - `TuiAction` sesuai pilihan; input lain menjadi `Invalid`.
fn parse_menu_choice(line: &str) -> TuiAction {
    match line.trim().to_ascii_lowercase().as_str() {
        "1" => TuiAction::Start,
        "2" => TuiAction::Stop,
        "3" => TuiAction::Status,
        "4" => TuiAction::Qr,
        "5" | "q" | "quit" => TuiAction::Exit,
        "6" => TuiAction::Tunnel,
        "7" => TuiAction::KeepInTray,
        _ => TuiAction::Invalid,
    }
}

/// Posisi aksi di menu; `Invalid` tidak punya posisi yang bisa dipilih.
fn action_index(action: TuiAction) -> Option<usize> {
    match action {
        TuiAction::Start => Some(0),
        TuiAction::Stop => Some(1),
        TuiAction::Status => Some(2),
        TuiAction::Qr => Some(3),
        TuiAction::Exit => Some(4),
        TuiAction::Tunnel => Some(5),
        TuiAction::KeepInTray => Some(6),
        TuiAction::Invalid => None,
    }
}

/// Terjemahkan `KeyCode` menjadi [`TuiKey`] (murni, mudah diuji).
///
/// Pemetaan:
/// - `Up`/`Down` geser seleksi, `Enter` jalankan item terpilih.
/// - `1..7` langsung menjalankan item; `5` = Keluar, `7` = Simpan di Tray.
/// - `q`/`Esc` keluar, `r` segarkan status.
fn map_key(code: KeyCode) -> TuiKey {
    match code {
        KeyCode::Up => TuiKey::Up,
        KeyCode::Down => TuiKey::Down,
        KeyCode::Enter => TuiKey::Enter,
        KeyCode::Esc => TuiKey::Quit,
        KeyCode::Char('r') | KeyCode::Char('R') => TuiKey::Refresh,
        KeyCode::Char(character) => match parse_menu_choice(&character.to_string()) {
            TuiAction::Exit => TuiKey::Quit,
            action => match action_index(action) {
                Some(index) => TuiKey::Select(index),
                None => TuiKey::Ignored,
            },
        },
        _ => TuiKey::Ignored,
    }
}

/// Geser seleksi dengan pembungkusan (menu melingkar: bawah → atas).
fn move_selection(selected: usize, delta: isize) -> usize {
    let length = MENU_ITEMS.len() as isize;
    (((selected as isize + delta) % length + length) % length) as usize
}

/// Snapshot data header TUI (status terakhir + error terakhir).
#[derive(Debug, Default)]
struct TuiState {
    status: Option<Value>,
    error: Option<String>,
}

/// Ambil status terbaru; kegagalan disimpan untuk ditampilkan di header.
///
/// Side effects: membaca file kontrol + satu request `GET /status`.
fn refresh_tui_state(path: &Path) -> TuiState {
    match fetch_status(path) {
        Ok(status) => TuiState {
            status: Some(status),
            error: None,
        },
        Err(error) => TuiState {
            status: None,
            error: Some(error),
        },
    }
}

/// Susun header TUI: status server, alamat/endpoint, dan error bila ada.
///
/// Parameters:
/// - `status`: payload `/status`, atau `None` bila aplikasi belum berjalan /
///   control endpoint tidak terjangkau.
/// - `error`: pesan file kontrol/HTTP terakhir (ditampilkan di baris `Error`).
///
/// Returns:
/// - `String` multi-baris siap tulis (ASCII saja).
fn render_tui_header(status: Option<&Value>, error: Option<&str>) -> String {
    let mut out = String::from("=== MikroKas Host ===\n");
    out.push_str("Mode headless: server berjalan di tray; antarmuka di terminal (TUI).\n");
    let Some(status) = status else {
        out.push_str("Aplikasi : belum berjalan / control endpoint tidak terjangkau\n");
        if let Some(error) = error {
            out.push_str(&format!("Error    : {error}\n"));
        }
        return out;
    };

    let running = status
        .get("running")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mode = status.get("mode").and_then(Value::as_str).unwrap_or("-");
    out.push_str(&format!(
        "Server   : {}\n",
        if running { "AKTIF" } else { "NONAKTIF" }
    ));
    out.push_str(&format!("Mode     : {mode}\n"));

    let address = host_address(status);
    match address.as_deref() {
        Some(address) => out.push_str(&format!("Alamat   : {address}\n")),
        None => out.push_str("Alamat   : -\n"),
    }
    for endpoint in status
        .get("endpoints")
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(Value::as_str))
        .into_iter()
        .flatten()
        .filter(|endpoint| Some(*endpoint) != address.as_deref())
    {
        out.push_str(&format!("           - {endpoint}\n"));
    }
    // Tunnel (mode/URL) dari DTO `LanServerStatusView.tunnel` bila ada.
    if let Some(tunnel) = status.get("tunnel") {
        let tunnel_mode = tunnel
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("off");
        let tunnel_status = tunnel
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("stopped");
        if tunnel_mode != "off" || tunnel_status == "running" {
            out.push_str(&format!("Tunnel   : {tunnel_mode} ({tunnel_status})\n"));
            let tunnel_url = tunnel
                .get("public_url")
                .and_then(Value::as_str)
                .or_else(|| tunnel.get("remote_url").and_then(Value::as_str));
            if let Some(url) = tunnel_url {
                out.push_str(&format!("           {url}\n"));
            }
        }
    }
    if let Some(error) = error {
        out.push_str(&format!("Error    : {error}\n"));
    }
    out
}

/// Susun baris layar: `(teks, disorot)` agar penggambar dan unit test berbagi
/// susunan yang sama. Item terpilih ditandai `>` dan disorot (reverse video).
fn render_tui_frame(state: &TuiState, selected: usize) -> Vec<(String, bool)> {
    let mut lines: Vec<(String, bool)> =
        render_tui_header(state.status.as_ref(), state.error.as_deref())
            .lines()
            .map(|line| (line.to_string(), false))
            .collect();
    lines.push((String::new(), false));

    let selected = selected.min(MENU_ITEMS.len() - 1);
    for (index, item) in MENU_ITEMS.iter().enumerate() {
        let marker = if index == selected { ">" } else { " " };
        lines.push((
            format!("{marker} {}) {item}", index + 1),
            index == selected,
        ));
    }

    lines.push((String::new(), false));
    lines.push((
        "Panah Atas/Bawah pilih | Enter jalankan | 1-7 aksi | r segarkan | q keluar"
            .to_string(),
        false,
    ));
    lines
}

/// Pulihkan terminal: alternate screen keluar, kursor tampil, raw mode mati.
///
/// Best effort: dipanggil dari Drop dan panic hook, jadi error diabaikan.
fn restore_terminal() {
    let mut stdout = std::io::stdout();
    let _ = execute!(
        stdout,
        SetAttribute(Attribute::Reset),
        LeaveAlternateScreen,
        Show
    );
    let _ = terminal::disable_raw_mode();
}

/// Guard RAII: masuk raw mode + alternate screen, pulihkan saat drop.
///
/// Drop berjalan baik saat `run` sukses maupun saat error (`?`), sehingga
/// terminal tidak ditinggal dalam raw mode.
struct TerminalGuard {
    active: bool,
}

impl TerminalGuard {
    /// Aktifkan raw mode dan alternate screen.
    ///
    /// Returns:
    /// - `Ok(TerminalGuard)` bila terminal mendukung mode interaktif.
    /// - `Err(String)` bila bukan TTY / ioctl gagal (mis. output dipipe).
    fn enter() -> Result<Self, String> {
        terminal::enable_raw_mode()
            .map_err(|e| format!("TUI butuh terminal interaktif (raw mode gagal: {e})"))?;
        let mut stdout = std::io::stdout();
        if let Err(error) = execute!(stdout, EnterAlternateScreen, Hide, Clear(ClearType::All)) {
            let _ = terminal::disable_raw_mode();
            return Err(format!("gagal menyiapkan layar TUI: {error}"));
        }
        Ok(Self { active: true })
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        if self.active {
            restore_terminal();
            self.active = false;
        }
    }
}

/// Error IO crossterm → pesan pengguna.
fn tui_io_error(error: std::io::Error) -> String {
    format!("gagal menggambar TUI: {error}")
}

/// Bersihkan layar lalu gambar header + menu; baris terpilih disorot.
fn draw_tui<W: Write>(out: &mut W, state: &TuiState, selected: usize) -> Result<(), String> {
    queue!(out, Clear(ClearType::All), MoveTo(0, 0)).map_err(tui_io_error)?;
    for (row, (text, highlight)) in render_tui_frame(state, selected).into_iter().enumerate() {
        queue!(out, MoveTo(0, row as u16)).map_err(tui_io_error)?;
        if highlight {
            queue!(out, SetAttribute(Attribute::Reverse)).map_err(tui_io_error)?;
        }
        queue!(out, Print(text), SetAttribute(Attribute::Reset)).map_err(tui_io_error)?;
    }
    out.flush().map_err(tui_io_error)
}

/// Tunggu Enter (atau Esc) untuk kembali ke menu.
fn wait_for_return_key() -> Result<(), String> {
    loop {
        match event::read().map_err(|e| format!("gagal membaca tombol: {e}"))? {
            Event::Key(key)
                if matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) =>
            {
                if matches!(key.code, KeyCode::Enter | KeyCode::Esc) {
                    return Ok(());
                }
            }
            _ => {}
        }
    }
}

/// Tampilkan output aksi + error (bila ada), lalu tunggu Enter.
fn show_tui_output<W: Write>(
    out: &mut W,
    text: &str,
    error: Option<&str>,
) -> Result<(), String> {
    let mut body = String::new();
    if !text.trim().is_empty() {
        body.push_str(text.trim_end());
        body.push_str("\n\n");
    }
    if let Some(error) = error {
        body.push_str("Gagal: ");
        body.push_str(error);
        body.push_str("\n\n");
    }
    body.push_str("Tekan Enter untuk kembali...");

    // Raw mode: `\n` saja tidak kembali ke kolom 0; pakai `\r\n`.
    let normalized = body.replace("\r\n", "\n").replace('\n', "\r\n");
    queue!(out, Clear(ClearType::All), MoveTo(0, 0), Print(normalized))
        .map_err(tui_io_error)?;
    out.flush().map_err(tui_io_error)?;
    wait_for_return_key()
}

/// Jalankan satu aksi menu memakai perintah yang sama dengan subcommand CLI.
///
/// Returns:
/// - `Ok(())` bila aksi berhasil (perintah menulis hasilnya ke `out`).
/// - `Err(String)` pesan actionable (mis. aplikasi belum berjalan untuk stop).
fn run_tui_action<W: Write>(
    out: &mut W,
    path: &Path,
    action: TuiAction,
    tray: bool,
) -> Result<(), String> {
    match action {
        // `tray` hanya bisa diminta lewat `mikrokas-host --tray`. Tanpa itu
        // spawn memakai `--headless`, jadi jendela GUI tidak pernah muncul.
        TuiAction::Start => cmd_start(out, path, None, tray),
        TuiAction::Stop => cmd_stop(out, path),
        TuiAction::Status => cmd_status(out, path, false),
        TuiAction::Qr => cmd_qr(out, path, None, false),
        // Submenu tunnel butuh input interaktif; ditangani langsung oleh loop.
        TuiAction::Tunnel => Ok(()),
        // Bukan aksi: ditangani langsung oleh loop.
        TuiAction::Exit | TuiAction::KeepInTray | TuiAction::Invalid => Ok(()),
    }
}

/// Pastikan aplikasi GUI Host berjalan di tray, lalu siapkan pesan keluar.
///
/// Parameters:
/// - `path`: path `host_control.json`.
/// - `tray`: `true` bila CLI dijalankan dengan `--tray` (spawn memakai `--tray`).
///
/// Returns:
/// - `Ok(String)` pesan untuk dicetak setelah terminal TUI dipulihkan.
/// - `Err(String)` bila aplikasi GUI tidak bisa dijalankan atau control file
///   baru tidak muncul.
///
/// Side effects:
/// - Bila control endpoint belum hidup: karantina file kontrol basi, spawn
///   `mikrokas --headless`/`--tray`, lalu tunggu control file baru.
fn keep_host_in_tray(path: &Path, tray: bool) -> Result<String, String> {
    let mut log: Vec<u8> = Vec::new();
    if path.exists() {
        match probe_control(path) {
            // Proses GUI sudah hidup (endpoint menjawab): tidak perlu spawn.
            ControlProbe::Alive(_) | ControlProbe::Rejected(_) => {
                return Ok(TRAY_MESSAGE.to_string());
            }
            ControlProbe::Dead(message) => {
                writeln!(
                    &mut log,
                    "Control file lama tidak merespons ({message}); menyingkirkannya..."
                )
                .map_err(|e| format!("gagal menulis output: {e}"))?;
                quarantine_stale_control(&mut log, path)?;
            }
        }
    }
    let fresh_after = SystemTime::now();
    spawn_gui(&mut log, tray)?;
    wait_for_fresh_control(path, fresh_after)?;
    Ok(TRAY_MESSAGE.to_string())
}

/// Jalankan aksi CLI sambil menangkap outputnya untuk layar TUI.
fn capture_tui_action(
    path: &Path,
    action: TuiAction,
    tray: bool,
) -> (Result<(), String>, String) {
    let mut buffer: Vec<u8> = Vec::new();
    let result = run_tui_action(&mut buffer, path, action, tray);
    (result, String::from_utf8_lossy(&buffer).into_owned())
}

/// Item submenu tunnel; nomor tombol = indeks + 1.
const TUNNEL_MENU_ITEMS: [&str; 7] = [
    "Status",
    "Start Quick",
    "Start Named (URL + token)",
    "Start Custom (URL)",
    "Stop",
    "Pasang Cloudflare Tunnel",
    "Back",
];

/// Pilihan submenu tunnel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TunnelMenuChoice {
    Status,
    StartQuick,
    StartNamed,
    StartCustom,
    Stop,
    Install,
    Back,
}

/// Parse satu tombol submenu tunnel (murni, mudah diuji).
///
/// Returns:
/// - `Some(choice)` untuk `1..7` (`b`/`back` juga Back).
/// - `None` untuk tombol lain (diabaikan oleh loop).
fn parse_tunnel_menu_choice(line: &str) -> Option<TunnelMenuChoice> {
    match line.trim().to_ascii_lowercase().as_str() {
        "1" => Some(TunnelMenuChoice::Status),
        "2" => Some(TunnelMenuChoice::StartQuick),
        "3" => Some(TunnelMenuChoice::StartNamed),
        "4" => Some(TunnelMenuChoice::StartCustom),
        "5" => Some(TunnelMenuChoice::Stop),
        "6" => Some(TunnelMenuChoice::Install),
        "7" | "b" | "back" => Some(TunnelMenuChoice::Back),
        _ => None,
    }
}

/// Teks submenu tunnel (ASCII + `\r\n`, aman di raw mode).
fn render_tunnel_menu() -> String {
    let mut menu = String::from("=== Tunnel ===\r\n");
    for (index, item) in TUNNEL_MENU_ITEMS.iter().enumerate() {
        menu.push_str(&format!(" {}) {item}\r\n", index + 1));
    }
    menu.push_str("\r\n1-7 pilih | Esc kembali");
    menu
}

/// Gambar satu baris prompt di layar (label + teks yang sudah diketik).
fn draw_prompt<W: Write>(out: &mut W, label: &str, buffer: &str) -> Result<(), String> {
    queue!(
        out,
        Clear(ClearType::All),
        MoveTo(0, 0),
        Print(format!("{label}{buffer}"))
    )
    .map_err(tui_io_error)?;
    out.flush().map_err(tui_io_error)
}

/// Baca satu baris teks di raw mode.
///
/// Returns:
/// - `Ok(Some(text))` saat Enter ditekan.
/// - `Ok(None)` saat Esc (batal).
/// - `Err(String)` bila event terminal gagal dibaca.
fn prompt_line<W: Write>(out: &mut W, label: &str) -> Result<Option<String>, String> {
    let mut buffer = String::new();
    draw_prompt(out, label, &buffer)?;
    loop {
        let event = event::read().map_err(|e| format!("gagal membaca tombol: {e}"))?;
        let Event::Key(key) = event else {
            continue;
        };
        if !matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
            continue;
        }
        match key.code {
            KeyCode::Enter => return Ok(Some(buffer)),
            KeyCode::Esc => return Ok(None),
            KeyCode::Backspace => {
                buffer.pop();
            }
            KeyCode::Char(character) => buffer.push(character),
            _ => continue,
        }
        draw_prompt(out, label, &buffer)?;
    }
}

/// Jalankan satu aksi tunnel sambil menangkap outputnya untuk layar TUI.
fn capture_tunnel_action(path: &Path, action: TunnelAction) -> (Result<(), String>, String) {
    let mut buffer: Vec<u8> = Vec::new();
    let result = cmd_tunnel(&mut buffer, path, action);
    (result, String::from_utf8_lossy(&buffer).into_owned())
}

/// Submenu Tunnel: status/start/stop sampai pengguna memilih Back atau Esc.
///
/// Side effects: memakai `cmd_tunnel` yang sama dengan subcommand CLI (menulis
/// konfigurasi tunnel di server lewat control endpoint; TUI tidak membuka DB).
fn tunnel_submenu<W: Write>(out: &mut W, path: &Path) -> Result<(), String> {
    loop {
        queue!(
            out,
            Clear(ClearType::All),
            MoveTo(0, 0),
            Print(render_tunnel_menu())
        )
        .map_err(tui_io_error)?;
        out.flush().map_err(tui_io_error)?;

        let event = event::read().map_err(|e| format!("gagal membaca tombol: {e}"))?;
        let Event::Key(key) = event else {
            continue;
        };
        if !matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
            continue;
        }
        let choice = match key.code {
            KeyCode::Esc => return Ok(()),
            KeyCode::Char(character) => parse_tunnel_menu_choice(&character.to_string()),
            _ => None,
        };
        let Some(choice) = choice else {
            continue;
        };
        let action = match choice {
            TunnelMenuChoice::Back => return Ok(()),
            TunnelMenuChoice::Status => TunnelAction::Status,
            TunnelMenuChoice::Stop => TunnelAction::Stop,
            TunnelMenuChoice::Install => TunnelAction::Install,
            TunnelMenuChoice::StartQuick => TunnelAction::Start {
                mode: "quick".to_string(),
                url: None,
                token: None,
            },
            TunnelMenuChoice::StartNamed => {
                let Some(url) = prompt_line(out, "URL named tunnel (Esc batal): ")? else {
                    continue;
                };
                let url = url.trim().to_string();
                if url.is_empty() {
                    continue;
                }
                let Some(token) =
                    prompt_line(out, "Token tunnel (kosongkan = pakai tersimpan): ")?
                else {
                    continue;
                };
                let token = token.trim().to_string();
                TunnelAction::Start {
                    mode: "named".to_string(),
                    url: Some(url),
                    token: if token.is_empty() { None } else { Some(token) },
                }
            }
            TunnelMenuChoice::StartCustom => {
                let Some(url) = prompt_line(out, "URL custom tunnel (Esc batal): ")? else {
                    continue;
                };
                let url = url.trim().to_string();
                if url.is_empty() {
                    continue;
                }
                TunnelAction::Start {
                    mode: "custom".to_string(),
                    url: Some(url),
                    token: None,
                }
            }
        };
        let (result, text) = capture_tunnel_action(path, action);
        let error = result.err();
        show_tui_output(out, &text, error.as_deref())?;
    }
}

/// Hasil satu aksi menu: lanjut, keluar biasa, atau keluar sambil simpan di tray.
enum MenuOutcome {
    Continue,
    Exit,
    KeepInTray(String),
}

/// Jalankan item menu terpilih; `Exit` berarti pengguna memilih Keluar.
///
/// Submenu Tunnel dijalankan langsung di layar (bukan ditangkap ke buffer)
/// karena butuh input interaktif (URL/token).
fn handle_menu_action<W: Write>(
    out: &mut W,
    path: &Path,
    selected: usize,
    tray: bool,
) -> Result<MenuOutcome, String> {
    let action = MENU_ACTIONS[selected.min(MENU_ACTIONS.len() - 1)];
    match action {
        TuiAction::Exit => return Ok(MenuOutcome::Exit),
        TuiAction::KeepInTray => {
            return match keep_host_in_tray(path, tray) {
                Ok(message) => Ok(MenuOutcome::KeepInTray(message)),
                Err(error) => {
                    show_tui_output(out, "", Some(&error))?;
                    Ok(MenuOutcome::Continue)
                }
            };
        }
        TuiAction::Tunnel => {
            tunnel_submenu(out, path)?;
            return Ok(MenuOutcome::Continue);
        }
        _ => {}
    }
    let (result, text) = capture_tui_action(path, action, tray);
    let error = result.err();
    show_tui_output(out, &text, error.as_deref())?;
    Ok(MenuOutcome::Continue)
}

/// Loop TUI layar penuh sampai pengguna memilih Keluar / `q` / Esc.
///
/// Parameters:
/// - `path`: path `host_control.json`; semua aksi memakai control endpoint ini.
/// - `tray`: `true` bila CLI dijalankan dengan `--tray`.
///
/// Returns:
/// - `Ok(None)` saat pengguna memilih Keluar.
/// - `Ok(Some(message))` saat pengguna memilih "Simpan di Tray" (pesan dicetak
///   setelah terminal dipulihkan).
/// - `Err(String)` bila terminal/IO gagal (terminal tetap dipulihkan guard).
///
/// Side effects: aksi 1-4 memakai side effect perintah CLI yang sama (spawn
/// aplikasi headless, HTTP ke control endpoint); TUI sendiri tidak membuka DB.
fn tui_loop(path: &Path, tray: bool) -> Result<Option<String>, String> {
    let _guard = TerminalGuard::enter()?;

    // Panic di tengah raw mode tidak boleh meninggalkan terminal rusak.
    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        previous_hook(info);
    }));

    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let mut state = refresh_tui_state(path);
    let mut selected = 0usize;

    loop {
        draw_tui(&mut out, &state, selected)?;

        let event = event::read().map_err(|e| format!("gagal membaca tombol: {e}"))?;
        let Event::Key(key) = event else {
            // Resize dan event lain hanya memicu render ulang di loop berikutnya.
            continue;
        };
        if !matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
            continue;
        }

        match map_key(key.code) {
            TuiKey::Quit => return Ok(None),
            TuiKey::Up => selected = move_selection(selected, -1),
            TuiKey::Down => selected = move_selection(selected, 1),
            TuiKey::Refresh => state = refresh_tui_state(path),
            TuiKey::Ignored => {}
            TuiKey::Enter => match handle_menu_action(&mut out, path, selected, tray)? {
                MenuOutcome::Exit => return Ok(None),
                MenuOutcome::KeepInTray(message) => return Ok(Some(message)),
                MenuOutcome::Continue => state = refresh_tui_state(path),
            },
            TuiKey::Select(index) => {
                selected = index.min(MENU_ITEMS.len() - 1);
                match handle_menu_action(&mut out, path, selected, tray)? {
                    MenuOutcome::Exit => return Ok(None),
                    MenuOutcome::KeepInTray(message) => return Ok(Some(message)),
                    MenuOutcome::Continue => state = refresh_tui_state(path),
                }
            }
        }
    }
}

/// Titik masuk TUI layar penuh.
fn cmd_tui(path: &Path, tray: bool) -> Result<(), String> {
    if let Some(message) = tui_loop(path, tray)? {
        println!("{message}");
    }
    Ok(())
}

/// Titik masuk: parse argumen, jalankan perintah, keluar dengan kode 1 saat gagal.
fn run(args: &[String]) -> Result<(), String> {
    let cli = parse_args(args)?;
    // Bantuan tidak butuh file kontrol: jangan gagal hanya karena HOME kosong.
    if cli.command == Command::Help {
        print_help();
        return Ok(());
    }
    let path = control_file_path(cli.control_file.as_deref())?;
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    match cli.command {
        // Sudah ditangani di atas; cabang ini hanya untuk kelengkapan match.
        Command::Help => Ok(()),
        Command::Tui { tray } => cmd_tui(&path, tray),
        Command::Start { port, tray } => cmd_start(&mut out, &path, port, tray),
        Command::Stop => cmd_stop(&mut out, &path),
        Command::Status { json } => cmd_status(&mut out, &path, json),
        Command::Qr { png, ascii } => cmd_qr(&mut out, &path, png, ascii),
        Command::Tunnel { action } => cmd_tunnel(&mut out, &path, action),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(message) = run(&args) {
        eprintln!("mikrokas-host: {message}");
        std::process::exit(1);
    }
}

// ---------------------------------------------------------------------------
// Unit test helper murni
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// Bangun `Vec<String>` argumen dari literal untuk memanggil `parse_args`.
    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    #[test]
    fn parse_start_with_port_and_tray() {
        let cli = parse_args(&args(&["start", "--port", "9091", "--tray"])).unwrap();
        assert_eq!(
            cli,
            Cli {
                command: Command::Start {
                    port: Some(9091),
                    tray: true,
                },
                control_file: None,
            }
        );
    }

    #[test]
    fn parse_status_json_with_control_file_override() {
        let cli = parse_args(&args(&[
            "status",
            "--json",
            "--control-file",
            "/tmp/kontrol.json",
        ]))
        .unwrap();
        assert_eq!(cli.command, Command::Status { json: true });
        assert_eq!(cli.control_file, Some(PathBuf::from("/tmp/kontrol.json")));
    }

    #[test]
    fn parse_qr_png_and_ascii() {
        let cli = parse_args(&args(&["qr", "--png", "qr.png", "--ascii"])).unwrap();
        assert_eq!(
            cli.command,
            Command::Qr {
                png: Some(PathBuf::from("qr.png")),
                ascii: true,
            }
        );
    }

    #[test]
    fn parse_without_command_starts_tui() {
        assert_eq!(
            parse_args(&[]).unwrap().command,
            Command::Tui { tray: false }
        );
        // `--control-file` tanpa perintah tetap membuka TUI (dipakai smoke test).
        let cli = parse_args(&args(&["--control-file", "/tmp/kontrol.json"])).unwrap();
        assert_eq!(cli.command, Command::Tui { tray: false });
        assert_eq!(cli.control_file, Some(PathBuf::from("/tmp/kontrol.json")));
        // `--tray` diteruskan ke TUI supaya `start` dari menu memakai tray.
        assert_eq!(
            parse_args(&args(&["--tray"])).unwrap().command,
            Command::Tui { tray: true }
        );
    }

    #[test]
    fn parse_help_still_prints_usage() {
        assert_eq!(parse_args(&args(&["help"])).unwrap().command, Command::Help);
        assert_eq!(parse_args(&args(&["--help"])).unwrap().command, Command::Help);
    }

    #[test]
    fn parse_rejects_unknown_flag_command_and_port() {
        assert!(parse_args(&args(&["start", "--nope"])).is_err());
        assert!(parse_args(&args(&["serve"])).is_err());
        assert!(parse_args(&args(&["start", "--port", "0"])).is_err());
        assert!(parse_args(&args(&["start", "--port", "70000"])).is_err());
        assert!(parse_args(&args(&["start", "--port"])).is_err());
        assert!(parse_args(&args(&["qr", "--png"])).is_err());
    }

    #[test]
    fn parse_rejects_options_on_wrong_command() {
        assert!(parse_args(&args(&["stop", "--json"])).is_err());
        assert!(parse_args(&args(&["status", "--port", "8080"])).is_err());
        assert!(parse_args(&args(&["qr", "--json"])).is_err());
    }

    #[test]
    fn start_path_builds_query() {
        assert_eq!(start_path(None), "/start");
        assert_eq!(start_path(Some(8080)), "/start?port=8080");
    }

    #[test]
    fn windows_app_data_dir_uses_appdata() {
        let dir = windows_app_data_dir(Some(Path::new(r"C:\Users\Yudhis\AppData\Roaming")));
        assert_eq!(
            dir,
            Some(PathBuf::from(r"C:\Users\Yudhis\AppData\Roaming").join(APP_IDENTIFIER))
        );
        assert_eq!(windows_app_data_dir(None), None);
        assert_eq!(windows_app_data_dir(Some(Path::new(""))), None);
    }

    #[test]
    fn unix_app_data_dir_prefers_xdg_then_home() {
        assert_eq!(
            unix_app_data_dir(Some(Path::new("/data/xdg")), Some(Path::new("/home/yudhis"))),
            Some(PathBuf::from("/data/xdg").join(APP_IDENTIFIER))
        );
        // XDG kosong → fallback `$HOME/.local/share`.
        assert_eq!(
            unix_app_data_dir(Some(Path::new("")), Some(Path::new("/home/yudhis"))),
            Some(
                PathBuf::from("/home/yudhis")
                    .join(".local")
                    .join("share")
                    .join(APP_IDENTIFIER)
            )
        );
        assert_eq!(unix_app_data_dir(None, None), None);
    }

    #[test]
    fn control_file_path_uses_override_verbatim() {
        let path = control_file_path(Some(Path::new("/tmp/host_control.json"))).unwrap();
        assert_eq!(path, PathBuf::from("/tmp/host_control.json"));
    }

    #[test]
    fn parse_control_file_validates_fields() {
        let ok = parse_control_file(r#"{"port":47821,"token":"abc-123","pid":99}"#).unwrap();
        assert_eq!(ok.port, 47821);
        assert_eq!(ok.token, "abc-123");
        assert_eq!(ok.pid, Some(99));

        assert!(parse_control_file("bukan json").is_err());
        assert!(parse_control_file(r#"{"port":0,"token":"abc"}"#).is_err());
        assert!(parse_control_file(r#"{"port":47821,"token":"  "}"#).is_err());
        // CRLF bisa menyuntikkan header HTTP lain; harus ditolak.
        assert!(parse_control_file("{\"port\":47821,\"token\":\"abc\\r\\nX-Evil: 1\"}").is_err());
    }

    #[test]
    fn parse_http_response_reads_status_and_body() {
        let raw = b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 11\r\n\r\n{\"a\":true}";
        let response = parse_http_response(raw).unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.body, r#"{"a":true}"#);

        assert!(parse_http_response(b"tanpa pemisah").is_err());
    }

    #[test]
    fn parse_http_response_decodes_chunked_body() {
        // Chunk: `{"a":` (5) + `true` (4) + `}` (1) + terminator.
        let raw = b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n5\r\n{\"a\":\r\n4\r\ntrue\r\n1\r\n}\r\n0\r\n\r\n";
        let response = parse_http_response(raw).unwrap();
        assert_eq!(response.body, r#"{"a":true}"#);
    }

    #[test]
    fn error_message_prefers_json_error_field() {
        let response = HttpResponse {
            status: 401,
            body: r#"{"error":"Token kontrol tidak cocok"}"#.to_string(),
        };
        assert_eq!(error_message(&response), "Token kontrol tidak cocok");
        assert_eq!(
            error_message(&HttpResponse {
                status: 500,
                body: String::new(),
            }),
            "control endpoint menjawab HTTP 500"
        );
    }

    #[test]
    fn host_address_prefers_first_endpoint_then_primary_ip() {
        let with_endpoints = serde_json::json!({
            "endpoints": ["http://192.168.1.10:8080", "http://10.0.0.2:8080"],
            "primary_ip": "10.0.0.2",
            "port": 8080
        });
        assert_eq!(
            host_address(&with_endpoints).as_deref(),
            Some("http://192.168.1.10:8080")
        );

        let without_endpoints = serde_json::json!({
            "endpoints": [],
            "primary_ip": "192.168.1.10",
            "port": 8080
        });
        assert_eq!(
            host_address(&without_endpoints).as_deref(),
            Some("http://192.168.1.10:8080")
        );
        assert_eq!(host_address(&serde_json::json!({})), None);
    }

    #[test]
    fn render_terminal_qr_uses_half_blocks_and_ansi() {
        let rendered = render_terminal_qr(r#"{"v":1,"token":"abc"}"#).unwrap();
        // qr2term menggambar dua baris modul per baris teks dengan `▄`; ini
        // pola yang scan di terminal, bukan grid kotak kecil versi lama.
        assert!(rendered.contains('▄'), "harus memakai blok setengah Unicode");
        assert!(
            rendered.contains("\u{1b}["),
            "harus memuat escape ANSI warna terbalik"
        );
        assert!(!rendered.contains('█'), "tidak boleh memakai blok penuh");
        assert!(rendered.lines().count() > 5);
    }

    #[test]
    fn cmd_qr_prints_info_and_terminal_qr_from_endpoint() {
        let body: &'static str = r#"{"payload_json":"{\"v\":1,\"token\":\"abc\"}","server_ip":"192.168.1.10","port":8080,"endpoints":["http://192.168.1.10:8080"],"ttl_seconds":300,"expires_at":"2026-12-14T10:05:00Z","qr_png_base64":""}"#;
        let path = temp_control_path("qr");
        let port = spawn_mock_control(1, 200, body);
        write_control(&path, port);

        let mut out = Vec::new();
        cmd_qr(&mut out, &path, None, false).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("MikroKas Pairing Android"));
        assert!(text.contains("Endpoint: http://192.168.1.10:8080"));
        assert!(text.contains("Alamat  : http://192.168.1.10:8080"));
        assert!(text.contains("Berlaku : 5 menit"));
        assert!(text.contains("Kedaluwarsa: 2026-12-14T10:05:00Z"));
        assert!(text.contains('▄'));
        assert!(text.contains("\u{1b}["));

        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn parse_menu_choice_maps_numbers_and_quit_aliases() {
        assert_eq!(parse_menu_choice("1\r\n"), TuiAction::Start);
        assert_eq!(parse_menu_choice(" 2 "), TuiAction::Stop);
        assert_eq!(parse_menu_choice("3"), TuiAction::Status);
        assert_eq!(parse_menu_choice("4"), TuiAction::Qr);
        assert_eq!(parse_menu_choice("5"), TuiAction::Exit);
        assert_eq!(parse_menu_choice("6"), TuiAction::Tunnel);
        assert_eq!(parse_menu_choice("7"), TuiAction::KeepInTray);
        assert_eq!(parse_menu_choice("Q\n"), TuiAction::Exit);
        assert_eq!(parse_menu_choice("quit"), TuiAction::Exit);
        assert_eq!(parse_menu_choice(""), TuiAction::Invalid);
        assert_eq!(parse_menu_choice("9"), TuiAction::Invalid);
        assert_eq!(parse_menu_choice("start server"), TuiAction::Invalid);
    }

    #[test]
    fn menu_lists_keep_in_tray_separately_from_exit() {
        // Keluar tetap di 5; Simpan di Tray item baru di 7 dengan aksi berbeda.
        assert_eq!(MENU_ITEMS[4], "Keluar");
        assert!(MENU_ITEMS[6].contains("Simpan di Tray"));
        assert_eq!(MENU_ACTIONS[4], TuiAction::Exit);
        assert_eq!(MENU_ACTIONS[6], TuiAction::KeepInTray);
        assert_ne!(MENU_ACTIONS[4], MENU_ACTIONS[6]);
        assert!(TRAY_MESSAGE.contains("Host tetap berjalan di tray"));
        assert!(TRAY_MESSAGE.contains("mikrokas-host"));
    }

    #[test]
    fn keep_host_in_tray_reuses_live_endpoint_without_spawning() {
        let path = temp_control_path("keep-tray-live");
        let port = spawn_mock_control(1, 200, r#"{"running":true,"port":8080}"#);
        write_control(&path, port);

        let message = keep_host_in_tray(&path, false).unwrap();
        assert_eq!(message, TRAY_MESSAGE);

        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn render_tui_header_shows_running_state_mode_and_endpoints() {
        let status = serde_json::json!({
            "running": true,
            "mode": "server",
            "port": 8080,
            "endpoints": ["http://192.168.1.10:8080", "http://10.0.0.2:8080"]
        });
        let header = render_tui_header(Some(&status), None);
        assert!(header.contains("AKTIF"));
        assert!(!header.contains("NONAKTIF"));
        assert!(header.contains("Mode     : server"));
        assert!(header.contains("Alamat   : http://192.168.1.10:8080"));
        assert!(header.contains("http://10.0.0.2:8080"));
        // Menu/teks TUI harus ASCII agar aman di cmd.exe.
        assert!(header.is_ascii());
    }

    #[test]
    fn render_tui_header_explains_missing_app() {
        let header = render_tui_header(None, None);
        assert!(header.contains("belum berjalan"));
        assert!(header.contains("Mode headless"));
        assert!(header.is_ascii());

        let stopped = serde_json::json!({ "running": false, "mode": "client" });
        let header = render_tui_header(Some(&stopped), None);
        assert!(header.contains("NONAKTIF"));
        assert!(header.contains("Mode     : client"));
        assert!(header.contains("Alamat   : -"));
    }

    /// Direktori unik di temp untuk file kontrol test.
    fn temp_control_path(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "mikrokas-host-test-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("host_control.json")
    }

    /// Tulis file kontrol minimal untuk test.
    fn write_control(path: &Path, port: u16) {
        std::fs::write(path, format!(r#"{{"port":{port},"token":"test-token"}}"#)).unwrap();
    }

    /// Server HTTP loopback mini: balas `body` untuk `requests` koneksi.
    fn spawn_mock_control(requests: usize, status: u16, body: &'static str) -> u16 {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for _ in 0..requests {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let mut buffer = [0u8; 2048];
                let _ = stream.read(&mut buffer);
                let reason = if status == 200 { "OK" } else { "Error" };
                let response = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        port
    }

    /// Port loopback yang sudah dilepas: koneksi ke sana ditolak.
    fn closed_port() -> u16 {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.local_addr().unwrap().port()
    }

    #[test]
    fn control_file_is_fresh_compares_mtime() {
        let path = temp_control_path("fresh");
        write_control(&path, 1234);
        let after_write = SystemTime::now();

        assert!(control_file_is_fresh(
            &path,
            after_write - Duration::from_secs(60)
        ));
        assert!(!control_file_is_fresh(
            &path,
            after_write + Duration::from_secs(60)
        ));
        assert!(!control_file_is_fresh(
            &path.with_file_name("missing.json"),
            after_write
        ));

        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn quarantine_moves_stale_control_to_dot_stale() {
        let path = temp_control_path("quarantine");
        write_control(&path, 4321);
        let mut out = Vec::new();
        quarantine_stale_control(&mut out, &path).unwrap();

        assert!(!path.exists());
        assert!(stale_control_path(&path).exists());
        assert_eq!(
            stale_control_path(&path),
            PathBuf::from(format!("{}.stale", path.display()))
        );
        assert!(String::from_utf8(out).unwrap().contains("dipindahkan"));

        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn probe_control_classifies_alive_rejected_and_dead() {
        let alive_path = temp_control_path("probe-alive");
        let port = spawn_mock_control(1, 200, r#"{"running":true,"port":8080}"#);
        write_control(&alive_path, port);
        assert!(matches!(probe_control(&alive_path), ControlProbe::Alive(_)));

        let rejected_path = temp_control_path("probe-rejected");
        let port = spawn_mock_control(1, 401, r#"{"error":"Token kontrol tidak cocok"}"#);
        write_control(&rejected_path, port);
        match probe_control(&rejected_path) {
            ControlProbe::Rejected(control) => assert_eq!(control.port, port),
            other => panic!("harus Rejected, dapat {other:?}"),
        }

        // Port yang sudah ditutup: file dianggap basi, bukan dipakai.
        let dead_path = temp_control_path("probe-dead");
        write_control(&dead_path, closed_port());
        assert!(matches!(probe_control(&dead_path), ControlProbe::Dead(_)));

        for path in [alive_path, rejected_path, dead_path] {
            std::fs::remove_dir_all(path.parent().unwrap()).ok();
        }
    }

    #[test]
    fn cmd_start_uses_live_endpoint_without_spawning() {
        let path = temp_control_path("start-live");
        let body: &'static str = r#"{"port":8080,"running":true,"mode":"server","endpoints":["http://192.168.1.10:8080"]}"#;
        // probe GET /status, POST /start, lalu GET /status dari print_started.
        let port = spawn_mock_control(3, 200, body);
        write_control(&path, port);

        let mut out = Vec::new();
        cmd_start(&mut out, &path, None, false).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("Host aktif di http://192.168.1.10:8080"));

        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn cmd_start_reports_rejected_endpoint_without_spawning() {
        let path = temp_control_path("start-rejected");
        // probe GET /status (401) lalu POST /start (401): keduanya ditolak token.
        let port = spawn_mock_control(2, 401, r#"{"error":"Token kontrol tidak cocok"}"#);
        write_control(&path, port);

        let mut out = Vec::new();
        let error = cmd_start(&mut out, &path, None, false).unwrap_err();
        assert!(error.contains("Token kontrol tidak cocok"));

        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn cmd_start_quarantines_stale_control_before_spawn() {
        let path = temp_control_path("start-stale");
        write_control(&path, closed_port());

        let mut out = Vec::new();
        let error = cmd_start(&mut out, &path, None, false).unwrap_err();
        // Di test tidak ada `mikrokas`/`mikrokas.exe` di samping binary test.
        assert!(
            error.contains("executable aplikasi tidak ditemukan"),
            "{error}"
        );
        assert!(!path.exists());
        assert!(stale_control_path(&path).exists());

        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn cmd_status_prints_text_and_json() {
        let body: &'static str = r#"{"running":true,"mode":"server","port":8080,"setup_completed":true,"endpoints":["http://192.168.1.10:8080"],"connected_ws_clients":2}"#;
        let path = temp_control_path("status");
        let port = spawn_mock_control(2, 200, body);
        write_control(&path, port);

        let mut out = Vec::new();
        cmd_status(&mut out, &path, false).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("Status  : AKTIF"));
        assert!(text.contains("Mode    : server"));
        assert!(text.contains("Alamat  :\n  - http://192.168.1.10:8080"));
        assert!(text.contains("Client  : 2 terhubung"));

        let mut json_out = Vec::new();
        cmd_status(&mut json_out, &path, true).unwrap();
        assert_eq!(String::from_utf8(json_out).unwrap().trim(), body);

        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn render_tui_header_shows_control_error() {
        let header = render_tui_header(None, Some("gagal membaca host_control.json"));
        assert!(header.contains("belum berjalan"));
        assert!(header.contains("Error    : gagal membaca host_control.json"));

        let status = serde_json::json!({ "running": true, "mode": "server" });
        let header = render_tui_header(Some(&status), Some("control endpoint menjawab HTTP 500"));
        assert!(header.contains("AKTIF"));
        assert!(header.contains("Error    : control endpoint menjawab HTTP 500"));
    }

    #[test]
    fn map_key_maps_navigation_shortcuts_and_digits() {
        assert_eq!(map_key(KeyCode::Up), TuiKey::Up);
        assert_eq!(map_key(KeyCode::Down), TuiKey::Down);
        assert_eq!(map_key(KeyCode::Enter), TuiKey::Enter);
        assert_eq!(map_key(KeyCode::Esc), TuiKey::Quit);
        assert_eq!(map_key(KeyCode::Char('q')), TuiKey::Quit);
        assert_eq!(map_key(KeyCode::Char('r')), TuiKey::Refresh);
        assert_eq!(map_key(KeyCode::Char('1')), TuiKey::Select(0));
        assert_eq!(map_key(KeyCode::Char('4')), TuiKey::Select(3));
        assert_eq!(map_key(KeyCode::Char('5')), TuiKey::Quit);
        assert_eq!(map_key(KeyCode::Char('6')), TuiKey::Select(5));
        assert_eq!(map_key(KeyCode::Char('7')), TuiKey::Select(6));
        assert_eq!(map_key(KeyCode::Char('x')), TuiKey::Ignored);
        assert_eq!(map_key(KeyCode::Tab), TuiKey::Ignored);
    }

    #[test]
    fn move_selection_wraps_both_directions() {
        // Menu sekarang 7 item (Keluar di indeks 4, Tunnel di 5, Simpan di Tray di 6).
        assert_eq!(move_selection(0, 1), 1);
        assert_eq!(move_selection(4, 1), 5);
        assert_eq!(move_selection(5, 1), 6);
        assert_eq!(move_selection(6, 1), 0);
        assert_eq!(move_selection(0, -1), 6);
        assert_eq!(move_selection(2, -1), 1);
    }

    #[test]
    fn render_tui_frame_marks_and_highlights_selection() {
        let state = TuiState {
            status: Some(serde_json::json!({
                "running": true,
                "mode": "server",
                "port": 8080,
                "endpoints": ["http://192.168.1.10:8080"]
            })),
            error: None,
        };
        let frame = render_tui_frame(&state, 1);
        let joined = frame
            .iter()
            .map(|(line, _)| line.as_str())
            .collect::<Vec<_>>()
            .join("\n");

        assert!(joined.contains("> 2) Hentikan server"));
        assert!(joined.contains("  1) Mulai server"));
        assert!(joined.contains("AKTIF"));
        assert!(joined.contains("Alamat   : http://192.168.1.10:8080"));
        assert!(joined.contains("q keluar"));
        assert!(frame
            .iter()
            .find(|(line, _)| line.contains("Hentikan server"))
            .unwrap()
            .1);
        assert!(!frame
            .iter()
            .find(|(line, _)| line.contains("Mulai server"))
            .unwrap()
            .1);
    }

    #[test]
    fn render_tui_frame_clamps_out_of_range_selection() {
        let frame = render_tui_frame(&TuiState::default(), 99);
        // Seleksi di-clamp ke item terakhir (7 = Simpan di Tray).
        assert!(frame
            .iter()
            .any(|(line, highlight)| *highlight && line.contains("7) Simpan di Tray")));
    }

    #[test]
    fn parse_tunnel_status_stop_and_start_variants() {
        assert_eq!(
            parse_args(&args(&["tunnel", "status"])).unwrap().command,
            Command::Tunnel {
                action: TunnelAction::Status
            }
        );
        assert_eq!(
            parse_args(&args(&["tunnel", "stop"])).unwrap().command,
            Command::Tunnel {
                action: TunnelAction::Stop
            }
        );
        assert_eq!(
            parse_args(&args(&["tunnel", "install"])).unwrap().command,
            Command::Tunnel {
                action: TunnelAction::Install
            }
        );
        assert_eq!(
            parse_args(&args(&["tunnel", "start", "--mode", "quick"]))
                .unwrap()
                .command,
            Command::Tunnel {
                action: TunnelAction::Start {
                    mode: "quick".to_string(),
                    url: None,
                    token: None,
                }
            }
        );
        assert_eq!(
            parse_args(&args(&[
                "tunnel",
                "start",
                "--mode",
                "NAMED",
                "--url",
                "https://kasir.toko.id",
                "--token",
                "rahasia",
            ]))
            .unwrap()
            .command,
            Command::Tunnel {
                action: TunnelAction::Start {
                    mode: "named".to_string(),
                    url: Some("https://kasir.toko.id".to_string()),
                    token: Some("rahasia".to_string()),
                }
            }
        );
    }

    #[test]
    fn parse_tunnel_rejects_invalid_combinations() {
        // Subperintah wajib dan harus dikenal.
        assert!(parse_args(&args(&["tunnel"])).is_err());
        assert!(parse_args(&args(&["tunnel", "bogus"])).is_err());
        // `start` wajib --mode yang valid (`off` bukan aksi start).
        assert!(parse_args(&args(&["tunnel", "start"])).is_err());
        assert!(parse_args(&args(&["tunnel", "start", "--mode", "off"])).is_err());
        // `named`/`custom` wajib --url.
        assert!(parse_args(&args(&["tunnel", "start", "--mode", "named"])).is_err());
        assert!(parse_args(&args(&["tunnel", "start", "--mode", "custom"])).is_err());
        // status/stop/install menolak opsi mode/url/token.
        assert!(parse_args(&args(&["tunnel", "status", "--url", "https://a.b"])).is_err());
        assert!(parse_args(&args(&["tunnel", "stop", "--mode", "quick"])).is_err());
        assert!(parse_args(&args(&["tunnel", "install", "--mode", "quick"])).is_err());
        // Opsi perintah lain tidak bocor ke tunnel.
        assert!(parse_args(&args(&["tunnel", "status", "--json"])).is_err());
        assert!(parse_args(&args(&["tunnel", "status", "--port", "8080"])).is_err());
    }

    #[test]
    fn tunnel_start_path_percent_encodes_values() {
        assert_eq!(
            tunnel_start_path("quick", None, None),
            "/tunnel/start?mode=quick"
        );
        assert_eq!(
            tunnel_start_path("named", Some("https://kasir.toko.id"), Some("ab+cd")),
            "/tunnel/start?mode=named&url=https%3A%2F%2Fkasir.toko.id&token=ab%2Bcd"
        );
        // Karakter unreserved tidak di-encode.
        assert_eq!(encode_query_value("aZ0-_.~"), "aZ0-_.~");
    }

    #[test]
    fn cmd_tunnel_status_prints_mode_url_and_token_flag() {
        let body: &'static str = r#"{"tunnel_mode":"quick","running":true,"url":"https://abc.trycloudflare.com","has_token":false}"#;
        let path = temp_control_path("tunnel-status");
        let port = spawn_mock_control(1, 200, body);
        write_control(&path, port);

        let mut out = Vec::new();
        cmd_tunnel(&mut out, &path, TunnelAction::Status).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("Status  : AKTIF"));
        assert!(text.contains("Mode    : quick"));
        assert!(text.contains("URL     : https://abc.trycloudflare.com"));
        assert!(text.contains("Token   : belum ada"));

        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn parse_tunnel_menu_choice_maps_digits_and_back() {
        assert_eq!(parse_tunnel_menu_choice("1"), Some(TunnelMenuChoice::Status));
        assert_eq!(
            parse_tunnel_menu_choice("2"),
            Some(TunnelMenuChoice::StartQuick)
        );
        assert_eq!(
            parse_tunnel_menu_choice("3"),
            Some(TunnelMenuChoice::StartNamed)
        );
        assert_eq!(
            parse_tunnel_menu_choice("4"),
            Some(TunnelMenuChoice::StartCustom)
        );
        assert_eq!(parse_tunnel_menu_choice("5"), Some(TunnelMenuChoice::Stop));
        assert_eq!(
            parse_tunnel_menu_choice("6"),
            Some(TunnelMenuChoice::Install)
        );
        assert_eq!(parse_tunnel_menu_choice("7"), Some(TunnelMenuChoice::Back));
        assert_eq!(parse_tunnel_menu_choice("b"), Some(TunnelMenuChoice::Back));
        assert_eq!(parse_tunnel_menu_choice("9"), None);
        assert_eq!(parse_tunnel_menu_choice("start"), None);
    }

    #[test]
    fn render_tunnel_menu_lists_all_actions() {
        let menu = render_tunnel_menu();
        for line in [
            "1) Status",
            "2) Start Quick",
            "3) Start Named",
            "4) Start Custom",
            "5) Stop",
            "6) Pasang Cloudflare Tunnel",
            "7) Back",
        ] {
            assert!(menu.contains(line), "menu harus memuat {line}");
        }
        // Teks TUI harus ASCII + `\r\n` agar aman di raw mode.
        assert!(menu.is_ascii());
        assert!(menu.contains("\r\n"));
    }

    #[test]
    fn render_tui_header_shows_tunnel_mode_and_url() {
        let status = serde_json::json!({
            "running": true,
            "mode": "server",
            "port": 8080,
            "endpoints": ["http://192.168.1.10:8080"],
            "tunnel": {
                "installed": true,
                "status": "running",
                "mode": "quick",
                "public_url": "https://abc.trycloudflare.com",
                "remote_url": null,
                "has_tunnel_token": false
            }
        });
        let header = render_tui_header(Some(&status), None);
        assert!(header.contains("Tunnel   : quick (running)"));
        assert!(header.contains("https://abc.trycloudflare.com"));
        assert!(header.is_ascii());

        // Mode off dan tidak berjalan: baris Tunnel tidak ditampilkan.
        let idle = serde_json::json!({
            "running": true,
            "mode": "server",
            "tunnel": { "status": "stopped", "mode": "off" }
        });
        let header = render_tui_header(Some(&idle), None);
        assert!(!header.contains("Tunnel   :"));
    }

    /// Buang escape ANSI agar lebar baris QR bisa dihitung.
    fn strip_ansi(text: &str) -> String {
        let mut out = String::new();
        let mut chars = text.chars().peekable();
        while let Some(character) = chars.next() {
            if character == '\u{1b}' {
                for next in chars.by_ref() {
                    if next == 'm' {
                        break;
                    }
                }
            } else {
                out.push(character);
            }
        }
        out
    }

    /// Lebar baris terpanjang setelah escape ANSI dibuang.
    fn widest_line(text: &str) -> usize {
        strip_ansi(text)
            .lines()
            .map(|line| line.chars().count())
            .max()
            .unwrap_or(0)
    }

    #[test]
    fn render_terminal_qr_uses_ec_l_and_two_module_quiet_zone() {
        // Payload pairing realistis (dua IP kandidat + dua endpoint LAN).
        let payload = r#"{"app":"mikrokas","server_ip":"192.168.1.10","port":8080,"pairing_token":"8f14e45f-ea2c-4c3a-9d3b-6c1c2a5e0f11","candidates":["192.168.1.10","10.0.0.5"],"endpoints":["http://192.168.1.10:8080","http://10.0.0.5:8080"],"remote_url":null,"server_id":"11111111-1111-4111-8111-111111111111"}"#;
        let compact = render_terminal_qr(payload).unwrap();
        let original = qr2term::generate_qr_string(payload.as_bytes()).unwrap();

        // Lebar = modul QR (EC L) + quiet zone 2 modul di tiap sisi.
        let code = qrcode::QrCode::with_error_correction_level(
            payload.as_bytes(),
            qrcode::EcLevel::L,
        )
        .unwrap();
        assert_eq!(
            widest_line(&compact),
            code.width() + 2 * TERMINAL_QUIET_ZONE_MODULES,
            "quiet zone harus 2 modul dan QR memakai EC L"
        );
        // Tidak boleh lebih lebar dari output qr2term (EC M, quiet zone 2).
        assert!(
            widest_line(&compact) <= widest_line(&original),
            "QR ringkas ({}) harus <= QR lama ({})",
            widest_line(&compact),
            widest_line(&original)
        );
        // Pola scan tetap sama: blok setengah + warna ANSI.
        assert!(compact.contains('▄'));
        assert!(compact.contains("\u{1b}["));
    }

    #[test]
    fn stop_response_terminated_descriptions_are_extracted() {
        let with_terminated = serde_json::json!({
            "running": false,
            "terminated": ["mikrokas.exe (PID 1234, port 25567)", "mikrokas-host (PID 99, port 25568)"]
        });
        assert_eq!(
            terminated_descriptions(&with_terminated),
            vec![
                "mikrokas.exe (PID 1234, port 25567)".to_string(),
                "mikrokas-host (PID 99, port 25568)".to_string()
            ]
        );
        // Respons lama/tanpa field: kosong, bukan error.
        let without = serde_json::json!({ "running": false });
        assert!(terminated_descriptions(&without).is_empty());
        let invalid = serde_json::json!({ "running": false, "terminated": "bukan-array" });
        assert!(terminated_descriptions(&invalid).is_empty());
    }
}
