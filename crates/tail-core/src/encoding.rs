//! Text encodings and newline scanning.
//!
//! The index works on raw bytes. UTF-8 and single-byte ("ANSI") encodings
//! use a one-byte `\n`; UTF-16 uses a two-byte newline unit, so scanning
//! must respect code-unit alignment.

use encoding_rs::Encoding;

/// Encoding used to split and decode a source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextEncoding {
    Utf8,
    Utf16Le,
    Utf16Be,
    /// A single-byte or ASCII-compatible multi-byte legacy encoding.
    Legacy(&'static Encoding),
}

impl TextEncoding {
    /// Width in bytes of a newline code unit.
    pub fn unit(self) -> usize {
        match self {
            TextEncoding::Utf16Le | TextEncoding::Utf16Be => 2,
            _ => 1,
        }
    }

    /// Stable name used in settings files.
    pub fn name(self) -> &'static str {
        match self {
            TextEncoding::Utf8 => "utf-8",
            TextEncoding::Utf16Le => "utf-16le",
            TextEncoding::Utf16Be => "utf-16be",
            TextEncoding::Legacy(e) => e.name(),
        }
    }

    /// Parses a settings name. Unknown names return `None`.
    pub fn from_name(name: &str) -> Option<TextEncoding> {
        match name.to_ascii_lowercase().as_str() {
            "utf-8" | "utf8" => Some(TextEncoding::Utf8),
            "utf-16le" | "utf-16" => Some(TextEncoding::Utf16Le),
            "utf-16be" => Some(TextEncoding::Utf16Be),
            other => Encoding::for_label(other.as_bytes()).map(|e| {
                if e == encoding_rs::UTF_8 {
                    TextEncoding::Utf8
                } else if e == encoding_rs::UTF_16LE {
                    TextEncoding::Utf16Le
                } else if e == encoding_rs::UTF_16BE {
                    TextEncoding::Utf16Be
                } else {
                    TextEncoding::Legacy(e)
                }
            }),
        }
    }

    /// Detects a byte-order mark. Returns the encoding and BOM length.
    pub fn detect_bom(head: &[u8]) -> Option<(TextEncoding, u64)> {
        if head.starts_with(&[0xEF, 0xBB, 0xBF]) {
            Some((TextEncoding::Utf8, 3))
        } else if head.starts_with(&[0xFF, 0xFE]) {
            Some((TextEncoding::Utf16Le, 2))
        } else if head.starts_with(&[0xFE, 0xFF]) {
            Some((TextEncoding::Utf16Be, 2))
        } else {
            None
        }
    }

    /// Heuristic for BOM-less UTF-16: many zero bytes at alternating positions.
    pub fn sniff_utf16(head: &[u8]) -> Option<TextEncoding> {
        let n = head.len() & !1;
        if n < 16 {
            return None;
        }
        let (mut even0, mut odd0) = (0usize, 0usize);
        for (i, b) in head[..n].iter().enumerate() {
            if *b == 0 {
                if i % 2 == 0 {
                    even0 += 1
                } else {
                    odd0 += 1
                }
            }
        }
        let half = n / 2;
        if odd0 * 10 > half * 7 && even0 * 10 < half {
            Some(TextEncoding::Utf16Le)
        } else if even0 * 10 > half * 7 && odd0 * 10 < half {
            Some(TextEncoding::Utf16Be)
        } else {
            None
        }
    }

    /// Calls `f(next_line_start)` for every newline in `buf`, where `buf`
    /// starts at absolute file offset `off`. `off` and `buf.len()` must be
    /// aligned to [`unit`](Self::unit) (relative to the stream start).
    pub fn scan_newlines(self, buf: &[u8], off: u64, mut f: impl FnMut(u64)) {
        match self {
            TextEncoding::Utf16Le => {
                for i in memchr::memchr_iter(b'\n', buf) {
                    if i % 2 == 0 && buf.get(i + 1) == Some(&0) {
                        f(off + i as u64 + 2);
                    }
                }
            }
            TextEncoding::Utf16Be => {
                for i in memchr::memchr_iter(b'\n', buf) {
                    if i % 2 == 1 && buf[i - 1] == 0 {
                        f(off + i as u64 + 1);
                    }
                }
            }
            _ => {
                for i in memchr::memchr_iter(b'\n', buf) {
                    f(off + i as u64 + 1);
                }
            }
        }
    }

    /// Removes a trailing newline (and carriage return) from raw line bytes.
    pub fn trim_line_end(self, mut b: &[u8]) -> &[u8] {
        match self {
            TextEncoding::Utf16Le => {
                if b.ends_with(&[b'\n', 0]) {
                    b = &b[..b.len() - 2];
                }
                if b.ends_with(&[b'\r', 0]) {
                    b = &b[..b.len() - 2];
                }
            }
            TextEncoding::Utf16Be => {
                if b.ends_with(&[0, b'\n']) {
                    b = &b[..b.len() - 2];
                }
                if b.ends_with(&[0, b'\r']) {
                    b = &b[..b.len() - 2];
                }
            }
            _ => {
                if b.ends_with(b"\n") {
                    b = &b[..b.len() - 1];
                }
                if b.ends_with(b"\r") {
                    b = &b[..b.len() - 1];
                }
            }
        }
        b
    }

    /// Decodes one line (without its terminator) to a `String`.
    pub fn decode(self, b: &[u8]) -> String {
        match self {
            TextEncoding::Utf8 => match std::str::from_utf8(b) {
                Ok(s) => s.to_owned(),
                Err(_) => String::from_utf8_lossy(b).into_owned(),
            },
            TextEncoding::Utf16Le => {
                encoding_rs::UTF_16LE.decode_without_bom_handling(b).0.into_owned()
            }
            TextEncoding::Utf16Be => {
                encoding_rs::UTF_16BE.decode_without_bom_handling(b).0.into_owned()
            }
            TextEncoding::Legacy(e) => e.decode_without_bom_handling(b).0.into_owned(),
        }
    }

    /// True when byte-level regex search over raw bytes is equivalent to
    /// searching decoded text (ASCII-compatible encodings).
    pub fn ascii_compatible(self) -> bool {
        match self {
            TextEncoding::Utf8 => true,
            TextEncoding::Legacy(e) => e.is_ascii_compatible(),
            _ => false,
        }
    }
}

/// The system ANSI code page as an encoding, falling back to windows-1252.
pub fn system_ansi() -> TextEncoding {
    #[cfg(windows)]
    {
        let cp = unsafe { windows_sys::Win32::Globalization::GetACP() };
        let label = match cp {
            65001 => return TextEncoding::Utf8,
            874 => "windows-874",
            932 => "shift_jis",
            936 => "gbk",
            949 => "euc-kr",
            950 => "big5",
            1250..=1258 => return TextEncoding::from_name(&format!("windows-{cp}")).unwrap_or(TextEncoding::Legacy(encoding_rs::WINDOWS_1252)),
            _ => "windows-1252",
        };
        TextEncoding::from_name(label).unwrap_or(TextEncoding::Legacy(encoding_rs::WINDOWS_1252))
    }
    #[cfg(not(windows))]
    {
        TextEncoding::Legacy(encoding_rs::WINDOWS_1252)
    }
}

/// Removes ANSI/VT escape sequences (CSI, OSC, and two-byte escapes).
pub fn strip_ansi(s: &str) -> std::borrow::Cow<'_, str> {
    if !s.contains('\x1b') {
        return std::borrow::Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match it.peek() {
            Some('[') => {
                it.next();
                // CSI: parameters then a final byte in 0x40..=0x7E
                for c in it.by_ref() {
                    if ('\u{40}'..='\u{7e}').contains(&c) {
                        break;
                    }
                }
            }
            Some(']') => {
                it.next();
                // OSC: terminated by BEL or ESC \
                while let Some(c) = it.next() {
                    if c == '\x07' {
                        break;
                    }
                    if c == '\x1b' && it.peek() == Some(&'\\') {
                        it.next();
                        break;
                    }
                }
            }
            Some(_) => {
                it.next();
            }
            None => {}
        }
    }
    std::borrow::Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bom_detection() {
        assert_eq!(TextEncoding::detect_bom(b"\xEF\xBB\xBFabc"), Some((TextEncoding::Utf8, 3)));
        assert_eq!(TextEncoding::detect_bom(b"\xFF\xFEa\0"), Some((TextEncoding::Utf16Le, 2)));
        assert_eq!(TextEncoding::detect_bom(b"abc"), None);
    }

    #[test]
    fn utf16_newlines_respect_alignment() {
        // "a\n" then a code unit 0x0A00 ('\u{0a00}') which must not count.
        let mut b: Vec<u8> = Vec::new();
        for u in "a\n\u{0a00}b\n".encode_utf16() {
            b.extend_from_slice(&u.to_le_bytes());
        }
        let mut starts = vec![];
        TextEncoding::Utf16Le.scan_newlines(&b, 0, |s| starts.push(s));
        assert_eq!(starts, vec![4, 10]);
    }

    #[test]
    fn strips_escapes() {
        assert_eq!(strip_ansi("\x1b[31mred\x1b[0m ok"), "red ok");
        assert_eq!(strip_ansi("\x1b]0;title\x07x"), "x");
        assert_eq!(strip_ansi("plain"), "plain");
    }

    #[test]
    fn trims_crlf() {
        assert_eq!(TextEncoding::Utf8.trim_line_end(b"abc\r\n"), b"abc");
        assert_eq!(TextEncoding::Utf16Le.trim_line_end(&[b'a', 0, b'\r', 0, b'\n', 0]), &[b'a', 0]);
    }
}
