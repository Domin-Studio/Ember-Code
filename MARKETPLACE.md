# Marketplace

> **Status: design stage (Phase 4).**

- **Source of truth:** [Domin-Studio/Ember-Code-Plugins](https://github.com/Domin-Studio/Ember-Code-Plugins) — `registry/index.json` lists every official plugin version with its download URL, SHA-256 and signature.
- **Ember Code doesn't need the marketplace to work.** The registry is cached, and plugins can be sideloaded from a `.ember-plugin` file, a folder, a Git URL or a direct URL.
- **Trust levels** are always visible: `official` (signed by Domin-Studio), `third-party`, `sideloaded`.
- **Permissions** are shown before install, and any change to them on update requires consent again.
- Ratings, reviews and download counts need a backend service. That's a later decision, recorded as an ADR when we get there.
