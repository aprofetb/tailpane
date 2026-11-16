# Measures time-to-window, memory and idle CPU of a GUI executable.
# Usage: pwsh scripts/measure.ps1 -Exe path\to\app.exe [-Args "..."] [-IdleSeconds 5] [-Runs 3]
param(
    [Parameter(Mandatory)] [string] $Exe,
    [string] $Args = "",
    [int] $IdleSeconds = 5,
    [int] $SettleSeconds = 3,
    [int] $Runs = 3
)

$results = @()
for ($r = 1; $r -le $Runs; $r++) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $p = if ($Args) { Start-Process -FilePath $Exe -ArgumentList $Args -PassThru } else { Start-Process -FilePath $Exe -PassThru }
    # Wait for the visible, titled window (not helper windows).
    while ((& "$PSScriptRoot/findwin.ps1" -ProcessId $p.Id) -eq [IntPtr]::Zero -and $sw.ElapsedMilliseconds -lt 15000) {
        Start-Sleep -Milliseconds 5
    }
    $windowMs = $sw.ElapsedMilliseconds
    Start-Sleep -Seconds $SettleSeconds
    $p.Refresh()
    $cpu0 = $p.TotalProcessorTime
    Start-Sleep -Seconds $IdleSeconds
    $p.Refresh()
    $cpu1 = $p.TotalProcessorTime
    $cpuPct = 100.0 * ($cpu1 - $cpu0).TotalMilliseconds / ($IdleSeconds * 1000.0)
    $results += [pscustomobject]@{
        Run          = $r
        WindowMs     = $windowMs
        PrivateMB    = [math]::Round($p.PrivateMemorySize64 / 1MB, 1)
        WorkingSetMB = [math]::Round($p.WorkingSet64 / 1MB, 1)
        IdleCpuPct   = [math]::Round($cpuPct, 2)
        Threads      = $p.Threads.Count
    }
    Stop-Process -Id $p.Id -Force
    Start-Sleep -Milliseconds 500
}
$results | Format-Table -AutoSize
