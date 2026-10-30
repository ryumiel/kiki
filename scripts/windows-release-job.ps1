Param([Parameter(Mandatory=$true)][string]$OutputDirectory)
$ErrorActionPreference = 'Stop'
if ($env:OS -ne 'Windows_NT') { throw 'Windows release qualification requires Windows' }
$repo = Split-Path -Parent $PSScriptRoot
if (-not ('SmokeJob' -as [type])) { Add-Type -Path (Join-Path $PSScriptRoot 'smoke-job.cs') }
$node = (Get-Command node.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
function Quote([string]$value) { '"' + [regex]::Replace([regex]::Replace($value, '(\\*)"', '$1$1\"'), '(\\+)$', '$1$1') + '"' }
$arguments = @($node, (Join-Path $PSScriptRoot 'release-qualification.mjs'), 'windows-worker', $OutputDirectory)
$line = ($arguments | ForEach-Object { Quote $_ }) -join ' '
$environment = [Collections.Generic.SortedDictionary[string,string]]::new([StringComparer]::OrdinalIgnoreCase)
foreach ($entry in [Environment]::GetEnvironmentVariables().GetEnumerator()) {
  if ($entry.Key -notmatch 'TOKEN|SECRET|PASSWORD|API_KEY|NODE_OPTIONS') { $environment[[string]$entry.Key] = [string]$entry.Value }
}
$block = (($environment.GetEnumerator() | ForEach-Object { $_.Key + '=' + $_.Value }) -join "`0") + "`0`0"
$job = [SmokeJob]::new()
try {
  $job.Start($node,$line,$repo,$block)
  $deadline = [DateTime]::UtcNow.AddMinutes(80)
  while (-not $job.Wait(100)) { if ([DateTime]::UtcNow -gt $deadline) { throw 'Release workload timeout' } }
  if ($job.ExitCode -ne 0) { throw "Release workload failed: $($job.ExitCode)" }
} finally { try { $job.Stop() } finally { $job.Dispose() } }
