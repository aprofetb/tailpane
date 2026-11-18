//! Rotating logs whose name changes (`catalina.2026-11-18.log`): the file
//! followed is the last one, in name order, matching a pattern in a folder.

use std::cmp::Ordering;
use std::io;
use std::path::{Path, PathBuf};

/// `*` (any run, also empty) and `?` (one character), ignoring case like
/// Windows file names. No other special characters.
pub fn wildcard_match(pattern: &str, name: &str) -> bool {
    let p: Vec<char> = pattern.chars().flat_map(char::to_lowercase).collect();
    let n: Vec<char> = name.chars().flat_map(char::to_lowercase).collect();
    // Iterative match with backtracking to the last `*`.
    let (mut pi, mut ni) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || (p[pi] != '*' && p[pi] == n[ni])) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ni));
            pi += 1;
        } else if let Some((sp, sn)) = star {
            pi = sp + 1;
            ni = sn + 1;
            star = Some((sp, sn + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == '*')
}

/// Name order, ignoring case, with runs of digits compared as numbers, so
/// `app.9.log` comes before `app.10.log`. Zero-padded dates sort as usual.
pub fn name_cmp(a: &str, b: &str) -> Ordering {
    let (a, b) = (a.to_lowercase(), b.to_lowercase());
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return a.cmp(&b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut s = String::new();
                    while let Some(&c) = it.peek().filter(|c| c.is_ascii_digit()) {
                        s.push(c);
                        it.next();
                    }
                    s
                };
                let (m, n) = (take(&mut x), take(&mut y));
                let (mt, nt) = (m.trim_start_matches('0'), n.trim_start_matches('0'));
                let o = mt.len().cmp(&nt.len()).then_with(|| mt.cmp(nt));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(c), Some(d)) => {
                if c != d {
                    return c.cmp(&d);
                }
                x.next();
                y.next();
            }
        }
    }
}

/// Names of the files in `dir` matching `pattern`, in name order (newest last).
pub fn matching_files(dir: &Path, pattern: &str) -> io::Result<Vec<String>> {
    let mut names: Vec<String> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| wildcard_match(pattern, n))
        .collect();
    names.sort_by(|a, b| name_cmp(a, b));
    Ok(names)
}

/// The file to follow: the last match in name order, if any.
pub fn newest_match(dir: &Path, pattern: &str) -> io::Result<Option<PathBuf>> {
    Ok(matching_files(dir, pattern)?.pop().map(|n| dir.join(n)))
}

/// A pattern for files named like `name`: each run of digits (with `-`
/// or `_` between digits, as in dates) becomes `*`.
/// `catalina.2026-11-18.log` → `catalina.*.log`, `app.log.3` → `app.log.*`.
pub fn suggest_pattern(name: &str) -> String {
    let c: Vec<char> = name.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < c.len() {
        if c[i].is_ascii_digit() {
            while i < c.len() && (c[i].is_ascii_digit() || ((c[i] == '-' || c[i] == '_') && c.get(i + 1).is_some_and(|d| d.is_ascii_digit()))) {
                i += 1;
            }
            out.push('*');
        } else {
            out.push(c[i]);
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcards() {
        assert!(wildcard_match("catalina.*.log", "catalina.2026-11-18.log"));
        assert!(wildcard_match("CATALINA.*.LOG", "catalina.2026-11-18.log"));
        assert!(!wildcard_match("catalina.*.log", "catalina.out"));
        assert!(!wildcard_match("catalina.*.log", "localhost.2026-11-18.log"));
        assert!(wildcard_match("app?.log", "app1.log"));
        assert!(!wildcard_match("app?.log", "app.log"));
        assert!(wildcard_match("*", "anything"));
        assert!(wildcard_match("a*b*c", "a-xx-b-yy-c"));
        assert!(!wildcard_match("a*b*c", "a-xx-b-yy-d"));
        assert!(wildcard_match("*.log", ".log"));
    }

    #[test]
    fn name_order_is_natural_and_ignores_case() {
        let mut v = vec!["app.10.log", "app.9.log", "App.2.log", "app.1.log"];
        v.sort_by(|a, b| name_cmp(a, b));
        assert_eq!(v, ["app.1.log", "App.2.log", "app.9.log", "app.10.log"]);
        let mut d = vec!["catalina.2026-11-18.log", "catalina.2026-09-30.log", "catalina.2026-11-02.log"];
        d.sort_by(|a, b| name_cmp(a, b));
        assert_eq!(d, ["catalina.2026-09-30.log", "catalina.2026-11-02.log", "catalina.2026-11-18.log"]);
    }

    #[test]
    fn suggests_a_pattern_from_a_name() {
        assert_eq!(suggest_pattern("catalina.2026-11-18.log"), "catalina.*.log");
        assert_eq!(suggest_pattern("app.log.3"), "app.log.*");
        assert_eq!(suggest_pattern("server_20261118_1.log"), "server_*.log");
        assert_eq!(suggest_pattern("access-log-2026-11-18.txt"), "access-log-*.txt");
        assert_eq!(suggest_pattern("plain.log"), "plain.log");
    }

    #[test]
    fn newest_match_picks_the_last_name() {
        let dir = tempfile::tempdir().unwrap();
        for n in ["catalina.2026-11-17.log", "catalina.2026-11-18.log", "catalina.out", "localhost.2026-11-19.log"] {
            std::fs::write(dir.path().join(n), "x\n").unwrap();
        }
        std::fs::create_dir(dir.path().join("catalina.2026-12-01.log")).unwrap(); // a folder: ignored
        assert_eq!(newest_match(dir.path(), "catalina.*.log").unwrap(), Some(dir.path().join("catalina.2026-11-18.log")));
        assert_eq!(newest_match(dir.path(), "nothing.*").unwrap(), None);
        assert!(newest_match(&dir.path().join("missing"), "*").is_err());
    }
}
