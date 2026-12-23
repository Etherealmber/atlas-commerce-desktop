//! The GitHub-Releases update feed and the mandatory-update gate.
//!
//! The desktop app is updated exclusively from this repository's GitHub
//! Releases — never a CDN. Each release carries an `update.json` asset with a
//! mandatory flag. The actual download, checksum verification, helper install
//! and rollback are handled by `fastframe-update`; this module adds the
//! blocking gate shown before the shell when a release marks itself
//! mandatory.

use serde::{Deserialize, Serialize};

use crate::settings::UpdateChannel;

/// Name of the manifest asset every release uploads.
pub const MANIFEST_ASSET: &str = "update.json";

/// The release manifest, signed only by being attached to a GitHub release.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpdateManifest {
    /// The version this release publishes, without a leading `v`.
    pub version: String,
    /// When true, the app must update before reaching the shell.
    #[serde(default)]
    pub mandatory: bool,
    /// Versions older than this one are forced through the mandatory gate.
    #[serde(default)]
    pub minimum_version: Option<String>,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub published_at: String,
}

/// What the interface should do about a fetched manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateDecision {
    /// The feed or running version is not a valid semantic version.
    InvalidVersion,
    /// Nothing newer than the running version.
    UpToDate,
    /// A normal, optional update the settings screen offers.
    Optional { version: String, notes: String },
    /// A blocking update shown before the shell.
    Mandatory { version: String, notes: String },
}

impl UpdateManifest {
    /// Compares the manifest against the running `current_version`.
    #[must_use]
    pub fn decision_for(&self, current_version: &str) -> UpdateDecision {
        let (Ok(version), Ok(current)) = (
            semver::Version::parse(&self.version),
            semver::Version::parse(current_version),
        ) else {
            return UpdateDecision::InvalidVersion;
        };
        let minimum = match self.minimum_version.as_deref() {
            Some(value) => match semver::Version::parse(value) {
                Ok(value) if !value.cmp_precedence(&version).is_gt() => Some(value),
                _ => return UpdateDecision::InvalidVersion,
            },
            None => None,
        };
        if !version.cmp_precedence(&current).is_gt() {
            return UpdateDecision::UpToDate;
        }
        let forced_by_minimum =
            minimum.is_some_and(|minimum| minimum.cmp_precedence(&current).is_gt());
        if self.mandatory || forced_by_minimum {
            UpdateDecision::Mandatory {
                version: self.version.clone(),
                notes: self.notes.clone(),
            }
        } else {
            UpdateDecision::Optional {
                version: self.version.clone(),
                notes: self.notes.clone(),
            }
        }
    }
}

/// Parse a release tag as SemVer. GitHub tags in this repository use a leading
/// `v`; one leading `v` (or `V`) is stripped before strict SemVer parsing.
/// Invalid tags are rejected instead of being guessed at or dropped silently.
#[must_use]
pub fn parse_release_version(tag: &str) -> Option<semver::Version> {
    let trimmed = tag.trim();
    let version = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    semver::Version::parse(version).ok()
}

/// The fields needed to choose a GitHub release without trusting its tag text.
/// Deserializing this shape does not make its strings valid versions.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct GitHubRelease {
    #[serde(default)]
    pub tag_name: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub assets: Vec<GitHubReleaseAsset>,
}

/// Asset entry from a GitHub Releases response.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct GitHubReleaseAsset {
    pub name: String,
    pub browser_download_url: String,
}

impl GitHubRelease {
    /// Parsed version from `tag_name`, or `None` for an invalid tag.
    #[must_use]
    pub fn version(&self) -> Option<semver::Version> {
        parse_release_version(&self.tag_name)
    }
}

/// Choose the highest valid SemVer release for `channel`.
///
/// Drafts are always ignored and invalid tags never become a candidate. The
/// stable channel also rejects GitHub-prerelease entries and tags carrying a
/// SemVer prerelease suffix. The pre-release channel considers both stable and
/// pre-release entries. Selection uses SemVer precedence, not listing order or
/// lexical ordering.
#[must_use]
pub fn select_github_release(
    releases: &[GitHubRelease],
    channel: UpdateChannel,
) -> Option<&GitHubRelease> {
    let mut best: Option<(semver::Version, &GitHubRelease)> = None;
    for release in releases {
        if release.draft {
            continue;
        }
        let Some(version) = release.version() else {
            continue;
        };
        let eligible = match channel {
            UpdateChannel::Stable => !release.prerelease && version.pre.is_empty(),
            UpdateChannel::Prerelease => true,
        };
        if !eligible {
            continue;
        }
        if best
            .as_ref()
            .is_none_or(|(current, _)| version.cmp_precedence(current).is_gt())
        {
            best = Some((version, release));
        }
    }
    best.map(|(_, release)| release)
}

/// Strict SemVer precedence, including prerelease identifiers. Invalid versions
/// never compare as newer; callers handling feeds must report invalid input.
#[must_use]
pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (
        parse_release_version(candidate),
        parse_release_version(current),
    ) {
        (Some(candidate), Some(current)) => candidate.cmp_precedence(&current).is_gt(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, draft: bool, prerelease: bool) -> GitHubRelease {
        GitHubRelease {
            tag_name: tag.to_owned(),
            draft,
            prerelease,
            assets: Vec::new(),
        }
    }

    #[test]
    fn semver_comparisons() {
        assert!(is_newer("0.2.0", "0.1.0"));
        assert!(is_newer("0.1.1", "0.1.0"));
        assert!(is_newer("1.0.0", "0.9.9"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.1.0-rc.1", "0.1.0"));
        assert!(is_newer("0.1.0", "0.1.0-rc.1"));
        assert!(!is_newer("v0.2", "0.1.9"));
        assert!(is_newer("v0.2.0", "0.1.9"));
        assert!(is_newer("V0.2.0", "0.1.9"));
        assert!(is_newer("0.2.0-beta.2", "0.2.0-beta.1"));
        assert!(is_newer("0.2.0-beta.10", "0.2.0-beta.2"));
        assert!(!is_newer("0.2.0-beta.01", "0.2.0-beta.1"));
        assert!(!is_newer("0.2.0+build.2", "0.2.0+build.1"));
        assert!(!is_newer("not-a-version", "0.1.0"));
        assert_eq!(
            parse_release_version("v1.2.3-rc.1").map(|version| version.to_string()),
            Some("1.2.3-rc.1".to_owned())
        );
        assert!(parse_release_version("vv1.2.3").is_none());
    }

    #[test]
    fn stable_discovery_ignores_drafts_and_prerelease_entries() {
        let releases = [
            release("v9.9.9", true, false),
            release("v9.8.0", false, true),
            release("v9.7.0-rc.1", false, false),
            release("v0.3.2", false, false),
            release("v0.4.0", false, false),
        ];
        let selected = select_github_release(&releases, UpdateChannel::Stable).unwrap();
        assert_eq!(selected.tag_name, "v0.4.0");
        assert_eq!(
            selected.version().map(|version| version.to_string()),
            Some("0.4.0".to_owned())
        );
    }

    #[test]
    fn prerelease_discovery_considers_both_channels_and_picks_highest_semver() {
        let releases = [
            release("v0.5.0-rc.2", false, true),
            release("v0.5.0-rc.10", false, true),
            release("v0.4.0", false, false),
            release("v0.4.9", false, true),
            release("v9.0.0-rc.1", true, true),
        ];
        let selected = select_github_release(&releases, UpdateChannel::Prerelease).unwrap();
        assert_eq!(selected.tag_name, "v0.5.0-rc.10");
        // A final release outranks every prerelease of the same version.
        let with_final = [releases.as_slice(), &[release("v0.5.0", false, false)]].concat();
        let selected = select_github_release(&with_final, UpdateChannel::Prerelease).unwrap();
        assert_eq!(selected.tag_name, "v0.5.0");
    }

    #[test]
    fn discovery_ignores_invalid_tags_and_never_panics_on_empty_input() {
        let releases = [
            release("nightly", false, false),
            release("v", false, false),
            release("v1.2", false, false),
            release("1.2.3.4", false, false),
            release("v01.2.3", false, false),
            release("v1.2.3-01", false, true),
            release("v2.0.0", false, false),
        ];
        assert_eq!(
            select_github_release(&releases, UpdateChannel::Stable)
                .map(|release| release.tag_name.as_str()),
            Some("v2.0.0")
        );
        assert!(select_github_release(&[], UpdateChannel::Stable).is_none());
        assert!(select_github_release(&releases[..6], UpdateChannel::Stable).is_none());
        assert!(select_github_release(&releases[..6], UpdateChannel::Prerelease).is_none());
    }

    #[test]
    fn invalid_manifest_never_reports_up_to_date() {
        let mut manifest = UpdateManifest {
            version: "not-semver".into(),
            mandatory: false,
            minimum_version: None,
            notes: String::new(),
            published_at: String::new(),
        };
        assert_eq!(
            manifest.decision_for("0.1.0"),
            UpdateDecision::InvalidVersion
        );
        manifest.version = "0.2.0".into();
        manifest.minimum_version = Some("0.3.0".into());
        assert_eq!(
            manifest.decision_for("0.1.0"),
            UpdateDecision::InvalidVersion
        );
        manifest.minimum_version = Some("garbage".into());
        assert_eq!(
            manifest.decision_for("0.1.0"),
            UpdateDecision::InvalidVersion
        );
    }

    #[test]
    fn optional_update() {
        let manifest = UpdateManifest {
            version: "0.2.0".to_owned(),
            mandatory: false,
            minimum_version: None,
            notes: "Corrections".to_owned(),
            published_at: String::new(),
        };
        assert_eq!(
            manifest.decision_for("0.1.0"),
            UpdateDecision::Optional {
                version: "0.2.0".to_owned(),
                notes: "Corrections".to_owned()
            }
        );
        assert_eq!(manifest.decision_for("0.2.0"), UpdateDecision::UpToDate);
    }

    #[test]
    fn mandatory_gate_blocks_old_versions() {
        let manifest = UpdateManifest {
            version: "0.3.0".to_owned(),
            mandatory: false,
            minimum_version: Some("0.2.0".to_owned()),
            notes: String::new(),
            published_at: String::new(),
        };
        assert!(matches!(
            manifest.decision_for("0.1.0"),
            UpdateDecision::Mandatory { .. }
        ));
        assert!(matches!(
            manifest.decision_for("0.2.0"),
            UpdateDecision::Optional { .. }
        ));
        let forced = UpdateManifest {
            version: "0.3.0".to_owned(),
            mandatory: true,
            minimum_version: None,
            notes: String::new(),
            published_at: String::new(),
        };
        assert!(matches!(
            forced.decision_for("0.2.0"),
            UpdateDecision::Mandatory { .. }
        ));
    }
}
