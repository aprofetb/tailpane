# Drives the mouse/keyboard inside a window for UI tests.
# Coordinates are physical pixels relative to the window's top-left corner.
# Usage:
#   mouse.ps1 -ProcessId 1 -Action drag -X 100 -Y 200 -X2 900 -Y2 600
#   mouse.ps1 -ProcessId 1 -Action click -X 100 -Y 200 [-Button right]
#   mouse.ps1 -ProcessId 1 -Action keys -Keys "^f"     (SendKeys syntax)
param(
    [Parameter(Mandatory)] [int] $ProcessId,
    [Parameter(Mandatory)] [ValidateSet("drag", "click", "move", "keys", "wheel")] [string] $Action,
    [int] $X, [int] $Y, [int] $X2, [int] $Y2,
    [string] $Button = "left",
    [string] $Keys = "",
    [int] $Delta = -120,
    [switch] $Alt
)
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class M {
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int dx, int dy, int data, UIntPtr extra);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
}
"@
Add-Type -AssemblyName System.Windows.Forms
[M]::SetProcessDPIAware() | Out-Null
$h = & "$PSScriptRoot/findwin.ps1" -ProcessId $ProcessId
if ($h -eq [IntPtr]::Zero) { throw "no visible window for process $ProcessId" }
[M]::SetForegroundWindow($h) | Out-Null
Start-Sleep -Milliseconds 200
$r = New-Object M+RECT
[M]::GetWindowRect($h, [ref]$r) | Out-Null
$down = if ($Button -eq "right") { 0x0008 } else { 0x0002 }
$up = if ($Button -eq "right") { 0x0010 } else { 0x0004 }
function At($x, $y) { [M]::SetCursorPos($r.L + $x, $r.T + $y) | Out-Null }
switch ($Action) {
    "move" { At $X $Y }
    "click" { At $X $Y; Start-Sleep -Milliseconds 50; [M]::mouse_event($down, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 50; [M]::mouse_event($up, 0, 0, 0, [UIntPtr]::Zero) }
    "wheel" { At $X $Y; Start-Sleep -Milliseconds 50; [M]::mouse_event(0x0800, 0, 0, $Delta, [UIntPtr]::Zero) }
    "drag" {
        if ($Alt) { [M]::keybd_event(0x12, 0, 0, [UIntPtr]::Zero) }
        At $X $Y; Start-Sleep -Milliseconds 80
        [M]::mouse_event($down, 0, 0, 0, [UIntPtr]::Zero)
        $steps = 25
        for ($i = 1; $i -le $steps; $i++) {
            $cx = [int]($X + ($X2 - $X) * $i / $steps); $cy = [int]($Y + ($Y2 - $Y) * $i / $steps)
            At $cx $cy; Start-Sleep -Milliseconds 20
        }
        Start-Sleep -Milliseconds 150
        [M]::mouse_event($up, 0, 0, 0, [UIntPtr]::Zero)
        if ($Alt) { [M]::keybd_event(0x12, 0, 2, [UIntPtr]::Zero) }
    }
    "keys" { [System.Windows.Forms.SendKeys]::SendWait($Keys) }
}
Start-Sleep -Milliseconds 300
"done $Action"
