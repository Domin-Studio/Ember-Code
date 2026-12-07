//! The Outline section under the Explorer: the active file's symbols from
//! its language server, nested, with the one the cursor is in highlighted.
//! Clicking a symbol selects its name in the editor.

use crate::editor::Editor;
use crate::lsp::{LspStore, Symbol};
use crate::theme::{ActiveTheme, c};
use ember_i18n::t;
use ember_lsp::Encoding;
use ember_lsp::lsp_types::Range;
use gpui::{
    Context, Entity, EntityId, EventEmitter, Render, SharedString, Subscription, Task, UniformListScrollHandle,
    WeakEntity, Window, div, prelude::*, px, svg, uniform_list,
};
use std::path::PathBuf;
use std::time::Duration;

/// Typing pauses this long before the symbols are asked for again.
const REFRESH_DELAY: Duration = Duration::from_millis(400);
/// Height of the section when it is open.
const BODY_HEIGHT: f32 = 240.;
const ROW_HEIGHT: f32 = 22.;

pub enum OutlineEvent {
    /// Select `range` (in the server's `encoding`) in the file at `path`.
    Reveal { path: PathBuf, range: Range, encoding: Encoding },
}

impl EventEmitter<OutlineEvent> for OutlinePanel {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    /// No editor is active.
    NoFile,
    /// No running server lists symbols for the file (yet).
    NoServer,
    Loading,
    Ready,
}

pub struct OutlinePanel {
    lsp: Entity<LspStore>,
    expanded: bool,
    editor: Option<(EntityId, WeakEntity<Editor>, PathBuf)>,
    status: Status,
    symbols: Vec<Symbol>,
    encoding: Encoding,
    /// The cursor's line, and the innermost symbol containing it.
    cursor_line: usize,
    current: Option<usize>,
    task: Option<Task<()>>,
    scroll: UniformListScrollHandle,
    _lsp_changed: Subscription,
}

impl OutlinePanel {
    pub fn new(lsp: Entity<LspStore>, cx: &mut Context<Self>) -> Self {
        // A server that was still starting may be ready now.
        let lsp_changed = cx.observe(&lsp, |this, _, cx| {
            if this.status == Status::NoServer && this.expanded && this.editor.is_some() {
                this.fetch(cx);
            }
        });
        Self {
            lsp,
            expanded: true,
            editor: None,
            status: Status::NoFile,
            symbols: Vec::new(),
            encoding: Encoding::Utf16,
            cursor_line: 0,
            current: None,
            task: None,
            scroll: UniformListScrollHandle::new(),
            _lsp_changed: lsp_changed,
        }
    }

    /// Follows the active editor (None: no file is open).
    pub fn set_editor(&mut self, editor: Option<&Entity<Editor>>, cx: &mut Context<Self>) {
        let target = editor.and_then(|e| {
            let r = e.read(cx);
            r.path().map(|p| {
                (
                    e.entity_id(),
                    e.downgrade(),
                    p.to_path_buf(),
                    r.state.buffer.char_to_line(r.state.selections().primary().head),
                )
            })
        });
        let same = match (&self.editor, &target) {
            (Some((a, _, pa)), Some((b, _, pb, _))) => a == b && pa == pb,
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        self.symbols.clear();
        self.current = None;
        self.task = None;
        match target {
            Some((id, weak, path, line)) => {
                self.editor = Some((id, weak, path));
                self.cursor_line = line;
                self.fetch(cx);
            }
            None => {
                self.editor = None;
                self.status = Status::NoFile;
            }
        }
        cx.notify();
    }

    pub fn editor_id(&self) -> Option<EntityId> {
        self.editor.as_ref().map(|(id, _, _)| *id)
    }

    /// The followed editor's text changed: ask again once typing pauses.
    pub fn edited(&mut self, cx: &mut Context<Self>) {
        if !self.expanded || self.editor.is_none() {
            return;
        }
        self.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REFRESH_DELAY).await;
            this.update(cx, |this, cx| this.fetch(cx)).ok();
        }));
    }

    /// The followed editor's cursor moved to `line`.
    pub fn cursor_moved(&mut self, line: usize, cx: &mut Context<Self>) {
        self.cursor_line = line;
        let before = self.current;
        self.update_current();
        if self.current != before {
            if let Some(ix) = self.current {
                self.scroll.scroll_to_item(ix, gpui::ScrollStrategy::Center);
            }
            cx.notify();
        }
    }

    fn fetch(&mut self, cx: &mut Context<Self>) {
        let Some((_, _, path)) = self.editor.clone() else { return };
        let request = self.lsp.update(cx, |l, cx| l.symbols_request(&path, cx));
        let Some((request, encoding)) = request else {
            self.status = Status::NoServer;
            cx.notify();
            return;
        };
        if self.symbols.is_empty() {
            self.status = Status::Loading;
        }
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |this, cx| {
                // The editor may have changed while the server worked.
                if this.editor.as_ref().is_none_or(|(_, _, p)| *p != path) {
                    return;
                }
                if let Ok(symbols) = result {
                    this.symbols = symbols;
                    this.encoding = encoding;
                }
                this.status = Status::Ready;
                this.update_current();
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// The innermost (last listed, as symbols come in document order with
    /// children after their parent) symbol whose body holds the cursor.
    fn update_current(&mut self) {
        let line = self.cursor_line as u32;
        self.current = self.symbols.iter().rposition(|s| s.full.start.line <= line && line <= s.full.end.line);
    }

    fn toggle(&mut self, cx: &mut Context<Self>) {
        self.expanded = !self.expanded;
        if self.expanded && self.editor.is_some() {
            self.fetch(cx);
        }
        cx.notify();
    }

    fn reveal(&mut self, ix: usize, cx: &mut Context<Self>) {
        let (Some(symbol), Some((_, _, path))) = (self.symbols.get(ix), &self.editor) else { return };
        cx.emit(OutlineEvent::Reveal { path: path.clone(), range: symbol.range, encoding: self.encoding });
    }

    #[cfg(test)]
    pub(crate) fn rows_for_test(&self) -> Vec<String> {
        self.symbols.iter().map(|s| format!("{}{}", "  ".repeat(s.depth), s.name)).collect()
    }

    #[cfg(test)]
    pub(crate) fn current_for_test(&self) -> Option<String> {
        self.current.map(|ix| self.symbols[ix].name.clone())
    }

    #[cfg(test)]
    pub(crate) fn reveal_for_test(&mut self, name: &str, cx: &mut Context<Self>) {
        if let Some(ix) = self.symbols.iter().position(|s| s.name == name) {
            self.reveal(ix, cx);
        }
    }

    #[cfg(test)]
    pub(crate) fn toggle_for_test(&mut self, cx: &mut Context<Self>) {
        self.toggle(cx);
    }

    fn render_row(&self, ix: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let ui = cx.theme().ui.clone();
        let s = &self.symbols[ix];
        let current = self.current == Some(ix);
        div()
            .id(("outline-row", ix))
            .w_full()
            .flex()
            .items_center()
            .gap_1p5()
            .h(px(ROW_HEIGHT))
            .pl(px(12. + s.depth.min(8) as f32 * 12.))
            .pr_2()
            .text_sm()
            .cursor_pointer()
            .when(current, |d| d.bg(c(ui.list_selected)))
            .hover(|d| d.bg(c(ui.hover)))
            .on_click(cx.listener(move |this, _, _, cx| this.reveal(ix, cx)))
            .child(div().flex_none().text_xs().text_color(c(ui.accent)).child(kind_letter(s.kind)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_color(c(ui.text))
                    .child(SharedString::from(s.name.clone())),
            )
            .child(div().flex_none().text_xs().text_color(c(ui.text_muted)).child(s.kind))
            .into_any_element()
    }
}

/// One letter for a symbol kind, shown before its name.
fn kind_letter(kind: &str) -> &'static str {
    match kind {
        "function" | "method" | "constructor" => "ƒ",
        "class" | "struct" | "interface" | "enum" | "type" => "T",
        "module" | "file" => "M",
        "field" | "property" | "variable" | "constant" => "•",
        _ => "·",
    }
}

impl Render for OutlinePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = cx.theme().ui.clone();
        let message = match self.status {
            Status::NoFile => Some(t("outline.no_file")),
            Status::NoServer => Some(t("lsp.no_symbols")),
            Status::Loading => Some(t("outline.loading")),
            Status::Ready if self.symbols.is_empty() => Some(t("outline.empty")),
            Status::Ready => None,
        };
        let chevron = if self.expanded { "icons/chevron-down.svg" } else { "icons/chevron-right.svg" };
        div()
            .id("outline")
            .flex()
            .flex_col()
            .flex_none()
            .border_t_1()
            .border_color(c(ui.border))
            .child(
                div()
                    .id("outline-header")
                    .flex()
                    .items_center()
                    .gap_1()
                    .h(px(26.))
                    .px_2()
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(c(ui.text_muted))
                    .cursor_pointer()
                    .hover(|d| d.bg(c(ui.hover)))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle(cx)))
                    .child(svg().path(chevron).size(px(12.)).text_color(c(ui.text_muted)))
                    .child(t("outline.title").to_uppercase()),
            )
            .when(self.expanded, |d| {
                d.child(div().h(px(BODY_HEIGHT)).map(|body| {
                    match message {
                        Some(m) => body.px_4().py_2().text_xs().text_color(c(ui.text_muted)).child(m),
                        None => body.child(
                            uniform_list(
                                "outline-rows",
                                self.symbols.len(),
                                cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                                    range.map(|ix| this.render_row(ix, cx)).collect()
                                }),
                            )
                            .track_scroll(self.scroll.clone())
                            .size_full(),
                        ),
                    }
                }))
            })
    }
}
