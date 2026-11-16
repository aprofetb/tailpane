# Keeps a process's window visible (topmost, without taking focus) so it
# keeps rendering during measurements; -Off restores normal z-order.
param([Parameter(Mandatory)] [int] $ProcessId, [switch] $Off)
if (-not ([System.Management.Automation.PSTypeName]'TM').Type) {
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class TM {
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
}
"@
}
$h = & "$PSScriptRoot/findwin.ps1" -ProcessId $ProcessId
if ($h -eq [IntPtr]::Zero) { return }
$after = if ($Off) { [IntPtr](-2) } else { [IntPtr](-1) }   # HWND_NOTOPMOST / HWND_TOPMOST
# SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW
[TM]::SetWindowPos($h, $after, 0, 0, 0, 0, 0x0001 -bor 0x0002 -bor 0x0010 -bor 0x0040) | Out-Null
