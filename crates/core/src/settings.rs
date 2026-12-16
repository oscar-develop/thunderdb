use serde::{Deserialize, Serialize};

use crate::text::Lang;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    #[default]
    Dark,
    Light,
    System,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub lang: Lang,
    pub theme: ThemeChoice,
    /// Interface scale, in percent.
    pub zoom_percent: u16,
    /// History entries kept per connection.
    pub history_limit: usize,
    /// Ask GitHub at startup whether there is a new version.
    pub check_updates: bool,
    /// Version the user decided to skip: it is not announced again.
    pub skipped_version: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            lang: Lang::Es,
            theme: ThemeChoice::Dark,
            zoom_percent: 100,
            history_limit: 1000,
            check_updates: true,
            skipped_version: String::new(),
        }
    }
}

impl Settings {
    /// Fixes impossible values from a hand-edited file.
    pub fn sanitized(mut self) -> Self {
        self.zoom_percent = self.zoom_percent.clamp(60, 200);
        self.history_limit = self.history_limit.clamp(10, 100_000);
        self
    }
}
