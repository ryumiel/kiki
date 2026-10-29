# Offline wrapper checks. The producer is mocked; no DCS, cargo, or UDP is used.
$ErrorActionPreference = 'Stop'
$captureScript = Join-Path $PSScriptRoot 'capture-gauges.ps1'
$testRoot = Join-Path ([IO.Path]::GetTempPath()) ('kiki-capture-test-' + [Guid]::NewGuid().ToString('N'))
$initialLocation = Get-Location
$initialEncoding = [Console]::OutputEncoding
$initialStackDepth = @(Get-Location -Stack).Count
$failures = @()

function Assert-CaptureTest($Condition, [string]$Message) {
    if (-not $Condition) { throw $Message }
}

function Get-FileHash {
    param([string]$LiteralPath, [string]$Algorithm)
    # Introduce the collision after the wrapper's no-overwrite check, so the
    # actual StreamWriter constructor fails without changing production code.
    if ($scenario -eq 'acquire') {
        [IO.Directory]::CreateDirectory((Join-Path $outputDir 'capture.jsonl')) | Out-Null
    }
    Microsoft.PowerShell.Utility\Get-FileHash -LiteralPath $LiteralPath -Algorithm $Algorithm
}

function cargo {
    $global:LASTEXITCODE = 0
    if ($scenario -eq 'producer') { throw 'injected producer failure' }
    if ($scenario -eq 'exit') { $global:LASTEXITCODE = 9; return }
    '{"kind":"session","label":"' + [char]0x03a9 + '"}'
    if ($scenario -eq 'dispose') {
        # Leave buffered text in the real writer, then make its final flush fail.
        $captureWriter.BaseStream.Dispose()
    }
}

try {
    foreach ($relativePath in @(
        'bios/lib/modules/aircraft_modules/F-14.lua', 'bios/lib/modules/Module.lua',
        'bios/doc/json/F-14.json', 'bios/doc/json/MetadataStart.json',
        'bios/doc/json/AircraftAliases.json', 'dcs/autoupdate.cfg',
        'dcs/Mods/aircraft/F14/Cockpit/draw_args.lua', 'caller/placeholder'
    )) {
        $fixturePath = Join-Path $testRoot $relativePath
        [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($fixturePath)) | Out-Null
        [IO.File]::WriteAllText($fixturePath, '{}')
    }
    foreach ($scenario in @('acquire', 'dispose', 'producer', 'exit', 'success')) {
        $outputDir = Join-Path $testRoot $scenario
        $callerPath = Join-Path $testRoot 'caller'
        Set-Location -LiteralPath $callerPath
        [Console]::OutputEncoding = [Text.Encoding]::Unicode
        $expectedEncoding = [Console]::OutputEncoding
        $errorRecord = $null
        try {
            & $captureScript -BiosRoot (Join-Path $testRoot 'bios') -DcsRoot (Join-Path $testRoot 'dcs') -OutDir $outputDir -Seconds 1 | Out-Null
        } catch { $errorRecord = $_ }
        try {
            Assert-CaptureTest ((Get-Location).Path -eq $callerPath) "$scenario failed to restore location"
            Assert-CaptureTest ([Console]::OutputEncoding.CodePage -eq $expectedEncoding.CodePage) "$scenario failed to restore encoding"
            Assert-CaptureTest (@(Get-Location -Stack).Count -eq $initialStackDepth) "$scenario leaked a location stack entry"
            $manifestPath = Join-Path $outputDir 'manifest.json'
            if ($scenario -eq 'success') {
                Assert-CaptureTest ($null -eq $errorRecord) "successful capture failed: $errorRecord"
                foreach ($name in @('capture.jsonl', 'manifest.json')) {
                    $bytes = [IO.File]::ReadAllBytes((Join-Path $outputDir $name))
                    Assert-CaptureTest (-not ($bytes[0] -eq 239 -and $bytes[1] -eq 187 -and $bytes[2] -eq 191)) "$name has a BOM"
                    Assert-CaptureTest (-not ($bytes -contains 13) -and $bytes[-1] -eq 10) "$name does not use LF"
                    [Text.UTF8Encoding]::new($false, $true).GetString($bytes) | ConvertFrom-Json | Out-Null
                }
                $captureText = [IO.File]::ReadAllText((Join-Path $outputDir 'capture.jsonl'))
                Assert-CaptureTest ($captureText.Contains([string][char]0x03a9)) 'Unicode was not preserved'
                $manifest = [IO.File]::ReadAllText($manifestPath) | ConvertFrom-Json
                $actualHash = (Microsoft.PowerShell.Utility\Get-FileHash -LiteralPath (Join-Path $outputDir 'capture.jsonl') -Algorithm SHA256).Hash.ToLowerInvariant()
                Assert-CaptureTest ($manifest.capture.sha256 -eq $actualHash) 'capture hash does not match'
            } else {
                Assert-CaptureTest ($null -ne $errorRecord) "$scenario did not fail as expected"
                Assert-CaptureTest (-not (Test-Path -LiteralPath $manifestPath)) "$scenario wrote a success manifest"
                if ($scenario -eq 'dispose') {
                    Assert-CaptureTest ($errorRecord.ToString() -match 'Dispose') 'failure did not occur during Dispose'
                }
            }
            [Console]::OutputEncoding = $initialEncoding
            Write-Output "PASS $scenario"
        } catch {
            $failures += $_.ToString()
        } finally {
            while (@(Get-Location -Stack).Count -gt $initialStackDepth) { Pop-Location }
        }
    }
} finally {
    Set-Location -LiteralPath $initialLocation.Path
    [Console]::OutputEncoding = $initialEncoding
    # Only remove this run's uniquely named directory beneath the OS temp root.
    $resolvedTestRoot = [IO.Path]::GetFullPath($testRoot)
    $tempRoot = [IO.Path]::GetFullPath([IO.Path]::GetTempPath()).TrimEnd('\', '/') + [IO.Path]::DirectorySeparatorChar
    if (-not $resolvedTestRoot.StartsWith($tempRoot, [StringComparison]::OrdinalIgnoreCase)) { throw 'Unexpected test cleanup path' }
    Remove-Item -LiteralPath $resolvedTestRoot -Recurse -Force
}
if ($failures.Count) { throw ($failures -join "`n") }
