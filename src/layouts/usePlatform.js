/**
 * usePlatform.js — Deteksi platform untuk tata letak responsif saja.
 *
 * Hook ini HANYA menentukan susunan CSS: `desktop` vs `mobile` berdasarkan
 * lebar viewport dan user agent. Nilainya boleh berubah saat jendela diubah
 * ukurannya.
 *
 * PENTING: Jangan memakai hook ini untuk gerbang keamanan, gerbang rute,
 * onboarding, pairing, atau pemilihan mode. Sumber kebenaran platform adalah
 * Rust: `runtimeConfig.platform_os` dari perintah `get_runtime_config`
 * (`"android"` atau `"desktop"`). Nilai itu ditentukan saat kompilasi dan
 * tidak dapat dipalsukan oleh viewport atau user agent.
 */
import { useState, useEffect } from "react";

/**
 * Ambil snapshot platform responsif saat ini.
 *
 * @returns {{ platform: "desktop" | "mobile", isMobileViewport: boolean, isTouchDevice: boolean }}
 *   `platform` bernilai `"mobile"` bila UA seluler atau viewport <= 767 px.
 */
function getPlatformSnapshot() {
  if (typeof window === "undefined") {
    return { platform: "desktop", isMobileViewport: false, isTouchDevice: false };
  }
  const userAgent = (navigator.userAgent || "").toLowerCase();
  const isMobileUA = /android|iphone|ipad|ipod|mobile/i.test(userAgent);
  const isMobileViewport = window.matchMedia("(max-width: 767px)").matches;
  const isTouchDevice = "ontouchstart" in window || navigator.maxTouchPoints > 0;
  return {
    platform: isMobileUA || isMobileViewport ? "mobile" : "desktop",
    isMobileViewport,
    isTouchDevice,
  };
}

/**
 * Hook info platform responsif yang ikut berubah saat viewport berubah.
 *
 * @returns {{ platform: "desktop" | "mobile", isMobileViewport: boolean, isTouchDevice: boolean }}
 *   Snapshot platform terbaru.
 */
export function usePlatformInfo() {
  const [info, setInfo] = useState(getPlatformSnapshot);

  useEffect(() => {
    const mediaQuery = window.matchMedia("(max-width: 767px)");
    const update = () => setInfo(getPlatformSnapshot());
    update();
    if (mediaQuery.addEventListener) {
      mediaQuery.addEventListener("change", update);
      return () => mediaQuery.removeEventListener("change", update);
    }
    mediaQuery.addListener(update);
    return () => mediaQuery.removeListener(update);
  }, []);

  return info;
}

/**
 * Nilai platform ringkas untuk pemilihan tata letak.
 *
 * @returns {"desktop" | "mobile"} Platform responsif saat ini.
 */
export function usePlatform() {
  const { platform } = usePlatformInfo();
  return platform;
}
