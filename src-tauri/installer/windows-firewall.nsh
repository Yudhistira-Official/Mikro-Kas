; windows-firewall.nsh
; Hook NSIS MikroKas: mengelola SATU aturan firewall inbound untuk LAN Server (TCP 8080)
; dan menambahkan direktori instalasi ke PATH pengguna agar `mikrokas-host` bisa
; dipanggil tanpa path absolut.
; Dipasang oleh Tauri v2 lewat `bundle.windows.nsis.installerHooks` pada build Windows.
; Tauri hanya menerima satu berkas hooks, jadi logika PATH ada di windows-path.nsh.
; Tidak ada subprocess PowerShell runtime; aturan hanya diubah saat install/uninstall.

; Path absolut berkas ini dipakai Tauri saat meng-include; ${__FILEDIR__} membuat
; include bersaudara tetap ditemukan tanpa bergantung pada cwd makensis.
!include "${__FILEDIR__}/windows-path.nsh"

; Pasca-install: pastikan aturan lama dihapus dulu (idempotent saat reinstall/upgrade),
; lalu tambahkan aturan yang mengizinkan mikrokas.exe menerima koneksi dari subnet lokal.
!macro NSIS_HOOK_POSTINSTALL
  nsExec::ExecToLog 'netsh advfirewall firewall delete rule name="MikroKas LAN Server (TCP 8080)"'
  Pop $0
  nsExec::ExecToLog 'netsh advfirewall firewall add rule name="MikroKas LAN Server (TCP 8080)" dir=in action=allow protocol=TCP localport=8080 program="$INSTDIR\mikrokas.exe" remoteip=localsubnet profile=private,public'
  Pop $0
  ; Tambahkan $INSTDIR ke PATH pengguna supaya `mikrokas-host` dikenali di terminal baru.
  !insertmacro MIKROKAS_PATH_ADD
!macroend

; Pasca-uninstall: hapus aturan agar tidak meninggalkan izin firewall yatim.
!macro NSIS_HOOK_POSTUNINSTALL
  nsExec::ExecToLog 'netsh advfirewall firewall delete rule name="MikroKas LAN Server (TCP 8080)"'
  Pop $0
  ; Hapus entri PATH (best-effort; tidak gagal bila tidak ada).
  !insertmacro MIKROKAS_PATH_REMOVE
!macroend
