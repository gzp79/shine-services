<#
.SYNOPSIS
    Download ChromeDriver matching installed Chrome on Windows, or check an existing driver.
.DESCRIPTION
    Install Chrome separately first. -Check makes no downloads and returns the driver path.
    CHROMEDRIVER, when set, overrides the repository driver for -Check.
#>
param([switch]$Check)

$ErrorActionPreference = 'Stop'
if (-not ($IsWindows -or $PSVersionTable.PSVersion.Major -lt 6)) {
    throw 'ChromeDriver preparation currently supports Windows only.'
}

$chromePaths = @(
    "${env:ProgramFiles}\Google\Chrome\Application\chrome.exe"
    "${env:ProgramFiles(x86)}\Google\Chrome\Application\chrome.exe"
    "$env:LOCALAPPDATA\Google\Chrome\Application\chrome.exe"
)
foreach ($key in @(
    'HKCU:\Software\Microsoft\Windows\CurrentVersion\App Paths\chrome.exe'
    'HKLM:\Software\Microsoft\Windows\CurrentVersion\App Paths\chrome.exe'
)) {
    if (Test-Path -LiteralPath $key) { $chromePaths += (Get-Item -LiteralPath $key).GetValue('') }
}
$chrome = $chromePaths | Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Leaf) } | Select-Object -First 1
if (-not $chrome) { throw 'Chrome not found. Install Google Chrome, then run: pwsh scripts\dev.ps1 prepare-wasm' }
$chromeVersion = (Get-Item -LiteralPath $chrome).VersionInfo.ProductVersion
if ($chromeVersion -notmatch '^\d+\.\d+\.\d+\.\d+$' -or [int]($chromeVersion.Split('.')[0]) -lt 115) {
    throw "Unsupported Chrome version '$chromeVersion'. Update Chrome to version 115 or newer."
}
$build = ($chromeVersion.Split('.')[0..2]) -join '.'
$targetDir = Join-Path (Split-Path -Parent $PSScriptRoot) 'target\browser-drivers'
$driverPath = Join-Path $targetDir 'chromedriver-win64\chromedriver.exe'

if (-not $Check) {
    # Chrome and ChromeDriver patches can differ; match MAJOR.MINOR.BUILD.
    $releases = Invoke-RestMethod 'https://googlechromelabs.github.io/chrome-for-testing/latest-patch-versions-per-build-with-downloads.json'
    $release = $releases.builds.PSObject.Properties[$build].Value
    $download = $release.downloads.chromedriver | Where-Object { $_.platform -eq 'win64' } | Select-Object -First 1
    if (-not $download) { throw "No ChromeDriver download available for Chrome build $build. Update Chrome and retry." }

    New-Item -ItemType Directory -Force -Path $targetDir | Out-Null
    $zipPath = Join-Path $targetDir 'chromedriver.zip'
    Write-Host "Chrome $chromeVersion; downloading ChromeDriver $($release.version)."
    try {
        Invoke-WebRequest -Uri $download.url -OutFile $zipPath
        Expand-Archive -LiteralPath $zipPath -DestinationPath $targetDir -Force
    }
    finally {
        if (Test-Path -LiteralPath $zipPath) { Remove-Item -LiteralPath $zipPath }
    }
}
elseif ($env:CHROMEDRIVER) {
    $driverPath = $env:CHROMEDRIVER
}

if (-not (Test-Path -LiteralPath $driverPath -PathType Leaf)) {
    throw "ChromeDriver not found at '$driverPath'. Run: pwsh scripts\dev.ps1 prepare-wasm (or set CHROMEDRIVER to a matching executable)."
}
$driverPath = (Resolve-Path -LiteralPath $driverPath).Path
$driverVersion = & $driverPath --version
if ($LASTEXITCODE -ne 0 -or "$driverVersion" -notmatch '^ChromeDriver (\d+\.\d+\.\d+)\.\d+') {
    throw "Cannot read ChromeDriver version at '$driverPath'. Run: pwsh scripts\dev.ps1 prepare-wasm"
}
if ($Matches[1] -ne $build) {
    throw "Chrome $chromeVersion and $driverVersion do not match. Run: pwsh scripts\dev.ps1 prepare-wasm; unset CHROMEDRIVER if it points to an old driver."
}
if ($Check) { return $driverPath }
Write-Host "ChromeDriver ready: $driverPath"