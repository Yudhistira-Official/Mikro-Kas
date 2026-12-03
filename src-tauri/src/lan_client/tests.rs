//! Unit test Wave 2: antrean offline FIFO, katalog upsert, dan hidrasi sesi.

use super::sync;
use super::{
    apply_catalog, estimate_offline_total, ClientError, ClientItemInput, ClientTransactionInput,
};
use crate::commands::user_cmd::{AuthState, User};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

fn test_db(label: &str) -> Connection {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "mikrokas_lan_client_test_{label}_{}_{stamp}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let conn = crate::db::init_db(dir).expect("init_db test");
    conn.execute(
        "INSERT OR REPLACE INTO toko (id, nama_toko) VALUES (1, 'Toko Uji')",
        [],
    )
    .expect("seed toko");
    conn
}

#[tokio::test]
async fn offline_queue_fifo_marks_non_auth_4xx_failed_and_continues() {
    let conn = test_db("queue4xx");
    let state = crate::db::DbState(Mutex::new(conn));
    {
        let conn = state.0.lock().unwrap();
        for n in 1..=3 {
            sync::enqueue(&conn, &format!("uuid-{n}"), &json!({ "n": n }).to_string())
                .unwrap();
        }
    }

    let mut seen = Vec::new();
    let result = sync::process_pending_with_async(&state, |payload| {
        let n = serde_json::from_str::<Value>(&payload).unwrap()["n"]
            .as_i64()
            .unwrap();
        seen.push(n);
        async move {
            if n == 1 {
                Err(ClientError::http(400, "payload rusak"))
            } else {
                Ok(sync::SyncOutcome { transaksi_id: n })
            }
        }
    })
    .await
    .unwrap();

    assert_eq!(seen, vec![1, 2, 3], "antrean harus diproses FIFO");
    assert_eq!(result.processed, 3);
    assert_eq!(result.synced, 2);
    assert_eq!(result.failed, 1, "4xx non-auth menandai FAILED");
    assert!(!result.auth_required);
    assert_eq!(result.remaining, 0, "item setelah FAILED tetap diproses");

    let conn = state.0.lock().unwrap();
    let status_failed: String = conn
        .query_row(
            "SELECT status FROM offline_tx_queue WHERE client_tx_uuid = 'uuid-1'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(status_failed, "FAILED");
    let synced: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM offline_tx_queue WHERE status = 'SYNCED'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(synced, 2);
}

#[tokio::test]
async fn offline_queue_auth_failure_stops_batch() {
    let conn = test_db("queueauth");
    let state = crate::db::DbState(Mutex::new(conn));
    {
        let conn = state.0.lock().unwrap();
        sync::enqueue(&conn, "uuid-a", &json!({ "n": 1 }).to_string()).unwrap();
        sync::enqueue(&conn, "uuid-b", &json!({ "n": 2 }).to_string()).unwrap();
    }

    let result = sync::process_pending_with_async(&state, |_payload| async {
        Err(ClientError::http(403, "login ulang"))
    })
    .await
    .unwrap();

    assert_eq!(result.processed, 1, "401/403 menghentikan batch");
    assert!(result.auth_required);
    assert_eq!(result.synced, 0);
    assert_eq!(result.remaining, 2, "kedua item tetap PENDING_SYNC");

    let conn = state.0.lock().unwrap();
    let pending: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM offline_tx_queue WHERE status = 'PENDING_SYNC'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(pending, 2);
}

#[test]
fn catalog_upsert_preserves_category_fk_and_updates_rows() {
    let mut conn = test_db("catalog");
    conn.execute("INSERT INTO kategori (id, nama) VALUES (1, 'Lama')", [])
        .unwrap();
    conn.execute(
        "INSERT INTO produk
             (id, kategori_id, nama, satuan, harga_beli, harga_jual, stok, stok_minimum, is_active)
         VALUES (1, 1, 'Produk Lama', 'pcs', 100, 200, 5, 1, 1)",
        [],
    )
    .unwrap();

    let payload = json!({
        "synced_at": "2026-12-02T10:00:00+08:00",
        "toko": {
            "nama_toko": "Toko Baru",
            "alamat": "Jl. Baru",
            "telepon": "0800",
            "email": null,
            "website": null,
            "npwp": null,
            "deskripsi": null,
            "qris_statis": null,
            "logo_base64": null
        },
        "kategori": [{ "id": 1, "nama": "Baru" }],
        "produk": [{
            "id": 1,
            "kategori_id": 1,
            "nama": "Produk Baru",
            "sku": null,
            "kata_kunci": null,
            "satuan": "pcs",
            "harga_beli": 150,
            "harga_jual": 250,
            "stok": 7,
            "stok_minimum": 2,
            "harga_diskon": 0,
            "diskon_berlaku_sampai": null,
            "satuan_multi": null,
            "merek": null,
            "tipe_item": "BARANG",
            "rak": null,
            "kode_item": null
        }]
    });

    let summary = apply_catalog(&mut conn, &payload, None).unwrap();
    assert_eq!(summary.kategori_count, 1);
    assert_eq!(summary.produk_count, 1);

    let (nama, kategori_id): (String, i64) = conn
        .query_row(
            "SELECT nama, kategori_id FROM produk WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(nama, "Produk Baru");
    assert_eq!(kategori_id, 1, "FK kategori tidak boleh putus akibat upsert");
}

#[test]
fn restore_cached_lan_session_hydrates_valid_and_skips_expired() {
    use crate::commands::lan_server_cmd::restore_cached_lan_session;

    let conn = test_db("restore");
    let user = User {
        id: 7,
        username: "kasir7".into(),
        nama_lengkap: Some("Kasir Tujuh".into()),
        role: "kasir".into(),
        is_active: true,
        must_change_password: false,
    };
    let cached = serde_json::to_string(&user).unwrap();
    let future = (chrono::Utc::now() + chrono::Duration::hours(2)).to_rfc3339();
    conn.execute(
        "UPDATE app_runtime_config SET cached_user_json = ?1, session_expires_at = ?2 WHERE id = 1",
        rusqlite::params![cached, future],
    )
    .unwrap();

    let auth = AuthState(Mutex::new(None));
    restore_cached_lan_session(&conn, &auth);
    assert_eq!(
        auth.0.lock().unwrap().as_ref().map(|value| value.username.clone()),
        Some("kasir7".to_string())
    );

    let auth_expired = AuthState(Mutex::new(None));
    conn.execute(
        "UPDATE app_runtime_config SET session_expires_at = '2000-01-01 00:00:00' WHERE id = 1",
        [],
    )
    .unwrap();
    restore_cached_lan_session(&conn, &auth_expired);
    assert!(
        auth_expired.0.lock().unwrap().is_none(),
        "cache kedaluwarsa tidak boleh menghidrasi AuthState"
    );
}

#[tokio::test]
async fn corrupt_queued_payload_is_failed_and_does_not_block_next_item() {
    let conn = test_db("queuecorrupt");
    let state = crate::db::DbState(Mutex::new(conn));
    {
        let conn = state.0.lock().unwrap();
        conn.execute(
            "INSERT INTO offline_tx_queue (client_tx_uuid, payload_json, status)
             VALUES ('uuid-corrupt', '{bukan json', 'PENDING_SYNC')",
            [],
        )
        .unwrap();
        sync::enqueue(&conn, "uuid-ok", &json!({ "n": 2 }).to_string()).unwrap();
    }

    let mut seen = Vec::new();
    let result = sync::process_pending_with_async(&state, |payload| {
        let parsed = serde_json::from_str::<Value>(&payload)
            .map_err(|error| ClientError::http(400, format!("Payload antrean rusak: {error}")));
        match &parsed {
            Ok(value) => seen.push(value["n"].as_i64().unwrap()),
            Err(_) => seen.push(-1),
        }
        async move {
            parsed.map(|value| sync::SyncOutcome {
                transaksi_id: value["n"].as_i64().unwrap_or(0),
            })
        }
    })
    .await
    .unwrap();

    assert_eq!(seen, vec![-1, 2], "item korup lalu item berikutnya tetap FIFO");
    assert_eq!(result.processed, 2);
    assert_eq!(result.failed, 1, "JSON korup harus FAILED");
    assert_eq!(result.synced, 1, "item sehat setelahnya tetap tersinkron");
    assert_eq!(result.remaining, 0);

    let conn = state.0.lock().unwrap();
    let corrupt_status: String = conn
        .query_row(
            "SELECT status FROM offline_tx_queue WHERE client_tx_uuid = 'uuid-corrupt'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(corrupt_status, "FAILED");
}

#[test]
fn estimate_offline_total_uses_discount_and_adds_fees() {
    let conn = test_db("estimate");
    conn.execute(
        "INSERT INTO produk
             (id, kategori_id, nama, satuan, harga_beli, harga_jual, harga_diskon,
              stok, stok_minimum, is_active)
         VALUES (10, NULL, 'Diskon', 'pcs', 5000, 10000, 8000, 10, 1, 1)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO produk
             (id, kategori_id, nama, satuan, harga_beli, harga_jual, stok, stok_minimum, is_active)
         VALUES (20, NULL, 'Normal', 'pcs', 3000, 5000, 10, 1, 1)",
        [],
    )
    .unwrap();

    let input = ClientTransactionInput {
        client_tx_uuid: None,
        items: vec![
            ClientItemInput {
                produk_id: 10,
                qty: 2,
                satuan_pilihan: None,
            },
            ClientItemInput {
                produk_id: 20,
                qty: 1,
                satuan_pilihan: None,
            },
            // Produk tidak ada di cache lokal -> kontribusi 0, bukan gagal.
            ClientItemInput {
                produk_id: 999,
                qty: 3,
                satuan_pilihan: None,
            },
        ],
        metode_bayar: "tunai".into(),
        catatan: None,
        dibayar: None,
        diskon_nominal: Some(1_000),
        pajak_nominal: Some(500),
        biaya_layanan: Some(250),
        ongkir: Some(750),
        customer_id: None,
        sales_id: None,
    };

    // (8.000 x 2) + 5.000 - 1.000 + 500 + 250 + 750 = 21.500
    assert_eq!(estimate_offline_total(&conn, &input), 21_500);

    let mut too_much_discount = input;
    too_much_discount.diskon_nominal = Some(i64::MAX);
    too_much_discount.pajak_nominal = None;
    too_much_discount.biaya_layanan = None;
    too_much_discount.ongkir = None;
    assert_eq!(
        estimate_offline_total(&conn, &too_much_discount),
        0,
        "total tidak boleh negatif"
    );
}
