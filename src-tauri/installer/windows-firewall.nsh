; windows-firewall.nsh
; Hook NSIS MikroKas: mengelola SATU aturan firewall inbound untuk LAN Server (TCP 8080).
; Dipasang oleh Tauri v2 lewat `bundle.windows.nsis.installerHooks` pada build Windows.
; Tidak ada subprocess PowerShell runtime; aturan hanya diubah saat install/uninstall.

; Pasca-install: pastikan aturan lama dihapus dulu (idempotent saat reinstall/upgrade),
; lalu tambahkan aturan yang mengizinkan mikrokas.exe menerima koneksi dari subnet lokal.
!macro NSIS_HOOK_POSTINSTALL
  nsExec::ExecToLog 'netsh advfirewall firewall delete rule name="MikroKas LAN Server (TCP 8080)"'
  Pop $0
  nsExec::ExecToLog 'netsh advfirewall firewall add rule name="MikroKas LAN Server (TCP 8080)" dir=in action=allow protocol=TCP localport=8080 program="$INSTDIR\mikrokas.exe" remoteip=localsubnet profile=private,public'
  Pop $0
!macroend

; Pasca-uninstall: hapus aturan agar tidak meninggalkan izin firewall yatim.
!macro NSIS_HOOK_POSTUNINSTALL
  nsExec::ExecToLog 'netsh advfirewall firewall delete rule name="MikroKas LAN Server (TCP 8080)"'
  Pop $0
!macroend
