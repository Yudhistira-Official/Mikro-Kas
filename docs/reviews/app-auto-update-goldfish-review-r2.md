# EGM Goldfish Review Putaran #2 — Auto Update & Sync Update MikroKas

- **Mode:** `egm-review` (review netral fresh-eyes, pra-implementasi; bukan drift check)
- **Dokumen direview:** `docs/designs/app-auto-update-design.md` (Revisi Putaran #1, 515 baris, 3 Des 2026 13:05)
- **Pembanding:** `docs/reviews/app-auto-update-goldfish-review.md` (Putaran #1)
- **Repositori:** `C:\Users\Yudhis\Documents\CodeProject\Mikro-Kas` (branch `main`, HEAD `2d2a7b5`)
- **Tanggal:** 3 Desember 2026
- **Reviewer:** Goldfish Reviewer (tanpa konteks sesi revisi)

## Keputusan: **NO-GO (revisi terbatas: 2 blocker, perbaikan kecil)**

Revisi Putaran #1 menutup **seluruh 3 blocker dan 11 warning** dari Putaran #1 dengan bukti kode yang saya verifikasi ulang satu per satu (lihat §3). Arah desain, kontrak command, keamanan, dan pemisahan peran Worker/Frontend sekarang bersih.

Yang masih menghalangi adalah dua kesalahan faktual kecil tetapi konkret: satu klaim artefak build yang **tidak mungkin lulus** Acceptance Criteria #1 dan Fase 3 langkah 1, dan satu kontradiksi internal Workflow `release.yml` yang membuat prosedur verifikasi dokumen sendiri gagal. Keduanya bisa ditutup dengan suntingan beberapa baris.

---

## 1. Blocker

### [R2-B1] `tauri build` tidak pernah menghasilkan `latest.json` — AC #1 dan Fase 3 langkah 1 tidak dapat lulus

**Lokasi:** §7 AC #1 ("`tauri build` menghasilkan `latest.json` + setidaknya satu `*.sig` per platform, dan upload ke rilis GitHub"), §Fase 3 E2E langkah 1 ("verifikasi `target/release/bundle/**/latest.json` + `*.sig` ada").

**Bukti:**
- `tauri-bundler` `bundle/updater_bundle.rs` hanya menghasilkan arsip updater (`*.app.tar.gz`, `*.AppImage.tar.gz`, NSIS/MSI zip) — tidak ada penulisan `latest.json` di seluruh crate (`grep latest.json` = 0 hit pada `crates/tauri-bundler/src/bundle.rs`, `bundle/settings.rs`, `bundle/updater_bundle.rs`).
- `tauri-cli` `src/bundle.rs` → `sign_updaters()` hanya **menandatangani** artefak (`.sig`) dan mencetak path; tidak menulis manifest.
- `latest.json` dibuat oleh **tauri-action** (`tauri-action/dist`: `uploadVersionJSON()` membaca aset `latest.json` yang sudah ada, menambah entri `platforms`, lalu mengunggahnya ulang).
- Repo ini sudah membuktikan: rilis `v4.0.0` punya 7 aset dan **nol** `latest.json`/`*.sig` meski `tauri-action` jalan.

**Akibat:** Worker yang mengikuti AC #1 akan menandai rilis "gagal" padahal benar, atau menambahkan kode pembuat manifest yang tidak diminta. Setelah `npx tauri build` lokal, `target/release/bundle/**/latest.json` **tidak akan pernah ada**.

**Perbaikan:** tulis ulang AC #1 menjadi dua bagian:
1. `npx tauri build` (dengan `TAURI_SIGNING_PRIVATE_KEY`) menghasilkan `*.sig` di samping tiap paket updater — diuji lokal.
2. `latest.json` dihasilkan oleh `tauri-action` pada rilis GitHub — diuji lewat `releases/latest/download/latest.json` (AC #2).

Ganti Fase 3 langkah 1 menjadi: verifikasi `target/release/bundle/**/*.sig` ada dan isi `latest.json` diperiksa dari rilis GitHub setelah `v4.0.1`, bukan dari folder lokal.

### [R2-B2] Penjaga versi dan `releaseBody` memakai `github.ref_name`, tetapi rilis dispatch memakai `inputs.tag`

**Lokasi:** WP-0.2 butir 1 ("bandingkan `github.ref_name` tanpa awalan `v` dengan version di tiga berkas"), butir 2 (`releaseBody` pakai `${{ github.ref_name }}`), butir 3 (`tagName: ${{ inputs.tag || github.ref_name }}`), dan Verifikasi WP-0.2 ("`workflow_dispatch` uji pada tag `v4.0.1`").

**Bukti:** pada `workflow_dispatch` dari branch `main`, `github.ref_name` = `main`. Butir 3 tetap membuat rilis bertag `v4.0.1`, tetapi penjaga di butir 1 membandingkan `"main"` dengan `4.0.1` di tiga berkas → langkah gagal → seluruh workflow gagal. Prosedur verifikasi yang dokumen sendiri tetapkan tidak bisa dijalankan.

**Akibat:** Worker menyalin dua ekspresi berbeda untuk hal yang sama; rilis dispatch tidak akan pernah lolos penjaga.

**Perbaikan:** tetapkan satu variabel lebih dulu, misalnya langkah `id: release_tag` dengan `run: echo "tag=${{ inputs.tag || github.ref_name }}" >> "$GITHUB_OUTPUT"` (dengan `shell: bash`), lalu butir 1, 2, dan 3 semuanya memakai `steps.release_tag.outputs.tag` / `env.TAG`. Sebutkan satu kali: "semua langkah memakai TAG yang sama; `github.ref_name` tidak dipakai lagi."

---

## 2. Warning

### [R2-W1] Urutan fase `update-progress` tidak cocok dengan urutan hook plugin

§5.1 mendefinisikan fase `"downloading" | "verifying" | "installing"`, diagram sekuens menaruh verifikasi **sebelum** install, tetapi `Update::download_and_install` (`tauri-plugin-updater-2.10.1/src/updater.rs:723-731` → `download()` baris 652-716) memanggil `on_download_finish()` **sebelum** `verify_signature(...)`. Satu-satunya hook yang tersedia adalah `on_download_finish`, jadi UI tidak bisa jujur menampilkan `verifying` lalu `installing` secara terpisah.

Konsekuensi lanjutan: aturan §5.1/§6 "koneksi IPC putus setelah fase `installing` = sukses" hanya bisa dipenuhi bila fase `installing` dipancarkan **di dalam** `on_download_finish`.

**Perbaikan:** kurangi fase menjadi `"downloading" | "installing"`, dan tulis eksplisit: `on_download_finish` → emit `installing` (verifikasi signature berjalan sesudahnya; kegagalan verifikasi keluar sebagai `Err`). Hapus `verifying` dari kontrak event.

### [R2-W2] `build_platform()` menghasilkan `macos-*`, sedangkan kunci manifest memakai `darwin-*`

§5.1 mendefinisikan `build_platform()` = `format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)`. Di macOS `std::env::consts::OS` = `"macos"`, sedangkan identifier target plugin/manifest adalah `darwin` (`updater.rs:1325-1333` `updater_os()`, dan `tauri_plugin_updater::target()` publik di baris 1316). Hasilnya halaman `/update` menampilkan `macos-aarch64` sementara `latest.json` memakai `darwin-aarch64` — memicu "drift" palsu saat QA membandingkan.

**Perbaikan:** pakai `tauri_plugin_updater::target()` (sudah `pub`, diekspor lewat `pub use updater::*`) sebagai isi `AppVersionInfo.platform`, dengan fallback ke `build_platform()` bila `None`. Atau ganti nama helper menjadi `manifest_target()` dan pakai `darwin` untuk macOS.

### [R2-W3] Kontradiksi cakupan Android: "disembunyikan" vs "dapat dibuka read-only"

§2 Non-Tujuan: "Halaman update **disembunyikan** di Android". §5.6 dan §6: Android `standalone` **dapat membuka** `/update` dengan `InfoNote` dan tombol `disabled`. Dua pernyataan ini tidak bisa benar bersamaan, dan §5.6 juga mematikan `Check for Update` padahal §5.1 hanya melarang *install* di Android (check tetap berfungsi di plugin).

**Perbaikan:** pilih satu. Saran termurah: Android tampil read-only — `Check for Update` tetap aktif (aman, tanpa install), `Update & Restart` disabled + `InfoNote`; ubah §2 menjadi "install update tidak didukung di Android; halaman menampilkan info read-only".

### [R2-W4] AC #2 menjanjikan pemeriksaan otomatis 4 kunci, tetapi WP-0.2 butir 5 menawarkannya sebagai alternatif

AC #2: "diperiksa otomatis oleh langkah verifikasi pasca-rilis (WP-0.2 butir 5)". WP-0.2 butir 5: "`max-parallel: 1` **atau** langkah verifikasi pasca-rilis … **Pilih satu; `max-parallel: 1` lebih murah**". Jika Worker memilih opsi murah, tidak ada pemeriksaan kunci otomatis dan AC #2 tidak punya pelaksana.

Bukti tambahan bahwa risiko ini **sudah terjadi**: pada run rilis `v4.0.0` (31237595618) job `build-and-release (macos-13, x86_64-apple-darwin)` berakhir `cancelled`, sementara 3 job lain sukses. Rilis tetap terbit dengan 7 aset, dan **tidak ada paket macOS x86_64** (hanya `mikrokas_4.0.0_aarch64.dmg` + `mikrokas_aarch64.app.tar.gz`). Artinya `platforms["darwin-x86_64"]` tidak akan pernah ada pada rilis itu — persis kegagalan yang AC #2 seharusnya tangkap.

**Perbaikan:** jadikan verifikasi 4 kunci langkah **wajib** (murah: satu `curl` + cek 4 key JSON), dan `max-parallel: 1` sebagai pengaman tambahan, bukan pengganti. Tambahkan juga syarat: workflow gagal bila ada job matrix yang `cancelled`/`skipped`.

### [R2-W5] Peta temuan N-3 basi: jumlah command 5 vs 6

WP-1.1 menulis "registrasi **5** command"; WP-1.3 menambah `get_lan_version_info` (registrasi di `lib.rs`) sehingga total **6**. Tabel §9 N-3 masih menyebut 5. Risiko: satu command lupa didaftarkan di `generate_handler!` dan baru ketahuan saat runtime ("command not found"), bukan saat `cargo check`.

**Perbaikan:** tulis di WP-1.3 "total 6 command di `generate_handler!`" dan perbarui baris N-3 di §9.

---

## 3. Catatan (non-blocking)

- **[R2-N1]** Sitasi baris bergeser: `pending_count` menghitung `PENDING_SYNC`/`SYNCING` di `lan_client/sync.rs:93-96` (dokumen menulis 91-94); `spawn_offline_sync_worker` di `lan_client/mod.rs:956` (dokumen menulis 955). Isi klaimnya benar.
- **[R2-N2]** `AppVersionInfo` dipakai di tabel §5.1 tetapi struct-nya tidak pernah didefinisikan (bandingkan `UpdateCheckResult`/`UpdateProgress` yang lengkap). Tambahkan definisi dua field agar Worker tidak menebak nama field serialisasi.
- **[R2-N3]** Rute `/update` memakai `currentUser?.role === "admin" ? … : <Navigate to="/sistem" />`, tetapi `RoleGuard` (`src/App.jsx:135-139`) sudah lebih dulu mengalihkan non-admin ke `/` (atau `/transaksi`). Tujuan `/sistem` di rute tidak akan pernah tercapai. Tidak berbahaya; cukup sebut bahwa penjaga efektif ada di `permissions.js` + `RoleGuard`.
- **[R2-N4]** Progres unduhan: `on_chunk` bisa tidak pernah dipanggil untuk paket kecil atau saat `Content-Length` tidak ada. Sebutkan bahwa UI harus tetap menampilkan progres tak-tentu (indeterminate) bila `total` = `None`, dan emit satu event penutup saat `on_download_finish`.
- **[R2-N5]** Server health dan `SERVER_VERSION` tetap `CARGO_PKG_VERSION` sementara updater memakai `tauri.conf.json`; penjaga WP-0.2 yang menyamakan tiga berkas adalah satu-satunya pengikat. Sudah dicatat benar di §5.3 — pertahankan, jangan dihapus saat menyunting.

---

## 4. Verifikasi Perbaikan Putaran #1 (semua LULUS)

| Temuan | Klaim revisi | Verifikasi saya |
| --- | --- | --- |
| **B-1** `restart_app -> !` | Balikan `()`, `app.restart()` tetap dipanggil | `tauri-macros-2.6.3/src/command/wrapper.rs:432` memakai `(&result).blocking_kind()`; `impl<T: IpcResponse> ResponseKind for &T` (`tauri/src/ipc/command.rs:209`) + blanket `impl<T: Serialize> IpcResponse for T` (`ipc/mod.rs`) → `()` sah. `AppHandle::restart() -> !` (`app.rs:588`). **Benar.** |
| **B-2** sumber versi | `app.package_info().version`; penjaga 3 berkas; WP-0.3 + §8; AC #11 | `tauri-codegen-2.6.3/src/context.rs:273-275` — `config.version` menang, `CARGO_PKG_VERSION` hanya fallback. Tiga berkas saat ini `4.0.0` (`tauri.conf.json:4`, `Cargo.toml:3`, `package.json:4`). `docs/RELEASING.md` belum ada, `CHANGELOG` tanpa `[Unreleased]` → WP-0.3 memang perlu. **Benar.** |
| **B-3** lokasi banner | `App.jsx:411`, `DesktopLayout` dilarang | `src/App.jsx:411` `<div className="offline-banner" role="status">`; `DesktopLayout.jsx` hanya `lan-status-bar` (146) + `listen("lan-sync-status")` (58). **Benar.** |
| **W-1** 404 → `ReleaseNotFound` | Daftar varian + cabang `_` | `plugin error.rs:11` `#[non_exhaustive]`; semua varian yang disebut ada (`ReleaseNotFound`, `Reqwest`, `Network`, `Serialization`, `TargetNotFound`, `TargetsNotFound`, `Minisign`, `SignatureUtf8`, `Base64`, `InvalidUpdaterFormat`, `BinaryNotFoundInArchive`, `PackageInstallFailed`, `DebInstallFailed`). Urutan 404: `updater.rs:481-527` → `ReleaseNotFound`. **Benar.** |
| **W-2** `build_platform()` | Helper privat baru | Grep `src-tauri/src`: 0 hit. **Benar**, tapi lihat R2-W2. |
| **W-3** pembaca `UpdateState` | `get_update_state()` | Tidak ada nama itu di kode → command baru. **Benar.** |
| **W-4** runtime Tokio | pola `spawn_offline_sync_worker` / `tauri::async_runtime` | `lan_client/mod.rs:956-963`: thread bernama + `new_current_thread().enable_all()`. Alternatif sah: `tauri/src/async_runtime.rs:222-223` membuat runtime Tokio global. **Benar.** |
| **W-5** deadlock macOS | `install_app_update` async, jangan main thread | `updater.rs:1275-1297`: `run_on_main_thread` lalu `rx.recv()`. **Benar.** |
| **W-6** penjaga secret | `shell: bash` | Runner Windows default PowerShell; Git Bash tersedia di `windows-latest`. **Benar.** |
| **W-7** `latest.json` saling menimpa | `max-parallel: 1` / verifikasi | `tauri-action` `upload-version-json.ts`: baca aset lama → tambah → unggah ulang (read-modify-write, tanpa lock). **Benar**, tapi lihat R2-W4. |
| **W-8** timeout health | 4 detik | `lan_client/mod.rs:22` `HEALTH_TIMEOUT = 4s`, dipakai `test_connection` (210). **Benar.** |
| **W-9** `pageCatalog.js` | entri `/update` | `src/utils/pageCatalog.js:4` `PAGE_CATALOG`; dipakai `Sidebar.jsx:10`. **Benar.** |
| **W-10** aturan pemisahan | "tidak ada dua WP berbeda peran" | WP-2.1/WP-2.2 sama-sama Frontend, berurutan. **Benar.** |
| **W-11** verifikasi WP-0.1 | `cargo check` + `tauri build --no-bundle --debug` | `tauri build --help` mendukung `--no-bundle` dan `-d/--debug`. **Benar.** |

### Temuan baru positif: pertanyaan terbuka Putaran #1 tentang kunci signing kosong kini terjawab

`tauri-cli` `src/bundle.rs` → `sign_updaters()`: bila `createUpdaterArtifacts` aktif (settings updater ada) dan `TAURI_SIGNING_PRIVATE_KEY` tidak diset, build **gagal keras** dengan `"A public key has been found, but no private key. Make sure to set TAURI_SIGNING_PRIVATE_KEY environment variable."` — kegagalan terjadi **setelah** bundling selesai, jadi seluruh build terbuang. Langkah gagal-cepat WP-0.2 butir 4 tetap tepat; tambahkan satu kalimat di §Risiko bahwa mode gagalnya "hard fail setelah bundle", bukan "lolos tanpa `latest.json`".

---

## 5. Pemeriksaan Kontrak & Keamanan (tidak ada blocker baru)

| Aspek | Hasil |
| --- | --- |
| Kontrak command ↔ frontend | `get_app_version`, `check_app_update`, `get_update_state`, `install_app_update`, `restart_app`, `get_lan_version_info` — nama tidak bentrok dengan command yang ada (grep 0 hit). Argumen camelCase tidak relevan (tidak ada argumen). |
| Tipe payload | `UpdateCheckResult`/`UpdateProgress`/`LanVersionInfo` hanya String/`Option`/`u64` → `Send`; aman untuk managed state `Mutex<Option<_>>`. |
| Keamanan update | Signature wajib (minisign pubkey `DB485A3C8C8E6F7F` valid, decode 114 byte), endpoint HTTPS GitHub, tidak ada `dangerousInsecureTransportProtocol`, `install` hanya dari command Rust, tidak ada izin `updater:default` baru di `capabilities/default.json` (benar — jalur JS tidak dipakai). |
| Keamanan input | `body` rilis diperlakukan sebagai teks (tanpa `dangerouslySetInnerHTML`). `Snooze` di `localStorage` tanpa data sensitif. |
| Integrasi frontend | `offline-banner` hanya ada di `App.jsx`; `App.jsx:153` memang pemilih layout; `MobileLayout` `drawerRoutes` ada (baris 19-33) dan drawer sudah dikecualikan untuk `client_mobile` (`drawerOpen && !isClientMobile`) sehingga entri `/update` tidak bocor ke HP. |
| Command prasyarat §5.7 | `list_shift(statusFilter)` ada (`shift_cmd.rs:314-321`, terima `"open"`); `get_offline_queue_status` ada (`lan_client_cmd.rs:233`); `LanServerStatusView.connected_ws_clients` ada (`lan_server_cmd.rs:57`). |
| `react.lazy` | 0 hit di `src/**` → aturan import statis konsisten dengan kode. |

---

## 6. Validitas Keputusan Arsitektur

| Keputusan | Penilaian |
| --- | --- |
| 1. Rust command (bukan JS plugin) | **Setuju.** Tidak perlu izin webview; event progres sudah pola repo. |
| 2. Check ulang saat install | **Setuju.** Menghindari penyimpanan `Update` di state. |
| 3. Bandingkan versi via `/api/health` | **Setuju.** Endpoint tanpa auth, `version` sudah dikirim (`lan_server/routes.rs:77`), `test_connection` mem-parse (`mod.rs:200-219`). |
| 4. Snooze 24 jam per versi di `localStorage` | **Setuju.** Kunci `mikrokas.update.snooze` 0 hit di `src/**`, tidak bentrok. |
| 5. Matriks install per OS (§5.4) | **Setuju.** Windows `std::process::exit(0)` (`updater.rs:857-865`), mobile `install_inner` no-op (`updater.rs:732-735`), deb/rpm lewat `pkexec`/`sudo`. |

---

## 7. Kesiapan `## Detailed Implementation Plan`

| Aspek | Hasil |
| --- | --- |
| File konkret per WP | **Ya**, termasuk `pageCatalog.js`, `App.jsx`, `docs/RELEASING.md`, `CHANGELOG.md`. |
| Pemisahan peran | **Bersih.** Worker: `src-tauri/**`, `.github/workflows/release.yml`, `docs/RELEASING.md`. Frontend: `src/**`. Tidak ada WP lintas peran. |
| File ganda | Hanya `App.jsx`/`global.css`/`MobileLayout.jsx` pada WP-2.1 → WP-2.2 yang satu peran dan berurutan — sesuai aturan yang sudah diperbaiki. |
| Verifikasi per WP dapat dijalankan | **Ya**, kecuali dua butir yang jadi R2-B1/R2-B2. |
| Acceptance Criteria terukur | **Sebagian.** AC #1 mustahil (R2-B1); AC #2 bergantung pada opsi WP-0.2 butir 5 (R2-W4); AC #3/#4/#5/#6/#7/#8/#10/#11 sudah konkret. |

---

## 8. Verifikasi yang Saya Jalankan

| Perintah / pemeriksaan | Hasil |
| --- | --- |
| `cargo test --lib` (`src-tauri`) | **66 lulus, 0 gagal** (2.83 s test, 24.2 s wall) |
| `cargo check` (`src-tauri`) | **Sukses** (4.75 s) |
| `npm run build` | **Sukses**, 622 modul, 10.80 s (build), peringatan chunk > 500 kB (pre-existing) |
| `GET https://github.com/Yudhistira-Official/Mikro-Kas/releases/latest/download/latest.json` | **HTTP 404** |
| GitHub API `/releases?per_page=5` | `v4.0.0` 2026-08-08T03:40:43Z dan `main` 2026-08-08T04:24:08Z, dua-duanya 7 aset, tanpa `latest.json`/`*.sig` → `releases/latest` menunjuk rilis `main` |
| GitHub Actions run `v4.0.0` (31237595618) | 3 job sukses, 1 job (macos-13) `cancelled`; rilis tetap terbit |
| Sumber plugin `tauri-plugin-updater 2.10.1` | `Config` tanpa field `dialog` (config.rs:91-143) → dead config terkonfirmasi; `Error` `#[non_exhaustive]`; urutan `on_download_finish` sebelum `verify_signature` (updater.rs:696-716) |
| Sumber `tauri-bundler`/`tauri-cli` (dev) | `latest.json` tidak ditulis bundler; `sign_updaters` hanya `.sig`; gagal keras tanpa `TAURI_SIGNING_PRIVATE_KEY` |
| Decode `pubkey` `tauri.conf.json` | `untrusted comment: minisign public key: DB485A3C8C8E6F7F` + 56-byte key (114 byte total) |

---

## 9. Yang Tidak Bisa Saya Pastikan

- Install nyata di Windows (NSIS/MSI), Linux AppImage/.deb, dan macOS — butuh mesin per OS dan rilis bertanda tangan. Termasuk perilaku "IPC putus setelah fase installing".
- Apakah secret `TAURI_SIGNING_PRIVATE_KEY` dan `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` sudah ada di repo GitHub. Hanya pemilik repo yang bisa memastikan; bila belum, Fase 0 tidak akan pernah menghasilkan `.sig`.
- Apakah `tauri-action` `v0` yang dipin repo ini benar-benar memakai `upload-version-json.ts` versi yang saya baca (bukan versi lebih lama yang berperilaku beda).
- Perilaku `tauri build` penuh dengan kunci valid pada 4 job matrix (tidak saya jalankan; menghasilkan installer nyata).

---

## 10. Urutan Kerja Setelah Revisi R2

1. **Worker:** WP-0.1 + WP-0.2 (dengan TAG tunggal, verifikasi 4 kunci wajib, gagal-cepat signing) + WP-0.3.
2. **Pengguna (manual):** pastikan secret signing ada; hapus rilis/tag `main` — tindakan publik, tidak dapat dibatalkan, tidak saya lakukan.
3. **Worker:** WP-1.1 (6 command total) → WP-1.2 → WP-1.3.
4. **Frontend Designer:** WP-2.1 → WP-2.2 berurutan.
5. **Orchestrator:** Fase 3 dengan AC #1 yang sudah dikoreksi.

Tidak ada kode sumber (`src/**`, `src-tauri/**`), workflow, atau dokumen lain yang saya ubah. Satu-satunya file yang saya tulis adalah laporan ini.
