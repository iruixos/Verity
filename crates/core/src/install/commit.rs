//! The only module that publishes staged files. No in-place writes. Exchange
//! leaves the previous inode at the private staging name, including on crash.
use crate::{
    catalog::App,
    linux::{Identity, fingerprint},
    state::{self, Paths, regular, secure_dir, sync_parent, uid},
    trust::{self, Index},
};
use anyhow::{Context, Result, bail, ensure};
use rustix::fs::{CWD, RenameFlags, renameat_with};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::Write,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
struct Change {
    destination: PathBuf,
    temporary: PathBuf,
    dev: u64,
    ino: u64,
    hash: String,
}
impl Change {
    fn from_file(dest: &Path, temp: &NamedTempFile, hash: String) -> Result<Self> {
        let meta = temp.as_file().metadata()?;
        Ok(Self {
            destination: dest.to_owned(),
            temporary: temp.path().to_owned(),
            dev: meta.dev(),
            ino: meta.ino(),
            hash,
        })
    }
    fn ours(&self, path: &Path) -> Result<bool> {
        match path.symlink_metadata() {
            Ok(m) => Ok(m.is_file()
                && m.nlink() == 1
                && m.uid() == uid()
                && m.dev() == self.dev
                && m.ino() == self.ino),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.into()),
        }
    }
    fn check_dir(&self) -> Result<()> {
        let dir = self
            .destination
            .parent()
            .context("Invalid installation directory")?;
        secure_dir(dir, false)?;
        ensure!(
            state::valid_path(&self.destination)
                && state::valid_path(&self.temporary)
                && self.temporary != self.destination,
            "Unexpected target"
        );
        ensure!(
            self.temporary.parent() == Some(dir)
                && self
                    .temporary
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with(".verity-")),
            "Unexpected backup path"
        );
        Ok(())
    }
    fn remove_ours(&self, path: &Path) -> Result<()> {
        ensure!(
            self.ours(path)? && fingerprint(&mut regular(path)?)? == self.hash,
            "Installed files changed. Manual recovery required."
        );
        fs::remove_file(path)?;
        sync_parent(path)
    }
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct Journal {
    app: App,
    parts: Vec<Change>,
    prior: Option<Backup>,
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct Backup {
    hash: String,
    dev: u64,
    ino: u64,
    mode: u32,
}

impl Backup {
    fn check(&self, path: &Path) -> Result<()> {
        let mut file = regular(path)?;
        let m = file.metadata()?;
        ensure!(
            m.nlink() == 1
                && m.uid() == uid()
                && m.dev() == self.dev
                && m.ino() == self.ino
                && self.mode == m.mode() & 0o7777
                && self.mode & 0o6022 == 0
                && fingerprint(&mut file)? == self.hash,
            "The previous file changed. Both files have been preserved for manual recovery."
        );
        Ok(())
    }
}

fn journal(paths: &Paths) -> PathBuf {
    paths.state.join("pending-v1.json")
}
fn clear(paths: &Paths) -> Result<()> {
    let path = journal(paths);
    fs::remove_file(&path)?;
    sync_parent(&path)
}
fn download_record(paths: &Paths) -> PathBuf {
    paths.state.join("download-v1.json")
}
fn present(path: &Path) -> bool {
    !path
        .symlink_metadata()
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}
pub fn pending(paths: &Paths) -> bool {
    present(&journal(paths)) || present(&download_record(paths))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Download {
    app: App,
    file: Change,
}

/// Pin the partial file's identity before reading remote bytes. Never glob
/// for leftovers, or remove one just because its name matches a prefix.
pub(super) struct Partial(Option<PathBuf>);
impl Partial {
    pub(super) fn begin(
        paths: &Paths,
        plan: &crate::plan::Plan,
        temp: &NamedTempFile,
    ) -> Result<Self> {
        let record = Download {
            app: plan.app(),
            file: Change::from_file(
                &if plan.instance.gear.is_some() {
                    super::handoff::folder(paths).join(&plan.asset.name)
                } else {
                    plan.destination.clone()
                },
                temp,
                plan.image.target.sha256.clone(),
            )?,
        };
        let path = download_record(paths);
        state::create_file(&path, &serde_json::to_vec(&record)?, 0o600)?;
        Ok(Self(Some(path)))
    }
    // A helper will take responsibility after clean desktop exit. Preserve
    // the partial journal until its restart record is durably on disk.
    pub(super) fn transfer(mut self) {
        self.0.take();
    }
    pub(super) fn finish(mut self) -> Result<()> {
        let path = self.0.take().context("Missing download record")?;
        fs::remove_file(&path)?;
        sync_parent(&path)
    }
}
impl Drop for Partial {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = fs::remove_file(path);
        }
    }
}

pub(super) fn accept_restart(paths: &Paths, plan: &crate::plan::Plan, temp: &Path) -> Result<()> {
    let path = download_record(paths);
    let record: Download = serde_json::from_slice(&state::read_state(&path, 64 * 1024)?)?;
    let file = record.file;
    file.check_dir()?;
    let target = if plan.instance.gear.is_some() {
        super::handoff::folder(paths).join(&plan.asset.name)
    } else {
        paths.executable.clone()
    };
    ensure!(
        record.app == App::Verity
            && plan.app() == App::Verity
            && file.hash == plan.image.target.sha256
            && file.destination == target
            && file.temporary == temp
            && file.ours(temp)?,
        "The Verity download record has changed."
    );
    Partial(Some(path)).finish()
}

fn recover_partial(paths: &Paths, index: &Index) -> Result<Option<App>> {
    let path = download_record(paths);
    if !present(&path) {
        return Ok(None);
    }
    let record: Download = serde_json::from_slice(&state::read_state(&path, 64 * 1024)?)?;
    let c = record.file;
    c.check_dir()?;
    ensure!(
        (record.app != App::Verity
            || c.destination == paths.executable && paths.portable.is_some()
            || c.destination.parent() == Some(super::handoff::folder(paths).as_path()))
            && index
                .get(&c.hash)
                .is_some_and(|image| image.app == record.app)
            && (c.destination == paths.managed(record.app)
                || c.destination.starts_with(&paths.home)),
        "Unknown interrupted download"
    );
    if record.app == App::Verity {
        let name = c
            .temporary
            .file_name()
            .and_then(|n| n.to_str())
            .context("Invalid download name")?;
        let gear = c.destination.parent() == Some(super::handoff::folder(paths).as_path());
        ensure!(
            c.temporary == super::restart::staging(paths, gear, name)?
                && (!gear
                    || c.destination.file_name().and_then(|n| n.to_str())
                        == Some(&index[&c.hash].target.name)),
            "Interrupted Verity download is outside its staging area."
        );
    }
    if present(&c.temporary) {
        let mut file = regular(&c.temporary)?;
        file.try_lock()
            .context("Another process has this file open")?;
        let meta = file.metadata()?;
        ensure!(
            c.ours(&c.temporary)?
                && meta.len() <= index[&c.hash].target.size
                && (meta.mode() & 0o7777 == 0o600 || fingerprint(&mut file)? == c.hash),
            "Partial file identity changed. Keep it for manual recovery."
        );
        fs::remove_file(&c.temporary)?;
        sync_parent(&c.temporary)?;
    }
    fs::remove_file(&path)?;
    sync_parent(&path)?;
    Ok(Some(record.app))
}

impl Journal {
    fn rollback(&self, paths: &Paths) -> Result<()> {
        if let Some(prior) = &self.prior {
            let c = &self.parts[0];
            c.check_dir()?;
            if c.ours(&c.destination)? {
                prior.check(&c.temporary)?;
                ensure!(
                    fingerprint(&mut regular(&c.destination)?)? == c.hash,
                    "Unexpected image bytes. Both files preserved."
                );
                renameat_with(
                    CWD,
                    &c.destination,
                    CWD,
                    &c.temporary,
                    RenameFlags::EXCHANGE,
                )?;
                sync_parent(&c.destination)?;
            }
            prior.check(&c.destination)?;
            if c.ours(&c.temporary)? {
                c.remove_ours(&c.temporary)?;
            }
        } else {
            for c in self.parts.iter().rev() {
                c.check_dir()?;
                // A collision may belong to a different application or user.
                if c.ours(&c.destination)? {
                    c.remove_ours(&c.destination)?;
                }
                if c.ours(&c.temporary)? {
                    c.remove_ours(&c.temporary)?;
                }
            }
        }
        clear(paths)
    }
}

/// Treat an interrupted commit as unconfirmed. Roll back only a complete
/// identifiable pair, or files whose exact inode *and* digest we recorded.
pub fn recover(paths: &Paths, index: &Index) -> Result<Option<App>> {
    if !present(&journal(paths)) {
        return recover_partial(paths, index);
    }
    let raw = state::read_state(&journal(paths), 64 * 1024)?;
    let j: Journal = serde_json::from_slice(&raw)?;
    ensure!(j.app != App::Verity, "Invalid recovery record");
    let image = j.parts.first().context("Missing recovery target")?;
    ensure!(
        index.get(&image.hash).is_some_and(|im| im.app == j.app),
        "Unknown recovery build"
    );
    let mut locks = vec![];
    for c in &j.parts {
        c.check_dir()?;
    }
    if let Some(ref previous) = j.prior {
        let next = &index[&image.hash];
        ensure!(
            j.parts.len() == 1
                && index.get(&previous.hash).is_some_and(|im| im.app == j.app
                    && im.target.edition == next.target.edition
                    && next.build.compare(&im.build).is_gt())
                && (image.destination.starts_with(&paths.home)
                    || image.destination == paths.managed(j.app)),
            "Invalid recovery path"
        );
        super::ownership(&image.destination)?;
        for p in [&image.destination, &image.temporary] {
            if p.exists() {
                let file = regular(p)?;
                file.try_lock()
                    .context("Close the application before recovery")?;
                locks.push(file);
            }
        }
    } else {
        ensure!(
            j.parts.len() == 3
                && image.destination == paths.managed(j.app)
                && j.parts[1].destination == paths.icon(j.app)
                && j.parts[2].destination == paths.launcher(j.app)
                && j.parts[1].hash == trust::sha256(j.app.icon())
                && [true, false].iter().any(|b| paths
                    .entry(j.app, *b)
                    .is_ok_and(|e| trust::sha256(e.as_bytes()) == j.parts[2].hash)),
            "Invalid integration recovery record"
        );
        if image.ours(&image.destination)? {
            let file = regular(&image.destination)?;
            file.try_lock()
                .context("Close the application before recovery")?;
            locks.push(file);
        }
    }
    j.rollback(paths)?;
    recover_partial(paths, index)?;
    Ok(Some(j.app))
}

fn integration(path: &Path, content: &[u8]) -> Result<(NamedTempFile, Change)> {
    let mut temp = state::prepare(path)?;
    temp.write_all(content)?;
    temp.as_file()
        .set_permissions(fs::Permissions::from_mode(0o644))?;
    temp.as_file().sync_all()?;
    let change = Change::from_file(path, &temp, trust::sha256(content))?;
    Ok((temp, change))
}

pub(super) struct Commit<'a> {
    pub app: App,
    pub dest: &'a Path,
    pub digest: String,
    pub extract: bool,
    pub prior: Option<(&'a Identity, &'a str)>,
}
impl Commit<'_> {
    pub fn apply(
        &self,
        paths: &Paths,
        staged: NamedTempFile,
        partial: Option<Partial>,
        observe: impl FnOnce() -> Result<()>,
    ) -> Result<Option<PathBuf>> {
        ensure!(
            !present(&journal(paths)),
            "Another installation needs recovery."
        );
        let prior = self.prior.map(|(id, hash)| Backup {
            hash: hash.to_owned(),
            dev: id.dev,
            ino: id.ino,
            mode: id.mode,
        });
        let mut j = Journal {
            app: self.app,
            prior,
            parts: vec![Change::from_file(self.dest, &staged, self.digest.clone())?],
        };
        let mut files = vec![staged];
        if self.prior.is_none() {
            ensure!(
                self.dest == paths.managed(self.app),
                "Invalid new installation target"
            );
            for (path, bytes) in [
                (paths.icon(self.app), self.app.icon()),
                (
                    paths.launcher(self.app),
                    paths.entry(self.app, self.extract)?.as_bytes(),
                ),
            ] {
                let (f, c) = integration(&path, bytes)?;
                j.parts.push(c);
                files.push(f);
            }
        }
        for c in &j.parts {
            c.check_dir()?;
            sync_parent(&c.temporary)?;
        }
        state::create_file(&journal(paths), &serde_json::to_vec(&j)?, 0o600)?;
        // Disarm tempfile cleanup before a swap can put the prior version
        // at this name. Never drop a TempPath holding a recoverable copy.
        let mut handles: Vec<File> = vec![];
        let apply = || -> Result<()> {
            if let Some(p) = partial {
                p.finish()?;
            }
            for f in files {
                handles.push(f.keep().map_err(|e| e.error)?.0);
            }
            for c in &j.parts {
                ensure!(c.ours(&c.temporary)?, "Staged image was replaced.");
                c.check_dir()?;
                if let Some((expected, _)) = self.prior {
                    ensure!(
                        Identity::from(&c.destination.symlink_metadata()?) == *expected,
                        "Target changed before commit."
                    );
                    renameat_with(
                        CWD,
                        &c.temporary,
                        CWD,
                        &c.destination,
                        RenameFlags::EXCHANGE,
                    )?;
                    ensure!(
                        expected.matches(&c.temporary.symlink_metadata()?),
                        "Backup identity changed."
                    );
                } else {
                    renameat_with(
                        CWD,
                        &c.temporary,
                        CWD,
                        &c.destination,
                        RenameFlags::NOREPLACE,
                    )
                    .context("Destination already exists or filesystem cannot safely install")?;
                }
                sync_parent(&c.destination)?;
                ensure!(
                    c.ours(&c.destination)?,
                    "Destination changed while installing."
                );
            }
            observe()?;
            clear(paths)
        };
        if let Err(error) = apply() {
            if j.rollback(paths).is_err() {
                bail!(
                    "Recovery required. Keep the image and its .verity- backup. Check the pending record in Verity’s state directory."
                );
            }
            return Err(error.context("Commit failed. Previous state restored."));
        }
        Ok(self.prior.map(|_| j.parts[0].temporary.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn temp(p: &Path, b: &[u8]) -> NamedTempFile {
        let mut f = state::prepare(p).unwrap();
        f.write_all(b).unwrap();
        f
    }
    #[test]
    fn no_clobber_even_late_collision() {
        let tmp = tempfile::tempdir().unwrap();
        let p = Paths::sandbox(tmp.path());
        let app = App::DiskLens;
        let dest = p.managed(app);
        let f = temp(&dest, b"new");
        state::create_file(&p.launcher(app), b"not ours", 0o600).unwrap();
        let c = Commit {
            app,
            dest: &dest,
            digest: trust::sha256(b"new"),
            extract: false,
            prior: None,
        };
        assert!(c.apply(&p, f, None, || Ok(())).is_err());
        assert!(!dest.exists());
        assert!(!p.icon(app).exists());
        assert_eq!(fs::read(p.launcher(app)).unwrap(), b"not ours");
        assert!(!pending(&p));
        let f = temp(&dest, b"new");
        std::os::unix::fs::symlink("missing", &dest).unwrap();
        assert!(c.apply(&p, f, None, || Ok(())).is_err());
        assert!(dest.is_symlink());
    }
    #[test]
    fn exchange_and_recovery() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Paths::sandbox(tmp.path());
        let d = paths.managed(App::DiskLens);
        state::create_file(&d, b"original", 0o700).unwrap();
        let old = trust::sha256(b"original");
        for fail in [true, false] {
            let id = Identity::from(&d.metadata().unwrap());
            let c = Commit {
                app: App::DiskLens,
                dest: &d,
                digest: trust::sha256(b"new"),
                extract: false,
                prior: Some((&id, &old)),
            };
            let result = c.apply(&paths, temp(&d, b"new"), None, || {
                assert_eq!(fs::read(&d)?, b"new");
                ensure!(!fail, "forced post-check failure");
                Ok(())
            });
            if fail {
                assert!(result.is_err());
                assert_eq!(fs::read(&d).unwrap(), b"original");
            } else {
                assert_eq!(fs::read(&d).unwrap(), b"new");
                assert_eq!(fs::read(result.unwrap().unwrap()).unwrap(), b"original");
            }
            assert!(!pending(&paths));
        }
    }
    // Construct a deterministic index without depending on time or network.
    fn test_index() -> Index {
        let mut map = Index::new();
        for (version, bytes) in [("1.0.0", "old"), ("1.1.0", "new")] {
            let key = trust::sha256(bytes.as_bytes());
            map.insert(
                key.clone(),
                trust::Image {
                    app: App::LinkWatch,
                    build: App::LinkWatch.parse_version(version, 1).unwrap(),
                    marker: Vec::new(),
                    historical: false,
                    target: trust::Target {
                        name: "fixture".into(),
                        edition: "x86_64".into(),
                        sha256: key,
                        size: 3,
                        revision: 1,
                    },
                },
            );
        }
        map
    }
    #[test]
    fn interrupted_download_removes_only_the_recorded_partial() {
        for swap in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let paths = Paths::sandbox(tmp.path());
            let app = App::LinkWatch;
            let dest = paths.managed(app);
            let f = temp(&dest, b"ne");
            let file = Change::from_file(&dest, &f, trust::sha256(b"new")).unwrap();
            let record = Download { app, file };
            let (handle, path) = f.keep().unwrap();
            let other = temp(&dest, b"x");
            state::store(&download_record(&paths), &record).unwrap();
            if swap {
                // Keep the original inode referenced to prevent immediate reuse.
                fs::remove_file(&path).unwrap();
                state::create_file(&path, b"xx", 0o600).unwrap();
                assert!(recover(&paths, &test_index()).is_err());
                assert_eq!(fs::read(&path).unwrap(), b"xx");
                assert!(pending(&paths));
            } else {
                assert_eq!(recover(&paths, &test_index()).unwrap(), Some(app));
                assert!(!path.exists() && !pending(&paths));
            }
            drop(handle);
            assert_eq!(fs::read(other.path()).unwrap(), b"x");
        }
    }
    #[test]
    fn interrupted_exchange_before_and_after_mutation() {
        for swapped in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let paths = Paths::sandbox(tmp.path());
            let app = App::LinkWatch;
            let dest = paths.managed(app);
            state::create_file(&dest, b"old", 0o700).unwrap();
            let m = dest.metadata().unwrap();
            let backup = Backup {
                hash: trust::sha256(b"old"),
                dev: m.dev(),
                ino: m.ino(),
                mode: 0o700,
            };
            let f = temp(&dest, b"new");
            let change = Change::from_file(&dest, &f, trust::sha256(b"new")).unwrap();
            let j = Journal {
                app,
                parts: vec![change],
                prior: Some(backup),
            };
            state::store(&journal(&paths), &j).unwrap();
            let (_, path) = f.keep().unwrap();
            if swapped {
                renameat_with(CWD, &path, CWD, &dest, RenameFlags::EXCHANGE).unwrap();
            }
            assert_eq!(recover(&paths, &test_index()).unwrap(), Some(app));
            assert_eq!(fs::read(&dest).unwrap(), b"old");
            assert!(!path.exists() && !pending(&paths));
            assert_eq!(recover(&paths, &test_index()).unwrap(), None);
        }
    }
    #[test]
    fn interrupted_new_install_at_every_publish_step() {
        let app = App::LinkWatch;
        for count in 0..=3 {
            let tmp = tempfile::tempdir().unwrap();
            let paths = Paths::sandbox(tmp.path());
            let mut parts = vec![];
            for (d, content) in [
                (paths.managed(app), b"new".as_slice()),
                (paths.icon(app), app.icon()),
                (
                    paths.launcher(app),
                    paths.entry(app, false).unwrap().as_bytes(),
                ),
            ] {
                let (f, c) = integration(&d, content).unwrap();
                f.keep().unwrap();
                parts.push(c);
            }
            let j = Journal {
                app,
                parts,
                prior: None,
            };
            state::store(&journal(&paths), &j).unwrap();
            for c in j.parts.iter().take(count) {
                fs::rename(&c.temporary, &c.destination).unwrap();
            }
            assert_eq!(recover(&paths, &test_index()).unwrap(), Some(app));
            assert!(
                j.parts
                    .iter()
                    .all(|c| !c.destination.exists() && !c.temporary.exists())
            );
            assert!(!pending(&paths));
        }
    }
}
