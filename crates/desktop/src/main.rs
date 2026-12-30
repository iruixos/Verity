//! A single native event loop. No timer polling or long operations on the UI
//! thread. A nonblocking socket pair wakes Qt when the Rust worker has data.
use std::{
    io::{Read, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread::JoinHandle,
};
use verity_core::{
    VERSION,
    controller::{self, Action},
    install::restart::{self, Restart},
    state::Paths,
};

#[cxx_qt::bridge]
mod bridge {
    unsafe extern "C++" {
        include!("bridge.h");
        fn desktop(mode: &str) -> i32;
    }
    extern "Rust" {
        type Engine;
        fn start() -> Result<Box<Engine>>;
        fn window_ready(self: &mut Engine);
        fn descriptor(self: &Engine) -> i32;
        fn dispatch(self: &Engine, command: &str) -> bool;
        fn receive(self: &mut Engine) -> String;
    }
}

// The Rust handoff can only be committed by main after Qt has exited
// cleanly. Destruction of a window or the worker alone cannot commit it.
static RESTART: std::sync::Mutex<Option<Restart>> = std::sync::Mutex::new(None);

struct Engine {
    notify: UnixStream,
    tx: SyncSender<Action>,
    rx: Option<Receiver<String>>,
    stop: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
    ready: Option<mpsc::Sender<()>>,
    _running: Option<std::fs::File>,
    worker: Option<JoinHandle<Option<Restart>>>,
}
fn start() -> Result<Box<Engine>, String> {
    let paths = Paths::current().map_err(|e| e.to_string())?;
    let running = restart::running_lock(&paths).map_err(|e| e.to_string())?;
    let (ready, started) = mpsc::channel();
    let (notify, mut wake) = UnixStream::pair().map_err(|e| e.to_string())?;
    for socket in [&notify, &wake] {
        socket.set_nonblocking(true).map_err(|e| e.to_string())?;
    }
    let (tx, commands) = mpsc::sync_channel(32);
    let (events, rx) = mpsc::sync_channel(64);
    let stop = Arc::new(AtomicBool::new(false));
    let cancel = Arc::new(AtomicBool::new(false));
    let (quit, abort) = (stop.clone(), cancel.clone());
    let worker = std::thread::Builder::new()
        .name("verity-monitor".into())
        .spawn(move || {
            started.recv().ok()?;
            let emit = |v: serde_json::Value| {
                if events.send(v.to_string()).is_ok() {
                    let _ = (&wake).write_all(&[1]);
                }
            };
            let restart = controller::run(paths, commands, &emit, quit, abort);
            emit(serde_json::json!({"kind":"stopped"}));
            let _ = wake.flush();
            restart
        })
        .map_err(|e| e.to_string())?;
    Ok(Box::new(Engine {
        notify,
        tx,
        rx: Some(rx),
        stop,
        cancel,
        ready: Some(ready),
        _running: running,
        worker: Some(worker),
    }))
}
impl Engine {
    fn window_ready(&mut self) {
        if let Some(tx) = self.ready.take() {
            let _ = tx.send(());
        }
    }
    fn descriptor(&self) -> i32 {
        self.notify.as_raw_fd()
    }
    fn dispatch(&self, command: &str) -> bool {
        let Ok(action) = serde_json::from_str::<Action>(command) else {
            return false;
        };
        match action {
            Action::Cancel => {
                self.cancel.store(true, Ordering::Release);
                return true;
            }
            Action::Quit => {
                self.cancel.store(true, Ordering::Release);
                self.stop.store(true, Ordering::Release);
            }
            Action::Confirm { .. } | Action::Switch { .. } => {
                self.cancel.store(false, Ordering::Release)
            }
            _ => {}
        }
        self.tx.try_send(action).is_ok()
    }
    fn receive(&mut self) -> String {
        let mut byte = [0u8; 1];
        match self.notify.read(&mut byte) {
            Ok(1) => self
                .rx
                .as_ref()
                .and_then(|r| r.try_recv().ok())
                .unwrap_or_default(),
            Ok(0) => serde_json::json!({"kind":"stopped"}).to_string(),
            _ => String::new(),
        }
    }
}
impl Drop for Engine {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.cancel.store(true, Ordering::Release);
        let _ = self.tx.try_send(Action::Quit);
        drop(self.rx.take());
        drop(self.ready.take());
        if let Some(w) = self.worker.take()
            && let Ok(Some(restart)) = w.join()
            && let Ok(mut pending) = RESTART.lock()
        {
            *pending = Some(restart);
        }
    }
}
fn main() {
    let mut args = std::env::args().skip(1);
    let mode = match args.next().as_deref() {
        None | Some("--compact") => "compact",
        Some("--background") => "background",
        Some("--manager") => "manager",
        Some("--settings") => "settings",
        Some("--version") => {
            println!("Verity {VERSION}");
            return;
        }
        Some("--help") => {
            println!(
                "Verity {VERSION}\nUsage: verity [--compact | --manager | --settings | --background | --version]"
            );
            return;
        }
        _ => {
            eprintln!("Unknown option. See verity --help");
            std::process::exit(2);
        }
    };
    if args.next().is_some() {
        eprintln!("Specify a single launch mode.");
        std::process::exit(2);
    }
    if verity_core::state::uid() == 0 {
        eprintln!("Run Verity as your desktop user.");
        std::process::exit(1);
    }
    let code = bridge::desktop(mode);
    if let Ok(mut pending) = RESTART.lock()
        && let Some(session) = pending.take()
        && code == 0
        && let Err(e) = session.after_clean_exit()
    {
        eprintln!("Could not restart Verity: {e}");
        std::process::exit(1);
    }
    std::process::exit(code)
}
