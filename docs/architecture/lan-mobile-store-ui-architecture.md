# Architecture: Redesign Informasi Toko, Mobile UI, dan Client–Server LAN MikroKas

- **Status:** Revisi Putaran #1 (Siap EGM Goldfish Review Ulang)
- **Repositori Target:** `C:\Users\Yudhis\Documents\CodeProject\Mikro-Kas`
- **Dokumen Terkait:**
  - PRD: [lan-mobile-store-ui-prd.md](../prd/lan-mobile-store-ui-prd.md)
  - Design & Implementation Plan: [lan-mobile-store-ui-design.md](../designs/lan-mobile-store-ui-design.md)

---

## 1. Gambaran Umum Arsitektur Sistem

MikroKas mempertahankan arsitektur **single-binary Tauri v2 + React 19 + Rust/SQLite** dengan menambahkan lapisan **Runtime Mode** (`standalone` | `server` | `client_pc` | `client_mobile`) sehingga satu kode sumber dapat melayani komputer Server, beberapa Client PC Kasir, Client Mobile Admin, maupun instalasi Standalone lama tanpa memecah repositori.

```mermaid
flowchart LR
    subgraph LAN["Jaringan Wi-Fi / LAN Toko (RFC1918)"]
        subgraph SRV["MikroKas Server (Desktop PC)"]
            UI_S["React UI (Admin/Owner)"]
            IPC_S["Tauri IPC"]
            AXUM["Embedded Axum HTTP + WS (:8080)"]
            BUS["tokio::sync::broadcast (Event Bus)"]
            DB_S[("SQLite Pusat (mikrokas.db)")]
            UI_S --> IPC_S --> DB_S
            AXUM --> DB_S
            IPC_S --> BUS
            AXUM --> BUS
        end

        subgraph CPC["Client PC Kasir (1..N PC)"]
            UI_C["React UI (Kasir)"]
            SYNC["Rust LAN Client & Offline Queue"]
            DB_C[("SQLite Lokal (Cache + PENDING_SYNC)")]
            UI_C --> SYNC --> DB_C
            SYNC -- "HTTP REST (health, auth, catalog, tx)" --> AXUM
        end

        subgraph MOB["Client Mobile / HP (Admin)"]
            UI_M["React Mobile UI (Admin Monitoring)"]
            QR["QR Scanner (@zxing / jsqr)"]
            NET_M["Rust LAN Client (reqwest + tokio-tungstenite)"]
            QR --> UI_M --> NET_M
            NET_M -- "HTTP REST (pairing, auth, monitoring)" --> AXUM
            AXUM -- "WS /ws/events (Authorization: Bearer)" --> NET_M
        end
    end
```

### Integrasi dengan Kode Aktual (`Mikro-Kas`)
- **State Database Rust (`src-tauri/src/db.rs`):** Saat ini menggunakan `pub struct DbState(pub Mutex<Connection>);` yang diregistrasikan lewat `app.manage(DbState(...))` dan dipakai oleh 66 file command.
  - **Strategi integrasi tanpa churn:** Axum router menyimpan `AppHandle` dalam `Arc<LanServerState>`. Setiap handler HTTP mengakses koneksi DB via `app.state::<DbState>().0.lock()` (dijalankan melalui `tokio::task::spawn_blocking` agar tidak memblokir runtime async Tokio). Dengan cara ini, **tanda tangan `DbState` di seluruh 66 command eksisting tidak perlu diubah**.
- **Event Broadcast Realtime & Registry Koneksi WS:** `LanEventBus(tokio::sync::broadcast::Sender<LanEvent>)` dan registry kanal disconnect per `device_id` (`WsClientRegistry`) dikelola di `app.manage(...)`. Baik transaksi dari HTTP (`POST /api/transactions`) maupun transaksi lokal di komputer Server (`buat_transaksi_penjualan`) memancarkan event ke bus yang diteruskan ke semua klien WebSocket terautentikasi. Saat `revoke_paired_device(device_id)` dipanggil, registry mengirim sinyal pemutusan paksa ke task WS milik `device_id` tersebut.
- **Informasi Toko (`toko_cmd.rs` & `Profile.jsx`):** Tetap menjadi kontrak tunggal di `src-tauri/src/commands/toko_cmd.rs` (`get_toko`, `save_toko`, `save_toko_foto`, `save_toko_logo`, `clear_toko_logo`). Pada mode Server, endpoint `GET /api/catalog/sync` menyertakan metadata profil toko tanpa mengekspos path filesystem lokal Server (`logo_path`/`qris_foto_path`), melainkan menyertakan `logo_base64` opsional (bila `<= 200 KB`) untuk di-cache lokal di Client.

---

## 2. Keputusan Arsitektur (Opsi & Trade-Off)

### Keputusan 1: Mode Runtime Tunggal vs Build Terpisah (Server / Client PC / Client Mobile)

| Opsi | Mekanisme | Kelebihan | Kekurangan / Kondisi Gagal |
| :--- | :--- | :--- | :--- |
| **Opsi A (Rekomendasi): Mode Runtime Tunggal dalam Satu Aplikasi** | Satu kode sumber memuat 4 mode (`standalone`, `server`, `client_pc`, `client_mobile`) yang disimpan di `app_runtime_config`. Default desktop adalah `standalone`; pada Android, listener Axum (`axum` + `tower-http`) di-gate lewat `[target.'cfg(not(target_os = "android"))'.dependencies]` agar APK tetap ramping. | Distribusi dan auto-updater (`tauri-plugin-updater`) tetap satu paket; PC kasir bisa beralih jadi Server darurat; nol duplikasi kode UI/Rust. | Ukuran binary desktop bertambah ~1–2 MB karena crate `axum`/`tokio`; perlu guard mode agar fitur Server tidak menyala di mode Client. |
| **Opsi B: Build Target & Binary Terpisah** | Memisahkan fitur Cargo (`--features server`, `--features client-pc`, `--features mobile`) dan 3 skrip build Vite terpisah. | Ukuran binary tiap peran lebih kecil; permukaan serang HTTP server tidak ada di binary Client PC. | Beban rilis & CI 3x lipat; memecah mekanisme updater tunggal di `tauri.conf.json`; menyulitkan pengguna UMKM saat salah unduh installer. |
| **Opsi C: Web App Murni untuk Client PC/HP** | Server menyajikan bundle React via HTTP sehingga Client PC/HP membuka browser ke `http://IP:8080`. | Tidak perlu install aplikasi di Client. | **Gagal memenuhi syarat offline queue (`PENDING_SYNC`)** yang andal di SQLite lokal, akses printer termal/serialport di Client PC hilang, dan akses kamera QR pada HTTP non-HTTPS diblokir oleh kebijakan *Secure Context* browser modern. |

**Keputusan Terpilih:** **Opsi A (Mode Runtime Tunggal)** dengan kompilasi kondisional `[target.'cfg(not(target_os = "android"))'.dependencies]` untuk `axum` dan `tower-http`.

---

### Keputusan 2: Skema Autentikasi Token LAN & Keamanan Pairing QR

| Opsi | Mekanisme | Kelebihan | Kekurangan / Kondisi Gagal |
| :--- | :--- | :--- | :--- |
| **Opsi A (Rekomendasi): Two-Step Pairing (`device_secret`) + Login Akun (`username + password`) + Opaque Session Token** | 1) QR memuat `pairing_token` acak 128-bit (`pr_...`), TTL 5 menit, sekali pakai (`used_at`). Verifikasi `POST /api/pairing/verify` menerbitkan `device_secret` (hash SHA-256 disimpan di `lan_paired_devices.device_secret_hash`) dan menyimpannya di `app_runtime_config` HP. 2) Akses data/transaksi tetap wajib `POST /api/auth/login` dengan `username + password` (bcrypt `users`; `kasir_pin` tetap untuk otorisasi/unlock lokal pasca-login). Untuk `client_mobile`, login wajib memvalidasi `device_id` + `device_secret` + `revoked_at IS NULL` + role `admin`/`supervisor`. 3) Login menerbitkan *opaque bearer token* 256-bit (hash SHA-256 di `lan_sessions`, TTL 24 jam). `revoke_paired_device` mencabut perangkat, semua `lan_sessions`, dan memutus WS secara atomik. | Token sesi & perangkat langsung bisa di-revoke secara instan beserta koneksi WS aktifnya; mencegah perangkat tak dikenal mem-bypass QR Pairing; selaras penuh dengan skema `users` & `lan_sessions.user_id NOT NULL`. | Setiap request melakukan 1 lookup indeks `token_hash` di SQLite (< 0.2 ms di LAN). Login LAN via PIN saja ditunda ke fase lanjutan (membutuhkan `kasir_pin.user_id`). |
| **Opsi B: Stateless JWT (HS256)** | Server menandatangani JWT dengan secret lokal; middleware memverifikasi signature tanpa query DB. | Tanpa query DB per request. | **Gagal pada pencabutan sesi instan**: jika akun dinonaktifkan (`deactivate_user`) atau HP dicabut, JWT tetap valid hingga kedaluwarsa kecuali menambah tabel blacklist. |
| **Opsi C: mTLS (Sertifikat Klien X.509)** | Server bertindak sebagai CA lokal dan menerbitkan sertifikat klien saat pairing. | Enkripsi & autentikasi tingkat transport. | Kompleksitas operasional tinggi di Windows/Android WebView (penolakan sertifikat self-signed), tidak sepadan untuk jaringan LAN UMKM tertutup. |

**Keputusan Terpilih:** **Opsi A (Two-Step Pairing + `device_secret` + Login `username + password` + Opaque Bearer Token)**, ditambah *rate limit* in-memory pada `/api/pairing/verify` dan `/api/auth/login` (maks. 10 percobaan gagal per IP per 5 menit).

---

### Keputusan 3: Lapisan Transport Client & Kontrak Transaksi

| Opsi | Mekanisme | Kelebihan | Kekurangan / Kondisi Gagal |
| :--- | :--- | :--- | :--- |
| **Opsi A (Rekomendasi): Rust-Side HTTP (`reqwest`) + WS (`tokio-tungstenite` + `futures-util`) + Kontrak Tunggal `submit_client_transaction`** | Semua panggilan REST & WS ke Server dari Client PC & Client Mobile dieksekusi lewat Rust (`lan_client_cmd.rs`) dengan timeout terukur (3–5 detik). Untuk transaksi `client_pc`, frontend memanggil command eksplisit **`submit_client_transaction`** (yang mencoba kirim ke Server dan jatuh ke `offline_tx_queue` SQLite bila gagal), sehingga **`buat_transaksi_penjualan` tetap sinkron murni** untuk mode `standalone`/`server`. Koneksi WS memakai `tokio-tungstenite` + `futures-util` dengan header `Authorization: Bearer <token>` dan memancarkan event ke React via `app.emit("lan-event", payload)` (dengan fallback polling 15 detik bila WS terputus). | **Menghindari blokir CORS, *mixed-content*, dan Android WebView `NetworkSecurityPolicy`**, menyatukan logika offline queue & retry di Rust (SQLite lokal), menjaga token sesi di SQLite lokal, dan memisahkan bersih jalur transaksi lokal vs LAN. | Membutuhkan crate `reqwest`, `tokio-tungstenite`, dan `futures-util` di `Cargo.toml`. |
| **Opsi B: Frontend Direct `fetch()` & `WebSocket` murni** | React memanggil `http://<server_ip>:<port>/api/...` langsung dari WebView. | Tidak perlu crate HTTP/WS client di Rust. | **Rentan diblokir Android WebView cleartext/CORS**, browser `WebSocket` tidak mendukung custom header `Authorization`, dan antrean offline terpisah dari SQLite lokal. |

**Keputusan Terpilih:** **Opsi A (Rust-Side HTTP/WS Client + Kontrak Eksplisit `submit_client_transaction`)**. Axum Server tetap memasang `tower-http` `CorsLayer` untuk kemudahan pengujian lokal.

---

### Keputusan 4: Desain Offline Sync Queue, Idempotency Key, Restart Offline & Resolusi Konflik Stok

| Opsi | Mekanisme | Kelebihan | Kekurangan / Kondisi Gagal |
| :--- | :--- | :--- | :--- |
| **Opsi A (Rekomendasi): Append-Only Queue + `client_tx_uuid` Idempotency + Allow-Negative Stock (`stock_warning`) + Non-Blocking `FAILED`** | Setiap transaksi Client PC diberi `client_tx_uuid` (UUID v4). Jika offline/timeout, masuk `offline_tx_queue` (`PENDING_SYNC`). Saat online, worker FIFO mengirim ulang dengan exponential backoff (5s, 15s, 30s, 60s). Error `4xx` non-auth menandai item `FAILED` tanpa memblokir item `PENDING_SYNC` berikutnya. Di Server, `UNIQUE(client_tx_uuid)` mencegah duplikasi; helper internal khusus LAN mengizinkan stok negatif sementara dengan `stock_warning = 1` tanpa melonggarkan validasi ketat transaksi lokal `buat_transaksi_penjualan`. `app_runtime_config` menyimpan `session_token`, `cached_user_json`, dan `session_expires_at` agar Client PC yang di-restart saat Wi-Fi mati tetap bisa bertransaksi offline selama sesi 24 jam belum kedaluwarsa. | Kasir tidak pernah kehilangan catatan penjualan fisik; nol risiko duplikasi; satu item rusak (`4xx`) tidak menyumbat seluruh antrean; operasional tetap jalan meski PC restart saat Wi-Fi padam. | Stok tercatat sementara bisa bernilai negatif sampai Admin melakukan opname/penyesuaian stok. |
| **Opsi B: Tolak Transaksi Offline jika Stok Server Tidak Cukup (`CONFLICT`)** | Server mengembalikan `409 Conflict` bila stok kurang saat sync, lalu transaksi macet di antrean Client PC hingga diedit manual. | Stok tidak pernah negatif. | **Kondisi gagal di dunia nyata POS:** Barang sudah dibawa pelanggan dan uang sudah masuk laci kasir; menolak transaksi membuat laporan omzet tidak cocok dengan uang tunai. |
| **Opsi C: Distributed Stock Reservation / Locking** | Client PC memesan kuota stok ke Server sebelum transaksi. | Akurasi stok tinggi. | Gagal total saat offline; over-engineered untuk POS UMKM LAN. |

**Keputusan Terpilih:** **Opsi A**.

---

### Keputusan 5: Kebijakan Jaringan Android & Kompatibilitas Mode Standalone

| Opsi | Mekanisme | Kelebihan | Kekurangan / Kondisi Gagal |
| :--- | :--- | :--- | :--- |
| **Opsi A (Rekomendasi): Android WebView Ketat (`cleartextTrafficPermitted="false"`) + Transport LAN Penuh di Rust (`reqwest` + `tokio-tungstenite`) + Default `standalone`** | Seluruh permintaan HTTP/WS LAN dari HP Admin dieksekusi oleh socket native Rust (`reqwest` + `tokio-tungstenite`), yang **tidak dibatasi oleh Android WebView `NetworkSecurityPolicy`**. Media toko (`logo_base64 <= 200 KB`) disinkronkan melalui payload/cache lokal, sehingga WebView Android tidak pernah memanggil URL `http://192.168.x.x` secara langsung. Oleh karena itu, `network_security_config.xml` ditetapkan ketat (`<base-config cleartextTrafficPermitted="false" />`) dan direferensikan di `AndroidManifest.xml`. Mode bawaan tetap `standalone`. | Tidak membuka celah cleartext global pada WebView Android; berjalan konsisten di build Debug maupun Release APK; aman untuk mode `standalone`. | Traffic HTTP di LAN antara Rust client dan Server tetap belum terenkripsi TLS (mitigasi: LAN internal toko, token sesi ber-TTL 24 jam, `device_secret` + login wajib). |
| **Opsi B: Global `cleartextTrafficPermitted="true"` di Android** | Membuka cleartext HTTP global di `AndroidManifest.xml` atau `<base-config cleartextTrafficPermitted="true" />`. | Mengizinkan WebView memanggil HTTP langsung. | Terlalu permisif secara deklaratif untuk seluruh domain eksternal dan tidak dibutuhkan karena transport LAN sudah berjalan di Rust. |
| **Opsi C: Self-Signed HTTPS di LAN** | Server membuat sertifikat TLS self-signed dan mem-pin fingerprint di QR Pairing. | Enkripsi penuh di LAN. | Menambah kompleksitas generasi/rotasi sertifikat saat IP berubah; dicatat sebagai peningkatan fase lanjut (v2). |

**Keputusan Terpilih:** **Opsi A (WebView Android Ketat + Transport LAN di Rust + Default `standalone`)**.

---

## 3. Batasan Komponen, Concurrency & Keamanan LAN

1. **Isolasi Mode Runtime (`app_runtime_config`):**
   - `standalone` (default): Tidak menyalakan Axum server, tidak memanggil HTTP client. Semua halaman berjalan persis seperti v4.0.0.
   - `server`: Menyalakan Axum HTTP+WS pada `0.0.0.0:<port>` (default `8080`, desktop only). Memancarkan event ke `LanEventBus` setiap transaksi lokal maupun LAN selesai.
   - `client_pc`: Menonaktifkan Axum server. Transaksi memakai `submit_client_transaction`, katalog di-cache via upsert `ON CONFLICT(id) DO UPDATE`, dan antrean `PENDING_SYNC` disimpan di SQLite lokal.
   - `client_mobile`: Menonaktifkan Axum server. Mengaktifkan alur Pairing QR (`MobilePairing`) -> Login Admin -> Dashboard Monitoring Realtime.
2. **Keamanan Endpoint:**
   - Endpoint publik (tanpa Bearer token): `GET /api/health`, `POST /api/pairing/verify`, `POST /api/auth/login`, dan `GET /api/catalog/public` (Cek Harga pra-login).
   - `GET /api/catalog/public` hanya mengembalikan field aman (`id`, `nama`, `sku`, `skus`, `satuan`, `harga_jual`, `harga_diskon`, `diskon_berlaku_sampai`, `harga_efektif`, `toko.nama_toko`, `synced_at`; tanpa `harga_beli`/`stok`/data pelanggan), digerbangi `ensure_setup_completed`, menolak peer non-LAN atau saat tunnel aktif (`403`), dibatasi `120` request/60 detik per IP (`429` + `Retry-After`), dan mengembalikan maksimal `2000` produk dengan `has_more`.
   - Semua endpoint lain (`/api/auth/logout`, `/api/catalog/sync`, `/api/transactions`, `/api/monitoring/*`, `/ws/events`) **wajib** menyertakan header `Authorization: Bearer <token>` (termasuk HTTP Upgrade request `GET /ws/events`; query `?token=` tidak digunakan).
   - Middleware role memverifikasi:
     - `/api/monitoring/*` & `/ws/events` -> hanya role `admin` atau `supervisor`.
     - `/api/transactions` & `/api/catalog/sync` -> role `kasir`, `admin`, atau `supervisor`.
   - Rute UI `/jaringan` dibatasi khusus peran `admin`.
3. **Database Concurrency & WAL:**
   - Karena `DbState(pub Mutex<Connection>)` memegang 1 koneksi di balik 1 `Mutex`, seluruh akses database di sisi Rust tetap **terserialisasi** (aman dari *race condition*, tidak ada pembacaan paralel antar-thread pada 1 koneksi).
   - Saat mode `server` aktif di desktop (diaktifkan secara dinamis di `set_runtime_mode("server")` dan saat `init_db` mendeteksi `mode == 'server'`), SQLite disetel `PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA busy_timeout=5000;` untuk meningkatkan performa commit/durabilitas pada layer disk SQLite. Android tetap mempertahankan konfigurasi aman eksisting (`DELETE`).
4. **Firewall Windows (Server):**
   - Server menampilkan panduan ringkas di UI Pengaturan Jaringan (port `8080/TCP` inbound pada profil Private Network) apabila Client PC melaporkan gagal menjangkau `/api/health`.
