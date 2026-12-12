# Goldfish Annotated Review Report

**Target:** `docs/designs/client-host-mode-switch-design.md` (full file)
**Source findings:** `docs/reviews/client-host-mode-switch/consolidated_review_report.md`
**Status:** resolved (auto-accept; keputusan 1C + 2B)

## Prioritized Findings & AI Suggestions

### BL1 — Pre-login mode switching is unauthenticated [`egm-design`] — Severity: Blocker
- **Affected scope:** §3 Keputusan 1, §4.5, §4.7
- **Discrepancy:** `require_admin_when_logged_in` returns `Ok(())` with no session, so anyone at Login can demote a Host or promote a Client into a server with default `admin/admin` credentials.
- **AI Suggestion:** **ESCALATE** (product policy) + **PROPOSE FIX** (technical guard)
- **Justification:** The critique is accurate, but the fix conflicts with the user's explicit request that Login lets the user choose Host or Client. The user must choose the policy. The technical guard is safe and can be applied once the policy is chosen.
- **Proposed Edit:**
  - Location: §3 Keputusan 1.
  - Change: add a guard in `set_runtime_mode`: allow `standalone ⇄ client_pc` freely; for `server`, require `setup_completed == 0` (first-run) or an admin session. Add tests for both directions. **Needs user confirmation because it limits the Login Mode picker.**

### BL2 — First-run writes `mode` at card selection [`egm-design`] — Severity: Blocker
- **Affected scope:** §3 Keputusan 4 step 2, §4.8, §5
- **Discrepancy:** Calling `set_runtime_mode` on card tap persists `mode = server` with `setup_completed = 0` and starts the server before a password exists.
- **AI Suggestion:** **PROPOSE FIX**
- **Justification:** Valid; the existing wizard's invariant is one atomic write at submit.
- **Proposed Edit:** Role cards set React state only. Persist mode once at the end through `complete_initial_setup` (which starts the server for `server` mode). Delete the "mode written on card tap" step from §3 and §4.8.

### BL3 — `SetupWizard` replacement is unjustified [`egm-zoom-out`, `egm-structural`] — Severity: Blocker
- **Affected scope:** §1 item 5, §3 Keputusan 4, §4.8, WP-B
- **Discrepancy:** `SetupWizard.jsx` already shows role cards, calls `complete_initial_setup` once, and carries bind-failure/offline/pending-queue/reset recovery. The design replaces it and never deletes it.
- **AI Suggestion:** **PROPOSE FIX**
- **Justification:** Valid. Keep the working wizard; add only the user-requested Host store-profile step.
- **Proposed Edit:** Delete §4.8 `FirstRunSetup` and the `Profile firstRun` contract. Rewrite §3 Keputusan 4: keep `SetupWizard`; its Client step reuses `ServerConfigModal`; its Host step gains a shared `StoreProfileForm` extracted from `Profile.jsx` (explicit scope addition because the user chose the existing store-profile flow). Update WP-B file list to modify `SetupWizard.jsx` and extract `src/components/setup/StoreProfileForm.jsx`.

### BL4 — `complete_initial_setup` contract is misstated [`egm-structural`] — Severity: Blocker
- **Affected scope:** §3 Keputusan 4, §4.3, §4.8, AC6
- **Discrepancy:** The command takes `{ input: SetupInput }`; the doc calls it with a bare object. "Only updates `nama_toko`" is false; it also writes the admin hash, mode/port/`server_ip`, and the flag.
- **AI Suggestion:** **PROPOSE FIX**
- **Justification:** Valid; the exact signature is in `setup_cmd.rs:226-230`.
- **Proposed Edit:** Replace the call examples with `invoke("complete_initial_setup", { input: { mode, server_port, nama_toko, admin_password, server_ip } })` and state that it writes the admin password, mode/port/`server_ip`, and `setup_completed = 1`. Mark the prior design's §5.3 superseded.

### BL5 — Public endpoint breaks the architecture contract and is unthrottled [`egm-design`, `egm-structural`] — Severity: Blocker
- **Affected scope:** §3 Keputusan 2, §4.1, R1
- **Discrepancy:** `lan-mobile-store-ui-architecture.md` §3.2 and `lan-mobile-store-ui-design.md` §2.1 enumerate the public surface exhaustively. `record_inbound_attempt` is telemetry; `with_db` holds the single mutex.
- **AI Suggestion:** **PROPOSE FIX**
- **Justification:** Valid. The endpoint is still needed for pre-login prices; the contract and throttling must be fixed.
- **Proposed Edit:** In §3/§4.1: amend both docs; reuse `state.rate.allow(&ip)` (`routes.rs:143,171`); reuse one field-filtered projection shared with `/api/catalog/sync`; add a `limit` (or document an accepted cap) and a 429 test.

### BL6 — Missing Alternatives and Risks sections [`egm-design`, `egm-structural`] — Severity: Blocker
- **Affected scope:** whole document
- **Discrepancy:** The standard fails a single-path spec and requires failure modes/security/scalability/mitigation.
- **AI Suggestion:** **PROPOSE FIX**
- **Justification:** Valid and cheap.
- **Proposed Edit:** Add `## Alternatif yang Ditolak` (four rows) and `## Risiko & Mitigasi` (numbered risks with a proving test each).

### BL7 — First-run Client reintroduces the lockout [`egm-inventive-catalyst`] — Severity: Blocker
- **Affected scope:** §3 Keputusan 4 step 4, §4.8
- **Discrepancy:** `allowClose={false}` and no transition back to `mode`.
- **AI Suggestion:** **PROPOSE FIX**
- **Justification:** Valid; contradicts AC3.
- **Proposed Edit:** If the Client step stays in `SetupWizard`, set `allowClose={true}` and add `onCancel → mode` with a "Ganti peran" control; cancel writes nothing.

### BL8 — Cek Harga field-name bug exists even on Host [`egm-zoom-out`, `egm-structural`] — Severity: Blocker
- **Affected scope:** §1 item 1, §4.6, AC4
- **Discrepancy:** `CekHarga.jsx` reads `p.nama_produk`/`p.barcode`; `ProdukKasir` exposes `nama`/`sku`/`skus`.
- **AI Suggestion:** **PROPOSE FIX**
- **Justification:** Valid; this is the actual rendering bug.
- **Proposed Edit:** Change the filter/table to `nama`, `sku`, `skus`; state that the fix also repairs the Host path. Use `list_produk_kasir` for the local branch.

### BL9 — `App.jsx` blocking branch described with two predicates [`egm-structural`] — Severity: Blocker
- **Affected scope:** §1 item 3, §3 Keputusan 5, §4.7
- **Discrepancy:** The real condition is `mode === "client_pc" && (!runtimeConfig.server_ip || (showServerConfig && !currentUser))` (`App.jsx:546`). Three `client_pc` blocks exist (`:545`, `:599`, `:779`).
- **AI Suggestion:** **PROPOSE FIX**
- **Justification:** Valid.
- **Proposed Edit:** Cite `App.jsx:545-566` as the only deletion target; keep `:599` and `:779`. Publish the ordered gate list (`mode` normalization → `setup_completed` → `client_pc` config → Login).

### BL10 — Client status banner has no data source [`egm-design`, `egm-codebase-details`] — Severity: Blocker
- **Affected scope:** §4.5, §4.7
- **Discrepancy:** `clientPcOfflineMode` is only set when a user exists; Login performs no probe.
- **AI Suggestion:** **PROPOSE FIX**
- **Justification:** Valid.
- **Proposed Edit:** Use `probe_server_health` (non-writing) with the state machine `unknown → checking → reachable | unreachable`; re-probe on mount, `runtime-config-changed`, and window focus. Keep the existing event convention; drop the parallel `onModeChanged` prop.

### BL11 — "LAN-only" is false under a Cloudflare tunnel [`egm-codebase-details`] — Severity: Blocker
- **Affected scope:** R1, §4.1
- **Discrepancy:** `tunnel.rs:408` proxies the same router; the public route is reachable at the trycloudflare URL.
- **AI Suggestion:** **PROPOSE FIX**
- **Justification:** Valid and security-critical.
- **Proposed Edit:** Reject non-LAN peers in the handler using `is_local_lan_endpoint` (`lan_client/mod.rs:822`), or disable the route while a tunnel runs. Add a test. Update R1.

### M1–M4 — Mode UI duplication, price-list contracts, command shape, address precedence [`egm-zoom-out`] — Severity: Major
- **AI Suggestion:** **PROPOSE FIX**
- **Proposed Edit:** Reuse `getRuntimeModesForPlatform`; delete `getDesktopModeOptions()`. Use one field-filtered projection and one `effective_price` helper. Return `ClientError` (or justify `String`), use `origin` (server|local) + `stale: bool`, reuse `get_json(…, None, "/api/catalog/public")`, rename the command `get_public_price_list`. Specify `active_endpoint_url` → `server_endpoints` → `server_ip:port`, or take a `RuntimeSnapshot`.

### M5–M6 — Discount validity and payload mismatch [`egm-design`, `egm-structural`] — Severity: Major
- **AI Suggestion:** **PROPOSE FIX**
- **Proposed Edit:** Define `YYYY-MM-DD`, local time, inclusive end, `null`/empty = no expiry, unparseable = expired; state whether the server or frontend evaluates it. Include `synced_at` + `toko.nama_toko` with a "Cache per <date/time>" badge, or delete them. Make `skus` always an array with `#[serde(default)]`.

### M7–M9 — First-run port/bind failure, done screen, `onConnected` overload [`egm-design`, `egm-structural`] — Severity: Major
- **AI Suggestion:** **PROPOSE FIX**
- **Proposed Edit:** Restore the port field and bind-failure branch (reuse `SetupWizard.jsx:951-967, 1000-1065`), or state the fixed-8080 policy and the done-screen failure state. Consolidate the done-screen description; a pre-login screen cannot link into `/jaringan`. Define `ServerConfigModal.onConnected` for both consumers; avoid the double IP write.

### M10–M14 — Switcher path, Client auth, `client_pc` Cek Harga, cache population, `server_id` [`egm-comprehension`, `egm-zoom-out`] — Severity: Major
- **AI Suggestion:** **PROPOSE FIX**
- **Proposed Edit:** Give `ModeSwitcher` a file path and props (or inline it). Add a paragraph on Client authentication (Host-validated `lan_login`; Client admin comes from the Host). Define the `client_pc`-without-`server_ip` Cek Harga outcome. Link the existing sync path; do not seed the cache inside `test_and_save_server_connection`. Remove `server_id` from the payload.

### M15–M22 — Implementation readiness [`egm-implementation-readiness`, `egm-codebase-details`] — Severity: Major
- **AI Suggestion:** **PROPOSE FIX**
- **Proposed Edit:** Add the test files (`lan_server/tests.rs`, `lan_client/tests.rs`, `lan_client_cmd.rs` test module); extract a pure `resolve_price_list(conn, mode, base_url)`; split WP-B into B1 `CekHarga`, B2 Login/Perangkat, B3 App gate + `SetupWizard`; assign WP-C; add the doc-amendment task; state the rate-limit decision; record the role-card rule; publish the `Profile`/`SetupWizard` first-run contract; do not dispatch WP-B until BL1 is decided.

### Nits — Severity: Nit
- **AI Suggestion:** **PROPOSE FIX** for cheap ones, **DECLINE** for cosmetic-only.
- **Proposed Edit:** Merge duplicate problem items; expand "FAB"; standardize terminology; drop uncalibrated approval claims; resolve open either/or; delete `getDesktopModeOptions()`; state the label rename is global; pick one heading language; expand "WP"; rename "peran" to "pembagian tugas agen"; drop the redundant "+ CSS"; add a proving test per risk.

## ESCALATIONS (need user decision)

1. **BL1 policy:** the reviewers require limiting pre-login switching to `standalone ⇄ client_pc` and gating `server`. Your requirement 2 says the Login Mode picker should let the user choose Host or Client. Choose:
   - (a) apply the asymmetric guard (safe; switching to Host pre-login needs first-run or admin),
   - (b) allow full switching with a confirmation dialog (matches your request; weaker security),
   - (c) allow full switching only when `setup_completed = 0` (first-run), otherwise require admin.
2. **BL3 scope:** keeping `SetupWizard` and adding the full Profile fields to its Host step is a scope addition. Confirm that the Host first-run should collect alamat/telepon/logo, not only nama toko + password.
