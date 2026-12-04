// ============================================================
// SetupWizard.jsx — Wizard setup awal (first-run) desktop.
// Spesifikasi: docs/designs/device-role-first-run-setup-design.md §5.7.
// Command complete_initial_setup dipanggil SEKALI di langkah akhir;
// batal di tengah = tidak ada penulisan apa pun.
// ============================================================
import { useState } from "react";
import { invoke } from "../utils/ipc";
import { InfoNote } from "../components/PageKit";

const ROLES = [
  { id: "standalone", label: "Standalone", icon: "computer", desc: "Kasir mandiri — database lokal di perangkat ini" },
  { id: "server", label: "Server LAN", icon: "dns", desc: "Database utama — PC kasir lain & HP terhubung via LAN" },
  { id: "client_pc", label: "Client PC Kasir", icon: "point_of_sale", desc: "Kasir tambahan — terhubung ke MikroKas Server" },
];

const STEP_TITLES = [
  "Pilih peran perangkat ini.",
  "Lengkapi data yang dibutuhkan.",
  "Periksa ringkasan, lalu mulai pakai.",
];

export default function SetupWizard({ runtimeConfig, onDone }) {
  // R4: batal di langkah client_pc menyisakan mode tersimpan — isi awal dari konfigurasi.
  const initialMode = ROLES.some((r) => r.id === runtimeConfig?.mode) ? runtimeConfig.mode : "standalone";
  const [step, setStep] = useState(0);
  const [mode, setMode] = useState(initialMode);
  const [namaToko, setNamaToko] = useState("");
  const [password, setPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");
  const [serverPort, setServerPort] = useState(String(runtimeConfig?.server_port || 8080));
  const [serverIp, setServerIp] = useState(runtimeConfig?.server_ip || "");
  const [clientPort, setClientPort] = useState(String(runtimeConfig?.server_port || 8080));
  const [testing, setTesting] = useState(false);
  const [connectionOk, setConnectionOk] = useState(false);
  const [connectedName, setConnectedName] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const [errorMsg, setErrorMsg] = useState("");
  const [finished, setFinished] = useState(false);
  const [serverAddr, setServerAddr] = useState("");

  const modeLabel = ROLES.find((r) => r.id === mode)?.label || mode;

  // Validasi klien = cermin validasi setup_cmd.rs (pesan Rust ditampilkan apa adanya).
  const validateStoreForm = () => {
    const nama = namaToko.trim();
    if (!nama) return "Nama toko wajib diisi";
    if (nama.length > 100) return "Nama toko maksimal 100 karakter";
    if (password.length < 6) return "Password admin minimal 6 karakter";
    if (password.toLowerCase() === "admin") return "Password admin tidak boleh 'admin'";
    if (password !== confirmPassword) return "Konfirmasi password tidak sama";
    if (mode === "server") {
      const p = Number(serverPort);
      if (!Number.isInteger(p) || p < 1024 || p > 65535) return "Port server harus 1024–65535";
    }
    return "";
  };

  const handleStep2Submit = () => {
    if (mode === "client_pc") {
      if (connectionOk) {
        setErrorMsg("");
        setStep(2);
      } else {
        setErrorMsg("Uji koneksi ke Server dahulu sebelum lanjut");
      }
      return;
    }
    const err = validateStoreForm();
    if (err) return setErrorMsg(err);
    setErrorMsg("");
    setStep(2);
  };

  const handleTestConnection = async () => {
    const ip = serverIp.trim();
    const portNum = Number(clientPort);
    if (!ip) return setErrorMsg("IP Address Server wajib diisi");
    if (!Number.isInteger(portNum) || portNum < 1 || portNum > 65535) return setErrorMsg("Port tidak valid (1–65535)");

    setTesting(true);
    setErrorMsg("");
    try {
      const health = await invoke("test_and_save_server_connection", {
        serverIp: ip,
        port: portNum,
        mode: "client_pc",
      });
      setConnectionOk(true);
      setConnectedName(health?.store_name || "Server MikroKas");
    } catch (err) {
      setConnectionOk(false);
      setErrorMsg(String(err) || "Server tidak terjangkau. Pastikan berada di jaringan Wi-Fi/LAN yang sama.");
    } finally {
      setTesting(false);
    }
  };

  const handleFinish = async () => {
    setSubmitting(true);
    setErrorMsg("");
    try {
      await invoke("complete_initial_setup", {
        input: {
          mode,
          server_port: mode === "server" ? Number(serverPort) : null,
          nama_toko: mode === "client_pc" ? null : namaToko.trim(),
          admin_password: mode === "client_pc" ? null : password,
        },
      });
      if (mode === "server") {
        // Server LAN dinyalakan backend setelah flag diset. Bila port bentrok,
        // backend hanya mencatat error: tampilkan peringatan, bukan blokir.
        const st = await invoke("get_lan_server_status").catch(() => null);
        const ip = st?.primary_ip || st?.local_ips?.[0] || "";
        setServerAddr(ip ? `${ip}:${st?.port || Number(serverPort)}` : `Port ${Number(serverPort)}`);
        if (!st?.running) {
          setErrorMsg(
            "Setup tersimpan, tetapi Server LAN belum bisa menyala (port mungkin dipakai proses lain). Nyalakan dari Jaringan & Perangkat."
          );
        }
        setFinished(true);
      } else {
        onDone?.();
      }
    } catch (err) {
      // Flag belum diset oleh backend saat gagal — pengguna bisa mencoba lagi.
      setErrorMsg(String(err) || "Setup gagal. Coba lagi.");
    } finally {
      setSubmitting(false);
    }
  };

  const goBackTo = (target) => {
    setErrorMsg("");
    setStep(target);
  };

  return (
    <div className="setup-wizard-page">
      <div className="lan-card setup-wizard-card">
        <div className="lan-card__header">
          <div>
            <p className="sales-page__eyebrow">PENGATURAN AWAL</p>
            <h1 className="text-headline-md" style={{ margin: 0 }}>Selamat Datang di MikroKas</h1>
            <p className="text-body-sm" style={{ color: "var(--color-text-secondary)", marginTop: 4 }}>
              Langkah {step + 1} dari 3 — {STEP_TITLES[step]}
            </p>
          </div>
          <div className="setup-wizard-progress" aria-hidden="true">
            {[0, 1, 2].map((i) => (
              <span
                key={i}
                className={`setup-wizard-progress-dot${i === step ? " is-active" : i < step ? " is-done" : ""}`}
              />
            ))}
          </div>
        </div>

        {errorMsg && (
          <div className="lan-alert lan-alert--error" role="alert">
            {errorMsg}
          </div>
        )}

        {step === 0 && (
          <div className="setup-wizard-form" role="radiogroup" aria-label="Peran perangkat">
            <div className="lan-mode-grid">
              {ROLES.map((r) => (
                <button
                  key={r.id}
                  type="button"
                  role="radio"
                  aria-checked={mode === r.id}
                  className={`lan-mode-option${mode === r.id ? " is-selected" : ""}`}
                  onClick={() => setMode(r.id)}
                >
                  <span className="material-symbols-outlined">{r.icon}</span>
                  <strong>{r.label}</strong>
                  <span>{r.desc}</span>
                </button>
              ))}
            </div>
            <div className="setup-wizard-actions">
              <span />
              <button type="button" className="btn-primary" onClick={() => goBackTo(1)}>
                Lanjut
                <span className="material-symbols-outlined">arrow_forward</span>
              </button>
            </div>
          </div>
        )}

        {step === 1 && mode !== "client_pc" && (
          <form
            className="setup-wizard-form"
            onSubmit={(e) => {
              e.preventDefault();
              handleStep2Submit();
            }}
          >
            <label className="input-label">
              Nama Toko
              <input
                className="input-field"
                value={namaToko}
                onChange={(e) => setNamaToko(e.target.value)}
                maxLength={100}
                placeholder="Contoh: Toko Berkah Jaya"
                autoFocus
                required
              />
            </label>
            <label className="input-label">
              Password Admin
              <input
                className="input-field"
                type="password"
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                autoComplete="new-password"
                placeholder="Minimal 6 karakter"
                required
              />
            </label>
            <label className="input-label">
              Konfirmasi Password
              <input
                className="input-field"
                type="password"
                value={confirmPassword}
                onChange={(e) => setConfirmPassword(e.target.value)}
                autoComplete="new-password"
                placeholder="Ulangi password admin"
                required
              />
            </label>
            {mode === "server" && (
              <label className="input-label" style={{ maxWidth: 160 }}>
                Port Server
                <input
                  className="input-field"
                  type="number"
                  value={serverPort}
                  onChange={(e) => setServerPort(e.target.value)}
                  min={1024}
                  max={65535}
                  required
                />
              </label>
            )}
            <InfoNote>
              Username admin tetap <strong>admin</strong>; password baru dipakai untuk login pertama.
            </InfoNote>
            <div className="setup-wizard-actions">
              <button type="button" className="btn-secondary" onClick={() => goBackTo(0)}>Kembali</button>
              <button type="submit" className="btn-primary">Lanjut</button>
            </div>
          </form>
        )}

        {step === 1 && mode === "client_pc" && (
          <form
            className="setup-wizard-form"
            onSubmit={(e) => {
              e.preventDefault();
              handleStep2Submit();
            }}
          >
            <label className="input-label">
              IP Address Server
              <input
                className="input-field"
                value={serverIp}
                onChange={(e) => {
                  setServerIp(e.target.value);
                  setConnectionOk(false);
                }}
                placeholder="Contoh: 192.168.1.50"
                autoFocus
                required
              />
            </label>
            <label className="input-label" style={{ maxWidth: 160 }}>
              Port
              <input
                className="input-field"
                type="number"
                value={clientPort}
                onChange={(e) => {
                  setClientPort(e.target.value);
                  setConnectionOk(false);
                }}
                min={1}
                max={65535}
                required
              />
            </label>
            {connectionOk && (
              <p className="text-body-sm" role="status" style={{ color: "var(--color-success, #047857)", margin: 0 }}>
                Terhubung ke {connectedName}. Koneksi tersimpan.
              </p>
            )}
            <InfoNote>
              Alamat IP dan Port tertera di layar MikroKas Server (mode Server LAN). Identitas toko & akun login
              diambil otomatis dari Server.
            </InfoNote>
            <div className="setup-wizard-actions">
              <button type="button" className="btn-secondary" onClick={() => goBackTo(0)}>Kembali</button>
              <button
                type="button"
                className="btn-secondary"
                onClick={handleTestConnection}
                disabled={testing}
              >
                <span className="material-symbols-outlined">wifi_tethering</span>
                {testing ? "Menguji Koneksi..." : "Uji Koneksi"}
              </button>
              <button type="submit" className="btn-primary">Lanjut</button>
            </div>
          </form>
        )}

        {step === 2 && !finished && (
          <div className="setup-wizard-form">
            <div className="setup-wizard-summary">
              <div className="lan-kv-row"><span>Peran Perangkat</span><strong>{modeLabel}</strong></div>
              {mode === "client_pc" ? (
                <div className="lan-kv-row">
                  <span>Server</span>
                  <strong>{serverIp.trim()}:{Number(clientPort)}</strong>
                </div>
              ) : (
                <div className="lan-kv-row"><span>Nama Toko</span><strong>{namaToko.trim()}</strong></div>
              )}
              {mode === "server" && (
                <div className="lan-kv-row"><span>Port Server</span><strong>{Number(serverPort)}</strong></div>
              )}
            </div>
            <InfoNote>
              Tekan Mulai Pakai untuk menyimpan pengaturan. {mode === "server" && "Server LAN akan dinyalakan otomatis."}
            </InfoNote>
            <div className="setup-wizard-actions">
              <button type="button" className="btn-secondary" onClick={() => goBackTo(1)} disabled={submitting}>
                Kembali
              </button>
              <button type="button" className="btn-primary" onClick={handleFinish} disabled={submitting}>
                {submitting ? "Menyimpan..." : errorMsg ? "Coba Lagi" : "Mulai Pakai"}
              </button>
            </div>
          </div>
        )}

        {step === 2 && finished && (
          <div className="setup-wizard-form">
            <p className="text-body-md" role="status" style={{ margin: 0, color: "var(--color-success, #047857)" }}>
              Setup awal selesai.
            </p>
            {mode === "server" && (
              <div className="setup-wizard-summary">
                <div className="lan-kv-row"><span>Alamat Server</span><strong>{serverAddr}</strong></div>
              </div>
            )}
            <InfoNote>
              {mode === "server"
                ? "Login dengan username admin dan password baru, lalu buka Jaringan & Perangkat untuk membuat QR Pairing bagi HP."
                : "Login menggunakan username admin dan password yang baru dibuat."}
            </InfoNote>
            <div className="setup-wizard-actions">
              <span />
              <button type="button" className="btn-primary" onClick={() => onDone?.()}>
                Login sebagai Admin
                <span className="material-symbols-outlined">arrow_forward</span>
              </button>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
