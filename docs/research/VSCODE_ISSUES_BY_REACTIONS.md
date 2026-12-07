# VS Code's most-wanted open issues, by reactions

Measured on 2026-12-07 with GitHub's search API:

```sh
gh api -X GET search/issues -f q="repo:microsoft/vscode is:issue is:open" -f sort=reactions -f order=desc -f per_page=60
```

At that time microsoft/vscode had **18,537 open issues**. This table lists the 30 with the most reactions
(all kinds: 👍, ❤️, 🎉…), plus a few further down that matter to Ember Code, and says where Ember
Code stands on each. It complements the qualitative research in
[VSCODE_PAIN_POINTS.md](VSCODE_PAIN_POINTS.md).

Status: ✅ Ember Code has it · ◐ partly · ⏳ on the roadmap · — not planned

| # | Issue | Reactions | Ember Code |
|---|---|---|---|
| 1 | [#519 Change the font size and font of the workbench](https://github.com/microsoft/vscode/issues/519) | 4866 | ◐ `workbench.ui_font_size` sets the UI size; the UI font itself isn't configurable yet |
| 2 | [#3130 Customizable mouse shortcuts](https://github.com/microsoft/vscode/issues/3130) | 2568 | — keyboard only (Keyboard Shortcuts page) |
| 3 | [#70764 VS Code for iPad](https://github.com/microsoft/vscode/issues/70764) | 2099 | — desktop only |
| 4 | [#13953 Show all errors and warnings in the project](https://github.com/microsoft/vscode/issues/13953) | 2006 | ◐ error and warning counts across open files; workspace-wide diagnostics depend on the language server (pull diagnostics are supported) |
| 5 | [#15909 Extend settings from other files](https://github.com/microsoft/vscode/issues/15909) | 1737 | — |
| 6 | [#4490 Macro recording](https://github.com/microsoft/vscode/issues/4490) | 1680 | — |
| 7 | [#114851 Vim mode like Sublime](https://github.com/microsoft/vscode/issues/114851) | 1641 | — |
| 8 | [#5595 Scope settings by platform](https://github.com/microsoft/vscode/issues/5595) | 1609 | — |
| 9 | [#40233 Local workspace settings](https://github.com/microsoft/vscode/issues/40233) | 1475 | ✅ `.ember/settings.toml` per folder, layered over user settings, plus `.editorconfig` |
| 10 | [#54272 Markdown in diagnostic messages](https://github.com/microsoft/vscode/issues/54272) | 1440 | — |
| 11 | [#43188 Multiple workspaces in one window](https://github.com/microsoft/vscode/issues/43188) | 1230 | — |
| 12 | [#40239 Enable/disable extensions from a config file](https://github.com/microsoft/vscode/issues/40239) | 1183 | ◐ plugins are enabled per plugin in the Extensions page; not from a project file yet |
| 13 | [#100335 Chrome-like grouped tabs](https://github.com/microsoft/vscode/issues/100335) | 1188 | — (split editor groups exist) |
| 14 | [#34442 Extract the integrated terminal](https://github.com/microsoft/vscode/issues/34442) | 1186 | — |
| 15 | [#176269 Require consent before sending telemetry](https://github.com/microsoft/vscode/issues/176269) | 1177 | ✅ telemetry is off by default, and nothing is sent unless you opt in |
| 16 | [#2809 Variables in settings](https://github.com/microsoft/vscode/issues/2809) | 936 | — (plugin language-server settings support `${rootUri}`/`${rootPath}`) |
| 17 | [#50140 tree-sitter syntax highlighting](https://github.com/microsoft/vscode/issues/50140) | 930 | ✅ all highlighting is tree-sitter, with incremental parsing |
| 18 | [#35744 Customizable status bar item locations](https://github.com/microsoft/vscode/issues/35744) | 904 | — |
| 19 | [#3884 Folder structure for app data, settings, extensions](https://github.com/microsoft/vscode/issues/3884) | 835 | ✅ settings in the platform's config folder, plugins and caches in its data folder |
| 20 | [#75559 Read files from zip archives](https://github.com/microsoft/vscode/issues/75559) | 828 | — |
| 21 | [#871 Macro-like keybindings](https://github.com/microsoft/vscode/issues/871) | 795 | — |
| 22 | [#179053 Git graph](https://github.com/microsoft/vscode/issues/179053) | 767 | ⏳ (file history first) |
| 23 | [#108264 Vertical tabs](https://github.com/microsoft/vscode/issues/108264) | 715 | — |
| 24 | [#5953 Print the editor contents](https://github.com/microsoft/vscode/issues/5953) | 712 | — |
| 25 | [#3742 Auto-hide the side bar](https://github.com/microsoft/vscode/issues/3742) | 698 | — (`Ctrl+B` toggles it) |
| 26 | [#32693 Multiple project settings](https://github.com/microsoft/vscode/issues/32693) | 696 | ◐ per-folder settings (see #9) |
| 27 | [#73780 More flexible decorations for extensions](https://github.com/microsoft/vscode/issues/73780) | 687 | ⏳ plugin panels and decorations are on the plugin API roadmap |
| 28 | [#43026 Ignore all whitespace in the diff editor](https://github.com/microsoft/vscode/issues/43026) | 683 | ⏳ with the side-by-side diff |
| 29 | [#115266 Minimap for notebooks](https://github.com/microsoft/vscode/issues/115266) | 585 | — (no notebooks) |
| 30 | [#41309 Configurable toolbar below the menu](https://github.com/microsoft/vscode/issues/41309) | 580 | — |
| 33 | [#26729 Suggest keyboard shortcuts to learn](https://github.com/microsoft/vscode/issues/26729) | 565 | ◐ the Command Palette shows each command's current shortcut |
| 36 | [#158603 Sidebar widths per view](https://github.com/microsoft/vscode/issues/158603) | 507 | ◐ sidebar and chat panel widths are set separately |
| 48 | [#52116 Extension permissions, security sandboxing](https://github.com/microsoft/vscode/issues/52116) | 404 | ✅ plugins are WebAssembly with no system access, permissions you approve, a memory cap and a CPU budget |
| 52 | [#12493 Globs in icon theme file associations](https://github.com/microsoft/vscode/issues/12493) | 382 | — (icon themes map extensions and exact names) |

## What it says
- **Configuration** is the biggest theme (#5, #8, #9, #16, #26, #40239): people want settings that
  layer, vary by machine or project, and can be versioned. Ember Code's layered TOML settings
  (defaults → user → `.ember/settings.toml`) plus EditorConfig cover the most-asked case. Inheritance
  and platform scopes are candidates for after 1.0.
- **Trust and privacy** (#176269, #52116) are where Ember Code differs most by design: no telemetry
  unless you opt in, and plugins that can only do what you allow.
- **Fonts and layout** (#519, #35744, #3742, #41309) are frequent, small and visible requests. The UI
  font family is a cheap one to add.
- Several top requests (iPad, notebooks, zip file systems, macros) are outside Ember Code's scope for 1.0.

To refresh the numbers, run the command at the top. Reaction counts only grow, so the order shifts slowly.
