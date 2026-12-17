$ErrorActionPreference = 'Stop'
if ($env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:RUNNER_OS -ne 'Windows') {
  throw 'Expected a hosted Windows release runner'
}
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vs = & $vswhere -latest -products '*' -version '[17.0,18.0)' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (-not $vs) { throw "Visual Studio 2022 x64 is missing" }
Push-Location -LiteralPath (Join-Path $vs 'Common7\Tools')
try {
  $vars = & cmd.exe /d /c 'call .\VsDevCmd.bat -no_logo -arch=x64 -host_arch=x64 && set'
  if ($LASTEXITCODE) { throw "MSVC configuration failed" }
} finally {
  Pop-Location
}
foreach ($line in $vars) {
  if ($line -match '^(INCLUDE|LIB|LIBPATH|Path|WindowsSDKDir|WindowsSDKVersion|VCToolsInstallDir|VCToolsRedistDir|VCINSTALLDIR|VSINSTALLDIR|VSCMD_ARG_TGT_ARCH)=') {
    $line >> $env:GITHUB_ENV
  }
}
