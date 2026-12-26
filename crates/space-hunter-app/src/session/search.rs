//! Finding files and folders on a scanned Volume.

use std::sync::Arc;

use gpui::Context;
use space_hunter_core::scan::CancelToken;
use space_hunter_core::search::{self, Changed, Found, LIMIT, Query, Text, What};
use space_hunter_core::tree::NodeId;
use space_hunter_core::view::kinds::FileKind;
use space_hunter_core::view::rows::SortKey;

use super::jobs::{Big, Slot};
use super::{Looking, ReadSetup, Scanned, Session};
use crate::strings;

/// FILETIME ticks.
const DAY: i64 = 24 * 60 * 60 * 10_000_000;

/// What the controls say. Unlike a [`Query`] it fits any Scan.
#[derive(Clone, PartialEq, Debug)]
pub struct Wanted {
    pub text: String,
    pub what: What,
    pub kind: Option<FileKind>,
    pub at_least: u64,
    pub changed: Age,
    pub order: (SortKey, bool),
}

/// Counted back from the Scan, not from now: one of last night knows nothing
/// of this morning.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum Age {
    Any,
    Within { days: u32 },
    NotFor { days: u32 },
}

impl Age {
    fn at(self, taken: i64) -> Changed {
        let ago = |days: u32| taken.saturating_sub(i64::from(days) * DAY);
        match self {
            Age::Any => Changed::Any,
            Age::Within { days } => Changed::Since(ago(days)),
            Age::NotFor { days } => Changed::NotSince(ago(days)),
        }
    }
}

/// The usual questions.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum View {
    Largest,
    LargeAndOld,
    Recent,
    EmptyFiles,
    EmptyFolders,
}

impl View {
    pub const ALL: [View; 5] = [
        View::Largest,
        View::LargeAndOld,
        View::Recent,
        View::EmptyFiles,
        View::EmptyFolders,
    ];

    pub fn wanted(self) -> Wanted {
        let largest = Wanted {
            text: String::new(),
            what: What::Files,
            kind: None,
            at_least: 0,
            changed: Age::Any,
            order: (SortKey::Allocated, true),
        };
        let by_name = (SortKey::Name, false);
        match self {
            View::Largest => largest,
            View::LargeAndOld => Wanted {
                at_least: 100 << 20,
                changed: Age::NotFor { days: 365 },
                ..largest
            },
            // By date, small logs would fill the list.
            View::Recent => Wanted {
                changed: Age::Within { days: 7 },
                ..largest
            },
            View::EmptyFiles => Wanted {
                what: What::EmptyFiles,
                order: by_name,
                ..largest
            },
            View::EmptyFolders => Wanted {
                what: What::EmptyFolders,
                order: by_name,
                ..largest
            },
        }
    }
}

/// What a search came to, and what was asked.
pub struct Results {
    pub wanted: Wanted,
    pub under: NodeId,
    pub found: Found,
}

/// The search on one Volume.
#[derive(Clone)]
pub struct Searched {
    /// What was asked for last. It outlives the Scan.
    pub wanted: Wanted,
    pub running: bool,
    /// Of the last search that ended, perhaps not the one that runs.
    pub results: Option<Arc<Results>>,
    /// Why the last search came to nothing, for the user.
    pub failed: Option<String>,
}

/// What is protected, as Clean up knows it, or how to read it.
pub(super) struct Protection {
    known: Option<Arc<Big<super::Found>>>,
    read: Arc<ReadSetup>,
}

/// Searches a Scan; `None` if it was cancelled.
pub(super) fn look(
    scanned: &Scanned,
    wanted: &Wanted,
    under: NodeId,
    limit: usize,
    protection: &Protection,
    cancel: &CancelToken,
) -> std::io::Result<Option<Found>> {
    let query = Query {
        text: Text::new(&wanted.text),
        what: wanted.what,
        kind: wanted.kind,
        at_least: wanted.at_least,
        changed: wanted.changed.at(scanned.taken),
        under,
    };
    let read;
    let protection = match &protection.known {
        _ if wanted.what != What::EmptyFolders => None,
        Some(found) => Some(&found.setup.protection),
        None => {
            read = (protection.read)(&scanned.volume)?;
            Some(&read.protection)
        }
    };
    let tree = &scanned.result.tree;
    Ok(search::search(
        tree,
        &query,
        wanted.order,
        limit,
        protection,
        cancel,
    ))
}

impl Session {
    pub(super) fn protection(&self, root: &str) -> Protection {
        let known = match self.cleanup(root).map(|c| &c.looking) {
            Some(Looking::Done(found)) => Some(found.clone()),
            _ => None,
        };
        Protection {
            known,
            read: self.system.setup.clone(),
        }
    }

    pub fn searched(&self, root: &str) -> Option<&Searched> {
        self.searches.get(root)
    }

    /// Searches the latest Scan of a Volume, in place of the search that may
    /// still run. The results so far stay until the new ones are there.
    pub fn search(
        &mut self,
        scanned: &Arc<Scanned>,
        wanted: Wanted,
        under: NodeId,
        cx: &mut Context<Self>,
    ) {
        if !self.is_current(scanned) {
            return;
        }
        let root = scanned.volume.root.clone();
        let results = self.searches.get(&root).and_then(|s| s.results.clone());
        self.searches.insert(
            root.clone(),
            Searched {
                wanted: wanted.clone(),
                running: true,
                results,
                failed: None,
            },
        );
        let (protection, from) = (self.protection(&root), scanned.clone());
        cx.notify();
        self.start(
            Slot::Search(root.clone()),
            cx,
            move |cancel| {
                let found = look(&from, &wanted, under, LIMIT, &protection, cancel)?;
                Ok(found.map(|found| {
                    Arc::new(Results {
                        wanted,
                        under,
                        found,
                    })
                }))
            },
            move |session, result: Option<std::io::Result<_>>, _| {
                let Some(searched) = session.searches.get_mut(&root) else {
                    return;
                };
                searched.running = false;
                match result {
                    Some(Ok(Some(results))) => searched.results = Some(results),
                    // The old results would stand under the new question.
                    other => {
                        searched.results = None;
                        searched.failed = Some(match other {
                            Some(Err(e)) => strings::no_protection(&e),
                            _ => strings::SEARCH_BROKE_OFF.into(),
                        });
                    }
                }
            },
        );
    }

    /// The results name entries of a Scan that is over. What was asked for
    /// is kept, for the next one (R97).
    pub(super) fn drop_results(&mut self, root: &str) {
        self.jobs.cancel(&Slot::Search(root.into()));
        if let Some(searched) = self.searches.get_mut(root) {
            searched.running = false;
            searched.results = None;
            searched.failed = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, TestAppContext};
    use space_hunter_core::tree::{NodeFlags, Sizes, Tree, TreeBuilder};

    use super::super::VolumeState;
    use super::super::testing::{Fake, NOW, cleanable};
    use super::*;

    const C: &str = "C:\\";
    const D: &str = "D:\\";

    fn utf16(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn scan(
        fake: &Fake,
        session: &Entity<Session>,
        root: &str,
        cx: &mut TestAppContext,
    ) -> Arc<Scanned> {
        session.update(cx, |s, cx| s.scan(root, cx));
        fake.run_jobs(cx);
        session.read_with(cx, |s, _| match s.state(root) {
            VolumeState::Ready(scanned) => scanned,
            _ => panic!("no Scan"),
        })
    }

    fn ask(
        session: &Entity<Session>,
        scanned: &Arc<Scanned>,
        wanted: Wanted,
        cx: &mut TestAppContext,
    ) {
        let under = scanned.result.tree.root();
        session.update(cx, |s, cx| s.search(scanned, wanted, under, cx));
    }

    fn named(text: &str) -> Wanted {
        Wanted {
            text: text.into(),
            ..View::Largest.wanted()
        }
    }

    fn searched(session: &Entity<Session>, root: &str, cx: &mut TestAppContext) -> Searched {
        session.read_with(cx, |s, _| s.searched(root).cloned().expect("a search"))
    }

    fn names(scanned: &Scanned, searched: &Searched) -> Vec<String> {
        let results = searched.results.as_ref().expect("results");
        let rows = results.found.rows.iter();
        rows.map(|&n| scanned.result.tree.name_lossy(n)).collect()
    }

    #[gpui::test]
    fn late_results_are_dropped(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        fake.set_tree(cleanable);
        let session = fake.session(cx);
        let scanned = scan(&fake, &session, C, cx);
        ask(&session, &scanned, named("one"), cx);
        let first = fake.take_job();
        ask(&session, &scanned, named("two"), cx);
        fake.run_jobs(cx);
        first();
        cx.run_until_parked();
        let found = searched(&session, C, cx);
        assert_eq!(names(&scanned, &found), ["two"]);
        assert!(!found.running);

        // What was found stays in sight until there is something new.
        ask(&session, &scanned, named("one"), cx);
        let found = searched(&session, C, cx);
        assert!(found.running && found.wanted.text == "one");
        assert_eq!(found.results.unwrap().wanted.text, "two");
    }

    #[gpui::test]
    fn two_volumes_search_side_by_side(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C, D]);
        fake.set_tree(cleanable);
        let session = fake.session(cx);
        let c = scan(&fake, &session, C, cx);
        let d = scan(&fake, &session, D, cx);
        ask(&session, &c, named("one"), cx);
        ask(&session, &d, named("two"), cx);
        fake.run_jobs(cx);
        assert_eq!(names(&c, &searched(&session, C, cx)), ["one"]);
        assert_eq!(names(&d, &searched(&session, D, cx)), ["two"]);
    }

    /// Files of 200 MiB, named after their age in days.
    fn aged(root: &str) -> Tree {
        let mut b = TreeBuilder::new(0, &utf16(root.trim_end_matches('\\')));
        let sizes = Sizes {
            allocated: 200 << 20,
            logical: 200 << 20,
        };
        for days in [0, 6, 8, 364, 366] {
            let (name, date) = (utf16(&days.to_string()), NOW - days * DAY);
            b.push_file(0, &name, sizes, date, NodeFlags::empty(), None);
        }
        b.build()
    }

    #[gpui::test]
    fn ages_count_from_the_scan(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        fake.set_tree(aged);
        let session = fake.session(cx);
        let scanned = scan(&fake, &session, C, cx);
        // The window was left open.
        fake.wait(30 * DAY);
        ask(&session, &scanned, View::Recent.wanted(), cx);
        fake.run_jobs(cx);
        assert_eq!(names(&scanned, &searched(&session, C, cx)), ["0", "6"]);
        ask(&session, &scanned, View::LargeAndOld.wanted(), cx);
        fake.run_jobs(cx);
        assert_eq!(names(&scanned, &searched(&session, C, cx)), ["366"]);
    }

    fn with_empty_ones(root: &str) -> Tree {
        let mut b = TreeBuilder::new(0, &utf16(root.trim_end_matches('\\')));
        for (key, parent, name) in [(1, 0, "Windows"), (2, 1, "kept"), (3, 0, "free")] {
            b.push_dir(key, parent, &utf16(name), 1, NodeFlags::empty());
        }
        b.build()
    }

    #[gpui::test]
    fn empty_folders_wait_for_protection(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        fake.set_tree(with_empty_ones);
        let session = fake.session(cx);
        let scanned = scan(&fake, &session, C, cx);
        // Read for the search, and then what Clean up knows.
        for _ in 0..2 {
            ask(&session, &scanned, View::EmptyFolders.wanted(), cx);
            fake.run_jobs(cx);
            let found = searched(&session, C, cx);
            assert_eq!(names(&scanned, &found), ["free"]);
            assert_eq!(found.results.unwrap().found.left_out, 2);
            // It doesn't start the search for Categories.
            session.update(cx, |s, cx| {
                let looking = s.cleanup(C).map(|c| c.looking.clone());
                assert!(matches!(looking, None | Some(Looking::Done(_))));
                s.open_cleanup(&scanned, cx);
            });
            fake.run_jobs(cx);
        }
    }

    #[gpui::test]
    fn no_protection_says_why(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        fake.set_tree(with_empty_ones);
        let session = fake.session(cx);
        let scanned = scan(&fake, &session, C, cx);
        ask(&session, &scanned, View::Largest.wanted(), cx);
        fake.run_jobs(cx);
        fake.fail("setup");
        ask(&session, &scanned, View::EmptyFolders.wanted(), cx);
        fake.run_jobs(cx);
        let found = searched(&session, C, cx);
        assert!(found.results.is_none() && !found.running);
        assert!(found.failed.unwrap().contains("no config folder"));
        // Nothing else needs it.
        ask(&session, &scanned, View::EmptyFiles.wanted(), cx);
        fake.run_jobs(cx);
        let found = searched(&session, C, cx);
        assert!(found.failed.is_none() && found.results.is_some());
    }

    #[gpui::test]
    fn results_go_with_their_scan(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        fake.set_tree(cleanable);
        let session = fake.session(cx);
        let scanned = scan(&fake, &session, C, cx);
        ask(&session, &scanned, named("one"), cx);
        fake.run_jobs(cx);
        ask(&session, &scanned, named("two"), cx);
        let old = Arc::downgrade(&scanned);
        let results = Arc::downgrade(&searched(&session, C, cx).results.unwrap());
        drop(scanned);
        let scanned = scan(&fake, &session, C, cx);
        assert!(old.upgrade().is_none() && results.upgrade().is_none());
        // What was asked for is still known, and nothing is taken for found.
        let found = searched(&session, C, cx);
        assert_eq!(found.wanted, named("two"));
        assert!(found.results.is_none() && !found.running);
        ask(&session, &scanned, found.wanted, cx);
        fake.run_jobs(cx);
        assert_eq!(names(&scanned, &searched(&session, C, cx)), ["two"]);
    }

    #[gpui::test]
    fn an_old_scan_is_not_searched(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let session = fake.session(cx);
        let old = scan(&fake, &session, C, cx);
        scan(&fake, &session, C, cx);
        ask(&session, &old, named("a"), cx);
        assert_eq!(fake.waiting_jobs(), 0);
        session.read_with(cx, |s, _| assert!(s.searched(C).is_none()));
    }

    #[gpui::test]
    fn results_stay_after_a_cleanup(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        fake.set_tree(cleanable);
        let session = fake.session(cx);
        let scanned = scan(&fake, &session, C, cx);
        ask(&session, &scanned, named("one"), cx);
        fake.run_jobs(cx);
        session.update(cx, |s, cx| {
            s.make_out_of_date(C, cx);
            s.list_volumes(cx);
        });
        fake.run_jobs(cx);
        assert_eq!(names(&scanned, &searched(&session, C, cx)), ["one"]);
    }

    #[gpui::test]
    fn a_broken_off_search_says_so(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        fake.set_tree(cleanable);
        let session = fake.session(cx);
        let scanned = scan(&fake, &session, C, cx);
        ask(&session, &scanned, named("one"), cx);
        fake.run_jobs(cx);
        ask(&session, &scanned, named("two"), cx);
        fake.drop_jobs();
        fake.run_jobs(cx);
        let found = searched(&session, C, cx);
        assert_eq!(found.failed.as_deref(), Some(strings::SEARCH_BROKE_OFF));
        assert!(found.results.is_none() && !found.running);
    }
}
