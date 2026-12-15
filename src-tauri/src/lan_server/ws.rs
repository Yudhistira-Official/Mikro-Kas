//! WebSocket `GET /ws/events` — wajib header `Authorization: Bearer <token>`.

use super::auth::SessionAuth;
use super::events::LanEvent;
use super::routes::bearer_token;
use super::{with_db, ApiError, LanServerState};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;

/// True bila role sesi boleh menerima event realtime lewat `/ws/events`.
///
/// Parameters:
/// - `role`: role user dari sesi LAN (`admin`/`supervisor`/`kasir`).
///
/// Returns:
/// - `true` untuk admin, supervisor, dan kasir (Client PC kasir ikut realtime).
/// - `false` untuk role lain.
///
/// Side effects: tidak ada (murni).
pub fn role_can_subscribe_events(role: &str) -> bool {
    matches!(role, "admin" | "supervisor" | "kasir")
}

pub async fn ws_handler(
    State(state): State<LanServerState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    let token = bearer_token(&headers)?;
    let session = with_db(&state.app, move |conn| {
        super::auth::authenticate(conn, &token)
    })
    .await?;
    // Semua sesi perangkat LAN yang sah (admin/supervisor/kasir) boleh menerima
    // event realtime agar Client PC (kasir) dan HP Admin sama-sama ter-update.
    if !role_can_subscribe_events(&session.role) {
        return Err(ApiError::forbidden(
            "Role tidak diizinkan untuk WebSocket realtime",
        ));
    }
    Ok(ws.on_upgrade(move |socket| handle_socket(state, socket, session)))
}

async fn handle_socket(state: LanServerState, socket: WebSocket, session: SessionAuth) {
    let (mut sender, mut receiver) = socket.split();
    let mut bus_rx = state.bus.subscribe();
    let (kill_tx, mut kill_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
    state.registry.register(&session.device_id, kill_tx.clone());

    let mut heartbeat = tokio::time::interval(Duration::from_secs(30));
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        tokio::select! {
            _ = kill_rx.recv() => {
                let _ = sender.send(Message::Close(None)).await;
                break;
            }
            _ = heartbeat.tick() => {
                let ping = LanEvent::new("ping", json!({}));
                let text = match serde_json::to_string(&ping) {
                    Ok(text) => text,
                    Err(_) => break,
                };
                if sender.send(Message::Text(text)).await.is_err() {
                    break;
                }
            }
            event = bus_rx.recv() => {
                match event {
                    Ok(event) => {
                        let text = match serde_json::to_string(&event) {
                            Ok(text) => text,
                            Err(_) => continue,
                        };
                        if sender.send(Message::Text(text)).await.is_err() {
                            break;
                        }
                    }
                    Err(RecvError::Lagged(_)) => continue,
                    Err(RecvError::Closed) => break,
                }
            }
            incoming = receiver.next() => {
                match incoming {
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(Message::Ping(payload))) => {
                        if sender.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Err(_)) => break,
                    _ => {}
                }
            }
        }
    }

    state.registry.unregister(&session.device_id, &kill_tx);
}


#[cfg(test)]
mod tests {
    use super::role_can_subscribe_events;

    #[test]
    fn ws_events_allows_admin_supervisor_kasir_only() {
        assert!(role_can_subscribe_events("admin"));
        assert!(role_can_subscribe_events("supervisor"));
        assert!(role_can_subscribe_events("kasir"));
        assert!(!role_can_subscribe_events("inventori"));
        assert!(!role_can_subscribe_events(""));
    }
}
