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
            if app == App::Verity && previews {
                continue;
            }
            let response = g.refresh(app, previews, false);
            if app == App::Verity
                && let Err(err) = &response
            {
                let msg = err.to_string();
                assert!(msg.contains("404") || msg.contains("No published"));
                println!("Verity {msg}");
                continue;
            }
            let s = response.unwrap();
            println!(
                "{} {} {} {:?}",
                app.name(),
                if previews { "opt-in" } else { "stable" },
                s.release.tag_name,
                s.blocked
            );
            if app != App::Verity {
                let m = s.manifest(app, previews, now()).unwrap();
                for t in m.targets {
                    s.release.image_asset(app, &t).unwrap();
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
