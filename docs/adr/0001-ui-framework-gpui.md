# ADR-0001: GPUI as the UI framework

- Status: accepted (2026-12-06, approved by the repository owner)

## Context
Ember Code needs fast text rendering, many independent views (panes, panels, palette), keyboard-first focus handling, and Windows-first support. Candidates evaluated: GPUI 0.2.2, iced 0.14, egui 0.38, Slint 1.19, Tauri, custom wgpu.

## Decision
Use **GPUI** from crates.io, pinned to an exact version (`=0.2.2`).

## Evidence
- Zed, a full code editor, is built on GPUI, so it's proven for this workload.
- Verified on 2026-12-06: a GPUI window builds (2m22s cold, debug) and renders correctly on Windows 11 Pro 26300 with MSVC Rust 1.100.1.
- License: Apache-2.0, compatible with Ember Code's MIT OR Apache-2.0.

## Consequences
- GPUI is pre-1.0, and the crates.io release lags behind Zed's tree. Zed has announced a standalone release, so we expect API churn when we upgrade.
- All GPUI code is confined to `ember-app` and `ember-ui`. Core crates are UI-independent, which keeps a future migration contained.
- Rejected: Tauri (the editor would be JavaScript), egui (immediate-mode redraws, weaker text/IME), iced (viable fallback, but unproven at IDE scale), custom wgpu (too much foundational work).
