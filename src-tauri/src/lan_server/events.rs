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

/// Kirim event ke bus LAN Server bila state tersedia.
///
/// Parameters:
/// - `app`: AppHandle proses Host (state LAN Server hanya ada di desktop).
/// - `event`: event yang akan dibroadcast ke seluruh klien WS.
///
/// Side effects:
/// - Menerbitkan event ke `LanEventBus`; tidak melakukan apa pun bila LAN
///   Server tidak aktif / state tidak terpasang (mis. mode standalone).
pub fn publish_to_app(app: &tauri::AppHandle, event: LanEvent) {
    use tauri::Manager;
    if let Some(state) = app.try_state::<crate::lan_server::LanServerState>() {
        state.bus.publish(event);
    }
}

/// Payload standar event katalog/produk.
///
/// Parameters:
/// - `produk_id`: id produk yang berubah (None untuk event katalog global).
/// - `nama`: nama produk (opsional, untuk tampilan/log klien).
///
/// Returns:
/// - JSON `{ produk_id, nama, source_device_id: "server-local" }`.
///
/// Side effects: tidak ada (murni); dipakai `try_emit_product_event` dan unit test.
pub fn product_event_payload(produk_id: Option<i64>, nama: Option<&str>) -> serde_json::Value {
    json!({
        "produk_id": produk_id,
        "nama": nama,
        "source_device_id": "server-local",
    })
}

/// Terbitkan event perubahan produk/katalog ke seluruh klien WS.
///
/// Parameters:
/// - `event_type`: mis. `product.created`, `product.updated`, `product.deleted`,
///   `catalog.updated`.
/// - `produk_id`: id produk terkait (opsional).
/// - `nama`: nama produk terkait (opsional).
///
/// Side effects:
/// - Menerbitkan satu event ke bus LAN Server bila state tersedia.
pub fn try_emit_product_event(
    app: &tauri::AppHandle,
    event_type: &str,
    produk_id: Option<i64>,
    nama: Option<&str>,
) {
    publish_to_app(
        app,
        LanEvent::new(event_type, product_event_payload(produk_id, nama)),
    );
}

/// Terbitkan event `catalog.updated` (import massal / perubahan katalog luas).
///
/// Parameters:
/// - `reason`: alasan singkat, mis. `"import"` atau `"purchase"`.
///
/// Side effects:
/// - Menerbitkan satu event `catalog.updated` ke bus LAN Server bila tersedia.
pub fn try_emit_catalog_updated(app: &tauri::AppHandle, reason: &str) {
    publish_to_app(
        app,
        LanEvent::new(
            "catalog.updated",
            json!({
                "reason": reason,
                "source_device_id": "server-local",
            }),
        ),
    );
}

/// Terbitkan event `stock.updated` untuk produk yang stoknya berubah.
///
/// Parameters:
/// - `produk_ids`: daftar id produk yang terdampak (duplikat diabaikan).
///
/// Returns: tidak ada.
///
/// Side effects:
/// - Membaca tabel `produk` (SELECT singkat) lalu menerbitkan satu event per
///   produk yang ditemukan; lock DB dilepas sebelum publish.
pub fn try_emit_stock_updated(app: &tauri::AppHandle, produk_ids: &[i64]) {
    use tauri::Manager;
    let Some(state) = app.try_state::<crate::db::DbState>() else {
        return;
    };
    let mut events = Vec::new();
    let mut seen: Vec<i64> = Vec::new();
    {
        let Ok(conn) = state.0.lock() else {
            return;
        };
        for produk_id in produk_ids {
            if seen.contains(produk_id) {
                continue;
            }
            seen.push(*produk_id);
            if let Ok((id, nama, stok, stok_minimum)) = conn.query_row(
                "SELECT id, nama, stok, COALESCE(stok_minimum,0) FROM produk WHERE id = ?1",
                rusqlite::params![produk_id],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, i64>(3)?,
                    ))
                },
            ) {
                events.push(json!({
                    "produk_id": id,
                    "nama": nama,
                    "stok": stok,
                    "stok_minimum": stok_minimum,
                    "status": if stok <= 0 { "habis" } else if stok <= stok_minimum { "menipis" } else { "aman" },
                    "source_device_id": "server-local",
                }));
            }
        }
    }
    for data in events {
        publish_to_app(app, LanEvent::new("stock.updated", data));
    }
}

/// Terbitkan event perubahan transaksi (created/updated/deleted) dari Host.
///
/// Parameters:
/// - `event_type`: mis. `transaction.created`, `transaction.updated`,
///   `transaction.deleted`.
/// - `data`: payload tambahan (mis. `transaksi_id`, `total`).
///
/// Side effects:
/// - Menerbitkan satu event ke bus LAN Server bila state tersedia.
pub fn try_emit_transaction_event(
    app: &tauri::AppHandle,
    event_type: &str,
    mut data: serde_json::Value,
) {
    if let Some(object) = data.as_object_mut() {
        object
            .entry("source_device_id".to_string())
            .or_insert_with(|| json!("server-local"));
    }
    publish_to_app(app, LanEvent::new(event_type, data));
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



#[cfg(test)]
mod tests {
    use super::*;

    /// Bus broadcast harus meneruskan event ke subscriber aktif.
    #[test]
    fn event_bus_publishes_to_subscribers() {
        let bus = LanEventBus::new();
        let mut rx = bus.subscribe();
        bus.publish(LanEvent::new("product.updated", product_event_payload(Some(7), Some("Kopi"))));
        let event = rx.try_recv().expect("event harus diterima");
        assert_eq!(event.event_type, "product.updated");
        assert_eq!(event.data["produk_id"], 7);
        assert_eq!(event.data["nama"], "Kopi");
        assert_eq!(event.data["source_device_id"], "server-local");
    }

    /// Serialisasi memakai field `type` sesuai kontrak klien.
    #[test]
    fn lan_event_serializes_type_field() {
        let event = LanEvent::new("catalog.updated", json!({"reason": "import"}));
        let value = serde_json::to_value(&event).unwrap();
        assert_eq!(value["type"], "catalog.updated");
        assert_eq!(value["data"]["reason"], "import");
    }
}
