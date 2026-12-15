/**
 * useLanRealtime.js — Jembatan realtime LAN untuk Client PC & Client Mobile.
 *
 * Berlangganan event Tauri `lan-event` (payload WebSocket Host) dan
 * `lan-ws-status`. Setiap perubahan katalog/produk/stok/transaksi:
 * - menyinkronkan ulang katalog lokal dari Host (debounce 300ms),
 * - memancarkan `lan-data-updated` agar halaman aktif memuat ulang data.
 * Saat WS tersambung kembali (reconnect/failover), katalog juga disinkronkan
 * untuk menangkap event yang terlewat.
 */
import { useEffect, useRef } from "react";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "../utils/ipc";

/** Tipe event Host yang menandakan cache katalog/produk lokal perlu disegarkan. */
const CATALOG_EVENT_TYPES = new Set([
  "product.created",
  "product.updated",
  "product.deleted",
  "catalog.updated",
  "stock.updated",
  "transaction.created",
  "transaction.updated",
  "transaction.deleted",
]);

/**
 * Pasang listener realtime LAN selama sesi client aktif.
 *
 * @param {{ mode?: string, enabled?: boolean }} options
 *   `mode` mode runtime (`client_pc`/`client_mobile`), `enabled` true saat user
 *   sudah login sehingga token sesi tersedia untuk sync katalog.
 * @returns {void}
 *
 * Side effects: listener Tauri, panggilan IPC `sync_catalog_from_server`, dan
 * event window `lan-data-updated`. Tidak menampilkan toast error.
 */
export function useLanRealtime({ mode, enabled }) {
  const isClient = mode === "client_pc" || mode === "client_mobile";
  const syncTimerRef = useRef(null);
  const lastStatusRef = useRef(null);

  useEffect(() => {
    if (!isClient || !enabled) return undefined;
    let disposed = false;
    let unlistenEvent = null;
    let unlistenStatus = null;

    // Sinkronkan cache lokal dari Host tanpa memblokir UI; kegagalan diabaikan
    // karena listener WS akan mencoba lagi saat reconnect.
    const refreshCatalog = () => {
      if (disposed) return;
      invoke("sync_catalog_from_server").catch(() => {});
    };

    const scheduleCatalogSync = () => {
      if (disposed) return;
      if (syncTimerRef.current) clearTimeout(syncTimerRef.current);
      syncTimerRef.current = setTimeout(() => {
        syncTimerRef.current = null;
        refreshCatalog();
      }, 300);
    };

    const notifyPages = (payload) => {
      try {
        window.dispatchEvent(new CustomEvent("lan-data-updated", { detail: payload }));
      } catch {
        /* window event tidak tersedia di lingkungan non-browser (test) */
      }
    };

    // Sinkron awal setelah login/boot agar data tidak basi dari sesi sebelumnya.
    refreshCatalog();

    listen("lan-event", (event) => {
      const payload = event.payload;
      const type = payload?.type || "";
      if (!type) return;
      if (CATALOG_EVENT_TYPES.has(type)) scheduleCatalogSync();
      if (type.startsWith("product.") || type.startsWith("stock.") || type.startsWith("transaction.") || type === "catalog.updated") {
        notifyPages(payload);
      }
    }).then((fn) => {
      if (disposed) fn();
      else unlistenEvent = fn;
    }).catch(() => {});

    listen("lan-ws-status", (event) => {
      const status = event.payload?.status || "";
      if (status === "connected" && lastStatusRef.current !== "connected") {
        // Reconnect/failover: tarik ulang katalog + minta halaman refresh.
        refreshCatalog();
        notifyPages({ type: "ws.connected", status });
      }
      lastStatusRef.current = status;
    }).then((fn) => {
      if (disposed) fn();
      else unlistenStatus = fn;
    }).catch(() => {});

    return () => {
      disposed = true;
      if (syncTimerRef.current) {
        clearTimeout(syncTimerRef.current);
        syncTimerRef.current = null;
      }
      if (unlistenEvent) unlistenEvent();
      if (unlistenStatus) unlistenStatus();
    };
  }, [isClient, enabled]);
}

export default useLanRealtime;
