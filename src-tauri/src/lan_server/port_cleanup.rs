//! Pembersihan proses MikroKas yatim yang masih memegang port LAN Server.
//!
//! Saat pengguna menekan "Hentikan Server", handle in-process saja tidak cukup:
//! proses MikroKas lama/orphan (mis. dari sesi sebelumnya atau instance lain)
//! bisa tetap memegang port sehingga start berikutnya gagal `AddrInUse`.
//! Modul ini mencari PID yang LISTEN pada port target lalu HANYA menghentikan
//! proses yang namanya mirip MikroKas. Proses aplikasi lain tidak pernah disentuh.

use std::collections::HashSet;
#[cfg(unix)]
use std::time::Duration;

/// True bila nama proses (case-insensitive) mengandung "mikrokas".
///
/// Parameters:
/// - `name`: nama executable/proses, boleh ber-kutip dari output CSV.
///
/// Returns:
/// - `true` untuk `mikrokas.exe`, `mikrokas-host`, `mikrokas`, dsb.
///
/// Side effects: tidak ada (murni).
pub fn is_mikrokas_process_name(name: &str) -> bool {
    name.trim()
        .trim_matches('"')
        .to_ascii_lowercase()
        .contains("mikrokas")
}

/// Ambil PID LISTENING untuk `port` dari output `netstat -ano` (Windows).
///
/// Parameters:
/// - `output`: stdout `netstat -ano`.
/// - `port`: port TCP target.
///
/// Returns:
/// - Daftar PID unik sesuai urutan kemunculan.
///
/// Side effects: tidak ada (murni). Baris lokal `0.0.0.0:PORT` dan `[::]:PORT`
/// sama-sama dikenali; hanya state `LISTENING` yang diambil.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn parse_netstat_listening_pids(output: &str, port: u16) -> Vec<u32> {
    let suffix = format!(":{port}");
    let mut pids = Vec::new();
    for line in output.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.len() < 5 {
            continue;
        }
        if !tokens[0].eq_ignore_ascii_case("tcp") {
            continue;
        }
        if !tokens[3].eq_ignore_ascii_case("LISTENING") {
            continue;
        }
        if !tokens[1].ends_with(&suffix) {
            continue;
        }
        if let Ok(pid) = tokens[4].parse::<u32>() {
            if !pids.contains(&pid) {
                pids.push(pid);
            }
        }
    }
    pids
}

/// Pecah satu baris CSV sederhana (mendukung field ber-kutip) menjadi kolom.
///
/// Parameters:
/// - `line`: satu baris CSV output `tasklist`.
///
/// Returns:
/// - `Vec<String>` kolom tanpa kutip pembungkus.
///
/// Side effects: tidak ada (murni).
#[cfg_attr(not(windows), allow(dead_code))]
fn split_csv_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    for ch in line.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            ',' if !in_quotes => {
                fields.push(current.trim().to_string());
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    fields.push(current.trim().to_string());
    fields
}

/// Ambil nama proses untuk `pid` dari output `tasklist /FO CSV /NH`.
///
/// Parameters:
/// - `output`: stdout tasklist CSV (satu atau beberapa baris).
/// - `pid`: PID yang dicari pada kolom kedua.
///
/// Returns:
/// - `Some(nama)` bila baris dengan PID tersebut ditemukan.
/// - `None` bila tidak ada (mis. proses sudah mati / pesan INFO).
///
/// Side effects: tidak ada (murni).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn parse_tasklist_process_name(output: &str, pid: u32) -> Option<String> {
    let wanted = pid.to_string();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let fields = split_csv_line(trimmed);
        if fields.len() < 2 {
            continue;
        }
        if fields[1].trim() == wanted {
            let name = fields[0].trim().trim_matches('"').to_string();
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    None
}

/// Ambil PID dari output `lsof -nP -tiTCP:<port> -sTCP:LISTEN` (Unix).
///
/// Parameters:
/// - `output`: stdout lsof (satu PID per baris).
///
/// Returns:
/// - Daftar PID unik; baris non-angka diabaikan.
///
/// Side effects: tidak ada (murni).
#[cfg_attr(not(unix), allow(dead_code))]
pub fn parse_lsof_pids(output: &str) -> Vec<u32> {
    let mut pids = Vec::new();
    for line in output.lines() {
        if let Ok(pid) = line.trim().parse::<u32>() {
            if !pids.contains(&pid) {
                pids.push(pid);
            }
        }
    }
    pids
}

/// Ambil PID LISTEN untuk `port` dari output `ss -ltnp` (Unix).
///
/// Parameters:
/// - `output`: stdout `ss -ltnp`.
/// - `port`: port TCP target.
///
/// Returns:
/// - Daftar PID unik dari pola `pid=NNN` pada baris lokal port tersebut.
///
/// Side effects: tidak ada (murni). Format lokal `0.0.0.0:PORT`, `*:PORT`,
/// dan `[::]:PORT` semuanya dikenali.
#[cfg_attr(not(unix), allow(dead_code))]
pub fn parse_ss_listening_pids(output: &str, port: u16) -> Vec<u32> {
    let suffix = format!(":{port}");
    let mut pids = Vec::new();
    for line in output.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.len() < 4 {
            continue;
        }
        if !tokens.iter().any(|token| token.eq_ignore_ascii_case("LISTEN")) {
            continue;
        }
        // Kolom 0 = State, 1 = Recv-Q, 2 = Send-Q, 3 = Local Address:Port.
        if !tokens[3].ends_with(&suffix) {
            continue;
        }
        let mut rest = line;
        while let Some(index) = rest.find("pid=") {
            rest = &rest[index + 4..];
            let digits: String = rest.chars().take_while(|ch| ch.is_ascii_digit()).collect();
            if let Ok(pid) = digits.parse::<u32>() {
                if !pids.contains(&pid) {
                    pids.push(pid);
                }
            }
        }
    }
    pids
}

/// Hentikan proses MikroKas yang LISTEN pada port tertentu (best-effort).
///
/// Parameters:
/// - `ports`: daftar port TCP yang mungkin dipegang proses MikroKas yatim.
///
/// Returns:
/// - `Vec<String>` deskripsi proses yang berhasil dihentikan, contoh
///   `"mikrokas.exe (PID 1234, port 25567)"`.
///
/// Side effects:
/// - Menjalankan utilitas OS (`netstat`/`tasklist`/`taskkill` di Windows;
///   `lsof`/`ss`/`ps`/`kill` di Unix) dan mematikan proses MikroKas lain
///   (bukan proses ini sendiri, bukan proses non-MikroKas).
pub fn terminate_mikrokas_listeners_on_ports(ports: &[u16]) -> Vec<String> {
    let self_pid = std::process::id();
    let mut seen_ports: HashSet<u16> = HashSet::new();
    let mut seen_pids: HashSet<u32> = HashSet::new();
    let mut terminated = Vec::new();

    for &port in ports {
        if port == 0 || !seen_ports.insert(port) {
            continue;
        }
        #[cfg(windows)]
        terminate_windows_port(port, self_pid, &mut seen_pids, &mut terminated);
        #[cfg(unix)]
        terminate_unix_port(port, self_pid, &mut seen_pids, &mut terminated);
        #[cfg(not(any(windows, unix)))]
        {
            let _ = (port, self_pid, &mut seen_pids, &mut terminated);
        }
    }
    terminated
}

#[cfg(windows)]
fn terminate_windows_port(
    port: u16,
    self_pid: u32,
    seen_pids: &mut HashSet<u32>,
    terminated: &mut Vec<String>,
) {
    use std::process::Command;

    let Ok(output) = Command::new("netstat").args(["-ano"]).output() else {
        return;
    };
    let text = String::from_utf8_lossy(&output.stdout);
    for pid in parse_netstat_listening_pids(&text, port) {
        if pid == 0 || pid == self_pid || !seen_pids.insert(pid) {
            continue;
        }
        let filter = format!("PID eq {pid}");
        let Ok(task) = Command::new("tasklist")
            .args(["/FI", &filter, "/FO", "CSV", "/NH"])
            .output()
        else {
            continue;
        };
        let task_text = String::from_utf8_lossy(&task.stdout);
        let Some(name) = parse_tasklist_process_name(&task_text, pid) else {
            continue;
        };
        // Jangan pernah mematikan aplikasi lain yang kebetulan memakai port ini.
        if !is_mikrokas_process_name(&name) {
            continue;
        }
        let killed = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .status()
            .map(|status| status.success())
            .unwrap_or(false);
        if killed {
            terminated.push(format!("{name} (PID {pid}, port {port})"));
        }
    }
}

#[cfg(unix)]
fn terminate_unix_port(
    port: u16,
    self_pid: u32,
    seen_pids: &mut HashSet<u32>,
    terminated: &mut Vec<String>,
) {
    for pid in unix_listener_pids(port) {
        if pid == 0 || pid == self_pid || !seen_pids.insert(pid) {
            continue;
        }
        let Some(name) = unix_process_name(pid) else {
            continue;
        };
        if !is_mikrokas_process_name(&name) {
            continue;
        }
        if terminate_unix_pid(pid) {
            terminated.push(format!("{name} (PID {pid}, port {port})"));
        }
    }
}

#[cfg(unix)]
fn unix_listener_pids(port: u16) -> Vec<u32> {
    use std::process::Command;

    let mut pids = Vec::new();
    if let Ok(output) = Command::new("lsof")
        .args(["-nP", &format!("-tiTCP:{port}"), "-sTCP:LISTEN"])
        .output()
    {
        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout);
            pids.extend(parse_lsof_pids(&text));
        }
    }
    if pids.is_empty() {
        if let Ok(output) = Command::new("ss").args(["-ltnp"]).output() {
            let text = String::from_utf8_lossy(&output.stdout);
            pids.extend(parse_ss_listening_pids(&text, port));
        }
    }
    pids.sort_unstable();
    pids.dedup();
    pids
}

#[cfg(unix)]
fn unix_process_name(pid: u32) -> Option<String> {
    use std::process::Command;

    // Linux menyediakan nama proses tanpa spawn; fallback ke `ps` di Unix lain.
    if let Ok(name) = std::fs::read_to_string(format!("/proc/{pid}/comm")) {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    let output = Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "comm="])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

#[cfg(unix)]
fn unix_process_alive(pid: u32) -> bool {
    use std::process::Command;

    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

#[cfg(unix)]
fn terminate_unix_pid(pid: u32) -> bool {
    use std::process::Command;

    let pid_text = pid.to_string();
    let _ = Command::new("kill")
        .args(["-TERM", &pid_text])
        .status();
    for _ in 0..10 {
        if !unix_process_alive(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = Command::new("kill")
        .args(["-KILL", &pid_text])
        .status();
    for _ in 0..5 {
        if !unix_process_alive(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::{
        is_mikrokas_process_name, parse_lsof_pids, parse_netstat_listening_pids,
        parse_ss_listening_pids, parse_tasklist_process_name,
    };

    #[test]
    fn mikrokas_process_name_matches_common_variants_only() {
        for name in [
            "mikrokas.exe",
            "MikroKas.exe",
            "mikrokas-host",
            "mikrokas-host.exe",
            "mikrokas",
        ] {
            assert!(is_mikrokas_process_name(name), "{name}");
        }
        for name in ["node.exe", "chrome", "python3", "cloudflared", ""] {
            assert!(!is_mikrokas_process_name(name), "{name}");
        }
    }

    #[test]
    fn parse_netstat_finds_ipv4_and_ipv6_listeners_for_exact_port() {
        let output = "\r
Active Connections\r
\r
  Proto  Local Address          Foreign Address        State           PID\r
  TCP    0.0.0.0:25567          0.0.0.0:0              LISTENING       1234\r
  TCP    [::]:25567             [::]:0                 LISTENING       4321\r
  TCP    127.0.0.1:25567        127.0.0.1:51000        ESTABLISHED     9999\r
  TCP    0.0.0.0:25568          0.0.0.0:0              LISTENING       7777\r
  TCP    192.168.1.5:2556       0.0.0.0:0              LISTENING       8888\r
";
        assert_eq!(parse_netstat_listening_pids(output, 25567), vec![1234, 4321]);
        assert_eq!(parse_netstat_listening_pids(output, 25568), vec![7777]);
        assert!(parse_netstat_listening_pids(output, 9999).is_empty());
    }

    #[test]
    fn parse_tasklist_extracts_name_for_matching_pid() {
        let output = "\"mikrokas.exe\",\"1234\",\"Console\",\"1\",\"42.000 K\"\r\n";
        assert_eq!(
            parse_tasklist_process_name(output, 1234),
            Some("mikrokas.exe".to_string())
        );
        assert_eq!(parse_tasklist_process_name(output, 9999), None);
        assert_eq!(
            parse_tasklist_process_name("INFO: No tasks are running which match the specified criteria.\r\n", 1234),
            None
        );
    }

    #[test]
    fn parse_lsof_reads_one_pid_per_line() {
        assert_eq!(parse_lsof_pids("1234\n5678\n\n1234\nbukan-angka\n"), vec![1234, 5678]);
        assert!(parse_lsof_pids("").is_empty());
    }

    #[test]
    fn parse_ss_finds_listener_pids_for_exact_port() {
        let output = "\
State  Recv-Q Send-Q Local Address:Port Peer Address:Port Process
LISTEN 0      128    0.0.0.0:25567    0.0.0.0:*         users:((\"mikrokas\",pid=1234,fd=20))
LISTEN 0      128    [::]:25567       [::]:*            users:((\"mikrokas-host\",pid=4321,fd=21))
LISTEN 0      128    0.0.0.0:25568    0.0.0.0:*         users:((\"mikrokas\",pid=7777,fd=22))
";
        assert_eq!(parse_ss_listening_pids(output, 25567), vec![1234, 4321]);
        assert_eq!(parse_ss_listening_pids(output, 25568), vec![7777]);
        assert!(parse_ss_listening_pids(output, 1234).is_empty());
    }
}
