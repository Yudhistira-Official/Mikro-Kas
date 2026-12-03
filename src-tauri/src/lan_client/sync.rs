//! Antrean transaksi offline Client PC (FIFO) dan transisi statusnya.
//!
//! Aturan: error `4xx` non-auth menandai item `FAILED` tanpa memblokir item
//! `PENDING_SYNC` berikutnya; `401`/`403` menghentikan batch agar pengguna
//! login ulang; `5xx`/jaringan menghentikan batch dan menaikkan `retry_count`.

use super::ClientError;
use crate::db::DbState;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::future::Future;

#[derive(Debug, Clone, Serialize)]
pub struct OfflineQueueItem {
    pub id: i64,
    pub client_tx_uuid: String,
    pub status: String,
    pub retry_count: i64,
    pub last_error: Option<String>,
    pub server_transaksi_id: Option<i64>,
    pub created_at: String,
    pub synced_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OfflineQueueStatus {
    pub pending_count: i64,
    pub failed_count: i64,
    pub items: Vec<OfflineQueueItem>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SyncBatchResult {
    pub processed: usize,
    pub synced: usize,
    pub failed: usize,
    pub remaining: i64,
    pub auth_required: bool,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SyncOutcome {
    pub transaksi_id: i64,
}

#[derive(Debug, Clone)]
pub struct PendingItem {
    pub id: i64,
    pub payload_json: String,
}

pub fn enqueue(conn: &Connection, uuid: &str, payload_json: &str) -> Result<(), String> {
    conn.execute(
        "INSERT INTO offline_tx_queue (client_tx_uuid, payload_json, status)
         VALUES (?1, ?2, 'PENDING_SYNC')
         ON CONFLICT(client_tx_uuid) DO UPDATE SET
             payload_json = excluded.payload_json,
             status = 'PENDING_SYNC',
             last_error = NULL",
        params![uuid, payload_json],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn queue_status(conn: &Connection) -> Result<OfflineQueueStatus, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, client_tx_uuid, status, retry_count, last_error,
                    server_transaksi_id, created_at, synced_at
             FROM offline_tx_queue ORDER BY id ASC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| {
            Ok(OfflineQueueItem {
                id: row.get(0)?,
                client_tx_uuid: row.get(1)?,
                status: row.get(2)?,
                retry_count: row.get(3)?,
                last_error: row.get(4)?,
                server_transaksi_id: row.get(5)?,
                created_at: row.get(6)?,
                synced_at: row.get(7)?,
            })
        })
        .map_err(|e| e.to_string())?;
    let mut items = Vec::new();
    for row in rows {
        items.push(row.map_err(|e| e.to_string())?);
    }
    let pending_count = items
        .iter()
        .filter(|item| item.status == "PENDING_SYNC" || item.status == "SYNCING")
        .count() as i64;
    let failed_count = items.iter().filter(|item| item.status == "FAILED").count() as i64;
    Ok(OfflineQueueStatus {
        pending_count,
        failed_count,
        items,
    })
}

fn recover_syncing(conn: &Connection) -> Result<(), String> {
    conn.execute(
        "UPDATE offline_tx_queue SET status = 'PENDING_SYNC' WHERE status = 'SYNCING'",
        [],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn load_pending(conn: &Connection) -> Result<Vec<PendingItem>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, payload_json FROM offline_tx_queue
             WHERE status = 'PENDING_SYNC' ORDER BY id ASC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| {
            Ok(PendingItem {
                id: row.get(0)?,
                payload_json: row.get(1)?,
            })
        })
        .map_err(|e| e.to_string())?;
    let mut items = Vec::new();
    for row in rows {
        items.push(row.map_err(|e| e.to_string())?);
    }
    Ok(items)
}

fn pending_count(conn: &Connection) -> Result<i64, String> {
    conn.query_row(
        "SELECT COUNT(*) FROM offline_tx_queue WHERE status = 'PENDING_SYNC'",
        [],
        |row| row.get(0),
    )
    .map_err(|e| e.to_string())
}

fn mark_syncing(conn: &Connection, id: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE offline_tx_queue SET status = 'SYNCING' WHERE id = ?1",
        params![id],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn mark_synced(conn: &Connection, id: i64, transaksi_id: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE offline_tx_queue
         SET status = 'SYNCED', synced_at = datetime('now'), server_transaksi_id = ?2,
             last_error = NULL
         WHERE id = ?1",
        params![id, transaksi_id],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn mark_failed(conn: &Connection, id: i64, error: &str) -> Result<(), String> {
    conn.execute(
        "UPDATE offline_tx_queue
         SET status = 'FAILED', retry_count = retry_count + 1, last_error = ?2
         WHERE id = ?1",
        params![id, error],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn mark_pending(conn: &Connection, id: i64, error: &str, bump_retry: bool) -> Result<(), String> {
    if bump_retry {
        conn.execute(
            "UPDATE offline_tx_queue
             SET status = 'PENDING_SYNC', retry_count = retry_count + 1, last_error = ?2
             WHERE id = ?1",
            params![id, error],
        )
        .map_err(|e| e.to_string())?;
    } else {
        conn.execute(
            "UPDATE offline_tx_queue
             SET status = 'PENDING_SYNC', last_error = ?2
             WHERE id = ?1",
            params![id, error],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Proses antrean FIFO dengan closure async pengirim.
pub async fn process_pending_with_async<F, Fut>(
    state: &DbState,
    mut send: F,
) -> Result<SyncBatchResult, String>
where
    F: FnMut(String) -> Fut,
    Fut: Future<Output = Result<SyncOutcome, ClientError>>,
{
    {
        let conn = state.0.lock().map_err(|e| e.to_string())?;
        recover_syncing(&conn)?;
    }
    let pending = {
        let conn = state.0.lock().map_err(|e| e.to_string())?;
        load_pending(&conn)?
    };

    let mut result = SyncBatchResult::default();
    for item in pending {
        result.processed += 1;
        {
            let conn = state.0.lock().map_err(|e| e.to_string())?;
            mark_syncing(&conn, item.id)?;
        }
        match send(item.payload_json.clone()).await {
            Ok(outcome) => {
                let conn = state.0.lock().map_err(|e| e.to_string())?;
                mark_synced(&conn, item.id, outcome.transaksi_id)?;
                result.synced += 1;
            }
            Err(error) if error.is_auth() => {
                let conn = state.0.lock().map_err(|e| e.to_string())?;
                mark_pending(&conn, item.id, &error.message, false)?;
                result.auth_required = true;
                result.last_error = Some(error.message);
                break;
            }
            Err(error) if error.is_client_error() => {
                let conn = state.0.lock().map_err(|e| e.to_string())?;
                mark_failed(&conn, item.id, &error.message)?;
                result.failed += 1;
                result.last_error = Some(error.message);
            }
            Err(error) => {
                let conn = state.0.lock().map_err(|e| e.to_string())?;
                mark_pending(&conn, item.id, &error.message, true)?;
                result.last_error = Some(error.message);
                break;
            }
        }
    }

    result.remaining = {
        let conn = state.0.lock().map_err(|e| e.to_string())?;
        pending_count(&conn)?
    };
    Ok(result)
}

/// Jumlah item `PENDING_SYNC` (dipakai worker/status).
pub fn count_pending(conn: &Connection) -> Result<i64, String> {
    conn.query_row(
        "SELECT COUNT(*) FROM offline_tx_queue WHERE status = 'PENDING_SYNC'",
        [],
        |row| row.get::<_, i64>(0),
    )
    .optional()
    .map_err(|e| e.to_string())
    .map(|value| value.unwrap_or(0))
}
