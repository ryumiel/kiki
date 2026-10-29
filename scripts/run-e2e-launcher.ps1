Param(
  [int]$TimeoutSeconds = 60,
  [string]$Spec = "",
  [switch]$Headed,
  [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"

function Invoke-LauncherQualification {
  param(
    [int]$TimeoutSeconds = 60,
    [string]$Spec = "",
    [switch]$Headed,
    [switch]$SkipBuild
  )
  if ($SkipBuild) {
    throw "-SkipBuild cannot establish owned native qualification; use an isolated full launch."
  }
  if ($TimeoutSeconds -le 0) { throw "TimeoutSeconds must be positive." }
  $launcherDir = Join-Path (Split-Path -Parent $PSScriptRoot) "desktop"
  $previousTimeout = $env:E2E_CDP_TIMEOUT_MS
  $cliPath = Join-Path $launcherDir "node_modules/playwright/cli.js"
  if (-not (Test-Path -LiteralPath $cliPath -PathType Leaf)) { throw "Install locked desktop dependencies before qualification." }
  $playwrightArgs = @($cliPath, "test", "--config", "e2e/playwright.config.ts")
  if ($Spec) { $playwrightArgs += "e2e/specs/$Spec" }
  if ($Headed) { $playwrightArgs += "--headed" }
  Push-Location $launcherDir
  try {
    $env:E2E_CDP_TIMEOUT_MS = [string]($TimeoutSeconds * 1000)
    # Canonical TypeScript setup owns startup, endpoints, data and teardown.
    & node @playwrightArgs | Out-Host
    return $LASTEXITCODE
  } finally {
    $env:E2E_CDP_TIMEOUT_MS = $previousTimeout
    Pop-Location
  }
}

if ($MyInvocation.InvocationName -eq '.') { return }
exit (Invoke-LauncherQualification -TimeoutSeconds $TimeoutSeconds -Spec $Spec -Headed:$Headed -SkipBuild:$SkipBuild)
