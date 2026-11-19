# Measures the performance success criteria S1-S4 on the release build.
#   S1 cold start to window          S2 idle CPU, 10 files not changing
#   S3 CPU, 10 files at 1000 lines/s S4 private working set, 10 x 100 MB files
# Usage: pwsh scripts/acceptance.ps1 [-Work $env:TEMP\tp-accept]
param([string] $Work = "$env:TEMP\tp-accept")
$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot -Parent
$app = "$root\target\release\tailpane.exe"
$bench = "$root\target\release\tail-bench.exe"
New-Item -ItemType Directory -Force "$Work\files", "$Work\live" | Out-Null

function Private-WS($id) {
    $c = Get-CimInstance Win32_PerfFormattedData_PerfProc_Process -Filter "IDProcess = $id"
    [math]::Round($c.WorkingSetPrivate / 1MB, 1)
}
function Cpu-Pct($p, $secs) {
    $p.Refresh(); $a = $p.TotalProcessorTime
    Start-Sleep -Seconds $secs
    $p.Refresh(); $b = $p.TotalProcessorTime
    [math]::Round(100.0 * ($b - $a).TotalMilliseconds / ($secs * 1000.0), 2)
}
function Write-Workspace($cfgdir, $paths) {
    $wsdir = "$cfgdir\workspaces\Default"
    New-Item -ItemType Directory -Force $wsdir | Out-Null
    $sessions = @(); $i = 0
    foreach ($p in $paths) { $sessions += @{ id = "s$i"; spec = @{ kind = "file"; path = $p }; follow = $true }; $i++ }
    $layout = @{ type = "split"; axis = "column"; sizes = @(0.5, 0.5); children = @(
        @{ type = "split"; axis = "row"; sizes = @(0.5, 0.5); children = @(@{ type = "pane"; id = 1; session = "s0" }, @{ type = "pane"; id = 2; session = "s1" }) },
        @{ type = "split"; axis = "row"; sizes = @(0.5, 0.5); children = @(@{ type = "pane"; id = 3; session = "s2" }, @{ type = "pane"; id = 4; session = "s3" }) }) }
    @{ sessions = $sessions; layout = $layout; active = "s0" } | ConvertTo-Json -Depth 20 | Set-Content -Encoding utf8 "$wsdir\workspace.json"
}
function Start-App($cfgdir) {
    $env:TAILPANE_HOME = $cfgdir
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $p = Start-Process -FilePath $app -PassThru
    while ((& "$PSScriptRoot/findwin.ps1" -ProcessId $p.Id) -eq [IntPtr]::Zero -and $sw.ElapsedMilliseconds -lt 20000) { Start-Sleep -Milliseconds 5 }
    $ms = $sw.ElapsedMilliseconds
    # Keep it visible (an occluded window does not render, which would hide UI cost).
    & "$PSScriptRoot/topmost.ps1" -ProcessId $p.Id
    @{ p = $p; ms = $ms }
}

# Data: 10 x 100 MB static files.
$big = 0..9 | ForEach-Object { "$Work\files\f$_.log" }
foreach ($f in $big) { if (-not (Test-Path $f)) { & $bench gen $f 100 | Out-Null } }

$results = [ordered]@{}

# S1: start with an empty workspace (best of 3 after one warm-up).
$h = "$Work\home-empty"; Remove-Item -Recurse -Force $h -ErrorAction SilentlyContinue
$times = @()
for ($i = 0; $i -lt 4; $i++) { $r = Start-App $h; $times += $r.ms; Stop-Process -Id $r.p.Id -Force; Start-Sleep -Milliseconds 700 }
$results["S1 start to window (ms), runs"] = ($times -join ", ")

# S2 + S4: 10 x 100 MB files, nothing changing.
$h = "$Work\home-static"; Remove-Item -Recurse -Force $h -ErrorAction SilentlyContinue
Write-Workspace $h $big
$r = Start-App $h
Start-Sleep -Seconds 25   # indexing + settle
$results["S2 idle CPU % (10 static files, 4 visible)"] = Cpu-Pct $r.p 20
$results["S4 private working set MB (10 x 100 MB)"] = Private-WS $r.p.Id
$r.p.Refresh()
$results["   working set MB / private bytes MB"] = "{0} / {1}" -f [math]::Round($r.p.WorkingSet64 / 1MB, 1), [math]::Round($r.p.PrivateMemorySize64 / 1MB, 1)
$results["   threads"] = $r.p.Threads.Count
Stop-Process -Id $r.p.Id -Force; Start-Sleep -Milliseconds 500

# S3: 10 live files, 1000 lines/s combined.
Get-ChildItem "$Work\live" -Filter *.log | Remove-Item -Force
$live = 0..9 | ForEach-Object { "$Work\live\live-{0:D2}.log" -f $_ }
foreach ($f in $live) { New-Item -ItemType File -Force $f | Out-Null }
$h = "$Work\home-live"; Remove-Item -Recurse -Force $h -ErrorAction SilentlyContinue
Write-Workspace $h $live
$r = Start-App $h
Start-Sleep -Seconds 3
$w = Start-Process -FilePath $bench -ArgumentList "write", "$Work\live", "10", "1000", "25" -PassThru -WindowStyle Hidden
Start-Sleep -Seconds 4
$results["S3 CPU % (10 files, 1000 lines/s, 4 visible)"] = Cpu-Pct $r.p 15
$results["   private working set MB while tailing"] = Private-WS $r.p.Id
$w.WaitForExit()
Start-Sleep -Seconds 3
$results["   idle CPU % after writes stop"] = Cpu-Pct $r.p 15
Stop-Process -Id $r.p.Id -Force

$results["S7 exe size MB"] = [math]::Round((Get-Item $app).Length / 1MB, 1)
$results.GetEnumerator() | ForEach-Object { "{0,-48} {1}" -f $_.Key, $_.Value }
