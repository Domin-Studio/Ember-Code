//! Theme model and the built-in Ember themes. Colors come from the Ember
//! Code flame mark: amber `#F9AC14` → orange `#E8641E` → crimson `#D4122E`.
//!
//! Themes are plain data (serde), so theme plugins can ship them as TOML.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;
use std::fmt;

/// RGBA color stored as `0xRRGGBBAA`.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Color(pub u32);

impl Color {
    pub const fn rgb(rgb: u32) -> Self {
        Self((rgb << 8) | 0xFF)
    }
    pub const fn rgba(rgba: u32) -> Self {
        Self(rgba)
    }
    pub const fn with_alpha(self, alpha: u8) -> Self {
        Self((self.0 & 0xFFFF_FF00) | alpha as u32)
    }
    pub fn parse(s: &str) -> Option<Self> {
        let hex = s.strip_prefix('#')?;
        let v = u32::from_str_radix(hex, 16).ok()?;
        match hex.len() {
            6 => Some(Self::rgb(v)),
            8 => Some(Self::rgba(v)),
            _ => None,
        }
    }
}

impl fmt::Debug for Color {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:08X}", self.0)
    }
}

impl Serialize for Color {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if self.0 & 0xFF == 0xFF {
            s.serialize_str(&format!("#{:06X}", self.0 >> 8))
        } else {
            s.serialize_str(&format!("#{:08X}", self.0))
        }
    }
}

impl<'de> Deserialize<'de> for Color {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Color::parse(&s)
            .ok_or_else(|| serde::de::Error::custom(format!("invalid color `{s}`, expected #RRGGBB or #RRGGBBAA")))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    Dark,
    Light,
}

/// Workbench (chrome) colors.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UiColors {
    pub background: Color,
    pub surface: Color,
    pub surface_raised: Color,
    pub titlebar: Color,
    pub activity_bar: Color,
    pub sidebar: Color,
    pub panel: Color,
    pub status_bar: Color,
    pub border: Color,
    pub border_focused: Color,
    pub text: Color,
    pub text_muted: Color,
    pub text_disabled: Color,
    pub accent: Color,
    pub accent_text: Color,
    pub hover: Color,
    pub active: Color,
    pub list_selected: Color,
    pub tab_active: Color,
    pub tab_inactive: Color,
    pub error: Color,
    pub warning: Color,
    pub info: Color,
    pub success: Color,
    pub scrollbar: Color,
}

/// Editor surface colors.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EditorColors {
    pub background: Color,
    pub text: Color,
    pub cursor: Color,
    pub selection: Color,
    pub current_line: Color,
    pub line_number: Color,
    pub line_number_active: Color,
    pub find_match: Color,
    /// The current match (the one Enter / F3 moved to).
    pub find_match_active: Color,
    pub indent_guide: Color,
    pub bracket_match: Color,
    /// Other occurrences of the word or selection under the cursor.
    pub word_highlight: Color,
    /// Bracket pairs by nesting depth (repeating), when bracket colours are on.
    #[serde(default = "default_bracket_colors")]
    pub brackets: [Color; 3],
}

fn default_bracket_colors() -> [Color; 3] {
    DARK_BRACKETS
}

const DARK_BRACKETS: [Color; 3] = [Color::rgb(0xFFD700), Color::rgb(0xDA70D6), Color::rgb(0x179FFF)];
const LIGHT_BRACKETS: [Color; 3] = [Color::rgb(0x0431FA), Color::rgb(0x319331), Color::rgb(0x7B3814)];

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SyntaxStyle {
    pub color: Option<Color>,
    #[serde(default)]
    pub bold: bool,
    #[serde(default)]
    pub italic: bool,
}

impl SyntaxStyle {
    const fn c(rgb: u32) -> Self {
        Self { color: Some(Color::rgb(rgb)), bold: false, italic: false }
    }
    const fn italic(mut self) -> Self {
        self.italic = true;
        self
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Theme {
    pub name: String,
    pub appearance: Appearance,
    pub ui: UiColors,
    pub editor: EditorColors,
    /// Keyed by tree-sitter capture name (`keyword`, `function.method`, …).
    /// Lookup falls back along the dotted path: `function.method` → `function`.
    #[serde(default)]
    pub syntax: BTreeMap<String, SyntaxStyle>,
}

impl Theme {
    pub fn syntax_style(&self, capture: &str) -> Option<SyntaxStyle> {
        let mut name = capture;
        loop {
            if let Some(style) = self.syntax.get(name) {
                return Some(*style);
            }
            // Grammars name the same things differently (`conditional` vs
            // `keyword.conditional`, Markdown's `text.title` …).
            if let Some((base, bold, italic)) = alias(name)
                && let Some(style) = self.syntax.get(base)
            {
                return Some(SyntaxStyle { bold: style.bold || bold, italic: style.italic || italic, ..*style });
            }
            name = &name[..name.rfind('.')?];
        }
    }
}

/// Capture names some grammars use, mapped to the theme's base names (and
/// whether to embolden or italicise).
fn alias(name: &str) -> Option<(&'static str, bool, bool)> {
    Some(match name {
        "conditional" | "repeat" | "storageclass" | "exception" | "include" | "preproc" => ("keyword", false, false),
        "boolean" | "character" => ("constant", false, false),
        "float" => ("number", false, false),
        "method" => ("function", false, false),
        "field" => ("property", false, false),
        "parameter" | "embedded" => ("variable", false, false),
        "constructor" | "module" | "namespace" => ("type", false, false),
        "label" => ("attribute", false, false),
        "escape" => ("constant", false, false),
        "text.title" | "markup.heading" => ("keyword", true, false),
        "text.literal" | "markup.raw" => ("string", false, false),
        "text.uri" | "text.reference" | "markup.link" => ("type", false, false),
        "text.strong" | "markup.strong" => ("variable", true, false),
        "text.emphasis" | "markup.italic" => ("variable", false, true),
        _ => return None,
    })
}

fn syntax(entries: &[(&str, SyntaxStyle)]) -> BTreeMap<String, SyntaxStyle> {
    entries.iter().map(|(k, v)| ((*k).to_string(), *v)).collect()
}

pub const AMBER: Color = Color::rgb(0xF9AC14);
pub const ORANGE: Color = Color::rgb(0xE8641E);
pub const CRIMSON: Color = Color::rgb(0xD4122E);

pub fn ember_dark() -> Theme {
    Theme {
        name: "Ember Dark".into(),
        appearance: Appearance::Dark,
        ui: UiColors {
            background: Color::rgb(0x161110),
            surface: Color::rgb(0x1B1513),
            surface_raised: Color::rgb(0x241C19),
            titlebar: Color::rgb(0x110D0C),
            activity_bar: Color::rgb(0x110D0C),
            sidebar: Color::rgb(0x130F0D),
            panel: Color::rgb(0x130F0D),
            status_bar: Color::rgb(0x110D0C),
            border: Color::rgb(0x2A211D),
            border_focused: ORANGE,
            text: Color::rgb(0xEDE3DC),
            text_muted: Color::rgb(0x9C8B82),
            text_disabled: Color::rgb(0x5E504A),
            accent: ORANGE,
            accent_text: Color::rgb(0x1A0E08),
            hover: Color::rgba(0xFFFFFF0D),
            active: Color::rgba(0xFFFFFF17),
            list_selected: Color::rgba(0xE8641E2E),
            tab_active: Color::rgb(0x1B1513),
            tab_inactive: Color::rgb(0x130F0D),
            error: Color::rgb(0xF0545C),
            warning: AMBER,
            info: Color::rgb(0x6CB6FF),
            success: Color::rgb(0x57C27A),
            scrollbar: Color::rgba(0xFFFFFF1F),
        },
        editor: EditorColors {
            background: Color::rgb(0x1B1513),
            text: Color::rgb(0xEDE3DC),
            cursor: AMBER,
            selection: Color::rgba(0xE8641E40),
            current_line: Color::rgba(0xFFFFFF08),
            line_number: Color::rgb(0x5E504A),
            line_number_active: Color::rgb(0xD8CBC3),
            find_match: Color::rgba(0xF9AC1440),
            find_match_active: Color::rgba(0xF9AC1499),
            indent_guide: Color::rgba(0xFFFFFF1F),
            bracket_match: Color::rgba(0xF9AC1455),
            word_highlight: Color::rgba(0xFFFFFF1A),
            brackets: DARK_BRACKETS,
        },
        syntax: syntax(&[
            ("keyword", SyntaxStyle::c(0xF07D45)),
            ("function", SyntaxStyle::c(0xF5C46A)),
            ("type", SyntaxStyle::c(0x7CCFD9)),
            ("string", SyntaxStyle::c(0xA9CF7A)),
            ("number", SyntaxStyle::c(0xF2A07A)),
            ("constant", SyntaxStyle::c(0xE8869A)),
            ("comment", SyntaxStyle::c(0x75655E).italic()),
            ("variable", SyntaxStyle::c(0xEDE3DC)),
            ("property", SyntaxStyle::c(0xE6B99A)),
            ("attribute", SyntaxStyle::c(0xD9A35B)),
            ("operator", SyntaxStyle::c(0xE39A6B)),
            ("punctuation", SyntaxStyle::c(0xA8968D)),
            ("tag", SyntaxStyle::c(0xF07D45)),
        ]),
    }
}

pub fn ember_light() -> Theme {
    Theme {
        name: "Ember Light".into(),
        appearance: Appearance::Light,
        ui: UiColors {
            background: Color::rgb(0xF7F1EC),
            surface: Color::rgb(0xFFFCF9),
            surface_raised: Color::rgb(0xFFFFFF),
            titlebar: Color::rgb(0xEFE7E0),
            activity_bar: Color::rgb(0xEFE7E0),
            sidebar: Color::rgb(0xF4EDE7),
            panel: Color::rgb(0xF4EDE7),
            status_bar: Color::rgb(0xEFE7E0),
            border: Color::rgb(0xE0D4CB),
            border_focused: Color::rgb(0xD9480F),
            text: Color::rgb(0x2B201C),
            text_muted: Color::rgb(0x7A6A62),
            text_disabled: Color::rgb(0xB3A59D),
            accent: Color::rgb(0xD9480F),
            accent_text: Color::rgb(0xFFFFFF),
            hover: Color::rgba(0x0000000A),
            active: Color::rgba(0x00000014),
            list_selected: Color::rgba(0xD9480F24),
            tab_active: Color::rgb(0xFFFCF9),
            tab_inactive: Color::rgb(0xF4EDE7),
            error: Color::rgb(0xC92A3A),
            warning: Color::rgb(0xB86E00),
            info: Color::rgb(0x1F6FD1),
            success: Color::rgb(0x2E8B4E),
            scrollbar: Color::rgba(0x00000026),
        },
        editor: EditorColors {
            background: Color::rgb(0xFFFCF9),
            text: Color::rgb(0x2B201C),
            cursor: Color::rgb(0xD9480F),
            selection: Color::rgba(0xE8641E33),
            current_line: Color::rgba(0x0000000A),
            line_number: Color::rgb(0xB3A59D),
            line_number_active: Color::rgb(0x2B201C),
            find_match: Color::rgba(0xF9AC1466),
            find_match_active: Color::rgba(0xE8641E80),
            indent_guide: Color::rgba(0x00000024),
            bracket_match: Color::rgba(0xF9AC1466),
            word_highlight: Color::rgba(0x0000001A),
            brackets: LIGHT_BRACKETS,
        },
        syntax: syntax(&[
            ("keyword", SyntaxStyle::c(0xC2410C)),
            ("function", SyntaxStyle::c(0x9A5B00)),
            ("type", SyntaxStyle::c(0x0E7490)),
            ("string", SyntaxStyle::c(0x4D7C0F)),
            ("number", SyntaxStyle::c(0xB4532A)),
            ("constant", SyntaxStyle::c(0xBE185D)),
            ("comment", SyntaxStyle::c(0x9A8A82).italic()),
            ("variable", SyntaxStyle::c(0x2B201C)),
            ("property", SyntaxStyle::c(0x8C4A2F)),
            ("attribute", SyntaxStyle::c(0x9A5B00)),
            ("operator", SyntaxStyle::c(0xB4532A)),
            ("punctuation", SyntaxStyle::c(0x7A6A62)),
            ("tag", SyntaxStyle::c(0xC2410C)),
        ]),
    }
}

pub fn ember_midnight() -> Theme {
    Theme {
        name: "Ember Midnight".into(),
        appearance: Appearance::Dark,
        ui: UiColors {
            background: Color::rgb(0x0C0E15),
            surface: Color::rgb(0x10131C),
            surface_raised: Color::rgb(0x171B27),
            titlebar: Color::rgb(0x090B11),
            activity_bar: Color::rgb(0x090B11),
            sidebar: Color::rgb(0x0B0D14),
            panel: Color::rgb(0x0B0D14),
            status_bar: Color::rgb(0x090B11),
            border: Color::rgb(0x1C2130),
            border_focused: Color::rgb(0xFF7A2F),
            text: Color::rgb(0xD9DEEA),
            text_muted: Color::rgb(0x7D869C),
            text_disabled: Color::rgb(0x454D61),
            accent: Color::rgb(0xFF7A2F),
            accent_text: Color::rgb(0x120802),
            hover: Color::rgba(0xFFFFFF0B),
            active: Color::rgba(0xFFFFFF15),
            list_selected: Color::rgba(0xFF7A2F29),
            tab_active: Color::rgb(0x10131C),
            tab_inactive: Color::rgb(0x0B0D14),
            error: Color::rgb(0xF2626B),
            warning: AMBER,
            info: Color::rgb(0x7AA7FF),
            success: Color::rgb(0x5CC28A),
            scrollbar: Color::rgba(0xFFFFFF1A),
        },
        editor: EditorColors {
            background: Color::rgb(0x10131C),
            text: Color::rgb(0xD9DEEA),
            cursor: Color::rgb(0xFF9A3C),
            selection: Color::rgba(0xFF7A2F38),
            current_line: Color::rgba(0xFFFFFF07),
            line_number: Color::rgb(0x454D61),
            line_number_active: Color::rgb(0xC4CADB),
            find_match: Color::rgba(0xF9AC1438),
            find_match_active: Color::rgba(0xFF9A3C8C),
            indent_guide: Color::rgba(0xFFFFFF1C),
            bracket_match: Color::rgba(0xFF9A3C4D),
            word_highlight: Color::rgba(0xFFFFFF18),
            brackets: DARK_BRACKETS,
        },
        syntax: syntax(&[
            ("keyword", SyntaxStyle::c(0xFF8A4C)),
            ("function", SyntaxStyle::c(0xFFC970)),
            ("type", SyntaxStyle::c(0x8FB8FF)),
            ("string", SyntaxStyle::c(0x9FD49A)),
            ("number", SyntaxStyle::c(0xF5A97F)),
            ("constant", SyntaxStyle::c(0xE59BD8)),
            ("comment", SyntaxStyle::c(0x5D667D).italic()),
            ("variable", SyntaxStyle::c(0xD9DEEA)),
            ("property", SyntaxStyle::c(0xB7C4E6)),
            ("attribute", SyntaxStyle::c(0xE0B36A)),
            ("operator", SyntaxStyle::c(0xFF9F6E)),
            ("punctuation", SyntaxStyle::c(0x8C95AB)),
            ("tag", SyntaxStyle::c(0xFF8A4C)),
        ]),
    }
}

/// All built-in themes, default first.
pub fn builtin_themes() -> Vec<Theme> {
    vec![ember_dark(), ember_light(), ember_midnight()]
}

/// Finds a built-in theme by name (case-insensitive), falling back to Ember Dark.
pub fn builtin_theme(name: &str) -> Theme {
    builtin_themes().into_iter().find(|t| t.name.eq_ignore_ascii_case(name)).unwrap_or_else(ember_dark)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_parse_and_alpha() {
        assert_eq!(Color::parse("#F9AC14"), Some(Color(0xF9AC14FF)));
        assert_eq!(Color::parse("#F9AC1480"), Some(Color(0xF9AC1480)));
        assert_eq!(Color::parse("F9AC14"), None);
        assert_eq!(Color::parse("#F9AC1"), None);
        assert_eq!(AMBER.with_alpha(0x40), Color(0xF9AC1440));
    }

    #[test]
    fn syntax_lookup_falls_back_along_dots() {
        let t = ember_dark();
        assert_eq!(t.syntax_style("function.method.builtin"), t.syntax_style("function"));
        assert!(t.syntax_style("nonexistent").is_none());
    }

    #[test]
    fn themes_roundtrip_through_toml() {
        for theme in builtin_themes() {
            let text = toml::to_string(&theme).expect("serialize");
            let back: Theme = toml::from_str(&text).expect("deserialize");
            assert_eq!(back, theme);
        }
    }

    #[test]
    fn grammar_specific_names_map_to_theme_colours() {
        let t = ember_dark();
        assert_eq!(t.syntax_style("conditional"), t.syntax_style("keyword"));
        assert_eq!(t.syntax_style("repeat.loop"), t.syntax_style("keyword"), "through the dotted fallback");
        assert_eq!(t.syntax_style("method.call"), t.syntax_style("function"));
        let heading = t.syntax_style("text.title").unwrap();
        assert!(heading.bold && heading.color == t.syntax_style("keyword").unwrap().color);
        assert!(t.syntax_style("text.emphasis").unwrap().italic);
        assert_eq!(t.syntax_style("keyword.function"), t.syntax_style("keyword"), "real names still win");
        assert_eq!(t.syntax_style("nonsense"), None);
    }

    #[test]
    fn unknown_theme_falls_back_to_dark() {
        assert_eq!(builtin_theme("ember midnight").name, "Ember Midnight");
        assert_eq!(builtin_theme("nope").name, "Ember Dark");
    }
}
