//! Review → lock → re-fetch → verify → exchange → observe. One user, one
//! transaction. Cancellation never interrupts an atomic filesystem commit.
mod commit;
mod handoff;
pub mod migration;
pub mod restart;
pub mod uninstall;
use crate::{
    catalog::App,
    github::{self, Github, Transport},
    linux::{self, Platform, discover, fingerprint},
    now,
    plan::{Plan, Planner},
    state::{self, HistoryEntry, Local, Paths, regular, secure_dir, uid},
    trust::{self, Index},
};
use anyhow::{Context, Result, ensure};
use rustix::fs::{OFlags, StatVfsMountFlags};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use tempfile::NamedTempFile;

#[derive(Clone, Debug)]
pub struct Progress {
    pub app: App,
    pub phase: &'static str,
    pub bytes: u64,
    pub total: u64,
    pub cancellable: bool,
}
pub struct Transaction<'a, T> {
    pub github: &'a mut Github<T>,
    pub local: &'a mut Local,
    pub index: &'a mut Index,
    pub platform: &'a Platform,
    pub cancel: &'a AtomicBool,
    pub emit: &'a dyn Fn(Progress),
    pub system: bool,
}
fn ownership(p: &Path) -> Result<()> {
    linux::check_ownership(p)
}
fn check_cancel(flag: &AtomicBool) -> Result<()> {
    ensure!(!flag.load(Ordering::Acquire), "Cancelled");
    Ok(())
}
fn guard(paths: &Paths) -> Result<File> {
    secure_dir(&paths.state, true)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
        .open(paths.state.join("install.lock"))?;
    let m = lock.metadata()?;
    ensure!(
        m.is_file() && m.nlink() == 1 && m.uid() == uid() && m.mode() & 0o077 == 0,
        "Unsafe transaction lock"
    );
    lock.try_lock().context("Another install is in progress")?;
    Ok(lock)
}
pub fn recover(paths: &Paths, index: &Index) -> Result<Option<App>> {
    if !commit::pending(paths) {
        return Ok(None);
    }
    let _lock = guard(paths)?;
    commit::recover(paths, index)
}
fn preflight(paths: &Paths, p: &Plan, lock: bool) -> Result<Option<File>> {
    let dest = &p.destination;
    let parent = dest.parent().context("Missing installation directory")?;
    secure_dir(parent, p.new_install())?;
    let space = rustix::fs::statvfs(parent)?;
    ensure!(
        !space
            .f_flag
            .intersects(StatVfsMountFlags::NOEXEC | StatVfsMountFlags::RDONLY),
        "Destination is read-only or disallows execution"
    );
    let remaining = if lock || p.instance.gear.is_some() {
        p.asset.size
    } else {
        0
    };
    ensure!(
        space.f_bavail.saturating_mul(space.f_frsize) > remaining + 8 * 1024 * 1024,
        "Insufficient free space"
    );
    linux::check_plan(p)?;
    if p.new_install() {
        ensure!(
            dest == &paths.managed(p.app()),
            "Invalid installation location"
        );
        for target in [dest.clone(), paths.launcher(p.app()), paths.icon(p.app())] {
            ownership(&target)?;
            ensure!(
                target
                    .symlink_metadata()
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
                "An installation, launcher or icon already exists. Review the location."
            );
        }
        paths.entry(p.app(), p.extract)?;
        if let Some(source) = p.migration() {
            return migration::check_source(paths, source, &p.image, lock).map(Some);
        }
        return Ok(None);
    }
    ensure!(
        p.instance.supports_update()
            && (dest == &paths.managed(p.app()) || dest.starts_with(&paths.home)),
        "Installation belongs to another manager"
    );
    if let Some(manager) = &p.instance.gear {
        ensure!(
            p.instance.method == linux::Method::GearLever,
            "Manager changed"
        );
        if lock {
            manager.check(paths, &p.instance)?;
            handoff::space(paths, p)?;
        }
    } else {
        ensure!(
            p.instance.method.replaceable(),
            "This installation needs its original manager."
        );
    }
    let id = p.instance.identity.as_ref().context("Unknown target")?;
    let file = regular(dest)?;
    let m = file.metadata()?;
    ensure!(
        m.nlink() == 1
            && m.uid() == uid()
            && m.mode() & 0o6022 == 0
            && linux::Identity::from(&m) == *id,
        "Target changed. Review again."
    );
    ownership(dest)?;
    if lock {
        file.try_lock().map_err(|e| match e {
            std::fs::TryLockError::WouldBlock => {
                anyhow::anyhow!("This AppImage is in use. Close the application and retry.")
            }
            std::fs::TryLockError::Error(e) => {
                anyhow::Error::new(e).context("Cannot lock this AppImage")
            }
        })?;
    }
    ensure!(
        !linux::running(id, p.app())?,
        "Close the running application and retry."
    );
    Ok(Some(file))
}
fn stream(
    mut input: impl Read,
    out: &mut File,
    expected: u64,
    hash: &str,
    cancel: &AtomicBool,
    progress: impl Fn(u64),
) -> Result<()> {
    let mut total = 0;
    let mut h = Sha256::new();
    let mut buffer = vec![0; 128 * 1024];
    let mut last = Instant::now();
    loop {
        check_cancel(cancel)?;
        let n = input
            .read(&mut buffer)
            .map_err(|_| anyhow::anyhow!("Download interrupted"))?;
        if n == 0 {
            break;
        }
        total += n as u64;
        ensure!(
            total <= expected && total <= trust::MAX_IMAGE,
            "Download exceeds the signed size"
        );
        out.write_all(&buffer[..n])?;
        h.update(&buffer[..n]);
        if last.elapsed() >= Duration::from_millis(100) || total == expected {
            progress(total);
            last = Instant::now();
        }
    }
    check_cancel(cancel)?;
    ensure!(total == expected, "Incomplete download");
    ensure!(
        trust::hex(&h.finalize()) == hash,
        "SHA-256 mismatch. Download discarded."
    );
    out.sync_all()?;
    Ok(())
}

impl<T: Transport> Transaction<'_, T> {
    fn notify(&self, p: &Plan, phase: &'static str, bytes: u64, cancellable: bool) {
        (self.emit)(Progress {
            app: p.app(),
            phase,
            bytes,
            total: p.asset.size,
            cancellable,
        });
    }
    fn confirm(&self, p: &Plan) -> Result<()> {
        let app = p.app();
        ensure!(
            self.local.settings.apps[&app]
                .track_only
                .as_ref()
                .is_none_or(|id| *id == p.instance.id())
                && !self.local.links.errors.contains(&app)
                && (p.selected()
                    || (!self.local.policy(app).held(&p.destination)
                        && (p.new_install() || self.local.resume_time(app, now()) == 0)))
                && self.local.settings.apps[&app].previews == p.previews
                && *self.local.policy(crate::catalog::App::Verity)
                    == crate::coordination::Policy::read(
                        &self.local.paths,
                        crate::catalog::App::Verity
                    )?
                && *self.local.policy(app)
                    == crate::coordination::Policy::read(&self.local.paths, app)?,
            "Update choices changed. Review this copy again."
        );
        let current = discover(
            &self.local.paths,
            &self.local.settings,
            self.index,
            self.system,
        );
        let found = current
            .iter()
            .find(|i| i.id() == p.source().id())
            .context("Installation changed. Review again.")?;
        ensure!(found == p.source(), "Installation changed. Review again.");
        let planner = Planner {
            paths: &self.local.paths,
            platform: self.platform,
            interval: self.local.interval(app),
            at: now(),
        };
        if p.migration().is_some() {
            let fresh = migration::plan(
                self.local,
                self.platform,
                &current,
                found,
                self.github.cache.records.get(&app),
            )?;
            ensure!(fresh == *p, "Migration changed. Review again.");
            return Ok(());
        }
        if p.selected() {
            ensure!(
                planner.specific(found, &p.snapshot, p.previews, &p.image)? == *p,
                "Selected version or edition changed. Review again."
            );
            return Ok(());
        }
        let row = planner.row(
            found,
            &self.local.settings.apps[&app],
            self.github.cache.records.get(&app),
        );
        ensure!(
            row.plans.contains(p),
            "Release, edition or installation changed. Review again."
        );
        Ok(())
    }
    fn fetch(
        &mut self,
        p: &Plan,
    ) -> Result<(NamedTempFile, commit::Partial, Option<restart::Inventory>)> {
        let mut inventory = None;
        let r = &p.snapshot.release;
        let signed_list = r.signed_list(p.app())?;
        for asset in &p.checksums {
            check_cancel(self.cancel)?;
            let bytes =
                github::small_asset(&mut self.github.client, p.app(), r, asset, 128 * 1024)?;
            if signed_list == Some(asset) {
                let proof = r.companion(p.app(), &format!("{}.sig", asset.name), 64)?;
                let signature =
                    github::small_asset(&mut self.github.client, p.app(), r, proof, 64)?;
                trust::verify_inventory(p.app(), &bytes, &signature)?;
                if p.app() == App::Verity {
                    let proof = restart::Inventory {
                        text: std::str::from_utf8(&bytes)?.into(),
                        signature: trust::hex(&signature),
                    };
                    proof.verify(p)?;
                    inventory = Some(proof);
                }
            }
            let sha = trust::checksum(std::str::from_utf8(&bytes)?, &p.asset.name)?;
            ensure!(
                sha == p.image.target.sha256,
                "Publisher and checksum file disagree"
            );
        }
        check_cancel(self.cancel)?;
        let mut temp = if p.instance.gear.is_some() {
            handoff::stage(&self.local.paths)?
        } else {
            state::prepare(&p.destination)?
        };
        let record = commit::Partial::begin(&self.local.paths, p, &temp)?;
        self.notify(p, "Downloading", 0, true);
        let reader = github::download(
            &mut self.github.client,
            p.app(),
            &r.tag_name,
            &p.asset,
            trust::MAX_IMAGE,
        )?;
        stream(
            reader,
            temp.as_file_mut(),
            p.asset.size,
            &p.image.target.sha256,
            self.cancel,
            |n| self.notify(p, "Downloading", n, true),
        )?;
        self.notify(
            p,
            if p.image.historical {
                "Verifying historical image and SHA-256"
            } else {
                "Verifying SHA-256 and image identity"
            },
            p.asset.size,
            true,
        );
        p.image.matches_header(temp.as_file_mut())?;
        ensure!(
            fingerprint(temp.as_file_mut())? == p.image.target.sha256,
            "Staged file failed verification"
        );
        Ok((temp, record, inventory))
    }
    fn run(&mut self, p: &Plan, entry: &mut HistoryEntry) -> Result<Option<PathBuf>> {
        ensure!(
            p.app() != App::Verity,
            "Self-updates require a confirmed restart."
        );
        ensure!(self.local.writable, "Cannot save the installation record");
        let _lock = guard(&self.local.paths)?;
        ensure!(
            !commit::pending(&self.local.paths),
            "A previous transaction needs recovery"
        );
        check_cancel(self.cancel)?;
        self.notify(p, "Rechecking release and installation", 0, true);
        p.validate_signed(now())?;
        let current = if p.selected() {
            self.github
                .by_tag(p.app(), &p.snapshot.release.tag_name, p.previews)?
        } else {
            self.github.refresh(p.app(), p.previews, true)?
        };
        ensure!(
            current == p.snapshot,
            "The release changed. Review the new release first."
        );
        self.confirm(p)?;
        let _original = preflight(&self.local.paths, p, true)?;
        let (file, partial, _) = self.fetch(p)?;
        check_cancel(self.cancel)?;
        if p.image.historical {
            ensure!(
                p.selected()
                    && !p.new_install()
                    && self.index.get(&p.image.target.sha256) == Some(&p.image),
                "Missing historical attestation"
            );
            entry.integrity="Signed historical list, GitHub assets, published checksum, length and SHA-256 verified".into();
        } else {
            entry.integrity = "Ed25519, SHA-256, length and embedded identity verified".into();
            let proof = p
                .snapshot
                .proof
                .clone()
                .context("Missing publisher signature")?;
            self.local.remember(p.app(), proof.clone())?;
            trust::add_proof(self.index, &proof, p.app())?;
        }
        self.confirm(p)?;
        preflight(&self.local.paths, p, false)?;
        p.validate_signed(now())?;
        check_cancel(self.cancel)?;
        let mode = p
            .instance
            .identity
            .as_ref()
            .map_or(0o700, |id| id.mode & 0o777);
        file.as_file().try_lock().context("Staging file in use")?;
        if p.instance.gear.is_none() {
            file.as_file()
                .set_permissions(fs::Permissions::from_mode(mode))?;
        }
        file.as_file().sync_all()?;
        let prior = p.instance.identity.as_ref().zip(
            p.instance
                .image
                .as_ref()
                .map(|img| img.target.sha256.as_str()),
        );
        ensure!(
            p.new_install() == prior.is_none(),
            "Missing previous image identity"
        );
        self.notify(p, "Installing", p.asset.size, false);
        let paths = &self.local.paths;
        let policy = self.local.policy(p.app()).clone();
        let coordination = policy.lock(paths)?;
        ensure!(
            p.selected() || !policy.held(&p.destination),
            "This copy is on hold."
        );
        ensure!(
            *self.local.policy(crate::catalog::App::Verity)
                == crate::coordination::Policy::read(paths, crate::catalog::App::Verity)?,
            "Global update choices changed."
        );
        check_cancel(self.cancel)?;
        let action = commit::Commit {
            app: p.app(),
            dest: &p.destination,
            digest: p.image.target.sha256.clone(),
            extract: p.extract,
            prior,
        };
        let mut observe = || {
            self.notify(p, "Re-detecting installation", p.asset.size, false);
            let installations = discover(paths, &self.local.settings, self.index, self.system);
            let found = installations
                .iter()
                .find(|i| i.app == p.app() && i.path == p.destination)
                .context("Installed image could not be found")?;
            ensure!(
                found.supports_update()
                    && found.image.as_ref() == Some(&p.image)
                    && if p.new_install() {
                        found.method == linux::Method::Managed
                    } else {
                        found.method == p.instance.method
                    },
                "Installed build differs from approval."
            );
            if let Some(source) = p.migration() {
                ensure!(
                    installations.contains(source),
                    "Original installation changed during migration."
                );
            }
            if p.new_install() {
                ensure!(
                    state::read_bytes(&paths.launcher(p.app()), 16384)?
                        == paths.entry(p.app(), p.extract)?.as_bytes()
                        && state::read_bytes(&paths.icon(p.app()), 16384)? == p.app().icon(),
                    "Desktop integration changed."
                );
            }
            // Returning from a preview to stable opts out of preview checks
            // in every linked client. Retain the lock across the exchange.
            let mut next = policy.clone();
            if p.selected() {
                next.set_hold(&p.destination, true);
            }
            if policy.linked
                && !p.image.build.preview()
                && (p.selected() || p.instance.build.as_ref().is_some_and(|v| v.preview()))
            {
                next.include_prereleases = false;
            }
            if next != policy {
                coordination.save(next)?;
            }
            entry.observed = Some(found.local_version());
            Ok(())
        };
        let result = if p.instance.method == linux::Method::GearLever {
            self.notify(
                p,
                "Verifying backup and handing off to Gear Lever",
                p.asset.size,
                false,
            );
            handoff::apply(paths, p, file, partial, &mut observe)
        } else {
            action.apply(paths, file, Some(partial), observe)
        };
        drop(coordination);
        self.local.links = crate::coordination::Links::read(paths);
        self.local.apply_channels();
        result
    }
    pub fn execute(&mut self, p: &Plan) -> HistoryEntry {
        let mut entry = history(p);
        match self.run(p, &mut entry) {
            Ok(backup) => {
                entry.outcome = if p.new_install() {
                    "Installed"
                } else if p.downgrade() {
                    "Downgraded"
                } else if p.selected() {
                    "Switched"
                } else {
                    "Updated"
                }
                .into();
                entry.message = backup
                    .map(|path| format!("Previous image retained at {}", path.display()))
                    .unwrap_or_else(|| {
                        "Created the user launcher and icon. Ready to launch.".into()
                    });
                if let Some(source) = p.migration() {
                    entry.message = format!(
                        "Verity’s copy uses the same settings. The previous {} copy remains at {}. Check the new copy and its login preferences before reviewing removal.",
                        source.method.label(),
                        source.path.display()
                    );
                }
                if p.selected() {
                    entry.message.push_str(
                        ". Version held. Resume updates in Verity to follow this channel.",
                    );
                }
            }
            Err(e) => {
                entry.outcome = if e.to_string() == "Cancelled" {
                    "Cancelled"
                } else {
                    "Failed"
                }
                .into();
                entry.message = format!("{e:#}").chars().take(600).collect();
            }
        }
        entry.at = now();
        entry
    }
}

pub fn history(p: &Plan) -> HistoryEntry {
    HistoryEntry {
        at: now(),
        app: p.app(),
        instance: p.destination.display().to_string(),
        method: if p.new_install() {
            "AppImage · Verity"
        } else {
            p.instance.method.label()
        }
        .into(),
        before: p.source().local_version(),
        target: p.image.build.label(),
        observed: None,
        integrity: "Not completed".into(),
        outcome: "Cancelled".into(),
        needs_review: false,
        message: "Cancelled before download.".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn streaming_limits_and_cancel() {
        let cancel = AtomicBool::new(false);
        let mut file = tempfile::tempfile().unwrap();
        let data = b"image";
        let h = trust::sha256(data);
        let write =
            |n, hash: &str, out: &mut File| stream(&data[..], out, n, hash, &cancel, |_| {});
        assert!(write(4, &h, &mut file).is_err());
        assert!(write(6, &h, &mut file).is_err());
        assert!(write(5, "bad", &mut file).is_err());
        assert!(write(5, &h, &mut file).is_ok());
        cancel.store(true, Ordering::Release);
        assert!(write(5, &h, &mut file).is_err());
    }
    #[test]
    fn transaction_exclusion() {
        let home = tempfile::tempdir().unwrap();
        let p = Paths::sandbox(home.path());
        let first = guard(&p).unwrap();
        assert!(guard(&p).is_err());
        drop(first);
        assert!(guard(&p).is_ok());
    }
}
