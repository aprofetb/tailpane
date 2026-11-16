# Captures only the given process's window content (PrintWindow), even when
# other windows cover it. Nothing else on the screen is captured.
# Usage: pwsh scripts/screenshot.ps1 -ProcessId 1234 -Out shot.png
param([Parameter(Mandatory)] [int] $ProcessId, [Parameter(Mandatory)] [string] $Out)
Add-Type -AssemblyName System.Drawing
if (-not ([System.Management.Automation.PSTypeName]'PW').Type) {
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class PW {
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
}
"@
}
[PW]::SetProcessDPIAware() | Out-Null
$h = & "$PSScriptRoot/findwin.ps1" -ProcessId $ProcessId
if ($h -eq [IntPtr]::Zero) { throw "no visible window for process $ProcessId" }
$r = New-Object PW+RECT
[PW]::GetWindowRect($h, [ref]$r) | Out-Null
$w = $r.R - $r.L; $hh = $r.B - $r.T
$bmp = New-Object System.Drawing.Bitmap $w, $hh
$g = [System.Drawing.Graphics]::FromImage($bmp)
$hdc = $g.GetHdc()
[PW]::PrintWindow($h, $hdc, 2) | Out-Null   # PW_RENDERFULLCONTENT
$g.ReleaseHdc($hdc)
$bmp.Save($Out, [System.Drawing.Imaging.ImageFormat]::Png)
"saved $Out ($w x $hh)"
