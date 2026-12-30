//! Gear Lever, not Verity, publishes its AppImages and desktop files.
//! Keep prior bytes independently. Never use the standalone swap or rollback
//! on a manager-owned path, even after a partial or failed handoff.
use super::commit::Partial;
use crate::{
    linux::{self, Identity, fingerprint},
    plan::Plan,
    state::{self, Paths, regular, secure_dir, sync_parent, uid},
};
use anyhow::{Context, Result, ensure};
use std::{
    io::{Read, copy},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

pub(super) fn folder(paths: &Paths) -> PathBuf {
    paths.state.join("gear-lever")
}

pub(super) fn space(paths: &Paths, plan: &Plan) -> Result<()> {
    let dir = folder(paths);
    ensure!(
        dir.starts_with(&paths.home) && !plan.destination.starts_with(&dir),
        "Gear Lever staging needs a private state directory in your home."
    );
    secure_dir(&dir, true)?;
    ensure!(
        dir.metadata()?.mode() & 0o077 == 0,
        "Keep the Gear Lever staging directory private."
    );
    let available = rustix::fs::statvfs(&dir)?;
    let previous = plan
        .instance
        .identity
        .as_ref()
        .context("Missing previous image")?
        .size;
    ensure!(
        available.f_bavail.saturating_mul(available.f_frsize)
            > previous + plan.asset.size.saturating_mul(2) + 8 * 1024 * 1024,
        "Insufficient space for the Gear Lever transfer and backup."
    );
    Ok(())
}

pub(super) fn stage(paths: &Paths) -> Result<NamedTempFile> {
    let dir = folder(paths);
    secure_dir(&dir, false)?;
    Ok(tempfile::Builder::new()
        .prefix(".verity-")
        .suffix(".AppImage")
        .tempfile_in(dir)?)
}

pub(super) fn backup(paths: &Paths, instance: &linux::Instance) -> Result<PathBuf> {
    let before = instance.image.as_ref().context("Missing previous build")?;
    let mut original = regular(&instance.path)?;
    ensure!(
        Some(&Identity::from(&original.metadata()?)) == instance.identity.as_ref(),
        "Image changed before backup."
    );
    let hash = &before.target.sha256;
    let file = folder(paths).join(format!("{}-{hash}.AppImage", instance.app.slug()));
    if let Err(err) = file.symlink_metadata() {
        if err.kind() != std::io::ErrorKind::NotFound {
            return Err(err.into());
        }
        let mut temp = state::prepare(&file)?;
        let bytes = copy(
            &mut (&mut original).take(before.target.size + 1),
            temp.as_file_mut(),
        )?;
        ensure!(
            bytes == before.target.size && fingerprint(temp.as_file_mut())? == *hash,
            "Previous image did not pass verification."
        );
        temp.as_file().sync_all()?;
        temp.persist_noclobber(&file)?;
        sync_parent(&file)?;
    }
    verify_backup(&file, hash)?;
    Ok(file)
}

pub(super) fn verify_backup(path: &Path, hash: &str) -> Result<()> {
    let mut file = regular(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.uid() == uid()
            && meta.nlink() == 1
            && meta.mode() & 0o7777 == 0o600
            && fingerprint(&mut file)? == hash,
        "Cannot verify the previous image backup."
    );
    Ok(())
}

pub(super) fn apply(
    paths: &Paths,
    p: &Plan,
    file: NamedTempFile,
    partial: Partial,
    observe: impl FnOnce() -> Result<()>,
) -> Result<Option<PathBuf>> {
    let manager = p
        .instance
        .gear
        .as_ref()
        .context("Missing Gear Lever entry")?;
    ensure!(
        file.path().parent() == Some(folder(paths).as_path())
            && file.as_file().metadata()?.mode() & 0o7777 == 0o600,
        "Invalid staging location"
    );
    let prior = backup(paths, &p.instance)?;
    linux::check_plan(p)?;
    let result = (|| {
        manager.replace(paths, &p.instance, file.path(), &p.image)?;
        observe()?;
        partial.finish()?;
        Ok::<(), anyhow::Error>(())
    })();
    result.with_context(|| {
        format!(
            "Check the result in Gear Lever before retrying. Previous image saved at {}.",
            prior.display()
        )
    })?;
    Ok(Some(prior))
}
