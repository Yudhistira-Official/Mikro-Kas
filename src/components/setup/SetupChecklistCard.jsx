// ============================================================
// SetupChecklistCard.jsx — Kartu checklist Phase 2 (opsional).
//
// Muncul di Dashboard desktop untuk admin setelah Phase 1 selesai.
// Sengaja TIDAK menampilkan badge "selesai" per item: data awal
// (toko, user admin, nomor transaksi) sudah terisi seed/migrasi,
// sehingga indikator otomatis apa pun akan salah (false "done").
// Kartu ini hanya memberi 6 tautan langsung ke halaman Pengaturan.
//
// Commands: dismiss_setup_checklist
// ============================================================
import { useState } from "react";
import { Link } from "react-router-dom";
import { invoke } from "../../utils/ipc";
import { useToast } from "../../hooks/useToast";

/**
 * Enam tujuan pengaturan lanjutan yang ditawarkan checklist.
 *
 * Urutan mengikuti alur onboarding: identitas toko → perangkat →
 * penomoran → pajak → jaringan → pengguna.
 * Semua rute statis — tidak ada query backend untuk menebak status.
 */
const CHECKLIST_ITEMS = [
  {
    to: "/toko",
    icon: "storefront",
    title: "Identitas & Logo Toko",
    description: "Nama, alamat, kontak, logo, dan gambar QRIS yang tampil di struk.",
  },
  {
    to: "/sistem",
    icon: "print",
    title: "Printer & Perangkat Keras",
    description: "Atur printer struk, scanner barcode, dan tampilan aplikasi.",
  },
  {
    to: "/nomor-transaksi",
    icon: "tag",
    title: "Format Nomor Transaksi",
    description: "Prefix, jumlah digit, dan periode reset nomor transaksi.",
  },
  {
    to: "/pajak",
    icon: "receipt_long",
    title: "Pengaturan Pajak (PPN)",
    description: "Pilih mode PPN (non, include, exclude) dan tarifnya.",
  },
  {
    to: "/jaringan",
    icon: "lan",
    title: "Jaringan & Perangkat (LAN / Android)",
    description: "Aktifkan Mode Server, buat Kode QR, dan pasangkan HP.",
  },
  {
    to: "/users",
    icon: "manage_accounts",
    title: "Kelola Pengguna & Kasir",
    description: "Tambah akun kasir atau supervisor beserta hak aksesnya.",
  },
];

/**
 * Satu tautan checklist dengan affordance hover/focus yang jelas.
 *
 * Parameters:
 * - `to`: rute tujuan (`/toko`, `/sistem`, ...).
 * - `icon`: nama ikon Material Symbols.
 * - `title`: judul singkat tujuan pengaturan.
 * - `description`: satu kalimat penjelas.
 *
 * Returns:
 * - `JSX.Element`: `<Link>` setinggi minimal 44px.
 *
 * Side effects:
 * - Hanya state lokal hover/focus (tidak menyentuh backend).
 */
function ChecklistLink({ to, icon, title, description }) {
  // Hover & focus dipisah agar focus keyboard tetap terlihat
  // walaupun kursor mouse tidak berada di atas tautan.
  const [hovered, setHovered] = useState(false);
  const [focused, setFocused] = useState(false);
  const highlighted = hovered || focused;

  return (
    <Link
      to={to}
      onMouseEnter={() => setHovered(true)}
      onMouseLeave={() => setHovered(false)}
      onFocus={() => setFocused(true)}
      onBlur={() => setFocused(false)}
      style={{
        display: "flex",
        alignItems: "flex-start",
        gap: 10,
        minHeight: 44,
        padding: "10px 12px",
        borderRadius: 10,
        textDecoration: "none",
        background: highlighted ? "var(--color-primary-fixed)" : "var(--color-surface-container-low)",
        border: highlighted
          ? "1px solid var(--color-primary-container)"
          : "1px solid var(--color-surface-border)",
        outline: focused ? "2px solid var(--color-primary-container)" : "none",
        outlineOffset: 2,
        transition: "background 0.12s, border-color 0.12s",
      }}
    >
      <span
        className="material-symbols-outlined"
        aria-hidden="true"
        style={{
          fontSize: 20,
          color: "var(--color-primary-container)",
          flexShrink: 0,
          marginTop: 1,
        }}
      >
        {icon}
      </span>
      <span style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
        <span style={{ fontSize: 13, fontWeight: 600, color: "var(--color-primary-container)" }}>
          {title}
        </span>
        <span style={{ fontSize: 12, lineHeight: 1.45, color: "var(--color-on-surface-variant)" }}>
          {description}
        </span>
      </span>
    </Link>
  );
}

/**
 * Banner baca-saja untuk perangkat Client PC (`mode === "client_pc"`).
 *
 * Diekspor dari file ini agar halaman `/toko`, `/pajak`,
 * `/nomor-transaksi`, dan `/users` memakai satu implementasi banner
 * yang sama tanpa menambah file di luar cakupan tugas.
 *
 * Parameters:
 * - `description`: kalimat penjelas spesifik halaman.
 * - `icon`: nama ikon Material Symbols (default `cloud`).
 *
 * Returns:
 * - `JSX.Element`: elemen `role="status"` dengan kontras 13.4:1
 *   (`--color-text-primary` di atas `--color-primary-fixed`).
 *
 * Side effects:
 * - Tidak ada.
 */
export function ServerManagedBanner({ description, icon = "cloud" }) {
  return (
    <div
      role="status"
      style={{
        display: "flex",
        alignItems: "flex-start",
        gap: 10,
        padding: "12px 14px",
        marginBottom: 12,
        borderRadius: 12,
        background: "var(--color-primary-fixed)",
        border: "1px solid var(--color-primary-container)",
        color: "var(--color-text-primary)",
      }}
    >
      <span
        className="material-symbols-outlined"
        aria-hidden="true"
        style={{ fontSize: 20, color: "var(--color-primary-container)", flexShrink: 0 }}
      >
        {icon}
      </span>
      <div>
        <strong style={{ fontSize: 13, display: "block", marginBottom: 2 }}>
          Dikelola oleh Server
        </strong>
        <p style={{ fontSize: 12, lineHeight: 1.5, color: "var(--color-text-primary)" }}>
          {description}
        </p>
      </div>
    </div>
  );
}

/**
 * Kartu checklist setup Phase 2 (opsional) untuk Dashboard desktop.
 *
 * Parameters:
 * - `onDismissed`: callback dipanggil setelah backend mengonfirmasi
 *   `setup_checklist_dismissed = 1`. Parent (Dashboard/App) yang
 *   menyembunyikan kartu melalui `runtimeConfig`.
 *
 * Returns:
 * - `JSX.Element`: kartu berisi 6 tautan pengaturan + tombol tutup.
 *
 * Side effects:
 * - Menulis `setup_checklist_dismissed = 1` ke SQLite lewat
 *   `dismiss_setup_checklist` saat tombol "Tutup Checklist" ditekan.
 * - Menampilkan toast error + pesan inline bila penulisan gagal;
 *   kartu TETAP terbuka supaya pengguna bisa mencoba lagi.
 */
export default function SetupChecklistCard({ onDismissed }) {
  const { addToast } = useToast();
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");

  /**
   * Tutup checklist dan sembunyikan kartu secara permanen.
   *
   * Returns:
   * - `Promise<void>`
   *
   * Side effects:
   * - `invoke("dismiss_setup_checklist")` menulis flag ke database.
   * - `onDismissed?.()` dipanggil hanya bila penulisan berhasil.
   */
  const dismiss = async () => {
    if (saving) return;
    setSaving(true);
    setError("");
    try {
      await invoke("dismiss_setup_checklist");
      onDismissed?.();
    } catch (err) {
      const message = `Checklist gagal ditutup: ${err}`;
      setError(message);
      addToast(message, "error");
    } finally {
      setSaving(false);
    }
  };

  return (
    <section
      className="card"
      aria-labelledby="setup-checklist-title"
      style={{ padding: 16, marginBottom: "1rem" }}
    >
      <p className="sales-page__eyebrow" style={{ color: "var(--color-primary-container)" }}>
        CHECKLIST SETUP — OPSIONAL
      </p>
      <h2
        id="setup-checklist-title"
        style={{ fontSize: 16, fontWeight: 700, margin: "2px 0 4px", color: "var(--color-text-primary)" }}
      >
        Lengkapi pengaturan toko
      </h2>
      <p style={{ fontSize: 12, lineHeight: 1.5, color: "var(--color-on-surface-variant)", marginBottom: 12 }}>
        Aplikasi sudah bisa dipakai sekarang. Lengkapi langkah berikut saat ada waktu —
        urutannya bebas dan bisa diubah kapan saja.
      </p>

      <div
        style={{
          display: "grid",
          gridTemplateColumns: "repeat(auto-fit, minmax(240px, 1fr))",
          gap: 8,
        }}
      >
        {CHECKLIST_ITEMS.map((item) => (
          <ChecklistLink
            key={item.to}
            to={item.to}
            icon={item.icon}
            title={item.title}
            description={item.description}
          />
        ))}
      </div>

      {error ? (
        <p
          role="alert"
          style={{
            marginTop: 12,
            padding: "8px 10px",
            borderRadius: 8,
            fontSize: 12,
            background: "var(--color-error-container)",
            color: "var(--color-text-primary)",
          }}
        >
          {error} Periksa koneksi database lalu coba lagi.
        </p>
      ) : null}

      <div
        style={{
          display: "flex",
          flexWrap: "wrap",
          alignItems: "center",
          gap: 10,
          marginTop: 12,
        }}
      >
        <button
          type="button"
          className="btn-secondary"
          onClick={dismiss}
          disabled={saving}
          style={{
            minHeight: 44,
            ...(saving ? { opacity: 0.45, cursor: "not-allowed" } : null),
          }}
        >
          <span className="material-symbols-outlined" aria-hidden="true">task_alt</span>
          {saving ? "Menutup..." : "Tutup Checklist"}
        </button>
        <span style={{ fontSize: 12, color: "var(--color-on-surface-variant)" }}>
          Checklist tidak muncul lagi setelah ditutup.
        </span>
      </div>
    </section>
  );
}
