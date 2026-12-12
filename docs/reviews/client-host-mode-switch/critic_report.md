# Stage 7 — Critic Review

- **Target:** `docs/designs/client-host-mode-switch-design.md` (lines 1–279)
- **Reviewers:** `egm-design` (design_critic), `egm-structural`, `egm-style`
- **Standard:** `feature-spec-standard.md`

## Design Critic

### Blocker

**D1 — Pre-login mode switching is effectively unauthenticated and can convert a configured Client into a Host.**
`require_admin_when_logged_in` returns `Ok(())` when no session exists, so "legal pre-login" means "no authorization at all". `set_runtime_mode` also starts/stops the LAN server immediately. Consequences:
- Anyone at a Host's Login screen can switch it to `client_pc`/`standalone`, killing connected clients mid-shift and piling transactions into `offline_tx_queue`.
- A Client PC has `setup_completed = 1` and still holds the seeded `admin`/`admin` hash (Client first-run writes no admin password). Switching it to `server` starts a LAN server that passes `ensure_setup_completed` and serves the cache catalog with default admin credentials — credential/authority escalation.
*Recommendation:* do not expose `set_runtime_mode` pre-login. Add a pre-login `request_mode_switch` that records intent and requires the admin password when `setup_completed = 1`; keep the actual mode write admin-gated. Forbid `server` when the local DB is a client cache; require confirmation + password for server→client/standalone on an installed Host. Add tests for both directions.

**D2 — First-run writes `mode` at card selection, splitting the atomic setup and starting the server before a password exists.**
The existing wizard invariant is "`complete_initial_setup` once at submit; cancel = zero writes". Calling `set_runtime_mode` on card tap means cancelling leaves `mode = server` persisted with `setup_completed = 0`, and the LAN server listens while `admin`/`admin` is still live (`/api/health`, `/api/pairing/verify`, `/api/auth/login` are not behind `ensure_setup_completed`).
*Recommendation:* role cards set React state only. Persist mode once at the end through `complete_initial_setup`, which already starts the server for `server` mode.

### Major

**D3 — The public catalog endpoint silently breaks the documented security contract.** Contradicts `lan-mobile-store-ui-architecture.md` §3.2 and `lan-mobile-store-ui-design.md` §2.1, which list the public surface exhaustively. The "user approved" sentence is unsourced. *Recommendation:* amend both docs, add the endpoint row with threat model, replace the approval sentence with the concrete trade-off.

**D4 — Unauthenticated full-table query on the single `Mutex<Connection>` is a LAN-side starvation vector.** `with_db` holds the single DB mutex; the handler serializes the entire `produk` (+ `produk_sku`) table with no limit, pagination, or rate limiter. Any Wi-Fi peer can loop it and block every local Tauri command. *Recommendation:* add limit/`since` or pagination, reuse the pairing/login per-IP limiter, and preferably cache the serialized payload in `LanServerState`, invalidated on catalog writes.

**D5 — `source = "cache"` shows stale prices with no age and can show a different server's catalog.** `last_catalog_sync_at` exists but the response carries no `synced_at`; the badge only says "Cache terakhir". Sync upserts by `id`, so an old Host's catalog survives an endpoint switch. *Recommendation:* add `synced_at` and the serving `server_id`; render "Cache per <date/time>"; clear or mark the cache when the configured endpoint changes.

**D6 — The "Host tidak terjangkau" banner has no defined data source.** Login only reads `get_runtime_config`/`active_endpoint_url`; there is no health probe and the doc names no command. A frontend `fetch` would violate the Rust-only transport decision. *Recommendation:* name the probe, its timeout/retry, and the `unknown → checking → reachable | unreachable` state machine including re-probe triggers.

**D7 — Gate ordering between `FirstRunSetup`, the `client_pc` branch, and Login is undefined, and two sections contradict each other.** On a fresh install where the user picked Client and aborted, `mode = client_pc` and `setup_completed = 0`; §4.7 would render `FirstRunSetup` while Keputusan 5 says Login. *Recommendation:* publish the exact ordered gate list and state that `setup_completed` always wins.

**D8 — First-run Host drops the port input and the "server failed to start" branch.** The old design required a port and a retry. The new Host flow is Profile + password only; a bind failure is swallowed and the done screen shows `IP:Port` with no "not running" branch. *Recommendation:* keep the port field or state the fixed 8080 policy; define the done-screen failure state.

**D9 — Alternatives Rule not satisfied.** Only Keputusan 1 evaluates an alternative. None for: public vs authenticated price endpoint vs cache-at-setup; replacing vs extending `SetupWizard`; per-request fetch vs signed snapshot; pre-login switcher vs reset/re-auth. *Recommendation:* add an alternatives table per decision.

**D10 — No Risks & Mitigations section.** Risk text is scattered in single sentences. *Recommendation:* add `## Risiko & Mitigasi` with numbered risks and the test that proves each.

**D11 — `complete_initial_setup` contract is described inconsistently across the two design docs.** The prior doc's `SetupInput` has no `server_ip` field; this doc says it is required at `apply_setup`. *Recommendation:* list current struct fields verbatim and mark the prior doc's §5.3 superseded.

**D12 — The price-list address source is undefined, so remote/failover endpoints can be skipped.** `failover_endpoint`/`with_failover` operate on a `RuntimeSnapshot`, not a bare URL. *Recommendation:* specify precedence (`active_endpoint_url` → `server_endpoints` → `server_ip:port`) or take a `RuntimeSnapshot`.

### Nit

13. `source` is a free-form `String`; `skus` lacks `#[serde(default)]`. Use a serde enum and default.
14. `getDesktopModeOptions()` duplicates the Rust mode list; derive by filtering `RUNTIME_MODES`.
15. The label rename leaks into `/jaringan`; state that it is intentional and global, and drop the qualifier.
16. Two refresh mechanisms for one state change; keep the existing event convention.
17. `diskon_berlaku_sampai` validity is undefined; define it once and reuse server-side.
18. Command name shadows the module function; rename one.

## Structural

### Blocker

**S1 — Problem #5 rests on a premise the cited design and repo contradict.** `SetupWizard.jsx` is already role-based (role radiogroup, standalone/server branch with password, client_pc branch with IP+port, one `complete_initial_setup` call), and `device-role-first-run-setup-design.md` §4 specifies exactly "role card → 2A/2B". The doc proposes replacing a feature it describes as missing and never states a concrete defect. *Required:* restate the problem as a specific deficiency with affected lines, or drop the replacement and scope to Mode + Cek Harga.

**S2 — `complete_initial_setup` contract is misstated three ways.** (a) Argument shape is wrong: the command takes `input: SetupInput`; callers do `invoke(..., { input })`. (b) "only updates `nama_toko`" is false: `apply_setup` also rewrites `users.password_hash`, mode/port/`server_ip`, and the flag. (c) §4.3 says "no contract change" while §3 redefines the flow. *Required:* one authoritative signature block.

**S3 — Standard-mandated sections are missing.** The Alternatives Rule fails (only Keputusan 1 has a rejected alternative). Risks & Limits fails (only Keputusan 2 carries risk/mitigation). *Required:* an explicit "Alternatif yang Ditolak" section and a "Risiko & Mitigasi" section.

### Major

**S4 — The same `App.jsx` block is described with two predicates.** §1 says it fires when `client_pc` and `server_ip` empty; the actual condition also includes `(showServerConfig && !currentUser)`. Two statements of one deletion target will produce a partial removal.

**S5 — Authenticated offline banner: undefined component and admin-only command.** The "switcher yang sama" lives only in `Login.jsx` (not mounted post-login), and `set_runtime_mode` rejects a logged-in non-admin. Pick one behaviour and name the owner.

**S6 — `ModeSwitcher` has no declared location.** Every other artifact has a file path; the switcher does not. Add a file path and props contract.

**S7 — Duplicate helper contradicts the constants file's single-source contract.** `getRuntimeModesForPlatform` already exists. Also three label statements for the same mode.

**S8 — First-run Host loses the server port input.** The replaced design required a port; the new flow never collects one, yet the port-conflict edge case remains.

**S9 — Two different terminal states for first-run `done`.** Keputusan 4 says summary + Mulai Pakai → `onDone()`; §4.8 adds an `IP:Port` and a `/jaringan` button "after login". Consolidate.

**S10 — `ServerConfigModal.onConnected` is overloaded with two meanings.** It means "connection saved, refresh" in `App.jsx` and "setup complete, call `complete_initial_setup`" in the new flow; the IP is written twice.

**S11 — New public endpoint without an amendment declaration; related-docs list omits the PRD.** `lan-mobile-store-ui-design.md` §2.1 lists the public endpoints exhaustively. Add the amendment note and the PRD link.

**S12 — Public payload contract incomplete and conditionally shaped.** `synced_at` appears in §4.1 but nowhere else; `produk_sku` is created unconditionally but the doc treats it as optional; discount validity has no owner.

**S13 — Problem #1 under-reports the Cek Harga defect.** `CekHarga.jsx` reads `p.nama_produk`/`p.barcode` while `ProdukKasir` exposes `nama`/`sku`/`skus`, so every row renders "-" even on Host/Standalone today. The problem statement and AC4 should say the fix also repairs the Host path.

### Nit

14. Duplicate problem entry (items 2 and 4). Merge.
15. Edge case references an undefined UI state ("Login menampilkan status gagal").
16. Double refresh mechanism.
17. Terminology mapping line missing.

## Style

### Major

- **Terminology drift:** Host vs "Host (Server LAN)"; Mode / Ganti Mode / Ganti Mode Perangkat / `ModeSwitcher` / switcher; first-run / `FirstRun` / wizard / setup awal; "profil toko" vs sibling's "identitas toko"; "cache sinkron terakhir" / "cache lokal" / "Cache terakhir" / "daftar harga terakhir".
- **Duplicate problem item:** items 2 and 4 are the same; the doc claims five problems but delivers four.
- **"FAB" is used without expansion** on first use.
- **Uncalibrated claims:** "Pengguna sudah menyetujui trade-off ini" has no link; "akar masalah" is a strong causal claim; "tanpa manfaat" is absolute; "selalu memanggil" is absolute.
- **Open either/or decisions:** "Ganti Mode … (atau arahkan logout)"; "ikon `swap_horiz` (atau `devices`)"; "biasanya `refreshRuntimeAndUser`"; "selain label mode bila diperlukan".

### Minor/Nit

- Mix of "sync"/"sinkronisasi"; title order "Client/Host" vs body "Host/Client/Standalone"; "logout" vs "keluar"; "modal/sheet" unexplained; "atomik" jargon; "legal" colloquial; "bind ke internet" jargon.
- Telegraphic "+"/"→" notation in prose; triple "lalu"; "Tambah tombol FAB di atas FAB" awkward.

## Consensus

The three reviewers agree on the core blockers:

1. **Pre-login mode switching must be scoped.** Recovery (leaving/entering `client_pc`) is legitimate; anonymous demotion of a Host or promotion of a Client into a server is not. Add an asymmetric guard, not a new command surface.
2. **First-run must not write mode early.** Role selection is UI state; `complete_initial_setup` remains the single atomic writer.
3. **The `SetupWizard` replacement is not justified.** Either state a concrete deficiency and keep the wizard's resilience, or drop the replacement and scope the change to Mode + Cek Harga.
4. **The public price endpoint must be reconciled with the architecture and throttled.** Amend the public-surface contract, reuse `auth::RateLimiter`, and cap/limit the query.
5. **The `complete_initial_setup` contract must be stated once, correctly** (`{ input: SetupInput }`, and it writes password + mode + flag).
6. **Add "Alternatif yang Ditolak" and "Risiko & Mitigasi" sections.**

The design should be revised before implementation. The smallest coherent scope that still satisfies the user's five requests: (a) fix `App.jsx` `allowClose` + gate ordering; (b) add a Login Mode control that only performs safe pre-login switches; (c) fix `CekHarga` field names and add the Host-fetch path with cache fallback; (d) keep `SetupWizard` and, if the user wants the full Profile form at first run, add it as an explicit scope addition.
