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
 *   ditampilkan agar pairing tidak berpura-pura berhasil. Pengecualian: error
 *   "Setup awal sudah selesai" saat pairing ulang Android dianggap sukses
 *   karena setup memang sudah tersimpan.
 *
 * Semua warna memakai token global `:root`; tidak ada warna heksadesimal.
 */
import { useCallback, useEffect, useRef, useState } from "react";
import jsQR from "jsqr";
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

/** Elemen yang dapat menerima fokus saat bottom-sheet terbuka. */
const SHEET_FOCUSABLE = [
  "button:not([disabled])",
  "[href]",
  "input:not([disabled])",
  "select:not([disabled])",
  '[tabindex]:not([tabindex="-1"])',
].join(",");

/**
 * Bottom sheet aksibel untuk panduan dan langkah pemulihan pairing.
 *
 * @param {{
 *   title: string,
 *   onClose: () => void,
 *   children: React.ReactNode,
 * }} props
 * - `title`: judul sheet yang dipakai sebagai label dialog.
 * - `onClose`: dipanggil saat Tutup, Escape, atau backdrop ditekan.
 * - `children`: konten sheet yang dapat di-scroll.
 * @returns {JSX.Element} Sheet modal dengan focus trap.
 *
 * Side effects: memindahkan fokus ke tombol Tutup, menjebak Tab, menangani
 * Escape, dan mengembalikan fokus ke elemen sebelumnya saat ditutup.
 */
function PairingSheet({ title, onClose, children }) {
  const sheetRef = useRef(null);
  const closeRef = useRef(null);
  const onCloseRef = useRef(onClose);

  // Simpan callback terbaru tanpa mengulang efek focus trap saat induk render ulang.
  useEffect(() => {
    onCloseRef.current = onClose;
  }, [onClose]);

  useEffect(() => {
    const previous = document.activeElement;
    const timer = window.setTimeout(() => closeRef.current?.focus(), 0);

    /** Tangani Escape dan jebak fokus di dalam sheet. */
    const handleKeyDown = (event) => {
      if (event.key === "Escape") {
        event.preventDefault();
        onCloseRef.current();
        return;
      }
      if (event.key !== "Tab") return;
      const root = sheetRef.current;
      if (!root) return;
      const nodes = Array.from(root.querySelectorAll(SHEET_FOCUSABLE)).filter(
        (node) => node.getClientRects().length > 0,
      );
      if (nodes.length === 0) return;
      const first = nodes[0];
      const last = nodes[nodes.length - 1];
      if (event.shiftKey && document.activeElement === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first.focus();
      }
    };

    document.addEventListener("keydown", handleKeyDown, true);
    return () => {
      window.clearTimeout(timer);
      document.removeEventListener("keydown", handleKeyDown, true);
      if (previous instanceof HTMLElement && typeof previous.focus === "function") {
        previous.focus();
      }
    };
  }, []);

  return (
    <div
      className="pairing-sheet-backdrop"
      onClick={(event) => event.target === event.currentTarget && onClose()}
    >
      <div
        ref={sheetRef}
        className="pairing-sheet"
        role="dialog"
        aria-modal="true"
        aria-label={title}
        onClick={(event) => event.stopPropagation()}
      >
        <div className="pairing-sheet__header">
          <h2>{title}</h2>
          <button
            ref={closeRef}
            type="button"
            className="mobile-pairing-page__sheet-close"
            aria-label="Tutup"
            onClick={onClose}
          >
            <span className="material-symbols-outlined" aria-hidden="true">close</span>
          </button>
        </div>
        <div className="pairing-sheet__body">{children}</div>
      </div>
    </div>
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
  const [activeTab, setActiveTab] = useState("qr");
  const [scannerKey, setScannerKey] = useState(0);
  const [stepsSheet, setStepsSheet] = useState(null);
  const [urlProbe, setUrlProbe] = useState({ testing: false, health: null, error: null });
  const fileInputRef = useRef(null);

  // URL penuh memakai port 0; IP/host memakai port terpisah.
  const isFullUrl = /^https?:\/\//i.test(serverIp.trim());
  const effectivePort = isFullUrl ? 0 : serverPort;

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

  /** Bersihkan status probe IP dan status probe URL penuh sekaligus. */
  const clearAllStatus = useCallback(() => {
    clearStatus();
    setUrlProbe({ testing: false, health: null, error: null });
  }, [clearStatus]);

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
        const message = String(err?.message || err || "");
        // Re-pairing Android: backend menolak setup kedua, tetapi setup sudah
        // selesai dan kredensial pairing baru sudah tersimpan. Anggap sukses.
        if (!message.includes("Setup awal sudah selesai")) {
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
      clearAllStatus();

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
    [clearAllStatus, completeSetup, getRemainingQrSeconds, runtimeConfig],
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
   * Dekode Kode QR dari berkas gambar yang dipilih pengguna.
   *
   * Token Pairing hanya masuk state React lewat `handleDetected`; tidak ada
   * pencatatan payload atau isi berkas ke log.
   *
   * @param {React.ChangeEvent<HTMLInputElement>} event - Event input berkas.
   * @returns {Promise<void>}
   *
   * Side effects: mengisi state bila Kode QR terbaca, atau menampilkan kartu
   * diagnosis bila gambar tidak memuat Kode QR.
   */
  const handleQrImageSelected = useCallback(
    async (event) => {
      const file = event.target.files?.[0];
      event.target.value = "";
      if (!file || verifying) return;
      try {
        const bitmap = await createImageBitmap(file);
        const canvas = document.createElement("canvas");
        canvas.width = bitmap.width;
        canvas.height = bitmap.height;
        const context = canvas.getContext("2d", { willReadFrequently: true });
        context.drawImage(bitmap, 0, 0);
        bitmap.close?.();
        const pixels = context.getImageData(0, 0, canvas.width, canvas.height);
        const decoded = jsQR(pixels.data, pixels.width, pixels.height);
        if (!decoded?.data) {
          setFormattedError(
            formatPairingError({
              code: "invalid_payload",
              message: "Gambar tidak memuat Kode QR yang valid",
              attempted_ips: [],
              retry_after_seconds: null,
            }),
          );
          return;
        }
        handleDetected(decoded.data);
      } catch {
        setFormattedError(
          formatPairingError({
            code: "invalid_payload",
            message: "Gambar tidak dapat dibaca",
            attempted_ips: [],
            retry_after_seconds: null,
          }),
        );
      }
    },
    [handleDetected, verifying],
  );

  /**
   * Ulangi pemindaian dengan kamera yang benar-benar dimulai ulang.
   *
   * @returns {void}
   */
  const handleRepeatScan = useCallback(() => {
    handleScanAgain();
    setScannerKey((value) => value + 1);
  }, [handleScanAgain]);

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
        message: "Alamat Server Kasir dan Token Pairing wajib diisi",
        attempted_ips: [],
        retry_after_seconds: null,
      });
      setFormattedError(formatted);
      return;
    }
    runVerification({
      mode: "manual",
      serverIp: ip,
      port: effectivePort,
      pairingToken: token,
    });
  }, [cooldownSeconds, effectivePort, pairingToken, runVerification, serverIp, verifying]);

  /**
   * Uji sambungan tanpa menyimpan konfigurasi.
   *
   * URL penuh (http/https) dikirim dengan `port: 0` sesuai kontrak IPC R1.
   * Alamat IP/host memakai hook bersama dengan port terpisah.
   *
   * @returns {Promise<void>}
   */
  const handleTestConnection = useCallback(async () => {
    clearAllStatus();
    const ip = serverIp.trim();
    if (!ip) return;
    if (isFullUrl) {
      setUrlProbe({ testing: true, health: null, error: null });
      try {
        const result = await invoke("probe_server_health", { serverIp: ip, port: 0 });
        setUrlProbe({ testing: false, health: result, error: null });
      } catch (err) {
        setUrlProbe({ testing: false, health: null, error: formatPairingError(err) });
      }
      return;
    }
    await testConnection(ip, serverPort);
  }, [clearAllStatus, isFullUrl, serverIp, serverPort, testConnection]);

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

  // Ringkasan hasil probe memakai sumber yang sesuai dengan bentuk alamat.
  const activeHealth = isFullUrl ? urlProbe.health : health;
  const activeProbeError = isFullUrl ? urlProbe.error : probeError;
  const activeTesting = isFullUrl ? urlProbe.testing : testing;

  // Status kamera memberi tahu scanner bila verifikasi/pairing gagal.
  const scannerStatus = verifying
    ? "verifying"
    : formattedError
      ? "error"
      : null;

  const manualDisabled =
    verifying || cooldownSeconds > 0 || activeTesting || !serverIp.trim() || !pairingToken.trim();

  const hintText = verifying
    ? `Menghubungkan ke Server Kasir… (${elapsedSeconds} detik)`
    : activeTab === "qr"
      ? "Arahkan kamera ke Kode QR di layar Server Kasir"
      : "Isi alamat Server Kasir dan Token Pairing";

  /**
   * Pindah tab dengan tombol panah sesuai pola ARIA tabs.
   *
   * @param {React.KeyboardEvent<HTMLButtonElement>} event - Event keyboard.
   * @returns {void}
   */
  const handleTabKeyDown = (event) => {
    if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
    event.preventDefault();
    const next = activeTab === "qr" ? "manual" : "qr";
    setActiveTab(next);
    window.requestAnimationFrame(() => {
      document.getElementById(next === "qr" ? "pairing-tab-qr" : "pairing-tab-manual")?.focus();
    });
  };

  /**
   * Buka sheet langkah pemulihan untuk error berbentuk kartu diagnosis.
   *
   * @returns {void}
   */
  const openDiagnosisSteps = () => {
    if (!formattedError) return;
    setStepsSheet({
      title: formattedError.title,
      steps: formattedError.steps,
      notice: formattedError.notice,
      attemptedIps: formattedError.attemptedIps,
    });
  };

  return (
    <div className="mobile-pairing-page">
      <header className="pairing-header">
        <div className="pairing-header__title">
          <span className="pairing-header__badge material-symbols-outlined" aria-hidden="true">
            hub
          </span>
          <h1 id="mobile-pairing-heading">Hubungkan ke Server Kasir</h1>
        </div>
        <button
          type="button"
          className="pairing-help-btn"
          aria-label="Buka panduan pairing"
          onClick={() => setShowGuide(true)}
        >
          <span className="material-symbols-outlined" aria-hidden="true">help_outline</span>
        </button>
      </header>

      <p className="pairing-subtitle">
        Pindai QR dari PC Server atau masukkan alamat server secara manual.
      </p>

      <div className="pairing-segmented" role="tablist" aria-label="Metode pairing">
        <button
          type="button"
          role="tab"
          id="pairing-tab-qr"
          aria-selected={activeTab === "qr"}
          aria-controls="pairing-panel-qr"
          tabIndex={activeTab === "qr" ? 0 : -1}
          onClick={() => setActiveTab("qr")}
          onKeyDown={handleTabKeyDown}
        >
          <span className="material-symbols-outlined" aria-hidden="true">qr_code_scanner</span>
          <span>Scan QR</span>
        </button>
        <button
          type="button"
          role="tab"
          id="pairing-tab-manual"
          aria-selected={activeTab === "manual"}
          aria-controls="pairing-panel-manual"
          tabIndex={activeTab === "manual" ? 0 : -1}
          onClick={() => setActiveTab("manual")}
          onKeyDown={handleTabKeyDown}
        >
          <span className="material-symbols-outlined" aria-hidden="true">dns</span>
          <span>Manual / URL</span>
        </button>
      </div>

      <div className="pairing-body">
        {verifying && (
          <section className="pairing-status-banner" role="status" aria-live="polite">
            <div className="pairing-card__row">
              <span className="pairing-card__icon pairing-card__icon--primary" aria-hidden="true">
                <span className="material-symbols-outlined pairing-spin">progress_activity</span>
              </span>
              <div className="pairing-card__text">
                <strong>Menyiapkan koneksi...</strong>
                <p>{elapsedSeconds} detik — tunggu respons Server Kasir.</p>
              </div>
            </div>
            <button type="button" className="btn-secondary" onClick={handleCancel}>Batal</button>
          </section>
        )}

        {setupError && (
          <section className="pairing-error-banner" role="alert">
            <div className="pairing-card__row">
              <span className="pairing-card__icon pairing-card__icon--error" aria-hidden="true">
                <span className="material-symbols-outlined">error</span>
              </span>
              <div className="pairing-card__text">
                <strong>Penyiapan Gagal</strong>
                <p>{setupError}</p>
              </div>
            </div>
            <div className="pairing-card__actions">
              <button
                type="button"
                className="btn-primary"
                onClick={retryCompleteSetup}
                disabled={verifying}
              >
                Coba Lagi
              </button>
              <button
                type="button"
                className="btn-secondary"
                onClick={() => setStepsSheet({ title: "Penyiapan Aplikasi", steps: [setupError] })}
              >
                Lihat Langkah
              </button>
            </div>
          </section>
        )}

        {formattedError && (
          <section className="pairing-error-banner" role="alert">
            <div className="pairing-card__row">
              <span className="pairing-card__icon pairing-card__icon--error" aria-hidden="true">
                <span className="material-symbols-outlined">error</span>
              </span>
              <div className="pairing-card__text">
                <strong>{formattedError.title}</strong>
                <p>{formattedError.summary}</p>
              </div>
            </div>
            <button type="button" className="btn-secondary" onClick={openDiagnosisSteps}>
              Lihat Langkah
            </button>
          </section>
        )}

        {activeProbeError && (
          <section className="pairing-error-banner" role="alert">
            <div className="pairing-card__row">
              <span className="pairing-card__icon pairing-card__icon--error" aria-hidden="true">
                <span className="material-symbols-outlined">error</span>
              </span>
              <div className="pairing-card__text">
                <strong>{activeProbeError.title}</strong>
                <p>{activeProbeError.summary}</p>
              </div>
            </div>
            <button
              type="button"
              className="btn-secondary"
              onClick={() =>
                setStepsSheet({
                  title: activeProbeError.title,
                  steps: activeProbeError.steps,
                  notice: activeProbeError.notice,
                  attemptedIps: activeProbeError.attemptedIps,
                })
              }
            >
              Lihat Langkah
            </button>
          </section>
        )}

        {cooldownSeconds > 0 && (
          <p className="pairing-banner-note" role="status" aria-live="polite">
            Tunggu {cooldownSeconds} detik sebelum mencoba lagi.
          </p>
        )}

        {activeTab === "qr" ? (
          <section
            id="pairing-panel-qr"
            role="tabpanel"
            aria-labelledby="pairing-tab-qr"
            className="pairing-qr-pane pairing-card"
          >
            <div className="pairing-viewfinder-card">
              <QrPairingScanner
                key={scannerKey}
                onDetected={handleDetected}
                disabled={verifying || Boolean(setupError)}
                externalStatus={scannerStatus}
                onScanAgain={handleScanAgain}
              />
            </div>
            <div className="pairing-hint-row">
              <span className="material-symbols-outlined" aria-hidden="true">center_focus_strong</span>
              <p className="pairing-hint">{hintText}</p>
            </div>
            <input
              ref={fileInputRef}
              type="file"
              accept="image/*"
              className="pairing-file-input"
              hidden
              onChange={handleQrImageSelected}
            />
          </section>
        ) : (
          <form
            id="pairing-panel-manual"
            role="tabpanel"
            aria-labelledby="pairing-tab-manual"
            className="pairing-manual-pane pairing-card"
            onSubmit={(event) => {
              event.preventDefault();
              handleManualConnect();
            }}
          >
            <div className="pairing-card__head">
              <h2>Konfigurasi Manual / URL</h2>
              <span className="pairing-tag">LAN / Tunnel</span>
            </div>

            <div className="pairing-field-row pairing-field-row--address">
              <div>
                <label className="input-label" htmlFor="pairing-server-ip">
                  Alamat Server (IP atau URL)
                </label>
                <div className="pairing-input-wrap">
                  <span className="material-symbols-outlined" aria-hidden="true">language</span>
                  <input
                    id="pairing-server-ip"
                    className="input-field pairing-input--icon"
                    type="text"
                    inputMode="url"
                    autoComplete="off"
                    value={serverIp}
                    onChange={(event) => {
                      setServerIp(event.target.value);
                      clearAllStatus();
                    }}
                    placeholder="192.168.1.10 atau https://toko.trycloudflare.com"
                  />
                </div>
              </div>
              {!isFullUrl && (
                <div>
                  <label className="input-label" htmlFor="pairing-server-port">
                    Port <span className="pairing-optional">(opsional untuk URL)</span>
                  </label>
                  <div className="pairing-input-wrap">
                    <span className="material-symbols-outlined" aria-hidden="true">
                      settings_ethernet
                    </span>
                    <input
                      id="pairing-server-port"
                      className="input-field pairing-input--icon"
                      type="text"
                      inputMode="numeric"
                      autoComplete="off"
                      value={serverPort}
                      onChange={(event) => {
                        setServerPort(event.target.value);
                        clearAllStatus();
                      }}
                      placeholder="8080"
                    />
                  </div>
                </div>
              )}
            </div>

            <div>
              <label className="input-label" htmlFor="pairing-token">Token Pairing</label>
              <div className="pairing-input-wrap">
                <span className="material-symbols-outlined" aria-hidden="true">key</span>
                <input
                  id="pairing-token"
                  className="input-field pairing-input--icon"
                  type="password"
                  autoComplete="off"
                  value={pairingToken}
                  onChange={(event) => setPairingToken(event.target.value)}
                  placeholder="MK-4829-POS"
                />
              </div>
            </div>

            <div className="pairing-info-note">
              <span className="material-symbols-outlined" aria-hidden="true">info</span>
              <p>
                URL Cloudflare Tunnel (https://...) didukung untuk akses jarak jauh tanpa
                konfigurasi router.
              </p>
            </div>

            {activeHealth && (
              <p className="pairing-banner-note pairing-banner-note--ok" role="status">
                <span className="material-symbols-outlined" aria-hidden="true">check_circle</span>
                Server ditemukan: {activeHealth.store_name || "Server MikroKas"}.
              </p>
            )}
            <p className="pairing-hint">{hintText}</p>
          </form>
        )}
      </div>

      <footer className="pairing-actions">
        {activeTab === "qr" ? (
          <>
            <button
              type="button"
              className="btn-secondary"
              onClick={() => fileInputRef.current?.click()}
              disabled={verifying}
            >
              <span className="material-symbols-outlined" aria-hidden="true">image</span>
              Pilih Gambar QR
            </button>
            <button type="button" className="btn-primary" onClick={handleRepeatScan} disabled={verifying}>
              <span className="material-symbols-outlined" aria-hidden="true">refresh</span>
              Ulangi
            </button>
          </>
        ) : (
          <>
            <button
              type="button"
              className="btn-secondary"
              onClick={handleTestConnection}
              disabled={activeTesting || verifying || !serverIp.trim()}
            >
              <span className="material-symbols-outlined" aria-hidden="true">network_check</span>
              {activeTesting ? "Menguji…" : "Tes Koneksi"}
            </button>
            <button
              type="button"
              className="btn-primary"
              onClick={handleManualConnect}
              disabled={manualDisabled}
            >
              <span className="material-symbols-outlined" aria-hidden="true">link</span>
              Sambungkan
            </button>
          </>
        )}
      </footer>

      {showGuide && (
        <PairingSheet title="Panduan Pairing" onClose={() => setShowGuide(false)}>
          <AndroidOnboardingTutorial isReviewMode onClose={() => setShowGuide(false)} />
        </PairingSheet>
      )}

      {stepsSheet && (
        <PairingSheet title={stepsSheet.title} onClose={() => setStepsSheet(null)}>
          {stepsSheet.notice && <p>{stepsSheet.notice}</p>}
          <ol>
            {stepsSheet.steps.map((step) => <li key={step}>{step}</li>)}
          </ol>
          {(stepsSheet.attemptedIps || []).length > 0 && (
            <p>Alamat yang dicoba: {stepsSheet.attemptedIps.join(", ")}.</p>
          )}
        </PairingSheet>
      )}

      {showUnverifiedModal && (
        <UnverifiedServerModal
          onCancel={handleCancelUnverified}
          onConfirm={handleConfirmUnverified}
        />
      )}
    </div>
  );
}
