# Design Document & Implementation Plan: Auto Update & Sync Update MikroKas

- **Status:** **GO / final** — disetujui Goldfish Reviewer, siap implementasi (Revisi Putaran #2 + koreksi catatan R3)
- **Repositori Target:** `C:\Users\Yudhis\Documents\CodeProject\Mikro-Kas`
- **Branch basis:** `main`
- **Dokumen terkait:** [lan-mobile-store-ui-architecture.md](../architecture/lan-mobile-store-ui-architecture.md), [lan-mobile-store-ui-design.md](lan-mobile-store-ui-design.md)
- **Review:**
  - Putaran 1 — [app-auto-update-goldfish-review.md](../reviews/app-auto-update-goldfish-review.md): **NO-GO**, 3 blocker (B-1 `restart_app -> !`, B-2 sumber versi, B-3 lokasi banner) + 11 warning.
  - **Revisi Putaran #1 menutup B-1, B-2, B-3 dan W-1 sampai W-11.**
  - Putaran 2 — [app-auto-update-goldfish-review-r2.md](../reviews/app-auto-update-goldfish-review-r2.md): **NO-GO**, 2 blocker (R2-B1 `latest.json` bukan keluaran `tauri build`, R2-B2 penjaga versi vs `inputs.tag`) + 5 warning. **Revisi Putaran #2 ini menutup R2-B1, R2-B2, R2-W1..R2-W5.** Tabel pemetaan ada di §9.
  - Putaran 3 — [app-auto-update-goldfish-review-r3.md](../reviews/app-auto-update-goldfish-review-r3.md): **GO**, 0 blocker, 4 catatan ringan (R3-N1..R3-N4). **Koreksi R3 diterapkan** tanpa mengubah desain; pemetaan ada di §11.

---

## 1. Masalah

`tauri-plugin-updater` sudah terpasang di `src-tauri/Cargo.toml`, sudah diregistrasi di `lib.rs`, dan `tauri.conf.json` sudah punya `plugins.updater.endpoints` + `pubkey`. Namun rilis `v4.0.0` di GitHub **tidak berisi artefak updater**:

| Yang dicek | Hasil aktual (3 Des 2026) |
| --- | --- |
| `https://github.com/Yudhistira-Official/Mikro-Kas/releases/latest/download/latest.json` | **HTTP 404** |
| Asset rilis `v4.0.0` (7 file) | `mikrokas_4.0.0_x64-setup.exe`, `..._x64_en-US.msi`, `..._amd64.AppImage`, `..._amd64.deb`, `...-1.x86_64.rpm`, `..._aarch64.dmg`, `mikrokas_aarch64.app.tar.gz` — **tanpa `latest.json`, tanpa `*.sig`** |
| `bundle.createUpdaterArtifacts` di `tauri.conf.json` | **tidak ada** (default `false`) |
| Release lain | ada rilis tambahan bertag **`main`** hasil `workflow_dispatch`, isinya identik v4.0.0 — dan **dipublikasikan setelah** `v4.0.0` (03:40Z vs 04:24Z) |

Akibat urutan publikasi itu, `releases/latest` **saat ini** sudah menunjuk rilis `main`, bukan `v4.0.0`. Risiko "endpoint menunjuk rilis salah" bukan teoretis, sudah terjadi: bahkan bila `latest.json` ada di rilis `v4.0.0`, URL `/latest/download/latest.json` tetap akan mencari di rilis `main`.

Artinya: mekanisme update sudah "dipasang" tetapi **tidak pernah bisa jalan** karena (a) bundler tidak menghasilkan paket updater + signature, (b) tidak ada `latest.json` untuk dibaca plugin, (c) endpoint 404.

Tambahan masalah pipeline:
1. `release.yml` menulis `releaseBody` dengan versi **hardcoded** `v4.0.0`, jadi catatan rilis akan salah pada rilis berikutnya.
2. `workflow_dispatch` membuat rilis bertag `main` (bukan `v*`), yang mengotori daftar rilis dan berpotensi tertukar dengan `latest`.
3. Tidak ada penjaga bahwa tag `vX.Y.Z` sama dengan `version` di `tauri.conf.json` / `package.json` / `Cargo.toml`. Bila tag naik tetapi versi tidak, updater akan menganggap aplikasi sudah terbaru **selamanya**.
4. `plugins.updater.dialog: true` adalah sisa konfigurasi versi lama; struct `Config` di `tauri-plugin-updater 2.10.1` tidak punya field `dialog`, jadi nilainya diabaikan tanpa peringatan (dead config).

---

## 2. Tujuan & Non-Tujuan

### Tujuan
1. **Satu halaman pengaturan baru** (`/update`) berisi: versi saat ini, status pemeriksaan, catatan rilis, tombol **Check for Update**, **Update & Restart**, dan **Later**.
2. Rilis GitHub menghasilkan `latest.json` + signature yang valid sehingga update benar-benar bisa diunduh dan diverifikasi.
3. **Auto update**: pemeriksaan otomatis saat aplikasi dibuka (setelah jeda) dan berkala tiap 6 jam, dengan notifikasi tidak mengganggu (banner yang bisa ditunda).
4. **Sync update**: perangkat LAN (Client PC / Client Mobile) tahu versi Server dan aplikasinya sendiri, lalu memperingatkan bila berbeda — supaya Server dan Client tidak berjalan di versi berbeda (kontrak REST/WS bisa berubah antar versi).
5. Update **hanya** dipicu pengguna (tidak install diam-diam), karena restarti bisa memutus transaksi/shift yang sedang berjalan.

### Non-Tujuan
- **Android tidak didukung updater** (`Update::install_inner` untuk `cfg(mobile)` adalah no-op). Halaman `/update` **tetap dapat dibuka read-only**: `Update & Restart` nonaktif dengan `InfoNote`, sedangkan `Check for Update` dapat ditekan tetapi di Android langsung berakhir `Gagal memeriksa` + "Update tidak didukung di Android" (plugin tidak punya target manifest untuk OS ini; lihat §5.6). Distribusi APK tetap manual.
- Tidak ada self-hosted update server. Endpoint tetap GitHub Releases (`latest.json`).
- Tidak ada channel beta/nightly, tidak ada rollback otomatis.
- Tidak ada delta update (unduhan penuh tiap rilis).
- Tidak ada update otomatis tanpa konfirmasi pengguna.

---

## 3. Keputusan Arsitektur (Opsi & Trade-Off)

### Keputusan 1: Updater dijalankan dari Rust command vs dari JS (`@tauri-apps/plugin-updater`)

| Aspek | A. Rust command (dipilih) | B. JS plugin |
| --- | --- | --- |
| Dependency npm baru | tidak perlu | perlu `@tauri-apps/plugin-updater` (belum ada di `node_modules`) |
| Capability baru | tidak perlu | perlu `updater:default` di `capabilities/default.json` (menambah permukaan izin ke webview) |
| Kontrol alur (cek → unduh → install → restart) | penuh di Rust, bisa emit event progres | harus rangkai `Update` resource di JS, objek `rid` dipegang JS |
| Aturan Tauri v2 arg | camelCase di JS | idem |
| Risiko | harus menulis ~150 baris Rust | risiko resource `rid` bocor bila halaman ditutup saat unduh |

**Dipilih A.** Alasan: plugin sudah ada di Cargo, tidak menambah izin webview, dan progres unduhan bisa dipancarkan lewat event Tauri yang sudah dipakai halaman lain (`lan-event`, `lan-sync-status`). Catatan penting: `install()` di Windows menjalankan installer lalu `std::process::exit(0)`; di Linux AppImage cukup menimpa binary. Jadi "restart" bukan hal yang bisa dijanjikan seragam — lihat §5.4.

### Keputusan 2: Cara menyimpan objek `Update` antara "check" dan "install"

| Aspek | A. Simpan `Update` di state | B. Satu command `install_app_update` yang check ulang (dipilih) |
| --- | --- | --- |
| Perilaku | tombol Update memakai hasil check sebelumnya | tombol Update memeriksa ulang (1 request kecil) lalu unduh |
| Risiko | `Update` harus `Send + Sync + 'static` untuk masuk managed state — belum dijamin kontrak | tidak ada state, tidak ada lifetime |
| Kasus tepi | manifest berubah di antara check dan install | selalu memakai manifest terbaru |

**Dipilih B.** Request `check` hanya membaca JSON kecil (± beberapa KB); mengulangnya menghilangkan seluruh kelas bug penyimpanan resource. `check_app_update` tetap dipakai untuk tombol **Check for Update** (hanya baca, tanpa unduh).

### Keputusan 3: Arti "sync update"

| Aspek | A. Bandingkan versi via `GET /api/health` (dipilih) | B. Tabel `app_update_state` + endpoint `/api/update/status` |
| --- | --- | --- |
| Data | `/api/health` sudah mengembalikan `version` (= `CARGO_PKG_VERSION` server) | perlu migrasi `045`, tabel baru, command baru, endpoint baru |
| Yang bisa ditampilkan | "Server v4.0.0, perangkat ini v4.1.0 → tidak sama, samakan versi" | juga "Server mengetahui ada v4.2.0 di GitHub" |
| Biaya | ~0 (endpoint sudah ada) | migrasi + sinkronisasi state + admin-only guard |

**Dipilih A** untuk rilis ini. Tujuannya mencegah drift versi Server vs Client, bukan menjadi orkestrator pembaruan terpusat. B dicatat sebagai *upgrade path* bila nanti butuh "update seluruh toko dari satu layar" (lihat catatan ponytail di WP-1.3).

### Keputusan 4: Perilaku tombol **Later**

| Aspek | A. Snooze per versi 24 jam (dipilih) | B. Sembunyikan sampai restart | C. Abaikan permanen per versi |
| --- | --- | --- | --- |
| UX | banner hilang, muncul lagi besok | banner hilang sampai app dibuka ulang | pengguna bisa melewatkan update keamanan |

**Dipilih A.** Disimpan di `localStorage` (`mikrokas.update.snooze` = `{version, until}`), tanpa kolom DB. Bila versi rilis berubah, snooze lama otomatis tidak berlaku.

---

## 4. Alur

```mermaid
flowchart TD
    A[App start] --> B{Platform Android?}
    B -- ya --> Z[Auto-check dimatikan<br/>halaman /update read-only]
    B -- tidak --> C[Tunggu 45 detik]
    C --> D[check_app_update]
    D --> E{Ada versi lebih baru?}
    E -- tidak --> F[status up-to-date<br/>diam]
    E -- ya --> G{Snooze aktif<br/>untuk versi ini?}
    G -- ya --> F2[diam sampai snooze habis]
    G -- tidak --> H[Banner: Versi X tersedia<br/>Detail / Later]
    H -- Later --> I[snooze 24 jam]
    H -- Detail --> J[Buka halaman /update]
    J --> K[Check for Update]
    J --> L[Update & Restart]
    L --> M{Shift aktif atau<br/>antrean offline pending?}
    M -- ya --> N[Dialihkan modal konfirmasi<br/>rincian risiko]
    M -- tidak --> O[Unduh + verifikasi signature]
    N --> O
    O --> P[Install]
    P --> Q[Windows: installer jalan, app exit<br/>Linux AppImage: app.restart  macOS: app.restart]
```

```mermaid
sequenceDiagram
    participant UI as AppUpdate.jsx
    participant R as Rust update_cmd
    participant GH as GitHub Releases latest.json
    UI->>R: check_app_update
    R->>GH: GET latest.json
    GH-->>R: {version, notes, platforms}
    R-->>UI: {current, latest, available, body, date}
    UI->>R: install_app_update
    R->>GH: GET latest.json (ulang)
    R->>GH: GET paket .exe/.AppImage
    R-->>UI: update-progress {phase: "downloading", downloaded, total}
    R->>R: on_download_finish → emit "installing"<br/>lalu verify_signature
    R->>R: install
    Note over R: Windows: process exit + installer relaunch<br/>Linux/macOS: app.restart()
```

---

## 5. Spesifikasi

### 5.1 Kontrak Command Tauri (Rust)

Semua di `src-tauri/src/commands/update_cmd.rs` (baru). Argumen top-level dari JS tetap **camelCase** (tidak ada argumen di modul ini — hanya `app` internal).

```rust
#[derive(Serialize, Clone)]
pub struct UpdateCheckResult {
    // Satu sumber kebenaran: app.package_info().version
    pub current_version: String,
    pub latest_version: Option<String>,
    pub available: bool,
    pub body: Option<String>,      // catatan rilis (markdown GitHub)
    pub date: Option<String>,      // RFC3339
    pub target: String,            // mis. "windows-x86_64"
    pub error: Option<String>,     // pesan ramah bila cek gagal (offline/404/parse)
    pub checked_at: String,        // RFC3339 waktu cek berjalan
}

#[derive(Serialize, Clone)]
pub struct UpdateProgress {
    pub phase: String,             // "downloading" | "installing"
    pub downloaded: u64,
    pub total: Option<u64>,        // None = panjang tidak diketahui → UI indeterminate
}

#[derive(Serialize, Clone)]
pub struct AppVersionInfo {
    pub version: String,           // app.package_info().version
    pub platform: String,          // tauri_plugin_updater::target(), mis. "windows-x86_64"
}
```

**Hanya dua fase.** `Update::download_and_install` memanggil `on_download_finish` **sebelum** `verify_signature` (`updater.rs:710` lalu `:712`; `download_and_install` di `:728`), jadi fase `verifying` tidak bisa dipancarkan jujur. Kontraknya: `downloading` → di dalam `on_download_finish` emit `installing` (verifikasi signature berjalan sesudahnya; kegagalan verifikasi keluar sebagai `Err`). Aturan "IPC putus setelah `installing` = sukses" bergantung pada emit di hook itu, bukan setelah `install()`.

| Command | Perilaku | Error |
| --- | --- | --- |
| `get_app_version(app) -> AppVersionInfo` | `AppVersionInfo { version: app.package_info().version.to_string(), platform: manifest_target() }`. **Bukan** `env!("CARGO_PKG_VERSION")` — lihat §5.3. `manifest_target()` adalah helper privat: `tauri_plugin_updater::target().unwrap_or_else(|| format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH))`. `tauri_plugin_updater::target()` (`updater.rs:1316`, diekspor lewat `pub use updater::*`) mengembalikan `darwin-*` di macOS, cocok dengan kunci `latest.json`; `std::env::consts::OS` menghasilkan `macos-*` dan hanya dipakai sebagai fallback. Jangan daftarkan sebagai command. | — |
| `check_app_update(app) -> UpdateCheckResult` | `app.updater()?.check().await`; desain **tidak** mengembalikan `Err` untuk kegagalan jaringan — kegagalan diisi ke `error` agar UI bisa menampilkan status tanpa toast merah. `current_version` diisi dari `app.package_info().version`. | `Err` hanya untuk kesalahan konfigurasi (pubkey/endpoint) |
| `get_update_state(app) -> Option<UpdateCheckResult>` | Baca `UpdateState` (`Mutex<Option<UpdateCheckResult>>`), **tanpa** jaringan. Dipakai halaman untuk "Terakhir diperiksa" saat dibuka. | — |
| `install_app_update(app) -> Result<(), String>` | `check()` ulang → `None` = `Err("Sudah versi terbaru")` → `download_and_install(on_chunk, on_download_finish)`; emit `update-progress` `downloading` setiap chunk (throttle 200 ms, `total = None` → UI indeterminate) dan `installing` sekali dari `on_download_finish`. | `Err` = signature invalid, unduhan gagal, format paket tidak dikenal |
| `restart_app(app) -> ()` | `app.restart()` (bertipe `!`, jadi fungsi tetap tidak kembali). Balikan **harus** `()` atau `Result<(), String>` — `-> !` gagal kompilasi karena `#[tauri::command]` memanggil `(&result).blocking_kind()` yang butuh `T: IpcResponse`, dan `!` tidak memenuhinya. | — |

`friendly_error` wajib memetakan varian plugin secara eksplisit:

| Varian `tauri_plugin_updater::Error` | Pesan UI |
| --- | --- |
| `ReleaseNotFound` (manifest 404 — kondisi saat ini) | "Belum ada rilis update yang diterbitkan untuk platform ini." |
| `Reqwest` / `Network` | "Tidak dapat menghubungi GitHub. Periksa koneksi internet." |
| `Serialization` | "Format `latest.json` tidak dikenali." |
| `TargetNotFound` / `TargetsNotFound` | "Rilis ini belum menyediakan paket untuk platform Anda." |
| `Minisign` / `SignatureUtf8` / `Base64` | "Paket update tidak valid (signature)." |
| `InvalidUpdaterFormat` / `BinaryNotFoundInArchive` | "Paket update rusak atau tidak dikenali." |
| `PackageInstallFailed` / `DebInstallFailed` | "Instalasi dibatalkan atau butuh izin administrator." |
| lainnya (`_` karena enum `#[non_exhaustive]`) | `e.to_string()` apa adanya, dicatat ke log sebagai `UPDATE: {e}` |

Wajib ada cabang `_` — enum `Error` di plugin 2.10.1 adalah `#[non_exhaustive]`; `match` tanpa wildcard gagal kompilasi.

Catatan penting: manifest 404 **tidak** menghasilkan error jaringan — plugin mencatat `error!` lalu berakhir di `ReleaseNotFound`. Menangkap `Reqwest` saja akan membuat pesan 404 tampil sebagai "tidak ada internet".

Event: `update-progress` (payload `UpdateProgress`). Tidak ada event global lain — halaman membaca hasil `check` secara langsung.

Batasan implementasi (penting untuk Worker):
- `install_app_update` **harus** memanggil `install` di luar lock DB; tidak menyentuh `DbState` sama sekali.
- Di Windows, `install()` **mengakhiri proses**. Perintah ini tidak akan pernah mengembalikan `Ok` ke UI di Windows. Frontend harus memperlakukan "koneksi IPC terputus setelah fase `installing`" sebagai sukses, bukan error.
- Di Android (`cfg(mobile)`), `install` adalah no-op: command `install_app_update` harus mengembalikan `Err("Update tidak didukung di Android")`. Halaman tetap dirender read-only (§5.6).

### 5.2 Auto-check (Rust, `lib.rs`)

`spawn_update_auto_checker(app)`, dipanggil di `setup`:

1. `#[cfg(not(target_os = "android"))]` saja.
2. Tunda 45 detik pertama (agar tidak bersaing dengan IPC startup dashboard).
3. Cek setiap 6 jam. Mode `client_mobile` tetap boleh cek (tidak mengganggu).
4. Hasil disimpan di `Mutex<Option<UpdateCheckResult>>` pada managed state `UpdateState`; dibaca halaman lewat `get_update_state()` (§5.1) untuk kolom "Terakhir diperiksa".
5. Emit `update-available` (payload `{version, body, date}`) **hanya** bila `available == true`. Rust **tidak** tahu dan tidak boleh membaca snooze; penyaringan snooze 100% di frontend.

**Runtime:** crate ini tidak punya runtime Tokio global. Jangan memanggil `tokio::time::interval` langsung — akan panic "no reactor running". Ikuti pola `lan_client::spawn_offline_sync_worker` (`src-tauri/src/lan_client/mod.rs:956`): `std::thread::Builder::new().name("mikrokas-update-check")`, lalu `tokio::runtime::Builder::new_current_thread().enable_all()`, `runtime.block_on(async { ... })`, `std::thread::sleep` untuk jeda. Alternatif yang juga sah: `tauri::async_runtime::spawn` + `tokio::time::sleep` (runtime Tauri sudah aktif). Pilih satu, jangan campur.

Tidak ada kolom DB baru. "Terakhir dicek" bersifat per-sesi; setelah restart dan sebelum cek pertama, `get_update_state()` mengembalikan `None` dan UI menampilkan "Belum diperiksa".

### 5.3 Sumber versi (satu kebenaran)

Updater membandingkan `app.package_info().version`, yang berasal dari **`version` di `tauri.conf.json`** (bila diisi), bukan `CARGO_PKG_VERSION`. Server LAN sebaliknya melaporkan `SERVER_VERSION = env!("CARGO_PKG_VERSION")` (`lan_server/auth.rs:13`) lewat `GET /api/health`.

Bila hanya salah satu dinaikkan, aplikasi memasang versi baru tetapi mengira dirinya versi lama (updater menawarkan update terus-menerus), atau kartu LAN melaporkan `match` padahal binary berbeda.

Aturan:
- API `get_app_version` dan `current_version` di `UpdateCheckResult` **selalu** `app.package_info().version`.
- `4.0.0` saat ini identik di tiga berkas; itu kebetulan, bukan jaminan.
- WP-0.2 wajib menjaga **tiga** berkas agar sama dengan tag: `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml`, `package.json`. Rilis gagal bila ada yang menyimpang, dan pesan menyebut berkas mana.
- `SERVER_VERSION` (health) dibiarkan memakai `CARGO_PKG_VERSION`: nilainya sama selama penjaga WP-0.2 dijalankan. Bila nanti berbeda, sumbernya sudah ditandai di sini.

### 5.4 Matriks install per OS

| OS | `install()` | Proses | Penanganan UI |
| --- | --- | --- | --- |
| Windows (NSIS `installMode: passive`) | Menulis installer ke temp, jalankan `/P /R`, lalu `exit(0)` | Proses mati, installer menghidupkan ulang app | UI: overlay "Menginstal… aplikasi akan terbuka kembali otomatis" dan **tidak** menunggu promise |
| Windows (MSI) | `msiexec /passive /promptrestart` | idem | idem |
| Linux AppImage | Menimpa binary, return `Ok` | Perlu `app.restart()` | Setelah `Ok`, panggil `restart_app` |
| Linux `.deb`/`.rpm` | Install via `pkexec`/`sudo` (bisa muncul prompt OS) | Perlu `app.restart()` | Tampilkan info "butuh izin administrator" bila gagal |
| macOS | Menimpa `.app` bundle, return `Ok` | Perlu restart | idem AppImage |

`pubkey` yang terpasang di `tauri.conf.json` sudah berupa kunci minisign valid (`DB485A3C8C8E6F7F`). Kunci privat **tidak** boleh masuk repo; workflow mengharapkan secret `TAURI_SIGNING_PRIVATE_KEY` + `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`.

### 5.5 Sync update di LAN (mode `client_pc` / `client_mobile`)

`GET /api/health` sudah mengembalikan:

```json
{ "status": "ok", "app": "mikrokas", "version": "4.0.0", "store_name": "…", "server_time": "…" }
```

Command baru `get_lan_version_info(app, state) -> LanVersionInfo`:

```rust
pub struct LanVersionInfo {
    pub local_version: String,   // app.package_info().version
    pub server_version: Option<String>,
    pub match_status: String,  // "match" | "mismatch" | "unreachable" | "not_lan"
    pub server_ip: Option<String>,
}
```

- Hanya berjalan bila `mode` ∈ {`client_pc`, `client_mobile`} dan `server_ip` terisi; selain itu `match_status = "not_lan"`.
- Memakai `lan_client::test_connection(base_url)` yang sudah ada (baca `version` dari respons). **Timeout 4 detik** — `HEALTH_TIMEOUT` (`lan_client/mod.rs:22`), jangan buat konstanta baru.
- `mismatch` → halaman menampilkan peringatan: "Server v4.1.0, perangkat ini v4.0.0. Samakan versi agar transaksi & sinkronisasi tetap cocok."
- Tidak memblokir transaksi.

### 5.6 Halaman baru `/update`

Berkas `src/pages/AppUpdate.jsx`, memakai `PageShell`, `DataPanel`, `InfoNote`, dan `StatusBadge` dari `PageKit` (pola sama dengan `DatabaseMaintenance.jsx`).

Struktur:

1. **Header** — `PageShell eyebrow="PENGATURAN" title="Update Aplikasi"`.
2. **Kartu Versi** (grid 2 kolom di desktop, 1 kolom < 768px)
   - Baris: `Versi terpasang` (dari `get_app_version().version`); `Versi terbaru` / `—`; `Terakhir diperiksa` (dari `checked_at` hasil `get_update_state()`, relatif) / "Belum diperiksa"; `Platform` (dari `get_app_version().platform`).
   - `StatusBadge`: `Terbaru` (success) / `Update tersedia` (warning) / `Gagal memeriksa` (danger) / `Memeriksa…` (neutral).
3. **Catatan Rilis** (`DataPanel`, `<details>` bila `body` panjang)
   - Render markdown sebagai teks pra-format (`whitespace: pre-wrap`), **tanpa** `dangerouslySetInnerHTML`. Isi `body` berasal dari GitHub — diperlakukan sebagai data tak tepercaya.
4. **Progres unduhan** (muncul saat fase `downloading` atau `installing`)
   - `<progress>` natif + teks `x.y MB / z MB (45%)`; bila `total` = `None`, `<progress>` tanpa `value` (indeterminate) + teks `x.y MB`. Saat fase `installing` tampilkan "Memverifikasi & menginstal…" (tanpa persentase). Semua tombol `disabled` selama fase berjalan.
5. **Aksi**
   - `Check for Update` (`btn-secondary`) — memanggil `check_app_update`, memperbarui state, toast hasil.
   - `Update & Restart` (`btn-primary`, hanya aktif bila `available`) — lihat §5.7.
   - `Later` (`btn-secondary`, hanya muncul bila `available`) — set snooze 24 jam untuk versi itu, toast "Diingatkan lagi besok", lalu kembali ke `/sistem`.
6. **Kartu Kesamaan Versi Jaringan** (hanya mode LAN) — hasil `get_lan_version_info`, dengan tombol `Periksa Ulang`.

Navigasi & izin:
- Rute `App.jsx`: `<Route path="/update" element={currentUser?.role === "admin" ? <AppUpdate /> : <Navigate to="/sistem" replace />} />`, plus import statis (aturan repo: tanpa `React.lazy`). Catatan: `RoleGuard` (`App.jsx:135-139`) sudah lebih dulu mengalihkan non-admin ke `/`/`/transaksi`, jadi tujuan `/sistem` praktis tak tercapai; penjaga efektif ada di `permissions.js` + `RoleGuard`. Tidak berbahaya — jangan "perbaiki" ke route lain.
- `src/utils/permissions.js`: `if (path === "/update") return role === "admin";` (di atas cabang admin/supervisor, pola sama seperti `/jaringan`).
- `src/utils/pageCatalog.js`: tambahkan satu entri `"/update": { title: "Update Aplikasi", description: "…" }`. Tanpa entri ini menu tidak muncul di pencarian sidebar (`Sidebar.jsx` memakai katalog itu untuk `pageSnippet`/`pageSearchText`).
- Sidebar `Pengaturan`: entri `{ path: "/update", label: "Update Aplikasi", icon: "system_update", desc: "Periksa & pasang versi terbaru dari GitHub, lalu restart" }` — tepat setelah `Log Sistem`.
- `MobileLayout.jsx` `drawerRoutes`: tambahkan `{ path: "/update", label: "Update Aplikasi", icon: "system_update" }`.
- **Android standalone & HP (`client_mobile`):** berbeda penanganan.
  - Android `standalone` memakai `MobileLayout` sebagai `AppLayout` → halaman **dapat dibuka read-only**: `Versi terpasang`/`Platform`/catatan rilis tampil, `Update & Restart` **dan** `Later` `disabled`, dengan `InfoNote` "Update otomatis belum tersedia di Android; periksa versi di sini, lalu pasang APK terbaru secara manual." Tombol `Check for Update` tetap dapat ditekan, tetapi di Android `check_app_update` langsung mengembalikan `error = "Update tidak didukung di Android"` (tanpa membaca manifest: `tauri_plugin_updater::target()` menghasilkan `None` di luar windows/linux/macos — `updater.rs:1316`, `updater_os()` hanya tiga OS itu), sehingga UI menampilkan badge `Gagal memeriksa` + pesan tersebut. Ini **disengaja**, bukan bug; verifikasi update yang sebenarnya di Android dilakukan manual dengan membandingkan versi build/APK.
  - `client_mobile` memakai tree rute terpisah di `App.jsx` yang hanya punya `/` — halaman `/update` **tidak dapat diakses sama sekali**, dan drawer sudah dikecualikan untuk `client_mobile`. Ini bukan bug; berbeda dari `standalone` Android yang memang punya `MobileLayout` penuh.

### 5.7 Aturan konfirmasi "Update & Restart"

Sebelum mengunduh, halaman memeriksa kondisi lewat command yang **sudah ada**:

| Kondisi | Sumber data | Perilaku |
| --- | --- | --- |
| Shift kasir aktif | `invoke("list_shift", { statusFilter: "open" })` (`shift_cmd.rs`, hasil `[]` = tidak ada shift terbuka) | Modal konfirmasi: "Shift masih terbuka. Update akan menutup aplikasi. Lanjutkan?" |
| Antrean offline `pending_count > 0` (Client PC) | `get_offline_queue_status` | Modal konfirmasi: "Ada N transaksi belum tersinkron. Update sekarang berisiko menunda sinkronisasi." dengan tombol `Sinkronkan Dulu` |
| Client lain terhubung (mode `server`) | `get_lan_server_status().connected_ws_clients` | Info di modal: "N klien terhubung akan terputus sementara." |

Catatan uji: `pending_count` menghitung status `PENDING_SYNC` **dan** `SYNCING` (`lan_client/sync.rs:93-96`), jadi angka bisa > 0 walau tidak ada yang benar-benar menunggu (sisa proses berjalan). Bukan bug; jangan dilaporkan sebagai temuan saat QA.

**Aturan keamanan yang tidak boleh disederhanakan:** peringatan antrean offline dan shift adalah bagian dari fitur, bukan hiasan. Bila Worker perlu menebak nama command, verifikasi dulu dengan `cargo check` + `grep`, jangan mengarang nama command.

### 5.8 Banner startup

Banner `offline-banner` yang ada dirender di **`src/App.jsx:411`**, bukan di `DesktopLayout.jsx`. Tambahkan banner update di berkas yang sama, tepat sesudah blok `offline-banner`, agar gayanya konsisten dan tidak muncul dua banner berlapis:

- Listener `listen("update-available")` dipasang di komponen akar `App` (efek yang sama dengan listener error/startup lain), bukan di layout.
- Bila versi di-snooze (`localStorage` `mikrokas.update.snooze`) dan `until > now` → abaikan.
- Selain itu tampilkan: "Versi X tersedia" + tombol `Detail` (navigasi `/update`) + `Later` (set snooze).
- Posisi untuk mobile (`MobileLayout`): kelas CSS membungkus banner dengan `fixed` di atas bottom nav + safe-area. Yang memilih layout adalah `App.jsx:153`, jadi aturan posisi cukup di CSS, tanpa duplikat markup.

Catatan untuk Worker/Designer: jangan menambahkan banner kedua ke `DesktopLayout.jsx`. Berkas itu hanya punya `lan-status-bar` dan listener `lan-sync-status`; tidak ada pola `offline-banner` di sana.

---

## 6. Kasus Tepi & Penanganan Error

| Kasus | Perilaku |
| --- | --- |
| Tidak ada internet | `check_app_update` mengembalikan `error` dari `friendly_error` (`Reqwest`/`Network`); UI menampilkan badge `Gagal memeriksa` + tombol `Coba Lagi`. Bukan toast error berulang. |
| `latest.json` 404 (kondisi saat ini) | `Error::ReleaseNotFound` → pesan khusus "Belum ada rilis update yang diterbitkan untuk platform ini." Dicatat di log Rust. **Bukan** error jaringan. |
| Signature tidak valid | `install_app_update` → `Err("Paket update tidak valid (signature)")`. Tidak ada percobaan install sebagian. |
| Unduhan terputus | `Err`, file temp dibuang oleh plugin; tombol kembali aktif. |
| Ruang disk kurang | `Err` dari plugin; UI memberi saran hapus file sementara. |
| Install gagal karena izin (Linux deb/rpm) | `Err`; UI menyarankan jalankan ulang dengan hak administrator / unduh manual dari GitHub. |
| Update ditekan saat unduh berjalan | Semua tombol `disabled` selama `phase != null`. |
| Dua instance app berjalan | Tidak didukung; tidak ada lock khusus. Dicatat sebagai keterbatasan. |
| Android (`standalone`, `MobileLayout`) | Halaman dapat dibuka **read-only**: `Update & Restart`/`Later` `disabled`, `InfoNote` "pasang APK manual". `Check for Update` dapat ditekan tetapi selalu berakhir `Gagal memeriksa` + "Update tidak didukung di Android" (tidak ada target manifest untuk OS ini) — disengaja, bukan bug. |
| `client_mobile` (HP) | Tree rute terpisah di `App.jsx` hanya punya `/`; `/update` tidak dapat diakses. Bukan bug. |
| Versi rilis lebih rendah dari lokal | Plugin hanya menawarkan versi lebih baru; `allowDowngrades` tidak dipakai. |
| Tag `v*` tanpa bump versi | Dicegah langkah penjaga di workflow (WP-0.2), bukan di runtime. |
| Unduhan selesai tapi IPC putus (Windows) | Dianggap sukses bila fase terakhir `installing` (dipancarkan dari `on_download_finish`); UI tidak menampilkan error. |
| Paket kecil / `Content-Length` tidak ada | `on_chunk` bisa tidak terpanggil atau `total = None`; UI menampilkan `<progress>` indeterminate, bukan 0%. |

---

## 7. Acceptance Criteria

1. **Artefak lokal:** `npx tauri build` dengan `TAURI_SIGNING_PRIVATE_KEY` ter-set menghasilkan satu `*.sig` di samping **setiap** paket updater di `src-tauri/target/release/bundle/**` (NSIS, MSI, AppImage, deb, rpm, `*.app.tar.gz`). Bundler **tidak** menulis `latest.json`; itu keluaran `tauri-action` di GitHub dan diuji oleh AC #2.
2. Endpoint `https://github.com/Yudhistira-Official/Mikro-Kas/releases/latest/download/latest.json` mengembalikan HTTP 200, `version` = tag rilis, dan `platforms` memuat **keempat** kunci: `windows-x86_64`, `linux-x86_64`, `darwin-x86_64`, `darwin-aarch64`. Pemeriksaan ini **wajib** dan otomatis lewat job `verify-latest-json` dengan `needs: build-and-release` + `if: ${{ always() }}`, diikuti langkah pertama "Pastikan build tidak gagal" (`BUILD_RESULT`). `always()` sengaja dipakai supaya verifikasi **tetap jalan** saat satu leg matrix `cancelled` — run `v4.0.0` (31237595618, `macos-13` cancelled) berakhir `cancelled` dan `darwin-x86_64` memang hilang dari manifest; justru kasus itu yang harus tertangkap (R2-W4). Kegagalan build sungguhan (`failure`, mis. secret signing kosong atau penjaga versi) dilaporkan lebih dulu lewat langkah penjaga sebagai **penyebab build**, bukan sebagai "kunci hilang" (R3-N4).
3. Halaman `/update` dapat dibuka admin dari sidebar, muncul di **pencarian** sidebar (butuh entri `pageCatalog.js`), dan ada di drawer mobile. **Non-admin tidak dapat membukanya**: `RoleGuard` (`src/App.jsx:135-139`) mengalihkan ke `/` atau `/transaksi`, dan `permissions.js` menolak `/update` untuk peran selain `admin`. Yang diuji adalah penjaga efektif itu — **bukan** tujuan `/sistem` (tujuan itu praktis tak tercapai, lihat §5.6).
4. `Check for Update` pada versi terpasang terbaru menampilkan badge `Terbaru` tanpa error, dan selesai ≤ 10 detik pada koneksi 1 Mbps ke atas. Bila > 10 detik karena jaringan, UI menampilkan `Memeriksa…` (bukan error) — batas 10 detik mengukur tidak adanya *error palsu*.
5. `Check for Update` saat offline menampilkan `Gagal memeriksa` + tombol `Coba Lagi`, tidak crash.
6. `Update & Restart` pada build Windows: unduhan berjalan dengan progres, installer berjalan passive, aplikasi terbuka kembali dengan versi baru. "Data utuh" diukur konkret: `SELECT COUNT(*) FROM transaksi` dan `SELECT COUNT(*) FROM produk` sama sebelum dan sesudah update, dan `PRAGMA integrity_check` mengembalikan `ok`.
7. `Later` menyembunyikan banner dan mempertahankan penyembunyian selama 24 jam untuk versi yang sama; versi berbeda tetap memunculkan banner.
8. Mode `client_pc` pada Server versi lebih baru menampilkan `mismatch` beserta kedua nomor versi.
9. Semua teks UI berbahasa Indonesia, konsisten dengan halaman lain.
10. `cargo check`, `cargo test --lib`, dan `npm run build` hijau.
11. `get_app_version().version` sama dengan `app.package_info().version` (diuji manual: bandingkan dengan tampilan versi di About/paket terpasang), bukan `CARGO_PKG_VERSION` hardcode.

---

## Detailed Implementation Plan

Pembagian peran mengikuti aturan kanal: **`@Worker Coder` eksklusif backend/Rust/pipeline rilis**, **`@Frontend Designer` eksklusif seluruh UI (`src/**`, CSS)**.

Aturan pemisahan: tidak ada dua WP **berbeda peran** yang menyentuh file yang sama. WP-2.1 → WP-2.2 dijalankan **berurutan oleh peran yang sama** (`@Frontend Designer`) dan berbagi `global.css`, `MobileLayout.jsx`, `App.jsx` — itu disengaja, bukan konflik kerja.

### Fase 0 — Pipeline rilis (Backend, prasyarat mutlak)

**WP-0.1 (`@Worker Coder`) — Aktifkan artefak updater**
- **File:** `src-tauri/tauri.conf.json`.
- **Cakupan:**
  - Tambah `"createUpdaterArtifacts": true` di dalam `bundle` (pertahankan `active`, `targets`, `icon`).
  - Hapus `plugins.updater.dialog` (field tidak ada di plugin v2, dead config). Pertahankan `endpoints`, `pubkey`, dan `windows.installMode: "passive"`.
  - Jangan ubah `version` pada WP ini.
- **Verifikasi:** `cd src-tauri; cargo check` + `npx tauri build --no-bundle --debug` (cepat, tanpa installer) — membuktikan konfigurasi terbaca dan build tidak gagal karena skema. **Bukan** bukti artefak `.sig`; itu diuji di Fase 3.

**WP-0.2 (`@Worker Coder`) — Perbaikan `release.yml`**
- **File:** `.github/workflows/release.yml`.
- **Cakupan:**
  1. **Satu variabel TAG untuk semua langkah.** Langkah pertama job, `shell: bash`:
     ```yaml
     - name: Tentukan tag rilis
       id: release_tag
       shell: bash
       env:
         INPUT_TAG: ${{ inputs.tag }}
         REF_NAME: ${{ github.ref_name }}
       run: |
         TAG="${INPUT_TAG:-$REF_NAME}"
         case "$TAG" in
           v*) echo "tag=$TAG" >> "$GITHUB_OUTPUT" ;;
           *) echo "::error::Tag '$TAG' harus berawalan v (mis. v4.0.1)."; exit 1 ;;
         esac
     ```
     Semua langkah sesudahnya memakai `${{ steps.release_tag.outputs.tag }}` (atau `env.TAG`). **`github.ref_name` tidak dipakai lagi di mana pun** — pada `workflow_dispatch` dari `main` nilainya `main`, bukan tag.
  2. Langkah penjaga versi sebelum build: bandingkan TAG tanpa awalan `v` dengan `version` di **tiga** berkas — `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml`, `package.json`. Gagal dengan pesan yang menyebut berkas mana yang menyimpang: "Tag v4.1.0 ≠ versi di src-tauri/Cargo.toml (4.0.0). Naikkan ketiganya; updater memakai tauri.conf.json." Langkah ini juga **wajib `shell: bash`** (runner `windows-latest` default PowerShell, jadi tanpa itu skrip gagal parse); baca JSON/TOML lewat `node -p` atau `python` agar tidak butuh alat tambahan.
  3. `workflow_dispatch` mendapat input `tag` **wajib** berformat `v*` — deklarasikan di blok `on:` karena `inputs.tag` hanya ada bila dideklarasikan:
     ```yaml
     on:
       push:
         tags: ["v*"]
       workflow_dispatch:
         inputs:
           tag:
             description: "Tag rilis, mis. v4.0.1"
             required: true
             type: string
     ```
     `tauri-action` memakai `tagName: ${{ steps.release_tag.outputs.tag }}` dan `releaseName: "MikroKas ${{ steps.release_tag.outputs.tag }} - Desktop"`. `workflow_dispatch` sekarang **wajib** menyertakan `tag`, sehingga tidak bisa lagi membuat rilis bertag `main`. Rilis `main` yang sudah publik dihapus manual oleh pengguna (tindakan tak dapat dibatalkan — jangan otomatiskan).
  4. `releaseBody` tidak lagi hardcoded `v4.0.0` — pakai `${{ steps.release_tag.outputs.tag }}`; isi "Fitur Baru / Perbaikan" diisi manual per rilis.
  5. Langkah gagal-cepat signing (`shell: bash` **wajib** diset — runner `windows-latest` default PowerShell) **dan** job verifikasi manifest pasca-rilis:
     ```yaml
     - name: Verifikasi signing key
       shell: bash
       env:
         KEY: ${{ secrets.TAURI_SIGNING_PRIVATE_KEY }}
       run: |
         if [ -z "$KEY" ]; then
           echo "::error::TAURI_SIGNING_PRIVATE_KEY kosong; build gagal setelah bundling tanpa .sig."
           exit 1
         fi
     ```
     dan job terpisah `verify-latest-json` — **dua langkah, satu job**:
     ```yaml
       verify-latest-json:
         needs: build-and-release
         if: ${{ always() }}
         runs-on: ubuntu-latest
         steps:
           - name: Pastikan build tidak gagal
             shell: bash
             env:
               BUILD_RESULT: ${{ needs.build-and-release.result }}
             run: |
               if [ "$BUILD_RESULT" = "failure" ]; then
                 echo "::error::Build gagal ($BUILD_RESULT). Perbaiki job build-and-release dulu; verifikasi manifest dilewati agar penyebab asli tidak tertutup."
                 exit 1
               fi
               if [ "$BUILD_RESULT" = "cancelled" ]; then
                 echo "::warning::Job build berakhir '$BUILD_RESULT' (kemungkinan satu leg matrix dibatalkan). Manifest tetap diverifikasi."
               fi
           # ... langkah "Verifikasi latest.json" (curl + jq, 4 kunci) seperti sekarang, tidak berubah
     ```
     Alasan bentuk ini: `needs.build-and-release.result` hanya bernilai `success | failure | cancelled | skipped`, dan **satu leg matrix `cancelled` membuat agregat job `build-and-release` = `cancelled`** (terbukti: run `v4.0.0` 31237595618). Jadi satu syarat berbasis hasil `success` saja mustahil memenuhi dua kebutuhan sekaligus: ia melewati verifikasi tepat pada kasus leg `cancelled` yang harus ditangkap (R2-W4). Karena itu syaratnya `always()` (verifikasi selalu jalan), dan R3-N4 dipenuhi langkah "Pastikan build tidak gagal": build `failure` disebut sebagai penyebab lebih dulu dan gagal di langkah itu, bukan muncul sebagai "kunci hilang".
  6. Antisipasi `latest.json` saling menimpa antar job matrix: set `strategy.max-parallel: 1` pada job build. Ini **pengaman tambahan**, bukan pengganti butir 5.
  7. Deteksi platform hilang mengandalkan butir 5, bukan `fail-fast`: satu leg matrix yang `cancelled`/`skipped` **membuat agregat job `build-and-release` = `cancelled`** (terbukti: run `v4.0.0` 31237595618 berakhir `cancelled` karena `macos-13` dibatalkan, dan rilis tetap terbit tanpa paket macOS x86_64 sehingga `darwin-x86_64` tidak ada di manifest). Karena itu job `verify-latest-json` memakai `always()`, **bukan** syarat hasil `success` — syarat hasil `success` justru melewati verifikasi tepat pada skenario ini. Alternatif yang setara dan lebih ketat: tambahkan konklusi per-leg matrix ke ringkasan, tetapi verifikasi kunci 4 platform di manifest tetap sumber kebenaran.
- **Verifikasi:** review manual + `workflow_dispatch` uji pada tag `v4.0.1` di repo (tindakan pengguna, karena menyentuh rilis publik). Lulus bila penjaga menerima `v4.0.1`, rilis keluar bertag `v4.0.1` (bukan `main`), dan `verify-latest-json` hijau dengan 4 kunci.

**WP-0.3 (`@Worker Coder`) — Prosedur bump versi**
- **File:** `docs/RELEASING.md` (baru), `CHANGELOG.md`.
- **Cakupan:** salin §8 dokumen ini ke `docs/RELEASING.md` (jangan mengedit dokumen desain — dokumen desain beku setelah disetujui) dan tambahkan entri `[Unreleased]` di `CHANGELOG.md`. Tanpa WP ini, AC #2 tidak punya pemilik dan penjaga WP-0.2 akan menggagalkan rilis pertama setelah 4.0.0.
- **Verifikasi:** `docs/RELEASING.md` memuat 5 langkah §8 dan `CHANGELOG.md` punya bagian versi baru.

### Fase 1 — Backend updater (Backend)

**WP-1.1 (`@Worker Coder`) — Modul `update_cmd.rs`**
- **File:** `src-tauri/src/commands/update_cmd.rs` (baru), `src-tauri/src/commands/mod.rs` (tambah `pub mod update_cmd;`), `src-tauri/src/lib.rs` (registrasi **5** command di `generate_handler!` + `manage(UpdateState)`).
- **Cakupan:** `get_app_version`, `check_app_update`, `get_update_state`, `install_app_update`, `restart_app` sesuai §5.1; `restart_app` berbalikan `()` (bukan `!`); versi selalu dari `app.package_info().version`; `manifest_target()` sebagai helper privat memakai `tauri_plugin_updater::target()` dengan fallback `std::env::consts`; fase event hanya `downloading`/`installing`, `installing` dipancarkan dari `on_download_finish`; `friendly_error` menangkap `ReleaseNotFound` secara eksplisit (§5.1). **Juga mendefinisikan** `pub struct UpdateState(pub Mutex<Option<UpdateCheckResult>>)` dan `app.manage(UpdateState::default())`, serta menulis hasilnya dari `check_app_update` (supaya cek manual ikut memperbarui "Terakhir diperiksa").
- **Batasan:**
  - `install_app_update` adalah `async fn` — **tidak boleh** dijalankan pada main thread. `install_inner` macOS memblokir dengan `rx.recv()` setelah `run_on_main_thread`; command Tauri async berjalan di worker thread, tetapi jangan menambahkan `blocking`/`spawn_blocking` yang memindahkannya kembali ke main thread.
  - `#[cfg(not(target_os = "android"))]` untuk body install; Android mengembalikan `Err("Update tidak didukung di Android")`.
  - Tidak menyentuh `DbState`.
- **Verifikasi:** `cargo check`, `cargo test --lib update_cmd` (minimal satu test untuk `friendly_error` + `manifest_target()` tidak panic dan menghasilkan `windows-*`/`linux-*`/`darwin-*`, bukan `macos-*`).

**WP-1.2 (`@Worker Coder`) — Auto-checker & state**
- **File:** `src-tauri/src/lib.rs`, `src-tauri/src/commands/update_cmd.rs`.
- **Cakupan:** `pub struct UpdateState(pub Mutex<Option<UpdateCheckResult>>)` (didefinisikan di WP-1.1); `spawn_update_auto_checker(app)` dipanggil di `setup` setelah logger; jeda awal 45 detik, ulang tiap 6 jam; lewati seluruhnya di Android; emit `update-available` hanya bila `available` (tanpa logika snooze di Rust); hasil juga ditulis ke `UpdateState` agar `get_update_state` mengembalikan data terbaru.
- **Runtime:** ikuti pola `lan_client::spawn_offline_sync_worker` (`lan_client/mod.rs:956`) — thread bernama + `tokio::runtime::Builder::new_current_thread().enable_all()` + `thread::sleep`, atau `tauri::async_runtime::spawn` + `tokio::time::sleep`. **Jangan** memanggil `tokio::time::interval` tanpa runtime → panic "no reactor running".
- **Verifikasi:** `cargo check`; `npm run tauri dev`, tunggu > 45 detik, pastikan log `UPDATE: cek otomatis` muncul tanpa panic.

**WP-1.3 (`@Worker Coder`) — Info versi LAN**
- **File:** `src-tauri/src/commands/update_cmd.rs`, `src-tauri/src/lib.rs` (registrasi), `src-tauri/src/lan_client/mod.rs` (hanya bila perlu; `ServerHealthResponse.version` sudah `pub` — tidak perlu diubah).
- **Cakupan:** `get_lan_version_info(app, state)` sesuai §5.5, memakai `test_connection` (timeout 4 detik bawaan), tidak memblokir transaksi; `Err` hanya bila lock DB gagal.
- **Registrasi:** setelah WP ini **total 6 command** di `generate_handler!` — `get_app_version`, `check_app_update`, `get_update_state`, `install_app_update`, `restart_app`, `get_lan_version_info`. Satu yang lupa didaftarkan baru gagal saat runtime ("command not found"), bukan saat `cargo check`; hitung ulang barisnya sebelum menutup WP.
- **Verifikasi:** `cargo test --lib lan_client` (regresi), `cargo test --lib` penuh.
- **ponytail:** sengaja tanpa tabel `app_update_state`. Bila nanti perlu "update seluruh toko dari layar Server", tambah `GET /api/update/status` (admin-only) + migrasi `045`; batasnya di sini.

### Fase 2 — Frontend (Frontend Designer, eksklusif, berurutan)

**WP-2.1 (`@Frontend Designer`) — Halaman `AppUpdate.jsx`**
- **File:** `src/pages/AppUpdate.jsx` (baru), `src/App.jsx` (import statis + rute `/update`), `src/utils/permissions.js`, `src/utils/pageCatalog.js`, `src/components/desktop/Sidebar.jsx`, `src/layouts/MobileLayout.jsx`, `src/styles/global.css`.
- **Cakupan:** seluruh §5.6 + §5.7, termasuk modal konfirmasi berbasis `get_offline_queue_status` dan `list_shift`. Kelas CSS baru `.update-*` mengikuti token warna yang ada (`--color-primary`, `--color-surface-border`, radius 8–12px). Target sentuh ≥ 44px di mobile. Entri `pageCatalog.js` wajib agar menu muncul di pencarian sidebar.
- **Batasan:** memakai `invoke` dari `src/utils/ipc`; tanpa `dangerouslySetInnerHTML`; tidak mengubah berkas Rust.
- **Verifikasi:** `npm run build` exit 0; cek manual viewport 360×800 dan 1280×800; cari "update" di kotak pencarian sidebar → menu muncul.

**WP-2.2 (`@Frontend Designer`, setelah WP-2.1) — Banner startup + snooze**
- **File:** `src/App.jsx` (banner + listener, berdampingan dengan `offline-banner` di baris ~411), `src/styles/global.css` (kelas `.update-banner`, termasuk posisi mobile `fixed` di atas bottom nav + safe-area), `src/utils/updateSnooze.js` (baru: `readSnooze`, `snoozeVersion`, `isSnoozed`).
- **Cakupan:** listener `listen("update-available")`, banner Detail/Later, penyaringan snooze 24 jam per versi.
- **Batasan:** **jangan** menambah banner di `src/layouts/DesktopLayout.jsx` (berkas itu tidak punya `offline-banner`).
- **Verifikasi:** `npm run build`; banner tidak muncul dua kali untuk versi sama setelah `Later`.

### Fase 3 — Verifikasi terpadu

Backend (`@Worker Coder`):
```powershell
cd C:\Users\Yudhis\Documents\CodeProject\Mikro-Kas\src-tauri
cargo check
cargo test --lib update_cmd
cargo test --lib
```
Frontend (`@Frontend Designer`):
```powershell
cd C:\Users\Yudhis\Documents\CodeProject\Mikro-Kas
npm run build
```
E2E (Orchestrator, setelah keduanya lulus):
1. Build lokal dengan kunci signing: `$env:TAURI_SIGNING_PRIVATE_KEY='<isi kunci>'; npx tauri build` → verifikasi `src-tauri/target/release/bundle/**/*.sig` ada di samping tiap paket updater, dan `latest.json` **tidak** ada di folder lokal (itu normal — `tauri-action` yang membuatnya). Isi `latest.json` diverifikasi dari rilis GitHub pada langkah 3.
2. Pasang hasil build, buka `/update`, tekan `Check for Update` → `Terbaru` bila `latest.json` di GitHub sudah ada; catat durasi.
3. Publikasikan rilis uji `v4.0.1` (bump tiga berkas, lihat WP-0.3) → workflow `verify-latest-json` hijau dengan 4 kunci; app `v4.0.0` menampilkan banner; `Update & Restart` → app kembali di `v4.0.1`; bandingkan jumlah baris `transaksi`/`produk` + `PRAGMA integrity_check` sebelum vs sesudah.
4. Mode `client_pc` ke Server versi berbeda → kartu versi LAN menampilkan `mismatch` dua versi.
5. Uji `Later`: banner hilang; mundurkan `localStorage` `until` → banner muncul lagi.
6. Uji `latest.json` 404 (repo uji tanpa rilis): badge `Gagal memeriksa` dengan pesan "Belum ada rilis update…", **bukan** "tidak ada internet".

### Risiko & Hal yang Harus Dikonfirmasi Pengguna

| Risiko | Dampak | Mitigasi |
| --- | --- | --- |
| Secret `TAURI_SIGNING_PRIVATE_KEY` belum di-set di repo | Rilis gagal **keras setelah bundling selesai** (`sign_updaters()`: "A public key has been found, but no private key…"), jadi seluruh build terbuang; update tetap tidak jalan | WP-0.2 butir 5 gagal **sebelum** build dengan pesan jelas; kunci dibuat sekali dengan `npx tauri signer generate` dan disimpan di secret, bukan di repo |
| Kunci privat hilang | Update terpasang **tidak bisa** menerima update bertanda tangan baru (pubkey tertanam di binary) | Simpan kunci privat + password di tempat aman permanen; kunci `DB485A3C8C8E6F7F` di `tauri.conf.json` tidak boleh diganti sembarangan |
| Rilis `main` sudah publik di GitHub | `/releases/latest` **sedang** menunjuk rilis salah (bukan teoretis) | Pengguna menghapus rilis/tag `main` secara manual (aksi publik tak dapat dibatalkan); WP-0.2 butir 3 mencegah terulang |
| Windows: install mematikan proses | Frontend bisa salah menampilkan error | Kontrak UI: putus IPC setelah fase `installing` = sukses |
| macOS: `install_inner` memblokir di main thread (`rx.recv()`) | Deadlock bila command dipanggil di main thread | `install_app_update` tetap `async` di worker thread; jangan pindahkan ke `spawn_blocking`/main thread. Belum diuji di mesin macOS |
| Belum diuji di macOS/AppImage nyata | Perilaku restart tidak terverifikasi | Catat sebagai batasan rilis; uji manual bila ada mesin |
| Job matrix `cancelled`/`skipped` (terbukti di `v4.0.0`: `macos-13` cancelled) | Rilis terbit tanpa paket satu platform → `latest.json` kekurangan kunci, update mati untuk pengguna OS itu | `max-parallel: 1` + job `verify-latest-json` wajib 4 kunci, gagal keras bila hilang |
| `build_platform()` vs kunci manifest (`macos-*` vs `darwin-*`) | Halaman menampilkan platform yang tidak cocok dengan `latest.json` → QA salah lapor drift | Pakai `tauri_plugin_updater::target()`; fallback `std::env::consts` hanya bila `None` |

---

## 8. Prosedur Rilis (wajib, sebelum tag)

Rilis yang tidak mengikuti urutan ini akan ditolak oleh penjaga WP-0.2 atau menghasilkan update yang tidak pernah terdeteksi.

1. **Bump versi di tiga berkas** — nilainya harus identik:
   - `src-tauri/tauri.conf.json` → `"version"` (sumber yang dibaca updater),
   - `src-tauri/Cargo.toml` → `version` (dipakai `CARGO_PKG_VERSION` / `GET /api/health`),
   - `package.json` → `"version"`.
2. **Perbarui** `CHANGELOG.md` (bagian versi baru) dan isi catatan rilis di `release.yml` bila perlu.
3. **Verifikasi lokal:** `cd src-tauri; cargo check; cargo test --lib` dan `npm run build`.
4. **Commit**, lalu `git tag vX.Y.Z` dan `git push origin vX.Y.Z`. Tag harus berawalan `v` dan sama dengan versi di ketiga berkas.
5. **Setelah workflow selesai:** buka `releases/latest/download/latest.json` dan pastikan `version` = tag dan `platforms` memuat keempat target.

### Perintah Verifikasi Dokumen
Dokumen ini siap direview bila: setiap WP menyebut file konkret, tidak ada dua WP **berbeda peran** yang menyentuh file yang sama (WP-2.1 → WP-2.2 satu peran, berurutan), dan §7 Acceptance Criteria dapat diuji tanpa menebak.

---

## 9. Pemetaan Temuan Review Putaran 1 → Perbaikan

| Temuan | Tingkat | Perbaikan di dokumen ini |
| --- | --- | --- |
| B-1 `restart_app(app) -> !` gagal kompilasi | Blocker | §5.1 tabel command: balikan `()`; WP-1.1 menyebut `()` eksplisit. `app.restart()` tetap dipanggil (bertipe `!`). |
| B-2 dua sumber versi | Blocker | §5.3 baru; `get_app_version`/`current_version` = `app.package_info().version`; WP-0.2 butir 1 menjaga **tiga** berkas; WP-0.3 (prosedur bump) + §8 ditambahkan; AC #11. |
| B-3 lokasi banner salah | Blocker | §5.8 dan WP-2.2: banner di `src/App.jsx:411`, `DesktopLayout.jsx` dilarang; `App.jsx` masuk daftar file WP-2.2. |
| W-1 404 = `ReleaseNotFound` | Warning | §5.1 tabel `friendly_error` memetakan varian plugin; §6 dan E2E langkah 6 menguji kasus ini. |
| W-2 `build_platform()` tidak ada | Warning | §5.1 mendefinisikannya sebagai helper privat, bukan command. **Revisi #2:** diganti `manifest_target()` (`tauri_plugin_updater::target()`), lihat R2-W2. |
| W-3 tidak ada pembaca `UpdateState` | Warning | Command `get_update_state()` di §5.1 + WP-1.1; halaman memakainya untuk "Terakhir diperiksa". |
| W-4 `tokio::time::interval` tanpa runtime | Warning | §5.2 + WP-1.2: pola `spawn_offline_sync_worker` (thread + `new_current_thread().enable_all()`) atau `tauri::async_runtime::spawn`. |
| W-5 deadlock macOS di main thread | Warning | §5.1 batasan `install_app_update` async di worker thread; tabel risiko menjelaskan sebab (`rx.recv()`). |
| W-6 penjaga secret tidak portabel | Warning | WP-0.2 butir 5: `shell: bash` eksplisit + contoh YAML. |
| W-7 `latest.json` saling menimpa | Warning | WP-0.2 butir 6: `max-parallel: 1` **plus** verifikasi wajib 4 platform (Revisi #2, lihat R2-W4). |
| W-8 timeout health 5 detik | Warning | §5.5: 4 detik (`HEALTH_TIMEOUT`), tanpa konstanta baru; WP-1.3 idem. |
| W-9 `pageCatalog.js` hilang | Warning | §5.6 + WP-2.1 menambahkan entri `"/update"`; AC #3 menguji pencarian sidebar. |
| W-10 aturan pemisahan dilanggar sendiri | Warning | Pembuka `## Detailed Implementation Plan` dan §Perintah Verifikasi Dokumen diubah: "tidak ada dua WP **berbeda peran**"; WP-2.1 → WP-2.2 satu peran, berurutan. |
| W-11 verifikasi WP-0.1 lemah | Warning | WP-0.1: `npx tauri build --no-bundle --debug` + `cargo check`; bukti `.sig` dipindah ke Fase 3. |
| N-1 kalimat snooze kontradiktif | Catatan | §5.2 butir 5: Rust hanya cek `available`; snooze 100% frontend. |
| N-2 `SYNCING` dihitung `pending_count` | Catatan | §5.7 catatan uji eksplisit. |
| N-3 registrasi command | Catatan | WP-1.1 menyebut `generate_handler!` (5 command) + `mod.rs`; **diperbarui Revisi #2** — total **6** setelah `get_lan_version_info` (WP-1.3). |
| N-6 Android vs `client_mobile` | Catatan | §5.6 dua sub-butir terpisah; §6 dua baris tabel. |
| AC #4/#6 terlalu kabur | Catatan | AC #4 menjelaskan apa yang diukur; AC #6 menyebut `COUNT(*) transaksi`/`produk` + `PRAGMA integrity_check`. |
| R2-N1 sitasi baris | Catatan | §5.7: `lan_client/sync.rs:93-96`; §5.2/WP-1.2: `lan_client/mod.rs:956`. **Dikonfirmasi Revisi #3** — badan dokumen benar-benar diperbarui, bukan hanya tabel ini (R3-N1). |
| R2-N2 `AppVersionInfo` tak terdefinisi | Catatan | §5.1 mendefinisikan struct dua field (`version`, `platform`). |
| R2-N3 `/sistem` tak tercapai | Catatan | §5.6 menyebut `RoleGuard` (`App.jsx:135-139`) sebagai penjaga efektif; rute tetap lewat `permissions.js`. |
| R2-N4 progres `total = None` | Catatan | §5.1 + §5.6 butir 4 + §6: `<progress>` indeterminate; event `installing` penutup dari `on_download_finish`. |
| R2-N5 `SERVER_VERSION` vs versi updater | Catatan | §5.3 dipertahankan utuh. |

## 10. Pemetaan Temuan Review Putaran 2 → Perbaikan

| Temuan | Tingkat | Perbaikan di dokumen ini |
| --- | --- | --- |
| **R2-B1** `tauri build` tidak menulis `latest.json` | Blocker | AC #1 dipecah: `.sig` lokal (AC #1), `latest.json` dari GitHub (AC #2). Fase 3 langkah 1 memverifikasi `*.sig` dan menyatakan `latest.json` **tidak** ada di folder lokal itu normal; manifest diverifikasi di langkah 3 lewat `verify-latest-json`. |
| **R2-B2** penjaga versi memakai `github.ref_name`, dispatch memakai `inputs.tag` | Blocker | WP-0.2 butir 1: satu langkah `id: release_tag` (bash) menghasilkan `TAG` = `inputs.tag || github.ref_name`, divalidasi `v*`. Butir 2/3/4 memakai `steps.release_tag.outputs.tag`; `github.ref_name` tidak dipakai lagi. `workflow_dispatch` wajib menyertakan `tag`. |
| **R2-W1** `on_download_finish` sebelum `verify_signature` | Warning | Fase event tinggal `downloading`/`installing`; `installing` dipancarkan **di dalam** `on_download_finish` (`updater.rs:710` sebelum `:712`). `verifying` dihapus dari struct, diagram, dan §5.1. |
| **R2-W2** `macos-*` vs `darwin-*` | Warning | `build_platform()` diganti `manifest_target()` = `tauri_plugin_updater::target()` (`updater.rs:1316`, menghasilkan `darwin`), fallback `std::env::consts`. Dipakai `get_app_version` + test WP-1.1. |
| **R2-W3** Android disembunyikan vs read-only | Warning | §2, diagram, §5.6, §6: **read-only** — `Check for Update` dapat ditekan tetapi berakhir `Gagal memeriksa` ("Update tidak didukung di Android"), `Update & Restart`/`Later` disabled + `InfoNote`. `client_mobile` tetap tanpa rute. |
| **R2-W4** verifikasi 4 kunci opsional | Warning | AC #2 + WP-0.2 butir 5/7: `verify-latest-json` **wajib**, job `if: ${{ always() }}` + langkah "Pastikan build tidak gagal" (Revisi #3, dikoreksi R3-N4) — verifikasi tetap jalan saat leg matrix `cancelled`, kegagalan build asli dilaporkan sebagai penyebab build; `max-parallel: 1` jadi pengaman tambahan, bukan pengganti. Bukti `v4.0.0` `macos-13` cancelled masuk tabel risiko. |
| **R2-W5** jumlah command 5 vs 6 | Warning | WP-1.3 menyebut **6 command**; baris N-3 diperbarui. |
| Temuan positif: gagal keras tanpa kunci signing | — | Tabel risiko: mode gagal = hard fail **setelah** bundling; WP-0.2 langkah gagal-cepat mencegah build terbuang. |

**Status akhir: GO.** Putaran #2 tetap revisi resmi terakhir (batas 2 putaran kanal). Koreksi R3 di §11 bersifat redaksional/faktual — tidak mengubah desain, kontrak, atau acceptance criteria selain AC #3 yang dirumuskan ulang agar menguji penjaga yang benar-benar berlaku.

## 11. Pemetaan Temuan Review Putaran 3 → Perbaikan (koreksi editorial, desain tidak berubah)

| Temuan | Tingkat | Perbaikan di dokumen ini |
| --- | --- | --- |
| **R3-N1** sitasi baris basi di badan dokumen | Catatan | §5.2 Runtime dan WP-1.2 Runtime: nomor baris `spawn_offline_sync_worker` dikoreksi ke **`mod.rs:956`**. §5.7 catatan uji: rentang filter status dikoreksi ke **`sync.rs:93-96`**. Baris §9 (R2-N1) diperbarui agar tidak lagi mengklaim perbaikan yang belum ada. |
| **R3-N2** AC #3 menyebut `/sistem` | Catatan | AC #3 kini menguji penjaga **efektif**: `RoleGuard` (`App.jsx:135-139`, → `/` atau `/transaksi`) + `permissions.js` (peran ≠ `admin` ditolak). `/sistem` tidak lagi disebut sebagai tujuan; konsisten dengan §5.6 dan R2-N3. |
| **R3-N3** butir 2 WP-0.2 tanpa `shell: bash` | Catatan | WP-0.2 butir 2 menyebut `shell: bash` eksplisit + alasan (runner `windows-latest` default PowerShell) + saran baca JSON/TOML lewat `node -p`/`python`. |
| **R3-N4** syarat job verifikasi bisa menyamarkan penyebab build gagal | Catatan | Ditanggapi dengan `if: ${{ always() }}` + langkah pertama "Pastikan build tidak gagal" (`BUILD_RESULT`) yang menyebut build sebagai penyebab lebih dulu. Syarat hasil `success` sempat dipakai lalu **dibatalkan**: satu leg matrix `cancelled` membuat agregat `build-and-release` = `cancelled` (terbukti run `v4.0.0` 31237595618), jadi syarat itu mematikan verifikasi tepat pada kasus leg `cancelled` yang wajib ditangkap R2-W4. |
