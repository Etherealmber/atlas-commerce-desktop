//! Update discovery and GitHub installation support. CDN manifests are
//! validated independently of GitHub's cache and never imply installation.

use atlas_core::settings::UpdateChannel;
use atlas_core::update_feed::{
    GitHubRelease, MANIFEST_ASSET, UpdateManifest, parse_release_version, select_github_release,
};
use fastframe_update::{MacConfig, ReqwestTransport, UpdateConfig, Updater};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::Path;

const REPOSITORY: &str = "Etherealmber/atlas-commerce-desktop";
const SLUG: &str = "atlas-commerce-desktop";
const APP_NAME: &str = "Atlas Commerce Desktop";

/// The updater configuration. The Ed25519 publisher key is compiled in only
/// when the release workflow supplies `ATLAS_UPDATE_PUBLIC_KEY`; without it
/// the signed-checksum step is skipped and GitHub-served sha256 checksums
/// still guard every download.
pub const CONFIG: UpdateConfig = UpdateConfig {
    macos: MacConfig {
        bundle_ids: &["com.etherealmber.AtlasCommerceDesktop"],
        executable_names: &[SLUG],
        legacy_bundle_names: &[],
    },
    publisher_key: option_env!("ATLAS_UPDATE_PUBLIC_KEY"),
    // The release workflow lists the AppImage in checksums.txt, so an
    // AppImage install may replace itself on the next release.
    appimage: true,
    ..UpdateConfig::new(REPOSITORY, APP_NAME, SLUG, env!("CARGO_PKG_VERSION"))
};

/// What survives between launches so automatic checks stay inside GitHub's
/// unauthenticated quota (60 requests per hour per public address).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateCache {
    /// ETags of the GitHub Releases listing per channel; a matching one
    /// answers `304` and does not count against the API quota. They are kept
    /// apart so switching channel never reuses the other channel's validator.
    pub etag: Option<String>,
    pub etag_prerelease: Option<String>,
    /// A 304 is meaningful only together with the previously parsed manifest.
    pub manifest_stable: Option<UpdateManifest>,
    pub manifest_prerelease: Option<UpdateManifest>,
    /// Unix timestamp of the last completed check, successful or not.
    pub last_checked_unix: u64,
    /// While set, GitHub answered that the quota was exhausted; no request
    /// is sent before it.
    pub rate_limited_until_unix: u64,
    /// Newest version seen, for an informative status line.
    pub last_version: Option<String>,
}

impl UpdateCache {
    /// Reads the file; a corrupt or missing cache simply starts empty.
    #[must_use]
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) {
        let json = serde_json::to_vec_pretty(self).unwrap_or_default();
        if let Err(error) = fastframe_file::write(path, json) {
            // A cache that cannot be written only costs one extra request;
            // never block an update or the interface for it.
            log::warn!("update cache write failed: {error}");
        }
    }

    /// Seconds still to wait when GitHub asked us to back off.
    #[must_use]
    pub fn blocked_for(&self, now: u64) -> Option<u64> {
        (self.rate_limited_until_unix > now).then(|| self.rate_limited_until_unix - now)
    }
}

/// Answer of one check, with the cache to persist.
#[derive(Debug)]
pub struct UpdateCheck {
    pub desktop_release: Option<atlas_core::desktop_update::DesktopRelease>,
    pub manifest: Option<UpdateManifest>,
    pub cache: UpdateCache,
    /// GitHub answered `304 Not Modified`: nothing changed since last time.
    pub not_modified: bool,
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// Reads the rate-limit headers and the ETag of a GitHub response.
fn remember_headers(
    cache: &mut UpdateCache,
    headers: &reqwest::header::HeaderMap,
    prerelease: bool,
) {
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    };
    if let Some(etag) = header("etag") {
        if prerelease {
            cache.etag_prerelease = Some(etag);
        } else {
            cache.etag = Some(etag);
        }
    }
    let remaining = header("x-ratelimit-remaining").and_then(|value| value.parse::<u64>().ok());
    if remaining == Some(0)
        && let Some(reset) = header("x-ratelimit-reset").and_then(|value| value.parse().ok())
    {
        cache.rate_limited_until_unix = reset;
    }
}

const WORKER_URL: &str = "https://api.afmarbre.com/api/app/desktop-update";
const CDN_URL: &str = "https://cdn1.afmarbre.com/app-updates/desktop/latest.json";
const MAX_DESKTOP_MANIFEST: usize = 128 * 1024;

fn desktop_target(os: &str, cpu: &str) -> Option<(&'static str, &'static str)> {
    let arch = match cpu {
        "x86_64" => "x86_64",
        "aarch64" => "arm64",
        _ => return None,
    };
    match os {
        "windows" => Some(("windows", "universal")),
        "macos" => Some(("macos", "universal")),
        "linux" => Some(("linux", arch)),
        _ => None,
    }
}

#[derive(Debug)]
enum DesktopFetchError {
    Unavailable,
    Invalid(String),
}

async fn desktop_source(
    client: &reqwest::Client,
    url: &str,
    params: Option<&[(&str, &str)]>,
    prerelease: bool,
    os: &str,
    arch: &str,
    _direct: bool,
) -> Result<Option<atlas_core::desktop_update::DesktopRelease>, DesktopFetchError> {
    let mut request = client
        .get(url)
        .header(reqwest::header::CACHE_CONTROL, "no-cache");
    if let Some(params) = params {
        request = request.query(params);
    }
    let mut response = request
        .send()
        .await
        .map_err(|_| DesktopFetchError::Unavailable)?;
    let status = response.status();
    if status.is_server_error() {
        return Err(DesktopFetchError::Unavailable);
    }
    if status == reqwest::StatusCode::NOT_FOUND || status == reqwest::StatusCode::NO_CONTENT {
        return Ok(None);
    }
    if !status.is_success() {
        return Err(DesktopFetchError::Invalid(format!(
            "Flux Desktop : HTTP {status}"
        )));
    }
    if response
        .content_length()
        .is_some_and(|n| n > MAX_DESKTOP_MANIFEST as u64)
    {
        return Err(DesktopFetchError::Invalid(
            "Manifeste Desktop trop volumineux".into(),
        ));
    }
    let mut data = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| DesktopFetchError::Unavailable)?
    {
        if chunk.len() > MAX_DESKTOP_MANIFEST.saturating_sub(data.len()) {
            return Err(DesktopFetchError::Invalid(
                "Manifeste Desktop trop volumineux".into(),
            ));
        }
        data.extend_from_slice(&chunk);
    }
    atlas_core::desktop_update::parse_desktop_release(
        &data,
        env!("CARGO_PKG_VERSION"),
        prerelease,
        os,
        arch,
    )
    .map_err(|error| DesktopFetchError::Invalid(format!("Manifeste Desktop invalide : {error}")))
}

/// Discover Desktop metadata without credentials. Network failures can fall
/// back, but cannot be presented as proof that the application is current.
///
/// # Errors
/// Invalid metadata, HTTP errors, and unavailable sources are reported explicitly.
pub async fn fetch_manifest(
    prerelease: bool,
    cache: UpdateCache,
    cache_path: std::path::PathBuf,
) -> Result<UpdateCheck, String> {
    let Some((os, arch)) = desktop_target(std::env::consts::OS, std::env::consts::ARCH) else {
        return fetch_github_manifest(prerelease, cache, cache_path).await;
    };
    let client = reqwest::Client::builder()
        .user_agent(concat!(
            "atlas-commerce-desktop/",
            env!("CARGO_PKG_VERSION")
        ))
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|_| "Client de mise à jour indisponible".to_owned())?;
    let channel = if prerelease { "prerelease" } else { "stable" };
    let params = [
        ("platform", os),
        ("arch", arch),
        ("version", env!("CARGO_PKG_VERSION")),
        ("channel", channel),
    ];
    let (found, unreachable) =
        discover_desktop(&client, WORKER_URL, CDN_URL, &params, prerelease, os, arch).await?;
    if let Some(release) = found {
        let mut cache = cache;
        cache.last_checked_unix = now_unix();
        return Ok(UpdateCheck {
            manifest: Some(release.manifest.clone()),
            desktop_release: Some(release),
            cache,
            not_modified: false,
        });
    }
    let github = fetch_github_manifest(prerelease, cache, cache_path).await?;
    if unreachable
        && github.manifest.as_ref().is_none_or(|m| {
            !matches!(
                m.decision_for(env!("CARGO_PKG_VERSION")),
                atlas_core::update_feed::UpdateDecision::Optional { .. }
                    | atlas_core::update_feed::UpdateDecision::Mandatory { .. }
            )
        })
    {
        return Err("Le service Desktop est injoignable ; impossible de confirmer que cette version est à jour.".into());
    }
    Ok(github)
}

async fn discover_desktop(
    client: &reqwest::Client,
    worker_url: &str,
    cdn_url: &str,
    params: &[(&str, &str)],
    prerelease: bool,
    os: &str,
    arch: &str,
) -> Result<(Option<atlas_core::desktop_update::DesktopRelease>, bool), String> {
    match desktop_source(
        client,
        worker_url,
        Some(params),
        prerelease,
        os,
        arch,
        false,
    )
    .await
    {
        Ok(Some(release)) => Ok((Some(release), false)),
        Err(DesktopFetchError::Invalid(error)) => Err(error),
        worker_result => {
            let worker_unreachable = matches!(worker_result, Err(DesktopFetchError::Unavailable));
            match desktop_source(client, cdn_url, None, prerelease, os, arch, true).await {
                Ok(result) => Ok((result, false)),
                Err(DesktopFetchError::Invalid(error)) => Err(error),
                Err(DesktopFetchError::Unavailable) => Ok((None, worker_unreachable)),
            }
        }
    }
}

const MAX_GITHUB_RELEASES_BODY: usize = 4 * 1024 * 1024;

fn channel_etag(cache: &UpdateCache, prerelease: bool) -> Option<String> {
    if prerelease {
        cache.etag_prerelease.clone()
    } else {
        cache.etag.clone()
    }
}

fn set_channel_etag(cache: &mut UpdateCache, prerelease: bool, etag: Option<String>) {
    if prerelease {
        cache.etag_prerelease = etag;
    } else {
        cache.etag = etag;
    }
}

fn channel_manifest(cache: &UpdateCache, prerelease: bool) -> Option<UpdateManifest> {
    if prerelease {
        cache.manifest_prerelease.clone()
    } else {
        cache.manifest_stable.clone()
    }
}

fn set_channel_manifest(
    cache: &mut UpdateCache,
    prerelease: bool,
    manifest: Option<UpdateManifest>,
) {
    if prerelease {
        cache.manifest_prerelease = manifest;
    } else {
        cache.manifest_stable = manifest;
    }
}

/// Fetches the highest valid SemVer release's `update.json`, if one exists.
///
/// Both channels use the same bounded GitHub Releases listing. Stable ignores
/// drafts and pre-release entries; Pre-release considers both and picks the
/// highest valid SemVer tag. `If-None-Match` is sent only when a previous ETag
/// belongs to a cached manifest for the same channel. A rate-limit window is
/// recorded and no request is sent while it remains open.
///
/// # Errors
/// Network, HTTP, parse or manifest/tag inconsistency, as French messages.
async fn fetch_github_manifest(
    prerelease: bool,
    cache: UpdateCache,
    cache_path: std::path::PathBuf,
) -> Result<UpdateCheck, String> {
    let client = reqwest::Client::builder()
        .user_agent(concat!(
            "atlas-commerce-desktop/",
            env!("CARGO_PKG_VERSION")
        ))
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|_| "Client de mise à jour indisponible".to_owned())?;
    let url = format!("https://api.github.com/repos/{REPOSITORY}/releases?per_page=100");
    fetch_github_manifest_at(&client, &url, prerelease, cache, cache_path).await
}

async fn fetch_github_manifest_at(
    client: &reqwest::Client,
    releases_url: &str,
    prerelease: bool,
    mut cache: UpdateCache,
    cache_path: std::path::PathBuf,
) -> Result<UpdateCheck, String> {
    let now = now_unix();
    if let Some(remaining) = cache.blocked_for(now) {
        return Err(format!(
            "GitHub limite les vérifications pour encore {} min. Réessayez ensuite.",
            remaining.div_ceil(60)
        ));
    }
    let cached_manifest = channel_manifest(&cache, prerelease);
    let old_etag = channel_etag(&cache, prerelease);
    let mut request = client
        .get(releases_url)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json");
    if let Some(etag) = old_etag.clone().filter(|_| cached_manifest.is_some()) {
        request = request.header(reqwest::header::IF_NONE_MATCH, etag);
    }
    let response = request.send().await.map_err(|_| {
        "Vérification GitHub impossible : appareil hors ligne ou service injoignable.".to_owned()
    })?;
    cache.last_checked_unix = now;
    let status = response.status();
    let response_etag = response
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let headers = response.headers().clone();
    remember_headers(&mut cache, &headers, prerelease);
    // The channel ETag is committed only after the selected manifest is valid.
    set_channel_etag(&mut cache, prerelease, old_etag);
    if let Some(seconds) = headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok())
    {
        cache.rate_limited_until_unix = cache
            .rate_limited_until_unix
            .max(now.saturating_add(seconds.min(86_400)));
    }
    if status == reqwest::StatusCode::NOT_MODIFIED {
        return Ok(UpdateCheck {
            desktop_release: None,
            manifest: cached_manifest,
            cache,
            not_modified: true,
        });
    }
    if !status.is_success() {
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS
            && cache.blocked_for(now_unix()).is_none()
        {
            cache.rate_limited_until_unix = now_unix().saturating_add(60);
        }
        cache.save(&cache_path);
        if let Some(remaining) = cache.blocked_for(now_unix()) {
            return Err(format!(
                "GitHub limite les vérifications pour encore {} min. Réessayez ensuite.",
                remaining.div_ceil(60)
            ));
        }
        if status == reqwest::StatusCode::NOT_FOUND {
            return Err("Le dépôt GitHub des versions est introuvable.".to_owned());
        }
        return Err(format!("GitHub a répondu {status}."));
    }
    let body = response
        .bytes()
        .await
        .map_err(|_| "Liste des versions GitHub illisible.".to_owned())?;
    if body.len() > MAX_GITHUB_RELEASES_BODY {
        return Err("Liste des versions GitHub trop volumineuse.".to_owned());
    }
    let releases: Vec<GitHubRelease> = serde_json::from_slice(&body)
        .map_err(|_| "Liste des versions GitHub illisible.".to_owned())?;
    let channel = if prerelease {
        UpdateChannel::Prerelease
    } else {
        UpdateChannel::Stable
    };
    let Some(release) = select_github_release(&releases, channel) else {
        set_channel_etag(&mut cache, prerelease, None);
        cache.save(&cache_path);
        return Ok(UpdateCheck {
            desktop_release: None,
            manifest: None,
            cache,
            not_modified: false,
        });
    };
    let Some(asset) = release
        .assets
        .iter()
        .find(|asset| asset.name == MANIFEST_ASSET)
    else {
        set_channel_etag(&mut cache, prerelease, None);
        cache.save(&cache_path);
        return Ok(UpdateCheck {
            desktop_release: None,
            manifest: None,
            cache,
            not_modified: false,
        });
    };
    let manifest_response = client
        .get(&asset.browser_download_url)
        .send()
        .await
        .map_err(|_| {
            "Téléchargement du manifeste impossible : GitHub est injoignable.".to_owned()
        })?;
    // A freshly published release can be visible before every asset has
    // propagated. Treat that publish window as "no update yet".
    if manifest_response.status() == reqwest::StatusCode::NOT_FOUND {
        set_channel_etag(&mut cache, prerelease, None);
        cache.save(&cache_path);
        return Ok(UpdateCheck {
            desktop_release: None,
            manifest: None,
            cache,
            not_modified: false,
        });
    }
    if !manifest_response.status().is_success() {
        return Err(format!(
            "GitHub a répondu {} pour le manifeste de mise à jour.",
            manifest_response.status()
        ));
    }
    let manifest_body = manifest_response
        .bytes()
        .await
        .map_err(|_| "Manifeste de mise à jour illisible.".to_owned())?;
    if manifest_body.len() > MAX_DESKTOP_MANIFEST {
        return Err("Manifeste de mise à jour trop volumineux.".to_owned());
    }
    let manifest: UpdateManifest = serde_json::from_slice(&manifest_body)
        .map_err(|_| "Manifeste de mise à jour illisible.".to_owned())?;
    let Some(manifest_version) = parse_release_version(&manifest.version) else {
        return Err("Le manifeste de mise à jour contient une version invalide.".to_owned());
    };
    let Some(tag_version) = release.version() else {
        return Err("Le tag GitHub sélectionné contient une version invalide.".to_owned());
    };
    if manifest_version.cmp_precedence(&tag_version) != std::cmp::Ordering::Equal {
        return Err(
            "Le manifeste de mise à jour ne correspond pas à la version du tag GitHub sélectionné."
                .to_owned(),
        );
    }
    cache.last_checked_unix = now_unix();
    cache.last_version = Some(manifest.version.clone());
    set_channel_manifest(&mut cache, prerelease, Some(manifest.clone()));
    set_channel_etag(&mut cache, prerelease, response_etag);
    cache.save(&cache_path);
    Ok(UpdateCheck {
        desktop_release: None,
        manifest: Some(manifest),
        cache,
        not_modified: false,
    })
}

/// Whether a fastframe error describes a release whose assets are not
/// downloadable yet. fastframe reports a missing/duplicated asset as
/// "The release has no unique {name} download"; a not-yet-propagated file
/// comes back as an HTTP 404 from the release asset host. Both happen in the
/// publish window between release creation and the asset upload step.
#[must_use]
pub fn is_release_not_ready(error: &str) -> bool {
    let lower = error.to_lowercase();
    lower.contains("404") || lower.contains("no unique")
}

/// fastframe 0.20.0 only permits installing a prerelease when the running
/// build is itself a prerelease. Discovery may still report the candidate:
/// a stable build has to install it manually from GitHub Releases.
#[must_use]
pub fn fastframe_requires_manual_install(current: &str, candidate: &str) -> bool {
    match (
        parse_release_version(current),
        parse_release_version(candidate),
    ) {
        (Some(current), Some(candidate)) => current.pre.is_empty() && !candidate.pre.is_empty(),
        _ => false,
    }
}

/// Hide MSI assets only from the updater's release metadata when the
/// running installation has an Inno uninstaller. fastframe otherwise prefers
/// MSI even for Inno installs, creating a second Windows registration.
/// Asset downloads and checksum/signature validation are unchanged.
struct InstallerAwareTransport {
    inner: ReqwestTransport,
    inno: bool,
}

fn without_msi_metadata(bytes: &[u8]) -> anyhow::Result<Vec<u8>> {
    let mut release: serde_json::Value = serde_json::from_slice(bytes)?;
    let assets = release
        .get_mut("assets")
        .and_then(serde_json::Value::as_array_mut)
        .ok_or_else(|| anyhow::anyhow!("Métadonnées de mise à jour invalides"))?;
    assets.retain(|asset| {
        !asset
            .get("name")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|name| name.ends_with(".msi"))
    });
    Ok(serde_json::to_vec(&release)?)
}

impl fastframe_update::Transport for InstallerAwareTransport {
    fn get(
        &self,
        request: &fastframe_update::Request<'_>,
    ) -> anyhow::Result<fastframe_update::Response> {
        let response = fastframe_update::Transport::get(&self.inner, request)?;
        let metadata_prefix = format!("https://api.github.com/repos/{REPOSITORY}/releases/tags/");
        if self.inno && response.status == 200 && request.url.starts_with(&metadata_prefix) {
            const MAX_METADATA: u64 = 4 * 1024 * 1024;
            let mut body = Vec::new();
            response
                .body
                .take(MAX_METADATA + 1)
                .read_to_end(&mut body)?;
            anyhow::ensure!(
                body.len() as u64 <= MAX_METADATA,
                "Métadonnées de mise à jour trop volumineuses"
            );
            return Ok(fastframe_update::Response::ok(std::io::Cursor::new(
                without_msi_metadata(&body)?,
            )));
        }
        Ok(response)
    }
}

fn is_inno_install(executable: &std::path::Path) -> bool {
    executable
        .parent()
        .is_some_and(|dir| dir.join("unins000.exe").is_file())
}

/// Builds the blocking fastframe updater on the system-proxy-aware client.
///
/// # Errors
/// When the transport cannot be built.
pub fn build_updater() -> anyhow::Result<Updater> {
    let builder = reqwest::blocking::Client::builder();
    let inno = cfg!(target_os = "windows")
        && std::env::current_exe()
            .ok()
            .is_some_and(|path| is_inno_install(&path));
    Ok(Updater::new(
        CONFIG,
        InstallerAwareTransport {
            inner: ReqwestTransport::new(builder)?,
            inno,
        },
    ))
}

/// Blocking check for a newer release, run inside `spawn_blocking`.
///
/// # Errors
/// Propagated updater errors.
pub fn blocking_check() -> anyhow::Result<Option<fastframe_update::Release>> {
    build_updater()?.check()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_maps_cpu_and_rejects_unsupported() {
        assert_eq!(desktop_target("linux", "aarch64"), Some(("linux", "arm64")));
        assert_eq!(
            desktop_target("macos", "aarch64"),
            Some(("macos", "universal"))
        );
        assert_eq!(
            desktop_target("windows", "x86_64"),
            Some(("windows", "universal"))
        );
        assert_eq!(desktop_target("linux", "riscv64"), None);
    }

    fn mock_http(status: &str, body: &str) -> (String, std::thread::JoinHandle<String>) {
        mock_http_with_headers(status, "", body)
    }

    fn mock_http_with_headers(
        status: &str,
        extra_headers: &str,
        body: &str,
    ) -> (String, std::thread::JoinHandle<String>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let status = status.to_owned();
        let body = body.to_owned();
        let extra_headers = extra_headers.to_owned();
        let job = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut bytes = [0; 4096];
            let len = socket.read(&mut bytes).unwrap();
            let response = format!(
                "HTTP/1.1 {status}\r\n{extra_headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(response.as_bytes()).unwrap();
            String::from_utf8_lossy(&bytes[..len]).into_owned()
        });
        (format!("http://{address}/manifest"), job)
    }

    #[tokio::test]
    async fn desktop_requests_handle_empty_failure_and_invalid_without_etags() {
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let (url, job) = mock_http("200 OK", r#"{"hasRelease":false}"#);
        assert!(
            desktop_source(
                &client,
                &url,
                Some(&[("arch", "arm64")]),
                false,
                "linux",
                "arm64",
                false
            )
            .await
            .unwrap()
            .is_none()
        );
        let request = job.join().unwrap().to_lowercase();
        assert!(request.contains("arch=arm64"));
        assert!(!request.contains("if-none-match"));
        assert!(!request.contains("authorization:"));
        let (url, job) = mock_http("503 Service Unavailable", "");
        assert!(matches!(
            desktop_source(&client, &url, None, false, "linux", "arm64", false).await,
            Err(DesktopFetchError::Unavailable)
        ));
        job.join().unwrap();
        let (url, job) = mock_http("200 OK", "not json");
        assert!(matches!(
            desktop_source(&client, &url, None, false, "linux", "arm64", true).await,
            Err(DesktopFetchError::Invalid(_))
        ));
        job.join().unwrap();
    }

    #[tokio::test]
    async fn worker_falls_back_to_cdn_without_forwarding_headers() {
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        for status in ["204 No Content", "404 Not Found", "503 Service Unavailable"] {
            let (worker, first) = mock_http(status, "");
            let (cdn, second) = mock_http("200 OK", r#"{"hasRelease":false}"#);
            let (release, unavailable) = discover_desktop(
                &client,
                &worker,
                &cdn,
                &[("arch", "arm64")],
                false,
                "linux",
                "arm64",
            )
            .await
            .unwrap();
            assert!(release.is_none());
            assert!(!unavailable);
            first.join().unwrap();
            let request = second.join().unwrap().to_lowercase();
            assert!(!request.contains("if-none-match"));
            assert!(!request.contains("authorization:"));
        }
        let (worker, job) = mock_http("200 OK", "not json");
        assert!(
            discover_desktop(
                &client,
                &worker,
                "http://127.0.0.1:1",
                &[],
                false,
                "linux",
                "arm64"
            )
            .await
            .is_err()
        );
        job.join().unwrap();
    }

    #[tokio::test]
    async fn github_discovery_reports_offline_http_and_rate_limit_without_panicking() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let dir =
            std::env::temp_dir().join(format!("atlas-update-test-{}-{unique}", std::process::id()));
        std::fs::create_dir_all(&dir)
            .unwrap_or_else(|error| panic!("create {}: {error:?}", dir.display()));
        let cache_path = dir.join("update-state.json");
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(std::time::Duration::from_secs(2))
            .build()
            .unwrap();

        // Reserve then drop a local port so the connection is refused.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let error = fetch_github_manifest_at(
            &client,
            &format!("http://{address}/releases"),
            false,
            UpdateCache::default(),
            cache_path.clone(),
        )
        .await
        .unwrap_err();
        assert!(error.contains("hors ligne"), "{error}");

        let (url, job) = mock_http_with_headers("503 Service Unavailable", "", "");
        let error = fetch_github_manifest_at(
            &client,
            &url,
            false,
            UpdateCache::default(),
            cache_path.clone(),
        )
        .await
        .unwrap_err();
        assert!(error.contains("503"), "{error}");
        job.join().unwrap();

        let (url, job) = mock_http_with_headers("200 OK", "", "not a release list");
        let error = fetch_github_manifest_at(
            &client,
            &url,
            false,
            UpdateCache::default(),
            cache_path.clone(),
        )
        .await
        .unwrap_err();
        assert!(error.contains("illisible"), "{error}");
        job.join().unwrap();

        let reset = now_unix() + 3_600;
        let headers = format!("X-RateLimit-Remaining: 0\r\nX-RateLimit-Reset: {reset}\r\n");
        let (url, job) = mock_http_with_headers("403 Forbidden", &headers, "");
        let error = fetch_github_manifest_at(
            &client,
            &url,
            true,
            UpdateCache::default(),
            cache_path.clone(),
        )
        .await
        .unwrap_err();
        assert!(error.contains("limite"), "{error}");
        job.join().unwrap();
        let cache = UpdateCache::load(&cache_path);
        assert_eq!(cache.rate_limited_until_unix, reset);
        // A persisted future reset prevents another network attempt.
        let error = fetch_github_manifest_at(
            &client,
            "http://127.0.0.1:1/unused",
            true,
            cache,
            cache_path,
        )
        .await
        .unwrap_err();
        assert!(error.contains("limite"), "{error}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stable_build_cannot_install_a_prerelease_through_fastframe() {
        assert!(fastframe_requires_manual_install("0.3.2", "0.4.0-rc.1"));
        assert!(!fastframe_requires_manual_install("0.3.2", "0.4.0"));
        assert!(!fastframe_requires_manual_install(
            "0.4.0-rc.1",
            "0.5.0-rc.1"
        ));
        assert!(!fastframe_requires_manual_install("0.4.0-rc.1", "0.5.0"));
        assert!(!fastframe_requires_manual_install("0.3.2", "not-a-version"));
    }

    #[test]
    fn inno_updates_keep_setup_and_checksums_not_msi() {
        let raw = br#"{"assets":[{"name":"atlas.msi"},{"name":"atlas-setup.exe"},{"name":"checksums.txt"}]}"#;
        let filtered: serde_json::Value =
            serde_json::from_slice(&without_msi_metadata(raw).unwrap()).unwrap();
        let names: Vec<_> = filtered["assets"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|asset| asset["name"].as_str())
            .collect();
        assert_eq!(names, ["atlas-setup.exe", "checksums.txt"]);
        assert!(without_msi_metadata(b"{}").is_err());
    }

    #[test]
    fn etag_and_rate_limit_are_remembered() {
        let mut cache = UpdateCache::default();
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert("etag", "\"release-42\"".parse().unwrap());
        headers.insert("x-ratelimit-remaining", "0".parse().unwrap());
        headers.insert("x-ratelimit-reset", "2000000000".parse().unwrap());
        remember_headers(&mut cache, &headers, false);
        assert_eq!(cache.etag.as_deref(), Some("\"release-42\""));
        // Still blocked one hour before the reset, free afterwards.
        assert_eq!(cache.blocked_for(1_999_996_400), Some(3_600));
        assert_eq!(cache.blocked_for(2_000_000_000), None);
        // An ordinary answer without headers never invents a quota window.
        let mut plain = UpdateCache::default();
        remember_headers(&mut plain, &reqwest::header::HeaderMap::new(), false);
        assert_eq!(plain.etag, None);
        assert_eq!(plain.etag_prerelease, None);
        assert_eq!(plain.rate_limited_until_unix, 0);
    }

    #[test]
    fn config_is_valid() {
        CONFIG.validate().unwrap();
        assert_eq!(CONFIG.current_version, env!("CARGO_PKG_VERSION"));
        assert_eq!(CONFIG.slug, SLUG);
    }
}
