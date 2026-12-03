//! Event bus realtime LAN dan registry koneksi WebSocket aktif.

use serde::Serialize;
use serde_json::json;
use std::collections::HashMap;
use std::sync::Mutex;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::broadcast;

/// Satu pesan yang dikirim ke semua klien WebSocket terautentikasi.
#[derive(Debug, Clone, Serialize)]
pub struct LanEvent {
    #[serde(rename = "type")]
    pub event_type: String,
    pub timestamp: String,
    pub data: serde_json::Value,
}

impl LanEvent {
    pub fn new(event_type: &str, data: serde_json::Value) -> Self {
        Self {
            event_type: event_type.to_string(),
            timestamp: chrono::Local::now().to_rfc3339(),
            data,
        }
    }
}

/// Broadcast bus untuk event transaksi/stok/ping (desktop only).
pub struct LanEventBus {
    tx: broadcast::Sender<LanEvent>,
}

impl LanEventBus {
    pub fn new() -> Self {
        let (tx, _rx) = broadcast::channel(256);
        Self { tx }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<LanEvent> {
        self.tx.subscribe()
    }

    /// Kirim event; receiver yang belum ada tidak dianggap error.
    pub fn publish(&self, event: LanEvent) {
        let _ = self.tx.send(event);
    }
}

impl Default for LanEventBus {
    fn default() -> Self {
        Self::new()
    }
}

/// Registry device_id -> kanal pemutusan paksa koneksi WS.
#[derive(Default)]
pub struct WsClientRegistry {
    clients: Mutex<HashMap<String, Vec<UnboundedSender<()>>>>,
}

impl WsClientRegistry {
    pub fn register(&self, device_id: &str, sender: UnboundedSender<()>) {
        if let Ok(mut map) = self.clients.lock() {
            map.entry(device_id.to_string()).or_default().push(sender);
        }
    }

    pub fn unregister(&self, device_id: &str, sender: &UnboundedSender<()>) {
        if let Ok(mut map) = self.clients.lock() {
            if let Some(list) = map.get_mut(device_id) {
                list.retain(|existing| !existing.same_channel(sender));
                if list.is_empty() {
                    map.remove(device_id);
                }
            }
        }
    }

    /// Putuskan semua koneksi WS milik device_id; mengembalikan jumlah yang diputus.
    pub fn disconnect(&self, device_id: &str) -> usize {
        let removed = self
            .clients
            .lock()
            .ok()
            .and_then(|mut map| map.remove(device_id))
            .unwrap_or_default();
        for sender in &removed {
            let _ = sender.send(());
        }
        removed.len()
    }

    pub fn connected_count(&self) -> usize {
        self.clients
            .lock()
            .map(|map| map.values().map(Vec::len).sum())
            .unwrap_or(0)
    }

    pub fn is_connected(&self, device_id: &str) -> bool {
        self.clients
            .lock()
            .map(|map| map.contains_key(device_id))
            .unwrap_or(false)
    }
}

fn publish_to_app(app: &tauri::AppHandle, event: LanEvent) {
    use tauri::Manager;
    if let Some(state) = app.try_state::<crate::lan_server::LanServerState>() {
        state.bus.publish(event);
    }
}

/// Produk yang stoknya menyentuh `<= stok_minimum` (termasuk negatif) setelah transaksi.
fn depleted_products(app: &tauri::AppHandle, produk_ids: &[i64]) -> Vec<serde_json::Value> {
    use tauri::Manager;
    let Some(state) = app.try_state::<crate::db::DbState>() else {
        return Vec::new();
    };
    let Ok(conn) = state.0.lock() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen: Vec<i64> = Vec::new();
    for produk_id in produk_ids {
        if seen.contains(produk_id) {
            continue;
        }
        seen.push(*produk_id);
        if let Ok((nama, stok, stok_minimum)) = conn.query_row(
            "SELECT nama, stok, COALESCE(stok_minimum,0) FROM produk WHERE id = ?1",
            rusqlite::params![produk_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            },
        ) {
            if stok <= stok_minimum {
                out.push(json!({
                    "produk_id": produk_id,
                    "nama": nama,
                    "stok": stok,
                    "stok_minimum": stok_minimum,
                    "status": if stok <= 0 { "habis" } else { "menipis" },
                }));
            }
        }
    }
    out
}

/// Transaksi lokal di komputer Server juga harus tampil realtime di HP Admin.
/// Pemanggil WAJIB sudah melepas lock `DbState` sebelum memanggil fungsi ini.
pub fn try_emit_local_transaction(
    app: &tauri::AppHandle,
    transaksi_id: i64,
    total: i64,
    metode_bayar: String,
    kasir_nama: Option<String>,
    stock_warning: bool,
    produk_ids: &[i64],
) {
    let depleted = depleted_products(app, produk_ids);
    publish_to_app(
        app,
        LanEvent::new(
            "transaction.created",
            json!({
                "transaksi_id": transaksi_id,
                "total": total,
                "metode_bayar": metode_bayar,
                "kasir_nama": kasir_nama,
                "source_device_id": "server-local",
                "stock_warning": stock_warning,
            }),
        ),
    );
    for data in depleted {
        publish_to_app(app, LanEvent::new("stock.updated", data));
    }
}

