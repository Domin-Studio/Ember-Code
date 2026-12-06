//! Project-wide search: runs a compiled [`Search`] over a list of files on
//! all cores, skipping binary, non-UTF-8 and very large files, and streams
//! per-file results. Cancellable at any time.

use ember_text::Search;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Files larger than this are skipped.
pub const MAX_FILE_BYTES: u64 = 4 << 20;
/// Stop after this many matches in total (the UI says the results are truncated).
pub const MAX_RESULTS: usize = 20_000;
/// Displayed line text is cut to this many chars around the first match.
pub const MAX_LINE_CHARS: usize = 240;

/// One line with at least one match.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineMatch {
    /// 0-based line number.
    pub line: usize,
    /// The line's text for display (no line ending; may be shortened).
    pub text: String,
    /// Char column where `text` starts within the real line (non-zero when shortened).
    pub text_offset: usize,
    /// Matches as char columns within the real line.
    pub columns: Vec<Range<usize>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileMatches {
    pub path: PathBuf,
    pub lines: Vec<LineMatch>,
}

impl FileMatches {
    pub fn match_count(&self) -> usize {
        self.lines.iter().map(|l| l.columns.len()).sum()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub files_searched: usize,
    pub files_with_matches: usize,
    pub matches: usize,
    /// True if [`MAX_RESULTS`] was reached.
    pub truncated: bool,
    pub cancelled: bool,
}

/// Searches `files` in parallel. `on_file` is called (from worker threads)
/// for each file with matches, in no particular order.
pub fn search_files(
    files: &[PathBuf],
    search: &Search,
    cancel: &AtomicBool,
    on_file: &(dyn Fn(FileMatches) + Sync),
) -> Summary {
    let next = AtomicUsize::new(0);
    let matches = AtomicUsize::new(0);
    let searched = AtomicUsize::new(0);
    let with_matches = AtomicUsize::new(0);
    let truncated = AtomicBool::new(false);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(16);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    if cancel.load(Ordering::Relaxed) || truncated.load(Ordering::Relaxed) {
                        return;
                    }
                    let ix = next.fetch_add(1, Ordering::Relaxed);
                    let Some(path) = files.get(ix) else { return };
                    let Some(text) = read_text(path) else { continue };
                    searched.fetch_add(1, Ordering::Relaxed);
                    let Some(result) = search_text(path, &text, search) else { continue };
                    let n = result.match_count();
                    let before = matches.fetch_add(n, Ordering::Relaxed);
                    if before + n >= MAX_RESULTS {
                        truncated.store(true, Ordering::Relaxed);
                    }
                    with_matches.fetch_add(1, Ordering::Relaxed);
                    on_file(result);
                }
            });
        }
    });
    Summary {
        files_searched: searched.into_inner(),
        files_with_matches: with_matches.into_inner(),
        matches: matches.into_inner().min(MAX_RESULTS),
        truncated: truncated.into_inner(),
        cancelled: cancel.load(Ordering::Relaxed),
    }
}

/// "Files to include / exclude": comma-separated globs in gitignore syntax
/// (`*.rs`, `src/`, `docs/**/*.md`, `!keep.rs`), relative to the folder.
pub struct PathFilter {
    root: PathBuf,
    include: Option<Gitignore>,
    exclude: Option<Gitignore>,
}

impl PathFilter {
    pub fn new(root: &Path, include: &str, exclude: &str) -> Result<Self, String> {
        Ok(Self { root: root.to_path_buf(), include: globs(root, include)?, exclude: globs(root, exclude)? })
    }

    pub fn is_empty(&self) -> bool {
        self.include.is_none() && self.exclude.is_none()
    }

    pub fn allows(&self, path: &Path) -> bool {
        if !path.starts_with(&self.root) {
            return true;
        }
        let hit = |g: &Gitignore| g.matched_path_or_any_parents(path, false).is_ignore();
        self.include.as_ref().is_none_or(hit) && !self.exclude.as_ref().is_some_and(hit)
    }
}

fn globs(root: &Path, patterns: &str) -> Result<Option<Gitignore>, String> {
    let list: Vec<&str> = patterns.split(',').map(str::trim).filter(|p| !p.is_empty()).collect();
    if list.is_empty() {
        return Ok(None);
    }
    let mut builder = GitignoreBuilder::new(root);
    for p in list {
        builder.add_line(None, p).map_err(|e| e.to_string())?;
    }
    builder.build().map(Some).map_err(|e| e.to_string())
}

#[derive(Debug, Default, PartialEq)]
pub struct ReplaceSummary {
    pub files_changed: usize,
    pub replacements: usize,
    /// Files that could not be written, with the reason.
    pub failed: Vec<(PathBuf, String)>,
}

/// Replaces every match in `files` on disk (each file written atomically).
/// Files that are too big, binary or not UTF-8 are left alone, as in search.
pub fn replace_in_files(files: &[PathBuf], search: &Search, replacement: &str) -> ReplaceSummary {
    let mut summary = ReplaceSummary::default();
    for path in files {
        let Some(text) = read_text(path) else { continue };
        let (new, n) = search.replace_text(&text, replacement);
        if n == 0 {
            continue;
        }
        match write_atomic(path, new.as_bytes()) {
            Ok(()) => {
                summary.files_changed += 1;
                summary.replacements += n;
            }
            Err(e) => summary.failed.push((path.clone(), e.to_string())),
        }
    }
    summary
}

/// Writes via a temporary file + rename so a crash mid-write can't truncate
/// the original. Falls back to a direct write if the rename isn't possible.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = dir.join(format!(".{name}.ember-tmp"));
    std::fs::write(&tmp, bytes)?;
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(_) => {
            let _ = std::fs::remove_file(&tmp);
            std::fs::write(path, bytes)
        }
    }
}

/// Reads a file as text, or `None` if it's too big, binary or not UTF-8.
fn read_text(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    if bytes[..bytes.len().min(8192)].contains(&0) {
        return None;
    }
    String::from_utf8(bytes).ok()
}

/// Matches in one file's text, grouped by line.
pub fn search_text(path: &Path, text: &str, search: &Search) -> Option<FileMatches> {
    let ranges = search.find_bytes(text);
    if ranges.is_empty() {
        return None;
    }
    let mut lines: Vec<LineMatch> = Vec::new();
    // Walk lines and matches together; matches are sorted.
    let mut line_start = 0;
    let mut m = ranges.iter().peekable();
    for (line_no, raw_line) in text.split_inclusive('\n').enumerate() {
        let line_end = line_start + raw_line.len();
        let content = raw_line.trim_end_matches(['\n', '\r']);
        let mut columns = Vec::new();
        while let Some(r) = m.peek() {
            if r.start >= line_end {
                break;
            }
            let r = m.next().expect("peeked");
            // A multi-line match is shown on its first line, clipped to it.
            let s = r.start - line_start;
            let e = (r.end - line_start).min(content.len()).max(s);
            let col = |b: usize| content[..b.min(content.len())].chars().count();
            columns.push(col(s)..col(e));
        }
        if !columns.is_empty() {
            let (shown, offset) = display_window(content, columns[0].start);
            lines.push(LineMatch { line: line_no, text: shown, text_offset: offset, columns });
        }
        line_start = line_end;
        if m.peek().is_none() {
            break;
        }
    }
    Some(FileMatches { path: path.to_path_buf(), lines })
}

/// Cuts very long lines (e.g. minified code) to a window around `first_col`.
fn display_window(line: &str, first_col: usize) -> (String, usize) {
    let total = line.chars().count();
    if total <= MAX_LINE_CHARS {
        return (line.to_string(), 0);
    }
    let start = first_col.saturating_sub(40).min(total.saturating_sub(MAX_LINE_CHARS));
    (line.chars().skip(start).take(MAX_LINE_CHARS).collect(), start)
}

#[cfg(test)]
// Match lists with a single range are exactly what these tests expect.
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::*;
    use ember_text::SearchQuery;
    use std::sync::Mutex;

    fn compile(pattern: &str) -> Search {
        SearchQuery { pattern: pattern.into(), ..Default::default() }.compile().unwrap().unwrap()
    }

    #[test]
    fn groups_matches_by_line_with_char_columns() {
        let text = "fire one\r\nno match\nfïre fire\n";
        let r = search_text(Path::new("a.txt"), text, &compile("fire")).unwrap();
        assert_eq!(r.lines.len(), 2);
        assert_eq!((r.lines[0].line, r.lines[0].text.as_str()), (0, "fire one"));
        assert_eq!(r.lines[0].columns, [0..4]);
        // 'fïre' is a different word; only the second one matches.
        assert_eq!(r.lines[1].line, 2);
        assert_eq!(r.lines[1].columns, [5..9]);
        assert_eq!(r.match_count(), 2);
    }

    #[test]
    fn long_lines_are_windowed_around_the_match() {
        let line = format!("{}needle{}", "x".repeat(1000), "y".repeat(1000));
        let r = search_text(Path::new("min.js"), &line, &compile("needle")).unwrap();
        let l = &r.lines[0];
        assert_eq!(l.columns, [1000..1006]);
        assert!(l.text.chars().count() <= MAX_LINE_CHARS);
        let local = l.columns[0].start - l.text_offset;
        assert_eq!(l.text.chars().skip(local).take(6).collect::<String>(), "needle");
    }

    #[test]
    fn searches_files_in_parallel_and_skips_binary() {
        let dir = tempfile::tempdir().unwrap();
        let mut files = Vec::new();
        for i in 0..50 {
            let p = dir.path().join(format!("f{i}.txt"));
            std::fs::write(&p, if i % 5 == 0 { "has ember here\n" } else { "nothing\n" }).unwrap();
            files.push(p);
        }
        let bin = dir.path().join("image.bin");
        std::fs::write(&bin, b"ember\0\x01\x02").unwrap();
        files.push(bin);
        files.push(dir.path().join("missing.txt"));

        let found = Mutex::new(Vec::new());
        let summary = search_files(&files, &compile("ember"), &AtomicBool::new(false), &|f| {
            found.lock().unwrap().push(f.path);
        });
        assert_eq!(summary.files_with_matches, 10);
        assert_eq!(summary.matches, 10);
        assert_eq!(summary.files_searched, 50, "binary and missing files are skipped");
        assert!(!summary.truncated && !summary.cancelled);
        assert_eq!(found.lock().unwrap().len(), 10);
    }

    #[test]
    fn cancel_stops_early() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.txt");
        std::fs::write(&p, "ember").unwrap();
        let summary = search_files(&[p], &compile("ember"), &AtomicBool::new(true), &|_| {});
        assert!(summary.cancelled);
        assert_eq!(summary.files_searched, 0);
    }

    #[test]
    fn include_and_exclude_globs() {
        let root = Path::new(if cfg!(windows) { "C:\\w" } else { "/w" });
        let f = |inc: &str, exc: &str| PathFilter::new(root, inc, exc).unwrap();
        let p = |rel: &str| root.join(rel);
        assert!(f("", "").is_empty());
        assert!(f("*.rs", "").allows(&p("src/main.rs")), "a name glob matches at any depth");
        assert!(!f("*.rs", "").allows(&p("README.md")));
        assert!(f("src/", "").allows(&p("src/deep/a.txt")), "a folder includes what's inside");
        assert!(!f("src/", "").allows(&p("docs/a.txt")));
        assert!(!f("", "target/, *.lock").allows(&p("target/debug/x")));
        assert!(!f("", "target/, *.lock").allows(&p("Cargo.lock")), "comma-separated");
        assert!(f("*.rs, *.toml", "tests/").allows(&p("Cargo.toml")));
        assert!(!f("*.rs, *.toml", "tests/").allows(&p("tests/a.rs")), "exclude wins");
        let err = PathFilter::new(root, "src/, {a", "").err().unwrap_or_default();
        assert!(err.contains("unclosed alternate group"), "invalid globs are reported: {err}");
    }

    #[test]
    fn replace_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.txt");
        let b = dir.path().join("b.txt");
        let bin = dir.path().join("c.bin");
        std::fs::write(&a, "foo bar foo\r\nfoo").unwrap();
        std::fs::write(&b, "nothing here").unwrap();
        std::fs::write(&bin, b"foo\0foo").unwrap();
        let search =
            ember_text::SearchQuery { pattern: "foo".into(), ..Default::default() }.compile().unwrap().unwrap();
        let s = replace_in_files(&[a.clone(), b.clone(), bin.clone()], &search, "baz");
        assert_eq!((s.files_changed, s.replacements, s.failed.len()), (1, 3, 0));
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "baz bar baz\r\nbaz", "line endings kept");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "nothing here");
        assert_eq!(std::fs::read(&bin).unwrap(), b"foo\0foo", "binary files are skipped");

        let re = ember_text::SearchQuery { pattern: r"(\w+) bar".into(), regex: true, ..Default::default() };
        let s = replace_in_files(std::slice::from_ref(&a), &re.compile().unwrap().unwrap(), "bar $1");
        assert_eq!(s.replacements, 1);
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "bar baz baz\r\nbaz", "capture groups");
    }
}
