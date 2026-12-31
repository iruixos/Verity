//! Optional local-only transaction test using genuine, previously downloaded
//! release files. All publications go into a new tempdir and none are run.
use anyhow::{Context, Result, ensure};
use std::{
    env, fs,
    io::Cursor,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use verity_core::{
    catalog::App,
    github::{Cache, Github, Response, Transport},
    install::{Transaction, migration},
    linux::{self, Method, Platform},
    now,
    plan::{Plan, Planner},
    releases::Release,
    state::{Local, Paths},
    trust::Index,
};
struct LocalRelease {
    dir: PathBuf,
    release: Release,
    corrupt: bool,
}
impl LocalRelease {
    fn read(root: &Path, tag: &str) -> Result<Self> {
        let dir = root.join(tag);
        let release = serde_json::from_slice(&fs::read(dir.join("release.json"))?)?;
        Ok(Self {
            dir,
            release,
            corrupt: false,
        })
    }
}
impl Transport for LocalRelease {
    fn request(&mut self, url: &str, api: bool, _: Option<&str>, large: bool) -> Result<Response> {
        let data: Box<dyn std::io::Read> = if api {
            if url.contains("?per_page=") {
                Box::new(Cursor::new(serde_json::to_vec(&[&self.release])?))
            } else {
                Box::new(Cursor::new(serde_json::to_vec(&self.release)?))
            }
        } else {
            let a = self
                .release
                .assets
                .iter()
                .find(|a| a.browser_download_url == url)
                .context("unknown test asset")?;
            ensure!(
                !a.name.contains('/') && !a.name.starts_with('.'),
                "invalid fixture"
            );
            if large && self.corrupt {
                let mut bytes = fs::read(self.dir.join(&a.name))?;
                bytes[350] ^= 1;
                Box::new(Cursor::new(bytes))
            } else {
                Box::new(fs::File::open(self.dir.join(&a.name))?)
            }
        };
        Ok(Response {
            status: 200,
            headers: Default::default(),
            body: data,
        })
    }
}
struct Test {
    local: Local,
    index: Index,
    github: Github<LocalRelease>,
    host: Platform,
    app: App,
}
impl Test {
    fn plan(&mut self, edition: &str) -> Result<Plan> {
        let app = self.app;
        self.github
            .refresh(app, self.local.settings.apps[&app].previews, true)?;
        let rows = linux::discover(&self.local.paths, &self.local.settings, &self.index, false);
        let planner = Planner {
            paths: &self.local.paths,
            platform: &self.host,
            at: now(),
            interval: 60,
        };
        let row = planner.row(
            rows.iter().find(|i| i.app == app).unwrap(),
            &self.local.settings.apps[&app],
            self.github.cache.records.get(&app),
        );
        row.plans
            .into_iter()
            .find(|p| p.image.target.edition == edition)
            .context(row.reason)
    }
    fn choose(&mut self) -> Result<Plan> {
        let app = self.app;
        let instances =
            linux::discover(&self.local.paths, &self.local.settings, &self.index, false);
        let instance = instances
            .iter()
            .find(|i| i.app == app)
            .context("Missing app")?;
        let previews = self.local.settings.apps[&app].previews;
        let catalog = verity_core::versions::Catalog::load(&self.local.receipts);
        let target = catalog
            .for_copy(instance, &self.host, previews, now())
            .into_iter()
            .find(|c| c.tag == self.github.client.release.tag_name)
            .context("Unaudited switch")?;
        let release = self.github.by_tag(app, &target.tag, previews)?;
        Planner {
            paths: &self.local.paths,
            platform: &self.host,
            at: now(),
            interval: 60,
        }
        .specific(instance, &release, previews, &target.image)
    }
    fn resume(&mut self, path: &Path) -> Result<()> {
        let mut policy = self.local.policy(self.app).clone();
        assert!(policy.held(path));
        policy.set_hold(path, false);
        self.local.save_policy(policy)
    }
    fn apply(&mut self, p: &Plan, cancel_download: bool) -> String {
        let cancel = AtomicBool::new(false);
        let phases = Mutex::new(vec![]);
        let mut tx = Transaction {
            github: &mut self.github,
            local: &mut self.local,
            index: &mut self.index,
            platform: &self.host,
            system: false,
            cancel: &cancel,
            emit: &|progress| {
                phases.lock().unwrap().push(progress.phase);
                if cancel_download && progress.phase == "Downloading" && progress.bytes > 0 {
                    cancel.store(true, Ordering::Release);
                }
            },
        };
        let entry = tx.execute(p);
        println!(
            "{} {} → {} · {} · {}",
            p.app().name(),
            entry.before,
            entry.target,
            entry.outcome,
            entry.message
        );
        if matches!(
            entry.outcome.as_str(),
            "Installed" | "Updated" | "Downgraded" | "Switched"
        ) {
            assert_eq!(entry.observed.as_deref(), Some(entry.target.as_str()));
            assert_eq!(
                phases.lock().unwrap().last(),
                Some(&"Re-detecting installation")
            );
        }
        let result = entry.outcome.clone();
        self.local.history.record(entry);
        result
    }
}

fn private_paths(tmp: &Path) -> Paths {
    Paths {
        home: tmp.into(),
        data: tmp.join("data"),
        config: tmp.join("config"),
        state: tmp.join("state"),
        cache: tmp.join("cache"),
        extract_login: false,
        portable: None,
        portable_digest: Default::default(),
        executable: tmp.join("verity"),
    }
}

#[test]
#[ignore = "Requires verified local AppImage fixtures specified by VERITY_TEST_ARTIFACTS"]
fn isolated_release_transactions() -> Result<()> {
    let root =
        PathBuf::from(env::var_os("VERITY_TEST_ARTIFACTS").context("set VERITY_TEST_ARTIFACTS")?);
    let home = tempfile::tempdir()?;
    let tmp = home.path();
    let paths = private_paths(tmp);
    let (local, _) = Local::read(paths.clone());
    let host = Platform {
        arch: "x86_64".into(),
        glibc: 44,
        v3: true,
        nvidia: true,
        audio: true,
        system_qt: true,
        extract: true,
        disk_sandbox: true,
        ..Default::default()
    };
    let mut test = Test {
        app: App::LinkWatch,
        host,
        local,
        index: linux::known_index(&Default::default()),
        github: Github {
            client: LocalRelease::read(&root, "linkwatch-old")?,
            cache: Cache::default(),
        },
    };
    let edition = "x86_64-system-qt";
    let plan = test.plan(edition)?;
    let dest = &plan.destination;
    assert!(plan.new_install());
    test.github.client.release.id += 1;
    assert_eq!(test.apply(&plan, false), "Failed");
    test.github.client.release.id -= 1;
    assert_eq!(test.apply(&plan, true), "Cancelled");
    assert!(!dest.exists());
    test.github.client.corrupt = true;
    assert_eq!(test.apply(&plan, false), "Failed");
    assert!(!dest.exists());
    test.github.client.corrupt = false;
    fs::write(dest, b"Somebody else's file")?;
    assert_eq!(test.apply(&plan, false), "Failed");
    assert_eq!(fs::read(dest)?, b"Somebody else's file");
    fs::remove_file(dest)?;
    assert_eq!(test.apply(&plan, false), "Installed");
    assert_eq!(fs::read(paths.icon(test.app))?, test.app.icon());
    assert!(paths.launcher(test.app).is_file());
    let launch = fs::read(paths.launcher(test.app))?;
    assert_eq!(dest.metadata()?.mode() & 0o777, 0o700);
    fs::set_permissions(dest, fs::Permissions::from_mode(0o750))?;
    let old = fs::read(dest)?;
    test.github.client = LocalRelease::read(&root, "linkwatch-new")?;
    let upgrade = test.plan(edition)?;
    assert!(!upgrade.new_install());
    assert!(upgrade.instance.launchable());
    assert_eq!(upgrade.instance.method, Method::Managed);
    let user = fs::File::open(dest)?;
    user.lock_shared()?;
    assert_eq!(test.apply(&upgrade, false), "Failed");
    assert_eq!(fs::read(dest)?, old);
    drop(user);
    assert_eq!(test.apply(&upgrade, false), "Updated");
    assert_eq!(dest.metadata()?.mode() & 0o777, 0o750);
    assert_eq!(fs::read(paths.launcher(test.app))?, launch);
    assert!(
        dest.parent()
            .unwrap()
            .read_dir()?
            .flatten()
            .any(|e| fs::read(e.path()).is_ok_and(|bytes| bytes == old))
    );
    assert_eq!(test.local.history.entries.len(), 7);
    let head = test.github.cache.records[&test.app].snapshot.clone();
    test.github.client = LocalRelease::read(&root, "linkwatch-old")?;
    let selected = test.choose()?;
    assert!(selected.selected() && selected.downgrade());
    assert_eq!(test.apply(&selected, false), "Downgraded");
    assert_eq!(fs::read(dest)?, old);
    assert!(test.local.policy(test.app).held(dest));
    for fixture in ["linkwatch-1.0.2", "linkwatch-1.0.0"] {
        test.github.client = LocalRelease::read(&root, fixture)?;
        let p = test.choose()?;
        assert!(p.image.historical && p.downgrade() && p.selected());
        test.github.client.release.id += 1;
        assert_eq!(test.apply(&p, false), "Failed");
        test.github.client.release.id -= 1;
        test.github.client.corrupt = true;
        assert_eq!(test.apply(&p, false), "Failed");
        test.github.client.corrupt = false;
        assert_eq!(test.apply(&p, true), "Cancelled");
        assert_eq!(test.apply(&p, false), "Downgraded");
        assert!(test.local.policy(test.app).held(dest));
        assert_eq!(fs::read(paths.launcher(test.app))?, launch);
    }
    assert_eq!(test.github.cache.records[&test.app].snapshot, head);
    test.github.client = LocalRelease::read(&root, "linkwatch-new")?;
    test.local = Local::read(paths.clone()).0;
    test.local.apply_channels();
    assert!(test.local.policy(test.app).held(dest));
    let back = test.plan(edition)?;
    assert!(back.instance.image.as_ref().unwrap().historical);
    assert_eq!(test.apply(&back, false), "Failed");
    test.resume(dest)?;
    assert_eq!(test.apply(&back, false), "Updated");
    println!("LinkWatch · historical builds held across restart and explicit resume");
    for (app, dir, edition) in [
        (App::DiskLens, "disklens", "x86_64"),
        (App::Vocum, "vocum", "x86_64-v3"),
    ] {
        test.app = app;
        test.github.client = LocalRelease::read(&root, &format!("{dir}-old"))?;
        let new = test.plan(edition)?;
        assert_eq!(test.apply(&new, false), "Installed");
        let launcher = fs::read(paths.launcher(app))?;
        let before = new.image.target.sha256.clone();
        test.github.client = LocalRelease::read(&root, dir)?;
        let next = test.plan(edition)?;
        assert_eq!(test.apply(&next, false), "Updated");
        assert_eq!(fs::read(paths.launcher(app))?, launcher);
        assert!(
            next.destination
                .parent()
                .unwrap()
                .read_dir()?
                .flatten()
                .any(|e| {
                    e.file_name().to_string_lossy().starts_with(".verity-")
                        && linux::fingerprint(&mut fs::File::open(e.path()).unwrap())
                            .is_ok_and(|sha| sha == before)
                })
        );
    }
    test.app = App::Vocum;
    test.github.client = LocalRelease::read(&root, "vocum-preview")?;
    assert!(test.plan("x86_64-v3").is_err());
    test.local
        .settings
        .apps
        .get_mut(&test.app)
        .unwrap()
        .previews = true;
    let preview = test.plan("x86_64-v3")?;
    assert!(preview.previews && preview.image.build.preview());
    assert_eq!(test.apply(&preview, false), "Updated");
    test.local
        .settings
        .apps
        .get_mut(&test.app)
        .unwrap()
        .previews = false;
    test.github.client = LocalRelease::read(&root, "vocum")?;
    assert!(test.plan("x86_64-v3").is_err());
    println!("Vocum · explicit preview accepted · automatic downgrade refused");
    for (app, fixture, current) in [
        (App::Vocum, "vocum-1.2.2", "vocum"),
        (App::DiskLens, "disklens-old", "disklens"),
    ] {
        test.app = app;
        let mut link = test.local.policy(app).clone();
        link.linked = true;
        link.include_prereleases = true;
        test.local.save_policy(link)?;
        test.github.client = LocalRelease::read(&root, fixture)?;
        let older = test.choose()?;
        assert!(older.downgrade());
        assert_eq!(test.apply(&older, false), "Downgraded");
        assert!(
            !test.local.policy(app).include_prereleases && !test.local.settings.apps[&app].previews
        );
        test.resume(&older.destination)?;
        test.github.client = LocalRelease::read(&root, current)?;
        let back = test.plan(&older.image.target.edition)?;
        assert_eq!(test.apply(&back, false), "Updated");
    }
    for (directory, version) in [("disklens-old", "1.0.0"), ("disklens", "1.1.0")] {
        let name = format!("DiskLens-{version}-linux-x86_64");
        let path = tmp.join("Applications").join(&name).join("disklens");
        fs::create_dir_all(path.parent().unwrap())?;
        fs::copy(root.join(directory).join(name), &path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
        let seen = linux::discover(&paths, &test.local.settings, &test.index, false);
        let record = seen
            .iter()
            .find(|i| i.path == path)
            .context("missing native binary")?;
        assert_eq!(record.local_version(), version);
        assert_eq!(record.method, Method::Manual);
        assert!(!record.launchable() && !record.method.replaceable());
        println!("DiskLens native {version} · recognized by hash · monitor only");
    }
    assert_eq!(
        linux::discover(&paths, &test.local.settings, &test.index, false)
            .iter()
            .filter(|i| i.launchable())
            .count(),
        3
    );
    Ok(())
}

// Each directory is an unchanged, signed upload set. Construct an in-memory
// API envelope for these as-yet unpublished files. The HTTP code is never run.
fn staged_release(root: &Path, app: App, tag: &str) -> Result<LocalRelease> {
    use verity_core::{releases::Asset, trust};
    let dir = root.join(app.name());
    let mut assets = vec![];
    for file in fs::read_dir(&dir)? {
        let f = file?;
        let name = f
            .file_name()
            .into_string()
            .ok()
            .context("Non-UTF-8 asset")?;
        ensure!(f.file_type()?.is_file(), "Unsafe test asset");
        let mut input = fs::File::open(f.path())?;
        assets.push(Asset {
            id: 1 + assets.len() as u64,
            size: f.metadata()?.len(),
            browser_download_url: format!("{}/releases/download/{tag}/{name}", app.repo()),
            state: "uploaded".into(),
            digest: Some(format!("sha256:{}", linux::fingerprint(&mut input)?)),
            content_type: None,
            name,
        });
    }
    let proof = trust::Proof {
        raw: fs::read_to_string(dir.join(trust::MANIFEST))?,
        signature: trust::hex(&fs::read(dir.join(trust::SIGNATURE))?),
    };
    let manifest = proof.authorize(app, tag, now())?;
    let release = Release {
        id: 42,
        tag_name: tag.into(),
        draft: false,
        prerelease: app.parse_tag(tag)?.preview(),
        name: None,
        body: None,
        published_at: Some("2026-12-29T00:00:00Z".into()),
        html_url: format!("{}/releases/tag/{tag}", app.repo()),
        assets,
    };
    let inventory = &release
        .signed_list(app)?
        .context("Missing signed inventory")?
        .name;
    let bytes = fs::read(dir.join(inventory))?;
    let mut signature = fs::read(dir.join(format!("{inventory}.sig")))?;
    trust::verify_inventory(app, &bytes, &signature)?;
    signature[1] ^= 1;
    assert!(trust::verify_inventory(app, &bytes, &signature).is_err());
    let mut incomplete = release.clone();
    incomplete
        .assets
        .retain(|a| a.name != format!("{inventory}.sig"));
    assert!(incomplete.signed_list(app).is_err());
    let home = tempfile::tempdir()?;
    let paths = private_paths(home.path());
    fs::create_dir(home.path().join("Applications"))?;
    for t in &manifest.targets {
        let path = home.path().join("Applications").join(&t.name);
        fs::copy(dir.join(&t.name), &path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
        let instance = linux::inspect_image(&paths, app, &path, false, trust::bundled())?;
        let image = instance.image.context("Detection missed staged edition")?;
        assert_eq!(image, manifest.image(t)?);
        assert!(image.cooperates());
        assert_eq!(instance.method, Method::Standalone);
    }
    Ok(LocalRelease {
        dir,
        release,
        corrupt: false,
    })
}

#[test]
#[ignore = "Needs original signed peer upload folders and previous releases in VERITY_TEST_ARTIFACTS"]
fn signed_peer_round_trips() -> Result<()> {
    use verity_core::coordination::Policy;
    let root =
        PathBuf::from(env::var_os("VERITY_TEST_ARTIFACTS").context("set VERITY_TEST_ARTIFACTS")?);
    for (app, tag, old, edition) in [
        (App::LinkWatch, "release-1.1.2", "linkwatch-new", "x86_64"),
        (App::DiskLens, "release-1.1.1", "disklens", "x86_64"),
        (App::Vocum, "beta-1.3.0-16", "vocum-preview", "x86_64"),
    ] {
        let home = tempfile::tempdir()?;
        let paths = private_paths(home.path());
        let (local, _) = Local::read(paths.clone());
        let mut test = Test {
            app,
            local,
            host: Platform {
                arch: "x86_64".into(),
                glibc: 44,
                v3: true,
                audio: true,
                nvidia: true,
                disk_sandbox: true,
                system_qt: true,
                extract: true,
                ..Default::default()
            },
            index: linux::known_index(&Default::default()),
            github: Github {
                client: LocalRelease::read(&root, old)?,
                cache: Cache::default(),
            },
        };
        let mut p = test.local.policy(app).clone();
        p.linked = true;
        p.automatic = true;
        p.include_prereleases = app == App::Vocum;
        test.local.save_policy(p)?;
        let previous = test.plan(edition)?;
        assert_eq!(test.apply(&previous, false), "Installed");
        let dest = &previous.destination;
        let old_digest = linux::fingerprint(&mut fs::File::open(dest)?)?;
        let launch = fs::read(paths.launcher(app))?;
        test.github.client = staged_release(&root, app, tag)?;
        let plan = test.plan(edition)?;
        assert!(plan.image.cooperates());
        // A peer editing during review invalidates approval, even if only
        // the interval changed. A fresh review may then proceed.
        let before = Policy::read(&paths, app)?;
        let mut changed = before.clone();
        changed.interval = 12;
        before.lock(&paths)?.save(changed)?;
        assert_eq!(test.apply(&plan, false), "Failed");
        assert_eq!(linux::fingerprint(&mut fs::File::open(dest)?)?, old_digest);
        test.local = Local::read(paths.clone()).0;
        test.local.apply_channels();
        let plan = test.plan(edition)?;
        assert_eq!(test.apply(&plan, false), "Updated");
        let latest = std::mem::replace(&mut test.github.client, LocalRelease::read(&root, old)?);
        let down = test.choose()?;
        assert_eq!(test.apply(&down, false), "Downgraded");
        let held = Policy::read(&paths, app)?;
        assert!(held.held(dest) && held.linked && held.interval == 12);
        test.github.client = latest;
        let stale = test.plan(edition)?;
        assert_eq!(test.apply(&stale, false), "Failed");
        let mut resume = held.clone();
        resume.set_hold(dest, false);
        held.lock(&paths)?.save(resume)?;
        test.local = Local::read(paths.clone()).0;
        test.local.apply_channels();
        let go = test.plan(edition)?;
        assert_eq!(test.apply(&go, false), "Updated");
        assert!(!Policy::read(&paths, app)?.held(dest));
        assert_eq!(launch, fs::read(paths.launcher(app))?);
    }
    Ok(())
}

#[test]
#[ignore = "needs signed Vocum 1.3.0, Beta 16 and 1.2.4 fixtures"]
fn vocum_stable_round_trips() -> Result<()> {
    use verity_core::coordination::Policy;
    let root =
        PathBuf::from(env::var_os("VERITY_TEST_ARTIFACTS").context("set VERITY_TEST_ARTIFACTS")?);
    let stable = root.join("stable");
    let app = App::Vocum;
    for (beta, edition) in [(true, "x86_64"), (true, "x86_64-v3"), (false, "x86_64-v3")] {
        let home = tempfile::tempdir()?;
        let paths = private_paths(home.path());
        let mut test = Test {
            app,
            local: Local::read(paths.clone()).0,
            host: Platform {
                arch: "x86_64".into(),
                glibc: if beta { 39 } else { 44 },
                v3: edition.ends_with("-v3"),
                nvidia: !beta,
                audio: true,
                extract: true,
                ..Default::default()
            },
            index: linux::known_index(&Default::default()),
            github: Github {
                client: if beta {
                    staged_release(&root, app, "beta-1.3.0-16")?
                } else {
                    LocalRelease::read(&root, "vocum")?
                },
                cache: Cache::default(),
            },
        };
        let mut policy = test.local.policy(app).clone();
        policy.linked = true;
        policy.interval = 12;
        policy.automatic = true;
        policy.include_prereleases = beta;
        test.local.save_policy(policy)?;
        let prev = test.plan(edition)?;
        assert_eq!(test.apply(&prev, false), "Installed");
        let dest = &prev.destination;
        let fingerprint = || linux::fingerprint(&mut fs::File::open(dest)?);
        let original = fingerprint()?;
        let launch = fs::read(paths.launcher(app))?;
        let stable_profile = paths.config.join("Vocum/Vocum.conf");
        let beta_profile = paths.config.join("Vocum/VocumBeta.conf");
        verity_core::state::create_file(&stable_profile, b"stable", 0o600)?;
        verity_core::state::create_file(&beta_profile, b"beta", 0o600)?;
        let target = staged_release(&stable, app, "release-1.3.0")?;
        let older = std::mem::replace(&mut test.github.client, target);
        let plan = test.plan(edition)?;
        assert!(plan.image.cooperates() && !plan.image.build.preview() && !plan.new_install());
        assert_eq!(&plan.destination, dest);
        test.github.client.corrupt = true;
        assert_eq!(test.apply(&plan, false), "Failed");
        assert_eq!(fingerprint()?, original);
        assert_eq!(Policy::read(&paths, app)?.include_prereleases, beta);
        test.github.client.corrupt = false;
        assert_eq!(test.apply(&plan, false), "Updated");
        assert_eq!(fingerprint()?, plan.image.target.sha256);
        let mut synced = Policy::read(&paths, app)?;
        assert!(synced.linked && synced.automatic && !synced.include_prereleases);
        assert!(!synced.held(dest) && !test.local.settings.apps[&app].previews);
        assert_eq!(synced.interval, 12);
        let latest = std::mem::replace(&mut test.github.client, older);
        if beta {
            assert!(test.choose().is_err());
            synced.include_prereleases = true;
            test.local.save_policy(synced)?;
        }
        let down = test.choose()?;
        assert!(down.downgrade() && down.selected());
        assert_eq!(test.apply(&down, false), "Downgraded");
        assert_eq!(fingerprint()?, original);
        assert!(Policy::read(&paths, app)?.held(dest));
        test.github.client = latest;
        test.local = Local::read(paths.clone()).0;
        test.local.apply_channels();
        let paused = test.plan(edition)?;
        assert_eq!(test.apply(&paused, false), "Failed");
        assert_eq!(fingerprint()?, original);
        test.resume(dest)?;
        let specific = test.choose()?;
        assert!(specific.selected() && !specific.downgrade());
        assert_eq!(specific.image, plan.image);
        assert_eq!(test.apply(&specific, false), "Switched");
        assert!(Policy::read(&paths, app)?.held(dest));
        test.resume(dest)?;
        assert_eq!(fingerprint()?, plan.image.target.sha256);
        assert_eq!(launch, fs::read(paths.launcher(app))?);
        let last = Policy::read(&paths, app)?;
        assert!(!last.include_prereleases && !last.held(dest) && last.interval == 12);
        assert_eq!(fs::read(stable_profile)?, b"stable");
        assert_eq!(fs::read(beta_profile)?, b"beta");
        println!(
            "PASS Vocum {edition} beta={beta} · verified signature, refused corrupted payload, upgraded, downgraded, held, resumed, selected 1.3.0 and preserved launcher"
        );
    }
    Ok(())
}

// This fixture uses the installed Flatpak in a separate mount namespace.
// Only the harness may provision its three initial entries, never a user's
// real Gear Lever library.
#[cfg(feature = "gear-tests")]
#[test]
#[ignore = "Run inside tests/gear.py with the isolated Flatpak fixtures"]
fn gear_lever_round_trips() -> Result<()> {
    ensure!(
        env::var("VERITY_GEAR_SANDBOX").as_deref() == Ok("1")
            && fs::read_to_string("/.verity-gear-fixture")? == "network isolated\n"
            && env::var("HOME").as_deref() == Ok("/home/test"),
        "Only run in the private Gear Lever fixture"
    );
    let paths = Paths::current()?;
    let mut remaining = 3;
    for (app, tag, old, edition) in [
        (
            App::LinkWatch,
            "release-1.1.2",
            "linkwatch-new",
            "x86_64-system-qt",
        ),
        (App::DiskLens, "release-1.1.1", "disklens", "x86_64"),
        (App::Vocum, "beta-1.3.0-16", "vocum-preview", "x86_64"),
    ] {
        let (local, _) = Local::read(paths.clone());
        let mut test = Test {
            app,
            local,
            host: Platform {
                arch: "x86_64".into(),
                glibc: 44,
                v3: true,
                audio: true,
                nvidia: true,
                disk_sandbox: true,
                system_qt: true,
                extract: true,
                ..Default::default()
            },
            index: linux::known_index(&Default::default()),
            github: Github {
                client: staged_release(Path::new("/peers"), app, tag)?,
                cache: Cache::default(),
            },
        };
        let mut pref = test.local.policy(app).clone();
        pref.linked = true;
        pref.include_prereleases = app == App::Vocum;
        test.local.save_policy(pref)?;
        let plan = test.plan(edition)?;
        assert_eq!(plan.instance.method, Method::GearLever);
        if env::var("VERITY_GEAR_UNINSTALL").as_deref() == Ok("1") {
            use verity_core::install::uninstall;
            let inventory = linux::discover(&paths, &test.local.settings, &test.index, false);
            let item = inventory
                .iter()
                .find(|i| i.app == app)
                .context("Missing Gear Lever entry")?;
            assert!(item.gear.is_some() && !paths.managed(app).exists());
            let reviewed = uninstall::review(&test.local, &test.host, &inventory, item)?;
            let view = reviewed.view(1);
            assert!(view["gear"] == true && view["profile"].as_array().unwrap().is_empty());
            assert!(
                uninstall::uninstall(&test.local, &test.host, &test.index, false, &reviewed, true)
                    .is_err()
            );
            let duplicate = item.path.with_file_name("duplicate.appimage");
            fs::copy(&item.path, &duplicate)?;
            assert!(
                uninstall::uninstall(
                    &test.local,
                    &test.host,
                    &test.index,
                    false,
                    &reviewed,
                    false
                )
                .is_err()
            );
            assert!(item.path.is_file() && item.gear.as_ref().unwrap().launcher.is_file());
            fs::remove_file(duplicate)?;
            let removed = uninstall::uninstall(
                &test.local,
                &test.host,
                &test.index,
                false,
                &reviewed,
                false,
            )?;
            assert_eq!(removed.outcome, "Uninstalled");
            let after = linux::discover(&paths, &test.local.settings, &test.index, false);
            assert!(!after.iter().any(|i| i.app == app && i.installed()));
            let list = uninstall::backups(&paths)?;
            let backup = list["entries"]
                .as_array()
                .unwrap()
                .iter()
                .find(|b| b["app"] == app.name())
                .unwrap();
            assert!(backup["gear"] == true && backup["complete"] == true);
            let file = Path::new(backup["backup"].as_str().unwrap())
                .join(format!("{}.AppImage", app.name()));
            assert_eq!(
                linux::fingerprint(&mut fs::File::open(&file)?)?,
                item.image.as_ref().unwrap().target.sha256
            );
            assert_eq!(file.metadata()?.mode() & 0o777, 0o600);
            assert!(
                uninstall::review_restore(
                    &test.local,
                    &test.host,
                    &test.index,
                    &after,
                    backup["id"].as_str().unwrap()
                )
                .is_err()
            );
            println!(
                "PASS {} · direct Gear Lever uninstall, duplicate refusal and verified private backup",
                app.name()
            );
            continue;
        }
        let launcher = plan
            .instance
            .launchers
            .first()
            .context("Missing Gear Lever entry")?
            .clone();
        let original = fs::read(&launcher)?;
        let dest = &plan.destination;
        let previous = linux::fingerprint(&mut fs::File::open(dest)?)?;
        let actual = || linux::fingerprint(&mut fs::File::open(dest)?);
        let backup = paths
            .state
            .join("gear-lever")
            .join(format!("{}-{previous}.AppImage", app.slug()));
        if app == App::LinkWatch {
            // A second launcher and a matching name must block this plan.
            let clash = launcher.with_file_name("duplicate.desktop");
            fs::copy(&launcher, &clash)?;
            assert_eq!(test.apply(&plan, false), "Failed");
            fs::remove_file(&clash)?;
            let locked = fs::File::open(dest)?;
            locked.try_lock_shared()?;
            assert_eq!(test.apply(&plan, false), "Failed");
            locked.unlock()?;
            test.github.client.corrupt = true;
            assert_eq!(test.apply(&plan, false), "Failed");
            test.github.client.corrupt = false;
            assert_eq!(test.apply(&plan, true), "Cancelled");
            assert_eq!(actual()?, previous);
            assert_eq!(fs::read(&launcher)?, original);
            assert!(!backup.exists());
        }
        assert_eq!(test.apply(&plan, false), "Updated");
        assert_eq!(actual()?, plan.image.target.sha256);
        assert_eq!(linux::fingerprint(&mut fs::File::open(&backup)?)?, previous);
        assert_eq!(backup.metadata()?.mode() & 0o777, 0o600);
        assert!(launcher.is_file());
        assert!(!paths.launcher(app).exists());
        assert!(!paths.managed(app).exists());
        test.github.client = LocalRelease::read(Path::new("/fixtures"), old)?;
        let rollback = test.choose()?;
        assert!(rollback.downgrade());
        assert_eq!(test.apply(&rollback, false), "Downgraded");
        assert_eq!(actual()?, previous);
        assert!(launcher.is_file());
        test.resume(dest)?;
        assert_eq!(
            fs::read_dir(paths.home.join("AppImages"))?
                .flatten()
                .filter(|f| f.path().is_file())
                .count(),
            remaining
        );
        remaining -= 1;
        println!(
            "PASS {} Gear Lever previous image, launcher, backup and hold",
            app.name()
        );
        test.github.client = staged_release(Path::new("/peers"), app, tag)?;
        let migration = test.migrate(dest)?;
        assert_eq!(migration.source().method, Method::GearLever);
        assert_eq!(test.apply(&migration, false), "Installed");
        assert_eq!(actual()?, previous);
        assert!(paths.managed(app).is_file());
        let removal = test.removal(dest)?;
        if app == App::LinkWatch {
            let duplicate = dest.with_file_name("duplicate.appimage");
            fs::copy(dest, &duplicate)?;
            assert!(test.remove(&removal).is_err());
            assert!(dest.is_file() && launcher.is_file());
            fs::remove_file(duplicate)?;
        }
        test.remove(&removal)?;
        assert!(!dest.exists() && !launcher.exists() && paths.managed(app).is_file());
        assert_eq!(
            linux::fingerprint(&mut fs::File::open(removal.backup())?)?,
            previous
        );
        println!(
            "PASS {} Gear Lever migration and separately approved removal",
            app.name()
        );
    }
    Ok(())
}

impl Test {
    fn migrate(&mut self, path: &Path) -> Result<Plan> {
        self.github
            .refresh(self.app, self.local.settings.apps[&self.app].previews, true)?;
        let inventory =
            linux::discover(&self.local.paths, &self.local.settings, &self.index, false);
        let source = inventory
            .iter()
            .find(|i| i.path == path)
            .context("Missing migration source")?;
        migration::plan(
            &self.local,
            &self.host,
            &inventory,
            source,
            self.github.cache.records.get(&self.app),
        )
    }
    fn removal(&self, path: &Path) -> Result<migration::Removal> {
        let inventory =
            linux::discover(&self.local.paths, &self.local.settings, &self.index, false);
        let source = inventory
            .iter()
            .find(|i| i.path == path)
            .context("Missing source")?;
        migration::review_removal(&self.local, &self.host, &inventory, source)
    }
    fn remove(&self, r: &migration::Removal) -> Result<()> {
        let entry = migration::remove(&self.local, &self.host, &self.index, false, r)?;
        assert_eq!(entry.outcome, "Removed");
        assert!(entry.observed.is_some());
        Ok(())
    }
}

#[test]
#[ignore = "Requires publisher-signed AppImage fixtures specified by VERITY_TEST_ARTIFACTS"]
fn migrate_and_retire() -> Result<()> {
    let root =
        PathBuf::from(env::var_os("VERITY_TEST_ARTIFACTS").context("set VERITY_TEST_ARTIFACTS")?);
    let home = tempfile::tempdir()?;
    let paths = private_paths(home.path());
    let (local, _) = Local::read(paths.clone());
    let app = App::LinkWatch;
    let mut test = Test {
        app,
        local,
        host: Platform {
            arch: "x86_64".into(),
            glibc: 44,
            extract: true,
            ..Default::default()
        },
        index: linux::known_index(&Default::default()),
        github: Github {
            client: staged_release(&root, app, "release-1.1.2")?,
            cache: Cache::default(),
        },
    };
    let source = paths.home.join("Applications/LinkWatch.AppImage");
    let original = root.join("linkwatch-old/LinkWatch-1.1.0-x86_64.AppImage");
    fs::create_dir_all(source.parent().unwrap())?;
    fs::copy(&original, &source)?;
    fs::set_permissions(&source, fs::Permissions::from_mode(0o700))?;
    let profile = paths.config.join("iruixos-linkwatch/settings.json");
    fs::create_dir_all(profile.parent().unwrap())?;
    fs::write(&profile, b"private test profile")?;
    let dest = paths.managed(app);
    assert!(test.removal(&source).is_err());
    let private = source.with_file_name("LinkWatch.AppImage.home");
    fs::create_dir(&private)?;
    assert!(test.migrate(&source).is_err());
    fs::remove_dir(&private)?;
    let plan = test.migrate(&source)?;
    assert_eq!(plan.migration().unwrap().method, Method::Standalone);
    assert_eq!(plan.image.target.edition, "x86_64");
    assert!(plan.new_install() && !plan.selected());
    assert!(migration::profile(&paths, plan.source())?.contains(&profile));
    let locked = fs::File::open(&source)?;
    locked.try_lock_shared()?;
    assert_eq!(test.apply(&plan, false), "Failed");
    locked.unlock()?;
    let mut hold = test.local.policy(app).clone();
    hold.set_hold(&source, true);
    test.local.save_policy(hold)?;
    assert!(test.migrate(&source).is_err());
    assert_eq!(test.apply(&plan, false), "Failed");
    test.resume(&source)?;
    test.github.client.corrupt = true;
    assert_eq!(test.apply(&plan, false), "Failed");
    test.github.client.corrupt = false;
    assert_eq!(test.apply(&plan, true), "Cancelled");
    assert!(!dest.exists() && !paths.launcher(app).exists());
    fs::set_permissions(&source, fs::Permissions::from_mode(0o755))?;
    assert_eq!(test.apply(&plan, false), "Failed");
    let plan = test.migrate(&source)?;
    assert_eq!(test.apply(&plan, false), "Installed");
    assert_eq!(fs::read(&source)?, fs::read(&original)?);
    assert_eq!(fs::read(&profile)?, b"private test profile");
    assert!(test.migrate(&source).is_err());
    let r = test.removal(&source)?;
    let retained = fs::File::open(&dest)?;
    retained.try_lock_shared()?;
    assert!(test.remove(&r).is_err());
    retained.unlock()?;
    let login = paths.config.join("autostart/legacy.desktop");
    fs::create_dir_all(login.parent().unwrap())?;
    fs::write(
        &login,
        format!(
            "[Desktop Entry]\nName=LinkWatch\nExec=\"{}\" --login\n",
            source.display()
        ),
    )?;
    assert!(test.remove(&r).is_err());
    assert!(test.removal(&source).is_err());
    fs::remove_file(&login)?;
    let launcher = paths.launcher(app);
    let bytes = fs::read(&launcher)?;
    fs::write(&launcher, b"unrelated")?;
    assert!(test.remove(&r).is_err());
    fs::write(&launcher, bytes)?;
    fs::create_dir_all(r.backup().parent().unwrap())?;
    fs::write(r.backup(), b"reserved")?;
    assert!(test.remove(&r).is_err());
    assert_eq!(fs::read(r.backup())?, b"reserved");
    fs::remove_file(r.backup())?;
    fs::remove_dir(r.backup().parent().unwrap())?;
    assert!(source.exists());
    let removal = test.removal(&source)?;
    test.remove(&removal)?;
    assert!(test.remove(&removal).is_err());
    assert!(!source.exists() && dest.is_file());
    assert_eq!(fs::read(&profile)?, b"private test profile");
    assert_eq!(fs::read(removal.backup())?, fs::read(&original)?);
    assert_eq!(removal.backup().metadata()?.mode() & 0o777, 0o600);
    println!(
        "PASS verified migration, profile reuse, separate retirement, collisions, lock and launcher changes"
    );
    Ok(())
}

#[test]
#[ignore = "Needs the publisher-signed LinkWatch, Vocum and DiskLens upload folders"]
fn authenticated_uninstall_and_restore() -> Result<()> {
    use verity_core::{coordination::Policy, install::uninstall, state};
    let root =
        PathBuf::from(env::var_os("VERITY_TEST_ARTIFACTS").context("set VERITY_TEST_ARTIFACTS")?);
    for (app, tag, settings) in [
        (
            App::LinkWatch,
            "release-1.1.2",
            "iruixos-linkwatch/settings.json",
        ),
        (App::DiskLens, "release-1.1.1", "iruixos-disklens.conf"),
        (App::Vocum, "beta-1.3.0-16", "Vocum/VocumBeta.conf"),
        (App::Vocum, "release-1.3.0", "Vocum/Vocum.conf"),
    ] {
        let stable = root.join("stable");
        let fixtures = if app == App::Vocum && tag == "release-1.3.0" {
            &stable
        } else {
            &root
        };
        let home = tempfile::tempdir()?;
        let paths = private_paths(home.path());
        let mut test = Test {
            app,
            local: Local::read(paths.clone()).0,
            host: Platform {
                arch: "x86_64".into(),
                glibc: 44,
                v3: true,
                audio: true,
                nvidia: true,
                disk_sandbox: true,
                system_qt: true,
                extract: true,
                ..Default::default()
            },
            index: linux::known_index(&Default::default()),
            github: Github {
                client: staged_release(fixtures, app, tag)?,
                cache: Cache::default(),
            },
        };
        let mut p = test.local.policy(app).clone();
        p.linked = true;
        p.automatic = true;
        p.include_prereleases = app.parse_tag(tag)?.preview();
        test.local.save_policy(p)?;
        let plan = test.plan("x86_64")?;
        assert_eq!(test.apply(&plan, false), "Installed");
        let path = &plan.destination;
        let expected = plan.image.target.sha256.clone();
        let launch = fs::read(paths.launcher(app))?;
        let profile = paths.config.join(settings);
        state::create_file(&profile, b"test profile", 0o600)?;
        let other_profile = (app == App::Vocum).then(|| {
            paths.config.join(if plan.image.build.preview() {
                "Vocum/Vocum.conf"
            } else {
                "Vocum/VocumBeta.conf"
            })
        });
        if let Some(other) = &other_profile {
            state::create_file(other, b"other channel", 0o600)?;
        }
        let original_policy = Policy::read(&paths, app)?;
        for archive in [false, true] {
            let all = linux::discover(&paths, &test.local.settings, &test.index, false);
            let item = all.iter().find(|i| &i.path == path).unwrap();
            let reviewed = uninstall::review(&test.local, &test.host, &all, item)?;
            let view = reviewed.view(1);
            assert_eq!(view["profile"].as_array().unwrap().len(), 1, "{view}");
            let removed = uninstall::uninstall(
                &test.local,
                &test.host,
                &test.index,
                false,
                &reviewed,
                archive,
            )?;
            assert_eq!(removed.outcome, "Uninstalled");
            assert!(!path.exists() && !paths.icon(app).exists() && !paths.launcher(app).exists());
            assert_eq!(profile.exists(), !archive);
            if let Some(other) = &other_profile {
                assert_eq!(fs::read(other)?, b"other channel");
            }
            test.local = Local::read(paths.clone()).0;
            test.index = linux::known_index(&test.local.receipts);
            let all = linux::discover(&paths, &test.local.settings, &test.index, false);
            assert!(!all.iter().any(|i| i.app == app && i.installed()));
            let list = uninstall::backups(&paths)?;
            let entries = list["entries"].as_array().unwrap();
            assert_eq!(entries.len(), 1);
            let id = entries[0]["id"].as_str().unwrap();
            let restore =
                uninstall::review_restore(&test.local, &test.host, &test.index, &all, id)?;
            let result = uninstall::restore(&test.local, &test.host, &test.index, false, &restore)?;
            assert_eq!(result.outcome, "Restored");
            assert_eq!(linux::fingerprint(&mut fs::File::open(path)?)?, expected);
            assert_eq!(fs::read(paths.launcher(app))?, launch);
            assert_eq!(fs::read(paths.icon(app))?, app.icon());
            assert_eq!(fs::read(&profile)?, b"test profile");
            if let Some(other) = &other_profile {
                assert_eq!(fs::read(other)?, b"other channel");
            }
            assert_eq!(Policy::read(&paths, app)?, original_policy);
            assert!(
                uninstall::backups(&paths)?["entries"]
                    .as_array()
                    .unwrap()
                    .is_empty()
            );
            println!(
                "PASS {} {tag} · managed install → uninstall → offline restart → restore · archive_profile={archive}",
                app.name()
            );
        }
    }
    Ok(())
}
