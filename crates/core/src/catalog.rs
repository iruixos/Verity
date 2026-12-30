//! Only this catalog can select repositories, signing keys and edition names.
use anyhow::{Result, bail, ensure};
use semver::{Prerelease, Version};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub enum App {
    LinkWatch,
    Vocum,
    DiskLens,
    Verity,
}

pub const APPS: [App; 4] = [App::LinkWatch, App::Vocum, App::DiskLens, App::Verity];

impl App {
    pub fn name(self) -> &'static str {
        match self {
            Self::LinkWatch => "LinkWatch",
            Self::Vocum => "Vocum",
            Self::DiskLens => "DiskLens",
            Self::Verity => "Verity",
        }
    }
    pub fn slug(self) -> &'static str {
        match self {
            Self::LinkWatch => "linkwatch",
            Self::Vocum => "vocum",
            Self::DiskLens => "disklens",
            Self::Verity => "verity",
        }
    }
    pub fn repo(self) -> String {
        format!("https://github.com/iruixos/{}", self.name())
    }
    pub fn api(self) -> String {
        format!("https://api.github.com/repos/iruixos/{}", self.name())
    }
    pub fn icon(self) -> &'static [u8] {
        match self {
            Self::LinkWatch => include_bytes!("../../../resources/application-icons/linkwatch.svg"),
            Self::Vocum => include_bytes!("../../../resources/application-icons/vocum.svg"),
            Self::DiskLens => include_bytes!("../../../resources/application-icons/disklens.svg"),
            Self::Verity => include_bytes!("../../../resources/branding/verity-mark.svg"),
        }
    }
    pub fn public_key(self) -> Result<&'static [u8; 44]> {
        Ok(match self {
            Self::LinkWatch => include_bytes!("../../../resources/trust/LinkWatch.der"),
            Self::Vocum => include_bytes!("../../../resources/trust/Vocum.der"),
            Self::DiskLens => include_bytes!("../../../resources/trust/DiskLens.der"),
            Self::Verity => include_bytes!("../../../resources/trust/Verity.der"),
        })
    }
    pub fn editions(self) -> &'static [&'static str] {
        match self {
            Self::LinkWatch => &["x86_64", "x86_64-v3", "x86_64-system-qt"],
            Self::Vocum => &["x86_64", "x86_64-v3", "x86_64-system-libs"],
            Self::DiskLens | Self::Verity => &["x86_64"],
        }
    }
    pub fn manifests(self) -> &'static str {
        match self {
            Self::LinkWatch => include_str!("../../../resources/manifests/LinkWatch.json"),
            Self::Vocum => include_str!("../../../resources/manifests/Vocum.json"),
            Self::DiskLens => include_str!("../../../resources/manifests/DiskLens.json"),
            Self::Verity => include_str!("../../../resources/manifests/Verity.json"),
        }
    }

    /// Release tags and on-disk build numbers have different grammars.
    pub fn parse_tag(self, tag: &str) -> Result<Build> {
        ensure!(tag.is_ascii() && tag.len() <= 96, "Unsupported release tag");
        let (label, rev) = match tag.rsplit_once("-r") {
            Some((bare, n)) if n.as_bytes().first().is_some_and(u8::is_ascii_digit) => {
                let r = serial(n)?;
                ensure!(r >= 2, "Invalid packaging revision");
                (bare, r)
            }
            _ => (tag, 1),
        };
        let version = if let Some(text) = label.strip_prefix("release-") {
            if self == Self::Verity {
                Version::parse(text)?
            } else if let Some((base, n)) = text.split_once("-rc") {
                ensure!(self == Self::DiskLens, "Unsupported release tag");
                preview(base, "rc", n)?
            } else {
                stable(text)?
            }
        } else if let Some(beta) = label.strip_prefix("beta-") {
            let (base, n) = beta
                .split_once('-')
                .ok_or_else(|| anyhow::anyhow!("Missing beta number"))?;
            preview(base, "beta", n)?
        } else if let Some(v) = label
            .strip_prefix('v')
            .filter(|_| matches!(self, Self::LinkWatch | Self::Verity))
        {
            Version::parse(v)?
        } else {
            bail!("Unsupported release tag")
        };
        Ok(Build {
            version,
            revision: rev,
        })
    }
    pub fn parse_version(self, text: &str, revision: u32) -> Result<Build> {
        ensure!(
            text.is_ascii() && text.len() <= 80 && (1..1_000_000_000).contains(&revision),
            "Unsupported build number"
        );
        let mut version = Version::parse(text).ok();
        if version.is_none() && matches!(self, Self::Vocum | Self::DiskLens) {
            for kind in ["alpha", "beta", "rc"] {
                if let Some((base, n)) = text.split_once(kind) {
                    version = Some(preview(base, kind, n)?);
                    break;
                }
            }
        }
        Ok(Build {
            version: version.ok_or_else(|| anyhow::anyhow!("Unsupported version"))?,
            revision,
        })
    }
}

fn serial(s: &str) -> Result<u32> {
    ensure!(
        !s.is_empty()
            && s.len() <= 9
            && !s.starts_with('0')
            && s.bytes().all(|b| b.is_ascii_digit()),
        "Invalid release number"
    );
    Ok(s.parse()?)
}
fn stable(s: &str) -> Result<Version> {
    let v = Version::parse(s)?;
    ensure!(
        v.pre.is_empty() && v.build.is_empty(),
        "Unrecognized stable version"
    );
    Ok(v)
}
fn preview(base: &str, kind: &str, n: &str) -> Result<Version> {
    let mut v = stable(base)?;
    v.pre = Prerelease::new(&format!("{kind}.{}", serial(n)?))?;
    Ok(v)
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Build {
    pub version: Version,
    pub revision: u32,
}
impl Build {
    pub fn preview(&self) -> bool {
        !self.version.pre.is_empty()
    }
    pub fn compare(&self, other: &Self) -> Ordering {
        self.version
            .cmp_precedence(&other.version)
            .then(self.revision.cmp(&other.revision))
    }
    pub fn label(&self) -> String {
        if self.revision > 1 {
            format!("{} r{}", self.version, self.revision)
        } else {
            self.version.to_string()
        }
    }
}

/// Only Vocum has an audited native desktop package. Package rebuilds do not
/// change the upstream AppImage revision.
pub fn vocum_package(s: &str, rpm: bool) -> Option<Build> {
    let (base, rel) = s.rsplit_once('-')?;
    let v = base.strip_prefix("0:").unwrap_or(base);
    let pkgrel = if rpm { rel.split('.').next()? } else { rel };
    if rpm && !rel.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.') {
        return None;
    }
    serial(pkgrel).ok()?;
    Some(Build {
        version: stable(v).ok()?,
        revision: 1,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn version_order() {
        use App::*;
        let parse = |x| LinkWatch.parse_version(x, 1).unwrap();
        assert!(parse("1.10.0").compare(&parse("1.9.9")).is_gt());
        assert_eq!(parse("1.2.3"), LinkWatch.parse_tag("v1.2.3").unwrap());
        assert!(parse("1.2.3+one").compare(&parse("1.2.3+two")).is_eq());
        let b = Vocum.parse_tag("beta-1.3.0-10").unwrap();
        assert!(b.compare(&parse("1.3.0-beta.2")).is_gt());
        assert!(b.compare(&parse("1.3.0")).is_lt());
        assert!(b.compare(&parse("1.2.4")).is_gt());
        assert_eq!(b, Vocum.parse_version("1.3.0beta10", 1).unwrap());
        assert_eq!(
            DiskLens.parse_tag("release-1.1.0-rc1-r3").unwrap().label(),
            "1.1.0-rc.1 r3"
        );
        for t in [
            "v1.2.3",
            "release-1.2",
            "alpha",
            "beta-1.2.3-00",
            "beta-1.2.3-0",
            "release-1.1.0-beta.2",
            "nightly",
            "release-1.2.3-r0",
        ] {
            assert!(Vocum.parse_tag(t).is_err(), "{t}");
        }
        assert_eq!(vocum_package("1.2.4-7", false), Some(parse("1.2.4")));
        assert_eq!(vocum_package("0:1.2.4-1.fc45", true), Some(parse("1.2.4")));
        for p in ["2:1.2.4-1", "1.2.3-foo", "1.2.4-1.fc45", "1.2.4"] {
            assert!(vocum_package(p, false).is_none());
        }
    }
}
