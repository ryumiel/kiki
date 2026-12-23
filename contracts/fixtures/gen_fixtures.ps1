# gen_fixtures.ps1 — Regenerate binary wire contract test fixtures
#
# The Rust codec tests compare these bytes with the binary audio wire format.
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File contracts/fixtures/gen_fixtures.ps1
#
# After regeneration, verify the codec and contracts:
#   cargo test -p kiki-dcs
#   npm run validate:contracts
#
# See contracts/fixtures/README.md for full documentation.

$base = Join-Path $PSScriptRoot '.'
$base = (Resolve-Path $base).Path
New-Item -ItemType Directory -Force -Path $base | Out-Null

# Identified output fixtures: one valid transaction and structural rejections.
function Write-Owned([string]$name, [byte]$version, [byte]$op, [UInt64]$seq, [UInt64]$offset, [UInt32]$rate, [byte[]]$payload) {
    [byte[]]$bytes = @(3, $version, $op) + [BitConverter]::GetBytes($seq) + [BitConverter]::GetBytes($offset) + [BitConverter]::GetBytes($rate) + $payload
    [IO.File]::WriteAllBytes((Join-Path $base $name), $bytes)
}
Write-Owned 'owned-begin.bin' 1 1 1 0 24000 @()
Write-Owned 'owned-data.bin' 1 2 1 0 24000 @(0,128,255,127)
Write-Owned 'owned-final.bin' 1 3 1 2 24000 @()
Write-Owned 'owned-retire.bin' 1 4 1 0 0 @()
Write-Owned 'owned-abort.bin' 1 5 2 0 0 @(2)
Write-Owned 'owned-invalid-version.bin' 2 1 1 0 24000 @()
Write-Owned 'owned-invalid-op.bin' 1 6 1 0 24000 @()
Write-Owned 'owned-invalid-seq.bin' 1 1 9007199254740992 0 24000 @()
Write-Owned 'owned-invalid-offset.bin' 1 3 1 9007199254740992 24000 @()
Write-Owned 'owned-invalid-payload.bin' 1 2 1 0 24000 @(0)
