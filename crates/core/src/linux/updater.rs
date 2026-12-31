//! Respect the app's own recovery and replay decisions. Verity never takes
//! over its pending files, rewrites its records, or attempts to repair them.
use crate::{
    state::{read_bytes, uid},
    trust::{Image, sha256, valid_hash},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Deserializer};
use std::{
    fs::File,
    io::ErrorKind,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(untagged)]
enum Record {
    Stable(u64, u64, u64, u64, String),
    Full(u64, u64, u64, u64, u64, u64, String),
}
fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    #[serde(default, deserialize_with = "present")]
    highest: Option<Record>,
    #[serde(default, deserialize_with = "present")]
    highest_preview: Option<Record>,
    #[serde(default, deserialize_with = "present")]
    failed: Option<String>,
    #[serde(default, deserialize_with = "present")]
    trial: Option<[String; 2]>,
}
fn directory(dest: &Path, target: &Image) -> Result<PathBuf> {
    let key = sha256(target.app.public_key()?);
    let file = dest
        .file_name()
        .and_then(|s| s.to_str())
        .context("Unknown AppImage filename")?;
    let token = sha256(
        [file, "stable", &target.target.edition, &key]
            .join("\0")
            .as_bytes(),
    );
    Ok(dest.with_file_name(format!(".{}-update-{}", target.app.slug(), &token[..20])))
}

fn check(state: State, target: &Image, selected: bool) -> Result<()> {
    ensure!(
        state.trial.is_none(),
        "Open the app to finish its interrupted update first."
    );
    if let Some(hash) = state.failed {
        ensure!(
            valid_hash(&hash) && hash != target.target.sha256,
            "The app’s updater reported a failed build. Review it in the app."
        );
    }
    let v = &target.build.version;
    let (stage, serial) = match v.pre.as_str().split_once('.') {
        None if v.pre.is_empty() => (3, 0),
        Some(("alpha", n)) => (0, n.parse::<u64>()?),
        Some(("beta", n)) => (1, n.parse::<u64>()?),
        Some(("rc", n)) => (2, n.parse::<u64>()?),
        _ => bail!("Unsupported pre-release"),
    };
    let build = [
        v.major,
        v.minor,
        v.patch,
        stage,
        serial,
        u64::from(target.build.revision),
    ];
    for (preview, record) in [(false, state.highest), (true, state.highest_preview)] {
        let (previous, hash) = match record {
            None => continue,
            Some(Record::Stable(a, b, c, r, h)) => ([a, b, c, 3, 0, r], h),
            Some(Record::Full(a, b, c, s, n, r, h)) => ([a, b, c, s, n, r], h),
        };
        ensure!(
            valid_hash(&hash)
                && previous[3] <= 3
                && (previous[3] == 3) == (previous[4] == 0)
                && previous[5] > 0,
            "Unexpected updater record."
        );
        if previous == build {
            ensure!(
                hash == target.target.sha256,
                "This release conflicts with the app’s update history."
            );
        } else if !selected && (!preview || target.build.preview()) {
            ensure!(
                previous < build,
                "The app’s updater has already seen a newer version."
            );
        }
    }
    Ok(())
}

pub fn check_updater(dest: &Path, target: &Image) -> Result<()> {
    inspect(dest, target, false)
}
// Uninstall/restore an existing build, including an intentional downgrade.
// Pending trials, conflicts and failed builds still require review.
pub(crate) fn check_current(dest: &Path, image: &Image) -> Result<()> {
    inspect(dest, image, true)
}
pub(crate) fn check_plan(p: &crate::plan::Plan) -> Result<()> {
    inspect(&p.destination, &p.image, p.selected())
}
fn inspect(dest: &Path, target: &Image, selected: bool) -> Result<()> {
    let dir = directory(dest, target)?;
    let metadata = match dir.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        other => other?,
    };
    let msg = "Review this installation in the app’s updater first.";
    ensure!(
        metadata.is_dir()
            && metadata.uid() == uid()
            && metadata.mode() & 0o077 == 0
            && metadata.dev() == dest.parent().context(msg)?.metadata()?.dev(),
        msg
    );
    let guard = File::open(&dir).context(msg)?;
    guard
        .try_lock_shared()
        .context("Another update is active. Close the app and try again.")?;
    let result = check_file(&dir.join("state.json"), target, selected);
    // An unrelated child spawned on another thread may briefly inherit the
    // descriptor during fork/exec. Release this read lock explicitly.
    guard.unlock().context(msg)?;
    result
}

fn check_file(path: &Path, target: &Image, selected: bool) -> Result<()> {
    let msg = "Review this installation in the app’s updater first.";
    let metadata = match path.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        other => other.context(msg)?,
    };
    ensure!(
        metadata.is_file() && metadata.nlink() == 1 && metadata.uid() == uid(),
        msg
    );
    let data = read_bytes(path, 4096).context(msg)?;
    check(
        serde_json::from_slice(&data).context(msg)?,
        target,
        selected,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{catalog::App, trust::bundled};
    use std::{fs, os::unix::fs::PermissionsExt};
    #[test]
    fn updater_replay_and_recovery() {
        let image = bundled()
            .values()
            .find(|i| {
                i.app == App::LinkWatch
                    && i.build.label() == "1.1.1"
                    && i.target.edition == "x86_64"
            })
            .unwrap();
        let temp = tempfile::tempdir().unwrap();
        let dest = temp.path().join("LinkWatch.AppImage");
        let dir = directory(&dest, image).unwrap();
        check_updater(&dest, image).unwrap();
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.join("state.json");
        let hash = &image.target.sha256;
        let reject = |txt: &str| {
            fs::write(&path, txt).unwrap();
            assert!(check_updater(&dest, image).is_err(), "{txt}");
            assert!(inspect(&dest, image, true).is_err(), "{txt}");
        };
        reject(&format!(r#"{{"trial":["{hash}","{hash}"]}}"#));
        reject(&format!(r#"{{"failed":"{hash}"}}"#));
        let ahead = format!(r#"{{"highest":[1,1,1,2,"{hash}"]}}"#);
        fs::write(&path, &ahead).unwrap();
        assert!(check_updater(&dest, image).is_err());
        inspect(&dest, image, true).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), ahead);
        reject(&format!(
            r#"{{"highest":[1,1,1,3,0,1,"{}"]}}"#,
            "b".repeat(64)
        ));
        reject(r#"{"highest":null}"#);
        reject(r#"{"trial":[],"trial":[]}"#);
        reject(r#"{"unexpected":"new format"}"#);
        for ok in [
            format!(r#"{{"highest":[1,0,9,3,"{hash}"]}}"#),
            format!(r#"{{"highest":[1,1,1,3,0,1,"{hash}"]}}"#),
            format!(r#"{{"highest_preview":[1,2,0,1,1,1,"{hash}"]}}"#),
        ] {
            fs::write(&path, &ok).unwrap();
            check_updater(&dest, image).unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), ok);
        }
        let lock = File::open(&dir).unwrap();
        lock.try_lock().unwrap();
        assert!(check_updater(&dest, image).is_err());
        assert!(inspect(&dest, image, true).is_err());
    }
}
