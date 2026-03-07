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

if (Test-CdpReady) {
  Write-Host "Tauri app already running (CDP on $cdpUrl). Skipping launch." -ForegroundColor Yellow
  $tauriProcess = $null
} else {
  Stop-StaleLauncherViteIfOwned -Port $vitePort -WorkspaceRoot $repoRoot

  Write-Host "Starting Tauri dev server..." -ForegroundColor Cyan
  $tauriArgs = if ($SkipBuild) { "/c npm run dev" } else { "/c cargo tauri dev" }
  $tauriWorkDir = if ($SkipBuild) { $launcherDir } else { $repoRoot }
  $tauriProcess = Start-Process -FilePath "cmd.exe" -ArgumentList $tauriArgs -WorkingDirectory $tauriWorkDir -RedirectStandardOutput $tauriLog -RedirectStandardError $tauriErrorLog -PassThru -NoNewWindow

  $startTime = Get-Date
  $deadline = $startTime.AddSeconds($TimeoutSeconds)
  Write-Host "Waiting for CDP endpoint ($cdpUrl)..." -ForegroundColor Gray

  while ((Get-Date) -lt $deadline) {
    if ($tauriProcess.HasExited) {
      $exitCode = if ($null -ne $tauriProcess.ExitCode) { $tauriProcess.ExitCode } else { "unknown" }
      Write-Error "Tauri process exited unexpectedly (exit code: $exitCode)."
      if (Test-Path $tauriErrorLog) {
        Write-Host "--- Tauri stderr ---" -ForegroundColor Red
        Get-Content $tauriErrorLog -Tail 20
      }
      if (Test-Path $tauriLog) {
        Write-Host "--- Tauri stdout ---" -ForegroundColor Red
        Get-Content $tauriLog -Tail 20
      }
      exit 1
    }
    if (Test-CdpReady) {
      Write-Host "CDP ready." -ForegroundColor Green
      break
    }
    Start-Sleep -Seconds 2
  }

  if (-not (Test-CdpReady)) {
    Write-Error "CDP endpoint not ready after ${TimeoutSeconds}s. Check $tauriErrorLog"
    if ($tauriProcess -and !$tauriProcess.HasExited) {
      Stop-Process -Id $tauriProcess.Id -Force
    }
    exit 1
  }
}

$testExit = 1
try {
  Write-Host "Running Playwright E2E tests..." -ForegroundColor Cyan

  $playwrightArgs = @("playwright", "test", "--config", "e2e/playwright.config.ts")
  if ($Spec) {
    $playwrightArgs += "e2e/specs/$Spec"
  }
  if ($Headed) {
    $playwrightArgs += "--headed"
  }

  Push-Location $launcherDir
  & npx @playwrightArgs
  $testExit = $LASTEXITCODE
  Pop-Location

  if ($testExit -eq 0) {
    Write-Host "All E2E tests passed." -ForegroundColor Green
  } else {
    Write-Host "E2E tests failed (exit code: $testExit)." -ForegroundColor Red
  }
} finally {
  if ($tauriProcess -and !$tauriProcess.HasExited) {
    Write-Host "Stopping Tauri dev server..." -ForegroundColor Gray
    Stop-Process -Id $tauriProcess.Id -Force
    $children = Get-CimInstance Win32_Process | Where-Object { $_.ParentProcessId -eq $tauriProcess.Id } -ErrorAction SilentlyContinue
    foreach ($child in $children) {
      Stop-Process -Id $child.ProcessId -Force -ErrorAction SilentlyContinue
    }
  }
}

exit $testExit
