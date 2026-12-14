# Exercises the updater's PowerShell with a mocked scheduler and no live Hub.
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$tokens = $null
$errors = $null
$ast = [System.Management.Automation.Language.Parser]::ParseFile(
    (Join-Path $PSScriptRoot 'update-hub.ps1'), [ref]$tokens, [ref]$errors)
if ($errors.Count -ne 0) { throw ($errors -join "`n") }

foreach ($name in @('Test-HubCommandPath', 'Assert-HubTask', 'Get-HubHttpsHealthUri', 'Wait-HubHealth', 'Restart-HubCaddy', 'Confirm-HubReadiness')) {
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
$script:SlowProxy = $false
$script:SlowProxyAttempts = 0
$script:Requests = @()
$script:Sha = "a" * 40
$script:StartedAt = "2026-12-12T07:25:00.123Z"
$script:ProxyBodyOverride = $null
function Write-UpdaterLog([string]$Message) {}
function Get-ScheduledTask {
    param([string]$TaskName, [string]$TaskPath)
    if ($TaskName -ne 'FullMagValid-Caddy' -or $TaskPath -ne '\') { throw "Unexpected task: $TaskName" }
    $wrapper = Join-Path $tmpRoot "bin\run-caddy.ps1"
    @{ State = 'Ready'; Actions = @(@{Arguments = '-File "' + $wrapper + '"'}) }
}
function Get-CimInstance { param([string]$ClassName) }
function Start-ScheduledTask {
    param([string]$TaskName, [string]$TaskPath)
    if ($TaskPath -ne '\' -or $TaskName -ne 'FullMagValid-Caddy') { throw "Unexpected task: $TaskName" }
    $script:RestartCalls++
    if ($script:RestartFails) { throw 'injected Caddy start failure' }
    $script:ProxyHealthy = $true
}
function Invoke-HubHealthRequest {
    param([uri]$Uri, [int]$TimeoutMs)
    if ($TimeoutMs -lt 1 -or $TimeoutMs -gt 10000) { throw 'Unexpected probe timeout' }
    if ($Uri.Scheme -eq 'https' -and $script:SlowProxy) {
        $script:SlowProxyAttempts++
        if ($script:SlowProxyAttempts -eq 1 -or $TimeoutMs -lt 6000) { throw 'injected slow TLS response' }
    }
    $script:Requests += $Uri.AbsoluteUri
    if ($Uri.Scheme -eq 'https' -and -not $script:ProxyHealthy) { throw 'injected HTTPS connection failure' }
    if ($Uri.Scheme -eq 'http' -and -not $script:LocalHealthy) { throw 'injected loopback failure' }
    $body = if ($Uri.Scheme -eq 'https' -and $null -ne $script:ProxyBodyOverride) {
        $script:ProxyBodyOverride
    } else {
        @{ service = 'fullmagvalid-portal'; status = 'ok'; hub_commit_sha = $script:Sha; started_at = $script:StartedAt } | ConvertTo-Json -Compress
    }
    return $body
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

    if (Confirm-HubReadiness -RootPath $tmpRoot -InternalPort 4180 -HttpsUri $uri -MaxSeconds 1 -ExpectedSha $script:Sha) {
        throw 'Loopback 200 must not imply readiness after a proxy start failure'
    }
    if ($script:RestartCalls -ne 1) { throw 'Expected one bounded Caddy restart attempt' }

    # Same SHA and an already-rendered wrapper: recovery depends on live HTTPS,
    # not a new wrapper edit or an app replacement.
    $script:RestartFails = $false
    if (-not (Confirm-HubReadiness -RootPath $tmpRoot -InternalPort 4180 -HttpsUri $uri -MaxSeconds 1 -ExpectedSha $script:Sha)) {
        throw 'Retry should recover HTTPS with the existing app'
    }
    if ($script:RestartCalls -ne 2) { throw 'Expected proxy reconciliation on retry' }

    if (-not (Confirm-HubReadiness -RootPath $tmpRoot -InternalPort 4180 -HttpsUri $uri -MaxSeconds 1 -ExpectedSha $script:Sha)) {
        throw 'Healthy Hub should pass'
    }
    if ($script:RestartCalls -ne 2) { throw 'Do not restart a working proxy' }

    # The release is still serving requests. Probing before retiring app-prev
    # must leave even an unresponsive proxy alone and must never weaken identity checks.
    $probe = @{ RootPath = $tmpRoot; InternalPort = 4180; HttpsUri = $uri; ExpectedSha = $script:Sha; ProbeOnly = $true }
    $script:ProxyHealthy = $false
    if (Confirm-HubReadiness @probe -MaxSeconds 0) { throw 'An unavailable proxy passed the pre-swap probe' }
    if ($script:RestartCalls -ne 2) { throw 'Pre-swap probe restarted the live proxy' }
    $script:ProxyHealthy = $true
    $script:SlowProxy = $true
    if (-not (Confirm-HubReadiness @probe -MaxSeconds 10)) { throw 'Transient HTTPS delay should recover without restart' }
    if ($script:SlowProxyAttempts -ne 2 -or $script:RestartCalls -ne 2) { throw 'Expected two passive HTTPS attempts' }
    $script:SlowProxy = $false

    $script:LocalHealthy = $false
    if (Confirm-HubReadiness -RootPath $tmpRoot -InternalPort 4180 -HttpsUri $uri -MaxSeconds 1 -ExpectedSha $script:Sha) {
        throw 'HTTPS alone must not qualify a failed local API'
    }
    if ($script:RestartCalls -ne 2) { throw 'Do not restart the proxy for an API fault' }
    if ($script:Requests.Count -lt 4 -or @($script:Requests | Where-Object { $_ -notin @($uri.AbsoluteUri, 'http://127.0.0.1:4180/api/health') }).Count) {
        throw 'The probe must use the configured Caddy host, port and path'
    }

    $script:LocalHealthy = $true
    $control = @{ RootPath = $tmpRoot; InternalPort = 4180; HttpsUri = $uri; MaxSeconds = 0; ExpectedSha = $script:Sha }
    foreach ($wrongBody in @(
        '<html>OK</html>',
        (@{ service = 'fullmagvalid-portal'; status = 'ok'; hub_commit_sha = 'b' * 40; started_at = $script:StartedAt } | ConvertTo-Json -Compress),
        (@{ service = 'fullmagvalid-portal'; status = 'ok'; hub_commit_sha = $script:Sha; started_at = '2026-12-12T07:24:59.999Z' } | ConvertTo-Json -Compress)
    )) {
        $script:ProxyBodyOverride = $wrongBody
        $before = $script:RestartCalls
        if (Confirm-HubReadiness @probe -MaxSeconds 0) { throw 'Invalid pre-swap identity accepted' }
        if ($script:RestartCalls -ne $before) { throw 'Invalid identity caused a pre-swap proxy restart' }
        if (Confirm-HubReadiness @control) { throw 'Unrelated HTTP 200 must not satisfy the routed probe' }
    }
    $script:ProxyBodyOverride = $null
    if (Confirm-HubReadiness @control -NotBefore ([DateTimeOffset]'2026-12-12T07:25:00.124Z')) {
        throw 'A matching old process must not qualify a new app swap'
    }
    if (-not (Confirm-HubReadiness @control -NotBefore ([DateTimeOffset]'2026-12-12T07:25:00.123Z'))) {
        throw 'A matching fresh process must qualify'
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
if ($main -notmatch '(?s)if \(-not \$Force -and \$installedSha -and \(\$installedSha -eq \$targetSha\)\) \{\s+Repair-CaddyWorkingDirectory[^\r\n]+\s+if \(-not \(Confirm-HubReadiness[^\r\n]+\)\) \{\s+throw [^}]+\}\s+Sync-InstalledUpdaterScript[^}]+Save-UpdateStatus -State "up_to_date"') {
    throw 'The same-SHA path must reconcile Caddy and check both endpoints before success'
}
if ($main -notmatch '(?s)Switch-HubBuild -RootPath [^}]+Save-UpdateStatus -State "succeeded"' -or
    $main -notmatch '(?s)function Start-HubServer[^{]+\{[^}]+return Confirm-HubReadiness') {
    throw 'The swap path must pass the same readiness gate before success'
}
Write-Host 'PASS: Hub dual readiness, failed Caddy start, same-SHA retry and configured HTTPS URL.'
