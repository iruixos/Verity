use super::*;
use std::os::unix::fs::symlink;

// No executable in these fixtures. Inject a tiny, inert marked blob into a
// test-local index. tests/rehearse.rs also exercises real signed releases.
pub(crate) fn seed(p: &Paths, app: App, managed: bool) -> Result<(Index, PathBuf)> {
    let mut image = trust::bundled()
        .values()
        .find(|b| b.app == app && !b.historical && !b.build.preview())
        .context("Test requires a bundled current-format build")?
        .clone();
    let mut bytes = b"\x7fELF\x02\x01\0\0AI\x02\0\0\0\0\0\0\0\x3e\0".to_vec();
    bytes.extend_from_slice(&image.marker);
    image.target.size = bytes.len() as u64;
    image.target.sha256 = trust::sha256(&bytes);
    let path = if managed {
        state::create_file(&p.launcher(app), p.entry(app, true)?.as_bytes(), 0o644)?;
        state::create_file(&p.icon(app), app.icon(), 0o644)?;
        p.managed(app)
    } else {
        p.home
            .join("Applications")
            .join(format!("{}-test.AppImage", app.name()))
    };
    state::create_file(&path, &bytes, 0o750)?;
    Ok((Index::from([(image.target.sha256.clone(), image)]), path))
}
struct Fixture {
    _home: tempfile::TempDir,
    paths: Paths,
    image: PathBuf,
    host: Platform,
    index: Index,
    local: Local,
}
impl Fixture {
    fn new(managed: bool) -> Result<Self> {
        let home = tempfile::tempdir()?;
        let p = Paths::sandbox(home.path());
        let (index, image) = seed(&p, App::LinkWatch, managed)?;
        let (local, _) = Local::read(p.clone());
        Ok(Self {
            _home: home,
            paths: p,
            image,
            host: Platform::default(),
            index,
            local,
        })
    }
    fn all(&self) -> Vec<Instance> {
        linux::discover(&self.paths, &self.local.settings, &self.index, false)
    }
    fn review(&self) -> Result<Review> {
        let all = self.all();
        let i = all
            .iter()
            .find(|i| i.path == self.image)
            .context("Not discovered")?;
        review(&self.local, &self.host, &all, i)
    }
    fn remove(&self, r: &Review, data: bool) -> Result<String> {
        let entry = uninstall(&self.local, &self.host, &self.index, false, r, data)?;
        assert_eq!(entry.outcome, "Uninstalled");
        Ok(r.backup.file_name().unwrap().to_string_lossy().into_owned())
    }
    fn restore(&self, id: &str) -> Result<Restore> {
        review_restore(&self.local, &self.host, &self.index, &self.all(), id)
    }
    fn apply(&self, r: &Restore) -> Result<HistoryEntry> {
        restore(&self.local, &self.host, &self.index, false, r)
    }
}

#[test]
fn standalone_round_trip_preserves_identity_mode_and_detects_conflicts() -> Result<()> {
    let t = Fixture::new(false)?;
    let original = Identity::from(&t.image.metadata()?);
    let r = t.review()?;
    assert_eq!(r.files.len(), 1);
    let id = t.remove(&r, false)?;
    assert!(migration::absent(&t.image));
    assert!(t.remove(&r, false).is_err());
    let backup = r.files[0].backup(&r.backup, App::LinkWatch);
    assert_eq!(backup.metadata()?.mode() & 0o777, 0o600);
    let restore = t.restore(&id)?;
    symlink(t.paths.home.join("absent"), &t.image)?;
    assert!(t.apply(&restore).is_err());
    assert!(t.image.is_symlink() && backup.is_file());
    fs::remove_file(&t.image)?;
    state::create_file(&t.image, b"created after uninstall", 0o600)?;
    assert!(t.restore(&id).is_err());
    assert_eq!(fs::read(&t.image)?, b"created after uninstall");
    fs::remove_file(&t.image)?;
    assert_eq!(t.apply(&t.restore(&id)?)?.outcome, "Restored");
    assert!(original.matches(&t.image.metadata()?));
    assert_eq!(t.image.metadata()?.mode() & 0o777, 0o750);
    assert!(t.apply(&restore).is_err());
    assert!(backups(&t.paths)?["entries"].as_array().unwrap().is_empty());
    Ok(())
}

#[test]
fn changed_or_shared_launchers_and_paths_block_removal() -> Result<()> {
    let t = Fixture::new(true)?;
    let app = App::LinkWatch;
    let r = t.review()?;
    let launcher = t.paths.launcher(app);
    let original = fs::read(&launcher)?;
    fs::write(&launcher, b"changed")?;
    assert!(t.remove(&r, false).is_err() && t.review().is_err());
    fs::write(&launcher, &original)?;
    assert!(t.remove(&r, false).is_err()); // bytes match, file changed
    let extra = launcher.with_file_name("other.desktop");
    fs::write(&extra, &original)?;
    assert!(t.review().is_err());
    fs::write(
        &extra,
        b"[Desktop Entry]\nIcon=org.iruixos.verity.linkwatch\n",
    )?;
    assert!(t.review().is_err());
    fs::remove_file(&extra)?;
    let icon = t.paths.icon(app);
    fs::remove_file(&icon)?;
    symlink(&launcher, &icon)?;
    assert!(t.review().is_err());
    fs::remove_file(&icon)?;
    fs::hard_link(&t.image, &extra)?;
    assert!(t.review().is_err());
    assert_eq!(fs::read(&launcher)?, original);
    assert!(t.image.exists() && migration::absent(&r.backup));
    Ok(())
}

#[test]
fn signed_identity_alone_cannot_override_ownership_or_running_app() -> Result<()> {
    let mut t = Fixture::new(true)?;
    let r = t.review()?;
    let lock = File::open(&t.image)?;
    lock.try_lock_shared()?;
    assert!(t.remove(&r, false).is_err());
    lock.unlock()?;
    t.host.sandboxed = true;
    assert!(t.review().is_err() && t.remove(&r, false).is_err());
    t.host.sandboxed = false;
    let mut i = r.source().clone();
    for method in [
        Method::Pacman,
        Method::Dpkg,
        Method::Rpm,
        Method::Flatpak,
        Method::GearRecord,
        Method::Manual,
        Method::Unknown,
        Method::SelfMonitor,
        Method::GearLever,
    ] {
        i.method = method;
        assert!(!supported(&i));
        assert!(!guidance(&i).is_empty());
    }
    i.method = Method::Standalone;
    i.app = App::Verity;
    assert!(!supported(&i));
    let mut policy = t.local.policy(App::LinkWatch).clone();
    policy.pause_until = crate::coordination::deadline("indefinite", now())?;
    t.local.save_policy(policy)?;
    assert!(t.remove(&r, false).is_err());
    assert!(t.image.exists() && migration::absent(&r.backup));
    Ok(())
}

#[test]
fn keep_shared_portable_unsafe_or_changed_data() -> Result<()> {
    let t = Fixture::new(true)?;
    let settings = t.paths.config.join("iruixos-linkwatch/settings.json");
    state::create_file(&settings, b"private", 0o600)?;
    let r = t.review()?;
    assert_eq!(r.profile.len(), 1);
    fs::write(&settings, b"new settings")?;
    assert!(t.remove(&r, true).is_err());
    let (_, other) = seed(&t.paths, App::LinkWatch, false)?;
    let shared = t.review()?;
    assert_eq!(shared.copies, 2);
    assert!(shared.profile.is_empty() && t.remove(&shared, true).is_err());
    fs::remove_file(other)?;
    let portable = t.image.with_extension("AppImage.home");
    fs::create_dir(&portable)?;
    let blocked = t.review()?;
    assert!(blocked.profile.is_empty() && t.remove(&blocked, true).is_err());
    fs::remove_dir(portable)?;
    let alias = settings.with_file_name("alias");
    fs::hard_link(&settings, &alias)?;
    let blocked = t.review()?;
    assert!(blocked.profile.is_empty() && t.remove(&blocked, true).is_err());
    t.remove(&blocked, false)?;
    assert_eq!(fs::read(&alias)?, b"new settings");
    assert!(settings.exists());
    Ok(())
}

#[test]
fn startup_and_both_databases_move_only_as_reviewed() -> Result<()> {
    let t = Fixture::new(true)?;
    let login = t
        .paths
        .config
        .join("autostart/org.iruixos.linkwatch.desktop");
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName=iruixos LinkWatch\nComment=Read-only network adapter and kernel link monitor\nExec=\"{}\" --appimage-extract-and-run --login\nIcon=org.iruixos.linkwatch\nStartupWMClass=org.iruixos.linkwatch\nTerminal=false\nCategories=System;Monitor;Network;\nX-GNOME-Autostart-enabled=true\n",
        t.image.display()
    );
    state::create_file(&login, entry.as_bytes(), 0o600)?;
    let mut targets = Vec::new();
    let db = t.paths.state.parent().unwrap().join("iruixos-linkwatch");
    for name in ["events.sqlite3", "activity.sqlite3"] {
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let file = db.join(format!("{name}{suffix}"));
            state::create_file(&file, b"test fixture", 0o600)?;
            targets.push(file);
        }
    }
    let log = db.join("app.log");
    state::create_file(&log, b"untouched", 0o600)?;
    let review = t.review()?;
    assert_eq!(review.files.len(), 4);
    assert_eq!(review.profile.len(), 8);
    fs::write(&login, format!("{entry}Hidden=true\n"))?;
    assert!(t.remove(&review, true).is_err() && t.review().is_err());
    fs::write(&login, entry.as_bytes())?;
    let id = t.remove(&t.review()?, true)?;
    assert!(!login.exists() && targets.iter().all(|p| !p.exists()) && log.exists());
    let settings = t.paths.config.join("iruixos-linkwatch/settings.json");
    state::create_file(&settings, b"new settings", 0o600)?;
    assert!(t.restore(&id).is_err()); // no mixed old and new profiles
    fs::remove_file(settings)?;
    let restored = t.restore(&id)?;
    t.apply(&restored)?;
    assert_eq!(fs::read(&login)?, entry.as_bytes());
    for file in targets {
        assert_eq!(fs::read(file)?, b"test fixture");
    }
    assert_eq!(fs::read(log)?, b"untouched");
    Ok(())
}

#[test]
fn backup_tokens_receipts_and_image_are_untrusted() -> Result<()> {
    let t = Fixture::new(true)?;
    let review = t.review()?;
    let id = t.remove(&review, false)?;
    let backup = review.files[0].backup(&review.backup, App::LinkWatch);
    for invalid in ["", "..", "..//", "/tmp", &"0".repeat(64)] {
        assert!(t.restore(invalid).is_err());
    }
    let receipt = review.backup.join("receipt.json");
    let bytes = fs::read(&receipt)?;
    fs::write(&receipt, b"{}")?;
    assert!(t.restore(&id).is_err());
    assert_eq!(backups(&t.paths)?["skipped"], 1);
    fs::write(&receipt, &bytes)?;
    let approved = t.restore(&id)?;
    let icon = review.backup.join("icon.svg");
    let original = fs::read(&icon)?;
    fs::write(&icon, vec![0u8; original.len()])?;
    assert!(t.restore(&id).is_err() && t.apply(&approved).is_err());
    fs::write(&icon, &original)?;
    let mut modified = fs::read(&backup)?;
    modified[12] ^= 1;
    fs::write(&backup, &modified)?;
    assert!(t.restore(&id).is_err() && t.apply(&approved).is_err());
    assert!(!t.image.exists() && !t.paths.launcher(App::LinkWatch).exists());
    Ok(())
}

#[test]
fn late_move_failure_rolls_back_without_overwriting() -> Result<()> {
    let t = Fixture::new(true)?;
    let mut moves = Vec::new();
    let r = t.review()?;
    for part in &r.files {
        moves.push(Move {
            from: part.path.clone(),
            to: t.paths.home.join(part.kind.label()),
            file: part.open(&part.path, true)?,
            mode: 0o600,
            before: part.id.clone(),
        });
    }
    state::create_file(&moves[2].to, b"untouchable", 0o600)?;
    assert!(files::transaction(&moves, || Ok(())).is_err());
    assert!(moves[0].from.exists() && moves[1].from.exists());
    assert_eq!(moves[0].file.metadata()?.mode() & 0o777, 0o750);
    assert_eq!(fs::read(&moves[2].to)?, b"untouchable");
    fs::remove_file(&moves[2].to)?;
    for m in &mut moves {
        m.before = Identity::from(&m.file.metadata()?);
    }
    assert!(files::transaction(&moves, || anyhow::bail!("verification failed")).is_err());
    for m in moves {
        assert!(!m.to.exists() && m.before.matches(&m.from.metadata()?));
        assert_eq!(m.from.metadata()?.mode() & 0o777, m.before.mode);
    }
    Ok(())
}

// Reviewing never creates a recovery tree or follows one supplied by another process.
#[test]
fn private_backup_root_is_validated_before_approval_and_again_before_commit() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let t = Fixture::new(true)?;
    let root = base(&t.paths);
    let r = t.review()?;
    assert!(!root.exists());
    let elsewhere = t.paths.home.join("unrelated");
    secure_dir(&elsewhere, true)?;
    secure_dir(&t.paths.state, true)?;
    symlink(&elsewhere, &root)?;
    assert!(t.review().is_err() && t.remove(&r, false).is_err());
    assert!(t.image.exists() && fs::read_dir(&elsewhere)?.next().is_none());
    fs::remove_file(&root)?;
    secure_dir(&root, true)?;
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755))?;
    assert!(t.review().is_err() && t.remove(&r, false).is_err());
    assert!(t.image.exists() && fs::read_dir(&root)?.next().is_none());
    Ok(())
}

#[test]
fn even_a_rechecksummed_receipt_cannot_redirect_a_profile_or_make_it_executable() -> Result<()> {
    let t = Fixture::new(true)?;
    let settings = t.paths.config.join("iruixos-linkwatch/settings.json");
    state::create_file(&settings, b"private", 0o600)?;
    let review = t.review()?;
    let id = t.remove(&review, true)?;
    let receipt = review.backup.join("receipt.json");
    let checksum = review.backup.join("receipt.sha256");
    let mut record: Record = serde_json::from_slice(&fs::read(&receipt)?)?;
    let total: u64 = record.files.iter().map(|part| part.id.size).sum();
    assert_eq!(backups(&t.paths)?["entries"][0]["size"], total);
    let save = |record: &Record| -> Result<()> {
        let bytes = serde_json::to_vec(record)?;
        fs::write(&receipt, &bytes)?;
        fs::write(&checksum, trust::sha256(&bytes))?;
        Ok(())
    };
    let bogus = t.paths.home.join(".profile");
    record.files.last_mut().unwrap().path = bogus.clone();
    save(&record)?;
    assert!(t.restore(&id).is_err() && !bogus.exists());
    let profile = record.files.last_mut().unwrap();
    profile.path = settings.clone();
    profile.id.mode = 0o755;
    save(&record)?;
    t.apply(&t.restore(&id)?)?;
    assert_eq!(settings.metadata()?.mode() & 0o777, 0o600);
    assert_eq!(fs::read(&settings)?, b"private");
    Ok(())
}
