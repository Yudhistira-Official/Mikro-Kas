import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { BrowserQRCodeSvgWriter } from "@zxing/browser";
import { invoke } from "../utils/ipc";
import { useToast } from "../hooks/useToast";
import { PageShell, InfoNote } from "../components/PageKit";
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
 * - String label, contoh `Wi-Fi — 192.168.1.12 (Direkomendasikan)` atau
 *   `vEthernet — 172.24.0.1 (Adapter Virtual)`.
 */
function formatInterfaceLabel(iface) {
  const base = `${iface.name} — ${iface.ip}`;
  if (iface.is_virtual) {
    return iface.is_primary
      ? `${base} (Adapter Virtual — cadangan utama)`
      : `${base} (Adapter Virtual)`;
  }
  if (iface.is_primary) {
    return `${base} (Direkomendasikan)`;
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
const REMOTE_ACCESS_MODES = [
  {
    value: "off",
    label: "Hanya LAN",
    description: "Lokal WiFi saja, tanpa akses dari luar jaringan.",
    icon: "lan",
  },
  {
    value: "quick",
    label: "Cloudflare Quick Tunnel",
    description: "Gratis, 1-klik, tanpa akun, HTTPS otomatis (*.trycloudflare.com).",
    icon: "bolt",
  },
  {
    value: "named",
    label: "Cloudflare Named Tunnel",
    description: "Domain tetap memakai token Cloudflare Tunnel.",
    icon: "public",
  },
  {
    value: "custom",
    label: "URL / Domain Kustom",
    description: "Reverse proxy atau port forwarding yang sudah dikonfigurasi.",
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
  if (tunnelStatus === "error") return { label: "Error", tone: "danger" };
  return { label: "Nonaktif", tone: "neutral" };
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
  const tunnel = status?.tunnel || DEFAULT_TUNNEL;
  const remoteStatus = getRemoteStatusView(tunnel.status);
  const activeRemoteUrl =
    tunnel.mode === "custom" ? tunnel.remote_url || tunnel.public_url : tunnel.public_url;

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
      title="Jaringan &amp; Perangkat LAN"
      description="Atur mode runtime aplikasi, aktifkan Server LAN, buat QR Pairing untuk HP/PC client, dan pantau koneksi masuk."
      loading={loading}
    >
      <div className="lan-stack">
        <section className="lan-card">
          <div className="lan-card__header">
            <h2 className="lan-card__title">Mode Runtime Terminal</h2>
            <span className="lan-badge lan-badge--info">Aktif: {config?.mode || "standalone"}</span>
          </div>
          <div className="lan-mode-grid">
            {platformModes.map((m) => (
              <button
                key={m.value}
                type="button"
                className={`lan-mode-option${selectedMode === m.value ? " is-selected" : ""}`}
                aria-pressed={selectedMode === m.value}
                onClick={() => setSelectedMode(m.value)}
              >
                <span className="material-symbols-outlined">{m.icon}</span>
                <strong>{m.label}</strong>
                <span>{m.shortDesc}</span>
              </button>
            ))}
          </div>
          <InfoNote>{platformModes.find((m) => m.value === selectedMode)?.detailDesc}</InfoNote>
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
          {busy && busyReason}
        </section>

        {isServerMode ? (
          <div className="lan-server-grid">
            <section className="lan-card">
              <div className="lan-card__header">
                <h2 className="lan-card__title">Status Server LAN</h2>
                <span className={`lan-badge ${serverRunning ? "lan-badge--success" : "lan-badge--danger"}`}>
                  {serverRunning ? "Aktif" : "Berhenti"}
                </span>
              </div>
              <div className="lan-card__body">
                {status?.interfaces?.length ? (
                  <label className="input-label">
                    Adapter &amp; Alamat IPv4 LAN
                    <select
                      className="input-field"
                      value={selectedIp}
                      onChange={(e) => setSelectedIp(e.target.value)}
                    >
                      {status.interfaces.map((iface) => (
                        <option key={`${iface.name}-${iface.ip}`} value={iface.ip}>
                          {formatInterfaceLabel(iface)}
                        </option>
                      ))}
                    </select>
                  </label>
                ) : (
                  <InfoNote icon="lan">Tidak ada adapter IPv4 LAN yang terdeteksi.</InfoNote>
                )}

                <label className="input-label">
                  IP Privat Kustom (opsional)
                  <input
                    type="text"
                    className="input-field"
                    value={customIp}
                    onChange={(e) => setCustomIp(e.target.value)}
                    placeholder="Contoh: 192.168.1.10"
                    inputMode="decimal"
                  />
                </label>
                <p className="text-label-md" style={{ color: "var(--color-text-secondary)" }}>
                  Isi hanya jika IP server tidak muncul pada daftar adapter. Kosongkan untuk memakai
                  pilihan adapter di atas.
                </p>

                <div className="lan-kv-row">
                  <span>Port Layanan</span>
                  <strong>{activePort}</strong>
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
                    className={serverRunning ? "btn-secondary" : "btn-primary"}
                    onClick={handleToggleServer}
                    disabled={busy}
                  >
                    <span className="material-symbols-outlined">
                      {serverRunning ? "stop_circle" : "play_circle"}
                    </span>
                    {serverRunning ? "Hentikan Server" : "Mulai Server"}
                  </button>
                </div>
                {busy && busyReason}
              </div>
            </section>

            <section className="lan-card lan-card--full lan-remote-card">
              <div className="lan-card__header">
                <h2 className="lan-card__title">Akses Luar Jaringan (Online / HTTPS)</h2>
                <span
                  className={`lan-badge lan-badge--${remoteStatus.tone}${
                    remoteStatus.tone === "neutral" ? " lan-remote-badge--neutral" : ""
                  }`}
                >
                  {remoteStatus.label}
                </span>
              </div>
              <div className="lan-card__body">
                <p className="text-body-md">
                  Hubungkan HP kasir dari luar WiFi toko lewat HTTPS. Mode Hanya LAN tetap disarankan
                  bila semua perangkat berada di jaringan yang sama.
                </p>

                <div className="lan-remote-modes" role="radiogroup" aria-label="Mode akses luar jaringan">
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
                      <span className="material-symbols-outlined" aria-hidden="true">
                        {option.icon}
                      </span>
                      <span className="lan-remote-mode-copy">
                        <strong>{option.label}</strong>
                        <span>{option.description}</span>
                      </span>
                    </label>
                  ))}
                </div>

                {remoteMode === "quick" && (
                  <InfoNote icon="info">
                    URL Quick Tunnel (trycloudflare.com) berubah setiap Server/Tunnel dimulai ulang.
                    Buat ulang QR Pairing setelah restart agar HP memakai URL terbaru.
                  </InfoNote>
                )}

                {(remoteActionError || tunnel.last_error) && (
                  <div className="lan-remote-alert" role="alert">
                    {remoteActionError && <span>{remoteActionError}</span>}
                    {tunnel.last_error && (
                      <span>
                        <strong>Gagal tunnel terakhir:</strong> {tunnel.last_error}
                      </span>
                    )}
                  </div>
                )}

                {remoteMode === "named" && (
                  <div className="lan-remote-fields">
                    <div className="lan-remote-field">
                      <label className="input-label" htmlFor="lan-remote-named-url">
                        URL HTTPS Domain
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
                        Gunakan origin HTTPS tanpa path atau query. Contoh: https://kasir.toko.id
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
                        URL Eksternal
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
                        Isi URL reverse proxy/port forwarding. URL langsung masuk QR setelah disimpan
                        dan Server LAN berjalan.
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
                    <span className="material-symbols-outlined" aria-hidden="true">save</span>
                    {remoteBusy === "save" ? "Menyimpan..." : "Simpan Pengaturan"}
                  </button>

                  {(remoteMode === "quick" || remoteMode === "named") &&
                    (!tunnel.installed ? (
                      <button
                        type="button"
                        className="btn-primary lan-remote-action"
                        onClick={handleInstallTunnel}
                        disabled={busy || Boolean(remoteBusy)}
                      >
                        <span className="material-symbols-outlined" aria-hidden="true">download</span>
                        {remoteBusy === "install" ? "Mengunduh cloudflared..." : "Pasang Cloudflare Tunnel"}
                      </button>
                    ) : tunnel.status === "running" || tunnel.status === "starting" ? (
                      <button
                        type="button"
                        className="btn-secondary lan-remote-action"
                        onClick={handleStopTunnel}
                        disabled={busy || Boolean(remoteBusy)}
                      >
                        <span className="material-symbols-outlined" aria-hidden="true">stop_circle</span>
                        {remoteBusy === "stop" ? "Menghentikan Tunnel..." : "Hentikan Tunnel"}
                      </button>
                    ) : (
                      <button
                        type="button"
                        className="btn-primary lan-remote-action"
                        onClick={handleStartTunnel}
                        disabled={busy || Boolean(remoteBusy) || !serverRunning}
                        title={!serverRunning ? "Nyalakan Server LAN terlebih dahulu" : undefined}
                        aria-describedby={!serverRunning ? "lan-remote-server-required" : undefined}
                      >
                        <span className="material-symbols-outlined" aria-hidden="true">play_circle</span>
                        {remoteBusy === "start" ? "Mengaktifkan Tunnel..." : "Aktifkan Tunnel"}
                      </button>
                    ))}
                </div>

                {(remoteMode === "quick" || remoteMode === "named") && !serverRunning && (
                  <p id="lan-remote-server-required" className="text-label-md lan-remote-field-help">
                    Tombol Aktifkan Tunnel nonaktif karena Server LAN belum berjalan.
                  </p>
                )}

                {activeRemoteUrl && (
                  <div className="lan-remote-url-box">
                    <div className="lan-remote-url-copy">
                      <span className="text-label-md">URL HTTPS aktif di QR Pairing</span>
                      <code>{activeRemoteUrl}</code>
                    </div>
                    <button
                      type="button"
                      className="btn-secondary lan-remote-action"
                      onClick={handleCopyRemoteUrl}
                      aria-label="Salin URL HTTPS aktif"
                    >
                      <span className="material-symbols-outlined" aria-hidden="true">content_copy</span>
                      Salin URL
                    </button>
                  </div>
                )}
              </div>
            </section>

            {!serverRunning && (
              <section className="lan-card">
                <div className="lan-card__header">
                  <h2 className="lan-card__title">Aktifkan Mode Server &amp; Buat QR</h2>
                  <span className="lan-badge lan-badge--warning">Server belum aktif</span>
                </div>
                <p className="text-body-md">
                  Server LAN sedang berhenti. Aktifkan untuk membuka port TCP{" "}
                  <strong>{Number(serverPort) || 8080}</strong> di jaringan lokal (LAN/Wi-Fi) agar HP
                  Android atau PC kasir lain di jaringan yang sama bisa terhubung.
                </p>
                <div className="lan-btn-row">
                  <button
                    type="button"
                    className="btn-primary"
                    onClick={() => setConfirmActivate(true)}
                    disabled={busy}
                  >
                    <span className="material-symbols-outlined">power_settings_new</span>
                    Aktifkan Mode Server &amp; Buat QR
                  </button>
                </div>
                {busy && busyReason}
              </section>
            )}

            <section className="lan-card">
              <div className="lan-card__header">
                <h2 className="lan-card__title">Hubungkan HP sebagai Client Mobile</h2>
                {countdown > 0 ? (
                  <span
                    className="lan-badge"
                    style={{
                      color: "var(--color-text-primary)",
                      background: "var(--color-surface-container)",
                      border: "1px solid var(--color-surface-border)",
                      fontWeight: 700,
                    }}
                  >
                    {formatCountdown(countdown)}
                  </span>
                ) : qrData ? (
                  <span className="lan-badge lan-badge--danger">QR Kedaluwarsa — buat ulang</span>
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
                    <span>
                      {serverRunning
                        ? "Tekan tombol di bawah untuk membuat QR Pairing"
                        : "Aktifkan Server LAN untuk membuat QR Pairing"}
                    </span>
                  </div>
                )}

                <InfoNote>HP Admin tetap wajib login memakai akun Admin/Supervisor setelah memindai QR.</InfoNote>

                {qrRefreshNeeded && qrData && (
                  <div className="lan-remote-alert lan-remote-alert--refresh" role="status">
                    <span>Konfigurasi akses berubah. QR masih memakai endpoint lama.</span>
                    <button
                      type="button"
                      className="btn-secondary lan-remote-action"
                      onClick={handleGenerateQr}
                      disabled={busy || qrRefreshing || !serverRunning}
                    >
                      <span className="material-symbols-outlined" aria-hidden="true">refresh</span>
                      {qrRefreshing ? "Memperbarui QR..." : "Buat ulang QR"}
                    </button>
                  </div>
                )}

                {qrData?.candidate_ips?.length > 0 && (
                  <div style={{ textAlign: "left", width: "100%" }}>
                    <p className="text-label-md" style={{ color: "var(--color-text-secondary)" }}>
                      Kandidat IP di dalam QR (adapter fisik lebih dulu):
                    </p>
                    <ul style={{ margin: 0, paddingLeft: 18 }}>
                      {qrData.candidate_ips.map((ip) => (
                        <li key={ip} className="text-body-md">
                          {ip}
                        </li>
                      ))}
                    </ul>
                  </div>
                )}

                {qrData?.endpoints?.length > 0 && (
                  <div className="lan-remote-endpoints">
                    <p className="text-label-md">Endpoint yang tertanam di QR:</p>
                    <ul className="lan-remote-endpoint-list">
                      {qrData.endpoints.map((endpoint) => {
                        const isOnline = endpoint.startsWith("https://");
                        return (
                          <li key={endpoint} className="lan-remote-endpoint">
                            <span
                              className={`lan-badge ${isOnline ? "lan-badge--success" : "lan-badge--info"}`}
                            >
                              {isOnline ? "Online (HTTPS)" : "LAN"}
                            </span>
                            <code>{endpoint}</code>
                          </li>
                        );
                      })}
                    </ul>
                  </div>
                )}

                {qrData?.pairing_token && (
                  <div style={{ textAlign: "left", width: "100%" }}>
                    <p className="text-label-md" style={{ color: "var(--color-text-secondary)" }}>
                      Token Pairing (sekali pakai)
                    </p>
                    {countdown > 0 ? (
                      <>
                        <div style={{ display: "flex", gap: 8, alignItems: "center", flexWrap: "wrap" }}>
                          <input
                            type="text"
                            className="input-field"
                            readOnly
                            value={qrData.pairing_token}
                            onFocus={(e) => e.target.select()}
                            aria-label="Token pairing sekali pakai"
                            style={{ flex: "1 1 220px" }}
                          />
                          <button type="button" className="btn-secondary" onClick={handleCopyToken}>
                            <span className="material-symbols-outlined">content_copy</span>
                            Salin Token
                          </button>
                        </div>
                        <p className="text-label-md" style={{ color: "var(--color-text-secondary)" }}>
                          Token berlaku {formatCountdown(countdown)} lagi. Membuat QR baru akan
                          membatalkan token ini.
                        </p>
                      </>
                    ) : (
                      <p
                        className="text-label-md"
                        style={{ color: "var(--color-text-primary)", fontWeight: 600 }}
                      >
                        Token kedaluwarsa — buat QR baru.
                      </p>
                    )}
                  </div>
                )}

                <div className="lan-btn-row">
                  <button
                    type="button"
                    className="btn-primary"
                    onClick={handleGenerateQr}
                    disabled={busy || !serverRunning}
                  >
                    <span className="material-symbols-outlined">refresh</span>
                    Buat / Refresh QR Pairing
                  </button>
                </div>
                {!serverRunning && (
                  <p className="text-label-md" style={{ color: "var(--color-text-secondary)" }}>
                    Tombol QR nonaktif karena Server LAN belum berjalan. Aktifkan server lebih dulu.
                  </p>
                )}
                {busy && busyReason}
                <InfoNote icon="warning">
                  Membuat QR baru akan membatalkan QR dan token sebelumnya.
                </InfoNote>
              </div>
            </section>

            <section className="lan-card lan-card--full">
              <div className="lan-card__header">
                <h2 className="lan-card__title">Diagnostik Koneksi</h2>
                <button type="button" className="btn-secondary" onClick={loadAll} disabled={busy}>
                  <span className="material-symbols-outlined">refresh</span>
                  Muat ulang
                </button>
              </div>
              <div className="lan-card__body">
                {status?.last_lan_error && (
                  <div className="lan-alert lan-alert--error" role="alert">
                    <strong>Kegagalan server terakhir:</strong> {status.last_lan_error}
                  </div>
                )}
                {stepError && (
                  <div className="lan-alert lan-alert--error" role="alert">
                    {stepError}
                  </div>
                )}

                <div className="lan-kv-row">
                  <span>IP klien berbeda sejak QR terakhir</span>
                  <strong>{status?.inbound_attempts?.distinct_ips_since_qr ?? 0}</strong>
                </div>
                <div className="lan-kv-row">
                  <span>Total percobaan masuk sejak QR terakhir</span>
                  <strong>{status?.inbound_attempts?.attempts_since_qr_generated ?? 0}</strong>
                </div>

                {qrData && (status?.inbound_attempts?.distinct_ips_since_qr ?? 0) === 0 && (
                  <InfoNote icon="wifi_off">
                    Belum ada HP/perangkat yang mencapai PC ini sejak QR dibuat. Jika HP sudah
                    dipindai tetapi angka ini tetap 0, periksa firewall PC dan AP/Client Isolation
                    pada router (lihat panduan di bawah).
                  </InfoNote>
                )}

                {status?.inbound_attempts?.recent?.length > 0 && (
                  <div>
                    <p className="text-label-md" style={{ color: "var(--color-text-secondary)" }}>
                      Percobaan masuk terakhir:
                    </p>
                    <div className="sales-table-wrap">
                      <table className="sales-table">
                        <thead>
                          <tr>
                            <th>IP</th>
                            <th>Endpoint</th>
                            <th>Waktu</th>
                          </tr>
                        </thead>
                        <tbody>
                          {status.inbound_attempts.recent.map((hit, idx) => (
                            <tr key={`${hit.ip}-${hit.at}-${idx}`}>
                              <td data-label="IP">{hit.ip}</td>
                              <td data-label="Endpoint">{hit.endpoint}</td>
                              <td data-label="Waktu">{hit.at}</td>
                            </tr>
                          ))}
                        </tbody>
                      </table>
                    </div>
                  </div>
                )}

                {qrData?.health_url && (
                  <div>
                    <p className="text-label-md" style={{ color: "var(--color-text-secondary)" }}>
                      Uji konektivitas dari HP (pindai QR atau buka URL):
                    </p>
                    <div style={{ display: "flex", gap: 12, alignItems: "center", flexWrap: "wrap" }}>
                      <HealthQr url={qrData.health_url} />
                      <div style={{ display: "flex", flexDirection: "column", gap: 6, flex: "1 1 220px" }}>
                        <code
                          style={{
                            fontSize: 13,
                            wordBreak: "break-all",
                            color: "var(--color-text-primary)",
                          }}
                        >
                          {qrData.health_url}
                        </code>
                        <button type="button" className="btn-secondary" onClick={handleCopyHealthUrl}>
                          <span className="material-symbols-outlined">content_copy</span>
                          Salin URL Health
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
                    <span className="material-symbols-outlined">fingerprint</span>
                    Reset Identitas Server
                  </button>
                </div>
                {identityResetNotice && (
                  <InfoNote icon="warning">
                    Identitas server sudah diperbarui. QR/token lama tidak lagi cocok — buat QR
                    Pairing baru.
                  </InfoNote>
                )}
                {busy && busyReason}
              </div>
            </section>

            <section className="lan-card lan-card--full">
              <div className="lan-card__header">
                <h2 className="lan-card__title">Panduan Troubleshooting LAN</h2>
              </div>
              <div className="lan-card__body">
                <h3 className="text-body-md" style={{ fontWeight: 600, margin: 0 }}>
                  1. Firewall Windows
                </h3>
                <p className="text-body-md">
                  Instalasi normal sudah menambahkan aturan firewall untuk port TCP {activePort}. Jika
                  memakai versi portable/dev, firewall pihak ketiga, atau aturan GPO menimpa, jalankan
                  perintah berikut dari Command Prompt / PowerShell.
                </p>
                <div className="lan-remote-firewall-row">
                  <code
                    style={{
                      fontSize: 12,
                      wordBreak: "break-all",
                      background: "var(--color-surface-container)",
                      padding: "8px 10px",
                      borderRadius: 8,
                      flex: "1 1 260px",
                      color: "var(--color-text-primary)",
                    }}
                  >
                    {netshCommand}
                  </code>
                  <button type="button" className="btn-secondary" onClick={handleCopyNetsh}>
                    <span className="material-symbols-outlined">content_copy</span>
                    Salin Perintah
                  </button>
                </div>
                <p className="text-label-md lan-remote-admin-note">
                  <span className="material-symbols-outlined" aria-hidden="true">shield</span>
                  Buka Command Prompt / PowerShell dengan <strong>Run as Administrator</strong> sebelum
                  menjalankan perintah di atas.
                </p>

                <h3 className="text-body-md" style={{ fontWeight: 600, margin: 0 }}>
                  2. Firewall Linux / macOS
                </h3>
                <p className="text-body-md">
                  Jika host memakai firewall (ufw, firewalld, atau macOS Application Firewall),
                  izinkan koneksi masuk TCP {activePort} hanya untuk subnet LAN lokal. Contoh ufw:{" "}
                  <code>sudo ufw allow from 192.168.0.0/16 to any port {activePort} proto tcp</code>.
                </p>

                <h3 className="text-body-md" style={{ fontWeight: 600, margin: 0 }}>
                  3. Router AP / Client Isolation
                </h3>
                <p className="text-body-md">
                  Matikan fitur AP Isolation / Client Isolation / &quot;Guest Network&quot; pada router
                  Wi-Fi agar HP dan PC dapat saling terhubung. Jika tidak yakin, uji dengan hotspot dari
                  HP lain dan hubungkan PC ke hotspot tersebut.
                </p>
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
              {busy && busyReason}
            </section>
          </div>
        ) : config?.mode === "client_pc" ? (
          <InfoNote>
            Mode Client aktif. Gunakan layar Login/Pairing atau status bar untuk mengelola koneksi ke
            Server.
          </InfoNote>
        ) : (
          <>
            <section className="lan-card">
              <div className="lan-card__header">
                <h2 className="lan-card__title">Aktifkan Mode Server &amp; Buat QR</h2>
                <span className="lan-badge lan-badge--warning">Server belum aktif</span>
              </div>
              <p className="text-body-md">
                Perangkat ini masih Standalone. Aktifkan Server LAN untuk membuka port TCP{" "}
                <strong>{Number(serverPort) || 8080}</strong> di jaringan lokal (LAN/Wi-Fi) agar HP
                Android atau PC kasir lain di jaringan yang sama bisa terhubung.
              </p>
              <div className="lan-btn-row">
                <button
                  type="button"
                  className="btn-primary"
                  onClick={() => setConfirmActivate(true)}
                  disabled={busy}
                >
                  <span className="material-symbols-outlined">power_settings_new</span>
                  Aktifkan Mode Server &amp; Buat QR
                </button>
              </div>
              {busy && busyReason}
            </section>
            <InfoNote>
              Pilih mode Server LAN di atas bila ingin mengelola layanan API, WebSocket, dan QR
              Pairing dari halaman ini.
            </InfoNote>
          </>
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
    </PageShell>
  );
}
