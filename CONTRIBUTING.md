# Contributing to Ember Code

Thanks for your interest!

## Workflow
1. Open or pick an issue. Larger changes need a short design discussion first.
2. Branch from `main` (`feat/…`, `fix/…`, `docs/…`).
3. Keep PRs focused. Every PR must pass CI: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
4. Bug fixes include a regression test.
5. User-visible changes add a changelog entry as a new file in [`changelog.d/`](changelog.d/README.md); don't edit `CHANGELOG.md` directly.
6. `main` is protected. PRs are merged only by a maintainer after review.

## Checking the UI
UI behaviour is covered by headless GPUI tests (`crates/ember-ui/src/ui_tests.rs`) that send real keystrokes through the keymap. For a visual check, debug builds accept `EMBER_DEV_OPEN=terminal`, which opens the terminal panel at startup. That lets you take screenshots without automating keyboard input on your desktop.

## Translations
UI text lives in `crates/ember-i18n/locales/<language>.toml` (English is `en.toml`). To add a string, add the key to `en.toml` and every other catalog; the `every_catalog_is_complete_and_keeps_placeholders` test fails if a key or a `{placeholder}` is missing. The translations were written without native-speaker review; corrections are very welcome.

## Code guidelines
- Crates below `ember-ui` must not depend on GPUI (see [ARCHITECTURE.md](ARCHITECTURE.md)).
- Never block the UI thread with I/O or parsing.
- No new dependency without a reason in the PR description.
- Never commit secrets, tokens or API keys.

## Licensing
By contributing you agree your contribution is dual-licensed under MIT OR Apache-2.0.
