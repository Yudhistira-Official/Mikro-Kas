# Design Document & Implementation Plan: Informasi Toko, Mobile UI, dan Client–Server LAN

- **Status:** Revisi Putaran #1 (Siap EGM Goldfish Review Ulang)
- **Repositori Target:** `C:\Users\Yudhis\Documents\CodeProject\Mikro-Kas`
- **Dokumen Terkait:**
  - PRD: [lan-mobile-store-ui-prd.md](../prd/lan-mobile-store-ui-prd.md)
  - Architecture: [lan-mobile-store-ui-architecture.md](../architecture/lan-mobile-store-ui-architecture.md)

---

## 1. Skema Database SQLite (`044_lan_client_server.sql` & `db.rs`)

Migrasi terakhir saat ini adalah `043_toko_qris_foto.sql` (catatan: `db.rs` tidak meng-`include_str!` file `043_toko_qris_foto.sql` karena kolomnya sudah ditangani `ensure_column`; **jangan** tambahkan `include_str!` untuk `043`). Migrasi baru `src-tauri/migrations/044_lan_client_server.sql` hanya berisi DDL tabel/indeks yang berdiri sendiri:

```sql
-- 1. Konfigurasi mode runtime aplikasi (1 baris, id = 1)
CREATE TABLE IF NOT EXISTS app_runtime_config (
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
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

-- 2. Token pairing QR sekali pakai (hanya dipakai di mode Server)
CREATE TABLE IF NOT EXISTS lan_pairing_tokens (
    token_hash TEXT PRIMARY KEY,
    created_by_user_id INTEGER,
    expires_at TEXT NOT NULL,
    used_at TEXT,
    used_by_device_id TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

-- 3. Daftar perangkat Client yang terhubung ke Server
CREATE TABLE IF NOT EXISTS lan_paired_devices (
    device_id TEXT PRIMARY KEY,
    device_name TEXT NOT NULL,
    device_type TEXT NOT NULL CHECK (device_type IN ('client_pc', 'client_mobile')),
    device_secret_hash TEXT,
    last_ip TEXT,
    last_seen_at TEXT NOT NULL DEFAULT (datetime('now')),
    revoked_at TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

-- 4. Sesi autentikasi LAN (Bearer token disimpan sebagai SHA-256 hash)
CREATE TABLE IF NOT EXISTS lan_sessions (
    token_hash TEXT PRIMARY KEY,
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    device_id TEXT NOT NULL,
    device_type TEXT NOT NULL CHECK (device_type IN ('client_pc', 'client_mobile')),
    role TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    revoked_at TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

-- 5. Antrean transaksi offline pada Client PC
CREATE TABLE IF NOT EXISTS offline_tx_queue (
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
);

CREATE INDEX IF NOT EXISTS idx_offline_tx_queue_status
    ON offline_tx_queue(status, created_at);
```

### Urutan Inisialisasi Wajib di `src-tauri/src/db.rs`
1. Jalankan `include_str!("../migrations/044_lan_client_server.sql")` (tanpa mengubah atau meng-include `043_toko_qris_foto.sql`).
2. Jalankan `ensure_column` pada tabel `transaksi`:
   - `ensure_column(&conn, "transaksi", "client_tx_uuid", "TEXT");`
   - `ensure_column(&conn, "transaksi", "source_device_id", "TEXT");`
   - `ensure_column(&conn, "transaksi", "stock_warning", "INTEGER NOT NULL DEFAULT 0");`
   - **Tepat setelah `ensure_column` di atas** (bukan di dalam `044_lan_client_server.sql`), jalankan:
     ```sql
     CREATE UNIQUE INDEX IF NOT EXISTS idx_transaksi_client_tx_uuid
         ON transaksi(client_tx_uuid) WHERE client_tx_uuid IS NOT NULL;
     ```
   - Jalankan juga `ensure_column` defensif untuk kolom baru di `app_runtime_config` (`device_secret`, `cached_user_json`, `session_expires_at`) dan `lan_paired_devices` (`device_secret_hash`).
3. Jalankan `ensure_runtime_config(&conn)` untuk seeding baris `id = 1` jika belum ada:
   - `mode = 'standalone'`, `server_port = 8080`, `device_id = Uuid::new_v4().to_string()`, `device_name = hostname` (fallback `"MikroKas-Device"`).
4. **Aktivasi WAL dinamis (khusus desktop `#[cfg(not(target_os = "android"))]`)**:
   - Di akhir `init_db`, jika `app_runtime_config.mode == "server"`, jalankan `PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA busy_timeout=5000;`.
   - Di `set_runtime_mode("server", ...)`, jalankan pragma WAL yang sama saat berpindah ke mode `server`.
5. **Catatan Kolom `no_nota`:** Tabel `transaksi` **tidak memiliki kolom fisik `no_nota`**. Pada semua query monitoring (`GET /api/monitoring/transactions` dan `GET /api/monitoring/transactions/:id`), `no_nota` wajib dihitung via window function:
   `ROW_NUMBER() OVER (PARTITION BY strftime('%Y-%m', t.tanggal) ORDER BY t.id ASC) AS no_nota` (selaras dengan `src-tauri/src/commands/transaksi_cmd.rs:308`).

---

## 2. Kontrak REST API & WebSocket Server (`src-tauri/src/lan_server/`)

Semua endpoint REST berada di bawah prefix `/api`, mengembalikan JSON konsisten, dan memakai status HTTP standar (`200`, `201`, `400`, `401`, `403`, `404`, `429`, `500`).
**Standar Nilai `metode_bayar`:** Wajib huruf kecil sesuai `CHECK` constraint `001_init.sql`: `"tunai" | "qris" | "transfer" | "lainnya"`.

### 2.1. Endpoint Publik (Tanpa Bearer Token)

| Method & Path | Request Body | Response Sukses (`200`) | Keterangan |
| :--- | :--- | :--- | :--- |
| `GET /api/health` | — | `{ "status": "ok", "app": "mikrokas", "version": "4.0.0", "store_name": "...", "server_time": "ISO8601" }` | Dipakai Client PC saat **Uji Koneksi & Simpan** dan deteksi online/offline. |
| `GET /api/catalog/public` | — (opsional `?limit=`, default & maks `2000`) | `{ "synced_at": "ISO8601", "toko": { "nama_toko": "..." }, "produk": [{ "id": 1, "nama": "...", "sku": "...", "skus": ["..."], "satuan": "pcs", "harga_jual": 15000, "harga_diskon": 0, "diskon_berlaku_sampai": null, "harga_efektif": 15000 }], "has_more": false }` | Cek Harga pra-login. Tanpa Bearer token; field minimal (tanpa `harga_beli`/`stok`/data pelanggan). Gerbang `ensure_setup_completed` (`503` bila belum setup), tolak peer non-LAN atau tunnel aktif (`403`), throttle `120` request/60 detik per IP (`429` + `Retry-After`), `limit` maks `2000` + `has_more`. |
| `POST /api/pairing/verify` | `{ "pairing_token": "pr_...", "device_id": "uuid", "device_name": "HP Admin Budi" }` | `{ "paired": true, "device_secret": "ds_...", "store_name": "...", "server_version": "4.0.0" }` | Memvalidasi token (belum dipakai & belum kedaluwarsa 5 menit), menandai `used_at`, menerbitkan `device_secret` acak 256-bit, menyimpan `SHA-256(device_secret)` di `lan_paired_devices.device_secret_hash` (dengan `revoked_at = NULL`), dan mengembalikan `device_secret`. Tidak menerbitkan sesi login. |
| `POST /api/auth/login` | `{ "username": "...", "password": "...", "device_id": "uuid", "device_name": "Kasir 1", "device_type": "client_pc" \| "client_mobile", "device_secret": "ds_..." \| null }` | `{ "token": "mk_...", "expires_at": "ISO8601", "user": { "id": 1, "username": "...", "nama_lengkap": "...", "role": "..." } }` | Wajib `username + password` (verifikasi bcrypt terhadap `users`; `kasir_pin` tidak dipakai di endpoint ini). Untuk `client_mobile`: **wajib** memvalidasi `device_id` ada di `lan_paired_devices`, `SHA-256(device_secret)` cocok dengan `device_secret_hash`, `revoked_at IS NULL`, dan `role IN ('admin', 'supervisor')` — tolak `403 Forbidden` bila salah satu gagal. Untuk `client_pc`: izinkan `kasir`, `admin`, `supervisor` dan upsert perangkat ke `lan_paired_devices`. |

### 2.2. Endpoint Terautentikasi (`Authorization: Bearer <token>`)

| Method & Path | Role Diizinkan | Request / Query | Response Sukses |
| :--- | :--- | :--- | :--- |
| `POST /api/auth/logout` | Semua | — | `{ "logged_out": true }` (mencabut `lan_sessions.revoked_at = datetime('now')`). |
| `GET /api/catalog/sync` | `kasir`, `admin`, `supervisor` | `?since=ISO8601` (opsional) | `{ "synced_at": "...", "toko": { "nama_toko": "...", "alamat": "...", "telepon": "...", "email": "...", "website": "...", "npwp": "...", "deskripsi": "...", "qris_statis": "...", "logo_base64": "..." \| null }, "kategori": [...], "produk": [...] }` — **Catatan:** Path filesystem lokal Server (`logo_path`, `qris_foto_path`) **dikecualikan** dari respons; `logo_base64` hanya disertakan bila file logo ada & ukuran `<= 200 KB` (lalu di-cache lokal di Client). |
| `POST /api/transactions` | `kasir`, `admin`, `supervisor` | `{ "client_tx_uuid": "uuid-v4", "items": [{ "produk_id": 1, "qty": 2, "satuan_pilihan": null }], "metode_bayar": "tunai", "catatan": null, "dibayar": 50000, "diskon_nominal": 0, "pajak_nominal": 0, "biaya_layanan": 0, "ongkir": 0, "customer_id": null, "sales_id": null }` | `{ "transaksi_id": 123, "total": 45000, "already_synced": false, "stock_warning": false }` + memancarkan event WS. Handler wajib menormalisasi `metode_bayar.trim().to_ascii_lowercase()` dan memvalidasi terhadap `["tunai", "qris", "transfer", "lainnya"]` (`400 Bad Request` bila tidak dikenal). Memakai helper internal khusus LAN dengan izin stok negatif + `stock_warning = 1` tanpa melonggarkan validasi ketat pada `buat_transaksi_penjualan` lokal. |
| `GET /api/monitoring/summary` | `admin`, `supervisor` | `?tanggal=YYYY-MM-DD` (default hari ini) | `{ "tanggal": "...", "total_penjualan": 0, "jumlah_transaksi": 0, "metode_bayar": [{ "metode": "tunai", "jumlah": 5, "total": 120000 }], "low_stock_count": 3, "out_of_stock_count": 1 }` |
| `GET /api/monitoring/transactions` | `admin`, `supervisor` | `?tanggal=YYYY-MM-DD&kasir_id=&limit=50&offset=0` | `{ "items": [{ "id": 1, "no_nota": 10, "total": 45000, "metode_bayar": "tunai", "kasir_nama": "Siti", "source_device_id": "pc-1", "stock_warning": false, "created_at": "..." }], "total": 12 }` (`no_nota` via window function `ROW_NUMBER()`). |
| `GET /api/monitoring/transactions/:id` | `admin`, `supervisor` | — | `TransaksiDetail` (`header` dengan `no_nota` via `ROW_NUMBER()` + `items[]`). |
| `GET /api/monitoring/low-stock` | `admin`, `supervisor` | `?limit=100` | `{ "items": [{ "id": 1, "nama": "...", "sku": "...", "stok": 2, "stok_minimum": 5, "status": "menipis" \| "habis" }] }` |

### 2.3. WebSocket Realtime (`GET /ws/events`)
- **Autentikasi:** Wajib menggunakan header `Authorization: Bearer <token>` pada HTTP Upgrade request (query `?token=` **tidak digunakan**). Middleware memverifikasi hash token di `lan_sessions` (`revoked_at IS NULL`, belum kedaluwarsa), memastikan perangkat belum dicabut di `lan_paired_devices`, dan memastikan role `admin` atau `supervisor` sebelum upgrade WebSocket.
- **Registry & Revokasi Paksa:** Setiap koneksi WS aktif didaftarkan pada `WsClientRegistry` berdasarkan `device_id`. Saat `revoke_paired_device(device_id)` dipanggil, server mengirim close frame dan memutus task WS milik `device_id` tersebut seketika.
- **Format Pesan Server -> Client (JSON):**
  ```json
  {
    "type": "transaction.created",
    "timestamp": "2026-12-02T16:30:00+08:00",
    "data": {
      "transaksi_id": 123,
      "total": 45000,
      "metode_bayar": "qris",
      "kasir_nama": "Kasir 1",
      "source_device_id": "pc-kasir-01",
      "stock_warning": false
    }
  }
  ```
- **Event Lain:** `stock.updated` (saat stok produk menyentuh `<= stok_minimum` atau `<= 0`), `ping` setiap 30 detik.

---

## 3. Kontrak Command Tauri IPC Baru (`src-tauri/src/commands/`)

### 3.1. `lan_server_cmd.rs` (Server & Konfigurasi Mode)
- `get_runtime_config() -> RuntimeConfig`
- `set_runtime_mode(mode: String, server_port: Option<u16>) -> RuntimeConfig` (saat `mode == "server"` di desktop, jalankan juga `PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA busy_timeout=5000;`)
- `get_lan_server_status() -> LanServerStatus` (`running`, `port`, `local_ips: Vec<String>`, `primary_ip`, `connected_ws_clients`, `paired_devices_count`)
- `start_lan_server(port: Option<u16>) -> LanServerStatus`
- `stop_lan_server() -> LanServerStatus`
- `generate_pairing_qr(server_ip: Option<String>) -> PairingQrResponse` (`payload_json`, `qr_png_base64`, `expires_at`, `ttl_seconds: 300`, `server_ip`, `port`):
  - Jika `server_ip` diisi, gunakan IP tersebut (setelah validasi ada di `local_ips` atau format IPv4 valid); jika `None`, gunakan `primary_ip`.
  - **Wajib menginvalidasi token aktif lama** sebelum insert token baru: `UPDATE lan_pairing_tokens SET used_at = datetime('now') WHERE used_at IS NULL`.
- `list_paired_devices() -> Vec<PairedDevice>`
- `revoke_paired_device(device_id: String) -> ()`:
  - Atomik: (1) `UPDATE lan_paired_devices SET revoked_at = datetime('now') WHERE device_id = ?1`, (2) `UPDATE lan_sessions SET revoked_at = datetime('now') WHERE device_id = ?1 AND revoked_at IS NULL`, (3) kirim sinyal pemutusan paksa ke `WsClientRegistry` untuk `device_id` tersebut.

### 3.2. `lan_client_cmd.rs` (Client PC & Client Mobile)
- `test_and_save_server_connection(server_ip: String, port: u16, mode: String) -> ServerHealthResponse`
- `verify_mobile_pairing_qr(payload_json: String, device_name: Option<String>) -> PairingVerifyResponse` (menyimpan `server_ip`, `server_port`, `paired_server_name`, dan `device_secret` ke `app_runtime_config`)
- `lan_login(username: String, password: String) -> LanLoginResponse`:
  - Mengirim `username`, `password`, `device_id`, `device_name`, `device_type`, dan `device_secret` (dari `app_runtime_config`) ke `POST /api/auth/login`.
  - Saat sukses: menyimpan `session_token`, `cached_user_json`, dan `session_expires_at` ke `app_runtime_config`, serta **menghidrasi `AuthState` Rust** dengan user hasil login.
- `lan_logout() -> ()`:
  - Memanggil `POST /api/auth/logout` (best-effort bila online), memutus koneksi WS monitoring, membersihkan `AuthState` Rust, serta mengosongkan `session_token`, `cached_user_json`, dan `session_expires_at` di `app_runtime_config`.
- `disconnect_lan_server() -> ()` (memanggil `lan_logout`, lalu menghapus `server_ip`, `device_secret`, dan `paired_server_name` di `app_runtime_config`)
- `sync_catalog_from_server() -> CatalogSyncSummary` (menyimpan kategori & produk ke SQLite lokal menggunakan `INSERT INTO ... ON CONFLICT(id) DO UPDATE SET ...`, **dilarang** memakai `INSERT OR REPLACE`; jika `logo_base64` ada, simpan ke `app_data_dir/store_photos/synced_logo.png` dan update `toko.logo_path` lokal)
- `submit_client_transaction(input: ClientTransactionInput) -> ClientTransactionResult`:
  - Kontrak tunggal transaksi untuk `client_pc`. Field `ClientTransactionInput`: `items`, `metode_bayar` (dinormalisasi lowercase), `catatan`, `dibayar`, `diskon_nominal`, `pajak_nominal`, `biaya_layanan`, `ongkir`, `customer_id`, `sales_id`.
  - Membuat `client_tx_uuid` (UUID v4), mencoba kirim `POST /api/transactions`; jika jaringan gagal/timeout, simpan ke `offline_tx_queue` berstatus `PENDING_SYNC` dan kembalikan `queued_offline: true`.
- `get_offline_queue_status() -> OfflineQueueStatus` (`pending_count`, `failed_count`, `items`)
- `trigger_offline_sync() -> SyncBatchResult` (memproses FIFO; error `4xx` non-auth menandai item `FAILED` tanpa memblokir item `PENDING_SYNC` berikutnya; `401`/`403` menghentikan batch dan melaporkan butuh login ulang)
- `fetch_monitoring_summary(tanggal: Option<String>) -> MonitoringSummary`
- `fetch_monitoring_transactions(tanggal: Option<String>, kasir_id: Option<i64>) -> MonitoringTransactionsPage`
- `fetch_monitoring_transaction_detail(transaksi_id: i64) -> TransaksiDetail`
- `fetch_monitoring_low_stock() -> Vec<LowStockItem>`
- `connect_monitoring_ws() -> ()` & `disconnect_monitoring_ws() -> ()` (memakai `tokio-tungstenite` + `futures-util` dengan header `Authorization: Bearer <token>`, meneruskan event ke frontend via Tauri event `lan-event` dan status via `lan-ws-status`)

---

## 4. Penambahan Crate Rust & Konfigurasi Android

### 4.1. `src-tauri/Cargo.toml`
- **Dependensi lintas target (`[dependencies]`):**
  - `tokio = { version = "1", features = ["rt-multi-thread", "macros", "sync", "time", "net"] }`
  - `reqwest = { version = "0.12", default-features = false, features = ["json", "rustls-tls"] }`
  - `tokio-tungstenite = "0.24"`
  - `futures-util = "0.3"` (dibutuhkan bersama `tokio-tungstenite` untuk `StreamExt`/`SinkExt`)
  - `local-ip-address = "0.6"` (deteksi IPv4 LAN aktif non-loopback)
  - `uuid = { version = "1", features = ["v4"] }`
  - `sha2 = "0.10"` (hashing token pairing, `device_secret`, & sesi)
- **Dependensi khusus desktop (`[target.'cfg(not(target_os = "android"))'.dependencies]`):**
  - `axum = { version = "0.7", features = ["ws"] }`
  - `tower-http = { version = "0.5", features = ["cors"] }`

### 4.2. Konfigurasi Keamanan Jaringan Android (`src-tauri/gen/android/...`)
- Seluruh permintaan HTTP/WS LAN dari HP Admin dieksekusi oleh socket native Rust (`reqwest` + `tokio-tungstenite`), yang tidak dibatasi oleh Android WebView `NetworkSecurityPolicy`. Media toko (`logo_base64 <= 200 KB`) di-cache secara lokal sebelum ditampilkan via `convertFileSrc`, sehingga WebView Android tidak pernah memanggil URL `http://192.168.x.x` secara langsung.
- Buat `src-tauri/gen/android/app/src/main/res/xml/network_security_config.xml` dengan kebijakan ketat (tanpa cleartext global):
  ```xml
  <?xml version="1.0" encoding="utf-8"?>
  <network-security-config>
      <base-config cleartextTrafficPermitted="false" />
  </network-security-config>
  ```
- Perbarui `src-tauri/gen/android/app/src/main/AndroidManifest.xml` menambahkan `android:networkSecurityConfig="@xml/network_security_config"` pada elemen `<application>` (menjaga WebView tetap ketat di build Debug maupun Release).

---

## 5. Spesifikasi UI/UX & Referensi Stitch MCP

### 5.1. Referensi Mockup Stitch MCP (Terverifikasi dari `@Frontend Designer`)

- **Stitch Project:** `projects/14108754635068754822` (*MikroKas v2 - Informasi Toko, Mobile & Client-Server*)
- **Design Token Utama:** Background `#F8FAFC`, Surface Card `#FFFFFF`, Border `#E2E8F0`, Primary `#3B82F6` (hover `#2563EB`), Success `#10B981`, Warning `#F59E0B`, Error `#EF4444`, Text `#1E293B` / `#64748B`, Font `Inter`, Radius `8px–12px`.

| Halaman / Modul UI | File Target | Stitch Project ID | Stitch Screen ID | Status |
| :--- | :--- | :--- | :--- | :--- |
| **Redesign Informasi Toko — Desktop** | `src/pages/Profile.jsx` | `projects/14108754635068754822` | `fc3edc7cecee4f17be9e7a80a473f87d` | Selesai & terverifikasi (`2560×2770`) |
| **Redesign Informasi Toko — Mobile** | `src/pages/Profile.jsx` | `projects/14108754635068754822` | `a6c9ac6628e542b4a6704af10aed25c2` | Selesai & terverifikasi (`780×4796`) |
| **Sistem UI Mobile-Compatible** | `src/layouts/MobileLayout.jsx`, `src/components/PageKit.jsx`, `src/styles/global.css` | `projects/14108754635068754822` | `4b8ebe1ab3f941ab85459ed39c396751` | Selesai & terverifikasi (`780×2796`) |
| **Konfigurasi Server & Sinkronisasi (Client PC)** | `src/components/lan/ServerConfigModal.jsx`, `src/pages/Transaksi.jsx` | `projects/14108754635068754822` | `4ee9fe08c91b475ca8602de3409a076b` | Selesai & terverifikasi (`2560×3168`) |
| **Dashboard Monitoring & Scan QR (HP Admin)** | `src/pages/MobileMonitoring.jsx`, `src/pages/MobilePairing.jsx` | `projects/14108754635068754822` | `84044ce86c1046639b5e4733e91181cc` | Selesai & terverifikasi (`780×3322`) |
| **Panel Server & QR Pairing** | `src/pages/LanNetwork.jsx` | `projects/14108754635068754822` | `4850987ae08d44849622a91022e83915` | Selesai & terverifikasi (`2560×3602`) |

### 5.2. Redesign `src/pages/Profile.jsx`
- Mempertahankan **100% state & kontrak IPC eksisting**: `get_toko`, `save_toko`, `save_toko_foto`, `save_toko_logo`, `clear_toko_logo`, validasi file gambar maks 2MB, serta `window.dispatchEvent(new Event("toko-saved"))`.
- Mengganti inline style grid 2 kolom (`gridTemplateColumns: "1fr 1fr"`) dengan kelas CSS responsif (`.profile-grid`, `.profile-form-row`) yang otomatis menjadi 1 kolom di `< 768px`.
- Mengelompokkan 10 field ke dalam kartu terstruktur sesuai mockup Stitch:
  1. **Brand & Identitas:** `logo_path` (preview 88×88 + ganti/hapus), `nama_toko`, `deskripsi`.
  2. **Kontak & Legalitas:** `alamat`, `telepon`, `email`, `website`, `npwp`.
  3. **Pembayaran QRIS Statis:** `qris_statis`, `qris_foto_path` (preview + upload).

### 5.3. Kompatibilitas Mobile (`usePlatform.js`, `MobileLayout.jsx`, `global.css`, `PageKit.jsx`, `App.jsx`)
- **`src/layouts/usePlatform.js`:**
  - `export function usePlatform()` **tetap mengembalikan string primitif `"mobile" | "desktop"`** (kompatibel 100% dengan `App.jsx`).
  - `export function usePlatformInfo()` mengembalikan objek `{ platform, isMobileViewport, isTouchDevice }`.
  - Deteksi `isMobileUA = /android|iphone|ipad|ipod|mobile/i.test(navigator.userAgent)` dan listener `window.matchMedia("(max-width: 767px)")` reaktif. *(Catatan: `tauri.conf.json` menetapkan `minWidth: 900` pada jendela desktop Tauri, sehingga mode mobile pada viewport `< 768px` berlaku pada Android/iOS, tablet sempit, dan browser dev.)*
- **`src/layouts/MobileLayout.jsx` & `src/App.jsx`:**
  - Pindahkan tombol user + logout dari `div` fixed di `App.jsx` ke dalam header/drawer `MobileLayout.jsx`.
  - Mode `standalone` / `server` / `client_pc` di mobile: bottom nav 4 tab (`Dashboard`, `Kasir`, `QRIS` atau `Produk`, `Lainnya`/`Menu`) dengan tombol `Lainnya` membuka *bottom-sheet drawer* berisi seluruh menu yang diizinkan `canAccessPath()` + aksi Keluar. **Pastikan rute `/qris`, `/qris-setup`, dan `/qris-profil` tetap bekerja saat `mode === "standalone"` dan `platform === "mobile"`.**
  - Mode `client_mobile`: bottom nav khusus Admin (`Ringkasan`, `Riwayat`, `Stok`, `Server`).
- **`src/styles/global.css` & `src/components/PageKit.jsx`:**
  - Tambah `@media (max-width: 767px)` untuk `.sales-table-wrap { overflow-x: auto; -webkit-overflow-scrolling: touch; }`, `.sales-page__header` vertikal, `.modal-content` & `.sales-form-modal` full-width (`max-height: 90dvh; overflow-y: auto;`), target sentuh `>= 44px`, dan `safe-area-inset-bottom` pada `.bottom-nav` & `main`.

### 5.4. State Machine Startup, Routing Unauthenticated (`App.jsx`) & Alur UI Client–Server LAN

#### A. State Machine Startup & Routing Unauthenticated (`src/App.jsx`)
1. **Saat mount `App.jsx`:** Panggil `get_runtime_config()` **lebih dulu** sebelum memutuskan rute unauthenticated.
   - Jika `mode === "standalone"` atau `mode === "server"`: perilaku eksisting (`get_current_user()` -> jika `null`, kunci ke `/login`).
   - Jika `mode === "client_mobile"`:
     - Bila `server_ip` kosong -> render langsung **`MobilePairing`** (Scan QR) **sebelum `/login`**.
     - Bila `server_ip` terisi (sudah paired) tetapi belum ada sesi aktif (`currentUser === null`) -> arahkan ke **`Login` (mode LAN Admin)** yang memanggil `lan_login(username, password)`.
     - Bila sudah login -> jalankan `connect_monitoring_ws()` dan tampilkan `MobileMonitoring`.
   - Jika `mode === "client_pc"`:
     - Bila `server_ip` kosong -> tampilkan **`ServerConfigModal`** di atas/sebelum `Login`.
     - Bila `server_ip` terisi tetapi `GET /api/health` gagal saat startup:
       - Jika `cached_user_json` valid dan `session_expires_at` belum kedaluwarsa -> izinkan masuk mode **Kasir Offline** (menghidrasi sesi dari cache lokal) sambil menampilkan banner **Offline** & tombol **Perbarui IP Server**.
       - Jika tidak ada sesi valid -> tampilkan modal **Perbarui IP Server** (terisi IP & port lama) di atas/sebelum `Login`.
     - Bila `server_ip` sehat & `currentUser === null` -> tampilkan **`Login` (mode LAN Kasir)** yang memanggil `lan_login(username, password)` lalu `sync_catalog_from_server()`.
2. **Logout (`handleLogout` di `App.jsx`):**
   - Jika `mode === "client_pc"` atau `mode === "client_mobile"`: panggil `invoke("lan_logout")` (dan `invoke("disconnect_monitoring_ws")` untuk `client_mobile`), lalu arahkan ke `/login`.
   - Jika `mode === "standalone"` atau `mode === "server"`: tetap panggil `invoke("logout_user")`.

#### B. Menu & Layar LAN
- **Menu Server (`src/pages/LanNetwork.jsx` & rute `/jaringan`, khusus peran `admin`):**
  - Pilihan mode aplikasi (`Standalone`, `Server LAN`, `Client PC Kasir`, `Client Mobile Admin`).
  - Saat mode `Server LAN`: status aktif/nonaktif, dropdown pilih IPv4 LAN aktif (dari `local_ips`, default `primary_ip`) + port + tombol Salin, tombol **Hubungkan Perangkat Mobile (QR Pairing)** yang memanggil `generate_pairing_qr(selectedIp)`, hitung mundur 5 menit, tombol **Refresh QR**, dan daftar perangkat terhubung dengan tombol **Putuskan** (`revoke_paired_device`).
- **Client PC (`src/components/lan/ServerConfigModal.jsx`, `src/pages/Login.jsx`, `src/pages/Transaksi.jsx`):**
  - Modal **Konfigurasi Server** / **Perbarui IP Server** (`server_ip` + `port` + **Uji Koneksi & Simpan**).
  - Checkout pada `mode === "client_pc"` memanggil `submit_client_transaction` (meneruskan `diskon_nominal`, `customer_id`, `sales_id`, `metode_bayar` huruf kecil).
  - Status bar di `DesktopLayout` / `Transaksi.jsx`: badge `Online (IP:Port)` atau `Offline — N menunggu sinkronisasi` + badge `M gagal` (`failed_count`) + tombol **Sinkronkan Sekarang**.
- **Client Mobile Admin (`src/pages/MobilePairing.jsx`, `src/pages/MobileMonitoring.jsx`):**
  - Layar Pairing: tombol **Scan QR dari Server** (`@zxing/browser` / `jsqr`) -> `verify_mobile_pairing_qr` -> lanjut ke **Login Admin (`username + password`)**.
  - Dashboard Monitoring Realtime: mendengarkan event `lan-event` dari Tauri untuk memperbarui Ringkasan Hari Ini, Riwayat Transaksi (filter kasir + detail item), Pantauan Stok menipis/habis, serta tab **Server** untuk Ganti Server / Putuskan Koneksi (`disconnect_lan_server`) & Hubungkan Ulang Scan QR.

---

## Detailed Implementation Plan

Rencana kerja ini dibagi menjadi paket tugas terisolasi tanpa konflik file dengan pemisahan peran ketat:
- **`@Worker Coder`**: eksklusif menangani Backend/Rust/API/WebSocket/DB/Sync/Android config (`src-tauri/**`).
- **`@Frontend Designer`**: eksklusif menangani seluruh UI/Frontend (`src/**`, CSS, layout mobile, integrasi desain Stitch).

### Fase 0: Skema Database & Infrastruktur Runtime (Backend)
- **WP-0.1 (`@Worker Coder`) — Migrasi SQLite, Runtime Config & Cargo Dependencies**
  - **File:** `src-tauri/migrations/044_lan_client_server.sql` (baru), `src-tauri/src/db.rs` (edit), `src-tauri/Cargo.toml` (edit).
  - **Cakupan:**
    - Buat `044_lan_client_server.sql` (`app_runtime_config` termasuk `device_secret`, `cached_user_json`, `session_expires_at`; `lan_pairing_tokens`; `lan_paired_devices` termasuk `device_secret_hash`; `lan_sessions`; `offline_tx_queue`).
    - Di `db.rs`: jalankan migrasi `044` (**jangan** `include_str!` `043_toko_qris_foto.sql`), jalankan `ensure_column` (`transaksi.client_tx_uuid`, `source_device_id`, `stock_warning`, serta kolom defensif `app_runtime_config`/`lan_paired_devices`), baru buat `CREATE UNIQUE INDEX IF NOT EXISTS idx_transaksi_client_tx_uuid ...` **setelah** `ensure_column`.
    - Tambahkan `ensure_runtime_config(&conn)` (seeding `id = 1` dengan UUID v4 `device_id` dan hostname default `device_name`) serta aktivasi dinamis `PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA busy_timeout=5000;` pada desktop saat `mode == 'server'`.
    - Di `Cargo.toml`: tambahkan `tokio`, `reqwest`, `tokio-tungstenite`, `futures-util`, `local-ip-address`, `uuid`, `sha2` di `[dependencies]`, dan `axum`, `tower-http` di bawah `[target.'cfg(not(target_os = "android"))'.dependencies]`.

### Fase 1: Embedded MikroKas Server (HTTP REST + WebSocket + QR Pairing)
- **WP-1.1 (`@Worker Coder`) — Modul LAN Server, Event Bus & WS Registry**
  - **File:** `src-tauri/src/lan_server/mod.rs`, `src-tauri/src/lan_server/auth.rs`, `src-tauri/src/lan_server/routes.rs`, `src-tauri/src/lan_server/ws.rs`, `src-tauri/src/lan_server/events.rs` (semua baru, di-gate `#[cfg(not(target_os = "android"))]`).
  - **Cakupan:**
    - `LanEventBus` (`tokio::sync::broadcast`), `WsClientRegistry` (pemutusan paksa per `device_id`), `LanServerHandle` (start/stop bersih), dan deteksi daftar IPv4 LAN via `local-ip-address`.
    - Endpoint publik: `GET /api/health`, `POST /api/pairing/verify` (single-use, TTL 5 menit, rate limit, kembalikan `device_secret` & simpan `device_secret_hash`), `POST /api/auth/login` (`username + password` saja, wajib verifikasi `device_id` + `device_secret` + `revoked_at IS NULL` + role `admin`/`supervisor` untuk `client_mobile`, tolak `403` bila gagal).
    - Endpoint terautentikasi (`Authorization: Bearer <token>`): `POST /api/auth/logout`, `GET /api/catalog/sync` (tanpa path lokal Server; `logo_base64 <= 200 KB` opsional), `POST /api/transactions` (normalisasi lowercase `metode_bayar` + validasi `400`, dukung `diskon_nominal`/`customer_id`/`sales_id`, idempotency `client_tx_uuid`, helper internal stok negatif terpisah + `stock_warning = 1`, emit WS event), `GET /api/monitoring/summary`, `GET /api/monitoring/transactions` (`no_nota` via `ROW_NUMBER()`), `GET /api/monitoring/transactions/:id`, `GET /api/monitoring/low-stock`.
    - Endpoint WS: `GET /ws/events` dengan header wajib `Authorization: Bearer <token>` (tanpa query `?token=`), role `admin`/`supervisor`, heartbeat ping 30s.
- **WP-1.2 (`@Worker Coder`) — Command IPC Server & Hook Transaksi Lokal**
  - **File:** `src-tauri/src/commands/lan_server_cmd.rs` (baru), `src-tauri/src/commands/mod.rs`, `src-tauri/src/commands/transaksi_cmd.rs` (helper internal jalur LAN + emit `LanEvent` saat transaksi lokal di mode `server`), `src-tauri/src/lib.rs`.
  - **Cakupan:** `get_runtime_config`, `set_runtime_mode` (aktifkan WAL di desktop saat `server`), `get_lan_server_status`, `start_lan_server`, `stop_lan_server`, `generate_pairing_qr(server_ip: Option<String>)` (invalidasi token lama + QR PNG via `qrcode`+`image`+`base64`), `list_paired_devices`, `revoke_paired_device` (atomik: `lan_paired_devices.revoked_at` + `lan_sessions.revoked_at` + sinyal disconnect `WsClientRegistry`).

### Fase 2: Rust LAN Client, Offline Sync Queue & Konfigurasi Android
- **WP-2.1 (`@Worker Coder`) — Modul LAN Client, Offline Queue & WS Listener**
  - **File:** `src-tauri/src/lan_client/mod.rs`, `src-tauri/src/lan_client/sync.rs`, `src-tauri/src/lan_client/ws_client.rs`, `src-tauri/src/commands/lan_client_cmd.rs` (semua baru), `src-tauri/src/commands/mod.rs` (edit), `src-tauri/src/lib.rs` (edit).
  - **Cakupan:**
    - Semua command `lan_client_cmd.rs`: `test_and_save_server_connection`, `verify_mobile_pairing_qr` (simpan `device_secret`), `lan_login(username, password)` (kirim `device_secret`, hidrasi `AuthState` Rust, simpan `session_token`/`cached_user_json`/`session_expires_at` ke `app_runtime_config`), `lan_logout` (bersihkan `AuthState` + cache sesi + putus WS), `disconnect_lan_server`.
    - `sync_catalog_from_server` menggunakan `INSERT INTO ... ON CONFLICT(id) DO UPDATE SET ...` (bukan `INSERT OR REPLACE`) + cache lokal `logo_base64`.
    - `submit_client_transaction` (kontrak tunggal `client_pc` dengan `diskon_nominal`, `customer_id`, `sales_id`, `metode_bayar` lowercase) + `offline_tx_queue` FIFO di mana error `4xx` non-auth menandai `FAILED` tanpa memblokir item `PENDING_SYNC` berikutnya.
    - Monitoring fetch commands + `connect_monitoring_ws` memakai `tokio-tungstenite` + `futures-util` dengan header `Authorization: Bearer <token>` yang memancarkan Tauri event `lan-event`.
- **WP-2.2 (`@Worker Coder`) — Konfigurasi Keamanan Jaringan Android**
  - **File:** `src-tauri/gen/android/app/src/main/res/xml/network_security_config.xml` (baru: `<base-config cleartextTrafficPermitted="false" />`), `src-tauri/gen/android/app/src/main/AndroidManifest.xml` (edit: tambah `android:networkSecurityConfig="@xml/network_security_config"`).

### Fase 3: Redesign UI Informasi Toko & Integrasi Stitch (Frontend — Eksklusif `@Frontend Designer`)
- **WP-3.1 (`@Frontend Designer`) — Redesign `Profile.jsx` sesuai Mockup Stitch**
  - **File:** `src/pages/Profile.jsx`, `src/styles/global.css` (kelas khusus `.profile-*`).
  - **Cakupan:**
    - Menerapkan desain dari mockup Stitch MCP terverifikasi (`fc3edc7cecee4f17be9e7a80a473f87d` Desktop & `a6c9ac6628e542b4a6704af10aed25c2` Mobile).
    - Mempertahankan seluruh 10 field, validasi 2MB, 5 command `toko_cmd.rs`, serta event `toko-saved`.
    - Responsif penuh di desktop dan mobile (`360px`+).

### Fase 4: Kompatibilitas UI Handphone / Mobile-Friendly (Frontend — Eksklusif `@Frontend Designer`)
- **WP-4.1 (`@Frontend Designer`) — Deteksi Platform, Startup State Machine & Mobile Shell**
  - **File:** `src/layouts/usePlatform.js`, `src/layouts/MobileLayout.jsx`, `src/App.jsx`.
  - **Cakupan:**
    - Pertahankan `usePlatform()` mengembalikan string `"mobile" | "desktop"` (Android, iOS, `matchMedia("(max-width: 767px)")` reaktif) dan ekspor `usePlatformInfo()` -> `{ platform, isMobileViewport, isTouchDevice }`.
    - Terapkan Startup State Machine di `App.jsx`: panggil `get_runtime_config()` lebih dulu sebelum mengunci `/login`; arahkan `client_mobile` tanpa `server_ip` ke `MobilePairing`; tampilkan `ServerConfigModal` untuk `client_pc` tanpa `server_ip` / gagal health; perbarui `handleLogout` agar memanggil `lan_logout` + `disconnect_monitoring_ws` saat mode LAN aktif.
    - Pindahkan kontrol user/logout dari overlay `App.jsx` ke `MobileLayout.jsx`, tambah drawer "Lainnya" berbasis `canAccessPath()`, jaga rute `/qris`, `/qris-setup`, `/qris-profil` pada `standalone` + `mobile`, terapkan safe-area padding, dan varian bottom nav khusus `client_mobile`.
- **WP-4.2 (`@Frontend Designer`) — Responsivitas Global, PageKit & Halaman Inti**
  - **File:** `src/styles/global.css`, `src/components/PageKit.jsx`, serta penyesuaian layout responsif pada halaman inti (`Dashboard.jsx`, `Transaksi.jsx`, `Produk.jsx`, `Riwayat.jsx`, `Login.jsx`).
  - **Cakupan:**
    - Scroll horizontal tabel `.sales-table-wrap` di mobile (dan pola *card list* `< 640px`), `FormModal` responsif, grid form 1 kolom di `< 768px`, target sentuh `>= 44px`, tanpa horizontal overflow pada lebar `360px`.

### Fase 5: UI Fitur Client–Server LAN (Frontend — Eksklusif `@Frontend Designer`)
- **WP-5.1 (`@Frontend Designer`) — UI MikroKas Server & QR Pairing**
  - **File:** `src/pages/LanNetwork.jsx` (baru), `src/components/desktop/Sidebar.jsx` (tambah menu `Jaringan & Perangkat` di section `Pengaturan`), `src/App.jsx` (rute `/jaringan` khusus `currentUser?.role === "admin"`), `src/utils/permissions.js`.
  - **Cakupan:** Selector mode runtime, status IP/Port aktif + dropdown pilih IPv4 LAN + tombol Salin, panel **Hubungkan Perangkat Mobile (QR Pairing)** (`generate_pairing_qr(selectedIp)`, hitung mundur 5 menit, tombol Refresh QR), dan daftar perangkat terhubung dengan tombol Putuskan (`revoke_paired_device`).
- **WP-5.2 (`@Frontend Designer`) — UI Client PC (Setup IP, Update IP, Status Sync)**
  - **File:** `src/components/lan/ServerConfigModal.jsx` (baru), `src/pages/Login.jsx`, `src/pages/Transaksi.jsx`, `src/layouts/DesktopLayout.jsx`.
  - **Cakupan:** Modal Konfigurasi Server (`server_ip` + `port` + **Uji Koneksi & Simpan**) dan modal **Perbarui IP Server** (terisi IP lama) di atas/sebelum `Login`, login kasir `username + password` ke Server (`lan_login`), checkout memakai `submit_client_transaction` (termasuk `diskon_nominal`, `customer_id`, `sales_id`), serta indikator status Online/Offline + badge `pending_count` & `failed_count` + tombol Sinkronkan Sekarang.
- **WP-5.3 (`@Frontend Designer`) — UI Client Mobile Admin (Scan QR & Dashboard Monitoring Realtime)**
  - **File:** `src/pages/MobilePairing.jsx` (baru), `src/pages/MobileMonitoring.jsx` (baru), `src/components/lan/QrPairingScanner.jsx` (baru, memanfaatkan `@zxing/browser` / `jsqr`), `src/App.jsx`.
  - **Cakupan:** Layar Scan QR (`MobilePairing` sebelum `/login`) -> `verify_mobile_pairing_qr` -> Login Admin `username + password` -> Dashboard Monitoring Realtime (`MobileMonitoring`: Ringkasan Hari Ini, Riwayat Transaksi per kasir + detail item, Pantauan Stok menipis/habis, Ganti Server / Putuskan Koneksi & Hubungkan Ulang Scan QR) yang mendengarkan Tauri event `lan-event`.

### Fase 6: Verifikasi & Pengujian Terpadu
- **Unit Test Wajib Backend (`@Worker Coder`):**
  1. Normalisasi lowercase `metode_bayar` (`"TUNAI"` -> `"tunai"`, nilai tak dikenal -> `400 Bad Request`).
  2. Pairing token TTL 5 menit, single-use, dan invalidasi token lama saat QR baru dibuat.
  3. Penolakan `403 Forbidden` untuk login `client_mobile` yang belum paired, `device_secret` salah, sudah dicabut, atau ber-role bukan `admin`/`supervisor`.
  4. Cascading revoke `revoke_paired_device(device_id)` ke `lan_paired_devices.revoked_at`, `lan_sessions.revoked_at`, dan sinyal disconnect `WsClientRegistry`.
  5. Idempotency `client_tx_uuid` + jalur stok negatif (`stock_warning = 1`) tanpa melonggarkan validasi `buat_transaksi_penjualan` lokal.
  6. Antrean offline FIFO: error `4xx` non-auth menandai `FAILED` tanpa memblokir item `PENDING_SYNC` berikutnya.
- **Perintah Verifikasi Backend (`@Worker Coder`):**
  ```powershell
  cd C:\Users\Yudhis\Documents\CodeProject\Mikro-Kas\src-tauri
  cargo check
  cargo test --lib lan_server
  cargo test --lib lan_client
  ```
- **Perintah Verifikasi Frontend (`@Frontend Designer`):**
  ```powershell
  cd C:\Users\Yudhis\Documents\CodeProject\Mikro-Kas
  npm run build
  ```
- **Skenario Uji End-to-End (Orchestrator + QA):**
  1. Mode `standalone`: buka aplikasi -> verifikasi `Profile.jsx` simpan/muat 10 field + logo + QRIS -> verifikasi rute `/qris` di mobile tetap berjalan -> verifikasi tidak ada port jaringan terbuka.
  2. Mode `server` + 2 `client_pc`: aktifkan Server (`:8080`), hubungkan 2 Client PC via IP:Port (`GET /api/health`), login kasir (`username + password`), kirim transaksi online (dengan diskon/customer/sales) dan uji 1 Client PC diputus jaringan (`PENDING_SYNC`) + restart saat offline -> sambung ulang -> pastikan tidak ada duplikasi di Server.
  3. Uji perubahan IP Server: ubah IP Server -> buka Client PC -> pastikan modal **Perbarui IP Server** muncul dengan IP lama terisi.
  4. Mode `client_mobile`: generate QR di Server -> scan dari HP (`MobilePairing` sebelum `/login`) -> verifikasi pairing -> uji login akun `kasir` ditolak (`403`) -> login akun `admin` berhasil -> lakukan transaksi dari Client PC -> pastikan Ringkasan Hari Ini, Riwayat Transaksi (`no_nota` & kasir), dan Pantauan Stok di HP Admin terbarui realtime -> uji `revoke_paired_device` dari Server memutus sesi & WS seketika -> uji Putuskan Koneksi & Scan QR ulang.
  5. Uji responsivitas mobile pada viewport `360x800` dan `390x844` untuk `Profile.jsx`, `MobileMonitoring.jsx`, `Dashboard.jsx`, `Transaksi.jsx`, dan `MobileLayout.jsx`.
