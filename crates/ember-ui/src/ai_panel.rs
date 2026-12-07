//! The AI chat panel: a conversation with Anthropic, OpenAI, Gemini,
//! OpenRouter or a local Ollama, using your own API key. Replies stream in as
//! they are written. Keys are kept in the system's credential store, never in
//! the settings file; the provider and model are settings (`[ai]`).

use crate::input::TextInput;
use crate::theme::{ActiveTheme, SettingsState, c};
use ember_ai::{Endpoint, Error as AiError, Message, Provider, Role};
use ember_i18n::{t, tf};
use gpui::{
    App, AppContext, Context, Entity, FocusHandle, Focusable, KeyBinding, ScrollHandle, SharedString, Task, Window,
    actions, div, prelude::*, px, svg,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

actions!(ai_chat, [SendToAi, StopAi]);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("enter", SendToAi, Some("AiPanel")),
        KeyBinding::new("escape", StopAi, Some("AiPanel")),
    ]);
}

/// Where API keys are kept, one per provider.
pub trait KeyStore: Send + Sync {
    fn get(&self, provider: Provider) -> Result<Option<String>, String>;
    fn set(&self, provider: Provider, key: &str) -> Result<(), String>;
    fn delete(&self, provider: Provider) -> Result<(), String>;
}

/// Keys in memory, for tests.
#[cfg(test)]
#[derive(Default)]
pub struct MemoryKeys(std::sync::Mutex<std::collections::HashMap<Provider, String>>);

#[cfg(test)]
impl KeyStore for MemoryKeys {
    fn get(&self, provider: Provider) -> Result<Option<String>, String> {
        Ok(self.0.lock().unwrap_or_else(|e| e.into_inner()).get(&provider).cloned())
    }
    fn set(&self, provider: Provider, key: &str) -> Result<(), String> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).insert(provider, key.into());
        Ok(())
    }
    fn delete(&self, provider: Provider) -> Result<(), String> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).remove(&provider);
        Ok(())
    }
}

/// Sends a chat on a background thread, calling the callback with each piece
/// of the reply; returns the whole reply.
pub type ChatFn = Arc<
    dyn Fn(&Endpoint, Option<&str>, &[Message], &AtomicBool, &mut dyn FnMut(&str)) -> Result<String, AiError>
        + Send
        + Sync,
>;
/// Lists the models an endpoint offers.
pub type ModelsFn = Arc<dyn Fn(&Endpoint) -> Result<Vec<String>, AiError> + Send + Sync>;

/// What the panel talks to: the real providers, or fakes in tests.
#[derive(Clone)]
pub struct Backend {
    pub keys: Arc<dyn KeyStore>,
    pub chat: ChatFn,
    pub models: ModelsFn,
}

impl Backend {
    fn real() -> Self {
        let client = Arc::new(ember_ai::Client::new());
        let models_client = client.clone();
        Backend {
            keys: crate::ai_keys::system(),
            chat: Arc::new(move |endpoint, system, messages, cancel, on_text| {
                client.chat(endpoint, system, messages, cancel, on_text).map(|r| r.text)
            }),
            models: Arc::new(move |endpoint| models_client.models(endpoint)),
        }
    }
}

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_BACKEND: std::cell::RefCell<Option<Backend>> = const { std::cell::RefCell::new(None) };
}

fn backend() -> Backend {
    #[cfg(test)]
    if let Some(b) = TEST_BACKEND.with(|b| b.borrow().clone()) {
        return b;
    }
    // Tests never reach the real credential store or network.
    #[cfg(test)]
    return Backend {
        keys: Arc::new(MemoryKeys::default()),
        chat: Arc::new(|_, _, _, _, _| Err(AiError::Network("no network in tests".into()))),
        models: Arc::new(|_| Err(AiError::Network("no network in tests".into()))),
    };
    #[allow(unreachable_code)]
    Backend::real()
}

/// A reply being written.
struct Streaming {
    cancel: Arc<AtomicBool>,
    _task: Task<()>,
}

/// Models offered by the provider: loading, loaded, or why not.
enum Models {
    Loading(#[allow(dead_code)] Task<()>),
    Loaded(Vec<String>),
    Failed(String),
}

pub struct AiPanel {
    backend: Backend,
    provider: Option<Provider>,
    /// Whether the chosen provider has a key (or needs none).
    has_key: bool,
    key_input: Entity<TextInput>,
    input: Entity<TextInput>,
    model: String,
    models: Option<Models>,
    models_open: bool,
    messages: Vec<Message>,
    streaming: Option<Streaming>,
    error: Option<String>,
    scroll: ScrollHandle,
    focus_handle: FocusHandle,
}

impl Focusable for AiPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl AiPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut panel = Self {
            backend: backend(),
            provider: None,
            has_key: false,
            key_input: cx.new(|cx| TextInput::masked(t("ai.key_placeholder"), cx)),
            input: cx.new(|cx| TextInput::new(t("ai.placeholder"), cx)),
            model: String::new(),
            models: None,
            models_open: false,
            messages: Vec::new(),
            streaming: None,
            error: None,
            scroll: ScrollHandle::new(),
            focus_handle: cx.focus_handle(),
        };
        let chosen = Provider::from_id(&cx.settings().ai.provider);
        if let Some(p) = chosen {
            panel.select(p, false, cx);
        }
        panel
    }

    pub fn focus_input(&self, window: &mut Window, cx: &App) {
        let target = if self.provider.is_some() && !self.has_key { &self.key_input } else { &self.input };
        target.read(cx).focus_handle(cx).focus(window);
    }

    /// Chooses a provider: its model from the settings, and whether its key is
    /// stored. `save` writes the choice to the user settings.
    fn select(&mut self, provider: Provider, save: bool, cx: &mut Context<Self>) {
        self.provider = Some(provider);
        let configured = cx.settings().ai.provider_settings(provider.id()).map(|s| s.model.clone()).unwrap_or_default();
        self.model =
            if configured.is_empty() { provider.default_model().unwrap_or_default().into() } else { configured };
        self.models = None;
        self.models_open = false;
        self.error = None;
        self.has_key = match self.backend.keys.get(provider) {
            Ok(k) => !provider.needs_key() || k.is_some_and(|k| !k.is_empty()),
            Err(e) => {
                self.error = Some(tf("ai.key_store_failed", &[("error", &e)]));
                false
            }
        };
        if save {
            save_setting(&["ai", "provider"], provider.id(), cx);
        }
        cx.notify();
    }

    fn save_key(&mut self, cx: &mut Context<Self>) {
        let Some(provider) = self.provider else { return };
        let key = self.key_input.read(cx).text().trim().to_string();
        if key.is_empty() {
            return;
        }
        match self.backend.keys.set(provider, &key) {
            Ok(()) => {
                self.has_key = true;
                self.error = None;
                self.key_input.update(cx, |i, cx| i.set_text("", cx));
            }
            Err(e) => self.error = Some(tf("ai.key_store_failed", &[("error", &e)])),
        }
        cx.notify();
    }

    fn forget_key(&mut self, cx: &mut Context<Self>) {
        let Some(provider) = self.provider else { return };
        if let Err(e) = self.backend.keys.delete(provider) {
            self.error = Some(tf("ai.key_store_failed", &[("error", &e)]));
        }
        self.has_key = !provider.needs_key();
        self.models = None;
        cx.notify();
    }

    /// The address, key and model to use, or why there are none.
    fn endpoint(&self, cx: &App) -> Result<Endpoint, String> {
        let provider = self.provider.ok_or_else(|| t("ai.choose_provider").to_string())?;
        let key = self.backend.keys.get(provider).map_err(|e| tf("ai.key_store_failed", &[("error", &e)]))?;
        let mut endpoint = Endpoint::new(provider, key);
        if let Some(s) = cx.settings().ai.provider_settings(provider.id())
            && !s.base_url.trim().is_empty()
        {
            endpoint.base_url = s.base_url.trim().to_string();
        }
        endpoint.model = self.model.clone();
        Ok(endpoint)
    }

    fn set_model(&mut self, model: String, cx: &mut Context<Self>) {
        if let Some(p) = self.provider {
            save_setting(&["ai", p.id(), "model"], &model, cx);
        }
        self.model = model;
        self.models_open = false;
        self.error = None;
        cx.notify();
    }

    /// Opens the model list, loading it from the provider the first time.
    fn toggle_models(&mut self, cx: &mut Context<Self>) {
        self.models_open = !self.models_open;
        if self.models_open && !matches!(self.models, Some(Models::Loaded(_) | Models::Loading(_))) {
            match self.endpoint(cx) {
                Ok(endpoint) => {
                    let list = self.backend.models.clone();
                    let task = cx.spawn(async move |this, cx| {
                        let result = cx.background_spawn(async move { list(&endpoint) }).await;
                        this.update(cx, |this, cx| {
                            this.models = Some(match result {
                                Ok(models) => Models::Loaded(models),
                                Err(e) => Models::Failed(e.to_string()),
                            });
                            cx.notify();
                        })
                        .ok();
                    });
                    self.models = Some(Models::Loading(task));
                }
                Err(e) => self.models = Some(Models::Failed(e)),
            }
        }
        cx.notify();
    }

    pub fn new_conversation(&mut self, cx: &mut Context<Self>) {
        self.stop(&StopAi, None, cx);
        self.messages.clear();
        self.error = None;
        cx.notify();
    }

    fn send(&mut self, _: &SendToAi, window: &mut Window, cx: &mut Context<Self>) {
        if self.streaming.is_some() {
            return;
        }
        if self.provider.is_some() && !self.has_key {
            self.save_key(cx);
            if self.has_key {
                self.focus_input(window, cx);
            }
            return;
        }
        let text = self.input.read(cx).text().trim().to_string();
        if text.is_empty() {
            return;
        }
        let endpoint = match self.endpoint(cx) {
            Ok(e) => e,
            Err(e) => {
                self.error = Some(e);
                cx.notify();
                return;
            }
        };
        self.input.update(cx, |i, cx| i.set_text("", cx));
        self.error = None;
        self.messages.push(Message::user(text));
        let history = self.messages.clone();
        self.messages.push(Message::assistant(""));
        let system = Some(cx.settings().ai.system_prompt.clone()).filter(|s| !s.trim().is_empty());
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<String>();
        let chat = self.backend.chat.clone();
        let stop = cancel.clone();
        let reply = cx.background_spawn(async move {
            chat(&endpoint, system.as_deref(), &history, &stop, &mut |piece| {
                let _ = tx.unbounded_send(piece.to_string());
            })
        });
        let task = cx.spawn(async move |this, cx| {
            use futures::StreamExt as _;
            while let Some(piece) = rx.next().await {
                let alive = this.update(cx, |this, cx| {
                    if let Some(last) = this.messages.last_mut() {
                        last.text.push_str(&piece);
                    }
                    this.scroll.scroll_to_bottom();
                    cx.notify();
                });
                if alive.is_err() {
                    return;
                }
            }
            let result = reply.await;
            this.update(cx, |this, cx| this.finish(result, cx)).ok();
        });
        self.streaming = Some(Streaming { cancel, _task: task });
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    fn finish(&mut self, result: Result<String, AiError>, cx: &mut Context<Self>) {
        self.streaming = None;
        match result {
            Ok(_) => {}
            Err(AiError::Cancelled) => {}
            Err(e) => {
                self.error = Some(match e {
                    AiError::RateLimited { retry_after_secs: Some(s), .. } => {
                        tf("ai.rate_limited_for", &[("seconds", &s.to_string())])
                    }
                    other => other.to_string(),
                })
            }
        }
        // A reply that never started is dropped, so the next message isn't sent after an empty turn.
        if self.messages.last().is_some_and(|m| m.role == Role::Assistant && m.text.is_empty()) {
            self.messages.pop();
        }
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    fn stop(&mut self, _: &StopAi, _: Option<&mut Window>, cx: &mut Context<Self>) {
        if let Some(s) = &self.streaming {
            s.cancel.store(true, Ordering::Relaxed);
        }
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn transcript_for_test(&self) -> Vec<(Role, String)> {
        self.messages.iter().map(|m| (m.role, m.text.clone())).collect()
    }
    #[cfg(test)]
    pub(crate) fn error_for_test(&self) -> Option<String> {
        self.error.clone()
    }
    #[cfg(test)]
    pub(crate) fn state_for_test(&self) -> (Option<Provider>, bool, String) {
        (self.provider, self.has_key, self.model.clone())
    }
    #[cfg(test)]
    pub(crate) fn select_for_test(&mut self, provider: Provider, cx: &mut Context<Self>) {
        self.select(provider, true, cx);
    }
    #[cfg(test)]
    pub(crate) fn set_model_for_test(&mut self, model: &str, cx: &mut Context<Self>) {
        self.set_model(model.into(), cx);
    }
    #[cfg(test)]
    pub(crate) fn input_for_test(&self) -> Entity<TextInput> {
        self.input.clone()
    }
    #[cfg(test)]
    pub(crate) fn key_input_for_test(&self) -> Entity<TextInput> {
        self.key_input.clone()
    }
    #[cfg(test)]
    pub(crate) fn models_for_test(&self) -> Option<Result<Vec<String>, String>> {
        match &self.models {
            Some(Models::Loaded(m)) => Some(Ok(m.clone())),
            Some(Models::Failed(e)) => Some(Err(e.clone())),
            _ => None,
        }
    }
    #[cfg(test)]
    pub(crate) fn toggle_models_for_test(&mut self, cx: &mut Context<Self>) {
        self.toggle_models(cx);
    }
    #[cfg(test)]
    pub(crate) fn forget_key_for_test(&mut self, cx: &mut Context<Self>) {
        self.forget_key(cx);
    }
    #[cfg(test)]
    pub(crate) fn streaming_for_test(&self) -> bool {
        self.streaming.is_some()
    }
}

/// Saves one `[ai]` value to the user settings file (nothing in tests) and
/// to the settings in use.
fn save_setting(key: &[&str], value: &str, cx: &mut App) {
    if let Some(path) = crate::user_settings_path() {
        let _ = ember_settings::set_value(&path, key, value);
    }
    cx.update_global::<SettingsState, _>(|s, _| {
        let ai = &mut s.0.ai;
        match key {
            ["ai", "provider"] => ai.provider = value.into(),
            ["ai", id, "model"] => {
                let p = match *id {
                    "anthropic" => &mut ai.anthropic,
                    "openai" => &mut ai.openai,
                    "gemini" => &mut ai.gemini,
                    "openrouter" => &mut ai.openrouter,
                    "ollama" => &mut ai.ollama,
                    _ => return,
                };
                p.model = value.into();
            }
            _ => {}
        }
    });
}

/// A message's text: code fences in monospace on a darker band, the rest as paragraphs.
fn message_body(text: &str, ui: &ember_theme::UiColors, mono: &str) -> gpui::Div {
    let mut parts = Vec::new();
    for (i, chunk) in text.split("```").enumerate() {
        if i % 2 == 1 {
            let code = chunk.split_once('\n').map_or(chunk, |(_, rest)| rest).trim_end();
            parts.push(
                div()
                    .p_2()
                    .rounded_md()
                    .bg(c(ui.surface))
                    .border_1()
                    .border_color(c(ui.border))
                    .text_xs()
                    .font_family(SharedString::from(mono.to_string()))
                    .overflow_x_hidden()
                    .children(code.lines().map(|l| div().whitespace_nowrap().child(l.to_string())))
                    .into_any_element(),
            );
        } else if !chunk.trim().is_empty() {
            parts.push(div().text_sm().child(chunk.trim().to_string()).into_any_element());
        }
    }
    div().flex().flex_col().gap_2().children(parts)
}

impl Render for AiPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = cx.theme().ui.clone();
        let mono = cx.settings().editor.font_family.clone();
        let running = self.streaming.is_some();
        let chip = |id: String, label: String, on: bool| {
            div()
                .id(SharedString::from(id.clone()))
                .debug_selector(move || id.clone())
                .px_2()
                .py_0p5()
                .rounded_md()
                .text_xs()
                .cursor_pointer()
                .when(on, |d| d.bg(c(ui.active)).text_color(c(ui.text)))
                .when(!on, |d| d.text_color(c(ui.text_muted)).hover(|d| d.bg(c(ui.hover))))
                .child(label)
        };
        let link = |id: &'static str, label: SharedString| {
            div().id(id).text_color(c(ui.accent)).cursor_pointer().hover(|d| d.underline()).child(label)
        };
        let providers = Provider::ALL.map(|p| {
            chip(format!("ai-provider-{}", p.id()), p.name().into(), self.provider == Some(p)).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.select(p, true, cx);
                    this.focus_input(window, cx);
                },
            ))
        });
        let ready = self.provider.is_some() && self.has_key;
        let transcript: Vec<gpui::AnyElement> = self
            .messages
            .iter()
            .map(|m| match m.role {
                Role::User => div()
                    .flex()
                    .justify_end()
                    .child(
                        div()
                            .max_w(px(320.))
                            .px_3()
                            .py_2()
                            .rounded_lg()
                            .bg(c(ui.surface_raised))
                            .border_1()
                            .border_color(c(ui.border))
                            .text_sm()
                            .child(m.text.clone()),
                    )
                    .into_any_element(),
                Role::Assistant => message_body(&m.text, &ui, &mono).into_any_element(),
            })
            .collect();
        div()
            .key_context("AiPanel")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::send))
            .on_action(cx.listener(|this, a: &StopAi, _, cx| this.stop(a, None, cx)))
            .size_full()
            .flex()
            .flex_col()
            // Title, model and new conversation.
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .h(px(32.))
                    .flex_none()
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(c(ui.text_muted))
                    .child(svg().path("icons/sparkle.svg").size(px(14.)).text_color(c(ui.accent)))
                    .child(t("ai.title"))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(gpui::FontWeight::NORMAL)
                            .text_color(c(ui.text_disabled))
                            .child(self.model.clone()),
                    )
                    .child(
                        div()
                            .id("ai-new")
                            .px_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|d| d.bg(c(ui.hover)))
                            .tooltip(crate::ui_kit::tooltip(t("ai.new"), None))
                            .child("+")
                            .on_click(cx.listener(|this, _, _, cx| this.new_conversation(cx))),
                    ),
            )
            .child(div().flex().flex_wrap().gap_1().px_3().pb_2().flex_none().children(providers))
            // The key, when the provider needs one and none is stored.
            .when(self.provider.is_some() && !self.has_key, |d| {
                let name = self.provider.map(|p| p.name()).unwrap_or_default();
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .px_3()
                        .pb_2()
                        .flex_none()
                        .text_xs()
                        .text_color(c(ui.text_muted))
                        .child(tf("ai.key_needed", &[("provider", &name)]))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .px_2()
                                        .py_1()
                                        .rounded_md()
                                        .border_1()
                                        .border_color(c(ui.border))
                                        .child(self.key_input.clone()),
                                )
                                .child(
                                    div()
                                        .id("ai-save-key")
                                        .px_2()
                                        .py_1()
                                        .rounded_md()
                                        .cursor_pointer()
                                        .bg(c(ui.accent))
                                        .text_color(c(ui.accent_text))
                                        .child(t("ai.save_key"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.save_key(cx);
                                            if this.has_key {
                                                this.focus_input(window, cx);
                                            }
                                        })),
                                ),
                        )
                        .child(div().text_color(c(ui.text_disabled)).child(t("ai.key_where"))),
                )
            })
            // Model and key actions.
            .when(ready, |d| {
                let needs_key = self.provider.is_some_and(Provider::needs_key);
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .pb_2()
                        .flex_none()
                        .text_xs()
                        .text_color(c(ui.text_muted))
                        .child(
                            div()
                                .id("ai-model")
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .cursor_pointer()
                                .hover(|d| d.text_color(c(ui.text)))
                                .child(if self.model.is_empty() {
                                    t("ai.choose_model").to_string()
                                } else {
                                    tf("ai.model", &[("model", &self.model)])
                                })
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_models(cx))),
                        )
                        .when(needs_key, |d| {
                            d.child(
                                link("ai-forget-key", t("ai.forget_key").into())
                                    .on_click(cx.listener(|this, _, _, cx| this.forget_key(cx))),
                            )
                        }),
                )
            })
            .when(self.models_open, |d| {
                let body: gpui::AnyElement = match &self.models {
                    Some(Models::Loaded(list)) if list.is_empty() => div().child(t("ai.no_models")).into_any_element(),
                    Some(Models::Loaded(list)) => div()
                        .flex()
                        .flex_col()
                        .children(list.iter().take(500).enumerate().map(|(i, m)| {
                            let model = m.clone();
                            div()
                                .id(("ai-model-item", i))
                                .px_2()
                                .py_0p5()
                                .rounded_sm()
                                .truncate()
                                .cursor_pointer()
                                .when(*m == self.model, |d| d.bg(c(ui.active)))
                                .hover(|d| d.bg(c(ui.hover)))
                                .child(m.clone())
                                .on_click(cx.listener(move |this, _, _, cx| this.set_model(model.clone(), cx)))
                        }))
                        .into_any_element(),
                    Some(Models::Failed(e)) => div().text_color(c(ui.error)).child(e.clone()).into_any_element(),
                    _ => div().child(t("ai.loading_models")).into_any_element(),
                };
                d.child(
                    div()
                        .id("ai-models")
                        .mx_3()
                        .mb_2()
                        .p_1()
                        .max_h(px(220.))
                        .overflow_y_scroll()
                        .flex_none()
                        .rounded_md()
                        .border_1()
                        .border_color(c(ui.border))
                        .bg(c(ui.surface))
                        .text_xs()
                        .text_color(c(ui.text_muted))
                        .child(body),
                )
            })
            .child(
                div()
                    .id("ai-transcript")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .px_3()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .when(self.messages.is_empty(), |d| {
                        d.child(div().pt_6().text_sm().text_color(c(ui.text_muted)).child(if self.provider.is_none() {
                            t("ai.intro")
                        } else {
                            t("ai.intro_ready")
                        }))
                    })
                    .children(transcript)
                    .when(running, |d| d.child(div().text_xs().text_color(c(ui.text_muted)).child(t("ai.working"))))
                    .when_some(self.error.clone(), |d, e| {
                        d.child(
                            div()
                                .debug_selector(|| "ai-error".into())
                                .p_2()
                                .rounded_md()
                                .border_1()
                                .border_color(c(ui.error))
                                .text_xs()
                                .text_color(c(ui.error))
                                .child(e),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap_2()
                    .p_2()
                    .flex_none()
                    .border_t_1()
                    .border_color(c(ui.border))
                    .child(div().flex_1().min_w_0().child(self.input.clone()))
                    .child(
                        div()
                            .id("ai-send")
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .text_xs()
                            .cursor_pointer()
                            .bg(c(if running { ui.surface_raised } else { ui.accent }))
                            .text_color(c(if running { ui.text } else { ui.accent_text }))
                            .child(if running { t("ai.stop") } else { t("ai.send") })
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.streaming.is_some() {
                                    this.stop(&StopAi, Some(window), cx)
                                } else {
                                    this.send(&SendToAi, window, cx)
                                }
                            })),
                    ),
            )
    }
}
