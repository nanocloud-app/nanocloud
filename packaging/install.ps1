<#
.SYNOPSIS
    NanoCloud installer for Windows (PowerShell 5.1 or newer). Administrator
    rights are only needed for autostart at boot.

.DESCRIPTION
    Checks for an existing installation, asks where to put the binary, the
    data and the files, which port to use and whether to start NanoCloud
    automatically, then downloads the release for this machine, verifies it
    against the release's SHA256SUMS and sets everything up.

    Two modes, picked from your answer about autostart and from who runs it:
      user    not elevated; binary in %LOCALAPPDATA%\Programs\NanoCloud, data in
              %LOCALAPPDATA%\NanoCloud\data; autostart is a Scheduled Task that
              starts NanoCloud when you log on
      system  run as Administrator; binary in C:\Program Files\NanoCloud, data in
              C:\ProgramData\NanoCloud\data; autostart is a Scheduled Task that
              starts NanoCloud at boot, as SYSTEM

    Run it from a PowerShell prompt:

      irm https://raw.githubusercontent.com/nanocloud-app/nanocloud/main/packaging/install.ps1 | iex

    With options (a downloaded script block takes parameters):

      & ([scriptblock]::Create((irm https://raw.githubusercontent.com/nanocloud-app/nanocloud/main/packaging/install.ps1))) -Yes -Port 9000

    NANOCLOUD_RELEASES_URL points at another repository's API, like it does
    for `nanocloud update` (forks, mirrors, testing).

.PARAMETER Version      Install this release (X.Y.Z) instead of the newest.
.PARAMETER BinDir       Where the binary goes.
.PARAMETER DataDir      The data directory (database, config.toml, backups).
.PARAMETER StorageDir   Where the files are kept (default: <data>\storage).
.PARAMETER Port         The port to listen on.
.PARAMETER Autostart    Start automatically (at boot as Administrator, else at logon).
.PARAMETER NoAutostart  Do not set up autostart.
.PARAMETER Yes          No questions: use the defaults and the options above.
.PARAMETER Force        Install even if NanoCloud is already installed.
#>
[CmdletBinding(PositionalBinding = $false)]
param(
    [string]$Version = '',
    [string]$BinDir = '',
    [string]$DataDir = '',
    [string]$StorageDir = '',
    [int]$Port = 0,
    [switch]$Autostart,
    [switch]$NoAutostart,
    [switch]$Yes,
    [switch]$Force,
    [Parameter(ValueFromRemainingArguments = $true)][string[]]$Unexpected
)

# The script is organised in groups of functions (Ui-*, Detect-*, Release-*,
# Config-*, Service-*, Manifest-*), mirroring install.sh. It never calls
# `exit`, which would close the user's window when run through `iex`.

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$InstallUrl = 'https://raw.githubusercontent.com/nanocloud-app/nanocloud/main/packaging/install.ps1'
$RepoApi = if ($env:NANOCLOUD_RELEASES_URL) { $env:NANOCLOUD_RELEASES_URL } else { 'https://api.github.com/repos/nanocloud-app/nanocloud' }
$TaskName = 'NanoCloud'

$script:Cfg = @{
    Version = $Version.TrimStart('v'); BinDir = $BinDir; DataDir = $DataDir; StorageDir = $StorageDir
    Port = $Port; Autostart = ''; Mode = 'user'; ServiceKind = 'none'; ServiceFile = ''; PathAdded = 'no'
}
if ($Autostart) { $script:Cfg.Autostart = 'yes' }
if ($NoAutostart) { $script:Cfg.Autostart = 'no' }
$script:Interactive = (-not $Yes) -and [Environment]::UserInteractive -and (-not [Console]::IsInputRedirected)
$script:BoundArgs = $PSBoundParameters

# ------------------------------------------------------------ ui

function Say([string]$Text) { Write-Host $Text }
function Warn([string]$Text) { Write-Host $Text -ForegroundColor Yellow }
function Done { throw 'NANOCLOUD_DONE' }

# Ask: the answer, or the default when Enter is pressed (or no terminal).
function Ui-Ask([string]$Question, [string]$Default) {
    if (-not $script:Interactive) { return $Default }
    $reply = Read-Host "$Question [$Default]"
    if ([string]::IsNullOrWhiteSpace($reply)) { return $Default }
    return $reply.Trim()
}

function Ui-AskYesNo([string]$Question, [bool]$DefaultYes) {
    $hint = if ($DefaultYes) { 'Y/n' } else { 'y/N' }
    $default = if ($DefaultYes) { 'y' } else { 'n' }
    while ($true) {
        $reply = Ui-Ask "$Question ($hint)" $default
        if ($reply -match '^(y|yes)$') { return $true }
        if ($reply -match '^(n|no)$') { return $false }
        if (-not $script:Interactive) { return $DefaultYes }
        Warn 'Please answer y or n.'
    }
}

# Check-Path: an absolute path of safe characters (they end up in a .cmd
# launcher and in TOML). Returns the cleaned path, or $null with a message.
function Ui-CheckPath([string]$Value) {
    $p = [Environment]::ExpandEnvironmentVariables($Value.Trim())
    if ($p -notmatch '^[A-Za-z]:[\\/]') {
        Warn "'$Value' is not an absolute path (like C:\NanoCloud)."
        return $null
    }
    if ($p -match "['""%&^|<>!;]") {
        Warn "'$Value' has characters this installer does not accept (quotes and % & ^ | < > ! ;)."
        return $null
    }
    $p = $p.Replace('/', '\')
    while ($p.Length -gt 3 -and $p.EndsWith('\')) { $p = $p.Substring(0, $p.Length - 1) }
    return $p
}

function Ui-AskPath([string]$Question, [string]$Default) {
    while ($true) {
        $p = Ui-CheckPath (Ui-Ask $Question $Default)
        if ($p) { return $p }
        if (-not $script:Interactive) { throw 'invalid path' }
    }
}

# ------------------------------------------------------------ detect

function Detect-Platform {
    $arch = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
    switch ($arch) {
        'AMD64' { return 'win-x64' }
        'ARM64' { return 'win-arm64' }
        default { throw "no release for the $arch processor" }
    }
}

function Detect-Admin {
    $id = [Security.Principal.WindowsIdentity]::GetCurrent()
    return ([Security.Principal.WindowsPrincipal]$id).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Manifest-Dir([string]$Mode) {
    if ($Mode -eq 'system') { return (Join-Path $env:ProgramData 'nanocloud') }
    return (Join-Path $env:APPDATA 'nanocloud')
}

# Manifest-Read: install.env as a hashtable of KEY='value' lines.
function Manifest-Read([string]$File) {
    $m = @{}
    foreach ($line in Get-Content -LiteralPath $File) {
        if ($line -match "^([A-Z_]+)='(.*)'$") { $m[$Matches[1]] = $Matches[2] }
    }
    return $m
}

# Step 1: is NanoCloud already here? If so, point to `nanocloud update`.
function Detect-Existing {
    $found = ''
    $cmd = Get-Command nanocloud -ErrorAction SilentlyContinue
    if ($cmd) { $found = $cmd.Source }
    else {
        foreach ($c in @((Join-Path $env:LOCALAPPDATA 'Programs\NanoCloud\nanocloud.exe'), (Join-Path $env:ProgramFiles 'NanoCloud\nanocloud.exe'))) {
            if (Test-Path -LiteralPath $c) { $found = $c; break }
        }
    }
    $manifest = ''
    foreach ($mode in 'user', 'system') {
        $f = Join-Path (Manifest-Dir $mode) 'install.env'
        if (Test-Path -LiteralPath $f) { $manifest = $f; break }
    }
    if (-not $found -and -not $manifest) { return }

    Say 'NanoCloud is already installed:'
    if ($found) {
        Say "  binary:   $found"
        $v = try { (& $found --version) -join '' } catch { '(does not run)' }
        Say "  version:  $v"
    }
    if ($manifest) {
        $m = Manifest-Read $manifest
        Say "  data:     $($m.DATA_DIR)"
        Say "  storage:  $($m.STORAGE_DIR)"
        Say "  port:     $($m.PORT)"
        Say "  service:  $($m.SERVICE_KIND)"
        Say "  mode:     $($m.MODE)"
    }
    Say ''
    if ($Force) { Say 'Continuing because of -Force.'; Say ''; return }
    Say 'To update it, run:  nanocloud update'
    Say 'To install again anyway, run this installer with -Force.'
    Done
}

# Can this user listen on the port? A real bind is the most reliable test.
function Detect-PortFree([int]$Number) {
    $listener = $null
    try {
        $listener = New-Object System.Net.Sockets.TcpListener([System.Net.IPAddress]::Any, $Number)
        $listener.Start()
        return $true
    } catch {
        return $false
    } finally {
        if ($listener) { $listener.Stop() }
    }
}

# ------------------------------------------------------------ questions

# Show-ElevatedCommand: how to run this installer again as Administrator.
function Ui-ShowElevatedCommand {
    $args2 = '-Autostart'
    foreach ($k in $script:BoundArgs.Keys) {
        if ($k -in 'Autostart', 'NoAutostart') { continue }
        $v = $script:BoundArgs[$k]
        if ($v -is [switch]) { if ($v) { $args2 += " -$k" } }
        else { $args2 += " -$k '$v'" }
    }
    Say ''
    Say 'Open PowerShell as Administrator (right-click, Run as administrator) and run:'
    Say "  & ([scriptblock]::Create((irm $InstallUrl))) $args2"
}

# The first question: autostart, which decides the mode.
function Ui-AskAutostart {
    $admin = Detect-Admin
    $script:Cfg.Mode = if ($admin) { 'system' } else { 'user' }

    if (-not $script:Cfg.Autostart) {
        $when = if ($admin) { 'at boot' } else { 'when you log on' }
        $script:Cfg.Autostart = if (Ui-AskYesNo "Start NanoCloud automatically $when?" $true) { 'yes' } else { 'no' }
    }
    if ($script:Cfg.Autostart -ne 'yes' -or $admin) { return }

    # Autostart at boot without Administrator rights: elevate, or log-on only.
    Say ''
    Say 'Starting at boot needs Administrator rights. Without them, a task of'
    Say 'your own can start NanoCloud when you log on.'
    $choice = '2'
    if ($script:Interactive) {
        Say '  1) run this installer again as Administrator (shows the command)'
        Say '  2) start NanoCloud when I log on, no Administrator rights'
        $choice = Ui-Ask 'Choose' '2'
    }
    switch ($choice) {
        '1' { Ui-ShowElevatedCommand; Done }
        '2' { }
        default { throw 'please choose 1 or 2' }
    }
}

function Ui-AskPaths {
    $system = $script:Cfg.Mode -eq 'system'
    $defaultBin = if ($system) { Join-Path $env:ProgramFiles 'NanoCloud' } else { Join-Path $env:LOCALAPPDATA 'Programs\NanoCloud' }
    $defaultData = if ($system) { Join-Path $env:ProgramData 'NanoCloud\data' } else { Join-Path $env:LOCALAPPDATA 'NanoCloud\data' }

    foreach ($spec in @(
        @{ Key = 'BinDir'; Question = 'Where to install the binary?'; Default = $defaultBin },
        @{ Key = 'DataDir'; Question = 'Data directory (database, config.toml, backups)?'; Default = $defaultData },
        @{ Key = 'StorageDir'; Question = 'Storage directory (your files)?'; Default = $null })) {
        $key = $spec.Key
        if ($script:Cfg[$key]) {
            $p = Ui-CheckPath $script:Cfg[$key]
            if (-not $p) { throw "invalid -$key" }
            $script:Cfg[$key] = $p
        } else {
            $default = if ($spec.Default) { $spec.Default } else { Join-Path $script:Cfg.DataDir 'storage' }
            $script:Cfg[$key] = Ui-AskPath $spec.Question $default
        }
    }
}

function Ui-AskPort {
    if ($script:Cfg.Port -ne 0) {
        if ($script:Cfg.Port -lt 1 -or $script:Cfg.Port -gt 65535) { throw "'$($script:Cfg.Port)' is not a port number" }
        if (-not (Detect-PortFree $script:Cfg.Port)) { throw "port $($script:Cfg.Port) is in use or not allowed" }
        return
    }
    if (Detect-PortFree 80) { $default = 80 }
    else {
        Say ''
        Say 'Port 80 (the default web port) is not available here: it is in use or reserved.'
        Say 'Choose another port, such as 8080 or 9000.'
        $default = 8080
        foreach ($p in 8080, 9000, 8000, 8888) { if (Detect-PortFree $p) { $default = $p; break } }
    }
    while ($true) {
        $reply = Ui-Ask 'Network port?' "$default"
        $n = 0
        if (-not [int]::TryParse($reply, [ref]$n) -or $n -lt 1 -or $n -gt 65535) { Warn "'$reply' is not a port number." }
        elseif (-not (Detect-PortFree $n)) { Warn "Port $n is in use or not allowed." }
        else { $script:Cfg.Port = $n; return }
        if (-not $script:Interactive) { throw 'no usable port' }
    }
}

# Ui-AskAddToPath: put the binary directory on the PATH (user or machine).
function Ui-AskAddToPath {
    $scope = if ($script:Cfg.Mode -eq 'system') { 'Machine' } else { 'User' }
    $current = [Environment]::GetEnvironmentVariable('Path', $scope)
    $entries = @($current -split ';' | Where-Object { $_ })
    if ($entries -contains $script:Cfg.BinDir) { return }
    if (Ui-AskYesNo "Add $($script:Cfg.BinDir) to the $scope PATH?" $true) { $script:Cfg.PathAdded = 'yes' }
}

function Ui-Summary {
    $c = $script:Cfg
    $c.ServiceKind = 'none'
    if ($c.Autostart -eq 'yes') {
        if ($c.Mode -eq 'system') {
            $c.ServiceKind = 'task_system'
        } else {
            $c.ServiceKind = 'task_user'
        }
        $c.ServiceFile = Join-Path (Manifest-Dir $c.Mode) 'start-nanocloud.cmd'
    }
    Say ''
    Say 'NanoCloud will be installed like this:'
    Say "  binary:    $($c.BinDir)\nanocloud.exe"
    Say "  data:      $($c.DataDir)"
    Say "  storage:   $($c.StorageDir)"
    Say "  port:      $($c.Port)"
    switch ($c.ServiceKind) {
        'task_system' { Say "  autostart: Scheduled Task '$TaskName' at boot, as SYSTEM" }
        'task_user' { Say "  autostart: Scheduled Task '$TaskName' when you log on" }
        default { Say '  autostart: no' }
    }
    Say ''
    if ($script:Interactive -and -not (Ui-AskYesNo 'Continue?' $true)) { Say 'Nothing was changed.'; Done }
}

# ------------------------------------------------------------ release

# Release-Fetch: download a file. Falls back to curl.exe (Windows 10 and newer),
# which uses the system's TLS and proxy settings like a browser does.
function Release-Fetch([string]$Url, [string]$OutFile) {
    try { Invoke-WebRequest -UseBasicParsing -Uri $Url -OutFile $OutFile; return }
    catch { $first = $_.Exception.Message }
    $curl = Get-Command curl.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($curl) {
        & $curl.Source --fail --silent --show-error --location --output $OutFile $Url
        if ($LASTEXITCODE -eq 0) { return }
        if ($LASTEXITCODE -eq 35) {
            # Schannel could not reach the certificate revocation servers (CRL/OCSP),
            # typically a firewall. Browsers carry on; retry the same way. The
            # certificate chain and host name are still checked.
            Warn '  Could not check certificate revocation (blocked by the network?); retrying without that check.'
            & $curl.Source --fail --silent --show-error --location --ssl-no-revoke --output $OutFile $Url
            if ($LASTEXITCODE -eq 0) { return }
        }
    }
    throw "cannot download $Url ($first)"
}

# Release-Download: leaves the verified binary in $script:NewBinary.
function Release-Download([string]$Work, [string]$Platform) {
    # Modern TLS only: Windows PowerShell 5.1 offers old protocols by default,
    # and github.com can reset such a handshake ("unexpected error on a send").
    $tls = [Net.SecurityProtocolType]::Tls12
    if ([Enum]::GetNames([Net.SecurityProtocolType]) -contains 'Tls13') { $tls = $tls -bor [Net.SecurityProtocolType]::Tls13 }
    [Net.ServicePointManager]::SecurityProtocol = $tls
    $path = if ($script:Cfg.Version) { "/releases/tags/v$($script:Cfg.Version)" } else { '/releases/latest' }
    try { $release = Invoke-RestMethod -UseBasicParsing -Uri "$RepoApi$path" }
    catch { throw "cannot read the release from $RepoApi$path" }
    if (-not $release.tag_name) { throw 'the release answer has no tag' }
    $version = ([string]$release.tag_name).TrimStart('v')
    $script:Cfg.Version = $version

    $archive = "nanocloud-$version-$Platform.zip"
    $archiveUrl = ($release.assets | Where-Object { $_.browser_download_url -like "*/$archive" } | Select-Object -First 1).browser_download_url
    $sumsUrl = ($release.assets | Where-Object { $_.browser_download_url -like '*/SHA256SUMS' } | Select-Object -First 1).browser_download_url
    if (-not $archiveUrl) { throw "release $version has no download for $Platform" }
    if (-not $sumsUrl) { throw "release $version has no SHA256SUMS, so its download cannot be verified" }

    Say "Downloading NanoCloud $version ($Platform) ..."
    $zip = Join-Path $Work $archive
    Release-Fetch $archiveUrl $zip
    # To a file: a byte-array answer (octet-stream) is not text in PS 5.1.
    $sumsFile = Join-Path $Work 'SHA256SUMS'
    Release-Fetch $sumsUrl $sumsFile
    $sums = Get-Content -LiteralPath $sumsFile -Raw

    $expected = ''
    foreach ($line in ($sums -split "`n")) {
        if ($line -match '^\s*([0-9A-Fa-f]{64})\s+\*?(\S+)\s*$' -and $Matches[2] -eq $archive) { $expected = $Matches[1].ToLower(); break }
    }
    if (-not $expected) { throw "SHA256SUMS has no entry for $archive" }
    $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $zip).Hash.ToLower()
    if ($expected -ne $actual) { throw "checksum mismatch (expected $expected, got $actual). Nothing was installed." }
    Say 'Verified SHA-256.'

    $unpacked = Join-Path $Work 'unpacked'
    Expand-Archive -LiteralPath $zip -DestinationPath $unpacked
    $exe = Get-ChildItem -LiteralPath $unpacked -Recurse -Filter nanocloud.exe | Select-Object -First 1
    if (-not $exe) { throw 'the archive has no nanocloud.exe' }
    $reported = try { (& $exe.FullName --version) -join '' } catch { '' }
    if (-not $reported) { throw 'the new binary does not run on this machine' }
    if ($reported -ne "nanocloud $version") { throw "the new binary reports '$reported', expected nanocloud $version" }
    $script:NewBinary = $exe.FullName
}

# Release-InstallBinary: Windows can rename a running executable but not
# overwrite it, so the old file moves to nanocloud.old first (as `nanocloud
# update` does).
function Release-InstallBinary {
    $dir = $script:Cfg.BinDir
    try { New-Item -ItemType Directory -Force -Path $dir | Out-Null }
    catch { throw "cannot create $dir (choose another folder, or run as Administrator)" }
    $target = Join-Path $dir 'nanocloud.exe'
    if (Test-Path -LiteralPath $target) {
        Move-Item -LiteralPath $target -Destination (Join-Path $dir 'nanocloud.old.exe') -Force
    }
    Copy-Item -LiteralPath $script:NewBinary -Destination $target -Force
    Say "Installed $target"
}

# ------------------------------------------------------------ config

function Config-PrepareDirs {
    foreach ($d in $script:Cfg.DataDir, $script:Cfg.StorageDir) {
        try { New-Item -ItemType Directory -Force -Path $d | Out-Null }
        catch { throw "cannot create $d" }
    }
}

# Config-Write: config.toml with the answers. An existing file is kept as a
# backup. TOML literal strings ('...') need no escaping of backslashes.
function Config-Write {
    $c = $script:Cfg
    $file = Join-Path $c.DataDir 'config.toml'
    if (Test-Path -LiteralPath $file) {
        $backup = "$file.bak-$(Get-Date -Format yyyyMMddHHmmss)"
        Move-Item -LiteralPath $file -Destination $backup
        Say "Kept the old config.toml as $backup"
    }
    $lines = @(
        '# NanoCloud configuration, written by install.ps1.',
        '# All other settings keep their defaults; see docs/CONFIGURATION.md.',
        '# Restart NanoCloud after changing this file.',
        '',
        "port = $($c.Port)")
    if ($c.StorageDir -ne (Join-Path $c.DataDir 'storage')) { $lines += "storage_dir = '$($c.StorageDir)'" }
    # No byte-order mark: TOML parsers dislike it, and Windows PowerShell 5.1
    # adds one with `-Encoding UTF8`.
    [IO.File]::WriteAllText($file, (($lines -join "`r`n") + "`r`n"), (New-Object Text.UTF8Encoding($false)))
}

# ------------------------------------------------------------ service

function Service-Log { return (Join-Path $script:Cfg.DataDir 'nanocloud.log') }

# The task starts a hidden console that runs a small launcher, which appends
# the server's output (including the setup link) to nanocloud.log.
function Service-WriteLauncher {
    $c = $script:Cfg
    New-Item -ItemType Directory -Force -Path (Split-Path $c.ServiceFile) | Out-Null
    $text = "@echo off`r`n`"$($c.BinDir)\nanocloud.exe`" --data `"$($c.DataDir)`" serve >> `"$(Service-Log)`" 2>&1`r`n"
    [IO.File]::WriteAllText($c.ServiceFile, $text, [Text.Encoding]::ASCII)
}

function Service-Install {
    $c = $script:Cfg
    if ($c.ServiceKind -eq 'none') { return }
    Service-WriteLauncher
    Say "Installed $($c.ServiceFile)"

    $existing = Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
    if ($existing) { Stop-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue }

    $action = New-ScheduledTaskAction -Execute 'powershell.exe' `
        -Argument "-NoProfile -WindowStyle Hidden -Command `"Start-Process -FilePath '$($c.ServiceFile)' -WindowStyle Hidden -Wait`""
    $settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries `
        -StartWhenAvailable -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 1) `
        -ExecutionTimeLimit ([TimeSpan]::Zero) -MultipleInstances IgnoreNew
    if ($c.ServiceKind -eq 'task_system') {
        $trigger = New-ScheduledTaskTrigger -AtStartup
        $principal = New-ScheduledTaskPrincipal -UserId 'SYSTEM' -LogonType ServiceAccount -RunLevel Highest
    } else {
        $who = "$env:USERDOMAIN\$env:USERNAME"
        $trigger = New-ScheduledTaskTrigger -AtLogOn -User $who
        $principal = New-ScheduledTaskPrincipal -UserId $who -LogonType Interactive -RunLevel Limited
    }
    Register-ScheduledTask -TaskName $TaskName -Action $action -Trigger $trigger -Principal $principal `
        -Settings $settings -Description 'NanoCloud file manager' -Force | Out-Null
    Start-ScheduledTask -TaskName $TaskName
    if ($c.ServiceKind -eq 'task_system') { Say "Started the '$TaskName' task (it starts at boot, too)." }
    else { Say "Started the '$TaskName' task (it starts when you log on)." }
}

function Service-IsActive {
    $t = Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
    return ($t -and $t.State -eq 'Running')
}

function Service-SetupLink {
    $log = Service-Log
    if (-not (Test-Path -LiteralPath $log)) { return '' }
    $m = [regex]::Matches((Get-Content -LiteralPath $log -Raw), 'http://\S+/setup\?token=\S+')
    if ($m.Count -gt 0) { return $m[$m.Count - 1].Value }
    return ''
}

# ------------------------------------------------------------ path

function Config-AddToPath {
    if ($script:Cfg.PathAdded -ne 'yes') { return }
    $scope = if ($script:Cfg.Mode -eq 'system') { 'Machine' } else { 'User' }
    $current = [Environment]::GetEnvironmentVariable('Path', $scope)
    $new = if ($current) { "$current;$($script:Cfg.BinDir)" } else { $script:Cfg.BinDir }
    [Environment]::SetEnvironmentVariable('Path', $new, $scope)
    Say "Added $($script:Cfg.BinDir) to the $scope PATH (open a new window to use it)."
}

# ------------------------------------------------------------ manifest

# Manifest-Write: what was installed where, for the uninstaller and for
# nanocloud itself, which takes DATA_DIR as the default data directory of
# every command (src/install_record.rs reads this format).
function Manifest-Write {
    $c = $script:Cfg
    $dir = Manifest-Dir $c.Mode
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    $lines = @(
        '# Written by install.ps1; read by the uninstaller and by nanocloud,',
        '# whose commands use DATA_DIR unless given --data.',
        "MODE='$($c.Mode)'", "VERSION='$($c.Version)'", "BIN_DIR='$($c.BinDir)'",
        "DATA_DIR='$($c.DataDir)'", "STORAGE_DIR='$($c.StorageDir)'", "PORT='$($c.Port)'",
        "SERVICE_KIND='$($c.ServiceKind)'", "SERVICE_FILE='$($c.ServiceFile)'", "SERVICE_NAME='$TaskName'",
        "PATH_ADDED='$($c.PathAdded)'")
    [IO.File]::WriteAllText((Join-Path $dir 'install.env'), (($lines -join "`r`n") + "`r`n"), (New-Object Text.UTF8Encoding($false)))
}

# ------------------------------------------------------------ finish

function Ui-Finish {
    $c = $script:Cfg
    Say ''
    if ($c.ServiceKind -eq 'none') {
        Say 'Start NanoCloud with:'
        Say "  & '$($c.BinDir)\nanocloud.exe' --data '$($c.DataDir)' serve"
        Say 'The first start prints the link that creates the administrator account.'
    } else {
        $link = ''
        for ($i = 0; $i -lt 10; $i++) {
            $link = Service-SetupLink
            if ($link -or -not (Service-IsActive)) { break }
            Start-Sleep -Seconds 1
        }
        if ($link) {
            Say 'Finish the setup in a browser (keep this link private):'
            Say "  $link"
        } elseif (Service-IsActive) {
            Say "NanoCloud is running. Its log:  $(Service-Log)"
        } else {
            throw "the task did not start. See: $(Service-Log)"
        }
    }
    Say ''
    Say "Data and config.toml:  $($c.DataDir)"
    Say "Files:                 $($c.StorageDir)"
    Say 'Update later with:     nanocloud update'
}

# ------------------------------------------------------------ main

function Main {
    if ($Unexpected) {
        $hint = ''
        if ($Unexpected[0] -match '^--?(\w[\w-]*)$') { $hint = " PowerShell options look like -$((Get-Culture).TextInfo.ToTitleCase($Matches[1])) <value> (for example -Version 4.0.0)." }
        throw "unexpected argument '$($Unexpected -join ' ')'.$hint"
    }
    $platform = Detect-Platform
    Detect-Existing
    Ui-AskAutostart
    Ui-AskPaths
    Ui-AskPort
    Ui-AskAddToPath
    Ui-Summary

    $work = Join-Path ([IO.Path]::GetTempPath()) ("nanocloud-" + [Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $work | Out-Null
    try {
        Release-Download $work $platform
        Release-InstallBinary
        Config-PrepareDirs
        Config-Write
        Service-Install
        Config-AddToPath
        Manifest-Write
        Ui-Finish
    } finally {
        Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
    }
}

try { Main }
catch {
    if ($_.Exception.Message -ne 'NANOCLOUD_DONE') {
        Write-Host "Error: $($_.Exception.Message)" -ForegroundColor Red
        $global:LASTEXITCODE = 1
    }
}
