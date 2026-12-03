import { useState, useEffect } from "react";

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

export function usePlatform() {
  const { platform } = usePlatformInfo();
  return platform;
}
