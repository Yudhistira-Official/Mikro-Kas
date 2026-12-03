-- Migration 044: Runtime mode, LAN pairing, sesi LAN, dan antrean offline Client PC.
-- Catatan: indeks unik transaksi(client_tx_uuid) dibuat di db.rs SETELAH ensure_column,
-- bukan di file ini, agar kolomnya sudah pasti ada pada DB lama.

-- 1. Konfigurasi mode runtime aplikasi (1 baris, id = 1)
CREATE TABLE IF NOT EXISTS app_runtime_config (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    mode TEXT NOT NULL DEFAULT 'standalone'
        CHECK (mode IN ('standalone', 'server', 'client_pc', 'client_mobile')),
    server_port INTEGER NOT NULL DEFAULT 8080,
    server_ip TEXT,
    device_id TEXT NOT NULL,
    device_name TEXT NOT NULL,
    device_secret TEXT,
    paired_server_name TEXT,
    session_token TEXT,
    cached_user_json TEXT,
    session_expires_at TEXT,
    last_catalog_sync_at TEXT,
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

-- 2. Token pairing QR sekali pakai (hanya dipakai di mode Server)
CREATE TABLE IF NOT EXISTS lan_pairing_tokens (
    token_hash TEXT PRIMARY KEY,
    created_by_user_id INTEGER,
    expires_at TEXT NOT NULL,
    used_at TEXT,
    used_by_device_id TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

-- 3. Daftar perangkat Client yang terhubung ke Server
CREATE TABLE IF NOT EXISTS lan_paired_devices (
    device_id TEXT PRIMARY KEY,
    device_name TEXT NOT NULL,
    device_type TEXT NOT NULL CHECK (device_type IN ('client_pc', 'client_mobile')),
    device_secret_hash TEXT,
    last_ip TEXT,
    last_seen_at TEXT NOT NULL DEFAULT (datetime('now')),
    revoked_at TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

-- 4. Sesi autentikasi LAN (Bearer token disimpan sebagai SHA-256 hash)
CREATE TABLE IF NOT EXISTS lan_sessions (
    token_hash TEXT PRIMARY KEY,
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    device_id TEXT NOT NULL,
    device_type TEXT NOT NULL CHECK (device_type IN ('client_pc', 'client_mobile')),
    role TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    revoked_at TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

-- 5. Antrean transaksi offline pada Client PC
CREATE TABLE IF NOT EXISTS offline_tx_queue (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    client_tx_uuid TEXT NOT NULL UNIQUE,
    payload_json TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'PENDING_SYNC'
        CHECK (status IN ('PENDING_SYNC', 'SYNCING', 'SYNCED', 'FAILED')),
    retry_count INTEGER NOT NULL DEFAULT 0,
    last_error TEXT,
    server_transaksi_id INTEGER,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    synced_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_offline_tx_queue_status
    ON offline_tx_queue(status, created_at);
