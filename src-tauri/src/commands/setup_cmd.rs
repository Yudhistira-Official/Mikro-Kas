//! Setup awal (first-run wizard): menetapkan peran perangkat + data toko/password admin.
//!
//! Spesifikasi: `docs/designs/android-client-first-run-setup-design.md` (CUJ 1–2).
//! Guard wajib: command ini hanya boleh jalan sekali (`setup_completed = 0`).
//!
//! Slice 3 menambah tiga kemampuan:
//! - `nama_toko` opsional (kosong/spasi → `"Toko Saya"`) dan `server_ip` untuk `client_pc`,
//!   semuanya ditulis atomik bersama `setup_completed = 1`.
//! - `dismiss_setup_checklist` untuk menyembunyikan checklist dashboard (Phase 2).
//! - `reset_client_pc_device_config` untuk pemulihan offline Client PC (CUJ 2c).

use crate::commands::lan_server_cmd::{self, RuntimeConfig};
use crate::commands::user_cmd::{AuthState, SecurityQuestionInput};
use crate::db::{self, DbState};
#[cfg(not(target_os = "android"))]
use rusqlite::params;
use rusqlite::Connection;
use serde::Deserialize;
use tauri::{AppHandle, State};

/// Nama toko bawaan bila pengguna mengosongkan field nama toko pada wizard.
const DEFAULT_NAMA_TOKO: &str = "Toko Saya";

/// Tabel cache katalog Client yang ikut dibersihkan saat konfigurasi perangkat direset.
///
/// Urutan penting: tabel anak lebih dulu agar aman terhadap foreign key
/// (`produk.kategori_id` mengacu ke `kategori.id`). Setiap tabel diperiksa
/// keberadaannya lebih dulu supaya DB uji minimal tidak ikut gagal.
const CLIENT_CACHE_TABLES: [&str; 7] = [
    "harga_pelanggan",
    "multi_harga",
    "produk",
    "kategori",
    "toko",
    "pajak_setting",
    "nomor_settings",
];

#[derive(Debug, Deserialize)]
// Android hanya membaca `mode`; field lain dipakai jalur desktop.
#[cfg_attr(target_os = "android", allow(dead_code))]
pub struct SetupInput {
    pub mode: String,
    pub server_port: Option<u16>,
    pub nama_toko: Option<String>,
    pub admin_password: Option<String>,
    /// IP Server Kasir untuk mode `client_pc`; diabaikan pada mode lain.
    #[serde(default)]
    pub server_ip: Option<String>,
    /// Pertanyaan keamanan admin (1–3) untuk pemulihan password mode standalone/server.
    #[serde(default)]
    pub security_questions: Option<Vec<SecurityQuestionInput>>,
}

#[cfg_attr(target_os = "android", allow(dead_code))]
fn validate_admin_password(password: &str) -> Result<(), String> {
    if password.chars().count() < 6 {
        return Err("Password admin minimal 6 karakter".to_string());
    }
    if password.eq_ignore_ascii_case("admin") {
        return Err("Password admin tidak boleh 'admin'".to_string());
    }
    Ok(())
}

/// True bila tabel ada di database (dicek lewat `sqlite_master`).
///
/// Dipakai pembersihan cache Client: DB uji minimal tidak punya semua tabel
/// katalog, dan `DELETE FROM` tabel yang tidak ada akan menggagalkan transaksi.
fn table_exists(conn: &Connection, table: &str) -> bool {
    conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        rusqlite::params![table],
        |row| row.get::<_, i64>(0),
    )
    .map(|count| count > 0)
    .unwrap_or(false)
}

/// Jumlah transaksi offline yang belum selesai (`PENDING_SYNC`/`SYNCING`/`FAILED`).
///
/// Parameters:
/// - `conn`: koneksi SQLite; tabel `offline_tx_queue` boleh tidak ada (DB uji minimal).
///
/// Returns:
/// - `Ok(i64)`: 0 bila tabel tidak ada, selain itu jumlah baris belum terminal.
/// - `Err(String)`: query gagal.
///
/// Side effects: tidak ada (read-only).
fn pending_offline_tx_count(conn: &Connection) -> Result<i64, String> {
    if !table_exists(conn, "offline_tx_queue") {
        return Ok(0);
    }
    conn.query_row(
        "SELECT COUNT(*) FROM offline_tx_queue
         WHERE status IN ('PENDING_SYNC', 'SYNCING', 'FAILED')",
        [],
        |row| row.get(0),
    )
    .map_err(|e| e.to_string())
}

/// Pesan penolakan baku saat reset perangkat ditahan oleh antrean offline.
fn pending_queue_error(pending: i64) -> String {
    format!(
        "Masih ada {pending} transaksi offline yang belum tersinkron ke Server. \
         Sinkronkan dulu, atau konfirmasi penghapusan transaksi tersebut untuk melanjutkan reset."
    )
}

/// True bila replay setup harus dianggap sukses tanpa menulis apa pun.
///
/// Android `client_mobile` boleh memanggil `complete_initial_setup` ulang setelah
/// pairing (re-pairing atau setup yang sudah selesai) agar alur pairing tidak
/// berakhir dengan "Penyiapan Gagal". Desktop tetap menolak setup kedua.
///
/// Parameters:
/// - `already`: nilai `setup_completed` saat ini.
/// - `mode`: mode yang diminta (sudah di-trim + lowercase).
/// - `is_android`: true saat target build Android.
///
/// Returns:
/// - `true` hanya bila setup sudah selesai, target Android, dan mode `client_mobile`.
///
/// Side effects: tidak ada (murni); dipakai `apply_setup` dan unit test.
fn setup_replay_is_noop(already: i64, mode: &str, is_android: bool) -> bool {
    already != 0 && is_android && mode == "client_mobile"
}

/// Inti logika: guard + validasi + tulis, dalam satu transaksi logis di bawah satu lock.
/// Mengembalikan mode yang ditetapkan.
fn apply_setup(conn: &Connection, input: &SetupInput) -> Result<String, String> {
    let already: i64 = {
        db::ensure_setup_state(conn);
        conn.query_row(
            "SELECT setup_completed FROM app_runtime_config WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?
    };
    let mode = input.mode.trim().to_ascii_lowercase();
    if already != 0 {
        // Android client_mobile idempoten: pairing ulang tetap sukses tanpa menulis ulang.
        if setup_replay_is_noop(already, &mode, cfg!(target_os = "android")) {
            return Ok(mode);
        }
        return Err("Setup awal sudah selesai".to_string());
    }

    #[cfg(target_os = "android")]
    {
        // Android tidak menulis toko/password: data toko berasal dari server setelah pairing.
        if mode != "client_mobile" {
            return Err(lan_server_cmd::mode_error(&mode));
        }
        conn.execute(
            "UPDATE app_runtime_config
             SET mode = 'client_mobile', setup_completed = 1, updated_at = datetime('now')
             WHERE id = 1",
            [],
        )
        .map_err(|e| e.to_string())?;
        Ok(mode)
    }

    #[cfg(not(target_os = "android"))]
    {
        if !lan_server_cmd::mode_allowed(&mode) {
            return Err(lan_server_cmd::mode_error(&mode));
        }

        // Validasi murni di luar transaksi: input salah tidak boleh membuka transaksi.
        let is_client = mode == "client_pc";
        // Nama toko opsional: kosong/None jatuh ke nama bawaan, bukan ditolak.
        let nama_toko = input
            .nama_toko
            .as_deref()
            .map(str::trim)
            .filter(|nama| !nama.is_empty())
            .unwrap_or(DEFAULT_NAMA_TOKO);
        let password = input.admin_password.as_deref().unwrap_or("");
        let server_ip = input.server_ip.as_deref().map(str::trim).unwrap_or("");

        if is_client {
            // Client PC wajib tahu alamat Server Kasir; tanpa itu pairing mustahil.
            if server_ip.is_empty() {
                return Err("IP Server Kasir wajib diisi untuk mode Client PC".to_string());
            }
        } else {
            // Standalone/Server tetap wajib password admin kuat (bukan default `admin`).
            validate_admin_password(password)?;
        }

        // Admin lokal wajib punya 1–3 pertanyaan keamanan agar "Lupa Password" berfungsi
        // segera setelah setup. Divalidasi sebelum transaksi agar input salah tidak menulis apa pun.
        let mut security_questions: Vec<SecurityQuestionInput> = Vec::new();
        if !is_client {
            let questions = match input.security_questions.as_ref() {
                Some(qs) if !qs.is_empty() => qs,
                _ => {
                    return Err(
                        "Admin wajib memiliki minimal 1 pertanyaan keamanan".to_string(),
                    );
                }
            };
            if questions.len() > 3 {
                return Err("Maksimal 3 pertanyaan keamanan".to_string());
            }
            for q in questions {
                let pertanyaan = q.pertanyaan.trim();
                let jawaban = q.jawaban.trim();
                if pertanyaan.is_empty() || jawaban.is_empty() {
                    return Err("Pertanyaan dan jawaban tidak boleh kosong".to_string());
                }
                security_questions.push(SecurityQuestionInput {
                    pertanyaan: pertanyaan.to_string(),
                    jawaban: jawaban.to_string(),
                });
            }
        }

        // DDL kolom logo harus di luar transaksi (SQLite tidak mendukung DDL di tx lama).
        if !is_client {
            db::ensure_column(conn, "toko", "logo_path", "TEXT");
        }
        // Satu transaksi: gagal di tengah tidak meninggalkan flag=1 dengan password lama.
        let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;

        if is_client {
            // Client PC: hanya konfigurasi server yang disimpan; `toko`/`users` lokal utuh.
            lan_server_cmd::apply_mode_db(&tx, &mode, input.server_port, Some(server_ip))?;
        } else {
            tx.execute(
                "INSERT INTO toko (id, nama_toko) VALUES (1, ?1)
                 ON CONFLICT(id) DO UPDATE SET nama_toko = excluded.nama_toko",
                params![nama_toko],
            )
            .map_err(|e| format!("Gagal menyimpan nama toko: {e}"))?;

            let hash = bcrypt::hash(password, 10).map_err(|e| e.to_string())?;
            let updated = tx
                .execute(
                    "UPDATE users SET password_hash = ?1, updated_at = datetime('now')
                     WHERE username = 'admin'",
                    params![hash],
                )
                .map_err(|e| format!("Gagal memperbarui password admin: {e}"))?;
            if updated == 0 {
                return Err("User admin tidak ditemukan".to_string());
            }

            // Simpan pertanyaan keamanan admin dalam transaksi yang sama: bila gagal,
            // perubahan toko/password/flag di atas ikut di-rollback.
            let admin_id: i64 = tx
                .query_row(
                    "SELECT id FROM users WHERE username = 'admin'",
                    [],
                    |row| row.get(0),
                )
                .map_err(|e| format!("User admin tidak ditemukan: {e}"))?;
            crate::commands::user_cmd::set_security_questions_internal(
                &tx,
                admin_id,
                security_questions,
            )?;

            // `None` = pertahankan IP lama; mode ini tidak memakai server_ip.
            lan_server_cmd::apply_mode_db(&tx, &mode, input.server_port, None)?;
        }

        tx.execute(
            "UPDATE app_runtime_config
             SET setup_completed = 1, updated_at = datetime('now')
             WHERE id = 1",
            [],
        )
        .map_err(|e| e.to_string())?;

        // Server yang baru dikonfigurasi harus langsung punya UUID stabil untuk QR pairing.
        if mode == "server" {
            db::ensure_server_instance_id(&tx)?;
        }
        tx.commit().map_err(|e| e.to_string())?;

        if mode == "server" {
            db::apply_server_pragmas(conn);
        }
        Ok(mode)
    }
}

#[tauri::command]
pub fn complete_initial_setup(
    app: AppHandle,
    state: State<DbState>,
    input: SetupInput,
) -> Result<RuntimeConfig, String> {
    let (mode, port) = {
        let conn = state.0.lock().map_err(|e| e.to_string())?;
        let mode = apply_setup(&conn, &input)?;
        let config = lan_server_cmd::read_runtime_config(&conn)?;
        (mode, config.server_port as u16)
    };

    // Kegagalan start server bukan kegagalan setup (port bentrok dsb.): flag sudah 1,
    // server bisa dinyalakan dari /jaringan. UI membaca get_lan_server_status.
    // Penting: mutex DB sudah dilepas sebelum memanggil `start_lan_server`.
    #[cfg(not(target_os = "android"))]
    if mode == "server" {
        if let Err(e) = crate::lan_server::start_lan_server(&app, port) {
            eprintln!("SETUP: gagal menyalakan server LAN: {e}");
        }
    }
    #[cfg(target_os = "android")]
    let _ = (&app, mode, port);

    let conn = state.0.lock().map_err(|e| e.to_string())?;
    lan_server_cmd::read_runtime_config(&conn)
}

/// Tandai tutorial onboarding sudah selesai/dilewati (`onboarding_tutorial_completed = 1`).
///
/// Parameters:
/// - `conn`: koneksi SQLite dengan tabel `app_runtime_config`.
///
/// Returns:
/// - `Ok(())` bila baris `id = 1` diperbarui.
/// - `Err(String)` bila tabel/baris tidak tersedia.
///
/// Side effects:
/// - Mengubah `onboarding_tutorial_completed` (dan `updated_at`) saja.
///   `setup_completed` sengaja tidak disentuh.
pub fn mark_onboarding_tutorial_completed_db(conn: &Connection) -> Result<(), String> {
    db::ensure_setup_state(conn);
    let updated = conn
        .execute(
            "UPDATE app_runtime_config
             SET onboarding_tutorial_completed = 1, updated_at = datetime('now')
             WHERE id = 1",
            [],
        )
        .map_err(|e| e.to_string())?;
    if updated == 0 {
        return Err("Konfigurasi runtime tidak ditemukan".to_string());
    }
    Ok(())
}

#[tauri::command]
pub fn mark_onboarding_tutorial_completed(state: State<DbState>) -> Result<(), String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    mark_onboarding_tutorial_completed_db(&conn)
}

/// Tandai checklist setup di dashboard sudah ditutup pengguna (`setup_checklist_dismissed = 1`).
///
/// Parameters:
/// - `conn`: koneksi SQLite dengan tabel `app_runtime_config`.
///
/// Returns:
/// - `Ok(())` bila baris `id = 1` diperbarui.
/// - `Err(String)` bila baris runtime config tidak tersedia.
///
/// Side effects:
/// - Mengubah `setup_checklist_dismissed` (dan `updated_at`) saja.
///   `setup_completed` sengaja tidak disentuh agar checklist dan wizard independen.
pub(crate) fn dismiss_setup_checklist_db(conn: &Connection) -> Result<(), String> {
    // Pastikan tabel/baris runtime config ada sebelum UPDATE (idempotent).
    db::ensure_setup_state(conn);
    let updated = conn
        .execute(
            "UPDATE app_runtime_config
             SET setup_checklist_dismissed = 1, updated_at = datetime('now')
             WHERE id = 1",
            [],
        )
        .map_err(|e| e.to_string())?;
    if updated == 0 {
        return Err("Konfigurasi runtime tidak ditemukan".to_string());
    }
    Ok(())
}

#[tauri::command]
pub fn dismiss_setup_checklist(state: State<DbState>) -> Result<(), String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    dismiss_setup_checklist_db(&conn)
}

/// Reset konfigurasi Client PC kembali ke kondisi Phase 1 (`standalone`).
///
/// Parameters:
/// - `conn`: koneksi SQLite perangkat Client.
/// - `force_discard_pending`: `true` mengizinkan penghapusan transaksi offline yang
///   belum tersinkron (`PENDING_SYNC`/`SYNCING`/`FAILED`).
///
/// Returns:
/// - `Ok(())` bila reset selesai dalam satu transaksi.
/// - `Err(String)` bila masih ada transaksi belum tersinkron dan `force_discard_pending`
///   bernilai `false`, atau bila penulisan DB gagal (seluruh perubahan di-rollback).
///
/// Side effects:
/// - Reset kolom runtime Client (`mode = 'standalone'`, kredensial sesi/server NULL,
///   `setup_completed = 0`) sehingga wizard Phase 1 muncul lagi.
/// - Menghapus cache katalog (`produk`, `kategori`, `toko`, `pajak_setting`,
///   `nomor_settings`, `harga_pelanggan`, `multi_harga`) bila tabelnya ada.
/// - Menghapus seluruh `offline_tx_queue` HANYA ketika `force_discard_pending == true`.
/// - Tidak menyentuh `users` (login lokal Server tetap utuh) maupun `server_instance_id`.
pub(crate) fn reset_client_pc_device_config_db(
    conn: &Connection,
    force_discard_pending: bool,
) -> Result<(), String> {
    // Tolak lebih awal: data yang belum tersinkron tidak boleh hilang tanpa konfirmasi.
    let pending = pending_offline_tx_count(conn)?;
    if pending > 0 && !force_discard_pending {
        return Err(pending_queue_error(pending));
    }

    db::ensure_setup_state(conn);
    // Satu transaksi: reset konfigurasi + pembersihan cache tidak boleh setengah jalan.
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;

    let updated = tx
        .execute(
            "UPDATE app_runtime_config
             SET mode = 'standalone', server_ip = NULL, paired_server_name = NULL,
                 device_secret = NULL, session_token = NULL, session_expires_at = NULL,
                 cached_user_json = NULL, last_catalog_sync_at = NULL,
                 setup_completed = 0, updated_at = datetime('now')
             WHERE id = 1",
            [],
        )
        .map_err(|e| e.to_string())?;
    if updated == 0 {
        return Err("Konfigurasi runtime tidak ditemukan".to_string());
    }

    // Cache katalog hasil sinkronisasi: hapus bila tabelnya ada (urutan anak → induk).
    for table in CLIENT_CACHE_TABLES {
        if !table_exists(&tx, table) {
            continue;
        }
        tx.execute(&format!("DELETE FROM {table}"), [])
            .map_err(|e| format!("Gagal membersihkan cache {table}: {e}"))?;
    }

    // Antrean offline hanya dihapus atas konfirmasi eksplisit pengguna.
    if force_discard_pending && table_exists(&tx, "offline_tx_queue") {
        tx.execute("DELETE FROM offline_tx_queue", [])
            .map_err(|e| format!("Gagal menghapus antrean offline: {e}"))?;
    }

    tx.commit().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn reset_client_pc_device_config(
    app: AppHandle,
    state: State<DbState>,
    auth: State<AuthState>,
    force_discard_pending: bool,
) -> Result<(), String> {
    // 1. Tolak lebih awal: perangkat Client yang sehat tidak boleh ikut kehilangan
    //    listener WS hanya karena reset yang akhirnya ditolak.
    {
        let conn = state.0.lock().map_err(|e| e.to_string())?;
        let pending = pending_offline_tx_count(&conn)?;
        if pending > 0 && !force_discard_pending {
            return Err(pending_queue_error(pending));
        }
    }

    // 2. Hentikan listener WS monitoring di luar mutex DB. Worker sinkronisasi offline
    //    bersifat selalu-hidup dan berhenti sendiri karena mode menjadi `standalone`.
    crate::lan_client::ws_client::stop(&app);

    // 3. Reset database Client dalam satu transaksi, tanpa memegang lock saat efek
    //    jaringan berjalan.
    {
        let conn = state.0.lock().map_err(|e| e.to_string())?;
        reset_client_pc_device_config_db(&conn, force_discard_pending)?;
    }

    // 4. Sesi lokal ikut berakhir: cache di DB sudah dihapus, `AuthState` harus kosong.
    if let Ok(mut guard) = auth.0.lock() {
        *guard = None;
    }
    Ok(())
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use super::{
        apply_setup, dismiss_setup_checklist_db, mark_onboarding_tutorial_completed_db,
        reset_client_pc_device_config_db, setup_replay_is_noop, validate_admin_password,
        SetupInput,
    };
    use crate::commands::user_cmd::{get_security_questions_internal, SecurityQuestionInput};
    use crate::db;
    use rusqlite::{params, Connection};

    fn test_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        // Skema lengkap (kolom Slice 1 disertakan) agar `ensure_setup_state` tidak
        // melakukan backfill dan tidak mengubah flag yang sedang diuji.
        conn.execute_batch(
            "CREATE TABLE app_runtime_config (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                mode TEXT NOT NULL DEFAULT 'standalone'
                    CHECK (mode IN ('standalone', 'server', 'client_pc', 'client_mobile')),
                server_port INTEGER NOT NULL DEFAULT 8080,
                server_ip TEXT,
                device_id TEXT NOT NULL,
                device_name TEXT NOT NULL,
                device_secret TEXT,
                paired_server_name TEXT,
                session_token TEXT,
                cached_user_json TEXT,
                session_expires_at TEXT,
                last_catalog_sync_at TEXT,
                updated_at TEXT NOT NULL DEFAULT (datetime('now')),
                setup_completed INTEGER NOT NULL DEFAULT 0,
                server_instance_id TEXT,
                onboarding_tutorial_completed INTEGER NOT NULL DEFAULT 0,
                setup_checklist_dismissed INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE toko (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                nama_toko TEXT NOT NULL,
                qris_statis TEXT,
                created_at TEXT NOT NULL DEFAULT (datetime('now'))
            );
            CREATE TABLE users (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                username TEXT UNIQUE NOT NULL,
                password_hash TEXT NOT NULL,
                nama_lengkap TEXT,
                role TEXT NOT NULL DEFAULT 'kasir',
                is_active INTEGER DEFAULT 1,
                created_at TEXT DEFAULT (datetime('now')),
                updated_at TEXT DEFAULT (datetime('now'))
            );
            CREATE TABLE security_questions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                user_id INTEGER NOT NULL,
                pertanyaan TEXT NOT NULL,
                jawaban TEXT NOT NULL,
                urutan INTEGER NOT NULL DEFAULT 1
            );
            CREATE TABLE kategori (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                nama TEXT NOT NULL
            );
            CREATE TABLE produk (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                nama TEXT NOT NULL,
                kategori_id INTEGER REFERENCES kategori(id) ON DELETE SET NULL
            );
            CREATE TABLE pajak_setting (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                ppn_persen REAL NOT NULL DEFAULT 0
            );
            CREATE TABLE nomor_settings (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                tipe TEXT NOT NULL
            );
            CREATE TABLE offline_tx_queue (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                client_tx_uuid TEXT NOT NULL UNIQUE,
                payload_json TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'PENDING_SYNC'
                    CHECK (status IN ('PENDING_SYNC', 'SYNCING', 'SYNCED', 'FAILED')),
                retry_count INTEGER NOT NULL DEFAULT 0,
                last_error TEXT,
                server_transaksi_id INTEGER,
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                synced_at TEXT
            );",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO users (username, password_hash, nama_lengkap, role, is_active)
             VALUES ('admin', ?1, 'Administrator', 'admin', 1)",
            [bcrypt::hash("admin", 4).unwrap()],
        )
        .unwrap();
        conn
    }

    fn input(mode: &str, nama: Option<&str>, pass: Option<&str>) -> SetupInput {
        SetupInput {
            mode: mode.to_string(),
            server_port: None,
            nama_toko: nama.map(str::to_string),
            admin_password: pass.map(str::to_string),
            server_ip: None,
            // Default 1 pertanyaan valid agar tes lama tetap fokus pada isu aslinya.
            security_questions: Some(vec![SecurityQuestionInput {
                pertanyaan: "Siapa nama hewan peliharaan pertama?".to_string(),
                jawaban: "Doggo".to_string(),
            }]),
        }
    }

    /// Hash password admin saat ini untuk membandingkan keutuhan password.
    fn admin_hash(conn: &Connection) -> String {
        conn.query_row(
            "SELECT password_hash FROM users WHERE username = 'admin'",
            [],
            |r| r.get(0),
        )
        .unwrap()
    }

    /// Ambil id user admin untuk dibaca pertanyaan keamanannya.
    fn admin_id(conn: &Connection) -> i64 {
        conn.query_row(
            "SELECT id FROM users WHERE username = 'admin'",
            [],
            |r| r.get(0),
        )
        .unwrap()
    }

    fn setup_flag(conn: &Connection) -> i64 {
        conn.query_row(
            "SELECT setup_completed FROM app_runtime_config WHERE id = 1",
            [],
            |r| r.get(0),
        )
        .unwrap()
    }

    fn count_rows(conn: &Connection, table: &str) -> i64 {
        conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }

    fn runtime_mode_flag(conn: &Connection) -> (String, i64) {
        conn.query_row(
            "SELECT mode, setup_completed FROM app_runtime_config WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    }

    /// DB Client PC yang sudah tersinkron: cache katalog + sesi + antrean terisi.
    fn client_pc_db() -> Connection {
        let conn = test_db();
        conn.execute(
            "INSERT INTO app_runtime_config
                (id, mode, server_ip, device_secret, paired_server_name, session_token,
                 cached_user_json, session_expires_at, last_catalog_sync_at,
                 setup_completed, setup_checklist_dismissed, device_id, device_name)
             VALUES (1, 'client_pc', '192.168.1.10', 'secret-lama', 'Toko Server', 'token-lama',
                 '{\"id\":1,\"username\":\"admin\"}', '2099-01-01 00:00:00',
                 '2026-01-01 00:00:00', 1, 1, 'dev-client', 'PC Kasir')",
            [],
        )
        .unwrap();
        conn.execute("INSERT INTO toko (id, nama_toko) VALUES (1, 'Toko Server')", [])
            .unwrap();
        conn.execute("INSERT INTO kategori (nama) VALUES ('Minuman')", [])
            .unwrap();
        conn.execute("INSERT INTO produk (nama, kategori_id) VALUES ('Teh', 1)", [])
            .unwrap();
        conn.execute("INSERT INTO pajak_setting (id, ppn_persen) VALUES (1, 11)", [])
            .unwrap();
        conn.execute("INSERT INTO nomor_settings (tipe) VALUES ('jual')", [])
            .unwrap();
        conn
    }

    fn insert_queue(conn: &Connection, uuid: &str, status: &str) {
        conn.execute(
            "INSERT INTO offline_tx_queue (client_tx_uuid, payload_json, status)
             VALUES (?1, '{}', ?2)",
            params![uuid, status],
        )
        .unwrap();
    }

    #[test]
    fn guard_menolak_setup_kedua() {
        let conn = test_db();
        let first =
            apply_setup(&conn, &input("standalone", Some("Toko A"), Some("rahasia"))).unwrap();
        assert_eq!(first, "standalone");
        assert_eq!(setup_flag(&conn), 1);

        let err = apply_setup(
            &conn,
            &input("standalone", Some("Toko B"), Some("rahasia2")),
        )
        .unwrap_err();
        assert!(err.contains("sudah selesai"), "pesan: {err}");
    }

    #[test]
    fn replay_setup_android_client_mobile_idempoten() {
        assert!(setup_replay_is_noop(1, "client_mobile", true));
        assert!(!setup_replay_is_noop(0, "client_mobile", true), "setup pertama tetap menulis");
        assert!(!setup_replay_is_noop(1, "client_pc", true));
        assert!(!setup_replay_is_noop(1, "standalone", true));
        assert!(
            !setup_replay_is_noop(1, "client_mobile", false),
            "desktop tetap menolak setup kedua"
        );
    }

    #[test]
    fn desktop_menolak_client_mobile() {
        let conn = test_db();
        let err = apply_setup(&conn, &input("client_mobile", None, None)).unwrap_err();
        assert!(err.contains("client_mobile"), "pesan: {err}");
        assert_eq!(setup_flag(&conn), 0);
    }

    #[test]
    fn nama_toko_kosong_memakai_default_toko_saya() {
        // Nama toko tidak lagi wajib: None/kosong/spasi jatuh ke nama bawaan.
        for mode in ["standalone", "server"] {
            for nama in [None, Some(""), Some("   ")] {
                let conn = test_db();
                apply_setup(&conn, &input(mode, nama, Some("rahasia"))).unwrap();

                let tersimpan: String = conn
                    .query_row("SELECT nama_toko FROM toko WHERE id = 1", [], |r| r.get(0))
                    .unwrap();
                assert_eq!(tersimpan, "Toko Saya", "mode {mode}, nama {nama:?}");
                assert_eq!(setup_flag(&conn), 1, "mode {mode}, nama {nama:?}");
            }
        }
    }

    #[test]
    fn password_lemah_tetap_ditolak_meski_nama_toko_default() {
        for mode in ["standalone", "server"] {
            for pass in [None, Some(""), Some("12345"), Some("admin"), Some("ADMIN")] {
                let conn = test_db();
                let err = apply_setup(&conn, &input(mode, None, pass)).unwrap_err();
                assert!(err.contains("Password"), "mode {mode}, pass {pass:?}: {err}");
                assert_eq!(setup_flag(&conn), 0, "mode {mode}, pass {pass:?}");
                assert_eq!(count_rows(&conn, "toko"), 0, "mode {mode}, pass {pass:?}");
            }
        }
    }

    #[test]
    fn validasi_password() {
        assert!(validate_admin_password("12345").is_err());
        assert!(validate_admin_password("admin").is_err());
        assert!(validate_admin_password("ADMIN").is_err());
        assert!(validate_admin_password("admin123").is_ok());
        assert!(validate_admin_password("123456").is_ok());
    }

    #[test]
    fn standalone_sukses_menulis_toko_password_dan_flag() {
        let conn = test_db();
        apply_setup(&conn, &input("standalone", Some("Toko A"), Some("rahasia"))).unwrap();

        let nama: String = conn
            .query_row("SELECT nama_toko FROM toko WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(nama, "Toko A");

        let hash: String = conn
            .query_row(
                "SELECT password_hash FROM users WHERE username = 'admin'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(bcrypt::verify("rahasia", &hash).unwrap());
        assert!(!bcrypt::verify("admin", &hash).unwrap());

        let (mode, port, flag): (String, i64, i64) = conn
            .query_row(
                "SELECT mode, server_port, setup_completed FROM app_runtime_config WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(mode, "standalone");
        assert_eq!(port, 8080);
        assert_eq!(flag, 1);
    }

    #[test]
    fn server_menyimpan_port_mode_dan_identitas_server() {
        let conn = test_db();
        let mut inp = input("server", Some("Toko Server"), Some("rahasia"));
        inp.server_port = Some(9090);
        apply_setup(&conn, &inp).unwrap();

        let (mode, port): (String, i64) = conn
            .query_row(
                "SELECT mode, server_port FROM app_runtime_config WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(mode, "server");
        assert_eq!(port, 9090);

        // Server yang baru dikonfigurasi wajib langsung punya UUID untuk QR pairing.
        let server_id: Option<String> = conn
            .query_row(
                "SELECT server_instance_id FROM app_runtime_config WHERE id = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let server_id = server_id.expect("mode server harus punya server_instance_id");
        assert!(uuid::Uuid::parse_str(&server_id).is_ok(), "UUID: {server_id}");
    }

    #[test]
    fn client_pc_tidak_menulis_toko_atau_password() {
        let conn = test_db();
        let before: String = conn
            .query_row(
                "SELECT password_hash FROM users WHERE username = 'admin'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let mut inp = input("client_pc", None, None);
        inp.server_ip = Some("192.168.1.10".to_string());
        apply_setup(&conn, &inp).unwrap();

        let after: String = conn
            .query_row(
                "SELECT password_hash FROM users WHERE username = 'admin'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(before, after);
        assert_eq!(count_rows(&conn, "toko"), 0);
        assert_eq!(setup_flag(&conn), 1);
    }

    #[test]
    fn client_pc_menyimpan_server_ip_dan_port_atomik() {
        let conn = test_db();
        let mut inp = input("client_pc", None, None);
        inp.server_ip = Some("  192.168.1.10  ".to_string());
        inp.server_port = Some(9090);
        apply_setup(&conn, &inp).unwrap();

        let (mode, ip, port, flag): (String, Option<String>, i64, i64) = conn
            .query_row(
                "SELECT mode, server_ip, server_port, setup_completed
                 FROM app_runtime_config WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(mode, "client_pc");
        assert_eq!(ip.as_deref(), Some("192.168.1.10"), "IP harus ter-trim");
        assert_eq!(port, 9090);
        assert_eq!(flag, 1);
        // Data lokal Server tidak boleh ikut berubah pada Client PC.
        assert_eq!(count_rows(&conn, "toko"), 0);
    }

    #[test]
    fn client_pc_wajib_server_ip() {
        for ip in [None, Some(""), Some("   ")] {
            let conn = test_db();
            let mut inp = input("client_pc", None, None);
            inp.server_ip = ip.map(str::to_string);
            let err = apply_setup(&conn, &inp).unwrap_err();
            assert!(err.contains("IP Server"), "ip {ip:?}: {err}");

            let (mode, flag) = runtime_mode_flag(&conn);
            assert_eq!(mode, "standalone", "ip {ip:?}");
            assert_eq!(flag, 0, "ip {ip:?}");
            let server_ip: Option<String> = conn
                .query_row(
                    "SELECT server_ip FROM app_runtime_config WHERE id = 1",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(server_ip, None, "ip {ip:?}");
        }
    }

    #[test]
    fn kegagalan_di_tengah_transaksi_di_rollback() {
        let conn = test_db();
        // Paksa UPDATE users gagal SETELAH toko tersimpan, agar rollback benar-benar diuji.
        conn.execute_batch(
            "CREATE TRIGGER gagal_update_admin BEFORE UPDATE ON users
             BEGIN SELECT RAISE(ABORT, 'trigger uji'); END;",
        )
        .unwrap();

        let err = apply_setup(&conn, &input("standalone", Some("Toko A"), Some("rahasia")))
            .unwrap_err();
        assert!(err.contains("Gagal memperbarui password admin"), "pesan: {err}");

        assert_eq!(count_rows(&conn, "toko"), 0, "insert toko harus ikut rollback");
        let (mode, flag) = runtime_mode_flag(&conn);
        assert_eq!(mode, "standalone");
        assert_eq!(flag, 0, "flag tidak boleh tertinggal 1");
        let hash: String = conn
            .query_row(
                "SELECT password_hash FROM users WHERE username = 'admin'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(bcrypt::verify("admin", &hash).unwrap(), "password lama harus utuh");
    }

    #[test]
    fn mark_onboarding_tutorial_completed_sets_flag_without_touching_setup() {
        let conn = test_db();
        // Siapkan skema runtime lengkap (kolom onboarding_* ditambahkan idempotent).
        crate::db::ensure_setup_state(&conn);
        conn.execute(
            "UPDATE app_runtime_config SET setup_completed = 1 WHERE id = 1",
            [],
        )
        .unwrap();

        let before: i64 = conn
            .query_row(
                "SELECT onboarding_tutorial_completed FROM app_runtime_config WHERE id = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(before, 0, "flag tutorial harus mulai dari 0");

        mark_onboarding_tutorial_completed_db(&conn).unwrap();

        let (tutorial, setup): (i64, i64) = conn
            .query_row(
                "SELECT onboarding_tutorial_completed, setup_completed
                 FROM app_runtime_config WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(tutorial, 1, "tutorial harus ditandai selesai");
        assert_eq!(setup, 1, "setup_completed tidak boleh berubah");
    }

    #[test]
    fn dismiss_checklist_menandai_tanpa_mengubah_setup_completed() {
        let conn = test_db();
        db::ensure_setup_state(&conn);

        // Kasus 1: setup sudah selesai → hanya checklist yang berubah.
        conn.execute(
            "UPDATE app_runtime_config SET setup_completed = 1 WHERE id = 1",
            [],
        )
        .unwrap();
        dismiss_setup_checklist_db(&conn).unwrap();
        let (setup, dismissed): (i64, i64) = conn
            .query_row(
                "SELECT setup_completed, setup_checklist_dismissed
                 FROM app_runtime_config WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(setup, 1);
        assert_eq!(dismissed, 1);

        // Kasus 2: setup belum selesai → dismiss tidak boleh menyelesaikan wizard.
        conn.execute(
            "UPDATE app_runtime_config
             SET setup_completed = 0, setup_checklist_dismissed = 0 WHERE id = 1",
            [],
        )
        .unwrap();
        dismiss_setup_checklist_db(&conn).unwrap();
        let (setup, dismissed): (i64, i64) = conn
            .query_row(
                "SELECT setup_completed, setup_checklist_dismissed
                 FROM app_runtime_config WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(setup, 0);
        assert_eq!(dismissed, 1);
    }

    #[test]
    fn reset_client_pc_menolak_selama_antrean_belum_terminal() {
        for status in ["PENDING_SYNC", "SYNCING", "FAILED"] {
            let conn = client_pc_db();
            insert_queue(&conn, "tx-1", status);

            let err = reset_client_pc_device_config_db(&conn, false).unwrap_err();
            assert!(err.contains("1 transaksi"), "status {status}: {err}");
            assert!(err.contains("belum tersinkron"), "status {status}: {err}");

            // Penolakan tidak boleh mengubah apa pun.
            let (mode, flag) = runtime_mode_flag(&conn);
            assert_eq!(mode, "client_pc", "status {status}");
            assert_eq!(flag, 1, "status {status}");
            assert_eq!(count_rows(&conn, "offline_tx_queue"), 1, "status {status}");
            assert_eq!(count_rows(&conn, "produk"), 1, "status {status}");
            assert_eq!(count_rows(&conn, "kategori"), 1, "status {status}");
        }
    }

    #[test]
    fn reset_client_pc_paksa_menghapus_antrean_dan_cache() {
        let conn = client_pc_db();
        insert_queue(&conn, "tx-1", "PENDING_SYNC");

        reset_client_pc_device_config_db(&conn, true).unwrap();

        assert_eq!(count_rows(&conn, "offline_tx_queue"), 0, "antrean wajib kosong");
        for table in [
            "produk",
            "kategori",
            "toko",
            "pajak_setting",
            "nomor_settings",
        ] {
            assert_eq!(count_rows(&conn, table), 0, "cache {table} harus kosong");
        }

        let (mode, ip, paired, secret, token, expires, cached, synced, flag): (
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            i64,
        ) = conn
            .query_row(
                "SELECT mode, server_ip, paired_server_name, device_secret, session_token,
                        session_expires_at, cached_user_json, last_catalog_sync_at,
                        setup_completed
                 FROM app_runtime_config WHERE id = 1",
                [],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                        r.get(8)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(mode, "standalone");
        assert_eq!(ip, None);
        assert_eq!(paired, None);
        assert_eq!(secret, None);
        assert_eq!(token, None);
        assert_eq!(expires, None);
        assert_eq!(cached, None);
        assert_eq!(synced, None);
        assert_eq!(flag, 0, "wizard Phase 1 harus muncul lagi");
    }

    #[test]
    fn reset_client_pc_lolos_saat_antrean_hanya_selesai() {
        let conn = client_pc_db();
        insert_queue(&conn, "tx-1", "SYNCED");

        reset_client_pc_device_config_db(&conn, false).unwrap();

        // Baris terminal tidak boleh hilang tanpa konfirmasi paksa.
        assert_eq!(count_rows(&conn, "offline_tx_queue"), 1);
        assert_eq!(count_rows(&conn, "produk"), 0, "cache tetap dibersihkan");
        let (mode, flag) = runtime_mode_flag(&conn);
        assert_eq!(mode, "standalone");
        assert_eq!(flag, 0);
    }

    #[test]
    fn standalone_sukses_menyimpan_security_questions_admin() {
        let conn = test_db();
        let mut inp = input("standalone", Some("Toko A"), Some("rahasia"));
        inp.security_questions = Some(vec![
            SecurityQuestionInput {
                pertanyaan: "  Siapa nama hewan peliharaan pertama?  ".to_string(),
                jawaban: "  Doggo  ".to_string(),
            },
            SecurityQuestionInput {
                pertanyaan: "Apa makanan favorit?".to_string(),
                jawaban: "Pizza".to_string(),
            },
        ]);
        apply_setup(&conn, &inp).unwrap();

        // Pertanyaan tersimpan ter-trim, jawaban lowercase, urutan 1..2.
        let stored = get_security_questions_internal(&conn, admin_id(&conn)).unwrap();
        assert_eq!(stored.len(), 2);
        assert_eq!(stored[0].pertanyaan, "Siapa nama hewan peliharaan pertama?");
        assert_eq!(stored[0].jawaban, "doggo");
        assert_eq!(stored[0].urutan, 1);
        assert_eq!(stored[1].pertanyaan, "Apa makanan favorit?");
        assert_eq!(stored[1].jawaban, "pizza");
        assert_eq!(stored[1].urutan, 2);

        // Password admin baru tetap terverifikasi.
        let hash = admin_hash(&conn);
        assert!(bcrypt::verify("rahasia", &hash).unwrap());
        assert_eq!(setup_flag(&conn), 1);
    }

    #[test]
    fn security_questions_kosong_ditolak_atomik() {
        for questions in [None, Some(vec![])] {
            let conn = test_db();
            let mut inp = input("standalone", Some("Toko A"), Some("rahasia"));
            inp.security_questions = questions;
            let err = apply_setup(&conn, &inp).unwrap_err();
            assert!(
                err.contains("Admin wajib memiliki minimal 1 pertanyaan keamanan"),
                "pesan: {err}"
            );

            assert_eq!(setup_flag(&conn), 0, "flag harus tetap 0");
            assert_eq!(count_rows(&conn, "toko"), 0, "toko tidak boleh tertulis");
            assert_eq!(count_rows(&conn, "security_questions"), 0);
            let hash = admin_hash(&conn);
            assert!(bcrypt::verify("admin", &hash).unwrap(), "password lama harus utuh");
        }
    }

    #[test]
    fn security_questions_tidak_valid_ditolak_atomik() {
        let kasus = [
            SecurityQuestionInput {
                pertanyaan: "Pertanyaan?".to_string(),
                jawaban: "   ".to_string(),
            },
            SecurityQuestionInput {
                pertanyaan: "   ".to_string(),
                jawaban: "Jawaban".to_string(),
            },
        ];
        for bad in kasus {
            let conn = test_db();
            let mut inp = input("standalone", Some("Toko A"), Some("rahasia"));
            inp.security_questions = Some(vec![bad]);
            let err = apply_setup(&conn, &inp).unwrap_err();
            assert!(
                err.contains("Pertanyaan dan jawaban tidak boleh kosong"),
                "pesan: {err}"
            );

            assert_eq!(setup_flag(&conn), 0);
            assert_eq!(count_rows(&conn, "toko"), 0);
            assert_eq!(count_rows(&conn, "security_questions"), 0);
            let hash = admin_hash(&conn);
            assert!(bcrypt::verify("admin", &hash).unwrap(), "password lama harus utuh");
        }
    }

    #[test]
    fn lebih_dari_tiga_security_questions_ditolak() {
        let conn = test_db();
        let questions: Vec<SecurityQuestionInput> = (0..4)
            .map(|i| SecurityQuestionInput {
                pertanyaan: format!("Q{i}"),
                jawaban: format!("A{i}"),
            })
            .collect();
        let mut inp = input("standalone", Some("Toko A"), Some("rahasia"));
        inp.security_questions = Some(questions);
        let err = apply_setup(&conn, &inp).unwrap_err();
        assert!(err.contains("Maksimal 3 pertanyaan keamanan"), "pesan: {err}");

        assert_eq!(setup_flag(&conn), 0);
        assert_eq!(count_rows(&conn, "toko"), 0);
        assert_eq!(count_rows(&conn, "security_questions"), 0);
    }

    #[test]
    fn client_pc_mengabaikan_security_questions() {
        let conn = test_db();
        let mut inp = input("client_pc", None, None);
        inp.server_ip = Some("192.168.1.10".to_string());
        inp.security_questions = None;
        apply_setup(&conn, &inp).unwrap();

        assert_eq!(setup_flag(&conn), 1);
        assert_eq!(
            count_rows(&conn, "security_questions"),
            0,
            "Client PC tidak boleh menulis pertanyaan keamanan lokal"
        );
        let hash = admin_hash(&conn);
        assert!(bcrypt::verify("admin", &hash).unwrap());
    }
}
