//! Connection to the server from a profile.

use std::collections::HashMap;
use std::fmt;
use std::net::SocketAddr;
use std::str::FromStr;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use deadpool_postgres::{Manager, ManagerConfig, Pool, PoolError, RecyclingMethod, Runtime};
use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
};
use thunderdb_core::secrets::Secret;
use thunderdb_core::{Profile, Text, UiError};
use tokio::net::TcpStream;
use tokio::task::JoinSet;
use tokio_postgres::config::{Host, SslMode};
use tokio_postgres::error::SqlState;
use tokio_postgres::{Client, Config};
use tokio_postgres_rustls_improved::MakeRustlsConnect;

pub const CONNECT_FAILED: Text = Text::new(
    "No se ha podido conectar",
    "No s'ha pogut connectar",
    "Could not connect",
);
pub const QUERY_FAILED: Text = Text::new(
    "Error en la consulta",
    "Error en la consulta",
    "Query error",
);
const AUTH_FAILED: Text = Text::new(
    "El servidor no acepta el usuario o la contraseña",
    "El servidor no accepta l'usuari o la contrasenya",
    "The server rejected the user or password",
);
const NO_DATABASE: Text = Text::new(
    "La base de datos no existe",
    "La base de dades no existeix",
    "The database does not exist",
);
const BAD_CERTIFICATE: Text = Text::new(
    "Este equipo no confía en el certificado del servidor",
    "Aquest equip no confia en el certificat del servidor",
    "This computer does not trust the server's certificate",
);
const NO_TLS: Text = Text::new(
    "El servidor no admite conexiones cifradas",
    "El servidor no admet connexions xifrades",
    "The server does not support encrypted connections",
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

/// SSL mode, with the same names as `libpq`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ssl {
    Disable,
    /// Encrypts if the server supports it. Doesn't check the certificate.
    Prefer,
    /// Always encrypts. Doesn't check the certificate.
    Require,
    /// Checks that the certificate is signed by a trusted authority, without looking at the name.
    VerifyCa,
    /// Checks the authority and that the certificate belongs to the server being connected to.
    VerifyFull,
}

impl Ssl {
    fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "disable" => Self::Disable,
            "prefer" | "allow" => Self::Prefer,
            "require" => Self::Require,
            "verify-ca" => Self::VerifyCa,
            "verify-full" => Self::VerifyFull,
            _ => return None,
        })
    }

    /// What `tokio-postgres` understands; it can't check certificates by itself.
    fn mode(self) -> SslMode {
        match self {
            Self::Disable => SslMode::Disable,
            Self::Prefer => SslMode::Prefer,
            Self::Require | Self::VerifyCa | Self::VerifyFull => SslMode::Require,
        }
    }
}

/// Everything needed to open a profile's connections.
#[derive(Clone)]
pub struct Target {
    config: Config,
    ssl: Ssl,
    connect_timeout: Duration,
    /// `None` = no limit.
    pub query_timeout: Option<Duration>,
    pub read_only: bool,
    pub row_limit: usize,
    /// A paused result is closed after this long without asking for more rows.
    pub pause_timeout: Duration,
    database: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServerInfo {
    /// Just the number: `17.2`.
    pub version: String,
    pub user: String,
}

impl fmt::Display for ServerInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PostgreSQL {}", self.version)
    }
}

impl Target {
    pub fn new(profile: &Profile, secrets: &HashMap<String, Secret>) -> Result<Self, UiError> {
        install_crypto();
        let secret = |key: &str| secrets.get(key).map(Secret::expose).unwrap_or_default();
        let seconds = |key: &str| Duration::from_secs(u64::try_from(profile.int(key)).unwrap_or(0));

        let (mut config, ssl) = if profile.str("mode") == "url" {
            let (text, ssl) = take_ssl_mode(secret("url").trim());
            // A URL's password may be pasted without encoding; `key=value` text is left alone.
            let text = if text.starts_with("postgres://") || text.starts_with("postgresql://") {
                thunderdb_core::url::encode_userinfo(&text)
            } else {
                text
            };
            let config = Config::from_str(&text).map_err(|e| UiError::new(BAD_CONFIG, e))?;
            (config, ssl.unwrap_or(Ssl::Prefer))
        } else {
            let mut config = Config::new();
            let port =
                u16::try_from(profile.int("port")).map_err(|e| UiError::new(BAD_CONFIG, e))?;
            config
                .host(profile.str("host").trim())
                .port(port)
                .dbname(profile.str("database").trim())
                .user(profile.str("username").trim());
            if !secret("password").is_empty() {
                config.password(secret("password"));
            }
            (
                config,
                Ssl::parse(profile.str("ssl_mode")).unwrap_or(Ssl::Prefer),
            )
        };
        if config.get_hosts().is_empty() {
            return Err(UiError::new(BAD_CONFIG, "host"));
        }
        let connect_timeout = seconds("connect_timeout").max(Duration::from_secs(1));
        config.ssl_mode(ssl.mode()).connect_timeout(connect_timeout);
        if config.get_application_name().is_none() {
            config.application_name("ThunderDB");
        }
        let read_only = profile.bool("read_only");
        if read_only {
            // The server rejects any write from this session, wherever it comes from.
            let options = match config.get_options() {
                Some(own) => format!("{own} -c default_transaction_read_only=on"),
                None => "-c default_transaction_read_only=on".to_owned(),
            };
            config.options(options);
        }
        // Like libpq: without a database, the one with the same name as the user is used.
        let database = config
            .get_dbname()
            .or(config.get_user())
            .unwrap_or("postgres")
            .to_owned();
        let query_timeout = seconds("query_timeout");
        Ok(Self {
            config,
            ssl,
            connect_timeout,
            query_timeout: (!query_timeout.is_zero()).then_some(query_timeout),
            read_only,
            row_limit: usize::try_from(profile.int("row_limit"))
                .unwrap_or(10_000)
                .max(1),
            pause_timeout: (seconds("pause_minutes") * 60).max(Duration::from_secs(60)),
            database,
        })
    }

    /// The profile's database.
    pub fn database(&self) -> &str {
        &self.database
    }

    pub fn ssl(&self) -> Ssl {
        self.ssl
    }

    /// Opens a connection of its own to the given database.
    pub async fn connect(&self, database: &str) -> Result<Client, UiError> {
        let config = self.config_for(database).await;
        let opening = config.connect(self.tls()?);
        let (client, connection) = match tokio::time::timeout(self.connect_timeout, opening).await {
            Ok(result) => result.map_err(|e| connect_error(&e))?,
            Err(_) => return Err(self.timeout_error()),
        };
        tokio::spawn(async move {
            if let Err(e) = connection.await {
                log::debug!("PostgreSQL connection closed: {e}");
            }
        });
        Ok(client)
    }

    /// Connection pool for a database's explorer. It doesn't connect yet.
    pub async fn pool(&self, database: &str) -> Result<Pool, UiError> {
        let config = self.config_for(database).await;
        let manager = Manager::from_config(
            config,
            self.tls()?,
            ManagerConfig {
                recycling_method: RecyclingMethod::Fast,
            },
        );
        Pool::builder(manager)
            .max_size(2)
            .runtime(Runtime::Tokio1)
            .create_timeout(Some(self.connect_timeout))
            .wait_timeout(Some(self.connect_timeout * 3))
            .build()
            .map_err(|e| UiError::new(CONNECT_FAILED, e))
    }

    /// Checks that the server accepts the credentials and finds out its version.
    pub async fn identify(&self, client: &Client) -> Result<ServerInfo, UiError> {
        let query = client.query_one(
            "SELECT current_setting('server_version'), current_user::text",
            &[],
        );
        let row = match tokio::time::timeout(self.connect_timeout, query).await {
            Ok(result) => result.map_err(|e| connect_error(&e))?,
            Err(_) => return Err(self.timeout_error()),
        };
        let version: String = row.try_get(0).map_err(|e| connect_error(&e))?;
        Ok(ServerInfo {
            // `17.2 (Debian 17.2-1.pgdg120+1)`: what comes after adds nothing.
            version: version
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .to_owned(),
            user: row.try_get(1).map_err(|e| connect_error(&e))?,
        })
    }

    /// For the "Test connection" button.
    pub async fn probe(&self) -> Result<ServerInfo, UiError> {
        let client = self.connect(&self.database).await?;
        self.identify(&client).await
    }

    /// Cancels whatever the given connection is running.
    pub async fn cancel(&self, token: &tokio_postgres::CancelToken) -> Result<(), UiError> {
        let tls = self.tls()?;
        match tokio::time::timeout(self.connect_timeout, token.cancel_query(tls)).await {
            Ok(result) => result.map_err(|e| connect_error(&e)),
            Err(_) => Err(self.timeout_error()),
        }
    }

    async fn config_for(&self, database: &str) -> Config {
        let mut config = self.config.clone();
        config.dbname(database);
        reachable_first(&mut config).await;
        config
    }

    fn tls(&self) -> Result<MakeRustlsConnect, UiError> {
        tls_config(self.ssl).map(MakeRustlsConnect::new)
    }

    fn timeout_error(&self) -> UiError {
        UiError::new(
            CONNECT_TIMEOUT,
            format!("{} s", self.connect_timeout.as_secs()),
        )
    }
}

/// Takes `sslmode` out of a connection string: `tokio-postgres` doesn't know `verify-ca` or
/// `verify-full`, so it gets `require` and ThunderDB does the check.
fn take_ssl_mode(text: &str) -> (String, Option<Ssl>) {
    let Some(at) = text.find("sslmode=") else {
        return (text.to_owned(), None);
    };
    let start = at + "sslmode=".len();
    let end = text[start..]
        .find(|c: char| c == '&' || c.is_whitespace())
        .map_or(text.len(), |n| start + n);
    let Some(ssl) = Ssl::parse(&text[start..end]) else {
        // Let `tokio-postgres` reject it with its own message.
        return (text.to_owned(), None);
    };
    let mode = match ssl.mode() {
        SslMode::Disable => "disable",
        SslMode::Prefer => "prefer",
        _ => "require",
    };
    (
        format!("{}{mode}{}", &text[..start], &text[end..]),
        Some(ssl),
    )
}

/// If the name has several addresses, connects to the first one that accepts connections.
///
/// `localhost` is often IPv6 and IPv4. The client tries them all and returns the last error, so
/// a "connection refused" from the one that isn't listening would hide the real problem of the other.
async fn reachable_first(config: &mut Config) {
    if !config.get_hostaddrs().is_empty() {
        return;
    }
    let [Host::Tcp(host)] = config.get_hosts() else {
        return;
    };
    let port = config.get_ports().first().copied().unwrap_or(5432);
    let Ok(found) = tokio::net::lookup_host((host.as_str(), port)).await else {
        return;
    };
    let found: Vec<SocketAddr> = found.collect();
    if found.len() < 2 {
        return;
    }
    let mut attempts = JoinSet::new();
    for address in found {
        attempts.spawn(async move { TcpStream::connect(address).await.map(|_| address) });
    }
    while let Some(attempt) = attempts.join_next().await {
        if let Ok(Ok(address)) = attempt {
            config.hostaddr(address.ip());
            return;
        }
    }
}

fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::aws_lc_rs::default_provider())
}

fn tls_config(ssl: Ssl) -> Result<ClientConfig, UiError> {
    let provider = provider();
    let builder = ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .map_err(|e| UiError::new(CONNECT_FAILED, e))?;
    let verifier: Arc<dyn ServerCertVerifier> = match ssl {
        Ssl::Disable | Ssl::Prefer | Ssl::Require => Arc::new(EncryptOnly {
            algorithms: provider.signature_verification_algorithms,
        }),
        Ssl::VerifyCa | Ssl::VerifyFull => {
            let webpki = WebPkiServerVerifier::builder_with_provider(roots(), provider)
                .build()
                .map_err(|e| UiError::new(BAD_CERTIFICATE, e))?;
            if ssl == Ssl::VerifyCa {
                Arc::new(AnyName(webpki))
            } else {
                webpki
            }
        }
    };
    let mut config = builder
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    // Needed if the server uses PostgreSQL 17's direct negotiation.
    config.alpn_protocols = vec![b"postgresql".to_vec()];
    Ok(config)
}

/// The system's trusted certificates. Reading them is costly: done once per process.
fn roots() -> Arc<RootCertStore> {
    static ROOTS: OnceLock<Arc<RootCertStore>> = OnceLock::new();
    Arc::clone(ROOTS.get_or_init(|| {
        let found = rustls_native_certs::load_native_certs();
        for e in &found.errors {
            log::warn!("invalid system certificate: {e}");
        }
        let mut store = RootCertStore::empty();
        store.add_parsable_certificates(found.certs);
        Arc::new(store)
    }))
}

/// `prefer` and `require`: encrypts, but accepts any certificate, like `libpq`. It does check
/// that the server holds the key of the certificate it shows.
#[derive(Debug)]
struct EncryptOnly {
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for EncryptOnly {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

/// `verify-ca`: the full check, except for the server's name.
#[derive(Debug)]
struct AnyName(Arc<WebPkiServerVerifier>);

impl ServerCertVerifier for AnyName {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        match self
            .0
            .verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now)
        {
            Err(rustls::Error::InvalidCertificate(
                CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. },
            )) => Ok(ServerCertVerified::assertion()),
            other => other,
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.0.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.0.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.supported_verify_schemes()
    }
}

/// The error with all its causes: `tokio-postgres` only shows the first.
pub fn error_text(e: &(dyn std::error::Error + 'static)) -> String {
    let mut text = e.to_string();
    let mut source = e.source();
    while let Some(cause) = source {
        let part = cause.to_string();
        if !text.contains(&part) {
            text.push_str(": ");
            text.push_str(&part);
        }
        source = cause.source();
    }
    text
}

/// Server error with its detail, its hint and the position in the query (in characters,
/// counting from 1, as PostgreSQL sends it).
pub fn db_error(title: Text, e: &tokio_postgres::Error) -> UiError {
    let Some(db) = e.as_db_error() else {
        return UiError::new(title, error_text(e));
    };
    let mut detail = db.message().to_owned();
    if let Some(more) = db.detail() {
        detail.push('\n');
        detail.push_str(more);
    }
    if let Some(context) = db.where_() {
        detail.push('\n');
        detail.push_str(context);
    }
    let mut error = UiError::new(title, format!("{detail}\n({})", db.code().code()));
    error.hint = db.hint().map(str::to_owned);
    if let Some(tokio_postgres::error::ErrorPosition::Original(at)) = db.position() {
        error.position = usize::try_from(*at).ok();
    }
    error
}

pub fn connect_error(e: &tokio_postgres::Error) -> UiError {
    if let Some(db) = e.as_db_error() {
        let code = db.code();
        let title = if *code == SqlState::INVALID_PASSWORD
            || *code == SqlState::INVALID_AUTHORIZATION_SPECIFICATION
        {
            AUTH_FAILED
        } else if *code == SqlState::INVALID_CATALOG_NAME {
            NO_DATABASE
        } else {
            CONNECT_FAILED
        };
        return db_error(title, e);
    }
    let detail = error_text(e);
    let title = if detail.contains("certificate") || detail.contains("Certificate") {
        BAD_CERTIFICATE
    } else if detail.contains("server does not support TLS") {
        NO_TLS
    } else {
        CONNECT_FAILED
    };
    UiError::new(title, detail)
}

pub fn pool_error(e: &PoolError) -> UiError {
    match e {
        PoolError::Backend(e) => connect_error(e),
        PoolError::Timeout(_) => UiError::new(CONNECT_TIMEOUT, e),
        other => UiError::new(CONNECT_FAILED, other),
    }
}

/// rustls needs a crypto provider to be chosen once per process.
fn install_crypto() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        // It only fails if another module already installed one, and then there is nothing to do.
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PostgresModule;

    fn profile(changes: &[(&str, serde_json::Value)]) -> Profile {
        let mut profile = Profile::new(&PostgresModule);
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
            ("host", " db.local ".into()),
            ("database", "ventas".into()),
            ("ssl_mode", "verify-full".into()),
            ("read_only", true.into()),
            ("query_timeout", 0.into()),
        ]);
        let t = Target::new(&p, &secrets("password", "p@ss word")).unwrap();
        assert_eq!(t.database(), "ventas");
        assert_eq!(t.ssl(), Ssl::VerifyFull);
        assert_eq!(t.config.get_ssl_mode(), SslMode::Require);
        assert_eq!(t.config.get_password(), Some(&b"p@ss word"[..]));
        assert!(matches!(t.config.get_hosts(), [Host::Tcp(h)] if h == "db.local"));
        assert_eq!(
            t.config.get_options(),
            Some("-c default_transaction_read_only=on")
        );
        assert_eq!(t.query_timeout, None);
    }

    #[test]
    fn builds_from_url() {
        let p = profile(&[("mode", "url".into())]);
        let url = "postgresql://ana:x@h:6000/inventario?sslmode=verify-ca&application_name=yo";
        let t = Target::new(&p, &secrets("url", url)).unwrap();
        assert_eq!(t.database(), "inventario");
        assert_eq!(t.ssl(), Ssl::VerifyCa);
        assert_eq!(t.config.get_ports(), [6000]);
        assert_eq!(t.config.get_application_name(), Some("yo"));

        // key=value format, without a database: the user's.
        let t = Target::new(&p, &secrets("url", "host=h user=ana sslmode=disable")).unwrap();
        assert_eq!((t.database(), t.ssl()), ("ana", Ssl::Disable));

        let Err(e) = Target::new(&p, &secrets("url", "postgresql://u:secret@h/d?xyz=1")) else {
            panic!("should fail");
        };
        assert_eq!(e.title, BAD_CONFIG);
        assert!(!e.detail.contains("secret"), "{}", e.detail);
    }

    #[test]
    fn rewrites_only_known_ssl_modes() {
        assert_eq!(
            take_ssl_mode("host=h sslmode=verify-full user=u"),
            (
                "host=h sslmode=require user=u".into(),
                Some(Ssl::VerifyFull)
            )
        );
        assert_eq!(take_ssl_mode("x?sslmode=rara").1, None);
        assert_eq!(take_ssl_mode("host=h").1, None);
    }

    #[test]
    fn tls_configs_build() {
        install_crypto();
        for ssl in [Ssl::Prefer, Ssl::Require, Ssl::VerifyCa, Ssl::VerifyFull] {
            assert!(tls_config(ssl).is_ok(), "{ssl:?}");
        }
    }
}
