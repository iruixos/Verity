//! Strictly scoped file operations. No filesystem fallback for a manager.
use super::{
    APP, CHANGED, Identity, Instance, Method, Path, PathBuf, Paths, Plan, Ticket, handoff, linux,
    state,
};
use crate::trust::Image;
use anyhow::{Context, Result, ensure};
use rustix::fs::{RenameFlags, StatVfsMountFlags, renameat_with};
use std::{
    fs::{self, File},
    io::ErrorKind,
    os::unix::fs::{MetadataExt, PermissionsExt},
};

fn absent(path: &Path) -> bool {
    path.symlink_metadata()
        .is_err_and(|e| e.kind() == ErrorKind::NotFound)
}

pub(super) fn location(paths: &Paths, i: &Instance) -> Result<()> {
    let path = &paths.executable;
    let parent = path.parent().context(CHANGED)?;
    // Do not edit folders prepared for distribution, or implicitly migrate a
    // portable profile or an externally managed integration.
    ensure!(
        absent(&parent.join("updates-v1.json")) || absent(&parent.join("SHA256SUMS")),
        "This file is in a release folder. Move a verified copy to your Applications folder and open it there."
    );
    for suffix in [".home", ".config"] {
        ensure!(
            absent(&PathBuf::from(format!("{}{suffix}", path.display()))),
            "This AppImage uses a portable profile. Update it manually."
        );
    }
    if i.gear.is_none() {
        ensure!(
            std::env::var_os("DESKTOPINTEGRATION").is_none()
                && std::env::var_os("APPIMAGELAUNCHER_DO_NOT_RUN").is_none(),
            "This AppImage appears to be managed externally. Use the original installer."
        );
    }
    Ok(())
}

pub(in crate::install) fn staging(paths: &Paths, gear: bool, name: &str) -> Result<PathBuf> {
    let dir = if gear {
        handoff::folder(paths)
    } else {
        paths.executable.parent().context(CHANGED)?.to_path_buf()
    };
    let short = if gear {
        name.strip_suffix(".AppImage").context(CHANGED)?
    } else {
        name
    };
    let tail = short.strip_prefix(".verity-").context(CHANGED)?;
    ensure!(
        (6..=64).contains(&tail.len()) && tail.bytes().all(|b| b.is_ascii_alphanumeric()),
        "Invalid restart staging name."
    );
    let path = dir.join(name);
    ensure!(
        dir.starts_with(&paths.home) && path != paths.executable,
        CHANGED
    );
    state::secure_dir(&dir, false)?;
    Ok(path)
}

pub(super) fn verified(path: &Path, image: &Image, id: Option<&Identity>) -> Result<File> {
    let mut f = state::regular(path)?;
    let meta = f.metadata()?;
    let current = Identity::from(&meta);
    ensure!(
        image.app == APP
            && !image.historical
            && meta.uid() == state::uid()
            && meta.nlink() == 1
            && meta.mode() & 0o7022 == 0
            && meta.len() == image.target.size
            && id.is_none_or(|v| *v == current),
        CHANGED
    );
    image.matches_header(&mut f)?;
    ensure!(
        linux::fingerprint(&mut f)? == image.target.sha256
            && Identity::from(&path.symlink_metadata()?) == current,
        CHANGED
    );
    Ok(f)
}

pub(super) fn preflight(paths: &Paths, p: &Plan, download: bool) -> Result<()> {
    paths.verify_current_image()?;
    let parent = p.destination.parent().context(CHANGED)?;
    let space = rustix::fs::statvfs(parent)?;
    ensure!(
        !space
            .f_flag
            .intersects(StatVfsMountFlags::NOEXEC | StatVfsMountFlags::RDONLY),
        "The installation folder is read-only or disallows execution."
    );
    let needed = if download || p.instance.gear.is_some() {
        p.asset.size
    } else {
        0
    };
    ensure!(
        space.f_bavail.saturating_mul(space.f_frsize) > needed + 8 * 1024 * 1024,
        "Insufficient space for the Verity update."
    );
    ensure!(
        p.destination == paths.executable
            && p.extract == paths.extract_login
            && p.instance.identity == paths.portable,
        CHANGED
    );
    verified(&p.destination, original(p)?, paths.portable.as_ref())?;
    Ok(())
}

pub(super) fn original(p: &Plan) -> Result<&Image> {
    p.instance.image.as_ref().context(CHANGED)
}

fn exchange(dest: &Path, other: &Path, first: &Identity, second: &Identity) -> Result<()> {
    let parent = dest.parent().context(CHANGED)?;
    ensure!(other.parent() == Some(parent) && dest != other, CHANGED);
    state::secure_dir(parent, false)?;
    let dir = File::open(parent)?;
    let same_dir = || -> Result<()> {
        let m = parent.symlink_metadata()?;
        ensure!(
            m.is_dir() && Identity::from(&dir.metadata()?).matches(&m),
            CHANGED
        );
        Ok(())
    };
    ensure!(
        *first == Identity::from(&dest.symlink_metadata()?)
            && *second == Identity::from(&other.symlink_metadata()?),
        CHANGED
    );
    same_dir()?;
    renameat_with(
        &dir,
        dest.file_name().context(CHANGED)?,
        &dir,
        other.file_name().context(CHANGED)?,
        RenameFlags::EXCHANGE,
    )
    .context("Cannot safely exchange AppImages on this filesystem.")?;
    dir.sync_all()?;
    same_dir()?;
    ensure!(
        first.matches(&other.symlink_metadata()?) && second.matches(&dest.symlink_metadata()?),
        CHANGED
    );
    Ok(())
}

pub(super) fn installed(paths: &Paths, p: &Plan, target: &Image) -> Result<Instance> {
    let mut next = paths.clone();
    let id = Identity::from(&p.destination.symlink_metadata()?);
    next.portable = Some(id.clone());
    next.portable_digest = Default::default();
    let index = [(target.target.sha256.clone(), target.clone())].into();
    let settings = state::Settings::read(paths)?;
    let found = linux::discover_version(
        &next,
        &settings,
        &index,
        true,
        &target.build.version.to_string(),
    )
    .into_iter()
    .find(|i| i.app == APP && i.path == p.destination)
    .context(CHANGED)?;
    ensure!(
        found.image.as_ref() == Some(target)
            && found.identity.as_ref() == Some(&id)
            && found.method == p.instance.method
            && found.restartable()
            && found.launchers == p.instance.launchers,
        CHANGED
    );
    if let Some(manager) = &found.gear {
        ensure!(
            Some(&manager.launcher) == p.instance.gear.as_ref().map(|e| &e.launcher),
            CHANGED
        );
        manager.check(&next, &found)?;
    }
    next.verify_current_image()?;
    Ok(found)
}

/// Called after both the desktop and the old runtime are gone, with the
/// installation guard held. Never hand off an executable staging copy to Gear.
pub(super) fn apply(paths: &Paths, t: &Ticket, p: &Plan) -> Result<Instance> {
    let staged = t.staged_path(paths)?;
    let old = verified(&p.destination, original(p)?, Some(&t.before))?;
    old.try_lock()
        .context("Another Verity copy is using this AppImage.")?;
    let new = verified(&staged, &p.image, Some(&t.staged))?;
    new.try_lock().context("Staged update is in use.")?;
    ensure!(!linux::running(&t.before, APP)?, "Verity is still running.");
    if let Some(manager) = &p.instance.gear {
        manager.check(paths, &p.instance)?;
        handoff::backup(paths, &p.instance)?;
    }
    let choices = t.policy.lock(paths)?;
    t.choices(paths)?;
    p.validate_signed(crate::now())?;
    if let Some(manager) = &p.instance.gear {
        ensure!(t.staged.mode == 0o600, CHANGED);
        manager.replace(paths, &p.instance, &staged, &p.image)?;
    } else {
        ensure!(
            p.instance.method == Method::Standalone && t.before.mode == t.staged.mode,
            CHANGED
        );
        exchange(&p.destination, &staged, &t.before, &t.staged)?;
        old.set_permissions(fs::Permissions::from_mode(0o600))?;
        old.sync_all()?;
        handoff::verify_backup(&staged, &t.digest)?;
    }
    drop(choices);
    installed(paths, p, &p.image)
}

/// A rollback is permitted only for this failed trial and this exact,
/// already authenticated pair. A Gear Lever backup is never moved by hand.
pub(super) fn restore(paths: &Paths, t: &Ticket, p: &Plan, failed: &Instance) -> Result<()> {
    let id = failed.identity.as_ref().context(CHANGED)?;
    let active = verified(&p.destination, &p.image, Some(id))?;
    active.try_lock().context("The trial is still running.")?;
    ensure!(!linux::running(id, APP)?, "Verity is still running.");
    let before = original(p)?;
    let old = backup(paths, t)?;
    handoff::verify_backup(&old, &t.digest)?;
    let saved = verified(&old, before, None)?;
    saved.try_lock()?;
    let found = installed(paths, p, &p.image)?;
    ensure!(found == *failed, CHANGED);
    if let Some(manager) = &failed.gear {
        let mut stage = handoff::stage(paths)?;
        std::io::copy(&mut state::regular(&old)?, stage.as_file_mut())?;
        stage.as_file().sync_all()?;
        verified(stage.path(), before, None)?;
        manager.replace(paths, failed, stage.path(), before)?;
    } else {
        ensure!(
            t.before.matches(&saved.metadata()?) && t.staged.matches(&active.metadata()?),
            CHANGED
        );
        saved.set_permissions(fs::Permissions::from_mode(t.before.mode))?;
        saved.sync_all()?;
        exchange(
            &p.destination,
            &old,
            id,
            &Identity::from(&saved.metadata()?),
        )?;
        active.set_permissions(fs::Permissions::from_mode(0o600))?;
        active.sync_all()?;
    }
    installed(paths, p, before)?;
    Ok(())
}

pub(super) fn backup(paths: &Paths, t: &Ticket) -> Result<PathBuf> {
    if t.gear.is_some() {
        ensure!(crate::trust::valid_hash(&t.digest), CHANGED);
        Ok(handoff::folder(paths).join(format!("verity-{}.AppImage", t.digest)))
    } else {
        t.staged_path(paths)
    }
}

pub(super) fn discard(path: &Path, expected: &Identity, digest: &str) -> Result<()> {
    if absent(path) {
        return Ok(());
    }
    let mut f = state::regular(path)?;
    let meta = f.metadata()?;
    ensure!(
        expected.matches(&meta)
            && meta.uid() == state::uid()
            && meta.nlink() == 1
            && linux::fingerprint(&mut f)? == digest
            && Identity::from(&path.symlink_metadata()?) == Identity::from(&meta),
        CHANGED
    );
    fs::remove_file(path)?;
    state::sync_parent(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn staging_names_are_confined_and_manager_specific() {
        let tmp = tempfile::tempdir().unwrap();
        let mut paths = Paths::sandbox(tmp.path());
        paths.executable = tmp.path().join("Verity.AppImage");
        assert_eq!(
            staging(&paths, false, ".verity-abcdef").unwrap(),
            tmp.path().join(".verity-abcdef")
        );
        state::secure_dir(&handoff::folder(&paths), true).unwrap();
        assert_eq!(
            staging(&paths, true, ".verity-abcdef.AppImage").unwrap(),
            handoff::folder(&paths).join(".verity-abcdef.AppImage")
        );
        for name in [
            "Verity.AppImage",
            ".verity-abc",
            ".verity-abcdef/..",
            "../.verity-abcdef",
            ".verity-abcdef.AppImage",
            ".verity-abcdef.bak",
            ".verity-abc def",
            "/tmp/.verity-abcdef",
        ] {
            assert!(staging(&paths, false, name).is_err(), "{name}");
        }
        assert!(staging(&paths, true, ".verity-abcdef").is_err());
    }

    #[test]
    fn release_folder_and_portable_profiles_are_protected() {
        let tmp = tempfile::tempdir().unwrap();
        let mut paths = Paths::sandbox(tmp.path());
        paths.executable = tmp.path().join("Verity.AppImage");
        let p = crate::plan::verified_pair();
        for suffix in [".config", ".home"] {
            let side = tmp.path().join(format!("Verity.AppImage{suffix}"));
            fs::create_dir(&side).unwrap();
            assert!(location(&paths, &p.instance).is_err());
            fs::remove_dir(side).unwrap();
        }
        fs::write(tmp.path().join("updates-v1.json"), "").unwrap();
        fs::write(tmp.path().join("SHA256SUMS"), "").unwrap();
        assert!(
            location(&paths, &p.instance)
                .unwrap_err()
                .to_string()
                .contains("release folder")
        );
    }

    #[test]
    fn changed_target_stops_exchange_and_cleanup() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("Verity.AppImage");
        let stage = tmp.path().join(".verity-123456");
        fs::write(&dest, b"previous").unwrap();
        fs::write(&stage, b"staged").unwrap();
        let id = |p: &Path| Identity::from(&p.symlink_metadata().unwrap());
        let before = id(&dest);
        let second = id(&stage);
        fs::rename(&stage, tmp.path().join("moved")).unwrap();
        fs::write(&stage, b"substituted").unwrap();
        assert!(exchange(&dest, &stage, &before, &second).is_err());
        assert!(discard(&stage, &second, &crate::trust::sha256(b"substituted")).is_err());
        assert_eq!(fs::read(&stage).unwrap(), b"substituted");
        assert_eq!(fs::read(&dest).unwrap(), b"previous");
        exchange(&dest, &stage, &before, &id(&stage)).unwrap();
        assert_eq!(fs::read(&stage).unwrap(), b"previous");
        assert_eq!(fs::read(&dest).unwrap(), b"substituted");
    }
}
