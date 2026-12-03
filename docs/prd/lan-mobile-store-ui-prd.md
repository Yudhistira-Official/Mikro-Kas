# PRD: Redesign UI Informasi Toko, Kompatibilitas Mobile, dan Arsitektur Client–Server LAN MikroKas

- **Status:** Revisi Putaran #1 (Siap EGM Goldfish Review Ulang)
- **Repositori Target:** `C:\Users\Yudhis\Documents\CodeProject\Mikro-Kas` (Tauri v2 + React 19 + Vite 7 + Rust/SQLite)
- **Dokumen Terkait:**
  - Architecture: [lan-mobile-store-ui-architecture.md](../architecture/lan-mobile-store-ui-architecture.md)
  - Design & Implementation Plan: [lan-mobile-store-ui-design.md](../designs/lan-mobile-store-ui-design.md)
- **Sumber Spesifikasi:** `user_flow_aplikasi_pos_mikrokas.md`

---

## 1. Latar Belakang & Pernyataan Masalah

MikroKas saat ini berjalan sebagai aplikasi POS lokal (*standalone*) berbasis Tauri v2 + SQLite. Tiga kebutuhan operasional muncul bersamaan:

1. **UI Informasi Toko (`src/pages/Profile.jsx`) belum terstruktur secara visual:** Form data perusahaan (10 field + upload logo & foto QRIS) tampil sebagai tumpukan input linear dengan grid 2 kolom statis (`gridTemplateColumns: "1fr 1fr"` inline) yang kurang rapi di desktop dan pecah pada layar sempit.
2. **Kompatibilitas Handphone (Mobile) belum memadai:**
   - `src/layouts/usePlatform.js` hanya mendeteksi `/android/` lewat `navigator.userAgent`, sehingga perangkat iOS, tablet sempit, dan *viewport* mobile tidak masuk ke tata letak mobile.
   - `src/layouts/MobileLayout.jsx` hanya memiliki 4 tab bottom nav tanpa menu drawer untuk halaman lain, terpotong tombol logout *floating* dari `src/App.jsx`, dan belum memiliki *safe-area* untuk notch/gesture bar.
   - `src/styles/global.css` memiliki `.sales-table-wrap { overflow: visible; }` dan beberapa form/modal belum menyesuaikan layar `< 768px`.
3. **Belum ada operasional multi-perangkat (Client–Server LAN):** Toko yang memakai lebih dari satu kasir PC atau pemilik toko yang ingin memantau omzet/stok dari HP Admin secara *realtime* di jaringan Wi-Fi/LAN lokal belum dapat melakukannya karena semua data terisolasi di SQLite lokal masing-masing perangkat.

---

## 2. Tujuan (Goals) & Non-Tujuan (Non-Goals)

### Tujuan
1. **Redesign UI Informasi Toko (`src/pages/Profile.jsx`)** sesuai mockup Stitch MCP (terverifikasi pada proyek `projects/14108754635068754822`) dengan mempertahankan penuh kontrak 10 field dan 5 command Rust di `src-tauri/src/commands/toko_cmd.rs`.
2. **Kompatibilitas Mobile menyeluruh** pada deteksi platform (`usePlatform.js`), shell navigasi (`MobileLayout.jsx`), komponen bersama (`PageKit.jsx`), stylesheet (`global.css`), `Profile.jsx`, serta halaman operasional inti dan monitoring Admin.
3. **Implementasi Client–Server LAN terpadu** sesuai `user_flow_aplikasi_pos_mikrokas.md` untuk tiga peran perangkat:
   - **MikroKas Server** (host DB, REST API + WebSocket tertanam, deteksi & pemilihan IP/Port LAN, generator QR Pairing berbatas waktu).
   - **Client PC (Kasir)** (konfigurasi IP/Port + uji koneksi `GET /api/health`, login kasir `username + password`, sinkronisasi awal katalog, transaksi online + siaran realtime, antrean offline `PENDING_SYNC` + auto-sync + idempotency, multi-PC, modal Perbarui IP Server).
   - **Client Mobile / HP (Admin)** (Scan QR dari Server -> `POST /api/pairing/verify` -> wajib Login Admin `username + password` -> Dashboard Monitoring Realtime: Ringkasan Hari Ini, Riwayat Transaksi per kasir + detail item, Pantauan Stok menipis/habis, Ganti Server / Putuskan Koneksi).
4. **Kompatibilitas mundur penuh** dengan mode **Standalone (Lokal)** yang sudah ada sehingga pengguna tunggal tidak terganggu.

### Non-Tujuan (Explicit Non-Goals)
- Tidak membangun server cloud/internet publik, relay lintas WAN, atau sinkronisasi antar-cabang beda jaringan.
- Tidak mengganti database SQLite dengan PostgreSQL/MySQL eksternal pada rilis ini.
- Tidak mengubah fungsi `src/pages/TokoSetup.jsx` (halaman multi-profil QRIS) menjadi Informasi Toko.
- Tidak menambahkan login LAN berbasis PIN saja tanpa akun pengguna (fitur login PIN berbasis `kasir_pin.user_id` dicatat sebagai pengembangan lanjutan; `kasir_pin` tetap dipakai untuk otorisasi/unlock kasir lokal pada sesi yang sudah login).
- Tidak memodifikasi dokumen atau artefak migrasi `rune-migration-*` di `docs/`.

---

## 3. Cakupan Fitur & Alur Pengguna

### 3.1. Redesign UI Informasi Toko (`src/pages/Profile.jsx`)
- **Pemetaan Domain:** Halaman `/toko` (`Profile.jsx`) mengelola 1 baris profil perusahaan di tabel `toko` (`id = 1`) via command Rust eksisting:
  - `get_toko`, `save_toko`, `save_toko_foto`, `save_toko_logo`, `clear_toko_logo`.
- **10 Field Wajib Dipertahankan:** `nama_toko` (wajib), `alamat`, `telepon`, `email`, `website`, `npwp`, `deskripsi`, `qris_statis`, `qris_foto_path`, `logo_path`.
- **Integrasi Desain Stitch MCP:** Tata letak visual mengikuti hasil mockup Stitch dari `@Frontend Designer` (Project ID & Screen ID terverifikasi pada Design Doc Bagian 5.1) dengan pengelompokan kartu yang jelas: Identitas & Logo, Kontak & Legalitas, Pembayaran QRIS, serta pratinjau yang responsif di desktop maupun mobile.
- **Event Sinkronisasi UI:** Penyimpanan dan penghapusan logo tetap memicu `window.dispatchEvent(new Event("toko-saved"))` agar `App.jsx`, `Sidebar.jsx`, dan `Login.jsx` langsung menyegarkan nama/logo toko.

### 3.2. Kompatibilitas UI Handphone (Mobile-Friendly)
- **Deteksi Platform (`src/layouts/usePlatform.js`):**
  - Mendeteksi perangkat mobile dari UA (`/android|iphone|ipad|ipod|mobile/i`) **atau** *viewport* sempit (`window.matchMedia("(max-width: 767px)")`) secara reaktif saat jendela di-resize.
  - **Kompatibilitas balik penuh:** `usePlatform()` tetap mengembalikan string primitif `"mobile" | "desktop"` (dipakai langsung oleh `App.jsx`), sementara detail tambahan `{ platform, isMobileViewport, isTouchDevice }` diekspor melalui hook baru `usePlatformInfo()`.
- **Shell & Navigasi Mobile (`src/layouts/MobileLayout.jsx` & `src/App.jsx`):**
  - Menghapus elemen logout *floating* dari `App.jsx` yang menimpa header mobile; memindahkan info pengguna & tombol keluar ke header/drawer `MobileLayout.jsx`.
  - Menambahkan *bottom sheet* / drawer menu "Lainnya" agar seluruh rute yang diizinkan oleh `canAccessPath()` dapat diakses dari HP.
  - Rute mobile eksisting `/qris`, `/qris-setup`, dan `/qris-profil` tetap dapat diakses saat `mode === "standalone"` dan `platform === "mobile"`.
  - Menerapkan *safe-area inset* (`env(safe-area-inset-top)`, `env(safe-area-inset-bottom)`) dan target sentuh minimal `44x44px`.
  - Menyediakan varian navigasi khusus saat aplikasi berjalan pada mode **Client Mobile (Admin Monitoring)**: tab `Ringkasan`, `Riwayat`, `Stok`, dan `Server`.
- **Responsivitas Komponen & Halaman (`global.css`, `PageKit.jsx`, `Profile.jsx`, dll.):**
  - `.sales-table-wrap` memakai `overflow-x: auto; -webkit-overflow-scrolling: touch;` di mobile (atau pola kartu responsif pada layar `< 640px`).
  - `FormModal` tampil sebagai *full-width bottom sheet* / modal dengan scroll internal pada layar `< 768px`.
  - Semua grid form 2 kolom (termasuk `Profile.jsx`) otomatis menumpuk 1 kolom pada `< 768px` tanpa *horizontal overflow*.

### 3.3. Fitur Client–Server LAN

#### A. MikroKas Server (Komputer Utama Toko)
1. Admin memilih/mengaktifkan mode **Server** di halaman **Jaringan & Perangkat** (`/jaringan`, khusus peran `admin`).
2. Backend Rust menyalakan layanan HTTP REST API + WebSocket tertanam (port default `8080`, dapat dikonfigurasi) dan mendeteksi daftar IPv4 LAN aktif (mis. `192.168.1.50`), dengan opsi bagi Admin memilih IP LAN yang tepat apabila PC memiliki adapter virtual (WSL2/Hyper-V/VPN).
3. Layar utama / panel status Server menampilkan **IP Address & Port** aktif (dengan tombol salin) untuk diinput di Client PC.
4. Menu **Hubungkan Perangkat Mobile (QR Pairing)**:
   - Admin memilih IP LAN (default `primary_ip`) lalu klik **Buat QR Pairing**.
   - Server menginvalidasi token pairing aktif sebelumnya, membuat `pairing_token` acak sekali pakai dengan masa berlaku **5 menit** (300 detik), dan merender QR Code dengan payload JSON:
     ```json
     {
       "app": "mikrokas",
       "server_ip": "192.168.1.50",
       "port": 8080,
       "pairing_token": "pr_98a7sd6f5a"
     }
     ```
   - Menampilkan hitung mundur masa berlaku token dan tombol **Refresh QR**; token lama otomatis tidak berlaku saat QR baru dibuat atau sudah dipakai.

#### B. Client PC (Kasir)
1. **Setup Awal & Validasi Koneksi:**
   - Saat startup dalam mode Client PC, aplikasi memuat konfigurasi lokal (`get_runtime_config()`).
   - Jika `server_ip` belum ada atau tidak terjangkau, tampil modal **Konfigurasi Server** (`server_ip`, `port`, tombol **Uji Koneksi & Simpan**) sebelum/di atas layar Login.
   - Tombol memanggil `GET /api/health`. Jika sukses (`status: "ok"`), konfigurasi disimpan dan pengguna diarahkan ke **Login Kasir**. Jika gagal, tampil pesan diagnosa yang jelas (jaringan Wi-Fi/LAN sama, Firewall port 8080).
2. **Login & Sinkronisasi Awal:**
   - Kasir login menggunakan akun (`username` + `password`) yang terdaftar di Server (`POST /api/auth/login`). `kasir_pin` tetap dipakai hanya untuk otorisasi/unlock kasir lokal di sesi yang sudah login.
   - Sesi login LAN (`session_token`, `cached_user_json`, `session_expires_at`) disimpan di `app_runtime_config` sehingga apabila Client PC di-restart saat Wi-Fi mati, kasir tetap dapat beroperasi offline selama sesi 24 jam belum kedaluwarsa.
   - Setelah login, Client PC menarik snapshot katalog terbaru (produk, harga, kategori, stok, profil toko) via `GET /api/catalog/sync` ke cache SQLite lokal agar pencarian POS tetap cepat.
3. **Transaksi Online & Offline Queue:**
   - **Online:** Checkout mengirim transaksi lewat `submit_client_transaction` (`POST /api/transactions`) beserta `client_tx_uuid` (*idempotency key*), `metode_bayar` huruf kecil (`"tunai" | "qris" | "transfer" | "lainnya"`), serta `diskon_nominal`, `customer_id`, dan `sales_id`. Server menyimpan transaksi ke DB pusat, memotong stok, dan menyiarkan event realtime ke HP Admin via WebSocket.
   - **Offline:** Jika koneksi ke Server terputus/timeout, transaksi disimpan ke antrean lokal (`offline_tx_queue`) berstatus `PENDING_SYNC` dengan `client_tx_uuid` yang sama. Indikator status menampilkan jumlah antrean tertunda (`pending_count`) maupun gagal permanen (`failed_count`). Begitu koneksi pulih, worker otomatis mengirim ulang antrean secara FIFO; item yang ditolak `4xx` non-auth ditandai `FAILED` tanpa memblokir item `PENDING_SYNC` berikutnya.
4. **Multi Client PC & Perubahan IP Server:**
   - Mendukung banyak Client PC kasir terhubung ke IP Server yang sama secara bersamaan; setiap transaksi mencatat `source_device_id` dan `user_id` kasir.
   - Jika saat startup atau sync koneksi gagal karena IP Server berubah, Client PC otomatis memunculkan modal **Perbarui IP Server** yang sudah terisi nilai IP & port lama agar mudah diedit.

#### C. Client Mobile / HP (Admin Monitoring)
1. **Pairing via Scan QR:**
   - Saat startup dalam mode `client_mobile`, jika `server_ip` kosong, aplikasi langsung menampilkan layar **Scan QR dari Server** (`MobilePairing`) sebelum gerbang `/login`.
   - Aplikasi memvalidasi format payload JSON (`app === "mikrokas"`, `server_ip`, `port`, `pairing_token`), lalu memanggil `POST /api/pairing/verify` beserta identitas perangkat (`device_id`, `device_name`).
   - Jika token valid & belum kedaluwarsa, Server mendaftarkan perangkat beserta `device_secret_hash` dan mengembalikan `device_secret`. HP menyimpan konfigurasi Server & `device_secret` di `app_runtime_config`, lalu Admin **wajib diarahkan ke layar Login Admin** (`username + password`). **QR tidak pernah memberikan akses langsung tanpa login.**
   - Saat `POST /api/auth/login`, perangkat `client_mobile` wajib menyertakan `device_id` + `device_secret` yang valid dan belum dicabut.
   - Jika token kedaluwarsa/tidak valid, tampil pesan meminta Admin me-refresh QR di layar Server.
2. **Dashboard Monitoring Realtime:**
   - Terhubung ke WebSocket Server (`GET /ws/events` dengan header `Authorization: Bearer <token>`) dengan fallback *polling* otomatis bila WebSocket terputus.
   - **Ringkasan Hari Ini:** Total omzet, jumlah transaksi/struk, dan rincian metode pembayaran terpopuler.
   - **Riwayat Transaksi:** Daftar transaksi lengkap dengan filter/info kasir serta detail item per transaksi.
   - **Pantauan Stok:** Daftar produk dengan stok menipis (`stok <= stok_minimum`) dan habis (`stok <= 0`) beserta indikator visual.
   - **Ganti Server / Putuskan Koneksi:** Menghapus konfigurasi server, `device_secret`, & sesi lokal, memutus WS, lalu kembali ke layar **Hubungkan Ulang (Scan QR)**.

---

## 4. Batasan Keamanan, Edge Cases & Penanganan Error

1. **QR Dipindai Pihak Tidak Berwenang / Kedaluwarsa:** Token pairing hanya berlaku 5 menit, sekali pakai (*single-use*), dan hanya mendaftarkan perangkat (`device_id` + `device_secret`); akses data tetap wajib melewati autentikasi akun ber-role `admin` / `supervisor`.
2. **Enforcement Pairing & Revokasi Instan:**
   - `POST /api/auth/login` untuk `client_mobile` menolak (`403 Forbidden`) perangkat yang belum paired, `device_secret` tidak cocok, atau sudah dicabut (`revoked_at IS NOT NULL`).
   - Saat Admin mencabut perangkat di Server (`revoke_paired_device`), Server secara atomik menandai `lan_paired_devices.revoked_at`, mencabut semua `lan_sessions` milik `device_id` tersebut, dan memutus paksa koneksi WebSocket aktifnya.
3. **Role Enforcement:**
   - Client Mobile Monitoring menolak login akun ber-role `kasir` atau `inventori` (`403 Forbidden`).
   - Client PC menerima `kasir`, `admin`, `supervisor`.
   - Rute `/jaringan` khusus peran `admin`.
4. **Duplikasi Transaksi saat Koneksi Flaky:** Setiap transaksi dari Client PC membawa `client_tx_uuid` (UUID v4). Jika Server menerima `client_tx_uuid` yang sudah tersimpan, Server mengembalikan respons sukses idempoten (`200 OK`, `already_synced: true`) tanpa memotong stok dua kali.
5. **Konflik Stok & Antrean `FAILED` Saat Offline Sync:** Jika stok di Server berubah saat Client PC offline dan stok menjadi kurang saat sync masuk, transaksi tetap dicatat agar pembukuan kasir tidak hilang, stok diizinkan negatif sementara, dan transaksi ditandai `stock_warning: true`. Jika item mendapat error `4xx` non-auth (mis. produk telah dihapus permanen), item ditandai `FAILED` agar tidak memblokir antrean FIFO di belakangnya.
6. **Keamanan Jaringan Android:** Seluruh komunikasi HTTP/WS LAN dijalankan melalui klien Rust (`reqwest` + `tokio-tungstenite`) dan media logo/QRIS disinkronkan via payload/cache lokal, sehingga Android WebView tidak memerlukan izin cleartext global (`cleartextTrafficPermitted="false"`).
7. **Mode Standalone Tetap Utuh:** Instalasi lama tanpa konfigurasi jaringan tetap berjalan pada mode `standalone` tanpa menyalakan port jaringan dan tanpa mengubah perilaku IPC lokal.

---

## 5. Kriteria Penerimaan (Acceptance Criteria)

### AC-1: Redesign UI Informasi Toko (`Profile.jsx`)
- [ ] Seluruh 10 field (`nama_toko`, `alamat`, `telepon`, `email`, `website`, `npwp`, `deskripsi`, `qris_statis`, `qris_foto_path`, `logo_path`) tersimpan dan termuat ulang dengan benar melalui `get_toko` dan `save_toko`.
- [ ] Upload logo (`save_toko_logo`), hapus logo (`clear_toko_logo`), dan upload foto QRIS (`save_toko_foto`) berfungsi dan memicu event `toko-saved`.
- [ ] Tampilan mengikuti struktur desain Stitch terverifikasi, rapi di desktop (`>= 1024px`) dan tidak overflow di mobile (`360px`–`430px`).

### AC-2: Kompatibilitas Mobile
- [ ] `usePlatform()` tetap mengembalikan `"mobile" | "desktop"` (Android, iOS, dan jendela sempit `<= 767px` secara reaktif) dan `usePlatformInfo()` mengembalikan `{ platform, isMobileViewport, isTouchDevice }`.
- [ ] `MobileLayout.jsx` tidak tertimpa tombol logout floating dari `App.jsx`, memiliki drawer menu "Lainnya", mempertahankan rute `/qris`, `/qris-setup`, `/qris-profil` pada mode `standalone`, dan mematuhi *safe-area* perangkat.
- [ ] Halaman inti (`Dashboard`, `Transaksi`, `Produk`, `Profile`, `Riwayat`, dan `MobileMonitoring`) dapat digunakan pada lebar `360px` tanpa *horizontal scroll* halaman utama.

### AC-3: MikroKas Server & QR Pairing
- [ ] Server dapat diaktifkan pada port terkonfigurasi (default `8080`), menampilkan daftar IPv4 LAN aktif (termasuk opsi pilih IP bila ada adapter virtual), dan merespons `GET /api/health` dari perangkat lain di LAN yang sama.
- [ ] Menu QR Pairing menginvalidasi token lama, menghasilkan QR dengan payload `{app, server_ip, port, pairing_token}` yang kedaluwarsa setelah 5 menit, dan tidak dapat dipakai ulang setelah 1x verifikasi sukses.

### AC-4: Client PC (Kasir)
- [ ] Client PC menampilkan modal Konfigurasi Server sebelum/di atas Login saat belum terkonfigurasi, menguji koneksi ke `GET /api/health`, dan memunculkan modal **Perbarui IP Server** (terisi IP lama) saat IP Server berubah.
- [ ] Kasir dapat login (`username + password`) ke Server, menarik katalog awal, mengirim transaksi lengkap (`diskon_nominal`, `customer_id`, `sales_id`, `metode_bayar` huruf kecil) via `submit_client_transaction` baik online maupun offline (`PENDING_SYNC`) tanpa duplikasi saat online kembali, serta tetap dapat bertransaksi saat restart dalam kondisi offline selama sesi 24 jam masih berlaku.
- [ ] Minimal 2 Client PC dapat mengirim transaksi ke 1 Server secara bersamaan dengan data terakumulasi akurat.

### AC-5: Client Mobile / HP (Admin)
- [ ] HP Admin membuka layar Scan QR (`MobilePairing`) sebelum `/login`, memverifikasi pairing via `POST /api/pairing/verify` (menyimpan `device_secret`), dan wajib login dengan akun `username + password` ber-role `admin`/`supervisor` (`403` untuk role lain atau perangkat belum paired/dicabut).
- [ ] Dashboard Monitoring HP Admin menerima update realtime melalui WebSocket (`Authorization: Bearer <token>`), menampilkan Ringkasan Hari Ini, Riwayat Transaksi per kasir + detail item, dan Pantauan Stok menipis/habis.
- [ ] Opsi Ganti Server / Putuskan Koneksi menghapus sesi, `device_secret`, & konfigurasi server lokal, memutus WS, dan mengembalikan ke alur Scan QR.

---

## 6. Rencana Implementasi Terperinci

Rencana kerja fase demi fase beserta pemisahan tugas tegas antara `@Worker Coder` (`src-tauri/**`) dan `@Frontend Designer` (`src/**`) dijabarkan lengkap pada bagian `## Detailed Implementation Plan` di [docs/designs/lan-mobile-store-ui-design.md](../designs/lan-mobile-store-ui-design.md#detailed-implementation-plan).
