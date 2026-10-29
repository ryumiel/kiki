Param(
  [ValidateRange(1, 300)][int]$TimeoutSeconds = 30,
  [string]$BinaryPath = "",
  [string]$LogDirectory = "",
  [ValidateSet("none", "bad-token", "early-exit", "timeout")][string]$TestFault = "none"
)

$ErrorActionPreference = "Stop"
$repoRoot = Split-Path -Parent $PSScriptRoot
if ($env:OS -ne "Windows_NT") { throw "IPC smoke containment requires Windows 10 or later." }
if (-not $BinaryPath) { $BinaryPath = Join-Path $repoRoot "target/debug/kiki-headless.exe" }
$BinaryPath = (Resolve-Path -LiteralPath $BinaryPath).Path
$rioPath = Join-Path $repoRoot "rio/dist/cli-simulation.js"
if (-not (Test-Path -LiteralPath $rioPath -PathType Leaf)) { throw "Build Rio first: npm --prefix rio run build" }
$nodePath = (Get-Command node.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
if (-not $LogDirectory) {
  $LogDirectory = Join-Path $repoRoot ("logs/ipc-smoke-" + [Guid]::NewGuid().ToString("N"))
}
# Never reuse an attempt directory or overwrite logs from another invocation.
if (Test-Path -LiteralPath $LogDirectory) { throw "Smoke log directory already exists: $LogDirectory" }
$LogDirectory = (New-Item -ItemType Directory -Path $LogDirectory).FullName
Write-Host "IPC smoke diagnostics: $LogDirectory"
if (-not ("SmokeJob" -as [type])) { Add-Type -Path (Join-Path $PSScriptRoot "smoke-job.cs") }

# Windows command-line quoting; no shell expansion occurs in CreateProcess.
function Quote-SmokeArgument([string]$Value) {
  '"' + [regex]::Replace([regex]::Replace($Value, '(\\*)"', '$1$1\"'), '(\\+)$', '$1$1') + '"'
}
$arguments = @($nodePath, (Join-Path $PSScriptRoot "ipc-smoke.mjs"), $BinaryPath,
  $rioPath, $LogDirectory, "$TimeoutSeconds", $TestFault)
$commandLine = ($arguments | ForEach-Object { Quote-SmokeArgument $_ }) -join ' '
# Exclude ambient app configuration, credentials, NODE_OPTIONS and npm hooks.
$childEnvironment = [System.Collections.Generic.SortedDictionary[string,string]]::new([StringComparer]::OrdinalIgnoreCase)
foreach ($name in @("SystemRoot", "WINDIR", "PATH", "PATHEXT", "TEMP", "TMP")) {
  $value = [Environment]::GetEnvironmentVariable($name)
  if ($null -ne $value) { $childEnvironment[$name] = $value }
}
$environmentBlock = (($childEnvironment.GetEnumerator() | ForEach-Object { $_.Key + '=' + $_.Value }) -join "`0") + "`0`0"
$job = [SmokeJob]::new()
$exitCode = 1
try {
  $job.Start($nodePath, $commandLine, $repoRoot, $environmentBlock)
  @{ controller_pid = $job.ProcessId; controller_executable = $nodePath; log_directory = $LogDirectory } |
    ConvertTo-Json | Set-Content -LiteralPath (Join-Path $LogDirectory "job.json")
  $deadline = [DateTime]::UtcNow.AddSeconds($TimeoutSeconds + 10)
  while (-not $job.Wait(100)) {
    if ([DateTime]::UtcNow -gt $deadline) { throw "Smoke controller timeout; see $LogDirectory" }
  }
  $exitCode = $job.ExitCode
} finally {
  try {
    $job.Stop()
    "Owned job reached zero active processes." | Set-Content -LiteralPath (Join-Path $LogDirectory "cleanup.log")
  } finally { $job.Dispose() }
}
if ($exitCode -ne 0) { throw "IPC smoke failed (exit $exitCode); see $LogDirectory" }
Write-Host "IPC smoke passed; authenticated control/state round trip; owned job stopped."
