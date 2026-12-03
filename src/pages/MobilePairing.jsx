import { useState } from "react";
import { invoke } from "../utils/ipc";
import { useToast } from "../hooks/useToast";
import QrPairingScanner from "../components/lan/QrPairingScanner";

export default function MobilePairing({ onPaired, onResetStandalone }) {
  const { addToast } = useToast();
  const [verifying, setVerifying] = useState(false);
  const [errorMsg, setErrorMsg] = useState("");

  const handleDetected = async (payloadJson) => {
    if (verifying) return;
    setVerifying(true);
    setErrorMsg("");
    try {
      const res = await invoke("verify_mobile_pairing_qr", {
        payloadJson,
        deviceName: null,
      });
      addToast(`Terhubung ke ${res.store_name || "Server MikroKas"}`, "success");
      window.dispatchEvent(new Event("runtime-config-changed"));
      onPaired?.(res);
    } catch (err) {
      setErrorMsg(String(err) || "QR Pairing tidak valid atau kedaluwarsa. Refresh QR di layar Server.");
    } finally {
      setVerifying(false);
    }
  };

  const handleStandalone = async () => {
    setVerifying(true);
    try {
      await invoke("set_runtime_mode", { mode: "standalone", serverPort: null });
      window.dispatchEvent(new Event("runtime-config-changed"));
      onResetStandalone?.();
    } catch (err) {
      setErrorMsg(String(err));
    } finally {
      setVerifying(false);
    }
  };

  return (
    <div className="mobile-pairing-page">
      <div className="lan-card mobile-pairing-card">
        <div className="lan-card__header">
          <div>
            <h1 className="text-headline-md">Scan QR dari Server</h1>
            <p className="text-body-sm" style={{ color: "var(--color-text-secondary)", marginTop: 4 }}>
              Arahkan kamera ke QR Pairing pada layar MikroKas Server, lalu login sebagai Admin.
            </p>
          </div>
        </div>

        {errorMsg && (
          <div className="lan-alert lan-alert--error" role="alert">
            {errorMsg}
          </div>
        )}

        <QrPairingScanner onDetected={handleDetected} disabled={verifying} />

        <div className="mobile-pairing-actions">
          <button type="button" className="btn-secondary" onClick={handleStandalone} disabled={verifying}>
            Kembali ke Mode Standalone
          </button>
        </div>
      </div>
    </div>
  );
}
