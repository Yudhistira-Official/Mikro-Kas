//! Unit test Wave 2: antrean offline FIFO, katalog upsert, dan hidrasi sesi.

use super::sync;
use super::{
    apply_catalog, dedupe_candidate_endpoints, dedupe_candidate_ips, enforce_cached_session,
    estimate_offline_total, evaluate_cached_session, evaluate_server_id, fetch_public_catalog,
    http_to_ws_url, is_local_lan_endpoint, normalize_endpoint_url, probe_endpoints_and_select,
    save_connection_with_endpoint, save_pairing_with_endpoints, update_active_endpoint,
    CachedSessionVerdict, ClientError, ClientErrorCode, ClientItemInput, ClientTransactionInput,
    PairingQrPayload, RuntimeSnapshot, ServerHealthResponse, ServerIdDecision,
    MAX_ENDPOINT_CANDIDATES,
};
use crate::commands::user_cmd::{AuthState, User};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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

// --- Slice 2: probing kandidat, ClientError terstruktur, dan revalidasi sesi ---

#[test]
fn candidate_dedupe_trims_blanks_dedupes_and_caps_at_four() {
    let candidates = vec![
        " 192.168.1.11 ".to_string(),
        "".to_string(),
        "   ".to_string(),
        // Duplikat primary harus dibuang.
        "192.168.1.10".to_string(),
        "192.168.1.12".to_string(),
        "192.168.1.13".to_string(),
        "192.168.1.14".to_string(),
    ];

    let result = dedupe_candidate_ips("192.168.1.10", &candidates, 4);

    assert_eq!(
        result,
        vec![
            "192.168.1.10".to_string(),
            "192.168.1.11".to_string(),
            "192.168.1.12".to_string(),
            "192.168.1.13".to_string(),
        ],
        "primary dulu, unik, maksimal 4"
    );
    assert!(
        dedupe_candidate_ips("   ", &[], 4).is_empty(),
        "IP kosong tidak boleh menjadi kandidat"
    );
    assert_eq!(
        dedupe_candidate_ips("10.0.0.1", &candidates, 99).len(),
        4,
        "batas keras 4 kandidat"
    );
}

#[test]
fn server_id_decision_covers_all_four_cases() {
    // Kasus 1: cocok -> terima.
    assert_eq!(
        evaluate_server_id(Some("srv-a"), Some("srv-a"), false),
        ServerIdDecision::Accept
    );
    // Kasus 2: beda -> lewati kandidat.
    assert_eq!(
        evaluate_server_id(Some("srv-a"), Some("srv-b"), true),
        ServerIdDecision::Mismatch
    );
    // Kasus 3: QR punya identitas, Server lama tidak -> butuh izin pengguna.
    assert_eq!(
        evaluate_server_id(Some("srv-a"), None, false),
        ServerIdDecision::Unverified
    );
    assert_eq!(
        evaluate_server_id(Some("srv-a"), None, true),
        ServerIdDecision::Accept
    );
    // Kasus 4: QR lama/manual tanpa identitas -> terima langsung.
    assert_eq!(
        evaluate_server_id(None, Some("srv-b"), false),
        ServerIdDecision::Accept
    );
    assert_eq!(
        evaluate_server_id(None, None, false),
        ServerIdDecision::Accept
    );
}

#[test]
fn legacy_pairing_payload_and_health_json_still_parse() {
    let legacy_payload = r#"{"server_ip":"192.168.1.10","port":8080,"pairing_token":"pr_abc"}"#;
    let payload: PairingQrPayload = serde_json::from_str(legacy_payload).unwrap();
    assert!(payload.candidates.is_empty(), "QR v4.0.x tanpa candidates");
    assert!(payload.server_id.is_none(), "QR v4.0.x tanpa server_id");

    let legacy_health = r#"{
        "status": "ok",
        "app": "mikrokas",
        "version": "4.0.2",
        "store_name": "Toko Lama",
        "server_time": "2026-01-01T00:00:00Z"
    }"#;
    let health: ServerHealthResponse = serde_json::from_str(legacy_health).unwrap();
    assert!(health.server_id.is_none(), "Server lama tanpa server_id");

    let new_health = r#"{
        "status": "ok",
        "app": "mikrokas",
        "version": "4.1.0",
        "store_name": "Toko Baru",
        "server_id": "srv-123",
        "server_time": "2026-01-01T00:00:00Z"
    }"#;
    let health: ServerHealthResponse = serde_json::from_str(new_health).unwrap();
    assert_eq!(health.server_id.as_deref(), Some("srv-123"));
}

#[test]
fn client_error_serializes_all_nine_structured_codes() {
    let cases = [
        (ClientErrorCode::ServerUnreachable, "server_unreachable"),
        (ClientErrorCode::WrongServer, "wrong_server"),
        (ClientErrorCode::UnverifiedServer, "unverified_server"),
        (ClientErrorCode::NetworkTimeout, "network_timeout"),
        (ClientErrorCode::RateLimited, "rate_limited"),
        (ClientErrorCode::TokenExpired, "token_expired"),
        (ClientErrorCode::TokenInvalid, "token_invalid"),
        (ClientErrorCode::DeviceRejected, "device_rejected"),
        (ClientErrorCode::InvalidPayload, "invalid_payload"),
    ];
    for (code, expected) in cases {
        assert_eq!(code.as_str(), expected);
        let error = ClientError::new(code, "pesan uji");
        let value = serde_json::to_value(&error).unwrap();
        assert_eq!(value["code"], expected);
        assert_eq!(value["message"], "pesan uji");
        assert_eq!(value["attempted_ips"], json!([]));
        assert!(
            value.get("retry_after_seconds").is_none(),
            "retry_after_seconds hanya ada untuk 429"
        );
        assert!(
            value.get("status").is_none(),
            "status internal tidak boleh bocor ke JS"
        );
    }

    let wrong = ClientError::wrong_server("bukan server tujuan").with_attempted_ips(vec![
        "10.0.0.1".to_string(),
        "10.0.0.2".to_string(),
    ]);
    let value = serde_json::to_value(&wrong).unwrap();
    assert_eq!(value["code"], "wrong_server");
    assert_eq!(value["attempted_ips"], json!(["10.0.0.1", "10.0.0.2"]));

    let limited = ClientError::rate_limited("terlalu sering", 42);
    let value = serde_json::to_value(&limited).unwrap();
    assert_eq!(value["code"], "rate_limited");
    assert_eq!(value["retry_after_seconds"], 42);
}

#[test]
fn http_status_and_message_map_to_structured_codes() {
    assert_eq!(
        ClientError::http(429, "Terlalu banyak percobaan").code,
        ClientErrorCode::RateLimited
    );
    // 503 = Server belum menyelesaikan setup awal: bukan `unverified_server`
    // (kode itu hanya berasal dari `evaluate_server_id`), pesan Server dipertahankan.
    let unavailable = ClientError::http(503, "Setup belum selesai");
    assert_eq!(unavailable.code, ClientErrorCode::ServerUnreachable);
    assert_eq!(unavailable.message, "Setup belum selesai");
    assert_eq!(
        ClientError::http(401, "Sesi kadaluarsa").code,
        ClientErrorCode::TokenExpired
    );
    assert_eq!(
        ClientError::http(401, "Token tidak valid").code,
        ClientErrorCode::TokenInvalid
    );
    assert_eq!(
        ClientError::http(403, "Perangkat sudah dicabut").code,
        ClientErrorCode::DeviceRejected
    );
    assert_eq!(
        ClientError::http(400, "Payload rusak").code,
        ClientErrorCode::InvalidPayload
    );
    assert_eq!(
        ClientError::http(500, "Kesalahan internal").code,
        ClientErrorCode::ServerUnreachable
    );

    // 429 dengan body Server: retry_after_seconds dipertahankan.
    let limited = ClientError::http_with_retry(429, "Tunggu", Some(30));
    assert_eq!(limited.code, ClientErrorCode::RateLimited);
    assert_eq!(limited.retry_after_seconds, Some(30));
    assert!(limited.is_client_error());
}

#[test]
fn cached_session_verdict_detects_revoke_and_demotion() {
    assert_eq!(
        evaluate_cached_session("admin", true, "admin", true),
        CachedSessionVerdict::Valid
    );
    assert_eq!(
        evaluate_cached_session("admin", true, "kasir", true),
        CachedSessionVerdict::RoleChanged,
        "role berubah harus fail closed"
    );
    assert_eq!(
        evaluate_cached_session("admin", false, "admin", true),
        CachedSessionVerdict::Revoked,
        "cache nonaktif harus fail closed"
    );
    assert_eq!(
        evaluate_cached_session("kasir", true, "kasir", false),
        CachedSessionVerdict::Revoked,
        "user nonaktif di Server harus fail closed"
    );
    assert!(CachedSessionVerdict::Valid.error_code().is_none());
    assert_eq!(
        CachedSessionVerdict::RoleChanged.error_code(),
        Some(ClientErrorCode::TokenInvalid)
    );
    assert_eq!(
        CachedSessionVerdict::Revoked.error_code(),
        Some(ClientErrorCode::DeviceRejected)
    );
}

#[test]
fn enforce_cached_session_clears_revoked_but_keeps_valid_session() {
    let conn = test_db("session_revalidate");
    let user = User {
        id: 7,
        username: "kasir7".into(),
        nama_lengkap: Some("Kasir Tujuh".into()),
        role: "admin".into(),
        is_active: true,
        must_change_password: false,
    };
    let cached = serde_json::to_string(&user).unwrap();
    conn.execute(
        "UPDATE app_runtime_config
         SET session_token = 'tok-uji', cached_user_json = ?1,
             session_expires_at = '2999-01-01 00:00:00'
         WHERE id = 1",
        rusqlite::params![cached],
    )
    .unwrap();

    // Valid: sesi dipertahankan.
    let auth_valid = AuthState(Mutex::new(Some(user.clone())));
    enforce_cached_session(&conn, &auth_valid, CachedSessionVerdict::Valid).unwrap();
    let token: Option<String> = conn
        .query_row(
            "SELECT session_token FROM app_runtime_config WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(token.as_deref(), Some("tok-uji"));
    assert!(auth_valid.0.lock().unwrap().is_some());

    // Demoted/revoked: token, cache, dan AuthState harus kosong.
    let auth_revoked = AuthState(Mutex::new(Some(user)));
    enforce_cached_session(&conn, &auth_revoked, CachedSessionVerdict::RoleChanged).unwrap();
    let (token, cached_json, expires): (Option<String>, Option<String>, Option<String>) = conn
        .query_row(
            "SELECT session_token, cached_user_json, session_expires_at
             FROM app_runtime_config WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert!(token.is_none());
    assert!(cached_json.is_none());
    assert!(expires.is_none());
    assert!(
        auth_revoked.0.lock().unwrap().is_none(),
        "AuthState harus dibersihkan saat fail closed"
    );
}

/// Seed sesi cache Client PC (role admin) untuk uji revalidasi reconnect.
fn seed_cached_admin_session(conn: &Connection) -> User {
    let user = User {
        id: 7,
        username: "admin7".into(),
        nama_lengkap: None,
        role: "admin".into(),
        is_active: true,
        must_change_password: false,
    };
    let cached = serde_json::to_string(&user).unwrap();
    conn.execute(
        "UPDATE app_runtime_config
         SET session_token = 'tok-uji', cached_user_json = ?1,
             session_expires_at = '2999-01-01 00:00:00'
         WHERE id = 1",
        rusqlite::params![cached],
    )
    .unwrap();
    user
}

/// Baca tiga kolom sesi cache dari `app_runtime_config`.
fn session_columns(conn: &Connection) -> (Option<String>, Option<String>, Option<String>) {
    conn.query_row(
        "SELECT session_token, cached_user_json, session_expires_at
         FROM app_runtime_config WHERE id = 1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )
    .unwrap()
}

#[test]
fn catalog_sync_identity_demotion_inactivation_or_deletion_fails_closed() {
    use crate::commands::lan_client_cmd::revalidate_cached_user;

    let cases: [(&str, Value); 3] = [
        (
            "demoted",
            json!({ "user": { "id": 7, "username": "admin7", "role": "kasir", "is_active": true } }),
        ),
        (
            "inactive",
            json!({ "user": { "id": 7, "username": "admin7", "role": "admin", "is_active": false } }),
        ),
        // `user` hadir sebagai null = baris user sudah dihapus di Server.
        ("deleted", json!({ "user": null })),
    ];

    for (label, payload) in cases {
        let conn = test_db(&format!("revalidate_{label}"));
        let user = seed_cached_admin_session(&conn);
        let state = crate::db::DbState(Mutex::new(conn));
        let auth = AuthState(Mutex::new(Some(user)));

        let error = revalidate_cached_user(&state, &auth, &payload).unwrap_err();
        assert!(
            matches!(
                error.code,
                ClientErrorCode::DeviceRejected | ClientErrorCode::TokenInvalid
            ),
            "{label}: kode tak terduga {:?}",
            error.code
        );
        assert!(
            auth.0.lock().unwrap().is_none(),
            "{label}: AuthState harus dibersihkan"
        );

        let conn = state.0.lock().unwrap();
        let (token, cached_json, expires) = session_columns(&conn);
        assert!(token.is_none(), "{label}: session_token harus dihapus");
        assert!(
            cached_json.is_none(),
            "{label}: cached_user_json harus dihapus"
        );
        assert!(
            expires.is_none(),
            "{label}: session_expires_at harus dihapus"
        );
    }
}

#[test]
fn catalog_sync_matching_identity_or_legacy_payload_keeps_session() {
    use crate::commands::lan_client_cmd::revalidate_cached_user;

    let conn = test_db("revalidate_ok");
    let user = seed_cached_admin_session(&conn);
    let state = crate::db::DbState(Mutex::new(conn));
    let auth = AuthState(Mutex::new(Some(user)));

    // Server lama tanpa field `user`: tidak ada yang perlu divalidasi.
    revalidate_cached_user(&state, &auth, &json!({ "produk": [] })).unwrap();
    // Identitas live cocok dengan cache.
    revalidate_cached_user(
        &state,
        &auth,
        &json!({ "user": { "id": 7, "username": "admin7", "role": "admin", "is_active": true } }),
    )
    .unwrap();

    let conn = state.0.lock().unwrap();
    let (token, cached_json, expires) = session_columns(&conn);
    assert_eq!(token.as_deref(), Some("tok-uji"));
    assert!(cached_json.is_some());
    assert!(expires.is_some());
    assert!(auth.0.lock().unwrap().is_some());
}

// --- R1: multi-endpoint normalization, probing cepat, dan failover ---

#[test]
fn normalize_endpoint_url_accepts_full_urls_and_bare_hosts() {
    assert_eq!(
        normalize_endpoint_url(" https://abc.trycloudflare.com/ ", None)
            .unwrap(),
        "https://abc.trycloudflare.com"
    );
    assert_eq!(
        normalize_endpoint_url("http://192.168.1.10:8080///", None)
            .unwrap(),
        "http://192.168.1.10:8080"
    );
    assert_eq!(
        normalize_endpoint_url("kasir.toko.id", Some(8443))
            .unwrap(),
        "http://kasir.toko.id:8443"
    );
    assert_eq!(
        normalize_endpoint_url("192.168.1.10", Some(8080))
            .unwrap(),
        "http://192.168.1.10:8080"
    );
    // URL lengkap tanpa port tidak boleh diberi default_port.
    assert_eq!(
        normalize_endpoint_url("https://kasir.toko.id", Some(8443))
            .unwrap(),
        "https://kasir.toko.id"
    );
}

#[test]
fn normalize_endpoint_url_rejects_invalid_input() {
    for raw in ["", "ftp://toko.id", "https://toko.id/api", "http://toko.id?x=1", "http://toko.id/#a", "http://to ko.id", "toko.id"] {
        assert!(
            normalize_endpoint_url(raw, if raw == "toko.id" { None } else { Some(8080) }).is_err(),
            "{raw} harus ditolak"
        );
    }
}

#[test]
fn http_to_ws_url_maps_scheme_and_adds_events_path() {
    assert_eq!(
        http_to_ws_url("http://192.168.1.5:8080").unwrap(),
        "ws://192.168.1.5:8080/ws/events"
    );
    assert_eq!(
        http_to_ws_url("https://toko.trycloudflare.com").unwrap(),
        "wss://toko.trycloudflare.com/ws/events"
    );
    assert!(http_to_ws_url("https://toko.id/path").is_err());
}

#[test]
fn is_local_lan_endpoint_prefers_only_http_private_hosts() {
    assert!(is_local_lan_endpoint("http://192.168.1.10:8080"));
    assert!(is_local_lan_endpoint("http://10.0.0.5"));
    assert!(is_local_lan_endpoint("http://172.31.1.1"));
    assert!(is_local_lan_endpoint("http://100.64.0.1")); // Tailscale/CGNAT
    assert!(is_local_lan_endpoint("http://localhost:8080"));
    assert!(!is_local_lan_endpoint("https://192.168.1.10"));
    assert!(!is_local_lan_endpoint("http://8.8.8.8:8080"));
}

#[test]
fn dedupe_candidate_endpoints_merges_lan_https_dedupes_and_caps() {
    let endpoints = vec![
        "https://toko.trycloudflare.com".to_string(),
        "http://192.168.1.10:8080".to_string(),
        "https://toko.trycloudflare.com/".to_string(),
    ];
    let candidates = vec!["192.168.1.11".to_string(), "192.168.1.12".to_string()];
    let urls = dedupe_candidate_endpoints("192.168.1.10", 8080, &candidates, &endpoints, 6);
    assert_eq!(urls.len(), 4, "duplikat primary/endpoint dibuang");
    assert_eq!(urls[0], "http://192.168.1.10:8080");
    assert_eq!(urls[1], "http://192.168.1.11:8080");
    assert_eq!(urls[2], "http://192.168.1.12:8080");
    assert_eq!(urls[3], "https://toko.trycloudflare.com");

    // QR legacy tanpa `endpoints`: tetap menghasilkan kandidat LAN.
    let legacy = dedupe_candidate_endpoints("192.168.1.10", 8080, &candidates, &[], 6);
    assert_eq!(legacy.len(), 3);
    assert_eq!(legacy[0], "http://192.168.1.10:8080");

    // Batas keras 6 endpoint.
    let many: Vec<String> = (1..=10)
        .map(|index| format!("http://192.168.2.{index}:8080"))
        .collect();
    assert_eq!(
        dedupe_candidate_endpoints("10.0.0.1", 8080, &many, &[], 99).len(),
        MAX_ENDPOINT_CANDIDATES
    );
}

#[test]
fn qr_payload_with_endpoints_is_backward_compatible() {
    let payload = r#"{
        "server_ip":"192.168.1.10","port":8080,"pairing_token":"pr_abc",
        "endpoints":["https://toko.trycloudflare.com"]
    }"#;
    let parsed: PairingQrPayload = serde_json::from_str(payload).unwrap();
    assert_eq!(parsed.endpoints.len(), 1);
    let legacy: PairingQrPayload =
        serde_json::from_str(r#"{"server_ip":"192.168.1.10","port":8080,"pairing_token":"pr_abc"}"#)
            .unwrap();
    assert!(legacy.endpoints.is_empty());
}

/// Jalankan server health tiruan di loopback; `hang = true` membiarkan koneksi
/// menggantung tanpa mengirim respons (untuk menguji short-circuit/timeout).
async fn spawn_mock_health(hang: bool) -> (String, tokio::task::JoinHandle<()>) {
    use tokio::io::AsyncWriteExt;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock health");
    let address = listener.local_addr().expect("local addr");
    let handle = tokio::spawn(async move {
        let Ok((mut stream, _)) = listener.accept().await else {
            return;
        };
        if hang {
            tokio::time::sleep(Duration::from_secs(7)).await;
            return;
        }
        let body = r#"{"status":"ok","app":"mikrokas","version":"4.1.0","store_name":"Toko Uji","server_id":"srv-uji","server_time":"2026-12-09T00:00:00Z"}"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = stream.write_all(response.as_bytes()).await;
    });
    (format!("http://{address}"), handle)
}

#[tokio::test]
async fn probe_endpoints_short_circuits_when_primary_is_healthy() {
    let (healthy, healthy_task) = spawn_mock_health(false).await;
    // Endpoint kedua menggantung; permenang indeks 0 harus meng-abort probe ini.
    let (hanging, hanging_task) = spawn_mock_health(true).await;
    let urls = vec![healthy.clone(), hanging];

    let started = Instant::now();
    let (winner, health) = probe_endpoints_and_select(&urls, Some("srv-uji"), false)
        .await
        .expect("health primer harus menang");
    let elapsed = started.elapsed();
    assert_eq!(winner, healthy);
    assert_eq!(health.store_name, "Toko Uji");
    assert!(
        elapsed < Duration::from_millis(1500),
        "tidak boleh menunggu hanging endpoint 15 detik: {elapsed:?}"
    );
    healthy_task.abort();
    hanging_task.abort();
}

#[tokio::test]
async fn probe_endpoints_falls_back_to_remote_after_lan_hangs() {
    let (lan_hanging, lan_task) = spawn_mock_health(true).await;
    // `0.0.0.0` bukan LAN menurut `is_local_lan_endpoint`, tetapi di Linux
    // tetap terhubung ke loopback — cukup untuk menguji jendela kasih remote.
    let (remote_reply, remote_task) = spawn_mock_health(false).await;
    let remote = remote_reply.replacen("127.0.0.1", "0.0.0.0", 1);
    let urls = vec![lan_hanging, remote.clone()];

    let started = Instant::now();
    let (winner, _) = probe_endpoints_and_select(&urls, Some("srv-uji"), false)
        .await
        .expect("remote harus menang setelah LAN gagal");
    assert_eq!(winner, remote);
    assert!(
        started.elapsed() < Duration::from_millis(2500),
        "remote harus dipilih setelah jendela kasih 1.2 detik, bukan 15 detik"
    );
    lan_task.abort();
    remote_task.abort();
}

#[test]
fn save_connection_with_endpoint_preserves_https_scheme() {
    let conn = test_db("connection_https");
    save_connection_with_endpoint(
        &conn,
        "https://kasir.toko.id:8443",
        "client_pc",
        "Toko Uji",
    )
    .unwrap();
    let snapshot = RuntimeSnapshot::read(&conn).unwrap();
    assert_eq!(snapshot.base_url().unwrap(), "https://kasir.toko.id:8443");
    assert_eq!(
        snapshot.ws_url().unwrap(),
        "wss://kasir.toko.id:8443/ws/events"
    );
    assert_eq!(snapshot.server_ip.as_deref(), Some("kasir.toko.id"));
    assert_eq!(snapshot.server_port, 8443);
    assert_eq!(
        snapshot.active_endpoint_url.as_deref(),
        Some("https://kasir.toko.id:8443")
    );
    assert_eq!(snapshot.all_endpoints()[0], "https://kasir.toko.id:8443");
}

#[test]
fn pairing_endpoints_persist_and_failover_updates_active() {
    let conn = test_db("multi_endpoint");
    let endpoints = vec![
        "http://192.168.1.10:8080".to_string(),
        "https://toko.trycloudflare.com".to_string(),
    ];
    save_pairing_with_endpoints(
        &conn,
        "https://toko.trycloudflare.com",
        &endpoints,
        "Toko Uji",
        "secret-tidak-dicetak",
    )
    .unwrap();

    let snapshot = RuntimeSnapshot::read(&conn).unwrap();
    assert_eq!(
        snapshot.base_url().unwrap(),
        "https://toko.trycloudflare.com"
    );
    assert_eq!(snapshot.ws_url().unwrap(), "wss://toko.trycloudflare.com/ws/events");
    // Fallback legacy `http://{server_ip}:{server_port}` ikut masuk daftar.
    assert_eq!(snapshot.all_endpoints().len(), 3);
    assert_eq!(
        snapshot.all_endpoints()[2],
        "http://toko.trycloudflare.com:443"
    );
    assert_eq!(snapshot.server_ip.as_deref(), Some("toko.trycloudflare.com"));
    assert_eq!(snapshot.server_port, 443);

    update_active_endpoint(&conn, "http://192.168.1.10:8080").unwrap();
    let updated = RuntimeSnapshot::read(&conn).unwrap();
    assert_eq!(updated.active_endpoint_url.as_deref(), Some("http://192.168.1.10:8080"));
    assert_eq!(updated.base_url().unwrap(), "http://192.168.1.10:8080");
    assert_eq!(updated.all_endpoints()[0], "http://192.168.1.10:8080");
    assert_eq!(updated.server_port, 8080);
}

#[test]
fn pairing_saves_lan_tailscale_and_cloudflare_endpoints() {
    let conn = test_db("three_endpoints");
    let endpoints = dedupe_candidate_endpoints(
        "192.168.1.10",
        8080,
        &[],
        &[
            "http://100.64.0.5:8080".to_string(),
            "https://toko.trycloudflare.com".to_string(),
        ],
        MAX_ENDPOINT_CANDIDATES,
    );
    assert_eq!(endpoints.len(), 3);
    save_pairing_with_endpoints(
        &conn,
        &endpoints[0],
        &endpoints,
        "Toko Uji",
        "secret-tidak-dicetak",
    )
    .unwrap();

    let snapshot = RuntimeSnapshot::read(&conn).unwrap();
    for expected in [
        "http://192.168.1.10:8080",
        "http://100.64.0.5:8080",
        "https://toko.trycloudflare.com",
    ] {
        assert!(
            snapshot.server_endpoints.iter().any(|url| url == expected),
            "endpoint {expected} harus tersimpan di server_endpoints_json: {:?}",
            snapshot.server_endpoints
        );
    }
    assert_eq!(snapshot.server_endpoints.len(), 3);
    assert_eq!(
        snapshot.active_endpoint_url.as_deref(),
        Some(endpoints[0].as_str())
    );
}

// --- Slice 3: daftar harga publik tanpa token ---

/// Mock `GET /api/catalog/public`: tangkap request head dan balas JSON tetap.
async fn spawn_mock_public_catalog(
    body: &'static str,
    capture: std::sync::Arc<Mutex<String>>,
) -> (String, tokio::task::JoinHandle<()>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock catalog");
    let address = listener.local_addr().expect("local addr");
    let handle = tokio::spawn(async move {
        let Ok((mut stream, _)) = listener.accept().await else {
            return;
        };
        let mut buffer = [0u8; 2048];
        if let Ok(read) = stream.read(&mut buffer).await {
            if let Ok(mut guard) = capture.lock() {
                *guard = String::from_utf8_lossy(&buffer[..read]).to_string();
            }
        }
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = stream.write_all(response.as_bytes()).await;
    });
    (format!("http://{address}"), handle)
}

#[tokio::test]
async fn fetch_public_catalog_gets_price_list_without_bearer_token() {
    let capture = std::sync::Arc::new(Mutex::new(String::new()));
    let body = r#"{"synced_at":"2026-12-12T00:00:00Z","toko":{"nama_toko":"Toko Uji"},"produk":[{"id":1,"nama":"Kopi","sku":"K1","skus":["K1"],"satuan":"pcs","harga_jual":15000,"harga_diskon":0,"diskon_berlaku_sampai":null,"harga_efektif":15000}],"has_more":false}"#;
    let (url, handle) = spawn_mock_public_catalog(body, capture.clone()).await;

    let payload = fetch_public_catalog(&url).await.expect("payload publik");
    assert_eq!(payload["produk"][0]["nama"].as_str(), Some("Kopi"));
    assert_eq!(payload["has_more"].as_bool(), Some(false));

    let head = capture.lock().unwrap().clone();
    assert!(
        head.starts_with("GET /api/catalog/public"),
        "path salah: {head}"
    );
    assert!(
        !head.to_ascii_lowercase().contains("authorization"),
        "endpoint publik tidak boleh memakai Bearer token: {head}"
    );
    handle.abort();
}

#[tokio::test]
async fn fetch_public_catalog_reports_unreachable_host_for_fallback() {
    // Ambil port bebas lalu tutup listener agar koneksi ditolak.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind port bebas");
    let address = listener.local_addr().expect("local addr");
    drop(listener);

    let error = fetch_public_catalog(&format!("http://{address}"))
        .await
        .expect_err("host mati harus error");
    assert_eq!(error.status, None, "kegagalan transport untuk fallback cache");
}
