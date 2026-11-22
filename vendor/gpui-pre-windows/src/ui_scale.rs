//! Tailpane patch: an app-wide interface scale on top of each display's DPI
//! scaling, like Windows' Settings > Display > Scale but for this app only.
//!
//! Every place that turns a DPI into GPUI's scale factor (windows, displays,
//! DPI changes) multiplies by [`ui_scale`], so logical pixels stay consistent
//! between windows and displays. [`set_ui_scale`] stores a new factor and
//! asks every window to apply it from the message loop (posted, because the
//! caller is usually inside a GPUI update and the resize callback re-enters
//! GPUI).

use std::cell::RefCell;
use std::rc::Weak;
use std::sync::atomic::{AtomicU32, Ordering};

use gpui_util::ResultExt;
use windows::Win32::{
    Foundation::{LPARAM, WPARAM},
    UI::WindowsAndMessaging::{PostMessageW, USER_DEFAULT_SCREEN_DPI},
};

use crate::{HWND, WM_GPUI_UI_SCALE_CHANGED, WindowsWindowInner};

/// The lowest and highest accepted factors.
pub const UI_SCALE_RANGE: (f32, f32) = (0.5, 3.0);

static SCALE_BITS: AtomicU32 = AtomicU32::new(0x3f80_0000); // 1.0

thread_local! {
    /// The windows created on this (the UI) thread, to tell them about a new scale.
    static WINDOWS: RefCell<Vec<(isize, Weak<WindowsWindowInner>)>> = const { RefCell::new(Vec::new()) };
}

/// The interface scale (1.0 = the display's own scaling).
pub fn ui_scale() -> f32 {
    f32::from_bits(SCALE_BITS.load(Ordering::Relaxed))
}

/// Sets the interface scale (clamped to [`UI_SCALE_RANGE`]) and rescales the
/// open windows; new windows use it from the start. Returns whether it changed.
pub fn set_ui_scale(scale: f32) -> bool {
    let scale = if scale.is_finite() { scale.clamp(UI_SCALE_RANGE.0, UI_SCALE_RANGE.1) } else { 1.0 };
    if SCALE_BITS.swap(scale.to_bits(), Ordering::Relaxed) == scale.to_bits() {
        return false;
    }
    WINDOWS.with_borrow_mut(|windows| {
        windows.retain(|(_, w)| w.strong_count() > 0);
        for (hwnd, _) in windows.iter() {
            unsafe { PostMessageW(Some(HWND(*hwnd as _)), WM_GPUI_UI_SCALE_CHANGED, WPARAM(0), LPARAM(0)) }.log_err();
        }
    });
    true
}

/// GPUI's scale factor for a DPI.
pub(crate) fn scale_for_dpi(dpi: f32) -> f32 {
    dpi / USER_DEFAULT_SCREEN_DPI as f32 * ui_scale()
}

pub(crate) fn register_window(hwnd: HWND, window: Weak<WindowsWindowInner>) {
    WINDOWS.with_borrow_mut(|windows| {
        windows.retain(|(_, w)| w.strong_count() > 0);
        windows.push((hwnd.0 as isize, window));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_is_clamped_and_multiplies_the_dpi_scale() {
        assert!(set_ui_scale(1.25));
        assert!(!set_ui_scale(1.25));
        assert_eq!(scale_for_dpi(144.0), 1.875);
        set_ui_scale(10.0);
        assert_eq!(ui_scale(), UI_SCALE_RANGE.1);
        set_ui_scale(f32::NAN);
        assert_eq!(ui_scale(), 1.0);
        assert_eq!(scale_for_dpi(96.0), 1.0);
    }
}
