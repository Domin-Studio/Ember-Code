//! Finding clickable things in terminal output: web addresses and file paths
//! with an optional position (`src/main.rs:12:5`, `C:\app\x.cs(10,3)`).

use regex::Regex;
use std::ops::Range;
use std::sync::OnceLock;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Link {
    Url(String),
    /// A path as printed (maybe relative) and a 1-based line and column.
    File {
        path: String,
        line: Option<usize>,
        col: Option<usize>,
    },
}

fn url_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"\b(?:https?|file)://[^\s<>"'`]+"#).expect("valid regex"))
}

fn path_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        // Optional drive / ./ / ../ / root, folders, a name with a letter-led
        // extension, then :line[:col] or (line[,col]).
        Regex::new(
            r"(?:[A-Za-z]:[\\/]|\.{1,2}[\\/]|[\\/])?(?:[\w.\-]+[\\/])*[\w\-]+(?:\.[\w\-]+)*\.[A-Za-z][A-Za-z0-9]{0,7}(?::(\d+)(?::(\d+))?|\((\d+)(?:,\s?(\d+))?\))?",
        )
        .expect("valid regex")
    })
}

/// Every link in a row of text, with its char-column range.
pub fn links_in(row: &str) -> Vec<(Range<usize>, Link)> {
    let col = |byte: usize| row[..byte].chars().count();
    let mut out: Vec<(Range<usize>, Link)> = Vec::new();
    let mut taken: Vec<Range<usize>> = Vec::new();
    for m in url_re().find_iter(row) {
        // Sentence punctuation after an address isn't part of it.
        let mut text = m.as_str();
        while let Some(last) = text.chars().last() {
            let unbalanced_paren = last == ')' && text.matches('(').count() < text.matches(')').count();
            if ".,;:!?'\"]}>".contains(last) || unbalanced_paren {
                text = &text[..text.len() - last.len_utf8()];
            } else {
                break;
            }
        }
        let bytes = m.start()..m.start() + text.len();
        out.push((col(bytes.start)..col(bytes.end), Link::Url(text.to_string())));
        taken.push(bytes);
    }
    for c in path_re().captures_iter(row) {
        let m = c.get(0).expect("group 0");
        if taken.iter().any(|t| t.start < m.end() && m.start() < t.end) {
            continue; // part of an address
        }
        let num = |i: usize| c.get(i).and_then(|g| g.as_str().parse::<usize>().ok());
        let path_end = c.get(1).or(c.get(3)).map_or(m.end(), |g| g.start() - 1);
        out.push((
            col(m.start())..col(m.end()),
            Link::File { path: row[m.start()..path_end].to_string(), line: num(1).or(num(3)), col: num(2).or(num(4)) },
        ));
    }
    out.sort_by_key(|(r, _)| r.start);
    out
}

/// The link covering char column `col`, if any.
pub fn link_at(row: &str, col: usize) -> Option<(Range<usize>, Link)> {
    links_in(row).into_iter().find(|(r, _)| r.contains(&col))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, line: Option<usize>, col: Option<usize>) -> Link {
        Link::File { path: path.into(), line, col }
    }

    #[test]
    fn urls() {
        let row = "See https://example.com/docs?a=1. Or (https://en.wikipedia.org/wiki/Rust_(programming_language)).";
        let links = links_in(row);
        assert_eq!(links[0].1, Link::Url("https://example.com/docs?a=1".into()), "trailing period dropped");
        assert_eq!(
            links[1].1,
            Link::Url("https://en.wikipedia.org/wiki/Rust_(programming_language)".into()),
            "balanced parentheses kept, the closing one of the sentence dropped"
        );
        assert_eq!(links.len(), 2, "no file links inside addresses: {links:?}");
        assert_eq!(&row[links[0].0.clone()], "https://example.com/docs?a=1");
    }

    #[test]
    fn compiler_style_paths() {
        assert_eq!(link_at("  --> src/main.rs:12:5", 8).unwrap().1, file("src/main.rs", Some(12), Some(5)));
        assert_eq!(
            link_at("error at C:\\app\\Program.cs(10,3): x", 12).unwrap().1,
            file("C:\\app\\Program.cs", Some(10), Some(3))
        );
        assert_eq!(link_at("./web/index.ts:7 failed", 2).unwrap().1, file("./web/index.ts", Some(7), None));
        assert_eq!(link_at("open README.md now", 6).unwrap().1, file("README.md", None, None));
        assert_eq!(link_at("Cargo.lock", 0).unwrap().0, 0..10);
    }

    #[test]
    fn not_links() {
        assert!(links_in("version 1.2.3 took 0.5s").is_empty(), "numbers aren't files");
        assert!(link_at("plain words here", 3).is_none());
        assert_eq!(link_at("é → a.rs:1", 4).unwrap().0, 4..10, "columns count chars, not bytes");
    }
}
