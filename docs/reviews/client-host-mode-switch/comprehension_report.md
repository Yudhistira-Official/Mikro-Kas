# Stage 6 — Comprehension Test

- **Target:** `docs/designs/client-host-mode-switch-design.md`
- **Feature range:** lines 1–279
- **Detailed range:** lines 280–331

## Paraphrase — Feature half (lines 1–279)

Desktop Login gets a Mode control so a device can switch between `standalone`, `server` (Host) and `client_pc` (Client PC) before anyone logs in, reusing the existing `set_runtime_mode` command (allowed pre-login because `require_admin_when_logged_in` only rejects when a non-admin session exists). Cek Harga stops reading the local `produk` table and calls a new client command `fetch_public_price_list`, which asks the Host's new unauthenticated read-only `GET /api/catalog/public` for a minimal price payload and falls back to the last synced local cache, then to an explicit unavailable state with a warning. First-run is rebuilt as `FirstRunSetup`: three role cards, then existing flows are reused (Profile/`save_toko` for Host/Standalone, `ServerConfigModal` for Client), with `complete_initial_setup` remaining the only writer of `setup_completed = 1`. The non-closable `ServerConfigModal` block in `App.jsx` is deleted so a broken Client still lands on Login with a status banner, plus Mode and Atur IP buttons.

## Paraphrase — Detailed half (lines 280–331)

WP-A is the Rust backend: public route, token-less client fetch, command with cache fallback, registration, and unit tests. WP-B is the frontend: Login switcher, banners, CekHarga, App gate, Profile `firstRun`, FirstRunSetup, CSS. WP-C is verification: `cargo test`, `npm run build`, manual desktop first-run and Client scenarios, Cek Harga with Host up/down/empty cache, and a `curl` check that the public payload omits `harga_beli`/`stok`. Risks R1–R4 cover public price leakage, partial first-run state, Profile pre-login write rejection, and future sensitive fields.

## Findings

### Major

1. **Client authentication is never explained.** The design says credentials live on the Host, but never says whether Client login is validated by the Host over LAN or uses a local user table. Client first-run calls `complete_initial_setup` without `admin_password`, so a Client apparently never gets a local admin, yet §4.8/AC6 describe no login bootstrap. A reader cannot reconstruct who can log in on a Client.
2. **`client_pc` without `server_ip` has no defined Cek Harga outcome.** The flow covers client-with-address, standalone/server, and cache-empty-with-failure, but not client mode with no address. The `source` value and warning text for this state are unspecified, and the edge-case table gives the wrong message.
3. **Failure classes are collapsed into one `warning`.** The doc distinguishes "Host unreachable" from "Host not set up" only server-side. Client-side everything becomes "Gagal → cache + alasan singkat". Retryable vs terminal HTTP statuses are not defined.
4. **Who persists `server_ip`, and when, is unstated.** `set_runtime_mode` does not set `server_ip`; `complete_initial_setup` does. The doc implies `ServerConfigModal` persists it but never says so, nor whether a connect-then-close survives a restart.
5. **`skus` is conditionally shaped.** `produk_sku` is queried "bila tabel ada"; the contract does not say what `skus` contains when absent, or whether it overlaps with `sku`. The JSON shape is only a bullet list, and AC5 lists fields as if top-level while §4.1 nests them.
6. **Discount-validity date semantics are undefined.** Format, timezone, inclusive/exclusive, and whether `None` means "always valid" or "no discount" are unstated. Three implementations are consistent with the text.
7. **`SetupWizard` is replaced and kept at the same time.** §4.8 says `FirstRunSetup` replaces it, the edge-case table says Android is unchanged, §4.7 replaces the gate with no platform condition, and WP-B never lists deleting the old wizard.
8. **The `done` screen's `/jaringan` button contradicts the flow.** After `onDone()` the user is on unauthenticated Login; `/jaringan` is admin-only. The intended UX is unreconstructable.
9. **Mode-switch failure has no defined surface.** The edge case promises "Login menampilkan status gagal", but the switcher only specifies success rendering and never says how it learns the server failed.
10. **Two refresh mechanisms with no stated relationship.** The switcher dispatches `runtime-config-changed` and calls `onModeChanged`; the doc does not say which is authoritative, so a double refresh is likely.
11. **Cache population is assumed, never described.** The fallback depends on a synced cache, but sync is out of scope and never linked; a reader cannot judge whether "Host mati + cache ada" is common or impossible.
12. **The security consequence of pre-login mode switching is asserted, not weighed.** The doc says it is "legal pre-login" and stops; it never states that anyone at the Login screen can stop the LAN server or make the device a Host.
13. **`admin_password` semantics are ambiguous.** Is `complete_initial_setup` creating the initial password or authenticating an existing admin? Which fields are required per mode is only answerable by reading Rust.

### Nit

14. `synced_at` is emitted but not consumed by the client struct.
15. `ServerManagedBanner` is undefined.
16. "password admin + konfirmasi" is ambiguous (field vs step); `nama_toko`/`mode` sources are unstated.
17. §4.7 offers two alternative behaviours ("Ganti Mode" vs "logout").
18. "boleh dibuka otomatis" is permissive, not specified.
19. Timeout number and failover plumbing are defined only by reference; `snapshot` is unexplained.
20. `record_inbound_attempt` is invoked but not characterized (logging vs rate limiting).
21. No edge-case row for Cek Harga on a Host that has not completed setup.
22. "WP" is never expanded; cross-cutting ownership is unstated.

## Assessment

No section was unparaphrasable, so there is no comprehension Blocker. The Majors cluster where the document delegates a design decision to the reader: Client authentication, the `client_pc` configuration/failure state machine, and the first-run completion/redirect flow.
