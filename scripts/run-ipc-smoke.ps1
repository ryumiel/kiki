$vsPath = & "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" -latest -products * -requires Microsoft.Component.MSBuild -property installationPath
& "$vsPath\Common7\Tools\Launch-VsDevShell.ps1" -Arch amd64 -HostArch amd64 -SkipAutomaticLocation

$agent = Start-Process npm -ArgumentList "run dev" -WorkingDirectory "D:\workspace\jarvis\agent-service" -PassThru
Start-Sleep -Seconds 2

try {
    cargo run -p naval-aviation-core
} finally {
    Stop-Process -Id $agent.Id
}
