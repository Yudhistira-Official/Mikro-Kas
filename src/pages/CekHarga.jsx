import { useState, useEffect } from "react";
import { invoke } from "../utils/ipc";

/**
 * CekHarga — full-page price checker, no auth required.
 *
 * Sumber data tunggal: `get_public_price_list` (backend). Pada mode Client
 * daftar harga diambil dari Host lewat endpoint publik read-only; bila Host
 * tidak terjangkau, backend mengembalikan cache sinkron terakhir beserta
 * `origin`/`stale`/`synced_at`/`warning`. Frontend tidak pernah menghitung
 * tanggal diskon sendiri — harga final memakai `harga_efektif` dari backend.
 *
 * Design: search box → badge sumber harga → results table (nama + SKU + harga).
 * Back button → return to Login.
 */
export default function CekHarga({ onBack }) {
  const [search, setSearch] = useState("");
  // Satu state untuk seluruh payload agar badge/warning tidak pernah tidak sinkron.
  const [data, setData] = useState({
    origin: "local",
    stale: false,
    produk: [],
    warning: "",
    synced_at: "",
    // true bila backend memotong daftar pada batas `limit` (maks 2000).
    has_more: false,
  });
  const [loading, setLoading] = useState(true);

  useEffect(() => {
    loadProduk();
  }, []);

  /**
   * Muat daftar harga publik lewat `get_public_price_list`.
   *
   * Returns:
   * - Promise<void>
   *
   * Side effects:
   * - Menulis state `data` dan `loading`. Kegagalan IPC ditampilkan sebagai
   *   `warning` dan daftar kosong, bukan crash.
   */
  async function loadProduk() {
    setLoading(true);
    try {
      const result = await invoke("get_public_price_list");
      setData({
        origin: result?.origin === "server" ? "server" : "local",
        stale: Boolean(result?.stale),
        produk: Array.isArray(result?.produk) ? result.produk : [],
        warning: result?.warning || "",
        synced_at: result?.synced_at || "",
        has_more: Boolean(result?.has_more),
      });
    } catch (err) {
      console.error("Load harga gagal:", err);
      setData({
        origin: "local",
        stale: false,
        produk: [],
        warning: String(err?.message || err),
        synced_at: "",
        has_more: false,
      });
    } finally {
      setLoading(false);
    }
  }

  /**
   * Filter produk by search query (nama, sku, atau salah satu skus).
   */
  const filtered = data.produk.filter((p) => {
    const q = search.toLowerCase().trim();
    if (!q) return true;
    const nama = (p.nama || "").toLowerCase();
    const skuList = [p.sku, ...(p.skus || [])].filter(Boolean);
    return nama.includes(q) || skuList.some((sku) => String(sku).toLowerCase().includes(q));
  });

  /**
   * Label badge sumber harga sesuai desain §5.6.
   *
   * Returns:
   * - `{ tone, label }`; `tone` memilih warna badge di bawah.
   */
  function priceSourceBadge() {
    // F5: saat permintaan pertama masih berjalan, `produk` memang kosong —
    // jangan tampilkan "Tidak tersedia" sebelum backend menjawab.
    if (loading) {
      return { tone: "empty", label: "Memuat…" };
    }
    if (data.produk.length === 0) {
      return { tone: "empty", label: "Tidak tersedia" };
    }
    if (data.origin === "server") {
      return { tone: "server", label: "Dari Host" };
    }
    if (!data.stale) {
      return { tone: "local", label: "Data lokal" };
    }
    return {
      tone: "stale",
      label: data.synced_at ? `Cache per ${formatSyncedAt(data.synced_at)}` : "Cache lokal",
    };
  }

  /**
   * Format waktu sinkronisasi cache agar ringkas dibaca operator.
   *
   * Parameters:
   * - `value`: string ISO/SQLite dari backend.
   *
   * Returns:
   * - String waktu lokal (`id-ID`); nilai mentah bila tidak dapat di-parse.
   */
  function formatSyncedAt(value) {
    const date = new Date(value);
    if (Number.isNaN(date.getTime())) return String(value);
    return date.toLocaleString("id-ID", {
      day: "2-digit",
      month: "short",
      hour: "2-digit",
      minute: "2-digit",
    });
  }

  /** Gaya badge sumber harga (kontras AA, satu tempat). */
  const BADGE_STYLES = {
    server: { background: "#DCFCE7", color: "#166534", border: "1px solid #86EFAC" },
    local: { background: "#EFF6FF", color: "#1D4ED8", border: "1px solid #BFDBFE" },
    stale: { background: "#FEF3C7", color: "#92400E", border: "1px solid #FDE68A" },
    empty: { background: "#F3F4F6", color: "#4B5563", border: "1px solid #E5E7EB" },
  };
  const badge = priceSourceBadge();

  /**
   * Format Rupiah for display.
   */
  function formatRupiah(value) {
    if (value == null || isNaN(value)) return "Rp 0";
    return `Rp ${Number(value).toLocaleString("id-ID")}`;
  }

  return (
    <div
      style={{
        minHeight: "100vh",
        background: "linear-gradient(135deg, #667eea 0%, #764ba2 100%)",
        display: "flex",
        flexDirection: "column",
        padding: "24px",
        fontFamily: "Inter, -apple-system, system-ui, sans-serif",
      }}
    >
      {/* Header dengan tombol kembali */}
      <div
        style={{
          display: "flex",
          alignItems: "center",
          marginBottom: "24px",
        }}
      >
        <button
          type="button"
          onClick={onBack}
          aria-label="Kembali ke Login"
          style={{
            width: "48px",
            height: "48px",
            borderRadius: "12px",
            background: "rgba(255,255,255,0.2)",
            backdropFilter: "blur(10px)",
            border: "1px solid rgba(255,255,255,0.3)",
            color: "#fff",
            cursor: "pointer",
            display: "flex",
            alignItems: "center",
            justifyContent: "center",
            transition: "all 0.2s",
          }}
          onMouseEnter={(e) => {
            e.currentTarget.style.background = "rgba(255,255,255,0.3)";
            e.currentTarget.style.transform = "scale(1.05)";
          }}
          onMouseLeave={(e) => {
            e.currentTarget.style.background = "rgba(255,255,255,0.2)";
            e.currentTarget.style.transform = "scale(1)";
          }}
        >
          <span className="material-symbols-outlined" style={{ fontSize: "24px" }}>
            arrow_back
          </span>
        </button>

        <h1
          style={{
            marginLeft: "16px",
            fontSize: "28px",
            fontWeight: "700",
            color: "#fff",
            textShadow: "0 2px 8px rgba(0,0,0,0.2)",
          }}
        >
          Cek Harga Produk
        </h1>

        {/* Badge sumber harga: Dari Host / Data lokal / Cache per … / Tidak tersedia */}
        <span
          role="status"
          style={{
            marginLeft: "12px",
            padding: "4px 10px",
            borderRadius: "999px",
            fontSize: "12px",
            fontWeight: "600",
            whiteSpace: "nowrap",
            ...BADGE_STYLES[badge.tone],
          }}
        >
          {badge.label}
        </span>
      </div>

      {/* Peringatan dari backend (Host tidak terjangkau / cache kosong / dll). */}
      {data.warning ? (
        <div
          role="alert"
          style={{
            display: "flex",
            alignItems: "center",
            gap: "10px",
            marginBottom: "16px",
            padding: "12px 16px",
            borderRadius: "12px",
            background: "#FFFBEB",
            border: "1px solid #FDE68A",
            color: "#92400E",
            fontSize: "14px",
          }}
        >
          <span className="material-symbols-outlined" style={{ fontSize: "20px" }} aria-hidden="true">
            warning
          </span>
          <span>{data.warning}</span>
        </div>
      ) : null}

      {/* F2: backend memotong daftar pada `limit` (maks 2000) → beri tahu operator. */}
      {data.has_more ? (
        <div
          role="status"
          style={{
            display: "flex",
            alignItems: "center",
            gap: "10px",
            marginBottom: "16px",
            padding: "10px 16px",
            borderRadius: "12px",
            background: "#EFF6FF",
            border: "1px solid #BFDBFE",
            color: "#1E40AF",
            fontSize: "13px",
          }}
        >
          <span className="material-symbols-outlined" style={{ fontSize: "20px" }} aria-hidden="true">
            filter_alt
          </span>
          <span>
            Sebagian produk tidak ditampilkan (maks 2000). Gunakan pencarian untuk mempersempit.
          </span>
        </div>
      ) : null}

      {/* Search box */}
      <div
        style={{
          background: "rgba(255,255,255,0.95)",
          backdropFilter: "blur(20px)",
          borderRadius: "16px",
          padding: "20px",
          boxShadow: "0 8px 32px rgba(0,0,0,0.12)",
          marginBottom: "24px",
        }}
      >
        <div style={{ position: "relative" }}>
          <span
            className="material-symbols-outlined"
            style={{
              position: "absolute",
              left: "14px",
              top: "50%",
              transform: "translateY(-50%)",
              color: "#9ca3af",
              fontSize: "24px",
              pointerEvents: "none",
            }}
          >
            search
          </span>
          <input
            type="text"
            placeholder="Cari nama produk atau SKU..."
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            autoFocus
            style={{
              width: "100%",
              padding: "14px 14px 14px 50px",
              fontSize: "16px",
              border: "2px solid #e5e7eb",
              borderRadius: "12px",
              outline: "none",
              transition: "border-color 0.2s",
              fontFamily: "inherit",
            }}
            onFocus={(e) => {
              e.target.style.borderColor = "var(--color-primary, #3B82F6)";
            }}
            onBlur={(e) => {
              e.target.style.borderColor = "#e5e7eb";
            }}
          />
        </div>
      </div>

      {/* Results table */}
      <div
        style={{
          flex: 1,
          background: "rgba(255,255,255,0.95)",
          backdropFilter: "blur(20px)",
          borderRadius: "16px",
          padding: "20px",
          boxShadow: "0 8px 32px rgba(0,0,0,0.12)",
          overflowY: "auto",
        }}
      >
        {loading ? (
          <div style={{ textAlign: "center", padding: "40px", color: "#6b7280" }}>
            <span className="material-symbols-outlined" style={{ fontSize: "48px", animation: "spin 1s linear infinite" }}>
              progress_activity
            </span>
            <p style={{ marginTop: "12px", fontSize: "14px" }}>Memuat produk...</p>
          </div>
        ) : filtered.length === 0 ? (
          <div style={{ textAlign: "center", padding: "40px", color: "#6b7280" }}>
            <span className="material-symbols-outlined" style={{ fontSize: "48px" }}>
              inventory_2
            </span>
            <p style={{ marginTop: "12px", fontSize: "14px" }}>
              {search.trim() ? "Produk tidak ditemukan" : "Tidak ada produk"}
            </p>
          </div>
        ) : (
          <table
            style={{
              width: "100%",
              borderCollapse: "collapse",
              fontSize: "15px",
            }}
          >
            <thead>
              <tr style={{ borderBottom: "2px solid #e5e7eb" }}>
                <th
                  style={{
                    padding: "12px 16px",
                    textAlign: "left",
                    fontWeight: "600",
                    color: "#374151",
                    background: "#f9fafb",
                  }}
                >
                  Nama Produk
                </th>
                <th
                  style={{
                    padding: "12px 16px",
                    textAlign: "left",
                    fontWeight: "600",
                    color: "#374151",
                    background: "#f9fafb",
                    width: "200px",
                  }}
                >
                  SKU
                </th>
                <th
                  style={{
                    padding: "12px 16px",
                    textAlign: "right",
                    fontWeight: "600",
                    color: "#374151",
                    background: "#f9fafb",
                    width: "180px",
                  }}
                >
                  Harga
                </th>
              </tr>
            </thead>
            <tbody>
              {filtered.map((p) => {
                // SKU utama + SKU tambahan, dedupe, tanpa nilai kosong.
                const skuList = [...new Set([p.sku, ...(p.skus || [])].filter(Boolean))];
                // Harga final sudah dihitung backend (satu aturan diskon).
                const harga = p.harga_efektif ?? p.harga_jual;
                return (
                  <tr
                    key={p.id}
                    style={{
                      borderBottom: "1px solid #f3f4f6",
                      transition: "background 0.15s",
                    }}
                    onMouseEnter={(e) => {
                      e.currentTarget.style.background = "#f9fafb";
                    }}
                    onMouseLeave={(e) => {
                      e.currentTarget.style.background = "transparent";
                    }}
                  >
                    <td
                      style={{
                        padding: "14px 16px",
                        color: "#111827",
                        fontWeight: "500",
                      }}
                    >
                      {p.nama || "-"}
                    </td>
                    <td
                      style={{
                        padding: "14px 16px",
                        color: "#6b7280",
                        fontFamily: "monospace",
                      }}
                    >
                      {skuList.length ? skuList.join(", ") : "-"}
                    </td>
                    <td
                      style={{
                        padding: "14px 16px",
                        textAlign: "right",
                        color: "var(--color-primary, #3B82F6)",
                        fontWeight: "600",
                        fontSize: "16px",
                      }}
                    >
                      {formatRupiah(harga)}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
      </div>

      <style>
        {`
          @keyframes spin {
            0% { transform: rotate(0deg); }
            100% { transform: rotate(360deg); }
          }
        `}
      </style>
    </div>
  );
}
