//! Server status: the reply of `INFO`, by section.

use redis::Value;

use crate::resp::format_report;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub sections: Vec<Section>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Section {
    pub name: String,
    pub fields: Vec<(String, String)>,
}

/// Keys of a database, from the `Keyspace` section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keyspace {
    pub database: String,
    pub keys: u64,
    pub expires: u64,
}

impl Report {
    pub(crate) fn parse(reply: &Value) -> Self {
        let mut sections: Vec<Section> = Vec::new();
        for line in format_report(reply).lines() {
            if let Some(name) = line.strip_prefix('#') {
                sections.push(Section {
                    name: name.trim().to_owned(),
                    fields: Vec::new(),
                });
            } else if let Some((name, value)) = line.split_once(':') {
                if sections.is_empty() {
                    sections.push(Section::default());
                }
                if let Some(section) = sections.last_mut() {
                    let value = value.trim().to_owned();
                    section.fields.push((name.to_owned(), value));
                }
            }
        }
        sections.retain(|s| !s.fields.is_empty());
        Self { sections }
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        let mut fields = self.sections.iter().flat_map(|s| &s.fields);
        fields.find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    pub fn number(&self, name: &str) -> Option<u64> {
        self.get(name)?.parse().ok()
    }

    /// Reads that found the key, in percent.
    pub fn hit_rate(&self) -> Option<f64> {
        let hits = self.number("keyspace_hits")?;
        let total = hits + self.number("keyspace_misses")?;
        (total > 0).then_some(hits as f64 * 100.0 / total as f64)
    }

    pub fn keyspaces(&self) -> Vec<Keyspace> {
        let section = self.sections.iter().find(|s| s.name == "Keyspace");
        let fields = section.map_or(&[][..], |s| &s.fields);
        let parse = |(database, value): &(String, String)| {
            let part = |name: &str| {
                let mut parts = value.split(',').filter_map(|p| p.split_once('='));
                parts.find(|(n, _)| *n == name)?.1.parse().ok()
            };
            Some(Keyspace {
                database: database.clone(),
                keys: part("keys")?,
                expires: part("expires").unwrap_or(0),
            })
        };
        fields.iter().filter_map(parse).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_sections() {
        let text = "# Server\r\nredis_version:8.0\r\nexecutable:/a:b\r\n\r\n# Empty\r\n\r\n\
                    # Stats\r\nkeyspace_hits:3\r\nkeyspace_misses:1\r\n\
                    # Keyspace\r\ndb0:keys=10,expires=2,avg_ttl=0\r\ndb7:keys=1,expires=0\r\n";
        let report = Report::parse(&Value::BulkString(text.into()));
        let names: Vec<_> = report.sections.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Server", "Stats", "Keyspace"]);
        assert_eq!(report.get("executable"), Some("/a:b"));
        assert_eq!(report.hit_rate(), Some(75.0));
        let spaces = report.keyspaces();
        assert_eq!((spaces[0].keys, spaces[0].expires), (10, 2));
        assert_eq!(spaces[1].database, "db7");
        assert_eq!(Report::default().hit_rate(), None);
    }
}
