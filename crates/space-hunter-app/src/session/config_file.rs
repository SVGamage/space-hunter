//! The user's `space-hunter.toml`, and loading it again.

use std::path::PathBuf;
use std::sync::Arc;

use gpui::Context;
use space_hunter_core::cleanup::Environment;
use space_hunter_core::config::{
    CONFIG_FILE, Config, LOG_FILE, config_dir, create_config, load_config, revert_path,
    snapshot_dir,
};

use super::cleanup::Looking;
use super::jobs::Slot;
use super::{Scanned, Session, SessionEvent, VolumeState};
use crate::strings;

/// What the file held when it was read, and where things are kept.
pub struct ConfigFile {
    pub path: PathBuf,
    pub exists: bool,
    pub config: Config,
    pub log: PathBuf,
    pub reverts: PathBuf,
    pub snapshots: PathBuf,
}

impl ConfigFile {
    /// Protected Paths are only known for a Volume, so it is read for each
    /// of these roots.
    pub fn read(roots: &[String]) -> std::io::Result<Self> {
        let dir = config_dir()?;
        let path = dir.join(CONFIG_FILE);
        Ok(ConfigFile {
            exists: path.exists(),
            config: merge(
                roots
                    .iter()
                    .map(|root| load_config(&dir, &Environment::detect(root))),
            )
            .unwrap_or_else(|| load_config(&dir, &Environment::default())),
            log: dir.join(LOG_FILE),
            reverts: revert_path()?,
            snapshots: snapshot_dir()?,
            path,
        })
    }

    pub fn create() -> std::io::Result<()> {
        create_config(&config_dir()?).map(drop)
    }
}

/// One config from what the same file means on several Volumes.
pub fn merge(configs: impl IntoIterator<Item = Config>) -> Option<Config> {
    let mut configs = configs.into_iter();
    let mut all = configs.next()?;
    for config in configs {
        for path in config.protect {
            if !all.protect.contains(&path) {
                all.protect.push(path);
            }
        }
    }
    Some(all)
}

impl Session {
    /// The settings file as it was read last; or why it could not be, for
    /// the user.
    pub fn config_file(&self) -> Option<&Result<Arc<ConfigFile>, String>> {
        self.config_file.as_ref()
    }

    /// Whether the file has a mistake, or could not be read.
    pub fn has_config_problem(&self) -> bool {
        match &self.config_file {
            None => false,
            Some(Ok(file)) => !file.config.problems.is_empty(),
            Some(Err(_)) => true,
        }
    }

    pub fn is_loading_config(&self) -> bool {
        self.jobs.is_running(&Slot::Config)
    }

    /// Reads the settings file again, and uses it from now on.
    pub fn load_config(&mut self, cx: &mut Context<Self>) {
        let roots: Vec<String> = self
            .volumes
            .iter()
            .map(super::root_of)
            .filter(|root| self.volume(root).is_some())
            .map(str::to_string)
            .collect();
        let read = self.system.config.clone();
        self.start(
            Slot::Config,
            cx,
            move |_| read(&roots),
            |session, result, cx| {
                let result = match result {
                    Some(Ok(file)) => {
                        cx.emit(SessionEvent::Theme(file.config.theme));
                        Ok(Arc::new(file))
                    }
                    Some(Err(e)) => Err(strings::load_failed(&e)),
                    None => Err(strings::LOAD_BROKE_OFF.into()),
                };
                session.config_file = Some(result);
                session.find_again(cx);
            },
        );
        cx.notify();
    }

    /// Makes a settings file, if there is none, and reads it.
    pub fn create_config(&mut self, cx: &mut Context<Self>) {
        let create = self.system.create_config.clone();
        self.start(
            Slot::Config,
            cx,
            move |_| create(),
            |session, result, cx| match result {
                // Somebody was faster.
                Some(Err(e)) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    session.load_config(cx);
                }
                Some(Err(e)) => session.config_file = Some(Err(strings::create_failed(&e))),
                Some(Ok(())) | None => session.load_config(cx),
            },
        );
        cx.notify();
    }

    /// Looks again for what can be cleaned, wherever that was done, as other
    /// rules and Protected Paths may apply.
    fn find_again(&mut self, cx: &mut Context<Self>) {
        let scans: Vec<Arc<Scanned>> = self
            .states
            .values()
            .filter_map(|s| match s {
                VolumeState::Ready(scanned) => Some(scanned.clone()),
                _ => None,
            })
            .collect();
        for scanned in scans {
            let Some(cleanup) = self.cleanups.get_mut(&scanned.volume.root) else {
                continue;
            };
            if cleanup.out_of_date {
                continue;
            }
            match std::mem::take(&mut cleanup.looking) {
                Looking::NotYet => continue,
                Looking::Done(found) => cleanup.before = Some(found),
                Looking::Running | Looking::Failed(_) => {}
            }
            // It was made with the old ones, and must not run.
            cleanup.planned = None;
            self.jobs.cancel(&Slot::Plan(scanned.volume.root.clone()));
            if let Some(review) = self.review_mut(&scanned) {
                review.planned = None;
            }
            self.find(&scanned, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use space_hunter_core::cleanup::{ChoiceId, Source};

    use super::super::testing::{Fake, cleanable};
    use super::*;

    const RULE: &str = "[[rule]]\nname = 'mine'\nrisk = 'review'\npaths = ['C:\\stuff\\*']\n";

    #[gpui::test]
    fn reload_keeps_what_still_exists(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        fake.set_tree(cleanable);
        fake.set_config(RULE);
        let session = fake.session(cx);
        session.update(cx, |s, cx| s.scan("C:\\", cx));
        fake.run_jobs(cx);
        let scanned = session.read_with(cx, |s, _| match s.state("C:\\") {
            VolumeState::Ready(scanned) => scanned,
            _ => panic!("no Scan"),
        });
        session.update(cx, |s, cx| s.open_cleanup(&scanned, cx));
        fake.run_jobs(cx);
        let mine = Source::CustomRule("mine".into());
        let npm = Source::Category("dev.npm_cache".into());
        session.update(cx, |s, cx| {
            let both = |b: &mut space_hunter_core::cleanup::Basket| {
                b.set_finding(&mine, true);
                b.set_finding(&npm, true);
            };
            s.choose(&scanned, both, cx);
        });
        fake.run_jobs(cx);
        let names = |cx: &mut TestAppContext| -> Vec<String> {
            session.read_with(cx, |s, _| {
                let planned = s.cleanup("C:\\").unwrap().planned.clone().unwrap();
                let items = planned.built.plan.items().iter();
                items
                    .map(|i| format!("{} {:?}", i.name, i.estimate.map(|b| b >> 20)))
                    .collect()
            })
        };
        assert_eq!(names(cx), ["npm cache Some(20)", "mine Some(110)"]);

        // One of its two folders is protected now.
        fake.set_config(&format!("[protect]\npaths = ['C:\\stuff\\kept']\n{RULE}"));
        session.update(cx, |s, cx| s.load_config(cx));
        fake.run_one(cx);
        // Nothing can run with the old rules meanwhile.
        session.read_with(cx, |s, _| {
            assert!(s.cleanup("C:\\").unwrap().planned.is_none());
        });
        fake.run_jobs(cx);
        assert_eq!(names(cx), ["npm cache Some(20)", "mine Some(50)"]);

        // Read twice in a row, and the rule is gone in the end.
        fake.set_config("");
        session.update(cx, |s, cx| s.load_config(cx));
        fake.run_one(cx);
        session.update(cx, |s, cx| s.load_config(cx));
        fake.run_jobs(cx);
        assert_eq!(names(cx), ["npm cache Some(20)"]);
        session.read_with(cx, |s, _| {
            let basket = &s.cleanup("C:\\").unwrap().basket;
            assert!(!basket.has(&ChoiceId::Finding(mine)));
        });
    }

    #[gpui::test]
    fn protected_paths_of_all_volumes_are_shown(cx: &mut TestAppContext) {
        let _ = cx;
        let on = |paths: &[&str]| Config {
            protect: paths.iter().map(|p| p.encode_utf16().collect()).collect(),
            ..Config::default()
        };
        assert!(merge([]).is_none());
        let all = merge([on(&["C:\\a", "C:\\b"]), on(&["D:\\c", "C:\\a"])]).unwrap();
        assert_eq!(all.protect.len(), 3);
    }
}
