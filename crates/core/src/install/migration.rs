//! A move has two distinct approvals. Installation reuses the app's own
//! profile in place. It has no capability to uninstall the source. Review
//! removal separately, even when the two releases have identical bytes.
use super::{commit, guard, handoff, ownership};
use crate::{
    catalog::App,
    coordination::Policy,
    github::Record,
    linux::{self, Identity, Instance, Method, Platform},
    now,
    plan::{Plan, Planner},
    state::{self, HistoryEntry, Local, Paths, regular, secure_dir, sync_parent, uid},
    trust::{Image, Index},
};
use anyhow::{Context, Result, bail, ensure};
use rustix::fs::{CWD, RenameFlags, renameat_with};
use std::{
    fs::{self, File, Permissions},
    io::ErrorKind,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

pub fn external(i: &Instance) -> bool {
    i.installed() && i.app != App::Verity && i.method != Method::Managed
}

/// Native Vocum 1.3.0 and the previews use the baseline x86-64 build.
/// Older stable packages retain the v3 mapping. AppImages keep their edition.
pub(crate) fn edition(i: &Instance) -> Result<&str> {
    ensure!(
        external(i) && i.build.is_some() && i.identity.is_some(),
        "A verified external installation is required. Keep the current method or locate the original AppImage."
    );
    match (i.app, i.method) {
        (_, Method::Standalone | Method::GearRecord | Method::GearLever) => Ok(&i
            .image
            .as_ref()
            .context("Select a publisher-verified AppImage.")?
            .target
            .edition),
        (App::Vocum, Method::Pacman | Method::Rpm) if i.architecture == "x86_64" => {
            let build = i.build.as_ref().context("Version unavailable")?;
            let v = &build.version;
            Ok(
                if build.preview() || (v.major, v.minor, v.patch) == (1, 3, 0) {
                    "x86_64"
                } else {
                    "x86_64-v3"
                },
            )
        }
        (App::DiskLens, Method::Manual) if i.image.is_none() && i.architecture == "x86_64" => {
            Ok("x86_64")
        }
        _ => bail!(
            "This installation has no audited profile migration. Keep using its original manager."
        ),
    }
}

pub(crate) fn compatible(source: &Instance, target: &Image) -> Result<()> {
    let expected = edition(source)?;
    let current = source.build.as_ref().context("Version unavailable")?;
    ensure!(
        target.app == source.app && !target.historical && expected == target.target.edition,
        "Migration requires the same application and a supported matching edition."
    );
    ensure!(
        current.preview() == target.build.preview(),
        "Choose a release channel matching the existing settings profile."
    );
    ensure!(
        !target.build.compare(current).is_lt(),
        "Migration cannot downgrade an application."
    );
    if let Some(before) = &source.image {
        ensure!(
            before.app == source.app
                && before.build == *current
                && (current != &target.build || before.target.sha256 == target.target.sha256),
            "The same version has different contents. Keep the original installation."
        );
    }
    Ok(())
}

/// These apps use their normal XDG paths across the audited host formats.
/// Verity does not parse, copy, merge, reset or delete application data.
pub fn profile(paths: &Paths, i: &Instance) -> Result<Vec<PathBuf>> {
    edition(i)?;
    known_profile(paths, i)
}

pub(super) fn known_profile(paths: &Paths, i: &Instance) -> Result<Vec<PathBuf>> {
    let dest = paths.managed(i.app);
    for file in [&i.path, &dest] {
        for suffix in [".home", ".config"] {
            let mut side = file.as_os_str().to_owned();
            side.push(suffix);
            ensure!(
                absent(Path::new(&side)),
                "This AppImage has a private portable profile. Keep the current method to protect its settings."
            );
        }
    }
    let beta = i.build.as_ref().is_some_and(|b| b.preview());
    let v = match i.app {
        App::LinkWatch => {
            if beta {
                // The LinkWatch supervisor remembers a preview acquired by
                // in-place upgrade with a path-keyed marker. Moving such a
                // copy can silently select a different events database.
                let markers = paths
                    .state
                    .parent()
                    .context("Missing state directory")?
                    .join("iruixos-linkwatch/beta-upgrades");
                for path in [&i.path, &paths.managed(i.app)] {
                    let marker =
                        markers.join(crate::trust::sha256(path.as_os_str().as_encoded_bytes()));
                    ensure!(
                        absent(&marker),
                        "This LinkWatch preview uses a path-specific profile. Keep it at its existing location."
                    );
                }
            }
            let name = if beta {
                "iruixos-linkwatch-beta"
            } else {
                "iruixos-linkwatch"
            };
            vec![
                paths.config.join(name).join("settings.json"),
                paths
                    .state
                    .parent()
                    .context("Missing state directory")?
                    .join(name)
                    .join("events.sqlite3"),
            ]
        }
        App::Vocum => vec![paths.config.join("Vocum").join(if beta {
            "VocumBeta.conf"
        } else {
            "Vocum.conf"
        })],
        App::DiskLens => vec![paths.config.join("iruixos-disklens.conf")],
        App::Verity => bail!(
            "Verity updates its running AppImage in place. Use the original installer to change installation methods."
        ),
    };
    Ok(v)
}

pub(super) fn absent(path: &Path) -> bool {
    path.symlink_metadata()
        .is_err_and(|e| e.kind() == ErrorKind::NotFound)
}

/// Keep disabled UI actions consistent with the transaction checks. The
/// handler repeats these checks after rediscovering the installation.
pub(crate) fn policy(local: &Local, source: &Instance) -> Result<()> {
    let app = source.app;
    ensure!(
        local.writable && !local.links.errors.contains(&app),
        "Check storage and shared update choices first."
    );
    ensure!(
        local.settings.apps[&app].track_only.is_none(),
        "Choose Track all copies in Compare copies before migrating."
    );
    ensure!(
        local.resume_time(app, now()) == 0
            && !local.policy(app).held(&source.path)
            && !local.policy(app).held(&local.paths.managed(app)),
        "Resume checks and release any version hold before migrating."
    );
    Ok(())
}

pub fn plan(
    local: &Local,
    platform: &Platform,
    all: &[Instance],
    source: &Instance,
    record: Option<&Record>,
) -> Result<Plan> {
    let app = source.app;
    profile(&local.paths, source)?;
    policy(local, source)?;
    let paths = &local.paths;
    ensure!(
        all.contains(source)
            && all
                .iter()
                .all(|i| i.app != app || i.method != Method::Managed),
        "The installation changed. Compare copies and rescan."
    );
    ensure!(
        [paths.launcher(app), paths.icon(app), paths.managed(app)]
            .iter()
            .all(|p| absent(p)),
        "A destination, icon or launcher already exists. Review the files first."
    );
    let planner = Planner {
        platform,
        paths,
        at: now(),
        interval: local.interval(app),
    };
    let p = planner.migration(source, &local.settings.apps[&app], record)?;
    if source.image.is_some() {
        linux::check_updater(&source.path, &p.image)?;
    }
    linux::check_updater(&p.destination, &p.image)?;
    Ok(p)
}

pub(super) fn idle(i: &Instance, lock: bool) -> Result<File> {
    let id = i.identity.as_ref().context("Unconfirmed installation.")?;
    let mut f = regular(&i.path)?;
    ensure!(
        Identity::from(&f.metadata()?) == *id,
        "The selected file has changed."
    );
    if lock {
        f.try_lock()
            .context("Close the application and its updater, then try again.")?;
    }
    ensure!(
        !linux::running(id, i.app)?,
        "Close {} and try again.",
        i.app.name()
    );
    if let Some(image) = &i.image {
        image.matches_header(&mut f)?;
        ensure!(
            linux::fingerprint(&mut f)? == image.target.sha256,
            "Application changed."
        );
        ensure!(
            i.path.symlink_metadata()?.nlink() == 1
                && Identity::from(&i.path.symlink_metadata()?) == *id,
            "File changed during verification."
        );
    }
    Ok(f)
}

pub(super) fn check_source(
    paths: &Paths,
    source: &Instance,
    target: &Image,
    lock: bool,
) -> Result<File> {
    compatible(source, target)?;
    profile(paths, source)?;
    if source.image.is_some() {
        linux::check_updater(&source.path, target)?;
    }
    // No files in the source installation are ever written by this phase.
    idle(source, lock)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removal {
    source: Instance,
    destination: Instance,
    policy: Policy,
    global: Policy,
    backup: PathBuf,
    icon: Option<PathBuf>,
}
impl Removal {
    pub fn source(&self) -> &Instance {
        &self.source
    }
    pub fn destination(&self) -> &Instance {
        &self.destination
    }
    pub fn backup(&self) -> &Path {
        &self.backup
    }
    pub fn icon(&self) -> Option<&Path> {
        self.icon.as_deref()
    }
    pub fn history(&self) -> HistoryEntry {
        HistoryEntry {
            at: now(),
            app: self.source.app,
            instance: self.source.path.display().to_string(),
            method: self.source.method.label().into(),
            before: self.source.local_version(),
            target: format!(
                "Remove previous copy · keep {}",
                self.destination.local_version()
            ),
            observed: None,
            integrity: "Recheck both installations".into(),
            outcome: "Cancelled".into(),
            needs_review: false,
            message: "Kept both installations.".into(),
        }
    }
}

fn integration(paths: &Paths, i: &Instance, extract: bool) -> Result<()> {
    let app = i.app;
    let launcher = paths.launcher(app);
    let icon = paths.icon(app);
    ensure!(
        i.method == Method::Managed
            && i.path == paths.managed(app)
            && i.launchers.contains(&launcher)
            && state::read_bytes(&launcher, 16384)? == paths.entry(app, extract)?.as_bytes()
            && state::read_bytes(&icon, 16384)? == app.icon(),
        "Check the Verity launcher and icon before removing a copy."
    );
    for p in [&i.path, &launcher, &icon] {
        secure_dir(p.parent().context("Invalid installation location")?, false)?;
        let meta = p.symlink_metadata()?;
        ensure!(
            meta.is_file() && meta.nlink() == 1 && meta.uid() == uid() && meta.mode() & 0o6022 == 0,
            "Check the ownership of Verity’s installation."
        );
    }
    Ok(())
}

fn references(paths: &Paths, i: &Instance) -> Result<()> {
    let own = i.gear.as_ref().map(|g| &g.launcher);
    let text = i.path.to_str().context("Invalid file location")?;
    ensure!(
        !text.contains(['%', '\\', '"', '$', '\u{60}']),
        "Review the desktop launchers manually."
    );
    for dir in [
        paths.data.join("applications"),
        paths.config.join("autostart"),
    ] {
        if absent(&dir) {
            continue;
        }
        for (count, entry) in fs::read_dir(dir)?.enumerate() {
            ensure!(count < 4096, "Too many shortcuts to check automatically.");
            let path = entry?.path();
            if path.extension().is_none_or(|s| s != "desktop") || Some(&path) == own {
                continue;
            }
            let bytes = state::read_bytes(&path, 256 * 1024)
                .context("A launcher cannot be checked safely. Review shortcuts first.")?;
            let data = String::from_utf8_lossy(&bytes);
            ensure!(
                !data.contains(text) && !data.contains(&text.replace(' ', "\\ ")),
                "A shortcut still uses the previous copy. Save login preferences in the new app or update the shortcut first. Check {}",
                path.display()
            );
        }
    }
    Ok(())
}

pub fn review_removal(
    local: &Local,
    platform: &Platform,
    inventory: &[Instance],
    source: &Instance,
) -> Result<Removal> {
    let paths = &local.paths;
    let app = source.app;
    ensure!(
        !platform.sandboxed && inventory.contains(source),
        "Rescan the host installation."
    );
    ensure!(
        matches!(source.method, Method::Standalone | Method::GearLever)
            && source.path.starts_with(&paths.home)
            && source.path != paths.managed(app),
        "Use the original manager to uninstall this copy. Keep the application’s settings."
    );
    profile(&local.paths, source)?;
    policy(local, source)?;
    let dest = inventory
        .iter()
        .find(|i| i.app == app && i.method == Method::Managed)
        .context("Install and verify a Verity copy first.")?;
    let target = dest.image.as_ref().context("The new copy is unverified.")?;
    compatible(source, target)?;
    platform.supports(app, &target.target.edition, &target.build.version)?;
    integration(paths, dest, platform.extract)?;
    secure_dir(
        source.path.parent().context("Previous folder not found")?,
        false,
    )?;
    ownership(&source.path)?;
    linux::check_updater(&source.path, target)?;
    linux::check_updater(&dest.path, target)?;
    references(paths, source)?;
    let image = source.image.as_ref().context("Missing previous image")?;
    let (backup, icon) = match source.method {
        Method::Standalone => {
            ensure!(
                source.gear.is_none() && source.launchers.is_empty(),
                "Move existing launchers to the new copy first."
            );
            let folder = source
                .path
                .parent()
                .context("Missing folder")?
                .join(".verity-retired");
            let backup = folder.join(format!("{}-{}.backup", app.slug(), image.target.sha256));
            ensure!(
                absent(&backup),
                "An earlier backup exists at {}. Keep both copies and review the backup first.",
                backup.display()
            );
            (backup, None)
        }
        Method::GearLever => {
            let entry = source
                .gear
                .as_ref()
                .context("Review this installation in Gear Lever.")?;
            let icon = entry.check_removal(paths, source)?;
            (
                handoff::folder(paths).join(format!(
                    "{}-{}.AppImage",
                    app.slug(),
                    image.target.sha256
                )),
                icon,
            )
        }
        _ => bail!("Use the app’s installation manager."),
    };
    Ok(Removal {
        source: source.clone(),
        destination: dest.clone(),
        policy: local.policy(app).clone(),
        global: local.policy(App::Verity).clone(),
        backup,
        icon,
    })
}

fn retire_file(removal: &Removal, file: &File) -> Result<()> {
    let path = &removal.source.path;
    let dest = &removal.backup;
    let dir = dest.parent().context("Missing backup directory")?;
    secure_dir(dir, true)?;
    ensure!(
        dir.symlink_metadata()?.mode() & 0o077 == 0,
        "The backup directory must be private."
    );
    let before = removal
        .source
        .identity
        .as_ref()
        .context("No file identity")?;
    ensure!(
        Identity::from(&path.symlink_metadata()?) == *before,
        "The previous image changed."
    );
    renameat_with(CWD, path, CWD, dest, RenameFlags::NOREPLACE)?;
    // Do not touch an unrelated object if the pathname was swapped. Keep
    // the old image on the same filesystem, even across a power loss.
    if !before.matches(&dest.symlink_metadata()?) {
        let _ = renameat_with(CWD, dest, CWD, path, RenameFlags::NOREPLACE);
        bail!("The previous path changed. Review {}", dest.display());
    }
    file.set_permissions(Permissions::from_mode(0o600))?;
    file.sync_all()?;
    sync_parent(dest)?;
    sync_parent(path)?;
    Ok(())
}

pub fn remove(
    local: &Local,
    platform: &Platform,
    index: &Index,
    system: bool,
    r: &Removal,
) -> Result<HistoryEntry> {
    let paths = &local.paths;
    let _guard = guard(paths)?;
    ensure!(
        !commit::pending(paths),
        "Finish the interrupted transaction first."
    );
    let check = || {
        let all = linux::discover(paths, &local.settings, index, system);
        ensure!(
            review_removal(local, platform, &all, &r.source)? == *r,
            "The files or choices changed. Review removal again."
        );
        Ok::<_, anyhow::Error>(())
    };
    check()?;
    let source = idle(&r.source, true)?;
    let _dest = idle(&r.destination, true)?;
    let _choices = r.policy.lock(paths)?;
    ensure!(
        Policy::read(paths, App::Verity)? == r.global,
        "Global choices changed. Review again."
    );
    check()?;
    let hash = &r
        .source
        .image
        .as_ref()
        .context("Missing source image")?
        .target
        .sha256;
    if let Some(manager) = &r.source.gear {
        let dir = handoff::folder(paths);
        ensure!(
            dir.starts_with(&paths.home) && !r.source.path.starts_with(&dir),
            "Check the private backup location."
        );
        secure_dir(&dir, true)?;
        ensure!(
            dir.symlink_metadata()?.mode() & 0o077 == 0,
            "The backup directory must be private."
        );
        ensure!(
            handoff::backup(paths, &r.source)? == r.backup,
            "Check the previous image backup."
        );
        manager.remove(paths, &r.source, &check).with_context(|| {
            format!(
                "Check Gear Lever. The previous image was backed up to {}.",
                r.backup.display()
            )
        })?;
    } else {
        retire_file(r, &source)?;
    }
    handoff::verify_backup(&r.backup, hash)?;
    let inventory = linux::discover(paths, &local.settings, index, system);
    ensure!(
        absent(&r.source.path)
            && inventory.contains(&r.destination)
            && !inventory.iter().any(|i| i.path == r.source.path),
        "Check both installations. The backup is at {}.",
        r.backup.display()
    );
    integration(paths, &r.destination, platform.extract)?;
    let mut entry = r.history();
    entry.observed = Some(r.destination.local_version());
    entry.outcome = "Removed".into();
    entry.integrity = "Verified both images, launcher, icon and backup".into();
    entry.message = format!(
        "Kept {} and your settings. Previous image saved at {}.",
        r.destination.path.display(),
        r.backup.display()
    );
    Ok(entry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trust::bundled;

    fn source(paths: &Paths) -> (Instance, Image) {
        let image = bundled()
            .values()
            .find(|i| {
                i.app == App::LinkWatch
                    && !i.build.preview()
                    && !i.historical
                    && i.target.edition == "x86_64"
            })
            .unwrap()
            .clone();
        let file = paths.home.join("test-copy");
        fs::write(&file, b"profile selection fixture").unwrap();
        let mut item = Instance::basic(
            image.app,
            Method::Standalone,
            file,
            Some(image.build.clone()),
            "fixture",
        );
        item.identity = Some(Identity::from(&item.path.metadata().unwrap()));
        item.image = Some(image.clone());
        (item, image)
    }

    #[test]
    fn migration_cannot_switch_build_identity_channel_or_edition() {
        let dir = tempfile::tempdir().unwrap();
        let (s, original) = source(&Paths::sandbox(dir.path()));
        compatible(&s, &original).unwrap();
        let mut other = original.clone();
        other.target.sha256 = crate::trust::sha256(b"different bytes");
        assert!(compatible(&s, &other).is_err());
        other.build.revision += 1;
        compatible(&s, &other).unwrap();
        other.build.version.pre = "beta.1".parse().unwrap();
        assert!(compatible(&s, &other).is_err());
        other = original.clone();
        other.build.version.major = 0;
        other.build.version.minor = 0;
        other.build.version.patch = 0;
        assert!(compatible(&s, &other).is_err());
        other = original.clone();
        other.target.edition.push_str("-v3");
        assert!(compatible(&s, &other).is_err());
        other = original.clone();
        other.app = App::DiskLens;
        assert!(compatible(&s, &other).is_err());
        other = original;
        other.historical = true;
        assert!(compatible(&s, &other).is_err());
    }

    #[test]
    fn private_and_path_specific_profiles_are_never_relocated() {
        for which in ["source", "destination"] {
            for suffix in [".home", ".config"] {
                let dir = tempfile::tempdir().unwrap();
                let paths = Paths::sandbox(dir.path());
                let (mut s, _) = source(&paths);
                let dest = paths.managed(s.app);
                fs::create_dir_all(dest.parent().unwrap()).unwrap();
                profile(&paths, &s).unwrap();
                let side = if which == "source" { &s.path } else { &dest };
                let private = format!("{}{suffix}", side.display());
                fs::create_dir(&private).unwrap();
                assert!(profile(&paths, &s).is_err());
                fs::remove_dir(private).unwrap();
                s.build.as_mut().unwrap().version.pre = "beta.1".parse().unwrap();
                assert!(
                    profile(&paths, &s).unwrap()[0]
                        .ends_with("iruixos-linkwatch-beta/settings.json")
                );
                let markers = paths
                    .state
                    .parent()
                    .unwrap()
                    .join("iruixos-linkwatch/beta-upgrades");
                fs::create_dir_all(&markers).unwrap();
                fs::write(
                    markers.join(crate::trust::sha256(side.as_os_str().as_encoded_bytes())),
                    b"",
                )
                .unwrap();
                assert!(profile(&paths, &s).is_err());
            }
        }
    }

    #[test]
    fn vocum_native_stable_migrates_only_to_the_matching_baseline_profile() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::sandbox(dir.path());
        let (mut s, _) = source(&paths);
        s.app = App::Vocum;
        s.architecture = "x86_64".into();
        s.image = None;
        s.build = Some(s.app.parse_version("1.3.0", 1).unwrap());
        for method in [Method::Pacman, Method::Rpm] {
            s.method = method;
            assert_eq!(edition(&s).unwrap(), "x86_64");
            assert_eq!(
                profile(&paths, &s).unwrap(),
                [paths.config.join("Vocum/Vocum.conf")]
            );
            for target in bundled().values().filter(|i| i.app == s.app) {
                assert_eq!(
                    compatible(&s, target).is_ok(),
                    target.target.name == "Vocum-1.3.0-x86_64.AppImage",
                    "unexpected migration decision for {}",
                    target.target.name
                );
            }
        }
    }

    #[test]
    fn only_audited_native_profiles_have_a_migration_path() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::sandbox(dir.path());
        let (mut s, _) = source(&paths);
        s.app = App::Vocum;
        s.architecture = "x86_64".into();
        s.image = None;
        s.build = Some(s.app.parse_version("1.2.4", 1).unwrap());
        for method in [
            Method::Flatpak,
            Method::Dpkg,
            Method::Unknown,
            Method::Manual,
            Method::Managed,
        ] {
            s.method = method;
            assert!(profile(&paths, &s).is_err());
        }
        for method in [Method::Pacman, Method::Rpm] {
            s.method = method;
            assert_eq!(edition(&s).unwrap(), "x86_64-v3");
            assert_eq!(
                profile(&paths, &s).unwrap(),
                [paths.config.join("Vocum/Vocum.conf")]
            );
        }
        s.build = Some(s.app.parse_version("1.3.0-beta.16", 1).unwrap());
        assert_eq!(edition(&s).unwrap(), "x86_64");
        assert_eq!(
            profile(&paths, &s).unwrap(),
            [paths.config.join("Vocum/VocumBeta.conf")]
        );
        s.app = App::DiskLens;
        s.method = Method::Manual;
        s.build = Some(s.app.parse_version("1.1.1", 1).unwrap());
        assert_eq!(
            profile(&paths, &s).unwrap(),
            [paths.config.join("iruixos-disklens.conf")]
        );
        s.identity = None;
        assert!(profile(&paths, &s).is_err());
    }
}
