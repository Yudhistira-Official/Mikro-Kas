/**
 * QrPairingScanner.jsx — Pemindai Kode QR pairing dengan mesin status 7 keadaan.
 *
 * Keadaan internal kamera:
 *   idle -> starting --(kamera siap)--> scanning
 *              |                          |
 *        (gagal / 8 detik)            (QR terbaca)
 *              v                          v
 *         camera_error          verifying | success | error
 *
 * Tiga keadaan terakhir (`verifying`, `success`, `error`) dikendalikan induk
 * lewat prop `externalStatus` karena hasil verifikasi terjadi di
 * `MobilePairing.jsx`. Bila `externalStatus` kosong, komponen memakai keadaan
 * kamera internal.
 *
 * Catatan penting:
 * - `onDetected` disimpan pada `useRef` agar re-render induk tidak mematikan
 *   dan menyalakan ulang kamera.
 * - Tidak ada textarea JSON mentah. Input manual ada di formulir terstruktur
 *   pada `MobilePairing.jsx`.
 * - Tidak ada warna heksadesimal literal; semua warna memakai token global.
 */
import { useCallback, useEffect, useRef, useState } from "react";
import { BrowserQRCodeReader } from "@zxing/browser";

/** Batas waktu kamera harus mulai mengalirkan gambar (milidetik). */
export const CAMERA_START_TIMEOUT_MS = 8000;

/** Label ringkas untuk setiap keadaan mesin status. */
const STATUS_LABELS = Object.freeze({
  idle: "Kamera belum aktif",
  starting: "Menyalakan kamera…",
  scanning: "Arahkan kamera ke Kode QR di layar Server Kasir",
  camera_error: "Kamera tidak dapat dipakai",
  verifying: "Memverifikasi Kode QR…",
  success: "Pairing berhasil",
  error: "Pairing gagal",
});

/** Gaya dasar tombol agar target sentuh minimal 44 px. */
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
 * @param {boolean} isDisabled - True bila tombol sedang tidak aktif.
 * @returns {{ opacity: number, cursor: string } | null} Gaya tambahan atau null.
 */
function disabledAffordance(isDisabled) {
  return isDisabled ? { opacity: 0.45, cursor: "not-allowed" } : null;
}

/**
 * Pemindai QR pairing.
 *
 * @param {{
 *   onDetected?: (text: string) => void,
 *   disabled?: boolean,
 *   externalStatus?: "verifying" | "success" | "error" | null,
 *   onScanAgain?: () => void,
 * }} props
 * - `onDetected`: dipanggil sekali saat Kode QR terbaca.
 * - `disabled`: true bila pemindaian harus berhenti (mis. verifikasi berjalan).
 * - `externalStatus`: keadaan verifikasi dari induk; menimpa keadaan kamera.
 * - `onScanAgain`: dipanggil saat tombol "Scan Ulang" ditekan agar induk
 *   membersihkan kartu error dan mengizinkan pemindaian ulang.
 * @returns {JSX.Element} Kotak kamera + panel status.
 *
 * Side effects:
 * - Meminta izin kamera lewat `getUserMedia` (melalui ZXing).
 * - Menghentikan semua track kamera pada unmount, reset, dan error.
 */
export default function QrPairingScanner({
  onDetected,
  disabled = false,
  externalStatus = null,
  onScanAgain,
}) {
  const videoRef = useRef(null);
  const controlsRef = useRef(null);
  const startTimerRef = useRef(null);
  const onDetectedRef = useRef(onDetected);

  // Simpan callback terbaru tanpa memicu ulang efek kamera.
  useEffect(() => {
    onDetectedRef.current = onDetected;
  }, [onDetected]);

  // Keadaan kamera internal: idle | starting | scanning | camera_error
  const [cameraState, setCameraState] = useState("idle");
  const [cameraError, setCameraError] = useState("");
  // Menaikkan nilai ini memaksa efek kamera berjalan ulang ("Scan Ulang").
  const [restartKey, setRestartKey] = useState(0);

  const status = externalStatus || cameraState;
  const showVideo =
    !disabled && !externalStatus && cameraState !== "camera_error";

  /** Hentikan semua track kamera yang masih aktif. */
  const stopCamera = useCallback(() => {
    try {
      controlsRef.current?.stop();
    } catch {
      // Kontrol kamera mungkin sudah berhenti; abaikan.
    }
    controlsRef.current = null;
  }, []);

  /** Bersihkan timer batas waktu kamera. */
  const clearStartTimer = useCallback(() => {
    if (startTimerRef.current) {
      clearTimeout(startTimerRef.current);
      startTimerRef.current = null;
    }
  }, []);

  useEffect(() => {
    // Kamera hanya menyala saat induk tidak sedang menampilkan status lain.
    if (disabled || externalStatus) {
      return undefined;
    }

    let active = true;
    const reader = new BrowserQRCodeReader();
    setCameraState("starting");
    setCameraError("");

    // Batas 8 detik: kamera harus mulai mengalirkan gambar.
    startTimerRef.current = setTimeout(() => {
      if (!active) return;
      setCameraState((previous) =>
        previous === "starting" ? "camera_error" : previous,
      );
      setCameraError(
        "Kamera tidak menyala dalam 8 detik. Tutup aplikasi lain yang memakai kamera, lalu ketuk Scan Ulang.",
      );
      stopCamera();
    }, CAMERA_START_TIMEOUT_MS);

    reader
      .decodeFromVideoDevice(
        undefined,
        videoRef.current,
        (result, _err, controls) => {
          if (controls && !controlsRef.current) {
            controlsRef.current = controls;
          }
          if (!active) return;

          if (result) {
            const text = result.getText();
            clearStartTimer();
            stopCamera();
            setCameraState("scanning");
            onDetectedRef.current?.(text);
            return;
          }

          // Frame pertama yang diproses berarti kamera sudah mengalirkan gambar.
          setCameraState((previous) =>
            previous === "starting" ? "scanning" : previous,
          );
        },
      )
      .then((controls) => {
        if (!active) {
          try {
            controls?.stop();
          } catch {
            // Abaikan; stream sudah dibuang.
          }
          return;
        }
        controlsRef.current = controls;
        clearStartTimer();
        setCameraState((previous) =>
          previous === "starting" ? "scanning" : previous,
        );
      })
      .catch((err) => {
        if (!active) return;
        clearStartTimer();
        setCameraError(
          String(err?.message || err || "Kamera tidak tersedia"),
        );
        setCameraState("camera_error");
        stopCamera();
      });

    return () => {
      active = false;
      clearStartTimer();
      stopCamera();
    };
  }, [disabled, externalStatus, restartKey, clearStartTimer, stopCamera]);

  /**
   * Mulai ulang pemindaian dari keadaan bersih.
   *
   * Membersihkan error kamera, menghentikan track lama, lalu meminta induk
   * membersihkan status verifikasinya.
   *
   * @returns {void}
   */
  const handleScanAgain = useCallback(() => {
    stopCamera();
    clearStartTimer();
    setCameraError("");
    setCameraState("idle");
    setRestartKey((current) => current + 1);
    onScanAgain?.();
  }, [clearStartTimer, onScanAgain, stopCamera]);

  const showScanAgain = !disabled && !externalStatus && cameraState === "camera_error";

  return (
    <div className="qr-scanner-wrap">
      {/* Video selalu terpasang agar ZXing dapat melampirkan stream; hanya
          disembunyikan saat status lain ditampilkan. */}
      <div
        className="qr-scanner-video-box"
        style={{ display: showVideo ? "block" : "none" }}
      >
        <video
          ref={videoRef}
          className="qr-scanner-video"
          muted
          playsInline
          onPlaying={() => {
            setCameraState((previous) =>
              previous === "starting" ? "scanning" : previous,
            );
          }}
        />
        <div className="qr-scanner-frame" aria-hidden="true" />
      </div>

      {/* Teks status untuk pembaca layar; perubahan diumumkan dengan sopan. */}
      <p
        role="status"
        aria-live="polite"
        style={{ ...MUTED_TEXT, margin: 0, textAlign: "center" }}
      >
        {STATUS_LABELS[status] || STATUS_LABELS.idle}
      </p>

      {cameraState === "camera_error" && !externalStatus && (
        <div
          role="alert"
          style={{
            background: "var(--color-error-container)",
            color: "var(--color-text-primary)",
            border: "1px solid var(--color-error)",
            borderRadius: 8,
            padding: 12,
            display: "flex",
            flexDirection: "column",
            gap: 8,
          }}
        >
          <strong style={{ fontSize: 15 }}>Kamera Tidak Dapat Dipakai</strong>
          <span style={{ fontSize: 14, lineHeight: "20px" }}>
            {cameraError ||
              "Aplikasi tidak mendapat izin kamera. Periksa izin kamera di Pengaturan HP."}
          </span>
          <ol
            style={{
              margin: 0,
              paddingLeft: 20,
              fontSize: 14,
              lineHeight: "20px",
              display: "flex",
              flexDirection: "column",
              gap: 4,
            }}
          >
            <li>Periksa izin kamera di Pengaturan HP Android.</li>
            <li>Tutup aplikasi lain yang sedang memakai kamera.</li>
            <li>Ketuk Scan Ulang untuk mencoba lagi.</li>
          </ol>
        </div>
      )}

      {showScanAgain && (
        <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
          <button
            type="button"
            className="btn-secondary"
            style={{ ...BUTTON_STYLE, width: "100%" }}
            onClick={handleScanAgain}
          >
            Scan Ulang
          </button>
        </div>
      )}

      {externalStatus === "error" && (
        <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
          <button
            type="button"
            className="btn-secondary"
            style={{ ...BUTTON_STYLE, width: "100%", ...disabledAffordance(disabled) }}
            onClick={handleScanAgain}
            disabled={disabled}
          >
            Scan Ulang
          </button>
        </div>
      )}
    </div>
  );
}
