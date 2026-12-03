# EGM Goldfish Review — Auto Update & Sync Update MikroKas

- **Mode:** `egm-review` (review netral fresh-eyes, pra-implementasi; bukan drift check)
- **Dokumen direview:** `docs/designs/app-auto-update-design.md` (Draft v1)
- **Repositori:** `C:\Users\Yudhis\Documents\CodeProject\Mikro-Kas` (branch basis `main`, HEAD `2d2a7b5`)
- **Tanggal:** 3 Desember 2026
- **Reviewer:** Goldfish Reviewer (tanpa konteks sesi brainstorm)

## Keputusan: **NO-GO (Revisi Wajib)**

Desainnya sehat secara arah: diagnosis masalah (a) benar seluruhnya, keputusan arsitektur 1–4 masuk akal, dan matriks install per OS akurat terhadap kode plugin. Yang menghalangi implementasi adalah **1 blocker kompilasi pasti** (`restart_app(app) -> !` tidak bisa dipakai sebagai command Tauri), **1 blocker konsistensi sumber versi** (updater membaca `tauri.conf.json`, desain membaca `CARGO_PKG_VERSION`), dan **1 blocker lokasi file** (banner tidak ada di `DesktopLayout.jsx`).

---

## 1. Verifikasi Klaim di Bagian 1 (Masalah)

| Klaim dokumen | Bukti aktual | Status |
| --- | --- | --- |
| `tauri-plugin-updater` sudah terpasang | `src-tauri/Cargo.toml:24`; `Cargo.lock` → `tauri-plugin-updater 2.10.1` | ✅ Benar |
| Sudah diregistrasi di `lib.rs` | `src-tauri/src/lib.rs:25` `.plugin(tauri_plugin_updater::Builder::new().build())` | ✅ Benar |
| `tauri.conf.json` punya `endpoints` + `pubkey` | `tauri.conf.json:38-46` | ✅ Benar |
| `latest.json` → HTTP 404 | `GET https://github.com/Yudhistira-Official/Mikro-Kas/releases/latest/download/latest.json` → **404**, redirect ke `/releases/download/main/latest.json` | ✅ Benar |
| Asset `v4.0.0` (7 file) tanpa `latest.json`/`*.sig` | GitHub API: `mikrokas_4.0.0_x64-setup.exe`, `..._x64_en-US.msi`, `..._amd64.AppImage`, `..._amd64.deb`, `...-1.x86_64.rpm`, `..._aarch64.dmg`, `mikrokas_aarch64.app.tar.gz` | ✅ Benar |
| `bundle.createUpdaterArtifacts` tidak ada | `tauri.conf.json:26-36` — hanya `active`, `targets`, `icon` | ✅ Benar |
| Ada rilis bertag `main` dari `workflow_dispatch` | API: `v4.0.0` (03:40Z) dan `main` (04:24Z), asset identik | ✅ Benar |
| `releaseBody` hardcoded `v4.0.0` | `.github/workflows/release.yml:74` | ✅ Benar |
| `plugins.updater.dialog` field tidak ada di plugin v2 | `tauri-plugin-updater-2.10.1/src/config.rs:91-143` — `Config` hanya `dangerous_*`, `endpoints`, `pubkey`, `windows`; tidak ada `deny_unknown_fields` → `dialog` diabaikan senyap | ✅ Benar |
| `pubkey` valid minisign `DB485A3C8C8E6F7F` | Decode base64 `tauri.conf.json:42` → `untrusted comment: minisign public key: DB485A3C8C8E6F7F` + 56-byte key | ✅ Benar |

Catatan tambahan yang memperkuat diagnosis: karena rilis `main` dipublikasi **setelah** `v4.0.0`, `releases/latest` saat ini menunjuk ke rilis `main` — jadi risiko di tabel §Risiko ("`/releases/latest` bisa menunjuk rilis salah") bukan teoretis, sudah terjadi.

---

## 2. Blocker Wajib Diselesaikan

### [B-1] `restart_app(app) -> !` tidak lolos `#[tauri::command]`

**Lokasi:** §5.1 tabel command baris `restart_app(app) -> !`; WP-1.1.

`#[tauri::command]` membangkitkan `let result = $path(...); let kind = (&result).blocking_kind();` (`tauri-macros-2.6.3/src/command/wrapper.rs:419-424`), dan `blocking_kind` disediakan oleh `impl<T: IpcResponse> ResponseKind for &T` (`tauri-2.11.5/src/ipc/command.rs:209`) dengan `impl<T: Serialize> IpcResponse for T` (baris 181). Tipe `!` tidak memenuhi keduanya.

Repro dengan bentuk trait identik (rustc 1.100.1):

```
error[E0599]: the method `blocking_kind` exists for reference `&!`, but its trait bounds were not satisfied
```

Dengan `-> ()`, `app.restart()` tetap boleh dipanggil karena bertipe `!` (`tauri-2.11.5/src/app.rs:588`), sehingga fungsi tetap divergen secara perilaku.

**Fix:** deklarasikan `restart_app(app: AppHandle)` dengan balikan `()` (atau `Result<(), String>`), bukan `!`. Perbaiki juga tabel §5.1 dan WP-1.1 agar Worker tidak menyalin tanda tangan yang gagal kompilasi.

### [B-2] Dua sumber versi berbeda: updater pakai `tauri.conf.json`, desain pakai `CARGO_PKG_VERSION`

**Lokasi:** §5.1 (`get_app_version` dan `current_version` = `env!("CARGO_PKG_VERSION")`), §5.3, WP-0.2 butir 1, WP-1.1.

Fakta:
- Plugin membandingkan `app.package_info().version` (`tauri-plugin-updater-2.10.1/src/updater.rs:171`), dan `package_info().version` berasal dari `config.version` di `tauri.conf.json` bila ada (`tauri-codegen/src/context.rs:273-282`), bukan dari `Cargo.toml`.
- Server LAN juga melaporkan `SERVER_VERSION = env!("CARGO_PKG_VERSION")` (`src-tauri/src/lan_server/auth.rs:13`), dipakai `GET /api/health` (`lan_server/routes.rs:77`).
- Saat ini ketiganya `4.0.0`, jadi tidak terlihat — tetapi WP-0.2 hanya menjaga **tag vs `tauri.conf.json`**, padahal §1 butir 3 menyebut "tauri.conf.json / package.json / Cargo.toml".

Akibat bila `tauri.conf.json` dinaikkan tanpa `Cargo.toml`: halaman `/update` menampilkan "Versi terpasang" yang salah, dan kartu LAN bisa melaporkan `match` padahal binary berbeda — tepat kelas bug yang fitur ini dimaksudkan untuk mencegah.

**Fix:**
1. `get_app_version` mengembalikan `app.package_info().version.to_string()` (satu sumber kebenaran), bukan `env!("CARGO_PKG_VERSION")`.
2. Langkah penjaga WP-0.2 membandingkan `github.ref_name` dengan **tiga** berkas: `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml`, `package.json`; pesan gagal menyebut berkas mana yang menyimpang.
3. Tambahkan WP eksplisit "bump versi di 3 berkas" sebelum tag — sekarang tidak ada WP yang memilikinya, padahal Acceptance Criteria #2 mensyaratkan rilis baru.

### [B-3] Banner startup bukan di `DesktopLayout.jsx`

**Lokasi:** §5.7 dan WP-2.2 ("`DesktopLayout.jsx` sudah menjadi tempat banner `offline-banner`").

Aktual: `offline-banner` dirender di **`src/App.jsx:411`** (`{clientPcOfflineMode && mode === "client_pc" && (<div className="offline-banner" ...>)}`). `src/layouts/DesktopLayout.jsx` tidak memuat `offline-banner` sama sekali; isinya `lan-status-bar` (baris 146-175) dan `listen("lan-sync-status")` (baris 58).

Worker/Designer yang mengikuti dokumen akan menambah banner di tempat yang tidak punya pola/penempatan yang dirujuk, atau membuat banner kedua dengan gaya berbeda.

**Fix:** tentukan satu lokasi dan tulis eksplisit di WP-2.2:
- Opsi A (paling murah): listener `update-available` + banner di `App.jsx`, berdampingan dengan `offline-banner`; tambahkan `src/App.jsx` ke daftar file WP-2.2.
- Opsi B: banner di `DesktopLayout.jsx` memakai gaya `lan-status-bar` yang sudah ada, dan perbaiki kalimat §5.7 agar tidak mengklaim `offline-banner` ada di sana.

---

## 3. Warning (perlu diperbaiki, tidak menghalangi arah desain)

### [W-1] Validasi kontrak plugin: akurat dan bisa dipakai

Positif yang terverifikasi (jangan diubah):
- `Install` di Windows benar-benar `ShellExecuteW` + `std::process::exit(0)` (`updater.rs:857-865`); NSIS passive → `/P /R` (`config.rs:38-50`); MSI → `/i` + `/passive` + `/promptrestart` + `AUTOLAUNCHAPP=True`.
- `#[cfg(mobile)] install_inner` **no-op `Ok(())`** (`updater.rs:732-735`) → klaim §2 dan §5.1 benar.
- Linux `.deb`/`.rpm` memang lewat `pkexec` → zenity/kdialog → `sudo` (`updater.rs:1112-1141`) → klaim §5.3 "butuh izin administrator" benar.
- 404 tidak menghasilkan `Err` bertipe jaringan khusus: plugin mencatat `error!` lalu berakhir di `Error::ReleaseNotFound` (`updater.rs:481-527`). Jadi pemetaan "404 → pesan 'belum ada rilis update'" harus menangkap `ReleaseNotFound`, bukan `Reqwest`. Tulis ini di `friendly_error` (WP-1.1).

### [W-2] `build_platform()` tidak ada di mana pun

§5.1 menyebut `get_app_version()` "plus `build_platform()`". Grep seluruh `src/**` dan `src-tauri/src/**`: tidak ada simbol itu. Ini helper baru yang harus didefinisikan (mis. `format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)`); sebutkan di WP-1.1 agar tidak jadi nama command tebakan. Ingat aturan dokumen sendiri di §5.6: "jangan mengarang nama command".

### [W-3] Tidak ada command untuk membaca `UpdateState`

§5.2 butir 4 menyimpan hasil check di `Mutex<Option<UpdateCheckResult>>` supaya halaman bisa menampilkan "Terakhir diperiksa" tanpa request ulang, tetapi §5.1 hanya mendaftar 4 command dan tidak ada pembaca state itu. Frontend tidak punya cara mengambilnya (event `update-available` hanya membawa `{version, body, date}`).

**Fix:** tambahkan `get_update_state() -> Option<UpdateCheckResult>` (murni baca state, tanpa jaringan) ke §5.1 + WP-1.1.

### [W-4] `spawn_update_auto_checker` tidak punya runtime Tokio global

WP-1.2 menyebut `tokio::time::interval`, padahal crate ini tidak menjalankan runtime global; pola yang ada di repo adalah thread khusus + `Builder::new_current_thread().enable_all()` (`src-tauri/src/lan_client/mod.rs:956-970`). Tanpa catatan ini Worker akan memanggil `tokio::time::interval` di luar runtime dan panic ("no reactor running").

**Fix:** tulis di WP-1.2: ikuti pola `spawn_offline_sync_worker` (thread bernama + runtime sendiri), atau `tauri::async_runtime::spawn` bila memang ingin memakai runtime Tauri.

### [W-5] `install_app_update` berisiko deadlock di macOS bila dieksekusi di main thread

`install_inner` macOS memanggil `run_on_main_thread` lalu **memblokir** dengan `rx.recv()` (`updater.rs:1288-1297`). Bila command dieksekusi pada main thread, hasilnya deadlock sampai proses dibunuh. Command async Tauri biasanya berjalan di worker thread, tetapi ini bukan jaminan yang tertulis.

**Fix:** tambahkan batasan eksplisit di §5.1 ("command async, tidak boleh `blocking` di main thread") dan catat sebagai risiko macOS yang belum diuji (sudah ada di tabel risiko, tapi tanpa sebab teknis).

### [W-6] Penjaga secret di WP-0.2 tidak portabel ke runner Windows

Butir 4 memakai `if [ -z "$TAURI_SIGNING_PRIVATE_KEY" ]; then exit 1; fi`. Pada `windows-latest`, shell default `run:` adalah PowerShell → sintaks ini gagal parse, bukan gagal cepat dengan pesan yang dimaksud.

**Fix:** set `shell: bash` pada langkah tersebut, atau tulis dua varian (bash + pwsh). Sertakan juga catatan verifikasi: pastikan `createUpdaterArtifacts: true` tanpa kunci signing benar-benar menggagalkan build (perilaku bundler bergantung versi; belum bisa saya buktikan tanpa menjalankan `tauri build`).

### [W-7] `latest.json` ditulis oleh 4 job matrix secara paralel

`tauri-action` menggabungkan entri `platforms` dengan cara membaca asset `latest.json` yang sudah ada, menambahkan platform job ini, lalu mengunggah ulang (`tauri-action/v0/src/upload-version-json.ts`). Tidak ada penguncian antrejob → dua job yang selesai hampir bersamaan bisa saling menimpa dan menghilangkan satu platform. Acceptance Criteria #2 ("field `platforms`") bisa lulus sebagian.

**Fix:** set `strategy.max-parallel: 1` (paling murah, build tetap benar) **atau** tambahkan langkah verifikasi pasca-rilis: `latest.json` harus memuat `windows-x86_64`, `linux-x86_64`, `darwin-x86_64`, `darwin-aarch64`.

### [W-8] Timeout health 4 detik, bukan 5 detik

§5.4 menulis "timeout 5 detik"; aktual `HEALTH_TIMEOUT = Duration::from_secs(4)` (`src-tauri/src/lan_client/mod.rs:22`) dan `test_connection` memakainya (baris 210). Salah angka kecil, tapi dokumen ini dipakai sebagai kontrak — samakan jadi 4 detik (tanpa menambah konstanta baru).

### [W-9] `src/utils/pageCatalog.js` tidak masuk daftar file WP-2.1

Sidebar mencari menu lewat `pageSearchText`/`pageSnippet` dari `src/utils/pageCatalog.js` (`Sidebar.jsx:10`). Tanpa entri `"/update"` di katalog itu, menu Update Aplikasi tidak akan muncul pada pencarian sidebar meski ada di `menuSections`.

**Fix:** tambahkan `src/utils/pageCatalog.js` ke WP-2.1 (`title: "Update Aplikasi"`, deskripsi singkat) — satu entri, bukan halaman katalog baru.

### [W-10] Aturan pemisahan file dilanggar dokumen sendiri

Dokumen menutup dengan "siap direview bila … tidak ada dua WP menyentuh file yang sama". Faktanya:
- `src/styles/global.css` ada di WP-2.1 **dan** WP-2.2.
- `src/layouts/MobileLayout.jsx` ada di WP-2.1 **dan** WP-2.2.
- Setelah B-3 diperbaiki, `src/App.jsx` akan ikut di dua WP.

Karena semuanya milik `@Frontend Designer`, tidak ada konflik peran — tetapi kalimat penutup itu jadi tidak benar dan akan gagal gate dokumen sendiri. Ubah menjadi: "tidak ada dua WP **berbeda peran** yang menyentuh file yang sama", dan sebut eksplisit bahwa WP-2.1 → WP-2.2 dijalankan berurutan oleh peran yang sama.

### [W-11] Klaim verifikasi WP-0.1 lemah

WP-0.1 menulis verifikasi cukup `npx tauri info`. Perintah itu tidak menyentuh bundler, jadi tidak membuktikan `createUpdaterArtifacts` menghasilkan artefak. Syarat minimum yang murah dan nyata: `npx tauri build --no-bundle --debug` (cepat, tanpa installer) lalu `cargo check`. Bukti artefak + `.sig` baru muncul pada `npx tauri build` penuh — pindahkan itu ke Fase 3 (sudah ada), dan jangan mengklaim WP-0.1 "terverifikasi" hanya dari `tauri info`.

---

## 4. Catatan (non-blocking)

- **[N-1]** §5.2 butir 5 menulis emit "hanya bila `available == true` **dan** versi tersebut belum di-snooze (snooze disimpan di frontend…)". Dua klausa itu saling bertentangan dalam satu kalimat. Yang benar: Rust hanya memeriksa `available`; penyaringan snooze 100% di frontend. Rapikan kalimatnya agar Worker tidak mencoba membaca `localStorage` dari Rust.
- **[N-2]** Status `SYNCING` ikut dihitung di `pending_count` (`lan_client/sync.rs:91-94`), jadi pesan "Ada N transaksi belum tersinkron" bisa muncul walau tidak ada transaksi yang benar-benar menunggu (hanya sisa proses). Tidak salah, tapi sebutkan agar tidak dilaporkan sebagai bug saat uji.
- **[N-3]** 4 command baru harus didaftarkan di `tauri::generate_handler!` (`lib.rs:81+`) dan modulnya di `src-tauri/src/commands/mod.rs` (pola: `pub mod update_cmd;`). WP-1.1 sudah menyebut `mod.rs` — cukup dipastikan tidak terlewat saat implementasi.
- **[N-4]** §5.5 memakai `StatusBadge` tone `success|warning|danger|neutral`; keempat tone itu ada di `PageKit.jsx:234-249`. `PageShell`, `DataPanel`, `InfoNote` juga ada. Klaim komponen valid.
- **[N-5]** `src/utils/ipc` (`invoke` ber-audit) memang jalur yang dipakai halaman lain (`DatabaseMaintenance.jsx:2`) — klaim §5.5/WP-2.1 benar.
- **[N-6]** Rute `/update` masuk cabang desktop (`App.jsx:436+`). Di `client_mobile`, tree rute berbeda dan hanya punya `/`; jadi di HP `client_mobile` halaman memang tidak dapat diakses sama sekali — konsisten dengan §2 ("halaman disembunyikan di Android"), tapi kalimat §5.5 "halaman tetap ada tetapi kartu aksi menampilkan InfoNote" hanya berlaku untuk Android mode standalone (yang memakai `MobileLayout` sebagai `AppLayout`). Sebutkan pembedaan ini sekali agar tidak dianggap bug.
- **[N-7]** Risiko "hapus rilis/tag `main`" adalah tindakan publik tak-bisa-dibatalkan. Dokumen sudah benar menandainya sebagai tindakan manual pengguna; saya tidak melakukannya dan tidak menyarankan otomatisasi.
- **[N-8]** Repo tidak memakai lockfile-sensitif di sisi Rust untuk fitur ini; tidak ada dependency baru yang dibutuhkan. `@tauri-apps/plugin-updater` memang belum ada (`node_modules` dicek) sehingga Keputusan 1 (Rust command) hemat satu paket — pilihan tepat.

---

## 5. Validitas 4 Keputusan Arsitektur

| Keputusan | Penilaian | Alasan berbasis kode |
| --- | --- | --- |
| 1. Rust command > JS plugin | **Setuju** | `tauri-plugin-updater` sudah di `Cargo.toml:24`; `capabilities/default.json` tidak memuat `updater:default`, jadi jalur JS butuh izin webview baru. Event progres memang sudah jadi pola repo (`lan-sync-status`). |
| 2. Check ulang saat install (tanpa simpan `Update`) | **Setuju** | `Update` menyimpan `Arc<dyn Fn>` + `HeaderMap` (`updater.rs:130-135`, `602-650`); menyimpannya di managed state menambah syarat `Send + Sync` yang tidak dijanjikan kontrak publik. Mengulang `check()` menghapus seluruh kelas bug itu. |
| 3. Bandingkan versi via `GET /api/health` | **Setuju (sementara)** | `/api/health` benar sudah mengembalikan `version` (`routes.rs:72-80`) dan `test_connection` sudah mem-parse `version` (`lan_client/mod.rs:200-219`). Tanpa migrasi baru. `upgrade path` ke tabel `045` sudah dicatat dengan benar. |
| 4. Snooze 24 jam per versi di `localStorage` | **Setuju** | Tidak butuh tabel; `localStorage` sudah dipakai untuk preferensi UI lain. Kunci `mikrokas.update.snooze` belum dipakai di kode mana pun (dicek) → tidak ada tabrakan. |

Catatan: pada Keputusan 3, karena `SERVER_VERSION` memakai `CARGO_PKG_VERSION` sementara updater memakai `tauri.conf.json` (lihat **B-2**), perbandingan versi LAN baru benar setelah sumber versi disatukan.

---

## 6. Kelayakan `Detailed Implementation Plan`

| Aspek | Hasil |
| --- | --- |
| Setiap WP menyebut file konkret | **Sebagian** — `src/utils/pageCatalog.js` hilang (W-9); lokasi banner salah (B-3). |
| Pemisahan peran `src-tauri/**` (Worker) vs `src/**` (Frontend) | **Bersih** — tidak ada WP yang menyeberang peran. |
| Tidak ada dua WP menyentuh file sama | **Dilanggar** oleh `global.css` dan `MobileLayout.jsx` (W-10), tetapi keduanya satu peran sehingga tidak berisiko konflik kerja. |
| Prasyarat mutlak di Fase 0 | **Tepat** — tanpa artefak updater + `latest.json`, semua WP lain tidak bisa diuji end-to-end. |
| Verifikasi per WP dapat dijalankan | **Ya**, dengan koreksi WP-0.1 (W-11) dan WP-0.2 (W-6). |
| Acceptance Criteria dapat diuji tanpa menebak | **Hampir** — AC #4 ("≤10 detik") dan AC #6 ("data SQLite utuh") perlu kriteria konkret: sebutkan tabel/berkas yang dibandingkan (mis. jumlah baris `transaksi` sebelum/sesudah). |

### Urutan kerja yang disarankan (setelah revisi)
1. **WP-0.1 + WP-0.2** (Worker) — tanpa ini, tidak ada yang bisa diuji.
2. **(manual, pengguna)** buat kunci signing, set `TAURI_SIGNING_PRIVATE_KEY` + password, hapus rilis/tag `main`.
3. **WP-1.1 + WP-1.2 + WP-1.3** (Worker) — dengan `restart_app -> ()`, `get_update_state`, pola thread untuk auto-checker.
4. **WP-2.1 → WP-2.2** (Frontend Designer, berurutan).
5. **Fase 3** (Orchestrator) — build penuh, rilis uji `v4.0.1`, uji banner → install → versi baru.

---

## 7. Hasil Verifikasi yang Saya Jalankan

| Perintah | Hasil |
| --- | --- |
| `cargo test --lib` (baseline sebelum perubahan) | **66 lulus, 0 gagal** (3.3 s) — AC #10 bagian Rust sudah hijau hari ini |
| `npm run build` (baseline) | **Sukses**, hanya peringatan chunk > 500 kB |
| Repro trait `IpcResponse`/`ResponseKind` dengan `-> !` (rustc 1.100.1) | **E0599 gagal** — dasar B-1 |
| `GET .../releases/latest/download/latest.json` | **404**, redirect ke rilis `main` |
| GitHub API `/releases` | 7 asset `v4.0.0`, tanpa `latest.json`/`.sig`; rilis `main` dipublikasi setelah `v4.0.0` |

Tidak ada kode sumber (`src/**`, `src-tauri/**`), workflow, maupun dokumen lain yang diubah. Satu-satunya file yang saya tulis adalah laporan ini.

---

## 8. Yang Tidak Bisa Saya Pastikan

- Perilaku `tauri build` saat `createUpdaterArtifacts: true` tetapi `TAURI_SIGNING_PRIVATE_KEY` kosong: apakah build gagal keras, atau lolos tanpa `latest.json`. String yang tertanam di bundler hanya menyiratkan dua kemungkinan itu; saya tidak menjalankan `tauri build` karena itu menghasilkan installer nyata dan butuh kunci signing. Langkah gagal-cepat di WP-0.2 tetap perlu sebagai jaring pengaman.
- Perilaku install nyata di Windows (NSIS/MSI), Linux AppImage/.deb, dan macOS — butuh mesin dan rilis bertanda tangan. Desain sudah mencatat ini sebagai batasan (risiko "belum diuji di macOS/AppImage nyata").
- Apakah secret `TAURI_SIGNING_PRIVATE_KEY` sudah ada di repo GitHub. Hanya bisa dicek pemilik repo; jika belum ada, Fase 0 tidak akan pernah menghasilkan `latest.json`.
