# Consolidated Goldfish Review Report

- **Target:** `docs/designs/client-host-mode-switch-design.md`
- **Mode:** Uninterrupted (Stages 5 → 9)
- **Date:** 2026-12-12
- **Stage reports:**
  - `zoom_out_report.md` (Stage 5)
  - `comprehension_report.md` (Stage 6)
  - `critic_report.md` (Stage 7)
  - `intermediate_zoom_out_report.md` (Stage 8)
  - `implementation_readiness_report.md` (Stage 9)

## Verdict

**Not ready for implementation.** The backend instincts are correct and every reuse claim checked holds. The over-build is in the new frontend surfaces: the design proposes a new first-run page, a `firstRun` mode inside `Profile.jsx`, a third mode-selection UI, and a new public endpoint contract that conflicts with the documented architecture. Two blocker-level authorization/atomicity regressions are unresolved. The document must be revised before a worker starts.

The smallest coherent shape is roughly five edits across four files and one route, not two new components, one new page, one new prop contract, four CSS blocks, one new command, two new structs, and a second first-run flow.

---

## 🔴 Blockers

### BL1 — Pre-login mode switching is unauthenticated and can re-role a working device
`require_admin_when_logged_in` returns `Ok(())` when no session exists (`user_cmd.rs:718-729`), so "legal pre-login" means "no authorization". `set_runtime_mode` also starts/stops the LAN server immediately (`lan_server_cmd.rs:583-600`). Anyone at a Host's Login screen can demote it to `client_pc`/`standalone`, killing connected clients mid-shift. A Client has `setup_completed = 1` and still holds `admin`/`admin` (Client first-run writes no admin password), so promoting it to `server` starts a LAN server that passes `ensure_setup_completed` and serves the cache with default credentials.

**Action:** add one guard inside `set_runtime_mode` — allow `standalone ⇄ client_pc` freely; refuse entering/leaving `server` when `setup_completed = 1` and no admin session. No new command. Add tests for both directions.

### BL2 — First-run writes `mode` at card selection, splitting the atomic setup
The existing wizard invariant is "`complete_initial_setup` once at submit; cancel = zero writes". Calling `set_runtime_mode` on card tap persists `mode = server` with `setup_completed = 0`, and the LAN server listens while `admin`/`admin` is live (`/api/health`, `/api/pairing/verify`, `/api/auth/login` are not gated by `ensure_setup_completed`).

**Action:** role cards set React state only. Persist mode once at the end through `complete_initial_setup`, which already starts the server for `server` mode (`setup_cmd.rs:241-246`).

### BL3 — The `SetupWizard` replacement is not justified
`src/pages/SetupWizard.jsx` already shows role cards first, calls `complete_initial_setup` once, reuses `useServerConnection`/`probe_server_health`, and carries server bind-failure recovery, offline Client recovery, pending-transaction guard, and `reset_client_pc_device_config`. The design describes this as missing and replaces it with `FirstRunSetup` + `Profile firstRun`, while WP-B never deletes the old file, leaving two first-run surfaces.

**Action:** keep `SetupWizard`. Make only the real deltas: the Client step reuses `ServerConfigModal`, and the Host step gains the full Profile fields by extracting a shared `StoreProfileForm` from `Profile.jsx` (explicit scope addition because the user chose the existing store-profile flow). Do not add a second first-run page.

### BL4 — `complete_initial_setup` contract is misstated
(a) The command takes one `input: SetupInput`; callers do `invoke("complete_initial_setup", { input })` (`SetupWizard.jsx:342`). The doc writes `complete_initial_setup({ mode, ... })`, which would fail deserialization.
(b) "Only updates `nama_toko`" is false: `apply_setup` also rewrites `users.password_hash`, mode/port/`server_ip`, and the flag.
(c) §4.3 says "no contract change" while §3 redefines the flow.

**Action:** publish one authoritative signature block: `invoke("complete_initial_setup", { input: { mode, server_port, nama_toko, admin_password, server_ip } })`, and state what it writes. Mark the prior design's §5.3 as superseded.

### BL5 — Public price endpoint breaks the documented architecture contract and is unthrottled
`lan-mobile-store-ui-architecture.md` §3.2 and `lan-mobile-store-ui-design.md` §2.1 enumerate the public surface exhaustively (`/api/health`, `/api/pairing/verify`, `/api/auth/login`). The new route adds a fourth without amending either doc. `record_inbound_attempt` is telemetry, not throttling; `with_db` holds the single `Mutex<Connection>`, so an unauthenticated full-table query can starve every local command.

**Action:** amend both docs in the same change; reuse `auth::RateLimiter` (`state.rate.allow(&ip)`, as on pairing/login at `routes.rs:143,171`); reuse one field-filtered projection shared with `/api/catalog/sync`; add a `limit`/`?since` cap or an explicit accepted-risk line.

### BL6 — Missing "Alternatif yang Ditolak" and "Risiko & Mitigasi" sections
The standard fails a spec with a single path and no documented rejections, and requires failure modes, security, scalability, and mitigation. Only Keputusan 1 has a rejected alternative.

**Action:** add one four-row alternatives table (public vs authenticated price endpoint vs cache-at-setup; replace vs extend `SetupWizard`; per-request fetch vs signed snapshot; pre-login switcher vs reset/re-auth) and one risk table with a proving test per risk.

### BL7 — First-run Client reintroduces the lockout
`ServerConfigModal` defaults `allowClose={false}`; the `mode → configure → done` machine has no transition back to `mode`. A wrong IP or a down Host traps the user in the IP modal.

**Action:** `allowClose={true}` + `onCancel → mode` + explicit "Ganti peran"; cancel writes nothing.

### BL8 — Cek Harga field-name bug exists even on Host
`CekHarga.jsx` reads `p.nama_produk`/`p.barcode` (`:41-43, 267, 276`) while `ProdukKasir` exposes `nama`/`sku`/`skus` (`models/produk.rs:36-52`). Every row renders "-" today, on Host and Standalone too. The problem statement attributes the failure only to an empty Client cache.

**Action:** fix the field names; state that the fix repairs the Host path as well; use `list_produk_kasir` for the local branch.

### BL9 — `App.jsx` blocking branch is described with two predicates
§1 says it fires when `client_pc` and `server_ip` empty; the real condition is `mode === "client_pc" && (!runtimeConfig.server_ip || (showServerConfig && !currentUser))` (`App.jsx:546`). Two statements of one deletion target will produce a partial removal.

**Action:** quote the real condition and publish the ordered gate list (`mode` normalization → `setup_completed` gate → `client_pc` config branch → Login). State that `setup_completed` always wins.

### BL10 — Client status banner has no data source
`clientPcOfflineMode` is only set when a user exists (`App.jsx:341-357`); `Login.jsx:39-56` reads only `get_runtime_config`/`active_endpoint_url` and performs no health probe.

**Action:** name the probe (`probe_server_health`, non-writing), its owner (App state passed to Login), and the state machine (`unknown → checking → reachable | unreachable`) with re-probe triggers (mount, `runtime-config-changed`, window focus). Keep the existing event convention; do not add a parallel `onModeChanged` prop.

### BL11 — The "LAN-only" mitigation for the public endpoint is false under a Cloudflare tunnel
`src-tauri/src/lan_server/tunnel.rs:408` starts cloudflared with `--url http://127.0.0.1:{local_port}`, and `start_remote_tunnel` is registered (`lan_server_cmd.rs:853`, `lib.rs:390-393`). The tunnel proxies the **same** axum router, so `GET /api/catalog/public` becomes reachable at `https://<subdomain>.trycloudflare.com/api/catalog/public` whenever a tunnel is active. R1 claims the public surface is LAN-only.

**Action:** either reject non-LAN peers in the handler using the existing `is_local_lan_endpoint` helper (`lan_client/mod.rs:822`), or disable the route while a tunnel runs. State which in the plan and add a test.

---

## 🟡 Major

### Design / scope
- **M1 — Third mode-selection surface.** Mode options already render in `LanNetwork.jsx:878-919` and `SetupWizard`. Reuse `getRuntimeModesForPlatform` (`runtimeModes.js:86`); delete `getDesktopModeOptions()`. If a pre-login control is needed, make it one "Perangkat" button opening the existing `ServerConfigModal`, not a FAB + `ModeSwitcher` + banner + three CSS classes.
- **M2 — Three price-list contracts.** `produk_payload` (`routes.rs:372`) and `list_produk_kasir` (`produk_cmd.rs:289`) already exist. Use one field-filtered projection and one shared `effective_price` helper; the local branch delegates to `list_produk_kasir`.
- **M3 — New command shape.** Return `ClientError` (or justify `String`), use `origin` (server|local) + `stale: bool` instead of a four-state `source`, and reuse `lan_client::get_json(base_url, None, "/api/catalog/public")` (`lan_client/mod.rs:463`). Rename the command to `get_public_price_list` to avoid shadowing the module function.
- **M4 — Address precedence undefined.** Specify `active_endpoint_url` → `server_endpoints` → `server_ip:port`, or take a `RuntimeSnapshot` and reuse `all_endpoints()`/failover. `failover_endpoint`/`with_failover` operate on a `RuntimeSnapshot`, not a bare URL.
- **M5 — Discount validity undefined.** Define format (`YYYY-MM-DD`), timezone (local), inclusive end, `null`/empty = no expiry, unparseable = expired; say whether the server pre-computes the effective price or the frontend compares dates.
- **M6 — Payload contract mismatch.** §4.1 emits `synced_at` and `toko.nama_toko`; the client struct has neither. Include them (with a "Cache per <date/time>" badge) or delete them. `skus` must always be an array (`#[serde(default)]`).
- **M7 — First-run Host drops the port field and bind-failure branch.** Restore both (reuse `SetupWizard.jsx:951-967, 1000-1065`), or state "port fixed at 8080 during first-run, changeable in `/jaringan`" and define the done-screen failure state.
- **M8 — First-run done screen contradicts the flow.** Keputusan 4 says summary + Mulai Pakai → `onDone()`; §4.8 adds an `IP:Port` and a `/jaringan` button "after login". Consolidate into one description; a pre-login screen cannot link into an admin-only route.
- **M9 — `ServerConfigModal.onConnected` is overloaded.** It means "connection saved, refresh" in `App.jsx` and "setup complete, call `complete_initial_setup`" in the new flow; the IP is written twice. Define the callback contract for both consumers.
- **M10 — `ModeSwitcher` has no file path.** Add `src/components/lan/ModeSwitcher.jsx` with a props contract, or state "inline inside `Login.jsx`".
- **M11 — Client authentication is never explained.** State whether Client login is validated by the Host over LAN or uses a local user table, and how a Client admin is bootstrapped.
- **M12 — `client_pc` without `server_ip` has no Cek Harga outcome.** Define the `source`/warning for that state; the edge-case table currently gives the wrong message.
- **M13 — Cache population is assumed.** Link the existing sync path or state that the cache fills on first login; do not seed it inside `test_and_save_server_connection` (Stage 8 M6: turns a probe into a sync trigger).
- **M14 — `server_id` in the cache payload is unnecessary.** One store, one Host (non-goal); the `warning` already covers staleness.

### Implementation readiness
- **M15 — WP-A test files missing.** Add `src-tauri/src/lan_server/tests.rs` and `src-tauri/src/lan_client/tests.rs`; reuse `test_db`/`set_runtime`/`seed_product` and `spawn_mock_health`; make `public_price_list_payload` `pub(crate)`.
- **M16 — WP-B is monolithic.** Split into B1 `CekHarga`, B2 Login/Perangkat, B3 App gate + `SetupWizard` extension. Give each a "Done when".
- **M17 — WP-C has no owner and no expected outcomes.** Assign the orchestrator or a worker; add expected observables per step (reference the ACs); use `<server_port>`, not hardcoded 8080; add the fresh-DB procedure.
- **M18 — Documentation amendment unowned.** Add the two `.md` paths to WP-A (or a small WP-D) with the exact rows to change.
- **M19 — Rate limiting / query cap unstated in the plan.** Add "apply `state.rate`" + a 429 test, or an explicit accepted-risk line.
- **M20 — Role-card write belongs to neither WP.** Record the resolved rule ("cards set state only; persist once via `complete_initial_setup`").
- **M21 — `Profile` first-run contract under-specified.** Publish props (`firstRun`, `onFirstRunComplete`) and the exact `invoke("complete_initial_setup", { input: { mode, nama_toko, admin_password } })`; read `nama_toko` from `get_toko` after save.
- **M22 — WP-B implements a design the reviews block.** Do not dispatch WP-B until BL1's asymmetric guard is in §4.5 and WP-B.

---

## 🟢 Nits

- Merge duplicate problem items 2 and 4; the doc claims five problems but delivers four.
- Expand "FAB" on first use ("tombol aksi mengambang (FAB)").
- Standardize terminology: Host vs "Host (Server LAN)"; "Mode" / "Ganti Mode" / `ModeSwitcher`; "first-run" / `FirstRunSetup` / "setup awal"; "profil toko" vs sibling's "identitas toko"; "cache sinkron terakhir" / "Cache terakhir".
- Drop uncalibrated claims: "Pengguna sudah menyetujui trade-off ini" (no link), "akar masalah", "tanpa manfaat", "selalu memanggil".
- Resolve open either/or: "Ganti Mode … (atau logout)"; "ikon `swap_horiz` (atau `devices`)"; "biasanya `refreshRuntimeAndUser`"; "selain label mode bila diperlukan".
- `synced_at` is emitted but not consumed; `ServerManagedBanner` is undefined; "password admin + konfirmasi" is ambiguous.
- `Result<PublicPriceList, String>` flattens `ClientError`; add a clause or use `ClientError`.
- `getDesktopModeOptions()` duplicates `getRuntimeModesForPlatform`; delete it.
- Label rename ripples into `/jaringan` and `SetupWizard`; state "global, intentional".
- Heading language is mixed (English `## Detailed Implementation Plan`, Indonesian `### Risiko`); pick one.
- "WP" is never expanded; "peran" is overloaded (device role vs agent role); `@Frontend Designer = src/** + CSS` is redundant.
- WP-A over-serializes WP-B: only `CekHarga` needs WP-A; B2/B3 can start in parallel.
- Add a proving test per risk (R1 → serialized-key assertion; R4 → no-`Authorization` assertion).

---

## Traceability Matrix

| Raw finding | Consolidated action |
|---|---|
| Stage 5 B1/B2, Stage 7 S1, Stage 8 B1 | BL3 |
| Stage 5 M1/M2, Stage 7 S7, Stage 8 N1 | M1 |
| Stage 5 M3, Stage 7 D3/D4/S11, Stage 9 M18/M19 | BL5, M18, M19 |
| Stage 5 M4, Stage 7 D1, Stage 8 M3 | BL1 |
| Stage 5 M5, Stage 7 S13 | BL8, M2 |
| Stage 5 M6 | M3 |
| Stage 5 F1/F2/F3/F4 | BL1, BL2, BL7 |
| Stage 5 F5 | M13 |
| Stage 6 #1–#13 | M11, M12, M4, M6, M9, BL9, BL10 |
| Stage 7 D2 | BL2 |
| Stage 7 D5 | M6, M14 |
| Stage 7 D6 | BL10 |
| Stage 7 D7/S4 | BL9 |
| Stage 7 D8/S8 | M7 |
| Stage 7 D9/D10/S3 | BL6 |
| Stage 7 D11/S2 | BL4 |
| Stage 7 D12 | M4 |
| Stage 7 S5/S6/S9/S10 | M9, M10, M8 |
| Stage 7 S12 | M6 |
| Stage 8 M1–M6 | M2, M3, BL1, BL10, M14, M13 |
| Stage 9 #1–#16 | M15–M22 |
| Style findings | Nits |

---

## Recommended Smallest Coherent Shape

1. `src/App.jsx:546-567` → delete the blocking branch; `allowClose` → `true`; keep `SetupWizard` at the `setup_completed` gate; publish the ordered gate list.
2. `src/pages/Login.jsx` → one "Perangkat" action that opens the existing `ServerConfigModal` (recovery + IP). Add a Mode control only if it is one button; pre-login switching is limited to `standalone ⇄ client_pc` (one guard in `set_runtime_mode`); `server` stays admin-gated or first-run.
3. `src/pages/CekHarga.jsx` → fix `nama`/`sku`/`skus`; local path via `list_produk_kasir`; Client path via one thin command over `get_json(…, None, "/api/catalog/public")` returning `ClientError` + `origin`/`stale`.
4. `src-tauri/src/lan_server/routes.rs` → one field-filtered projection reused by `/api/catalog/sync` and the public route, behind `ensure_setup_completed` + `state.rate.allow`; amend the architecture/design docs.
5. `src/pages/SetupWizard.jsx` → keep it; Client step reuses `ServerConfigModal`; Host step gains a shared `StoreProfileForm` extracted from `Profile.jsx` (explicit scope addition for the user's chosen flow); `complete_initial_setup` stays the single atomic writer.

That is roughly five edits across four files and one route.

---

## Open Decisions for the Author

1. **Scope of first-run.** Keep `SetupWizard` and add the full Profile fields to its Host step (recommended), or keep the current compact name+password form and leave Profile as a post-login page?
2. **Pre-login mode switching.** Limit it to `standalone ⇄ client_pc` (recommended, preserves recovery without anonymous Host demotion), or allow full switching with a confirmation?
3. **Public endpoint exposure.** Anonymous + rate-limited + minimal fields (matches the user's stated requirement), or a device-scoped capability token that still needs no user login?

---

## Stage 9 Codebase Details — Verified Findings

All WP-A/WP-B files exist except `src/pages/FirstRunSetup.jsx` (correctly marked new). `cargo test --lib` is valid (`src-tauri/Cargo.toml:10-15`); `npm run build` exists. The following claims were checked against the code.

### Blocker
- **CD1 — R1's "LAN-only" mitigation is false.** `src-tauri/src/lan_server/tunnel.rs:408` starts cloudflared with `--url http://127.0.0.1:{local_port}`; `start_remote_tunnel` is registered (`lan_server_cmd.rs:853`, `lib.rs:390-393`). The tunnel proxies the same router, so the public route is reachable at `https://<subdomain>.trycloudflare.com/api/catalog/public`. Use `is_local_lan_endpoint` (`lan_client/mod.rs:822`) or disable the route while a tunnel runs. (Added as BL11.)

### Major
- **CD2 — `complete_initial_setup` call contract is never stated and the doc's call is wrong.** The command is `pub fn complete_initial_setup(app, state, input: SetupInput)` (`setup_cmd.rs:226-230`). Callers must use `invoke("complete_initial_setup", { input })`; the doc's `complete_initial_setup({ mode, ... })` fails at the Tauri arg boundary. (BL4.)
- **CD3 — WP-A's file boundary omits every test file.** Tests must live in `src-tauri/src/lan_server/tests.rs` (`test_db:16`, `produk_payload` tests `:507,:517`), `src-tauri/src/lan_client/tests.rs` (`spawn_mock_health:835`), and the `lan_client_cmd.rs` test module (`:738-757`). No file is marked Modify/Delete. (M15.)
- **CD4 — Cache-fallback test has no testable seam.** A Tauri command with `AppHandle`/`State<DbState>` cannot be constructed in `cargo test --lib`; the only existing command test covers `is_retryable_transport_error` (`:742-757`), and `spawn_mock_health` only serves `/api/health`. Extract a pure `resolve_price_list(conn, mode, base_url)` and name the mock. (M15.)
- **CD5 — `skus` dependency is unstated.** `produk_payload` selects `sku` but not `skus` (`routes.rs:372-421`); `list_produk_kasir` sets `skus: Vec::new()` (`produk_cmd.rs:417`); `produk_sku` is created lazily by `ensure_produk_sku` (`produk_cmd.rs:53-65`). The new payload must join `produk_sku` with a table-existence guard, and tests must assert the empty/present case. (M6.)
- **CD6 — No limit/rate-limit decision.** `list_produk_kasir` clamps to 50 (`produk_cmd.rs:300`); the new payload has no limit. `state.rate.allow(&ip)` exists (`routes.rs:141-150`). (BL5/M19.)
- **CD7 — WP-C step 4 will not start the Host after a Client→Host switch.** `set_runtime_mode` calls `start_lan_server` (`lan_server_cmd.rs:583-590`), which runs `validate_server_start_preconditions` (`lan_server/mod.rs:480-530`) and rejects a bcrypt-valid `"admin"` password. A Client has `setup_completed = 1` but still holds `admin/admin`, so the mode is saved but the server does not start. The AC's "server starts" claim is wrong; the expected outcome is mode saved + `get_lan_server_status` default-password error + Login shows the failure.
- **CD8 — `SetupWizard.jsx` is left undecided.** `App.jsx:74` imports it; `App.jsx:570-579` renders it. The plan creates `FirstRunSetup` and changes the gate but never marks the old file for deletion or modification. (BL3.)
- **CD9 — "Hapus blokir `client_pc`" is ambiguous.** `App.jsx` has three `client_pc` blocks: `:545` (the blocker to delete), `:599` (login-tree IP modal, keep), `:779` (post-login "Atur IP" modal, keep). The plan must cite `:545-566` and state that `:599` and `:779` stay.
- **CD10 — The claim that an existing `complete_initial_setup` test will keep passing is false.** No test calls `complete_initial_setup`; existing tests exercise the pure helper `apply_setup` (`setup_cmd.rs:583-808`), including `client_pc_wajib_server_ip` (`:758`) and `client_pc_tidak_menulis_toko_atau_password` (`:708`). Say "the existing `apply_setup` tests".

### Nits
- **CD11 — `ModeSwitcher` has no file path or props contract.** Inline in `Login.jsx` vs `src/components/lan/ModeSwitcher.jsx`; name one and give props (`runtimeConfig`, `onModeChanged`, `onOpenServerConfig`).
- **CD12 — `Profile` pre-login render depends on `ToastProvider`.** `Profile.jsx:31` takes no props and calls `useToast()` (`:4,:34`); `App.jsx:572-578` wraps `SetupWizard` in `ToastProvider`. The replacement must keep the wrapper.
- **CD13 — "tiga fase" conflicts with three role cards.** Say "three states" or "three role cards".
- **CD14 — `getDesktopModeOptions()` duplicates `getRuntimeModesForPlatform` (`runtimeModes.js:86-89`).** Reuse the existing export.

### Verified correct (no action)
- `ensure_setup_completed` (`routes.rs:47`) is applied to pairing (`:69`); `build_router` (`:75-93`) has no public catalog route.
- `with_failover` (`lan_client_cmd.rs:95`), `failover_endpoint` (`:39`), `snapshot` (`:20-22`), `lan_client::get_json(base_url, Option<&str>, path)` (`lan_client/mod.rs:464-477`), and `RuntimeSnapshot::base_url()` (`:345-365`) exist and support a token-less pre-login fetch.
- `set_runtime_mode` is at `lan_server_cmd.rs:556`; `require_admin_when_logged_in` returns `Ok(())` with no session (`user_cmd.rs:718-728`).
- `save_toko` rejects only client modes via `reject_client_write` (`lan_server_cmd.rs:315-320`; test `:1401-1413`).
- `SetupInput` fields (`setup_cmd.rs:44-53`) and the `client_pc` `server_ip` requirement (`:163-168`) match.
- `ConnectInfo` is wired (`lan_server/mod.rs:608-611`); server binds `0.0.0.0` (`:559`), default port 8080 (`db.rs:291`, `lan_server_cmd.rs:1094`).
- `get_lan_server_status` is registered (`lib.rs:382`).

## Updated Traceability

| Raw finding | Consolidated action |
|---|---|
| Stage 9 CD1 | BL11 |
| Stage 9 CD2 | BL4 |
| Stage 9 CD3/CD4/CD5/CD6/CD10 | M15, M6, BL5, M19 |
| Stage 9 CD7 | M7, BL1 (expected server-start failure) |
| Stage 9 CD8/CD9 | BL3, BL9 |
| Stage 9 CD11–CD14 | M10, CD12, CD13, M1 |

## Final Recommendation

The design is **not ready**. Revise it to the smallest coherent shape before implementation:

1. Delete only `App.jsx:545-566`; set `allowClose` true; keep `App.jsx:599` and `:779`; keep `SetupWizard` at the `setup_completed` gate.
2. Add one asymmetric guard in `set_runtime_mode` (`standalone ⇄ client_pc` free; `server` admin-gated/first-run). No new command.
3. Keep `SetupWizard`; Client step reuses `ServerConfigModal`; Host step gains a shared `StoreProfileForm` extracted from `Profile.jsx` (explicit scope addition). `complete_initial_setup({ input })` stays the single atomic writer.
4. Fix `CekHarga` field names; local branch via `list_produk_kasir`; Client branch via one thin command over `get_json(…, None, "/api/catalog/public")` returning `ClientError` + `origin`/`stale`.
5. One field-filtered projection reused by `/api/catalog/sync` and the public route; `ensure_setup_completed` + `state.rate.allow` + a non-LAN/tunnel guard; amend the architecture/design docs.
6. Add the Alternatives and Risks sections; state the `complete_initial_setup` signature once; add the test files and the pure `resolve_price_list` seam.
