# Run Rust tests in VS Dev Shell to avoid Git link.exe conflict
param(
    [string]$Filter = ""
)

$vsPath = & "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" `
    -latest -products * -requires Microsoft.Component.MSBuild -property installationPath

if (-not $vsPath) {
    Write-Error "Visual Studio not found"
    exit 1
}

$devShell = "$vsPath\Common7\Tools\Launch-VsDevShell.ps1"
if (-not (Test-Path $devShell)) {
    Write-Error "VS Dev Shell script not found at: $devShell"
    exit 1
}

Write-Host "Launching VS Dev Shell..." -ForegroundColor Cyan
& $devShell -Arch amd64 -HostArch amd64 -SkipAutomaticLocation | Out-Null

Set-Location $PSScriptRoot\..

Write-Host "Running cargo test..." -ForegroundColor Cyan
if ($Filter) {
    cargo test --package naval-aviation-core -- $Filter --nocapture
} else {
    cargo test --package naval-aviation-core -- --nocapture
}

exit $LASTEXITCODE
