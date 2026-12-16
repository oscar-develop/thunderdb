//! Which commands can run, which ask for confirmation and which are blocked.

use std::collections::HashSet;

use redis::Value;
use thunderdb_core::Text;

use crate::command::upper;

/// From how many keys a delete counts as mass.
const MASS_DELETE: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Allowed,
    /// The reason must be shown and the user must accept it.
    Confirm(Text),
    Blocked(Text),
}

/// Commands that don't touch data but that Redis doesn't mark as read-only.
const HARMLESS: &[&str] = &[
    "ACL CAT",
    "ACL GETUSER",
    "ACL LIST",
    "ACL USERS",
    "ACL WHOAMI",
    "AUTH",
    "CLIENT GETNAME",
    "CLIENT ID",
    "CLIENT INFO",
    "CLIENT LIST",
    "CLIENT SETNAME",
    "CLUSTER COUNTKEYSINSLOT",
    "CLUSTER INFO",
    "CLUSTER KEYSLOT",
    "CLUSTER MYID",
    "CLUSTER NODES",
    "CLUSTER SHARDS",
    "CLUSTER SLOTS",
    "COMMAND",
    "CONFIG GET",
    "DISCARD",
    "ECHO",
    "EXEC",
    "FUNCTION LIST",
    "FUNCTION STATS",
    "HELLO",
    "INFO",
    "LASTSAVE",
    "LATENCY DOCTOR",
    "LATENCY HISTORY",
    "LATENCY LATEST",
    "MEMORY DOCTOR",
    "MEMORY STATS",
    "MODULE LIST",
    "MULTI",
    "PING",
    "PUBSUB",
    "QUIT",
    "READONLY",
    "RESET",
    "ROLE",
    "SCRIPT EXISTS",
    "SELECT",
    "SLOWLOG GET",
    "SLOWLOG LEN",
    "TIME",
    "UNWATCH",
    "WATCH",
];

/// Common reads, in case the server doesn't allow querying `COMMAND`.
const READS: &[&str] = &[
    "BITCOUNT",
    "BITPOS",
    "DBSIZE",
    "DUMP",
    "EXISTS",
    "EXPIRETIME",
    "GET",
    "GETBIT",
    "GETRANGE",
    "HEXISTS",
    "HGET",
    "HGETALL",
    "HKEYS",
    "HLEN",
    "HMGET",
    "HRANDFIELD",
    "HSCAN",
    "HSTRLEN",
    "HVALS",
    "KEYS",
    "LINDEX",
    "LLEN",
    "LPOS",
    "LRANGE",
    "MEMORY USAGE",
    "MGET",
    "OBJECT ENCODING",
    "OBJECT FREQ",
    "OBJECT IDLETIME",
    "OBJECT REFCOUNT",
    "PEXPIRETIME",
    "PTTL",
    "RANDOMKEY",
    "SCAN",
    "SCARD",
    "SDIFF",
    "SINTER",
    "SISMEMBER",
    "SMEMBERS",
    "SMISMEMBER",
    "SRANDMEMBER",
    "SSCAN",
    "STRLEN",
    "SUNION",
    "TTL",
    "TYPE",
    "XINFO",
    "XLEN",
    "XPENDING",
    "XRANGE",
    "XREAD",
    "XREVRANGE",
    "ZCARD",
    "ZCOUNT",
    "ZMSCORE",
    "ZRANGE",
    "ZRANGEBYLEX",
    "ZRANGEBYSCORE",
    "ZRANK",
    "ZREVRANGE",
    "ZREVRANK",
    "ZSCAN",
    "ZSCORE",
];

/// Commands allowed in read-only mode. It's an allow-list: an unknown one (from a
/// module, from a future version) is blocked.
#[derive(Clone, Debug)]
pub struct ReadCommands(HashSet<String>);

impl Default for ReadCommands {
    fn default() -> Self {
        let names = HARMLESS.iter().chain(READS);
        Self(names.map(|s| (*s).to_owned()).collect())
    }
}

impl ReadCommands {
    /// Adds the ones the server itself marks as read-only in the reply of `COMMAND`.
    pub fn learn(&mut self, reply: &Value) {
        let Value::Array(commands) = reply else {
            return;
        };
        for command in commands {
            let Value::Array(fields) = command else {
                continue;
            };
            let name = fields.first().and_then(text);
            let flags = match fields.get(2) {
                Some(Value::Array(flags) | Value::Set(flags)) => flags.as_slice(),
                _ => &[],
            };
            if let Some(name) = name
                && flags.iter().filter_map(text).any(|f| f == "READONLY")
            {
                self.0.insert(name.replace('|', " "));
            }
            // Since Redis 7 subcommands (`CONFIG GET`) are nested in the tenth field.
            if let Some(nested) = fields.get(9) {
                self.learn(nested);
            }
        }
    }

    fn allows(&self, args: &[Vec<u8>]) -> bool {
        let name = upper(args, 0);
        self.0.contains(&name) || self.0.contains(&format!("{name} {}", upper(args, 1)))
    }
}

fn text(value: &Value) -> Option<String> {
    match value {
        Value::SimpleString(s) => Some(s.to_ascii_uppercase()),
        Value::BulkString(b) => Some(String::from_utf8_lossy(b).to_ascii_uppercase()),
        _ => None,
    }
}

pub const READ_ONLY: Text = Text::new(
    "La conexión es de solo lectura",
    "La connexió és de només lectura",
    "The connection is read-only",
);

/// `reads` is `Some` if the connection is read-only.
pub fn check(args: &[Vec<u8>], reads: Option<&ReadCommands>) -> Verdict {
    const PUBSUB: Text = Text::new(
        "Este comando deja la conexión a la escucha y la consola no lo admite",
        "Aquesta ordre deixa la connexió a l'escolta i la consola no l'admet",
        "This command leaves the connection listening, which the console does not support",
    );
    const REPLY: Text = Text::new(
        "Sin respuestas del servidor la consola dejaría de funcionar",
        "Sense respostes del servidor la consola deixaria de funcionar",
        "Without server replies the console would stop working",
    );
    let name = upper(args, 0);
    let sub = upper(args, 1);
    match (name.as_str(), sub.as_str()) {
        (
            "SUBSCRIBE" | "PSUBSCRIBE" | "SSUBSCRIBE" | "UNSUBSCRIBE" | "PUNSUBSCRIBE"
            | "SUNSUBSCRIBE" | "MONITOR" | "SYNC" | "PSYNC",
            _,
        ) => return Verdict::Blocked(PUBSUB),
        ("CLIENT", "REPLY") => return Verdict::Blocked(REPLY),
        _ => {}
    }
    if reads.is_some_and(|r| !r.allows(args)) {
        return Verdict::Blocked(READ_ONLY);
    }
    danger(&name, &sub, args.len()).map_or(Verdict::Allowed, Verdict::Confirm)
}

fn danger(name: &str, sub: &str, count: usize) -> Option<Text> {
    const WIPE: Text = Text::new(
        "Borra todas las claves. No se puede deshacer.",
        "Esborra totes les claus. No es pot desfer.",
        "Deletes every key. This cannot be undone.",
    );
    const MASS: Text = Text::new(
        "Borra muchas claves de una vez. No se puede deshacer.",
        "Esborra moltes claus de cop. No es pot desfer.",
        "Deletes many keys at once. This cannot be undone.",
    );
    const CONFIG: Text = Text::new(
        "Cambia la configuración del servidor para todos sus clientes.",
        "Canvia la configuració del servidor per a tots els seus clients.",
        "Changes the server configuration for all its clients.",
    );
    const SERVER: Text = Text::new(
        "Afecta al servidor entero, no solo a esta conexión.",
        "Afecta tot el servidor, no només aquesta connexió.",
        "Affects the whole server, not just this connection.",
    );
    const KEYS: Text = Text::new(
        "KEYS recorre todas las claves y bloquea el servidor mientras tanto. Es mejor usar SCAN.",
        "KEYS recorre totes les claus i bloqueja el servidor mentrestant. És millor fer servir SCAN.",
        "KEYS walks every key and blocks the server meanwhile. SCAN is better.",
    );
    const CODE: Text = Text::new(
        "Borra los scripts o funciones que usan otras aplicaciones.",
        "Esborra els scripts o les funcions que fan servir altres aplicacions.",
        "Deletes scripts or functions that other applications use.",
    );
    match (name, sub) {
        ("FLUSHALL" | "FLUSHDB", _) => Some(WIPE),
        ("DEL" | "UNLINK", _) if count > MASS_DELETE => Some(MASS),
        ("CONFIG", "SET" | "REWRITE" | "RESETSTAT") => Some(CONFIG),
        ("ACL", "SETUSER" | "DELUSER" | "LOAD") => Some(CONFIG),
        ("SCRIPT", "FLUSH") | ("FUNCTION", "FLUSH" | "DELETE" | "RESTORE") => Some(CODE),
        ("SHUTDOWN" | "DEBUG" | "SWAPDB" | "REPLICAOF" | "SLAVEOF" | "FAILOVER", _) => Some(SERVER),
        ("MODULE", "LOAD" | "LOADEX" | "UNLOAD") => Some(SERVER),
        (
            "CLUSTER",
            "RESET" | "FAILOVER" | "FORGET" | "MEET" | "REPLICATE" | "FLUSHSLOTS" | "DELSLOTS"
            | "ADDSLOTS" | "SETSLOT" | "DELSLOTSRANGE" | "ADDSLOTSRANGE",
        ) => Some(SERVER),
        ("CLIENT", "KILL" | "PAUSE") => Some(SERVER),
        ("KEYS", _) => Some(KEYS),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::parse;

    fn verdict(line: &str, read_only: bool) -> Verdict {
        let reads = ReadCommands::default();
        check(&parse(line).unwrap(), read_only.then_some(&reads))
    }

    #[test]
    fn dangerous_commands_ask_first() {
        for line in [
            "flushall",
            "FLUSHDB ASYNC",
            "config set maxmemory 0",
            "keys *",
            "shutdown nosave",
            "DEL 1 2 3 4 5 6 7 8 9 10",
        ] {
            assert!(
                matches!(verdict(line, false), Verdict::Confirm(_)),
                "{line}"
            );
        }
        for line in ["GET a", "DEL a b", "CONFIG GET *", "SET a b"] {
            assert_eq!(verdict(line, false), Verdict::Allowed, "{line}");
        }
    }

    #[test]
    fn read_only_allows_known_reads_only() {
        for line in [
            "GET a",
            "config get *",
            "SELECT 1",
            "INFO",
            "OBJECT ENCODING a",
        ] {
            assert_eq!(verdict(line, true), Verdict::Allowed, "{line}");
        }
        for line in [
            "SET a b",
            "flushall",
            "CONFIG SET a b",
            "EVAL x 0",
            "GETEX a EX 1",
            "SORT a STORE b",
            "MODULO.NUEVO a",
        ] {
            assert!(matches!(verdict(line, true), Verdict::Blocked(_)), "{line}");
        }
    }

    #[test]
    fn learns_from_the_server() {
        let s = |t: &str| Value::SimpleString(t.into());
        let entry = |name: &str, flag: &str, nested: Vec<Value>| {
            let mut fields = vec![s(name), Value::Int(2), Value::Array(vec![s(flag)])];
            fields.extend((3..9).map(Value::Int));
            fields.push(Value::Array(nested));
            Value::Array(fields)
        };
        let mut reads = ReadCommands::default();
        reads.learn(&Value::Array(vec![
            entry("json.get", "readonly", vec![]),
            entry("json.set", "write", vec![]),
            entry("cosa", "admin", vec![entry("cosa|ver", "readonly", vec![])]),
        ]));
        let allowed = |l: &str| reads.allows(&parse(l).unwrap());
        assert!(allowed("JSON.GET a") && allowed("cosa ver"));
        assert!(!allowed("JSON.SET a") && !allowed("cosa borrar"));
    }

    #[test]
    fn commands_that_would_break_the_console() {
        for line in ["SUBSCRIBE a", "monitor", "CLIENT REPLY OFF"] {
            assert!(
                matches!(verdict(line, false), Verdict::Blocked(_)),
                "{line}"
            );
        }
    }
}
