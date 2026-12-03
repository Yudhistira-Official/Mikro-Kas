//! Command auto update aplikasi (GitHub Releases + tauri-plugin-updater).
//!
//! Semua versi diambil dari `app.package_info().version` (sumber yang sama
//! dipakai updater), bukan `env!("CARGO_PKG_VERSION")`.
//!
//! Event: `update-progress` (`UpdateProgress`) dan `update-available`
//! (`{version, body, date}`). Fase hanya `downloading` dan `installing`;
//! `installing` dipancarkan dari `on_download_finish` karena plugin memanggil
//! hook itu **sebelum** `verify_signature`.

use crate::db::DbState;
use crate::lan_client::{self, RuntimeSnapshot};
use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};

const PROGRESS_THROTTLE: Duration = Duration::from_millis(200);

/// Hasil cek update; `error` diisi pesan ramah, bukan `Err`, agar UI bisa
/// menampilkan status tanpa toast merah.
#[derive(Debug, Clone, Serialize)]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: Option<String>,
    pub available: bool,
    pub body: Option<String>,
    pub date: Option<String>,
    pub target: String,
    pub error: Option<String>,
    pub checked_at: String,
}

impl Default for UpdateCheckResult {
    fn default() -> Self {
        Self {
            current_version: String::new(),
            latest_version: None,
            available: false,
            body: None,
            date: None,
            target: String::new(),
            error: None,
            checked_at: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateProgress {
    pub phase: String,
    pub downloaded: u64,
    pub total: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppVersionInfo {
    pub version: String,
    pub platform: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct LanVersionInfo {
    pub local_version: String,
    pub server_version: Option<String>,
    pub match_status: String,
    pub server_ip: Option<String>,
}

/// Hasil cek terakhir (manual maupun otomatis) untuk kolom "Terakhir diperiksa".
#[derive(Default)]
pub struct UpdateState(pub Mutex<Option<UpdateCheckResult>>);

/// Helper privat: target manifest `latest.json` (`windows-x86_64`, `darwin-*`).
/// `tauri_plugin_updater::target()` sudah memakai `darwin`; fallback
/// `std::env::consts` menghasilkan `macos-*` jadi hanya dipakai bila `None`.
pub(crate) fn manifest_target() -> String {
    tauri_plugin_updater::target().unwrap_or_else(|| {
        format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
    })
}

/// Pesan ramah per varian `tauri_plugin_updater::Error` (enum `#[non_exhaustive]`).
pub(crate) fn friendly_error(error: &tauri_plugin_updater::Error) -> String {
    use tauri_plugin_updater::Error;
    match error {
        Error::ReleaseNotFound => {
            "Belum ada rilis update yang diterbitkan untuk platform ini.".to_string()
        }
        Error::Reqwest(_) | Error::Network(_) => {
            "Tidak dapat menghubungi GitHub. Periksa koneksi internet.".to_string()
        }
        Error::Serialization(_) => "Format latest.json tidak dikenali.".to_string(),
        Error::TargetNotFound(_) | Error::TargetsNotFound(_) => {
            "Rilis ini belum menyediakan paket untuk platform Anda.".to_string()
        }
        Error::Minisign(_) | Error::SignatureUtf8(_) | Error::Base64(_) => {
            "Paket update tidak valid (signature).".to_string()
        }
        Error::InvalidUpdaterFormat | Error::BinaryNotFoundInArchive => {
            "Paket update rusak atau tidak dikenali.".to_string()
        }
        Error::PackageInstallFailed | Error::DebInstallFailed => {
            "Instalasi dibatalkan atau butuh izin administrator.".to_string()
        }
        other => {
            crate::logger::log(&format!("UPDATE: {other}"));
            other.to_string()
        }
    }
}

fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339()
}

#[cfg(not(target_os = "android"))]
async fn check_inner(app: &AppHandle) -> UpdateCheckResult {
    use tauri_plugin_updater::UpdaterExt;

    let current = app.package_info().version.to_string();
    let mut result = UpdateCheckResult {
        current_version: current,
        target: manifest_target(),
        checked_at: now_rfc3339(),
        ..UpdateCheckResult::default()
    };

    let updater = match app.updater() {
        Ok(updater) => updater,
        Err(error) => {
            // Kesalahan konfigurasi (pubkey/endpoint) tetap tampil sebagai pesan.
            result.error = Some(friendly_error(&error));
            return result;
        }
    };

    match updater.check().await {
        Ok(Some(update)) => {
            result.latest_version = Some(update.version.clone());
            result.available = true;
            result.body = update.body.clone();
            result.date = update.date.map(|date| date.to_string());
            result.target = update.target.clone();
        }
        Ok(None) => {}
        Err(error) => {
            crate::logger::log(&format!("UPDATE: {error}"));
            result.error = Some(friendly_error(&error));
        }
    }
    result
}

#[cfg(target_os = "android")]
async fn check_inner(app: &AppHandle) -> UpdateCheckResult {
    UpdateCheckResult {
        current_version: app.package_info().version.to_string(),
        target: manifest_target(),
        checked_at: now_rfc3339(),
        error: Some("Update tidak didukung di Android".to_string()),
        ..UpdateCheckResult::default()
    }
}

fn store_state(app: &AppHandle, result: &UpdateCheckResult) {
    if let Some(state) = app.try_state::<UpdateState>() {
        if let Ok(mut guard) = state.0.lock() {
            *guard = Some(result.clone());
        }
    }
}

/// Cek update lalu simpan ke `UpdateState`. `announce` = pancarkan
/// `update-available` bila tersedia (hanya auto-checker; cek manual cukup
/// mengembalikan hasil ke halaman).
pub async fn run_check(app: &AppHandle, announce: bool) -> UpdateCheckResult {
    let result = check_inner(app).await;
    store_state(app, &result);
    if announce && result.available {
        let _ = app.emit(
            "update-available",
            serde_json::json!({
                "version": result.latest_version,
                "body": result.body,
                "date": result.date,
            }),
        );
    }
    result
}

#[tauri::command]
pub fn get_app_version(app: AppHandle) -> AppVersionInfo {
    AppVersionInfo {
        version: app.package_info().version.to_string(),
        platform: manifest_target(),
    }
}

#[tauri::command]
pub async fn check_app_update(app: AppHandle) -> Result<UpdateCheckResult, String> {
    Ok(run_check(&app, false).await)
}

#[tauri::command]
pub fn get_update_state(app: AppHandle) -> Option<UpdateCheckResult> {
    app.try_state::<UpdateState>()
        .and_then(|state| state.0.lock().ok().and_then(|guard| guard.clone()))
}

#[tauri::command]
pub async fn install_app_update(app: AppHandle) -> Result<(), String> {
    #[cfg(target_os = "android")]
    {
        let _ = app;
        return Err("Update tidak didukung di Android".to_string());
    }

    #[cfg(not(target_os = "android"))]
    {
        use tauri_plugin_updater::UpdaterExt;

        // Tidak menyentuh DbState dan tetap async agar tidak berjalan di main thread.
        let updater = app.updater().map_err(|e| friendly_error(&e))?;
        let update = updater
            .check()
            .await
            .map_err(|e| friendly_error(&e))?
            .ok_or_else(|| "Sudah versi terbaru".to_string())?;

        let downloaded = Arc::new(AtomicU64::new(0));
        let total: Arc<Mutex<Option<u64>>> = Arc::new(Mutex::new(None));
        let last_emit: Arc<Mutex<Instant>> = Arc::new(Mutex::new(
            Instant::now() - PROGRESS_THROTTLE - Duration::from_millis(1),
        ));

        let chunk_app = app.clone();
        let chunk_downloaded = downloaded.clone();
        let chunk_total = total.clone();
        let chunk_last = last_emit.clone();

        let finish_app = app.clone();
        let finish_downloaded = downloaded.clone();
        let finish_total = total.clone();

        update
            .download_and_install(
                move |len, content_length| {
                    chunk_downloaded.fetch_add(len as u64, Ordering::Relaxed);
                    if let Ok(mut guard) = chunk_total.lock() {
                        *guard = content_length;
                    }
                    let should_emit = chunk_last
                        .lock()
                        .map(|mut last| {
                            if last.elapsed() >= PROGRESS_THROTTLE {
                                *last = Instant::now();
                                true
                            } else {
                                false
                            }
                        })
                        .unwrap_or(false);
                    if should_emit {
                        let total_now = chunk_total.lock().ok().and_then(|guard| *guard);
                        let _ = chunk_app.emit(
                            "update-progress",
                            UpdateProgress {
                                phase: "downloading".to_string(),
                                downloaded: chunk_downloaded.load(Ordering::Relaxed),
                                total: total_now,
                            },
                        );
                    }
                },
                move || {
                    // Dipanggil plugin sebelum verify_signature.
                    let total_now = finish_total.lock().ok().and_then(|guard| *guard);
                    let _ = finish_app.emit(
                        "update-progress",
                        UpdateProgress {
                            phase: "installing".to_string(),
                            downloaded: finish_downloaded.load(Ordering::Relaxed),
                            total: total_now,
                        },
                    );
                },
            )
            .await
            .map_err(|e| friendly_error(&e))?;
        Ok(())
    }
}

#[tauri::command]
pub fn restart_app(app: AppHandle) {
    app.restart();
}

/// Bandingkan versi lokal dengan `GET /api/health` Server LAN.
#[tauri::command]
pub async fn get_lan_version_info(
    app: AppHandle,
    state: State<'_, DbState>,
) -> Result<LanVersionInfo, String> {
    let local_version = app.package_info().version.to_string();
    let snapshot = {
        let conn = state.0.lock().map_err(|e| e.to_string())?;
        RuntimeSnapshot::read(&conn)
    };

    let not_lan = LanVersionInfo {
        local_version: local_version.clone(),
        server_version: None,
        match_status: "not_lan".to_string(),
        server_ip: None,
    };

    let Ok(snapshot) = snapshot else {
        return Ok(not_lan);
    };
    if !matches!(snapshot.mode.as_str(), "client_pc" | "client_mobile") {
        return Ok(not_lan);
    }
    let Ok(base_url) = snapshot.base_url() else {
        return Ok(not_lan);
    };

    Ok(match lan_client::test_connection(&base_url).await {
        Ok(health) => {
            let matches = health.version == local_version;
            LanVersionInfo {
                local_version,
                server_version: Some(health.version),
                match_status: if matches { "match" } else { "mismatch" }.to_string(),
                server_ip: snapshot.server_ip.clone(),
            }
        }
        Err(_) => LanVersionInfo {
            local_version,
            server_version: None,
            match_status: "unreachable".to_string(),
            server_ip: snapshot.server_ip.clone(),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::{friendly_error, manifest_target};
    use tauri_plugin_updater::Error;

    #[test]
    fn manifest_target_uses_updater_naming() {
        let target = manifest_target();
        assert!(
            target.starts_with("windows-")
                || target.starts_with("linux-")
                || target.starts_with("darwin-"),
            "target tak terduga: {target}"
        );
        assert!(!target.starts_with("macos-"), "manifest memakai darwin-*: {target}");
    }

    #[test]
    fn friendly_error_maps_known_variants() {
        assert_eq!(
            friendly_error(&Error::ReleaseNotFound),
            "Belum ada rilis update yang diterbitkan untuk platform ini."
        );
        assert_eq!(
            friendly_error(&Error::Network("download gagal".into())),
            "Tidak dapat menghubungi GitHub. Periksa koneksi internet."
        );
        assert_eq!(
            friendly_error(&Error::TargetNotFound("linux-x86_64".into())),
            "Rilis ini belum menyediakan paket untuk platform Anda."
        );
        assert_eq!(
            friendly_error(&Error::InvalidUpdaterFormat),
            "Paket update rusak atau tidak dikenali."
        );
        assert_eq!(
            friendly_error(&Error::PackageInstallFailed),
            "Instalasi dibatalkan atau butuh izin administrator."
        );
        // Cabang `_` mengembalikan pesan asli, tidak panik.
        assert!(friendly_error(&Error::UnsupportedArch).contains("architecture"));
    }
}
