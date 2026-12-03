# EGM Goldfish Review Putaran #3 (Final) — Auto Update & Sync Update MikroKas

- **Mode:** `egm-review` (review netral fresh-eyes, pra-implementasi)
- **Dokumen direview:** `docs/designs/app-auto-update-design.md` (Revisi Putaran #2, 575 baris, 3 Des 2026 13:42)
- **Pembanding:** `docs/reviews/app-auto-update-goldfish-review.md` (R1), `docs/reviews/app-auto-update-goldfish-review-r2.md` (R2)
- **Repositori:** `C:\Users\Yudhis\Documents\CodeProject\Mikro-Kas` (branch `main`, HEAD `2d2a7b5`)
- **Tanggal:** 3 Desember 2026
- **Reviewer:** Goldfish Reviewer (tanpa konteks sesi revisi)

## Keputusan: **GO untuk implementasi**

Seluruh **2 blocker dan 5 warning** Putaran #2 tertutup, dengan bukti kode yang saya periksa ulang sendiri. Tidak ada sisa temuan yang menghalangi kompilasi, menimbulkan celah keamanan, atau membuat kontrak IPC/frontend ambigu. Yang tersisa adalah **4 cacat dokumentasi ringan** (sitasi baris basi dan satu kontradiksi AC), semuanya bisa dikoreksi sambil jalan oleh Worker/Designer tanpa mengubah desain.

Catatan proses: batas 2 putaran revisi kanal sudah tercapai. Temuan di §2 tidak memerlukan putaran keempat — cukup diterapkan sebagai koreksi redaksional saat WP terkait dikerjakan.

---

## 1. Verifikasi Revisi Putaran #2 (semua LULUS)

| Temuan | Klaim revisi | Bukti yang saya periksa |
| --- | --- | --- |
| **R2-B1** `latest.json` bukan keluaran `tauri build` | AC #1 dipecah: `.sig` lokal, `latest.json` diuji dari GitHub (AC #2); Fase 3 langkah 1 menyatakan ketiadaan `latest.json` lokal itu normal | AC #1 (baris 354) dan Fase 3 langkah 1 (baris 493) sudah benar. Sumber `tauri-cli` `src/bundle.rs`: `sign_updaters()` hanya menandatangani artefak; `tauri-bundler` `bundle/updater_bundle.rs` hanya membuat arsip. `latest.json` memang hanya dari `tauri-action`. **Benar.** |
| **R2-B2** `github.ref_name` vs `inputs.tag` | Langkah `id: release_tag` (bash) → `TAG = inputs.tag \|\| ref_name`, divalidasi `v*`; semua langkah lain memakai `steps.release_tag.outputs.tag`; blok `on.workflow_dispatch.inputs.tag` dideklarasikan wajib | WP-0.2 butir 1–4 (baris 387–417) konsisten; `on:` block ditulis lengkap dengan `required: true`. Tidak ada lagi pemakaian `github.ref_name` untuk penjaga/tag. **Benar.** |
| **R2-W1** urutan `on_download_finish` sebelum verifikasi | Fase tinggal `downloading`/`installing`; `installing` dipancarkan di dalam `on_download_finish` | `tauri-plugin-updater-2.10.1/src/updater.rs:710` `on_download_finish();` lalu `:712` `verify_signature(...)`. `download_and_install` di `:723-731`. Dokumen menyebut `:710`/`:712`/`:728` — akurat. `verifying` hilang dari struct (baris 166), diagram (137), dan §5.1. **Benar.** |
| **R2-W2** `macos-*` vs `darwin-*` | `manifest_target()` = `tauri_plugin_updater::target()`, fallback `std::env::consts` | `updater.rs:1316` `pub fn target() -> Option<String>`, `updater_os()` mengembalikan `"darwin"` untuk macOS (`:1324-1333`), diekspor lewat `lib.rs:30` `pub use updater::*`. Test WP-1.1 (baris 449) menuntut hasil bukan `macos-*`. **Benar.** |
| **R2-W3** Android "disembunyikan" vs "read-only" | Dipilih read-only: `Check` aktif, `Update & Restart`/`Later` disabled + `InfoNote`; `client_mobile` tanpa rute | §2 (baris 47), diagram (104), §5.6 (300–302), §6 (343–344) kini seragam. Pembedaan `standalone` vs `client_mobile` dinyatakan eksplisit. **Benar**, dan sesuai kode: drawer memang dikecualikan `!isClientMobile` (`MobileLayout.jsx:137`). |
| **R2-W4** verifikasi 4 kunci opsional | Job `verify-latest-json` wajib (`if: always()`, `needs:`), `max-parallel: 1` jadi pengaman tambahan; bukti `v4.0.0` `macos-13` cancelled masuk tabel risiko | AC #2 (355), WP-0.2 butir 5/6/7 (418–432), tabel risiko (510). Bukti run 31237595618 (job `macos-13` `cancelled`, rilis terbit tanpa paket macOS x86_64) sudah saya konfirmasi lewat GitHub API. **Benar.** |
| **R2-W5** 5 vs 6 command | WP-1.3 menulis 6 command; N-3 diperbarui | Baris 460 dan 553. Daun bawang: WP-1.1 (443) masih "5 command" — itu benar untuk tahap WP-1.1 (yang ke-6 baru di WP-1.3), jadi bukan konflik. |
| Jawaban atas pertanyaan terbuka R1 | Gagal keras tanpa kunci signing, setelah bundling | `tauri-cli/src/bundle.rs` `sign_updaters()`: `std::env::var("TAURI_SIGNING_PRIVATE_KEY").ok().context("A public key has been found, but no private key...")` → `Err` setelah `bundle_project()` selesai. Tabel risiko (504) menyebut mode gagal ini. **Benar.** |

### Catatan positif yang perlu dipertahankan
- §5.1 (178) dan §5.6 butir 4 (287) kini menutup celah `total = None` → `<progress>` indeterminate.
- §5.6 (295) mencatat `RoleGuard` sebagai penjaga efektif — akurat: `App.jsx:135-139` mengalihkan ke `/transaksi`/`/`.
- §10 (562-574) memberi jejak audit yang bisa diperiksa tanpa membaca chat.

---

## 2. Sisa Temuan (dokumentasi, non-blocking)

### [R3-N1] Sitasi baris di badan dokumen tidak ikut diperbarui, padahal §9 mengklaim sudah

Bukti:
- Baris 222 dan 454 masih menulis `lan_client/mod.rs:955`. Aktual: `pub fn spawn_offline_sync_worker` ada di **`mod.rs:956`**.
- Baris 314 masih menulis `lan_client/sync.rs:91-94`. Aktual: filter `PENDING_SYNC`/`SYNCING` ada di **`sync.rs:93-96`**.
- Tabel §9 baris 556 (R2-N1) menyatakan kedua sitasi sudah diperbaiki. Itu tidak benar untuk badan dokumen.

**Dampak:** rendah — Worker yang membuka berkas akan langsung menemukan fungsinya (selisih 1–2 baris). Tetapi klaim "sudah diperbaiki" di §9 membuat reviewer berikutnya mengira sudah diverifikasi.
**Perbaikan:** ubah dua sitasi di baris 222/454/314, atau hapus klaim perbaikan sitasi dari §9.

### [R3-N2] AC #3 masih bertentangan dengan §5.6 tentang tujuan redirect non-admin

AC #3 (baris 356): "non-admin dialihkan ke `/sistem`". §5.6 (baris 295): `RoleGuard` lebih dulu mengalihkan ke `/`/`/transaksi`, jadi `/sistem` praktis tak tercapai. Dua pernyataan ini tidak bisa benar bersamaan, dan AC dipakai sebagai kriteria uji.

**Dampak:** QA bisa menandai AC #3 gagal padahal perilaku yang benar (redirect ke `/`) sudah terjadi.
**Perbaikan:** ubah AC #3 menjadi "non-admin **tidak dapat membuka** `/update` (dialihkan `RoleGuard` ke `/` atau `/transaksi`)".

### [R3-N3] WP-0.2 butir 2 tidak menyebut `shell: bash`, padahal perbandingan versi akan ditulis bash

Butir 1 dan 5 eksplisit `shell: bash` (baris 391, 421), tetapi butir 2 (penjaga versi tiga berkas, baris 403) tidak. Contoh perbandingan JSON/TOML di dokumen juga tidak menyertakan perintahnya. Runner `windows-latest` default PowerShell → Worker yang menyalin pola butir 1 ke butir 2 tanpa `shell: bash` akan gagal parse.

**Dampak:** sedang — kegagalan terjadi di CI, bukan lokal, jadi lebih mahal ditemukan.
**Perbaikan:** tambahkan satu kalimat di butir 2: "langkah ini juga `shell: bash`; pakai `node -p` atau `python` bila ingin membaca JSON/TOML tanpa alat tambahan."

### [R3-N4] `verify-latest-json` menyamarkan penyebab asli bila build gagal

Job `verify-latest-json` memakai `if: always()` (baris 430). Bila penjaga signing (butir 5) atau penjaga versi (butir 2) menggagalkan job build, job verifikasi tetap jalan dan gagal dengan "kunci `windows-x86_64` tidak ada" — bukan pesan "secret signing kosong".

**Dampak:** rendah — diagnosis lebih lambat, tetapi rilis memang tetap harus gagal.
**Perbaikan:** tambahkan `if: always() && needs.build-and-release.result == 'success'` bila ingin pesan asli terlihat lebih dulu; atau biarkan dan sebutkan di komentar bahwa kegagalan build akan muncul lebih dulu di log job build.

---

## 3. Pemeriksaan Ulang Kontrak, Keamanan, dan Kesiapan

| Aspek | Hasil |
| --- | --- |
| Kontrak command (6 buah) | Nama tidak bentrok dengan command yang ada (grep `src-tauri/src` = 0 hit). Argumen hanya `app`/`state` internal; camelCase tidak relevan. |
| Tipe payload | Semua field `String`/`Option`/`u64` → `Send`; `Mutex<Option<UpdateCheckResult>>` sah untuk managed state. `AppVersionInfo` kini terdefinisi (baris 171-176). |
| Keamanan update | Signature wajib (pubkey minisign `DB485A3C8C8E6F7F` valid, 114 byte ter-decode), endpoint HTTPS, tanpa `dangerousInsecureTransportProtocol`, tanpa izin `updater:*` baru di `capabilities/default.json`. |
| Keamanan input | `body` rilis dirender sebagai teks (`pre-wrap`), tanpa `dangerouslySetInnerHTML` (baris 285). Snooze hanya `localStorage`. |
| IPC putus = sukses | Aturan kini bergantung pada emit `installing` di `on_download_finish` (baris 178, 347) — konsisten dengan urutan hook plugin yang saya verifikasi. |
| Command prasyarat §5.7 | `list_shift` (terima `"open"`, `shift_cmd.rs:314-321`), `get_offline_queue_status` (`lan_client_cmd.rs:233`), `LanServerStatusView.connected_ws_clients` (`lan_server_cmd.rs:57`). Semua ada. |
| Integrasi frontend | `offline-banner` hanya di `App.jsx:411`; `App.jsx:153` pemilih layout; `drawerRoutes` `MobileLayout.jsx:19-33`; `pageCatalog.js:4`; `permissions.js:7` pola `/jaringan`. Tidak ada `React.lazy` di `src/**` → aturan import statis terpenuhi. |
| Pemisahan peran | Worker: `src-tauri/**`, `release.yml`, `docs/RELEASING.md`, `CHANGELOG.md`. Designer: `src/**`. Tidak ada WP lintas peran; `App.jsx`/`global.css`/`MobileLayout.jsx` hanya di WP-2.1→2.2 (satu peran, berurutan). |
| Acceptance Criteria dapat diuji | 11 AC; #3 perlu koreksi (R3-N2), sisanya terukur. #1 dan #2 kini sesuai kemampuan alat yang sebenarnya. |

---

## 4. Verifikasi yang Saya Jalankan

| Perintah / pemeriksaan | Hasil |
| --- | --- |
| `cargo test --lib` (`src-tauri`) | **66 lulus, 0 gagal** (2.83 s; 24.2 s wall) |
| `cargo check` (`src-tauri`) | **Sukses** (4.75 s) |
| `npm run build` | **Sukses**, 622 modul, 10.80 s; peringatan chunk > 500 kB (pre-existing) |
| `GET .../releases/latest/download/latest.json` | **404** |
| GitHub API `/releases?per_page=5` | `v4.0.0` 03:40:43Z + `main` 04:24:08Z, 7 aset, tanpa `latest.json`/`.sig` |
| GitHub Actions run 31237595618 | 3 job sukses; `macos-13` **cancelled** → tidak ada paket macOS x86_64 |
| Sumber `tauri-plugin-updater 2.10.1` | `updater.rs:710` `on_download_finish()` → `:712` `verify_signature`; `:1316` `target()`; `Error` `#[non_exhaustive]`; `Config` tanpa `dialog` |
| Sumber `tauri-cli`/`tauri-bundler` (dev) | `sign_updaters()` gagal keras tanpa kunci; bundler tidak menulis `latest.json` |
| Decode `pubkey` `tauri.conf.json` | `minisign public key: DB485A3C8C8E6F7F` + 56-byte key |
| Grep simbol baru (`update_cmd`, `check_app_update`, `get_update_state`, `manifest_target`, `updateSnooze`) | 0 hit di `src/**` dan `src-tauri/src/**` → semua memang baru, tidak bentrok |

---

## 5. Yang Tidak Bisa Saya Pastikan

- Install nyata di Windows (NSIS/MSI), Linux AppImage/.deb/.rpm, dan macOS — butuh mesin per OS serta rilis bertanda tangan. Termasuk perilaku "IPC putus setelah `installing`".
- Keberadaan secret `TAURI_SIGNING_PRIVATE_KEY` / `_PASSWORD` di repo GitHub; hanya pemilik repo yang bisa memastikan. Bila kosong, Fase 0 tidak akan pernah menghasilkan `.sig`.
- Apakah `tauri-action@v0` yang dipin repo ini memakai `upload-version-json.ts` versi yang saya baca (bukan versi lama dengan perilaku berbeda).
- Perilaku `tauri build` penuh dengan kunci valid pada 4 job matrix (tidak saya jalankan; menghasilkan installer nyata).
- Perilaku `--no-bundle` terhadap validasi skema `createUpdaterArtifacts` (saya hanya memverifikasi flag-nya ada di `tauri build --help`; tidak menjalankan build).

---

## 6. Urutan Implementasi yang Disarankan

1. **Worker:** WP-0.1 → WP-0.2 (satu TAG, verifikasi 4 kunci wajib, gagal-cepat signing, `max-parallel: 1`) → WP-0.3.
2. **Manual (pengguna):** pastikan secret signing ada; hapus rilis/tag `main` — tindakan publik, tidak dapat dibatalkan, tidak saya lakukan.
3. **Worker:** WP-1.1 → WP-1.2 → WP-1.3 (total 6 command).
4. **Frontend Designer:** WP-2.1 → WP-2.2, berurutan.
5. **Orchestrator:** Fase 3 dengan AC #1/#2 yang sudah dikoreksi, plus koreksi R3-N2 pada AC #3.

Tidak ada kode sumber (`src/**`, `src-tauri/**`), workflow, maupun dokumen lain yang saya ubah. Satu-satunya file yang saya tulis adalah laporan ini.
