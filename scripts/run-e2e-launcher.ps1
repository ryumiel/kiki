Param(
  [int]$TimeoutSeconds = 60,
  [string]$Spec = "",
  [switch]$Headed,
  [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$launcherDir = Join-Path $repoRoot "launcher"
$logDir = Join-Path $repoRoot "logs"
$timestamp = Get-Date -Format "yyyyMMdd-HHmmss"
$cdpUrl = "http://localhost:9222"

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

if (Test-CdpReady) {
  Write-Host "Tauri app already running (CDP on $cdpUrl). Skipping launch." -ForegroundColor Yellow
  $tauriProcess = $null
} else {
  Write-Host "Starting Tauri dev server..." -ForegroundColor Cyan
  $npmArgs = if ($SkipBuild) { "/c npm run dev" } else { "/c npm run tauri dev" }
  $tauriProcess = Start-Process -FilePath "cmd.exe" -ArgumentList $npmArgs -WorkingDirectory $launcherDir -RedirectStandardOutput $tauriLog -RedirectStandardError $tauriErrorLog -PassThru -NoNewWindow

  $startTime = Get-Date
  $deadline = $startTime.AddSeconds($TimeoutSeconds)
  Write-Host "Waiting for CDP endpoint ($cdpUrl)..." -ForegroundColor Gray

  while ((Get-Date) -lt $deadline) {
    if ($tauriProcess.HasExited) {
      Write-Error "Tauri process exited unexpectedly (exit code: $($tauriProcess.ExitCode))."
      if (Test-Path $tauriErrorLog) {
        Write-Host "--- Tauri stderr ---" -ForegroundColor Red
        Get-Content $tauriErrorLog -Tail 20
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
