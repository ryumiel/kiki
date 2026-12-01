# gen_fixtures.ps1 — Regenerate binary wire contract test fixtures
#
# These fixtures are shared between the Rust and TypeScript codec test suites
# to verify byte-for-byte agreement on the binary audio frame wire format.
#
# Wire format (6-byte header + optional PCM16 LE payload):
#   Byte 0:     msgType       (0x02 = MSG_TYPE_AUDIO_CAPTURE)
#   Bytes 1-4:  sampleRate    (uint32 LE, e.g. 24000 = 0xC0 0x5D 0x00 0x00)
#   Byte 5:     flags         (bit 0 = isFinal)
#   Bytes 6+:   PCM16 LE samples (may be empty)
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File contracts/fixtures/gen_fixtures.ps1
#
# After regeneration, run both test suites to confirm agreement:
#   cargo test -p kiki-dcs
#   npm exec -- vitest run --dir rio/src/transport binary-audio.contract.test.ts
#   npm run validate:contracts
#
# See contracts/fixtures/README.md for full documentation.

$base = Join-Path $PSScriptRoot '.'
$base = (Resolve-Path $base).Path
New-Item -ItemType Directory -Force -Path $base | Out-Null

# Header: msg_type=0x02, sampleRate=24000 LE (C0 5D 00 00), flags
$hdr_not_final = [byte[]](0x02, 0xC0, 0x5D, 0x00, 0x00, 0x00)
$hdr_final     = [byte[]](0x02, 0xC0, 0x5D, 0x00, 0x00, 0x01)

function Get-PCM16LE([int16]$sample) {
    [System.BitConverter]::GetBytes($sample)
}

# data-frame-4samples.bin: [i16::MIN=-32768, 0, i16::MAX=32767, 42], is_final=false
$payload4 = (Get-PCM16LE -32768) + (Get-PCM16LE 0) + (Get-PCM16LE 32767) + (Get-PCM16LE 42)
$file4 = $hdr_not_final + $payload4
[System.IO.File]::WriteAllBytes("$base\data-frame-4samples.bin", $file4)
Write-Host "data-frame-4samples.bin: $($file4.Length) bytes = $(($file4 | ForEach-Object { '{0:x2}' -f $_ }) -join '')"

# data-frame-empty.bin: no payload, is_final=false
[System.IO.File]::WriteAllBytes("$base\data-frame-empty.bin", $hdr_not_final)
Write-Host "data-frame-empty.bin: $($hdr_not_final.Length) bytes = $(($hdr_not_final | ForEach-Object { '{0:x2}' -f $_ }) -join '')"

# sentinel-frame.bin: no payload, is_final=true
[System.IO.File]::WriteAllBytes("$base\sentinel-frame.bin", $hdr_final)
Write-Host "sentinel-frame.bin: $($hdr_final.Length) bytes = $(($hdr_final | ForEach-Object { '{0:x2}' -f $_ }) -join '')"

# data-frame-single-sample.bin: [12345], is_final=false
$payload1 = Get-PCM16LE 12345
$file1 = $hdr_not_final + $payload1
[System.IO.File]::WriteAllBytes("$base\data-frame-single-sample.bin", $file1)
Write-Host "data-frame-single-sample.bin: $($file1.Length) bytes = $(($file1 | ForEach-Object { '{0:x2}' -f $_ }) -join '')"

# fallback-metadata.json - exact compact format matching build_metadata_json() in rio_audio_sender.rs
$meta = '{"type":"fallback_audio","session_id":"550e8400-e29b-41d4-a716-446655440000","recipient_class":"Tanker"}'
$utf8NoBOM = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllText("$base\fallback-metadata.json", $meta, $utf8NoBOM)
Write-Host "fallback-metadata.json: $meta"

Write-Host "All fixtures written."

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
