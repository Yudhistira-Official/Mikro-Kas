#Requires -Version 5.1
<#
.SYNOPSIS
    Pembersih lengkap MikroKas untuk Windows (PowerShell 5.1+).

.DESCRIPTION
    Menghapus aplikasi MikroKas beserta data pengguna (database, user,
    konfigurasi, cache WebView, log, registry, shortcut, aturan firewall).
    Skrip ini dijalankan manual dan TIDAK dipanggil oleh uninstaller NSIS
    agar data pengguna tidak terhapus saat auto-update.

.PARAMETER Yes
    Lewati konfirmasi interaktif.

.PARAMETER DryRun
    Tampilkan aksi yang direncanakan tanpa menghapus atau menghentikan apa pun.

.PARAMETER IncludeDownloads
    Ikut hapus artifact Downloads (mikrokas_log.txt dan mikrokas_backup_*.db).
    Tanpa parameter ini, artifact Downloads dipertahankan.

.EXAMPLE
    .\uninstall-mikrokas.ps1 -DryRun
    .\uninstall-mikrokas.ps1
    .\uninstall-mikrokas.ps1 -Yes -IncludeDownloads
#>
param(
    [switch]$Yes,
    [switch]$DryRun,
    [switch]$IncludeDownloads
)

$ErrorActionPreference = 'Continue'

# Penghitung untuk ringkasan akhir.
$script:RemovedCount = 0
$script:SkippedCount = 0
$script:FailedCount = 0
$script:PlannedCount = 0
$script:Failures = New-Object System.Collections.ArrayList

# Path aturan firewall yang dibuat installer NSIS MikroKas.
$script:FirewallRuleName = 'MikroKas LAN Server (TCP 8080)'

function Write-Section {
    # Mencetak judul bagian agar output mudah dibaca.
    param([string]$Title)
    Write-Host ''
    Write-Host ('== {0} ==' -f $Title)
}

function Test-SafePath {
    # Guard keamanan: menolak path kosong, root drive, dan folder profil pengguna.
    param([string]$Path)
    if ([string]::IsNullOrWhiteSpace($Path)) { return $false }
    $trimmed = $Path.TrimEnd([char[]]@('\', '/'))
    if ($trimmed -eq '') { return $false }
    if ($trimmed -match '^[A-Za-z]:$') { return $false }
    if ($trimmed -match '\.\.') { return $false }
    if ($env:USERPROFILE) {
        $profileTrim = $env:USERPROFILE.TrimEnd([char[]]@('\', '/'))
        if ($trimmed -ieq $profileTrim) { return $false }
    }
    return $true
}

function Remove-AppPath {
    # Menghapus satu file/folder bila ada; mendukung DryRun dan catat kegagalan.
    param([string]$Path, [string]$Label = '')

    if (-not (Test-SafePath -Path $Path)) {
        Write-Host ('[GAGAL] Path tidak aman ditolak: {0}' -f $Path)
        $script:FailedCount++
        [void]$script:Failures.Add($Path)
        return
    }

    $exists = $false
    try { $exists = Test-Path -LiteralPath $Path } catch { $exists = $false }

    if ($DryRun) {
        if ($exists) {
            Write-Host ('[DRY-RUN] Hapus: {0}' -f $Path)
        } else {
            Write-Host ('[DRY-RUN] Hapus (bila ada): {0}' -f $Path)
        }
        $script:PlannedCount++
        return
    }

    if (-not $exists) {
        $script:SkippedCount++
        return
    }

    try {
        Remove-Item -LiteralPath $Path -Recurse -Force -ErrorAction Stop
        if (Test-Path -LiteralPath $Path) { throw 'Path masih ada setelah dihapus' }
        Write-Host ('[OK] Dihapus: {0}' -f $Path)
        $script:RemovedCount++
    } catch {
        Write-Host ('[GAGAL] Tidak dapat menghapus: {0} ({1})' -f $Path, $_.Exception.Message)
        $script:FailedCount++
        [void]$script:Failures.Add($Path)
    }
}

function Stop-MikroKasProcess {
    # Menghentikan proses mikrokas yang berjalan (best-effort).
    Write-Section 'Menghentikan proses MikroKas'
    if ($DryRun) {
        Write-Host '[DRY-RUN] Hentikan proses mikrokas bila berjalan (Get-Process -Name mikrokas)'
        return
    }
    $procs = @(Get-Process -Name 'mikrokas' -ErrorAction SilentlyContinue)
    if ($procs.Count -eq 0) {
        Write-Host '[LEWATI] Tidak ada proses mikrokas yang berjalan.'
        return
    }
    foreach ($p in $procs) {
        try {
            Stop-Process -Id $p.Id -Force -ErrorAction Stop
            Write-Host ('[OK] Proses dihentikan (PID {0})' -f $p.Id)
        } catch {
            Write-Host ('[PERINGATAN] Gagal menghentikan PID {0}: {1}' -f $p.Id, $_.Exception.Message)
        }
    }
}

function ConvertTo-UninstallerPath {
    # Mengambil path executable dari UninstallString (quoted atau dengan argumen).
    param([string]$Command)
    if ([string]::IsNullOrWhiteSpace($Command)) { return $null }
    $cmd = $Command.Trim()
    if ($cmd.StartsWith('"')) {
        $end = $cmd.IndexOf('"', 1)
        if ($end -gt 1) { return $cmd.Substring(1, $end - 1) }
        return $cmd.Trim('"')
    }
    if ($cmd -imatch '^(.+?\.exe)(\s|$)') {
        return $Matches[1].Trim()
    }
    $parts = $cmd -split '\s+'
    return $parts[0]
}

function Find-Uninstallers {
    # Mencari uninstaller resmi dari registry Uninstall dan path umum.
    Write-Section 'Mencari uninstaller resmi'
    $found = New-Object System.Collections.ArrayList
    $seen = @{}
    $roots = @(
        'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall',
        'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall',
        'HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall'
    )
    foreach ($root in $roots) {
        if (-not (Test-Path -Path $root)) { continue }
        try {
            $keys = @(Get-ChildItem -Path $root -ErrorAction SilentlyContinue)
        } catch { continue }
        foreach ($key in $keys) {
            $props = $null
            try { $props = Get-ItemProperty -Path $key.PSPath -ErrorAction SilentlyContinue } catch { continue }
            if ($null -eq $props) { continue }
            $displayName = ''
            if ($null -ne $props.DisplayName) { $displayName = [string]$props.DisplayName }
            if ($displayName -imatch 'mikrokas') {
                if ($null -ne $props.UninstallString) {
                    $exe = ConvertTo-UninstallerPath -Command ([string]$props.UninstallString)
                    if ($exe -and (Test-Path -LiteralPath $exe)) {
                        $keyName = $exe.ToLowerInvariant()
                        if (-not $seen.ContainsKey($keyName)) {
                            $seen[$keyName] = $true
                            [void]$found.Add($exe)
                        }
                    }
                }
                if ($null -ne $props.InstallLocation) {
                    $loc = [string]$props.InstallLocation
                    if (-not [string]::IsNullOrWhiteSpace($loc)) {
                        $candidate = Join-Path $loc 'uninstall.exe'
                        if (Test-Path -LiteralPath $candidate) {
                            $keyName = $candidate.ToLowerInvariant()
                            if (-not $seen.ContainsKey($keyName)) {
                                $seen[$keyName] = $true
                                [void]$found.Add($candidate)
                            }
                        }
                    }
                }
            }
        }
    }

    # Kandidat path umum instalasi NSIS/Tauri.
    $candidates = @()
    if ($env:LOCALAPPDATA) {
        $candidates += (Join-Path $env:LOCALAPPDATA 'mikrokas\uninstall.exe')
        $candidates += (Join-Path $env:LOCALAPPDATA 'Programs\mikrokas\uninstall.exe')
    }
    if ($env:ProgramFiles) {
        $candidates += (Join-Path $env:ProgramFiles 'mikrokas\uninstall.exe')
    }
    $pf86 = [Environment]::GetEnvironmentVariable('ProgramFiles(x86)')
    if ($pf86) {
        $candidates += (Join-Path $pf86 'mikrokas\uninstall.exe')
    }
    foreach ($candidate in $candidates) {
        if (Test-Path -LiteralPath $candidate) {
            $keyName = $candidate.ToLowerInvariant()
            if (-not $seen.ContainsKey($keyName)) {
                $seen[$keyName] = $true
                [void]$found.Add($candidate)
            }
        }
    }

    if ($found.Count -eq 0) {
        Write-Host '[LEWATI] Uninstaller resmi tidak ditemukan.'
    } else {
        foreach ($item in $found) {
            if ($DryRun) {
                Write-Host ('[DRY-RUN] Kandidat uninstaller: {0}' -f $item)
            } else {
                Write-Host ('Ditemukan uninstaller: {0}' -f $item)
            }
        }
    }
    return $found
}

function Invoke-Uninstallers {
    # Menjalankan uninstaller resmi pertama yang ada dengan argumen senyap /S.
    param($Uninstallers)
    Write-Section 'Menghapus aplikasi (uninstaller resmi)'
    if ($null -eq $Uninstallers -or $Uninstallers.Count -eq 0) {
        Write-Host '[LEWATI] Tidak ada uninstaller resmi yang dijalankan.'
        return
    }
    $target = $null
    foreach ($u in $Uninstallers) {
        if (Test-Path -LiteralPath $u) { $target = $u; break }
    }
    if ($null -eq $target) {
        Write-Host '[LEWATI] File uninstaller tidak ditemukan di disk.'
        return
    }
    if ($DryRun) {
        Write-Host ('[DRY-RUN] Jalankan: {0} /S' -f $target)
        $script:PlannedCount++
        return
    }
    try {
        Write-Host ('Menjalankan uninstaller: {0} /S' -f $target)
        Start-Process -FilePath $target -ArgumentList '/S' -Wait -ErrorAction Stop
        Start-Sleep -Seconds 2
        Write-Host '[OK] Uninstaller selesai dijalankan.'
        $script:RemovedCount++
    } catch {
        Write-Host ('[PERINGATAN] Uninstaller gagal dijalankan: {0}' -f $_.Exception.Message)
        $script:FailedCount++
        [void]$script:Failures.Add($target)
    }
}

function Remove-LeftoverRegistry {
    # Menghapus key registry sisa aplikasi dan key Uninstall sisa MikroKas.
    Write-Section 'Membersihkan sisa registry'
    $paths = New-Object System.Collections.ArrayList
    [void]$paths.Add('HKCU:\Software\com.yudhis.mikrokas')
    [void]$paths.Add('HKCU:\Software\mikrokas')

    $roots = @(
        'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall',
        'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall',
        'HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall'
    )
    foreach ($root in $roots) {
        if (-not (Test-Path -Path $root)) { continue }
        try {
            $keys = @(Get-ChildItem -Path $root -ErrorAction SilentlyContinue)
        } catch { continue }
        foreach ($key in $keys) {
            $props = $null
            try { $props = Get-ItemProperty -Path $key.PSPath -ErrorAction SilentlyContinue } catch { continue }
            if ($null -eq $props) { continue }
            $displayName = ''
            if ($null -ne $props.DisplayName) { $displayName = [string]$props.DisplayName }
            if ($displayName -imatch '^mikrokas$') {
                [void]$paths.Add($key.PSPath)
            }
        }
    }

    $seenPaths = @{}
    foreach ($p in $paths) {
        $lower = $p.ToLowerInvariant()
        if ($seenPaths.ContainsKey($lower)) { continue }
        $seenPaths[$lower] = $true
        if ($DryRun) {
            if (Test-Path -Path $p) {
                Write-Host ('[DRY-RUN] Hapus registry: {0}' -f $p)
            } else {
                Write-Host ('[DRY-RUN] Hapus registry (bila ada): {0}' -f $p)
            }
            $script:PlannedCount++
            continue
        }
        if (-not (Test-Path -Path $p)) { $script:SkippedCount++; continue }
        try {
            Remove-Item -Path $p -Recurse -Force -ErrorAction Stop
            Write-Host ('[OK] Registry dihapus: {0}' -f $p)
            $script:RemovedCount++
        } catch {
            Write-Host ('[GAGAL] Tidak dapat menghapus registry: {0} ({1})' -f $p, $_.Exception.Message)
            $script:FailedCount++
            [void]$script:Failures.Add($p)
        }
    }
}

function Remove-FirewallRule {
    # Menghapus aturan firewall Windows buatan installer NSIS (best-effort).
    Write-Section 'Menghapus aturan firewall Windows'
    $ruleName = $script:FirewallRuleName
    if ($DryRun) {
        Write-Host ('[DRY-RUN] netsh advfirewall firewall delete rule name="{0}"' -f $ruleName)
        return
    }
    try {
        $null = & netsh advfirewall firewall delete rule ('name={0}' -f $ruleName) 2>&1
        if ($LASTEXITCODE -eq 0) {
            Write-Host '[OK] Aturan firewall dihapus (atau memang tidak ada).'
        } else {
            Write-Host '[LEWATI] Aturan firewall tidak ditemukan atau butuh hak Administrator.'
        }
    } catch {
        Write-Host '[LEWATI] Gagal menjalankan netsh; aturan firewall mungkin perlu dihapus manual.'
    }
}

function Remove-Shortcuts {
    # Menghapus shortcut .lnk dan folder Start Menu milik MikroKas.
    Write-Section 'Menghapus shortcut'
    $paths = New-Object System.Collections.ArrayList

    if ($env:USERPROFILE) {
        $desktop = Join-Path $env:USERPROFILE 'Desktop'
        [void]$paths.Add((Join-Path $desktop 'MikroKas.lnk'))
        [void]$paths.Add((Join-Path $desktop 'mikrokas.lnk'))
    }
    if ($env:PUBLIC) {
        $publicDesktop = Join-Path $env:PUBLIC 'Desktop'
        [void]$paths.Add((Join-Path $publicDesktop 'MikroKas.lnk'))
        [void]$paths.Add((Join-Path $publicDesktop 'mikrokas.lnk'))
    }
    if ($env:APPDATA) {
        $startPrograms = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs'
        [void]$paths.Add((Join-Path $startPrograms 'MikroKas.lnk'))
        [void]$paths.Add((Join-Path $startPrograms 'mikrokas.lnk'))
        [void]$paths.Add((Join-Path $startPrograms 'MikroKas'))
        [void]$paths.Add((Join-Path $startPrograms 'mikrokas'))
    }
    if ($env:ProgramData) {
        $commonPrograms = Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs'
        [void]$paths.Add((Join-Path $commonPrograms 'MikroKas.lnk'))
        [void]$paths.Add((Join-Path $commonPrograms 'mikrokas.lnk'))
        [void]$paths.Add((Join-Path $commonPrograms 'MikroKas'))
        [void]$paths.Add((Join-Path $commonPrograms 'mikrokas'))
    }

    foreach ($item in $paths) {
        Remove-AppPath -Path $item
    }
}

function Remove-DownloadsArtifacts {
    # Menghapus artifact Downloads secara opt-in.
    Write-Section 'Artifact Downloads'
    if (-not $env:USERPROFILE) { return }
    $downloads = Join-Path $env:USERPROFILE 'Downloads'
    if (-not $IncludeDownloads) {
        Write-Host ('[LEWATI] Artefak Downloads dipertahankan: {0}\mikrokas_log.txt dan mikrokas_backup_*.db' -f $downloads)
        Write-Host '         Gunakan -IncludeDownloads untuk menghapusnya.'
        return
    }
    Remove-AppPath -Path (Join-Path $downloads 'mikrokas_log.txt')
    try {
        $files = @(Get-ChildItem -Path $downloads -Filter 'mikrokas_backup_*.db' -File -ErrorAction SilentlyContinue)
        foreach ($f in $files) {
            Remove-AppPath -Path $f.FullName
        }
    } catch {
        Write-Host '[LEWATI] Gagal membaca folder Downloads.'
    }
}

# ---------------------------------------------------------------------------
# Alur utama
# ---------------------------------------------------------------------------
Write-Host '=== Uninstall lengkap MikroKas (Windows) ==='
if ($DryRun) {
    Write-Host 'Mode dry-run: hanya menampilkan rencana, tidak menghapus apa pun.'
}

if (-not $Yes -and -not $DryRun) {
    Write-Host ''
    Write-Host 'Ringkasan tindakan:'
    Write-Host '  - Menghentikan proses MikroKas'
    Write-Host '  - Menjalankan uninstaller resmi MikroKas (bila ditemukan)'
    Write-Host '  - Menghapus data/config/cache com.yudhis.mikrokas dan mikrokas'
    Write-Host '  - Menghapus sisa registry, aturan firewall, dan shortcut'
    if ($IncludeDownloads) {
        Write-Host '  - Menghapus artifact Downloads (mikrokas_log.txt, mikrokas_backup_*.db)'
    } else {
        Write-Host '  - MEMPERTAHANKAN artifact Downloads'
    }
    Write-Host ''
    Write-Host 'PERHATIAN: Semua data di atas akan dihapus PERMANEN.'
    Write-Host 'Pastikan Anda sudah membackup data yang masih dibutuhkan.'
    Write-Host ''
    $answer = Read-Host "Ketik 'ya' untuk melanjutkan (ketik lain untuk batal)"
    if ($null -eq $answer) { $answer = '' }
    $answer = $answer.Trim().ToLowerInvariant()
    if ($answer -ne 'y' -and $answer -ne 'ya' -and $answer -ne 'yes') {
        Write-Host 'Dibatalkan. Tidak ada yang dihapus.'
        exit 1
    }
}

Stop-MikroKasProcess

$uninstallers = @(Find-Uninstallers)
Invoke-Uninstallers -Uninstallers $uninstallers

Write-Section 'Menghapus data dan folder aplikasi'
$dirs = New-Object System.Collections.ArrayList
if ($env:APPDATA) {
    [void]$dirs.Add((Join-Path $env:APPDATA 'com.yudhis.mikrokas'))
    [void]$dirs.Add((Join-Path $env:APPDATA 'mikrokas'))
}
if ($env:LOCALAPPDATA) {
    [void]$dirs.Add((Join-Path $env:LOCALAPPDATA 'com.yudhis.mikrokas'))
    [void]$dirs.Add((Join-Path $env:LOCALAPPDATA 'mikrokas'))
    [void]$dirs.Add((Join-Path $env:LOCALAPPDATA 'Programs\mikrokas'))
}
if ($env:ProgramFiles) {
    [void]$dirs.Add((Join-Path $env:ProgramFiles 'mikrokas'))
}
$pf86 = [Environment]::GetEnvironmentVariable('ProgramFiles(x86)')
if ($pf86) {
    [void]$dirs.Add((Join-Path $pf86 'mikrokas'))
}
foreach ($d in $dirs) {
    Remove-AppPath -Path $d
}

Remove-LeftoverRegistry
Remove-FirewallRule
Remove-Shortcuts
Remove-DownloadsArtifacts

Write-Section 'Ringkasan'
if ($DryRun) {
    Write-Host 'Mode dry-run: tidak ada file atau proses yang diubah.'
    Write-Host ('Direncanakan   : {0}' -f $script:PlannedCount)
} else {
    Write-Host ('Dihapus        : {0}' -f $script:RemovedCount)
}
Write-Host ('Dilewati       : {0}' -f $script:SkippedCount)
Write-Host ('Gagal          : {0}' -f $script:FailedCount)
if ($script:FailedCount -gt 0) {
    Write-Host ''
    Write-Host 'Langkah yang gagal:'
    foreach ($f in $script:Failures) {
        Write-Host ('  - {0}' -f $f)
    }
    Write-Host 'Anda mungkin perlu menjalankan ulang sebagai Administrator.'
}

if ($DryRun) { exit 0 }
if ($script:FailedCount -gt 0) { exit 1 }
exit 0
