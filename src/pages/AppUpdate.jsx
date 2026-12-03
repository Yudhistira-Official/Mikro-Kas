import { useCallback, useEffect, useRef, useState } from "react";
import { useNavigate } from "react-router-dom";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "../utils/ipc";
import { useToast } from "../hooks/useToast";
import { PageShell, DataPanel, InfoNote, StatusBadge } from "../components/PageKit";
import { snoozeVersion } from "../utils/updateSnooze";

// Android WebView melaporkan "Android" di user agent; platform dari
// get_app_version() menjadi sumber kedua bila UA tidak informatif.
const UA_ANDROID = typeof navigator !== "undefined" && /android/i.test(navigator.userAgent || "");

function formatBytes(bytes) {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 MB";
  const mb = bytes / (1024 * 1024);
  if (mb < 1) return `${Math.max(1, Math.round(bytes / 1024))} KB`;
  return `${mb.toFixed(1)} MB`;
}

function formatRelative(value) {
  if (!value) return "Belum diperiksa";
  const then = Date.parse(value);
  if (!Number.isFinite(then)) return "Belum diperiksa";
  const diff = Date.now() - then;
  if (diff < 60_000) return "Baru saja";
  const minutes = Math.floor(diff / 60_000);
  if (minutes < 60) return `${minutes} menit lalu`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours} jam lalu`;
  const days = Math.floor(hours / 24);
  if (days < 30) return `${days} hari lalu`;
  return new Date(then).toLocaleDateString("id-ID", { day: "2-digit", month: "short", year: "numeric" });
}

function formatDate(value) {
  if (!value) return "";
  const then = Date.parse(value);
  if (!Number.isFinite(then)) return "";
  return new Date(then).toLocaleDateString("id-ID", { day: "2-digit", month: "long", year: "numeric" });
}

function statusOf({ checking, result }) {
  if (checking) return { label: "Memeriksa…", tone: "neutral" };
  if (result?.error) return { label: "Gagal memeriksa", tone: "danger" };
  if (result?.available) return { label: "Update tersedia", tone: "warning" };
  if (result) return { label: "Terbaru", tone: "success" };
  return { label: "Belum diperiksa", tone: "neutral" };
}

const LAN_STATUS = {
  match: { label: "Versi sama", tone: "success" },
  mismatch: { label: "Versi berbeda", tone: "warning" },
  unreachable: { label: "Server tidak terjangkau", tone: "danger" },
  not_lan: { label: "Bukan mode LAN", tone: "neutral" },
};

// Kegagalan IPC yang menandakan kanal ditutup (proses installer sudah jalan),
// bukan Err sungguhan seperti signature invalid atau izin ditolak.
function looksLikeIpcTeardown(err) {
  const message = String(err?.message || err || "").toLowerCase();
  if (!message) return true;
  return /(channel|ipc|closed|disconnect|connection|broken pipe|failed to fetch|network error|not connected)/.test(message);
}

/**
 * AppUpdate — periksa & pasang versi terbaru dari GitHub Releases.
 * Auto-check berkala berjalan di Rust; halaman ini memeriksa manual.
 */
export default function AppUpdate() {
  const navigate = useNavigate();
  const { addToast } = useToast();
  const [appInfo, setAppInfo] = useState(null);
  const [config, setConfig] = useState(null);
  const [result, setResult] = useState(null);
  const [checking, setChecking] = useState(false);
  const [phase, setPhase] = useState(null); // "downloading" | "installing" | null
  const [progress, setProgress] = useState({ downloaded: 0, total: null });
  const [installing, setInstalling] = useState(false);
  const [showConfirm, setShowConfirm] = useState(false);
  const [guard, setGuard] = useState({ shiftOpen: 0, pendingCount: 0, failedCount: 0, clients: 0 });
  const [syncing, setSyncing] = useState(false);
  const [lanInfo, setLanInfo] = useState(null);
  const [lanLoading, setLanLoading] = useState(false);
  const phaseRef = useRef(null);
  const autoCheckedRef = useRef(false);

  const platformName = String(appInfo?.platform || "").toLowerCase();
  const isAndroid = UA_ANDROID || platformName.startsWith("android");
  const mode = config?.mode || "standalone";
  const isLan = mode === "client_pc" || mode === "server";
  const busy = phase !== null || installing;
  const canInstall = !isAndroid;
  const status = statusOf({ checking, result });
  const latestVersion = result?.latest_version || "";
  const notes = result?.body || "";
  const notesLong = notes.length > 600;

  const runCheck = useCallback(async (silent = false) => {
    setChecking(true);
    try {
      const next = await invoke("check_app_update");
      setResult(next);
      if (!silent) {
        if (next?.error) addToast(next.error, "error");
        else if (next?.available) addToast(`Versi ${next.latest_version || "baru"} tersedia`, "info");
        else addToast("Aplikasi sudah versi terbaru", "success");
      }
    } catch (err) {
      const message = String(err?.message || err);
      setResult((prev) => ({
        ...(prev || {}),
        available: false,
        error: message,
        checked_at: new Date().toISOString(),
      }));
      if (!silent) addToast(`Gagal memeriksa update: ${message}`, "error");
    } finally {
      setChecking(false);
    }
  }, [addToast]);

  // Data awal: versi terpasang, mode runtime, dan hasil cek terakhir dari Rust.
  useEffect(() => {
    let alive = true;
    (async () => {
      try {
        const info = await invoke("get_app_version");
        if (alive) setAppInfo(info);
      } catch { /* backend lama / belum siap */ }
      try {
        const cfg = await invoke("get_runtime_config");
        if (alive) setConfig(cfg);
      } catch { /* mode default standalone */ }
      let stored = null;
      try {
        stored = await invoke("get_update_state");
      } catch { /* belum ada hasil */ }
      if (!alive) return;
      if (stored) {
        setResult(stored);
      } else if (!autoCheckedRef.current) {
        autoCheckedRef.current = true;
        void runCheck(true);
      }
    })();
    return () => { alive = false; };
  }, [runCheck]);

  // Event progres unduhan/instalasi dari Rust.
  useEffect(() => {
    let unlisten = null;
    listen("update-progress", (event) => {
      const payload = event.payload || {};
      const nextPhase = payload.phase === "installing" ? "installing" : "downloading";
      phaseRef.current = nextPhase;
      setPhase(nextPhase);
      const downloaded = Number(payload.downloaded) || 0;
      const total = payload.total === null || payload.total === undefined ? null : Number(payload.total) || null;
      setProgress({ downloaded, total });
    }).then((fn) => { unlisten = fn; }).catch(() => {});
    return () => { if (unlisten) unlisten(); };
  }, []);

  const loadLanInfo = useCallback(async () => {
    setLanLoading(true);
    try {
      const info = await invoke("get_lan_version_info");
      setLanInfo(info);
    } catch (err) {
      setLanInfo({ match_status: "unreachable", server_version: null, error: String(err?.message || err) });
    } finally {
      setLanLoading(false);
    }
  }, []);

  useEffect(() => {
    if (!isLan) return;
    void loadLanInfo();
  }, [isLan, loadLanInfo]);

  // Kumpulkan risiko sebelum unduh: shift terbuka, antrean offline, klien WS.
  const collectGuard = useCallback(async () => {
    let shifts = [];
    try {
      shifts = await invoke("list_shift", { statusFilter: "open" });
    } catch { shifts = []; }
    let queue = { pending_count: 0, failed_count: 0 };
    if (mode === "client_pc") {
      try { queue = await invoke("get_offline_queue_status") || queue; } catch { /* abaikan */ }
    }
    let clients = 0;
    if (mode === "server") {
      try {
        const srv = await invoke("get_lan_server_status");
        clients = Number(srv?.connected_ws_clients) || 0;
      } catch { /* abaikan */ }
    }
    return {
      shiftOpen: Array.isArray(shifts) ? shifts.length : 0,
      pendingCount: Number(queue?.pending_count) || 0,
      failedCount: Number(queue?.failed_count) || 0,
      clients,
    };
  }, [mode]);

  const startInstall = useCallback(async () => {
    if (!canInstall || busy) return;
    setShowConfirm(false);
    setInstalling(true);
    setPhase("downloading");
    phaseRef.current = "downloading";
    setProgress({ downloaded: 0, total: null });
    try {
      await invoke("install_app_update");
      // Linux (AppImage/deb/rpm) & macOS: install selesai, minta restart.
      setPhase("installing");
      phaseRef.current = "installing";
      try {
        await invoke("restart_app");
      } catch { /* aplikasi mungkin sudah menutup proses */ }
    } catch (err) {
      // Windows mengakhiri proses installer: putus IPC setelah fase
      // "installing" adalah sukses, bukan kegagalan. Err yang jelas
      // (signature/izin) tetap ditampilkan sebagai error.
      if (phaseRef.current === "installing" && looksLikeIpcTeardown(err)) {
        addToast("Instalasi berjalan. Aplikasi akan terbuka kembali otomatis.", "success");
        return;
      }
      setPhase(null);
      phaseRef.current = null;
      setInstalling(false);
      addToast(`Gagal memasang update: ${String(err?.message || err)}`, "error");
    }
  }, [addToast, busy, canInstall]);

  const handleUpdateClick = useCallback(async () => {
    if (!canInstall || busy) return;
    if (!result?.available) {
      addToast("Belum ada update yang bisa dipasang. Periksa dulu.", "info");
      return;
    }
    const next = await collectGuard();
    setGuard(next);
    if (next.shiftOpen > 0 || next.pendingCount > 0 || next.clients > 0) {
      setShowConfirm(true);
      return;
    }
    await startInstall();
  }, [addToast, busy, canInstall, collectGuard, result?.available, startInstall]);

  const handleSyncFirst = async () => {
    setSyncing(true);
    try {
      const res = await invoke("trigger_offline_sync");
      addToast(`Sinkronisasi selesai: ${res?.synced ?? 0} terkirim, ${res?.remaining ?? 0} tersisa`, (res?.failed ?? 0) > 0 ? "warning" : "success");
      setGuard(await collectGuard());
    } catch (err) {
      addToast(`Gagal sinkronisasi: ${String(err?.message || err)}`, "error");
    } finally {
      setSyncing(false);
    }
  };

  const handleLater = () => {
    if (!latestVersion) return;
    snoozeVersion(latestVersion);
    addToast("Diingatkan lagi besok", "info");
    navigate("/sistem");
  };

  const percent = progress.total ? Math.min(100, Math.floor((progress.downloaded / progress.total) * 100)) : null;
  const progressText = phase === "installing"
    ? "Memverifikasi & menginstal…"
    : progress.total
      ? `${formatBytes(progress.downloaded)} / ${formatBytes(progress.total)} (${percent}%)`
      : `${formatBytes(progress.downloaded)} terunduh`;
  const lanStatus = LAN_STATUS[lanInfo?.match_status] || LAN_STATUS.not_lan;

  return (
    <PageShell
      eyebrow="PENGATURAN"
      title="Update Aplikasi"
      description="Periksa versi terbaru MikroKas dari GitHub dan pasang saat toko tidak sedang melayani transaksi."
    >
      {isAndroid && (
        <InfoNote icon="android">
          Update otomatis belum tersedia di Android; periksa versi di sini, lalu pasang APK terbaru secara manual.
        </InfoNote>
      )}

      <DataPanel isEmpty={false}>
        <div className="update-body">
          <section className="update-card" aria-labelledby="update-version-title">
            <div className="update-card__header">
              <h2 id="update-version-title" className="update-card__title">Versi Aplikasi</h2>
              <StatusBadge label={status.label} tone={status.tone} />
            </div>

            <div className="update-version-grid">
              <div className="update-version-item">
                <span className="update-version-item__label">Versi terpasang</span>
                <span className="update-version-item__value">{appInfo?.version || result?.current_version || "—"}</span>
              </div>
              <div className="update-version-item">
                <span className="update-version-item__label">Versi terbaru</span>
                <span className="update-version-item__value">{latestVersion || "—"}</span>
              </div>
              <div className="update-version-item">
                <span className="update-version-item__label">Terakhir diperiksa</span>
                <span className="update-version-item__value">{formatRelative(result?.checked_at)}</span>
              </div>
              <div className="update-version-item">
                <span className="update-version-item__label">Platform</span>
                <span className="update-version-item__value">{appInfo?.platform || result?.target || "—"}</span>
              </div>
            </div>

            {result?.error && (
              <div className="update-error" role="alert">
                <span className="material-symbols-outlined" aria-hidden="true">error</span>
                <span>{result.error}</span>
              </div>
            )}

            <div className="update-actions">
              <button
                type="button"
                className="btn-secondary"
                onClick={() => runCheck(false)}
                disabled={checking || busy}
              >
                <span className="material-symbols-outlined" aria-hidden="true">refresh</span>
                {checking ? "Memeriksa…" : result?.error ? "Coba Lagi" : "Check for Update"}
              </button>
              <button
                type="button"
                className="btn-primary"
                onClick={handleUpdateClick}
                disabled={!canInstall || !result?.available || busy}
                title={isAndroid ? "Update otomatis belum tersedia di Android" : undefined}
              >
                <span className="material-symbols-outlined" aria-hidden="true">system_update</span>
                Update &amp; Restart
              </button>
              {result?.available && (
                <button
                  type="button"
                  className="btn-secondary"
                  onClick={handleLater}
                  disabled={!canInstall || busy}
                >
                  Later
                </button>
              )}
            </div>

            {phase && (
              <div className="update-progress" role="status" aria-live="polite">
                <progress
                  className="update-progress__bar"
                  max={100}
                  value={percent === null ? undefined : percent}
                  aria-label="Progres unduhan update"
                />
                <span className="update-progress__text">{progressText}</span>
              </div>
            )}
          </section>

          <section className="update-card" aria-labelledby="update-notes-title">
            <div className="update-card__header">
              <h2 id="update-notes-title" className="update-card__title">Catatan Rilis</h2>
              {result?.date && <span className="update-notes-date">Dirilis {formatDate(result.date)}</span>}
            </div>
            {notes ? (
              notesLong ? (
                <details className="update-notes-details">
                  <summary>Lihat catatan rilis lengkap</summary>
                  <pre className="update-notes">{notes}</pre>
                </details>
              ) : (
                <pre className="update-notes">{notes}</pre>
              )
            ) : (
              <p className="update-notes-empty">
                {result?.available ? "Catatan rilis tidak disertakan pada manifest ini." : "Belum ada catatan rilis untuk ditampilkan."}
              </p>
            )}
          </section>

          {isLan && (
            <section className="update-card" aria-labelledby="update-lan-title">
              <div className="update-card__header">
                <h2 id="update-lan-title" className="update-card__title">Kesamaan Versi Jaringan</h2>
                <StatusBadge label={lanStatus.label} tone={lanStatus.tone} />
              </div>
              {lanInfo?.match_status === "mismatch" ? (
                <p className="update-lan-warning">
                  Server v{lanInfo.server_version || "?"}, perangkat ini v{lanInfo.local_version || appInfo?.version || "?"}. Samakan versi agar transaksi &amp; sinkronisasi tetap cocok.
                </p>
              ) : lanInfo?.match_status === "match" ? (
                <p className="update-lan-ok">
                  Server v{lanInfo.server_version || "?"} &middot; perangkat ini v{lanInfo.local_version || appInfo?.version || "?"}.
                </p>
              ) : lanInfo?.match_status === "unreachable" ? (
                <p className="update-lan-warning">Server tidak terjangkau. Periksa koneksi jaringan lalu periksa ulang.</p>
              ) : (
                <p className="update-notes-empty">
                  {mode === "server" ? "Mode Server memakai versi perangkat ini sebagai acuan seluruh toko." : "Perbandingan versi hanya tersedia untuk perangkat Client LAN."}
                </p>
              )}
              <div className="update-lan-row">
                <button
                  type="button"
                  className="btn-secondary"
                  onClick={loadLanInfo}
                  disabled={lanLoading}
                >
                  <span className="material-symbols-outlined" aria-hidden="true">sync</span>
                  {lanLoading ? "Memeriksa…" : "Periksa Ulang"}
                </button>
                {lanInfo?.server_ip && <span className="update-notes-empty">Server: {lanInfo.server_ip}</span>}
              </div>
            </section>
          )}
        </div>
      </DataPanel>

      {showConfirm && (
        <div className="modal-overlay" onClick={() => setShowConfirm(false)}>
          <div
            className="modal-content update-modal"
            role="dialog"
            aria-modal="true"
            aria-labelledby="update-confirm-title"
            onClick={(event) => event.stopPropagation()}
          >
            <h2 id="update-confirm-title" className="text-headline-md">Konfirmasi Update</h2>
            <p className="text-body-md" style={{ marginTop: 6, color: "var(--color-text-secondary)" }}>
              Aplikasi akan ditutup sementara untuk memasang versi {latestVersion || "terbaru"}. Pastikan tidak ada transaksi yang sedang berjalan.
            </p>
            <ul className="update-modal__list">
              {guard.shiftOpen > 0 && (
                <li className="update-modal__item">
                  <span className="material-symbols-outlined" aria-hidden="true">schedule</span>
                  <span>Shift masih terbuka ({guard.shiftOpen} shift). Update akan menutup aplikasi. Lanjutkan?</span>
                </li>
              )}
              {guard.pendingCount > 0 && (
                <li className="update-modal__item">
                  <span className="material-symbols-outlined" aria-hidden="true">cloud_off</span>
                  <span>Ada {guard.pendingCount} transaksi belum tersinkron. Update sekarang berisiko menunda sinkronisasi.</span>
                </li>
              )}
              {guard.clients > 0 && (
                <li className="update-modal__item">
                  <span className="material-symbols-outlined" aria-hidden="true">devices</span>
                  <span>{guard.clients} klien terhubung akan terputus sementara.</span>
                </li>
              )}
            </ul>
            <div className="update-modal__actions">
              {guard.pendingCount > 0 && (
                <button type="button" className="btn-secondary" onClick={handleSyncFirst} disabled={syncing}>
                  {syncing ? "Menyinkronkan…" : "Sinkronkan Dulu"}
                </button>
              )}
              <button type="button" className="btn-secondary" onClick={() => setShowConfirm(false)}>
                Batal
              </button>
              <button type="button" className="btn-primary" onClick={startInstall}>
                Lanjutkan Update
              </button>
            </div>
          </div>
        </div>
      )}
    </PageShell>
  );
}
