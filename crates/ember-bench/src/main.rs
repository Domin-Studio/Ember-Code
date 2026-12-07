//! `ember-bench`: times Ember Code's editor core on large generated inputs and
//! prints a Markdown table. Nothing here talks to the network or reads your
//! files; inputs are generated in memory or in a temporary folder.
//!
//! ```text
//! cargo run --release -p ember-bench            # full sizes (100 MB text, 4 MB Rust, 5000 files)
//! cargo run --release -p ember-bench -- --quick # small sizes, a few seconds
//! cargo run --release -p ember-bench -- --files=100000  # a larger project
//! EMBER_BENCH_PROJECT_DIR=D:/bench-project cargo run …  # keep the generated project
//! ```
//!
//! What is measured is the work behind the UI (buffers, parsing, wrapping,
//! search), not drawing. Times depend on the machine; compare runs on the
//! same machine only.

use ember_text::{Buffer, EditorState, Selection, SelectionSet};
use std::time::{Duration, Instant};

mod inputs;

/// Input sizes for one run.
#[derive(Clone, Copy, Debug)]
pub struct Sizes {
    /// Plain text loaded into a buffer and edited.
    pub text_mb: usize,
    /// Rust source parsed and highlighted.
    pub rust_kb: usize,
    /// Also time a Rust file at the highlighting size limit (`ember_syntax::MAX_FILE_BYTES`).
    pub rust_at_limit: bool,
    /// One minified line.
    pub long_line_mb: usize,
    /// Files in the generated project, and lines per file.
    pub files: usize,
    pub file_lines: usize,
    /// Keystrokes timed per typing scenario.
    pub keystrokes: usize,
}

impl Sizes {
    pub const FULL: Sizes = Sizes {
        text_mb: 100,
        rust_kb: 1000,
        rust_at_limit: true,
        long_line_mb: 10,
        files: 5000,
        file_lines: 300,
        keystrokes: 2000,
    };
    pub const QUICK: Sizes = Sizes {
        text_mb: 4,
        rust_kb: 200,
        rust_at_limit: false,
        long_line_mb: 1,
        files: 200,
        file_lines: 100,
        keystrokes: 200,
    };
}

/// One measured scenario.
#[derive(Clone, Debug)]
pub struct Row {
    pub name: String,
    pub input: String,
    /// Single measurement, or the median of several.
    pub time: Duration,
    /// For repeated measurements: the 99th percentile.
    pub p99: Option<Duration>,
    pub note: String,
}

fn once<T>(f: impl FnOnce() -> T) -> (T, Duration) {
    let start = Instant::now();
    let out = f();
    (out, start.elapsed())
}

/// Median and 99th percentile of `samples` (sorted in place).
pub fn percentiles(samples: &mut [Duration]) -> (Duration, Duration) {
    assert!(!samples.is_empty());
    samples.sort();
    let at = |q: f64| samples[((samples.len() - 1) as f64 * q).round() as usize];
    (at(0.5), at(0.99))
}

fn mb(bytes: usize) -> String {
    if bytes >= 1 << 20 { format!("{:.1} MB", bytes as f64 / (1 << 20) as f64) } else { format!("{} KB", bytes >> 10) }
}

/// Runs every scenario. `progress` gets each row as it finishes.
pub fn run(sizes: Sizes, progress: &mut dyn FnMut(&Row)) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut push = |row: Row, rows: &mut Vec<Row>| {
        progress(&row);
        rows.push(row);
    };

    // Opening a large file: the bytes are already read; this is decoding into a rope.
    let text = inputs::plain_text(sizes.text_mb << 20);
    let lines = text.lines().count();
    let input = format!("{}, {lines} lines", mb(text.len()));
    let (buffer, t) = once(|| Buffer::from_text(&text));
    push(
        Row { name: "Load into buffer".into(), input: input.clone(), time: t, p99: None, note: String::new() },
        &mut rows,
    );

    // Typing in the middle of the large file (buffer + undo history).
    let mut editor = EditorState::new(buffer);
    let middle = editor.buffer.rope().len_chars() / 2;
    editor.set_selections(SelectionSet::new(vec![Selection::new(middle, middle)], 0));
    let mut samples: Vec<Duration> =
        (0..sizes.keystrokes).map(|i| once(|| editor.insert_text(if i % 40 == 39 { "\n" } else { "x" })).1).collect();
    let (p50, p99) = percentiles(&mut samples);
    push(
        Row {
            name: "Keystroke (text only)".into(),
            input: input.clone(),
            time: p50,
            p99: Some(p99),
            note: format!("{} keystrokes", sizes.keystrokes),
        },
        &mut rows,
    );

    let query = ember_text::SearchQuery { pattern: "lorem".into(), ..Default::default() };
    let search = query.compile().unwrap().unwrap();
    let (found, t) = once(|| search.find_all(&editor.buffer));
    push(
        Row {
            name: "Find in file".into(),
            input: input.clone(),
            time: t,
            p99: None,
            note: format!("{} matches (capped at {})", found.len(), ember_text::search::MAX_MATCHES),
        },
        &mut rows,
    );
    drop(editor);

    // Soft wrap is rebuilt when the editor's width changes; the editor doesn't
    // wrap files over 4M chars, so the largest it wraps is timed.
    let wrapped = prefix(&text, WRAP_LIMIT_CHARS);
    let buffer = Buffer::from_text(wrapped);
    let (wrap, t) = once(|| ember_text::WrapMap::new(&buffer, 100, 4));
    push(
        Row {
            name: "Soft wrap (100 columns)".into(),
            input: format!("{}, {} lines", mb(wrapped.len()), buffer.len_lines()),
            time: t,
            p99: None,
            note: format!("{} rows", wrap.rows()),
        },
        &mut rows,
    );
    drop((wrap, buffer, text));

    // A long minified line.
    let long = inputs::long_line(sizes.long_line_mb << 20);
    let (buffer, t) = once(|| Buffer::from_text(&long));
    push(
        Row { name: "Load one long line".into(), input: mb(long.len()), time: t, p99: None, note: String::new() },
        &mut rows,
    );
    drop(buffer);
    let wrapped = prefix(&long, WRAP_LIMIT_CHARS);
    let buffer = Buffer::from_text(wrapped);
    let (_, t) = once(|| ember_text::WrapMap::new(&buffer, 100, 4));
    push(
        Row {
            name: "Soft wrap one long line".into(),
            input: mb(wrapped.len()),
            time: t,
            p99: None,
            note: String::new(),
        },
        &mut rows,
    );
    drop((buffer, long));

    // Parsing and highlighting Rust: a large file, then one at the size limit.
    rust_rows(sizes.rust_kb << 10, sizes.keystrokes, &mut |r| push(r, &mut rows));
    if sizes.rust_at_limit {
        rust_rows(ember_syntax::MAX_FILE_BYTES, sizes.keystrokes, &mut |r| push(r, &mut rows));
    }

    // A generated project: list the files like Quick Open, then search them like Find in Files.
    // EMBER_BENCH_PROJECT_DIR keeps the project (e.g. to search it with ripgrep too).
    let temp = tempfile::tempdir().expect("temp dir");
    let dir = std::env::var_os("EMBER_BENCH_PROJECT_DIR").map_or_else(|| temp.path().to_path_buf(), Into::into);
    let bytes = inputs::project(&dir, sizes.files, sizes.file_lines);
    let input = format!("{} files, {}", sizes.files, mb(bytes));
    let root = ember_project::Root::new(&dir, &[]);
    let (files, t) = once(|| root.files(usize::MAX));
    push(
        Row {
            name: "List project files".into(),
            input: input.clone(),
            time: t,
            p99: None,
            note: format!("{} files", files.len()),
        },
        &mut rows,
    );
    let query = ember_text::SearchQuery { pattern: RARE_NEEDLE.into(), regex: true, ..Default::default() };
    let search = query.compile().unwrap().unwrap();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let (summary, t) = once(|| ember_search::search_files(&files, &search, &cancel, &|_| {}));
    push(
        Row {
            name: "Find in files (regex)".into(),
            input,
            time: t,
            p99: None,
            note: format!(
                "{} matches in {} of {} files searched",
                summary.matches, summary.files_with_matches, summary.files_searched
            ),
        },
        &mut rows,
    );
    rows
}

/// Matches about 1 in 1000 of the generated project's needles, so Find in
/// Files reads every file instead of stopping at its result limit.
const RARE_NEEDLE: &str = "needle_123[0-9]";

/// The editor doesn't soft-wrap files with more chars than this (see `editor.rs`).
const WRAP_LIMIT_CHARS: usize = 4 << 20;

/// The first `chars` chars of `text`.
fn prefix(text: &str, chars: usize) -> &str {
    text.char_indices().nth(chars).map_or(text, |(i, _)| &text[..i])
}

/// Parses about `bytes` of Rust, then types in its middle as the editor does:
/// edit, reparse incrementally, highlight the 60 lines around the cursor.
fn rust_rows(bytes: usize, keystrokes: usize, push: &mut dyn FnMut(Row)) {
    let grammar = ember_syntax::grammar("rust").expect("rust grammar");
    let rust = inputs::rust_source(bytes.min(ember_syntax::MAX_FILE_BYTES - 4096));
    let rust_lines = rust.lines().count();
    let input = format!("{}, {rust_lines} lines", mb(rust.len()));
    let mut buffer = Buffer::from_text(&rust);
    let mut syntax = ember_syntax::Syntax::new(grammar);
    let (parsed, t) = once(|| syntax.reparse(buffer.rope()));
    let gave_up = "over the parse budget: shown without highlighting";
    push(Row {
        name: "Parse Rust (full)".into(),
        input: input.clone(),
        time: t,
        p99: None,
        note: if parsed { String::new() } else { gave_up.into() },
    });

    buffer.set_track_edits(true);
    let mut editor = EditorState::new(buffer);
    let at = editor.buffer.rope().line_to_char(rust_lines / 2);
    editor.set_selections(SelectionSet::new(vec![Selection::new(at, at)], 0));
    let mut samples = Vec::with_capacity(keystrokes);
    for i in 0..keystrokes {
        let (_, t) = once(|| {
            editor.insert_text(if i % 30 == 29 { "\n" } else { "a" });
            syntax.edit(&editor.buffer.take_edits());
            syntax.reparse(editor.buffer.rope());
            let rope = editor.buffer.rope();
            let line = rope.char_to_line(editor.selections().primary().head);
            let first = line.saturating_sub(30);
            let last = (line + 30).min(rope.len_lines().saturating_sub(1));
            let bytes = rope.line_to_byte(first)..rope.line_to_byte(last + 1);
            syntax.highlights(rope, bytes)
        });
        samples.push(t);
    }
    let (p50, p99) = percentiles(&mut samples);
    let mut note = format!("{keystrokes} keystrokes");
    if !parsed {
        note.push_str("; not reparsed after the parse gave up");
    }
    push(Row { name: "Keystroke + reparse + highlight 60 lines".into(), input, time: p50, p99: Some(p99), note });
}

fn fmt(d: Duration) -> String {
    let us = d.as_secs_f64() * 1e6;
    if us < 1000.0 {
        format!("{us:.0} µs")
    } else if us < 1e6 {
        format!("{:.1} ms", us / 1000.0)
    } else {
        format!("{:.2} s", us / 1e6)
    }
}

/// The rows as a Markdown table.
pub fn table(rows: &[Row]) -> String {
    let mut out = String::from("| Scenario | Input | Time (median) | p99 | Note |\n|---|---|---|---|---|\n");
    for r in rows {
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} |\n",
            r.name,
            r.input,
            fmt(r.time),
            r.p99.map(fmt).unwrap_or_default(),
            r.note
        ));
    }
    out
}

fn main() {
    let quick = std::env::args().any(|a| a == "--quick");
    if cfg!(debug_assertions) {
        eprintln!("note: a debug build; use `cargo run --release -p ember-bench` for real numbers");
    }
    let mut sizes = if quick { Sizes::QUICK } else { Sizes::FULL };
    // `--files=100000`: a larger generated project.
    if let Some(n) = std::env::args().find_map(|a| a.strip_prefix("--files=").and_then(|n| n.parse().ok())) {
        sizes.files = n;
    }
    let rows = run(sizes, &mut |r| eprintln!("{}: {}", r.name, fmt(r.time)));
    println!(
        "{} {}, {} threads\n",
        std::env::consts::OS,
        std::env::consts::ARCH,
        std::thread::available_parallelism().map_or(0, |n| n.get())
    );
    print!("{}", table(&rows));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_pick_the_middle_and_the_tail() {
        let mut s: Vec<Duration> = (1..=100).rev().map(Duration::from_millis).collect();
        assert_eq!(percentiles(&mut s), (Duration::from_millis(51), Duration::from_millis(99)));
        assert_eq!(percentiles(&mut [Duration::from_millis(7)]), (Duration::from_millis(7), Duration::from_millis(7)));
    }

    #[test]
    fn every_scenario_runs_on_tiny_inputs() {
        let tiny = Sizes {
            text_mb: 1,
            rust_kb: 20,
            rust_at_limit: false,
            long_line_mb: 1,
            files: 20,
            file_lines: 20,
            keystrokes: 20,
        };
        let rows = run(tiny, &mut |_| {});
        assert_eq!(rows.len(), 10);
        let row = |name: &str| rows.iter().find(|r| r.name == name).unwrap();
        assert_eq!(row("List project files").note, "20 files");
        assert!(
            row("Find in files (regex)").note.ends_with("of 20 files searched"),
            "{}",
            row("Find in files (regex)").note
        );
        assert_eq!(row("Parse Rust (full)").note, "", "parsed within budget");
        assert_eq!(table(&rows).lines().count(), 12);
    }

    #[test]
    fn the_project_search_pattern_finds_its_rare_needles() {
        let dir = tempfile::tempdir().unwrap();
        inputs::project(dir.path(), 2000, 100);
        let files = ember_project::Root::new(dir.path(), &[]).files(usize::MAX);
        let query = ember_text::SearchQuery { pattern: RARE_NEEDLE.into(), regex: true, ..Default::default() };
        let search = query.compile().unwrap().unwrap();
        let found = std::sync::Mutex::new(Vec::new());
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let summary = ember_search::search_files(&files, &search, &cancel, &|m| found.lock().unwrap().push(m));
        assert_eq!(summary.files_searched, 2000);
        assert!((5..200).contains(&summary.matches), "rare but present: {}", summary.matches);
        assert!(!summary.truncated);
        for m in found.into_inner().unwrap() {
            assert!(m.lines.iter().all(|l| l.text.contains("needle_123")));
        }
    }
}
