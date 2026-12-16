import { useCallback, useEffect, useState } from "react";
import { Outlet, useLocation, useNavigate } from "react-router-dom";
import { listen } from "@tauri-apps/api/event";
import Sidebar from "../components/desktop/Sidebar";
import { invoke } from "../utils/ipc";
import { useToast } from "../hooks/useToast";
import { isKasirMode, onKasirModeChange, setKasirMode } from "../utils/kasirMode";
import { toggleFullscreen } from "../utils/windowMode";

const SHORTCUT_MAP = {
  F1: "/transaksi",
  F2: "/produk",
  F3: "/pembelian",
  F4: "/customer",
  F5: "/hutang-piutang",
  F6: "/qris",
  F7: "/laporan",
  F8: "/dashboard",
  F9: "/keuangan",
  F10: "/shift",
};

/**
 * Desktop shell: sidebar + main content.
 * Supports kasir focus mode (sidebar hidden) and applies saved window mode on mount.
 */
export default function DesktopLayout({ currentUser, onLogout, loggingOut, runtimeConfig, onOpenServerConfig }) {
  const navigate = useNavigate();
  const location = useLocation();
  const { addToast } = useToast();
  const [kasirMode, setKasirModeState] = useState(() => isKasirMode());
  const [queueStatus, setQueueStatus] = useState({ pending_count: 0, failed_count: 0 });
  const [syncing, setSyncing] = useState(false);

  const isClientPc = runtimeConfig?.mode === "client_pc";

  const refreshQueue = useCallback(async () => {
    if (!isClientPc) return;
    try {
      const st = await invoke("get_offline_queue_status");
      setQueueStatus({
        pending_count: st?.pending_count ?? 0,
        failed_count: st?.failed_count ?? 0,
      });
    } catch {
      // ignore
    }
  }, [isClientPc]);

  useEffect(() => {
    refreshQueue();
    if (!isClientPc) return undefined;

    const onQueueUpdated = () => refreshQueue();
    window.addEventListener("lan-queue-updated", onQueueUpdated);

    let unlistenSync = null;
    listen("lan-sync-status", (event) => {
      const p = event.payload;
      if (p) {
        setQueueStatus((prev) => ({
          ...prev,
          pending_count: p.remaining ?? prev.pending_count,
          failed_count: p.failed ?? prev.failed_count,
        }));
      }
      refreshQueue();
    }).then((fn) => {
      unlistenSync = fn;
    }).catch(() => {});

    return () => {
      window.removeEventListener("lan-queue-updated", onQueueUpdated);
      if (unlistenSync) unlistenSync();
    };
  }, [isClientPc, refreshQueue]);

  useEffect(() => {
    return onKasirModeChange(setKasirModeState);
  }, []);

  // Exit kasir mode automatically when leaving /transaksi
  useEffect(() => {
    if (kasirMode && location.pathname !== "/transaksi") {
      setKasirMode(false);
      setKasirModeState(false);
    }
  }, [location.pathname, kasirMode]);

  useEffect(() => {
    const handleKeyDown = (e) => {
      // F11 selalu aktif (termasuk mode kasir) — toggle fullscreen runtime.
      if (e.key === "F11") {
        e.preventDefault();
        e.stopPropagation();
        toggleFullscreen().catch(() => {});
        return;
      }
      if (kasirMode && e.shiftKey && !e.ctrlKey && !e.altKey && !e.metaKey && e.key === "Escape") {
        e.preventDefault();
        setKasirMode(false);
        setKasirModeState(false);
        return;
      }
      if (kasirMode) return;
      if (SHORTCUT_MAP[e.key]) {
        e.preventDefault();
        navigate(SHORTCUT_MAP[e.key]);
      }
    };
    // capture: true agar F11 tidak dilahap handler lain / browser default
    window.addEventListener("keydown", handleKeyDown, true);
    return () => window.removeEventListener("keydown", handleKeyDown, true);
  }, [navigate, kasirMode]);

  const handleManualSync = async () => {
    setSyncing(true);
    try {
      const res = await invoke("trigger_offline_sync");
      addToast(`Sinkronisasi selesai: ${res.synced} terkirim, ${res.remaining} tersisa`, res.failed > 0 ? "warning" : "success");
      await refreshQueue();
    } catch (err) {
      addToast(`Gagal sinkronisasi: ${err}`, "error");
    } finally {
      setSyncing(false);
    }
  };

  const handleCatalogSync = async () => {
    setSyncing(true);
    try {
      const res = await invoke("sync_catalog_from_server");
      addToast(`Katalog disinkronkan (${res.produk_count} produk)`, "success");
    } catch (err) {
      addToast(`Gagal sinkron katalog: ${err}`, "error");
    } finally {
      setSyncing(false);
    }
  };

  return (
    <div className={`desktop-layout${kasirMode ? " desktop-layout--kasir" : ""}`}>
      {!kasirMode && <Sidebar collapsed={false} onToggle={() => {}} currentUser={currentUser} onLogout={onLogout} loggingOut={loggingOut} />}
      <main className="desktop-main">
        {isClientPc && (
          <div className="lan-status-bar">
            <div className="lan-status-bar__left">
              <span className="lan-badge lan-badge--info">
                Server: {runtimeConfig.paired_server_name || runtimeConfig.server_ip || "-"}:{runtimeConfig.server_port || 8080}
              </span>
              {queueStatus.pending_count > 0 && (
                <span className="lan-badge lan-badge--warning">
                  PENDING_SYNC: {queueStatus.pending_count}
                </span>
              )}
              {queueStatus.failed_count > 0 && (
                <span className="lan-badge lan-badge--danger">
                  Gagal: {queueStatus.failed_count}
                </span>
              )}
            </div>
            <div className="lan-status-bar__actions">
              <button type="button" className="btn-secondary" onClick={handleManualSync} disabled={syncing}>
                Sinkronkan Sekarang
              </button>
              <button type="button" className="btn-secondary" onClick={handleCatalogSync} disabled={syncing}>
                Sinkron Katalog
              </button>
              {onOpenServerConfig && (
                <button type="button" className="btn-secondary" onClick={onOpenServerConfig}>
                  Perbarui IP Server
                </button>
              )}
            </div>
          </div>
        )}
        <Outlet />
      </main>
    </div>
  );
}
