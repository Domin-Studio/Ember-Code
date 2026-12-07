### Added
- **Performance trace** for benchmarks: `EMBER_TRACE=<file>` records time-to-interactive (first paint of the opened
  file) and how long each typed key takes to paint; `EMBER_TRACE_TYPE=<n>` makes Ember Code type by itself and quit
  without saving. `benches/trace-ember.ps1` runs it; CI runs it once as a smoke test. See `PERFORMANCE.md`.
