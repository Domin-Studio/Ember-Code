# Performance

This file only contains numbers measured on our own machines with the method stated. Numbers from third parties are never copied here.

## Targets (release builds, Windows 11, reference machine TBD)

| Metric | Target | Measured |
|---|---|---|
| Cold start to first frame (empty window) | < 300 ms | — |
| Cold start, open 10k-file workspace | < 800 ms to interactive | — |
| Idle memory, empty window | < 80 MB working set | — |
| Idle memory, workspace + 5 files open, no LSP | < 150 MB | — |
| Idle CPU, window unfocused | ~0% (no timers when idle) | — |
| Keystroke-to-paint latency | < 8 ms p99 | — |
| Open a 100 MB text file | < 1 s, responsive scrolling | — |
| Project search, 100k files | within 1.5× of ripgrep CLI | — |

## Method
- Same machine, same workspace, same set of language servers for every editor compared.
- VS Code measured with extensions disabled **and** with an equivalent extension set, reported separately.
- Memory: sum of the working set across all of the editor's processes (including helpers), sampled after 60 s idle.
- Each measurement is repeated 10×, reporting the median and p95. Raw data is kept in `benches/results/`.

## Preliminary measurements (2026-12-06)

Not yet the full method: 5 runs instead of 10, and a 10 s idle instead of 60 s. Recorded so regressions are visible from the start. Raw data: [`benches/results/2026-12-06-startup-idle.csv`](benches/results/2026-12-06-startup-idle.csv).

- **Machine:** Windows 11 Pro (build 26300), AMD Ryzen 7 5700X, AMD Radeon RX 9070, 32 GB RAM.
- **Build:** `cargo build --release -p ember-app` (thin LTO, 1 codegen unit). `ember.exe` is **10.2 MB**, a single file with no runtime to install.
- **Scenario:** `ember.exe <Ember-Code repo folder>`: explorer populated, the quick-open index built in the background, no files open, no LSP (none exists yet).

| Metric | Result |
|---|---|
| Launch → OS window created (warm, runs 2–5) | 188–259 ms (median 197 ms) |
| Launch → OS window created (cold, run 1) | 710 ms |
| Working set after 10 s idle (warm runs) | 71.8–76.1 MB (median 72.2 MB) |
| Private bytes after 10 s idle (warm runs) | 100–110 MB |
| Threads | 28 |

Caveats: "window created" is when Windows reports a main window handle, not the first painted frame (GPUI has no first-frame hook yet). The cold run's working set (107 MB) was higher; the cause (probably first-run shader compilation and font loading) has not been investigated. These numbers say nothing about VS Code until both editors are measured on this machine with the method above.

## Ember Code vs VS Code (2026-12-06)

Measured with [`benches/compare-vscode.ps1`](benches/compare-vscode.ps1) (anyone can rerun it); raw data in [`benches/results/2026-12-06-ember-vs-vscode.csv`](benches/results/2026-12-06-ember-vs-vscode.csv).

- **Machine:** Windows 11 Pro (build 26300), AMD Ryzen 7 5700X, AMD Radeon RX 9070, 32 GB RAM.
- **Versions:** Ember Code at the merge of #24 plus i18n (release build); **VS Code 1.144.0**.
- **Setup:** both open the same folder (this repository). VS Code runs as a separate instance with a throwaway profile and `--disable-extensions`; Ember Code has no plugins and no language server running. 5 runs each, 10 s idle, medians of runs 2–5.

| | Ember Code | VS Code | Ratio |
|---|---|---|---|
| Launch → OS window created | **195 ms** | 418 ms | 2.1× faster |
| Processes | **1** | 9 | |
| Working set, all processes, after 10 s idle | **74.6 MB** | 2004 MB | 27× less (see caveat) |
| Private memory, all processes, after 10 s idle | **~100 MB** | ~1362 MB | ~13× less |

Caveats, so the numbers aren't oversold:
- **Summed working sets overstate VS Code.** Its 9 Electron processes share libraries, and each process's working set counts those shared pages again. Private memory, which isn't shared, is the fairer comparison: about **13×**. VS Code's private total comes from one diagnostic run (renderer 381 MB, four Node helper processes 79–224 MB each, main 133 MB, GPU 143 MB, network and crash handler); Ember's from the earlier measurement above.
- **"Window created" isn't "ready to type".** It's when Windows reports the main window; VS Code keeps loading after that. Measuring time-to-interactive needs instrumentation in both editors.
- **VS Code was warm.** It was already running on this machine (in another instance), so its files were cached. Run 1 of each editor is the colder number (Ember 505 ms, VS Code 415 ms).
- **Extensions disabled.** Typical VS Code setups with extensions use more; Ember with language servers and plugins will use more too. Those comparisons come later.

## Time-to-interactive and typing latency (built-in trace)
Ember Code can measure these itself. Set `EMBER_TRACE=<file>` and it appends JSON lines to that file
([`crates/ember-ui/src/perf.rs`](crates/ember-ui/src/perf.rs)):

- **interactive**: when an editor showing a file from disk has painted for the first time, in ms since the app
  started and as a Unix time in ms, so a script can measure from the moment it launched the process.
- **key**: for each typed character, the time from the text reaching Ember Code until the editor has painted it.
  The frame is presented right after that. The compositor and the display aren't included, so this is lower than
  what a camera or an external tool like Typometer would see.

With `EMBER_TRACE_TYPE=<n>` as well, Ember Code types `n` characters into the file by itself (40 ms apart, starting
1.5 s after the first paint), writes a summary line (median, p95, max) and quits **without saving**. Nothing is sent
to the desktop, so it can run unattended. [`benches/trace-ember.ps1`](benches/trace-ember.ps1) does this on a temp
copy of a file for several runs and writes a CSV to `benches/results/`; CI runs it once per build as a smoke test.

Without `EMBER_TRACE`, nothing is measured.

**Not compared with VS Code yet.** VS Code's own startup timer (`ellapsed`) ends when the workbench has started,
not when an editor has painted, so it isn't the same moment. Its typing latency would need an external tool.
No numbers are given here until both editors are measured the same way.

## Soft wrap cost (2026-12-06)
Measured with `cargo test --release -p ember-text perf_probe -- --ignored --nocapture` on the development
PC: a 4 MB Rust-like file (44 621 lines, every line wrapping at 80 columns → 89 241 rows).

| Operation | Time |
|---|---|
| Wrap the whole file (turning wrap on, resizing the window) | 19–28 ms |
| Re-wrap after one keystroke (only the edited lines) | ~0.1 ms |

Files over 4 MB are never wrapped.

## Binary size (release `ember.exe`, Windows, from CI)

| Build | Size | What changed |
|---|---|---|
| Phase 1 editor (local build, 2026-12-06) | 10.2 MB | editor, explorer, palette, themes |
| + 15 tree-sitter grammars ([#18](https://github.com/Domin-Studio/Ember-Code/pull/18), CI "Release build" job) | 30.9 MB | parser tables for Rust, Python, JS/TS/TSX, JSON, TOML, C, C++, C#, Java, Go, Bash, HTML, CSS, YAML |

The grammars are now about two thirds of the binary; C#, C++ and TypeScript/TSX have the largest parser tables. Planned mitigation: ship less common grammars as optional packages through the plugin system (Phase 4), keeping a small built-in set.

## Early observation (not a benchmark)
- 2026-12-06: a minimal GPUI window (debug build, Windows 11) used ~86 MB working set. This is the baseline for the framework itself, before Ember Code adds anything.
