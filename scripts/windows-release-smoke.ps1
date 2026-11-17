Param(
  [Parameter(Mandatory=$true)][string]$Executable,
  [Parameter(Mandatory=$true)][string]$Diagnostics,
  [ValidateRange(1,120)][int]$TimeoutSeconds = 30
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Net.Http
$repo = Split-Path -Parent $PSScriptRoot
$Executable = (Resolve-Path -LiteralPath $Executable).Path
if (Test-Path -LiteralPath $Diagnostics) { throw 'Use new smoke diagnostics' }
$null = New-Item -ItemType Directory -Path $Diagnostics
$data = Join-Path $Diagnostics 'data'
$null = New-Item -ItemType Directory -Path (Join-Path $data 'config')
[IO.File]::WriteAllText((Join-Path $data 'config/desktop-client.json'), '{"deployment_mode":"local_runtime"}', [Text.UTF8Encoding]::new($false))
if (-not ('SmokeJob' -as [type])) { Add-Type -Path (Join-Path $PSScriptRoot 'smoke-job.cs') }
$listeners = @()
try {
  foreach ($n in 1..3) {
    $listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
    $listener.Start(); $listeners += $listener
  }
  $ports = @($listeners | ForEach-Object { $_.LocalEndpoint.Port })
} finally { foreach ($listener in $listeners) { $listener.Stop() } }
$token = [Guid]::NewGuid().ToString('N') + [Guid]::NewGuid().ToString('N')
$environment = [Collections.Generic.SortedDictionary[string,string]]::new([StringComparer]::OrdinalIgnoreCase)
foreach ($name in @('SystemRoot','WINDIR','PATH','PATHEXT','TEMP','TMP')) {
  $value = [Environment]::GetEnvironmentVariable($name)
  if ($null -ne $value) { $environment[$name] = $value }
}
$profile = Join-Path $Diagnostics 'webview-profile'
$environment['WEBVIEW2_USER_DATA_FOLDER'] = $profile
$environment['KIKI_DATA_DIR'] = $data
$environment['KIKI_IPC_TOKEN'] = $token
$environment['CORE_BIND_ADDR'] = '127.0.0.1'
$environment['CORE_WS_PORT'] = "$($ports[0])"
$environment['CORE_HTTP_PORT'] = "$($ports[1])"
$environment['CORE_AUDIO_WS_PORT'] = "$($ports[2])"
$environment['KIKI_DISABLE_JOYSTICK_LISTENER'] = '1'
$environment['RUST_LOG'] = 'info'
$block = (($environment.GetEnumerator() | ForEach-Object { $_.Key + '=' + $_.Value }) -join "`0") + "`0`0"
$record = @{ executable=$Executable; success=$false; readiness='not-observed'; cleanup='unknown'; shutdown='owned Job Object termination; no graceful-exit claim' }
$job = [SmokeJob]::new()
$client = [Net.Http.HttpClient]::new()
$client.Timeout = [TimeSpan]::FromSeconds(1)
try {
  if ([IO.Path]::GetFileName($Executable) -in @('kiki-desktop.exe', 'kiki-integration.exe')) {
    $initializer = [SmokeJob]::new()
    try {
      $initializer.Start($Executable, ('"' + $Executable + '" --initialize-identity'), $repo, $block)
      if (-not $initializer.Wait($TimeoutSeconds * 1000)) { throw 'Identity initialization timeout' }
      if ($initializer.ExitCode -ne 0) { throw "Identity initialization failed: $($initializer.ExitCode)" }
    } finally { try { $initializer.Stop() } finally { $initializer.Dispose() } }
  }
  $job.Start($Executable, ('"' + $Executable + '"'), $repo, $block)
  $record.pid = $job.ProcessId
  $deadline = [DateTime]::UtcNow.AddSeconds($TimeoutSeconds)
  while ($true) {
    if ($job.Wait(0)) { throw "Early native exit: $($job.ExitCode)" }
    if ([DateTime]::UtcNow -gt $deadline) { throw 'Native readiness timeout' }
    try {
      $health = $client.GetAsync("http://127.0.0.1:$($ports[1])/health").GetAwaiter().GetResult()
    } catch { Start-Sleep -Milliseconds 50; continue }
    if ([int]$health.StatusCode -ne 200) { throw 'Native health failed' }
    $body = $health.Content.ReadAsStringAsync().GetAwaiter().GetResult() | ConvertFrom-Json
    if ($body.status -ne 'ok' -or $null -eq $body.uptime_seconds) { throw 'Malformed native health' }
    $stateUrl = "http://127.0.0.1:$($ports[1])/v1/state"
    $unauthorized = $client.GetAsync($stateUrl).GetAwaiter().GetResult()
    if ([int]$unauthorized.StatusCode -ne 401) { throw 'Native state accepted without token' }
    $client.DefaultRequestHeaders.Authorization = [Net.Http.Headers.AuthenticationHeaderValue]::new('Bearer',$token)
    $authorized = $client.GetAsync($stateUrl).GetAwaiter().GetResult()
    if ([int]$authorized.StatusCode -ne 200) { throw 'Readiness does not belong to this attempt' }
    $record.readiness = 'authenticated normal native runtime; no simulation'
    break
  }
  $record.success = $true
} catch {
  $record.error = $_.Exception.Message
  throw
} finally {
  try { $job.Stop(); $record.cleanup = 'owned Job Object reached zero active processes' }
  catch { $record.success = $false; $record.cleanup = 'failed'; throw }
  finally {
    $job.Dispose(); $client.Dispose()
    [IO.File]::WriteAllText((Join-Path $Diagnostics 'report.json'), ($record | ConvertTo-Json -Depth 6), [Text.UTF8Encoding]::new($false))
  }
}
