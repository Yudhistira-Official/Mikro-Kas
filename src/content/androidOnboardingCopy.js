/**
 * androidOnboardingCopy.js — Teks STE Indonesia untuk onboarding Android.
 *
 * Berkas ini adalah satu-satunya sumber teks panduan pertama Android dan teks
 * diagnosis kegagalan pairing. Semua kalimat prosedural mengikuti aturan STE:
 *
 * - Satu instruksi per kalimat.
 * - Kata kerja aktif dan imperatif ("Buka", "Hubungkan", "Pilih", "Ketuk").
 * - Maksimal 20 kata per kalimat prosedural.
 * - Satu istilah tetap per konsep (lihat `ANDROID_GLOSSARY`).
 * - Tanpa URL endpoint mentah dan tanpa identifier internal.
 *
 * Dipakai oleh `AndroidOnboardingTutorial.jsx` (panduan) dan `MobilePairing.jsx`
 * (kartu diagnosis) pada Slice 2.
 */

/**
 * Glosarium istilah tetap untuk pemilik toko.
 *
 * Setiap istilah dipakai persis seperti tertulis di sini. Jangan memakai sinonim
 * lain di teks panduan maupun teks diagnosis.
 *
 * @type {Readonly<Record<string, string>>}
 */
export const ANDROID_GLOSSARY = Object.freeze({
  "Server Kasir": "Komputer toko yang menyimpan data penjualan dan stok.",
  "Alamat IP Server Kasir": "Alamat jaringan PC Server Kasir di Jaringan Wi-Fi toko.",
  "Kode QR": "Gambar yang dipindai memuat Alamat IP Server Kasir dan Token Pairing.",
  "Token Pairing": "Kode rahasia sekali pakai untuk mengizinkan HP terhubung.",
  "Jaringan Wi-Fi": "Sambungan nirkabel yang menghubungkan HP dan PC toko.",
});

/**
 * Langkah panduan pertama Android.
 *
 * Bentuk setiap langkah:
 * - `id`: kunci stabil untuk React dan analitik lokal.
 * - `stepNumber`: nomor urut yang ditampilkan ("Langkah X dari N").
 * - `title`: judul singkat langkah.
 * - `summary`: satu kalimat penjelas tujuan langkah.
 * - `instructions`: daftar instruksi imperatif, satu instruksi per kalimat.
 * - `tip`: catatan tambahan opsional.
 *
 * @type {ReadonlyArray<{
 *   id: string,
 *   stepNumber: number,
 *   title: string,
 *   summary: string,
 *   instructions: string[],
 *   tip?: string,
 * }>}
 */
export const ANDROID_ONBOARDING_STEPS = Object.freeze([
  Object.freeze({
    id: "siapkan-server-kasir",
    stepNumber: 1,
    title: "Siapkan Server Kasir di PC",
    summary: "Server Kasir mengirim data penjualan toko ke HP Android.",
    instructions: Object.freeze([
      "Buka aplikasi MikroKas di PC pemilik toko.",
      "Masuk dengan akun admin toko.",
      'Buka menu Pengaturan → Jaringan & Perangkat → "Aktifkan Mode Server & Buat QR".',
      "Tunggu sampai Kode QR muncul di layar PC.",
    ]),
    tip: "Pastikan kabel jaringan PC tersambung sebelum membuat Kode QR.",
  }),
  Object.freeze({
    id: "sambungkan-jaringan-wifi",
    stepNumber: 2,
    title: "Hubungkan HP dan PC ke Jaringan Wi-Fi yang sama",
    summary: "HP Android dan PC harus berada di Jaringan Wi-Fi yang sama.",
    instructions: Object.freeze([
      "Buka pengaturan Jaringan Wi-Fi di HP Android.",
      "Pilih nama Jaringan Wi-Fi toko.",
      "Pastikan PC terhubung ke Jaringan Wi-Fi yang sama.",
      "Matikan data seluler bila sambungan Jaringan Wi-Fi tidak stabil.",
    ]),
    tip: "Jaringan Wi-Fi tamu sering memisahkan perangkat. Gunakan Jaringan Wi-Fi toko.",
  }),
  Object.freeze({
    id: "pindai-kode-qr",
    stepNumber: 3,
    title: "Pindai Kode QR atau Isi Data Manual",
    summary: "Kamera HP membaca Kode QR dari layar PC Server Kasir.",
    instructions: Object.freeze([
      "Ketuk tombol Pindai Kode QR.",
      "Arahkan kamera HP ke Kode QR di layar PC.",
      "Tunggu sampai aplikasi menampilkan nama toko.",
      "Isi Alamat IP Server Kasir, Port, dan Token Pairing bila kamera gagal.",
      "Ketuk Uji Koneksi untuk memeriksa sambungan.",
      "Ketuk Hubungkan setelah uji koneksi berhasil.",
    ]),
    tip: "Token Pairing hanya berlaku lima menit. Buat Kode QR baru bila token kedaluwarsa.",
  }),
  Object.freeze({
    id: "pantau-toko",
    stepNumber: 4,
    title: "Pantau Penjualan dari HP",
    summary: "HP Android menampilkan data toko tanpa mengubah data Server Kasir.",
    instructions: Object.freeze([
      "Buka tab Ringkasan untuk melihat penjualan hari ini.",
      "Buka tab Riwayat untuk melihat transaksi terakhir.",
      "Buka tab Stok untuk melihat sisa persediaan.",
      "Buka tab Server untuk memeriksa status sambungan.",
    ]),
    tip: "HP Android hanya membaca data. Ubah data toko dari PC Server Kasir.",
  }),
]);

/**
 * Teks per kode error klien LAN.
 *
 * Kunci harus sama persis dengan varian `snake_case` dari `ClientErrorCode`
 * pada `src-tauri/src/lan_client/mod.rs`.
 *
 * @type {Readonly<Record<string, {
 *   title: string,
 *   summary: string,
 *   steps: readonly string[],
 *   needsFreshQr?: boolean,
 * }>>}
 */
const CLIENT_ERROR_COPY = Object.freeze({
  server_unreachable: Object.freeze({
    title: "Server Kasir Tidak Ditemukan",
    summary: "HP tidak menemukan Server Kasir di Jaringan Wi-Fi ini.",
    steps: Object.freeze([
      "Pastikan PC Server Kasir menyala.",
      "Pastikan HP dan PC memakai Jaringan Wi-Fi yang sama.",
      "Periksa Alamat IP Server Kasir.",
      "Ketuk Coba Lagi setelah alamat benar.",
      "Buat Kode QR baru di PC bila Alamat IP Server Kasir berubah.",
    ]),
  }),
  wrong_server: Object.freeze({
    title: "Kode QR Milik Server Kasir Lain",
    summary: "HP terhubung ke Server Kasir yang berbeda dari PC yang dituju.",
    steps: Object.freeze([
      "Tutup panduan ini di HP.",
      "Buka PC Server Kasir yang benar.",
      "Buat Kode QR baru lewat menu Pengaturan → Jaringan & Perangkat.",
      "Pindai Kode QR baru dari PC tersebut.",
    ]),
    needsFreshQr: true,
  }),
  unverified_server: Object.freeze({
    title: "Server Kasir Versi Lama",
    summary: "Server Kasir ini memakai versi lama tanpa pemeriksaan identitas Server Kasir.",
    steps: Object.freeze([
      "Pastikan PC ini benar-benar milik toko Anda.",
      "Periksa nama toko pada layar konfirmasi.",
      "Ketuk Lanjutkan hanya bila nama toko sudah benar.",
    ]),
  }),
  network_timeout: Object.freeze({
    title: "Sambungan Terlalu Lambat",
    summary: "Permintaan ke Server Kasir melewati batas waktu jaringan.",
    steps: Object.freeze([
      "Dekatkan HP ke router Jaringan Wi-Fi.",
      "Hindari Jaringan Wi-Fi yang dipakai banyak perangkat.",
      "Ketuk Coba Lagi setelah sambungan stabil.",
    ]),
  }),
  rate_limited: Object.freeze({
    title: "Terlalu Banyak Percobaan",
    summary: "Server Kasir menolak percobaan karena terlalu sering.",
    steps: Object.freeze([
      "Tunggu sampai hitungan mundur selesai.",
      "Jangan menekan Hubungkan berulang kali.",
      "Buat Kode QR baru di PC setelah hitungan selesai.",
    ]),
  }),
  token_expired: Object.freeze({
    title: "Token Pairing Kedaluwarsa",
    summary: "Token Pairing sudah lewat masa berlaku.",
    steps: Object.freeze([
      "Buat Kode QR baru di PC Server Kasir.",
      "Pindai Kode QR baru dari HP.",
      "Masukkan Token Pairing baru bila memakai formulir manual.",
    ]),
    needsFreshQr: true,
  }),
  token_invalid: Object.freeze({
    title: "Token Pairing Tidak Dikenali",
    summary: "Server Kasir menolak Token Pairing ini.",
    steps: Object.freeze([
      "Periksa ulang Token Pairing yang diketik.",
      "Buat Kode QR baru di PC bila token tetap ditolak.",
      "Pindai Kode QR baru dari HP.",
    ]),
    needsFreshQr: true,
  }),
  device_rejected: Object.freeze({
    title: "Perangkat Ditolak Server Kasir",
    summary: "Pemilik toko mencabut izin HP ini di Server Kasir.",
    steps: Object.freeze([
      "Hubungi pemilik toko atau admin.",
      "Minta izin perangkat baru dari PC Server Kasir.",
      "Pindai Kode QR baru setelah izin diberikan.",
    ]),
  }),
  invalid_payload: Object.freeze({
    title: "Data Sambungan Tidak Lengkap",
    summary: "Alamat IP Server Kasir, port, atau Token Pairing tidak valid.",
    steps: Object.freeze([
      "Periksa Alamat IP Server Kasir.",
      "Pastikan port berisi angka antara 1024 dan 65535.",
      "Masukkan Token Pairing tanpa spasi tambahan.",
    ]),
  }),
});

/**
 * Teks cadangan bila kode error tidak dikenal.
 *
 * @type {{ title: string, summary: string, steps: readonly string[] }}
 */
const FALLBACK_COPY = Object.freeze({
  title: "Sambungan Gagal",
  summary: "Aplikasi tidak dapat menyelesaikan sambungan ke Server Kasir.",
  steps: Object.freeze([
    "Periksa Jaringan Wi-Fi HP dan PC.",
    "Coba lagi beberapa saat lagi.",
    "Buat Kode QR baru bila masalah berlanjut.",
  ]),
});

/**
 * Normalisasi error IPC Tauri menjadi bentuk tetap.
 *
 * Menerima objek terstruktur `{ code, message, attempted_ips,
 * retry_after_seconds }`, string JSON dari objek tersebut, `Error` biasa, atau
 * string pesan biasa. Tidak pernah melempar error.
 *
 * @param {unknown} err - Nilai rejection dari `invoke` atau error lain.
 * @returns {{ code: string, message: string, attemptedIps: string[], retryAfterSeconds: number | null }}
 *   `code` bernilai `"unknown"` bila tidak ada kode terstruktur.
 */
export function parseClientError(err) {
  const empty = {
    code: "unknown",
    message: "",
    attemptedIps: [],
    retryAfterSeconds: null,
  };

  if (err == null) return empty;

  // String: bisa berupa JSON terstruktur atau pesan biasa.
  if (typeof err === "string") {
    const text = err.trim();
    if (!text.startsWith("{")) return { ...empty, message: text };
    try {
      return parseClientError(JSON.parse(text));
    } catch {
      return { ...empty, message: text };
    }
  }

  // Error bawaan JavaScript.
  if (err instanceof Error) {
    return { ...empty, message: err.message || "" };
  }

  // Nilai primitif lain (angka, boolean).
  if (typeof err !== "object") {
    return { ...empty, message: String(err) };
  }

  // Beberapa jalur IPC membungkus error pada properti `error`.
  if (typeof err.code !== "string" && err.error != null) {
    return parseClientError(err.error);
  }

  const code = typeof err.code === "string" ? err.code : "unknown";
  const message = typeof err.message === "string" ? err.message : "";

  // `attempted_ips` hanya berisi string IP yang benar-benar dicoba.
  const attemptedIps = Array.isArray(err.attempted_ips)
    ? err.attempted_ips.filter((ip) => typeof ip === "string" && ip.length > 0)
    : [];

  // `retry_after_seconds` hanya dipakai bila berupa angka yang sah.
  const retryRaw = err.retry_after_seconds;
  const retryNumber = Number(retryRaw);
  const retryAfterSeconds =
    retryRaw != null && Number.isFinite(retryNumber) && retryNumber >= 0
      ? retryNumber
      : null;

  return { code, message, attemptedIps, retryAfterSeconds };
}

/**
 * Ubah error pairing menjadi kartu diagnosis STE Indonesia.
 *
 * Setiap kode `ClientError` dipetakan ke judul, ringkasan, dan langkah
 * pemulihan yang imperatif. Kode tak dikenal memakai teks cadangan aman.
 *
 * Aturan `rate_limited`: bila hitungan mundur (`retry_after_seconds`) lebih
 * lama daripada sisa umur Kode QR (`remainingQrSeconds`), hasil memuat
 * `needsFreshQr: true` dan `notice` gabungan. Pemilik toko harus menunggu
 * hitungan mundur sekaligus membuat Kode QR baru di PC.
 *
 * @param {unknown} err - Nilai rejection dari `invoke` atau error lain.
 * @param {number | null} [remainingQrSeconds=null] - Sisa umur Kode QR dalam detik.
 * @returns {{
 *   code: string,
 *   title: string,
 *   summary: string,
 *   steps: string[],
 *   attemptedIps: string[],
 *   retryAfterSeconds: number | null,
 *   needsFreshQr: boolean,
 *   isUnverifiedServer: boolean,
 *   notice: string | null,
 * }} Kartu diagnosis siap render.
 */
export function formatPairingError(err, remainingQrSeconds = null) {
  const parsed = parseClientError(err);
  const copy = CLIENT_ERROR_COPY[parsed.code] || FALLBACK_COPY;
  const code = CLIENT_ERROR_COPY[parsed.code] ? parsed.code : "unknown";
  const { attemptedIps, retryAfterSeconds } = parsed;

  let summary = copy.summary;
  let needsFreshQr = copy.needsFreshQr === true;
  let notice = null;
  const steps = [...copy.steps];

  // Tampilkan IP yang sudah dicoba agar diagnosis dapat ditindaklanjuti.
  if (attemptedIps.length > 0) {
    steps.push(
      `Periksa Alamat IP Server Kasir yang sudah dicoba: ${attemptedIps.slice(0, 4).join(", ")}.`,
    );
  }

  if (code === "rate_limited" && retryAfterSeconds != null) {
    summary = `Tunggu ${retryAfterSeconds} detik sebelum mencoba lagi.`;
    steps.unshift(`Tunggu hitungan mundur ${retryAfterSeconds} detik selesai.`);
  }

  // Kasus gabungan: masa cooldown melewati umur Kode QR yang sedang dipindai.
  if (
    code === "rate_limited" &&
    remainingQrSeconds != null &&
    retryAfterSeconds != null &&
    retryAfterSeconds > remainingQrSeconds
  ) {
    needsFreshQr = true;
    notice =
      `Kode QR kedaluwarsa dalam ${remainingQrSeconds} detik. ` +
      `Hitungan mundur butuh ${retryAfterSeconds} detik. ` +
      "Buat Kode QR baru di PC Server Kasir.";
    steps.unshift("Buat Kode QR baru di PC setelah hitungan mundur selesai.");
  }

  return {
    code,
    title: copy.title,
    summary,
    steps,
    attemptedIps,
    retryAfterSeconds,
    needsFreshQr,
    isUnverifiedServer: code === "unverified_server",
    notice,
  };
}
