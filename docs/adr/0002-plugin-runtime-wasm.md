# ADR-0002: WebAssembly components (Wasmtime) as the plugin runtime

- Status: accepted (2026-12-06)

## Context
VS Code runs every extension in a shared Node.js host with full user privileges. Our research ([P2, P3](../research/VSCODE_PAIN_POINTS.md)) shows this causes both performance contagion and real-world malware incidents.

## Decision
Plugins are **WebAssembly components** run by **Wasmtime**. The API is defined in **WIT** (`sdk/wit/`) and versioned as `ember:plugin@MAJOR.MINOR`.

## Why
- Isolation by construction: a plugin can call only the host functions we link, and we link only the capabilities the user granted.
- Per-plugin resource limits: memory caps via `StoreLimits`, CPU via epoch interruption.
- Language-neutral: Rust first, plus any language that targets the component model.
- Stable ABI: WIT gives us explicit versioning and adapters, instead of plugins depending on internals.

## Consequences
- Plugins can't open sockets or files directly; the host proxies allow-listed HTTP, workspace file access and named-program spawning. That covers the official plugins (Discord RPC through an `ipc:discord` capability, Claude through `net:api.anthropic.com`).
- Pure-data plugins (themes, icon themes, grammars, snippets) need no WASM at all.
- Running existing VS Code (Node) extensions is not part of this runtime. See the Phase 6 compatibility study.
