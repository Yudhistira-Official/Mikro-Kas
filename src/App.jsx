// ============================================================
// App.jsx — Router utama MikroKas
// Navigasi: Dashboard, Produk, Kasir (Transaksi), QRIS, Profile
//
// NOTE: Setiap halaman dimuat secara LAZY agar modul berat
// (jsPDF, html2canvas) hanya di-load saat rute itu dibuka.
// Ini mencegah crash WebView di Android saat aplikasi start.
//
// Setiap navigasi & error dicatat ke file log via Rust logger.
// ============================================================
import { Routes, Route, Navigate, useLocation, useNavigate } from "react-router-dom";
import { listen } from "@tauri-apps/api/event";
import { ToastProvider } from "./hooks/useToast";
import { useState, useEffect, useCallback, useRef } from "react";
import { invoke } from "./utils/ipc";
import DesktopLayout from "./layouts/DesktopLayout";
import MobileLayout from "./layouts/MobileLayout";
import { usePlatform } from "./layouts/usePlatform";
import { applyWindowMode, getUserWindowMode, toggleFullscreen } from "./utils/windowMode";
import { canAccessPath } from "./utils/permissions";
import { isSnoozed, snoozeVersion } from "./utils/updateSnooze";

// Android WebView pada perangkat ini crash saat memuat Vite dynamic chunks
// (TypeError: z is not a function). Semua halaman memakai static import.
// ponytail: aktifkan lazy loading lagi hanya setelah WebView/chunk loading stabil.
import Dashboard from "./pages/Dashboard";
import Produk from "./pages/Produk";
import Transaksi from "./pages/Transaksi";
import Kas from "./pages/Kas";
import Qris from "./pages/Qris";
import TokoSetup from "./pages/TokoSetup";
import Profile from "./pages/Profile";
import Sistem from "./pages/Sistem";
import CustomerDisplay from "./pages/CustomerDisplay";
import Keuangan from "./pages/Keuangan";
import Pembelian from "./pages/Pembelian";
import Riwayat from "./pages/Riwayat";
import Laporan from "./pages/Laporan";
import Log from "./pages/Log";
import Customer from "./pages/Customer";
import Supplier from "./pages/Supplier";
import HutangPiutang from "./pages/HutangPiutang";
import Cashbox from "./pages/Cashbox";
import Retur from "./pages/Retur";
import BackupRestore from "./pages/BackupRestore";
import RiwayatStok from "./pages/RiwayatStok";
import StockOpname from "./pages/StockOpname";
import Promo from "./pages/Promo";
import Pesanan from "./pages/Pesanan";
import RiwayatPembelian from "./pages/RiwayatPembelian";
import Shift from "./pages/Shift";
import AdvancedModules from "./pages/AdvancedModules";
import UserManagement from "./pages/UserManagement";
import NomorTransaksi from "./pages/NomorTransaksi";
import PajakSetting from "./pages/PajakSetting";
import Pengiriman from "./pages/Pengiriman";
import Gudang from "./pages/Gudang";
import SerialManagement from "./pages/SerialManagement";
import Akuntansi from "./pages/Akuntansi";
import SalesKomisi from "./pages/SalesKomisi";
import PointPelanggan from "./pages/PointPelanggan";
import Deposit from "./pages/Deposit";
import TukarTambah from "./pages/TukarTambah";
import Konsinyasi from "./pages/Konsinyasi";
import Perakitan from "./pages/Perakitan";
import HppManagement from "./pages/HppManagement";
import DatabaseMaintenance from "./pages/DatabaseMaintenance";
import AppUpdate from "./pages/AppUpdate";
import MultiHarga from "./pages/MultiHarga";
import Login from "./pages/Login";
import LanNetwork from "./pages/LanNetwork";
import MobilePairing from "./pages/MobilePairing";
import MobileMonitoring from "./pages/MobileMonitoring";
import SetupWizard from "./pages/SetupWizard";
import ServerConfigModal from "./components/lan/ServerConfigModal";
import AndroidOnboardingTutorial from "./components/lan/AndroidOnboardingTutorial";

// ============================================================
// Logger JS → Rust (fire-and-forget, tidak throw).
// ============================================================
function jslog(msg) {
  try {
    invoke("write_log", { msg }).catch(() => {});
  } catch { /* skip */ }
}

// ============================================================
// Ambil error awal (sebelum module load) dari window hook.
// ============================================================
function getEarlyErrors() {
  try {
    const early = window.__HERMES_ERRORS__ || [];
    const stored = JSON.parse(localStorage.getItem("hermes_bootstrap_err") || "[]");
    return [...early, ...(Array.isArray(stored) ? stored : [String(stored)])];
  } catch { return []; }
}

// ============================================================
// Simpan error + rute aktif ke localStorage agar bisa dicek
// setelah crash. Juga kirim ke Rust logger.
// ============================================================
function installErrorDiagnostics() {
  try {
    const save = (type, value) => {
      try {
        const log = {
          type,
          message: String(value?.message || value),
          stack: typeof value?.stack === "string" ? value.stack.slice(0, 300) : "",
          route: window.location.pathname,
          at: new Date().toISOString(),
          ua: navigator.userAgent?.slice(0, 80),
        };
        // lokal
        const prior = JSON.parse(localStorage.getItem("mikrokas_error_log") || "[]");
        prior.unshift(log);
        localStorage.setItem("mikrokas_error_log", JSON.stringify(prior.slice(0, 10)));
        // Rust
        jslog(`ERROR ${type}: ${log.message} | route=${log.route} | ${log.stack}`);
      } catch { /* logging error jangan sampai crash lagi */ }
    };
    window.addEventListener("error", (event) => save("error", event.error || event.message));
    window.addEventListener("unhandledrejection", (event) => save("unhandledrejection", event.reason));
    jslog("APP: error diagnostics terpasang");
  } catch { /* skip */ }
}
installErrorDiagnostics();

// ============================================================
// RouteTracker — catat setiap navigasi ke file log Rust.
// ============================================================
function RouteTracker() {
  const location = useLocation();
  useEffect(() => {
    jslog(`NAV: ${location.pathname}`);
  }, [location]);
  return null;
}

function RoleGuard({ currentUser, children }) {
  const location = useLocation();
  if (canAccessPath(currentUser?.role, location.pathname)) return children;
  return <Navigate to={currentUser?.role === "kasir" ? "/transaksi" : "/"} replace />;
}

// ============================================================
// Batas waktu gerbang boot `get_runtime_config` (milidetik).
// Bila Rust tidak menjawab dalam 10 detik, aplikasi menampilkan panel
// diagnosis dan tombol "Coba Lagi" alih-alih diam di layar memuat.
// ============================================================
const BOOT_TIMEOUT_MS = 10000;

// ============================================================
// BootGateScreen — layar blokir fail-closed saat konfigurasi perangkat
// tidak dapat dibaca. Aplikasi tidak boleh menebak mode atau
// `setup_completed`; Rust tetap sumber kebenaran tunggal.
// ============================================================
function BootGateScreen({ status, message, onRetry }) {
  const isTimeout = status === "timeout";
  const earlyErrors = isTimeout ? getEarlyErrors() : [];

  return (
    <div
      role="alert"
      style={{
        minHeight: "100dvh",
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
        padding: 16,
        background: "var(--color-surface)",
        color: "var(--color-text-primary)",
        fontFamily: "var(--font-family)",
      }}
    >
      <div
        className="card"
        style={{
          width: "100%",
          maxWidth: 440,
          display: "flex",
          flexDirection: "column",
          gap: 12,
          padding: 16,
          border: "1px solid var(--color-error)",
          background: "var(--color-error-container)",
        }}
      >
        <h1 style={{ margin: 0, fontSize: 20, lineHeight: "28px", fontWeight: 700 }}>
          Gagal membaca konfigurasi perangkat
        </h1>
        <p style={{ margin: 0, fontSize: 15, lineHeight: "22px" }}>
          {message ||
            "Aplikasi tidak dapat membaca konfigurasi perangkat dari penyimpanan lokal."}
        </p>
        {isTimeout && (
          <p style={{ margin: 0, fontSize: 14, lineHeight: "20px" }}>
            Pembacaan konfigurasi melewati batas {BOOT_TIMEOUT_MS / 1000} detik.
            Tutup lalu buka kembali aplikasi bila masalah berlanjut.
          </p>
        )}
        {earlyErrors.length > 0 && (
          <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <strong style={{ fontSize: 14 }}>Kesalahan awal aplikasi:</strong>
            <pre
              style={{
                margin: 0,
                padding: 8,
                borderRadius: 6,
                background: "var(--color-surface-container)",
                color: "var(--color-on-surface-variant)",
                fontFamily: "monospace",
                fontSize: 12,
                lineHeight: "18px",
                whiteSpace: "pre-wrap",
                overflowWrap: "anywhere",
                maxHeight: 160,
                overflowY: "auto",
              }}
            >
              {earlyErrors.join("\n")}
            </pre>
          </div>
        )}
        <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
          <button
            type="button"
            className="btn-primary"
            style={{ minHeight: 44, padding: "10px 16px", fontSize: 15, flex: "1 1 140px" }}
            onClick={onRetry}
          >
            Coba Lagi
          </button>
        </div>
      </div>
    </div>
  );
}

function App() {
  const platform = usePlatform();
  const navigate = useNavigate();
  const location = useLocation();
  const [tokoReady, setTokoReady] = useState(null);
  const [errorLog, setErrorLog] = useState("");
  const [currentUser, setCurrentUser] = useState(undefined);
  const [loggingOut, setLoggingOut] = useState(false);
  const [runtimeConfig, setRuntimeConfig] = useState(undefined);
  const [showServerConfig, setShowServerConfig] = useState(false);
  const [forcePairing, setForcePairing] = useState(false);
  const [clientPcOfflineMode, setClientPcOfflineMode] = useState(false);
  const [updateBanner, setUpdateBanner] = useState(null);
  // Gerbang boot fail-closed: "loading" | "ready" | "error" | "timeout".
  const [bootState, setBootState] = useState({ status: "loading", message: "" });
  // Penghitung permintaan boot: hasil IPC terlambat dari percobaan lama diabaikan.
  const bootRequestRef = useRef(0);
  const bootTimerRef = useRef(null);
  
  const AppLayout = platform === "mobile" ? MobileLayout : DesktopLayout;
  const rolePath = (path, element) => canAccessPath(currentUser?.role, path) ? element : <Navigate to={currentUser?.role === "kasir" ? "/transaksi" : "/"} replace />;

  const fetchToko = useCallback(() => {
    invoke("get_toko")
      .then((toko) => {
        const found = toko ? toko.nama_toko : false;
        jslog(`APP: get_toko → ${found || "null"}`);
        setTokoReady(found);
      })
      .catch((e) => {
        jslog(`APP: get_toko gagal → ${e}`);
        setErrorLog(e.toString());
        setTokoReady(false);
      });
  }, []);

  /**
   * Baca konfigurasi runtime perangkat dengan gerbang boot fail-closed.
   *
   * Kegagalan atau batas waktu 10 detik TIDAK lagi jatuh ke fallback
   * `{ mode: "standalone", setup_completed: true }`. Aplikasi berhenti pada
   * layar blokir dengan tombol "Coba Lagi" agar `RuntimeConfig.platform_os`
   * dari Rust tetap menjadi sumber kebenaran tunggal.
   *
   * Returns:
   * - Promise<void>
   *
   * Side effects:
   * - Memperbarui `bootState`, `runtimeConfig`, dan `currentUser`.
   * - Memasang timer 10 detik dan membersihkannya saat selesai.
   */
  const refreshRuntimeAndUser = useCallback(async () => {
    const requestId = bootRequestRef.current + 1;
    bootRequestRef.current = requestId;
    // Jangan berkedip ke layar memuat saat penyegaran ulang setelah siap.
    setBootState((previous) =>
      previous.status === "ready" ? previous : { status: "loading", message: "" },
    );

    if (bootTimerRef.current) clearTimeout(bootTimerRef.current);
    bootTimerRef.current = setTimeout(() => {
      // Abaikan bila sudah ada percobaan baru (Coba Lagi).
      if (bootRequestRef.current !== requestId) return;
      jslog(`APP: get_runtime_config timeout ${BOOT_TIMEOUT_MS}ms`);
      setBootState({
        status: "timeout",
        message: `Konfigurasi perangkat tidak merespons dalam ${BOOT_TIMEOUT_MS / 1000} detik.`,
      });
    }, BOOT_TIMEOUT_MS);

    let cfg;
    try {
      cfg = await invoke("get_runtime_config");
    } catch (err) {
      if (bootRequestRef.current !== requestId) return;
      if (bootTimerRef.current) {
        clearTimeout(bootTimerRef.current);
        bootTimerRef.current = null;
      }
      jslog(`APP: get_runtime_config gagal → ${err}`);
      setRuntimeConfig(undefined);
      setBootState({
        status: "error",
        message: `Penyimpanan konfigurasi tidak dapat dibaca: ${String(err?.message || err)}`,
      });
      return;
    }

    // Hasil terlambat dari percobaan yang sudah digantikan tidak boleh menulis state.
    if (bootRequestRef.current !== requestId) return;
    if (bootTimerRef.current) {
      clearTimeout(bootTimerRef.current);
      bootTimerRef.current = null;
    }
    setRuntimeConfig(cfg);
    setBootState({ status: "ready", message: "" });

    const user = await invoke("get_current_user").catch(() => null);
    if (bootRequestRef.current !== requestId) return;
    setCurrentUser(user);

    if (cfg?.mode === "client_pc" && cfg?.server_ip) {
      try {
        await invoke("test_and_save_server_connection", {
          serverIp: cfg.server_ip,
          port: cfg.server_port || 8080,
          mode: "client_pc",
        });
        setClientPcOfflineMode(false);
        setShowServerConfig(false);
      } catch {
        if (user) {
          setClientPcOfflineMode(true);
        } else {
          setShowServerConfig(true);
        }
      }
    } else {
      setClientPcOfflineMode(false);
    }
  }, []);

  /**
   * Sembunyikan checklist setup di Dashboard.
   *
   * State lokal diperbarui lebih dulu agar kartu langsung hilang, lalu
   * `dismiss_setup_checklist` mempersist pilihan ke SQLite.
   *
   * Returns:
   * - Promise<void>
   *
   * Side effects:
   * - Mengubah `runtimeConfig.setup_checklist_dismissed` dan menulis database.
   */
  const handleDismissSetupChecklist = useCallback(async () => {
    setRuntimeConfig((previous) =>
      previous ? { ...previous, setup_checklist_dismissed: true } : previous,
    );
    try {
      await invoke("dismiss_setup_checklist");
    } catch (err) {
      jslog(`APP: dismiss_setup_checklist gagal → ${err}`);
    }
  }, []);

  useEffect(() => {
    jslog("APP: App mount");
    // Flush errors yg tertangkap sebelum React mount
    const early = getEarlyErrors();
    if (early.length) {
      jslog("APP: bootstrap errors: " + JSON.stringify(early));
    }
    fetchToko();
    applyWindowMode();
    refreshRuntimeAndUser();
    const onRuntimeChanged = () => refreshRuntimeAndUser();
    window.addEventListener("runtime-config-changed", onRuntimeChanged);
    const handler = () => {
      jslog("APP: toko-saved event, refresh");
      fetchToko();
      applyWindowMode();
    };
    // Re-fetch session user setelah data user diubah (clear notifikasi password default)
    const userHandler = () => {
      invoke("get_current_user").then(setCurrentUser).catch(() => {});
    };
    // Audit UI global: catat tombol/link/label upload tanpa perlu menambah
    // logger di setiap halaman. Isi formulir, payload QRIS, dan data sensitif tidak dicatat.
    const auditClick = (event) => {
      const target = event.target.closest("button, a, label");
      if (!target) return;
      const action = (target.getAttribute("aria-label") || target.textContent || target.getAttribute("href") || "tanpa-label")
        .replace(/\s+/g, " ").trim().slice(0, 100);
      jslog(`UI: klik ${target.tagName.toLowerCase()}=${action}; route=${window.location.pathname}`);
    };
    // F11 global: toggle fullscreen (capture, sebelum handler lain)
    const onF11 = (e) => {
      if (e.key !== "F11") return;
      e.preventDefault();
      e.stopPropagation();
      toggleFullscreen()
        .then((next) => jslog(`APP: F11 fullscreen → ${next}`))
        .catch((err) => jslog(`APP: F11 gagal → ${err}`));
    };
    // Banner update: Rust hanya memancarkan event bila versi lebih baru.
    // Snooze 24 jam per versi disaring di sini (Rust tidak membaca localStorage).
    let unlistenUpdate = null;
    listen("update-available", (event) => {
      const payload = event.payload || {};
      const version = typeof payload.version === "string" ? payload.version : "";
      if (!version) return;
      if (isSnoozed(version)) {
        jslog(`UPDATE: banner dilewati (snooze ${version})`);
        return;
      }
      setUpdateBanner({ version, body: payload.body || "", date: payload.date || "" });
      jslog(`UPDATE: banner versi ${version}`);
    }).then((fn) => { unlistenUpdate = fn; }).catch(() => {});
    window.addEventListener("toko-saved", handler);
    window.addEventListener("user-updated", userHandler);
    document.addEventListener("click", auditClick);
    window.addEventListener("keydown", onF11, true);
    return () => {
      window.removeEventListener("runtime-config-changed", onRuntimeChanged);
      window.removeEventListener("toko-saved", handler);
      window.removeEventListener("user-updated", userHandler);
      document.removeEventListener("click", auditClick);
      window.removeEventListener("keydown", onF11, true);
      if (unlistenUpdate) unlistenUpdate();
      if (bootTimerRef.current) {
        clearTimeout(bootTimerRef.current);
        bootTimerRef.current = null;
      }
      jslog("APP: App unmount");
    };
  }, [fetchToko]);

  useEffect(() => {
    if (!currentUser) return;
    applyWindowMode(getUserWindowMode(currentUser.id));
  }, [currentUser]);

  const handleLogout = useCallback(async () => {
    setLoggingOut(true);
    try {
      const mode = runtimeConfig?.mode;
      if (mode === "client_pc" || mode === "client_mobile") {
        await invoke("disconnect_monitoring_ws").catch(() => {});
        await invoke("lan_logout");
      } else {
        await invoke("logout_user");
      }
      setCurrentUser(null);
      navigate("/login", { replace: true });
    } catch (error) {
      jslog(`APP: logout gagal → ${error}`);
      setErrorLog("Gagal keluar. Coba lagi.");
    } finally {
      setLoggingOut(false);
    }
  }, [runtimeConfig?.mode, navigate]);

  // ----------------------------------------------------------
  // Gerbang boot fail-closed: konfigurasi perangkat gagal dibaca atau
  // melewati 10 detik → layar blokir dengan tombol "Coba Lagi".
  // ----------------------------------------------------------
  if (bootState.status === "error" || bootState.status === "timeout") {
    return (
      <BootGateScreen
        status={bootState.status}
        message={bootState.message}
        onRetry={refreshRuntimeAndUser}
      />
    );
  }

  if (
    bootState.status === "loading" ||
    tokoReady === null ||
    currentUser === undefined ||
    runtimeConfig === undefined
  ) {
    return (
      <div className="loading-page" style={{ display: 'flex', flexDirection: 'column', gap: '8px', padding: '16px' }}>
        <div className="spinner" />
        <span className="text-body-md">Memuat...</span>
        {errorLog && <pre style={{ fontSize: '10px', color: 'var(--color-error)', wordBreak: 'break-all' }}>{errorLog}</pre>}
      </div>
    );
  }

  const mode = runtimeConfig?.mode || "standalone";
  // Sumber kebenaran platform: hasil kompilasi Rust, bukan viewport atau UA.
  const platformOs = runtimeConfig?.platform_os;
  const isAndroidOs = platformOs === "android";

  // ----------------------------------------------------------
  // Android belum terpasang: panduan awal, lalu layar pairing.
  // `SetupWizard` dan rute desktop tidak pernah dipasang di Android.
  // ----------------------------------------------------------
  if (isAndroidOs && (!runtimeConfig.has_device_secret || forcePairing)) {
    if (
      !forcePairing &&
      !runtimeConfig.has_device_secret &&
      !runtimeConfig.onboarding_tutorial_completed
    ) {
      return (
        <ToastProvider>
          <AndroidOnboardingTutorial onCompleted={refreshRuntimeAndUser} />
        </ToastProvider>
      );
    }

    return (
      <ToastProvider>
        <MobilePairing
          runtimeConfig={runtimeConfig}
          onPaired={() => {
            setForcePairing(false);
            refreshRuntimeAndUser();
          }}
        />
      </ToastProvider>
    );
  }

  if (mode === "client_pc" && (!runtimeConfig.server_ip || (showServerConfig && !currentUser))) {
    return (
      <ToastProvider>
        <ServerConfigModal
          initialIp={runtimeConfig.server_ip || ""}
          initialPort={runtimeConfig.server_port || 8080}
          targetMode="client_pc"
          isUpdateMode={Boolean(runtimeConfig.server_ip)}
          allowClose={Boolean(currentUser)}
          onClose={() => setShowServerConfig(false)}
          onConnected={() => {
            setShowServerConfig(false);
            refreshRuntimeAndUser();
          }}
          onResetStandalone={() => {
            setShowServerConfig(false);
            refreshRuntimeAndUser();
          }}
        />
      </ToastProvider>
    );
  }

  // Gate setup awal: hanya desktop. Android memakai panduan + pairing.
  if (!isAndroidOs && runtimeConfig?.setup_completed === false) {
    return (
      <ToastProvider>
        <SetupWizard
          runtimeConfig={runtimeConfig}
          onDone={refreshRuntimeAndUser}
          onComplete={refreshRuntimeAndUser}
        />
      </ToastProvider>
    );
  }

  if (currentUser === null) {
    return (
      <ToastProvider>
        <Routes>
          <Route
            path="/login"
            element={
              <Login
                onLogin={setCurrentUser}
                runtimeConfig={runtimeConfig}
                onOpenServerConfig={() => setShowServerConfig(true)}
                onOpenMobilePairing={() => setForcePairing(true)}
              />
            }
          />
          <Route path="*" element={<Navigate to="/login" replace />} />
        </Routes>
        {showServerConfig && mode === "client_pc" && (
          <ServerConfigModal
            initialIp={runtimeConfig.server_ip || ""}
            initialPort={runtimeConfig.server_port || 8080}
            targetMode="client_pc"
            isUpdateMode
            allowClose
            onClose={() => setShowServerConfig(false)}
            onConnected={() => {
              setShowServerConfig(false);
              refreshRuntimeAndUser();
            }}
            onResetStandalone={() => {
              setShowServerConfig(false);
              refreshRuntimeAndUser();
            }}
          />
        )}
      </ToastProvider>
    );
  }

  // ----------------------------------------------------------
  // Android sudah terpasang: hanya MobileLayout + MobileMonitoring.
  // ----------------------------------------------------------
  if (isAndroidOs) {
    return (
      <ToastProvider>
        <RouteTracker />
        <Routes>
          <Route
            element={
              <MobileLayout
                platformOs={platformOs}
                currentUser={currentUser}
                onLogout={handleLogout}
                loggingOut={loggingOut}
                runtimeMode="client_mobile"
              />
            }
          >
            <Route
              path="/"
              element={
                <MobileMonitoring
                  runtimeConfig={runtimeConfig}
                  onForceLogout={handleLogout}
                  onOpenMobilePairing={() => setForcePairing(true)}
                />
              }
            />
            <Route path="/riwayat" element={<Navigate to="/?tab=riwayat" replace />} />
            <Route path="/produk" element={<Navigate to="/?tab=stok" replace />} />
            <Route path="/sistem" element={<Navigate to="/?tab=server" replace />} />
            <Route path="*" element={<Navigate to="/?tab=ringkasan" replace />} />
          </Route>
        </Routes>
      </ToastProvider>
    );
  }

  return (
    <ToastProvider>
      <RouteTracker />
      {errorLog && <div role="alert" style={{ position: "fixed", top: 8, left: "50%", transform: "translateX(-50%)", zIndex: 30, padding: "8px 12px", borderRadius: "8px", background: "var(--color-error)", color: "white", fontSize: "13px" }}>{errorLog}</div>}
      {clientPcOfflineMode && mode === "client_pc" && (
        <div className="offline-banner" role="status">
          <span>Mode Kasir Offline — Server tidak terjangkau</span>
          <button type="button" className="btn-secondary" onClick={() => setShowServerConfig(true)}>
            Perbarui IP Server
          </button>
        </div>
      )}
      {updateBanner && location.pathname !== "/update" && (
        <div className="update-banner" role="status" aria-live="polite">
          <div className="update-banner__text">
            <span className="material-symbols-outlined" aria-hidden="true">system_update</span>
            <span>Versi {updateBanner.version} tersedia</span>
          </div>
          <div className="update-banner__actions">
            <button
              type="button"
              className="btn-secondary"
              onClick={() => {
                setUpdateBanner(null);
                navigate("/update");
              }}
            >
              Detail
            </button>
            <button
              type="button"
              className="btn-secondary"
              onClick={() => {
                snoozeVersion(updateBanner.version);
                setUpdateBanner(null);
              }}
            >
              Later
            </button>
          </div>
        </div>
      )}
      {currentUser.must_change_password && <div role="status" style={{ position: "fixed", top: 8, left: "50%", transform: "translateX(-50%)", zIndex: 20, padding: "8px 12px", borderRadius: "8px", background: "var(--color-warning-amber)", color: "var(--color-text-primary)", fontSize: "13px" }}>Password default masih aktif. Segera ubah password melalui Pengaturan &gt; Data User.</div>}
      <Routes>
        <Route path="/customer-display" element={<CustomerDisplay />} />
        <Route path="/login" element={<Navigate to="/" replace />} />
        <Route
          element={
            <RoleGuard currentUser={currentUser}>
              <AppLayout
                platformOs={platformOs}
                currentUser={currentUser}
                onLogout={handleLogout}
                loggingOut={loggingOut}
                runtimeConfig={runtimeConfig}
                runtimeMode={mode}
                onOpenServerConfig={() => setShowServerConfig(true)}
              />
            </RoleGuard>
          }
        >
          <Route
            path="/"
            element={
              <Dashboard
                runtimeConfig={runtimeConfig}
                currentUser={currentUser}
                onDismissSetupChecklist={handleDismissSetupChecklist}
              />
            }
          />
          <Route path="/produk" element={rolePath("/produk", <Produk />)} />
          <Route path="/transaksi" element={rolePath("/transaksi", <Transaksi />)} />
          <Route path="/kas" element={rolePath("/kas", <Kas />)} />
          <Route path="/qris" element={platform === "mobile" ? <Qris /> : <Navigate to="/" replace />} />
          <Route path="/toko" element={currentUser?.role === "admin" ? <Profile /> : <Navigate to="/" replace />} />
          <Route path="/jaringan" element={currentUser?.role === "admin" ? <LanNetwork /> : <Navigate to="/" replace />} />
          <Route path="/sistem" element={<Sistem currentUser={currentUser} />} />
          <Route path="/qris-setup" element={platform === "mobile" ? <TokoSetup /> : <Navigate to="/" replace />} />
          <Route path="/profile" element={<Navigate to={currentUser?.role === "admin" ? "/toko" : "/sistem"} replace />} />
          <Route path="/keuangan" element={rolePath("/keuangan", <Keuangan />)} />
          <Route path="/pembelian" element={rolePath("/pembelian", <Pembelian />)} />
          <Route path="/riwayat-pembelian" element={rolePath("/riwayat-pembelian", <RiwayatPembelian />)} />
          <Route path="/riwayat" element={rolePath("/riwayat", <Riwayat />)} />
          <Route path="/laporan" element={rolePath("/laporan", <Laporan />)} />
          <Route path="/log" element={<Log />} />
          <Route path="/customer" element={<Customer />} />
          <Route path="/supplier" element={<Supplier />} />
          <Route path="/hutang-piutang" element={<HutangPiutang />} />
          <Route path="/cashbox" element={<Cashbox />} />
          <Route path="/retur" element={<Retur />} />
          <Route path="/promo" element={<Promo />} />
          <Route path="/pesanan" element={<Pesanan />} />
          <Route path="/backup-restore" element={currentUser?.role === "admin" ? <BackupRestore /> : <Navigate to="/" replace />} />
          <Route path="/riwayat-stok" element={rolePath("/riwayat-stok", <RiwayatStok />)} />
          <Route path="/shift" element={rolePath("/shift", <Shift />)} />
          <Route path="/stock-opname" element={rolePath("/stock-opname", <StockOpname />)} />
          <Route path="/advanced" element={<AdvancedModules />} />
          <Route path="/qris-profil" element={platform === "mobile" ? <TokoSetup /> : <Navigate to="/" replace />} />
          <Route path="/users" element={currentUser?.role === "admin" ? <UserManagement /> : <Navigate to="/" replace />} />
          <Route path="/nomor-transaksi" element={currentUser?.role === "admin" ? <NomorTransaksi /> : <Navigate to="/" replace />} />
          <Route path="/pajak" element={currentUser?.role === "admin" ? <PajakSetting /> : <Navigate to="/" replace />} />
          <Route path="/multi-harga" element={<MultiHarga />} />
          <Route path="/pengiriman" element={<Pengiriman />} />
          <Route path="/gudang" element={<Gudang />} />
          <Route path="/serial" element={<SerialManagement />} />
          <Route path="/akuntansi" element={<Akuntansi />} />
          <Route path="/sales-komisi" element={<SalesKomisi />} />
          <Route path="/point" element={<PointPelanggan />} />
          <Route path="/deposit" element={<Deposit />} />
          <Route path="/tukar-tambah" element={<TukarTambah />} />
          <Route path="/konsinyasi" element={<Konsinyasi />} />
          <Route path="/perakitan" element={<Perakitan />} />
          <Route path="/hpp" element={<HppManagement />} />
          <Route path="/database-maintenance" element={currentUser?.role === "admin" ? <DatabaseMaintenance /> : <Navigate to="/" replace />} />
          <Route path="/update" element={currentUser?.role === "admin" ? <AppUpdate /> : <Navigate to="/sistem" replace />} />
          <Route path="*" element={<Navigate to="/" replace />} />
        </Route>
      </Routes>
      {showServerConfig && mode === "client_pc" && (
        <ServerConfigModal
          initialIp={runtimeConfig.server_ip || ""}
          initialPort={runtimeConfig.server_port || 8080}
          targetMode="client_pc"
          isUpdateMode
          allowClose
          onClose={() => setShowServerConfig(false)}
          onConnected={() => {
            setShowServerConfig(false);
            refreshRuntimeAndUser();
          }}
          onResetStandalone={() => {
            setShowServerConfig(false);
            refreshRuntimeAndUser();
          }}
        />
      )}
    </ToastProvider>
  );
}

export default App;
