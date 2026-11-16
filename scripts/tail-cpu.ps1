# CPU of Tailpane while 10 files grow at 1000 lines/s combined (4 visible panes).
# Optional -SettingsJson merges keys into settings.json first, e.g. '{"highlight_rules":[]}'.
param([string] $SettingsJson = "", [int] $Seconds = 15)
$root = Split-Path $PSScriptRoot -Parent
$Dir = "$env:TEMP\tp-accept"
$cfg = "$Dir\home-live"
$sf = "$cfg\settings.json"
if ($SettingsJson) {
    $base = if (Test-Path $sf) { Get-Content $sf -Raw | ConvertFrom-Json } else { [pscustomobject]@{} }
    $add = $SettingsJson | ConvertFrom-Json
    foreach ($prop in $add.PSObject.Properties) { $base | Add-Member -NotePropertyName $prop.Name -NotePropertyValue $prop.Value -Force }
    [IO.File]::WriteAllText($sf, ($base | ConvertTo-Json -Depth 20))
}
$env:TAILPANE_HOME = $cfg
$p = Start-Process -FilePath "$root\target\release\tailpane.exe" -PassThru
Start-Sleep 2
& "$PSScriptRoot/topmost.ps1" -ProcessId $p.Id
$writer = Start-Process -FilePath "$root\target\release\tail-bench.exe" -ArgumentList "write", "$Dir\live", "10", "1000", ($Seconds + 7) -PassThru -WindowStyle Hidden
Start-Sleep 4
$p.Refresh(); $a = $p.TotalProcessorTime
Start-Sleep $Seconds
$p.Refresh()
"cpu {0:N2}%  {1}" -f (100 * ($p.TotalProcessorTime - $a).TotalMilliseconds / ($Seconds * 1000)), $SettingsJson
$writer.WaitForExit()
& "$PSScriptRoot/topmost.ps1" -ProcessId $p.Id -Off
Stop-Process -Id $p.Id -Force
if (Test-Path $sf) { Remove-Item $sf }
