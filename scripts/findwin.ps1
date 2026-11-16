# Returns the visible, titled top-level window of a process (0 if none yet).
# GPUI also creates a hidden helper window, so Process.MainWindowHandle is not reliable.
param([Parameter(Mandatory)] [int] $ProcessId)
if (-not ([System.Management.Automation.PSTypeName]'FW').Type) {
Add-Type @"
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class FW {
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc f, IntPtr l);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern int GetWindowTextLength(IntPtr h);
  public static IntPtr Find(uint pid) {
    IntPtr found = IntPtr.Zero;
    EnumWindows((h, l) => {
      uint p; GetWindowThreadProcessId(h, out p);
      if (p == pid && IsWindowVisible(h) && GetWindowTextLength(h) > 0) { found = h; return false; }
      return true;
    }, IntPtr.Zero);
    return found;
  }
}
"@
}
[FW]::Find([uint32]$ProcessId)
