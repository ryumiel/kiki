Param(
  [int]$TimeoutSeconds = 20,
  [string]$AgentLog = "logs/agent.log"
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

try {
  $startTime = Get-Date
  $coreLog = Join-Path $logDir "core-smoke-$timestamp.log"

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

  Write-Host "Running core..."
  $vsWhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
  $coreCommand = "cargo run -p naval-aviation-core > `"$coreLog`" 2>&1"
  if (Test-Path $vsWhere) {
    $vsPath = & $vsWhere -latest -products * -requires Microsoft.Component.MSBuild -property installationPath
    $devShell = Join-Path $vsPath "Common7\Tools\Launch-VsDevShell.ps1"
    if (Test-Path $devShell) {
      $env:AGENT_WS_PORT = $agentPort
      & $devShell -Arch amd64 -HostArch amd64 -SkipAutomaticLocation | Out-Null
      cmd /c "cargo run -p naval-aviation-core > `"$coreLog`" 2>&1"
    } else {
      cmd /c "set AGENT_WS_PORT=$agentPort&& $coreCommand"
    }
  } else {
    cmd /c "set AGENT_WS_PORT=$agentPort&& $coreCommand"
  }

  $deadline = $startTime.AddSeconds($TimeoutSeconds)
  while ((Get-Date) -lt $deadline) {
    $agentMatch = $false
    if (Test-Path $agentLogPath) {
      $agentMatch = Select-String -Path $agentLogPath -Pattern "Tool response received" -Quiet
    }
    $coreMatch = $false
    if (Test-Path $coreLog) {
      $coreMatch = Select-String -Path $coreLog -Pattern 'recipient":"Agent"' -Quiet
    }
    if ($agentMatch -or $coreMatch) {
      Write-Host "IPC smoke test passed."
      exit 0
    }
    Start-Sleep -Seconds 1
  }

  Write-Error "IPC smoke test failed: no IPC log found."
  exit 1
} finally {
  if ($agentProcess -and !$agentProcess.HasExited) {
    Stop-Process -Id $agentProcess.Id -Force
  }
}
