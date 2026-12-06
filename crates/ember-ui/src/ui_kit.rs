//! Small shared pieces of the visual language: file-type icons and the
//! entrance animations used by popups, toasts and panels.

use crate::theme::{ActiveTheme, c};
use gpui::{
    Animation, AnimationExt, AnyView, App, AppContext, Context, ElementId, IntoElement, ParentElement, Render,
    SharedString, Styled, Svg, Window, div, ease_out_quint, px, svg,
};
use std::path::Path;
use std::time::Duration;

/// How long popups and toasts take to appear.
pub const APPEAR: Duration = Duration::from_millis(140);

/// Brand-like colour for a file type, so files are recognisable at a glance.
pub fn file_color(name: &str) -> u32 {
    let lower = name.to_ascii_lowercase();
    let ext = Path::new(&lower).extension().and_then(|e| e.to_str()).unwrap_or("");
    match (lower.as_str(), ext) {
        ("cargo.toml" | "cargo.lock", _) => 0xDEA584,
        ("dockerfile", _) => 0x2496ED,
        (".gitignore" | ".gitattributes", _) => 0xF05033,
        ("license" | "license-mit" | "license-apache", _) => 0xD4AF37,
        (_, "rs") => 0xDEA584,
        (_, "ts" | "mts" | "cts") => 0x3178C6,
        (_, "tsx" | "jsx") => 0x61DAFB,
        (_, "js" | "mjs" | "cjs") => 0xF1E05A,
        (_, "py" | "pyi") => 0x3776AB,
        (_, "go") => 0x00ADD8,
        (_, "c" | "h") => 0xA8B9CC,
        (_, "cpp" | "cc" | "cxx" | "hpp" | "hh") => 0xF34B7D,
        (_, "cs") => 0x68217A,
        (_, "java") => 0xB07219,
        (_, "kt" | "kts") => 0xA97BFF,
        (_, "swift") => 0xF05138,
        (_, "rb") => 0xCC342D,
        (_, "php") => 0x777BB4,
        (_, "lua") => 0x5A6BD8,
        (_, "html" | "htm") => 0xE34C26,
        (_, "css" | "scss" | "sass" | "less") => 0x663399,
        (_, "json" | "jsonc") => 0xCBCB41,
        (_, "toml") => 0x9C4221,
        (_, "yaml" | "yml") => 0xCB171E,
        (_, "md" | "markdown") => 0x519ABA,
        (_, "sh" | "bash" | "zsh" | "ps1" | "psm1" | "bat" | "cmd") => 0x89E051,
        (_, "sql") => 0xE38C00,
        (_, "xml" | "svg") => 0xFFB13B,
        (_, "png" | "jpg" | "jpeg" | "gif" | "webp" | "ico" | "bmp") => 0xA074C4,
        (_, "lock") => 0x8A8A8A,
        (_, "wasm") => 0x654FF0,
        (_, "txt" | "log") => 0x9A9A9A,
        _ => 0x9A9A9A,
    }
}

/// A file icon tinted with its type's colour.
pub fn file_icon(name: &str, size: f32) -> Svg {
    svg().path("icons/file.svg").size(px(size)).flex_none().text_color(gpui::rgb(file_color(name)))
}

/// Fades an element in while it slides up a few pixels — the entrance used
/// for popups and toasts. `id` must change when a new instance appears.
pub fn appear<E: IntoElement + Styled + 'static>(el: E, id: impl Into<ElementId>) -> impl IntoElement {
    el.with_animation(id, Animation::new(APPEAR).with_easing(ease_out_quint()), |el, t| {
        el.opacity(t).mt(px((1.0 - t) * 6.0))
    })
}

/// A tooltip: a label and, when the action has one, its shortcut.
pub struct Tooltip {
    text: SharedString,
    keys: Option<SharedString>,
}

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = cx.theme().ui.clone();
        appear(
            div()
                .flex()
                .items_center()
                .gap_3()
                .px_2()
                .py_1()
                .rounded_md()
                .bg(c(ui.surface_raised))
                .border_1()
                .border_color(c(ui.border))
                .shadow_md()
                .text_xs()
                .text_color(c(ui.text))
                .child(self.text.clone())
                .children(self.keys.clone().map(|k| div().text_color(c(ui.text_muted)).child(k))),
            "tooltip-in",
        )
    }
}

/// Builds a `.tooltip(...)` callback; `keys` is a GPUI keystroke string
/// such as `"ctrl-shift-e"`, shown as `Ctrl+Shift+E`.
pub fn tooltip(
    text: impl Into<SharedString>,
    keys: Option<&str>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    let keys: Option<SharedString> = keys.map(|k| crate::actions::display_keys(k).into());
    move |_, cx| cx.new(|_| Tooltip { text: text.clone(), keys: keys.clone() }).into()
}

#[cfg(test)]
mod tests {
    use super::file_color;

    #[test]
    fn colours_by_name_and_extension() {
        assert_eq!(file_color("main.rs"), 0xDEA584);
        assert_eq!(file_color("Cargo.toml"), 0xDEA584, "manifest beats .toml");
        assert_eq!(file_color("App.TSX"), 0x61DAFB, "case-insensitive");
        assert_eq!(file_color("notes"), 0x9A9A9A, "unknown files are neutral");
    }
}
