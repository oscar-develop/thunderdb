//! History of a connection's commands and queries.

use std::collections::VecDeque;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub text: String,
    /// Seconds since 1970 (UTC).
    pub at: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct History {
    entries: VecDeque<HistoryEntry>,
}

impl History {
    /// Adds an entry. Repeating the last one only updates its date.
    pub fn push(&mut self, text: &str, limit: usize) {
        if text.trim().is_empty() {
            return;
        }
        let at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        match self.entries.back_mut() {
            Some(last) if last.text == text => last.at = at,
            _ => self.entries.push_back(HistoryEntry {
                text: text.to_owned(),
                at,
            }),
        }
        while self.entries.len() > limit {
            self.entries.pop_front();
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &HistoryEntry> {
        self.entries.iter()
    }
}

/// Navigation with ↑/↓. Keeps what was being typed to bring it back when returning to the bottom.
#[derive(Clone, Debug, Default)]
pub struct HistoryCursor {
    /// Distance from the most recent entry (1 = the last one).
    back: usize,
    draft: String,
}

impl HistoryCursor {
    pub fn older(&mut self, history: &History, current: &str) -> Option<String> {
        if self.back >= history.len() {
            return None;
        }
        if self.back == 0 {
            current.clone_into(&mut self.draft);
        }
        self.back += 1;
        history
            .entries
            .get(history.len() - self.back)
            .map(|e| e.text.clone())
    }

    pub fn newer(&mut self, history: &History) -> Option<String> {
        self.back = self.back.min(history.len()).checked_sub(1)?;
        if self.back == 0 {
            return Some(std::mem::take(&mut self.draft));
        }
        history
            .entries
            .get(history.len() - self.back)
            .map(|e| e.text.clone())
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_and_merges_repeats() {
        let mut h = History::default();
        for t in ["a", "a", " ", "b", "c", "d"] {
            h.push(t, 3);
        }
        let texts: Vec<_> = h.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, ["b", "c", "d"]);
    }

    #[test]
    fn cursor_walks_and_restores_draft() {
        let mut h = History::default();
        h.push("uno", 10);
        h.push("dos", 10);
        let mut c = HistoryCursor::default();
        assert_eq!(c.newer(&h), None);
        assert_eq!(c.older(&h, "borrador").as_deref(), Some("dos"));
        assert_eq!(c.older(&h, "dos").as_deref(), Some("uno"));
        assert_eq!(c.older(&h, "uno"), None);
        assert_eq!(c.newer(&h).as_deref(), Some("dos"));
        assert_eq!(c.newer(&h).as_deref(), Some("borrador"));
        assert_eq!(c.newer(&h), None);
    }
}
