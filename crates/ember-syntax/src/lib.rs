//! Syntax highlighting with tree-sitter.
//!
//! [`grammar`] finds (and lazily compiles) the grammar and highlight query for
//! a language id from `ember-core`. A [`Syntax`] owns the parse tree of one
//! buffer: feed it the buffer's [`ByteEdit`]s and it re-parses incrementally;
//! ask it for [`Span`]s over a byte range and it returns non-overlapping,
//! innermost-wins highlight names such as `keyword` or `function.method`,
//! which themes resolve with dotted fallback.

use ember_text::ByteEdit;
use ropey::Rope;
use std::collections::HashMap;
use std::ops::{ControlFlow, Range};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tree_sitter::{
    InputEdit, Language, Node, ParseOptions, Parser, Point, Query, QueryCursor, StreamingIterator, Tree,
};

/// Files larger than this are shown without highlighting.
pub const MAX_FILE_BYTES: usize = 4 << 20;
/// Highlighting more than this many bytes at once (e.g. a giant minified
/// line on screen) is skipped rather than stalling a frame.
pub const MAX_HIGHLIGHT_BYTES: usize = 1 << 20;
/// A parse that takes longer than this is abandoned (no highlighting).
pub const PARSE_BUDGET: Duration = Duration::from_millis(500);

pub struct Grammar {
    pub id: &'static str,
    language: Language,
    query: Query,
}

impl Grammar {
    fn new(id: &'static str, language: Language, sources: &[&str]) -> Result<Self, String> {
        let source = sources.join("\n");
        let query = Query::new(&language, &source).map_err(|e| format!("{id}: highlight query: {e}"))?;
        Ok(Self { id, language, query })
    }
}

/// Builds the grammar for an `ember-core` language id.
fn build(id: &str) -> Option<Result<Grammar, String>> {
    use tree_sitter_javascript as js;
    let g = |id: &'static str, lang: Language, q: &[&str]| Some(Grammar::new(id, lang, q));
    match id {
        "rust" => g("rust", tree_sitter_rust::LANGUAGE.into(), &[tree_sitter_rust::HIGHLIGHTS_QUERY]),
        "python" => g("python", tree_sitter_python::LANGUAGE.into(), &[tree_sitter_python::HIGHLIGHTS_QUERY]),
        "javascript" | "javascriptreact" => {
            g("javascript", js::LANGUAGE.into(), &[js::HIGHLIGHT_QUERY, js::JSX_HIGHLIGHT_QUERY])
        }
        "typescript" => g(
            "typescript",
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            &[js::HIGHLIGHT_QUERY, tree_sitter_typescript::HIGHLIGHTS_QUERY],
        ),
        "typescriptreact" => g(
            "typescriptreact",
            tree_sitter_typescript::LANGUAGE_TSX.into(),
            &[js::HIGHLIGHT_QUERY, js::JSX_HIGHLIGHT_QUERY, tree_sitter_typescript::HIGHLIGHTS_QUERY],
        ),
        "json" | "jsonc" => g("json", tree_sitter_json::LANGUAGE.into(), &[tree_sitter_json::HIGHLIGHTS_QUERY]),
        "toml" => g("toml", tree_sitter_toml_ng::LANGUAGE.into(), &[tree_sitter_toml_ng::HIGHLIGHTS_QUERY]),
        "c" => g("c", tree_sitter_c::LANGUAGE.into(), &[tree_sitter_c::HIGHLIGHT_QUERY]),
        "cpp" => g(
            "cpp",
            tree_sitter_cpp::LANGUAGE.into(),
            &[tree_sitter_c::HIGHLIGHT_QUERY, tree_sitter_cpp::HIGHLIGHT_QUERY],
        ),
        "go" => g("go", tree_sitter_go::LANGUAGE.into(), &[tree_sitter_go::HIGHLIGHTS_QUERY]),
        "shellscript" => g("bash", tree_sitter_bash::LANGUAGE.into(), &[tree_sitter_bash::HIGHLIGHT_QUERY]),
        "html" | "ejs" => g("html", tree_sitter_html::LANGUAGE.into(), &[tree_sitter_html::HIGHLIGHTS_QUERY]),
        "css" => g("css", tree_sitter_css::LANGUAGE.into(), &[tree_sitter_css::HIGHLIGHTS_QUERY]),
        "yaml" => g("yaml", tree_sitter_yaml::LANGUAGE.into(), &[tree_sitter_yaml::HIGHLIGHTS_QUERY]),
        "java" => g("java", tree_sitter_java::LANGUAGE.into(), &[tree_sitter_java::HIGHLIGHTS_QUERY]),
        "csharp" => g("csharp", tree_sitter_c_sharp::LANGUAGE.into(), &[tree_sitter_c_sharp::HIGHLIGHTS_QUERY]),
        // Block structure only (headings, code blocks, lists, quotes); inline
        // emphasis would need the second, injected grammar.
        "markdown" => g("markdown", tree_sitter_md::LANGUAGE.into(), &[tree_sitter_md::HIGHLIGHT_QUERY_BLOCK]),
        "php" => g("php", tree_sitter_php::LANGUAGE_PHP.into(), &[tree_sitter_php::HIGHLIGHTS_QUERY]),
        "lua" => g("lua", tree_sitter_lua::LANGUAGE.into(), &[tree_sitter_lua::HIGHLIGHTS_QUERY]),
        "ruby" => g("ruby", tree_sitter_ruby::LANGUAGE.into(), &[tree_sitter_ruby::HIGHLIGHTS_QUERY]),
        "sql" => g("sql", tree_sitter_sequel::LANGUAGE.into(), &[tree_sitter_sequel::HIGHLIGHTS_QUERY]),
        "xml" => g("xml", tree_sitter_xml::LANGUAGE_XML.into(), &[tree_sitter_xml::XML_HIGHLIGHT_QUERY]),
        "swift" => g("swift", tree_sitter_swift::LANGUAGE.into(), &[tree_sitter_swift::HIGHLIGHTS_QUERY]),
        _ => None,
    }
}

/// Language ids that have a grammar.
pub const SUPPORTED: &[&str] = &[
    "rust",
    "python",
    "javascript",
    "javascriptreact",
    "typescript",
    "typescriptreact",
    "json",
    "jsonc",
    "toml",
    "c",
    "cpp",
    "go",
    "shellscript",
    "html",
    "css",
    "yaml",
    "java",
    "csharp",
    "markdown",
    "php",
    "lua",
    "ruby",
    "sql",
    "xml",
    "swift",
];

/// The grammar for a language id, compiled on first use and kept for the
/// life of the process. `None` if the language has no grammar (or its query
/// failed to compile, which is reported once on stderr).
pub fn grammar(language_id: &str) -> Option<&'static Grammar> {
    static REGISTRY: OnceLock<Mutex<HashMap<String, Option<&'static Grammar>>>> = OnceLock::new();
    let mut map = REGISTRY.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    if let Some(g) = map.get(language_id) {
        return *g;
    }
    let built = match build(language_id) {
        Some(Ok(g)) => Some(&*Box::leak(Box::new(g))),
        Some(Err(e)) => {
            eprintln!("ember-syntax: {e}");
            None
        }
        None => None,
    };
    map.insert(language_id.to_string(), built);
    built
}

/// A highlighted byte range and the capture name that applies to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub range: Range<usize>,
    pub name: &'static str,
}

/// The parse tree of one buffer.
pub struct Syntax {
    grammar: &'static Grammar,
    parser: Parser,
    tree: Option<Tree>,
}

fn point((row, column): (usize, usize)) -> Point {
    Point { row, column }
}

impl Syntax {
    pub fn new(grammar: &'static Grammar) -> Self {
        let mut parser = Parser::new();
        parser.set_language(&grammar.language).expect("grammar ABI is supported by this tree-sitter version");
        Self { grammar, parser, tree: None }
    }

    pub fn grammar(&self) -> &'static Grammar {
        self.grammar
    }

    pub fn has_tree(&self) -> bool {
        self.tree.is_some()
    }

    /// Tells the old tree about edits made to the text since the last parse.
    pub fn edit(&mut self, edits: &[ByteEdit]) {
        let Some(tree) = &mut self.tree else { return };
        for e in edits {
            tree.edit(&InputEdit {
                start_byte: e.start_byte,
                old_end_byte: e.old_end_byte,
                new_end_byte: e.new_end_byte,
                start_position: point(e.start_point),
                old_end_position: point(e.old_end_point),
                new_end_position: point(e.new_end_point),
            });
        }
    }

    /// Re-parses `rope`, reusing the (edited) previous tree. Returns false if
    /// the file is too large or the parse ran over [`PARSE_BUDGET`].
    pub fn reparse(&mut self, rope: &Rope) -> bool {
        if rope.len_bytes() > MAX_FILE_BYTES {
            self.tree = None;
            return false;
        }
        let started = Instant::now();
        let mut over_budget = |_: &tree_sitter::ParseState| {
            if started.elapsed() > PARSE_BUDGET { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
        };
        let mut read = |byte: usize, _: Point| -> &[u8] {
            if byte >= rope.len_bytes() {
                return &[];
            }
            let (chunk, chunk_start, _, _) = rope.chunk_at_byte(byte);
            &chunk.as_bytes()[byte - chunk_start..]
        };
        let options = ParseOptions::new().progress_callback(&mut over_budget);
        self.tree = self.parser.parse_with_options(&mut read, self.tree.as_ref(), Some(options));
        self.tree.is_some()
    }

    /// Bracket tokens (`()[]{}`) starting in `bytes`, with their nesting depth
    /// (0 outermost), from the parse tree, so brackets in strings and comments
    /// are not included. A bracket's depth is the number of enclosing nodes,
    /// above the node that owns the pair, that themselves open with a bracket.
    pub fn brackets(&self, bytes: Range<usize>) -> Vec<(usize, usize)> {
        let Some(tree) = &self.tree else { return Vec::new() };
        if bytes.is_empty() || bytes.len() > MAX_HIGHLIGHT_BYTES {
            return Vec::new();
        }
        let is_bracket = |kind: &str| matches!(kind, "(" | ")" | "[" | "]" | "{" | "}");
        let opens = |node: Node| node.child(0).is_some_and(|c| matches!(c.kind(), "(" | "[" | "{") && !c.is_named());
        let mut out = Vec::new();
        let mut cursor = tree.walk();
        // Depth-first over the nodes overlapping `bytes`.
        let mut stack = vec![tree.root_node()];
        while let Some(node) = stack.pop() {
            if node.end_byte() < bytes.start || node.start_byte() > bytes.end {
                continue;
            }
            if node.child_count() == 0 {
                if !node.is_named() && is_bracket(node.kind()) && bytes.contains(&node.start_byte()) {
                    let mut depth = 0;
                    let mut up = node.parent().and_then(|p| p.parent());
                    while let Some(a) = up {
                        if opens(a) {
                            depth += 1;
                        }
                        up = a.parent();
                    }
                    out.push((node.start_byte(), depth));
                }
                continue;
            }
            let children: Vec<Node> = node.children(&mut cursor).collect();
            stack.extend(children.into_iter().rev());
        }
        out.sort_unstable();
        out
    }

    /// Highlight spans covering `bytes`, sorted and non-overlapping. Nested
    /// captures win over enclosing ones; for identical ranges the earlier
    /// query pattern wins (tree-sitter's convention).
    pub fn highlights(&self, rope: &Rope, bytes: Range<usize>) -> Vec<Span> {
        let Some(tree) = &self.tree else { return Vec::new() };
        let bytes = bytes.start.min(rope.len_bytes())..bytes.end.min(rope.len_bytes());
        if bytes.is_empty() || bytes.len() > MAX_HIGHLIGHT_BYTES {
            return Vec::new();
        }
        let query = &self.grammar.query;
        let names = query.capture_names();
        const NONE: u32 = u32::MAX;
        let mut paint = vec![NONE; bytes.len()];
        let mut cursor = QueryCursor::new();
        cursor.set_byte_range(bytes.clone());
        let text = |node: Node| {
            let r = node.byte_range();
            let r = r.start.min(rope.len_bytes())..r.end.min(rope.len_bytes());
            rope.byte_slice(r).chunks().map(str::as_bytes)
        };
        let mut captures = cursor.captures(query, tree.root_node(), text);
        let mut last_range: Option<Range<usize>> = None;
        while let Some((m, ix)) = captures.next() {
            let cap = m.captures()[*ix];
            let r = cap.node.byte_range();
            if last_range.as_ref() == Some(&r) {
                continue; // same node already highlighted by an earlier pattern
            }
            last_range = Some(r.clone());
            let start = r.start.max(bytes.start) - bytes.start;
            let end = r.end.min(bytes.end).saturating_sub(bytes.start);
            if start < end {
                paint[start..end].fill(cap.index);
            }
        }
        let mut spans = Vec::new();
        let mut i = 0;
        while i < paint.len() {
            let id = paint[i];
            let mut j = i + 1;
            while j < paint.len() && paint[j] == id {
                j += 1;
            }
            if id != NONE {
                spans.push(Span { range: bytes.start + i..bytes.start + j, name: names[id as usize] });
            }
            i = j;
        }
        spans
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ember_text::{Edit, EditorState, Transaction};

    /// (bracket, depth) for each bracket token in `text`.
    fn brackets_of(lang: &str, text: &str) -> Vec<(char, usize)> {
        let mut s = Syntax::new(grammar(lang).unwrap());
        let rope = Rope::from_str(text);
        assert!(s.reparse(&rope));
        s.brackets(0..rope.len_bytes()).into_iter().map(|(b, d)| (text[b..].chars().next().unwrap(), d)).collect()
    }

    #[test]
    fn brackets_by_depth_skip_strings_and_comments() {
        let text = "fn main() {\n    let s = \"([\"; // ) not code\n    f(x[1], {2});\n}\n";
        let got = brackets_of("rust", text);
        assert_eq!(
            got,
            [('(', 0), (')', 0), ('{', 0), ('(', 1), ('[', 2), (']', 2), ('{', 2), ('}', 2), (')', 1), ('}', 0),]
        );
        // Each opening bracket has a closing one at the same depth.
        let js = brackets_of("javascript", "const a = [1, (2 + 3), { b: [4] }];\n");
        assert_eq!(js.iter().filter(|(c, _)| "([{".contains(*c)).count(), js.len() / 2);
        assert_eq!(js.first(), Some(&('[', 0)));
        assert!(js.contains(&('[', 2)), "{js:?}");
    }

    fn spans_of(lang: &str, text: &str) -> Vec<(String, &'static str)> {
        let mut s = Syntax::new(grammar(lang).unwrap());
        let rope = Rope::from_str(text);
        assert!(s.reparse(&rope));
        s.highlights(&rope, 0..rope.len_bytes())
            .into_iter()
            .map(|sp| (rope.byte_slice(sp.range).to_string(), sp.name))
            .collect()
    }

    fn name_of<'a>(spans: &'a [(String, &'static str)], text: &str) -> Option<&'a str> {
        spans.iter().find(|(t, _)| t == text).map(|(_, n)| *n)
    }

    #[test]
    fn every_supported_grammar_compiles_and_parses() {
        for id in SUPPORTED {
            let g = grammar(id).unwrap_or_else(|| panic!("no grammar for {id}"));
            let mut s = Syntax::new(g);
            assert!(s.reparse(&Rope::from_str("x")), "{id} parses");
        }
        assert!(grammar("plaintext").is_none());
    }

    #[test]
    fn rust_highlights_keywords_functions_strings_comments() {
        let spans = spans_of("rust", "// hi\nfn main() { let s = \"ember\"; }");
        assert_eq!(name_of(&spans, "fn"), Some("keyword"));
        assert_eq!(name_of(&spans, "main").map(|n| n.split('.').next().unwrap()), Some("function"));
        assert_eq!(name_of(&spans, "\"ember\""), Some("string"));
        let comment = spans.iter().find(|(t, _)| t.starts_with("// hi")).map(|(_, n)| *n);
        assert!(comment.is_some_and(|n| n.starts_with("comment")), "{spans:?}");
    }

    #[test]
    fn new_grammars_highlight_their_keywords() {
        let first = |spans: &[(String, &'static str)], text: &str| {
            name_of(spans, text).map(|n| n.split('.').next().unwrap().to_string())
        };
        let php = spans_of("php", "<?php function greet($name) { return \"hi\"; }");
        assert_eq!(first(&php, "function").as_deref(), Some("keyword"), "{php:?}");
        let lua = spans_of("lua", "local function f() return 1 end");
        assert_eq!(first(&lua, "local").as_deref(), Some("keyword"), "{lua:?}");
        let ruby = spans_of("ruby", "def greet\n  puts 'hi'\nend");
        assert_eq!(first(&ruby, "def").as_deref(), Some("keyword"), "{ruby:?}");
        let sql = spans_of("sql", "SELECT id FROM users WHERE id = 1;");
        assert!(first(&sql, "SELECT").is_some_and(|n| n == "keyword"), "{sql:?}");
        let swift = spans_of("swift", "func greet() -> String { return \"hi\" }");
        assert_eq!(first(&swift, "func").as_deref(), Some("keyword"), "{swift:?}");
        let md = spans_of("markdown", "# Title\n\n```rust\nlet x = 1;\n```\n");
        assert!(md.iter().any(|(_, n)| n.starts_with("text.title")), "{md:?}");
        let xml = spans_of("xml", "<a href=\"x\">t</a>");
        assert!(xml.iter().any(|(_, n)| n.starts_with("tag")), "{xml:?}");
    }

    #[test]
    fn typescript_uses_javascript_and_typescript_queries() {
        let spans = spans_of("typescript", "interface A { x: number }\nconst f = () => 1;");
        assert_eq!(name_of(&spans, "interface"), Some("keyword"));
        assert_eq!(name_of(&spans, "const"), Some("keyword"));
        assert!(name_of(&spans, "number").is_some_and(|n| n.starts_with("type")), "{spans:?}");
    }

    #[test]
    fn spans_are_sorted_disjoint_and_on_char_boundaries() {
        let text = "fn é() { \"🔥\" }";
        let mut s = Syntax::new(grammar("rust").unwrap());
        let rope = Rope::from_str(text);
        s.reparse(&rope);
        let spans = s.highlights(&rope, 0..rope.len_bytes());
        assert!(!spans.is_empty());
        for w in spans.windows(2) {
            assert!(w[0].range.end <= w[1].range.start);
        }
        for sp in &spans {
            assert!(text.is_char_boundary(sp.range.start) && text.is_char_boundary(sp.range.end));
        }
    }

    #[test]
    fn incremental_reparse_matches_full_parse() {
        let mut state = EditorState::from_text("fn a() {}\nfn b() {}\n");
        state.buffer.set_track_edits(true);
        let mut syn = Syntax::new(grammar("rust").unwrap());
        syn.reparse(state.buffer.rope());
        state.buffer.take_edits();

        let tx = Transaction::new(vec![Edit::insert(10, "let x = \""), Edit::insert(19, "\";")]).unwrap();
        state.buffer.apply(&tx);
        syn.edit(&state.buffer.take_edits());
        syn.reparse(state.buffer.rope());
        let rope = state.buffer.rope().clone();
        let incremental = syn.highlights(&rope, 0..rope.len_bytes());

        let mut fresh = Syntax::new(grammar("rust").unwrap());
        fresh.reparse(&rope);
        assert_eq!(incremental, fresh.highlights(&rope, 0..rope.len_bytes()));
    }

    #[test]
    fn empty_ranges_give_no_spans() {
        let mut s = Syntax::new(grammar("json").unwrap());
        let rope = Rope::from_str("{}");
        s.reparse(&rope);
        assert!(s.highlights(&rope, 0..0).is_empty());
    }
}
