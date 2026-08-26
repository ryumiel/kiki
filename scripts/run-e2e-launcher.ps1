Param(
  [int]$TimeoutSeconds = 60,
  [string]$Spec = "",
  [switch]$Headed,
  [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$launcherDir = Join-Path $repoRoot "desktop"
$logDir = Join-Path $repoRoot "logs"
$timestamp = Get-Date -Format "yyyyMMdd-HHmmss"
$cdpUrl = "http://localhost:9222"

function Get-LauncherVitePort {
  param(
    [string]$LauncherDirectory,
    [int]$DefaultPort = 1420
  )

  if ($env:KIKI_LAUNCHER_VITE_PORT) {
    $fromEnv = 0
    if ([int]::TryParse($env:KIKI_LAUNCHER_VITE_PORT, [ref]$fromEnv)) {
      return $fromEnv
    }
    Write-Warning "Ignoring invalid KIKI_LAUNCHER_VITE_PORT='$($env:KIKI_LAUNCHER_VITE_PORT)'"
  }

  $viteConfigPath = Join-Path $LauncherDirectory "vite.config.ts"
  if (-not (Test-Path $viteConfigPath)) {
    return $DefaultPort
  }

  $content = Get-Content $viteConfigPath -Raw
  $match = [regex]::Match($content, 'server\s*:\s*\{[\s\S]*?port\s*:\s*(\d+)', [System.Text.RegularExpressions.RegexOptions]::IgnoreCase)
  if ($match.Success) {
    return [int]$match.Groups[1].Value
  }

  return $DefaultPort
}

$vitePort = Get-LauncherVitePort -LauncherDirectory $launcherDir

if (-not (Test-Path $logDir)) {
  New-Item -ItemType Directory -Path $logDir | Out-Null
}

$tauriLog = Join-Path $logDir "tauri-e2e-$timestamp.log"
$tauriErrorLog = Join-Path $logDir "tauri-e2e-error-$timestamp.log"
$taskkillTimeoutMs = 10000

function Test-CdpReady {
  try {
    $null = [System.Net.WebRequest]::Create("$cdpUrl/json/version").GetResponse()
    return $true
  } catch {
    return $false
  }
}

function Get-ListeningProcessId([int]$Port) {
  $conn = Get-NetTCPConnection -LocalPort $Port -State Listen -ErrorAction SilentlyContinue |
    Select-Object -First 1
  if ($null -eq $conn) {
    return $null
  }
  return [int]$conn.OwningProcess
}

function Stop-StaleLauncherViteIfOwned {
  param(
    [int]$Port,
    [string]$WorkspaceRoot
  )

  $owningPid = Get-ListeningProcessId -Port $Port
  if ($null -eq $owningPid) {
    return
  }

  $proc = Get-CimInstance Win32_Process -Filter "ProcessId = $owningPid" -ErrorAction SilentlyContinue
  if ($null -eq $proc) {
    return
  }

  $cmd = [string]$proc.CommandLine
  $workspaceNorm = ($WorkspaceRoot -replace '[\\]', '/').ToLowerInvariant()
  $cmdNorm = ($cmd -replace '[\\]', '/').ToLowerInvariant()

  $isLocalLauncherVite =
    (
      $cmdNorm.Contains("$workspaceNorm/desktop") -or
      $cmdNorm.Contains('/desktop/node_modules/')
    ) -and
    (
      $cmdNorm.Contains('/vite/bin/vite.js') -or
      $cmdNorm.Contains(' tauri dev')
    )

  if (-not $isLocalLauncherVite) {
    Write-Error "Port $Port is in use by PID $owningPid ($($proc.Name)). Refusing to kill non-local process."
    exit 1
  }

  Write-Error "Port $Port is in use by matching repository-local process PID $owningPid ($($proc.Name)). Refusing to stop a process not owned by this invocation."
  exit 1
}

function New-OwnedWebView2Profile {
  $profilePath = Join-Path ([System.IO.Path]::GetTempPath()) "kiki-webview2-e2e-$([guid]::NewGuid().ToString('N'))"
  New-Item -ItemType Directory -Path $profilePath -ErrorAction Stop | Out-Null
  return $profilePath
}

function Test-ProcessExited {
  param([System.Diagnostics.Process]$Process)

  if ($null -eq $Process) {
    return $true
  }

  try {
    $Process.Refresh()
    return $Process.HasExited
  } catch {
    return $false
  }
}

function Get-OwnedProcessTreeIdentities {
  param([int]$RootProcessId)

  $processes = @(Get-CimInstance Win32_Process -OperationTimeoutSec 5 -ErrorAction Stop)
  if ($null -eq ($processes | Where-Object { $_.ProcessId -eq $RootProcessId } | Select-Object -First 1)) {
    throw "root process PID $RootProcessId was not available for an owned-tree snapshot"
  }
  $pending = New-Object System.Collections.Queue
  $pending.Enqueue($RootProcessId)
  $seen = @{}

  while ($pending.Count -gt 0) {
    $processId = [int]$pending.Dequeue()
    if ($seen.ContainsKey($processId)) {
      continue
    }
    $seen[$processId] = $true
    foreach ($child in $processes | Where-Object { $_.ParentProcessId -eq $processId }) {
      $pending.Enqueue([int]$child.ProcessId)
    }
  }

  return @($seen.Keys | ForEach-Object {
    $capturedProcessId = [int]$_
    $processInfo = $processes | Where-Object { $_.ProcessId -eq $capturedProcessId } | Select-Object -First 1
    [pscustomobject]@{
      ProcessId = $capturedProcessId
      CreationDate = [string]$processInfo.CreationDate
    }
  })
}

function Merge-OwnedProcessTreeIdentities {
  param(
    [object[]]$KnownProcessIdentities,
    [int]$RootProcessId
  )

  return Merge-ProcessIdentities -KnownProcessIdentities $KnownProcessIdentities -AdditionalProcessIdentities (Get-OwnedProcessTreeIdentities -RootProcessId $RootProcessId)
}

function Merge-ProcessIdentities {
  param(
    [object[]]$KnownProcessIdentities,
    [object[]]$AdditionalProcessIdentities
  )

  return @(
    $KnownProcessIdentities + $AdditionalProcessIdentities |
      Group-Object { "$($_.ProcessId)|$($_.CreationDate)" } |
      ForEach-Object { $_.Group[0] }
  )
}

function Get-PostTerminationDescendantIdentities {
  param([int]$RootProcessId)

  $processes = @(Get-CimInstance Win32_Process -OperationTimeoutSec 5 -ErrorAction Stop)
  $pending = New-Object System.Collections.Queue
  $pending.Enqueue($RootProcessId)
  $seen = @{}

  while ($pending.Count -gt 0) {
    $parentProcessId = [int]$pending.Dequeue()
    foreach ($child in $processes | Where-Object { $_.ParentProcessId -eq $parentProcessId }) {
      $processId = [int]$child.ProcessId
      if ($seen.ContainsKey($processId)) {
        continue
      }
      $seen[$processId] = $child
      $pending.Enqueue($processId)
    }
  }

  return @($seen.Values | ForEach-Object {
    [pscustomobject]@{
      ProcessId = [int]$_.ProcessId
      CreationDate = [string]$_.CreationDate
    }
  })
}

function Test-ProcessTreeStopped {
  param([object[]]$ProcessIdentities)

  try {
    $processes = @(Get-CimInstance Win32_Process -OperationTimeoutSec 5 -ErrorAction Stop)
  } catch {
    return $false
  }
  foreach ($processIdentity in $ProcessIdentities) {
    $matchingProcess = $processes | Where-Object {
      $_.ProcessId -eq $processIdentity.ProcessId -and
      [string]$_.CreationDate -eq [string]$processIdentity.CreationDate
    } | Select-Object -First 1
    if ($null -ne $matchingProcess) {
      return $false
    }
  }
  return $true
}

function Wait-OwnedProcessTreeStopped {
  param([object[]]$ProcessIdentities)

  for ($attempt = 1; $attempt -le 10; $attempt++) {
    if (Test-ProcessTreeStopped -ProcessIdentities $ProcessIdentities) {
      return $true
    }
    if ($attempt -lt 10) {
      Start-Sleep -Milliseconds 250
    }
  }
  return $false
}

function Stop-OwnedProcessTree {
  param(
    [System.Diagnostics.Process]$Process,
    [object[]]$OwnedProcessIdentities,
    [bool]$ProcessTreeUncertain
  )

  if ($null -eq $Process) {
    return [pscustomobject]@{ Stopped = $true; Warning = $null }
  }

  $trackedProcessIdentities = @($OwnedProcessIdentities)
  if (Test-ProcessExited -Process $Process) {
    return [pscustomobject]@{ Stopped = $false; Warning = "root PID $($Process.Id) had already exited before termination; tree membership is unconfirmed" }
  }
  try {
    $trackedProcessIdentities = Merge-OwnedProcessTreeIdentities -KnownProcessIdentities $trackedProcessIdentities -RootProcessId $Process.Id
  } catch {
    $ProcessTreeUncertain = $true
  }
  if (Test-ProcessExited -Process $Process) {
    return [pscustomobject]@{ Stopped = $false; Warning = "root PID $($Process.Id) exited during the final tree snapshot; tree membership is unconfirmed" }
  }
  if ($trackedProcessIdentities.Count -eq 0) {
    return [pscustomobject]@{ Stopped = $false; Warning = "owned process tree was never captured for PID $($Process.Id)" }
  }
  if ($ProcessTreeUncertain) {
    return [pscustomobject]@{ Stopped = $false; Warning = "owned process tree snapshot was unavailable for PID $($Process.Id)" }
  }

  $taskkill = New-Object System.Diagnostics.Process
  $taskkill.StartInfo = New-Object System.Diagnostics.ProcessStartInfo
  $taskkill.StartInfo.FileName = "taskkill.exe"
  $taskkill.StartInfo.Arguments = "/PID $($Process.Id) /T /F"
  $taskkill.StartInfo.UseShellExecute = $false
  $taskkill.StartInfo.CreateNoWindow = $true
  $taskkill.StartInfo.RedirectStandardOutput = $true
  $taskkill.StartInfo.RedirectStandardError = $true

  try {
    if (-not $taskkill.Start()) {
      throw "taskkill did not start"
    }
  } catch {
    return [pscustomobject]@{ Stopped = $false; Warning = "taskkill could not start for PID $($Process.Id): $($_.Exception.Message)" }
  }

  $stdoutTask = $taskkill.StandardOutput.ReadToEndAsync()
  $stderrTask = $taskkill.StandardError.ReadToEndAsync()
  if (-not $taskkill.WaitForExit($taskkillTimeoutMs)) {
    try {
      $taskkill.Kill()
    } catch {
      # The exact taskkill helper may already have exited.
    }
    return [pscustomobject]@{ Stopped = $false; Warning = "taskkill timed out after ${taskkillTimeoutMs}ms for PID $($Process.Id)" }
  }
  $stdoutTask.Wait()
  $stderrTask.Wait()
  $taskkillExitCode = $taskkill.ExitCode
  $taskkillOutput = ("$($stdoutTask.Result)$($stderrTask.Result)").Trim()

  $detail = if ($taskkillExitCode -eq 0) {
    "taskkill completed for PID $($Process.Id)"
  } else {
    "taskkill exited with code $taskkillExitCode for PID $($Process.Id)"
  }
  if ($taskkillOutput) {
    $detail += ": $($taskkillOutput -replace '\s+', ' ')"
  }
  if ($taskkillExitCode -ne 0) {
    return [pscustomobject]@{ Stopped = $false; Warning = $detail }
  }
  try {
    $trackedProcessIdentities = Merge-ProcessIdentities -KnownProcessIdentities $trackedProcessIdentities -AdditionalProcessIdentities (Get-PostTerminationDescendantIdentities -RootProcessId $Process.Id)
  } catch {
    return [pscustomobject]@{ Stopped = $false; Warning = "post-termination process rescan was unavailable for PID $($Process.Id): $($_.Exception.Message)" }
  }
  if (Wait-OwnedProcessTreeStopped -ProcessIdentities $trackedProcessIdentities) {
    return [pscustomobject]@{ Stopped = $true; Warning = $null }
  }
  return [pscustomobject]@{ Stopped = $false; Warning = $detail }
}

function Start-OwnedTauriProcess {
  param(
    [string]$Command,
    [string]$WorkingDirectory,
    [string]$ProfilePath,
    [string]$StdoutPath,
    [string]$StderrPath
  )

  $stdoutStream = $null
  $stderrStream = $null
  $tauriProcess = New-Object System.Diagnostics.Process
  try {
    $stdoutStream = [System.IO.File]::Open($StdoutPath, [System.IO.FileMode]::Create, [System.IO.FileAccess]::Write, [System.IO.FileShare]::Read)
    $stderrStream = [System.IO.File]::Open($StderrPath, [System.IO.FileMode]::Create, [System.IO.FileAccess]::Write, [System.IO.FileShare]::Read)

    $tauriProcess.StartInfo = New-Object System.Diagnostics.ProcessStartInfo
    $tauriProcess.StartInfo.FileName = "cmd.exe"
    $tauriProcess.StartInfo.Arguments = "/d /s /c `"$Command`""
    $tauriProcess.StartInfo.WorkingDirectory = $WorkingDirectory
    $tauriProcess.StartInfo.UseShellExecute = $false
    $tauriProcess.StartInfo.CreateNoWindow = $true
    $tauriProcess.StartInfo.RedirectStandardOutput = $true
    $tauriProcess.StartInfo.RedirectStandardError = $true
    $tauriProcess.StartInfo.EnvironmentVariables["WEBVIEW2_USER_DATA_FOLDER"] = $ProfilePath

    if (-not $tauriProcess.Start()) {
      throw "Tauri process did not start"
    }

    return [pscustomobject]@{
      Process = $tauriProcess
      StdoutStream = $stdoutStream
      StderrStream = $stderrStream
      StdoutPump = $tauriProcess.StandardOutput.BaseStream.CopyToAsync($stdoutStream)
      StderrPump = $tauriProcess.StandardError.BaseStream.CopyToAsync($stderrStream)
      Closed = $false
    }
  } catch {
    if ($null -ne $stdoutStream) {
      $stdoutStream.Dispose()
    }
    if ($null -ne $stderrStream) {
      $stderrStream.Dispose()
    }
    $tauriProcess.Dispose()
    throw
  }
}

function Complete-TauriLogCapture {
  param($Capture)

  if ($null -eq $Capture -or $Capture.Closed) {
    return
  }

  $captureErrors = @()
  try {
    $Capture.StdoutPump.Wait()
    $Capture.StderrPump.Wait()
  } catch {
    $captureErrors += $_.Exception.Message
  }
  foreach ($stream in @($Capture.StdoutStream, $Capture.StderrStream)) {
    try {
      $stream.Dispose()
    } catch {
      $captureErrors += $_.Exception.Message
    }
  }
  $Capture.Closed = $true
  foreach ($captureError in $captureErrors) {
    Write-Warning "E2E cleanup: could not finish Tauri log capture: $captureError"
  }
}

function Remove-OwnedWebView2Profile {
  param([string]$ProfilePath)

  if ([string]::IsNullOrWhiteSpace($ProfilePath)) {
    return $null
  }

  $lastError = $null
  for ($attempt = 1; $attempt -le 3; $attempt++) {
    try {
      if (Test-Path -LiteralPath $ProfilePath) {
        Remove-Item -LiteralPath $ProfilePath -Recurse -Force -ErrorAction Stop
      }
      return $null
    } catch {
      $lastError = $_.Exception.Message
      if ($attempt -lt 3) {
        Start-Sleep -Milliseconds 250
      }
    }
  }
  return $lastError
}

function Invoke-OwnedCleanup {
  param(
    [System.Diagnostics.Process]$Process,
    [string]$ProfilePath,
    $LogCapture,
    [object[]]$OwnedProcessIdentities,
    [bool]$ProcessTreeUncertain
  )

  $stopResult = Stop-OwnedProcessTree -Process $Process -OwnedProcessIdentities $OwnedProcessIdentities -ProcessTreeUncertain $ProcessTreeUncertain
  if ($stopResult.Warning) {
    Write-Warning "E2E cleanup: $($stopResult.Warning)"
  }
  if (-not $stopResult.Stopped) {
    Write-Warning "E2E cleanup: retaining owned WebView2 profile because the process tree was not confirmed stopped: $ProfilePath"
    return
  }

  Complete-TauriLogCapture -Capture $LogCapture
  $removeError = Remove-OwnedWebView2Profile -ProfilePath $ProfilePath
  if ($removeError) {
    Write-Warning "E2E cleanup: could not remove owned WebView2 profile '$ProfilePath': $removeError"
  }
}

function Show-TauriLogs {
  if (Test-Path $tauriErrorLog) {
    Write-Host "--- Tauri stderr ---" -ForegroundColor Red
    Get-Content $tauriErrorLog -Tail 20
  }
  if (Test-Path $tauriLog) {
    Write-Host "--- Tauri stdout ---" -ForegroundColor Red
    Get-Content $tauriLog -Tail 20
  }
}

$tauriProcess = $null
$tauriLogCapture = $null
$ownedProfilePath = $null
$ownedProcessIdentities = @()
$ownedProcessTreeUncertain = $false
$testExit = 1
$launchReady = $false

try {
  if (Test-CdpReady) {
    Write-Host "Tauri app already running (CDP on $cdpUrl). Skipping launch." -ForegroundColor Yellow
    $launchReady = $true
  } else {
    if ($SkipBuild) {
      [Console]::Error.WriteLine("-SkipBuild requires an already-running CDP app at $cdpUrl; it cannot start Tauri on a cold path.")
    } else {
      Stop-StaleLauncherViteIfOwned -Port $vitePort -WorkspaceRoot $repoRoot
      $ownedProfilePath = New-OwnedWebView2Profile

      Write-Host "Starting Tauri dev server..." -ForegroundColor Cyan
      $tauriCommand = "cargo tauri dev"
      $tauriWorkDir = $repoRoot
      $tauriLogCapture = Start-OwnedTauriProcess -Command $tauriCommand -WorkingDirectory $tauriWorkDir -ProfilePath $ownedProfilePath -StdoutPath $tauriLog -StderrPath $tauriErrorLog
      $tauriProcess = $tauriLogCapture.Process
      try {
        $ownedProcessIdentities = Merge-OwnedProcessTreeIdentities -KnownProcessIdentities $ownedProcessIdentities -RootProcessId $tauriProcess.Id
      } catch {
        $ownedProcessTreeUncertain = $true
      }
    }

    if ($null -ne $tauriProcess) {
      $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
      Write-Host "Waiting for CDP endpoint ($cdpUrl)..." -ForegroundColor Gray

      while ((Get-Date) -lt $deadline) {
        if (-not (Test-ProcessExited -Process $tauriProcess)) {
          try {
            $ownedProcessIdentities = Merge-OwnedProcessTreeIdentities -KnownProcessIdentities $ownedProcessIdentities -RootProcessId $tauriProcess.Id
          } catch {
            $ownedProcessTreeUncertain = $true
          }
        }
        if (Test-ProcessExited -Process $tauriProcess) {
          $exitCode = if ($null -ne $tauriProcess.ExitCode) { $tauriProcess.ExitCode } else { "unknown" }
          [Console]::Error.WriteLine("Tauri process exited unexpectedly (exit code: $exitCode).")
          Show-TauriLogs
          break
        }
        if (Test-CdpReady) {
          Write-Host "CDP ready." -ForegroundColor Green
          $launchReady = $true
          break
        }
        Start-Sleep -Seconds 2
      }

      if (-not $launchReady -and -not (Test-ProcessExited -Process $tauriProcess)) {
        [Console]::Error.WriteLine("CDP endpoint not ready after ${TimeoutSeconds}s. Check $tauriErrorLog")
        Show-TauriLogs
      }
    }
  }

  if ($launchReady) {
    Write-Host "Running Playwright E2E tests..." -ForegroundColor Cyan

    $playwrightArgs = @("playwright", "test", "--config", "e2e/playwright.config.ts")
    if ($Spec) {
      $playwrightArgs += "e2e/specs/$Spec"
    }
    if ($Headed) {
      $playwrightArgs += "--headed"
    }

    Push-Location $launcherDir
    try {
      & npx @playwrightArgs
      $testExit = $LASTEXITCODE
    } finally {
      Pop-Location
    }

    if ($testExit -eq 0) {
      Write-Host "All E2E tests passed." -ForegroundColor Green
    } else {
      Write-Host "E2E tests failed (exit code: $testExit)." -ForegroundColor Red
    }
  }
} catch {
  [Console]::Error.WriteLine("E2E launcher failed: $($_.Exception.Message)")
  $testExit = 1
} finally {
  if ($null -ne $tauriProcess -or $null -ne $ownedProfilePath) {
    Invoke-OwnedCleanup -Process $tauriProcess -ProfilePath $ownedProfilePath -LogCapture $tauriLogCapture -OwnedProcessIdentities $ownedProcessIdentities -ProcessTreeUncertain $ownedProcessTreeUncertain
  }
}

exit $testExit
