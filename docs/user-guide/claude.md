# Claude in Ember Code

The **Claude** panel on the right (`Alt+Y`, or the ✦ button in the activity bar) is a conversation
with [Claude Code](https://claude.com/code) about the open folder. Claude can read your code,
explain it, and change it. Before it edits a file or runs a command, it asks you.

## Getting started
1. Install Claude Code from claude.com/code. Ember Code also finds the copy that the Claude Code
   extension for VS Code brings, so if you use that, there is nothing to install.
2. Open a folder and press `Alt+Y`.
3. If you aren't signed in yet, choose **Switch account** (or **Sign in to Claude** when asked). Claude
   Code's own sign-in opens in a terminal. You sign in with your Claude account, and Ember Code never
   sees your password or your login token.

The panel's header shows who you are signed in as and your plan, read from `claude auth status`.

## Talking to Claude
- Type in the box at the bottom and press **Enter** (or **Send**). **Escape** (or **Stop**) interrupts
  Claude. The conversation continues until you start a **new one** (`+`).
- The file you have open is attached to your message as context. Click its chip (×) to leave it out.
- Claude's replies appear as they arrive, with code blocks in your editor font. Each tool Claude uses
  (reading a file, searching, running a command…) appears as a line you can click to see its result.

## Permissions
When Claude wants to change something, a card shows what and waits for you:

- **Edit / Write**: the lines it removes (−) and adds (+).
- **Bash**: the command.
- **Allow** lets it go ahead once. **Allow edits this session** also stops asking about file edits until
  the conversation ends. **Deny** tells Claude no, and it carries on without.

The modes above the conversation set how much Claude may do on its own:

| Mode | Claude… |
|---|---|
| **Ask first** | asks before every edit and command (the default) |
| **Accept edits** | edits files without asking, but still asks before other actions |
| **Plan** | only plans, and changes nothing |

Changing the mode takes effect with your next message; the conversation continues.

## Accounts
- **Switch account** runs Claude Code's `claude auth login`. **Sign out** runs `claude auth logout`.
- Ember Code doesn't store or swap login tokens, and doesn't move you to another account when one
  reaches its usage limit. When a limit is reached, the panel shows Claude's message, including when it
  resets.

## Full Claude Code
**Open Claude Code in a terminal** (in the empty panel) starts the complete Claude Code interface,
with its slash commands, settings and MCP servers, in a terminal tab.

## How it works
The panel runs Claude Code as a background process in the open folder (`claude -p --input-format
stream-json --output-format stream-json`). It answers Claude Code's permission requests itself
(`--permission-prompt-tool stdio`) and resumes the same session when the mode changes. Your Claude
Code settings in `~/.claude/settings.json` apply as usual.
