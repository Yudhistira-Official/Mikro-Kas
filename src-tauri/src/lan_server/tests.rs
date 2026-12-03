//! Unit test Wave 1 — 5 skenario wajib Fase 6.

use super::auth::{self, LoginRequest, PairingVerifyRequest};
use super::events::WsClientRegistry;
use rusqlite::{params, Connection};
use std::time::{SystemTime, UNIX_EPOCH};

fn test_db(label: &str) -> Connection {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "mikrokas_lan_test_{label}_{}_{stamp}",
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

fn seed_user(conn: &Connection, username: &str, password: &str, role: &str) -> i64 {
    let hash = bcrypt::hash(password, 4).expect("bcrypt");
    conn.execute(
        "INSERT INTO users (username, password_hash, nama_lengkap, role, is_active)
         VALUES (?1, ?2, ?3, ?4, 1)",
        params![username, hash, format!("Nama {username}"), role],
    )
    .expect("seed user");
    conn.last_insert_rowid()
}

fn seed_product(conn: &Connection, nama: &str, harga: i64, stok: i64, minimum: i64) -> i64 {
    conn.execute(
        "INSERT INTO produk (nama, satuan, harga_beli, harga_jual, stok, stok_minimum, is_active)
         VALUES (?1, 'pcs', 500, ?2, ?3, ?4, 1)",
        params![nama, harga, stok, minimum],
    )
    .expect("seed produk");
    conn.last_insert_rowid()
}

fn login_req(username: &str, password: &str, device_id: &str, secret: Option<&str>) -> LoginRequest {
    LoginRequest {
        username: username.into(),
        password: password.into(),
        device_id: device_id.into(),
        device_name: "HP Admin".into(),
        device_type: "client_mobile".into(),
        device_secret: secret.map(str::to_string),
    }
}

/// Wrapper test: semua panggilan memakai IP klien tetap.
fn verify_pairing(
    conn: &Connection,
    req: &PairingVerifyRequest,
) -> Result<auth::PairingVerifyResponse, super::ApiError> {
    auth::verify_pairing(conn, req, Some("192.168.1.10"))
}

fn login_lan(
    conn: &Connection,
    req: &LoginRequest,
) -> Result<auth::LoginResponse, super::ApiError> {
    auth::login_lan(conn, req, Some("192.168.1.10"))
}

#[test]
fn metode_bayar_is_normalized_and_unknown_is_bad_request() {
    assert_eq!(auth::normalize_metode_bayar("TUNAI").unwrap(), "tunai");
    assert_eq!(auth::normalize_metode_bayar("  Qris ").unwrap(), "qris");
    let error = auth::normalize_metode_bayar("kredit").unwrap_err();
    assert_eq!(error.status, 400);
}

#[test]
fn pairing_token_is_single_use_expires_and_new_qr_invalidates_old() {
    let conn = test_db("pairing");
    let device_id = "hp-admin-1";

    // Token valid -> pairing sukses sekali pakai.
    let (token, _expires) = auth::create_pairing_token(&conn, None, 300).unwrap();
    let first = verify_pairing(
        &conn,
        &PairingVerifyRequest {
            pairing_token: token.clone(),
            device_id: device_id.into(),
            device_name: "HP Admin".into(),
        },
    )
    .unwrap();
    assert!(first.paired);
    assert!(first.device_secret.starts_with("ds_"));

    let second = verify_pairing(
        &conn,
        &PairingVerifyRequest {
            pairing_token: token,
            device_id: device_id.into(),
            device_name: "HP Admin".into(),
        },
    )
    .unwrap_err();
    assert_eq!(second.status, 400, "token harus single-use");

    // TTL: token kedaluwarsa ditolak.
    let expired_token = auth::random_token("pr_", 16);
    conn.execute(
        "INSERT INTO lan_pairing_tokens (token_hash, expires_at)
         VALUES (?1, datetime('now','-1 minute'))",
        params![auth::sha256_hex(&expired_token)],
    )
    .unwrap();
    let expired = verify_pairing(
        &conn,
        &PairingVerifyRequest {
            pairing_token: expired_token,
            device_id: "hp-lain".into(),
            device_name: "HP Lain".into(),
        },
    )
    .unwrap_err();
    assert_eq!(expired.status, 400);

    // QR baru menginvalidasi token aktif lama.
    let (old_token, _) = auth::create_pairing_token(&conn, None, 300).unwrap();
    let (_new_token, _) = auth::create_pairing_token(&conn, None, 300).unwrap();
    let invalidated = verify_pairing(
        &conn,
        &PairingVerifyRequest {
            pairing_token: old_token,
            device_id: "hp-lama".into(),
            device_name: "HP Lama".into(),
        },
    )
    .unwrap_err();
    assert_eq!(invalidated.status, 400);
}

#[test]
fn client_mobile_login_forbidden_when_unpaired_wrong_secret_revoked_or_wrong_role() {
    let conn = test_db("login403");
    seed_user(&conn, "admin1", "rahasia123", "admin");
    seed_user(&conn, "kasir1", "rahasia123", "kasir");

    // Belum paired.
    let unpaired = login_lan(
        &conn,
        &login_req("admin1", "rahasia123", "hp-x", Some("ds_salah")),
    )
    .unwrap_err();
    assert_eq!(unpaired.status, 403);

    let secret = "ds_benar";
    conn.execute(
        "INSERT INTO lan_paired_devices
             (device_id, device_name, device_type, device_secret_hash)
         VALUES ('hp-1', 'HP Admin', 'client_mobile', ?1)",
        params![auth::sha256_hex(secret)],
    )
    .unwrap();

    // device_secret salah.
    let wrong = login_lan(
        &conn,
        &login_req("admin1", "rahasia123", "hp-1", Some("ds_salah")),
    )
    .unwrap_err();
    assert_eq!(wrong.status, 403);

    // Perangkat dicabut.
    conn.execute(
        "UPDATE lan_paired_devices SET revoked_at = datetime('now') WHERE device_id = 'hp-1'",
        [],
    )
    .unwrap();
    let revoked = login_lan(
        &conn,
        &login_req("admin1", "rahasia123", "hp-1", Some(secret)),
    )
    .unwrap_err();
    assert_eq!(revoked.status, 403);

    // Role kasir ditolak walau pairing valid.
    conn.execute(
        "UPDATE lan_paired_devices SET revoked_at = NULL WHERE device_id = 'hp-1'",
        [],
    )
    .unwrap();
    let kasir = login_lan(
        &conn,
        &login_req("kasir1", "rahasia123", "hp-1", Some(secret)),
    )
    .unwrap_err();
    assert_eq!(kasir.status, 403);

    // Admin + secret benar -> sesi terbit.
    let ok = login_lan(
        &conn,
        &login_req("admin1", "rahasia123", "hp-1", Some(secret)),
    )
    .unwrap();
    assert!(ok.token.starts_with("mk_"));
}

#[test]
fn revoke_device_cascades_to_sessions_and_ws_registry() {
    let conn = test_db("revoke");
    let user_id = seed_user(&conn, "admin1", "rahasia123", "admin");
    conn.execute(
        "INSERT INTO lan_paired_devices
             (device_id, device_name, device_type, device_secret_hash)
         VALUES ('hp-1', 'HP Admin', 'client_mobile', 'hash')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO lan_sessions
             (token_hash, user_id, device_id, device_type, role, expires_at)
         VALUES ('tok', ?1, 'hp-1', 'client_mobile', 'admin', datetime('now','+1 day'))",
        params![user_id],
    )
    .unwrap();

    let registry = WsClientRegistry::default();
    let (kill_tx, mut kill_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
    registry.register("hp-1", kill_tx);
    assert_eq!(registry.connected_count(), 1);

    let mut conn = conn;
    auth::revoke_device_records(&mut conn, "hp-1").unwrap();
    registry.disconnect("hp-1");

    let device_revoked: Option<String> = conn
        .query_row(
            "SELECT revoked_at FROM lan_paired_devices WHERE device_id = 'hp-1'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(device_revoked.is_some());
    let session_revoked: Option<String> = conn
        .query_row(
            "SELECT revoked_at FROM lan_sessions WHERE token_hash = 'tok'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(session_revoked.is_some());
    assert_eq!(registry.connected_count(), 0);
    assert!(kill_rx.try_recv().is_ok(), "sinyal disconnect WS harus terkirim");
}

#[test]
fn lan_sale_is_idempotent_allows_negative_stock_but_local_path_stays_strict() {
    use crate::commands::transaksi_cmd::{create_sale_transaction, SaleOptions};
    use crate::models::transaksi::ItemInput;

    let conn = test_db("sale");
    let user_id = seed_user(&conn, "kasir1", "rahasia123", "kasir");
    let produk_id = seed_product(&conn, "Kopi", 10_000, 5, 2);
    let ketat_id = seed_product(&conn, "Teh", 5_000, 1, 0);
    let mut conn = conn;

    let items = vec![ItemInput {
        produk_id,
        qty: 10,
        satuan_pilihan: None,
        harga_beli: None,
    }];
    let opts = SaleOptions {
        require_stock: false,
        client_tx_uuid: Some("tx-uuid-001"),
        source_device_id: Some("pc-kasir-01"),
    };
    let first = create_sale_transaction(
        &mut conn,
        &items,
        "tunai",
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        Some(user_id),
        opts,
    )
    .unwrap();
    assert!(!first.already_synced);
    assert!(first.stock_warning, "stok turun di bawah minimum -> warning");

    let stok: i64 = conn
        .query_row("SELECT stok FROM produk WHERE id = ?1", params![produk_id], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(stok, -5, "jalur LAN boleh stok negatif sementara");

    // Idempotency: UUID sama tidak membuat transaksi kedua.
    let again = create_sale_transaction(
        &mut conn,
        &items,
        "tunai",
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        Some(user_id),
        opts,
    )
    .unwrap();
    assert!(again.already_synced);
    assert_eq!(again.transaksi_id, first.transaksi_id);
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM transaksi WHERE client_tx_uuid = 'tx-uuid-001'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 1);

    // Jalur lokal tetap ketat: stok tidak cukup ditolak.
    let strict_items = vec![ItemInput {
        produk_id: ketat_id,
        qty: 5,
        satuan_pilihan: None,
        harga_beli: None,
    }];
    let strict = create_sale_transaction(
        &mut conn,
        &strict_items,
        "tunai",
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        Some(user_id),
        SaleOptions {
            require_stock: true,
            ..SaleOptions::default()
        },
    )
    .unwrap_err();
    assert!(strict.to_string().contains("tidak cukup"));
    let stok_ketat: i64 = conn
        .query_row("SELECT stok FROM produk WHERE id = ?1", params![ketat_id], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(stok_ketat, 1);
}

#[test]
fn sale_error_maps_validation_to_400_and_internal_to_500() {
    use crate::commands::transaksi_cmd::SaleError;

    let bad: super::ApiError = SaleError::BadRequest("validasi gagal".into()).into();
    let internal: super::ApiError = SaleError::Internal("db rusak".into()).into();
    assert_eq!(bad.status, 400);
    assert_eq!(internal.status, 500);
}

#[test]
fn lan_stock_warning_false_at_zero_true_when_negative() {
    use crate::commands::transaksi_cmd::{create_sale_transaction, SaleOptions};
    use crate::models::transaksi::ItemInput;

    let mut conn = test_db("stockwarn");
    let user_id = seed_user(&conn, "kasirw", "rahasia123", "kasir");

    let exact_id = seed_product(&conn, "Pas", 1_000, 2, 1);
    let exact = create_sale_transaction(
        &mut conn,
        &[ItemInput {
            produk_id: exact_id,
            qty: 2,
            satuan_pilihan: None,
            harga_beli: None,
        }],
        "tunai",
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        Some(user_id),
        SaleOptions {
            require_stock: false,
            ..SaleOptions::default()
        },
    )
    .unwrap();
    assert!(!exact.stock_warning, "stok tepat 0 bukan warning");

    let negative_id = seed_product(&conn, "Min", 1_000, 2, 1);
    let negative = create_sale_transaction(
        &mut conn,
        &[ItemInput {
            produk_id: negative_id,
            qty: 3,
            satuan_pilihan: None,
            harga_beli: None,
        }],
        "tunai",
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        Some(user_id),
        SaleOptions {
            require_stock: false,
            ..SaleOptions::default()
        },
    )
    .unwrap();
    assert!(negative.stock_warning, "stok negatif wajib warning");
}

#[test]
fn catalog_since_filters_products_and_rejects_invalid_format() {
    let conn = test_db("catalogsince");
    let old = seed_product(&conn, "Produk Lama", 1_000, 5, 1);
    let new = seed_product(&conn, "Produk Baru", 2_000, 5, 1);
    conn.execute(
        "UPDATE produk SET updated_at = '2024-01-01 00:00:00' WHERE id = ?1",
        params![old],
    )
    .unwrap();
    conn.execute(
        "UPDATE produk SET updated_at = '2026-12-01 00:00:00' WHERE id = ?1",
        params![new],
    )
    .unwrap();

    let all = super::routes::produk_payload(&conn, None).unwrap();
    let all_ids: Vec<i64> = all
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_i64().unwrap())
        .collect();
    assert!(all_ids.contains(&old) && all_ids.contains(&new));

    let since = super::routes::parse_since(Some("2026-01-01T00:00:00Z")).unwrap();
    let filtered = super::routes::produk_payload(&conn, since.as_deref()).unwrap();
    let filtered_ids: Vec<i64> = filtered
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_i64().unwrap())
        .collect();
    assert!(filtered_ids.contains(&new), "produk baru wajib ikut");
    assert!(!filtered_ids.contains(&old), "produk lama wajib tersaring");

    let sqlite_format = super::routes::parse_since(Some("2026-01-01 00:00:00")).unwrap();
    assert_eq!(sqlite_format.as_deref(), Some("2026-01-01 00:00:00"));
    assert_eq!(
        super::routes::parse_since(Some("   ")).unwrap(),
        None,
        "since kosong = snapshot penuh"
    );

    let error = super::routes::parse_since(Some("bukan-tanggal")).unwrap_err();
    assert_eq!(error.status, 400, "format since invalid wajib 400");
}
