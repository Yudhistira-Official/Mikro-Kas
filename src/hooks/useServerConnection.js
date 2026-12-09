/**
 * useServerConnection.js — Hook bersama untuk menguji sambungan Server Kasir.
 *
 * Hook ini hanya memakai probe kesehatan server yang TIDAK menyimpan apa pun
 * (`probe_server_health` di Rust tidak menulis database). Dipakai ulang oleh:
 * - `src/pages/MobilePairing.jsx` (Slice 2, formulir manual "Uji Koneksi").
 * - `src/pages/SetupWizard.jsx` (Slice 3).
 * - `src/components/lan/ServerConfigModal.jsx` (Slice 3).
 */
import { useCallback, useState } from "react";
import { invoke } from "../utils/ipc";
import { formatPairingError } from "../content/androidOnboardingCopy";

/** Batas port TCP yang diterima formulir. */
const MIN_PORT = 1024;
const MAX_PORT = 65535;

/** Port bawaan Server Kasir. */
const DEFAULT_PORT = "8080";

/**
 * Bangun error `invalid_payload` lokal tanpa memanggil IPC.
 *
 * @param {string} message - Pesan internal untuk log; tidak ditampilkan mentah.
 * @returns {{ code: string, message: string, attempted_ips: string[], retry_after_seconds: null }}
 *   Objek berbentuk `ClientError` agar `formatPairingError` dapat memprosesnya.
 */
function buildInvalidPayloadError(message) {
  return {
    code: "invalid_payload",
    message,
    attempted_ips: [],
    retry_after_seconds: null,
  };
}

/**
 * Hook pengelola sambungan Server Kasir (non-saving).
 *
 * State yang dikelola:
 * - `serverIp` / `setServerIp`: alamat IP Server Kasir.
 * - `serverPort` / `setServerPort`: port Server Kasir sebagai string input.
 * - `testing`: true selama probe berjalan.
 * - `health`: `ServerHealthResponse` terakhir yang berhasil.
 * - `error`: kartu diagnosis dari `formatPairingError` (null bila bersih).
 * - `rawError`: nilai rejection asli untuk kebutuhan log/debug.
 *
 * @param {{ initialIp?: string, initialPort?: string | number }} [options={}]
 *   Nilai awal formulir. `initialPort` dikonversi ke string.
 * @returns {{
 *   serverIp: string,
 *   setServerIp: (value: string) => void,
 *   serverPort: string,
 *   setServerPort: (value: string) => void,
 *   testing: boolean,
 *   health: object | null,
 *   error: object | null,
 *   rawError: unknown,
 *   testConnection: (ipOverride?: string, portOverride?: string | number) =>
 *     Promise<{ ok: true, health: object, serverIp: string, port: number }
 *            | { ok: false, error: object, rawError: unknown }>,
 *   clearStatus: () => void,
 * }} State dan aksi sambungan.
 */
export function useServerConnection(options = {}) {
  const { initialIp = "", initialPort = DEFAULT_PORT } = options;

  const [serverIp, setServerIp] = useState(String(initialIp ?? "").trim());
  const [serverPort, setServerPort] = useState(String(initialPort ?? DEFAULT_PORT));
  const [testing, setTesting] = useState(false);
  const [health, setHealth] = useState(null);
  const [error, setError] = useState(null);
  const [rawError, setRawError] = useState(null);

  /**
   * Bersihkan hasil probe terakhir tanpa mengubah IP/port.
   *
   * @returns {void}
   */
  const clearStatus = useCallback(() => {
    setHealth(null);
    setError(null);
    setRawError(null);
  }, []);

  /**
   * Uji sambungan ke Server Kasir tanpa menyimpan konfigurasi.
   *
   * Validasi dilakukan lebih dulu. Bila IP kosong atau port di luar
   * 1024..65535, hasil langsung berupa `invalid_payload` tanpa memanggil IPC.
   * Bila valid, memanggil `probe_server_health` (nol tulis database).
   *
   * @param {string} [ipOverride] - IP pengganti; default memakai state `serverIp`.
   * @param {string | number} [portOverride] - Port pengganti; default state `serverPort`.
   * @returns {Promise<
   *   { ok: true, health: object, serverIp: string, port: number } |
   *   { ok: false, error: object, rawError: unknown }
   * >} Hasil probe terstruktur.
   *
   * Side effects: memperbarui `testing`, `health`, `error`, dan `rawError`.
   */
  const testConnection = useCallback(
    async (ipOverride, portOverride) => {
      const ip = String(ipOverride ?? serverIp ?? "").trim();
      const portText = String(portOverride ?? serverPort ?? "").trim();
      const portNumber = Number(portText);

      // Hanya angka bulat tanpa spasi/tanda lain yang diterima.
      const isPortValid =
        /^\d+$/.test(portText) &&
        Number.isInteger(portNumber) &&
        portNumber >= MIN_PORT &&
        portNumber <= MAX_PORT;

      if (!ip || !isPortValid) {
        const synthetic = buildInvalidPayloadError(
          !ip ? "Alamat IP Server Kasir wajib diisi" : "Port Server Kasir tidak valid",
        );
        const formatted = formatPairingError(synthetic);
        setHealth(null);
        setError(formatted);
        setRawError(synthetic);
        return { ok: false, error: formatted, rawError: synthetic };
      }

      setTesting(true);
      setError(null);

      try {
        // Probe non-saving: Rust tidak menulis database pada perintah ini.
        const result = await invoke("probe_server_health", {
          serverIp: ip,
          port: portNumber,
        });
        setHealth(result);
        setError(null);
        setRawError(null);
        return { ok: true, health: result, serverIp: ip, port: portNumber };
      } catch (err) {
        const formatted = formatPairingError(err);
        setHealth(null);
        setError(formatted);
        setRawError(err);
        return { ok: false, error: formatted, rawError: err };
      } finally {
        setTesting(false);
      }
    },
    [serverIp, serverPort],
  );

  return {
    serverIp,
    setServerIp,
    serverPort,
    setServerPort,
    testing,
    health,
    error,
    rawError,
    testConnection,
    clearStatus,
  };
}

export default useServerConnection;
