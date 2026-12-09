/**
 * MobilePairing.jsx — Layar pairing HP Android ke Server Kasir.
 *
 * Alur:
 * 1. Pindai Kode QR (kamera) atau isi formulir manual.
 * 2. Verifikasi memanggil IPC Rust (`verify_mobile_pairing_qr` /
 *    `verify_mobile_pairing_manual`) lalu `complete_initial_setup`.
 * 3. Setiap kegagalan dipetakan ke kartu diagnosis STE Indonesia lewat
 *    `formatPairingError` pada `src/content/androidOnboardingCopy.js`.
 *
 * Aturan keamanan:
 * - `pairing_token` hanya disimpan pada state React. Tidak pernah ditulis ke
 *   `localStorage`, `sessionStorage`, `console`, atau `jslog`.
 * - `complete_initial_setup` tidak boleh menelan error; kegagalan selalu
 *   ditampilkan agar pairing tidak berpura-pura berhasil.
 *
 * Semua warna memakai token global `:root`; tidak ada warna heksadesimal.
 */
import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "../utils/ipc";
import { useToast } from "../hooks/useToast";
import useServerConnection from "../hooks/useServerConnection";
import QrPairingScanner from "../components/lan/QrPairingScanner";
import AndroidOnboardingTutorial from "../components/lan/AndroidOnboardingTutorial";
import {
  formatPairingError,
  parseClientError,
} from "../content/androidOnboardingCopy";

/** Gaya tombol agar semua target sentuh minimal 44 px. */
const BUTTON_STYLE = {
  minHeight: 44,
  padding: "10px 16px",
  fontSize: 15,
  flex: "1 1 140px",
};

/** Gaya input agar semua target sentuh minimal 44 px. */
const INPUT_STYLE = {
  minHeight: 44,
  fontSize: 15,
};

/** Gaya teks sekunder memakai token global. */
const MUTED_TEXT = {
  color: "var(--color-text-secondary)",
  fontSize: 14,
  lineHeight: "20px",
};

/** Gaya kartu error berkonstras tinggi. */
const ERROR_CARD_STYLE = {
  background: "var(--color-error-container)",
  color: "var(--color-text-primary)",
  border: "1px solid var(--color-error)",
  borderRadius: 8,
  padding: 12,
  display: "flex",
  flexDirection: "column",
  gap: 8,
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
 * Bangun ulang kartu diagnosis dengan hitungan mundur terbaru.
 *
 * `formatPairingError` membaca `retry_after_seconds` dari objek error. Untuk
 * hitungan mundur hidup, nilai itu diganti dengan sisa detik saat ini.
 *
 * @param {unknown} err - Error asli dari `invoke`.
 * @param {number} seconds - Sisa detik cooldown saat ini.
 * @param {number | null} remainingQrSeconds - Sisa umur Kode QR dalam detik.
 * @returns {ReturnType<typeof formatPairingError>} Kartu diagnosis terbaru.
 */
function formatWithLiveRetry(err, seconds, remainingQrSeconds) {
  const parsed = parseClientError(err);
  return formatPairingError(
    {
      code: parsed.code,
      message: parsed.message,
      attempted_ips: parsed.attemptedIps,
      retry_after_seconds: seconds,
    },
    remainingQrSeconds,
  );
}

/**
 * Dialog konfirmasi Server Kasir versi lama (`unverified_server`).
 *
 * @param {{
 *   storeName?: string,
 *   onCancel: () => void,
 *   onConfirm: () => void,
 * }} props
 * - `onCancel`: tutup dialog tanpa menghubungkan.
 * - `onConfirm`: ulangi verifikasi dengan `allowUnverifiedServer: true`.
 * @returns {JSX.Element} Dialog modal aksesibel.
 *
 * Side effects:
 * - Memindahkan fokus ke tombol aman, menjebak Tab, menangani Escape, dan
 *   mengembalikan fokus ke elemen sebelumnya saat ditutup.
 */
function UnverifiedServerModal({ storeName, onCancel, onConfirm }) {
  const cancelRef = useRef(null);
  const confirmRef = useRef(null);

  useEffect(() => {
    const previous = document.activeElement;
    // Fokus awal pada pilihan aman ("Batal").
    cancelRef.current?.focus();

    const onKeyDown = (event) => {
      if (event.key === "Escape") {
        event.preventDefault();
        onCancel();
        return;
      }
      if (event.key !== "Tab") return;
      const focusables = [cancelRef.current, confirmRef.current].filter(Boolean);
      if (focusables.length === 0) return;
      const first = focusables[0];
      const last = focusables[focusables.length - 1];
      if (event.shiftKey && document.activeElement === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first.focus();
      }
    };

    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("keydown", onKeyDown);
      if (previous && typeof previous.focus === "function") {
        previous.focus();
      }
    };
  }, [onCancel]);

  return (
    <div className="modal-overlay">
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby="unverified-server-heading"
        aria-describedby="unverified-server-description"
        className="modal-content"
        style={{
          maxWidth: 440,
          margin: 16,
          gap: 12,
          color: "var(--color-text-primary)",
          fontFamily: "var(--font-family)",
        }}
      >
        <h2
          id="unverified-server-heading"
          style={{ margin: 0, fontSize: 18, lineHeight: "26px", fontWeight: 700 }}
        >
          Server Kasir Versi Lama
        </h2>
        <p id="unverified-server-description" style={{ ...MUTED_TEXT, margin: 0 }}>
          Server Kasir ini tidak memakai pemeriksaan identitas Server Kasir.
          Pastikan PC ini benar-benar milik toko Anda
          {storeName ? ` (${storeName})` : ""} sebelum melanjutkan.
        </p>
        <ul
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
          <li>Pastikan PC ini benar-benar milik toko Anda.</li>
          <li>Periksa nama toko pada layar konfirmasi.</li>
          <li>Ketuk Lanjutkan hanya bila nama toko sudah benar.</li>
        </ul>
        <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
          <button
            type="button"
            ref={cancelRef}
            className="btn-secondary"
            style={BUTTON_STYLE}
            onClick={onCancel}
          >
            Batal
          </button>
          <button
            type="button"
            ref={confirmRef}
            className="btn-primary"
            style={BUTTON_STYLE}
            onClick={onConfirm}
          >
            Lanjutkan Tetap Hubungkan
          </button>
        </div>
      </div>
    </div>
  );
}

/**
 * Layar pairing Android.
 *
 * @param {{
 *   runtimeConfig?: { device_name?: string } | null,
 *   onPaired?: (result: object) => void,
 * }} props
 * - `runtimeConfig`: konfigurasi runtime Rust; `device_name` dipakai sebagai
 *   nama perangkat saat verifikasi.
 * - `onPaired`: dipanggil setelah pairing dan setup awal selesai.
 * @returns {JSX.Element} Layar pairing.
 *
 * Side effects:
 * - Memanggil IPC `verify_mobile_pairing_qr`, `verify_mobile_pairing_manual`,
 *   `complete_initial_setup`, dan `probe_server_health` (lewat hook).
 * - Memancarkan event `runtime-config-changed` setelah pairing berhasil.
 */
export default function MobilePairing({ runtimeConfig, onPaired }) {
  const { addToast } = useToast();
  const {
    serverIp,
    setServerIp,
    serverPort,
    setServerPort,
    testing,
    health,
    error: probeError,
    testConnection,
    clearStatus,
  } = useServerConnection({ initialIp: "", initialPort: "8080" });

  const [verifying, setVerifying] = useState(false);
  const [elapsedSeconds, setElapsedSeconds] = useState(0);
  const [formattedError, setFormattedError] = useState(null);
  const [cooldownSeconds, setCooldownSeconds] = useState(0);
  const [pairingToken, setPairingToken] = useState("");
  const [setupError, setSetupError] = useState("");
  const [showGuide, setShowGuide] = useState(false);
  const [showUnverifiedModal, setShowUnverifiedModal] = useState(false);

  // Penghitung percobaan: hasil IPC yang datang terlambat diabaikan.
  const attemptRef = useRef(0);
  // Error terakhir untuk menghitung ulang kartu diagnosis saat cooldown berjalan.
  const lastErrorRef = useRef(null);
  // Percobaan terakhir untuk diulang dengan `allowUnverifiedServer: true`.
  const pendingAttemptRef = useRef(null);
  // Hasil pairing yang sudah tersimpan tetapi setup awal belum selesai.
  const pairedResultRef = useRef(null);
  // Waktu kedaluwarsa Kode QR (ms epoch) dari payload QR, bila ada.
  const qrExpiresAtRef = useRef(null);

  /** Sisa umur Kode QR dalam detik, atau null bila tidak diketahui. */
  const getRemainingQrSeconds = useCallback(() => {
    const expiresAt = qrExpiresAtRef.current;
    if (!expiresAt) return null;
    return Math.max(0, Math.floor((expiresAt - Date.now()) / 1000));
  }, []);

  // Hitung detik verifikasi berjalan.
  useEffect(() => {
    if (!verifying) return undefined;
    setElapsedSeconds(0);
    const id = setInterval(() => setElapsedSeconds((value) => value + 1), 1000);
    return () => clearInterval(id);
  }, [verifying]);

  // Turunkan cooldown satu detik per tick.
  useEffect(() => {
    if (cooldownSeconds <= 0) return undefined;
    const id = setTimeout(
      () => setCooldownSeconds((value) => Math.max(0, value - 1)),
      1000,
    );
    return () => clearTimeout(id);
  }, [cooldownSeconds]);

  // Hitung ulang kartu diagnosis dengan cooldown hidup.
  useEffect(() => {
    if (!lastErrorRef.current) return;
    if (cooldownSeconds <= 0) return;
    setFormattedError(
      formatWithLiveRetry(
        lastErrorRef.current,
        cooldownSeconds,
        getRemainingQrSeconds(),
      ),
    );
  }, [cooldownSeconds, getRemainingQrSeconds]);

  /**
   * Selesaikan `complete_initial_setup` setelah pairing tersimpan.
   *
   * @param {number} attemptId - ID percobaan aktif.
   * @param {object} result - Hasil `PairingVerifyResult`.
   * @returns {Promise<void>}
   *
   * Side effects:
   * - Menampilkan toast dan memanggil `onPaired` saat berhasil.
   * - Menyimpan `setupError` saat gagal; error tidak pernah ditelan.
   */
  const completeSetup = useCallback(
    async (attemptId, result) => {
      try {
        await invoke("complete_initial_setup", {
          input: { mode: "client_mobile" },
        });
      } catch (err) {
        if (attemptRef.current !== attemptId) return;
        setVerifying(false);
        pairedResultRef.current = result;
        setSetupError(
          `Pairing tersimpan, tetapi penyiapan aplikasi gagal: ${String(
            err?.message || err || "tidak diketahui",
          )}`,
        );
        return;
      }

      if (attemptRef.current !== attemptId) return;
      setVerifying(false);
      pairedResultRef.current = null;
      addToast(
        `Terhubung ke ${result?.store_name || "Server MikroKas"}`,
        "success",
      );
      window.dispatchEvent(new Event("runtime-config-changed"));
      onPaired?.(result);
    },
    [addToast, onPaired],
  );

  /**
   * Jalankan verifikasi pairing (QR atau manual).
   *
   * @param {{
   *   mode: "qr" | "manual",
   *   payloadJson?: string,
   *   serverIp?: string,
   *   port?: string | number,
   *   pairingToken?: string,
   *   allowUnverifiedServer?: boolean,
   * }} attempt - Data percobaan.
   * @returns {Promise<void>}
   *
   * Side effects:
   * - Memanggil IPC verifikasi dan `complete_initial_setup`.
   * - Memperbarui status verifikasi, kartu error, dan cooldown.
   */
  const runVerification = useCallback(
    async (attempt) => {
      const attemptId = attemptRef.current + 1;
      attemptRef.current = attemptId;

      setVerifying(true);
      setElapsedSeconds(0);
      setSetupError("");
      setFormattedError(null);
      setCooldownSeconds(0);
      lastErrorRef.current = null;
      clearStatus();

      const deviceName = runtimeConfig?.device_name || "Android";
      const allowUnverifiedServer = attempt.allowUnverifiedServer === true;

      let result;
      try {
        if (attempt.mode === "qr") {
          result = await invoke("verify_mobile_pairing_qr", {
            payloadJson: attempt.payloadJson,
            deviceName,
            allowUnverifiedServer,
          });
        } else {
          result = await invoke("verify_mobile_pairing_manual", {
            serverIp: attempt.serverIp,
            port: Number(attempt.port),
            pairingToken: attempt.pairingToken,
            deviceName,
            allowUnverifiedServer,
          });
        }
      } catch (err) {
        if (attemptRef.current !== attemptId) return;
        setVerifying(false);
        lastErrorRef.current = err;

        const formatted = formatPairingError(err, getRemainingQrSeconds());
        setFormattedError(formatted);
        if (formatted.retryAfterSeconds != null) {
          setCooldownSeconds(formatted.retryAfterSeconds);
        }

        if (formatted.isUnverifiedServer) {
          pendingAttemptRef.current = attempt;
          setShowUnverifiedModal(true);
        }
        return;
      }

      if (attemptRef.current !== attemptId) return;
      await completeSetup(attemptId, result);
    },
    [clearStatus, completeSetup, getRemainingQrSeconds, runtimeConfig],
  );

  /**
   * Ulangi `complete_initial_setup` untuk pairing yang sudah tersimpan.
   *
   * @returns {Promise<void>}
   */
  const retryCompleteSetup = useCallback(async () => {
    const attemptId = attemptRef.current + 1;
    attemptRef.current = attemptId;
    setVerifying(true);
    setElapsedSeconds(0);
    setSetupError("");
    await completeSetup(attemptId, pairedResultRef.current || {});
  }, [completeSetup]);

  /**
   * Batalkan percobaan yang sedang berjalan.
   *
   * Menaikkan penghitung percobaan agar hasil IPC yang datang terlambat
   * diabaikan.
   *
   * @returns {void}
   */
  const handleCancel = useCallback(() => {
    attemptRef.current += 1;
    setVerifying(false);
    setSetupError("");
    setFormattedError(null);
    setCooldownSeconds(0);
    lastErrorRef.current = null;
  }, []);

  /**
   * Bersihkan status setelah pengguna menekan "Scan Ulang".
   *
   * @returns {void}
   */
  const handleScanAgain = useCallback(() => {
    setFormattedError(null);
    setCooldownSeconds(0);
    lastErrorRef.current = null;
    // Error penyiapan hanya dibersihkan bila pairing memang belum tersimpan.
    if (!pairedResultRef.current) setSetupError("");
  }, []);

  /**
   * Isi formulir manual dari payload QR tanpa menyimpan apa pun.
   *
   * `pairing_token` hanya masuk state React. Bila payload memuat `expires_at`
   * atau `ttl_seconds`, sisa umur Kode QR dicatat untuk notifikasi gabungan.
   *
   * @param {string} payloadJson - Teks mentah hasil pindai.
   * @returns {void}
   */
  const prefillFromPayload = useCallback(
    (payloadJson) => {
      let parsed;
      try {
        parsed = JSON.parse(payloadJson);
      } catch {
        return;
      }
      if (!parsed || typeof parsed !== "object") return;

      if (typeof parsed.server_ip === "string" && parsed.server_ip.trim()) {
        setServerIp(parsed.server_ip.trim());
      }
      if (parsed.port != null && Number.isFinite(Number(parsed.port))) {
        setServerPort(String(parsed.port));
      }
      if (typeof parsed.pairing_token === "string" && parsed.pairing_token.trim()) {
        setPairingToken(parsed.pairing_token.trim());
      }

      if (typeof parsed.expires_at === "string") {
        const parsedAt = Date.parse(parsed.expires_at);
        qrExpiresAtRef.current = Number.isFinite(parsedAt) ? parsedAt : null;
      } else if (Number.isFinite(Number(parsed.ttl_seconds))) {
        qrExpiresAtRef.current = Date.now() + Number(parsed.ttl_seconds) * 1000;
      } else {
        qrExpiresAtRef.current = null;
      }
    },
    [setServerIp, setServerPort],
  );

  /**
   * Tangani Kode QR yang terbaca.
   *
   * @param {string} payloadJson - Teks mentah hasil pindai.
   * @returns {void}
   */
  const handleDetected = useCallback(
    (payloadJson) => {
      if (verifying) return;
      prefillFromPayload(payloadJson);
      runVerification({ mode: "qr", payloadJson });
    },
    [prefillFromPayload, runVerification, verifying],
  );

  /**
   * Hubungkan lewat formulir manual.
   *
   * @returns {void}
   */
  const handleManualConnect = useCallback(() => {
    if (verifying || cooldownSeconds > 0) return;
    const ip = serverIp.trim();
    const token = pairingToken.trim();
    if (!ip || !token) {
      const formatted = formatPairingError({
        code: "invalid_payload",
        message: "Alamat IP Server Kasir dan Token Pairing wajib diisi",
        attempted_ips: [],
        retry_after_seconds: null,
      });
      setFormattedError(formatted);
      return;
    }
    runVerification({
      mode: "manual",
      serverIp: ip,
      port: serverPort,
      pairingToken: token,
    });
  }, [cooldownSeconds, pairingToken, runVerification, serverIp, serverPort, verifying]);

  /**
   * Uji sambungan tanpa menyimpan konfigurasi.
   *
   * @returns {Promise<void>}
   */
  const handleTestConnection = useCallback(async () => {
    clearStatus();
    await testConnection(serverIp.trim(), serverPort);
  }, [clearStatus, serverIp, serverPort, testConnection]);

  /** Tutup dialog Server versi lama tanpa menghubungkan. */
  const handleCancelUnverified = useCallback(() => {
    setShowUnverifiedModal(false);
  }, []);

  /** Ulangi verifikasi dengan izin Server versi lama. */
  const handleConfirmUnverified = useCallback(() => {
    const attempt = pendingAttemptRef.current;
    setShowUnverifiedModal(false);
    if (!attempt) return;
    runVerification({ ...attempt, allowUnverifiedServer: true });
  }, [runVerification]);

  if (showGuide) {
    return (
      <div className="mobile-pairing-page">
        <div className="lan-card mobile-pairing-card">
          <AndroidOnboardingTutorial
            isReviewMode
            onClose={() => setShowGuide(false)}
          />
        </div>
      </div>
    );
  }

  const scannerStatus = verifying
    ? "verifying"
    : formattedError
      ? "error"
      : null;

  const manualDisabled =
    verifying || cooldownSeconds > 0 || !serverIp.trim() || !pairingToken.trim();

  return (
    <div className="mobile-pairing-page">
      <div className="lan-card mobile-pairing-card">
        <div className="lan-card__header">
          <div>
            <h1 className="text-headline-md" id="mobile-pairing-heading">
              Hubungkan HP ke Server Kasir
            </h1>
            <p style={{ ...MUTED_TEXT, marginTop: 4 }}>
              Pindai Kode QR di layar PC Server Kasir, atau isi data manual.
            </p>
          </div>
        </div>

        {/* Status verifikasi hidup + tombol Batal. */}
        {verifying && (
          <div
            style={{
              display: "flex",
              flexDirection: "column",
              gap: 8,
              padding: 12,
              borderRadius: 8,
              background: "var(--color-surface-container)",
              color: "var(--color-text-primary)",
            }}
          >
            <p
              role="status"
              aria-live="polite"
              style={{ margin: 0, fontSize: 15, lineHeight: "22px", fontWeight: 600 }}
            >
              Menghubungkan ke Server Kasir… ({elapsedSeconds} detik)
            </p>
            <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
              <button
                type="button"
                className="btn-secondary"
                style={BUTTON_STYLE}
                onClick={handleCancel}
              >
                Batal
              </button>
            </div>
          </div>
        )}

        {/* Kegagalan penyiapan setelah pairing tersimpan. */}
        {setupError && (
          <div role="alert" style={ERROR_CARD_STYLE}>
            <strong style={{ fontSize: 15 }}>Penyiapan Aplikasi Gagal</strong>
            <p style={{ margin: 0, fontSize: 14, lineHeight: "20px" }}>
              {setupError}
            </p>
            <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
              <button
                type="button"
                className="btn-primary"
                style={{ ...BUTTON_STYLE, ...disabledAffordance(verifying) }}
                onClick={retryCompleteSetup}
                disabled={verifying}
              >
                Coba Selesaikan Penyiapan
              </button>
            </div>
          </div>
        )}

        {/* Kartu diagnosis pairing. */}
        {formattedError && (
          <div role="alert" style={ERROR_CARD_STYLE}>
            <h2 style={{ margin: 0, fontSize: 16, lineHeight: "24px", fontWeight: 700 }}>
              {formattedError.title}
            </h2>
            <p style={{ margin: 0, fontSize: 14, lineHeight: "20px" }}>
              {formattedError.summary}
            </p>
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
              {formattedError.steps.map((step) => (
                <li key={step}>{step}</li>
              ))}
            </ol>
            {formattedError.attemptedIps.length > 0 && (
              <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
                {formattedError.attemptedIps.map((ip) => (
                  <code
                    key={ip}
                    style={{
                      background: "var(--color-surface-container)",
                      color: "var(--color-on-surface-variant)",
                      borderRadius: 4,
                      padding: "2px 6px",
                      fontFamily: "monospace",
                      fontSize: 13,
                      overflowWrap: "anywhere",
                    }}
                  >
                    {ip}
                  </code>
                ))}
              </div>
            )}
            {formattedError.notice && (
              <p
                style={{
                  margin: 0,
                  padding: 8,
                  borderRadius: 6,
                  background: "var(--color-surface-container)",
                  color: "var(--color-on-surface-variant)",
                  fontSize: 14,
                  lineHeight: "20px",
                }}
              >
                {formattedError.notice}
              </p>
            )}
          </div>
        )}

        {/* Alasan tombol nonaktif selama cooldown 429. */}
        {cooldownSeconds > 0 && (
          <p
            role="status"
            aria-live="polite"
            style={{
              margin: 0,
              padding: 10,
              borderRadius: 8,
              background: "var(--color-surface-container)",
              color: "var(--color-on-surface-variant)",
              fontSize: 14,
              lineHeight: "20px",
            }}
          >
            Tunggu {cooldownSeconds} detik sebelum mencoba lagi
          </p>
        )}        <QrPairingScanner
          onDetected={handleDetected}
          disabled={verifying || Boolean(setupError)}
          externalStatus={scannerStatus}
          onScanAgain={handleScanAgain}
        />

        {/* Formulir manual terstruktur (menggantikan textarea JSON). */}
        <section
          aria-labelledby="manual-pairing-heading"
          style={{ display: "flex", flexDirection: "column", gap: 8 }}
        >
          <h2
            id="manual-pairing-heading"
            style={{ margin: 0, fontSize: 16, lineHeight: "24px", fontWeight: 700 }}
          >
            Isi Data Manual
          </h2>

          <div>
            <label className="input-label" htmlFor="pairing-server-ip">
              Alamat IP Server Kasir
            </label>
            <input
              id="pairing-server-ip"
              className="input-field"
              style={INPUT_STYLE}
              type="text"
              inputMode="decimal"
              autoComplete="off"
              value={serverIp}
              onChange={(event) => setServerIp(event.target.value)}
              placeholder="192.168.1.50"
            />
          </div>

          <div>
            <label className="input-label" htmlFor="pairing-server-port">
              Port
            </label>
            <input
              id="pairing-server-port"
              className="input-field"
              style={INPUT_STYLE}
              type="text"
              inputMode="numeric"
              autoComplete="off"
              value={serverPort}
              onChange={(event) => setServerPort(event.target.value)}
              placeholder="8080"
            />
          </div>

          <div>
            <label className="input-label" htmlFor="pairing-token">
              Token Pairing
            </label>
            <input
              id="pairing-token"
              className="input-field"
              style={INPUT_STYLE}
              type="password"
              autoComplete="off"
              value={pairingToken}
              onChange={(event) => setPairingToken(event.target.value)}
              placeholder="Token dari layar PC"
            />
          </div>

          <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
            <button
              type="button"
              className="btn-secondary"
              style={{
                ...BUTTON_STYLE,
                ...disabledAffordance(testing || verifying),
              }}
              onClick={handleTestConnection}
              disabled={testing || verifying}
            >
              {testing ? "Menguji..." : "Uji Koneksi"}
            </button>
            <button
              type="button"
              className="btn-primary"
              style={{ ...BUTTON_STYLE, ...disabledAffordance(manualDisabled) }}
              onClick={handleManualConnect}
              disabled={manualDisabled}
            >
              Hubungkan
            </button>
          </div>

          {cooldownSeconds > 0 && (
            <p style={{ ...MUTED_TEXT, margin: 0 }}>
              Tombol Hubungkan aktif kembali setelah hitungan mundur selesai.
            </p>
          )}

          {/* Hasil uji koneksi tanpa penyimpanan. */}
          {health && (
            <div
              role="status"
              style={{
                background: "var(--color-primary-fixed)",
                color: "var(--color-text-primary)",
                border: "1px solid var(--color-primary-container)",
                borderRadius: 8,
                padding: 12,
                fontSize: 14,
                lineHeight: "20px",
              }}
            >
              Server ditemukan: {health.store_name || "Server MikroKas"}. Uji
              koneksi berhasil.
            </div>
          )}
          {probeError && (
            <div role="alert" style={ERROR_CARD_STYLE}>
              <strong style={{ fontSize: 15 }}>{probeError.title}</strong>
              <p style={{ margin: 0, fontSize: 14, lineHeight: "20px" }}>
                {probeError.summary}
              </p>
            </div>
          )}
        </section>

        <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
          <button
            type="button"
            className="btn-secondary"
            style={{ ...BUTTON_STYLE, width: "100%" }}
            onClick={() => setShowGuide(true)}
          >
            Lihat Panduan
          </button>
        </div>
      </div>

      {showUnverifiedModal && (
        <UnverifiedServerModal
          onCancel={handleCancelUnverified}
          onConfirm={handleConfirmUnverified}
        />
      )}
    </div>
  );
}
