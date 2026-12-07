#Requires -RunAsAdministrator
<#
.SYNOPSIS
  Installs or updates the native Windows FullMagValid Central Hub (Node 24 + Caddy Cloudflare DNS-01).
.DESCRIPTION
  - Verifies Node >= 22.13 (Node 24 LTS recommended) and F:\FullMagValid\fullmagvalid.env
  - Locks NTFS ACL on fullmagvalid.env to SYSTEM, Administrators, and current user (locale-independent SIDs)
  - Downloads official Caddy with github.com/caddy-dns/cloudflare plugin
  - Stages and builds testlab workspaces into F:\FullMagValid\app (without Playwright browser download)
  - Configures Windows Defender Firewall (allows TCP 8443 from campus CIDR + local WSL; blocks external 4180)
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

function Write-Step([string]$Msg) {
    Write-Host ""
    Write-Host "==> $Msg" -ForegroundColor Cyan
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
        if (($v.StartsWith('"') -and $v.EndsWith('"')) -or ($v.StartsWith("'") -and $v.EndsWith("'"))) {
            $v = $v.Substring(1, $v.Length - 2)
        }
        $map[$k] = $v
    }
    return $map
}

function Get-WslLocalCidrs {
    $cidrs = @()
    try {
        $adapters = Get-NetIPAddress -AddressFamily IPv4 -ErrorAction SilentlyContinue |
            Where-Object { $_.InterfaceAlias -like "vEthernet (WSL*" }
        foreach ($a in $adapters) {
            $ipBytes = ([System.Net.IPAddress]::Parse($a.IPAddress)).GetAddressBytes()
            $prefix = [int]$a.PrefixLength
            $mask = [uint32]0
            if ($prefix -gt 0) {
                $mask = ([uint32]::MaxValue) -shl (32 - $prefix)
            }
            $ipInt = ([uint32]$ipBytes[0] -shl 24) -bor ([uint32]$ipBytes[1] -shl 16) -bor ([uint32]$ipBytes[2] -shl 8) -bor [uint32]$ipBytes[3]
            $netInt = $ipInt -band $mask
            $netBytes = @(
                [byte](($netInt -shr 24) -band 0xFF),
                [byte](($netInt -shr 16) -band 0xFF),
                [byte](($netInt -shr 8) -band 0xFF),
                [byte]($netInt -band 0xFF)
            )
            $netIp = ([System.Net.IPAddress]::new($netBytes)).IPAddressToString
            $cidrs += "$netIp/$prefix"
        }
    } catch {
        # Ignore if WSL adapter is not present.
    }
    return $cidrs
}

if (-not $SourceTestlabDir) {
    $SourceTestlabDir = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
}
if (-not (Test-Path (Join-Path $SourceTestlabDir "package.json"))) {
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
$nodeVerRaw = (& $nodeCmd.Source -v).Trim()
if ($nodeVerRaw -notmatch '^v(\d+)\.(\d+)\.') {
    throw "Unexpected node version output: $nodeVerRaw"
}
$nodeMajor = [int]$Matches[1]
$nodeMinor = [int]$Matches[2]
if ($nodeMajor -lt 22 -or ($nodeMajor -eq 22 -and $nodeMinor -lt 13)) {
    throw "Node >= 22.13 (Node 24 recommended) is required for built-in node:sqlite. Found: $nodeVerRaw"
}
Write-Host "Node runtime OK: $nodeVerRaw ($($nodeCmd.Source))"

Write-Step "2/8 Validating directory layout and fullmagvalid.env"
$dirs = @(
    $DataRoot,
    (Join-Path $DataRoot "app"),
    (Join-Path $DataRoot "bin"),
    (Join-Path $DataRoot "config"),
    (Join-Path $DataRoot "data"),
    (Join-Path $DataRoot "artifacts"),
    (Join-Path $DataRoot "caddy-data"),
    (Join-Path $DataRoot "logs")
)
foreach ($d in $dirs) {
    if (-not (Test-Path $d)) {
        New-Item -ItemType Directory -Path $d -Force | Out-Null
    }
}

$envPath = Join-Path $DataRoot "fullmagvalid.env"
if (-not (Test-Path $envPath)) {
    Copy-Item (Join-Path $PSScriptRoot "fullmagvalid.env.example") $envPath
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
if ($envMap["FULLMAGVALID_SESSION_SECRET"].Length -lt 32) {
    throw "FULLMAGVALID_SESSION_SECRET in $envPath must be at least 32 characters."
}

# Lock down ACL on env file using locale-independent well-known SIDs (SYSTEM + Administrators + current user)
& icacls $envPath /inheritance:r /grant:r "*S-1-5-18:(F)" "*S-1-5-32-544:(F)" "$($env:USERDOMAIN)\$($env:USERNAME):(F)" | Out-Null
if ($LASTEXITCODE -ne 0) {
    throw "Failed to harden NTFS ACL on $envPath."
}
Write-Host "Env file verified and NTFS ACL restricted: $envPath"

Write-Step "3/8 Stopping any existing FullMagValid tasks before update"
foreach ($taskName in @("FullMagValid-Caddy", "FullMagValid-Server")) {
    $existing = Get-ScheduledTask -TaskName $taskName -ErrorAction SilentlyContinue
    if ($existing) {
        Stop-ScheduledTask -TaskName $taskName -ErrorAction SilentlyContinue
    }
}
Start-Sleep -Seconds 2

Write-Step "4/8 Installing Caddy with Cloudflare DNS-01 module"
$caddyExe = Join-Path $DataRoot "bin\caddy.exe"
if ($ForceCaddyDownload -or -not (Test-Path $caddyExe)) {
    $caddyUrl = "https://caddyserver.com/api/download?os=windows&arch=amd64&p=github.com%2Fcaddy-dns%2Fcloudflare"
    Write-Host "Downloading Caddy (with caddy-dns/cloudflare) from caddyserver.com..."
    Invoke-WebRequest -Uri $caddyUrl -OutFile $caddyExe -UseBasicParsing
}
$modules = & $caddyExe list-modules 2>&1
if ($LASTEXITCODE -ne 0 -or -not ($modules -match "dns\.providers\.cloudflare")) {
    throw "Caddy binary at $caddyExe does not include dns.providers.cloudflare. Re-run with -ForceCaddyDownload."
}
Write-Host "Caddy ready: $caddyExe (dns.providers.cloudflare verified)"

Write-Step "5/8 Staging and building FullMagValid portal in $DataRoot\app"
$appDir = Join-Path $DataRoot "app"
if (-not $SkipBuild) {
    & robocopy $SourceTestlabDir $appDir /MIR /XD node_modules .git dist storage .next /XF *.log *.sqlite *.sqlite-wal *.sqlite-shm | Out-Null
    if ($LASTEXITCODE -ge 8) {
        throw "robocopy failed with exit code $LASTEXITCODE"
    }
    Push-Location $appDir
    try {
        $env:PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD = "1"
        & $npmCmd.Source ci --no-audit --no-fund
        if ($LASTEXITCODE -ne 0) { throw "npm ci failed with exit code $LASTEXITCODE" }
        & $npmCmd.Source run build
        if ($LASTEXITCODE -ne 0) { throw "npm run build failed with exit code $LASTEXITCODE" }
    } finally {
        Pop-Location
    }
}
$serverEntry = Join-Path $appDir "portal\api\dist\main.js"
if (-not (Test-Path $serverEntry)) {
    throw "Built entrypoint missing: $serverEntry"
}
Write-Host "Portal built cleanly: $serverEntry"

Write-Step "6/8 Rendering Caddyfile and runner wrappers"
$wslCidrs = @(Get-WslLocalCidrs)
$allCaddyCidrs = @($CampusCidrs + $wslCidrs + @("127.0.0.1/8", "::1/128")) | Select-Object -Unique
$caddyStorageDir = (Join-Path $DataRoot "caddy-data").Replace("\", "/")
$template = Get-Content -LiteralPath (Join-Path $PSScriptRoot "Caddyfile.template") -Raw -Encoding UTF8
$caddyfileContent = $template `
    -replace '\{\{CADDY_STORAGE_DIR\}\}', $caddyStorageDir `
    -replace '\{\{DOMAIN\}\}', $Domain `
    -replace '\{\{HTTPS_PORT\}\}', [string]$HttpsPort `
    -replace '\{\{INTERNAL_PORT\}\}', [string]$InternalPort `
    -replace '\{\{ALLOWED_CIDRS\}\}', ($allCaddyCidrs -join " ")

$caddyfilePath = Join-Path $DataRoot "config\Caddyfile"
Set-Content -LiteralPath $caddyfilePath -Value $caddyfileContent -Encoding UTF8

# Validate Caddyfile with CLOUDFLARE_API_TOKEN present in process env
$prevCf = $env:CLOUDFLARE_API_TOKEN
$env:CLOUDFLARE_API_TOKEN = $envMap["CLOUDFLARE_API_TOKEN"]
try {
    & $caddyExe validate --config $caddyfilePath --adapter caddyfile
    if ($LASTEXITCODE -ne 0) { throw "Caddyfile validation failed." }
} finally {
    $env:CLOUDFLARE_API_TOKEN = $prevCf
}

$runServerPs1 = Join-Path $DataRoot "bin\run-server.ps1"
$runServerScript = @"
`$ErrorActionPreference = 'Stop'
`$envPath = '$envPath'
foreach (`$line in Get-Content -LiteralPath `$envPath -Encoding UTF8) {
    `$t = `$line.Trim()
    if (-not `$t -or `$t.StartsWith('#')) { continue }
    `$i = `$t.IndexOf('=')
    if (`$i -le 0) { continue }
    `$k = `$t.Substring(0, `$i).Trim()
    `$v = `$t.Substring(`$i + 1).Trim()
    if ((`$v.StartsWith('"') -and `$v.EndsWith('"')) -or (`$v.StartsWith("'") -and `$v.EndsWith("'"))) {
        `$v = `$v.Substring(1, `$v.Length - 2)
    }
    [System.Environment]::SetEnvironmentVariable(`$k, `$v, 'Process')
}
[System.Environment]::SetEnvironmentVariable('NODE_ENV', 'production', 'Process')
[System.Environment]::SetEnvironmentVariable('FULLMAGVALID_WEB_DIST_DIR', '$appDir\portal\web\dist', 'Process')
`$logFile = '$DataRoot\logs\server.log'
if ((Test-Path `$logFile) -and ((Get-Item `$logFile).Length -gt 20MB)) {
    Move-Item -Force `$logFile "`$logFile.1"
}
Set-Location '$appDir'
& '$($nodeCmd.Source)' '$serverEntry' *>> `$logFile
"@
Set-Content -LiteralPath $runServerPs1 -Value $runServerScript -Encoding UTF8

$runCaddyPs1 = Join-Path $DataRoot "bin\run-caddy.ps1"
$runCaddyScript = @"
`$ErrorActionPreference = 'Stop'
`$envPath = '$envPath'
foreach (`$line in Get-Content -LiteralPath `$envPath -Encoding UTF8) {
    `$t = `$line.Trim()
    if (-not `$t -or `$t.StartsWith('#')) { continue }
    `$i = `$t.IndexOf('=')
    if (`$i -le 0) { continue }
    `$k = `$t.Substring(0, `$i).Trim()
    `$v = `$t.Substring(`$i + 1).Trim()
    if ((`$v.StartsWith('"') -and `$v.EndsWith('"')) -or (`$v.StartsWith("'") -and `$v.EndsWith("'"))) {
        `$v = `$v.Substring(1, `$v.Length - 2)
    }
    if (`$k -eq 'CLOUDFLARE_API_TOKEN') {
        [System.Environment]::SetEnvironmentVariable(`$k, `$v, 'Process')
    }
}
`$logFile = '$DataRoot\logs\caddy.log'
if ((Test-Path `$logFile) -and ((Get-Item `$logFile).Length -gt 20MB)) {
    Move-Item -Force `$logFile "`$logFile.1"
}
& '$caddyExe' run --config '$caddyfilePath' --adapter caddyfile *>> `$logFile
"@
Set-Content -LiteralPath $runCaddyPs1 -Value $runCaddyScript -Encoding UTF8

Write-Step "7/8 Configuring Windows Defender Firewall"
$fwAllowed = @($CampusCidrs + $wslCidrs) | Select-Object -Unique
foreach ($ruleName in @("FullMagValid-HTTPS-$HttpsPort", "FullMagValid-Block-Internal-$InternalPort")) {
    Get-NetFirewallRule -DisplayName $ruleName -ErrorAction SilentlyContinue | Remove-NetFirewallRule
}
New-NetFirewallRule `
    -DisplayName "FullMagValid-HTTPS-$HttpsPort" `
    -Direction Inbound `
    -Action Allow `
    -Protocol TCP `
    -LocalPort $HttpsPort `
    -RemoteAddress $fwAllowed `
    -Profile Any | Out-Null

New-NetFirewallRule `
    -DisplayName "FullMagValid-Block-Internal-$InternalPort" `
    -Direction Inbound `
    -Action Block `
    -Protocol TCP `
    -LocalPort $InternalPort `
    -Profile Any | Out-Null

Write-Host "Firewall configured: TCP $HttpsPort allowed ONLY from [$($fwAllowed -join ', ')]; TCP $InternalPort blocked externally."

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

$bootTrigger = New-ScheduledTaskTrigger -AtStartup
$principal = New-ScheduledTaskPrincipal -UserId "NT AUTHORITY\SYSTEM" -LogonType ServiceAccount -RunLevel Highest

Register-ScheduledTask -TaskName "FullMagValid-Server" -Action $serverAction -Trigger $bootTrigger -Principal $principal -Settings $taskSettings -Force | Out-Null
Register-ScheduledTask -TaskName "FullMagValid-Caddy" -Action $caddyAction -Trigger $bootTrigger -Principal $principal -Settings $taskSettings -Force | Out-Null

Start-ScheduledTask -TaskName "FullMagValid-Server"
Start-ScheduledTask -TaskName "FullMagValid-Caddy"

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
