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

$taskkillFailureRoot = Start-Process powershell.exe -ArgumentList "-NoProfile", "-NonInteractive", "-Command", "Start-Sleep -Seconds 60" -PassThru -WindowStyle Hidden
$taskkillFailureCaptured = Start-Process powershell.exe -ArgumentList "-NoProfile", "-NonInteractive", "-Command", "Start-Sleep -Seconds 60" -PassThru -WindowStyle Hidden
try {
  $capturedProcessInfo = Get-CimInstance Win32_Process -Filter "ProcessId = $($taskkillFailureCaptured.Id)" -ErrorAction Stop
  $capturedIdentity = [pscustomobject]@{
    ProcessId = $taskkillFailureCaptured.Id
    CreationDate = [string]$capturedProcessInfo.CreationDate
  }
  $taskkillFailure = Stop-OwnedProcessTree -Process $taskkillFailureRoot -OwnedProcessIdentities @($capturedIdentity) -ProcessTreeUncertain $false -TaskkillFileName "missing-taskkill-for-cleanup-test.exe"
  Assert-True (-not $taskkillFailure.Stopped) "taskkill start failure must retain the profile"
  Assert-True ($taskkillFailure.Warning.Contains("taskkill could not start")) "taskkill start failure must preserve its original warning"
  Assert-True ($taskkillFailure.Warning.Contains("directly terminated")) "taskkill start failure must attempt direct root termination"
  Assert-True ($taskkillFailure.Warning.Contains("exact-identity termination")) "taskkill start failure must attempt captured identity termination"
  Assert-True ($taskkillFailureRoot.WaitForExit(5000)) "taskkill start failure must terminate the definitely owned root"
  Assert-True ($taskkillFailureCaptured.WaitForExit(5000)) "taskkill start failure must terminate exact captured identities"
} finally {
  if (-not $taskkillFailureRoot.HasExited) {
    $taskkillFailureRoot.Kill()
  }
  if (-not $taskkillFailureCaptured.HasExited) {
    $taskkillFailureCaptured.Kill()
  }
  $taskkillFailureRoot.Dispose()
  $taskkillFailureCaptured.Dispose()
}

$taskkillTimeoutRoot = Start-Process powershell.exe -ArgumentList "-NoProfile", "-NonInteractive", "-Command", "Start-Sleep -Seconds 60" -PassThru -WindowStyle Hidden
$taskkillTimeoutCaptured = Start-Process powershell.exe -ArgumentList "-NoProfile", "-NonInteractive", "-Command", "Start-Sleep -Seconds 60" -PassThru -WindowStyle Hidden
try {
  $capturedProcessInfo = Get-CimInstance Win32_Process -Filter "ProcessId = $($taskkillTimeoutCaptured.Id)" -ErrorAction Stop
  $capturedIdentity = [pscustomobject]@{
    ProcessId = $taskkillTimeoutCaptured.Id
    CreationDate = [string]$capturedProcessInfo.CreationDate
  }
  $forceTaskkillTimeout = { param($TaskkillProcess, $TimeoutMs) return $false }
  $taskkillTimeout = Stop-OwnedProcessTree -Process $taskkillTimeoutRoot -OwnedProcessIdentities @($capturedIdentity) -ProcessTreeUncertain $false -TaskkillFileName "powershell.exe" -WaitForTaskkillExit $forceTaskkillTimeout
  Assert-True (-not $taskkillTimeout.Stopped) "taskkill timeout must retain the profile"
  Assert-True ($taskkillTimeout.Warning.Contains("taskkill timed out")) "taskkill timeout must preserve its original warning"
  Assert-True ($taskkillTimeout.Warning.Contains("directly terminated")) "taskkill timeout must attempt direct root termination"
  Assert-True ($taskkillTimeout.Warning.Contains("exact-identity termination")) "taskkill timeout must attempt captured identity termination"
  Assert-True ($taskkillTimeoutRoot.WaitForExit(5000)) "taskkill timeout must terminate the definitely owned root"
  Assert-True ($taskkillTimeoutCaptured.WaitForExit(5000)) "taskkill timeout must terminate exact captured identities"
} finally {
  if (-not $taskkillTimeoutRoot.HasExited) {
    $taskkillTimeoutRoot.Kill()
  }
  if (-not $taskkillTimeoutCaptured.HasExited) {
    $taskkillTimeoutCaptured.Kill()
  }
  $taskkillTimeoutRoot.Dispose()
  $taskkillTimeoutCaptured.Dispose()
}

$taskkillNonzeroRoot = Start-Process powershell.exe -ArgumentList "-NoProfile", "-NonInteractive", "-Command", "Start-Sleep -Seconds 60" -PassThru -WindowStyle Hidden
$taskkillNonzeroCaptured = Start-Process powershell.exe -ArgumentList "-NoProfile", "-NonInteractive", "-Command", "Start-Sleep -Seconds 60" -PassThru -WindowStyle Hidden
try {
  $capturedProcessInfo = Get-CimInstance Win32_Process -Filter "ProcessId = $($taskkillNonzeroCaptured.Id)" -ErrorAction Stop
  $capturedIdentity = [pscustomobject]@{
    ProcessId = $taskkillNonzeroCaptured.Id
    CreationDate = [string]$capturedProcessInfo.CreationDate
  }
  $nonzeroTaskkillArguments = '/d /s /c "echo preserved-taskkill-output & exit /b 23"'
  $taskkillNonzero = Stop-OwnedProcessTree -Process $taskkillNonzeroRoot -OwnedProcessIdentities @($capturedIdentity) -ProcessTreeUncertain $false -TaskkillFileName "cmd.exe" -TaskkillArguments $nonzeroTaskkillArguments
  Assert-True (-not $taskkillNonzero.Stopped) "nonzero taskkill exit must retain the profile"
  Assert-True ($taskkillNonzero.Warning.Contains("taskkill exited with code 23")) "nonzero taskkill exit must preserve its exit code"
  Assert-True ($taskkillNonzero.Warning.Contains("preserved-taskkill-output")) "nonzero taskkill exit must preserve helper output"
  Assert-True ($taskkillNonzero.Warning.Contains("directly terminated")) "nonzero taskkill exit must attempt direct root termination"
  Assert-True ($taskkillNonzero.Warning.Contains("exact-identity termination")) "nonzero taskkill exit must attempt captured identity termination"
  Assert-True ($taskkillNonzeroRoot.WaitForExit(5000)) "nonzero taskkill exit must terminate the definitely owned root"
  Assert-True ($taskkillNonzeroCaptured.WaitForExit(5000)) "nonzero taskkill exit must terminate exact captured identities"
} finally {
  if (-not $taskkillNonzeroRoot.HasExited) {
    $taskkillNonzeroRoot.Kill()
  }
  if (-not $taskkillNonzeroCaptured.HasExited) {
    $taskkillNonzeroCaptured.Kill()
  }
  $taskkillNonzeroRoot.Dispose()
  $taskkillNonzeroCaptured.Dispose()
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

$script:syntheticProcesses = @(
  [pscustomobject]@{ ProcessId = 7001; ParentProcessId = 1; CreationDate = "replacement-root" },
  [pscustomobject]@{ ProcessId = 7002; ParentProcessId = 7001; CreationDate = "replacement-child" }
)
function Get-CimInstance {
  [CmdletBinding()]
  param(
    [Parameter(Position = 0)]
    [string]$ClassName,
    [int]$OperationTimeoutSec
  )

  return $script:syntheticProcesses
}

$rootMismatchRejected = $false
try {
  $null = Get-OwnedProcessTreeIdentities -RootProcessId 7001 -ExpectedRootCreationDate "original-root"
} catch {
  $rootMismatchRejected = $true
}
Assert-True $rootMismatchRejected "same-PID root replacement must reject its descendants"
$quiescenceMismatchRejected = $false
try {
  $null = Get-ProcessTreeQuiescenceSnapshot -RootProcessId 7001 -ProcessIdentities @([pscustomobject]@{ ProcessId = 7001; CreationDate = "original-root" })
} catch {
  $quiescenceMismatchRejected = $true
}
Assert-True $quiescenceMismatchRejected "same-PID root replacement must reject post-termination descendants"
$matchingSnapshot = @(Get-OwnedProcessTreeIdentities -RootProcessId 7001 -ExpectedRootCreationDate "replacement-root")
Assert-True ($matchingSnapshot.Count -eq 2) "matching root identity must capture its descendant"

function New-OwnedTauriLogCapture { throw "forced post-start log capture failure" }
$postStartStdout = [System.IO.Path]::GetTempFileName()
$postStartStderr = [System.IO.Path]::GetTempFileName()
$postStartProcess = $null
try {
  try {
    $null = Start-OwnedTauriProcess -Command "powershell.exe -NoProfile -NonInteractive -Command `"Start-Sleep -Seconds 60`"" -WorkingDirectory $PSScriptRoot -ProfilePath "$env:TEMP/kiki-post-start-test" -StdoutPath $postStartStdout -StderrPath $postStartStderr
    throw "post-start capture failure was not surfaced"
  } catch {
    $postStartProcess = $_.Exception.Data["OwnedProcess"]
    Assert-True ($null -ne $postStartProcess) "post-start failure must preserve the owned process handle for caller cleanup"
    Assert-True ([bool]$_.Exception.Data["ProcessTreeUncertain"]) "post-start failure must communicate process-tree uncertainty"
    Assert-True ($_.Exception.Message.Contains("forced post-start log capture failure")) "post-start failure must preserve its original error"
    Assert-True ($postStartProcess.WaitForExit(5000)) "post-start failure must attempt to terminate the owned process"
  }
} finally {
  if ($null -ne $postStartProcess) {
    if (-not $postStartProcess.HasExited) {
      $postStartProcess.Kill()
    }
    $postStartProcess.Dispose()
  }
  Remove-Item -LiteralPath $postStartStdout, $postStartStderr -Force -ErrorAction SilentlyContinue
}

Write-Host "run-e2e-launcher cleanup tests passed"
