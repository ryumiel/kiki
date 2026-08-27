$ErrorActionPreference = "Stop"

. "$PSScriptRoot/run-e2e-launcher.ps1"

function Assert-True {
  param(
    [bool]$Condition,
    [string]$Message
  )

  if (-not $Condition) {
    throw $Message
  }
}

$ownedRoot = Start-Process powershell.exe -ArgumentList "-NoProfile", "-NonInteractive", "-Command", "Start-Sleep -Seconds 60" -PassThru -WindowStyle Hidden
$capturedDuringSnapshotFailure = Start-Process powershell.exe -ArgumentList "-NoProfile", "-NonInteractive", "-Command", "Start-Sleep -Seconds 60" -PassThru -WindowStyle Hidden
try {
  function Test-ProcessExited { return $false }
  function Merge-OwnedProcessTreeIdentities { throw "CIM unavailable" }

  $capturedProcessInfo = Get-CimInstance Win32_Process -Filter "ProcessId = $($capturedDuringSnapshotFailure.Id)" -ErrorAction Stop
  $capturedIdentity = [pscustomobject]@{
    ProcessId = $capturedDuringSnapshotFailure.Id
    CreationDate = [string]$capturedProcessInfo.CreationDate
  }
  $snapshotFailure = Stop-OwnedProcessTree -Process $ownedRoot -OwnedProcessIdentities @($capturedIdentity) -ProcessTreeUncertain $false
  Assert-True (-not $snapshotFailure.Stopped) "snapshot uncertainty must retain the profile"
  Assert-True ($snapshotFailure.Warning.Contains("directly terminated")) "snapshot uncertainty must report direct root termination"
  Assert-True ($snapshotFailure.Warning.Contains("exact-identity termination")) "snapshot uncertainty must report captured identity termination"
  Assert-True ($ownedRoot.WaitForExit(5000)) "snapshot uncertainty must terminate the definitely owned launcher root"
  Assert-True ($capturedDuringSnapshotFailure.WaitForExit(5000)) "snapshot uncertainty must terminate exact captured identities"
} finally {
  if (-not $ownedRoot.HasExited) {
    $ownedRoot.Kill()
  }
  if (-not $capturedDuringSnapshotFailure.HasExited) {
    $capturedDuringSnapshotFailure.Kill()
  }
  $ownedRoot.Dispose()
  $capturedDuringSnapshotFailure.Dispose()
}

$exactIdentityProcess = Start-Process powershell.exe -ArgumentList "-NoProfile", "-NonInteractive", "-Command", "Start-Sleep -Seconds 60" -PassThru -WindowStyle Hidden
try {
  $exactProcessInfo = Get-CimInstance Win32_Process -Filter "ProcessId = $($exactIdentityProcess.Id)" -ErrorAction Stop
  $exactIdentity = [pscustomobject]@{
    ProcessId = $exactIdentityProcess.Id
    CreationDate = [string]$exactProcessInfo.CreationDate
  }
  Stop-ValidatedTrackedProcesses -ProcessIdentities @($exactIdentity)
  Assert-True ($exactIdentityProcess.WaitForExit(5000)) "an exact PID and creation-time identity must be terminated"
} finally {
  if (-not $exactIdentityProcess.HasExited) {
    $exactIdentityProcess.Kill()
  }
  $exactIdentityProcess.Dispose()
}

$mismatchedIdentityProcess = Start-Process powershell.exe -ArgumentList "-NoProfile", "-NonInteractive", "-Command", "Start-Sleep -Seconds 60" -PassThru -WindowStyle Hidden
try {
  $mismatchedIdentity = [pscustomobject]@{
    ProcessId = $mismatchedIdentityProcess.Id
    CreationDate = "mismatched-creation-date"
  }
  Stop-ValidatedTrackedProcesses -ProcessIdentities @($mismatchedIdentity)
  Start-Sleep -Milliseconds 100
  $mismatchedIdentityProcess.Refresh()
  Assert-True (-not $mismatchedIdentityProcess.HasExited) "a reused PID with a mismatched creation time must not be terminated"
} finally {
  if (-not $mismatchedIdentityProcess.HasExited) {
    $mismatchedIdentityProcess.Kill()
  }
  $mismatchedIdentityProcess.Dispose()
}

$exitedRoot = Start-Process cmd.exe -ArgumentList "/d", "/c", "exit 0" -PassThru -WindowStyle Hidden
$exitedRoot.WaitForExit()
$script:validatedStopCalled = $false
function Test-ProcessExited { return $true }
function Stop-ValidatedTrackedProcesses { $script:validatedStopCalled = $true }
function Wait-OwnedProcessTreeQuiescent {
  return [pscustomobject]@{ Stopped = $true; Warning = $null }
}

$capturedIdentity = [pscustomobject]@{ ProcessId = 4343; CreationDate = "created" }
$exitedResult = Stop-OwnedProcessTree -Process $exitedRoot -OwnedProcessIdentities @($capturedIdentity) -ProcessTreeUncertain $false
Assert-True $script:validatedStopCalled "exited-root cleanup must validate and stop captured identities"
Assert-True $exitedResult.Stopped "exited-root cleanup must accept confirmed quiescence"

$script:validatedStopCalled = $false
$uncertainResult = Stop-OwnedProcessTree -Process $exitedRoot -OwnedProcessIdentities @($capturedIdentity) -ProcessTreeUncertain $true
Assert-True $script:validatedStopCalled "uncertain exited-root cleanup must still stop validated captured identities"
Assert-True (-not $uncertainResult.Stopped) "uncertain exited-root cleanup must retain the profile"
$exitedRoot.Dispose()

Write-Host "run-e2e-launcher cleanup tests passed"
