import { useCallback, useEffect, useState } from "react";
import { invoke } from "../utils/ipc";
import { useToast } from "../hooks/useToast";
import { PageShell, InfoNote } from "../components/PageKit";

const RUNTIME_MODES = [
  { id: "standalone", label: "Standalone", icon: "computer", desc: "Database lokal tanpa jaringan LAN" },
  { id: "server", label: "Server LAN", icon: "dns", desc: "Host database utama & QR Pairing" },
  { id: "client_pc", label: "Client PC Kasir", icon: "point_of_sale", desc: "Terhubung ke IP Server LAN" },
];

// Data lama bisa menyimpan client_mobile di desktop sebelum normalisasi Rust berjalan.
const toDesktopMode = (value) => (RUNTIME_MODES.some((m) => m.id === value) ? value : "standalone");

export default function LanNetwork() {
  const { addToast } = useToast();
  const [config, setConfig] = useState(null);
  const [selectedMode, setSelectedMode] = useState("standalone");
  const [serverPort, setServerPort] = useState(8080);
  const [status, setStatus] = useState(null);
  const [selectedIp, setSelectedIp] = useState("");
  const [qrData, setQrData] = useState(null);
  const [countdown, setCountdown] = useState(0);
  const [devices, setDevices] = useState([]);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);

  const loadAll = useCallback(async () => {
    try {
      const cfg = await invoke("get_runtime_config");
      setConfig(cfg);
      setSelectedMode(toDesktopMode(cfg.mode || "standalone"));
      setServerPort(cfg.server_port || 8080);

      if (cfg.mode === "server") {
        const [srvStatus, paired] = await Promise.all([
          invoke("get_lan_server_status"),
          invoke("list_paired_devices"),
        ]);
        setStatus(srvStatus);
        setSelectedIp((prev) => prev || srvStatus.primary_ip || srvStatus.local_ips?.[0] || "");
        setDevices(Array.isArray(paired) ? paired : []);
      } else {
        setStatus(null);
        setDevices([]);
      }
    } catch (err) {
      addToast(`Gagal memuat status jaringan: ${err}`, "error");
    } finally {
      setLoading(false);
    }
  }, [addToast]);

  useEffect(() => {
    loadAll();
  }, [loadAll]);

  useEffect(() => {
    if (countdown <= 0) return undefined;
    const timer = setInterval(() => {
      setCountdown((prev) => (prev > 0 ? prev - 1 : 0));
    }, 1000);
    return () => clearInterval(timer);
  }, [countdown]);

  const handleSaveMode = async () => {
    setBusy(true);
    try {
      const updated = await invoke("set_runtime_mode", {
        mode: selectedMode,
        serverPort: Number(serverPort) || 8080,
      });
      setConfig(updated);
      window.dispatchEvent(new Event("runtime-config-changed"));
      addToast(`Mode runtime diubah ke ${selectedMode}`, "success");
      await loadAll();
    } catch (err) {
      addToast(`Gagal mengubah mode: ${err}`, "error");
    } finally {
      setBusy(false);
    }
  };

  const handleToggleServer = async () => {
    setBusy(true);
    try {
      const next = status?.running
        ? await invoke("stop_lan_server")
        : await invoke("start_lan_server", { port: Number(serverPort) || 8080 });
      setStatus(next);
      addToast(next.running ? "Server LAN aktif" : "Server LAN dihentikan", "success");
    } catch (err) {
      addToast(`Gagal mengubah status server: ${err}`, "error");
    } finally {
      setBusy(false);
    }
  };

  const handleCopyAddress = async () => {
    const ip = selectedIp || status?.primary_ip;
    if (!ip) return addToast("IP LAN belum terdeteksi", "error");
    const addr = `${ip}:${status?.port || serverPort || 8080}`;
    try {
      await navigator.clipboard.writeText(addr);
      addToast(`Alamat ${addr} disalin`, "success");
    } catch {
      addToast(`Alamat Server: ${addr}`, "info");
    }
  };

  const handleGenerateQr = async () => {
    setBusy(true);
    try {
      const qr = await invoke("generate_pairing_qr", { serverIp: selectedIp || null });
      setQrData(qr);
      setCountdown(qr.ttl_seconds || 300);
      addToast("QR Pairing baru dibuat", "success");
    } catch (err) {
      addToast(`Gagal membuat QR Pairing: ${err}`, "error");
    } finally {
      setBusy(false);
    }
  };

  const handleRevoke = async (deviceId) => {
    setBusy(true);
    try {
      await invoke("revoke_paired_device", { deviceId });
      addToast("Akses perangkat dicabut", "success");
      await loadAll();
    } catch (err) {
      addToast(`Gagal mencabut akses: ${err}`, "error");
    } finally {
      setBusy(false);
    }
  };

  const handleCopyPayload = async () => {
    if (!qrData?.payload_json) return;
    try {
      await navigator.clipboard.writeText(qrData.payload_json);
      addToast("Payload JSON QR disalin", "success");
    } catch {
      addToast("Gagal menyalin payload JSON", "error");
    }
  };

  const formatCountdown = (sec) => {
    const m = String(Math.floor(sec / 60)).padStart(2, "0");
    const s = String(sec % 60).padStart(2, "0");
    return `${m}:${s}`;
  };

  return (
    <PageShell
      eyebrow="PENGATURAN JARINGAN"
      title="Jaringan &amp; Perangkat LAN"
      description="Atur mode runtime aplikasi, kelola Server LAN, buat QR Pairing untuk HP Admin, dan pantau perangkat terhubung."
      loading={loading}
    >
      <div className="lan-stack">
        <section className="lan-card">
          <div className="lan-card__header">
            <h2 className="lan-card__title">Mode Runtime Terminal</h2>
            <span className="lan-badge lan-badge--info">Aktif: {toDesktopMode(config?.mode || "standalone")}</span>
          </div>
          <div className="lan-mode-grid">
            {RUNTIME_MODES.map((m) => (
              <button
                key={m.id}
                type="button"
                className={`lan-mode-option${selectedMode === m.id ? " is-selected" : ""}`}
                onClick={() => setSelectedMode(m.id)}
              >
                <span className="material-symbols-outlined">{m.icon}</span>
                <strong>{m.label}</strong>
                <span>{m.desc}</span>
              </button>
            ))}
          </div>
          <div className="lan-mode-footer">
            <label className="input-label" style={{ maxWidth: 160 }}>
              Port Server
              <input
                type="number"
                className="input-field"
                value={serverPort}
                onChange={(e) => setServerPort(e.target.value)}
                min={1024}
                max={65535}
              />
            </label>
            <button type="button" className="btn-primary" onClick={handleSaveMode} disabled={busy}>
              <span className="material-symbols-outlined">save</span>
              Simpan Mode
            </button>
          </div>
        </section>

        {config?.mode === "server" ? (
          <div className="lan-server-grid">
            <section className="lan-card">
              <div className="lan-card__header">
                <h2 className="lan-card__title">Status Server LAN</h2>
                <span className={`lan-badge ${status?.running ? "lan-badge--success" : "lan-badge--danger"}`}>
                  {status?.running ? "Aktif" : "Berhenti"}
                </span>
              </div>
              <div className="lan-card__body">
                <label className="input-label">
                  Alamat IPv4 LAN
                  <select
                    className="input-field"
                    value={selectedIp}
                    onChange={(e) => setSelectedIp(e.target.value)}
                  >
                    {(status?.local_ips || []).map((ip) => (
                      <option key={ip} value={ip}>{ip}</option>
                    ))}
                  </select>
                </label>
                <div className="lan-kv-row">
                  <span>Port Layanan</span>
                  <strong>{status?.port || serverPort}</strong>
                </div>
                <div className="lan-kv-row">
                  <span>Client WS Terhubung</span>
                  <strong>{status?.connected_ws_clients ?? 0}</strong>
                </div>
                <div className="lan-btn-row">
                  <button type="button" className="btn-secondary" onClick={handleCopyAddress}>
                    <span className="material-symbols-outlined">content_copy</span>
                    Salin Alamat
                  </button>
                  <button
                    type="button"
                    className={status?.running ? "btn-secondary" : "btn-primary"}
                    onClick={handleToggleServer}
                    disabled={busy}
                  >
                    <span className="material-symbols-outlined">{status?.running ? "stop_circle" : "play_circle"}</span>
                    {status?.running ? "Hentikan Server" : "Mulai Server"}
                  </button>
                </div>
              </div>
            </section>

            <section className="lan-card">
              <div className="lan-card__header">
                <h2 className="lan-card__title">Hubungkan HP sebagai Client Mobile</h2>
                {countdown > 0 ? (
                  <span className="lan-badge lan-badge--warning">{formatCountdown(countdown)}</span>
                ) : qrData ? (
                  <span className="lan-badge lan-badge--danger">QR Kedaluwarsa — klik Refresh</span>
                ) : null}
              </div>
              <div className="lan-card__body qr-pairing-box">
                {qrData?.qr_png_base64 ? (
                  <img
                    src={`data:image/png;base64,${qrData.qr_png_base64}`}
                    alt="QR Pairing MikroKas"
                    className="qr-pairing-img"
                  />
                ) : (
                  <div className="qr-pairing-placeholder">
                    <span className="material-symbols-outlined">qr_code_2</span>
                    <span>Tekan tombol di bawah untuk membuat QR Pairing</span>
                  </div>
                )}
                <InfoNote>HP Admin tetap wajib login menggunakan akun Admin/Supervisor setelah memindai QR.</InfoNote>
                <div className="lan-btn-row">
                  <button type="button" className="btn-primary" onClick={handleGenerateQr} disabled={busy || !status?.running}>
                    <span className="material-symbols-outlined">refresh</span>
                    Buat / Refresh QR Pairing
                  </button>
                  {qrData?.payload_json && (
                    <button type="button" className="btn-secondary" onClick={handleCopyPayload}>
                      <span className="material-symbols-outlined">content_copy</span>
                      Salin JSON Payload
                    </button>
                  )}
                </div>
              </div>
            </section>

            <section className="lan-card lan-card--full">
              <div className="lan-card__header">
                <h2 className="lan-card__title">Perangkat Terhubung</h2>
                <button type="button" className="btn-secondary" onClick={loadAll} disabled={busy}>
                  <span className="material-symbols-outlined">refresh</span>
                  Muat ulang
                </button>
              </div>
              <div className="sales-table-wrap">
                <table className="sales-table">
                  <thead>
                    <tr>
                      <th>Nama Perangkat</th>
                      <th>Tipe</th>
                      <th>IP Terakhir</th>
                      <th>Status</th>
                      <th>Aktif Terakhir</th>
                      <th>Aksi</th>
                    </tr>
                  </thead>
                  <tbody>
                    {devices.length === 0 ? (
                      <tr>
                        <td colSpan={6} style={{ textAlign: "center", color: "var(--color-text-secondary)" }}>
                          Belum ada perangkat terhubung
                        </td>
                      </tr>
                    ) : (
                      devices.map((d) => (
                        <tr key={d.device_id}>
                          <td data-label="Nama Perangkat">{d.device_name}</td>
                          <td data-label="Tipe">{d.device_type}</td>
                          <td data-label="IP Terakhir">{d.last_ip || "-"}</td>
                          <td data-label="Status">
                            {d.revoked_at ? (
                              <span className="lan-badge lan-badge--danger">Dicabut</span>
                            ) : d.connected ? (
                              <span className="lan-badge lan-badge--success">Online WS</span>
                            ) : (
                              <span className="lan-badge lan-badge--info">Terdaftar</span>
                            )}
                          </td>
                          <td data-label="Aktif Terakhir">{d.last_seen_at || "-"}</td>
                          <td data-label="Aksi">
                            {!d.revoked_at && (
                              <button
                                type="button"
                                className="btn-secondary"
                                onClick={() => handleRevoke(d.device_id)}
                                disabled={busy}
                              >
                                Cabut Akses
                              </button>
                            )}
                          </td>
                        </tr>
                      ))
                    )}
                  </tbody>
                </table>
              </div>
            </section>
          </div>
        ) : (
          <InfoNote>
            {config?.mode === "client_pc"
              ? "Mode Client aktif. Gunakan layar Login/Pairing atau status bar untuk mengelola koneksi ke Server."
              : "Pilih mode Server LAN di atas untuk mengaktifkan layanan API, WebSocket, dan QR Pairing."}
          </InfoNote>
        )}
      </div>
    </PageShell>
  );
}
