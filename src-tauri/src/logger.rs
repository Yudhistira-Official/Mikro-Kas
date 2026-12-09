//! Modul Logging sederhana ke file untuk debugging di HP
//!
//! Log disimpan di app_data_dir/mikrokas_log.txt
//! Bisa disalin ke Downloads lewat command copy_log_to_downloads

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

static LOG_FILE_PATH: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();

/// Nama file log aktif di `app_data_dir`.
pub const LOG_FILE_NAME: &str = "mikrokas_log.txt";
/// Nama file log sesi sebelumnya (hasil rotasi saat startup).
pub const PREV_LOG_FILE_NAME: &str = "mikrokas_log.prev.txt";

fn log_state() -> &'static Mutex<Option<PathBuf>> {
    LOG_FILE_PATH.get_or_init(|| Mutex::new(None))
}

/// Rotasi log aktif menjadi `mikrokas_log.prev.txt`.
///
/// Parameters:
/// - `dir`: direktori `app_data_dir` tempat log disimpan.
///
/// Returns:
/// - `Ok(true)` bila log lama dipindahkan.
/// - `Ok(false)` bila belum ada log untuk dirotasi (startup pertama).
///
/// Side effects:
/// - Menghapus `.prev.txt` lama lebih dulu agar `fs::rename` tidak gagal di Windows.
pub fn rotate_log_file(dir: &Path) -> std::io::Result<bool> {
    let active = dir.join(LOG_FILE_NAME);
    let previous = dir.join(PREV_LOG_FILE_NAME);
    if !active.exists() {
        return Ok(false);
    }
    if previous.exists() {
        std::fs::remove_file(&previous)?;
    }
    std::fs::rename(&active, &previous)?;
    Ok(true)
}

/// Set path file log. Panggil sekali dari setup().
/// Log sesi sebelumnya dirotasi ke `mikrokas_log.prev.txt`, lalu file aktif di-truncate.
pub fn init_logger(app_dir: PathBuf) {
    // Rotasi best-effort: kegagalan rotasi tidak boleh menggagalkan startup.
    if let Err(error) = rotate_log_file(&app_dir) {
        eprintln!("LOGGER: gagal rotasi log: {error}");
    }

    let file_path = app_dir.join(LOG_FILE_NAME);

    // Header setiap restart
    if let Ok(mut f) = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&file_path)
    {
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        let _ = writeln!(f, "=== MIKROKAS LOG STARTED AT {} ===\n", now);
    }

    if let Ok(mut guard) = log_state().lock() {
        *guard = Some(file_path);
    }

    // Panic hook → tulis ke log
    let _ = std::panic::take_hook();
    std::panic::set_hook(Box::new(|info| {
        let msg = match info.payload().downcast_ref::<&str>() {
            Some(s) => *s,
            None => info
                .payload()
                .downcast_ref::<String>()
                .map(|s| s.as_str())
                .unwrap_or("unknown panic"),
        };
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown location".into());
        log(&format!("PANIC at {}: {}", location, msg));
    }));
}

/// Tulis baris log ke file. Thread-safe.
pub fn log(msg: &str) {
    if let Ok(guard) = log_state().lock() {
        if let Some(ref path) = *guard {
            if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
                let now = chrono::Local::now().format("%H:%M:%S").to_string();
                let _ = writeln!(file, "[{}] {}", now, msg);
            }
        }
    }
}

/// Baca seluruh isi file log sebagai String. Digunakan frontend untuk menampilkan log.
pub fn read_log() -> Result<String, String> {
    if let Ok(guard) = log_state().lock() {
        if let Some(ref path) = *guard {
            return std::fs::read_to_string(path).map_err(|e| format!("Gagal baca log: {e}"));
        }
    }
    Err("Log belum diinisialisasi".to_string())
}

/// Tulis ke log dari frontend (JavaScript → Rust).
pub fn write_from_js(msg: &str) {
    log(&format!("JS: {msg}"));
}

/// Dapatkan path file log saat ini.
pub fn get_log_path() -> Option<PathBuf> {
    if let Ok(guard) = log_state().lock() {
        guard.clone()
    } else {
        None
    }
}

/// Path Downloads publik yang pasti bisa diakses.
/// Gunakan hardcoded path sebagai fallback karena app.path().download_dir()
/// gagal di beberapa versi Android (API 30+ / custom ROM).
pub fn public_downloads_dir() -> PathBuf {
    // Path standar Android untuk folder Downloads publik
    let paths = [
        "/storage/emulated/0/Download",
        "/sdcard/Download",
        "/storage/emulated/0/Downloads",
    ];
    for p in &paths {
        if std::path::Path::new(p).exists() {
            return PathBuf::from(p);
        }
    }
    // Fallback terakhir: gunakan home dir user
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join("Downloads");
    }
    PathBuf::from("/storage/emulated/0/Download")
}

/// Salin log ke Downloads publik agar bisa diakses file manager / dikirim.
/// Hanya file log aktif yang diekspor; `mikrokas_log.prev.txt` tetap di `app_data_dir`.
pub fn copy_to_downloads() -> Result<PathBuf, String> {
    let src = get_log_path().ok_or("Log belum diinisialisasi")?;
    let dest = public_downloads_dir().join(LOG_FILE_NAME);
    std::fs::copy(&src, &dest).map_err(|e| format!("Gagal salin log: {e}"))?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::{rotate_log_file, LOG_FILE_NAME, PREV_LOG_FILE_NAME};
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    /// Direktori uji unik per proses + timestamp agar aman dijalankan paralel.
    fn temp_dir(label: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "mikrokas_logger_{label}_{}_{stamp}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("buat direktori uji");
        dir
    }

    #[test]
    fn rotate_moves_active_log_and_overwrites_previous() {
        let dir = temp_dir("rotate");
        fs::write(dir.join(LOG_FILE_NAME), "log aktif terbaru").unwrap();
        fs::write(dir.join(PREV_LOG_FILE_NAME), "backup lama").unwrap();

        let rotated = rotate_log_file(&dir).unwrap();

        assert!(rotated, "log aktif harus dipindahkan");
        assert!(
            !dir.join(LOG_FILE_NAME).exists(),
            "file aktif harus hilang setelah rotasi"
        );
        assert_eq!(
            fs::read_to_string(dir.join(PREV_LOG_FILE_NAME)).unwrap(),
            "log aktif terbaru",
            "backup lama harus ditimpa log aktif"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rotate_without_active_log_is_noop() {
        let dir = temp_dir("rotate_missing");

        let rotated = rotate_log_file(&dir).unwrap();

        assert!(!rotated, "tanpa log aktif rotasi bukan apa-apa");
        assert!(!dir.join(PREV_LOG_FILE_NAME).exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
