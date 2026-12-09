/**
 * AndroidOnboardingTutorial.jsx — Panduan pertama Android (STE Indonesia).
 *
 * Menampilkan langkah-langkah dari `src/content/androidOnboardingCopy.js`.
 * Panduan dapat dilewati. Saat selesai atau dilewati, status panduan disimpan
 * lewat `mark_onboarding_tutorial_completed`. Bila penyimpanan gagal, panduan
 * tetap terbuka dan pengguna melihat toast serta peringatan inline.
 *
 * Komponen ini tidak pernah menampilkan formulir data toko.
 */
import { useMemo, useState } from "react";
import { invoke } from "../../utils/ipc";
import { useToast } from "../../hooks/useToast";
import {
  ANDROID_GLOSSARY,
  ANDROID_ONBOARDING_STEPS,
} from "../../content/androidOnboardingCopy";

/** Pesan gagal simpan; dipakai untuk toast dan peringatan inline. */
const SAVE_ERROR_MESSAGE =
  "Panduan belum tersimpan. Periksa aplikasi lalu coba lagi.";

/** Gaya tombol agar semua target sentuh minimal 44 px. */
const BUTTON_STYLE = {
  minHeight: 44,
  padding: "10px 16px",
  fontSize: 15,
  flex: "1 1 140px",
};

/** Gaya teks sekunder memakai token global. */
const MUTED_TEXT = {
  color: "var(--color-text-secondary)",
  fontSize: 14,
  lineHeight: "20px",
};

/**
 * Gaya tambahan untuk tombol sekunder yang tidak aktif.
 *
 * `global.css` belum punya aturan `.btn-secondary:disabled`, jadi state nonaktif
 * ditandai langsung agar tetap terlihat oleh pengguna.
 *
 * @param {boolean} isDisabled - True bila tombol sedang tidak aktif.
 * @returns {{ opacity: number, cursor: string } | null} Gaya tambahan atau null.
 */
function disabledAffordance(isDisabled) {
  return isDisabled ? { opacity: 0.45, cursor: "not-allowed" } : null;
}

/**
 * Panduan onboarding Android.
 *
 * @param {{
 *   onCompleted?: () => void,
 *   onClose?: () => void,
 *   isReviewMode?: boolean,
 * }} props
 * - `onCompleted`: dipanggil setelah status panduan tersimpan.
 * - `onClose`: dipanggil saat panduan dibuka ulang ("Lihat Panduan").
 * - `isReviewMode`: true bila dibuka ulang; tidak menyimpan ulang status.
 * @returns {JSX.Element} Layar panduan multi-langkah.
 *
 * Side effects:
 * - Memanggil IPC `mark_onboarding_tutorial_completed` (kecuali mode ulasan).
 * - Menampilkan toast error melalui `useToast` bila penyimpanan gagal.
 */
export default function AndroidOnboardingTutorial({
  onCompleted,
  onClose,
  isReviewMode = false,
}) {
  const { addToast } = useToast();
  const totalSteps = ANDROID_ONBOARDING_STEPS.length;

  const [stepIndex, setStepIndex] = useState(0);
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState("");
  const [glossaryOpen, setGlossaryOpen] = useState(false);

  const step = ANDROID_ONBOARDING_STEPS[stepIndex];
  const isFirstStep = stepIndex === 0;
  const isLastStep = stepIndex === totalSteps - 1;

  /** Daftar istilah sebagai pasangan tetap untuk render. */
  const glossaryEntries = useMemo(() => Object.entries(ANDROID_GLOSSARY), []);

  /**
   * Tutup panduan pada mode ulasan tanpa menyentuh database.
   *
   * @returns {void}
   */
  const closeReview = () => {
    if (onClose) {
      onClose();
      return;
    }
    onCompleted?.();
  };

  /**
   * Selesaikan atau lewati panduan.
   *
   * Mode ulasan langsung menutup panduan. Mode pertama menyimpan status lebih
   * dulu; bila gagal, panduan tetap terbuka dan error ditampilkan.
   *
   * @returns {Promise<void>}
   */
  const completeTutorial = async () => {
    if (isReviewMode) {
      closeReview();
      return;
    }
    if (saving) return;

    setSaving(true);
    setSaveError("");

    try {
      await invoke("mark_onboarding_tutorial_completed");
      onCompleted?.();
    } catch {
      // Jangan pernah menutup panduan saat status gagal disimpan.
      setSaveError(SAVE_ERROR_MESSAGE);
      addToast(SAVE_ERROR_MESSAGE, "error");
    } finally {
      setSaving(false);
    }
  };

  /**
   * Pindah ke langkah berikutnya.
   *
   * @returns {void}
   */
  const goNext = () => {
    setSaveError("");
    setStepIndex((current) => Math.min(current + 1, totalSteps - 1));
  };

  /**
   * Kembali ke langkah sebelumnya.
   *
   * @returns {void}
   */
  const goPrevious = () => {
    setSaveError("");
    setStepIndex((current) => Math.max(current - 1, 0));
  };

  return (
    <section
      aria-labelledby="android-tutorial-heading"
      style={{
        width: "100%",
        maxWidth: 640,
        margin: "0 auto",
        padding: 16,
        display: "flex",
        flexDirection: "column",
        gap: 16,
        fontFamily: "var(--font-family)",
        color: "var(--color-text-primary)",
      }}
    >
      <header style={{ display: "flex", flexDirection: "column", gap: 6 }}>
        <p
          style={{
            margin: 0,
            fontSize: 12,
            fontWeight: 600,
            letterSpacing: "0.04em",
            textTransform: "uppercase",
            color: "var(--color-primary-container)",
          }}
        >
          Panduan Awal
        </p>
        <h1
          id="android-tutorial-heading"
          style={{ margin: 0, fontSize: 20, lineHeight: "28px", fontWeight: 700 }}
        >
          Hubungkan HP Android ke Server Kasir
        </h1>
        <p style={{ ...MUTED_TEXT, margin: 0 }}>
          Ikuti {totalSteps} langkah singkat ini. Panduan dapat dilewati kapan saja.
        </p>
      </header>

      {/* Peringatan inline saat status panduan gagal disimpan. */}
      {saveError && (
        <div
          role="alert"
          style={{
            background: "var(--color-error-container)",
            color: "var(--color-text-primary)",
            border: "1px solid var(--color-error)",
            borderRadius: 8,
            padding: 12,
            fontSize: 14,
            lineHeight: "20px",
          }}
        >
          {saveError}
        </div>
      )}

      {/* Wilayah live: pembaca layar mengumumkan langkah saat berganti. */}
      <div
        aria-live="polite"
        aria-atomic="true"
        style={{ display: "flex", flexDirection: "column", gap: 16 }}
      >
        {/* Indikator langkah: teks + bar + daftar nomor langkah. */}
        <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              flexWrap: "wrap",
              gap: 8,
            }}
          >
            <span style={{ fontSize: 14, fontWeight: 600 }}>
              Langkah {step.stepNumber} dari {totalSteps}
            </span>
            <span style={{ ...MUTED_TEXT, overflowWrap: "break-word" }}>
              {step.title}
            </span>
          </div>

          <div
            role="progressbar"
            aria-label="Kemajuan panduan"
            aria-valuemin={1}
            aria-valuemax={totalSteps}
            aria-valuenow={step.stepNumber}
            aria-valuetext={`Langkah ${step.stepNumber} dari ${totalSteps}`}
            style={{
              height: 6,
              borderRadius: 999,
              background: "var(--color-surface-container)",
              overflow: "hidden",
            }}
          >
            <div
              style={{
                width: `${(step.stepNumber / totalSteps) * 100}%`,
                height: "100%",
                background: "var(--color-primary)",
                transition: "width 0.2s ease",
              }}
            />
          </div>

          <ol
            aria-label="Daftar langkah panduan"
            style={{
              listStyle: "none",
              margin: 0,
              padding: 0,
              display: "flex",
              flexWrap: "wrap",
              gap: 8,
            }}
          >
            {ANDROID_ONBOARDING_STEPS.map((item) => {
              const active = item.stepNumber === step.stepNumber;
              return (
                <li
                  key={item.id}
                  aria-current={active ? "step" : undefined}
                  aria-label={`Langkah ${item.stepNumber}: ${item.title}`}
                  style={{
                    width: 28,
                    height: 28,
                    borderRadius: 999,
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "center",
                    fontSize: 13,
                    fontWeight: 600,
                    background: active
                      ? "var(--color-primary-container)"
                      : "var(--color-surface-container)",
                    color: active
                      ? "var(--color-on-primary)"
                      : "var(--color-on-surface-variant)",
                  }}
                >
                  {item.stepNumber}
                </li>
              );
            })}
          </ol>
        </div>

        <article
          className="card"
          style={{ display: "flex", flexDirection: "column", gap: 12 }}
        >
          <h2 style={{ margin: 0, fontSize: 17, lineHeight: "24px", fontWeight: 700 }}>
            {step.title}
          </h2>
          <p style={{ ...MUTED_TEXT, margin: 0 }}>{step.summary}</p>

          <ol
            style={{
              margin: 0,
              paddingLeft: 20,
              display: "flex",
              flexDirection: "column",
              gap: 8,
            }}
          >
            {step.instructions.map((instruction) => (
              <li
                key={instruction}
                style={{
                  fontSize: 15,
                  lineHeight: "22px",
                  overflowWrap: "break-word",
                }}
              >
                {instruction}
              </li>
            ))}
          </ol>

          {step.tip && (
            <p
              style={{
                margin: 0,
                padding: 12,
                borderRadius: 8,
                background: "var(--color-primary-fixed)",
                color: "var(--color-text-primary)",
                fontSize: 14,
                lineHeight: "20px",
              }}
            >
              <strong>Catatan: </strong>
              {step.tip}
            </p>
          )}
        </article>
      </div>

      {/* Glosarium ringkas: tombol 44 px + daftar istilah tetap. */}
      <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
        <button
          type="button"
          className="btn-secondary"
          style={{
            ...BUTTON_STYLE,
            width: "100%",
            ...disabledAffordance(saving),
          }}
          aria-expanded={glossaryOpen}
          aria-controls="android-tutorial-glossary"
          onClick={() => setGlossaryOpen((open) => !open)}
          disabled={saving}
        >
          {glossaryOpen ? "Sembunyikan Istilah" : "Lihat Istilah Penting"}
        </button>

        {/* Selalu terpasang agar `aria-controls` tetap menunjuk elemen valid. */}
        <section
          id="android-tutorial-glossary"
          className="card"
          hidden={!glossaryOpen}
          aria-label="Istilah Penting"
          style={{
            display: glossaryOpen ? "flex" : "none",
            flexDirection: "column",
            gap: 8,
          }}
        >
          <h2 style={{ margin: 0, fontSize: 15, lineHeight: "22px", fontWeight: 700 }}>
            Istilah Penting
          </h2>
          <dl style={{ margin: 0, display: "flex", flexDirection: "column", gap: 8 }}>
            {glossaryEntries.map(([term, definition]) => (
              <div key={term} style={{ display: "flex", flexDirection: "column", gap: 2 }}>
                <dt style={{ fontSize: 14, fontWeight: 600 }}>{term}</dt>
                <dd style={{ ...MUTED_TEXT, margin: 0 }}>{definition}</dd>
              </div>
            ))}
          </dl>
        </section>
      </div>

      {/* Navigasi langkah. */}
      <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
        <button
          type="button"
          className="btn-secondary"
          style={{
            ...BUTTON_STYLE,
            ...disabledAffordance(isFirstStep || saving),
          }}
          onClick={goPrevious}
          disabled={isFirstStep || saving}
        >
          Sebelumnya
        </button>

        {isLastStep ? (
          <button
            type="button"
            className="btn-primary"
            style={BUTTON_STYLE}
            onClick={completeTutorial}
            disabled={saving}
          >
            {saving ? "Menyimpan..." : "Mulai Hubungkan"}
          </button>
        ) : (
          <button
            type="button"
            className="btn-primary"
            style={BUTTON_STYLE}
            onClick={goNext}
            disabled={saving}
          >
            Berikutnya
          </button>
        )}
      </div>

      <button
        type="button"
        className="btn-secondary"
        style={{
          ...BUTTON_STYLE,
          width: "100%",
          ...disabledAffordance(saving),
        }}
        onClick={completeTutorial}
        disabled={saving}
      >
        {isReviewMode ? "Tutup Panduan" : "Lewati Panduan"}
      </button>
    </section>
  );
}
