#!/usr/bin/env bash
# uninstall-mikrokas-android.sh - Uninstall MikroKas di perangkat Android via adb.
#
# Tujuan:
#   Meng-uninstall paket com.yudhis.mikrokas sehingga data privat aplikasi
#   (database, user, WebView localStorage, dll.) ikut terhapus oleh Android.
#   Opsional menghapus artefak publik di /sdcard/Download.
#
# Parameter (flag):
#   -y, --yes                 Lewati konfirmasi.
#   --dry-run                 Tampilkan aksi yang direncanakan tanpa menjalankan.
#   --include-downloads       Hapus mikrokas_log.txt dan mikrokas_backup_*.db
#                             di /sdcard/Download. Default: dipertahankan.
#   -s <id>, --serial <id>    Pilih serial perangkat bila ada lebih dari satu.
#   -h, --help                Tampilkan bantuan.
#
# Efek samping:
#   - Memanggil adb: am force-stop lalu uninstall paket.
#
# Kode keluar:
#   0 = sukses atau dry-run, 1 = dibatalkan/gagal (adb tidak ada, perangkat
#   ambigu, atau uninstall gagal).

set -uo pipefail

# ---------------------------------------------------------------------------
# Konfigurasi global
# ---------------------------------------------------------------------------
PKG_NAME="com.yudhis.mikrokas"   # applicationId/package Android
SERIAL=""                        # Serial perangkat (opsional via --serial)
YES=0
DRY_RUN=0
INCLUDE_DOWNLOADS=0

# ---------------------------------------------------------------------------
# usage: cetak bantuan dan keluar dengan kode 0.
# ---------------------------------------------------------------------------
usage() {
  echo "Pemakaian: $(basename "$0") [opsi]"
  echo ""
  echo "Menghapus MikroKas di perangkat Android melalui adb."
  echo ""
  echo "Opsi:"
  echo "  -y, --yes                 Lewati konfirmasi."
  echo "  --dry-run                 Tampilkan perintah yang direncanakan tanpa menjalankan."
  echo "  --include-downloads       Ikut hapus artifact Downloads di perangkat:"
  echo "                            /sdcard/Download/mikrokas_log.txt"
  echo "                            /sdcard/Download/mikrokas_backup_*.db"
  echo "                            Tanpa opsi ini, artifact tersebut dipertahankan."
  echo "  -s, --serial <id>         Serial perangkat (wajib bila lebih dari satu perangkat)."
  echo "  -h, --help                Tampilkan bantuan ini."
  echo ""
  echo "Catatan:"
  echo "  Data privat aplikasi (database berisi user, password hash, pertanyaan keamanan,"
  echo "  konfigurasi LAN, transaksi, WebView localStorage) dihapus otomatis oleh"
  echo "  perintah uninstall. File backup/PDF yang Anda simpan manual di penyimpanan"
  echo "  publik TIDAK dihapus."
  echo ""
  echo "Contoh:"
  echo "  $(basename "$0") --dry-run"
  echo "  $(basename "$0") --yes"
  echo "  $(basename "$0") --serial emulator-5554 --yes --include-downloads"
}

# ---------------------------------------------------------------------------
# parse_args: baca argumen CLI ke variabel global.
# Parameter: argumen skrip ($@).
# Efek samping: mengisi flag global atau keluar saat argumen salah/--help.
# ---------------------------------------------------------------------------
parse_args() {
  while [ "$#" -gt 0 ]; do
    case "$1" in
      -y|--yes)
        YES=1
        ;;
      --dry-run)
        DRY_RUN=1
        ;;
      --include-downloads)
        INCLUDE_DOWNLOADS=1
        ;;
      -s|--serial)
        if [ "$#" -lt 2 ] || [ -z "${2:-}" ]; then
          echo "[GAGAL] Opsi $1 membutuhkan nilai serial perangkat." >&2
          exit 1
        fi
        SERIAL="$2"
        shift
        ;;
      -h|--help)
        usage
        exit 0
        ;;
      *)
        echo "[GAGAL] Opsi tidak dikenal: $1" >&2
        echo "Gunakan --help untuk melihat pemakaian." >&2
        exit 1
        ;;
    esac
    shift
  done
}

# ---------------------------------------------------------------------------
# print_manual_steps: panduan manual saat adb tidak tersedia.
# ---------------------------------------------------------------------------
print_manual_steps() {
  echo
  echo "Langkah manual tanpa adb:"
  echo "  1. Buka Settings > Apps > MikroKas."
  echo "  2. Pilih Uninstall (data privat aplikasi ikut terhapus)."
  echo "  3. Opsional: hapus /sdcard/Download/mikrokas_log.txt dan file"
  echo "     mikrokas_backup_*.db melalui aplikasi Files."
  echo "  4. Pasang adb (Android Platform Tools) untuk pembersihan otomatis."
}

# ---------------------------------------------------------------------------
# find_device: tentukan serial perangkat target.
# Efek samping: mengisi global SERIAL; keluar 1 bila tidak ada atau ambigu.
# ---------------------------------------------------------------------------
find_device() {
  if [ -n "$SERIAL" ]; then
    return 0
  fi

  # Kumpulkan serial berstatus 'device' dari output adb devices.
  local devices=""
  devices="$(adb devices 2>/dev/null | tr -d '\r' | grep 'device$' | cut -f1)"

  if [ -z "$devices" ]; then
    echo "[GAGAL] Tidak ada perangkat Android yang terhubung (status 'device')." >&2
    echo "Pastikan USB debugging aktif dan perangkat sudah mengizinkan komputer ini." >&2
    exit 1
  fi

  local count=""
  count="$(printf '%s\n' "$devices" | wc -l | tr -d ' ')"
  if [ "$count" -gt 1 ]; then
    echo "[GAGAL] Ditemukan lebih dari satu perangkat:" >&2
    printf '%s\n' "$devices" | sed 's/^/  - /' >&2
    echo "Pilih salah satu dengan --serial <id>." >&2
    exit 1
  fi

  SERIAL="$(printf '%s\n' "$devices" | head -n 1)"
}

# ---------------------------------------------------------------------------
# confirm: minta konfirmasi eksplisit kecuali --yes atau --dry-run.
# Efek samping: keluar 1 bila jawaban bukan y/ya/yes.
# ---------------------------------------------------------------------------
confirm() {
  if [ "$YES" -eq 1 ] || [ "$DRY_RUN" -eq 1 ]; then
    return 0
  fi

  echo
  echo "Ringkasan tindakan:"
  echo "  - Perangkat : $SERIAL"
  echo "  - Paket     : $PKG_NAME"
  echo "  - Menghentikan paksa aplikasi, lalu uninstall paket."
  echo "  - Data privat aplikasi (database, user, WebView) akan terhapus PERMANEN."
  if [ "$INCLUDE_DOWNLOADS" -eq 1 ]; then
    echo "  - Menghapus artifact Downloads di perangkat (mikrokas_log.txt, mikrokas_backup_*.db)"
  else
    echo "  - MEMPERTAHANKAN artifact Downloads di perangkat"
  fi
  echo

  local answer=""
  read -r -p "Ketik 'ya' untuk melanjutkan (ketik lain untuk batal): " answer || answer=""
  answer="$(printf '%s' "$answer" | tr '[:upper:]' '[:lower:]')"
  case "$answer" in
    y|ya|yes)
      return 0
      ;;
    *)
      echo "Dibatalkan. Tidak ada yang dihapus."
      exit 1
      ;;
  esac
}

# ---------------------------------------------------------------------------
# print_preserved_notice: tampilkan catatan artefak Downloads yang dipertahankan.
# ---------------------------------------------------------------------------
print_preserved_notice() {
  echo "[LEWATI] Artefak Downloads di perangkat dipertahankan:"
  echo "         /sdcard/Download/mikrokas_log.txt"
  echo "         /sdcard/Download/mikrokas_backup_*.db"
  echo "         Gunakan --include-downloads untuk menghapusnya."
}

# ---------------------------------------------------------------------------
# main: alur utama skrip.
# ---------------------------------------------------------------------------
main() {
  parse_args "$@"

  # adb wajib tersedia.
  if ! command -v adb >/dev/null 2>&1; then
    echo "[GAGAL] Perintah 'adb' tidak ditemukan di PATH." >&2
    print_manual_steps
    exit 1
  fi

  find_device

  echo "=== Uninstall MikroKas Android ==="
  echo "Perangkat : $SERIAL"
  echo "Paket     : $PKG_NAME"
  if [ "$DRY_RUN" -eq 1 ]; then
    echo "Mode dry-run: hanya menampilkan perintah, tidak ada yang dijalankan."
  fi

  confirm

  # Mode dry-run: cetak rencana lalu keluar tanpa menyentuh perangkat.
  if [ "$DRY_RUN" -eq 1 ]; then
    echo "[DRY-RUN] adb -s $SERIAL shell am force-stop $PKG_NAME"
    echo "[DRY-RUN] adb -s $SERIAL uninstall $PKG_NAME"
    if [ "$INCLUDE_DOWNLOADS" -eq 1 ]; then
      echo "[DRY-RUN] adb -s $SERIAL shell rm -f /sdcard/Download/mikrokas_log.txt"
      echo "[DRY-RUN] adb -s $SERIAL shell \"rm -f /sdcard/Download/mikrokas_backup_*.db\""
    else
      print_preserved_notice
    fi
    echo "Data privat (database, user, WebView) akan dihapus oleh uninstall."
    exit 0
  fi

  # Hentikan paksa aplikasi (best-effort, abaikan kegagalan).
  echo "=== Menghentikan aplikasi ==="
  if adb -s "$SERIAL" shell am force-stop "$PKG_NAME" >/dev/null 2>&1; then
    echo "[OK] Aplikasi dihentikan (atau memang tidak berjalan)."
  else
    echo "[LEWATI] Gagal atau tidak perlu force-stop; lanjut ke uninstall."
  fi

  # Uninstall paket; data privat dihapus otomatis oleh Android.
  echo "=== Uninstall paket ==="
  local uninstall_failed=0
  local output=""
  if output="$(adb -s "$SERIAL" uninstall "$PKG_NAME" 2>&1)"; then
    if printf '%s' "$output" | grep -q 'Success'; then
      echo "[OK] Paket $PKG_NAME berhasil di-uninstall."
      echo "Data privat (database, user, WebView) sudah terhapus."
    else
      echo "[GAGAL] Uninstall tidak mengembalikan Success: $output"
      uninstall_failed=1
    fi
  else
    echo "[GAGAL] Perintah uninstall gagal: $output"
    uninstall_failed=1
  fi

  # Artefak Downloads (opt-in).
  echo "=== Artifact Downloads ==="
  if [ "$INCLUDE_DOWNLOADS" -eq 1 ]; then
    if adb -s "$SERIAL" shell rm -f /sdcard/Download/mikrokas_log.txt >/dev/null 2>&1; then
      echo "[OK] mikrokas_log.txt dihapus (bila ada)."
    else
      echo "[LEWATI] Gagal menghapus /sdcard/Download/mikrokas_log.txt."
    fi
    if adb -s "$SERIAL" shell "rm -f /sdcard/Download/mikrokas_backup_*.db" >/dev/null 2>&1; then
      echo "[OK] mikrokas_backup_*.db dihapus (bila ada)."
    else
      echo "[LEWATI] Gagal menghapus /sdcard/Download/mikrokas_backup_*.db."
    fi
  else
    print_preserved_notice
  fi

  if [ "$uninstall_failed" -ne 0 ]; then
    exit 1
  fi
  exit 0
}

main "$@"
