//! Pure comparison and review. Any field change invalidates an approval.
use crate::{
    catalog::{App, Build},
    github::Record,
    linux::{Instance, Method, Platform},
    releases::{Asset, Snapshot},
    state::{Paths, Preference},
    trust::{Image, Manifest},
};
use anyhow::{Context, Result, bail, ensure};
use std::{cmp::Ordering, path::PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Comparison {
    Missing,
    Unknown,
    Newer,
    Current,
    Ahead,
    Ignored,
    Snoozed,
    Held,
    Paused,
}
impl Comparison {
    pub fn label(self) -> &'static str {
        match self {
            Self::Missing => "Not installed",
            Self::Unknown => "Unknown",
            Self::Newer => "Update available",
            Self::Current => "Up to date",
            Self::Ahead => "Ahead of channel",
            Self::Ignored => "Ignored",
            Self::Snoozed => "Snoozed",
            Self::Held => "Version held",
            Self::Paused => "Checks paused",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub instance: Instance,
    pub snapshot: Snapshot,
    pub previews: bool,
    pub image: Image,
    pub destination: PathBuf,
    pub extract: bool,
    pub asset: Asset,
    pub checksums: Vec<Asset>,
    // Set only by the separately reviewed, single-copy picker.
    selected: bool,
    // A migration may create a separate, managed AppImage while the
    // explicitly selected external source stays completely intact.
    migration: Option<Box<Instance>>,
}
impl Plan {
    pub fn migration(&self) -> Option<&Instance> {
        self.migration.as_deref()
    }
    pub fn source(&self) -> &Instance {
        self.migration().unwrap_or(&self.instance)
    }
    pub fn selected(&self) -> bool {
        self.selected
    }
    pub fn downgrade(&self) -> bool {
        self.instance
            .build
            .as_ref()
            .is_some_and(|b| self.image.build.compare(b).is_lt())
    }
    pub fn new_install(&self) -> bool {
        self.instance.method == Method::Missing
    }
    pub fn app(&self) -> App {
        self.instance.app
    }
    pub fn validate_signed(&self, at: u64) -> Result<()> {
        let app = self.app();
        if app == App::Verity {
            ensure!(
                !self.selected && self.migration.is_none() && self.instance.restartable(),
                "Only verified updates of the running Verity AppImage are supported."
            );
        }
        let m = if self.selected {
            self.snapshot.for_selection(app, self.previews, at)?
        } else {
            ensure!(
                !self.image.historical,
                "A historical download requires a manual version choice."
            );
            self.snapshot.manifest(app, self.previews, at)?
        };
        let t = m
            .targets
            .iter()
            .find(|t| **t == self.image.target)
            .context("Target was withdrawn")?;
        ensure!(
            self.image == m.image(t)?
                && self.asset == *self.snapshot.release.image_asset(app, t)?,
            "Signed target changed"
        );
        let checksums = self
            .snapshot
            .release
            .checksums(app, &m.version, t)?
            .into_iter()
            .cloned()
            .collect::<Vec<_>>();
        ensure!(self.checksums == checksums, "Checksum inventory changed");
        if self.selected {
            ensure!(
                !self.new_install() && audited_switch(&self.image),
                "This version has no audited version-switch adapter."
            );
        }
        if let Some(source) = self.migration() {
            ensure!(
                self.new_install()
                    && !self.selected()
                    && !self.image.historical
                    && source.app == app
                    && source.path != self.destination,
                "Invalid installation change."
            );
            crate::install::migration::compatible(source, &self.image)?;
        }
        if !self.new_install() {
            ensure!(
                (self.instance.supports_update() || self.instance.restartable())
                    && self.instance.path == self.destination,
                "Installation ownership changed"
            );
            let before = self
                .instance
                .image
                .as_ref()
                .context("Unknown existing build")?;
            if self.instance.method == Method::GearLever {
                ensure!(
                    self.instance
                        .gear
                        .as_ref()
                        .is_some_and(|e| e.compatible(&self.image)),
                    "This change would switch Gear Lever’s application identity. Review it there."
                );
            }
            let order = self.image.build.compare(&before.build);
            ensure!(
                before.target.edition == t.edition
                    && !order.is_eq()
                    && (order.is_gt() || self.selected),
                "Unsafe edition change or downgrade"
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct Row {
    pub local: Instance,
    pub latest: Option<Build>,
    pub comparison: Comparison,
    pub plans: Vec<Plan>,
    pub reason: String,
    pub fresh: bool,
    pub notification_key: String,
}
impl Row {
    pub fn pending(&self) -> bool {
        self.comparison == Comparison::Newer && self.fresh
    }
    pub fn eligible_update(&self) -> bool {
        self.pending() && self.local.installed() && !self.plans.is_empty()
    }
    pub fn status(&self) -> &'static str {
        if self.comparison == Comparison::Held {
            return "Version held";
        }
        if !self.fresh {
            return if self.latest.is_some() {
                "Stale"
            } else {
                "Unavailable"
            };
        }
        if self.local.installed() && self.local.build.is_none() {
            return "Version unknown";
        }
        if self.pending() && self.plans.is_empty() {
            return if self.local.supports_update() || self.local.restartable() {
                "Needs review"
            } else {
                "External update"
            };
        }
        if self.comparison == Comparison::Missing {
            return if self.plans.is_empty() {
                "Install unavailable"
            } else {
                "Available"
            };
        }
        self.comparison.label()
    }
}

pub struct Planner<'a> {
    pub platform: &'a Platform,
    pub paths: &'a Paths,
    pub interval: u32,
    pub at: u64,
}
impl Planner<'_> {
    pub fn row(&self, instance: &Instance, pref: &Preference, record: Option<&Record>) -> Row {
        let app = instance.app;
        let mut row = Row {
            local: instance.clone(),
            latest: None,
            comparison: Comparison::Unknown,
            plans: vec![],
            reason: "Check for releases to continue.".into(),
            fresh: false,
            notification_key: String::new(),
        };
        let Some(r) = record.filter(|r| r.previews == pref.previews) else {
            return row;
        };
        if let Some(error) = &r.error {
            row.reason = error.clone();
        }
        let Some(snapshot) = &r.snapshot else {
            return row;
        };
        let Ok(mut latest) = snapshot.release.validate(app, pref.previews) else {
            row.reason = "Invalid cached release. Check again.".into();
            return row;
        };
        let manifest = snapshot.manifest(app, pref.previews, self.at);
        let edition = instance.image.as_ref().map(|i| i.target.edition.as_str());
        if let Ok(m) = &manifest {
            // Revisions are edition-specific. Native package releases have
            // independent package revisions and use upstream SemVer only.
            latest.revision = if let Some(e) = edition {
                m.targets
                    .iter()
                    .find(|t| t.edition == e)
                    .map_or(1, |t| t.revision)
            } else if !instance.installed() {
                m.targets.iter().map(|t| t.revision).max().unwrap_or(1)
            } else {
                1
            };
        }
        row.notification_key = format!("{}:{}", snapshot.release.tag_name, latest.revision);
        row.latest = Some(latest.clone());
        row.fresh = r.fresh(pref.previews, self.at, self.interval);
        if !row.fresh {
            if r.error.is_none() {
                row.reason = "Cached result. Check again before installing.".into();
            }
            return row;
        }
        if app != App::Verity
            && edition.is_some()
            && instance
                .build
                .as_ref()
                .is_some_and(|local| local.version.cmp_precedence(&latest.version).is_eq())
            && !manifest.as_ref().is_ok_and(|m| {
                m.targets
                    .iter()
                    .any(|t| Some(t.edition.as_str()) == edition)
            })
        {
            row.reason="Unable to verify the packaging revision of this edition. Check again or review the official release.".into();
            return row;
        }
        row.comparison = if !instance.installed() {
            Comparison::Missing
        } else if let Some(installed) = &instance.build {
            match latest.compare(installed) {
                Ordering::Equal => Comparison::Current,
                Ordering::Less => Comparison::Ahead,
                Ordering::Greater if pref.ignored.as_deref() == Some(&row.notification_key) => {
                    Comparison::Ignored
                }
                Ordering::Greater if pref.snooze_until > self.at => Comparison::Snoozed,
                Ordering::Greater => Comparison::Newer,
            }
        } else {
            Comparison::Unknown
        };
        if !matches!(row.comparison, Comparison::Missing | Comparison::Newer) {
            row.reason = match row.comparison {
                Comparison::Ahead => {
                    "Installed version is newer. Routine checks never downgrade it."
                }
                Comparison::Ignored => "This version is ignored. Restore it in Settings.",
                Comparison::Snoozed => "Reminders are paused for this application.",
                Comparison::Current => "Installed version matches the selected channel.",
                _ => instance.method.guidance(),
            }
            .into();
            return row;
        }
        if app == App::Verity {
            if let Err(e) = crate::install::restart::eligible(self.paths, instance) {
                row.reason = e.to_string();
                return row;
            }
        } else if instance.installed() && !instance.supports_update() {
            row.reason = instance.method.guidance().into();
            return row;
        }
        match manifest.and_then(|m| self.plans(instance, snapshot, pref.previews, &m, false)) {
            Ok(plans) => {
                row.plans = plans;
                row.reason=if app == App::Verity {
                    if instance.gear.is_some() {
                        "Verity will close after verification. Gear Lever will replace this entry, then Verity will reopen."
                    } else {
                        "Verity will verify the release, close, replace this AppImage and reopen. Your settings and shortcuts will stay in place."
                    }
                } else if instance.method == Method::GearLever {
                    "Verity verifies the download and saves the previous image. Gear Lever replaces the selected entry and refreshes its launcher."
                } else {
                    "Publisher signature verified. Verity will check the image size, SHA-256 and embedded identity before installing."
                }.into();
            }
            Err(e) => row.reason = e.to_string(),
        }
        row
    }

    /// An explicit migration never enters routine or batch update plans.
    pub fn migration(
        &self,
        source: &Instance,
        pref: &Preference,
        record: Option<&Record>,
    ) -> Result<Plan> {
        let app = source.app;
        let current = self.row(source, pref, record);
        ensure!(
            current.fresh,
            "Check for releases while online before migrating."
        );
        ensure!(
            matches!(current.comparison, Comparison::Current | Comparison::Newer),
            "{}",
            current.reason
        );
        let new = self.row(&Instance::missing(app), pref, record);
        let edition = crate::install::migration::edition(source)?;
        let mut plan = new
            .plans
            .into_iter()
            .find(|plan| plan.image.target.edition == edition)
            .with_context(|| format!("No matching signed {edition} release. {}", new.reason))?;
        plan.migration = Some(Box::new(source.clone()));
        plan.validate_signed(self.at)?;
        Ok(plan)
    }

    /// This path has no connection to channel polling or batch updates.
    pub fn specific(
        &self,
        i: &Instance,
        s: &Snapshot,
        previews: bool,
        expected: &Image,
    ) -> Result<Plan> {
        ensure!(
            i.supports_update() && expected.app == i.app,
            "Choose a verified standalone AppImage"
        );
        let m = s.for_selection(i.app, previews, self.at)?;
        self.plans(i, s, previews, &m, true)?
            .into_iter()
            .find(|p| p.image == *expected)
            .context("Selected build was replaced. Choose another version.")
    }
    fn plans(
        &self,
        i: &Instance,
        s: &Snapshot,
        previews: bool,
        m: &Manifest,
        selected: bool,
    ) -> Result<Vec<Plan>> {
        let app = i.app;
        let mut plans = Vec::new();
        let mut why = String::new();
        for edition in app.editions() {
            if i.installed()
                && i.image
                    .as_ref()
                    .is_none_or(|image| image.target.edition != *edition)
            {
                continue;
            }
            let Some(t) = m.targets.iter().find(|t| t.edition == *edition) else {
                continue;
            };
            let image = m.image(t)?;
            if let Err(e) = self.platform.supports(app, edition, &image.build.version) {
                if !why.is_empty() {
                    why.push(' ');
                }
                why.push_str(&format!("{edition} — {e}"));
                continue;
            }
            let asset = s.release.image_asset(app, t)?.clone();
            let checksums = s
                .release
                .checksums(app, &m.version, t)?
                .into_iter()
                .cloned()
                .collect();
            let destination = if i.installed() {
                i.path.clone()
            } else {
                self.paths.managed(app)
            };
            let plan = Plan {
                instance: i.clone(),
                snapshot: s.clone(),
                previews,
                image,
                destination,
                extract: if app == App::Verity {
                    self.paths.extract_login
                } else {
                    self.platform.extract
                },
                asset,
                checksums,
                selected,
                migration: None,
            };
            plan.validate_signed(self.at)?;
            plans.push(plan);
        }
        if plans.is_empty() {
            if !why.is_empty() {
                bail!("{why}");
            }
            bail!("No signed, compatible AppImage for this installation and architecture.");
        }
        Ok(plans)
    }
}

// Historical releases have different runtime floors. Only the editions
// checked during this audit can be selected. A newly published release can
// still be followed through its normal update adapter.
pub fn audited_switch(i: &Image) -> bool {
    // Never promote a later receipt into a historical target on version
    // alone. A replacement release with the same number needs a new audit.
    if crate::trust::bundled().get(&i.target.sha256) != Some(i) {
        return false;
    }
    if i.historical {
        return crate::legacy::records().any(|m| m.app == i.app && m.targets.contains(&i.target));
    }
    let v = &i.build.version;
    let edition = i.target.edition.as_str();
    let core = (v.major, v.minor, v.patch);
    match i.app {
        // The old portable builds bundle libraries incompatible with newer
        // Fontconfig. Only verified system-Qt and v3 images qualify there.
        App::LinkWatch => {
            if !i.build.preview() && matches!(core, (1, 1, 1..=2)) {
                return true;
            }
            matches!(edition, "x86_64-system-qt" | "x86_64-v3")
                && matches!(core, (1, 0, 6..=10) | (1, 1, 0))
        }
        // Older 1.1.0 revision 1 is absent from the publisher's current tag.
        App::DiskLens => {
            edition == "x86_64"
                && (matches!(core, (1, 0, 0) | (1, 1, 1))
                    || core == (1, 1, 0) && (i.build.preview() || i.build.revision == 2))
        }
        App::Vocum => {
            (!i.build.preview() && matches!(core, (1, 2, 3..=4)) && edition == "x86_64-v3")
                || core == (1, 3, 0)
                    && (v.pre.is_empty()
                        || v.pre
                            .as_str()
                            .strip_prefix("beta.")
                            .and_then(|n| n.parse::<u32>().ok())
                            .is_some_and(|n| (12..=16).contains(&n)))
                    && matches!(edition, "x86_64" | "x86_64-v3")
        }
        App::Verity => false,
    }
}

/// Every existing instance gets a separate review. Missing applications,
/// unverified releases and unsupported owners can never enter Update all.
pub fn batch(rows: &[Row]) -> Vec<Plan> {
    let mut plans: Vec<_> = rows
        .iter()
        .filter(|r| r.eligible_update() && r.plans.len() == 1 && !r.plans[0].selected())
        .map(|r| r.plans[0].clone())
        .collect();
    plans.sort_by_key(|p| p.app() == App::Verity);
    plans
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::releases::fixture::snapshot;
    const AT: u64 = 1_798_568_000;
    #[test]
    fn eligibility() {
        let a = App::LinkWatch;
        let p = Paths::sandbox(std::path::Path::new("/unused"));
        let os = Platform {
            arch: "x86_64".into(),
            glibc: 44,
            v3: true,
            ..Default::default()
        };
        let planner = Planner {
            platform: &os,
            paths: &p,
            interval: 60,
            at: AT,
        };
        let mut r = Record {
            snapshot: Some(snapshot(a, "release-1.1.1")),
            checked: AT,
            ..Default::default()
        };
        let pref = Preference::default();
        let mut i = Instance::missing(a);
        let missing = planner.row(&i, &pref, Some(&r));
        assert_eq!(missing.plans.len(), 2);
        assert!(!missing.pending());
        let m = snapshot(a, "release-1.1.0").manifest(a, false, AT).unwrap();
        let old = m
            .image(m.targets.iter().find(|t| t.edition == "x86_64").unwrap())
            .unwrap();
        i.method = Method::Standalone;
        i.image = Some(old.clone());
        i.build = Some(old.build);
        let eligible = planner.row(&i, &pref, Some(&r));
        assert!(eligible.eligible_update());
        assert_eq!(batch(&[missing, eligible]).len(), 1);
        for method in [
            Method::GearLever,
            Method::Pacman,
            Method::Dpkg,
            Method::Rpm,
            Method::Manual,
            Method::Flatpak,
            Method::Unknown,
        ] {
            i.method = method;
            let row = planner.row(&i, &pref, Some(&r));
            assert!(row.pending());
            assert!(row.plans.is_empty());
        }
        i.method = Method::Standalone;
        i.build = Some(a.parse_version("1.2.0-beta.1", 1).unwrap());
        assert_eq!(
            planner.row(&i, &pref, Some(&r)).comparison,
            Comparison::Ahead
        );
        r.error = Some("offline".into());
        assert!(!planner.row(&i, &pref, Some(&r)).fresh);
        r.error = None;
        r.snapshot.as_mut().unwrap().proof = None;
        assert!(
            planner
                .row(&Instance::missing(a), &pref, Some(&r))
                .plans
                .is_empty()
        );
    }
}

/// Authenticated past releases allow exercising the real trust policy
/// offline without an override for the production key or the running build.
#[cfg(test)]
pub(crate) fn verified_pair() -> Plan {
    use crate::{linux::Identity, releases::fixture::snapshot};
    let a = App::Verity;
    let before = snapshot(a, "release-0.1.0").manifest(a, false, 1).unwrap();
    let mut snap = snapshot(a, "release-0.1.1");
    let after = snap.manifest(a, false, 1).unwrap();
    let image = after.image(&after.targets[0]).unwrap();
    let asset = snap.release.image_asset(a, &image.target).unwrap().clone();
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("../../../tests/verity-0.1.1.json")).unwrap();
    let signature = crate::trust::Proof {
        raw: String::new(),
        signature: fixture["signature"].as_str().unwrap().into(),
    }
    .signature_bytes()
    .unwrap();
    for (name, bytes) in [
        (
            "SHA256SUMS".into(),
            fixture["text"].as_str().unwrap().as_bytes(),
        ),
        ("SHA256SUMS.sig".into(), &signature[..]),
        (
            format!("{}.sha256", asset.name),
            fixture["sidecar"].as_str().unwrap().as_bytes(),
        ),
    ] {
        snap.release.assets.push(Asset {
            id: snap.release.assets.len() as u64 + 1,
            size: bytes.len() as u64,
            state: "uploaded".into(),
            content_type: None,
            browser_download_url: format!("{}/releases/download/{}/{}", a.repo(), after.tag, name),
            name,
            digest: Some(format!("sha256:{}", crate::trust::sha256(bytes))),
        });
    }
    let checksums = snap
        .release
        .checksums(a, &after.version, &image.target)
        .unwrap()
        .into_iter()
        .cloned()
        .collect();
    let old = before.image(&before.targets[0]).unwrap();
    let destination = PathBuf::from("/nonexistent/Verity.AppImage");
    let mut instance = Instance::basic(
        a,
        Method::Standalone,
        destination.clone(),
        Some(old.build.clone()),
        "fixture",
    );
    instance.identity = Some(Identity {
        dev: 1,
        ino: 2,
        mode: 0o755,
        size: old.target.size,
        ctime: (0, 0),
    });
    instance.image = Some(old);
    Plan {
        instance,
        snapshot: snap,
        previews: false,
        image,
        destination,
        extract: false,
        asset,
        checksums,
        selected: false,
        migration: None,
    }
}

#[cfg(test)]
mod restart_tests {
    use super::*;

    #[test]
    fn restart_never_uses_the_regular_adapter_or_version_picker() {
        let mut p = verified_pair();
        p.validate_signed(1).unwrap();
        assert!(!p.instance.supports_update() && p.instance.restartable());
        assert!(!audited_switch(&p.image));
        p.selected = true;
        assert!(p.validate_signed(1).is_err());
        p.selected = false;
        for owner in [
            Method::SelfMonitor,
            Method::Manual,
            Method::Unknown,
            Method::Pacman,
            Method::Rpm,
            Method::Dpkg,
            Method::GearLever,
            Method::GearRecord,
            Method::Flatpak,
            Method::Missing,
            Method::Managed,
        ] {
            p.instance.method = owner;
            assert!(p.validate_signed(1).is_err(), "{owner:?}");
        }
        p.instance.method = Method::Standalone;
        p.instance.build = Some(p.image.build.clone());
        p.instance.image = Some(p.image.clone());
        assert!(p.validate_signed(1).is_err());
    }

    #[test]
    fn no_rollback_or_missing_release_proof() {
        let p = verified_pair();
        let expires = p.snapshot.manifest(App::Verity, false, 1).unwrap().expires;
        assert!(p.validate_signed(expires).is_err());
        for ix in 0..p.snapshot.release.assets.len() {
            let mut q = p.clone();
            q.snapshot.release.assets[ix].digest = None;
            assert!(q.validate_signed(1).is_err(), "index {ix}");
            let mut q = p.clone();
            q.snapshot.release.assets.remove(ix);
            assert!(q.validate_signed(1).is_err(), "index {ix}");
        }
        let mut q = p.clone();
        q.snapshot.proof.as_mut().unwrap().signature = "00".repeat(64);
        assert!(q.validate_signed(1).is_err());
        let mut q = p.clone();
        q.snapshot.release.tag_name = "release-0.1.0".into();
        assert!(q.validate_signed(1).is_err());
        let mut q = p.clone();
        q.destination.push("other");
        assert!(q.validate_signed(1).is_err());
        let mut q = p.clone();
        q.instance.build = Some(App::Verity.parse_version("9.0.0", 1).unwrap());
        q.instance.image.as_mut().unwrap().build = q.instance.build.clone().unwrap();
        assert!(q.validate_signed(1).is_err());
    }

    #[test]
    fn restart_is_last_and_stale_releases_are_excluded() {
        let p = verified_pair();
        let mut self_update = Row {
            local: p.instance.clone(),
            latest: Some(p.image.build.clone()),
            comparison: Comparison::Newer,
            plans: vec![p],
            reason: String::new(),
            fresh: true,
            notification_key: String::new(),
        };
        let mut other = self_update.clone();
        other.local.app = App::LinkWatch;
        other.plans[0].instance.app = App::LinkWatch;
        let steps = batch(&[self_update.clone(), other]);
        assert_eq!(
            steps.iter().map(Plan::app).collect::<Vec<_>>(),
            [App::LinkWatch, App::Verity]
        );
        self_update.fresh = false;
        assert!(batch(&[self_update]).is_empty());
    }
}
