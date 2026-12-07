# AI chat with your own API key

The right panel (`Alt+Y`, or the ✦ button in the activity bar) has two tabs:

- **Claude Code**: Claude working in the open folder. See [Claude in Ember Code](claude.md).
- **API chat**: a plain conversation with an AI provider, using an API key you bring.

The command **View: Show AI Chat (API key)** opens the API chat directly.

## Providers
| Provider | Needs a key | Address used |
| --- | --- | --- |
| Anthropic (API key from the Claude Console) | yes | `https://api.anthropic.com` |
| OpenAI | yes | `https://api.openai.com/v1` |
| Google Gemini | yes | `https://generativelanguage.googleapis.com/v1beta/openai` |
| OpenRouter | yes | `https://openrouter.ai/api/v1` |
| Ollama (runs on your computer) | no | `http://localhost:11434/v1` |

## Getting started
1. Open the **API chat** tab and choose a provider.
2. Paste your API key and press **Enter** (or **Save key**). The box shows `*` for each character,
   and the key can't be copied back out of it.
3. Click **Choose a model…**. The list comes from the provider, so it always shows the models your
   account can use. Anthropic starts with `claude-opus-5-5`; the others need a pick the first time.
4. Type a question and press **Enter**. The reply appears as it is written. **Stop** stops it, and
   **+** starts a new conversation.

The API chat answers questions only. It can't see or change your files; for that, use the Claude Code tab.

## Where your key is kept
Keys are stored in your system's credential store, under Ember Code's own name:

- Windows: the Credential Manager.
- macOS: the Keychain.
- Linux: `secrets.toml` in Ember Code's settings folder, readable only by you.

Keys are never written to `settings.toml`, and plugins can't read them. The **×** next to a key (*Forget key*) removes it.

Keys are only sent over `https://`. Plain `http://` is allowed only to your own computer, for Ollama.
Redirects aren't followed, so a key is never sent to another address.

## Several keys
You can add up to five keys for the same provider, for example from different accounts. Each one shows
as *Key n …abcd* (the last four characters). Click **Add another key** to add one and **×** to forget one.

When the account behind the key in use runs out of credit, quota or its spending cap, Ember Code sends the
same message again with the next key and tells you it switched. It only switches when the provider
answers *out of credit* before any of the reply has arrived, so a reply is never mixed from two accounts.
Rate limits, refused keys and outages never switch keys: wait, or fix the key, instead.
The next message starts with the key that last worked.

## When a request fails
| Message | What it means |
| --- | --- |
| *Rate limited. Try again in N s.* | Too many requests for now. Wait and send again. |
| *Out of credit or quota* | The account's credit, quota or spending cap is used up. |
| *The API key was refused* | The key is wrong, revoked, or not allowed to use this model. |
| *The provider is unavailable* | The provider is overloaded or failing. Try again later. |

## Settings
The provider and models are settings (see [Settings](settings.md)):

```toml
[ai]
provider = "openai"                   # anthropic, openai, gemini, openrouter or ollama
system_prompt = "Answer briefly."     # optional, sent at the start of every chat

[ai.openai]
model = "the-model-id"

[ai.ollama]
base_url = "http://localhost:11500/v1"   # another address, such as a proxy or another port
```
