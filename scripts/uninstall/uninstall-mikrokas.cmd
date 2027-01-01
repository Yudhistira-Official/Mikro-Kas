@echo off
rem uninstall-mikrokas.cmd - Launcher double-click untuk uninstall-mikrokas.ps1
rem Meneruskan argumen seperti -Yes, -DryRun, -IncludeDownloads ke PowerShell.
setlocal

set "SCRIPT=%~dp0uninstall-mikrokas.ps1"
if not exist "%SCRIPT%" (
  echo [GAGAL] File skrip tidak ditemukan: "%SCRIPT%"
  pause
  exit /b 1
)

set "PS_EXE=powershell.exe"
where powershell.exe >nul 2>&1
if errorlevel 1 (
  where pwsh.exe >nul 2>&1
  if errorlevel 1 (
    echo [GAGAL] PowerShell tidak ditemukan di PATH.
    echo Pasang Windows PowerShell 5.1 atau PowerShell 7 terlebih dahulu.
    pause
    exit /b 1
  )
  set "PS_EXE=pwsh.exe"
)

"%PS_EXE%" -NoProfile -ExecutionPolicy Bypass -File "%SCRIPT%" %*
set "EXITCODE=%ERRORLEVEL%"

echo.
if not "%EXITCODE%"=="0" (
  echo Skrip selesai dengan kode keluar %EXITCODE%. Periksa pesan di atas.
) else (
  echo Skrip selesai.
)

echo.
pause
exit /b %EXITCODE%
