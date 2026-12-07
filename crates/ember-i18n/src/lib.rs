//! Translations. The UI language follows the operating system (on Windows the
//! display language) unless `workbench.language` names one. Every catalog is
//! bundled into the binary; anything missing falls back to English.
//!
//! Use [`t`] for plain strings and [`tf`] for strings with `{placeholders}`.

use std::collections::HashMap;
use std::sync::{OnceLock, RwLock};

/// (code, native name, catalog). English is the source language.
pub const LANGUAGES: &[(&str, &str, &str)] = &[
    ("en", "English", include_str!("../locales/en.toml")),
    ("pl", "Polski", include_str!("../locales/pl.toml")),
    ("de", "Deutsch", include_str!("../locales/de.toml")),
    ("fr", "Français", include_str!("../locales/fr.toml")),
    ("es", "Español", include_str!("../locales/es.toml")),
    ("it", "Italiano", include_str!("../locales/it.toml")),
    ("pt-BR", "Português (Brasil)", include_str!("../locales/pt-BR.toml")),
    ("nl", "Nederlands", include_str!("../locales/nl.toml")),
    ("cs", "Čeština", include_str!("../locales/cs.toml")),
    ("uk", "Українська", include_str!("../locales/uk.toml")),
    ("ru", "Русский", include_str!("../locales/ru.toml")),
    ("tr", "Türkçe", include_str!("../locales/tr.toml")),
    ("ja", "日本語", include_str!("../locales/ja.toml")),
    ("ko", "한국어", include_str!("../locales/ko.toml")),
    ("zh-CN", "简体中文", include_str!("../locales/zh-CN.toml")),
];

type Catalog = HashMap<String, &'static str>;

fn parse(text: &str) -> Catalog {
    let table: toml::Table = toml::from_str(text).unwrap_or_default();
    table
        .into_iter()
        .filter_map(|(k, v)| v.as_str().map(|s| (k, &*Box::leak(s.to_string().into_boxed_str()))))
        .collect()
}

fn english() -> &'static Catalog {
    static EN: OnceLock<Catalog> = OnceLock::new();
    EN.get_or_init(|| parse(LANGUAGES[0].2))
}

type Current = (String, Option<&'static Catalog>);

/// The language in use: one for the app, or one per thread with the
/// `per-thread` feature, so tests running side by side can't change each
/// other's language.
fn current() -> &'static RwLock<Current> {
    #[cfg(feature = "per-thread")]
    {
        thread_local! {
            static CURRENT: &'static RwLock<Current> = Box::leak(Box::new(RwLock::new(("en".into(), None))));
        }
        CURRENT.with(|c| *c)
    }
    #[cfg(not(feature = "per-thread"))]
    {
        static CURRENT: OnceLock<RwLock<Current>> = OnceLock::new();
        CURRENT.get_or_init(|| RwLock::new(("en".into(), None)))
    }
}

/// Picks the best bundled language for a locale such as `pl-PL`, `pt-BR` or `zh-Hans-CN`.
pub fn match_locale(locale: &str) -> &'static str {
    let lower = locale.replace('_', "-").to_ascii_lowercase();
    if let Some((code, _, _)) = LANGUAGES.iter().find(|(c, _, _)| c.eq_ignore_ascii_case(&lower)) {
        return code;
    }
    let lang = lower.split('-').next().unwrap_or("");
    match lang {
        "pt" => "pt-BR",
        "zh" => "zh-CN",
        _ => LANGUAGES.iter().find(|(c, _, _)| *c == lang).map_or("en", |(c, _, _)| c),
    }
}

/// The OS UI language (e.g. `pl-PL`), if it can be read.
pub fn system_locale() -> Option<String> {
    sys_locale::get_locale()
}

/// Applies the `workbench.language` setting: `"auto"` (or empty) follows the
/// OS, anything else is a language code. Returns the code now in use.
pub fn set_language(setting: &str) -> &'static str {
    let setting = setting.trim();
    let code = if setting.is_empty() || setting.eq_ignore_ascii_case("auto") {
        system_locale().map(|l| match_locale(&l)).unwrap_or("en")
    } else {
        match_locale(setting)
    };
    // Catalogs are parsed once per language and kept (they're small).
    static CACHE: OnceLock<RwLock<HashMap<&'static str, &'static Catalog>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let catalog = (code != "en").then(|| {
        if let Some(c) = cache.read().unwrap_or_else(|e| e.into_inner()).get(code) {
            return *c;
        }
        let text = LANGUAGES.iter().find(|(c, _, _)| *c == code).map_or("", |(_, _, t)| *t);
        let parsed: &'static Catalog = Box::leak(Box::new(parse(text)));
        cache.write().unwrap_or_else(|e| e.into_inner()).insert(code, parsed);
        parsed
    });
    *current().write().unwrap_or_else(|e| e.into_inner()) = (code.to_string(), catalog);
    code
}

/// The language code in use.
pub fn language() -> String {
    current().read().unwrap_or_else(|e| e.into_inner()).0.clone()
}

/// The translation of `key`, the English text if it's missing, or the key itself.
pub fn t(key: &str) -> &'static str {
    if let Some(catalog) = current().read().unwrap_or_else(|e| e.into_inner()).1
        && let Some(s) = catalog.get(key)
    {
        return s;
    }
    match english().get(key) {
        Some(s) => s,
        None => Box::leak(key.to_string().into_boxed_str()),
    }
}

/// Like [`t`], replacing `{name}` placeholders with the given values.
pub fn tf(key: &str, args: &[(&str, &dyn std::fmt::Display)]) -> String {
    let mut out = t(key).to_string();
    for (name, value) in args {
        out = out.replace(&format!("{{{name}}}"), &value.to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn placeholders(s: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut rest = s;
        while let Some(start) = rest.find('{') {
            let Some(end) = rest[start..].find('}') else { break };
            out.insert(rest[start..start + end + 1].to_string());
            rest = &rest[start + end + 1..];
        }
        out
    }

    #[test]
    fn every_catalog_is_complete_and_keeps_placeholders() {
        let en = parse(LANGUAGES[0].2);
        assert!(en.len() > 100, "English catalog looks empty");
        for (code, _, text) in LANGUAGES {
            let table: toml::Table = toml::from_str(text).unwrap_or_else(|e| panic!("{code}.toml: {e}"));
            let catalog = parse(text);
            for (key, english_text) in &en {
                let Some(translated) = catalog.get(key) else { panic!("{code}: missing \"{key}\"") };
                assert!(!translated.trim().is_empty(), "{code}: empty \"{key}\"");
                assert_eq!(
                    placeholders(english_text),
                    placeholders(translated),
                    "{code}: placeholders differ in \"{key}\""
                );
            }
            for key in table.keys() {
                assert!(en.contains_key(key), "{code}: unknown key \"{key}\"");
            }
        }
    }

    #[test]
    fn locale_matching() {
        assert_eq!(match_locale("pl-PL"), "pl");
        assert_eq!(match_locale("pt_BR"), "pt-BR");
        assert_eq!(match_locale("pt-PT"), "pt-BR");
        assert_eq!(match_locale("zh-Hans-CN"), "zh-CN");
        assert_eq!(match_locale("de-AT"), "de");
        assert_eq!(match_locale("sw-KE"), "en", "unsupported languages fall back to English");
    }

    #[test]
    fn lookup_fallback_and_placeholders() {
        set_language("pl");
        assert_eq!(language(), "pl");
        assert_ne!(t("welcome.open_folder"), "Open Folder");
        assert_eq!(t("no.such.key"), "no.such.key");
        set_language("en");
        assert_eq!(tf("notice.saved", &[("name", &"main.rs")]), "Saved main.rs");
    }
}
