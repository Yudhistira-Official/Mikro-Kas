; windows-path.nsh
; Helper PATH pengguna untuk installer Windows MikroKas.
;
; Berkas ini hanya mendefinisikan macro bantu (MIKROKAS_PATH_*), bukan NSIS_HOOK_*.
; Konfigurasi Tauri hanya menerima SATU `bundle.windows.nsis.installerHooks`
; (schema: string, bukan array), jadi `installer/windows-firewall.nsh` meng-include
; berkas ini lalu memanggil macro-nya dari NSIS_HOOK_POSTINSTALL/POSTUNINSTALL.
;
; PATH level pengguna (HKCU\Environment) dipilih agar perubahan tidak butuh hak
; admin dan tidak mengubah PATH sistem untuk akun lain.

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
