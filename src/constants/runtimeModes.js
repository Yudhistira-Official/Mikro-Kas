// ============================================================
// runtimeModes.js — Metadata peran runtime MikroKas (sisi UI).
// Satu sumber untuk halaman /jaringan dan wizard setup agar label,
// ikon, dan deskripsi mode tidak lagi terduplikasi di tiap komponen.
//
// Catatan: file ini hanya metadata tampilan. Validasi peran yang
// sebenarnya tetap di Rust (`MODE_VALID` pada
// `src-tauri/src/commands/lan_server_cmd.rs`), jadi UI tidak boleh
// menganggap mode di sini otomatis diizinkan backend.
// ============================================================

/**
 * Daftar peran runtime beserta metadata tampilannya.
 *
 * Setiap entri menyimpan dua tingkat deskripsi:
 * - `shortDesc`: satu baris pendek untuk tombol pemilihan mode.
 * - `detailDesc`: penjelasan lebih lengkap untuk panel bantuan/konfirmasi.
 *
 * Field `platforms` menentukan peran mana yang boleh ditampilkan pada
 * platform tertentu (`"desktop"` atau `"android"`). Nilai ini dicocokkan
 * dengan `RuntimeConfig.platform_os` yang dihitung Rust saat kompilasi.
 *
 * @type {Array<{
 *   value: string,
 *   label: string,
 *   icon: string,
 *   shortDesc: string,
 *   detailDesc: string,
 *   platforms: string[]
 * }>}
 */
export const RUNTIME_MODES = [
  {
    value: "standalone",
    label: "Standalone",
    icon: "computer",
    shortDesc: "Database lokal tanpa jaringan LAN",
    detailDesc:
      "Kasir mandiri: seluruh data tersimpan lokal di perangkat ini tanpa Server LAN. Cocok bila hanya ada satu PC/HP yang dipakai.",
    platforms: ["desktop"],
  },
  {
    value: "server",
    label: "Server LAN",
    icon: "dns",
    shortDesc: "Host database utama & QR Pairing",
    detailDesc:
      "Perangkat ini menjadi Server Kasir: database utama, API LAN, WebSocket, dan QR Pairing untuk PC/HP client di Wi-Fi yang sama.",
    platforms: ["desktop"],
  },
  {
    value: "client_pc",
    label: "Client PC Kasir",
    icon: "point_of_sale",
    shortDesc: "Terhubung ke IP Server LAN",
    detailDesc:
      "Kasir tambahan yang terhubung ke Server Kasir melalui LAN. Data tulis dikelola Server; perangkat ini membaca data dan mengirim transaksi ke Server.",
    platforms: ["desktop"],
  },
  {
    value: "client_mobile",
    label: "Client Mobile",
    icon: "smartphone",
    shortDesc: "Aplikasi monitoring di HP Android",
    detailDesc:
      "HP Android yang terhubung ke Server Kasir untuk pairing, monitoring, dan operasi terbatas melalui LAN.",
    platforms: ["android"],
  },
];

/**
 * Label ringkas untuk pemilih mode di halaman Login.
 *
 * Dipisahkan dari `RUNTIME_MODES` karena Login hanya butuh nama pendek
 * (tanpa sufiks teknis) dan tidak boleh mengubah label halaman /jaringan.
 * Nilai kunci harus sama dengan `RUNTIME_MODES[].value`.
 *
 * @type {Record<string, string>}
 */
export const LOGIN_MODE_LABELS = {
  standalone: "Standalone",
  server: "Host",
  client_pc: "Client PC",
};

/**
 * Filter peran runtime yang tersedia untuk platform tertentu.
 *
 * Parameters:
 * - `platformOs`: nilai `RuntimeConfig.platform_os` dari Rust
 *   (`"android"` atau `"desktop"`). Nilai lain diperlakukan sebagai desktop.
 *
 * Returns:
 * - Array peran yang field `platforms`-nya memuat target platform.
 *   Android hanya mengembalikan `client_mobile`; desktop mengembalikan
 *   `standalone`, `server`, dan `client_pc`.
 *
 * @param {string} [platformOs]
 * @returns {typeof RUNTIME_MODES}
 */
export function getRuntimeModesForPlatform(platformOs) {
  const target = platformOs === "android" ? "android" : "desktop";
  return RUNTIME_MODES.filter((mode) => mode.platforms.includes(target));
}
