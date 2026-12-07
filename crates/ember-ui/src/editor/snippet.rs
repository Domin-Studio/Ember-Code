//! Snippets (the LSP / VS Code syntax): `$1`, `${1:default}`, `${1|a,b|}`,
//! `$0`, nested placeholders, `\$` escapes and variables (`$TM_FILENAME`).
//! After a snippet is inserted, Tab and Shift+Tab move between its
//! placeholders; repeated numbers are edited together.

use std::collections::HashMap;
use std::ops::Range;

/// A snippet a plugin brings: what to type, what it inserts, and a description.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnippetDef {
    pub prefix: String,
    pub body: String,
    pub description: String,
}

/// Snippets of enabled plugins by language id.
#[derive(Default)]
pub struct PluginSnippets(pub HashMap<String, Vec<SnippetDef>>);

impl gpui::Global for PluginSnippets {}

/// Reads a snippet file in VS Code's format: `{"Name": {"prefix": "x" or
/// ["x", "y"], "body": "text" or ["line", "line"], "description": "…"}}`.
/// Comments and trailing commas are allowed. Malformed entries are skipped.
pub fn load_snippet_file(text: &str) -> Result<Vec<SnippetDef>, String> {
    let json = ember_settings::vscode::parse_jsonc(text)?;
    let Some(map) = json.as_object() else { return Err("expected an object of snippets".into()) };
    let strings = |v: Option<&serde_json::Value>| -> Vec<String> {
        match v {
            Some(serde_json::Value::String(s)) => vec![s.clone()],
            Some(serde_json::Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
            _ => Vec::new(),
        }
    };
    let mut out = Vec::new();
    for (name, def) in map {
        let body = strings(def.get("body")).join("\n");
        if body.is_empty() {
            continue;
        }
        let description = def.get("description").and_then(|d| d.as_str()).unwrap_or(name).to_string();
        for prefix in strings(def.get("prefix")) {
            if !prefix.trim().is_empty() {
                out.push(SnippetDef { prefix, body: body.clone(), description: description.clone() });
            }
        }
    }
    out.sort_by(|a, b| a.prefix.cmp(&b.prefix));
    Ok(out)
}

/// Fits a multi-line snippet body to where it is inserted: tabs become the
/// indent unit and every line after the first gets the current line's indentation.
pub fn adapt_body(body: &str, line_indent: &str, indent_unit: &str) -> String {
    let mut out = String::with_capacity(body.len());
    for (i, line) in body.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
            out.push_str(line_indent);
        }
        let tabs = line.chars().take_while(|c| *c == '\t').count();
        out.push_str(&indent_unit.repeat(tabs));
        out.push_str(&line[tabs..]);
    }
    out
}

/// A parsed snippet: its text, and each tab stop's number and char range in it.
#[derive(Debug, PartialEq, Eq)]
pub struct Snippet {
    pub text: String,
    pub stops: Vec<(u32, Range<usize>)>,
}

/// Values for snippet variables; unknown ones expand to their default or nothing.
#[derive(Default)]
pub struct Variables {
    pub file_name: String,
    pub file_stem: String,
    pub selected: String,
}

impl Variables {
    fn get(&self, name: &str) -> Option<String> {
        Some(match name {
            "TM_FILENAME" => self.file_name.clone(),
            "TM_FILENAME_BASE" => self.file_stem.clone(),
            "TM_SELECTED_TEXT" | "SELECTION" => self.selected.clone(),
            _ => return None,
        })
    }
}

pub fn parse(src: &str, vars: &Variables) -> Snippet {
    let chars: Vec<char> = src.chars().collect();
    let mut out = Snippet { text: String::new(), stops: Vec::new() };
    let mut len = 0;
    parse_into(&chars, &mut 0, &mut out, &mut len, vars, false);
    out
}

/// Parses until the end (or an unmatched `}` when `nested`), appending text
/// and stops; `len` counts chars written so far.
fn parse_into(chars: &[char], i: &mut usize, out: &mut Snippet, len: &mut usize, vars: &Variables, nested: bool) {
    let push = |out: &mut Snippet, len: &mut usize, s: &str| {
        out.text.push_str(s);
        *len += s.chars().count();
    };
    while *i < chars.len() {
        let c = chars[*i];
        match c {
            // Only `\$`, `\}` and `\\` are escapes; other backslashes (regexes, paths) stay.
            '\\' if matches!(chars.get(*i + 1), Some('$' | '}' | '\\')) => {
                push(out, len, &chars[*i + 1].to_string());
                *i += 2;
            }
            '}' if nested => return,
            '$' => {
                *i += 1;
                if *i < chars.len() && chars[*i].is_ascii_digit() {
                    let n = number(chars, i);
                    mirror(out, len, n);
                } else if *i < chars.len() && chars[*i] == '{' {
                    *i += 1;
                    if *i < chars.len() && chars[*i].is_ascii_digit() {
                        let n = number(chars, i);
                        let start = *len;
                        match chars.get(*i) {
                            Some(':') => {
                                *i += 1;
                                parse_into(chars, i, out, len, vars, true);
                            }
                            Some('|') => {
                                *i += 1;
                                let mut choice = String::new();
                                while *i < chars.len() && chars[*i] != '|' {
                                    choice.push(chars[*i]);
                                    *i += 1;
                                }
                                *i += 1; // '|'
                                push(out, len, choice.split(',').next().unwrap_or(""));
                            }
                            _ => {}
                        }
                        // The closing brace.
                        if chars.get(*i) == Some(&'}') {
                            *i += 1;
                        }
                        if start == *len {
                            mirror(out, len, n);
                        } else {
                            out.stops.push((n, start..*len));
                        }
                    } else {
                        // ${NAME} or ${NAME:default}
                        let mut name = String::new();
                        while *i < chars.len() && (chars[*i].is_ascii_alphanumeric() || chars[*i] == '_') {
                            name.push(chars[*i]);
                            *i += 1;
                        }
                        match (vars.get(&name), chars.get(*i)) {
                            (Some(v), Some(':')) => {
                                *i += 1;
                                let mut ignored = Snippet { text: String::new(), stops: Vec::new() };
                                parse_into(chars, i, &mut ignored, &mut 0, vars, true);
                                push(out, len, &v);
                            }
                            (Some(v), _) => push(out, len, &v),
                            (None, Some(':')) => {
                                *i += 1;
                                parse_into(chars, i, out, len, vars, true);
                            }
                            (None, _) => {}
                        }
                        if chars.get(*i) == Some(&'}') {
                            *i += 1;
                        }
                    }
                } else if *i < chars.len() && (chars[*i].is_ascii_alphabetic() || chars[*i] == '_') {
                    let mut name = String::new();
                    while *i < chars.len() && (chars[*i].is_ascii_alphanumeric() || chars[*i] == '_') {
                        name.push(chars[*i]);
                        *i += 1;
                    }
                    if let Some(v) = vars.get(&name) {
                        push(out, len, &v);
                    }
                } else {
                    push(out, len, "$");
                }
            }
            _ => {
                push(out, len, &c.to_string());
                *i += 1;
            }
        }
    }
}

/// A stop without its own text repeats the text of an earlier stop with
/// the same number (`${1:name} … $1`).
fn mirror(out: &mut Snippet, len: &mut usize, n: u32) {
    let start = *len;
    let earlier = out.stops.iter().find(|(m, r)| *m == n && !r.is_empty()).map(|(_, r)| r.clone());
    if let Some(r) = earlier {
        let text: String = out.text.chars().skip(r.start).take(r.len()).collect();
        out.text.push_str(&text);
        *len += r.len();
    }
    out.stops.push((n, start..*len));
}

fn number(chars: &[char], i: &mut usize) -> u32 {
    let mut n = 0u32;
    while *i < chars.len() && chars[*i].is_ascii_digit() {
        n = n.saturating_mul(10).saturating_add(chars[*i].to_digit(10).unwrap_or(0));
        *i += 1;
    }
    n
}

/// The places Tab visits after a snippet is inserted: absolute char ranges,
/// one list per stop (several when a number repeats), `$0` (or the end) last.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub stops: Vec<Vec<Range<usize>>>,
    pub current: usize,
}

impl Session {
    /// For `snippet` inserted at char `at`; None when there is nowhere to go
    /// but the end (no numbered stops).
    pub fn new(snippet: &Snippet, at: usize) -> Option<Session> {
        let mut numbers: Vec<u32> = snippet.stops.iter().map(|(n, _)| *n).filter(|n| *n != 0).collect();
        numbers.sort_unstable();
        numbers.dedup();
        if numbers.is_empty() {
            return None;
        }
        let abs = |r: &Range<usize>| at + r.start..at + r.end;
        let mut stops: Vec<Vec<Range<usize>>> = numbers
            .iter()
            .map(|n| snippet.stops.iter().filter(|(m, _)| m == n).map(|(_, r)| abs(r)).collect())
            .collect();
        let end = at + snippet.text.chars().count();
        let last = snippet.stops.iter().find(|(n, _)| *n == 0).map_or(end..end, |(_, r)| abs(r));
        stops.push(vec![last]);
        Some(Session { stops, current: 0 })
    }

    /// Moves every stop through an edit of the text (a char mapping).
    pub fn map(&mut self, map: impl Fn(usize, bool) -> usize) {
        for stop in &mut self.stops {
            for r in stop.iter_mut() {
                // Typing at either edge of a placeholder grows it.
                *r = map(r.start, false)..map(r.end, true);
            }
        }
    }

    /// Whether `pos` is in (or at the edge of) the current stop.
    pub fn contains(&self, pos: usize) -> bool {
        self.stops.get(self.current).is_some_and(|s| s.iter().any(|r| r.start <= pos && pos <= r.end))
    }

    pub fn is_last(&self) -> bool {
        self.current + 1 >= self.stops.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Snippet {
        parse(s, &Variables { file_name: "bot.js".into(), file_stem: "bot".into(), selected: String::new() })
    }

    #[test]
    fn placeholders_choices_and_final_stop() {
        let s = p("client.on('${1:ready}', (${2:arg}) => {\n\t$0\n});");
        assert_eq!(s.text, "client.on('ready', (arg) => {\n\t\n});");
        assert_eq!(s.stops, [(1, 11..16), (2, 20..23), (0, 31..31)]);
        let s = p("${1|const,let,var|} ${2:name} = $1;");
        assert_eq!(s.text, "const name = const;", "a repeated number mirrors the first one");
        assert_eq!(s.stops, [(1, 0..5), (2, 6..10), (1, 13..18)]);
    }

    #[test]
    fn nesting_escapes_and_variables() {
        let s = p("${1:new ${2:Thing}()} \\$5 \\} $TM_FILENAME_BASE ${TM_FILENAME} ${UNKNOWN:dflt} $UNSET.");
        assert_eq!(s.text, "new Thing() $5 } bot bot.js dflt .");
        assert_eq!(s.stops, [(2, 4..9), (1, 0..11)]);
        assert_eq!(p("cost $ 5").text, "cost $ 5");
        // Only `\$`, `\}` and `\\` escape: regexes and template literals survive.
        assert_eq!(p(r"split(/\s+/) \\ `\${x}`").text, r"split(/\s+/) \ `${x}`");
    }

    #[test]
    fn sessions_visit_numbers_in_order_then_the_end() {
        let s = p("${2:b} ${1:a} $1");
        let session = Session::new(&s, 10).unwrap();
        assert_eq!(session.stops, vec![vec![12..13, 14..15], vec![10..11], vec![15..15]]);
        assert!(Session::new(&p("plain $0 text"), 0).is_none(), "nothing to tab through");
    }

    #[test]
    fn snippet_files_in_vscode_format() {
        let defs = load_snippet_file(
            r#"{
            // comment
            "Log": {"prefix": ["log", "cl"], "body": ["console.log($1);", "$0"], "description": "Log output"},
            "Bad": {"prefix": "x"},
            "Arrow": {"prefix": "af", "body": "($1) => $0",},
        }"#,
        )
        .unwrap();
        let got: Vec<(&str, &str, &str)> =
            defs.iter().map(|d| (d.prefix.as_str(), d.body.as_str(), d.description.as_str())).collect();
        assert_eq!(
            got,
            [
                ("af", "($1) => $0", "Arrow"),
                ("cl", "console.log($1);\n$0", "Log output"),
                ("log", "console.log($1);\n$0", "Log output")
            ]
        );
        assert!(load_snippet_file("[1]").is_err());
    }

    #[test]
    fn bodies_take_the_line_indentation() {
        assert_eq!(adapt_body("if ($1) {\n\t$0\n}", "    ", "  "), "if ($1) {\n      $0\n    }");
    }

    #[test]
    fn stops_follow_edits() {
        let s = p("f(${1:x}, ${2:y})");
        let mut session = Session::new(&s, 0).unwrap();
        // Type "abc" over "x" (2..3): later stops move by two.
        session.map(|pos, _| if pos >= 3 { pos + 2 } else { pos });
        assert_eq!(session.stops[0], vec![2..5]);
        assert_eq!(session.stops[1], vec![7..8]);
        assert!(session.contains(5));
    }
}
