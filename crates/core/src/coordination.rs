//! Version 1 of the local iruixos update preferences API. The profile carries
//! choices only. A peer can never submit a download, target or approval.
use crate::{
    catalog::{APPS, App, Build},
    linux::Instance,
    state::{self, Local, Paths},
    trust::{sha256, valid_hash},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{File, OpenOptions},
    io::ErrorKind,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub schema: u32,
    pub app: App,
    pub generation: u32,
    pub linked: bool,
    pub automatic: bool,
    pub interval: u32,
    pub include_prereleases: bool,
    pub holds: Vec<String>,
    pub pause_until: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub pause_all: u64,
}

pub fn directory(paths: &Paths) -> PathBuf {
    paths.state.join("coordination-v1")
}

pub fn prepare(paths: &Paths) -> Result<()> {
    let dir = directory(paths);
    state::secure_dir(&dir, true)?;
    ensure!(
        dir.symlink_metadata()?.mode() & 0o077 == 0,
        "Private directory required"
    );
    Ok(())
}

fn file(paths: &Paths, app: App) -> PathBuf {
    directory(paths).join(format!("{}.json", app.slug()))
}

pub fn copy_id(path: &Path) -> String {
    sha256(path.as_os_str().as_encoded_bytes())
}

impl Policy {
    pub fn new(app: App) -> Self {
        Self {
            app,
            schema: 1,
            generation: 0,
            linked: false,
            automatic: false,
            interval: 6,
            include_prereleases: false,
            holds: vec![],
            pause_until: 0,
            pause_all: 0,
        }
    }
    fn validate(&self, app: App) -> Result<()> {
        ensure!(
            self.app == app
                && (app == App::Verity || self.pause_all == 0)
                && (app != App::Verity || (!self.linked && self.holds.is_empty()))
                && self.pause_all <= 253_402_300_799
                && self.pause_until <= 253_402_300_799
                && self.schema == 1
                && self.generation > 0
                && matches!(self.interval, 0 | 1 | 6 | 12 | 24)
                && self.holds.len() <= 128
                && self.holds.iter().all(|id| valid_hash(id))
                && self.holds.iter().collect::<BTreeSet<_>>().len() == self.holds.len(),
            "Invalid or newer shared update settings"
        );
        Ok(())
    }
    pub fn read(paths: &Paths, app: App) -> Result<Self> {
        let path = file(paths, app);
        let meta = match path.symlink_metadata() {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Self::new(app)),
            other => other?,
        };
        ensure!(
            meta.mode() & 0o077 == 0 && directory(paths).symlink_metadata()?.mode() & 0o077 == 0,
            "Private update settings required"
        );
        // Read an entire inode. A concurrent rename may give us the prior
        // generation. Its authorisation will fail at the locked recheck.
        let value: Self = serde_json::from_slice(&state::read_state(&path, 16384)?)?;
        value.validate(app)?;
        Ok(value)
    }
    pub fn held(&self, path: &Path) -> bool {
        self.holds.contains(&copy_id(path))
    }
    pub fn set_hold(&mut self, path: &Path, enabled: bool) {
        let id = copy_id(path);
        self.holds.retain(|other| other != &id);
        if enabled {
            self.holds.push(id);
        }
    }
    pub fn period(&self, default: u32) -> u32 {
        if !self.linked {
            default
        } else if self.automatic {
            self.interval * 60
        } else {
            0
        }
    }

    /// Hold only across a local commit. Never wait on a peer or the network.
    pub fn lock<'a>(&self, paths: &'a Paths) -> Result<Commit<'a>> {
        prepare(paths)?;
        let dir = OpenOptions::new()
            .read(true)
            .custom_flags(
                (rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::DIRECTORY).bits() as i32,
            )
            .open(directory(paths))?;
        dir.try_lock()
            .context("Another app is saving update choices. Try again.")?;
        let lock = Commit {
            dir,
            paths,
            expected: self.clone(),
        };
        lock.check()?;
        Ok(lock)
    }
}

pub struct Commit<'a> {
    dir: File,
    paths: &'a Paths,
    expected: Policy,
}
impl Drop for Commit<'_> {
    fn drop(&mut self) {
        let _ = self.dir.unlock();
    }
}
impl Commit<'_> {
    fn check(&self) -> Result<()> {
        let meta = self.dir.metadata()?;
        let actual = directory(self.paths).symlink_metadata()?;
        ensure!(
            meta.is_dir()
                && meta.dev() == actual.dev()
                && meta.ino() == actual.ino()
                && Policy::read(self.paths, self.expected.app)? == self.expected,
            "Update choices changed in another window. Review them again."
        );
        Ok(())
    }
    pub fn save(&self, mut next: Policy) -> Result<Policy> {
        self.check()?;
        next.generation = self
            .expected
            .generation
            .checked_add(1)
            .context("Update settings need review")?;
        next.validate(self.expected.app)?;
        state::store(&file(self.paths, next.app), &next)?;
        Ok(next)
    }
}

#[derive(Default)]
pub struct Links {
    pub policies: BTreeMap<App, Policy>,
    pub errors: BTreeSet<App>,
}
impl Links {
    pub fn read(paths: &Paths) -> Self {
        let mut links = Self::default();
        for a in APPS {
            let p = Policy::read(paths, a).unwrap_or_else(|_| {
                if a == App::Verity {
                    links.errors.extend(APPS);
                } else {
                    links.errors.insert(a);
                }
                Policy::new(a)
            });
            links.policies.insert(a, p);
        }
        links
    }
}

// On disk 0 is running, 1 means until the user resumes. Positive
// deadlines are UTC seconds, independent of login and suspend cycles.
fn is_zero(value: &u64) -> bool {
    *value == 0
}
pub fn resume_time(until: u64, at: u64) -> u64 {
    match until {
        1 => u64::MAX,
        n if n > at => n,
        _ => 0,
    }
}
pub fn deadline(duration: &str, at: u64) -> Result<u64> {
    use time::{Date, Month, OffsetDateTime};
    let hours = match duration {
        "resume" => return Ok(0),
        "indefinite" => return Ok(1),
        "6h" => 6,
        "12h" => 12,
        "day" => 24,
        "week" => 168,
        "fortnight" => 336,
        "month" => {
            let start = OffsetDateTime::from_unix_timestamp(i64::try_from(at)?)?;
            let month = start.month().next();
            let year = start.year() + i32::from(month == Month::January);
            let day = (1..=start.day())
                .rev()
                .find_map(|d| Date::from_calendar_date(year, month, d).ok())
                .context("Invalid resume date")?;
            return Ok(start.replace_date(day).unix_timestamp().try_into()?);
        }
        _ => anyhow::bail!("Choose a pause duration"),
    };
    at.checked_add(hours * 3600).context("Invalid resume date")
}

impl Local {
    pub fn resume_time(&self, app: App, at: u64) -> u64 {
        resume_time(self.policy(App::Verity).pause_all, at)
            .max(resume_time(self.policy(app).pause_until, at))
    }
    pub fn scheduled(&self, a: App) -> bool {
        let p = self.policy(a);
        !self.links.errors.contains(&a)
            && if p.linked {
                p.automatic
            } else {
                self.settings.interval > 0
            }
    }
    pub fn policy(&self, app: App) -> &Policy {
        &self.links.policies[&app]
    }
    pub fn interval(&self, app: App) -> u32 {
        self.policy(app).period(self.settings.interval)
    }
    pub fn save_policy(&mut self, next: Policy) -> Result<()> {
        let app = next.app;
        ensure!(
            self.writable && !self.links.errors.contains(&app),
            "Shared choices need review"
        );
        let saved = self.policy(app).lock(&self.paths)?.save(next)?;
        self.links.policies.insert(app, saved);
        self.apply_channels();
        Ok(())
    }
    pub fn apply_channels(&mut self) {
        for (app, policy) in &self.links.policies {
            let pref = self.settings.apps.get_mut(app).expect("complete catalog");
            if policy.linked && pref.previews != policy.include_prereleases {
                pref.previews = policy.include_prereleases;
                pref.ignored = None;
            }
        }
    }
}

// This private observation log is never consulted to identify a file or to
// authorise installation. It detects backwards moves made by older apps.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Observation {
    app: App,
    build: Build,
    digest: String,
}
#[derive(Default, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(transparent)]
pub struct Observations(BTreeMap<String, Observation>);

impl Observations {
    fn path(paths: &Paths) -> PathBuf {
        paths.state.join("observed-v1.json")
    }

    pub fn record(local: &mut Local, instances: &[Instance]) -> Result<Vec<(Instance, Build)>> {
        let path = Self::path(&local.paths);
        let before: Self = state::load(&path, 512 * 1024)?;
        let mut next = before.clone();
        let mut changes = vec![];
        for i in instances.iter().filter(|i| i.supports_update()) {
            let Some(image) = &i.image else { continue };
            let id = copy_id(&i.path);
            let current = Observation {
                app: i.app,
                build: image.build.clone(),
                digest: image.target.sha256.clone(),
            };
            if let Some(previous) = before.0.get(&id)
                && previous.app == current.app
                && previous != &current
            {
                let mut policy = local.policy(i.app).clone();
                if !current.build.compare(&previous.build).is_gt() && !policy.held(&i.path) {
                    policy.set_hold(&i.path, true);
                    local.save_policy(policy)?;
                }
                changes.push((i.clone(), previous.build.clone()));
            }
            next.0.insert(id, current);
        }
        if next != before {
            ensure!(next.0.len() <= 1024, "Too many tracked paths");
            state::store(&path, &next)?;
        }
        Ok(changes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };
    #[test]
    fn pauses_have_precise_deadlines_and_calendar_months() {
        use time::OffsetDateTime;
        use time::format_description::well_known::Rfc3339;
        let stamp = |s| OffsetDateTime::parse(s, &Rfc3339).unwrap().unix_timestamp() as u64;
        for (start, end) in [
            ("2028-01-31T23:50:03Z", "2028-02-29T23:50:03Z"),
            ("2026-12-31T10:00:00Z", "2027-01-31T10:00:00Z"),
            ("2027-01-30T03:01:00Z", "2027-02-28T03:01:00Z"),
        ] {
            assert_eq!(deadline("month", stamp(start)).unwrap(), stamp(end));
        }
        for (code, h) in [
            ("6h", 6),
            ("12h", 12),
            ("day", 24),
            ("week", 168),
            ("fortnight", 336),
        ] {
            let t = deadline(code, 1234).unwrap();
            assert_eq!(t, 1234 + 3600 * h);
            assert_eq!(resume_time(t, t - 1), t);
            assert_eq!(resume_time(t, t), 0);
        }
        assert_eq!(
            resume_time(deadline("indefinite", 1234).unwrap(), u64::MAX),
            u64::MAX
        );
        assert_eq!(resume_time(deadline("resume", 1234).unwrap(), 1234), 0);
        assert!(deadline("forever", 0).is_err());
    }
    #[test]
    fn sync_is_atomic_scoped_and_versioned() {
        let d = tempfile::tempdir().unwrap();
        let paths = Paths::sandbox(d.path());
        let initial = Policy::new(App::Vocum);
        let path = Path::new("/home/example/Vocum.AppImage");
        let mut updated = initial.clone();
        updated.linked = true;
        updated.set_hold(path, true);
        let lock = initial.lock(&paths).unwrap();
        assert!(initial.lock(&paths).is_err());
        let saved = lock.save(updated).unwrap();
        assert_eq!(saved.generation, 1);
        assert!(saved.held(path));
        assert!(!saved.held(Path::new("/home/example/copy.AppImage")));
        drop(lock);
        assert_eq!(Policy::read(&paths, App::Vocum).unwrap(), saved);
        assert!(initial.lock(&paths).is_err());
        let mut invalid = saved.clone();
        invalid.app = App::DiskLens;
        assert!(saved.lock(&paths).unwrap().save(invalid).is_err());
        assert_eq!(Policy::read(&paths, App::DiskLens).unwrap().generation, 0);
        let file = file(&paths, App::Vocum);
        let real = file.with_extension("real");
        fs::rename(&file, &real).unwrap();
        symlink(&real, &file).unwrap();
        assert!(Policy::read(&paths, App::Vocum).is_err());
        fs::remove_file(&file).unwrap();
        fs::rename(real, &file).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(Policy::read(&paths, App::Vocum).is_err());
    }
}
