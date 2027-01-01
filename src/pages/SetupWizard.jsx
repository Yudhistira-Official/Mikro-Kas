// ============================================================
// SetupWizard.jsx — Wizard setup awal (first-run) desktop.
// Spesifikasi: docs/designs/android-client-first-run-setup-design.md
// (Slice 3 — Phase 1 minimal bootstrap, server bind recovery, offline
// client_pc recovery).
//
// Prinsip:
// - `complete_initial_setup` dipanggil SEKALI saat submit; batal = nol tulis.
// - Uji koneksi memakai `probe_server_health` (NON-saving).
// - Mode standalone/server: password admin wajib kuat + nama toko opsional.
// - Mode client_pc: hanya Alamat IP Server Kasir + Port yang diminta.
// ============================================================
import { useCallback, useEffect, useRef, useState } from "react";
import { useNavigate } from "react-router-dom";
import { invoke } from "../utils/ipc";
import { InfoNote } from "../components/PageKit";
import { getRuntimeModesForPlatform } from "../constants/runtimeModes";
import { useServerConnection } from "../hooks/useServerConnection";

/** Gaya bersama untuk alert error/warning (kontras AA, token global.css). */
const ALERT_STYLE = {
  background: "var(--color-error-container)",
  color: "var(--color-text-primary)",
  border: "1px solid var(--color-error)",
  borderRadius: 10,
  padding: "10px 12px",
};

/** Gaya tombol nonaktif yang tetap terlihat jelas. */
const DISABLED_STYLE = { opacity: 0.45, cursor: "not-allowed" };

/** Elemen yang dapat menerima fokus di dalam sheet informasi setup. */
const SETUP_SHEET_FOCUSABLE = [
  "button:not([disabled])",
  "[href]",
  "input:not([disabled])",
  "select:not([disabled])",
  "textarea:not([disabled])",
  '[tabindex]:not([tabindex="-1"])',
].join(",");

/**
 * Sheet informasi setup dengan focus trap aksibel.
 *
 * @param {{
 *   onClose: () => void,
 *   children: React.ReactNode,
 * }} props
 * - `onClose`: dipanggil saat Tutup, Escape, atau backdrop ditekan.
 * - `children`: konten informasi yang dapat di-scroll.
 * @returns {JSX.Element} Sheet modal dengan focus trap.
 *
 * Side effects: memindahkan fokus ke tombol Tutup, menjebak Tab, menangani
 * Escape, dan mengembalikan fokus ke elemen sebelumnya saat sheet ditutup.
 */
function SetupInfoSheet({ onClose, children }) {
  const sheetRef = useRef(null);
  const closeRef = useRef(null);
  const onCloseRef = useRef(onClose);

  // Simpan callback terbaru tanpa mengulang efek focus trap saat induk render ulang.
  useEffect(() => {
    onCloseRef.current = onClose;
  }, [onClose]);

  useEffect(() => {
    const previousFocus = document.activeElement;
    const timer = window.setTimeout(() => closeRef.current?.focus(), 0);

    /** Tutup sheet pada Escape dan jebak fokus Tab di dalam sheet. */
    const handleKeyDown = (event) => {
      if (event.key === "Escape") {
        event.preventDefault();
        onCloseRef.current();
        return;
      }
      if (event.key !== "Tab") return;
      const root = sheetRef.current;
      if (!root) return;
      const nodes = Array.from(root.querySelectorAll(SETUP_SHEET_FOCUSABLE)).filter(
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
      if (previousFocus instanceof HTMLElement && typeof previousFocus.focus === "function") {
        previousFocus.focus();
      }
    };
  }, []);

  return (
    <div
      className="pairing-sheet-backdrop"
      onClick={(event) => event.target === event.currentTarget && onCloseRef.current()}
    >
      <div
        ref={sheetRef}
        className="pairing-sheet"
        role="dialog"
        aria-modal="true"
        aria-label="Informasi setup"
        onClick={(event) => event.stopPropagation()}
      >
        <div className="pairing-sheet__header">
          <h2>Informasi Setup</h2>
          <button
            ref={closeRef}
            type="button"
            className="pairing-help-btn"
            aria-label="Tutup informasi"
            onClick={() => onCloseRef.current()}
          >
            <span className="material-symbols-outlined" aria-hidden="true">close</span>
          </button>
        </div>
        <div className="pairing-sheet__body">{children}</div>
      </div>
    </div>
  );
}

export default function SetupWizard({ runtimeConfig, onDone, onComplete }) {
  const navigate = useNavigate();
  const platformOs = runtimeConfig?.platform_os || "desktop";
  const modes = getRuntimeModesForPlatform(platformOs);
  const initialMode = modes.some((item) => item.value === runtimeConfig?.mode)
    ? runtimeConfig.mode
    : "standalone";

  // Mode hasil konfigurasi tersimpan; `client_pc` dipertahankan agar pengguna
  // dapat memperbaiki alamat server tanpa kehilangan peran.
  const [mode, setMode] = useState(initialMode);
  const [modePickerOpen, setModePickerOpen] = useState(false);

  const [namaToko, setNamaToko] = useState("");
  const [password, setPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");
  // Daftar pertanyaan keamanan admin (1-3 baris) untuk pemulihan via "Lupa Password".
  const [securityQuestions, setSecurityQuestions] = useState([
    { pertanyaan: "", jawaban: "" },
  ]);
  const [serverPort, setServerPort] = useState(
    String(runtimeConfig?.server_port || 8080),
  );

  const {
    serverIp,
    setServerIp,
    serverPort: clientPort,
    setServerPort: setClientPort,
    testing,
    health,
    error: connectionError,
    testConnection,
    clearStatus,
  } = useServerConnection({
    initialIp: runtimeConfig?.server_ip || "",
    initialPort: runtimeConfig?.server_port || 8080,
  });

  const [submitting, setSubmitting] = useState(false);
  const [errorMsg, setErrorMsg] = useState("");
  const [showSetupInfo, setShowSetupInfo] = useState(false);
  const [finished, setFinished] = useState(false);
  const [serverAddr, setServerAddr] = useState("");

  // Pemulihan kegagalan bind Server LAN setelah setup tersimpan.
  const [bindRecovery, setBindRecovery] = useState(false);
  const [recoveryPort, setRecoveryPort] = useState(
    String(runtimeConfig?.server_port || 8080),
  );
  const [retrying, setRetrying] = useState(false);
  const [retryError, setRetryError] = useState("");
  const [bindError, setBindError] = useState("");

  // Pemulihan offline Client PC (hanya bila perangkat sudah ber-mode client_pc).
  const isClientRecovery = runtimeConfig?.mode === "client_pc";
  const [queue, setQueue] = useState(null);
  const [queueLoading, setQueueLoading] = useState(isClientRecovery);
  const [queueError, setQueueError] = useState("");
  const [resetStep, setResetStep] = useState("idle"); // idle | confirm | resetting
  const [acknowledged, setAcknowledged] = useState(false);
  const [resetError, setResetError] = useState("");

  const activeMode = modes.find((item) => item.value === mode) || modes[0];
  const connectedOk = Boolean(health) && !connectionError;
  const connectedName = health?.store_name || "Server MikroKas";

  const pendingCount = queue
    ? Number(queue.pending_count || 0) + Number(queue.failed_count || 0)
    : 0;
  const queueKnown = !queueLoading && !queueError && queue !== null;
  const resetting = resetStep === "resetting";

  const modeToggleRef = useRef(null);
  const modePanelRef = useRef(null);
  const confirmRef = useRef(null);
  const resetBtnRef = useRef(null);
  const prevResetStepRef = useRef("idle");

  /**
   * Muat jumlah transaksi offline (read-only) untuk panel pemulihan Client PC.
   *
   * @returns {Promise<void>}
   */
  const loadQueue = useCallback(async () => {
    setQueueLoading(true);
    setQueueError("");
    try {
      const status = await invoke("get_offline_queue_status");
      setQueue(status || { pending_count: 0, failed_count: 0, items: [] });
    } catch (err) {
      setQueue(null);
      setQueueError(String(err) || "Gagal membaca antrean offline.");
    } finally {
      setQueueLoading(false);
    }
  }, []);

  useEffect(() => {
    if (isClientRecovery) loadQueue();
  }, [isClientRecovery, loadQueue]);

  // Fokus pindah ke blok konfirmasi reset saat dibuka, dan kembali ke tombol
  // reset saat dibatalkan agar fokus tidak jatuh ke <body>.
  useEffect(() => {
    const previous = prevResetStepRef.current;
    prevResetStepRef.current = resetStep;
    if (resetStep === "confirm" && previous !== "confirm") {
      confirmRef.current?.focus();
    } else if (previous === "confirm" && resetStep === "idle") {
      resetBtnRef.current?.focus();
    }
  }, [resetStep]);

  /**
   * Navigasi panah pada radiogroup peran (roving tabindex).
   *
   * ArrowRight/ArrowDown memilih peran berikutnya, ArrowLeft/ArrowUp memilih
   * peran sebelumnya (melingkar). Fokus dipindah ke radio yang baru dipilih.
   *
   * @param {React.KeyboardEvent<HTMLDivElement>} event
   * @returns {void}
   */
  const handleModeKeyDown = (event) => {
    const arrows = ["ArrowRight", "ArrowDown", "ArrowLeft", "ArrowUp"];
    if (!arrows.includes(event.key)) return;
    event.preventDefault();
    const currentIndex = modes.findIndex((item) => item.value === mode);
    const delta =
      event.key === "ArrowRight" || event.key === "ArrowDown" ? 1 : -1;
    const nextIndex = (currentIndex + delta + modes.length) % modes.length;
    const nextMode = modes[nextIndex];
    setMode(nextMode.value);
    setErrorMsg("");
    window.requestAnimationFrame(() => {
      const node = modePanelRef.current?.querySelector(
        `[data-mode="${nextMode.value}"]`,
      );
      node?.focus();
    });
  };

  /**
   * Perbarui satu field pada baris pertanyaan keamanan tertentu.
   *
   * @param {number} index - Indeks baris yang diubah.
   * @param {"pertanyaan" | "jawaban"} field - Nama field yang diubah.
   * @param {string} value - Nilai baru dari input.
   * @returns {void}
   */
  const handleSecurityQuestionChange = (index, field, value) => {
    setSecurityQuestions((rows) =>
      rows.map((row, rowIndex) =>
        rowIndex === index ? { ...row, [field]: value } : row,
      ),
    );
  };

  /**
   * Tambahkan satu baris pertanyaan keamanan (maksimal 3 baris).
   *
   * @returns {void}
   */
  const handleAddSecurityQuestion = () => {
    setSecurityQuestions((rows) =>
      rows.length >= 3 ? rows : [...rows, { pertanyaan: "", jawaban: "" }],
    );
  };

  /**
   * Hapus satu baris pertanyaan keamanan; minimal 1 baris selalu tersisa.
   *
   * @param {number} index - Indeks baris yang dihapus.
   * @returns {void}
   */
  const handleRemoveSecurityQuestion = (index) => {
    setSecurityQuestions((rows) =>
      rows.length <= 1 ? rows : rows.filter((_, rowIndex) => rowIndex !== index),
    );
  };

  /**
   * Validasi formulir standalone/server, cermin `validate_admin_password`
   * pada `src-tauri/src/commands/setup_cmd.rs`.
   *
   * @returns {string} Pesan error pertama, atau string kosong bila valid.
   */
  const validateStoreForm = () => {
    if (password.length < 6) return "Password admin minimal 6 karakter";
    if (password.toLowerCase() === "admin")
      return "Password admin tidak boleh 'admin'";
    if (password !== confirmPassword) return "Konfirmasi password tidak sama";
    if (mode === "server") {
      const port = Number(serverPort);
      if (!Number.isInteger(port) || port < 1024 || port > 65535)
        return "Port server harus 1024–65535";
    }
    // Pertanyaan keamanan admin wajib 1-3 baris terisi penuh.
    const filled = [];
    for (const row of securityQuestions) {
      const pertanyaan = row.pertanyaan.trim();
      const jawaban = row.jawaban.trim();
      // Baris yang kedua field-nya kosong diabaikan.
      if (!pertanyaan && !jawaban) continue;
      if (!pertanyaan || !jawaban)
        return "Lengkapi pertanyaan dan jawaban keamanan";
      filled.push(pertanyaan);
    }
    if (filled.length === 0)
      return "Minimal 1 pertanyaan keamanan wajib diisi";
    if (filled.length > 3) return "Maksimal 3 pertanyaan keamanan";
    return "";
  };

  /**
   * Uji koneksi non-saving ke Server Kasir (mode client_pc).
   *
   * @returns {Promise<void>}
   */
  const handleTestConnection = async () => {
    setErrorMsg("");
    await testConnection();
  };

  /**
   * Kirim setup Phase 1 sekali jalan (`complete_initial_setup`).
   *
   * Untuk `server`, setelah commit sukses status LAN diperiksa; bila listener
   * gagal menyala, kartu pemulihan bind ditampilkan alih-alih langsung ke
   * Dashboard.
   *
   * @param {React.FormEvent<HTMLFormElement>} event
   * @returns {Promise<void>}
   */
  const handleSubmit = async (event) => {
    event.preventDefault();
    setErrorMsg("");

    if (mode === "client_pc") {
      if (!connectedOk) {
        setErrorMsg("Uji koneksi ke Server Kasir dahulu sebelum melanjutkan.");
        return;
      }
    } else {
      const validation = validateStoreForm();
      if (validation) {
        setErrorMsg(validation);
        return;
      }
    }

    setSubmitting(true);
    try {
      const input = { mode };
      if (mode === "client_pc") {
        input.server_ip = serverIp.trim();
        input.server_port = Number(clientPort);
      } else {
        input.server_port = mode === "server" ? Number(serverPort) : null;
        input.nama_toko = namaToko.trim() || null;
        input.admin_password = password;
        // Serde memakai snake_case; hanya baris yang terisi penuh yang dikirim.
        input.security_questions = securityQuestions
          .map((row) => ({
            pertanyaan: row.pertanyaan.trim(),
            jawaban: row.jawaban.trim(),
          }))
          .filter((row) => row.pertanyaan && row.jawaban);
      }

      await invoke("complete_initial_setup", { input });

      if (mode === "server") {
        const status = await invoke("get_lan_server_status").catch(() => null);
        const ip = status?.primary_ip || status?.local_ips?.[0] || "";
        const port = status?.port || Number(serverPort);
        setServerAddr(ip ? `${ip}:${port}` : `Port ${port}`);
        if (!status?.running || status?.last_lan_error) {
          setBindError(
            status?.last_lan_error ||
              "Server LAN belum berjalan. Port mungkin dipakai proses lain.",
          );
          setRecoveryPort(String(serverPort));
          setBindRecovery(true);
        } else {
          setFinished(true);
        }
      } else {
        onDone?.();
      }
    } catch (err) {
      // Flag belum diset backend saat gagal — pengguna dapat mencoba lagi.
      setErrorMsg(String(err) || "Setup gagal. Coba lagi.");
    } finally {
      setSubmitting(false);
    }
  };

  /**
   * Coba nyalakan Server LAN lagi dari kartu pemulihan bind.
   *
   * @returns {Promise<void>}
   */
  const handleRetryServer = async () => {
    const port = Number(recoveryPort);
    if (!Number.isInteger(port) || port < 1024 || port > 65535) {
      setRetryError("Port server harus 1024–65535");
      return;
    }
    setRetrying(true);
    setRetryError("");
    try {
      await invoke("set_runtime_mode", { mode: "server", serverPort: port });
      const status = await invoke("start_lan_server", { port });
      if (status?.running && !status?.last_lan_error) {
        const ip = status?.primary_ip || status?.local_ips?.[0] || "";
        setServerAddr(ip ? `${ip}:${status?.port || port}` : `Port ${port}`);
        setBindRecovery(false);
        setFinished(true);
      } else {
        setBindError(
          status?.last_lan_error ||
            "Server LAN masih belum bisa menyala. Periksa port dan firewall.",
        );
      }
    } catch (err) {
      setRetryError(String(err) || "Gagal menyalakan Server LAN.");
    } finally {
      setRetrying(false);
    }
  };

  /**
   * Selesaikan wizard lalu buka halaman Jaringan & Perangkat.
   *
   * @returns {void}
   */
  const handleOpenNetwork = () => {
    if (typeof onComplete === "function") {
      onComplete("/jaringan");
      return;
    }
    onDone?.();
    navigate("/jaringan");
  };

  /**
   * Mulai alur reset konfigurasi perangkat Client PC.
   *
   * @returns {void}
   */
  const startReset = () => {
    if (!queueKnown) return;
    setResetError("");
    setAcknowledged(false);
    setResetStep("confirm");
  };

  /**
   * Konfirmasi reset konfigurasi perangkat Client PC.
   *
   * `forceDiscardPending` hanya `true` bila pengguna sudah mencentang
   * pernyataan saat ada transaksi offline belum tersinkron.
   *
   * @returns {Promise<void>}
   */
  const confirmReset = async () => {
    if (pendingCount > 0 && !acknowledged) return;
    setResetError("");
    setResetStep("resetting");
    try {
      await invoke("reset_client_pc_device_config", {
        forceDiscardPending: pendingCount > 0,
      });
      window.dispatchEvent(new Event("runtime-config-changed"));
      onDone?.();
    } catch (err) {
      setResetError(String(err) || "Reset konfigurasi perangkat gagal.");
      setResetStep("confirm");
    }
  };

  return (
    <div className="setup-wizard-page">
      <div className="lan-card setup-wizard-card">
        <div className="lan-card__header">
          <div>
            <p
              className="sales-page__eyebrow"
              style={{ color: "var(--color-primary-container)" }}
            >
              PENGATURAN AWAL
            </p>
            <h1 className="text-headline-md" style={{ margin: 0 }}>
              Selamat Datang di MikroKas
            </h1>
            <p
              className="text-body-md"
              style={{ color: "var(--color-text-secondary)", marginTop: 4 }}
            >
              Lengkapi data singkat berikut, lalu mulai pakai.
            </p>
          </div>
        </div>

        {/* Progres ringkas hanya tampil pada viewport handphone. */}
        <div className="setup-wizard-progress setup-wizard-progress--mobile" aria-hidden="true">
          <span className={`setup-wizard-progress-dot${finished || bindRecovery ? " is-done" : ""}`} />
          <span className={`setup-wizard-progress-dot${finished || bindRecovery ? " is-done" : modePickerOpen ? " is-active" : ""}`} />
          <span className={`setup-wizard-progress-dot${finished || bindRecovery ? " is-active" : ""}`} />
        </div>

        {errorMsg && (
          <div role="alert" style={ALERT_STYLE}>
            {errorMsg}
          </div>
        )}

        {/* Pemilih peran kolaps: default ringkas untuk pemilik satu PC. */}
        {!finished && !bindRecovery && (
          <section aria-labelledby="setup-mode-title">
          <div
            style={{
              display: "flex",
              gap: 12,
              alignItems: "center",
              justifyContent: "space-between",
              flexWrap: "wrap",
              padding: "12px 14px",
              background: "var(--color-surface-container)",
              border: "1px solid var(--color-surface-border)",
              borderRadius: 12,
            }}
          >
            <div style={{ display: "flex", gap: 10, alignItems: "center" }}>
              <span
                className="material-symbols-outlined"
                aria-hidden="true"
                style={{ color: "var(--color-primary-container)" }}
              >
                {activeMode?.icon || "computer"}
              </span>
              <div>
                <p
                  id="setup-mode-title"
                  style={{ margin: 0, fontWeight: 700 }}
                >
                  {activeMode?.label || "Standalone"}
                </p>
                <p
                  className="text-body-md"
                  style={{
                    margin: 0,
                    color: "var(--color-on-surface-variant)",
                  }}
                >
                  {activeMode?.shortDesc || ""}
                </p>
              </div>
            </div>
            <button
              ref={modeToggleRef}
              type="button"
              className="btn-secondary"
              onClick={() => setModePickerOpen((open) => !open)}
              aria-expanded={modePickerOpen}
              aria-controls="setup-mode-panel"
              style={{ minHeight: "var(--r4-action-height, 44px)" }}
            >
              <span className="material-symbols-outlined">swap_horiz</span>
              {modePickerOpen ? "Tutup Pilihan Peran" : "Ubah Peran Perangkat"}
            </button>
          </div>

          <div
            id="setup-mode-panel"
            hidden={!modePickerOpen}
            style={{ marginTop: 10 }}
          >
            <div
              ref={modePanelRef}
              className="lan-mode-grid"
              role="radiogroup"
              aria-label="Peran perangkat"
              onKeyDown={handleModeKeyDown}
            >
              {modes.map((item) => (
                <button
                  key={item.value}
                  type="button"
                  role="radio"
                  aria-checked={mode === item.value}
                  tabIndex={mode === item.value ? 0 : -1}
                  data-mode={item.value}
                  className={`lan-mode-option${
                    mode === item.value ? " is-selected" : ""
                  }`}
                  onClick={() => {
                    setMode(item.value);
                    setModePickerOpen(false);
                    setErrorMsg("");
                    modeToggleRef.current?.focus();
                  }}
                >
                  <span className="material-symbols-outlined">{item.icon}</span>
                  <strong>{item.label}</strong>
                  <span
                    style={
                      mode === item.value
                        ? { color: "var(--color-on-surface-variant)" }
                        : undefined
                    }
                  >
                    {item.shortDesc}
                  </span>
                </button>
              ))}
            </div>
          </div>
          </section>
        )}

        {!finished && !bindRecovery && (
          <form className={`setup-wizard-form${isClientRecovery ? " setup-wizard-form--scroll" : ""}`} onSubmit={handleSubmit}>
            {mode === "client_pc" ? (
              <>
                <label className="input-label" htmlFor="setup-server-ip">
                  Alamat IP Server Kasir
                  <input
                    id="setup-server-ip"
                    className="input-field"
                    value={serverIp}
                    onChange={(event) => {
                      setServerIp(event.target.value);
                      clearStatus();
                    }}
                    placeholder="Contoh: 192.168.1.50"
                    autoComplete="off"
                    inputMode="numeric"
                  />
                </label>
                <label
                  className="input-label"
                  htmlFor="setup-server-port"
                  style={{ maxWidth: 180 }}
                >
                  Port
                  <input
                    id="setup-server-port"
                    className="input-field"
                    type="number"
                    value={clientPort}
                    onChange={(event) => {
                      setClientPort(event.target.value);
                      clearStatus();
                    }}
                    min={1024}
                    max={65535}
                  />
                </label>

                {connectedOk && (
                  <p
                    role="status"
                    className="text-body-md"
                    style={{
                      margin: 0,
                      padding: "8px 10px",
                      borderRadius: 10,
                      background: "var(--color-primary-fixed)",
                      color: "var(--color-text-primary)",
                      border: "1px solid var(--color-primary-fixed-dim)",
                    }}
                  >
                    Terhubung ke <strong>{connectedName}</strong>.
                  </p>
                )}
                {connectionError && (
                  <div role="alert" style={ALERT_STYLE}>
                    <strong style={{ display: "block", marginBottom: 2 }}>
                      {connectionError.title}
                    </strong>
                    <span>{connectionError.summary}</span>
                    {Array.isArray(connectionError.steps) &&
                      connectionError.steps.length > 0 && (
                        <ul style={{ margin: "6px 0 0 18px", padding: 0 }}>
                          {connectionError.steps.map((step, index) => (
                            <li key={index}>{step}</li>
                          ))}
                        </ul>
                      )}
                  </div>
                )}

                <div className="setup-wizard-actions">
                  <button
                    type="button"
                    className="btn-secondary"
                    onClick={handleTestConnection}
                    disabled={testing || submitting}
                    style={{
                      minHeight: "var(--r4-action-height, 44px)",
                      ...(testing || submitting ? DISABLED_STYLE : {}),
                    }}
                  >
                    <span className="material-symbols-outlined">
                      wifi_tethering
                    </span>
                    {testing ? "Menguji Koneksi…" : "Uji Koneksi"}
                  </button>
                  <button
                    type="submit"
                    className="btn-primary"
                    disabled={testing || submitting || !connectedOk}
                    style={{
                      minHeight: "var(--r4-action-height, 44px)",
                      ...(testing || submitting || !connectedOk
                        ? DISABLED_STYLE
                        : {}),
                    }}
                  >
                    {submitting ? "Menyimpan…" : "Mulai Pakai"}
                  </button>
                </div>
                {!connectedOk && (
                  <p
                    className="text-body-md"
                    style={{
                      margin: 0,
                      color: "var(--color-on-surface-variant)",
                    }}
                  >
                    Uji koneksi dulu sebelum memulai.
                  </p>
                )}

                <InfoNote>
                  Alamat IP dan Port tertera di layar PC Server Kasir (mode
                  Server LAN). Identitas toko dan akun login diambil otomatis
                  dari Server.
                </InfoNote>

                {isClientRecovery && (
                  <section
                    aria-labelledby="client-recovery-title"
                    style={{
                      borderTop: "1px solid var(--color-surface-border)",
                      paddingTop: 14,
                      display: "grid",
                      gap: 10,
                    }}
                  >
                    <h2
                      id="client-recovery-title"
                      style={{
                        margin: 0,
                        fontSize: 14,
                        fontWeight: 700,
                        color: "var(--color-text-primary)",
                      }}
                    >
                      Server tidak terjangkau
                    </h2>
                    <p
                      className="text-body-md"
                      style={{
                        margin: 0,
                        color: "var(--color-on-surface-variant)",
                      }}
                    >
                      Periksa Alamat IP Server Kasir dan Port. Transaksi offline
                      tetap aman sampai Anda mereset perangkat.
                    </p>
                    <div className="lan-kv-row">
                      <span>Transaksi offline belum tersinkron</span>
                      <strong>{queueLoading ? "Memuat…" : pendingCount}</strong>
                    </div>
                    {queueError && (
                      <p role="alert" className="text-body-md" style={ALERT_STYLE}>
                        {queueError}
                      </p>
                    )}
                    <button
                      type="button"
                      className="btn-secondary"
                      onClick={loadQueue}
                      disabled={queueLoading || submitting || resetting}
                      style={{
                        minHeight: "var(--r4-action-height, 44px)",
                        justifySelf: "start",
                        ...(queueLoading || submitting || resetting
                          ? DISABLED_STYLE
                          : {}),
                      }}
                    >
                      <span className="material-symbols-outlined">refresh</span>
                      Muat Ulang Antrean
                    </button>

                    {resetError && (
                      <div role="alert" style={ALERT_STYLE}>
                        {resetError}
                      </div>
                    )}

                    {resetStep === "idle" && (
                      <button
                        ref={resetBtnRef}
                        type="button"
                        className="btn-secondary"
                        onClick={startReset}
                        disabled={!queueKnown || submitting}
                        style={{
                          minHeight: "var(--r4-action-height, 44px)",
                          justifySelf: "start",
                          ...(!queueKnown || submitting ? DISABLED_STYLE : {}),
                        }}
                      >
                        <span className="material-symbols-outlined">
                          restart_alt
                        </span>
                        Reset Konfigurasi Perangkat
                      </button>
                    )}
                    {resetStep === "idle" && !queueKnown && (
                      <p
                        className="text-body-md"
                        style={{
                          margin: 0,
                          color: "var(--color-on-surface-variant)",
                        }}
                      >
                        Muat ulang antrean offline terlebih dahulu agar jumlah
                        transaksi diketahui sebelum reset.
                      </p>
                    )}

                    {resetStep !== "idle" && (
                      <div
                        ref={confirmRef}
                        tabIndex={-1}
                        style={{ display: "grid", gap: 10 }}
                      >
                        {pendingCount > 0 ? (
                          <div style={ALERT_STYLE}>
                            <strong role="alert">
                              Peringatan: {pendingCount} transaksi offline yang
                              belum tersinkron akan dihapus permanen.
                            </strong>
                            <label
                              style={{
                                display: "flex",
                                gap: 8,
                                alignItems: "flex-start",
                                marginTop: 8,
                                minHeight: "var(--r4-action-height, 44px)",
                                cursor: resetting ? "not-allowed" : "pointer",
                              }}
                            >
                              <input
                                type="checkbox"
                                checked={acknowledged}
                                onChange={(event) =>
                                  setAcknowledged(event.target.checked)
                                }
                                disabled={resetting}
                                style={{
                                  marginTop: 3,
                                  width: 18,
                                  height: 18,
                                }}
                              />
                              <span>
                                Saya mengerti {pendingCount} transaksi offline
                                yang belum tersinkron akan dihapus permanen.
                              </span>
                            </label>
                          </div>
                        ) : (
                          <p className="text-body-md" style={{ margin: 0 }}>
                            Tidak ada transaksi offline yang menunggu. Lanjutkan
                            reset konfigurasi perangkat?
                          </p>
                        )}
                        <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
                          <button
                            type="button"
                            className="btn-secondary"
                            onClick={() => {
                              setResetStep("idle");
                              setAcknowledged(false);
                            }}
                            disabled={resetting}
                            style={{
                              minHeight: "var(--r4-action-height, 44px)",
                              ...(resetting ? DISABLED_STYLE : {}),
                            }}
                          >
                            Batal
                          </button>
                          <button
                            type="button"
                            className="btn-primary"
                            onClick={confirmReset}
                            disabled={
                              resetting || (pendingCount > 0 && !acknowledged)
                            }
                            style={{
                              minHeight: "var(--r4-action-height, 44px)",
                              ...(resetting ||
                              (pendingCount > 0 && !acknowledged)
                                ? DISABLED_STYLE
                                : {}),
                            }}
                          >
                            <span className="material-symbols-outlined">
                              delete_forever
                            </span>
                            {resetting ? "Mereset…" : "Ya, Reset Perangkat"}
                          </button>
                        </div>
                        {pendingCount > 0 && !acknowledged && (
                          <p
                            className="text-body-md"
                            style={{
                              margin: 0,
                              color: "var(--color-on-surface-variant)",
                            }}
                          >
                            Centang pernyataan di atas untuk mengaktifkan tombol
                            reset.
                          </p>
                        )}
                      </div>
                    )}
                  </section>
                )}
              </>
            ) : (
              <>
                <label className="input-label" htmlFor="setup-nama-toko">
                  Nama Toko (opsional)
                  <input
                    id="setup-nama-toko"
                    className="input-field"
                    value={namaToko}
                    onChange={(event) => setNamaToko(event.target.value)}
                    maxLength={100}
                    placeholder="Toko Saya"
                    autoComplete="off"
                  />
                </label>
                <label className="input-label" htmlFor="setup-password">
                  Password Admin
                  <input
                    id="setup-password"
                    className="input-field"
                    type="password"
                    value={password}
                    onChange={(event) => setPassword(event.target.value)}
                    autoComplete="new-password"
                    placeholder="Minimal 6 karakter"
                  />
                </label>
                <label
                  className="input-label"
                  htmlFor="setup-confirm-password"
                >
                  Konfirmasi Password
                  <input
                    id="setup-confirm-password"
                    className="input-field"
                    type="password"
                    value={confirmPassword}
                    onChange={(event) => setConfirmPassword(event.target.value)}
                    autoComplete="new-password"
                    placeholder="Ulangi password admin"
                  />
                </label>
                {/* Pertanyaan keamanan admin: dipakai "Lupa Password" di layar login. */}
                <fieldset
                  style={{
                    border: "none",
                    padding: 0,
                    margin: 0,
                    display: "grid",
                    gap: 10,
                  }}
                >
                  <legend
                    style={{
                      padding: 0,
                      fontWeight: 700,
                      color: "var(--color-text-primary)",
                    }}
                  >
                    Pertanyaan Keamanan
                  </legend>
                  <p
                    className="text-body-md"
                    style={{
                      margin: 0,
                      color: "var(--color-on-surface-variant)",
                    }}
                  >
                    Wajib diisi minimal 1 (maksimal 3). Digunakan untuk memulihkan
                    password admin lewat menu "Lupa Password".
                  </p>
                  {securityQuestions.map((row, index) => (
                    <div key={index} style={{ display: "grid", gap: 8 }}>
                      <label
                        className="input-label"
                        htmlFor={`setup-security-question-${index}`}
                      >
                        Pertanyaan {index + 1}
                        <input
                          id={`setup-security-question-${index}`}
                          className="input-field"
                          value={row.pertanyaan}
                          onChange={(event) =>
                            handleSecurityQuestionChange(
                              index,
                              "pertanyaan",
                              event.target.value,
                            )
                          }
                          maxLength={200}
                          placeholder="Contoh: Siapa nama hewan peliharaan pertama?"
                          autoComplete="off"
                        />
                      </label>
                      <label
                        className="input-label"
                        htmlFor={`setup-security-answer-${index}`}
                      >
                        Jawaban {index + 1}
                        <input
                          id={`setup-security-answer-${index}`}
                          className="input-field"
                          value={row.jawaban}
                          onChange={(event) =>
                            handleSecurityQuestionChange(
                              index,
                              "jawaban",
                              event.target.value,
                            )
                          }
                          maxLength={200}
                          placeholder="Jawaban pertanyaan keamanan"
                          autoComplete="off"
                        />
                      </label>
                      {securityQuestions.length > 1 && (
                        <button
                          type="button"
                          className="btn-secondary"
                          aria-label={`Hapus pertanyaan keamanan ${index + 1}`}
                          onClick={() => handleRemoveSecurityQuestion(index)}
                          style={{
                            minHeight: "var(--r4-action-height, 44px)",
                            justifySelf: "start",
                          }}
                        >
                          <span className="material-symbols-outlined">delete</span>
                          Hapus
                        </button>
                      )}
                    </div>
                  ))}
                  <button
                    type="button"
                    className="btn-secondary"
                    onClick={handleAddSecurityQuestion}
                    disabled={securityQuestions.length >= 3}
                    style={{
                      minHeight: "var(--r4-action-height, 44px)",
                      justifySelf: "start",
                      ...(securityQuestions.length >= 3 ? DISABLED_STYLE : {}),
                    }}
                  >
                    <span className="material-symbols-outlined">add</span>
                    Tambah Pertanyaan
                  </button>
                </fieldset>
                {mode === "server" && (
                  <label
                    className="input-label"
                    htmlFor="setup-local-port"
                    style={{ maxWidth: 180 }}
                  >
                    Port Server
                    <input
                      id="setup-local-port"
                      className="input-field"
                      type="number"
                      value={serverPort}
                      onChange={(event) => setServerPort(event.target.value)}
                      min={1024}
                      max={65535}
                    />
                  </label>
                )}
                <InfoNote>
                  Username admin tetap <strong>admin</strong>; password baru
                  dipakai untuk login pertama. Pertanyaan keamanan dipakai untuk
                  memulihkan password bila lupa. Nama toko kosong otomatis menjadi{" "}
                  <strong>Toko Saya</strong>.
                </InfoNote>
                <div className="setup-wizard-actions">
                  <button
                    type="button"
                    className="setup-wizard-info-trigger"
                    aria-label="Lihat informasi setup"
                    onClick={() => setShowSetupInfo(true)}
                  >
                    <span className="material-symbols-outlined">info</span>
                  </button>
                  <button
                    type="submit"
                    className="btn-primary"
                    disabled={submitting}
                    style={{
                      minHeight: "var(--r4-action-height, 44px)",
                      ...(submitting ? DISABLED_STYLE : {}),
                    }}
                  >
                    {submitting ? "Menyimpan…" : "Mulai Pakai"}
                  </button>
                </div>
              </>
            )}
          </form>
        )}

        {/* Kartu pemulihan bind Server LAN setelah setup tersimpan. */}
        {bindRecovery && (
          <section
            aria-labelledby="bind-recovery-title"
            style={{ display: "grid", gap: 12 }}
          >
            <div role="alert" style={ALERT_STYLE}>
              <strong
                id="bind-recovery-title"
                style={{ display: "block", marginBottom: 2 }}
              >
                Server LAN belum menyala
              </strong>
              <span>{bindError}</span>
            </div>
            <label
              className="input-label"
              htmlFor="bind-recovery-port"
              style={{ maxWidth: 180 }}
            >
              Port
              <input
                id="bind-recovery-port"
                className="input-field"
                type="number"
                value={recoveryPort}
                onChange={(event) => setRecoveryPort(event.target.value)}
                min={1024}
                max={65535}
              />
            </label>
            {retryError && (
              <div role="alert" style={ALERT_STYLE}>
                {retryError}
              </div>
            )}
            <div className="setup-wizard-actions">
              <button
                type="button"
                className="btn-secondary"
                onClick={handleOpenNetwork}
                disabled={retrying}
                style={{
                  minHeight: "var(--r4-action-height, 44px)",
                  ...(retrying ? DISABLED_STYLE : {}),
                }}
              >
                <span className="material-symbols-outlined">settings_ethernet</span>
                Buka Jaringan &amp; Perangkat
              </button>
              <button
                type="button"
                className="btn-primary"
                onClick={handleRetryServer}
                disabled={retrying}
                style={{
                  minHeight: "var(--r4-action-height, 44px)",
                  ...(retrying ? DISABLED_STYLE : {}),
                }}
              >
                <span className="material-symbols-outlined">power_settings_new</span>
                {retrying ? "Menyalakan…" : "Coba Nyalakan Lagi"}
              </button>
            </div>
          </section>
        )}

        {/* Layar selesai untuk mode server yang berhasil menyala. */}
        {finished && !bindRecovery && (
          <div className="setup-wizard-form">
            <p
              className="text-body-md"
              role="status"
              style={{ margin: 0, color: "var(--color-text-primary)" }}
            >
              Setup awal selesai.
            </p>
            <div className="setup-wizard-summary">
              <div className="lan-kv-row">
                <span>Alamat Server</span>
                <strong>{serverAddr || `Port ${Number(serverPort)}`}</strong>
              </div>
            </div>
            <InfoNote>
              Login dengan username admin dan password baru, lalu buka Jaringan
              &amp; Perangkat untuk membuat QR Pairing bagi HP.
            </InfoNote>
            <div className="setup-wizard-actions">
              <span />
              <button
                type="button"
                className="btn-primary"
                onClick={() => onDone?.()}
                style={{ minHeight: "var(--r4-action-height, 44px)" }}
              >
                Login sebagai Admin
                <span className="material-symbols-outlined">arrow_forward</span>
              </button>
            </div>
          </div>
        )}

        {showSetupInfo && (
          <SetupInfoSheet onClose={() => setShowSetupInfo(false)}>
            <p>
              Username admin tetap <strong>admin</strong>; password baru dipakai untuk
              login pertama. Pertanyaan keamanan dipakai untuk memulihkan password
              bila lupa. Nama toko kosong otomatis menjadi <strong>Toko Saya</strong>.
            </p>
          </SetupInfoSheet>
        )}
      </div>
    </div>
  );
}
