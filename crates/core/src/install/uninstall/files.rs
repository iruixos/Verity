//! Exact files only. The UI never supplies a path, username or desktop command.
use super::{migration, ownership};
use crate::{
    catalog::App,
    linux::{self, Identity, Instance, Method},
    state::{self, Paths, regular, secure_dir, sync_parent, uid},
    trust,
};
use anyhow::{Context, Result, bail, ensure};
use rustix::fs::{CWD, RenameFlags, renameat_with};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, Permissions},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub(super) enum Database {
    Events,
    Activity,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub(super) enum SqliteFile {
    Main,
    Wal,
    Shm,
    Journal,
}
impl Database {
    fn filename(self, part: SqliteFile) -> String {
        let name = match self {
            Self::Events => "events",
            Self::Activity => "activity",
        };
        let suffix = match part {
            SqliteFile::Main => "",
            SqliteFile::Wal => "-wal",
            SqliteFile::Shm => "-shm",
            SqliteFile::Journal => "-journal",
        };
        format!("{name}.sqlite3{suffix}")
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub(super) enum Kind {
    Image,
    Launcher,
    Icon,
    Login,
    Settings,
    Database(Database, SqliteFile),
}
impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Image => "Application",
            Self::Launcher => "Menu shortcut",
            Self::Icon => "Menu icon",
            Self::Login => "Start at login",
            Self::Settings => "Settings",
            Self::Database(Database::Events, SqliteFile::Main) => "Event history",
            Self::Database(Database::Activity, SqliteFile::Main) => "Traffic history",
            Self::Database(_, SqliteFile::Wal) => "Database log",
            Self::Database(_, SqliteFile::Shm) => "Database index",
            Self::Database(_, SqliteFile::Journal) => "Database journal",
        }
    }
    pub fn profile(self) -> bool {
        matches!(self, Self::Settings | Self::Database(..))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Part {
    pub kind: Kind,
    pub path: PathBuf,
    pub id: Identity,
    pub hash: String,
}
pub(super) fn checked(paths: &Paths, path: &Path) -> Result<()> {
    ensure!(
        path.starts_with(&paths.home) && state::valid_path(path),
        "Only this user's files can be changed."
    );
    secure_dir(path.parent().context("Missing parent folder.")?, false)?;
    ownership(path)
}
fn safe_id(meta: &fs::Metadata) -> Result<Identity> {
    ensure!(
        meta.is_file() && meta.uid() == uid() && meta.nlink() == 1 && meta.mode() & 0o7022 == 0,
        "File ownership or permissions are unsafe."
    );
    Ok(Identity::from(meta))
}
impl Part {
    pub fn inspect(paths: &Paths, path: &Path, kind: Kind) -> Result<Self> {
        checked(paths, path)?;
        let id = safe_id(&path.symlink_metadata()?)?;
        ensure!(
            id.size <= trust::MAX_IMAGE,
            "File too large for automatic recovery."
        );
        Ok(Self {
            kind,
            path: path.to_owned(),
            id,
            hash: String::new(),
        })
    }
    pub fn backup(&self, folder: &Path, app: App) -> PathBuf {
        // Fixed filenames, never source names or paths from a receipt.
        folder.join(match self.kind {
            Kind::Image => format!("{}.AppImage", app.name()),
            Kind::Login => "login.desktop.backup".into(),
            Kind::Launcher => "menu.desktop.backup".into(),
            Kind::Icon => "icon.svg".into(),
            Kind::Settings => "settings.backup".into(),
            Kind::Database(db, part) => db.filename(part),
        })
    }
    pub fn open(&self, path: &Path, original: bool) -> Result<File> {
        let mut file = regular(path)?;
        let id = safe_id(&file.metadata()?)?;
        ensure!(
            if original {
                id == self.id
            } else {
                id.mode == 0o600 && id.size == self.id.size
            },
            "The reviewed file changed."
        );
        if self.kind != Kind::Image || !original {
            file.try_lock()
                .context("A file is still open. Close the application and try again.")?;
        }
        if !self.hash.is_empty() {
            ensure!(
                linux::fingerprint(&mut file)? == self.hash,
                "Unexpected file contents."
            );
        }
        ensure!(
            safe_id(&path.symlink_metadata()?)? == id,
            "File changed during review."
        );
        Ok(file)
    }
}

// Open and verify each inode first. Never replace a destination. When a later
// step fails, roll back only the objects we moved, through the same checks.
pub(super) struct Move {
    pub from: PathBuf,
    pub to: PathBuf,
    pub file: File,
    pub mode: u32,
    pub before: Identity,
}
fn transfer(from: &Path, to: &Path, expected: &Identity) -> Result<()> {
    ensure!(
        safe_id(&from.symlink_metadata()?)? == *expected,
        "File changed. Review the installation again."
    );
    renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE)?;
    if !to.symlink_metadata().is_ok_and(|m| expected.matches(&m)) {
        let _ = renameat_with(CWD, to, CWD, from, RenameFlags::NOREPLACE);
        bail!("A file changed during the move. Check both locations.");
    }
    Ok(())
}
fn finish(file: &File, from: &Path, to: &Path, mode: u32) -> Result<()> {
    safe_id(&file.metadata()?)?;
    file.set_permissions(Permissions::from_mode(mode))?;
    file.sync_all()?;
    sync_parent(from)?;
    sync_parent(to)
}
fn undo(m: &Move) -> Result<()> {
    let current = safe_id(&m.file.metadata()?)?;
    transfer(&m.to, &m.from, &current)?;
    finish(&m.file, &m.to, &m.from, m.before.mode)
}
pub(super) fn transaction(moves: &[Move], after: impl FnOnce() -> Result<()>) -> Result<()> {
    let mut done = 0;
    let result = (|| {
        for m in moves {
            transfer(&m.from, &m.to, &m.before)?;
            done += 1;
            finish(&m.file, &m.from, &m.to, m.mode)?;
        }
        after()
    })();
    if let Err(error) = result {
        let mut failed = false;
        for m in moves[..done].iter().rev() {
            if undo(m).is_err() {
                failed = true;
            }
        }
        if failed {
            bail!("Could not undo every move. Check the backup and the original paths. {error:#}");
        }
        return Err(error);
    }
    Ok(())
}

fn startup(paths: &Paths, i: &Instance) -> Result<Option<PathBuf>> {
    let beta = i.build.as_ref().context("Unknown build.")?.preview();
    let name = match (i.app, beta) {
        (App::LinkWatch, false) => "org.iruixos.linkwatch.desktop",
        (App::LinkWatch, true) => "org.iruixos.linkwatch.beta.desktop",
        (App::Vocum, false) => "vocum-login.desktop",
        (App::Vocum, true) => "vocum-beta-login.desktop",
        _ => return Ok(None),
    };
    Ok(Some(paths.config.join("autostart").join(name)))
}

// Match the companion's complete generated entry. A filename, Exec substring
// or startup ID alone never authorises moving a desktop file.
fn login_matches(i: &Instance, bytes: &[u8]) -> Result<bool> {
    let beta = i.build.as_ref().context("Unknown build.")?.preview();
    let quoted = state::exec_arg(&i.path)?;
    for extraction in ["", " --appimage-extract-and-run"] {
        if i.app == App::LinkWatch {
            let name = if beta {
                "iruixos LinkWatch Beta"
            } else {
                "iruixos LinkWatch"
            };
            let id = if beta {
                "org.iruixos.linkwatch.beta"
            } else {
                "org.iruixos.linkwatch"
            };
            let entry = format!(
                "[Desktop Entry]\nType=Application\nName={name}\nComment=Read-only network adapter and kernel link monitor\nExec={quoted}{extraction} --login\nIcon={id}\nStartupWMClass={id}\nTerminal=false\nCategories=System;Monitor;Network;\nX-GNOME-Autostart-enabled=true\n"
            );
            if bytes == entry.as_bytes() {
                return Ok(true);
            }
        } else if i.app == App::Vocum {
            let name = if beta { "Vocum Beta" } else { "Vocum" };
            let path = i.path.display();
            for (mode, arg) in [("filter", "--login-filter"), ("open", "--login")] {
                for suffix in if beta {
                    &["-beta"][..]
                } else {
                    &["", "-stable"][..]
                } {
                    let entry = format!(
                        "[Desktop Entry]\nType=Application\nName={name}\nIcon=vocum\nTerminal=false\nTryExec={path}\nExec=/usr/bin/env -- {quoted}{extraction} {arg}{suffix}\nX-Vocum-LoginMode={mode}\n"
                    );
                    if bytes == entry.as_bytes() {
                        return Ok(true);
                    }
                }
            }
        }
    }
    Ok(false)
}
pub(super) fn verify_content(paths: &Paths, i: &Instance, kind: Kind, path: &Path) -> Result<()> {
    let app = i.app;
    let matches = match kind {
        Kind::Launcher => {
            let content = state::read_bytes(path, 16384)?;
            content == paths.entry(app, false)?.as_bytes()
                || content == paths.entry(app, true)?.as_bytes()
        }
        Kind::Icon => state::read_bytes(path, 16384)? == app.icon(),
        Kind::Login => login_matches(i, &state::read_bytes(path, 16384)?)?,
        _ => true,
    };
    ensure!(
        matches,
        "{} has been edited. Review it first. {}",
        kind.label(),
        path.display()
    );
    Ok(())
}
pub(super) fn profile_paths(paths: &Paths, i: &Instance) -> Result<Vec<(Kind, PathBuf)>> {
    let mut targets = Vec::new();
    let known = migration::known_profile(paths, i)?;
    targets.push((Kind::Settings, known[0].clone()));
    if let Some(db) = known.get(1) {
        // LinkWatch keeps event and traffic history in separate SQLite databases.
        // Move all present sidecars with their database, never entire directories.
        for name in [Database::Events, Database::Activity] {
            for part in [
                SqliteFile::Main,
                SqliteFile::Wal,
                SqliteFile::Shm,
                SqliteFile::Journal,
            ] {
                targets.push((
                    Kind::Database(name, part),
                    db.with_file_name(name.filename(part)),
                ));
            }
        }
    }
    Ok(targets)
}
pub(super) fn target(paths: &Paths, i: &Instance, kind: Kind) -> Result<PathBuf> {
    match kind {
        Kind::Image => Ok(i.path.clone()),
        Kind::Icon if i.method == Method::Managed => Ok(paths.icon(i.app)),
        Kind::Launcher if i.method == Method::Managed => Ok(paths.launcher(i.app)),
        Kind::Login => startup(paths, i)?.context("No matching login shortcut."),
        k if k.profile() => profile_paths(paths, i)?
            .into_iter()
            .find(|(part, _)| *part == k)
            .map(|(_, p)| p)
            .context("Unexpected profile file."),
        _ => bail!("Unexpected file type."),
    }
}

pub(super) fn integrations(paths: &Paths, i: &Instance) -> Result<Vec<Part>> {
    let mut parts = Vec::new();
    if i.method == Method::Managed {
        for kind in [Kind::Launcher, Kind::Icon] {
            let path = target(paths, i, kind)?;
            if !migration::absent(&path) {
                let part = Part::inspect(paths, &path, kind)?;
                verify_content(paths, i, kind, &path)?;
                parts.push(part);
            }
        }
    }
    let login = startup(paths, i)?;
    let own = i.gear.as_ref().map(|g| &g.launcher);
    let text = i.path.to_str().context("Unsupported file location.")?;
    ensure!(
        !text.contains(['%', '\\', '"', '$', '`']),
        "Review the desktop shortcuts manually."
    );
    let icon = format!("Icon={}.{}", crate::ID, i.app.slug());
    for dir in [
        paths.data.join("applications"),
        paths.config.join("autostart"),
    ] {
        if migration::absent(&dir) {
            continue;
        }
        for (n, entry) in fs::read_dir(dir)?.enumerate() {
            ensure!(n < 4096, "Too many shortcuts to check automatically.");
            let path = entry?.path();
            if path.extension().is_none_or(|s| s != "desktop")
                || Some(&path) == own
                || parts.iter().any(|p| p.path == path)
            {
                continue;
            }
            let data = state::read_bytes(&path, 256 * 1024)
                .with_context(|| format!("Review this shortcut first. {}", path.display()))?;
            let entry = String::from_utf8_lossy(&data);
            if login.as_ref() == Some(&path) && login_matches(i, &data)? {
                parts.push(Part::inspect(paths, &path, Kind::Login)?);
            } else {
                ensure!(
                    !entry.contains(text)
                        && !entry.contains(&text.replace(' ', "\\ "))
                        && !(i.method == Method::Managed
                            && entry.lines().any(|l| l.trim() == icon
                                || l.contains(paths.icon(i.app).to_string_lossy().as_ref()))),
                    "An edited or shared shortcut needs review first. {}",
                    path.display()
                );
            }
        }
    }
    ensure!(
        i.launchers
            .iter()
            .all(|p| Some(p) == own || parts.iter().any(|file| file.path == *p)),
        "A shortcut could not be verified. Review shortcuts first."
    );
    Ok(parts)
}
