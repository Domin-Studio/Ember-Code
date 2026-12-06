# VS Code Pain Points — Research for Ember Code

_Status: initial pass, 2026-12-06. Living document — add evidence, don't add opinions._

## Method and honesty notes

- Sources are GitHub issues, vendor documentation, security research, news coverage and developer blog posts found through web search in December 2026.
- **No quantitative survey of VS Code complaints was found.** "Frequency" below is a qualitative judgement:
  - **Widespread** — many independent reports across *different* source types (issue trackers, press, blogs) and over several years.
  - **Common** — repeated reports, but concentrated in one source type or one subset of users.
  - **Niche** — a handful of reports or a specific workflow.
- Benchmarks quoted from third parties are **unverified** and are listed only to show that a complaint exists. Ember Code's own numbers live in [`PERFORMANCE.md`](../PERFORMANCE.md) and are measured, never copied.
- A single Reddit or forum post is never treated as representative.

## Summary table

| # | Pain point | Frequency | Ember Code can improve? | Priority |
|---|---|---|---|---|
| P1 | Memory use / many processes | Widespread | Yes — native process, no Chromium | P0 |
| P2 | Extensions degrade performance; one bad extension hurts everything | Widespread | Yes — isolated, metered WASM plugins | P0 |
| P3 | Extension security / malicious marketplace extensions | Widespread | Yes — capability permissions, signing | P0 |
| P4 | Unwanted AI features & AI tied to one vendor | Common (growing) | Yes — AI is opt-in and provider-neutral | P0 |
| P5 | Extensions break after updates; host crash loops | Common | Partly — versioned, stable plugin ABI | P1 |
| P6 | Notification / popup noise | Common | Yes — notification budget & quiet mode | P1 |
| P7 | Settings complexity (UI vs JSON split) | Common | Partly — one typed schema, both views equal | P1 |
| P8 | Large-file and semantic-highlighting lag | Common | Yes — rope buffer + incremental tree-sitter | P0 |
| P9 | Proprietary pieces (Remote-SSH, marketplace) unavailable to forks | Common among fork users | Partly — open remote protocol later | P2 |
| P10 | Debugging/notebooks missing in *alternatives* (the reason people return to VS Code) | Widespread | Must — DAP debugger in core | P0 |
| P11 | Extension ecosystem gap of alternative editors | Widespread | Partly — LSP/DAP/tree-sitter reuse, Open VSX research | P1 |

---

## P1 — High memory usage and process count

**What developers dislike.** VS Code runs Electron (Chromium + Node.js), plus a separate extension-host process and language servers. Users report multi-GB memory use, growth over time, and memory that is not released after closing files.

**Evidence.**
- VS Code issue reporting memory that doesn't drop after opening/closing files, reproducible with all extensions disabled: [microsoft/vscode#107999](https://github.com/microsoft/vscode/issues/107999)
- Remote-SSH memory growth in versions after 1.120: [microsoft/vscode#324188](https://github.com/microsoft/vscode/issues/324188); remote host running out of memory: [vscode-remote-release#9778](https://github.com/microsoft/vscode-remote-release/issues/9778)
- Official performance troubleshooting guide (exists because the problem is frequent): [VS Code wiki — Performance Issues](https://www.github.com/microsoft/vscode/wiki/Performance-Issues/21f33e505f30dcce901dd06c4e50d99ac3dd6fbf)
- Switching stories citing memory/battery as the reason: [dev.to — switching to Zed](https://dev.to/yash37158/why-i-shifted-from-vs-code-to-zed-on-mac-a-developers-story-38jp), [tenthousandmeters.com](https://tenthousandmeters.com/blog/i-switched-from-vscode-to-zed/)
- Third-party comparisons (unverified methodology; they disagree with each other by >4×): [tech-insider.org](https://tech-insider.org/zed-vs-vscode-2026/), [zed.dev/compare/vscode](https://zed.dev/compare/vscode) (vendor claim)

**Why it happens.** A Chromium renderer per window, a Node runtime for extensions, a JS heap that grows with UI state, and extensions loaded into a shared host.

**Can Ember Code improve it?** Yes, but Rust is not automatically lean. A native GPU-rendered UI avoids the browser engine entirely. Language servers will still cost memory — that is outside our control.

**Proposed implementation.** Single native process for UI + core; plugins in an in-process WASM sandbox with per-plugin memory limits; language servers launched lazily per language and shut down when idle; memory budget dashboards in a built-in "Process & Memory" panel.

**Expected benefit.** Lower idle memory and fewer processes. Target numbers and actual measurements: `PERFORMANCE.md`.

**Priority.** P0.

## P2 — One extension can degrade the whole editor

**What developers dislike.** High CPU caused by an extension, extension host crashes, "Extension host terminated unexpectedly 3 times" loops.

**Evidence.**
- VS Code's own guidance: "high CPU consumption is often caused by an issue in an extension" ([wiki](https://github.com/pajenterprise/vscode-wiki/blob/master/Explain-extension-causes-high-cpu-load.md))
- Extension memory runaway until system freezes: [vscode-powershell#5026](https://github.com/PowerShell/vscode-powershell/issues/5026), [vscode-cpptools#4386](https://www.github.com/microsoft/vscode-cpptools/issues/4386)
- Long-running trend of extension-host termination: [microsoft/vscode#80165](https://github.com/microsoft/vscode/issues/80165), [#94804](https://www.github.com/microsoft/vscode/issues/94804)
- Crash loops where Extension Bisect blamed an unrelated extension (shared-host problem): [report on 1.129](https://claudeissues.com/issue/78552-vs-code-extension-crash-loops-after-vs-code-update-chatparticipant-manifest-erro)
- [Remy Sharp — VS Code using all of the CPUs](https://www.remysharp.com/2022/09/17/vs-code-using-all-of-the-cpus-and-how-to-fix-it)

**Why it happens.** All extensions share one Node.js extension host with no per-extension CPU/memory budget. A busy or leaking extension starves the others.

**Can Ember Code improve it?** Yes.

**Proposed implementation.** Each plugin is its own WASM instance (Wasmtime) with fuel/epoch-based CPU interruption and a memory cap. The host shows per-plugin CPU time and memory, and automatically suspends a plugin that exceeds its budget, with a one-click "re-enable". Plugin activation is lazy and event-driven.

**Expected benefit.** A misbehaving plugin is visible and contained instead of taking down every extension.

**Priority.** P0.

## P3 — Extension security

**What developers dislike.** Extensions have full user privileges; malicious and typosquatted extensions keep appearing.

**Evidence.**
- Academic study: the editor "lacks practical security controls" for third-party extensions — [arXiv 2411.07479](https://arxiv.org/pdf/2411.07479)
- Check Point: PII-stealing extensions with 45k+ downloads — [blog](https://blog.checkpoint.com/securing-the-cloud/malicious-vscode-extensions-with-more-than-45k-downloads-steal-pii-and-enable-backdoors/)
- Malicious AI extensions exfiltrating every opened file (2026): [BleepingComputer](https://www.bleepingcomputer.com/news/security/malicious-ai-extensions-on-vscode-marketplace-steal-developer-data/?web_view=true)
- Typosquatting demonstrations: [TechRadar](https://techradar.com/news/the-vscode-marketplace-is-pretty-easy-to-hack-with-malicious-extensions), [BleepingComputer](https://www.bleepingcomputer.com/news/microsoft/vscode-marketplace-can-be-abused-to-host-malicious-extensions/amp/)
- Microsoft's own account of scanning and removals: [devblogs](https://devblogs.microsoft.com/?p=19330)

**Why it happens.** Node extensions run with the user's full filesystem, network and process access; there is no permission model a user can inspect.

**Can Ember Code improve it?** Yes — this is a core differentiator.

**Proposed implementation.** Capability-based permissions declared in the manifest (`fs.read:workspace`, `net:api.example.com`, `process.spawn:git`, …); WASM sandbox enforces them — a plugin can only reach what the host hands it. Install dialog lists permissions in plain language; permission changes on update require re-consent. Official plugins are signed with the Domin-Studio key (ed25519); every package has a SHA-256 integrity hash in the registry; third-party/sideloaded plugins are clearly labelled.

**Expected benefit.** A plugin that reads every opened file and sends it to a server must ask for both permissions up front, visibly.

**Priority.** P0.

## P4 — AI features: unwanted, and tied to one vendor

**What developers dislike.** AI features pushed in every release, hard to disable, and bound to one provider; AI attribution added to commits without consent.

**Evidence.**
- Popular, unresolved GitHub discussions asking to block Copilot features — [The Register, 2025](https://www.theregister.com/2025/04/18/microsoft_copilot_not_wanted/), [TechRadar](https://www.techradar.com/pro/angry-github-users-want-to-ditch-copilot-features-forced-upon-them), [community #147437](https://github.com/orgs/community/discussions/147437)
- Copilot attribution label added regardless of use, later reverted in 1.119 — [TechRadar](https://www.techradar.com/pro/that-is-unacceptable-in-a-professional-development-workflow-microsoft-acts-after-vs-code-gives-copilot-credit-for-work-a-human-developer-did)
- "Every update there are new AI-related features that I need to figure out how to disable" (HN-discussed post, Jan 2026) — [byteiota summary](https://byteiota.com/vscode-ai-bloat-drives-developers-to-zed-why-they-switch/)
- Microsoft's documented kill-switch `chat.disableAIFeatures` — [VS Code docs](https://code.visualstudio.com/docs/agents/reference/ai-settings)

**Why it happens.** Product strategy ties the editor to one AI service.

**Can Ember Code improve it?** Yes.

**Proposed implementation.** **No AI in the core.** AI ships as plugins (official Claude plugin first) behind a provider abstraction (Anthropic, OpenAI, Gemini, OpenRouter, Ollama/local). Nothing AI-related is installed or active until the user chooses it. Never write AI attribution into commits unless the user turns it on.

**Constraint found during research.** Anthropic does not allow Claude.ai consumer subscription OAuth (Free/Pro/Max) in third-party tools ([The Register, Feb 2026](https://www.theregister.com/2026/02/20/anthropic_clarifies_ban_third_party_claude_access)). The Claude plugin therefore authenticates with Claude Console API keys. Multi-account support switches accounts only when an account is out of credit or has reached its spend limit; it honours `retry-after` on transient rate limits instead of rotating accounts to avoid them.

**Priority.** P0 (architecture), Phase 5 (implementation).

## P5 — Extensions break after updates

**Evidence.** [Cursor forum — all extensions die after update](https://forum.cursor.com/t/all-extensions-die-after-update/152426); [Codex extension crash after update](https://community.openai.com/t/codex-extension-crash-in-dockerized-vs-code-after-update/1393801.md); [ahkpp discussion](https://www.github.com/mark-wiemer-org/ahkpp/discussions/157); [anthropics/claude-code#9129](https://github.com/anthropics/claude-code/issues/9129).

**Frequency.** Common. The reports are spread across many extensions and forks, but each one is a different root cause.

**Why it happens.** A huge, fast-moving JS API surface; proposed APIs; extensions depending on internals.

**Proposed implementation.** The plugin API is a versioned WIT (WebAssembly Interface Types) world: `ember:plugin@1.x`. Old majors keep being served by adapters for at least one major release. Manifests declare `engines.ember`, and the host refuses to load incompatible plugins with a clear message instead of crashing. The marketplace CI compiles every official plugin against the next release before it ships.

**Priority.** P1.

## P6 — Notification and popup noise

**Evidence.** VS Code's own UX guidelines ask extension authors to minimise notifications ([guidelines](https://code.visualstudio.com/api/ux-guidelines/notifications)) — a sign it's a recurring problem; extension popups that ignore their own silence settings ([CodeChecker#161](https://github.com/Ericsson/CodecheckerVSCodePlugin/issues/161)); community gists collecting settings to suppress popups ([example](https://gist.github.com/hyperupcall/99e355405611be6c4e0a38b6e3e8aad0)).

**Frequency.** Common, though mostly anecdotal.

**Proposed implementation.** All plugin notifications go through a host broker: per-plugin rate limit, "mute this plugin's notifications" on every toast, a global Focus/Quiet mode, and non-modal by default. Plugins cannot open modal dialogs without the `ui.modal` permission.

**Priority.** P1.

## P7 — Settings complexity

**Evidence.** Some settings can only be edited in `settings.json` ([docs](https://code.visualstudio.com/docs/configure/settings.md)); third-party guides that exist to explain the split ([example](https://tms-outsource.com/blog/posts/vscode-settings/)).

**Frequency.** Common. This one is closer to preference than a defect.

**Proposed implementation.** One typed settings schema in Rust; the settings UI is generated from it, so every setting is editable in both UI and TOML. Settings show where a value comes from (default / user / workspace / profile). An import from VS Code `settings.json` is planned (Phase 6).

**Priority.** P1.

## P8 — Large files and semantic highlighting lag

**Evidence.** Semantic tokens make large files unresponsive ([sveltejs/language-tools#772](https://www.github.com/sveltejs/language-tools/issues/772)); language servers impose file-size caps ([golang/go#57660](https://golang.org/issue/57660)); semantic highlighting debounce lag ([Cursor forum](https://forum.cursor.com/t/cursor-editor-sematic-highlighting-is-slow/161398)).

**Frequency.** Common.

**Why it happens.** Part of it is the language servers, which no editor can fix. Part of it is editor-side tokenisation and rendering.

**Proposed implementation.** A rope buffer (`ropey`); incremental tree-sitter parsing on edit; rendering only the visible rows; syntax highlighting from tree-sitter, so it doesn't depend on the LSP; a "large file mode" that disables expensive features above a threshold and says so in the status bar.

**Priority.** P0.

## P9 — Proprietary pieces unavailable to forks

**Evidence.** Remote-SSH doesn't work in VSCodium and other forks ([VSCodium#693](https://github.com/VSCodium/vscodium/discussions/693), [Cursor forum](https://forum.cursor.com/t/sshing-into-remote-machine-fails/125783)); Marketplace terms limit offerings to Microsoft "In-Scope Products" ([terms](https://www-0.nuget.org/policies/Terms)); Open VSX exists as the open alternative ([Wikipedia](https://en.wikipedia.org/wiki/Open_VSX)).

**Implication for Ember Code.** We **cannot** use the Microsoft Marketplace or Microsoft's remote server. Any VS Code extension compatibility must use Open VSX and standard protocols. Remote development will be our own open protocol (Phase 6+).

**Priority.** P2.

## P10 & P11 — Why people go back to VS Code

**Evidence.** Switchers cite missing debugging, notebooks and extensions as the reason they still keep VS Code installed ([dev.to — ecosystem pulled me back](https://dev.to/charudatta10/i-wanted-to-switch-to-zed-but-the-extension-ecosystem-pulled-me-back-to-vs-code-man), [pickuma review](https://dev.to/pickuma/zed-editor-review-a-gpu-accelerated-code-editor-worth-switching-for-2hjk)).

**Lesson.** Being fast isn't enough. Debugging (DAP), a terminal, Git and good language support must be in the core from the start, and the plugin SDK must be easy enough that the ecosystem can grow.

**Priority.** P0 for DAP/terminal/Git; P1 for ecosystem tooling.

---

## Open research items

- [ ] Quantify the top VS Code issues by reactions with the GitHub API (`microsoft/vscode`, label `perf`, `extension-host`).
- [ ] Measure VS Code vs Ember Code on identical workloads (see `PERFORMANCE.md` methodology).
- [ ] Legal review of Open VSX's terms for compatibility-layer use.
- [ ] Remote development: survey of Zed's SSH remoting and JetBrains Gateway designs.
