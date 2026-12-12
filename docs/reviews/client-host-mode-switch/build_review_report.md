# Build Review Report — Client/Host Mode Switch

- **Target branch:** `feature/client-host-mode-switch`
- **Reviewer:** `build-reviewer`
- **Initial verdict:** FAIL
- **Resolution:** fixed in `df7850d`
- **Final verification:** `cargo test --lib` 200 passed; `npm run build` success; `git diff --check` clean.

## Findings and Resolution

### F1 — BLOCKING: first-run Host bind-recovery broken by the mode guard
`guard_mode_change` rejected `server → server` (retry with a corrected port) after `setup_completed = 1` because it treated any target `server` as a host transition. The `SetupWizard` retry button therefore failed with "Masuk sebagai admin…".
- **Fix:** `if target == current { return Ok(()); }` before the admin check (`lan_server_cmd.rs:586`).
- **Test:** `guard_mode_change_allows_reapplying_same_host_mode_without_admin`.

### F2 — `has_more` dropped
The Host returned `has_more`, but `PublicPriceList` did not carry it and CekHarga never showed the truncation note.
- **Fix:** `PublicPriceList.has_more: bool`; server path reads `payload.has_more`; local paths use `produk.len() >= 2000`; CekHarga renders "Sebagian produk tidak ditampilkan (maks 2000)…".

### F3 — spec doc amendment missing
- **Fix:** added `GET /api/catalog/public` + threat model to `docs/architecture/lan-mobile-store-ui-architecture.md` §3.2 and `docs/designs/lan-mobile-store-ui-design.md` §2.1.

### F4 — N+1 + per-row `column_exists` inside the DB mutex
- **Fix:** `load_skus_for_products` batches `SELECT produk_id, sku … WHERE produk_id IN (...)`; `column_exists` hoisted once per payload.

### F5 — badge showed "Tidak tersedia" during initial load
- **Fix:** `priceSourceBadge()` returns "Memuat…" while `loading` is true.

## Verified good (no action)

- Field-filtered projection reuses one row mapper; `harga_beli`/`stok`/`stok_minimum`/`kata_kunci` absent.
- Gate order: tunnel/non-LAN 403 → throttle 429; IPv4-mapped peers handled.
- `RequestThrottle` 120 req/60 s; rejected requests not recorded; `Retry-After` ≥ 1.
- `resolve_price_list` covers server / cache / unconfigured / empty-cache / standalone+server.
- `effective_price` single rule reused by Host payload and client; inclusive end date; fail-closed on bad format.
- App gate: only the blocking early return removed; both IP modals and `SetupWizard` intact.
- No secrets; `node_modules` is an untracked symlink (not committed).
