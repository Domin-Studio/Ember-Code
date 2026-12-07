# Changelog fragments

Each pull request adds its changelog entry as a **new file** here instead of editing
`CHANGELOG.md`, so pull requests never conflict over it. Name the file after the change
(for example `api-chat.md`) and use Keep a Changelog sections:

```markdown
### Added
- **API chat**: chat with Anthropic, OpenAI, Gemini, OpenRouter or Ollama using your own key.

### Fixed
- Long file names no longer push the tab's close button out of the tab.
```

Allowed sections: Added, Changed, Deprecated, Removed, Fixed, Security.
CI runs `python3 scripts/changelog.py check`. When releasing, a maintainer runs
`python3 scripts/changelog.py assemble`, which moves every fragment into the
*Unreleased* section of `CHANGELOG.md` and deletes the files.
