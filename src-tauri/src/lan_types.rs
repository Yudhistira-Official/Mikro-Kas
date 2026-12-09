//! DTO LAN yang dipakai bersama oleh desktop dan Android.
//!
//! Modul ini sengaja dideklarasikan tanpa `#[cfg(not(target_os = "android"))]`
//! agar `commands/lan_server_cmd.rs` (yang ikut dikompilasi di Android) tidak
//! pernah merujuk modul `lan_server` yang hanya ada di desktop.
//!
//! Semua tipe di sini hanya data polos: serializable ke JSON via serde dan
//! tidak menyentuh SQLite/HTTP, sehingga aman dipakai lintas target.

use serde::{Deserialize, Serialize};

/// Satu antarmuka jaringan (adapter) yang terdeteksi pada perangkat Server.
///
/// Dipakai untuk menyusun kandidat IP pada QR pairing: adapter fisik dengan
/// default route diberi prioritas, adapter virtual (MuMu, Hyper-V, WSL, VPN)
/// tetap disertakan sebagai kandidat cadangan.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct NetworkInterface {
    /// Nama adapter apa adanya dari OS, mis. `Wi-Fi` atau `MuMuVMM`.
    pub name: String,
    /// Alamat IPv4 adapter dalam bentuk teks, mis. `192.168.1.10`.
    pub ip: String,
    /// True bila adapter terdeteksi virtual/VPN (MuMu, Hyper-V, WSL, Docker, dsb).
    pub is_virtual: bool,
    /// True untuk adapter peringkat teratas (default route) yang dipakai QR.
    pub is_primary: bool,
}

/// Satu catatan percobaan masuk (health check / verifikasi pairing) ke LAN Server.
///
/// Disimpan dalam ring buffer 10 slot di memori Server dan hanya diekspos lewat
/// IPC Tauri desktop, tidak pernah lewat HTTP `/api/health`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct InboundAttemptEntry {
    /// IP klien yang mencoba masuk, mis. `192.168.1.20`.
    pub ip: String,
    /// Endpoint yang diakses, mis. `health` atau `pairing_verify`.
    pub endpoint: String,
    /// Waktu percobaan (RFC 3339) untuk ditampilkan di halaman /jaringan.
    pub at: String,
}

/// Ringkasan percobaan masuk sejak QR pairing terakhir dibuat.
///
/// `distinct_ips_since_qr == 0` setelah QR tampil adalah gejala langsung
/// firewall/AP-isolation memblokir trafik klien.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct InboundAttemptSummary {
    /// Maksimal 10 percobaan terakhir, terbaru lebih dulu.
    pub recent: Vec<InboundAttemptEntry>,
    /// Jumlah IP klien berbeda yang mencoba sejak QR terakhir dibuat.
    pub distinct_ips_since_qr: usize,
    /// Total percobaan sejak QR terakhir dibuat (termasuk IP berulang).
    pub attempts_since_qr_generated: u64,
}

#[cfg(test)]
mod tests {
    use super::{InboundAttemptEntry, InboundAttemptSummary, NetworkInterface};

    #[test]
    fn network_interface_round_trips_through_json() {
        let iface = NetworkInterface {
            name: "Wi-Fi".to_string(),
            ip: "192.168.1.10".to_string(),
            is_virtual: false,
            is_primary: true,
        };
        let json = serde_json::to_string(&iface).unwrap();
        assert_eq!(serde_json::from_str::<NetworkInterface>(&json).unwrap(), iface);
    }

    #[test]
    fn inbound_attempt_summary_round_trips_through_json() {
        let summary = InboundAttemptSummary {
            recent: vec![InboundAttemptEntry {
                ip: "192.168.1.20".to_string(),
                endpoint: "health".to_string(),
                at: "2026-01-01T00:00:00Z".to_string(),
            }],
            distinct_ips_since_qr: 1,
            attempts_since_qr_generated: 3,
        };
        let json = serde_json::to_string(&summary).unwrap();
        assert_eq!(
            serde_json::from_str::<InboundAttemptSummary>(&json).unwrap(),
            summary
        );
        assert_eq!(InboundAttemptSummary::default().recent.len(), 0);
    }
}
