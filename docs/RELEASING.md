# Prosedur Rilis MikroKas

Rilis yang tidak mengikuti urutan ini akan ditolak oleh penjaga versi di `.github/workflows/release.yml` atau menghasilkan update yang tidak pernah terdeteksi.

1. **Bump versi di tiga berkas** — nilainya harus identik:
   - `src-tauri/tauri.conf.json` → `"version"` (sumber yang dibaca updater),
   - `src-tauri/Cargo.toml` → `version` (dipakai `CARGO_PKG_VERSION` / `GET /api/health`),
   - `package.json` → `"version"`.
2. **Perbarui** `CHANGELOG.md` (bagian versi baru) dan isi catatan rilis di `.github/workflows/release.yml` bila perlu.
3. **Verifikasi lokal:** `cd src-tauri; cargo check; cargo test --lib` dan `npm run build`.
4. **Commit**, lalu `git tag vX.Y.Z` dan `git push origin vX.Y.Z`. Tag harus berawalan `v` dan sama dengan versi di ketiga berkas.
5. **Setelah workflow selesai:** buka `releases/latest/download/latest.json` dan pastikan `version` = tag dan `platforms` memuat keempat target (`windows-x86_64`, `linux-x86_64`, `darwin-x86_64`, `darwin-aarch64`). Job `verify-latest-json` memeriksa ini otomatis.

## Catatan

- `tauri build` hanya menghasilkan arsip updater + `.sig`; `latest.json` dibuat oleh `tauri-action` saat rilis GitHub. Tidak adanya `latest.json` di folder `target/release/bundle` lokal itu normal.
- Secret wajib di repo GitHub: `TAURI_SIGNING_PRIVATE_KEY` dan `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`. Tanpa kunci privat, build gagal keras setelah bundling (`A public key has been found, but no private key…`); workflow sudah gagal lebih awal lewat langkah "Verifikasi signing key".
- Kunci privat + password harus disimpan permanen di tempat aman. Bila hilang, aplikasi terpasang tidak bisa menerima update bertanda tangan baru karena `pubkey` tertanam di binary.
- Jangan mengganti `plugins.updater.pubkey` di `tauri.conf.json` tanpa alasan kuat.
