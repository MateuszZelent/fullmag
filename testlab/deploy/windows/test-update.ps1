# Run with Windows PowerShell 5.1. No service registration, admin rights or live data required.
param([string]$PreparedBuild)
Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

# Only load function definitions. Never execute the updater entry point on a test host.
$errors = $null
$tokens = $null
$ast = [System.Management.Automation.Language.Parser]::ParseFile(
    (Join-Path $PSScriptRoot "update-hub.ps1"), [ref]$tokens, [ref]$errors)
if ($errors.Count) { throw ($errors | Out-String) }
foreach ($statement in $ast.EndBlock.Statements) {
    if ($statement -is [System.Management.Automation.Language.FunctionDefinitionAst]) {
        . ([scriptblock]::Create($statement.Extent.Text))
    }
}

$nodeExe = (Get-Command node.exe).Source
$utf8NoBom = [Text.UTF8Encoding]::new($false)
$DataRoot = Join-Path ([IO.Path]::GetTempPath()) ("FullMagValid swap " + [guid]::NewGuid())
$appDir = Join-Path $DataRoot "app"
$appNextDir = Join-Path $DataRoot "app-next"
$appPrevDir = Join-Path $DataRoot "app-prev"
$stagingDir = Join-Path $DataRoot "staging"
$logsDir = Join-Path $DataRoot "logs"
$script:child = $null
$script:failStart = $false
$script:RollbackVerified = $false
$updateClock = [Diagnostics.Stopwatch]::StartNew()
$listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
$listener.Start()
$port = $listener.LocalEndpoint.Port
$listener.Stop()

function Assert-True([bool]$Condition, [string]$Message) {
    if (-not $Condition) { throw $Message }
}

function New-TestRelease([string]$Dir, [string]$Sha) {
    $out = Join-Path $Dir "portal\api\dist"
    [void][IO.Directory]::CreateDirectory($out)
    [IO.File]::WriteAllText((Join-Path $Dir ".hub-build.json"), (@{commit_sha=$Sha} | ConvertTo-Json))
    [IO.File]::WriteAllText((Join-Path $out "main.js"), @'
const fs = require("node:fs");
const result = {
  status: "ok", service: "fullmagvalid-portal", started_at: new Date().toISOString(),
  hub_commit_sha: JSON.parse(fs.readFileSync(".hub-build.json", "utf8")).commit_sha
};
require("node:http").createServer((req, res) => {
  res.setHeader("Content-Type", "application/json");
  res.end(JSON.stringify(result));
}).listen(Number(process.env.FULLMAGVALID_PORT), "127.0.0.1");
'@
    )
}

# Route the simulated proxy to the same isolated API. Never contact an external
# endpoint or register, start or stop a real scheduled task.
$script:HttpsUri = [uri]"https://hub.example.org:8443/api/health"
$script:proxyRequests = 0
$script:realProbe = ${function:Invoke-HubHealthRequest}
$script:writeStatus = ${function:Save-UpdateStatus}
function Invoke-HubHealthRequest([uri]$Uri, [int]$TimeoutMs) {
    $loopback = [uri]"http://127.0.0.1:$port/api/health"
    if ($Uri -eq $script:HttpsUri) {
        $script:proxyRequests++
        $Uri = $loopback
    }
    Assert-True ($Uri -eq $loopback) "Unexpected probe target"
    return & $script:realProbe -Uri $Uri -TimeoutMs $TimeoutMs
}
function Restart-HubCaddy { throw "Unexpected Caddy restart in isolated fixture" }
function Wait-LocalHealth([int]$Port, [int]$MaxSeconds, [string]$ExpectedSha, [long]$MinStartedMs = 0) {
    $threshold = [DateTimeOffset]::FromUnixTimeMilliseconds($MinStartedMs)
    return [bool](Wait-HubHealth -Uri "http://127.0.0.1:$Port/api/health" -MaxSeconds $MaxSeconds -ExpectedSha $ExpectedSha -NotBefore $threshold)
}
function Save-UpdateStatus([string]$State) { }
function Write-UpdaterLog([string]$Message) { Write-Host $Message }
function Get-ScheduledTask([string]$TaskName, [string]$TaskPath) {
    if ($TaskName -eq "FullMagValid-Updater") {
        return [PSCustomObject]@{ Settings = @{ ExecutionTimeLimit = $script:updaterLimit } }
    }
    Assert-True ($TaskName -eq "FullMagValid-Server" -and $TaskPath -eq "\") "Unexpected task lookup"
    return [PSCustomObject]@{ Actions = @([PSCustomObject]@{ Arguments = '-File "' + $script:wrapper + '"' }) }
}
function Stop-HubServerProcess([string]$RootPath) {
    Assert-True ($RootPath -eq $DataRoot) "Wrong stop target"
    if ($script:child) {
        if (-not $script:child.HasExited) { $script:child.Kill() }
        $script:child.WaitForExit()
        $script:child.Dispose()
        $script:child = $null
    }
}
function Start-ScheduledTask([string]$TaskName) {
    Assert-True ($TaskName -eq "FullMagValid-Server") "Unexpected scheduled task"
    if ($script:failStart) {
        $script:failStart = $false
        throw "Simulated scheduler failure"
    }
    $start = [Diagnostics.ProcessStartInfo]::new($nodeExe, "--no-warnings portal/api/dist/main.js")
    $start.WorkingDirectory = $appDir
    $start.UseShellExecute = $false
    foreach ($key in @($start.EnvironmentVariables.Keys)) {
        if ($key -match '^(FULLMAGVALID|TESTLAB)_') { $start.EnvironmentVariables.Remove($key) }
    }
    $start.EnvironmentVariables["FULLMAGVALID_HOST"] = "127.0.0.1"
    $start.EnvironmentVariables["FULLMAGVALID_PORT"] = [string]$port
    $start.EnvironmentVariables["FULLMAGVALID_APP_DIR"] = $appDir
    $start.EnvironmentVariables["FULLMAGVALID_DATA_ROOT"] = $DataRoot
    $start.EnvironmentVariables["FULLMAGVALID_DB_PATH"] = Join-Path $DataRoot "data\hub.sqlite"
    $start.EnvironmentVariables["FULLMAGVALID_ARTIFACTS_DIR"] = Join-Path $DataRoot "artifacts"
    $script:child = [Diagnostics.Process]::Start($start)
}

try {
    [void][IO.Directory]::CreateDirectory($stagingDir)
    [void][IO.Directory]::CreateDirectory($logsDir)
    $old = "a" * 40
    $new = "b" * 40
    $other = "c" * 40

    $queued = @{state="queued"; triggered_by="auto-updater"; target_sha=$new}
    $script:TargetSha = $null
    try {
        Set-HubUpdateTarget $queued $other
        throw "Installed an unchecked commit"
    } catch {
        if ($_.Exception.Message -notmatch "Remote HEAD changed") { throw }
    }
    Assert-True ($null -eq $script:TargetSha) "An unattempted commit would be recorded as failed"
    Set-HubUpdateTarget $queued $new.ToUpperInvariant()
    Assert-True ($script:TargetSha -ceq $new) "Did not select the checked commit"
    $queued.triggered_by = "admin"
    Set-HubUpdateTarget $queued $other
    Assert-True ($script:TargetSha -ceq $other) "Manual update did not select the remote commit"

    # A bad package requires a changed release. A slow backup can recover on
    # another commit without a change to the package. Exercise the real status writer.
    & {
        $statusPath = Join-Path $stagingDir "package-status.json"
        $triggeredBy = "auto-updater"
        $startedAtIso = [DateTime]::UtcNow.ToString("o")
        $script:FailedTargetSha = $other
        $script:BackupPath = $null
        $package = Join-Path $stagingDir "package"
        foreach ($file in @("portal\api\dist\main.js", "portal\web\dist\index.html")) {
            $output = Join-Path $package $file
            [void][IO.Directory]::CreateDirectory((Split-Path -Parent $output))
            [IO.File]::WriteAllText($output, "fixture")
        }
        function Invoke-NativeChecked { if ($failCompile) { throw "fixture compile failure" } }
        foreach ($failCompile in @($true, $false)) {
            $script:BuildRejected = $false
            try {
                Invoke-HubPackageBuild -Path $package
                throw "Accepted an incomplete Hub package"
            } catch {
                $expected = if ($failCompile) { "fixture compile failure" } else { "non-portable npm workspace" }
                if ($_.Exception.Message -notmatch $expected) { throw }
                & $script:writeStatus -State "failed" -Finished $true
                Assert-True ((Read-JsonSafe $statusPath).build_rejected -eq $true) "Missing build failure marker"
            }
        }
        $entry = Join-Path $package "node_modules\@testlab\orchestration\dist\index.js"
        [void][IO.Directory]::CreateDirectory((Split-Path -Parent $entry))
        [IO.File]::WriteAllText($entry, "fixture")
        Invoke-HubPackageBuild -Path $package
        & $script:writeStatus -State "failed" -ErrorText "Insufficient time to swap" -Finished $true
        Assert-True (-not (Read-JsonSafe $statusPath).build_rejected) "A good package inherited an older failure"
    }

    try {
        Invoke-NativeChecked { & $nodeExe -e "process.exit(-1)" } "Failed helper"
        throw "Accepted a negative native exit code"
    } catch {
        if ($_.Exception.Message -notmatch "Failed helper \(exit code -1\)") { throw }
    }
    # A successful helper exit without a snapshot must also block the swap.
    & {
        function Invoke-NativeChecked { }
        try {
            New-HubBackup -Source "unused" -Destination (Join-Path $DataRoot "absent.sqlite") -Staging $stagingDir
            throw "Accepted a missing backup"
        } catch {
            if ($_.Exception.Message -notmatch "did not publish") { throw }
        }
    }
    # The old five-minute reserve allowed a swap after 53 minutes that Task Scheduler
    # interrupted during the second of three SQLite integrity checks.
    $script:updaterLimit = "PT1H"
    try {
        Confirm-SwapDeadline ([TimeSpan]::Parse("00:53:22"))
        throw "Accepted an update with only 398 seconds left for startup and rollback"
    } catch {
        if ($_.Exception.Message -notmatch "398 s.*20 min") { throw }
    }
    $stagingElapsed = [TimeSpan]::Parse("00:25:18")
    $script:updaterLimit = "PT30M"
    Confirm-SwapDeadline ([TimeSpan]::FromMinutes(10))
    try {
        Confirm-SwapDeadline $stagingElapsed
        throw "Ignored the old task deadline"
    } catch {
        if ($_.Exception.Message -notmatch "FullMagValid-Updater.*00:30:00.*282 s.*20 min.*60 min") { throw }
    }
    $script:updaterLimit = "PT1H"
    Confirm-SwapDeadline $stagingElapsed
    Confirm-SwapDeadline ([TimeSpan]::FromMinutes(40))
    try {
        Confirm-SwapDeadline ([TimeSpan]::Parse("00:40:01"))
        throw "Started a swap too close to the new task deadline"
    } catch {
        if ($_.Exception.Message -notmatch "FullMagValid-Updater.*01:00:00.*1199 s.*20 min") { throw }
    }
    $slowBackup = [TimeSpan]::Parse("00:07:58")
    Confirm-SwapDeadline ([TimeSpan]::FromMinutes(26)) -BackupElapsed $slowBackup
    try {
        Confirm-SwapDeadline ([TimeSpan]::FromMinutes(27)) -BackupElapsed $slowBackup
        throw "Ignored a slow backup"
    } catch {
        if ($_.Exception.Message -notmatch "34 min") { throw }
    }
    & {
        function Get-ScheduledTask { return $null }
        try {
            Confirm-SwapDeadline ([TimeSpan]::Zero)
            throw "Assumed a missing task had unlimited time"
        } catch {
            if ($_.Exception.Message -notmatch "ExecutionTimeLimit") { throw }
        }
    }

    $script:wrapper = Join-Path $DataRoot "bin\run-server.ps1"
    & {
        $installAst = [System.Management.Automation.Language.Parser]::ParseFile(
            (Join-Path $PSScriptRoot "install-hub.ps1"), [ref]$tokens, [ref]$errors)
        if ($errors.Count) { throw ($errors | Out-String) }
        foreach ($statement in $installAst.EndBlock.Statements) {
            if ($statement -is [System.Management.Automation.Language.FunctionDefinitionAst] -and
                $statement.Name -in @("Test-HubInstallProcess", "Invoke-NativeChecked", "Resolve-InstallQueue")) {
                . ([scriptblock]::Create($statement.Extent.Text))
            }
        }
        $api = [PSCustomObject]@{ Name="node.exe"; CommandLine='node --no-warnings "' + $appDir + '\portal\api\dist\main.js"' }
        Assert-True (Test-HubInstallProcess $api $DataRoot) "Installer missed the Hub API"
        Assert-True (Test-HubCommandPath $api.CommandLine (Join-Path $appDir "portal\api\dist\main.js")) "Updater missed the Hub API"
        $api.CommandLine = 'node.exe C:\tools\lint.js "' + $appDir + '\portal\api\dist\main.js"'
        Assert-True (-not (Test-HubInstallProcess $api $DataRoot)) "Matched a tool inspecting main.js"
        Assert-True (-not (Test-HubCommandPath $api.CommandLine (Join-Path $appDir "portal\api\dist\main.js"))) "Updater matched a tool inspecting main.js"
        $api.CommandLine = 'node "' + $DataRoot + '-other\app\portal\api\dist\main.js"'
        Assert-True (-not (Test-HubInstallProcess $api $DataRoot)) "Matched another Hub by root prefix"
        $api.CommandLine = 'node.exe npm-cli.js ci --cache "' + $stagingDir + '\npm-cache"'
        Assert-True (-not (Test-HubInstallProcess $api $DataRoot)) "Matched an updater subprocess"
        $proxy = [PSCustomObject]@{ Name="caddy.exe"; ExecutablePath=(Join-Path $DataRoot "bin\caddy.exe") }
        Assert-True (Test-HubInstallProcess $proxy $DataRoot) "Installer missed the Hub proxy"
        Assert-True (-not (Test-HubInstallProcess $proxy $appDir)) "Matched an unrelated proxy"
        Invoke-NativeChecked { & $nodeExe -e "process.exit(7)" } "robocopy" -MaxOkExitCode 7
        try {
            Invoke-NativeChecked { & $nodeExe -e "process.exit(-1)" } "Interrupted installer helper"
            throw "Installer accepted a failed helper"
        } catch {
            if ($_.Exception.Message -notmatch "Interrupted installer helper \(exit code -1\)") { throw }
        }
        # A previous portal can queue a request after installer preflight but before shutdown.
        $statusPath = Join-Path $stagingDir "status.json"
        $since = [DateTimeOffset]::UtcNow.AddSeconds(-5)
        $pending = @{ state="queued"; started_at=[DateTime]::UtcNow.ToString("o"); target_sha=$new; failed_target_sha=$old }
        [IO.File]::WriteAllText($statusPath, ($pending | ConvertTo-Json))
        Resolve-InstallQueue $statusPath $since
        $settled = Read-JsonSafe $statusPath
        Assert-True ($settled.state -eq "idle" -and $settled.failed_target_sha -eq $old) "Misclassified an unattempted release"
        $pending.state = "building"
        [IO.File]::WriteAllText($statusPath, ($pending | ConvertTo-Json))
        Resolve-InstallQueue $statusPath $since
        Assert-True ((Read-JsonSafe $statusPath).state -eq "building") "Installer overwrote a real update phase"
    }
    Assert-HubTask -TaskName "FullMagValid-Server" -Wrapper $wrapper
    try {
        Assert-HubTask -TaskName "FullMagValid-Server" -Wrapper "C:\other\bin\run-server.ps1"
        throw "Accepted an unrelated task"
    } catch {
        if ($_.Exception.Message -notmatch "does not belong") { throw }
    }
    Assert-True (Test-HubCommandPath ('-File "' + $wrapper + '"') $wrapper) "Missing wrapper match"
    Assert-True (-not (Test-HubCommandPath ('-File other.ps1 -Input "' + $wrapper + '"') $wrapper)) "Matched a wrapper passed as data"
    Assert-True (-not (Test-HubCommandPath '-File "C:\other\bin\run-server.ps1"' $wrapper)) "Matched another installation"
    Assert-True (-not (Test-HubCommandPath ($wrapper + ".old") $wrapper)) "Matched a filename prefix"

    $dataDir = Join-Path $DataRoot "data"
    [void][IO.Directory]::CreateDirectory($dataDir)
    $lockPath = Join-Path $dataDir "update.lock"
    $legacy = '{"pid":' + $PID + '}'
    [IO.File]::WriteAllText($lockPath, $legacy)
    Assert-True ($null -eq (Open-HubUpdateLock $lockPath)) "Ignored a live legacy updater"
    Assert-True ([IO.File]::ReadAllText($lockPath) -ceq $legacy) "Replaced a live PID record"
    [IO.File]::WriteAllText($lockPath, '{"pid":2147483647}')
    $lock = Open-HubUpdateLock $lockPath
    try {
        Assert-True ($null -ne $lock) "Stale lock was not reclaimed"
        Assert-True ($null -eq (Open-HubUpdateLock $lockPath)) "Concurrent updater acquired the lock"
        try {
            Open-HubInstallLock $DataRoot
            throw "An installer acquired the active updater's lock"
        } catch {
            if ($_.Exception.Message -notmatch "deployment is already active") { throw }
        }
        Assert-True (-not (Test-Path -LiteralPath $appDir)) "A blocked installer recreated app during a swap"
    } finally { $lock.Dispose() }
    Assert-True (-not (Test-Path -LiteralPath $lockPath)) "The lock outlived its owner"

    & {
        function Get-ScheduledTask { return @() }
        $installLock = Open-HubInstallLock $DataRoot
        try {
            Assert-True ($installLock -is [IO.FileStream]) "Installer did not acquire the update lock"
            Assert-True ($null -eq (Open-HubUpdateLock $lockPath)) "Updater entered an active installation"
            & $nodeExe -e "const fs=require('node:fs'); if(JSON.parse(fs.readFileSync(process.argv[1])).operation!=='install') process.exit(1)" $lockPath
            Assert-True ($LASTEXITCODE -eq 0) "The running portal cannot identify the installer"
        } finally { $installLock.Dispose() }
        $statusPath = Join-Path $dataDir "update-status.json"
        $pending = @{ state="queued"; started_at=[DateTime]::UtcNow.AddMinutes(-64).ToString("o") } | ConvertTo-Json
        [IO.File]::WriteAllText($statusPath, $pending)
        try {
            Open-HubInstallLock $DataRoot
            throw "Installer overtook an already queued update"
        } catch {
            if ($_.Exception.Message -notmatch "already queued") { throw }
        }
        Assert-True ([IO.File]::ReadAllText($statusPath) -ceq $pending) "Installer changed the queued request"
        $expired = @{ state="queued"; started_at=[DateTime]::UtcNow.AddMinutes(-66).ToString("o") } | ConvertTo-Json
        [IO.File]::WriteAllText($statusPath, $expired)
        $installLock = Open-HubInstallLock $DataRoot
        $installLock.Dispose()
        [IO.File]::Delete($statusPath)
        function Get-ScheduledTask {
            return [PSCustomObject]@{
                TaskPath="\"; TaskName="FullMagValid-Server"
                Actions=@([PSCustomObject]@{ Arguments='-File "C:\other\bin\run-server.ps1"' })
            }
        }
        try {
            Open-HubInstallLock $DataRoot
            throw "Installer would stop tasks from a different DataRoot"
        } catch {
            if ($_.Exception.Message -notmatch "does not belong") { throw }
        }
        Assert-True (-not (Test-Path -LiteralPath $lockPath)) "Failed preflight leaked the install lock"
    }

    # Simulate Task Scheduler terminating a separate owner without running finally.
    # The child has only the lock functions and works inside this disposable fixture.
    $holderFile = Join-Path $stagingDir "hold-lock.ps1"
    $ready = Join-Path $stagingDir "owner-ready"
    $definitions = foreach ($statement in $ast.EndBlock.Statements) {
        if ($statement -is [System.Management.Automation.Language.FunctionDefinitionAst] -and
            $statement.Name -in @("Clear-LegacyHubLock", "Open-HubUpdateLock")) {
            $statement.Extent.Text
        }
    }
    $hold = @'
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$handle = Open-HubUpdateLock (Join-Path $root "data\update.lock") -Installer
if (-not $handle) { throw "Cannot acquire test lock" }
[IO.File]::WriteAllText((Join-Path $PSScriptRoot "owner-ready"), [string]$PID)
Start-Sleep -Seconds 60
'@
    Write-Utf8WithBom $holderFile (($definitions + $hold) -join [Environment]::NewLine)
    $info = [Diagnostics.ProcessStartInfo]::new((Get-Command powershell.exe).Source, '-NoProfile -NonInteractive -File "' + $holderFile + '"')
    $info.UseShellExecute = $false
    $info.WorkingDirectory = $stagingDir
    $holder = [Diagnostics.Process]::Start($info)
    try {
        $wait = [Diagnostics.Stopwatch]::StartNew()
        while (-not $holder.HasExited -and -not [IO.File]::Exists($ready) -and $wait.Elapsed.TotalSeconds -lt 15) {
            Start-Sleep -Milliseconds 50
        }
        Assert-True ([IO.File]::Exists($ready)) "Child did not acquire the install lock"
        Assert-True ($null -eq (Open-HubUpdateLock $lockPath)) "Updater entered an installation in another process"
    } finally {
        if (-not $holder.HasExited) { $holder.Kill() }
        $holder.WaitForExit()
        $holder.Dispose()
    }
    Assert-True (-not [IO.File]::Exists($lockPath)) "Aborted installer left a lock behind"
    $recovered = Open-HubUpdateLock $lockPath
    Assert-True ($null -ne $recovered) "Could not update after an interrupted installation"
    $recovered.Dispose()

    # A scanner may still hold a staged file when the queue forces a deferral.
    # Cleanup can warn, but it must not turn that commit into a failed release.
    $deferredDir = Join-Path $DataRoot "deferred"
    [void][IO.Directory]::CreateDirectory($deferredDir)
    $held = [IO.File]::Open((Join-Path $deferredDir "held.txt"), "CreateNew", "Write", "None")
    try {
        Remove-HubTree -Path $deferredDir -BestEffort
        try {
            Remove-HubTree -Path $deferredDir
            throw "Mandatory cleanup ignored a locked staging directory"
        } catch {
            if ($_.Exception.Message -notlike "Failed to clean *") { throw }
        }
    } finally { $held.Dispose() }
    Remove-HubTree -Path $deferredDir
    Assert-True (-not (Test-Path -LiteralPath $deferredDir)) "A subsequent attempt could not reclaim staging"

    New-TestRelease $appDir $old
    Start-ScheduledTask -TaskName "FullMagValid-Server"
    Assert-True (Wait-LocalHealth -Port $port -MaxSeconds 15 -ExpectedSha $old) "Fixture did not start"
    Assert-True (-not (Wait-LocalHealth -Port $port -MaxSeconds 1 -ExpectedSha $new)) "Accepted HTTP 200 from a different release"
    Assert-True (-not (Wait-LocalHealth -Port $port -MaxSeconds 1 -ExpectedSha $old -MinStartedMs ([DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()))) "Accepted the pre-swap process"

    if ($PreparedBuild) {
        & $nodeExe -e "require('node:fs').cpSync(process.argv[1],process.argv[2],{recursive:true})" $PreparedBuild $appNextDir
        if ($LASTEXITCODE) { throw "Copy of the test build failed" }
        Confirm-StagedHub -Path $appNextDir
        Reset-HubStagingPermissions -Path $appNextDir
        [IO.File]::WriteAllText((Join-Path $appNextDir ".hub-build.json"), (@{commit_sha=$new} | ConvertTo-Json))
    } else {
        New-TestRelease $appNextDir $new
    }
    # A legacy installer can still replace app without taking the deployment lock.
    $stampPath = Join-Path $appDir ".hub-build.json"
    [IO.File]::WriteAllText($stampPath, (@{commit_sha=$other} | ConvertTo-Json))
    $oldProcess = $script:child.Id
    $swapped = Switch-HubBuild -RootPath $DataRoot -Port $port -TargetSha $new -InstalledSha $old
    Assert-True (-not $swapped -and $script:child.Id -eq $oldProcess) "Overwrote a concurrent installation"
    Assert-True ((Read-JsonSafe $stampPath).commit_sha -eq $other) "Replaced the installer's stamp"
    [IO.File]::WriteAllText($stampPath, (@{commit_sha=$old;built_at="2026-12-12T10:15:00Z"} | ConvertTo-Json))
    $swapped = Switch-HubBuild -RootPath $DataRoot -Port $port -TargetSha $new -InstalledSha $old -InstalledBuiltAt "2026-12-12T08:00:00Z"
    Assert-True (-not $swapped -and $script:child.Id -eq $oldProcess) "Overwrote a rebuild of the same commit"
    [IO.File]::WriteAllText($stampPath, (@{commit_sha=$old} | ConvertTo-Json))

    # Work can arrive while npm builds the release. A deferred update must leave
    # both the current process and the staged release alone at the swap boundary.
    $queueDb = Join-Path $DataRoot "queue.sqlite"
    $settings = Join-Path $DataRoot "update-settings.json"
    $auto = @{AutoUpdateDb=$queueDb; SettingsPath=$settings}
    Write-Utf8NoBom $settings '{"auto_update_enabled":true,"auto_update_only_when_idle":true}'
    & $nodeExe --no-warnings -e "const db=new (require('node:sqlite').DatabaseSync)(process.argv[1]); db.exec('CREATE TABLE run_attempts (status TEXT)'); db.prepare('INSERT INTO run_attempts VALUES (?)').run('running'); db.close()" $queueDb
    Assert-True ($LASTEXITCODE -eq 0) "Queue setup failed"
    $oldProcess = $script:child.Id
    $swapped = Switch-HubBuild -RootPath $DataRoot -Port $port -TargetSha $new -InstalledSha $old @auto
    Assert-True ($script:child.Id -eq $oldProcess -and -not $swapped) "Automatic swap interrupted a busy Hub"
    Write-Utf8NoBom $settings '{"auto_update_enabled":false,"auto_update_only_when_idle":false}'
    Assert-True (-not (Test-HubAutoSwap @auto)) "Ignored an administrator disabling updates during the build"
    Write-Utf8NoBom $settings '{"auto_update_enabled":true,"auto_update_only_when_idle":false}'
    Assert-True (Test-HubAutoSwap @auto) "Ignored the configured opt-out of the idle guard"
    Write-Utf8NoBom $settings '{"auto_update_enabled":true}'
    Assert-True (-not (Test-HubAutoSwap @auto)) "Missing idle setting did not default to true"
    & $nodeExe --no-warnings -e "const db=new (require('node:sqlite').DatabaseSync)(process.argv[1]); db.exec('DELETE FROM run_attempts'); db.close()" $queueDb
    Assert-True ($LASTEXITCODE -eq 0) "Queue cleanup failed"
    $swapped = Switch-HubBuild -RootPath $DataRoot -Port $port -TargetSha $new -InstalledSha $old @auto
    Assert-True ($swapped -eq $true) "Idle update was not resumed"
    Assert-True ($script:proxyRequests -gt 0) "Swap skipped HTTPS verification"
    Assert-True (Wait-LocalHealth -Port $port -MaxSeconds 5 -ExpectedSha $new) "Swapped build failed"
    if ($PreparedBuild) {
        $database = Join-Path $DataRoot "data\hub.sqlite"
        Assert-True (Test-Path -LiteralPath $database) "The real API did not open its isolated database"
        $snapshot = Join-Path $DataRoot "pre-update's backup.sqlite"
        New-HubBackup -Source $database -Destination $snapshot -Staging $stagingDir
        Assert-True (Test-Path -LiteralPath $snapshot) "Online backup failed"
        Assert-True (-not (Test-Path -LiteralPath "$snapshot-wal")) "Snapshot needs an external WAL file"
    }

    # A slow online backup must block the switch before even retiring app-prev.
    & {
        $currentPid = $script:child.Id
        $updateClock = @{ Elapsed = [TimeSpan]::FromMinutes(30) }
        try {
            Switch-HubBuild -RootPath $DataRoot -Port $port -TargetSha $other -InstalledSha $new -BackupElapsed $slowBackup
            throw "Swapped with insufficient time after an eight-minute backup"
        } catch {
            if ($_.Exception.Message -notmatch "34 min") { throw }
        }
        Assert-True ($script:child.Id -eq $currentPid -and -not $script:child.HasExited) "Stopped the live Hub"
        Assert-True ((Read-JsonSafe (Join-Path $appPrevDir ".hub-build.json")).commit_sha -eq $old) "Lost app-prev"
    }

    # Simulate the legacy installation's absolute workspace junction into what is now the live app.
    [void](New-Item -ItemType Junction -Path (Join-Path $appPrevDir "old-link") -Target (Join-Path $appDir "portal"))
    New-TestRelease $appNextDir $other

    # A slow HTTPS check must never restart the proxy, stop the live server or
    # retire its rollback copy. An operator can also opt out during that check.
    & {
        $currentPid = $script:child.Id
        function Repair-CaddyWorkingDirectory { throw "Tried to repair Caddy before validating the live Hub" }
        function Restart-HubCaddy { $script:restartedDuringProbe = $true }
        function Wait-HubHealth([uri]$Uri, [int]$MaxSeconds, [string]$ExpectedSha, $NotBefore, $MatchStartedAt) {
            Assert-True ($ExpectedSha -eq $new -and $MaxSeconds -ge 60) "Wrong pre-swap probe"
            if ($Uri.Scheme -eq 'http') { return [DateTimeOffset]::UtcNow }
            if ($disableDuringProbe) {
                Write-Utf8NoBom $settings '{"auto_update_enabled":false}'
                return $MatchStartedAt
            }
            return $null
        }
        $disableDuringProbe = $false
        $script:restartedDuringProbe = $false
        try {
            Switch-HubBuild -RootPath $DataRoot -Port $port -TargetSha $other -InstalledSha $new @auto
            throw "Accepted an unverified proxy"
        } catch {
            if ($_.Exception.Message -notmatch "Cannot verify the current Hub") { throw }
        }
        Assert-True (-not $script:restartedDuringProbe) "Restarted Caddy before the swap"
        $disableDuringProbe = $true
        $swapped = Switch-HubBuild -RootPath $DataRoot -Port $port -TargetSha $other -InstalledSha $new @auto
        Assert-True (-not $swapped) "Ignored settings changed during the pre-swap probe"
        Assert-True ($script:child.Id -eq $currentPid -and -not $script:child.HasExited) "Stopped the live Hub"
        Assert-True ((Read-JsonSafe (Join-Path $appPrevDir ".hub-build.json")).commit_sha -eq $old) "Lost the previous release"
        Assert-True ((Read-JsonSafe (Join-Path $appNextDir ".hub-build.json")).commit_sha -eq $other) "Lost the staged release"
    }
    $script:proxyRequests = 0
    $script:failStart = $true
    try {
        Switch-HubBuild -RootPath $DataRoot -Port $port -TargetSha $other -InstalledSha $new
        throw "Accepted an unsuccessful server start"
    } catch {
        if ($_.Exception.Message -notmatch "Simulated scheduler failure") { throw }
    }
    Assert-True $script:RollbackVerified "The previous build was not restored"
    Assert-True ($script:proxyRequests -ge 2) "Previous release or rollback skipped HTTPS verification"
    Assert-True (Wait-LocalHealth -Port $port -MaxSeconds 5 -ExpectedSha $new) "Rollback did not restore the expected server"
    Stop-HubServerProcess -RootPath $DataRoot
    Move-Item -LiteralPath $appDir -Destination $appPrevDir
    Restore-InterruptedHub -RootPath $DataRoot -Port $port
    Assert-True (Wait-LocalHealth -Port $port -MaxSeconds 5 -ExpectedSha $new) "Interrupted swap lost its only release"

    # A kill after both moves can leave an unverified stamp and no running server.
    Stop-HubServerProcess -RootPath $DataRoot
    Move-Item -LiteralPath $appDir -Destination $appPrevDir
    New-TestRelease $appDir $other
    $failedPath = Join-Path $stagingDir ("app-failed-" + $other.Substring(0, 10))
    [IO.File]::WriteAllText((Join-Path $failedPath "keep.txt"), "previous failure")
    $backupsDir = Join-Path $dataDir "backups"
    [void][IO.Directory]::CreateDirectory($backupsDir)
    $snapshot = Join-Path $backupsDir "pre-update-20261214-164333-cccccccccc.sqlite"
    $restoreDb = Join-Path $dataDir "restore.sqlite"
    $statusPath = Join-Path $dataDir "update-status.json"
    $interrupted = @{ state="verifying"; target_sha=$other; backup_path=$snapshot } | ConvertTo-Json
    Write-Utf8NoBom $statusPath $interrupted

    & {
        $script:normalCheck = $false
        function Save-UpdateStatus([string]$State) { $script:normalCheck = $State -eq "checking" }
        Assert-True (-not (Initialize-HubUpdateStatus $queued) -and $script:normalCheck) "New request lost its checking state"
        $script:normalCheck = $false
        $mismatch = Read-JsonSafe $statusPath
        $mismatch.target_sha = $new
        try {
            Initialize-HubUpdateStatus $mismatch
            throw "Accepted an unrelated snapshot"
        } catch {
            if ($_.Exception.Message -notmatch "matching backup") { throw }
        }
        Assert-True (-not $script:normalCheck) "Discarded an incomplete recovery"
    }
    # A missing snapshot must not silently pair the old app with a migrated database.
    try {
        Restore-InterruptedHub -RootPath $DataRoot -Port $port -InterruptedTarget $other -BackupFile $snapshot -DbPath $restoreDb
        throw "Accepted an interrupted deployment without its SQLite snapshot"
    } catch {
        if ($_.Exception.Message -notmatch "missing or empty") { throw }
    }
    Assert-True ((Read-JsonSafe (Join-Path $appDir ".hub-build.json")).commit_sha -eq $other) "Moved the unverified app"
    Assert-True ((Read-JsonSafe (Join-Path $appPrevDir ".hub-build.json")).commit_sha -eq $new) "Lost the previous release"

    New-HubBackup -Source $queueDb -Destination $snapshot -Staging $stagingDir
    Write-Utf8NoBom $restoreDb "partial migration"
    foreach ($suffix in @("-wal", "-shm", ".server.lock")) { Write-Utf8NoBom "$restoreDb$suffix" "stale" }
    # An interrupted process can leave files behind when its PID is reused.
    foreach ($suffix in @("", "-wal", "-shm", "-journal")) {
        $otherFile = "$restoreDb.rollback-tmp-$PID$suffix"
        Write-Utf8NoBom $otherFile "previous restore"
        try {
            Restore-PreUpdateSqliteDatabase -BackupPath $snapshot -DbPath $restoreDb
            throw "Reused a rollback file"
        } catch {
            if ($_.Exception.Message -notmatch "occupied rollback path") { throw }
        }
        Assert-True ([IO.File]::ReadAllText($otherFile) -eq "previous restore") "Overwrote previous recovery data"
        Assert-True ([IO.File]::ReadAllText($restoreDb) -eq "partial migration") "Moved a stale rollback file"
        [IO.File]::Delete($otherFile)
    }

    # Reject a readable database with a CHECK violation before removing the
    # installed database or any of its sidecars. Do not edit the recovery source.
    $badCopy = Join-Path $dataDir "bad-copy.sqlite"
    & $nodeExe --no-warnings -e "const d=new (require('node:sqlite').DatabaseSync)(process.argv[1]); d.exec('CREATE TABLE sample (n INTEGER CHECK (n > 0)); PRAGMA ignore_check_constraints=ON; INSERT INTO sample VALUES (0)'); d.close()" $badCopy
    Assert-True ($LASTEXITCODE -eq 0) "Invalid database fixture failed"
    $badHash = (Get-FileHash $badCopy).Hash
    try {
        Restore-PreUpdateSqliteDatabase -BackupPath $badCopy -DbPath $restoreDb
        throw "Accepted an invalid CHECK in the rollback copy"
    } catch {
        if ($_.Exception.Message -notmatch "integrity_check failed.*CHECK constraint failed") { throw }
    }
    Assert-True ((Get-FileHash $badCopy).Hash -eq $badHash) "Modified the recovery source"
    Assert-True ([IO.File]::ReadAllText($restoreDb) -eq "partial migration") "Overwrote the installed database"
    foreach ($suffix in @("-wal", "-shm", ".server.lock")) {
        Assert-True ([IO.File]::ReadAllText("$restoreDb$suffix") -eq "stale") "Removed a sidecar before validation"
    }
    Assert-True (-not (Test-Path -LiteralPath "$restoreDb.rollback-tmp-$PID")) "Retained an invalid staging file"

    & {
        function Save-UpdateStatus { throw "Overwrote recovery information before verifying the restored Hub" }
        foreach ($attempt in 1, 2) {
            $script:TargetSha = $null
            $script:BackupPath = $null
            $recovering = Initialize-HubUpdateStatus (Read-JsonSafe $statusPath)
            Assert-True ($recovering -and $script:TargetSha -eq $other -and $script:BackupPath -eq $snapshot) "Lost recovery information"
            Assert-True ([IO.File]::ReadAllText($statusPath) -ceq $interrupted) "Modified the recovery marker"
        }
    }
    try {
        Restore-InterruptedHub -RootPath $DataRoot -Port $port -InterruptedTarget $script:TargetSha -BackupFile $script:BackupPath -DbPath $restoreDb
        throw "Did not flag an interrupted deployment"
    } catch {
        if ($_.Exception.Message -notmatch "interrupted swap") { throw }
    }
    Assert-True $script:RollbackVerified "Unverified restoration"
    Assert-True ((Get-FileHash $restoreDb).Hash -eq (Get-FileHash $snapshot).Hash) "Restored a different SQLite snapshot"
    foreach ($suffix in @("-wal", "-shm", ".server.lock")) {
        Assert-True (-not (Test-Path -LiteralPath "$restoreDb$suffix")) "Stale SQLite file after restore"
    }
    Assert-True (Test-Path -LiteralPath (Join-Path $failedPath "keep.txt")) "Removed diagnostics from a previous failure"
    Assert-True (Wait-LocalHealth -Port $port -MaxSeconds 5 -ExpectedSha $new) "Stopped candidate was marked up to date"

    # A running but incorrect candidate must take the same recovery path as a failed start.
    New-TestRelease $appNextDir $old
    & {
        $realWait = ${function:Wait-HubHealth}
        function Wait-HubHealth([uri]$Uri, [int]$MaxSeconds, [string]$ExpectedSha, $NotBefore, $MatchStartedAt) {
            if ($null -ne $NotBefore) {
                Assert-True ($MaxSeconds -eq 180) "Cold API startup lost its migration budget"
                if ($ExpectedSha -eq $other) { $MaxSeconds = 2 }
            }
            if ($Uri.Scheme -eq "https") {
                Assert-True ($MaxSeconds -eq 30 -and $null -ne $MatchStartedAt) "Unexpected HTTPS budget or identity"
            }
            return & $realWait -Uri $Uri -MaxSeconds $MaxSeconds -ExpectedSha $ExpectedSha -NotBefore $NotBefore -MatchStartedAt $MatchStartedAt
        }
        try {
            Switch-HubBuild -RootPath $DataRoot -Port $port -TargetSha $other -InstalledSha $new
            throw "Accepted an incorrect Hub version"
        } catch {
            if ($_.Exception.Message -notmatch "healthcheck") { throw }
        }
    }
    Assert-True $script:RollbackVerified "Incorrect release did not roll back"
    Assert-True (Wait-LocalHealth -Port $port -MaxSeconds 5 -ExpectedSha $new) "Incorrect release survived rollback"

    # Validate Resolve-HubDepsRoot defaults, safety boundaries, and ReparsePoint rejection.
    $defaultDeps = Resolve-HubDepsRoot -RootPath $DataRoot -EnvMap @{}
    Assert-True ($defaultDeps -eq (Join-Path $DataRoot "deps")) "Default deps root mismatch"
    $customDeps = Resolve-HubDepsRoot -RootPath $DataRoot -EnvMap @{ FULLMAGVALID_DEPS_ROOT = "C:\FullMagValid-Deps\" }
    Assert-True ($customDeps -eq "C:\FullMagValid-Deps") "Custom deps root was not normalized"
    $parentOfDataRoot = Split-Path -Parent $DataRoot
    foreach ($badPath in @("relative\deps", "F:\", "C:\", $parentOfDataRoot, (Join-Path $DataRoot "app\deps"), (Join-Path $DataRoot "staging"), (Join-Path $DataRoot "data"), $DataRoot)) {
        try {
            [void](Resolve-HubDepsRoot -RootPath $DataRoot -EnvMap @{ FULLMAGVALID_DEPS_ROOT = $badPath })
            throw "Accepted unsafe FULLMAGVALID_DEPS_ROOT: $badPath"
        } catch {
            if ($_.Exception.Message -notmatch "FULLMAGVALID_DEPS_ROOT") { throw }
        }
    }
    $junctionDeps = Join-Path $DataRoot "deps-junction"
    $junctionTarget = Join-Path $DataRoot "deps-target"
    [void][IO.Directory]::CreateDirectory($junctionTarget)
    & $nodeExe -e "require('node:fs').symlinkSync(process.argv[1], process.argv[2], 'junction')" $junctionTarget $junctionDeps
    if ($LASTEXITCODE) { throw "Failed to create test junction for Ensure-SecureHubDepsRoot" }
    try {
        Ensure-SecureHubDepsRoot -DepsRoot $junctionDeps -RootPath $DataRoot
        throw "Accepted ReparsePoint as FULLMAGVALID_DEPS_ROOT"
    } catch {
        if ($_.Exception.Message -notmatch "real directory") { throw }
    }
    $jsonOut = Invoke-HubNodeJson -Arguments @("-e", "process.stderr.write('noise on stderr\n'); process.stdout.write(JSON.stringify({ ok: true, path: process.argv[1] }))", $DataRoot) -FailureMessage "Invoke-HubNodeJson failed"
    Assert-True ([bool]$jsonOut.ok -and $jsonOut.path -eq $DataRoot) "Invoke-HubNodeJson lost stdout or spaces in path"

    Write-Host "PASS: Windows Hub swap, health, lock ownership, deps cache, junction cleanup and rollback"
} finally {
    Stop-HubServerProcess -RootPath $DataRoot
    & $nodeExe -e "require('node:fs').rmSync(process.argv[1],{recursive:true,force:true,maxRetries:5})" $DataRoot
    if ($LASTEXITCODE) { throw "Test cleanup failed" }
}
