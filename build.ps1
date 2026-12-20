<#
.SYNOPSIS
    Builds Stratum into .\artifacts:
      artifacts\Stratum\                      the program folder
      artifacts\Stratum-<ver>-portable.zip    the same folder, zipped
      artifacts\Stratum-<ver>-setup.exe       self-extracting installer (per-user, no admin)
    Run the tests first with -Test.
#>
param([switch]$Test)

$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$art = Join-Path $root 'artifacts'
$out = Join-Path $art 'Stratum'
$rel = Join-Path $root 'target\release'
$version = (Select-String -Path (Join-Path $root 'Cargo.toml') -Pattern '^version\s*=\s*"(.+)"').Matches[0].Groups[1].Value

if ($Test) {
    cargo test --workspace
    if ($LASTEXITCODE -ne 0) { throw 'Tests failed.' }
}

cargo build --workspace --release
if ($LASTEXITCODE -ne 0) { throw 'Build failed.' }

if (Test-Path $out) { Remove-Item $out -Recurse -Force }
New-Item -ItemType Directory -Path $out -Force | Out-Null

Copy-Item (Join-Path $rel 'Stratum.exe') $out
Copy-Item (Join-Path $rel 'StratumSFX.exe') $out
Copy-Item (Join-Path $rel 'stratum_shellext.dll') (Join-Path $out 'Stratum.ShellExt.dll')
Copy-Item (Join-Path $root 'LICENSE') (Join-Path $out 'LICENSE.txt')
Copy-Item (Join-Path $root 'README.md') (Join-Path $out 'README.md')

$portable = Join-Path $art "Stratum-$version-portable.zip"
$payload = Join-Path $art 'setup-payload.zip'
$setup = Join-Path $art "Stratum-$version-setup.exe"
Remove-Item $portable, $payload, $setup -ErrorAction SilentlyContinue
Compress-Archive -Path (Join-Path $out '*') -DestinationPath $portable
Compress-Archive -Path (Join-Path $out '*') -DestinationPath $payload

$sfxArgs = @('--make-sfx', "`"$payload`"", "`"$setup`"",
    "`"Title=Stratum $version Setup`"",
    "`"Text=Stratum $version will be installed for your user account, with Explorer menu items. Stratum opens the archive types no other program has claimed; you can change this later in Options > Settings.`"",
    "`"Title.he=התקנת Stratum $version`"",
    "`"Text.he=Stratum $version יותקן עבור המשתמש שלך, עם פריטים בתפריט הקליק הימני של Explorer. Stratum פותח את סוגי הארכיונים ששום תוכנה אחרת לא תפסה; אפשר לשנות זאת אחר כך באפשרויות > הגדרות.`"",
    '"Path=%LOCALAPPDATA%\Programs\Stratum"',
    '"Setup=Stratum.exe --register-install"',
    'Overwrite=1')
$p = Start-Process (Join-Path $out 'Stratum.exe') -ArgumentList $sfxArgs -Wait -PassThru
if ($p.ExitCode -ne 0 -or -not (Test-Path $setup)) { throw 'Could not build the installer.' }
Remove-Item $payload

Write-Host ""
Write-Host "Stratum $version is ready:"
Get-Item $out, $portable, $setup | ForEach-Object { Write-Host "  $($_.FullName)" }
