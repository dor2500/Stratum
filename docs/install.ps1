# Installs or updates Stratum for the current user (no admin rights needed).
#
#   irm https://dor2500.github.io/Stratum/install.ps1 | iex
#
# Downloads the installer of the latest release from GitHub, checks its SHA-256
# against the one GitHub reports, and runs it silently. Stratum is installed to
# %LOCALAPPDATA%\Programs\Stratum and opens when the installation is done.

& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'   # Invoke-WebRequest is much faster without the progress bar
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    if (-not [Environment]::Is64BitOperatingSystem) {
        Write-Host 'Stratum needs 64-bit Windows 10 or 11.' -ForegroundColor Red
        return
    }

    Write-Host 'Looking for the latest Stratum release...' -ForegroundColor Cyan
    $release = Invoke-RestMethod 'https://api.github.com/repos/dor2500/Stratum/releases/latest' -Headers @{ 'User-Agent' = 'Stratum-install-script' }
    $asset = $release.assets | Where-Object { $_.name -like '*-setup.exe' } | Select-Object -First 1
    if (-not $asset) {
        Write-Host "Release $($release.tag_name) has no installer." -ForegroundColor Red
        return
    }

    $setup = Join-Path $env:TEMP $asset.name
    Write-Host "Downloading Stratum $($release.tag_name) ($([math]::Round($asset.size / 1MB, 1)) MB)..." -ForegroundColor Cyan
    Invoke-WebRequest $asset.browser_download_url -OutFile $setup -UseBasicParsing

    if ($asset.digest -match '^sha256:([0-9a-fA-F]{64})$') {
        $hash = (Get-FileHash $setup -Algorithm SHA256).Hash
        if ($hash -ne $Matches[1].ToUpper()) {
            Remove-Item $setup -Force
            Write-Host 'The download is damaged (SHA-256 does not match). Nothing was installed.' -ForegroundColor Red
            return
        }
        Write-Host 'SHA-256 checked.' -ForegroundColor DarkGray
    }

    Write-Host 'Installing...' -ForegroundColor Cyan
    $p = Start-Process $setup -ArgumentList '/S' -Wait -PassThru
    Remove-Item $setup -Force -ErrorAction SilentlyContinue

    $exe = Join-Path $env:LOCALAPPDATA 'Programs\Stratum\Stratum.exe'
    if ($p.ExitCode -eq 0 -and (Test-Path $exe)) {
        Write-Host "Stratum $($release.tag_name) is installed: $exe" -ForegroundColor Green
        Write-Host 'Uninstall it from Settings > Apps, like any other program.' -ForegroundColor DarkGray
    } else {
        Write-Host "The installer did not finish (exit code $($p.ExitCode))." -ForegroundColor Red
    }
}
