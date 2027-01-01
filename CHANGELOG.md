# Changelog

All notable changes to MikroKas will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [4.3.0] - 2027-01-01

### Added
- **Pertanyaan keamanan wajib saat setup awal**: wizard setup awal meminta 1–3 pertanyaan keamanan untuk admin agar fitur **Lupa Password** langsung berfungsi setelah instalasi.
- **Skrip uninstall bersih lintas platform**: skrip di `scripts/uninstall/` (Windows PowerShell/CMD, Linux/macOS, Android via adb) beserta panduan `docs/UNINSTALL.md`.

### Fixed
- **Reset password tanpa pertanyaan keamanan**: `verify_security_answers_internal` menolak reset password saat user belum memiliki pertanyaan keamanan atau jawaban kosong.
- **Input login**: username dan password memakai functional state update sehingga ketikan tidak hilang.
- **Mode LAN**: tombol **Lupa Password?** disembunyikan di mode LAN karena alur reset membaca database lokal.

## [4.2.0] - 2026-12-17

### Added
- **Mode Client/Host di layar Login**: tombol Mode melingkar di atas tombol Cek Harga untuk berpindah `standalone` ⇄ `client_pc` bebas sebelum login; masuk/keluar mode **Host (Server)** meminta kredensial admin (atau langsung pada instalasi baru). Opsi **Client PC** menampilkan lencana `!` merah bila server belum dikonfigurasi.
- **Cek Harga mengikuti Host**: daftar harga publik (`GET /api/catalog/public`) dapat dibaca Client PC/Android sebelum login, hanya-baca, dengan pembatasan laju dan penolakan akses tunnel/non-LAN.
- **Host headless dan tray**: mode `--headless`/`--tray` menjalankan Server Kasir tanpa jendela utama; menu tray menyediakan Tampilkan MikroKas, Mulai Server, Hentikan Server, dan Keluar.
- **CLI `mikrokas-host` + TUI**: `start`, `stop`, `status`, `qr`, `tunnel status|start|stop|install`, serta menu TUI layar penuh (Mulai/Hentikan Server, Status, QR Pairing, Tunnel, Simpan di Tray, Keluar). Installer resmi memasang `mikrokas-host` ke PATH (Windows NSIS, Linux deb/rpm, macOS `mikrokas-cli.pkg`).
- **Endpoint kontrol lokal**: `127.0.0.1` bertoken di `host_control.json` (izin 0600) untuk kontrol aman dari CLI/TUI tanpa membuka SQLite langsung.
- **QR terminal ringkas**: `mikrokas-host qr` memakai blok setengah Unicode ANSI (`qr2term`) yang tetap dapat dipindai; Kode QR memuat alamat LAN, Tailscale, dan Cloudflare Tunnel.
- **Kontrol Cloudflare Tunnel di CLI/TUI**: memulai/menghentikan/memasang tunnel langsung dari terminal, dengan pilihan Quick/Named/Custom seperti di GUI.
- **Realtime data dan penjualan**: Host memancarkan event produk, stok, katalog, dan transaksi lewat WebSocket `/ws/events`; Client PC dan APK Android memperbarui Produk, Transaksi, Dashboard, Riwayat, dan Monitoring otomatis tanpa refresh manual. Host menyediakan endpoint penjualan (`/api/sales/transactions`, `/api/sales/riwayat`, `/api/sales/dashboard`) sebagai sumber data tunggal.
- **Fallback port otomatis**: bila port Server (mis. `25567`) sedang dipakai, Server otomatis mencoba port berikutnya (`+1` … `+50`), menyimpan port aktif, dan memakai port itu pada QR serta endpoint.
- **Hentikan Server menyeluruh**: stop mematikan Server + tunnel lalu membersihkan proses MikroKas yatim yang masih mendengarkan di port terkait (termasuk port yang sempat bentrok). Windows memakai `netstat`/`tasklist`/`taskkill`, Linux/macOS memakai `lsof`/`ss` + `kill`; proses non-MikroKas tidak disentuh.
- **Desktop menempel ke Host yang sudah jalan**: membuka aplikasi desktop saat Host sudah dinyalakan TUI/terminal akan meminta instance lama menampilkan jendela (`POST /show`) lalu proses baru keluar, sehingga satu DB, satu Server, dan tidak ada instance ganda.
- **Redesign Jaringan & Perangkat dan Mobile Client**: tampilan baru hasil Stitch untuk Jaringan & Perangkat, Login, Pairing, dan Dashboard mobile yang lebih responsif; perangkat yang dicabut tidak lagi muncul di daftar Perangkat Terhubung.
- **APK release hemat ukuran**: profil release Rust (`strip`, LTO, `opt-level = "z"`, `panic = "abort"`) dan Gradle minify/shrinkResources menghasilkan APK arm64-v8a ±13 MB (sebelumnya 264 MB debug).
- **Perbaikan mobile**: input URL Cloudflare, pairing ulang yang idempoten, round-robin gagal-over LAN/Tailscale/Cloudflare, dan perbaikan kilatan jendela headless.

### Changed
- **Shortcut keluar mode Kasir** diganti dari `Ctrl + Esc` menjadi **`Shift + Esc`** agar tidak bentrok dengan launcher Windows; teks toast ikut diperbarui.
- **Guard mode Server**: perintah/tray/endpoint `/start` menolak menyalakan Server saat mode bukan `server`, dan error server lama (`last_lan_error`) dibersihkan/disembunyikan di Client PC/Standalone.
- **Client PC membaca data Host**: Dashboard dan Riwayat di Client PC memakai data Host; Riwayat bersifat hanya-baca di Client PC.
- **Hak akses WebSocket realtime**: `/ws/events` mengizinkan `admin`, `supervisor`, dan `kasir`.

### Fixed
- **Error `os error 10048` saat mulai Server**: tidak lagi gagal permanen saat port bentrok; Server pindah ke port tersedia dan QR/status mengikuti port aktif.
- **Control file basi**: CLI/TUI menyingkirkan `host_control.json` lama yang tidak merespons sebelum menjalankan Host baru.
- **QR pairing**: selalu memakai port Server yang benar-benar aktif, bukan hanya nilai tersimpan.
- **Daftar perangkat**: perangkat yang dicabut/di-revoke tidak lagi tampil di Perangkat Terhubung.
- **Build & stabilitas**: penanganan token kontrol constant-time, `default-run` binari, dan perbaikan review build host/headless.

## [4.1.1] - 2026-12-11

### Changed
- **Identitas visual baru**: logo Mikro-Kas versi terbaru dipakai di README dan ikon aplikasi (Windows, Linux, macOS, dan Android) sehingga tampilan seragam di semua platform.

## [4.1.0] - 2026-12-10

### Added
- **Panduan awal Android**: instalasi baru menampilkan panduan berbahasa Indonesia yang bisa dilewati, dibuka lagi lewat **Lihat Panduan**, dan tidak muncul ulang pada HP yang sudah terpasang. Langkah pertama mengarahkan ke PC: **Pengaturan → Jaringan & Perangkat → "Aktifkan Mode Server & Buat QR"**.
- **Pairing QR dengan tujuh keadaan**: pemindaian kamera memiliki batas waktu 8 detik, tombol **Scan Ulang**, status verifikasi dengan waktu berjalan, dan tombol **Batal**. Kamera tidak lagi berhenti permanen setelah pembacaan gagal.
- **Formulir pairing manual**: **Alamat IP Server Kasir**, **Port**, dan **Token Pairing** tersedia sebagai alternatif kamera, lengkap dengan **Uji Koneksi** yang tidak menyimpan data dan **Hubungkan**. Token tidak disimpan di penyimpanan browser atau log.
- **Pemeriksaan banyak alamat IP**: HP mencoba hingga empat alamat kandidat dari Kode QR secara paralel dan mencocokkan identitas Server. Server lama yang belum mengirim identitas memerlukan konfirmasi eksplisit sebelum tersambung.
- **Pesan kegagalan yang spesifik**: alamat yang gagal dicoba, Server salah, token kedaluwarsa, dan batas percobaan terlalu banyak kini dijelaskan satu per satu. Batas 429 menampilkan hitungan mundur dan arahan bila Kode QR harus dibuat ulang.
- **Aktivasi Server sekali klik**: tombol **"Aktifkan Mode Server & Buat QR"** di **Pengaturan → Jaringan & Perangkat** mengaktifkan Server LAN, menyalakan layanan, lalu membuat Kode QR dalam satu alur.
- **Urutan alamat IP LAN**: alamat Wi-Fi utama didahulukan, adapter virtual dan VPN ditempatkan di urutan belakang, sehingga HP fisik lebih mudah menjangkau PC Server.
- **Catatan koneksi masuk**: halaman Jaringan & Perangkat menampilkan jumlah alamat perangkat yang pernah menghubungi Server sejak Kode QR terakhir dibuat, plus panduan firewall dan isolasi Wi-Fi.
- **Aturan firewall Windows**: installer NSIS menambahkan aturan masuk TCP `8080` untuk jaringan lokal saat instalasi dan menghapusnya saat uninstall. Tidak ada perintah PowerShell yang dijalankan aplikasi saat berjalan.
- **Checklist setup Fase 2**: kartu **Lengkapi pengaturan toko** muncul pada Dashboard admin setelah setup awal, berisi enam tautan cepat (Data Perusahaan, Sistem, Setting Nomor, Pengaturan PPN, Jaringan & Perangkat, Data User) dan tombol **Tutup Checklist**.
- **Pemulihan Client PC offline**: panel **Server tidak terjangkau** menampilkan jumlah transaksi yang menunggu sinkronisasi secara hanya-baca. **Reset Konfigurasi Perangkat** menolak menghapus transaksi yang belum selesai dikirim kecuali pengguna mengonfirmasi penghapusan secara eksplisit.
- **Tujuh keadaan monitoring Android**: tampilan mencakup pemuatan awal, WebSocket langsung, polling 15 detik saat koneksi langsung turun, daftar transaksi kosong, stok kosong, detail transaksi, dan tab **Server** dengan konfirmasi sebelum memutus koneksi.
- **Akses dari luar jaringan (Cloudflare Tunnel)**: halaman **Jaringan & Perangkat** dapat mengaktifkan **Cloudflare Quick Tunnel** (gratis, sekali klik, alamat HTTPS otomatis) atau **Named Tunnel / URL kustom** milik sendiri. Tombol **Pasang Cloudflare Tunnel** mengunduh biner resmi sekali, lalu berubah menjadi **Sudah Terpasang**.
- **Kode QR berisi alamat lokal dan online**: satu Kode QR memuat alamat LAN dan alamat HTTPS sekaligus, sehingga HP tetap tersambung saat berpindah dari Wi-Fi toko ke data seluler.
- **Perpindahan alamat otomatis**: aplikasi berpindah sendiri antara alamat LAN dan alamat online saat jaringan berubah, tanpa pairing ulang. Koneksi langsung (WebSocket) juga ikut menyesuaikan, termasuk melalui HTTPS.
- **Perbaikan firewall sekali klik**: tombol **Perbaiki Otomatis** menambahkan aturan Windows Firewall untuk port aktif dengan permintaan izin administrator (UAC). Bila aturan sudah ada, tombol menampilkan status **Jaringan Siap**. Di Linux/macOS tersedia catatan singkat, dan perintah manual tetap bisa disalin untuk pengguna tingkat lanjut.
- **Ringkasan Android selengkap Dashboard PC**: tab **Ringkasan** kini menampilkan sembilan angka utama (Penjualan Kotor, Penjualan Bersih, Laba Kotor, Keuntungan Bersih, Retur, Pengeluaran, Transaksi, Rata-rata per transaksi, Margin), daftar **Produk Terlaris**, dan **Transaksi Terakhir** yang bisa diketuk untuk melihat detail.

### Changed
- **Setup awal desktop Fase 1**: lebih ringkas — peran dapat dipilih dan dikembangkan, password admin wajib kuat, nama toko opsional dengan nilai awal **Toko Saya**, dan alamat IP/Port Client PC disimpan bersamaan dengan selesainya setup. Kegagalan menyalakan port Server kini menawarkan **Coba Nyalakan Lagi** dan **Buka Jaringan & Perangkat** tanpa mengulang setup.
- **Pengaturan pada Client PC**: **Data Perusahaan**, **Pengaturan PPN**, **Setting Nomor**, dan **Data User** menjadi hanya-baca dengan penanda **Dikelola oleh Server**. **Sistem** tetap bisa diatur lokal untuk printer dan scanner PC setempat.
- **Navigasi Android**: hanya empat tab bawah — **Ringkasan**, **Riwayat**, **Stok**, dan **Server** — tanpa menu geser dan tanpa tombol kembali ke mode Standalone. Rute berikut identitas sistem operasi perangkat, bukan ukuran jendela.
- **Pemeriksaan perangkat saat start**: bila konfigurasi perangkat gagal dibaca atau tidak merespons dalam 10 detik, aplikasi menampilkan layar hambat dengan tombol **Coba Lagi** alih-alih memakai pengaturan standar.
- **Reset pabrik**: mengembalikan perangkat ke setup awal dan mencabut sesi serta perangkat yang terpasang, tetapi mempertahankan identitas Server agar koneksi yang sudah ada tidak terputus.
- **Log aplikasi**: log sesi sebelumnya dipindahkan ke `mikrokas_log.prev.txt` sebelum log aktif dibuat, sehingga jejak kegagalan pairing tidak hilang saat aplikasi dibuka ulang.
- **Aksesibilitas**: kontras teks memenuhi WCAG AA, sasaran sentuh minimal 44 px, dan animasi mengikuti preferensi **prefers-reduced-motion**.
- **Halaman Jaringan & Perangkat dirapikan**: kartu-kartu kini tersusun berdampingan, bahasa petunjuk dibuat lebih sederhana untuk pengguna awam, dan penjelasan panjang dipindah ke bagian **Pelajari lebih lanjut**.
- **Tampilan HP dibuat lebih ringkas**: tombol dan kolom isian berukuran wajar, layar pairing, login, dan setup muat tanpa perlu menggulir, sementara daftar panjang menggulir di dalam areanya sendiri.
- **Waktu tunggu jaringan lebih longgar**: pemeriksaan Server memakai batas 8 detik dan permintaan data 15 detik, serta berhenti menunggu begitu satu alamat yang sehat ditemukan.

### Fixed
- **Endpoint LAN sebelum setup selesai**: Server menolak pairing dan login dengan status `503` sampai setup awal selesai; kata sandi bawaan juga ditolak untuk login melalui LAN.
- **Sesi Client PC**: hak akses dan status pengguna diperiksa ulang terhadap Server saat tersambung kembali, sehingga pengguna yang dinonaktifkan atau diturunkan perannya tidak tetap masuk.
- **Ukuran unggahan logo**: logo toko dibatasi 200 KB agar sesuai dengan batas sinkronisasi katalog. Gambar QRIS statis tetap 2 MB dan hanya disimpan lokal.
- **Koneksi HP tertahan "terlalu lama"**: aturan firewall bawaan tidak lagi dibatasi hanya ke subnet lokal, sehingga Tailscale, hotspot, dan jaringan berbeda tidak lagi diblokir diam-diam.
- **Angka Rata-rata dan Margin pada Android** kini memakai basis **Penjualan Bersih** seperti Dashboard PC, sehingga nilainya selalu sama.
- **Kontras dan keterbacaan**: teks kecil pada tampilan HP dinaikkan ukurannya, tidak lagi terpotong elipsis, dan kontras memenuhi WCAG AA.

---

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
