//! An offline attestation for specific, pre-updater images. Only the picker
//! can use it to authorize a download. Ordinary channel refreshes always
//! require the original upstream v1 signing pair.
use crate::{
    catalog::App,
    releases::Release,
    trust::{self, Manifest, Target},
};
use anyhow::{Context, Result, ensure};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::Deserialize;
use std::{collections::BTreeSet, sync::OnceLock};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    schema: u32,
    purpose: String,
    app: App,
    platform: String,
    issued_for: String,
    expires: u64,
    entries: Vec<Entry>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    release_id: u64,
    tag: String,
    version: String,
    asset_id: u64,
    target: Target,
    checksum: String,
    checksum_id: u64,
    checksum_sha256: String,
}

fn verify(app: App, raw: &[u8], signature: &[u8]) -> Result<List> {
    let key = VerifyingKey::from_bytes(app.public_key()?[12..].try_into()?)?;
    key.verify_strict(raw, &Signature::from_bytes(signature.try_into()?))
        .ok()
        .context("Invalid historical list signature")?;
    let list: List = serde_json::from_slice(raw)?;
    ensure!(
        list.schema == 1
            && list.purpose == "iruixos-verity-historical-appimage"
            && list.platform == "linux-appimage"
            && list.app == app
            && list.entries.len() == 3
            && matches!(
                (app, list.issued_for.as_str()),
                (App::LinkWatch, "release-1.1.2") | (App::Vocum, "beta-1.3.0-16")
            ),
        "Unexpected historical list"
    );
    let mut seen = BTreeSet::new();
    for entry in &list.entries {
        let t = &entry.target;
        let expected = match app {
            App::LinkWatch => format!("{}.sha256", t.name),
            App::Vocum => format!("Vocum-{}-SHA256SUMS.txt", entry.version),
            _ => anyhow::bail!("No historical catalog for this application"),
        };
        ensure!(
            matches!(
                (app, entry.version.as_str(), t.edition.as_str()),
                (App::LinkWatch, "1.0.0" | "1.0.2", "x86_64-system-qt")
                    | (App::LinkWatch, "1.0.2", "x86_64-v3")
                    | (App::Vocum, "1.2.0" | "1.2.1" | "1.2.2", "x86_64-v3")
            ) && entry.tag == format!("release-{}", entry.version)
                && t.name == format!("{}-{}-{}.AppImage", app.name(), entry.version, t.edition)
                && t.revision == 1
                && (1024..=trust::MAX_IMAGE).contains(&t.size)
                && trust::valid_hash(&t.sha256)
                && seen.insert(&t.name)
                && entry.release_id > 0
                && entry.asset_id > 0
                && entry.checksum_id > 0
                && expected == entry.checksum
                && trust::valid_hash(&entry.checksum_sha256),
            "Unknown historical target"
        );
    }
    Ok(list)
}

fn lists() -> &'static [List] {
    static DATA: OnceLock<Vec<List>> = OnceLock::new();
    DATA.get_or_init(|| {
        macro_rules! read {
            ($app:ident) => {
                verify(
                    App::$app,
                    include_bytes!(concat!(
                        "../../../resources/manifests/",
                        stringify!($app),
                        "/verity-compat-v1.json"
                    )),
                    include_bytes!(concat!(
                        "../../../resources/manifests/",
                        stringify!($app),
                        "/verity-compat-v1.json.sig"
                    )),
                )
            };
        }
        // Missing trust excludes that list without disabling modern updates.
        [read!(LinkWatch), read!(Vocum)]
            .into_iter()
            .flatten()
            .collect()
    })
}

pub(crate) fn known(app: App, tag: &str) -> bool {
    lists()
        .iter()
        .any(|l| l.app == app && l.entries.iter().any(|e| e.tag == tag))
}

/// The digest still identifies an installed file after the list expires.
/// This lets a user leave a historical build via a current signed release.
pub(crate) fn records() -> impl Iterator<Item = Manifest> {
    lists().iter().flat_map(|l| {
        l.entries.iter().map(move |e| {
            Manifest::historical(
                l.app,
                e.version.clone(),
                e.tag.clone(),
                l.expires,
                vec![e.target.clone()],
            )
        })
    })
}

pub(crate) fn authorize(app: App, release: &Release, now: u64) -> Result<Manifest> {
    release.validate(app, false)?;
    let list = lists()
        .iter()
        .find(|l| l.app == app)
        .context("No historical attestation")?;
    ensure!(
        now < list.expires,
        "Historical list has expired. Update Verity before choosing older versions."
    );
    ensure!(
        !release
            .assets
            .iter()
            .any(|a| matches!(a.name.as_str(), trust::MANIFEST | trust::SIGNATURE)),
        "Unexpected signing metadata for a historical release"
    );
    let mut entries = list
        .entries
        .iter()
        .filter(|e| e.tag == release.tag_name)
        .peekable();
    let version = entries
        .peek()
        .context("Version is outside the historical list")?
        .version
        .clone();
    let mut targets = vec![];
    for e in entries {
        let file = release.image_asset(app, &e.target)?;
        let sum = release.companion(app, &e.checksum, 128 * 1024)?;
        ensure!(
            release.id == e.release_id
                && file.id == e.asset_id
                && sum.id == e.checksum_id
                && file.hash()? == Some(e.target.sha256.as_str())
                && sum.hash()? == Some(e.checksum_sha256.as_str())
                && release.checksums(app, &version, &e.target)? == [sum],
            "Historical assets changed or no longer carry their original digests"
        );
        targets.push(e.target.clone());
    }
    Ok(Manifest::historical(
        app,
        version,
        release.tag_name.clone(),
        list.expires,
        targets,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::releases::{Asset, Snapshot};
    #[test]
    fn domain_and_integrity() {
        let raw = include_bytes!("../../../resources/manifests/Vocum/verity-compat-v1.json");
        let sig = include_bytes!("../../../resources/manifests/Vocum/verity-compat-v1.json.sig");
        assert!(verify(App::LinkWatch, raw, sig).is_err());
        assert!(verify(App::Vocum, &raw[1..], sig).is_err());
        assert_eq!(records().count(), 6);
        assert!(!known(App::DiskLens, "release-1.0.0"));
        assert!(!known(App::LinkWatch, "release-1.0.1"));
    }

    #[test]
    fn exact_assets_and_expiration() {
        let app = App::Vocum;
        let list = lists().iter().find(|l| l.app == app).unwrap();
        let e = &list.entries[0];
        let asset = |id, name: &str, size, hash: &str| Asset {
            id,
            name: name.into(),
            size,
            browser_download_url: format!("{}/releases/download/{}/{}", app.repo(), e.tag, name),
            state: "uploaded".into(),
            digest: Some(format!("sha256:{hash}")),
            content_type: None,
        };
        let mut r = Release {
            id: e.release_id,
            tag_name: e.tag.clone(),
            name: None,
            draft: false,
            prerelease: false,
            html_url: format!("{}/releases/tag/{}", app.repo(), e.tag),
            body: None,
            published_at: Some("2026-12-13T04:42:01Z".into()),
            assets: vec![
                asset(e.asset_id, &e.target.name, e.target.size, &e.target.sha256),
                asset(e.checksum_id, &e.checksum, 620, &e.checksum_sha256),
            ],
        };
        let s = Snapshot {
            release: r.clone(),
            proof: None,
            blocked: None,
        };
        assert!(s.manifest(app, false, 0).is_err());
        assert!(s.for_selection(app, false, list.expires - 1).is_ok());
        assert!(s.for_selection(app, false, list.expires).is_err());
        for idx in 0..2 {
            let original = r.assets[idx].clone();
            r.assets[idx].id += 1;
            assert!(authorize(app, &r, 0).is_err());
            r.assets[idx] = original.clone();
            r.assets[idx].digest = None;
            assert!(authorize(app, &r, 0).is_err());
            r.assets[idx] = original;
        }
        r.assets.pop();
        assert!(authorize(app, &r, 0).is_err());
    }
}
