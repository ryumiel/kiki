Param(
  [Parameter(Mandatory=$true)][ValidateSet('compare','products')][string]$Mode,
  [Parameter(Mandatory=$true)][string]$OutputDirectory,
  [Parameter(Mandatory=$true)][ValidatePattern('^[a-f0-9]{40}$')][string]$ExpectedCheckout
)
$ErrorActionPreference = 'Stop'
if ($env:OS -ne 'Windows_NT') { throw 'Actual Windows host required' }
if (-not [IO.Path]::IsPathRooted($OutputDirectory)) { throw 'Absolute fresh output required' }
if (Test-Path -LiteralPath $OutputDirectory) { throw 'Earlier evidence must not be reused' }
$repo = Split-Path -Parent $PSScriptRoot
if (-not ('SmokeJob' -as [type])) { Add-Type -Path (Join-Path $PSScriptRoot 'smoke-job.cs') }
$node = (Get-Command node.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
function Quote([string]$value) {
  '"' + [regex]::Replace([regex]::Replace($value, '(\\*)"', '$1$1\"'), '(\\+)$', '$1$1') + '"'
}
$argv = @($node, (Join-Path $PSScriptRoot 'windows-native-comparison.mjs'), $Mode, $OutputDirectory, $ExpectedCheckout)
$line = ($argv | ForEach-Object { Quote $_ }) -join ' '
$environment = [Collections.Generic.SortedDictionary[string,string]]::new([StringComparer]::OrdinalIgnoreCase)
foreach ($entry in [Environment]::GetEnvironmentVariables().GetEnumerator()) {
  if ($entry.Key -ne 'NODE_OPTIONS') { $environment[[string]$entry.Key] = [string]$entry.Value }
}
$block = (($environment.GetEnumerator() | ForEach-Object { $_.Key + '=' + $_.Value }) -join "`0") + "`0`0"
$job = [SmokeJob]::new()
$receipt = @{ mode=$Mode; checkout=$ExpectedCheckout; cleanup='unknown'; controllerExit=$null }
try {
  $job.Start($node, $line, $repo, $block)
  $receipt.controllerPid = $job.ProcessId
  # A per-operation ceiling does not extend the workflow's 50-minute job bound.
  $deadline = [DateTime]::UtcNow.AddMinutes(46)
  while (-not $job.Wait(100)) {
    if ([DateTime]::UtcNow -gt $deadline) { throw 'Windows evidence controller timeout' }
  }
  $receipt.controllerExit = $job.ExitCode
  if ($job.ExitCode -ne 0) { throw "Windows $Mode evidence failed: $($job.ExitCode)" }
} finally {
  try { $job.Stop(); $receipt.cleanup = 'owned Job Object reached zero active processes' }
  finally {
    $job.Dispose()
    if (Test-Path -LiteralPath $OutputDirectory -PathType Container) {
      [IO.File]::WriteAllText((Join-Path $OutputDirectory 'containment.json'), ($receipt | ConvertTo-Json -Depth 5), [Text.UTF8Encoding]::new($false))
    }
  }
}
