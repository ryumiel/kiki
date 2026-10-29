$ErrorActionPreference = "Stop"
. (Join-Path $PSScriptRoot "run-e2e-launcher.ps1")

# No application is spawned here: native process identity/cleanup tests live
# beside the single lifecycle owner in desktop/e2e/global-setup.test.ts.
$originalLocation = (Get-Location).Path
$originalTimeout = $env:E2E_CDP_TIMEOUT_MS
$script:observedArgs = @()
function global:node {
  $script:observedArgs = @($args)
  if ($env:E2E_CDP_TIMEOUT_MS -ne "12000") { throw "Timeout not forwarded" }
  if ((Split-Path -Leaf (Get-Location).Path) -ne "desktop") { throw "Wrong qualification cwd" }
  $global:LASTEXITCODE = 17
}
try {
  $code = Invoke-LauncherQualification -TimeoutSeconds 12 -Spec "ptt-smoke.spec.ts" -Headed
  if ($code -ne 17) { throw "Playwright failure was not propagated" }
  $expected = @((Join-Path (Split-Path -Parent $PSScriptRoot) "desktop/node_modules/playwright/cli.js"), "test", "--config", "e2e/playwright.config.ts", "e2e/specs/ptt-smoke.spec.ts", "--headed")
  if (($script:observedArgs -join '|') -ne ($expected -join '|')) { throw "Incorrect Playwright arguments" }
  if ((Get-Location).Path -ne $originalLocation) { throw "cwd was not restored" }
  if ($env:E2E_CDP_TIMEOUT_MS -ne $originalTimeout) { throw "environment was not restored" }
  $rejected = $false
  try { Invoke-LauncherQualification -SkipBuild } catch { $rejected = $true }
  if (-not $rejected) { throw "Ambient SkipBuild qualification was accepted" }
  function global:node { throw "forced launcher failure" }
  $rejected = $false
  try { Invoke-LauncherQualification -TimeoutSeconds 12 } catch { $rejected = $true }
  if (-not $rejected -or (Get-Location).Path -ne $originalLocation -or $env:E2E_CDP_TIMEOUT_MS -ne $originalTimeout) { throw "failure teardown did not restore caller state" }
  Write-Host "Launcher delegates lifecycle, propagates failures and restores caller state."
} finally {
  Remove-Item Function:\node
  $env:E2E_CDP_TIMEOUT_MS = $originalTimeout
}
