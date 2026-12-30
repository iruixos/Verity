//! An approved Verity upgrade has an additional commit boundary. The desktop
//! verifies and stages the image, a short-lived helper waits for clean exit,
//! and the new GUI acknowledges a working event loop. No service, CLI install
//! mode, executable release notes or replayable approval file.
mod files;
mod process;
mod record;

use super::{Transaction, check_cancel, commit, guard, handoff};
use crate::{
    VERSION,
    catalog::App,
    coordination::{Policy, resume_time},
    github::{Record as Feed, Transport},
    linux::{self, Identity, Instance, Method, Platform},
    now,
    plan::{Plan, Planner},
    releases::Snapshot,
    state::{self, Paths, Preference, Settings},
    trust::{self, Proof},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::{Path, PathBuf},
};
use tempfile::TempPath;

pub(super) use files::staging;
pub(crate) use process::restored;
pub use process::{arrival, running_lock, supervise};
pub(crate) use record::{check_record, recover};

const APP: App = App::Verity;
const CHANGED: &str = "This Verity installation changed. Rescan and review the update again.";
const MANUAL: &str = "Update this copy through its original installation method.";
const CHOICES: &str = "Update settings changed. Review this release again.";

/// Only the exact executable from the current session is eligible. Other
/// copies remain visible, including native packages, even when byte-identical.
pub(crate) fn eligible(paths: &Paths, i: &Instance) -> Result<()> {
    ensure!(
        i.current_verity(paths),
        "Open this copy of Verity to update it."
    );
    ensure!(
        paths.portable.is_some(),
        "Use your package manager or original installer to update this Verity build."
    );
    ensure!(paths.attached(), CHANGED);
    if matches!(i.method, Method::GearLever | Method::GearRecord) && i.gear.is_none() {
        anyhow::bail!("{}", i.method.guidance());
    }
    ensure!(
        i.image.is_some(),
        "Cannot verify this running AppImage against a signed Verity release. Check again or use the original installer."
    );
    ensure!(
        i.restartable()
            && i.identity == paths.portable
            && i.build.as_ref() == Some(&APP.parse_version(VERSION, 1)?)
            && i.path == paths.executable
            && i.path.starts_with(&paths.home)
            && i.path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("AppImage")),
        MANUAL
    );
    files::location(paths, i)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Inventory {
    pub text: String,
    pub signature: String,
}
impl Inventory {
    pub(super) fn verify(&self, p: &Plan) -> Result<()> {
        let r = &p.snapshot.release;
        let sig = Proof {
            raw: String::new(),
            signature: self.signature.clone(),
        }
        .signature_bytes()?;
        trust::verify_inventory(APP, self.text.as_bytes(), &sig)?;
        r.companion(APP, "SHA256SUMS", 128 * 1024)?
            .check(self.text.len() as u64, &trust::sha256(self.text.as_bytes()))?;
        r.companion(APP, "SHA256SUMS.sig", 64)?
            .check(64, &trust::sha256(&sig))?;
        let sidecar = format!("{}.sha256", p.asset.name);
        for name in [
            &p.asset.name[..],
            &sidecar,
            trust::MANIFEST,
            trust::SIGNATURE,
        ] {
            ensure!(
                Some(trust::checksum(&self.text, name)?.as_str()) == r.asset(name)?.hash()?,
                "Signed inventory and release assets disagree."
            );
        }
        Ok(())
    }
}

// A receipt travels only on the socket pair connecting the two processes.
// It carries the approved inputs, not a destination or launch command.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ticket {
    snapshot: Snapshot,
    inventory: Inventory,
    checked: u64,
    preference: Preference,
    policy: Policy,
    before: Identity,
    digest: String,
    staged: Identity,
    name: String,
    extract: bool,
    launchers: Vec<PathBuf>,
    gear: Option<(String, PathBuf, String)>,
}
fn gear_receipt(i: &Instance) -> Option<(String, PathBuf, String)> {
    i.gear.as_ref().map(|e| {
        let (scope, launcher, hash) = e.receipt();
        (scope.into(), launcher.into(), hash.into())
    })
}
impl Ticket {
    fn staged_path(&self, paths: &Paths) -> Result<PathBuf> {
        files::staging(paths, self.gear.is_some(), &self.name)
    }
    fn choices(&self, paths: &Paths) -> Result<Settings> {
        let s = Settings::read(paths)?;
        ensure!(
            self.policy == Policy::read(paths, APP)?
                && resume_time(self.policy.pause_all, now()) == 0
                && resume_time(self.policy.pause_until, now()) == 0
                && s.apps[&APP] == self.preference,
            CHOICES
        );
        Ok(s)
    }
    // Reconstruct from the executable, local signed identities, current
    // ownership and policy. Never trust a serialized installation plan.
    fn review(&self, paths: &Paths) -> Result<Plan> {
        let settings = self.choices(paths)?;
        let index = linux::known_index(&state::load(&paths.receipt_file(), 4 * 1024 * 1024)?);
        let i = linux::discover(paths, &settings, &index, true)
            .into_iter()
            .find(|i| i.current_verity(paths))
            .context(CHANGED)?;
        eligible(paths, &i)?;
        ensure!(
            i.identity.as_ref() == Some(&self.before)
                && i.image
                    .as_ref()
                    .is_some_and(|old| old.target.sha256 == self.digest)
                && i.launchers == self.launchers
                && self.gear == gear_receipt(&i)
                && paths.extract_login == self.extract,
            CHANGED
        );
        let feed = Feed {
            checked: self.checked,
            previews: self.preference.previews,
            error: None,
            snapshot: Some(self.snapshot.clone()),
        };
        let host = Platform::current();
        let mut row = Planner {
            platform: &host,
            paths,
            interval: settings.interval,
            at: now(),
        }
        .row(&i, &self.preference, Some(&feed));
        ensure!(row.plans.len() == 1, "{}", row.reason);
        let p = row.plans.remove(0);
        self.inventory.verify(&p)?;
        check_record(paths, &p)?;
        files::preflight(paths, &p, false)?;
        files::verified(&self.staged_path(paths)?, &p.image, Some(&self.staged))?;
        Ok(p)
    }
}

/// Held until after the native event loop and all its windows and locks have
/// been destroyed. Dropping this without clean shutdown aborts the handoff.
pub struct Restart {
    supervisor: process::Prepared,
    staged: TempPath,
    partial: commit::Partial,
}
impl Restart {
    pub fn after_clean_exit(self) -> Result<()> {
        let name = self.staged.keep().map_err(|e| e.error)?;
        self.partial.transfer();
        if let Err(e) = self.supervisor.commit() {
            anyhow::bail!(
                "Verity did not restart. Verified download retained at {}. {e}",
                name.display()
            );
        }
        Ok(())
    }
}

impl<T: Transport> Transaction<'_, T> {
    pub(crate) fn prepare_restart(&mut self, p: &Plan) -> Result<Restart> {
        ensure!(
            p.app() == APP && self.local.writable,
            "Cannot prepare a Verity restart."
        );
        let paths = self.local.paths.clone();
        ensure!(
            Settings::read(&paths)?.apps[&APP] == self.local.settings.apps[&APP],
            CHOICES
        );
        let lock = guard(&paths)?;
        ensure!(
            !commit::pending(&paths),
            "A previous installation needs recovery."
        );
        check_cancel(self.cancel)?;
        self.notify(p, "Checking the running Verity AppImage", 0, true);
        p.validate_signed(now())?;
        eligible(&paths, &p.instance)?;
        check_record(&paths, p)?;
        files::preflight(&paths, p, true)?;
        if let Some(manager) = &p.instance.gear {
            manager.review_restart(&paths, &p.instance)?;
            handoff::space(&paths, p)?;
        }
        let fresh = self.github.refresh(APP, p.previews, true)?;
        ensure!(fresh == p.snapshot, "The release changed. Review it again.");
        self.confirm(p)?;
        self.local
            .remember(APP, fresh.proof.clone().context("Missing signature")?)?;
        let (file, partial, inventory) = self.fetch(p)?;
        check_cancel(self.cancel)?;
        self.notify(p, "Testing the verified Verity build", p.asset.size, true);
        let old = p.instance.identity.clone().context(CHANGED)?;
        let mode = if p.instance.gear.is_some() {
            0o700
        } else {
            old.mode
        };
        file.as_file()
            .set_permissions(std::fs::Permissions::from_mode(mode))?;
        file.as_file().sync_all()?;
        let staged = file.into_temp_path();
        state::sync_parent(&staged)?;
        let checked = files::verified(&staged, &p.image, None)?;
        process::probe(&staged, &checked, p, self.cancel)?;
        if p.instance.gear.is_some() {
            checked.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            checked.sync_all()?;
        }
        let ticket = Ticket {
            snapshot: fresh,
            inventory: inventory.context("Missing signed inventory")?,
            checked: self.github.cache.records[&APP].checked,
            preference: self.local.settings.apps[&APP].clone(),
            policy: self.local.policy(APP).clone(),
            before: old,
            digest: p
                .instance
                .image
                .as_ref()
                .context(CHANGED)?
                .target
                .sha256
                .clone(),
            staged: Identity::from(&checked.metadata()?),
            name: staged
                .file_name()
                .and_then(|n| n.to_str())
                .context(CHANGED)?
                .into(),
            extract: p.extract,
            launchers: p.instance.launchers.clone(),
            gear: gear_receipt(&p.instance),
        };
        ensure!(ticket.staged_path(&paths)? == *staged, CHANGED);
        ticket.choices(&paths)?;
        check_cancel(self.cancel)?;
        self.confirm(p)?;
        p.validate_signed(now())?;
        self.notify(
            p,
            "Preparing to close and reopen Verity",
            p.asset.size,
            true,
        );
        let supervisor = process::prepare(&paths, &ticket, lock)?;
        check_cancel(self.cancel)?;
        self.notify(p, "Restarting Verity", p.asset.size, false);
        Ok(Restart {
            supervisor,
            staged,
            partial,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventory_is_independently_signed_and_bound_to_every_companion() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../../../../tests/verity-0.1.1.json")).unwrap();
        let mut proof = Inventory {
            text: fixture["text"].as_str().unwrap().into(),
            signature: fixture["signature"].as_str().unwrap().into(),
        };
        let p = crate::plan::verified_pair();
        proof.verify(&p).unwrap();
        for ix in 0..p.snapshot.release.assets.len() {
            let mut q = p.clone();
            q.snapshot.release.assets[ix].digest = Some(format!("sha256:{}", "0".repeat(64)));
            assert!(proof.verify(&q).is_err(), "index {ix}");
        }
        proof.text.push(' ');
        assert!(proof.verify(&p).is_err());
        proof.text.pop();
        proof.signature = p.snapshot.proof.unwrap().signature;
        assert!(proof.verify(&crate::plan::verified_pair()).is_err());
    }

    #[test]
    fn native_and_other_copies_are_ineligible() {
        let home = tempfile::tempdir().unwrap();
        let mut paths = Paths::sandbox(home.path());
        let mut i = crate::plan::verified_pair().instance;
        assert!(eligible(&paths, &i).is_err());
        paths.portable = i.identity.clone();
        assert!(eligible(&paths, &i).is_err());
        i.method = Method::SelfMonitor;
        assert!(eligible(&paths, &i).is_err());
    }
}
