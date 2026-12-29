//! What the app knows, and the jobs that find it out. No drawing in here.

mod cleanup;
mod config_file;
mod duplicates;
mod export;
mod jobs;
mod preview;
mod run;
mod search;
mod settings;
mod snapshots;
mod update;

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{App, Context, EventEmitter};
use space_hunter_core::cleanup::{
    CleanupError, CleanupPlan, CleanupProgress, CleanupReport, PlanContext, RevertError,
    RevertOptions, RevertReport,
};
use space_hunter_core::config::ThemeSetting;
use space_hunter_core::scan::{
    CancelToken, ScanError, ScanOptions, ScanProgress, ScanResult, scan,
};
use space_hunter_core::system::{
    Appearance, Relaunch, appearance, is_session_user, now_filetime, open_in_notepad,
    relaunch_elevated, show_in_explorer, utc_offset_minutes,
};
use space_hunter_core::tunable::TunableId;
use space_hunter_core::volume::{
    VolumeEntry, VolumeInfo, free_bytes_of, is_elevated, list_volumes_within,
};

use crate::{args, strings};
use export::Place;
use jobs::{Jobs, Runner, on_a_thread};

pub use cleanup::{Cleanup, Found, Looking, Planned, Setup, stops};
pub use config_file::ConfigFile;
pub use duplicates::{Copies, Groups, can_be_searched};
pub use export::{Ask, Export, OnThisPc, Saved, Step, Subject, Wish};
pub use jobs::{Big, Slot};
pub use preview::{PREVIEW_ROWS, Preview, PreviewRow};
pub use run::{Closing, Outcome, Review, Running, Stage};
pub use search::{Age, Results, Searched, View, Wanted};
pub use settings::{Checked, Revert, RevertStep, Settings};
pub use snapshots::{Compared, Growth, Kept, OnDisk, Saving, Snapshots, WhyNot};
pub use update::{CheckError, FromGitHub, Offer, Update, Updates};

/// Drives that answer at once are shown before the slow ones are waited for.
const FIRST_WAIT: Duration = Duration::from_millis(500);
const LONG_WAIT: Duration = Duration::from_secs(10);
/// Between two looks at a Scan's progress.
const TICK: Duration = Duration::from_millis(100);

type ListVolumes = dyn Fn(Duration) -> Vec<VolumeEntry> + Send + Sync;
type RunScan =
    dyn Fn(&VolumeInfo, &ScanProgress, &CancelToken) -> Result<ScanResult, ScanError> + Send + Sync;

type Restart = dyn Fn(&[String]) -> std::io::Result<Relaunch> + Send + Sync;

type RunRevert = dyn Fn(&TunableId, &VolumeInfo, &RevertOptions) -> Result<RevertReport, RevertError>
    + Send
    + Sync;

type ReadConfig = dyn Fn(&[String]) -> std::io::Result<ConfigFile> + Send + Sync;

type OpenText = dyn Fn(&Path) -> std::io::Result<()> + Send + Sync;

type ReadSetup = dyn Fn(&VolumeInfo) -> std::io::Result<Setup> + Send + Sync;

type RunPlan = dyn Fn(
        &CleanupPlan,
        &VolumeInfo,
        &CleanupProgress,
        &CancelToken,
    ) -> Result<CleanupReport, CleanupError>
    + Send
    + Sync;

type FreeBytes = dyn Fn(&VolumeInfo) -> Option<u64> + Send + Sync;
type ShowInExplorer = dyn Fn(&[u16]) -> std::io::Result<()> + Send + Sync;
/// Minutes that local time is ahead of UTC at a FILETIME.
pub type UtcOffset = fn(i64) -> i32;

/// What the session asks of the computer. Tests bring their own.
pub struct System {
    pub elevated: bool,
    /// How Windows looks right now.
    pub appearance: Arc<dyn Fn() -> Appearance + Send + Sync>,
    pub list: Arc<ListVolumes>,
    pub scan: Arc<RunScan>,
    /// The only thing that reads the user's files.
    pub duplicates: Arc<duplicates::RunSearch>,
    /// Whether this is the account signed in to Windows.
    pub session_user: Arc<dyn Fn() -> bool + Send + Sync>,
    pub restart: Arc<Restart>,
    pub show: Arc<ShowInExplorer>,
    pub setup: Arc<ReadSetup>,
    pub context: Arc<dyn Fn(&VolumeInfo) -> PlanContext + Send + Sync>,
    pub settings: Arc<dyn Fn(&VolumeInfo) -> Settings + Send + Sync>,
    /// Changes a Windows setting back.
    pub revert: Arc<RunRevert>,
    /// The only thing that deletes anything.
    pub clean: Arc<RunPlan>,
    /// In Notepad.
    pub open_text: Arc<OpenText>,
    pub config: Arc<ReadConfig>,
    /// Fails if there is one.
    pub create_config: Arc<dyn Fn() -> std::io::Result<()> + Send + Sync>,
    pub snapshots: Arc<dyn Snapshots + Send + Sync>,
    /// Where exported files go.
    pub place: Arc<dyn Place + Send + Sync>,
    /// The only thing that connects.
    pub updates: Arc<dyn Updates + Send + Sync>,
    /// As FILETIME.
    pub now: Arc<dyn Fn() -> i64 + Send + Sync>,
    /// Free bytes on this Volume; `None` if its drive may be another one now.
    pub free: Arc<FreeBytes>,
    pub utc_offset: UtcOffset,
    pub run: Runner,
}

impl System {
    pub fn real() -> Self {
        System {
            elevated: is_elevated(),
            appearance: Arc::new(appearance),
            list: Arc::new(list_volumes_within),
            scan: Arc::new(|volume, progress, cancel| {
                scan(volume, &ScanOptions::default(), progress, cancel)
            }),
            duplicates: Arc::new(duplicates::read_files),
            session_user: Arc::new(is_session_user),
            restart: Arc::new(relaunch_elevated),
            show: Arc::new(show_in_explorer),
            setup: Arc::new(Setup::read),
            context: Arc::new(cleanup::read_context),
            settings: Arc::new(Settings::read),
            revert: Arc::new(settings::revert),
            clean: Arc::new(run::clean),
            open_text: Arc::new(open_in_notepad),
            config: Arc::new(ConfigFile::read),
            create_config: Arc::new(ConfigFile::create),
            snapshots: Arc::new(OnDisk),
            place: Arc::new(OnThisPc),
            updates: Arc::new(FromGitHub),
            now: Arc::new(now_filetime),
            free: Arc::new(free_bytes_of),
            utc_offset: utc_offset_minutes,
            run: Box::new(on_a_thread),
        }
    }
}

pub struct Session {
    system: System,
    jobs: Jobs,
    volumes: Vec<VolumeEntry>,
    /// When they were asked for, as FILETIME.
    volumes_asked: i64,
    /// Per root; a Volume without one is idle.
    states: HashMap<String, VolumeState>,
    cleanups: HashMap<String, Cleanup>,
    /// Of every scanned Volume.
    growths: HashMap<String, Growth>,
    kept: Option<Result<Kept, String>>,
    searches: HashMap<String, Searched>,
    exports: HashMap<String, Export>,
    update: Update,
    /// The app ends as soon as no file is being written.
    leaving: bool,
    /// Roots to scan next.
    queue: VecDeque<String>,
    /// The list was asked for during a Scan.
    list_later: bool,
    /// The root to scan as soon as its Volume is listed.
    scan_first: Option<String>,
    other_account: bool,
    /// Why there is no restart as administrator, for the user.
    restart_error: Option<String>,
    /// The root to restart with, if the user agrees.
    restart_question: Option<Option<String>>,
    stage: Option<Stage>,
    config_file: Option<Result<Arc<ConfigFile>, String>>,
    ticking: bool,
}

pub enum SessionEvent {
    /// The app runs as administrator now, in another process.
    Restarted,
    /// The user wanted to close the window, and now it can.
    Close,
    /// The settings file was read, and asks for this.
    Theme(ThemeSetting),
}

impl EventEmitter<SessionEvent> for Session {}

#[derive(Clone, Default)]
pub enum VolumeState {
    #[default]
    Idle,
    /// Waits for another Scan to end.
    Queued,
    Scanning {
        progress: Arc<ScanProgress>,
        started: Instant,
    },
    Ready(Arc<Scanned>),
    /// Why, for the user.
    Failed(String),
}

pub struct Scanned {
    pub volume: VolumeInfo,
    /// When its free space was read, as FILETIME. `None` if it is that of the
    /// list of Volumes.
    pub free_read: Option<i64>,
    pub result: Big<ScanResult>,
    /// When the Scan ended, as FILETIME.
    pub taken: i64,
}

pub fn root_of(entry: &VolumeEntry) -> &str {
    match entry {
        VolumeEntry::Ready(v) => &v.root,
        VolumeEntry::NoAnswer { root } => root,
    }
}

impl Session {
    pub fn appearance(&self) -> Appearance {
        (self.system.appearance)()
    }

    pub fn new(system: System, scan_first: Option<String>, cx: &mut Context<Self>) -> Self {
        let mut session = Session {
            system,
            jobs: Jobs::default(),
            volumes: Vec::new(),
            volumes_asked: 0,
            states: HashMap::new(),
            cleanups: HashMap::new(),
            growths: HashMap::new(),
            kept: None,
            searches: HashMap::new(),
            exports: HashMap::new(),
            update: Update::default(),
            leaving: false,
            queue: VecDeque::new(),
            list_later: false,
            scan_first,
            other_account: false,
            restart_error: None,
            restart_question: None,
            stage: None,
            config_file: None,
            ticking: false,
        };
        session.list_volumes(cx);
        if session.elevated() {
            session.check_account(cx);
        }
        session
    }

    /// The Volume that will be scanned once it is found.
    pub fn scan_first(&self) -> Option<&str> {
        self.scan_first.as_deref()
    }

    /// Whether an administrator's password was typed for another account
    /// than the one signed in (R33).
    pub fn other_account(&self) -> bool {
        self.other_account
    }

    /// The account's name may have to come from the network.
    fn check_account(&mut self, cx: &mut Context<Self>) {
        let session_user = self.system.session_user.clone();
        self.start(
            Slot::Account,
            cx,
            move |_| session_user(),
            |session, same, _| session.other_account = same == Some(false),
        );
    }

    pub fn is_restarting(&self) -> bool {
        self.jobs.is_running(&Slot::Restart)
    }

    pub fn restart_error(&self) -> Option<&str> {
        self.restart_error.as_deref()
    }

    /// The user has read it.
    pub fn close_restart_error(&mut self, cx: &mut Context<Self>) {
        self.restart_error = None;
        cx.notify();
    }

    /// Starts the app again as administrator, to scan `root` there. Windows
    /// asks the user; after a no, everything stays as it was. Before that,
    /// the app asks if something is chosen, because that is lost.
    pub fn restart_as_admin(&mut self, root: Option<&str>, cx: &mut Context<Self>) {
        if self.elevated() || self.is_restarting() || self.is_cleaning() {
            return;
        }
        if self.has_choices() {
            self.restart_question = Some(root.map(str::to_string));
            cx.notify();
        } else {
            self.restart_now(root, cx);
        }
    }

    /// The answer to `restart_question`.
    pub fn answer_restart(&mut self, yes: bool, cx: &mut Context<Self>) {
        let question = self.restart_question.take();
        if let (Some(root), true) = (question, yes) {
            self.restart_now(root.as_deref(), cx);
        }
        cx.notify();
    }

    fn restart_now(&mut self, root: Option<&str>, cx: &mut Context<Self>) {
        self.restart_error = None;
        cx.notify();
        let (restart, args) = (self.system.restart.clone(), args::build(root));
        self.start(
            Slot::Restart,
            cx,
            move |_| restart(&args),
            |session, result, cx| match result {
                Some(Ok(Relaunch::Started)) => {
                    if session.may_leave() {
                        cx.emit(SessionEvent::Restarted);
                    }
                }
                Some(Ok(Relaunch::Declined)) | None => {}
                Some(Err(e)) => session.restart_error = Some(strings::restart_failed(&e)),
            },
        );
    }

    pub fn elevated(&self) -> bool {
        self.system.elevated
    }

    pub fn volumes(&self) -> &[VolumeEntry] {
        &self.volumes
    }

    pub fn volume(&self, root: &str) -> Option<&VolumeInfo> {
        self.volumes.iter().find_map(|v| match v {
            VolumeEntry::Ready(v) if v.root == root => Some(v),
            _ => None,
        })
    }

    /// Whether some drives may still answer.
    pub fn is_listing(&self) -> bool {
        self.jobs.is_running(&Slot::Volumes)
    }

    pub fn state(&self, root: &str) -> VolumeState {
        self.states.get(root).cloned().unwrap_or_default()
    }

    pub fn is_scanning(&self) -> bool {
        let mut states = self.states.values();
        states.any(|s| matches!(s, VolumeState::Scanning { .. }))
    }

    /// Looks which drives there are, now or once nothing is scanned.
    pub fn list_volumes(&mut self, cx: &mut Context<Self>) {
        if self.is_scanning() {
            self.list_later = true;
        } else if !self.is_listing() {
            self.list_later = false;
            self.list_within(FIRST_WAIT, cx);
        }
    }

    fn list_within(&mut self, wait: Duration, cx: &mut Context<Self>) {
        let (list, asked) = (self.system.list.clone(), self.now());
        self.start(
            Slot::Volumes,
            cx,
            move |_| list(wait),
            move |session, found, cx| {
                let Some(found) = found else { return };
                let silent = |v: &VolumeEntry| matches!(v, VolumeEntry::NoAnswer { .. });
                let ask_again = wait < LONG_WAIT && found.iter().any(silent);
                session.set_volumes(found, asked);
                let first = session.scan_first.take();
                if let Some(root) = first {
                    if session.volume(&root).is_some() {
                        session.scan(&root, cx);
                    } else if ask_again {
                        session.scan_first = Some(root);
                    }
                }
                if session.config_file.is_none() && !session.is_loading_config() {
                    // The sidebar says if something is wrong with it.
                    session.load_config(cx);
                }
                if ask_again {
                    session.list_within(LONG_WAIT, cx);
                } else if session.list_later {
                    session.list_volumes(cx);
                }
            },
        );
    }

    fn set_volumes(&mut self, mut found: Vec<VolumeEntry>, asked: i64) {
        let busy = |s: &VolumeState| matches!(s, VolumeState::Scanning { .. });
        self.states.retain(|root, state| {
            // A Scan ends by itself when its drive is gone.
            busy(state)
                || match found.iter().find(|v| root_of(v) == root) {
                    Some(VolumeEntry::Ready(now)) => match state {
                        VolumeState::Ready(s) => same_volume(&s.volume, now),
                        _ => true,
                    },
                    // It may answer again.
                    Some(VolumeEntry::NoAnswer { .. }) => true,
                    None => false,
                }
        });
        self.queue.retain(|root| self.states.contains_key(root));
        let mut gone: Vec<String> = self.cleanups.keys().cloned().collect();
        gone.retain(|root| !self.states.contains_key(root));
        for root in gone {
            self.drop_cleanup(&root);
        }
        let mut gone: Vec<String> = self.growths.keys().cloned().collect();
        gone.retain(|root| !self.states.contains_key(root));
        for root in gone {
            self.drop_growth(&root);
        }
        let mut gone: Vec<String> = self.searches.keys().cloned().collect();
        gone.retain(|root| !self.states.contains_key(root));
        for root in gone {
            self.drop_results(&root);
        }
        self.exports
            .retain(|root, e| e.is_writing() || self.states.contains_key(root));
        // A slow list may know less than a Scan that has ended meanwhile.
        for entry in &mut found {
            if let VolumeEntry::Ready(v) = entry
                && let Some(VolumeState::Ready(s)) = self.states.get(&v.root)
                && s.free_read.is_some_and(|read| read > asked)
            {
                v.free_bytes = s.volume.free_bytes;
            }
        }
        (self.volumes, self.volumes_asked) = (found, asked);
        self.drop_old_review();
    }

    /// The list may be hours old, and all pages would say what was free then.
    fn take_free_space(&mut self, scanned: &Scanned) {
        if scanned
            .free_read
            .is_none_or(|read| read < self.volumes_asked)
        {
            return;
        }
        for entry in &mut self.volumes {
            if let VolumeEntry::Ready(v) = entry
                && v.root == scanned.volume.root
                && same_volume(&scanned.volume, v)
            {
                v.free_bytes = scanned.volume.free_bytes;
            }
        }
    }

    /// Scans a Volume once no other Scan runs: two of them are often on one
    /// disk, and would slow each other down.
    pub fn scan(&mut self, root: &str, cx: &mut Context<Self>) {
        self.enqueue(root);
        self.scan_next(cx);
    }

    /// The fixed Volumes without a Scan (R36).
    pub fn left_to_scan(&self) -> Vec<String> {
        let volumes = self.volumes.iter().filter_map(|v| match v {
            VolumeEntry::Ready(v) if v.is_fixed() => Some(v.root.clone()),
            _ => None,
        });
        volumes
            .filter(|root| matches!(self.state(root), VolumeState::Idle | VolumeState::Failed(_)))
            .collect()
    }

    pub fn scan_all(&mut self, cx: &mut Context<Self>) {
        for root in self.left_to_scan() {
            self.enqueue(&root);
        }
        self.scan_next(cx);
    }

    /// Stops this Volume's Scan, or takes it out of the queue.
    pub fn cancel_scan(&mut self, root: &str, cx: &mut Context<Self>) {
        if self.is_busy(root) {
            self.queue.retain(|r| r != root);
            self.jobs.cancel(&Slot::Scan(root.into()));
            self.states.remove(root);
            self.scan_next(cx);
        }
    }

    pub fn cancel_all(&mut self, cx: &mut Context<Self>) {
        self.queue.clear();
        let mut busy: Vec<String> = self.states.keys().cloned().collect();
        busy.retain(|root| self.is_busy(root));
        for root in busy {
            self.cancel_scan(&root, cx);
        }
    }

    pub fn now(&self) -> i64 {
        (self.system.now)()
    }

    pub fn utc_offset(&self) -> UtcOffset {
        self.system.utc_offset
    }

    /// Work for a view. Only the latest one asked for gets to `done`, and
    /// none that broke off.
    pub fn work<T: Send + 'static>(
        &mut self,
        slot: Slot,
        work: impl FnOnce(&CancelToken) -> T + Send + 'static,
        done: impl FnOnce(T, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.start(slot, cx, work, move |_, result, cx| {
            if let Some(result) = result {
                // Whoever asked may want the session again.
                cx.defer(move |cx| done(result, cx));
            }
        });
    }

    pub fn cancel(&mut self, slot: &Slot) {
        self.jobs.cancel(slot);
    }

    /// Opens the folder an entry is in, with the entry selected.
    pub fn show_in_explorer(
        &mut self,
        path: Vec<u16>,
        done: impl FnOnce(std::io::Result<()>, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        let show = self.system.show.clone();
        self.work(Slot::Explorer, move |_| show(&path), done, cx);
    }

    /// How many Scans run or wait.
    pub fn busy_count(&self) -> usize {
        self.states.keys().filter(|r| self.is_busy(r)).count()
    }

    fn is_busy(&self, root: &str) -> bool {
        let state = self.states.get(root);
        matches!(
            state,
            Some(VolumeState::Queued | VolumeState::Scanning { .. })
        )
    }

    fn enqueue(&mut self, root: &str) {
        if self.volume(root).is_some() && !self.is_busy(root) && !self.is_cleaning() {
            self.states.insert(root.into(), VolumeState::Queued);
            self.drop_cleanup(root);
            self.drop_growth(root);
            self.drop_results(root);
            self.drop_export(root);
            self.drop_old_review();
            self.queue.push_back(root.into());
        }
    }

    fn scan_next(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        while !self.is_scanning() {
            let Some(root) = self.queue.pop_front() else {
                if self.list_later {
                    self.list_volumes(cx);
                }
                return;
            };
            match self.volume(&root).cloned() {
                Some(volume) => self.begin_scan(volume, cx),
                None => {
                    self.states.remove(&root);
                }
            }
        }
    }

    fn begin_scan(&mut self, volume: VolumeInfo, cx: &mut Context<Self>) {
        let root = volume.root.clone();
        let progress = Arc::new(ScanProgress::default());
        self.states.insert(
            root.clone(),
            VolumeState::Scanning {
                progress: progress.clone(),
                started: Instant::now(),
            },
        );
        let (scan, now) = (self.system.scan.clone(), self.system.now.clone());
        let free = self.system.free.clone();
        self.start(
            Slot::Scan(root.clone()),
            cx,
            move |cancel| {
                let mut volume = volume;
                // The list of Volumes may be hours old, and Unaccounted Space
                // is worked out from what is free.
                let asked = now();
                let free = free(&volume);
                volume.free_bytes = free.unwrap_or(volume.free_bytes);
                let result = scan(&volume, &progress, cancel)?;
                Ok(Arc::new(Scanned {
                    volume,
                    free_read: free.map(|_| asked),
                    result: Big::new(result),
                    taken: now(),
                }))
            },
            move |session, result, cx| {
                let state = match result {
                    Some(Ok(scanned)) => VolumeState::Ready(scanned),
                    Some(Err(ScanError::Cancelled)) => VolumeState::Idle,
                    Some(Err(e)) => VolumeState::Failed(strings::scan_error(&e)),
                    None => VolumeState::Failed(strings::SCAN_BROKE_OFF.into()),
                };
                let scanned = match &state {
                    VolumeState::Ready(scanned) => Some(scanned.clone()),
                    _ => None,
                };
                session.states.insert(root, state);
                if let Some(scanned) = scanned {
                    session.take_free_space(&scanned);
                    session.save_snapshot(&scanned, cx);
                }
                session.scan_next(cx);
            },
        );
        self.tick(cx);
    }

    /// Draws again ten times a second for as long as a Scan, a cleanup or a
    /// search for Duplicates runs or a file is written or downloaded.
    fn tick(&mut self, cx: &mut Context<Self>) {
        if self.ticking {
            return;
        }
        self.ticking = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let go_on = this.update(cx, |session, cx| {
                    session.ticking = session.is_scanning()
                        || session.is_cleaning()
                        || session.is_comparing()
                        || session.is_exporting()
                        || session.is_loading_update();
                    cx.notify();
                    session.ticking
                });
                if !go_on.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
    }
}

/// Whether a drive letter still stands for what was scanned. The label can
/// be changed and the free space always does.
pub fn same_volume(scanned: &VolumeInfo, now: &VolumeInfo) -> bool {
    scanned.total_bytes == now.total_bytes
        && scanned.file_system == now.file_system
        && scanned.serial == now.serial
}

#[cfg(test)]
pub mod testing;

#[cfg(test)]
mod tests {
    use std::sync::Weak;

    use gpui::TestAppContext;

    use super::testing::{Fake, is_idle, is_ready, is_scanning, no_answer, volume};
    use super::*;

    #[gpui::test]
    fn late_results_are_dropped(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let s = fake.session(cx);
        s.update(cx, |s, cx| s.scan("C:\\", cx));
        let old = fake.take_job();
        s.update(cx, |s, cx| {
            s.cancel_scan("C:\\", cx);
            s.scan("C:\\", cx);
        });
        // The cancelled Scan ends after all, and with a result.
        old();
        cx.run_until_parked();
        s.read_with(cx, |s, _| assert!(is_scanning(s, "C:\\")));
        fake.run_jobs(cx);
        s.read_with(cx, |s, _| assert!(is_ready(s, "C:\\")));
        assert_eq!(fake.scanned(), ["C:\\", "C:\\"]);
    }

    #[gpui::test]
    fn cancel_returns_to_idle(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let s = fake.session(cx);
        s.update(cx, |s, cx| {
            s.scan("C:\\", cx);
            assert!(is_scanning(s, "C:\\"));
            s.cancel_scan("C:\\", cx);
            assert!(is_idle(s, "C:\\") && s.busy_count() == 0);
        });
        fake.run_jobs(cx);
        s.read_with(cx, |s, _| assert!(is_idle(s, "C:\\")));
        // The Scan itself was told as well.
        assert_eq!(fake.cancelled(), ["C:\\"]);
    }

    #[gpui::test]
    fn scan_all_runs_one_at_a_time(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\", "D:\\", "E:\\"]);
        let s = fake.session(cx);
        s.update(cx, |s, cx| s.scan_all(cx));
        for (now, waiting) in [("C:\\", 2), ("D:\\", 1), ("E:\\", 0)] {
            s.read_with(cx, |s, _| {
                assert!(is_scanning(s, now));
                assert_eq!(s.queue.len(), waiting);
            });
            assert_eq!(fake.waiting_jobs(), 1);
            fake.run_one(cx);
        }
        s.read_with(cx, |s, _| {
            assert!(["C:\\", "D:\\", "E:\\"].iter().all(|r| is_ready(s, r)));
            assert!(s.left_to_scan().is_empty());
        });
    }

    #[gpui::test]
    fn scan_all_takes_fixed_volumes_without_a_scan(cx: &mut TestAppContext) {
        use space_hunter_core::volume::VolumeKind;
        let fake = Fake::with(&["C:\\", "D:\\"]);
        let mut stick = volume("E:\\");
        stick.kind = VolumeKind::Removable;
        fake.add(VolumeEntry::Ready(stick));
        let s = fake.session(cx);
        s.update(cx, |s, cx| s.scan("C:\\", cx));
        fake.run_jobs(cx);
        s.read_with(cx, |s, _| assert_eq!(s.left_to_scan(), ["D:\\"]));
    }

    #[gpui::test]
    fn scan_all_goes_on_after_a_failure(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\", "D:\\", "E:\\"]);
        fake.fail("C:\\");
        fake.break_off("D:\\");
        let s = fake.session(cx);
        s.update(cx, |s, cx| s.scan_all(cx));
        fake.run_jobs(cx);
        s.read_with(cx, |s, _| {
            assert!(
                matches!(s.state("C:\\"), VolumeState::Failed(why) if why.contains("unplugged"))
            );
            assert!(matches!(s.state("D:\\"), VolumeState::Failed(_)));
            assert!(is_ready(s, "E:\\"));
        });
    }

    #[gpui::test]
    fn cancel_all_empties_the_queue(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\", "D:\\", "E:\\"]);
        let s = fake.session(cx);
        s.update(cx, |s, cx| {
            s.scan_all(cx);
            s.cancel_all(cx);
            assert_eq!(s.busy_count(), 0);
        });
        fake.run_jobs(cx);
        // Only the first had started, and it was told to stop.
        assert_eq!(fake.scanned(), ["C:\\"]);
        assert_eq!(fake.cancelled(), ["C:\\"]);
        s.read_with(cx, |s, _| assert!(is_idle(s, "D:\\")));
    }

    #[gpui::test]
    fn cancelling_one_starts_the_next(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\", "D:\\", "E:\\"]);
        let s = fake.session(cx);
        s.update(cx, |s, cx| {
            s.scan_all(cx);
            s.cancel_scan("D:\\", cx);
            s.cancel_scan("C:\\", cx);
            assert!(is_scanning(s, "E:\\") && is_idle(s, "C:\\") && is_idle(s, "D:\\"));
        });
    }

    #[gpui::test]
    fn removed_volume_does_not_crash(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\", "D:\\", "E:\\"]);
        let s = fake.session(cx);
        s.update(cx, |s, cx| s.scan("D:\\", cx));
        fake.run_jobs(cx);
        s.update(cx, |s, cx| {
            s.scan("E:\\", cx);
            // The list is not read during a Scan, but right after it.
            s.list_volumes(cx);
            assert!(!s.is_listing());
        });
        fake.remove("D:\\");
        fake.remove("E:\\");
        fake.fail("E:\\");
        fake.run_jobs(cx);
        s.update(cx, |s, cx| {
            assert_eq!(s.volumes().len(), 1);
            assert!(is_idle(s, "D:\\") && is_idle(s, "E:\\"));
            s.scan("E:\\", cx);
            s.cancel_scan("E:\\", cx);
            assert_eq!(s.busy_count(), 0);
        });
        assert_eq!(fake.waiting_jobs(), 0);
    }

    #[gpui::test]
    fn another_stick_with_the_same_letter_is_not_the_scanned_one(cx: &mut TestAppContext) {
        let fake = Fake::with(&["E:\\"]);
        let s = fake.session(cx);
        s.update(cx, |s, cx| s.scan("E:\\", cx));
        fake.run_jobs(cx);
        s.update(cx, |s, cx| s.list_volumes(cx));
        fake.run_jobs(cx);
        s.read_with(cx, |s, _| assert!(is_ready(s, "E:\\")));

        fake.remove("E:\\");
        let mut other = volume("E:\\");
        other.total_bytes += 1;
        fake.add(VolumeEntry::Ready(other));
        s.update(cx, |s, cx| s.list_volumes(cx));
        fake.run_jobs(cx);
        s.read_with(cx, |s, _| assert!(is_idle(s, "E:\\")));
    }

    #[gpui::test]
    fn not_answering_volume_is_listed_as_such(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        fake.add(no_answer("Z:\\"));
        let s = cx.update(|cx| fake.new_session(cx));
        fake.run_one(cx);
        s.update(cx, |s, cx| {
            // The others can be used while it is asked again.
            assert_eq!(s.volumes().len(), 2);
            assert!(s.is_listing());
            s.scan("Z:\\", cx);
            assert!(is_idle(s, "Z:\\"));
            s.scan("C:\\", cx);
            assert!(is_scanning(s, "C:\\"));
        });
        fake.run_jobs(cx);
        s.read_with(cx, |s, _| {
            assert!(!s.is_listing());
            assert_eq!(root_of(&s.volumes()[1]), "Z:\\");
            assert!(is_ready(s, "C:\\"));
        });
        assert_eq!(fake.waits(), [FIRST_WAIT, LONG_WAIT]);
    }

    #[gpui::test]
    fn scans_what_the_command_line_names(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\", "D:\\"]);
        fake.add(no_answer("Z:\\"));
        let s = cx.update(|cx| fake.session_for(Some("D:\\"), cx));
        fake.run_jobs(cx);
        s.read_with(cx, |s, _| {
            assert!(is_ready(s, "D:\\") && is_idle(s, "C:\\"));
            assert_eq!(s.scan_first(), None);
        });
        // One that is not there, or does not answer, is given up on.
        for root in ["X:\\", "Z:\\"] {
            let s = cx.update(|cx| fake.session_for(Some(root), cx));
            fake.run_one(cx);
            s.read_with(cx, |s, _| assert_eq!(s.scan_first(), Some(root)));
            fake.run_jobs(cx);
            s.read_with(cx, |s, _| {
                assert!(s.scan_first().is_none() && s.busy_count() == 0);
            });
        }
        assert_eq!(fake.scanned(), ["D:\\"]);
    }

    #[gpui::test]
    fn restart_ends_this_one_only_once_started(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let s = fake.session(cx);
        let ended = std::rc::Rc::new(std::cell::Cell::new(false));
        let end = ended.clone();
        let _watch = cx.update(|cx| {
            cx.subscribe(&s, move |_, event, _| match event {
                SessionEvent::Restarted => end.set(true),
                SessionEvent::Theme(_) | SessionEvent::Close => {}
            })
        });
        let try_it = |answer, cx: &mut TestAppContext| {
            fake.answer_restart(answer);
            s.update(cx, |s, cx| {
                s.restart_as_admin(Some("C:\\"), cx);
                assert!(s.is_restarting());
                // A second click asks nothing.
                s.restart_as_admin(None, cx);
            });
            assert_eq!(fake.waiting_jobs(), 1);
            assert!(!ended.get());
            fake.run_jobs(cx);
            s.read_with(cx, |s, _| {
                assert!(!s.is_restarting());
                (ended.get(), s.restart_error().map(str::to_string))
            })
        };
        assert_eq!(try_it(Ok(Relaunch::Declined), cx), (false, None));
        let (over, why) = try_it(Err("no such path"), cx);
        assert!(!over && why.unwrap().contains("no such path"));
        assert_eq!(try_it(Ok(Relaunch::Started), cx), (true, None));
        assert_eq!(fake.restarts(), vec![["--scan", "C:\\"]; 3]);
    }

    #[gpui::test]
    fn another_account_is_noticed_only_as_admin(cx: &mut TestAppContext) {
        for (elevated, signed_in, other) in [
            (true, false, true),
            (true, true, false),
            (false, false, false),
        ] {
            let fake = Fake::with(&["C:\\"]);
            fake.run_as(elevated, signed_in);
            let s = fake.session(cx);
            s.update(cx, |s, cx| {
                assert_eq!(s.other_account(), other);
                s.restart_as_admin(None, cx);
                assert_eq!(s.is_restarting(), !elevated);
            });
        }
    }

    #[gpui::test]
    fn draws_only_while_a_scan_runs(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let s = fake.session(cx);
        let drawn = std::rc::Rc::new(std::cell::Cell::new(0));
        let count = drawn.clone();
        let _watch = cx.update(|cx| cx.observe(&s, move |_, _| count.set(count.get() + 1)));
        let ticks = |cx: &mut TestAppContext| {
            drawn.set(0);
            for _ in 0..10 {
                cx.executor().advance_clock(TICK);
                cx.run_until_parked();
            }
            drawn.get()
        };
        assert_eq!(ticks(cx), 0);
        s.update(cx, |s, cx| s.scan("C:\\", cx));
        assert_eq!(ticks(cx), 10);
        fake.run_jobs(cx);
        ticks(cx);
        assert_eq!(ticks(cx), 0);
    }

    #[test]
    fn big_things_are_freed_elsewhere() {
        struct Tell(std::sync::mpsc::Sender<std::thread::ThreadId>);
        impl Drop for Tell {
            fn drop(&mut self) {
                let _ = self.0.send(std::thread::current().id());
            }
        }
        let (tx, rx) = std::sync::mpsc::channel();
        drop(Big::new(Tell(tx)));
        assert_ne!(rx.recv().unwrap(), std::thread::current().id());
    }

    #[gpui::test]
    fn the_newest_free_space_wins(cx: &mut TestAppContext) {
        const C: &str = "C:\\";
        let fake = Fake::with(&[C]);
        let s = fake.session(cx);
        fake.run_jobs(cx);
        let free = |cx: &TestAppContext| s.read_with(cx, |s, _| s.volume(C).unwrap().free_bytes);
        assert_eq!(free(cx), 250 << 20);
        // Hours later a Scan asks again, and the pages say what it says.
        fake.wait(1);
        fake.set_free(100 << 20);
        s.update(cx, |s, cx| s.scan(C, cx));
        fake.run_jobs(cx);
        assert_eq!(free(cx), 100 << 20);
        // Something was freed since.
        fake.wait(1);
        fake.list_free(300 << 20);
        s.update(cx, |s, cx| s.list_volumes(cx));
        fake.run_jobs(cx);
        assert_eq!(free(cx), 300 << 20);
        // A list from before the Scan comes after it.
        s.update(cx, |s, cx| s.list_volumes(cx));
        let slow = fake.take_job();
        fake.wait(1);
        s.update(cx, |s, cx| s.scan(C, cx));
        fake.run_jobs(cx);
        assert_eq!(free(cx), 100 << 20);
        slow();
        cx.run_until_parked();
        assert_eq!(free(cx), 100 << 20);
    }

    #[gpui::test]
    fn another_drive_keeps_its_free_space_for_itself(cx: &mut TestAppContext) {
        const E: &str = "E:\\";
        let stick = |serial, free_bytes| VolumeInfo {
            serial: Some(serial),
            free_bytes,
            ..testing::volume(E)
        };
        let fake = Fake::default();
        fake.add(VolumeEntry::Ready(stick(1, 200 << 20)));
        let s = fake.session(cx);
        fake.run_jobs(cx);
        let free = |cx: &TestAppContext| s.read_with(cx, |s, _| s.volume(E).unwrap().free_bytes);
        // The same one says what is free now.
        fake.wait(1);
        fake.set_free(150 << 20);
        s.update(cx, |s, cx| s.scan(E, cx));
        fake.run_jobs(cx);
        assert_eq!(free(cx), 150 << 20);
        // Another one is there now, and the list doesn't know yet.
        fake.wait(1);
        fake.remove(E);
        fake.add(VolumeEntry::Ready(stick(2, 50 << 20)));
        fake.set_free(50 << 20);
        s.update(cx, |s, cx| s.scan(E, cx));
        fake.run_jobs(cx);
        assert_eq!(free(cx), 150 << 20);
        s.update(cx, |s, cx| s.list_volumes(cx));
        fake.run_jobs(cx);
        assert_eq!(free(cx), 50 << 20);
    }

    #[gpui::test]
    fn free_space_is_asked_for_after_a_cleanup(cx: &mut TestAppContext) {
        const C: &str = "C:\\";
        let fake = Fake::with(&[C]);
        let s = fake.session(cx);
        fake.run_jobs(cx);
        s.update(cx, |s, cx| s.scan(C, cx));
        fake.run_jobs(cx);
        let state = s.read_with(cx, |s, _| s.state(C));
        let VolumeState::Ready(scanned) = state else {
            panic!("no Scan");
        };
        s.update(cx, |s, cx| s.open_cleanup(&scanned, cx));
        fake.run_jobs(cx);
        let tree = &scanned.result.tree;
        let file = tree.children(tree.root()).next().unwrap();
        s.update(cx, |s, cx| s.set_picked(&scanned, file, true, cx));
        fake.run_jobs(cx);
        s.update(cx, |s, cx| s.review(&scanned, cx));
        fake.run_jobs(cx);
        s.update(cx, |s, cx| {
            s.run_reviewed(cx);
            // Before anything was deleted.
            s.list_volumes(cx);
        });
        assert_eq!(fake.waiting_jobs(), 2);
        fake.run_one(cx);
        // That list is made now, but another one has to follow.
        fake.run_one(cx);
        assert!(s.read_with(cx, |s, _| s.is_listing()));
        fake.list_free(300 << 20);
        fake.run_jobs(cx);
        let free = s.read_with(cx, |s, _| s.volume(C).unwrap().free_bytes);
        assert_eq!(free, 300 << 20);
    }

    #[gpui::test]
    fn scan_again_frees_the_old_tree_first(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        let s = fake.session(cx);
        s.update(cx, |s, cx| s.scan("C:\\", cx));
        fake.run_jobs(cx);
        let old: Weak<Scanned> = s.read_with(cx, |s, _| match s.state("C:\\") {
            VolumeState::Ready(r) => Arc::downgrade(&r),
            _ => panic!("not scanned"),
        });
        s.update(cx, |s, cx| s.scan("C:\\", cx));
        assert!(old.upgrade().is_none());
    }
}
