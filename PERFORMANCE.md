# Performance

**No benchmark results yet.** This file will only contain numbers measured with the method below. Numbers from third parties are never copied here.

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

## Early observation (not a benchmark)
- 2026-12-06: a minimal GPUI window (debug build, Windows 11) used ~86 MB working set. This is the baseline for the framework itself, before Ember Code adds anything.
