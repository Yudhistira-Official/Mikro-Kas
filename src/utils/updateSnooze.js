// Snooze banner update per versi: 24 jam, disimpan di localStorage.
const STORAGE_KEY = "mikrokas.update.snooze";
const SNOOZE_MS = 24 * 60 * 60 * 1000;

function safeStorage() {
  try {
    if (typeof localStorage === "undefined") return null;
    return localStorage;
  } catch {
    return null;
  }
}

/**
 * readSnooze — baca record snooze aktif/terakhir.
 * @returns {{ version: string, until: string } | null}
 */
export function readSnooze() {
  const storage = safeStorage();
  if (!storage) return null;
  try {
    const raw = storage.getItem(STORAGE_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw);
    if (!parsed || typeof parsed.version !== "string" || typeof parsed.until !== "string") return null;
    return { version: parsed.version, until: parsed.until };
  } catch {
    return null;
  }
}

/**
 * snoozeVersion — sembunyikan banner untuk versi ini selama 24 jam.
 */
export function snoozeVersion(version) {
  const storage = safeStorage();
  if (!storage || !version) return;
  try {
    storage.setItem(STORAGE_KEY, JSON.stringify({
      version,
      until: new Date(Date.now() + SNOOZE_MS).toISOString(),
    }));
  } catch {
    // localStorage penuh/diblokir: banner tetap tampil, bukan error.
  }
}

/**
 * isSnoozed — true bila versi sama masih dalam masa snooze.
 */
export function isSnoozed(version) {
  if (!version) return false;
  const entry = readSnooze();
  if (!entry || entry.version !== version) return false;
  const until = Date.parse(entry.until);
  if (!Number.isFinite(until)) return false;
  return until > Date.now();
}
