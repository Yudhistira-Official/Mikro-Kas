import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

const host = process.env.TAURI_DEV_HOST;

// https://vite.dev/config/
export default defineConfig(async () => ({
  plugins: [react()],

  // Vite options tailored for Tauri development and only applied in `tauri dev` or `tauri build`
  //
  // 1. prevent Vite from obscuring rust errors
  clearScreen: false,
  build: {
    // Source map hanya untuk build debug (tauri dev / tauri build --debug).
    // Build rilis tanpa .map: satu file .map berukuran ~9,8 MB dan ikut
    // terbundel ke APK/installer tanpa manfaat di produksi.
    sourcemap: process.env.TAURI_ENV_DEBUG === "true",
    // Satukan semua chunk dinamis ke bundle utama (Single JS File)
    // agar WebView lama tidak memicu error 'z is not a function' saat route loading.
    rollupOptions: {
      output: {
        inlineDynamicImports: true,
      },
    },
  },
  // 2. tauri expects a fixed port, fail if that port is not available
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      // 3. tell Vite to ignore watching `src-tauri`
      ignored: ["**/src-tauri/**"],
    },
  },
}));
