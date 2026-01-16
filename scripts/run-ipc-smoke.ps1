Param(
  [int]$TimeoutSeconds = 20,
  [string]$AgentLog = "logs/agent.log"
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$agentDir = Join-Path $repoRoot "agent-service"
$logDir = Join-Path $repoRoot "logs"
$agentLogPath = Join-Path $repoRoot $AgentLog

if (-not (Test-Path $logDir)) {
  New-Item -ItemType Directory -Path $logDir | Out-Null
}

if (Test-Path $agentLogPath) {
  Remove-Item $agentLogPath
}

Write-Host "Starting agent service..."
$agentErrorPath = Join-Path $logDir "agent-error.log"
$agentProcess = Start-Process -FilePath "cmd.exe" -ArgumentList "/c npm run dev" -WorkingDirectory $agentDir -RedirectStandardOutput $agentLogPath -RedirectStandardError $agentErrorPath -PassThru -NoNewWindow

try {
  $startTime = Get-Date
  $coreLog = Join-Path $logDir "core-smoke.log"
  if (Test-Path $coreLog) {
    Remove-Item $coreLog
  }

  Write-Host "Running core..."
  cmd /c "cargo run -p naval-aviation-core > `"$coreLog`" 2>&1"

  $deadline = $startTime.AddSeconds($TimeoutSeconds)
  while ((Get-Date) -lt $deadline) {
    if (Test-Path $agentLogPath) {
      $matches = Select-String -Path $agentLogPath -Pattern "Tool response received" -Quiet
      if ($matches) {
        Write-Host "IPC smoke test passed."
        exit 0
      }
    }
    Start-Sleep -Seconds 1
  }

  Write-Error "IPC smoke test failed: no tool response log found."
  exit 1
} finally {
  if ($agentProcess -and !$agentProcess.HasExited) {
    Stop-Process -Id $agentProcess.Id -Force
  }
}
