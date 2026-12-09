#Requires -RunAsAdministrator
<#
.SYNOPSIS
  Migrates SQLite database and artifacts from the running Docker TestLab portal container to native Windows F:\FullMagValid.
.DESCRIPTION
  - Stops FullMagValid-Server scheduled task (if installed) before touching target SQLite files
  - Backs up and removes any existing fullmagvalid.sqlite plus -wal/-shm sidecars to prevent WAL corruption
  - Performs an online, WAL-safe VACUUM INTO snapshot (with busy_timeout=10000) inside the Docker container
  - Copies database and artifacts into F:\FullMagValid\
  - Runs PRAGMA integrity_check and scenario count verification using native Windows node:sqlite
  - Stops the legacy Docker portal container to free 127.0.0.1:4180 (while keeping its Docker volume intact as rollback)
#>
[CmdletBinding()]
param(
    [string]$DataRoot = "F:\FullMagValid",
    [string]$PortalContainer = "testlab-portal-1",
    [switch]$KeepLegacyRunning
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

function Write-Step([string]$Msg) {
    Write-Host ""
    Write-Host "==> $Msg" -ForegroundColor Cyan
}

function Invoke-NativeCapture([scriptblock]$Command) {
    $prevPref = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        $lines = & $Command 2>&1
        $code = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $prevPref
    }
    return @{
        ExitCode = $code
        Output   = (($lines | ForEach-Object { [string]$_ }) -join "`n").Trim()
    }
}

Write-Step "1/5 Verifying Docker container '$PortalContainer' and Windows Node.js"
$dockerCmd = Get-Command docker.exe -ErrorAction SilentlyContinue
if (-not $dockerCmd) { throw "docker.exe not found in PATH." }
$nodeCmd = Get-Command node.exe -ErrorAction SilentlyContinue
if (-not $nodeCmd) { throw "node.exe not found in PATH." }

$inspect = Invoke-NativeCapture { & $dockerCmd.Source inspect -f "{{.State.Running}}" $PortalContainer }
if ($inspect.ExitCode -ne 0 -or $inspect.Output -ne "true") {
    throw "Container '$PortalContainer' is not running. Start it before migration or skip migration for a fresh database."
}

# Stop native Windows FullMagValid-Server if already installed so SQLite files are never overwritten live.
$existingTask = Get-ScheduledTask -TaskName "FullMagValid-Server" -ErrorAction SilentlyContinue
if ($existingTask) {
    Write-Host "Stopping existing FullMagValid-Server task before database replacement..."
    Stop-ScheduledTask -TaskName "FullMagValid-Server" -ErrorAction SilentlyContinue
    Start-Sleep -Seconds 2
}

$DataRoot = $DataRoot.TrimEnd("\")
$dataDir = Join-Path $DataRoot "data"
$artifactsDir = Join-Path $DataRoot "artifacts"
New-Item -ItemType Directory -Path $dataDir -Force | Out-Null
New-Item -ItemType Directory -Path $artifactsDir -Force | Out-Null

$targetDb = Join-Path $dataDir "fullmagvalid.sqlite"
$stamp = Get-Date -Format "yyyyMMdd-HHmmss"
if (Test-Path -LiteralPath $targetDb) {
    $backupPath = "$targetDb.bak-$stamp"
    Copy-Item -LiteralPath $targetDb -Destination $backupPath -Force
    Write-Host "Existing database backed up to: $backupPath"
}
# Always remove stale WAL/SHM sidecar files before replacing the main SQLite database file!
foreach ($sidecar in @("$targetDb-wal", "$targetDb-shm")) {
    if (Test-Path -LiteralPath $sidecar) {
        Copy-Item -LiteralPath $sidecar -Destination "$sidecar.bak-$stamp" -Force
        Remove-Item -LiteralPath $sidecar -Force
        Write-Host "Cleared stale SQLite sidecar: $sidecar"
    }
}

Write-Step "2/5 Taking online WAL-safe SQLite snapshot (VACUUM INTO) inside $PortalContainer"
$snapshotJs = @'
import { DatabaseSync } from 'node:sqlite';
import { rmSync } from 'node:fs';
rmSync('/tmp/fullmagvalid-migrate.sqlite', { force: true });
const db = new DatabaseSync('/var/lib/testlab/db/testlab.sqlite');
db.exec('PRAGMA busy_timeout = 10000;');
db.exec('PRAGMA wal_checkpoint(TRUNCATE);');
db.exec("VACUUM INTO '/tmp/fullmagvalid-migrate.sqlite';");
const sc = db.prepare('SELECT COUNT(*) AS n FROM scenarios').get();
const runs = db.prepare('SELECT COUNT(*) AS n FROM lab_runs').get();
console.log(JSON.stringify({ scenarios: sc.n, runs: runs.n }));
db.close();
'@
$snapRes = Invoke-NativeCapture {
    $snapshotJs | & $dockerCmd.Source exec -i $PortalContainer node --no-warnings --input-type=module -
}
if ($snapRes.ExitCode -ne 0) {
    throw "Failed to create SQLite snapshot inside ${PortalContainer}: $($snapRes.Output)"
}
$srcSummary = ($snapRes.Output -split "`n")[-1].Trim() | ConvertFrom-Json
Write-Host "Source container counts: scenarios=$($srcSummary.scenarios), runs=$($srcSummary.runs)"

Write-Step "3/5 Copying database and artifacts into $DataRoot"
$cpDb = Invoke-NativeCapture { & $dockerCmd.Source cp "${PortalContainer}:/tmp/fullmagvalid-migrate.sqlite" $targetDb }
if ($cpDb.ExitCode -ne 0) { throw "docker cp database failed: $($cpDb.Output)" }
Invoke-NativeCapture { & $dockerCmd.Source exec $PortalContainer rm -f /tmp/fullmagvalid-migrate.sqlite } | Out-Null

$cpArt = Invoke-NativeCapture { & $dockerCmd.Source cp "${PortalContainer}:/var/lib/testlab/artifacts/." $artifactsDir }
if ($cpArt.ExitCode -ne 0) { throw "docker cp artifacts failed: $($cpArt.Output)" }

Write-Step "4/5 Verifying migrated SQLite integrity on Windows"
$verifyJs = @'
import { DatabaseSync } from 'node:sqlite';
const db = new DatabaseSync(process.env.FMV_VERIFY_DB, { readOnly: true });
const chk = db.prepare('PRAGMA integrity_check').get();
const sc = db.prepare('SELECT COUNT(*) AS n FROM scenarios').get();
const runs = db.prepare('SELECT COUNT(*) AS n FROM lab_runs').get();
console.log(JSON.stringify({ integrity: Object.values(chk)[0], scenarios: sc.n, runs: runs.n }));
db.close();
'@
$prevVerifyDb = $env:FMV_VERIFY_DB
$env:FMV_VERIFY_DB = $targetDb
try {
    $verRes = Invoke-NativeCapture {
        $verifyJs | & $nodeCmd.Source --no-warnings --input-type=module -
    }
} finally {
    $env:FMV_VERIFY_DB = $prevVerifyDb
}
if ($verRes.ExitCode -ne 0) { throw "Integrity check failed on ${targetDb}: $($verRes.Output)" }
$dstSummary = ($verRes.Output -split "`n")[-1].Trim() | ConvertFrom-Json
if ($dstSummary.integrity -ne "ok") {
    throw "SQLite integrity_check failed: $($dstSummary.integrity)"
}
if ($dstSummary.scenarios -ne $srcSummary.scenarios) {
    throw "Scenario count mismatch: source=$($srcSummary.scenarios), target=$($dstSummary.scenarios)"
}
Write-Host "Verified migrated DB: integrity=ok, scenarios=$($dstSummary.scenarios), runs=$($dstSummary.runs)" -ForegroundColor Green

Write-Step "5/5 Finalizing legacy container state"
if (-not $KeepLegacyRunning) {
    Write-Host "Stopping legacy container '$PortalContainer' (Docker volumes remain untouched as backup)..."
    $stopRes = Invoke-NativeCapture { & $dockerCmd.Source stop $PortalContainer }
    if ($stopRes.ExitCode -ne 0) { throw "Failed to stop ${PortalContainer}: $($stopRes.Output)" }
    Write-Host "Stopped '$PortalContainer'. Port 127.0.0.1:4180 is now free for install-hub.ps1." -ForegroundColor Green
} else {
    Write-Host "Keeping '$PortalContainer' running (-KeepLegacyRunning specified)."
}
