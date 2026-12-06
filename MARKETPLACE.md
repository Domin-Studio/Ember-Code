# Marketplace

> **Status: the Extensions page works (`Ctrl+Shift+X`); no plugins are published yet.**

- **Extensions page:** installed plugins (with *Uninstall*) and the marketplace list from the registry (*Install* /
  *Update*). The registry is downloaded only when the page opens (and cached for offline use) — never at startup.
- **Every registry install is checked:** the download must come from `https://github.com/Domin-Studio/`, and its
  size and SHA-256 must match the registry entry, or nothing is installed. A signature from a key pinned in Ember
  Code (`ember_plugin_host::OFFICIAL_SIGNING_KEYS`, empty until the owner creates the signing key with
  `ember-plugin keygen`) marks it official; a bad signature is refused.
- **Publishing (owner):** `ember-plugin package`, upload the `.ember-plugin` to a GitHub release under Domin-Studio,
  `ember-plugin sign` for the registry fields, then add the entry to `registry/index.json` in Ember-Code-Plugins.

- **Source of truth:** [Domin-Studio/Ember-Code-Plugins](https://github.com/Domin-Studio/Ember-Code-Plugins) — `registry/index.json` lists every official plugin version with its download URL, SHA-256 and signature.
- **Ember Code doesn't need the marketplace to work.** The registry is cached, and plugins can be sideloaded from a `.ember-plugin` file, a folder, a Git URL or a direct URL.
- **Trust levels** are always visible: `official` (signed by Domin-Studio), `third-party`, `sideloaded`.
- **Permissions** are shown before install, and any change to them on update requires consent again.
- Ratings, reviews and download counts need a backend service. That's a later decision, recorded as an ADR when we get there.
