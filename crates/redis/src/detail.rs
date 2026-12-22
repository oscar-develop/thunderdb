//! A key's contents, read in pages so that size doesn't matter.

use std::sync::Arc;
use std::time::{Duration, Instant};

use redis::{Cmd, Pipeline, Value, cmd};
use thunderdb_core::search::{fold, marked};
use thunderdb_core::value::ValueDoc;
use thunderdb_core::{Text, UiError};

use crate::explorer::{KeyType, Meta, Ttl, is_glob, meta, scan_reply};
use crate::keys::display;
use crate::lane::{Fault, Lane, server_text};

/// Of a longer string only the beginning is fetched; the rest, if asked for.
pub const PREVIEW: u64 = 1024 * 1024;
/// Items per page. With big items fewer are asked for, so as not to exceed `PAGE_BYTES`.
const PAGE: u64 = 1000;
const PAGE_BYTES: u64 = 4 * 1024 * 1024;
/// When filtering, how often what was found is delivered, even if it's little.
const FILTER_SLICE: Duration = Duration::from_millis(200);
const FULL_TIMEOUT: Duration = Duration::from_secs(600);

const READ_FAILED: Text = Text::new(
    "No se ha podido leer la clave",
    "No s'ha pogut llegir la clau",
    "Could not read the key",
);

pub type Bytes = Arc<[u8]>;

/// What is known about a key without reading its contents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Head {
    pub kind: KeyType,
    pub ttl: Ttl,
    /// Bytes if it's a string; items for the other types.
    pub len: u64,
    /// What it takes up on the server, if it says.
    pub memory: Option<u64>,
}

/// Item of a collection. `name` is the field (hash), the score (zset) or the
/// id (stream); in lists and sets it is empty.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub name: Bytes,
    pub value: Bytes,
}

/// Where reading continues from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Next {
    kind: KeyType,
    at: At,
    count: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum At {
    /// Cursor of `HSCAN`, `SSCAN` or `ZSCAN`.
    Cursor(Vec<u8>),
    /// After the ones already loaded (`LRANGE`, `ZRANGE`).
    Loaded,
    /// Entries with this id or earlier.
    Before(String),
}

#[derive(Debug, Default)]
pub struct Page {
    pub items: Vec<Item>,
    /// `None` if nothing is left.
    pub next: Option<Next>,
}

#[derive(Debug)]
pub enum Body {
    /// If `doc` has fewer bytes than `Head::len`, the rest is missing.
    Text(Arc<ValueDoc>),
    Items(Page),
    /// A module's type: there is no way to show it.
    Unsupported,
}

#[derive(Debug)]
pub enum Detail {
    Found(Head, Body),
    Gone,
}

/// `None` if the key no longer exists.
pub(crate) async fn head(lane: &mut Lane, key: &[u8]) -> Result<Option<Head>, Fault> {
    let mut pipe = Pipeline::new();
    pipe.cmd("TYPE").arg(key).cmd("PTTL").arg(key);
    pipe.cmd("MEMORY").arg("USAGE").arg(key);
    let replies = lane.pipe(&pipe).await?;
    let [kind, ttl, memory] = <[Value; 3]>::try_from(replies).map_err(|_| unexpected("TYPE"))?;
    let memory = unsigned(&memory);
    let (kind, ttl) = match meta(&kind, &ttl, Instant::now()) {
        Meta::Found(kind, ttl) => (kind, ttl),
        Meta::Gone => return Ok(None),
        Meta::Denied => {
            let error = [kind, ttl].into_iter().find_map(|v| match v {
                Value::ServerError(e) => Some(server_text(e)),
                _ => None,
            });
            return Err(Fault::Refused(error.unwrap_or_default()));
        }
    };
    let length = match kind {
        KeyType::String => Some("STRLEN"),
        KeyType::Hash => Some("HLEN"),
        KeyType::List => Some("LLEN"),
        KeyType::Set => Some("SCARD"),
        KeyType::SortedSet => Some("ZCARD"),
        KeyType::Stream => Some("XLEN"),
        KeyType::Other(_) => None,
    };
    let len = match length {
        Some(length) => unsigned(&lane.call(cmd(length).arg(key)).await?),
        None => None,
    };
    Ok(Some(Head {
        kind,
        ttl,
        len: len.unwrap_or(0),
        memory,
    }))
}

pub(crate) async fn open(lane: &mut Lane, key: &[u8], filter: &str) -> Result<Detail, Fault> {
    let Some(head) = head(lane, key).await? else {
        return Ok(Detail::Gone);
    };
    let body = match &head.kind {
        KeyType::Other(_) => Body::Unsupported,
        KeyType::String => {
            let mut range = cmd("GETRANGE");
            range.arg(key).arg(0).arg(PREVIEW - 1);
            let mut bytes = blob(lane.call(&range).await?)?;
            if bytes.len() as u64 == PREVIEW {
                trim_broken_char(&mut bytes);
            }
            Body::Text(document(bytes.into()).await?)
        }
        kind => {
            let next = Next {
                kind: kind.clone(),
                at: match kind {
                    KeyType::Stream => At::Before("+".into()),
                    KeyType::List => At::Loaded,
                    // Without a filter they are read in score order.
                    KeyType::SortedSet if filter.is_empty() => At::Loaded,
                    _ => At::Cursor(b"0".to_vec()),
                },
                count: page_size(&head),
            };
            Body::Items(more(lane, key, next, filter, 0).await?)
        }
    };
    Ok(Detail::Found(head, body))
}

/// The whole string, however big.
pub(crate) async fn full(lane: &mut Lane, key: &[u8]) -> Result<Arc<ValueDoc>, Fault> {
    let reply = lane.call_within(cmd("GET").arg(key), FULL_TIMEOUT).await?;
    document(blob(reply)?.into()).await
}

/// Next page. `loaded` is how many items are already loaded.
pub(crate) async fn more(
    lane: &mut Lane,
    key: &[u8],
    mut next: Next,
    filter: &str,
    loaded: u64,
) -> Result<Page, Fault> {
    let pattern = pattern(filter);
    let wanted = (!filter.is_empty() && !is_glob(filter)).then(|| fold(filter));
    let start = Instant::now();
    let mut items = Vec::new();
    loop {
        let from = loaded + items.len() as u64;
        let reply = lane.call(&command(&next, key, &pattern, from)).await?;
        let done = match &mut next.at {
            At::Cursor(cursor) => {
                let (after, values) = scan_reply(reply).ok_or_else(|| unexpected("SCAN"))?;
                let mut found = Vec::new();
                collect(&next.kind, values, &mut found);
                if let Some(wanted) = &wanted {
                    found.retain(|item| contains(&next.kind, item, wanted));
                }
                items.append(&mut found);
                *cursor = after;
                cursor == b"0"
            }
            At::Loaded => {
                let Value::Array(values) = reply else {
                    return Err(unexpected("RANGE"));
                };
                let before = items.len();
                collect(&next.kind, values, &mut items);
                ((items.len() - before) as u64) < next.count
            }
            At::Before(id) => {
                let Value::Array(entries) = reply else {
                    return Err(unexpected("XREVRANGE"));
                };
                let received = entries.len() as u64;
                items.extend(entries.into_iter().filter_map(entry));
                match items.last().and_then(|i| previous_id(&i.name)) {
                    Some(last) if received == next.count => {
                        *id = last;
                        false
                    }
                    _ => true,
                }
            }
        };
        if done {
            return Ok(Page { items, next: None });
        }
        // With a filter there may be many rounds without results.
        if items.len() as u64 >= next.count.min(200) || start.elapsed() > FILTER_SLICE {
            let next = Some(next);
            return Ok(Page { items, next });
        }
    }
}

fn command(next: &Next, key: &[u8], pattern: &str, from: u64) -> Cmd {
    let name = match (&next.kind, &next.at) {
        (KeyType::Hash, _) => "HSCAN",
        (KeyType::Set, _) => "SSCAN",
        (KeyType::SortedSet, At::Cursor(_)) => "ZSCAN",
        (KeyType::SortedSet, _) => "ZRANGE",
        (KeyType::List, _) => "LRANGE",
        _ => "XREVRANGE",
    };
    let mut command = cmd(name);
    command.arg(key);
    match &next.at {
        At::Cursor(cursor) => {
            command.arg(cursor.as_slice());
            if !pattern.is_empty() {
                command.arg("MATCH").arg(pattern);
            }
            command.arg("COUNT").arg(next.count);
        }
        At::Loaded => {
            command.arg(from).arg(from + next.count - 1);
            if next.kind == KeyType::SortedSet {
                command.arg("WITHSCORES");
            }
        }
        At::Before(id) => {
            command.arg(id).arg("-").arg("COUNT").arg(next.count);
        }
    }
    command
}

fn collect(kind: &KeyType, values: Vec<Value>, items: &mut Vec<Item>) {
    match kind {
        KeyType::Hash => pairs(values, |field, value| {
            items.extend(item(Some(field), value));
        }),
        KeyType::SortedSet => pairs(values, |member, score| {
            items.extend(item(Some(score), member).map(|mut item| {
                if let Some(short) = short_score(&item.name) {
                    item.name = short.into_bytes().into();
                }
                item
            }));
        }),
        _ => items.extend(values.into_iter().filter_map(|v| item(None, v))),
    }
}

/// Before Redis 7, `0.1` arrives as `0.10000000000000001`: it's the same number.
fn short_score(score: &[u8]) -> Option<String> {
    let short = crate::edit::number(score)?.to_string();
    (short.len() < score.len()).then_some(short)
}

/// What the server is asked for. Without wildcards the text can be anywhere in the name, with any
/// capitals and accents: the server only looks for its longest part whose letters have no
/// accents, and `contains` checks the rest here. A pattern with a wildcard for each letter that
/// may have one would be very slow for the server on long values.
fn pattern(filter: &str) -> String {
    if filter.is_empty() || is_glob(filter) {
        return filter.to_owned();
    }
    let folded = fold(filter);
    let part = folded
        .split(|c: char| !c.is_ascii() || marked(c).next().is_some())
        .max_by_key(|part| part.len())
        .unwrap_or_default();
    if part.is_empty() {
        return String::new();
    }
    let any_case = |c: char| match c.to_ascii_uppercase() {
        upper if upper == c => c.to_string(),
        upper => format!("[{c}{upper}]"),
    };
    format!("*{}*", part.chars().map(any_case).collect::<String>())
}

/// Whether the name of the item (the field of a hash, or the member itself) has the text, already
/// folded.
fn contains(kind: &KeyType, item: &Item, folded: &str) -> bool {
    let name = match kind {
        KeyType::Hash => &item.name,
        _ => &item.value,
    };
    fold(&String::from_utf8_lossy(name)).contains(folded)
}

fn page_size(head: &Head) -> u64 {
    // Without knowing each item's size, go carefully.
    let Some(memory) = head.memory else {
        return 200;
    };
    let each = (memory / head.len.max(1)).max(1);
    (PAGE_BYTES / each).clamp(10, PAGE)
}

/// Prepares the text for display: for a big value it costs too much for the interface.
pub(crate) async fn document(bytes: Bytes) -> Result<Arc<ValueDoc>, Fault> {
    tokio::task::spawn_blocking(move || Arc::new(ValueDoc::new(bytes)))
        .await
        .map_err(|e| Fault::Refused(e.to_string()))
}

fn item(name: Option<Value>, value: Value) -> Option<Item> {
    Some(Item {
        name: match name {
            Some(name) => bytes(name)?.into(),
            None => Arc::default(),
        },
        value: bytes(value)?.into(),
    })
}

fn pairs(values: Vec<Value>, mut each: impl FnMut(Value, Value)) {
    let mut values = values.into_iter();
    while let (Some(a), Some(b)) = (values.next(), values.next()) {
        each(a, b);
    }
}

/// An entry has several fields: they are shown one per line.
fn entry(value: Value) -> Option<Item> {
    let Value::Array(parts) = value else {
        return None;
    };
    let mut parts = parts.into_iter();
    let name = bytes(parts.next()?)?;
    let mut text = String::new();
    if let Some(Value::Array(fields)) = parts.next() {
        pairs(fields, |field, value| {
            if let (Some(field), Some(value)) = (bytes(field), bytes(value)) {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&display(&field));
                text.push_str(": ");
                text.push_str(&display(&value));
            }
        });
    }
    Some(Item {
        name: name.into(),
        value: text.into_bytes().into(),
    })
}

/// The id right before. The `(` that would avoid it doesn't exist before Redis 6.2.
fn previous_id(id: &[u8]) -> Option<String> {
    let (ms, sequence) = std::str::from_utf8(id).ok()?.split_once('-')?;
    let (ms, sequence): (u64, u64) = (ms.parse().ok()?, sequence.parse().ok()?);
    Some(match sequence.checked_sub(1) {
        Some(sequence) => format!("{ms}-{sequence}"),
        None => format!("{}-{}", ms.checked_sub(1)?, u64::MAX),
    })
}

fn bytes(value: Value) -> Option<Vec<u8>> {
    match value {
        Value::BulkString(bytes) => Some(bytes),
        Value::SimpleString(text) => Some(text.into_bytes()),
        Value::Int(n) => Some(n.to_string().into_bytes()),
        Value::Double(n) => Some(n.to_string().into_bytes()),
        _ => None,
    }
}

fn blob(value: Value) -> Result<Vec<u8>, Fault> {
    if value == Value::Nil {
        return Ok(Vec::new());
    }
    bytes(value).ok_or_else(|| unexpected("GET"))
}

/// Cutting in the middle of a character would stop the text being UTF-8 and it would show as hex.
fn trim_broken_char(bytes: &mut Vec<u8>) {
    if let Err(e) = std::str::from_utf8(bytes)
        && e.error_len().is_none()
    {
        bytes.truncate(e.valid_up_to());
    }
}

fn unsigned(value: &Value) -> Option<u64> {
    match value {
        Value::Int(n) => u64::try_from(*n).ok(),
        _ => None,
    }
}

fn unexpected(command: &str) -> Fault {
    Fault::Refused(format!("{command}: ?"))
}

impl Fault {
    pub(crate) fn reading(self) -> UiError {
        self.titled(READ_FAILED)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_server_looks_for_a_part_of_the_text() {
        assert_eq!(pattern("us*"), "us*");
        assert_eq!(pattern("Campo:4"), "*:4*");
        assert_eq!(pattern("x-42"), "*[xX]-42*");
        assert_eq!(pattern("ñu"), "");
    }

    #[test]
    fn previous_stream_ids() {
        let id = |s: &str| previous_id(s.as_bytes());
        assert_eq!(id("5-3").as_deref(), Some("5-2"));
        assert_eq!(id("5-0"), Some(format!("4-{}", u64::MAX)));
        assert_eq!(id("0-0"), None);
        assert_eq!(id("x"), None);
    }

    #[test]
    fn big_elements_come_in_small_pages() {
        let head = |len, memory| Head {
            kind: KeyType::Hash,
            ttl: Ttl::Forever,
            len,
            memory,
        };
        assert_eq!(page_size(&head(1_000_000, Some(100_000_000))), 1000);
        assert_eq!(page_size(&head(100, Some(100 * 100_000))), 41);
        assert_eq!(page_size(&head(5, Some(500_000_000))), 10);
        assert_eq!(page_size(&head(5, None)), 200);
    }

    #[test]
    fn cut_text_is_still_text() {
        let mut cut = "añ".as_bytes()[..2].to_vec();
        trim_broken_char(&mut cut);
        assert_eq!(cut, b"a");
        let mut binary = vec![0xff, b'a'];
        trim_broken_char(&mut binary);
        assert_eq!(binary, [0xff, b'a']);
    }
}
