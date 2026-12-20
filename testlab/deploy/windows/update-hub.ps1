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
  - Takes and validates an online SQLite backup before swapping directories.
  - Performs an atomic directory swap (app -> app-prev, app-next -> app), restarts FullMagValid-Server,
    checks the same release and process on loopback and HTTPS, and rolls back on failure.
#>
[CmdletBinding()]
param(
    [string]$DataRoot = "F:\FullMagValid",
    [switch]$Force,
    [switch]$AcquireInstallLock
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest
$updateClock = [Diagnostics.Stopwatch]::StartNew()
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
$stagingDir = Join-Path $DataRoot "staging"
$dataDir = Join-Path $DataRoot "data"
$backupsDir = Join-Path $dataDir "backups"
$logsDir = Join-Path $DataRoot "logs"
$logPath = Join-Path $logsDir "updater.log"
$statusPath = Join-Path $dataDir "update-status.json"
$lockPath = Join-Path $dataDir "update.lock"
$buildStampPath = Join-Path $appDir ".hub-build.json"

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

function Invoke-NativeChecked([scriptblock]$Command, [string]$FailureMessage) {
    $prevPref = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        $output = & $Command 2>&1
        $code = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $prevPref
    }
    if ($code -ne 0) {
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

function Test-HubCommandPath([string]$CommandLine, [string]$Path) {
    if ($Path -like "*.ps1") {
        $file = [regex]::Match($CommandLine, '(?i)(?:^|\s)-File\s+("[^"]+"|\S+)')
        return $file.Success -and $file.Groups[1].Value.Trim('"') -eq $Path
    }
    return $CommandLine -match ('^\s*(?:"[^"]+"|\S+)\s+(?:--no-warnings\s+)?"?' + [regex]::Escape($Path) + '"?\s*$')
}

function Assert-HubTask([string]$TaskName, [string]$Wrapper) {
    $task = Get-ScheduledTask -TaskName $TaskName -TaskPath "\"
    if (-not $task -or @($task.Actions).Count -ne 1 -or
        -not (Test-HubCommandPath $task.Actions[0].Arguments $Wrapper)) {
        throw "Task $TaskName does not belong to this Hub installation ($Wrapper)."
    }
}

function Stop-HubServerProcess([string]$RootPath) {
    $wrapper = Join-Path $RootPath "bin\run-server.ps1"
    $entry = Join-Path $RootPath "app\portal\api\dist\main.js"
    Assert-HubTask -TaskName "FullMagValid-Server" -Wrapper $wrapper
    Stop-ScheduledTask -TaskName "FullMagValid-Server" -TaskPath "\" -ErrorAction SilentlyContinue
    Start-Sleep -Seconds 2
    for ($round = 0; $round -lt 5; $round++) {
        $killedIds = @()
        try {
            $lingering = @(Get-CimInstance Win32_Process -ErrorAction SilentlyContinue | Where-Object {
                $_.ProcessId -ne $PID -and
                $_.CommandLine -and
                $_.CommandLine.IndexOf("update-hub.ps1", [System.StringComparison]::OrdinalIgnoreCase) -lt 0 -and (
                    ($_.Name -eq "node.exe" -and (Test-HubCommandPath $_.CommandLine $entry)) -or
                    ($_.Name -eq "powershell.exe" -and (Test-HubCommandPath $_.CommandLine $wrapper))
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
    $wrapper = Join-Path $RootPath "bin\run-caddy.ps1"
    Assert-HubTask -TaskName $taskName -Wrapper $wrapper
    $task = Get-ScheduledTask -TaskName $taskName -TaskPath "\" -ErrorAction Stop
    if (-not $task) { throw "Missing scheduled task: $taskName" }
    if ($task.State -eq "Running") {
        Stop-ScheduledTask -TaskName $taskName -TaskPath "\" -ErrorAction Stop
    }
    $executable = Join-Path $RootPath "bin\caddy.exe"
    $lingering = @(Get-CimInstance Win32_Process -ErrorAction Stop | Where-Object {
        $_.ProcessId -ne $PID -and $_.CommandLine -and (
            ($_.Name -eq "caddy.exe" -and $_.ExecutablePath -eq $executable) -or
            ($_.Name -eq "powershell.exe" -and (Test-HubCommandPath $_.CommandLine $wrapper))
        )
    })
    foreach ($process in $lingering) {
        $running = Get-Process -Id $process.ProcessId -ErrorAction SilentlyContinue
        if ($running) {
            Stop-Process -InputObject $running -Force -ErrorAction Stop
            if (-not $running.WaitForExit(10000)) { throw "Caddy did not stop (PID $($process.ProcessId))." }
        }
    }
    Start-ScheduledTask -TaskName $taskName -TaskPath "\" -ErrorAction Stop
}

function Repair-CaddyWorkingDirectory([string]$RootPath, [string]$AppDirPath, [switch]$PassThru) {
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
    Assert-HubTask -TaskName "FullMagValid-Caddy" -Wrapper $runCaddyPath
    $tmpFile = "$runCaddyPath.tmp-$PID"
    try {
        Write-Utf8WithBom -Path $tmpFile -Content $updated
        Move-Item -Force -LiteralPath $tmpFile -Destination $runCaddyPath
    } finally {
        if (Test-Path -LiteralPath $tmpFile) { Remove-Item -Force -LiteralPath $tmpFile -ErrorAction SilentlyContinue }
    }
    Write-UpdaterLog "Repaired bin\run-caddy.ps1 WorkingDirectory; restarting FullMagValid-Caddy to release the app directory lock."
    Restart-HubCaddy -RootPath $RootPath
    if ($PassThru) { return $true }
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

function Get-HubHttpsHealthUri([string]$RootPath) {
    # install-hub.ps1 renders one explicit HTTPS site into the ACL-protected Caddyfile.
    # Read that resolved address so already-installed Hubs need no new env settings.
    $path = Join-Path $RootPath "config\Caddyfile"
    $content = [System.IO.File]::ReadAllText($path)
    $sites = [regex]::Matches($content, '(?m)^\s*(https://[a-zA-Z0-9.-]+:[0-9]{1,5})[ \t]+\{')
    if ($sites.Count -ne 1) { throw "Expected one configured HTTPS site in $path." }
    return [uri]($sites[0].Groups[1].Value + "/api/health")
}

function Invoke-HubHealthRequest([uri]$Uri, [int]$TimeoutMs) {
    $request = [Net.HttpWebRequest]::Create($Uri)
    $request.Proxy = $null
    $request.KeepAlive = $false
    $request.AllowAutoRedirect = $false
    $request.Timeout = $TimeoutMs
    $request.ReadWriteTimeout = $TimeoutMs
    try {
        $response = $request.GetResponse()
        try {
            if ([int]$response.StatusCode -ne 200) { return $null }
            $reader = [IO.StreamReader]::new($response.GetResponseStream())
            try { return $reader.ReadToEnd() } finally { $reader.Dispose() }
        } finally { $response.Dispose() }
    } catch [Net.WebException] {
        if ($_.Exception.Response) { $_.Exception.Response.Dispose() }
        throw
    }
}

function Wait-HubHealth([uri]$Uri, [int]$MaxSeconds, [string]$ExpectedSha, $NotBefore, $MatchStartedAt) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $deadlineMs = $MaxSeconds * 1000
    $lastFailure = "unavailable"
    do {
        try {
            # Avoid repeatedly abandoning a connection during a slow TLS handshake.
            $timeout = [Math]::Max(1, [Math]::Min(10000, [int]($deadlineMs - $clock.ElapsedMilliseconds)))
            $body = Invoke-HubHealthRequest -Uri $Uri -TimeoutMs $timeout | ConvertFrom-Json -ErrorAction Stop
            # The stamp is read from disk on every request. An old process can see
            # a new stamp, so verify its actual startup time on both endpoints.
            if ($body.service -ceq "fullmagvalid-portal" -and $body.status -ceq "ok" -and
                (-not $ExpectedSha -or $body.hub_commit_sha -eq $ExpectedSha)) {
                $startedAt = [DateTimeOffset]$body.started_at
                if ($startedAt -gt [DateTimeOffset]::MinValue -and
                    ($null -eq $NotBefore -or $startedAt -ge $NotBefore) -and
                    ($null -eq $MatchStartedAt -or $startedAt -eq $MatchStartedAt)) {
                    return $startedAt
                }
            }
            $lastFailure = "unexpected service, status, revision or process start time"
        } catch [Net.WebException] {
            $lastFailure = [string]$_.Exception.Status
        } catch {
            $lastFailure = $_.Exception.GetType().Name
        }
        $remaining = [int]($deadlineMs - $clock.ElapsedMilliseconds)
        if ($remaining -gt 0) { Start-Sleep -Milliseconds ([Math]::Min(400, $remaining)) }
    } while ($clock.ElapsedMilliseconds -lt $deadlineMs)
    Write-UpdaterLog "Hub $($Uri.Scheme) readiness failed after $($clock.ElapsedMilliseconds) ms ($lastFailure)."
    return $null
}

function Confirm-HubReadiness(
    [string]$RootPath, [int]$InternalPort, [uri]$HttpsUri, [int]$MaxSeconds,
    [string]$ExpectedSha, $NotBefore, [switch]$ProbeOnly, [int]$LocalMaxSeconds = $MaxSeconds
) {
    $localUri = "http://127.0.0.1:$InternalPort/api/health"
    $startedAt = Wait-HubHealth -Uri $localUri -MaxSeconds $LocalMaxSeconds -ExpectedSha $ExpectedSha -NotBefore $NotBefore
    if ($null -eq $startedAt) {
        Write-UpdaterLog "ERROR: Hub loopback health did not confirm the expected process on port $InternalPort."
        return $false
    }
    Write-UpdaterLog "Hub loopback health confirmed process started at $startedAt; verifying $HttpsUri."
    $proxyStartedAt = Wait-HubHealth -Uri $HttpsUri -MaxSeconds $MaxSeconds -ExpectedSha $ExpectedSha -MatchStartedAt $startedAt
    if ($null -eq $proxyStartedAt) {
        # The installed release may still be serving traffic. A pre-swap probe
        # must not turn a slow client request into an outage for every client.
        if ($ProbeOnly) {
            Write-UpdaterLog "ERROR: Cannot verify the installed Hub over HTTPS. Leaving Caddy running."
            return $false
        }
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

function Start-HubServer([int]$Port, [string]$ExpectedSha) {
    Assert-HubTask -TaskName "FullMagValid-Server" -Wrapper (Join-Path $DataRoot "bin\run-server.ps1")
    $startedMs = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
    Start-ScheduledTask -TaskName "FullMagValid-Server" -TaskPath "\" | Out-Null
    return Confirm-HubReadiness -RootPath $DataRoot -InternalPort $Port -HttpsUri $script:HttpsUri -LocalMaxSeconds 180 -MaxSeconds 30 -ExpectedSha $ExpectedSha -NotBefore ([DateTimeOffset]::FromUnixTimeMilliseconds($startedMs))
}

function Remove-HubTree([string]$Path, [switch]$BestEffort) {
    # PowerShell 5.1 can recurse through old npm junctions pointing to the live app.
    try {
        Invoke-NativeChecked {
            & $nodeExe -e "require('node:fs').rmSync(process.argv[1], {recursive:true,force:true,maxRetries:5})" $Path
        } "Failed to clean $Path" | Out-Null
    } catch {
        if (-not $BestEffort) { throw }
        # The next attempt requires a clean app-next before extraction.
        Write-UpdaterLog "WARN: Staging cleanup deferred: $($_.Exception.Message.Split([char]10)[0])"
    }
}

function Restore-PreviousHub([string]$RootPath, [int]$Port, [string]$FailedSha) {
    $live = Join-Path $RootPath "app"
    $previous = Join-Path $RootPath "app-prev"
    if (-not (Test-Path -LiteralPath (Join-Path $previous "portal\api\dist\main.js"))) {
        throw "No previous Hub release available under $RootPath."
    }
    $stamp = Read-JsonSafe (Join-Path $previous ".hub-build.json")
    $expected = if ($stamp) { $stamp.commit_sha } else { $null }
    if ($FailedSha) {
        Stop-HubServerProcess -RootPath $RootPath
        $failed = Join-Path $RootPath ("staging\app-failed-" + $FailedSha.Substring(0, 10))
        if (Test-Path -LiteralPath $failed) { $failed += "-" + [guid]::NewGuid() }
        Invoke-DirectorySwapOpWithRetry -Label "move failed app -> staging" -RootPath $RootPath -Operation {
            Move-Item -LiteralPath $live -Destination $failed
        }
    }
    Invoke-DirectorySwapOpWithRetry -Label "restore app-prev -> app" -RootPath $RootPath -Operation {
        Move-Item -LiteralPath $previous -Destination $live
    }
    if (-not (Start-HubServer -Port $Port -ExpectedSha $expected)) {
        throw "The restored app-prev failed its healthcheck. Inspect server.err.log."
    }
    $script:RollbackVerified = [bool]$FailedSha
}

function Restore-InterruptedHub([string]$RootPath, [int]$Port, [string]$InterruptedTarget, [string]$BackupFile = "", [string]$DbPath = "") {
    $live = Join-Path $RootPath "app"
    if (-not (Test-Path -LiteralPath $live)) {
        Write-UpdaterLog "Recovering app-prev after an interrupted directory swap."
        Stop-HubServerProcess -RootPath $RootPath
        if ($BackupFile) {
            Restore-PreUpdateSqliteDatabase -BackupPath $BackupFile -DbPath $DbPath
        }
        Restore-PreviousHub -RootPath $RootPath -Port $Port
        return
    }
    if ($InterruptedTarget -notmatch '^[a-f0-9]{40}$') { return }
    $stamp = Read-JsonSafe (Join-Path $live ".hub-build.json")
    $expected = if ($stamp) { $stamp.commit_sha } else { $null }
    if (Confirm-HubReadiness -RootPath $RootPath -InternalPort $Port -HttpsUri $script:HttpsUri -ExpectedSha $expected -MaxSeconds 5) { return }
    if ($expected -eq $InterruptedTarget -and (Test-Path -LiteralPath (Join-Path $RootPath "app-prev"))) {
        $script:TargetSha = $InterruptedTarget
        Stop-HubServerProcess -RootPath $RootPath
        if ($BackupFile) {
            Restore-PreUpdateSqliteDatabase -BackupPath $BackupFile -DbPath $DbPath
        }
        Restore-PreviousHub -RootPath $RootPath -Port $Port -FailedSha $InterruptedTarget
        throw "Recovered the previous Hub after an interrupted swap."
    }
    # The task stopped before the first move, or after the previous tree was restored.
    Stop-HubServerProcess -RootPath $RootPath
    if (-not (Start-HubServer -Port $Port -ExpectedSha $expected)) {
        throw "Cannot restart the installed Hub after an interrupted swap."
    }
}

function Set-HubUpdateTarget($Status, [string]$RemoteSha) {
    $observed = $RemoteSha.Trim().ToLowerInvariant()
    if ($observed -notmatch '^[0-9a-f]{40}$') {
        throw "GitHub API returned an invalid commit SHA."
    }
    # Never deploy a different commit than the one the controller compared.
    # A manual trigger still uses the HEAD obtained directly from GitHub.
    if ($Status -and $Status.state -eq "queued" -and $Status.triggered_by -eq "auto-updater" -and
        $Status.target_sha -ne $observed) {
        throw "Remote HEAD changed after queuing the Hub update. Waiting for the next sync."
    }
    # Only an accepted target may be recorded as attempted by the error handler.
    $script:TargetSha = $observed
}

function Confirm-StagedHub([string]$Path) {
    $nextEntry = Join-Path $Path "portal\api\dist\main.js"
    $nextWebIndex = Join-Path $Path "portal\web\dist\index.html"
    if (-not (Test-Path -LiteralPath $nextEntry) -or -not (Test-Path -LiteralPath $nextWebIndex)) {
        throw "Staged build missing expected outputs ($nextEntry / $nextWebIndex)."
    }

    $scope = Join-Path $Path "node_modules\@testlab"
    if (-not (Test-Path -LiteralPath (Join-Path $scope "orchestration\dist\index.js")) -or
        @(Get-ChildItem -LiteralPath $scope -Force | Where-Object { $_.Attributes -band [IO.FileAttributes]::ReparsePoint }).Count) {
        throw "Staged Hub contains missing or non-portable npm workspace packages."
    }
}

function Invoke-HubPackageBuild([string]$Path) {
    # Only a compiler or packaging failure rejects this source tree. Downloads,
    # npm ci, NTFS permissions and the rollback reserve can recover independently.
    $script:BuildRejected = $false
    try {
        Invoke-NativeChecked { & $npmCmd run build } "npm run build in app-next failed" | Out-Null
        Confirm-StagedHub -Path $Path
    } catch {
        $script:BuildRejected = $true
        throw
    }
}

function Reset-HubStagingPermissions([string]$Path) {
    # Normalize ACLs in staging while the current Hub is still serving.
    Invoke-NativeChecked {
        & icacls $Path /reset /T /C /Q /L
    } "Failed to normalize ACLs on $Path" | Out-Null
}

function Resolve-HubDepsRoot([string]$RootPath, [hashtable]$EnvMap) {
    $defaultDeps = Join-Path $RootPath "deps"
    $raw = ""
    if ($EnvMap -and $EnvMap.ContainsKey("FULLMAGVALID_DEPS_ROOT") -and $EnvMap["FULLMAGVALID_DEPS_ROOT"]) {
        $raw = ([string]$EnvMap["FULLMAGVALID_DEPS_ROOT"]).Trim()
    }
    if (-not $raw) { return $defaultDeps }
    if ($raw -notmatch '^[A-Za-z]:\\') {
        throw "FULLMAGVALID_DEPS_ROOT must be an absolute local Windows path (got '$raw')."
    }
    $full = [System.IO.Path]::GetFullPath($raw)
    $pathRoot = [System.IO.Path]::GetPathRoot($full)
    $resolved = $full.TrimEnd("\")
    if ($resolved -ieq $pathRoot.TrimEnd("\") -or $resolved -match '^[A-Za-z]:$') {
        throw "FULLMAGVALID_DEPS_ROOT cannot be a drive root (got '$raw')."
    }
    $rootFull = [System.IO.Path]::GetFullPath($RootPath).TrimEnd("\")
    if ($resolved -ieq $rootFull) {
        throw "FULLMAGVALID_DEPS_ROOT cannot equal DataRoot '$rootFull'."
    }
    if ($rootFull.StartsWith("$resolved\", [System.StringComparison]::OrdinalIgnoreCase)) {
        throw "FULLMAGVALID_DEPS_ROOT cannot be an ancestor directory of DataRoot '$rootFull'."
    }
    $reserved = @("app", "app-next", "app-prev", "staging", "data", "bin", "config", "logs", "artifacts", "caddy-data")
    foreach ($sub in $reserved) {
        $forbidden = Join-Path $rootFull $sub
        if ($resolved -ieq $forbidden -or $resolved.StartsWith("$forbidden\", [System.StringComparison]::OrdinalIgnoreCase)) {
            throw "FULLMAGVALID_DEPS_ROOT cannot point inside reserved Hub directory '$forbidden'."
        }
    }
    return $resolved
}

function Test-DirectoryHasStrictHubAcl([string]$Path, [string[]]$AllowedSids = @("S-1-5-18", "S-1-5-32-544")) {
    try {
        $acl = Get-Acl -LiteralPath $Path
        if (-not $acl.AreAccessRulesProtected) { return $false }
        $allowRules = @($acl.Access | Where-Object { $_.AccessControlType -eq [System.Security.AccessControl.AccessControlType]::Allow })
        if ($allowRules.Count -eq 0) { return $false }
        foreach ($rule in $allowRules) {
            $sid = $rule.IdentityReference.Translate([System.Security.Principal.SecurityIdentifier]).Value
            if ($AllowedSids -notcontains $sid) { return $false }
        }
        return $true
    } catch {
        return $false
    }
}

function Ensure-SecureHubDepsRoot([string]$DepsRoot, [string]$RootPath) {
    if (Test-Path -LiteralPath $DepsRoot) {
        $item = Get-Item -LiteralPath $DepsRoot -Force
        if (($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {
            throw "FULLMAGVALID_DEPS_ROOT '$DepsRoot' must be a real directory, not a symlink or junction."
        }
        if (-not $item.PSIsContainer) {
            throw "FULLMAGVALID_DEPS_ROOT '$DepsRoot' exists and is not a directory."
        }
    } else {
        New-Item -ItemType Directory -Path $DepsRoot -Force | Out-Null
    }
    $rootFull = [System.IO.Path]::GetFullPath($RootPath).TrimEnd("\")
    $depsFull = [System.IO.Path]::GetFullPath($DepsRoot).TrimEnd("\")
    if (-not $depsFull.StartsWith("$rootFull\", [System.StringComparison]::OrdinalIgnoreCase)) {
        if (-not (Test-DirectoryHasStrictHubAcl -Path $DepsRoot)) {
            Invoke-NativeChecked {
                & icacls $DepsRoot /inheritance:r /grant:r "*S-1-5-18:(OI)(CI)(F)" "*S-1-5-32-544:(OI)(CI)(F)"
            } "Failed to harden NTFS ACL on external deps root $DepsRoot" | Out-Null
            Invoke-NativeChecked {
                & icacls $DepsRoot /reset /T /C /Q /L
            } "Failed to normalize inherited ACLs under external deps root $DepsRoot" | Out-Null
            if (-not (Test-DirectoryHasStrictHubAcl -Path $DepsRoot)) {
                throw "External FULLMAGVALID_DEPS_ROOT '$DepsRoot' failed strict NTFS ACL verification."
            }
        }
    }
}

function Invoke-HubNodeJson([string[]]$Arguments, [string]$FailureMessage) {
    $quotedArgs = @(foreach ($arg in $Arguments) {
        $escaped = [string]$arg
        if ($escaped.Length -eq 0 -or $escaped -match '[\s"]') {
            $escaped = $escaped -replace '(\\*)"', '$1$1\"'
            $escaped = $escaped -replace '(\\+)$', '$1$1'
            '"' + $escaped + '"'
        } else {
            $escaped
        }
    })
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $nodeExe
    $psi.Arguments = $quotedArgs -join " "
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = [System.Text.Encoding]::UTF8
    $psi.StandardErrorEncoding = [System.Text.Encoding]::UTF8

    $proc = New-Object System.Diagnostics.Process
    $proc.StartInfo = $psi
    try {
        [void]$proc.Start()
        $stderrTask = $proc.StandardError.ReadToEndAsync()
        $stdoutText = $proc.StandardOutput.ReadToEnd()
        $proc.WaitForExit()
        $stderrText = $stderrTask.GetAwaiter().GetResult()
        $code = $proc.ExitCode
    } finally {
        $proc.Dispose()
    }
    if ($code -ne 0) {
        $details = ($stderrText + "`n" + $stdoutText).Trim()
        if ($details.Length -gt 2000) { $details = $details.Substring($details.Length - 2000) }
        throw "$FailureMessage (exit code $code)`n$details"
    }
    $trimmed = $stdoutText.Trim()
    if (-not $trimmed) {
        throw "$FailureMessage (empty JSON output from node helper)"
    }
    return ($trimmed | ConvertFrom-Json)
}

function Ensure-HubDependencies(
    [string]$StageDir,
    [string]$AppPrevDir,
    [string]$DepsRoot,
    [string]$NpmCacheDir,
    [string]$RootPath
) {
    $depsHelper = Join-Path $StageDir "deploy\windows\hub-deps-cache.mjs"
    if (-not (Test-Path -LiteralPath $depsHelper -PathType Leaf)) {
        Write-UpdaterLog "Legacy release without hub-deps-cache.mjs; running full npm ci in $StageDir..."
        Push-Location $StageDir
        try {
            $ciWatch = [System.Diagnostics.Stopwatch]::StartNew()
            Invoke-NativeChecked { & $npmCmd ci --no-audit --no-fund --prefer-offline --cache $NpmCacheDir } "npm ci in app-next failed" | Out-Null
            $ciWatch.Stop()
            Write-UpdaterLog "npm ci finished in $([Math]::Round($ciWatch.Elapsed.TotalSeconds, 1))s."
        } finally {
            Pop-Location
        }
        return $null
    }

    Ensure-SecureHubDepsRoot -DepsRoot $DepsRoot -RootPath $RootPath

    $hashInfo = Invoke-HubNodeJson -Arguments @("--no-warnings", $depsHelper, "hash", $StageDir) -FailureMessage "Failed to compute Hub deps lock hash"
    $lockHash = [string]$hashInfo.lock_hash
    $checkInfo = Invoke-HubNodeJson -Arguments @("--no-warnings", $depsHelper, "check", $DepsRoot, $lockHash) -FailureMessage "Failed to inspect Hub deps cache"
    $cacheDir = [string]$checkInfo.cache_dir

    $depsWatch = [System.Diagnostics.Stopwatch]::StartNew()
    if ([bool]$checkInfo.valid) {
        $linkInfo = Invoke-HubNodeJson -Arguments @("--no-warnings", $depsHelper, "link", $StageDir, $cacheDir, $lockHash) -FailureMessage "Failed to link cached Hub dependencies"
        $depsWatch.Stop()
        Write-UpdaterLog "Deps cache HIT (lock=$lockHash): linked $($linkInfo.linkedDirs) dirs + $($linkInfo.workspaceLinks) workspaces in $([Math]::Round($depsWatch.Elapsed.TotalSeconds, 2))s (skipped npm ci)."
        return $lockHash
    }

    # Try instant O(1) bootstrap from stopped app-prev when its lockfile hash matches identically.
    if ($AppPrevDir -and (Test-Path -LiteralPath $AppPrevDir)) {
        try {
            $seedInfo = Invoke-HubNodeJson -Arguments @("--no-warnings", $depsHelper, "seed-from-prev", $AppPrevDir, $DepsRoot, $lockHash) -FailureMessage "Failed to bootstrap deps cache from app-prev"
            if ([bool]$seedInfo.seeded) {
                $cacheDir = [string]$seedInfo.cacheDir
                $rootFull = [System.IO.Path]::GetFullPath($RootPath).TrimEnd("\")
                $depsFull = [System.IO.Path]::GetFullPath($DepsRoot).TrimEnd("\")
                if (-not $depsFull.StartsWith("$rootFull\", [System.StringComparison]::OrdinalIgnoreCase)) {
                    Reset-HubStagingPermissions -Path $cacheDir
                }
                $linkInfo = Invoke-HubNodeJson -Arguments @("--no-warnings", $depsHelper, "link", $StageDir, $cacheDir, $lockHash) -FailureMessage "Failed to link bootstrapped Hub dependencies"
                $depsWatch.Stop()
                Write-UpdaterLog "Deps cache BOOTSTRAPPED from app-prev (lock=$lockHash): linked $($linkInfo.linkedDirs) dirs in $([Math]::Round($depsWatch.Elapsed.TotalSeconds, 2))s (skipped npm ci)."
                return $lockHash
            } elseif ($seedInfo.PSObject.Properties["reason"]) {
                Write-UpdaterLog "Deps cache bootstrap from app-prev skipped (reason=$($seedInfo.reason))."
            }
        } catch {
            Write-UpdaterLog "WARN: Skipping app-prev deps cache bootstrap ($($_.Exception.Message)); falling back to cold npm ci."
        }
    }

    # Cold cache miss (lockfile or Node major changed): populate immutable deps/<lockHash> ONCE.
    Write-UpdaterLog "Deps cache MISS (lock=$lockHash); populating $DepsRoot\$lockHash via npm ci (live Hub stays online)..."
    $tmpDepsDir = Join-Path $DepsRoot "$lockHash.tmp-$PID"
    try {
        [void](Invoke-HubNodeJson -Arguments @("--no-warnings", $depsHelper, "stage-manifests", $StageDir, $tmpDepsDir) -FailureMessage "Failed to stage manifests for deps cache")
        Push-Location $tmpDepsDir
        try {
            $ciWatch = [System.Diagnostics.Stopwatch]::StartNew()
            Invoke-NativeChecked { & $npmCmd ci --no-audit --no-fund --prefer-offline --cache $NpmCacheDir } "npm ci in deps cache failed" | Out-Null
            $ciWatch.Stop()
            Write-UpdaterLog "Cold deps npm ci (lock=$lockHash) finished in $([Math]::Round($ciWatch.Elapsed.TotalSeconds, 1))s."
        } finally {
            Pop-Location
        }
        Reset-HubStagingPermissions -Path $tmpDepsDir
        $finInfo = Invoke-HubNodeJson -Arguments @("--no-warnings", $depsHelper, "finalize", $tmpDepsDir, $DepsRoot, $lockHash) -FailureMessage "Failed to finalize Hub deps cache entry"
        $cacheDir = [string]$finInfo.cacheDir
        $linkInfo = Invoke-HubNodeJson -Arguments @("--no-warnings", $depsHelper, "link", $StageDir, $cacheDir, $lockHash) -FailureMessage "Failed to link newly built Hub dependencies"
        $depsWatch.Stop()
        Write-UpdaterLog "Deps cache READY (lock=$lockHash): linked $($linkInfo.linkedDirs) dirs in $([Math]::Round($depsWatch.Elapsed.TotalSeconds, 1))s total."
        return $lockHash
    } catch {
        if (Test-Path -LiteralPath $tmpDepsDir) {
            Remove-HubTree -Path $tmpDepsDir -BestEffort
        }
        throw
    }
}

function Invoke-HubDepsAndStagingPrune([string]$RootPath, [string]$AppDirPath, [string]$DepsRoot, [string]$ActiveLockHash) {
    $depsHelper = Join-Path $AppDirPath "deploy\windows\hub-deps-cache.mjs"
    if (-not (Test-Path -LiteralPath $depsHelper -PathType Leaf)) { return }
    try {
        $pruneArgs = @("--no-warnings", $depsHelper, "prune", $RootPath, $DepsRoot)
        if ($ActiveLockHash) { $pruneArgs += $ActiveLockHash }
        $info = Invoke-HubNodeJson -Arguments $pruneArgs -FailureMessage "Failed to prune Hub deps cache"
        $removedTotal = @($info.removedDeps).Count + @($info.removedTmp).Count + @($info.removedFailed).Count
        if ($removedTotal -gt 0) {
            Write-UpdaterLog "Pruned stale Hub cache/staging: deps=$(@($info.removedDeps).Count), tmp=$(@($info.removedTmp).Count), failed=$(@($info.removedFailed).Count) (kept deps: $(@($info.keptDeps) -join ', '))."
        }
    } catch {
        Write-UpdaterLog "WARN: Post-update deps/staging prune skipped: $($_.Exception.Message)"
    }
}

function New-HubBackup([string]$Source, [string]$Destination, [string]$Staging) {
    $backupScriptPath = Join-Path $Staging "sqlite-backup-$PID.cjs"
    $backupScriptBody = @'
'use strict';
const { existsSync, linkSync, mkdtempSync, rmSync } = require('node:fs');
const { join } = require('node:path');
const { DatabaseSync, backup } = require('node:sqlite');

async function createBackup(src, dst) {
  if (!src || !dst || existsSync(dst)) throw new Error('Expected a source and an unused backup path');
  const temp = mkdtempSync(dst + '.partial-');
  const file = join(temp, 'snapshot.db');
  try {
    const start = performance.now();
    const db = new DatabaseSync(src, { readOnly: true, timeout: 10000 });
    try {
      // Pin the WAL read snapshot. Copy pages in one step so writes from the
      // running Hub cannot repeatedly restart an incremental backup.
      db.exec('BEGIN');
      const { page_count: pages } = db.prepare('PRAGMA page_count').get();
      if (!pages) throw new Error('Empty Hub database');
      const copied = await backup(db, file, { rate: Math.min(pages, 0x7fffffff) });
      if (copied !== pages) throw new Error('Incomplete Hub backup');
    } finally {
      db.close();
    }

    const copiedAt = performance.now();
    const snapshot = new DatabaseSync(file);
    try {
      const mode = snapshot.prepare('PRAGMA journal_mode=DELETE').get();
      if (mode.journal_mode !== 'delete') throw new Error('SQLite snapshot still needs a journal');
      // Only map the offline file after changing its journal mode. The live WAL
      // source retains its normal pager. Unsupported VFSes keep ordinary reads.
      const limit = snapshot.prepare('PRAGMA mmap_size=1073741824').get()?.mmap_size ?? 0;
      if (snapshot.prepare('PRAGMA quick_check(1)').get().quick_check !== 'ok') {
        throw new Error('SQLite snapshot validation failed');
      }
      console.log('SQLite copy=' + Math.round(copiedAt - start) + ' ms, quick_check=' +
        Math.round(performance.now() - copiedAt) + ' ms, mmap_size=' + limit + ' B');
    } finally {
      snapshot.close();
    }
    // Publish only the validated file on the same NTFS volume, without overwriting
    // an existing backup. An interrupted write never appears as a final .sqlite.
    linkSync(file, dst);
  } finally {
    rmSync(temp, { recursive: true, force: true, maxRetries: 3 });
  }
}

createBackup(...process.argv.slice(2)).catch((error) => {
  console.error(error.message);
  process.exitCode = 1;
});
'@
    try {
        Write-Utf8NoBom -Path $backupScriptPath -Content $backupScriptBody
        Write-UpdaterLog "Creating online SQLite backup: $Destination"
        Invoke-NativeChecked {
            & $nodeExe --no-warnings $backupScriptPath $Source $Destination
        } "Online SQLite backup failed" | ForEach-Object { Write-UpdaterLog "$_" }
        if (-not (Test-Path -LiteralPath $Destination -PathType Leaf) -or
            (Get-Item -LiteralPath $Destination).Length -eq 0) {
            throw "Online SQLite backup did not publish a non-empty snapshot."
        }
    } finally {
        Remove-Item -Force -LiteralPath $backupScriptPath -ErrorAction SilentlyContinue
    }
}

function Restore-PreUpdateSqliteDatabase([string]$BackupPath, [string]$DbPath) {
    if (-not $BackupPath -or -not (Test-Path -LiteralPath $BackupPath -PathType Leaf) -or
        (Get-Item -LiteralPath $BackupPath).Length -eq 0) {
        throw "Cannot restore SQLite database: pre-update backup '$BackupPath' is missing or empty."
    }
    if (-not $DbPath) {
        throw "Cannot restore SQLite database: DbPath is required."
    }

    $verifyRestoreScript = @'
'use strict';
const { DatabaseSync } = require('node:sqlite');
const file = process.argv[1];
const staged = process.argv[2] === 'staged';
if (staged) {
  const { lstatSync, accessSync, constants } = require('node:fs');
  const copy = lstatSync(file);
  if (!/\.rollback-tmp-\d+$/.test(file) || !copy.isFile() || copy.nlink !== 1 || !copy.size) {
    throw new Error('Expected an isolated rollback copy');
  }
  accessSync(file, constants.W_OK);
}
// SQLite omits CHECK expressions when loading a read-only schema. Use the
// private staging copy for the full check, with SQL writes disabled. The
// backup and installed database always keep read-only file handles.
const db = new DatabaseSync(file, { readOnly: !staged, timeout: 5000 });
try {
  db.exec('PRAGMA query_only=ON');
  if (!db.prepare('PRAGMA page_count').get().page_count) throw new Error('Empty rollback database');
  // The Hub is stopped. Release the mapping before every copy or move on NTFS.
  const start = performance.now();
  const limit = db.prepare('PRAGMA mmap_size=1073741824').get()?.mmap_size ?? 0;
  const res = db.prepare('PRAGMA integrity_check;').get();
  if (!res || res.integrity_check !== 'ok') {
    throw new Error('PRAGMA integrity_check failed: ' + JSON.stringify(res));
  }
  console.log('SQLite integrity_check=' + Math.round(performance.now() - start) + ' ms, mmap_size=' + limit + ' B');
} finally {
  db.close();
}
'@

    Write-UpdaterLog "Restoring pre-update SQLite snapshot '$BackupPath' -> '$DbPath' and purging WAL/SHM sidecars..."
    $dbParent = Split-Path -Parent $DbPath
    if ($dbParent -and -not (Test-Path -LiteralPath $dbParent)) {
        New-Item -ItemType Directory -Path $dbParent -Force | Out-Null
    }

    Invoke-NativeChecked {
        & $nodeExe --no-warnings -e $verifyRestoreScript $BackupPath
    } "Pre-update SQLite backup failed integrity_check before restore" | ForEach-Object { Write-UpdaterLog "$_" }

    $tmpRestore = "$DbPath.rollback-tmp-$PID"
    foreach ($suffix in @("", "-wal", "-shm", "-journal")) {
        if (Test-Path -LiteralPath "$tmpRestore$suffix") {
            throw "Cannot reuse an occupied rollback path: $tmpRestore$suffix"
        }
    }
    # Only clean up a copy that this process created, even if a PID was reused.
    [IO.File]::Copy($BackupPath, $tmpRestore, $false)
    try {
        Invoke-NativeChecked {
            & $nodeExe --no-warnings -e $verifyRestoreScript $tmpRestore staged
        } "Staged rollback SQLite database failed PRAGMA integrity_check" | ForEach-Object { Write-UpdaterLog "$_" }

        foreach ($suffix in @("-wal", "-shm", "-journal", ".server.lock")) {
            $sidecar = "$DbPath$suffix"
            if (Test-Path -LiteralPath $sidecar) {
                Remove-Item -Force -LiteralPath $sidecar
            }
        }
        Move-Item -Force -LiteralPath $tmpRestore -Destination $DbPath
        foreach ($suffix in @("-wal", "-shm", "-journal")) {
            $sidecar = "$DbPath$suffix"
            if (Test-Path -LiteralPath $sidecar) {
                Remove-Item -Force -LiteralPath $sidecar
            }
        }

        Invoke-NativeChecked {
            & $nodeExe --no-warnings -e $verifyRestoreScript $DbPath
        } "Restored SQLite database failed PRAGMA integrity_check" | ForEach-Object { Write-UpdaterLog "$_" }
        Write-UpdaterLog "Verified restored SQLite snapshot at '$DbPath' (PRAGMA integrity_check = ok)."
    } finally {
        if (Test-Path -LiteralPath $tmpRestore) {
            Remove-Item -Force -LiteralPath $tmpRestore -ErrorAction SilentlyContinue
        }
    }
}

function Confirm-SwapDeadline([TimeSpan]$Elapsed, [TimeSpan]$BackupElapsed = [TimeSpan]::Zero) {
    $task = Get-ScheduledTask -TaskName "FullMagValid-Updater" -TaskPath "\" -ErrorAction SilentlyContinue
    if (-not $task -or -not $task.Settings.ExecutionTimeLimit) {
        throw "Cannot verify FullMagValid-Updater ExecutionTimeLimit. Leaving the Hub running."
    }
    $limit = [Xml.XmlConvert]::ToTimeSpan($task.Settings.ExecutionTimeLimit)
    # Two cold starts (180s + two 30s HTTPS probes each), plus two minutes
    # for stops, retried moves and Caddy. Allow at least another ten minutes
    # for the restore, scaling with the three full SQLite integrity checks.
    $restoreMinutes = [Math]::Max(10.0, [Math]::Ceiling(3 * $BackupElapsed.TotalMinutes))
    $reserve = [TimeSpan]::FromMinutes(10 + $restoreMinutes)
    $remaining = $limit - $Elapsed
    if ($limit -gt [TimeSpan]::Zero -and $remaining -lt $reserve) {
        $seconds = [Math]::Max(0.0, [Math]::Floor($remaining.TotalSeconds))
        $hint = if ($limit -lt [TimeSpan]::FromMinutes(60)) { " Zalecany limit w Windows (ExecutionTimeLimit) to 60 min." } else { "" }
        throw "Hub nadal pracuje. Do limitu zadania FullMagValid-Updater ($limit) pozostaje $seconds s. Podmiana wymaga $($reserve.TotalMinutes) min rezerwy na wycofanie zmian.$hint"
    }
}

function Test-HubAutoSwap([string]$AutoUpdateDb, [string]$SettingsPath) {
    $settings = Read-JsonSafe $SettingsPath
    if (-not $settings -or -not $settings.PSObject.Properties["auto_update_enabled"] -or
        $settings.auto_update_enabled -isnot [bool] -or -not $settings.auto_update_enabled) {
        return $false
    }
    if ($settings.PSObject.Properties["auto_update_only_when_idle"] -and
        $settings.auto_update_only_when_idle -is [bool] -and -not $settings.auto_update_only_when_idle) {
        return $true
    }
    # Keep this read-only query in sync with the controller's active attempt states.
    $checkQueue = @'
const db = new (require('node:sqlite').DatabaseSync)(process.argv[1], { readOnly: true, timeout: 3000 });
try {
  const active = db.prepare('SELECT 1 FROM run_attempts WHERE status IN (?, ?, ?, ?) LIMIT 1')
    .get('queued', 'claimed', 'running', 'reconciling');
  process.stdout.write(active ? 'busy' : 'idle');
} finally {
  db.close();
}
'@
    $result = Invoke-NativeChecked {
        & $nodeExe --no-warnings -e $checkQueue $AutoUpdateDb
    } "Cannot confirm Hub queue state"
    return ($result -ceq "idle")
}

function Test-HubSwapSource([string]$LivePath, [string]$InstalledSha, [string]$InstalledBuiltAt) {
    # Older installers can still replace app without participating in update.lock.
    $stamp = Read-JsonSafe (Join-Path $LivePath ".hub-build.json")
    $currentSha = if ($stamp -and $stamp.PSObject.Properties["commit_sha"]) {
        ([string]$stamp.commit_sha).Trim()
    } else { "" }
    $builtAt = if ($stamp -and $stamp.PSObject.Properties["built_at"]) { [string]$stamp.built_at } else { "" }
    if ($currentSha -ne $InstalledSha -or $builtAt -ne $InstalledBuiltAt) {
        Write-UpdaterLog "Installed Hub changed during staging. Preserving the other installation."
        return $false
    }
    return $true
}

function Switch-HubBuild(
    [string]$RootPath, [int]$Port, [string]$TargetSha, [string]$InstalledSha,
    [string]$AutoUpdateDb, [string]$SettingsPath, [string]$InstalledBuiltAt,
    [string]$BackupFile = "", [string]$DbPath = "", [TimeSpan]$BackupElapsed = [TimeSpan]::Zero
) {
    $live = Join-Path $RootPath "app"
    $next = Join-Path $RootPath "app-next"
    $previous = Join-Path $RootPath "app-prev"
    $short = $TargetSha.Substring(0, 10)
    $script:RollbackVerified = $false

    # Re-check all mutable inputs after a slow probe or directory removal.
    function Test-SwapAllowed([switch]$VerifyCurrent) {
        if ($VerifyCurrent -and -not (Confirm-HubReadiness -RootPath $RootPath -InternalPort $Port -HttpsUri $script:HttpsUri -ExpectedSha $InstalledSha -MaxSeconds 60 -ProbeOnly)) {
            throw "Cannot verify the current Hub. Preserving app-prev."
        }
        if (-not (Test-HubSwapSource $live $InstalledSha $InstalledBuiltAt)) { return $false }
        if ($AutoUpdateDb -and -not (Test-HubAutoSwap $AutoUpdateDb $SettingsPath)) { return $false }
        Confirm-SwapDeadline $updateClock.Elapsed -BackupElapsed $BackupElapsed
        return $true
    }

    if (-not (Test-SwapAllowed)) { return $false }
    if (-not (Test-Path -LiteralPath (Join-Path $live "portal\api\dist\main.js"))) {
        throw "Missing installed Hub entrypoint. Preserving app-prev."
    }
    $hasPrevious = Test-Path -LiteralPath $previous
    if ($hasPrevious -and -not (Test-SwapAllowed -VerifyCurrent)) { return $false }
    $repaired = Repair-CaddyWorkingDirectory -RootPath $RootPath -AppDirPath $live -PassThru
    if ($hasPrevious) {
        # Only legacy wrappers using app as the working directory need a restart.
        if ($repaired -and -not (Test-SwapAllowed -VerifyCurrent)) { return $false }
        Remove-HubTree -Path $previous
    }

    # Retiring the previous tree may itself take minutes on a busy NTFS disk.
    if (-not (Test-SwapAllowed)) { return $false }
    Save-UpdateStatus -State "swapping"
    $previousMoved = $false
    $candidateMoved = $false
    try {
        Write-UpdaterLog "Stopping FullMagValid-Server and swapping app directories..."
        Stop-HubServerProcess -RootPath $RootPath
        Invoke-DirectorySwapOpWithRetry -Label "move app -> app-prev" -RootPath $RootPath -Operation {
            Move-Item -LiteralPath $live -Destination $previous
        }
        $previousMoved = $true
        Invoke-DirectorySwapOpWithRetry -Label "move app-next -> app" -RootPath $RootPath -Operation {
            Move-Item -LiteralPath $next -Destination $live
        }
        $candidateMoved = $true
        Save-UpdateStatus -State "verifying"
        if (-not (Start-HubServer -Port $Port -ExpectedSha $TargetSha)) {
            $serverLog = Join-Path $RootPath "logs\server.err.log"
            $details = (Get-Content -LiteralPath $serverLog -Tail 25 -ErrorAction SilentlyContinue) -join [Environment]::NewLine
            throw "Nowa wersja ($short) nie przeszla healthchecku API lub HTTPS.$([Environment]::NewLine)$details"
        }
    } catch {
        $reason = $_.Exception.Message
        $backupFile = $BackupFile
        $dbPath = $DbPath
        Write-UpdaterLog "Initiating automatic rollback of Hub release and pre-update SQLite snapshot ($reason)..."
        # All failures, including a scheduler exception before the first probe,
        # must restore the previous directory and pre-update SQLite snapshot before attempting a restart.
        try {
            if ($previousMoved) {
                $failedSha = if ($candidateMoved) { $TargetSha } else { $null }
                Stop-HubServerProcess -RootPath $RootPath
                if ($backupFile) {
                    Restore-PreUpdateSqliteDatabase -BackupPath $backupFile -DbPath $dbPath
                }
                Restore-PreviousHub -RootPath $RootPath -Port $Port -FailedSha $failedSha
            } elseif (-not (Start-HubServer -Port $Port -ExpectedSha $InstalledSha)) {
                throw "Installed version failed its healthcheck."
            }
        } catch {
            $script:RecoveryPending = $true
            throw "$reason$([Environment]::NewLine)Hub recovery failed: $($_.Exception.Message)"
        }
        throw "$reason$([Environment]::NewLine)Przywrocono i sprawdzono poprzednia wersje Hubu."
    }
    return $true
}

function Clear-LegacyHubLock([string]$Path) {
    # A legacy updater closes its handle and leaves a PID. Deny writers while
    # checking it. Active modern owners cause a sharing violation here.
    try {
        $legacy = [IO.File]::Open($Path, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Delete)
    } catch [IO.FileNotFoundException] {
        return $true
    }
    try {
        $reader = [IO.StreamReader]::new($legacy)
        $raw = $reader.ReadToEnd().Trim()
        $existing = if ($raw) { $raw | ConvertFrom-Json } else { $null }
        if ($existing -and $existing.PSObject.Properties["pid"] -and
            (Get-Process -Id ([int]$existing.pid) -ErrorAction SilentlyContinue)) {
            return $false
        }
        [IO.File]::Delete($Path)
        return $true
    } finally { $legacy.Dispose() }
}

function Open-HubUpdateLock([string]$Path, [switch]$Installer) {
    try {
        if ([IO.File]::Exists($Path) -and -not (Clear-LegacyHubLock $Path)) { return $null }
        # Never overwrite a PID or another handle created after the check.
        $handle = [IO.FileStream]::new($Path, [IO.FileMode]::CreateNew, [IO.FileAccess]::ReadWrite,
            [IO.FileShare]::Read, 4096, [IO.FileOptions]::DeleteOnClose)
    } catch [IO.IOException] {
        if (($_.Exception.GetBaseException().HResult -band 0xffff) -in @(32, 33, 80, 183)) { return $null }
        throw
    }
    try {
        $operation = if ($Installer) { "install" } else { "update" }
        $record = @{ pid = $PID; operation = $operation; started_at = [DateTime]::UtcNow.ToString("o") } | ConvertTo-Json -Compress
        $bytes = [Text.Encoding]::UTF8.GetBytes($record)
        $handle.Write($bytes, 0, $bytes.Length)
        $handle.Flush()
        return $handle
    } catch {
        $handle.Dispose()
        throw
    }
}

function Open-HubInstallLock([string]$RootPath) {
    $dir = Join-Path $RootPath "data"
    [void][IO.Directory]::CreateDirectory($dir)
    $handle = Open-HubUpdateLock (Join-Path $dir "update.lock") -Installer
    if ($null -eq $handle) { throw "A Hub deployment is already active. Wait for it to finish before installing." }
    try {
        # The portal records queued before asking Task Scheduler to start.
        $status = Read-JsonSafe (Join-Path $dir "update-status.json")
        if ($status -and $status.state -eq "queued" -and
            ([DateTimeOffset]$status.started_at).AddMinutes(65) -gt [DateTimeOffset]::UtcNow) {
            throw "A Hub update is already queued. Wait for it to finish before installing."
        }
        # Task names are machine-wide. A different DataRoot has a different lock.
        $wrappers = @{
            "FullMagValid-Server" = "bin\run-server.ps1"
            "FullMagValid-Caddy" = "bin\run-caddy.ps1"
            "FullMagValid-Updater" = "bin\update-hub.ps1"
            "FullMagValid-Backup" = "bin\run-backup.ps1"
            "FullMagValid-WSL-Firewall" = "bin\refresh-wsl-firewall.ps1"
        }
        # Filtering by name in the cmdlet throws when installing for the first time.
        foreach ($task in (Get-ScheduledTask -ErrorAction Stop)) {
            if ($task.TaskPath -eq "\" -and $wrappers.ContainsKey($task.TaskName)) {
                Assert-HubTask -TaskName $task.TaskName -Wrapper (Join-Path $RootPath $wrappers[$task.TaskName])
            }
        }
        return $handle
    } catch {
        $handle.Dispose()
        throw
    }
}

function Initialize-HubUpdateStatus($Status) {
    if (-not $Status -or $Status.state -notin @("swapping", "verifying")) {
        Save-UpdateStatus -State "checking"
        return $false
    }

    # Keep the durable marker untouched until the release and its database
    # are usable again. Recovery itself can be interrupted by Task Scheduler.
    $target = [string]$Status.target_sha
    $path = [string]$Status.backup_path
    if ($target -notmatch '^[a-f0-9]{40}$' -or
        (Split-Path -Parent $path) -ne $backupsDir -or
        (Split-Path -Leaf $path) -notmatch ('^pre-update-\d{8}-\d{6}-' + $target.Substring(0, 10) + '\.sqlite$')) {
        throw "Cannot identify a matching backup for the interrupted Hub update."
    }
    $script:TargetSha = $target
    $script:BackupPath = $path
    return $true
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
        build_rejected    = $State -eq "failed" -and $script:BuildRejected
        error             = $ErrorText
        backup_path       = $script:BackupPath
    }
    $tmp = "$statusPath.tmp-$PID"
    Write-Utf8NoBom -Path $tmp -Content ($payload | ConvertTo-Json -Depth 4)
    Move-Item -Force -LiteralPath $tmp -Destination $statusPath
}

# Keep the scheduled updater self-contained: old releases refresh only this file.
if ($AcquireInstallLock) { return Open-HubInstallLock $DataRoot }

Assert-HubTask -TaskName "FullMagValid-Server" -Wrapper (Join-Path $DataRoot "bin\run-server.ps1")
foreach ($d in @($stagingDir, $dataDir, $backupsDir, $logsDir)) {
    if (-not (Test-Path -LiteralPath $d)) {
        New-Item -ItemType Directory -Path $d -Force | Out-Null
    }
}

$updateLock = Open-HubUpdateLock $lockPath
if ($null -eq $updateLock) {
    $pending = Read-JsonSafe $statusPath
    if ($pending -and $pending.state -eq "queued") {
        # Let an installer observing the same queued request release its lock.
        Start-Sleep -Seconds 1
        $updateLock = Open-HubUpdateLock $lockPath
    }
}
if ($null -eq $updateLock) {
    Write-UpdaterLog "Another Hub deployment is already active; exiting."
    exit 0
}

$statusReady = $false
try {
    # Rotate large updater log (>2 MiB) so logs stay bounded across years of operation.
    if ((Test-Path -LiteralPath $logPath) -and ((Get-Item -LiteralPath $logPath).Length -gt 2MB)) {
        Move-Item -Force -LiteralPath $logPath -Destination "$logPath.prev" -ErrorAction SilentlyContinue
    }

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
    $script:RollbackVerified = $false
    $script:BuildRejected = $false
    $script:StagingCreated = $false
    $script:FailedTargetSha = if ($existingStatus -and $existingStatus.failed_target_sha) { [string]$existingStatus.failed_target_sha } else { $null }

    # Clean any orphaned staging archives or temp backup helpers left by previously terminated runs.
    foreach ($stalePattern in @("src-*.zip", "sqlite-backup-*.cjs")) {
        Get-ChildItem -LiteralPath $stagingDir -Filter $stalePattern -File -ErrorAction SilentlyContinue | ForEach-Object {
            Remove-Item -Force -LiteralPath $_.FullName -ErrorAction SilentlyContinue
        }
    }

    $script:RecoveryPending = Initialize-HubUpdateStatus $existingStatus
    $statusReady = $true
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
    $script:HttpsUri = Get-HubHttpsHealthUri -RootPath $DataRoot
    $dbPath = if ($envMap.ContainsKey("FULLMAGVALID_DB_PATH") -and $envMap["FULLMAGVALID_DB_PATH"]) {
        $envMap["FULLMAGVALID_DB_PATH"].Trim()
    } else {
        Join-Path $dataDir "fullmagvalid.sqlite"
    }
    $nodeExe = Resolve-ToolPath "node.exe" @("C:\Program Files\nodejs\node.exe")
    $npmCmd = Resolve-ToolPath "npm.cmd" @("C:\Program Files\nodejs\npm.cmd")
    $nodeDir = Split-Path -Parent $nodeExe
    if ($env:PATH -notlike "*$nodeDir*") {
        $env:PATH = "$nodeDir;$env:PATH"
    }
    Restore-InterruptedHub -RootPath $DataRoot -Port $internalPort -InterruptedTarget $script:TargetSha -BackupFile $script:BackupPath -DbPath $dbPath
    if ($script:RecoveryPending) {
        # A recovery run must never fall through into a fresh, unqueued update.
        $recovered = Read-JsonSafe $buildStampPath
        if (-not $recovered -or $recovered.commit_sha -notmatch '^[a-f0-9]{40}$') {
            throw "Cannot verify the recovered Hub build stamp."
        }
        if ($recovered.commit_sha -ne $script:TargetSha) {
            $script:RollbackVerified = $true
            throw "Verified the previous Hub after an interrupted swap."
        }
        Sync-InstalledUpdaterScript -AppDirPath $appDir -RootPath $DataRoot
        $script:FailedTargetSha = $null
        Save-UpdateStatus -State "succeeded" -Finished $true
        Write-UpdaterLog "Verified the interrupted Hub release on loopback and HTTPS."
        exit 0
    }
    $ghToken = $null
    if ($envMap.ContainsKey("FULLMAGVALID_GITHUB_READ_TOKEN") -and $envMap["FULLMAGVALID_GITHUB_READ_TOKEN"]) {
        $ghToken = $envMap["FULLMAGVALID_GITHUB_READ_TOKEN"].Trim()
    } elseif ($envMap.ContainsKey("FULLMAGVALID_GITHUB_ISSUES_TOKEN") -and $envMap["FULLMAGVALID_GITHUB_ISSUES_TOKEN"]) {
        $ghToken = $envMap["FULLMAGVALID_GITHUB_ISSUES_TOKEN"].Trim()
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
    Set-HubUpdateTarget -Status $existingStatus -RemoteSha $commitInfo.sha
    $shortSha = $targetSha.Substring(0, 10)

    $installedStamp = Read-JsonSafe $buildStampPath
    $installedBuiltAt = if ($installedStamp -and $installedStamp.PSObject.Properties["built_at"]) {
        [string]$installedStamp.built_at
    } else { "" }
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
        Sync-InstalledUpdaterScript -AppDirPath $appDir -RootPath $DataRoot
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
        Remove-HubTree -Path $appNextDir
    }
    New-Item -ItemType Directory -Path $appNextDir -Force | Out-Null
    $script:StagingCreated = $true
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
    $depsRoot = Resolve-HubDepsRoot -RootPath $DataRoot -EnvMap $envMap
    $appPrevDir = Join-Path $DataRoot "app-prev"
    $depsLockHash = $null
    $env:PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD = "1"
    $depsLockHash = Ensure-HubDependencies -StageDir $appNextDir -AppPrevDir $appPrevDir -DepsRoot $depsRoot -NpmCacheDir $npmCacheDir -RootPath $DataRoot
    Write-UpdaterLog "Starting npm run build in $appNextDir (live Hub stays online)..."
    Push-Location $appNextDir
    try {
        Save-UpdateStatus -State "building"
        $buildWatch = [System.Diagnostics.Stopwatch]::StartNew()
        Invoke-HubPackageBuild -Path $appNextDir
        $buildWatch.Stop()
        Write-UpdaterLog "npm run build finished in $([Math]::Round($buildWatch.Elapsed.TotalSeconds, 1))s."
    } finally {
        Pop-Location
    }

    Reset-HubStagingPermissions -Path $appNextDir

    $buildStamp = [ordered]@{
        commit_sha          = $targetSha
        branch              = $branch
        source              = "github_zipball"
        built_at            = (Get-Date).ToUniversalTime().ToString("o")
        previous_commit_sha = $installedSha
    }
    Write-Utf8NoBom -Path (Join-Path $appNextDir ".hub-build.json") -Content ($buildStamp | ConvertTo-Json -Depth 4)
    Write-UpdaterLog "Staged build succeeded for $shortSha."

    # 4. Create and verify a standalone snapshot through the SQLite Online Backup API.
    # Write a clean temporary .cjs helper using a single-quoted here-string to avoid PS 5.1 quote-stripping bugs.
    Save-UpdateStatus -State "backing_up"
    if (Test-Path -LiteralPath $dbPath) {
        $stampTs = (Get-Date).ToUniversalTime().ToString("yyyyMMdd-HHmmss")
        $backupFile = Join-Path $backupsDir "pre-update-$stampTs-$shortSha.sqlite"
        $backupClock = [Diagnostics.Stopwatch]::StartNew()
        New-HubBackup -Source $dbPath -Destination $backupFile -Staging $stagingDir
        $backupClock.Stop()
        $script:BackupPath = $backupFile
        Write-UpdaterLog "SQLite backup completed in $($backupClock.ElapsedMilliseconds) ms."

        # Exclude incomplete files left by older updaters and snapshots still in use.
        $oldBackups = @(Get-ChildItem -LiteralPath $backupsDir -Filter "pre-update-*.sqlite" -File |
            Where-Object {
                $_.Name -match '^pre-update-\d{8}-\d{6}-[a-f0-9]{10}\.sqlite$' -and
                -not (Test-Path -LiteralPath ($_.FullName + "-journal")) -and
                -not (Test-Path -LiteralPath ($_.FullName + "-wal"))
            } | Sort-Object LastWriteTimeUtc -Descending | Select-Object -Skip 5)
        foreach ($ob in $oldBackups) {
            Remove-Item -Force -LiteralPath $ob.FullName -ErrorAction SilentlyContinue
        }
    } else {
        throw "Installed Hub database missing at $dbPath. Refusing to swap without a backup."
    }

    # 5. Switch only after the staging checks and backup are complete.
    $auto = @{}
    if ($existingStatus -and $existingStatus.state -eq "queued" -and $triggeredBy -eq "auto-updater") {
        $auto.AutoUpdateDb = $dbPath
        $auto.SettingsPath = if ($envMap["FULLMAGVALID_HUB_UPDATE_SETTINGS_FILE"]) {
            $envMap["FULLMAGVALID_HUB_UPDATE_SETTINGS_FILE"]
        } else {
            Join-Path (Split-Path -Parent $dbPath) "update-settings.json"
        }
    }
    if (Switch-HubBuild -RootPath $DataRoot -Port $internalPort -TargetSha $targetSha -InstalledSha $installedSha -InstalledBuiltAt $installedBuiltAt -BackupFile $backupFile -DbPath $dbPath -BackupElapsed $backupClock.Elapsed @auto) {
        Sync-InstalledUpdaterScript -AppDirPath $appDir -RootPath $DataRoot
        Invoke-HubDepsAndStagingPrune -RootPath $DataRoot -AppDirPath $appDir -DepsRoot $depsRoot -ActiveLockHash $depsLockHash
        Write-UpdaterLog "SUCCESS: FullMagValid Hub updated to $branch @ $shortSha and passed loopback and HTTPS health checks."
        $script:FailedTargetSha = $null
        Save-UpdateStatus -State "succeeded" -Finished $true
    } else {
        Write-UpdaterLog "Update deferred because the installation, queue or settings changed. No swap was performed."
        Remove-HubTree -Path $appNextDir -BestEffort
        Save-UpdateStatus -State "idle" -Finished $true
    }
    exit 0
} catch {
    if (-not $statusReady) { throw }
    if ($script:RecoveryPending -and -not $script:RollbackVerified) {
        Write-UpdaterLog "Recovery incomplete. Keeping the Hub recovery marker: $($_.Exception.Message)"
        throw
    }
    $msg = $_.Exception.Message
    $state = if ($script:RollbackVerified) { "rolled_back" } else { "failed" }
    Write-UpdaterLog "Update $state - $msg"
    if ($script:StagingCreated -and (Test-Path -LiteralPath $appNextDir)) {
        Remove-HubTree -Path $appNextDir -BestEffort
    }
    if ($script:TargetSha) { $script:FailedTargetSha = $script:TargetSha }
    Save-UpdateStatus -State $state -ErrorText $msg -Finished $true
    exit 1
} finally {
    try {
        if ($statusReady -and $script:ActiveZipPath) {
            Remove-Item -Force -LiteralPath $script:ActiveZipPath -ErrorAction SilentlyContinue
        }
    } finally { $updateLock.Dispose() }
}
