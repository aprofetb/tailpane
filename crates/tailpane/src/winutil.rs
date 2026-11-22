//! Small Win32 window tweaks GPUI does not expose: always on top, no
//! taskbar button, and whole-window opacity.

use gpui_kit::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetWindowLongPtrW, HWND_NOTOPMOST, HWND_TOPMOST, LWA_ALPHA, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_TOOLWINDOW,
};

/// Sets the interface scale (Settings › Appearance) for every Tailpane window
/// of this process, open or still to open.
pub fn set_ui_scale(percent: u16) {
    gpui_windows::set_ui_scale(f32::from(percent) / 100.0);
}

/// Puts this process in Windows' Efficiency mode (EcoQoS plus low priority,
/// the leaf icon in Task Manager), or back to how it was started.
pub fn set_efficiency_mode(on: bool) {
    use std::sync::atomic::{AtomicU32, Ordering};
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetPriorityClass, IDLE_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS, PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        PROCESS_POWER_THROTTLING_STATE, ProcessPowerThrottling, SetPriorityClass, SetProcessInformation,
    };
    /// The priority the process had before Efficiency mode (0 = not saved).
    static PRIORITY_BEFORE: AtomicU32 = AtomicU32::new(0);
    unsafe {
        let me = GetCurrentProcess();
        let state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            StateMask: if on { PROCESS_POWER_THROTTLING_EXECUTION_SPEED } else { 0 },
        };
        SetProcessInformation(me, ProcessPowerThrottling, &state as *const _ as *const core::ffi::c_void, size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32);
        if on {
            let before = GetPriorityClass(me);
            if before != 0 && before != IDLE_PRIORITY_CLASS {
                PRIORITY_BEFORE.store(before, Ordering::Relaxed);
            }
            SetPriorityClass(me, IDLE_PRIORITY_CLASS);
        } else {
            let before = PRIORITY_BEFORE.load(Ordering::Relaxed);
            SetPriorityClass(me, if before != 0 { before } else { NORMAL_PRIORITY_CLASS });
        }
    }
}

fn hwnd(window: &Window) -> Option<HWND> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get() as HWND),
        _ => None,
    }
}

/// Keeps the window above all normal windows (or stops doing so).
pub fn set_topmost(window: &Window, on: bool) {
    let Some(h) = hwnd(window) else { return };
    unsafe {
        SetWindowPos(h, if on { HWND_TOPMOST } else { HWND_NOTOPMOST }, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}

/// Removes the window's taskbar button (and its Alt+Tab entry).
pub fn hide_from_taskbar(window: &Window) {
    let Some(h) = hwnd(window) else { return };
    unsafe {
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
        let new = (ex | WS_EX_TOOLWINDOW as isize) & !(WS_EX_APPWINDOW as isize);
        if new != ex {
            SetWindowLongPtrW(h, GWL_EXSTYLE, new);
            // The taskbar only notices the style change when the window is re-shown.
            ShowWindow(h, SW_HIDE);
            ShowWindow(h, SW_SHOWNOACTIVATE);
        }
    }
}

/// Whole-window opacity, 0.0–1.0 (1.0 = opaque).
pub fn set_opacity(window: &Window, opacity: f32) {
    let Some(h) = hwnd(window) else { return };
    let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    unsafe {
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
        if ex & WS_EX_LAYERED as isize == 0 {
            SetWindowLongPtrW(h, GWL_EXSTYLE, ex | WS_EX_LAYERED as isize);
        }
        SetLayeredWindowAttributes(h, 0, alpha, LWA_ALPHA);
    }
}
