//! Clipboard access GPUI does not offer: the sequence number, and a text
//! write that checks it while holding the clipboard, so nothing another app
//! copied meanwhile is replaced.

use std::ptr;

use windows_sys::Win32::Foundation::{GlobalFree, HGLOBAL};
use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardSequenceNumber, OpenClipboard, SetClipboardData};
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};

const CF_UNICODETEXT: u32 = 13;

/// Windows' clipboard sequence number: changes whenever any app (this one
/// included) puts something on the clipboard.
pub fn sequence() -> u32 {
    // SAFETY: no arguments, no preconditions.
    unsafe { GetClipboardSequenceNumber() }
}

/// Text ready for the clipboard, in the memory block Windows takes over.
/// Built on a background thread: for a large copy the conversion takes a while.
pub struct ClipboardText(HGLOBAL);

// SAFETY: a global memory block is not tied to the thread that allocated it.
unsafe impl Send for ClipboardText {}

impl ClipboardText {
    /// `None` when Windows has no memory for it.
    pub fn new(text: &str) -> Option<Self> {
        // CF_UNICODETEXT ends at the first NUL: embedded ones become spaces,
        // as in GPUI's own clipboard writer.
        let units = || text.encode_utf16().map(|c| if c == 0 { 0x20 } else { c }).chain(Some(0));
        let len = units().count();
        // SAFETY: the block holds `len` u16s and exactly `len` are written
        // while it is locked; it is freed if it cannot be locked.
        unsafe {
            let block = GlobalAlloc(GMEM_MOVEABLE, len * 2);
            if block.is_null() {
                return None;
            }
            let block = Self(block);
            let to = GlobalLock(block.0).cast::<u16>();
            if to.is_null() {
                return None;
            }
            for (i, unit) in units().enumerate() {
                to.add(i).write(unit);
            }
            GlobalUnlock(block.0);
            Some(block)
        }
    }

    /// Replaces the clipboard with this text if `unchanged` accepts the
    /// clipboard's sequence number, read while the clipboard is held so no
    /// other app can write in between. Returns the sequence number the write
    /// left, `None` if nothing was written.
    pub fn write_if(self, unchanged: impl FnOnce(u32) -> bool) -> Option<u32> {
        // SAFETY: plain Win32 calls; the clipboard is closed again on every
        // path after it was opened. Once `SetClipboardData` succeeds the
        // clipboard owns the block, so it must not be freed here.
        unsafe {
            // No owner window: fine for data handed over right away (GPUI's
            // writer does the same); only delayed rendering needs an owner.
            if OpenClipboard(ptr::null_mut()) == 0 {
                return None;
            }
            let mut written = None;
            if unchanged(GetClipboardSequenceNumber()) && EmptyClipboard() != 0 && !SetClipboardData(CF_UNICODETEXT, self.0).is_null() {
                std::mem::forget(self);
                written = Some(GetClipboardSequenceNumber());
            }
            CloseClipboard();
            written
        }
    }
}

impl Drop for ClipboardText {
    fn drop(&mut self) {
        // SAFETY: still owned here (see `write_if`).
        unsafe { GlobalFree(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_utf16_with_a_final_nul() {
        let text = ClipboardText::new("a\0é✓").unwrap();
        // SAFETY: the block holds the five u16s read here.
        let units = unsafe {
            let p = GlobalLock(text.0).cast::<u16>();
            let units = std::slice::from_raw_parts(p, 5).to_vec();
            GlobalUnlock(text.0);
            units
        };
        assert_eq!(units, [0x61, 0x20, 0xE9, 0x2713, 0]);
    }

    #[test]
    fn writes_only_when_the_sequence_is_accepted() {
        let before = sequence();
        assert_eq!(ClipboardText::new("not written").unwrap().write_if(|_| false), None);
        assert_eq!(sequence(), before);
    }
}
