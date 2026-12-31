//! Lookup by digest only. The GUI cannot supply release names, URLs, paths,
//! flags for skipping verification or alternate public keys.
use crate::{
    catalog::{APPS, App},
    linux::{Instance, Platform},
    plan::audited_switch,
    state::Receipts,
    trust::{Image, Manifest, Proof},
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug)]
pub struct Candidate {
    pub image: Image,
    pub tag: String,
    pub expires: u64,
}

#[derive(Default)]
pub struct Catalog {
    entries: BTreeMap<(App, String, String), Candidate>,
    conflicting: BTreeSet<(App, String, String)>,
}

impl Catalog {
    pub fn load(receipts: &Receipts) -> Self {
        let mut catalog = Self::default();
        for app in APPS {
            for proof in serde_json::from_str::<Vec<Proof>>(app.manifests())
                .expect("pinned inventory")
                .iter()
                .chain(receipts.get(&app).into_iter().flatten())
            {
                catalog.add(app, proof);
            }
        }
        for m in crate::legacy::records() {
            catalog.insert(&m);
        }
        catalog
    }
    pub fn add(&mut self, app: App, proof: &Proof) {
        if let Ok(m) = proof.authenticate(app) {
            self.insert(&m);
        }
    }
    fn insert(&mut self, m: &Manifest) {
        for t in &m.targets {
            let Ok(image) = m.image(t) else { continue };
            if !audited_switch(&image) {
                continue;
            }
            let key = (image.app, t.edition.clone(), image.build.label());
            if self.conflicting.contains(&key) {
                continue;
            }
            if let Some(previous) = self.entries.get(&key) {
                if previous.image != image {
                    self.entries.remove(&key);
                    self.conflicting.insert(key);
                    continue;
                }
                if previous.expires >= m.expires {
                    continue;
                }
            }
            self.entries.insert(
                key,
                Candidate {
                    image,
                    tag: m.tag.clone(),
                    expires: m.expires,
                },
            );
        }
    }

    pub fn for_copy(
        &self,
        instance: &Instance,
        host: &Platform,
        previews: bool,
        at: u64,
    ) -> Vec<&Candidate> {
        let Some(before) = instance
            .image
            .as_ref()
            .filter(|_| instance.supports_update())
        else {
            return vec![];
        };
        let mut choices: Vec<_> = self
            .entries
            .values()
            .filter(|c| {
                let image = &c.image;
                instance
                    .gear
                    .as_ref()
                    .is_none_or(|entry| entry.compatible(image))
                    && image.app == instance.app
                    && image.target.edition == before.target.edition
                    && c.expires > at
                    && !image.build.compare(&before.build).is_eq()
                    && (previews || !image.build.preview())
                    && host
                        .supports(image.app, &image.target.edition, &image.build.version)
                        .is_ok()
            })
            .collect();
        choices.sort_by(|a, b| b.image.build.compare(&a.image.build));
        choices
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{linux::Method, trust::bundled};
    #[test]
    fn vocum_stable_preserves_edition_and_coordination() {
        let catalog = Catalog::load(&Receipts::new());
        let host = Platform {
            arch: "x86_64".into(),
            glibc: 39,
            audio: true,
            v3: true,
            ..Default::default()
        };
        for edition in ["x86_64", "x86_64-v3", "x86_64-system-libs"] {
            let image = |version: &str| {
                let name = format!("Vocum-{version}-{edition}.AppImage");
                bundled().values().find(|i| i.target.name == name).unwrap()
            };
            let stable = image("1.3.0");
            let beta = image("1.3.0beta16");
            assert!(beta.cooperates() && stable.cooperates());
            let mut replacement = stable.clone();
            replacement.target.sha256 = "ab".repeat(32);
            assert!(!replacement.cooperates() && !audited_switch(&replacement));

            let mut local = Instance::missing(App::Vocum);
            local.method = Method::Standalone;
            local.image = Some(beta.clone());
            let choices = catalog.for_copy(&local, &host, false, 0);
            if edition == "x86_64-system-libs" {
                assert!(!audited_switch(stable));
                assert!(choices.is_empty());
                continue;
            }
            assert!(audited_switch(stable));
            assert_eq!(choices.len(), 1);
            assert_eq!(&choices[0].image, stable);
            let expiry = choices[0].expires;
            assert!(catalog.for_copy(&local, &host, false, expiry).is_empty());
            let old_libc = Platform {
                glibc: 38,
                ..host.clone()
            };
            assert!(catalog.for_copy(&local, &old_libc, false, 0).is_empty());
            let baseline = Platform {
                v3: false,
                ..host.clone()
            };
            assert_eq!(
                catalog.for_copy(&local, &baseline, false, 0).len(),
                usize::from(edition == "x86_64")
            );
            local.image = Some(stable.clone());
            assert!(catalog.for_copy(&local, &host, false, 0).is_empty());
            assert!(
                catalog
                    .for_copy(&local, &host, true, 0)
                    .iter()
                    .any(|c| &c.image == beta)
            );
        }
    }

    #[test]
    fn picker_only_returns_audited_in_channel_same_edition_images() {
        let catalog = Catalog::load(&Receipts::new());
        let host = Platform {
            arch: "x86_64".into(),
            glibc: 44,
            v3: true,
            disk_sandbox: true,
            system_qt: true,
            ..Default::default()
        };
        for (app, installed, expected) in [
            (
                App::LinkWatch,
                "LinkWatch-1.1.1-x86_64-system-qt.AppImage",
                "LinkWatch-1.0.6-x86_64-system-qt.AppImage",
            ),
            (
                App::DiskLens,
                "DiskLens-1.1.0-x86_64-r2.AppImage",
                "DiskLens-1.0.0-x86_64.AppImage",
            ),
        ] {
            let mut local = Instance::missing(app);
            local.method = Method::Standalone;
            let image = bundled()
                .values()
                .find(|i| i.target.name == installed)
                .unwrap();
            local.image = Some(image.clone());
            let stable = catalog.for_copy(&local, &host, false, 0);
            assert!(stable.iter().any(|c| c.image.target.name == expected));
            assert!(stable.iter().all(|c| !c.image.build.preview()));
            let all = catalog.for_copy(&local, &host, true, 0);
            assert!(all.len() > stable.len());
            assert!(
                all.iter()
                    .all(|c| c.image.target.edition == image.target.edition
                        && c.image.target.name != installed)
            );
            assert!(
                all.windows(2).all(|pair| pair[0]
                    .image
                    .build
                    .compare(&pair[1].image.build)
                    .is_gt())
            );
            assert!(catalog.for_copy(&local, &host, true, u64::MAX).is_empty());
            local.method = Method::GearLever;
            assert!(catalog.for_copy(&local, &host, true, 0).is_empty());
            let mut replacement = image.clone();
            replacement.target.sha256 = "ab".repeat(32);
            assert!(!audited_switch(&replacement));
        }
        assert!(
            !catalog
                .entries
                .values()
                .any(|c| c.image.target.name == "LinkWatch-1.1.0-x86_64.AppImage")
        );
    }
}
