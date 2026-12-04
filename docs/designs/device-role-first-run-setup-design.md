# Design Document & Implementation Plan: Peran Perangkat Tetap + Setup Awal (First-Run Wizard)

- **Status:** Draf Putaran #1 (siap EGM Goldfish Review)
- **Repositori Target:** `C:\Users\Yudhis\Documents\CodeProject\Mikro-Kas`
- **Dokumen Terkait:**
  - [lan-mobile-store-ui-design.md](lan-mobile-store-ui-design.md) — desain 4 mode runtime yang **diamandemen** oleh dokumen ini
  - [lan-mobile-store-ui-architecture.md](../architecture/lan-mobile-store-ui-architecture.md)
  - [lan-mobile-store-ui-prd.md](../prd/lan-mobile-store-ui-prd.md)

---

## 1. Masalah

1. Mode `client_mobile` bisa dipilih dari desktop (`LanNetwork.jsx` → `RUNTIME_MODES`). Akibatnya PC bisa masuk ke tree UI HP (`App.jsx` baris 391) dengan bottom-nav monitoring — peran ganda yang membingungkan dan tidak pernah dipakai.
2. HP (Android) saat ini mendarat di `standalone` pada instalasi baru, sehingga pengguna tidak pernah diarahkan ke alur pairing. Mode `server`/`client_pc`/`standalone` juga secara teknis bisa tersimpan di Android walau server HTTP-nya di-`cfg` keluar — konfigurasi mustahil.
3. Tidak ada alur "pertama kali pakai". Pengguna baru harus menemukan sendiri halaman `/jaringan`, memilih mode, lalu mencari QR pairing. Password default `admin/admin` tetap aktif sampai diubah manual.

## 2. Tujuan & Non-Tujuan

### Tujuan
- Android: satu-satunya mode yang valid adalah `client_mobile`, dipaksakan di backend (bukan hanya disembunyikan di UI).
- Desktop: pilihan mode hanya `standalone`, `server`, `client_pc`.
- Layar setup awal muncul sekali pada instalasi baru (desktop) dan hilang permanen setelah selesai; instalasi lama tidak melihatnya.
- Setup awal mengumpulkan input minimum yang benar-benar dibutuhkan sebelum aplikasi bisa dipakai.

### Non-Tujuan
- Tidak mengubah skema tabel LAN (`lan_paired_devices`, `lan_sessions`) maupun kontrak REST/WS.
- Tidak menambah mode baru (mis. `client_tablet`).
- Tidak mengubah alur pairing yang sudah ada (QR 5 menit → `verify_mobile_pairing_qr` → `lan_login`).

## 3. Keputusan Arsitektur

### Keputusan 1: Penegakan peran di Rust, bukan hanya di React
`set_runtime_mode` menolak mode di luar daftar per-platform, dan `db::init_db` menormalkan baris `app_runtime_config` saat start:

| Platform | Mode diizinkan | Normalisasi saat start |
|---|---|---|
| Android | `client_mobile` saja | `mode` dipaksa `client_mobile` |
| Desktop | `standalone`, `server`, `client_pc` | `client_mobile` → `standalone` |

Alasan: UI bisa di-bypass (devtools, event `runtime-config-changed`), dan DB Android bisa berasal dari restore backup desktop. Satu titik kebenaran di Rust.

*Alternatif ditolak:* hanya menyembunyikan tombol di `LanNetwork.jsx` — data lama di DB tetap bisa membawa desktop ke tree HP.

### Keputusan 2: Flag `setup_completed` eksplisit, bukan heuristik `toko IS NULL`
Kolom baru `app_runtime_config.setup_completed INTEGER NOT NULL DEFAULT 0`. Saat `db::init_db`:
- Baris `app_runtime_config` **sudah ada sebelum** `ensure_runtime_config()` dipanggil → `UPDATE ... SET setup_completed = 1` (backfill instalasi lama, termasuk semua user v4.0.1).
- Baris baru (instalasi bersih) → tetap `0` → wizard tampil.

Alasan: heuristik "toko kosong" gagal bila pengguna membatalkan di tengah wizard setelah `nama_toko` tersimpan; flag eksplisit juga menjadi guard keamanan command setup (lihat Keputusan 4).

### Keputusan 3: Wizard Android = layar pairing yang sudah ada
Tidak ada UI wizard baru untuk Android. Karena mode dipaksa `client_mobile` dan `server_ip` kosong, `App.jsx` otomatis jatuh ke `MobilePairing` (perilaku eksisting baris 312). Setelah `verify_mobile_pairing_qr` sukses, UI memanggil `complete_initial_setup` untuk menandai `setup_completed = 1`. Tombol "Kembali ke Mode Standalone" di `MobilePairing` **dihapus** (tidak ada standalone di HP).

### Keputusan 4: Satu command atomik `complete_initial_setup`, dijaga flag
Wizard desktop tidak dalam keadaan login, sehingga tidak bisa memakai `save_toko`/`update_user` (keduanya butuh sesi admin untuk password). Command baru menulis mode + identitas toko + password admin + flag dalam satu transaksi, dan **hanya boleh jalan saat `setup_completed = 0`**. Tanpa guard ini, siapa pun yang memegang PC bisa mereset password admin tanpa autentikasi.

## 4. Input Setup Awal (jawaban "harus isi apa saja")

### Desktop — Langkah 1: Peran Perangkat (wajib, radio card)
| Field | Nilai | Catatan |
|---|---|---|
| Mode | `standalone` / `server` / `client_pc` | Default `standalone` |

### Desktop — Langkah 2A: `standalone` atau `server`
| Field | Wajib | Validasi |
|---|---|---|
| Nama toko | ya | trim non-kosong, ≤ 100 char |
| Password admin | ya | ≥ 6 char, ≠ `admin`, ≠ username |
| Konfirmasi password | ya | harus sama |
| Port server (hanya `server`) | ya | 1024–65535, default 8080 |

Username tetap `admin` (dibuat `seed_default_admin`); bisa diubah nanti di **Data User**. Alamat/telepon/logo/QRIS **tidak** ditanyakan di wizard — sudah tersedia di `/toko`.

### Desktop — Langkah 2B: `client_pc`
| Field | Wajib | Validasi |
|---|---|---|
| IP Address Server | ya | format IPv4/hostname, diuji via `test_and_save_server_connection` |
| Port | ya | 1–65535, default 8080 |

Tidak ada identitas toko dan tidak ada password admin: keduanya berasal dari Server saat `lan_login`, katalog disinkronkan otomatis.

### Desktop — Langkah 3: Selesai
Ringkasan + tombol **Mulai Pakai**. Untuk mode `server`, langkah ini menyalakan server LAN lalu menampilkan `IP:Port` dan tombol **Buka Jaringan & Perangkat** (QR pairing untuk HP). Gagal start → pesan error + tombol **Coba Lagi**, flag belum diset.

### Android — Satu layar
| Field | Wajib | Catatan |
|---|---|---|
| Scan QR Pairing | ya | QR dari layar Server desktop (token 5 menit) |
| Username + Password | ya | divalidasi Server; hanya role `admin`/`supervisor` |

Tidak ada pilihan mode. Server harus berupa desktop.

## 5. Perubahan Spesifikasi

### 5.1 Database (`src-tauri/src/db.rs`, tanpa file migrasi baru)
Tidak perlu `045_*.sql`: kolom ditambahkan lewat `ensure_column` yang sudah ada, setelah `044_lan_client_server.sql` dijalankan.

```rust
// setelah include_str! 044 + ensure_column app_runtime_config lainnya
let had_runtime_config: bool = conn
    .query_row("SELECT COUNT(*) FROM app_runtime_config WHERE id = 1", [], |r| {
        r.get::<_, i64>(0)
    })
    .map(|c| c > 0)
    .unwrap_or(false);

ensure_column(&conn, "app_runtime_config", "setup_completed", "INTEGER NOT NULL DEFAULT 0");
ensure_runtime_config(&conn);

if had_runtime_config {
    // Instalasi lama (naik versi) tidak boleh melihat wizard.
    let _ = conn.execute("UPDATE app_runtime_config SET setup_completed = 1 WHERE id = 1", []);
}

// Normalisasi peran per platform.
#[cfg(target_os = "android")]
let _ = conn.execute(
    "UPDATE app_runtime_config SET mode = 'client_mobile' WHERE id = 1 AND mode <> 'client_mobile'",
    [],
);
#[cfg(not(target_os = "android"))]
let _ = conn.execute(
    "UPDATE app_runtime_config SET mode = 'standalone' WHERE id = 1 AND mode = 'client_mobile'",
    [],
);
```

Urutan penting: `had_runtime_config` **wajib** dibaca sebelum `ensure_runtime_config()` menyisipkan baris default.

### 5.2 `RuntimeConfig` (`src-tauri/src/commands/lan_server_cmd.rs`)
- Tambah `pub setup_completed: bool` pada struct dan pada `read_runtime_config` (`setup_completed != 0`).
- `MODE_VALID` diganti per-platform:

```rust
#[cfg(not(target_os = "android"))]
const MODE_VALID: [&str; 3] = ["standalone", "server", "client_pc"];
#[cfg(target_os = "android")]
const MODE_VALID: [&str; 1] = ["client_mobile"];

fn mode_allowed(mode: &str) -> bool {
    MODE_VALID.contains(&mode)
}
```
`set_runtime_mode` memakai `mode_allowed(&mode)`; pesan error menyebut mode yang diizinkan pada platform tersebut. `lan_client::save_connection` tetap menerima `client_pc`/`client_mobile` karena Android memakai jalur `client_mobile`.

### 5.3 Command baru `src-tauri/src/commands/setup_cmd.rs`

```rust
#[derive(Debug, Deserialize)]
pub struct SetupInput {
    pub mode: String,                 // standalone | server | client_pc | client_mobile
    pub server_port: Option<u16>,
    pub nama_toko: Option<String>,
    pub admin_password: Option<String>,
}

#[tauri::command]
pub fn complete_initial_setup(
    app: AppHandle,
    state: State<DbState>,
    input: SetupInput,
) -> Result<RuntimeConfig, String>
```

Aturan:
1. `SELECT setup_completed ... `; bila `!= 0` → `Err("Setup awal sudah selesai")`. **Guard keamanan wajib.**
2. Android (`cfg(target_os = "android")`): hanya `mode == "client_mobile"`; tidak menulis toko/password (sudah diurus pairing); cukup `setup_completed = 1`.
3. Desktop: `mode` wajib salah satu dari 3; `client_pc` → hanya set mode + flag (koneksi sudah diuji UI lewat `test_and_save_server_connection`); `standalone`/`server` → `nama_toko` wajib, `admin_password` wajib (≥ 6, ≠ `admin`, ≠ username `admin`), tulis `toko` via `INSERT ... ON CONFLICT(id) DO UPDATE SET nama_toko = excluded.nama_toko` (kolom lain tidak disentuh, `ensure_toko_logo` dipanggil dulu), `bcrypt::hash` → `UPDATE users SET password_hash = ?1 WHERE username = 'admin'`.
4. Tulis `mode`, `server_port` (bila ada), `setup_completed = 1` dalam satu blok `Mutex` yang sama.
5. Mode `server`: setelah lock dilepas, `lan_server::start_lan_server(&app, port)` (di-gate `#[cfg(not(target_os = "android"))]`); bila gagal → `Err`, flag **sudah tidak bisa** di-rollback mudah, karena itu start server dilakukan **sebelum** UPDATE flag: urutan = validasi → tulis mode/port/toko/password → start server → bila start gagal, kembalikan mode ke nilai lama? **Keputusan:** tulis data & flag lebih dulu, lalu start server; bila start gagal UI menampilkan error dan pengguna dapat menyalakan server dari `/jaringan` (tombol yang sudah ada). Wizard tidak boleh memblokir aplikasi karena port bentrok.
6. Kembalikan `read_runtime_config()` yang sudah berisi `setup_completed = true`.

Test unit (`#[cfg(test)]` di file yang sama, in-memory SQLite):
- Guard: baris `setup_completed = 1` → command menolak.
- Desktop: `mode = "client_mobile"` ditolak; `"standalone"` tanpa `nama_toko` ditolak; password `"admin"` ditolak; sukses menulis nama toko + hash terverifikasi `bcrypt::verify` + flag 1.
- Idempotensi: panggilan kedua gagal.

### 5.4 Registrasi
`src-tauri/src/commands/mod.rs`: `pub mod setup_cmd;`
`src-tauri/src/lib.rs`: tambah `commands::setup_cmd::complete_initial_setup` ke `invoke_handler`.

### 5.5 `src/pages/LanNetwork.jsx`
`RUNTIME_MODES` menjadi 3 entri (hapus `client_mobile`). Bila `config.mode === "client_mobile"` (data lama sebelum normalisasi, hanya bisa terjadi di sesi yang sama sebelum restart), `selectedMode` jatuh ke `standalone`. Teks deskripsi halaman tetap menyebut QR pairing HP — fitur QR tetap ada di mode `server`.

### 5.6 `src/pages/MobilePairing.jsx`
- Hapus tombol **Kembali ke Mode Standalone** dan `handleStandalone`.
- Setelah `verify_mobile_pairing_qr` sukses: `invoke("complete_initial_setup", { input: { mode: "client_mobile" } }).catch(() => {})` sebelum memancarkan `runtime-config-changed`.
- Prop `onResetStandalone` dihapus dari pemanggil (`App.jsx`).

### 5.7 `src/pages/SetupWizard.jsx` (baru) + `src/App.jsx`
Wizard desktop, gaya `PageShell`/`lan-card` yang ada, tanpa dependency baru.

State machine `App.jsx` (desktop), setelah blok loading:

```
client_mobile      → (tidak mungkin di desktop; defence-in-depth: hanya render bila platform === "mobile")
client_pc tanpa server_ip / showServerConfig → ServerConfigModal  (eksisting)
setup_completed === false                      → <SetupWizard />   ← BARU
currentUser === null                           → Login             (eksisting)
selain itu                                     → Route tree eksisting
```

- Blok `mode === "client_mobile"` di `App.jsx` (baris 391) diberi syarat tambahan `platform === "mobile"`; pada desktop jatuh ke tree normal.
- `SetupWizard` props: `{ runtimeConfig, onDone }`; `onDone` = `refreshRuntimeAndUser()`.
- Wizard memanggil `complete_initial_setup` sekali di langkah akhir (bukan per langkah), sehingga batal = tidak ada perubahan.

Langkah UI:
1. `Peran perangkat` — 3 kartu (ikon `computer`, `dns`, `point_of_sale`), lanjut.
2. `standalone`/`server`: form Nama toko, Password admin, Konfirmasi (+ Port bila `server`). `client_pc`: IP + Port + tombol **Uji Koneksi** (memakai `test_and_save_server_connection`, komponen/bagian dari `ServerConfigModal` diekstrak atau di-inline).
3. `Selesai`: ringkasan mode, nama toko/server, tombol **Mulai Pakai** → `complete_initial_setup` → `onDone()`. Untuk `server` tampilkan alamat `IP:Port` dari `get_lan_server_status` setelah sukses + tombol menuju `/jaringan`.

Validasi klien = cermin validasi Rust (pesan error dari Rust tetap ditampilkan apa adanya).

CSS: kelas `.setup-wizard*` di `src/styles/global.css`, 1 kolom di `< 768px`, target sentuh ≥ 44px.

## 6. Kasus Tepi

| Kasus | Perilaku |
|---|---|
| Instalasi lama (v4.0.x) | `setup_completed` backfill `1` → wizard tidak muncul |
| DB lama menyimpan `client_mobile` di desktop | Dinormalkan `standalone` saat start; `server_ip`/`device_secret` dibiarkan (tidak dipakai tree desktop) |
| Android hasil restore backup desktop (`mode = server`) | Dipaksa `client_mobile`; `server_ip` kemungkinan kosong → layar pairing |
| Wizard dibatalkan di tengah | Tidak ada penulisan; `setup_completed` tetap 0; wizard muncul lagi |
| `complete_initial_setup` dipanggil dari devtools setelah setup | Ditolak guard `setup_completed != 0` |
| Mode `server`, port 8080 bentrok | Wizard selesai (flag 1), error ditampilkan; server dinyalakan dari `/jaringan` |
| Password admin baru = `admin` | Ditolak; menutup celah `must_change_password` default |
| HP tanpa QR valid | Tetap di layar pairing; `setup_completed` tetap 0 sampai QR sukses |
| `get_runtime_config` gagal total | `runtimeConfig` fallback `{ mode: "standalone" }` tanpa `setup_completed` → wizard dianggap `false`? **Tidak** — fallback diberi `setup_completed: true` agar kegagalan baca DB tidak mengunci aplikasi di wizard |

## 7. Acceptance Criteria

1. Di desktop, `/jaringan` hanya menampilkan 3 mode; tidak ada `client_mobile`.
2. `invoke("set_runtime_mode", { mode: "client_mobile" })` di desktop → error. Di Android, mode selain `client_mobile` → error.
3. Instalasi bersih desktop → wizard tampil sebelum `/login`; setelah **Mulai Pakai**, aplikasi masuk ke Login dengan password admin baru; restart → wizard tidak muncul.
4. Instalasi lama (DB sebelum fitur ini) → langsung Login, tanpa wizard.
5. Instalasi bersih Android → langsung layar Scan QR (bukan login standalone); setelah pairing sukses + login, restart → layar login LAN, bukan pairing.
6. `complete_initial_setup` kedua kali → error "Setup awal sudah selesai".
7. `cargo test --lib` lulus (helper + test baru); `npm run build` lulus; tidak ada `React.lazy` baru.

## Detailed Implementation Plan

Pemisahan peran tetap: `@Worker Coder` = `src-tauri/**`; `@Frontend Designer` = `src/**` + CSS. Urutan: WP-A selesai lebih dulu karena frontend memakai `setup_completed` dan command baru.

### WP-A (`@Worker Coder`) — Penegakan peran + command setup
- **File:** `src-tauri/src/db.rs`, `src-tauri/src/commands/lan_server_cmd.rs`, `src-tauri/src/commands/setup_cmd.rs` (baru), `src-tauri/src/commands/mod.rs`, `src-tauri/src/lib.rs`.
- **Cakupan:** §5.1, §5.2, §5.3, §5.4. Termasuk test unit guard/validasi dan `bcrypt::verify` hasil hash.
- **Tidak menyentuh:** `src/**`.

### WP-B (`@Frontend Designer`) — Wizard, gate startup, penyederhanaan mode
- **File:** `src/pages/SetupWizard.jsx` (baru), `src/App.jsx`, `src/pages/LanNetwork.jsx`, `src/pages/MobilePairing.jsx`, `src/styles/global.css`.
- **Cakupan:** §5.5–§5.7. Tanpa dependency npm baru; tanpa `React.lazy`. `App.jsx` hanya diubah pada: import `SetupWizard`, syarat `platform === "mobile"` pada blok `client_mobile`, satu blok gate wizard, dan penghapusan prop `onResetStandalone` dari `<MobilePairing>`.

### WP-C — Verifikasi terpadu (`@Worker Coder` menjalankan, `@Frontend Designer` memvalidasi UI)
1. `cargo check` + `cargo test --lib` di `src-tauri`.
2. `npm run build` di root.
3. Manual desktop, DB baru (hapus `%APPDATA%\com.yudhis.mikrokas`): wizard → standalone → login password baru → restart tanpa wizard.
4. Manual desktop, DB lama (backup v4.0.1): langsung Login.
5. Manual Android (MuMu `emulator-5554`): hapus data aplikasi → harus mendarat di Scan QR; pairing ke server desktop; login; restart → login LAN.
6. `/jaringan` desktop: hanya 3 mode.

### Risiko
- **R1:** `had_runtime_config` harus dibaca sebelum `ensure_runtime_config`; salah urutan = semua user lama terlempar ke wizard.
- **R2:** `complete_initial_setup` tanpa guard = eskalasi hak akses lokal. Guard wajib ikut di test.
- **R3:** Wizard menulis password admin sebelum `start_lan_server`; kegagalan server bukan kegagalan setup (didokumentasikan di §5.3 poin 5).
- **R4:** Pembatalan di langkah `client_pc` setelah uji koneksi sukses menyimpan `mode = client_pc` dengan flag 0; pada start berikutnya pengguna melihat wizard lagi dari langkah 1 dengan mode `client_pc` terisi awal.
