# Discord Rich Presence

Ember Code can show in your Discord profile that you're coding in it. It is **off by default**.

## Privacy
- Nothing is sent unless you switch **Settings → Discord → Rich Presence** on.
- Ember Code talks only to the Discord app running on your computer (its local IPC socket); it never
  contacts Discord's servers itself.
- With only Rich Presence on, Discord shows "Editing" (or "Idle") and how long the session has run.
  The **file name** and the **project (folder) name** are each shown only if you turn on *Show file
  name* / *Show project name*.
- Turning Rich Presence off (or closing Ember Code) clears the presence.

## Setup: an application ID
Discord needs an application to show a presence for. Create one once:

1. Open the [Discord Developer Portal](https://discord.com/developers/applications) and choose **New
   Application**. The name you give it (for example "Ember Code") is what Discord shows.
2. Copy the **Application ID** from *General Information*.
3. In Ember Code: **Settings** (`Ctrl+,`) → **Discord** → paste it into *Application ID*, and switch
   *Rich Presence* on.
4. Optional: under **Rich Presence → Art Assets**, upload an image with the key `ember-code` to show the
   logo.

Or in `settings.toml`:

```toml
[discord]
enabled = true
client_id = "123456789012345678"
show_file_name = false
show_project = false
```

Why it is built in rather than a plugin: plugins run sandboxed without access to local sockets, by
design; Rich Presence needs one.
