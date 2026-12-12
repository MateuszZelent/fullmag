# Exercises the updater's PowerShell with a mocked scheduler and no live Hub.
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$tokens = $null
$errors = $null
$ast = [System.Management.Automation.Language.Parser]::ParseFile(
    (Join-Path $PSScriptRoot 'update-hub.ps1'), [ref]$tokens, [ref]$errors)
if ($errors.Count -ne 0) { throw ($errors -join "`n") }

foreach ($name in @('Get-HubHttpsHealthUri', 'Wait-HubHttpsHealth', 'Restart-HubCaddy', 'Confirm-HubReadiness')) {
    $def = $ast.Find({
        param($node)
        $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq $name
    }, $true)
    if (-not $def) { throw "Missing updater function: $name" }
    . ([scriptblock]::Create($def.Extent.Text))
}

$script:LocalHealthy = $true
$script:ProxyHealthy = $false
$script:RestartFails = $true
$script:RestartCalls = 0
$script:Requests = @()
function Write-UpdaterLog([string]$Message) {}
function Wait-LocalHealth([int]$Port, [int]$MaxSeconds) { return $script:LocalHealthy }
function Start-Sleep { param([int]$Seconds) }
function Get-ScheduledTask { param([string]$TaskName) @{ State = 'Ready' } }
function Get-CimInstance { param([string]$ClassName) }
function Start-ScheduledTask {
    param([string]$TaskName)
    if ($TaskName -ne 'FullMagValid-Caddy') { throw "Unexpected task: $TaskName" }
    $script:RestartCalls++
    if ($script:RestartFails) { throw 'injected Caddy start failure' }
    $script:ProxyHealthy = $true
}
function Invoke-WebRequest {
    param([uri]$Uri, [switch]$UseBasicParsing, [int]$TimeoutSec, [int]$MaximumRedirection)
    if ($MaximumRedirection -ne 0) { throw 'Unexpected redirect policy' }
    $script:Requests += $Uri.AbsoluteUri
    if (-not $script:ProxyHealthy) { throw 'injected HTTPS connection failure' }
    return @{ StatusCode = 200 }
}

$tmpRoot = Join-Path ([System.IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString())
try {
    $config = New-Item -ItemType Directory -Force -Path (Join-Path $tmpRoot 'config')
    $caddyfile = Join-Path $config.FullName 'Caddyfile'
    Set-Content -LiteralPath $caddyfile -Value @'
{
    admin 127.0.0.1:2019
}
https://hub.example.org:8443 {
    reverse_proxy 127.0.0.1:4180
}
'@
    $uri = Get-HubHttpsHealthUri -RootPath $tmpRoot
    if ($uri.AbsoluteUri -ne 'https://hub.example.org:8443/api/health') { throw "Unexpected URL: $uri" }

    if (Confirm-HubReadiness -RootPath $tmpRoot -InternalPort 4180 -HttpsUri $uri -MaxSeconds 1) {
        throw 'Loopback 200 must not imply readiness after a proxy start failure'
    }
    if ($script:RestartCalls -ne 1) { throw 'Expected one bounded Caddy restart attempt' }

    # Same SHA and an already-rendered wrapper: recovery depends on live HTTPS,
    # not a new wrapper edit or an app replacement.
    $script:RestartFails = $false
    if (-not (Confirm-HubReadiness -RootPath $tmpRoot -InternalPort 4180 -HttpsUri $uri -MaxSeconds 1)) {
        throw 'Retry should recover HTTPS with the existing app'
    }
    if ($script:RestartCalls -ne 2) { throw 'Expected proxy reconciliation on retry' }

    if (-not (Confirm-HubReadiness -RootPath $tmpRoot -InternalPort 4180 -HttpsUri $uri -MaxSeconds 1)) {
        throw 'Healthy Hub should pass'
    }
    if ($script:RestartCalls -ne 2) { throw 'Do not restart a working proxy' }

    $script:LocalHealthy = $false
    if (Confirm-HubReadiness -RootPath $tmpRoot -InternalPort 4180 -HttpsUri $uri -MaxSeconds 1) {
        throw 'HTTPS alone must not qualify a failed local API'
    }
    if ($script:RestartCalls -ne 2) { throw 'Do not restart the proxy for an API fault' }
    if ($script:Requests.Count -lt 4 -or @($script:Requests | Where-Object { $_ -ne $uri.AbsoluteUri }).Count) {
        throw 'The probe must use the configured Caddy host, port and path'
    }

    Set-Content -LiteralPath $caddyfile -Value 'http://hub.example.org:8443 {'
    $invalidRejected = $false
    try { Get-HubHttpsHealthUri -RootPath $tmpRoot } catch { $invalidRejected = $true }
    if (-not $invalidRejected) { throw 'No fallback to an insecure or guessed endpoint' }
} finally {
    if (Test-Path -LiteralPath $tmpRoot) { Remove-Item -Recurse -Force -LiteralPath $tmpRoot }
}
# Check the actual success branches are wired to the tested readiness gate.
$main = $ast.EndBlock.Extent.Text
if ($main -notmatch '(?s)if \(-not \$Force -and \$installedSha -and \(\$installedSha -eq \$targetSha\)\) \{\s+Repair-CaddyWorkingDirectory[^\r\n]+\s+if \(-not \(Confirm-HubReadiness[^\r\n]+\)\) \{[^}]+\}\s+[^\r\n]+\s+[^\r\n]+\s+Save-UpdateStatus -State "up_to_date"') {
    throw 'The same-SHA path must reconcile Caddy and check both endpoints before success'
}
if ($main -notmatch '(?s)\$healthy = Confirm-HubReadiness[^\r\n]+\s+if \(\$healthy\) \{[^}]+Save-UpdateStatus -State "succeeded"') {
    throw 'The swap path must pass the same readiness gate before success'
}
Write-Host 'PASS: Hub dual readiness, failed Caddy start, same-SHA retry and configured HTTPS URL.'
