# EGM Goldfish Review: Redesign Informasi Toko, Mobile UI, & Client–Server LAN MikroKas

- **Tanggal Review:** 2026-12-02
- **Mode:** `egm-review` (Fresh-Eyes Review pra-implementasi; bukan drift check kode)
- **Verdict:** **NO-GO (Revisi Wajib)** — Terdapat **6 Blocker** (kontrak SQL/REST pecah saat runtime, celah skema PIN vs `lan_sessions`, routing auth `App.jsx` memblokir Pairing QR, kontradiksi command transaksi & field hilang, inkonsistensi `device_secret`/revokasi, dan breaking change `usePlatform.js`) yang harus diselesaikan sebelum `@Worker Coder` dan `@Frontend Designer` mulai coding.

## Dokumen & Sumber Pembanding yang Diaudit
- **PRD:** `docs/prd/lan-mobile-store-ui-prd.md`
- **Architecture:** `docs/architecture/lan-mobile-store-ui-architecture.md`
- **Design & Implementation Plan:** `docs/designs/lan-mobile-store-ui-design.md`
- **User Flow:** `user_flow_aplikasi_pos_mikrokas.md`
- **Kode Aktual (`Mikro-Kas`):** `src/pages/Profile.jsx`, `src-tauri/src/commands/toko_cmd.rs`, `src/layouts/usePlatform.js`, `src/layouts/MobileLayout.jsx`, `src/layouts/DesktopLayout.jsx`, `src/components/desktop/Sidebar.jsx`, `src/App.jsx`, `src/pages/Login.jsx`, `src/pages/Transaksi.jsx`, `src/components/PageKit.jsx`, `src/styles/global.css`, `src/utils/permissions.js`, `src-tauri/src/db.rs`, `src-tauri/src/lib.rs`, `src-tauri/src/commands/transaksi_cmd.rs`, `src-tauri/src/commands/pin_cmd.rs`, `src-tauri/src/commands/user_cmd.rs`, `src-tauri/src/models/transaksi.rs`, `src-tauri/migrations/001_init.sql`, `012_kasir_pin.sql`, `043_toko_qris_foto.sql`, `src-tauri/Cargo.toml`, `src-tauri/tauri.conf.json`, `src-tauri/gen/android/app/src/main/AndroidManifest.xml`, `package.json`.
- **Stitch MCP (`projects/14108754635068754822`):** 5 dari 6 screen terverifikasi eksis via `get_screen` dengan dimensi persis sesuai Design Doc Bagian 5.1; 1 screen (*Panel Server & QR Pairing*) belum tergenerate.

---

## Ringkasan Evaluasi 5 Tahap (Rubrik EGM)

### 1. Zoom-Out & False Compromises
- **Cakupan User Flow:** Alur inti 3 peran (`Server`, `Client PC`, `Client Mobile`) dari `user_flow_aplikasi_pos_mikrokas.md` sudah dipetakan dengan baik, termasuk QR Pairing 5 menit sekali pakai, kewajiban Login Admin setelah scan QR, `GET /api/health`, offline queue `PENDING_SYNC`, multi-PC, dan modal **Perbarui IP Server** dengan IP lama terisi.
- **False Compromise #1 (Keputusan 5 — Android Cleartext):** Architecture Bagian 2 (Keputusan 5, Opsi A) menolak Opsi B (`android:usesCleartextTraffic="true"` global) dengan alasan *"Terlalu permisif secara deklaratif"*. Namun Design Doc Bagian 4.2 (baris 178–183) justru menulis `<base-config cleartextTrafficPermitted="true" />`, yang secara semantik **identik dengan cleartext global** (lihat `W-1`).
- **False Compromise #2 (SQLite WAL + Single Mutex):** Architecture Bagian 3.3 (baris 134) menyatakan WAL diaktifkan *"agar pembacaan monitoring tidak terhambat penulisan transaksi"*. Karena `DbState(pub Mutex<Connection>)` hanya memegang **1 koneksi di balik 1 `Mutex`**, semua query baca dan tulis tetap antre serial di Rust (lihat `W-3`).

### 2. Comprehension Test (Self-Containment)
Berdasarkan dokumen saja, arsitektur berjalan sebagai 1 binary Tauri dengan 4 mode runtime (`standalone`, `server`, `client_pc`, `client_mobile`). Mode `server` menyalakan Axum HTTP+WS tertanam di port `8080`, memakai `DbState` eksisting via `spawn_blocking`, dan menyiarkan event transaksi ke `tokio::sync::broadcast`. `client_pc` memakai Rust `reqwest` untuk sync katalog & kirim transaksi (jatuh ke `offline_tx_queue` saat offline), sedangkan `client_mobile` memindai QR, memverifikasi pairing, login Admin/Supervisor, lalu menerima update realtime lewat `tokio-tungstenite` -> Tauri event `lan-event`.

**Bagian yang tidak dapat dijelaskan tanpa menebak (gap self-containment):**
1. Bagaimana login `PIN` saja di `POST /api/auth/login` mengisi `lan_sessions.user_id NOT NULL REFERENCES users(id)` padahal tabel `kasir_pin` tidak punya kolom `user_id` (`B-2`).
2. Bagaimana pengguna `client_mobile` / `client_pc` yang belum login melewati gerbang `if (currentUser === null)` di `App.jsx` untuk membuka `MobilePairing.jsx` atau `ServerConfigModal.jsx` (`B-3`).
3. Apakah `Transaksi.jsx` di mode `client_pc` memanggil `buat_transaksi_penjualan` (kata Architecture) atau `submit_client_transaction` (kata Design Doc) (`B-4`).
4. Bagaimana baris `id = 1` di `app_runtime_config` di-seed pertama kali (`W-3`), dan bagaimana `revoke_paired_device` mencabut token sesi/WS aktif (`B-5`).

### 3. Design & Structural Critique — Temuan Berdasarkan Severitas

---

## BLOCKER (Wajib Diperbaiki Sebelum Coding)

### [B-1] Ketidakcocokan Case `metode_bayar` Melanggar `CHECK` Constraint SQLite
- **Lokasi:**
  - Design Doc Bagian 2.2 baris 107–109 (`"metode_bayar": "TUNAI"`), Bagian 2.3 baris 123 (`"metode_bayar": "QRIS"`).
  - Kode Aktual: `src-tauri/migrations/001_init.sql:43`:
    `metode_bayar TEXT NOT NULL DEFAULT 'tunai' CHECK (metode_bayar IN ('tunai', 'qris', 'transfer', 'lainnya'))`
  - Kode Aktual: `src/pages/Transaksi.jsx:77`: `useState("tunai")`.
- **Dampak:** Jika `POST /api/transactions` meneruskan `"TUNAI"` atau `"QRIS"` (huruf besar) ke SQLite, `INSERT INTO transaksi` akan **gagal total** dengan `SQLITE_CONSTRAINT_CHECK`.
- **Perbaikan Wajib:**
  - Standarkan kontrak REST & WebSocket menggunakan nilai huruf kecil eksak sesuai schema DB: `"tunai" | "qris" | "transfer" | "lainnya"`.
  - Di handler `POST /api/transactions`, normalisasi `metode_bayar.trim().to_ascii_lowercase()` dan validasi terhadap daftar izin (kembalikan `400 Bad Request` bila tidak valid).

### [B-2] Kontrak Login PIN di `POST /api/auth/login` Tidak Kompatibel dengan Skema `kasir_pin` & `lan_sessions`
- **Lokasi:**
  - Design Doc Bagian 1 baris 53–62 (`lan_sessions.user_id INTEGER NOT NULL REFERENCES users(id)`), Bagian 2.1 baris 99 (`POST /api/auth/login` mendukung PIN via `kasir_pin`), Bagian 3.2 baris 149 (`lan_login(username, password, pin)`).
  - Kode Aktual: `src-tauri/migrations/012_kasir_pin.sql:6-13` dan `src-tauri/src/commands/pin_cmd.rs:59-79` — tabel `kasir_pin` **hanya memiliki `(id, pin, role, is_active)` tanpa `user_id`**. `src/pages/Login.jsx` juga belum memiliki UI login PIN.
- **Dampak:**
  1. `lan_sessions.user_id` bertipe `NOT NULL REFERENCES users(id)`. Jika kasir/admin mengirim `{ "pin": "123456" }` tanpa `username`, backend tidak tahu `user_id` mana yang dipakai untuk `lan_sessions`, `transaksi.user_id`, dan `kasir_nama` di Monitoring.
  2. Jika `username` opsional diisi bebas bersama PIN role global (`kasir_pin`), siapa pun yang tahu PIN role bisa menyamar sebagai user lain di role yang sama.
- **Perbaikan Wajib:** Pilih dan dokumentasikan secara eksplisit salah satu kontrak berikut sebelum implementasi:
  - **Opsi 1 (Direkomendasikan untuk rilis ini):** `POST /api/auth/login` mewajibkan `username + password` (sesuai `Login.jsx` & `users` aktual); PIN (`kasir_pin`) tetap untuk otorisasi kasir/unlock cepat di dalam sesi yang sudah login, **atau** tambah kolom `user_id INTEGER REFERENCES users(id)` ke `kasir_pin` (via `ensure_column`) sehingga 1 PIN terikat ke 1 user spesifik.
  - **Opsi 2:** Jika tetap mendukung login `username + pin` tanpa `kasir_pin.user_id`, wajib jelaskan validasi bahwa `users.role` harus cocok dengan `kasir_pin.role` serta catat risiko audit *shared role PIN*, dan tambahkan UI tab PIN di `WP-5.2`/`WP-5.3`.

### [B-3] Gerbang Autentikasi `App.jsx` Memblokir Alur Pairing QR (`client_mobile`) & Setup Server (`client_pc`)
- **Lokasi:**
  - Design Doc Bagian 5.4 baris 232–238, `WP-5.2` baris 299–301, `WP-5.3` baris 302–304.
  - Kode Aktual: `src/App.jsx:171, 217-229, 241-243`:
    - `App.jsx` memuat `get_current_user` (local `AuthState`) saat mount.
    - Jika `currentUser === null`, `App.jsx` **mengunci seluruh router hanya ke `/login`** (`<Route path="*" element={<Navigate to="/login" replace />} />`).
    - `handleLogout` hanya memanggil `invoke("logout_user")`.
- **Dampak:**
  1. Pada HP Admin baru (`mode = 'client_mobile'`, belum pairing, `currentUser === null`), pengguna tidak akan pernah bisa membuka `MobilePairing.jsx` (Scan QR) karena langsung dipaksa ke `/login`.
  2. Pada `client_pc` baru (`server_ip` kosong, `currentUser === null`), modal `ServerConfigModal` tidak jelas dipasang sebelum atau di dalam `Login.jsx`.
  3. Setelah `lan_login` sukses di `client_pc`, command lokal seperti `list_produk_kasir` atau `get_current_user` yang memakai `require_authenticated(&auth)` akan gagal kecuali `lan_login` juga mengisi `AuthState` Rust (atau dipisahkan jelas).
  4. `handleLogout` di `App.jsx` tidak memanggil `lan_logout` maupun `disconnect_monitoring_ws`.
- **Perbaikan Wajib:** Tambahkan state machine startup & routing eksplisit di Design Doc Bagian 5.4 dan `WP-4.1`/`WP-5.2`/`WP-5.3`:
  1. Saat mount `App.jsx`, panggil `get_runtime_config()` sebelum memutuskan rute unauthenticated.
  2. Jika `mode === "client_mobile"` dan `server_ip` kosong -> render `MobilePairing` (sebelum `/login`). Jika sudah paired tapi belum login -> render `Login` (mode LAN Admin).
  3. Jika `mode === "client_pc"` dan `server_ip` kosong (atau health check gagal) -> tampilkan `ServerConfigModal` di atas/sebelum `Login`.
  4. Tetapkan secara eksplisit di `WP-2.1` bahwa `lan_login` menghidrasi `AuthState` (untuk `client_pc`/`client_mobile`) dan `lan_logout` membersihkan `AuthState` + `app_runtime_config.session_token` + memutus WS.

### [B-4] Kontradiksi Command Transaksi Client PC & Hilangnya Field `diskon_nominal`, `customer_id`, `sales_id`
- **Lokasi:**
  - Architecture Keputusan 3 baris 89: *"Untuk Client PC, `buat_transaksi_penjualan` secara transparan mencoba kirim ke Server dan jatuh ke `offline_tx_queue` SQLite bila gagal."*
  - Design Doc Bagian 3.2 baris 153: mendefinisikan command terpisah `submit_client_transaction(input: ClientTransactionInput) -> ClientTransactionResult`.
  - Design Doc Bagian 2.2 baris 107: `POST /api/transactions` hanya menerima `client_tx_uuid`, `items`, `metode_bayar`, `catatan`, `dibayar`, `pajak_nominal`, `biaya_layanan`, `ongkir`.
  - Kode Aktual: `src-tauri/src/commands/transaksi_cmd.rs:46-60` menerima `diskon_nominal`, `customer_id`, `sales_id`.
- **Dampak:**
  1. `@Worker Coder` dan `@Frontend Designer` bisa menerapkan dua kontrak berbeda (satu mengira transparan di `buat_transaksi_penjualan`, satu lagi memanggil `submit_client_transaction`).
  2. Diskon, pelanggan, dan sales yang diinput kasir di Client PC akan **hilang diam-diam** saat dikirim ke Server sehingga total transaksi di Client vs Server tidak cocok.
- **Perbaikan Wajib:**
  - Pilih satu kontrak tunggal: direkomendasikan **eksplisit `submit_client_transaction`** (agar `buat_transaksi_penjualan` di mode `standalone`/`server` tidak tercampur logika async `reqwest`) **atau** jika transparan di `buat_transaksi_penjualan`, hapus `submit_client_transaction` dari Design Doc Bagian 3.2 dan tambahkan field `queued_offline: bool` ke `TransaksiResult`.
  - Tambahkan `diskon_nominal: Option<i64>`, `customer_id: Option<i64>`, dan `sales_id: Option<i64>` ke payload `POST /api/transactions` dan `ClientTransactionInput`.

### [B-5] Kontradiksi `device_secret`, Enforcement Pairing `client_mobile`, & Revokasi Perangkat Tidak Tuntas
- **Lokasi:**
  - PRD Bagian 3.3.C baris 105: *"konfigurasi Server & `device_secret` disimpan, lalu Admin wajib diarahkan ke layar Login Admin."*
  - Design Doc Bagian 1 baris 17–29 (`app_runtime_config`), baris 42–50 (`lan_paired_devices`), Bagian 2.1 baris 98–99 (`POST /api/pairing/verify` & `POST /api/auth/login`), Bagian 3.1 baris 144 (`revoke_paired_device`).
- **Dampak:**
  1. `device_secret` disebut di PRD, tetapi **tidak ada** di respons `POST /api/pairing/verify`, tidak ada di `lan_paired_devices`, dan tidak ada di `app_runtime_config`.
  2. `POST /api/auth/login` tidak mensyaratkan verifikasi bahwa `device_id` (khusus `client_mobile`) benar-benar terdaftar dan `revoked_at IS NULL` di `lan_paired_devices`. Akibatnya perangkat tak dikenal di LAN bisa langsung mem-bypass QR Pairing dan memanggil `POST /api/auth/login`.
  3. `revoke_paired_device(device_id)` tidak menspesifikasikan pencabutan `lan_sessions` milik `device_id` tersebut maupun pemutusan paksa koneksi WebSocket aktifnya. Perangkat yang sudah dicabut tetap bisa memantau transaksi hingga 24 jam.
- **Perbaikan Wajib:**
  - Hapus istilah `device_secret` dari PRD **atau** tambahkan `device_secret_hash` ke `lan_paired_devices`, kembalikan `device_secret` dari `POST /api/pairing/verify`, simpan di `app_runtime_config`, dan wajibkan pada `POST /api/auth/login` untuk `client_mobile`.
  - Pastikan `POST /api/auth/login` untuk `device_type == "client_mobile"` menolak (`403 Forbidden`) jika `device_id` tidak ada di `lan_paired_devices` atau `revoked_at IS NOT NULL`.
  - Pastikan `revoke_paired_device(device_id)` secara atomik: (1) set `lan_paired_devices.revoked_at = datetime('now')`, (2) set `lan_sessions.revoked_at = datetime('now') WHERE device_id = ?1`, dan (3) kirim sinyal disconnect ke task WS yang berasosiasi dengan `device_id` tersebut.

### [B-6] Kontradiksi Nilai Balik `usePlatform.js` (Breaking Change ke `App.jsx`)
- **Lokasi:**
  - PRD Bagian 3.2 baris 56: *"Menyediakan info tambahan (`isMobileViewport`, `isTouchDevice`, `platform: "mobile" | "desktop"`) dengan tetap menjaga nilai balik kompatibel."*
  - Kode Aktual: `src/layouts/usePlatform.js:3-13` mengembalikan string primitif `"desktop"` atau `"mobile"`. `src/App.jsx:138, 145, 250, 264, 267, 287` membandingkan langsung `platform === "mobile"`.
- **Dampak:** Mengubah `usePlatform()` agar mengembalikan objek `{ isMobileViewport, isTouchDevice, platform }` akan mematahkan `platform === "mobile"` di `App.jsx` (selalu `false`), sehingga layout mobile tidak pernah aktif.
- **Perbaikan Wajib:** Tetapkan kontrak eksplisit: pertahankan `usePlatform()` mengembalikan string `"mobile" | "desktop"` (kompatibel 100%) dan ekspor hook terpisah `usePlatformInfo()` yang mengembalikan `{ platform, isMobileViewport, isTouchDevice }`.

---

## WARNING (Risiko Tinggi / Perlu Klarifikasi Sebelum Eksekusi)

### [W-1] False Compromise di Keputusan 5: `<base-config cleartextTrafficPermitted="true" />` Sama dengan Global Cleartext
- **Lokasi:** Architecture Keputusan 5 baris 112–113 vs Design Doc Bagian 4.2 baris 178–185.
- **Masalah:** Architecture menolak `android:usesCleartextTraffic="true"` (Opsi B) karena terlalu permisif, namun Design Doc menulis `<base-config cleartextTrafficPermitted="true" />` yang efeknya identik (mengizinkan HTTP ke semua domain/IP). Selain itu, `<domain-config>` Android tidak mendukung CIDR IP LAN (`192.168.0.0/16`).
- **Saran Perbaikan:** Karena transport utama memakai Rust `reqwest` + `tokio-tungstenite` (yang tidak dibatasi Android WebView `NetworkSecurityPolicy`), klarifikasi apakah WebView Android benar-benar memanggil HTTP LAN langsung. Jika **tidak**, `network_security_config.xml` tidak perlu `cleartextTrafficPermitted="true"` secara global; jika **ya** (misal preview gambar/fallback), jujur nyatakan trade-off-nya di Architecture Keputusan 5 agar tidak kontradiktif.

### [W-2] Token WebSocket di Query String (`?token=<bearer_token>`) Rentan Bocor di Log
- **Lokasi:** Architecture Bagian 3.2 baris 129; Design Doc Bagian 2.3 baris 113.
- **Masalah:** Karena WS client berjalan di Rust via `tokio-tungstenite` (Keputusan 3 Opsi A), tidak ada keterbatasan browser `new WebSocket()` yang melarang custom header. Menaruh Bearer token di query string berisiko tercatat di log URL/error diagnostik.
- **Saran Perbaikan:** Wajibkan `Authorization: Bearer <token>` pada HTTP Upgrade request `GET /ws/events` sebagai metode utama di `tokio-tungstenite` (dan hanya izinkan query `?token=` bila memang ada klien browser non-Rust).

### [W-3] Urutan Migrasi `044_lan_client_server.sql`, Seeding `app_runtime_config`, & Klaim WAL di `db.rs`
- **Lokasi:** Design Doc Bagian 1 baris 13–86, `WP-0.1` baris 250; Architecture Bagian 3.3 baris 134; Kode Aktual `src-tauri/src/db.rs:40-44, 226-266`.
- **Masalah:**
  1. `CREATE UNIQUE INDEX idx_transaksi_client_tx_uuid ON transaksi(client_tx_uuid) ...` **tidak boleh** diletakkan di dalam `044_lan_client_server.sql` jika `ensure_column(&conn, "transaksi", "client_tx_uuid", "TEXT")` dijalankan sesudahnya — akan gagal dengan `no such column: client_tx_uuid`.
  2. `app_runtime_config` memiliki `device_id TEXT NOT NULL` dan `device_name TEXT NOT NULL` tanpa `DEFAULT`, namun tidak dijelaskan kapan baris `id = 1` di-insert (misal fungsi `ensure_runtime_config(&conn)` di `db.rs` dengan UUID v4 + hostname default).
  3. `db.rs:41` selalu menjalankan `PRAGMA journal_mode=DELETE;` saat startup. Jika user beralih ke mode `server` via `set_runtime_mode`, WAL tidak akan aktif kecuali `set_runtime_mode` juga mengeksekusi `PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;` di desktop (dan saat `init_db` membaca `mode == 'server'`). Perbaiki juga klaim Architecture baris 134 bahwa WAL menghindari blocking baca/tulis pada single `Mutex<Connection>`.
  4. Catatan aktual: `043_toko_qris_foto.sql` ada di folder `migrations/` tetapi tidak dipanggil lewat `include_str!` di `db.rs` (diganti `ensure_column` di `db.rs:228`). Penomoran `044_lan_client_server.sql` tetap tepat, cukup pastikan `db.rs` tidak ikut meng-include `043` yang `ALTER TABLE`-nya tidak idempoten.

### [W-4] Risiko Foreign Key & Path Gambar Lokal pada `GET /api/catalog/sync`
- **Lokasi:** Design Doc Bagian 2.2 baris 106, `WP-2.1` baris 270.
- **Masalah:**
  1. Menyimpan hasil sync katalog ke SQLite lokal Client PC dengan `INSERT OR REPLACE INTO produk ...` akan menghapus-lalu-menambah baris dan memicu error `FOREIGN KEY constraint failed` terhadap `transaksi_item` / `produk_sku` lokal. Wajib pakai `INSERT INTO ... ON CONFLICT(id) DO UPDATE SET ...`.
  2. Field `toko.logo_path` dan `toko.qris_foto_path` adalah path filesystem lokal komputer Server (mis. `C:\Users\...\store_photos\logo.png`) yang tidak eksis di Client PC / HP Admin. Jika UI Client mencoba `convertFileSrc(logo_path)`, gambar akan broken.
- **Saran Perbaikan:** Tentukan apakah `GET /api/catalog/sync` mengecualikan path lokal tersebut (atau menyediakan endpoint `GET /api/toko/logo` / base64 kecil) serta pastikan upsert katalog memakai `ON CONFLICT(id) DO UPDATE`.

### [W-5] Deteksi IP LAN Windows (Adapter Virtual) & Invalidasi Token QR Lama
- **Lokasi:** Design Doc Bagian 3.1 baris 139, 142; PRD Bagian 3.3.A baris 84.
- **Masalah:**
  1. Pada PC Windows dengan WSL2, Hyper-V, VirtualBox, atau VPN, `local_ip_address::local_ip()` sering memilih IP adapter virtual (`172.x.x.x` / `192.168.56.1`) bukan IP Wi-Fi/LAN toko. `generate_pairing_qr()` saat ini tidak menerima parameter `server_ip: Option<String>`, sehingga Admin tidak bisa memilih IP lain dari daftar `local_ips` bila `primary_ip` keliru.
  2. PRD mensyaratkan *"token lama otomatis tidak berlaku saat QR baru dibuat"*, namun Design Doc Bagian 1 & 3.1 belum menuliskan langkah invalidasi token lama (`UPDATE lan_pairing_tokens SET used_at = datetime('now') WHERE used_at IS NULL`) di dalam `generate_pairing_qr`.
- **Saran Perbaikan:** Ubah signature menjadi `generate_pairing_qr(server_ip: Option<String>) -> PairingQrResponse` dan wajibkan invalidasi token aktif sebelumnya saat QR baru dibuat.

### [W-6] Kolom `no_nota` & `kasir_nama` di Monitoring + Pemisahan Validasi Stok Negatif
- **Lokasi:** Design Doc Bagian 2.2 baris 109; Kode Aktual `src-tauri/src/commands/transaksi_cmd.rs:120, 308`.
- **Masalah:**
  1. `transaksi` **tidak memiliki kolom `no_nota`** di SQLite; `no_nota` dihitung lewat window function `ROW_NUMBER() OVER (PARTITION BY strftime('%Y-%m', tanggal) ORDER BY id ASC)` (lihat `transaksi_cmd.rs:308`). Worker harus tahu agar tidak menulis `SELECT t.no_nota`.
  2. `buat_transaksi_penjualan` (`transaksi_cmd.rs:120`) menolak transaksi bila `stok < qty_stok`. Untuk `POST /api/transactions` (offline sync yang mengizinkan stok negatif + `stock_warning = 1`), handler LAN harus memiliki flag/jalur khusus agar tidak tertolak oleh validasi stok ketat transaksi lokal.

### [W-7] Mockup Stitch ke-6 Belum Tergenerate & Hak Akses Rute `/jaringan`
- **Lokasi:** Design Doc Bagian 5.1 baris 203, `WP-5.1` baris 297.
- **Masalah:**
  1. 5 layar Stitch di `projects/14108754635068754822` sudah terverifikasi (`fc3edc7c...`, `a6c9ac66...`, `4b8ebe1a...`, `4ee9fe08...`, `84044ce8...`), sedangkan layar ke-6 (**Panel Server & QR Pairing** untuk `LanNetwork.jsx`) belum tergenerate karena timeout 2×.
  2. `WP-5.1` menambah rute `/jaringan` dan mengedit `src/utils/permissions.js`, tetapi tidak menyebutkan role apa yang boleh mengakses `/jaringan` (apakah hanya `admin` seperti `/toko`, `/users`, `/backup-restore` di `App.jsx:265,282,288`, atau `admin` + `supervisor`?).
- **Saran Perbaikan:** Tetapkan `/jaringan` khusus `admin` (atau `admin`/`supervisor` untuk melihat QR, tapi ganti mode hanya `admin`), dan generate ulang layar ke-6 di Stitch sebelum `WP-5.1` jika ingin konsistensi visual penuh.

### [W-8] Edge Case Client PC: Restart Saat Offline & Penanganan Queue `FAILED`
- **Lokasi:** PRD Bagian 3.3.B, Architecture Keputusan 4, Design Doc Bagian 1 baris 65–76.
- **Masalah:**
  1. Jika Client PC di-restart saat Server/Wi-Fi sedang mati, apakah kasir masih bisa login menggunakan cache lokal atau terblokir total sampai Server online? Belum dispesifikasikan.
  2. Jika 1 item di `offline_tx_queue` gagal permanen (`400`/`404` produk dihapus -> `status = 'FAILED'`), apakah worker FIFO berhenti memblokir item di belakangnya atau melewati ke item `PENDING_SYNC` berikutnya? Belum dispesifikasikan.
- **Saran Perbaikan:** Dokumentasikan bahwa error `4xx` non-auth menandai baris `FAILED` tanpa memblokir antrean FIFO berikutnya (tampil di badge `failed_count`), dan klarifikasi kebijakan login saat offline (apakah `client_pc` wajib online saat login awal atau menyimpan session token 24 jam di `app_runtime_config` agar restart tetap aktif selama belum kedaluwarsa).

---

## NOTE (Perbaikan Minor / Kejelasan)

### [N-1] Detail Kecil `Cargo.toml` & Kompilasi Kondisional Android
- Design Doc Bagian 4.1 baris 171 menulis `tokio-tungstenite = "0.24" (atau futures-util = "0.3")`, padahal `WP-0.1` baris 250 mencantumkan keduanya. `futures-util` memang dibutuhkan untuk `StreamExt`/`SinkExt` bersama `tokio-tungstenite` — hapus kata *"atau"*.
- Architecture Keputusan 1 baris 69 menyebut opsi `#[cfg(not(target_os = "android"))]` untuk Axum, sedangkan Design Doc Bagian 4.1 & `WP-0.1` memasang `axum` tanpa target cfg. Tentukan apakah Axum di-gate `[target.'cfg(not(target_os = "android"))'.dependencies]` atau lintas target agar `@Worker Coder` tidak ragu saat compile Android.

### [N-2] `minWidth: 900` di `tauri.conf.json` & Route Gating `platform === "mobile"`
- `src-tauri/tauri.conf.json:18` menetapkan `minWidth: 900` untuk jendela desktop Tauri, sehingga resize `< 768px` hanya terjadi di browser dev / mobile / tablet.
- `src/App.jsx:264, 267, 287` membatasi `/qris`, `/qris-setup`, `/qris-profil` hanya saat `platform === "mobile"`. Pastikan `MobileLayout` baru tidak memutus rute tersebut saat diakses dari HP di mode `standalone`.

### [N-3] Kelengkapan Daftar File di `WP-2.1`
- `WP-2.1` menambahkan `src-tauri/src/commands/lan_client_cmd.rs` namun belum mencantumkan `src-tauri/src/commands/mod.rs` di daftar file yang diedit (sudah tercantum di `WP-1.2`). Tambahkan `src-tauri/src/commands/mod.rs` ke `WP-2.1` untuk ketepatan daftar file.

---

## Audit Kesiapan `## Detailed Implementation Plan`

| Aspek | Status | Catatan |
| :--- | :--- | :--- |
| Pemisahan `@Worker Coder` (`src-tauri/**`) vs `@Frontend Designer` (`src/**`) | **Lulus (Bersih)** | Nol konflik file lintas agen. Seluruh file Rust/SQL/Android ada di Fase 0–2 (`@Worker Coder`); seluruh file React/CSS ada di Fase 3–5 (`@Frontend Designer`). |
| Urutan Dependensi Fase | **Lulus** | Fase 0 -> 1 -> 2 (backend) dapat berjalan paralel dengan Fase 3 & 4 (UI `Profile.jsx` & Mobile compatibility); Fase 5 menunggu kontrak IPC Fase 1–2 final. |
| Verifikasi & Test Criteria (Fase 6) | **Cukup, perlu 1 tambahan** | Perintah `cargo check`, `cargo test --lib lan_server`, `cargo test --lib lan_client`, `npm run build` sudah jelas. Tambahkan unit test untuk `metode_bayar` lowercase normalization, `revoke_paired_device` cascading ke `lan_sessions`, dan `client_mobile` un-paired login rejection (`403`). |

---

## Daftar Aksi Sebelum GO (Checklist Revisi untuk `@Architect (Elephant)`)
1. **[B-1]** Ubah contoh `metode_bayar` di REST/WS menjadi huruf kecil (`"tunai"`, `"qris"`, `"transfer"`, `"lainnya"`) + normalisasi di backend.
2. **[B-2]** Putuskan kontrak PIN di `POST /api/auth/login` vs skema `kasir_pin` (tanpa `user_id`) dan `lan_sessions.user_id NOT NULL`.
3. **[B-3]** Tambahkan alur startup & routing unauthenticated di `App.jsx` untuk `MobilePairing`, `ServerConfigModal`, hidrasi `AuthState`, dan `lan_logout`.
4. **[B-4]** Selesaikan kontradiksi `buat_transaksi_penjualan` vs `submit_client_transaction`, dan tambahkan `diskon_nominal`, `customer_id`, `sales_id` ke `POST /api/transactions`.
5. **[B-5]** Selaraskan `device_secret` antara PRD & Design Doc, wajibkan cek `lan_paired_devices` saat `client_mobile` login, dan spesifikasi cascading revoke ke `lan_sessions` + WS.
6. **[B-6]** Pertahankan return string di `usePlatform()` dan pisahkan objek detail ke `usePlatformInfo()`.
7. **[W-1 s/d W-8]** Perjelas `network_security_config.xml`, header `Authorization` untuk WS `tokio-tungstenite`, urutan `ensure_column` -> `CREATE UNIQUE INDEX`, seeding `app_runtime_config`, `ON CONFLICT DO UPDATE` catalog sync, parameter `server_ip` opsional pada `generate_pairing_qr` + invalidasi token lama, serta hak akses `/jaringan`.
