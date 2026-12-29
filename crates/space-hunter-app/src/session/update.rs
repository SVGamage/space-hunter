//! Updates of the app itself. Nothing connects before the user asks for it
//! (R154), and nothing at all as administrator (R158).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::Context;
use space_hunter_core::scan::CancelToken;
use space_hunter_core::update::keys::KEYS;
use space_hunter_core::update::web::{self, WebError};
use space_hunter_core::update::{
    CannotUpdate, Machine, Notice, NoticeError, Offered, PrepareError, SwapError, Version, Waiting,
    is_this_program, possible, prepare, read,
};

use super::jobs::Slot;
use super::{Session, SessionEvent, VolumeState};
use crate::strings;

/// What an update asks of the computer.
pub trait Updates {
    /// Asks GitHub for the newest release.
    fn newest(&self, cancel: &CancelToken) -> Result<Notice, CheckError>;
    /// Whether the app could be replaced where it is.
    fn possible(&self, size: u64) -> Result<(), CannotUpdate>;
    fn download(
        &self,
        version: &Version,
        file: &Offered,
        done: &AtomicU64,
        cancel: &CancelToken,
    ) -> Result<Box<dyn Downloaded>, PrepareError>;
}

/// The new version, checked. Nothing is left of it when it is dropped.
pub trait Downloaded: Send {
    /// Replaces this app and starts the new one.
    fn put_in_place(self: Box<Self>) -> Result<(), SwapError>;
}

#[derive(Debug)]
pub enum CheckError {
    Web(WebError),
    Notice(NoticeError),
}

pub struct FromGitHub;

impl FromGitHub {
    fn exe() -> Result<PathBuf, CannotUpdate> {
        std::env::current_exe().map_err(CannotUpdate::Io)
    }
}

impl Updates for FromGitHub {
    fn newest(&self, cancel: &CancelToken) -> Result<Notice, CheckError> {
        let bytes = web::notice(cancel).map_err(CheckError::Web)?;
        read(&bytes, KEYS).map_err(CheckError::Notice)
    }

    fn possible(&self, size: u64) -> Result<(), CannotUpdate> {
        possible(&Self::exe()?, size, super::is_elevated(), is_this_program)
    }

    fn download(
        &self,
        version: &Version,
        file: &Offered,
        done: &AtomicU64,
        cancel: &CancelToken,
    ) -> Result<Box<dyn Downloaded>, PrepareError> {
        let exe = Self::exe().map_err(PrepareError::Cannot)?;
        let waiting = prepare(&exe, file, super::is_elevated(), is_this_program, |to| {
            web::download(version, file, to, done, cancel)
        })?;
        Ok(Box::new(waiting))
    }
}

impl Downloaded for Waiting {
    fn put_in_place(self: Box<Self>) -> Result<(), SwapError> {
        Waiting::put_in_place(*self).map(drop)
    }
}

/// A newer version.
pub struct Offer {
    pub version: Version,
    pub file: Offered,
    /// What is new, line by line, for the user.
    pub notes: Vec<String>,
    /// Why the app can't be replaced where it is, for the user.
    pub cannot: Option<String>,
}

#[derive(Default)]
pub enum Update {
    #[default]
    NotAsked,
    Checking,
    /// There is none. With the date of the newest release.
    Newest(String),
    Available(Arc<Offer>),
    Loading(Loading),
    Ready {
        offer: Arc<Offer>,
        file: Box<dyn Downloaded>,
        /// The user is asked whether to lose what the window has.
        asks: bool,
    },
    Changing,
    /// The new version runs, and this window stays only because of what it
    /// is still doing.
    Changed,
    Failed {
        why: String,
        /// Whether trying again could help.
        again: bool,
    },
}

pub struct Loading {
    pub offer: Arc<Offer>,
    done: Arc<AtomicU64>,
    /// Not the job's own: the file has to be gone before the app ends.
    cancel: CancelToken,
}

impl Loading {
    pub fn done(&self) -> u64 {
        self.done.load(Ordering::Relaxed)
    }

    pub fn is_stopping(&self) -> bool {
        self.cancel.is_cancelled()
    }
}

fn this_version() -> Option<Version> {
    Version::parse(env!("CARGO_PKG_VERSION"))
}

impl Session {
    pub fn update(&self) -> &Update {
        &self.update
    }

    /// Whether a new version only waits for the restart.
    pub fn has_update(&self) -> bool {
        matches!(self.update, Update::Ready { .. })
    }

    /// Whether the last check or update went wrong.
    pub fn has_update_failed(&self) -> bool {
        matches!(self.update, Update::Failed { .. })
    }

    pub fn is_loading_update(&self) -> bool {
        matches!(self.update, Update::Loading(_))
    }

    pub fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        let idle = matches!(
            self.update,
            Update::NotAsked | Update::Newest(_) | Update::Available(_) | Update::Failed { .. }
        );
        if self.elevated() || !idle {
            return;
        }
        self.update = Update::Checking;
        cx.notify();
        let updates = self.system.updates.clone();
        self.start(
            Slot::Update,
            cx,
            move |cancel| {
                let notice = updates.newest(cancel)?;
                let version = this_version();
                let newer = version.and_then(|v| notice.newer(&v, Machine::of_this_app()).cloned());
                Ok(match newer {
                    Some(file) => {
                        let cannot = updates.possible(file.size).err();
                        Update::Available(Arc::new(Offer {
                            notes: strings::notes(&notice.notes),
                            version: notice.version,
                            file,
                            cannot: cannot.map(|e| strings::cannot_update(&e)),
                        }))
                    }
                    None => Update::Newest(notice.date),
                })
            },
            |session, result, _| {
                session.update = match result {
                    Some(Ok(update)) => update,
                    Some(Err(e)) => Update::Failed {
                        why: strings::check_failed(&e),
                        // Another try gets the same file.
                        again: matches!(e, CheckError::Web(_)),
                    },
                    None => broke_off(),
                };
            },
        );
    }

    pub fn download_update(&mut self, cx: &mut Context<Self>) {
        let Update::Available(offer) = &self.update else {
            return;
        };
        if self.elevated() || offer.cannot.is_some() {
            return;
        }
        let offer = offer.clone();
        let (done, cancel) = (Arc::new(AtomicU64::new(0)), CancelToken::default());
        self.update = Update::Loading(Loading {
            offer: offer.clone(),
            done: done.clone(),
            cancel: cancel.clone(),
        });
        let updates = self.system.updates.clone();
        let wanted = offer.clone();
        self.start(
            Slot::Update,
            cx,
            move |_| updates.download(&wanted.version, &wanted.file, &done, &cancel),
            move |session, result, cx| session.downloaded(offer, result, cx),
        );
        self.tick(cx);
        cx.notify();
    }

    fn downloaded(
        &mut self,
        offer: Arc<Offer>,
        result: Option<Result<Box<dyn Downloaded>, PrepareError>>,
        cx: &mut Context<Self>,
    ) {
        let stopped = matches!(&self.update, Update::Loading(l) if l.is_stopping());
        self.update = match result {
            // It may have come to its end just before.
            _ if stopped => Update::Available(offer),
            Some(Ok(file)) => Update::Ready {
                offer,
                file,
                asks: false,
            },
            Some(Err(e)) => Update::Failed {
                why: strings::download_failed(&e),
                again: !matches!(e, PrepareError::NotGenuine),
            },
            None => broke_off(),
        };
        self.close_if_leaving(cx);
    }

    /// Stops the check or the download.
    pub fn stop_update(&mut self, cx: &mut Context<Self>) {
        match &self.update {
            Update::Checking => {
                self.jobs.cancel(&Slot::Update);
                self.update = Update::NotAsked;
            }
            Update::Loading(loading) => loading.cancel.cancel(),
            _ => return,
        }
        cx.notify();
    }

    /// Why the new version can't take over right now, for the user.
    pub fn why_no_update_now(&self) -> Option<&'static str> {
        if self.is_cleaning() {
            Some(strings::UPDATE_WAITS_FOR_CLEANUP)
        } else if self.is_exporting() {
            Some(strings::UPDATE_WAITS_FOR_EXPORT)
        } else if self.is_restarting() {
            Some(strings::UPDATE_WAITS_FOR_RESTART)
        } else {
            None
        }
    }

    /// Whether a restart loses Scans, or what is chosen.
    fn has_something_to_lose(&self) -> bool {
        let empty = |s: &VolumeState| matches!(s, VolumeState::Idle | VolumeState::Failed(_));
        self.has_choices() || !self.states.values().all(empty)
    }

    /// Replaces the app and starts it again. Asks first if that loses
    /// something, unless the user is `sure`.
    pub fn install_update(&mut self, sure: bool, cx: &mut Context<Self>) {
        if self.elevated() || self.why_no_update_now().is_some() {
            return;
        }
        let ask = !sure && self.has_something_to_lose();
        let (offer, file) = match std::mem::take(&mut self.update) {
            Update::Ready { offer, file, .. } => (offer, file),
            other => {
                self.update = other;
                return;
            }
        };
        cx.notify();
        if ask {
            self.update = Update::Ready {
                offer,
                file,
                asks: true,
            };
            return;
        }
        self.update = Update::Changing;
        // With this slot, nothing else that must not be broken off begins.
        self.start(
            Slot::Restart,
            cx,
            move |_| file.put_in_place(),
            |session, result, cx| match result {
                Some(Ok(())) => {
                    session.update = Update::Changed;
                    if session.may_close(cx) {
                        cx.emit(SessionEvent::Restarted);
                    }
                }
                Some(Err(e)) => {
                    session.update = Update::Failed {
                        why: strings::update_failed(&e),
                        // Only another start helps against the second.
                        again: !matches!(e, SwapError::Broken { .. } | SwapError::Replaced),
                    };
                    session.close_if_leaving(cx);
                }
                None => {
                    session.update = broke_off();
                    session.close_if_leaving(cx);
                }
            },
        );
    }

    /// A no to what `install_update` asks.
    pub fn keep_version(&mut self, cx: &mut Context<Self>) {
        if let Update::Ready { asks, .. } = &mut self.update {
            *asks = false;
            cx.notify();
        }
    }

    /// Deletes a download, and says whether the app has to wait for that, or
    /// for the new version.
    pub(super) fn update_is_in_the_way(&mut self) -> bool {
        match &self.update {
            Update::Loading(loading) => {
                loading.cancel.cancel();
                true
            }
            Update::Changing => true,
            Update::Ready { .. } => {
                self.update = Update::NotAsked;
                false
            }
            _ => false,
        }
    }
}

fn broke_off() -> Update {
    Update::Failed {
        why: strings::UPDATE_BROKE_OFF.into(),
        again: true,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::io;
    use std::path::Path;
    use std::rc::Rc;

    use gpui::{Entity, TestAppContext};
    use space_hunter_core::export::{Format, Separator, Which};
    use space_hunter_core::update::StartError;

    use super::super::testing::{Fake, cleanable, is_scanning};
    use super::super::{Subject, Wish};
    use super::*;

    const C: &str = "C:\\";

    fn opened(cx: &mut TestAppContext) -> (Fake, Entity<Session>) {
        let fake = Fake::with(&[C]);
        fake.release("99.0.0");
        let s = fake.session(cx);
        (fake, s)
    }

    /// With the new version there.
    fn loaded(cx: &mut TestAppContext) -> (Fake, Entity<Session>) {
        let (fake, s) = opened(cx);
        s.update(cx, |s, cx| s.check_for_updates(cx));
        fake.run_jobs(cx);
        s.update(cx, |s, cx| s.download_update(cx));
        fake.run_jobs(cx);
        s.read_with(cx, |s, _| {
            assert!(matches!(s.update(), Update::Ready { .. }))
        });
        (fake, s)
    }

    /// Whether the app was told to end.
    fn ended(s: &Entity<Session>, cx: &mut TestAppContext) -> Rc<Cell<bool>> {
        let ended = Rc::new(Cell::new(false));
        let flag = ended.clone();
        cx.update(|cx| {
            cx.subscribe(s, move |_, event, _| {
                if matches!(event, SessionEvent::Restarted | SessionEvent::Close) {
                    flag.set(true);
                }
            })
            .detach();
        });
        ended
    }

    fn failure(s: &Entity<Session>, cx: &TestAppContext) -> (String, bool) {
        s.read_with(cx, |s, _| match s.update() {
            Update::Failed { why, again } => (why.clone(), *again),
            _ => panic!("no failure"),
        })
    }

    #[gpui::test]
    fn nothing_connects_before_the_click(cx: &mut TestAppContext) {
        let (fake, s) = opened(cx);
        s.update(cx, |s, cx| s.scan(C, cx));
        fake.run_jobs(cx);
        s.update(cx, |s, cx| {
            s.load_config(cx);
            s.download_update(cx);
            s.install_update(true, cx);
        });
        fake.run_jobs(cx);
        assert!(fake.update_steps().is_empty());
        // The check alone downloads nothing.
        s.update(cx, |s, cx| s.check_for_updates(cx));
        fake.run_jobs(cx);
        assert_eq!(fake.update_steps(), ["check"]);
        s.read_with(cx, |s, _| {
            assert!(matches!(s.update(), Update::Available(_)))
        });
    }

    #[gpui::test]
    fn as_administrator_nothing_connects(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        fake.release("99.0.0");
        fake.run_as(true, true);
        let s = fake.session(cx);
        s.update(cx, |s, cx| {
            s.check_for_updates(cx);
            assert!(matches!(s.update(), Update::NotAsked));
            s.download_update(cx);
            s.install_update(true, cx);
        });
        fake.run_jobs(cx);
        assert!(fake.update_steps().is_empty());
    }

    #[gpui::test]
    fn says_when_it_is_the_newest(cx: &mut TestAppContext) {
        for version in [env!("CARGO_PKG_VERSION"), "0.0.1"] {
            let fake = Fake::with(&[C]);
            fake.release(version);
            let s = fake.session(cx);
            s.update(cx, |s, cx| s.check_for_updates(cx));
            fake.run_jobs(cx);
            s.update(cx, |s, cx| {
                assert!(matches!(s.update(), Update::Newest(date) if date == "2027-01-15"));
                s.download_update(cx);
            });
            fake.run_jobs(cx);
            assert_eq!(fake.update_steps(), ["check"]);
        }
    }

    #[gpui::test]
    fn two_clicks_change_the_app(cx: &mut TestAppContext) {
        let (fake, s) = loaded(cx);
        assert_eq!(fake.update_steps(), ["check", "download 99.0.0"]);
        assert_eq!(fake.unfinished().0, 1);
        let ended = ended(&s, cx);
        s.update(cx, |s, cx| s.install_update(false, cx));
        assert!(!ended.get());
        fake.run_jobs(cx);
        assert!(ended.get());
        assert_eq!(fake.update_steps().last().unwrap(), "replace");
    }

    #[gpui::test]
    fn what_cannot_be_replaced_is_not_downloaded(cx: &mut TestAppContext) {
        let (fake, s) = opened(cx);
        fake.fail("possible");
        s.update(cx, |s, cx| s.check_for_updates(cx));
        fake.run_jobs(cx);
        s.update(cx, |s, cx| {
            let Update::Available(offer) = s.update() else {
                panic!("nothing found")
            };
            assert!(offer.cannot.as_ref().unwrap().contains(r"C:\Program Files"));
            s.download_update(cx);
        });
        fake.run_jobs(cx);
        assert_eq!(fake.update_steps(), ["check"]);
    }

    #[gpui::test]
    fn a_false_file_is_never_put_in_place(cx: &mut TestAppContext) {
        let (fake, s) = opened(cx);
        s.update(cx, |s, cx| s.check_for_updates(cx));
        fake.run_jobs(cx);
        fake.fail_update(PrepareError::NotGenuine);
        s.update(cx, |s, cx| s.download_update(cx));
        fake.run_jobs(cx);
        let (why, again) = failure(&s, cx);
        assert!(!again && why == strings::NOT_GENUINE);
        s.update(cx, |s, cx| s.install_update(true, cx));
        fake.run_jobs(cx);
        assert!(!fake.update_steps().contains(&"replace".into()));
    }

    #[gpui::test]
    fn a_false_notice_is_not_read(cx: &mut TestAppContext) {
        let (fake, s) = opened(cx);
        fake.fail_check(CheckError::Notice(NoticeError::WrongSignature));
        s.update(cx, |s, cx| s.check_for_updates(cx));
        fake.run_jobs(cx);
        assert_eq!(failure(&s, cx), (strings::NOT_GENUINE.into(), false));
        s.read_with(cx, |s, _| {
            assert!(!matches!(s.update(), Update::Available(_)))
        });
    }

    #[gpui::test]
    fn stop_leaves_nothing(cx: &mut TestAppContext) {
        let (fake, s) = opened(cx);
        s.update(cx, |s, cx| {
            s.check_for_updates(cx);
            s.stop_update(cx);
        });
        fake.run_jobs(cx);
        s.update(cx, |s, cx| {
            assert!(matches!(s.update(), Update::NotAsked));
            s.check_for_updates(cx);
        });
        fake.run_jobs(cx);
        s.update(cx, |s, cx| {
            s.download_update(cx);
            s.stop_update(cx);
            assert!(s.is_loading_update(), "until the file is gone");
        });
        fake.run_jobs(cx);
        assert_eq!(fake.unfinished().0, 0);
        s.read_with(cx, |s, _| {
            assert!(matches!(s.update(), Update::Available(_)))
        });
    }

    #[gpui::test]
    fn closing_leaves_nothing(cx: &mut TestAppContext) {
        let (fake, s) = opened(cx);
        s.update(cx, |s, cx| s.check_for_updates(cx));
        fake.run_jobs(cx);
        let gone = ended(&s, cx);
        s.update(cx, |s, cx| {
            s.download_update(cx);
            assert!(!s.may_close(cx));
        });
        assert!(!gone.get());
        fake.run_jobs(cx);
        assert!(gone.get());
        assert_eq!(fake.unfinished().0, 0);

        let (fake, s) = loaded(cx);
        s.update(cx, |s, cx| assert!(s.may_close(cx)));
        assert_eq!(fake.unfinished().0, 0);
    }

    #[gpui::test]
    fn closing_waits_for_the_change(cx: &mut TestAppContext) {
        for fails in [false, true] {
            let (fake, s) = loaded(cx);
            if fails {
                fake.fail_swap(SwapError::Changed);
            }
            let gone = ended(&s, cx);
            s.update(cx, |s, cx| {
                s.install_update(true, cx);
                assert!(!s.may_close(cx));
            });
            assert!(!gone.get());
            fake.run_jobs(cx);
            assert!(gone.get(), "{fails}");
        }
    }

    #[gpui::test]
    fn asks_before_scans_are_lost(cx: &mut TestAppContext) {
        let (fake, s) = loaded(cx);
        s.update(cx, |s, cx| s.scan(C, cx));
        s.read_with(cx, |s, _| assert!(is_scanning(s, C)));
        fake.run_jobs(cx);
        s.update(cx, |s, cx| {
            s.install_update(false, cx);
            assert!(matches!(s.update(), Update::Ready { asks: true, .. }));
            s.keep_version(cx);
            assert!(matches!(s.update(), Update::Ready { asks: false, .. }));
            s.install_update(false, cx);
            s.install_update(true, cx);
        });
        fake.run_jobs(cx);
        assert_eq!(fake.update_steps().last().unwrap(), "replace");
    }

    #[gpui::test]
    fn no_restart_during_an_export_or_the_other_way_round(cx: &mut TestAppContext) {
        let (fake, s) = loaded(cx);
        fake.set_tree(cleanable);
        s.update(cx, |s, cx| s.scan(C, cx));
        fake.run_jobs(cx);
        let export = |s: &mut Session, cx: &mut Context<Session>| {
            let VolumeState::Ready(scanned) = s.state(C) else {
                panic!("no Scan")
            };
            let wish = Wish {
                subject: Subject::Folders {
                    under: scanned.result.tree.root(),
                    which: Which::Folders,
                    levels: None,
                },
                format: Format::Csv,
                separator: Separator::Comma,
            };
            s.open_export(&scanned, wish.subject, cx);
            s.save_export(C, Path::new(r"D:\a.csv"), cx);
        };
        s.update(cx, |s, cx| {
            export(s, cx);
            assert!(s.is_exporting() && s.why_no_update_now().is_some());
            s.install_update(true, cx);
            assert!(matches!(s.update(), Update::Ready { .. }));
        });
        fake.run_jobs(cx);
        s.update(cx, |s, cx| {
            s.install_update(true, cx);
            assert!(matches!(s.update(), Update::Changing));
            export(s, cx);
            assert!(!s.is_exporting());
            s.restart_as_admin(None, cx);
        });
        fake.run_jobs(cx);
        assert!(fake.restarts().is_empty());
    }

    #[gpui::test]
    fn after_a_failure_the_app_goes_on(cx: &mut TestAppContext) {
        let (fake, s) = loaded(cx);
        let gone = ended(&s, cx);
        fake.fail_swap(SwapError::PutBack(StartError::Ended(Some(1))));
        s.update(cx, |s, cx| s.install_update(true, cx));
        fake.run_jobs(cx);
        assert!(failure(&s, cx).1 && !gone.get());
        s.update(cx, |s, cx| {
            assert!(!s.is_restarting());
            s.check_for_updates(cx);
        });
        fake.run_jobs(cx);
        s.read_with(cx, |s, _| {
            assert!(matches!(s.update(), Update::Available(_)))
        });
    }

    #[gpui::test]
    fn an_update_from_another_window_is_told(cx: &mut TestAppContext) {
        let (fake, s) = loaded(cx);
        let gone = ended(&s, cx);
        fake.fail_swap(SwapError::Replaced);
        s.update(cx, |s, cx| s.install_update(true, cx));
        fake.run_jobs(cx);
        let told = (strings::UPDATED_ELSEWHERE.into(), false);
        assert_eq!(failure(&s, cx), told);
        assert!(!gone.get());
    }

    #[gpui::test]
    fn scanning_goes_on_while_loading(cx: &mut TestAppContext) {
        let (fake, s) = opened(cx);
        s.update(cx, |s, cx| s.check_for_updates(cx));
        fake.run_jobs(cx);
        s.update(cx, |s, cx| {
            s.download_update(cx);
            s.scan(C, cx);
            assert!(s.is_loading_update() && is_scanning(s, C));
        });
        fake.run_jobs(cx);
        assert_eq!(fake.scanned(), [C]);
        s.read_with(cx, |s, _| {
            assert!(matches!(s.update(), Update::Ready { .. }))
        });
    }

    #[gpui::test]
    fn a_job_that_breaks_off_is_told(cx: &mut TestAppContext) {
        let (fake, s) = opened(cx);
        s.update(cx, |s, cx| s.check_for_updates(cx));
        fake.drop_jobs();
        cx.run_until_parked();
        assert_eq!(failure(&s, cx), (strings::UPDATE_BROKE_OFF.into(), true));
    }

    #[test]
    fn every_error_has_a_text() {
        let io = || io::Error::other("why");
        let webs = || {
            [
                WebError::Administrator,
                WebError::NoConnection,
                WebError::NotTrusted,
                WebError::TimedOut,
                WebError::NotFound,
                WebError::Status(407),
                WebError::Status(503),
                WebError::WrongPlace,
                WebError::TooLong,
                WebError::TooShort,
                WebError::Io(io()),
            ]
        };
        let cannot = || {
            [
                CannotUpdate::Administrator,
                CannotUpdate::Replaced,
                CannotUpdate::NoRight {
                    folder: "F:\\x".into(),
                },
                CannotUpdate::LittleSpace { needs: 1 << 24 },
                CannotUpdate::Io(io()),
            ]
        };
        let mut all: Vec<String> = Vec::new();
        all.extend(webs().map(|e| strings::check_failed(&CheckError::Web(e))));
        for e in [
            NoticeError::TooLong,
            NoticeError::NotSigned,
            NoticeError::WrongSignature,
            NoticeError::Unreadable,
        ] {
            all.push(strings::check_failed(&CheckError::Notice(e)));
        }
        all.extend(webs().map(|e| strings::download_failed(&PrepareError::Web(e))));
        all.extend(cannot().map(|e| strings::download_failed(&PrepareError::Cannot(e))));
        all.push(strings::download_failed(&PrepareError::NotGenuine));
        all.extend(cannot().map(|e| strings::cannot_update(&e)));
        for e in [
            SwapError::Changed,
            SwapError::Replaced,
            SwapError::NothingChanged(io()),
            SwapError::PutBack(StartError::Refused(io())),
            SwapError::PutBack(StartError::Ended(None)),
            SwapError::Broken {
                old: "F:\\a.exe.1.old".into(),
            },
        ] {
            all.push(strings::update_failed(&e));
        }
        for text in &all {
            assert!(text.len() > 20 && text.ends_with('.'), "{text}");
            assert!(!text.contains("  ") && !text.contains(".."), "{text}");
        }
        assert!(all.last().unwrap().contains(r"F:\a.exe.1.old"));
    }
}
