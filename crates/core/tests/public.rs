//! Opt-in, anonymous, read-only GitHub smoke test. No binary is executed.
use verity_core::{
    catalog::{APPS, App},
    github::{Cache, Github, Https},
    now,
};
#[test]
#[ignore = "Requires public GitHub access"]
fn public_feeds() {
    let mut g = Github {
        client: Https::default(),
        cache: Cache::default(),
    };
    for app in APPS {
        for previews in [false, true] {
            let s = g.refresh(app, previews, false).unwrap();
            println!(
                "{} {} {} {:?}",
                app.name(),
                if previews { "opt-in" } else { "stable" },
                s.release.tag_name,
                s.blocked
            );
            let m = s.manifest(app, previews, now()).unwrap();
            for t in &m.targets {
                s.release.image_asset(app, t).unwrap();
                let checks = s.release.checksums(app, &m.version, t).unwrap();
                if app == App::Verity {
                    use verity_core::{github::small_asset, trust};
                    let list = s.release.signed_list(app).unwrap().unwrap();
                    let sig = s.release.companion(app, "SHA256SUMS.sig", 64).unwrap();
                    let signature = small_asset(&mut g.client, app, &s.release, sig, 64).unwrap();
                    assert_eq!(checks.len(), 2);
                    for file in checks {
                        let data =
                            small_asset(&mut g.client, app, &s.release, file, 128 * 1024).unwrap();
                        let text = std::str::from_utf8(&data).unwrap();
                        assert_eq!(trust::checksum(text, &t.name).unwrap(), t.sha256);
                        if file == list {
                            trust::verify_inventory(app, &data, &signature).unwrap();
                            for asset in &s.release.assets {
                                if asset != list && asset != sig {
                                    assert_eq!(
                                        Some(trust::checksum(text, &asset.name).unwrap().as_str()),
                                        asset.hash().unwrap()
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// For an explicit network-enabled QA run. The downloaded bytes never get
/// executed. Even desktop integration is restricted to this fresh tempdir.
#[test]
#[ignore = "Fetches signed public releases into disposable user directories"]
fn public_downloads() -> anyhow::Result<()> {
    use std::sync::atomic::AtomicBool;
    use verity_core::{
        install::Transaction,
        linux::{self, Platform},
        plan::Planner,
        state::{Local, Paths},
    };
    let root = tempfile::tempdir()?;
    let home = root.path();
    let paths = Paths {
        home: home.into(),
        data: home.join("data"),
        state: home.join("state"),
        cache: home.join("cache"),
        config: home.join("config"),
        extract_login: false,
        portable: None,
        portable_digest: Default::default(),
        executable: home.join("verity"),
    };
    let (mut local, cache) = Local::read(paths.clone());
    let mut g = Github {
        client: Https::default(),
        cache,
    };
    let mut index = linux::known_index(&local.receipts);
    let platform = Platform::current();
    let mut tested = 0;
    for app in APPS.into_iter().filter(|a| *a != App::Verity) {
        let snap = g.refresh(app, false, true)?;
        snap.manifest(app, false, now())?;
        let current = linux::discover(&local.paths, &local.settings, &index, false);
        let planner = Planner {
            paths: &paths,
            platform: &platform,
            at: now(),
            interval: 60,
        };
        let row = planner.row(
            current.iter().find(|i| i.app == app).unwrap(),
            &local.settings.apps[&app],
            g.cache.records.get(&app),
        );
        let Some(plan) = row.plans.first() else {
            println!("{} skipped on this host · {}", app.name(), row.reason);
            continue;
        };
        assert!(plan.new_install() && plan.destination.starts_with(home));
        let mut tx = Transaction {
            github: &mut g,
            local: &mut local,
            index: &mut index,
            platform: &platform,
            cancel: &AtomicBool::new(false),
            emit: &|_| {},
            system: false,
        };
        let item = tx.execute(plan);
        println!(
            "{} · {} · {} bytes · {} · {}",
            plan.asset.name, item.outcome, plan.asset.size, item.integrity, item.message
        );
        assert_eq!(item.outcome, "Installed");
        assert_eq!(item.observed.as_deref(), Some(item.target.as_str()));
        assert!(paths.launcher(app).is_file() && paths.icon(app).is_file());
        tested += 1;
    }
    assert!(tested > 0, "No compatible releases on this host");
    Ok(())
}
