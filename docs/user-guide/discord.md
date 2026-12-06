# Discord Rich Presence

Rich Presence comes from the **Discord Presence** plugin (`ember.discord-presence`), kept in
[Ember-Code-Plugins](https://github.com/Domin-Studio/Ember-Code-Plugins/tree/main/plugins/discord-presence).
Ember Code shows nothing in Discord unless you install it.

## Privacy
- The plugin asks for `ipc:discord` (talk to the Discord app on this computer) and `workspace.read`
  (see which file and folder are open) before it first runs.
- Ember Code talks only to the Discord app running on your computer (its local IPC socket); it never
  contacts Discord's servers itself. The plugin never touches the socket: the host does it for it.
- By default Discord shows "Editing" (or "Idle") and how long the session has run. The **file name** and
  the **project (folder) name** are shown only if you turn on `show_file_name` / `show_project`.
- Uninstalling the plugin (or closing Ember Code) clears the presence.

## Setup: an application ID
Discord needs an application to show a presence for. Create one once:

1. Open the [Discord Developer Portal](https://discord.com/developers/applications) and choose **New
   Application**. The name you give it (for example "Ember Code") is what Discord shows.
2. Copy the **Application ID** from *General Information*.
3. Put it in `settings.toml` (command palette → *Preferences: Open Settings File (TOML)*):

```toml
[plugins."ember.discord-presence"]
client_id = "123456789012345678"
show_file_name = false
show_project = false
```

4. Optional: under **Rich Presence → Art Assets**, upload an image with the key `ember-code` to show the
   logo.

The plugin reads its settings when it starts, so restart Ember Code after changing them.
