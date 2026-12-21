//! Connection to the server from a profile.

use std::collections::HashMap;
use std::fmt;
use std::net::SocketAddr;
use std::sync::Once;
use std::time::Duration;

use redis::aio::MultiplexedConnection;
use redis::io::AsyncDNSResolver;
use redis::{
    AsyncConnectionConfig, Client, Cmd, ConnectionAddr, ConnectionInfo, IntoConnectionInfo,
    RedisConnectionInfo, RedisError, RedisFuture, RedisResult, Value,
};
use thunderdb_core::secrets::Secret;
use thunderdb_core::{Profile, Text, UiError};
use tokio::net::TcpStream;
use tokio::task::JoinSet;

use crate::resp::error_text;

pub const CONNECT_FAILED: Text = Text::new(
    "No se ha podido conectar",
    "No s'ha pogut connectar",
    "Could not connect",
);
const AUTH_FAILED: Text = Text::new(
    "El servidor no acepta el usuario o la contraseña",
    "El servidor no accepta l'usuari o la contrasenya",
    "The server rejected the user or password",
);
const BAD_CERTIFICATE: Text = Text::new(
    "Este equipo no confía en el certificado del servidor",
    "Aquest equip no confia en el certificat del servidor",
    "This computer does not trust the server's certificate",
);
const BAD_CONFIG: Text = Text::new(
    "Los datos de conexión no son válidos",
    "Les dades de connexió no són vàlides",
    "The connection details are not valid",
);
const CONNECT_TIMEOUT: Text = Text::new(
    "El servidor no responde",
    "El servidor no respon",
    "The server is not responding",
);

/// Everything needed to open a profile's connections.
#[derive(Clone)]
pub struct Target {
    info: ConnectionInfo,
    connect_timeout: Duration,
    pub command_timeout: Duration,
    pub read_only: bool,
    /// Keys at which the scan pauses, so as not to run out of memory.
    pub scan_limit: u64,
    pub separator: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServerInfo {
    /// `Redis`, `Valkey`…
    pub product: String,
    /// Empty if the user isn't allowed to query it.
    pub version: String,
}

impl fmt::Display for ServerInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.product, self.version)
    }
}

impl Target {
    pub fn new(profile: &Profile, secrets: &HashMap<String, Secret>) -> Result<Self, UiError> {
        install_crypto();
        let secret = |key: &str| secrets.get(key).map(Secret::expose).unwrap_or_default();
        let seconds =
            |key: &str| Duration::from_secs(u64::try_from(profile.int(key)).unwrap_or(0).max(1));
        let invalid = |e: RedisError| UiError::new(BAD_CONFIG, e);

        let info = if profile.str("mode") == "url" {
            thunderdb_core::url::encode_userinfo(secret("url").trim())
                .as_str()
                .into_connection_info()
                .map_err(invalid)?
        } else {
            let host = profile.str("host").trim().to_owned();
            let port =
                u16::try_from(profile.int("port")).map_err(|e| UiError::new(BAD_CONFIG, e))?;
            let addr = if profile.bool("tls") {
                ConnectionAddr::TcpTls {
                    host,
                    port,
                    insecure: false,
                    tls_params: None,
                }
            } else {
                ConnectionAddr::Tcp(host, port)
            };
            let mut login = RedisConnectionInfo::default().set_db(profile.int("database"));
            let user = profile.str("username").trim();
            if !user.is_empty() {
                login = login.set_username(user);
            }
            if !secret("password").is_empty() {
                login = login.set_password(secret("password"));
            }
            addr.into_connection_info()
                .map_err(invalid)?
                .set_redis_settings(login)
        };
        Ok(Self {
            info,
            connect_timeout: seconds("connect_timeout"),
            command_timeout: seconds("command_timeout"),
            read_only: profile.bool("read_only"),
            scan_limit: u64::try_from(profile.int("scan_limit")).unwrap_or(0).max(1),
            separator: profile.str("separator").to_owned(),
        })
    }

    pub fn database(&self) -> i64 {
        self.info.redis_settings().db()
    }

    /// Opens a new connection on the given database.
    pub async fn open(&self, database: i64) -> Result<MultiplexedConnection, UiError> {
        let login = self.info.redis_settings().clone().set_db(database);
        let client =
            Client::open(self.info.clone().set_redis_settings(login)).map_err(connect_error)?;
        // Per-command timeouts are up to the sender: here there's no knowing which ones wait
        // on purpose (`BLPOP`).
        let config = AsyncConnectionConfig::new()
            .set_connection_timeout(Some(self.connect_timeout))
            .set_response_timeout(None)
            .set_dns_resolver(ReachableFirst);
        let opening = client.get_multiplexed_async_connection_with_config(&config);
        match tokio::time::timeout(self.connect_timeout, opening).await {
            Ok(result) => result.map_err(connect_error),
            Err(_) => Err(self.timeout_error()),
        }
    }

    /// Connection to listen for messages: while it does, it accepts no other commands.
    pub async fn pubsub(&self) -> Result<redis::aio::PubSub, UiError> {
        let client = Client::open(self.info.clone()).map_err(connect_error)?;
        match tokio::time::timeout(self.connect_timeout, client.get_async_pubsub()).await {
            Ok(result) => result.map_err(connect_error),
            Err(_) => Err(self.timeout_error()),
        }
    }

    /// Checks that the server accepts the credentials and finds out its version.
    pub async fn identify(&self, conn: &mut MultiplexedConnection) -> Result<ServerInfo, UiError> {
        let mut command = redis::cmd("INFO");
        command.arg("server");
        let reply = tokio::time::timeout(self.connect_timeout, call(conn, &command));
        match reply.await {
            Ok(Ok(value)) => Ok(parse_info(&value)),
            // Without permission for INFO (ACL) the connection works anyway.
            Ok(Err(e)) if e.code().is_some() && !is_auth_error(&e) => Ok(ServerInfo {
                product: "Redis".into(),
                version: String::new(),
            }),
            Ok(Err(e)) => Err(connect_error(e)),
            Err(_) => Err(self.timeout_error()),
        }
    }

    /// For the "Test connection" button.
    pub async fn probe(&self) -> Result<ServerInfo, UiError> {
        let mut conn = self.open(self.database()).await?;
        self.identify(&mut conn).await
    }

    fn timeout_error(&self) -> UiError {
        UiError::new(
            CONNECT_TIMEOUT,
            format!("{} s", self.connect_timeout.as_secs()),
        )
    }
}

/// Keeps only the first address that accepts connections.
///
/// A name can have several (`localhost` is often IPv6 and IPv4). The client tries them all and
/// returns the last error, so a "connection refused" from the one that isn't listening would hide
/// the real problem of the other one, for example an invalid certificate.
struct ReachableFirst;

impl AsyncDNSResolver for ReachableFirst {
    fn resolve<'a, 'b: 'a>(
        &'a self,
        host: &'b str,
        port: u16,
    ) -> RedisFuture<'a, Box<dyn Iterator<Item = SocketAddr> + Send + 'a>> {
        Box::pin(async move {
            let found: Vec<SocketAddr> = tokio::net::lookup_host((host, port)).await?.collect();
            let mut attempts = JoinSet::new();
            if found.len() > 1 {
                for address in found.iter().copied() {
                    attempts
                        .spawn(async move { TcpStream::connect(address).await.map(|_| address) });
                }
            }
            let mut failure = None;
            while let Some(attempt) = attempts.join_next().await {
                match attempt {
                    Ok(Ok(address)) => return Ok(Box::new(std::iter::once(address)) as Box<_>),
                    Ok(Err(e)) => failure = Some(e),
                    Err(_) => {}
                }
            }
            match failure {
                // They have all been tried already: repeating it would only make the wait longer.
                Some(e) => Err(e.into()),
                None => Ok(Box::new(found.into_iter()) as Box<_>),
            }
        })
    }
}

/// Sends a command. The client delivers server errors as just another reply; here they are
/// turned into errors so they don't slip through as a successful result.
pub async fn call(conn: &mut MultiplexedConnection, command: &Cmd) -> RedisResult<Value> {
    match conn.send_packed_command(command).await? {
        Value::ServerError(e) => Err(e.into()),
        value => Ok(value),
    }
}

fn is_auth_error(e: &RedisError) -> bool {
    e.kind() == redis::ErrorKind::AuthenticationFailed
        || matches!(e.code(), Some("NOAUTH" | "WRONGPASS"))
}

fn connect_error(e: RedisError) -> UiError {
    let detail = error_text(&e);
    let title = if is_auth_error(&e) {
        AUTH_FAILED
    } else if detail.contains("certificate") {
        BAD_CERTIFICATE
    } else {
        CONNECT_FAILED
    };
    UiError::new(title, detail)
}

fn parse_info(value: &Value) -> ServerInfo {
    let text = crate::resp::format_report(value);
    let field = |name: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(name)?.strip_prefix(':'))
            .map(|v| v.trim().to_owned())
    };
    if let Some(version) = field("valkey_version") {
        return ServerInfo {
            product: "Valkey".into(),
            version,
        };
    }
    ServerInfo {
        product: "Redis".into(),
        version: field("redis_version").unwrap_or_default(),
    }
}

/// rustls needs a crypto provider to be chosen once per process.
fn install_crypto() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // It only fails if another module already installed one, and then there is nothing to do.
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RedisModule;

    fn profile(changes: &[(&str, serde_json::Value)]) -> Profile {
        let mut profile = Profile::new(&RedisModule);
        for (key, value) in changes {
            profile.config.insert((*key).into(), value.clone());
        }
        profile
    }

    fn secrets(key: &str, value: &str) -> HashMap<String, Secret> {
        HashMap::from([(key.to_owned(), Secret::new(value))])
    }

    #[test]
    fn builds_from_fields() {
        let p = profile(&[
            ("host", " cache.local ".into()),
            ("tls", true.into()),
            ("username", "ana".into()),
            ("database", 3.into()),
        ]);
        let t = Target::new(&p, &secrets("password", "p@ss:/")).unwrap();
        let login = t.info.redis_settings();
        assert_eq!(login.username(), Some("ana"));
        assert_eq!(login.password(), Some("p@ss:/"));
        assert_eq!(t.database(), 3);
        assert!(matches!(
            t.info.addr(),
            ConnectionAddr::TcpTls { host, port: 6379, insecure: false, .. } if host == "cache.local"
        ));
    }

    #[test]
    fn builds_from_url() {
        let p = profile(&[("mode", "url".into())]);
        let t = Target::new(&p, &secrets("url", "redis://:x@h:7000/2 ")).unwrap();
        assert_eq!(t.database(), 2);
        assert!(matches!(t.info.addr(), ConnectionAddr::Tcp(h, 7000) if h == "h"));

        let Err(e) = Target::new(&p, &secrets("url", "http://secret@x")) else {
            panic!("should fail");
        };
        assert_eq!(e.title, BAD_CONFIG);
        assert!(!e.detail.contains("secret"), "{}", e.detail);
    }

    #[test]
    fn reads_the_product() {
        let info = |t: &str| parse_info(&Value::BulkString(t.as_bytes().to_vec()));
        let valkey = info("redis_version:7.2.4\r\nvalkey_version:8.1.0\r\n");
        assert_eq!(
            (valkey.product.as_str(), valkey.version.as_str()),
            ("Valkey", "8.1.0")
        );
        assert_eq!(info("redis_version:7.4.1\r\n").version, "7.4.1");
    }
}
