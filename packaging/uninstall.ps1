<#
.SYNOPSIS
    NanoCloud uninstaller for Windows (PowerShell 5.1 or newer).

.DESCRIPTION
    Removes what install.ps1 set up: the Scheduled Task (stopped and
    removed), the launcher, the binary, the PATH entry and the install record.
    It reads that record, install.env, from %APPDATA%\nanocloud (user
    installs) or %ProgramData%\nanocloud (system installs, run as
    Administrator).

    Your data and files are KEPT unless you say otherwise, and each is its own
    question:
      data directory   database, accounts, config.toml, backups
      storage          the files NanoCloud manages (may be a separate folder)

      irm https://raw.githubusercontent.com/nanocloud-app/nanocloud/main/packaging/uninstall.ps1 | iex

    With options:

      & ([scriptblock]::Create((irm https://raw.githubusercontent.com/nanocloud-app/nanocloud/main/packaging/uninstall.ps1))) -Yes -RemoveData

.PARAMETER RemoveData   Also delete the data directory.
.PARAMETER RemoveFiles  Also delete the storage directory (your files!).
.PARAMETER Yes          No questions; keeps data and files unless the two
                        options above are given.
#>
[CmdletBinding()]
param(
    [switch]$RemoveData,
    [switch]$RemoveFiles,
    [switch]$Yes
)

# Same structure as uninstall.sh. It never calls `exit`, which would close the
# user's window when run through `iex`.

$ErrorActionPreference = 'Stop'

$script:Interactive = (-not $Yes) -and [Environment]::UserInteractive -and (-not [Console]::IsInputRedirected)

# ------------------------------------------------------------ ui

function Say([string]$Text) { Write-Host $Text }
function Warn([string]$Text) { Write-Host $Text -ForegroundColor Yellow }
function Done { throw 'NANOCLOUD_DONE' }

# Ui-AskYesNo: without a terminal, the default.
function Ui-AskYesNo([string]$Question, [bool]$DefaultYes) {
    if (-not $script:Interactive) { return $DefaultYes }
    $hint = if ($DefaultYes) { 'Y/n' } else { 'y/N' }
    while ($true) {
        $reply = Read-Host "$Question ($hint)"
        if ([string]::IsNullOrWhiteSpace($reply)) { return $DefaultYes }
        if ($reply -match '^(y|yes)$') { return $true }
        if ($reply -match '^(n|no)$') { return $false }
        Warn 'Please answer y or n.'
    }
}

# ------------------------------------------------------------ detect

function Detect-Admin {
    $id = [Security.Principal.WindowsIdentity]::GetCurrent()
    return ([Security.Principal.WindowsPrincipal]$id).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Manifest-Dir([string]$Mode) {
    if ($Mode -eq 'system') { return (Join-Path $env:ProgramData 'nanocloud') }
    return (Join-Path $env:APPDATA 'nanocloud')
}

# Manifest-Load: install.env as a hashtable; the file is also kept in 'File'.
function Manifest-Load {
    foreach ($mode in 'user', 'system') {
        $f = Join-Path (Manifest-Dir $mode) 'install.env'
        if (-not (Test-Path -LiteralPath $f)) { continue }
        $m = @{ File = $f }
        foreach ($line in Get-Content -LiteralPath $f) {
            if ($line -match "^([A-Z_]+)='(.*)'$") { $m[$Matches[1]] = $Matches[2] }
        }
        return $m
    }
    Say 'No NanoCloud installation record found (install.env), so there is'
    Say 'nothing for this script to remove. If you installed another way,'
    Say 'delete the binary and the data directory yourself.'
    Done
}

# ------------------------------------------------------------ safety

# A folder is only deleted when it is clearly not a system or personal one.
function Safe-ToDelete([string]$Dir) {
    if (-not $Dir -or $Dir -notmatch '^[A-Za-z]:\\.+') { return $false }
    $d = $Dir.TrimEnd('\').ToLower()
    $protected = @($env:USERPROFILE, $env:LOCALAPPDATA, $env:APPDATA, $env:ProgramData, $env:ProgramFiles,
        ${env:ProgramFiles(x86)}, $env:SystemRoot, (Join-Path $env:SystemDrive 'Users')) |
        Where-Object { $_ } | ForEach-Object { $_.TrimEnd('\').ToLower() }
    if ($protected -contains $d) { return $false }
    return (Test-Path -LiteralPath $Dir -PathType Container)
}

function Data-LooksRight([hashtable]$M) {
    return ((Test-Path -LiteralPath (Join-Path $M.DATA_DIR 'nanocloud.db')) -or
            (Test-Path -LiteralPath (Join-Path $M.DATA_DIR 'config.toml')))
}

# ------------------------------------------------------------ service

function Service-StopAndRemove([hashtable]$M) {
    if ($M.SERVICE_KIND -notin 'task_user', 'task_system') { return }
    $name = if ($M.SERVICE_NAME) { $M.SERVICE_NAME } else { 'NanoCloud' }
    if (Get-ScheduledTask -TaskName $name -ErrorAction SilentlyContinue) {
        Stop-ScheduledTask -TaskName $name -ErrorAction SilentlyContinue
        Unregister-ScheduledTask -TaskName $name -Confirm:$false
    }
    # The task's console may outlive it: stop the server we installed.
    $exe = Join-Path $M.BIN_DIR 'nanocloud.exe'
    Get-Process -Name nanocloud -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -eq $exe } | Stop-Process -Force -ErrorAction SilentlyContinue
    if ($M.SERVICE_FILE) { Remove-Item -LiteralPath $M.SERVICE_FILE -Force -ErrorAction SilentlyContinue }
    Say 'Removed the Scheduled Task.'
}

# ------------------------------------------------------------ remove

function Remove-Binary([hashtable]$M) {
    foreach ($n in 'nanocloud.exe', 'nanocloud.old.exe') {
        $f = Join-Path $M.BIN_DIR $n
        if (Test-Path -LiteralPath $f) {
            try { Remove-Item -LiteralPath $f -Force; Say "Removed $f" }
            catch { Warn "Could not remove $f (is NanoCloud still running?)." }
        }
    }
    # The installer's own folder is removed when nothing else is in it.
    if ((Test-Path -LiteralPath $M.BIN_DIR) -and -not (Get-ChildItem -LiteralPath $M.BIN_DIR -Force)) {
        Remove-Item -LiteralPath $M.BIN_DIR -Force -ErrorAction SilentlyContinue
    }
}

function Remove-FromPath([hashtable]$M) {
    if ($M.PATH_ADDED -ne 'yes') { return }
    $scope = if ($M.MODE -eq 'system') { 'Machine' } else { 'User' }
    $current = [Environment]::GetEnvironmentVariable('Path', $scope)
    $kept = @($current -split ';' | Where-Object { $_ -and ($_.TrimEnd('\') -ne $M.BIN_DIR.TrimEnd('\')) })
    [Environment]::SetEnvironmentVariable('Path', ($kept -join ';'), $scope)
    Say "Removed $($M.BIN_DIR) from the $scope PATH."
}

function Remove-Dir([string]$What, [string]$Dir) {
    if (-not (Safe-ToDelete $Dir)) { Warn "Not deleting '$Dir': it does not look like a NanoCloud folder."; return }
    Remove-Item -LiteralPath $Dir -Recurse -Force
    Say "Deleted ${What}: $Dir"
}

# ------------------------------------------------------------ main

function Main {
    $m = Manifest-Load
    if ($m.MODE -eq 'system' -and -not (Detect-Admin)) {
        throw 'this is a system-wide installation; run the uninstaller from a PowerShell opened as Administrator'
    }

    $storageInData = ($m.STORAGE_DIR -eq (Join-Path $m.DATA_DIR 'storage'))
    Say "NanoCloud $(if ($m.VERSION) { $m.VERSION + ' ' })was installed as:"
    Say "  binary:   $($m.BIN_DIR)\nanocloud.exe"
    Say "  data:     $($m.DATA_DIR)"
    Say "  storage:  $($m.STORAGE_DIR)"
    Say "  service:  $($m.SERVICE_KIND)"
    Say ''

    # Data and files: keep unless asked, and ask separately.
    $removeData = [bool]$RemoveData
    $removeFiles = [bool]$RemoveFiles
    if (-not $PSBoundParameters.ContainsKey('RemoveData')) {
        $removeData = Ui-AskYesNo 'Also delete the data directory (accounts, database, config.toml)?' $false
    }
    if (-not $PSBoundParameters.ContainsKey('RemoveFiles')) {
        if (-not $storageInData -or $removeData) {
            $removeFiles = Ui-AskYesNo "Also delete the storage directory (YOUR FILES, $($m.STORAGE_DIR))?" $false
        }
    }
    if ($script:Interactive -and -not (Ui-AskYesNo 'Uninstall NanoCloud now?' $true)) {
        Say 'Nothing was changed.'
        Done
    }

    Service-StopAndRemove $m
    Remove-Binary $m
    Remove-FromPath $m
    if ($removeFiles) { Remove-Dir 'the storage directory' $m.STORAGE_DIR }
    if ($removeData) {
        if ((Data-LooksRight $m) -and $storageInData -and -not $removeFiles -and (Test-Path -LiteralPath $m.STORAGE_DIR)) {
            # The files live inside the data directory: delete the rest only.
            if (Safe-ToDelete $m.DATA_DIR) {
                Get-ChildItem -LiteralPath $m.DATA_DIR -Force | Where-Object { $_.Name -ne 'storage' } |
                    Remove-Item -Recurse -Force
            }
            Say "Deleted the data in $($m.DATA_DIR); kept your files in $($m.STORAGE_DIR)"
        } elseif ((Data-LooksRight $m) -or -not (Test-Path -LiteralPath $m.DATA_DIR)) {
            Remove-Dir 'the data directory' $m.DATA_DIR
        } else {
            Warn "Not deleting '$($m.DATA_DIR)': it has no nanocloud.db or config.toml."
        }
    }
    Remove-Item -LiteralPath $m.File -Force
    $dir = Split-Path $m.File
    if (-not (Get-ChildItem -LiteralPath $dir -Force)) { Remove-Item -LiteralPath $dir -Force -ErrorAction SilentlyContinue }

    Say ''
    Say 'NanoCloud is uninstalled.'
    if (-not $removeData) { Say "Kept the data:  $($m.DATA_DIR)" }
    if (-not $removeFiles -and (Test-Path -LiteralPath $m.STORAGE_DIR)) { Say "Kept the files: $($m.STORAGE_DIR)" }
}

try { Main }
catch {
    if ($_.Exception.Message -ne 'NANOCLOUD_DONE') {
        Write-Host "Error: $($_.Exception.Message)" -ForegroundColor Red
        $global:LASTEXITCODE = 1
    }
}
