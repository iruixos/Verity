//! Bounded, read-only probes. No discovered executable is run as a probe.
use super::host::probe;
use crate::{
    catalog::{APPS, App, Build, vocum_package},
    state::{self, Paths, Receipts, Settings, read_bytes, regular, uid},
    trust::{self, Image, Index},
};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, Metadata},
    io::{Read, Seek},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Missing,
    Managed,
    Standalone,
    GearLever,
    GearRecord,
    Pacman,
    Dpkg,
    Rpm,
    Flatpak,
    Manual,
    Unknown,
    SelfMonitor,
}
impl Method {
    pub fn label(self) -> &'static str {
        match self {
            Self::Missing => "Not installed",
            Self::Managed => "AppImage · Verity",
            Self::Standalone => "Standalone AppImage",
            Self::GearLever => "Gear Lever",
            Self::GearRecord => "Unlinked AppImage",
            Self::Pacman => "pacman",
            Self::Dpkg => "Debian package",
            Self::Rpm => "RPM",
            Self::Flatpak => "Flatpak",
            Self::Manual => "Manual install",
            Self::Unknown => "Unconfirmed",
            Self::SelfMonitor => "Verity",
        }
    }
    pub fn guidance(self) -> &'static str {
        match self {
            Self::Pacman | Self::Dpkg => {
                "Use the original package source. This is the upstream release. Package availability can differ."
            }
            Self::Rpm => {
                "Update through your distribution or image deployment workflow. Verity does not layer or replace RPMs."
            }
            Self::Flatpak => {
                "Use the Flatpak installation that owns this copy. Check its configured origin for updates."
            }
            Self::GearLever => {
                "Manage this copy in Gear Lever. Replace the existing entry there to preserve desktop integration."
            }
            Self::GearRecord => {
                "Gear Lever has a saved record but no matching menu launcher. To list the file there, open it with Gear Lever and review its integration, then rescan. Verity will not replace this file."
            }
            Self::SelfMonitor => {
                "Use the original installation method. Only the running, verified Verity AppImage can update and restart here."
            }
            Self::Manual => {
                "Use the original installation instructions. Verity cannot safely replace this installation."
            }
            Self::Unknown => {
                "Locate a trusted AppImage in Settings or use the original installer. No file will be replaced."
            }
            _ => "Verity needs a verified, compatible AppImage.",
        }
    }
    pub fn replaceable(self) -> bool {
        matches!(self, Self::Managed | Self::Standalone)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub dev: u64,
    pub ino: u64,
    pub mode: u32,
    pub size: u64,
    pub ctime: (i64, i64),
}
impl Identity {
    pub fn from(m: &Metadata) -> Self {
        Self {
            dev: m.dev(),
            ino: m.ino(),
            mode: m.mode() & 0o7777,
            size: m.len(),
            ctime: (m.ctime(), m.ctime_nsec()),
        }
    }
    pub fn matches(&self, m: &Metadata) -> bool {
        self.dev == m.dev() && self.ino == m.ino()
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Instance {
    pub app: App,
    pub method: Method,
    pub path: PathBuf,
    pub build: Option<Build>,
    pub confidence: String,
    pub image: Option<Image>,
    pub identity: Option<Identity>,
    pub manual: bool,
    pub architecture: String,
    /// Desktop entries pointing to this exact path. Never used as commands.
    pub launchers: Vec<PathBuf>,
    pub gear: Option<super::gear::Entry>,
}
impl Instance {
    pub fn basic(
        app: App,
        method: Method,
        path: PathBuf,
        build: Option<Build>,
        confidence: &str,
    ) -> Self {
        Self {
            app,
            method,
            path,
            build,
            confidence: confidence.into(),
            image: None,
            identity: None,
            manual: false,
            architecture: "Unknown".into(),
            launchers: Vec::new(),
            gear: None,
        }
    }
    pub fn missing(app: App) -> Self {
        Self::basic(
            app,
            Method::Missing,
            PathBuf::new(),
            None,
            "No match in the known locations",
        )
    }
    pub fn installed(&self) -> bool {
        self.method != Method::Missing
    }
    pub fn local_version(&self) -> String {
        self.build.as_ref().map(|v| v.label()).unwrap_or_else(|| {
            if self.installed() {
                "Unknown"
            } else {
                "Not installed"
            }
            .to_owned()
        })
    }
    pub fn id(&self) -> String {
        let mut value = self.app.name().as_bytes().to_vec();
        value.extend(self.path.as_os_str().as_encoded_bytes());
        trust::sha256(&value)[..24].to_owned()
    }
    pub(crate) fn current_verity(&self, paths: &Paths) -> bool {
        self.app == App::Verity
            && (self.method == Method::SelfMonitor
                || self.path == paths.executable && paths.portable.is_some() && paths.attached())
    }
    // Never expose Verity to the normal replacement, migration or version picker.
    pub(crate) fn restartable(&self) -> bool {
        self.app == App::Verity
            && self.identity.is_some()
            && self.image.as_ref().is_some_and(|i| {
                i.app == App::Verity && !i.historical && Some(&i.build) == self.build.as_ref()
            })
            && match self.method {
                Method::Standalone => self.gear.is_none(),
                Method::GearLever => self.gear.is_some(),
                _ => false,
            }
    }
    /// Gear Lever retains exclusive responsibility for its own files.
    pub fn supports_update(&self) -> bool {
        self.app != App::Verity
            && (self.method.replaceable()
                || (self.method == Method::GearLever && self.gear.is_some()))
    }
    pub fn launchable(&self) -> bool {
        if self.app == App::Verity {
            return false;
        }
        (self.image.is_some()
            && matches!(
                self.method,
                Method::Managed | Method::Standalone | Method::GearLever | Method::GearRecord
            ))
            || matches!(self.method, Method::Pacman | Method::Rpm) && self.identity.is_some()
    }
}

pub fn fingerprint(file: &mut File) -> Result<String> {
    file.rewind()?;
    let mut h = Sha256::new();
    let mut buf = vec![0; 256 * 1024];
    let mut total = 0;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        ensure!(total <= trust::MAX_IMAGE, "Image exceeds the size limit");
        h.update(&buf[..n]);
    }
    Ok(trust::hex(&h.finalize()))
}

pub fn known_index(receipts: &Receipts) -> Index {
    let mut index = trust::bundled().clone();
    for (app, list) in receipts {
        for proof in list.iter().take(96) {
            let _ = trust::add_proof(&mut index, proof, *app);
        }
    }
    index
}
fn read_text(p: &Path) -> Option<String> {
    String::from_utf8(read_bytes(p, 256 * 1024).ok()?).ok()
}
fn app_name(name: &str) -> Option<App> {
    let lower = name.to_ascii_lowercase();
    let key = lower
        .trim_end_matches(".desktop")
        .trim_end_matches(".appimage");
    let key = key
        .strip_prefix("iruixos_")
        .or_else(|| key.strip_prefix("iruixos "))
        .or_else(|| key.strip_prefix("org.iruixos."))
        .unwrap_or(key);
    if key.contains("sampler") {
        return None;
    }
    APPS.into_iter().find(|app| {
        key == app.slug()
            || key
                .strip_prefix(app.slug())
                .is_some_and(|s| s.starts_with('-') || matches!(s, " beta" | "_beta" | ".beta"))
    })
}
fn image_ext(p: &Path) -> bool {
    p.extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("appimage"))
}

/// A deliberately tiny recognizer. Exec is never evaluated, even for launch.
fn desktop_hint(text: &str) -> Option<(App, PathBuf, bool)> {
    let mut fields = BTreeMap::new();
    let mut group = false;
    for line in text.lines() {
        if line.starts_with('[') {
            group = line == "[Desktop Entry]";
            continue;
        }
        if group
            && let Some((k, v)) = line.split_once('=')
            && fields.insert(k, v).is_some()
        {
            return None;
        }
    }
    let app = app_name(fields.get("Name")?).or_else(|| app_name(fields.get("X-AppImage-Name")?))?;
    let exec = *fields.get("Exec")?;
    let gear = exec.starts_with("env DESKTOPINTEGRATION=1 ");
    let path = exec
        .strip_prefix("env DESKTOPINTEGRATION=1 ")
        .or_else(|| {
            (app == App::Vocum)
                .then(|| exec.strip_prefix("/usr/bin/env -- "))
                .flatten()
        })
        .unwrap_or(exec);
    let path = if app == App::Vocum {
        [
            " --login-filter-stable",
            " --login-filter-beta",
            " --login-stable",
            " --login-beta",
            " --login-filter",
        ]
        .iter()
        .find_map(|s| path.strip_suffix(s))
        .unwrap_or(path)
    } else {
        path
    };
    let path = path
        .strip_suffix(" --login")
        .or_else(|| path.strip_suffix(" --manager"))
        .or_else(|| path.strip_suffix(" --background"))
        .unwrap_or(path);
    let path = path
        .strip_suffix(" --appimage-extract-and-run")
        .unwrap_or(path);
    let path = if let Some(s) = path.strip_prefix('"') {
        s.strip_suffix('"')?
    } else {
        if path.contains(char::is_whitespace) {
            return None;
        }
        path
    };
    if path.contains(['%', '"', '\u{60}', '$', ';', '|', '\\', '\n', '\r', '&']) {
        return None;
    }
    let p = PathBuf::from(path);
    let native = matches!(app, App::Vocum | App::DiskLens)
        && !gear
        && exec == path
        && p.file_name().is_some_and(|file| file == app.slug());
    if !state::valid_path(&p)
        || (!image_ext(&p) && !native)
        || fields.get("TryExec").is_some_and(|s| *s != path)
    {
        return None;
    }
    Some((app, p, gear))
}
fn gear_entries(p: &Paths) -> BTreeMap<PathBuf, App> {
    let mut entries = BTreeMap::new();
    for file in [
        p.home
            .join(".var/app/it.mijorus.gearlever/config/gearlever.conf"),
        p.config.join("gearlever.conf"),
    ] {
        let Some(text) = read_text(&file) else {
            continue;
        };
        let mut name = None;
        for line in text.lines() {
            if line.starts_with('[') {
                name = None;
            }
            if let Some(n) = line.strip_prefix("name = ") {
                name = app_name(n);
            }
            if p.portable.is_some()
                && line.split_once('=').is_some_and(|(key, value)| {
                    key.trim() == "file_path" && Path::new(value.trim()) == p.executable
                })
            {
                entries.insert(p.executable.clone(), App::Verity);
                continue;
            }
            if let (Some(app), Some(path)) = (name, line.strip_prefix("file_path = ")) {
                let path = PathBuf::from(path);
                if state::valid_path(&path) && image_ext(&path) {
                    entries.insert(path, app);
                }
            }
        }
    }
    entries
}

// Public GitHub digests for the standalone DiskLens executables, including
// the identical binary in the audited tarballs. Identification only. These
// are never authorization to launch, install or replace a native executable.
#[derive(serde::Deserialize)]
struct NativeAsset {
    tag: String,
    name: String,
    size: u64,
    sha256: String,
}
fn disklens_assets() -> &'static [NativeAsset] {
    static NATIVE: std::sync::OnceLock<Vec<NativeAsset>> = std::sync::OnceLock::new();
    NATIVE.get_or_init(|| {
        serde_json::from_str(include_str!(
            "../../../../resources/manifests/disklens-native.json"
        ))
        .expect("audited DiskLens assets")
    })
}
fn detect_native_disklens(m: &Metadata, file: &mut File) -> Result<Option<Build>> {
    let records = disklens_assets();
    if records.iter().any(|r| r.size == m.len()) {
        let hash = fingerprint(file)?;
        if let Some(r) = records
            .iter()
            .find(|r| r.size == m.len() && r.sha256 == hash)
        {
            let mut build = App::DiskLens.parse_tag(&r.tag)?;
            build.revision = 1;
            return Ok(Some(build));
        }
    }
    Ok(None)
}

fn candidates(
    paths: &Paths,
    settings: &Settings,
    launchers: &mut BTreeMap<PathBuf, Vec<PathBuf>>,
) -> BTreeMap<PathBuf, (App, bool)> {
    let mut paths_found = BTreeMap::new();
    for app in APPS.into_iter().filter(|a| *a != App::Verity) {
        paths_found.insert(paths.managed(app), (app, false));
        if let Some(manual) = settings.apps.get(&app).and_then(|s| s.manual.as_ref()) {
            paths_found.insert(manual.clone(), (app, false));
        }
    }
    for dir in [
        paths.home.join("Applications"),
        paths.home.join("AppImages"),
    ] {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for e in entries.take(1024).flatten() {
            if image_ext(&e.path())
                && let Some(app) = e.file_name().to_str().and_then(app_name)
            {
                paths_found.entry(e.path()).or_insert((app, false));
            } else if e.file_name() == "disklens"
                || disklens_assets()
                    .iter()
                    .any(|r| e.file_name() == r.name.as_str())
            {
                let path = e.path();
                if let Ok(kind) = e.file_type() {
                    let native = if kind.is_dir() {
                        path.join("disklens")
                    } else {
                        path
                    };
                    if native
                        .symlink_metadata()
                        .is_ok_and(|m| m.is_file() && m.mode() & 0o111 != 0)
                    {
                        paths_found.entry(native).or_insert((App::DiskLens, false));
                    }
                }
            }
        }
    }
    for dir in [
        paths.data.join("applications"),
        paths.config.join("autostart"),
    ] {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for e in entries.take(1024).flatten() {
            if e.path().extension().is_none_or(|s| s != "desktop") {
                continue;
            }
            let Some(text) = read_text(&e.path()) else {
                continue;
            };
            // A custom or damaged manager entry cannot establish ownership,
            // but must still veto the standalone update path.
            if paths.portable.is_some()
                && text.contains(paths.executable.to_string_lossy().as_ref())
                && (text.contains("DESKTOPINTEGRATION=")
                    || text.contains("X-AppImage-")
                    || text.contains("AppImageLauncher"))
            {
                paths_found.insert(paths.executable.clone(), (App::Verity, true));
            }
            let Some((app, path, gear)) = desktop_hint(&text) else {
                continue;
            };
            if state::valid_path(&e.path()) {
                launchers.entry(path.clone()).or_default().push(e.path());
            }
            paths_found
                .entry(path)
                .and_modify(|item| item.1 |= gear)
                .or_insert((app, gear));
        }
    }
    for (path, app) in gear_entries(paths) {
        paths_found.insert(path, (app, true));
    }
    paths_found
}

pub fn inspect_image(
    paths: &Paths,
    app: App,
    path: &Path,
    gear: bool,
    index: &Index,
) -> Result<Instance> {
    ensure!(
        state::valid_path(path) && path.canonicalize()? == path,
        "Symlink or ambiguous path"
    );
    let mut file = regular(path)?;
    let m = file.metadata()?;
    ensure!(
        m.uid() == uid() && m.nlink() == 1 && m.mode() & 0o6022 == 0 && m.mode() & 0o100 != 0,
        "File ownership or permissions are unsafe"
    );
    ensure!(m.len() <= trust::MAX_IMAGE, "Image is too large");
    let id = Identity::from(&m);
    let mut found = Instance::basic(
        app,
        Method::Unknown,
        path.to_owned(),
        None,
        "Version not proven. Filename and launcher version ignored.",
    );
    found.identity = Some(id.clone());
    if gear {
        found.method = Method::GearLever;
    } else if app == App::DiskLens
        && let Some(version) = detect_native_disklens(&m, &mut file)?
    {
        found.method = Method::Manual;
        found.build = Some(version);
        found.architecture = "x86_64".into();
        found.confidence =
            "Exact SHA-256 matches an official native DiskLens asset. Monitor only.".into();
    }
    if index
        .values()
        .any(|img| img.app == app && img.target.size == m.len())
    {
        let digest = fingerprint(&mut file)?;
        if let Some(image) = index
            .get(&digest)
            .filter(|image| image.app == app && image.target.size == m.len())
        {
            image.matches_header(&mut file)?;
            let standalone = path.starts_with(&paths.home)
                && state::secure_dir(path.parent().context("Invalid image location")?, false)
                    .is_ok();
            found.method = if gear {
                Method::GearLever
            } else if path == paths.managed(app) {
                Method::Managed
            } else if standalone {
                Method::Standalone
            } else {
                Method::Manual
            };
            found.confidence = if image.historical {
                "Exact SHA-256 matches the publisher’s signed historical list. No in-app updater. Manage this copy in Verity."
            }else{
                "Exact SHA-256 and embedded identity match a publisher-signed build"
            }.into();
            found.image = Some(image.clone());
            found.build = Some(image.build.clone());
            found.architecture = image.target.edition.clone();
        }
    }
    ensure!(
        Identity::from(&path.symlink_metadata()?) == id,
        "File changed during discovery"
    );
    Ok(found)
}

fn linkwatch_source(paths: &Paths, instances: &mut Vec<Instance>) {
    for root in ["iruixos-linkwatch", "iruixos-linkwatch-beta"] {
        let dir = paths.data.join(root);
        let path = dir.join("linkwatch-launch");
        if !path.is_file() {
            continue;
        }
        let version = read_text(&dir.join("linkwatch/core.py")).and_then(|s| {
            let mut versions = s
                .lines()
                .filter_map(|l| l.strip_prefix("VERSION = '")?.strip_suffix('\''));
            let v = versions.next()?;
            if versions.next().is_some() {
                return None;
            }
            App::LinkWatch.parse_version(v, 1).ok()
        });
        instances.push(Instance::basic(
            App::LinkWatch,
            Method::Manual,
            path,
            version,
            "Local source metadata only. Code was not executed.",
        ));
    }
}
fn native_vocum(path: &Path, method: Method, owner: &str, version: &str) -> Option<Instance> {
    if owner.trim() != "vocum" || !matches!(method, Method::Pacman | Method::Rpm) {
        return None;
    }
    let metadata = path.symlink_metadata().ok()?;
    if !metadata.is_file() {
        return None;
    }
    let mut found = Instance::basic(
        App::Vocum,
        method,
        path.to_owned(),
        vocum_package(version, method == Method::Rpm),
        &format!("Package database confirms vocum {version} owns this file"),
    );
    // Report the installed ELF's architecture rather than the host's.
    let mut header = [0; 20];
    if regular(path)
        .and_then(|mut f| Ok(f.read_exact(&mut header)?))
        .is_ok()
        && header.starts_with(b"\x7fELF\x02\x01")
    {
        found.architecture = match u16::from_le_bytes([header[18], header[19]]) {
            62 => "x86_64",
            183 => "aarch64",
            _ => "Unknown",
        }
        .into();
    }
    if metadata.uid() == 0 && metadata.mode() & 0o6022 == 0 && metadata.mode() & 0o111 != 0 {
        found.identity = Some(Identity::from(&metadata));
    }
    Some(found)
}
// Flatpak can keep several branches installed under one application ID.
// Preserve each installed ref. A malformed or unavailable listing is never
// permission to treat the application as absent.
fn flatpaks(scope: &str, dir: &Path, listing: &str) -> Vec<Instance> {
    let component = |s: &str| {
        !s.is_empty()
            && s.len() <= 255
            && !s.starts_with('.')
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    };
    let mut copies = BTreeMap::new();
    for row in listing.lines() {
        let Some(row) = row.strip_prefix("com.iruixos.Vocum\t") else {
            continue;
        };
        let mut fields = row.split('\t');
        let (Some(arch), Some(branch)) = (fields.next(), fields.next()) else {
            continue;
        };
        let version = fields.next().unwrap_or_default();
        if !component(arch) || !component(branch) || fields.next().is_some() {
            continue;
        }
        let location = dir.join(arch).join(branch);
        if !location.join("active").is_dir() {
            continue;
        }
        let mut copy = Instance::basic(
            App::Vocum,
            Method::Flatpak,
            location.clone(),
            App::Vocum.parse_version(version, 1).ok(),
            &format!("Flatpak {scope} installation · com.iruixos.Vocum · {branch}"),
        );
        copy.architecture = arch.to_owned();
        copies
            .entry(location)
            .and_modify(|other: &mut Instance| other.build = None)
            .or_insert(copy);
    }
    if copies.is_empty() && dir.join("current/active").is_dir() {
        return vec![Instance::basic(
            App::Vocum,
            Method::Flatpak,
            dir.to_owned(),
            None,
            &format!("Flatpak {scope} installation · com.iruixos.Vocum · metadata unavailable"),
        )];
    }
    copies.into_values().collect()
}

// Recognise only the paths and package IDs we distribute. A database
// result is descriptive. It never grants write access to a system file.
fn package_owner(path: &str, expected: &str) -> Option<(Method, String)> {
    let query = |program: &str, args: &[&str]| probe(program, args).map(|s| s.trim().to_owned());
    if query("/usr/bin/pacman", &["-Qoq", "--", path]).as_deref() == Some(expected) {
        let info = query("/usr/bin/pacman", &["-Q", expected])?;
        let (name, version) = info.split_once(' ')?;
        return (name == expected).then(|| (Method::Pacman, version.to_owned()));
    }
    // The desktop DEB is a Verity package. The DiskLens helper, for
    // example, conveys no ownership of the desktop application.
    if expected == "verity"
        && let Some(owner) = query("/usr/bin/dpkg-query", &["-S", "--", path])
    {
        let (name, file) = owner.split_once(": ")?;
        if file == path && matches!(name, "verity" | "verity:amd64") {
            let version = query("/usr/bin/dpkg-query", &["-W", "-f=${Version}", name])?;
            return Some((Method::Dpkg, version));
        }
    }
    let info = query(
        "/usr/bin/rpm",
        &[
            "--dbpath",
            super::rpm_directory()?,
            "-qf",
            "--qf",
            "%{NAME} %{VERSION}-%{RELEASE}",
            path,
        ],
    )?;
    let (name, version) = info.split_once(' ')?;
    (name == expected).then(|| (Method::Rpm, version.to_owned()))
}

fn verity_package(version: &str) -> Option<Build> {
    let (version, release) = version.rsplit_once('-')?;
    let revision = release.split('.').next()?.parse::<u32>().ok()?;
    if revision == 0 {
        return None;
    }
    App::Verity.parse_version(version, revision).ok()
}

fn native(paths: &Paths, instances: &mut Vec<Instance>) {
    let vocum = "/usr/bin/vocum";
    let path = Path::new(vocum);
    if path.is_file() {
        let owned = package_owner(vocum, "vocum")
            .and_then(|(method, version)| native_vocum(path, method, "vocum", &version));
        instances.push(owned.unwrap_or_else(|| {
            Instance::basic(
                App::Vocum,
                Method::Unknown,
                path.into(),
                None,
                "Unknown system owner. Use your installation manager.",
            )
        }));
    }
    // Only the published Vocum Flatpak ID is audited. Distro-specific
    // disklens-admin packages contain a helper, never the desktop app.
    for (scope, root) in [
        ("user", paths.data.join("flatpak")),
        ("system", PathBuf::from("/var/lib/flatpak")),
    ] {
        let dir = root.join("app/com.iruixos.Vocum");
        if !dir.is_dir() {
            continue;
        }
        let listing = probe(
            "/usr/bin/flatpak",
            &[
                "list",
                "--app",
                &format!("--{scope}"),
                "--columns=application,arch,branch,version",
            ],
        )
        .unwrap_or_default();
        instances.extend(flatpaks(scope, &dir, &listing));
    }
}

fn matches_running(paths: &Paths, other: &Instance) -> bool {
    let (Some(running), Some(candidate)) = (&paths.portable, &other.identity) else {
        return false;
    };
    if candidate.size != running.size {
        return false;
    }
    let checked_hash = |path: &Path, expected: &Identity| -> Result<String> {
        let mut file = regular(path)?;
        ensure!(
            Identity::from(&file.metadata()?) == *expected,
            "AppImage changed"
        );
        let hash = fingerprint(&mut file)?;
        ensure!(
            Identity::from(&file.metadata()?) == *expected
                && Identity::from(&path.symlink_metadata()?) == *expected,
            "AppImage changed"
        );
        Ok(hash)
    };
    // Cache only a digest of the exact image we launched, never a filename,
    // mtime or launcher version. Rehash every candidate on every rescan.
    if paths.portable_digest.get().is_none()
        && let Ok(hash) = checked_hash(&paths.executable, running)
    {
        let _ = paths.portable_digest.set(hash);
    }
    paths
        .portable_digest
        .get()
        .is_some_and(|hash| checked_hash(&other.path, candidate).is_ok_and(|v| v == *hash))
}

fn gear_launcher(paths: &Paths, found: &Instance) -> bool {
    let menu = paths.data.join("applications");
    found.launchers.iter().any(|launcher| {
        let Some(text) = read_text(launcher) else {
            return false;
        };
        launcher.parent() == Some(&menu)
            && desktop_hint(&text)
                .is_some_and(|(app, path, gear)| gear && app == found.app && path == found.path)
            && text
                .lines()
                .skip_while(|line| *line != "[Desktop Entry]")
                .skip(1)
                .take_while(|line| !line.starts_with('['))
                .any(|line| {
                    line.strip_prefix("TryExec=")
                        .is_some_and(|p| Path::new(p) == found.path)
                })
    })
}

pub fn discover(paths: &Paths, settings: &Settings, index: &Index, system: bool) -> Vec<Instance> {
    discover_version(paths, settings, index, system, crate::VERSION)
}

/// The restart helper must re-detect the new image before it can launch it.
pub(crate) fn discover_version(
    paths: &Paths,
    settings: &Settings,
    index: &Index,
    system: bool,
    version: &str,
) -> Vec<Instance> {
    let mut result = Vec::new();
    if system {
        native(paths, &mut result);
    }
    linkwatch_source(paths, &mut result);
    let mut seen = result
        .iter()
        .map(|i| i.path.clone())
        .collect::<BTreeSet<_>>();
    let mut launchers = BTreeMap::new();
    let mut integrated = false;
    let attached = paths.attached();
    for (path, (app, gear)) in candidates(paths, settings, &mut launchers) {
        if path == paths.executable && attached {
            integrated = gear;
            continue;
        }
        if path.symlink_metadata().is_err() {
            continue;
        }
        let manual = settings
            .apps
            .get(&app)
            .is_some_and(|p| p.manual.as_ref() == Some(&path));
        if !image_ext(&path) && !manual && app != App::DiskLens {
            if path
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.mode() & 0o111 != 0)
                && seen.insert(path.clone())
            {
                result.push(Instance::basic(
                    app,
                    Method::Manual,
                    path,
                    None,
                    "Local desktop shortcut only. Version and owner unconfirmed.",
                ));
            }
            continue;
        }
        let mut found = inspect_image(paths, app, &path, gear, index).unwrap_or_else(|_| {
            Instance::basic(
                app,
                Method::Unknown,
                path.clone(),
                None,
                "Unsafe, changed or unreadable image. Check its location and ownership.",
            )
        });
        found.manual = manual;
        if app == App::Verity && matches_running(paths, &found) {
            found.build = app.parse_version(version, 1).ok();
            found.architecture = std::env::consts::ARCH.into();
            found.confidence =
                "SHA-256 matches the Verity AppImage used to start this session.".into();
            if found.method == Method::Unknown {
                found.method = Method::Standalone;
            }
        }
        if seen.insert(found.path.clone()) {
            result.push(found);
        }
    }
    let native_path = "/usr/bin/verity";
    let native = PathBuf::from(native_path);
    let owner = (system && native.is_file())
        .then(|| package_owner(native_path, "verity"))
        .flatten();
    for app in APPS {
        if app == App::Verity {
            // A removed outer file is a running session, not another
            // installation. Keep self-monitoring if no other copy remains.
            if !attached && result.iter().any(|i| i.app == App::Verity) {
                continue;
            }
            let mut verity = Instance::basic(
                app,
                Method::SelfMonitor,
                paths.executable.clone(),
                app.parse_version(version, 1).ok(),
                "Running Verity build",
            );
            if paths.executable == native
                && let Some((method, version)) = &owner
            {
                verity.confidence = format!(
                    "Running Verity build · {} owns the installed file ({version})",
                    method.label()
                );
            } else if !attached {
                verity.confidence =
                    "Running session only. The AppImage on disk changed or was removed.".into();
            } else if integrated
                && launchers.get(&paths.executable).is_some_and(|list| {
                    list.iter()
                        .any(|p| p.parent() == Some(&paths.data.join("applications")))
                })
            {
                verity.confidence = "Running Verity AppImage · integrated by Gear Lever".into();
            } else if paths.portable.is_some() {
                verity.confidence = "Running Verity AppImage".into();
            }
            if paths.portable.is_some()
                && attached
                && let Ok(found) = inspect_image(paths, app, &paths.executable, integrated, index)
                && found.identity == paths.portable
                && found.build == verity.build
                && found.image.is_some()
            {
                verity = found;
                verity.confidence = "Running Verity AppImage · publisher signature, SHA-256 and build identity verified".into();
            }
            verity.architecture = std::env::consts::ARCH.into();
            result.push(verity);
        } else if !result.iter().any(|r| r.app == app) {
            result.push(Instance::missing(app));
        }
    }
    // Inventory the native manager alongside a running portable release.
    if system && paths.executable != native && native.is_file() && seen.insert(native.clone()) {
        let (method, build, confidence) = if let Some((method, version)) = owner {
            (
                method,
                verity_package(&version),
                format!("Package database confirms verity {version} owns this file"),
            )
        } else {
            (
                Method::Unknown,
                None,
                "System installation. Check the installed version with its package manager.".into(),
            )
        };
        result.push(Instance::basic(
            App::Verity,
            method,
            native,
            build,
            &confidence,
        ));
    }
    for found in &mut result {
        found.launchers = launchers.remove(&found.path).unwrap_or_default();
        found.launchers.sort();
        if found.method == Method::GearLever && !gear_launcher(paths, found) {
            found.method = Method::GearRecord;
            found
                .confidence
                .push_str(" Gear Lever reference only. No matching menu launcher was found.");
        }
    }
    super::gear::associate(paths, &mut result);
    result.sort_by_key(|i| (i.app, !i.current_verity(paths)));
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    #[test]
    fn native_verity_uses_the_packaging_revision() {
        for version in ["0.1.0-1", "0.1.0-1.fc44"] {
            assert_eq!(verity_package(version).unwrap().label(), "0.1.0");
        }
        assert_eq!(verity_package("0.1.0-2").unwrap().label(), "0.1.0 r2");
        for version in ["0.1.0", "0.1.0-0", "1:0.1.0-1", "0.1.0-xyz"] {
            assert!(verity_package(version).is_none());
        }
    }
    #[test]
    fn removed_verity_does_not_leave_a_phantom_copy_or_lend_a_version_to_different_bytes() {
        let home = tempfile::tempdir().unwrap();
        let mut p = Paths::sandbox(home.path());
        p.executable = p.home.join("AppImages/verity.appimage");
        let other = p.home.join("release/Verity-0.1.0-x86_64.AppImage");
        for file in [&p.executable, &other] {
            state::create_file(file, b"same", 0o700).unwrap();
        }
        p.portable = Some(Identity::from(&p.executable.metadata().unwrap()));
        state::create_file(
            &p.autostart(),
            format!(
                "[Desktop Entry]\nName=Verity\nExec=\"{}\" --background\n",
                other.display()
            )
            .as_bytes(),
            0o600,
        )
        .unwrap();
        let scan = || {
            discover(&p, &Settings::default(), &Index::new(), false)
                .into_iter()
                .filter(|i| i.app == App::Verity)
                .collect::<Vec<_>>()
        };
        let first = scan();
        assert_eq!(first.len(), 2);
        assert!(first.iter().all(|i| i.local_version() == crate::VERSION));
        fs::remove_file(&p.executable).unwrap();
        let after = scan();
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].path, other);
        assert_eq!(after[0].local_version(), crate::VERSION);
        assert!(!after[0].launchable() && !after[0].supports_update());
        fs::write(&other, b"edit").unwrap();
        let replaced = scan();
        assert_eq!(replaced.len(), 1);
        assert_eq!(replaced[0].method, Method::Unknown);
        assert!(replaced[0].build.is_none());
        fs::remove_file(other).unwrap();
        let detached = scan();
        assert_eq!(detached.len(), 1);
        assert_eq!(detached[0].method, Method::SelfMonitor);
        assert!(!p.attached());
    }

    #[test]
    fn stale_gear_records_are_never_writable_or_mistaken_for_integration() {
        let temp = tempfile::tempdir().unwrap();
        let paths = Paths::sandbox(temp.path());
        let target = paths.home.join("AppImages/iruixos_linkwatch_beta.appimage");
        let desktop = paths.data.join("applications/iruixos_linkwatch.desktop");
        state::create_file(&target, b"unknown", 0o700).unwrap();
        state::create_file(
            &paths.config.join("gearlever.conf"),
            format!(
                "[record]\nname = iruixos LinkWatch\nfile_path = {}\n",
                target.display()
            )
            .as_bytes(),
            0o600,
        )
        .unwrap();
        let scan = || {
            discover(&paths, &Settings::default(), &Index::new(), false)
                .into_iter()
                .find(|i| i.app == App::LinkWatch)
                .unwrap()
        };
        let stale = scan();
        assert_eq!(stale.method, Method::GearRecord);
        assert!(stale.gear.is_none() && !stale.supports_update() && !stale.launchable());
        let command = format!(
            "[Desktop Entry]\nName=iruixos LinkWatch\nExec=env DESKTOPINTEGRATION=1 {}\n",
            target.display()
        );
        let check = format!("TryExec={}\n", target.display());
        state::create_file(
            &desktop,
            format!("{command}[Desktop Action Other]\n{check}").as_bytes(),
            0o600,
        )
        .unwrap();
        assert_eq!(scan().method, Method::GearRecord);
        fs::write(&desktop, format!("{command}{check}")).unwrap();
        assert_eq!(scan().method, Method::GearLever);
        assert!(!scan().supports_update());
        fs::remove_file(desktop).unwrap();
        assert_eq!(scan().method, Method::GearRecord);
        fs::remove_file(target).unwrap();
        assert_eq!(scan().method, Method::Missing);
    }

    #[test]
    fn vocum_login_entries_follow_only_the_exact_copy() {
        for flag in ["--login-stable", "--login-filter-beta"] {
            let text = format!(
                "[Desktop Entry]\nName=Vocum Beta\nTryExec=/home/test/Vocum.AppImage\nExec=/usr/bin/env -- \"/home/test/Vocum.AppImage\" --appimage-extract-and-run {flag}\n"
            );
            assert_eq!(
                desktop_hint(&text),
                Some((
                    App::Vocum,
                    PathBuf::from("/home/test/Vocum.AppImage"),
                    false
                ))
            );
            assert!(desktop_hint(&text.replace("env --", "env SECRET=anything --")).is_none());
        }
    }

    #[test]
    fn absent_and_untrusted_images() {
        let home = tempfile::tempdir().unwrap();
        let p = Paths::sandbox(home.path());
        let s = Settings::default();
        let scan = || discover(&p, &s, &Index::new(), false);
        assert_eq!(scan().iter().filter(|r| r.installed()).count(), 1);
        let file = home.path().join("Applications/Vocum-9.9.9.AppImage");
        state::create_file(&file, b"#!/bin/sh\nexit 42", 0o700).unwrap();
        let mut rows = scan();
        let image = rows.iter().find(|r| r.app == App::Vocum).unwrap();
        assert!(image.build.is_none() && !image.launchable());
        let native = native_vocum(&file, Method::Pacman, "vocum", "1.2.4-1").unwrap();
        assert_eq!(native.local_version(), "1.2.4");
        assert!(!native.method.replaceable());
        rows.push(native);
        assert_eq!(rows.iter().filter(|i| i.app == App::Vocum).count(), 2);
        assert!(native_vocum(&file, Method::Pacman, "other", "1.2.4-1").is_none());
        let alias = home.path().join("alias");
        symlink(file, &alias).unwrap();
        assert!(inspect_image(&p, App::Vocum, &alias, false, &Index::new()).is_err());
    }
    #[test]
    fn native_records_and_linkwatch_source() {
        let mut hashes = BTreeSet::new();
        for record in disklens_assets() {
            assert!(hashes.insert(&record.sha256) && trust::valid_hash(&record.sha256));
            assert!(!record.name.contains('/') && record.size > 0);
            App::DiskLens.parse_tag(&record.tag).unwrap();
        }
        let tmp = tempfile::tempdir().unwrap();
        let paths = Paths::sandbox(tmp.path());
        let root = paths.data.join("iruixos-linkwatch");
        state::create_file(&root.join("linkwatch-launch"), b"exit 99", 0o700).unwrap();
        let src = root.join("linkwatch/core.py");
        state::create_file(&src, b"VERSION = '1.1.1'\nraise RuntimeError()\n", 0o600).unwrap();
        let probe = || {
            let mut entries = Vec::new();
            linkwatch_source(&paths, &mut entries);
            entries.remove(0)
        };
        let found = probe();
        assert_eq!(found.local_version(), "1.1.1");
        assert!(!found.launchable() && !found.method.replaceable());
        fs::write(src, "VERSION = '1.1.1'\nVERSION = '1.1.2'").unwrap();
        assert!(probe().build.is_none());
    }

    #[test]
    fn flatpak_branches_and_architectures_remain_distinct_and_external() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        for path in ["x86_64/stable", "x86_64/beta", "current"] {
            fs::create_dir_all(dir.join(path).join("active")).unwrap();
        }
        let one = "com.iruixos.Vocum\tx86_64\tstable\t1.2.4";
        let two = "com.iruixos.Vocum\tx86_64\tbeta\t1.3.0beta15";
        let all = flatpaks(
            "user",
            dir,
            &format!("{one}\n{two}\ncom.iruixos.Vocum\t..\tbad\t1.0.0"),
        );
        assert_eq!(all.len(), 2);
        assert_ne!(all[0].id(), all[1].id());
        assert!(all.iter().all(|i| i.architecture == "x86_64"
            && i.build.is_some()
            && !i.method.replaceable()
            && !i.launchable()));
        assert_eq!(all[1].local_version(), "1.2.4");
        for listing in [
            String::new(),
            format!("{one}\n{one}"),
            String::from("other.app.ID\tx86_64\tstable\t1.2.4"),
        ] {
            let rows = flatpaks("system", dir, &listing);
            assert_eq!(rows.len(), 1);
            assert!(rows[0].build.is_none());
        }
    }
    #[test]
    fn no_shell_desktop_entries() {
        let row = |exec: &str| {
            desktop_hint(&format!(
                "[Desktop Entry]\nName=iruixos DiskLens\nExec={exec}"
            ))
        };
        assert!(
            row("env DESKTOPINTEGRATION=1 /home/u/DiskLens.appimage")
                .unwrap()
                .2
        );
        assert!(row("\"/home/u/my file.AppImage\"").is_some());
        for cmd in [
            "sh -c evil",
            "/tmp/a.AppImage ; evil",
            "/tmp/../a.AppImage",
            "env KEY=evil /tmp/a.AppImage",
            "/tmp/$bad.AppImage",
        ] {
            assert!(row(cmd).is_none());
        }
        assert!(app_name("vocum_sampler.appimage").is_none());
        assert!(row("/home/u/DiskLens/disklens").is_some());
        assert!(row("/home/u/DiskLens/disklens --anything").is_none());
        assert!(row("/usr/bin/vocum").is_none());
    }
}
