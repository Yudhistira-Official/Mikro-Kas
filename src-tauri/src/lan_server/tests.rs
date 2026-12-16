//! Unit test Wave 1 — 5 skenario wajib Fase 6.

use super::auth::{self, LoginRequest, PairingVerifyRequest};
use super::events::WsClientRegistry;
use super::{
    rank_interfaces, select_candidate_ips, validate_server_start_preconditions,
    InboundAttemptTracker, LastLanError,
};
use crate::lan_types::{NetworkInterface, TunnelStatusView};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use rusqlite::{params, Connection};
use std::net::IpAddr;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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
    // Mayoritas test memodelkan Server yang sudah melewati wizard; test gerbang setup
    // awal menurunkan flag ini kembali ke 0 secara eksplisit.
    conn.execute(
        "UPDATE app_runtime_config SET setup_completed = 1 WHERE id = 1",
        [],
    )
    .expect("seed setup_completed");
    conn
}

/// Set mode + status wizard pada baris runtime config tunggal.
fn set_runtime(conn: &Connection, mode: &str, setup_completed: i64) {
    conn.execute(
        "UPDATE app_runtime_config SET mode = ?1, setup_completed = ?2 WHERE id = 1",
        params![mode, setup_completed],
    )
    .expect("update app_runtime_config");
}

/// Ganti akun `admin` dengan hash password tertentu (dan status aktifnya).
fn set_admin(conn: &Connection, password: &str, is_active: i64) {
    conn.execute("DELETE FROM users WHERE username = 'admin'", [])
        .expect("hapus admin lama");
    let hash = bcrypt::hash(password, 4).expect("bcrypt admin");
    conn.execute(
        "INSERT INTO users (username, password_hash, nama_lengkap, role, is_active)
         VALUES ('admin', ?1, 'Admin', 'admin', ?2)",
        params![hash, is_active],
    )
    .expect("seed admin");
}

/// Peringkatkan fixture adapter lewat jalur pure tanpa menyentuh OS.
fn interfaces(entries: &[(&str, &str)]) -> Vec<NetworkInterface> {
    let raw: Vec<(String, IpAddr)> = entries
        .iter()
        .map(|(name, ip)| (name.to_string(), ip.parse().expect("IP fixture valid")))
        .collect();
    rank_interfaces(raw, None)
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

// --- Slice 1: peringkat antarmuka, packing kandidat, tracker inbound, preconditions ---

#[test]
fn rank_interfaces_promotes_default_route_physical_and_orders_virtual_last() {
    let raw: Vec<(String, IpAddr)> = vec![
        ("MuMuVMM".to_string(), "192.168.56.1".parse().unwrap()),
        ("vEthernet (WSL)".to_string(), "172.20.0.1".parse().unwrap()),
        ("Hyper-V".to_string(), "172.17.0.1".parse().unwrap()),
        ("WireGuard".to_string(), "10.8.0.2".parse().unwrap()),
        ("Ethernet".to_string(), "192.168.1.10".parse().unwrap()),
        ("Wi-Fi".to_string(), "192.168.1.20".parse().unwrap()),
        ("Loopback".to_string(), "127.0.0.1".parse().unwrap()),
        ("LinkLocal".to_string(), "169.254.10.10".parse().unwrap()),
        ("IPv6".to_string(), "fe80::1".parse().unwrap()),
    ];
    let ranked = rank_interfaces(raw, Some("192.168.1.20".parse().unwrap()));

    // Klasifikasi hanya mengurutkan: semua adapter IPv4 valid tetap disertakan.
    assert_eq!(ranked.len(), 6, "loopback/link-local/IPv6 dibuang, virtual tetap ikut");
    assert_eq!(ranked[0].name, "Wi-Fi", "default route menang");
    assert!(ranked[0].is_primary && !ranked[0].is_virtual);
    assert_eq!(ranked[1].name, "Ethernet", "fisik lain menyusul");
    assert!(!ranked[1].is_primary);
    let virtual_names: Vec<&str> = ranked[2..].iter().map(|i| i.name.as_str()).collect();
    assert_eq!(
        virtual_names,
        vec!["Hyper-V", "MuMuVMM", "vEthernet (WSL)", "WireGuard"],
        "virtual/VPN di belakang dengan urutan deterministik"
    );
    assert!(ranked[2..].iter().all(|i| i.is_virtual));
    assert_eq!(
        ranked.iter().filter(|i| i.is_primary).count(),
        1,
        "hanya index 0 yang primary"
    );
}

#[test]
fn rank_interfaces_virtual_only_fallback_keeps_virtual_flag() {
    let raw: Vec<(String, IpAddr)> = vec![
        ("MuMuVMM".to_string(), "192.168.56.1".parse().unwrap()),
        ("vEthernet (WSL)".to_string(), "172.20.0.1".parse().unwrap()),
    ];
    let ranked = rank_interfaces(raw, None);
    assert_eq!(ranked.len(), 2);
    assert!(
        ranked[0].is_primary && ranked[0].is_virtual,
        "fallback virtual-only tetap menandai is_virtual = true"
    );
    assert!(ranked.iter().all(|i| i.is_virtual));
}

#[test]
fn rank_interfaces_deduplicates_ip_preferring_physical_name() {
    let raw: Vec<(String, IpAddr)> = vec![
        ("MuMuVMM".to_string(), "192.168.1.50".parse().unwrap()),
        ("Ethernet".to_string(), "192.168.1.50".parse().unwrap()),
    ];
    let ranked = rank_interfaces(raw, None);
    assert_eq!(ranked.len(), 1, "IP duplikat digabung");
    assert_eq!(ranked[0].name, "Ethernet", "nama fisik dipertahankan");
    assert!(!ranked[0].is_virtual && ranked[0].is_primary);
}

#[test]
fn rank_interfaces_classifies_known_virtual_subnets_and_name_hints() {
    let raw: Vec<(String, IpAddr)> = vec![
        ("Adapter A".to_string(), "172.17.0.5".parse().unwrap()),
        ("Adapter B".to_string(), "192.168.56.7".parse().unwrap()),
        ("Ethernet 2".to_string(), "192.168.1.10".parse().unwrap()),
    ];
    let ranked = rank_interfaces(raw, None);
    assert_eq!(ranked[0].name, "Ethernet 2");
    assert!(!ranked[0].is_virtual);
    assert!(
        ranked[1..].iter().all(|i| i.is_virtual),
        "subnet Docker 172.17.x dan VirtualBox 192.168.56.x dianggap virtual"
    );
}

#[test]
fn select_candidate_ips_packs_physical_first_then_virtual_up_to_cap() {
    let ranked = interfaces(&[
        ("Wi-Fi", "192.168.1.20"),
        ("Ethernet", "192.168.1.10"),
        ("MuMuVMM", "192.168.56.1"),
        ("vEthernet (WSL)", "172.20.0.1"),
        ("Hyper-V", "172.17.0.1"),
        ("WireGuard", "10.8.0.2"),
    ]);
    let ips = select_candidate_ips(&ranked, None, 4);
    assert_eq!(ips.len(), 4, "dibatasi max_count");
    // Tanpa default route, urutan fisik deterministik menurut nama: Ethernet lalu Wi-Fi.
    assert_eq!(ips[0], "192.168.1.10");
    assert_eq!(ips[1], "192.168.1.20");
    assert!(
        ips[2..]
            .iter()
            .all(|ip| ranked.iter().any(|i| &i.ip == ip && i.is_virtual)),
        "slot sisa diisi virtual, bukan menggusur fisik"
    );
}

#[test]
fn select_candidate_ips_reserves_slot_for_tailscale_with_many_physical() {
    let ranked = interfaces(&[
        ("Wi-Fi", "192.168.1.20"),
        ("Ethernet", "192.168.1.10"),
        ("Ethernet 2", "10.0.0.5"),
        ("Tailscale", "100.64.1.2"),
    ]);
    let ips = select_candidate_ips(&ranked, None, 3);
    assert_eq!(ips.len(), 3, "dibatasi max_count");
    assert_eq!(ips[0], "192.168.1.10");
    assert!(
        ips.iter().any(|ip| ip == "100.64.1.2"),
        "satu slot disisihkan untuk Tailscale: {ips:?}"
    );
    let physical_count = ips
        .iter()
        .filter(|ip| ranked.iter().any(|i| &i.ip == *ip && !i.is_virtual))
        .count();
    assert!(
        physical_count >= 2,
        "fisik tetap mendapat slot selain Tailscale: {ips:?}"
    );
}

#[test]
fn qr_endpoints_include_lan_tailscale_and_remote() {
    let ranked = interfaces(&[
        ("Wi-Fi", "192.168.1.20"),
        ("Ethernet", "192.168.1.10"),
        ("Ethernet 2", "10.0.0.5"),
        ("Tailscale", "100.64.1.2"),
    ]);
    let candidates = select_candidate_ips(&ranked, Some("192.168.1.10"), 3);
    let endpoints = crate::commands::lan_server_cmd::build_qr_endpoints(
        &candidates,
        8080,
        Some("https://toko.trycloudflare.com"),
    );
    assert!(
        endpoints.iter().any(|e| e == "http://192.168.1.10:8080"),
        "harus memuat IP LAN fisik: {endpoints:?}"
    );
    assert!(
        endpoints.iter().any(|e| e == "http://100.64.1.2:8080"),
        "harus memuat IP Tailscale: {endpoints:?}"
    );
    assert_eq!(
        endpoints.last().map(String::as_str),
        Some("https://toko.trycloudflare.com"),
        "URL remote harus ditambahkan di akhir"
    );
    assert!(endpoints.len() <= crate::lan_client::MAX_ENDPOINT_CANDIDATES);
}

#[test]
fn select_candidate_ips_puts_explicit_selection_first_and_keeps_cap() {
    let ranked = interfaces(&[
        ("Wi-Fi", "192.168.1.20"),
        ("Ethernet", "192.168.1.10"),
        ("MuMuVMM", "192.168.56.1"),
    ]);
    let ips = select_candidate_ips(&ranked, Some(" 192.168.1.10 "), 2);
    assert_eq!(
        ips,
        vec!["192.168.1.10".to_string(), "192.168.1.20".to_string()],
        "pilihan eksplisit di depan lalu fisik lain"
    );
    assert!(select_candidate_ips(&ranked, None, 0).is_empty());
}

#[test]
fn inbound_attempt_tracker_caps_recent_dedupes_and_counts_distinct_ips() {
    let tracker = InboundAttemptTracker::new();
    let base = Instant::now();
    tracker.record_inbound_attempt_at("192.168.1.20", "health", base);
    // Retry < 1 detik dari IP yang sama tidak boleh menggelembungkan hitungan.
    tracker.record_inbound_attempt_at("192.168.1.20", "health", base + Duration::from_millis(500));
    let deduped = tracker.inbound_attempts_summary();
    assert_eq!(deduped.recent.len(), 1);
    assert_eq!(deduped.attempts_since_qr_generated, 1);
    assert_eq!(deduped.distinct_ips_since_qr, 1);

    for i in 0..12 {
        let ip = format!("10.0.0.{i}");
        tracker.record_inbound_attempt_at(&ip, "health", base + Duration::from_secs(2 + i * 2));
    }
    let summary = tracker.inbound_attempts_summary();
    assert_eq!(summary.recent.len(), 10, "ring buffer dibatasi 10 entri");
    assert_eq!(summary.recent[0].ip, "10.0.0.11", "terbaru lebih dulu");
    assert_eq!(summary.attempts_since_qr_generated, 13);
    assert_eq!(summary.distinct_ips_since_qr, 13);

    tracker.reset_inbound_attempts();
    let reset = tracker.inbound_attempts_summary();
    assert_eq!(reset.recent.len(), 0);
    assert_eq!(reset.distinct_ips_since_qr, 0);
    assert_eq!(reset.attempts_since_qr_generated, 0);
}

#[test]
fn last_lan_error_slot_sets_and_clears() {
    let slot = LastLanError::default();
    assert_eq!(slot.get(), None);
    slot.set(Some("port 8080 dipakai".to_string()));
    assert_eq!(slot.get().as_deref(), Some("port 8080 dipakai"));
    slot.set(None);
    assert_eq!(slot.get(), None);
}

#[test]
fn validate_server_start_preconditions_rejects_wrong_mode_or_incomplete_setup() {
    let conn = test_db("precondmode");

    set_runtime(&conn, "standalone", 1);
    set_admin(&conn, "rahasia123", 1);
    let wrong_mode = validate_server_start_preconditions(&conn).unwrap_err();
    assert!(wrong_mode.contains("server"), "pesan harus menyebut mode server: {wrong_mode}");

    set_runtime(&conn, "server", 0);
    let incomplete = validate_server_start_preconditions(&conn).unwrap_err();
    assert!(
        incomplete.contains("Pengaturan awal"),
        "pesan harus menyebut pengaturan awal: {incomplete}"
    );
}

#[test]
fn validate_server_start_preconditions_rejects_default_or_missing_admin_password() {
    let conn = test_db("precondadmin");
    set_runtime(&conn, "server", 1);

    set_admin(&conn, "admin", 1);
    let default_pw = validate_server_start_preconditions(&conn).unwrap_err();
    assert!(
        default_pw.contains("default"),
        "password default admin/admin wajib ditolak: {default_pw}"
    );

    set_admin(&conn, "rahasia123", 0);
    let inactive = validate_server_start_preconditions(&conn).unwrap_err();
    assert!(inactive.contains("tidak aktif"), "admin nonaktif ditolak: {inactive}");

    conn.execute("DELETE FROM users WHERE username = 'admin'", []).unwrap();
    let missing = validate_server_start_preconditions(&conn).unwrap_err();
    assert!(missing.contains("admin"), "admin hilang ditolak: {missing}");
}

#[test]
fn validate_server_start_preconditions_accepts_configured_server_with_strong_password() {
    let conn = test_db("precondok");
    set_runtime(&conn, "server", 1);
    set_admin(&conn, "rahasia123", 1);
    assert_eq!(validate_server_start_preconditions(&conn), Ok(()));
}

// --- Slice 1: route gates, error body, dan health payload ---

#[test]
fn pairing_verify_returns_503_when_setup_incomplete() {
    let conn = test_db("pair503");
    set_runtime(&conn, "server", 0);
    let (token, _expires) = auth::create_pairing_token(&conn, None, 300).unwrap();
    let error = super::routes::verify_pairing_gated(
        &conn,
        &PairingVerifyRequest {
            pairing_token: token,
            device_id: "hp-1".into(),
            device_name: "HP Admin".into(),
        },
        Some("192.168.1.10"),
    )
    .unwrap_err();
    assert_eq!(error.status, 503, "setup belum selesai wajib HTTP 503");
    assert!(error.message.contains("pengaturan awal"));
}

#[tokio::test]
async fn too_many_requests_carries_retry_after_seconds_in_json_body() {
    let response =
        super::ApiError::too_many_requests_with_retry("Terlalu banyak percobaan", 42)
            .into_response();
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["retry_after_seconds"], 42);
    assert_eq!(body["error"], "Terlalu banyak percobaan");

    // Tanpa retry, field tidak boleh muncul (backward-compatible).
    let plain = super::ApiError::too_many_requests("tanpa retry").into_response();
    let bytes = axum::body::to_bytes(plain.into_body(), usize::MAX)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert!(body.get("retry_after_seconds").is_none());
}

#[test]
fn health_payload_exposes_server_id_without_network_or_inbound_details() {
    let conn = test_db("health");
    conn.execute(
        "UPDATE app_runtime_config SET server_instance_id = 'srv-abc' WHERE id = 1",
        [],
    )
    .unwrap();
    let payload = super::routes::health_payload(&conn).unwrap();
    assert_eq!(payload["status"], "ok");
    assert_eq!(payload["store_name"], "Toko Uji");
    assert_eq!(payload["server_id"], "srv-abc");
    for forbidden in [
        "interfaces",
        "candidate_ips",
        "local_ips",
        "inbound",
        "recent",
        "distinct_ips_since_qr",
    ] {
        assert!(
            payload.get(forbidden).is_none(),
            "/api/health tidak boleh mengekspos {forbidden}"
        );
    }
}

// --- Slice 1: rate limiter dan gerbang login LAN ---

#[test]
fn rate_limiter_reports_retry_after_from_oldest_failure_in_window() {
    let limiter = auth::RateLimiter::new();
    let base = Instant::now();
    for _ in 0..10 {
        limiter.record_failure_at("10.0.0.1", base);
    }
    assert!(limiter.allow_at("10.0.0.1", base).is_err(), "batas 10 tercapai");
    assert_eq!(
        limiter.allow_at("10.0.0.1", base + Duration::from_secs(100)).unwrap_err(),
        200,
        "retry = 300 - umur kegagalan tertua"
    );
    assert_eq!(
        limiter.allow_at("10.0.0.1", base + Duration::from_secs(299)).unwrap_err(),
        1,
        "retry minimal 1 detik"
    );
    assert!(
        limiter.allow_at("10.0.0.1", base + Duration::from_secs(301)).is_ok(),
        "entri di luar jendela 300s dipangkas"
    );
    assert!(limiter.allow("10.0.0.2").is_ok(), "IP lain tidak terpengaruh");
}

#[test]
fn login_lan_rejects_generic_401_when_setup_incomplete_or_default_password() {
    let conn = test_db("loginguard");
    set_admin(&conn, "admin", 1);
    seed_user(&conn, "admin1", "rahasia123", "admin");
    conn.execute(
        "INSERT INTO lan_paired_devices
             (device_id, device_name, device_type, device_secret_hash)
         VALUES ('hp-1', 'HP Admin', 'client_mobile', ?1)",
        params![auth::sha256_hex("ds_benar")],
    )
    .unwrap();

    // Wizard belum selesai: kredensial benar pun harus 401 generik.
    set_runtime(&conn, "server", 0);
    let incomplete = login_lan(
        &conn,
        &login_req("admin1", "rahasia123", "hp-1", Some("ds_benar")),
    )
    .unwrap_err();
    assert_eq!(incomplete.status, 401);
    assert_eq!(incomplete.message, "Username atau password salah");

    // Password default admin/admin tidak boleh lolos lewat LAN HTTP.
    set_runtime(&conn, "server", 1);
    let default_pw = login_lan(&conn, &login_req("admin", "admin", "hp-1", Some("ds_benar")))
        .unwrap_err();
    assert_eq!(default_pw.status, 401);
    assert_eq!(default_pw.message, "Username atau password salah");
}

// --- Slice 2: identitas live user pada payload katalog untuk revalidasi Client PC ---

#[test]
fn catalog_user_payload_exposes_live_identity_and_null_when_deleted() {
    let conn = test_db("catalog_user");
    let user_id = seed_user(&conn, "kasir_catalog", "rahasia", "kasir");

    let payload = super::routes::catalog_user_payload(&conn, user_id).unwrap();
    assert_eq!(payload["id"], user_id);
    assert_eq!(payload["username"], "kasir_catalog");
    assert_eq!(payload["role"], "kasir");
    assert_eq!(payload["is_active"], true);

    // Role berubah di Server tetap terbaca apa adanya (klien yang memutuskan fail closed).
    conn.execute(
        "UPDATE users SET role = 'supervisor', is_active = 0 WHERE id = ?1",
        params![user_id],
    )
    .unwrap();
    let payload = super::routes::catalog_user_payload(&conn, user_id).unwrap();
    assert_eq!(payload["role"], "supervisor");
    assert_eq!(payload["is_active"], false);

    conn.execute("DELETE FROM users WHERE id = ?1", params![user_id])
        .unwrap();
    let payload = super::routes::catalog_user_payload(&conn, user_id).unwrap();
    assert!(payload.is_null(), "user dihapus harus menghasilkan null");
}

// --- Task R2: Cloudflare Tunnel & multi-endpoint QR ---

#[test]
fn extract_trycloudflare_url_parses_stderr_table_and_ignores_noise() {
    let line = "|  https://toko-kasir-abc.trycloudflare.com  |";
    assert_eq!(
        super::tunnel::extract_trycloudflare_url(line),
        Some("https://toko-kasir-abc.trycloudflare.com".to_string())
    );
    assert_eq!(
        super::tunnel::extract_trycloudflare_url("https://foo.trycloudflare.com,"),
        Some("https://foo.trycloudflare.com".to_string()),
        "tanda baca di ujung dibuang"
    );
    for invalid in [
        "https://kasir.toko.id",
        "https://.trycloudflare.com",
        "https://bad_domain.trycloudflare.com",
        "https://foo.trycloudflare.com.evil.id",
    ] {
        assert_eq!(
            super::tunnel::extract_trycloudflare_url(invalid),
            None,
            "{invalid} harus diabaikan"
        );
    }
}

#[test]
fn validate_remote_url_accepts_origins_and_rejects_unsafe_forms() {
    assert_eq!(
        super::tunnel::validate_remote_url("https://kasir.example.com/"),
        Ok("https://kasir.example.com".to_string())
    );
    assert_eq!(
        super::tunnel::validate_remote_url("http://10.0.0.5:8080/"),
        Ok("http://10.0.0.5:8080".to_string())
    );
    for bad in [
        "https://kasir.example.com/path",
        "https://kasir.example.com?x=1",
        "https://kasir.example.com#frag",
        "javascript:alert(1)",
        "ftp://kasir.example.com",
        " https://kasir.example.com",
        "https://ka sir.example.com",
        "https://",
        "",
    ] {
        assert!(super::tunnel::validate_remote_url(bad).is_err(), "{bad} harus ditolak");
    }
}

#[test]
fn build_qr_endpoints_puts_lan_first_appends_remote_and_dedupes() {
    let ips = vec![
        "192.168.1.10".to_string(),
        "192.168.1.11".to_string(),
        "192.168.1.12".to_string(),
        "192.168.1.13".to_string(),
        "192.168.1.10".to_string(),
    ];
    let endpoints = crate::commands::lan_server_cmd::build_qr_endpoints(
        &ips,
        8080,
        Some("https://toko.trycloudflare.com/"),
    );
    assert_eq!(
        endpoints,
        vec![
            "http://192.168.1.10:8080".to_string(),
            "http://192.168.1.11:8080".to_string(),
            "http://192.168.1.12:8080".to_string(),
            "https://toko.trycloudflare.com".to_string(),
        ],
        "maksimal 3 LAN dulu, lalu remote tanpa trailing slash"
    );
    assert!(endpoints.len() <= crate::lan_client::MAX_ENDPOINT_CANDIDATES);

    let duplicate = crate::commands::lan_server_cmd::build_qr_endpoints(
        &["192.168.1.10".to_string()],
        8080,
        Some("http://192.168.1.10:8080"),
    );
    assert_eq!(duplicate, vec!["http://192.168.1.10:8080".to_string()]);
}

#[test]
fn save_remote_access_config_db_preserves_and_clears_token_without_leaking_it() {
    let conn = test_db("remotecfg");
    let token = "token-rahasia-r2-xyz";
    let save = |mode: &str, url: Option<&str>, secret: Option<&str>, clear: bool| {
        crate::commands::lan_server_cmd::save_remote_access_config_db(
            &conn, mode, url, secret, clear,
        )
    };
    let stored_token = || -> Option<String> {
        conn.query_row(
            "SELECT tunnel_token FROM app_runtime_config WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap()
    };

    save("named", Some("https://kasir.example.com"), Some(token), false).unwrap();
    assert_eq!(stored_token().as_deref(), Some(token));

    // Token diabaikan (None) harus dipertahankan; URL trailing slash dinormalisasi.
    save("named", Some("https://kasir.example.com/"), None, false).unwrap();
    assert_eq!(stored_token().as_deref(), Some(token));
    let (mode, remote_url): (String, Option<String>) = conn
        .query_row(
            "SELECT tunnel_mode, remote_url FROM app_runtime_config WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(mode, "named");
    assert_eq!(remote_url.as_deref(), Some("https://kasir.example.com"));

    // Permintaan hapus eksplisit mengosongkan token.
    save("off", None, None, true).unwrap();
    assert_eq!(stored_token(), None);

    assert!(save("bogus", None, None, false).is_err());
    assert!(save("custom", Some("javascript:alert(1)"), None, false).is_err());

    // DTO tidak punya field token, walau flag has_tunnel_token = true.
    let view = TunnelStatusView {
        installed: false,
        binary_path: None,
        status: "stopped".to_string(),
        mode: "named".to_string(),
        public_url: None,
        remote_url,
        has_tunnel_token: true,
        last_error: None,
    };
    let json = serde_json::to_string(&view).unwrap();
    assert!(!json.contains(token), "token mentah tidak boleh bocor ke JSON");
    assert!(json.contains("\"has_tunnel_token\":true"));
}

/// Seed data monitoring pada tanggal tetap `2026-01-15`.
///
/// Returns:
/// - Tuple `(produk_a, produk_b, produk_c)` berisi id produk yang di-seed.
///
/// Side effects:
/// - Menulis baris `produk`, `transaksi`, `transaksi_item`, `retur`, dan `kas`
///   pada DB uji. Satu transaksi penjualan di tanggal lain ikut di-seed sebagai
///   kontrol negatif: data itu tidak boleh masuk hitungan tanggal `2026-01-15`.
fn seed_monitoring_data(conn: &Connection) -> (i64, i64, i64) {
    let seed_produk = |nama: &str, harga_beli: i64, harga_jual: i64| -> i64 {
        conn.execute(
            "INSERT INTO produk (nama, satuan, harga_beli, harga_jual, stok, stok_minimum, is_active)
             VALUES (?1, 'pcs', ?2, ?3, 100, 0, 1)",
            params![nama, harga_beli, harga_jual],
        )
        .expect("seed produk monitoring");
        conn.last_insert_rowid()
    };
    let produk_a = seed_produk("Produk A", 4_000, 20_000);
    let produk_b = seed_produk("Produk B", 2_000, 15_000);
    let produk_c = seed_produk("Produk C", 1_000, 20_000);

    let seed_transaksi = |tipe: &str, total: i64, metode: &str, tanggal: &str| -> i64 {
        conn.execute(
            "INSERT INTO transaksi (tipe, total, metode_bayar, tanggal) VALUES (?1, ?2, ?3, ?4)",
            params![tipe, total, metode, tanggal],
        )
        .expect("seed transaksi monitoring");
        conn.last_insert_rowid()
    };
    let seed_item = |transaksi_id: i64, produk_id: i64, qty: i64, subtotal: i64| {
        conn.execute(
            "INSERT INTO transaksi_item (transaksi_id, produk_id, qty, harga_satuan, subtotal)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                transaksi_id,
                produk_id,
                qty,
                if qty == 0 { 0 } else { subtotal / qty },
                subtotal
            ],
        )
        .expect("seed transaksi_item monitoring");
    };

    // 2026-01-15: kotor 150.000 dari 2 transaksi; modal 31.000 (A 4x4rb + B 7x2rb + C 1x1rb).
    let t1 = seed_transaksi("penjualan", 100_000, "tunai", "2026-01-15 10:00:00");
    seed_item(t1, produk_a, 4, 70_000);
    seed_item(t1, produk_b, 2, 30_000);
    let t2 = seed_transaksi("penjualan", 50_000, "qris", "2026-01-15 12:00:00");
    seed_item(t2, produk_b, 5, 30_000);
    seed_item(t2, produk_c, 1, 20_000);
    // Kontrol negatif: tanggal lain tidak boleh terhitung.
    let t_lain = seed_transaksi("penjualan", 999_999, "tunai", "2026-01-16 10:00:00");
    seed_item(t_lain, produk_a, 99, 999_999);

    conn.execute(
        "INSERT INTO retur (transaksi_id, total_refund, created_at)
         VALUES (?1, 10000, '2026-01-15 11:00:00')",
        params![t1],
    )
    .expect("seed retur monitoring");
    // Pengeluaran semantik Dashboard: pembelian 30.000 + kas pengeluaran 9.000.
    seed_transaksi("pembelian", 30_000, "tunai", "2026-01-15 09:00:00");
    conn.execute(
        "INSERT INTO kas (tipe, kategori, jumlah, tanggal)
         VALUES ('pengeluaran', 'Operasional', 9000, '2026-01-15 09:30:00')",
        [],
    )
    .expect("seed kas pengeluaran monitoring");

    (produk_a, produk_b, produk_c)
}

#[test]
fn monitoring_summary_payload_computes_dashboard_metrics_for_date() {
    let conn = test_db("monsummary");
    seed_monitoring_data(&conn);

    let payload =
        super::routes::monitoring_summary_payload(&conn, "2026-01-15").expect("payload summary");
    // Field lama tetap untuk kompatibilitas mundur.
    assert_eq!(payload["total_penjualan"].as_i64(), Some(150_000));
    assert_eq!(payload["jumlah_transaksi"].as_i64(), Some(2));
    // Field baru: bersih = 150rb - retur 10rb; laba kotor = 150rb - modal 31rb;
    // pengeluaran = pembelian 30rb + kas 9rb; laba bersih = 119rb - 39rb.
    assert_eq!(payload["penjualan_kotor"].as_i64(), Some(150_000));
    assert_eq!(payload["retur"].as_i64(), Some(10_000));
    assert_eq!(payload["penjualan_bersih"].as_i64(), Some(140_000));
    assert_eq!(payload["laba_kotor"].as_i64(), Some(119_000));
    assert_eq!(payload["pengeluaran"].as_i64(), Some(39_000));
    assert_eq!(payload["laba_bersih"].as_i64(), Some(80_000));
    // Basis Dashboard.jsx:203-208 = penjualan BERSIH (140rb), bukan kotor:
    // rata-rata = 140rb / 2 transaksi = 70rb; margin = 119rb / 140rb * 100 = 85.0.
    assert_eq!(payload["rata_rata_transaksi"].as_i64(), Some(70_000));
    let margin = payload["margin_persen"].as_f64().expect("margin numerik");
    assert!((margin - 85.0).abs() < 0.001, "margin 1 desimal, dapat {margin}");

    // Tanggal kosong: rata-rata dan margin harus 0, bukan bagi-nol.
    let kosong =
        super::routes::monitoring_summary_payload(&conn, "2026-01-20").expect("payload kosong");
    assert_eq!(kosong["rata_rata_transaksi"].as_i64(), Some(0));
    assert_eq!(kosong["margin_persen"].as_f64(), Some(0.0));
    assert_eq!(kosong["laba_bersih"].as_i64(), Some(0));
}

#[test]
fn monitoring_top_products_payload_orders_by_qty_and_respects_limit() {
    let conn = test_db("montop");
    let (produk_a, produk_b, produk_c) = seed_monitoring_data(&conn);

    let payload = super::routes::monitoring_top_products_payload(&conn, "2026-01-15", 5)
        .expect("payload top products");
    let items = payload["items"].as_array().expect("items larik");
    assert_eq!(items.len(), 3);
    // Urutan qty DESC: B (7) > A (4) > C (1); kontrol tanggal lain (qty 99) terfilter.
    assert_eq!(items[0]["produk_id"].as_i64(), Some(produk_b));
    assert_eq!(items[0]["nama"].as_str(), Some("Produk B"));
    assert_eq!(items[0]["qty"].as_i64(), Some(7));
    assert_eq!(items[0]["total"].as_i64(), Some(60_000));
    assert_eq!(items[1]["produk_id"].as_i64(), Some(produk_a));
    assert_eq!(items[1]["qty"].as_i64(), Some(4));
    assert_eq!(items[2]["produk_id"].as_i64(), Some(produk_c));
    assert_eq!(items[2]["qty"].as_i64(), Some(1));

    let terbatas = super::routes::monitoring_top_products_payload(&conn, "2026-01-15", 2)
        .expect("payload top products limit");
    let items2 = terbatas["items"].as_array().expect("items larik limit");
    assert_eq!(items2.len(), 2);
    assert_eq!(items2[0]["produk_id"].as_i64(), Some(produk_b));
    assert_eq!(items2[1]["produk_id"].as_i64(), Some(produk_a));
}

// --- Slice 3: endpoint publik Cek Harga (tanpa token) ---

#[test]
fn public_price_list_payload_exposes_minimal_fields_without_internal_data() {
    let conn = test_db("public_catalog_fields");
    let produk_id = seed_product(&conn, "Kopi Susu", 15_000, 7, 2);
    conn.execute(
        "UPDATE produk
         SET sku = 'KOPI-1', harga_diskon = 12000, diskon_berlaku_sampai = '2999-12-31'
         WHERE id = ?1",
        params![produk_id],
    )
    .unwrap();

    let payload = super::routes::public_price_list_payload(&conn).expect("payload publik");
    assert_eq!(payload["toko"]["nama_toko"].as_str(), Some("Toko Uji"));
    assert!(payload["synced_at"].is_string(), "synced_at wajib ada");
    assert_eq!(payload["has_more"].as_bool(), Some(false));

    let items = payload["produk"].as_array().expect("produk larik");
    assert_eq!(items.len(), 1);
    let item = &items[0];
    for key in [
        "id",
        "nama",
        "sku",
        "skus",
        "satuan",
        "harga_jual",
        "harga_diskon",
        "diskon_berlaku_sampai",
        "harga_efektif",
    ] {
        assert!(item.get(key).is_some(), "field {key} wajib ada");
    }
    for forbidden in [
        "harga_beli",
        "stok",
        "stok_minimum",
        "kata_kunci",
        "kategori_id",
        "merek",
        "rak",
    ] {
        assert!(
            item.get(forbidden).is_none(),
            "field internal {forbidden} tidak boleh bocor"
        );
    }
    assert_eq!(item["harga_efektif"].as_i64(), Some(12_000));
    let skus: Vec<&str> = item["skus"]
        .as_array()
        .expect("skus larik")
        .iter()
        .filter_map(|value| value.as_str())
        .collect();
    assert_eq!(skus, vec!["KOPI-1"], "fallback SKU utama");
}

#[test]
fn public_price_list_payload_rejects_incomplete_setup() {
    let conn = test_db("public_catalog_setup");
    set_runtime(&conn, "server", 0);
    let error = super::routes::public_price_list_payload(&conn).unwrap_err();
    assert_eq!(error.status, 503, "setup_completed=0 wajib 503");
}

#[test]
fn public_catalog_gate_rejects_tunnel_and_non_lan_peer() {
    let conn = test_db("public_catalog_gate");
    let lan: IpAddr = "192.168.1.20".parse().unwrap();

    // Peer LAN + tunnel off → lolos.
    assert!(super::routes::public_catalog_gate(&conn, lan).is_ok());

    // Tunnel aktif → 403 walau peer LAN.
    conn.execute(
        "UPDATE app_runtime_config SET tunnel_mode = 'quick' WHERE id = 1",
        [],
    )
    .unwrap();
    let tunnel = super::routes::public_catalog_gate(&conn, lan).unwrap_err();
    assert_eq!(tunnel.status, 403, "tunnel aktif wajib 403");

    // Tunnel off lagi, peer publik → 403.
    conn.execute(
        "UPDATE app_runtime_config SET tunnel_mode = 'off' WHERE id = 1",
        [],
    )
    .unwrap();
    let public: IpAddr = "8.8.8.8".parse().unwrap();
    let blocked = super::routes::public_catalog_gate(&conn, public).unwrap_err();
    assert_eq!(blocked.status, 403, "peer publik wajib 403");
    assert!(
        super::routes::public_catalog_gate(&conn, "127.0.0.1".parse().unwrap()).is_ok(),
        "loopback diizinkan untuk development lokal"
    );

    // Listener dual-stack: peer IPv4-mapped harus ikut aturan IPv4.
    assert!(
        super::routes::public_catalog_gate(
            &conn,
            "::ffff:192.168.1.10".parse().unwrap()
        )
        .is_ok(),
        "IPv4-mapped LAN wajib diterima"
    );
    let mapped_public = super::routes::public_catalog_gate(
        &conn,
        "::ffff:8.8.8.8".parse().unwrap(),
    )
    .unwrap_err();
    assert_eq!(
        mapped_public.status, 403,
        "IPv4-mapped publik wajib 403"
    );
}

#[test]
fn public_catalog_throttle_allows_120_requests_then_429() {
    let throttle = auth::RequestThrottle::new();
    for _ in 0..120 {
        assert!(
            super::routes::public_catalog_throttle(&throttle, "192.168.1.20").is_ok(),
            "request di bawah batas wajib lolos"
        );
    }
    let error =
        super::routes::public_catalog_throttle(&throttle, "192.168.1.20").unwrap_err();
    assert_eq!(error.status, 429, "request ke-121 wajib 429");
    assert!(
        error.retry_after_seconds.unwrap_or(0) >= 1,
        "Retry-After wajib terisi"
    );
    assert!(
        super::routes::public_catalog_throttle(&throttle, "192.168.1.21").is_ok(),
        "IP lain tidak terpengaruh"
    );
}

#[test]
fn public_price_list_reports_has_more_when_limit_truncates() {
    let conn = test_db("public_catalog_more");
    for index in 0..3 {
        seed_product(&conn, &format!("Produk {index}"), 1_000, 5, 1);
    }
    let truncated =
        super::routes::public_price_list_payload_with_limit(&conn, 2).expect("payload limit 2");
    assert_eq!(truncated["produk"].as_array().unwrap().len(), 2);
    assert_eq!(truncated["has_more"].as_bool(), Some(true));

    let complete =
        super::routes::public_price_list_payload_with_limit(&conn, 3).expect("payload limit 3");
    assert_eq!(complete["produk"].as_array().unwrap().len(), 3);
    assert_eq!(complete["has_more"].as_bool(), Some(false));
}

#[test]
fn port_fallback_candidates_start_at_requested_and_cap_at_65535() {
    assert_eq!(
        super::port_fallback_candidates(25567, 3),
        vec![25567, 25568, 25569]
    );
    // Tidak pernah melewati 65535 dan tidak pernah kosong.
    assert_eq!(
        super::port_fallback_candidates(65535, 50),
        vec![65535]
    );
    assert_eq!(super::port_fallback_candidates(25567, 0), vec![25567]);
}

#[test]
fn addr_in_use_helper_recognizes_os_codes() {
    use std::io::{Error, ErrorKind};
    assert!(super::is_addr_in_use_error(&Error::new(
        ErrorKind::AddrInUse,
        "in use"
    )));
    // Kode Windows 10048 dan Linux 98 (walau platform berbeda, raw_os_error tetap dicek).
    assert!(super::is_addr_in_use_error(&Error::from_raw_os_error(10048)));
    assert!(super::is_addr_in_use_error(&Error::from_raw_os_error(98)));
    assert!(!super::is_addr_in_use_error(&Error::new(
        ErrorKind::PermissionDenied,
        "denied"
    )));
    assert!(!super::is_addr_in_use_error(&Error::from_raw_os_error(13)));
}

#[test]
fn bind_listener_with_fallback_picks_next_port_when_requested_in_use() {
    use std::net::IpAddr;
    // Cari port ephemeral yang bukan 65535 agar P+1 selalu valid.
    let held = loop {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind ephemeral");
        let port = listener.local_addr().expect("local addr").port();
        if port < u16::MAX {
            break (listener, port);
        }
    };
    let (_held_listener, port) = held;
    let host: IpAddr = "127.0.0.1".parse().unwrap();
    let (listener, actual) = super::bind_listener_with_fallback(host, port, 50)
        .expect("fallback harus menemukan port bebas");
    assert_eq!(actual, port + 1, "port terpakai harus bergeser ke P+1");
    assert_eq!(listener.local_addr().unwrap().port(), port + 1);
}

#[test]
fn bind_listener_with_fallback_fails_when_attempts_exhausted() {
    use std::net::IpAddr;
    let held = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind ephemeral");
    let port = held.local_addr().expect("local addr").port();
    if port == u16::MAX {
        return;
    }
    let host: IpAddr = "127.0.0.1".parse().unwrap();
    // Hanya satu percobaan pada port yang pasti terpakai.
    let err = super::bind_listener_with_fallback(host, port, 1).unwrap_err();
    assert!(err.contains(&port.to_string()), "pesan memuat port: {err}");
    assert!(err.contains("rentang"), "pesan memuat rentang: {err}");
}

#[test]
fn collect_stop_ports_includes_running_configured_and_conflicts_deduped() {
    assert_eq!(
        super::collect_stop_ports(Some(25568), Some(25568), &[25567, 25568]),
        vec![25568, 25567]
    );
    // Server tidak berjalan di proses ini: port konfigurasi + konflik tetap dibersihkan.
    assert_eq!(
        super::collect_stop_ports(None, Some(25568), &[25567]),
        vec![25568, 25567]
    );
    // Port 0 diabaikan.
    assert_eq!(
        super::collect_stop_ports(Some(0), Some(0), &[0, 25567]),
        vec![25567]
    );
    assert!(super::collect_stop_ports(None, None, &[]).is_empty());
}

#[test]
fn bind_detailed_reports_conflict_ports_on_fallback() {
    use std::net::IpAddr;
    let held = loop {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind ephemeral");
        let port = listener.local_addr().expect("local addr").port();
        if port < u16::MAX {
            break (listener, port);
        }
    };
    let (_held_listener, port) = held;
    let host: IpAddr = "127.0.0.1".parse().unwrap();
    let (result, conflicts) = super::bind_listener_with_fallback_detailed(host, port, 50);
    let (_listener, actual) = result.expect("fallback harus menemukan port bebas");
    assert_eq!(actual, port + 1);
    assert_eq!(conflicts, vec![port]);
}
