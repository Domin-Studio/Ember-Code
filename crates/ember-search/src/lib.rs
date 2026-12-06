//! Project-wide search: runs a compiled [`Search`] over a list of files on
//! all cores, skipping binary, non-UTF-8 and very large files, and streams
//! per-file results. Cancellable at any time.

use ember_text::Search;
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
}
