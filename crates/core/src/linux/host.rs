use crate::{catalog::App, state::read_bytes};
use anyhow::{Result, bail, ensure};
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Default)]
pub struct Platform {
    pub distro: String,
    pub family: String,
    pub immutable: bool,
    pub sandboxed: bool,
    pub arch: String,
    pub glibc: u32,
    pub v3: bool,
    pub extract: bool,
    pub nvidia: bool,
    pub audio: bool,
    pub system_qt: bool,
    pub disk_sandbox: bool,
}
pub fn parse_os(text: &str, ostree: bool) -> (String, String, bool) {
    let props: BTreeMap<_, _> = text
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k, v.trim_matches(['\'', '"'])))
        .collect();
    let id = props.get("ID").copied().unwrap_or("linux");
    let variant = props.get("VARIANT_ID").copied().unwrap_or_default();
    let family = std::iter::once(id)
        .chain(props.get("ID_LIKE").unwrap_or(&"").split_ascii_whitespace())
        .find_map(|s| match s {
            "arch" | "cachyos" | "endeavouros" | "manjaro" => Some("Arch"),
            "debian" | "ubuntu" | "linuxmint" | "pop" | "kubuntu" => Some("Debian"),
            "rhel"
            | "fedora"
            | "bazzite"
            | "suse"
            | "opensuse"
            | "opensuse-tumbleweed"
            | "opensuse-leap" => Some("RPM"),
            _ => None,
        })
        .unwrap_or("Linux");
    let immutable = ostree
        || matches!(id, "bazzite" | "opensuse-microos" | "aeon" | "kalpa")
        || matches!(
            variant,
            "kinoite" | "silverblue" | "sericea" | "onyx" | "atomic"
        );
    (
        props
            .get("PRETTY_NAME")
            .copied()
            .unwrap_or(id)
            .chars()
            .take(80)
            .collect(),
        family.into(),
        immutable,
    )
}

/// Only fixed, absolute system tools are allowed. Avoid environment overrides
/// from a bundled AppImage. No user command lines, login shell or stdin.
struct Query {
    status: std::process::ExitStatus,
    stdout: String,
    stderr: String,
}

fn query(program: &str, args: &[&str]) -> Option<Query> {
    let p = Path::new(program);
    if !p.is_absolute() || !p.is_file() {
        return None;
    }
    let mut cmd = Command::new(p);
    cmd.args(args)
        .env_clear()
        .env("LC_ALL", "C")
        .env("PATH", "/usr/bin:/bin");
    if program == "/usr/bin/flatpak"
        && let Some(data) = std::env::var_os("XDG_DATA_HOME").filter(|v| Path::new(v).is_absolute())
    {
        cmd.env("XDG_DATA_HOME", data);
    }
    let mut child = cmd
        .env("HOME", std::env::var_os("HOME")?)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    fn drain(pipe: impl Read + Send + 'static) -> std::thread::JoinHandle<Option<String>> {
        std::thread::spawn(move || {
            let mut out = String::new();
            pipe.take(128 * 1024 + 1).read_to_string(&mut out).ok()?;
            (out.len() <= 128 * 1024).then_some(out)
        })
    }
    let stdout = drain(child.stdout.take()?);
    let stderr = drain(child.stderr.take()?);
    let start = Instant::now();
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return Some(Query {
                status,
                stdout: stdout.join().ok()??,
                stderr: stderr.join().ok()??,
            });
        }
        if start.elapsed() > Duration::from_secs(3) {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
pub(super) fn probe(program: &str, args: &[&str]) -> Option<String> {
    let r = query(program, args)?;
    r.status.success().then_some(r.stdout)
}

// Try creating and immediately dropping a ruleset requiring ABI 3. No
// restrictions are applied to this process or to any other process.
fn can_use_disk_sandbox() -> bool {
    use landlock::{AccessFs, CompatLevel, Compatible, Ruleset, RulesetAttr};
    Path::new("/proc/sys/kernel/seccomp/actions_avail").is_file()
        && Ruleset::default()
            .set_compatibility(CompatLevel::HardRequirement)
            .handle_access(AccessFs::Truncate)
            .and_then(|r| r.create())
            .is_ok()
}

fn pyside() -> bool {
    let Ok(bin) = fs::canonicalize("/usr/bin/python3") else {
        return false;
    };
    let Some(python) = bin.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let Some(minor) = python
        .strip_prefix("python3.")
        .and_then(|s| s.parse::<u16>().ok())
    else {
        return false;
    };
    if minor < 10 {
        return false;
    }
    let site = PathBuf::from("/usr/lib")
        .join(python)
        .join("site-packages/PySide6");
    let Ok(raw) = read_bytes(&site.join("_config.py"), 16 * 1024) else {
        return false;
    };
    let version = String::from_utf8_lossy(&raw).lines().find_map(|s| {
        s.strip_prefix("version = \"6.")?
            .split('.')
            .next()?
            .parse::<u16>()
            .ok()
    });
    version.is_some_and(|minor| minor >= 4)
        && ["QtWidgets", "QtNetwork", "QtSvg"]
            .iter()
            .all(|part| site.join(format!("{part}.abi3.so")).is_file())
}

pub fn requires_extraction() -> bool {
    rustix::fs::access(
        "/dev/fuse",
        rustix::fs::Access::READ_OK | rustix::fs::Access::WRITE_OK,
    )
    .is_err()
}

impl Platform {
    pub fn current() -> Self {
        let os = fs::read_to_string("/etc/os-release")
            .or_else(|_| fs::read_to_string("/usr/lib/os-release"))
            .unwrap_or_default();
        let (distro, family, immutable) = parse_os(&os, Path::new("/run/ostree-booted").exists());
        let glibc = probe("/usr/bin/getconf", &["GNU_LIBC_VERSION"])
            .and_then(|s| s.trim().strip_prefix("glibc 2.")?.parse().ok())
            .unwrap_or(0);
        #[cfg(target_arch = "x86_64")]
        let v3 = std::is_x86_feature_detected!("avx2")
            && std::is_x86_feature_detected!("bmi1")
            && std::is_x86_feature_detected!("bmi2")
            && std::is_x86_feature_detected!("fma")
            && std::is_x86_feature_detected!("f16c")
            && std::is_x86_feature_detected!("lzcnt")
            && std::is_x86_feature_detected!("movbe")
            && std::is_x86_feature_detected!("sse4.2")
            && std::is_x86_feature_detected!("popcnt")
            && std::is_x86_feature_detected!("cmpxchg16b");
        #[cfg(not(target_arch = "x86_64"))]
        let v3 = false;
        let disk_sandbox = can_use_disk_sandbox();
        let audio = ["/usr/bin/pipewire", "/usr/bin/wireplumber"]
            .iter()
            .all(|file| Path::new(file).is_file());
        Self {
            distro,
            family,
            immutable,
            arch: std::env::consts::ARCH.into(),
            sandboxed: Path::new("/.flatpak-info").exists() || std::env::var_os("SNAP").is_some(),
            glibc,
            v3,
            extract: requires_extraction(),
            nvidia: Path::new("/dev/nvidiactl").exists(),
            system_qt: pyside(),
            disk_sandbox,
            audio,
        }
    }
    pub fn description(&self) -> String {
        format!(
            "{} · {}{} · {} · {}",
            self.distro,
            self.family,
            if self.immutable {
                " · image-based"
            } else {
                ""
            },
            self.arch,
            if self.glibc == 0 {
                "unknown libc".to_string()
            } else {
                format!("glibc 2.{}", self.glibc)
            }
        )
    }
    pub fn supports(&self, app: App, edition: &str, version: &semver::Version) -> Result<()> {
        ensure!(
            self.arch == "x86_64",
            "Only Linux x86-64 editions have been audited."
        );
        ensure!(
            !self.sandboxed,
            "Sandboxed session. Use the host installation manager."
        );
        ensure!(app.editions().contains(&edition), "Unsupported edition");
        if app == App::Vocum {
            ensure!(
                self.audio,
                "Vocum needs a PipeWire and WirePlumber installation."
            );
        }
        if edition == "x86_64-v3" {
            ensure!(self.v3, "This edition requires an x86-64-v3 CPU.");
        }
        let glibc = match (app, edition) {
            (App::LinkWatch | App::Verity, "x86_64") => 36,
            (App::LinkWatch, "x86_64-v3") => 44,
            (App::LinkWatch, "x86_64-system-qt") => {
                ensure!(
                    self.system_qt,
                    "The audited system Python and PySide6 modules were not found."
                );
                36
            }
            (App::DiskLens, "x86_64") => {
                ensure!(
                    self.disk_sandbox,
                    "Cannot confirm DiskLens requirements for Landlock and seccomp."
                );
                39
            }
            (App::Vocum, "x86_64" | "x86_64-v3") if (version.major, version.minor) >= (1, 3) => 39,
            (App::Vocum, "x86_64-v3") => {
                ensure!(
                    self.nvidia,
                    "This stable Vocum build needs an NVIDIA CUDA driver and PipeWire."
                );
                43
            }
            (App::Vocum, "x86_64-system-libs") => bail!(
                "Use Vocum’s updater for system-libs. Its KDE and audio runtime requirements need manual checks."
            ),
            _ => bail!("No audited installer for this edition."),
        };
        ensure!(self.glibc >= glibc, "Requires glibc 2.{glibc} or newer.");
        Ok(())
    }
}
pub fn requirements(app: App, version: &semver::Version, edition: &str) -> &'static str {
    match app {
        App::LinkWatch if edition == "x86_64-system-qt" => {
            "Smaller build for system Python 3.10+ and PySide6 6.4+. The traffic helper is separate."
        }
        App::LinkWatch if edition == "x86_64-v3" => {
            "Optimized build for x86-64-v3 and glibc 2.44+. The traffic helper is separate."
        }
        App::LinkWatch => {
            "Portable build with bundled Qt. Requires glibc 2.36+, Fontconfig, Expat, GLib 2.74+ and desktop graphics. The traffic helper is separate."
        }
        App::DiskLens => {
            "Requires glibc 2.39+, working Landlock ABI 3+, seccomp, Fontconfig and desktop graphics. The optional admin helper is left alone."
        }
        App::Vocum if version == &semver::Version::new(1, 3, 0) && edition == "x86_64" => {
            "Recommended for new installs. Requires glibc 2.39+, PipeWire, WirePlumber and desktop graphics. Cadence can run on the CPU. Temporal requires NVIDIA CUDA."
        }
        App::Vocum if version == &semver::Version::new(1, 3, 0) && edition == "x86_64-v3" => {
            "For existing v3 installations. Verity checks for an x86-64-v3 CPU, glibc 2.39+, PipeWire and WirePlumber. Cadence can run on the CPU. Temporal requires NVIDIA CUDA."
        }
        App::Vocum if (version.major, version.minor) >= (1, 3) => {
            "Requires PipeWire with WirePlumber and desktop graphics. Temporal needs a supported CUDA driver."
        }
        App::Vocum => {
            "Requires x86-64-v3, glibc 2.43+, NVIDIA CUDA compute capability 5.2+, PipeWire with WirePlumber and desktop graphics."
        }
        App::Verity => {
            "Requires glibc 2.36+ and desktop graphics. This update keeps the current installation path."
        }
    }
}

pub fn open_folder(path: &Path) -> Result<()> {
    ensure!(path.is_dir(), "Cache directory unavailable");
    let mut command = host_command("/usr/bin/xdg-open");
    command.arg(path);
    detach(command)
}
pub fn open_website() -> Result<()> {
    let mut command = host_command("/usr/bin/xdg-open");
    command.arg("https://iruixos.com");
    detach(command)
}
pub fn open_release(app: App, tag: Option<&str>) -> Result<()> {
    let url = if let Some(tag) = tag {
        app.parse_tag(tag)?;
        format!("{}/releases/tag/{tag}", app.repo())
    } else {
        format!("{}/releases", app.repo())
    };
    let mut command = host_command("/usr/bin/xdg-open");
    command.arg(url);
    detach(command)
}
pub(crate) fn host_command(path: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut cmd = Command::new(path);
    for name in [
        "VERITY_RESTART_V1",
        "VERITY_RESTORED_V1",
        "APPIMAGE_SILENT_INSTALL",
        "APPIMAGE_MOUNT_DIR",
        "QML_IMPORT_PATH",
        "APPIMAGE",
        "APPDIR",
        "ARGV0",
        "OWD",
        "APPIMAGE_EXTRACT_AND_RUN",
        "APPIMAGE_MOUNT",
        "LD_LIBRARY_PATH",
        "LD_PRELOAD",
        "QT_PLUGIN_PATH",
        "QT_QPA_PLATFORM_PLUGIN_PATH",
        "QML2_IMPORT_PATH",
        "PYTHONHOME",
        "PYTHONPATH",
    ] {
        cmd.env_remove(name);
    }
    cmd
}
pub(super) fn spawn(mut cmd: Command) -> Result<std::process::Child> {
    Ok(cmd
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?)
}
pub(super) fn detach(cmd: Command) -> Result<()> {
    let mut child = spawn(cmd)?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

pub(super) fn rpm_directory() -> Option<&'static str> {
    // Only query a real host database. Running rpm -q on distributions
    // without one can otherwise create an empty database under HOME.
    ["/usr/lib/sysimage/rpm", "/var/lib/rpm"]
        .into_iter()
        .find(|dir| {
            ["rpmdb.sqlite", "Packages", "Packages.db"]
                .iter()
                .any(|file| Path::new(dir).join(file).is_file())
        })
}

fn unowned(program: &str, path: &str, result: &Query) -> bool {
    if result.status.code() != Some(1) {
        return false;
    }
    let (out, err) = (
        result.stdout.trim_end_matches('\n'),
        result.stderr.trim_end_matches('\n'),
    );
    match program {
        "/usr/bin/pacman" => out.is_empty() && err == format!("error: No package owns {path}"),
        "/usr/bin/dpkg-query" => {
            out.is_empty() && err == format!("dpkg-query: no path found matching pattern {path}")
        }
        "/usr/bin/rpm" => {
            // rpm 6 queries the package index even when a file is absent.
            // The exact ENOENT diagnostic is valid only for a genuinely
            // absent, unowned path. A missing but owned path returns success.
            (err.is_empty() && out == format!("file {path} is not owned by any package"))
                || (out.is_empty()
                    && err == format!("error: file {path}: No such file or directory")
                    && Path::new(path)
                        .symlink_metadata()
                        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound))
        }
        _ => false,
    }
}

/// A home-directory file may still be package-owned. A database error
/// is not evidence of an unowned image, even if the exit code is 1.
pub fn check_ownership(path: &Path) -> Result<()> {
    let name = path
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("Unsupported installation path"))?;
    ensure!(
        !name.contains(['*', '?', '[', ']', '\\'])
            && !name.chars().any(char::is_control)
            && !name.contains("/flatpak/")
            && !name.contains("/.var/app/"),
        "Managed or ambiguous path"
    );
    let check = |program: &str, args: &[&str]| -> Result<()> {
        let r = query(program, args).ok_or_else(|| {
            anyhow::anyhow!(
                "Package ownership check unavailable. Review the original installation."
            )
        })?;
        ensure!(
            !r.status.success(),
            "A system package owns this path. Use its package manager."
        );
        ensure!(
            unowned(program, name, &r),
            "Package ownership is uncertain. Review the original installation."
        );
        Ok(())
    };
    if Path::new("/var/lib/pacman/local").exists() || Path::new("/usr/bin/pacman").is_file() {
        check("/usr/bin/pacman", &["-Qoq", "--", name])?;
    }
    if Path::new("/var/lib/dpkg/status").is_file() {
        check("/usr/bin/dpkg-query", &["-S", "--", name])?;
    }
    if let Some(dir) = rpm_directory() {
        check(
            "/usr/bin/rpm",
            &["--dbpath", dir, "-q", "--path", "--", name],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ownership_diagnostics() {
        use std::os::unix::process::ExitStatusExt;
        let path = "/tmp/App Image";
        for (p, out, err) in [
            (
                "/usr/bin/pacman",
                "",
                "error: No package owns /tmp/App Image",
            ),
            (
                "/usr/bin/dpkg-query",
                "",
                "dpkg-query: no path found matching pattern /tmp/App Image",
            ),
            (
                "/usr/bin/rpm",
                "file /tmp/App Image is not owned by any package",
                "",
            ),
        ] {
            let mut q = Query {
                status: std::process::ExitStatus::from_raw(1 << 8),
                stdout: out.into(),
                stderr: err.into(),
            };
            assert!(unowned(p, path, &q));
            assert!(!unowned(p, "/tmp/other", &q));
            q.stderr.push_str("database unavailable");
            assert!(!unowned(p, path, &q));
        }
    }
    #[test]
    fn rpm_absent_path_is_not_an_error_for_net_new_files() {
        use std::os::unix::process::ExitStatusExt;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("missing.AppImage");
        let name = path.to_str().unwrap();
        let mut q = Query {
            status: std::process::ExitStatus::from_raw(1 << 8),
            stdout: String::new(),
            stderr: format!("error: file {name}: No such file or directory\n"),
        };
        assert!(unowned("/usr/bin/rpm", name, &q));
        fs::write(&path, b"conflict").unwrap();
        assert!(!unowned("/usr/bin/rpm", name, &q));
        q.status = std::process::ExitStatus::from_raw(0);
        assert!(!unowned("/usr/bin/rpm", name, &q));
    }

    #[test]
    fn distribution_matrix() {
        for (id, expected) in [
            ("arch", "Arch"),
            ("cachyos", "Arch"),
            ("endeavouros", "Arch"),
            ("manjaro", "Arch"),
            ("ubuntu", "Debian"),
            ("kubuntu", "Debian"),
            ("debian", "Debian"),
            ("linuxmint", "Debian"),
            ("pop", "Debian"),
            ("opensuse-tumbleweed", "RPM"),
            ("fedora", "RPM"),
            ("bazzite", "RPM"),
        ] {
            let (_, family, immutable) = parse_os(&format!("ID=\"{id}\""), false);
            assert_eq!(family, expected);
            assert_eq!(immutable, id == "bazzite");
        }
        assert!(parse_os("ID=fedora\nVARIANT_ID=kinoite", false).2);
        assert!(parse_os("ID=fedora\nVARIANT_ID=silverblue", false).2);
        assert!(parse_os("ID=unknown", true).2);
    }
    #[test]
    fn incompatible_hosts() {
        let mut p = Platform {
            arch: "aarch64".into(),
            glibc: 44,
            ..Default::default()
        };
        let version = semver::Version::new(1, 2, 4);
        assert!(p.supports(App::LinkWatch, "x86_64", &version).is_err());
        p.arch = "x86_64".into();
        assert!(p.supports(App::LinkWatch, "x86_64", &version).is_ok());
        assert!(p.supports(App::Vocum, "x86_64-v3", &version).is_err());
        p.glibc = 35;
        assert!(p.supports(App::LinkWatch, "x86_64", &version).is_err());
        p.glibc = 44;
        p.sandboxed = true;
        assert!(p.supports(App::LinkWatch, "x86_64", &version).is_err());
    }
}
