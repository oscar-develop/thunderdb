//! Each profile's interface preferences that are not settings: they are remembered by themselves,
//! like each table's pinned columns, the chosen view or the recent and pinned searches.

use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Recent searches kept per place.
pub const RECENT_LIMIT: usize = 25;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layout {
    /// Columns pinned to the left, per table (`database.schema.table` or whatever the module uses).
    #[serde(default)]
    pub pinned: BTreeMap<String, Vec<String>>,
    /// View chosen last in each place (`mongo.docs` → `tree`).
    #[serde(default)]
    pub views: BTreeMap<String, String>,
    /// Latest searches per place (`mongo.find/database.collection`), newest first.
    #[serde(default)]
    pub recent: BTreeMap<String, Vec<Saved>>,
    /// Pinned searches per place, in the order they were pinned.
    #[serde(default)]
    pub favorites: BTreeMap<String, Vec<Saved>>,
    /// Last filter applied to each table's data, in whatever text the module uses.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub filters: BTreeMap<String, String>,
    /// Columns hidden per table.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub hidden: BTreeMap<String, Vec<String>>,
}

/// A saved search. `text` is what the module understands (JSON, SQL, a pattern…).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    /// Name shown; empty, the text itself.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub text: String,
    /// Seconds since 1970 (UTC).
    #[serde(default)]
    pub at: u64,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Layout {
    /// Records a search as the most recent. If it was already there, it moves to the top.
    pub fn remember(&mut self, key: &str, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        let list = self.recent.entry(key.to_owned()).or_default();
        list.retain(|s| s.text != text);
        list.insert(
            0,
            Saved {
                name: String::new(),
                text: text.to_owned(),
                at: now(),
            },
        );
        list.truncate(RECENT_LIMIT);
    }

    pub fn is_favorite(&self, key: &str, text: &str) -> bool {
        self.favorites
            .get(key)
            .is_some_and(|l| l.iter().any(|s| s.text == text))
    }

    /// Pins or unpins a search.
    pub fn toggle_favorite(&mut self, key: &str, text: &str, name: &str) {
        let list = self.favorites.entry(key.to_owned()).or_default();
        if let Some(i) = list.iter().position(|s| s.text == text) {
            list.remove(i);
        } else {
            list.push(Saved {
                name: name.to_owned(),
                text: text.to_owned(),
                at: now(),
            });
        }
        if list.is_empty() {
            self.favorites.remove(key);
        }
    }

    pub fn rename_favorite(&mut self, key: &str, text: &str, name: &str) {
        if let Some(saved) = self
            .favorites
            .get_mut(key)
            .and_then(|l| l.iter_mut().find(|s| s.text == text))
        {
            name.trim().clone_into(&mut saved.name);
        }
    }

    pub fn forget(&mut self, key: &str, text: &str) {
        if let Some(list) = self.recent.get_mut(key) {
            list.retain(|s| s.text != text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_and_favorites() {
        let mut layout = Layout::default();
        for i in 0..30 {
            layout.remember("k", &format!("q{i}"));
        }
        layout.remember("k", "q10");
        layout.remember("k", "  ");
        let recent = &layout.recent["k"];
        assert_eq!(recent.len(), RECENT_LIMIT);
        assert_eq!(recent[0].text, "q10");
        assert_eq!(recent[1].text, "q29");
        assert_eq!(recent.iter().filter(|s| s.text == "q10").count(), 1);

        layout.toggle_favorite("k", "q1", "");
        assert!(layout.is_favorite("k", "q1"));
        layout.rename_favorite("k", "q1", " activos ");
        assert_eq!(layout.favorites["k"][0].name, "activos");
        layout.toggle_favorite("k", "q1", "");
        assert!(!layout.favorites.contains_key("k"));

        // What an older version saved can still be read.
        let old: Layout = serde_json::from_str(r#"{"pinned":{}}"#).unwrap();
        assert!(old.recent.is_empty());
        assert!(old.filters.is_empty() && old.hidden.is_empty());
    }
}
