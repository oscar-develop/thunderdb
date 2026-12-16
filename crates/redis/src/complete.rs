//! Console autocomplete: command names, subcommands (`CONFIG GET`, `CLIENT LIST`…)
//! and the syntax of the command being typed.

use std::ops::Range;

/// Command, its arguments as Redis's documentation writes them, and its group.
/// Those with subcommands carry the full name: `CONFIG GET`.
pub const COMMANDS: &[(&str, &str, &str)] = &[
    // Strings
    ("APPEND", "key value", "string"),
    ("DECR", "key", "string"),
    ("DECRBY", "key decrement", "string"),
    ("GET", "key", "string"),
    ("GETDEL", "key", "string"),
    (
        "GETEX",
        "key [EX seconds | PX ms | EXAT ts | PXAT ts | PERSIST]",
        "string",
    ),
    ("GETRANGE", "key start end", "string"),
    ("GETSET", "key value", "string"),
    ("INCR", "key", "string"),
    ("INCRBY", "key increment", "string"),
    ("INCRBYFLOAT", "key increment", "string"),
    (
        "LCS",
        "key1 key2 [LEN] [IDX] [MINMATCHLEN len] [WITHMATCHLEN]",
        "string",
    ),
    ("MGET", "key [key ...]", "string"),
    ("MSET", "key value [key value ...]", "string"),
    ("MSETNX", "key value [key value ...]", "string"),
    ("PSETEX", "key milliseconds value", "string"),
    (
        "SET",
        "key value [NX | XX] [GET] [EX seconds | PX ms | KEEPTTL]",
        "string",
    ),
    ("SETEX", "key seconds value", "string"),
    ("SETNX", "key value", "string"),
    ("SETRANGE", "key offset value", "string"),
    ("STRLEN", "key", "string"),
    // Bits
    ("BITCOUNT", "key [start end [BYTE | BIT]]", "bitmap"),
    (
        "BITFIELD",
        "key [GET type offset] [SET type offset value] [INCRBY type offset n]",
        "bitmap",
    ),
    (
        "BITOP",
        "AND | OR | XOR | NOT destkey key [key ...]",
        "bitmap",
    ),
    ("BITPOS", "key bit [start [end [BYTE | BIT]]]", "bitmap"),
    ("GETBIT", "key offset", "bitmap"),
    ("SETBIT", "key offset value", "bitmap"),
    // Keys
    ("COPY", "source destination [DB db] [REPLACE]", "keys"),
    ("DEL", "key [key ...]", "keys"),
    ("DUMP", "key", "keys"),
    ("EXISTS", "key [key ...]", "keys"),
    ("EXPIRE", "key seconds [NX | XX | GT | LT]", "keys"),
    (
        "EXPIREAT",
        "key unix-time-seconds [NX | XX | GT | LT]",
        "keys",
    ),
    ("EXPIRETIME", "key", "keys"),
    ("KEYS", "pattern", "keys"),
    ("MOVE", "key db", "keys"),
    ("OBJECT ENCODING", "key", "keys"),
    ("OBJECT FREQ", "key", "keys"),
    ("OBJECT IDLETIME", "key", "keys"),
    ("OBJECT REFCOUNT", "key", "keys"),
    ("PERSIST", "key", "keys"),
    ("PEXPIRE", "key milliseconds [NX | XX | GT | LT]", "keys"),
    ("PEXPIREAT", "key unix-time-ms [NX | XX | GT | LT]", "keys"),
    ("PEXPIRETIME", "key", "keys"),
    ("PTTL", "key", "keys"),
    ("RANDOMKEY", "", "keys"),
    ("RENAME", "key newkey", "keys"),
    ("RENAMENX", "key newkey", "keys"),
    ("RESTORE", "key ttl serialized-value [REPLACE]", "keys"),
    (
        "SCAN",
        "cursor [MATCH pattern] [COUNT count] [TYPE type]",
        "keys",
    ),
    (
        "SORT",
        "key [BY pattern] [LIMIT offset count] [GET pattern ...] [ASC | DESC] [ALPHA]",
        "keys",
    ),
    ("TOUCH", "key [key ...]", "keys"),
    ("TTL", "key", "keys"),
    ("TYPE", "key", "keys"),
    ("UNLINK", "key [key ...]", "keys"),
    // Hashes
    ("HDEL", "key field [field ...]", "hash"),
    ("HEXISTS", "key field", "hash"),
    (
        "HEXPIRE",
        "key seconds FIELDS numfields field [field ...]",
        "hash",
    ),
    ("HGET", "key field", "hash"),
    ("HGETALL", "key", "hash"),
    ("HINCRBY", "key field increment", "hash"),
    ("HINCRBYFLOAT", "key field increment", "hash"),
    ("HKEYS", "key", "hash"),
    ("HLEN", "key", "hash"),
    ("HMGET", "key field [field ...]", "hash"),
    ("HRANDFIELD", "key [count [WITHVALUES]]", "hash"),
    ("HSCAN", "key cursor [MATCH pattern] [COUNT count]", "hash"),
    ("HSET", "key field value [field value ...]", "hash"),
    ("HSETNX", "key field value", "hash"),
    ("HSTRLEN", "key field", "hash"),
    ("HTTL", "key FIELDS numfields field [field ...]", "hash"),
    ("HVALS", "key", "hash"),
    // Lists
    (
        "BLMOVE",
        "source destination LEFT | RIGHT LEFT | RIGHT timeout",
        "list",
    ),
    ("BLPOP", "key [key ...] timeout", "list"),
    ("BRPOP", "key [key ...] timeout", "list"),
    ("LINDEX", "key index", "list"),
    ("LINSERT", "key BEFORE | AFTER pivot element", "list"),
    ("LLEN", "key", "list"),
    (
        "LMOVE",
        "source destination LEFT | RIGHT LEFT | RIGHT",
        "list",
    ),
    (
        "LMPOP",
        "numkeys key [key ...] LEFT | RIGHT [COUNT count]",
        "list",
    ),
    ("LPOP", "key [count]", "list"),
    (
        "LPOS",
        "key element [RANK rank] [COUNT num] [MAXLEN len]",
        "list",
    ),
    ("LPUSH", "key element [element ...]", "list"),
    ("LPUSHX", "key element [element ...]", "list"),
    ("LRANGE", "key start stop", "list"),
    ("LREM", "key count element", "list"),
    ("LSET", "key index element", "list"),
    ("LTRIM", "key start stop", "list"),
    ("RPOP", "key [count]", "list"),
    ("RPUSH", "key element [element ...]", "list"),
    ("RPUSHX", "key element [element ...]", "list"),
    // Sets
    ("SADD", "key member [member ...]", "set"),
    ("SCARD", "key", "set"),
    ("SDIFF", "key [key ...]", "set"),
    ("SDIFFSTORE", "destination key [key ...]", "set"),
    ("SINTER", "key [key ...]", "set"),
    ("SINTERCARD", "numkeys key [key ...] [LIMIT limit]", "set"),
    ("SINTERSTORE", "destination key [key ...]", "set"),
    ("SISMEMBER", "key member", "set"),
    ("SMEMBERS", "key", "set"),
    ("SMISMEMBER", "key member [member ...]", "set"),
    ("SMOVE", "source destination member", "set"),
    ("SPOP", "key [count]", "set"),
    ("SRANDMEMBER", "key [count]", "set"),
    ("SREM", "key member [member ...]", "set"),
    ("SSCAN", "key cursor [MATCH pattern] [COUNT count]", "set"),
    ("SUNION", "key [key ...]", "set"),
    ("SUNIONSTORE", "destination key [key ...]", "set"),
    // Sorted sets
    ("BZPOPMAX", "key [key ...] timeout", "zset"),
    ("BZPOPMIN", "key [key ...] timeout", "zset"),
    (
        "ZADD",
        "key [NX | XX] [GT | LT] [CH] [INCR] score member [score member ...]",
        "zset",
    ),
    ("ZCARD", "key", "zset"),
    ("ZCOUNT", "key min max", "zset"),
    ("ZDIFF", "numkeys key [key ...] [WITHSCORES]", "zset"),
    ("ZINCRBY", "key increment member", "zset"),
    (
        "ZINTER",
        "numkeys key [key ...] [WEIGHTS w ...] [AGGREGATE SUM | MIN | MAX] [WITHSCORES]",
        "zset",
    ),
    ("ZLEXCOUNT", "key min max", "zset"),
    (
        "ZMPOP",
        "numkeys key [key ...] MIN | MAX [COUNT count]",
        "zset",
    ),
    ("ZMSCORE", "key member [member ...]", "zset"),
    ("ZPOPMAX", "key [count]", "zset"),
    ("ZPOPMIN", "key [count]", "zset"),
    ("ZRANDMEMBER", "key [count [WITHSCORES]]", "zset"),
    (
        "ZRANGE",
        "key start stop [BYSCORE | BYLEX] [REV] [LIMIT offset count] [WITHSCORES]",
        "zset",
    ),
    (
        "ZRANGESTORE",
        "dst src min max [BYSCORE | BYLEX] [REV] [LIMIT offset count]",
        "zset",
    ),
    ("ZRANK", "key member [WITHSCORE]", "zset"),
    ("ZREM", "key member [member ...]", "zset"),
    ("ZREMRANGEBYRANK", "key start stop", "zset"),
    ("ZREMRANGEBYSCORE", "key min max", "zset"),
    ("ZREVRANK", "key member [WITHSCORE]", "zset"),
    ("ZSCAN", "key cursor [MATCH pattern] [COUNT count]", "zset"),
    ("ZSCORE", "key member", "zset"),
    (
        "ZUNION",
        "numkeys key [key ...] [WEIGHTS w ...] [AGGREGATE SUM | MIN | MAX] [WITHSCORES]",
        "zset",
    ),
    (
        "ZUNIONSTORE",
        "destination numkeys key [key ...] [WEIGHTS w ...]",
        "zset",
    ),
    // Streams
    ("XACK", "key group id [id ...]", "stream"),
    (
        "XADD",
        "key [NOMKSTREAM] [MAXLEN | MINID [= | ~] threshold] * | id field value [field value ...]",
        "stream",
    ),
    (
        "XAUTOCLAIM",
        "key group consumer min-idle-time start [COUNT count] [JUSTID]",
        "stream",
    ),
    (
        "XCLAIM",
        "key group consumer min-idle-time id [id ...]",
        "stream",
    ),
    ("XDEL", "key id [id ...]", "stream"),
    ("XGROUP CREATE", "key group id | $ [MKSTREAM]", "stream"),
    ("XGROUP DESTROY", "key group", "stream"),
    ("XGROUP SETID", "key group id | $", "stream"),
    ("XINFO CONSUMERS", "key group", "stream"),
    ("XINFO GROUPS", "key", "stream"),
    ("XINFO STREAM", "key [FULL [COUNT count]]", "stream"),
    ("XLEN", "key", "stream"),
    (
        "XPENDING",
        "key group [[IDLE min-idle-time] start end count [consumer]]",
        "stream",
    ),
    ("XRANGE", "key start end [COUNT count]", "stream"),
    (
        "XREAD",
        "[COUNT count] [BLOCK ms] STREAMS key [key ...] id [id ...]",
        "stream",
    ),
    (
        "XREADGROUP",
        "GROUP group consumer [COUNT count] [BLOCK ms] [NOACK] STREAMS key [key ...] id [id ...]",
        "stream",
    ),
    ("XREVRANGE", "key end start [COUNT count]", "stream"),
    (
        "XTRIM",
        "key MAXLEN | MINID [= | ~] threshold [LIMIT count]",
        "stream",
    ),
    // Geo and HyperLogLog
    (
        "GEOADD",
        "key [NX | XX] [CH] longitude latitude member [...]",
        "geo",
    ),
    ("GEODIST", "key member1 member2 [M | KM | FT | MI]", "geo"),
    ("GEOPOS", "key member [member ...]", "geo"),
    (
        "GEOSEARCH",
        "key FROMMEMBER member | FROMLONLAT lon lat BYRADIUS r unit | BYBOX w h unit [ASC | DESC] [COUNT n]",
        "geo",
    ),
    ("PFADD", "key [element [element ...]]", "hll"),
    ("PFCOUNT", "key [key ...]", "hll"),
    ("PFMERGE", "destkey [sourcekey [sourcekey ...]]", "hll"),
    // Pub/Sub
    ("PSUBSCRIBE", "pattern [pattern ...]", "pubsub"),
    ("PUBLISH", "channel message", "pubsub"),
    ("PUBSUB CHANNELS", "[pattern]", "pubsub"),
    ("PUBSUB NUMPAT", "", "pubsub"),
    ("PUBSUB NUMSUB", "[channel [channel ...]]", "pubsub"),
    ("SUBSCRIBE", "channel [channel ...]", "pubsub"),
    // Transactions and scripts
    ("DISCARD", "", "tx"),
    ("EXEC", "", "tx"),
    ("MULTI", "", "tx"),
    ("UNWATCH", "", "tx"),
    ("WATCH", "key [key ...]", "tx"),
    ("EVAL", "script numkeys [key ...] [arg ...]", "script"),
    ("EVALSHA", "sha1 numkeys [key ...] [arg ...]", "script"),
    ("EVAL_RO", "script numkeys [key ...] [arg ...]", "script"),
    ("FCALL", "function numkeys [key ...] [arg ...]", "script"),
    (
        "FUNCTION LIST",
        "[LIBRARYNAME pattern] [WITHCODE]",
        "script",
    ),
    ("FUNCTION LOAD", "[REPLACE] function-code", "script"),
    ("SCRIPT EXISTS", "sha1 [sha1 ...]", "script"),
    ("SCRIPT FLUSH", "[ASYNC | SYNC]", "script"),
    ("SCRIPT LOAD", "script", "script"),
    // Connection
    ("AUTH", "[username] password", "conn"),
    ("CLIENT GETNAME", "", "conn"),
    ("CLIENT ID", "", "conn"),
    ("CLIENT INFO", "", "conn"),
    (
        "CLIENT KILL",
        "[ID id] [ADDR ip:port] [USER username]",
        "conn",
    ),
    (
        "CLIENT LIST",
        "[TYPE NORMAL | MASTER | REPLICA | PUBSUB]",
        "conn",
    ),
    ("CLIENT SETNAME", "connection-name", "conn"),
    ("ECHO", "message", "conn"),
    (
        "HELLO",
        "[protover [AUTH username password] [SETNAME name]]",
        "conn",
    ),
    ("PING", "[message]", "conn"),
    ("SELECT", "index", "conn"),
    // Server
    ("ACL CAT", "[category]", "server"),
    ("ACL LIST", "", "server"),
    ("ACL USERS", "", "server"),
    ("ACL WHOAMI", "", "server"),
    ("BGREWRITEAOF", "", "server"),
    ("BGSAVE", "[SCHEDULE]", "server"),
    ("COMMAND COUNT", "", "server"),
    ("COMMAND DOCS", "[command-name ...]", "server"),
    ("COMMAND INFO", "[command-name ...]", "server"),
    ("CONFIG GET", "parameter [parameter ...]", "server"),
    ("CONFIG RESETSTAT", "", "server"),
    ("CONFIG REWRITE", "", "server"),
    (
        "CONFIG SET",
        "parameter value [parameter value ...]",
        "server",
    ),
    ("DBSIZE", "", "server"),
    ("FLUSHALL", "[ASYNC | SYNC]", "server"),
    ("FLUSHDB", "[ASYNC | SYNC]", "server"),
    ("INFO", "[section [section ...]]", "server"),
    ("LASTSAVE", "", "server"),
    ("LATENCY DOCTOR", "", "server"),
    ("LATENCY LATEST", "", "server"),
    ("MEMORY DOCTOR", "", "server"),
    ("MEMORY STATS", "", "server"),
    ("MEMORY USAGE", "key [SAMPLES count]", "server"),
    ("MODULE LIST", "", "server"),
    ("ROLE", "", "server"),
    ("SAVE", "", "server"),
    ("SLOWLOG GET", "[count]", "server"),
    ("SLOWLOG LEN", "", "server"),
    ("SLOWLOG RESET", "", "server"),
    ("SWAPDB", "index1 index2", "server"),
    ("TIME", "", "server"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// What is written in place of the word, with a space after it.
    pub insert: String,
    /// Arguments.
    pub detail: &'static str,
    pub group: &'static str,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Completion {
    /// Bytes of the line that get replaced.
    pub replace: Range<usize>,
    pub items: Vec<Item>,
}

/// Start of the word the `cursor` is in and the words before it (no quotes: command
/// names don't have them).
fn words(line: &str, cursor: usize) -> (usize, Vec<&str>) {
    let before = &line[..cursor];
    let start = before
        .rfind(|c: char| c.is_ascii_whitespace())
        .map_or(0, |i| i + 1);
    (start, before[..start].split_ascii_whitespace().collect())
}

/// Suggestions for the cursor: the command (first word) or the subcommand (second word of
/// `CONFIG`, `CLIENT`…). There are no suggestions in the arguments: see `syntax`.
pub fn complete(line: &str, cursor: usize) -> Completion {
    let cursor = cursor.min(line.len());
    if !line.is_char_boundary(cursor) {
        return Completion::default();
    }
    let (start, previous) = words(line, cursor);
    let word = &line[start..cursor];
    let items: Vec<Item> = match previous.as_slice() {
        [] => {
            let mut seen = Vec::<&str>::new();
            COMMANDS
                .iter()
                .filter_map(|(name, args, group)| {
                    let first = name.split(' ').next().unwrap_or(name);
                    if !starts_with(first, word) || seen.contains(&first) {
                        return None;
                    }
                    seen.push(first);
                    let has_sub = name.contains(' ');
                    Some(Item {
                        insert: format!("{first} "),
                        detail: if has_sub { "…" } else { args },
                        group,
                    })
                })
                .collect()
        }
        [command] => COMMANDS
            .iter()
            .filter_map(|(name, args, group)| {
                let (first, sub) = name.split_once(' ')?;
                (first.eq_ignore_ascii_case(command) && starts_with(sub, word)).then(|| Item {
                    insert: format!("{sub} "),
                    detail: args,
                    group,
                })
            })
            .collect(),
        _ => Vec::new(),
    };
    // The list order groups by type; among those that start the same, the shortest first.
    let mut items = items;
    items.sort_by(|a, b| {
        a.insert
            .len()
            .cmp(&b.insert.len())
            .then(a.insert.cmp(&b.insert))
    });
    Completion {
        replace: start..cursor,
        items,
    }
}

fn starts_with(name: &str, word: &str) -> bool {
    name.len() >= word.len() && name.as_bytes()[..word.len()].eq_ignore_ascii_case(word.as_bytes())
}

/// Syntax of the typed command, to show while the arguments are typed:
/// `SET key value [NX | XX] …`. `None` if it isn't known.
pub fn syntax(line: &str) -> Option<String> {
    let mut words = line.split_ascii_whitespace();
    let first = words.next()?;
    let second = words.next();
    COMMANDS
        .iter()
        .find(|(name, ..)| match name.split_once(' ') {
            Some((a, b)) => {
                a.eq_ignore_ascii_case(first) && second.is_some_and(|s| s.eq_ignore_ascii_case(b))
            }
            None => name.eq_ignore_ascii_case(first),
        })
        .map(|(name, args, _)| {
            if args.is_empty() {
                (*name).to_owned()
            } else {
                format!("{name} {args}")
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inserts(line: &str) -> Vec<String> {
        complete(line, line.len())
            .items
            .into_iter()
            .map(|i| i.insert)
            .collect()
    }

    #[test]
    fn commands_by_prefix_case_insensitive() {
        let found = inserts("hg");
        assert_eq!(found[0], "HGET ");
        assert!(found.contains(&"HGETALL ".to_owned()));
        assert!(found.iter().all(|i| i.starts_with("HG")));
        // Those with subcommands come up once.
        assert_eq!(inserts("conf"), vec!["CONFIG "]);
        assert_eq!(complete("  ge", 4).replace, 2..4);
    }

    #[test]
    fn subcommands_and_nothing_in_arguments() {
        assert_eq!(
            inserts("config "),
            vec!["GET ", "SET ", "REWRITE ", "RESETSTAT "]
        );
        assert_eq!(inserts("CLIENT li"), vec!["LIST "]);
        assert!(inserts("GET ").is_empty());
        assert!(inserts("SET key ").is_empty());
        assert!(inserts("ñ").is_empty());
        assert_eq!(complete("ñ", 1).replace, 0..0);
    }

    #[test]
    fn syntax_of_the_typed_command() {
        assert_eq!(
            syntax("set a b").as_deref(),
            Some("SET key value [NX | XX] [GET] [EX seconds | PX ms | KEEPTTL]")
        );
        assert_eq!(
            syntax("config get maxmemory").as_deref(),
            Some("CONFIG GET parameter [parameter ...]")
        );
        assert_eq!(syntax("CONFIG"), None);
        assert_eq!(syntax("DBSIZE").as_deref(), Some("DBSIZE"));
        assert_eq!(syntax("nothing"), None);
    }

    #[test]
    fn names_are_unique_and_upper_case() {
        for (i, (name, ..)) in COMMANDS.iter().enumerate() {
            assert_eq!(name.to_uppercase(), *name);
            assert!(!COMMANDS[..i].iter().any(|(n, ..)| n == name), "{name}");
        }
    }
}
