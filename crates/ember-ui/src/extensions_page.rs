//! The Extensions page (Ctrl+Shift+X): installed plugins (uninstall) and the
//! marketplace from the registry (install / update). The registry is only
//! downloaded when this page opens.

use crate::input::{InputEvent, TextInput};
use crate::marketplace::{self, Entry, Index};
use crate::plugins::PluginStore;
use crate::theme::{ActiveTheme, c};
use ember_i18n::{t, tf};
use gpui::{
    App, AppContext, Context, ElementId, Entity, FocusHandle, Focusable, PromptLevel, SharedString, Subscription,
    Window, div, prelude::*, px, svg,
};

enum Registry {
    Loading,
    Ready {
        index: Index,
        cached: bool,
    },
    #[cfg_attr(test, allow(dead_code))] // tests never download the registry
    Failed(String),
}

pub struct ExtensionsPage {
    store: Entity<PluginStore>,
    search: Entity<TextInput>,
    registry: Registry,
    focus_handle: FocusHandle,
    _subs: Vec<Subscription>,
}

#[cfg(test)]
thread_local! {
    /// Tests provide the registry here; without one the list is empty (never the network).
    pub(crate) static TEST_REGISTRY: std::cell::RefCell<Option<Index>> = const { std::cell::RefCell::new(None) };
}

impl Focusable for ExtensionsPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ExtensionsPage {
    pub fn new(store: Entity<PluginStore>, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new(t("ext.search"), cx));
        let subs = vec![
            cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.observe(&store, |_, _, cx| cx.notify()),
        ];
        let mut page =
            Self { store, search, registry: Registry::Loading, focus_handle: cx.focus_handle(), _subs: subs };
        page.refresh(cx);
        page
    }

    pub fn focus_search(&self, window: &mut Window, cx: &App) {
        window.focus(&self.search.focus_handle(cx));
    }

    /// (Re)loads the registry in the background.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.registry = Registry::Loading;
        #[cfg(test)]
        {
            let index =
                TEST_REGISTRY.with(|r| r.borrow().clone()).unwrap_or(Index { schema_version: 1, plugins: Vec::new() });
            self.registry = Registry::Ready { index, cached: false };
        }
        #[cfg(not(test))]
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { marketplace::fetch() }).await;
            this.update(cx, |this, cx| {
                this.registry = match result {
                    Ok((index, cached)) => Registry::Ready { index, cached },
                    Err(e) => Registry::Failed(e),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn matches(&self, texts: &[&str], cx: &App) -> bool {
        let q = self.search.read(cx).text().trim().to_lowercase();
        q.is_empty() || texts.iter().any(|t| t.to_lowercase().contains(&q))
    }

    #[cfg(test)]
    pub(crate) fn counts_for_test(&self, cx: &App) -> (usize, usize) {
        let installed = self.store.read(cx).installed_plugins().len();
        let available = match &self.registry {
            Registry::Ready { index, .. } => index.plugins.len(),
            _ => 0,
        };
        (installed, available)
    }

    #[cfg(test)]
    pub(crate) fn install_for_test(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Registry::Ready { index, .. } = &self.registry
            && let Some(v) = index.plugins.iter().find(|e| e.id == id).and_then(Entry::latest).cloned()
        {
            self.store.update(cx, |s, cx| s.install_from_registry(v, cx));
        }
    }

    fn uninstall(&mut self, id: String, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let answer = window.prompt(
            PromptLevel::Warning,
            &tf("ext.uninstall_confirm", &[("name", &name)]),
            Some(t("ext.uninstall_detail")),
            &[t("ext.uninstall"), t("common.cancel")],
            cx,
        );
        let store = self.store.clone();
        cx.spawn(async move |_, cx| {
            if answer.await == Ok(0) {
                store.update(cx, |s, cx| s.uninstall(&id, cx)).ok();
            }
        })
        .detach();
    }

    fn card(&self, id: &str, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let ui = cx.theme().ui.clone();
        div()
            .id(ElementId::from(SharedString::from(format!("ext-{id}"))))
            .flex()
            .items_start()
            .justify_between()
            .gap_4()
            .p_3()
            .mb_2()
            .rounded_md()
            .border_1()
            .border_color(c(ui.border))
            .bg(c(ui.surface))
    }

    fn badge(text: &str, color: ember_theme::Color, cx: &App) -> gpui::Div {
        let ui = cx.theme().ui.clone();
        div()
            .px_1p5()
            .rounded_sm()
            .text_xs()
            .bg(c(color.with_alpha(0x2a)))
            .text_color(c(ui.text))
            .child(text.to_string())
    }

    fn button(id: String, label: String, primary: bool, cx: &App) -> gpui::Stateful<gpui::Div> {
        let ui = cx.theme().ui.clone();
        div()
            .id(ElementId::from(SharedString::from(id)))
            .flex_none()
            .px_3()
            .py_1()
            .rounded_md()
            .text_sm()
            .cursor_pointer()
            .when(primary, |d| d.bg(c(ui.accent)).text_color(c(ui.accent_text)))
            .when(!primary, |d| d.border_1().border_color(c(ui.border)).hover(|s| s.bg(c(ui.hover))))
            .child(label)
    }

    fn installed_section(&self, cx: &mut Context<Self>) -> gpui::Div {
        let ui = cx.theme().ui.clone();
        let list: Vec<_> = self
            .store
            .read(cx)
            .installed_plugins()
            .into_iter()
            .filter(|(m, _)| self.matches(&[&m.name, &m.id, &m.description], cx))
            .collect();
        let mut section = div().flex().flex_col().child(heading(t("ext.installed")));
        if list.is_empty() {
            return section.child(div().text_sm().text_color(c(ui.text_muted)).pb_2().child(t("ext.none_installed")));
        }
        for (m, running) in list {
            let (id, name) = (m.id.clone(), m.name.clone());
            let permissions = m.permission_descriptions().join(" · ");
            section = section.child(
                self.card(&m.id, cx)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(m.name.clone()))
                                    .child(div().text_xs().text_color(c(ui.text_muted)).child(m.version.clone()))
                                    .when(running, |d| d.child(Self::badge(t("ext.running"), ui.success, cx))),
                            )
                            .child(div().text_sm().child(m.description.clone()))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(c(ui.text_muted))
                                    .child(format!("{} · {}", m.publisher, m.id)),
                            )
                            .when(!permissions.is_empty(), |d| {
                                d.child(
                                    div()
                                        .text_xs()
                                        .text_color(c(ui.text_muted))
                                        .child(format!("{} {permissions}", t("ext.permissions"))),
                                )
                            }),
                    )
                    .child(Self::button(format!("ext-uninstall-{id}"), t("ext.uninstall").into(), false, cx).on_click(
                        cx.listener(move |this, _, window, cx| this.uninstall(id.clone(), name.clone(), window, cx)),
                    )),
            );
        }
        section
    }

    fn marketplace_section(&self, cx: &mut Context<Self>) -> gpui::Div {
        let ui = cx.theme().ui.clone();
        let mut section = div().flex().flex_col().child(heading(t("ext.marketplace")));
        let muted = |text: String| div().text_sm().text_color(c(ui.text_muted)).pb_2().child(text);
        let (index, cached) = match &self.registry {
            Registry::Loading => return section.child(muted(t("ext.loading").into())),
            Registry::Failed(e) => return section.child(muted(tf("ext.failed", &[("error", e)]))),
            Registry::Ready { index, cached } => (index.clone(), *cached),
        };
        if cached {
            section = section.child(muted(t("ext.cached").into()));
        }
        if index.plugins.is_empty() {
            return section.child(muted(t("ext.empty").into()));
        }
        let installed: Vec<(String, String)> =
            self.store.read(cx).installed_plugins().into_iter().map(|(m, _)| (m.id, m.version)).collect();
        let entries: Vec<Entry> =
            index.plugins.iter().filter(|e| self.matches(&[&e.name, &e.id, &e.description], cx)).cloned().collect();
        for entry in &entries {
            let Some(latest) = entry.latest().cloned() else { continue };
            let have = installed.iter().find(|(id, _)| *id == entry.id).map(|(_, v)| v.clone());
            let trust_color = if entry.trust == "official" { ui.accent } else { ui.info };
            let action: gpui::AnyElement = match &have {
                Some(v) if marketplace::is_newer(&latest.version, v) => {
                    let ver = latest.clone();
                    Self::button(
                        format!("ext-update-{}", entry.id),
                        tf("ext.update", &[("version", &latest.version)]),
                        true,
                        cx,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let v = ver.clone();
                        this.store.update(cx, |s, cx| s.install_from_registry(v, cx))
                    }))
                    .into_any_element()
                }
                Some(_) => Self::badge(t("ext.installed_badge"), ui.success, cx).into_any_element(),
                None => {
                    let ver = latest.clone();
                    Self::button(format!("ext-install-{}", entry.id), t("ext.install").into(), true, cx)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let v = ver.clone();
                            this.store.update(cx, |s, cx| s.install_from_registry(v, cx))
                        }))
                        .into_any_element()
                }
            };
            section = section.child(
                self.card(&entry.id, cx)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(entry.name.clone()))
                                    .child(div().text_xs().text_color(c(ui.text_muted)).child(latest.version.clone()))
                                    .child(Self::badge(
                                        ember_i18n::t(&format!("ext.trust.{}", entry.trust)),
                                        trust_color,
                                        cx,
                                    )),
                            )
                            .child(div().text_sm().child(entry.description.clone()))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(c(ui.text_muted))
                                    .child(format!("{} · {}", entry.publisher, entry.id)),
                            )
                            .when(!latest.permissions.is_empty(), |d| {
                                d.child(div().text_xs().text_color(c(ui.text_muted)).child(format!(
                                    "{} {}",
                                    t("ext.permissions"),
                                    latest.permissions.join(", ")
                                )))
                            }),
                    )
                    .child(action),
            );
        }
        section
    }
}

fn heading(text: &str) -> gpui::Div {
    div().pt_5().pb_2().text_lg().font_weight(gpui::FontWeight::SEMIBOLD).child(text.to_string())
}

impl Render for ExtensionsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = cx.theme().ui.clone();
        let bg = cx.theme().editor.background;
        div()
            .key_context("ExtensionsPage")
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            .bg(c(bg))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .px_6()
                    .pt_5()
                    .pb_3()
                    .border_b_1()
                    .border_color(c(ui.border))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(svg().path("icons/extensions.svg").size(px(20.)).text_color(c(ui.accent)))
                                    .child(
                                        div().text_xl().font_weight(gpui::FontWeight::SEMIBOLD).child(t("ext.title")),
                                    ),
                            )
                            .child(
                                div()
                                    .id("ext-refresh")
                                    .text_sm()
                                    .text_color(c(ui.accent))
                                    .cursor_pointer()
                                    .hover(|d| d.underline())
                                    .child(t("ext.refresh"))
                                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                            ),
                    )
                    .child(div().w_full().max_w(px(520.)).child(self.search.clone())),
            )
            .child(
                div().id("ext-scroll").flex_1().min_h_0().overflow_y_scroll().flex().justify_center().child(
                    div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .max_w(px(820.))
                        .px_6()
                        .pb_8()
                        .child(self.installed_section(cx))
                        .child(self.marketplace_section(cx)),
                ),
            )
    }
}
