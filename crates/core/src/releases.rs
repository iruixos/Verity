//! GitHub wire types and side-effect-free selection. Raw release notes are
//! data only. The desktop always displays them as plain text.
use crate::{
    catalog::{App, Build},
    trust::{self, Manifest, Proof, Target},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asset {
    pub id: u64,
    pub name: String,
    pub size: u64,
    pub browser_download_url: String,
    pub state: String,
    pub digest: Option<String>,
    pub content_type: Option<String>,
}
impl Asset {
    pub fn validate(&self, app: App, tag: &str, limit: u64) -> Result<()> {
        ensure!(
            self.id > 0 && self.state == "uploaded" && self.size > 0 && self.size <= limit,
            "Asset missing, incomplete or too large"
        );
        ensure!(
            !self.name.is_empty()
                && self.name.len() <= 250
                && self
                    .name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
                && !self.name.starts_with('.'),
            "Unsafe asset filename"
        );
        let expected = format!("{}/releases/download/{tag}/{}", app.repo(), self.name);
        ensure!(
            self.browser_download_url == expected,
            "Unexpected asset source"
        );
        if let Some(mime) = &self.content_type {
            ensure!(
                !mime.to_ascii_lowercase().contains("html"),
                "Unexpected asset type"
            );
        }
        let digest = self.hash()?;
        ensure!(
            app != App::Verity || digest.is_some(),
            "Missing GitHub SHA-256 for Verity"
        );
        Ok(())
    }
    pub fn hash(&self) -> Result<Option<&str>> {
        self.digest
            .as_deref()
            .map(|value| {
                value
                    .strip_prefix("sha256:")
                    .filter(|v| trust::valid_hash(v))
                    .context("Unsupported or malformed GitHub digest")
            })
            .transpose()
    }
    pub fn check(&self, len: u64, actual: &str) -> Result<()> {
        ensure!(len == self.size, "Downloaded size mismatch");
        ensure!(
            self.hash()?.is_none_or(|h| actual == h),
            "GitHub SHA-256 mismatch"
        );
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub id: u64,
    pub tag_name: String,
    pub name: Option<String>,
    pub draft: bool,
    pub prerelease: bool,
    pub html_url: String,
    pub body: Option<String>,
    pub published_at: Option<String>,
    pub assets: Vec<Asset>,
}
impl Release {
    pub fn validate(&self, app: App, previews: bool) -> Result<Build> {
        ensure!(
            !self.draft && (previews || !self.prerelease),
            "Not a published release on this channel"
        );
        let build = app
            .parse_tag(&self.tag_name)
            .context("Unsupported release tag")?;
        ensure!(
            build.preview() == self.prerelease,
            "Release tag and channel disagree"
        );
        ensure!(
            self.id > 0
                && self.html_url == format!("{}/releases/tag/{}", app.repo(), self.tag_name),
            "Unexpected GitHub release source"
        );
        let date = self
            .published_at
            .as_deref()
            .context("Unpublished release")?;
        OffsetDateTime::parse(date, &Rfc3339).context("Invalid publication date")?;
        ensure!(
            self.body.as_ref().is_none_or(|b| b.len() <= 256 * 1024)
                && self.name.as_ref().is_none_or(|s| s.len() <= 1024),
            "Release text too large"
        );
        ensure!(self.assets.len() <= 256, "Too many release assets");
        let mut ids = HashSet::new();
        for a in &self.assets {
            ensure!(
                a.id != 0
                    && ids.insert(a.id)
                    && !a.name.is_empty()
                    && a.name.len() <= 255
                    && a.browser_download_url.len() <= 2048,
                "Malformed or duplicate release asset"
            );
        }
        Ok(build)
    }
    pub fn asset(&self, name: &str) -> Result<&Asset> {
        let mut it = self.assets.iter().filter(|a| a.name == name);
        let a = it.next().context("Required release asset is missing")?;
        ensure!(it.next().is_none(), "Ambiguous release assets");
        Ok(a)
    }
    pub fn companion(&self, app: App, name: &str, limit: u64) -> Result<&Asset> {
        let asset = self.asset(name)?;
        asset.validate(app, &self.tag_name, limit)?;
        Ok(asset)
    }
    pub fn image_asset(&self, app: App, t: &Target) -> Result<&Asset> {
        let asset = self.companion(app, &t.name, trust::MAX_IMAGE)?;
        ensure!(
            asset.size == t.size && asset.hash()?.is_none_or(|h| h == t.sha256),
            "GitHub and signed release disagree"
        );
        Ok(asset)
    }
    /// These releases introduced a publisher-signed inventory in addition to
    /// their independent signed updater proof. Historical releases did not.
    pub fn signed_list(&self, app: App) -> Result<Option<&Asset>> {
        let name = if app == App::LinkWatch {
            "UPLOAD-SHA256SUMS"
        } else {
            "SHA256SUMS"
        };
        let first = match app {
            App::LinkWatch => "release-1.1.2",
            App::DiskLens => "release-1.1.1",
            App::Vocum => "beta-1.3.0-16",
            App::Verity => "release-0.1.0",
        };
        // Future builds must retain the signed inventory too. A missing
        // signature must not silently lower the policy to the legacy one.
        let required = app == App::Verity
            || !app
                .parse_tag(&self.tag_name)?
                .compare(&app.parse_tag(first)?)
                .is_lt();
        let signature = format!("{name}.sig");
        if required || self.assets.iter().any(|a| a.name == signature) {
            self.companion(app, &signature, 64)?;
            return self.companion(app, name, 128 * 1024).map(Some);
        }
        Ok(None)
    }
    /// Only the audited lists cover images. Legacy LinkWatch SHA256SUMS
    /// covers a source ZIP. Its image checksums are separate files. The
    /// unversioned list in Vocum 1.2.3 covers only its two Arch packages.
    pub fn checksums(&self, app: App, version: &str, t: &Target) -> Result<Vec<&Asset>> {
        let mut names = vec![format!("{}.sha256", t.name)];
        if app == App::Vocum {
            names.push(format!("Vocum-{version}-SHA256SUMS.txt"));
        }
        if let Some(list) = self.signed_list(app)? {
            names.push(list.name.clone());
        } else if app != App::LinkWatch && !(app == App::Vocum && self.tag_name == "release-1.2.3")
        {
            names.push("SHA256SUMS".to_owned());
        }
        names
            .iter()
            .filter(|n| app == App::Verity || self.assets.iter().any(|a| a.name == **n))
            .map(|n| self.companion(app, n, 128 * 1024))
            .collect()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Snapshot {
    pub release: Release,
    pub proof: Option<Proof>,
    pub blocked: Option<String>,
}
impl Snapshot {
    pub(crate) fn for_selection(&self, app: App, previews: bool, at: u64) -> Result<Manifest> {
        if crate::legacy::known(app, &self.release.tag_name) {
            ensure!(
                self.proof.is_none() && self.blocked.is_none(),
                "Unexpected historical proof"
            );
            return crate::legacy::authorize(app, &self.release, at);
        }
        self.manifest(app, previews, at)
    }
    pub fn manifest(&self, app: App, previews: bool, now: u64) -> Result<Manifest> {
        self.release.validate(app, previews)?;
        if let Some(reason) = &self.blocked {
            bail!("{reason}");
        }
        let proof = self
            .proof
            .as_ref()
            .context("Integrity not verified. Signed metadata unavailable.")?;
        let signed = self.release.companion(app, trust::MANIFEST, 65536)?;
        let signature = self.release.companion(app, trust::SIGNATURE, 64)?;
        signed.check(proof.raw.len() as u64, &trust::sha256(proof.raw.as_bytes()))?;
        let raw_sig = proof.signature_bytes()?;
        signature.check(raw_sig.len() as u64, &trust::sha256(&raw_sig))?;
        proof.authorize(app, &self.release.tag_name, now)
    }
}

pub fn select(app: App, releases: Vec<Release>) -> Result<Release> {
    let mut best: Option<(Build, Release)> = None;
    let mut unknown = false;
    for r in releases {
        if r.draft {
            continue;
        }
        let Ok(build) = r.validate(app, true) else {
            unknown = true;
            continue;
        };
        if let Some((prev, selected)) = &best {
            match build.compare(prev) {
                std::cmp::Ordering::Less => continue,
                std::cmp::Ordering::Equal => {
                    ensure!(
                        selected.id == r.id && *selected == r,
                        "Ambiguous published version"
                    );
                    continue;
                }
                std::cmp::Ordering::Greater => {}
            }
        }
        best = Some((build, r));
    }
    if unknown {
        bail!(
            "Incomplete release check. Unsupported tag, channel mismatch or invalid publication."
        );
    }
    best.map(|v| v.1).context("No published releases")
}

#[cfg(test)]
pub(crate) mod fixture {
    use super::*;
    pub fn release(app: App, tag: &str) -> Release {
        Release {
            id: 42,
            tag_name: tag.to_string(),
            name: None,
            draft: false,
            prerelease: app.parse_tag(tag).is_ok_and(|b| b.preview()),
            html_url: format!("{}/releases/tag/{tag}", app.repo()),
            body: Some("<img src='file:///etc/passwd'>$(touch bad)".into()),
            published_at: Some("2026-12-24T01:23:45Z".into()),
            assets: vec![],
        }
    }
    pub fn snapshot(app: App, tag: &str) -> Snapshot {
        let proof = serde_json::from_str::<Vec<Proof>>(app.manifests())
            .unwrap()
            .into_iter()
            .find(|p| p.authenticate(app).unwrap().tag == tag)
            .unwrap();
        let m = proof.authenticate(app).unwrap();
        let mut r = release(app, tag);
        let mut append = |name: &str, size: u64, hash: String| {
            r.assets.push(Asset {
                id: r.assets.len() as u64 + 1,
                name: name.to_owned(),
                size,
                digest: Some(format!("sha256:{hash}")),
                state: "uploaded".into(),
                content_type: None,
                browser_download_url: format!("{}/releases/download/{tag}/{name}", app.repo()),
            })
        };
        append(
            trust::MANIFEST,
            proof.raw.len() as u64,
            trust::sha256(proof.raw.as_bytes()),
        );
        append(
            trust::SIGNATURE,
            64,
            trust::sha256(&proof.signature_bytes().unwrap()),
        );
        for t in m.targets {
            append(&t.name, t.size, t.sha256);
        }
        Snapshot {
            release: r,
            proof: Some(proof),
            blocked: None,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::{fixture::*, *};
    #[test]
    fn channel_policy() {
        let a = App::LinkWatch;
        let mut draft = release(a, "release-9.9.9");
        draft.draft = true;
        let beta = release(a, "beta-1.2.0-10");
        assert!(beta.validate(a, false).is_err());
        assert!(draft.validate(a, false).is_err());
        let list = vec![
            release(a, "beta-1.2.0-2"),
            draft,
            release(a, "release-1.1.0"),
            beta.clone(),
        ];
        assert_eq!(select(a, list).unwrap(), beta);
        let mut wrong = beta;
        wrong.prerelease = false;
        assert!(select(a, vec![wrong]).is_err());
        assert!(select(a, vec![release(a, "nightly"), release(a, "release-1.0.0")]).is_err());
    }
    #[test]
    fn require_the_signed_inventory_from_its_first_release_onward() {
        for (app, prior, first, newer) in [
            (
                App::LinkWatch,
                "release-1.1.1",
                "release-1.1.2",
                "release-1.1.2-r2",
            ),
            (
                App::DiskLens,
                "release-1.1.0",
                "release-1.1.1",
                "release-2.0.0",
            ),
            (
                App::Vocum,
                "beta-1.3.0-15",
                "beta-1.3.0-16",
                "release-1.3.0",
            ),
        ] {
            assert_eq!(release(app, prior).signed_list(app).unwrap(), None);
            for tag in [first, newer] {
                assert!(release(app, tag).signed_list(app).is_err());
            }
        }
    }
    #[test]
    fn strict_assets() {
        let a = App::DiskLens;
        let mut s = snapshot(a, "release-1.1.0");
        let m = s.manifest(a, false, 0).unwrap();
        let t = &m.targets[0];
        assert_eq!(t.revision, 2);
        s.release.image_asset(a, t).unwrap();
        let r = &mut s.release;
        r.assets.push(r.assets[2].clone());
        assert!(r.image_asset(a, t).is_err());
        r.assets.pop();
        r.assets[2].browser_download_url = "https://github.com.evil.com/fake".into();
        assert!(r.image_asset(a, t).is_err());
        r.assets[2].name = "DiskLens-source.zip".into();
        assert!(r.image_asset(a, t).is_err());
        s.proof = None;
        assert!(s.manifest(a, false, 0).is_err());
    }
}
