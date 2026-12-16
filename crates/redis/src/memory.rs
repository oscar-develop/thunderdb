//! Big keys and memory (SCAN + MEMORY USAGE, cancellable) and the slow log.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use redis::Value;
use thunderdb_core::link::{Emitter, RequestId};
use thunderdb_core::{Text, UiError};
use tokio_util::sync::CancellationToken;

use crate::conn::Target;
use crate::explorer::scan_reply;
use crate::lane::Lane;
use crate::session::RedisEvt;

/// Keys remembered, largest first.
pub const TOP: usize = 100;
/// Prefix groups remembered.
const PREFIXES: usize = 50;
const COUNT: u32 = 500;
/// How often progress is sent to the interface.
const EVERY: Duration = Duration::from_millis(250);

pub const ANALYZE_FAILED: Text = Text::new(
    "No se ha podido analizar la memoria",
    "No s'ha pogut analitzar la memòria",
    "Could not analyze memory",
);
pub const SLOWLOG_FAILED: Text = Text::new(
    "No se ha podido leer el registro de comandos lentos",
    "No s'ha pogut llegir el registre d'ordres lentes",
    "Could not read the slow log",
);
pub const READ_ONLY_RESET: Text = Text::new(
    "La conexión es de solo lectura: no se puede vaciar el registro",
    "La connexió és de només lectura: no es pot buidar el registre",
    "The connection is read-only: the log cannot be cleared",
);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BigKey {
    pub key: Vec<u8>,
    pub kind: String,
    pub bytes: u64,
}

/// Keys and bytes of a type or a prefix.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Group {
    pub name: String,
    pub keys: u64,
    pub bytes: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemoryReport {
    /// Keys seen so far and the ones the database has (DBSIZE at the start).
    pub scanned: u64,
    pub total: u64,
    pub bytes: u64,
    /// The largest ones, largest first.
    pub top: Vec<BigKey>,
    pub by_type: Vec<Group>,
    /// By the first part of the name, up to the separator.
    pub by_prefix: Vec<Group>,
    pub done: bool,
}

/// What is added up during the walk.
#[derive(Default)]
struct Tally {
    report: MemoryReport,
    types: HashMap<String, Group>,
    prefixes: HashMap<String, Group>,
}

impl Tally {
    fn add(&mut self, key: Vec<u8>, kind: String, bytes: u64, separator: &str) {
        let r = &mut self.report;
        r.scanned += 1;
        r.bytes += bytes;
        let group = self.types.entry(kind.clone()).or_insert_with(|| Group {
            name: kind.clone(),
            ..Group::default()
        });
        group.keys += 1;
        group.bytes += bytes;
        let prefix = prefix(&String::from_utf8_lossy(&key), separator);
        let group = self
            .prefixes
            .entry(prefix.clone())
            .or_insert_with(|| Group {
                name: prefix,
                ..Group::default()
            });
        group.keys += 1;
        group.bytes += bytes;
        // Short sorted list: inserting is cheap.
        if r.top.len() < TOP || r.top.last().is_some_and(|k| k.bytes < bytes) {
            let at = r.top.partition_point(|k| k.bytes >= bytes);
            r.top.insert(at, BigKey { key, kind, bytes });
            r.top.truncate(TOP);
        }
        // Without a limit, a name without a separator per key would make this grow without end.
        if self.prefixes.len() > PREFIXES * 40 {
            let mut groups: Vec<Group> = self.prefixes.drain().map(|(_, g)| g).collect();
            groups.sort_by_key(|g| std::cmp::Reverse(g.bytes));
            groups.truncate(PREFIXES * 20);
            self.prefixes = groups.into_iter().map(|g| (g.name.clone(), g)).collect();
        }
    }

    fn snapshot(&self, done: bool) -> MemoryReport {
        let sorted = |map: &HashMap<String, Group>, limit: usize| {
            let mut groups: Vec<Group> = map.values().cloned().collect();
            groups.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.name.cmp(&b.name)));
            groups.truncate(limit);
            groups
        };
        MemoryReport {
            by_type: sorted(&self.types, usize::MAX),
            by_prefix: sorted(&self.prefixes, PREFIXES),
            done,
            ..self.report.clone()
        }
    }
}

/// A key's group: up to the second separator (`app:session:*`), or the first if there is only
/// one (`user:*`). That way a prefix shared by everything (`app:`) doesn't lump it all into one group.
fn prefix(name: &str, separator: &str) -> String {
    if separator.is_empty() {
        return name.to_owned();
    }
    let mut cuts = name.match_indices(separator).map(|(at, _)| at);
    match (cuts.next(), cuts.next()) {
        (Some(_), Some(second)) => format!("{}{separator}*", &name[..second]),
        (Some(first), None) => format!("{}{separator}*", &name[..first]),
        _ => name.to_owned(),
    }
}

fn text(value: &Value) -> String {
    match value {
        Value::BulkString(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        Value::SimpleString(text) => text.clone(),
        Value::Okay => "OK".into(),
        Value::Int(n) => n.to_string(),
        _ => String::new(),
    }
}

/// Walks every key in the database with SCAN and asks for its size. Sends progress
/// often; stops when `token` is cancelled.
pub async fn analyze(
    target: Target,
    out: Emitter<RedisEvt>,
    id: RequestId,
    token: CancellationToken,
) {
    let separator = target.separator.clone();
    let mut lane = Lane::new(target);
    let mut tally = Tally::default();
    let fail = |e: crate::lane::Fault| RedisEvt::Memory(Err(e.titled(ANALYZE_FAILED)));
    match lane.call(&redis::cmd("DBSIZE")).await {
        Ok(Value::Int(n)) => tally.report.total = n.max(0) as u64,
        Ok(_) => {}
        Err(e) => {
            let _ = out.send(id, fail(e)).await;
            return;
        }
    }
    let mut cursor = b"0".to_vec();
    let mut sent = Instant::now();
    loop {
        if token.is_cancelled() {
            return;
        }
        let mut scan = redis::cmd("SCAN");
        scan.arg(cursor.as_slice()).arg("COUNT").arg(COUNT);
        let reply = match lane.call(&scan).await {
            Ok(reply) => reply,
            Err(e) => {
                let _ = out.send(id, fail(e)).await;
                return;
            }
        };
        let Some((next, found)) = scan_reply(reply) else {
            let e = UiError::new(ANALYZE_FAILED, "SCAN");
            let _ = out.send(id, RedisEvt::Memory(Err(e))).await;
            return;
        };
        let keys: Vec<Vec<u8>> = found
            .into_iter()
            .filter_map(|k| match k {
                Value::BulkString(k) => Some(k),
                _ => None,
            })
            .collect();
        if !keys.is_empty() {
            let mut pipe = redis::pipe();
            for key in &keys {
                pipe.cmd("TYPE").arg(key.as_slice());
                pipe.cmd("MEMORY").arg("USAGE").arg(key.as_slice());
            }
            let replies = match lane.pipe(&pipe).await {
                Ok(replies) => replies,
                Err(e) => {
                    let _ = out.send(id, fail(e)).await;
                    return;
                }
            };
            for (key, pair) in keys.into_iter().zip(replies.chunks(2)) {
                // If it was deleted between SCAN and MEMORY USAGE, the reply is nil.
                if let [kind, Value::Int(bytes)] = pair {
                    tally.add(key, text(kind), (*bytes).max(0) as u64, &separator);
                }
            }
        }
        cursor = next;
        let done = cursor == b"0";
        if done || sent.elapsed() >= EVERY {
            sent = Instant::now();
            let report = tally.snapshot(done);
            if token.is_cancelled() || out.send(id, RedisEvt::Memory(Ok(report))).await.is_err() {
                return;
            }
        }
        if done {
            return;
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlowEntry {
    pub id: i64,
    /// Seconds since 1970.
    pub time: i64,
    pub micros: i64,
    pub command: String,
    pub client: String,
}

/// Reads `SLOWLOG GET count`; with `reset`, it empties it first.
pub async fn slowlog(target: Target, count: u32, reset: bool) -> Result<Vec<SlowEntry>, UiError> {
    if reset && target.read_only {
        return Err(UiError::new(READ_ONLY_RESET, ""));
    }
    let mut lane = Lane::new(target);
    if reset {
        lane.call(redis::cmd("SLOWLOG").arg("RESET"))
            .await
            .map_err(|e| e.titled(SLOWLOG_FAILED))?;
    }
    let reply = lane
        .call(redis::cmd("SLOWLOG").arg("GET").arg(count))
        .await
        .map_err(|e| e.titled(SLOWLOG_FAILED))?;
    Ok(parse_slowlog(&reply))
}

pub fn parse_slowlog(reply: &Value) -> Vec<SlowEntry> {
    let Value::Array(entries) = reply else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|entry| {
            let Value::Array(parts) = entry else {
                return None;
            };
            let int = |i: usize| match parts.get(i) {
                Some(Value::Int(n)) => Some(*n),
                _ => None,
            };
            let command = match parts.get(3) {
                Some(Value::Array(args)) => args
                    .iter()
                    .map(|a| {
                        let t = text(a);
                        if t.is_empty() || t.contains(char::is_whitespace) {
                            format!("{t:?}")
                        } else {
                            t
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" "),
                _ => String::new(),
            };
            let client = parts.get(4).map(text).unwrap_or_default();
            let name = parts.get(5).map(text).unwrap_or_default();
            Some(SlowEntry {
                id: int(0)?,
                time: int(1)?,
                micros: int(2)?,
                command,
                client: if name.is_empty() {
                    client
                } else {
                    format!("{client} ({name})")
                },
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_biggest_and_groups() {
        let mut tally = Tally::default();
        for i in 0..250u64 {
            tally.add(format!("user:{i}").into_bytes(), "string".into(), i, ":");
        }
        tally.add(b"cola".to_vec(), "list".into(), 1000, ":");
        let report = tally.snapshot(true);
        assert_eq!(report.scanned, 251);
        assert_eq!(report.top.len(), TOP);
        assert_eq!(report.top[0].key, b"cola");
        assert_eq!(report.top[1].bytes, 249);
        assert!(report.top.windows(2).all(|w| w[0].bytes >= w[1].bytes));
        assert_eq!(report.by_type[0].name, "string");
        assert_eq!(report.by_type[0].keys, 250);
        assert_eq!(report.by_prefix[0].name, "user:*");
        assert_eq!(report.by_prefix[1].name, "cola");
        assert_eq!(report.bytes, (0..250).sum::<u64>() + 1000);
        assert_eq!(prefix("app:sesion:12:34", ":"), "app:sesion:*");
        assert_eq!(prefix("usuario:1", ":"), "usuario:*");
        assert_eq!(prefix("suelta", ":"), "suelta");
        assert_eq!(prefix("a:b", ""), "a:b");
    }

    #[test]
    fn slowlog_entries() {
        let reply = Value::Array(vec![
            Value::Array(vec![
                Value::Int(7),
                Value::Int(1_700_000_000),
                Value::Int(15000),
                Value::Array(vec![
                    Value::BulkString(b"SET".to_vec()),
                    Value::BulkString(b"a b".to_vec()),
                    Value::BulkString(b"x".to_vec()),
                ]),
                Value::BulkString(b"127.0.0.1:5000".to_vec()),
                Value::BulkString(b"thunderdb".to_vec()),
            ]),
            Value::Int(3),
        ]);
        let entries = parse_slowlog(&reply);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].command, "SET \"a b\" x");
        assert_eq!(entries[0].client, "127.0.0.1:5000 (thunderdb)");
        assert_eq!(entries[0].micros, 15000);
    }
}
