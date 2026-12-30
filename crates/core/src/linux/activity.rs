//! Session-only activity. Never use process names, command lines or process
//! environments to identify an app. The kernel owns the executable/lock
//! identities. This is presentation evidence, not permission to update.
use super::{Identity, Instance};
use crate::catalog::App;
use crate::state::{Paths, uid};
use anyhow::{Context, Result};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    os::unix::fs::MetadataExt,
    process::Child,
};

#[derive(Default)]
pub(crate) struct Activity {
    // Keep child handles for rapid clicks, before the runtime or supervisor
    // has opened a window. Dropping Verity never signals an application.
    children: BTreeMap<String, Child>,
    roots: BTreeMap<String, BTreeSet<u32>>,
}

type FileId = (u32, u32, u64);

fn file_id(id: &Identity) -> FileId {
    (rustix::fs::major(id.dev), rustix::fs::minor(id.dev), id.ino)
}

// Our AppImage supervisors hold a shared whole-file flock on the outer
// image. The GUI itself can run inside a mount or a temporary extraction.
fn supervisor(line: &str) -> Option<(u32, FileId)> {
    let mut fields = line.split_ascii_whitespace().skip(1);
    if fields.next()? != "FLOCK" || fields.next()? != "ADVISORY" || fields.next()? != "READ" {
        return None;
    }
    let pid = fields.next()?.parse().ok()?;
    let mut id = fields.next()?.split(':');
    let dev = u32::from_str_radix(id.next()?, 16).ok()?;
    let sub = u32::from_str_radix(id.next()?, 16).ok()?;
    let ino = id.next()?.parse().ok()?;
    (pid > 1 && id.next().is_none() && fields.next()? == "0" && fields.next()? == "EOF")
        .then_some((pid, (dev, sub, ino)))
}

fn bounded(path: &str, limit: u64) -> Option<String> {
    let mut data = String::new();
    fs::File::open(path)
        .ok()?
        .take(limit + 1)
        .read_to_string(&mut data)
        .ok()?;
    (data.len() <= limit as usize).then_some(data)
}

fn owned(pid: u32) -> bool {
    pid > 1 && fs::metadata(format!("/proc/{pid}")).is_ok_and(|m| m.uid() == uid())
}

// Btrfs can report the superblock device in /proc/locks and a different
// device in stat() for a subvolume. Inode numbers alone can repeat across
// subvolumes. Match the lock to its actual descriptor, then use stat() on
// that descriptor to compare the complete device/inode pair. Never read
// the descriptor's contents. The FUSE mount process may have no children.
fn locked_image(pid: u32, lock: FileId, target: FileId) -> bool {
    if lock.2 != target.2 || !owned(pid) {
        return false;
    }
    let Ok(files) = fs::read_dir(format!("/proc/{pid}/fd")) else {
        return false;
    };
    files.take(128).flatten().any(|fd| {
        let Some(number) = fd.file_name().to_str().and_then(|f| f.parse::<u32>().ok()) else {
            return false;
        };
        fs::metadata(fd.path()).is_ok_and(|m| m.is_file() && file_id(&Identity::from(&m)) == target)
            && bounded(&format!("/proc/{pid}/fdinfo/{number}"), 4096).is_some_and(|info| {
                info.lines().any(|line| {
                    line.strip_prefix("lock:").and_then(supervisor) == Some((pid, lock))
                })
            })
    })
}

fn family(pid: u32, depth: u8, out: &mut BTreeSet<u32>) {
    if depth > 4 || out.len() >= 64 || out.contains(&pid) || !owned(pid) {
        return;
    }
    out.insert(pid);
    if let Some(children) = bounded(&format!("/proc/{pid}/task/{pid}/children"), 8192) {
        for child in children
            .split_whitespace()
            .filter_map(|v| v.parse().ok())
            .take(64)
        {
            family(child, depth + 1, out);
        }
    }
}

// A backup utility can also hold a shared lock. Require a matching GUI
// executable in that supervisor's process tree before showing "Running".
// The separate exclusive lock used for writes remains mandatory either way.
fn has_image_child(pid: u32, app: App) -> bool {
    let mut tree = BTreeSet::new();
    family(pid, 0, &mut tree);
    let python = || fs::canonicalize("/usr/bin/python3").ok();
    tree.into_iter().filter(|p| *p != pid).any(|p| {
        fs::read_link(format!("/proc/{p}/exe")).is_ok_and(|exe| {
            super::launch::mounted_program(app, &exe)
                || (app == App::LinkWatch
                    && python().as_ref() == Some(&exe)
                    && fs::read_link(format!("/proc/{pid}/exe"))
                        .is_ok_and(|supervisor| supervisor == exe))
        })
    })
}

impl Activity {
    pub fn refresh(&mut self, inventory: &[Instance]) -> bool {
        let mut next = BTreeMap::<String, BTreeSet<u32>>::new();
        self.children.retain(|id, child| {
            let alive = matches!(child.try_wait(), Ok(None));
            if alive {
                next.entry(id.clone()).or_default().insert(child.id());
            }
            alive
        });
        let targets: BTreeMap<_, _> = inventory
            .iter()
            .filter(|i| i.launchable())
            .filter_map(|i| Some((file_id(i.identity.as_ref()?), (i.id(), i.app))))
            .collect();
        if !targets.is_empty() {
            if let Some(locks) = bounded("/proc/locks", 4 * 1024 * 1024) {
                for (pid, key) in locks.lines().filter_map(supervisor) {
                    for (&target, (id, app)) in &targets {
                        if locked_image(pid, key, target) && has_image_child(pid, *app) {
                            next.entry(id.clone()).or_default().insert(pid);
                        }
                    }
                }
            }
            if let Ok(entries) = fs::read_dir("/proc") {
                for entry in entries.flatten() {
                    let Some(pid) = entry
                        .file_name()
                        .to_str()
                        .and_then(|v| v.parse::<u32>().ok())
                    else {
                        continue;
                    };
                    if pid <= 1 || !entry.metadata().is_ok_and(|m| m.uid() == uid()) {
                        continue;
                    }
                    if let Ok(exe) = fs::metadata(entry.path().join("exe"))
                        && let Some((id, _)) = targets.get(&file_id(&Identity::from(&exe)))
                    {
                        next.entry(id.clone()).or_default().insert(pid);
                    }
                }
            }
        }
        let changed = self.roots != next;
        self.roots = next;
        changed
    }

    pub fn pids(&self) -> BTreeSet<u32> {
        self.roots.values().flatten().copied().collect()
    }

    pub fn is_running(&self, instance: &Instance) -> bool {
        self.roots.contains_key(&instance.id())
    }

    /// Prefer this exact copy. Never launch a competing second copy of the
    /// same application just because the running copy has a different path.
    pub fn active<'a>(
        &self,
        instance: &'a Instance,
        inventory: &'a [Instance],
    ) -> Option<&'a Instance> {
        if self.is_running(instance) {
            return Some(instance);
        }
        inventory
            .iter()
            .find(|other| other.app == instance.app && self.is_running(other))
    }

    pub fn launch(&mut self, instance: &Instance, extract: bool) -> Result<()> {
        let child = super::launch::start(instance, extract)?;
        self.roots
            .entry(instance.id())
            .or_default()
            .insert(child.id());
        self.children.insert(instance.id(), child);
        Ok(())
    }

    pub fn activation(
        &self,
        instance: &Instance,
        paths: &Paths,
        retry: bool,
    ) -> Result<serde_json::Value> {
        let mut pids = BTreeSet::new();
        for &pid in self
            .roots
            .get(&instance.id())
            .context("Application has closed.")?
        {
            family(pid, 0, &mut pids);
        }
        let beta = instance.build.as_ref().is_some_and(|b| b.preview());
        let mut socket = None;
        if instance.app == App::LinkWatch {
            // In-place updates can keep the stable profile on a preview.
            // Consult only the instance lock matching this process tree.
            for suffix in ["", "-beta"] {
                let profile = format!("iruixos-linkwatch{suffix}");
                let Some(dir) = paths.state.parent().map(|s| s.join(&profile)) else {
                    continue;
                };
                let path = dir.join("instance.lock");
                let pid = crate::state::read_bytes(&path, 4096).ok().and_then(|data| {
                    std::str::from_utf8(&data)
                        .ok()?
                        .lines()
                        .next()?
                        .parse::<u32>()
                        .ok()
                });
                if !pid.is_some_and(|pid| pids.contains(&pid)) {
                    continue;
                }
                let mut name = format!(
                    "org.iruixos.linkwatch{}-{}",
                    suffix.replace('-', "."),
                    uid()
                );
                let full = dir.canonicalize()?;
                if paths
                    .home
                    .join(".local/state")
                    .join(profile)
                    .canonicalize()
                    .ok()
                    .as_ref()
                    != Some(&full)
                {
                    name.push('-');
                    name.push_str(&crate::trust::sha256(full.as_os_str().as_encoded_bytes())[..24]);
                }
                socket = Some(name);
                break;
            }
        }
        Ok(
            serde_json::json!({"kind":"activateApp","app":instance.app,"id":instance.id(),
            "pids":pids,"socket":socket,"beta":beta,"retry":retry}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::linux::Method;
    use std::{path::Path, process::Command};

    // Debian roots may keep coreutils under /bin without a merged /usr.
    fn sleep_binary() -> &'static Path {
        ["/bin/sleep", "/usr/bin/sleep"]
            .into_iter()
            .map(Path::new)
            .find(|path| path.is_file())
            .expect("process tests need coreutils sleep")
    }

    #[test]
    fn only_whole_image_shared_locks_are_supervisors() {
        assert_eq!(
            supervisor("10: FLOCK ADVISORY READ 853 08:ab:113 0 EOF"),
            Some((853, (8, 171, 113)))
        );
        for line in [
            "9: FLOCK ADVISORY WRITE 853 08:ab:113 0 EOF",
            "9: POSIX ADVISORY READ 853 08:ab:113 0 EOF",
            "9: FLOCK ADVISORY READ 853 08:ab:113 0 10",
            "9: -> FLOCK ADVISORY READ 853 08:ab:113 0 EOF",
        ] {
            assert!(supervisor(line).is_none());
        }
    }

    #[test]
    fn resolves_supervisor_lock_through_exact_descriptor() {
        let image = tempfile::tempfile().unwrap();
        let pid = std::process::id();
        let id = file_id(&Identity::from(&image.metadata().unwrap()));
        image.try_lock_shared().unwrap();
        let lock = fs::read_to_string("/proc/locks")
            .unwrap()
            .lines()
            .filter_map(supervisor)
            .find_map(|(owner, key)| (pid == owner && key.2 == id.2).then_some(key))
            .expect("shared image lock");
        assert!(locked_image(pid, lock, id));
        // An identical inode on another subvolume must not be enough.
        assert!(!locked_image(pid, lock, (id.0, id.1 ^ 1, id.2)));
        assert!(!locked_image(pid, (lock.0, lock.1 ^ 1, lock.2), id));
        image.unlock().unwrap();
        assert!(!locked_image(pid, lock, id));
    }

    #[test]
    fn launch_tracking_is_session_only_and_reaps_terminated_children() {
        let i = Instance::missing(App::DiskLens);
        let mut tracker = Activity::default();
        let mut child = Command::new(sleep_binary()).arg("10").spawn().unwrap();
        let pid = child.id();
        tracker.children.insert(i.id(), child);
        assert!(tracker.refresh(&[]));
        assert!(tracker.is_running(&i));
        assert_eq!(tracker.pids(), BTreeSet::from([pid]));
        assert!(!tracker.refresh(&[]));
        child = tracker.children.remove(&i.id()).unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
        tracker.children.insert(i.id(), child);
        assert!(tracker.refresh(&[]));
        assert!(!tracker.is_running(&i));
    }

    #[test]
    fn recognises_only_exact_inode_and_prevents_duplicate_copy_launch() {
        // Use a filesystem known to allow execution, even with noexec /tmp.
        let exe = std::env::current_exe().unwrap();
        let dir = tempfile::tempdir_in(exe.parent().unwrap()).unwrap();
        let file = dir.path().join("sleep");
        fs::copy(sleep_binary(), &file).unwrap();
        let mut i = Instance::basic(App::Vocum, Method::Rpm, file.clone(), None, "test");
        i.identity = Some(Identity::from(&file.metadata().unwrap()));
        let mut other = i.clone();
        other.path = dir.path().join("other");
        fs::copy(&file, &other.path).unwrap();
        other.identity = Some(Identity::from(&other.path.metadata().unwrap()));
        let inventory = [i.clone(), other.clone()];
        let mut tracker = Activity::default();
        let backup = fs::File::open(&file).unwrap();
        backup.try_lock_shared().unwrap();
        assert!(!tracker.refresh(&inventory));
        backup.unlock().unwrap();
        let mut child = Command::new(file).arg("10").spawn().unwrap();
        tracker.refresh(&inventory);
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(tracker.is_running(&i));
        assert!(!tracker.is_running(&other));
        assert_eq!(tracker.active(&other, &inventory), Some(&i));
        assert!(tracker.refresh(&inventory));
        assert!(tracker.active(&other, &inventory).is_none());
    }
}
