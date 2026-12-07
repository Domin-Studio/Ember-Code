### Added
- `ember-bench`: repeatable timings of the editor core on large generated inputs (100 MB of text, a 10 MB line,
  4 MB of Rust, a 100 000-file project). Results and the comparison with ripgrep are in `PERFORMANCE.md`.

### Fixed
- Typing in a file too large to parse within the time budget (about 4 MB of code) no longer stalls: every keystroke
  used to retry the full parse (up to 0.5 s each). Parsing resumes when the file shrinks to half that size.
- Opening a large file no longer freezes the window: decoding and the first syntax parse run in the background.
