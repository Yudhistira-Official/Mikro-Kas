import { useEffect, useRef, useState } from "react";
import { Outlet, Link, NavLink, useLocation, useNavigate, useSearchParams } from "react-router-dom";
import LogoMark from "../components/LogoMark";
import { invoke } from "../utils/ipc";
import { canAccessPath } from "../utils/permissions";

const standardNavItems = [
  { path: "/", label: "Dashboard", icon: "dashboard" },
  { path: "/transaksi", label: "Kasir", icon: "point_of_sale" },
  { path: "/qris", label: "QRIS", icon: "qr_code_2" },
];

const clientMobileNavItems = [
  { path: "/?tab=ringkasan", tab: "ringkasan", label: "Ringkasan", icon: "monitoring" },
  { path: "/?tab=riwayat", tab: "riwayat", label: "Riwayat", icon: "receipt_long" },
  { path: "/?tab=stok", tab: "stok", label: "Stok", icon: "inventory_2" },
  { path: "/?tab=server", tab: "server", label: "Server", icon: "dns" },
];

/** Tab monitoring yang sah; `?tab=` tak dikenal jatuh ke "ringkasan". */
const VALID_TABS = ["ringkasan", "riwayat", "stok", "server"];

const drawerRoutes = [
  { path: "/produk", label: "Produk & Stok", icon: "inventory_2" },
  { path: "/riwayat", label: "Riwayat Transaksi", icon: "receipt_long" },
  { path: "/laporan", label: "Laporan", icon: "bar_chart" },
  { path: "/keuangan", label: "Keuangan", icon: "account_balance_wallet" },
  { path: "/kas", label: "Kas", icon: "payments" },
  { path: "/pembelian", label: "Pembelian", icon: "shopping_bag" },
  { path: "/customer", label: "Pelanggan", icon: "group" },
  { path: "/supplier", label: "Supplier", icon: "local_shipping" },
  { path: "/toko", label: "Informasi Toko", icon: "storefront" },
  { path: "/jaringan", label: "Jaringan & Perangkat", icon: "lan" },
  { path: "/qris-setup", label: "Profil QRIS", icon: "qr_code" },
  { path: "/users", label: "Data User", icon: "manage_accounts" },
  { path: "/sistem", label: "Pengaturan Sistem", icon: "settings" },
  { path: "/update", label: "Update Aplikasi", icon: "system_update" },
];

export default function MobileLayout({
  currentUser,
  onLogout,
  loggingOut,
  runtimeMode = "standalone",
  platformOs = null,
}) {
  const location = useLocation();
  const navigate = useNavigate();
  const [searchParams] = useSearchParams();
  const rawTab = searchParams.get("tab");
  const activeTab = VALID_TABS.includes(rawTab) ? rawTab : "ringkasan";
  const touchStart = useRef(null);
  const [drawerOpen, setDrawerOpen] = useState(false);
  const [connection, setConnection] = useState({ storeName: "", endpoint: "" });

  // Konfigurasi runtime dibaca sekali untuk identitas toko dan indikator sambungan.
  // Kegagalan IPC diabaikan: shell tetap memakai label "LAN" sebagai fallback.
  useEffect(() => {
    let active = true;
    invoke("get_runtime_config")
      .then((config) => {
        if (!active) return;
        setConnection({
          storeName: config?.paired_server_name || "",
          endpoint: config?.active_endpoint_url || "",
        });
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, []);

  const isHttpsEndpoint = /^https:\/\//i.test(connection.endpoint || "");
  const connectionLabel = isHttpsEndpoint ? "Online HTTPS" : "LAN";

  // Android selalu memakai shell client-mobile: bottom nav 4 tab, tanpa drawer.
  const isClientMobile = platformOs === "android" || runtimeMode === "client_mobile";
  const navItems = isClientMobile ? clientMobileNavItems : standardNavItems;
  const currentIndex = isClientMobile
    ? navItems.findIndex((item) => item.tab === activeTab)
    : navItems.findIndex((item) => item.path === location.pathname);

  const allowedDrawerRoutes = isClientMobile
    ? []
    : drawerRoutes.filter((r) => canAccessPath(currentUser?.role, r.path));

  const onTouchStart = (event) => {
    const touch = event.touches[0];
    touchStart.current = { x: touch.clientX, y: touch.clientY };
  };

  const onTouchEnd = (event) => {
    if (!touchStart.current || currentIndex < 0) return;
    const touch = event.changedTouches[0];
    const dx = touch.clientX - touchStart.current.x;
    const dy = touch.clientY - touchStart.current.y;
    touchStart.current = null;

    if (Math.abs(dx) < 60 || Math.abs(dy) > Math.abs(dx) * 0.8) return;
    const nextIndex = dx < 0 ? currentIndex + 1 : currentIndex - 1;
    if (nextIndex >= 0 && nextIndex < navItems.length) navigate(navItems[nextIndex].path);
  };

  const logoTarget = currentUser?.role === "kasir" ? "/transaksi" : "/";
  const showProductSearch = !isClientMobile && canAccessPath(currentUser?.role, "/produk");
  // Aksi cepat dashboard ala Stitch: hanya di tab Ringkasan client mobile.
  const showQuickActions = isClientMobile && location.pathname === "/" && activeTab === "ringkasan";
  const quickActions = [
    { key: "riwayat", label: "Riwayat", icon: "receipt_long", to: "/?tab=riwayat" },
    { key: "stok", label: "Stok", icon: "inventory_2", to: "/?tab=stok" },
    { key: "server", label: "Server", icon: "dns", to: "/?tab=server" },
  ];

  return (
    <div className="mobile-shell">
      <header className="top-header mobile-top-header">
        <Link to={logoTarget} className="mobile-top-header__logo">
          <LogoMark size={38} variant="wordmark" />
        </Link>
        {/* Identitas ringkas menggantikan wordmark pada viewport handphone. */}
        <div className="mobile-shell__identity mobile-shell__store-wrap">
          <strong className="mobile-shell__store">{connection.storeName || "MikroKas"}</strong>
          <div className="mobile-top-header__chips">
            <span className="mobile-conn-chip">
              <span className="mobile-conn-chip__dot" aria-hidden="true" />
              Terhubung
            </span>
            <span className="mobile-mode-chip">
              <span className="material-symbols-outlined" aria-hidden="true">
                {isHttpsEndpoint ? "vpn_lock" : "lan"}
              </span>
              {connectionLabel}
            </span>
          </div>
        </div>
        <div className="mobile-top-header__right">
          {currentUser && (
            <span className="mobile-top-header__user" title={currentUser.nama_lengkap || currentUser.username}>
              {currentUser.nama_lengkap || currentUser.username}
            </span>
          )}
          {showProductSearch && (
            <NavLink to="/produk" className="mobile-top-header__icon-btn" aria-label="Cari produk">
              <span className="material-symbols-outlined">search</span>
            </NavLink>
          )}
          {onLogout && (
            <button
              type="button"
              className="btn-secondary mobile-top-header__logout mobile-logout-btn"
              onClick={onLogout}
              disabled={loggingOut}
            >
              {loggingOut ? "Keluar…" : "Keluar"}
            </button>
          )}
          <button
            type="button"
            className="mobile-top-header__icon-btn mobile-top-header__notif"
            aria-label="Notifikasi dan menu"
            aria-haspopup="dialog"
            aria-expanded={drawerOpen}
            onClick={() => setDrawerOpen((prev) => !prev)}
          >
            <span className="material-symbols-outlined" aria-hidden="true">notifications</span>
            <span className="mobile-top-header__notif-dot" aria-hidden="true" />
          </button>
          {onLogout && (
            <button
              type="button"
              className="mobile-shell__logout"
              aria-label="Keluar dari aplikasi"
              onClick={onLogout}
              disabled={loggingOut}
            >
              <span className="material-symbols-outlined" aria-hidden="true">logout</span>
            </button>
          )}
        </div>
      </header>

      <main
        className="mobile-main"
        onTouchStart={isClientMobile ? undefined : onTouchStart}
        onTouchEnd={isClientMobile ? undefined : onTouchEnd}
      >
        {showQuickActions && (
          <section className="mobile-quick-actions" aria-label="Aksi cepat">
            {quickActions.map((action) => (
              <Link key={action.key} to={action.to} className="mobile-quick-action">
                <span className="mobile-quick-action__icon material-symbols-outlined" aria-hidden="true">
                  {action.icon}
                </span>
                <span className="mobile-quick-action__label">{action.label}</span>
              </Link>
            ))}
            <button
              type="button"
              className="mobile-quick-action"
              onClick={() => setDrawerOpen(true)}
            >
              <span className="mobile-quick-action__icon material-symbols-outlined" aria-hidden="true">
                more_horiz
              </span>
              <span className="mobile-quick-action__label">Lainnya</span>
            </button>
          </section>
        )}
        <Outlet />
      </main>

      <nav
        className={`bottom-nav mobile-bottom-nav${isClientMobile ? " mobile-bottom-nav--client" : ""}`}
        aria-label="Navigasi utama"
      >
        {navItems.map((item) => {
          const itemActive = isClientMobile
            ? item.tab === activeTab
            : location.pathname === item.path;
          const itemClass = `nav-item${itemActive ? " active" : ""}`;
          const itemContent = (
            <>
              <span className="material-symbols-outlined">{item.icon}</span>
              <span className="nav-label">{item.label}</span>
            </>
          );
          // Link (bukan NavLink) agar 4 tab yang berbagi pathname "/" tidak
          // semuanya dianggap aktif; hanya satu yang memakai aria-current.
          if (isClientMobile) {
            return (
              <Link
                key={item.path}
                to={item.path}
                className={itemClass}
                aria-current={itemActive ? "page" : undefined}
                onClick={() => setDrawerOpen(false)}
              >
                {itemContent}
              </Link>
            );
          }
          return (
            <NavLink
              key={item.path}
              to={item.path}
              end={item.path === "/"}
              className={itemClass}
              aria-current={itemActive ? "page" : undefined}
              onClick={() => setDrawerOpen(false)}
            >
              {itemContent}
            </NavLink>
          );
        })}
        {isClientMobile && (
          <button
            type="button"
            className={`nav-item nav-item--button${drawerOpen ? " active" : ""}`}
            onClick={() => setDrawerOpen((prev) => !prev)}
            aria-expanded={drawerOpen}
            aria-haspopup="dialog"
          >
            <span className="material-symbols-outlined">more_horiz</span>
            <span className="nav-label">Lainnya</span>
          </button>
        )}
        {!isClientMobile && (
          <button
            type="button"
            className={`nav-item nav-item--button${drawerOpen ? " active" : ""}`}
            onClick={() => setDrawerOpen((prev) => !prev)}
            aria-expanded={drawerOpen}
          >
            <span className="material-symbols-outlined">more_horiz</span>
            <span className="nav-label">Lainnya</span>
          </button>
        )}
      </nav>

      {drawerOpen && (
        <div className="mobile-drawer-backdrop" onClick={() => setDrawerOpen(false)}>
          <div className="mobile-drawer-sheet" onClick={(e) => e.stopPropagation()} role="dialog" aria-label="Menu lainnya">
            <div className="mobile-drawer-handle" />
            <div className="mobile-drawer-header">
              <div>
                <strong>{currentUser?.nama_lengkap || currentUser?.username || "Pengguna"}</strong>
                <span>{currentUser?.role || "operator"}</span>
              </div>
              {onLogout && (
                <button type="button" className="btn-secondary" onClick={onLogout} disabled={loggingOut}>
                  <span className="material-symbols-outlined">logout</span>
                  {loggingOut ? "Keluar…" : "Keluar"}
                </button>
              )}
            </div>
            {isClientMobile && (
              <div className="mobile-drawer-connection">
                <span className="material-symbols-outlined" aria-hidden="true">dns</span>
                <div>
                  <strong>{connection.storeName || "Server MikroKas"}</strong>
                  <span>{connection.endpoint || connectionLabel}</span>
                </div>
              </div>
            )}
            <div className="mobile-drawer-grid">
              {allowedDrawerRoutes.map((route) => (
                <button
                  key={route.path}
                  type="button"
                  className={`mobile-drawer-item${location.pathname === route.path ? " is-active" : ""}`}
                  onClick={() => {
                    setDrawerOpen(false);
                    navigate(route.path);
                  }}
                >
                  <span className="material-symbols-outlined">{route.icon}</span>
                  <span>{route.label}</span>
                </button>
              ))}
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
