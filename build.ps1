<#
.SYNOPSIS
    Builds the Rust workspace into .\artifacts\Stratum (Stratum.exe + Stratum.ShellExt.dll).
    Run the tests first with -Test.
#>
param([switch]$Test)

$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$out = Join-Path $root 'artifacts\Stratum'

if ($Test) {
    cargo test --workspace
    if ($LASTEXITCODE -ne 0) { throw 'Tests failed.' }
}

cargo build --workspace --release
if ($LASTEXITCODE -ne 0) { throw 'Build failed.' }

if (Test-Path $out) { Remove-Item $out -Recurse -Force }
New-Item -ItemType Directory -Path $out -Force | Out-Null

Copy-Item (Join-Path $root 'target\release\Stratum.exe') $out -Force
Copy-Item (Join-Path $root 'target\release\stratum_shellext.dll') (Join-Path $out 'Stratum.ShellExt.dll') -Force

Write-Host ""
Write-Host "Stratum is ready in $out"
Write-Host "Run it:  $out\Stratum.exe"
