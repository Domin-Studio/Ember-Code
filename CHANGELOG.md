# Changelog

All notable changes are documented here. Format: [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Versioning: [SemVer](https://semver.org/).

## [Unreleased]
### Added
- Research: VS Code pain points, UI framework and plugin runtime evaluations.
- Architecture, roadmap and ADR-0001 (GPUI) / ADR-0002 (WASM plugins).
- First runnable editor (`ember`): open folders/files, explorer, tabs, multi-cursor editing,
  undo/redo, clipboard, comment toggle, atomic CRLF-preserving save, command palette,
  Go to File, three themes, layered settings, unsaved-changes protection.
- CI on Windows and Linux; 56 unit and headless UI tests.
- Documentation consolidated in `docs/` (no separate website or documentation repository).
- In-app updates (`ember-updater`): checks GitHub Releases 10 s after launch and every 6 h,
  verifies an ed25519-signed update manifest and the package's SHA-256, resumes interrupted
  downloads, installs on *Restart to Update*, and rolls back automatically if the new version
  fails to start. Commands: *Check for Updates*, *Restart to Update*, *Release Notes*.
- `ember-release` tool and a release workflow that builds signed **draft** releases.
- Find & replace in the editor (`Ctrl+F` / `Ctrl+H`): literal or regex, match case, whole word,
  highlighted matches with a current-match marker, `$1` capture groups in replacements,
  Replace All as a single undo step, invalid regexes reported inline.
- Reusable single-line text input with selection, word movement, clipboard, mouse selection and IME.
