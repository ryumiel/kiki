param(
    [Parameter(Mandatory)]
    [string]$BinaryDirectory
)

$ErrorActionPreference = 'Stop'
$binaryRoot = (Resolve-Path -LiteralPath $BinaryDirectory).ProviderPath
$roles = @(
    @{ Name = 'kiki-desktop.exe'; ExitCode = 2; Diagnostic = 'select exactly one Integration action' }
    @{ Name = 'kiki-integration.exe'; ExitCode = 2; Diagnostic = 'select exactly one Integration action' }
    @{ Name = 'kiki-frontend.exe'; ExitCode = 1; Diagnostic = 'unsupported desktop launch arguments' }
)

$tempRoot = [IO.Path]::TrimEndingDirectorySeparator((Resolve-Path -LiteralPath ([IO.Path]::GetTempPath())).ProviderPath)
$scratch = New-Item -ItemType Directory -Path (Join-Path $tempRoot "kiki-desktop-roles-$([guid]::NewGuid().ToString('N'))")
if ($scratch.Parent.FullName -ne $tempRoot) {
    throw "Role check directory is outside the expected temporary directory: $($scratch.FullName)"
}
$previousDataDirectory = $env:KIKI_DATA_DIR
try {
    $env:KIKI_DATA_DIR = $scratch.FullName
    foreach ($role in $roles) {
        $binary = Join-Path $binaryRoot $role.Name
        $stderr = Join-Path $scratch.FullName "$($role.Name).stderr.log"
        # Conflicting actions select the role's argument parser before IPC or a window starts.
        $child = Start-Process -FilePath $binary -ArgumentList '--show', '--hide' -WindowStyle Hidden -RedirectStandardError $stderr -PassThru
        try {
            if (-not $child.WaitForExit(10000)) {
                if (-not $child.HasExited) {
                    $child.Kill($true)
                    $child.WaitForExit()
                }
                throw "$($role.Name) did not reject conflicting actions within 10 seconds"
            }
            $diagnostic = [IO.File]::ReadAllText($stderr)
            if ($child.ExitCode -ne $role.ExitCode -or -not $diagnostic.Contains($role.Diagnostic)) {
                throw "$($role.Name) exited with $($child.ExitCode), expected $($role.ExitCode) and '$($role.Diagnostic)'. stderr: $diagnostic"
            }
            Write-Host "$($role.Name) selected its expected role (exit $($child.ExitCode))."
        } finally {
            $child.Dispose()
        }
    }
} finally {
    $env:KIKI_DATA_DIR = $previousDataDirectory
    Remove-Item -LiteralPath $scratch.FullName -Recurse -Force
}
