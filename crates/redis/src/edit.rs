//! Changes to a key.
//!
//! Before writing, it checks that what was there is still what the user was looking at.
//! `WATCH` guarantees that nobody changes it between the check and the write.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use redis::{Cmd, Pipeline, Value};
use thunderdb_core::{Text, UiError};

use crate::detail::Bytes;
use crate::lane::{Fault, Lane, server_text};
use crate::safety::READ_ONLY;

const FAILED: Text = Text::new(
    "No se ha podido guardar el cambio",
    "No s'ha pogut desar el canvi",
    "Could not save the change",
);
const UNCERTAIN: Text = Text::new(
    "Se ha perdido la conexión mientras se guardaba. Recarga la clave para ver si se ha guardado.",
    "S'ha perdut la connexió mentre es desava. Torna a carregar la clau per veure si s'ha desat.",
    "The connection was lost while saving. Reload the key to see whether it was saved.",
);
pub const CONFLICT: Text = Text::new(
    "Alguien lo ha cambiado desde que lo abriste. No se ha guardado nada: recarga la clave.",
    "Algú ho ha canviat des que ho vas obrir. No s'ha desat res: torna a carregar la clau.",
    "Someone changed it since you opened it. Nothing was saved: reload the key.",
);
pub const GONE: Text = Text::new(
    "La clave ya no existe",
    "La clau ja no existeix",
    "The key no longer exists",
);
pub const KEY_EXISTS: Text = Text::new(
    "Ya existe una clave con ese nombre",
    "Ja existeix una clau amb aquest nom",
    "A key with that name already exists",
);
pub const ITEM_EXISTS: Text = Text::new(
    "Ya hay un elemento con ese nombre",
    "Ja hi ha un element amb aquest nom",
    "An item with that name already exists",
);
pub const BAD_SCORE: Text = Text::new(
    "La puntuación tiene que ser un número",
    "La puntuació ha de ser un nombre",
    "The score must be a number",
);

/// `old` is what the user was looking at and `new` what they want; without `old` it's added and
/// without `new` it's deleted.
#[derive(Clone, Debug)]
pub enum Change {
    Text {
        old: Option<Bytes>,
        new: Bytes,
    },
    /// Field of a hash.
    Field {
        name: Bytes,
        old: Option<Bytes>,
        new: Option<Bytes>,
    },
    /// Item of a list.
    Element {
        index: u64,
        old: Bytes,
        new: Option<Bytes>,
    },
    Push {
        value: Bytes,
        front: bool,
    },
    /// Member of a set.
    Member {
        old: Option<Bytes>,
        new: Option<Bytes>,
    },
    /// Member of a zset, with its score.
    Scored {
        old: Option<(Bytes, Bytes)>,
        new: Option<(Bytes, Bytes)>,
    },
    /// New entry of a stream.
    Append(Vec<(Bytes, Bytes)>),
    /// Deletes a stream entry by its id.
    DropEntry(Bytes),
    /// New key: `first` is its contents.
    Create {
        first: Box<Change>,
        ttl: Option<Duration>,
    },
    Rename(Bytes),
    /// `None`: it never expires.
    Expire(Option<Duration>),
    Delete,
}

type Args = Vec<Vec<u8>>;

fn args(parts: &[&[u8]]) -> Args {
    parts.iter().map(|p| p.to_vec()).collect()
}

fn command(args: &Args) -> Cmd {
    let mut command = Cmd::new();
    for arg in args {
        command.arg(arg.as_slice());
    }
    command
}

/// What the server has to answer for the change to still make sense.
#[derive(Debug)]
enum Expect {
    Same(Bytes),
    /// The text isn't enough: `1` and `1.0` are the same score.
    Score(f64),
    Present,
    /// It must not exist; if it does, this is the reason.
    Absent(Text),
}

impl Expect {
    fn check(&self, reply: &Value) -> Result<(), Text> {
        let ok = match (self, reply) {
            (Self::Same(wanted), Value::BulkString(found)) => found[..] == wanted[..],
            (Self::Score(wanted), Value::BulkString(found)) => number(found) == Some(*wanted),
            (Self::Score(wanted), Value::Double(found)) => found == wanted,
            (Self::Present, Value::Int(n)) => *n > 0,
            (Self::Absent(_), Value::Nil | Value::Int(0)) => true,
            (Self::Absent(reason), _) => return Err(*reason),
            _ => false,
        };
        if ok { Ok(()) } else { Err(CONFLICT) }
    }
}

/// Score written the way Redis understands it: `inf` and `-inf` too.
pub fn number(text: &[u8]) -> Option<f64> {
    let number: f64 = std::str::from_utf8(text).ok()?.parse().ok()?;
    (!number.is_nan()).then_some(number)
}

impl Change {
    /// Prior queries and what is expected from each.
    fn expectations(&self, key: &[u8]) -> Vec<(Args, Expect)> {
        let absent = Expect::Absent(ITEM_EXISTS);
        let same = |old: &Bytes| Expect::Same(old.clone());
        let mut list = Vec::new();
        match self {
            Self::Text { old: Some(old), .. } => list.push((args(&[b"GET", key]), same(old))),
            Self::Field { name, old, .. } => {
                let expect = old.as_ref().map_or(absent, same);
                list.push((args(&[b"HGET", key, name]), expect));
            }
            Self::Element { index, old, .. } => {
                let index = index.to_string();
                list.push((args(&[b"LINDEX", key, index.as_bytes()]), same(old)));
            }
            Self::Member { old, new } => {
                if let Some(old) = old {
                    list.push((args(&[b"SISMEMBER", key, old]), Expect::Present));
                }
                if let Some(new) = new
                    && Some(new) != old.as_ref()
                {
                    list.push((args(&[b"SISMEMBER", key, new]), absent));
                }
            }
            Self::Scored { old, new } => {
                if let Some((member, score)) = old {
                    let score = number(score).map_or(Expect::Present, Expect::Score);
                    list.push((args(&[b"ZSCORE", key, member]), score));
                }
                if let Some((member, _)) = new
                    && old.as_ref().is_none_or(|(m, _)| m != member)
                {
                    list.push((args(&[b"ZSCORE", key, member]), absent));
                }
            }
            Self::Rename(new) if **new != *key => {
                list.push((args(&[b"EXISTS", new]), Expect::Absent(KEY_EXISTS)));
            }
            _ => {}
        }
        list
    }

    fn commands(&self, key: &[u8]) -> Vec<Args> {
        let mut list = Vec::new();
        match self {
            Self::Text { old, new } => {
                let mut set = args(&[b"SET", key, new]);
                if old.is_some() {
                    // A plain SET would remove the expiry.
                    set.push(b"KEEPTTL".to_vec());
                }
                list.push(set);
            }
            Self::Field { name, new, .. } => list.push(match new {
                Some(new) => args(&[b"HSET", key, name, new]),
                None => args(&[b"HDEL", key, name]),
            }),
            Self::Element { index, new, .. } => {
                let index = index.to_string();
                if let Some(new) = new {
                    list.push(args(&[b"LSET", key, index.as_bytes(), new]));
                } else {
                    // There is no command to delete by position: the item is marked and the mark deleted.
                    let mark = unique_mark();
                    list.push(args(&[b"LSET", key, index.as_bytes(), mark.as_bytes()]));
                    list.push(args(&[b"LREM", key, b"1", mark.as_bytes()]));
                }
            }
            Self::Push { value, front } => {
                let name: &[u8] = if *front { b"LPUSH" } else { b"RPUSH" };
                list.push(args(&[name, key, value]));
            }
            Self::Member { old, new } => {
                // Add first: a set that becomes empty is deleted, and its expiry with it.
                if let Some(new) = new {
                    list.push(args(&[b"SADD", key, new]));
                }
                if let Some(old) = old
                    && Some(old) != new.as_ref()
                {
                    list.push(args(&[b"SREM", key, old]));
                }
            }
            Self::Scored { old, new } => {
                if let Some((member, score)) = new {
                    list.push(args(&[b"ZADD", key, score, member]));
                }
                if let Some((member, _)) = old
                    && new.as_ref().is_none_or(|(m, _)| m != member)
                {
                    list.push(args(&[b"ZREM", key, member]));
                }
            }
            Self::Append(fields) => {
                let mut add = args(&[b"XADD", key, b"*"]);
                for (name, value) in fields {
                    add.extend([name.to_vec(), value.to_vec()]);
                }
                list.push(add);
            }
            Self::DropEntry(id) => list.push(args(&[b"XDEL", key, id])),
            Self::Create { first, ttl } => {
                list.extend(first.commands(key));
                if ttl.is_some() {
                    list.extend(Self::Expire(*ttl).commands(key));
                }
            }
            Self::Rename(new) => list.push(args(&[b"RENAME", key, new])),
            Self::Expire(None) => list.push(args(&[b"PERSIST", key])),
            Self::Expire(Some(ttl)) => {
                let ms = ttl.as_millis().max(1).to_string();
                list.push(args(&[b"PEXPIRE", key, ms.as_bytes()]));
            }
            Self::Delete => list.push(args(&[b"UNLINK", key])),
        }
        list
    }

    fn invalid(&self) -> Option<Text> {
        match self {
            Self::Scored {
                new: Some((_, score)),
                ..
            } if number(score).is_none() => Some(BAD_SCORE),
            Self::Create { first, .. } => first.invalid(),
            _ => None,
        }
    }
}

fn unique_mark() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    format!(
        "\0thunderdb-{}-{}",
        now.unwrap_or_default().as_nanos(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// Applies the whole change or nothing.
pub(crate) async fn apply(lane: &mut Lane, key: &[u8], change: &Change) -> Result<(), UiError> {
    let plain = |title| UiError::new(title, "");
    if lane.target.read_only {
        return Err(plain(READ_ONLY));
    }
    if let Some(reason) = change.invalid() {
        return Err(plain(reason));
    }
    let mut checks = change.expectations(key);
    let exists = match change {
        Change::Create { .. } => Expect::Absent(KEY_EXISTS),
        _ => Expect::Present,
    };
    checks.insert(0, (args(&[b"EXISTS", key]), exists));

    let mut transaction = Pipeline::new();
    transaction.cmd("MULTI");
    for args in change.commands(key) {
        transaction.add_command(command(&args));
    }
    transaction.cmd("EXEC");

    let mut watch = args(&[b"WATCH", key]);
    if let Change::Rename(new) = change {
        watch.push(new.to_vec());
    }
    let watch = command(&watch);

    // `WATCH` also fires if another part of the same key changes: then it is retried.
    for _ in 0..5 {
        let reused = lane.is_open();
        match lane.call(&watch).await {
            Ok(_) => {}
            // It dropped while idle: nothing has been sent yet, it can be retried.
            Err(Fault::Broken(_)) if reused => continue,
            Err(e) => return Err(e.titled(FAILED)),
        }
        for (i, (query, expect)) in checks.iter().enumerate() {
            let problem = match lane.call(&command(query)).await {
                Ok(reply) => match expect.check(&reply) {
                    Ok(()) => continue,
                    Err(_) if i == 0 && matches!(expect, Expect::Present) => plain(GONE),
                    Err(reason) => plain(reason),
                },
                Err(Fault::Refused(text)) => UiError::new(FAILED, text),
                Err(Fault::Broken(e)) => return Err(e),
            };
            // Without this the next transaction on this connection could fail.
            let _ = lane.call(&redis::cmd("UNWATCH")).await;
            return Err(problem);
        }
        let replies = match lane.pipe(&transaction).await {
            Ok(replies) => replies,
            Err(Fault::Refused(text)) => return Err(UiError::new(FAILED, text)),
            Err(Fault::Broken(e)) => return Err(UiError::new(UNCERTAIN, e.detail)),
        };
        match outcome(replies) {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(text) => return Err(UiError::new(FAILED, text)),
        }
    }
    Err(plain(CONFLICT))
}

/// `false` if it didn't run because the key changed in the meantime.
fn outcome(replies: Vec<Value>) -> Result<bool, String> {
    let mut last = Value::Nil;
    for reply in replies {
        // The first error is the one that explains the problem; EXEC's only says there was one.
        if let Value::ServerError(e) = reply {
            return Err(server_text(e));
        }
        last = reply;
    }
    let Value::Array(results) = last else {
        return Ok(false);
    };
    for result in results {
        if let Value::ServerError(e) = result {
            return Err(server_text(e));
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(text: &str) -> Bytes {
        text.as_bytes().into()
    }

    fn lines(change: &Change) -> Vec<String> {
        let join = |args: Args| {
            let parts: Vec<_> = args.iter().map(|a| String::from_utf8_lossy(a)).collect();
            parts.join(" ")
        };
        change.commands(b"k").into_iter().map(join).collect()
    }

    #[test]
    fn keeps_the_expiry_when_editing() {
        let edit = Change::Text {
            old: Some(b("1")),
            new: b("2"),
        };
        assert_eq!(lines(&edit), ["SET k 2 KEEPTTL"]);
        let create = Change::Create {
            first: Box::new(Change::Text {
                old: None,
                new: b("2"),
            }),
            ttl: Some(Duration::from_secs(5)),
        };
        assert_eq!(lines(&create), ["SET k 2", "PEXPIRE k 5000"]);
        // Changing the only member can't empty the set, not even for a moment.
        let member = Change::Member {
            old: Some(b("a")),
            new: Some(b("b")),
        };
        assert_eq!(lines(&member), ["SADD k b", "SREM k a"]);
    }

    #[test]
    fn scores_are_compared_as_numbers() {
        let expect = Expect::Score(1.5);
        assert!(expect.check(&Value::BulkString(b"1.50".to_vec())).is_ok());
        assert_eq!(expect.check(&Value::Nil), Err(CONFLICT));
        let scored = |score| Change::Scored {
            old: None,
            new: Some((b("m"), b(score))),
        };
        assert!(scored("-inf").invalid().is_none());
        assert_eq!(scored("nan").invalid(), Some(BAD_SCORE));
        assert_eq!(scored("uno").invalid(), Some(BAD_SCORE));
    }
}
