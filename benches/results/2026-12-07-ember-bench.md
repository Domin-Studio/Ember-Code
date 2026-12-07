# ember-bench, 2026-12-07

Command: `cargo run --release -p ember-bench` (full sizes).
Machine: Windows 11 Pro (build 26300), AMD Ryzen 7 5700X (16 threads), 32 GB RAM.

| Scenario | Input | Time (median) | p99 | Note |
|---|---|---|---|---|
| Load into buffer | 100.0 MB, 1543169 lines | 85.1 ms |  |  |
| Keystroke (text only) | 100.0 MB, 1543169 lines | 1 µs | 8 µs | 2000 keystrokes |
| Find in file | 100.0 MB, 1543169 lines | 95.8 ms |  | 10000 matches (capped at 10000) |
| Soft wrap (100 columns) | 4.4 MB, 68012 lines | 28.9 ms |  | 71252 rows |
| Load one long line | 10.0 MB | 7.6 ms |  |  |
| Soft wrap one long line | 4.0 MB | 17.7 ms |  |  |
| Parse Rust (full) | 1000 KB, 47572 lines | 209.9 ms |  |  |
| Keystroke + reparse + highlight 60 lines | 1000 KB, 47572 lines | 7.2 ms | 14.2 ms | 2000 keystrokes |
| Parse Rust (full) | 4.0 MB, 194152 lines | 500.0 ms |  | over the parse budget: shown without highlighting |
| Keystroke + reparse + highlight 60 lines | 4.0 MB, 194152 lines | 2 µs | 6 µs | 2000 keystrokes; not reparsed after the parse gave up |
| List project files | 5000 files, 40.4 MB | 66.5 ms |  | 5000 files |
| Find in files (regex) | 5000 files, 40.4 MB | 60.5 ms |  | 176 matches in 172 of 5000 files searched |

An earlier full run on the same day (same code except the project search pattern) measured
"Keystroke + reparse + highlight 60 lines" on the 1 MB file at 4.6 ms median / 7.5 ms p99 and
"Parse Rust (full)" at 172.6 ms: expect about ±50 % between runs on a desktop with other programs open.

Before the fix in the same PR, the 4 MB row was: parse 500 ms (over budget), then
**144.3 ms median / 500.1 ms p99 per keystroke**, because every keystroke retried the full parse.

## 100 000 files

`cargo run --release -p ember-bench -- --quick --files=100000`, with the project kept in a folder
(`EMBER_BENCH_PROJECT_DIR`) so ripgrep could search the same files afterwards (warm file cache for both).

| Scenario | Input | Time | Note |
|---|---|---|---|
| List project files | 100000 files, 269.0 MB | 144.0 ms | 100000 files |
| Find in files (regex `needle_123[0-9]`) | 100000 files, 269.0 MB | 1.36 s | 1026 matches in 1019 of 100000 files searched |

ripgrep 14.1.1 in the same folder, `rg -c "needle_123[0-9]" .`, 5 runs: 1584, 1375, 1406, 1463, 1413 ms
(median **1413 ms**, walking and searching), 1026 matches in 1019 files.
