//! Recovery is local, explicit and non-overwriting. A receipt is a list of
//! claims, never authority for a new executable, command or arbitrary path.
use super::*;

const INVALID: &str = "This recovery record is incomplete or changed. Inspect the backup folder.";
const CONFLICT: &str = "A file now occupies the original location. Nothing will be replaced.";

fn folder(p: &Paths, id: &str) -> Result<PathBuf> {
    ensure!(trust::valid_hash(id), "{INVALID}");
    private(p, &base(p), false)?;
    let dir = base(p).join(id);
    private(p, &dir, false)?;
    Ok(dir)
}
fn read(p: &Paths, id: &str) -> Result<Record> {
    let dir = folder(p, id)?;
    let bytes = state::read_state(&dir.join("receipt.json"), 64 * 1024)?;
    ensure!(
        trust::sha256(&bytes).as_bytes() == state::read_state(&dir.join("receipt.sha256"), 64)?,
        "{INVALID}"
    );
    let record: Record = serde_json::from_slice(&bytes)?;
    ensure!(
        record.schema == 1
            && record.app != App::Verity
            && record.id()? == id
            && (1..=13).contains(&record.files.len())
            && record.version.len() <= 80
            && !(record.managed && record.gear),
        "{INVALID}"
    );
    for (n, part) in record.files.iter().enumerate() {
        ensure!(
            state::valid_path(&part.path)
                && part.path.starts_with(&p.home)
                && trust::valid_hash(&part.hash)
                && part.id.size <= trust::MAX_IMAGE
                && part.id.mode & !0o755 == 0
                && !record.files[..n]
                    .iter()
                    .any(|prev| prev.path == part.path || prev.kind == part.kind),
            "{INVALID}"
        );
    }
    Ok(record)
}

pub fn open_backup(p: &Paths, id: &str) -> Result<()> {
    let path = if id.is_empty() {
        let dir = base(p);
        private(p, &dir, false)?;
        dir
    } else {
        folder(p, id)?
    };
    linux::reveal_directory(&path)
}

/// Scan receipts on request only. A cleared History list or an application
/// restart does not hide a still-present backup.
pub fn backups(p: &Paths) -> Result<Value> {
    let dir = base(p);
    let mut entries = Vec::new();
    let mut skipped = 0;
    if !migration::absent(&dir) {
        private(p, &dir, false)?;
        for (n, item) in fs::read_dir(&dir)?.enumerate() {
            if n >= 2048 {
                skipped += 1;
                break;
            }
            let id = item?.file_name().to_string_lossy().into_owned();
            let Ok(record) = read(p, &id) else {
                skipped += 1;
                continue;
            };
            let folder = record.folder(p)?;
            let mut present = 0;
            let mut size = 0;
            for part in &record.files {
                if !migration::absent(&part.backup(&folder, record.app)) {
                    present += 1;
                    size += part.id.size;
                }
            }
            if present == 0 {
                continue;
            }
            entries.push(json!({"id":id,"at":record.at,"app":record.app,"version":record.version,
                "original":record.image()?.path,"backup":folder,"gear":record.gear,
                "complete":present==record.files.len(),"size":size,"data":record.files.iter().any(|part|part.kind.profile())}));
        }
    }
    entries.sort_by_key(|item| std::cmp::Reverse(item["at"].as_u64()));
    Ok(json!({"kind":"backups","entries":entries,"skipped":skipped,"path":dir}))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restore {
    id: String,
    source: Instance,
    record: Record,
    folder: PathBuf,
    policy: Policy,
    global: Policy,
    copies: usize,
}
impl Restore {
    pub fn history(&self) -> HistoryEntry {
        history(&self.source, true)
    }
    pub fn view(&self, token: u64) -> Value {
        json!({"kind":"restore","token":token,"app":self.source.app,"version":self.record.version,
            "method":self.source.method.label(),"files":describe(&self.record.files),
            "backup":self.folder,"copies":self.copies})
    }

    // Open all files without following links and keep locks through commit.
    // Only the authenticated application image may regain execute permission.
    fn moves(&self, p: &Paths) -> Result<Vec<Move>> {
        let i = &self.source;
        let mut moves = Vec::new();
        let image = i.image.as_ref().context(INVALID)?;
        for part in self.record.files.iter().rev() {
            let from = part.backup(&self.folder, i.app);
            let mut file = part.open(&from, false)?;
            let before = Identity::from(&file.metadata()?);
            ensure!(part.id.matches(&file.metadata()?), "{INVALID}");
            files::verify_content(p, i, part.kind, &from)?;
            let mode = match part.kind {
                Kind::Image => {
                    image.matches_header(&mut file)?;
                    ensure!(part.id.mode & 0o500 == 0o500, "{INVALID}");
                    part.id.mode & 0o755
                }
                Kind::Launcher | Kind::Icon => part.id.mode & 0o644,
                _ => 0o600,
            };
            ensure!(mode & 0o400 != 0, "{INVALID}");
            moves.push(Move {
                from,
                to: part.path.clone(),
                file,
                before,
                mode,
            });
        }
        Ok(moves)
    }
}
fn plan(
    local: &Local,
    platform: &Platform,
    index: &Index,
    all: &[Instance],
    id: &str,
) -> Result<Restore> {
    let p = &local.paths;
    let record = read(p, id)?;
    let app = record.app;
    check_local(local, platform, app)?;
    ensure!(
        !record.gear,
        "Reintegrate this AppImage using Gear Lever to preserve ownership."
    );
    let part = record.image()?;
    let image = index
        .get(&part.hash)
        .filter(|img| {
            img.app == app && img.target.sha256 == part.hash && img.target.size == part.id.size
        })
        .context(
            "An authenticated release record for this backup is unavailable. Check releases again.",
        )?;
    let method = if record.managed {
        Method::Managed
    } else {
        Method::Standalone
    };
    let mut i = Instance::basic(
        app,
        method,
        part.path.clone(),
        Some(image.build.clone()),
        "",
    );
    i.image = Some(image.clone());
    ensure!(i.local_version() == record.version, "{INVALID}");
    ensure_idle(all, app)?;
    let copies = all
        .iter()
        .filter(|other| other.app == app && other.installed())
        .count();
    validate_source(p, &i)?;
    let folder = record.folder(p)?;
    let dev = folder.metadata()?.dev();
    for file in &record.files {
        let dest = files::target(p, &i, file.kind)?;
        ensure!(dest == file.path, "{INVALID}");
        files::checked(p, &dest)?;
        ensure!(migration::absent(&dest), "{CONFLICT} {}", dest.display());
        ensure!(
            dest.parent().context(INVALID)?.metadata()?.dev() == dev,
            "Choose the original filesystem to restore this backup."
        );
    }
    ensure!(
        files::integrations(p, &i)?.is_empty(),
        "New shortcuts exist for this copy. Check them before restoring."
    );
    if record.files.iter().any(|f| f.kind.profile()) {
        ensure!(
            copies == 0,
            "Another installation may share these settings. Restore would affect that copy."
        );
        for (_, path) in files::profile_paths(p, &i)? {
            ensure!(migration::absent(&path), "{CONFLICT} {}", path.display());
        }
    }
    Ok(Restore {
        id: id.into(),
        source: i,
        record,
        folder,
        policy: local.policy(app).clone(),
        global: local.policy(App::Verity).clone(),
        copies,
    })
}
pub fn review_restore(
    local: &Local,
    platform: &Platform,
    index: &Index,
    all: &[Instance],
    id: &str,
) -> Result<Restore> {
    let reviewed = plan(local, platform, index, all, id)?;
    reviewed.moves(&local.paths)?;
    Ok(reviewed)
}
pub fn restore(
    local: &Local,
    platform: &Platform,
    index: &Index,
    system: bool,
    reviewed: &Restore,
) -> Result<HistoryEntry> {
    let p = &local.paths;
    let _guard = guard(p)?;
    let i = &reviewed.source;
    let check = || {
        let all = linux::discover(p, &local.settings, index, system);
        ensure!(
            plan(local, platform, index, &all, &reviewed.id)? == *reviewed,
            "{CHANGED}"
        );
        Ok::<_, anyhow::Error>(())
    };
    check()?;
    let moves = reviewed.moves(p)?;
    let _choices = reviewed.policy.lock(p)?;
    ensure!(
        Policy::read(p, App::Verity)? == reviewed.global,
        "Global update choices changed."
    );
    check()?;
    files::transaction(&moves, || {
        for part in &reviewed.record.files {
            let mut file = state::regular(&part.path)?;
            ensure!(
                part.id.matches(&file.metadata()?) && linux::fingerprint(&mut file)? == part.hash,
                "{CHANGED}"
            );
        }
        let all = linux::discover(p, &local.settings, index, system);
        ensure!(
            all.iter().any(|found| found.app == i.app
                && found.path == i.path
                && found.image == i.image
                && found.method == i.method),
            "The restored installation could not be verified in its original location."
        );
        Ok(())
    })
    .with_context(|| format!("Restore stopped. {RECOVERY}"))?;
    let mut entry = reviewed.history();
    entry.outcome = "Restored".into();
    entry.observed = Some(i.local_version());
    entry.integrity = "Signed release, AppImage contents and restored files verified".into();
    entry.message = "Restored to the original location. No existing files were replaced.".into();
    Ok(entry)
}
