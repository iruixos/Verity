use super::{
    Identity, Instance, Method, fingerprint,
    host::{detach, host_command},
};
use crate::catalog::App;
use crate::state::{regular, uid};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    os::{
        fd::AsRawFd,
        unix::{fs::MetadataExt, process::CommandExt},
    },
    path::Path,
};

/// Only open a directory from the current inventory, never a desktop
/// entry or app file, including when the copy itself is unverified.
pub fn reveal(i: &Instance) -> Result<()> {
    let parent = i
        .path
        .parent()
        .context("Installation location unavailable")?;
    ensure!(i.method != Method::Flatpak, "Use your Flatpak manager.");
    reveal_directory(parent)
}

pub(crate) fn reveal_directory(parent: &Path) -> Result<()> {
    ensure!(
        crate::state::valid_path(parent) && parent.canonicalize()? == parent && parent.is_dir(),
        "Open the installation directory in your file manager."
    );
    let mut cmd = host_command("/usr/bin/xdg-open");
    cmd.arg(parent);
    detach(cmd)
}

/// Open the selected file without following a link and launch exactly that
/// inode. No argument is copied from Exec, GitHub or the settings file.
pub(super) fn start(instance: &Instance, extract: bool) -> Result<std::process::Child> {
    ensure!(
        instance.launchable(),
        "No verified launch target for this installation."
    );
    let id = instance
        .identity
        .as_ref()
        .context("Missing file identity")?;
    let mut file = regular(&instance.path)?;
    ensure!(
        Identity::from(&file.metadata()?) == *id,
        "Application changed. Check again."
    );
    if let Some(image) = &instance.image {
        image.matches_header(&mut file)?;
        ensure!(
            fingerprint(&mut file)? == image.target.sha256,
            "Installed image has changed."
        );
    } else {
        ensure!(
            matches!(instance.method, Method::Pacman | Method::Rpm)
                && instance.path == Path::new("/usr/bin/vocum")
                && file.metadata()?.uid() == 0,
            "Unexpected native executable"
        );
    }
    ensure!(
        Identity::from(&file.metadata()?) == *id,
        "File changed during verification."
    );
    let mut command = host_command(format!("/proc/self/fd/{}", file.as_raw_fd()));
    command.arg0(&instance.path);
    if instance.method == Method::GearLever {
        command.env("DESKTOPINTEGRATION", "1");
    }
    if extract && instance.image.is_some() {
        command.arg("--appimage-extract-and-run");
    }
    super::host::spawn(command)
}

pub(crate) fn mounted_program(app: App, path: &Path) -> bool {
    let relative = match app {
        App::LinkWatch => "usr/lib/linkwatch/linkwatch",
        App::DiskLens => "usr/bin/disklens",
        App::Vocum => "usr/bin/vocum",
        App::Verity => "usr/bin/verity",
    };
    path.ends_with(relative)
        && path.ancestors().any(|p| {
            p.file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.starts_with(".mount_") || s.starts_with("appimage_extracted_"))
        })
}

pub fn running(identity: &Identity, app: App) -> Result<bool> {
    for entry in fs::read_dir("/proc")?.flatten() {
        if !entry
            .file_name()
            .as_encoded_bytes()
            .iter()
            .all(u8::is_ascii_digit)
        {
            continue;
        }
        if !entry.metadata().is_ok_and(|m| m.uid() == uid()) {
            continue;
        }
        if fs::metadata(entry.path().join("exe")).is_ok_and(|m| identity.matches(&m)) {
            return Ok(true);
        }
        if fs::read_link(entry.path().join("exe")).is_ok_and(|exe| mounted_program(app, &exe)) {
            return Ok(true);
        }
        // A FUSE runtime may own the image while its GUI runs from the mount.
        // Official supervisors also hold a shared flock. Process environments
        // and command lines are never opened.
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mounted_executables() {
        let p = Path::new("/tmp/.mount_example/usr/bin/disklens");
        assert!(mounted_program(App::DiskLens, p));
        assert!(!mounted_program(App::Vocum, p));
        assert!(!mounted_program(App::Vocum, Path::new("/usr/bin/vocum")));
        assert!(mounted_program(
            App::LinkWatch,
            Path::new("/tmp/appimage_extracted_example/usr/lib/linkwatch/linkwatch")
        ));
    }
}
