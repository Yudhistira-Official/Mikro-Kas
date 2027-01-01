import { useEffect, useState } from "react";
import { useNavigate } from "react-router-dom";
import { convertFileSrc } from "@tauri-apps/api/core";
import { invoke } from "../utils/ipc";
import { getRuntimeModesForPlatform, LOGIN_MODE_LABELS } from "../constants/runtimeModes";
import CekHarga from "./CekHarga";

/**
 * Login — UX dari Stitch: logo perusahaan, form padat operator, show/hide password,
 * hint Enter, copyright MikroKas. Logo kosong = placeholder dashed (first-run).
 *
 * Sejak mode Client/Host dapat diganti pra-login, halaman ini juga memuat:
 * - FAB "Mode" (di atas FAB Cek Harga) yang membuka `ModePicker` inline.
 * - Banner status Client PC yang memakai `probe_server_health` (non-writing).
 *
 * Kebijakan mode (desain §3 keputusan 1C): `standalone ⇄ client_pc` boleh
 * diganti tanpa admin; mode `server` (Host) butuh sesi admin, jadi di layar
 * Login pilihannya hanya menampilkan pesan dan tidak menulis mode.
 */
export default function Login({ onLogin, runtimeConfig, onOpenServerConfig, onOpenMobilePairing }) {
  const isLanMode = runtimeConfig?.mode === "client_pc" || runtimeConfig?.mode === "client_mobile";
  const navigate = useNavigate();
  const [form, setForm] = useState({ username: "", password: "" });
  const [showPassword, setShowPassword] = useState(false);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [toko, setToko] = useState(null);

  const [showForgot, setShowForgot] = useState(false);
  const [showCekHarga, setShowCekHarga] = useState(false);
  const [forgotStep, setForgotStep] = useState(1);
  const [forgotUsername, setForgotUsername] = useState("");
  const [forgotQuestions, setForgotQuestions] = useState([]);
  const [forgotAnswers, setForgotAnswers] = useState([]);
  const [forgotLoading, setForgotLoading] = useState(false);
  const [forgotError, setForgotError] = useState("");
  const [temporaryPassword, setTemporaryPassword] = useState("");
  const [lanEndpoint, setLanEndpoint] = useState("");

  // ── Pemilih mode + status Client PC (desain §5.5) ──
  // `showModePicker` mengendalikan sheet inline; `modeError` menampilkan
  // penolakan (mis. Host butuh admin) tanpa menutup sheet.
  const [showModePicker, setShowModePicker] = useState(false);
  const [modeBusy, setModeBusy] = useState(false);
  const [modeError, setModeError] = useState("");
  // Form kredensial admin untuk mengubah mode perangkat dari Login.
  const [adminPrompt, setAdminPrompt] = useState(false);
  const [adminUser, setAdminUser] = useState("");
  const [adminPass, setAdminPass] = useState("");
  const [adminBusy, setAdminBusy] = useState(false);
  const [adminError, setAdminError] = useState("");
  // Mode tujuan yang menunggu autentikasi admin (mis. keluar dari Host ke
  // Client PC). Null berarti belum ada permintaan yang tertunda.
  const [pendingMode, setPendingMode] = useState(null);
  // Status probe Host: "unknown" | "checking" | "reachable" | "unreachable".
  const [clientHealth, setClientHealth] = useState("unknown");

  // Sumber daftar mode tetap satu: metadata peran di constants/runtimeModes.
  const isAndroidPlatform = runtimeConfig?.platform_os === "android";
  const availableModes = getRuntimeModesForPlatform(runtimeConfig?.platform_os);
  const currentMode = runtimeConfig?.mode || "standalone";
  const isClientPc = currentMode === "client_pc";
  const clientConfigured = Boolean(runtimeConfig?.server_ip);
  const clientPort = runtimeConfig?.server_port || 8080;

  useEffect(() => {
    invoke("get_toko")
      .then((data) => setToko(data || null))
      .catch(() => setToko(null));
  }, []);

  // Endpoint aktif dipakai pada pill sambungan mobile. Props lebih diutamakan;
  // bila belum tersedia, konfigurasi runtime dibaca sekali dari Rust.
  useEffect(() => {
    if (!isLanMode) return undefined;
    const fromProps = runtimeConfig?.active_endpoint_url || runtimeConfig?.activeEndpointUrl;
    if (fromProps) {
      setLanEndpoint(fromProps);
      return undefined;
    }
    let active = true;
    invoke("get_runtime_config")
      .then((config) => {
        if (active) setLanEndpoint(config?.active_endpoint_url || "");
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, [isLanMode, runtimeConfig?.active_endpoint_url, runtimeConfig?.activeEndpointUrl]);

  // Status Host untuk Client PC: probe non-writing (`probe_server_health`).
  // Diulang saat mount, event `runtime-config-changed`, dan window focus agar
  // banner tidak menampilkan status basi setelah Host hidup/mati.
  useEffect(() => {
    if (!isClientPc || !clientConfigured) {
      setClientHealth("unknown");
      return undefined;
    }
    let active = true;
    const probe = async () => {
      if (active) setClientHealth("checking");
      try {
        await invoke("probe_server_health", {
          serverIp: runtimeConfig.server_ip,
          port: clientPort,
        });
        if (active) setClientHealth("reachable");
      } catch {
        if (active) setClientHealth("unreachable");
      }
    };
    probe();
    const recheck = () => {
      probe();
    };
    window.addEventListener("runtime-config-changed", recheck);
    window.addEventListener("focus", recheck);
    return () => {
      active = false;
      window.removeEventListener("runtime-config-changed", recheck);
      window.removeEventListener("focus", recheck);
    };
  }, [isClientPc, clientConfigured, runtimeConfig?.server_ip, clientPort]);

  const handleSubmit = async (event) => {
    event.preventDefault();
    if (!form.username.trim() || !form.password) {
      setError("Username dan password wajib diisi");
      return;
    }
    setBusy(true);
    setError("");
    try {
      if (isLanMode) {
        const res = await invoke("lan_login", {
          username: form.username.trim(),
          password: form.password,
        });
        if (runtimeConfig?.mode === "client_pc" || runtimeConfig?.mode === "client_mobile") {
          await invoke("sync_catalog_from_server")
            .then(() => window.dispatchEvent(new Event("toko-saved")))
            .catch(() => {});
        }
        onLogin(res.user);
        navigate("/", { replace: true });
      } else {
        const user = await invoke("login_user", {
          username: form.username.trim(),
          password: form.password,
        });
        onLogin(user);
        navigate("/", { replace: true });
      }
    } catch (err) {
      setError(String(err?.message || err));
    } finally {
      setBusy(false);
    }
  };

  const handleForgotStart = async () => {
    if (!forgotUsername.trim()) {
      setForgotError("Masukkan username terlebih dahulu");
      return;
    }
    setForgotLoading(true);
    setForgotError("");
    try {
      const qs = await invoke("get_security_questions_public", {
        username: forgotUsername.trim(),
      });
      setForgotQuestions(qs);
      setForgotAnswers(new Array(qs.length).fill(""));
      setForgotStep(2);
    } catch (err) {
      setForgotError(String(err));
    } finally {
      setForgotLoading(false);
    }
  };

  const handleForgotSubmit = async () => {
    if (forgotAnswers.some((a) => !a.trim())) {
      setForgotError("Semua jawaban wajib diisi");
      return;
    }
    setForgotLoading(true);
    setForgotError("");
    try {
      const result = await invoke("verify_security_answers", {
        username: forgotUsername.trim(),
        answers: forgotAnswers.map((a) => a.trim()),
      });
      if (result.success) {
        setTemporaryPassword(result.temporaryPassword || "");
        setForgotStep(3);
      } else {
        setForgotError("Jawaban salah. Coba lagi.");
      }
    } catch (err) {
      setForgotError(String(err));
    } finally {
      setForgotLoading(false);
    }
  };

  const resetForgot = () => {
    setShowForgot(false);
    setForgotStep(1);
    setForgotUsername("");
    setForgotQuestions([]);
    setForgotAnswers([]);
    setForgotError("");
    setTemporaryPassword("");
  };

  const logoSrc = toko?.logo_path ? convertFileSrc(toko.logo_path) : null;
  const storeName = (toko?.nama_toko || "").trim();

  // Pill sambungan mobile: HTTPS ditandai "Online (HTTPS)", LAN memakai host/IP.
  const isHttpsEndpoint = /^https:\/\//i.test(lanEndpoint || "");
  const connectionLabel = isHttpsEndpoint ? "Online (HTTPS)" : "LAN";
  let endpointHost = "";
  try {
    if (lanEndpoint) endpointHost = new URL(lanEndpoint).host;
  } catch {
    endpointHost = "";
  }
  const connectionHost =
    runtimeConfig?.paired_server_name ||
    endpointHost ||
    runtimeConfig?.server_ip ||
    "Server MikroKas";

  /** Buka alur ganti server yang sesuai dengan mode runtime aktif. */
  const handleSwitchServer = () => {
    if (runtimeConfig?.mode === "client_mobile") onOpenMobilePairing?.();
    else onOpenServerConfig?.();
  };

  /**
   * Terapkan mode perangkat dari layar Login (desain §3 keputusan 1C).
   *
   * Parameters:
   * - `nextMode`: nilai mode dari metadata peran (`standalone`/`client_pc`/`server`).
   *
   * Returns:
   * - Promise<void>
   *
   * Side effects:
   * - Menulis mode lewat `set_runtime_mode` (satu-satunya penulis mode di Rust).
   * - Memancarkan `runtime-config-changed` agar App memuat ulang konfigurasi.
   * - Untuk `client_pc`, membuka `ServerConfigModal` lewat `onOpenServerConfig`
   *   agar IP Server bisa diisi; bila modal ditutup, pengguna tetap di Login.
   * - Perubahan yang melibatkan mode `server` (masuk atau keluar) menuntut sesi
   *   admin: tanpa sesi admin, `pendingMode` disimpan dan form admin dibuka.
   */
  const handleModeSelect = async (nextMode) => {
    if (modeBusy) return;
    if (nextMode === currentMode) {
      setShowModePicker(false);
      setModeError("");
      // Client PC yang belum punya IP: buka modal IP alih-alih menutup diam-diam.
      if (nextMode === "client_pc" && !clientConfigured) onOpenServerConfig?.();
      return;
    }
    setModeError("");
    setModeBusy(true);
    try {
      // Masuk ke Host maupun keluar dari Host sama-sama mengubah peran
      // perangkat, jadi keduanya wajib sesi admin (desain §3 keputusan 1C).
      if (nextMode === "server" || currentMode === "server") {
        // Login dirender saat `currentUser` null, tetapi sesi bisa masih
        // tersimpan di backend; cek eksplisit sebelum mengubah mode.
        const session = await invoke("get_current_user").catch(() => null);
        if (!session || session.role !== "admin") {
          setPendingMode(nextMode);
          setAdminError("");
          setAdminUser("");
          setAdminPass("");
          setAdminPrompt(true);
          return;
        }
      }
      await invoke("set_runtime_mode", { mode: nextMode });
      window.dispatchEvent(new Event("runtime-config-changed"));
      setShowModePicker(false);
      if (nextMode === "client_pc") onOpenServerConfig?.();
    } catch (err) {
      setModeError(String(err?.message || err));
    } finally {
      setModeBusy(false);
    }
  };

  /**
   * Autentikasi admin dari Login lalu terapkan mode perangkat yang tertunda.
   *
   * Parameters:
   * - `event`: submit form kredensial admin.
   *
   * Returns:
   * - Promise<void>
   *
   * Side effects:
   * - `login_user` membuat sesi admin, `set_runtime_mode` menulis mode tujuan
   *   (`pendingMode`, default `server`), lalu `onLogin` + navigasi ke aplikasi.
   */
  const handleAdminSubmit = async (event) => {
    event.preventDefault();
    if (!adminUser.trim() || !adminPass) {
      setAdminError("Username dan password wajib diisi");
      return;
    }
    setAdminBusy(true);
    setAdminError("");
    try {
      const user = await invoke("login_user", {
        username: adminUser.trim(),
        password: adminPass,
      });
      if (user?.role !== "admin") {
        await invoke("logout_user").catch(() => {});
        setAdminError(
          "Akun ini bukan admin. Gunakan akun admin untuk mengubah mode perangkat.",
        );
        return;
      }
      const target = pendingMode || "server";
      await invoke("set_runtime_mode", { mode: target });
      window.dispatchEvent(new Event("runtime-config-changed"));
      setShowModePicker(false);
      setAdminPrompt(false);
      setPendingMode(null);
      onLogin(user);
      navigate("/", { replace: true });
    } catch (err) {
      setAdminError(String(err?.message || err));
    } finally {
      setAdminBusy(false);
    }
  };

  // Ringkasan banner status Client PC. Client yang belum dikonfigurasi tidak
  // memakai banner; peringatannya berupa tanda "!" pada opsi Client PC.
  let clientBanner = null;
  if (clientConfigured) {
    if (clientHealth === "reachable") {
      clientBanner = {
        tone: "ok",
        icon: "check_circle",
        title: "Host terjangkau",
        detail: `${runtimeConfig.server_ip}:${clientPort}`,
      };
    } else if (clientHealth === "unreachable") {
      clientBanner = {
        tone: "error",
        icon: "cloud_off",
        title: "Host tidak terjangkau. Periksa IP atau ganti mode.",
        detail: "",
      };
    } else {
      clientBanner = {
        tone: "info",
        icon: "sync",
        title: clientHealth === "checking" ? "Memeriksa koneksi ke Host…" : "Menunggu pemeriksaan Host",
        detail: `${runtimeConfig.server_ip}:${clientPort}`,
      };
    }
  }

  // ── Conditional render: CekHarga full-page or Login screen ──
  if (showCekHarga) {
    return <CekHarga onBack={() => setShowCekHarga(false)} />;
  }

  return (
    <main className="login-page">
      <div className="login-shell">
        <header className="login-brand">
          <div className="login-brand__row">
            {logoSrc ? (
              <img src={logoSrc} alt={storeName || "Logo perusahaan"} className="login-logo" />
            ) : (
              <div className="login-logo login-logo--empty" aria-hidden="true">
                <span className="material-symbols-outlined">storefront</span>
              </div>
            )}
            <div className="login-brand__titles">
              <span className="login-brand__app">MikroKas</span>
              {storeName ? (
                <h1 className="login-store-name">{storeName}</h1>
              ) : (
                <h1 className="login-store-name login-store-name--app">MikroKas</h1>
              )}
            </div>
          </div>
          <p className="login-subtitle">
            {isLanMode
              ? runtimeConfig?.mode === "client_mobile"
                ? "Login Admin (Mobile LAN)"
                : "Login Kasir (Client PC LAN)"
              : "Login"}
          </p>
          {/* Banner status koneksi — gaya Stitch: titik status + pill LAN/HTTPS. */}
          <div className="login-conn-banner" role="status" aria-live="polite">
            <div className="login-conn-banner__main">
              <span
                className={`login-conn-dot${isClientPc && clientHealth === "unreachable" ? " login-conn-dot--error" : ""}`}
                aria-hidden="true"
              />
              <div className="login-conn-banner__text">
                <span className="login-conn-banner__title">
                  {isClientPc && clientBanner
                    ? clientBanner.title
                    : isLanMode
                      ? "Terhubung ke Server"
                      : "Aplikasi siap digunakan"}
                </span>
                <span className="login-conn-banner__detail">
                  {isClientPc
                    ? clientBanner?.detail || `${runtimeConfig?.server_ip || ""}:${clientPort}`
                    : isLanMode
                      ? connectionHost
                      : "Mode lokal di perangkat ini"}
                </span>
              </div>
            </div>
            <span
              className={`lan-badge login-conn-banner__pill ${
                isLanMode && isHttpsEndpoint ? "lan-badge--success" : "lan-badge--info"
              }`}
            >
              <span className="material-symbols-outlined" aria-hidden="true">
                {isLanMode ? "lan" : "storefront"}
              </span>
              {isLanMode ? connectionLabel : "Lokal"}
            </span>
          </div>
        </header>
        <section className="login-card">

          {isClientPc && clientBanner && (
            <div
              className={`client-status-banner client-status-banner--${clientBanner.tone}`}
              role="status"
              aria-live="polite"
            >
              <span className="material-symbols-outlined" aria-hidden="true">
                {clientBanner.icon}
              </span>
              <div className="client-status-banner__text">
                <span className="client-status-banner__title">{clientBanner.title}</span>
                {clientBanner.detail ? (
                  <span className="client-status-banner__detail">{clientBanner.detail}</span>
                ) : null}
              </div>
              <div className="client-status-banner__actions">
                <button
                  type="button"
                  className="btn-secondary"
                  onClick={() => onOpenServerConfig?.()}
                >
                  Atur IP
                </button>
                <button
                  type="button"
                  className="btn-secondary"
                  onClick={() => {
                    setModeError("");
                    setShowModePicker(true);
                  }}
                >
                  Ganti Mode
                </button>
              </div>
            </div>
          )}

          {runtimeConfig?.mode === "client_mobile" && (
            <div className="lan-login-banner">
              <div>
                <strong>{runtimeConfig.paired_server_name || "Server MikroKas"}</strong>
                <span>{runtimeConfig.server_ip}:{runtimeConfig.server_port || 8080}</span>
              </div>
              {onOpenMobilePairing && (
                <button type="button" className="btn-secondary" onClick={onOpenMobilePairing}>
                  Scan QR Ulang
                </button>
              )}
            </div>
          )}

          <div className="login-card__head">
            <h2 className="login-card__title">Masuk</h2>
            <p className="login-card__subtitle">
              {runtimeConfig?.mode === "client_mobile"
                ? "Masuk ke toko Anda"
                : "Masuk ke toko Anda"}
            </p>
          </div>
          <form onSubmit={handleSubmit} className="login-form" noValidate>
            <div className="login-field">
              <label className="login-label" htmlFor="login-username">
                Nama Pengguna
              </label>
              <div className="login-input-wrap login-input-wrap--icon">
                <span className="material-symbols-outlined login-input-icon" aria-hidden="true">
                  person
                </span>
                <input
                  id="login-username"
                  className="login-input login-input--icon"
                  autoComplete="username"
                  value={form.username}
                  onChange={(e) =>
                    setForm((prev) => ({ ...prev, username: e.target.value }))
                  }
                  placeholder="Masukkan username kasir"
                  autoFocus
                />
              </div>
            </div>

            <div className="login-field">
              <label className="login-label" htmlFor="login-password">
                Kata Sandi
              </label>
              <div className="login-input-wrap login-input-wrap--icon">
                <span className="material-symbols-outlined login-input-icon" aria-hidden="true">
                  lock
                </span>
                <input
                  id="login-password"
                  className="login-input login-input--password login-input--icon"
                  type={showPassword ? "text" : "password"}
                  autoComplete="current-password"
                  value={form.password}
                  onChange={(e) =>
                    setForm((prev) => ({ ...prev, password: e.target.value }))
                  }
                  placeholder="Masukkan kata sandi"
                />
                <button
                  type="button"
                  className="login-eye"
                  aria-label={showPassword ? "Sembunyikan password" : "Tampilkan password"}
                  onClick={() => setShowPassword((v) => !v)}
                >
                  <span className="material-symbols-outlined">
                    {showPassword ? "visibility_off" : "visibility"}
                  </span>
                </button>
              </div>
            </div>

            {error ? (
              <p role="alert" className="login-error">
                {error}
              </p>
            ) : null}

            {/* Alur lupa password membaca DB SQLite lokal; pada mode LAN client
                login diautentikasi Server sehingga tombol ini disembunyikan. */}
            {!isLanMode && (
              <div className="login-forgot-row">
                <button type="button" className="login-forgot" onClick={() => setShowForgot(true)}>
                  Lupa Password?
                </button>
              </div>
            )}

            <button className="login-submit" type="submit" disabled={busy}>
              {busy ? (
                <>
                  <span className="material-symbols-outlined login-spin">progress_activity</span>
                  Memproses…
                </>
              ) : (
                <>
                  Masuk
                  <span className="material-symbols-outlined">login</span>
                </>
              )}
            </button>

            <div className="login-links">
              {isLanMode && (
                <button type="button" className="login-mobile-switch login-mobile-only" onClick={handleSwitchServer}>
                  Ganti Server
                </button>
              )}
              <span className="login-hint">
                <span className="material-symbols-outlined">keyboard_return</span>
                Enter untuk masuk
              </span>
            </div>
          </form>

          <footer className="login-footer">
            <p className="login-copyright">© {new Date().getFullYear()} MikroKas</p>
          </footer>
        </section>

        <div className="login-help-chip">
          <span className="material-symbols-outlined">info</span>
          <span>Hubungi admin toko jika kendala login berlanjut.</span>
        </div>
      </div>

      {showForgot && (
        <div
          className="login-modal-overlay"
          onClick={(e) => e.target === e.currentTarget && resetForgot()}
        >
          <div className="login-modal" role="dialog" aria-modal="true" aria-label="Lupa password">
            {forgotStep === 1 && (
              <>
                <h2 className="login-modal-title">Lupa Password</h2>
                <p className="login-modal-desc">
                  Masukkan username untuk memuat pertanyaan keamanan.
                </p>
                <label className="login-label" htmlFor="forgot-username">
                  Username
                </label>
                <input
                  id="forgot-username"
                  className="login-input"
                  value={forgotUsername}
                  onChange={(e) => setForgotUsername(e.target.value)}
                  placeholder="Username"
                  autoFocus
                />
                {forgotError ? <p className="login-error">{forgotError}</p> : null}
                <div className="login-modal-actions">
                  <button type="button" className="btn-secondary" onClick={resetForgot}>
                    Batal
                  </button>
                  <button
                    type="button"
                    className="btn-primary"
                    onClick={handleForgotStart}
                    disabled={forgotLoading}
                  >
                    {forgotLoading ? "Memuat..." : "Lanjut"}
                  </button>
                </div>
              </>
            )}

            {forgotStep === 2 && (
              <>
                <h2 className="login-modal-title">Pertanyaan Keamanan</h2>
                <p className="login-modal-desc">Jawab pertanyaan untuk mereset password.</p>
                {forgotQuestions.map((q, idx) => (
                  <div key={idx} className="login-field" style={{ marginBottom: 12 }}>
                    <label className="login-label">{q.pertanyaan || String(q)}</label>
                    <input
                      className="login-input"
                      value={forgotAnswers[idx] || ""}
                      onChange={(e) => {
                        const next = [...forgotAnswers];
                        next[idx] = e.target.value;
                        setForgotAnswers(next);
                      }}
                      placeholder="Jawaban"
                    />
                  </div>
                ))}
                {forgotError ? <p className="login-error">{forgotError}</p> : null}
                <div className="login-modal-actions">
                  <button type="button" className="btn-secondary" onClick={resetForgot}>
                    Batal
                  </button>
                  <button
                    type="button"
                    className="btn-primary"
                    onClick={handleForgotSubmit}
                    disabled={forgotLoading}
                  >
                    {forgotLoading ? "Memverifikasi..." : "Reset Password"}
                  </button>
                </div>
              </>
            )}

            {forgotStep === 3 && (
              <>
                <h2 className="login-modal-title login-modal-title--ok">Password Direset</h2>
                <p className="login-modal-desc">
                  Password sementara: <strong>{temporaryPassword}</strong>. Simpan, login, lalu segera
                  ubah password.
                </p>
                <button type="button" className="btn-primary" onClick={resetForgot} style={{ width: "100%" }}>
                  Kembali ke Login
                </button>
              </>
            )}
          </div>
        </div>
      )}
      {/* ── ModePicker — sheet ganti mode perangkat (inline, desain §5.5) ── */}
      {showModePicker && (
        <div
          className="login-modal-overlay"
          onClick={(e) => {
            if (e.target === e.currentTarget && !modeBusy) {
              setShowModePicker(false);
              setModeError("");
            }
          }}
        >
          <div
            className="mode-picker"
            role="dialog"
            aria-modal="true"
            aria-labelledby="mode-picker-title"
          >
            <div className="mode-picker__handle" aria-hidden="true" />
            <div className="mode-picker__head">
              <div>
                <h2 className="mode-picker__title" id="mode-picker-title">
                  Pilih Mode Kasir
                </h2>
                <p className="mode-picker__desc">
                  Tentukan peran perangkat ini di jaringan. Mode Host hanya dapat diaktifkan oleh admin.
                </p>
              </div>
              <button
                type="button"
                className="mode-picker__close"
                aria-label="Tutup pemilih mode"
                onClick={() => {
                  setShowModePicker(false);
                  setModeError("");
                }}
                disabled={modeBusy}
              >
                <span className="material-symbols-outlined" aria-hidden="true">close</span>
              </button>
            </div>

            {modeError ? (
              <p role="alert" className="mode-picker__error">
                {modeError}
              </p>
            ) : null}

            {adminPrompt ? (
              <form className="mode-picker__admin" onSubmit={handleAdminSubmit}>
                <p className="mode-picker__desc">
                  Masuk sebagai admin untuk mengubah mode perangkat.
                </p>
                <label className="login-label" htmlFor="mode-admin-username">
                  Username admin
                </label>
                <input
                  id="mode-admin-username"
                  className="login-input"
                  autoComplete="username"
                  value={adminUser}
                  onChange={(e) => setAdminUser(e.target.value)}
                  placeholder="admin"
                  autoFocus
                />
                <label className="login-label" htmlFor="mode-admin-password">
                  Password admin
                </label>
                <input
                  id="mode-admin-password"
                  className="login-input"
                  type="password"
                  autoComplete="current-password"
                  value={adminPass}
                  onChange={(e) => setAdminPass(e.target.value)}
                  placeholder="••••••••"
                />
                {adminError ? (
                  <p role="alert" className="mode-picker__error">
                    {adminError}
                  </p>
                ) : null}
                <div className="mode-picker__actions">
                  <button
                    type="button"
                    className="btn-secondary"
                    onClick={() => {
                      setAdminPrompt(false);
                      setAdminError("");
                    }}
                    disabled={adminBusy}
                  >
                    Batal
                  </button>
                  <button type="submit" className="btn-primary" disabled={adminBusy}>
                    {adminBusy ? "Memproses…" : "Terapkan Mode"}
                  </button>
                </div>
              </form>
            ) : null}

            <ul className="mode-picker__list" hidden={adminPrompt}>
              {availableModes.map((option) => {
                const active = option.value === currentMode;
                return (
                  <li key={option.value}>
                    <button
                      type="button"
                      className={`mode-picker__option${active ? " mode-picker__option--active" : ""}`}
                      onClick={() => handleModeSelect(option.value)}
                      disabled={modeBusy}
                      aria-current={active ? "true" : undefined}
                    >
                      <span className="material-symbols-outlined mode-picker__icon" aria-hidden="true">
                        {option.icon}
                      </span>
                      <span className="mode-picker__body">
                        <span className="mode-picker__label">
                          {LOGIN_MODE_LABELS[option.value] || option.label}
                        </span>
                        <span className="mode-picker__hint">{option.shortDesc}</span>
                      </span>
                      {active ? (
                        <span className="material-symbols-outlined mode-picker__check" aria-hidden="true">
                          check_circle
                        </span>
                      ) : null}
                      {option.value === "client_pc" && !clientConfigured ? (
                        <span
                          className="mode-picker__warn"
                          aria-label="Client PC belum dikonfigurasi"
                          title="Client PC belum dikonfigurasi"
                        >
                          !
                        </span>
                      ) : null}
                    </button>
                  </li>
                );
              })}
            </ul>

            <div className="mode-picker__actions">
              <button
                type="button"
                className="btn-secondary"
                onClick={() => {
                  setShowModePicker(false);
                  setModeError("");
                }}
                disabled={modeBusy}
              >
                Tutup
              </button>
            </div>
          </div>
        </div>
      )}

      {/* ── FAB Mode — di atas FAB Cek Harga (desain §5.5) ── */}
      {!isAndroidPlatform && (
        <button
          type="button"
          className="login-mode-fab"
          aria-label="Ganti Mode Perangkat"
          title="Ganti Mode"
          onClick={() => {
            setModeError("");
            setShowModePicker(true);
          }}
        >
          <span className="material-symbols-outlined">swap_horiz</span>
        </button>
      )}

      {/* ── FAB tombol cek harga — pojok kanan bawah ── */}
      <button
        type="button"
        className="login-price-fab"
        aria-label="Cek Harga Produk"
        onClick={() => setShowCekHarga(true)}
        title="Cek Harga"
      >
        <span className="material-symbols-outlined" aria-hidden="true">point_of_sale</span>
      </button>
    </main>
  );
}
