#Requires -RunAsAdministrator
<#
.SYNOPSIS
  Safe, zero-downtime staging self-updater for the native Windows FullMagValid Central Hub.
.DESCRIPTION
  Registered as an on-demand Windows Scheduled Task ('FullMagValid-Updater') by install-hub.ps1.
  Security & Reliability Contract:
  - Reads repo, target branch (default 'master'), port, and GitHub read token ONLY from ACL-locked
    F:\FullMagValid\fullmagvalid.env (accepts zero arbitrary branches or URLs from HTTP callers).
  - Downloads the exact 40-char commit zipball from GitHub API and extracts ONLY '<root>/testlab/'
    with strict path-traversal validation.
  - Builds in an isolated staging directory (F:\FullMagValid\app-next) while the live Hub keeps serving.
  - Takes an online SQLite backup (VACUUM INTO) before swapping directories.
  - Performs an atomic directory swap (app -> app-prev, app-next -> app), restarts FullMagValid-Server,
    verifies both the loopback API and configured Caddy HTTPS health endpoint,
    and automatically rolls back to app-prev when the new build fails readiness.
#>
[CmdletBinding()]
param(
    [string]$DataRoot = "F:\FullMagValid",
    [switch]$Force
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest
# Disable Windows PowerShell 5.1 console progress bar updates (which slow Invoke-WebRequest by 10-50x).
$ProgressPreference = "SilentlyContinue"

try {
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12 -bor 3072
} catch {
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
}

$DataRoot = $DataRoot.TrimEnd("\")
$envPath = Join-Path $DataRoot "fullmagvalid.env"
$appDir = Join-Path $DataRoot "app"
$appNextDir = Join-Path $DataRoot "app-next"
$appPrevDir = Join-Path $DataRoot "app-prev"
$stagingDir = Join-Path $DataRoot "staging"
$dataDir = Join-Path $DataRoot "data"
$backupsDir = Join-Path $dataDir "backups"
$logsDir = Join-Path $DataRoot "logs"
$logPath = Join-Path $logsDir "updater.log"
$statusPath = Join-Path $dataDir "update-status.json"
$lockPath = Join-Path $dataDir "update.lock"
$buildStampPath = Join-Path $appDir ".hub-build.json"

foreach ($d in @($stagingDir, $dataDir, $backupsDir, $logsDir)) {
    if (-not (Test-Path -LiteralPath $d)) {
        New-Item -ItemType Directory -Path $d -Force | Out-Null
    }
}

$utf8NoBom = New-Object System.Text.UTF8Encoding($false)

function Write-Utf8NoBom([string]$Path, [string]$Content) {
    [System.IO.File]::WriteAllText($Path, $Content, $utf8NoBom)
}

function Write-UpdaterLog([string]$Message) {
    $ts = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")
    $line = "[$ts] $Message"
    Write-Host $line
    [System.IO.File]::AppendAllText($logPath, "$line`r`n", $utf8NoBom)
}

function Read-JsonSafe([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) { return $null }
    try {
        $raw = [System.IO.File]::ReadAllText($Path, [System.Text.Encoding]::UTF8).TrimStart([char]0xFEFF).Trim()
        if (-not $raw) { return $null }
        return ($raw | ConvertFrom-Json)
    } catch {
        return $null
    }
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
    if ($code -gt $MaxOkExitCode) {
        $details = ($output | Out-String).Trim()
        if ($details.Length -gt 2000) {
            $details = $details.Substring($details.Length - 2000)
        }
        throw "$FailureMessage (exit code $code)`n$details"
    }
    return $output
}

function Download-FileStreaming([string]$Url, [hashtable]$Headers, [string]$OutFile, [int]$TimeoutMs = 180000) {
    $maxAttempts = 2
    for ($attempt = 1; $attempt -le $maxAttempts; $attempt++) {
        if (Test-Path -LiteralPath $OutFile) {
            Remove-Item -Force -LiteralPath $OutFile -ErrorAction SilentlyContinue
        }
        try {
            $req = [System.Net.HttpWebRequest]([System.Net.WebRequest]::Create($Url))
            $req.Method = "GET"
            $req.AllowAutoRedirect = $true
            $req.MaximumAutomaticRedirections = 5
            $req.Timeout = $TimeoutMs
            $req.ReadWriteTimeout = 60000
            $req.AutomaticDecompression = [System.Net.DecompressionMethods]::None
            foreach ($k in $Headers.Keys) {
                $val = [string]$Headers[$k]
                if ($k -ieq "Accept") {
                    $req.Accept = $val
                } elseif ($k -ieq "User-Agent") {
                    $req.UserAgent = $val
                } else {
                    $req.Headers.Add($k, $val)
                }
            }
            $resp = $req.GetResponse()
            try {
                $inStream = $resp.GetResponseStream()
                $outStream = [System.IO.File]::Create($OutFile)
                try {
                    $inStream.CopyTo($outStream, 65536)
                } finally {
                    $outStream.Dispose()
                    $inStream.Dispose()
                }
            } finally {
                $resp.Dispose()
            }
            return
        } catch {
            if (Test-Path -LiteralPath $OutFile) {
                Remove-Item -Force -LiteralPath $OutFile -ErrorAction SilentlyContinue
            }
            if ($attempt -ge $maxAttempts) {
                throw
            }
            Write-UpdaterLog "Download attempt $attempt failed ($($_.Exception.Message)); retrying in 3s..."
            Start-Sleep -Seconds 3
        }
    }
}

function Write-Utf8WithBom([string]$Path, [string]$Content) {
    $utf8Bom = New-Object System.Text.UTF8Encoding($true)
    [System.IO.File]::WriteAllText($Path, $Content, $utf8Bom)
}

function Sync-InstalledUpdaterScript([string]$AppDirPath, [string]$RootPath) {
    $candidateSrc = Join-Path $AppDirPath "deploy\windows\update-hub.ps1"
    $installedDst = Join-Path $RootPath "bin\update-hub.ps1"
    if (-not (Test-Path -LiteralPath $candidateSrc)) { return }
    try {
        $nextContent = [System.IO.File]::ReadAllText($candidateSrc, [System.Text.Encoding]::UTF8).TrimStart([char]0xFEFF)
        $currentContent = if (Test-Path -LiteralPath $installedDst) {
            [System.IO.File]::ReadAllText($installedDst, [System.Text.Encoding]::UTF8).TrimStart([char]0xFEFF)
        } else {
            ""
        }
        if ($nextContent -ceq $currentContent) { return }
        $parseErrs = $null
        $parseToks = $null
        [void][System.Management.Automation.Language.Parser]::ParseInput($nextContent, [ref]$parseToks, [ref]$parseErrs)
        if ($parseErrs -and $parseErrs.Count -gt 0) {
            Write-UpdaterLog "WARN: Skipping self-refresh of bin\update-hub.ps1 due to PS parse error."
            return
        }
        $tmpScript = "$installedDst.tmp-$PID"
        Write-Utf8WithBom -Path $tmpScript -Content $nextContent
        Move-Item -Force -LiteralPath $tmpScript -Destination $installedDst
        Write-UpdaterLog "Self-refreshed $installedDst from updated release."
    } catch {
        Write-UpdaterLog "WARN: Could not self-refresh bin\update-hub.ps1: $($_.Exception.Message)"
    }
}

function Resolve-ToolPath([string]$Name, [string[]]$Fallbacks) {
    $cmd = Get-Command $Name -ErrorAction SilentlyContinue
    if ($cmd -and $cmd.Source -and (Test-Path -LiteralPath $cmd.Source)) {
        return $cmd.Source
    }
    foreach ($fb in $Fallbacks) {
        if (Test-Path -LiteralPath $fb) { return $fb }
    }
    throw "Required tool '$Name' not found."
}

function Stop-HubServerProcess([string]$RootPath) {
    $existing = Get-ScheduledTask -TaskName "FullMagValid-Server" -ErrorAction SilentlyContinue
    if ($existing) {
        Stop-ScheduledTask -TaskName "FullMagValid-Server" -ErrorAction SilentlyContinue
    }
    Start-Sleep -Seconds 2
    for ($round = 0; $round -lt 5; $round++) {
        $killedIds = @()
        try {
            $lingering = @(Get-CimInstance Win32_Process -ErrorAction SilentlyContinue | Where-Object {
                $_.ProcessId -ne $PID -and
                $_.CommandLine -and
                $_.CommandLine.IndexOf("update-hub.ps1", [System.StringComparison]::OrdinalIgnoreCase) -lt 0 -and (
                    ($_.Name -eq "node.exe" -and $_.CommandLine.IndexOf($RootPath, [System.StringComparison]::OrdinalIgnoreCase) -ge 0) -or
                    ($_.Name -eq "powershell.exe" -and $_.CommandLine.IndexOf("run-server.ps1", [System.StringComparison]::OrdinalIgnoreCase) -ge 0)
                )
            })
            if ($lingering.Count -eq 0) {
                break
            }
            foreach ($p in $lingering) {
                Stop-Process -Id $p.ProcessId -Force -ErrorAction SilentlyContinue
                $killedIds += [int]$p.ProcessId
            }
        } catch {
            break
        }
        foreach ($procId in $killedIds) {
            try {
                Wait-Process -Id $procId -Timeout 10 -ErrorAction SilentlyContinue
            } catch { }
        }
        Start-Sleep -Seconds 1
    }
}

function Restart-HubCaddy([string]$RootPath) {
    $taskName = "FullMagValid-Caddy"
    $task = Get-ScheduledTask -TaskName $taskName -ErrorAction Stop
    if (-not $task) { throw "Missing scheduled task: $taskName" }
    if ($task.State -eq "Running") {
        Stop-ScheduledTask -TaskName $taskName -ErrorAction Stop
    }
    $wrapper = Join-Path $RootPath "bin\run-caddy.ps1"
    $executable = Join-Path $RootPath "bin\caddy.exe"
    $lingering = @(Get-CimInstance Win32_Process -ErrorAction Stop | Where-Object {
        $_.ProcessId -ne $PID -and $_.CommandLine -and (
            ($_.Name -eq "caddy.exe" -and $_.ExecutablePath -eq $executable) -or
            ($_.Name -eq "powershell.exe" -and $_.CommandLine.IndexOf($wrapper, [StringComparison]::OrdinalIgnoreCase) -ge 0)
        )
    })
    foreach ($process in $lingering) {
        $running = Get-Process -Id $process.ProcessId -ErrorAction SilentlyContinue
        if ($running) {
            Stop-Process -InputObject $running -Force -ErrorAction Stop
            if (-not $running.WaitForExit(10000)) { throw "Caddy did not stop (PID $($process.ProcessId))." }
        }
    }
    Start-ScheduledTask -TaskName $taskName -ErrorAction Stop
}

function Repair-CaddyWorkingDirectory([string]$RootPath, [string]$AppDirPath) {
    $runCaddyPath = Join-Path $RootPath "bin\run-caddy.ps1"
    if (-not (Test-Path -LiteralPath $runCaddyPath)) { return }
    $content = [System.IO.File]::ReadAllText($runCaddyPath, [System.Text.Encoding]::UTF8).TrimStart([char]0xFEFF)
    $escapedAppDir = [regex]::Escape($AppDirPath.Replace("'", "''"))
    $pattern = "-WorkingDirectory\s+'$escapedAppDir'"
    if ($content -notmatch $pattern) { return }
    $safeRoot = $RootPath.Replace("'", "''").Replace('$', '$$')
    $updated = [regex]::Replace($content, $pattern, "-WorkingDirectory '$safeRoot'", [System.Text.RegularExpressions.RegexOptions]::IgnoreCase)
    if ($updated -ceq $content) { return }
    $parseErrs = $null
    $parseToks = $null
    [void][System.Management.Automation.Language.Parser]::ParseInput($updated, [ref]$parseToks, [ref]$parseErrs)
    if ($parseErrs -and $parseErrs.Count -gt 0) { throw "Invalid repaired run-caddy.ps1." }
    $tmpFile = "$runCaddyPath.tmp-$PID"
    try {
        Write-Utf8WithBom -Path $tmpFile -Content $updated
        Move-Item -Force -LiteralPath $tmpFile -Destination $runCaddyPath
    } finally {
        if (Test-Path -LiteralPath $tmpFile) { Remove-Item -Force -LiteralPath $tmpFile -ErrorAction SilentlyContinue }
    }
    Write-UpdaterLog "Repaired bin\run-caddy.ps1 WorkingDirectory; restarting FullMagValid-Caddy to release the app directory lock."
    Restart-HubCaddy -RootPath $RootPath
}

function Invoke-DirectorySwapOpWithRetry(
    [scriptblock]$Operation,
    [string]$Label,
    [string]$RootPath,
    [int]$MaxAttempts = 12,
    [int]$DelaySeconds = 2
) {
    for ($attempt = 1; $attempt -le $MaxAttempts; $attempt++) {
        try {
            & $Operation
            return
        } catch {
            if ($attempt -ge $MaxAttempts) {
                throw
            }
            Write-UpdaterLog "Swap step '$Label' hit transient lock (attempt $attempt/$MaxAttempts): $($_.Exception.Message)"
            if ($attempt -eq 3 -or $attempt -eq 7) {
                Stop-HubServerProcess -RootPath $RootPath
            }
            Start-Sleep -Seconds $DelaySeconds
        }
    }
}

function Remove-TreeSafely([string]$DirPath) {
    if (-not (Test-Path -LiteralPath $DirPath)) { return }
    # In Windows PowerShell 5.1, Remove-Item -Recurse can fail or traverse NTFS junctions.
    # Unlink workspace reparse points directly via .NET before recursive removal.
    $nmScope = Join-Path $DirPath "node_modules\@testlab"
    if (Test-Path -LiteralPath $nmScope) {
        foreach ($entry in @(Get-ChildItem -Force -LiteralPath $nmScope -ErrorAction SilentlyContinue)) {
            if ($entry.Attributes -band [System.IO.FileAttributes]::ReparsePoint) {
                try { [System.IO.Directory]::Delete($entry.FullName, $false) } catch { }
            }
        }
    }
    Remove-Item -Recurse -Force -LiteralPath $DirPath
}

function Repair-WorkspaceJunctions([string]$AppDirPath) {
    # On Windows, npm ci inside app-next creates NTFS directory junctions in node_modules\@testlab\*
    # with absolute targets pointing at app-next\*. Moving app-next -> app leaves those junctions
    # dangling (ERR_MODULE_NOT_FOUND). Relink every workspace junction to its live path under $AppDirPath.
    $rootPkg = Read-JsonSafe (Join-Path $AppDirPath "package.json")
    if (-not $rootPkg -or -not $rootPkg.workspaces) { return }
    $repaired = 0
    foreach ($wsRel in @($rootPkg.workspaces)) {
        $wsPath = [System.IO.Path]::GetFullPath((Join-Path $AppDirPath ([string]$wsRel).Replace("/", "\")))
        $wsPkg = Read-JsonSafe (Join-Path $wsPath "package.json")
        if (-not $wsPkg -or -not $wsPkg.name) { continue }
        $pkgName = ([string]$wsPkg.name).Trim()
        if (-not $pkgName) { continue }
        $linkPath = [System.IO.Path]::GetFullPath((Join-Path $AppDirPath ("node_modules\" + $pkgName.Replace("/", "\"))))
        $linkParent = [System.IO.Path]::GetDirectoryName($linkPath)
        if (-not (Test-Path -LiteralPath $linkParent)) {
            New-Item -ItemType Directory -Path $linkParent -Force | Out-Null
        }
        $existingItem = Get-Item -Force -LiteralPath $linkPath -ErrorAction SilentlyContinue
        if ($existingItem) {
            if ($existingItem.Attributes -band [System.IO.FileAttributes]::ReparsePoint) {
                [System.IO.Directory]::Delete($linkPath, $false)
            } else {
                Remove-Item -Recurse -Force -LiteralPath $linkPath
            }
        }
        New-Item -ItemType Junction -Path $linkPath -Target $wsPath | Out-Null
        if (-not (Test-Path -LiteralPath (Join-Path $linkPath "package.json"))) {
            throw "Workspace junction '$pkgName' failed verification after relinking ($linkPath -> $wsPath)."
        }
        $repaired += 1
    }
    Write-UpdaterLog "Repaired $repaired npm workspace NTFS junctions under $AppDirPath."
}

function Get-HubHttpsHealthUri([string]$RootPath) {
    # install-hub.ps1 renders one explicit HTTPS site into the ACL-protected Caddyfile.
    # Read that resolved address so already-installed Hubs need no new env settings.
    $path = Join-Path $RootPath "config\Caddyfile"
    $content = [System.IO.File]::ReadAllText($path)
    $sites = [regex]::Matches($content, '(?m)^\s*(https://[a-zA-Z0-9.-]+:[0-9]{1,5})[ \t]+\{')
    if ($sites.Count -ne 1) { throw "Expected one configured HTTPS site in $path." }
    return [uri]($sites[0].Groups[1].Value + "/api/health")
}

function Wait-HubHealth([uri]$Uri, [int]$MaxSeconds, [string]$ExpectedSha, $NotBefore, $MatchStartedAt) {
    $timer = [System.Diagnostics.Stopwatch]::StartNew()
    do {
        try {
            $resp = Invoke-WebRequest -Uri $Uri -UseBasicParsing -TimeoutSec 3 -MaximumRedirection 0
            if ($resp.StatusCode -eq 200) {
                $body = ConvertFrom-Json -InputObject $resp.Content -ErrorAction Stop
                if ($body.service -eq "fullmagvalid-portal" -and $body.status -eq "ok" -and
                    (-not $ExpectedSha -or $body.hub_commit_sha -eq $ExpectedSha)) {
                    $startedAt = [DateTimeOffset]$body.started_at
                    if ($startedAt -gt [DateTimeOffset]::MinValue -and
                        ($null -eq $NotBefore -or $startedAt -ge $NotBefore) -and
                        ($null -eq $MatchStartedAt -or $startedAt -eq $MatchStartedAt)) {
                        return $startedAt
                    }
                }
            }
        } catch { }
        Start-Sleep -Seconds 1
    } while ($timer.Elapsed.TotalSeconds -lt $MaxSeconds)
    return $null
}

function Confirm-HubReadiness([string]$RootPath, [int]$InternalPort, [uri]$HttpsUri, [int]$MaxSeconds, [string]$ExpectedSha, $NotBefore) {
    $localUri = "http://127.0.0.1:$InternalPort/api/health"
    $startedAt = Wait-HubHealth -Uri $localUri -MaxSeconds $MaxSeconds -ExpectedSha $ExpectedSha -NotBefore $NotBefore
    if ($null -eq $startedAt) {
        Write-UpdaterLog "ERROR: Hub loopback health did not confirm the expected process on port $InternalPort."
        return $false
    }
    Write-UpdaterLog "Hub loopback health confirmed process started at $startedAt; verifying $HttpsUri."
    $proxyStartedAt = Wait-HubHealth -Uri $HttpsUri -MaxSeconds ([Math]::Min(5, $MaxSeconds)) -ExpectedSha $ExpectedSha -MatchStartedAt $startedAt
    if ($null -eq $proxyStartedAt) {
        try {
            Restart-HubCaddy -RootPath $RootPath
        } catch {
            Write-UpdaterLog "ERROR: Could not restart FullMagValid-Caddy: $($_.Exception.Message)"
            return $false
        }
        $proxyStartedAt = Wait-HubHealth -Uri $HttpsUri -MaxSeconds $MaxSeconds -ExpectedSha $ExpectedSha -MatchStartedAt $startedAt
        if ($null -eq $proxyStartedAt) {
            Write-UpdaterLog "ERROR: Hub HTTPS health did not confirm the same process after restarting Caddy."
            return $false
        }
    }
    Write-UpdaterLog "Hub HTTPS health confirmed the same process: $HttpsUri."
    return $true
}

# Rotate large updater log (>2 MiB) so logs stay bounded across years of operation.
if ((Test-Path -LiteralPath $logPath) -and ((Get-Item -LiteralPath $logPath).Length -gt 2MB)) {
    Move-Item -Force -LiteralPath $logPath -Destination "$logPath.prev" -ErrorAction SilentlyContinue
}

# Acquire exclusive lockfile (stale-cleared if owning PID is no longer alive).
if (Test-Path -LiteralPath $lockPath) {
    $lockObj = Read-JsonSafe $lockPath
    $lockAlive = $false
    if ($lockObj -and $lockObj.pid) {
        try {
            $proc = Get-Process -Id ([int]$lockObj.pid) -ErrorAction SilentlyContinue
            if ($proc) { $lockAlive = $true }
        } catch { }
    }
    if ($lockAlive) {
        Write-UpdaterLog "Another updater process (PID=$($lockObj.pid)) is already active; exiting."
        exit 0
    }
    Remove-Item -Force -LiteralPath $lockPath -ErrorAction SilentlyContinue
}
Write-Utf8NoBom -Path $lockPath -Content (@{ pid = $PID; started_at = (Get-Date).ToUniversalTime().ToString("o") } | ConvertTo-Json -Compress)

$existingStatus = Read-JsonSafe $statusPath
$startedAtIso = if ($existingStatus -and $existingStatus.state -eq "queued" -and $existingStatus.started_at) {
    [string]$existingStatus.started_at
} else {
    (Get-Date).ToUniversalTime().ToString("o")
}
$triggeredBy = if ($existingStatus -and $existingStatus.triggered_by) { [string]$existingStatus.triggered_by } else { "scheduled-task" }
$script:TargetSha = $null
$script:BackupPath = $null
$script:ActiveZipPath = $null
$script:ActiveBackupScript = $null
$script:ServerStoppedForSwap = $false
$script:SwappedPrevDir = $false
$script:InternalPort = 4180
$script:HttpsUri = $null
$script:FailedTargetSha = if ($existingStatus -and $existingStatus.failed_target_sha) { [string]$existingStatus.failed_target_sha } else { $null }

# Clean any orphaned staging archives or temp backup helpers left by previously terminated runs.
foreach ($stalePattern in @("src-*.zip", "sqlite-backup-*.cjs")) {
    Get-ChildItem -LiteralPath $stagingDir -Filter $stalePattern -File -ErrorAction SilentlyContinue | ForEach-Object {
        Remove-Item -Force -LiteralPath $_.FullName -ErrorAction SilentlyContinue
    }
}

function Save-UpdateStatus([string]$State, [string]$ErrorText = $null, [bool]$Finished = $false) {
    $nowIso = (Get-Date).ToUniversalTime().ToString("o")
    $payload = [ordered]@{
        state             = $State
        triggered_by      = $triggeredBy
        started_at        = $startedAtIso
        updated_at        = $nowIso
        finished_at       = if ($Finished) { $nowIso } else { $null }
        target_sha        = $script:TargetSha
        failed_target_sha = $script:FailedTargetSha
        error             = $ErrorText
        backup_path       = $script:BackupPath
    }
    $tmp = "$statusPath.tmp-$PID"
    Write-Utf8NoBom -Path $tmp -Content ($payload | ConvertTo-Json -Depth 4)
    Move-Item -Force -LiteralPath $tmp -Destination $statusPath
}

try {
    Save-UpdateStatus -State "checking"
    Write-UpdaterLog "=== FullMagValid Hub self-update started (triggered_by=$triggeredBy) ==="

    if (-not (Test-Path -LiteralPath $envPath)) {
        throw "Missing configuration file: $envPath"
    }
    $envMap = Parse-EnvFile $envPath
    $repo = if ($envMap.ContainsKey("FULLMAGVALID_GITHUB_REPO") -and $envMap["FULLMAGVALID_GITHUB_REPO"]) {
        $envMap["FULLMAGVALID_GITHUB_REPO"].Trim()
    } else {
        "MateuszZelent/fullmag"
    }
    $branch = if ($envMap.ContainsKey("FULLMAGVALID_HUB_UPDATE_BRANCH") -and $envMap["FULLMAGVALID_HUB_UPDATE_BRANCH"]) {
        $envMap["FULLMAGVALID_HUB_UPDATE_BRANCH"].Trim()
    } else {
        "master"
    }
    if ($branch -notmatch '^[a-zA-Z0-9._/-]+$') {
        throw "Invalid FULLMAGVALID_HUB_UPDATE_BRANCH value: '$branch'"
    }
    $internalPort = if ($envMap.ContainsKey("FULLMAGVALID_PORT") -and $envMap["FULLMAGVALID_PORT"]) {
        [int]$envMap["FULLMAGVALID_PORT"]
    } else {
        4180
    }
    $script:InternalPort = $internalPort
    $script:HttpsUri = Get-HubHttpsHealthUri -RootPath $DataRoot
    $dbPath = if ($envMap.ContainsKey("FULLMAGVALID_DB_PATH") -and $envMap["FULLMAGVALID_DB_PATH"]) {
        $envMap["FULLMAGVALID_DB_PATH"].Trim()
    } else {
        Join-Path $dataDir "fullmagvalid.sqlite"
    }
    $ghToken = $null
    if ($envMap.ContainsKey("FULLMAGVALID_GITHUB_READ_TOKEN") -and $envMap["FULLMAGVALID_GITHUB_READ_TOKEN"]) {
        $ghToken = $envMap["FULLMAGVALID_GITHUB_READ_TOKEN"].Trim()
    } elseif ($envMap.ContainsKey("FULLMAGVALID_GITHUB_ISSUES_TOKEN") -and $envMap["FULLMAGVALID_GITHUB_ISSUES_TOKEN"]) {
        $ghToken = $envMap["FULLMAGVALID_GITHUB_ISSUES_TOKEN"].Trim()
    }

    $nodeExe = Resolve-ToolPath "node.exe" @("C:\Program Files\nodejs\node.exe")
    $npmCmd = Resolve-ToolPath "npm.cmd" @("C:\Program Files\nodejs\npm.cmd")
    $nodeDir = Split-Path -Parent $nodeExe
    if ($env:PATH -notlike "*$nodeDir*") {
        $env:PATH = "$nodeDir;$env:PATH"
    }
    $headers = @{
        "Accept"               = "application/vnd.github+json"
        "User-Agent"           = "FullMagValid-Hub-Updater"
        "X-GitHub-Api-Version" = "2022-11-28"
    }
    if ($ghToken) {
        $headers["Authorization"] = "Bearer $ghToken"
    }

    $commitUrl = "https://api.github.com/repos/$repo/commits/$([Uri]::EscapeDataString($branch))"
    Write-UpdaterLog "Checking remote HEAD: $repo @ $branch"
    $commitInfo = Invoke-RestMethod -Uri $commitUrl -Headers $headers -TimeoutSec 20 -UseBasicParsing
    $targetSha = ([string]$commitInfo.sha).Trim().ToLower()
    if ($targetSha -notmatch '^[0-9a-f]{40}$') {
        throw "GitHub API returned unexpected SHA for ${repo}@${branch}: '$targetSha'"
    }
    $script:TargetSha = $targetSha
    $shortSha = $targetSha.Substring(0, 10)

    $installedStamp = Read-JsonSafe $buildStampPath
    $installedSha = if ($installedStamp -and $installedStamp.commit_sha) {
        ([string]$installedStamp.commit_sha).Trim().ToLower()
    } else {
        $null
    }

    if (-not $Force -and $installedSha -and ($installedSha -eq $targetSha)) {
        Repair-CaddyWorkingDirectory -RootPath $DataRoot -AppDirPath $appDir
        if (-not (Confirm-HubReadiness -RootPath $DataRoot -InternalPort $internalPort -HttpsUri $script:HttpsUri -MaxSeconds 25 -ExpectedSha $targetSha)) {
            throw "Installed build $shortSha matches remote HEAD but Hub loopback/HTTPS readiness failed."
        }
        Write-UpdaterLog "Hub is already running $branch @ $shortSha and both health checks passed."
        $script:FailedTargetSha = $null
        Save-UpdateStatus -State "up_to_date" -Finished $true
        exit 0
    }

    # 1. Download exact immutable commit zipball (streaming HttpWebRequest, zero PS 5.1 progress slowdown)
    Save-UpdateStatus -State "downloading"
    $zipPath = Join-Path $stagingDir "src-$shortSha.zip"
    $script:ActiveZipPath = $zipPath
    $zipUrl = "https://api.github.com/repos/$repo/zipball/$targetSha"
    Write-UpdaterLog "Downloading immutable archive for $shortSha..."
    $dlWatch = [System.Diagnostics.Stopwatch]::StartNew()
    Download-FileStreaming -Url $zipUrl -Headers $headers -OutFile $zipPath -TimeoutMs 180000
    $dlWatch.Stop()
    $zipMb = [Math]::Round(((Get-Item -LiteralPath $zipPath).Length / 1MB), 1)
    Write-UpdaterLog "Downloaded $zipMb MiB archive in $([Math]::Round($dlWatch.Elapsed.TotalSeconds, 1))s."

    # 2. Extract ONLY <topDir>/testlab/** into clean app-next with strict path-traversal checks
    if (Test-Path -LiteralPath $appNextDir) {
        Remove-TreeSafely -DirPath $appNextDir
    }
    New-Item -ItemType Directory -Path $appNextDir -Force | Out-Null
    $appNextFull = [System.IO.Path]::GetFullPath($appNextDir).TrimEnd("\") + "\"

    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $extractedCount = 0
    $archive = [System.IO.Compression.ZipFile]::OpenRead($zipPath)
    try {
        foreach ($entry in $archive.Entries) {
            $norm = $entry.FullName.Replace("\", "/")
            $slash = $norm.IndexOf("/")
            if ($slash -lt 0) { continue }
            $relFromRepo = $norm.Substring($slash + 1)
            if (-not $relFromRepo.StartsWith("testlab/")) { continue }
            $relInsideTestlab = $relFromRepo.Substring("testlab/".Length)
            if (-not $relInsideTestlab -or $relInsideTestlab.EndsWith("/")) { continue }
            $destPath = [System.IO.Path]::GetFullPath((Join-Path $appNextDir ($relInsideTestlab.Replace("/", "\"))))
            if (-not $destPath.StartsWith($appNextFull, [System.StringComparison]::OrdinalIgnoreCase)) {
                throw "Rejected unsafe ZIP entry path: $($entry.FullName)"
            }
            $destParent = [System.IO.Path]::GetDirectoryName($destPath)
            if (-not (Test-Path -LiteralPath $destParent)) {
                New-Item -ItemType Directory -Path $destParent -Force | Out-Null
            }
            [System.IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $destPath, $true)
            $extractedCount += 1
        }
    } finally {
        $archive.Dispose()
    }
    Remove-Item -Force -LiteralPath $zipPath -ErrorAction SilentlyContinue

    if ($extractedCount -lt 10 -or -not (Test-Path -LiteralPath (Join-Path $appNextDir "package.json"))) {
        throw "Extracted archive does not contain a valid testlab workspace (files=$extractedCount)."
    }
    Write-UpdaterLog "Extracted $extractedCount testlab files into $appNextDir."

    # 3. Build completely in app-next while current Hub keeps serving uninterrupted
    Save-UpdateStatus -State "building"
    $npmCacheDir = Join-Path $stagingDir "npm-cache"
    if (-not (Test-Path -LiteralPath $npmCacheDir)) {
        New-Item -ItemType Directory -Path $npmCacheDir -Force | Out-Null
    }
    Write-UpdaterLog "Running npm ci & npm run build in $appNextDir (live Hub stays online)..."
    Push-Location $appNextDir
    try {
        $env:PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD = "1"
        $ciWatch = [System.Diagnostics.Stopwatch]::StartNew()
        Invoke-NativeChecked { & $npmCmd ci --no-audit --no-fund --prefer-offline --cache $npmCacheDir } "npm ci in app-next failed" | Out-Null
        $ciWatch.Stop()
        Write-UpdaterLog "npm ci finished in $([Math]::Round($ciWatch.Elapsed.TotalSeconds, 1))s; starting npm run build..."
        Save-UpdateStatus -State "building"
        $buildWatch = [System.Diagnostics.Stopwatch]::StartNew()
        Invoke-NativeChecked { & $npmCmd run build } "npm run build in app-next failed" | Out-Null
        $buildWatch.Stop()
        Write-UpdaterLog "npm run build finished in $([Math]::Round($buildWatch.Elapsed.TotalSeconds, 1))s."
    } finally {
        Pop-Location
    }

    $nextEntry = Join-Path $appNextDir "portal\api\dist\main.js"
    $nextWebIndex = Join-Path $appNextDir "portal\web\dist\index.html"
    if (-not (Test-Path -LiteralPath $nextEntry) -or -not (Test-Path -LiteralPath $nextWebIndex)) {
        throw "Staged build missing expected outputs ($nextEntry / $nextWebIndex)."
    }

    $buildStamp = [ordered]@{
        commit_sha          = $targetSha
        branch              = $branch
        source              = "github_zipball"
        built_at            = (Get-Date).ToUniversalTime().ToString("o")
        previous_commit_sha = $installedSha
    }
    Write-Utf8NoBom -Path (Join-Path $appNextDir ".hub-build.json") -Content ($buildStamp | ConvertTo-Json -Depth 4)
    Write-UpdaterLog "Staged build succeeded for $shortSha."

    # 4. Create online SQLite backup via Node built-in node:sqlite (VACUUM INTO)
    # Write a clean temporary .cjs helper using a single-quoted here-string to avoid PS 5.1 quote-stripping bugs.
    Save-UpdateStatus -State "backing_up"
    if (Test-Path -LiteralPath $dbPath) {
        $stampTs = (Get-Date).ToUniversalTime().ToString("yyyyMMdd-HHmmss")
        $backupFile = Join-Path $backupsDir "pre-update-$stampTs-$shortSha.sqlite"
        $dbPathFwd = $dbPath.Replace("\", "/")
        $backupFwd = $backupFile.Replace("\", "/")
        $backupScriptPath = Join-Path $stagingDir "sqlite-backup-$PID.cjs"
        $script:ActiveBackupScript = $backupScriptPath
        $backupScriptBody = @'
'use strict';
const { DatabaseSync } = require('node:sqlite');
const [src, dst] = process.argv.slice(2);
if (!src || !dst) {
  console.error('Usage: sqlite-backup.cjs <src> <dst>');
  process.exit(2);
}
const db = new DatabaseSync(src);
try {
  db.exec('PRAGMA busy_timeout = 10000;');
  const escaped = dst.replace(/'/g, "''");
  db.exec("VACUUM INTO '" + escaped + "'");
} finally {
  db.close();
}
'@
        Write-Utf8NoBom -Path $backupScriptPath -Content $backupScriptBody
        Write-UpdaterLog "Creating online SQLite backup: $backupFile"
        Invoke-NativeChecked {
            & $nodeExe --no-warnings $backupScriptPath $dbPathFwd $backupFwd
        } "Online SQLite backup failed" | Out-Null
        Remove-Item -Force -LiteralPath $backupScriptPath -ErrorAction SilentlyContinue
        $script:ActiveBackupScript = $null
        $script:BackupPath = $backupFile

        # Keep only the 5 newest pre-update backups
        $oldBackups = @(Get-ChildItem -LiteralPath $backupsDir -Filter "pre-update-*.sqlite" -ErrorAction SilentlyContinue | Sort-Object LastWriteTimeUtc -Descending | Select-Object -Skip 5)
        foreach ($ob in $oldBackups) {
            Remove-Item -Force -LiteralPath $ob.FullName -ErrorAction SilentlyContinue
        }
    }

    # 5. Atomic swap (app -> app-prev, app-next -> app) + restart FullMagValid-Server
    Save-UpdateStatus -State "swapping"
    Repair-CaddyWorkingDirectory -RootPath $DataRoot -AppDirPath $appDir
    Write-UpdaterLog "Stopping FullMagValid-Server and swapping app directories..."
    $script:ServerStoppedForSwap = $true
    Stop-HubServerProcess -RootPath $DataRoot

    $hasPrev = $false
    if (Test-Path -LiteralPath $appPrevDir) {
        Invoke-DirectorySwapOpWithRetry -Label "remove app-prev" -RootPath $DataRoot -Operation {
            if (Test-Path -LiteralPath $appPrevDir) {
                Remove-TreeSafely -DirPath $appPrevDir
            }
        }
    }
    if (Test-Path -LiteralPath $appDir) {
        Invoke-DirectorySwapOpWithRetry -Label "move app -> app-prev" -RootPath $DataRoot -Operation {
            Move-Item -LiteralPath $appDir -Destination $appPrevDir
        }
        $hasPrev = $true
        $script:SwappedPrevDir = $true
    }
    Invoke-DirectorySwapOpWithRetry -Label "move app-next -> app" -RootPath $DataRoot -Operation {
        Move-Item -LiteralPath $appNextDir -Destination $appDir
    }
    Repair-WorkspaceJunctions -AppDirPath $appDir

    # Re-apply strict inherited NTFS permissions so SYSTEM & Administrators own the swapped tree
    Invoke-NativeChecked {
        & icacls $appDir /reset /T /C /Q
    } "Failed to normalize ACLs on $appDir" -MaxOkExitCode 1 | Out-Null

    $newStart = [DateTimeOffset]::FromUnixTimeMilliseconds([DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds())
    Start-ScheduledTask -TaskName "FullMagValid-Server"
    $script:ServerStoppedForSwap = $false

    # 6. Verify health and auto-rollback if new version fails to start cleanly
    Save-UpdateStatus -State "verifying"
    $healthy = Confirm-HubReadiness -RootPath $DataRoot -InternalPort $internalPort -HttpsUri $script:HttpsUri -MaxSeconds 30 -ExpectedSha $targetSha -NotBefore $newStart

    if ($healthy) {
        Sync-InstalledUpdaterScript -AppDirPath $appDir -RootPath $DataRoot
        Write-UpdaterLog "SUCCESS: FullMagValid Hub updated to $branch @ $shortSha and passed healthcheck."
        $script:FailedTargetSha = $null
        Save-UpdateStatus -State "succeeded" -Finished $true
        exit 0
    }

    # Healthcheck failed -> automatic rollback!
    $errSnippet = ""
    $serverErrLog = Join-Path $logsDir "server.err.log"
    if (Test-Path -LiteralPath $serverErrLog) {
        $errSnippet = (Get-Content -LiteralPath $serverErrLog -Tail 25 -ErrorAction SilentlyContinue) -join "`n"
    }
    Write-UpdaterLog "ERROR: New build ($shortSha) failed loopback/HTTPS readiness! Initiating automatic rollback..."

    if ($hasPrev -and (Test-Path -LiteralPath $appPrevDir)) {
        $script:ServerStoppedForSwap = $true
        Stop-HubServerProcess -RootPath $DataRoot
        $failedDir = Join-Path $stagingDir "app-failed-$shortSha"
        if (Test-Path -LiteralPath $failedDir) { Remove-TreeSafely -DirPath $failedDir }
        if (Test-Path -LiteralPath $appDir) {
            Invoke-DirectorySwapOpWithRetry -Label "move failed app -> staging" -RootPath $DataRoot -Operation {
                Move-Item -LiteralPath $appDir -Destination $failedDir
            }
        }
        Invoke-DirectorySwapOpWithRetry -Label "restore app-prev -> app" -RootPath $DataRoot -Operation {
            Move-Item -LiteralPath $appPrevDir -Destination $appDir
        }
        Repair-WorkspaceJunctions -AppDirPath $appDir
        $rollbackStart = [DateTimeOffset]::FromUnixTimeMilliseconds([DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds())
        Start-ScheduledTask -TaskName "FullMagValid-Server"
        $script:ServerStoppedForSwap = $false
        $restoredOk = Confirm-HubReadiness -RootPath $DataRoot -InternalPort $internalPort -HttpsUri $script:HttpsUri -MaxSeconds 25 -ExpectedSha $installedSha -NotBefore $rollbackStart
        $script:FailedTargetSha = $targetSha
        $rbMsg = if ($restoredOk) {
            "Nowa wersja ($shortSha) nie przeszla kontroli loopback/HTTPS - automatycznie przywrocono poprzednia dzialajaca wersje."
        } else {
            "Nowa wersja ($shortSha) nie przeszla healthchecku i przywrocona wersja rowniez wymaga sprawdzenia logow."
        }
        if ($errSnippet) {
            $rbMsg = "$rbMsg`n$errSnippet"
        }
        Write-UpdaterLog "ROLLBACK COMPLETE (restoredOk=$restoredOk)."
        Save-UpdateStatus -State "rolled_back" -ErrorText $rbMsg -Finished $true
        exit 1
    }

    throw "New build ($shortSha) failed healthcheck and no previous version was available for rollback.`n$errSnippet"
} catch {
    $msg = $_.Exception.Message
    Write-UpdaterLog "FAILED: $msg"
    if ($script:SwappedPrevDir -and (-not (Test-Path -LiteralPath $appDir)) -and (Test-Path -LiteralPath $appPrevDir)) {
        try {
            Write-UpdaterLog "Restoring $appPrevDir -> $appDir after mid-swap failure..."
            Invoke-DirectorySwapOpWithRetry -Label "catch restore app-prev -> app" -RootPath $DataRoot -Operation {
                Move-Item -LiteralPath $appPrevDir -Destination $appDir
            }
            Repair-WorkspaceJunctions -AppDirPath $appDir
        } catch {
            Write-UpdaterLog "ERROR: Could not restore $appPrevDir to ${appDir}: $($_.Exception.Message)"
        }
    }
    if ($script:ServerStoppedForSwap -and (Test-Path -LiteralPath (Join-Path $appDir "portal\api\dist\main.js"))) {
        try {
            Write-UpdaterLog "Restarting FullMagValid-Server after failed update so Hub stays online..."
            $recoveryStart = [DateTimeOffset]::FromUnixTimeMilliseconds([DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds())
            Start-ScheduledTask -TaskName "FullMagValid-Server"
            $recoveredOk = Confirm-HubReadiness -RootPath $DataRoot -InternalPort $script:InternalPort -HttpsUri $script:HttpsUri -MaxSeconds 20 -NotBefore $recoveryStart
            Write-UpdaterLog "Post-failure FullMagValid-Server recovery healthcheck: recoveredOk=$recoveredOk"
        } catch {
            Write-UpdaterLog "ERROR: Could not restart FullMagValid-Server after failure: $($_.Exception.Message)"
        }
    }
    if (Test-Path -LiteralPath $appNextDir) {
        try { Remove-TreeSafely -DirPath $appNextDir } catch { }
    }
    if ($script:TargetSha) {
        $script:FailedTargetSha = $script:TargetSha
    }
    Save-UpdateStatus -State "failed" -ErrorText $msg -Finished $true
    exit 1
} finally {
    if ($script:ActiveZipPath -and (Test-Path -LiteralPath $script:ActiveZipPath)) {
        Remove-Item -Force -LiteralPath $script:ActiveZipPath -ErrorAction SilentlyContinue
    }
    if ($script:ActiveBackupScript -and (Test-Path -LiteralPath $script:ActiveBackupScript)) {
        Remove-Item -Force -LiteralPath $script:ActiveBackupScript -ErrorAction SilentlyContinue
    }
    Remove-Item -Force -LiteralPath $lockPath -ErrorAction SilentlyContinue
}
