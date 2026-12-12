# Design Document & Implementation Plan: Mode Client/Host di Login, Cek Harga Mengikuti Host, dan First-Run

- **Status:** Revisi pasca-review Goldfish (auto-accept; keputusan 1C dan 2B)
- **Branch:** `feature/client-host-mode-switch`
- **Worktree:** `/mnt/sdb2/CodeProject/Mikro-Kas-client-host-mode`
- **Dokumen terkait:**
  - [device-role-first-run-setup-design.md](device-role-first-run-setup-design.md) — wizard first-run yang **dipertahankan**
  - [lan-mobile-store-ui-design.md](lan-mobile-store-ui-design.md) — daftar endpoint publik yang **diamandemen** oleh dokumen ini
  - [lan-mobile-store-ui-architecture.md](../architecture/lan-mobile-store-ui-architecture.md) — kontrak endpoint publik yang **diamandemen**
  - [lan-mobile-store-ui-prd.md](../prd/lan-mobile-store-ui-prd.md)

---

## 1. Masalah

1. **Cek Harga tidak mengikuti Host dan menampilkan kolom kosong.** `src/pages/CekHarga.jsx` selalu memanggil `list_produk_kasir` dari database lokal (`:22-33`), dan membaca `p.nama_produk`/`p.barcode` (`:41-43, :267, :276`) padahal `ProdukKasir` mengekspos `nama`/`sku`/`skus` (`src-tauri/src/models/produk.rs:36-52`). Akibatnya setiap baris tampil "-" bahkan di Host/Standalone, dan Client tidak bisa memakai Cek Harga sebelum login.
2. **Tidak ada kontrol Mode di Login; Client bisa terkunci.** Mode hanya bisa diganti di `src/pages/LanNetwork.jsx` setelah login admin. `src/App.jsx:545-566` me-return `ServerConfigModal` dengan `allowClose={Boolean(currentUser)}` saat `mode === "client_pc"` dan `server_ip` kosong; karena `currentUser` masih `null`, modal tidak bisa ditutup dan pengguna tidak bisa mengganti mode.
3. **First-run sudah ada dan harus tetap satu sumber.** `src/pages/SetupWizard.jsx` sudah menampilkan kartu peran lebih dulu (`getRuntimeModesForPlatform`), memanggil `complete_initial_setup` sekali, dan menangani kegagalan bind server, pemulihan Client offline, serta guard antrean. Dokumen ini **tidak menggantinya**; hanya menambahkan kontrol Mode di Login dan memperbaiki Cek Harga.

## 2. Tujuan & Non-Tujuan

### Tujuan

- Login menyediakan tombol **Mode** di atas tombol Cek Harga. Pilihan: Standalone, Host (`server`), Client PC (`client_pc`).
- Kebijakan ganti mode (keputusan 1C):
  - `setup_completed = 0` (first-run): semua mode boleh dipilih lewat `SetupWizard`.
  - `setup_completed = 1`: `standalone ⇄ client_pc` boleh diganti dari Login tanpa admin (jalur pemulihan agar Client tidak terkunci); masuk/keluar `server` wajib sesi admin.
- Cek Harga mengikuti Host: pada Client, daftar harga diambil dari Host lewat endpoint LAN read-only tanpa login; bila Host tidak terjangkau, tampilkan cache sinkron terakhir dengan penanda waktu.
- Menghapus modal yang mengunci Client.
- First-run tetap memakai `SetupWizard` (keputusan 2B): Host mengisi nama toko + password admin; profil lengkap (alamat/telepon/logo) diisi setelah login di `Profile.jsx`.

### Non-Tujuan

- Tidak mengganti `SetupWizard.jsx`, tidak menambah `FirstRunSetup.jsx`, tidak menambah prop `firstRun` pada `Profile.jsx`.
- Tidak mengubah skema tabel LAN, kontrak pairing QR, atau alur Android.
- Tidak menambah mode baru.
- Tidak mengubah halaman `/jaringan` selain label yang dipetakan lokal di Login.
- Tidak mengubah mekanisme sinkronisasi katalog yang sudah ada.

## 3. Keputusan Arsitektur

### Keputusan 1: Kontrol Mode di Login dengan kebijakan asimetris (1C)

`set_runtime_mode` (`src-tauri/src/commands/lan_server_cmd.rs:556`) tetap satu-satunya penulis mode. Tambahkan satu guard:

- `mode` tujuan `standalone` atau `client_pc`: selalu boleh (pemulihan).
- `mode` tujuan `server`: hanya bila `setup_completed = 0` atau ada sesi admin.
- Meninggalkan `server` (dari `server` ke mode lain) juga wajib sesi admin, karena mematikan LAN server yang dipakai Client lain.

Di Login:
- `standalone ⇄ client_pc`: langsung diterapkan.
- `server`: bila tidak ada sesi admin, tampilkan pesan "Masuk sebagai admin untuk mengaktifkan mode Host" dan jangan ubah mode.
- `setup_completed = 0`: Login tidak dirender; `SetupWizard` yang menangani semua mode.

Alasan: memenuhi permintaan agar Client tidak terkunci, tanpa memberi siapa pun yang berdiri di layar Login kemampuan mematikan Host atau menaikkan Client menjadi Host dengan kredensial default. Alternatif (izinkan semua switch) ditolak karena risiko operasional dan eskalasi hak akses.

### Keputusan 2: Endpoint publik read-only untuk daftar harga

Host menambah `GET /api/catalog/public` di `src-tauri/src/lan_server/routes.rs`:

- Tanpa Bearer token (sengaja, untuk Cek Harga pre-login).
- Gate `ensure_setup_completed(conn)`.
- Hanya field aman: `id`, `nama`, `sku`, `skus`, `satuan`, `harga_jual`, `harga_diskon`, `diskon_berlaku_sampai`, `harga_efektif`, plus `toko.nama_toko` dan `synced_at`.
- Tanpa `harga_beli`, `stok`, `stok_minimum`, atau data pelanggan.
- Rate limit per IP memakai `state.rate.allow(&ip)` (`routes.rs:143,171`; `auth::RateLimiter` di `auth.rs:69`).
- Tolak request bila tunnel aktif (`tunnel_mode != "off"`) atau peer bukan alamat privat/LAN. Ini menutup eksposur internet lewat Cloudflare tunnel (`tunnel.rs:408` mem-proxy router yang sama).
- Batasi `limit` (default 2000, maks 2000) dan kembalikan `has_more`; Cek Harga menampilkan catatan bila terpotong.

Alasan: Client harus bisa membaca harga sebelum login. Trade-off yang disetujui: perangkat di Wi-Fi yang sama dapat membaca harga jual. Mitigasi: field minimal, rate limit, gate setup, dan penolakan tunnel/non-LAN.

### Keputusan 3: Satu command Client dengan fallback cache

Command baru `get_public_price_list` di `src-tauri/src/commands/lan_client_cmd.rs`:

```rust
#[derive(Serialize)]
pub struct PublicPriceList {
    pub origin: String,        // "server" | "local"
    pub stale: bool,           // true bila dari cache / client belum terkonfigurasi
    pub produk: Vec<PublicPriceItem>,
    pub warning: Option<String>,
    pub synced_at: Option<String>,
}

#[derive(Serialize)]
pub struct PublicPriceItem {
    pub id: i64,
    pub nama: String,
    pub sku: Option<String>,
    pub skus: Vec<String>,
    pub satuan: String,
    pub harga_jual: i64,
    pub harga_diskon: i64,
    pub diskon_berlaku_sampai: Option<String>,
    /// Harga final setelah diskon (dihitung backend dengan satu aturan).
    pub harga_efektif: i64,
}

#[tauri::command]
pub async fn get_public_price_list(
    state: State<'_, DbState>,
) -> Result<PublicPriceList, String>
```

Alur:
1. Baca `RuntimeSnapshot` (`snapshot(&state)`).
2. Bila mode `client_pc`/`client_mobile` dan ada alamat: panggil `lan_client::fetch_public_catalog(base_url)` (GET tanpa token, memakai `get_json(base_url, None, "/api/catalog/public")`, `lan_client/mod.rs:464-477`) dengan failover `failover_endpoint`/`with_failover` (`lan_client_cmd.rs:39,95`). Urutan alamat: `active_endpoint_url` → `server_endpoints` → `server_ip:port`.
   - Sukses → `origin = "server"`, `stale = false`.
   - Gagal → baca cache lokal `produk` (`is_active = 1`), `origin = "local"`, `stale = true`, `warning` dari `ClientError`.
3. Bila mode `client_pc` tanpa alamat → `origin = "local"`, `stale = true`, `warning = "Client belum dikonfigurasi. Atur IP Server atau ganti mode."`.
4. Bila mode `standalone`/`server` → delegasi ke `list_produk_kasir` (`produk_cmd.rs:289`), `origin = "local"`, `stale = false`.
5. Bila cache kosong dan server gagal → `produk = []`, `warning = "Host tidak terjangkau dan belum ada cache."`.

Command mengembalikan `Result<_, String>` mengikuti `test_and_save_server_connection`/`fetch_monitoring_*`; helper internal `lan_client::fetch_public_catalog` mengembalikan `ClientError`. Ini menghindari formatter error baru di UI.

### Keputusan 4: Hapus blokir Client tanpa `server_ip`

Hapus **hanya** `src/App.jsx:545-566`. Pertahankan `src/App.jsx:599-616` (modal IP di tree Login) dan `src/App.jsx:779-796` (modal IP setelah login). `allowClose` selalu `true`.

Urutan gate di `App.jsx`:
1. Boot (`get_runtime_config`) → layar loading/blokir.
2. Android belum pairing → onboarding/pairing.
3. `setup_completed === false` (desktop) → `SetupWizard`.
4. `currentUser === null` → Login.
5. Tree aplikasi.

`setup_completed` selalu menang atas cabang `client_pc`. Client tanpa `server_ip` tetap merender Login, bukan modal blokir.

### Keputusan 5: First-run tetap `SetupWizard` (2B)

`SetupWizard.jsx` dipertahankan apa adanya:
- Langkah 1: kartu peran (Standalone/Host/Client PC).
- Host/Standalone: nama toko + password admin.
- Client: IP + port + uji koneksi.
- Satu panggilan `complete_initial_setup({ input: SetupInput })` di akhir; batal = nol tulis.

Profil lengkap (alamat/telepon/logo) diisi setelah login di `Profile.jsx`. Ini adalah keputusan pengguna (2B), bukan kekurangan.

## 4. Alternatif yang Ditolak

| Keputusan | Alternatif | Alasan ditolak |
|---|---|---|
| K1 ganti mode | Izinkan semua switch pre-login | Siapa pun di layar Login bisa mematikan Host atau menaikkan Client menjadi Host dengan `admin/admin`. |
| K1 ganti mode | Command `set_runtime_mode_public` terpisah | Duplikasi validasi dan permukaan API; guard di command yang ada cukup. |
| K2 harga publik | Reuse `/api/catalog/sync` dengan token perangkat | Client belum punya sesi sebelum login; menambah lifecycle token dan handshake baru. |
| K2 harga publik | Sertakan harga di `/api/health` | Mencampur health dengan data katalog; health dipanggil sering dan tidak boleh berat. |
| K3 first-run | `FirstRunSetup` + `Profile firstRun` | Mengganti wizard 1.113 baris yang sudah menangani peran, bind failure, offline queue, dan reset; menambah dua permukaan first-run. |
| K3 first-run | Profil toko lengkap di first-run | Scope tambahan; pengguna memilih 2B (profil lengkap setelah login). |
| K2 cache | Seed cache di `test_and_save_server_connection` | Mengubah probe koneksi menjadi sync; cache terisi saat login pertama. |
| K2 payload | Tambah `server_id` penanda Host | Satu toko, satu Host (non-goal); `warning` + `synced_at` sudah cukup. |

## 5. Perubahan Spesifikasi

### 5.1 Backend — route publik (`src-tauri/src/lan_server/routes.rs`)

- Tambah `.route("/api/catalog/public", get(catalog_public))` di `build_router`.
- Handler:
  - Tolak bila tunnel aktif atau peer bukan privat/LAN (403).
  - `state.rate.allow(&addr.ip().to_string())` → 429 + `Retry-After`.
  - `with_db(public_price_list_payload)`.
- `pub(crate) fn public_price_list_payload(conn) -> Result<Value, ApiError>`:
  - `ensure_setup_completed(conn)?`.
  - Query `produk` + `produk_sku` (dengan guard `table_exists`); `skus` selalu array.
  - `limit` default 2000, maks 2000; `has_more`.
  - Kembalikan `{ synced_at, toko: { nama_toko }, produk: [...], has_more }`.
- Reuse satu proyeksi field dengan `produk_payload` (`routes.rs:372`) melalui parameter filter; jangan menulis mapper kedua.
- Amandemen `docs/architecture/lan-mobile-store-ui-architecture.md` §3.2 dan `docs/designs/lan-mobile-store-ui-design.md` §2.1: tambahkan baris endpoint publik beserta threat model.

### 5.2 Backend — command Client (`src-tauri/src/lan_client/mod.rs`, `src-tauri/src/commands/lan_client_cmd.rs`)

- `lan_client::fetch_public_catalog(base_url: &str) -> Result<Value, ClientError>`: GET tanpa token memakai `get_json(base_url, None, "/api/catalog/public")`.
- Command `get_public_price_list` seperti §3 Keputusan 3; daftarkan di `src-tauri/src/lib.rs`.
- Helper murni `resolve_price_list(conn, snapshot) -> PublicPriceList` agar bisa diuji tanpa `AppHandle`.
- `effective_price(harga_jual, harga_diskon, diskon_berlaku_sampai) -> i64`: satu aturan; `YYYY-MM-DD`, waktu lokal, inklusif, `null`/kosong = tanpa kedaluwarsa, format tidak valid = dianggap kedaluwarsa. Dipakai di payload Host dan di CekHarga.

### 5.3 Backend — guard mode (`src-tauri/src/commands/lan_server_cmd.rs`)

- Di `set_runtime_mode`, sebelum `apply_mode_db`:
  - Baca `setup_completed` dan sesi (`auth`).
  - Bila `mode == "server"` atau mode saat ini `server`, dan `setup_completed != 0`, dan tidak ada sesi admin → `Err("Masuk sebagai admin untuk mengubah mode Host.")`.
- Tambah test: Client→Host tanpa admin ditolak; Host→Standalone tanpa admin ditolak; Client→Standalone tanpa admin diterima; first-run (`setup_completed=0`) Host diterima.

### 5.4 Frontend — `src/constants/runtimeModes.js`

- Tidak mengubah `RUNTIME_MODES` global. Tambah peta label lokal untuk Login:
  `LOGIN_MODE_LABELS = { standalone: "Standalone", server: "Host", client_pc: "Client PC" }`.
- Reuse `getRuntimeModesForPlatform(runtimeConfig.platform_os)`; jangan menambah `getDesktopModeOptions()`.

### 5.5 Frontend — `src/pages/Login.jsx`

- Tambah tombol **Mode** (FAB) di atas FAB Cek Harga:
  - Mode: `bottom: 92px`; Cek Harga tetap `bottom: 24px`.
  - Ikon `swap_horiz`; label aksesibilitas "Ganti Mode Perangkat".
- Tombol membuka `ModePicker` (inline di `Login.jsx`, tanpa file komponen baru):
  - Daftar mode dari `getRuntimeModesForPlatform`; label dari `LOGIN_MODE_LABELS`.
  - `standalone`/`client_pc`: `invoke("set_runtime_mode", { mode })`, dispatch `runtime-config-changed`.
  - `client_pc`: setelah tersimpan, buka `ServerConfigModal` dengan `allowClose={true}`; bila ditutup, tetap di Login.
  - `server`: bila tidak ada sesi admin, tampilkan pesan "Masuk sebagai admin untuk mengaktifkan mode Host" dan jangan ubah mode.
- Banner status Client:
  - Sumber: `probe_server_health` (non-writing) dengan state `unknown → checking → reachable | unreachable`.
  - Re-probe saat mount, `runtime-config-changed`, dan window focus.
  - `client_pc` tanpa `server_ip` → "Client belum dikonfigurasi. Atur IP atau ganti mode."
  - `client_pc` + probe gagal → "Host tidak terjangkau. Periksa IP atau ganti mode."
  - Tombol **Atur IP** (buka `ServerConfigModal`) dan **Ganti Mode** (buka `ModePicker`).

### 5.6 Frontend — `src/pages/CekHarga.jsx`

- Ganti `list_produk_kasir` dengan `invoke("get_public_price_list")`.
- State `{ origin, stale, produk, warning, synced_at, loading }`.
- Filter memakai `nama`, `sku`, `skus` (bukan `nama_produk`/`barcode`).
- Badge: "Dari Host" (`origin=server`), "Data lokal" (`origin=local`, `stale=false`), "Cache per <synced_at>" (`origin=local`, `stale=true`), "Tidak tersedia" (`produk=[]`).
- Tampilkan `warning` bila ada.
- Harga: tampilkan `harga_efektif` dari backend (satu aturan diskon; frontend tidak menghitung tanggal sendiri).

### 5.7 Frontend — `src/App.jsx`

- Hapus `:545-566`; pertahankan `:599-616` dan `:779-796`.
- `allowClose` selalu `true` pada `ServerConfigModal`.
- Gate `setup_completed` tetap merender `SetupWizard` (bukan `FirstRunSetup`).
- Teruskan `refreshRuntimeAndUser` sebagai `onModeChanged` ke Login? **Tidak**: Login cukup memancarkan `runtime-config-changed` yang sudah didengarkan `App.jsx:396`; jangan menambah prop paralel.
- Banner offline Client (`:664-671`) tetap; tombol "Ganti Mode" membuka `ModePicker` yang sama (komponen di `Login.jsx` tidak tersedia setelah login). Untuk tree login, gunakan `ServerConfigModal`; untuk tree aplikasi, arahkan ke `/jaringan` (admin) atau minta logout. Pilih satu: **tombol "Perbarui IP Server"** (sudah ada) + **"Keluar"** untuk kembali ke Login. Tidak ada `ModePicker` di tree aplikasi.

### 5.8 Frontend — `src/pages/SetupWizard.jsx`

- Tidak ada perubahan fungsional. Pastikan:
  - Kartu peran tetap langkah pertama.
  - Host/Standalone: nama toko + password.
  - Client: IP + port + uji koneksi; `allowClose`/kembali ke peran tersedia di dalam wizard.
  - `complete_initial_setup` tetap satu panggilan di akhir.
- Profil lengkap tetap di `Profile.jsx` setelah login.

### 5.9 CSS (`src/styles/global.css`)

- `.login-mode-fab` (posisi `bottom: 92px`, ukuran sentuh ≥ 44px).
- `.mode-picker` (modal/sheet, daftar opsi, status aktif, pesan Host butuh admin).
- `.client-status-banner`.
- Mobile-first; 1 kolom di `< 768px`.

## 6. Kasus Tepi

| Kasus | Perilaku |
|---|---|
| Client tanpa `server_ip` | Login dirender; banner "belum dikonfigurasi"; Mode dan Atur IP tersedia |
| Client dengan IP tapi Host mati | Login dirender; banner "Host tidak terjangkau"; Mode tersedia |
| Client memilih Host tanpa admin | Pesan "Masuk sebagai admin..."; mode tidak berubah |
| Host memilih Standalone tanpa admin | Ditolak dengan pesan yang sama; mode tidak berubah |
| Client ⇄ Standalone dari Login | Diterapkan tanpa admin (pemulihan) |
| Cek Harga Client sebelum pernah sync | `origin=local`, `stale=true`, warning "Host tidak terjangkau dan belum ada cache" |
| Cek Harga Client setelah sync, Host mati | `origin=local`, `stale=true`, "Cache per <synced_at>" |
| Cek Harga Host/Standalone | `origin=local`, `stale=false`, data lokal |
| Host belum selesai setup | `/api/catalog/public` menolak lewat `ensure_setup_completed` |
| Tunnel aktif | `/api/catalog/public` menolak (403); Cek Harga Client jatuh ke cache |
| First-run dibatalkan | `setup_completed` tetap 0; wizard muncul lagi |
| First-run Host password `admin` | Ditolak `complete_initial_setup`; pesan ditampilkan |
| Instalasi lama (flag 1) | First-run tidak muncul; perilaku lama dipertahankan |
| Android | Tidak berubah: `client_mobile`, pairing QR, tanpa Mode desktop |

## 7. Acceptance Criteria

1. Login desktop menampilkan tombol **Mode** di atas tombol Cek Harga; picker berisi Standalone, Host, Client PC.
2. Setelah setup, Client dapat berpindah ke Standalone dan kembali ke Client dari Login tanpa admin; memilih Host tanpa admin menampilkan pesan dan tidak mengubah mode.
3. `setup_completed = 0` tetap menampilkan `SetupWizard`; Host mengisi nama toko + password; Client mengisi IP + port; setelah sukses `setup_completed = 1` dan restart tidak menampilkan wizard.
4. Client tanpa `server_ip` atau dengan Host mati tetap bisa membuka Login, melihat banner, dan mengganti mode; tidak ada modal yang mengunci.
5. Cek Harga menampilkan `nama`/`sku`/`skus` dengan benar di semua mode; Client memakai data Host saat Host hidup, cache + `synced_at` saat Host mati, dan pesan jelas saat cache kosong.
6. `GET /api/catalog/public` mengembalikan field minimal, menolak `setup_completed = 0`, menolak tunnel/non-LAN, dan mengembalikan 429 saat rate limit terlampaui.
7. `cargo test --lib` lulus (test payload, gate, rate limit, guard mode, `resolve_price_list`, `effective_price`); `npm run build` lulus.

## 8. Risiko & Mitigasi

| # | Risiko | Mitigasi | Test pembukti |
|---|---|---|---|
| R1 | Harga jual terekspos ke LAN/tunnel | Field minimal, `ensure_setup_completed`, rate limit, tolak tunnel/non-LAN | Test payload tanpa `harga_beli`/`stok`; test 403 tunnel; test 429 |
| R2 | Host tidak bisa diturunkan tanpa admin | Diterima (keputusan 1C); admin dapat login dan memakai `/jaringan` | Test guard Host→Standalone tanpa admin ditolak |
| R3 | Client menjadi Host dengan `admin/admin` | Guard `server` butuh admin/first-run | Test Client→Host tanpa admin ditolak |
| R4 | First-run memakai form ringkas (2B) | Profil lengkap tersedia setelah login di `Profile.jsx` | Manual: Host first-run → login → `/toko` |
| R5 | Cek Harga terpotong pada toko besar | `limit` 2000 + `has_more` + catatan UI | Test `has_more` |
| R6 | Cache kosong sebelum login pertama | Pesan jelas; cache terisi saat login/sync | Test `origin=local, stale=true, produk=[]` |
| R7 | Dua mekanisme refresh | Hanya `runtime-config-changed`; tanpa prop paralel | Manual: ganti mode → App refresh sekali |

## Detailed Implementation Plan

### WP-A (`@Worker Coder`) — Backend

- **File produksi:** `src-tauri/src/lan_server/routes.rs`, `src-tauri/src/lan_client/mod.rs`, `src-tauri/src/commands/lan_client_cmd.rs`, `src-tauri/src/commands/lan_server_cmd.rs`, `src-tauri/src/lib.rs`.
- **File test:** `src-tauri/src/lan_server/tests.rs` (reuse `test_db:16`, `set_runtime:44`, `seed_product:85`, `produk_payload` tests `:507,:517`), `src-tauri/src/lan_client/tests.rs` (reuse `spawn_mock_health:835` atau tambah mock `/api/catalog/public`), modul test `src-tauri/src/commands/lan_client_cmd.rs:738-757`.
- **Cakupan:**
  - Route publik + `public_price_list_payload` (`pub(crate)`) + gate + rate limit + tunnel/non-LAN guard + `limit`/`has_more`.
  - `lan_client::fetch_public_catalog` + `get_public_price_list` + `resolve_price_list` + `effective_price`.
  - Guard mode di `set_runtime_mode`.
  - Registrasi command di `lib.rs`.
- **Test:**
  - Payload memuat `nama/sku/skus/satuan/harga_jual/harga_diskon/diskon_berlaku_sampai`; tidak memuat `harga_beli`/`stok`.
  - `setup_completed = 0` → 503/`ApiError`.
  - Tunnel aktif → 403.
  - Rate limit → 429 + `Retry-After`.
  - `has_more` saat > limit.
  - `resolve_price_list`: server sukses, cache fallback, client tanpa IP, local.
  - `effective_price`: diskon valid, kedaluwarsa, `None`, format invalid.
  - Guard mode: Client→Host tanpa admin ditolak; Client→Standalone diterima; first-run Host diterima.
  - Regresi: test `apply_setup` yang ada tetap lulus.
- **Dokumen:** amandemen `docs/architecture/lan-mobile-store-ui-architecture.md` §3.2 dan `docs/designs/lan-mobile-store-ui-design.md` §2.1.

### WP-B (`@Frontend Designer`) — Frontend

Pecah menjadi tiga sub-task yang bisa diverifikasi sendiri:

- **B1 — CekHarga** (`src/pages/CekHarga.jsx`): pakai `get_public_price_list`, field `nama/sku/skus`, badge origin/stale, warning, `effective_price` (bisa duplikasi kecil di JS atau minta backend mengirim harga efektif; pilih: backend mengirim `harga_efektif` agar satu aturan).
- **B2 — Login Mode** (`src/pages/Login.jsx`, `src/styles/global.css`): FAB Mode, `ModePicker` inline, kebijakan 1C, banner Client + `probe_server_health`, `ServerConfigModal` `allowClose=true`.
- **B3 — App gate** (`src/App.jsx`): hapus `:545-566`; `allowClose=true`; pertahankan `:599-616`/`:779-796`; gate `SetupWizard` tetap; tidak ada `FirstRunSetup`.
- **Done when:** `npm run build` lulus + manual case bernama per sub-task.

### WP-C — Verifikasi terpadu (`@Worker Coder` menjalankan; `@Frontend Designer` memvalidasi UI)

1. `cargo check` + `cargo test --lib` di `src-tauri`.
2. `npm run build` di root.
3. Manual desktop, DB baru (pindahkan `%APPDATA%\com.yudhis.mikrokas`): first-run → Host → nama toko + password → login → restart tanpa first-run.
4. Manual desktop, DB baru: first-run → Client → IP → login.
5. Manual Client: matikan Host → Login tetap terbuka → Mode → ganti ke Standalone → kembali ke Client.
6. Manual Client: pilih Host tanpa admin → pesan; mode tidak berubah.
7. Cek Harga: Host hidup → "Dari Host"; Host mati + cache → "Cache per ..."; cache kosong → pesan jelas.
8. `curl http://<host>:<server_port>/api/catalog/public` → JSON tanpa `harga_beli`/`stok`; `setup_completed=0` → 503; tunnel aktif → 403; spam → 429.

## Keputusan yang Diselesaikan

- **1C:** `setup_completed = 0` → semua mode; setelah setup → `standalone ⇄ client_pc` bebas, `server` wajib admin. Ini menjawab kekhawatiran "User tidak stuck di layar login": Client yang rusak tetap bisa pindah ke Standalone/Client tanpa admin; hanya perubahan yang mematikan/menyalakan Host yang butuh admin.
- **2B:** `SetupWizard` dipertahankan; Host first-run hanya nama toko + password; profil lengkap setelah login.
