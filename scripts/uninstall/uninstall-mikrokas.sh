#!/usr/bin/env bash
# uninstall-mikrokas.sh - Pembersih lengkap MikroKas untuk Linux dan macOS.
#
# Tujuan:
#   Menghapus aplikasi MikroKas beserta seluruh data pengguna (database, user,
#   konfigurasi, cache, log) yang ditinggalkan di direktori data XDG/macOS.
#   Skrip ini dijalankan manual oleh pengguna dan TIDAK dipanggil oleh
#   uninstaller NSIS/auto-update agar data tidak terhapus saat upgrade.
#
# Parameter (flag):
#   -y, --yes              Lewati konfirmasi interaktif.
#   --dry-run              Tampilkan aksi yang direncanakan tanpa menghapus.
#   --include-downloads    Hapus artefak Downloads (mikrokas_log.txt dan
#                          mikrokas_backup_*.db). Default: dipertahankan.
#   -h, --help             Tampilkan bantuan ini.
#
# Efek samping:
#   - Menghentikan proses mikrokas yang berjalan.
#   - Menghapus paket DEB/RPM atau aplikasi macOS (best-effort).
#   - Menghapus direktori data/config/cache dan artefak terkait.
#
# Kode keluar:
#   0 = sukses atau dry-run, 1 = dibatalkan atau ada langkah yang gagal.

set -uo pipefail

# ---------------------------------------------------------------------------
# Konfigurasi global
# ---------------------------------------------------------------------------
APP_ID="com.yudhis.mikrokas"        # Identifier Tauri
APP_LEGACY="mikrokas"               # Nama folder lama/legacy
PKG_NAME="mikrokas"                 # Nama paket Linux

# Flag CLI (diisi oleh parse_args)
YES=0
DRY_RUN=0
INCLUDE_DOWNLOADS=0

# Penghitung untuk ringkasan akhir
REMOVED=0
PLANNED=0
SKIPPED=0
FAILED=0
# Daftar path gagal, dipisahkan karakter ';' untuk dicetak di ringkasan.
FAILED_PATHS=""

# Direktori home pengguna; wajib ada agar guard keamanan tidak salah hapus.
HOME_DIR="$(printenv HOME 2>/dev/null || true)"

# OS terdeteksi: "Linux" atau "Darwin"
OS_NAME="$(uname -s 2>/dev/null || echo Linux)"

# Prefix sudo untuk pesan dry-run (nilai sebenarnya dijalankan lewat run_priv)
if [ "$(id -u)" -eq 0 ]; then
  PRIV_LABEL=""
else
  PRIV_LABEL="sudo "
fi

# ---------------------------------------------------------------------------
# usage: cetak bantuan dan keluar dengan kode 0.
# ---------------------------------------------------------------------------
usage() {
  echo "Pemakaian: $(basename "$0") [opsi]"
  echo ""
  echo "Menghapus lengkap MikroKas (aplikasi + data pengguna) di Linux/macOS."
  echo ""
  echo "Opsi:"
  echo "  -y, --yes              Lewati konfirmasi (langsung hapus)."
  echo "  --dry-run              Tampilkan aksi yang direncanakan tanpa menghapus."
  echo "  --include-downloads    Ikut hapus artifact Downloads:"
  echo "                         ~/Downloads/mikrokas_log.txt dan mikrokas_backup_*.db."
  echo "                         Tanpa opsi ini, artifact tersebut dipertahankan."
  echo "  -h, --help             Tampilkan bantuan ini."
  echo ""
  echo "Peringatan:"
  echo "  Penghapusan bersifat PERMANEN. Backup data lewat menu Backup aplikasi bila"
  echo "  masih diperlukan. Database berisi user, password hash, pertanyaan keamanan,"
  echo "  token LAN, transaksi, dan pengaturan toko."
  echo ""
  echo "Contoh:"
  echo "  $(basename "$0") --dry-run"
  echo "  $(basename "$0")"
  echo "  $(basename "$0") --yes --include-downloads"
}

# ---------------------------------------------------------------------------
# parse_args: membaca argumen CLI ke variabel global.
# Parameter: argumen skrip ($@).
# Efek samping: mengisi YES/DRY_RUN/INCLUDE_DOWNLOADS atau keluar saat --help.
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
# record_failure: catat path yang gagal untuk ditampilkan di ringkasan.
# Parameter: $1 = label path.
# Efek samping: menambah FAILED dan FAILED_PATHS.
# ---------------------------------------------------------------------------
record_failure() {
  local label="${1:-tidak diketahui}"
  FAILED=$((FAILED + 1))
  FAILED_PATHS="${FAILED_PATHS}${label};"
}

# ---------------------------------------------------------------------------
# is_safe_path: validasi guard keamanan sebelum menghapus path.
# Parameter: $1 = path absolut.
# Mengembalikan 0 bila aman dihapus, 1 bila path berbahaya/kosong.
# ---------------------------------------------------------------------------
is_safe_path() {
  local p="${1:-}"
  # Tolak kosong, root, relatif, dan karakter traversal.
  [ -n "$p" ] || return 1
  case "$p" in
    /|.|..) return 1 ;;
  esac
  case "$p" in
    *..*) return 1 ;;
  esac
  # Harus path absolut minimal dua komponen (misal /tmp/mikrokas).
  case "$p" in
    /*/*) ;;
    *) return 1 ;;
  esac
  # Tolak HOME itu sendiri atau leluhur HOME (misal /home).
  case "${HOME_DIR:-/nonexistent-home}" in
    "$p"|"$p"/*) return 1 ;;
  esac
  return 0
}

# ---------------------------------------------------------------------------
# safe_remove: hapus satu path (file/direktori) dengan aman dan best-effort.
# Parameter: $1 = path yang akan dihapus.
# Efek samping: menghapus path atau hanya mencetak rencana saat DRY_RUN;
#               memperbarui counter REMOVED/PLANNED/SKIPPED/FAILED.
# ---------------------------------------------------------------------------
safe_remove() {
  local target="${1:-}"

  if ! is_safe_path "$target"; then
    echo "[GAGAL] Path tidak aman ditolak: ${target:-<kosong>}"
    record_failure "${target:-<kosong>}"
    return 0
  fi

  if [ "$DRY_RUN" -eq 1 ]; then
    if [ -e "$target" ] || [ -L "$target" ]; then
      echo "[DRY-RUN] Hapus: $target"
    else
      echo "[DRY-RUN] Hapus (bila ada): $target"
    fi
    PLANNED=$((PLANNED + 1))
    return 0
  fi

  if [ ! -e "$target" ] && [ ! -L "$target" ]; then
    SKIPPED=$((SKIPPED + 1))
    return 0
  fi

  if rm -rf "$target" 2>/dev/null; then
    echo "[OK] Dihapus: $target"
    REMOVED=$((REMOVED + 1))
  else
    echo "[GAGAL] Tidak dapat menghapus: $target"
    record_failure "$target"
  fi
}

# ---------------------------------------------------------------------------
# run_priv: jalankan perintah dengan hak root (langsung bila root, atau sudo).
# Parameter: perintah dan argumennya.
# Mengembalikan kode keluar perintah.
# ---------------------------------------------------------------------------
run_priv() {
  if [ "$(id -u)" -eq 0 ]; then
    "$@"
  elif command -v sudo >/dev/null 2>&1; then
    sudo "$@"
  else
    echo "[GAGAL] Butuh hak root tetapi sudo tidak tersedia."
    return 127
  fi
}

# ---------------------------------------------------------------------------
# stop_app: hentikan proses MikroKas yang sedang berjalan (best-effort).
# Efek samping: memanggil pkill -x mikrokas (kecuali DRY_RUN).
# ---------------------------------------------------------------------------
stop_app() {
  echo "=== Menghentikan proses MikroKas ==="
  if [ "$DRY_RUN" -eq 1 ]; then
    echo "[DRY-RUN] Hentikan proses: pkill -x mikrokas"
    return 0
  fi
  if pkill -x mikrokas 2>/dev/null; then
    echo "[OK] Proses mikrokas dihentikan."
  else
    echo "[LEWATI] Tidak ada proses mikrokas yang berjalan."
  fi
}

# ---------------------------------------------------------------------------
# remove_linux_package: lepas paket DEB/RPM MikroKas bila terpasang.
# Efek samping: menjalankan apt-get purge / dnf remove / rpm -e (kecuali DRY_RUN).
# ---------------------------------------------------------------------------
remove_linux_package() {
  echo "=== Menghapus paket Linux ==="

  # Cek paket DEB terpasang.
  if command -v dpkg-query >/dev/null 2>&1 \
    && dpkg-query -W -f='${Status}' "$PKG_NAME" 2>/dev/null | grep -q 'install ok installed'; then
    if [ "$DRY_RUN" -eq 1 ]; then
      echo "[DRY-RUN] ${PRIV_LABEL}apt-get purge -y $PKG_NAME"
      PLANNED=$((PLANNED + 1))
      return 0
    fi
    echo "Menghapus paket DEB: $PKG_NAME"
    if run_priv apt-get purge -y "$PKG_NAME"; then
      echo "[OK] Paket DEB dihapus."
      REMOVED=$((REMOVED + 1))
    else
      echo "[GAGAL] Gagal menghapus paket DEB: $PKG_NAME"
      record_failure "package:$PKG_NAME"
    fi
    return 0
  fi

  # Cek paket RPM terpasang.
  if command -v rpm >/dev/null 2>&1 && rpm -q "$PKG_NAME" >/dev/null 2>&1; then
    if command -v dnf >/dev/null 2>&1; then
      if [ "$DRY_RUN" -eq 1 ]; then
        echo "[DRY-RUN] ${PRIV_LABEL}dnf remove -y $PKG_NAME"
        PLANNED=$((PLANNED + 1))
        return 0
      fi
      echo "Menghapus paket RPM (dnf): $PKG_NAME"
      if run_priv dnf remove -y "$PKG_NAME"; then
        echo "[OK] Paket RPM dihapus."
        REMOVED=$((REMOVED + 1))
      else
        echo "[GAGAL] Gagal menghapus paket RPM: $PKG_NAME"
        record_failure "package:$PKG_NAME"
      fi
    else
      if [ "$DRY_RUN" -eq 1 ]; then
        echo "[DRY-RUN] ${PRIV_LABEL}rpm -e $PKG_NAME"
        PLANNED=$((PLANNED + 1))
        return 0
      fi
      echo "Menghapus paket RPM (rpm -e): $PKG_NAME"
      if run_priv rpm -e "$PKG_NAME"; then
        echo "[OK] Paket RPM dihapus."
        REMOVED=$((REMOVED + 1))
      else
        echo "[GAGAL] Gagal menghapus paket RPM: $PKG_NAME"
        record_failure "package:$PKG_NAME"
      fi
    fi
    return 0
  fi

  # Tidak ada paket terpasang: lewati diam-diam.
  return 0
}

# ---------------------------------------------------------------------------
# remove_macos_app: hapus /Applications/mikrokas.app bila ada.
# Efek samping: rm -rf biasa, atau sudo rm -rf bila /Applications tidak writable.
# ---------------------------------------------------------------------------
remove_macos_app() {
  local app_path="/Applications/mikrokas.app"
  echo "=== Menghapus aplikasi macOS ==="

  if [ ! -e "$app_path" ] && [ ! -L "$app_path" ]; then
    SKIPPED=$((SKIPPED + 1))
    return 0
  fi

  if [ "$DRY_RUN" -eq 1 ]; then
    if [ -w "/Applications" ]; then
      echo "[DRY-RUN] rm -rf $app_path"
    else
      echo "[DRY-RUN] sudo rm -rf $app_path"
    fi
    PLANNED=$((PLANNED + 1))
    return 0
  fi

  if [ -w "/Applications" ]; then
    if rm -rf "$app_path" 2>/dev/null; then
      echo "[OK] Dihapus: $app_path"
      REMOVED=$((REMOVED + 1))
    else
      echo "[GAGAL] Tidak dapat menghapus: $app_path"
      record_failure "$app_path"
    fi
  else
    if run_priv rm -rf "$app_path"; then
      echo "[OK] Dihapus: $app_path"
      REMOVED=$((REMOVED + 1))
    else
      echo "[GAGAL] Tidak dapat menghapus: $app_path"
      record_failure "$app_path"
    fi
  fi
}

# ---------------------------------------------------------------------------
# remove_downloads_artifacts: hapus artefak publik di ~/Downloads secara opt-in.
# Efek samping: menghapus mikrokas_log.txt dan file mikrokas_backup_*.db (bukan
#               direktori) hanya bila INCLUDE_DOWNLOADS=1.
# ---------------------------------------------------------------------------
remove_downloads_artifacts() {
  local downloads="$HOME_DIR/Downloads"

  echo "=== Artifact Downloads ==="
  if [ "$INCLUDE_DOWNLOADS" -ne 1 ]; then
    echo "[LEWATI] Artefak Downloads dipertahankan: $downloads/mikrokas_log.txt dan $downloads/mikrokas_backup_*.db"
    echo "         Gunakan --include-downloads untuk menghapusnya."
    return 0
  fi

  safe_remove "$downloads/mikrokas_log.txt"

  # Glob hanya file backup di folder Downloads; nullglob mencegah pola literal.
  shopt -s nullglob
  local f
  for f in "$downloads"/mikrokas_backup_*.db; do
    if [ -f "$f" ]; then
      safe_remove "$f"
    fi
  done
  shopt -u nullglob
}

# ---------------------------------------------------------------------------
# confirm: minta konfirmasi eksplisit kecuali --yes atau --dry-run.
# Efek samping: keluar dengan kode 1 bila pengguna tidak mengetik y/ya/yes.
# ---------------------------------------------------------------------------
confirm() {
  if [ "$YES" -eq 1 ] || [ "$DRY_RUN" -eq 1 ]; then
    return 0
  fi

  echo
  echo "Ringkasan tindakan:"
  echo "  - Menghentikan proses MikroKas"
  echo "  - Menghapus paket/aplikasi MikroKas (bila terpasang)"
  echo "  - Menghapus data/config/cache untuk $APP_ID dan $APP_LEGACY"
  case "$OS_NAME" in
    Darwin)
      echo "  - Menghapus file aplikasi dan sisa data macOS"
      ;;
    *)
      echo "  - Menghapus shortcut .desktop dan /tmp/mikrokas"
      ;;
  esac
  if [ "$INCLUDE_DOWNLOADS" -eq 1 ]; then
    echo "  - Menghapus artifact Downloads (mikrokas_log.txt, mikrokas_backup_*.db)"
  else
    echo "  - MEMPERTAHANKAN artifact Downloads"
  fi
  echo
  echo "PERHATIAN: Semua data di atas akan dihapus PERMANEN."
  echo "Pastikan Anda sudah membackup data yang masih dibutuhkan."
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
# remove_user_paths: hapus seluruh path data pengguna sesuai OS.
# Efek samping: memanggil safe_remove untuk tiap path.
# ---------------------------------------------------------------------------
remove_user_paths() {
  echo "=== Menghapus data pengguna ==="

  # Direktori XDG (Linux dan sebagian macOS bila XDG di-set).
  local data_home="${XDG_DATA_HOME:-$HOME_DIR/.local/share}"
  local config_home="${XDG_CONFIG_HOME:-$HOME_DIR/.config}"
  local cache_home="${XDG_CACHE_HOME:-$HOME_DIR/.cache}"

  safe_remove "$data_home/$APP_ID"
  safe_remove "$data_home/$APP_LEGACY"
  safe_remove "$config_home/$APP_ID"
  safe_remove "$config_home/$APP_LEGACY"
  safe_remove "$cache_home/$APP_ID"
  safe_remove "$cache_home/$APP_LEGACY"

  # Entri desktop Linux.
  safe_remove "$data_home/applications/mikrokas.desktop"
  safe_remove "$data_home/applications/$APP_ID.desktop"

  # Data sementara fallback.
  safe_remove "/tmp/mikrokas"

  # Lokasi khusus macOS.
  if [ "$OS_NAME" = "Darwin" ]; then
    safe_remove "$HOME_DIR/Library/Application Support/$APP_ID"
    safe_remove "$HOME_DIR/Library/Application Support/$APP_LEGACY"
    safe_remove "$HOME_DIR/Library/Caches/$APP_ID"
    safe_remove "$HOME_DIR/Library/Logs/$APP_ID"
    safe_remove "$HOME_DIR/Library/WebKit/$APP_ID"
    safe_remove "$HOME_DIR/Library/Preferences/$APP_ID.plist"
  fi
}

# ---------------------------------------------------------------------------
# print_summary: cetak ringkasan hasil akhir dan pesan kegagalan.
# ---------------------------------------------------------------------------
print_summary() {
  echo
  echo "=== Ringkasan ==="
  if [ "$DRY_RUN" -eq 1 ]; then
    echo "Mode dry-run: tidak ada file atau proses yang diubah."
    echo "Direncanakan   : $PLANNED"
  else
    echo "Dihapus        : $REMOVED"
  fi
  echo "Dilewati       : $SKIPPED"
  echo "Gagal          : $FAILED"

  if [ "$FAILED" -gt 0 ]; then
    echo
    echo "Langkah yang gagal:"
    printf '%s\n' "$FAILED_PATHS" | tr ';' '\n' | sed '/^$/d; s/^/  - /'
    echo "Anda mungkin perlu menjalankan ulang dengan hak administrator/root."
  fi
}

# ---------------------------------------------------------------------------
# main: alur utama skrip.
# ---------------------------------------------------------------------------
main() {
  parse_args "$@"

  if [ -z "$HOME_DIR" ]; then
    echo "[GAGAL] Variabel HOME tidak diset. Tidak dapat menentukan path pengguna." >&2
    exit 1
  fi

  echo "=== Uninstall lengkap MikroKas ($OS_NAME) ==="
  if [ "$DRY_RUN" -eq 1 ]; then
    echo "Mode dry-run: hanya menampilkan rencana, tidak menghapus apa pun."
  fi

  confirm

  stop_app

  case "$OS_NAME" in
    Darwin)
      remove_macos_app
      ;;
    Linux)
      remove_linux_package
      ;;
    *)
      echo "=== Paket aplikasi ==="
      echo "[LEWATI] OS tidak dikenali ($OS_NAME); pelepasan paket dilewati."
      ;;
  esac

  remove_user_paths
  remove_downloads_artifacts

  print_summary

  if [ "$DRY_RUN" -eq 1 ]; then
    exit 0
  fi
  if [ "$FAILED" -gt 0 ]; then
    exit 1
  fi
  exit 0
}

main "$@"
