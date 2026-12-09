// ============================================================
// ServerConfigModal.jsx — Modal konfigurasi Server Kasir (Client PC).
//
// Slice 3:
// - Uji koneksi memakai `probe_server_health` (NON-saving, nol tulis DB).
// - Panel pemulihan offline "Server tidak terjangkau": menampilkan jumlah
//   transaksi offline (PENDING_SYNC + SYNCING + FAILED) read-only.
// - "Reset Konfigurasi Perangkat" ter-guard memanggil
//   `reset_client_pc_device_config`; antrean belum tersinkron hanya dihapus
//   setelah pengguna mencentang pernyataan eksplisit.
// ============================================================
import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "../../utils/ipc";
import { useToast } from "../../hooks/useToast";
import { useServerConnection } from "../../hooks/useServerConnection";

/** Elemen yang dapat menerima fokus untuk focus trap modal. */
const FOCUSABLE_SELECTOR = [
  "button:not([disabled])",
  "[href]",
  "input:not([disabled])",
  "select:not([disabled])",
  "textarea:not([disabled])",
  '[tabindex]:not([tabindex="-1"])',
].join(",");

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

export default function ServerConfigModal({
  initialIp = "",
  initialPort = 8080,
  targetMode = "client_pc",
  allowClose = false,
  isUpdateMode = false,
  onClose,
  onConnected,
  onResetStandalone,
  // Alias opsional agar pemanggil baru dapat memakai nama yang lebih jelas.
  onSaved,
  onReset,
}) {
  const { addToast } = useToast();
  const {
    serverIp,
    setServerIp,
    serverPort,
    setServerPort,
    testing,
    health,
    error,
    testConnection,
    clearStatus,
  } = useServerConnection({ initialIp, initialPort });

  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState("");

  // Status antrean offline (read-only).
  const [queue, setQueue] = useState(null);
  const [queueLoading, setQueueLoading] = useState(true);
  const [queueError, setQueueError] = useState("");

  // Alur reset konfigurasi perangkat.
  const [resetStep, setResetStep] = useState("idle"); // idle | confirm | resetting
  const [acknowledged, setAcknowledged] = useState(false);
  const [resetError, setResetError] = useState("");

  const modalRef = useRef(null);
  const firstFieldRef = useRef(null);
  const lastFocusedRef = useRef(null);
  const confirmRef = useRef(null);
  const resetBtnRef = useRef(null);
  const prevResetStepRef = useRef("idle");

  const resetting = resetStep === "resetting";
  const busy = testing || saving || resetting;

  const pendingCount = queue
    ? Number(queue.pending_count || 0) + Number(queue.failed_count || 0)
    : 0;
  // Reset hanya boleh dimulai setelah jumlah antrean diketahui pasti.
  const queueKnown = !queueLoading && !queueError && queue !== null;

  /**
   * Muat status antrean offline (read-only) dari Rust.
   *
   * Side effects: memperbarui `queue`, `queueLoading`, dan `queueError`.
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
    loadQueue();
  }, [loadQueue]);

  // Simpan fokus terakhir, pindahkan fokus ke field pertama, pulihkan saat unmount.
  useEffect(() => {
    lastFocusedRef.current = document.activeElement;
    const timer = window.setTimeout(() => {
      firstFieldRef.current?.focus();
    }, 0);
    return () => {
      window.clearTimeout(timer);
      const previous = lastFocusedRef.current;
      if (previous instanceof HTMLElement && typeof previous.focus === "function") {
        previous.focus();
      }
    };
  }, []);

  /**
   * Tutup modal dengan menghormati status `busy`.
   *
   * @returns {void}
   */
  const requestClose = () => {
    if (!allowClose || busy) return;
    onClose?.();
  };

  // Escape & Tab trap dipasang di level dokumen agar tetap bekerja walau tombol
  // yang sedang fokus unmount saat transisi state (mis. resetStep).
  useEffect(() => {
    const handleDocumentKeyDown = (event) => {
      if (event.key === "Escape") {
        if (!allowClose || busy) return;
        event.stopPropagation();
        onClose?.();
        return;
      }
      if (event.key !== "Tab") return;

      const root = modalRef.current;
      if (!root) return;
      const nodes = Array.from(root.querySelectorAll(FOCUSABLE_SELECTOR)).filter(
        (node) => node.getClientRects().length > 0,
      );
      if (nodes.length === 0) return;

      const first = nodes[0];
      const last = nodes[nodes.length - 1];
      const active = document.activeElement;

      // Fokus jatuh ke <body>: tarik kembali ke dalam dialog.
      if (!root.contains(active)) {
        event.preventDefault();
        (event.shiftKey ? last : first).focus();
        return;
      }
      if (event.shiftKey && active === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && active === last) {
        event.preventDefault();
        first.focus();
      }
    };

    document.addEventListener("keydown", handleDocumentKeyDown, true);
    return () => {
      document.removeEventListener("keydown", handleDocumentKeyDown, true);
    };
  }, [allowClose, busy, onClose]);

  // Pindahkan fokus saat blok konfirmasi reset terbuka/tertutup.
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
   * Uji koneksi non-saving ke Server Kasir.
   *
   * Side effects: memperbarui status hook `useServerConnection`; tidak menulis DB.
   *
   * @returns {Promise<void>}
   */
  const handleTest = async () => {
    setSaveError("");
    await testConnection();
  };

  /**
   * Simpan alamat Server Kasir setelah probe sukses.
   *
   * Alur: `probe_server_health` (non-saving) lalu `test_and_save_server_connection`
   * yang menulis `server_ip`, `server_port`, `mode`, dan `paired_server_name` hanya
   * setelah koneksi benar-benar berhasil. `set_runtime_mode` tidak dipakai karena
   * command itu tidak menulis `server_ip` (hanya mode/port).
   *
   * @returns {Promise<void>}
   */
  const handleSave = async () => {
    setSaveError("");
    const result = await testConnection();
    if (!result.ok) return;

    setSaving(true);
    try {
      await invoke("test_and_save_server_connection", {
        serverIp: result.serverIp,
        port: result.port,
        mode: targetMode,
      });
      window.dispatchEvent(new Event("runtime-config-changed"));
      const name = result.health?.store_name || "Server MikroKas";
      addToast(`Terhubung ke ${name}`, "success");
      onSaved?.(result.health);
      onConnected?.(result.health);
    } catch (err) {
      setSaveError(String(err) || "Gagal menyimpan alamat Server Kasir.");
    } finally {
      setSaving(false);
    }
  };

  /**
   * Mulai alur reset konfigurasi perangkat dengan konfirmasi inline.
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
   * `forceDiscardPending` hanya `true` bila pengguna sudah mencentang pernyataan
   * saat ada transaksi offline belum tersinkron.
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
      addToast("Konfigurasi perangkat berhasil direset", "success");
      onReset?.();
      onResetStandalone?.();
    } catch (err) {
      setResetError(String(err) || "Reset konfigurasi perangkat gagal.");
      setResetStep("confirm");
    }
  };

  const title = isUpdateMode ? "Perbarui Alamat Server" : "Konfigurasi Server LAN";

  return (
    <div
      className="modal-overlay"
      onClick={allowClose && !busy ? requestClose : undefined}
    >
      <div
        ref={modalRef}
        className="modal-content"
        onClick={(event) => event.stopPropagation()}
        role="dialog"
        aria-modal="true"
        aria-labelledby="server-config-title"
        aria-describedby="server-config-description"
      >
        <div className="sales-modal__header">
          <div>
            <h2 id="server-config-title" className="text-headline-sm">
              {title}
            </h2>
            <p
              id="server-config-description"
              className="text-body-md"
              style={{ color: "var(--color-text-secondary)", marginTop: 2 }}
            >
              {isUpdateMode
                ? "Masukkan alamat IP baru Server Kasir bila alamat router atau server berubah."
                : "Masukkan Alamat IP Server Kasir dan Port yang tertera di layar PC Server Kasir."}
            </p>
          </div>
          {allowClose && (
            <button
              type="button"
              className="btn-secondary"
              onClick={requestClose}
              aria-label="Tutup"
              disabled={busy}
              style={{ minHeight: 44, ...(busy ? DISABLED_STYLE : {}) }}
            >
              <span className="material-symbols-outlined">close</span>
            </button>
          )}
        </div>

        <div
          style={{
            overflowY: "auto",
            maxHeight: "calc(90vh - 120px)",
            paddingRight: 6,
            display: "grid",
            gap: 14,
          }}
        >
          {/* Panel pemulihan offline */}
          <section
            aria-labelledby="offline-panel-title"
            style={{
              background: "var(--color-surface-container)",
              border: "1px solid var(--color-surface-border)",
              borderRadius: 12,
              padding: "12px 14px",
            }}
          >
            <h3
              id="offline-panel-title"
              style={{
                margin: 0,
                fontSize: 14,
                fontWeight: 700,
                color: "var(--color-text-primary)",
              }}
            >
              Server tidak terjangkau
            </h3>
            <p
              className="text-body-md"
              style={{
                margin: "4px 0 0",
                color: "var(--color-on-surface-variant)",
              }}
            >
              Periksa Alamat IP Server Kasir dan Port. Transaksi offline tetap
              aman sampai Anda mereset perangkat.
            </p>
            <div className="lan-kv-row" style={{ marginTop: 8 }}>
              <span>Transaksi offline belum tersinkron</span>
              <strong>{queueLoading ? "Memuat…" : pendingCount}</strong>
            </div>
            {queueError && (
              <p
                role="alert"
                className="text-body-md"
                style={{ ...ALERT_STYLE, margin: "8px 0 0" }}
              >
                {queueError}
              </p>
            )}
            <button
              type="button"
              className="btn-secondary"
              onClick={loadQueue}
              disabled={queueLoading || busy}
              style={{
                minHeight: 44,
                marginTop: 8,
                ...(queueLoading || busy ? DISABLED_STYLE : {}),
              }}
            >
              <span className="material-symbols-outlined">refresh</span>
              Muat Ulang Antrean
            </button>
          </section>

          {error && (
            <div role="alert" style={ALERT_STYLE}>
              <strong style={{ display: "block", marginBottom: 2 }}>
                {error.title}
              </strong>
              <span>{error.summary}</span>
              {Array.isArray(error.steps) && error.steps.length > 0 && (
                <ul style={{ margin: "6px 0 0 18px", padding: 0 }}>
                  {error.steps.map((step, index) => (
                    <li key={index}>{step}</li>
                  ))}
                </ul>
              )}
            </div>
          )}

          {saveError && (
            <div role="alert" style={ALERT_STYLE}>
              {saveError}
            </div>
          )}

          <div className="responsive-form-grid">
            <label className="input-label" htmlFor="server-config-ip">
              Alamat IP Server Kasir
              <input
                id="server-config-ip"
                ref={firstFieldRef}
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
            <label className="input-label" htmlFor="server-config-port">
              Port
              <input
                id="server-config-port"
                className="input-field"
                type="number"
                value={serverPort}
                onChange={(event) => {
                  setServerPort(event.target.value);
                  clearStatus();
                }}
                min={1024}
                max={65535}
              />
            </label>
          </div>

          {health && !error && (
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
              Terhubung ke{" "}
              <strong>{health.store_name || "Server MikroKas"}</strong>.
            </p>
          )}

          <div className="lan-modal-actions">
            <button
              type="button"
              className="btn-secondary"
              onClick={handleTest}
              disabled={busy}
              style={{ minHeight: 44, ...(busy ? DISABLED_STYLE : {}) }}
            >
              <span className="material-symbols-outlined">wifi_tethering</span>
              {testing ? "Menguji Koneksi…" : "Uji Koneksi"}
            </button>
            <button
              type="button"
              className="btn-primary"
              onClick={handleSave}
              disabled={busy}
              style={{ minHeight: 44, ...(busy ? DISABLED_STYLE : {}) }}
            >
              <span className="material-symbols-outlined">save</span>
              {saving ? "Menyimpan…" : "Simpan Alamat Server"}
            </button>
          </div>
          {busy && (
            <p
              className="text-body-md"
              style={{ margin: 0, color: "var(--color-on-surface-variant)" }}
            >
              Tunggu proses selesai sebelum mengubah pengaturan.
            </p>
          )}

          {/* Reset konfigurasi perangkat (ter-guard) */}
          <section
            aria-labelledby="reset-panel-title"
            style={{
              borderTop: "1px solid var(--color-surface-border)",
              paddingTop: 14,
            }}
          >
            <h3
              id="reset-panel-title"
              style={{
                margin: 0,
                fontSize: 14,
                fontWeight: 700,
                color: "var(--color-text-primary)",
              }}
            >
              Reset Konfigurasi Perangkat
            </h3>
            <p
              className="text-body-md"
              style={{
                margin: "4px 0 8px",
                color: "var(--color-on-surface-variant)",
              }}
            >
              Hapus konfigurasi Client PC dan kembalikan perangkat ke kondisi
              setup awal.
            </p>

            {resetError && (
              <div role="alert" style={{ ...ALERT_STYLE, marginBottom: 8 }}>
                {resetError}
              </div>
            )}

            {resetStep === "idle" && (
              <button
                ref={resetBtnRef}
                type="button"
                className="btn-secondary"
                onClick={startReset}
                disabled={busy || !queueKnown}
                style={{
                  minHeight: 44,
                  ...(busy || !queueKnown ? DISABLED_STYLE : {}),
                }}
              >
                <span className="material-symbols-outlined">restart_alt</span>
                Reset Konfigurasi Perangkat
              </button>
            )}
            {resetStep === "idle" && !queueKnown && (
              <p
                className="text-body-md"
                style={{
                  margin: "6px 0 0",
                  color: "var(--color-on-surface-variant)",
                }}
              >
                Muat ulang antrean offline terlebih dahulu agar jumlah transaksi
                diketahui sebelum reset.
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
                      Peringatan: {pendingCount} transaksi offline yang belum
                      tersinkron akan dihapus permanen.
                    </strong>
                    <label
                      style={{
                        display: "flex",
                        gap: 8,
                        alignItems: "flex-start",
                        marginTop: 8,
                        minHeight: 44,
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
                        style={{ marginTop: 3, width: 18, height: 18 }}
                      />
                      <span>
                        Saya mengerti {pendingCount} transaksi offline yang belum
                        tersinkron akan dihapus permanen.
                      </span>
                    </label>
                  </div>
                ) : (
                  <p className="text-body-md" style={{ margin: 0 }}>
                    Tidak ada transaksi offline yang menunggu. Lanjutkan reset
                    konfigurasi perangkat?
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
                      minHeight: 44,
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
                      minHeight: 44,
                      ...(resetting || (pendingCount > 0 && !acknowledged)
                        ? DISABLED_STYLE
                        : {}),
                    }}
                  >
                    <span className="material-symbols-outlined">delete_forever</span>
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
                    Centang pernyataan di atas untuk mengaktifkan tombol reset.
                  </p>
                )}
                {!queueKnown && (
                  <p
                    className="text-body-md"
                    style={{
                      margin: 0,
                      color: "var(--color-on-surface-variant)",
                    }}
                  >
                    Muat ulang antrean offline terlebih dahulu agar jumlah
                    transaksi diketahui.
                  </p>
                )}
              </div>
            )}
          </section>
        </div>
      </div>
    </div>
  );
}
