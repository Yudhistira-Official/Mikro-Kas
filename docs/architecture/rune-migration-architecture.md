# Arsitektur Teknis: Migrasi Mikro-Kas ke Rune

## 1. Ringkasan Arsitektur Target

Arsitektur target memisahkan aplikasi menjadi tiga crate Rust dalam satu Cargo Workspace agar seluruh logika bisnis Mikro-Kas v4.0 dapat dipakai ulang 1:1 tanpa ketergantungan Tauri, sementara lapisan UI dibangun murni di atas **Rune** (`rune` + `rune-kit`).

```mermaid
flowchart TD
    App["mikrokas-app (Binary Entrypoint & Multi-Window Shell)"] --> UI["mikrokas-ui (Views, Router, Theme, Components, Headless Tests)"]
    App --> Core["mikrokas-core (Domain Logic, 42 Service Modules, 43 SQLite Migrations)"]
    UI --> Rune["rune + rune-kit (GPU Renderer, Taffy Layout, Parley Text, FileDialogs)"]
    UI --> Worker["Async DB & I/O Worker Thread (rune::Latest + mpsc)"]
    Worker --> Core
    Core --> SQLite["rusqlite (mikrokas.db)"]
    Core --> HW["Hardware & Export (serialport, qrcode, rqrr, calamine, rust_xlsxwriter, printpdf, zip)"]
```

### Temuan Kritis dari Audit Kode Asli
Dari 42 modul command Rust (`12.632 LOC`, `216 #[tauri::command]`) di `src-tauri/src/commands/`:
- **38 modul** hanya bergantung pada `tauri::State<'_, DbState>` dan `tauri::State<'_, AuthState>`. Tidak ada ketergantungan UI/WebView sama sekali.
- Hanya **4 modul** (`file_cmd.rs`, `log_cmd.rs`, `produk_cmd.rs`, `toko_cmd.rs`) yang memanggil `tauri::AppHandle` atau `tauri_plugin_opener` — itupun hanya untuk mengambil `app_data_dir()` dan membuka file di OS.
- Implikasi: Dengan mengganti `tauri::State` menjadi struct konteks murni `AppContext { db: Arc<Mutex<Connection>>, auth: Arc<Mutex<Option<AuthUser>>>, data_dir: PathBuf }`, **100% logika bisnis dan 43 migrasi SQLite dapat dipindahkan ke `mikrokas-core` tanpa menulis ulang rumus bisnis.**

---

## 2. Pemetaan 1:1 Komponen Tauri/React ke Rune/Rust

| Lapisan / Fitur Asli (Tauri + React) | Pengganti Target (Rune + Rust) | Catatan Paritas & Risiko |
| --- | --- | --- |
| Tauri IPC (`invoke`) | Pemanggilan fungsi langsung ke `mikrokas-core` via background worker | Nol serialisasi JSON; tipe struct Rust dipakai langsung di UI |
| React Router v7 (46 rute) | Enum `Route` + `RouterState` di `mikrokas-ui` + `RoleGuard` | Mendukung history stack, guard role (`admin`/`supervisor`/`kasir`/`inventori`), dan redirect |
| `DesktopLayout` + `Sidebar` | `rune-kit` (`PaneState`, `Sidebar`, `Toolbar`) + kotak pencarian `pageCatalog` | Mendukung collapse/expand, 10 seksi, dan navigasi keyboard |
| `@tanstack/react-virtual` (`VirtualDataTable`) | `rune-kit` `Table` / `.virtual_rows(..)` | Hanya merender baris yang terlihat; mendukung ribuan produk & transaksi tanpa lag |
| `SearchSelect` | `rune-kit` `Combobox` / `PopupList` | Filter case-insensitive + navigasi Arrow Up/Down + Enter + Escape |
| `PageKit`, Form, Modal, Toast | `rune-kit` (`Card`, `Field`, `TextInput`, `Select`, `Dialog`, `Toast`, `Switch`, `Button`) | Aksesibilitas AccessKit & focus trap bawaan |
| `RupiahInput`, `DateField`, `PinGate` | Custom widget komposit di `mikrokas-ui::components` | Validasi input angka ribuan Indonesia (`Rp 1.000`) & modal PIN 4-6 digit |
| `SignaturePad` (`<canvas>`) | Rune Canvas handler (`.on_drag` + vector strokes) + ekspor PNG via `tiny-skia`/`image` | Menggunakan `tx.live_only()` agar coretan halus tanpa re-layout penuh |
| `useHardwareScanner.js` (USB HID) | Global `AppSpec::on_key` interceptor | Buffer karakter dengan jeda `<= 50ms`, panjang `>= 3`, akhiran `Enter` |
| `CustomerDisplay.jsx` | Multi-window native Rune (jendela kedua baca state keranjang/transaksi) | Tidak perlu polling `localStorage` tiap 1 detik; update reaktif langsung |
| `@tauri-apps/plugin-dialog` & `plugin-fs` | Rune `FileDialogs::native()` (`native-file-dialog`) + `std::fs` | Jangan pernah panggil `block_on` di UI thread; jalankan di executor async |
| `@tauri-apps/plugin-opener` | Rune `Tx::open_path`, `Tx::reveal_path`, `Tx::open_url` | Dijalankan di background STA worker Windows (`ShellExecuteW`) |
| `DropZoneImport.jsx` | Rune native file drop (`examples/drop-files`) | Mendukung drop `.xlsx` langsung ke jendela Produk |
| `jspdf` (`Laporan.jsx`) | Crate Rust `printpdf` (atau `krilla`) di `mikrokas-core::export::pdf` | Output PDF A4 multi-halaman untuk laporan penjualan, stok, dan laba rugi |
| `xlsx` (`Produk.jsx` template/export) | Crate Rust `rust_xlsxwriter` di `mikrokas-core::export::xlsx` | Import XLSX sudah di Rust via `calamine`; export kini juga 100% Rust |
| `jsqr` (`QrisScanner.jsx`) | Crate Rust `rqrr` + `image` di `mikrokas-core::qris` | Decode gambar PNG/JPG QRIS lokal tanpa WebView/Canvas |
| `localStorage` (preferensi & Promo) | SQLite `app_settings` + `promo_rules` (lihat Keputusan Arsitektur #3) | Menghilangkan ketergantungan storage browser |

---

## 3. Strategi Pinning & Build Rune

Rune berstatus pre-release (`dev` branch, tidak pernah di-rewrite). Berdasarkan dokumentasi resmi Rune (`crates/rune/README.md`):
- Pin commit revisi `dev` yang sama persis untuk `rune`, `rune-kit`, dan seluruh tabel `[patch.crates-io]` di root `Cargo.toml` workspace (karena Cargo tidak mewarisi `[patch.crates-io]` dari dependensi).
- Baseline commit yang diverifikasi saat penyusunan dokumen: `dbfc7869880af260e2f6dae7f88ab215ce962c00`.
- Daftar patch wajib di workspace root `Cargo.toml`: `winit`, `sctk-adwaita`, `parley_engine`, `wgpu-hal`, `naga`, `accesskit_windows`, `accesskit_macos`, `accesskit_atspi_common`.
- Toolchain Windows yang direkomendasikan: `x86_64-pc-windows-msvc` (Visual Studio C++ Build Tools). Hindari GNU toolchain kecuali binutils MSYS2 terpasang di `PATH`.
- Profil debug workspace wajib mengatur `debug = "line-tables-only"` (dan `debug = false` untuk dependency crates) sesuai rekomendasi Rune agar RAM kompilasi tetap ringan.

---

## 4. Model State, Threading & Performa UI (< 8ms Budget)

Rune memperingatkan jika event handler atau `poll()` memblokir UI thread > 8ms. Oleh karena itu:
1. **UI State (`AppState`)** berada sepenuhnya di UI thread dan hanya berisi data siap render (snapshot daftar produk, keranjang aktif, form state, modal state, toast queue).
2. **Background Service Worker**:
   - Pencarian cepat (search produk di Kasir, filter pelanggan, combobox) memakai `rune::Latest<T>` dengan debounce 50-80ms sehingga hasil pencarian lama otomatis dibatalkan.
   - Mutasi DB, import XLSX, generate PDF/DOCX, backup/restore SQLite, dan cetak ESC/POS dikirim lewat channel ke dedicated worker thread yang memegang `AppContext`, lalu membangunkan UI lewat Rune `Waker` saat selesai.
3. **Zero-Stall Printer & Serial**: Deteksi port serial (`serialport`) dan pencetakan struk tidak pernah memblokir render frame kasir.

---

## 5. Desain Sistem & Token Visual (Paritas POS Flat Light)

Palet `src/styles/global.css` dipetakan langsung ke modul `mikrokas-ui::theme` dengan sRGB blending (default Rune, cocok dengan browser):
- **Primary**: `#3B82F6` (container `#2563EB`, fixed `#EFF6FF`, border `#BFDBFE`)
- **Surface**: `#F8FAFC` (app bg), `#FFFFFF` (card/panel), `#F1F5F9` (container), `#E2E8F0` (border/dim)
- **Text**: `#1E293B` (primary), `#475569` (variant), `#64748B` (secondary), `#94A3B8` (outline)
- **Semantic**: Income `#10B981`, Expense/Error `#EF4444` (`#FEE2E2` container), Warning `#F59E0B`, Secondary Cyan `#14B8A6`
- **Tipografi**: Font Inter (dibundel di assets agar konsisten di Windows/macOS/Linux), skala 24px/20px/16px/14px/12px.

---

## 6. Strategi Pengujian & Verifikasi Paritas 1:1

1. **Core Parity Tests (`mikrokas-core`)**: Unit & integration test SQLite in-memory/temp untuk seluruh 43 migrasi dan 216 service functions (transaksi jual/beli, diskon bertingkat, PPN include/exclude/non, HPP FIFO/LIFO, double-entry COA, stock opname DOCX, import/export XLSX, QRIS CRC16 + decode, PDF generation).
2. **Headless UI Tests (`mikrokas-ui`)**: Menggunakan `App::new(spec).headless_runtime((1280.0, 800.0), Env::new(false, 1.0))`:
   - Uji navigasi tiap role (`admin`, `supervisor`, `kasir`, `inventori`).
   - Simulasi input keyboard & klik tombol berdasarkan `.key(..)` pada alur kritis (Login -> Buka Shift -> Transaksi Kasir + Barcode Scanner -> Checkout -> Riwayat -> Laporan).
   - Verifikasi `accessibility_json()` dan tidak adanya layout collapse (`0 pt` scroll viewport).
   - Render PNG snapshot headless untuk inspeksi visual paritas terhadap versi Tauri.

---

## 7. Keputusan Arsitektur (Perlu Konfirmasi Pemilik Proyek)

Sebelum fase coding dimulai oleh Orchestrator, ada **3 keputusan arsitektur** yang perlu dipilih:

### Keputusan 1: Struktur Repositori & Strategi Migrasi
- **Opsi A (Direkomendasikan): Cargo Workspace in-place di repo `Mikro-Kas`**
  - *Mekanisme*: Tambahkan `Cargo.toml` workspace di root dengan `crates/mikrokas-core`, `crates/mikrokas-ui`, `crates/mikrokas-app`. Folder `src/` dan `src-tauri/` tetap dipertahankan sementara sebagai referensi 1:1 hingga semua wave lolos uji paritas, baru dihapus pada Wave akhir.
  - *Trade-off*: Memudahkan perbandingan 1:1 side-by-side dan riwayat git tetap utuh. Risiko kecil: repo sementara lebih besar karena dua frontend berdampingan.
- **Opsi B: Repositori baru terpisah (`Mikro-Kas-Rune`)**
  - *Mekanisme*: Salin `src-tauri/src` & `migrations` ke repo baru.
  - *Trade-off*: Repo bersih sejak hari pertama, tetapi riwayat git terputus dan sinkronisasi jika ada hotfix di versi Tauri menjadi manual.
- **Opsi C: Big-bang replace (langsung hapus `src/` dan `src-tauri/`)**
  - *Mekanisme*: Timpa langsung saat inisialisasi.
  - *Trade-off*: Risiko tinggi kehilangan referensi visual/perilaku 1:1 selama proses migrasi 46 halaman.

### Keputusan 2: Cakupan Platform Target (Desktop vs Android Mobile)
- **Opsi A (Direkomendasikan): Desktop-First 1:1 (Windows/macOS/Linux)**
  - *Mekanisme*: Migrasi penuh seluruh 43 rute desktop, Customer Display multi-window, printer thermal, HID barcode scanner, dan export dokumen di Rune. Rute mobile-only (`/qris`, `/qris-setup`, `/qris-profil`) dan `BarcodeScanner` kamera Android ditunda ke Fase 2 (atau tetap memakai build Tauri Android).
  - *Trade-off*: Cepat stabil, risiko teknis rendah karena Rune matang di desktop. Kekurangan: belum menggantikan APK Android di rilis pertama.
- **Opsi B: Desktop + Android Rune Sekaligus**
  - *Mekanisme*: Port `MobileLayout` + bangun bridge JNI khusus untuk kamera Android (`ACTION_IMAGE_CAPTURE`) dan PDF `FileProvider` di atas Rune Android.
  - *Trade-off*: Satu codebase untuk semua platform, namun risiko jadwal dan stabilitas tinggi karena dukungan Android di Rune masih tahap eksperimental.

### Keputusan 3: Penyimpanan State Lokal (`localStorage` Lama & Aturan Promo)
- **Opsi A (Direkomendasikan): Migrasi ke SQLite (`044_app_settings_and_promo.sql`)**
  - *Mekanisme*: Tambah migrasi 044 yang membuat tabel `app_settings` (key-value untuk `window_mode`, `kasirView`, `produkView`, `pembelianView`, `kasirMode`, `printerPath`) dan tabel `promo_rules` (minimal belanja, beli X gratis Y, tebus murah).
  - *Trade-off*: Satu sumber kebenaran, otomatis ikut ter-backup dan ter-restore bersama database toko. Perubahan kecil: menambah 1 migrasi backward-compatible (tabel baru saja, tidak mengubah tabel lama).
- **Opsi B: File JSON lokal (`preferences.json`) di `app_data_dir`**
  - *Mekanisme*: Simpan seluruh key lama ke file JSON terpisah dari SQLite.
  - *Trade-off*: Tidak menambah migrasi DB sama sekali, tetapi aturan promo tidak ikut ter-backup saat user menjalankan fitur Backup Database.