//! New versions: checking for them and, when ThunderDB came from the Windows installer,
//! installing them.
//!
//! The check asks GitHub for the latest published release (without user data): first the
//! releases page, which tells it with a redirect and has no hourly limit, and the API if that
//! fails. Nothing is downloaded until the user asks for it. Then the installer of the new
//! version is downloaded, checked against the release's `SHA256SUMS.txt` and run in silent
//! mode; it closes ThunderDB, updates it and opens it again.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context as _, anyhow, bail};
use sha2::{Digest, Sha256};
use thunderdb_core::link::Waker;
use tokio::sync::oneshot;

/// Public repository the releases come from.
pub const REPO: &str = "oscar-develop/thunderdb";
/// The repository's page.
pub const REPO_URL: &str = "https://github.com/oscar-develop/thunderdb";
/// Page with all the ways to download.
pub const DOWNLOAD_PAGE: &str = "https://thundercode.es/thunderdb";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    /// Without the tag's `v`: `0.2.0`.
    pub version: String,
    /// The release's page on GitHub, with what's new.
    pub notes_url: String,
}

/// Version of this executable.
pub fn current() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// What a check found: `Ok(None)` is "you have the latest one"; `Err` says why it couldn't be
/// checked (no connection, GitHub limit…).
pub type Checked = Result<Option<Release>, String>;

/// Asks for the latest release in the background.
pub fn check(runtime: &tokio::runtime::Handle, waker: Waker) -> oneshot::Receiver<Checked> {
    let (tx, rx) = oneshot::channel();
    runtime.spawn(async move {
        let found = match latest(REPO).await {
            Ok(found) => Ok(found.filter(|r| is_newer(&r.version, current()))),
            Err(e) => {
                log::info!("could not check for a new version: {e:#}");
                Err(format!("{e:#}"))
            }
        };
        let _ = tx.send(found);
        waker();
    });
    rx
}

fn client(redirects: reqwest::redirect::Policy) -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(concat!("ThunderDB/", env!("CARGO_PKG_VERSION")))
        .redirect(redirects)
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(30))
        .build()
}

async fn latest(repo: &str) -> anyhow::Result<Option<Release>> {
    match latest_from_page(repo).await {
        Ok(found) => Ok(found),
        Err(e) => {
            log::info!("the releases page didn't answer ({e:#}), asking the API");
            latest_from_api(repo).await
        }
    }
}

/// `github.com/<repo>/releases/latest` redirects to the latest release's page, or to the list
/// of releases if none has been published.
async fn latest_from_page(repo: &str) -> anyhow::Result<Option<Release>> {
    let response = client(reqwest::redirect::Policy::none())?
        .get(format!("https://github.com/{repo}/releases/latest"))
        .send()
        .await?;
    if !response.status().is_redirection() {
        bail!("unexpected answer {}", response.status());
    }
    let location = response
        .headers()
        .get(reqwest::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| anyhow!("no address in the redirect"))?;
    Ok(release_from_location(location))
}

fn release_from_location(location: &str) -> Option<Release> {
    let tag = location.rsplit_once("/releases/tag/")?.1;
    let tag = tag.split(['?', '#']).next().unwrap_or_default();
    if tag.is_empty() {
        return None;
    }
    Some(Release {
        version: tag.trim_start_matches(['v', 'V']).to_owned(),
        notes_url: location.to_owned(),
    })
}

async fn latest_from_api(repo: &str) -> anyhow::Result<Option<Release>> {
    let response = client(reqwest::redirect::Policy::limited(5))?
        .get(format!(
            "https://api.github.com/repos/{repo}/releases/latest"
        ))
        .header("Accept", "application/vnd.github+json")
        .send()
        .await?;
    // No release has been published yet.
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let body = response.error_for_status()?.text().await?;
    Ok(parse_release(&body))
}

fn parse_release(body: &str) -> Option<Release> {
    let json: serde_json::Value = serde_json::from_str(body).ok()?;
    let tag = json.get("tag_name")?.as_str()?;
    let notes_url = json
        .get("html_url")
        .and_then(|u| u.as_str())
        .unwrap_or_default()
        .to_owned();
    Some(Release {
        version: tag.trim_start_matches(['v', 'V']).to_owned(),
        notes_url,
    })
}

/// `1.10.0` is newer than `1.9.3`. A pre-release (`1.2.0-beta.1`) is never offered.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    if candidate.contains('-') {
        return false;
    }
    match (numbers(candidate), numbers(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

fn numbers(version: &str) -> Option<[u64; 3]> {
    let core = version.trim_start_matches(['v', 'V']);
    let core = core.split(['-', '+']).next().unwrap_or_default();
    let mut out = [0; 3];
    for (i, part) in core.split('.').enumerate() {
        *out.get_mut(i)? = part.parse().ok()?;
    }
    Some(out)
}

/// How this copy was installed, which decides whether it can update itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Install {
    /// With the Windows installer: for this user, or for everyone (in Program Files).
    Installer { all_users: bool },
    /// MSI, portable ZIP, another system or a development build: the download page is opened.
    Other,
}

impl Install {
    pub fn detect() -> Self {
        if !cfg!(windows) {
            return Self::Other;
        }
        let Some(dir) = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_owned))
        else {
            return Self::Other;
        };
        // Inno Setup leaves its uninstaller next to the program; the MSI doesn't.
        if !dir.join("unins000.exe").is_file() {
            return Self::Other;
        }
        let per_user = std::env::var_os("LOCALAPPDATA").is_some_and(|local| dir.starts_with(local));
        Self::Installer {
            all_users: !per_user,
        }
    }
}

/// The installer for this processor.
pub fn installer_name() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "ThunderDB-Setup-arm64.exe"
    } else {
        "ThunderDB-Setup-x64.exe"
    }
}

/// Bytes downloaded so far, and the total if known (else 0).
#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    pub total: AtomicU64,
}

impl Progress {
    /// From 0 to 1, or `None` while the size is unknown.
    pub fn fraction(&self) -> Option<f32> {
        let total = self.total.load(Ordering::Relaxed);
        (total > 0).then(|| self.done.load(Ordering::Relaxed) as f32 / total as f32)
    }
}

/// Downloads and checks the installer of `version`. Gives the path of the file, ready to run.
pub fn download(
    runtime: &tokio::runtime::Handle,
    waker: Waker,
    version: String,
    progress: Arc<Progress>,
) -> oneshot::Receiver<Result<PathBuf, String>> {
    let (tx, rx) = oneshot::channel();
    runtime.spawn(async move {
        let result = download_installer(&version, &progress, &waker)
            .await
            .map_err(|e| {
                log::warn!("could not download version {version}: {e:#}");
                format!("{e:#}")
            });
        let _ = tx.send(result);
        waker();
    });
    rx
}

async fn download_installer(
    version: &str,
    progress: &Progress,
    waker: &Waker,
) -> anyhow::Result<PathBuf> {
    let base = format!("{REPO_URL}/releases/download/v{version}");
    let client = client(reqwest::redirect::Policy::limited(10))?;
    let name = installer_name();
    let sums = client
        .get(format!("{base}/SHA256SUMS.txt"))
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    let expected = expected_hash(&sums, name)
        .ok_or_else(|| anyhow!("{name} is not in the release's SHA256SUMS.txt"))?;
    let mut response = client
        .get(format!("{base}/{name}"))
        .send()
        .await?
        .error_for_status()?;
    progress
        .total
        .store(response.content_length().unwrap_or(0), Ordering::Relaxed);
    let mut hasher = Sha256::new();
    let mut bytes = Vec::new();
    let mut shown = 0;
    while let Some(chunk) = response.chunk().await? {
        hasher.update(&chunk);
        bytes.extend_from_slice(&chunk);
        progress.done.store(bytes.len() as u64, Ordering::Relaxed);
        if bytes.len() - shown > 256 * 1024 {
            shown = bytes.len();
            waker();
        }
    }
    let found: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if found != expected {
        bail!("the download doesn't match its SHA-256");
    }
    let path = std::env::temp_dir().join(format!("ThunderDB-{version}-{name}"));
    tokio::fs::write(&path, bytes)
        .await
        .with_context(|| format!("cannot write {}", path.display()))?;
    Ok(path)
}

/// The SHA-256 of `name` in a `SHA256SUMS.txt` (`<hash>  <name>` per line), in lower case.
fn expected_hash(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (hash, file) = line.trim().split_once(char::is_whitespace)?;
        (file.trim().trim_start_matches('*') == name).then(|| hash.to_ascii_lowercase())
    })
}

/// Runs the downloaded installer without questions. It waits for ThunderDB to close, updates it
/// and opens it again (`/RELAUNCH=1`, see `thunderdb.iss`).
pub fn run_installer(path: &Path, all_users: bool) -> std::io::Result<()> {
    let scope = if all_users {
        "/ALLUSERS"
    } else {
        "/CURRENTUSER"
    };
    std::process::Command::new(path)
        .args([
            "/SILENT",
            "/SP-",
            "/SUPPRESSMSGBOXES",
            "/NORESTART",
            "/CLOSEAPPLICATIONS",
            "/RELAUNCH=1",
            scope,
        ])
        .spawn()
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::{
        Progress, download_installer, expected_hash, is_newer, latest, parse_release,
        release_from_location,
    };

    #[test]
    fn versions() {
        assert!(is_newer("0.2.0", "0.1.0"));
        assert!(is_newer("1.10.0", "1.9.3"));
        assert!(is_newer("v0.1.1", "0.1.0"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.0.9", "0.1.0"));
        assert!(!is_newer("0.3.0-beta.1", "0.1.0"));
        assert!(!is_newer("nada", "0.1.0"));
        assert!(!is_newer("1.2.3.4", "0.1.0"));
    }

    #[test]
    fn release_from_github() {
        let body = r#"{"tag_name":"v0.2.0","html_url":"https://github.com/o/r/releases/tag/v0.2.0","draft":false}"#;
        let release = parse_release(body).unwrap();
        assert_eq!(release.version, "0.2.0");
        assert_eq!(
            release.notes_url,
            "https://github.com/o/r/releases/tag/v0.2.0"
        );
        assert_eq!(parse_release("{}"), None);
    }

    #[test]
    fn release_from_the_redirect() {
        let release = release_from_location("https://github.com/o/r/releases/tag/v1.2.0").unwrap();
        assert_eq!(release.version, "1.2.0");
        assert_eq!(
            release.notes_url,
            "https://github.com/o/r/releases/tag/v1.2.0"
        );
        // Without releases it goes to the list.
        assert_eq!(
            release_from_location("https://github.com/o/r/releases"),
            None
        );
    }

    #[test]
    fn hash_of_a_file() {
        let sums = "AB12  ThunderDB-Setup-arm64.exe\ncd34  ThunderDB-Setup-x64.exe\r\n";
        assert_eq!(
            expected_hash(sums, "ThunderDB-Setup-x64.exe").as_deref(),
            Some("cd34")
        );
        assert_eq!(
            expected_hash(sums, "ThunderDB-Setup-arm64.exe").as_deref(),
            Some("ab12")
        );
        assert_eq!(expected_hash(sums, "ThunderDB-x64.msi"), None);
    }

    /// Against the real GitHub, with a repository that always has releases.
    #[test]
    #[ignore = "needs internet"]
    fn latest_from_github() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let release = runtime.block_on(latest("rust-lang/rust")).unwrap().unwrap();
        assert!(is_newer(&release.version, "0.1.0"), "{release:?}");
        assert!(release.notes_url.starts_with("https://github.com/"));
    }

    /// Downloads a published installer and checks it against the release's SHA-256.
    #[test]
    #[ignore = "needs internet"]
    fn installer_from_github() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let progress = Progress::default();
        let waker: thunderdb_core::link::Waker = std::sync::Arc::new(|| {});
        let path = runtime
            .block_on(download_installer("1.1.0", &progress, &waker))
            .unwrap();
        let size = std::fs::metadata(&path).unwrap().len();
        assert!(size > 1_000_000, "{size}");
        assert_eq!(progress.fraction(), Some(1.0));
        std::fs::remove_file(path).unwrap();
    }
}
