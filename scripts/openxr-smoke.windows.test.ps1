Param(
  [string]$SmokeBinary = "openxr-layer/build/Release/shmem_smoke.exe",
  [switch]$BinaryOnly
)
$ErrorActionPreference = "Stop"
$repoRoot = Split-Path -Parent $PSScriptRoot
$testRoot = Join-Path $repoRoot ("logs/openxr-qualification-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $testRoot | Out-Null
function Invoke-ExpectedNativeFailure([string]$Executable, [string[]]$NativeArguments, [string]$LogPath) {
  # Expected native stderr must reach the log before we assert the exit status.
  $previousPreference = $ErrorActionPreference
  try {
    $ErrorActionPreference = "Continue"
    $global:LASTEXITCODE = $null
    & $Executable @NativeArguments *> $LogPath
    $code = $global:LASTEXITCODE
  } finally { $ErrorActionPreference = $previousPreference }
  if ($null -eq $code) { throw "Expected native process did not return an exit code: $Executable" }
  if ($code -eq 0) { throw "Expected native failure was masked: $Executable" }
}
# Every smoke run checks the actual Release executable, before optional fixtures.
Invoke-ExpectedNativeFailure $SmokeBinary @("--verify-check-failure") (Join-Path $testRoot "release-check.log")
if ((Get-Content -Raw (Join-Path $testRoot "release-check.log")) -notmatch "deliberate Release check failure") { throw "Release negative check did not execute" }
Write-Host "PASS Release smoke checks remain active"
if ($BinaryOnly) { return }

# Native fixture returns distinct configure/build/test failures. It never runs
# CMake or touches a real build tree; the tested wrapper owns propagation.
$fixture = Join-Path $testRoot "native-fixture.exe"
Add-Type -OutputAssembly $fixture -OutputType ConsoleApplication -TypeDefinition @'
using System;
class NativeFixture {
  static int Main(string[] args) {
    string stage = args.Length > 0 && args[0] == "--build" ? "build" : "configure";
    Console.WriteLine("fixture stage=" + stage);
    Console.Error.WriteLine("fixture stderr stage=" + stage);
    return Environment.GetEnvironmentVariable("KIKI_SMOKE_FAIL_STAGE") == stage ? 23 : 0;
  }
}
'@
$runner = Join-Path $PSScriptRoot "run-openxr-smoke.ps1"
$previous = $env:KIKI_SMOKE_FAIL_STAGE
try {
  foreach ($stage in @("configure", "build")) {
    $env:KIKI_SMOKE_FAIL_STAGE = $stage
    $logs = Join-Path $testRoot $stage
    Invoke-ExpectedNativeFailure "powershell.exe" @("-NoProfile", "-NonInteractive", "-File", $runner, "-LayerDirectory", $testRoot, "-CMakePath", $fixture, "-CTestPath", $fixture, "-LogDirectory", $logs) (Join-Path $testRoot "$stage-wrapper.log")
    if (-not (Test-Path (Join-Path $logs "$stage.log"))) { throw "$stage diagnostics missing" }
    if ((Get-Content -Raw (Join-Path $logs "$stage.log")) -notmatch "fixture stderr stage=$stage") { throw "$stage stderr diagnostics missing" }
    if ($stage -eq "configure" -and (Test-Path (Join-Path $logs "build.log"))) { throw "Build ran after failed configure" }
    if (Test-Path (Join-Path $logs "ctest.log")) { throw "CTest ran after failed $stage" }
    Write-Host "PASS $stage failure propagation"
  }
  $env:KIKI_SMOKE_FAIL_STAGE = ""
  # Real CTest, valid preset, empty selection: the wrapper must reject it.
  '{"version":3,"configurePresets":[{"name":"default","generator":"Ninja","binaryDir":"${sourceDir}"}],"testPresets":[{"name":"release","configurePreset":"default","configuration":"Release"}]}' |
    Set-Content -LiteralPath (Join-Path $testRoot "CMakePresets.json")
  "# Deliberately no tests" | Set-Content -LiteralPath (Join-Path $testRoot "CTestTestfile.cmake")
  $emptyLogs = Join-Path $testRoot "empty-tests"
  Invoke-ExpectedNativeFailure "powershell.exe" @("-NoProfile", "-NonInteractive", "-File", $runner, "-LayerDirectory", $testRoot, "-CMakePath", $fixture, "-LogDirectory", $emptyLogs) (Join-Path $testRoot "empty-wrapper.log")
  if ((Get-Content -Raw (Join-Path $emptyLogs "ctest.log")) -notmatch "No tests were found") { throw "CTest did not reach the empty-selection check" }
  Write-Host "PASS zero discovered tests fail"
} finally { $env:KIKI_SMOKE_FAIL_STAGE = $previous }
