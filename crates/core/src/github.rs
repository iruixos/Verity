//! Blocking HTTPS runs on the controller worker. Transport is injectable for
//! deterministic, network-free tests. No API token or cross-host credentials.
use crate::{
    catalog::App,
    now,
    releases::{self, Asset, Release, Snapshot},
    trust::{self, Proof},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io::Read, time::Duration};
use ureq::http::{HeaderMap, Uri};

const PAGE_LIMIT: u64 = 3 * 1024 * 1024;
const PAGES: usize = 3;
const USER_AGENT: &str = concat!(
    "Verity/",
    env!("CARGO_PKG_VERSION"),
    " (Linux; iruixos release monitor)"
);
const VERSION: &str = "2026-03-10";

pub struct Response {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Box<dyn Read>,
}
impl Response {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)?.to_str().ok()
    }
    fn number(&self, name: &str) -> Option<u64> {
        self.header(name)?.parse().ok()
    }
    fn bytes(self, limit: u64) -> Result<Vec<u8>> {
        let mut result = Vec::new();
        self.body
            .take(limit + 1)
            .read_to_end(&mut result)
            .context("Incomplete network response")?;
        ensure!(result.len() as u64 <= limit, "Network response too large");
        Ok(result)
    }
}
pub trait Transport {
    fn request(
        &mut self,
        url: &str,
        api: bool,
        etag: Option<&str>,
        large: bool,
    ) -> Result<Response>;
}
pub struct Https(ureq::Agent);
impl Default for Https {
    fn default() -> Self {
        let config = ureq::Agent::config_builder()
            .user_agent(USER_AGENT)
            .https_only(true)
            .http_status_as_error(false)
            .max_redirects(0)
            .proxy(None)
            .accept_encoding("identity")
            .timeout_connect(Some(Duration::from_secs(6)))
            .timeout_resolve(Some(Duration::from_secs(5)))
            .timeout_per_read(Some(Duration::from_secs(10)))
            .timeout_recv_response(Some(Duration::from_secs(12)))
            .build();
        Self(ureq::Agent::new_with_config(config))
    }
}
impl Transport for Https {
    fn request(
        &mut self,
        url: &str,
        api: bool,
        etag: Option<&str>,
        large: bool,
    ) -> Result<Response> {
        let mut req = self.0.get(url);
        if api {
            req = req
                .header("Accept", "application/vnd.github+json")
                .header("X-GitHub-Api-Version", VERSION);
            if let Some(tag) = etag.filter(|s| {
                s.len() < 256 && s.is_ascii() && !s.bytes().any(|b| b.is_ascii_control())
            }) {
                req = req.header("If-None-Match", tag);
            }
        }
        let response = req
            .config()
            .timeout_global(Some(Duration::from_secs(if large { 600 } else { 18 })))
            .build()
            .call()
            .map_err(|e| match e {
                ureq::Error::Timeout(_) => anyhow::anyhow!("GitHub request timed out"),
                ureq::Error::HostNotFound | ureq::Error::ConnectionFailed | ureq::Error::Io(_) => {
                    anyhow::anyhow!("Offline or GitHub unreachable")
                }
                _ => anyhow::anyhow!("Secure connection to GitHub failed"),
            })?;
        let (parts, body) = response.into_parts();
        Ok(Response {
            status: parts.status.as_u16(),
            headers: parts.headers,
            body: Box::new(body.into_reader()),
        })
    }
}

/// The initial path is exact. All following hops must be genuine HTTPS asset
/// CDN URLs. Never expose signed query strings to logs, history or state.
pub fn allowed_redirect(url: &str) -> bool {
    if url.len() > 8192 || url.contains(['#', '\\']) || !url.starts_with("https://") {
        return false;
    }
    let Ok(uri) = url.parse::<Uri>() else {
        return false;
    };
    uri.scheme_str() == Some("https")
        && matches!(
            uri.authority().map(|a| a.as_str()),
            Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com")
        )
        && uri.path().starts_with('/')
        && uri.path().len() > 1
}
pub fn download(
    client: &mut impl Transport,
    app: App,
    tag: &str,
    asset: &Asset,
    limit: u64,
) -> Result<Box<dyn Read>> {
    app.parse_tag(tag)?;
    asset.validate(app, tag, limit)?;
    let mut url = asset.browser_download_url.clone();
    for _ in 0..=3 {
        let r = client.request(&url, false, None, limit > 1024 * 1024)?;
        match r.status {
            301 | 302 | 303 | 307 | 308 => {
                let next = r.header("location").context("Missing asset redirect")?;
                ensure!(allowed_redirect(next), "Rejected unsafe asset redirect");
                url = next.to_owned();
            }
            200 => {
                ensure!(
                    r.number("content-length").is_none_or(|s| s == asset.size),
                    "Wrong asset content length"
                );
                ensure!(
                    r.header("content-encoding").is_none_or(|e| e == "identity")
                        && !r
                            .header("content-type")
                            .is_some_and(|t| t.to_ascii_lowercase().contains("html")),
                    "Unexpected download content"
                );
                return Ok(r.body);
            }
            code => bail!("GitHub asset unavailable (HTTP {code})"),
        }
    }
    bail!("Too many asset redirects")
}
pub fn small_asset(
    client: &mut impl Transport,
    app: App,
    release: &Release,
    asset: &Asset,
    limit: u64,
) -> Result<Vec<u8>> {
    let stream = download(client, app, &release.tag_name, asset, limit)?;
    let mut data = Vec::new();
    stream
        .take(asset.size + 1)
        .read_to_end(&mut data)
        .context("Incomplete asset")?;
    asset.check(data.len() as u64, &trust::sha256(&data))?;
    Ok(data)
}

#[derive(Default, Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    pub snapshot: Option<Snapshot>,
    pub checked: u64,
    pub previews: bool,
    pub error: Option<String>,
}
impl Record {
    /// A successful lookup of an empty release list is distinct from a
    /// repository, signature, or connection failure. Never hide cached errors.
    pub fn unpublished(&self) -> bool {
        self.snapshot.is_none()
            && matches!(
                self.error.as_deref(),
                Some("No published stable release" | "No published releases")
            )
    }
    pub fn expires_at(&self, interval: u32) -> u64 {
        self.checked
            .saturating_add(u64::from(interval.max(60)) * 60 + 91)
    }
    pub fn fresh(&self, previews: bool, at: u64, interval: u32) -> bool {
        self.previews == previews
            && self.error.is_none()
            && self.checked > 0
            && self.checked <= at
            && at < self.expires_at(interval)
    }
}

#[derive(Default, Clone, Serialize, Deserialize)]
struct Page {
    etag: Option<String>,
    data: String,
    next: bool,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Cache {
    pages: BTreeMap<String, Page>,
    pub records: BTreeMap<App, Record>,
    pub retry_at: u64,
    pub last_attempt: u64,
}
impl Cache {
    pub fn clear(&mut self) {
        self.pages.clear();
        self.records.clear();
    }
}
pub struct Github<T> {
    pub client: T,
    pub cache: Cache,
}
impl<T: Transport> Github<T> {
    fn page(&mut self, url: &str, force: bool) -> Result<Option<Page>> {
        let at = now();
        ensure!(
            at >= self.cache.retry_at,
            "GitHub rate limited. Retry after the reset."
        );
        let cached = self.cache.pages.get(url);
        let etag = cached.and_then(|p| p.etag.as_deref()).filter(|_| !force);
        let r = self.client.request(url, true, etag, false)?;
        let remain = r.number("x-ratelimit-remaining");
        let reset = r.number("x-ratelimit-reset").unwrap_or(0);
        let delay = r.number("retry-after");
        if remain == Some(0)
            || r.status == 429
            || (r.status == 403 && (delay.is_some() || remain.is_none()))
        {
            self.cache.retry_at = at
                .saturating_add(delay.unwrap_or(60))
                .max(if remain == Some(0) { reset } else { 0 });
            if r.status == 429 || r.status == 403 {
                bail!("GitHub rate limited. Retry after the reset.");
            }
        }
        match r.status {
            200 => {
                let next = r.header("link").is_some_and(|h| h.contains("rel=\"next\""));
                let etag = r
                    .header("etag")
                    .filter(|x| x.len() <= 255)
                    .map(str::to_owned);
                let data =
                    String::from_utf8(r.bytes(PAGE_LIMIT)?).context("Invalid GitHub encoding")?;
                Ok(Some(Page { etag, data, next }))
            }
            304 if etag.is_some() => {
                Ok(Some(cached.cloned().context("No cached response for 304")?))
            }
            404 => Ok(None),
            403 => bail!("GitHub denied access (HTTP 403)"),
            n => bail!("GitHub returned HTTP {n}"),
        }
    }

    fn lookup(&mut self, app: App, previews: bool, force: bool) -> Result<Release> {
        let base = format!("{}/releases", app.api());
        if !previews {
            let endpoint = format!("{base}/latest");
            let Some(page) = self.page(&endpoint, force)? else {
                let Some(list) = self.page(&format!("{base}?per_page=1"), true)? else {
                    bail!("Repository unavailable (HTTP 404)")
                };
                let _: Vec<Release> =
                    serde_json::from_str(&list.data).context("Invalid GitHub release list")?;
                bail!("No published stable release");
            };
            let release: Release =
                serde_json::from_str(&page.data).context("Malformed GitHub release")?;
            release.validate(app, false)?;
            self.cache.pages.insert(endpoint, page);
            return Ok(release);
        }
        let mut candidates = Vec::new();
        let mut pending = BTreeMap::new();
        for n in 1..=PAGES {
            let endpoint = format!("{base}?per_page=100&page={n}");
            let page = self
                .page(&endpoint, force)?
                .context("Repository unavailable (HTTP 404)")?;
            let list: Vec<Release> =
                serde_json::from_str(&page.data).context("Malformed release list")?;
            ensure!(list.len() <= 100, "Unexpected release page size");
            candidates.extend(list);
            let next = page.next;
            pending.insert(endpoint, page);
            if !next {
                let release = releases::select(app, candidates)?;
                self.cache.pages.extend(pending);
                return Ok(release);
            }
        }
        bail!("Incomplete release search. More than 300 releases.")
    }
    fn proof(&mut self, app: App, r: &Release, at: u64) -> Result<Proof> {
        let raw = r.companion(app, trust::MANIFEST, 65536)?;
        let sig = r.companion(app, trust::SIGNATURE, 64)?;
        let bytes = small_asset(&mut self.client, app, r, raw, 65536)?;
        let signature = small_asset(&mut self.client, app, r, sig, 64)?;
        let proof = Proof {
            raw: String::from_utf8(bytes).context("Invalid manifest encoding")?,
            signature: trust::hex(&signature),
        };
        proof.authorize(app, &r.tag_name, at)?;
        Ok(proof)
    }

    /// Used only to identify this executable when a newer release was
    /// already published on first run. Old signatures can prove a digest
    /// even after expiry. They never authorize an installation.
    pub(crate) fn running_proof(&mut self) -> Result<Proof> {
        let app = App::Verity;
        let tag = format!("release-{}", crate::VERSION);
        let url = format!("{}/releases/tags/{tag}", app.api());
        let raw = self
            .page(&url, true)?
            .context("Running release is unavailable")?;
        let release: Release = serde_json::from_str(&raw.data)?;
        ensure!(
            release.tag_name == tag,
            "GitHub returned a different release"
        );
        release.validate(app, true)?;
        let proof = self.proof(app, &release, 0)?;
        let m = proof.authenticate(app)?;
        release.image_asset(app, &m.targets[0])?;
        Ok(proof)
    }

    /// Use only a tag from a previously authenticated catalog record.
    /// A manual lookup never replaces the cached head of either channel.
    pub fn by_tag(&mut self, app: App, tag: &str, previews: bool) -> Result<Snapshot> {
        let build = app.parse_tag(tag)?;
        ensure!(
            app != App::Verity && (!build.preview() || previews),
            "Release outside selected channel"
        );
        let url = format!("{}/releases/tags/{tag}", app.api());
        let raw = self
            .page(&url, true)?
            .context("This release is no longer published")?;
        let release: Release =
            serde_json::from_str(&raw.data).context("Malformed GitHub release")?;
        ensure!(release.tag_name == tag, "GitHub returned another release");
        release.validate(app, previews)?;
        let at = now();
        let proof = if crate::legacy::known(app, tag) {
            None
        } else {
            Some(self.proof(app, &release, at)?)
        };
        let snapshot = Snapshot {
            release,
            proof,
            blocked: None,
        };
        snapshot.for_selection(app, previews, at)?;
        Ok(snapshot)
    }

    /// A forced check is used just before each confirmed transaction.
    /// It bypasses all conditional responses, never the rate limit.
    pub fn refresh(&mut self, app: App, previews: bool, force: bool) -> Result<Snapshot> {
        self.refresh_at(app, previews, force, now())
    }
    fn refresh_at(&mut self, app: App, previews: bool, force: bool, at: u64) -> Result<Snapshot> {
        self.cache.last_attempt = at;
        let release = match self.lookup(app, previews, force) {
            Ok(r) => r,
            Err(e) => {
                let slot = self.cache.records.entry(app).or_default();
                if slot.previews != previews {
                    *slot = Record {
                        previews,
                        ..Default::default()
                    };
                }
                slot.error = Some(e.to_string());
                if slot.unpublished() {
                    slot.checked = at;
                }
                return Err(e);
            }
        };
        let existing = self
            .cache
            .records
            .get(&app)
            .and_then(|r| r.snapshot.as_ref())
            .filter(|s| !force && s.release == release && s.manifest(app, previews, at).is_ok());
        let mut snapshot = Snapshot {
            release,
            proof: existing.and_then(|s| s.proof.clone()),
            blocked: None,
        };
        if snapshot.proof.is_none() {
            match self.proof(app, &snapshot.release, at) {
                Ok(p) => snapshot.proof = Some(p),
                Err(e) => snapshot.blocked = Some(format!("Integrity not verified. {e}")),
            }
        }
        self.cache.records.insert(
            app,
            Record {
                snapshot: Some(snapshot.clone()),
                checked: at,
                previews,
                error: None,
            },
        );
        Ok(snapshot)
    }
}

#[cfg(test)]
pub(crate) mod mocks {
    use super::*;
    use std::{collections::VecDeque, io::Cursor};
    #[derive(Default)]
    pub struct Mock {
        pub replies: VecDeque<Response>,
        pub calls: Vec<(String, Option<String>)>,
    }
    impl Mock {
        pub fn push(
            &mut self,
            status: u16,
            headers: &[(&'static str, &str)],
            data: impl Into<Vec<u8>>,
        ) {
            let mut h = HeaderMap::new();
            for (k, v) in headers {
                h.insert(*k, v.parse().unwrap());
            }
            self.replies.push_back(Response {
                status,
                headers: h,
                body: Box::new(Cursor::new(data.into())),
            });
        }
    }
    impl Transport for Mock {
        fn request(
            &mut self,
            url: &str,
            _api: bool,
            etag: Option<&str>,
            _large: bool,
        ) -> Result<Response> {
            self.calls.push((url.to_owned(), etag.map(str::to_owned)));
            self.replies.pop_front().context("GitHub request timed out")
        }
    }
}
#[cfg(test)]
mod tests {
    use super::{mocks::Mock, *};
    use crate::releases::fixture::*;
    fn github() -> Github<Mock> {
        Github {
            client: Mock::default(),
            cache: Cache::default(),
        }
    }
    #[test]
    fn conditional_and_stale() {
        let mut g = github();
        let a = App::DiskLens;
        let s = snapshot(a, "release-1.1.0");
        let p = s.proof.clone().unwrap();
        g.client.push(
            200,
            &[("etag", "x")],
            serde_json::to_vec(&s.release).unwrap(),
        );
        g.client.push(200, &[], p.raw.as_bytes());
        g.client.push(200, &[], p.signature_bytes().unwrap());
        const AT: u64 = 1_798_568_000;
        let first = g.refresh_at(a, false, false, AT).unwrap();
        assert!(first.proof.is_some());
        g.client.push(304, &[], "");
        assert_eq!(first, g.refresh_at(a, false, false, AT + 300).unwrap());
        assert_eq!(g.cache.records[&a].checked, AT + 300);
        assert!(!g.cache.records[&a].fresh(false, AT + 300 + 3691, 60));
        assert_eq!(g.client.calls[3].1.as_deref(), Some("x"));
        g.client.push(200, &[], "not JSON");
        assert!(g.refresh(a, false, false).is_err());
        assert_eq!(g.cache.records[&a].snapshot, Some(first));
        assert!(!g.cache.records[&a].fresh(false, now(), 60));
        assert!(
            g.refresh(a, false, false)
                .unwrap_err()
                .to_string()
                .contains("timed out")
        );
    }
    #[test]
    fn api_backoff_and_missing_release() {
        for code in [403, 429] {
            let mut g = github();
            let a = App::Verity;
            g.client.push(code, &[("retry-after", "720")], "");
            assert!(g.refresh(a, false, false).is_err());
            assert!(g.cache.retry_at >= now() + 718);
            assert!(g.refresh(a, false, true).is_err());
            assert_eq!(g.client.calls.len(), 1);
        }
        for (code, msg) in [(404, "unavailable"), (200, "No published stable")] {
            let mut g = github();
            g.client.push(404, &[], "");
            g.client.push(code, &[], "[]");
            assert!(
                g.refresh(App::Verity, false, false)
                    .unwrap_err()
                    .to_string()
                    .contains(msg)
            );
        }
    }
    #[test]
    fn pagination_and_hosts() {
        let mut g = github();
        let a = App::Verity;
        g.client.push(
            200,
            &[("link", "<https://evil.invalid>; rel=\"next\"")],
            serde_json::to_vec(&[release(a, "release-1.0.0")]).unwrap(),
        );
        g.client.push(
            200,
            &[],
            serde_json::to_vec(&[release(a, "beta-1.1.0-2")]).unwrap(),
        );
        assert_eq!(
            g.refresh(a, true, false).unwrap().release.tag_name,
            "beta-1.1.0-2"
        );
        assert!(
            g.client
                .calls
                .iter()
                .all(|(url, _)| url.starts_with(&a.api()))
        );
        assert!(allowed_redirect(
            "https://release-assets.githubusercontent.com/foo?a=1"
        ));
        for u in [
            "http://objects.githubusercontent.com/x",
            "file:///tmp/x",
            "https://objects.githubusercontent.com.evil.com/a",
            "https://evil@objects.githubusercontent.com/x",
            "https://objects.githubusercontent.com:99/a",
            "https://github.com/untrusted",
            "//evil",
        ] {
            assert!(!allowed_redirect(u));
        }
    }
    #[test]
    fn malicious_download_redirect() {
        let mut m = Mock::default();
        let a = App::LinkWatch;
        let r = snapshot(a, "release-1.1.1").release;
        m.push(302, &[("location", "https://evil.invalid/grab")], "");
        assert!(download(&mut m, a, &r.tag_name, &r.assets[2], trust::MAX_IMAGE).is_err());
        assert_eq!(m.calls.len(), 1);
    }
}
