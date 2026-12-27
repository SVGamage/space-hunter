//! Finding files on a scanned Volume that are there more than once.

use std::sync::Arc;
use std::time::Instant;

use gpui::Context;
use space_hunter_core::cleanup::{Basket, RecycleCapacity};
use space_hunter_core::duplicates::{
    Candidates, Duplicates, OnVolume, SearchOptions, SearchProgress, candidates, search,
};
use space_hunter_core::scan::CancelToken;
use space_hunter_core::tree::Tree;
use space_hunter_core::volume::{VolumeInfo, VolumeKind, lanes};

use super::jobs::{Big, Slot};
use super::{Found, Looking, Scanned, Session};
use crate::strings;

/// Smaller files are many, and there is little to gain (R132).
pub const MIN_SIZE: u64 = 1 << 20;

pub type RunSearch = dyn Fn(
        &Tree,
        Candidates,
        &VolumeInfo,
        &SearchProgress,
        &CancelToken,
    ) -> std::io::Result<Option<Duplicates>>
    + Send
    + Sync;

/// Reads the files on this PC.
pub fn read_files(
    tree: &Tree,
    from: Candidates,
    volume: &VolumeInfo,
    progress: &SearchProgress,
    cancel: &CancelToken,
) -> std::io::Result<Option<Duplicates>> {
    let contents = OnVolume::new()?;
    let lanes = lanes(volume);
    Ok(search(tree, from, &contents, lanes, progress, cancel))
}

/// What a search came to, and where it looked.
pub struct Groups {
    pub options: SearchOptions,
    pub found: Duplicates,
}

/// The search for Duplicates in one Scan.
#[derive(Clone, Default)]
pub struct Copies {
    /// For the next search. `None` until the page was opened.
    pub options: Option<SearchOptions>,
    /// What all of this was worked out with.
    rules: Option<Arc<Big<Found>>>,
    /// What that search would read, once it is known.
    pub ahead: Option<Arc<Big<Candidates>>>,
    pub running: Option<Comparing>,
    /// Of the last search that ended, perhaps with other options.
    pub groups: Option<Arc<Big<Groups>>>,
    /// Why the last search came to nothing, for the user.
    pub failed: Option<String>,
}

#[derive(Clone)]
pub struct Comparing {
    pub progress: Arc<SearchProgress>,
    pub started: Instant,
}

/// Reading whole files over the network takes too long, and there is no
/// Recycle Bin.
pub fn can_be_searched(volume: &VolumeInfo) -> bool {
    volume.kind != VolumeKind::Network
}

impl Session {
    pub fn copies(&self, root: &str) -> Option<&Copies> {
        self.cleanup(root).map(|c| &c.copies)
    }

    /// Works out what a search would read. That reads no file.
    pub fn open_duplicates(&mut self, scanned: &Arc<Scanned>, cx: &mut Context<Self>) {
        let options = self.copies(&scanned.volume.root).and_then(|c| c.options);
        let options = options.unwrap_or(SearchOptions {
            under: scanned.result.tree.root(),
            min_size: MIN_SIZE,
        });
        self.set_search_options(scanned, options, cx);
        // Whether there is a Recycle Bin.
        self.refresh_context(scanned, cx);
    }

    /// Not while a search runs.
    pub fn set_search_options(
        &mut self,
        scanned: &Arc<Scanned>,
        options: SearchOptions,
        cx: &mut Context<Self>,
    ) {
        if !can_be_searched(&scanned.volume) {
            return;
        }
        let Some(cleanup) = self.cleanup_mut(scanned) else {
            return;
        };
        if cleanup.out_of_date || cleanup.copies.running.is_some() {
            return;
        }
        if cleanup.copies.options.replace(options) != Some(options) {
            cleanup.copies.ahead = None;
        }
        match cleanup.looking {
            Looking::NotYet | Looking::Failed(_) => self.find(scanned, cx),
            Looking::Running => {}
            Looking::Done(_) => self.look_ahead(scanned, cx),
        }
        cx.notify();
    }

    /// Forgets everything if other rules or Protected Paths apply now.
    pub(super) fn check_rules_of_copies(&mut self, scanned: &Arc<Scanned>) {
        let Some(cleanup) = self.cleanup_mut(scanned) else {
            return;
        };
        let (Looking::Done(now), Some(then)) = (&cleanup.looking, &cleanup.copies.rules) else {
            return;
        };
        let (now, then) = (&now.setup.config, &then.setup.config);
        if (&now.rules, &now.protect) == (&then.rules, &then.protect) {
            return;
        }
        cleanup.copies = Copies {
            options: cleanup.copies.options,
            ..Copies::default()
        };
        cleanup.basket.follow_duplicates(None);
        let root = scanned.volume.root.clone();
        self.jobs.cancel(&Slot::Duplicates(root));
    }

    /// Picks the files that a search has to read, once the Findings are
    /// known, as it leaves out what they cover.
    pub(super) fn look_ahead(&mut self, scanned: &Arc<Scanned>, cx: &mut Context<Self>) {
        let Some(cleanup) = self.cleanup_mut(scanned) else {
            return;
        };
        let (Looking::Done(found), Some(options), None) = (
            &cleanup.looking,
            cleanup.copies.options,
            &cleanup.copies.ahead,
        ) else {
            return;
        };
        let (found, from, to) = (found.clone(), scanned.clone(), scanned.clone());
        cleanup.copies.rules = Some(found.clone());
        self.start(
            Slot::LookAhead(scanned.volume.root.clone()),
            cx,
            move |_| {
                let (tree, setup) = (&from.result.tree, &found.setup);
                let (env, protection) = (&setup.env, &setup.protection);
                let files = candidates(tree, env, protection, &found.findings, &options);
                Arc::new(Big::new(files))
            },
            move |session, files, _| {
                if let Some(cleanup) = session.cleanup_mut(&to) {
                    cleanup.copies.ahead = files;
                }
            },
        );
    }

    pub fn is_comparing(&self) -> bool {
        self.cleanups.values().any(|c| c.copies.running.is_some())
    }

    /// Reads and compares files. Only ever because the user asked (R130).
    pub fn search_duplicates(&mut self, scanned: &Arc<Scanned>, cx: &mut Context<Self>) {
        if self.is_cleaning() {
            return;
        }
        let Some(cleanup) = self.cleanup_mut(scanned) else {
            return;
        };
        let copies = &mut cleanup.copies;
        let (Some(options), Some(files), None) = (copies.options, &copies.ahead, &copies.running)
        else {
            return;
        };
        let (files, progress) = (files.clone(), Arc::new(SearchProgress::default()));
        copies.failed = None;
        copies.running = Some(Comparing {
            progress: progress.clone(),
            started: Instant::now(),
        });
        let search = self.system.duplicates.clone();
        let (from, to) = (scanned.clone(), scanned.clone());
        self.start(
            Slot::Duplicates(scanned.volume.root.clone()),
            cx,
            move |cancel| {
                let (tree, files) = (&from.result.tree, (**files).clone());
                let found = search(tree, files, &from.volume, &progress, cancel)?;
                Ok(found.map(|found| Arc::new(Big::new(Groups { options, found }))))
            },
            move |session, result: Option<std::io::Result<_>>, cx| {
                let Some(cleanup) = session.cleanup_mut(&to) else {
                    return;
                };
                cleanup.copies.running = None;
                match result {
                    Some(Ok(Some(groups))) => {
                        cleanup.basket.follow_duplicates(Some(&groups.found));
                        cleanup.copies.groups = Some(groups);
                        session.plan(&to, cx);
                    }
                    Some(Ok(None)) => {}
                    Some(Err(e)) => cleanup.copies.failed = Some(strings::comparing_failed(&e)),
                    None => cleanup.copies.failed = Some(strings::SEARCH_BROKE_OFF.into()),
                }
            },
        );
        self.tick(cx);
        cx.notify();
    }

    /// Stops the search. What an earlier one found stays.
    pub fn stop_comparing(&mut self, root: &str, cx: &mut Context<Self>) {
        self.jobs.cancel(&Slot::Duplicates(root.into()));
        if let Some(cleanup) = self.cleanups.get_mut(root) {
            cleanup.copies.running = None;
        }
        cx.notify();
    }

    pub(super) fn stop_all_comparing(&mut self, cx: &mut Context<Self>) {
        let roots: Vec<String> = self.cleanups.keys().cloned().collect();
        for root in roots {
            self.stop_comparing(&root, cx);
        }
    }

    /// What the Recycle Bin of the Volume can take, once that is known.
    pub fn bin(&self, root: &str) -> Option<RecycleCapacity> {
        Some(self.cleanup(root)?.context.as_ref()?.recycle)
    }

    /// Whether copies can be ticked: only where they can be recycled (R137).
    pub fn can_tick_copies(&self, root: &str) -> bool {
        matches!(self.bin(root), Some(RecycleCapacity::Free(_)))
    }

    /// Changes which copies are ticked, unless that is not possible now.
    pub fn choose_copies<R>(
        &mut self,
        scanned: &Arc<Scanned>,
        change: impl FnOnce(&mut Basket, &Duplicates, &Tree) -> R,
        cx: &mut Context<Self>,
    ) -> Option<R> {
        let root = &scanned.volume.root;
        if !self.can_tick_copies(root) {
            return None;
        }
        let groups = self.copies(root)?.groups.clone()?;
        let mut result = None;
        let change = |basket: &mut Basket| {
            result = Some(change(basket, &groups.found, &scanned.result.tree));
        };
        self.choose(scanned, change, cx);
        result
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, TestAppContext};
    use space_hunter_core::cleanup::{CannotTick, ChoiceId};
    use space_hunter_core::tree::NodeId;
    use space_hunter_core::volume::VolumeEntry;

    use super::super::testing::{Fake, tree_of_files, volume};
    use super::super::{Stage, VolumeState};
    use super::*;

    const C: &str = "C:\\";

    /// Files whose names begin with the same letter are the same.
    fn copies(root: &str) -> Tree {
        const FILES: [(&str, u64); 7] = [
            (r"photos\a.jpg", 5),
            (r"photos\old\a.jpg", 5),
            (r"other\a.jpg", 5),
            (r"photos\b.jpg", 3),
            (r"other\b.jpg", 3),
            (r"other\c.jpg", 3),
            (r"Users\me\AppData\Local\Temp\a.tmp", 5),
        ];
        tree_of_files(root, &FILES)
    }

    struct Test {
        fake: Fake,
        session: Entity<Session>,
        scanned: Arc<Scanned>,
    }

    fn latest(session: &Entity<Session>, cx: &TestAppContext) -> Arc<Scanned> {
        session.read_with(cx, |s, _| match s.state(C) {
            VolumeState::Ready(scanned) => scanned,
            _ => panic!("no Scan"),
        })
    }

    impl Test {
        fn new(cx: &mut TestAppContext) -> Self {
            Test::on(volume(C), cx)
        }

        fn on(volume: VolumeInfo, cx: &mut TestAppContext) -> Self {
            let fake = Fake::default();
            fake.add(VolumeEntry::Ready(volume));
            fake.set_tree(copies);
            let session = fake.session(cx);
            session.update(cx, |s, cx| s.scan(C, cx));
            fake.run_jobs(cx);
            let scanned = latest(&session, cx);
            Test {
                fake,
                session,
                scanned,
            }
        }

        fn open(&self, cx: &mut TestAppContext) {
            self.session
                .update(cx, |s, cx| s.open_duplicates(&self.scanned, cx));
            self.fake.run_jobs(cx);
        }

        fn start(&self, cx: &mut TestAppContext) {
            self.session
                .update(cx, |s, cx| s.search_duplicates(&self.scanned, cx));
        }

        fn search(&self, cx: &mut TestAppContext) {
            self.open(cx);
            self.start(cx);
            self.fake.run_jobs(cx);
        }

        fn copies(&self, cx: &TestAppContext) -> Copies {
            self.session.read_with(cx, |s, _| {
                let copies = s.copies(C).cloned();
                copies.unwrap_or_default()
            })
        }

        fn groups(&self, cx: &TestAppContext) -> Vec<usize> {
            let groups = self.copies(cx).groups.expect("a result");
            let found = &groups.found;
            found.groups().map(|g| found.copies(g).len()).collect()
        }

        fn node(&self, path: &str) -> NodeId {
            let tree = &self.scanned.result.tree;
            path.split('\\').fold(tree.root(), |at, name| {
                let mut children = tree.children(at);
                children.find(|&c| tree.name_lossy(c) == name).unwrap()
            })
        }

        fn tick(&self, path: &str, cx: &mut TestAppContext) -> Option<Result<(), CannotTick>> {
            let node = self.node(path);
            let result = self.session.update(cx, |s, cx| {
                s.choose_copies(&self.scanned, |b, d, _| b.tick_copy(d, node, true), cx)
            });
            self.fake.run_jobs(cx);
            result
        }

        fn ticked(&self, cx: &TestAppContext) -> usize {
            self.session
                .read_with(cx, |s, _| s.cleanup(C).unwrap().basket.copies().len())
        }
    }

    #[gpui::test]
    fn nothing_is_read_before_the_user_asks(cx: &mut TestAppContext) {
        let t = Test::new(cx);
        t.open(cx);
        let copies = t.copies(cx);
        let ahead = copies.ahead.expect("known by now");
        // Not the one in Temp.
        assert_eq!((ahead.files(), ahead.bytes()), (6, 24 << 20));
        assert!(copies.groups.is_none() && t.fake.compared().is_empty());
        t.start(cx);
        t.fake.run_jobs(cx);
        assert_eq!(t.fake.compared(), [C]);
        assert_eq!(t.groups(cx), [3, 2]);
        assert_eq!(t.ticked(cx), 0);
    }

    #[gpui::test]
    fn search_waits_for_the_findings(cx: &mut TestAppContext) {
        let t = Test::new(cx);
        t.session.update(cx, |s, cx| {
            s.open_duplicates(&t.scanned, cx);
            s.search_duplicates(&t.scanned, cx);
            assert!(!s.is_comparing());
        });
        t.fake.fail("setup");
        t.fake.run_jobs(cx);
        let copies = t.copies(cx);
        assert!(copies.ahead.is_none() && copies.running.is_none());
        t.session
            .read_with(cx, |s, _| match &s.cleanup(C).unwrap().looking {
                Looking::Failed(_) => {}
                _ => panic!("it can't have been read"),
            });
    }

    #[gpui::test]
    fn cancelled_search_keeps_the_earlier_result(cx: &mut TestAppContext) {
        let t = Test::new(cx);
        t.search(cx);
        t.tick(r"other\a.jpg", cx).unwrap().unwrap();
        let photos = SearchOptions {
            under: t.node("photos"),
            min_size: MIN_SIZE,
        };
        t.session.update(cx, |s, cx| {
            s.set_search_options(&t.scanned, photos, cx);
        });
        t.fake.run_jobs(cx);
        t.start(cx);
        assert!(t.session.read_with(cx, |s, _| s.is_comparing()));
        t.session.update(cx, |s, cx| s.stop_comparing(C, cx));
        t.fake.run_jobs(cx);
        let copies = t.copies(cx);
        assert!(copies.running.is_none() && copies.failed.is_none());
        assert_eq!((t.groups(cx), t.ticked(cx)), (vec![3, 2], 1));
        // One that ends replaces it, and the ticks follow.
        t.start(cx);
        t.fake.run_jobs(cx);
        assert_eq!((t.groups(cx), t.ticked(cx)), (vec![2], 0));
    }

    #[gpui::test]
    fn scan_again_drops_it(cx: &mut TestAppContext) {
        let t = Test::new(cx);
        t.search(cx);
        t.start(cx);
        let late = t.fake.take_job();
        t.session.update(cx, |s, cx| {
            s.scan(C, cx);
            assert!(s.copies(C).is_none() && !s.is_comparing());
        });
        late();
        t.fake.run_jobs(cx);
        assert_eq!(t.fake.stopped_comparing(), 1);
        assert!(t.session.read_with(cx, |s, _| s.copies(C).is_none()));
    }

    #[gpui::test]
    fn late_results_are_dropped(cx: &mut TestAppContext) {
        let t = Test::new(cx);
        t.open(cx);
        t.start(cx);
        let late = t.fake.take_job();
        t.session.update(cx, |s, cx| s.stop_comparing(C, cx));
        t.start(cx);
        late();
        cx.run_until_parked();
        let copies = t.copies(cx);
        assert!(copies.running.is_some() && copies.groups.is_none());
        t.fake.run_jobs(cx);
        assert_eq!(t.groups(cx), [3, 2]);
        // One that broke off says so.
        t.start(cx);
        t.fake.drop_jobs();
        cx.run_until_parked();
        let copies = t.copies(cx);
        assert!(copies.running.is_none() && copies.failed.is_some());
        assert!(copies.groups.is_some());
    }

    #[gpui::test]
    fn cleaning_stops_the_search(cx: &mut TestAppContext) {
        let t = Test::new(cx);
        t.search(cx);
        t.tick(r"other\a.jpg", cx).unwrap().unwrap();
        t.session.update(cx, |s, cx| s.review(&t.scanned, cx));
        t.fake.run_jobs(cx);
        t.start(cx);
        t.session.update(cx, |s, cx| {
            assert!(s.is_comparing());
            s.run_reviewed(cx);
            assert!(s.is_cleaning() && !s.is_comparing());
            s.search_duplicates(&t.scanned, cx);
            assert!(!s.is_comparing());
        });
        t.fake.run_jobs(cx);
        assert_eq!(t.fake.stopped_comparing(), 1);
        assert_eq!(t.fake.runs(), [["Extra copies"]]);
    }

    #[gpui::test]
    fn after_a_cleanup_it_is_out_of_date(cx: &mut TestAppContext) {
        let t = Test::new(cx);
        t.search(cx);
        t.tick(r"other\a.jpg", cx).unwrap().unwrap();
        t.session.update(cx, |s, cx| s.review(&t.scanned, cx));
        t.fake.run_jobs(cx);
        t.session.update(cx, |s, cx| s.run_reviewed(cx));
        t.fake.run_jobs(cx);
        t.session.update(cx, |s, cx| {
            assert!(matches!(s.stage(), Some(Stage::Done(_))));
            assert!(s.is_out_of_date(C));
            s.open_duplicates(&t.scanned, cx);
            s.search_duplicates(&t.scanned, cx);
            assert!(!s.is_comparing());
        });
        assert!(t.copies(cx).groups.is_none());
    }

    #[gpui::test]
    fn network_volumes_have_none(cx: &mut TestAppContext) {
        let mut share = volume(C);
        share.kind = VolumeKind::Network;
        let t = Test::on(share, cx);
        t.search(cx);
        assert!(t.copies(cx).options.is_none() && t.fake.compared().is_empty());
    }

    #[gpui::test]
    fn drive_without_a_bin_can_be_searched_but_not_ticked(cx: &mut TestAppContext) {
        let t = Test::new(cx);
        t.fake.set_bin(RecycleCapacity::Disabled);
        t.search(cx);
        assert_eq!(t.groups(cx), [3, 2]);
        assert_eq!(t.tick(r"other\a.jpg", cx), None);
        assert_eq!(t.ticked(cx), 0);
    }

    #[gpui::test]
    fn the_last_copy_is_refused(cx: &mut TestAppContext) {
        let t = Test::new(cx);
        t.search(cx);
        assert_eq!(t.tick(r"other\b.jpg", cx), Some(Ok(())));
        assert_eq!(t.tick(r"photos\b.jpg", cx), Some(Err(CannotTick::LastCopy)));
        t.session.read_with(cx, |s, _| {
            let planned = s.cleanup(C).unwrap().planned.as_ref().unwrap();
            let (_, item) = planned.item(&ChoiceId::Duplicates).unwrap();
            assert_eq!(item.estimate, Some(3 << 20));
        });
    }

    #[gpui::test]
    fn held_back_copies_are_known_to_the_page(cx: &mut TestAppContext) {
        let t = Test::new(cx);
        t.search(cx);
        t.tick(r"other\b.jpg", cx).unwrap().unwrap();
        let photos = t.node("photos");
        t.session
            .update(cx, |s, cx| s.set_picked(&t.scanned, photos, true, cx));
        t.fake.run_jobs(cx);
        t.session.read_with(cx, |s, _| {
            let planned = s.cleanup(C).unwrap().planned.as_ref().unwrap();
            assert_eq!(planned.built.held_back, [t.node(r"other\b.jpg")]);
            assert!(planned.item(&ChoiceId::Duplicates).is_none());
        });
    }

    #[gpui::test]
    fn other_rules_drop_it(cx: &mut TestAppContext) {
        let t = Test::new(cx);
        t.search(cx);
        t.tick(r"other\a.jpg", cx).unwrap().unwrap();
        // Reading the same settings again changes nothing.
        t.session.update(cx, |s, cx| s.load_config(cx));
        t.fake.run_jobs(cx);
        assert_eq!((t.groups(cx), t.ticked(cx)), (vec![3, 2], 1));

        t.fake.set_config("[protect]\npaths = ['C:\\photos']");
        t.session.update(cx, |s, cx| s.load_config(cx));
        t.fake.run_jobs(cx);
        let copies = t.copies(cx);
        assert!(copies.groups.is_none() && t.ticked(cx) == 0);
        assert_eq!(copies.ahead.unwrap().files(), 2);
    }
}
