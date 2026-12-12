//! Turns highlight rules and search hits into non-overlapping styled
//! segments for one line. Pure logic, no UI types.

use tail_app::HighlightRule;
use tail_core::{MatchOptions, Matcher};

/// Palette slot a rule colors with; resolved to a theme color at render time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Error,
    Warning,
    Info,
    Success,
    Muted,
    Accent(u8),
    Rgb(u32),
}

impl Slot {
    pub fn parse(s: &str) -> Slot {
        let s = s.trim();
        if let Some(hex) = s.strip_prefix('#')
            && hex.len() == 6
            && let Ok(v) = u32::from_str_radix(hex, 16)
        {
            return Slot::Rgb(v);
        }
        match s.to_ascii_lowercase().as_str() {
            "error" | "red" => Slot::Error,
            "warning" | "yellow" => Slot::Warning,
            "info" | "blue" => Slot::Info,
            "success" | "green" => Slot::Success,
            "muted" | "gray" | "grey" => Slot::Muted,
            other => Slot::Accent(other.strip_prefix("accent").and_then(|n| n.parse().ok()).unwrap_or(1).clamp(1, 6)),
        }
    }
}

pub struct CompiledRule {
    pub matcher: Matcher,
    pub slot: Slot,
    pub whole_line: bool,
}

/// Compiles enabled rules, skipping invalid patterns (reported in the second value).
pub fn compile(rules: &[HighlightRule]) -> (Vec<CompiledRule>, Vec<String>) {
    let mut ok = Vec::new();
    let mut errors = Vec::new();
    for r in rules.iter().filter(|r| r.enabled && !r.pattern.is_empty()) {
        match Matcher::new(&r.pattern, MatchOptions { regex: r.regex, case_sensitive: r.case_sensitive, whole_word: false }) {
            Ok(m) => ok.push(CompiledRule { matcher: m, slot: Slot::parse(&r.color), whole_line: r.whole_line }),
            Err(e) => errors.push(format!("{}: {e}", if r.name.is_empty() { &r.pattern } else { &r.name })),
        }
    }
    (ok, errors)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct SegStyle {
    pub fg: Option<Slot>,
    /// Search hit (any match of the find pattern).
    pub find: bool,
    /// The current find result.
    pub find_current: bool,
    pub bold: bool,
}

/// Rules and find match against the full display line, even when only `prefix` of it is laid
/// out, so the pane edge never changes what matches. Returned byte ranges are clamped to the
/// prefix, sorted and non-overlapping.
/// The first matching rule wins for overlapping text; find hits are layered on top.
pub fn segments(full_line: &str, prefix: &str, rules: &[CompiledRule], find: Option<&Matcher>, current: bool) -> (Option<Slot>, Vec<(usize, usize, SegStyle)>) {
    debug_assert!(full_line.starts_with(prefix));
    let visible = prefix.len();
    let mut line_slot = None;
    // Per-byte style would be simplest but wasteful; collect spans and sweep.
    let mut spans: Vec<(usize, usize, u8, Slot)> = Vec::new(); // (start, end, priority, slot)
    for (prio, r) in rules.iter().enumerate() {
        if r.whole_line {
            if line_slot.is_none() && r.matcher.is_match(full_line) {
                line_slot = Some(r.slot);
            }
            continue;
        }
        for (s, e) in r.matcher.find_ranges(full_line, visible).take(64) {
            spans.push((s, e.min(visible), prio as u8, r.slot));
        }
    }
    let mut finds: Vec<(usize, usize)> = Vec::new();
    if let Some(f) = find {
        finds.extend(f.find_ranges(full_line, visible).take(256).map(|(s, e)| (s, e.min(visible))));
    }
    if spans.is_empty() && finds.is_empty() {
        return (line_slot, Vec::new());
    }
    let mut cuts: Vec<usize> = Vec::with_capacity(spans.len() * 2 + finds.len() * 2);
    for &(s, e, _, _) in &spans {
        cuts.push(s);
        cuts.push(e);
    }
    for &(s, e) in &finds {
        cuts.push(s);
        cuts.push(e);
    }
    cuts.sort_unstable();
    cuts.dedup();
    let mut out: Vec<(usize, usize, SegStyle)> = Vec::new();
    for w in cuts.windows(2) {
        let (a, b) = (w[0], w[1]);
        if a >= b {
            continue;
        }
        let fg = spans.iter().filter(|(s, e, _, _)| *s <= a && b <= *e).min_by_key(|(_, _, p, _)| *p).map(|x| x.3);
        let is_find = finds.iter().any(|(s, e)| *s <= a && b <= *e);
        if fg.is_none() && !is_find {
            continue;
        }
        let st = SegStyle { fg, find: is_find, find_current: is_find && current, bold: false };
        match out.last_mut() {
            Some(last) if last.1 == a && last.2 == st => last.1 = b,
            _ => out.push((a, b, st)),
        }
    }
    (line_slot, out)
}

/// Expands tabs to spaces (tab stops every `width` columns) and replaces
/// other control characters with a visible symbol.
pub fn expand(line: &str, width: usize) -> std::borrow::Cow<'_, str> {
    if !line.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return std::borrow::Cow::Borrowed(line);
    }
    let mut out = String::with_capacity(line.len() + 16);
    let mut col = 0usize;
    for c in line.chars() {
        match c {
            '\t' => {
                let n = width - (col % width);
                out.extend(std::iter::repeat_n(' ', n));
                col += n;
            }
            c if (c as u32) < 0x20 || c == '\u{7f}' => {
                out.push('·');
                col += 1;
            }
            c => {
                out.push(c);
                col += 1;
            }
        }
    }
    std::borrow::Cow::Owned(out)
}

/// First `n` characters of `line`.
pub fn clip_chars(line: &str, n: usize) -> &str {
    match line.char_indices().nth(n) {
        Some((i, _)) => &line[..i],
        None => line,
    }
}

/// Cuts a line for display at a char boundary.
pub fn clip(line: &str, max_bytes: usize) -> &str {
    if line.len() <= max_bytes {
        return line;
    }
    let mut i = max_bytes;
    while !line.is_char_boundary(i) {
        i -= 1;
    }
    &line[..i]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(p: &str, c: &str) -> HighlightRule {
        HighlightRule { pattern: p.into(), color: c.into(), regex: true, case_sensitive: true, ..Default::default() }
    }

    #[test]
    fn first_rule_wins_and_find_layers() {
        let (rules, errs) = compile(&[rule("ERROR", "error"), rule("ERR", "warning"), rule("[", "muted")]);
        assert_eq!(errs.len(), 1, "invalid regex reported");
        let find = Matcher::new("ROR x", MatchOptions::default()).unwrap();
        let line = "an ERROR x";
        let (ls, segs) = segments(line, line, &rules, Some(&find), false);
        assert_eq!(ls, None);
        // "ER" (3..5) error, "ROR" (5..8) error+find, " x" (8..10) find only.
        assert_eq!(segs, vec![
            (3, 5, SegStyle { fg: Some(Slot::Error), ..Default::default() }),
            (5, 8, SegStyle { fg: Some(Slot::Error), find: true, ..Default::default() }),
            (8, 10, SegStyle { find: true, ..Default::default() }),
        ]);
    }

    #[test]
    fn whole_line_rule() {
        let mut r = rule("WARN", "#112233");
        r.whole_line = true;
        let (rules, _) = compile(&[r]);
        let line = "x WARN y";
        let (ls, segs) = segments(line, line, &rules, None, false);
        assert_eq!(ls, Some(Slot::Rgb(0x112233)));
        assert!(segs.is_empty());
    }

    #[test]
    fn whole_line_color_is_independent_of_horizontal_scroll() {
        let mut r = rule(r"status=5\d{2}$", "error");
        r.whole_line = true;
        let (rules, _) = compile(&[r, rule("status", "info")]);
        let line = expand("café\tstatus=503", 8);
        for cols in [4, 12, 15, 18] {
            let prefix = clip_chars(&line, cols);
            let (color, spans) = segments(&line, prefix, &rules, None, false);
            assert_eq!(color, Some(Slot::Error));
            assert!(spans.iter().all(|&(_, end, _)| end <= prefix.len()));
        }
        // The pane edge is not the end of the line for a $ anchor.
        let longer = format!("{line} retrying");
        assert_eq!(segments(&longer, &line, &rules, None, false).0, None);
    }

    #[test]
    fn matches_cut_by_the_pane_edge() {
        let (rules, _) = compile(&[rule("ERROR", "error"), rule(r"\w+$", "info")]);
        let find = Matcher::new("RROR x", MatchOptions::default()).unwrap();
        let line = "an ERROR x tail";
        // The edge falls inside "ERROR": the visible part is still colored, and the
        // edge is not the end of the line for the $ rule.
        let (_, segs) = segments(line, &line[..6], &rules, Some(&find), false);
        assert_eq!(segs, vec![
            (3, 4, SegStyle { fg: Some(Slot::Error), find: false, find_current: false, bold: false }),
            (4, 6, SegStyle { fg: Some(Slot::Error), find: true, find_current: false, bold: false }),
        ]);
        // Matches that start past the edge are dropped.
        assert!(segments(line, &line[..3], &rules, Some(&find), false).1.is_empty());
        // The $ rule alone, so no other rule can cover a wrong match at the edge.
        let (anchored, _) = compile(&[rule(r"\w+$", "info")]);
        assert!(segments(line, &line[..6], &anchored, None, false).1.is_empty());
        assert_eq!(segments(line, &line[..13], &anchored, None, false).1, vec![
            (11, 13, SegStyle { fg: Some(Slot::Info), find: false, find_current: false, bold: false }),
        ]);
        // A pattern that can match nothing still yields only its real matches.
        let (digits, _) = compile(&[rule(r"\d*", "info")]);
        assert_eq!(segments("ab 12 cd 34", "ab 12 c", &digits, None, false).1, vec![
            (3, 5, SegStyle { fg: Some(Slot::Info), find: false, find_current: false, bold: false }),
        ]);
    }

    #[test]
    fn tabs_and_controls() {
        assert_eq!(expand("a\tb", 4), "a   b");
        assert_eq!(expand("ab\x07", 4), "ab·");
        assert_eq!(expand("plain", 4), "plain");
        assert_eq!(clip("héllo", 2), "h");
    }

    #[test]
    fn slots() {
        assert_eq!(Slot::parse("accent3"), Slot::Accent(3));
        assert_eq!(Slot::parse("#ff0000"), Slot::Rgb(0xff0000));
        assert_eq!(Slot::parse("WARNING"), Slot::Warning);
    }
}
