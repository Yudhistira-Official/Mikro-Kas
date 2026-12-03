import { useEffect, useRef, useState } from "react";
import { BrowserQRCodeReader } from "@zxing/browser";

export default function QrPairingScanner({ onDetected, disabled = false }) {
  const videoRef = useRef(null);
  const controlsRef = useRef(null);
  const [cameraError, setCameraError] = useState("");
  const [manualJson, setManualJson] = useState("");
  const [scanning, setScanning] = useState(true);

  useEffect(() => {
    if (disabled || !scanning) return undefined;
    let active = true;
    const reader = new BrowserQRCodeReader();

    reader
      .decodeFromVideoDevice(undefined, videoRef.current, (result, err, controls) => {
        if (controls && !controlsRef.current) {
          controlsRef.current = controls;
        }
        if (!active) return;
        if (result) {
          const text = result.getText();
          setScanning(false);
          try {
            controls?.stop();
          } catch {
            // ignore
          }
          onDetected?.(text);
        } else if (err && err.name && err.name !== "NotFoundException") {
          // ignore frame-level NotFoundException
        }
      })
      .catch((err) => {
        if (!active) return;
        setCameraError(String(err?.message || err || "Kamera tidak tersedia"));
        setScanning(false);
      });

    return () => {
      active = false;
      try {
        controlsRef.current?.stop();
      } catch {
        // ignore
      }
      controlsRef.current = null;
    };
  }, [disabled, scanning, onDetected]);

  const handleManualSubmit = (e) => {
    e.preventDefault();
    const val = manualJson.trim();
    if (!val) return;
    onDetected?.(val);
  };

  return (
    <div className="qr-scanner-wrap">
      {!cameraError ? (
        <div className="qr-scanner-video-box">
          <video ref={videoRef} className="qr-scanner-video" muted playsInline />
          <div className="qr-scanner-frame" aria-hidden="true" />
        </div>
      ) : (
        <div className="lan-alert lan-alert--error">
          Kamera tidak dapat diakses: {cameraError}. Gunakan input JSON di bawah.
        </div>
      )}

      <form onSubmit={handleManualSubmit} className="qr-scanner-manual">
        <label className="input-label">
          Tempel JSON Payload QR (Fallback)
          <textarea
            className="input-field"
            rows={3}
            value={manualJson}
            onChange={(e) => setManualJson(e.target.value)}
            placeholder='{"app":"mikrokas","server_ip":"192.168.1.50","port":8080,"pairing_token":"pr_..."}'
          />
        </label>
        <button type="submit" className="btn-secondary" disabled={disabled || !manualJson.trim()}>
          Verifikasi Payload JSON
        </button>
      </form>
    </div>
  );
}
