Param(
  [string]$LayerDirectory = (Join-Path (Split-Path -Parent $PSScriptRoot) "openxr-layer"),
  [string]$CMakePath = "cmake",
  [string]$CTestPath = "ctest",
  [string]$LogDirectory = ""
)
$ErrorActionPreference = "Stop"
if (-not $LogDirectory) {
  $LogDirectory = Join-Path (Split-Path -Parent $PSScriptRoot) ("logs/openxr-smoke-" + [Guid]::NewGuid().ToString("N"))
}
if (Test-Path -LiteralPath $LogDirectory) { throw "OpenXR log directory already exists: $LogDirectory" }
$LogDirectory = (New-Item -ItemType Directory -Path $LogDirectory).FullName
Write-Host "OpenXR diagnostics: $LogDirectory"
function Invoke-SmokeNative([string]$Stage, [string]$Executable, [string[]]$NativeArguments) {
  # Windows PowerShell 5.1 treats redirected native stderr as an error record.
  # Capture it without early termination; the native exit remains authoritative.
  $previousPreference = $ErrorActionPreference
  try {
    $ErrorActionPreference = "Continue"
    $global:LASTEXITCODE = $null
    & $Executable @NativeArguments *> (Join-Path $LogDirectory "$Stage.log")
    $code = $global:LASTEXITCODE
  } finally { $ErrorActionPreference = $previousPreference }
  if ($null -eq $code) { throw "OpenXR $Stage did not return a native exit code; see $LogDirectory" }
  if ($code -ne 0) { throw "OpenXR $Stage failed (exit $code); see $LogDirectory" }
}
Push-Location $LayerDirectory
try {
  Invoke-SmokeNative "configure" $CMakePath @("--preset", "default")
  Invoke-SmokeNative "build" $CMakePath @("--build", "--preset", "release", "--target", "shmem_smoke")
  Invoke-SmokeNative "ctest" $CTestPath @("--preset", "release", "-R", "^shmem_smoke$", "--no-tests=error", "--output-on-failure", "--output-log", (Join-Path $LogDirectory "ctest-output.log"))
} finally { Pop-Location }
