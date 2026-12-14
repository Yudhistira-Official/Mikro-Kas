# Design Document: Host Headless Mode (Tray) + CLI `mikrokas-host`

- **Status:** Draf untuk persetujuan
- **Branch:** `feature/client-host-mode-switch`
- **Arsitektur dipilih:** Tray + IPC lokal (pilihan pengguna)

## 1. Masalah & Tujuan

Host (mode `server`) saat ini selalu membutuhkan jendela aplikasi. Pengguna ingin:

1. **Headless mode**: Host berjalan tanpa jendela utama, hidup di system tray, server LAN tetap melayani Client.
2. **CLI Host**: perintah untuk `start` dan `stop` server saja, opsi `--tray`, **tidak mengubah database**, dan menampilkan informasi koneksi Client (IP, port, endpoint) serta QR pairing Android.

## 2. Non-Tujuan

- CLI tidak membuat/mengubah data toko, produk, transaksi, atau pengaturan.
- CLI tidak menggantikan halaman `/jaringan`; ia mengontrol server yang sama.
- Tidak menambah mode runtime baru.
- Tidak mengubah kontrak REST/WS Client.

## 3. Arsitektur: Tray + IPC Lokal

```
┌─────────────────────────────┐        ┌──────────────────────────┐
│ Aplikasi MikroKas (Tauri)   │        │ CLI `mikrokas-host`      │
│ - tray icon (opsional)      │◄──────►│ - start / stop / status  │
│ - jendela bisa disembunyikan│  HTTP  │ - qr                     │
│ - LAN server (Axum)         │ 127.0.0.1 + token              │
│ - control endpoint (baru)   │        │ - baca host_control.json │
└─────────────────────────────┘        └──────────────────────────┘
```

- Control endpoint berjalan **di dalam aplikasi**, terpisah dari LAN server, dan selalu aktif di desktop (tidak hanya headless).
- CLI tidak pernah membuka SQLite. Semua aksi lewat endpoint lokal.
- Jika aplikasi belum berjalan, `mikrokas-host start` menjalankan executable utama dengan `--headless` (tray), lalu mengirim `POST /start`.

## 4. Headless Mode

### 4.1 Flag start

- `mikrokas.exe --headless` (alias `--tray`): aplikasi mulai tanpa menampilkan jendela utama, membuat tray icon, dan menjalankan auto-start server yang sudah ada.
- `mikrokas.exe` tanpa flag: perilaku lama.

### 4.2 Tray

- Tambah fitur Tauri `tray-icon` (`tauri = { version = "2", features = ["tray-icon"] }`).
- Tray icon memakai `app.default_window_icon()`.
- Menu tray:
  - **Tampilkan MikroKas** → `window.show(); window.set_focus();`
  - **Mulai Server** → `lan_server::start_lan_server`
  - **Hentikan Server** → `lan_server::stop_lan_server`
  - **Keluar** → `app.exit(0)`
- Klik ganda tray → tampilkan jendela.

### 4.3 Opsi di halaman `/jaringan` (Host)

- Toggle **"Jalankan Host di tray (headless)"**.
- Disimpan di `app_runtime_config.headless_enabled` (kolom baru via `ensure_column`, default 0).
- Saat aplikasi start, bila `headless_enabled = 1` dan mode `server`, jendela disembunyikan dan tray dibuat (tanpa perlu flag).
- Saat toggle aktif, menutup jendela (`CloseRequested`) tidak keluar: `api.prevent_close(); window.hide();`.
- Saat toggle nonaktif, perilaku lama (tutup = keluar).

## 5. Control Endpoint Lokal

### 5.1 Lokasi & keamanan

- Bind **127.0.0.1** pada port acak (`TcpListener::bind("127.0.0.1:0")`).
- Token acak (UUID v4) per proses.
- File `host_control.json` di `app_data_dir()`:
  ```json
  { "port": 47821, "token": "uuid-v4", "pid": 1234 }
  ```
- Permission file `0600` di Unix; di Windows mengandalkan ACL direktori pengguna.
- Semua request wajib header `X-MikroKas-Control: <token>`. Tanpa token → 401.
- Endpoint hanya menerima `POST`/`GET` dari loopback; tidak diekspos ke LAN.

### 5.2 Endpoint

| Method | Path | Aksi | Menulis DB? |
|---|---|---|---|
| `GET` | `/status` | `{ running, port, mode, setup_completed, endpoints }` | Tidak |
| `POST` | `/start` | Baca `server_port` dari config, panggil `lan_server::start_lan_server(&app, port)` | Tidak |
| `POST` | `/stop` | `lan_server::stop_lan_server(&app)` + `tunnel::stop_tunnel` | Tidak |
| `GET` | `/qr` | Payload pairing + PNG base64 (lihat §5.3) | Token pairing sementara (bukan data toko) |

- `/start` **tidak** memakai command `start_lan_server` yang menulis `server_port`; ia memanggil fungsi `lan_server::start_lan_server` langsung.
- `/status` memakai `build_status(&app)` (read-only).
- `/stop` menghentikan server dan tunnel.

### 5.3 QR pairing

- QR membutuhkan `pairing_token` berumur pendek (5 menit). **Keputusan:** sama seperti GUI — saat CLI meminta QR, aplikasi membuat pairing token sementara. CLI sendiri tidak membuka atau menulis SQLite; data toko/produk/transaksi tidak berubah.
- Endpoint `/qr` mengembalikan:
  ```json
  { "payload_json": "...", "qr_png_base64": "...", "server_ip": "...", "port": 8080,
    "endpoints": ["http://192.168.1.10:8080"], "expires_at": "...", "server_id": "..." }
  ```
- Fungsi QR read-only baru: `generate_pairing_qr_control(app)` yang membaca `server_instance_id` yang sudah ada (tidak memanggil `ensure_server_instance_id`), memilih IP LAN, dan membuat token pairing. Bila `server_instance_id` belum ada → error "Jalankan aplikasi sekali untuk menyiapkan identitas server."

## 6. CLI `mikrokas-host`

### 6.1 Binary

- Binary terpisah: `src-tauri/src/bin/mikrokas-host.rs` (`[[bin]] name = "mikrokas-host"`).
- Tanpa dependency baru: parsing arg manual; HTTP memakai `std::net::TcpStream` + `serde_json`; QR ASCII memakai crate `qrcode` yang sudah ada.

### 6.2 Perintah

```
mikrokas-host start [--port N] [--tray]
mikrokas-host stop
mikrokas-host status [--json]
mikrokas-host qr [--png <path>] [--ascii]
```

- `start`:
  1. Baca `host_control.json`; coba `POST /start`.
  2. Jika koneksi ditolak (aplikasi belum jalan), jalankan `mikrokas.exe --headless` (path executable saat ini), tunggu control endpoint siap (maks 15 detik), lalu `POST /start`.
  3. `--port N` dikirim ke endpoint (opsional; default port tersimpan).
  4. `--tray` memastikan aplikasi dijalankan dengan tray.
  5. Cetak `Host aktif di http://<ip>:<port>`.
- `stop`: `POST /stop`; cetak status.
- `status`: `GET /status`; cetak `running`, `mode`, `port`, `endpoints`. `--json` mencetak JSON mentah.
- `qr`: `GET /qr`; default mencetak ASCII QR + info; `--png <path>` menyimpan PNG; `--ascii` hanya ASCII.

### 6.3 Output contoh

```
MikroKas Host
Status : AKTIF
Alamat : http://192.168.1.10:8080
Client : masukkan alamat di atas pada layar Client PC
Android: scan QR di bawah (berlaku 5 menit)
[ASCII QR]
```

## 7. Perubahan Spesifikasi

### 7.1 `src-tauri/Cargo.toml`
- `tauri = { version = "2", features = ["tray-icon"] }`.
- Tambah `[[bin]] name = "mikrokas-host" path = "src/bin/mikrokas-host.rs"`.

### 7.2 `src-tauri/src/lib.rs`
- Parse `--headless`/`--tray` di `run()`.
- Di `.setup`: buat tray jika flag atau `headless_enabled=1`; sembunyikan jendela; start `host_control::spawn(app.handle().clone())`.
- `on_window_event(CloseRequested)`: jika tray aktif, `prevent_close` + `hide`.
- Tray menu: Tampilkan, Mulai Server, Hentikan Server, Keluar.

### 7.3 `src-tauri/src/host_control.rs` (baru)
- `spawn(app: AppHandle)` → tulis `host_control.json`, bind `127.0.0.1:0`, jalankan Axum di thread dengan runtime Tokio.
- Routes `/status`, `/start`, `/stop`, `/qr` + middleware token.
- `control_token_matches(headers, token)`.
- Test unit: token salah → 401; `/status` read-only; `/start` tidak menulis `server_port` (assert DB tidak berubah).

### 7.4 `src-tauri/src/commands/lan_server_cmd.rs`
- `generate_pairing_qr_control(app) -> Result<PairingQrResponse, String>`: read-only terhadap identitas server, memakai `build_qr_endpoints` + `create_pairing_token`.
- `build_status` tetap dipakai.
- `headless_enabled` dibaca/ditulis oleh command baru `set_headless_enabled` (khusus GUI, bukan CLI).

### 7.5 `src-tauri/src/db.rs`
- `ensure_column(app_runtime_config, "headless_enabled", "INTEGER NOT NULL DEFAULT 0")`.

### 7.6 `src-tauri/src/bin/mikrokas-host.rs` (baru)
- Parsing arg, baca `host_control.json`, HTTP loopback, spawn app `--headless`, cetak status/QR.

### 7.7 Frontend `/jaringan`
- Toggle "Jalankan Host di tray (headless)" → `invoke("set_headless_enabled", { enabled })`.
- Teks bantuan: server tetap berjalan saat jendela ditutup; tray menyediakan Mulai/Hentikan/Keluar.

### 7.8 Dokumentasi
- `docs/RELEASING.md` atau `README.md`: cara memakai `mikrokas-host`.
- `docs/designs/host-headless-cli-design.md` (dokumen ini).

## 8. Kasus Tepi

| Kasus | Perilaku |
|---|---|
| Aplikasi belum jalan, `start` | CLI menjalankan `mikrokas.exe --headless`, tunggu endpoint, lalu start |
| Port control sudah dipakai | Bind port acak; file `host_control.json` ditulis ulang |
| Token salah | 401; CLI menampilkan "Token kontrol tidak cocok; jalankan ulang aplikasi" |
| Server sudah berjalan | `/start` idempoten; kembalikan port aktif |
| Server gagal bind | `/start` mengembalikan error; CLI mencetak pesan |
| `server_instance_id` belum ada | `/qr` error; minta jalankan aplikasi sekali |
| Pairing token kedaluwarsa | QR berlaku 5 menit; minta ulang |
| Headless tanpa mode server | Tray tetap ada; server tidak otomatis start |
| Windows close saat tray aktif | Jendela disembunyikan, proses tetap hidup |
| CLI `stop` saat aplikasi GUI terbuka | Server berhenti; GUI tetap terbuka |
| Android | Tidak berubah; CLI desktop only |

## 9. Acceptance Criteria

1. `mikrokas.exe --headless` menjalankan aplikasi tanpa jendela, tray muncul, dan server LAN aktif bila mode `server`.
2. Toggle "Jalankan Host di tray" menyimpan `headless_enabled`; restart aplikasi memulai dalam tray.
3. Menutup jendela saat tray aktif menyembunyikan jendela, bukan keluar.
4. `mikrokas-host status` mencetak status server + endpoint; `--json` valid.
5. `mikrokas-host start` menyalakan server (atau menjalankan app headless bila perlu) tanpa mengubah `server_port`/data toko.
6. `mikrokas-host stop` menghentikan server; aplikasi tetap hidup.
7. `mikrokas-host qr` mencetak ASCII QR + info; `--png` menyimpan PNG; QR bisa dipakai pairing Android.
8. `cargo test --lib` lulus; `cargo build --bins` menghasilkan `mikrokas` dan `mikrokas-host`; `npm run build` lulus.

## 10. Rencana Implementasi

- **WP-A — Tray/headless** (`lib.rs`, `Cargo.toml`, `tauri.conf.json` bila perlu): flag `--headless`, tray menu, hide-on-close, `headless_enabled`.
- **WP-B — Control endpoint** (`host_control.rs`, `lan_server_cmd.rs`, `db.rs`): token file, routes, read-only `/start`/`/stop`/`/status`, `/qr`; test.
- **WP-C — CLI** (`src/bin/mikrokas-host.rs`): arg parsing, HTTP loopback, spawn headless, output/QR.
- **WP-D — Frontend & docs**: toggle `/jaringan`, dokumentasi, verifikasi.

Urutan: WP-B → WP-A → WP-C → WP-D (WP-C memakai endpoint WP-B; tray WP-A independen).

## 11. Risiko

- **R1** — Control endpoint lokal bisa dipanggil proses lokal lain bila token bocor. Mitigasi: bind loopback, token acak, file 0600.
- **R2** — CLI `start` men-spawn aplikasi headless; jika aplikasi sudah jalan tanpa control endpoint (versi lama), CLI gagal. Mitigasi: pesan "jalankan ulang aplikasi".
- **R3** — QR CLI membuat pairing token (tulis sementara). Bila nol-tulis wajib, QR CLI harus memakai token yang sudah ada / dibuat GUI. **Perlu keputusan.**
- **R4** — Tray di Linux membutuhkan dukungan desktop (AppIndicator). Jika tidak tersedia, tray gagal; jendela tetap bisa disembunyikan manual.

## 12. Keputusan yang Diselesaikan

1. **QR CLI dan tulis DB:** aplikasi membuat pairing token sementara seperti GUI; CLI tidak membuka/menulis SQLite dan tidak mengubah data toko/produk/transaksi.
2. **`--tray` dan `--headless`:** alias. Keduanya menjalankan aplikasi tanpa jendela utama dengan tray icon; jendela bisa ditampilkan dari menu tray.
3. **Platform CLI:** Windows + Linux (mengikuti platform desktop aplikasi).
