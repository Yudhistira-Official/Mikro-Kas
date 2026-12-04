import { useState } from "react";
import { invoke } from "../utils/ipc";
import { useToast } from "../hooks/useToast";
import QrPairingScanner from "../components/lan/QrPairingScanner";

export default function MobilePairing({ onPaired }) {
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
      // Tandai setup awal selesai; guard backend menolak bila sudah pernah.
      await invoke("complete_initial_setup", { input: { mode: "client_mobile" } }).catch(() => {});
      addToast(`Terhubung ke ${res.store_name || "Server MikroKas"}`, "success");
      window.dispatchEvent(new Event("runtime-config-changed"));
      onPaired?.(res);
    } catch (err) {
      setErrorMsg(String(err) || "QR Pairing tidak valid atau kedaluwarsa. Refresh QR di layar Server.");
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
      </div>
    </div>
  );
}
