//! Cross-language contract tests. Only the explicit developer invocation loads
//! sibling checkout code. The desktop never executes these test peers.
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};
use verity_core::{
    ID,
    catalog::App,
    coordination::{self, Policy},
    now,
    state::Paths,
};

const CLIENT: &str = r#"
import os,sys
from pathlib import Path
from types import SimpleNamespace
sys.path.insert(0,sys.argv[1])
import supervisor
target=SimpleNamespace(image=Path(sys.argv[2]),current=(2,),selected=None,release=None,choices={},info={'channel':'stable'})
supervisor.Session((os.dup(0),os.dup(1)),target,dict(version='1.0.0',revision=1)).serve()
"#;

#[test]
#[ignore = "Requires the reviewed LinkWatch, Vocum beta and DiskLens trees in VERITY_PEER_SOURCES"]
fn bidirectional_preferences() -> Result<()> {
    check_preferences("Vocum-beta")
}

#[test]
#[ignore = "Requires the reviewed LinkWatch, Vocum stable and DiskLens trees in VERITY_PEER_SOURCES"]
fn bidirectional_preferences_stable() -> Result<()> {
    check_preferences("Vocum")
}

fn check_preferences(vocum: &str) -> Result<()> {
    let source =
        PathBuf::from(env::var_os("VERITY_PEER_SOURCES").context("Set VERITY_PEER_SOURCES")?)
            .canonicalize()?;
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let state = root.join("state");
    fs::create_dir(&state)?;
    let paths = Paths {
        home: root.into(),
        state: state.join(ID),
        config: root.join("config"),
        cache: root.join("cache"),
        data: root.join("data"),
        executable: root.join("verity"),
        extract_login: false,
        portable: None,
        portable_digest: Default::default(),
    };
    let mut global = Policy::new(App::Verity);
    for (a, folder) in [
        (App::LinkWatch, "LinkWatch"),
        (App::Vocum, vocum),
        (App::DiskLens, "DiskLens"),
    ] {
        let library = source.join(folder).join("packaging/updater");
        let image = root.join(format!("{} – test.AppImage", a.name()));
        let mut child = Command::new("/usr/bin/python3")
            .args(["-IB", "-c", CLIENT])
            .arg(library)
            .arg(&image)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LC_ALL", "C.UTF-8")
            .env("HOME", root)
            .env("XDG_STATE_HOME", &state)
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut input = child.stdin.take().unwrap();
        let stream = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        let reader = thread::spawn(move || {
            for line in BufReader::new(stream).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let next = || -> Result<Value> {
            let msg = rx
                .recv_timeout(Duration::from_secs(5))
                .context("Timeout waiting for choices")?;
            Ok(serde_json::from_str(&msg)?)
        };
        writeln!(
            input,
            "{}",
            json!({"type":"started","version":"1.0.0","revision":1})
        )?;
        assert_eq!(next()?["verity"], json!({}));
        let mut p = Policy::new(a);
        p.linked = true;
        p.automatic = true;
        p.interval = 6;
        let saved = Policy::new(a).lock(&paths)?.save(p)?;
        let changed = next()?;
        assert_eq!(changed["verity"]["generation"], saved.generation);
        let request = json!({"type":"sync_preferences","generation":saved.generation,
            "preferences":{"automatic":false,"interval":12,"include_prereleases":true},"held":true,"pause":"fortnight"});
        let before = now();
        writeln!(input, "{request}")?;
        assert_eq!(next()?["saved"], true);
        let received = Policy::read(&paths, a)?;
        assert!(received.held(&image) && !received.held(&root.join("another copy")));
        assert!(!received.automatic && received.interval == 12 && received.include_prereleases);
        assert!((before..=now()).contains(&(received.pause_until - 14 * 86400)));
        assert!(saved.lock(&paths).is_err());
        let mut all = global.clone();
        all.pause_all = 1;
        global = global.lock(&paths)?.save(all)?;
        assert_eq!(next()?["verity"]["pause_all"], 1);
        let mut resumed = received.clone();
        resumed.pause_until = 0;
        resumed.set_hold(&image, false);
        resumed.include_prereleases = false;
        let saved = received.lock(&paths)?.save(resumed)?;
        let msg = next()?;
        assert_eq!(msg["verity"]["pause_all"], 1);
        assert_eq!(msg["verity"]["pause_until"], 0);
        assert_eq!(msg["verity"]["held"], false);
        writeln!(input, "{request}")?;
        assert_eq!(next()?["conflict"], true);
        assert_eq!(Policy::read(&paths, a)?, saved);
        let mut all = global.clone();
        all.pause_all = 0;
        global = global.lock(&paths)?.save(all)?;
        assert_eq!(next()?["verity"]["pause_all"], 0);
        let mut end = saved.clone();
        end.linked = false;
        saved.lock(&paths)?.save(end)?;
        assert_eq!(next()?["verity"], json!({}));
        drop(input);
        assert!(child.wait()?.success());
        reader.join().unwrap();
        println!(
            "{} · linked live, updated in both directions, held one copy, resumed, rejected stale save, unlinked",
            a.name()
        );
    }
    assert_eq!(fs::read_dir(coordination::directory(&paths))?.count(), 4);
    Ok(())
}
