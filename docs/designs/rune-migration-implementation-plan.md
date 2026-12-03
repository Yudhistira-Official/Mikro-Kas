# Design Doc & Rencana Implementasi: Migrasi Mikro-Kas ke Rune

Dokumen ini melengkapi [PRD](../prd/rune-migration-prd.md) dan [Arsitektur](../architecture/rune-migration-architecture.md) dengan struktur modul konkret dan paket kerja terisolasi yang siap di-review **Goldfish Reviewer** dan dieksekusi **Orchestrator** secara paralel.

## 1. Struktur Workspace & Modul Target

```text
Mikro-Kas/
├── Cargo.toml                         # Workspace root + Rune git pin & [patch.crates-io]
├── crates/
│   ├── mikrokas-core/                 # Pure Rust business logic + SQLite (0 dependensi Tauri/UI)
│   │   ├── Cargo.toml
│   │   ├── migrations/                # 001..043 (+ opsional 044_app_settings_and_promo.sql)
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── context.rs             # AppContext (Db, Auth, data_dir)
│   │       ├── db.rs                  # init_db + 43 migrasi idempoten
│   │       ├── logger.rs
│   │       ├── models/                # 13 file model eksisting (1:1)
│   │       ├── qris/                  # crc16, parser + rqrr image decoder
│   │       ├── export/                # pdf.rs (printpdf), xlsx.rs (rust_xlsxwriter), docx.rs
│   │       └── services/              # 42 modul eksisting dari commands/*.rs tanpa #[tauri::command]
│   ├── mikrokas-ui/                   # Seluruh UI Rune + headless test suite
│   │   ├── Cargo.toml
│   │   ├── assets/                    # Font Inter, LogoLauncher.png, ikon SVG
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── theme.rs               # Token POS Flat Light + helper style
│   │       ├── router.rs              # Enum Route, RoleGuard, page_catalog
│   │       ├── state.rs               # AppState, worker bridge, Latest<T> search
│   │       ├── scanner.rs             # USB/HID keyboard wedge detector (<= 50ms)
│   │       ├── components/            # 16 komponen bersama (PageKit, VirtualTable, RupiahInput, dll)
│   │       ├── layouts/               # DesktopLayout, Sidebar, CustomerDisplayWindow
│   │       └── pages/                 # 43+ modul halaman (1 file/submodul per halaman)
│   └── mikrokas-app/                  # Binary desktop entrypoint + window management
│       ├── Cargo.toml
│       └── src/main.rs
└── docs/                              # PRD, Architecture, Design Doc
```

## 2. Aturan Kontrak Antar-Lapisan

1. **Tanpa `tauri` di `mikrokas-core`**: `mikrokas-core/Cargo.toml` dilarang mencantumkan crate `tauri*`. Semua fungsi menerima `&AppContext` dan mengembalikan `Result<T, String>` (atau error enum terstruktur yang mengimplementasikan `Display`).
2. **UI Thread Non-Blocking**: Tidak ada pemanggilan `rusqlite`, `std::fs::write`, `serialport`, `calamine`, atau `printpdf` langsung di dalam fungsi `view()` atau event handler sinkron; semuanya lewat `WorkerClient` async + `Waker`.
3. **Key Stabil untuk Headless Testing**: Setiap kontrol interaktif utama (tombol aksi, input form, baris tabel, item sidebar, modal konfirmasi) wajib diberi `.key("...")` yang deterministik agar dapat diuji otomatis di `headless_runtime`.
4. **Komentar & Konvensi Kode**: Mengikuti `AGENTS.md` proyek (dokumentasi fungsi, parameter, return, side effects, dan komentar blok algoritma FIFO/LIFO, PPN, double-entry).

---

## Detailed Implementation Plan

Rencana dibagi menjadi **7 Gelombang (Wave 0 s.d. Wave 6)**. Paket kerja (WP) di dalam gelombang yang sama memiliki batas file terpisah sehingga Orchestrator dapat menugaskannya secara paralel ke `Worker Coder` dan `Frontend Designer` menggunakan `git worktree` terpisah.

### Wave 0 — Fondasi Workspace & Pinning Rune (Berurutan / Prerequisite)
- **WP-0.1: Bootstrap Cargo Workspace & Verifikasi Build Rune** *(Worker Coder)*
  - **File**: `Cargo.toml` (root), `crates/mikrokas-core/Cargo.toml`, `crates/mikrokas-ui/Cargo.toml`, `crates/mikrokas-app/Cargo.toml`, `crates/mikrokas-app/src/main.rs`.
  - **Tugas**:
    - Konfigurasi workspace dengan `rune` & `rune-kit` dipin ke rev `dbfc7869880af260e2f6dae7f88ab215ce962c00` beserta seluruh `[patch.crates-io]`.
    - Aktifkan feature `native-file-dialog` pada `rune`.
    - Buat jendela minimal "Mikro-Kas" yang dapat jalan live dan headless.
  - **Verifikasi**: `cargo check --workspace` & `cargo test -p mikrokas-ui headless_smoke`.

### Wave 1 — Ekstraksi 100% Backend ke `mikrokas-core` (Paralel 3 WP)
- **WP-1.1: Core Context, DB, Migrations, Logger, Models & QRIS** *(Worker Coder)*
  - **File**: `crates/mikrokas-core/src/{lib.rs,context.rs,db.rs,logger.rs}`, `crates/mikrokas-core/migrations/*`, `crates/mikrokas-core/src/models/*`, `crates/mikrokas-core/src/qris/*`.
  - **Tugas**:
    - Pindahkan `db.rs`, `logger.rs`, 43 migrasi SQL (+ migrasi 044 jika Opsi A Keputusan #3 disetujui), 13 modul `models/`, dan `qris/`.
    - Tambahkan fungsi decode QRIS dari byte gambar menggunakan `rqrr` + `image` (pengganti `jsqr`).
  - **Verifikasi**: `cargo test -p mikrokas-core db_migrations qris`.

- **WP-1.2: Migrasi 38 Modul Pure-State Services** *(Worker Coder)*
  - **File**: `crates/mikrokas-core/src/services/*.rs` (kecuali 4 modul AppHandle).
  - **Tugas**:
    - Pindahkan 38 modul dari `src-tauri/src/commands/` ke `services/`, ganti `tauri::State<'_, DbState>` & `AuthState` menjadi `&AppContext`, hapus atribut `#[tauri::command]`.
    - Pertahankan seluruh signature domain, validasi role, transaksi SQLite, dan perilaku 1:1.
  - **Verifikasi**: `cargo test -p mikrokas-core services`.

- **WP-1.3: Migrasi 4 Modul File/OS + Engine Export PDF & XLSX** *(Worker Coder)*
  - **File**: `crates/mikrokas-core/src/services/{file_svc.rs,log_svc.rs,produk_svc.rs,toko_svc.rs}`, `crates/mikrokas-core/src/export/{mod.rs,pdf.rs,xlsx.rs}`.
  - **Tugas**:
    - Ganti `AppHandle::path().app_data_dir()` dengan `ctx.data_dir`.
    - Pisahkan aksi "buka file di OS" agar mengembalikan `PathBuf` ke UI untuk dieksekusi via Rune `Tx::open_path`.
    - Implementasi generator PDF A4 (`printpdf`) dengan paritas layout terhadap `Laporan.jsx` (`jspdf`) dan generator XLSX (`rust_xlsxwriter`) dengan paritas header `BARCODE1..4` terhadap `Produk.jsx`.
  - **Verifikasi**: `cargo test -p mikrokas-core export_pdf export_xlsx file_ops`.

### Wave 2 — Design System, App Shell, Router & 16 Komponen Bersama (Paralel 3 WP)
- **WP-2.1: Theme POS Flat Light, Router, RoleGuard & DesktopLayout/Sidebar** *(Frontend Designer)*
  - **File**: `crates/mikrokas-ui/src/{theme.rs,router.rs}`, `crates/mikrokas-ui/src/layouts/{mod.rs,desktop.rs,sidebar.rs}`.
  - **Tugas**:
    - Terjemahkan token `global.css` + font Inter + `LogoLauncher.png`.
    - Implementasi 10 seksi sidebar collapsible + kotak pencarian cepat `page_catalog` + `RoleGuard` 4 peran.
  - **Verifikasi**: `cargo test -p mikrokas-ui layout_sidebar_roles`.

- **WP-2.2: Komponen Data & Form Bersama** *(Frontend Designer)*
  - **File**: `crates/mikrokas-ui/src/components/{mod.rs,page_kit.rs,virtual_table.rs,search_select.rs,rupiah_input.rs,date_field.rs,toast.rs,pin_gate.rs}`.
  - **Tugas**:
    - Bangun `PageShell`, `DataPanel`, `InfoNote`, formatter `rupiah`, `VirtualDataTable` (berbasis `rune-kit` Table/virtual_rows), `SearchSelect` (Combobox), `RupiahInput`, `DateField`, `ToastHost`, `PinGate`.
  - **Verifikasi**: `cargo test -p mikrokas-ui components_gallery_headless`.

- **WP-2.3: Worker Bridge, Hardware Scanner HID, DropZone, QrisScanner & SignaturePad** *(Worker Coder)*
  - **File**: `crates/mikrokas-ui/src/{state.rs,scanner.rs}`, `crates/mikrokas-ui/src/components/{drop_zone.rs,qris_scanner.rs,signature_pad.rs}`.
  - **Tugas**:
    - Bangun `WorkerClient` (dedicated thread + `Waker`) dan helper `Latest<T>`.
    - Implementasi `HardwareScanner` (inter-keystroke `<= 50ms`, min 3 char, `Enter`).
    - Implementasi `DropZoneImport` (file drop `.xlsx`), `QrisScanner` (`FileDialogs` + `rqrr`), dan `SignaturePad` (Rune Canvas + ekspor PNG).
  - **Verifikasi**: `cargo test -p mikrokas-ui scanner_wedge signature_pad`.

### Wave 3 — Alur Inti POS: Auth, Dashboard, Kasir, Customer Display & Shift (Paralel 3 WP)
- **WP-3.1: Login, Bootstrap Admin, Lupa Password & Dashboard** *(Frontend Designer + Worker Coder)*
  - **File**: `crates/mikrokas-ui/src/pages/{login.rs,dashboard.rs}`.
  - **Tugas**: Paritas 1:1 `Login.jsx` (termasuk security questions & bootstrap admin) dan `Dashboard.jsx` (kartu ringkasan, grafik penjualan harian, produk terlaris, transaksi terbaru).
  - **Verifikasi**: `cargo test -p mikrokas-ui e2e_login_dashboard`.

- **WP-3.2: Halaman Kasir (`/transaksi`) & Cek Harga** *(Worker Coder + Frontend Designer)*
  - **File**: `crates/mikrokas-ui/src/pages/{transaksi.rs,cek_harga.rs}`.
  - **Tugas**: Paritas 1:1 `Transaksi.jsx` — mode card/list, pencarian real-time (`Latest`), reset search pasca-Enter, USB barcode scanner, multi-satuan, diskon bertingkat, PPN, metode bayar (Tunai, QRIS dinamis + QR render, Hutang, Deposit), PIN gate, cetak struk ESC/POS, dan sinkronisasi state ke Customer Display.
  - **Verifikasi**: `cargo test -p mikrokas-ui e2e_kasir_checkout`.

- **WP-3.3: Customer Display Multi-Window & Manajemen Shift** *(Worker Coder)*
  - **File**: `crates/mikrokas-ui/src/layouts/customer_display.rs`, `crates/mikrokas-ui/src/pages/shift.rs`.
  - **Tugas**: Jendela sekunder Rune untuk Customer Display (tema gelap `#101318`, daftar item + total real-time) dan halaman Shift (buka/tutup shift + cash box count sheet pecahan uang).
  - **Verifikasi**: `cargo test -p mikrokas-ui e2e_shift_customer_display`.

### Wave 4 — Master Data & Pembelian/Penjualan (Paralel 4 WP)
- **WP-4.1: Produk, Multi-Harga & Promo** *(Frontend Designer + Worker Coder)*
  - **File**: `crates/mikrokas-ui/src/pages/{produk.rs,multi_harga.rs,promo.rs}`.
  - **Tugas**: CRUD produk lengkap (foto, multi-satuan, SKU, BARCODE1-4, import CSV/XLSX drag-drop, export template/data XLSX), harga bertingkat, dan aturan promo.
- **WP-4.2: Customer, Supplier, Sales Komisi, Gudang & Point** *(Frontend Designer)*
  - **File**: `crates/mikrokas-ui/src/pages/{customer.rs,supplier.rs,sales_komisi.rs,gudang.rs,point.rs}`.
  - **Tugas**: Paritas 1:1 seluruh halaman Master Data relasional termasuk import CSV customer, catatan harga supplier, dan buka tautan eksternal (`Tx::open_url`).
- **WP-4.3: Pembelian, Riwayat Pembelian & Hutang-Piutang** *(Worker Coder)*
  - **File**: `crates/mikrokas-ui/src/pages/{pembelian.rs,riwayat_pembelian.rs,hutang_piutang.rs}`.
  - **Tugas**: Order pembelian + DP, histori pembelian, dan manajemen cicilan/jatuh tempo hutang-piutang.
- **WP-4.4: Pesanan, Retur, Tukar Tambah & Pengiriman** *(Worker Coder)*
  - **File**: `crates/mikrokas-ui/src/pages/{pesanan.rs,retur.rs,tukar_tambah.rs,pengiriman.rs}`.
  - **Tugas**: Pre-order + DP ke kasir, retur penjualan (stok & kas otomatis), trade-in, dan ongkir pengiriman.
- **Verifikasi Wave 4**: `cargo test -p mikrokas-ui wave4_master_trade`.

### Wave 5 — Persediaan Lanjutan, Perakitan, Konsinyasi, Akuntansi & Laporan (Paralel 3 WP)
- **WP-5.1: Stock Opname (DOCX), Riwayat Stok (Reversal), Serial & HPP FIFO/LIFO** *(Worker Coder)*
  - **File**: `crates/mikrokas-ui/src/pages/{stock_opname.rs,riwayat_stok.rs,serial.rs,hpp.rs}`.
  - **Tugas**: Paritas 1:1 opname fisik + ekspor DOCX, audit & reversal penyesuaian stok, pelacakan IMEI/serial, dan batch/simulasi HPP.
- **WP-5.2: Perakitan (BOM) & Konsinyasi** *(Worker Coder)*
  - **File**: `crates/mikrokas-ui/src/pages/{perakitan.rs,konsinyasi.rs}`.
  - **Tugas**: Resep komponen BOM + produksi rakitan, serta konsinyasi masuk/keluar & settlement.
- **WP-5.3: Keuangan, Kas, Cashbox, Deposit, Akuntansi (COA/Jurnal), Laporan (PDF/CSV) & Riwayat Penjualan** *(Frontend Designer + Worker Coder)*
  - **File**: `crates/mikrokas-ui/src/pages/{keuangan.rs,kas.rs,cashbox.rs,deposit.rs,akuntansi.rs,laporan.rs,riwayat.rs}`.
  - **Tugas**: Seluruh modul akuntansi & keuangan, ekspor PDF A4 & CSV laporan, serta riwayat penjualan (detail nota, cetak ulang, edit, hapus, reorder ke kasir).
- **Verifikasi Wave 5**: `cargo test -p mikrokas-ui wave5_inventory_accounting`.

### Wave 6 — Pengaturan Sistem, Paritas Visual Headless & Cutover (Paralel 2 WP + Final Gate)
- **WP-6.1: Seluruh Halaman Pengaturan & Diagnostik** *(Worker Coder)*
  - **File**: `crates/mikrokas-ui/src/pages/{users.rs,profile.rs,sistem.rs,nomor_transaksi.rs,pajak.rs,backup_restore.rs,database_maintenance.rs,log.rs,advanced.rs}`.
  - **Tugas**: Manajemen user/PIN, data toko + logo + profil QRIS, deteksi hardware printer/serial + mode jendela + factory reset (verifikasi password), penomoran nota, PPN, backup/restore via `FileDialogs`, VACUUM/REINDEX, dan log viewer.
- **WP-6.2: Suite Uji Paritas End-to-End, Snapshot PNG & Pembersihan Legacy** *(Worker Coder + Frontend Designer)*
  - **File**: `crates/mikrokas-ui/tests/parity_suite.rs`, penghapusan opsional `src/`, `src-tauri/`, `package.json` setelah verifikasi lulus.
  - **Tugas**:
    - Uji buka database produksi/sampel dari Mikro-Kas v4.0 Tauri langsung di binary Rune.
    - Render PNG headless seluruh rute utama pada resolusi `1280x800` dan `1920x1080` untuk audit visual 1:1.
    - Uji hardware nyata (printer thermal 58mm/80mm & USB barcode scanner).

### Perintah Verifikasi Standar (CI / Lokal Windows)
```powershell
# 1. Cek kompilasi seluruh workspace
cargo check --workspace

# 2. Jalankan seluruh unit & integration test domain + migrasi + export
cargo test -p mikrokas-core

# 3. Jalankan seluruh headless UI test & parity suite (tanpa perlu jendela GUI)
cargo test -p mikrokas-ui

# 4. Lint ketat
cargo clippy --workspace --all-targets

# 5. Build binary release native
cargo build --release -p mikrokas-app
```