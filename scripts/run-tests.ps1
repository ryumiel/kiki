# Run Rust tests
# Note: rust-lld linker configured in .cargo/config.toml eliminates VS Dev Shell requirement
param(
    [string]$Filter = ""
)

Set-Location $PSScriptRoot\..

Write-Host "Running cargo test..." -ForegroundColor Cyan
if ($Filter) {
    cargo test --locked --package kiki-core -- $Filter --nocapture
} else {
    cargo test --locked --package kiki-core -- --nocapture
}

exit $LASTEXITCODE
