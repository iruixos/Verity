//! Per-path evidence for interrupted restarts and failed trials. A record
//! never grants permission to launch, exchange, or reinstall an image.
use super::{
    APP, CHANGED, Identity, Paths, Plan, Ticket, files, handoff, linux, now, state, trust,
};
use crate::{catalog::Build, state::History};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Attempt {
    prior: String,
    target: String,
    name: String,
    gear: bool,
    staged: Identity,
    original: Identity,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Backup {
    name: String,
    hash: String,
    id: Identity,
    gear: bool,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct State {
    pending: Option<Attempt>,
    backup: Option<Backup>,
    highest: Option<(Build, String)>,
    failed: Option<String>,
}

fn path(paths: &Paths) -> PathBuf {
    let id = trust::sha256(paths.executable.as_os_str().as_encoded_bytes());
    paths.state.join(format!("restart-v1-{id}.json"))
}

impl State {
    fn read(paths: &Paths) -> Result<Self> {
        let saved: Self =
            state::load(&path(paths), 16384).context("The restart record needs manual review.")?;
        ensure!(
            saved.failed.as_deref().is_none_or(trust::valid_hash)
                && saved
                    .highest
                    .as_ref()
                    .is_none_or(|(_, hash)| trust::valid_hash(hash)),
            "Invalid Verity update history."
        );
        Ok(saved)
    }

    fn authorize(&self, build: &Build, hash: &str) -> Result<()> {
        ensure!(
            self.pending.is_none(),
            "A previous Verity restart needs review."
        );
        ensure!(
            self.failed.as_deref() != Some(hash),
            "This build failed to start. Wait for a newer release or update manually."
        );
        if let Some((highest, prior)) = &self.highest {
            ensure!(
                build.compare(highest).is_gt() || (build == highest && hash == prior),
                "This release conflicts with a previously verified Verity update."
            );
        }
        Ok(())
    }
}

pub(crate) fn check_record(paths: &Paths, p: &Plan) -> Result<()> {
    State::read(paths)?.authorize(&p.image.build, &p.image.target.sha256)
}

pub(super) fn begin(paths: &Paths, t: &Ticket, p: &Plan) -> Result<()> {
    let mut saved = State::read(paths)?;
    saved.authorize(&p.image.build, &p.image.target.sha256)?;
    saved.pending = Some(Attempt {
        prior: t.digest.clone(),
        target: p.image.target.sha256.clone(),
        gear: t.gear.is_some(),
        name: t.name.clone(),
        staged: t.staged.clone(),
        original: t.before.clone(),
    });
    state::store(&path(paths), &saved)
}

fn backup_path(paths: &Paths, gear: bool, name: &str, digest: &str) -> Result<PathBuf> {
    ensure!(trust::valid_hash(digest), CHANGED);
    if gear {
        Ok(handoff::folder(paths).join(format!("verity-{digest}.AppImage")))
    } else {
        files::staging(paths, false, name)
    }
}

fn retire(paths: &Paths, previous: Backup, current: &std::path::Path) -> Result<()> {
    let old = backup_path(paths, previous.gear, &previous.name, &previous.hash)?;
    if old == current || old == paths.executable || !old.try_exists()? {
        return Ok(());
    }
    let index = linux::known_index(&state::load(&paths.receipt_file(), 4 * 1024 * 1024)?);
    let image = index.get(&previous.hash).context(CHANGED)?;
    files::verified(&old, image, Some(&previous.id))?;
    handoff::verify_backup(&old, &previous.hash)?;
    files::discard(&old, &previous.id, &previous.hash)
}

// Complete only after the new Qt event loop has proved its actual digest.
fn finish(paths: &Paths, saved: &mut State, a: &Attempt, target: &trust::Image) -> Result<String> {
    ensure!(a.target == target.target.sha256, CHANGED);
    let old = backup_path(paths, a.gear, &a.name, &a.prior)?;
    handoff::verify_backup(&old, &a.prior)?;
    let meta = old.symlink_metadata()?;
    ensure!(a.gear || a.original.matches(&meta), CHANGED);
    let previous = saved.backup.replace(Backup {
        name: a.name.clone(),
        hash: a.prior.clone(),
        gear: a.gear,
        id: Identity::from(&meta),
    });
    saved.pending = None;
    saved.failed = None;
    saved.highest = Some((target.build.clone(), a.target.clone()));
    state::store(&path(paths), saved)?;
    let mut message = format!(
        "Verity restarted successfully. Previous AppImage saved at {}.",
        old.display()
    );
    if let Some(prior) = previous
        && retire(paths, prior, &old).is_err()
    {
        message.push_str(" An older backup was left untouched for review.");
    }
    Ok(message)
}

fn append(paths: &Paths, entry: state::HistoryEntry) -> Result<()> {
    let mut history: History = state::load(&paths.history(), 2 * 1024 * 1024)?;
    history.record(entry);
    state::store(&paths.history(), &history)
}

pub(super) fn success(paths: &Paths, p: &Plan) -> Result<()> {
    let mut saved = State::read(paths)?;
    let a = saved.pending.clone().context(CHANGED)?;
    let mut result = super::super::history(p);
    result.message = finish(paths, &mut saved, &a, &p.image)?;
    result.integrity =
        "Both Ed25519 signatures, GitHub SHA-256, size, build identity and GUI startup verified"
            .into();
    result.outcome = "Updated".into();
    result.observed = Some(p.image.build.label());
    if a.gear {
        let _ = files::discard(&files::staging(paths, true, &a.name)?, &a.staged, &a.target);
    }
    append(paths, result)
}

pub(super) fn failure(
    paths: &Paths,
    p: &Plan,
    message: &str,
    restored: bool,
    failed_trial: bool,
) -> Result<()> {
    let mut saved = State::read(paths)?;
    if restored {
        if failed_trial {
            saved.failed = Some(p.image.target.sha256.clone());
        }
        saved.pending = None;
        state::store(&path(paths), &saved)?;
    }
    let mut entry = super::super::history(p);
    entry.message = message.chars().take(1200).collect();
    entry.integrity = "Verified signed update. Restart did not complete.".into();
    entry.observed = restored.then(|| p.instance.local_version());
    entry.outcome = "Failed".into();
    append(paths, entry)
}

/// Never replay an interrupted approval. A later manual launch may confirm
/// the installed digest, or discard an uncommitted download by exact inode.
pub(crate) fn recover(paths: &Paths, index: &trust::Index) -> Result<Option<String>> {
    if paths.portable.is_none() || !path(paths).try_exists()? {
        return Ok(None);
    }
    if State::read(paths)?.pending.is_none() {
        return Ok(None);
    }
    let _lock = super::guard(paths)?;
    // Re-read with the guard. A successful helper may have committed in
    // the interval between the initial probe and acquiring this lock.
    let mut saved = State::read(paths)?;
    let Some(a) = saved.pending.clone() else {
        return Ok(None);
    };
    paths.verify_current_image()?;
    let prior = index.get(&a.prior).context(CHANGED)?;
    let target = index.get(&a.target).context(CHANGED)?;
    ensure!(
        prior.app == APP && target.app == APP && target.build.compare(&prior.build).is_gt(),
        CHANGED
    );
    let current = linux::fingerprint(&mut state::regular(&paths.executable)?)?;
    let temp = files::staging(paths, a.gear, &a.name)?;
    let (observed, message) = if current == a.target {
        files::verified(&paths.executable, target, paths.portable.as_ref())?;
        ensure!(
            a.gear || a.staged.matches(&paths.executable.symlink_metadata()?),
            CHANGED
        );
        // A power cut can happen immediately after the atomic exchange,
        // before the prior executable has been made private. Recognise
        // only the exact old inode and verified bytes from this attempt.
        if !a.gear {
            let backup = files::verified(&temp, prior, None)?;
            let meta = backup.metadata()?;
            use std::os::unix::fs::{MetadataExt, PermissionsExt};
            ensure!(a.original.matches(&meta), CHANGED);
            if meta.mode() & 0o7777 != 0o600 {
                ensure!(meta.mode() & 0o7777 == a.original.mode, CHANGED);
                backup.try_lock()?;
                backup.set_permissions(std::fs::Permissions::from_mode(0o600))?;
                backup.sync_all()?;
            }
        }
        let message = finish(paths, &mut saved, &a, target)?;
        if a.gear {
            let _ = files::discard(&temp, &a.staged, &a.target);
        }
        (target, message)
    } else {
        ensure!(
            current == a.prior
                && (a.gear || a.original.matches(&paths.executable.symlink_metadata()?)),
            CHANGED
        );
        files::verified(&paths.executable, prior, paths.portable.as_ref())?;
        if temp.try_exists()? {
            let staged = files::verified(&temp, target, None)?;
            staged.try_lock()?;
            files::discard(&temp, &a.staged, &a.target)?;
        }
        saved.pending = None;
        state::store(&path(paths), &saved)?;
        (prior, "The previous Verity update was interrupted. The original AppImage is running. Review the update again.".into())
    };
    append(
        paths,
        state::HistoryEntry {
            at: now(),
            app: APP,
            instance: paths.executable.display().to_string(),
            method: if a.gear {
                "Gear Lever"
            } else {
                "Standalone AppImage"
            }
            .into(),
            before: prior.build.label(),
            target: target.build.label(),
            observed: Some(observed.build.label()),
            integrity: "Rechecked signed identity on manual launch".into(),
            outcome: "Recovered".into(),
            needs_review: false,
            message: message.clone(),
        },
    )?;
    Ok(Some(message))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_artifact_and_regressive_or_retagged_release_stay_blocked() {
        let mut s = State::default();
        let a = APP.parse_version("0.1.0", 1).unwrap();
        let b = APP.parse_version("0.1.1", 1).unwrap();
        let c = APP.parse_version("0.1.2", 1).unwrap();
        let h = "a".repeat(64);
        let changed = "b".repeat(64);
        s.highest = Some((b.clone(), h.clone()));
        assert!(s.authorize(&a, &h).is_err());
        assert!(s.authorize(&b, &changed).is_err());
        assert!(s.authorize(&b, &h).is_ok());
        s.failed = Some(h.clone());
        assert!(s.authorize(&b, &h).is_err());
        s.authorize(&c, &changed).unwrap();
    }
    #[test]
    fn restart_tracking_is_per_path_and_strictly_parsed() {
        let home = tempfile::tempdir().unwrap();
        let mut paths = Paths::sandbox(home.path());
        state::store(&path(&paths), &serde_json::json!({"command":"unexpected"})).unwrap();
        assert!(State::read(&paths).is_err());
        state::store(&path(&paths), &serde_json::json!({"failed":"untrusted"})).unwrap();
        assert!(State::read(&paths).is_err());
        paths.executable = home.path().join("other.AppImage");
        assert!(State::read(&paths).unwrap().failed.is_none());
    }
}

#[cfg(test)]
mod interruption {
    use super::*;
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    use std::{fs, os::unix::fs::PermissionsExt};

    // No executable is run in this test. Use small stand-ins carrying the
    // same marker layout as the authenticated pair, then pin both digests.
    fn file(path: &std::path::Path, mut image: trust::Image) -> trust::Image {
        let mut bytes = vec![0u8; 1024];
        bytes[..6].copy_from_slice(b"\x7fELF\x02\x01");
        bytes[8..11].copy_from_slice(b"AI\x02");
        bytes[18] = 62;
        bytes.extend(&image.marker);
        image.target.size = bytes.len() as u64;
        image.target.sha256 = trust::sha256(&bytes);
        state::create_file(path, &bytes, 0o700).unwrap();
        image
    }
    #[test]
    fn interruption_reconciles_only_the_exact_pair_and_does_not_replay() {
        for (swapped, changed) in [(false, false), (true, false), (false, true), (true, true)] {
            let tmp = tempfile::tempdir().unwrap();
            let mut paths = Paths::sandbox(tmp.path());
            paths.executable = tmp.path().join("Verity.AppImage");
            let temp = tmp.path().join(".verity-abcdef");
            let p = crate::plan::verified_pair();
            let prior = file(&paths.executable, p.instance.image.unwrap());
            let target = file(&temp, p.image);
            let id = |p: &std::path::Path| Identity::from(&p.symlink_metadata().unwrap());
            let pending = Attempt {
                prior: prior.target.sha256.clone(),
                target: target.target.sha256.clone(),
                name: ".verity-abcdef".into(),
                gear: false,
                staged: id(&temp),
                original: id(&paths.executable),
            };
            let index = [
                (pending.prior.clone(), prior),
                (pending.target.clone(), target),
            ]
            .into();
            state::store(
                &path(&paths),
                &State {
                    pending: Some(pending),
                    ..Default::default()
                },
            )
            .unwrap();
            if swapped {
                renameat_with(CWD, &paths.executable, CWD, &temp, RenameFlags::EXCHANGE).unwrap();
            }
            paths.portable = Some(id(&paths.executable));
            if changed {
                fs::rename(&temp, tmp.path().join("saved")).unwrap();
                fs::write(&temp, b"unrelated file").unwrap();
                assert!(recover(&paths, &index).is_err());
                assert_eq!(fs::read(&temp).unwrap(), b"unrelated file");
                assert!(State::read(&paths).unwrap().pending.is_some());
                continue;
            }
            let answer = recover(&paths, &index).unwrap().unwrap();
            assert_eq!(answer.contains("restarted successfully"), swapped);
            assert_eq!(id(&paths.executable), paths.portable.clone().unwrap());
            assert_eq!(temp.exists(), swapped);
            if swapped {
                assert_eq!(
                    temp.metadata().unwrap().permissions().mode() & 0o7777,
                    0o600
                );
            }
            assert!(recover(&paths, &index).unwrap().is_none());
            let history: History = state::load(&paths.history(), 2 * 1024 * 1024).unwrap();
            assert_eq!(history.entries.len(), 1);
            assert_eq!(history.entries[0].outcome, "Recovered");
            assert!(State::read(&paths).unwrap().pending.is_none());
        }
    }
}
