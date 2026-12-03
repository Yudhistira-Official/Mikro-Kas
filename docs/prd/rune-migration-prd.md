# PRD: Migrasi Mikro-Kas v4.0 (Tauri + React) ke Rune (Native Rust UI)

## 1. Ringkasan & Problem Statement

Mikro-Kas v4.0 saat ini berjalan di atas Tauri v2 + React 19 (19.636 baris JS/JSX/CSS, 46 halaman, 16 komponen bersama) dengan backend Rust + SQLite (12.632 baris Rust, 42 modul command, 216 endpoint IPC, 43 file migrasi SQL).

Migrasi ke **Rune** (`https://github.com/anomalyco/rune`, framework UI native Rust berbasis GPU/wgpu + Taffy + Parley) bertujuan menggantikan seluruh lapisan WebView/React/IPC dengan antarmuka Rust native yang tetap mempertahankan **paritas fungsional dan visual 1:1** terhadap aplikasi asli.

### Masalah yang Diselesaikan
- Menghilangkan overhead WebView, serialisasi JSON IPC antara frontend dan backend, serta duplikasi toolchain (Node.js/Vite/npm + Cargo).
- Menyatukan seluruh kode bisnis, database SQLite, hardware POS (printer thermal ESC/POS, scanner barcode HID/serial), ekspor dokumen (PDF, XLSX, DOCX), dan antarmuka pengguna dalam satu bahasa (Rust).
- Mengaktifkan pengujian UI otomatis tanpa jendela (headless PNG render, inspeksi pohon elemen, dan simulasi input) bawaan Rune.

## 2. Tujuan (Goals)

1. **Paritas 1:1 Fitur & Alur Kerja**: Seluruh 46 halaman/rute, 10 seksi navigasi sidebar, 4 peran pengguna (`admin`, `supervisor`, `kasir`, `inventori`), dan seluruh 216 operasi bisnis bekerja identik dengan Mikro-Kas v4.0.
2. **Kompatibilitas Database 100%**: Menggunakan skema SQLite yang sama persis (43 migrasi `001_init.sql` s.d. `043_toko_qris_foto.sql`) sehingga file `mikrokas.db` dari versi Tauri dapat langsung dibuka tanpa kehilangan data.
3. **Paritas Visual & UX**: Mempertahankan palet warna POS Flat Light (`#3B82F6` primary, `#F8FAFC` surface, `#1E293B` text, `#10B981` income, `#EF4444` error, `#F59E0B` warning), tipografi Inter, mode Kasir cepat, pintasan keyboard, dan dukungan Customer Display.
4. **Zero-Regression Hardware POS**: Printer thermal 58mm (32 kolom) / 80mm (48 kolom) via `serialport`/OS spooler, scanner barcode USB/HID (keyboard wedge <= 50ms), dan pembacaan gambar QRIS tetap berfungsi penuh.

## 3. Non-Goals (Eksplisit di Luar Cakupan Awal)

- Tidak mengubah aturan bisnis, rumus pajak PPN, metode HPP FIFO/LIFO, struktur jurnal akuntansi double-entry, atau format penomoran transaksi.
- Tidak melakukan redesain visual besar-besaran (perubahan estetika ditunda hingga paritas 1:1 tercapai).
- Tidak membangun backend cloud/sinkronisasi server baru (tetap offline-first SQLite lokal).
- Tidak memigrasikan sistem auto-updater (`tauri-plugin-updater`) pada fase awal sebelum mekanisme distribusi binary Rune ditetapkan.

## 4. Inventaris Paritas 1:1 (Baseline Mikro-Kas v4.0)

### 4.1 Peran & Hak Akses (`permissions.js`)

| Role | Akses Halaman |
| --- | --- |
| `admin` | Penuh (semua rute termasuk `/users`, `/toko`, `/nomor-transaksi`, `/pajak`, `/backup-restore`, `/database-maintenance`, factory reset) |
| `supervisor` | Semua rute operasional kecuali rute khusus `admin` |
| `kasir` | `/`, `/transaksi`, `/shift`, `/riwayat`, `/laporan`, `/sistem`, `/profile` |
| `inventori` | `/`, `/produk`, `/gudang`, `/pembelian`, `/riwayat-pembelian`, `/stock-opname`, `/riwayat-stok`, `/serial`, `/hpp`, `/sistem`, `/profile` |

### 4.2 Matriks 46 Halaman & 10 Seksi Navigasi

| Seksi | Rute | Halaman Asli (`src/pages/`) | Fungsi Utama |
| --- | --- | --- | --- |
| Auth & Khusus | `/login` | `Login.jsx` | Login user, bootstrap default admin, lupa password (security questions) |
| Auth & Khusus | `/customer-display` | `CustomerDisplay.jsx` | Layar sekunder pelanggan (daftar item & total belanja real-time) |
| Auth & Khusus | `/advanced` | `AdvancedModules.jsx` | Diagnostik kesiapan modul backend Phase 1-5 |
| Auth & Khusus | `/qris`, `/qris-setup`, `/qris-profil` | `Qris.jsx`, `TokoSetup.jsx` | Mode mobile QRIS dinamis & setup profil QRIS |
| Utama | `/` | `Dashboard.jsx` | Ringkasan penjualan, profit, grafik harian, produk terlaris, transaksi terbaru |
| Utama | `/transaksi` | `Transaksi.jsx` | POS Kasir: cari/scan barcode, keranjang, diskon bertingkat, PPN, multi-satuan, tunai/QRIS/hutang/deposit, cetak struk, PIN gate, mode card/list |
| Master Data | `/produk` | `Produk.jsx` | CRUD item/barang, SKU, multi-barcode (BARCODE1-4), foto produk, import CSV/XLSX, export template/data XLSX, filter stok menipis |
| Master Data | `/customer` | `Customer.jsx` | CRUD pelanggan, limit kredit, riwayat belanja, import CSV, buka WhatsApp/URL |
| Master Data | `/supplier` | `Supplier.jsx` | CRUD supplier, catatan harga supplier |
| Master Data | `/sales-komisi` | `SalesKomisi.jsx` | CRUD sales & kalkulasi komisi penjualan |
| Master Data | `/gudang` | `Gudang.jsx` | Manajemen departemen/gudang & lokasi penyimpanan |
| Master Data | `/point` | `PointPelanggan.jsx` | Program loyalitas & penukaran poin pelanggan |
| Master Data | `/promo` | `Promo.jsx` | Aturan promo (minimal belanja, beli X gratis Y, tebus murah) |
| Master Data | `/multi-harga` | `MultiHarga.jsx` | Harga jual bertingkat per level/pelanggan/qty |
| Pembelian | `/pembelian` | `Pembelian.jsx` | Order pembelian ke supplier + DP, update stok & batch HPP |
| Pembelian | `/riwayat-pembelian` | `RiwayatPembelian.jsx` | Histori & detail transaksi pembelian |
| Pembelian | `/hutang-piutang` | `HutangPiutang.jsx` | Hutang supplier, piutang pelanggan, jatuh tempo, pembayaran cicilan |
| Penjualan | `/pesanan` | `Pesanan.jsx` | Pesanan pelanggan (pre-order) + DP, konversi ke checkout kasir |
| Penjualan | `/retur` | `Retur.jsx` | Retur penjualan, penyesuaian stok & kas otomatis |
| Penjualan | `/tukar-tambah` | `TukarTambah.jsx` | Transaksi trade-in barang lama & selisih harga |
| Penjualan | `/pengiriman` | `Pengiriman.jsx` | Data pengiriman barang & ongkos kirim |
| Penjualan | `/shift` | `Shift.jsx` | Buka/tutup shift kasir, lembar hitung pecahan uang (cash box count sheet) |
| Perakitan | `/perakitan` | `Perakitan.jsx` | Bill of Materials (BOM) & perakitan produk dari komponen |
| Konsinyasi | `/konsinyasi` | `Konsinyasi.jsx` | Barang konsinyasi masuk & keluar serta settlement |
| Persediaan | `/stock-opname` | `StockOpname.jsx` | Hitung stok fisik vs sistem, simpan selisih massal, ekspor DOCX berita acara |
| Persediaan | `/riwayat-stok` | `RiwayatStok.jsx` | Audit trail penyesuaian stok, pencarian, dan fitur reversal |
| Persediaan | `/serial` | `SerialManagement.jsx` | Pelacakan nomor serial / IMEI per unit produk |
| Persediaan | `/hpp` | `HppManagement.jsx` | Batch stok masuk & simulasi HPP metode FIFO / LIFO |
| Akuntansi | `/keuangan` | `Keuangan.jsx` | Ringkasan pemasukan & pengeluaran per periode |
| Akuntansi | `/kas` | `Kas.jsx` | Pencatatan kas masuk/keluar manual |
| Akuntansi | `/cashbox` | `Cashbox.jsx` | Saldo laci kas, mutasi, dan pecahan uang |
| Akuntansi | `/akuntansi` | `Akuntansi.jsx` | Chart of Accounts (COA), jurnal double-entry, neraca/cek saldo |
| Akuntansi | `/deposit` | `Deposit.jsx` | Saldo prabayar pelanggan (top-up, pemakaian, histori) |
| Laporan | `/laporan` | `Laporan.jsx` | Laporan penjualan, inventori, laba rugi, ekspor CSV & PDF A4 |
| Laporan | `/riwayat` | `Riwayat.jsx` | Histori penjualan, detail nota, cetak ulang, edit, hapus, reorder ke kasir |
| Pengaturan | `/users` | `UserManagement.jsx` | CRUD user, role, reset password, PIN kasir |
| Pengaturan | `/toko` | `Profile.jsx` | Identitas toko, logo, foto, lebar kertas struk, profil QRIS |
| Pengaturan | `/sistem` | `Sistem.jsx` | Mode jendela (windowed/fullscreen), deteksi printer & serial scanner, factory reset |
| Pengaturan | `/nomor-transaksi` | `NomorTransaksi.jsx` | Prefix, digit, dan periode reset counter nomor nota |
| Pengaturan | `/pajak` | `PajakSetting.jsx` | Mode PPN (include/exclude/non) dan tarif persentase |
| Pengaturan | `/backup-restore` | `BackupRestore.jsx` | Backup file SQLite ke lokasi pilihan & restore dengan validasi |
| Pengaturan | `/database-maintenance` | `DatabaseMaintenance.jsx` | Integrity check, VACUUM, REINDEX SQLite |
| Pengaturan | `/log` | `Log.jsx` | Lihat, salin, dan ekspor log diagnostik aplikasi |
| Utilitas | (Komponen/Modal) | `CekHarga.jsx` | Cek harga cepat via barcode/pencarian |

### 4.3 Komponen UI Bersama (16 Komponen)
- `DesktopLayout`, `Sidebar` (collapsible + pencarian menu cepat via `pageCatalog`), `PageKit` (`PageShell`, `DataPanel`, `InfoNote`, formatter `rupiah`), `VirtualDataTable` (daftar panjang tervirtualisasi), `SearchSelect` (combobox pencarian), `RupiahInput` (input angka dengan pemisah ribuan), `DateField`, `PinGate` (modal verifikasi PIN kasir), `DropZoneImport` (drag-and-drop XLSX), `QrisScanner` (upload & decode gambar QRIS), `SignaturePad` (kanvas tanda tangan), `ErrorBoundary`, `LogoMark`, `useToast` (notifikasi toast), `useHardwareScanner` (USB HID wedge).

## 5. Edge Cases & Risiko Kritis

1. **Kompatibilitas Data Lama**: File `mikrokas.db` eksisting harus terbuka tanpa error migrasi; setiap `ensure_column` di `db.rs` harus tetap dijalankan idempoten.
2. **State `localStorage` Lama**: Aturan promo di `Promo.jsx` sebelumnya disimpan di `localStorage` browser, bukan SQLite. Jika tidak dimigrasikan ke tabel/file Rust, aturan promo akan hilang saat pindah ke Rune.
3. **Penggantian Library JS-Only**:
   - `jspdf` (`Laporan.jsx`) harus diganti generator PDF murni Rust agar output A4 tetap rapi dan mendukung tabel multi-halaman.
   - `xlsx` (`Produk.jsx` export/template) harus diganti writer XLSX murni Rust (`rust_xlsxwriter`).
   - `jsqr` (`QrisScanner.jsx`) harus diganti decoder QR murni Rust (`rqrr` + `image`).
4. **Dukungan Android / Kamera**: Versi Tauri memiliki `MobileLayout.jsx`, `PdfOpenerPlugin.kt`, dan `BarcodeScanner.jsx` berbasis Android `ACTION_IMAGE_CAPTURE`. Rune saat ini pre-release dengan kematangan utama di Desktop (Windows/macOS/Linux); migrasi Android memerlukan keputusan eksplisit dari pemilik proyek (lihat Dokumen Arsitektur).
5. **Performa UI Thread Rune**: Rune memperingatkan pada debug build jika event handler memblokir > 8ms. Semua query SQLite berat, import XLSX, pembuatan PDF, dan komunikasi serial printer wajib dijalankan di background worker (`rune::Latest` / thread pool).

## 6. Kriteria Penerimaan (Acceptance Criteria)

- [ ] Aplikasi Rune dapat dikompilasi dan dijalankan di Windows (`x86_64-pc-windows-msvc`) tanpa dependensi Node.js/WebView2.
- [ ] Seluruh 43 migrasi SQLite dan 216 operasi domain berjalan lulus uji unit & integrasi pada crate `mikrokas-core`.
- [ ] Seluruh halaman target dapat diakses sesuai matriks role (`admin`, `supervisor`, `kasir`, `inventori`) dan lolos uji headless render Rune (tanpa overflow layout, teks terpotong tak sengaja, atau panic).
- [ ] Alur end-to-end Kasir (scan/cari produk -> tambah keranjang -> diskon + PPN -> pembayaran tunai/QRIS -> cetak struk / update Customer Display -> tercatat di Riwayat & Laporan) terverifikasi 1:1.
- [ ] Backup/Restore DB, Import/Export XLSX, Export PDF Laporan, Export DOCX Stock Opname, dan Decode Gambar QRIS bekerja penuh di Rust native.