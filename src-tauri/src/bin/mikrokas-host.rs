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
//! ```
//!
//! Tanpa argumen CLI membuka menu interaktif di stdin/stdout (tanpa dependency
//! baru, teks ASCII agar terbaca di cmd.exe/PowerShell/terminal POSIX).
//! Subcommand tetap ada untuk skrip: exit code dan output tidak berubah.
//!
//! Tanpa dependency baru: parsing arg manual, HTTP memakai `std::net::TcpStream`
//! + `serde_json`, QR ASCII memakai crate `qrcode` yang sudah ada.

use std::io::{BufRead, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command as ProcessCommand, Stdio};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::Value;

/// Header wajib pada setiap request control endpoint (sama dengan WP-B).
const CONTROL_HEADER: &str = "X-MikroKas-Control";

/// Nama file penanda control endpoint di `app_data_dir()` (sama dengan WP-B).
const CONTROL_FILE: &str = "host_control.json";

/// Identifier Tauri; menentukan nama direktori data aplikasi.
const APP_IDENTIFIER: &str = "com.yudhis.mikrokas";

/// Batas waktu membuka koneksi ke control endpoint (loopback, harus cepat).
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

/// Batas waktu baca/tulis setelah koneksi terbuka.
const IO_TIMEOUT: Duration = Duration::from_secs(10);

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
    /// Tanpa argumen perintah: menu interaktif di stdin/stdout.
    Tui,
    Help,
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
    let mut control_file: Option<PathBuf> = None;
    let mut port: Option<u16> = None;
    let mut png: Option<PathBuf> = None;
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
            "--json" => json = true,
            "--tray" => tray = true,
            "--ascii" => ascii = true,
            flag if flag.starts_with('-') => {
                return Err(format!("opsi tidak dikenal: {flag}"));
            }
            other => {
                if name.is_some() {
                    return Err(format!("perintah ganda: {other}"));
                }
                name = Some(other.to_string());
            }
        }
        index += 1;
    }

    // Tanpa perintah: buka menu interaktif (bukan error) agar ramah pengguna.
    // `help` eksplisit tetap mencetak bantuan untuk skrip/dokumentasi.
    let command = match name.as_deref() {
        None => Command::Tui,
        Some("help") => Command::Help,
        Some("start") => Command::Start { port, tray },
        Some("stop") => {
            if json || tray || ascii || png.is_some() || port.is_some() {
                return Err("perintah `stop` tidak menerima opsi tambahan".to_string());
            }
            Command::Stop
        }
        Some("status") => {
            if tray || ascii || png.is_some() || port.is_some() {
                return Err("perintah `status` hanya menerima --json".to_string());
            }
            Command::Status { json }
        }
        Some("qr") => {
            if json || tray || port.is_some() {
                return Err("perintah `qr` hanya menerima --png dan --ascii".to_string());
            }
            Command::Qr { png, ascii }
        }
        Some(other) => return Err(format!("perintah tidak dikenal: {other}")),
    };
    Ok(Cli { command, control_file })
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
/// Side effects: membuat proses anak yang hidup mandiri (stdio dibuang), lalu
/// langsung kembali tanpa menunggu proses selesai.
fn spawn_gui(tray: bool) -> Result<(), String> {
    let executable = gui_executable()?;
    let flag = if tray { "--tray" } else { "--headless" };
    ProcessCommand::new(&executable)
        .arg(flag)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("gagal menjalankan {}: {e}", executable.display()))?;
    println!("Menjalankan {} {flag} ...", executable.display());
    Ok(())
}

/// Tunggu sampai control endpoint menjawab `GET /status` dengan 200.
///
/// Returns:
/// - `Ok(ControlFile)` berisi port+token yang sudah terbukti hidup.
/// - `Err(String)` setelah [`STARTUP_TIMEOUT`] dengan error terakhir.
///
/// Side effects: polling file kontrol + koneksi loopback setiap
/// [`POLL_INTERVAL`] sampai batas waktu.
fn wait_for_control(path: &Path) -> Result<ControlFile, String> {
    let deadline = Instant::now() + STARTUP_TIMEOUT;
    let mut last_error = "control endpoint belum siap".to_string();
    while Instant::now() < deadline {
        match read_control_file(path) {
            Ok(control) => match http_request(control.port, "GET", "/status", &control.token) {
                Ok(response) if response.status == 200 => return Ok(control),
                Ok(response) => last_error = error_message(&response),
                Err(e) => last_error = e,
            },
            Err(e) => last_error = e,
        }
        std::thread::sleep(POLL_INTERVAL);
    }
    Err(format!(
        "aplikasi tidak siap dalam {} detik ({last_error}); jalankan ulang aplikasi",
        STARTUP_TIMEOUT.as_secs()
    ))
}

// ---------------------------------------------------------------------------
// Perintah
// ---------------------------------------------------------------------------

/// `start`: nyalakan server; spawn aplikasi headless bila belum berjalan.
///
/// Side effects:
/// - Bila aplikasi belum berjalan: menjalankan proses `mikrokas --headless`.
/// - Meminta control endpoint menyalakan LAN Server (DB tidak diubah CLI).
fn cmd_start(path: &Path, port: Option<u16>, tray: bool) -> Result<(), String> {
    // 1) Coba endpoint yang sudah ada. Gagal konek = aplikasi belum berjalan.
    if let Ok(control) = read_control_file(path) {
        if let Ok(response) = http_request(control.port, "POST", &start_path(port), &control.token) {
            // 401/500: aplikasi hidup tapi menolak (token salah, bind gagal).
            let value = ensure_success(&response)?;
            return print_started(&value, path);
        }
    }

    // 2) Jalankan aplikasi headless, tunggu endpoint, lalu minta start.
    spawn_gui(tray)?;
    let control = wait_for_control(path)?;
    let response = http_request(control.port, "POST", &start_path(port), &control.token)?;
    let value = ensure_success(&response)?;
    print_started(&value, path)
}

/// Cetak `Host aktif di <alamat>` memakai `/status` (IP LAN, bukan loopback).
fn print_started(start_response: &Value, path: &Path) -> Result<(), String> {
    let started_port = start_response.get("port").and_then(Value::as_u64);
    let status = fetch_status(path).ok();

    let address = status
        .as_ref()
        .and_then(host_address)
        .unwrap_or_else(|| {
            let port = started_port.unwrap_or(0);
            format!("http://127.0.0.1:{port}")
        });
    println!("Host aktif di {address}");

    // Endpoint tambahan (mis. IP kandidat lain) membantu bila LAN multi-adapter.
    if let Some(status) = status.as_ref() {
        let extras: Vec<&str> = status
            .get("endpoints")
            .and_then(Value::as_array)
            .map(|list| list.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        for endpoint in extras.into_iter().filter(|endpoint| *endpoint != address) {
            println!("  - {endpoint}");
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
fn cmd_stop(path: &Path) -> Result<(), String> {
    let control = read_control_file(path)?;
    let response = http_request(control.port, "POST", "/stop", &control.token)?;
    let value = ensure_success(&response)?;
    let running = value
        .get("running")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    println!("Server {}", if running { "masih berjalan" } else { "dihentikan" });

    // Status terbaru bersifat informatif; kegagalan di sini tidak fatal.
    if let Ok(response) = http_request(control.port, "GET", "/status", &control.token) {
        if let Ok(status) = json_body(&response) {
            print_status(&status);
        }
    }
    Ok(())
}

/// `status`: cetak status server; `--json` mencetak body mentah.
fn cmd_status(path: &Path, json: bool) -> Result<(), String> {
    let control = read_control_file(path)?;
    let response = http_request(control.port, "GET", "/status", &control.token)?;
    let value = ensure_success(&response)?;
    if json {
        println!("{}", response.body.trim());
    } else {
        print_status(&value);
    }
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
fn print_status(status: &Value) {
    let running = status
        .get("running")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mode = status.get("mode").and_then(Value::as_str).unwrap_or("-");
    let setup = status
        .get("setup_completed")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    println!("MikroKas Host");
    println!("Status  : {}", if running { "AKTIF" } else { "NONAKTIF" });
    println!("Mode    : {mode}");
    println!("Setup   : {}", if setup { "selesai" } else { "belum" });
    match status.get("port").and_then(Value::as_u64) {
        Some(port) => println!("Port    : {port}"),
        None => println!("Port    : -"),
    }

    let endpoints: Vec<&str> = status
        .get("endpoints")
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if endpoints.is_empty() {
        println!("Alamat  : -");
    } else {
        println!("Alamat  :");
        for endpoint in endpoints {
            println!("  - {endpoint}");
        }
    }

    if let Some(clients) = status.get("connected_ws_clients").and_then(Value::as_u64) {
        println!("Client  : {clients} terhubung");
    }
    if let Some(error) = status.get("last_lan_error").and_then(Value::as_str) {
        println!("Error   : {error}");
    }
}

/// `qr`: tampilkan info + QR ASCII, dan/atau simpan PNG dari endpoint `/qr`.
///
/// Mode output:
/// - default: info + ASCII.
/// - `--ascii`: hanya ASCII.
/// - `--png <path>`: simpan PNG + info (tanpa ASCII).
/// - `--png` + `--ascii`: simpan PNG + ASCII (tanpa info).
fn cmd_qr(path: &Path, png: Option<PathBuf>, ascii_only: bool) -> Result<(), String> {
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
        println!("PNG QR disimpan di {}", target.display());
    }

    if !ascii_only {
        print_qr_info(&value);
    }
    if png.is_none() || ascii_only {
        println!("{}", render_ascii_qr(payload)?);
    }
    Ok(())
}

/// Info ringkas pairing dari payload `/qr`.
fn print_qr_info(qr: &Value) {
    println!("MikroKas Pairing Android");
    if let Some(endpoints) = qr.get("endpoints").and_then(Value::as_array) {
        for endpoint in endpoints.iter().filter_map(Value::as_str) {
            println!("Endpoint: {endpoint}");
        }
    }
    if let Some(ip) = qr.get("server_ip").and_then(Value::as_str) {
        if let Some(port) = qr.get("port").and_then(Value::as_u64) {
            println!("Alamat  : http://{ip}:{port}");
        }
    }
    if let Some(ttl) = qr.get("ttl_seconds").and_then(Value::as_i64) {
        // Token pairing berumur pendek (default 5 menit, design §5.3).
        println!("Berlaku : {} menit", (ttl / 60).max(1));
    }
    if let Some(expires) = qr.get("expires_at").and_then(Value::as_str) {
        println!("Kedaluwarsa: {expires}");
    }
    println!("Scan QR di bawah dari layar Client Android.");
}

/// Render `payload_json` menjadi QR ASCII (blok `█`) untuk terminal.
///
/// Lebar modul 2 karakter dan tinggi 1 baris agar proporsi QR mendekati persegi
/// di terminal (karakter terminal ±2x lebih tinggi daripada lebarnya).
///
/// Returns:
/// - `Ok(String)` QR multi-baris siap cetak.
/// - `Err(String)` bila payload terlalu besar untuk QR.
fn render_ascii_qr(payload: &str) -> Result<String, String> {
    let code = qrcode::QrCode::new(payload.as_bytes())
        .map_err(|e| format!("QR gagal dibuat: {e}"))?;
    Ok(code
        .render::<char>()
        .quiet_zone(true)
        .module_dimensions(2, 1)
        .build())
}

/// Cetak bantuan singkat.
fn print_help() {
    println!("mikrokas-host - kontrol MikroKas Host (desktop)");
    println!();
    println!("Pemakaian:");
    println!("  mikrokas-host                    menu interaktif (TUI)");
    println!("  mikrokas-host start [--port N] [--tray]");
    println!("  mikrokas-host stop");
    println!("  mikrokas-host status [--json]");
    println!("  mikrokas-host qr [--png <path>] [--ascii]");
    println!();
    println!("Mode headless: server berjalan di tray; antarmuka di terminal (TUI).");
    println!("Opsi global:");
    println!("  --control-file <path>  pakai file kontrol lain (uji/manual)");
    println!("  -h, --help             tampilkan bantuan");
}

// ---------------------------------------------------------------------------
// Menu interaktif (TUI)
// ---------------------------------------------------------------------------

/// Teks menu. ASCII murni agar sama di cmd.exe, PowerShell, dan terminal POSIX.
const TUI_MENU: &str = "1) Mulai server\n2) Hentikan server\n3) Status\n4) QR pairing\n5) Keluar\n";

/// Pilihan menu hasil parsing satu baris input.
#[derive(Debug, PartialEq, Eq)]
enum TuiAction {
    Start,
    Stop,
    Status,
    Qr,
    Exit,
    Invalid,
}

/// Parse satu baris input menu (murni: trim + abaikan besar/kecil huruf).
///
/// Parameters:
/// - `line`: satu baris mentah dari stdin (boleh berisi `\r\n` Windows).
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
        _ => TuiAction::Invalid,
    }
}

/// Susun header TUI: status server, alamat/endpoint, dan mode bila tersedia.
///
/// Parameters:
/// - `status`: payload `/status`, atau `None` bila aplikasi belum berjalan /
///   control endpoint tidak terjangkau.
///
/// Returns:
/// - `String` multi-baris siap tulis (ASCII saja).
fn render_tui_header(status: Option<&Value>) -> String {
    let mut out = String::from("=== MikroKas Host ===\n");
    out.push_str("Mode headless: server berjalan di tray; antarmuka di terminal (TUI).\n");
    let Some(status) = status else {
        out.push_str("Aplikasi : belum berjalan / control endpoint tidak terjangkau\n");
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
    out
}

/// Jalankan satu aksi menu memakai perintah yang sama dengan subcommand CLI.
///
/// Returns:
/// - `Ok(())` bila aksi berhasil (perintah mencetak hasilnya sendiri).
/// - `Err(String)` pesan actionable (mis. aplikasi belum berjalan untuk stop).
fn run_tui_action(path: &Path, action: TuiAction) -> Result<(), String> {
    match action {
        TuiAction::Start => cmd_start(path, None, false),
        TuiAction::Stop => cmd_stop(path),
        TuiAction::Status => cmd_status(path, false),
        TuiAction::Qr => cmd_qr(path, None, false),
        // Bukan aksi: ditangani langsung oleh loop.
        TuiAction::Exit | TuiAction::Invalid => Ok(()),
    }
}

/// Tulis `text` ke `output` lalu flush; error IO diubah menjadi `String`.
fn write_out<W: Write>(output: &mut W, text: &str) -> Result<(), String> {
    output
        .write_all(text.as_bytes())
        .and_then(|_| output.flush())
        .map_err(|e| format!("gagal menulis output TUI: {e}"))
}

/// Tampilkan "Tekan Enter ..." lalu tunggu satu baris.
///
/// Returns:
/// - `Ok(true)` bila pengguna menekan Enter.
/// - `Ok(false)` bila stdin EOF (pemanggil keluar agar tidak menggantung).
fn tui_pause<R: BufRead, W: Write>(input: &mut R, output: &mut W) -> Result<bool, String> {
    write_out(output, "Tekan Enter untuk kembali ke menu...")?;
    let mut line = String::new();
    match input.read_line(&mut line) {
        Ok(0) => Ok(false),
        Ok(_) => Ok(true),
        Err(e) => Err(format!("gagal membaca input TUI: {e}")),
    }
}

/// Loop TUI: render header + menu, baca satu baris, jalankan aksi.
///
/// Parameters:
/// - `path`: path `host_control.json`; semua aksi memakai control endpoint ini.
/// - `input`: sumber baris (stdin di produksi, buffer pada unit test).
/// - `output`: tujuan teks header/menu/prompt (stdout di produksi).
///
/// Returns:
/// - `Ok(())` saat pengguna memilih keluar (`5`/`q`/`quit`) atau stdin habis.
/// - `Err(String)` bila membaca/menulis stdin/stdout gagal.
///
/// Side effects: aksi 1-4 memakai side effect perintah CLI yang sama (spawn
/// aplikasi headless, HTTP ke control endpoint); TUI sendiri tidak membuka DB.
fn tui_loop<R: BufRead, W: Write>(
    path: &Path,
    input: &mut R,
    output: &mut W,
) -> Result<(), String> {
    loop {
        // Gagal mengambil status bukan error: header menjelaskan aplikasi mati.
        let status = fetch_status(path).ok();
        write_out(output, &render_tui_header(status.as_ref()))?;
        write_out(output, TUI_MENU)?;
        write_out(output, "Pilihan> ")?;

        let mut line = String::new();
        match input.read_line(&mut line) {
            Ok(0) => return Ok(()),
            Ok(_) => {}
            Err(e) => return Err(format!("gagal membaca input TUI: {e}")),
        }

        let action = parse_menu_choice(&line);
        match action {
            TuiAction::Exit => return Ok(()),
            TuiAction::Invalid => {
                write_out(output, "Pilihan tidak dikenal. Ketik 1-5 lalu Enter.\n")?;
                continue;
            }
            action => {
                // Perintah mencetak hasil sukses ke stdout; error dilaporkan di sini.
                if let Err(message) = run_tui_action(path, action) {
                    write_out(output, &format!("Gagal: {message}\n"))?;
                }
                if !tui_pause(input, output)? {
                    return Ok(());
                }
            }
        }
    }
}

/// Titik masuk TUI memakai stdin/stdout proses.
fn cmd_tui(path: &Path) -> Result<(), String> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut input = stdin.lock();
    let mut output = stdout.lock();
    tui_loop(path, &mut input, &mut output)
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
    match cli.command {
        // Sudah ditangani di atas; cabang ini hanya untuk kelengkapan match.
        Command::Help => Ok(()),
        Command::Tui => cmd_tui(&path),
        Command::Start { port, tray } => cmd_start(&path, port, tray),
        Command::Stop => cmd_stop(&path),
        Command::Status { json } => cmd_status(&path, json),
        Command::Qr { png, ascii } => cmd_qr(&path, png, ascii),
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
        assert_eq!(parse_args(&[]).unwrap().command, Command::Tui);
        // `--control-file` tanpa perintah tetap membuka TUI (dipakai smoke test).
        let cli = parse_args(&args(&["--control-file", "/tmp/kontrol.json"])).unwrap();
        assert_eq!(cli.command, Command::Tui);
        assert_eq!(cli.control_file, Some(PathBuf::from("/tmp/kontrol.json")));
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
    fn render_ascii_qr_produces_block_rows() {
        let rendered = render_ascii_qr("mikrokas://pair?token=abc").unwrap();
        assert!(rendered.contains('█'));
        assert!(rendered.lines().count() > 5);
    }

    #[test]
    fn parse_menu_choice_maps_numbers_and_quit_aliases() {
        assert_eq!(parse_menu_choice("1\r\n"), TuiAction::Start);
        assert_eq!(parse_menu_choice(" 2 "), TuiAction::Stop);
        assert_eq!(parse_menu_choice("3"), TuiAction::Status);
        assert_eq!(parse_menu_choice("4"), TuiAction::Qr);
        assert_eq!(parse_menu_choice("5"), TuiAction::Exit);
        assert_eq!(parse_menu_choice("Q\n"), TuiAction::Exit);
        assert_eq!(parse_menu_choice("quit"), TuiAction::Exit);
        assert_eq!(parse_menu_choice(""), TuiAction::Invalid);
        assert_eq!(parse_menu_choice("9"), TuiAction::Invalid);
        assert_eq!(parse_menu_choice("start server"), TuiAction::Invalid);
    }

    #[test]
    fn render_tui_header_shows_running_state_mode_and_endpoints() {
        let status = serde_json::json!({
            "running": true,
            "mode": "server",
            "port": 8080,
            "endpoints": ["http://192.168.1.10:8080", "http://10.0.0.2:8080"]
        });
        let header = render_tui_header(Some(&status));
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
        let header = render_tui_header(None);
        assert!(header.contains("belum berjalan"));
        assert!(header.contains("Mode headless"));
        assert!(header.is_ascii());

        let stopped = serde_json::json!({ "running": false, "mode": "client" });
        let header = render_tui_header(Some(&stopped));
        assert!(header.contains("NONAKTIF"));
        assert!(header.contains("Mode     : client"));
        assert!(header.contains("Alamat   : -"));
    }

    /// Path file kontrol yang tidak ada: semua aksi gagal dengan pesan, bukan
    /// menyentuh jaringan atau menjalankan GUI.
    fn missing_control_path() -> PathBuf {
        PathBuf::from("/nonexistent/mikrokas-host-tui/host_control.json")
    }

    #[test]
    fn tui_loop_exits_on_five_and_prints_menu() {
        let mut input = std::io::Cursor::new(b"5\n".to_vec());
        let mut output: Vec<u8> = Vec::new();
        tui_loop(&missing_control_path(), &mut input, &mut output).unwrap();
        let text = String::from_utf8(output).unwrap();
        assert!(text.contains("=== MikroKas Host ==="));
        assert!(text.contains("1) Mulai server"));
        assert!(text.contains("5) Keluar"));
        assert!(text.contains("Pilihan> "));
        // Sekali render saja: `5` langsung keluar tanpa pause.
        assert_eq!(text.matches("Pilihan> ").count(), 1);
    }

    #[test]
    fn tui_loop_exits_on_eof_without_hanging() {
        let mut input = std::io::Cursor::new(Vec::new());
        let mut output: Vec<u8> = Vec::new();
        tui_loop(&missing_control_path(), &mut input, &mut output).unwrap();
        assert!(String::from_utf8(output).unwrap().contains("Mode headless"));
    }

    #[test]
    fn tui_loop_reports_invalid_choice_then_rerenders() {
        let mut input = std::io::Cursor::new(b"9\n5\n".to_vec());
        let mut output: Vec<u8> = Vec::new();
        tui_loop(&missing_control_path(), &mut input, &mut output).unwrap();
        let text = String::from_utf8(output).unwrap();
        assert!(text.contains("Pilihan tidak dikenal"));
        assert_eq!(text.matches("1) Mulai server").count(), 2);
    }

    #[test]
    fn tui_loop_reports_action_error_then_pauses() {
        // `2` (stop) gagal karena file kontrol tidak ada; loop harus lanjut
        // menunggu Enter, lalu keluar pada `5`.
        let mut input = std::io::Cursor::new(b"2\n\n5\n".to_vec());
        let mut output: Vec<u8> = Vec::new();
        tui_loop(&missing_control_path(), &mut input, &mut output).unwrap();
        let text = String::from_utf8(output).unwrap();
        assert!(text.contains("Gagal: gagal membaca"));
        assert!(text.contains("Tekan Enter untuk kembali ke menu..."));
        assert_eq!(text.matches("1) Mulai server").count(), 2);
    }
}
