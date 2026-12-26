#Requires -Version 5.1
<#
.SYNOPSIS
    Monitor a packaged Roxi --soak-test without operating on existing instances.
.EXAMPLE
    .\scripts\test-stability.ps1 -Exe .\dist\Roxi-1.0.0-rc.2-windows-x64\Roxi.exe -Seconds 30
.DESCRIPTION
    Use a new directory for each run. status.json reports progress and the final
    result. samples.csv contains one row per process and a total at each sample.
    CPU percent is normalized across logical processors, averaged since the
    preceding sample. The first sample covers startup. Optional ExpectedSha256
    is the digest of the application executable, not the release archive.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string] $Exe,
    [ValidateRange(1, 86400)][int] $Seconds = 28800,
    [string] $OutputDirectory = (Join-Path $PSScriptRoot "..\.tools\soak-$([Guid]::NewGuid().ToString('N'))"),
    [ValidatePattern('^[a-fA-F0-9]{64}$')][string] $ExpectedSha256
)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/core-source.ps1"

function Get-RoxiProxySnapshot {
    # Compare in memory only. Do not log settings, addresses or even their hashes.
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Software\Microsoft\Windows\CurrentVersion\Internet Settings')
    $connections = $null
    try {
        $values = [ordered]@{}
        foreach ($name in 'ProxyEnable','ProxyServer','ProxyOverride','AutoConfigURL','AutoDetect') {
            $values[$name] = $key.GetValue($name, $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
        }
        $connections = $key.OpenSubKey('Connections')
        if ($connections) {
            $settings = $connections.GetValue('DefaultConnectionSettings')
            if ($settings) { $values.Connection = [Convert]::ToBase64String($settings) }
        }
        return ($values | ConvertTo-Json -Compress)
    } finally {
        if ($connections) { $connections.Dispose() }
        if ($key) { $key.Dispose() }
    }
}

function Write-RoxiStatus {
    $report.ElapsedSeconds = [math]::Round($clock.Elapsed.TotalSeconds, 2)
    $report.UpdatedUtc = [DateTime]::UtcNow.ToString('o')
    [IO.File]::WriteAllText("$status.tmp", ($report | ConvertTo-Json))
    Move-Item -LiteralPath "$status.tmp" -Destination $status -Force
}

function Get-RoxiListeners([int] $AppId, [int] $CoreId) {
    $owner = "(OwningProcess = $AppId OR OwningProcess = $CoreId)"
    $ns = 'root/StandardCimv2'
    $tcp = @(Get-CimInstance -Namespace $ns -ClassName MSFT_NetTCPConnection -Filter "State = 2 AND $owner")
    $udp = @(Get-CimInstance -Namespace $ns -ClassName MSFT_NetUDPEndpoint -Filter $owner)
    foreach ($item in $tcp) { $listeners["tcp|$($item.LocalAddress)|$($item.LocalPort)"] = $true }
    foreach ($item in $udp) { $listeners["udp|$($item.LocalAddress)|$($item.LocalPort)"] = $true }
    # Require both the mixed port and the local controller on the same child.
    return @($tcp | Where-Object OwningProcess -EQ $CoreId | Select-Object -ExpandProperty LocalPort -Unique).Count
}

function Test-RoxiListenersReleased {
    $network = [Net.NetworkInformation.IPGlobalProperties]::GetIPGlobalProperties()
    foreach ($item in $network.GetActiveTcpListeners()) {
        if ($listeners.ContainsKey("tcp|$($item.Address)|$($item.Port)")) { return $false }
    }
    foreach ($item in $network.GetActiveUdpListeners()) {
        if ($listeners.ContainsKey("udp|$($item.Address)|$($item.Port)")) { return $false }
    }
    return $true
}

function Find-RoxiCore {
    # Mihomo also runs briefly for config validation. Select the serving child.
    $filter = "ParentProcessId = $($app.Id) AND Name = 'mihomo.exe'"
    $rows = Get-CimInstance -ClassName Win32_Process -Filter $filter -Property ProcessId,ExecutablePath
    foreach ($row in $rows) {
        if ($row.ExecutablePath -ne $corePath) { continue }
        $child = $null
        try {
            $child = [Diagnostics.Process]::GetProcessById($row.ProcessId)
            $null = $child.Handle
            if ($child.StartTime -ge $app.StartTime -and !$child.HasExited -and
                (Get-RoxiListeners $app.Id $child.Id) -ge 2 -and !$child.HasExited) {
                return $child
            }
        } catch [ArgumentException], [InvalidOperationException] {
            # The short-lived config validator exited between enumeration and lookup.
        }
        if ($child) { $child.Dispose() }
    }
}

function Write-RoxiSample {
    $now = $clock.Elapsed.TotalSeconds
    $timestamp = [DateTime]::UtcNow.ToString('o')
    $totalCpu = $totalHandles = $totalWorking = $totalPrivate = 0
    $rows = foreach ($role in 'Roxi','mihomo','Total') {
        if ($role -ne 'Total') {
            $proc = if ($role -eq 'Roxi') { $app } else { $core }
            $proc.Refresh()
            $cpu = $proc.TotalProcessorTime.TotalSeconds
            $handles = $proc.HandleCount
            $working = $proc.WorkingSet64
            $privateBytes = $proc.PrivateMemorySize64
            $totalCpu += $cpu
            $totalHandles += $handles
            $totalWorking += $working
            $totalPrivate += $privateBytes
        } else {
            $cpu = $totalCpu
            $handles = $totalHandles
            $working = $totalWorking
            $privateBytes = $totalPrivate
        }
        $percent = 100 * ($cpu - $previous[$role]) / (($now - $previous.Time) * [Environment]::ProcessorCount)
        $previous[$role] = $cpu
        [pscustomobject][ordered]@{
            TimestampUtc = $timestamp; ElapsedSeconds = [math]::Round($now, 2); Role = $role
            CpuSeconds = [math]::Round($cpu, 4); CpuPercent = [math]::Round($percent, 3)
            Handles = $handles; WorkingSetBytes = $working; PrivateBytes = $privateBytes
        }
    }
    $previous.Time = $now
    $rows | Export-Csv -LiteralPath $csv -Append -Encoding UTF8 @csvOptions
    $report.Samples++
    Write-RoxiStatus
}

# Never overwrite another run. No command lines, process IDs or paths in reports.
$dir = (New-Item -ItemType Directory -Path $OutputDirectory).FullName
$csv = Join-Path $dir 'samples.csv'
$csvOptions = @{}
if ($PSVersionTable.PSVersion.Major -lt 6) { $csvOptions.NoTypeInformation = $true }
$status = Join-Path $dir 'status.json'
$report = [ordered]@{
    State = 'running'; Failure = $null; RequestedSeconds = $Seconds; Samples = 0
    StartedUtc = [DateTime]::UtcNow.ToString('o'); UpdatedUtc = $null; ElapsedSeconds = 0
    AppSha256 = $null; CoreSha256 = $null; ProxyUnchanged = $null
    AppExited = $null; ExitCode = $null; CoreExited = $null; ListenersReleased = $null
}
$previous = @{Time = 0; Roxi = 0; mihomo = 0; Total = 0}
$listeners = @{}
$app = $core = $before = $null
$clock = [Diagnostics.Stopwatch]::StartNew()
$phase = 'package'
try {
    $image = Get-Item -LiteralPath $Exe
    if ($image.Name -ine 'Roxi.exe' -or $image.VersionInfo.ProductName -cne 'Roxi' -or
        [Version]($image.VersionInfo.ProductVersion.Split('-')[0]) -lt [Version]'1.0.0') { throw 'package' }
    $corePath = Join-Path $image.DirectoryName 'runtime\mihomo.exe'
    $report.AppSha256 = (Get-FileHash -LiteralPath $image.FullName -Algorithm SHA256).Hash
    $report.CoreSha256 = (Get-FileHash -LiteralPath $corePath -Algorithm SHA256).Hash
    if ($ExpectedSha256 -and $ExpectedSha256 -ne $report.AppSha256) { $phase = 'app-hash'; throw 'app-hash' }
    if ($report.CoreSha256 -ne $RoxiCoreHash) { $phase = 'core-hash'; throw 'core-hash' }
    $phase = 'proxy-baseline'
    $before = Get-RoxiProxySnapshot
    Write-RoxiStatus
    $phase = 'launch'
    $start = $clock.Elapsed.TotalSeconds
    $previous.Time = $start
    $app = Start-Process -FilePath $image.FullName -WorkingDirectory $image.DirectoryName -PassThru -WindowStyle Hidden -ArgumentList '--soak-test',"$Seconds"
    $null = $app.Handle
    $phase = 'core-startup'
    while (!$app.HasExited -and $clock.Elapsed.TotalSeconds - $start -lt 30) {
        $core = Find-RoxiCore
        if ($core -or $app.WaitForExit(200)) { break }
    }
    if (!$core) { throw 'core-startup' }

    $phase = 'sample'
    Write-RoxiSample
    $next = $start + 60
    while (!$app.WaitForExit(1000)) {
        $time = $clock.Elapsed.TotalSeconds
        if ($time - $start -gt $Seconds + 60) { $phase = 'timeout'; throw 'timeout' }
        if ($core.HasExited) {
            # Normal shutdown may reap the core before the GUI has closed.
            if (!$app.WaitForExit(15000)) { $phase = 'core-exit'; throw 'core-exit' }
            break
        }
        if ($time -ge $next -and $time - $start -lt $Seconds - 1) {
            if ((Get-RoxiListeners $app.Id $core.Id) -lt 2) { $phase = 'listeners'; throw 'listeners' }
            Write-RoxiSample
            $next += 60
        }
    }
    if ($clock.Elapsed.TotalSeconds - $start + 0.2 -lt $Seconds) { $phase = 'early-exit'; throw 'early-exit' }
} catch {
    $report.Failure = $phase
} finally {
    # Only our exact parent handle may be terminated. Its Windows job owns its
    # child. Never Stop-Process by name, by a cached PID, or by a listening port.
    if ($app) {
        try {
            if (!$app.HasExited) { $app.Kill() }
            $report.AppExited = $app.WaitForExit(15000)
            if ($report.AppExited) { $report.ExitCode = $app.ExitCode }
        } catch { $report.AppExited = $false }
        $app.Dispose()
    }
    if ($core) {
        try { $report.CoreExited = $core.WaitForExit(15000) }
        catch { $report.CoreExited = $false }
        $core.Dispose()
    }
    if ($listeners.Count) {
        try {
            $deadline = $clock.Elapsed.TotalSeconds + 10
            do {
                $report.ListenersReleased = Test-RoxiListenersReleased
                if ($report.ListenersReleased) { break }
                Start-Sleep -Milliseconds 250
            } while ($clock.Elapsed.TotalSeconds -lt $deadline)
        } catch { $report.ListenersReleased = $false }
    }
    if ($before) {
        try { $report.ProxyUnchanged = $before -ceq (Get-RoxiProxySnapshot) }
        catch { $report.ProxyUnchanged = $false }
    }
    if (!$report.Failure -and (!$report.AppExited -or $report.ExitCode -ne 0 -or !$report.CoreExited -or
        !$report.ListenersReleased -or !$report.ProxyUnchanged -or !$report.Samples)) { $report.Failure = 'shutdown' }
    $report.State = if ($report.Failure) { 'failed' } else { 'passed' }
    Write-RoxiStatus
}
[pscustomobject]$report
if ($report.Failure) { throw "Roxi stability check failed ($($report.Failure))." }
