# EGM Goldfish Re-Review (Putaran #2): Redesign Informasi Toko, Mobile UI, & Client–Server LAN MikroKas

- **Tanggal Review:** 2026-12-02
- **Mode:** `egm-review` (Putaran #2 — Audit Pra-Implementasi atas Revisi Putaran #1)
- **Laporan Referensi Putaran #1 (tidak diubah):** [lan-mobile-store-ui-goldfish-review.md](lan-mobile-store-ui-goldfish-review.md)
- **Verdict:** **GO (Siap Implementasi)** — Seluruh **6 Blocker (B-1 s/d B-6)**, **8 Warning (W-1 s/d W-8)**, dan **3 Note (N-1 s/d N-3)** dari Putaran #1 telah diselesaikan secara konsisten lintas PRD, Architecture, dan Design Doc serta selaras dengan kode sumber aktual. Seluruh **6/6 mockup Stitch MCP** terverifikasi eksis. Terdapat **0 Blocker**, **0 Warning**, dan **3 Catatan Implementasi Minor (`R2-N1` s/d `R2-N3`)** untuk perhatian `@Worker Coder` dan `@Frontend Designer` saat coding.

---

## 1. Dokumen & Sumber Pembanding yang Diaudit

- **PRD (Revisi #1):** `docs/prd/lan-mobile-store-ui-prd.md`
- **Architecture (Revisi #1):** `docs/architecture/lan-mobile-store-ui-architecture.md`
- **Design & Implementation Plan (Revisi #1):** `docs/designs/lan-mobile-store-ui-design.md`
- **Kode Aktual (`Mikro-Kas`):** `src-tauri/Cargo.toml`, `src-tauri/src/db.rs`, `src-tauri/src/lib.rs`, `src-tauri/src/commands/transaksi_cmd.rs`, `src-tauri/src/commands/user_cmd.rs`, `src-tauri/src/commands/toko_cmd.rs`, `src-tauri/src/commands/produk_cmd.rs`, `src-tauri/migrations/001_init.sql`, `src-tauri/gen/android/app/src/main/AndroidManifest.xml`, `src/App.jsx`, `src/utils/permissions.js`, `package.json`.
- **Stitch MCP (`projects/14108754635068754822`):** 6/6 screen terverifikasi, termasuk screen #6 (`4850987ae08d44849622a91022e83915`) melalui pemanggilan langsung `stitch.get_screen`.

---

## 2. Matriks Verifikasi Temuan Putaran #1

### A. Blocker (6/6 Terselesaikan)

| ID | Ringkasan Temuan Putaran #1 | Verifikasi Revisi Putaran #2 | Status |
| :--- | :--- | :--- | :--- |
| **B-1** | Case `metode_bayar` huruf besar melanggar `CHECK` SQLite `001_init.sql:43` | Seluruh kontrak REST & WS di PRD (baris 98, 155) dan Design Doc (baris 111, 127–129, 144, 181, 311, 361) memakai huruf kecil (`"tunai"`, `"qris"`, `"transfer"`, `"lainnya"`) + normalisasi `trim().to_ascii_lowercase()` & validasi `400 Bad Request` di backend + unit test di Fase 6. | **LULUS** |
| **B-2** | Kontrak login PIN tidak cocok dengan `kasir_pin` (tanpa `user_id`) & `lan_sessions.user_id NOT NULL` | Diputuskan tegas (PRD baris 40, 94, 108; Architecture Keputusan 2; Design Doc baris 119, 173): `POST /api/auth/login` wajib `username + password` (bcrypt `users`); `kasir_pin` hanya untuk otorisasi/unlock lokal pasca-login; login LAN via PIN saja dicatat sebagai Non-Goal. | **LULUS** |
| **B-3** | Gerbang auth `App.jsx` memblokir Pairing QR & Setup Server; hidrasi `AuthState` & `lan_logout` belum spesifik | Design Doc Bagian 5.4.A (baris 259–275), `WP-2.1` (baris 321), dan `WP-4.1` (baris 341) mendefinisikan Startup State Machine (`get_runtime_config()` lebih dulu sebelum `/login`), merender `MobilePairing` / `ServerConfigModal` sebelum `/login`, menghidrasi `AuthState` saat `lan_login`, dan memanggil `lan_logout` + `disconnect_monitoring_ws` di `handleLogout`. | **LULUS** |
| **B-4** | Kontradiksi `buat_transaksi_penjualan` vs `submit_client_transaction` & hilangnya `diskon_nominal`, `customer_id`, `sales_id` | Architecture Keputusan 3 (baris 87, 90, 123), PRD (baris 98, 155), dan Design Doc (baris 127, 180–182, 282, 323, 354) selaras penuh pada kontrak tunggal `submit_client_transaction` (menjaga `buat_transaksi_penjualan` sinkron murni) serta menyertakan `diskon_nominal`, `customer_id`, dan `sales_id`. | **LULUS** |
| **B-5** | Kontradiksi `device_secret`, bypass pairing `client_mobile`, & revokasi tidak tuntas | `device_secret` / `device_secret_hash` konsisten di PRD, Architecture, skema DB (`app_runtime_config`, `lan_paired_devices`), `POST /api/pairing/verify`, dan `POST /api/auth/login` (`403` jika belum paired / secret salah / dicabut / bukan admin/supervisor). `revoke_paired_device` atomik ke `lan_paired_devices.revoked_at`, `lan_sessions.revoked_at`, dan `WsClientRegistry`. | **LULUS** |
| **B-6** | Breaking change `usePlatform()` terhadap `App.jsx` (`platform === "mobile"`) | PRD (baris 57, 145) dan Design Doc (baris 246–248, 340) mempertahankan `usePlatform()` mengembalikan string `"mobile" | "desktop"` dan memisahkan objek detail ke hook baru `usePlatformInfo()`. | **LULUS** |

### B. Warning (8/8 Terselesaikan)

| ID | Ringkasan Temuan Putaran #1 | Verifikasi Revisi Putaran #2 | Status |
| :--- | :--- | :--- | :--- |
| **W-1** | False compromise Keputusan 5 (`cleartextTrafficPermitted="true"` global) | Architecture Keputusan 5 (baris 110–114) & Design Doc Bagian 4.2 (baris 208–217) konsisten memakai `<base-config cleartextTrafficPermitted="false" />` karena semua transport LAN memakai socket Rust (`reqwest`/`tokio-tungstenite`) dan logo disinkronkan via `logo_base64` ke cache lokal. | **LULUS** |
| **W-2** | Token WS di query string `?token=` | Architecture (baris 44, 87, 127), PRD (baris 112, 160), dan Design Doc (baris 134, 189, 312, 324) mewajibkan header `Authorization: Bearer <token>` pada HTTP Upgrade `GET /ws/events` dan melarang `?token=`. | **LULUS** |
| **W-3** | Urutan `ensure_column` -> `CREATE UNIQUE INDEX`, seeding `app_runtime_config`, & klaim WAL di `db.rs` | Design Doc Bagian 1 (baris 13, 86–102) & `WP-0.1`: melarang `include_str!` `043_toko_qris_foto.sql`, membuat `idx_transaksi_client_tx_uuid` setelah `ensure_column`, menambahkan `ensure_runtime_config(&conn)`, mengaktifkan WAL dinamis di desktop saat `server`, dan Architecture baris 133 meluruskan serialisasi single `Mutex<Connection>`. | **LULUS** |
| **W-4** | Risiko FK `INSERT OR REPLACE` & path gambar lokal Server di `catalog/sync` | Design Doc (baris 126, 179, 311, 322) mewajibkan `INSERT INTO ... ON CONFLICT(id) DO UPDATE SET ...`, mengecualikan `logo_path`/`qris_foto_path`, dan menyediakan `logo_base64 <= 200 KB` yang di-cache di `store_photos/synced_logo.png`. | **LULUS** |
| **W-5** | Pemilihan IP LAN Windows (adapter virtual) & invalidasi token QR lama | `generate_pairing_qr(server_ip: Option<String>)` (Design Doc baris 163–165, 279, 315, 351) menyediakan pilihan IP dari `local_ips` dan mewajibkan `UPDATE lan_pairing_tokens SET used_at = datetime('now') WHERE used_at IS NULL` sebelum membuat token baru. | **LULUS** |
| **W-6** | `no_nota` bukan kolom fisik & pemisahan validasi stok negatif LAN | Design Doc (baris 103–104, 127, 129–130, 311, 314, 365) menspesifikasikan window function `ROW_NUMBER()` untuk `no_nota` (selaras `transaksi_cmd.rs:308`) dan helper internal jalur LAN terpisah untuk izin stok negatif + `stock_warning = 1`. | **LULUS** |
| **W-7** | Screen Stitch #6 belum tergenerate & hak akses rute `/jaringan` | Screen #6 (`4850987ae08d44849622a91022e83915`) terverifikasi eksis; rute `/jaringan` dibatasi khusus peran `admin` di seluruh dokumen. | **LULUS** |
| **W-8** | Client PC restart saat offline & antrean `FAILED` non-blocking | `cached_user_json` + `session_expires_at` menjaga operasi offline 24 jam saat restart; error `4xx` non-auth menandai `FAILED` tanpa memblokir item `PENDING_SYNC` berikutnya (`401`/`403` menghentikan batch untuk re-login). | **LULUS** |

### C. Note (3/3 Terselesaikan)

| ID | Ringkasan Temuan Putaran #1 | Verifikasi Revisi Putaran #2 | Status |
| :--- | :--- | :--- | :--- |
| **N-1** | `futures-util` tanpa kata *"atau"* & target cfg Android untuk `axum`/`tower-http` | Design Doc Bagian 4.1 (baris 196–206) & `WP-0.1` (baris 303) memisahkan `axum` & `tower-http` di bawah `[target.'cfg(not(target_os = "android"))'.dependencies]` serta mencantumkan `tokio-tungstenite` dan `futures-util` bersamaan. | **LULUS** |
| **N-2** | Catatan `minWidth: 900` & preservasi `/qris*` pada `standalone` + `mobile` | Tercatat eksplisit di PRD (baris 61, 146) dan Design Doc (baris 249, 252, 342, 380). | **LULUS** |
| **N-3** | Daftar file `WP-2.1` belum mencantumkan `src-tauri/src/commands/mod.rs` | `src-tauri/src/commands/mod.rs` kini tercantum di `WP-2.1` (Design Doc baris 319). | **LULUS** |

---

## 3. Verifikasi Mockup Stitch MCP (6/6 Lengkap)

Seluruh 6 layar pada proyek `projects/14108754635068754822` terverifikasi lengkap dan cocok dengan Design Doc Bagian 5.1:
1. `fc3edc7cecee4f17be9e7a80a473f87d` — Informasi Toko Desktop (`2560×2770`) — Terverifikasi (Putaran #1)
2. `a6c9ac6628e542b4a6704af10aed25c2` — Informasi Toko Mobile (`780×4796`) — Terverifikasi (Putaran #1)
3. `4b8ebe1ab3f941ab85459ed39c396751` — Showcase Mobile UI (`780×2796`) — Terverifikasi (Putaran #1)
4. `4ee9fe08c91b475ca8602de3409a076b` — Konfigurasi Server & Sinkronisasi Client PC (`2560×3168`) — Terverifikasi (Putaran #1)
5. `84044ce86c1046639b5e4733e91181cc` — Dashboard Monitoring & Scan QR Mobile Admin (`780×3322`) — Terverifikasi (Putaran #1)
6. `4850987ae08d44849622a91022e83915` — **MikroKas Server - Jaringan & QR Pairing (`2560×3602`, `DESKTOP`)** — **Terverifikasi live via `stitch.get_screen` (Putaran #2)**

---

## 4. Audit Risiko Baru & Catatan Implementasi Minor (Non-Blocking)

Tidak ditemukan Blocker maupun Warning baru yang menghambat kompilasi, keamanan pairing/auth, atau kontrak IPC. Terdapat **3 catatan implementasi minor** agar eksekusi `@Worker Coder` dan `@Frontend Designer` berjalan mulus tanpa *gotcha*:

### [R2-N1] Hidrasi `AuthState` Rust Saat `client_pc` Restart dalam Kondisi Offline
- **Lokasi:** Design Doc Bagian 5.4.A baris 269, `WP-2.1` baris 321; Kode Aktual `src-tauri/src/commands/user_cmd.rs:6,11`.
- **Detail:** `AuthState` di Rust bersifat *process-memory only* (kembali `None` saat restart). Ketika `client_pc` di-restart saat Wi-Fi mati dan masuk mode **Kasir Offline** memakai `cached_user_json` yang belum kedaluwarsa (`session_expires_at > now`), pastikan sisi Rust juga menghidrasi `AuthState` (mis. saat `setup()` di `lib.rs` atau di dalam command `get_runtime_config()` / helper `restore_cached_lan_session()`), bukan hanya state React `currentUser`. Dengan begitu, event `user-updated` atau command lokal yang memanggil `get_current_user` / `require_authenticated(&auth)` tetap konsisten.

### [R2-N2] Guard Eksplisit `/jaringan` pada `canAccessPath` di `src/utils/permissions.js`
- **Lokasi:** Design Doc `WP-5.1` baris 350; Kode Aktual `src/utils/permissions.js:6-9`.
- **Detail:** Saat ini `canAccessPath(role, path)` langsung mengembalikan `true` untuk `role === "admin" || role === "supervisor"`. Saat mengedit `src/utils/permissions.js` di `WP-5.1`, tambahkan pengecekan `if (path === "/jaringan") return role === "admin";` **sebelum** baris `admin || supervisor`, agar drawer `MobileLayout` maupun `RoleGuard` benar-benar menutup `/jaringan` dari `supervisor`.

### [R2-N3] Catatan `network_security_config.xml` Saat `tauri android dev` & Pengambilan `hostname`
- **Lokasi:** Design Doc Bagian 1 baris 99, Bagian 4.2 baris 210–217; Kode Aktual `src-tauri/gen/android/app/src/main/AndroidManifest.xml:25`, `src-tauri/Cargo.toml`.
- **Detail:**
  1. `AndroidManifest.xml:25` saat ini memiliki `android:usesCleartextTraffic="${usesCleartextTraffic}"`. Pada Android 7.0+ (API 24+), `android:networkSecurityConfig` mengesampingkan atribut `usesCleartextTraffic`. `<base-config cleartextTrafficPermitted="false" />` di `res/xml/network_security_config.xml` sudah tepat untuk Release APK; jika nanti pengembang menjalankan `tauri android dev` yang membutuhkan akses WebView ke Vite dev server HTTP, tambahkan varian `src/debug/res/xml/network_security_config.xml` khusus *debug build type* (tanpa mengubah kebijakan ketat `main`/Release).
  2. Di `WP-0.1` (`ensure_runtime_config(&conn)`), ambil `device_name` menggunakan `std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_else(|_| "MikroKas-Device".to_string())` agar tidak perlu menambah crate `hostname` di luar daftar `Cargo.toml`.

---

## 5. Kesiapan `## Detailed Implementation Plan` & Keputusan Akhir

- **Pemisahan File (`@Worker Coder` vs `@Frontend Designer`):** Tetap **100% bersih tanpa konflik file** (`src-tauri/**` eksklusif di Fase 0–2 untuk `@Worker Coder`; `src/**` eksklusif di Fase 3–5 untuk `@Frontend Designer`).
- **Paket Dependensi Frontend:** `@zxing/browser`, `@zxing/library`, dan `jsqr` sudah terpasang di `package.json:18-21` — tidak perlu instalasi paket npm baru.
- **Paket Dependensi Backend:** `qrcode`, `image`, `base64`, `bcrypt`, `rand`, `chrono`, `rusqlite` sudah tersedia di `src-tauri/Cargo.toml`; tambahan `tokio`, `reqwest`, `tokio-tungstenite`, `futures-util`, `local-ip-address`, `uuid`, `sha2`, dan target-gated `axum`/`tower-http` sudah konsisten.
- **Cakupan Unit Test & E2E (Fase 6):** Lengkap mencakup seluruh skenario keamanan, idempotency, offline queue, dan responsivitas mobile.

### Keputusan Akhir: **GO — Siap Masuk Tahap Implementasi**
Dokumen PRD, Architecture, dan Design Doc beserta `## Detailed Implementation Plan` dinyatakan lulus EGM Goldfish Review Putaran #2 dan siap dieksekusi oleh `@Worker Coder` (Fase 0–2) serta `@Frontend Designer` (Fase 3–5).
