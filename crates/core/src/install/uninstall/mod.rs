//! Uninstall one verified companion without needing a replacement. Reviews
//! always stay inside Rust. Only the review token and profile choice come back.
mod files;
mod restore;
#[cfg(test)]
pub(crate) mod tests;
pub use restore::{Restore, backups, open_backup, restore, review_restore};

use super::{commit, guard, handoff, migration, ownership};
use crate::{
    catalog::App,
    coordination::Policy,
    linux::{self, Identity, Instance, Method, Platform},
    now,
    state::{self, HistoryEntry, Local, Paths, secure_dir, sync_parent},
    trust::{self, Index},
};
use anyhow::{Context, Result, ensure};
use files::{Kind, Move, Part};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{Read, Seek},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
};

const CHANGED: &str = "The installation or its files changed. Rescan and review again.";
const DIFFERENT_DEVICE: &str = "This file and the recovery folder are on different filesystems. Keep the file in place and use the original installer.";
const BUSY: &str = "Close the application, including its tray process and updater, then try again.";
const UNAVAILABLE: &str = "Use the original installation manager for this copy.";
const RECOVERY: &str = "Check History → Backups and both file locations before continuing.";

pub fn supported(i: &Instance) -> bool {
    i.app != App::Verity && i.identity.is_some() && i.image.is_some() && i.supports_update()
}

pub fn guidance(i: &Instance) -> &'static str {
    match i.method {
        Method::Pacman | Method::Rpm | Method::Dpkg => {
            "Uninstall this package through your distribution’s software manager. Verity leaves package-owned files alone."
        }
        Method::Flatpak => "Remove this copy from the Flatpak installation that owns it.",
        Method::GearLever | Method::GearRecord => {
            "Review this installation in Gear Lever before removing it."
        }
        _ if i.app == App::Verity => {
            "Quit Verity before removal. Use its original installer and review menu and login shortcuts first."
        }
        _ => {
            "Removal needs a verified user-owned AppImage. Review this copy with its original installer."
        }
    }
}

fn base(p: &Paths) -> PathBuf {
    p.state.join("uninstalled")
}
fn private(p: &Paths, dir: &Path, create: bool) -> Result<()> {
    ensure!(
        dir.starts_with(&p.home) && dir.starts_with(base(p)),
        "A private recovery folder in your home is required."
    );
    secure_dir(dir, create)?;
    ensure!(
        dir.symlink_metadata()?.mode() & 0o077 == 0,
        "The recovery folder must be private."
    );
    Ok(())
}
fn ensure_idle(all: &[Instance], app: App) -> Result<()> {
    let mut activity = linux::Activity::default();
    activity.refresh(all);
    for i in all.iter().filter(|i| i.app == app && i.installed()) {
        ensure!(!activity.is_running(i), "{BUSY}");
        if let Some(id) = &i.identity {
            ensure!(!linux::running(id, app)?, "{BUSY}");
        }
    }
    Ok(())
}
fn check_local(local: &Local, platform: &Platform, app: App) -> Result<()> {
    ensure!(app != App::Verity && !platform.sandboxed, "{UNAVAILABLE}");
    ensure!(
        local.writable
            && !local.links.errors.contains(&app)
            && !local.links.errors.contains(&App::Verity),
        "Check storage and shared update choices first."
    );
    ensure!(
        !commit::pending(&local.paths),
        "Finish the interrupted transaction first."
    );
    Ok(())
}
fn validate_source(paths: &Paths, i: &Instance) -> Result<()> {
    let path = &i.path;
    ensure!(
        i.app != App::Verity
            && path != &paths.executable
            && !path.starts_with(&paths.state)
            && !path.starts_with(&paths.cache)
            && !path.starts_with(&paths.config),
        "{UNAVAILABLE}"
    );
    if i.method == Method::Managed {
        ensure!(path == &paths.managed(i.app), "{CHANGED}");
    } else {
        ensure!(
            !path.starts_with(paths.data.join(crate::ID))
                && path
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("appimage")),
            "{UNAVAILABLE}"
        );
    }
    files::checked(paths, path)?;
    linux::check_current(path, i.image.as_ref().context(CHANGED)?)?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    schema: u8,
    at: u64,
    app: App,
    version: String,
    managed: bool,
    gear: bool,
    files: Vec<Part>,
}
impl Record {
    fn image(&self) -> Result<&Part> {
        self.files
            .first()
            .filter(|p| p.kind == Kind::Image)
            .context("No image in backup.")
    }
    fn id(&self) -> Result<String> {
        // Include the original inode and change time. A second uninstall of
        // the same version must never overwrite an earlier backup.
        Ok(trust::sha256(&serde_json::to_vec(&(
            self.schema,
            self.at,
            self.app,
            self.managed,
            self.gear,
            self.image()?,
        ))?))
    }
    fn folder(&self, p: &Paths) -> Result<PathBuf> {
        Ok(base(p).join(self.id()?))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    source: Instance,
    files: Vec<Part>,
    profile: Vec<Part>,
    locked: String,
    gear_icon: Option<PathBuf>,
    policy: Policy,
    global: Policy,
    at: u64,
    backup: PathBuf,
    copies: usize,
}
fn describe(parts: &[Part]) -> Vec<Value> {
    parts.iter().map(|part|json!({"role":part.kind.label(),"path":part.path,"size":part.id.size,"data":part.kind.profile()})).collect()
}
fn history(i: &Instance, restore: bool) -> HistoryEntry {
    let version = i.local_version();
    HistoryEntry {
        at: now(),
        app: i.app,
        instance: i.path.display().to_string(),
        method: i.method.label().into(),
        before: if restore {
            "Not installed".into()
        } else {
            version.clone()
        },
        target: if restore { version } else { "Uninstall".into() },
        observed: None,
        integrity: "Verification incomplete".into(),
        outcome: "Failed".into(),
        message: String::new(),
        needs_review: false,
    }
}
impl Review {
    pub fn source(&self) -> &Instance {
        &self.source
    }
    pub fn history(&self) -> HistoryEntry {
        history(&self.source, false)
    }
    pub fn view(&self, token: u64) -> Value {
        let i = &self.source;
        json!({"kind":"uninstall","token":token,"app":i.app,"version":i.local_version(),"method":i.method.label(),
            "files":describe(&self.files),"profile":describe(&self.profile),"locked":self.locked,
            "backup":self.backup,"copies":self.copies,"gear":i.gear.is_some(),
            "launcher":i.gear.as_ref().map(|g|&g.launcher),"icon":self.gear_icon})
    }
}
fn optional_profile(p: &Paths, i: &Instance, count: usize, dev: u64) -> Result<Vec<Part>> {
    ensure!(
        count == 1,
        "Other copies may share this profile. Settings and data will stay in place."
    );
    ensure!(
        i.method != Method::GearLever,
        "Gear Lever manages this copy. App settings and data will stay in place."
    );
    let mut out = Vec::new();
    for (kind, path) in files::profile_paths(p, i)? {
        if !migration::absent(&path) {
            let part = Part::inspect(p, &path, kind)?;
            ensure!(
                part.id.dev == dev,
                "Settings and data on another filesystem will stay in place."
            );
            out.push(part);
        }
    }
    ensure!(
        !out.is_empty(),
        "No separate settings or data files were found."
    );
    Ok(out)
}
pub fn review(
    local: &Local,
    platform: &Platform,
    all: &[Instance],
    i: &Instance,
) -> Result<Review> {
    review_at(local, platform, all, i, now())
}
fn review_at(
    local: &Local,
    platform: &Platform,
    all: &[Instance],
    i: &Instance,
    at: u64,
) -> Result<Review> {
    let p = &local.paths;
    check_local(local, platform, i.app)?;
    ensure!(supported(i) && all.contains(i), "{UNAVAILABLE}");
    validate_source(p, i)?;
    ensure_idle(all, i.app)?;
    let mut image = Part::inspect(p, &i.path, Kind::Image)?;
    ensure!(Some(&image.id) == i.identity.as_ref(), "{CHANGED}");
    image.hash = i.image.as_ref().context(CHANGED)?.target.sha256.clone();
    let mut files = vec![image];
    files.extend(files::integrations(p, i)?);
    let copies = all
        .iter()
        .filter(|other| other.app == i.app && other.installed())
        .count();
    // Check the recovery location without creating files or folders on review.
    // Gear Lever receives a verified copy and does not need a same-device move.
    let root = base(p);
    ensure!(
        root.starts_with(&p.home),
        "Choose a recovery location inside your home."
    );
    if !migration::absent(&root) {
        private(p, &root, false)?;
    }
    let existing = root
        .ancestors()
        .find(|path| !migration::absent(path))
        .context(RECOVERY)?;
    secure_dir(existing, false)?;
    let dev = existing.metadata()?.dev();
    ensure!(
        i.gear.is_some() || files.iter().all(|file| file.id.dev == dev),
        "{DIFFERENT_DEVICE}"
    );
    let (profile, locked) = match optional_profile(p, i, copies, dev) {
        Ok(parts) => (parts, String::new()),
        Err(err) => (vec![], err.to_string()),
    };
    let gear_icon = if i.method == Method::GearLever {
        ensure!(
            files.len() == 1,
            "Turn off Start at login in this app before removing its Gear Lever entry."
        );
        i.gear.as_ref().context(UNAVAILABLE)?.check_removal(p, i)?
    } else {
        ensure!(i.gear.is_none(), "{UNAVAILABLE}");
        None
    };
    let backup = Record {
        schema: 1,
        at,
        app: i.app,
        version: i.local_version(),
        managed: i.method == Method::Managed,
        gear: i.method == Method::GearLever,
        files: files.clone(),
    }
    .folder(p)?;
    ensure!(
        migration::absent(&backup),
        "A previous backup needs review. {RECOVERY}"
    );
    Ok(Review {
        source: i.clone(),
        files,
        profile,
        locked,
        gear_icon,
        policy: local.policy(i.app).clone(),
        global: local.policy(App::Verity).clone(),
        at,
        backup,
        copies,
    })
}

fn prepare_backup(paths: &Paths, record: &Record) -> Result<PathBuf> {
    let folder = record.folder(paths)?;
    private(paths, &base(paths), true)?;
    fs::DirBuilder::new().mode(0o700).create(&folder)?;
    private(paths, &folder, false)?;
    sync_parent(&folder)?;
    let bytes = serde_json::to_vec(record)?;
    ensure!(bytes.len() <= 64 * 1024, "Backup record is too large.");
    state::create_file(&folder.join("receipt.json"), &bytes, 0o600)?;
    state::create_file(
        &folder.join("receipt.sha256"),
        trust::sha256(&bytes).as_bytes(),
        0o600,
    )?;
    Ok(folder)
}
fn copy_gear(file: &File, dest: &Path, part: &Part) -> Result<()> {
    let mut input = file.try_clone()?;
    input.rewind()?;
    let mut temp = state::prepare(dest)?;
    let n = std::io::copy(&mut input.take(part.id.size + 1), temp.as_file_mut())?;
    ensure!(n == part.id.size, "The Gear Lever AppImage changed.");
    temp.as_file().sync_all()?;
    temp.persist_noclobber(dest)?;
    sync_parent(dest)?;
    handoff::verify_backup(dest, &part.hash)
}
pub fn uninstall(
    local: &Local,
    platform: &Platform,
    index: &Index,
    system: bool,
    reviewed: &Review,
    archive_profile: bool,
) -> Result<HistoryEntry> {
    let p = &local.paths;
    let i = &reviewed.source;
    let _guard = guard(p)?;
    let check = || {
        let all = linux::discover(p, &local.settings, index, system);
        let current = review_at(local, platform, &all, i, reviewed.at)?;
        ensure!(&current == reviewed, "{CHANGED}");
        Ok::<_, anyhow::Error>(())
    };
    check()?;
    ensure!(
        !archive_profile || !reviewed.profile.is_empty(),
        "Settings are shared or could not be verified."
    );
    let image = migration::idle(i, true)?;
    let mut selected = reviewed.files.clone();
    if archive_profile {
        selected.extend(reviewed.profile.clone());
    }
    let mut moves = Vec::new();
    for part in &mut selected {
        let mut file = if part.kind == Kind::Image {
            image.try_clone()?
        } else {
            part.open(&part.path, true)?
        };
        if part.kind != Kind::Image {
            part.hash = linux::fingerprint(&mut file)?;
            files::verify_content(p, i, part.kind, &part.path)?;
        }
        if i.gear.is_none() {
            moves.push(Move {
                from: part.path.clone(),
                to: part.backup(&reviewed.backup, i.app),
                before: part.id.clone(),
                file,
                mode: 0o600,
            });
        }
    }
    let record = Record {
        schema: 1,
        at: reviewed.at,
        app: i.app,
        version: i.local_version(),
        managed: i.method == Method::Managed,
        gear: i.gear.is_some(),
        files: selected,
    };
    let _choices = reviewed.policy.lock(p)?;
    ensure!(
        Policy::read(p, App::Verity)? == reviewed.global,
        "Global update choices changed."
    );
    check()?;
    private(p, &base(p), true)?;
    let dev = base(p).metadata()?.dev();
    ensure!(
        moves.iter().all(|m| m.before.dev == dev),
        "{DIFFERENT_DEVICE}"
    );
    let folder = prepare_backup(p, &record)?;
    let verify = || {
        for part in &record.files {
            ensure!(migration::absent(&part.path), "{CHANGED}");
            handoff::verify_backup(&part.backup(&folder, i.app), &part.hash)?;
        }
        let all = linux::discover(p, &local.settings, index, system);
        ensure!(
            !all.iter().any(|other| other.path == i.path),
            "The installation is still present."
        );
        Ok(())
    };
    if let Some(manager) = &i.gear {
        let part = record.image()?;
        copy_gear(&image, &part.backup(&folder, i.app), part)?;
        manager
            .remove(p, i, &|| {
                ensure!(
                    linux::discover(p, &local.settings, index, system).contains(i),
                    "{CHANGED}"
                );
                manager.check_removal(p, i)?;
                ensure!(files::integrations(p, i)?.is_empty(), "{CHANGED}");
                linux::check_current(&i.path, i.image.as_ref().context(CHANGED)?)?;
                handoff::verify_backup(&part.backup(&folder, i.app), &part.hash)
            })
            .with_context(|| format!("Check Gear Lever and the backup in {}", folder.display()))?;
        verify()?;
    } else {
        files::transaction(&moves, verify)
            .with_context(|| format!("Uninstall stopped. Check {}", folder.display()))?;
    }
    let mut entry = reviewed.history();
    entry.outcome = "Uninstalled".into();
    entry.observed = Some("Not installed".into());
    entry.integrity = "Verified the selected AppImage and its recovery files".into();
    let data = if archive_profile {
        "Settings and data moved to the backup."
    } else {
        "Settings and data kept in place."
    };
    entry.message = format!("{data} Backup saved in {}", folder.display());
    Ok(entry)
}
