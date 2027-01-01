# Uninstall MikroKas (Pembersihan Lengkap)

Dokumen ini menjelaskan cara menghapus MikroKas secara lengkap, termasuk data
pengguna yang tersimpan di komputer atau perangkat Android.

> **PERINGATAN: PENGHAPUSAN BERSIFAT PERMANEN.**
> Database MikroKas berisi akun user, password hash, pertanyaan keamanan,
> token/sesi LAN, data toko, produk, transaksi, pengaturan, dan konfigurasi
> printer. Backup data melalui menu **Backup** di aplikasi terlebih dahulu bila
> data masih mungkin dibutuhkan. File backup yang Anda simpan sendiri tidak
> dihapus oleh skrip ini.

## Cara cepat tanpa clone repo

Salin dan tempel perintah berikut langsung di terminal (tidak perlu clone
repo). URL dipatok ke tag rilis `v4.3.0`; ganti `v4.3.0` dengan tag rilis
terbaru bila perlu. Jalankan mode dry-run lebih dulu, lalu mode `--yes` /
`-Yes` untuk menghapus permanen.

### Linux / macOS

```bash
# cek dulu apa yang akan dihapus
bash <(curl -fsSL https://raw.githubusercontent.com/Yudhistira-Official/Mikro-Kas/v4.3.0/scripts/uninstall/uninstall-mikrokas.sh) --dry-run
# hapus permanen
bash <(curl -fsSL https://raw.githubusercontent.com/Yudhistira-Official/Mikro-Kas/v4.3.0/scripts/uninstall/uninstall-mikrokas.sh) --yes
```

### Windows (PowerShell)

Buka **PowerShell** (bukan `cmd`), lalu paste:

```powershell
irm https://raw.githubusercontent.com/Yudhistira-Official/Mikro-Kas/v4.3.0/scripts/uninstall/uninstall-mikrokas.ps1 -OutFile "$env:TEMP\uninstall-mikrokas.ps1"
powershell -NoProfile -ExecutionPolicy Bypass -File "$env:TEMP\uninstall-mikrokas.ps1" -DryRun
powershell -NoProfile -ExecutionPolicy Bypass -File "$env:TEMP\uninstall-mikrokas.ps1" -Yes
```

### Android (adb dari PC)

```bash
bash <(curl -fsSL https://raw.githubusercontent.com/Yudhistira-Official/Mikro-Kas/v4.3.0/scripts/uninstall/uninstall-mikrokas-android.sh) --dry-run
bash <(curl -fsSL https://raw.githubusercontent.com/Yudhistira-Official/Mikro-Kas/v4.3.0/scripts/uninstall/uninstall-mikrokas-android.sh) --yes
```

Tambahkan `--include-downloads` / `-IncludeDownloads` untuk ikut menghapus
artefak Downloads.

## Mengapa ada skrip terpisah?

Uninstaller bawaan Windows (NSIS) sengaja **tidak** menghapus data aplikasi.
Tauri auto-update menjalankan uninstaller versi lama sebelum memasang versi
baru; jika uninstaller menghapus data, setiap pembaruan otomatis akan
menghapus database pengguna.

Skrip di folder `scripts/uninstall/` disediakan untuk pengguna yang
ingin membersihkan **semua** jejak MikroKas secara eksplisit. Skrip ini
dijalankan manual dan tidak dipanggil oleh installer maupun auto-update.

## Lokasi data MikroKas

Identifier aplikasi Tauri: `com.yudhis.mikrokas` (nama produk
`mikrokas`). Android memakai `applicationId com.yudhis.mikrokas`.

| Platform | Data / konfigurasi | Cache / WebView | Lainnya |
| --- | --- | --- | --- |
| Linux | `~/.local/share/com.yudhis.mikrokas`, `~/.config/com.yudhis.mikrokas` | `~/.cache/com.yudhis.mikrokas` | `~/.local/share/applications/mikrokas.desktop`, `/tmp/mikrokas` |
| macOS | `~/Library/Application Support/com.yudhis.mikrokas` | `~/Library/Caches/com.yudhis.mikrokas` | `~/Library/WebKit/com.yudhis.mikrokas`, `~/Library/Logs/com.yudhis.mikrokas`, `~/Library/Preferences/com.yudhis.mikrokas.plist`, `/Applications/mikrokas.app` |
| Windows | `%APPDATA%\com.yudhis.mikrokas` | `%LOCALAPPDATA%\com.yudhis.mikrokas` (termasuk WebView2 `EBWebView`) | Folder instalasi di `%LOCALAPPDATA%\mikrokas`, `%LOCALAPPDATA%\Programs\mikrokas`, atau `%ProgramFiles%\mikrokas`; shortcut; registry; aturan firewall |
| Android | Data privat aplikasi (database, user, WebView) di penyimpanan internal | Data WebView aplikasi | Penyimpanan publik: `/sdcard/Download/` (hanya artefak MikroKas tertentu bila opt-in) |

Isi `mikrokas.db` (beserta `mikrokas.db-wal` dan
`mikrokas.db-shm`): tabel user/akun, `app_runtime_config`
(mode, setup, sesi/token LAN, device secret), pertanyaan keamanan, toko,
produk, transaksi, pengaturan, `hardware_settings`, dan printer.
Di folder data juga ada `mikrokas_log.txt`,
`mikrokas_log.prev.txt`, `product_photos/`,
`store_photos/`, dan `bin/cloudflared` (atau
`cloudflared.exe`).

Folder cache berisi `exports/` (PDF laporan dan
`mikrokas_backup_*.db`). WebView localStorage (mode window per user,
preferensi tampilan, aturan promo, log error) berada di direktori data
WebView sehingga ikut terhapus ketika folder data/cache dihapus.

### Path legacy yang ikut dibersihkan

Skrip juga mencoba membersihkan folder lama/non-identifier bila ada:
`~/.local/share/mikrokas`, `~/.config/mikrokas`,
`~/.cache/mikrokas`, `%APPDATA%\mikrokas`,
`%LOCALAPPDATA%\mikrokas`, `~/Library/Application Support/mikrokas`,
dan `/tmp/mikrokas`.

## Yang dihapus

| Platform | Aplikasi | Data pengguna | Sisa sistem |
| --- | --- | --- | --- |
| Linux (DEB/RPM) | Paket `mikrokas` via `apt-get purge`, `dnf remove`, atau `rpm -e` | Folder data/config/cache `com.yudhis.mikrokas` dan `mikrokas` | Entri `.desktop`, `/tmp/mikrokas` |
| Linux (AppImage) | File AppImage tidak dihapus otomatis (dokumen pengguna) | Folder data/config/cache `com.yudhis.mikrokas` dan `mikrokas` | Entri `.desktop`, `/tmp/mikrokas` |
| macOS | `/Applications/mikrokas.app` | `Application Support`, `Caches`, `Logs`, `WebKit`, `Preferences` | Folder legacy `Application Support/mikrokas` |
| Windows | Uninstaller resmi NSIS (`uninstall.exe /S`) bila ditemukan | `%APPDATA%\com.yudhis.mikrokas`, `%LOCALAPPDATA%\com.yudhis.mikrokas` (WebView2), folder legacy/instalasi | Key registry sisa, shortcut Desktop/Start Menu, aturan firewall `MikroKas LAN Server (TCP 8080)` |
| Android | Paket `com.yudhis.mikrokas` via `adb uninstall` | Database, user, password hash, pertanyaan keamanan, token LAN, transaksi, pengaturan, foto, log, WebView localStorage | Tidak ada (data privat dihapus oleh Android) |

## Yang TIDAK dihapus otomatis

- Backup database, PDF laporan, atau file lain yang Anda simpan/ekspor ke folder
  pilihan sendiri.
- File installer/APK/DMG/DEB/RPM/AppImage yang Anda unduh.
- Artefak publik di folder Downloads:
  - Windows/Linux/macOS: `mikrokas_log.txt` dan
    `mikrokas_backup_*.db` di folder `Downloads` pengguna.
  - Android: `/sdcard/Download/mikrokas_log.txt` dan
    `/sdcard/Download/mikrokas_backup_*.db`.

Artefak Downloads hanya dihapus bila Anda menambahkan flag
`--include-downloads` / `-IncludeDownloads` secara
eksplisit. Tanpa flag tersebut, skrip mencetak pemberitahuan bahwa artefak
tersebut dipertahankan.

## Pemakaian
Bagian ini untuk Anda yang sudah memiliki repo/clone MikroKas.

### Linux

```bash
# Lihat rencana tanpa menghapus apa pun (aman)
bash scripts/uninstall/uninstall-mikrokas.sh --dry-run

# Jalankan interaktif (minta konfirmasi 'ya')
bash scripts/uninstall/uninstall-mikrokas.sh

# Langsung hapus tanpa konfirmasi
bash scripts/uninstall/uninstall-mikrokas.sh --yes

# Ikut hapus artefak Downloads
bash scripts/uninstall/uninstall-mikrokas.sh --yes --include-downloads
```

Paket DEB/RPM membutuhkan hak root (skrip memakai `sudo` bila perlu).
File AppImage dihapus manual oleh pengguna.

### macOS

```bash
bash scripts/uninstall/uninstall-mikrokas.sh --dry-run
bash scripts/uninstall/uninstall-mikrokas.sh
bash scripts/uninstall/uninstall-mikrokas.sh --yes --include-downloads
```

Jika `/Applications` tidak dapat ditulis, skrip memakai
`sudo rm -rf` untuk `/Applications/mikrokas.app`.

### Windows (PowerShell)

Jalankan dari PowerShell di folder skrip:

```powershell
# Rencana saja
.\uninstall-mikrokas.ps1 -DryRun

# Interaktif (minta konfirmasi 'ya')
.\uninstall-mikrokas.ps1

# Tanpa konfirmasi + artefak Downloads
.\uninstall-mikrokas.ps1 -Yes -IncludeDownloads
```

Bila eksekusi skrip diblokir kebijakan PowerShell:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\uninstall-mikrokas.ps1 -DryRun
```

Atau klik dua kali `uninstall-mikrokas.cmd` (meneruskan argumen seperti
`-Yes`, `-DryRun`, `-IncludeDownloads` dan berhenti
dengan `pause` di akhir agar output terbaca). Menjalankan sebagai
Administrator disarankan agar pembersihan folder `Program Files`,
registry HKLM, dan aturan firewall berhasil.

### Android (adb)

```bash
# Rencana saja
bash scripts/uninstall/uninstall-mikrokas-android.sh --dry-run

# Interaktif (satu perangkat terhubung)
bash scripts/uninstall/uninstall-mikrokas-android.sh

# Pilih perangkat tertentu + tanpa konfirmasi + artefak Downloads
bash scripts/uninstall/uninstall-mikrokas-android.sh --serial emulator-5554 --yes --include-downloads
```

Bila lebih dari satu perangkat terhubung, skrip akan berhenti dan meminta
`--serial <id>`. Bila `adb` tidak terpasang, skrip mencetak
langkah manual dan keluar dengan kode non-zero.

### Langkah manual Android (tanpa adb)

1. Buka **Settings > Apps > MikroKas**.
2. Pilih **Uninstall**. Data privat aplikasi (database, user, password hash,
   pertanyaan keamanan, token LAN, transaksi, WebView localStorage) ikut
   terhapus oleh Android.
3. Opsional: hapus `Download/mikrokas_log.txt` dan file
   `Download/mikrokas_backup_*.db` melalui aplikasi Files.

## Perilaku skrip dan kode keluar

- `--dry-run` / `-DryRun` tidak menghapus, tidak menghentikan
  proses, dan tidak meminta konfirmasi; hanya mencetak rencana. Kode keluar 0.
- Tanpa `--yes` / `-Yes` dan bukan dry-run, skrip menampilkan
  ringkasan lalu meminta konfirmasi `y`/`ya`/`yes`.
  Jawaban lain membatalkan dengan kode keluar 1.
- Proses MikroKas yang berjalan dihentikan terlebih dahulu (best-effort).
- Setiap path yang tidak ada dilewati tanpa dianggap gagal. Kegagalan satu
  langkah tidak menghentikan langkah lain; skrip mencetak ringkasan
  (dihapus/dilewati/gagal) dan keluar non-zero bila ada kegagalan.
- Semua skrip hanya menghapus path yang dihitung secara eksplisit dan menolak
  path kosong, root, atau folder home pengguna.
