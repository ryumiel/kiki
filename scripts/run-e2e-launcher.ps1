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

  Write-Host "Stopping stale launcher dev process on port $Port (PID $owningPid)..." -ForegroundColor Yellow
  Stop-Process -Id $owningPid -Force -ErrorAction SilentlyContinue
  Start-Sleep -Seconds 1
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

function Stop-OwnedProcessTree {
  param([System.Diagnostics.Process]$Process)

  if ($null -eq $Process -or (Test-ProcessExited -Process $Process)) {
    return [pscustomobject]@{ Stopped = $true; Warning = $null }
  }

  $taskkillOutput = ""
  try {
    $taskkillOutput = (& taskkill.exe /PID $Process.Id /T /F 2>&1 | Out-String).Trim()
    $taskkillExitCode = $LASTEXITCODE
  } catch {
    if (Test-ProcessExited -Process $Process) {
      return [pscustomobject]@{ Stopped = $true; Warning = "taskkill could not start for PID $($Process.Id): $($_.Exception.Message)" }
    }
    return [pscustomobject]@{ Stopped = $false; Warning = "taskkill could not start for PID $($Process.Id): $($_.Exception.Message)" }
  }

  if ($taskkillExitCode -eq 0) {
    return [pscustomobject]@{ Stopped = $true; Warning = $null }
  }

  $detail = "taskkill exited with code $taskkillExitCode for PID $($Process.Id)"
  if ($taskkillOutput) {
    $detail += ": $($taskkillOutput -replace '\s+', ' ')"
  }
  if (Test-ProcessExited -Process $Process) {
    return [pscustomobject]@{ Stopped = $true; Warning = "$detail after the process had already exited." }
  }
  return [pscustomobject]@{ Stopped = $false; Warning = $detail }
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
    [string]$ProfilePath
  )

  $stopResult = Stop-OwnedProcessTree -Process $Process
  if ($stopResult.Warning) {
    Write-Warning "E2E cleanup: $($stopResult.Warning)"
  }
  if (-not $stopResult.Stopped) {
    Write-Warning "E2E cleanup: retaining owned WebView2 profile because the process tree was not confirmed stopped: $ProfilePath"
    return
  }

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
$ownedProfilePath = $null
$testExit = 1
$launchReady = $false

try {
  if (Test-CdpReady) {
    Write-Host "Tauri app already running (CDP on $cdpUrl). Skipping launch." -ForegroundColor Yellow
    $launchReady = $true
  } else {
    Stop-StaleLauncherViteIfOwned -Port $vitePort -WorkspaceRoot $repoRoot
    $ownedProfilePath = New-OwnedWebView2Profile

    Write-Host "Starting Tauri dev server..." -ForegroundColor Cyan
    $tauriCommand = if ($SkipBuild) { "npm run dev" } else { "cargo tauri dev" }
    $tauriWorkDir = if ($SkipBuild) { $launcherDir } else { $repoRoot }
    $tauriArgs = "/d /s /c `"set `"`"WEBVIEW2_USER_DATA_FOLDER=$ownedProfilePath`"`" && $tauriCommand`""
    $tauriProcess = Start-Process -FilePath "cmd.exe" -ArgumentList $tauriArgs -WorkingDirectory $tauriWorkDir -RedirectStandardOutput $tauriLog -RedirectStandardError $tauriErrorLog -PassThru -NoNewWindow

    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    Write-Host "Waiting for CDP endpoint ($cdpUrl)..." -ForegroundColor Gray

    while ((Get-Date) -lt $deadline) {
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
    Invoke-OwnedCleanup -Process $tauriProcess -ProfilePath $ownedProfilePath
  }
}

exit $testExit
