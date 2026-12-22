//! Tests against the servers in `dev/compose.yaml`:
//! `docker compose -f dev/compose.yaml up -d` and `cargo test -- --ignored`.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code outside a `test` module"
)]

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value as Json;
use thunderdb_core::link::UiLink;
use thunderdb_core::secrets::Secret;
use thunderdb_core::{Profile, UiError};
use thunderdb_redis::RedisModule;
use thunderdb_redis::conn::{ServerInfo, Target};
use thunderdb_redis::detail::{Body, Bytes, Detail, Head, Item, Next, Page};
use thunderdb_redis::edit::{self, Change};
use thunderdb_redis::explorer::{KeyType, Meta, ScanState, ScanStatus, Ttl};
use thunderdb_redis::filter::{Expiry, Kind, Narrowing};
use thunderdb_redis::keys::{RowKind, Snapshot, ViewMode};
use thunderdb_redis::ops::After;
use thunderdb_redis::pubsub::Topic;
use thunderdb_redis::safety::READ_ONLY;
use thunderdb_redis::session::{self, RedisCmd, RedisEvt, Reply, ReplyError};
use tokio::runtime::Handle;

const REDIS: u16 = 6390;
const REDIS_6: u16 = 6391;
const VALKEY: u16 = 6392;
const TLS: u16 = 6393;

fn target(port: u16, password: &str, config: &[(&str, Json)]) -> Target {
    let mut profile = Profile::new(&RedisModule);
    profile.config.insert("port".into(), port.into());
    for (key, value) in config {
        profile.config.insert((*key).into(), value.clone());
    }
    let secrets = HashMap::from([("password".to_owned(), Secret::new(password))]);
    Target::new(&profile, &secrets).unwrap()
}

struct Client(UiLink<RedisCmd, RedisEvt>);

/// Creates keys of every type with nested prefixes. Names of 8 branches × 1,000 groups.
async fn seed(c: &mut Client, total: usize) {
    const SCRIPT: &str = "local r={'sesion','usuario','pedido','cache','cola','evento','metrica','log'} \
        for i=tonumber(ARGV[1]),tonumber(ARGV[2]) do \
        local k='app:'..r[i%8+1]..':'..(i%1000)..':'..i local t=i%16 \
        if t==1 then redis.call('HSET',k,'a',i,'b',2) elseif t==2 then redis.call('RPUSH',k,1,2) \
        elseif t==3 then redis.call('SADD',k,1,2) elseif t==4 then redis.call('ZADD',k,1,'x') \
        elseif t==5 then redis.call('XADD',k,'*','a',i) elseif t==6 then redis.call('SET',k,i,'EX',3600) \
        else redis.call('SET',k,i) end end";
    for start in (0..total).step_by(10_000) {
        let end = (start + 10_000).min(total) - 1;
        c.ok(&format!("EVAL \"{SCRIPT}\" 0 {start} {end}")).await;
    }
}

/// Waits for the scan to finish and returns its state and the last view.
async fn scanned(c: &mut Client, generation: u64) -> (ScanStatus, Arc<Snapshot>) {
    let mut status = None;
    let mut last = None;
    loop {
        match c.event().await {
            RedisEvt::Keys(s) if s.generation == generation => last = Some(s),
            RedisEvt::Scan(s) if s.generation == generation && s.state != ScanState::Running => {
                status = Some(s);
                last = None;
            }
            _ => {}
        }
        // On stopping, one more view always arrives, with the latest.
        if let (Some(_), Some(_)) = (&status, &last) {
            // The status and the views travel apart: a view built before the end can still
            // arrive after it, so the last one is taken once nothing else comes.
            while let Some(event) = c.try_event(Duration::from_millis(300)).await {
                if let RedisEvt::Keys(s) = event
                    && s.generation == generation
                {
                    last = Some(s);
                }
            }
            return (status.unwrap(), last.unwrap());
        }
    }
}

fn scan(pattern: &str, generation: u64) -> RedisCmd {
    narrowed(pattern, generation, None, Expiry::Any)
}

fn narrowed(pattern: &str, generation: u64, kind: Option<Kind>, expiry: Expiry) -> RedisCmd {
    RedisCmd::Scan {
        generation,
        pattern: pattern.into(),
        narrowing: Narrowing { kind, expiry },
    }
}

impl Client {
    async fn open(target: Target) -> Self {
        let session = session::start(&Handle::current(), target, Arc::new(|| {}));
        let mut client = Self(session.link);
        let event = client.event().await;
        assert!(matches!(event, RedisEvt::Connected(_)), "{event:?}");
        client
    }

    /// The next event, if one arrives within `wait`.
    async fn try_event(&mut self, wait: Duration) -> Option<RedisEvt> {
        let limit = Instant::now() + wait;
        loop {
            let mut got = None;
            self.0.poll(Duration::ZERO, |e| got = Some(e.body));
            if got.is_some() || Instant::now() >= limit {
                return got;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }

    async fn event(&mut self) -> RedisEvt {
        let limit = Instant::now() + Duration::from_secs(20);
        loop {
            let mut got = None;
            self.0.poll(Duration::ZERO, |e| got = Some(e.body));
            if let Some(event) = got {
                return event;
            }
            assert!(Instant::now() < limit, "no answer");
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }

    fn send(&self, line: &str, confirmed: bool) {
        self.0.send(RedisCmd::Exec {
            line: line.into(),
            confirmed,
        });
    }

    async fn reply(&mut self) -> Reply {
        match self.event().await {
            RedisEvt::Reply(reply) => reply,
            other => panic!("{other:?}"),
        }
    }

    async fn run(&mut self, line: &str) -> Reply {
        self.send(line, true);
        self.reply().await
    }

    async fn ok(&mut self, line: &str) -> String {
        match self.run(line).await.result {
            Ok(text) => text,
            Err(e) => panic!("{line}: {e:?}"),
        }
    }
}

#[tokio::test]
#[ignore = "needs dev/compose.yaml"]
async fn console_against_every_server() {
    for (port, password) in [(REDIS, ""), (REDIS_6, "clave-antigua"), (VALKEY, "")] {
        let mut c = Client::open(target(port, password, &[("database", 9.into())])).await;
        c.ok("FLUSHDB").await;
        assert_eq!(c.ok(r#"SET "t:a b" "ñ \xff""#).await, "OK");
        assert_eq!(c.ok(r#"GET "t:a b""#).await, r#""ñ \xff""#);
        assert_eq!(c.ok("GET t:nada").await, "(nil)");
        c.ok("RPUSH t:l uno dos").await;
        assert_eq!(c.ok("LRANGE t:l 0 -1").await, "1) \"uno\"\n2) \"dos\"");
        assert_eq!(
            c.run("INCR t:l").await.result,
            Err(ReplyError::Server(
                "WRONGTYPE Operation against a key holding the wrong kind of value".into()
            ))
        );
        assert!(c.ok("INFO server").await.starts_with("# Server\n"));

        // Connection state: database and transaction.
        assert_eq!(c.run("SELECT 8").await.database, 8);
        assert_eq!(c.ok("EXISTS t:l").await, "(integer) 0");
        assert!(c.run("MULTI").await.in_transaction);
        let queued = c.run("SELECT 9").await;
        assert_eq!((queued.database, queued.in_transaction), (8, true));
        let done = c.run("EXEC").await;
        assert_eq!((done.database, done.in_transaction), (9, false));
        assert_eq!(c.ok("EXISTS t:l").await, "(integer) 1");

        // RESP3: the same data arrives with richer types.
        assert!(c.ok("HELLO 3").await.contains("=> "));
        c.ok("HSET t:h campo 1").await;
        assert_eq!(c.ok("HGETALL t:h").await, "1# \"campo\" => \"1\"");
        assert_eq!(c.ok("GET t:nada").await, "(nil)");
        c.ok("FLUSHDB").await;
    }
}

#[tokio::test]
#[ignore = "needs dev/compose.yaml"]
async fn dangerous_commands_are_not_sent_until_confirmed() {
    let mut c = Client::open(target(REDIS, "", &[("database", 7.into())])).await;
    c.ok("SET t:x 1").await;
    c.send("FLUSHDB", false);
    let event = c.event().await;
    assert!(
        matches!(&event, RedisEvt::NeedsConfirmation { line, .. } if line == "FLUSHDB"),
        "{event:?}"
    );
    assert_eq!(c.ok("EXISTS t:x").await, "(integer) 1");
    c.ok("FLUSHDB").await;
    assert_eq!(c.ok("EXISTS t:x").await, "(integer) 0");
}

#[tokio::test]
#[ignore = "needs dev/compose.yaml"]
async fn read_only_profiles_cannot_write() {
    for (port, password) in [(REDIS, ""), (REDIS_6, "clave-antigua"), (VALKEY, "")] {
        let config = [("read_only", true.into()), ("database", 6.into())];
        let mut c = Client::open(target(port, password, &config)).await;
        for line in [
            "SET t:x 1",
            "FLUSHALL",
            "EVAL \"return redis.call('SET','t:x','1')\" 0",
            "CONFIG SET maxmemory 1",
            "SORT t:x STORE t:y",
        ] {
            let result = c.run(line).await.result;
            assert!(
                matches!(result, Err(ReplyError::Client(..))),
                "{line}: {result:?}"
            );
        }
        assert_eq!(c.ok("DBSIZE").await, "(integer) 0");
        // It's only known to be a read because the server says so.
        assert_eq!(c.ok("PFCOUNT t:x").await, "(integer) 0");
    }
}

#[tokio::test]
#[ignore = "needs dev/compose.yaml"]
async fn a_blocked_command_can_be_cancelled() {
    let config = [("command_timeout", 1.into()), ("database", 5.into())];
    let mut c = Client::open(target(REDIS, "", &config)).await;
    c.send("BLPOP t:nunca 0", false);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let start = Instant::now();
    c.0.send(RedisCmd::Cancel);
    let reply = c.reply().await;
    assert!(matches!(reply.result, Err(ReplyError::Client(..))));
    assert!(
        reply.elapsed > Duration::from_millis(1400),
        "waits without a limit"
    );
    assert!(start.elapsed() < Duration::from_millis(200));
    // The console still works, on the same database, and the server isn't left waiting.
    assert_eq!(c.ok("PING").await, "PONG");
    assert!(c.ok("CLIENT INFO").await.contains("db=5"));
    assert!(!c.ok("CLIENT LIST").await.contains("cmd=blpop"));
}

#[tokio::test]
#[ignore = "needs dev/compose.yaml"]
async fn slow_commands_time_out_and_dropped_connections_recover() {
    let config = [("command_timeout", 1.into()), ("database", 4.into())];
    let mut c = Client::open(target(REDIS_6, "clave-antigua", &config)).await;
    let slow = c.run("DEBUG SLEEP 2").await;
    assert!(
        matches!(slow.result, Err(ReplyError::Client(..))),
        "{slow:?}"
    );
    assert!(slow.elapsed < Duration::from_millis(1500));
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(c.ok("PING").await, "PONG");

    // Another client kicks this one out halfway through a transaction. Only this one: the other tests use the
    // same server at the same time.
    let id = c.ok("CLIENT ID").await;
    let id = id.trim_start_matches("(integer) ").to_owned();
    c.ok("MULTI").await;
    let mut other = Client::open(target(REDIS_6, "clave-antigua", &[])).await;
    other.ok(&format!("CLIENT KILL ID {id}")).await;
    let lost = c.run("SET t:x 1").await;
    assert!(
        matches!(lost.result, Err(ReplyError::Client(..))),
        "{lost:?}"
    );
    assert!(!lost.in_transaction);
    assert_eq!(c.ok("EXISTS t:x").await, "(integer) 0");
    assert!(c.ok("CLIENT LIST").await.contains("db=4"));
}

#[tokio::test]
#[ignore = "needs dev/compose.yaml"]
async fn probe_explains_what_is_wrong() {
    let user = |name: &str| [("username", Json::from(name))];
    let info = |r: Result<ServerInfo, _>| r.unwrap();
    assert_eq!(
        info(target(VALKEY, "", &[]).probe().await).product,
        "Valkey"
    );
    assert!(
        info(target(REDIS, "clave-ana", &user("ana")).probe().await)
            .version
            .starts_with('8')
    );
    // This user can't run INFO: the connection works anyway.
    assert_eq!(
        info(target(REDIS, "clave-lector", &user("lector")).probe().await).version,
        ""
    );

    for bad in [
        target(REDIS, "mala", &user("ana")),
        target(REDIS_6, "mala", &[]),
        target(REDIS_6, "", &[]),
    ] {
        let e = bad.probe().await.unwrap_err();
        assert!(e.title.en.contains("password"), "{e:?}");
        assert!(!e.detail.contains("mala"), "{e:?}");
    }
    let start = Instant::now();
    target(REDIS, "", &[]).probe().await.unwrap();
    println!("connect and probe: {:?}", start.elapsed());
    let closed = target(1, "", &[("connect_timeout", 5.into())])
        .probe()
        .await
        .unwrap_err();
    assert!(!closed.detail.is_empty(), "{closed:?}");
    println!("puerto cerrado: {closed:?}");

    // There is a TLS server and it's spoken to unencrypted: it must not hang.
    let start = Instant::now();
    let plain = target(TLS, "", &[("connect_timeout", 2.into())])
        .probe()
        .await;
    println!("plain against TLS: {:?}", plain.unwrap_err());
    assert!(start.elapsed() < Duration::from_secs(5));

    // Certificate from an unknown authority: rejected.
    let tls = target(TLS, "", &[("tls", true.into())]).probe().await;
    let e = tls.unwrap_err();
    assert!(e.detail.contains("certificate"), "{e:?}");
}

/// With `SSL_CERT_FILE=dev/tls/ca.crt` the system trusts that authority.
#[tokio::test]
#[ignore = "needs dev/compose.yaml and SSL_CERT_FILE"]
async fn tls_with_a_trusted_certificate() {
    let mut c = Client::open(target(TLS, "", &[("tls", true.into())])).await;
    assert_eq!(c.ok("PING").await, "PONG");
    // The certificate is for `localhost`: another name isn't valid.
    let other = [("tls", true.into()), ("host", "127.0.0.1".into())];
    let e = target(TLS, "", &other).probe().await.unwrap_err();
    assert!(e.detail.contains("not valid for name"), "{e:?}");
}

/// Measurement, not a check: `cargo test --release -- --ignored --nocapture timing`.
#[tokio::test]
#[ignore = "needs dev/compose.yaml"]
async fn timing_of_a_huge_reply() {
    let mut c = Client::open(target(REDIS, "", &[("database", 3.into())])).await;
    c.ok("FLUSHDB").await;
    c.ok("EVAL \"for i=1,1000 do local t={} for j=1,1000 do t[j]=i*j end redis.call('RPUSH','t:big',unpack(t)) end\" 0").await;
    let big = c.run("LRANGE t:big 0 -1").await;
    let text = big.result.unwrap();
    println!(
        "1,000,000 items: {:?}, {} KB on screen",
        big.elapsed,
        text.len() / 1024
    );
    let mut total = Duration::ZERO;
    for _ in 0..1000 {
        total += c.run("GET t:nada").await.elapsed;
    }
    println!("GET: {:?} mean", total / 1000);
    c.ok("FLUSHDB").await;
}

#[tokio::test]
#[ignore = "needs dev/compose.yaml"]
async fn explorer_scans_filters_and_inspects() {
    for (port, password) in [(REDIS, ""), (REDIS_6, "clave-antigua"), (VALKEY, "")] {
        let config = [("database", 2.into()), ("read_only", true.into())];
        let mut writer = Client::open(target(port, password, &config[..1])).await;
        writer.ok("FLUSHDB").await;
        seed(&mut writer, 16_000).await;
        writer.ok("SET suelta 1").await;

        let mut c = Client::open(target(port, password, &config)).await;
        c.0.send(scan("", 1));
        let (status, s) = scanned(&mut c, 1).await;
        assert_eq!(status.state, ScanState::Done);
        assert_eq!(
            (s.total, s.len(), status.database_size),
            (16_001, 2, Some(16_001))
        );
        c.0.send(RedisCmd::Toggle((*b"app:").into()));
        c.0.send(RedisCmd::Toggle((*b"app:cola:").into()));
        let mut s = s;
        while s.len() < 10 + 125 {
            if let RedisEvt::Keys(next) = c.event().await {
                s = next;
            }
        }

        c.0.send(scan("app:cola:1??:*", 2));
        let (_, s) = scanned(&mut c, 2).await;
        assert!(s.total > 100 && s.total < 2_000, "{}", s.total);
        c.0.send(scan("suelta", 3));
        assert_eq!(scanned(&mut c, 3).await.1.total, 1);
        c.0.send(scan("no-existe", 4));
        assert_eq!(scanned(&mut c, 4).await.1.total, 0);
        c.0.send(scan("nada:*", 5));
        assert_eq!(scanned(&mut c, 5).await.1.total, 0);

        // By type, on the server, and by expiry, key by key.
        let cases = [
            ("", Some(Kind::Hash), Expiry::Any, 1_000),
            ("app:usuario:*", Some(Kind::Hash), Expiry::Any, 1_000),
            ("app:sesion:*", Some(Kind::Hash), Expiry::Any, 0),
            ("", None, Expiry::Within(3_600), 1_000),
            ("", None, Expiry::Within(60), 0),
            ("", None, Expiry::Beyond(60), 1_000),
            ("", Some(Kind::String), Expiry::Never, 10_001),
            ("", None, Expiry::Never, 15_001),
            // An exact name is checked on its own.
            ("suelta", Some(Kind::String), Expiry::Never, 1),
            ("suelta", Some(Kind::Hash), Expiry::Any, 0),
            ("suelta", None, Expiry::Expires, 0),
        ];
        for (generation, (pattern, kind, expiry, total)) in (100..).zip(cases) {
            c.0.send(narrowed(pattern, generation, kind, expiry));
            let (status, s) = scanned(&mut c, generation).await;
            assert_eq!(status.state, ScanState::Done);
            assert_eq!(s.total, total, "{port} {pattern} {kind:?} {expiry:?}");
        }

        // One of each type, one that expires and one that doesn't exist.
        let keys = (1..=8).map(|i| {
            let root = [
                "sesion", "usuario", "pedido", "cache", "cola", "evento", "metrica", "log",
            ][i % 8];
            let key = if i == 8 {
                "nada".into()
            } else {
                format!("app:{root}:{i}:{i}")
            };
            (i as u32, key.into_bytes().into_boxed_slice())
        });
        c.0.send(RedisCmd::Inspect {
            generation: 5,
            keys: keys.collect(),
        });
        let reply = loop {
            if let RedisEvt::Meta(reply) = c.event().await {
                break reply;
            }
        };
        let metas = reply.result.unwrap();
        let kinds: Vec<_> = metas
            .iter()
            .map(|(_, m)| match m {
                Meta::Found(kind, ttl) => Some((kind.clone(), *ttl != Ttl::Forever)),
                _ => None,
            })
            .collect();
        assert_eq!(
            kinds,
            [
                Some((KeyType::Hash, false)),
                Some((KeyType::List, false)),
                Some((KeyType::Set, false)),
                Some((KeyType::SortedSet, false)),
                Some((KeyType::Stream, false)),
                Some((KeyType::String, true)),
                Some((KeyType::String, false)),
                None,
            ]
        );
        assert_eq!(metas[7].1, Meta::Gone);
        writer.ok("FLUSHDB").await;
    }
}

#[tokio::test]
#[ignore = "needs dev/compose.yaml"]
async fn scan_pauses_and_continues_without_losing_keys() {
    let config = [("database", 1.into()), ("scan_limit", 20_000.into())];
    let mut c = Client::open(target(REDIS, "", &config)).await;
    c.ok("FLUSHDB").await;
    seed(&mut c, 50_000).await;
    c.0.send(scan("", 1));
    let (status, s) = scanned(&mut c, 1).await;
    assert_eq!(status.state, ScanState::Limit);
    assert!((20_000..25_000).contains(&s.total), "{}", s.total);
    // Stop halfway through a round and continue, many times.
    let mut stops = 0;
    let total = loop {
        c.0.send(RedisCmd::ResumeScan);
        tokio::time::sleep(Duration::from_millis(3)).await;
        c.0.send(RedisCmd::StopScan);
        let (status, s) = scanned(&mut c, 1).await;
        stops += u32::from(status.state == ScanState::Stopped);
        if status.state == ScanState::Done {
            break s.total;
        }
    };
    println!("paradas: {stops}");
    assert_eq!(total, 50_000);
    c.ok("FLUSHDB").await;
}

/// Measurement with a million keys of every type.
#[tokio::test]
#[ignore = "needs dev/compose.yaml"]
async fn timing_of_a_million_keys() {
    let mut c = Client::open(target(REDIS, "", &[])).await;
    if c.ok("DBSIZE").await != "(integer) 1000000" {
        c.ok("FLUSHDB").await;
        seed(&mut c, 1_000_000).await;
    }
    let start = Instant::now();
    c.0.send(scan("", 1));
    let first = loop {
        if let RedisEvt::Keys(s) = c.event().await {
            break s;
        }
    };
    println!("first {} keys: {:?}", first.total, start.elapsed());
    let mut views = 0;
    let s = loop {
        if let RedisEvt::Keys(s) = c.event().await {
            views += 1;
            if s.total == 1_000_000 {
                break s;
            }
        }
    };
    println!("1,000,000 keys: {:?}, {views} views", start.elapsed());
    assert!(matches!(
        s.row(0).unwrap().kind,
        RowKind::Branch {
            count: 1_000_000,
            ..
        }
    ));
    for (name, cmd) in [
        ("lista", RedisCmd::SetMode(ViewMode::List)),
        ("filtro", RedisCmd::SetFilter("usuario 77".into())),
    ] {
        let start = Instant::now();
        let layout = s.layout;
        c.0.send(cmd);
        while !matches!(c.event().await, RedisEvt::Keys(s) if s.layout > layout) {}
        println!("{name}: {:?}", start.elapsed());
    }
}

// --- Detail, editing, INFO and Pub/Sub

const SERVERS: [(u16, &str); 3] = [(REDIS, ""), (REDIS_6, "clave-antigua"), (VALKEY, "")];

fn b(text: &str) -> Bytes {
    text.as_bytes().into()
}

impl Client {
    /// Waits for the first event of interest; the others are dropped.
    async fn wait<T>(&mut self, mut wanted: impl FnMut(RedisEvt) -> Option<T>) -> T {
        loop {
            if let Some(found) = wanted(self.event().await) {
                return found;
            }
        }
    }

    async fn open_key(&mut self, key: &str, filter: &str) -> Result<Detail, UiError> {
        self.0.send(RedisCmd::Open {
            key: b(key),
            filter: filter.into(),
        });
        self.wait(|e| match e {
            RedisEvt::Detail(d) => Some(d),
            _ => None,
        })
        .await
    }

    async fn items(&mut self, key: &str, filter: &str) -> (Head, Page) {
        match self.open_key(key, filter).await {
            Ok(Detail::Found(head, Body::Items(page))) => (head, page),
            other => panic!("{other:?}"),
        }
    }

    async fn next_page(&mut self, key: &str, filter: &str, next: Next, loaded: usize) -> Page {
        self.0.send(RedisCmd::More {
            key: b(key),
            next,
            filter: filter.into(),
            loaded: loaded as u64,
        });
        self.wait(|e| match e {
            RedisEvt::Page(p) => Some(p.unwrap()),
            _ => None,
        })
        .await
    }

    async fn edit(&mut self, key: &str, change: Change) -> Result<After, UiError> {
        self.0.send(RedisCmd::Edit {
            key: b(key),
            change,
        });
        self.wait(|e| match e {
            RedisEvt::Edited(r) => Some(r),
            _ => None,
        })
        .await
    }

    async fn create(&mut self, key: &str, first: Change) {
        let first = Box::new(first);
        let after = self.edit(key, Change::Create { first, ttl: None }).await;
        assert!(matches!(after, Ok(After::Found(_))), "{key}: {after:?}");
    }
}

fn texts(page: &Page) -> Vec<String> {
    let text = |b: &Bytes| String::from_utf8_lossy(b).into_owned();
    let line = |i: &Item| format!("{}={}", text(&i.name), text(&i.value));
    page.items.iter().map(line).collect()
}

fn failed(result: Result<After, UiError>) -> thunderdb_core::Text {
    result.unwrap_err().title
}

#[tokio::test]
#[ignore = "needs dev/compose.yaml"]
async fn every_type_can_be_created_edited_and_deleted() {
    for (port, password) in SERVERS {
        let mut c = Client::open(target(port, password, &[("database", 3.into())])).await;
        c.ok("FLUSHDB").await;

        // Text: the expiry is kept and a change by someone else is detected.
        let first = Box::new(Change::Text {
            old: None,
            new: b("uno"),
        });
        let ttl = Some(Duration::from_secs(1000));
        let create = Change::Create { first, ttl };
        assert!(c.edit("t", create.clone()).await.is_ok());
        assert_eq!(failed(c.edit("t", create).await), edit::KEY_EXISTS);
        let text = |old: &str, new: &str| Change::Text {
            old: Some(b(old)),
            new: b(new),
        };
        let Ok(After::Found(head)) = c.edit("t", text("uno", "dós")).await else {
            panic!("not saved");
        };
        assert_eq!((head.len, &head.kind), (4, &KeyType::String));
        assert!(matches!(head.ttl, Ttl::Expires(_)));
        assert!(head.memory.is_some());
        assert_eq!(
            failed(c.edit("t", text("uno", "tres")).await),
            edit::CONFLICT
        );
        let Ok(Detail::Found(_, Body::Text(doc))) = c.open_key("t", "").await else {
            panic!("not text");
        };
        assert_eq!(doc.bytes(), "dós".as_bytes());
        let Ok(After::Found(head)) = c.edit("t", Change::Expire(None)).await else {
            panic!("the expiry was not changed");
        };
        assert_eq!(head.ttl, Ttl::Forever);

        // Hash.
        let field = |name: &str, old: Option<&str>, new: Option<&str>| Change::Field {
            name: b(name),
            old: old.map(b),
            new: new.map(b),
        };
        c.create("h", field("a", None, Some("1"))).await;
        assert!(c.edit("h", field("b", None, Some("2"))).await.is_ok());
        assert_eq!(
            failed(c.edit("h", field("b", None, Some("3"))).await),
            edit::ITEM_EXISTS
        );
        assert!(c.edit("h", field("b", Some("2"), Some("3"))).await.is_ok());
        assert_eq!(
            failed(c.edit("h", field("b", Some("2"), None)).await),
            edit::CONFLICT
        );
        assert!(c.edit("h", field("a", Some("1"), None)).await.is_ok());
        let (head, page) = c.items("h", "").await;
        assert_eq!((head.len, texts(&page)), (1, vec!["b=3".into()]));
        assert!(page.next.is_none());

        // The filter ignores capitals and accents, also when the server can't look for any part.
        assert!(
            c.edit("h", field("Logística", None, Some("5")))
                .await
                .is_ok()
        );
        assert!(c.edit("h", field("lost", None, Some("5"))).await.is_ok());
        for text in ["logis", "LOGÍ", "Ó", "logística"] {
            let found = texts(&c.items("h", text).await.1);
            let wanted = if text == "Ó" { 2 } else { 1 };
            assert_eq!(found.len(), wanted, "{text}: {found:?}");
        }

        // List, with repeated values: the one at that position is deleted and not another equal one.
        let push = |value: &str, front| Change::Push {
            value: b(value),
            front,
        };
        c.create("l", push("x", false)).await;
        for (value, front) in [("y", false), ("x", false), ("z", true), ("x", false)] {
            assert!(c.edit("l", push(value, front)).await.is_ok());
        }
        assert_eq!(
            texts(&c.items("l", "").await.1),
            ["=z", "=x", "=y", "=x", "=x"]
        );
        let element = |index, old: &str, new: Option<&str>| Change::Element {
            index,
            old: b(old),
            new: new.map(b),
        };
        assert!(c.edit("l", element(3, "x", None)).await.is_ok());
        assert!(c.edit("l", element(2, "y", Some("w"))).await.is_ok());
        assert_eq!(
            failed(c.edit("l", element(0, "x", None)).await),
            edit::CONFLICT
        );
        assert_eq!(
            failed(c.edit("l", element(9, "x", None)).await),
            edit::CONFLICT
        );
        assert_eq!(texts(&c.items("l", "").await.1), ["=z", "=x", "=w", "=x"]);

        // Set.
        let member = |old: Option<&str>, new: Option<&str>| Change::Member {
            old: old.map(b),
            new: new.map(b),
        };
        c.create("s", member(None, Some("a"))).await;
        assert_eq!(
            failed(c.edit("s", member(None, Some("a"))).await),
            edit::ITEM_EXISTS
        );
        assert!(c.edit("s", member(Some("a"), Some("b"))).await.is_ok());
        assert_eq!(
            failed(c.edit("s", member(Some("a"), None)).await),
            edit::CONFLICT
        );
        assert_eq!(texts(&c.items("s", "").await.1), ["=b"]);
        // Removing the last one makes the key disappear.
        assert_eq!(c.edit("s", member(Some("b"), None)).await, Ok(After::Gone));
        assert!(matches!(c.open_key("s", "").await, Ok(Detail::Gone)));
        assert_eq!(
            failed(c.edit("s", member(None, Some("c"))).await),
            edit::GONE
        );

        // Zset: in score order.
        let scored = |old: Option<(&str, &str)>, new: Option<(&str, &str)>| Change::Scored {
            old: old.map(|(m, s)| (b(m), b(s))),
            new: new.map(|(m, s)| (b(m), b(s))),
        };
        c.create("z", scored(None, Some(("a", "0.1")))).await;
        assert!(c.edit("z", scored(None, Some(("b", "-inf")))).await.is_ok());
        assert!(c.edit("z", scored(None, Some(("c", "3")))).await.is_ok());
        assert_eq!(texts(&c.items("z", "").await.1), ["-inf=b", "0.1=a", "3=c"]);
        // With a filter the score arrives through another command, maybe in another format.
        let (_, page) = c.items("z", "a").await;
        let score = String::from_utf8_lossy(&page.items[0].name).into_owned();
        let change = scored(Some(("a", &score)), Some(("d", "5")));
        assert!(c.edit("z", change).await.is_ok());
        assert_eq!(texts(&c.items("z", "").await.1), ["-inf=b", "3=c", "5=d"]);
        assert_eq!(
            failed(c.edit("z", scored(Some(("c", "4")), None)).await),
            edit::CONFLICT
        );
        assert_eq!(
            failed(
                c.edit("z", scored(Some(("c", "3")), Some(("c", "x"))))
                    .await
            ),
            edit::BAD_SCORE
        );

        // Stream: newest first.
        c.create(
            "x",
            Change::Append(vec![(b("a"), b("1")), (b("b"), b("2"))]),
        )
        .await;
        assert!(
            c.edit("x", Change::Append(vec![(b("c"), b("3"))]))
                .await
                .is_ok()
        );
        let (_, page) = c.items("x", "").await;
        assert_eq!(&*page.items[0].value, b"c: 3");
        assert_eq!(&*page.items[1].value, b"a: 1\nb: 2");
        let drop = Change::DropEntry(page.items[0].name.clone());
        assert!(c.edit("x", drop).await.is_ok());
        assert_eq!(c.items("x", "").await.1.items.len(), 1);

        // Name and delete.
        assert_eq!(
            failed(c.edit("t", Change::Rename(b("h"))).await),
            edit::KEY_EXISTS
        );
        let renamed = c.edit("t", Change::Rename(b("t2"))).await;
        assert!(matches!(renamed, Ok(After::Found(_))));
        assert_eq!(c.edit("t2", Change::Delete).await, Ok(After::Gone));
        assert_eq!(failed(c.edit("t2", Change::Delete).await), edit::GONE);

        // Read-only: you can look, not touch.
        let config = [("database", 3.into()), ("read_only", true.into())];
        let mut r = Client::open(target(port, password, &config)).await;
        assert_eq!(r.items("l", "").await.1.items.len(), 4);
        assert_eq!(failed(r.edit("l", Change::Delete).await), READ_ONLY);
        r.0.send(RedisCmd::Publish {
            channel: "c".into(),
            message: "m".into(),
        });
        let published = r.wait(|e| match e {
            RedisEvt::Published(p) => Some(p),
            _ => None,
        });
        assert_eq!(published.await.unwrap_err().title, READ_ONLY);
        assert_eq!(c.ok("DBSIZE").await, "(integer) 4");
        c.ok("FLUSHDB").await;
    }
}

#[tokio::test]
#[ignore = "needs dev/compose.yaml"]
async fn big_collections_are_read_by_pages() {
    const TOTAL: usize = 5_000;
    const FILL: &str = "for i=1,5000 do redis.call('HSET','h','f'..i,i) redis.call('RPUSH','l',i) \
        redis.call('SADD','s','m'..i) redis.call('ZADD','z',i,'m'..i) \
        redis.call('XADD','x','7-'..i,'n',i) end";
    for (port, password) in SERVERS {
        let mut c = Client::open(target(port, password, &[("database", 4.into())])).await;
        c.ok("FLUSHDB").await;
        c.ok(&format!("EVAL \"{FILL}\" 0")).await;
        for (key, filter, expected) in [
            ("h", "", TOTAL),
            ("l", "", TOTAL),
            ("s", "", TOTAL),
            ("z", "", TOTAL),
            ("x", "", TOTAL),
            // f777 and f1777, f2777…
            ("h", "777", 5),
            ("z", "m49?9", 10),
            ("s", "nada", 0),
        ] {
            let (head, page) = c.items(key, filter).await;
            assert_eq!(head.len as usize, TOTAL);
            let Page {
                mut items,
                mut next,
            } = page;
            while let Some(from) = next {
                assert!(items.len() <= TOTAL, "{key}: no termina");
                let page = c.next_page(key, filter, from, items.len()).await;
                items.extend(page.items);
                next = page.next;
            }
            let unique: HashSet<_> = items.iter().map(|i| (&i.name, &i.value)).collect();
            assert_eq!(unique.len(), expected, "{key} {filter} on {port}");
        }
        c.ok("FLUSHDB").await;
    }
}

#[tokio::test]
#[ignore = "needs dev/compose.yaml"]
async fn a_branch_can_be_deleted() {
    let mut c = Client::open(target(REDIS, "", &[("database", 5.into())])).await;
    c.ok("FLUSHDB").await;
    seed(&mut c, 16_000).await;
    c.0.send(scan("", 1));
    let (_, snapshot) = scanned(&mut c, 1).await;
    c.0.send(RedisCmd::Toggle((*b"app:").into()));
    let snapshot = c
        .wait(|e| match e {
            RedisEvt::Keys(s) if s.len() > snapshot.len() => Some(s),
            _ => None,
        })
        .await;
    // Row 1: `app:cache:`, with one in eight.
    assert_eq!(snapshot.full_name(1), Some(&b"app:cache:"[..]));
    c.ok("SET app:cache:nueva 1").await;
    c.0.send(RedisCmd::DeleteBranch { snapshot, row: 1 });
    let status = c
        .wait(|e| match e {
            RedisEvt::Deleting(s) if s.end.is_some() => Some(s),
            _ => None,
        })
        .await;
    assert_eq!((status.deleted, status.total), (2_000, 2_000));
    let total = |e| match e {
        RedisEvt::Keys(s) if s.total == 14_000 => Some(()),
        _ => None,
    };
    c.wait(total).await;
    // The one that wasn't visible is still there.
    assert_eq!(c.ok("DBSIZE").await, "(integer) 14001");
    c.ok("FLUSHDB").await;
}

#[tokio::test]
#[ignore = "needs dev/compose.yaml"]
async fn server_report_and_messages() {
    for (port, password) in SERVERS {
        let mut c = Client::open(target(port, password, &[])).await;
        c.0.send(RedisCmd::Info);
        let report = c
            .wait(|e| match e {
                RedisEvt::Info(r) => Some(r.unwrap()),
                _ => None,
            })
            .await;
        assert!(report.number("used_memory").is_some_and(|m| m > 0));

        let listening = |e| match e {
            RedisEvt::Listening(l) => Some(l),
            _ => None,
        };
        for (name, pattern) in [("avisos", false), ("ped*", true)] {
            let name = name.into();
            c.0.send(RedisCmd::Subscribe(Topic { name, pattern }));
            let state = c.wait(listening).await;
            assert!(state.connected && state.error.is_none(), "{state:?}");
        }
        let mut other = Client::open(target(port, password, &[])).await;
        let publish = |c: &Client, channel: &str, message: &str| {
            c.0.send(RedisCmd::Publish {
                channel: channel.into(),
                message: message.into(),
            });
        };
        publish(&other, "avisos", "hola");
        let received = other.wait(|e| match e {
            RedisEvt::Published(p) => Some(p.unwrap()),
            _ => None,
        });
        assert_eq!(received.await, 1);
        let messages = |e| match e {
            RedisEvt::Messages(batch) => Some(batch.messages),
            _ => None,
        };
        assert_eq!(&*c.wait(messages).await[0].payload, b"hola");

        // If the connection is cut it comes back by itself and keeps listening to the same.
        other.ok("CLIENT KILL TYPE pubsub").await;
        let state = c.wait(listening).await;
        assert!(!state.connected && state.topics.len() == 2);
        assert!(c.wait(listening).await.connected);
        publish(&other, "pedidos", "\u{f1}");
        let message = c.wait(messages).await.remove(0);
        assert_eq!(
            (&*message.channel, &*message.payload),
            (&b"pedidos"[..], "ñ".as_bytes())
        );

        let topic = Topic {
            name: "ped*".into(),
            pattern: true,
        };
        c.0.send(RedisCmd::Unsubscribe(topic));
        assert_eq!(c.wait(listening).await.topics.len(), 1);
    }
}

/// Measurements with very large data.
#[tokio::test]
#[ignore = "needs dev/compose.yaml"]
async fn timing_of_big_values() {
    let mut c = Client::open(target(REDIS, "", &[("database", 6.into())])).await;
    c.ok("FLUSHDB").await;
    c.ok("SETRANGE grande 104857599 x").await;
    let fill = |from: usize| {
        format!(
            "EVAL \"for i={from},{} do redis.call('HSET','hash','campo:'..i,'valor '..i) end\" 0",
            from + 99_999
        )
    };
    for from in (0..1_000_000).step_by(100_000) {
        c.ok(&fill(from)).await;
    }
    for (name, key, filter) in [
        ("open a 100 MB string", "grande", ""),
        ("open a hash of 1,000,000", "hash", ""),
    ] {
        let start = Instant::now();
        c.open_key(key, filter).await.unwrap();
        println!("{name}: {:?}", start.elapsed());
    }
    let start = Instant::now();
    c.0.send(RedisCmd::LoadFull(b("grande")));
    let doc = c
        .wait(|e| match e {
            RedisEvt::Full(d) => Some(d.unwrap()),
            _ => None,
        })
        .await;
    assert_eq!(doc.bytes().len(), 100 * 1024 * 1024);
    println!("cargarlo entero: {:?}", start.elapsed());

    let start = Instant::now();
    let (
        _,
        Page {
            mut items,
            mut next,
        },
    ) = c.items("hash", "999999").await;
    while let Some(from) = next {
        let page = c.next_page("hash", "999999", from, 0).await;
        items.extend(page.items);
        next = page.next;
    }
    println!("find a field: {:?}, {}", start.elapsed(), items.len());
    c.ok("FLUSHDB").await;

    let topic = Topic {
        name: "rapido".into(),
        pattern: false,
    };
    c.0.send(RedisCmd::Subscribe(topic));
    c.wait(|e| matches!(e, RedisEvt::Listening(_)).then_some(()))
        .await;
    let start = Instant::now();
    c.send(
        "EVAL \"for i=1,200000 do redis.call('PUBLISH','rapido',i) end\" 0",
        true,
    );
    let (mut received, mut dropped) = (0, 0);
    while received + dropped < 200_000 {
        c.wait(|e| match e {
            RedisEvt::Messages(batch) => {
                received += batch.messages.len() as u64;
                dropped += batch.dropped;
                Some(())
            }
            _ => None,
        })
        .await;
    }
    println!(
        "200.000 mensajes: {:?}, {dropped} descartados",
        start.elapsed()
    );

    // The burst's reply may have arrived before or after the messages.
    tokio::time::sleep(Duration::from_millis(300)).await;
    c.0.poll(Duration::from_secs(1), |_| {});

    // Sustained rate: 10,000 per second for 3 seconds.
    let start = Instant::now();
    let mut every = tokio::time::interval(Duration::from_millis(50));
    let (mut received, mut dropped) = (0, 0);
    let (mut sent, mut answered) = (0, 0);
    while received + dropped < 30_000 || answered < 60 {
        // Like in the interface, no other command is sent until the previous one answers.
        if sent < 60 && sent == answered {
            every.tick().await;
            c.send(
                "EVAL \"for i=1,500 do redis.call('PUBLISH','rapido',i) end\" 0",
                true,
            );
            sent += 1;
        }
        match c.event().await {
            RedisEvt::Messages(batch) => {
                received += batch.messages.len() as u64;
                dropped += batch.dropped;
            }
            RedisEvt::Reply(reply) => {
                reply.result.unwrap();
                answered += 1;
            }
            other => panic!("{other:?}"),
        }
    }
    println!(
        "30,000 messages at 10,000 per second: {:?}, {dropped} dropped",
        start.elapsed()
    );
    assert_eq!(dropped, 0);
}

/// Big keys: walks the whole database and sorts by size. Slow log: reads and
/// empties it (and doesn't empty it when read-only).
#[tokio::test]
#[ignore = "needs dev/compose.yaml"]
async fn memory_analysis_and_slowlog() {
    let mut c = Client::open(target(REDIS, "", &[("database", 12.into())])).await;
    c.ok("FLUSHDB").await;
    c.ok("EVAL \"for i=1,3000 do redis.call('SET','u:'..i,'x') end redis.call('RPUSH','cola',unpack({1,2,3})) for i=1,20 do redis.call('RPUSH','cola',string.rep('y',1000)) end return 1\" 0").await;
    c.0.send(RedisCmd::Analyze);
    let report = loop {
        if let RedisEvt::Memory(result) = c.event().await {
            let report = result.unwrap();
            if report.done {
                break report;
            }
        }
    };
    assert_eq!(report.total, 3001);
    assert_eq!(report.scanned, 3001);
    assert_eq!(report.top.len(), thunderdb_redis::memory::TOP);
    assert_eq!(report.top[0].key, b"cola");
    assert_eq!(report.top[0].kind, "list");
    assert_eq!(report.by_prefix[0].name, "u:*");
    assert_eq!(report.by_prefix[0].keys, 3000);
    assert_eq!(report.by_type.iter().map(|g| g.keys).sum::<u64>(), 3001);

    // Without touching slowlog-log-slower-than, which is server-wide: a script that takes a while.
    let slow = "EVAL \"local x = 0 for i = 1, 20000000 do x = x + i end return 'marca-lenta'\" 0";
    c.ok(slow).await;
    c.0.send(RedisCmd::SlowLog { reset: false });
    let entries = loop {
        if let RedisEvt::SlowLog(result) = c.event().await {
            break result.unwrap();
        }
    };
    assert!(
        entries.iter().any(|e| e.command.contains("marca-lenta")),
        "{entries:?}"
    );
    c.0.send(RedisCmd::SlowLog { reset: true });
    let entries = loop {
        if let RedisEvt::SlowLog(result) = c.event().await {
            break result.unwrap();
        }
    };
    assert!(!entries.iter().any(|e| e.command.contains("marca-lenta")));
    c.ok("FLUSHDB").await;

    let read_only = [("read_only", true.into()), ("database", 12.into())];
    let mut r = Client::open(target(REDIS, "", &read_only)).await;
    r.0.send(RedisCmd::SlowLog { reset: true });
    loop {
        if let RedisEvt::SlowLog(result) = r.event().await {
            assert!(result.is_err());
            break;
        }
    }
}
