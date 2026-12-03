# EGM Drift Check Report: Redesign Informasi Toko, Mobile UI, & Client–Server LAN MikroKas

- **Tanggal Audit:** 2026-12-02
- **Mode:** `egm-drift-check` (Audit kesesuaian kode aktual terhadap PRD, Architecture, Design Doc, & catatan Review Putaran #2)
- **Repositori:** `C:\Users\Yudhis\Documents\CodeProject\Mikro-Kas`
- **Keputusan Akhir:** **CONDITIONAL GO (Lulus Audit Drift — 1 Blocker Verifikasi Test Wajib Diselesaikan)**
  - **Kesesuaian Spesifikasi & Kontrak (`WP-0.1` s/d `WP-5.3`, `R2-N1` s/d `R2-N3`):** **0 Blocker Drift, 0 Celah Keamanan, 0 Konflik Kontrak IPC/REST/WS.** Seluruh paket kerja backend dan frontend terimplementasi konsisten; `Profile.jsx`, `TokoSetup.jsx`, dan `buat_transaksi_penjualan` bebas regresi.
  - **Blocker Verifikasi Fase 6:** `cargo check` dan `npm run build` **LULUS**, tetapi `cargo test --lib lan_server` dan `cargo test --lib lan_client` **gagal kompilasi** (`error[E0432]`) akibat 6 import test yang tidak cocok pada file pra-eksis `src-tauri/src/commands/shift_cmd.rs:30-32`. Wajib diperbaiki agar seluruh unit test wajib Fase 6 benar-benar tereksekusi hijau sebelum merge/rilis.

---

## Ringkasan Verifikasi Build & Test Aktual

| Perintah Verifikasi (Design Doc Fase 6) | Hasil | Detail |
| :--- | :--- | :--- |
| `cargo check` (`src-tauri`) | **LULUS** | Exit code `0` (`0.73s`), nol error kompilasi. |
| `npm run build` (`vite build`) | **LULUS** | Exit code `0` (`10.61s`, 622 modules). |
| `cargo test --lib lan_server` | **GAGAL KOMPILASI TEST** | Terblokir `error[E0432]` di `src-tauri/src/commands/shift_cmd.rs:30-32` (`pendapatan_aktual`, `persisted_keys`, `total_akhir`, `total_awal`, `validate_qty`, `variance` vs nama aktual berawalan `_`). |
| `cargo test --lib lan_client` | **GAGAL KOMPILASI TEST** | Terblokir error kompilasi test yang sama di `shift_cmd.rs:30-32`. |

---

## Hasil Deteksi Drift per Dokumen Acuan

## `docs/prd/lan-mobile-store-ui-prd.md`

- No drift detected.
  - Seluruh fitur inti terverifikasi di kode aktual: 10 field & 5 command `toko_cmd.rs` + `toko-saved` pada `src/pages/Profile.jsx`, `src/pages/TokoSetup.jsx` tidak diubah, `usePlatform()` tetap mengembalikan string `"mobile" | "desktop"` + `usePlatformInfo()` (`src/layouts/usePlatform.js`), drawer "Lainnya" & hapus tombol logout floating (`src/layouts/MobileLayout.jsx`, `src/App.jsx`), rute `/qris*` tetap utuh, QR Pairing 5 menit single-use + invalidasi token lama, `device_secret` + login wajib `username + password`, `submit_client_transaction` + offline queue `PENDING_SYNC`/`FAILED`, serta Dashboard Monitoring Realtime (`src/pages/MobileMonitoring.jsx`).

## `docs/architecture/lan-mobile-store-ui-architecture.md`

- No drift detected.
  - Single-binary 4 mode (`standalone`, `server`, `client_pc`, `client_mobile`), gating `[target.'cfg(not(target_os = "android"))'.dependencies]` untuk `axum` & `tower-http` (`src-tauri/Cargo.toml:49-51`), `spawn_blocking` pada `DbState(Mutex<Connection>)` (`src-tauri/src/lan_server/mod.rs:105-121`), `LanEventBus` + `WsClientRegistry` (`src-tauri/src/lan_server/events.rs`), rate limit 10 gagal/5 menit (`src-tauri/src/lan_server/auth.rs:65-97`), header wajib `Authorization: Bearer <token>` pada REST & WS tanpa `?token=` (`routes.rs:41-54`, `ws.rs:21`, `ws_client.rs:127-129`), `network_security_config.xml` ketat (`cleartextTrafficPermitted="false"`), dan WAL dinamis desktop pada mode `server` (`db.rs:247-259`, `lan_server_cmd.rs:181-184`) seluruhnya sesuai.

## `docs/designs/lan-mobile-store-ui-design.md`

### 1. Verification Blocker (Fase 6 — Perintah Uji Backend)
- **[D-1 / Blocker Verifikasi]** **Design Doc Fase 6 (baris 360–373)** mewajibkan eksekusi `cargo test --lib lan_server` dan `cargo test --lib lan_client` untuk memverifikasi 6 skenario unit test wajib (yang sudah ditulis di `src-tauri/src/lan_server/tests.rs` dan `src-tauri/src/lan_client/tests.rs`). Saat dijalankan, target `lib test` gagal kompilasi karena error pra-eksis pada `src-tauri/src/commands/shift_cmd.rs:30-32` (`unresolved imports super::pendapatan_aktual, super::persisted_keys, super::total_akhir, super::total_awal, super::validate_qty, super::variance`).
  - **Tindakan Wajib (`@Worker Coder`):** Sinkronkan nama import di `src-tauri/src/commands/shift_cmd.rs:30-32` dengan definisi fungsi di file tersebut, lalu jalankan ulang `cargo test --lib lan_server` dan `cargo test --lib lan_client` hingga seluruh test lulus.

### 2. Logic Shortcut / Minor Drift (Non-Blocking)
- **[D-2 / Minor Logic Shortcut]** **Design Doc Bagian 2.2 (baris 126)** mencantumkan parameter query opsional `?since=ISO8601` pada `GET /api/catalog/sync`. Pada implementasi aktual `src-tauri/src/lan_server/routes.rs:153-170` (`catalog_sync`), parameter `since` tidak dibaca sehingga endpoint selalu mengembalikan snapshot penuh kategori & produk aktif. Karena `?since` bersifat opsional dan snapshot penuh aman untuk skala katalog POS UMKM, ini tidak memecah kontrak, namun perlu dicatat (atau tambahkan `Query` opsional jika ingin *incremental sync*).
- **[D-3 / Minor UX Note]** **Design Doc Bagian 5.4.B (`MobileMonitoring.jsx`)**: Pada `src/pages/MobileMonitoring.jsx:58-89`, efek `connect_monitoring_ws` bergantung pada `[loadData, addToast]`, sedangkan `loadData` bergantung pada state `tanggal`. Akibatnya setiap kali Admin mengganti tanggal filter, koneksi WebSocket diputus dan disambung ulang. Disarankan memisahkan `loadDataRef` agar koneksi WS tetap stabil saat tanggal diganti.
- **[D-4 / Minor UX Note]** **Design Doc Bagian 3.2 & `WP-5.2` (`Login.jsx` + `sync_catalog_from_server`)**: Pada `src/pages/Login.jsx:50-52`, setelah `sync_catalog_from_server` berhasil di mode `client_pc`, `window.dispatchEvent(new Event("toko-saved"))` belum dipanggil, sehingga logo/nama toko yang baru di-cache lokal di `store_photos/synced_logo.png` baru tampil pada render/reload berikutnya.

## `docs/reviews/lan-mobile-store-ui-goldfish-review-r2.md` (Audit Catatan `R2-N1` s/d `R2-N3`)

- No drift detected — ketiga catatan implementasi Putaran #2 diterapkan penuh:
  - **`R2-N1` (Hidrasi `AuthState` Rust saat `client_pc` restart offline):** Terverifikasi di `src-tauri/src/lib.rs:45-47` (`restore_cached_lan_session(&conn, &auth_state)`) dan `src-tauri/src/commands/lan_server_cmd.rs:99-155` (`get_runtime_config` memanggil `hydrate_if_client_pc`).
  - **`R2-N2` (Guard eksplisit `/jaringan` pada `canAccessPath`):** Terverifikasi di `src/utils/permissions.js:7` (`if (path === "/jaringan") return role === "admin";` tepat sebelum `role === "admin" || role === "supervisor"`), serta di `src/App.jsx:442`.
  - **`R2-N3` (`network_security_config.xml` debug vs release & `hostname`):** Terverifikasi `src-tauri/gen/android/app/src/main/res/xml/network_security_config.xml` (`cleartextTrafficPermitted="false"`), `src-tauri/gen/android/app/src/debug/res/xml/network_security_config.xml` (`cleartextTrafficPermitted="true"` khusus debug), dan `src-tauri/src/db.rs:278-280` memakai `std::env::var("COMPUTERNAME")`/`"HOSTNAME"` tanpa crate tambahan.

---

## Ringkasan Audit Keamanan, Kontrak, & Non-Regresi

- **Static Imports `src/App.jsx`:** 100% static import (termasuk `LanNetwork`, `MobilePairing`, `MobileMonitoring`, `ServerConfigModal` pada baris 68–71); tidak ada `React.lazy` atau dynamic chunk yang berisiko crash di Android WebView.
- **Keamanan Pairing & Auth:**
  - `POST /api/pairing/verify` memvalidasi token single-use (TTL 5 menit), menyimpan `device_secret_hash`, dan tidak menerbitkan token sesi (`lan_server/auth.rs:213-275`).
  - `POST /api/auth/login` wajib `username + password`, menolak `client_mobile` tanpa pairing/`device_secret`/dicabut/non-admin-supervisor dengan `403 Forbidden` (`lan_server/auth.rs:377-409`).
  - `revoke_paired_device` mencabut `lan_paired_devices`, `lan_sessions`, dan memutus WS aktif secara atomik (`lan_server_cmd.rs:479-489`, `lan_server/auth.rs:165-184`, `lan_server/events.rs:81-92`).
- **Kontrak Frontend <-> Backend IPC:** Seluruh nama command dan parameter camelCase/snake_case pada `LanNetwork.jsx`, `ServerConfigModal.jsx`, `MobilePairing.jsx`, `MobileMonitoring.jsx`, `Login.jsx`, `Transaksi.jsx`, `DesktopLayout.jsx`, dan `App.jsx` cocok 100% dengan `lan_server_cmd.rs`, `lan_client_cmd.rs`, dan `lib.rs:339-362`.
- **Non-Regresi:**
  - `src/pages/TokoSetup.jsx`: tidak tersentuh.
  - `src/pages/Profile.jsx`: mempertahankan 10 field, 5 command `toko_cmd.rs`, batas 2MB, dan `toko-saved`.
  - `buat_transaksi_penjualan` (`src-tauri/src/commands/transaksi_cmd.rs:274-345`): mempertahankan validasi stok ketat (`require_stock: true`), melepas lock `DbState` sebelum `try_emit_local_transaction`.
