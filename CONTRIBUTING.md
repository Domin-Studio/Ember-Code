# Contributing to Ember Code

Thanks for your interest!

## Workflow
1. Open or pick an issue. Larger changes need a short design discussion first.
2. Branch from `main` (`feat/…`, `fix/…`, `docs/…`).
3. Keep PRs focused. Every PR must pass CI: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
4. Bug fixes include a regression test.
5. `main` is protected. PRs are merged only by a maintainer after review.

## Code guidelines
- Crates below `ember-ui` must not depend on GPUI (see [ARCHITECTURE.md](ARCHITECTURE.md)).
- Never block the UI thread with I/O or parsing.
- No new dependency without a reason in the PR description.
- Never commit secrets, tokens or API keys.

## Licensing
By contributing you agree your contribution is dual-licensed under MIT OR Apache-2.0.
