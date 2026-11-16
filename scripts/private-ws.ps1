# Private working set (Task Manager "Memory" column) of a freshly started exe.
param([Parameter(Mandatory)] [string] $Exe, [string] $Args = "", [int] $SettleSeconds = 4)
$p = if ($Args) { Start-Process -FilePath $Exe -ArgumentList $Args -PassThru } else { Start-Process -FilePath $Exe -PassThru }
Start-Sleep -Seconds $SettleSeconds
$c = Get-CimInstance Win32_PerfFormattedData_PerfProc_Process -Filter "IDProcess = $($p.Id)"
[pscustomobject]@{
    Exe            = Split-Path $Exe -Leaf
    PrivateWsMB    = [math]::Round($c.WorkingSetPrivate / 1MB, 1)
    WorkingSetMB   = [math]::Round($c.WorkingSet / 1MB, 1)
    PrivateBytesMB = [math]::Round($c.PrivateBytes / 1MB, 1)
}
Stop-Process -Id $p.Id -Force
