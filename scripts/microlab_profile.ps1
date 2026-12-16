# Windows and WSL use the same Windows account. Requests arrive via private pipes.
# The path, DPAPI scope, mutex and entropy are never accepted from a container.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Security
$root = Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'Fullmag\MicroLab'
$file = Join-Path $root 'cli-token-v1.dpapi'
$entropy = [Text.Encoding]::ASCII.GetBytes('Fullmag.MicroLab.CLI.v1')
$scope = [Security.Cryptography.DataProtectionScope]::CurrentUser
$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$mutex = [Threading.Mutex]::new($false, "Local\Fullmag.MicroLab.Profile.$sid")
$format = '\A[A-Za-z0-9_-]{16,512}\z'

function Read-MicroLabProfile {
    $profileData = [pscustomobject]@{
        version = 1
        revision = [guid]::Empty.ToString('N')
        enabled = $false
        remember = $true
        signed_out = $false
        auto_sign_in = $true
        auth_revision = [guid]::Empty.ToString('N')
        account_id = ''
        token = ''
    }
    if (![IO.File]::Exists($file)) { return $profileData }
    $item = [IO.FileInfo]::new($file)
    if ($item.Length -gt 8192 -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Invalid profile'
    }
    $plain = [Security.Cryptography.ProtectedData]::Unprotect([IO.File]::ReadAllBytes($file), $entropy, $scope)
    $value = [Text.Encoding]::ASCII.GetString($plain)
    if ($value -cmatch $format) {
        # Previously the protected payload contained just the validated CLI token.
        $profileData.enabled = $true
        $profileData.remember = $true
        $profileData.auto_sign_in = $true
        $profileData.token = $value
        return $profileData
    }
    $p = ConvertFrom-Json -InputObject $value
    if ($p.PSObject.Properties.Name -notcontains 'account_id') {
        $p | Add-Member -NotePropertyName account_id -NotePropertyValue ''
    }
    if ($p.version -ne 1 -or $p.revision -cnotmatch '\A[0-9a-f]{32}\z' -or
        $p.enabled -isnot [bool] -or $p.remember -isnot [bool] -or $p.signed_out -isnot [bool] -or
        $p.auto_sign_in -isnot [bool] -or $p.auth_revision -cnotmatch '\A[0-9a-f]{32}\z' -or
        $p.account_id -isnot [string] -or ($p.account_id -and $p.account_id -cnotmatch '\A[1-9][0-9]{0,18}\z') -or
        $p.token -isnot [string] -or ($p.token -and ($p.token -cnotmatch $format -or !$p.remember))) {
        throw 'Invalid profile'
    }
    return $p
}

function Write-MicroLabProfile($p) {
    $p.revision = [guid]::NewGuid().ToString('N')
    $plain = [Text.Encoding]::ASCII.GetBytes((ConvertTo-Json -InputObject $p -Compress))
    $sealed = [Security.Cryptography.ProtectedData]::Protect($plain, $entropy, $scope)
    [IO.Directory]::CreateDirectory($root) | Out-Null
    $tmp = Join-Path $root ([IO.Path]::GetRandomFileName())
    try {
        $stream = [IO.File]::Open($tmp, 'CreateNew', 'Write', 'None')
        try { $stream.Write($sealed, 0, $sealed.Length); $stream.Flush($true) }
        finally { $stream.Dispose() }
        if ([IO.File]::Exists($file)) {
            [IO.File]::Replace($tmp, $file, [System.Management.Automation.Language.NullString]::Value)
        } else { [IO.File]::Move($tmp, $file) }
    } finally { [IO.File]::Delete($tmp) }
}

function Invoke-MicroLabRequest($request) {
    if ($request.op -isnot [string]) { throw 'Invalid operation' }
    $p = Read-MicroLabProfile
    if ($null -ne $request.revision -and $request.revision -cne $p.revision) {
        return @{ error = 'changed' }
    }
    $write = $false
    switch -CaseSensitive ($request.op) {
        'status' {}
        'load' {}
        'save' {
            if ($request.token -isnot [string] -or $request.token -cnotmatch $format) { throw 'Invalid token' }
            $accountId = if ($null -eq $request.account_id) { '' } else { $request.account_id }
            if ($accountId -isnot [string] -or ($accountId -and $accountId -cnotmatch '\A[1-9][0-9]{0,18}\z')) { throw 'Invalid account' }
            if ($p.token -cne $request.token -or $p.account_id -cne $accountId) {
                $p.auth_revision = [guid]::NewGuid().ToString('N')
            }
            $p.token = $request.token
            $p.account_id = $accountId
            $p.enabled = $true
            $p.remember = $true
            $p.signed_out = $false
            $write = $true
        }
        'temporary' {
            # A session-only sign-in replaces the active account generation but
            # deliberately retains no credential that a different build can load.
            $p.remember = $false
            $p.signed_out = $true
            $p.auth_revision = [guid]::NewGuid().ToString('N')
            $p.token = ''
            $p.account_id = ''
            $write = $true
        }
        'configure' {
            if ($request.enabled -isnot [bool] -or $request.remember -isnot [bool] -or
                $request.auto_sign_in -isnot [bool]) { throw 'Invalid preference' }
            $write = $p.enabled -ne $request.enabled -or $p.remember -ne $request.remember -or
                $p.auto_sign_in -ne $request.auto_sign_in -or ![IO.File]::Exists($file)
            $p.enabled = $request.enabled
            $p.remember = $request.remember
            $p.auto_sign_in = $request.auto_sign_in
            if (!$p.remember) {
                $p.token = ''
                $p.account_id = ''
            }
        }
        'unlock' {
            if (!$p.enabled -or !$p.token -or !$request.revision) { throw 'No saved account' }
            $write = $p.signed_out
            $p.signed_out = $false
        }
        'signout' {
            $p.signed_out = $true
            $p.auth_revision = [guid]::NewGuid().ToString('N')
            $write = $true
        }
        'forget' {
            $p.token = ''
            $p.account_id = ''
            $p.remember = $false
            $p.signed_out = $true
            $p.auth_revision = [guid]::NewGuid().ToString('N')
            $write = $true
        }
        default { throw 'Unknown operation' }
    }
    if ($write) { Write-MicroLabProfile $p }
    $reply = @{
        enabled = $p.enabled
        remember = $p.remember
        saved = [bool]$p.token
        signed_out = $p.signed_out
        auto_sign_in = $p.auto_sign_in
        revision = $p.revision
        auth_revision = $p.auth_revision
    }
    if ($request.op -ceq 'load' -and $p.enabled -and $p.remember -and $p.token -and
        (($request.explicit -is [bool] -and $request.explicit) -or
         ($p.auto_sign_in -and !$p.signed_out))) {
        $reply.token = $p.token
    }
    return $reply
}

try {
    while ($null -ne ($line = [Console]::In.ReadLine())) {
        try {
            if ($line.Length -gt 2048) { throw 'Invalid request' }
            $request = ConvertFrom-Json -InputObject $line
            try { $locked = $mutex.WaitOne(5000) } catch [Threading.AbandonedMutexException] { $locked = $true }
            if (!$locked) { throw 'Busy' }
            try { $reply = Invoke-MicroLabRequest $request } finally { $mutex.ReleaseMutex() }
            [Console]::Out.WriteLine((ConvertTo-Json -Compress -InputObject $reply))
        } catch { [Console]::Out.WriteLine('{"error":"unavailable"}') }
        [Console]::Out.Flush()
    }
} finally { $mutex.Dispose() }
