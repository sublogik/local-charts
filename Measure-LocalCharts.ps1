# A single sample. No administrator rights, process controls or background jobs.
[CmdletBinding()]
param(
    [string[]] $Name = @('Local Charts'),
    [switch] $IncludeGateway,
    [ValidateRange(1, 30)] [int] $Seconds = 2
)
$ErrorActionPreference = 'Stop'
if ($IncludeGateway) {
    $Name += 'ibgateway'
    Write-Information 'Gateway readings include all clients and its own runtime. They cannot be attributed to a single application.' -InformationAction Continue
}
$before = @{}
foreach ($app in Get-Process -Name $Name -ErrorAction SilentlyContinue) {
    $before[$app.Id] = $app.TotalProcessorTime.TotalSeconds
}
if ($before.Count -eq 0) {
    Write-Output 'No matching program is running.'
    return
}
$timer = [Diagnostics.Stopwatch]::StartNew()
Start-Sleep -Seconds $Seconds
$end = Get-Process -Id @($before.Keys) -ErrorAction SilentlyContinue
$elapsed = $timer.Elapsed.TotalSeconds
foreach ($app in $end) {
    $delta = $app.TotalProcessorTime.TotalSeconds - $before[$app.Id]
    if ($delta -lt 0) { continue }
    [pscustomobject]@{
        Program = if ($app.ProcessName -eq 'ibgateway') { 'IB Gateway (shared)' } else { $app.ProcessName }
        PID = $app.Id
        'CPU %' = [Math]::Round($delta * 100 / ($elapsed * [Environment]::ProcessorCount), 2)
        'RAM MiB' = [Math]::Round($app.WorkingSet64 / 1MB)
        'Private MiB' = [Math]::Round($app.PrivateMemorySize64 / 1MB)
        'Peak RAM MiB' = [Math]::Round($app.PeakWorkingSet64 / 1MB)
    }
}
