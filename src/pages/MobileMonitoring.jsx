import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useSearchParams } from "react-router-dom";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "../utils/ipc";
import { useToast } from "../hooks/useToast";

/** Format angka rupiah tanpa desimal untuk tampilan monitoring. */
const rupiah = (n) => `Rp ${Number(n || 0).toLocaleString("id-ID")}`;

/** Tanggal hari ini dalam format ISO `YYYY-MM-DD` untuk filter tanggal. */
function todayIsoDate() {
  const d = new Date();
  const y = d.getFullYear();
  const m = String(d.getMonth() + 1).padStart(2, "0");
  const day = String(d.getDate()).padStart(2, "0");
  return `${y}-${m}-${day}`;
}

/** Ubah ISO date menjadi label panjang berbahasa Indonesia (mis. "Selasa, 14 Mei 2024"). */
function formatTanggalPanjang(iso) {
  if (!iso) return "";
  const d = new Date(`${iso}T00:00:00`);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleDateString("id-ID", {
    weekday: "long",
    day: "numeric",
    month: "long",
    year: "numeric",
  });
}

/** Elemen yang dapat menerima fokus untuk focus trap dialog detail transaksi. */
const FOCUSABLE_SELECTOR = [
  "button:not([disabled])",
  "[href]",
  "input:not([disabled])",
  "select:not([disabled])",
  "textarea:not([disabled])",
  '[tabindex]:not([tabindex="-1"])',
].join(",");

/**
 * Dashboard monitoring Android untuk MikroKas.
 *
 * Menampilkan 7 state eksplisit: initial_loading, live_ws, ws_degraded_polling,
 * empty_transactions, empty_stock, transaction_detail_modal, server_tab_actions.
 * Semua data berasal dari IPC Tauri yang sama; tidak ada aset jaringan eksternal.
 *
 * Props:
 * - `runtimeConfig`: konfigurasi runtime (server_ip, server_port, paired_server_name).
 * - `onForceLogout`: dipanggil saat Server mencabut akses perangkat.
 * - `onOpenMobilePairing`: membuka ulang alur Scan QR.
 *
 * Side effects: memanggil IPC monitoring, berlangganan event `lan-event` dan
 * `lan-ws-status`, serta polling 15 detik saat WebSocket tidak terhubung.
 */
/** Tab monitoring yang sah; `?tab=` tak dikenal jatuh ke "ringkasan". */
const VALID_TABS = ["ringkasan", "riwayat", "stok", "server"];

export default function MobileMonitoring({ runtimeConfig, onForceLogout, onOpenMobilePairing }) {
  const { addToast } = useToast();
  const [searchParams, setSearchParams] = useSearchParams();
  const rawTab = searchParams.get("tab");
  const activeTab = VALID_TABS.includes(rawTab) ? rawTab : "ringkasan";

  const onForceLogoutRef = useRef(onForceLogout);
  useEffect(() => {
    onForceLogoutRef.current = onForceLogout;
  }, [onForceLogout]);

  const [wsStatus, setWsStatus] = useState("connecting");
  const [tanggal, setTanggal] = useState(todayIsoDate);
  const [kasirFilter, setKasirFilter] = useState("semua");
  const [summary, setSummary] = useState(null);
  const [transactions, setTransactions] = useState([]);
  const [lowStock, setLowStock] = useState([]);
  const [stockFilter, setStockFilter] = useState("semua");
  const [selectedTx, setSelectedTx] = useState(null);
  const [loading, setLoading] = useState(true);
  const [lastUpdated, setLastUpdated] = useState(null);
  const [confirmDisconnect, setConfirmDisconnect] = useState(false);

  const loadDataRef = useRef(null);

  /**
   * Ambil ringkasan, daftar transaksi, dan stok menipis dari Server.
   *
   * Side effects: memperbarui state ringkasan/transaksi/stok dan `lastUpdated`;
   * menampilkan toast error bila IPC gagal.
   */
  const loadData = useCallback(async () => {
    try {
      const [sum, txs, stk] = await Promise.all([
        invoke("fetch_monitoring_summary", { tanggal }),
        invoke("fetch_monitoring_transactions", { tanggal, kasirId: null }),
        invoke("fetch_monitoring_low_stock"),
      ]);
      setSummary(sum);
      setTransactions(txs?.items || []);
      setLowStock(Array.isArray(stk) ? stk : []);
      setLastUpdated(new Date());
    } catch (err) {
      addToast(`Gagal memuat monitoring: ${err}`, "error");
    } finally {
      setLoading(false);
    }
  }, [addToast, tanggal]);

  useEffect(() => {
    loadDataRef.current = loadData;
  }, [loadData]);

  useEffect(() => {
    loadData();
  }, [loadData]);

  useEffect(() => {
    invoke("connect_monitoring_ws").catch(() => {});

    let unlistenEvent = null;
    let unlistenWs = null;

    listen("lan-event", (event) => {
      const payload = event.payload;
      if (payload?.type === "transaction.created" || payload?.type === "stock.updated") {
        loadDataRef.current?.();
      }
    }).then((fn) => {
      unlistenEvent = fn;
    }).catch(() => {});

    listen("lan-ws-status", (event) => {
      const st = event.payload?.status || "disconnected";
      setWsStatus(st);
      if (st === "unauthorized") {
        addToast("Akses perangkat dicabut oleh Server", "error");
        onForceLogoutRef.current?.();
      }
    }).then((fn) => {
      unlistenWs = fn;
    }).catch(() => {});

    return () => {
      if (unlistenEvent) unlistenEvent();
      if (unlistenWs) unlistenWs();
      invoke("disconnect_monitoring_ws").catch(() => {});
    };
  }, [addToast]);

  useEffect(() => {
    if (wsStatus === "connected") return undefined;
    const timer = setInterval(() => {
      loadData();
    }, 15000);
    return () => clearInterval(timer);
  }, [wsStatus, loadData]);

  /**
   * Muat detail satu transaksi lalu buka bottom-sheet detail.
   *
   * @param {number} id - ID transaksi.
   * Side effects: mengisi `selectedTx` atau menampilkan toast error.
   */
  const openDetail = async (id) => {
    try {
      const detail = await invoke("fetch_monitoring_transaction_detail", { transaksiId: id });
      setSelectedTx(detail);
    } catch (err) {
      addToast(`Gagal memuat detail: ${err}`, "error");
    }
  };

  /**
   * Putuskan koneksi ke Server Kasir setelah konfirmasi inline.
   *
   * Side effects: memanggil `disconnect_lan_server`, memicu event
   * `runtime-config-changed`, menutup dialog konfirmasi, dan menampilkan toast.
   */
  const handleDisconnect = async () => {
    try {
      await invoke("disconnect_lan_server");
      window.dispatchEvent(new Event("runtime-config-changed"));
      addToast("Koneksi server diputus", "info");
      setConfirmDisconnect(false);
    } catch (err) {
      addToast(`Gagal memutus koneksi: ${err}`, "error");
    }
  };

  const uniqueKasirs = useMemo(() => {
    const names = new Set();
    transactions.forEach((tx) => {
      if (tx.kasir_nama) names.add(tx.kasir_nama);
    });
    return Array.from(names);
  }, [transactions]);

  const filteredTransactions = useMemo(() => {
    if (kasirFilter === "semua") return transactions;
    return transactions.filter((tx) => tx.kasir_nama === kasirFilter);
  }, [transactions, kasirFilter]);

  const filteredStock = useMemo(() => {
    return lowStock.filter((item) => {
      if (stockFilter === "habis") return item.stok <= 0;
      if (stockFilter === "menipis") return item.stok > 0;
      return true;
    });
  }, [lowStock, stockFilter]);

  const totalPenjualan = summary?.total_penjualan || 0;
  const jumlahTransaksi = summary?.jumlah_transaksi || 0;
  const rataRata = jumlahTransaksi > 0 ? Math.round(totalPenjualan / jumlahTransaksi) : 0;
  const metodeBayar = summary?.metode_bayar || [];

  const wsConnected = wsStatus === "connected";
  const wsConnecting = wsStatus === "connecting";
  const statusVariant = wsConnected ? "live" : wsConnecting ? "connecting" : "degraded";
  const statusLabel = wsConnected
    ? "Terhubung Langsung"
    : wsConnecting
      ? "Menghubungkan…"
      : "Mode Polling 15 dtk";
  const bannerText = wsConnecting
    ? "Menghubungkan ke Server — data diperbarui otomatis tiap 15 detik."
    : "Koneksi langsung terputus — memperbarui otomatis tiap 15 detik.";
  const modeKoneksi = wsConnected ? "WebSocket (langsung)" : "Polling 15 detik";
  const alamatServer = `${runtimeConfig?.server_ip || "-"}:${runtimeConfig?.server_port || 8080}`;
  const isHttpsEndpoint = /^https:\/\//i.test(runtimeConfig?.active_endpoint_url || "");
  const connectionBadge = isHttpsEndpoint ? "Online HTTPS" : "LAN";

  // --- A11y bottom-sheet detail: focus awal, Tab trap, Escape, dan restore fokus ---
  const sheetRef = useRef(null);
  const sheetCloseRef = useRef(null);
  const lastFocusedRef = useRef(null);

  useEffect(() => {
    if (!selectedTx) return undefined;
    lastFocusedRef.current = document.activeElement;
    const timer = window.setTimeout(() => sheetCloseRef.current?.focus(), 0);

    const handleKeyDown = (event) => {
      if (event.key === "Escape") {
        event.preventDefault();
        setSelectedTx(null);
        return;
      }
      if (event.key !== "Tab") return;
      const root = sheetRef.current;
      if (!root) return;
      const nodes = Array.from(root.querySelectorAll(FOCUSABLE_SELECTOR)).filter(
        (node) => node.getClientRects().length > 0,
      );
      if (nodes.length === 0) return;
      const first = nodes[0];
      const last = nodes[nodes.length - 1];
      const active = document.activeElement;
      if (!root.contains(active)) {
        event.preventDefault();
        (event.shiftKey ? last : first).focus();
        return;
      }
      if (event.shiftKey && active === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && active === last) {
        event.preventDefault();
        first.focus();
      }
    };

    document.addEventListener("keydown", handleKeyDown, true);
    return () => {
      window.clearTimeout(timer);
      document.removeEventListener("keydown", handleKeyDown, true);
      const previous = lastFocusedRef.current;
      if (previous instanceof HTMLElement && typeof previous.focus === "function") {
        previous.focus();
      }
    };
  }, [selectedTx]);

  // --- Modal konfirmasi putus koneksi: Escape + Tab trap + fokus awal + restore ---
  const confirmDialogRef = useRef(null);
  const confirmCancelRef = useRef(null);
  const confirmLastFocusedRef = useRef(null);
  const disconnectTriggerRef = useRef(null);
  useEffect(() => {
    if (!confirmDisconnect) return undefined;
    confirmLastFocusedRef.current = document.activeElement;
    const timer = window.setTimeout(() => confirmCancelRef.current?.focus(), 0);

    const handleKeyDown = (event) => {
      if (event.key === "Escape") {
        event.preventDefault();
        setConfirmDisconnect(false);
        return;
      }
      if (event.key !== "Tab") return;
      const root = confirmDialogRef.current;
      if (!root) return;
      const nodes = Array.from(root.querySelectorAll(FOCUSABLE_SELECTOR)).filter(
        (node) => node.getClientRects().length > 0,
      );
      if (nodes.length === 0) return;
      const first = nodes[0];
      const last = nodes[nodes.length - 1];
      const active = document.activeElement;
      if (!root.contains(active)) {
        event.preventDefault();
        (event.shiftKey ? last : first).focus();
        return;
      }
      if (event.shiftKey && active === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && active === last) {
        event.preventDefault();
        first.focus();
      }
    };

    document.addEventListener("keydown", handleKeyDown, true);
    return () => {
      window.clearTimeout(timer);
      document.removeEventListener("keydown", handleKeyDown, true);
      const previous = confirmLastFocusedRef.current;
      const trigger = disconnectTriggerRef.current;
      const target = trigger instanceof HTMLElement ? trigger : previous;
      if (target instanceof HTMLElement && typeof target.focus === "function") {
        target.focus();
      }
    };
  }, [confirmDisconnect]);

  return (
    <div className="monitoring-page">
      <div className="monitoring-topbar">
        <span
          className={`monitoring-status-pill monitoring-status-pill--${statusVariant}`}
          role="status"
          aria-live="polite"
        >
          <span className="monitoring-status-dot" aria-hidden="true" />
          {statusLabel}
        </span>
        <span className={`monitoring-connection-badge lan-badge ${isHttpsEndpoint ? "lan-badge--success" : "lan-badge--info"}`}>
          {connectionBadge}
        </span>
        <div className="monitoring-topbar__actions">
          {(activeTab === "ringkasan" || activeTab === "riwayat") && (
            <input
              type="date"
              className="input-field monitoring-date-input"
              value={tanggal}
              onChange={(e) => setTanggal(e.target.value || todayIsoDate())}
              aria-label="Filter tanggal"
            />
          )}
          <button
            type="button"
            className="btn-secondary monitoring-refresh-btn"
            onClick={loadData}
            aria-label="Muat ulang data monitoring"
          >
            <span className="material-symbols-outlined" aria-hidden="true">refresh</span>
            Muat
          </button>
        </div>
      </div>

      {!wsConnected && (
        <div
          className="monitoring-banner monitoring-banner--degraded"
          role={wsConnecting ? "status" : "alert"}
        >
          <p className="monitoring-banner__text">
            <span className="material-symbols-outlined" aria-hidden="true">cloud_off</span>
            {bannerText}
          </p>
          <button type="button" className="monitoring-banner__action" onClick={loadData}>
            Perbarui Sekarang
          </button>
        </div>
      )}

      {loading ? (
        <div
          className="monitoring-skeleton"
          role="status"
          aria-busy="true"
          aria-label="Memuat data monitoring"
        >
          <div className="monitoring-skeleton__card monitoring-skeleton__card--hero" />
          <div className="monitoring-skeleton__grid">
            <div className="monitoring-skeleton__card monitoring-skeleton__card--stat" />
            <div className="monitoring-skeleton__card monitoring-skeleton__card--stat" />
          </div>
          <div className="monitoring-skeleton__card monitoring-skeleton__card--row" />
          <div className="monitoring-skeleton__card monitoring-skeleton__card--row" />
          <div className="monitoring-skeleton__card monitoring-skeleton__card--row" />
        </div>
      ) : (
        <>
          {activeTab === "ringkasan" && (
            <section className="monitoring-section monitoring-section--ringkasan" aria-label="Ringkasan penjualan">
              <div className="monitoring-hero">
                <span className="monitoring-hero__label">Omzet Hari Ini</span>
                <strong className="monitoring-hero__value">{rupiah(totalPenjualan)}</strong>
              </div>

              {/* Empat metrik padat dalam grid 2×2; angka memakai tabular-nums. */}
              <div className="monitoring-kpi-grid">
                <div className="monitoring-kpi">
                  <span>Transaksi</span>
                  <strong>{jumlahTransaksi}</strong>
                </div>
                <div className="monitoring-kpi">
                  <span>Rata-rata / Struk</span>
                  <strong>{rupiah(rataRata)}</strong>
                </div>
                <div className="monitoring-kpi">
                  <span>Metode Bayar</span>
                  <strong>{metodeBayar.length}</strong>
                </div>
                <div className="monitoring-kpi">
                  <span>Stok Habis</span>
                  <strong>{summary?.out_of_stock_count || 0}</strong>
                </div>
              </div>

              {/* Ringkasan metode bayar satu baris pada HP; rincian tetap ada di layar lebar. */}
              {metodeBayar.length > 0 && (
                <div className="monitoring-method-strip">
                  {metodeBayar.slice(0, 3).map((m) => (
                    <span key={m.metode}>
                      {String(m.metode).toUpperCase()} {rupiah(m.total)}
                    </span>
                  ))}
                </div>
              )}

              <div className="monitoring-card monitoring-method-card">
                <h2 className="monitoring-card__title">Metode Pembayaran</h2>
                {metodeBayar.length === 0 ? (
                  <p className="monitoring-muted">Belum ada pembayaran tercatat hari ini.</p>
                ) : (
                  <div className="monitoring-list">
                    {metodeBayar.map((m) => (
                      <div key={m.metode} className="monitoring-kv-row">
                        <span className="monitoring-kv-row__label">
                          {String(m.metode).toUpperCase()} ({m.jumlah})
                        </span>
                        <strong className="monitoring-kv-row__value">{rupiah(m.total)}</strong>
                      </div>
                    ))}
                  </div>
                )}
              </div>

              <div className="monitoring-alert-grid">
                <button
                  type="button"
                  className="monitoring-alert-tile monitoring-alert-tile--warning"
                  onClick={() => setSearchParams({ tab: "stok" })}
                >
                  <span className="monitoring-alert-tile__label">Stok Menipis</span>
                  <strong className="monitoring-alert-tile__value">
                    {summary?.low_stock_count || 0}
                  </strong>
                </button>
                <button
                  type="button"
                  className="monitoring-alert-tile monitoring-alert-tile--danger"
                  onClick={() => setSearchParams({ tab: "stok" })}
                >
                  <span className="monitoring-alert-tile__label">Stok Habis</span>
                  <strong className="monitoring-alert-tile__value">
                    {summary?.out_of_stock_count || 0}
                  </strong>
                </button>
              </div>
            </section>
          )}

          {activeTab === "riwayat" && (
            <section className="monitoring-section monitoring-section--list" aria-label="Riwayat transaksi">
              {uniqueKasirs.length > 0 && (
                <div className="monitoring-list-header">
                  <select
                    className="input-field monitoring-kasir-filter"
                    value={kasirFilter}
                    onChange={(e) => setKasirFilter(e.target.value)}
                    aria-label="Filter kasir"
                  >
                    <option value="semua">Semua Kasir</option>
                    {uniqueKasirs.map((k) => (
                      <option key={k} value={k}>{k}</option>
                    ))}
                  </select>
                </div>
              )}

              <div className="monitoring-list-scroll">
                {filteredTransactions.length === 0 ? (
                  <div className="monitoring-empty" role="status">
                    <span className="material-symbols-outlined" aria-hidden="true">receipt_long</span>
                    <h2 className="monitoring-empty__title">Belum ada transaksi pada tanggal ini</h2>
                    <p className="monitoring-empty__text">
                      {formatTanggalPanjang(tanggal)}
                      {kasirFilter !== "semua" ? ` • Kasir: ${kasirFilter}` : ""}
                    </p>
                    <button type="button" className="btn-secondary monitoring-empty__cta" onClick={loadData}>
                      <span className="material-symbols-outlined" aria-hidden="true">refresh</span>
                      Perbarui
                    </button>
                  </div>
                ) : (
                  filteredTransactions.map((tx) => (
                    <button
                      key={tx.id}
                      type="button"
                      className="monitoring-tx-card"
                      onClick={() => openDetail(tx.id)}
                    >
                      <div className="monitoring-kv-row">
                        <strong className="monitoring-tx-card__no">#{tx.no_nota}</strong>
                        <strong className="monitoring-tx-card__total">{rupiah(tx.total)}</strong>
                      </div>
                      <div className="monitoring-tx-meta">
                        <span>{tx.kasir_nama || "Kasir"} • {String(tx.metode_bayar || "").toUpperCase()}</span>
                        {tx.stock_warning ? (
                          <span className="lan-badge lan-badge--warning">Stok Minus</span>
                        ) : null}
                      </div>
                    </button>
                  ))
                )}
              </div>
            </section>
          )}

          {activeTab === "stok" && (
            <section className="monitoring-section monitoring-section--list" aria-label="Stok menipis">
              <div className="monitoring-list-header">
                <h2 className="monitoring-section__title">Stok Menipis</h2>
                <div className="monitoring-filter-row" role="group" aria-label="Filter status stok">
                  {["semua", "menipis", "habis"].map((f) => (
                    <button
                      key={f}
                      type="button"
                      className={stockFilter === f ? "btn-primary" : "btn-secondary"}
                      onClick={() => setStockFilter(f)}
                      aria-pressed={stockFilter === f}
                    >
                      {f}
                    </button>
                  ))}
                </div>
              </div>

              <div className="monitoring-list-scroll">
                {lowStock.length === 0 ? (
                  <div className="monitoring-empty" role="status">
                    <span className="material-symbols-outlined" aria-hidden="true">inventory_2</span>
                    <h2 className="monitoring-empty__title">Semua stok aman</h2>
                    <p className="monitoring-empty__text">
                      Tidak ada produk yang menipis atau habis saat ini.
                    </p>
                  </div>
                ) : filteredStock.length === 0 ? (
                  <div className="monitoring-empty" role="status">
                    <span className="material-symbols-outlined" aria-hidden="true">filter_alt_off</span>
                    <h2 className="monitoring-empty__title">Tidak ada produk pada filter ini</h2>
                    <p className="monitoring-empty__text">
                      Tidak ada produk yang cocok dengan filter status saat ini.
                    </p>
                    <button
                      type="button"
                      className="btn-secondary monitoring-empty__cta"
                      onClick={() => setStockFilter("semua")}
                    >
                      Hapus filter
                    </button>
                  </div>
                ) : (
                  filteredStock.map((item) => (
                    <div key={item.id} className="monitoring-card">
                      <div className="monitoring-kv-row">
                        <strong className="monitoring-kv-row__label">{item.nama}</strong>
                        <span
                          className={`lan-badge ${item.stok <= 0 ? "lan-badge--danger" : "lan-badge--warning"}`}
                        >
                          {item.stok <= 0 ? "Habis" : `Sisa ${item.stok}`}
                        </span>
                      </div>
                      <span className="monitoring-muted">
                        SKU: {item.sku || "-"} • Min: {item.stok_minimum}
                      </span>
                    </div>
                  ))
                )}
              </div>
            </section>
          )}

          {activeTab === "server" && (
            <section className="monitoring-section monitoring-section--list" aria-label="Koneksi server">
              <div className="monitoring-list-scroll">
                <div className="monitoring-card">
                <h2 className="monitoring-card__title">Koneksi Server</h2>
                <div className="monitoring-kv-row">
                  <span className="monitoring-kv-row__label">Server Kasir</span>
                  <strong className="monitoring-kv-row__value">{runtimeConfig?.paired_server_name || "-"}</strong>
                </div>
                <div className="monitoring-kv-row">
                  <span className="monitoring-kv-row__label">Alamat</span>
                  <strong className="monitoring-kv-row__value">{alamatServer}</strong>
                </div>
                <div className="monitoring-kv-row">
                  <span className="monitoring-kv-row__label">Mode Koneksi</span>
                  <strong className="monitoring-kv-row__value">{modeKoneksi}</strong>
                </div>
                <div className="monitoring-kv-row">
                  <span className="monitoring-kv-row__label">Terakhir diperbarui</span>
                  <strong className="monitoring-kv-row__value">
                    {lastUpdated ? lastUpdated.toLocaleTimeString("id-ID") : "-"}
                  </strong>
                </div>

                <div className="monitoring-server-actions">
                  <button type="button" className="btn-primary" onClick={loadData}>
                    <span className="material-symbols-outlined" aria-hidden="true">refresh</span>
                    Perbarui Data
                  </button>
                  {onOpenMobilePairing && (
                    <button type="button" className="btn-secondary" onClick={onOpenMobilePairing}>
                      <span className="material-symbols-outlined" aria-hidden="true">qr_code_scanner</span>
                      Scan QR Ulang
                    </button>
                  )}
                  <button
                    ref={disconnectTriggerRef}
                    type="button"
                    className="monitoring-btn-danger"
                    onClick={() => setConfirmDisconnect(true)}
                  >
                    <span className="material-symbols-outlined" aria-hidden="true">link_off</span>
                    Putuskan Koneksi
                  </button>
                  {onForceLogout && (
                    <button type="button" className="btn-secondary" onClick={onForceLogout}>
                      Keluar
                    </button>
                  )}
                </div>
              </div>
              </div>
            </section>
          )}
        </>
      )}

      {confirmDisconnect && (
        <div
          className="monitoring-modal-overlay"
          onClick={() => setConfirmDisconnect(false)}
        >
          <div
            className="monitoring-sheet monitoring-sheet--confirm"
            ref={confirmDialogRef}
            role="alertdialog"
            aria-modal="true"
            aria-labelledby="monitoring-confirm-title"
            aria-describedby="monitoring-confirm-text"
            onClick={(e) => e.stopPropagation()}
          >
            <h2 id="monitoring-confirm-title" className="monitoring-confirm__title">
              Putuskan koneksi ke Server Kasir?
            </h2>
            <p id="monitoring-confirm-text" className="monitoring-confirm__text">
              Data monitoring akan berhenti diperbarui sampai Anda memindai QR lagi.
            </p>
            <div className="monitoring-confirm__actions">
              <button
                ref={confirmCancelRef}
                type="button"
                className="btn-secondary"
                onClick={() => setConfirmDisconnect(false)}
              >
                Batal
              </button>
              <button type="button" className="monitoring-btn-danger" onClick={handleDisconnect}>
                Ya, Putuskan
              </button>
            </div>
          </div>
        </div>
      )}

      {selectedTx && (
        <div className="monitoring-modal-overlay" onClick={() => setSelectedTx(null)}>
          <div
            className="monitoring-sheet"
            ref={sheetRef}
            role="dialog"
            aria-modal="true"
            aria-labelledby="monitoring-detail-title"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="monitoring-sheet__header">
              <h2 id="monitoring-detail-title" className="monitoring-sheet__title">
                Detail Nota #{selectedTx.header?.no_nota}
              </h2>
              <button
                ref={sheetCloseRef}
                type="button"
                className="monitoring-sheet__close"
                onClick={() => setSelectedTx(null)}
                aria-label="Tutup detail nota"
              >
                <span className="material-symbols-outlined" aria-hidden="true">close</span>
              </button>
            </div>

            <div className="monitoring-sheet__body">
              <div className="monitoring-kv-row">
                <span className="monitoring-kv-row__label">Kasir</span>
                <strong className="monitoring-kv-row__value">{selectedTx.header?.kasir_nama || "-"}</strong>
              </div>
              <div className="monitoring-kv-row">
                <span className="monitoring-kv-row__label">Waktu</span>
                <strong className="monitoring-kv-row__value">{selectedTx.header?.created_at || "-"}</strong>
              </div>
              <div className="monitoring-kv-row">
                <span className="monitoring-kv-row__label">Metode Bayar</span>
                <strong className="monitoring-kv-row__value">
                  {String(selectedTx.header?.metode_bayar || "-").toUpperCase()}
                </strong>
              </div>
              <div className="monitoring-kv-row">
                <span className="monitoring-kv-row__label">Perangkat</span>
                <strong className="monitoring-kv-row__value">
                  {selectedTx.header?.source_device_id || "Server"}
                </strong>
              </div>
              {selectedTx.header?.stock_warning ? (
                <div className="monitoring-kv-row">
                  <span className="monitoring-kv-row__label">Status Stok</span>
                  <span className="lan-badge lan-badge--warning">Stok Minus</span>
                </div>
              ) : null}

              <div className="monitoring-sheet__divider" aria-hidden="true" />

              <div className="monitoring-sheet__items">
                {(selectedTx.items || []).map((it) => (
                  <div key={it.id} className="monitoring-item-row">
                    <span>{it.qty}x {it.produk_nama}</span>
                    <strong>{rupiah(it.subtotal)}</strong>
                  </div>
                ))}
              </div>

              <div className="monitoring-sheet__divider" aria-hidden="true" />

              <div className="monitoring-sheet__total">
                <span>Total</span>
                <strong>{rupiah(selectedTx.header?.total || 0)}</strong>
              </div>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
