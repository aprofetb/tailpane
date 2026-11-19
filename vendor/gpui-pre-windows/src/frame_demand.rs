//! Tailpane patch: frame requests on demand.
//!
//! Upstream invalidates every window on every vsync, so an idle window still
//! wakes the vsync thread and the main thread at the display's refresh rate
//! (120 times a second on a 120 Hz display) only to find nothing to draw.
//!
//! Here a window goes idle after a frame request in which GPUI neither drew,
//! presented nor asked for another frame: the same rule the macOS backend uses
//! to pause its display link. The vsync thread skips idle windows and, when
//! all are idle, sleeps instead of waiting for vsync. GPUI's frame waker (see
//! `PlatformWindow::frame_waker`) and `schedule_frame` end the idle state at
//! once, so the first frame after a change is not delayed.
//!
//! As a safety net every window still gets a frame request every
//! [`IDLE_FRAME_INTERVAL`], so a change that reached neither the waker nor a
//! native `WM_PAINT` shows up after at most that long.

use std::{
    cell::Cell,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::Thread,
    time::Duration,
};

/// How often idle windows are offered a frame anyway, and how often the
/// sleeping vsync thread checks for a lost device or a stop request.
pub(crate) const IDLE_FRAME_INTERVAL: Duration = Duration::from_millis(250);

/// The running `VSyncProvider` thread (one per process), to wake it from sleep.
static VSYNC_THREAD: Mutex<Option<Thread>> = Mutex::new(None);

/// Called by the vsync thread when it starts.
pub(crate) fn register_vsync_thread() {
    *VSYNC_THREAD.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::thread::current());
}

/// Ends the vsync thread's sleep, if it sleeps. A wake-up that arrives just
/// before it goes to sleep is not lost (`unpark` semantics).
pub(crate) fn wake_vsync_thread() {
    if let Some(thread) = VSYNC_THREAD.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        thread.unpark();
    }
}

/// One window's demand for frames. Lives on the main thread; `idle` is read
/// by the vsync thread.
pub(crate) struct FrameDemand {
    idle: Arc<AtomicBool>,
    /// GPUI asked for a frame since the current frame request began.
    woken: Cell<bool>,
    /// GPUI drew or presented since the current frame request began.
    drawn: Cell<bool>,
}

impl FrameDemand {
    pub(crate) fn new() -> Self {
        Self {
            idle: Arc::new(AtomicBool::new(false)),
            woken: Cell::new(false),
            drawn: Cell::new(false),
        }
    }

    /// The flag the vsync thread reads.
    pub(crate) fn idle_flag(&self) -> Arc<AtomicBool> {
        self.idle.clone()
    }

    /// The window needs a frame: request frames at every vsync again.
    pub(crate) fn wake(&self) {
        self.woken.set(true);
        if self.idle.swap(false, Ordering::AcqRel) {
            wake_vsync_thread();
        }
    }

    pub(crate) fn begin_frame(&self) {
        self.woken.set(false);
        self.drawn.set(false);
    }

    pub(crate) fn record_draw(&self) {
        self.drawn.set(true);
    }

    /// Ends a frame request. The window goes idle if nothing was drawn or
    /// presented, nobody asked for another frame, and the platform itself has
    /// no use for one (`platform_active`, e.g. a touchpad gesture in progress).
    pub(crate) fn end_frame(&self, platform_active: bool) {
        if !self.drawn.get() && !self.woken.get() && !platform_active {
            self.idle.store(true, Ordering::Release);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_idle(d: &FrameDemand) -> bool {
        d.idle.load(Ordering::Acquire)
    }

    #[test]
    fn goes_idle_only_after_a_frame_without_draw_or_demand() {
        let d = FrameDemand::new();
        assert!(!is_idle(&d));

        d.begin_frame();
        d.record_draw();
        d.end_frame(false);
        assert!(!is_idle(&d), "a frame that drew keeps frames coming");

        d.begin_frame();
        d.wake();
        d.end_frame(false);
        assert!(!is_idle(&d), "a frame during which GPUI asked again keeps frames coming");

        d.begin_frame();
        d.end_frame(true);
        assert!(!is_idle(&d), "a gesture in progress keeps frames coming");

        d.begin_frame();
        d.end_frame(false);
        assert!(is_idle(&d));
    }

    #[test]
    fn wake_ends_idle() {
        let d = FrameDemand::new();
        d.begin_frame();
        d.end_frame(false);
        assert!(is_idle(&d));
        d.wake();
        assert!(!is_idle(&d));
        // A wake between frame requests counts for the next one only until it begins.
        d.begin_frame();
        d.end_frame(false);
        assert!(is_idle(&d));
    }
}
