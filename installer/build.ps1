# Builds the release exe and its installer: target\installer\Marstek-Monitor-Setup-<version>.exe
# Needs NSIS 3 (winget install NSIS.NSIS); the copy electron-builder leaves in its cache works too.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$version = (Select-String "$root\Cargo.toml" -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value

$makensis = @(
    (Get-Command makensis -ErrorAction SilentlyContinue).Source
    "${env:ProgramFiles(x86)}\NSIS\makensis.exe"
    (Get-ChildItem "$env:LOCALAPPDATA\electron-builder\Cache" -Recurse -Filter makensis.exe -ErrorAction SilentlyContinue | Select-Object -First 1).FullName
) | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
if (-not $makensis) { throw 'NSIS was not found. Install it: winget install NSIS.NSIS' }

Push-Location $root
try {
    cargo build --release --locked
    if ($LASTEXITCODE) { throw 'cargo build failed' }
} finally { Pop-Location }

$out = "$root\target\installer\Marstek-Monitor-Setup-$version.exe"
New-Item -ItemType Directory -Force (Split-Path $out) | Out-Null
& $makensis /V2 /INPUTCHARSET UTF8 "/DVERSION=$version" "/DEXE=$root\target\release\marstek-monitor.exe" "/DOUT=$out" "$PSScriptRoot\installer.nsi"
if ($LASTEXITCODE) { throw 'makensis failed' }
Get-Item $out
