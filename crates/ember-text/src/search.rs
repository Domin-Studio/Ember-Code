//! In-buffer search and replace: literal or regex, optional case and
//! whole-word matching. Results are char offsets, like everything else here.

use crate::buffer::Buffer;
use regex::{Regex, RegexBuilder};
use std::ops::Range;

/// Stop collecting matches beyond this many (the UI shows "10000+").
pub const MAX_MATCHES: usize = 10_000;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchQuery {
    pub pattern: String,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub regex: bool,
}

/// A compiled query, ready to run against buffers.
#[derive(Clone, Debug)]
pub struct Search {
    re: Regex,
    whole_word: bool,
    regex_replace: bool,
}

impl SearchQuery {
    /// `Ok(None)` for an empty pattern; `Err` with a readable message for an invalid regex.
    pub fn compile(&self) -> Result<Option<Search>, String> {
        if self.pattern.is_empty() {
            return Ok(None);
        }
        let source = if self.regex { self.pattern.clone() } else { regex::escape(&self.pattern) };
        let re = RegexBuilder::new(&source)
            .case_insensitive(!self.case_sensitive)
            .multi_line(true)
            .size_limit(10 << 20)
            .build()
            .map_err(|e| match e {
                regex::Error::Syntax(msg) => {
                    msg.lines().last().unwrap_or("invalid regular expression").trim().to_string()
                }
                regex::Error::CompiledTooBig(_) => "regular expression is too large".to_string(),
                _ => "invalid regular expression".to_string(),
            })?;
        Ok(Some(Search { re, whole_word: self.whole_word, regex_replace: self.regex }))
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Search {
    /// Byte ranges of matches in `text` (non-empty, whole-word filtered, capped).
    fn byte_matches<'t>(&'t self, text: &'t str) -> impl Iterator<Item = regex::Captures<'t>> + 't {
        self.re
            .captures_iter(text)
            .filter(|c| {
                let m = c.get(0).expect("group 0 always exists");
                !m.is_empty()
                    && (!self.whole_word
                        || (!text[..m.start()].chars().next_back().is_some_and(is_word)
                            && !text[m.end()..].chars().next().is_some_and(is_word)))
            })
            .take(MAX_MATCHES)
    }

    /// Byte ranges of matches in a plain string (for searching files on disk).
    pub fn find_bytes(&self, text: &str) -> Vec<Range<usize>> {
        self.byte_matches(text).map(|c| c.get(0).expect("group 0").range()).collect()
    }

    /// All matches as char ranges, in document order.
    pub fn find_all(&self, buffer: &Buffer) -> Vec<Range<usize>> {
        let text = buffer.text();
        let mut conv = ByteToChar::new(&text);
        self.byte_matches(&text)
            .map(|c| {
                let m = c.get(0).expect("group 0");
                conv.convert(m.start())..conv.convert(m.end())
            })
            .collect()
    }

    /// `text` with every match replaced (same expansion rules as
    /// [`Search::replacements`]), and the number of replacements.
    pub fn replace_text(&self, text: &str, replacement: &str) -> (String, usize) {
        let template = if self.regex_replace { unescape(replacement) } else { String::new() };
        let mut out = String::with_capacity(text.len());
        let (mut last, mut count) = (0, 0);
        for c in self.byte_matches(text) {
            let m = c.get(0).expect("group 0");
            out.push_str(&text[last..m.start()]);
            if self.regex_replace {
                c.expand(&template, &mut out);
            } else {
                out.push_str(replacement);
            }
            last = m.end();
            count += 1;
        }
        out.push_str(&text[last..]);
        (out, count)
    }

    /// Every match with its replacement text. In regex mode `$1`, `${name}`,
    /// `\n` and `\t` are expanded; in literal mode the text is used as is.
    pub fn replacements(&self, buffer: &Buffer, replacement: &str) -> Vec<(Range<usize>, String)> {
        let text = buffer.text();
        let template = if self.regex_replace { unescape(replacement) } else { String::new() };
        let mut conv = ByteToChar::new(&text);
        self.byte_matches(&text)
            .map(|c| {
                let m = c.get(0).expect("group 0");
                let range = conv.convert(m.start())..conv.convert(m.end());
                let with = if self.regex_replace {
                    let mut out = String::new();
                    c.expand(&template, &mut out);
                    out
                } else {
                    replacement.to_string()
                };
                (range, with)
            })
            .collect()
    }
}

/// Converts increasing byte offsets to char offsets in one pass.
struct ByteToChar<'a> {
    text: &'a str,
    byte: usize,
    chars: usize,
}

impl<'a> ByteToChar<'a> {
    fn new(text: &'a str) -> Self {
        Self { text, byte: 0, chars: 0 }
    }
    fn convert(&mut self, byte: usize) -> usize {
        debug_assert!(byte >= self.byte, "offsets must not decrease");
        self.chars += self.text[self.byte..byte].chars().count();
        self.byte = byte;
        self.chars
    }
}

/// `\n`, `\t` and `\\` in a regex replacement (as in other editors).
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Index of the first match at or after `pos` (wrapping to 0), or the last
/// match before `pos` when searching backwards (wrapping to the end).
pub fn nearest_match(matches: &[Range<usize>], pos: usize, forward: bool) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    let after = matches.partition_point(|m| m.start < pos);
    Some(match (forward, after) {
        (true, a) if a == matches.len() => 0,
        (true, a) => a,
        (false, 0) => matches.len() - 1,
        (false, a) => a - 1,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(pattern: &str) -> SearchQuery {
        SearchQuery { pattern: pattern.into(), ..Default::default() }
    }

    fn find(text: &str, query: SearchQuery) -> Vec<Range<usize>> {
        query.compile().unwrap().unwrap().find_all(&Buffer::from_text(text))
    }

    #[test]
    fn literal_case_and_unicode_offsets() {
        let text = "Ünïcode 🔥 fire FIRE fire.";
        assert_eq!(find(text, q("fire")), vec![10..14, 15..19, 20..24]);
        assert_eq!(find(text, SearchQuery { case_sensitive: true, ..q("fire") }), vec![10..14, 20..24]);
        // Special characters are literal unless regex mode is on.
        assert_eq!(find("a.b axb", q("a.b")), vec![0..3]);
        assert_eq!(find("ünï ÜNÏ", q("ünï")), vec![0..3, 4..7], "Unicode case folding");
    }

    #[test]
    fn whole_word() {
        let query = SearchQuery { whole_word: true, ..q("fire") };
        assert_eq!(find("fire firefly campfire fire_ fire.", query), vec![0..4, 28..32]);
    }

    #[test]
    fn regex_and_errors() {
        let query = SearchQuery { regex: true, ..q(r"^\s*let (\w+)") };
        assert_eq!(find("let a = 1;\n  let bb = 2;", query), vec![0..5, 11..19]);
        // Empty matches are skipped instead of looping.
        assert!(find("abc", SearchQuery { regex: true, ..q("x*") }).is_empty());
        let err = SearchQuery { regex: true, ..q("(unclosed") }.compile().unwrap_err();
        assert!(err.contains("unclosed"), "{err}");
        assert!(q("").compile().unwrap().is_none());
    }

    #[test]
    fn replacements_expand_groups_only_in_regex_mode() {
        let b = Buffer::from_text("let a = 1;\nlet b = 2;");
        let re = SearchQuery { regex: true, case_sensitive: true, ..q(r"let (\w) = (\d)") }.compile().unwrap().unwrap();
        let r = re.replacements(&b, r"const $1: i32 = $2;\t// was $0");
        assert_eq!(r[0], (0..9, "const a: i32 = 1;\t// was let a = 1".to_string()));
        assert_eq!(r[1].0, 11..20);

        let lit = q("$1").compile().unwrap().unwrap();
        assert_eq!(lit.replacements(&Buffer::from_text("x $1 y"), "$2\\n"), vec![(2..4, "$2\\n".to_string())]);
    }

    #[test]
    fn nearest_match_wraps() {
        let m = vec![2..4, 10..12, 20..22];
        assert_eq!(nearest_match(&m, 0, true), Some(0));
        assert_eq!(nearest_match(&m, 3, true), Some(1));
        assert_eq!(nearest_match(&m, 25, true), Some(0));
        assert_eq!(nearest_match(&m, 10, false), Some(0));
        assert_eq!(nearest_match(&m, 1, false), Some(2));
        assert_eq!(nearest_match(&[], 1, false), None);
    }
}
