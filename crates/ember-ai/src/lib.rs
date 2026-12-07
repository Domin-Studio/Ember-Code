//! Chat with AI providers over their HTTP APIs, with replies streamed as
//! they are written.
//!
//! Two wire formats cover every provider: Anthropic's Messages API, and the
//! OpenAI-compatible `chat/completions` API that OpenAI, Gemini (through its
//! OpenAI-compatible endpoint), OpenRouter and Ollama all speak.
//!
//! Errors are sorted so callers can tell a rate limit (wait and retry, never
//! switch accounts) from an exhausted quota or spending cap (the only case in
//! which switching to another account is allowed).

mod client;
mod failover;
mod sse;

pub use client::{Client, Reply};
pub use failover::{MAX_KEYS, chat_failover, chat_with_keys, should_switch};
pub use sse::{SseEvent, SseParser};

use serde_json::{Value, json};

/// The Anthropic API version sent in `anthropic-version`.
pub const ANTHROPIC_VERSION: &str = "2026-10-21";
/// The longest reply asked for, in tokens.
pub const MAX_TOKENS: u32 = 16_000;

/// A company or program that answers chats.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Provider {
    Anthropic,
    OpenAi,
    Gemini,
    OpenRouter,
    Ollama,
}

/// How a provider is spoken to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Api {
    /// `POST /v1/messages` with `x-api-key`.
    AnthropicMessages,
    /// `POST /chat/completions` with `Authorization: Bearer`.
    OpenAiChat,
}

impl Provider {
    pub const ALL: [Provider; 5] =
        [Provider::Anthropic, Provider::OpenAi, Provider::Gemini, Provider::OpenRouter, Provider::Ollama];

    /// The name used in settings (`[ai.<id>]`).
    pub fn id(self) -> &'static str {
        match self {
            Provider::Anthropic => "anthropic",
            Provider::OpenAi => "openai",
            Provider::Gemini => "gemini",
            Provider::OpenRouter => "openrouter",
            Provider::Ollama => "ollama",
        }
    }

    pub fn from_id(id: &str) -> Option<Provider> {
        Provider::ALL.into_iter().find(|p| p.id() == id)
    }

    /// The name people know it by.
    pub fn name(self) -> &'static str {
        match self {
            Provider::Anthropic => "Anthropic (API key)",
            Provider::OpenAi => "OpenAI",
            Provider::Gemini => "Google Gemini",
            Provider::OpenRouter => "OpenRouter",
            Provider::Ollama => "Ollama (local)",
        }
    }

    pub fn api(self) -> Api {
        match self {
            Provider::Anthropic => Api::AnthropicMessages,
            _ => Api::OpenAiChat,
        }
    }

    /// Where requests go unless the settings name another address.
    pub fn default_base_url(self) -> &'static str {
        match self {
            Provider::Anthropic => "https://api.anthropic.com",
            Provider::OpenAi => "https://api.openai.com/v1",
            Provider::Gemini => "https://generativelanguage.googleapis.com/v1beta/openai",
            Provider::OpenRouter => "https://openrouter.ai/api/v1",
            Provider::Ollama => "http://localhost:11434/v1",
        }
    }

    /// Whether requests need an API key (Ollama runs on this computer).
    pub fn needs_key(self) -> bool {
        self != Provider::Ollama
    }

    /// The model used when none is chosen. Only Anthropic has one: for the
    /// others the list comes from the provider ([`Client::models`]), so no
    /// model name here goes stale.
    pub fn default_model(self) -> Option<&'static str> {
        match self {
            Provider::Anthropic => Some("claude-opus-5-5"),
            _ => None,
        }
    }
}

/// Where and as whom to send a chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub provider: Provider,
    pub base_url: String,
    pub api_key: Option<String>,
    pub model: String,
}

impl Endpoint {
    /// The provider's usual address and default model (if it has one).
    pub fn new(provider: Provider, api_key: Option<String>) -> Self {
        Endpoint {
            provider,
            base_url: provider.default_base_url().into(),
            api_key,
            model: provider.default_model().unwrap_or_default().into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
}

impl Role {
    fn as_str(self) -> &'static str {
        match self {
            Role::User => "user",
            Role::Assistant => "assistant",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub role: Role,
    pub text: String,
}

impl Message {
    pub fn user(text: impl Into<String>) -> Self {
        Message { role: Role::User, text: text.into() }
    }
    pub fn assistant(text: impl Into<String>) -> Self {
        Message { role: Role::Assistant, text: text.into() }
    }
}

/// Why a chat failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The settings can't work: no model, no key, an address that isn't
    /// HTTPS (plain HTTP is only allowed to this computer).
    Setup(String),
    /// The key was refused or isn't allowed to do this (401, 403).
    BadKey(String),
    /// Too many requests for now. Wait and try again; this never justifies
    /// switching to another account.
    RateLimited { message: String, retry_after_secs: Option<u64> },
    /// The account's credit, quota or spending cap is used up. The only
    /// error after which switching to another account is allowed.
    QuotaExhausted(String),
    /// The provider is busy or failing (5xx, Anthropic's 529).
    Unavailable(String),
    /// The request was refused (an unknown model, a request too large…).
    Rejected(String),
    /// No answer: no connection, a timeout, a broken stream.
    Network(String),
    /// Stopped by the caller.
    Cancelled,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Setup(m) => write!(f, "{m}"),
            Error::BadKey(m) => write!(f, "The API key was refused: {m}"),
            Error::RateLimited { message, .. } => write!(f, "Rate limited: {message}"),
            Error::QuotaExhausted(m) => write!(f, "Out of credit or quota: {m}"),
            Error::Unavailable(m) => write!(f, "The provider is unavailable: {m}"),
            Error::Rejected(m) => write!(f, "The request was refused: {m}"),
            Error::Network(m) => write!(f, "Network error: {m}"),
            Error::Cancelled => write!(f, "Stopped"),
        }
    }
}

impl std::error::Error for Error {}

/// Checks an address: HTTPS, or plain HTTP to this computer only (so a key
/// is never sent unencrypted over the network).
pub fn check_base_url(url: &str) -> Result<(), Error> {
    if let Some(rest) = url.strip_prefix("https://") {
        return if host_of(rest).is_empty() { Err(Error::Setup(format!("\"{url}\" has no host"))) } else { Ok(()) };
    }
    if let Some(rest) = url.strip_prefix("http://") {
        let host = host_of(rest);
        if matches!(host, "localhost" | "127.0.0.1" | "[::1]") {
            return Ok(());
        }
        return Err(Error::Setup(format!("\"{url}\" must use https:// (plain http:// is only allowed to localhost)")));
    }
    Err(Error::Setup(format!("\"{url}\" must start with https://")))
}

/// The host part of `rest` (an address after its `scheme://`), without port.
fn host_of(rest: &str) -> &str {
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return ""; // user:password@ in an address is refused
    }
    if authority.starts_with('[') {
        return authority.split_inclusive(']').next().unwrap_or("");
    }
    authority.split(':').next().unwrap_or("")
}

/// An HTTP request, ready to send.
#[derive(Debug, PartialEq)]
pub struct Request {
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
    pub body: Value,
}

fn join(base: &str, path: &str) -> String {
    format!("{}/{}", base.trim_end_matches('/'), path.trim_start_matches('/'))
}

fn auth_headers(endpoint: &Endpoint) -> Result<Vec<(&'static str, String)>, Error> {
    let key = endpoint.api_key.as_deref().map(str::trim).filter(|k| !k.is_empty());
    if endpoint.provider.needs_key() && key.is_none() {
        return Err(Error::Setup(format!("{} needs an API key", endpoint.provider.name())));
    }
    let mut headers = Vec::new();
    match endpoint.provider.api() {
        Api::AnthropicMessages => {
            headers.push(("anthropic-version", ANTHROPIC_VERSION.into()));
            if let Some(k) = key {
                headers.push(("x-api-key", k.into()));
            }
        }
        Api::OpenAiChat => {
            if let Some(k) = key {
                headers.push(("authorization", format!("Bearer {k}")));
            }
        }
    }
    Ok(headers)
}

/// The streamed chat request for `messages`, with an optional system prompt.
pub fn chat_request(endpoint: &Endpoint, system: Option<&str>, messages: &[Message]) -> Result<Request, Error> {
    check_base_url(&endpoint.base_url)?;
    if endpoint.model.trim().is_empty() {
        return Err(Error::Setup(format!("Choose a model for {}", endpoint.provider.name())));
    }
    if messages.is_empty() {
        return Err(Error::Setup("Nothing to send".into()));
    }
    let mut headers = auth_headers(endpoint)?;
    headers.push(("content-type", "application/json".into()));
    headers.push(("accept", "text/event-stream".into()));
    let turns = messages.iter().map(|m| json!({"role": m.role.as_str(), "content": m.text}));
    let system = system.map(str::trim).filter(|s| !s.is_empty());
    let (url, body) = match endpoint.provider.api() {
        Api::AnthropicMessages => {
            let mut body = json!({
                "model": endpoint.model,
                "max_tokens": MAX_TOKENS,
                "stream": true,
                "messages": turns.collect::<Vec<_>>(),
            });
            if let Some(s) = system {
                body["system"] = s.into();
            }
            (join(&endpoint.base_url, "v1/messages"), body)
        }
        Api::OpenAiChat => {
            let mut all: Vec<Value> = system.map(|s| json!({"role": "system", "content": s})).into_iter().collect();
            all.extend(turns);
            let body = json!({"model": endpoint.model, "stream": true, "messages": all});
            (join(&endpoint.base_url, "chat/completions"), body)
        }
    };
    Ok(Request { url, headers, body })
}

/// The request for the models the account can use.
pub fn models_request(endpoint: &Endpoint) -> Result<Request, Error> {
    check_base_url(&endpoint.base_url)?;
    let path = match endpoint.provider.api() {
        Api::AnthropicMessages => "v1/models?limit=1000",
        Api::OpenAiChat => "models",
    };
    Ok(Request { url: join(&endpoint.base_url, path), headers: auth_headers(endpoint)?, body: Value::Null })
}

/// Model ids from a `models` response (both APIs answer `{"data": [{"id"}]}`),
/// sorted.
pub fn parse_models(body: &str) -> Result<Vec<String>, Error> {
    let v: Value = serde_json::from_str(body).map_err(|e| Error::Network(format!("unreadable model list: {e}")))?;
    let mut ids: Vec<String> = v["data"]
        .as_array()
        .ok_or_else(|| Error::Network("the model list has no \"data\"".into()))?
        .iter()
        .filter_map(|m| m["id"].as_str())
        // Gemini's list names models "models/<id>"; requests take the bare id.
        .map(|id| id.strip_prefix("models/").unwrap_or(id).to_string())
        .collect();
    ids.sort();
    ids.dedup();
    Ok(ids)
}

/// What one streamed event means.
#[derive(Debug, PartialEq)]
pub enum Delta {
    /// More of the reply.
    Text(String),
    /// The reply is complete.
    Done,
    /// The stream reported an error (it still arrives with status 200).
    Error(Error),
    /// Nothing for the reader (start and stop markers, usage…).
    Other,
}

/// Interprets one server-sent event of a streamed chat.
pub fn parse_event(api: Api, event: &SseEvent) -> Delta {
    if api == Api::OpenAiChat && event.data.trim() == "[DONE]" {
        return Delta::Done;
    }
    let Ok(v) = serde_json::from_str::<Value>(&event.data) else { return Delta::Other };
    if v.get("error").is_some() || v["type"] == "error" {
        // Mid-stream errors have no HTTP status of their own.
        return Delta::Error(classify(0, &event.data, None));
    }
    match api {
        Api::AnthropicMessages => match v["type"].as_str() {
            Some("content_block_delta") if v["delta"]["type"] == "text_delta" => {
                Delta::Text(v["delta"]["text"].as_str().unwrap_or("").into())
            }
            Some("message_stop") => Delta::Done,
            _ => Delta::Other,
        },
        Api::OpenAiChat => match v["choices"][0]["delta"]["content"].as_str() {
            Some(t) if !t.is_empty() => Delta::Text(t.into()),
            _ => Delta::Other,
        },
    }
}

/// Sorts a failed response (`status` 0: an error event inside a stream).
pub fn classify(status: u16, body: &str, retry_after: Option<&str>) -> Error {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    // Anthropic: {"type":"error","error":{"type","message","details":{"error_code"}}};
    // OpenAI-style: {"error":{"message","type","code"}} (Gemini sends a list of them).
    let err = if v["error"].is_object() { &v["error"] } else { &v[0]["error"] };
    // Errors inside a stream have no status of their own; OpenRouter puts it in "code".
    let status =
        if status == 0 { err["code"].as_u64().and_then(|c| u16::try_from(c).ok()).unwrap_or(0) } else { status };
    let kind = err["type"].as_str().or(err["status"].as_str()).unwrap_or("");
    let code = err["code"].as_str().or(err["details"]["error_code"].as_str()).unwrap_or("");
    let message = err["message"]
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| if body.trim().is_empty() { format!("HTTP {status}") } else { truncate(body, 300) });
    let retry_after_secs = retry_after.and_then(|s| s.trim().parse().ok());
    let quota = matches!(code, "insufficient_quota" | "enforced_spend_limit_reached")
        || kind == "billing_error"
        || status == 402;
    if quota {
        return Error::QuotaExhausted(message);
    }
    match (status, kind) {
        (401 | 403, _) | (_, "authentication_error" | "permission_error") => Error::BadKey(message),
        (429, _) | (_, "rate_limit_error" | "RESOURCE_EXHAUSTED") => Error::RateLimited { message, retry_after_secs },
        (500..=599, _) | (_, "overloaded_error" | "api_error" | "UNAVAILABLE") => Error::Unavailable(message),
        (0, _) => Error::Network(message),
        _ => Error::Rejected(message),
    }
}

fn truncate(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(data: &str) -> SseEvent {
        SseEvent { event: None, data: data.into() }
    }

    #[test]
    fn addresses_must_be_https_except_to_this_computer() {
        for ok in
            ["https://api.openai.com/v1", "http://localhost:11434/v1", "http://127.0.0.1:8080", "http://[::1]:1/v1"]
        {
            assert_eq!(check_base_url(ok), Ok(()), "{ok}");
        }
        for bad in [
            "http://api.openai.com/v1",
            "http://localhost.evil.com/v1",
            "http://localhost@evil.com/",
            "https://user:pw@host/",
            "ftp://x",
            "api.openai.com",
            "https:///v1",
        ] {
            assert!(matches!(check_base_url(bad), Err(Error::Setup(_))), "{bad}");
        }
    }

    #[test]
    fn anthropic_requests_follow_the_messages_api() {
        let e = Endpoint::new(Provider::Anthropic, Some(" sk-ant-1 ".into()));
        let r = chat_request(
            &e,
            Some("Be brief."),
            &[Message::user("Hi"), Message::assistant("Hello"), Message::user("?")],
        )
        .unwrap();
        assert_eq!(r.url, "https://api.anthropic.com/v1/messages");
        assert!(r.headers.contains(&("x-api-key", "sk-ant-1".into())));
        assert!(r.headers.contains(&("anthropic-version", ANTHROPIC_VERSION.into())));
        assert_eq!(r.body["model"], "claude-opus-5-5");
        assert_eq!(r.body["system"], "Be brief.");
        assert_eq!(r.body["stream"], true);
        assert_eq!(r.body["max_tokens"], MAX_TOKENS);
        assert_eq!(r.body["messages"][1], json!({"role": "assistant", "content": "Hello"}));
    }

    #[test]
    fn openai_compatible_requests_put_the_system_prompt_first() {
        let mut e = Endpoint::new(Provider::OpenRouter, Some("k".into()));
        e.model = "some/model".into();
        let r = chat_request(&e, Some("sys"), &[Message::user("Hi")]).unwrap();
        assert_eq!(r.url, "https://openrouter.ai/api/v1/chat/completions");
        assert!(r.headers.contains(&("authorization", "Bearer k".into())));
        assert_eq!(r.body["messages"][0], json!({"role": "system", "content": "sys"}));
        assert_eq!(r.body["messages"][1], json!({"role": "user", "content": "Hi"}));

        let mut local = Endpoint::new(Provider::Ollama, None);
        local.model = "llama3".into();
        let r = chat_request(&local, None, &[Message::user("Hi")]).unwrap();
        assert_eq!(r.url, "http://localhost:11434/v1/chat/completions");
        assert!(!r.headers.iter().any(|(k, _)| *k == "authorization"));
        assert_eq!(r.body["messages"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn missing_settings_are_explained() {
        let no_key = Endpoint::new(Provider::Anthropic, Some("  ".into()));
        assert!(
            matches!(chat_request(&no_key, None, &[Message::user("x")]), Err(Error::Setup(m)) if m.contains("API key"))
        );
        let no_model = Endpoint::new(Provider::OpenAi, Some("k".into()));
        assert!(
            matches!(chat_request(&no_model, None, &[Message::user("x")]), Err(Error::Setup(m)) if m.contains("model"))
        );
        let mut plain = Endpoint::new(Provider::OpenAi, Some("k".into()));
        plain.model = "m".into();
        plain.base_url = "http://example.com/v1".into();
        assert!(matches!(chat_request(&plain, None, &[Message::user("x")]), Err(Error::Setup(_))));
    }

    #[test]
    fn streamed_text_is_read_from_both_formats() {
        let a = Api::AnthropicMessages;
        assert_eq!(
            parse_event(
                a,
                &ev(r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hel"}}"#)
            ),
            Delta::Text("Hel".into())
        );
        assert_eq!(parse_event(a, &ev(r#"{"type":"message_start","message":{}}"#)), Delta::Other);
        assert_eq!(parse_event(a, &ev(r#"{"type":"message_stop"}"#)), Delta::Done);
        let o = Api::OpenAiChat;
        assert_eq!(parse_event(o, &ev(r#"{"choices":[{"delta":{"content":"lo"}}]}"#)), Delta::Text("lo".into()));
        assert_eq!(parse_event(o, &ev(r#"{"choices":[{"delta":{"role":"assistant"}}]}"#)), Delta::Other);
        assert_eq!(parse_event(o, &ev("[DONE]")), Delta::Done);
        assert!(matches!(
            parse_event(a, &ev(r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#)),
            Delta::Error(Error::Unavailable(m)) if m == "Overloaded"
        ));
        assert!(matches!(
            parse_event(o, &ev(r#"{"error":{"message":"No credits","code":402}}"#)),
            Delta::Error(Error::QuotaExhausted(m)) if m == "No credits"
        ));
    }

    #[test]
    fn only_a_used_up_quota_counts_as_exhausted() {
        // Anthropic's monthly spend cap is a 429 with its own code.
        let cap = r#"{"type":"error","error":{"type":"rate_limit_error","message":"cap","details":{"error_code":"enforced_spend_limit_reached"}}}"#;
        assert_eq!(classify(429, cap, None), Error::QuotaExhausted("cap".into()));
        let billing = r#"{"type":"error","error":{"type":"billing_error","message":"credit balance too low"}}"#;
        assert!(matches!(classify(402, billing, None), Error::QuotaExhausted(_)));
        let openai = r#"{"error":{"message":"You exceeded your current quota","type":"insufficient_quota","code":"insufficient_quota"}}"#;
        assert!(matches!(classify(429, openai, None), Error::QuotaExhausted(_)));
        assert!(matches!(
            classify(402, r#"{"error":{"message":"Insufficient credits","code":402}}"#, None),
            Error::QuotaExhausted(_)
        ));

        // A plain rate limit is not.
        let rate = r#"{"type":"error","error":{"type":"rate_limit_error","message":"slow down"}}"#;
        assert_eq!(
            classify(429, rate, Some("12")),
            Error::RateLimited { message: "slow down".into(), retry_after_secs: Some(12) }
        );
        let gemini =
            r#"[{"error":{"code":429,"message":"Resource has been exhausted","status":"RESOURCE_EXHAUSTED"}}]"#;
        assert!(matches!(classify(429, gemini, None), Error::RateLimited { .. }));

        assert!(
            matches!(classify(401, r#"{"error":{"message":"bad key"}}"#, None), Error::BadKey(m) if m == "bad key")
        );
        assert!(matches!(classify(529, "", None), Error::Unavailable(m) if m == "HTTP 529"));
        assert!(matches!(classify(404, r#"{"error":{"message":"no such model"}}"#, None), Error::Rejected(_)));
    }

    #[test]
    fn model_lists_are_sorted_bare_ids() {
        let body = r#"{"data":[{"id":"models/gemini-x"},{"id":"b"},{"id":"a"},{"id":"a"}]}"#;
        assert_eq!(parse_models(body).unwrap(), ["a", "b", "gemini-x"]);
        assert!(parse_models("{}").is_err());
        let e = Endpoint::new(Provider::Anthropic, Some("k".into()));
        assert_eq!(models_request(&e).unwrap().url, "https://api.anthropic.com/v1/models?limit=1000");
    }
}
