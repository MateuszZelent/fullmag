#Requires -RunAsAdministrator
<#
.SYNOPSIS
  Migrates SQLite database and artifacts from the running Docker TestLab portal container to native Windows F:\FullMagValid.
.DESCRIPTION
  - Performs an online, WAL-safe VACUUM INTO snapshot inside the running Docker container
  - Copies the snapshot into F:\FullMagValid\data\fullmagvalid.sqlite (backing up any existing DB first)
  - Copies /var/lib/testlab/artifacts into F:\FullMagValid\artifacts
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

Write-Step "1/5 Verifying Docker container '$PortalContainer' and Windows Node.js"
$dockerCmd = Get-Command docker.exe -ErrorAction SilentlyContinue
if (-not $dockerCmd) { throw "docker.exe not found in PATH." }
$nodeCmd = Get-Command node.exe -ErrorAction SilentlyContinue
if (-not $nodeCmd) { throw "node.exe not found in PATH." }

$running = (& $dockerCmd.Source inspect -f "{{.State.Running}}" $PortalContainer 2>$null).Trim()
if ($running -ne "true") {
    throw "Container '$PortalContainer' is not running. Start it before migration or skip migration for a fresh database."
}

$dataDir = Join-Path $DataRoot "data"
$artifactsDir = Join-Path $DataRoot "artifacts"
New-Item -ItemType Directory -Path $dataDir -Force | Out-Null
New-Item -ItemType Directory -Path $artifactsDir -Force | Out-Null

$targetDb = Join-Path $dataDir "fullmagvalid.sqlite"
if (Test-Path $targetDb) {
    $stamp = Get-Date -Format "yyyyMMdd-HHmmss"
    $backupPath = "$targetDb.bak-$stamp"
    Copy-Item -LiteralPath $targetDb -Destination $backupPath -Force
    Write-Host "Existing database backed up to: $backupPath"
}

Write-Step "2/5 Taking online WAL-safe SQLite snapshot (VACUUM INTO) inside $PortalContainer"
$snapshotJs = @'
import { DatabaseSync } from 'node:sqlite';
import { rmSync } from 'node:fs';
rmSync('/tmp/fullmagvalid-migrate.sqlite', { force: true });
const db = new DatabaseSync('/var/lib/testlab/db/testlab.sqlite');
db.exec('PRAGMA wal_checkpoint(TRUNCATE);');
db.exec("VACUUM INTO '/tmp/fullmagvalid-migrate.sqlite';");
const sc = db.prepare('SELECT COUNT(*) AS n FROM scenarios').get();
const runs = db.prepare('SELECT COUNT(*) AS n FROM lab_runs').get();
console.log(JSON.stringify({ scenarios: sc.n, runs: runs.n }));
db.close();
'@
$srcSummaryRaw = ($snapshotJs | & $dockerCmd.Source exec -i $PortalContainer node --input-type=module -).Trim()
if ($LASTEXITCODE -ne 0) {
    throw "Failed to create SQLite snapshot inside $PortalContainer."
}
$srcSummary = $srcSummaryRaw | ConvertFrom-Json
Write-Host "Source container counts: scenarios=$($srcSummary.scenarios), runs=$($srcSummary.runs)"

Write-Step "3/5 Copying database and artifacts into $DataRoot"
& $dockerCmd.Source cp "${PortalContainer}:/tmp/fullmagvalid-migrate.sqlite" $targetDb
if ($LASTEXITCODE -ne 0) { throw "docker cp database failed." }
& $dockerCmd.Source exec $PortalContainer rm -f /tmp/fullmagvalid-migrate.sqlite | Out-Null

& $dockerCmd.Source cp "${PortalContainer}:/var/lib/testlab/artifacts/." $artifactsDir
if ($LASTEXITCODE -ne 0) { throw "docker cp artifacts failed." }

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
    $dstSummaryRaw = ($verifyJs | & $nodeCmd.Source --input-type=module -).Trim()
} finally {
    $env:FMV_VERIFY_DB = $prevVerifyDb
}
if ($LASTEXITCODE -ne 0) { throw "Integrity check failed on $targetDb." }
$dstSummary = $dstSummaryRaw | ConvertFrom-Json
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
    & $dockerCmd.Source stop $PortalContainer | Out-Null
    Write-Host "Stopped '$PortalContainer'. Port 127.0.0.1:4180 is now free for install-hub.ps1." -ForegroundColor Green
} else {
    Write-Host "Keeping '$PortalContainer' running (-KeepLegacyRunning specified)."
}
