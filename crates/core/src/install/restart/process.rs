//! Private, one-shot handoff. The first socket authenticates the live parent
//! before Qt quits. The second acknowledges the new GUI, including when an
//! AppImage runtime mediates the launch. No persistent listener or timer.
use super::{
    APP, CHANGED, File, Identity, Path, PathBuf, Paths, Plan, Ticket, UnixStream, VERSION, files,
    linux, record, state, trust,
};
use anyhow::{Context, Result, bail, ensure};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::{MemfdFlags, SealFlags, fcntl_add_seals, memfd_create},
    io::fcntl_dupfd_cloexec,
    net::sockopt::socket_peercred,
    process::{PidfdFlags, getppid, getuid, pidfd_open},
};
use std::{
    env, fs,
    io::{Read, Seek, SeekFrom, Write},
    os::{
        fd::{AsRawFd, OwnedFd},
        linux::net::SocketAddrExt,
        unix::{
            fs::{MetadataExt, PermissionsExt},
            net::{SocketAddr, UnixListener},
            process::CommandExt,
        },
    },
    process::{Child, Command, Stdio},
    sync::atomic::AtomicBool,
    thread::sleep,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(45);
const TICK: Duration = Duration::from_millis(40);
const ENV: &str = "VERITY_RESTART_V1";
const MAX_TICKET: usize = 2 * 1024 * 1024;
const NOT_READY: &str =
    "Verity could not safely prepare the restart. The current copy was left in place.";

/// Hold a shared descriptor for the lifetime of an AppImage session. The
/// helper also checks for running copies using /proc (including the runtime).
pub fn running_lock(paths: &Paths) -> Result<Option<File>> {
    let Some(id) = &paths.portable else {
        return Ok(None);
    };
    let file = state::regular(&paths.executable)?;
    file.try_lock_shared()
        .context("Verity is updating. Reopen it in a moment.")?;
    ensure!(Identity::from(&file.metadata()?) == *id, CHANGED);
    Ok(Some(file))
}

fn command(path: &Path, file: &File, extract: bool, gear: bool) -> Command {
    let mut cmd = linux::host_command(format!("/proc/self/fd/{}", file.as_raw_fd()));
    cmd.arg0(path)
        .current_dir("/")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::null());
    cmd.env_remove("DESKTOPINTEGRATION");
    if gear {
        cmd.env("DESKTOPINTEGRATION", "1");
    }
    if extract {
        cmd.arg("--appimage-extract-and-run");
    }
    cmd
}

pub(super) fn probe(path: &Path, file: &File, p: &Plan, cancel: &AtomicBool) -> Result<()> {
    const ERROR: &str =
        "The verified build failed its startup test. Your AppImage was left in place.";
    let mut child = command(path, file, p.extract, false)
        .arg("--version")
        .stdout(Stdio::piped())
        .spawn()
        .context(ERROR)?;
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(), ERROR);
            let mut output = child.stdout.take().context(ERROR)?;
            rustix::fs::fcntl_setfl(&output, rustix::fs::OFlags::NONBLOCK)?;
            let mut data = [0; 512];
            let n = output.read(&mut data).context(ERROR)?;
            ensure!(
                data[..n] == *format!("Verity {}\n", p.image.build.version).as_bytes(),
                ERROR
            );
            return Ok(());
        }
        if Instant::now() >= deadline || super::check_cancel(cancel).is_err() {
            let _ = child.kill();
            let _ = child.wait();
            super::check_cancel(cancel)?;
            bail!(ERROR);
        }
        sleep(TICK);
    }
}

fn deadlines(socket: &UnixStream) -> Result<()> {
    socket.set_read_timeout(Some(TIMEOUT))?;
    socket.set_write_timeout(Some(TIMEOUT))?;
    Ok(())
}

// The fixed trailer sits immediately before the v1 AppImage marker.
// Reading its digest from the authenticated outer file also covers a
// writable extraction directory, independent of the helper's filename.
fn verify_helper(outer: &mut File, digest: &str, helper: &mut File) -> Result<()> {
    const TAG: &[u8] = b"\0Verity-Restart-v1\0";
    const TRAILER: usize = TAG.len() + 32 + b"\0Verity-AppImage-v1\0".len() + 32;
    let initial = Identity::from(&outer.metadata()?);
    ensure!(linux::fingerprint(outer)? == digest, CHANGED);
    outer.seek(SeekFrom::End(-(TRAILER as i64)))?;
    let mut data = [0u8; TRAILER];
    outer.read_exact(&mut data)?;
    ensure!(
        data.starts_with(TAG)
            && trust::hex(&data[TAG.len()..TAG.len() + 32]) == linux::fingerprint(helper)?
            && Identity::from(&outer.metadata()?) == initial,
        "The restart helper does not match the signed AppImage."
    );
    Ok(())
}

fn helper(appdir: &Path, paths: &Paths, t: &Ticket) -> Result<File> {
    let path = appdir.join("usr/libexec/verity-restart");
    ensure!(path.canonicalize()? == path, NOT_READY);
    let input = state::regular(&path)?;
    let m = input.metadata()?;
    ensure!(
        m.mode() & 0o7022 == 0
            && m.mode() & 0o100 != 0
            && m.len() <= 16 * 1024 * 1024
            && m.len() > 0,
        NOT_READY
    );
    // A descriptor in the old mount would keep that mount busy. Seal the
    // packaged helper before executing it, without writing a helper to disk.
    let flags = MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING;
    let fd = memfd_create("verity-restart", flags | MemfdFlags::EXEC).or_else(|e| {
        if e == rustix::io::Errno::INVAL {
            memfd_create("verity-restart", flags)
        } else {
            Err(e)
        }
    })?;
    let mut file = File::from(fd);
    ensure!(
        std::io::copy(&mut input.take(m.len() + 1), &mut file)? == m.len(),
        NOT_READY
    );
    file.set_permissions(fs::Permissions::from_mode(0o700))?;
    fcntl_add_seals(
        &file,
        SealFlags::SEAL | SealFlags::GROW | SealFlags::SHRINK | SealFlags::WRITE,
    )?;
    let mut outer = state::regular(&paths.executable)?;
    ensure!(t.before == Identity::from(&outer.metadata()?), CHANGED);
    verify_helper(&mut outer, &t.digest, &mut file)?;
    Ok(file)
}

// Only the live desktop may authorize the exchange. Keep the child handle
// until the final GO, so a cancellation or a failed check can neither leave
// an unreaped process nor retain the installation lock.
pub(super) struct Prepared {
    socket: UnixStream,
    child: Option<Child>,
}
impl Prepared {
    pub(super) fn commit(mut self) -> Result<()> {
        self.socket.write_all(b"GO")?;
        // The supervisor must now outlive this process.
        self.child.take();
        Ok(())
    }
}
impl Drop for Prepared {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = self.socket.shutdown(std::net::Shutdown::Both);
            // Before GO it can only be doing read-only checks or waiting.
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub(super) fn prepare(paths: &Paths, t: &Ticket, lock: File) -> Result<Prepared> {
    let dir = PathBuf::from(env::var_os("APPDIR").context(NOT_READY)?);
    ensure!(dir.join("usr/bin/verity") == env::current_exe()?, NOT_READY);
    let exe = helper(&dir, paths, t)?;
    let (desktop, other) = UnixStream::pair()?;
    deadlines(&desktop)?;
    let bytes = serde_json::to_vec(t)?;
    ensure!(bytes.len() <= MAX_TICKET, NOT_READY);
    // Descriptors 0 and 1 transfer the private socket and the open install
    // lock. There is no unlocked interval during process replacement.
    let helper = linux::host_command(format!("/proc/self/fd/{}", exe.as_raw_fd()))
        .arg0("verity-restart")
        .env("APPDIR", &dir)
        .env("APPIMAGE", &paths.executable)
        .current_dir("/")
        .stdin(Stdio::from(OwnedFd::from(other)))
        .stdout(lock)
        .spawn()
        .context(NOT_READY)?;
    let mut prepared = Prepared {
        socket: desktop,
        child: Some(helper),
    };
    prepared
        .socket
        .write_all(&(bytes.len() as u32).to_be_bytes())
        .context(NOT_READY)?;
    prepared.socket.write_all(&bytes).context(NOT_READY)?;
    let mut ack = [0; 2];
    prepared.socket.read_exact(&mut ack).context(NOT_READY)?;
    ensure!(&ack == b"OK", NOT_READY);
    Ok(prepared)
}

fn wait_gone(id: &Identity) -> Result<()> {
    let start = Instant::now();
    while linux::running(id, APP)? {
        ensure!(
            start.elapsed() < Duration::from_secs(12),
            "Another Verity session is still active."
        );
        sleep(TICK);
    }
    Ok(())
}

/// Internal entry point of the AppImage-only binary. Require a private socket
/// from the actual running GUI, a live parent pidfd and its lock descriptor.
pub fn supervise() -> Result<()> {
    ensure!(env::args_os().len() == 1 && state::uid() != 0, NOT_READY);
    let mut desktop = UnixStream::from(fcntl_dupfd_cloexec(std::io::stdin(), 3)?);
    let peer = socket_peercred(&desktop)?;
    ensure!(
        peer.uid == getuid() && Some(peer.pid) == getppid(),
        NOT_READY
    );
    let pid = pidfd_open(peer.pid, PidfdFlags::empty())?;
    let exe = fs::read_link(format!("/proc/{}/exe", peer.pid.as_raw_nonzero()))?;
    ensure!(linux::mounted_program(APP, &exe), NOT_READY);
    let paths = Paths::for_executable(exe)?;
    ensure!(paths.portable.is_some(), NOT_READY);
    let lock = File::from(fcntl_dupfd_cloexec(std::io::stdout(), 3)?);
    let lock_meta = paths.state.join("install.lock").symlink_metadata()?;
    ensure!(
        lock_meta.is_file()
            && lock_meta.uid() == state::uid()
            && lock_meta.nlink() == 1
            && lock_meta.mode() & 0o077 == 0
            && Identity::from(&lock_meta).matches(&lock.metadata()?),
        NOT_READY
    );
    lock.try_lock()?;
    deadlines(&desktop)?;
    let mut size = [0; 4];
    desktop.read_exact(&mut size)?;
    let size = u32::from_be_bytes(size) as usize;
    ensure!((1..=MAX_TICKET).contains(&size), NOT_READY);
    let mut bytes = vec![0; size];
    desktop.read_exact(&mut bytes)?;
    let ticket: Ticket = serde_json::from_slice(&bytes)?;
    let plan = ticket.review(&paths)?;
    ensure!(Some(peer.pid) == getppid(), NOT_READY);
    desktop.write_all(b"OK")?;
    let mut go = [0; 2];
    desktop.read_exact(&mut go)?;
    ensure!(&go == b"GO", NOT_READY);
    drop(desktop);
    let mut events = [PollFd::new(&pid, PollFlags::IN)];
    ensure!(
        poll(
            &mut events,
            Some(&Timespec {
                tv_sec: 20,
                tv_nsec: 0
            })
        )? == 1
            && events[0].revents().contains(PollFlags::IN),
        "Verity has not exited."
    );
    // Lock inherited on stdout stays open until the helper exits. Explicitly
    // unlock it before allowing the successor to load the new history.
    run(&paths, &ticket, &plan, &lock)
}

fn address(token: &str) -> Result<SocketAddr> {
    ensure!(trust::valid_hash(token), NOT_READY);
    Ok(SocketAddr::from_abstract_name(format!("verity-{token}"))?)
}

/// Invoked on the worker only after Qt has entered the event loop, opened
/// the requested view and acquired the user's single-instance lock.
pub fn arrival(paths: &Paths) -> Result<Option<String>> {
    let Ok(token) = env::var(ENV) else {
        return Ok(None);
    };
    let mut socket = UnixStream::connect_addr(&address(&token)?)?;
    deadlines(&socket)?;
    ensure!(socket_peercred(&socket)?.uid == getuid(), NOT_READY);
    paths.verify_current_image()?;
    let digest = linux::fingerprint(&mut state::regular(&paths.executable)?)?;
    let index = linux::known_index(&state::load(&paths.receipt_file(), 4 * 1024 * 1024)?);
    let image = index.get(&digest).context(CHANGED)?;
    ensure!(image.build.version.to_string() == VERSION, CHANGED);
    files::verified(&paths.executable, image, paths.portable.as_ref())?;
    state::Settings::read(paths)?;
    let _: state::History = state::load(&paths.history(), 2 * 1024 * 1024)?;
    socket.write_all(format!("{VERSION} {digest}\n").as_bytes())?;
    let mut response = [0; 2];
    socket.read_exact(&mut response)?;
    ensure!(
        &response == b"OK",
        "Verity restarted but the installation needs review."
    );
    Ok(Some(format!(
        "Verity {VERSION} is ready. The update and restart were verified."
    )))
}

// The AppImage runtime may exec the GUI directly or supervise an extracted
// child. Accept only that process tree, without reading any command lines.
fn launched_by(mut process: u32, launcher: u32) -> bool {
    for _ in 0..6 {
        if process == launcher {
            return true;
        }
        if process <= 1 {
            return false;
        }
        let Ok(status) = fs::read_to_string(format!("/proc/{process}/status")) else {
            return false;
        };
        let Some(ppid) = status
            .lines()
            .find_map(|s| s.strip_prefix("PPid:"))
            .and_then(|v| v.trim().parse().ok())
        else {
            return false;
        };
        process = ppid;
    }
    false
}

fn trial(paths: &Paths, next: &linux::Instance, p: &Plan) -> Result<UnixStream> {
    let mut secret = [0u8; 32];
    File::open("/dev/urandom")?.read_exact(&mut secret)?;
    let token = trust::hex(&secret);
    let listener = UnixListener::bind_addr(&address(&token)?)?;
    listener.set_nonblocking(true)?;
    let file = files::verified(&paths.executable, &p.image, next.identity.as_ref())?;
    ensure!(
        !linux::running(next.identity.as_ref().context(CHANGED)?, APP)?,
        "Verity has already been reopened. Check the running version."
    );
    let mut child = command(&paths.executable, &file, p.extract, next.gear.is_some())
        .env(ENV, token)
        .arg("--manager")
        .spawn()?;
    let expected = format!("{} {}\n", p.image.build.version, p.image.target.sha256);
    let start = Instant::now();
    loop {
        if let Ok((mut s, _)) = listener.accept() {
            deadlines(&s)?;
            let peer = socket_peercred(&s)?;
            let program = fs::read_link(format!("/proc/{}/exe", peer.pid.as_raw_nonzero()))?;
            ensure!(
                peer.uid == getuid()
                    && linux::mounted_program(APP, &program)
                    && launched_by(peer.pid.as_raw_nonzero().get() as u32, child.id())
                    && child.try_wait()?.is_none(),
                CHANGED
            );
            let mut ack = vec![0; expected.len()];
            s.read_exact(&mut ack)?;
            ensure!(ack == expected.as_bytes(), CHANGED);
            files::verified(&paths.executable, &p.image, next.identity.as_ref())?;
            return Ok(s);
        }
        ensure!(
            child.try_wait()?.is_none(),
            "The new version exited during startup."
        );
        ensure!(
            start.elapsed() < TIMEOUT,
            "The new version did not confirm startup in time."
        );
        sleep(TICK);
    }
}

pub(crate) fn restored(paths: &Paths, history: &state::History) -> bool {
    let Ok(hash) = env::var("VERITY_RESTORED_V1") else {
        return false;
    };
    trust::valid_hash(&hash)
        && history.entries.first().is_some_and(|e| {
            e.app == APP
                && e.instance == paths.executable.to_string_lossy()
                && e.needs_review
                && e.outcome == "Failed"
                && e.observed.as_deref() == Some(VERSION)
        })
        && state::regular(&paths.executable)
            .is_ok_and(|mut f| linux::fingerprint(&mut f).is_ok_and(|s| s == hash))
}

fn reopen(paths: &Paths, p: &Plan) -> Result<Child> {
    let old = files::installed(paths, p, files::original(p)?)?;
    let file = files::verified(&p.destination, files::original(p)?, old.identity.as_ref())?;
    ensure!(
        !linux::running(old.identity.as_ref().context(CHANGED)?, APP)?,
        CHANGED
    );
    Ok(
        command(&p.destination, &file, p.extract, p.instance.gear.is_some())
            .env("VERITY_RESTORED_V1", &files::original(p)?.target.sha256)
            .arg("--manager")
            .spawn()?,
    )
}

fn run(paths: &Paths, t: &Ticket, p: &Plan, lock: &File) -> Result<()> {
    let next = (|| {
        wait_gone(&t.before)?;
        ensure!(t.review(paths)? == *p, CHANGED);
        record::begin(paths, t, p)?;
        super::commit::accept_restart(paths, p, &t.staged_path(paths)?)?;
        files::apply(paths, t, p)
    })();
    let mut failed_trial = false;
    let result = next.and_then(|next| {
        failed_trial = true;
        match trial(paths, &next, p) {
            Ok(mut socket) => {
                record::success(paths, p)?;
                lock.unlock()?;
                // Once success is durable, loss of the final UI notification
                // must not turn it into a second, contradictory history item.
                let _ = socket.write_all(b"OK");
                Ok(())
            }
            Err(e) => {
                // Never swap underneath a slow or unresponsive GUI.
                wait_gone(next.identity.as_ref().context(CHANGED)?)?;
                files::restore(paths, t, p, &next)?;
                Err(e)
            }
        }
    });
    if let Err(e) = result {
        let previous = files::installed(paths, p, files::original(p)?).is_ok();
        let message = if previous {
            let _ = files::discard(&t.staged_path(paths)?, &t.staged, &p.image.target.sha256);
            format!("{e:#} The previous version was kept.")
        } else {
            format!(
                "{e:#} Check this installation before retrying. Previous image location: {}",
                files::backup(paths, t)?.display()
            )
        };
        record::failure(paths, p, &message, previous, failed_trial)?;
        lock.unlock()?;
        if previous {
            reopen(paths, p)?;
        }
        bail!("{message}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn abandoned_handoff_closes_socket_and_reaps_the_helper() {
        let (desktop, mut peer) = UnixStream::pair().unwrap();
        let helper = Command::new("/usr/bin/sleep").arg("30").spawn().unwrap();
        let pid = rustix::process::Pid::from_raw(helper.id() as i32).unwrap();
        drop(Prepared {
            socket: desktop,
            child: Some(helper),
        });
        assert_eq!(peer.read(&mut [0; 1]).unwrap(), 0);
        assert_eq!(
            rustix::process::waitpid(Some(pid), rustix::process::WaitOptions::NOHANG).unwrap_err(),
            rustix::io::Errno::CHILD
        );
    }

    #[test]
    fn sealed_helper_must_match_authenticated_outer_bytes() {
        let mut outer = tempfile::tempfile().unwrap();
        let mut helper = tempfile::tempfile().unwrap();
        helper.write_all(b"original").unwrap();
        outer.write_all(b"contents\0Verity-Restart-v1\0").unwrap();
        use sha2::{Digest, Sha256};
        outer.write_all(&Sha256::digest(b"original")).unwrap();
        outer.write_all(b"\0Verity-AppImage-v1\0").unwrap();
        outer.write_all(&[0; 32]).unwrap();
        let digest = linux::fingerprint(&mut outer).unwrap();
        verify_helper(&mut outer, &digest, &mut helper).unwrap();
        assert!(verify_helper(&mut outer, &"f".repeat(64), &mut helper).is_err());
        helper.write_all(b"modified").unwrap();
        assert!(verify_helper(&mut outer, &digest, &mut helper).is_err());
    }
    #[test]
    fn gui_acknowledgement_must_come_from_the_launched_process_tree() {
        let this = std::process::id();
        assert!(launched_by(this, this));
        if let Some(parent) = getppid() {
            assert!(launched_by(this, parent.as_raw_nonzero().get() as u32));
        }
        assert!(!launched_by(this, u32::MAX));
        assert!(address("../restart").is_err());
        assert!(address(&"a".repeat(64)).is_ok());
    }

    #[test]
    fn session_lock_blocks_a_second_writer() {
        let tmp = tempfile::tempdir().unwrap();
        let mut paths = Paths::sandbox(tmp.path());
        assert!(running_lock(&paths).unwrap().is_none());
        paths.executable = tmp.path().join("Verity.AppImage");
        let outer = File::create(&paths.executable).unwrap();
        paths.portable = Some(Identity::from(&outer.metadata().unwrap()));
        let session = running_lock(&paths).unwrap().unwrap();
        assert!(outer.try_lock().is_err());
        drop(session);
        outer.try_lock().unwrap();
        assert!(running_lock(&paths).is_err());
    }
}
