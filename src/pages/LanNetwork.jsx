import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { BrowserQRCodeSvgWriter } from "@zxing/browser";
import { invoke } from "../utils/ipc";
import { useToast } from "../hooks/useToast";
import { PageShell, InfoNote } from "../components/PageKit";
import ServerConfigModal from "../components/lan/ServerConfigModal";
import { getRuntimeModesForPlatform } from "../constants/runtimeModes";

/**
 * Format satu adapter jaringan menjadi label yang mudah dibaca.
 *
 * Urutan adapter TIDAK diubah di sini — fungsi ini hanya memformat teks.
 * Rust sudah mengurutkan adapter (fisik default-route lebih dulu) dan UI
 * wajib menampilkannya apa adanya tanpa sorting ulang di JavaScript.
 *
 * Parameters:
 * - `iface`: objek `NetworkInterface` dari Rust (`name`, `ip`, `is_virtual`, `is_primary`).
 *
 * Returns:
 * - String label, contoh `Wi-Fi — 192.168.1.12 (Disarankan)` atau
 *   `vEthernet — 172.24.0.1 (Jaringan virtual)`.
 */
function formatInterfaceLabel(iface) {
  const base = `${iface.name} — ${iface.ip}`;
  if (iface.is_virtual) {
    return iface.is_primary
      ? `${base} (Jaringan virtual — cadangan)`
      : `${base} (Jaringan virtual)`;
  }
  if (iface.is_primary) {
    return `${base} (Disarankan)`;
  }
  return base;
}

/**
 * Format detik menjadi `mm:ss` untuk hitung mundur token pairing.
 *
 * Parameters:
 * - `sec`: sisa detik (angka).
 *
 * Returns:
 * - String `mm:ss`.
 */
function formatCountdown(sec) {
  const m = String(Math.floor(sec / 60)).padStart(2, "0");
  const s = String(sec % 60).padStart(2, "0");
  return `${m}:${s}`;
}

// Nilai default status tunnel saat status LAN Server belum selesai dimuat.
// Hanya boolean `has_tunnel_token` yang pernah dikirim frontend; token mentah tidak ada.
const DEFAULT_TUNNEL = {
  installed: false,
  binary_path: null,
  status: "stopped",
  mode: "off",
  public_url: null,
  remote_url: null,
  has_tunnel_token: false,
  last_error: null,
};

// Pilihan mode akses luar jaringan. Urutan ini dipakai sebagai radio group.
// Deskripsi ditulis untuk pengguna awam: tanpa istilah reverse proxy/port forwarding.
const REMOTE_ACCESS_MODES = [
  {
    value: "off",
    label: "Hanya LAN",
    description: "HP kasir hanya bisa terhubung dari WiFi toko yang sama.",
    icon: "lan",
  },
  {
    value: "quick",
    label: "Quick Tunnel (gratis)",
    description: "Tanpa akun. Alamatnya berganti setiap kali dinyalakan ulang.",
    icon: "bolt",
  },
  {
    value: "named",
    label: "Named Tunnel (domain tetap)",
    description: "Alamat tetap memakai domain milik Anda dan token Cloudflare.",
    icon: "public",
  },
  {
    value: "custom",
    label: "Alamat Sendiri",
    description: "Pakai alamat online yang sudah Anda siapkan sendiri.",
    icon: "route",
  },
];

/**
 * Terjemahkan status tunnel backend menjadi label + tone badge UI.
 *
 * Parameters:
 * - `tunnelStatus`: nilai `tunnel.status` (`stopped` | `starting` | `running` | `error`).
 *
 * Returns:
 * - Objek `{ label, tone }`; tone dipakai sebagai suffix class `.lan-badge--*`.
 */
function getRemoteStatusView(tunnelStatus) {
  if (tunnelStatus === "running") return { label: "Aktif", tone: "success" };
  if (tunnelStatus === "starting") return { label: "Menghubungkan", tone: "warning" };
  if (tunnelStatus === "error") return { label: "Gangguan", tone: "danger" };
  return { label: "Nonaktif", tone: "neutral" };
}

/**
 * Cek apakah sebuah IP berada di rentang CGNAT Tailscale (100.64.0.0/10).
 *
 * Parameters:
 * - `ip`: string alamat IPv4.
 *
 * Returns:
 * - Boolean true bila oktet kedua 64–127 dan oktet pertama 100.
 */
function isTailscaleIp(ip) {
  const parts = String(ip || "").split(".");
  if (parts.length !== 4) return false;
  const first = Number(parts[0]);
  const second = Number(parts[1]);
  return first === 100 && second >= 64 && second <= 127;
}

/**
 * Cek apakah adapter jaringan adalah antarmuka Tailscale.
 *
 * Parameters:
 * - `iface`: objek `NetworkInterface` dari Rust (`name`, `ip`).
 *
 * Returns:
 * - Boolean true bila nama adapter memuat "tailscale" atau IP di rentang CGNAT.
 */
function isTailscaleInterface(iface) {
  const name = String(iface?.name || "").toLowerCase();
  return name.includes("tailscale") || isTailscaleIp(iface?.ip);
}

/**
 * Klasifikasikan endpoint QR menjadi label singkat untuk daftar alamat.
 *
 * Parameters:
 * - `url`: endpoint string (http/https).
 *
 * Returns:
 * - String label: "Cloudflare Tunnel", "Tailscale", atau "LAN".
 */
function classifyEndpoint(url) {
  const text = String(url || "");
  if (text.startsWith("https://")) return "Cloudflare Tunnel";
  const host = text.replace(/^https?:\/\//i, "").split(":")[0];
  if (isTailscaleIp(host)) return "Tailscale";
  return "LAN";
}

/**
 * Buat pesan error yang aman ditampilkan untuk user.
 *
 * Parameters:
 * - `err`: error dari IPC (string atau objek dengan `message`).
 * - `prefix`: konteks aksi, mis. "Gagal menyimpan konfigurasi".
 *
 * Returns:
 * - String satu baris tanpa objek mentah dan tanpa data sensitif.
 */
function describeIpError(err, prefix) {
  const detail = String(err?.message || err).replace(/^error:\s*/i, "").replace(/\s+/g, " ").trim();
  return detail ? `${prefix}: ${detail}` : prefix;
}

/**
 * HealthQr — QR uji konektivitas `health_url` yang dapat dipindai dari HP.
 *
 * Menggunakan `BrowserQRCodeSvgWriter` dari `@zxing/browser` (sudah terpasang)
 * sehingga tidak menambah paket npm baru. SVG dirender ke dalam `div` lewat
 * ref agar tetap aman dari injeksi HTML.
 *
 * Parameters:
 * - `url`: URL `http://<ip>:<port>/api/health` dari `PairingQrResponse.health_url`.
 */
function HealthQr({ url }) {
  const containerRef = useRef(null);

  useEffect(() => {
    const container = containerRef.current;
    if (!container || !url) return;
    container.innerHTML = "";
    try {
      const writer = new BrowserQRCodeSvgWriter();
      container.appendChild(writer.write(url, 160, 160));
    } catch {
      // Bila encoder gagal, URL teks di bawah QR tetap bisa dipakai manual.
    }
  }, [url]);

  return (
    <div
      ref={containerRef}
      role="img"
      aria-label="QR uji konektivitas health URL"
      style={{
        display: "inline-flex",
        padding: 8,
        borderRadius: 12,
        background: "var(--color-surface-bright)",
        border: "1px solid var(--color-surface-border)",
      }}
    />
  );
}

/**
 * useModalA11y — kelola fokus & tombol Escape untuk dialog konfirmasi.
 *
 * Parameters:
 * - `open`: true saat dialog tampil.
 * - `onClose`: dipanggil saat Escape ditekan (hanya bila `locked` false).
 * - `locked`: true saat proses berjalan; Escape diabaikan.
 *
 * Returns:
 * - `dialogRef`: pasang pada container `.modal-content` (harus `tabIndex={-1}`).
 *
 * Side effects:
 * - Menyimpan `document.activeElement` saat open, memindahkan fokus ke kontrol
 *   pertama di dalam dialog, menjebak Tab/Shift+Tab, dan mengembalikan fokus ke
 *   pemicu saat dialog ditutup.
 */
function useModalA11y(open, onClose, locked) {
  const dialogRef = useRef(null);
  const triggerRef = useRef(null);
  // Simpan callback/nilai terbaru di ref agar effect tidak dijalankan ulang tiap render.
  const onCloseRef = useRef(onClose);
  const lockedRef = useRef(locked);
  onCloseRef.current = onClose;
  lockedRef.current = locked;

  useEffect(() => {
    if (!open) return undefined;
    triggerRef.current = document.activeElement;

    const dialog = dialogRef.current;
    const getFocusable = () => {
      if (!dialog) return [];
      return Array.from(
        dialog.querySelectorAll(
          'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])',
        ),
      );
    };

    // Pindahkan fokus ke kontrol pertama (atau container) saat dialog terbuka.
    const first = getFocusable()[0];
    if (first) {
      first.focus();
    } else if (dialog) {
      dialog.focus();
    }

    const handleKeyDown = (event) => {
      if (event.key === "Escape") {
        if (!lockedRef.current) {
          event.preventDefault();
          onCloseRef.current();
        }
        return;
      }
      if (event.key !== "Tab") return;
      const items = getFocusable();
      if (items.length === 0) {
        event.preventDefault();
        dialog?.focus();
        return;
      }
      const firstEl = items[0];
      const lastEl = items[items.length - 1];
      if (event.shiftKey && document.activeElement === firstEl) {
        event.preventDefault();
        lastEl.focus();
      } else if (!event.shiftKey && document.activeElement === lastEl) {
        event.preventDefault();
        firstEl.focus();
      }
    };

    document.addEventListener("keydown", handleKeyDown);
    return () => {
      document.removeEventListener("keydown", handleKeyDown);
      const trigger = triggerRef.current;
      if (trigger && typeof trigger.focus === "function") {
        trigger.focus();
      }
    };
  }, [open]);

  return dialogRef;
}

/**
 * ServerOffCard — kartu ajakan menyalakan Server Kasir saat server belum aktif.
 *
 * Dipakai pada mode Standalone (perangkat belum menjadi server) dan pada mode
 * Server yang servernya sedang berhenti. Semua teks memakai bahasa sehari-hari.
 *
 * Parameters:
 * - `port`: port TCP yang akan dibuka (angka).
 * - `busy`: true saat proses aktivasi berjalan; tombol dinonaktifkan.
 * - `onActivate`: dipanggil saat user menekan tombol aktivasi.
 *
 * Returns:
 * - Elemen `<section>` bergaya `.lan-card` (selalu selebar grid).
 */
function ServerOffCard({ port, busy, onActivate }) {
  return (
    <section className="lan-card lan-card--full" aria-labelledby="lan-server-off-title">
      <div className="lan-card__header">
        <h2 id="lan-server-off-title" className="lan-card__title">
          Nyalakan Server Kasir
        </h2>
        <span className="lan-badge lan-badge--warning">Belum menyala</span>
      </div>
      <div className="lan-card__body">
        <p className="lan-card__hint">
          Supaya HP atau komputer lain bisa terhubung, nyalakan Server Kasir di komputer ini.
        </p>
        <p className="text-body-md">
          Server Kasir memakai port <strong>{port}</strong> di jaringan toko. Setelah menyala,
          MikroKas langsung membuat QR Pairing baru.
        </p>
        <div className="lan-btn-row">
          <button type="button" className="btn-primary" onClick={onActivate} disabled={busy}>
            <span className="material-symbols-outlined" aria-hidden="true">
              power_settings_new
            </span>
            Nyalakan Server &amp; Buat QR
          </button>
        </div>
        {busy && (
          <p className="text-label-md lan-card__hint">Tombol nonaktif selama proses berjalan.</p>
        )}
      </div>
    </section>
  );
}

export default function LanNetwork() {
  const { addToast } = useToast();
  const [config, setConfig] = useState(null);
  const [selectedMode, setSelectedMode] = useState("standalone");
  const [serverPort, setServerPort] = useState(8080);
  const [status, setStatus] = useState(null);
  const [selectedIp, setSelectedIp] = useState("");
  const [customIp, setCustomIp] = useState("");
  const [qrData, setQrData] = useState(null);
  const [countdown, setCountdown] = useState(0);
  const [devices, setDevices] = useState([]);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [confirmActivate, setConfirmActivate] = useState(false);
  const [confirmReset, setConfirmReset] = useState(false);
  const [stepError, setStepError] = useState("");
  const [identityResetNotice, setIdentityResetNotice] = useState(false);
  // Mode tunnel yang dipilih user (boleh belum disimpan) vs mode tersimpan di backend.
  const [remoteMode, setRemoteMode] = useState("off");
  const [namedUrl, setNamedUrl] = useState("");
  const [customUrl, setCustomUrl] = useState("");
  // Token hanya ada di state input dan segera dikosongkan setelah disimpan.
  const [tunnelToken, setTunnelToken] = useState("");
  const [remoteBusy, setRemoteBusy] = useState(null);
  const [remoteActionError, setRemoteActionError] = useState("");
  const [qrRefreshNeeded, setQrRefreshNeeded] = useState(false);
  const [qrRefreshing, setQrRefreshing] = useState(false);
  // Hasil `apply_firewall_rule`: { supported, platform, rule_exists, applied, message }.
  // `null` berarti perbaikan otomatis belum dicoba pada sesi ini.
  const [firewallFix, setFirewallFix] = useState(null);
  const [firewallBusy, setFirewallBusy] = useState(false);
  // Penyimpanan toggle "Jalankan Host di tray (headless)" sedang berjalan.
  const [headlessBusy, setHeadlessBusy] = useState(false);
  // Nilai optimistis toggle headless: `null` = ikuti `config.headless_enabled` dari backend.
  // Mencegah checkbox terlihat kembali ke nilai lama selama IPC berjalan.
  const [headlessPending, setHeadlessPending] = useState(null);
  // Modal konfigurasi alamat Server Kasir untuk mode Client PC.
  const [showClientConfig, setShowClientConfig] = useState(false);
  // Ringkasan antrean offline mode Client PC: `{ pending_count, failed_count }`.
  const [clientQueue, setClientQueue] = useState(null);

  // Sinkronkan pilihan radio dengan mode tunnel yang tersimpan setelah load/save.
  useEffect(() => {
    const savedMode = status?.tunnel?.mode;
    if (savedMode) setRemoteMode(savedMode);
  }, [status?.tunnel?.mode]);

  // URL tersimpan dipakai sebagai nilai awal bila user belum mengetik manual.
  useEffect(() => {
    const savedUrl = status?.tunnel?.remote_url || "";
    setNamedUrl(savedUrl);
    setCustomUrl(savedUrl);
  }, [status?.tunnel?.remote_url]);

  // Mode yang boleh tampil mengikuti platform Rust (`RuntimeConfig.platform_os`).
  const platformModes = useMemo(
    () => getRuntimeModesForPlatform(config?.platform_os || "desktop"),
    [config?.platform_os],
  );

  // IP efektif: override kustom bila diisi, selain itu adapter terpilih.
  const effectiveIp = customIp.trim() || selectedIp;
  const activePort = status?.port || Number(serverPort) || 8080;
  const serverRunning = Boolean(status?.running);
  const isServerMode = config?.mode === "server";
  // Label peran yang sedang tersimpan, dipakai badge "Aktif: ..." pada kartu peran.
  const activeModeLabel =
    platformModes.find((m) => m.value === config?.mode)?.label || config?.mode || "Standalone";
  const tunnel = status?.tunnel || DEFAULT_TUNNEL;
  const remoteStatus = getRemoteStatusView(tunnel.status);
  const activeRemoteUrl =
    tunnel.mode === "custom" ? tunnel.remote_url || tunnel.public_url : tunnel.public_url;

  // Alamat & endpoint nyata dari state (bukan nilai hardcode).
  const statusInterfaces = status?.interfaces || [];
  const selectedInterface =
    statusInterfaces.find((iface) => iface.ip === (selectedIp || effectiveIp)) ||
    statusInterfaces[0] ||
    null;
  const lanIp = effectiveIp || selectedInterface?.ip || status?.primary_ip || status?.local_ips?.[0] || "";
  const lanLabel = selectedInterface?.name || "LAN";
  const tailscaleInterface =
    statusInterfaces.find(isTailscaleInterface) || null;
  const tailscaleIp =
    tailscaleInterface?.ip || (status?.local_ips || []).find(isTailscaleIp) || "";
  const serverAddress = lanIp ? `${lanIp}:${activePort}` : `-:${activePort}`;
  const qrEndpointList = (() => {
    const urls =
      qrData?.endpoints?.length > 0
        ? qrData.endpoints
        : [
            lanIp ? `http://${lanIp}:${activePort}` : null,
            tailscaleIp ? `http://${tailscaleIp}:${activePort}` : null,
            activeRemoteUrl || null,
          ].filter(Boolean);
    const seen = new Set();
    return urls
      .filter((url) => {
        if (seen.has(url)) return false;
        seen.add(url);
        return true;
      })
      .map((url) => ({ url, label: classifyEndpoint(url) }));
  })();
  const clientQueuePending = clientQueue
    ? Number(clientQueue.pending_count || 0) + Number(clientQueue.failed_count || 0)
    : 0;
  const headerStatus = isServerMode
    ? {
        tone: serverRunning ? "success" : "danger",
        label: `${serverRunning ? "Host Aktif" : "Host Berhenti"} • Port ${activePort}`,
      }
    : config?.mode === "client_pc"
      ? {
          tone: "info",
          label: `Mode Client • ${config?.server_ip || "-"}:${config?.server_port || 8080}`,
        }
      : { tone: "neutral", label: `Mode ${activeModeLabel}` };

  // Muat jumlah antrean offline saat perangkat berperan Client PC.
  useEffect(() => {
    if (config?.mode !== "client_pc") {
      setClientQueue(null);
      return undefined;
    }
    let cancelled = false;
    invoke("get_offline_queue_status")
      .then((queueStatus) => {
        if (!cancelled) {
          setClientQueue(queueStatus || { pending_count: 0, failed_count: 0 });
        }
      })
      .catch(() => {
        if (!cancelled) setClientQueue(null);
      });
    return () => {
      cancelled = true;
    };
  }, [config?.mode, config?.server_ip, config?.server_port]);

  // Hasil perbaikan firewall terikat ke port aktif; port berganti berarti hasil lama gugur.
  useEffect(() => {
    setFirewallFix(null);
  }, [activePort]);

  // Fokus/Escape/Tab-trap untuk dua dialog konfirmasi.
  const activateDialogRef = useModalA11y(confirmActivate, () => setConfirmActivate(false), busy);
  const resetDialogRef = useModalA11y(confirmReset, () => setConfirmReset(false), busy);

  // Aturan firewall tidak membatasi remoteip: klien dari subnet lain (Tailscale,
  // hotspot, VLAN, atau router forwarding) harus tetap bisa masuk ke Server LAN.
  const netshCommand = `netsh advfirewall firewall add rule name="MikroKas LAN Server (TCP ${activePort})" dir=in action=allow protocol=TCP localport=${activePort} profile=private,public`;

  const loadAll = useCallback(async () => {
    try {
      const cfg = await invoke("get_runtime_config");
      setConfig(cfg);
      const modes = getRuntimeModesForPlatform(cfg.platform_os || "desktop");
      setSelectedMode(
        modes.some((m) => m.value === cfg.mode) ? cfg.mode : modes[0]?.value || "standalone",
      );
      setServerPort(cfg.server_port || 8080);

      if (cfg.mode === "server") {
        const [srvStatus, paired] = await Promise.all([
          invoke("get_lan_server_status"),
          invoke("list_paired_devices"),
        ]);
        setStatus(srvStatus);
        setSelectedIp(
          (prev) =>
            prev ||
            srvStatus.interfaces?.[0]?.ip ||
            srvStatus.primary_ip ||
            srvStatus.local_ips?.[0] ||
            "",
        );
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

  // Hitung mundur token pairing (TTL 300 detik dari Rust).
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

  /**
   * Alur satu-klik "Aktifkan Mode Server & Buat QR".
   *
   * Memanggil tiga command Rust secara berurutan dan menandai tahap yang gagal:
   * 1. `set_runtime_mode` (mode server + port)
   * 2. `start_lan_server` (port aktif; idempoten bila sudah berjalan)
   * 3. `generate_pairing_qr` (QR + token pairing)
   *
   * Side effects: mengubah mode runtime, menyalakan listener LAN, dan
   * membuat token pairing baru (membatalkan QR/token sebelumnya).
   */
  const handleActivateServer = async () => {
    setBusy(true);
    setStepError("");
    setIdentityResetNotice(false);
    try {
      let updated;
      try {
        updated = await invoke("set_runtime_mode", {
          mode: "server",
          serverPort: Number(serverPort) || 8080,
        });
        setConfig(updated);
        window.dispatchEvent(new Event("runtime-config-changed"));
      } catch (err) {
        throw new Error(`Gagal di tahap 1 (mengubah mode server): ${err}`);
      }

      try {
        const srvStatus = await invoke("start_lan_server", {
          port: Number(serverPort) || 8080,
        });
        setStatus(srvStatus);
      } catch (err) {
        throw new Error(`Gagal di tahap 2 (menyalakan Server LAN): ${err}`);
      }

      try {
        const qr = await invoke("generate_pairing_qr", { serverIp: effectiveIp || null });
        setQrData(qr);
        setCountdown(qr.ttl_seconds || 300);
      } catch (err) {
        throw new Error(`Gagal di tahap 3 (membuat QR Pairing): ${err}`);
      }

      setConfirmActivate(false);
      addToast("Mode Server aktif dan QR Pairing dibuat", "success");
      await loadAll();
    } catch (err) {
      const message = String(err?.message || err);
      setStepError(message);
      addToast(message, "error");
      // Muat ulang status agar `last_lan_error` dan adapter terbaru terlihat.
      await loadAll();
    } finally {
      setBusy(false);
    }
  };

  const handleToggleServer = async () => {
    setBusy(true);
    setStepError("");
    try {
      const next = serverRunning
        ? await invoke("stop_lan_server")
        : await invoke("start_lan_server", { port: Number(serverPort) || 8080 });
      setStatus(next);
      addToast(next.running ? "Server LAN aktif" : "Server LAN dihentikan", "success");
    } catch (err) {
      addToast(`Gagal mengubah status server: ${err}`, "error");
      await loadAll();
    } finally {
      setBusy(false);
    }
  };

  /**
   * Simpan toggle "Jalankan Host di tray (headless)" ke backend.
   *
   * Parameters:
   * - `enabled`: nilai checkbox baru.
   *
   * Returns:
   * - Promise<void>.
   *
   * Side effects:
   * - Menulis `app_runtime_config.headless_enabled` lewat IPC `set_headless_enabled`.
   * - Memancarkan `runtime-config-changed` agar `App.jsx` memuat ulang konfigurasi,
   *   lalu `loadAll()` menyegarkan nilai checkbox dari backend.
   * - Tray proses yang sedang berjalan tidak berubah: nilai baru berlaku setelah
   *   aplikasi dijalankan ulang (dijelaskan pada teks bantuan di UI).
   */
  const handleToggleHeadless = async (enabled) => {
    setHeadlessBusy(true);
    setHeadlessPending(enabled);
    try {
      await invoke("set_headless_enabled", { enabled });
      window.dispatchEvent(new Event("runtime-config-changed"));
      addToast(
        enabled
          ? "Host akan berjalan di tray setelah aplikasi dijalankan ulang"
          : "Host akan menampilkan jendela setelah aplikasi dijalankan ulang",
        "success",
      );
      await loadAll();
    } catch (err) {
      addToast(`Gagal menyimpan pengaturan tray: ${err}`, "error");
    } finally {
      // Kembali mengikuti nilai tersimpan (config baru bila sukses, nilai lama bila gagal).
      setHeadlessPending(null);
      setHeadlessBusy(false);
    }
  };

  const handleCopyAddress = async () => {
    const ip = effectiveIp || status?.primary_ip;
    if (!ip) return addToast("IP LAN belum terdeteksi", "error");
    const addr = `${ip}:${activePort}`;
    try {
      await navigator.clipboard.writeText(addr);
      addToast(`Alamat ${addr} disalin`, "success");
    } catch {
      addToast(`Alamat Server: ${addr}`, "info");
    }
    return undefined;
  };

  const handleGenerateQr = async () => {
    setBusy(true);
    setStepError("");
    try {
      const qr = await invoke("generate_pairing_qr", { serverIp: effectiveIp || null });
      setQrData(qr);
      setCountdown(qr.ttl_seconds || 300);
      setIdentityResetNotice(false);
      setQrRefreshNeeded(false);
      addToast("QR Pairing baru dibuat", "success");
      await loadAll();
    } catch (err) {
      addToast(`Gagal membuat QR Pairing: ${err}`, "error");
      await loadAll();
    } finally {
      setBusy(false);
    }
  };

  const handleCopyToken = async () => {
    if (!qrData?.pairing_token) return;
    // Token sengaja TIDAK pernah ditulis ke console/jslog.
    try {
      await navigator.clipboard.writeText(qrData.pairing_token);
      addToast("Token pairing disalin", "success");
    } catch {
      addToast("Gagal menyalin token; salin manual dari kolom token", "error");
    }
  };

  const handleCopyHealthUrl = async () => {
    if (!qrData?.health_url) return;
    try {
      await navigator.clipboard.writeText(qrData.health_url);
      addToast("URL health disalin", "success");
    } catch {
      addToast("Gagal menyalin URL health", "error");
    }
  };

  const handleCopyNetsh = async () => {
    try {
      await navigator.clipboard.writeText(netshCommand);
      addToast("Perintah netsh disalin", "success");
    } catch {
      addToast("Gagal menyalin perintah netsh", "error");
    }
  };

  /**
   * Minta Windows menambahkan aturan firewall untuk port Server Kasir.
   *
   * Memanggil IPC `apply_firewall_rule`; di Windows proses ini memunculkan
   * prompt izin administrator (UAC), sehingga tombol menampilkan status
   * "Menunggu izin administrator…" selama menunggu.
   *
   * Parameters:
   * - Tidak ada (memakai `activePort` dari status server).
   *
   * Returns:
   * - Promise<void>.
   *
   * Side effects:
   * - Menulis state `firewallFix` (hasil untuk pesan inline) dan `firewallBusy`.
   * - Menampilkan toast sukses/gagal; tidak pernah mencatat data sensitif.
   */
  const handleFixFirewall = async () => {
    setFirewallBusy(true);
    try {
      const result = await invoke("apply_firewall_rule", { port: activePort });
      setFirewallFix(result);
      if (result?.applied) {
        addToast("Izin diberikan. Aturan firewall ditambahkan.", "success");
      } else if (result?.rule_exists) {
        addToast("Jaringan sudah siap.", "success");
      }
    } catch (err) {
      const message = describeIpError(err, "Gagal memperbaiki firewall otomatis");
      setFirewallFix({
        supported: true,
        platform: "",
        rule_exists: false,
        applied: false,
        message,
      });
      addToast(message, "error");
    } finally {
      setFirewallBusy(false);
    }
  };

  /**
   * Perbarui QR Pairing setelah endpoint akses remote berubah.
   *
   * Hanya dijalankan bila QR sudah tampil. Bila regenerasi gagal, kartu QR
   * menampilkan banner 1-klik agar user tetap bisa menyamakan payload QR.
   *
   * Side effects: mengganti token pairing, countdown, dan status banner QR.
   */
  const refreshQrAfterRemoteChange = async () => {
    if (!qrData) return;
    setQrRefreshing(true);
    try {
      const qr = await invoke("generate_pairing_qr", { serverIp: effectiveIp || null });
      setQrData(qr);
      setCountdown(qr.ttl_seconds || 300);
      setQrRefreshNeeded(false);
    } catch {
      setQrRefreshNeeded(true);
      addToast("QR belum diperbarui. Silakan buat ulang QR Pairing.", "error");
    } finally {
      setQrRefreshing(false);
    }
  };

  /**
   * Simpan mode/URL/token akses remote ke backend.
   *
   * Parameters:
   * - `mode`: mode tunnel target (`off` | `quick` | `named` | `custom`).
   * - `options.clearToken`: hapus token tersimpan (khusus tombol Hapus Token).
   * - `options.refreshQr`: regenerate QR setelah konfigurasi berubah.
   *
   * Returns:
   * - `TunnelStatusView` terbaru, atau `null` bila validasi/IPC gagal.
   *
   * Side effects: menulis DB, menghentikan tunnel lama, mengosongkan input token,
   * dan memperbarui QR bila sedang ditampilkan.
   */
  const saveRemoteConfig = async (mode, { clearToken = false, refreshQr = true } = {}) => {
    setRemoteActionError("");
    let remoteUrl = null;
    if (mode === "named" || mode === "custom") {
      const typed = mode === "named" ? namedUrl : customUrl;
      remoteUrl = (typed || tunnel.remote_url || "").trim();
      if (!remoteUrl) {
        const message =
          mode === "named"
            ? "Isi URL HTTPS Domain terlebih dahulu."
            : "Isi URL Eksternal terlebih dahulu.";
        setRemoteActionError(message);
        addToast(message, "error");
        return null;
      }
    }
    const token = mode === "named" && !clearToken ? tunnelToken.trim() : "";
    try {
      const updated = await invoke("save_remote_access_config", {
        mode,
        remoteUrl,
        tunnelToken: token || null,
        clearTunnelToken: clearToken,
      });
      setStatus(updated);
      setTunnelToken("");
      if (refreshQr) await refreshQrAfterRemoteChange();
      return updated;
    } catch (err) {
      const message = describeIpError(err, "Gagal menyimpan akses remote");
      setRemoteActionError(message);
      addToast(message, "error");
      return null;
    }
  };

  /** Simpan konfigurasi akses remote dari tombol Simpan. */
  const handleSaveRemote = async () => {
    setRemoteBusy("save");
    try {
      const updated = await saveRemoteConfig(remoteMode);
      if (updated) {
        addToast(
          remoteMode === "off" ? "Akses remote dimatikan" : "Pengaturan akses remote disimpan",
          "success",
        );
      }
    } finally {
      setRemoteBusy(null);
    }
  };

  /** Pasang biner cloudflared resmi lewat command Rust satu-klik. */
  const handleInstallTunnel = async () => {
    setRemoteBusy("install");
    setRemoteActionError("");
    try {
      const updated = await invoke("ensure_cloudflared_binary");
      setStatus(updated);
      addToast("cloudflared berhasil dipasang", "success");
    } catch (err) {
      const message = describeIpError(err, "Gagal memasang cloudflared");
      setRemoteActionError(message);
      addToast(message, "error");
    } finally {
      setRemoteBusy(null);
    }
  };

  /**
   * Simpan konfigurasi lalu jalankan Quick/Named Tunnel.
   *
   * Konfigurasi disimpan lebih dulu agar backend membaca mode dan token yang
   * sama dengan mode yang dipilih di UI saat QR dihasilkan ulang.
   */
  const handleStartTunnel = async () => {
    if (remoteMode !== "quick" && remoteMode !== "named") return;
    if (!serverRunning) {
      setRemoteActionError("Nyalakan Server LAN terlebih dahulu sebelum mengaktifkan tunnel.");
      return;
    }
    if (remoteMode === "named" && !tunnel.has_tunnel_token && !tunnelToken.trim()) {
      setRemoteActionError("Masukkan Token Cloudflare Tunnel terlebih dahulu.");
      return;
    }
    setRemoteBusy("start");
    setRemoteActionError("");
    try {
      const saved = await saveRemoteConfig(remoteMode, { refreshQr: false });
      if (!saved) return;
      const updated = await invoke("start_remote_tunnel", { mode: remoteMode });
      setStatus(updated);
      addToast(
        updated.status === "running"
          ? "Tunnel aktif. QR Pairing sedang disamakan..."
          : "Tunnel sedang menghubungkan...",
        "success",
      );
      await refreshQrAfterRemoteChange();
    } catch (err) {
      const message = describeIpError(err, "Gagal mengaktifkan tunnel");
      setRemoteActionError(message);
      addToast(message, "error");
    } finally {
      setRemoteBusy(null);
    }
  };

  /** Hentikan tunnel dan samakan QR dengan endpoint LAN saja. */
  const handleStopTunnel = async () => {
    setRemoteBusy("stop");
    setRemoteActionError("");
    try {
      const updated = await invoke("stop_remote_tunnel");
      setStatus(updated);
      addToast("Tunnel dihentikan", "success");
      await refreshQrAfterRemoteChange();
    } catch (err) {
      const message = describeIpError(err, "Gagal menghentikan tunnel");
      setRemoteActionError(message);
      addToast(message, "error");
    } finally {
      setRemoteBusy(null);
    }
  };

  /** Hapus token tersimpan tanpa pernah menampilkan atau mencatat token mentah. */
  const handleClearTunnelToken = async () => {
    setRemoteBusy("clear-token");
    try {
      const updated = await saveRemoteConfig(remoteMode, { clearToken: true });
      if (updated) addToast("Token Cloudflare Tunnel dihapus", "success");
    } finally {
      setRemoteBusy(null);
    }
  };

  /** Salin URL HTTPS aktif ke clipboard dengan konfirmasi toast. */
  const handleCopyRemoteUrl = async () => {
    if (!activeRemoteUrl) return;
    try {
      await navigator.clipboard.writeText(activeRemoteUrl);
      addToast("URL online disalin", "success");
    } catch {
      addToast("Gagal menyalin URL online", "error");
    }
  };

  /**
   * Ganti `server_instance_id` Server dengan UUID baru.
   *
   * Side effects: QR/token lama tidak lagi cocok dengan identitas baru,
   * sehingga QR di state dibersihkan dan pengguna diminta membuat QR baru.
   */
  const handleResetIdentity = async () => {
    setBusy(true);
    try {
      await invoke("regenerate_server_instance_id");
      setQrData(null);
      setCountdown(0);
      setConfirmReset(false);
      setIdentityResetNotice(true);
      addToast("Identitas server diperbarui. Buat QR Pairing baru.", "success");
      await loadAll();
    } catch (err) {
      addToast(`Gagal mereset identitas server: ${err}`, "error");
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

  // Teks alasan eksplisit di bawah kontrol yang dinonaktifkan.
  const busyReason = (
    <p className="text-label-md" style={{ color: "var(--color-text-secondary)" }}>
      Tombol nonaktif selama proses berjalan.
    </p>
  );

  return (
    <PageShell
      eyebrow="PENGATURAN JARINGAN"
      title="Jaringan & Perangkat"
      description="Tentukan peran komputer ini, nyalakan Server Kasir, lalu hubungkan HP kasir lewat QR."
      actions={
        <div className={`lan-header-status lan-header-status--${headerStatus.tone}`}>
          <span className="lan-header-status__dot" aria-hidden="true" />
          <span className="lan-header-status__label lan-mono">{headerStatus.label}</span>
        </div>
      }
      loading={loading}
    >
      <div className="lan-grid">
        {/* 1. Peran perangkat */}
        <section className="lan-card lan-card--full" aria-labelledby="lan-role-title">
          <div className="lan-card__header">
            <div>
              <h2 id="lan-role-title" className="lan-card__title">
                Peran Perangkat
              </h2>
              <p className="lan-card__hint">
                Pilih bagaimana komputer ini beroperasi dalam ekosistem kasir toko Anda.
              </p>
            </div>
            <span className="lan-badge lan-badge--info">Aktif: {activeModeLabel}</span>
          </div>
          <div className="lan-card__body">
            <div className="lan-mode-grid" role="group" aria-label="Peran perangkat">
              {platformModes.map((m) => {
                const selected = selectedMode === m.value;
                return (
                  <button
                    key={m.value}
                    type="button"
                    className={`lan-mode-option${selected ? " is-selected" : ""}`}
                    aria-pressed={selected}
                    onClick={() => setSelectedMode(m.value)}
                  >
                    <span className="lan-mode-option__top">
                      <span className="lan-mode-option__icon">
                        <span className="material-symbols-outlined" aria-hidden="true">
                          {m.icon}
                        </span>
                      </span>
                      {m.value === "server" && <span className="lan-mode-option__pill">Host</span>}
                      {selected && (
                        <span className="lan-mode-option__check" aria-hidden="true">
                          <span className="material-symbols-outlined">check_circle</span>
                        </span>
                      )}
                    </span>
                    <span className="lan-mode-option__copy">
                      <strong>{m.label}</strong>
                      <span>{m.shortDesc}</span>
                    </span>
                  </button>
                );
              })}
            </div>
            <div className="lan-mode-footer">
              <label className="lan-field lan-field--port">
                <span className="lan-field__label">Port Server</span>
                <input
                  type="number"
                  className="input-field lan-mono"
                  value={serverPort}
                  onChange={(e) => setServerPort(e.target.value)}
                  min={1024}
                  max={65535}
                />
                <span className="lan-field__help">
                  Port default 8080 untuk komunikasi LAN &amp; QR Pairing
                </span>
              </label>
              <button
                type="button"
                className="btn-primary lan-mode-footer__action"
                onClick={handleSaveMode}
                disabled={busy}
              >
                <span className="material-symbols-outlined" aria-hidden="true">
                  power_settings_new
                </span>
                Aktifkan Mode
              </button>
            </div>
            <div className="lan-info-banner">
              <span className="material-symbols-outlined" aria-hidden="true">
                info
              </span>
              <span>Perubahan mode akan memulai ulang layanan jaringan lokal.</span>
            </div>
            {busy && busyReason}
            <details className="lan-details">
              <summary>
                Pelajari lebih lanjut
                <span className="material-symbols-outlined lan-details__chevron" aria-hidden="true">
                  expand_more
                </span>
              </summary>
              <div className="lan-details__body">
                <p className="text-body-md">
                  {platformModes.find((m) => m.value === selectedMode)?.detailDesc}
                </p>
                <p className="text-label-md lan-card__hint">
                  Port bawaan 8080 sudah cocok untuk hampir semua kasir. Ubah hanya bila port itu
                  dipakai aplikasi lain.
                </p>
              </div>
            </details>
          </div>
        </section>

        {isServerMode ? (
          <>
            {/* 2. Server kasir */}
            <section className="lan-card lan-card--col" aria-labelledby="lan-server-title">
              <div className="lan-card__header">
                <div className="lan-card__title-row">
                  <h2 id="lan-server-title" className="lan-card__title">
                    Server Kasir
                  </h2>
                  <span
                    className={`lan-badge ${
                      serverRunning ? "lan-badge--success" : "lan-badge--danger"
                    }`}
                  >
                    {serverRunning ? "Aktif" : "Berhenti"}
                  </span>
                </div>
                <span className="lan-card__meta">
                  Port layanan: <strong className="lan-mono">{activePort}</strong>
                </span>
              </div>
              <div className="lan-card__body">
                <p className="lan-card__hint">
                  {serverRunning
                    ? "Server menyala. HP dan komputer lain di jaringan ini bisa terhubung."
                    : "Server berhenti. Nyalakan agar perangkat lain bisa terhubung."}
                </p>

                <div className="lan-endpoint-list">
                  {lanIp && (
                    <div className="lan-endpoint-row">
                      <div className="lan-endpoint-row__main">
                        <span className="material-symbols-outlined" aria-hidden="true">
                          lan
                        </span>
                        <span className="lan-endpoint-row__label">{lanLabel}:</span>
                        <strong className="lan-endpoint-row__value lan-mono">{lanIp}</strong>
                      </div>
                      <span className="lan-endpoint-row__port lan-mono">:{activePort}</span>
                    </div>
                  )}
                  {tailscaleIp && (
                    <div className="lan-endpoint-row">
                      <div className="lan-endpoint-row__main">
                        <span className="material-symbols-outlined" aria-hidden="true">
                          vpn_lock
                        </span>
                        <span className="lan-endpoint-row__label">Tailscale:</span>
                        <strong className="lan-endpoint-row__value lan-mono">{tailscaleIp}</strong>
                      </div>
                      <span className="lan-endpoint-row__port lan-mono">:{activePort}</span>
                    </div>
                  )}
                </div>

                {statusInterfaces.length ? (
                  <label className="lan-field">
                    <span className="lan-field__label">Jaringan yang dipakai</span>
                    <select
                      className="input-field"
                      value={selectedIp}
                      onChange={(e) => setSelectedIp(e.target.value)}
                    >
                      {statusInterfaces.map((iface) => (
                        <option key={`${iface.name}-${iface.ip}`} value={iface.ip}>
                          {formatInterfaceLabel(iface)}
                        </option>
                      ))}
                    </select>
                  </label>
                ) : (
                  <InfoNote icon="lan">
                    Belum ada jaringan yang terdeteksi. Sambungkan komputer ke WiFi atau kabel LAN.
                  </InfoNote>
                )}

                <div className="lan-kv-list">
                  <div className="lan-kv-row">
                    <span>Port layanan</span>
                    <strong className="lan-mono">{activePort}</strong>
                  </div>
                  <div className="lan-kv-row">
                    <span>Perangkat sedang terhubung</span>
                    <strong className="lan-mono">{status?.connected_ws_clients ?? 0}</strong>
                  </div>
                </div>

                {/* Host di tray (design §4.3/§7.7): nilai baru berlaku setelah restart. */}
                <div className="lan-switch-row">
                  <div className="lan-switch-row__copy">
                    <label className="lan-switch-row__title" htmlFor="lan-headless-toggle">
                      Jalankan Host di tray (headless)
                    </label>
                    <p id="lan-headless-help" className="lan-card__hint">
                      Server tetap berjalan di latar belakang meski jendela aplikasi ditutup.
                      Berlaku setelah aplikasi dijalankan ulang; tray menyediakan
                      Mulai/Hentikan/Keluar.
                    </p>
                  </div>
                  <label className="lan-switch">
                    <input
                      id="lan-headless-toggle"
                      type="checkbox"
                      className="lan-switch__input"
                      checked={headlessPending ?? Boolean(config?.headless_enabled)}
                      onChange={(e) => handleToggleHeadless(e.target.checked)}
                      disabled={busy || headlessBusy}
                      aria-describedby="lan-headless-help"
                    />
                    <span className="lan-switch__track" aria-hidden="true" />
                  </label>
                </div>
                {headlessBusy && (
                  <p className="text-label-md lan-card__hint">Menyimpan pengaturan tray…</p>
                )}

                <details className="lan-details">
                  <summary>
                    Alamat jaringan lanjutan
                    <span className="material-symbols-outlined lan-details__chevron" aria-hidden="true">
                      expand_more
                    </span>
                  </summary>
                  <div className="lan-details__body">
                    <label className="input-label" htmlFor="lan-custom-ip">
                      Alamat jaringan khusus (opsional)
                    </label>
                    <input
                      id="lan-custom-ip"
                      type="text"
                      className="input-field lan-mono"
                      value={customIp}
                      onChange={(e) => setCustomIp(e.target.value)}
                      placeholder="Contoh: 192.168.1.10"
                      inputMode="decimal"
                    />
                    <p className="text-label-md lan-card__hint">
                      Isi hanya bila alamat komputer ini tidak muncul di daftar di atas.
                    </p>
                  </div>
                </details>
              </div>
              <div className="lan-card__footer">
                <button type="button" className="btn-secondary" onClick={handleCopyAddress}>
                  <span className="material-symbols-outlined" aria-hidden="true">
                    content_copy
                  </span>
                  Salin Alamat
                </button>
                <button
                  type="button"
                  className={serverRunning ? "btn-secondary lan-btn-danger" : "btn-primary"}
                  onClick={handleToggleServer}
                  disabled={busy}
                >
                  <span className="material-symbols-outlined" aria-hidden="true">
                    {serverRunning ? "stop_circle" : "play_circle"}
                  </span>
                  {serverRunning ? "Hentikan Server" : "Nyalakan Server"}
                </button>
                {busy && busyReason}
              </div>
            </section>

            {/* 3. QR pairing */}
            <section className="lan-card lan-card--col" aria-labelledby="lan-qr-title">
              <div className="lan-card__header">
                <h2 id="lan-qr-title" className="lan-card__title">
                  QR Pairing
                </h2>
                {countdown > 0 ? (
                  <span className="lan-badge lan-badge--timer">
                    <span className="material-symbols-outlined" aria-hidden="true">
                      timer
                    </span>
                    <span className="lan-mono">Kedaluwarsa dalam {formatCountdown(countdown)}</span>
                  </span>
                ) : qrData ? (
                  <span className="lan-badge lan-badge--danger">Kedaluwarsa</span>
                ) : null}
              </div>
              <div className="lan-card__body">
                <div className="lan-qr-layout">
                  <div className="lan-qr-media">
                    {qrData?.qr_png_base64 ? (
                      <img
                        src={`data:image/png;base64,${qrData.qr_png_base64}`}
                        alt="QR Pairing MikroKas"
                        className="qr-pairing-img"
                      />
                    ) : (
                      <div className="qr-pairing-placeholder">
                        <span className="material-symbols-outlined" aria-hidden="true">
                          qr_code_2
                        </span>
                        <span>
                          {serverRunning
                            ? "Tekan tombol di bawah untuk membuat QR Pairing"
                            : "Nyalakan Server Kasir untuk membuat QR Pairing"}
                        </span>
                      </div>
                    )}
                  </div>
                  <div className="lan-qr-info">
                    <div>
                      <div className="lan-kicker">ALAMAT SERVER UTAMA</div>
                      <div className="lan-qr-address lan-mono">{serverAddress}</div>
                    </div>
                    {qrEndpointList.length > 0 && (
                      <ul className="lan-qr-endpoints">
                        {qrEndpointList.map((endpoint) => (
                          <li key={endpoint.url} className="lan-qr-endpoint">
                            <span className="lan-qr-endpoint__label">{endpoint.label}:</span>
                            <span className="lan-qr-endpoint__url lan-mono">{endpoint.url}</span>
                          </li>
                        ))}
                      </ul>
                    )}
                  </div>
                </div>

                <p className="lan-card__hint">
                  Pindai kode QR ini dari aplikasi MikroKas Android untuk menghubungkan perangkat
                  kasir.
                </p>
                <InfoNote>
                  HP Admin tetap wajib login memakai akun Admin/Supervisor setelah memindai QR.
                </InfoNote>

                {qrRefreshNeeded && qrData && (
                  <div className="lan-remote-alert lan-remote-alert--refresh" role="status">
                    <span>Pengaturan akses berubah. QR masih memakai alamat lama.</span>
                    <button
                      type="button"
                      className="btn-secondary lan-remote-action"
                      onClick={handleGenerateQr}
                      disabled={busy || qrRefreshing || !serverRunning}
                    >
                      <span className="material-symbols-outlined" aria-hidden="true">
                        refresh
                      </span>
                      {qrRefreshing ? "Memperbarui QR..." : "Buat ulang QR"}
                    </button>
                  </div>
                )}

                {qrData?.pairing_token && (
                  <div className="lan-token-block">
                    <label className="input-label" htmlFor="lan-pairing-token">
                      Token Pairing (sekali pakai)
                    </label>
                    {countdown > 0 ? (
                      <>
                        <div className="lan-token-row">
                          <input
                            id="lan-pairing-token"
                            type="text"
                            className="input-field lan-mono"
                            readOnly
                            value={qrData.pairing_token}
                            onFocus={(e) => e.target.select()}
                            aria-label="Token pairing sekali pakai"
                          />
                          <button type="button" className="btn-secondary" onClick={handleCopyToken}>
                            <span className="material-symbols-outlined" aria-hidden="true">
                              content_copy
                            </span>
                            Salin
                          </button>
                        </div>
                        <p className="text-label-md lan-card__hint">
                          Berlaku {formatCountdown(countdown)} lagi. QR baru membatalkan token ini.
                        </p>
                      </>
                    ) : (
                      <p className="text-label-md" style={{ color: "var(--color-text-primary)" }}>
                        Token kedaluwarsa. Buat QR baru.
                      </p>
                    )}
                  </div>
                )}

                <details className="lan-details">
                  <summary>
                    Detail teknis QR
                    <span className="material-symbols-outlined lan-details__chevron" aria-hidden="true">
                      expand_more
                    </span>
                  </summary>
                  <div className="lan-details__body">
                    <InfoNote icon="warning">
                      Membuat QR baru akan membatalkan QR dan token sebelumnya.
                    </InfoNote>

                    {qrData?.candidate_ips?.length > 0 && (
                      <div>
                        <p className="text-label-md lan-card__hint">Alamat jaringan di dalam QR:</p>
                        <ul className="lan-ip-list">
                          {qrData.candidate_ips.map((ip) => (
                            <li key={ip} className="text-body-md lan-mono">
                              {ip}
                            </li>
                          ))}
                        </ul>
                      </div>
                    )}

                    {qrData?.endpoints?.length > 0 && (
                      <div className="lan-remote-endpoints">
                        <p className="text-label-md">Alamat yang tertanam di QR:</p>
                        <ul className="lan-remote-endpoint-list">
                          {qrData.endpoints.map((endpoint) => {
                            const isOnline = endpoint.startsWith("https://");
                            return (
                              <li key={endpoint} className="lan-remote-endpoint">
                                <span
                                  className={`lan-badge ${
                                    isOnline ? "lan-badge--success" : "lan-badge--info"
                                  }`}
                                >
                                  {isOnline ? "Online" : "LAN"}
                                </span>
                                <code>{endpoint}</code>
                              </li>
                            );
                          })}
                        </ul>
                      </div>
                    )}
                  </div>
                </details>
              </div>
              <div className="lan-card__footer">
                <button
                  type="button"
                  className="btn-primary"
                  onClick={handleGenerateQr}
                  disabled={busy || !serverRunning}
                >
                  <span className="material-symbols-outlined" aria-hidden="true">
                    qr_code_2
                  </span>
                  {qrData ? "Perbarui QR Pairing" : "Buat QR Pairing"}
                </button>
                {!serverRunning && (
                  <p className="text-label-md lan-card__hint">
                    Nyalakan Server Kasir lebih dulu untuk membuat QR.
                  </p>
                )}
              </div>
            </section>

            {/* 4. Akses luar jaringan */}
            <section className="lan-card lan-card--full lan-remote-card" aria-labelledby="lan-remote-title">
              <div className="lan-card__header">
                <div>
                  <h2 id="lan-remote-title" className="lan-card__title">
                    Akses Luar Jaringan
                  </h2>
                  <p className="lan-card__hint">
                    Kelola akses jarak jauh melalui Cloudflare Tunnel atau domain kustom.
                  </p>
                </div>
                <span
                  className={`lan-badge lan-badge--${remoteStatus.tone}${
                    remoteStatus.tone === "neutral" ? " lan-remote-badge--neutral" : ""
                  }`}
                >
                  {remoteStatus.label}
                </span>
              </div>
              <div className="lan-card__body">
                <div
                  className="lan-remote-modes"
                  role="radiogroup"
                  aria-label="Mode akses luar jaringan"
                >
                  {REMOTE_ACCESS_MODES.map((option) => (
                    <label
                      key={option.value}
                      className={`lan-remote-mode${remoteMode === option.value ? " is-selected" : ""}`}
                    >
                      <input
                        type="radio"
                        name="lan-remote-mode"
                        value={option.value}
                        className="lan-remote-mode-radio"
                        checked={remoteMode === option.value}
                        onChange={() => setRemoteMode(option.value)}
                        disabled={Boolean(remoteBusy)}
                      />
                      <span className="lan-remote-mode-copy">
                        <strong>{option.label}</strong>
                        <span>{option.description}</span>
                      </span>
                    </label>
                  ))}
                </div>

                {(remoteActionError || tunnel.last_error) && (
                  <div className="lan-remote-alert" role="alert">
                    {remoteActionError && <span>{remoteActionError}</span>}
                    {tunnel.last_error && (
                      <span>
                        <strong>Kegagalan terakhir:</strong> {tunnel.last_error}
                      </span>
                    )}
                  </div>
                )}

                {remoteMode === "named" && (
                  <div className="lan-remote-fields">
                    <div className="lan-remote-field">
                      <label className="input-label" htmlFor="lan-remote-named-url">
                        Alamat HTTPS domain
                      </label>
                      <input
                        id="lan-remote-named-url"
                        type="url"
                        className="input-field lan-remote-input"
                        value={namedUrl}
                        onChange={(e) => setNamedUrl(e.target.value)}
                        placeholder="https://kasir.toko.id"
                        autoComplete="url"
                        aria-describedby="lan-remote-named-help"
                      />
                      <p id="lan-remote-named-help" className="text-label-md lan-remote-field-help">
                        Tulis alamat lengkap tanpa tambahan path. Contoh: https://kasir.toko.id
                      </p>
                    </div>
                    <div className="lan-remote-field">
                      <label className="input-label" htmlFor="lan-remote-token">
                        Token Cloudflare Tunnel
                      </label>
                      <input
                        id="lan-remote-token"
                        type="password"
                        className="input-field lan-remote-input"
                        value={tunnelToken}
                        onChange={(e) => setTunnelToken(e.target.value)}
                        placeholder="Isi token baru hanya bila ingin mengganti"
                        autoComplete="off"
                        aria-describedby="lan-remote-token-help"
                      />
                      <p id="lan-remote-token-help" className="text-label-md lan-remote-field-help">
                        Token disimpan di perangkat ini dan tidak pernah ditampilkan lagi.
                      </p>
                      {tunnel.has_tunnel_token && (
                        <div className="lan-remote-token-status">
                          <span className="lan-badge lan-badge--success">Token tersimpan</span>
                          <button
                            type="button"
                            className="btn-secondary lan-remote-action"
                            onClick={handleClearTunnelToken}
                            disabled={busy || Boolean(remoteBusy)}
                          >
                            Hapus Token
                          </button>
                        </div>
                      )}
                    </div>
                  </div>
                )}

                {remoteMode === "custom" && (
                  <div className="lan-remote-fields">
                    <div className="lan-remote-field">
                      <label className="input-label" htmlFor="lan-remote-custom-url">
                        Alamat online
                      </label>
                      <input
                        id="lan-remote-custom-url"
                        type="url"
                        className="input-field lan-remote-input"
                        value={customUrl}
                        onChange={(e) => setCustomUrl(e.target.value)}
                        placeholder="https://kasir.toko.id"
                        autoComplete="url"
                        aria-describedby="lan-remote-custom-help"
                      />
                      <p id="lan-remote-custom-help" className="text-label-md lan-remote-field-help">
                        Isi alamat yang sudah Anda siapkan. Alamat ini langsung masuk ke QR setelah
                        disimpan dan Server Kasir menyala.
                      </p>
                    </div>
                  </div>
                )}

                <div className="lan-btn-row lan-remote-actions">
                  <button
                    type="button"
                    className="btn-secondary lan-remote-action"
                    onClick={handleSaveRemote}
                    disabled={busy || Boolean(remoteBusy)}
                  >
                    <span className="material-symbols-outlined" aria-hidden="true">
                      save
                    </span>
                    {remoteBusy === "save" ? "Menyimpan..." : "Simpan Pengaturan"}
                  </button>

                  {(remoteMode === "quick" || remoteMode === "named") && (
                    <>
                      {!tunnel.installed ? (
                        <button
                          type="button"
                          className="btn-secondary lan-remote-action"
                          onClick={handleInstallTunnel}
                          disabled={busy || Boolean(remoteBusy)}
                        >
                          <span className="material-symbols-outlined" aria-hidden="true">
                            download
                          </span>
                          {remoteBusy === "install"
                            ? "Memasang Cloudflare Tunnel..."
                            : "Pasang Cloudflare Tunnel"}
                        </button>
                      ) : (
                        <button
                          type="button"
                          className="lan-installed-state"
                          disabled
                          aria-disabled="true"
                        >
                          <span className="material-symbols-outlined" aria-hidden="true">
                            check_circle
                          </span>
                          Sudah Terpasang
                        </button>
                      )}

                      {tunnel.status === "running" || tunnel.status === "starting" ? (
                        <button
                          type="button"
                          className="btn-secondary lan-remote-action"
                          onClick={handleStopTunnel}
                          disabled={busy || Boolean(remoteBusy)}
                        >
                          <span className="material-symbols-outlined" aria-hidden="true">
                            stop_circle
                          </span>
                          {remoteBusy === "stop" ? "Menghentikan..." : "Hentikan Tunnel"}
                        </button>
                      ) : (
                        <button
                          type="button"
                          className="btn-primary lan-remote-action"
                          onClick={handleStartTunnel}
                          disabled={
                            busy || Boolean(remoteBusy) || !serverRunning || !tunnel.installed
                          }
                          title={
                            !serverRunning ? "Nyalakan Server Kasir terlebih dahulu" : undefined
                          }
                          aria-describedby={
                            !serverRunning ? "lan-remote-server-required" : undefined
                          }
                        >
                          <span className="material-symbols-outlined" aria-hidden="true">
                            play_circle
                          </span>
                          {remoteBusy === "start" ? "Mengaktifkan..." : "Mulai Tunnel"}
                        </button>
                      )}
                    </>
                  )}
                </div>

                {(remoteMode === "quick" || remoteMode === "named") && !serverRunning && (
                  <p id="lan-remote-server-required" className="text-label-md lan-remote-field-help">
                    Nyalakan Server Kasir lebih dulu agar tunnel bisa aktif.
                  </p>
                )}

                <div className="lan-remote-summary">
                  <div className="lan-summary-box">
                    <span className="lan-summary-box__label">URL Publik Aktif</span>
                    {activeRemoteUrl ? (
                      <div className="lan-remote-url-box lan-remote-url-box--inline">
                        <div className="lan-remote-url-copy">
                          <code className="lan-mono">{activeRemoteUrl}</code>
                        </div>
                        <button
                          type="button"
                          className="btn-secondary lan-remote-action"
                          onClick={handleCopyRemoteUrl}
                          aria-label="Salin alamat online"
                        >
                          <span className="material-symbols-outlined" aria-hidden="true">
                            content_copy
                          </span>
                          Salin
                        </button>
                      </div>
                    ) : (
                      <p className="lan-card__hint">Belum ada alamat publik yang aktif.</p>
                    )}
                  </div>
                  <div className="lan-summary-box">
                    <span className="lan-summary-box__label">Pesan Error Terakhir</span>
                    {tunnel.last_error ? (
                      <p className="lan-summary-box__error">{tunnel.last_error}</p>
                    ) : (
                      <p className="lan-summary-box__ok">
                        <span className="material-symbols-outlined" aria-hidden="true">
                          check_circle
                        </span>
                        <span>Tidak ada error. Koneksi tunnel stabil.</span>
                      </p>
                    )}
                  </div>
                </div>

                <details className="lan-details">
                  <summary>
                    Pelajari lebih lanjut
                    <span className="material-symbols-outlined lan-details__chevron" aria-hidden="true">
                      expand_more
                    </span>
                  </summary>
                  <div className="lan-details__body">
                    <p className="text-body-md">
                      Quick Tunnel memakai alamat gratis yang berganti setiap kali tunnel dimulai
                      ulang. Buat ulang QR Pairing setelah menyalakan ulang agar HP memakai alamat
                      terbaru. Bila semua perangkat berada di WiFi yang sama, mode Hanya LAN sudah
                      cukup.
                    </p>
                  </div>
                </details>
              </div>
            </section>

            {/* 5. Perangkat terhubung */}
            <section className="lan-card lan-card--full" aria-labelledby="lan-devices-title">
              <div className="lan-card__header">
                <div>
                  <h2 id="lan-devices-title" className="lan-card__title">
                    Perangkat Terhubung
                  </h2>
                  <p className="lan-card__hint">
                    Daftar perangkat kasir dan dapur yang terhubung ke Server Kasir ini.
                  </p>
                </div>
                <button type="button" className="btn-secondary" onClick={loadAll} disabled={busy}>
                  <span className="material-symbols-outlined" aria-hidden="true">
                    refresh
                  </span>
                  Muat ulang
                </button>
              </div>
              <div className="lan-card__body">
                <div className="sales-table-wrap">
                  <table className="sales-table">
                    <thead>
                      <tr>
                        <th>Nama Perangkat</th>
                        <th>Tipe</th>
                        <th>Alamat Terakhir</th>
                        <th>Status</th>
                        <th>Aktif Terakhir</th>
                        <th style={{ textAlign: "right" }}>Aksi</th>
                      </tr>
                    </thead>
                    <tbody>
                      {devices.length === 0 ? (
                        <tr>
                          <td
                            colSpan={6}
                            style={{ textAlign: "center", color: "var(--color-text-secondary)" }}
                          >
                            Belum ada perangkat. Pindai QR Pairing dari HP kasir untuk menambah
                            perangkat.
                          </td>
                        </tr>
                      ) : (
                        devices.map((d) => (
                          <tr key={d.device_id}>
                            <td data-label="Nama Perangkat">
                              <strong>{d.device_name}</strong>
                            </td>
                            <td data-label="Tipe">{d.device_type}</td>
                            <td data-label="Alamat Terakhir" className="lan-mono">
                              {d.last_ip || "-"}
                            </td>
                            <td data-label="Status">
                              {d.connected ? (
                                <span className="lan-badge lan-badge--success">Terhubung</span>
                              ) : (
                                <span className="lan-badge lan-badge--info">Terdaftar</span>
                              )}
                            </td>
                            <td data-label="Aktif Terakhir">{d.last_seen_at || "-"}</td>
                            <td data-label="Aksi" style={{ textAlign: "right" }}>
                              <button
                                type="button"
                                className="btn-secondary lan-btn-danger lan-btn-sm"
                                onClick={() => handleRevoke(d.device_id)}
                                disabled={busy}
                              >
                                Cabut Akses
                              </button>
                            </td>
                          </tr>
                        ))
                      )}
                    </tbody>
                  </table>
                </div>
                <p className="lan-card__hint">
                  Perangkat baru akan muncul otomatis di sini setelah memindai QR Pairing.
                </p>
                {busy && busyReason}
              </div>
            </section>

            {/* 6. Diagnostik & bantuan */}
            <section className="lan-card lan-card--full" aria-labelledby="lan-diag-title">
              <div className="lan-card__header">
                <div>
                  <h2 id="lan-diag-title" className="lan-card__title">
                    Diagnostik &amp; Bantuan
                  </h2>
                  <p className="lan-card__hint">
                    Periksa antarmuka jaringan, status firewall, dan panduan cepat pemecahan
                    masalah.
                  </p>
                </div>
                <button type="button" className="btn-secondary" onClick={loadAll} disabled={busy}>
                  <span className="material-symbols-outlined" aria-hidden="true">
                    refresh
                  </span>
                  Muat ulang
                </button>
              </div>
              <div className="lan-card__body">
                {isServerMode && status?.last_lan_error && (
                  <div className="lan-alert lan-alert--error" role="alert">
                    <strong>Kegagalan server terakhir:</strong> {status.last_lan_error}
                  </div>
                )}
                {stepError && (
                  <div className="lan-alert lan-alert--error" role="alert">
                    {stepError}
                  </div>
                )}
                {identityResetNotice && (
                  <InfoNote icon="warning">
                    Identitas server sudah diperbarui. QR dan token lama tidak berlaku lagi — buat QR
                    Pairing baru.
                  </InfoNote>
                )}

                <div className="lan-diag-grid">
                  <div className="lan-diag-panel">
                    <h3 className="lan-subsection-title">Antarmuka Jaringan &amp; Koneksi Masuk</h3>
                    <div className="lan-diag-list">
                      {statusInterfaces.length === 0 ? (
                        <p className="lan-card__hint">Belum ada antarmuka jaringan terdeteksi.</p>
                      ) : (
                        statusInterfaces.map((iface) => (
                          <div key={`${iface.name}-${iface.ip}`} className="lan-diag-row">
                            <span className="lan-diag-row__label">
                              {iface.name} (
                              <strong className="lan-mono">{iface.ip}</strong>)
                            </span>
                            <span
                              className={`lan-diag-row__value${
                                iface.is_primary ? " is-ok" : ""
                              }`}
                            >
                              {iface.is_primary
                                ? "Terhubung"
                                : iface.is_virtual
                                  ? "Jaringan virtual"
                                  : "Tersedia"}
                            </span>
                          </div>
                        ))
                      )}
                      {tailscaleIp &&
                        !statusInterfaces.some((iface) => iface.ip === tailscaleIp) && (
                          <div className="lan-diag-row">
                            <span className="lan-diag-row__label">
                              Tailscale (<strong className="lan-mono">{tailscaleIp}</strong>)
                            </span>
                            <span className="lan-diag-row__value is-ok">Aktif</span>
                          </div>
                        )}
                      <div className="lan-diag-row">
                        <span className="lan-diag-row__label">Percobaan koneksi masuk</span>
                        <strong className="lan-mono">
                          {status?.inbound_attempts?.attempts_since_qr_generated ?? 0}
                        </strong>
                      </div>
                      <div className="lan-diag-row">
                        <span className="lan-diag-row__label">
                          Alamat berbeda yang mencoba masuk
                        </span>
                        <strong className="lan-mono">
                          {status?.inbound_attempts?.distinct_ips_since_qr ?? 0}
                        </strong>
                      </div>
                      <div className="lan-diag-row">
                        <span className="lan-diag-row__label">Perangkat sedang terhubung</span>
                        <strong className="lan-mono">{status?.connected_ws_clients ?? 0}</strong>
                      </div>
                    </div>

                    {qrData && (status?.inbound_attempts?.distinct_ips_since_qr ?? 0) === 0 && (
                      <InfoNote icon="wifi_off">
                        Belum ada perangkat yang mencapai komputer ini sejak QR dibuat. Jika HP sudah
                        dipindai, lihat panduan cepat di bawah.
                      </InfoNote>
                    )}

                    <details className="lan-details">
                      <summary>
                        Riwayat dan uji koneksi
                        <span className="material-symbols-outlined lan-details__chevron" aria-hidden="true">
                          expand_more
                        </span>
                      </summary>
                      <div className="lan-details__body">
                        {status?.inbound_attempts?.recent?.length > 0 ? (
                          <div>
                            <p className="text-label-md lan-card__hint">
                              Percobaan masuk terakhir:
                            </p>
                            <div className="sales-table-wrap">
                              <table className="sales-table">
                                <thead>
                                  <tr>
                                    <th>Alamat</th>
                                    <th>Halaman</th>
                                    <th>Waktu</th>
                                  </tr>
                                </thead>
                                <tbody>
                                  {status.inbound_attempts.recent.map((hit, idx) => (
                                    <tr key={`${hit.ip}-${hit.at}-${idx}`}>
                                      <td data-label="Alamat">{hit.ip}</td>
                                      <td data-label="Halaman">{hit.endpoint}</td>
                                      <td data-label="Waktu">{hit.at}</td>
                                    </tr>
                                  ))}
                                </tbody>
                              </table>
                            </div>
                          </div>
                        ) : (
                          <p className="text-label-md lan-card__hint">
                            Belum ada percobaan koneksi yang tercatat.
                          </p>
                        )}

                        {qrData?.health_url && (
                          <div>
                            <p className="text-label-md lan-card__hint">
                              Uji dari HP: pindai QR ini atau buka alamatnya.
                            </p>
                            <div className="lan-health-row">
                              <HealthQr url={qrData.health_url} />
                              <div className="lan-health-copy">
                                <code>{qrData.health_url}</code>
                                <button
                                  type="button"
                                  className="btn-secondary"
                                  onClick={handleCopyHealthUrl}
                                >
                                  <span className="material-symbols-outlined" aria-hidden="true">
                                    content_copy
                                  </span>
                                  Salin alamat uji
                                </button>
                              </div>
                            </div>
                          </div>
                        )}

                        <div className="lan-btn-row">
                          <button
                            type="button"
                            className="btn-secondary"
                            onClick={() => setConfirmReset(true)}
                            disabled={busy}
                          >
                            <span className="material-symbols-outlined" aria-hidden="true">
                              fingerprint
                            </span>
                            Reset Identitas Server
                          </button>
                        </div>
                        <p className="text-label-md lan-card__hint">
                          Reset identitas hanya perlu bila data dipulihkan ke server kedua.
                        </p>
                        {busy && busyReason}
                      </div>
                    </details>
                  </div>

                  <div className="lan-diag-panel">
                    <div className="lan-diag-panel__header">
                      <h3 className="lan-subsection-title">Windows Firewall</h3>
                      {firewallFix?.supported === false ? (
                        <p className="lan-firewall-status" role="status">
                          <span className="material-symbols-outlined" aria-hidden="true">
                            info
                          </span>
                          Perbaikan otomatis hanya tersedia di Windows.
                        </p>
                      ) : (
                        <button
                          type="button"
                          className={
                            firewallFix?.rule_exists ? "lan-installed-state" : "btn-primary lan-btn-sm"
                          }
                          onClick={handleFixFirewall}
                          disabled={firewallBusy || Boolean(firewallFix?.rule_exists)}
                          aria-disabled={firewallBusy || Boolean(firewallFix?.rule_exists)}
                        >
                          <span className="material-symbols-outlined" aria-hidden="true">
                            {firewallFix?.rule_exists ? "check_circle" : "security"}
                          </span>
                          {firewallBusy
                            ? "Menunggu izin administrator…"
                            : firewallFix?.rule_exists
                              ? "Jaringan Siap"
                              : "Perbaiki Firewall"}
                        </button>
                      )}
                    </div>

                    <p className="lan-card__hint">
                      Jika HP kasir gagal terhubung, jalankan perintah berikut di Command Prompt
                      (Administrator) atau gunakan tombol perbaikan otomatis di atas.
                    </p>

                    {firewallFix?.message && firewallFix.supported !== false && (
                      <p
                        className={`lan-firewall-status lan-firewall-status--${
                          firewallFix.rule_exists || firewallFix.applied ? "success" : "warning"
                        }`}
                        role="status"
                      >
                        <span className="material-symbols-outlined" aria-hidden="true">
                          {firewallFix.rule_exists || firewallFix.applied ? "check_circle" : "info"}
                        </span>
                        {firewallFix.message}
                      </p>
                    )}

                    {firewallBusy && (
                      <p className="text-label-md lan-card__hint">
                        Setujui permintaan izin dari Windows untuk melanjutkan.
                      </p>
                    )}

                    <pre className="lan-code-block">
                      <code>{netshCommand}</code>
                    </pre>
                    <div className="lan-btn-row">
                      <button type="button" className="btn-secondary" onClick={handleCopyNetsh}>
                        <span className="material-symbols-outlined" aria-hidden="true">
                          content_copy
                        </span>
                        Salin Perintah
                      </button>
                    </div>
                  </div>
                </div>

                <div className="lan-help-grid">
                  <div className="lan-help-card">
                    <h3 className="lan-help-card__title">
                      <span className="material-symbols-outlined" aria-hidden="true">
                        terminal
                      </span>
                      <span>Linux / macOS</span>
                    </h3>
                    <p className="lan-card__hint">
                      Pastikan port <strong className="lan-mono">{activePort}</strong> dibuka pada
                      UFW (<code>sudo ufw allow from 192.168.0.0/16 to any port {activePort} proto tcp</code>)
                      atau izinkan aplikasi di System Settings &gt; Firewall.
                    </p>
                  </div>
                  <div className="lan-help-card">
                    <h3 className="lan-help-card__title">
                      <span className="material-symbols-outlined" aria-hidden="true">
                        router
                      </span>
                      <span>Router WiFi</span>
                    </h3>
                    <p className="lan-card__hint">
                      Matikan fitur AP Isolation, Client Isolation, atau Guest Network di router.
                      Fitur itu membuat HP dan komputer tidak bisa saling melihat meski satu WiFi.
                    </p>
                  </div>
                  <div className="lan-help-card">
                    <h3 className="lan-help-card__title">
                      <span className="material-symbols-outlined" aria-hidden="true">
                        fact_check
                      </span>
                      <span>Cek Cepat</span>
                    </h3>
                    <p className="lan-card__hint">
                      Sambungkan HP dan komputer ke WiFi yang sama atau jaringan Tailscale yang
                      sama, lalu pastikan HP membuka alamat server yang tertulis di kartu Server
                      Kasir.
                    </p>
                  </div>
                </div>
              </div>
            </section>
          </>
        ) : config?.mode === "client_pc" ? (
          <section className="lan-card lan-card--full" aria-labelledby="lan-client-title">
            <div className="lan-card__header">
              <div>
                <h2 id="lan-client-title" className="lan-card__title">
                  Mode Client
                </h2>
                <p className="lan-card__hint">
                  Konfigurasi alamat Server Kasir tujuan apabila komputer ini digunakan sebagai
                  Client PC.
                </p>
              </div>
            </div>
            <div className="lan-card__body">
              <div className="lan-client-fields">
                <label className="lan-field">
                  <span className="lan-field__label">IP Server</span>
                  <input
                    type="text"
                    className="input-field lan-mono"
                    value={config?.server_ip || ""}
                    placeholder="Belum diatur"
                    readOnly
                  />
                </label>
                <label className="lan-field lan-field--narrow">
                  <span className="lan-field__label">Port</span>
                  <input
                    type="text"
                    className="input-field lan-mono"
                    value={config?.server_port || 8080}
                    readOnly
                  />
                </label>
                <button
                  type="button"
                  className="btn-secondary lan-client-fields__action"
                  onClick={() => setShowClientConfig(true)}
                >
                  <span className="material-symbols-outlined" aria-hidden="true">
                    sync
                  </span>
                  Perbarui Alamat Server
                </button>
              </div>
              <div className="lan-client-queue">
                <span className="material-symbols-outlined" aria-hidden="true">
                  cloud_done
                </span>
                <span>
                  Antrean Offline:{" "}
                  <strong className="lan-mono">{clientQueuePending} transaksi</strong> menunggu
                  sinkronisasi
                </span>
              </div>
              <InfoNote>
                Komputer ini menjadi kasir tambahan. Kelola koneksi ke Server Kasir lewat layar
                Login/Pairing atau status bar.
              </InfoNote>
            </div>
          </section>
        ) : (
          <ServerOffCard
            port={Number(serverPort) || 8080}
            busy={busy}
            onActivate={() => setConfirmActivate(true)}
          />
        )}
      </div>

      {confirmActivate && (
        <div className="modal-overlay" onClick={() => !busy && setConfirmActivate(false)}>
          <div
            ref={activateDialogRef}
            className="modal-content"
            role="dialog"
            aria-modal="true"
            aria-labelledby="lan-activate-modal-title"
            tabIndex={-1}
            onClick={(e) => e.stopPropagation()}
          >
            <div className="sales-modal__header">
              <h2 id="lan-activate-modal-title" className="text-headline-md">
                Aktifkan Mode Server?
              </h2>
              <button
                type="button"
                className="btn-icon"
                aria-label="Tutup"
                onClick={() => !busy && setConfirmActivate(false)}
              >
                <span className="material-symbols-outlined">close</span>
              </button>
            </div>
            <div className="lan-modal-form">
              <p className="text-body-md">
                Mengaktifkan Mode Server akan membuka port TCP{" "}
                <strong>{Number(serverPort) || 8080}</strong> pada jaringan lokal (LAN) di perangkat
                ini. HP Android atau PC kasir lain yang berada di Wi-Fi/LAN yang sama dapat memindai QR
                untuk terhubung.
              </p>
              <p className="text-body-md">
                Pastikan jaringan Wi-Fi toko tepercaya. Jangan aktifkan pada jaringan publik.
              </p>
              <InfoNote>
                Setelah aktif, server langsung menyala dan QR Pairing baru dibuat. QR/token lama
                otomatis tidak berlaku.
              </InfoNote>
              <div className="lan-modal-actions">
                <button
                  type="button"
                  className="btn-secondary"
                  onClick={() => setConfirmActivate(false)}
                  disabled={busy}
                >
                  Batal
                </button>
                <button
                  type="button"
                  className="btn-primary"
                  onClick={handleActivateServer}
                  disabled={busy}
                >
                  <span className="material-symbols-outlined">check_circle</span>
                  {busy ? "Memproses…" : "Ya, Aktifkan Sekarang"}
                </button>
              </div>
            </div>
          </div>
        </div>
      )}

      {confirmReset && (
        <div className="modal-overlay" onClick={() => !busy && setConfirmReset(false)}>
          <div
            ref={resetDialogRef}
            className="modal-content"
            role="dialog"
            aria-modal="true"
            aria-labelledby="lan-reset-id-modal-title"
            tabIndex={-1}
            onClick={(e) => e.stopPropagation()}
          >
            <div className="sales-modal__header">
              <h2 id="lan-reset-id-modal-title" className="text-headline-md">
                Reset Identitas Server?
              </h2>
              <button
                type="button"
                className="btn-icon"
                aria-label="Tutup"
                onClick={() => !busy && setConfirmReset(false)}
              >
                <span className="material-symbols-outlined">close</span>
              </button>
            </div>
            <div className="lan-modal-form">
              <p className="text-body-md">
                Identitas server (<code>server_instance_id</code>) akan diganti dengan yang baru.
                Gunakan hanya jika backup dipulihkan ke Server kedua. Semua QR dan token lama harus
                dibuat ulang.
              </p>
              <div className="lan-modal-actions">
                <button
                  type="button"
                  className="btn-secondary"
                  onClick={() => setConfirmReset(false)}
                  disabled={busy}
                >
                  Batal
                </button>
                <button
                  type="button"
                  className="btn-primary"
                  onClick={handleResetIdentity}
                  disabled={busy}
                >
                  {busy ? "Memproses…" : "Ya, Reset Identitas"}
                </button>
              </div>
            </div>
          </div>
        </div>
      )}

      {showClientConfig && config?.mode === "client_pc" && (
        <ServerConfigModal
          initialIp={config.server_ip || ""}
          initialPort={config.server_port || 8080}
          targetMode="client_pc"
          isUpdateMode
          allowClose
          onClose={() => setShowClientConfig(false)}
          onConnected={() => {
            setShowClientConfig(false);
            window.dispatchEvent(new Event("runtime-config-changed"));
            loadAll();
          }}
          onResetStandalone={() => {
            setShowClientConfig(false);
            window.dispatchEvent(new Event("runtime-config-changed"));
            loadAll();
          }}
        />
      )}
    </PageShell>
  );
}
