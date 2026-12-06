//! Bridges `ember-theme`/`ember-settings` data into GPUI globals.

use ember_settings::Settings;
use ember_theme::{Color, Theme};
use gpui::{App, Global, Rgba};

pub struct ThemeState(pub Theme);
impl Global for ThemeState {}

pub struct SettingsState(pub Settings);
impl Global for SettingsState {}

pub trait ActiveTheme {
    fn theme(&self) -> &Theme;
    fn settings(&self) -> &Settings;
}

impl ActiveTheme for App {
    fn theme(&self) -> &Theme {
        &self.global::<ThemeState>().0
    }
    fn settings(&self) -> &Settings {
        &self.global::<SettingsState>().0
    }
}

/// Converts a theme color to a GPUI color.
pub fn c(color: Color) -> Rgba {
    gpui::rgba(color.0)
}
