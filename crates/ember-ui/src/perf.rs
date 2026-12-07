//! Opt-in performance trace for benchmarks.
//!
//! With `EMBER_TRACE=<file>` set, Ember Code appends one JSON object per line to
//! that file:
//!
//! - `{"event":"interactive","since_start_ms":…,"unix_ms":…}` once, when an
//!   editor showing a file from disk has painted for the first time. `unix_ms`
//!   lets a benchmark script that started the process measure from its own clock.
//! - `{"event":"key","ms":…}` for each typed character: the time from the key
//!   reaching Ember Code until the editor has painted the change. The frame is
//!   presented right after; the compositor and the display aren't included.
//! - `{"event":"typing","count":…,"median_ms":…,"p95_ms":…,"max_ms":…}` after
//!   self-typing (below) is done.
//!
//! With `EMBER_TRACE_TYPE=<n>` as well, Ember Code types `n` characters into
//! the opened file by itself once it is interactive, writes the summary and
//! quits **without saving**. That needs no keystrokes sent to the desktop.
//!
//! Without `EMBER_TRACE` nothing is measured or written.

use std::cell::RefCell;
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui::{App, FocusHandle, Keystroke, Window};

/// Pause between self-typed characters, so each one gets its own frame.
const TYPE_INTERVAL: Duration = Duration::from_millis(40);
/// Wait after the first paint before typing starts (fonts, highlighting, LSP start).
const TYPE_SETTLE: Duration = Duration::from_millis(1500);
/// Typed in a loop. Letters and spaces only: no auto-closing pairs, no new lines.
const TYPE_TEXT: &str = "the quick brown fox jumps over the lazy dog ";
/// Most characters one run may type.
pub(crate) const MAX_TYPE: usize = 10_000;

/// What the recorder wants written, as one JSON line.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Event {
    Interactive { since_start_ms: f64, unix_ms: u128 },
    Key { ms: f64 },
    Typing(Summary),
}

impl Event {
    pub(crate) fn to_json(&self) -> String {
        match self {
            Event::Interactive { since_start_ms, unix_ms } => {
                format!(r#"{{"event":"interactive","since_start_ms":{since_start_ms:.3},"unix_ms":{unix_ms}}}"#)
            }
            Event::Key { ms } => format!(r#"{{"event":"key","ms":{ms:.3}}}"#),
            Event::Typing(s) => format!(
                r#"{{"event":"typing","count":{},"median_ms":{:.3},"p95_ms":{:.3},"max_ms":{:.3}}}"#,
                s.count, s.median_ms, s.p95_ms, s.max_ms
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Summary {
    pub count: usize,
    pub median_ms: f64,
    pub p95_ms: f64,
    pub max_ms: f64,
}

/// Nearest-rank percentile summary; `None` without samples.
pub(crate) fn summarize(samples: &[f64]) -> Option<Summary> {
    if samples.is_empty() {
        return None;
    }
    let mut s = samples.to_vec();
    s.sort_by(f64::total_cmp);
    let rank = |p: f64| s[((p * s.len() as f64).ceil() as usize).clamp(1, s.len()) - 1];
    Some(Summary { count: s.len(), median_ms: rank(0.5), p95_ms: rank(0.95), max_ms: s[s.len() - 1] })
}

/// The measuring logic, without clocks, files or windows.
#[derive(Debug)]
pub(crate) struct Recorder {
    start: Instant,
    interactive: bool,
    pending_key: Option<Instant>,
    samples: Vec<f64>,
}

impl Recorder {
    pub(crate) fn new(start: Instant) -> Self {
        Self { start, interactive: false, pending_key: None, samples: Vec::new() }
    }

    /// A key arrived at `at`. A key already waiting for its paint keeps its
    /// earlier time (the self-typing driver marks the time before dispatching,
    /// the editor marks it again when the text arrives).
    pub(crate) fn key(&mut self, at: Instant) {
        self.pending_key.get_or_insert(at);
    }

    /// An editor painted at `at`; `shows_file` when it shows a file from disk.
    /// Returns what to write.
    pub(crate) fn painted(&mut self, at: Instant, shows_file: bool, now_unix_ms: u128) -> Vec<Event> {
        let mut out = Vec::new();
        if !self.interactive && shows_file {
            self.interactive = true;
            out.push(Event::Interactive { since_start_ms: ms(at - self.start), unix_ms: now_unix_ms });
        }
        if let Some(key) = self.pending_key.take() {
            let ms = ms(at.saturating_duration_since(key));
            self.samples.push(ms);
            out.push(Event::Key { ms });
        }
        out
    }

    pub(crate) fn is_interactive(&self) -> bool {
        self.interactive
    }

    pub(crate) fn summary(&self) -> Option<Summary> {
        summarize(&self.samples)
    }
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// Reads `EMBER_TRACE_TYPE`: how many characters to type by itself.
pub(crate) fn parse_type_count(value: Option<&str>) -> Option<usize> {
    value?.trim().parse::<usize>().ok().filter(|n| *n > 0).map(|n| n.min(MAX_TYPE))
}

struct Trace {
    recorder: Recorder,
    file: File,
    type_count: Option<usize>,
    typing_started: bool,
}

thread_local! {
    // The UI runs on one thread; every hook below is called from it.
    static TRACE: RefCell<Option<Trace>> = const { RefCell::new(None) };
}

/// Starts tracing if `EMBER_TRACE` is set. Call first thing in `run`.
pub(crate) fn init(start: Instant) {
    let Some(path) = std::env::var_os("EMBER_TRACE").filter(|p| !p.is_empty()).map(PathBuf::from) else {
        return;
    };
    let file = match std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("EMBER_TRACE: can't open {}: {e}", path.display());
            return;
        }
    };
    let type_count = parse_type_count(std::env::var("EMBER_TRACE_TYPE").ok().as_deref());
    TRACE.with_borrow_mut(|t| {
        *t = Some(Trace { recorder: Recorder::new(start), file, type_count, typing_started: false })
    });
}

/// Starts tracing to `path` on this thread, as `EMBER_TRACE` would.
#[cfg(test)]
pub(crate) fn start_for_test(path: &std::path::Path, type_count: Option<usize>) {
    let file = std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap();
    TRACE.with_borrow_mut(|t| {
        *t = Some(Trace { recorder: Recorder::new(Instant::now()), file, type_count, typing_started: false })
    });
}

#[cfg(test)]
pub(crate) fn stop_for_test() {
    TRACE.with_borrow_mut(|t| *t = None);
}

fn enabled() -> bool {
    TRACE.with_borrow(Option::is_some)
}

fn write(trace: &mut Trace, events: &[Event]) {
    for e in events {
        // Flushed per line: a crashed or killed run keeps what it measured.
        let _ = writeln!(trace.file, "{}", e.to_json());
    }
}

/// Text arrived in an editor (typed, pasted or IME).
pub(crate) fn key_received() {
    if enabled() {
        let now = Instant::now();
        TRACE.with_borrow_mut(|t| t.as_mut().map(|t| t.recorder.key(now)));
    }
}

/// An editor finished painting. `focus` is its focus handle, used to type into
/// it when self-typing is on.
pub(crate) fn editor_painted(shows_file: bool, focus: &FocusHandle, window: &mut Window, cx: &mut App) {
    if !enabled() {
        return;
    }
    let now = Instant::now();
    let unix_ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let start_typing = TRACE.with_borrow_mut(|t| {
        let t = t.as_mut()?;
        let events = t.recorder.painted(now, shows_file, unix_ms);
        write(t, &events);
        let count = t.type_count.filter(|_| t.recorder.is_interactive() && shows_file && !t.typing_started)?;
        t.typing_started = true;
        Some(count)
    });
    if let Some(count) = start_typing {
        let focus = focus.clone();
        window
            .spawn(cx, async move |cx| {
                cx.background_executor().timer(TYPE_SETTLE).await;
                let _ = cx.update(|window, _| window.focus(&focus));
                for c in TYPE_TEXT.chars().cycle().take(count) {
                    let key = if c == ' ' { "space".to_string() } else { c.to_string() };
                    let _ = cx.update(|window, cx| {
                        if let Ok(k) = Keystroke::parse(&key) {
                            TRACE.with_borrow_mut(|t| t.as_mut().map(|t| t.recorder.key(Instant::now())));
                            window.dispatch_keystroke(k, cx);
                        }
                    });
                    cx.background_executor().timer(TYPE_INTERVAL).await;
                }
                // Let the last character paint.
                cx.background_executor().timer(Duration::from_millis(200)).await;
                TRACE.with_borrow_mut(|t| {
                    if let Some(t) = t.as_mut()
                        && let Some(s) = t.recorder.summary()
                    {
                        write(t, &[Event::Typing(s)]);
                    }
                });
                // Quit without the unsaved-changes prompt: nothing typed is saved.
                let _ = cx.update(|_, cx| cx.quit());
            })
            .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interactive_is_the_first_paint_of_a_file_and_only_once() {
        let t0 = Instant::now();
        let mut r = Recorder::new(t0);
        assert!(r.painted(t0 + Duration::from_millis(10), false, 1).is_empty(), "an empty editor isn't interactive");
        let ev = r.painted(t0 + Duration::from_millis(250), true, 42);
        assert_eq!(ev, vec![Event::Interactive { since_start_ms: 250.0, unix_ms: 42 }]);
        assert!(r.painted(t0 + Duration::from_millis(300), true, 43).is_empty());
    }

    #[test]
    fn a_key_is_timed_from_its_first_mark_to_the_next_paint() {
        let t0 = Instant::now();
        let mut r = Recorder::new(t0);
        r.painted(t0, true, 0);
        r.key(t0 + Duration::from_millis(100));
        r.key(t0 + Duration::from_millis(101)); // the editor marking the same key
        let ev = r.painted(t0 + Duration::from_millis(108), true, 0);
        assert_eq!(ev, vec![Event::Key { ms: 8.0 }]);
        assert!(r.painted(t0 + Duration::from_millis(120), true, 0).is_empty(), "one sample per key");
        r.key(t0 + Duration::from_millis(200));
        r.painted(t0 + Duration::from_millis(204), true, 0);
        assert_eq!(r.summary().map(|s| (s.count, s.max_ms)), Some((2, 8.0)));
    }

    #[test]
    fn summary_uses_nearest_rank_percentiles() {
        let samples: Vec<f64> = (1..=100).map(f64::from).collect();
        let s = summarize(&samples).unwrap();
        assert_eq!((s.count, s.median_ms, s.p95_ms, s.max_ms), (100, 50.0, 95.0, 100.0));
        let one = summarize(&[3.5]).unwrap();
        assert_eq!((one.median_ms, one.p95_ms, one.max_ms), (3.5, 3.5, 3.5));
        assert_eq!(summarize(&[]), None);
    }

    #[test]
    fn events_are_single_json_lines() {
        let e = Event::Typing(Summary { count: 3, median_ms: 1.0, p95_ms: 2.5, max_ms: 4.0 });
        assert_eq!(e.to_json(), r#"{"event":"typing","count":3,"median_ms":1.000,"p95_ms":2.500,"max_ms":4.000}"#);
        let i = Event::Interactive { since_start_ms: 12.5, unix_ms: 7 };
        assert_eq!(i.to_json(), r#"{"event":"interactive","since_start_ms":12.500,"unix_ms":7}"#);
    }

    #[test]
    fn type_count_is_positive_and_capped() {
        assert_eq!(parse_type_count(None), None);
        assert_eq!(parse_type_count(Some("0")), None);
        assert_eq!(parse_type_count(Some("abc")), None);
        assert_eq!(parse_type_count(Some(" 200 ")), Some(200));
        assert_eq!(parse_type_count(Some("99999999")), Some(MAX_TYPE));
    }
}
