Param(
  [int]$TimeoutSeconds = 20,
  [string]$AgentLog = "logs/agent.log",
  [string]$BinaryPath = ""
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$agentDir = Join-Path $repoRoot "agent-service"
$logDir = Join-Path $repoRoot "logs"
$agentLogPath = Join-Path $repoRoot $AgentLog
$timestamp = Get-Date -Format "yyyyMMdd-HHmmss"
$agentPort = Get-Random -Minimum 7200 -Maximum 7299

if (-not (Test-Path $logDir)) {
  New-Item -ItemType Directory -Path $logDir | Out-Null
}

if (Test-Path $agentLogPath) {
  $agentLogPath = Join-Path $logDir "agent-$timestamp.log"
}

Write-Host "Starting agent service..."
$agentErrorPath = Join-Path $logDir "agent-error.log"
$agentProcess = Start-Process -FilePath "cmd.exe" -ArgumentList "/c set AGENT_WS_PORT=$agentPort&& npm run dev" -WorkingDirectory $agentDir -RedirectStandardOutput $agentLogPath -RedirectStandardError $agentErrorPath -PassThru -NoNewWindow

$coreProcess = $null

try {
  $startTime = Get-Date
  $coreLog = Join-Path $logDir "core-smoke-$timestamp.log"
  $coreErrorLog = Join-Path $logDir "core-smoke-error-$timestamp.log"

  $readyDeadline = $startTime.AddSeconds(10)
  while ((Get-Date) -lt $readyDeadline) {
    if (Test-Path $agentLogPath) {
      $ready = Select-String -Path $agentLogPath -Pattern "Agent WS server listening" -Quiet
      if ($ready) {
        break
      }
    }
    Start-Sleep -Milliseconds 500
  }

   Write-Host "Starting core..."
   $env:AGENT_WS_PORT = $agentPort
   if ($BinaryPath -and (Test-Path $BinaryPath)) {
     Write-Host "Using pre-built binary: $BinaryPath"
     $coreProcess = Start-Process -FilePath $BinaryPath -RedirectStandardOutput $coreLog -RedirectStandardError $coreErrorLog -PassThru -NoNewWindow
   } else {
     Write-Host "Building and running core via cargo..."
     $coreProcess = Start-Process -FilePath "cmd.exe" -ArgumentList "/c cargo run -p naval-aviation-core" -WorkingDirectory $repoRoot -RedirectStandardOutput $coreLog -RedirectStandardError $coreErrorLog -PassThru -NoNewWindow
   }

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
    if ($agentMatch -and $coreMatch) {
      Write-Host "IPC smoke test passed."
      exit 0
    }
    Start-Sleep -Seconds 1
  }

  Write-Error "IPC smoke test failed: no IPC handshake detected within ${TimeoutSeconds}s."
  exit 1
} finally {
  if ($agentProcess -and !$agentProcess.HasExited) {
    Stop-Process -Id $agentProcess.Id -Force
  }
  if ($coreProcess -and !$coreProcess.HasExited) {
    Stop-Process -Id $coreProcess.Id -Force
  }
}
