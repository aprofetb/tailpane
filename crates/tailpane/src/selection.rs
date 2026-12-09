//! Selections in a log view: whole lines, a text range across lines, or a
//! rectangle. Columns count characters of the displayed text (tabs expanded).

/// A character position: source line and column.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub line: u64,
    pub col: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Selection {
    /// Whole lines from the gutter (or triple-click).
    Lines { anchor: u64, head: u64 },
    /// Text from `anchor` to `head`; `rect` selects the same columns on every line.
    Text { anchor: Pos, head: Pos, rect: bool },
}

impl Selection {
    /// First and last source line touched.
    pub fn line_range(&self) -> (u64, u64) {
        match *self {
            Selection::Lines { anchor, head } => (anchor.min(head), anchor.max(head)),
            Selection::Text { anchor, head, .. } => (anchor.line.min(head.line), anchor.line.max(head.line)),
        }
    }

    pub fn is_empty(&self) -> bool {
        matches!(*self, Selection::Text { anchor, head, rect } if anchor == head || (rect && anchor.col == head.col))
    }

    /// Lines covered, counting a partial line as one.
    pub fn line_count(&self) -> u64 {
        let (a, b) = self.line_range();
        b - a + 1
    }

    /// Selected columns `[from, to)` on `line`; `to == usize::MAX` means
    /// "to the end of the line, including the line break".
    pub fn cols_on(&self, line: u64) -> Option<(usize, usize)> {
        let (lo, hi) = self.line_range();
        if line < lo || line > hi {
            return None;
        }
        match *self {
            Selection::Lines { .. } => Some((0, usize::MAX)),
            Selection::Text { anchor, head, rect: true } => {
                let (a, b) = (anchor.col.min(head.col), anchor.col.max(head.col));
                (a < b).then_some((a, b))
            }
            Selection::Text { anchor, head, rect: false } => {
                let (s, e) = if anchor <= head { (anchor, head) } else { (head, anchor) };
                let from = if line == s.line { s.col } else { 0 };
                let to = if line == e.line { e.col } else { usize::MAX };
                (from < to).then_some((from, to))
            }
        }
    }

    /// The selected part of one line's displayed text (`None` if not selected).
    pub fn extract(&self, line: u64, text: &str) -> Option<String> {
        let (from, to) = self.cols_on(line)?;
        let n = text.chars().count();
        let to = to.min(n);
        if from >= to {
            // Selected but empty on this line (e.g. a rectangle past the end).
            return Some(String::new());
        }
        Some(text.chars().skip(from).take(to - from).collect())
    }

    /// Moves the selection up by `d` lines (lines dropped from a stream).
    /// Returns `None` if the selection is gone.
    pub fn shifted(&self, d: u64) -> Option<Selection> {
        let (lo, _) = self.line_range();
        if lo < d {
            return None;
        }
        Some(match *self {
            Selection::Lines { anchor, head } => Selection::Lines { anchor: anchor - d, head: head - d },
            Selection::Text { anchor, head, rect } => Selection::Text { anchor: Pos { line: anchor.line - d, ..anchor }, head: Pos { line: head.line - d, ..head }, rect },
        })
    }
}


/// Column range of the word under `col` (letters, digits, `_`, `.`, `-`, `/`, `:`
/// count as word characters so paths, ids and timestamps select whole).
pub fn word_at(text: &str, col: usize) -> (usize, usize) {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return (0, 0);
    }
    let col = col.min(chars.len() - 1);
    let is_word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | '-' | '/' | '\\' | ':');
    if !is_word(chars[col]) {
        return (col, col + 1);
    }
    let mut a = col;
    while a > 0 && is_word(chars[a - 1]) {
        a -= 1;
    }
    let mut b = col + 1;
    while b < chars.len() && is_word(chars[b]) {
        b += 1;
    }
    (a, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Clipboard text from `(line, displayed_text)` pairs, as Copy builds it
    /// (`SaveJob::text`).
    fn copy_text<'a>(sel: &Selection, lines: impl IntoIterator<Item = (u64, &'a str)>) -> String {
        let mut out: Vec<String> = Vec::new();
        for (n, text) in lines {
            if let Some(piece) = sel.extract(n, text) {
                out.push(piece);
            }
        }
        out.join("\r\n")
    }

    fn p(line: u64, col: usize) -> Pos {
        Pos { line, col }
    }

    #[test]
    fn text_selection_across_lines_in_either_direction() {
        let lines = [(10, "first line"), (11, "middle"), (12, "last line")];
        let down = Selection::Text { anchor: p(10, 6), head: p(12, 4), rect: false };
        let up = Selection::Text { anchor: p(12, 4), head: p(10, 6), rect: false };
        assert_eq!(copy_text(&down, lines), "line\r\nmiddle\r\nlast");
        assert_eq!(copy_text(&up, lines), "line\r\nmiddle\r\nlast");
        assert_eq!(down.cols_on(11), Some((0, usize::MAX)));
        assert_eq!(down.cols_on(13), None);
    }

    #[test]
    fn rectangle_takes_same_columns_on_every_line() {
        let lines = [(1, "abcdef"), (2, "ab"), (3, "uvwxyz"), (4, "")];
        let r = Selection::Text { anchor: p(4, 4), head: p(1, 1), rect: true };
        // Short lines contribute what they have; empty lines an empty row.
        assert_eq!(copy_text(&r, lines), "bcd\r\nb\r\nvwx\r\n");
    }

    #[test]
    fn lines_and_shift() {
        let s = Selection::Lines { anchor: 7, head: 5 };
        assert_eq!(s.line_range(), (5, 7));
        assert_eq!(s.line_count(), 3);
        assert_eq!(copy_text(&s, [(5, "a"), (6, "b"), (7, "c")]), "a\r\nb\r\nc");
        assert_eq!(s.shifted(5), Some(Selection::Lines { anchor: 2, head: 0 }));
        assert_eq!(s.shifted(6), None);
    }

    #[test]
    fn single_line_and_empty() {
        let s = Selection::Text { anchor: p(4, 2), head: p(4, 5), rect: false };
        assert_eq!(s.extract(4, "0123456"), Some("234".into()));
        assert!(Selection::Text { anchor: p(4, 2), head: p(4, 2), rect: false }.is_empty());
        // Unicode columns are characters, not bytes.
        assert_eq!(s.extract(4, "héllo wörld"), Some("llo".into()));
    }

    #[test]
    fn words() {
        let t = "2026-11-15 10:00:01 [ERROR] C:\\logs\\app.log failed";
        assert_eq!(word_at(t, 3), (0, 10));
        assert_eq!(word_at(t, 23), (21, 26));
        let (a, b) = word_at(t, 30);
        assert_eq!(&t[a..b], "C:\\logs\\app.log");
        assert_eq!(word_at(t, 10), (10, 11), "space selects itself");
    }
}
