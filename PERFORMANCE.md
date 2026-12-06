# Performance

**No VS Code comparison yet.** This file only contains numbers measured with the method below. Numbers from third parties are never copied here.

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

## Binary size (release `ember.exe`, Windows, from CI)

| Build | Size | What changed |
|---|---|---|
| Phase 1 editor (local build, 2026-12-06) | 10.2 MB | editor, explorer, palette, themes |
| + 15 tree-sitter grammars ([#18](https://github.com/Domin-Studio/Ember-Code/pull/18), CI "Release build" job) | 30.9 MB | parser tables for Rust, Python, JS/TS/TSX, JSON, TOML, C, C++, C#, Java, Go, Bash, HTML, CSS, YAML |

The grammars are now about two thirds of the binary; C#, C++ and TypeScript/TSX have the largest parser tables. Planned mitigation: ship less common grammars as optional packages through the plugin system (Phase 4), keeping a small built-in set.

## Early observation (not a benchmark)
- 2026-12-06: a minimal GPUI window (debug build, Windows 11) used ~86 MB working set. This is the baseline for the framework itself, before Ember Code adds anything.
