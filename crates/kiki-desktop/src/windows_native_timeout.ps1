$ErrorActionPreference = 'Stop'
$rootPid = [uint32]$env:KIKI_NATIVE_PROBE_PID
$profile = $env:KIKI_NATIVE_PROBE_PROFILE
$rows = @(Get-CimInstance -Query 'SELECT ProcessId, ParentProcessId, CreationDate, Name, ExecutablePath, CommandLine FROM Win32_Process')
$byId = @{}
foreach ($row in $rows) {
    $byId[[uint32]$row.ProcessId] = $row
}

function New-ProcessRecord($row) {
    $version = $null
    $profileMatch = $null
    if ($row.Name -ieq 'msedgewebview2.exe') {
        if ($row.ExecutablePath) {
            try {
                $version = [Diagnostics.FileVersionInfo]::GetVersionInfo($row.ExecutablePath).FileVersion
            } catch {
                # The browser may have exited since the snapshot.
            }
        }
        if ($row.CommandLine) {
            $value = [regex]::Escape($profile)
            $argument = '(?:^|\s)(?:"--user-data-dir=' + $value + '"|--user-data-dir="' + $value + '"|--user-data-dir=' + $value + ')(?=\s|$)'
            $profileMatch = $row.CommandLine -imatch $argument
        }
    }
    # Keep command lines, executable paths and profile paths out of test logs.
    [pscustomobject]@{
        pid = $row.ProcessId
        parent = $row.ParentProcessId
        created = $row.CreationDate.ToUniversalTime().Ticks.ToString()
        image = $row.Name
        version = $version
        fixtureProfileArgument = $profileMatch
    }
}

$selected = @()
if ($env:KIKI_NATIVE_PROBE_BEFORE) {
    $before = ConvertFrom-Json $env:KIKI_NATIVE_PROBE_BEFORE
    foreach ($record in $before.processes) {
        $row = $byId[[uint32]$record.pid]
        if ($row -and $row.CreationDate -and $row.CreationDate.ToUniversalTime().Ticks.ToString() -eq $record.created) {
            $selected += $row
        }
    }
} elseif ($byId[$rootPid] -and $byId[$rootPid].CreationDate) {
    $owned = @{ $rootPid = $true }
    $selected += $byId[$rootPid]
    for ($index = 0; $index -lt $selected.Count; $index++) {
        $parent = $selected[$index]
        foreach ($row in $rows) {
            if ($row.ParentProcessId -eq $parent.ProcessId -and $row.CreationDate -and
                $row.CreationDate -ge $parent.CreationDate -and -not $owned.ContainsKey([uint32]$row.ProcessId)) {
                $owned[[uint32]$row.ProcessId] = $true
                $selected += $row
            }
        }
    }
}

[pscustomobject]@{
    fixtureRootObserved = [bool]($selected | Where-Object ProcessId -eq $rootPid)
    profileDirectoryExists = Test-Path -LiteralPath $profile -PathType Container
    omitted = [Math]::Max(0, $selected.Count - 24)
    processes = @($selected | Select-Object -First 24 | ForEach-Object { New-ProcessRecord $_ })
} | ConvertTo-Json -Depth 3 -Compress
