; windows-firewall.nsh
; Hook NSIS MikroKas: mengelola SATU aturan firewall inbound untuk LAN Server (TCP 8080)
; dan menambahkan direktori instalasi ke PATH pengguna agar `mikrokas-host` bisa
; dipanggil tanpa path absolut.
; Dipasang oleh Tauri v2 lewat `bundle.windows.nsis.installerHooks` pada build Windows.
; Tauri hanya menerima satu berkas hooks, jadi logika firewall + PATH digabung di sini.
; Tidak ada subprocess PowerShell runtime; aturan hanya diubah saat install/uninstall.

!include "StrFunc.nsh"
!include "LogicLib.nsh"

; Deklarasikan fungsi string yang dipakai. StrFunc mewajibkan deklarasi eksplisit
; di top-level sebelum fungsinya dipanggil.
${StrStr}
${UnStrRep}

; Beri tahu Explorer/shell bahwa environment berubah (WM_SETTINGCHANGE).
; /TIMEOUT mencegah installer menggantung bila ada jendela tidak responsif.
!macro MIKROKAS_PATH_NOTIFY
  SendMessage 65535 26 0 "STR:Environment" /TIMEOUT=5000
!macroend

; Tambahkan $INSTDIR ke HKCU\Environment\Path bila belum ada. Idempotent, sehingga
; reinstall/upgrade tidak menambah entri ganda.
!macro MIKROKAS_PATH_ADD
  ReadRegStr $0 HKCU "Environment" "Path"
  ; Bungkus dengan ';' supaya pencocokan hanya pada satu entri utuh, bukan substring
  ; (mis. $INSTDIR "C:\Program Files\MikroKas" tidak cocok dengan "MikroKas2").
  StrCpy $1 ";$0;"
  ${StrStr} $2 $1 ";$INSTDIR;"
  ${If} $2 == ""
    ${If} $0 == ""
      StrCpy $3 "$INSTDIR"
    ${Else}
      StrCpy $3 "$0;$INSTDIR"
    ${EndIf}
    ; WriteRegExpandStr mempertahankan tipe REG_EXPAND_SZ milik PATH.
    WriteRegExpandStr HKCU "Environment" "Path" "$3"
    !insertmacro MIKROKAS_PATH_NOTIFY
  ${EndIf}
!macroend

; Hapus $INSTDIR dari PATH pengguna (best-effort; tidak fatal bila tidak ada).
; Entri bisa berada di tengah/akhir (";$INSTDIR"), di awal ("$INSTDIR;"), atau
; menjadi satu-satunya entri ("$INSTDIR").
!macro MIKROKAS_PATH_REMOVE
  ReadRegStr $0 HKCU "Environment" "Path"
  ${If} $0 != ""
    ${UnStrRep} $1 $0 ";$INSTDIR" ""
    ${UnStrRep} $2 $1 "$INSTDIR;" ""
    ${UnStrRep} $3 $2 "$INSTDIR" ""
    ${If} $3 != $0
      WriteRegExpandStr HKCU "Environment" "Path" "$3"
      !insertmacro MIKROKAS_PATH_NOTIFY
    ${EndIf}
  ${EndIf}
!macroend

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
