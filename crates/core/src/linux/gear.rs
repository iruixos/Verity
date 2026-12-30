//! Delegate to the audited Gear Lever Flatpak. Discovery only reads local
//! files. No Gear Lever process runs during scheduled release checks.
use super::{
    Identity, Instance, Method,
    host::{detach, host_command},
};
use crate::{
    catalog::App,
    state::{self, Paths, regular, secure_dir, uid},
    trust::{self, Image},
};
use anyhow::{Context, Result, ensure};
use rustix::fs::{OFlags, fcntl_setfl};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fs,
    io::{ErrorKind, Read, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const FLATPAK: &str = "/usr/bin/flatpak";
const ID: &str = "it.mijorus.gearlever";
// Flathub x86_64/stable, 4.6.2. Prompt and replacement semantics are
// specific to this release. New deployments need their own audit.
const COMMIT: &str = "76f4b07aefffc823b3605f9ce11fb9bb9b8beb36e6082ad390408bc7ec778835";
const AMBIGUOUS: &str = "Gear Lever could not uniquely identify this launcher and file. Compare the copies and review them in Gear Lever.";
const CHANGED: &str = "The Gear Lever entry changed. Rescan and review this copy again.";

pub fn open() -> Result<()> {
    let mut cmd = host_command(FLATPAK);
    cmd.args(["run", ID]);
    detach(cmd).context("Open Gear Lever from the application menu.")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    scope: &'static str,
    name: &'static str,
    pub launcher: PathBuf,
    launcher_hash: String,
}

fn scope(paths: &Paths) -> Option<&'static str> {
    if !Path::new(FLATPAK).is_file() || paths.data != paths.home.join(".local/share") {
        return None;
    }
    for (flag, base) in [
        ("--user", paths.data.join("flatpak")),
        ("--system", PathBuf::from("/var/lib/flatpak")),
    ] {
        let link = base.join("app").join(ID).join("x86_64/stable/active");
        if let Ok(active) = fs::read_link(link) {
            return (active == Path::new(COMMIT)).then_some(flag);
        }
    }
    None
}

fn title(image: &Image) -> Option<&'static str> {
    match image.app {
        App::LinkWatch => Some("iruixos LinkWatch"),
        App::DiskLens => Some("iruixos DiskLens"),
        App::Vocum if image.build.preview() => Some("Vocum Beta"),
        App::Vocum => Some("Vocum"),
        App::Verity => Some("Verity"),
    }
}

fn owned(path: &Path) -> Result<Identity> {
    let meta = regular(path)?.metadata()?;
    ensure!(
        meta.uid() == uid() && meta.nlink() == 1 && meta.mode() & 0o6022 == 0,
        CHANGED
    );
    Ok(Identity::from(&meta))
}

fn entry(paths: &Paths, i: &Instance, scope: &'static str) -> Result<Entry> {
    ensure!(
        i.method == Method::GearLever && i.path.starts_with(&paths.home),
        AMBIGUOUS
    );
    let name = title(i.image.as_ref().context(AMBIGUOUS)?).context(AMBIGUOUS)?;
    let applications = paths.data.join("applications");
    let mut matches = i
        .launchers
        .iter()
        .filter(|p| p.parent() == Some(&applications));
    let launcher = matches.next().context(AMBIGUOUS)?;
    ensure!(matches.next().is_none(), AMBIGUOUS);
    let stem = launcher
        .file_stem()
        .and_then(|s| s.to_str())
        .context(AMBIGUOUS)?;
    ensure!(
        !stem.is_empty()
            && stem
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')),
        AMBIGUOUS
    );
    let folder = i.path.parent().context(AMBIGUOUS)?;
    secure_dir(folder, false)?;
    secure_dir(&applications, false)?;
    owned(launcher)?;
    let bytes = state::read_bytes(launcher, 256 * 1024)?;
    let text = std::str::from_utf8(&bytes)?;
    let mut fields = BTreeMap::new();
    let mut in_entry = false;
    for line in text.lines() {
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
        } else if in_entry && let Some((key, value)) = line.split_once('=') {
            ensure!(fields.insert(key, value).is_none(), AMBIGUOUS);
        }
    }
    let path = i.path.to_str().context(AMBIGUOUS)?;
    ensure!(
        fields.get("Name") == Some(&name)
            && fields.get("X-AppImage-Name") == Some(&name)
            && fields.get("TryExec") == Some(&path)
            && fields.get("Exec").copied()
                == Some(format!("env DESKTOPINTEGRATION=1 {path}").as_str()),
        AMBIGUOUS
    );
    // Gear Lever writes the icon under the launcher stem and opens the
    // desktop file for writing. Never hand it symlinks or foreign targets.
    let icons = folder.join(".icons");
    secure_dir(&icons, false)?;
    for suffix in ["", ".svg", ".png"] {
        let file = icons.join(format!("{stem}{suffix}"));
        match file.symlink_metadata() {
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            _ => {
                owned(&file)?;
            }
        }
    }
    Ok(Entry {
        scope,
        name,
        launcher: launcher.clone(),
        launcher_hash: trust::sha256(&bytes),
    })
}

/// A stale configuration record alone is evidence of ownership, not
/// authorisation to replace a file. Multiple matching launchers fail closed.
pub(super) fn associate(paths: &Paths, instances: &mut [Instance]) {
    if !instances.iter().any(|i| i.method == Method::GearLever) {
        return;
    }
    let Some(scope) = scope(paths) else { return };
    let matches: Vec<_> = instances
        .iter()
        .map(|i| entry(paths, i, scope).ok())
        .collect();
    for (i, candidate) in instances.iter_mut().zip(&matches) {
        if let Some(candidate) = candidate
            && matches
                .iter()
                .flatten()
                .filter(|v| v.name == candidate.name)
                .count()
                == 1
        {
            i.gear = Some(candidate.clone());
        }
    }
}

#[derive(Deserialize)]
struct Inventory {
    schema_version: u32,
    installed: Vec<Installed>,
}
#[derive(Deserialize)]
struct Installed {
    name: String,
    path: PathBuf,
    desktop_id: Option<String>,
    running: Option<bool>,
}

impl Entry {
    pub(crate) fn receipt(&self) -> (&str, &Path, &str) {
        (self.scope, &self.launcher, &self.launcher_hash)
    }

    pub fn compatible(&self, target: &Image) -> bool {
        title(target) == Some(self.name) && !target.historical
    }
    fn validate_inventory(&self, bytes: &[u8], path: &Path) -> Result<()> {
        self.validate_entry(bytes, path, false)
    }
    fn validate_entry(&self, bytes: &[u8], path: &Path, reviewing_self: bool) -> Result<()> {
        let data: Inventory =
            serde_json::from_slice(bytes).context("Unreadable Gear Lever inventory")?;
        let desktop_id = self
            .launcher
            .file_name()
            .and_then(|s| s.to_str())
            .context(AMBIGUOUS)?;
        let mut matches = data.installed.iter().filter(|i| {
            i.name == self.name || i.path == path || i.desktop_id.as_deref() == Some(desktop_id)
        });
        let found = matches.next().context(AMBIGUOUS)?;
        ensure!(
            data.schema_version == 1
                && matches.next().is_none()
                && found.path == path
                && found.name == self.name
                && found.desktop_id.as_deref() == Some(desktop_id),
            AMBIGUOUS
        );
        ensure!(
            found.running == Some(false) || reviewing_self && found.running == Some(true),
            "Gear Lever could not confirm the app is closed. Close it and retry."
        );
        Ok(())
    }
    fn command(&self, settings: bool) -> Command {
        let mut command = host_command(FLATPAK);
        command
            .args([
                "run",
                self.scope,
                "--arch=x86_64",
                "--branch=stable",
                "--unshare=network",
            ])
            .arg(format!("--commit={COMMIT}"));
        if settings {
            command.arg("--command=gsettings");
        }
        command
            .arg(ID)
            .env("LC_ALL", "C.UTF-8")
            .env("LANGUAGE", "C")
            .current_dir("/");
        command
    }
    fn inventory(&self, path: &Path) -> Result<()> {
        let mut cmd = self.command(false);
        cmd.args(["--list-installed", "--json"]);
        self.validate_inventory(&exchange(cmd, |_| Ok(None))?, path)
    }

    pub fn check(&self, paths: &Paths, instance: &Instance) -> Result<()> {
        self.check_folder(paths, instance)?;
        self.inventory(&instance.path)
    }
    // Read-only validation before the GUI exits. Both actual replacement
    // prompts still require the strict, idle inventory check.
    pub(crate) fn review_restart(&self, paths: &Paths, instance: &Instance) -> Result<()> {
        ensure!(
            instance.current_verity(paths) && instance.restartable(),
            CHANGED
        );
        self.check_folder(paths, instance)?;
        let mut cmd = self.command(false);
        cmd.args(["--list-installed", "--json"]);
        self.validate_entry(&exchange(cmd, |_| Ok(None))?, &instance.path, true)
    }
    fn check_folder(&self, paths: &Paths, instance: &Instance) -> Result<()> {
        ensure!(
            scope(paths) == Some(self.scope) && entry(paths, instance, self.scope)? == *self,
            CHANGED
        );
        let mut cmd = self.command(true);
        cmd.args(["get", ID, "appimages-default-folder"]);
        let bytes = exchange(cmd, |_| Ok(None))?;
        let folder = std::str::from_utf8(&bytes)?.trim();
        let folder = folder
            .strip_prefix('\'')
            .and_then(|v| v.strip_suffix('\''))
            .context(AMBIGUOUS)?;
        let folder = if let Some(rest) = folder.strip_prefix("~/") {
            paths.home.join(rest)
        } else {
            PathBuf::from(folder)
        };
        ensure!(
            state::valid_path(&folder) && instance.path.parent() == Some(&folder),
            "This copy is outside Gear Lever’s configured folder. Review it there."
        );
        Ok(())
    }

    /// 4.6.2 uses filecmp on its configured folder before removing the
    /// entry. Reject even a second same-size candidate or alias, and reject
    /// launchers that could make the manager delete an arbitrary icon.
    pub(crate) fn check_removal(&self, paths: &Paths, i: &Instance) -> Result<Option<PathBuf>> {
        self.check(paths, i)?;
        let folder = i.path.parent().context(CHANGED)?;
        let before = i.identity.as_ref().context(CHANGED)?;
        ensure!(
            &owned(&i.path)? == before && i.launchers == [self.launcher.clone()],
            AMBIGUOUS
        );
        for (n, item) in fs::read_dir(folder)?.enumerate() {
            ensure!(n < 4096, AMBIGUOUS);
            let item = item?;
            if item.path() == i.path {
                continue;
            }
            let meta = item.metadata()?;
            ensure!(
                !meta.is_symlink() && (!meta.is_file() || meta.len() != before.size),
                "A duplicate or link in the Gear Lever folder could make removal ambiguous. Review it in Gear Lever."
            );
        }
        let data = state::read_bytes(&self.launcher, 256 * 1024)?;
        ensure!(trust::sha256(&data) == self.launcher_hash, CHANGED);
        let text = std::str::from_utf8(&data)?;
        let mut icons = text
            .lines()
            .filter_map(|line| line.trim_start().strip_prefix("Icon="));
        let icon = icons.next().context(AMBIGUOUS)?;
        ensure!(
            icons.next().is_none()
                && !text
                    .lines()
                    .any(|line| line.trim_start().starts_with("Icon[")),
            AMBIGUOUS
        );
        let stem = self
            .launcher
            .file_stem()
            .and_then(|s| s.to_str())
            .context(AMBIGUOUS)?;
        ensure!(
            ["", ".svg", ".png"].iter().any(|suffix| {
                folder
                    .join(".icons")
                    .join(format!("{stem}{suffix}"))
                    .to_str()
                    == Some(icon)
            }),
            "Review this icon in Gear Lever before removal."
        );
        let path = PathBuf::from(icon);
        owned(&path)?;
        super::check_ownership(&path)?;
        super::check_ownership(&self.launcher)?;
        // A second entry may share the icon even if the application names differ.
        for (n, other) in fs::read_dir(self.launcher.parent().context(CHANGED)?)?.enumerate() {
            ensure!(n < 4096, AMBIGUOUS);
            let other = other?.path();
            if other != self.launcher && other.extension().is_some_and(|s| s == "desktop") {
                let data = state::read_bytes(&other, 256 * 1024)?;
                ensure!(
                    !String::from_utf8_lossy(&data).contains(icon),
                    "Another launcher shares the Gear Lever icon."
                );
            }
        }
        Ok(Some(path))
    }

    pub(crate) fn remove(
        &self,
        paths: &Paths,
        instance: &Instance,
        recheck: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        let icon = self.check_removal(paths, instance)?.context(AMBIGUOUS)?;
        let mut cmd = self.command(false);
        cmd.arg("--remove").arg(&instance.path);
        let mut approved = false;
        let output = exchange(cmd, |out| {
            if approved || !out.ends_with(b"Do you really want to delete this AppImage? (y/N) ") {
                return Ok(None);
            }
            ensure!(
                std::str::from_utf8(out)?.trim()
                    == "Do you really want to delete this AppImage? (y/N)",
                AMBIGUOUS
            );
            recheck()?;
            ensure!(
                !super::running(instance.identity.as_ref().context(CHANGED)?, instance.app)?,
                "Close the application first."
            );
            approved = true;
            Ok(Some(b'y'))
        })?;
        // Literal spelling in the 4.6.2 CLI. Never accept a success message
        // alone as evidence that the selected entry disappeared.
        ensure!(
            approved
                && std::str::from_utf8(&output)?.trim_end().ends_with(&format!(
                    "{} was removed sucessfully",
                    instance.path.display()
                ))
                && [&instance.path, &self.launcher, &icon].iter().all(|p| p
                    .symlink_metadata()
                    .is_err_and(|e| e.kind() == ErrorKind::NotFound)),
            "Gear Lever did not confirm removal of this exact installation."
        );
        let mut list = self.command(false);
        list.args(["--list-installed", "--json"]);
        let data: Inventory = serde_json::from_slice(&exchange(list, |_| Ok(None))?)?;
        ensure!(
            data.schema_version == 1
                && data.installed.iter().all(|item| item.path != instance.path
                    && item.name != self.name
                    && item.desktop_id.as_deref()
                        != self.launcher.file_name().and_then(|v| v.to_str())),
            "Gear Lever still lists the old installation."
        );
        Ok(())
    }

    /// In 4.6.2, --yes --replace doesn't populate "updating_from".
    /// Only the interactive Replace branch keeps the existing identities.
    /// Re-read the manager's own inventory before giving either answer.
    pub fn replace(
        &self,
        paths: &Paths,
        instance: &Instance,
        source: &Path,
        target: &Image,
    ) -> Result<()> {
        ensure!(
            self.compatible(target),
            "Gear Lever cannot switch application identities."
        );
        let mut command = self.command(false);
        command.arg("--integrate").arg(source);
        let staged = owned(source)?;
        let mut step = 0;
        let output = exchange(command, |out| {
            let Some(answer) = answer(out, step, self.name, target)? else {
                return Ok(None);
            };
            self.check(paths, instance)?;
            let before = instance.identity.as_ref().context(CHANGED)?;
            ensure!(
                &owned(&instance.path)? == before
                    && staged == owned(source)?
                    && !super::running(before, instance.app)?,
                CHANGED
            );
            if step == 1 {
                ensure!(
                    super::fingerprint(&mut regular(source)?)? == target.target.sha256,
                    CHANGED
                );
            }
            step += 1;
            Ok(Some(answer))
        })?;
        ensure!(
            step == 2
                && std::str::from_utf8(&output)?.trim_end().ends_with(&format!(
                    "{} was integrated successfully",
                    instance.path.display()
                )),
            "Gear Lever did not confirm replacement of this exact path."
        );
        self.inventory(&instance.path)?;
        ensure!(
            owned(&instance.path)?.mode == 0o755
                && super::fingerprint(&mut regular(&instance.path)?)? == target.target.sha256,
            "Gear Lever installed different bytes or permissions."
        );
        Ok(())
    }
}

const CONFIRM: &[u8] = b"Do you really want to integrate this AppImage? (y/N) ";
const REPLACE:&[u8]=b"Another version of this app is already integrated.\nHow do you want to proceed? ((K)eep both/(R)eplace): ";
fn answer(output: &[u8], step: u8, name: &str, target: &Image) -> Result<Option<u8>> {
    ensure!(output.len() < 16384, "Unexpected Gear Lever response.");
    if step == 0 && output.ends_with(CONFIRM) {
        let text = std::str::from_utf8(&output[..output.len() - CONFIRM.len()])?;
        let rows: Vec<_> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        ensure!(
            rows.len() == 4
                && rows[0].strip_prefix("Name").map(str::trim) == Some(name)
                && rows[2].starts_with("Description ")
                && rows[3].starts_with("Update Source "),
            AMBIGUOUS
        );
        let version = rows[1]
            .strip_prefix("Version ")
            .map(str::trim)
            .context(CHANGED)?;
        // Vocum omits X-AppImage-Version. Only signed bytes establish the
        // version. A contradictory value in a new desktop file is a veto.
        ensure!(
            version == target.build.version.to_string()
                || (target.app == App::Vocum && version == "Not specified"),
            CHANGED
        );
        return Ok(Some(b'y'));
    }
    if step == 1 && output.ends_with(REPLACE) {
        let prior = &output[..output.len() - REPLACE.len()];
        ensure!(prior.ends_with(CONFIRM), CHANGED);
        return Ok(Some(b'r'));
    }
    Ok(None)
}

// Flatpak can retain a pipe in a child. Nonblocking reads and a deadline
// bound both reads and prompts. Never parse stderr, echo untrusted output,
// run a shell, or advance on an unexpected prompt.
fn exchange(
    mut cmd: Command,
    mut on_output: impl FnMut(&[u8]) -> Result<Option<u8>>,
) -> Result<Vec<u8>> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("Could not start Gear Lever")?;
    let result = (|| {
        let mut reader = child.stdout.take().context(CHANGED)?;
        fcntl_setfl(&reader, OFlags::NONBLOCK)?;
        let start = Instant::now();
        let mut data = vec![];
        let mut buf = [0; 8192];
        loop {
            ensure!(
                start.elapsed() < Duration::from_secs(45),
                "Gear Lever timed out. Check the entry before retrying."
            );
            match reader.read(&mut buf) {
                Ok(0) => {
                    if let Some(status) = child.try_wait()? {
                        ensure!(
                            status.success(),
                            "Gear Lever declined the request. Check its settings and permissions."
                        );
                        return Ok(data);
                    }
                }
                Ok(n) => {
                    ensure!(
                        data.len() + n <= 1024 * 1024,
                        "Gear Lever response too large"
                    );
                    data.extend_from_slice(&buf[..n]);
                    if let Some(answer) = on_output(&data)? {
                        child
                            .stdin
                            .as_mut()
                            .context(CHANGED)?
                            .write_all(&[answer, b'\n'])?;
                    }
                    continue;
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == ErrorKind::WouldBlock => (),
                Err(e) => return Err(e.into()),
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    })();
    if result.is_err() {
        let _ = child.stdin.take();
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn gear_needs_exactly_one_idle_entry() {
        let entry = Entry {
            scope: "--system",
            name: "iruixos LinkWatch",
            launcher: "/test/x.desktop".into(),
            launcher_hash: String::new(),
        };
        let path = Path::new("/test/linked.appimage");
        let valid = json!({"name":entry.name,"path":path,"desktop_id":"x.desktop","running":false,"current_version":"old"});
        let check = |rows: Vec<serde_json::Value>, schema: u32| {
            entry.validate_inventory(
                &serde_json::to_vec(&json!({"schema_version":schema,"installed":rows})).unwrap(),
                path,
            )
        };
        assert!(check(vec![valid.clone()], 1).is_ok());
        assert!(check(vec![], 1).is_err());
        assert!(check(vec![valid.clone()], 2).is_err());
        for (key, value) in [
            ("running", json!(true)),
            ("running", json!(null)),
            ("name", json!("another")),
            ("path", json!("/test/other.appimage")),
            ("desktop_id", json!("b.desktop")),
        ] {
            let mut wrong = valid.clone();
            wrong[key] = value;
            assert!(check(vec![wrong.clone()], 1).is_err());
            assert!(check(vec![valid.clone(), wrong], 1).is_err());
        }
    }

    #[test]
    fn never_blindly_confirms_a_manager_prompt() {
        let image = trust::bundled()
            .values()
            .find(|i| i.app == App::LinkWatch && !i.historical)
            .unwrap();
        let mut buf=format!("Name   iruixos LinkWatch  \nVersion   {}  \nDescription   None\nUpdate Source   None\n",image.build.version).into_bytes();
        buf.extend(CONFIRM);
        assert_eq!(
            answer(&buf, 0, "iruixos LinkWatch", image).unwrap(),
            Some(b'y')
        );
        assert!(answer(&buf, 0, "Vocum", image).is_err());
        assert!(
            answer(&buf, 1, "iruixos LinkWatch", image)
                .unwrap()
                .is_none()
        );
        assert!(answer(REPLACE, 1, "iruixos LinkWatch", image).is_err());
        buf.extend(REPLACE);
        assert_eq!(
            answer(&buf, 1, "iruixos LinkWatch", image).unwrap(),
            Some(b'r')
        );
        assert!(
            answer(&buf, 2, "iruixos LinkWatch", image)
                .unwrap()
                .is_none()
        );
        buf.push(b'!');
        assert!(
            answer(&buf, 1, "iruixos LinkWatch", image)
                .unwrap()
                .is_none()
        );
    }
}
