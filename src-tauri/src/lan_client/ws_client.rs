//! Listener WebSocket monitoring (`GET /ws/events`, header Bearer).
//!
//! Mendukung `ws://` (LAN) dan `wss://` (HTTPS/Tunnel) lewat
//! `tokio_tungstenite::connect_async` dengan fitur `rustls-tls-webpki-roots`.
//! Provider kripto rustls/ring sudah dipasang di `lib.rs::run()`.
//! Dijalankan di thread + runtime Tokio sendiri agar tidak mengganggu runtime
//! Tauri. Event diteruskan ke frontend lewat `lan-event`, status lewat
//! `lan-ws-status`.

use futures_util::StreamExt;
use crate::lan_client::RuntimeSnapshot;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::AUTHORIZATION;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;

type WsStream =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Kegagalan handshake WS: `401/403` permanen (jangan reconnect), sisanya transien.
enum ConnectError {
    Unauthorized(String),
    Transient(String),
}

/// State managed untuk menghentikan listener WS yang sedang berjalan.
#[derive(Default)]
pub struct MonitoringWsHandle {
    stop: Mutex<Option<Arc<AtomicBool>>>,
}

impl MonitoringWsHandle {
    /// Pasang flag stop baru hanya bila listener sedang aktif (satu lock atomik).
    ///
    /// Returns:
    /// - `Some((new_flag, old_flag))` bila flag lama ada dan belum diset stop.
    /// - `None` bila tidak ada listener / sudah stop, tanpa mengubah state.
    fn replace_if_running(&self) -> Option<(Arc<AtomicBool>, Arc<AtomicBool>)> {
        let mut guard = self.stop.lock().ok()?;
        let old_flag = guard.as_ref()?.clone();
        if old_flag.load(Ordering::SeqCst) {
            return None;
        }
        let new_flag = Arc::new(AtomicBool::new(false));
        *guard = Some(new_flag.clone());
        Some((new_flag, old_flag))
    }

    fn request_stop(&self) {
        if let Ok(mut guard) = self.stop.lock() {
            if let Some(flag) = guard.take() {
                flag.store(true, Ordering::SeqCst);
            }
        }
    }

    fn install(&self) -> Arc<AtomicBool> {
        let flag = Arc::new(AtomicBool::new(false));
        if let Ok(mut guard) = self.stop.lock() {
            if let Some(previous) = guard.replace(flag.clone()) {
                previous.store(true, Ordering::SeqCst);
            }
        }
        flag
    }

    /// Hapus flag stop bila masih menunjuk ke thread yang sedang berakhir.
    fn clear_if_matches(&self, flag: &Arc<AtomicBool>) {
        if let Ok(mut guard) = self.stop.lock() {
            if guard
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, flag))
            {
                *guard = None;
            }
        }
    }
}

/// Pasang flag stop lalu jalankan thread listener WS.
///
/// Parameters:
/// - `stop`: flag stop yang sudah dipasang oleh `start`/`replace_if_running`.
///
/// Side effects:
/// - Membersihkan flag bila thread gagal dibuat.
fn spawn_listener(
    app: &AppHandle,
    url: String,
    token: String,
    stop: Arc<AtomicBool>,
) -> Result<(), String> {
    let thread_app = app.clone();
    let thread_stop = stop.clone();
    let spawned = std::thread::Builder::new()
        .name("mikrokas-lan-ws".to_string())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    // Flag stop dipasang sebelum thread dibuat; bersihkan bila runtime gagal.
                    thread_app
                        .state::<MonitoringWsHandle>()
                        .clear_if_matches(&thread_stop);
                    let _ = thread_app.emit(
                        "lan-ws-status",
                        json!({ "status": "error", "message": error.to_string() }),
                    );
                    return;
                }
            };
            runtime.block_on(run_loop(thread_app, url, token, thread_stop));
        });
    if let Err(error) = spawned {
        if let Some(handle) = app.try_state::<MonitoringWsHandle>() {
            handle.clear_if_matches(&stop);
        }
        return Err(format!("Gagal menjalankan listener WS: {error}"));
    }
    Ok(())
}

/// True bila runtime client siap membuka WebSocket event ke Host.
///
/// Parameters:
/// - `mode`: mode runtime perangkat.
/// - `has_device_secret`: true bila pairing sudah menghasilkan device secret.
/// - `has_token`: true bila sesi login LAN punya token.
///
/// Returns:
/// - `true` hanya untuk `client_pc`/`client_mobile` yang sudah pairing + login.
///
/// Side effects: tidak ada (murni); dipakai `ensure_client_ws` dan unit test.
pub fn should_start_client_ws(mode: &str, has_device_secret: bool, has_token: bool) -> bool {
    matches!(mode, "client_pc" | "client_mobile") && has_device_secret && has_token
}

/// Pasang flag baru lalu mulai listener (dipakai `connect_monitoring_ws`).
pub fn start(app: &AppHandle, url: String, token: String) -> Result<(), String> {
    let stop = app.state::<MonitoringWsHandle>().install();
    spawn_listener(app, url, token, stop)
}

pub fn stop(app: &AppHandle) {
    if let Some(handle) = app.try_state::<MonitoringWsHandle>() {
        handle.request_stop();
    }
}

/// True bila listener monitoring WS sedang berjalan.
///
/// Parameters:
/// - `app`: AppHandle Tauri yang mengelola [`MonitoringWsHandle`].
///
/// Returns:
/// - `true` bila flag stop terpasang dan belum diminta berhenti.
pub fn is_running(app: &AppHandle) -> bool {
    app.try_state::<MonitoringWsHandle>()
        .and_then(|handle| handle.stop.lock().ok().map(|guard| {
            guard
                .as_ref()
                .is_some_and(|flag| !flag.load(Ordering::SeqCst))
        }))
        .unwrap_or(false)
}

/// Restart listener WS hanya bila sedang berjalan (dipakai setelah failover).
///
/// Parameters:
/// - `url`: URL WS terbaru hasil `RuntimeSnapshot::ws_url()`.
/// - `token`: token sesi aktif.
///
/// Side effects:
/// - Menghentikan listener lama dan memulai thread baru bila sedang aktif.
/// - Tidak melakukan apa pun bila WS tidak aktif.
pub fn restart_if_running(app: &AppHandle, url: String, token: String) -> Result<(), String> {
    let Some(handle) = app.try_state::<MonitoringWsHandle>() else {
        return Ok(());
    };
    let Some((new_flag, old_flag)) = handle.replace_if_running() else {
        return Ok(());
    };
    // Hentikan listener lama sebelum thread baru memakai URL failover.
    old_flag.store(true, Ordering::SeqCst);
    spawn_listener(app, url, token, new_flag)
}

/// Ambil URL WS terbaru dari DB; jatuh ke URL awal bila DB tidak terbaca.
///
/// Parameters:
/// - `fallback`: URL WS yang dipakai saat `connect_monitoring_ws` dipanggil.
///
/// Returns:
/// - URL dari `active_endpoint_url` terbaru bila tersedia, selain itu `fallback`.
fn current_ws_url(app: &AppHandle, fallback: &str) -> String {
    if let Some(state) = app.try_state::<crate::db::DbState>() {
        if let Ok(conn) = state.0.lock() {
            if let Ok(runtime) = RuntimeSnapshot::read(&conn) {
                if let Ok(url) = runtime.ws_url() {
                    return url;
                }
            }
        }
    }
    fallback.to_string()
}

async fn run_loop(app: AppHandle, url: String, token: String, stop: Arc<AtomicBool>) {
    while !stop.load(Ordering::SeqCst) {
        let _ = app.emit("lan-ws-status", json!({ "status": "connecting" }));
        // Baca ulang endpoint aktif setiap reconnect: failover mengubah DB tanpa
        // memanggil ulang `connect_monitoring_ws` dari frontend.
        let target_url = current_ws_url(&app, &url);
        match connect(&target_url, &token).await {
            Ok(stream) => {
                let _ = app.emit("lan-ws-status", json!({ "status": "connected" }));
                if let Err(message) = pump(&app, stream, stop.clone()).await {
                    let _ = app.emit(
                        "lan-ws-status",
                        json!({ "status": "error", "message": message }),
                    );
                }
            }
            Err(ConnectError::Unauthorized(message)) => {
                // Sesi/perangkat dicabut Server: berhenti total, jangan reconnect tiap 5 detik.
                if let Some(handle) = app.try_state::<MonitoringWsHandle>() {
                    handle.clear_if_matches(&stop);
                }
                let _ = app.emit(
                    "lan-ws-status",
                    json!({ "status": "unauthorized", "message": message }),
                );
                return;
            }
            Err(ConnectError::Transient(message)) => {
                let _ = app.emit(
                    "lan-ws-status",
                    json!({ "status": "error", "message": message }),
                );
            }
        }
        // Backoff 5 detik, tetap responsif terhadap permintaan stop.
        for _ in 0..25 {
            if stop.load(Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
    let _ = app.emit("lan-ws-status", json!({ "status": "disconnected" }));
}

/// Handshake WS/WSS dengan header Bearer.
///
/// `connect_async` otomatis memilih TLS untuk skema `wss://` memakai rustls +
/// webpki-roots (sama seperti `reqwest`); tidak ada stack TLS tambahan.
async fn connect(url: &str, token: &str) -> Result<WsStream, ConnectError> {
    let mut request = url
        .into_client_request()
        .map_err(|e| ConnectError::Transient(format!("URL WebSocket tidak valid: {e}")))?;
    let bearer = HeaderValue::from_str(&format!("Bearer {token}"))
        .map_err(|e| ConnectError::Transient(format!("Token WS tidak valid: {e}")))?;
    request.headers_mut().insert(AUTHORIZATION, bearer);
    match tokio_tungstenite::connect_async(request).await {
        Ok((stream, _response)) => Ok(stream),
        Err(tokio_tungstenite::tungstenite::Error::Http(response)) => {
            let status = response.status().as_u16();
            let body = response
                .body()
                .as_deref()
                .map(|bytes| String::from_utf8_lossy(bytes).trim().to_string())
                .filter(|text| !text.is_empty())
                .unwrap_or_else(|| format!("HTTP {status}"));
            if status == 401 || status == 403 {
                Err(ConnectError::Unauthorized(format!(
                    "Akses monitoring ditolak Server ({body})"
                )))
            } else {
                Err(ConnectError::Transient(format!(
                    "Handshake WebSocket gagal: {body}"
                )))
            }
        }
        Err(error) => Err(ConnectError::Transient(format!(
            "Gagal terhubung WebSocket: {error}"
        ))),
    }
}

async fn wait_stop(stop: &AtomicBool) {
    while !stop.load(Ordering::SeqCst) {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

async fn pump(app: &AppHandle, mut stream: WsStream, stop: Arc<AtomicBool>) -> Result<(), String> {
    loop {
        tokio::select! {
            _ = wait_stop(&stop) => {
                let _ = stream.close(None).await;
                break;
            }
            incoming = stream.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        if let Ok(value) = serde_json::from_str::<Value>(&text) {
                            let _ = app.emit("lan-event", value);
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Err(error)) => return Err(format!("Koneksi WS terputus: {error}")),
                    _ => {}
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_start_only_for_paired_client_with_token() {
        assert!(should_start_client_ws("client_pc", true, true));
        assert!(should_start_client_ws("client_mobile", true, true));
        assert!(!should_start_client_ws("client_pc", false, true));
        assert!(!should_start_client_ws("client_mobile", true, false));
        assert!(!should_start_client_ws("server", true, true));
        assert!(!should_start_client_ws("standalone", true, true));
    }

    /// Handle kosong / sudah stop tidak boleh diaktifkan kembali oleh restart.
    #[test]
    fn replace_if_running_returns_none_when_empty_or_stopped() {
        let handle = MonitoringWsHandle::default();
        assert!(handle.replace_if_running().is_none());

        let flag = handle.install();
        handle.request_stop();
        assert!(flag.load(Ordering::SeqCst));
        assert!(
            handle.replace_if_running().is_none(),
            "flag yang sudah stop tidak boleh ditukar dengan listener baru"
        );
    }

    /// Tukar flag secara atomik; sinyal pada flag lama tidak menghentikan flag baru.
    #[test]
    fn replace_if_running_swaps_live_flag_atomically() {
        let handle = MonitoringWsHandle::default();
        let old_flag = handle.install();
        let Some((new_flag, returned_old)) = handle.replace_if_running() else {
            panic!("listener aktif harus bisa ditukar");
        };
        assert!(Arc::ptr_eq(&old_flag, &returned_old));
        assert!(!old_flag.load(Ordering::SeqCst));
        assert!(!new_flag.load(Ordering::SeqCst));

        // `restart_if_running` menyetop listener lama setelah swap.
        returned_old.store(true, Ordering::SeqCst);
        assert!(old_flag.load(Ordering::SeqCst));
        assert!(!new_flag.load(Ordering::SeqCst));
        let guard = handle.stop.lock().expect("lock state WS");
        assert!(
            guard
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, &new_flag)),
            "state harus menunjuk ke flag baru"
        );
    }
}
