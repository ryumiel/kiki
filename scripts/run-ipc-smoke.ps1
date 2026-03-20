Param(
  [int]$TimeoutSeconds = 30,
  [string]$AgentLog = "logs/agent.log",
  [string]$BinaryPath = ""
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$agentDir = Join-Path $repoRoot "rio"
$logDir = Join-Path $repoRoot "logs"
$agentLogPath = Join-Path $repoRoot $AgentLog
$timestamp = Get-Date -Format "yyyyMMdd-HHmmss"

# Pick a random port for core WS to avoid conflicts
$coreWsPort = Get-Random -Minimum 7300 -Maximum 7399

if (-not (Test-Path $logDir)) {
  New-Item -ItemType Directory -Path $logDir | Out-Null
}

if (Test-Path $agentLogPath) {
  $agentLogPath = Join-Path $logDir "agent-$timestamp.log"
}

$coreProcess = $null
$agentProcess = $null

try {
  $startTime = Get-Date
  $coreLog = Join-Path $logDir "core-smoke-$timestamp.log"
  $coreErrorLog = Join-Path $logDir "core-smoke-error-$timestamp.log"

  # --- IPC auth token: use a shared token for smoke test ---
  $ipcToken = [System.Guid]::NewGuid().ToString("N") + [System.Guid]::NewGuid().ToString("N")
  $env:KIKI_IPC_TOKEN = $ipcToken
  Write-Host "IPC auth token set for smoke test."

  # --- Start CORE first so it binds the WS port before the agent connects ---
  Write-Host "Starting core on port $coreWsPort..."
  $env:CORE_WS_PORT = "$coreWsPort"
  # Ensure vosk DLLs are on PATH for the core binary
  $voskDir = Join-Path (Join-Path $repoRoot "third_party") "vosk-win64-0.3.45"
  if (Test-Path $voskDir) {
    $env:PATH = "$voskDir;$env:PATH"
  }
  if ($BinaryPath -and (Test-Path $BinaryPath)) {
    Write-Host "Using pre-built binary: $BinaryPath"
    $coreProcess = Start-Process -FilePath $BinaryPath -RedirectStandardOutput $coreLog -RedirectStandardError $coreErrorLog -PassThru -NoNewWindow
  } else {
    Write-Host "Building and running core via cargo..."
    $coreProcess = Start-Process -FilePath "cargo" -ArgumentList "run -p kiki-tools --bin kiki-cli" -WorkingDirectory $repoRoot -RedirectStandardOutput $coreLog -RedirectStandardError $coreErrorLog -PassThru -NoNewWindow
  }

  # Wait for core WS server to be ready
  # Check both stdout (println!) and stderr (env_logger) since structured
  # logging routes through env_logger which writes to stderr.
  $readyDeadline = $startTime.AddSeconds(15)
  $coreReady = $false
  while ((Get-Date) -lt $readyDeadline) {
    $ready = $false
    if (Test-Path $coreLog) {
      $ready = Select-String -Path $coreLog -Pattern "Server listening on ws://" -Quiet
    }
    if (-not $ready -and (Test-Path $coreErrorLog)) {
      $ready = Select-String -Path $coreErrorLog -Pattern "Server listening on ws://" -Quiet
    }
    if ($ready) {
      Write-Host "Core WS server ready."
      $coreReady = $true
      break
    }
    # Check for early exit (build/startup failure)
    if ($coreProcess.HasExited) {
      $errContent = ""
      if (Test-Path $coreErrorLog) { $errContent = Get-Content $coreErrorLog -Raw }
      Write-Error "Core process exited prematurely (code $($coreProcess.ExitCode)). Stderr: $errContent"
      exit 1
    }
    Start-Sleep -Milliseconds 500
  }

  if (-not $coreReady) {
    $errContent = ""
    if (Test-Path $coreErrorLog) { $errContent = Get-Content $coreErrorLog -Raw }
    Write-Error "Core WS server did not start within 15s. Stderr: $errContent"
    exit 1
  }

  # --- Start agent, pointing it at the core's random port ---
  Write-Host "Starting agent service (connecting to core on port $coreWsPort)..."
  $agentErrorPath = Join-Path $logDir "agent-error.log"
  $env:CORE_WS_URL = "ws://127.0.0.1:$coreWsPort"
  $env:CORE_HTTP_URL = "http://127.0.0.1:0"
  $agentProcess = Start-Process -FilePath "npm.cmd" -ArgumentList "run dev" -WorkingDirectory $agentDir -RedirectStandardOutput $agentLogPath -RedirectStandardError $agentErrorPath -PassThru -NoNewWindow

  # Wait for the bidirectional handshake
  $deadline = $startTime.AddSeconds($TimeoutSeconds)
  while ((Get-Date) -lt $deadline) {
    $agentMatch = $false
    if (Test-Path $agentLogPath) {
      $agentMatch = Select-String -Path $agentLogPath -Pattern "Connected to core" -Quiet
    }
    $coreMatch = $false
    if (Test-Path $coreLog) {
      $coreMatch = Select-String -Path $coreLog -Pattern "Client handshake: role=agent" -Quiet
    }
    if (-not $coreMatch -and (Test-Path $coreErrorLog)) {
      $coreMatch = Select-String -Path $coreErrorLog -Pattern "Client handshake: role=agent" -Quiet
    }
    if ($agentMatch -and $coreMatch) {
      Write-Host "IPC smoke test passed."
      exit 0
    }
    Start-Sleep -Seconds 1
  }

  Write-Error "IPC smoke test failed: no IPC handshake detected within ${TimeoutSeconds}s."
  exit 1
} finally {
  # Use taskkill /T to kill entire process trees (npm spawns child node processes)
  if ($coreProcess) {
    taskkill /F /T /PID $coreProcess.Id 2>$null
  }
  if ($agentProcess) {
    taskkill /F /T /PID $agentProcess.Id 2>$null
  }
}
