import { useEffect, useState } from "react";
import { convertFileSrc } from "@tauri-apps/api/core";
import { invoke } from "../utils/ipc";
import { useToast } from "../hooks/useToast";
import { PageShell, InfoNote } from "../components/PageKit";
import DropZoneImport from "../components/DropZoneImport";
import { ServerManagedBanner } from "../components/setup/SetupChecklistCard";

// Batas ukuran logo perusahaan (200 KB). Nilai ini sama dengan
// `crate::lan_client::LOGO_MAX_BYTES` di backend, sehingga unggahan yang
// diterima UI tidak akan ditolak Server.
const LOGO_MAX_BYTES = 200 * 1024;

// Batas ukuran gambar QRIS statis (2 MB). Gambar ini hanya dipakai lokal
// (tidak disinkronkan ke Server), jadi boleh lebih besar dari logo.
const QRIS_FOTO_MAX_BYTES = 2 * 1024 * 1024;

/**
 * Profile — Data Perusahaan / Informasi Toko.
 * Termasuk upload logo yang ditampilkan di layar login & struk.
 *
 * Pada perangkat Client PC (`mode === "client_pc"`) seluruh data toko
 * dimiliki Server, sehingga halaman ini hanya-baca.
 */
export default function Profile() {
  const { addToast } = useToast();
  const [form, setForm] = useState({
    nama_toko: "",
    alamat: "",
    telepon: "",
    email: "",
    website: "",
    npwp: "",
    deskripsi: "",
    qris_statis: "",
    qris_foto_path: "",
    logo_path: "",
  });
  const [qrisPreview, setQrisPreview] = useState("");
  const [logoPreview, setLogoPreview] = useState("");
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  // True bila perangkat ini Client PC — data toko dikelola Server.
  const [isClientPc, setIsClientPc] = useState(false);

  useEffect(() => {
    invoke("get_toko")
      .then((toko) => {
        setForm({
          nama_toko: toko?.nama_toko || "",
          alamat: toko?.alamat || "",
          telepon: toko?.telepon || "",
          email: toko?.email || "",
          website: toko?.website || "",
          npwp: toko?.npwp || "",
          deskripsi: toko?.deskripsi || "",
          qris_statis: toko?.qris_statis || "",
          qris_foto_path: toko?.qris_foto_path || "",
          logo_path: toko?.logo_path || "",
        });
      })
      .catch((error) => {
        const _m = String(error);
        if (!_m.includes("no such table") && !_m.includes("no such column")) addToast(_m, "error");
      })
      .finally(() => setLoading(false));
  }, [addToast]);

  /**
   * Deteksi mode Client PC sekali saat halaman dibuka.
   *
   * Side effects:
   * - Tidak menulis apa pun; hanya state lokal `isClientPc`.
   * - Gagal membaca config diperlakukan sebagai bukan Client PC agar
   *   perilaku lama (standalone/server) tidak berubah.
   */
  useEffect(() => {
    let cancelled = false;
    invoke("get_runtime_config")
      .then((config) => {
        if (!cancelled) setIsClientPc(config?.mode === "client_pc");
      })
      .catch(() => {});
    return () => { cancelled = true; };
  }, []);

  /**
   * Pilih gambar QRIS statis (maks 2 MB, lokal saja).
   *
   * Parameters:
   * - `file`: File gambar dari DropZoneImport.
   *
   * Returns:
   * - `void` — hasil dibaca sebagai data URL ke `qrisPreview`.
   *
   * Side effects:
   * - State `qrisPreview`; tidak ada IPC tulis.
   * - Dibatalkan (dengan toast) pada Client PC.
   */
  const handleQrisFoto = (file) => {
    if (isClientPc) return addToast("Gambar QRIS dikelola oleh Server", "error");
    if (!file.type.startsWith("image/")) return addToast("File QRIS harus berupa gambar", "error");
    if (file.size > QRIS_FOTO_MAX_BYTES) return addToast("Ukuran gambar QRIS maksimal 2MB", "error");
    const reader = new FileReader();
    reader.onload = () => setQrisPreview(String(reader.result));
    reader.readAsDataURL(file);
  };

  /**
   * Pilih file logo perusahaan (maks 200 KB).
   *
   * Parameters:
   * - `file`: File gambar dari DropZoneImport.
   *
   * Returns:
   * - `void` — hasil dibaca sebagai data URL ke `logoPreview`.
   *
   * Side effects:
   * - State `logoPreview`; tidak ada IPC tulis.
   * - Dibatalkan (dengan toast) pada Client PC.
   */
  const handleLogo = (file) => {
    if (isClientPc) return addToast("Logo toko dikelola oleh Server", "error");
    if (!file.type.startsWith("image/")) return addToast("Logo harus berupa gambar", "error");
    if (file.size > LOGO_MAX_BYTES) return addToast("Ukuran logo maksimal 200KB", "error");
    const reader = new FileReader();
    reader.onload = () => setLogoPreview(String(reader.result));
    reader.readAsDataURL(file);
  };

  /**
   * Hapus logo tersimpan lewat `clear_toko_logo`.
   *
   * Returns:
   * - `Promise<void>`
   *
   * Side effects:
   * - Menghapus file logo + mengosongkan `logo_path` di database.
   * - Tidak melakukan apa pun pada Client PC.
   */
  const removeLogo = async () => {
    if (isClientPc) return;
    try {
      await invoke("clear_toko_logo");
      setForm((f) => ({ ...f, logo_path: "" }));
      setLogoPreview("");
      window.dispatchEvent(new Event("toko-saved"));
      addToast("Logo dihapus", "success");
    } catch (e) {
      addToast(`Gagal hapus logo: ${e}`, "error");
    }
  };

  /**
   * Simpan identitas toko (termasuk logo & gambar QRIS baru).
   *
   * Parameters:
   * - `event`: submit event form.
   *
   * Returns:
   * - `Promise<void>`
   *
   * Side effects:
   * - `save_toko_foto`, `save_toko_logo`, lalu `save_toko` di database.
   * - Mengosongkan preview dan memicu event `toko-saved`.
   * - Dibatalkan lebih awal pada Client PC: tidak ada IPC tulis sama sekali.
   */
  const save = async (event) => {
    event.preventDefault();
    if (isClientPc) {
      addToast("Data toko dikelola oleh Server Kasir", "error");
      return;
    }
    if (!form.nama_toko.trim()) return addToast("Nama toko wajib diisi", "error");
    setSaving(true);
    try {
      let qrisFotoPath = form.qris_foto_path;
      if (qrisPreview) {
        qrisFotoPath = await invoke("save_toko_foto", { fotoBase64: qrisPreview.split(",")[1] });
      }
      let logoPath = form.logo_path;
      if (logoPreview) {
        logoPath = await invoke("save_toko_logo", { fotoBase64: logoPreview.split(",")[1] });
      }
      await invoke("save_toko", {
        input: Object.fromEntries(
          Object.entries({
            ...form,
            qris_foto_path: qrisFotoPath,
            logo_path: logoPath,
          }).map(([key, value]) => [key, typeof value === "string" ? value.trim() || null : value || null]),
        ),
      });
      setForm((current) => ({
        ...current,
        qris_foto_path: qrisFotoPath || "",
        logo_path: logoPath || "",
      }));
      setQrisPreview("");
      setLogoPreview("");
      window.dispatchEvent(new Event("toko-saved"));
      addToast("Identitas toko disimpan", "success");
    } catch (error) {
      addToast(`Gagal menyimpan identitas toko: ${error}`, "error");
    } finally {
      setSaving(false);
    }
  };

  const logoSrc = logoPreview || (form.logo_path ? convertFileSrc(form.logo_path) : "");
  const qrisSrc = qrisPreview || (form.qris_foto_path ? convertFileSrc(form.qris_foto_path) : "");

  return (
    <PageShell
      eyebrow="PENGATURAN TOKO"
      title="Data Perusahaan"
      description={
        isClientPc
          ? "Data toko hanya-baca di perangkat ini karena dikelola oleh Server Kasir."
          : "Kelola identitas perusahaan dan informasi yang tampil pada struk serta layar login."
      }
      loading={loading}
    >
      {isClientPc && (
        <ServerManagedBanner
          icon="dns"
          description="Profil toko, logo, dan gambar QRIS dikelola di Server Kasir. Perubahan di Server otomatis dipakai perangkat ini setelah sinkronisasi katalog. Kolom di bawah hanya untuk dilihat."
        />
      )}

      <InfoNote>
        Logo perusahaan tampil di layar login. Data lain tampil pada struk.
        Batas unggah: logo maks 200KB, gambar QRIS maks 2MB.
      </InfoNote>

      <form onSubmit={save} className="profile-form">
        <div className="profile-grid">
          <div className="profile-col">
            {/* Kartu 1: Brand & Identitas */}
            <section className="profile-card">
              <div className="profile-card__header">
                <span className="material-symbols-outlined profile-card__icon">storefront</span>
                <div>
                  <h2 className="profile-card__title">Brand &amp; Identitas</h2>
                  <p className="profile-card__subtitle">Logo dan nama resmi toko untuk struk &amp; layar login</p>
                </div>
              </div>

              <div className="profile-card__body">
                <div>
                  <label className="input-label">Logo Perusahaan</label>
                  <p className="profile-hint">PNG / JPG / WEBP — maks 200KB. Ditampilkan di login.</p>
                  <div
                    className="dropzone-wrap"
                    aria-disabled={isClientPc || undefined}
                    style={isClientPc ? { pointerEvents: "none", opacity: 0.45 } : undefined}
                  >
                    <DropZoneImport
                      title="Upload Logo"
                      subtitle="PNG, JPG, WEBP — maks 200KB"
                      icon="image"
                      accept="image/*"
                      onFile={handleLogo}
                    />
                  </div>
                  {logoSrc ? (
                    <div className="profile-logo-preview">
                      <img src={logoSrc} alt="Logo perusahaan" className="profile-logo-preview__img" />
                      <div className="profile-logo-preview__meta">
                        <strong>Logo aktif</strong>
                        <span>{logoPreview ? "Belum disimpan — tekan Simpan" : "Tersimpan di data toko"}</span>
                      </div>
                      <button
                        type="button"
                        className="btn-secondary profile-touch-btn"
                        onClick={() => {
                          if (logoPreview) setLogoPreview("");
                          else removeLogo();
                        }}
                        disabled={isClientPc}
                        title={isClientPc ? "Dikelola oleh Server (hanya baca)" : undefined}
                        style={isClientPc ? { opacity: 0.45, cursor: "not-allowed" } : undefined}
                      >
                        Hapus
                      </button>
                    </div>
                  ) : null}
                </div>

                <label className="input-label">
                  Nama Toko / Perusahaan
                  <input
                    className="input-field profile-input"
                    value={form.nama_toko}
                    onChange={(e) => setForm({ ...form, nama_toko: e.target.value })}
                    required
                    disabled={isClientPc}
                  />
                </label>

                <label className="input-label">
                  Deskripsi
                  <textarea
                    className="input-field profile-input"
                    rows={2}
                    value={form.deskripsi}
                    onChange={(e) => setForm({ ...form, deskripsi: e.target.value })}
                    disabled={isClientPc}
                  />
                </label>
              </div>
            </section>

            {/* Kartu 2: Kontak & Legalitas */}
            <section className="profile-card">
              <div className="profile-card__header">
                <span className="material-symbols-outlined profile-card__icon">contact_mail</span>
                <div>
                  <h2 className="profile-card__title">Kontak &amp; Legalitas</h2>
                  <p className="profile-card__subtitle">Alamat, kontak pelanggan, dan NPWP badan usaha</p>
                </div>
              </div>

              <div className="profile-card__body">
                <label className="input-label">
                  Alamat
                  <textarea
                    className="input-field profile-input"
                    rows={2}
                    value={form.alamat}
                    onChange={(e) => setForm({ ...form, alamat: e.target.value })}
                    disabled={isClientPc}
                  />
                </label>

                <div className="profile-form-row">
                  <label className="input-label">
                    Telepon
                    <input
                      className="input-field profile-input"
                      value={form.telepon}
                      onChange={(e) => setForm({ ...form, telepon: e.target.value })}
                      disabled={isClientPc}
                    />
                  </label>
                  <label className="input-label">
                    Email
                    <input
                      className="input-field profile-input"
                      type="email"
                      value={form.email}
                      onChange={(e) => setForm({ ...form, email: e.target.value })}
                      disabled={isClientPc}
                    />
                  </label>
                </div>

                <div className="profile-form-row">
                  <label className="input-label">
                    Website
                    <input
                      className="input-field profile-input"
                      value={form.website}
                      onChange={(e) => setForm({ ...form, website: e.target.value })}
                      disabled={isClientPc}
                    />
                  </label>
                  <label className="input-label">
                    NPWP
                    <input
                      className="input-field profile-input"
                      value={form.npwp}
                      onChange={(e) => setForm({ ...form, npwp: e.target.value })}
                      disabled={isClientPc}
                    />
                  </label>
                </div>
              </div>
            </section>
          </div>

          <div className="profile-col">
            {/* Kartu 3: Pembayaran QRIS Statis */}
            <section className="profile-card">
              <div className="profile-card__header">
                <span className="material-symbols-outlined profile-card__icon">qr_code_2</span>
                <div>
                  <h2 className="profile-card__title">Pembayaran QRIS Statis</h2>
                  <p className="profile-card__subtitle">Payload string atau gambar QRIS untuk pembayaran kasir</p>
                </div>
              </div>

              <div className="profile-card__body">
                <label className="input-label">
                  QRIS Statis
                  <textarea
                    className="input-field profile-input"
                    rows={3}
                    value={form.qris_statis}
                    onChange={(e) => setForm({ ...form, qris_statis: e.target.value })}
                    placeholder="Tempel payload QRIS statis (opsional)"
                    disabled={isClientPc}
                  />
                </label>

                <div>
                  <label className="input-label">Gambar QRIS</label>
                  <div
                    className="dropzone-wrap"
                    style={isClientPc
                      ? { marginTop: 6, pointerEvents: "none", opacity: 0.45 }
                      : { marginTop: 6 }}
                    aria-disabled={isClientPc || undefined}
                  >
                    <DropZoneImport
                      title="Upload Gambar QRIS"
                      subtitle="PNG, JPG, WEBP — maks 2MB (khusus QRIS)"
                      icon="qr_code_scanner"
                      accept="image/*"
                      onFile={handleQrisFoto}
                    />
                  </div>
                  {qrisSrc ? (
                    <div className="dropzone-preview" style={{ marginTop: 12 }}>
                      <img src={qrisSrc} alt="QRIS toko" />
                      {qrisPreview && (
                        <button
                          type="button"
                          className="dropzone-preview__remove material-symbols-outlined"
                          onClick={() => setQrisPreview("")}
                          disabled={isClientPc}
                          style={isClientPc ? { opacity: 0.45, cursor: "not-allowed" } : undefined}
                        >
                          close
                        </button>
                      )}
                    </div>
                  ) : null}
                </div>
              </div>
            </section>
          </div>
        </div>

        <div className="profile-actions">
          <button
            type="submit"
            className="btn-primary profile-save-btn"
            disabled={saving || isClientPc}
            style={{ minHeight: 44 }}
          >
            <span className="material-symbols-outlined">save</span>
            {saving ? "Menyimpan..." : "Simpan Identitas Toko"}
          </button>
          {isClientPc && (
            <p style={{ fontSize: 12, color: "var(--color-on-surface-variant)", margin: 0 }}>
              Tombol simpan dinonaktifkan: data toko dikelola di Server Kasir.
            </p>
          )}
        </div>
      </form>
    </PageShell>
  );
}
