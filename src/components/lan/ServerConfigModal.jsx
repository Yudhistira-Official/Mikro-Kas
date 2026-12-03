import { useState } from "react";
import { invoke } from "../../utils/ipc";
import { useToast } from "../../hooks/useToast";

export default function ServerConfigModal({
  initialIp = "",
  initialPort = 8080,
  targetMode = "client_pc",
  allowClose = false,
  isUpdateMode = false,
  onClose,
  onConnected,
  onResetStandalone,
}) {
  const { addToast } = useToast();
  const [serverIp, setServerIp] = useState(initialIp || "");
  const [port, setPort] = useState(String(initialPort || 8080));
  const [testing, setTesting] = useState(false);
  const [errorMsg, setErrorMsg] = useState("");

  const handleSubmit = async (e) => {
    e.preventDefault();
    const ip = serverIp.trim();
    const portNum = Number(port);
    if (!ip) return setErrorMsg("IP Address Server wajib diisi");
    if (!portNum || portNum < 1 || portNum > 65535) return setErrorMsg("Port tidak valid (1–65535)");

    setTesting(true);
    setErrorMsg("");
    try {
      const health = await invoke("test_and_save_server_connection", {
        serverIp: ip,
        port: portNum,
        mode: targetMode,
      });
      addToast(`Terhubung ke ${health.store_name || "Server MikroKas"}`, "success");
      window.dispatchEvent(new Event("runtime-config-changed"));
      onConnected?.(health);
    } catch (err) {
      setErrorMsg(String(err) || "Server tidak terjangkau. Pastikan berada di jaringan Wi-Fi/LAN yang sama.");
    } finally {
      setTesting(false);
    }
  };

  const handleStandalone = async () => {
    setTesting(true);
    try {
      await invoke("set_runtime_mode", { mode: "standalone", serverPort: null });
      window.dispatchEvent(new Event("runtime-config-changed"));
      addToast("Kembali ke mode Standalone lokal", "info");
      onResetStandalone?.();
    } catch (err) {
      setErrorMsg(String(err));
    } finally {
      setTesting(false);
    }
  };

  return (
    <div className="modal-overlay" onClick={allowClose ? onClose : undefined}>
      <div className="modal-content lan-modal" onClick={(e) => e.stopPropagation()} role="dialog" aria-modal="true">
        <div className="sales-modal__header">
          <div>
            <h2 className="text-headline-sm">
              {isUpdateMode ? "Perbarui IP Server" : "Konfigurasi Server LAN"}
            </h2>
            <p className="text-body-sm" style={{ color: "var(--color-text-secondary)", marginTop: 2 }}>
              {isUpdateMode
                ? "Masukkan alamat IP baru MikroKas Server jika IP router/server berubah."
                : "Masukkan alamat IP dan Port yang tertera di layar MikroKas Server."}
            </p>
          </div>
          {allowClose && (
            <button type="button" className="btn-secondary" onClick={onClose} aria-label="Tutup">
              <span className="material-symbols-outlined">close</span>
            </button>
          )}
        </div>

        <form onSubmit={handleSubmit} className="lan-modal-form">
          {errorMsg && (
            <div className="lan-alert lan-alert--error" role="alert">
              {errorMsg}
            </div>
          )}

          <div className="responsive-form-grid">
            <label className="input-label">
              IP Address Server
              <input
                className="input-field"
                value={serverIp}
                onChange={(e) => setServerIp(e.target.value)}
                placeholder="Contoh: 192.168.1.50"
                autoFocus
                required
              />
            </label>
            <label className="input-label">
              Port
              <input
                className="input-field"
                type="number"
                value={port}
                onChange={(e) => setPort(e.target.value)}
                min={1}
                max={65535}
                required
              />
            </label>
          </div>

          <div className="lan-modal-actions">
            <button type="submit" className="btn-primary" disabled={testing}>
              <span className="material-symbols-outlined">wifi_tethering</span>
              {testing ? "Menguji Koneksi..." : "Uji Koneksi & Simpan"}
            </button>
            <button type="button" className="btn-secondary" onClick={handleStandalone} disabled={testing}>
              Kembali ke Mode Standalone
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}
