//! XDG paths, schema handling, atomic storage and desktop integration.
use crate::{
    ID,
    catalog::{APPS, App},
    github::Cache,
    now,
    trust::Proof,
};
use anyhow::{Context, Result, bail, ensure};
use rustix::fs::OFlags;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::BTreeMap,
    env,
    fs::{self, DirBuilder, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Component, Path, PathBuf},
};
use tempfile::NamedTempFile;

pub fn uid() -> u32 {
    rustix::process::getuid().as_raw()
}
#[derive(Clone, Debug)]
pub struct Paths {
    pub home: PathBuf,
    pub data: PathBuf,
    pub config: PathBuf,
    pub state: PathBuf,
    pub cache: PathBuf,
    pub executable: PathBuf,
    pub extract_login: bool,
    pub portable: Option<crate::linux::Identity>,
    /// Lazy session-only evidence when comparing two Verity images.
    pub portable_digest: std::sync::OnceLock<String>,
}
/// The UI may echo this review back. The destination always comes from
/// this process, never a path supplied by the client or a desktop Exec.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct LoginReview {
    pub from: PathBuf,
    receipt: String,
}

#[derive(Default)]
pub(crate) struct LoginStatus {
    pub notice: &'static str,
    pub review: Option<LoginReview>,
}

impl Paths {
    pub fn current() -> Result<Self> {
        Self::for_executable(env::current_exe()?)
    }
    pub(crate) fn for_executable(exe: PathBuf) -> Result<Self> {
        let initial = PathBuf::from(env::var_os("HOME").context("HOME is unavailable")?);
        ensure!(initial.is_absolute(), "Expected an absolute home directory");
        let home = initial.canonicalize()?;
        let resolve = |key: &str, default: &str| {
            let p = env::var_os(key)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| home.join(default));
            if let Ok(rest) = p.strip_prefix(&initial) {
                home.join(rest)
            } else {
                p
            }
        };
        // The desktop entry must launch the outer AppImage, never a transient
        // extracted binary. An unrelated parent's APPIMAGE environment does
        // not establish our identity.
        let portable = env::var_os("APPDIR").map(PathBuf::from).filter(|dir| {
            dir.is_absolute()
                && dir.join("usr/bin/verity") == exe
                && dir.join("usr/share/verity/build.json").is_file()
        });
        let mut identity = None;
        let (executable, extract_login) = match portable {
            Some(dir) => {
                let path =
                    PathBuf::from(env::var_os("APPIMAGE").context("Missing outer AppImage")?)
                        .canonicalize()?;
                identity = Some(crate::linux::Identity::from(&path.symlink_metadata()?));
                verify_outer(&dir, &path)?;
                let extract = env::var_os("APPIMAGE_EXTRACT_AND_RUN").is_some()
                    || dir
                        .file_name()
                        .is_some_and(|n| n.as_encoded_bytes().starts_with(b"appimage_extracted_"))
                    || crate::linux::requires_extraction();
                (path, extract)
            }
            None => (exe, false),
        };
        let paths = Self {
            data: resolve("XDG_DATA_HOME", ".local/share"),
            config: resolve("XDG_CONFIG_HOME", ".config"),
            state: resolve("XDG_STATE_HOME", ".local/state").join(ID),
            cache: resolve("XDG_CACHE_HOME", ".cache").join(ID),
            home,
            executable,
            extract_login,
            portable: identity,
            portable_digest: Default::default(),
        };
        ensure!(
            [
                &paths.data,
                &paths.config,
                &paths.state,
                &paths.cache,
                &paths.home,
                &paths.executable
            ]
            .into_iter()
            .all(|p| valid_path(p)),
            "Verity requires unambiguous UTF-8 paths for HOME, XDG directories and the executable"
        );
        Ok(paths)
    }
    #[cfg(test)]
    pub fn sandbox(home: &Path) -> Self {
        Self {
            data: home.join(".local/share"),
            config: home.join(".config"),
            state: home.join(".local/state").join(ID),
            cache: home.join(".cache").join(ID),
            home: home.to_owned(),
            executable: home.join("Apps/Verity AppImage"),
            extract_login: false,
            portable: None,
            portable_digest: Default::default(),
        }
    }
    pub fn settings(&self) -> PathBuf {
        self.config.join(ID).join("settings.json")
    }
    pub fn history(&self) -> PathBuf {
        self.state.join("history.json")
    }
    pub fn cache_file(&self) -> PathBuf {
        self.cache.join("github-v1.json")
    }
    pub fn receipt_file(&self) -> PathBuf {
        self.state.join("receipts-v1.json")
    }
    pub fn autostart(&self) -> PathBuf {
        self.config.join("autostart").join(format!("{ID}.desktop"))
    }
    pub fn managed(&self, app: App) -> PathBuf {
        self.data
            .join(ID)
            .join("apps")
            .join(app.slug())
            .join(format!("{}.AppImage", app.name()))
    }
    pub fn launcher(&self, app: App) -> PathBuf {
        self.data
            .join("applications")
            .join(format!("{ID}.{}.desktop", app.slug()))
    }
    pub fn icon(&self, app: App) -> PathBuf {
        self.data
            .join("icons/hicolor/scalable/apps")
            .join(format!("{ID}.{}.svg", app.slug()))
    }
    pub fn entry(&self, app: App, extract: bool) -> Result<String> {
        let icon = format!("{ID}.{}", app.slug());
        let exec = exec_arg(&self.managed(app))?;
        let args = if extract {
            " --appimage-extract-and-run"
        } else {
            ""
        };
        Ok(format!(
            "[Desktop Entry]\nType=Application\nName={}\nExec={exec}{args}\nIcon={icon}\nTerminal=false\nCategories=Utility;\nX-Verity-Managed=true\n",
            app.name()
        ))
    }
    pub(crate) fn verify_current_image(&self) -> Result<()> {
        let before = self
            .portable
            .as_ref()
            .context("Open Verity from its AppImage")?;
        let m = self.executable.symlink_metadata()?;
        ensure!(
            m.is_file()
                && m.uid() == uid()
                && m.mode() & 0o6022 == 0
                && m.mode() & 0o100 != 0
                && m.nlink() == 1
                && before == &crate::linux::Identity::from(&m),
            "This AppImage changed or is unsafe. Move a verified copy into a private folder and reopen it."
        );
        secure_dir(
            self.executable
                .parent()
                .context("Missing AppImage folder")?,
            false,
        )?;
        crate::linux::check_ownership(&self.executable)
    }
    pub fn menu_path(&self) -> PathBuf {
        self.data.join("applications").join(format!("{ID}.desktop"))
    }
    pub fn menu_icon(&self) -> PathBuf {
        self.data
            .join("icons/hicolor/scalable/apps")
            .join(format!("{ID}.portable.svg"))
    }
    fn menu_entry(&self) -> Result<String> {
        let exec = exec_arg(&self.executable)?;
        let args = if self.extract_login {
            " --appimage-extract-and-run"
        } else {
            ""
        };
        Ok(
            include_str!("../../../packaging/linux/org.iruixos.verity.desktop")
                .replace("Exec=verity", &format!("Exec={exec}{args}"))
                .replace(
                    "Icon=org.iruixos.verity",
                    "Icon=org.iruixos.verity.portable\nX-Verity-Managed=true",
                ),
        )
    }
    pub fn menu_installed(&self) -> bool {
        self.portable.is_some()
            && self.menu_entry().is_ok_and(|entry| {
                read_state(&self.menu_path(), 8192).is_ok_and(|bytes| {
                    // Earlier previews wrote the optional spec version. Accept
                    // only the two complete templates for this exact AppImage.
                    bytes == entry.as_bytes()
                        || bytes
                            == entry
                                .replacen("[Desktop Entry]\n", "[Desktop Entry]\nVersion=1.5\n", 1)
                                .as_bytes()
                })
            })
            && read_state(&self.menu_icon(), 8192).is_ok_and(|b| b == App::Verity.icon())
    }

    /// Opt-in user shortcut for a standalone image. Never replace another
    /// desktop manager's entry or shadow a system package's desktop ID.
    pub fn set_menu(&self, enabled: bool) -> Result<()> {
        let path = self.menu_path();
        let icon = self.menu_icon();
        ensure!(
            self.portable.is_some(),
            "Use your package's application menu entry."
        );
        if enabled {
            self.verify_current_image()?;
            let roots = env::var_os("XDG_DATA_DIRS").unwrap_or_default();
            let exists = env::split_paths(&roots)
                .chain([
                    PathBuf::from("/usr/local/share"),
                    PathBuf::from("/usr/share"),
                ])
                .filter(|d| d.is_absolute())
                .any(|d| {
                    d.join("applications")
                        .join(format!("{ID}.desktop"))
                        .symlink_metadata()
                        .is_ok()
                });
            ensure!(
                !exists,
                "A system Verity launcher already exists. Use your existing menu entry."
            );
            ensure!(
                [&path, &icon].iter().all(|p| p
                    .symlink_metadata()
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)),
                "A launcher or icon already exists. Verity will leave it alone."
            );
            let entry = self.menu_entry()?;
            crate::linux::check_ownership(&path)?;
            crate::linux::check_ownership(&icon)?;
            create_file(&icon, App::Verity.icon(), 0o644)?;
            if let Err(e) = create_file(&path, entry.as_bytes(), 0o644) {
                if read_state(&icon, 8192).is_ok_and(|b| b == App::Verity.icon()) && !path.exists()
                {
                    fs::remove_file(&icon)?;
                    sync_parent(&icon)?;
                }
                return Err(e);
            }
        } else {
            crate::linux::check_ownership(&path)?;
            crate::linux::check_ownership(&icon)?;
            ensure!(
                self.menu_installed(),
                "The menu entry or icon changed. Verity will leave it alone."
            );
            fs::remove_file(&path)?;
            sync_parent(&path)?;
            fs::remove_file(&icon)?;
            sync_parent(&icon)?;
        }
        Ok(())
    }
    pub fn login_entry(&self) -> Result<String> {
        let args = if self.extract_login {
            " --appimage-extract-and-run"
        } else {
            ""
        };
        Ok(format!(
            "[Desktop Entry]\nType=Application\nName=Verity\nExec={}{args} --background\nIcon={ID}\nTerminal=false\nX-Verity-Managed=true\n",
            exec_arg(&self.executable)?
        ))
    }
    pub(crate) fn attached(&self) -> bool {
        self.portable.as_ref().is_none_or(|id| {
            self.executable
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && crate::linux::Identity::from(&m) == *id)
        })
    }

    fn reviewed_login(&self, data: &[u8]) -> Option<LoginReview> {
        let text = std::str::from_utf8(data).ok()?;
        let exec = text.lines().find_map(|line| line.strip_prefix("Exec=\""))?;
        let (file, _) = exec.split_once('"')?;
        let mut other = self.clone();
        other.executable = PathBuf::from(file);
        other.extract_login = exec.ends_with(" --appimage-extract-and-run --background");
        if !valid_path(&other.executable)
            || other.executable == self.executable
            || other.login_entry().ok()? != text
        {
            return None;
        }
        let entry = self.autostart().symlink_metadata().ok()?;
        let mut receipt = data.to_vec();
        for n in [
            entry.dev(),
            entry.ino(),
            entry.ctime() as u64,
            entry.ctime_nsec() as u64,
        ] {
            receipt.extend(n.to_le_bytes());
        }
        Some(LoginReview {
            from: other.executable,
            receipt: crate::trust::sha256(&receipt),
        })
    }

    pub(crate) fn login_status(&self, enabled: bool) -> LoginStatus {
        let mut status = LoginStatus::default();
        if !enabled {
            return status;
        }
        let path = self.autostart();
        if path
            .symlink_metadata()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        {
            status.notice = "Start at login is on, but the login shortcut is missing. Turn it off and on again in Settings to recreate it.";
        } else if let Ok(data) = read_state(&path, 8192) {
            if self
                .login_entry()
                .is_ok_and(|entry| entry.as_bytes() == data)
            {
                return status;
            }
            // Compare the complete generated entry. Never execute a launcher
            // or adopt an edited shortcut even if it contains our marker.
            if let Some(review) = self.reviewed_login(&data) {
                status.notice = if review.from.is_file() {
                    "Start at login points to another Verity copy. Compare copies to see which one starts at login."
                } else {
                    "Start at login points to a missing Verity copy. Review the shortcut in Settings."
                };
                status.review = Some(review);
                return status;
            }
        }
        if status.notice.is_empty() {
            status.notice = "The login shortcut differs from this launch. Review it in your desktop’s startup settings.";
        }
        status
    }

    fn checked_login(&self, review: &LoginReview) -> Result<(Vec<u8>, crate::linux::Identity)> {
        let path = self.autostart();
        crate::linux::check_ownership(&path)?;
        self.verify_current_image()?;
        ensure!(
            Settings::read(self)?.startup,
            "Start at login is no longer enabled."
        );
        let previous = crate::linux::Identity::from(&path.symlink_metadata()?);
        let old = read_state(&path, 8192)?;
        ensure!(
            self.reviewed_login(&old).as_ref() == Some(review)
                && previous == crate::linux::Identity::from(&path.symlink_metadata()?),
            "The login shortcut changed. Rescan and review it again."
        );
        Ok((old, previous))
    }

    /// Repoint only Verity's own user login shortcut, after a separate review.
    /// Keep the original file until the exchanged files have both been checked.
    pub(crate) fn use_current_at_login(&self, review: &LoginReview) -> Result<()> {
        use rustix::fs::{CWD, RenameFlags, renameat_with};
        let path = self.autostart();
        let new = self.login_entry()?;
        let mut staged = prepare(&path)?;
        staged.write_all(new.as_bytes())?;
        staged.as_file().sync_all()?;
        let next = crate::linux::Identity::from(&staged.as_file().metadata()?);
        let (old, previous) = self.checked_login(review)?;
        let exchange = |temp: &Path| renameat_with(CWD, temp, CWD, &path, RenameFlags::EXCHANGE);
        exchange(staged.path())
            .context("Cannot safely exchange the login shortcut on this filesystem.")?;
        // Drop must never remove an unexpected file placed at this name.
        staged.disable_cleanup(true);
        let temp = staged.path();
        let ours = |p: &Path| {
            p.symlink_metadata().is_ok_and(|m| next.matches(&m))
                && read_state(p, 8192).is_ok_and(|bytes| bytes == new.as_bytes())
        };
        let prior = temp.symlink_metadata().is_ok_and(|m| previous.matches(&m))
            && read_state(temp, 8192).is_ok_and(|bytes| bytes == old);
        if !prior || !ours(&path) || !self.attached() {
            if ours(&path) && exchange(temp).is_ok() && ours(temp) {
                fs::remove_file(temp)?;
                sync_parent(&path)?;
                bail!("The login shortcut changed. Rescan and review it again.");
            }
            bail!(
                "Login shortcut changed during replacement. Inspect {} and {}.",
                path.display(),
                temp.display()
            );
        }
        fs::remove_file(temp)?;
        sync_parent(&path)
    }

    pub fn set_login(&self, enabled: bool) -> Result<()> {
        let path = self.autostart();
        if self.portable.is_some() && enabled {
            self.verify_current_image()?;
        }
        crate::linux::check_ownership(&path)?;
        if path.symlink_metadata().is_ok() {
            let data = read_state(&path, 8192)?;
            ensure!(
                data == self.login_entry()?.as_bytes(),
                "Login entry differs. Review the existing desktop entry before changing it."
            );
            if !enabled {
                fs::remove_file(&path)?;
                sync_parent(&path)?;
            }
        } else if enabled {
            create_file(&path, self.login_entry()?.as_bytes(), 0o600)?;
        }
        Ok(())
    }
}

/// Consistency check against our own compiled build identity. A marker is
/// not a signature. Distribution authentication is an independent step.
fn verify_outer(dir: &Path, outer: &Path) -> Result<()> {
    use crate::trust;
    use sha2::{Digest, Sha256};
    use std::io::{Seek, SeekFrom};
    let key = include_bytes!("../../../resources/trust/Verity.der");
    let meta = read_bytes(&dir.join("usr/share/verity/build.json"), 4096)?;
    let info: serde_json::Value = serde_json::from_slice(&meta)?;
    let expected = serde_json::json!({"app":"Verity","channel":if crate::VERSION.contains('-'){"preview"}else{"stable"},
        "version":crate::VERSION,"edition":"x86_64","revision":1,"key_sha256":trust::sha256(key)});
    ensure!(info == expected, "Unexpected portable build identity");
    let mut marker = b"\0Verity-AppImage-v1\0".to_vec();
    marker.extend(Sha256::digest(serde_json::to_vec(&expected)?));
    let mut f = regular(outer)?;
    let mut head = [0; 20];
    f.read_exact(&mut head)?;
    ensure!(
        &head[..6] == b"\x7fELF\x02\x01" && &head[8..11] == b"AI\x02" && head[18..] == [62, 0],
        "Invalid portable runtime"
    );
    f.seek(SeekFrom::End(-(marker.len() as i64)))?;
    let mut data = vec![0; marker.len()];
    f.read_exact(&mut data)?;
    ensure!(marker == data, "Unexpected Verity AppImage identity");
    Ok(())
}

/// Double escaping follows the desktop entry key/value and Exec quoting layers.
pub fn exec_arg(path: &Path) -> Result<String> {
    let s = path
        .to_str()
        .context("Desktop entries require UTF-8 paths")?;
    ensure!(
        path.is_absolute() && !s.chars().any(char::is_control) && !s.contains(['%', '=']),
        "Unsupported desktop entry path"
    );
    let mut result = String::from("\"");
    for c in s.chars() {
        if matches!(c, '"' | '$' | '\u{60}' | '\\') {
            result.push_str("\\\\");
        }
        if c == '\\' {
            result.push('\\');
        }
        result.push(c);
    }
    result.push('"');
    Ok(result)
}

pub fn regular(path: &Path) -> Result<File> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
        .open(path)?;
    ensure!(f.metadata()?.is_file(), "Expected a regular file");
    Ok(f)
}
pub fn read_bytes(path: &Path, max: u64) -> Result<Vec<u8>> {
    let f = regular(path)?;
    ensure!(f.metadata()?.len() <= max, "File too large");
    let mut b = Vec::new();
    f.take(max + 1).read_to_end(&mut b)?;
    ensure!(b.len() as u64 <= max, "File too large");
    Ok(b)
}
pub fn valid_path(path: &Path) -> bool {
    path.is_absolute()
        && path
            .to_str()
            .is_some_and(|s| !s.chars().any(char::is_control))
        && path
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::RootDir))
}
/// Refuse symlinks, foreign writable ancestors and package locations. This
/// creates only missing user directories. Never chmod an existing directory.
pub fn secure_dir(path: &Path, create: bool) -> Result<()> {
    ensure!(
        valid_path(path) && uid() != 0,
        "A regular user and absolute path are required"
    );
    ensure!(
        ![
            "/usr", "/opt", "/etc", "/bin", "/sbin", "/boot", "/lib", "/lib64", "/sys", "/proc",
            "/dev"
        ]
        .iter()
        .any(|p| path.starts_with(p)),
        "System paths are read-only in Verity"
    );
    let root_owner = fs::metadata("/")?.uid();
    let mut current = PathBuf::new();
    for part in path.components() {
        current.push(part);
        let m = match current.symlink_metadata() {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && create => {
                DirBuilder::new().mode(0o700).create(&current)?;
                current.symlink_metadata()?
            }
            Err(e) => return Err(e.into()),
        };
        ensure!(m.is_dir(), "Unsafe directory or symlink");
        let trusted = m.uid() == uid() || m.uid() == root_owner;
        let sticky = m.mode() & 0o1000 != 0
            && (current == Path::new("/tmp") || current == Path::new("/var/tmp"));
        ensure!(
            (trusted && m.mode() & 0o022 == 0) || sticky,
            "Directory is writable by another account or has an unexpected owner"
        );
    }
    ensure!(
        path.symlink_metadata()?.uid() == uid(),
        "Destination must belong to this user"
    );
    Ok(())
}
pub fn sync_parent(path: &Path) -> Result<()> {
    File::open(path.parent().context("Expected a parent directory")?)?.sync_all()?;
    Ok(())
}
pub fn prepare(path: &Path) -> Result<NamedTempFile> {
    let parent = path.parent().context("Missing parent")?;
    secure_dir(parent, true)?;
    Ok(tempfile::Builder::new()
        .prefix(".verity-")
        .tempfile_in(parent)?)
}
pub fn create_file(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    let mut f = prepare(path)?;
    f.write_all(bytes)?;
    f.as_file()
        .set_permissions(fs::Permissions::from_mode(mode))?;
    f.as_file().sync_all()?;
    f.persist_noclobber(path).map_err(|e| e.error)?;
    sync_parent(path)
}
pub fn store<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let mut f = prepare(path)?;
    if let Ok(m) = path.symlink_metadata() {
        ensure!(
            m.is_file() && m.uid() == uid() && m.nlink() == 1,
            "Cannot replace unsafe state file"
        );
    }
    serde_json::to_writer(&mut f, value)?;
    f.write_all(b"\n")?;
    f.as_file().sync_all()?;
    f.persist(path).map_err(|e| e.error)?;
    sync_parent(path)
}
pub fn read_state(path: &Path, limit: u64) -> Result<Vec<u8>> {
    secure_dir(path.parent().context("Missing state directory")?, false)?;
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.uid() == uid() && meta.nlink() == 1 && meta.mode() & 0o022 == 0,
        "Unsafe state file"
    );
    read_bytes(path, limit)
}
pub fn load<T: DeserializeOwned + Default>(path: &Path, limit: u64) -> Result<T> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e.into()),
        Ok(_) => Ok(serde_json::from_slice(&read_state(path, limit)?)?),
    }
}
pub fn quarantine(path: &Path) -> Result<()> {
    secure_dir(path.parent().context("Missing state directory")?, false)?;
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.uid() == uid() && meta.nlink() == 1 && meta.mode() & 0o022 == 0,
        "Cannot preserve unsafe state"
    );
    let out = path.with_extension(format!("invalid-{}-{}", now(), std::process::id()));
    rustix::fs::renameat_with(
        rustix::fs::CWD,
        path,
        rustix::fs::CWD,
        out,
        rustix::fs::RenameFlags::NOREPLACE,
    )?;
    sync_parent(path)
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preference {
    pub previews: bool,
    pub manual: Option<PathBuf>,
    pub ignored: Option<String>,
    pub snooze_until: u64,
    /// A stable app + path identifier. Never a command or installation path.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track_only: Option<String>,
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
    Spectrum,
}

/// Stored independently so switching away from Spectrum keeps the user's accent.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SpectrumAccent {
    Blue,
    #[default]
    Purple,
    Pink,
    Coral,
    Tangerine,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TimeFormat {
    #[default]
    System,
    #[serde(rename = "12-hour")]
    Twelve,
    #[serde(rename = "24-hour")]
    TwentyFour,
}
/// Additional per-window zoom in logical pixels, on top of desktop scaling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u16", into = "u16")]
pub struct WindowScale(u16);

impl Default for WindowScale {
    fn default() -> Self {
        Self(100)
    }
}
impl TryFrom<u16> for WindowScale {
    type Error = &'static str;

    fn try_from(value: u16) -> Result<Self, Self::Error> {
        match value {
            100 | 125 | 150 | 175 | 200 => Ok(Self(value)),
            _ => Err("Choose a window scale from 100% to 200% in 25% steps"),
        }
    }
}
impl From<WindowScale> for u16 {
    fn from(value: WindowScale) -> Self {
        value.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub schema: u32,
    pub interval: u32,
    pub startup: bool,
    pub close_to_tray: bool,
    pub notifications: bool,
    // Older profiles that omitted the key followed the desktop.
    #[serde(default)]
    pub theme: Theme,
    pub spectrum_accent: SpectrumAccent,
    pub tray_scale: WindowScale,
    pub manager_scale: WindowScale,
    pub time_format: TimeFormat,
    pub apps: BTreeMap<App, Preference>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            schema: 1,
            interval: 60,
            startup: false,
            close_to_tray: true,
            notifications: true,
            theme: Theme::Spectrum,
            spectrum_accent: SpectrumAccent::default(),
            tray_scale: WindowScale::default(),
            manager_scale: WindowScale::default(),
            time_format: TimeFormat::System,
            apps: APPS.map(|app| (app, Preference::default())).into(),
        }
    }
}
// 0.1.2 treats an unknown theme as corruption of the whole profile. Keep
// its three theme names on disk so opening the previous AppImage after a
// rollback preserves update channels, holds, login and notification choices.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct StoredSettings {
    #[serde(flatten)]
    values: Settings,
    spectrum: bool,
}

impl Settings {
    pub(crate) fn persist(&self, paths: &Paths) -> Result<()> {
        if self.theme != Theme::Spectrum {
            return store(&paths.settings(), self);
        }
        let mut values = self.clone();
        values.theme = Theme::Dark;
        store(
            &paths.settings(),
            &StoredSettings {
                values,
                spectrum: true,
            },
        )
    }

    pub fn read(paths: &Paths) -> Result<Self> {
        let profile: StoredSettings = load(&paths.settings(), 128 * 1024)?;
        let mut s = profile.values;
        if profile.spectrum && s.theme == Theme::Dark {
            s.theme = Theme::Spectrum;
        }
        if s.schema == 0 {
            s.schema = 1;
        }
        ensure!(
            s.schema == 1,
            "Newer settings format. Existing file preserved."
        );
        if s.interval != 0 {
            s.interval = s.interval.clamp(15, 1440);
        }
        for app in APPS {
            let pref = s.apps.entry(app).or_default();
            if let Some(id) = &pref.track_only {
                ensure!(
                    id.len() == 24 && id.bytes().all(|b| b.is_ascii_hexdigit()),
                    "Invalid copy preference"
                );
            }
            if let Some(p) = &pref.manual {
                ensure!(valid_path(p), "Invalid application override");
            }
        }
        Ok(s)
    }
    /// Disable a previously reviewed shortcut for a different image without
    /// enabling the running copy, even temporarily. Keep the original until
    /// the opt-out is saved. Never restore over a new desktop entry.
    pub(crate) fn disable_reviewed_login(
        &mut self,
        paths: &Paths,
        review: &LoginReview,
    ) -> Result<()> {
        use rustix::fs::{CWD, RenameFlags, renameat_with};
        ensure!(self.startup, "Start at login is already off.");
        let path = paths.autostart();
        let tmp = prepare(&path)?;
        let parked = tmp.path().to_owned();
        tmp.close()?;
        let (old, previous) = paths.checked_login(review)?;
        renameat_with(CWD, &path, CWD, &parked, RenameFlags::NOREPLACE)?;
        let original = || {
            parked
                .symlink_metadata()
                .is_ok_and(|m| previous.matches(&m))
                && read_state(&parked, 8192).is_ok_and(|bytes| bytes == old)
        };
        let saved = (|| -> Result<()> {
            ensure!(
                original() && paths.attached(),
                "The login shortcut or running copy changed."
            );
            ensure!(
                Self::read(paths)? == *self,
                "Settings changed. Review the shortcut again."
            );
            let mut next = self.clone();
            next.startup = false;
            sync_parent(&path)?;
            next.persist(paths)?;
            *self = next;
            Ok(())
        })();
        if let Err(error) = saved {
            renameat_with(CWD, &parked, CWD, &path, RenameFlags::NOREPLACE).with_context(|| {
                format!(
                    "Could not restore login. Inspect {} and {}.",
                    path.display(),
                    parked.display()
                )
            })?;
            sync_parent(&path)?;
            return Err(error);
        }
        ensure!(
            original(),
            "Start at login is off. Inspect {} before removing it.",
            parked.display()
        );
        fs::remove_file(parked)?;
        sync_parent(&path)
    }

    pub fn save(&self, paths: &Paths, old: &Self) -> Result<()> {
        let login_changed = self.startup != old.startup;
        if login_changed {
            paths.set_login(self.startup)?;
        }
        if let Err(e) = self.persist(paths) {
            if login_changed {
                paths.set_login(old.startup)?;
            }
            return Err(e);
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub at: u64,
    pub app: App,
    pub instance: String,
    pub method: String,
    pub before: String,
    pub target: String,
    pub observed: Option<String>,
    pub integrity: String,
    pub outcome: String,
    pub message: String,
    /// Older records were already shown in full. Do not raise new alerts for them.
    #[serde(default)]
    pub needs_review: bool,
}
#[derive(Default, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct History {
    pub entries: Vec<HistoryEntry>,
    pub notified: BTreeMap<App, Vec<String>>,
    /// Never reuse an entry number when the list is cleared or truncated.
    recorded: u64,
}
impl History {
    pub fn newest(&self) -> u64 {
        self.recorded.max(self.entries.len() as u64)
    }
    pub fn record(&mut self, mut entry: HistoryEntry) {
        self.recorded = self.newest().saturating_add(1);
        entry.needs_review = entry.outcome == "Failed";
        // Only a new result for the very same installation supersedes an
        // earlier failure. A cancelled or skipped retry resolves nothing.
        if matches!(
            entry.outcome.as_str(),
            "Failed"
                | "Installed"
                | "Updated"
                | "Downgraded"
                | "Switched"
                | "Removed"
                | "Uninstalled"
                | "Restored"
        ) {
            for old in &mut self.entries {
                if old.app == entry.app && old.instance == entry.instance {
                    old.needs_review = false;
                }
            }
        }
        self.entries.insert(0, entry);
        self.entries.truncate(200);
    }
    pub fn acknowledge_failure(&mut self, id: u64) -> bool {
        let Some(index) = self.newest().checked_sub(id) else {
            return false;
        };
        self.entries.get_mut(index as usize).is_some_and(|entry| {
            entry.outcome == "Failed" && std::mem::take(&mut entry.needs_review)
        })
    }
    pub fn clear(&mut self) {
        self.recorded = self.newest();
        self.entries.clear();
    }
    pub fn first_notification(&mut self, app: App, target: String) -> bool {
        let list = self.notified.entry(app).or_default();
        if list.contains(&target) {
            return false;
        }
        list.insert(0, target);
        list.truncate(64);
        true
    }
}
pub type Receipts = BTreeMap<App, Vec<Proof>>;
pub struct Local {
    pub links: crate::coordination::Links,
    pub paths: Paths,
    pub settings: Settings,
    pub history: History,
    pub receipts: Receipts,
    pub warning: String,
    pub writable: bool,
}
fn recovered<T: Default>(
    p: &Path,
    result: Result<T>,
    warning: &mut String,
    writable: &mut bool,
) -> T {
    match result {
        Ok(t) => t,
        Err(_) => {
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            if quarantine(p).is_ok() {
                warning.push_str(&format!("Saved a damaged {name} as a separate backup. "));
            } else {
                warning.push_str(&format!("Cannot safely read {name}. Changes disabled. "));
                *writable = false;
            }
            T::default()
        }
    }
}
impl Local {
    pub fn read(paths: Paths) -> (Self, Cache) {
        let mut warning = String::new();
        let mut writable = true;
        let settings_result = Settings::read(&paths);
        let settings = if settings_result
            .as_ref()
            .err()
            .is_some_and(|e| e.to_string().starts_with("Newer settings"))
        {
            writable = false;
            warning.push_str("Newer settings format. Changes disabled. ");
            Settings::default()
        } else {
            recovered(
                &paths.settings(),
                settings_result,
                &mut warning,
                &mut writable,
            )
        };
        let history = recovered(
            &paths.history(),
            load(&paths.history(), 2 * 1024 * 1024),
            &mut warning,
            &mut writable,
        );
        let receipts = recovered(
            &paths.receipt_file(),
            load(&paths.receipt_file(), 4 * 1024 * 1024),
            &mut warning,
            &mut writable,
        );
        let cache = recovered(
            &paths.cache_file(),
            load(&paths.cache_file(), 64 * 1024 * 1024),
            &mut warning,
            &mut writable,
        );
        (
            Self {
                links: crate::coordination::Links::read(&paths),
                paths,
                settings,
                history,
                receipts,
                warning,
                writable,
            },
            cache,
        )
    }
    pub fn remember(&mut self, app: App, p: Proof) -> Result<()> {
        if !self.writable {
            bail!("State storage unavailable");
        }
        p.authenticate(app)?;
        let list = self.receipts.entry(app).or_default();
        if list.contains(&p) {
            return Ok(());
        }
        list.insert(0, p);
        list.truncate(96);
        store(&self.paths.receipt_file(), &self.receipts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_unresolved_unread_failures_require_attention() {
        let mut history = History::default();
        // Identical timestamps and separate copies must not confuse acknowledgements.
        let entry = |instance: &str, outcome: &str| HistoryEntry {
            at: 42,
            app: App::Vocum,
            instance: instance.into(),
            method: "AppImage".into(),
            before: "1.2.3".into(),
            target: "1.2.4".into(),
            observed: None,
            integrity: String::new(),
            outcome: outcome.into(),
            message: String::new(),
            needs_review: false,
        };
        let mut old = serde_json::to_value(entry("legacy", "Failed")).unwrap();
        old.as_object_mut().unwrap().remove("needs_review");
        history.entries.push(serde_json::from_value(old).unwrap());
        assert!(!history.entries[0].needs_review);
        history.record(entry("a", "Failed"));
        let first = history.newest();
        history.record(entry("b", "Failed"));
        history.record(entry("a", "Skipped"));
        history.record(entry("a", "Cancelled"));
        history = serde_json::from_value(serde_json::to_value(history).unwrap()).unwrap();
        assert!(history.acknowledge_failure(first));
        assert!(!history.acknowledge_failure(first));
        assert!(history.entries[2].needs_review);
        history.record(entry("a", "Updated"));
        assert!(history.entries[3].needs_review);
        history.record(entry("b", "Installed"));
        assert!(!history.entries.iter().any(|e| e.needs_review));
        history.record(entry("b", "Failed"));
        let stale = history.newest();
        history.clear();
        history.record(entry("b", "Failed"));
        assert!(!history.acknowledge_failure(stale));
        assert!(history.entries[0].needs_review);
        for _ in 0..200 {
            history.record(entry("a", "Detected"));
        }
        assert_eq!(history.entries.len(), 200);
        assert!(!history.acknowledge_failure(stale + 1));
        assert!(!history.entries.iter().any(|e| e.needs_review));
    }
    #[test]
    fn user_shortcut_never_overwrites_or_removes_unrelated_files() {
        let tmp = tempfile::tempdir().unwrap();
        let mut p = Paths::sandbox(tmp.path());
        assert!(p.set_menu(true).is_err());
        create_file(&p.executable, b"fixture", 0o700).unwrap();
        p.portable = Some(crate::linux::Identity::from(
            &p.executable.metadata().unwrap(),
        ));
        p.extract_login = true;
        let entry = p.menu_entry().unwrap();
        assert!(entry.contains("Verity AppImage\" --appimage-extract-and-run --manager"));
        assert!(entry.contains("X-Verity-Managed=true"));
        create_file(&p.menu_path(), b"external", 0o644).unwrap();
        assert!(p.set_menu(true).is_err());
        assert!(p.set_menu(false).is_err());
        assert_eq!(fs::read(p.menu_path()).unwrap(), b"external");
        assert!(!p.menu_icon().exists());
        fs::write(p.menu_path(), &entry).unwrap();
        create_file(&p.menu_icon(), b"other", 0o644).unwrap();
        assert!(!p.menu_installed());
        assert!(p.set_menu(false).is_err());
        fs::write(p.menu_icon(), App::Verity.icon()).unwrap();
        assert!(p.menu_installed());
        let prior = entry.replacen("[Desktop Entry]\n", "[Desktop Entry]\nVersion=1.5\n", 1);
        fs::write(p.menu_path(), &prior).unwrap();
        assert!(p.menu_installed());
        fs::write(p.menu_path(), prior + "Hidden=true\n").unwrap();
        assert!(!p.menu_installed());
        assert!(p.set_menu(false).is_err());
        fs::write(&p.executable, b"changed").unwrap();
        assert!(p.verify_current_image().is_err());
        assert!(p.set_login(true).is_err());
    }
    #[test]
    fn spectrum_is_the_fresh_default_and_preserves_older_preferences() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Paths::sandbox(tmp.path());
        let fresh = Settings::read(&paths).unwrap();
        assert_eq!(fresh.theme, Theme::Spectrum);
        assert_eq!(fresh.spectrum_accent, SpectrumAccent::Purple);
        fresh.persist(&paths).unwrap();
        assert_eq!(Settings::read(&paths).unwrap(), fresh);
        store(&paths.settings(), &serde_json::json!({"interval":120})).unwrap();
        assert_eq!(Settings::read(&paths).unwrap().theme, Theme::System);
        for original in ["System", "Light", "Dark"] {
            let old_profile = serde_json::json!({
                "theme":original, "interval":120, "time_format":"24-hour",
                "tray_scale":125, "manager_scale":150, "notifications":false,
                "apps":{"Vocum":{"previews":true}}
            });
            store(&paths.settings(), &old_profile).unwrap();
            let old = Settings::read(&paths).unwrap();
            assert_eq!(serde_json::to_value(old.theme).unwrap(), original);
            assert_eq!(old.spectrum_accent, SpectrumAccent::Purple);
            let mut settings = old.clone();
            for name in ["Blue", "Purple", "Pink", "Coral", "Tangerine"] {
                let accent = serde_json::from_value(serde_json::json!(name)).unwrap();
                for theme in [Theme::Spectrum, old.theme] {
                    let previous = settings.clone();
                    settings.theme = theme;
                    settings.spectrum_accent = accent;
                    settings.save(&paths, &previous).unwrap();
                    let stored: serde_json::Value = load(&paths.settings(), 128 * 1024).unwrap();
                    let legacy = if theme == Theme::Spectrum {
                        "Dark"
                    } else {
                        original
                    };
                    assert_eq!(stored["theme"], legacy);
                    assert_eq!(stored["spectrum"] == true, theme == Theme::Spectrum);
                    let saved = Settings::read(&paths).unwrap();
                    assert_eq!(
                        saved,
                        Settings {
                            theme,
                            spectrum_accent: accent,
                            ..old.clone()
                        }
                    );
                    assert_eq!(
                        serde_json::to_value(saved).unwrap()["spectrum_accent"],
                        name
                    );
                }
            }
        }
        assert!(serde_json::from_str::<Theme>(r#""Unknown""#).is_err());
        assert!(serde_json::from_str::<SpectrumAccent>(r##""#112233""##).is_err());
    }

    #[test]
    fn clock_preferences_round_trip_and_preserve_older_settings() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Paths::sandbox(tmp.path());
        create_file(
            &paths.settings(),
            br#"{"interval":120,"reduce_motion":true,"theme":"Dark"}"#,
            0o600,
        )
        .unwrap();
        let mut settings = Settings::read(&paths).unwrap();
        assert_eq!(settings.time_format, TimeFormat::System);
        for choice in ["12-hour", "24-hour", "System"] {
            let old = settings.clone();
            settings.time_format = serde_json::from_value(serde_json::json!(choice)).unwrap();
            settings.save(&paths, &old).unwrap();
            assert_eq!(Settings::read(&paths).unwrap(), settings);
            let saved = serde_json::to_value(&settings).unwrap();
            assert_eq!(saved["time_format"], choice);
            assert_eq!(saved["interval"], 120);
            assert_eq!(saved["theme"], "Dark");
            assert!(saved.get("reduce_motion").is_none());
        }
        assert!(serde_json::from_str::<TimeFormat>(r#""invalid""#).is_err());
    }
    #[test]
    fn window_scales_are_independent_and_backward_compatible() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Paths::sandbox(tmp.path());
        create_file(
            &paths.settings(),
            br#"{"interval":120,"theme":"Dark"}"#,
            0o600,
        )
        .unwrap();
        let mut settings = Settings::read(&paths).unwrap();
        assert_eq!(u16::from(settings.tray_scale), 100);
        assert_eq!(u16::from(settings.manager_scale), 100);
        for scale in [100, 125, 150, 175, 200] {
            let old = settings.clone();
            settings.tray_scale = WindowScale::try_from(scale).unwrap();
            settings.manager_scale = WindowScale::try_from(300 - scale).unwrap();
            settings.save(&paths, &old).unwrap();
            assert_eq!(Settings::read(&paths).unwrap(), settings);
            assert_eq!(settings.interval, 120);
        }
        for invalid in ["-100", "0", "124", "201", "65536", "1.25", "null"] {
            assert!(serde_json::from_str::<WindowScale>(invalid).is_err());
        }
    }
    #[test]
    fn login_notice_distinguishes_missing_moved_and_external_changes() {
        let dir = tempfile::tempdir().unwrap();
        let mut current = Paths::sandbox(dir.path());
        current.executable = dir.path().join("Verity.AppImage");
        create_file(&current.executable, b"fixture", 0o700).unwrap();
        current.portable = Some(crate::linux::Identity::from(
            &current.executable.metadata().unwrap(),
        ));
        let mut other = current.clone();
        other.executable = dir.path().join("Verity copy.AppImage");
        other.extract_login = true;
        assert!(
            current
                .login_status(true)
                .notice
                .contains("shortcut is missing")
        );
        assert!(current.login_status(false).notice.is_empty());
        let login = current.autostart();
        create_file(&login, current.login_entry().unwrap().as_bytes(), 0o600).unwrap();
        assert!(current.login_status(true).notice.is_empty());
        let saved = other.login_entry().unwrap();
        fs::write(&login, &saved).unwrap();
        assert!(
            current
                .login_status(true)
                .notice
                .contains("missing Verity copy")
        );
        create_file(&other.executable, b"other", 0o700).unwrap();
        assert!(
            current
                .login_status(true)
                .notice
                .contains("another Verity copy")
        );
        assert!(current.set_login(false).is_err());
        assert_eq!(fs::read_to_string(&login).unwrap(), saved);
        fs::write(&login, saved + "Hidden=true\n").unwrap();
        assert!(current.login_status(true).notice.contains("differs"));
        fs::remove_file(&current.executable).unwrap();
        assert!(!current.attached());
    }

    #[test]
    fn move_login_requires_unchanged_owned_entry_and_running_image() {
        let dir = tempfile::tempdir().unwrap();
        let mut current = Paths::sandbox(dir.path());
        current.executable = dir.path().join("Gear Lever/verity.appimage");
        create_file(&current.executable, b"current", 0o700).unwrap();
        current.portable = Some(crate::linux::Identity::from(
            &current.executable.metadata().unwrap(),
        ));
        let mut original = current.clone();
        original.executable = dir.path().join("Original Verity.AppImage");
        original.extract_login = true;
        create_file(&original.executable, b"earlier", 0o700).unwrap();
        let previous = original.login_entry().unwrap();
        let login = current.autostart();
        create_file(&login, previous.as_bytes(), 0o600).unwrap();
        let review = current.login_status(true).review.unwrap();
        assert_eq!(review.from, original.executable);
        assert!(current.login_status(false).review.is_none());
        assert!(current.use_current_at_login(&review).is_err());
        store(
            &current.settings(),
            &Settings {
                startup: true,
                ..Default::default()
            },
        )
        .unwrap();
        let edited = format!("{previous}Hidden=true\n");
        fs::write(&login, &edited).unwrap();
        assert!(current.login_status(true).review.is_none());
        assert!(current.use_current_at_login(&review).is_err());
        assert_eq!(fs::read_to_string(&login).unwrap(), edited);
        fs::remove_file(&login).unwrap();
        create_file(&login, previous.as_bytes(), 0o600).unwrap();
        assert!(current.use_current_at_login(&review).is_err());
        let fresh = current.login_status(true).review.unwrap();
        let mut wrong = fresh.clone();
        wrong.from = current.executable.clone();
        assert!(current.use_current_at_login(&wrong).is_err());
        assert_eq!(fs::read_to_string(&login).unwrap(), previous);
        current.use_current_at_login(&fresh).unwrap();
        assert!(current.login_status(true).notice.is_empty());
        assert_eq!(
            fs::read_to_string(&login).unwrap(),
            current.login_entry().unwrap()
        );
        assert_eq!(fs::read(&original.executable).unwrap(), b"earlier");
        assert_eq!(fs::read(&current.executable).unwrap(), b"current");
        assert!(current.use_current_at_login(&fresh).is_err());
        assert_eq!(login.parent().unwrap().read_dir().unwrap().count(), 1);
        fs::write(&login, &previous).unwrap();
        fs::remove_file(&original.executable).unwrap();
        let missing = current.login_status(true).review.unwrap();
        fs::write(&current.executable, b"changed").unwrap();
        assert!(current.use_current_at_login(&missing).is_err());
        assert_eq!(fs::read_to_string(&login).unwrap(), previous);
        let linked = dir.path().join("external");
        fs::rename(&login, &linked).unwrap();
        std::os::unix::fs::symlink(&linked, &login).unwrap();
        assert!(current.login_status(true).review.is_none());
        assert!(current.use_current_at_login(&missing).is_err());
        assert_eq!(fs::read_to_string(&linked).unwrap(), previous);
    }

    #[test]
    fn turn_off_reviewed_login_keeps_the_images_and_other_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = Paths::sandbox(dir.path());
        create_file(&p.executable, b"running", 0o700).unwrap();
        p.portable = Some(crate::linux::Identity::from(
            &p.executable.metadata().unwrap(),
        ));
        let mut old = p.clone();
        old.executable = dir.path().join("previous copy.AppImage");
        create_file(&old.executable, b"older", 0o700).unwrap();
        let entry = old.login_entry().unwrap();
        create_file(&p.autostart(), entry.as_bytes(), 0o600).unwrap();
        let mut settings = Settings {
            startup: true,
            interval: 720,
            ..Default::default()
        };
        store(&p.settings(), &settings).unwrap();
        let review = p.login_status(true).review.unwrap();
        let edited = format!("{entry}Hidden=true\n");
        fs::write(p.autostart(), &edited).unwrap();
        assert!(settings.disable_reviewed_login(&p, &review).is_err());
        assert_eq!(fs::read_to_string(p.autostart()).unwrap(), edited);
        assert!(settings.startup);
        fs::write(p.autostart(), &entry).unwrap();
        let fresh = p.login_status(true).review.unwrap();
        settings.interval = 120;
        assert!(settings.disable_reviewed_login(&p, &fresh).is_err());
        assert_eq!(fs::read_to_string(p.autostart()).unwrap(), entry);
        assert!(Settings::read(&p).unwrap().startup);
        settings.interval = 720;
        let fresh = p.login_status(true).review.unwrap();
        settings.disable_reviewed_login(&p, &fresh).unwrap();
        assert_eq!(
            p.autostart().parent().unwrap().read_dir().unwrap().count(),
            0
        );
        assert!(!settings.startup);
        assert_eq!(settings.interval, 720);
        assert_eq!(Settings::read(&p).unwrap(), settings);
        assert_eq!(fs::read(old.executable).unwrap(), b"older");
        assert_eq!(fs::read(&p.executable).unwrap(), b"running");
        assert!(settings.disable_reviewed_login(&p, &fresh).is_err());
    }

    #[test]
    fn atomic_settings_and_login() {
        let tmp = tempfile::tempdir().unwrap();
        let p = Paths::sandbox(tmp.path());
        let mut s = Settings {
            startup: true,
            interval: 15,
            ..Default::default()
        };
        s.save(&p, &Settings::default()).unwrap();
        assert_eq!(Settings::read(&p).unwrap(), s);
        let login = fs::read_to_string(p.autostart()).unwrap();
        assert!(login.contains("Verity AppImage\" --background"));
        let mut portable = p.clone();
        portable.extract_login = true;
        assert!(
            portable
                .login_entry()
                .unwrap()
                .contains(" --appimage-extract-and-run --background")
        );
        assert_eq!(p.settings().metadata().unwrap().mode() & 0o777, 0o600);
        p.set_login(false).unwrap();
        assert!(!p.autostart().exists());
        fs::write(p.autostart(), "unrelated").unwrap();
        assert!(p.set_login(true).is_err());
        assert!(p.set_login(false).is_err());
        s.interval = 1;
        store(&p.settings(), &s).unwrap();
        assert_eq!(Settings::read(&p).unwrap().interval, 15);
    }
    #[test]
    fn corrupt_settings_and_notifications() {
        let tmp = tempfile::tempdir().unwrap();
        let p = Paths::sandbox(tmp.path());
        create_file(&p.settings(), b"broken", 0o600).unwrap();
        let (mut local, _) = Local::read(p.clone());
        assert!(!local.warning.is_empty());
        assert!(local.history.first_notification(App::Vocum, "1.2.4".into()));
        assert!(!local.history.first_notification(App::Vocum, "1.2.4".into()));
        assert!(!p.settings().exists());
        store(
            &p.settings(),
            &Settings {
                schema: 3,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!Local::read(p.clone()).0.writable);
        assert!(p.settings().exists());
    }
}
