//! New version notice.
//!
//! At startup GitHub is asked for the latest published release (a single request, without
//! user data). If it's newer than the installed one, the main window shows a notice
//! with a link to the download page. Nothing is downloaded or installed by itself.

use std::time::Duration;

use thunderdb_core::link::Waker;
use tokio::sync::oneshot;

/// Public repository the releases come from.
pub const REPO: &str = "oscar-develop/thunderdb";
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

/// Asks for the latest release in the background. Returns `None` if there isn't a newer one or if
/// it couldn't be checked (no connection, GitHub limit…): that isn't an error for the user.
pub fn check(runtime: &tokio::runtime::Handle, waker: Waker) -> oneshot::Receiver<Option<Release>> {
    let (tx, rx) = oneshot::channel();
    runtime.spawn(async move {
        let found = match latest(REPO).await {
            Ok(found) => found,
            Err(e) => {
                log::info!("could not check for a new version: {e}");
                None
            }
        };
        let _ = tx.send(found.filter(|r| is_newer(&r.version, current())));
        waker();
    });
    rx
}

async fn latest(repo: &str) -> anyhow::Result<Option<Release>> {
    let client = reqwest::Client::builder()
        .user_agent(concat!("ThunderDB/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(15))
        .build()?;
    let response = client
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

#[cfg(test)]
mod tests {
    use super::{is_newer, latest, parse_release};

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

    /// Against the real GitHub, with a repository that always has releases.
    #[test]
    #[ignore = "necesita internet"]
    fn latest_from_github() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let release = runtime.block_on(latest("rust-lang/rust")).unwrap().unwrap();
        assert!(is_newer(&release.version, "0.1.0"), "{release:?}");
        assert!(release.notes_url.starts_with("https://github.com/"));
    }
}
