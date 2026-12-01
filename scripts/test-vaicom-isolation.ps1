# Explicit Windows qualification of automated VAICOM transport isolation.
# Ordinary tests never bind production ports; this command owns silent sentinels.
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
$RepoRoot = Split-Path $PSScriptRoot -Parent
$Listeners = @()
$Children = @()
$CoreSentinel = $null
$OriginalPeerManifest = $env:KIKI_RIO_E2E_PEER_MANIFEST
$LogDir = Join-Path ([IO.Path]::GetTempPath()) ([Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $LogDir | Out-Null
try {
    if ($env:KIKI_E2E_LIVE_CORE -eq '1') { throw 'Isolation qualification cannot enable live Core mode' }
    $NetworkSource = Get-Content -Raw (Join-Path $RepoRoot 'crates/kiki-core/src/config_registry.rs')
    $DefaultBlock = [regex]::Match($NetworkSource, '(?s)impl Default for NetworkConfig.*?\r?\n}')
    $ControlPort = [regex]::Match($DefaultBlock.Value, '(?m)^\s+ws_port: (\d+),')
    if (-not $ControlPort.Success) { throw 'Could not resolve the production Core control port' }
    $CoreSentinel = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, [int]$ControlPort.Groups[1].Value)
    $CoreSentinel.Server.ExclusiveAddressUse = $true
    $CoreSentinel.Start()
    # Source constants own the production port set; do not duplicate it here.
    $PortSource = Get-Content -Raw (Join-Path $RepoRoot 'crates/kiki-dcs/src/vaicom/mod.rs')
    $PortDefinitions = [regex]::Matches($PortSource, 'pub const VAICOM_(?:DEFAULT|STATE|EVENTS)_PORT: u16 = (\d+);')
    if ($PortDefinitions.Count -ne 3) { throw 'Could not resolve all VAICOM production ports' }
    foreach ($PortMatch in $PortDefinitions) {
        $Socket = [Net.Sockets.UdpClient]::new([Net.Sockets.AddressFamily]::InterNetwork)
        $Listeners += $Socket
        $Socket.ExclusiveAddressUse = $true
        $Socket.Client.Bind([Net.IPEndPoint]::new([Net.IPAddress]::Loopback, [int]$PortMatch.Groups[1].Value))
    }

    # Compile once, then launch test executables directly so Cargo cannot
    # serialize independent copies behind a build lock.
    $Suites = @(
        @('-p', 'kiki-dcs', '--lib', 'vaicom::'),
        @('-p', 'kiki-dcs', '--test', 'vaicom_integration'),
        @('-p', 'kiki-runtime', '--no-default-features', '--lib', 'journey_tests')
    )
    Push-Location $RepoRoot
    try {
        $SuiteIndex = 0
        foreach ($Suite in $Suites) {
            $BuildArgs = @('test') + $Suite + @('--locked', '--no-run', '--message-format=json')
            $BuildOutput = & cargo @BuildArgs
            if ($LASTEXITCODE -ne 0) { throw 'Isolation suite build failed' }
            $Executables = @($BuildOutput | ForEach-Object { $_ | ConvertFrom-Json } |
                Where-Object { $_.reason -eq 'compiler-artifact' -and $_.profile.test -and $_.executable } |
                ForEach-Object { $_.executable } | Select-Object -Unique)
            if ($Executables.Count -ne 1) { throw 'Expected one test executable per isolation suite' }
            $TestArgs = @()
            if ($Suite[-1] -eq 'vaicom::') { $TestArgs = @('vaicom::') }
            if ($Suite[-1] -eq 'journey_tests') { $TestArgs = @('journey_tests') }
            # Rust integration scenario paths are relative to their crate.
            $TestCwd = if ($Suite -contains 'kiki-dcs') { Join-Path $RepoRoot 'crates/kiki-dcs' } else { $RepoRoot }
            foreach ($Copy in 1..2) {
                $OutPath = Join-Path $LogDir "$SuiteIndex-$Copy.out"
                $ErrPath = Join-Path $LogDir "$SuiteIndex-$Copy.err"
                $StartArgs = @{
                    FilePath = $Executables[0]
                    WorkingDirectory = $TestCwd
                    PassThru = $true
                    WindowStyle = 'Hidden'
                    RedirectStandardOutput = $OutPath
                    RedirectStandardError = $ErrPath
                }
                if ($TestArgs.Count) { $StartArgs.ArgumentList = $TestArgs }
                $Children += Start-Process @StartArgs
            }
            $SuiteIndex++
        }
    } finally { Pop-Location }

    $Node = (Get-Command node -ErrorAction Stop).Source
    $Vitest = Join-Path $RepoRoot 'node_modules/vitest/vitest.mjs'
    if (-not $OriginalPeerManifest) {
        $env:KIKI_RIO_E2E_PEER_MANIFEST = Join-Path $LogDir 'rio-peer.json'
        & $Node (Join-Path $RepoRoot 'scripts/prepare-core-peer.cjs')
        if ($LASTEXITCODE -ne 0) { throw 'Isolation Core peer preparation failed' }
    }
    $RioArgs = @(('"' + $Vitest + '"'), 'run', '--config', 'scripts/vaicom-isolation.vitest.config.mjs')
    foreach ($Copy in 1..2) {
        $Children += Start-Process -FilePath $Node -ArgumentList $RioArgs -WorkingDirectory $RepoRoot -PassThru -WindowStyle Hidden -RedirectStandardOutput (Join-Path $LogDir "rio-$Copy.out") -RedirectStandardError (Join-Path $LogDir "rio-$Copy.err")
    }
    $Deadline = [DateTime]::UtcNow.AddMinutes(5)
    while (@($Children | Where-Object { -not $_.HasExited }).Count) {
        if ($CoreSentinel.Pending()) { throw 'Automated tests connected to the production Core endpoint' }
        foreach ($Listener in $Listeners) {
            if ($Listener.Available -ne 0) {
                $Remote = [Net.IPEndPoint]::new([Net.IPAddress]::Any, 0)
                $Packet = $Listener.Receive([ref]$Remote)
                $PacketType = ([Text.Encoding]::UTF8.GetString($Packet) | ConvertFrom-Json).type
                $Sender = Get-NetUDPEndpoint -LocalPort $Remote.Port -ErrorAction SilentlyContinue
                throw "Traffic reached production endpoint $($Listener.Client.LocalEndPoint); type $PacketType; sender PID $($Sender.OwningProcess)"
            }
        }
        if ([DateTime]::UtcNow -gt $Deadline) { throw 'Isolation test processes timed out' }
        Start-Sleep -Milliseconds 20
    }
    foreach ($Child in $Children) {
        $Child.WaitForExit()
        if ($Child.ExitCode -ne 0) { throw "Isolation test process failed: $($Child.Id), exit $($Child.ExitCode)" }
    }
    foreach ($Listener in $Listeners) {
        if ($Listener.Available -ne 0) {
                $Remote = [Net.IPEndPoint]::new([Net.IPAddress]::Any, 0)
                $Packet = $Listener.Receive([ref]$Remote)
                $PacketType = ([Text.Encoding]::UTF8.GetString($Packet) | ConvertFrom-Json).type
                $Sender = Get-NetUDPEndpoint -LocalPort $Remote.Port -ErrorAction SilentlyContinue
                throw "Traffic reached production endpoint $($Listener.Client.LocalEndPoint); type $PacketType; sender PID $($Sender.OwningProcess)"
            }
    }
    if ($CoreSentinel.Pending()) { throw 'Automated tests connected to the production Core endpoint' }
    Write-Host 'PASS: two copies of each DCS/VAICOM and Rio IPC suite; all production sentinels silent.'
} finally {
    $env:KIKI_RIO_E2E_PEER_MANIFEST = $OriginalPeerManifest
    foreach ($Child in $Children) {
        if (-not $Child.HasExited) { $Child.Kill($true) }
        $Child.WaitForExit()
        $Child.Dispose()
    }
    foreach ($Listener in $Listeners) { $Listener.Dispose() }
    if ($CoreSentinel) { $CoreSentinel.Stop() }
    Write-Host "Isolation test logs: $LogDir"
}
