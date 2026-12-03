//! Embedded MikroKas LAN Server (Axum HTTP + WebSocket).
//!
//! Seluruh modul hanya dikompilasi untuk target non-Android. Handler mengakses
//! `DbState` secara serial lewat `spawn_blocking`, sehingga `Mutex<Connection>`
//! yang sudah ada tetap menjadi satu-satunya jalur tulis SQLite.

pub mod auth;
pub mod events;
pub mod routes;
pub mod ws;

#[cfg(test)]
mod tests;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use rusqlite::Connection;
use serde::Serialize;
use std::net::{IpAddr, SocketAddr, TcpListener};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Manager};
use tokio::sync::oneshot;

use crate::db::DbState;

#[derive(Debug, Clone, Serialize)]
pub struct ApiError {
    pub status: u16,
    pub message: String,
}

impl ApiError {
    fn new(status: u16, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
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

    pub fn too_many_requests(message: impl Into<String>) -> Self {
        Self::new(429, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(500, message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        (status, Json(serde_json::json!({ "error": self.message }))).into_response()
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
}

impl LanServerState {
    pub fn new(app: AppHandle) -> Self {
        Self {
            app,
            bus: Arc::new(events::LanEventBus::new()),
            registry: Arc::new(events::WsClientRegistry::default()),
            rate: Arc::new(auth::RateLimiter::new()),
        }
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
}

impl LanServerHandle {
    pub fn running_port(&self) -> Option<u16> {
        self.inner
            .lock()
            .ok()
            .and_then(|guard| guard.as_ref().map(|run| run.port))
    }
}

/// Semua IPv4 LAN non-loopback/non-link-local.
pub fn detect_local_ipv4() -> Vec<String> {
    let mut ips = Vec::new();
    if let Ok(interfaces) = local_ip_address::list_afinet_netifas() {
        for (_name, ip) in interfaces {
            if let IpAddr::V4(v4) = ip {
                if !v4.is_loopback() && !v4.is_link_local() {
                    let value = v4.to_string();
                    if !ips.contains(&value) {
                        ips.push(value);
                    }
                }
            }
        }
    }
    ips
}

/// Mulai Axum server di thread + runtime Tokio terpisah. Idempotent.
pub fn start_lan_server(app: &AppHandle, port: u16) -> Result<u16, String> {
    let handle = app.state::<LanServerHandle>();
    let mut guard = handle.inner.lock().map_err(|e| e.to_string())?;
    if let Some(running) = guard.as_ref() {
        return Ok(running.port);
    }

    let state = app.state::<LanServerState>().inner().clone();
    let std_listener = TcpListener::bind(("0.0.0.0", port))
        .map_err(|e| format!("Gagal membuka port {port}: {e}"))?;
    std_listener
        .set_nonblocking(true)
        .map_err(|e| format!("Gagal set nonblocking: {e}"))?;
    let actual_port = std_listener
        .local_addr()
        .map_err(|e| format!("Gagal membaca alamat lokal: {e}"))?
        .port();

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let router = routes::build_router(state);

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

    *guard = Some(RunningServer {
        port: actual_port,
        shutdown: Some(shutdown_tx),
    });
    Ok(actual_port)
}

/// Hentikan server (graceful shutdown). Mengembalikan true bila server memang berjalan.
pub fn stop_lan_server(app: &AppHandle) -> bool {
    let handle = match app.try_state::<LanServerHandle>() {
        Some(handle) => handle,
        None => return false,
    };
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
