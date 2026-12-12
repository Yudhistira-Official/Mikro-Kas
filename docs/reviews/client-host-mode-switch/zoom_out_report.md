# Stage 5 — Initial Zoom Out Review

- **Target:** `docs/designs/client-host-mode-switch-design.md`
- **Reviewers:** `egm-zoom-out` (zoom-out-standard), `egm-inventive-catalyst` (Mode: REVIEW)
- **Date:** 2026-12-12

## Verdict

Changes required. Backend reasoning (Keputusan 1, 3, 5) is accurate against the codebase. The frontend half over-builds: it proposes a new first-run component and a third mode-selection UI while shipped code already covers most of the stated problems. Several contradictions remain between the design's promises and its mechanisms.

## Zoom-Out Findings

### Blocker

**B1 — `FirstRunSetup` replaces a working wizard that already does the claimed job.**
`src/pages/SetupWizard.jsx` already shows role cards first (`getRuntimeModesForPlatform`), calls `complete_initial_setup` once, reuses `useServerConnection`/`probe_server_health` for the Client IP step, and carries server bind-failure recovery, offline Client recovery (`get_offline_queue_status`), pending-transaction guard, and `reset_client_pc_device_config`. Replacing it with `FirstRunSetup` + a `firstRun` prop on `Profile.jsx` adds surface and drops resilience. WP-B does not even list deleting `SetupWizard.jsx`, leaving two competing first-run components.
*Minimal alternative:* keep `SetupWizard`; make only the two real deltas (Client step reuses the existing modal; Host step keeps its own validated name+password form). If the full `Profile` form (alamat/telepon/logo) is required at first run, state it as a scope addition.

**B2 — New mode-switch UI duplicates an existing escape hatch.**
Problems 3 and 4 are already solved by shipped code: `ServerConfigModal` invokes `reset_client_pc_device_config` (`ServerConfigModal.jsx:270`), which sets `mode = 'standalone'` and clears Client config (`setup_cmd.rs:342-390`); `allowClose` already exists as a prop, and the lock is only because `App.jsx:555` passes `Boolean(currentUser)`; `Login.jsx` already has a "Perbarui IP Server" button and `handleSwitchServer`. The minimal fix for the lock is one line in `App.jsx`, not a new Mode FAB + `ModeSwitcher` + status banner + CSS. The doc must first show why the existing modal path is insufficient.

### Major

- **M1 — `getDesktopModeOptions()` duplicates `getRuntimeModesForPlatform()`.** `runtimeModes.js:86-89` already exports the helper; `RuntimeConfig.platform_os` exists. A second helper creates two sources of truth.
- **M2 — Third copy of mode-selection UI.** Option rendering already exists in `LanNetwork.jsx:878-919` and `SetupWizard`. Extract one `ModeOptionList` or do not build a third.
- **M3 — New unauthenticated endpoint breaks the architecture invariant and skips the rate limiter.** `docs/architecture/lan-mobile-store-ui-architecture.md:127` states all endpoints except health/pairing/login require Bearer. `auth::RateLimiter` already sits on `LanServerState.rate` and is applied to pairing/login (`routes.rs:144,172`). `record_inbound_attempt` is telemetry, not throttling. Either route the public endpoint through the existing limiter and amend the architecture doc, or issue a device-scoped secret from `test_and_save_server_connection` and reuse authenticated `/api/catalog/sync`.
- **M4 — Pre-login switching is broader than the root problem.** Anyone at a Host PC can flip it to `standalone` and cut off Clients. R2 only covers `setup_completed = 0`. Minimal scope: allow pre-login switching away from and into `client_pc`, but leave `server ⇄ standalone` to the logged-in admin or first-run.
- **M5 — Two competing product-listing contracts; local branch ignores `list_produk_kasir`.** `list_produk_kasir` already returns the needed fields (+ `skus`). `CekHarga.jsx` reads `p.nama_produk`/`p.barcode`, which `ProdukKasir` does not expose — that is the actual bug, and it exists on standalone too. Fix the field names; delegate the local branch to `list_produk_kasir`.
- **M6 — New client command returns `Result<_, String>`, breaking the `ClientError` contract.** Every command in `lan_client_cmd.rs` returns `ClientError`, rendered through `formatPairingError`. Return `ClientError` or justify the deviation.

### Nit

- **N1 — Premature detail.** Literal Rust structs, handler bodies, and CSS class names belong in the implementation plan, not the architecture sections.
- **N2 — Renaming shared labels ripples.** `server`/`client_pc` labels are consumed by `LanNetwork` and `SetupWizard`; make the ripple explicit or map display names locally.
- **N3 — Banner reachability signal unspecified.** Name the source: `clientPcOfflineMode` from `App.jsx:341-357` or `probe_server_health`.
- **N4 — Four-state `source` union is more than needed.** Two questions (origin, stale) could be two fields.
- **N5 — Unresolved either/or.** §4.7 "tambah tombol Ganti Mode … (atau arahkan pengguna logout)" presents two behaviours as one bullet.

## Inventive-Catalyst Findings

### Major

**F1 — Pre-login mode switch: recovery vs. unauthenticated re-roleg.**
"no session" is treated as "no authorization requirement". Anyone at the Login screen can demote a healthy Host to `client_pc`/`standalone` or promote a Client into `server` (spinning up an embedded listener backed by an empty/stale DB). *Resolution:* asymmetric switching — allow `standalone ⇄ client_pc` freely, gate entering/leaving `server` behind first-run (`setup_completed == 0`) or a local admin confirmation. One extra guard branch, no new command.

**F2 — Public price endpoint: authentication vs. pre-login read.**
`ensure_setup_completed` is a liveness gate, not authorization; "LAN-only" is contradicted by the `0.0.0.0` bind; sibling public routes are rate-limited but this one is not. *Resolution:* capability-scoped read (reuse `device_secret` or a short-lived `catalog_token`) so configured Clients read pre-login while unconfigured peers cannot; at minimum reuse the existing rate limiter.

**F3 — First-run "atomic finalization" is not atomic.**
`save_toko` is called before `complete_initial_setup` sets the flag, so save-then-cancel leaves store data written with `setup_completed = 0`. R2 only covers the early-cancel window. *Resolution:* stage the `Profile` fields in `FirstRunSetup` state and commit once through `complete_initial_setup`; do not call `save_toko` during first-run. File uploads remain separate (accept that only the row is atomic).

**F4 — First-run Client step reintroduces the exact lockout the doc removes.**
`allowClose={false}` in first-run Client contradicts AC-3, and the `mode → configure → done` state machine has no transition back to `mode`. *Resolution:* `FirstRunSetup` owns navigation; `ServerConfigModal` emits `onConnected`/`onCancel`; `configure` is reversible to `mode`; add explicit back/"Ganti peran".

**F5 — Cek Harga cache gap for a freshly configured Client.**
A configured Client that never logged in shows `source = "none"`, but the config step is a connectivity-proof moment. *Resolution:* on successful `test_and_save_server_connection`, also call `/api/catalog/public` and seed the local price cache. Differentiate "Host belum selesai setup" from "Host tidak terjangkau".

### Nit

- **F6 — Two divergent catalog serializers.** Extract one `produk_row → price_item` mapper and one `effective_price(row)` helper shared by both payloads and the frontend badge.
- **F7 — Login over-coupled into a device-admin panel.** Extract one `DeviceSetup` surface reused by first-run, pre-login Mode, and optionally `/jaringan`; Login keeps only login + one "Perangkat" entry point.
- **F8 — Client status freshness unspecified.** Cache last-known health with a short TTL; revalidate on focus and `runtime-config-changed`; collapse the two refresh mechanisms (DOM event and `onModeChanged`) to one.

## Ideal Final Result

(1) price data seeded at configuration time so "follows Host" degrades to "last known" without login; (2) the pre-login endpoint is throttled and optionally capability-scoped; (3) mode switching is asymmetric — recovery free, re-roleg of a working Host gated; (4) first-run is staged, reversible, single-commit, owned by one `DeviceSetup` surface reused across first-run, pre-login, and `/jaringan`; (5) catalog derivation written once and status event-driven off `runtime-config-changed`. No new mode, no new command for mode writes, Client-read-only invariant intact.

## What the document gets right (keep)

- Keputusan 1: `set_runtime_mode` is genuinely callable pre-login; reusing it beats a new `*_public` command.
- Reuse of `snapshot` / `failover_endpoint` / `with_failover` / `is_retryable_transport_error`; `lan_client::get_json(base_url, None, path)` already supports a token-less GET, so the new client function is a small wrapper.
- `ensure_setup_completed` is the right gate; field minimization matches the existing `produk_payload` projection style.
- Keputusan 5's diagnosis is right; the fix is smaller than proposed.
- Context sufficiency passes; scope/non-goals and edge cases are clear.
