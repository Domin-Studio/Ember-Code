<p align="center"><img src="assets/brand/ember-icon.svg" width="128" alt="Ember Code logo"></p>

<h1 align="center">Ember Code</h1>
<p align="center">A native, Rust-powered code editor with a sandboxed plugin ecosystem.<br>By <a href="https://github.com/Domin-Studio">Domin-Studio</a>.</p>

> **Status: early development (pre-alpha).** Ember Code isn't usable as a daily editor yet. See [ROADMAP.md](ROADMAP.md) for what works today.

## Why Ember Code

- **Native, no browser engine.** The UI is drawn on the GPU with [GPUI](docs/adr/0001-ui-framework-gpui.md). We only quote performance numbers we've measured ([PERFORMANCE.md](PERFORMANCE.md)).
- **Plugins that can't take over your machine.** Plugins run as WebAssembly components with declared, user-approved permissions ([ADR-0002](docs/adr/0002-plugin-runtime-wasm.md)).
- **Your choice of marketplace.** The official catalogue lives in [Ember-Code-Plugins](https://github.com/Domin-Studio/Ember-Code-Plugins), and sideloading is a first-class feature.
- **AI only if you want it.** No AI in the core; provider plugins (Claude first) are opt-in.
- **Standard protocols.** LSP, DAP and tree-sitter, so the existing language servers and debuggers work.

The design is based on [research into what developers dislike about VS Code](docs/research/VSCODE_PAIN_POINTS.md).

## Building from source

Requirements: Rust (stable, see `rust-toolchain.toml`). On Windows: the MSVC toolchain.

```sh
cargo run -p ember-app            # launch the editor
cargo test --workspace            # run the tests
```

## Documentation

Start at [docs/](docs/README.md): [Getting started](docs/user-guide/getting-started.md) · [Keyboard shortcuts](docs/user-guide/keyboard-shortcuts.md) · [Architecture](ARCHITECTURE.md) · [Roadmap](ROADMAP.md) · [Plugin SDK](PLUGIN_SDK.md) · [Marketplace](MARKETPLACE.md) · [Contributing](CONTRIBUTING.md) · [Security](SECURITY.md)

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT), at your option. Contributions are dual-licensed the same way unless stated otherwise.
