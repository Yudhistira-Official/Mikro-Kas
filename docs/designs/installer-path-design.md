# Design: Installer Semua OS dengan `mikrokas-host` di PATH

- **Status:** Draf implementasi
- **Branch:** `feature/client-host-mode-switch`
- **Tujuan:** Installer Windows, Linux, dan macOS memasang `mikrokas-host` sehingga bisa dipanggil dari Command Prompt, PowerShell, terminal Linux, dan terminal macOS tanpa path absolut.

## 1. Kondisi Saat Ini

- `src-tauri/tauri.conf.json` → `bundle.targets: "all"`, `createUpdaterArtifacts: true`.
- `src-tauri/Cargo.toml` punya dua binari: `mikrokas` (GUI, `default-run`) dan `mikrokas-host` (CLI). `tauri build` hanya membundel binari utama.
- `src-tauri/installer/windows-firewall.nsh` sudah dipakai lewat `bundle.windows.nsis.installerHooks` (hook firewall).
- CI `.github/workflows/release.yml` membangun matriks `ubuntu-22.04`, `windows-latest`, `macos-latest`, `macos-15-intel` dengan `tauri-apps/tauri-action`.

## 2. Keputusan Arsitektur

### 2.1 Sertakan CLI sebagai sidecar

- Tambah `"externalBin": ["binaries/mikrokas-host"]` ke `bundle`.
- Sebelum `tauri build`, CI menyalin hasil `cargo build --release --bin mikrokas-host` ke `src-tauri/binaries/mikrokas-host-<target-triple>` (Windows: `.exe`).
- Tauri memasang sidecar di samping binari utama:
  - Windows NSIS: `$INSTDIR\mikrokas-host.exe`.
  - Linux deb: `/usr/bin/mikrokas-host` (Tauri menaruh external binary di `/usr/bin`).
  - macOS `.app`: `Contents/MacOS/mikrokas-host`.

### 2.2 Windows: PATH lewat NSIS hook

- Perluas `src-tauri/installer/windows-firewall.nsh` (atau hook baru) dengan:
  - `NSIS_HOOK_POSTINSTALL`: baca `HKCU\Environment\Path`; jika `$INSTDIR` belum ada, append `;$INSTDIR`; tulis kembali; broadcast `WM_SETTINGCHANGE` agar Command Prompt/PowerShell baru melihatnya.
  - `NSIS_HOOK_POSTUNINSTALL`: hapus `$INSTDIR` dari PATH (best-effort).
- PATH level user (`HKCU`) dipilih agar tidak butuh admin untuk perubahan PATH; installer tetap boleh elevation untuk firewall.
- Catatan: proses terminal yang sudah terbuka perlu dibuka ulang.

### 2.3 Linux: deb sebagai installer PATH

- Deb sudah memasang binari utama ke `/usr/bin/mikrokas`; sidecar `mikrokas-host` ikut ke `/usr/bin` sehingga otomatis ada di PATH.
- AppImage tidak bisa mengubah PATH global; CLI tetap ada di dalam AppImage (`usr/bin/mikrokas-host`) dan bisa dipanggil lewat path AppImage. Untuk PATH global, gunakan `.deb`/`.rpm`.
- Bila Tauri tidak otomatis menaruh externalBin di `/usr/bin`, tambahkan `bundle.linux.deb.files` yang memetakan `binaries/mikrokas-host-<triple>` → `/usr/bin/mikrokas-host`, plus `postInstallScript` untuk `chmod 755`.

### 2.4 macOS: `.pkg` dengan postinstall symlink

- `.dmg`/`.app` tidak menjalankan script. Tambah langkah CI yang membangun `.pkg` dari `.app`:
  - `pkgbuild --root <app-bundle> --scripts src-tauri/installer/macos --identifier com.yudhis.mikrokas.cli --version <versi> mikrokas-cli.pkg`
  - `productbuild --distribution ...` bila perlu.
- `src-tauri/installer/macos/postinstall`:
  - `ln -sf "/Applications/MikroKas.app/Contents/MacOS/mikrokas-host" /usr/local/bin/mikrokas-host`
  - `chmod 755 /usr/local/bin/mikrokas-host`
- Agar `/usr/local/bin` ada, script membuat direktori bila belum ada.
- Code signing/notarization di luar cakupan; CI tetap menghasilkan artifact unsigned.

### 2.5 CI

- Tambah step "Build CLI sidecar" sebelum `tauri-action`:
  - Windows: `cargo build --release --bin mikrokas-host --target x86_64-pc-windows-msvc`; copy ke `src-tauri/binaries/mikrokas-host-x86_64-pc-windows-msvc.exe`.
  - Linux: target `x86_64-unknown-linux-gnu`.
  - macOS: `aarch64-apple-darwin` dan `x86_64-apple-darwin`.
- `tauri-action` tetap membangun bundle; `externalBin` menyertakan CLI.
- macOS: step `pkgbuild` setelah `tauri-action` (atau di job terpisah) untuk menghasilkan `.pkg` CLI; unggah ke release yang sama.
- `release.yml` sudah memakai `args: --target ${{ matrix.target }}`; tidak perlu mengubah target.

## 3. File yang Disentuh

- `src-tauri/tauri.conf.json` — `bundle.externalBin`, `bundle.windows.nsis.installerHooks` (gabung dengan hook firewall), `bundle.linux.deb` bila perlu.
- `src-tauri/installer/windows-firewall.nsh` — tambah hook PATH (atau file `windows-path.nsh` terpisah dan masukkan ke array `installerHooks`).
- `src-tauri/installer/linux/postinst` (bila `deb.files`/script diperlukan).
- `src-tauri/installer/macos/postinstall` — symlink CLI.
- `.github/workflows/release.yml` — step build sidecar + pkg macOS.
- `README.md` — cara memanggil `mikrokas-host` setelah install.

## 4. Acceptance Criteria

1. `npx tauri build` di Linux menghasilkan `.deb` yang berisi `/usr/bin/mikrokas` dan `/usr/bin/mikrokas-host`; setelah `dpkg -i`, `mikrokas-host status` bisa dipanggil dari terminal tanpa path.
2. Installer Windows (NSIS) menaruh `mikrokas-host.exe` di `$INSTDIR` dan menambahkan `$INSTDIR` ke PATH user; setelah terminal baru dibuka, `mikrokas-host status` dikenali. Uninstall menghapus entri PATH.
3. macOS `.pkg` membuat symlink `/usr/local/bin/mikrokas-host` ke dalam `.app`; `mikrokas-host status` dikenali di terminal baru.
4. `cargo test --lib` tetap lulus; `cargo build --bins` lulus; `npm run build` lulus.
5. CI release menghasilkan artifact installer untuk ketiga OS.

## 5. Risiko

- **R1** — PATH user vs system: `HKCU` tidak berlaku untuk service/akun lain. Diterima; installer adalah per-user.
- **R2** — Terminal lama tidak melihat PATH baru sampai dibuka ulang. Dijelaskan di README.
- **R3** — macOS `.pkg` unsigned/notarized bisa diblokir Gatekeeper. Di luar cakupan; pengguna bisa `Right-click → Open`.
- **R4** — External binary path harus ada saat `tauri build`; CI step wajib berjalan sebelum bundling.
- **R5** — `.deb` hanya Linux Debian/Ubuntu; distro lain memakai AppImage (CLI di dalam AppImage, bukan PATH global).

## 6. Rencana Implementasi

- **WP-A (backend/packaging)**: `tauri.conf.json` externalBin + NSIS hook PATH; script `installer/linux/postinst` bila perlu.
- **WP-B (CI)**: step build sidecar per target + macOS pkg.
- **WP-C (docs/verifikasi)**: README; `tauri build` Linux + `dpkg-deb -c`; CI dry-run.
