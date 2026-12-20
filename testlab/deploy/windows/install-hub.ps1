#Requires -RunAsAdministrator
<#
.SYNOPSIS
  Installs or updates the native Windows FullMagValid Central Hub (Node 24 + Caddy Cloudflare DNS-01).
.DESCRIPTION
  - Verifies Node >= 22.13 (Node 24 LTS recommended) and F:\FullMagValid\fullmagvalid.env
  - Hardens NTFS ACL recursively on F:\FullMagValid (SYSTEM, Administrators, current user SID)
  - Downloads official Caddy with github.com/caddy-dns/cloudflare plugin
  - Stages and builds testlab workspaces into F:\FullMagValid\app (without Playwright browser download)
  - Renders UTF-8 (no BOM) Caddyfile and UTF-8 supervisor scripts immune to PS 5.1 stderr errors
  - Configures Windows Defender Firewall (TCP 8443 from campus CIDR + WSL adapter; blocks external 4180)
  - Registers and starts persistent Scheduled Tasks FullMagValid-Server and FullMagValid-Caddy as SYSTEM
  - Verifies local API health and HTTPS endpoint health
#>
[CmdletBinding()]
param(
    [string]$DataRoot = "F:\FullMagValid",
    [string]$SourceTestlabDir = "",
    [string]$Domain = "valid.fullmag.mzelent.pl",
    [int]$HttpsPort = 8443,
    [int]$InternalPort = 4180,
    [string[]]$CampusCidrs = @("150.254.0.0/16"),
    [switch]$SkipBuild,
    [switch]$ForceCaddyDownload
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest
$ProgressPreference = "SilentlyContinue"

# Ensure Windows PowerShell 5.1 negotiates TLS 1.2/1.3 for caddyserver.com and HTTPS healthchecks.
try {
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12 -bor 3072
} catch {
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
}

function Write-Step([string]$Msg) {
    Write-Host ""
    Write-Host "==> $Msg" -ForegroundColor Cyan
}

function Write-Utf8NoBom([string]$Path, [string]$Content) {
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($Path, $Content, $utf8NoBom)
}

function Write-Utf8WithBom([string]$Path, [string]$Content) {
    $utf8Bom = New-Object System.Text.UTF8Encoding($true)
    [System.IO.File]::WriteAllText($Path, $Content, $utf8Bom)
}

function Escape-PsSingle([string]$Value) {
    return $Value.Replace("'", "''")
}

function Parse-EnvFile([string]$Path) {
    $map = @{}
    foreach ($line in Get-Content -LiteralPath $Path -Encoding UTF8) {
        $trimmed = $line.Trim()
        if (-not $trimmed -or $trimmed.StartsWith("#")) { continue }
        $idx = $trimmed.IndexOf("=")
        if ($idx -le 0) { continue }
        $k = $trimmed.Substring(0, $idx).Trim()
        $v = $trimmed.Substring($idx + 1).Trim()
        if ($v.Length -ge 2 -and (($v.StartsWith('"') -and $v.EndsWith('"')) -or ($v.StartsWith("'") -and $v.EndsWith("'")))) {
            $v = $v.Substring(1, $v.Length - 2)
        }
        $map[$k] = $v
    }
    return $map
}

function Invoke-NativeChecked([scriptblock]$Command, [string]$FailureMessage, [int]$MaxOkExitCode = 0) {
    $prevPref = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        $output = & $Command 2>&1
        $code = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $prevPref
    }
    if ($code -lt 0 -or $code -gt $MaxOkExitCode) {
        $details = ($output | Out-String).Trim()
        throw "$FailureMessage (exit code $code)`n$details"
    }
    return $output
}

function Test-HubInstallProcess($Process, [string]$RootPath) {
    if ($Process.Name -eq "caddy.exe") {
        return $Process.ExecutablePath -eq (Join-Path $RootPath "bin\caddy.exe")
    }
    if ($Process.Name -ne "node.exe" -or -not $Process.CommandLine) { return $false }
    $entry = Join-Path $RootPath "app\portal\api\dist\main.js"
    return $Process.CommandLine -match ('^\s*(?:"[^"]+"|\S+)\s+(?:--no-warnings\s+)?"?' + [regex]::Escape($entry) + '"?\s*$')
}

function Resolve-InstallQueue([string]$Path, [DateTimeOffset]$Since) {
    # Called only after stopping the old portal and while holding update.lock.
    # Earlier portals could enqueue work even after the installer took the lock.
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) { return }
    $pending = Get-Content -LiteralPath $Path -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($pending.state -ne "queued" -or [DateTimeOffset]$pending.started_at -lt $Since) { return }
    $pending.state = "idle"
    $now = [DateTime]::UtcNow.ToString("o")
    $pending | Add-Member -NotePropertyName updated_at -NotePropertyValue $now -Force
    $pending | Add-Member -NotePropertyName finished_at -NotePropertyValue $now -Force
    $tmp = "$Path.tmp-$PID"
    Write-Utf8NoBom $tmp ($pending | ConvertTo-Json -Depth 4)
    Move-Item -Force -LiteralPath $tmp -Destination $Path
}

if (-not $SourceTestlabDir) {
    # ProviderPath strips the PS 5.1 'Microsoft.PowerShell.Core\FileSystem::' prefix on \\wsl.localhost UNC paths.
    $SourceTestlabDir = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot "..\..")).ProviderPath.TrimEnd("\")
}
if (-not (Test-Path -LiteralPath (Join-Path $SourceTestlabDir "package.json"))) {
    throw "Cannot locate testlab/package.json under '$SourceTestlabDir'."
}

Write-Step "1/8 Checking Windows Node.js runtime"
$nodeCmd = Get-Command node.exe -ErrorAction SilentlyContinue
if (-not $nodeCmd) {
    throw "node.exe not found in PATH. Install Node 24 LTS first (winget install OpenJS.NodeJS.24) and open a new Administrator PowerShell."
}
$npmCmd = Get-Command npm.cmd -ErrorAction SilentlyContinue
if (-not $npmCmd) {
    throw "npm.cmd not found in PATH."
}
$nodeVerRaw = ((Invoke-NativeChecked { & $nodeCmd.Source -v } "Failed to query node version") -join "").Trim()
if ($nodeVerRaw -notmatch '^v(\d+)\.(\d+)\.') {
    throw "Unexpected node version output: $nodeVerRaw"
}
$nodeMajor = [int]$Matches[1]
$nodeMinor = [int]$Matches[2]
if ($nodeMajor -lt 22 -or ($nodeMajor -eq 22 -and $nodeMinor -lt 13)) {
    throw "Node >= 22.13 (Node 24 recommended) is required for built-in node:sqlite. Found: $nodeVerRaw"
}
Write-Host "Node runtime OK: $nodeVerRaw ($($nodeCmd.Source))"

Write-Step "2/8 Validating directory layout, fullmagvalid.env, and NTFS ACLs"
$DataRoot = $DataRoot.TrimEnd("\")
$updateHubSrc = Join-Path $PSScriptRoot "update-hub.ps1"
if (-not (Test-Path -LiteralPath $updateHubSrc -PathType Leaf)) {
    throw "Missing updater script next to install-hub.ps1: $updateHubSrc"
}
# Even creating app between the updater's two renames breaks the swap.
$installStarted = [DateTimeOffset]::UtcNow
$installLock = & $updateHubSrc -DataRoot $DataRoot -AcquireInstallLock
if ($installLock -isnot [IO.FileStream]) { throw "Cannot acquire the Hub deployment lock." }
try {
$dirs = @(
    $DataRoot,
    (Join-Path $DataRoot "app"),
    (Join-Path $DataRoot "bin"),
    (Join-Path $DataRoot "config"),
    (Join-Path $DataRoot "data"),
    (Join-Path $DataRoot "data\backups"),
    (Join-Path $DataRoot "deps"),
    (Join-Path $DataRoot "artifacts"),
    (Join-Path $DataRoot "caddy-data"),
    (Join-Path $DataRoot "logs")
)
foreach ($d in $dirs) {
    if (-not (Test-Path -LiteralPath $d)) {
        New-Item -ItemType Directory -Path $d -Force | Out-Null
    }
}

$envPath = Join-Path $DataRoot "fullmagvalid.env"
if (-not (Test-Path -LiteralPath $envPath)) {
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot "fullmagvalid.env.example") -Destination $envPath
    throw "Created template at $envPath. Fill in all secrets and re-run install-hub.ps1."
}

$envMap = Parse-EnvFile $envPath
$requiredKeys = @(
    "FULLMAGVALID_GITHUB_CLIENT_ID",
    "FULLMAGVALID_GITHUB_CLIENT_SECRET",
    "FULLMAGVALID_SESSION_SECRET",
    "CLOUDFLARE_API_TOKEN"
)
foreach ($rk in $requiredKeys) {
    if (-not $envMap.ContainsKey($rk) -or -not $envMap[$rk] -or $envMap[$rk].StartsWith("REPLACE_WITH_")) {
        throw "Missing or placeholder secret '$rk' in $envPath."
    }
}
foreach ($optKey in @("FULLMAGVALID_PROVISIONER_TOKEN", "FULLMAGVALID_GITHUB_ISSUES_TOKEN", "FULLMAGVALID_GITHUB_READ_TOKEN")) {
    if ($envMap.ContainsKey($optKey) -and $envMap[$optKey].StartsWith("REPLACE_WITH_")) {
        throw "Placeholder value detected for '$optKey' in $envPath. Set a real secret or remove the line."
    }
}
if ($envMap["FULLMAGVALID_SESSION_SECRET"].Length -lt 32) {
    throw "FULLMAGVALID_SESSION_SECRET in $envPath must be at least 32 characters."
}
if ($envMap.ContainsKey("FULLMAGVALID_PORT") -and $envMap["FULLMAGVALID_PORT"]) {
    $envPort = [int]$envMap["FULLMAGVALID_PORT"]
    if ($envPort -ne $InternalPort) {
        Write-Warning "FULLMAGVALID_PORT in fullmagvalid.env ($envPort) differs from -InternalPort ($InternalPort); aligning InternalPort to $envPort."
        $InternalPort = $envPort
    }
}

# Lock down NTFS ACL on the ENTIRE DataRoot tree using locale-independent SIDs (SYSTEM, Administrators, current user)
# so non-admin local users cannot tamper with SYSTEM-executed scripts or read TLS private keys / env secrets.
$currentSid = [System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value
Invoke-NativeChecked {
    & icacls $DataRoot /inheritance:r /grant:r "*S-1-5-18:(OI)(CI)(F)" "*S-1-5-32-544:(OI)(CI)(F)" "*${currentSid}:(OI)(CI)(F)"
} "Failed to harden NTFS ACL on $DataRoot" | Out-Null
Invoke-NativeChecked {
    & icacls $envPath /inheritance:r /grant:r "*S-1-5-18:(F)" "*S-1-5-32-544:(F)" "*${currentSid}:(F)"
} "Failed to harden NTFS ACL on $envPath" | Out-Null
Write-Host "Env file verified and NTFS ACL restricted on $DataRoot (SYSTEM, Administrators, current user SID)."

Write-Step "3/8 Stopping any existing FullMagValid tasks before update"
foreach ($taskName in @("FullMagValid-Caddy", "FullMagValid-Server")) {
    $existing = Get-ScheduledTask -TaskName $taskName -TaskPath "\" -ErrorAction SilentlyContinue
    if ($existing) {
        Stop-ScheduledTask -TaskName $taskName -TaskPath "\" -ErrorAction Stop
    }
}
Start-Sleep -Seconds 2
# Also terminate any lingering node.exe / caddy.exe spawned from this DataRoot so files and ports are cleanly freed.
try {
    $lingering = Get-CimInstance Win32_Process -ErrorAction SilentlyContinue | Where-Object {
        Test-HubInstallProcess $_ $DataRoot
    }
    foreach ($p in $lingering) {
        Stop-Process -Id $p.ProcessId -Force -ErrorAction SilentlyContinue
    }
} catch {
    # Ignore CIM query errors on restricted hosts.
}
Start-Sleep -Seconds 1
try {
    Resolve-InstallQueue (Join-Path $DataRoot "data\update-status.json") $installStarted
} catch {
    # A damaged status file must not strand the server after it has stopped.
    Write-Warning "Could not reconcile a queued update. Check data\update-status.json after installation."
}

Write-Step "4/8 Installing Caddy with Cloudflare DNS-01 module"
$caddyExe = Join-Path $DataRoot "bin\caddy.exe"
if ($ForceCaddyDownload -or -not (Test-Path -LiteralPath $caddyExe)) {
    $caddyUrl = "https://caddyserver.com/api/download?os=windows&arch=amd64&p=github.com%2Fcaddy-dns%2Fcloudflare"
    Write-Host "Downloading Caddy (with caddy-dns/cloudflare) from caddyserver.com..."
    Invoke-WebRequest -Uri $caddyUrl -OutFile $caddyExe -UseBasicParsing
}
$modulesText = (Invoke-NativeChecked { & $caddyExe list-modules } "Failed to inspect Caddy modules") -join "`n"
if ($modulesText -notmatch "dns\.providers\.cloudflare") {
    throw "Caddy binary at $caddyExe does not include dns.providers.cloudflare. Re-run with -ForceCaddyDownload."
}
Write-Host "Caddy ready: $caddyExe (dns.providers.cloudflare verified)"

Write-Step "5/8 Staging and building FullMagValid portal in $DataRoot\app"
$appDir = Join-Path $DataRoot "app"
if (-not $SkipBuild) {
    Invoke-NativeChecked {
        & robocopy $SourceTestlabDir $appDir /MIR /XD node_modules .git dist storage .next /XF *.log *.sqlite *.sqlite-wal *.sqlite-shm
    } "robocopy staging failed" -MaxOkExitCode 7 | Out-Null

    Push-Location $appDir
    try {
        $env:PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD = "1"
        $depsHelper = Join-Path $appDir "deploy\windows\hub-deps-cache.mjs"
        $depsRoot = Join-Path $DataRoot "deps"
        $rootFull = [System.IO.Path]::GetFullPath($DataRoot).TrimEnd("\")
        if ($envMap.ContainsKey("FULLMAGVALID_DEPS_ROOT") -and $envMap["FULLMAGVALID_DEPS_ROOT"]) {
            $rawDeps = ([string]$envMap["FULLMAGVALID_DEPS_ROOT"]).Trim()
            if ($rawDeps -notmatch '^[A-Za-z]:\\') {
                throw "FULLMAGVALID_DEPS_ROOT must be an absolute local Windows path (got '$rawDeps')."
            }
            $fullDeps = [System.IO.Path]::GetFullPath($rawDeps)
            $depsPathRoot = [System.IO.Path]::GetPathRoot($fullDeps)
            $depsRoot = $fullDeps.TrimEnd("\")
            if ($depsRoot -ieq $depsPathRoot.TrimEnd("\") -or $depsRoot -match '^[A-Za-z]:$') {
                throw "FULLMAGVALID_DEPS_ROOT cannot be a drive root (got '$rawDeps')."
            }
            if ($depsRoot -ieq $rootFull -or $rootFull.StartsWith("$depsRoot\", [System.StringComparison]::OrdinalIgnoreCase)) {
                throw "FULLMAGVALID_DEPS_ROOT cannot equal or be an ancestor of DataRoot '$rootFull'."
            }
            foreach ($sub in @("app", "app-next", "app-prev", "staging", "data", "bin", "config", "logs", "artifacts", "caddy-data")) {
                $forbidden = Join-Path $rootFull $sub
                if ($depsRoot -ieq $forbidden -or $depsRoot.StartsWith("$forbidden\", [System.StringComparison]::OrdinalIgnoreCase)) {
                    throw "FULLMAGVALID_DEPS_ROOT cannot point inside reserved Hub directory '$forbidden'."
                }
            }
        }
        if (Test-Path -LiteralPath $depsRoot) {
            $depsItem = Get-Item -LiteralPath $depsRoot -Force
            if (($depsItem.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0 -or -not $depsItem.PSIsContainer) {
                throw "FULLMAGVALID_DEPS_ROOT '$depsRoot' must be a real directory, not a symlink or junction."
            }
        } else {
            New-Item -ItemType Directory -Path $depsRoot -Force | Out-Null
        }
        if (-not $depsRoot.StartsWith("$rootFull\", [System.StringComparison]::OrdinalIgnoreCase)) {
            Invoke-NativeChecked {
                & icacls $depsRoot /inheritance:r /grant:r "*S-1-5-18:(OI)(CI)(F)" "*S-1-5-32-544:(OI)(CI)(F)"
            } "Failed to harden NTFS ACL on external deps root $depsRoot" | Out-Null
            Invoke-NativeChecked {
                & icacls $depsRoot /reset /T /C /Q /L
            } "Failed to normalize inherited ACLs under external deps root $depsRoot" | Out-Null
        }
        $linkedFromCache = $false
        if (Test-Path -LiteralPath $depsHelper -PathType Leaf) {
            $hashOut = (Invoke-NativeChecked { & $nodeCmd.Source --no-warnings $depsHelper hash $appDir } "Failed to compute Hub deps lock hash") -join "`n"
            $lockHash = [string](($hashOut | ConvertFrom-Json).lock_hash)
            $checkOut = (Invoke-NativeChecked { & $nodeCmd.Source --no-warnings $depsHelper check $depsRoot $lockHash } "Failed to inspect Hub deps cache") -join "`n"
            $checkInfo = $checkOut | ConvertFrom-Json
            if ([bool]$checkInfo.valid) {
                $cacheDir = [string]$checkInfo.cache_dir
                Invoke-NativeChecked { & $nodeCmd.Source --no-warnings $depsHelper link $appDir $cacheDir $lockHash --allow-any-basename } "Failed to link cached Hub dependencies" | Out-Null
                Write-Host "Reused cached Hub dependencies (lock=$lockHash); skipped npm ci."
                $linkedFromCache = $true
            }
        }
        if (-not $linkedFromCache) {
            $existingAppNm = Join-Path $appDir "node_modules"
            if (Test-Path -LiteralPath $existingAppNm) {
                Invoke-NativeChecked {
                    & $nodeCmd.Source -e "require('node:fs').rmSync(process.argv[1],{recursive:true,force:true,maxRetries:5})" $existingAppNm
                } "Failed to clear stale node_modules before npm ci" | Out-Null
            }
            Invoke-NativeChecked { & $npmCmd.Source ci --no-audit --no-fund } "npm ci failed" | Out-Null
        }
        Invoke-NativeChecked { & $npmCmd.Source run build } "npm run build failed" | Out-Null
    } finally {
        Pop-Location
    }
    $serverEntry = Join-Path $appDir "portal\api\dist\main.js"
    if (-not (Test-Path -LiteralPath $serverEntry)) {
        throw "Built entrypoint missing: $serverEntry"
    }
    # Write build provenance stamp (.hub-build.json) so Hub UI knows exact installed commit & branch.
    $installedSha = $null
    $installedBranch = $null
    $gitCmd = Get-Command git.exe -ErrorAction SilentlyContinue
    if ($gitCmd) {
        try {
            $prevPref = $ErrorActionPreference
            $ErrorActionPreference = "Continue"
            $shaCandidate = (& $gitCmd.Source -c safe.directory=* -C $SourceTestlabDir rev-parse HEAD 2>$null | Out-String).Trim().ToLower()
            $branchCandidate = (& $gitCmd.Source -c safe.directory=* -C $SourceTestlabDir rev-parse --abbrev-ref HEAD 2>$null | Out-String).Trim()
            $ErrorActionPreference = $prevPref
            if ($shaCandidate -match '^[0-9a-f]{40}$') { $installedSha = $shaCandidate }
            if ($branchCandidate -and $branchCandidate -ne "HEAD") { $installedBranch = $branchCandidate }
        } catch { }
    }
    if (-not $installedSha -and $SourceTestlabDir -match '^\\\\wsl(?:\.localhost|\$)\\([^\\]+)\\(.+)$') {
        $wslDistro = $Matches[1]
        $wslPath = "/" + ($Matches[2].Replace("\", "/"))
        $wslCmd = Get-Command wsl.exe -ErrorAction SilentlyContinue
        if ($wslCmd) {
            try {
                $prevPref = $ErrorActionPreference
                $ErrorActionPreference = "Continue"
                $shaCandidate = (& $wslCmd.Source -d $wslDistro -- git -C $wslPath rev-parse HEAD 2>$null | Out-String).Trim().ToLower()
                $branchCandidate = (& $wslCmd.Source -d $wslDistro -- git -C $wslPath rev-parse --abbrev-ref HEAD 2>$null | Out-String).Trim()
                $ErrorActionPreference = $prevPref
                if ($shaCandidate -match '^[0-9a-f]{40}$') { $installedSha = $shaCandidate }
                if ($branchCandidate -and $branchCandidate -ne "HEAD") { $installedBranch = $branchCandidate }
            } catch { }
        }
    }
    $buildStampObj = [ordered]@{
        commit_sha = $installedSha
        branch     = $installedBranch
        source     = "windows_installer"
        built_at   = (Get-Date).ToUniversalTime().ToString("o")
    }
    Write-Utf8NoBom -Path (Join-Path $appDir ".hub-build.json") -Content ($buildStampObj | ConvertTo-Json -Depth 3)
}
$serverEntry = Join-Path $appDir "portal\api\dist\main.js"
if (-not (Test-Path -LiteralPath $serverEntry)) {
    throw "Built entrypoint missing: $serverEntry"
}
Write-Host "Portal built cleanly: $serverEntry"

Write-Step "6/8 Rendering UTF-8 (no BOM) Caddyfile and resilient supervisor scripts"
# Allow campus CIDR + loopback + RFC1918 WSL2 NAT range (external NICs remain restricted strictly to CampusCidrs by Firewall).
$allCaddyCidrs = @($CampusCidrs + @("172.16.0.0/12", "127.0.0.1/8", "::1/128")) | Select-Object -Unique
$caddyStorageDir = (Join-Path $DataRoot "caddy-data").Replace("\", "/")
$template = Get-Content -LiteralPath (Join-Path $PSScriptRoot "Caddyfile.template") -Raw -Encoding UTF8
$caddyfileContent = $template.Replace("{{CADDY_STORAGE_DIR}}", $caddyStorageDir)
$caddyfileContent = $caddyfileContent.Replace("{{DOMAIN}}", $Domain)
$caddyfileContent = $caddyfileContent.Replace("{{HTTPS_PORT}}", [string]$HttpsPort)
$caddyfileContent = $caddyfileContent.Replace("{{INTERNAL_PORT}}", [string]$InternalPort)
$caddyfileContent = $caddyfileContent.Replace("{{ALLOWED_CIDRS}}", ($allCaddyCidrs -join " "))

$caddyfilePath = Join-Path $DataRoot "config\Caddyfile"
Write-Utf8NoBom -Path $caddyfilePath -Content $caddyfileContent

# Validate Caddyfile with CLOUDFLARE_API_TOKEN present in process env
$prevCf = $env:CLOUDFLARE_API_TOKEN
$env:CLOUDFLARE_API_TOKEN = $envMap["CLOUDFLARE_API_TOKEN"]
try {
    Invoke-NativeChecked {
        & $caddyExe validate --config $caddyfilePath --adapter caddyfile
    } "Caddyfile validation failed" | Out-Null
} finally {
    $env:CLOUDFLARE_API_TOKEN = $prevCf
}

$dataRootEsc = Escape-PsSingle $DataRoot
$envPathEsc = Escape-PsSingle $envPath
$appDirEsc = Escape-PsSingle $appDir
$nodeExeEsc = Escape-PsSingle $nodeCmd.Source
$serverEntryEsc = Escape-PsSingle $serverEntry
$caddyExeEsc = Escape-PsSingle $caddyExe
$caddyfileEsc = Escape-PsSingle $caddyfilePath
$serverLogEsc = Escape-PsSingle (Join-Path $DataRoot "logs\server.log")
$serverErrLogEsc = Escape-PsSingle (Join-Path $DataRoot "logs\server.err.log")
$caddyLogEsc = Escape-PsSingle (Join-Path $DataRoot "logs\caddy.log")
$caddyErrLogEsc = Escape-PsSingle (Join-Path $DataRoot "logs\caddy.err.log")

$runServerPs1 = Join-Path $DataRoot "bin\run-server.ps1"
$runServerScript = @"
`$ErrorActionPreference = 'Stop'
`$envPath = '$envPathEsc'
foreach (`$line in Get-Content -LiteralPath `$envPath -Encoding UTF8) {
    `$t = `$line.Trim()
    if (-not `$t -or `$t.StartsWith('#')) { continue }
    `$i = `$t.IndexOf('=')
    if (`$i -le 0) { continue }
    `$k = `$t.Substring(0, `$i).Trim()
    `$v = `$t.Substring(`$i + 1).Trim()
    if (`$v.Length -ge 2 -and ((`$v.StartsWith('"') -and `$v.EndsWith('"')) -or (`$v.StartsWith("'") -and `$v.EndsWith("'")))) {
        `$v = `$v.Substring(1, `$v.Length - 2)
    }
    [System.Environment]::SetEnvironmentVariable(`$k, `$v, 'Process')
}
[System.Environment]::SetEnvironmentVariable('NODE_ENV', 'production', 'Process')
[System.Environment]::SetEnvironmentVariable('FULLMAGVALID_DATA_ROOT', '$dataRootEsc', 'Process')
[System.Environment]::SetEnvironmentVariable('FULLMAGVALID_APP_DIR', '$appDirEsc', 'Process')
[System.Environment]::SetEnvironmentVariable('FULLMAGVALID_WEB_DIST_DIR', '$appDirEsc\portal\web\dist', 'Process')
[System.Environment]::SetEnvironmentVariable('FULLMAGVALID_UPDATER_TASK_NAME', 'FullMagValid-Updater', 'Process')
[System.Environment]::SetEnvironmentVariable('FULLMAGVALID_HUB_UPDATER_ENABLED', '1', 'Process')
foreach (`$lf in @('$serverLogEsc', '$serverErrLogEsc')) {
    if (Test-Path -LiteralPath `$lf) {
        Move-Item -Force -LiteralPath `$lf -Destination "`$lf.prev" -ErrorAction SilentlyContinue
    }
}
`$proc = Start-Process -FilePath '$nodeExeEsc' -ArgumentList @('--no-warnings', '$serverEntryEsc') -WorkingDirectory '$appDirEsc' -RedirectStandardOutput '$serverLogEsc' -RedirectStandardError '$serverErrLogEsc' -NoNewWindow -Wait -PassThru
exit `$proc.ExitCode
"@
Write-Utf8WithBom -Path $runServerPs1 -Content $runServerScript

$runCaddyPs1 = Join-Path $DataRoot "bin\run-caddy.ps1"
$runCaddyScript = @"
`$ErrorActionPreference = 'Stop'
`$envPath = '$envPathEsc'
foreach (`$line in Get-Content -LiteralPath `$envPath -Encoding UTF8) {
    `$t = `$line.Trim()
    if (-not `$t -or `$t.StartsWith('#')) { continue }
    `$i = `$t.IndexOf('=')
    if (`$i -le 0) { continue }
    `$k = `$t.Substring(0, `$i).Trim()
    `$v = `$t.Substring(`$i + 1).Trim()
    if (`$v.Length -ge 2 -and ((`$v.StartsWith('"') -and `$v.EndsWith('"')) -or (`$v.StartsWith("'") -and `$v.EndsWith("'")))) {
        `$v = `$v.Substring(1, `$v.Length - 2)
    }
    if (`$k -eq 'CLOUDFLARE_API_TOKEN') {
        [System.Environment]::SetEnvironmentVariable(`$k, `$v, 'Process')
    }
}
foreach (`$lf in @('$caddyLogEsc', '$caddyErrLogEsc')) {
    if (Test-Path -LiteralPath `$lf) {
        Move-Item -Force -LiteralPath `$lf -Destination "`$lf.prev" -ErrorAction SilentlyContinue
    }
}
`$proc = Start-Process -FilePath '$caddyExeEsc' -ArgumentList @('run', '--config', '$caddyfileEsc', '--adapter', 'caddyfile') -WorkingDirectory '$dataRootEsc' -RedirectStandardOutput '$caddyLogEsc' -RedirectStandardError '$caddyErrLogEsc' -NoNewWindow -Wait -PassThru
exit `$proc.ExitCode
"@
Write-Utf8WithBom -Path $runCaddyPs1 -Content $runCaddyScript

$updateHubPs1 = Join-Path $DataRoot "bin\update-hub.ps1"
Write-Utf8WithBom -Path $updateHubPs1 -Content (Get-Content -LiteralPath $updateHubSrc -Raw -Encoding UTF8)

$resolvedDbPath = if ($envMap.ContainsKey("FULLMAGVALID_DB_PATH") -and $envMap["FULLMAGVALID_DB_PATH"]) {
    $envMap["FULLMAGVALID_DB_PATH"].Trim()
} else {
    Join-Path $DataRoot "data\fullmagvalid.sqlite"
}
$resolvedArtifactsDir = if ($envMap.ContainsKey("FULLMAGVALID_ARTIFACTS_DIR") -and $envMap["FULLMAGVALID_ARTIFACTS_DIR"]) {
    $envMap["FULLMAGVALID_ARTIFACTS_DIR"].Trim()
} else {
    Join-Path $DataRoot "artifacts"
}
$dbPathEsc = Escape-PsSingle $resolvedDbPath
$artifactsDirEsc = Escape-PsSingle $resolvedArtifactsDir
$backupsRootEsc = Escape-PsSingle (Join-Path $DataRoot "data\backups")
$backupScriptEsc = Escape-PsSingle (Join-Path $appDir "deploy\backup-restore.mjs")
$backupLogEsc = Escape-PsSingle (Join-Path $DataRoot "logs\backup.log")

$runBackupPs1 = Join-Path $DataRoot "bin\run-backup.ps1"
$runBackupScript = @"
`$ErrorActionPreference = 'Stop'
`$stamp = (Get-Date).ToUniversalTime().ToString('yyyyMMdd-HHmmss')
`$outDir = Join-Path '$backupsRootEsc' "daily-`$stamp"
`$output = & '$nodeExeEsc' --no-warnings '$backupScriptEsc' backup --db '$dbPathEsc' --artifacts '$artifactsDirEsc' --out `$outDir 2>&1
`$exitCode = `$LASTEXITCODE
Add-Content -LiteralPath '$backupLogEsc' -Value ("[`$(Get-Date -Format o)] exit=`$exitCode out=`$outDir`r`n" + (`$output | Out-String)) -Encoding UTF8
if (`$exitCode -ne 0) {
    exit `$exitCode
}
`$oldSnapshots = @(Get-ChildItem -LiteralPath '$backupsRootEsc' -Directory -Filter 'daily-*' -ErrorAction SilentlyContinue | Sort-Object LastWriteTimeUtc -Descending | Select-Object -Skip 14)
foreach (`$old in `$oldSnapshots) {
    Remove-Item -Recurse -Force -LiteralPath `$old.FullName -ErrorAction SilentlyContinue
}
exit 0
"@
Write-Utf8WithBom -Path $runBackupPs1 -Content $runBackupScript

$refreshWslFirewallPs1 = Join-Path $DataRoot "bin\refresh-wsl-firewall.ps1"
$refreshWslFirewallScript = @"
`$ErrorActionPreference = 'Stop'
`$ruleName = 'FullMagValid-HTTPS-WSL-$HttpsPort'
Get-NetFirewallRule -DisplayName `$ruleName -ErrorAction SilentlyContinue | Remove-NetFirewallRule
`$wslAdapters = @(Get-NetAdapter -ErrorAction SilentlyContinue | Where-Object { `$_.Name -like 'vEthernet (WSL*' })
foreach (`$wslNic in `$wslAdapters) {
    New-NetFirewallRule -DisplayName `$ruleName -Direction Inbound -Action Allow -Protocol TCP -LocalPort $HttpsPort -InterfaceAlias `$wslNic.Name -Profile Any | Out-Null
}
"@
Write-Utf8WithBom -Path $refreshWslFirewallPs1 -Content $refreshWslFirewallScript

# Verify generated supervisor & updater scripts parse cleanly in Windows PowerShell 5.1 before registering tasks.
foreach ($wrapper in @($runServerPs1, $runCaddyPs1, $runBackupPs1, $refreshWslFirewallPs1, $updateHubPs1)) {
    $parseErrs = $null
    $parseToks = $null
    [void][System.Management.Automation.Language.Parser]::ParseFile($wrapper, [ref]$parseToks, [ref]$parseErrs)
    if ($parseErrs -and $parseErrs.Count -gt 0) {
        throw "Generated supervisor script '$wrapper' has syntax errors: $($parseErrs | Out-String)"
    }
}

# Re-apply ACLs so newly created app/bin/config files inherit strict permissions cleanly without traversing junctions.
Invoke-NativeChecked {
    & icacls $DataRoot /reset /T /C /Q /L
} "Failed to normalize inherited ACLs under $DataRoot" -MaxOkExitCode 1 | Out-Null
Invoke-NativeChecked {
    & icacls $DataRoot /inheritance:r /grant:r "*S-1-5-18:(OI)(CI)(F)" "*S-1-5-32-544:(OI)(CI)(F)" "*${currentSid}:(OI)(CI)(F)"
} "Failed to finalize NTFS ACL on $DataRoot" | Out-Null

Write-Step "7/8 Configuring Windows Defender Firewall"
$oldRules = @(
    "FullMagValid-HTTPS-$HttpsPort",
    "FullMagValid-HTTPS-WSL-$HttpsPort",
    "FullMagValid-Block-Internal-$InternalPort"
)
foreach ($ruleName in $oldRules) {
    Get-NetFirewallRule -DisplayName $ruleName -ErrorAction SilentlyContinue | Remove-NetFirewallRule
}

New-NetFirewallRule `
    -DisplayName "FullMagValid-HTTPS-$HttpsPort" `
    -Direction Inbound `
    -Action Allow `
    -Protocol TCP `
    -LocalPort $HttpsPort `
    -RemoteAddress $CampusCidrs `
    -Profile Any | Out-Null

# Allow local WSL2 runners regardless of dynamic WSL vSwitch IP changes across Windows reboots.
$wslAdapters = @(Get-NetAdapter -ErrorAction SilentlyContinue | Where-Object { $_.Name -like "vEthernet (WSL*" })
foreach ($wslNic in $wslAdapters) {
    New-NetFirewallRule `
        -DisplayName "FullMagValid-HTTPS-WSL-$HttpsPort" `
        -Direction Inbound `
        -Action Allow `
        -Protocol TCP `
        -LocalPort $HttpsPort `
        -InterfaceAlias $wslNic.Name `
        -Profile Any | Out-Null
}

New-NetFirewallRule `
    -DisplayName "FullMagValid-Block-Internal-$InternalPort" `
    -Direction Inbound `
    -Action Block `
    -Protocol TCP `
    -LocalPort $InternalPort `
    -Profile Any | Out-Null

Write-Host "Firewall configured: TCP $HttpsPort allowed from [$($CampusCidrs -join ', ')] + local WSL adapter; TCP $InternalPort blocked externally."

Write-Step "8/8 Registering persistent Windows Scheduled Tasks and verifying health"
$taskSettings = New-ScheduledTaskSettingsSet `
    -AllowStartIfOnBatteries `
    -DontStopIfGoingOnBatteries `
    -StartWhenAvailable `
    -RestartCount 999 `
    -RestartInterval (New-TimeSpan -Minutes 1) `
    -ExecutionTimeLimit ([TimeSpan]::Zero) `
    -MultipleInstances IgnoreNew

$serverAction = New-ScheduledTaskAction `
    -Execute "powershell.exe" `
    -Argument "-NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File `"$runServerPs1`""
$caddyAction = New-ScheduledTaskAction `
    -Execute "powershell.exe" `
    -Argument "-NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File `"$runCaddyPs1`""
$updaterAction = New-ScheduledTaskAction `
    -Execute "powershell.exe" `
    -Argument "-NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File `"$updateHubPs1`" -DataRoot `"$DataRoot`""
$backupAction = New-ScheduledTaskAction `
    -Execute "powershell.exe" `
    -Argument "-NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File `"$runBackupPs1`""
$wslFirewallAction = New-ScheduledTaskAction `
    -Execute "powershell.exe" `
    -Argument "-NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File `"$refreshWslFirewallPs1`""
$maintenanceOptions = @{
    AllowStartIfOnBatteries = $true
    DontStopIfGoingOnBatteries = $true
    MultipleInstances = "IgnoreNew"
}
$updaterSettings = New-ScheduledTaskSettingsSet @maintenanceOptions -ExecutionTimeLimit (New-TimeSpan -Minutes 60)
$maintenanceSettings = New-ScheduledTaskSettingsSet @maintenanceOptions -ExecutionTimeLimit (New-TimeSpan -Minutes 30)

$bootTrigger = New-ScheduledTaskTrigger -AtStartup
$dailyBackupTrigger = New-ScheduledTaskTrigger -Daily -At 3:15am
$principal = New-ScheduledTaskPrincipal -UserId "NT AUTHORITY\SYSTEM" -LogonType ServiceAccount -RunLevel Highest

Register-ScheduledTask -TaskName "FullMagValid-Server" -TaskPath "\" -Action $serverAction -Trigger $bootTrigger -Principal $principal -Settings $taskSettings -Force | Out-Null
Register-ScheduledTask -TaskName "FullMagValid-Caddy" -TaskPath "\" -Action $caddyAction -Trigger $bootTrigger -Principal $principal -Settings $taskSettings -Force | Out-Null
Register-ScheduledTask -TaskName "FullMagValid-Updater" -TaskPath "\" -Action $updaterAction -Principal $principal -Settings $updaterSettings -Force | Out-Null
Register-ScheduledTask -TaskName "FullMagValid-Backup" -TaskPath "\" -Action $backupAction -Trigger $dailyBackupTrigger -Principal $principal -Settings $maintenanceSettings -Force | Out-Null
Register-ScheduledTask -TaskName "FullMagValid-WSL-Firewall" -TaskPath "\" -Action $wslFirewallAction -Trigger $bootTrigger -Principal $principal -Settings $maintenanceSettings -Force | Out-Null

Start-ScheduledTask -TaskName "FullMagValid-Server" -TaskPath "\"
Start-ScheduledTask -TaskName "FullMagValid-Caddy" -TaskPath "\"

$localHealthUrl = "http://127.0.0.1:$InternalPort/api/health"
$localOk = $false
for ($i = 0; $i -lt 30; $i++) {
    Start-Sleep -Seconds 1
    try {
        $resp = Invoke-WebRequest -Uri $localHealthUrl -UseBasicParsing -TimeoutSec 3
        if ($resp.StatusCode -eq 200) {
            $localOk = $true
            break
        }
    } catch { }
}
if (-not $localOk) {
    throw "FullMagValid-Server did not become healthy on $localHealthUrl within 30s. Check $DataRoot\logs\server.log."
}
Write-Host "Local API healthy: $localHealthUrl" -ForegroundColor Green

$publicHealthUrl = "https://${Domain}:${HttpsPort}/api/health"
Write-Host "Waiting for Caddy ACME DNS-01 TLS certificate and HTTPS health ($publicHealthUrl)..."
$httpsOk = $false
for ($i = 0; $i -lt 60; $i++) {
    Start-Sleep -Seconds 2
    try {
        $resp = Invoke-WebRequest -Uri $publicHealthUrl -UseBasicParsing -TimeoutSec 5
        if ($resp.StatusCode -eq 200) {
            $httpsOk = $true
            break
        }
    } catch { }
}

if ($httpsOk) {
    Write-Host ""
    Write-Host "FullMagValid Central Hub is LIVE at https://${Domain}:${HttpsPort}" -ForegroundColor Green
    Write-Host "Logs: $DataRoot\logs\server.log and $DataRoot\logs\caddy.log"
} else {
    Write-Warning "Local API is running, but $publicHealthUrl did not respond within 120s (first-time DNS-01 propagation may still be finishing). Check $DataRoot\logs\caddy.log."
}
} finally {
    $installLock.Dispose()
}
