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

/// Injected languages (code in a Markdown fence, `<script>` in HTML) are
/// skipped in files larger than this.
pub const MAX_INJECTION_BYTES: usize = 1 << 20;
/// How deep injections nest (Markdown → inline Markdown → HTML).
const MAX_INJECTION_DEPTH: usize = 3;

pub struct Grammar {
    pub id: &'static str,
    language: Language,
    query: Query,
    /// Where other languages are embedded: `@injection.content`, with the
    /// language from `@injection.language` or `(#set! injection.language …)`.
    injections: Option<Query>,
}

impl Grammar {
    fn new(id: &'static str, language: Language, sources: &[&str]) -> Result<Self, String> {
        let source = sources.join("\n");
        let query = Query::new(&language, &source).map_err(|e| format!("{id}: highlight query: {e}"))?;
        Ok(Self { id, language, query, injections: None })
    }

    fn with_injections(mut self, sources: &[&str]) -> Result<Self, String> {
        let source = sources.join("\n");
        let query = Query::new(&self.language, &source).map_err(|e| format!("{}: injection query: {e}", self.id))?;
        self.injections = Some(query);
        Ok(self)
    }
}

/// PHP files are HTML outside `<?php … ?>` (the crate's query only covers heredocs).
const PHP_HTML_INJECTION: &str = r#"((text) @injection.content (#set! injection.language "html"))"#;

/// Builds the grammar for an `ember-core` language id (or `markdown_inline`,
/// used inside Markdown).
fn build(id: &str) -> Option<Result<Grammar, String>> {
    use tree_sitter_javascript as js;
    let g = |id: &'static str, lang: Language, q: &[&str]| Some(Grammar::new(id, lang, q));
    let gi = |id: &'static str, lang: Language, q: &[&str], inj: &[&str]| {
        Some(Grammar::new(id, lang, q).and_then(|g| g.with_injections(inj)))
    };
    match id {
        "rust" => g("rust", tree_sitter_rust::LANGUAGE.into(), &[tree_sitter_rust::HIGHLIGHTS_QUERY]),
        "python" => g("python", tree_sitter_python::LANGUAGE.into(), &[tree_sitter_python::HIGHLIGHTS_QUERY]),
        "javascript" | "javascriptreact" => gi(
            "javascript",
            js::LANGUAGE.into(),
            &[js::HIGHLIGHT_QUERY, js::JSX_HIGHLIGHT_QUERY],
            &[js::INJECTIONS_QUERY],
        ),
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
        "html" | "ejs" => gi(
            "html",
            tree_sitter_html::LANGUAGE.into(),
            &[tree_sitter_html::HIGHLIGHTS_QUERY],
            &[tree_sitter_html::INJECTIONS_QUERY],
        ),
        "css" => g("css", tree_sitter_css::LANGUAGE.into(), &[tree_sitter_css::HIGHLIGHTS_QUERY]),
        "yaml" => g("yaml", tree_sitter_yaml::LANGUAGE.into(), &[tree_sitter_yaml::HIGHLIGHTS_QUERY]),
        "java" => g("java", tree_sitter_java::LANGUAGE.into(), &[tree_sitter_java::HIGHLIGHTS_QUERY]),
        "csharp" => g("csharp", tree_sitter_c_sharp::LANGUAGE.into(), &[tree_sitter_c_sharp::HIGHLIGHTS_QUERY]),
        // Block structure (headings, code blocks, lists, quotes); emphasis,
        // links and code spans come from the injected inline grammar.
        "markdown" => gi(
            "markdown",
            tree_sitter_md::LANGUAGE.into(),
            &[tree_sitter_md::HIGHLIGHT_QUERY_BLOCK],
            &[tree_sitter_md::INJECTION_QUERY_BLOCK],
        ),
        "markdown_inline" => gi(
            "markdown_inline",
            tree_sitter_md::INLINE_LANGUAGE.into(),
            &[tree_sitter_md::HIGHLIGHT_QUERY_INLINE],
            &[tree_sitter_md::INJECTION_QUERY_INLINE],
        ),
        "php" => gi(
            "php",
            tree_sitter_php::LANGUAGE_PHP.into(),
            &[tree_sitter_php::HIGHLIGHTS_QUERY],
            &[PHP_HTML_INJECTION, tree_sitter_php::INJECTIONS_QUERY],
        ),
        "lua" => g("lua", tree_sitter_lua::LANGUAGE.into(), &[tree_sitter_lua::HIGHLIGHTS_QUERY]),
        "ruby" => g("ruby", tree_sitter_ruby::LANGUAGE.into(), &[tree_sitter_ruby::HIGHLIGHTS_QUERY]),
        "sql" => g("sql", tree_sitter_sequel::LANGUAGE.into(), &[tree_sitter_sequel::HIGHLIGHTS_QUERY]),
        "xml" => g("xml", tree_sitter_xml::LANGUAGE_XML.into(), &[tree_sitter_xml::XML_HIGHLIGHT_QUERY]),
        "swift" => g("swift", tree_sitter_swift::LANGUAGE.into(), &[tree_sitter_swift::HIGHLIGHTS_QUERY]),
        "kotlin" => {
            g("kotlin", tree_sitter_kotlin_ng::LANGUAGE.into(), &[include_str!("../queries/kotlin-highlights.scm")])
        }
        "powershell" => {
            g("powershell", tree_sitter_powershell::LANGUAGE.into(), &[tree_sitter_powershell::HIGHLIGHTS_QUERY])
        }
        "dockerfile" => gi(
            "dockerfile",
            tree_sitter_containerfile::LANGUAGE.into(),
            &[tree_sitter_containerfile::HIGHLIGHTS_QUERY],
            &[tree_sitter_containerfile::INJECTIONS_QUERY],
        ),
        _ => None,
    }
}

/// The grammar id for a language named in an injection: a code fence's info
/// string, a `<script>`/`<style>` element, a tagged template (`css\`…\``).
pub fn injected_language(name: &str) -> Option<&'static str> {
    let name = name.trim().to_ascii_lowercase();
    // "rust,ignore", "js {.line-numbers}", "python title=x"
    let name = name.split(|c: char| c.is_whitespace() || c == ',' || c == '{').next().unwrap_or_default();
    Some(match name {
        "rust" | "rs" => "rust",
        "python" | "py" | "python3" => "python",
        "javascript" | "js" | "mjs" | "cjs" | "node" => "javascript",
        "jsx" => "javascriptreact",
        "typescript" | "ts" | "mts" | "cts" => "typescript",
        "tsx" => "typescriptreact",
        "json" => "json",
        "jsonc" | "json5" => "jsonc",
        "toml" => "toml",
        "c" | "h" => "c",
        "cpp" | "c++" | "cc" | "cxx" | "hpp" => "cpp",
        "go" | "golang" => "go",
        "bash" | "sh" | "shell" | "zsh" | "shellscript" => "shellscript",
        "html" | "htm" | "xhtml" | "ejs" => "html",
        "css" => "css",
        "yaml" | "yml" => "yaml",
        "java" => "java",
        "csharp" | "cs" | "c#" => "csharp",
        "markdown" | "md" => "markdown",
        "markdown_inline" => "markdown_inline",
        "php" => "php",
        "lua" => "lua",
        "ruby" | "rb" => "ruby",
        "sql" | "mysql" | "postgresql" | "postgres" | "sqlite" => "sql",
        "xml" | "svg" => "xml",
        "swift" => "swift",
        "kotlin" | "kt" | "kts" => "kotlin",
        "powershell" | "ps1" | "pwsh" => "powershell",
        "dockerfile" | "docker" | "containerfile" => "dockerfile",
        _ => return None,
    })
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
    "kotlin",
    "powershell",
    "dockerfile",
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

/// The parse tree of one buffer, and of the languages embedded in it.
pub struct Syntax {
    grammar: &'static Grammar,
    parser: Parser,
    tree: Option<Tree>,
    /// Embedded languages, outermost first (all `<script>` blocks of a page
    /// are one JavaScript layer).
    layers: Vec<Layer>,
    /// How long a parse may take (always [`PARSE_BUDGET`] outside tests).
    budget: Duration,
    /// The size of the text when a full parse last ran over the budget. Until
    /// the text shrinks to half that, parsing isn't tried again: retrying on
    /// every keystroke would stall typing by up to the budget each time.
    gave_up_at: Option<usize>,
}

/// One embedded language: a tree over the byte ranges it covers.
struct Layer {
    grammar: &'static Grammar,
    tree: Tree,
    ranges: Vec<tree_sitter::Range>,
}

impl Layer {
    /// Code (a fenced block, a script) replaces the host's colours inside its
    /// ranges; inline Markdown only adds to them, so headings keep theirs.
    fn replaces_host(&self) -> bool {
        self.grammar.id != "markdown_inline"
    }
}

fn point((row, column): (usize, usize)) -> Point {
    Point { row, column }
}

/// The text of `node`, for query predicates (`#eq?`, `#any-of?`).
fn node_chunks<'a>(rope: &'a Rope, node: Node) -> impl Iterator<Item = &'a [u8]> + use<'a> {
    let r = node.byte_range();
    let r = r.start.min(rope.len_bytes())..r.end.min(rope.len_bytes());
    rope.byte_slice(r).chunks().map(str::as_bytes)
}

/// Parses `rope` with `parser`, giving up after `budget`.
fn parse(parser: &mut Parser, rope: &Rope, old: Option<&Tree>, budget: Duration) -> Option<Tree> {
    let started = Instant::now();
    let mut over_budget = |_: &tree_sitter::ParseState| {
        if started.elapsed() > budget { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
    };
    let mut read = |byte: usize, _: Point| -> &[u8] {
        if byte >= rope.len_bytes() {
            return &[];
        }
        let (chunk, chunk_start, _, _) = rope.chunk_at_byte(byte);
        &chunk.as_bytes()[byte - chunk_start..]
    };
    let options = ParseOptions::new().progress_callback(&mut over_budget);
    parser.parse_with_options(&mut read, old, Some(options))
}

/// The languages `tree` (of `host`) embeds, parsed, then the ones they embed.
/// `old` holds the previous layers (edited), reused for incremental parsing.
fn injected_layers(rope: &Rope, host: &'static Grammar, tree: &Tree, old: &mut Vec<Layer>, depth: usize) -> Vec<Layer> {
    let Some(query) = &host.injections else { return Vec::new() };
    let content = query.capture_index_for_name("injection.content");
    let language = query.capture_index_for_name("injection.language");
    let mut wanted: Vec<(&'static Grammar, Vec<tree_sitter::Range>)> = Vec::new();
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(query, tree.root_node(), |node: Node| node_chunks(rope, node));
    while let Some(m) = matches.next() {
        let named = m
            .captures()
            .iter()
            .find(|c| Some(c.index) == language)
            .map(|c| rope.byte_slice(c.node.byte_range()).to_string());
        let set = || {
            query
                .property_settings(m.pattern_index)
                .iter()
                .find(|p| &*p.key == "injection.language")
                .and_then(|p| p.value.as_deref().map(str::to_string))
        };
        let Some(g) = named.or_else(set).as_deref().and_then(injected_language).and_then(grammar) else {
            continue;
        };
        let ranges = match wanted.iter_mut().find(|(w, _)| w.id == g.id) {
            Some((_, r)) => r,
            None => {
                wanted.push((g, Vec::new()));
                &mut wanted.last_mut().expect("just pushed").1
            }
        };
        ranges.extend(m.captures().iter().filter(|c| Some(c.index) == content).map(|c| c.node.range()));
    }

    let mut layers = Vec::new();
    for (g, mut ranges) in wanted {
        // Sorted, non-empty and non-overlapping, as tree-sitter requires.
        ranges.sort_by_key(|r| (r.start_byte, std::cmp::Reverse(r.end_byte)));
        let mut kept: Vec<tree_sitter::Range> = Vec::with_capacity(ranges.len());
        for r in ranges {
            if r.start_byte < r.end_byte && kept.last().is_none_or(|k| r.start_byte >= k.end_byte) {
                kept.push(r);
            }
        }
        if kept.is_empty() {
            continue;
        }
        let mut parser = Parser::new();
        if parser.set_language(&g.language).is_err() || parser.set_included_ranges(&kept).is_err() {
            continue;
        }
        let previous = old.iter().position(|l| l.grammar.id == g.id).map(|i| old.swap_remove(i));
        let Some(tree) = parse(&mut parser, rope, previous.as_ref().map(|l| &l.tree), PARSE_BUDGET) else { continue };
        let nested =
            if depth + 1 < MAX_INJECTION_DEPTH { injected_layers(rope, g, &tree, old, depth + 1) } else { Vec::new() };
        layers.push(Layer { grammar: g, tree, ranges: kept });
        layers.extend(nested);
    }
    layers
}

/// Paints the captures of `query` over `tree` into `paint` (one slot per
/// byte of `bytes`); later captures win, so nested ones overwrite outer ones.
fn paint_captures(
    rope: &Rope,
    query: &'static Query,
    tree: &Tree,
    bytes: &Range<usize>,
    paint: &mut [Option<&'static str>],
) {
    let names = query.capture_names();
    let mut cursor = QueryCursor::new();
    cursor.set_byte_range(bytes.clone());
    let mut captures = cursor.captures(query, tree.root_node(), |node: Node| node_chunks(rope, node));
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
            paint[start..end].fill(Some(names[cap.index as usize]));
        }
    }
}

impl Syntax {
    pub fn new(grammar: &'static Grammar) -> Self {
        let mut parser = Parser::new();
        parser.set_language(&grammar.language).expect("grammar ABI is supported by this tree-sitter version");
        Self { grammar, parser, tree: None, layers: Vec::new(), budget: PARSE_BUDGET, gave_up_at: None }
    }

    pub fn grammar(&self) -> &'static Grammar {
        self.grammar
    }

    pub fn has_tree(&self) -> bool {
        self.tree.is_some()
    }

    /// The embedded languages found in the last parse (grammar ids, outermost first).
    pub fn injected_languages(&self) -> Vec<&'static str> {
        self.layers.iter().map(|l| l.grammar.id).collect()
    }

    /// Tells the old trees about edits made to the text since the last parse.
    pub fn edit(&mut self, edits: &[ByteEdit]) {
        let trees = self.tree.iter_mut().chain(self.layers.iter_mut().map(|l| &mut l.tree));
        for tree in trees {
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
    }

    /// Re-parses `rope`, reusing the (edited) previous trees, then the
    /// languages embedded in it. Returns false if the file is too large or the
    /// parse ran over [`PARSE_BUDGET`]. After a parse over the budget, larger
    /// texts aren't parsed again until the text shrinks to half that size.
    pub fn reparse(&mut self, rope: &Rope) -> bool {
        let len = rope.len_bytes();
        if len > MAX_FILE_BYTES || (self.tree.is_none() && self.gave_up_at.is_some_and(|at| len > at / 2)) {
            self.tree = None;
            self.layers.clear();
            return false;
        }
        self.tree = parse(&mut self.parser, rope, self.tree.as_ref(), self.budget);
        if self.tree.is_none() {
            self.gave_up_at = Some(len);
            self.layers.clear();
            return false;
        }
        self.gave_up_at = None;
        let mut old = std::mem::take(&mut self.layers);
        if let Some(tree) = &self.tree
            && rope.len_bytes() <= MAX_INJECTION_BYTES
        {
            self.layers = injected_layers(rope, self.grammar, tree, &mut old, 0);
        }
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
        let mut paint: Vec<Option<&'static str>> = vec![None; bytes.len()];
        paint_captures(rope, &self.grammar.query, tree, &bytes, &mut paint);
        for layer in &self.layers {
            if layer.replaces_host() {
                for r in &layer.ranges {
                    let (start, end) = (r.start_byte.max(bytes.start), r.end_byte.min(bytes.end));
                    if start < end {
                        paint[start - bytes.start..end - bytes.start].fill(None);
                    }
                }
            }
            paint_captures(rope, &layer.grammar.query, &layer.tree, &bytes, &mut paint);
        }
        let mut spans = Vec::new();
        let mut i = 0;
        while i < paint.len() {
            let name = paint[i];
            let mut j = i + 1;
            while j < paint.len() && paint[j] == name {
                j += 1;
            }
            if let Some(name) = name {
                spans.push(Span { range: bytes.start + i..bytes.start + j, name });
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
    fn a_parse_over_budget_is_not_retried_until_the_text_shrinks() {
        let big = "fn f() { let x = 1; }
"
        .repeat(2000);
        let mut s = Syntax::new(grammar("rust").unwrap());
        s.budget = Duration::ZERO;
        assert!(!s.reparse(&Rope::from_str(&big)), "over the budget");
        assert_eq!(s.gave_up_at, Some(big.len()));

        // With time to spare it still doesn't try again for the same (or slightly smaller) text,
        // so typing in a file that was too slow to parse isn't stalled on every keystroke.
        s.budget = PARSE_BUDGET;
        assert!(!s.reparse(&Rope::from_str(&big[..big.len() - 22])));
        assert!(!s.has_tree());

        // Once the text has shrunk to half, it is parsed again.
        assert!(s.reparse(&Rope::from_str(&big[..big.len() / 2])));
        assert_eq!(s.gave_up_at, None);
        assert!(s.reparse(&Rope::from_str(&big)), "and keeps parsing as it grows");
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
        assert!(grammar("markdown_inline").is_some(), "used inside Markdown");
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

    fn starts(spans: &[(String, &'static str)], text: &str) -> Option<String> {
        name_of(spans, text).map(|n| n.split('.').next().unwrap().to_string())
    }

    #[test]
    fn html_highlights_script_and_style_as_javascript_and_css() {
        let text = "<p>hi</p>
<script>let x = 1;</script>
<style>a { color: red; }</style>
";
        let mut s = Syntax::new(grammar("html").unwrap());
        assert!(s.reparse(&Rope::from_str(text)));
        assert_eq!(s.injected_languages(), ["javascript", "css"]);
        let spans = spans_of("html", text);
        assert_eq!(starts(&spans, "let").as_deref(), Some("keyword"), "{spans:?}");
        assert_eq!(starts(&spans, "color").as_deref(), Some("property"), "{spans:?}");
        assert_eq!(starts(&spans, "p").as_deref(), Some("tag"), "the page itself still");
    }

    #[test]
    fn markdown_highlights_fenced_code_and_inline_markup() {
        let text = "# Title

Some *em* and `code`.

```rust
fn main() {}
```

```unknown-lang
plain
```
";
        let spans = spans_of("markdown", text);
        assert_eq!(starts(&spans, "fn").as_deref(), Some("keyword"), "code in the fence: {spans:?}");
        assert!(name_of(&spans, "*em*").or(name_of(&spans, "em")).is_some_and(|n| n.contains("emphasis")), "{spans:?}");
        assert!(spans.iter().any(|(t, n)| t.contains("code") && n.contains("literal")), "{spans:?}");
        assert!(
            spans.iter().any(|(t, n)| t.contains("Title") && n.starts_with("text.title")),
            "heading kept: {spans:?}"
        );
        // A fence in a language without a grammar stays as the host shows it.
        assert!(!spans.iter().any(|(t, n)| t == "plain" && n.starts_with("keyword")));
    }

    #[test]
    fn php_highlights_the_html_around_it() {
        let text = "<div class=\"a\"><?php echo $name; ?></div>
";
        let spans = spans_of("php", text);
        assert_eq!(starts(&spans, "div").as_deref(), Some("tag"), "{spans:?}");
        assert_eq!(starts(&spans, "echo").as_deref(), Some("keyword"), "{spans:?}");
    }

    #[test]
    fn injected_layers_follow_edits() {
        let mut state = EditorState::from_text(
            "<script>let a = 1;</script>
",
        );
        state.buffer.set_track_edits(true);
        let mut syn = Syntax::new(grammar("html").unwrap());
        syn.reparse(state.buffer.rope());
        state.buffer.take_edits();
        // Type a new statement inside the script.
        let tx = Transaction::new(vec![Edit::insert(18, " const b = 2;")]).unwrap();
        state.buffer.apply(&tx);
        syn.edit(&state.buffer.take_edits());
        syn.reparse(state.buffer.rope());
        let rope = state.buffer.rope().clone();
        let mut fresh = Syntax::new(grammar("html").unwrap());
        fresh.reparse(&rope);
        let incremental = syn.highlights(&rope, 0..rope.len_bytes());
        assert_eq!(incremental, fresh.highlights(&rope, 0..rope.len_bytes()));
        assert!(incremental.iter().any(|sp| &rope.to_string()[sp.range.clone()] == "const" && sp.name == "keyword"));
    }

    #[test]
    fn kotlin_powershell_and_dockerfile_highlight_keywords() {
        let kt = spans_of(
            "kotlin",
            "fun main() { val ok = true
  if (ok) println(\"hi\") }",
        );
        assert_eq!(starts(&kt, "fun").as_deref(), Some("keyword"), "{kt:?}");
        assert_eq!(starts(&kt, "val").as_deref(), Some("keyword"), "{kt:?}");
        assert_eq!(starts(&kt, "true").as_deref(), Some("constant"), "{kt:?}");
        assert_eq!(starts(&kt, "\"hi\"").as_deref(), Some("string"), "{kt:?}");
        let ps = spans_of("powershell", "function Get-Thing { param($Name) if ($Name) { return 1 } }");
        assert_eq!(starts(&ps, "function").as_deref(), Some("keyword"), "{ps:?}");
        assert_eq!(starts(&ps, "param").as_deref(), Some("keyword"), "{ps:?}");
        let docker = spans_of(
            "dockerfile",
            "FROM rust:1.80 AS build
RUN cargo build --release
",
        );
        assert_eq!(starts(&docker, "FROM").as_deref(), Some("keyword"), "{docker:?}");
        assert_eq!(starts(&docker, "RUN").as_deref(), Some("keyword"), "{docker:?}");
    }

    #[test]
    fn injected_language_names() {
        assert_eq!(injected_language("rust,ignore"), Some("rust"));
        assert_eq!(injected_language(" JS {.numbered}"), Some("javascript"));
        assert_eq!(injected_language("c++"), Some("cpp"));
        assert_eq!(injected_language("pwsh"), Some("powershell"));
        assert_eq!(injected_language("mermaid"), None);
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
