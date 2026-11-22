//! "Shorten lines" rules: a regex and a "show as" template per rule, applied
//! to a line's text for display. The source is never changed.

use std::borrow::Cow;

/// Longest line prefix a rule is tried on (a longer line is shown as it is).
const SHORTEN_LINE_CAP: usize = 64 << 10;

/// Compiled rules, applied in order: every match of a rule's pattern is
/// replaced by its template (`$1`, `${name}`, `$0` = the whole match), and
/// the next rule sees the result. A line no pattern matches is untouched.
#[derive(Clone, Debug, Default)]
pub struct Shortener {
    rules: Vec<(regex::Regex, String)>,
}

impl Shortener {
    /// Compiles `(pattern, show_as)` pairs, skipping invalid patterns
    /// (reported in the second value) and empty ones.
    pub fn new<'a>(rules: impl IntoIterator<Item = (&'a str, &'a str)>) -> (Shortener, Vec<String>) {
        let mut ok = Vec::new();
        let mut errors = Vec::new();
        for (pattern, show_as) in rules {
            if pattern.is_empty() {
                continue;
            }
            match regex::RegexBuilder::new(pattern).size_limit(32 << 20).build() {
                Ok(re) => ok.push((re, show_as.to_string())),
                Err(e) => errors.push(format!("{pattern}: {e}")),
            }
        }
        (Shortener { rules: ok }, errors)
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// The text to show for `line`.
    pub fn apply<'a>(&self, line: &'a str) -> Cow<'a, str> {
        if self.rules.is_empty() || line.len() > SHORTEN_LINE_CAP {
            return Cow::Borrowed(line);
        }
        let mut out = Cow::Borrowed(line);
        for (re, show_as) in &self.rules {
            if let Cow::Owned(s) = re.replace_all(&out, show_as.as_str()) {
                out = Cow::Owned(s);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: &str = "2026-11-22 15:30:04.611 [http-nio-8191-exec-5] [gtimer] INFO  m.s.io.ws.PublicComplaintProcessor - closeWoInRvision() executed successfully {Closed Complaints=0, Processed Complaints=0}";

    #[test]
    fn groups_keep_the_wanted_parts_of_a_line() {
        let (s, errors) = Shortener::new([(r"^(\S+ \S+) \[[^\]]*\] \[[^\]]*\] (\w+\s+)(?:[\w$]+\.)*([\w$]+ - .*)$", "$1 $2$3")]);
        assert!(errors.is_empty());
        assert_eq!(s.apply(LINE), "2026-11-22 15:30:04.611 INFO  PublicComplaintProcessor - closeWoInRvision() executed successfully {Closed Complaints=0, Processed Complaints=0}");
    }

    #[test]
    fn lines_that_do_not_match_are_untouched_and_not_copied() {
        let (s, _) = Shortener::new([(r"^\d{4}-\S+ \S+ \[.*?\] ", "")]);
        assert!(matches!(s.apply("plain text without a timestamp"), Cow::Borrowed(_)));
        assert!(matches!(Shortener::default().apply(LINE), Cow::Borrowed(_)));
    }

    #[test]
    fn rules_apply_in_order_and_to_every_match() {
        let (s, _) = Shortener::new([
            // Drop every [bracketed] part, then the package prefix of class names.
            (r"\[[^\]]*\] ", ""),
            (r"(?:[a-z][\w$]*\.)+([A-Z][\w$]*)", "$1"),
        ]);
        assert_eq!(s.apply(LINE), "2026-11-22 15:30:04.611 INFO  PublicComplaintProcessor - closeWoInRvision() executed successfully {Closed Complaints=0, Processed Complaints=0}");
        // `$0` keeps only the match when the pattern covers the line.
        let (keep, _) = Shortener::new([(r"^.*?(INFO .*)$", "$1")]);
        assert_eq!(keep.apply("x y INFO  done"), "INFO  done");
    }

    #[test]
    fn bad_patterns_are_reported_and_skipped() {
        let (s, errors) = Shortener::new([("(unclosed", "x"), ("", "y"), ("b", "B")]);
        assert_eq!(errors.len(), 1);
        assert!(errors[0].starts_with("(unclosed"));
        assert_eq!(s.apply("abc"), "aBc");
    }

    #[test]
    fn very_long_lines_are_left_alone() {
        let (s, _) = Shortener::new([("a", "")]);
        let long = "a".repeat(SHORTEN_LINE_CAP + 1);
        assert_eq!(s.apply(&long).len(), long.len());
    }
}
