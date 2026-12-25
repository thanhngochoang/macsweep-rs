//! Tells the user when GitHub has a newer release. It only asks for the latest version number:
//! downloading and installing stay with the user.

use std::time::Duration;

use anyhow::{Context, Result};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const RELEASE_PAGE: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases/latest");

/// The latest released version if it is newer than this app.
pub async fn find_update() -> Result<Option<String>> {
    let api = env!("CARGO_PKG_REPOSITORY").replace("https://github.com/", "https://api.github.com/repos/");
    let release: serde_json::Value = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        // GitHub refuses requests without one.
        .user_agent("macsweep-rs")
        .build()?
        .get(format!("{api}/releases/latest"))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let tag = release["tag_name"].as_str().context("the release has no version")?;
    Ok(newer_version(tag, VERSION))
}

/// The version in `tag`, if it is newer than `current`.
fn newer_version(tag: &str, current: &str) -> Option<String> {
    let version = tag.trim_start_matches('v');
    (numbers(version)? > numbers(current)?).then(|| version.to_string())
}

fn numbers(version: &str) -> Option<Vec<u64>> {
    version.split('.').map(|n| n.parse().ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_higher_version_is_an_update() {
        assert_eq!(newer_version("v0.8.3", "0.8.2").as_deref(), Some("0.8.3"));
        assert_eq!(newer_version("v0.10.0", "0.9.9").as_deref(), Some("0.10.0"), "compares numbers, not text");
        for tag in ["v0.8.2", "v0.8.1", "nightly", ""] {
            assert_eq!(newer_version(tag, "0.8.2"), None, "{tag}");
        }
        assert!(numbers(VERSION).is_some());
    }

    #[tokio::test]
    #[ignore = "needs the network"]
    async fn reads_the_latest_release_from_github() {
        // The source is never older than the latest release.
        assert_eq!(find_update().await.unwrap(), None);
    }
}
