//! Verification of the upstream v1 format. No secret material is needed.
use crate::catalog::{APPS, App, Build};
use anyhow::{Context, Result, ensure};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Seek, SeekFrom};
use std::sync::OnceLock;

pub const MAX_IMAGE: u64 = 512 * 1024 * 1024;
pub const MANIFEST: &str = "updates-v1.json";
pub const SIGNATURE: &str = "updates-v1.json.sig";

/// Verify only a release checksum inventory with the matching application key.
/// A valid list by itself is never an installation authorization.
pub fn verify_inventory(app: App, bytes: &[u8], signature: &[u8]) -> Result<()> {
    ensure!(
        !bytes.is_empty() && bytes.len() <= 128 * 1024,
        "Unexpected inventory length"
    );
    let key = VerifyingKey::from_bytes(app.public_key()?[12..].try_into()?)?;
    key.verify_strict(bytes, &Signature::from_bytes(signature.try_into()?))
        .ok()
        .context("Invalid publisher signature on the checksum list")
}
pub fn sha256(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}
pub fn valid_hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(deny_unknown_fields)]
pub struct Proof {
    pub raw: String,
    pub signature: String,
}
#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    schema: u32,
    pub app: App,
    pub version: String,
    pub channel: String,
    pub tag: String,
    platform: String,
    pub expires: u64,
    pub targets: Vec<Target>,
    // Only built by the independent, application-specific historical verifier.
    #[serde(skip)]
    historical: bool,
}
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub name: String,
    pub edition: String,
    pub revision: u32,
    pub sha256: String,
    pub size: u64,
}
impl Proof {
    pub fn signature_bytes(&self) -> Result<[u8; 64]> {
        ensure!(
            self.signature.len() == 128 && self.signature.bytes().all(|b| b.is_ascii_hexdigit()),
            "Malformed signature"
        );
        let mut sig = [0u8; 64];
        for (i, b) in sig.iter_mut().enumerate() {
            *b = u8::from_str_radix(&self.signature[i * 2..i * 2 + 2], 16)?;
        }
        Ok(sig)
    }
    /// Expired, signed records can identify historical bytes for *detection*
    /// only. Call authorize() before allowing a download or a commit.
    pub fn authenticate(&self, app: App) -> Result<Manifest> {
        ensure!(
            self.raw.len() <= 65536 && self.signature.len() == 128 && self.signature.is_ascii(),
            "Malformed signing metadata"
        );
        let public = app.public_key()?;
        let key = VerifyingKey::from_bytes(public[12..].try_into()?)?;
        let sig = self.signature_bytes()?;
        key.verify_strict(self.raw.as_bytes(), &Signature::from_bytes(&sig))
            .ok()
            .context("Invalid publisher signature")?;
        let m: Manifest =
            serde_json::from_str(&self.raw).context("Malformed publisher metadata")?;
        ensure!(
            m.schema == 1 && m.platform == "linux-appimage" && m.app == app,
            "Wrong app or metadata format"
        );
        let tag = app.parse_tag(&m.tag)?;
        let ver = app.parse_version(&m.version, 1)?;
        ensure!(
            ver.version == tag.version
                && m.channel == if tag.preview() { "preview" } else { "stable" },
            "Publisher tag or channel mismatch"
        );
        if app == App::Verity {
            ensure!(
                m.tag == format!("release-{}", m.version)
                    && ver.version.build.is_empty()
                    && m.targets.len() == 1
                    && m.targets[0].revision == 1,
                "Unsupported Verity release or packaging revision"
            );
        }
        let mut editions = BTreeSet::new();
        ensure!(!m.targets.is_empty(), "Empty update manifest");
        for t in &m.targets {
            ensure!(
                app.editions().contains(&t.edition.as_str()) && editions.insert(&t.edition),
                "Unknown or ambiguous edition"
            );
            ensure!(
                (1..1_000_000_000).contains(&t.revision)
                    && valid_hash(&t.sha256)
                    && (1024..=MAX_IMAGE).contains(&t.size),
                "Invalid signed image metadata"
            );
            let suffix = if t.revision == 1 {
                String::new()
            } else {
                format!("-r{}", t.revision)
            };
            ensure!(
                t.name
                    == format!(
                        "{}-{}-{}{suffix}.AppImage",
                        app.name(),
                        m.version,
                        t.edition
                    ),
                "Unexpected signed filename"
            );
        }
        ensure!(
            tag.revision == 1 || m.targets.iter().map(|t| t.revision).max() == Some(tag.revision),
            "Release revision mismatch"
        );
        Ok(m)
    }
    pub fn authorize(&self, app: App, tag: &str, now: u64) -> Result<Manifest> {
        let m = self.authenticate(app)?;
        ensure!(m.tag == tag, "Publisher signed a different release");
        ensure!(
            now < m.expires,
            "Signature has expired. Check the system clock or wait for a renewed release."
        );
        Ok(m)
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub app: App,
    pub build: Build,
    pub target: Target,
    pub marker: Vec<u8>,
    pub historical: bool,
}
impl Manifest {
    pub(crate) fn historical(
        app: App,
        version: String,
        tag: String,
        expires: u64,
        targets: Vec<Target>,
    ) -> Self {
        Self {
            schema: 1,
            app,
            version,
            channel: "stable".into(),
            tag,
            platform: "linux-appimage".into(),
            expires,
            targets,
            historical: true,
        }
    }
    pub fn image(&self, t: &Target) -> Result<Image> {
        let key_sha256 = sha256(self.app.public_key()?);
        // Mirrors the upstream sorted, compact Python JSON encoding exactly.
        let info = serde_json::json!({"app":self.app,"version":self.version,"edition":t.edition,
            "channel":self.channel,"revision":t.revision,"key_sha256":key_sha256});
        let mut marker = format!("\0{}-AppImage-v1\0", self.app.name()).into_bytes();
        marker.extend(Sha256::digest(serde_json::to_vec(&info)?));
        Ok(Image {
            app: self.app,
            build: self.app.parse_version(&self.version, t.revision)?,
            target: t.clone(),
            marker: if self.historical { Vec::new() } else { marker },
            historical: self.historical,
        })
    }
}
impl Image {
    /// Only versions whose release trees contain coordination v1.
    pub fn cooperates(&self) -> bool {
        let v = &self.build.version;
        let base = (v.major, v.minor, v.patch);
        match self.app {
            App::DiskLens => base == (1, 1, 1) && v.pre.is_empty(),
            App::LinkWatch => base == (1, 1, 2) && v.pre.is_empty(),
            App::Vocum => {
                base == (1, 3, 0)
                    && (v.pre.as_str() == "beta.16"
                        || v.pre.is_empty() && bundled().get(&self.target.sha256) == Some(self))
            }
            App::Verity => false,
        }
    }
    pub fn matches_header(&self, file: &mut (impl Read + Seek)) -> Result<()> {
        file.rewind()?;
        let mut head = [0u8; 20];
        file.read_exact(&mut head)?;
        ensure!(
            head.starts_with(b"\x7fELF\x02\x01")
                && &head[8..11] == b"AI\x02"
                && head[18..20] == [62, 0],
            "Expected a Linux x86-64 Type 2 AppImage"
        );
        if self.historical {
            // These releases predate build markers. All call sites also
            // verify the entire file against its attested SHA-256.
            ensure!(
                self.marker.is_empty()
                    && crate::legacy::records()
                        .any(|m| m.app == self.app && m.targets.contains(&self.target)),
                "Unrecognized historical file"
            );
            return Ok(());
        }
        ensure!(!self.marker.is_empty(), "Missing build identity");
        file.seek(SeekFrom::End(-(self.marker.len() as i64)))?;
        let mut end = vec![0; self.marker.len()];
        file.read_exact(&mut end)?;
        ensure!(
            end == self.marker,
            "AppImage identity does not match the signed edition"
        );
        Ok(())
    }
}
pub type Index = BTreeMap<String, Image>;
pub fn add_proof(index: &mut Index, proof: &Proof, app: App) -> Result<()> {
    let m = proof.authenticate(app)?;
    for t in &m.targets {
        index.insert(t.sha256.clone(), m.image(t)?);
    }
    Ok(())
}
pub fn bundled() -> &'static Index {
    static INDEX: OnceLock<Index> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut index = Index::new();
        for app in APPS {
            for proof in
                serde_json::from_str::<Vec<Proof>>(app.manifests()).expect("shipped records")
            {
                add_proof(&mut index, &proof, app).expect("pinned detection records");
            }
        }
        for m in crate::legacy::records() {
            for t in &m.targets {
                index.insert(
                    t.sha256.clone(),
                    m.image(t).expect("verified historical record"),
                );
            }
        }
        index
    })
}
/// Only accept unambiguous GNU binary or text SHA-256 records. Every entry is
/// parsed, even if an earlier line already matched.
pub fn checksum(contents: &str, name: &str) -> Result<String> {
    let mut seen = BTreeMap::new();
    for line in contents.lines() {
        let (hash, rest) = line.split_once(' ').context("Malformed checksum list")?;
        let file = rest
            .strip_prefix([' ', '*'])
            .context("Malformed checksum separator")?;
        ensure!(
            valid_hash(hash)
                && !file.is_empty()
                && !matches!(file, "." | "..")
                && file
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
                && seen.insert(file, hash).is_none(),
            "Ambiguous or unsafe checksum list"
        );
    }
    Ok(seen
        .get(name)
        .context("Image missing from checksum list")?
        .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shipped_proofs() {
        assert_eq!(bundled().len(), 143);
        let previous =
            &bundled()["b56665a58b95ab453d6cadda07e53c1f789fce577b35948d2dda28e629eae9ee"];
        assert_eq!(previous.app, App::Verity);
        assert_eq!(previous.build.label(), "0.1.4");
        assert_eq!(bundled().values().filter(|i| i.cooperates()).count(), 10);
        let a = App::LinkWatch;
        let mut p = serde_json::from_str::<Vec<Proof>>(a.manifests())
            .unwrap()
            .pop()
            .unwrap();
        let m = p.authenticate(a).unwrap();
        assert!(p.authorize(a, &m.tag, m.expires).is_err());
        assert!(p.authorize(a, "release-9.9.9", 0).is_err());
        assert!(p.authenticate(App::Vocum).is_err());
        p.raw.push(' ');
        assert!(p.authenticate(a).is_err());
    }
    #[test]
    fn reject_missing_or_wrong_inventory_signature() {
        let a = App::LinkWatch;
        let body = b"this is not a signed inventory";
        for n in [0, 63, 64, 65] {
            assert!(verify_inventory(a, body, &vec![0; n]).is_err());
        }
        assert!(verify_inventory(a, b"", &[0; 64]).is_err());
        assert!(verify_inventory(a, &vec![0; 128 * 1024 + 1], &[0; 64]).is_err());
    }
    #[test]
    fn checksum_aliases() {
        let h = "1".repeat(64);
        let good = format!("{h}  test.AppImage\n");
        assert_eq!(checksum(&good, "test.AppImage").unwrap(), h);
        for bad in [
            "".to_owned(),
            good.repeat(2),
            format!("{good}{h}  ../foo\n"),
            format!("{h} *test.AppImage.tmp"),
        ] {
            assert!(checksum(&bad, "test.AppImage").is_err());
        }
    }
}
