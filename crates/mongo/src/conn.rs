//! A profile's connection data and driver errors in the interface language.

use std::collections::HashMap;
use std::fmt;
use std::time::Duration;

use mongodb::Client;
use mongodb::bson::{Document, doc};
use mongodb::error::{Error, ErrorKind, WriteFailure};
use mongodb::options::{ClientOptions, Credential, ServerAddress, Tls, TlsOptions};
use thunderdb_core::secrets::Secret;
use thunderdb_core::{Profile, Text, UiError};

pub const CONNECT_FAILED: Text = Text::new(
    "No se ha podido conectar",
    "No s'ha pogut connectar",
    "Could not connect",
);
pub const COMMAND_FAILED: Text =
    Text::new("Error del servidor", "Error del servidor", "Server error");
const AUTH_FAILED: Text = Text::new(
    "Usuario o contraseña incorrectos",
    "Usuari o contrasenya incorrectes",
    "Wrong user or password",
);
const BAD_CONFIG: Text = Text::new(
    "Los datos de conexión no son válidos",
    "Les dades de connexió no són vàlides",
    "The connection details are not valid",
);
const NO_SERVER: Text = Text::new(
    "No se encuentra el servidor",
    "No es troba el servidor",
    "Server not found",
);
pub const TIMED_OUT: Text = Text::new(
    "Ha pasado el tiempo máximo",
    "Ha passat el temps màxim",
    "Timed out",
);
pub const UNAUTHORIZED: Text = Text::new(
    "El usuario no tiene permiso",
    "L'usuari no té permís",
    "The user does not have permission",
);

#[derive(Clone)]
enum Source {
    Url(String),
    Options(Box<ClientOptions>),
}

/// What's needed to connect. Created without touching the network.
#[derive(Clone)]
pub struct Target {
    source: Source,
    connect_timeout: Duration,
    pub database: String,
    pub read_only: bool,
    pub query_timeout: Option<Duration>,
    pub page_size: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerInfo {
    /// Just the number: `8.0.4`.
    pub version: String,
    /// `standalone`, `replica set` or `sharded`.
    pub topology: String,
}

impl fmt::Display for ServerInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MongoDB {}", self.version)
    }
}

impl Target {
    pub fn new(profile: &Profile, secrets: &HashMap<String, Secret>) -> Result<Self, UiError> {
        let secret = |key: &str| secrets.get(key).map(Secret::expose).unwrap_or_default();
        let seconds = |key: &str| Duration::from_secs(u64::try_from(profile.int(key)).unwrap_or(0));
        let connect_timeout = seconds("connect_timeout").max(Duration::from_secs(1));
        let source = if profile.str("mode") == "url" {
            let url = secret("url").trim().to_owned();
            if !url.starts_with("mongodb://") && !url.starts_with("mongodb+srv://") {
                return Err(UiError::new(BAD_CONFIG, "mongodb://… o mongodb+srv://…"));
            }
            Source::Url(thunderdb_core::url::encode_userinfo(&url))
        } else {
            let host = profile.str("host").trim();
            if host.is_empty() {
                return Err(UiError::new(BAD_CONFIG, "host"));
            }
            let port =
                u16::try_from(profile.int("port")).map_err(|e| UiError::new(BAD_CONFIG, e))?;
            let mut options = ClientOptions::builder()
                .hosts(vec![ServerAddress::Tcp {
                    host: host.to_owned(),
                    port: Some(port),
                }])
                .build();
            let user = profile.str("username").trim();
            if !user.is_empty() {
                let source = profile.str("auth_source").trim();
                options.credential = Some(
                    Credential::builder()
                        .username(user.to_owned())
                        .password(secret("password").to_owned())
                        .source((!source.is_empty()).then(|| source.to_owned()))
                        .build(),
                );
            }
            if profile.bool("tls") {
                options.tls = Some(Tls::Enabled(TlsOptions::default()));
            }
            Source::Options(Box::new(options))
        };
        let query = seconds("query_timeout");
        Ok(Self {
            source,
            connect_timeout,
            database: profile.str("database").trim().to_owned(),
            read_only: profile.bool("read_only"),
            query_timeout: (!query.is_zero()).then_some(query),
            page_size: usize::try_from(profile.int("page_size"))
                .unwrap_or(100)
                .clamp(1, 10_000),
        })
    }

    /// Creates the client (which carries its own connection pool) without connecting yet.
    pub async fn client(&self) -> Result<Client, UiError> {
        let mut options = match &self.source {
            Source::Url(url) => ClientOptions::parse(url)
                .await
                .map_err(|e| error(BAD_CONFIG, &e))?,
            Source::Options(options) => (**options).clone(),
        };
        options.app_name = Some("ThunderDB".into());
        options.connect_timeout = Some(self.connect_timeout);
        options.server_selection_timeout = Some(self.connect_timeout);
        // In a connection string, the string's database wins, if there's no other.
        Client::with_options(options).map_err(|e| error(BAD_CONFIG, &e))
    }

    /// Connects and identifies the server.
    pub async fn identify(&self, client: &Client) -> Result<ServerInfo, UiError> {
        let admin = client.database("admin");
        let build = admin
            .run_command(doc! { "buildInfo": 1 })
            .await
            .map_err(|e| error(CONNECT_FAILED, &e))?;
        // `hello` only arrived in 4.4.2, 4.2.10, 4.0.21 and 3.6.21: anything older answers
        // CommandNotFound and only knows `isMaster`, which gives the same document.
        let hello = match admin.run_command(doc! { "hello": 1 }).await {
            Err(e) if is_unknown_command(&e) => admin.run_command(doc! { "isMaster": 1 }).await,
            reply => reply,
        }
        .map_err(|e| error(CONNECT_FAILED, &e))?;
        Ok(ServerInfo {
            version: build.get_str("version").unwrap_or("?").to_owned(),
            topology: topology(&hello).into(),
        })
    }

    /// "Test connection": creates a client, identifies the server and drops it.
    pub async fn probe(&self) -> Result<ServerInfo, UiError> {
        let client = self.client().await?;
        let info = self.identify(&client).await;
        client.shutdown().await;
        info
    }

    /// Database of the connection string, if it has one.
    pub fn url_database(&self) -> Option<String> {
        let Source::Url(url) = &self.source else {
            return None;
        };
        let rest = url.split_once("://")?.1;
        let path = rest.split_once('/')?.1;
        let name = path.split(['?', '#']).next()?;
        (!name.is_empty()).then(|| name.to_owned())
    }
}

fn is_unknown_command(e: &Error) -> bool {
    matches!(e.kind.as_ref(), ErrorKind::Command(c) if c.code == 59)
}

fn topology(hello: &Document) -> &'static str {
    if hello.get_str("msg") == Ok("isdbgrid") {
        "sharded"
    } else if hello.contains_key("setName") {
        "replica set"
    } else {
        "standalone"
    }
}

/// Driver error for the interface. Permission and authentication ones are explained separately.
pub fn error(title: Text, e: &Error) -> UiError {
    let (title, detail) = match e.kind.as_ref() {
        ErrorKind::Authentication { message, .. } => (AUTH_FAILED, message.clone()),
        ErrorKind::ServerSelection { message, .. } => (NO_SERVER, message.clone()),
        ErrorKind::Command(c) if c.code == 13 => (UNAUTHORIZED, c.message.clone()),
        ErrorKind::Command(c) if c.code == 50 => (TIMED_OUT, c.message.clone()),
        ErrorKind::Command(c) => (
            title,
            format!("{} ({}): {}", c.code_name, c.code, c.message),
        ),
        ErrorKind::Write(WriteFailure::WriteError(w)) => {
            (title, format!("{}: {}", w.code, w.message))
        }
        _ => (title, e.to_string()),
    };
    UiError::new(title, detail)
}

#[cfg(test)]
mod tests {
    use super::*;
    use thunderdb_core::Profile;

    fn profile(config: &[(&str, serde_json::Value)]) -> Profile {
        let mut profile = Profile::new(&crate::MongoModule);
        for (key, value) in config {
            profile.config.insert((*key).into(), value.clone());
        }
        profile
    }

    #[test]
    fn targets_from_profiles() {
        let target = Target::new(&profile(&[]), &HashMap::new()).unwrap();
        assert_eq!(target.page_size, 100);
        assert!(target.query_timeout.is_none());

        let mut secrets = HashMap::new();
        secrets.insert(
            "url".to_owned(),
            Secret::new("mongodb://a:b@h:1/tienda?authSource=admin"),
        );
        let url = profile(&[("mode", "url".into())]);
        let target = Target::new(&url, &secrets).unwrap();
        assert_eq!(target.url_database().as_deref(), Some("tienda"));

        secrets.insert("url".to_owned(), Secret::new("http://nothing"));
        assert!(Target::new(&url, &secrets).is_err());
    }
}
