//! Checks GitHub Releases for newer DMG-84 versions and downloads matching installers.

use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use reqwest::header::{ACCEPT, USER_AGENT};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{Error, Result};

pub const REPO: &str = "ThatOneDev78601/DMG-84";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available,
    Downloading,
    Downloaded,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseInfo {
    pub version: String,
    pub tag: String,
    pub notes: String,
    pub release_url: String,
    pub asset_name: Option<String>,
    pub asset_size: Option<u64>,
    pub download_url: Option<String>,
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateView {
    pub status: UpdateStatus,
    pub current_version: String,
    pub available: Option<ReleaseInfo>,
    pub downloaded_path: Option<String>,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub detail: Option<String>,
}

impl Default for UpdateView {
    fn default() -> Self {
        Self {
            status: UpdateStatus::Idle,
            current_version: CURRENT_VERSION.into(),
            available: None,
            downloaded_path: None,
            downloaded_bytes: 0,
            total_bytes: None,
            detail: None,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct GhAsset {
    pub name: String,
    pub size: u64,
    pub browser_download_url: String,
    #[serde(default)]
    pub digest: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct GhRelease {
    pub tag_name: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub body: String,
    pub html_url: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub assets: Vec<GhAsset>,
}

/// Parses app release tags such as `app-v0.2.0`, `v0.2.0`, or `0.2.0` into `(major, minor, patch)`.
pub fn parse_semver(tag: &str) -> Option<(u64, u64, u64)> {
    let trimmed = tag.trim();
    let stripped = trimmed
        .strip_prefix("app-v")
        .or_else(|| trimmed.strip_prefix("app-V"))
        .or_else(|| trimmed.strip_prefix('v'))
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    let mut parts = stripped.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch_raw = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let patch = patch_raw.parse::<u64>().ok()?;
    Some((major, minor, patch))
}

/// Rejects path separators, parent components, and unsafe filenames from release metadata.
pub fn sanitize_asset_filename(name: &str) -> Option<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.contains(['/', '\\', '\0']) {
        return None;
    }
    let mut comps = Path::new(trimmed).components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(_)), None) => Some(trimmed.to_string()),
        _ => None,
    }
}

/// Parses GitHub's `sha256:<64 hex>` asset digest when present.
pub fn parse_sha256_digest(digest: Option<&str>) -> Option<String> {
    let hex = digest?.trim().strip_prefix("sha256:")?;
    if hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(hex.to_ascii_lowercase())
    } else {
        None
    }
}

fn asset_priority(name: &str, os: &str) -> Option<u8> {
    let lower = name.to_ascii_lowercase();
    match os {
        "windows" => {
            if lower.ends_with(".exe") {
                Some(if lower.contains("setup") || lower.contains("x64") { 0 } else { 1 })
            } else if lower.ends_with(".msi") {
                Some(2)
            } else {
                None
            }
        }
        "macos" => {
            if lower.ends_with(".dmg") {
                Some(if lower.contains("universal") { 0 } else { 1 })
            } else if lower.ends_with(".app.tar.gz") || lower.ends_with(".zip") {
                Some(2)
            } else {
                None
            }
        }
        "linux" => {
            if lower.ends_with(".appimage") {
                Some(0)
            } else if lower.ends_with(".deb") {
                Some(1)
            } else {
                None
            }
        }
        _ => None,
    }
}

pub fn select_asset<'a>(assets: &'a [GhAsset], os: &str) -> Option<&'a GhAsset> {
    assets
        .iter()
        .filter(|a| sanitize_asset_filename(&a.name).is_some() && a.browser_download_url.starts_with("https://"))
        .filter_map(|a| asset_priority(&a.name, os).map(|rank| (rank, a)))
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, asset)| asset)
}

pub fn select_latest_release(releases: &[GhRelease], current: (u64, u64, u64), os: &str) -> Option<ReleaseInfo> {
    let (ver, rel) = releases
        .iter()
        .filter(|r| !r.draft && !r.prerelease && r.html_url.starts_with("https://"))
        .filter_map(|r| parse_semver(&r.tag_name).map(|v| (v, r)))
        .filter(|(v, _)| *v > current)
        .max_by_key(|(v, _)| *v)?;

    let asset = select_asset(&rel.assets, os);
    let version = format!("{}.{}.{}", ver.0, ver.1, ver.2);
    let notes = if rel.body.trim().is_empty() {
        rel.name.trim().to_string()
    } else {
        rel.body.trim().to_string()
    };

    Some(ReleaseInfo {
        version,
        tag: rel.tag_name.clone(),
        notes,
        release_url: rel.html_url.clone(),
        asset_name: asset.and_then(|a| sanitize_asset_filename(&a.name)),
        asset_size: asset.map(|a| a.size),
        download_url: asset.map(|a| a.browser_download_url.clone()),
        sha256: asset.and_then(|a| parse_sha256_digest(a.digest.as_deref())),
    })
}

pub fn http_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| Error::Other(format!("Could not start HTTP client: {e}")))
}

pub async fn fetch_latest_release(client: &reqwest::Client, current_version: &str, os: &str) -> Result<Option<ReleaseInfo>> {
    let current = parse_semver(current_version)
        .ok_or_else(|| Error::Other(format!("Invalid current version {current_version}")))?;
    let url = format!("https://api.github.com/repos/{REPO}/releases?per_page=10");
    let resp = client
        .get(url)
        .header(USER_AGENT, format!("DMG-84/{current_version}"))
        .header(ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| Error::Other(format!("Could not reach GitHub: {e}")))?;

    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !resp.status().is_success() {
        return Err(Error::Other(format!("GitHub returned HTTP {}", resp.status().as_u16())));
    }

    let releases: Vec<GhRelease> = resp
        .json()
        .await
        .map_err(|e| Error::Other(format!("Could not read release list: {e}")))?;
    Ok(select_latest_release(&releases, current, os))
}

pub async fn download_release_asset(
    release: &ReleaseInfo,
    dest_dir: &Path,
    mut on_progress: impl FnMut(u64, Option<u64>),
) -> Result<PathBuf> {
    let filename = release
        .asset_name
        .as_deref()
        .and_then(sanitize_asset_filename)
        .ok_or_else(|| Error::File("No installer file is attached to this release.".into()))?;
    let url = release
        .download_url
        .as_deref()
        .filter(|u| u.starts_with("https://"))
        .ok_or_else(|| Error::File("This release has no HTTPS download URL.".into()))?;

    std::fs::create_dir_all(dest_dir)?;
    let target = dest_dir.join(&filename);
    let partial = dest_dir.join(format!("{filename}.part"));

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| Error::Other(format!("Could not start HTTP client: {e}")))?;
    let mut resp = client
        .get(url)
        .header(USER_AGENT, format!("DMG-84/{CURRENT_VERSION}"))
        .send()
        .await
        .map_err(|e| Error::Other(format!("Download failed: {e}")))?;

    if !resp.status().is_success() {
        return Err(Error::Other(format!("Download returned HTTP {}", resp.status().as_u16())));
    }

    let total = resp.content_length().or(release.asset_size);
    let mut file = std::fs::File::create(&partial)?;
    let mut hasher = Sha256::new();
    let mut downloaded = 0u64;
    on_progress(0, total);

    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| Error::Other(format!("Download interrupted: {e}")))?
    {
        if let Err(err) = file.write_all(&chunk) {
            let _ = std::fs::remove_file(&partial);
            return Err(err.into());
        }
        hasher.update(&chunk);
        downloaded += chunk.len() as u64;
        on_progress(downloaded, total);
    }
    file.flush()?;
    drop(file);

    if downloaded == 0 {
        let _ = std::fs::remove_file(&partial);
        return Err(Error::File("Downloaded update file was empty.".into()));
    }
    if let Some(expected) = &release.sha256 {
        let actual = format!("{:x}", hasher.finalize());
        if actual != *expected {
            let _ = std::fs::remove_file(&partial);
            return Err(Error::File("Downloaded update failed checksum verification.".into()));
        }
    }

    if target.exists() {
        let _ = std::fs::remove_file(&target);
    }
    std::fs::rename(&partial, &target)?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel(tag: &str, assets: Vec<(&str, &str)>) -> GhRelease {
        GhRelease {
            tag_name: tag.into(),
            name: tag.into(),
            body: format!("Changes for {tag}"),
            html_url: format!("https://github.com/{REPO}/releases/tag/{tag}"),
            draft: false,
            prerelease: false,
            assets: assets
                .into_iter()
                .map(|(n, u)| GhAsset {
                    name: n.into(),
                    size: 1024,
                    browser_download_url: u.into(),
                    digest: None,
                })
                .collect(),
        }
    }

    #[test]
    fn parses_release_tags_and_ignores_unrelated_tags() {
        assert_eq!(parse_semver("app-v0.2.0"), Some((0, 2, 0)));
        assert_eq!(parse_semver("v1.0.3"), Some((1, 0, 3)));
        assert_eq!(parse_semver("0.1.0"), Some((0, 1, 0)));
        assert_eq!(parse_semver("app-v0.2.0-rc1"), None);
        assert_eq!(parse_semver("link-rev16"), None);
    }

    #[test]
    fn picks_highest_stable_release_and_platform_installer() {
        let releases = vec![
            rel("link-rev16", vec![("TIBOYLNK.8xp", "https://example.com/TIBOYLNK.8xp")]),
            GhRelease {
                prerelease: true,
                ..rel("app-v0.9.0", vec![("DMG-84_0.9.0_x64-setup.exe", "https://example.com/beta.exe")])
            },
            rel(
                "app-v0.2.0",
                vec![
                    ("DMG-84_0.2.0_universal.dmg", "https://example.com/app.dmg"),
                    ("DMG-84_0.2.0_x64-setup.exe", "https://example.com/setup.exe"),
                ],
            ),
            rel("app-v0.1.0", vec![("DMG-84_0.1.0_x64-setup.exe", "https://example.com/old.exe")]),
        ];

        let win = select_latest_release(&releases, (0, 1, 0), "windows").unwrap();
        assert_eq!(win.version, "0.2.0");
        assert_eq!(win.asset_name.as_deref(), Some("DMG-84_0.2.0_x64-setup.exe"));

        let mac = select_latest_release(&releases, (0, 1, 0), "macos").unwrap();
        assert_eq!(mac.asset_name.as_deref(), Some("DMG-84_0.2.0_universal.dmg"));

        assert_eq!(select_latest_release(&releases, (0, 2, 0), "windows"), None);
    }

    #[test]
    fn rejects_unsafe_asset_names_and_parses_sha256() {
        assert_eq!(sanitize_asset_filename("../evil.exe"), None);
        assert_eq!(sanitize_asset_filename("sub/setup.exe"), None);
        assert_eq!(sanitize_asset_filename("DMG-84_0.2.0_x64-setup.exe").as_deref(), Some("DMG-84_0.2.0_x64-setup.exe"));
        assert_eq!(
            parse_sha256_digest(Some("sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")).as_deref(),
            Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        );
        assert_eq!(parse_sha256_digest(Some("sha256:short")), None);
    }
}
