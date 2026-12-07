//! Embedded assets: icons and the brand mark. Embedding keeps startup free of
//! file I/O and makes the binary self-contained.

use gpui::{AssetSource, SharedString};
use std::borrow::Cow;

macro_rules! embed {
    ($($name:literal),* $(,)?) => {
        &[$(($name, include_bytes!(concat!("../assets/", $name)) as &[u8])),*]
    };
}

static ASSETS: &[(&str, &[u8])] = embed![
    "ember-mark.svg",
    "icons/chevron-down.svg",
    "icons/chevron-right.svg",
    "icons/close.svg",
    "icons/command.svg",
    "icons/debug-continue.svg",
    "icons/debug-pause.svg",
    "icons/debug-step-into.svg",
    "icons/debug-step-out.svg",
    "icons/debug-step-over.svg",
    "icons/debug-stop.svg",
    "icons/debug.svg",
    "icons/dot.svg",
    "icons/ellipsis.svg",
    "icons/extensions.svg",
    "icons/file-plus.svg",
    "icons/file.svg",
    "icons/files.svg",
    "icons/folder-open.svg",
    "icons/folder-plus.svg",
    "icons/folder.svg",
    "icons/git-branch.svg",
    "icons/palette.svg",
    "icons/plug.svg",
    "icons/refresh.svg",
    "icons/replace-all.svg",
    "icons/search.svg",
    "icons/settings.svg",
    "icons/sparkle.svg",
    "icons/split.svg",
    "icons/sidebar.svg",
    "icons/win-close.svg",
    "icons/win-max.svg",
    "icons/win-min.svg",
    "icons/win-restore.svg",
];

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(ASSETS.iter().find(|(p, _)| *p == path).map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(ASSETS.iter().filter(|(p, _)| p.starts_with(path)).map(|(p, _)| SharedString::from(*p)).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_asset_is_valid_svg() {
        for (path, bytes) in ASSETS {
            let text = std::str::from_utf8(bytes).unwrap_or_else(|_| panic!("{path} not utf-8"));
            assert!(text.trim_start().starts_with("<svg"), "{path} is not an svg");
        }
        assert!(Assets.load("icons/file.svg").unwrap().is_some());
        assert!(Assets.load("icons/missing.svg").unwrap().is_none());
    }
}
