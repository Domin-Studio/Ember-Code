//! Small shared pieces of the visual language: file-type icons and the
//! entrance animations used by popups, toasts and panels.

use crate::theme::{ActiveTheme, c};
use gpui::{
    Animation, AnimationExt, AnyView, App, AppContext, Context, ElementId, IntoElement, ParentElement, Render,
    SharedString, Styled, Window, div, ease_out_quint, px, svg,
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

/// The file icon theme in use (from a plugin), if any.
pub struct IconTheme {
    dir: std::path::PathBuf,
    spec: ember_plugin_host::IconThemeSpec,
    /// Lower-cased keys, for case-insensitive matching.
    file_names: std::collections::HashMap<String, String>,
    folder_names: std::collections::HashMap<String, String>,
    folder_names_open: std::collections::HashMap<String, String>,
    extensions: std::collections::HashMap<String, String>,
}

impl IconTheme {
    pub fn new(dir: std::path::PathBuf, spec: ember_plugin_host::IconThemeSpec) -> Self {
        let lower = |m: &std::collections::BTreeMap<String, String>| {
            m.iter().map(|(k, v)| (k.to_lowercase(), v.clone())).collect()
        };
        Self {
            file_names: lower(&spec.file_names),
            folder_names: lower(&spec.folder_names),
            folder_names_open: lower(&spec.folder_names_open),
            extensions: lower(&spec.extensions),
            dir,
            spec,
        }
    }

    /// The icon for a file: its exact name, then its longest extension
    /// (`app.test.ts` tries `test.ts`, then `ts`), then the default.
    pub fn file(&self, name: &str) -> Option<std::path::PathBuf> {
        let lower = name.to_lowercase();
        let by_name = self.file_names.get(&lower);
        let by_ext =
            || lower.char_indices().filter(|(_, c)| *c == '.').find_map(|(i, _)| self.extensions.get(&lower[i + 1..]));
        by_name.or_else(by_ext).or(self.spec.file.as_ref()).map(|f| self.dir.join(f))
    }

    pub fn folder(&self, name: &str, open: bool) -> Option<std::path::PathBuf> {
        let lower = name.to_lowercase();
        let named = if open {
            self.folder_names_open.get(&lower).or_else(|| self.folder_names.get(&lower))
        } else {
            self.folder_names.get(&lower)
        };
        let default =
            if open { self.spec.folder_open.as_ref().or(self.spec.folder.as_ref()) } else { self.spec.folder.as_ref() };
        named.or(default).map(|f| self.dir.join(f))
    }
}

thread_local! {
    static ICON_THEME: std::cell::RefCell<Option<std::rc::Rc<IconTheme>>> = const { std::cell::RefCell::new(None) };
}

/// Switches the file icon theme (None: the built-in icons).
pub fn set_icon_theme(theme: Option<IconTheme>) {
    ICON_THEME.with(|t| *t.borrow_mut() = theme.map(std::rc::Rc::new));
}

fn icon_theme() -> Option<std::rc::Rc<IconTheme>> {
    ICON_THEME.with(|t| t.borrow().clone())
}

/// The themed icon a file would get (None: the built-in icon).
#[cfg(test)]
pub(crate) fn themed_file_icon_for_test(name: &str) -> Option<std::path::PathBuf> {
    icon_theme().and_then(|t| t.file(name))
}

fn themed_icon(path: std::path::PathBuf, size: f32) -> gpui::AnyElement {
    // Theme icons leave a margin inside their 16-unit box; draw them a little larger.
    gpui::img(path).size(px(size + 2.)).m(px(-1.)).flex_none().into_any_element()
}

/// A file's icon: from the icon theme, else the built-in icon tinted with its type's colour.
pub fn file_icon(name: &str, size: f32) -> gpui::AnyElement {
    if let Some(path) = icon_theme().and_then(|t| t.file(name)) {
        return themed_icon(path, size);
    }
    svg().path("icons/file.svg").size(px(size)).flex_none().text_color(gpui::rgb(file_color(name))).into_any_element()
}

/// A folder's icon: from the icon theme, else the built-in one in `color`.
pub fn folder_icon(name: &str, open: bool, size: f32, color: gpui::Rgba) -> gpui::AnyElement {
    if let Some(path) = icon_theme().and_then(|t| t.folder(name, open)) {
        return themed_icon(path, size);
    }
    svg()
        .path(if open { "icons/folder-open.svg" } else { "icons/folder.svg" })
        .size(px(size))
        .flex_none()
        .text_color(color)
        .into_any_element()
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
    let keys: Option<SharedString> = keys.filter(|k| !k.is_empty()).map(|k| crate::actions::display_keys(k).into());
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
