# Mikro-Kas

<p align="center">
  <img src="public/logo-banner.png" alt="Mikro-Kas" width="520" />
</p>

<p align="center"><strong>POS offline-first untuk UMKM: kasir, stok, pembelian, penjualan, keuangan, QRIS, laporan, promo, dan operasional toko.</strong></p>

MikroKas adalah aplikasi kasir dan pembukuan UMKM berbasis Tauri v2, React, Vite, Rust, dan SQLite lokal. Aplikasi dirancang offline-first: transaksi, produk, stok, pelanggan, supplier, pembayaran, komisi, dan laporan berjalan menggunakan database lokal tanpa server eksternal.

## Download

**Rilis terbaru: [v4.3.0](https://github.com/Yudhistira-Official/Mikro-Kas/releases/tag/v4.3.0)**

| Platform | Paket | Unduhan |
| --- | --- | --- |
| Windows 10/11 (x64) | Installer (NSIS) | [`mikrokas_4.3.0_x64-setup.exe`](https://github.com/Yudhistira-Official/Mikro-Kas/releases/download/v4.3.0/mikrokas_4.3.0_x64-setup.exe) |
| Linux (x86_64) | AppImage | [`mikrokas_4.3.0_amd64.AppImage`](https://github.com/Yudhistira-Official/Mikro-Kas/releases/download/v4.3.0/mikrokas_4.3.0_amd64.AppImage) |
| Linux (Debian/Ubuntu) | DEB | [`mikrokas_4.3.0_amd64.deb`](https://github.com/Yudhistira-Official/Mikro-Kas/releases/download/v4.3.0/mikrokas_4.3.0_amd64.deb) |
| Linux (Fedora/RHEL) | RPM | [`mikrokas-4.3.0-1.x86_64.rpm`](https://github.com/Yudhistira-Official/Mikro-Kas/releases/download/v4.3.0/mikrokas-4.3.0-1.x86_64.rpm) |
| macOS (Apple Silicon) | DMG | [`mikrokas_4.3.0_aarch64.dmg`](https://github.com/Yudhistira-Official/Mikro-Kas/releases/download/v4.3.0/mikrokas_4.3.0_aarch64.dmg) |
| macOS (Intel) | DMG | [`mikrokas_4.3.0_x64.dmg`](https://github.com/Yudhistira-Official/Mikro-Kas/releases/download/v4.3.0/mikrokas_4.3.0_x64.dmg) |
| Android (arm64-v8a) | APK klien monitoring | [`mikrokas-android-arm64-v8a.apk`](https://github.com/Yudhistira-Official/Mikro-Kas/releases/download/v4.3.0/mikrokas-android-arm64-v8a.apk) |

Tanda tangan `.sig` dan `latest.json` untuk auto-update tersedia di [halaman rilis v4.3.0](https://github.com/Yudhistira-Official/Mikro-Kas/releases/tag/v4.3.0). Catatan perubahan lengkap ada di [CHANGELOG.md](CHANGELOG.md) dan dilampirkan pada halaman rilis.

**Auto-update**: aplikasi desktop memeriksa dan mengunduh pembaruan otomatis dari GitHub Releases.

## Troubleshooting

### Linux AppImage tidak jalan

**Gejala**: Double-click AppImage tidak membuka aplikasi, atau error "FUSE not found"

**Penyebab**: Ubuntu 22.04+ dan distro modern tidak bundle `libfuse2` default.

**Solusi**:

1. **Install FUSE** (rekomendasi):
   ```bash
   sudo apt install libfuse2
   ```

2. **Atau extract manual** (tanpa FUSE):
   ```bash
   chmod +x mikrokas_4.3.0_amd64.AppImage
   ./mikrokas_4.3.0_amd64.AppImage --appimage-extract-and-run
   ```

3. **Atau gunakan DEB/RPM** (native package):
   - DEB: `sudo dpkg -i mikrokas_4.3.0_amd64.deb`
   - RPM: `sudo rpm -i mikrokas-4.3.0-1.x86_64.rpm`

### Windows EXE diblokir SmartScreen

**Gejala**: "Windows protected your PC" saat jalankan installer EXE/MSI

**Penyebab**: Binary unsigned (belum code-signing certificate)

**Solusi**:

1. Klik **"More info"** → **"Run anyway"**
2. Atau bypass via properties:
   - Right-click file → **Properties** → centang **Unblock** → **Apply**
3. **Aman**: build dari source publik GitHub, workflow open, SHA256 verified

### macOS "App is damaged"

**Gejala**: "mikrokas.app is damaged and can't be opened"

**Penyebab**: Gatekeeper block unsigned app

**Solusi**:
```bash
xattr -cr /Applications/mikrokas.app
```

## Uninstall

Menghapus MikroKas secara lengkap (aplikasi + database, user, konfigurasi, cache WebView) memakai skrip di folder [`scripts/uninstall/`](scripts/uninstall/). Data pengguna tidak dihapus oleh uninstaller bawaan agar aman saat auto-update; skrip ini dijalankan manual. **Backup data terlebih dahulu** karena penghapusan permanen. Panduan lengkap: [`docs/UNINSTALL.md`](docs/UNINSTALL.md).

### Tanpa clone repo (langsung paste di terminal)

**Linux / macOS** — buka terminal, paste:

```bash
# cek dulu apa yang akan dihapus
bash <(curl -fsSL https://raw.githubusercontent.com/Yudhistira-Official/Mikro-Kas/v4.3.0/scripts/uninstall/uninstall-mikrokas.sh) --dry-run
# hapus permanen
bash <(curl -fsSL https://raw.githubusercontent.com/Yudhistira-Official/Mikro-Kas/v4.3.0/scripts/uninstall/uninstall-mikrokas.sh) --yes
```

**Windows** — buka **PowerShell** (bukan `cmd`), paste:

```powershell
irm https://raw.githubusercontent.com/Yudhistira-Official/Mikro-Kas/v4.3.0/scripts/uninstall/uninstall-mikrokas.ps1 -OutFile "$env:TEMP\uninstall-mikrokas.ps1"
powershell -NoProfile -ExecutionPolicy Bypass -File "$env:TEMP\uninstall-mikrokas.ps1" -DryRun
powershell -NoProfile -ExecutionPolicy Bypass -File "$env:TEMP\uninstall-mikrokas.ps1" -Yes
```

**Android** (dari PC dengan `adb`, terminal bash/zsh):

```bash
bash <(curl -fsSL https://raw.githubusercontent.com/Yudhistira-Official/Mikro-Kas/v4.3.0/scripts/uninstall/uninstall-mikrokas-android.sh) --dry-run
bash <(curl -fsSL https://raw.githubusercontent.com/Yudhistira-Official/Mikro-Kas/v4.3.0/scripts/uninstall/uninstall-mikrokas-android.sh) --yes
```

> Ganti `v4.3.0` pada URL dengan tag rilis terbaru bila perlu. `--yes` / `-Yes` menghapus permanen; jalankan `--dry-run` / `-DryRun` lebih dulu. Tambahkan `--include-downloads` / `-IncludeDownloads` untuk ikut menghapus artefak Downloads (`mikrokas_log.txt`, `mikrokas_backup_*.db`); tanpa flag tersebut, artefak Downloads dipertahankan.

### Jika sudah punya repo/clone

```powershell
# Windows (PowerShell) — cek dulu, lalu hapus
powershell -ExecutionPolicy Bypass -File scripts\uninstall\uninstall-mikrokas.ps1 -DryRun
powershell -ExecutionPolicy Bypass -File scripts\uninstall\uninstall-mikrokas.ps1 -Yes
# atau double-click scripts\uninstall\uninstall-mikrokas.cmd
```

```bash
# Linux / macOS — cek dulu, lalu hapus
bash scripts/uninstall/uninstall-mikrokas.sh --dry-run
bash scripts/uninstall/uninstall-mikrokas.sh --yes

# Android (adb) — cek dulu, lalu hapus
bash scripts/uninstall/uninstall-mikrokas-android.sh --dry-run
bash scripts/uninstall/uninstall-mikrokas-android.sh --yes
```

## Stack

- Frontend: React + Vite
- Backend: Tauri v2 + Rust
- Database: SQLite lokal pada `app_data_dir`
- Desktop: Tauri desktop layout dengan sidebar
- Server LAN: axum (Rust) dengan WebSocket pada PC Server Kasir, melayani Client PC dan klien Android
- Android: Tauri Android layout (klien Android) dengan empat tab bawah (Ringkasan, Riwayat, Stok, Server) untuk monitoring hanya-baca
- PDF: jsPDF + native viewer/share handoff
- Barcode/QR: ZXing, jsQR, QRIS TLV/CRC parser
- Printer: ESC/POS thermal printer melalui device USB/COM yang tersedia

## Fitur

### Setup Awal dan Perangkat

- **Fase 1 (sebelum login)**: instalasi desktop baru memilih peran **Standalone**, **Server LAN**, atau **Client PC Kasir**. Password admin wajib kuat (minimal 6 karakter, bukan `admin`); nama toko boleh kosong dan akan diisi **Toko Saya**. Client PC memasukkan **Alamat IP Server Kasir** dan **Port**, lalu **Uji Koneksi** sebelum **Mulai Pakai**. Karena sengaja dibuat singkat, pengaturan lain tidak tersedia di wizard ini.
- **Fase 2 (sesudah login)**: kartu **Lengkapi pengaturan toko** pada Dashboard admin berisi enam tautan cepat — Data Perusahaan, Sistem, Setting Nomor, Pengaturan PPN, Jaringan & Perangkat, dan Data User. Kartu dapat ditutup dengan **Tutup Checklist** dan tidak muncul lagi setelahnya.
- **Mode Client/Host di Login**: tombol **Mode** melingkar di atas tombol **Cek Harga** untuk berpindah `standalone` ⇄ `client_pc` sebelum login. Masuk atau keluar mode **Host (Server)** meminta kredensial admin (kecuali instalasi baru). Opsi **Client PC** menampilkan lencana `!` merah bila server belum dikonfigurasi.
- **Cek Harga mengikuti Host**: pada Client PC/Android, daftar harga publik dapat dibaca sebelum login dari Server (hanya-baca).
- **Server LAN**: dari **Pengaturan → Jaringan & Perangkat**, tombol **"Aktifkan Mode Server & Buat QR"** menyalakan Server dan membuat Kode QR sekali klik. Halaman menampilkan alamat IP yang terpakai, Kode QR pairing dengan beberapa alamat kandidat, Token Pairing beserta masa berlakunya, dan jumlah perangkat yang pernah mencoba terhubung. Perangkat yang dicabut tidak lagi tampil di **Perangkat Terhubung**.
- **Client PC Kasir**: data toko, PPN, penomoran, dan user dikelola Server; halaman terkait berstatus **Dikelola oleh Server** (hanya-baca). Pengaturan Sistem untuk printer dan scanner tetap lokal.
- **HP Android**: berperan sebagai **Client Mobile** untuk monitoring langsung. Bila sambungan langsung terputus, layar menampilkan penanda mode polling 15 detik dan tetap memperbarui data otomatis. Data produk dan penjualan diperbarui **realtime** lewat WebSocket dari Host.
- **Realtime Client PC & Android**: Host memancarkan event produk, stok, katalog, dan transaksi melalui `/ws/events`; Dashboard, Produk, Transaksi, Riwayat, dan Monitoring memperbarui diri otomatis tanpa refresh manual. Client PC membaca Dashboard/Riwayat dari Host sebagai sumber data tunggal.
- **Fallback port otomatis**: bila port Server (mis. `25567`) sudah dipakai, Server otomatis memakai port berikutnya (`+1` … `+50`) dan menyimpan port aktif untuk QR/endpoint.
- **Hentikan Server menyeluruh**: stop mematikan Server + tunnel lalu membersihkan proses MikroKas yatim yang masih mendengarkan di port terkait (Windows `netstat`/`tasklist`/`taskkill`; Linux/macOS `lsof`/`ss` + `kill`), tanpa menyentuh proses aplikasi lain.

### Dashboard

- Ringkasan penjualan kotor, retur, penjualan bersih, laba kotor, keuntungan bersih, margin, transaksi, dan pengeluaran.
- Produk terlaris, produk kurang laris, semua produk, tren penjualan, dan transaksi terbaru.
- Filter periode laporan dan sortir kolom berdasarkan header.

### Master Data

- **Daftar Item / Barang**: CRUD produk, multi-SKU per produk (barcode warna/varian berbeda), barcode scan, kategori, supplier, foto, harga jual, harga diskon, stok minimum, satuan multi, dan import/export Excel.
- **Daftar Supplier**: CRUD supplier, kontak WhatsApp, detail supplier, salin link WhatsApp, dan catatan harga supplier per produk.
- **Daftar Pelanggan**: CRUD pelanggan, limit kredit, kontak WhatsApp, detail pelanggan, salin link WhatsApp, dan import CSV.
- **Daftar Sales**: CRUD sales, kode, telepon, email, komisi terutang, histori periode, dan pembayaran komisi.
- **Departemen / Gudang**: CRUD gudang, gudang default, alamat, status aktif, dan kontrol lokasi stok.
- **Point Pelanggan**: nilai rupiah per point, masa berlaku, minimum penukaran, dan simulasi point.
- **Periode Promosi**: Minimum Belanja, Beli X Gratis Y, dan Tebus Murah dengan preview aturan.
- **Harga Multi Level**: kalkulator diskon bertingkat dan pengecekan harga jual produk.

### Kasir dan Penjualan

- Kasir/POS dengan pencarian produk substring (ranked: exact > awalan > mengandung), tampilan kartu/list, cart, perubahan qty, multi-satuan, customer, diskon, pajak, service charge, ongkir, dan total bayar.
- Multi-SKU: scan barcode alternatif tetap menambah produk yang sama ke cart.
- Metode pembayaran Tunai, QRIS, dan Transfer.
- Validasi uang diterima, kembalian, fokus keyboard `End`, dan submit dengan `Enter`.
- Konfirmasi cetak faktur: `Ya, Cetak` atau `Tidak` (simpan tanpa cetak). Jika cetak gagal, transaksi dibatalkan otomatis.
- Keyboard shortcut: Arrow L/R pilih, Enter jalankan, Escape batal. Keluar dari **Mode Kasir** dengan **`Shift + Esc`** (bukan `Ctrl + Esc`, agar tidak membuka launcher Windows).
- Toast sukses dengan aksi **Urungkan** dan shortcut `Ctrl+Z`.
- Reorder transaksi dari riwayat.
- Pesanan penjualan, retur, tukar tambah, dan pengiriman.
- WhatsApp customer/supplier dibuka melalui browser default desktop.

### Pembelian dan Stok

- Pembelian/restock supplier, DP, riwayat pembelian, dan catatan harga supplier.
- Stock opname dengan VirtualDataTable (dinamis), audit penyesuaian, dan export DOCX.
- Riwayat stok.
- Serial number: tambah, status, transaksi terkait, dan hapus.
- HPP FIFO/LIFO: tambah batch stok dan kalkulasi harga pokok.
- Perakitan BOM: daftar BOM, komponen, dan proses perakitan.
- Konsinyasi masuk dan keluar.

### Keuangan dan Akuntansi

- Keuangan toko: pemasukan, pengeluaran, pembelian, retur, dan cashflow.
- Kas dan Cashbox: saldo, mutasi, dan riwayat kas.
- Shift kasir: buka shift, saldo awal, tutup shift, saldo akhir, selisih, dan riwayat.
- Hutang/piutang, jatuh tempo, limit kredit, pembayaran, dan deposit pelanggan.
- Daftar COA, jurnal manual, neraca saldo, dan pemeriksaan jurnal tidak seimbang.
- Komisi sales terutang dan pembayaran komisi.

### QRIS dan Printer

- QRIS dinamis dari QRIS statis merchant.
- Multi profil QRIS dan pemilihan profil aktif.
- Status, konfirmasi manual, expiry, dan riwayat QRIS.
- Cetak struk/struk ESC/POS: layout standar POS (32/80mm), dual-align (label kiri + nominal kanan), garis pemisah, wrap otomatis, UTF-8.
- Lebar kertas otomatis deteksi 58mm (32 char) atau 80mm (48 char).
- Test print menggunakan layout yang sama dengan struk transaksi.
- Desktop mencoba device printer USB/COM umum lintas Windows dan Linux; driver printer tetap diperlukan.

### Pengaturan Toko

- **Profil Perusahaan**: nama toko/perusahaan, alamat, telepon, email, website, NPWP, deskripsi usaha, logo (maks 200 KB), dan QRIS statis (maks 2 MB, lokal).
- **Profil QRIS Pembayaran**: profil QRIS statis multi-merchant untuk perangkat mobile.
- User dan role (admin, kasir, supervisor, inventori), PIN kasir, reset password, dan status user.
- Setting nomor transaksi dan generate nomor transaksi.
- Pengaturan PPN: mode non/include/exclude, tarif, dan kalkulasi preview.
- Hardware POS: printer path, lebar kertas (32/48), scanner HID, customer display.
- Backup/restore database melalui native file picker.
- Maintenance database SQLite.
- Log sistem dengan viewer, refresh, copy, dan export.

## Server Kasir & Klien Android

Satu PC dapat menjadi **Server Kasir**, sementara PC lain atau HP Android menjadi klien yang membaca data toko.

1. **Nyalakan Server** di PC: buka **Pengaturan → Jaringan & Perangkat**, lalu tekan **Aktifkan Mode Server & Buat QR**.
2. **Hubungkan HP**: buka aplikasi Android, pindai Kode QR, atau isi alamat server secara manual.
3. **Akses dari luar jaringan**: pada kartu **Akses Luar Jaringan**, pilih **Cloudflare Quick Tunnel** (gratis, sekali klik) atau isi URL/domain sendiri, lalu buat ulang Kode QR agar memuat alamat HTTPS.
4. **Jika HP tidak bisa tersambung**: tekan **Perbaiki Otomatis** pada kartu Bantuan. Windows akan meminta izin administrator untuk menambahkan aturan firewall.

Kode QR memuat alamat lokal dan alamat online sekaligus, sehingga HP tetap tersambung saat berpindah antara Wi-Fi toko dan data seluler tanpa pairing ulang.

## UX dan Navigasi

- Desktop memakai sidebar berdasarkan kelompok kerja: Utama, Master Data, Pembelian, Penjualan, Perakitan, Konsinyasi, Persediaan, Akuntansi, Laporan, dan Pengaturan.
- Sidebar desktop memiliki pencarian fitur berdasarkan judul dan deskripsi tersembunyi.
- Android memakai empat tab bawah — **Ringkasan**, **Riwayat**, **Stok**, dan **Server** — tanpa menu **Lainnya**. Tampilan monitoring menyediakan status koneksi langsung (WebSocket), polling 15 detik bila koneksi langsung turun, daftar transaksi dan stok menipis, serta detail transaksi; tombol **Putuskan Koneksi** meminta konfirmasi lebih dulu.
- Keyboard shortcut: F1-F10 untuk navigasi halaman, F11 untuk toggle fullscreen.
- VirtualDataTable dengan ukuran baris dinamis (measureElement) agar tidak tumpang tindih.
- Form penting menggunakan modal, label penjelas, preview hasil, empty state, loading state, validasi input, dan toast feedback.
- Operasi CRUD utama menyediakan aksi **Urungkan** pada notifikasi bila backend mendukung reverse operation.
- UI responsif dan mengikuti design token warna MikroKas: violet primary, cyan secondary, amber tertiary, surface putih bersih.

## Keamanan Data

- Database runtime disimpan di private app data melalui `app_data_dir`.
- Database lokal, backup, log runtime, token, credential, private key, keystore, APK/AAB, dan file pribadi tidak boleh masuk repository.
- `.env`, keystore Android, target build, log, dan state agent diabaikan oleh `.gitignore`.
- Password user di-hash di backend.
- Input backend divalidasi dan query database menggunakan parameter.
- Android backup otomatis dinonaktifkan melalui konfigurasi aplikasi.
- Alur LAN hanya tersedia setelah setup awal selesai; pairing dan login melalui LAN ditolak sebelum perangkat siap.
- Identitas sistem operasi perangkat dipakai untuk menentukan rute dan peran; bila pembacaan konfigurasi gagal, aplikasi berhenti dengan aman dan menyediakan tombol **Coba Lagi**.
- Token Pairing hanya disimpan dalam memori aplikasi selama proses pairing, tidak ditulis ke penyimpanan browser atau log.
- Installer Windows menambahkan aturan firewall masuk TCP `8080` untuk jaringan lokal. Bila memakai build portabel atau firewall pihak ketiga, buka port tersebut manual (panduan dan perintah `netsh` tersedia di **Pengaturan → Jaringan & Perangkat**).

## Menjalankan

```bash
npm install
npm run tauri dev
```
Atau dapat mendownload melalui [Releases](https://github.com/Yudhistira-Official/Mikro-Kas/releases/latest)

### Menyiapkan PC Server dan HP Android

1. Selesaikan wizard Fase 1 pada PC: pilih **Server LAN**, isi password admin, lalu **Mulai Pakai**. Masuk sebagai `admin`, lalu gunakan kartu checklist di Dashboard bila ingin mengatur identitas toko, PPN, penomoran, jaringan, atau user.
2. Di PC, buka **Pengaturan → Jaringan & Perangkat → "Aktifkan Mode Server & Buat QR"**. Installer Windows sudah menambahkan aturan firewall masuk TCP `8080`; untuk build portabel gunakan panduan pada halaman tersebut. HP dan PC harus berada di Jaringan Wi-Fi yang sama; hindari Wi-Fi tamu yang memisahkan perangkat.
3. Di HP Android, ikuti panduan awal (boleh dilewati dan dibuka lagi lewat **Lihat Panduan**), lalu pindai Kode QR. Bila kamera tidak tersedia, pilih formulir manual: isi **Alamat IP Server Kasir**, **Port** (bawaan `8080`), dan **Token Pairing**, tekan **Uji Koneksi**, lalu **Hubungkan**.
4. Setelah terhubung, HP menampilkan monitoring pada empat tab bawah. Gunakan **Scan QR Ulang** pada tab **Server** untuk mengganti Kode QR, atau **Putuskan Koneksi** untuk mengakhiri sambungan.

### Menyiapkan Client PC Kasir

1. Pada wizard Fase 1, pilih **Client PC Kasir**, isi **Alamat IP Server Kasir** dan **Port**, tekan **Uji Koneksi**, lalu **Mulai Pakai**.
2. Login memakai akun yang tersedia di Server. Pengaturan toko, PPN, penomoran, dan user bersifat **Dikelola oleh Server**; printer dan scanner tetap diatur lokal melalui **Pengaturan → Sistem**.
3. Bila Server tidak terjangkau, panel **Server tidak terjangkau** menawarkan pemeriksaan alamat IP/Port baru. **Reset Konfigurasi Perangkat** hanya boleh dipakai setelah transaksi lokal selesai tersinkron, kecuali pengguna secara eksplisit memilih untuk membuangnya.

### Host di Tray (Headless) dan CLI

Host dapat berjalan tanpa jendela utama; Server Kasir tetap melayani Client dari system tray.

- **Dari aplikasi:** buka **Pengaturan → Jaringan & Perangkat → Server Kasir**, aktifkan **Jalankan Host di tray (headless)**, lalu jalankan ulang aplikasi. Menutup jendela tidak mematikan proses; menu tray menyediakan **Tampilkan MikroKas**, **Mulai Server**, **Hentikan Server**, dan **Keluar**.
- **Dari baris perintah:** jalankan `mikrokas --headless` (alias `--tray`).
- **Satu instance:** bila Host sudah dinyalakan lewat TUI/terminal, membuka aplikasi desktop akan menempel ke Host itu (jendela instance lama ditampilkan lewat `POST /show`) lalu proses baru keluar — satu database, satu server.

CLI `mikrokas-host` mengontrol Host yang sedang berjalan lewat endpoint lokal `127.0.0.1` bertoken:

```bash
mikrokas-host                    # TUI layar penuh (menu interaktif)
mikrokas-host start              # nyalakan Server; bila aplikasi belum jalan, jalankan mode headless
mikrokas-host start --port 8080  # port yang dipakai bila tersedia; bila bentrok otomatis cari port berikutnya
mikrokas-host status [--json]    # status server + alamat LAN/online
mikrokas-host qr [--ascii]       # QR pairing HP Android (berlaku 5 menit)
mikrokas-host qr --png qr.png    # simpan QR sebagai berkas PNG
mikrokas-host stop               # hentikan Server + tunnel + proses MikroKas yatim di port; aplikasi tetap hidup
mikrokas-host tunnel status|start --mode quick|named|custom|stop|install
```

Menu TUI: **1 Mulai server**, **2 Hentikan server**, **3 Status**, **4 QR pairing**, **5 Keluar**, **6 Tunnel**, **7 Simpan di Tray (Host tetap jalan)**. `Keluar` menutup TUI; `Simpan di Tray` menutup TUI sambil memastikan Host tetap berjalan di tray. Panah atas/bawah + Enter atau angka 1–7.

Bila port Server tersimpan (mis. `25567`) sedang dipakai, Server otomatis mencoba port berikutnya (`+1` … `+50`) dan menyimpan port aktif. QR/endpoint selalu memakai port aktif. `stop` juga membersihkan proses MikroKas yatim yang masih mendengarkan di port terkait (proses non-MikroKas tidak disentuh).

CLI **tidak pernah membuka atau menulis database**: semua aksi dikirim ke aplikasi lewat endpoint kontrol lokal. Satu-satunya penulisan adalah token pairing sementara saat `qr` diminta — sama seperti tombol **Buat / Perbarui QR** di aplikasi; data toko, produk, dan transaksi tidak berubah.

#### Setelah install: `mikrokas-host` sudah di PATH

Installer resmi menaruh `mikrokas-host` di PATH sehingga bisa langsung dipanggil:

- **Windows:** installer NSIS memasang `mikrokas-host.exe` di folder aplikasi dan menambahkan folder itu ke PATH pengguna; uninstall menghapusnya kembali.
- **Linux (.deb/.rpm):** binary terpasang di `/usr/bin/mikrokas-host`. AppImage tidak mengubah PATH global — panggil lewat path absolut di dalam AppImage atau gunakan `.deb`/`.rpm`.
- **macOS:** unduh `mikrokas-cli.pkg` dari halaman rilis; paket ini membuat symlink `/usr/local/bin/mikrokas-host` ke dalam `mikrokas.app`.

```bash
mikrokas-host start|stop|status|qr
```

Terminal yang sudah terbuka sebelum instalasi perlu **ditutup lalu dibuka lagi** (Windows: buka Command Prompt/PowerShell baru; macOS/Linux: buka terminal/login baru) agar PATH baru terbaca. Jika perintah tetap tidak dikenali, periksa PATH pengguna dan pastikan folder instalasi ada di dalamnya.

## Struktur Project

```text
MikroKas/
├── public/
│   ├── logo-banner.png
│   └── logo-header.png
├── src/
│   ├── components/
│   │   ├── VirtualDataTable.jsx
│   │   ├── BarcodeScanner.jsx
│   │   ├── DropZoneImport.jsx
│   │   ├── PinGate.jsx
│   │   ├── RupiahInput.jsx
│   │   ├── PageKit.jsx
│   │   └── desktop/Sidebar.jsx
│   ├── hooks/useToast.jsx
│   ├── layouts/
│   │   ├── DesktopLayout.jsx
│   │   ├── MobileLayout.jsx
│   │   └── usePlatform.js
│   ├── pages/
│   │   ├── Dashboard.jsx
│   │   ├── Transaksi.jsx
│   │   ├── Produk.jsx
│   │   ├── Customer.jsx
│   │   ├── Supplier.jsx
│   │   ├── SalesKomisi.jsx
│   │   ├── Gudang.jsx
│   │   ├── Pembelian.jsx
│   │   ├── Pengiriman.jsx
│   │   ├── TukarTambah.jsx
│   │   ├── Konsinyasi.jsx
│   │   ├── SerialManagement.jsx
│   │   ├── HppManagement.jsx
│   │   ├── Perakitan.jsx
│   │   ├── Shift.jsx
│   │   ├── Cashbox.jsx
│   │   ├── Akuntansi.jsx
│   │   ├── Deposit.jsx
│   │   ├── Laporan.jsx
│   │   ├── StockOpname.jsx
│   │   ├── RiwayatStok.jsx
│   │   ├── Riwayat.jsx
│   │   ├── RiwayatPembelian.jsx
│   │   ├── NomorTransaksi.jsx
│   │   ├── PajakSetting.jsx
│   │   ├── Sistem.jsx
│   │   ├── TokoSetup.jsx
│   │   ├── Profile.jsx
│   │   ├── BackupRestore.jsx
│   │   └── ...
│   ├── styles/global.css
│   ├── utils/ipc.js
│   ├── utils/printerSettings.js
│   ├── utils/windowMode.js
│   └── App.jsx
├── src-tauri/
│   ├── migrations/
│   │   ├── 001_init.sql
│   │   ├── 041_produk_sku.sql
│   │   └── ...
│   ├── src/commands/
│   │   ├── produk_cmd.rs
│   │   ├── transaksi_cmd.rs
│   │   ├── printer_cmd.rs
│   │   ├── hardware_cmd.rs
│   │   └── ...
│   ├── src/models/
│   │   └── produk.rs
│   ├── src/db.rs
│   └── src/lib.rs
├── package.json
└── README.md
```

## Lisensi

MIT License
