### Added
- **Installers**: a per-user Windows MSI (no administrator rights; Start menu shortcut; uninstall from Settings → Apps)
  and a Debian/Ubuntu `.deb` package (menu entry and icons). Both are attached to draft releases and tested in CI by
  installing and removing them. Copies installed by a system package don't try to update themselves.
- An app icon, also shown on the window and the taskbar on Windows; `ember.exe` now carries version information.
