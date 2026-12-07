//! Language-server features inside the editor view: diagnostics, hover,
//! go to definition, completion and formatting. The editor only asks (via
//! events) and displays; `crate::lsp::LspStore` talks to the servers.

use super::{Editor, EditorEvent};
use crate::theme::{ActiveTheme, c};
use gpui::{
    AnyElement, Context, Corner, HighlightStyle, IntoElement, MouseMoveEvent, Pixels, Point, SharedString, StyledText,
    Window, actions, anchored, deferred, div, point, prelude::*, px,
};
use std::ops::Range;
use std::time::Duration;

actions!(
    editor,
    [
        GoToDefinition,
        TriggerCompletion,
        FormatDocument,
        CompletionNext,
        CompletionPrev,
        CompletionAccept,
        CompletionDismiss,
        FindReferences,
        RenameSymbol,
        QuickFix,
        TriggerParameterHints,
        SignatureDismiss
    ]
);

/// A function signature shown while typing its arguments.
pub(super) struct SignatureView {
    pub(super) label: String,
    /// Byte range of the current parameter in `label`.
    pub(super) active: Option<Range<usize>>,
    /// Where it was requested; moving before it (or off its line) hides it.
    pub(super) anchor: usize,
}

/// How long the mouse must rest before a hover is requested.
const HOVER_DELAY: Duration = Duration::from_millis(500);
const MAX_VISIBLE_COMPLETIONS: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
    Info,
}

/// A range the language server classified (semantic tokens), with the
/// highlight name it is drawn with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SemanticSpan {
    /// Char range in the buffer.
    pub range: Range<usize>,
    pub name: &'static str,
}

/// A language-server hint shown inside the text (a parameter name, an
/// inferred type). It is not part of the buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlayHint {
    /// Char offset in the buffer the hint is drawn before.
    pub pos: usize,
    /// The text drawn, padding included.
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagnosticMark {
    /// Char range in the buffer.
    pub range: Range<usize>,
    pub severity: Severity,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletionEntry {
    pub label: String,
    pub detail: Option<String>,
    /// Text inserted on accept (snippet syntax already removed).
    pub insert: String,
    /// The snippet it came from, for tab stops after inserting.
    pub snippet: Option<String>,
}

pub(super) struct CompletionMenu {
    items: Vec<CompletionEntry>,
    /// Where the word being completed starts.
    start: usize,
    shown: Vec<usize>,
    selected: usize,
}

pub(super) struct Hover {
    pub text: String,
    pub anchor: Point<Pixels>,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Removes LSP snippet syntax (`${1:name}` → `name`, `$0` → ``), keeping escaped characters.
pub fn strip_snippet(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => {
                if let Some(next) = chars.next() {
                    out.push(next);
                }
            }
            '$' => match chars.peek() {
                Some('{') => {
                    chars.next();
                    // ${N:default} or ${N|a,b|} or ${N}
                    let mut inner = String::new();
                    let mut depth = 1;
                    for c2 in chars.by_ref() {
                        match c2 {
                            '{' => depth += 1,
                            '}' => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        }
                        inner.push(c2);
                    }
                    let body = inner.trim_start_matches(|c: char| c.is_ascii_digit());
                    if let Some(default) = body.strip_prefix(':') {
                        out.push_str(&strip_snippet(default));
                    } else if let Some(choice) = body.strip_prefix('|') {
                        out.push_str(choice.trim_end_matches('|').split(',').next().unwrap_or(""));
                    }
                }
                Some(d) if d.is_ascii_digit() => {
                    while chars.peek().is_some_and(char::is_ascii_digit) {
                        chars.next();
                    }
                }
                _ => out.push('$'),
            },
            _ => out.push(ch),
        }
    }
    out
}

impl Editor {
    // ------------------------------------------------------------ diagnostics

    pub fn set_diagnostics(&mut self, mut marks: Vec<DiagnosticMark>, cx: &mut Context<Self>) {
        marks.sort_by_key(|m| (m.range.start, m.severity));
        self.diagnostics = marks;
        cx.notify();
    }

    /// Replaces the semantic highlighting (computed for the current text).
    pub fn set_semantic_spans(&mut self, mut spans: Vec<SemanticSpan>, cx: &mut Context<Self>) {
        spans.sort_by_key(|s| s.range.start);
        if !spans.is_empty() {
            // They follow edits (see `map_semantic_spans`) until new ones arrive.
            self.state.buffer.set_track_changes(true);
        }
        if spans != self.semantic {
            self.semantic = spans;
            cx.notify();
        }
    }

    /// Replaces the inlay hints (computed for the current text).
    pub fn set_inlay_hints(&mut self, mut hints: Vec<InlayHint>, cx: &mut Context<Self>) {
        hints.sort_by_key(|h| h.pos);
        if !hints.is_empty() {
            // Hints follow edits (see `map_inlay_hints`) until new ones arrive.
            self.state.buffer.set_track_changes(true);
        }
        if hints != self.inlay_hints {
            self.inlay_hints = hints;
            cx.notify();
        }
    }

    /// Moves the spans with the text around them; text typed at either
    /// end stays outside a span, text typed inside widens it.
    pub(super) fn map_semantic_spans(&mut self, changes: &[ember_text::Transaction]) {
        for tx in changes {
            for s in &mut self.semantic {
                let start = tx.map_pos(s.range.start, ember_text::Assoc::After);
                let end = tx.map_pos(s.range.end, ember_text::Assoc::Before).max(start);
                s.range = start..end;
            }
        }
        self.semantic.retain(|s| !s.range.is_empty());
    }

    #[cfg(test)]
    pub(crate) fn semantic_spans_for_test(&self) -> &[SemanticSpan] {
        &self.semantic
    }

    /// Moves the hints with text inserted or deleted before them.
    pub(super) fn map_inlay_hints(&mut self, changes: &[ember_text::Transaction]) {
        for tx in changes {
            for h in &mut self.inlay_hints {
                h.pos = tx.map_pos(h.pos, ember_text::Assoc::After);
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn inlay_hints_for_test(&self) -> &[InlayHint] {
        &self.inlay_hints
    }

    #[cfg(test)]
    pub(crate) fn diagnostics_for_test(&self) -> &[DiagnosticMark] {
        &self.diagnostics
    }

    // ------------------------------------------------------------ hover

    /// Shows `text` (plus any diagnostics at `offset`) near `offset`.
    pub fn show_hover(&mut self, text: String, offset: usize, cx: &mut Context<Self>) {
        let mut parts: Vec<String> = self
            .diagnostics
            .iter()
            .filter(|d| d.range.start <= offset && offset <= d.range.end.max(d.range.start + 1))
            .map(|d| d.message.clone())
            .collect();
        if !text.trim().is_empty() {
            parts.push(text.trim().to_string());
        }
        let Some(anchor) = self.point_for_offset(offset) else { return };
        self.hover = (!parts.is_empty()).then(|| Hover { text: parts.join("\n\n"), anchor });
        cx.notify();
    }

    pub(super) fn hide_hover(&mut self, cx: &mut Context<Self>) {
        self.hover_task = None;
        if self.hover.take().is_some() {
            cx.notify();
        }
    }

    /// Called on mouse move: (re)starts the hover timer for the char under the mouse.
    pub(super) fn track_hover(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(pos) = self.offset_for_point(ev.position) else { return };
        if self.hover_pos == Some(pos) {
            return;
        }
        self.hover_pos = Some(pos);
        if self.hover.is_some() {
            self.hover = None;
            cx.notify();
        }
        self.hover_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HOVER_DELAY).await;
            this.update(cx, |e, cx| {
                if e.hover_pos == Some(pos) {
                    cx.emit(EditorEvent::Hover(pos));
                    // Diagnostics alone can be shown without waiting for a server.
                    if e.diagnostics.iter().any(|d| d.range.start <= pos && pos <= d.range.end) {
                        e.show_hover(String::new(), pos, cx);
                    }
                }
            })
            .ok();
        }));
    }

    /// Screen position just below the char at `offset`, if it's visible.
    pub(super) fn point_for_offset(&self, offset: usize) -> Option<Point<Pixels>> {
        let (line, col) = self.state.buffer.line_col(offset);
        let l = self.layout.as_ref()?;
        let d = l.lines.iter().filter(|d| d.line == line).find(|d| d.contains(col))?;
        let y = l.bounds.top() + px((d.row + 1) as f32 * f32::from(l.line_height) - self.scroll.y);
        Some(point(l.text_x + d.x_for_col(col), y))
    }

    // ------------------------------------------------------------ definition & format

    pub(super) fn go_to_definition(&mut self, _: &GoToDefinition, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(EditorEvent::GoToDefinition(self.state.selections().primary().head));
    }

    pub(super) fn format_document(&mut self, _: &FormatDocument, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(EditorEvent::Format);
    }

    pub(super) fn find_references(&mut self, _: &FindReferences, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(EditorEvent::References(self.state.selections().primary().head));
    }

    pub(super) fn rename_symbol(&mut self, _: &RenameSymbol, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(EditorEvent::Rename(self.state.selections().primary().head));
    }

    pub(super) fn quick_fix(&mut self, _: &QuickFix, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(EditorEvent::CodeActions);
    }

    pub(super) fn trigger_parameter_hints(
        &mut self,
        _: &TriggerParameterHints,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.emit(EditorEvent::SignatureHelp(self.state.selections().primary().head));
    }

    /// Escape: closes the completion list first, then the signature.
    pub(super) fn signature_dismiss(&mut self, _: &SignatureDismiss, _: &mut Window, cx: &mut Context<Self>) {
        if self.completion.is_some() {
            self.completion = None;
        } else {
            self.signature = None;
        }
        cx.notify();
    }

    /// Characters after which the language server offers signature help.
    pub fn set_signature_triggers(&mut self, triggers: Vec<String>) {
        self.signature_triggers = triggers;
    }

    pub fn show_signature(
        &mut self,
        label: String,
        active: Option<Range<usize>>,
        offset: usize,
        cx: &mut Context<Self>,
    ) {
        let anchor = self.signature.as_ref().map_or(offset, |s| s.anchor.min(offset));
        self.signature = Some(SignatureView { label, active, anchor });
        cx.notify();
    }

    pub fn hide_signature(&mut self, cx: &mut Context<Self>) {
        if self.signature.take().is_some() {
            cx.notify();
        }
    }

    /// Hides the signature once the cursor leaves the call's line or moves before it.
    pub(super) fn check_signature(&mut self) {
        if let Some(s) = &self.signature {
            let head = self.state.selections().primary().head;
            let b = &self.state.buffer;
            if head < s.anchor || b.char_to_line(head) != b.char_to_line(s.anchor.min(b.len_chars())) {
                self.signature = None;
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn signature_for_test(&self) -> Option<(String, Option<String>)> {
        self.signature.as_ref().map(|s| (s.label.clone(), s.active.clone().map(|r| s.label[r].to_string())))
    }

    /// Applies server edits (char ranges, non-overlapping) as one undo step.
    pub fn apply_edits(&mut self, edits: Vec<(Range<usize>, String)>, cx: &mut Context<Self>) -> usize {
        self.replace_ranges(edits, cx)
    }

    // ------------------------------------------------------------ completion

    pub(super) fn word_start(&self, pos: usize) -> usize {
        let mut start = pos;
        while start > 0 && self.state.buffer.char_at(start - 1).is_some_and(is_word) {
            start -= 1;
        }
        start
    }

    pub(super) fn trigger_completion(&mut self, _: &TriggerCompletion, _: &mut Window, cx: &mut Context<Self>) {
        // Plugin snippets at once; the language server's results join them.
        let snippets = self.plugin_snippet_entries(None, cx);
        if !snippets.is_empty() {
            self.show_completions(Vec::new(), cx);
        }
        cx.emit(EditorEvent::Complete(self.state.selections().primary().head));
    }

    /// Plugin snippets for this file's language, as completion entries
    /// (those whose prefix starts with `typed`, when given).
    pub(super) fn plugin_snippet_entries(&self, typed: Option<&str>, cx: &gpui::App) -> Vec<CompletionEntry> {
        let Some(all) = cx.try_global::<super::snippet::PluginSnippets>() else { return Vec::new() };
        let Some(defs) = all.0.get(self.language.id) else { return Vec::new() };
        defs.iter()
            .filter(|d| typed.is_none_or(|t| d.prefix.starts_with(t)))
            .map(|d| CompletionEntry {
                label: d.prefix.clone(),
                detail: Some(format!("{} ⧉", d.description)),
                insert: strip_snippet(&d.body),
                snippet: Some(d.body.clone()),
            })
            .collect()
    }

    /// Typing a word that starts a plugin snippet's prefix offers it.
    pub(super) fn suggest_snippets(&mut self, cx: &mut Context<Self>) {
        if self.completion.is_some() || self.state.selections().len() != 1 {
            return;
        }
        let cursor = self.state.selections().primary().head;
        let start = self.word_start(cursor);
        if cursor < start + 2 {
            return;
        }
        let word = self.state.buffer.slice(start..cursor).to_string();
        if !self.plugin_snippet_entries(Some(&word), cx).is_empty() {
            self.show_completions(Vec::new(), cx);
        }
    }

    /// Shows completion results for the word at the cursor, with the plugin
    /// snippets for the language.
    pub fn show_completions(&mut self, mut items: Vec<CompletionEntry>, cx: &mut Context<Self>) {
        let cursor = self.state.selections().primary().head;
        let start = self.word_start(cursor);
        items.extend(self.plugin_snippet_entries(None, cx));
        self.completion = Some(CompletionMenu { items, start, shown: Vec::new(), selected: 0 });
        self.refilter_completions();
        cx.notify();
    }

    /// Filters by the typed prefix; closes the menu when the cursor leaves the word.
    pub(super) fn refilter_completions(&mut self) {
        let cursor = self.state.selections().primary().head;
        let Some(menu) = &mut self.completion else { return };
        let same_word = cursor >= menu.start
            && self.state.buffer.slice(menu.start..cursor).chars().all(is_word)
            && self.state.selections().len() == 1;
        if !same_word {
            self.completion = None;
            return;
        }
        let prefix: String = self.state.buffer.slice(menu.start..cursor).to_string();
        let mut scored: Vec<(i64, usize)> = menu
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| {
                if prefix.is_empty() {
                    return Some((0, i));
                }
                ember_core::fuzzy::fuzzy_match(&prefix, &item.label).map(|m| (m.score, i))
            })
            .collect();
        scored.sort_by_key(|&(score, i)| (std::cmp::Reverse(score), i));
        menu.shown = scored.into_iter().map(|(_, i)| i).collect();
        menu.selected = 0;
        if menu.shown.is_empty() {
            self.completion = None;
        }
    }

    pub(super) fn completion_next(&mut self, _: &CompletionNext, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(m) = &mut self.completion {
            m.selected = (m.selected + 1) % m.shown.len().max(1);
            cx.notify();
        }
    }

    pub(super) fn completion_prev(&mut self, _: &CompletionPrev, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(m) = &mut self.completion {
            let n = m.shown.len().max(1);
            m.selected = (m.selected + n - 1) % n;
            cx.notify();
        }
    }

    pub(super) fn completion_dismiss(&mut self, _: &CompletionDismiss, _: &mut Window, cx: &mut Context<Self>) {
        self.completion = None;
        cx.notify();
    }

    pub(super) fn completion_accept(&mut self, _: &CompletionAccept, _: &mut Window, cx: &mut Context<Self>) {
        self.accept_completion(None, cx);
    }

    fn accept_completion(&mut self, ix: Option<usize>, cx: &mut Context<Self>) {
        let Some(menu) = self.completion.take() else { return };
        let Some(&item_ix) = menu.shown.get(ix.unwrap_or(menu.selected)) else { return };
        let item = menu.items[item_ix].clone();
        let cursor = self.state.selections().primary().head;
        if let Some(body) = item.snippet {
            self.insert_snippet(menu.start..cursor, &body, cx);
            return;
        }
        let n = item.insert.chars().count();
        self.replace_ranges(vec![(menu.start..cursor, item.insert)], cx);
        self.state.select_range(menu.start + n..menu.start + n);
        self.changed(cx);
    }

    pub(super) fn completion_visible(&self) -> bool {
        self.completion.is_some()
    }

    #[cfg(test)]
    pub(crate) fn completion_labels_for_test(&self) -> Vec<String> {
        self.completion
            .as_ref()
            .map(|m| m.shown.iter().map(|&i| m.items[i].label.clone()).collect())
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub(crate) fn hover_text_for_test(&self) -> Option<String> {
        self.hover.as_ref().map(|h| h.text.clone())
    }

    // ------------------------------------------------------------ popups

    pub(super) fn render_popups(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let ui = cx.theme().ui.clone();
        let font = cx.settings().editor.font_family.clone();
        let mut out = Vec::new();
        // Signature help sits just above the cursor's line.
        if let Some(sig) = &self.signature
            && let Some(below) = self.point_for_offset(self.state.selections().primary().head)
        {
            let lh = self.layout.as_ref().map_or(px(20.), |l| l.line_height);
            let at = point(below.x, below.y - lh - px(2.));
            let highlights = sig.active.clone().map(|r| {
                (
                    r,
                    HighlightStyle {
                        color: Some(c(ui.accent).into()),
                        font_weight: Some(gpui::FontWeight::BOLD),
                        ..Default::default()
                    },
                )
            });
            out.push(
                deferred(
                    anchored().position(at).anchor(Corner::BottomLeft).snap_to_window().child(crate::ui_kit::appear(
                        div()
                            .id("signature")
                            .occlude()
                            .max_w(px(640.))
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .bg(c(ui.surface_raised))
                            .border_1()
                            .border_color(c(ui.border))
                            .shadow_md()
                            .text_sm()
                            .font_family(SharedString::from(font.clone()))
                            .text_color(c(ui.text))
                            .child(StyledText::new(SharedString::from(sig.label.clone())).with_highlights(highlights)),
                        ("signature-in", sig.anchor),
                    )),
                )
                .with_priority(2)
                .into_any_element(),
            );
        }
        if let Some(h) = &self.hover {
            out.push(
                deferred(
                    anchored().position(h.anchor).anchor(Corner::TopLeft).snap_to_window().child(
                        crate::ui_kit::appear(
                            div()
                                .id("hover")
                                .occlude()
                                .max_w(px(560.))
                                .max_h(px(320.))
                                .overflow_y_scroll()
                                .p_2()
                                .rounded_md()
                                .bg(c(ui.surface_raised))
                                .border_1()
                                .border_color(c(ui.border))
                                .shadow_md()
                                .text_sm()
                                .font_family(SharedString::from(font.clone()))
                                .text_color(c(ui.text))
                                .child(SharedString::from(h.text.clone())),
                            ("hover-in", self.hover_pos.unwrap_or(0)),
                        ),
                    ),
                )
                .with_priority(2)
                .into_any_element(),
            );
        }
        if let Some(menu) = &self.completion
            && let Some(anchor) = self.point_for_offset(menu.start)
        {
            let first = menu.selected.saturating_sub(MAX_VISIBLE_COMPLETIONS - 1);
            let rows = menu.shown.iter().enumerate().skip(first).take(MAX_VISIBLE_COMPLETIONS).map(|(pos, &i)| {
                let item = &menu.items[i];
                let selected = pos == menu.selected;
                div()
                    .id(("completion", pos))
                    .flex()
                    .justify_between()
                    .gap_4()
                    .px_2()
                    .py_0p5()
                    .cursor_pointer()
                    .when(selected, |d| d.bg(c(ui.list_selected)))
                    .hover(|d| d.bg(c(ui.hover)))
                    .child(SharedString::from(item.label.clone()))
                    .when_some(item.detail.clone(), |d, detail| {
                        d.child(
                            div()
                                .max_w(px(260.))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_xs()
                                .text_color(c(ui.text_muted))
                                .child(SharedString::from(detail)),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.accept_completion(Some(pos), cx)))
            });
            out.push(
                deferred(
                    anchored().position(anchor).anchor(Corner::TopLeft).snap_to_window().child(crate::ui_kit::appear(
                        div()
                            .id("completions")
                            .occlude()
                            .min_w(px(260.))
                            .py_1()
                            .rounded_md()
                            .bg(c(ui.surface_raised))
                            .border_1()
                            .border_color(c(ui.border))
                            .shadow_md()
                            .text_sm()
                            .font_family(SharedString::from(font))
                            .text_color(c(ui.text))
                            .children(rows),
                        ("completions-in", menu.start),
                    )),
                )
                .with_priority(2)
                .into_any_element(),
            );
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::strip_snippet;

    #[test]
    fn snippets_become_plain_text() {
        assert_eq!(strip_snippet("println!(\"${1:x}\")$0"), "println!(\"x\")");
        assert_eq!(strip_snippet("fn ${1:name}(${2})"), "fn name()");
        assert_eq!(strip_snippet("${1|a,b|}"), "a");
        assert_eq!(strip_snippet("cost \\$5"), "cost $5");
        assert_eq!(strip_snippet("plain"), "plain");
    }
}
