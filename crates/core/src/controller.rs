//! Single serial owner of discovery, polling, approvals and history.
//! The desktop sends intentions and receives presentation snapshots.
use crate::{
    VERSION,
    catalog::{APPS, App},
    coordination::{self, Links, Observations, Policy},
    github::{Github, Https, Transport},
    install::{self, Transaction, migration, uninstall},
    linux::{self, Instance, Method, Platform},
    now,
    plan::{self, Comparison, Plan, Planner, Row},
    state::{self, HistoryEntry, Local, Paths, Theme},
    trust::{self, Index},
};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError},
    },
    time::Duration,
};

#[derive(Deserialize, Debug)]
#[serde(tag = "cmd", rename_all = "camelCase")]
pub enum Action {
    Check,
    Rescan,
    Sync,
    Review {
        id: String,
    },
    Migrate {
        id: String,
    },
    ReviewRemoval {
        id: String,
    },
    RemovePrevious {
        token: u64,
    },
    ReviewUninstall {
        id: String,
    },
    Uninstall {
        token: u64,
        #[serde(default)]
        archive_profile: bool,
    },
    Backups,
    OpenBackup {
        id: String,
    },
    ReviewRestore {
        id: String,
    },
    Restore {
        token: u64,
    },
    Pick {
        id: String,
        prior: String,
        digest: String,
    },
    Switch {
        token: u64,
        digest: String,
    },
    Confirm {
        token: u64,
        edition: String,
        #[serde(default)]
        proceed: bool,
        #[serde(default)]
        restart: bool,
    },
    Dismiss {
        token: u64,
    },
    Activity,
    Launch {
        id: String,
        #[serde(default)]
        show: bool,
        #[serde(default)]
        retry: bool,
    },
    OpenGearLever,
    Reveal {
        id: String,
    },
    Release {
        app: App,
    },
    Website,
    Setting {
        key: String,
        value: Value,
        app: Option<App>,
    },
    ClearCache,
    OpenCache,
    ClearHistory,
    AcknowledgeFailure {
        id: u64,
    },
    Resume,
    Cancel,
    Quit,
}
pub type Emit<'a> = &'a dyn Fn(Value);
struct Review {
    token: u64,
    plans: Vec<Plan>,
    batch: bool,
    choices: ApprovedPolicies,
}
/// A separate, immutable copy of the policies that were visible when the
/// user approved a review. A successful item can cause the live policies to
/// reload. It cannot give approval to changed choices for the next item.
type ApprovedPolicies = BTreeMap<App, Policy>;
fn require_approval(local: &Local, approved: &ApprovedPolicies, app: App) -> Result<()> {
    let expected = approved.get(&app).context("Missing review")?;
    ensure!(
        !local.links.errors.contains(&app)
            && local.policy(app) == expected
            && Policy::read(&local.paths, app)? == *expected,
        "Update choices changed. Start a new review."
    );
    Ok(())
}

// A token for migration cleanup never authorises an uninstall or restore.
enum FileReview {
    Previous(Box<migration::Removal>),
    Uninstall(Box<uninstall::Review>),
    Restore(Box<uninstall::Restore>),
}
enum Approval {
    Previous,
    Uninstall { archive_profile: bool },
    Restore,
}
impl FileReview {
    fn accepts(&self, action: &Approval) -> bool {
        matches!(
            (self, action),
            (Self::Previous(_), Approval::Previous)
                | (Self::Uninstall(_), Approval::Uninstall { .. })
                | (Self::Restore(_), Approval::Restore)
        )
    }
    fn history(&self) -> HistoryEntry {
        match self {
            Self::Previous(r) => r.history(),
            Self::Uninstall(r) => r.history(),
            Self::Restore(r) => r.history(),
        }
    }
}

struct Controller<T> {
    local: Local,
    github: Github<T>,
    host: Platform,
    index: Index,
    catalog: crate::versions::Catalog,
    instances: Vec<Instance>,
    activity: linux::Activity,
    review: Option<Review>,
    restart: Option<install::restart::Restart>,
    removal: Option<(u64, FileReview)>,
    serial: u64,
    next: u64,
    failures: u32,
    due: BTreeMap<App, u64>,
}
fn retry_delay(failures: u32, at: u64) -> u64 {
    (60u64 << failures.min(4)) + (at.wrapping_mul(2654435761) % 23)
}
fn schedule(interval: u32, at: u64) -> u64 {
    if interval == 0 {
        u64::MAX
    } else {
        at.saturating_add(u64::from(interval) * 60)
    }
}
fn choice(p: &Plan, paths: &Paths) -> Value {
    let new = p.new_install();
    json!({"app":p.app(),"slug":p.app().slug(),"prior":p.source().local_version(),
        "migration":p.migration().map(|i|json!({"original":i.path,"method":i.method.label(),"profile":migration::profile(paths,i).ok()})),"next":p.image.build.label(),
        "selected":p.selected(),"downgrade":p.downgrade(),"historical":p.image.historical,"cooperates":p.image.cooperates(),
        "channel":if p.snapshot.release.prerelease{"Pre-release"}else{"Stable"},"name":p.asset.name,
        "edition":p.image.target.edition,"size":p.asset.size,"digest":p.image.target.sha256,
        "destination":p.destination,"new":new,"repo":p.app().repo(),"tag":p.snapshot.release.tag_name,
        "notes":p.snapshot.release.body,"method":if new{"Standalone AppImage"}else{p.instance.method.label()},
        "requirements":linux::requirements(p.app(),&p.image.build.version,&p.image.target.edition),"extract":p.extract,
        "launcher":new.then(||paths.launcher(p.app())).or_else(||p.instance.gear.as_ref().map(|e|e.launcher.clone())),
        "gear":p.instance.method==Method::GearLever,
        "icon":new.then(||paths.icon(p.app()))})
}
fn show_error(emit: Emit<'_>, error: impl std::fmt::Display) {
    emit(json!({"kind":"message","error":true,"text":error.to_string()}));
}

impl<T: Transport> Controller<T> {
    fn new(paths: Paths, client: T) -> Self {
        let (mut local, cache) = Local::read(paths);
        let mut index = linux::known_index(&local.receipts);
        let mut catalog = crate::versions::Catalog::load(&local.receipts);
        for (app, r) in &cache.records {
            if let Some(p) = r.snapshot.as_ref().and_then(|s| s.proof.as_ref()) {
                let _ = trust::add_proof(&mut index, p, *app);
                catalog.add(*app, p);
            }
        }
        match install::restart::recover(&local.paths, &index) {
            Ok(Some(message)) => {
                local.warning.push_str(&message);
                if let Ok(history) = state::load(&local.paths.history(), 2 * 1024 * 1024) {
                    local.history = history;
                }
            }
            Ok(None) => {}
            Err(e) => {
                local.warning.push_str(&format!(
                    "Verity restart needs review. Keep the previous image. {e} "
                ));
            }
        }
        match install::recover(&local.paths, &index) {
            Ok(Some(app)) => {
                local.warning.push_str(&format!(
                    "Recovered an interrupted {} transaction. Check again. ",
                    app.name()
                ));
                local.history.record(HistoryEntry {
                    at: now(),
                    app,
                    instance: "Interrupted transaction".into(),
                    method: "AppImage".into(),
                    before: "See previous entry".into(),
                    target: "Unknown".into(),
                    observed: None,
                    integrity: "Rechecked local files".into(),
                    outcome: "Recovered".into(),
                    needs_review: false,
                    message: "Checked interrupted work and cleaned up Verity’s staging files. Review any external replacement with its manager.".into(),
                });
                let _ = state::store(&local.paths.history(), &local.history);
            }
            Err(_) => {
                local.warning.push_str("Recovery needed. Keep the backup and pending record. Close the application and restart Verity. ");
                local.writable = false;
            }
            Ok(None) => {}
        }
        local.apply_channels();
        if local.writable {
            let _ = coordination::prepare(&local.paths);
        }
        let due: BTreeMap<_, _> = APPS
            .into_iter()
            .map(|a| {
                let p = local.policy(a);
                let enabled = if p.linked {
                    p.automatic
                } else {
                    local.settings.interval > 0
                };
                (
                    a,
                    if enabled && !local.links.errors.contains(&a) {
                        now() + 2
                    } else {
                        u64::MAX
                    },
                )
            })
            .collect();
        let next = *due.values().min().unwrap();
        let instances = linux::discover(&local.paths, &local.settings, &index, true);
        let mut controller = Self {
            due,
            local,
            github: Github { client, cache },
            host: Platform::current(),
            index,
            catalog,
            instances,
            activity: linux::Activity::default(),
            review: None,
            restart: None,
            removal: None,
            serial: 0,
            next,
            failures: 0,
        };
        controller.observe(true);
        controller.reschedule();
        controller
    }
    fn reschedule(&mut self) {
        self.next = self
            .due
            .iter()
            .map(|(a, due)| (*due).max(self.local.resume_time(*a, now())))
            .min()
            .unwrap_or(u64::MAX)
            .max(self.github.cache.retry_at);
    }
    fn reload(&mut self) {
        let links = Links::read(&self.local.paths);
        for a in APPS {
            let policy = &links.policies[&a];
            let old = self.local.policy(a);
            if links.errors.contains(&a) {
                self.due.insert(a, u64::MAX);
            } else {
                // A hold, a repeated save or an unrelated peer write must not
                // postpone an already due check, or restart a startup-only timer.
                let refresh = self.local.links.errors.contains(&a)
                    || old.pause_until != policy.pause_until
                    || old.linked != policy.linked
                    || old.include_prereleases != policy.include_prereleases
                    || old.automatic != policy.automatic;
                let period = policy.period(self.local.settings.interval);
                if refresh || old.period(self.local.settings.interval) != period {
                    let enabled = if policy.linked {
                        policy.automatic
                    } else {
                        period > 0
                    };
                    let due = if refresh && enabled {
                        now().max(self.github.cache.last_attempt.saturating_add(15))
                    } else {
                        schedule(period, now())
                    };
                    self.due.insert(a, due);
                }
            }
        }
        self.local.links = links;
        self.local.apply_channels();
        self.reschedule();
    }
    fn observe(&mut self, external: bool) {
        self.activity.refresh(&self.instances);
        if !self.local.writable {
            return;
        }
        match Observations::record(&mut self.local, &self.instances) {
            Ok(changes) if external && !changes.is_empty() => {
                for (i, before) in changes {
                    self.local.history.record(HistoryEntry {
                        at: now(),
                        app: i.app,
                        instance: i.path.display().to_string(),
                        method: i.method.label().into(),
                        before: before.label(),
                        target: i.local_version(),
                        observed: Some(i.local_version()),
                        integrity: "Recognised signed image".into(),
                        outcome: "Detected".into(),
                        needs_review: false,
                        message: if self.local.policy(i.app).held(&i.path) {
                            "Version changed outside Verity. Routine upgrades are on hold."
                        } else {
                            "Version changed outside Verity."
                        }
                        .into(),
                    });
                }
                let _ = state::store(&self.local.paths.history(), &self.local.history);
            }
            Err(_) => {
                self.local.writable = false;
                self.local.warning.push_str("Version tracking unavailable. Check storage and shared settings, then restart Verity. ");
            }
            _ => {}
        }
    }
    fn scan(&mut self) {
        self.reload();
        self.instances =
            linux::discover(&self.local.paths, &self.local.settings, &self.index, true);
        self.observe(true);
    }
    fn tracks(&self, i: &Instance) -> bool {
        self.local.settings.apps[&i.app]
            .track_only
            .as_ref()
            .is_none_or(|id| {
                if i.app == App::Verity {
                    i.current_verity(&self.local.paths)
                } else {
                    *id == i.id()
                }
            })
    }

    fn copy_groups(&self) -> Vec<Value> {
        let menu = self.local.paths.data.join("applications");
        APPS.into_iter()
            .filter_map(|app| {
                let entries: Vec<_> = self.instances.iter()
                    .filter(|i| i.app == app && i.installed()).collect();
                let selected = self.local.settings.apps[&app].track_only.is_some();
                if entries.len() < 2 && !selected {
                    return None;
                }
                let missing = selected && !entries.iter().any(|i| self.tracks(i));
                // A launcher is a hint to the user, never permission to
                // execute an image or a reason to choose one automatically.
                let shortcuts: Vec<_> = entries.iter().enumerate()
                    .filter(|(_, i)| i.launchers.iter().any(|p| p.parent()==Some(&menu)))
                    .map(|(index, _)|index+1).collect();
                let menu_copy = match shortcuts.as_slice() {
                    [index] if entries.len()>1=>Some(*index),
                    _=>None,
                };
                let identical = entries.len()>1 && entries.first().and_then(|v|v.image.as_ref())
                    .is_some_and(|first| entries.iter().all(|i| i.image.as_ref()
                        .is_some_and(|img|img.target.sha256==first.target.sha256)));
                let copies: Vec<_> = entries.iter().enumerate().map(|(index,i)| {
                    let running = i.current_verity(&self.local.paths) || self.activity.is_running(i);
                    json!({
                        "id":i.id(), "copy":index+1, "location":i.path, "local":i.local_version(),
                        "method":i.method.label(), "gear":i.method==Method::GearLever,
                        "launchers":i.launchers, "login":i.launchers.contains(&self.local.paths.autostart()), "edition":i.architecture, "confidence":i.confidence,
                        "running":running, "selected":selected && self.tracks(i),
                        "selectable":app!=App::Verity || running,
                        "reveal":!self.host.sandboxed && i.method!=Method::Flatpak && i.path.is_absolute(),
                    })
                }).collect();
                Some(json!({
                    "app":app, "slug":app.slug(), "selected":selected, "missing":missing,
                    "menuCopy":menu_copy, "identical":identical, "copies":copies,
                }))
            }).collect()
    }

    fn rows(&self) -> Vec<Row> {
        let s = &self.local.settings;
        // Never silently transfer a choice to a different installation.
        // If the selected copy is gone, keep alternatives visible for review.
        let mut rows: Vec<Row> = self.instances.iter().filter(|i|
            self.tracks(i) || !self.instances.iter().any(|other| other.app==i.app && self.tracks(other))
        ).map(|i| {
            let planner = Planner {
                paths: &self.local.paths, platform: &self.host,
                interval: self.local.interval(i.app), at: now(),
            };
            let mut r = planner.row(i, &s.apps[&i.app], self.github.cache.records.get(&i.app));
            if !self.tracks(i) {
                r.plans.clear();
                r.comparison = Comparison::Unknown;
                r.reason = "The tracked copy is missing. Choose a location in Compare copies or resume tracking all copies.".into();
                return r;
            }
            if self.local.links.errors.contains(&i.app) {
                r.plans.clear();
                r.comparison=Comparison::Unknown;
                r.reason="Could not read shared update choices. Check the file’s owner, permissions and format.".into();
                return r;
            }
            let p=&self.local.paths;
            let dest=if i.installed() {i.path.clone()} else {p.managed(i.app)};
            if self.local.policy(i.app).held(&dest) && (i.supports_update() || !i.installed()) {
                r.plans.clear();
                r.comparison=Comparison::Held;
                r.reason="Routine upgrades and notifications are paused for this copy. Resume updates to follow its channel again.".into();
                return r;
            }
            if self.local.resume_time(i.app, now())!=0 && i.installed() {
                r.comparison=Comparison::Paused;
                r.plans.clear();
                r.reason="Scheduled checks, reminders and routine updates are paused. Check now refreshes releases once. Resume from Settings.".into();
                return r;
            }
            if i.app != App::Verity && !r.plans.is_empty() && self.activity.active(i,&self.instances).is_some() {
                r.plans.clear();
                r.reason=format!("Close {} before updating. Verity will enable review when it exits.",i.app.name());
                return r;
            }
            if !self.local.writable && !r.plans.is_empty() {
                r.plans.clear();
                r.reason="State storage needs attention. Installation disabled.".into();
            }
            if !i.installed() && !r.plans.is_empty()
                && [p.launcher(i.app),p.icon(i.app),p.managed(i.app)].iter().any(|path|path.symlink_metadata().is_ok()) {
                r.plans.clear();
                r.reason="A destination, launcher or icon already exists. Review the local files.".into();
            }
            if i.app == App::Verity {
                if let Some(plan) = r.plans.first()
                    && let Err(e) = install::restart::check_record(p, plan)
                {
                    r.reason = e.to_string();
                    r.plans.clear();
                }
                return r;
            }
            let mut blocked=None;
            r.plans.retain(|plan|match linux::check_updater(&plan.destination,&plan.image) {
                Ok(())=>true,
                Err(e)=>{blocked=Some(e.to_string()); false}
            });
            if r.plans.is_empty() && let Some(reason)=blocked {r.reason=reason;}
            r
        }).collect();
        rows.sort_by_key(|r| {
            if r.pending() {
                0
            } else if !r.fresh && r.local.app != App::Verity {
                1
            } else {
                2
            }
        });
        rows
    }
    fn model(&self, checking: bool) -> Value {
        let rows = self.rows();
        let mut list = vec![];
        let records = &self.github.cache.records;
        for r in &rows {
            let i = &r.local;
            let app = i.app;
            let pref = &self.local.settings.apps[&app];
            let record = records.get(&app).filter(|r| r.previews == pref.previews);
            let snapshot = record.and_then(|r| r.snapshot.as_ref());
            let release = snapshot.map(|s| &s.release);
            let signed = snapshot.and_then(|s| s.manifest(app, pref.previews, now()).ok());
            let verified = signed.is_some();
            let assets = signed
                .as_ref()
                .map(|m| {
                    m.targets
                        .iter()
                        .map(|t| format!("{} · {:.1} MiB", t.name, t.size as f64 / 1048576.0))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let copies = self.instances.iter().filter(|v| v.app == app).count();
            let status = if !self.tracks(i) {
                "Not tracked"
            } else if self.local.links.errors.contains(&app) {
                "Sync unavailable"
            } else if r.comparison == Comparison::Paused {
                "Checks paused"
            } else if r.comparison == Comparison::Held {
                "Version held"
            } else if record.is_some_and(|v| v.unpublished()) {
                "No release yet"
            } else if record.is_none() {
                "Not checked"
            } else {
                r.status()
            };
            let error = record
                .filter(|v| !v.unpublished())
                .and_then(|v| v.error.as_deref());
            let copy = self
                .instances
                .iter()
                .filter(|item| item.app == app)
                .position(|item| item.path == i.path)
                .unwrap_or(0)
                + 1;
            let place = if copies > 1 {
                format!("Copy {copy} · {}", i.path.display())
            } else {
                i.method.label().to_string()
            };
            let versions = self
                .versions(i)
                .iter()
                .map(|c| {
                    json!({"label":c.image.build.label(),"digest":c.image.target.sha256,
                    "historical":c.image.historical,"preview":c.image.build.preview(),
                    "downgrade":i.build.as_ref().is_some_and(|b|c.image.build.compare(b).is_lt())})
                })
                .collect::<Vec<_>>();
            let mut item = json!({
                "paused":self.local.resume_time(app,now())>0,"held":r.comparison==Comparison::Held,"canHold":i.supports_update() || r.comparison==Comparison::Held,
                "linked":self.local.policy(app).linked,"watch":i.supports_update(),
                "id":i.id(),"app":app,"slug":app.slug(),"local":i.local_version(),"installed":i.installed(),
                "latest":r.latest.as_ref().map(|b|b.label()),"method":i.method.label(),"location":i.path,"place":place,
                "gear":i.method==Method::GearLever, "unlinked":i.method==Method::GearRecord,
                "reveal":!self.host.sandboxed && i.path.is_absolute() && i.method !=Method::Flatpak, "confidence":i.confidence,"architecture":i.architecture,"manual":i.manual,"copies":copies,"copy":copy,
                "pending":r.pending(),"canInstall":!i.installed() && !r.plans.is_empty(),"canUpdate":r.eligible_update(),
                "canLaunch":i.launchable() && !self.host.sandboxed,"status":status,"fresh":r.fresh,"current":r.comparison==Comparison::Current,
                "reason":r.reason,"error":error,"channel":if pref.previews{"Pre-release"}else{"Stable"},
                "source":app.repo(),"tag":release.map(|v|&v.tag_name),"published":release.map(|v|&v.published_at),
                "notes":release.map(|v|&v.body),"checked":record.map(|v|v.checked),"signed":verified,"assets":assets,
                "verification":snapshot.and_then(|s|s.blocked.as_deref()),"key":r.notification_key
            });
            if i.installed() {
                item["canUninstall"] =
                    json!(uninstall::supported(i) && !self.host.sandboxed && self.local.writable);
                item["uninstallHelp"] = json!(if self.host.sandboxed {
                    "Use your host software manager to remove this installation."
                } else if !self.local.writable {
                    "Check storage before changing this installation."
                } else {
                    uninstall::guidance(i)
                });
            }
            item["selfMonitor"] = json!(i.current_verity(&self.local.paths));
            // A held version, an offline check and an app not yet installed
            // are routine states. Only flag an actionable comparison problem.
            item["reviewVersion"] = json!(
                r.fresh
                    && self.tracks(i)
                    && i.installed()
                    && r.comparison == Comparison::Unknown
                    && !self.local.links.errors.contains(&app)
            );
            if migration::external(i) {
                let managed = self
                    .instances
                    .iter()
                    .find(|other| other.app == app && other.method == Method::Managed);
                let profile = migration::profile(&self.local.paths, i);
                let constraint = if self.host.sandboxed {
                    Some("Open Verity on the host desktop to change installations.".to_string())
                } else {
                    migration::policy(&self.local, i)
                        .and_then(|_| match managed.and_then(|v| v.image.as_ref()) {
                            Some(image) => migration::compatible(i, image),
                            None => Ok(()),
                        })
                        .err()
                        .map(|err| err.to_string())
                };
                let can_remove = managed.is_some()
                    && (i.method == Method::Standalone || i.gear.is_some())
                    && i.image.is_some();
                let keep = if i.gear.is_some() {
                    "Verity can verify updates and hand them to Gear Lever for this entry."
                } else if i.supports_update() {
                    "Verity can update this AppImage in its existing location."
                } else {
                    i.method.guidance()
                };
                item["options"] = json!({
                    "profile":profile.as_ref().ok(), "profileError":profile.as_ref().err().map(|e|e.to_string()),
                    "keep":keep, "canRemove":can_remove,
                    "managed":managed.map(|v|v.local_version()),"target":self.local.paths.managed(app),
                    "ready":profile.is_ok() && constraint.is_none(), "constraint":constraint
                });
            }
            item["running"] = json!(self.activity.is_running(i));
            item["show"] = json!(self.activity.active(i, &self.instances).is_some());
            item["versions"] = Value::Array(versions);
            if let Some(image) = &i.image {
                item["prior"] = json!(image.target.sha256);
                item["historical"] = json!(image.historical);
                item["cooperates"] = json!(image.cooperates());
            }
            list.push(item);
        }
        let last = records.values().map(|r| r.checked).max().unwrap_or(0);
        let failed = APPS
            .iter()
            .filter(|app| {
                records.get(app).is_some_and(|v| !v.unpublished())
                    && rows.iter().any(|r| r.local.app == **app && !r.fresh)
            })
            .count();
        let pending = rows.iter().filter(|r| r.pending()).count();
        let eligible = rows.iter().filter(|r| r.eligible_update()).count();
        let stale = rows.iter().any(|r| !r.fresh && r.latest.is_some());
        let limited = self.github.cache.retry_at > now();
        let global = self.local.policy(App::Verity).pause_all;
        let paused = coordination::resume_time(global, now()) > 0;
        let status = if checking {
            "Checking GitHub…"
        } else if paused {
            "All checks paused"
        } else if limited {
            "GitHub rate limited"
        } else if last == 0 && failed > 0 && !records.is_empty() {
            "Check failed"
        } else if last == 0 {
            "Not checked yet"
        } else if stale {
            "Cached results"
        } else if failed > 0 {
            "Partial results"
        } else {
            "GitHub connected"
        };
        let attached = self.local.paths.attached();
        // Keep detached-image and recovery warnings separate from the
        // dismissible login notice.
        let mut warning = self.local.warning.clone();
        if !attached {
            warning.push_str("The AppImage used to start Verity was moved, removed or replaced. Quit Verity and reopen the copy you want to use.");
        }
        let startup = self.local.settings.startup && attached;
        let login = self.local.paths.login_status(startup);
        let portable = self.local.paths.portable.is_some() && attached && !self.host.sandboxed;
        let login_review = login.review.filter(|_| portable && self.local.writable);
        json!({"kind":"state","version":VERSION,"platform":self.host.description(),"rows":list,
            "processes":self.activity.pids(),"copyGroups":self.copy_groups(), "unqueried":records.is_empty(),
            "installed":rows.iter().filter(|r|r.local.installed() && (r.local.method !=Method::SelfMonitor || attached)).count(),"pending":pending,"eligible":eligible,
            "current":rows.iter().filter(|r|r.comparison==Comparison::Current).count(),"checking":checking,
            "failed":failed,"stale":stale,"status":status,"last":last,"rateLimited":limited,
            "retry":self.github.cache.retry_at,"history":self.local.history.entries,"settings":self.local.settings,
            "historySequence":self.local.history.newest(),
            "unreadFailures":self.local.history.entries.iter().filter(|e|e.needs_review).count(),
            "warning":warning,"writable":self.local.writable,"cache":self.local.paths.cache,
            "loginNotice":login.notice,"loginFile":startup.then(|| self.local.paths.autostart()),
            "loginReview":login_review,"appImage":portable,
            "menuInstalled":self.local.paths.menu_installed(),"menuPath":self.local.paths.menu_path(),
            "menuIcon":self.local.paths.menu_icon(),"executable":self.local.paths.executable,
            "pauseAll":global,"paused":paused,"syncDir":coordination::directory(&self.local.paths),
            "links":self.local.links.policies,"syncErrors":self.local.links.errors,
            "apps":APPS,"config":self.local.paths.settings()})
    }
    fn save_cache(&self, emit: Emit<'_>) {
        if self.local.writable
            && state::store(&self.local.paths.cache_file(), &self.github.cache).is_err()
        {
            show_error(emit, "Release cache could not be saved.");
        }
    }
    fn save_history(&self, emit: Emit<'_>) {
        if self.local.writable
            && state::store(&self.local.paths.history(), &self.local.history).is_err()
        {
            show_error(
                emit,
                "History could not be saved. Check free space and permissions.",
            );
        }
    }
    fn notify(&mut self, emit: Emit<'_>) {
        if !self.local.settings.notifications {
            return;
        }
        let mut messages = vec![];
        for r in self.rows().into_iter().filter(|r| r.pending()) {
            let app = r.local.app;
            if self
                .local
                .history
                .first_notification(app, r.notification_key)
            {
                messages.push(format!("{} {}", app.name(), r.latest.unwrap().label()));
            }
        }
        if !messages.is_empty() {
            self.save_history(emit);
            emit(json!({"kind":"notification","text":messages.join(" · ")}));
        }
    }
    // Only wake for an actual state transition. Expired timestamps must
    // never keep repainting the UI or resending old notifications.
    fn next_change(&self, at: u64) -> u64 {
        let c = &self.github.cache;
        let mut next = u64::MAX;
        let mut consider = |date: u64| {
            if date > at {
                next = next.min(date);
            }
        };
        consider(c.retry_at);
        for policy in self.local.links.policies.values() {
            if policy.pause_until > 1 {
                consider(policy.pause_until);
            }
            if policy.pause_all > 1 {
                consider(policy.pause_all);
            }
        }
        for (a, p) in &self.local.settings.apps {
            consider(p.snooze_until);
            if let Some(r) = c
                .records
                .get(a)
                .filter(|r| r.fresh(p.previews, at, self.local.interval(*a)))
            {
                consider(r.expires_at(self.local.interval(*a)));
                if let Some(proof) = r.snapshot.as_ref().and_then(|s| s.proof.as_ref())
                    && let Ok(m) = proof.authenticate(*a)
                {
                    consider(m.expires);
                }
            }
        }
        next
    }
    fn check(&mut self, emit: Emit<'_>, stop: &AtomicBool, manual: bool) -> Result<()> {
        ensure!(
            self.review.is_none(),
            "Finish reviewing this release before checking again."
        );
        self.reload();
        let at = now();
        if self.github.cache.retry_at > at {
            if !manual {
                self.next = self.github.cache.retry_at;
            }
            if manual {
                bail!("GitHub rate limited. Check again after the reset shown in Verity.");
            }
            return Ok(());
        }
        if self.github.cache.last_attempt <= at && at - self.github.cache.last_attempt < 15 {
            if !manual {
                self.next = self.github.cache.last_attempt.saturating_add(15);
            }
            if manual {
                bail!("A check ran recently. Please wait a few seconds.");
            }
            return Ok(());
        }
        emit(self.model(true));
        let mut retry = Vec::new();
        for app in APPS {
            if self.local.links.errors.contains(&app)
                || !manual && (self.due[&app] > at || self.local.resume_time(app, at) > 0)
            {
                continue;
            }
            self.due.insert(app, schedule(self.local.interval(app), at));
            if stop.load(Ordering::Acquire) {
                break;
            }
            match self
                .github
                .refresh(app, self.local.settings.apps[&app].previews, false)
            {
                Ok(s) => {
                    if let Some(proof) = s.proof {
                        let _ = trust::add_proof(&mut self.index, &proof, app);
                        self.catalog.add(app, &proof);
                        // Persist verified newer fingerprints independently of cache eviction.
                        if !trust::bundled().values().any(|i| {
                            i.app == app
                                && s.release
                                    .assets
                                    .iter()
                                    .any(|a| a.hash().ok().flatten() == Some(&i.target.sha256))
                        }) && self.local.remember(app, proof).is_err()
                        {
                            show_error(emit, "Could not save verified build identity.");
                        }
                    }
                    if app == App::Verity
                        && self.local.paths.portable.is_some()
                        && app
                            .parse_tag(&s.release.tag_name)
                            .is_ok_and(|b| b.version.to_string() != VERSION)
                        && !self
                            .index
                            .values()
                            .any(|i| i.app == app && i.build.version.to_string() == VERSION)
                        && let Ok(proof) = self.github.running_proof()
                    {
                        let _ = trust::add_proof(&mut self.index, &proof, app);
                        let _ = self.local.remember(app, proof);
                    }
                }
                Err(e) => {
                    let msg = e.to_string();
                    if self.local.interval(app) > 0
                        && !manual
                        && (msg.contains("Offline")
                            || msg.contains("timed out")
                            || msg.contains("HTTP 5"))
                    {
                        retry.push(app);
                    }
                }
            }
        }
        self.scan();
        self.save_cache(emit);
        if !retry.is_empty() && self.failures < 3 {
            for app in retry {
                self.due
                    .insert(app, now() + retry_delay(self.failures, now()));
            }
            self.failures += 1;
        } else {
            self.failures = 0;
        }
        self.reschedule();
        self.notify(emit);
        emit(self.model(false));
        Ok(())
    }

    fn versions(&self, i: &Instance) -> Vec<&crate::versions::Candidate> {
        if self.activity.active(i, &self.instances).is_some()
            || !self.tracks(i)
            || self.local.links.errors.contains(&i.app)
            || !self.local.writable
        {
            return vec![];
        }
        self.catalog.for_copy(
            i,
            &self.host,
            self.local.settings.apps[&i.app].previews,
            now(),
        )
    }

    fn pick(&mut self, id: &str, prior: &str, digest: &str, emit: Emit<'_>) -> Result<()> {
        ensure!(
            self.review.is_none() && self.removal.is_none(),
            "Finish the current review first."
        );
        self.scan();
        let instance = self
            .instances
            .iter()
            .find(|i| {
                i.id() == id
                    && i.image
                        .as_ref()
                        .is_some_and(|img| img.target.sha256 == prior)
            })
            .context("This installation changed. Open its details again.")?
            .clone();
        let c = self
            .versions(&instance)
            .into_iter()
            .find(|c| c.image.target.sha256 == digest)
            .context("Choose a compatible, authenticated release from this copy’s version list.")?
            .clone();
        let app = instance.app;
        let previews = self.local.settings.apps[&app].previews;
        emit(self.model(true));
        let result = self.github.by_tag(app, &c.tag, previews);
        self.save_cache(emit);
        emit(self.model(false));
        let planner = Planner {
            paths: &self.local.paths,
            platform: &self.host,
            at: now(),
            interval: self.local.interval(app),
        };
        let plan = planner.specific(&instance, &result?, previews, &c.image)?;
        linux::check_plan(&plan)?;
        self.present(vec![plan], false, vec![], emit)
    }

    fn migrate(&mut self, id: &str, remove: bool, emit: Emit<'_>) -> Result<()> {
        ensure!(
            self.review.is_none() && self.removal.is_none(),
            "Finish the current review first."
        );
        self.scan();
        emit(self.model(false));
        let i = self
            .instances
            .iter()
            .find(|i| i.id() == id && migration::external(i))
            .context("The original installation changed. Rescan and compare copies.")?;
        ensure!(
            self.activity.active(i, &self.instances).is_none(),
            "Close {} before changing its installation.",
            i.app.name()
        );
        if !remove {
            let plan = migration::plan(
                &self.local,
                &self.host,
                &self.instances,
                i,
                self.github.cache.records.get(&i.app),
            )?;
            return self.present(vec![plan], false, vec![], emit);
        }
        let review = migration::review_removal(&self.local, &self.host, &self.instances, i)?;
        self.serial += 1;
        let new = review.destination();
        emit(
            json!({"kind":"removal","token":self.serial,"app":i.app,"source":i.path,"method":i.method.label(),
            "prior":i.local_version(),"destination":new.path,"kept":new.local_version(),"backup":review.backup(),
            "gear":i.gear.is_some(),"launcher":i.gear.as_ref().map(|g| &g.launcher),"icon":review.icon()}),
        );
        self.removal = Some((self.serial, FileReview::Previous(Box::new(review))));
        Ok(())
    }
    fn review_files(&mut self, id: &str, restore: bool, emit: Emit<'_>) -> Result<()> {
        ensure!(
            self.review.is_none() && self.removal.is_none(),
            "Finish the current review first."
        );
        self.scan();
        emit(self.model(false));
        self.serial += 1;
        let (review, view) = if restore {
            let r = uninstall::review_restore(
                &self.local,
                &self.host,
                &self.index,
                &self.instances,
                id,
            )?;
            let view = r.view(self.serial);
            (FileReview::Restore(Box::new(r)), view)
        } else {
            let i = self
                .instances
                .iter()
                .find(|i| i.id() == id)
                .context("Application no longer installed. Rescan first.")?;
            ensure!(
                self.activity.active(i, &self.instances).is_none(),
                "Close {} and its tray process before uninstalling.",
                i.app.name()
            );
            let r = uninstall::review(&self.local, &self.host, &self.instances, i)?;
            let view = r.view(self.serial);
            (FileReview::Uninstall(Box::new(r)), view)
        };
        self.removal = Some((self.serial, review));
        emit(view);
        Ok(())
    }
    fn finish_removal(&mut self, token: u64, approval: Approval, emit: Emit<'_>) {
        if self
            .removal
            .as_ref()
            .is_none_or(|(serial, r)| *serial != token || !r.accepts(&approval))
        {
            emit(
                json!({"kind":"complete","entries":[],"error":"Review expired. Review the file changes again."}),
            );
            return;
        }
        let (_, review) = self.removal.take().unwrap();
        self.reload();
        self.activity.refresh(&self.instances);
        let app = review.history().app;
        let active = self
            .instances
            .iter()
            .any(|i| i.app == app && self.activity.is_running(i));
        let (title, result) = match (&review, approval) {
            (_, _) if active => (
                "Application running",
                Err(anyhow::anyhow!(
                    "Close {} and its tray process, then try again.",
                    app.name()
                )),
            ),
            (FileReview::Previous(r), Approval::Previous) => (
                "Removal results",
                migration::remove(&self.local, &self.host, &self.index, true, r),
            ),
            (FileReview::Uninstall(r), Approval::Uninstall { archive_profile }) => (
                "Uninstall results",
                uninstall::uninstall(
                    &self.local,
                    &self.host,
                    &self.index,
                    true,
                    r,
                    archive_profile,
                ),
            ),
            (FileReview::Restore(r), Approval::Restore) => (
                "Restore results",
                uninstall::restore(&self.local, &self.host, &self.index, true, r),
            ),
            _ => unreachable!("matched the operation before consuming its token"),
        };
        let entry = result.unwrap_or_else(|error| {
            let mut failed = review.history();
            failed.outcome = "Failed".into();
            failed.message = format!("{error:#}");
            failed
        });
        self.local.history.record(entry.clone());
        self.save_history(emit);
        self.instances =
            linux::discover(&self.local.paths, &self.local.settings, &self.index, true);
        self.observe(false);
        emit(self.model(false));
        emit(json!({"kind":"complete","entries":[entry],"title":title}));
    }

    fn review(&mut self, id: &str, emit: Emit<'_>) -> Result<()> {
        ensure!(
            self.review.is_none() && self.removal.is_none(),
            "Finish the current review first."
        );
        self.scan();
        emit(self.model(false));
        let rows = self.rows();
        let batch = id == "all";
        let plans = if batch {
            plan::batch(&rows)
        } else {
            let row = rows
                .iter()
                .find(|r| r.local.id() == id)
                .context("Installation changed")?;
            ensure!(!row.plans.is_empty(), "{}", row.reason);
            row.plans.clone()
        };
        ensure!(!plans.is_empty(), "No eligible updates");
        let excluded = rows
            .iter()
            .filter(|r| r.pending() && !r.eligible_update())
            .map(|r| format!("{} · {}", r.local.app.name(), r.local.method.label()))
            .collect::<Vec<_>>();
        self.present(plans, batch, excluded, emit)
    }
    fn present(
        &mut self,
        plans: Vec<Plan>,
        batch: bool,
        excluded: Vec<String>,
        emit: Emit<'_>,
    ) -> Result<()> {
        ensure!(
            !plans.is_empty()
                && (plans.iter().all(|p| !p.selected()) || (!batch && plans.len() == 1)),
            "A version change requires separate approval."
        );
        ensure!(
            !plans[..plans.len() - 1]
                .iter()
                .any(|p| p.app() == App::Verity),
            "Verity can only restart once, at the end of an update."
        );
        self.serial += 1;
        let choices = plans
            .iter()
            .map(|p| choice(p, &self.local.paths))
            .collect::<Vec<_>>();
        self.review = Some(Review {
            token: self.serial,
            choices: plans
                .iter()
                .map(|p| (p.app(), self.local.policy(p.app()).clone()))
                .chain(std::iter::once((
                    App::Verity,
                    self.local.policy(App::Verity).clone(),
                )))
                .collect(),
            plans,
            batch,
        });
        emit(
            json!({"kind":"review","token":self.serial,"batch":batch,"choices":choices,"excluded":excluded}),
        );
        Ok(())
    }
    fn approved(
        &mut self,
        token: u64,
        edition: &str,
        switch: Option<&str>,
        restart: bool,
    ) -> Result<(Vec<Plan>, ApprovedPolicies)> {
        let r = self.review.as_ref().context("Review expired")?;
        ensure!(r.token == token, "Review expired");
        ensure!(
            r.plans.iter().any(|p| p.app() == App::Verity) == restart,
            "Updating Verity requires explicit restart approval."
        );
        for app in r.choices.keys() {
            require_approval(&self.local, &r.choices, *app)?;
        }
        let plans = if let Some(digest) = switch {
            ensure!(
                !r.batch
                    && r.plans.len() == 1
                    && r.plans[0].selected()
                    && r.plans[0].image.target.sha256 == digest,
                "Confirm the exact version you reviewed."
            );
            r.plans.clone()
        } else if r.batch {
            ensure!(
                r.plans.iter().all(|p| !p.new_install() && !p.selected()),
                "Installations require separate approval"
            );
            r.plans.clone()
        } else {
            vec![
                r.plans
                    .iter()
                    .find(|p| !p.selected() && p.image.target.edition == edition)
                    .context("Choose a reviewed edition")?
                    .clone(),
            ]
        };
        let choices = self.review.take().context("Review expired")?.choices;
        Ok((plans, choices))
    }
    fn finish_review(
        &mut self,
        token: u64,
        edition: &str,
        switch: Option<&str>,
        options: (bool, bool),
        cancel: &AtomicBool,
        emit: Emit<'_>,
    ) {
        let (proceed, restart) = options;
        match self.approved(token, edition, switch, restart) {
            Ok((plans, approved)) => self.transact(plans, &approved, proceed, cancel, emit),
            Err(e) => {
                if self.review.as_ref().is_some_and(|r| r.token == token) {
                    self.review = None;
                }
                emit(json!({"kind":"complete","entries":[],"error":e.to_string()}));
            }
        }
    }
    fn transact(
        &mut self,
        plans: Vec<Plan>,
        approved: &ApprovedPolicies,
        proceed: bool,
        cancel: &AtomicBool,
        emit: Emit<'_>,
    ) {
        let total = plans.len();
        let mut summary = Vec::new();
        let mut migrated = None;
        let mut skip = false;
        for (n, p) in plans.iter().enumerate() {
            let mut entry = if skip || cancel.load(Ordering::Acquire) {
                install::history(p)
            } else if let Err(e) = require_approval(&self.local, approved, p.app())
                .and_then(|()| require_approval(&self.local, approved, App::Verity))
            {
                let mut changed = install::history(p);
                changed.outcome = "Failed".into();
                changed.message = e.to_string();
                changed
            } else {
                let mut tx = Transaction {
                    github: &mut self.github,
                    local: &mut self.local,
                    index: &mut self.index,
                    platform: &self.host,
                    cancel,
                    system: true,
                    emit: &|step| {
                        emit(
                            json!({"kind":"progress","app":step.app,"phase":step.phase,"bytes":step.bytes,"total":step.total,
                        "cancellable":step.cancellable,"index":n+1,"count":total}),
                        );
                    },
                };
                if p.app() == App::Verity && n + 1 == total {
                    match tx.prepare_restart(p) {
                        Ok(handoff) => {
                            self.save_cache(emit);
                            self.restart = Some(handoff);
                            return;
                        }
                        Err(e) => {
                            let mut failed = install::history(p);
                            failed.outcome = if e.to_string() == "Cancelled" {
                                "Cancelled"
                            } else {
                                "Failed"
                            }
                            .into();
                            failed.message = e.to_string().chars().take(600).collect();
                            failed
                        }
                    }
                } else {
                    tx.execute(p)
                }
            };
            if skip {
                entry.outcome = "Skipped".into();
                entry.message = "Skipped after an earlier failure.".into();
            }
            if entry.outcome == "Failed" && !proceed {
                skip = true;
            }
            if entry.outcome == "Installed" {
                migrated = p.migration().map(Instance::id);
            }
            summary.push(entry.clone());
            self.local.history.record(entry);
            self.save_history(emit);
            self.save_cache(emit);
        }
        self.reload();
        self.instances =
            linux::discover(&self.local.paths, &self.local.settings, &self.index, true);
        self.observe(false);
        if self.github.cache.retry_at > 0 {
            self.next = self.next.max(self.github.cache.retry_at);
        }
        emit(self.model(false));
        emit(json!({"kind":"complete","entries":summary,"migrated":migrated}));
    }
    fn change(&mut self, key: &str, value: Value, app: Option<App>, emit: Emit<'_>) -> Result<()> {
        ensure!(
            self.local.writable,
            "Changes disabled until storage is repaired."
        );
        ensure!(
            self.review.is_none() && self.removal.is_none(),
            "Finish the current review first."
        );
        if matches!(key, "useCurrentAtLogin" | "disableReviewedLogin") {
            ensure!(
                self.local.settings.startup && !self.host.sandboxed,
                "Review startup in your desktop’s settings."
            );
            let review = serde_json::from_value(value)?;
            let message = if key == "disableReviewedLogin" {
                self.local
                    .settings
                    .disable_reviewed_login(&self.local.paths, &review)?;
                "Start at login is off. Verity removed the login shortcut."
            } else {
                self.local.paths.use_current_at_login(&review)?;
                "Start at login now uses this Verity AppImage."
            };
            self.scan();
            emit(self.model(false));
            emit(json!({"kind":"message","text":message,"saved":true}));
            return Ok(());
        }
        if key == "shortcut" {
            ensure!(!self.host.sandboxed, "Use your host application menu.");
            let enabled = serde_json::from_value(value)?;
            self.local.paths.set_menu(enabled)?;
            emit(self.model(false));
            emit(
                json!({"kind":"message","text": if enabled {"Added Verity to your application menu."} else {"Removed the Verity shortcut and icon."}}),
            );
            return Ok(());
        }
        if key == "pause" {
            let until =
                coordination::deadline(value.as_str().context("Choose a pause duration")?, now())?;
            let mut policy = self.local.policy(app.unwrap_or(App::Verity)).clone();
            if app.is_some() {
                policy.pause_until = until;
            } else {
                policy.pause_all = until;
            }
            self.local.save_policy(policy)?;
            for a in APPS {
                if (app.is_none() || app == Some(a)) && self.local.scheduled(a) {
                    self.due.insert(
                        a,
                        now().max(self.github.cache.last_attempt.saturating_add(15)),
                    );
                }
            }
            self.reschedule();
            emit(self.model(false));
            emit(
                json!({"kind":"message","text":if until==0 {"Pause removed. Saved schedules still apply."} else {"Scheduled checks paused. You can still check once."}}),
            );
            return Ok(());
        }
        if let Some(a) = app
            && a != App::Verity
            && (key == "link"
                || key == "sharedSchedule"
                || key == "hold"
                || key == "previews" && self.local.policy(a).linked)
        {
            let mut choice = self.local.policy(a).clone();
            let mut update_schedule = false;
            match key {
                "link" => {
                    choice.linked = serde_json::from_value(value)?;
                    choice.include_prereleases = self.local.settings.apps[&a].previews;
                    choice.automatic = self.local.settings.interval > 0;
                    choice.interval = match self.local.settings.interval {
                        60 | 360 | 720 | 1440 => self.local.settings.interval / 60,
                        _ => 6,
                    };
                    update_schedule = true;
                }
                "previews" => {
                    choice.include_prereleases = serde_json::from_value(value)?;
                    update_schedule = true;
                }
                "sharedSchedule" => {
                    ensure!(choice.linked, "Link this app first");
                    let hours: i32 = serde_json::from_value(value)?;
                    ensure!(
                        matches!(hours, -1 | 0 | 1 | 6 | 12 | 24),
                        "Unsupported shared interval"
                    );
                    choice.automatic = hours >= 0;
                    if hours >= 0 {
                        choice.interval = hours as u32;
                    }
                    update_schedule = true;
                }
                "hold" => {
                    let id = value["id"].as_str().context("Missing installation")?;
                    let enabled = value["enabled"]
                        .as_bool()
                        .context("Missing version choice")?;
                    let i = self
                        .instances
                        .iter()
                        .find(|i| i.app == a && i.id() == id)
                        .context("Copy changed")?;
                    let path = if i.installed() {
                        i.path.clone()
                    } else {
                        self.local.paths.managed(a)
                    };
                    ensure!(
                        i.supports_update() || !enabled && choice.held(&path),
                        "Manage this copy in its original installer"
                    );
                    choice.set_hold(&path, enabled);
                }
                _ => unreachable!(),
            }
            self.local.save_policy(choice)?;
            if update_schedule {
                let p = self.local.policy(a);
                let enabled = if p.linked {
                    p.automatic
                } else {
                    self.local.settings.interval > 0
                };
                let due = if enabled {
                    now().max(self.github.cache.last_attempt.saturating_add(15))
                } else {
                    u64::MAX
                };
                self.due.insert(a, due);
                self.reschedule();
            }
            if key == "link" && !self.local.policy(a).linked {
                self.local.settings.persist(&self.local.paths)?;
            }
            emit(self.model(false));
            emit(json!({"kind":"message","text":"Update choices saved.","saved":true}));
            return Ok(());
        }
        let old = &self.local.settings;
        let mut new = old.clone();
        let mut scan = false;
        let mut refresh = false;
        match key {
            "interval" => {
                let interval: u32 = serde_json::from_value(value)?;
                ensure!(
                    interval == 0 || (15..=1440).contains(&interval),
                    "Choose 15 minutes to 24 hours"
                );
                new.interval = interval;
            }
            "startup" => {
                ensure!(
                    !self.host.sandboxed,
                    "Manage login startup from your host desktop."
                );
                new.startup = serde_json::from_value(value)?;
            }
            "close_to_tray" => new.close_to_tray = serde_json::from_value(value)?,
            "notifications" => new.notifications = serde_json::from_value(value)?,
            "time_format" => new.time_format = serde_json::from_value(value)?,
            "theme" => new.theme = serde_json::from_value::<Theme>(value)?,
            "spectrum_accent" => new.spectrum_accent = serde_json::from_value(value)?,
            "manager_scale" => new.manager_scale = serde_json::from_value(value)?,
            "tray_scale" => new.tray_scale = serde_json::from_value(value)?,
            _ => {
                let a = app.context("Select an application")?;
                let pref = new.apps.get_mut(&a).context("Unknown app")?;
                match key {
                    "previews" => {
                        pref.previews = serde_json::from_value(value)?;
                        pref.ignored = None;
                        refresh = true;
                    }
                    "snooze" => {
                        pref.snooze_until = if value.as_bool() == Some(true) {
                            now() + 86400
                        } else {
                            0
                        }
                    }
                    "ignore" => {
                        pref.ignored = if value.as_bool() == Some(true) {
                            Some(
                                self.rows()
                                    .iter()
                                    .find(|r| r.local.app == a && r.pending())
                                    .context("No newer eligible release")?
                                    .notification_key
                                    .clone(),
                            )
                        } else {
                            None
                        }
                    }
                    "trackOnly" => {
                        ensure!(
                            self.review.is_none() && self.removal.is_none(),
                            "Finish the current review first."
                        );
                        pref.track_only = if value.is_null() {
                            None
                        } else {
                            let id: String = serde_json::from_value(value)?;
                            let fresh = linux::discover(&self.local.paths, old, &self.index, true);
                            ensure!(
                                fresh.iter().any(|i| i.app == a
                                    && i.installed()
                                    && i.id() == id
                                    && self.instances.contains(i)
                                    && (a != App::Verity || i.current_verity(&self.local.paths))),
                                "The selected copy changed. Rescan and compare again."
                            );
                            Some(id)
                        };
                        scan = true;
                    }
                    "manual" => {
                        ensure!(a != App::Verity, "Verity tracks its own running version");
                        let path: PathBuf = serde_json::from_value(value)?;
                        pref.manual = if path.as_os_str().is_empty() {
                            None
                        } else {
                            ensure!(path.is_absolute(), "Select an absolute path");
                            let found = linux::inspect_image(
                                &self.local.paths,
                                a,
                                &path,
                                false,
                                &self.index,
                            )?;
                            ensure!(
                                found.image.is_some()
                                    || a == App::DiskLens
                                        && found.method == Method::Manual
                                        && found.build.is_some(),
                                "No audited build matches that file. It will not be executed."
                            );
                            Some(path)
                        };
                        scan = true;
                    }
                    _ => bail!("Unknown setting"),
                }
            }
        }
        new.save(&self.local.paths, old)?;
        if old.interval != new.interval {
            for a in APPS {
                if !self.local.policy(a).linked {
                    self.due.insert(a, schedule(new.interval, now()));
                }
            }
            self.reschedule();
        }
        self.local.settings = new;
        if scan {
            self.scan();
        }
        let text = if refresh && let Some(a) = app {
            if self.local.scheduled(a) {
                self.due.insert(
                    a,
                    now().max(self.github.cache.last_attempt.saturating_add(15)),
                );
                self.reschedule();
                "Channel saved. A fresh check is queued."
            } else {
                "Channel saved. Use Check now to refresh releases."
            }
        } else {
            "Settings saved."
        };
        emit(self.model(false));
        emit(json!({"kind":"message","text":text,"saved":true}));
        Ok(())
    }
    fn act(
        &mut self,
        action: Action,
        emit: Emit<'_>,
        cancel: &AtomicBool,
        stop: &AtomicBool,
    ) -> Result<()> {
        match action {
            Action::Check => self.check(emit, stop, true)?,
            Action::Resume => {
                if self.review.is_none() && self.removal.is_none() && now() >= self.next {
                    self.check(emit, stop, false)?;
                }
            }
            Action::Sync | Action::Rescan => {
                self.scan();
                emit(self.model(false));
            }
            Action::Review { id } => self.review(&id, emit)?,
            Action::Migrate { id } => self.migrate(&id, false, emit)?,
            Action::ReviewRemoval { id } => self.migrate(&id, true, emit)?,
            Action::RemovePrevious { token } => {
                self.finish_removal(token, Approval::Previous, emit)
            }
            Action::ReviewUninstall { id } => self.review_files(&id, false, emit)?,
            Action::Uninstall {
                token,
                archive_profile,
            } => self.finish_removal(token, Approval::Uninstall { archive_profile }, emit),
            Action::Backups => emit(uninstall::backups(&self.local.paths)?),
            Action::OpenBackup { id } => {
                ensure!(!self.host.sandboxed, "Use your host file manager.");
                uninstall::open_backup(&self.local.paths, &id)?;
            }
            Action::ReviewRestore { id } => self.review_files(&id, true, emit)?,
            Action::Restore { token } => self.finish_removal(token, Approval::Restore, emit),
            Action::Pick { id, prior, digest } => self.pick(&id, &prior, &digest, emit)?,
            Action::Switch { token, digest } => {
                self.finish_review(token, "", Some(&digest), (false, false), cancel, emit)
            }
            Action::Dismiss { token } => {
                if self.removal.as_ref().is_some_and(|(n, _)| *n == token) {
                    self.removal = None;
                }
                if self.review.as_ref().is_some_and(|r| r.token == token) {
                    self.review = None;
                }
            }
            Action::Confirm {
                token,
                edition,
                proceed,
                restart,
            } => self.finish_review(token, &edition, None, (proceed, restart), cancel, emit),
            Action::Activity => {
                if self.activity.refresh(&self.instances) {
                    emit(self.model(false));
                }
            }
            Action::Launch { id, show, retry } => {
                ensure!(
                    !self.host.sandboxed,
                    "Launch the app from your host desktop."
                );
                let i = self
                    .instances
                    .iter()
                    .find(|i| i.id() == id)
                    .context("Application no longer installed")?;
                ensure!(
                    i.launchable(),
                    "No verified launch target for this installation."
                );
                let changed = self.activity.refresh(&self.instances);
                if let Some(active) = self.activity.active(i, &self.instances) {
                    if changed {
                        emit(self.model(false));
                    }
                    emit(self.activity.activation(active, &self.local.paths, retry)?);
                } else if show || retry {
                    emit(self.model(false));
                    bail!(
                        "{} has closed. Choose Launch to start it again.",
                        i.app.name()
                    );
                } else {
                    self.activity.launch(i, self.host.extract)?;
                    emit(self.model(false));
                }
            }
            Action::OpenGearLever => {
                ensure!(
                    !self.host.sandboxed,
                    "Open Gear Lever from the host desktop."
                );
                linux::gear::open()?;
            }
            Action::Reveal { id } => {
                ensure!(!self.host.sandboxed, "Use your host file manager.");
                let instance = self
                    .instances
                    .iter()
                    .find(|i| i.id() == id && i.installed())
                    .context("Installation no longer present")?;
                linux::reveal(instance)?;
            }
            Action::Website => linux::open_website()?,
            Action::Release { app } => {
                let tag = self
                    .github
                    .cache
                    .records
                    .get(&app)
                    .and_then(|r| r.snapshot.as_ref())
                    .map(|s| s.release.tag_name.as_str());
                linux::open_release(app, tag)?;
            }
            Action::Setting { key, value, app } => self.change(&key, value, app, emit)?,
            Action::ClearCache => {
                ensure!(self.local.writable, "Cache is read-only");
                // Atomically replace only an owned regular cache. Retain the
                // provider’s retry deadline even when the cache is cleared.
                self.github.cache.clear();
                state::store(&self.local.paths.cache_file(), &self.github.cache)?;
                emit(self.model(false));
                emit(
                    json!({"kind":"message","text":"Release cache cleared. Verification records retained."}),
                );
            }
            Action::OpenCache => {
                state::secure_dir(&self.local.paths.cache, true)?;
                linux::open_folder(&self.local.paths.cache)?;
            }
            Action::ClearHistory => {
                ensure!(self.local.writable, "History is read-only");
                self.local.history.clear();
                self.save_history(emit);
                emit(self.model(false));
            }
            Action::AcknowledgeFailure { id } => {
                ensure!(self.local.writable, "History is read-only");
                if self.local.history.acknowledge_failure(id) {
                    self.save_history(emit);
                    emit(self.model(false));
                }
            }
            Action::Cancel | Action::Quit => {}
        }
        Ok(())
    }
}

pub fn run(
    paths: Paths,
    rx: Receiver<Action>,
    emit: Emit<'_>,
    stop: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
) -> Option<install::restart::Restart> {
    let restart = install::restart::arrival(&paths);
    let mut c = Controller::new(paths, Https::default());
    if matches!(restart, Ok(Some(_))) {
        for app in APPS {
            if c.local.scheduled(app) {
                c.due.insert(app, schedule(c.local.interval(app), now()));
            }
        }
        c.reschedule();
    }
    emit(c.model(false));
    match restart {
        Ok(Some(text)) => emit(json!({"kind":"message","text":text})),
        Err(e) => show_error(emit, format!("Restart verification needs attention. {e}")),
        Ok(None) if install::restart::restored(&c.local.paths, &c.local.history) => show_error(
            emit,
            format!(
                "The update could not finish. Verity {VERSION} reopened. See History for details."
            ),
        ),
        Ok(None) => {}
    }
    let mut observed = now();
    loop {
        if stop.load(Ordering::Acquire) || c.restart.is_some() {
            break;
        }
        let at = now();
        if c.next <= at && c.review.is_none() && c.removal.is_none() {
            if let Err(e) = c.check(emit, &stop, false) {
                show_error(emit, e);
                c.next = now().saturating_add(60);
            }
            observed = now();
            continue;
        }
        let mut transition = c.next_change(observed);
        if transition <= at || at < observed {
            emit(c.model(false));
            c.notify(emit);
            transition = c.next_change(at);
        }
        observed = at;
        let due = if c.review.is_some() || c.removal.is_some() {
            transition
        } else {
            transition.min(c.next)
        };
        // The login1 resume signal wakes the worker immediately on supported
        // desktops. Reconsider wall time periodically elsewhere.
        let seconds = due
            .saturating_sub(at)
            .clamp(1, if due == u64::MAX { 3600 } else { 300 });
        match rx.recv_timeout(Duration::from_secs(seconds)) {
            Ok(Action::Quit) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => continue,
            Ok(action) => {
                if let Err(e) = c.act(action, emit, &cancel, &stop) {
                    emit(c.model(false));
                    show_error(emit, e);
                }
            }
        }
    }
    c.restart
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::mocks::Mock;
    #[test]
    fn file_reviews_require_single_use_operation_specific_consent() -> Result<()> {
        let home = tempfile::tempdir()?;
        let p = Paths::sandbox(home.path());
        let (index, path) = uninstall::tests::seed(&p, App::LinkWatch, true)?;
        let mut c = Controller::new(p.clone(), Mock::default());
        c.index = index;
        c.host = Platform::default();
        c.scan();
        let id = c.instances.iter().find(|i| i.path == path).unwrap().id();
        let dispatch = |c: &mut Controller<Mock>, action| {
            c.act(
                action,
                &|_| {},
                &AtomicBool::new(false),
                &AtomicBool::new(false),
            )
        };
        dispatch(&mut c, Action::ReviewUninstall { id: id.clone() })?;
        let token = c.serial;
        for action in [
            Action::RemovePrevious { token },
            Action::Restore { token },
            Action::Uninstall {
                token: token + 1,
                archive_profile: false,
            },
        ] {
            dispatch(&mut c, action)?;
            assert!(path.exists() && c.local.history.entries.is_empty());
        }
        dispatch(&mut c, Action::Dismiss { token })?;
        dispatch(
            &mut c,
            Action::Uninstall {
                token,
                archive_profile: false,
            },
        )?;
        assert!(path.exists() && c.local.history.entries.is_empty());
        dispatch(&mut c, Action::ReviewUninstall { id })?;
        let token = c.serial;
        let request = || serde_json::from_value(json!({"cmd":"uninstall","token":token})).unwrap();
        dispatch(&mut c, request())?;
        dispatch(&mut c, request())?;
        assert!(!path.exists());
        assert_eq!(c.local.history.entries.len(), 1);
        assert_eq!(c.local.history.entries[0].outcome, "Uninstalled");
        dispatch(&mut c, Action::ClearHistory)?;
        let id = uninstall::backups(&p)?["entries"][0]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        dispatch(&mut c, Action::ReviewRestore { id })?;
        let token = c.serial;
        dispatch(
            &mut c,
            Action::Uninstall {
                token,
                archive_profile: false,
            },
        )?;
        assert!(!path.exists() && c.local.history.entries.is_empty());
        dispatch(&mut c, Action::Restore { token })?;
        assert!(path.exists());
        assert_eq!(c.local.history.entries[0].outcome, "Restored");
        Ok(())
    }

    #[test]
    fn a_restart_requires_exact_single_use_consent_even_in_a_batch() {
        let home = tempfile::tempdir().unwrap();
        let mut c = Controller::new(Paths::sandbox(home.path()), Mock::default());
        let p = crate::plan::verified_pair();
        assert!(
            c.present(vec![p.clone(), p.clone()], true, vec![], &|_| {})
                .is_err()
        );
        for batch in [false, true] {
            c.present(vec![p.clone()], batch, vec![], &|_| {}).unwrap();
            let id = c.serial;
            assert!(c.approved(id, "x86_64", None, false).is_err());
            assert!(c.approved(id + 1, "x86_64", None, true).is_err());
            assert!(
                c.approved(id, "x86_64", Some(&p.image.target.sha256), true)
                    .is_err()
            );
            assert_eq!(
                c.approved(id, "x86_64", None, true).unwrap().0,
                vec![p.clone()]
            );
            assert!(c.approved(id, "x86_64", None, true).is_err());
        }
    }
    #[test]
    fn paused_checks_survive_restart_and_resume_independently() {
        let home = tempfile::tempdir().unwrap();
        let paths = Paths::sandbox(home.path());
        let mut c = Controller::new(paths.clone(), Mock::default());
        let flag = AtomicBool::new(false);
        c.change("pause", json!("indefinite"), Some(App::Vocum), &|_| {})
            .unwrap();
        c.change("pause", json!("day"), None, &|_| {}).unwrap();
        let mut c = Controller::new(paths, Mock::default());
        assert!(c.next > now() + 86395);
        c.due.values_mut().for_each(|d| *d = 0);
        c.check(&|_| {}, &flag, false).unwrap();
        assert_eq!(c.github.client.calls.len(), 0);
        c.change("pause", json!("resume"), None, &|_| {}).unwrap();
        c.check(&|_| {}, &flag, false).unwrap();
        assert_eq!(c.github.client.calls.len(), 3);
        assert!(!c.github.cache.records.contains_key(&App::Vocum));
        assert_eq!(c.local.resume_time(App::Vocum, now()), u64::MAX);
        c.github.cache.last_attempt = 0;
        c.check(&|_| {}, &flag, true).unwrap();
        assert_eq!(c.github.client.calls.len(), 7);
        assert_eq!(c.local.resume_time(App::Vocum, now()), u64::MAX);
        c.change("pause", json!("resume"), Some(App::Vocum), &|_| {})
            .unwrap();
        assert_eq!(c.local.resume_time(App::Vocum, now()), 0);
    }
    #[test]
    fn linked_peers_control_only_their_own_schedule() {
        let home = tempfile::tempdir().unwrap();
        let paths = Paths::sandbox(home.path());
        let mut c = Controller::new(paths.clone(), Mock::default());
        c.change("link", json!(true), Some(App::LinkWatch), &|_| {})
            .unwrap();
        let p = Policy::read(&paths, App::LinkWatch).unwrap();
        assert!(p.linked && p.automatic && !p.include_prereleases);
        let mut next = p.clone();
        next.include_prereleases = true;
        next.automatic = false;
        p.lock(&paths).unwrap().save(next).unwrap();
        assert!(
            c.change("previews", json!(false), Some(App::LinkWatch), &|_| {})
                .is_err()
        );
        c.reload();
        assert!(c.local.settings.apps[&App::LinkWatch].previews);
        assert_eq!(c.due[&App::LinkWatch], u64::MAX);
        assert_ne!(c.due[&App::Vocum], u64::MAX);
        assert_eq!(c.local.interval(App::LinkWatch), 0);
        c.change("sharedSchedule", json!(12), Some(App::LinkWatch), &|_| {})
            .unwrap();
        assert_eq!(Policy::read(&paths, App::LinkWatch).unwrap().interval, 12);
        c.change("link", json!(false), Some(App::LinkWatch), &|_| {})
            .unwrap();
        assert_eq!(c.local.interval(App::LinkWatch), 60);
    }
    #[test]
    fn holding_one_copy_keeps_another_copys_schedule() {
        let home = tempfile::tempdir().unwrap();
        let paths = Paths::sandbox(home.path());
        let mut c = Controller::new(paths.clone(), Mock::default());
        let app = App::DiskLens;
        c.change("link", json!(true), Some(app), &|_| {}).unwrap();
        let due = now() + 22;
        c.due.insert(app, due);
        let p = Policy::read(&paths, app).unwrap();
        let mut next = p.clone();
        next.set_hold(&paths.managed(app), true);
        p.lock(&paths).unwrap().save(next).unwrap();
        c.reload();
        assert!(c.local.policy(app).held(&paths.managed(app)));
        assert_eq!(c.due[&app], due);
        c.change("sharedSchedule", json!(0), Some(app), &|_| {})
            .unwrap();
        c.due.insert(app, u64::MAX);
        let p = Policy::read(&paths, app).unwrap();
        let mut next = p.clone();
        next.set_hold(&paths.managed(app), false);
        p.lock(&paths).unwrap().save(next).unwrap();
        c.reload();
        assert_eq!(c.due[&app], u64::MAX);
    }
    #[test]
    fn duplicate_tracking_is_per_application_and_never_promotes_a_missing_copy() {
        for app in APPS {
            let home = tempfile::tempdir().unwrap();
            let paths = Paths::sandbox(home.path());
            let other = paths
                .home
                .join("AppImages")
                .join(format!("{}-other.AppImage", app.name()));
            state::create_file(&other, b"untrusted file", 0o700).unwrap();
            let chosen = if app == App::Verity {
                paths.executable.clone()
            } else {
                paths
                    .home
                    .join("Applications")
                    .join(format!("{}.AppImage", app.name()))
            };
            state::create_file(&chosen, b"file for comparison only", 0o700).unwrap();
            let desktop = paths.data.join("applications").join("fixture.desktop");
            let contents = format!(
                "[Desktop Entry]\nName={}\nExec=\"{}\"\n",
                app.name(),
                other.display()
            );
            state::create_file(&desktop, contents.as_bytes(), 0o600).unwrap();
            let mut c = Controller::new(paths.clone(), Mock::default());
            let copies =
                || linux::discover(&paths, &state::Settings::default(), &Index::new(), false);
            let initial = copies();
            let one = initial.iter().find(|i| i.path == chosen).unwrap();
            let two = initial.iter().find(|i| i.path == other).unwrap();
            assert_eq!(two.launchers, vec![desktop]);
            assert!(!two.launchable());
            let group = |c: &Controller<Mock>| {
                c.copy_groups()
                    .into_iter()
                    .find(|entry| entry["app"] == json!(app))
                    .unwrap()
            };
            let g = group(&c);
            assert_eq!(g["copies"].as_array().unwrap().len(), 2);
            let menu_id = g["menuCopy"].as_u64().unwrap() as usize;
            assert_eq!(g["copies"][menu_id - 1]["id"], two.id());
            assert_ne!(g["identical"], true);
            let change = |c: &mut Controller<Mock>, v| c.change("trackOnly", v, Some(app), &|_| {});
            assert!(change(&mut c, json!("not-an-id")).is_err());
            if app == App::Verity {
                assert!(change(&mut c, json!(two.id())).is_err());
                assert!(!one.supports_update() && !two.supports_update());
            }
            change(&mut c, json!(one.id())).unwrap();
            assert!(group(&c)["selected"].as_bool().unwrap());
            let mut c = Controller::new(paths.clone(), Mock::default());
            assert_eq!(c.rows().iter().filter(|r| r.local.app == app).count(), 1);
            assert!(c.rows().iter().any(|r| r.local.path == chosen));
            assert!(
                c.local
                    .settings
                    .apps
                    .iter()
                    .all(|(a, p)| *a == app || p.track_only.is_none())
            );
            assert!(other.exists() && chosen.exists());
            if app != App::Verity {
                std::fs::remove_file(&chosen).unwrap();
                c.scan();
                assert!(group(&c)["missing"].as_bool().unwrap());
                let alternatives = c.rows();
                let fallback = alternatives
                    .iter()
                    .find(|row| row.local.path == other)
                    .unwrap();
                assert!(fallback.plans.is_empty() && !fallback.pending());
                assert!(!c.tracks(&fallback.local) && c.versions(&fallback.local).is_empty());
                assert!(change(&mut c, json!(one.id())).is_err());
            }
            change(&mut c, Value::Null).unwrap();
            assert!(c.tracks(two));
            assert_eq!(std::fs::read(&other).unwrap(), b"untrusted file");
        }
    }

    #[test]
    fn first_run_and_unpublished_releases_are_not_connection_errors() {
        let home = tempfile::tempdir().unwrap();
        let mut c = Controller::new(Paths::sandbox(home.path()), Mock::default());
        let first = c.model(false);
        assert_eq!(first["failed"], 0);
        assert_eq!(first["unqueried"], true);
        let app = App::Verity;
        c.github.cache.records.insert(
            app,
            crate::github::Record {
                error: Some("No published stable release".into()),
                ..Default::default()
            },
        );
        let known = c.model(false);
        assert_eq!(known["failed"], 0);
        assert_eq!(
            known["rows"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["app"] == json!(app))
                .unwrap()["status"],
            "No release yet"
        );
        c.github.cache.records.get_mut(&app).unwrap().error =
            Some("Repository unavailable (HTTP 404)".into());
        assert_eq!(c.model(false)["failed"], 1);
    }
    #[test]
    fn checks_are_serial_and_throttled() {
        let home = tempfile::tempdir().unwrap();
        let mut c = Controller::new(Paths::sandbox(home.path()), Mock::default());
        let flag = AtomicBool::new(false);
        c.check(&|_| {}, &flag, true).unwrap();
        let n = c.github.client.calls.len();
        assert_eq!(n, 4);
        assert!(c.check(&|_| {}, &flag, true).is_err());
        assert_eq!(n, c.github.client.calls.len());
        assert_eq!(schedule(0, 1000), u64::MAX);
        assert!(c.next >= now() + 55);
    }
    #[test]
    fn expiry_and_snooze_each_transition_once() {
        let tmp = tempfile::tempdir().unwrap();
        let mut c = Controller::new(Paths::sandbox(tmp.path()), Mock::default());
        let t = 1_798_568_000;
        c.github.cache.retry_at = t + 20;
        c.local
            .settings
            .apps
            .get_mut(&App::Vocum)
            .unwrap()
            .snooze_until = t + 30;
        c.github.cache.records.insert(
            App::Vocum,
            crate::github::Record {
                checked: t,
                ..Default::default()
            },
        );
        assert_eq!(c.next_change(t), t + 20);
        assert_eq!(c.next_change(t + 20), t + 30);
        assert_eq!(c.next_change(t + 30), t + 3691);
        assert_eq!(c.next_change(t + 3691), u64::MAX);
        assert_eq!(c.next_change(t + 4000), u64::MAX);
    }
    #[test]
    fn repeated_checks_notify_once_and_never_install() {
        use crate::releases::{Snapshot, fixture::release};
        use std::cell::RefCell;
        let temp = tempfile::tempdir().unwrap();
        let p = Paths::sandbox(temp.path());
        let mut c = Controller::new(p.clone(), Mock::default());
        let a = App::Verity;
        let insert = |c: &mut Controller<Mock>, tag: &str| {
            c.github.cache.records.insert(
                a,
                crate::github::Record {
                    checked: now(),
                    snapshot: Some(Snapshot {
                        release: release(a, tag),
                        proof: None,
                        blocked: None,
                    }),
                    ..Default::default()
                },
            );
        };
        insert(&mut c, "release-1.1.0");
        let sent = RefCell::new(Vec::new());
        let send = |v: Value| {
            if v["kind"] == "notification" {
                sent.borrow_mut().push(v);
            }
        };
        c.notify(&send);
        c.notify(&send);
        assert_eq!(sent.borrow().len(), 1);
        assert_eq!(sent.borrow()[0]["kind"], "notification");
        assert!(c.review("all", &send).is_err());
        let mut c = Controller::new(p, Mock::default());
        insert(&mut c, "release-1.1.0");
        c.notify(&send);
        assert_eq!(sent.borrow().len(), 1);
        c.change("snooze", json!(true), Some(a), &|_| {}).unwrap();
        insert(&mut c, "release-1.2.0");
        c.notify(&send);
        assert_eq!(sent.borrow().len(), 1);
        c.change("snooze", json!(false), Some(a), &|_| {}).unwrap();
        c.change("ignore", json!(true), Some(a), &|_| {}).unwrap();
        c.notify(&send);
        assert_eq!(sent.borrow().len(), 1);
        insert(&mut c, "release-1.2.1");
        c.notify(&send);
        assert_eq!(sent.borrow().len(), 2);
        c.github.cache.records.get_mut(&a).unwrap().error = Some("Offline".into());
        assert_eq!(c.model(false)["pending"], 0);
    }
    #[test]
    fn settings_change_and_wrong_approval() {
        let tmp = tempfile::tempdir().unwrap();
        let p = Paths::sandbox(tmp.path());
        let mut c = Controller::new(p.clone(), Mock::default());
        c.change("interval", json!(0), None, &|_| {}).unwrap();
        assert_eq!(c.next, u64::MAX);
        assert!(c.change("interval", json!(1), None, &|_| {}).is_err());
        assert!(c.approved(999, "x86_64", None, false).is_err());
        c.change("previews", json!(true), Some(App::Vocum), &|_| {})
            .unwrap();
        assert!(state::Settings::read(&p).unwrap().apps[&App::Vocum].previews);
        assert_eq!(c.next, u64::MAX);
        c.check(&|_| {}, &AtomicBool::new(false), false).unwrap();
        assert!(c.github.client.calls.is_empty());
    }
    #[test]
    fn batch_cannot_adopt_a_peers_change_between_items() {
        let tmp = tempfile::tempdir().unwrap();
        let p = Paths::sandbox(tmp.path());
        let mut c = Controller::new(p.clone(), Mock::default());
        let app = App::Vocum;
        c.change("link", json!(true), Some(app), &|_| {}).unwrap();
        let reviewed = c.local.links.policies.clone();
        let original = reviewed[&app].clone();
        let mut updated = original.clone();
        updated.interval = 12;
        original.lock(&p).unwrap().save(updated).unwrap();
        assert!(require_approval(&c.local, &reviewed, app).is_err());
        c.reload();
        assert!(require_approval(&c.local, &reviewed, app).is_err());
        assert!(require_approval(&c.local, &reviewed, App::LinkWatch).is_ok());
        c.change("pause", json!("week"), None, &|_| {}).unwrap();
        assert!(require_approval(&c.local, &reviewed, App::Verity).is_err());
    }
}
