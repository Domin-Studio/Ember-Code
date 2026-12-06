# Plugin SDK

> **Status: design stage (Phase 4).** The API below isn't implemented yet.

Plugins are WebAssembly components implementing the `ember:plugin` WIT world ([ADR-0002](docs/adr/0002-plugin-runtime-wasm.md)).

## Planned developer flow
```sh
ember-plugin new my-plugin      # scaffold (Rust)
ember-plugin dev                # load into a running Ember Code with hot reload
ember-plugin validate           # manifest + permission lint
ember-plugin pack               # -> my-plugin-1.0.0.ember-plugin
```

## Planned API surface (v0.1)
Commands · status bar items · sidebar panels · editor actions · configuration settings · permitted workspace file access · notifications (rate-limited) · HTTP to allow-listed hosts · secrets (OS keychain).

The manifest format is specified in [Ember-Code-Plugins/schemas](https://github.com/Domin-Studio/Ember-Code-Plugins/tree/main/schemas).
