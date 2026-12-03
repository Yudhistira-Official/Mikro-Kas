import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useSearchParams } from "react-router-dom";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "../utils/ipc";
import { useToast } from "../hooks/useToast";

const rupiah = (n) => `Rp ${Number(n || 0).toLocaleString("id-ID")}`;

function todayIsoDate() {
  const d = new Date();
  const y = d.getFullYear();
  const m = String(d.getMonth() + 1).padStart(2, "0");
  const day = String(d.getDate()).padStart(2, "0");
  return `${y}-${m}-${day}`;
}

export default function MobileMonitoring({ runtimeConfig, onForceLogout, onOpenMobilePairing }) {
  const { addToast } = useToast();
  const [searchParams, setSearchParams] = useSearchParams();
  const activeTab = searchParams.get("tab") || "ringkasan";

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

  const loadDataRef = useRef(null);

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

  const openDetail = async (id) => {
    try {
      const detail = await invoke("fetch_monitoring_transaction_detail", { transaksiId: id });
      setSelectedTx(detail);
    } catch (err) {
      addToast(`Gagal memuat detail: ${err}`, "error");
    }
  };

  const handleDisconnect = async () => {
    try {
      await invoke("disconnect_lan_server");
      window.dispatchEvent(new Event("runtime-config-changed"));
      addToast("Koneksi server diputus", "info");
    } catch (err) {
      addToast(`Gagal memutus koneksi: ${err}`, "error");
    }
  };

  const handleStandalone = async () => {
    try {
      await invoke("disconnect_lan_server").catch(() => {});
      await invoke("set_runtime_mode", { mode: "standalone", serverPort: null });
      window.dispatchEvent(new Event("runtime-config-changed"));
    } catch (err) {
      addToast(String(err), "error");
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

  const filteredStock = lowStock.filter((item) => {
    if (stockFilter === "habis") return item.stok <= 0;
    if (stockFilter === "menipis") return item.stok > 0;
    return true;
  });

  return (
    <div className="monitoring-page">
      <div className="monitoring-ws-bar">
        <span className={`lan-badge ${wsStatus === "connected" ? "lan-badge--success" : "lan-badge--warning"}`}>
          {wsStatus === "connected" ? "Live WebSocket" : `Sync: ${wsStatus}`}
        </span>
        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          {(activeTab === "ringkasan" || activeTab === "riwayat") && (
            <input
              type="date"
              className="input-field"
              value={tanggal}
              onChange={(e) => setTanggal(e.target.value || todayIsoDate())}
              style={{ minHeight: 36, padding: "4px 8px", width: "auto" }}
              aria-label="Filter tanggal"
            />
          )}
          <button type="button" className="btn-secondary" onClick={loadData} style={{ minHeight: 36, padding: "4px 10px" }}>
            Refresh
          </button>
        </div>
      </div>

      {loading ? (
        <div className="loading-page"><div className="spinner" /></div>
      ) : (
        <>
          {activeTab === "ringkasan" && (
            <div className="monitoring-section">
              <div className="monitoring-kpi-grid">
                <div className="lan-card">
                  <span className="monitoring-kpi-label">Omzet Hari Ini</span>
                  <strong className="monitoring-kpi-value">{rupiah(summary?.total_penjualan || 0)}</strong>
                </div>
                <div className="lan-card">
                  <span className="monitoring-kpi-label">Jumlah Transaksi</span>
                  <strong className="monitoring-kpi-value">{summary?.jumlah_transaksi || 0} Struk</strong>
                </div>
              </div>

              <div className="lan-card">
                <h2 className="lan-card__title" style={{ marginBottom: 10 }}>Metode Pembayaran</h2>
                <div className="monitoring-list">
                  {(summary?.metode_bayar || []).map((m) => (
                    <div key={m.metode} className="lan-kv-row">
                      <span style={{ textTransform: "uppercase" }}>{m.metode} ({m.jumlah})</span>
                      <strong>{rupiah(m.total)}</strong>
                    </div>
                  ))}
                </div>
              </div>

              <div className="monitoring-kpi-grid">
                <button type="button" className="lan-card monitoring-alert-btn" onClick={() => setSearchParams({ tab: "stok" })}>
                  <span>Stok Menipis</span>
                  <strong style={{ color: "var(--color-warning-amber)" }}>{summary?.low_stock_count || 0}</strong>
                </button>
                <button type="button" className="lan-card monitoring-alert-btn" onClick={() => setSearchParams({ tab: "stok" })}>
                  <span>Stok Habis</span>
                  <strong style={{ color: "var(--color-error)" }}>{summary?.out_of_stock_count || 0}</strong>
                </button>
              </div>
            </div>
          )}

          {activeTab === "riwayat" && (
            <div className="monitoring-section">
              {uniqueKasirs.length > 0 && (
                <select
                  className="input-field"
                  value={kasirFilter}
                  onChange={(e) => setKasirFilter(e.target.value)}
                  aria-label="Filter kasir"
                >
                  <option value="semua">Semua Kasir</option>
                  {uniqueKasirs.map((k) => (
                    <option key={k} value={k}>{k}</option>
                  ))}
                </select>
              )}
              {filteredTransactions.length === 0 ? (
                <div className="lan-card">Belum ada transaksi pada tanggal ini.</div>
              ) : (
                filteredTransactions.map((tx) => (
                  <button
                    key={tx.id}
                    type="button"
                    className="lan-card monitoring-tx-card"
                    onClick={() => openDetail(tx.id)}
                  >
                    <div className="lan-kv-row">
                      <strong>#{tx.no_nota}</strong>
                      <strong>{rupiah(tx.total)}</strong>
                    </div>
                    <div className="lan-kv-row" style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>
                      <span>{tx.kasir_nama || "Kasir"} • {tx.metode_bayar}</span>
                      {tx.stock_warning ? <span className="lan-badge lan-badge--warning">Stok Minus</span> : null}
                    </div>
                  </button>
                ))
              )}
            </div>
          )}

          {activeTab === "stok" && (
            <div className="monitoring-section">
              <div className="monitoring-filter-row">
                {["semua", "menipis", "habis"].map((f) => (
                  <button
                    key={f}
                    type="button"
                    className={stockFilter === f ? "btn-primary" : "btn-secondary"}
                    onClick={() => setStockFilter(f)}
                    style={{ textTransform: "capitalize" }}
                  >
                    {f}
                  </button>
                ))}
              </div>
              {filteredStock.map((item) => (
                <div key={item.id} className="lan-card">
                  <div className="lan-kv-row">
                    <strong>{item.nama}</strong>
                    <span className={`lan-badge ${item.stok <= 0 ? "lan-badge--danger" : "lan-badge--warning"}`}>
                      {item.stok <= 0 ? "Habis" : `Sisa ${item.stok}`}
                    </span>
                  </div>
                  <span style={{ fontSize: 12, color: "var(--color-text-secondary)" }}>
                    SKU: {item.sku || "-"} • Min: {item.stok_minimum}
                  </span>
                </div>
              ))}
            </div>
          )}

          {activeTab === "server" && (
            <div className="monitoring-section">
              <div className="lan-card lan-card__body">
                <h2 className="lan-card__title">Koneksi Server LAN</h2>
                <div className="lan-kv-row">
                  <span>Nama Toko</span>
                  <strong>{runtimeConfig?.paired_server_name || "-"}</strong>
                </div>
                <div className="lan-kv-row">
                  <span>Alamat</span>
                  <strong>{runtimeConfig?.server_ip}:{runtimeConfig?.server_port || 8080}</strong>
                </div>
                <div className="lan-btn-row" style={{ flexDirection: "column" }}>
                  {onOpenMobilePairing && (
                    <button type="button" className="btn-primary" onClick={onOpenMobilePairing}>
                      Scan QR Ulang
                    </button>
                  )}
                  <button type="button" className="btn-secondary" onClick={handleDisconnect}>
                    Ganti Server / Putuskan Koneksi
                  </button>
                  <button type="button" className="btn-secondary" onClick={handleStandalone}>
                    Kembali ke Mode Standalone
                  </button>
                  {onForceLogout && (
                    <button type="button" className="btn-secondary" onClick={onForceLogout}>
                      Keluar
                    </button>
                  )}
                </div>
              </div>
            </div>
          )}
        </>
      )}

      {selectedTx && (
        <div className="modal-overlay" onClick={() => setSelectedTx(null)}>
          <div className="modal-content" onClick={(e) => e.stopPropagation()} role="dialog" aria-modal="true">
            <div className="sales-modal__header">
              <h2 className="text-headline-sm">Detail Nota #{selectedTx.header?.no_nota}</h2>
              <button type="button" className="btn-secondary" onClick={() => setSelectedTx(null)}>Tutup</button>
            </div>
            <div className="lan-card__body" style={{ marginTop: 12 }}>
              <div className="lan-kv-row">
                <span>Kasir</span>
                <strong>{selectedTx.header?.kasir_nama || "-"}</strong>
              </div>
              <div className="lan-kv-row">
                <span>Metode Bayar</span>
                <strong style={{ textTransform: "uppercase" }}>{selectedTx.header?.metode_bayar || "-"}</strong>
              </div>
              <div className="lan-kv-row">
                <span>Waktu</span>
                <strong>{selectedTx.header?.created_at || "-"}</strong>
              </div>
              <div className="lan-kv-row">
                <span>Perangkat</span>
                <strong>{selectedTx.header?.source_device_id || "Server"}</strong>
              </div>
              {selectedTx.header?.stock_warning ? (
                <div className="lan-kv-row">
                  <span>Status Stok</span>
                  <span className="lan-badge lan-badge--warning">Stok Minus</span>
                </div>
              ) : null}
              <div className="lan-kv-row">
                <span>Total</span>
                <strong>{rupiah(selectedTx.header?.total || 0)}</strong>
              </div>
              <hr style={{ border: "none", borderTop: "1px solid var(--color-surface-border)" }} />
              {(selectedTx.items || []).map((it) => (
                <div key={it.id} className="lan-kv-row">
                  <span>{it.qty}x {it.produk_nama}</span>
                  <strong>{rupiah(it.subtotal)}</strong>
                </div>
              ))}
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
