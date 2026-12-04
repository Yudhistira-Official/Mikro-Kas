# Changelog

All notable changes to MikroKas will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [4.0.2] - 2026-12-04

### Added
- **Setup Awal (First-Run Wizard)**: desktop menampilkan wizard sekali pada instalasi baru — pilih peran perangkat (`standalone` / `server` / `client_pc`), isi nama toko + password admin (mode `server` menambah port; `client_pc` mengisi IP server + port dengan uji koneksi), lalu ringkasan dan **Mulai Pakai**. Command Rust `complete_initial_setup` menulis mode + toko + password admin + flag dalam satu transaksi SQLite, dijaga `setup_completed = 0` agar tidak bisa dipakai mereset password tanpa autentikasi.
- **Peran perangkat tetap**: Android hanya `client_mobile` (dipaksa di Rust, bukan sekadar menyembunyikan tombol); desktop hanya `standalone` / `server` / `client_pc`. Baris `app_runtime_config` dinormalkan saat start, termasuk DB hasil restore backup.

### Changed
- **Tab Jaringan desktop**: opsi "Client Mobile" dihapus; kartu QR menjadi "Hubungkan HP sebagai Client Mobile".
- **Layar pairing Android**: tombol "Kembali ke Mode Standalone" dihapus; setelah pairing sukses UI menandai setup selesai.

### Fixed
- **Crash startup Android**: `tauri-plugin-updater` memakai reqwest dengan `rustls-no-provider`, dan tidak ada yang memasang crypto provider — aplikasi SIGABRT bila client updater dibuat lebih dulu. Provider `ring` sekarang dipasang eksplisit di awal `run()`.
- **Crash startup Android**: kelas `PdfOpenerPlugin.kt` hilang karena `.gitignore` mengabaikan `gen/android/app/src/main/java`; folder kelas kustom kini ikut repo.

---

## [4.0.2] - 2026-12-04

### Fixed
- **Crash startup Android**: `tauri-plugin-updater` menarik `reqwest` 0.13 dengan fitur `rustls-no-provider`, sementara client `reqwest` 0.12 aplikasi memasang provider secara global saat pertama kali dibuat. Bila client updater terbentuk lebih dulu, proses panic (`No rustls crypto provider is configured`) lalu SIGABRT dalam <1 detik. Crypto provider `ring` kini dipasang eksplisit di awal `run()`, sebelum plugin mana pun.
- **`PdfOpenerPlugin.kt` hilang saat regenerate**: `src-tauri/gen/android/app/src/main/java/` ikut di-ignore, sehingga `tauri android init` menghapus kelas Kotlin dan aplikasi gagal start (`ClassNotFoundException`). Folder itu sekarang di-whitelist di `.gitignore`.
- **Ikon launcher Android**: `ic_launcher*.png` per density diganti dengan logo resmi.

### Added
- **Peran perangkat tetap + setup awal**: Android hanya `client_mobile`, desktop hanya `standalone`/`server`/`client_pc`. Mode dinormalkan saat DB dibuka dan divalidasi per platform di Rust.
- **Wizard setup awal**: instalasi bersih memilih peran (Standalone / Server LAN / Client PC), mengisi nama toko dan password admin, lalu menyalakan server LAN bila dipilih. Instalasi lama tidak melihat wizard (`setup_completed` di-backfill).
- **Command `complete_initial_setup`**: guard sekali-pakai, validasi password (min 6, bukan `admin`), tulis data dalam satu transaksi SQLite.

## [4.0.1] - 2026-12-03

### Added
- **Auto Update**: `tauri.conf.json` menghasilkan artefak updater (`createUpdaterArtifacts`); command Rust `get_app_version`, `check_app_update`, `get_update_state`, `install_app_update`, `restart_app`, `get_lan_version_info`; cek otomatis tiap 6 jam setelah 45 detik.
- **Pipeline Rilis**: satu variabel tag dari `workflow_dispatch.inputs.tag`/`github.ref_name`, penjaga versi tiga berkas, gagal-cepat signing key, `max-parallel: 1`, dan job `verify-latest-json` yang mewajibkan 4 platform.
- **Docs**: `docs/RELEASING.md` berisi prosedur rilis 5 langkah.

### Changed
- **Ukuran rilis**: sourcemap frontend hanya dibuat pada build debug; APK release arm64 turun 266 MB -> 12,4 MB, installer NSIS 3,8 MB.
- **Dependensi Rust**: `zip` hanya fitur `deflate`, `qrcode` tanpa default feature, `crc` dihapus (CRC16 QRIS memakai implementasi sendiri).
- **Server LAN**: runtime Tokio dibatasi 2 worker thread (melayani 1-3 klien toko).
- **Android release**: `isShrinkResources` aktif.

---

## [4.0.0] - 2025-01-08

### Added
- **Cek Harga**: Price checker full-page tanpa login — akses dari tombol FAB di halaman Login
- **Auto Update**: Mekanisme update otomatis via GitHub Releases untuk Windows, Linux, dan macOS
- **GitHub Actions**: Multi-OS build workflow (Windows, Linux Intel/Apple Silicon, macOS Intel/Apple Silicon)

### Changed
- **Window Default**: Ukuran 1280×800 (min 900×600), sebelumnya 800×600
- **Version**: Bumped dari 0.1.0 → 4.0.0

### Fixed
- **UserManagement**: `user_id` → `userId` camelCase untuk IPC `set_security_questions` + `get_security_questions_admin`
- **Printer**: Pesan error diperbaiki menjadi "Cetak Struk Gagal. Coba periksa printer dahulu"
- **Search Produk**: 3-tier ranking (exact → prefix → contains) untuk konsistensi `list_produk` dan `list_produk_kasir`

### Performance
- **SearchSelect**: Cap dropdown 100 item (`MAX_VISIBLE_OPTIONS`), stable `pick` via `useCallback`
- **Dashboard**: IPC staggered (8 critical first, `list_produk` deferred), VirtualDataTable overscan 8→3, konstanta dipindah ke module scope
- **Perakitan, HppManagement, MultiHarga, SerialManagement, Promo**: Semua `produkOptions`/`gudangOptions` via `useMemo`, inline `.map()` di JSX diganti memoized vars

### PDF Laporan
- **Kolom No**: Ditambahkan ke tabel dan PDF
- **Alignment Rupiah**: `rupiahPdf()` custom untuk Rp + desimal terpisah, aligned right
- **Word Wrap**: `wrapText()` custom char-based (maxChars=30)
- **Urutan Baris**: PDF mengikuti sort order UI (`sortedPenjualan`)
- **Row Height**: Dynamic `max(11, lines × 6 + 4)` untuk multi-line wrap
- **Column Layout**: `RIGHT_START=margin+75`, `COL_STEP=29`, `modal_rp = modal - 24`, `total_rp = total - 3 - 24`

---

## [0.1.0] - 2024-12-15

### Added
- Initial release
- Kasir/POS dengan multi-SKU, cart, diskon, pajak
- Master data: Produk, Supplier, Pelanggan, Sales, Gudang
- Transaksi: Penjualan, Pembelian, Retur, Transfer
- Keuangan: Hutang/Piutang, Kas, Pengeluaran, Double-entry bookkeeping
- Laporan: Penjualan, Pembelian, Stok, Keuangan
- Printer: ESC/POS thermal printer via USB/COM
- QRIS: Parser + generator
- User Management: Multi-user, role, security questions
- Database: SQLite lokal, backup/restore
- Desktop layout: Sidebar navigation
