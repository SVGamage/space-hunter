//! A computer that does what a test says.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{App, AppContext, Entity, TestAppContext};
use space_hunter_core::cleanup::{
    CleanupError, CleanupPlan, CleanupReport, Environment, ItemReport, ItemStatus, PlanContext,
    PlanItem, RecycleCapacity, RevertError, RevertReport, UserProfile,
};
use space_hunter_core::config::{CONFIG_TEMPLATE, parse_config};
use space_hunter_core::duplicates::{self, Contents, FileId, Part, Unread};
use space_hunter_core::export::{PlaceError, Separator, Target};
use space_hunter_core::scan::{Breakdown, CancelToken, ScanError, ScanMethod, ScanResult};
use space_hunter_core::snapshot::{
    Deleted, SaveError, Saved, Snapshot, SnapshotError, SnapshotInfo,
};
use space_hunter_core::system::{Appearance, Relaunch};
use space_hunter_core::tree::{NodeFlags, Sizes, Tree, TreeBuilder};
use space_hunter_core::tunable::revert::RevertStore;
use space_hunter_core::tunable::{
    BinFacts, Fact, Facts, HibernationFacts, ShadowFacts, VolumeFacts,
};
use space_hunter_core::update::web::WebError;
use space_hunter_core::update::{
    CannotUpdate, Machine as Processor, Notice, Offered, PrepareError, SwapError, Version,
};
use space_hunter_core::volume::{VolumeEntry, VolumeInfo, VolumeKind};

use super::export::{Place, Unfinished};
use super::update::{CheckError, Downloaded, Updates};
use super::{
    ConfigFile, Session, Settings, Setup, Snapshots, System, VolumeState, root_of, same_volume,
};

/// What a run comes to.
pub type MakeReport = fn(&CleanupPlan) -> Result<CleanupReport, CleanupError>;

type MakeSettings = fn() -> Settings;

type Work = Box<dyn FnOnce() + Send>;

/// With its name.
type Job = (String, Work);

#[derive(Default)]
struct Machine {
    volumes: Vec<VolumeEntry>,
    fail: Vec<String>,
    break_off: Vec<String>,
    waits: Vec<Duration>,
    scanned: Vec<String>,
    cancelled: Vec<String>,
    /// Roots with a search for Duplicates, and how many were stopped.
    compared: Vec<String>,
    stopped_comparing: usize,
    appearance: Appearance,
    elevated: bool,
    other_account: bool,
    restarts: Vec<Vec<String>>,
    restart: Option<Result<Relaunch, &'static str>>,
    shown: Vec<String>,
    tree: Option<fn(&str) -> Tree>,
    result: Option<fn(&str) -> ScanResult>,
    config: String,
    running: Vec<String>,
    bin: Option<RecycleCapacity>,
    /// The items of each run, `!` before a confirmed one.
    runs: Vec<Vec<String>>,
    report: Option<MakeReport>,
    stopped: bool,
    logs: Vec<PathBuf>,
    settings: Option<MakeSettings>,
    /// What each revert was allowed to do.
    reverts: Vec<String>,
    revert_answers: VecDeque<Result<RevertReport, RevertError>>,
    /// With what is in the file; `None` if it can't be read.
    snapshots: Vec<(Saved, Option<Vec<u8>>)>,
    /// How long ago the computer was started, in FILETIME ticks.
    clock: i64,
    /// What each Volume has free when a Scan asks.
    free: Option<u64>,
    /// Files that were exported.
    files: Vec<(PathBuf, Vec<u8>)>,
    /// What is in the way of the next ones.
    place_errors: VecDeque<PlaceError>,
    /// Files that are not complete, and all there ever were.
    unfinished: (usize, usize),
    /// The version of the newest release.
    release: Option<String>,
    check_error: Option<CheckError>,
    load_error: Option<PrepareError>,
    swap_error: Option<SwapError>,
    /// What was done for an update.
    update_steps: Vec<String>,
}

/// Files whose names begin with the same letter are the same. `linked` in a
/// name means that the file has another path.
struct ByName(HashMap<Vec<u16>, u64>);

impl Contents for ByName {
    fn read(
        &self,
        path: &[u16],
        _: Part,
        each: &mut dyn FnMut(&[u8]) -> ControlFlow<()>,
    ) -> Result<duplicates::Facts, Unread> {
        let text = String::from_utf16_lossy(path);
        let name = text.rsplit('\\').next().unwrap();
        let _ = each(&name.as_bytes()[..1]);
        Ok(duplicates::Facts {
            file: FileId {
                volume: 1,
                id: path.iter().fold(0, |id, &u| id * 31 + u128::from(u)) % (1 << 100),
            },
            logical: self.0[path],
            links: 1 + u32::from(name.contains("linked")),
            more_streams: false,
        })
    }
}

/// Has one release, and downloads it at once.
struct NoGitHub(Arc<Mutex<Machine>>);

impl Updates for NoGitHub {
    fn newest(&self, _: &CancelToken) -> Result<Notice, CheckError> {
        let mut m = self.0.lock().unwrap();
        m.update_steps.push("check".into());
        if let Some(e) = m.check_error.take() {
            return Err(e);
        }
        let version = m.release.as_ref();
        let version = version.ok_or(CheckError::Web(WebError::NotFound))?;
        Ok(Notice {
            version: Version::parse(version).unwrap(),
            date: "2027-01-15".into(),
            files: vec![Offered {
                machine: Processor::of_this_app(),
                size: 20_000_000,
                sha256: [1; 32],
            }],
            notes: "New:\n\n- *Something* is `new`.\n".repeat(20),
        })
    }

    fn possible(&self, _: u64) -> Result<(), CannotUpdate> {
        let m = self.0.lock().unwrap();
        match m.fail.iter().any(|f| f == "possible") {
            true => Err(CannotUpdate::NoRight {
                folder: r"C:\Program Files\x".into(),
            }),
            false => Ok(()),
        }
    }

    fn download(
        &self,
        version: &Version,
        file: &Offered,
        done: &AtomicU64,
        cancel: &CancelToken,
    ) -> Result<Box<dyn Downloaded>, PrepareError> {
        let mut m = self.0.lock().unwrap();
        m.update_steps.push(format!("download {version}"));
        if cancel.is_cancelled() {
            return Err(PrepareError::Web(WebError::Cancelled));
        }
        if let Some(e) = m.load_error.take() {
            return Err(e);
        }
        done.store(file.size, Ordering::Relaxed);
        m.unfinished.0 += 1;
        m.unfinished.1 += 1;
        Ok(Box::new(NewVersion(self.0.clone())))
    }
}

struct NewVersion(Arc<Mutex<Machine>>);

impl Downloaded for NewVersion {
    fn put_in_place(self: Box<Self>) -> Result<(), SwapError> {
        let mut m = self.0.lock().unwrap();
        m.update_steps.push("replace".into());
        m.swap_error.take().map_or(Ok(()), Err)
    }
}

impl Drop for NewVersion {
    fn drop(&mut self) {
        self.0.lock().unwrap().unfinished.0 -= 1;
    }
}

/// Keeps exported files in memory. Folders named `synced` are synced.
struct OnNoDisk(Arc<Mutex<Machine>>);

impl Place for OnNoDisk {
    fn separator(&self) -> Separator {
        Separator::Semicolon
    }

    fn is_synced(&self, file: &Path) -> bool {
        file.parent().is_some_and(|f| f.ends_with("synced"))
    }

    fn create(
        &self,
        target: &Target,
        _: u64,
        elevated: bool,
    ) -> Result<Box<dyn Unfinished>, PlaceError> {
        let mut m = self.0.lock().unwrap();
        assert_eq!(elevated, m.elevated);
        if let Some(e) = m.place_errors.pop_front() {
            return Err(e);
        }
        m.unfinished.0 += 1;
        m.unfinished.1 += 1;
        Ok(Box::new(InTheMaking {
            machine: self.0.clone(),
            target: target.clone(),
            bytes: Vec::new(),
        }))
    }
}

struct InTheMaking {
    machine: Arc<Mutex<Machine>>,
    target: Target,
    bytes: Vec<u8>,
}

impl std::io::Write for InTheMaking {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Unfinished for InTheMaking {
    fn allow_replacing(&mut self) {
        self.target.replace = true;
    }

    fn finish(&mut self) -> Result<PathBuf, PlaceError> {
        let mut m = self.machine.lock().unwrap();
        if let Some(e) = m.place_errors.pop_front() {
            return Err(e);
        }
        let there = m.files.iter().any(|(f, _)| *f == self.target.file);
        if there && !self.target.replace {
            return Err(PlaceError::Exists);
        }
        m.files.retain(|(f, _)| *f != self.target.file);
        m.files.push((self.target.file.clone(), self.bytes.clone()));
        Ok(self.target.file.clone())
    }
}

impl Drop for InTheMaking {
    fn drop(&mut self) {
        self.machine.lock().unwrap().unfinished.0 -= 1;
    }
}

impl Machine {
    fn save(&mut self, snapshot: &Snapshot) {
        let mut bytes = Vec::new();
        snapshot.write(&mut bytes).unwrap();
        let saved = Saved {
            file: format!("{}.snapshot", self.snapshots.len()).into(),
            bytes: bytes.len() as u64,
            info: snapshot.info.clone(),
        };
        self.snapshots.push((saved, Some(bytes)));
        self.snapshots
            .sort_by_key(|(s, _)| std::cmp::Reverse(s.info.taken));
    }
}

/// The Snapshots of the computer. It never thins them.
struct InMemory(Arc<Mutex<Machine>>);

impl Snapshots for InMemory {
    fn list(&self) -> std::io::Result<Vec<Saved>> {
        let m = self.0.lock().unwrap();
        if m.fail.iter().any(|f| f == "list") {
            return Err(std::io::Error::other("the folder is a link"));
        }
        Ok(m.snapshots.iter().map(|(s, _)| s.clone()).collect())
    }

    fn load(&self, saved: &Saved) -> Result<Snapshot, SnapshotError> {
        let m = self.0.lock().unwrap();
        let found = m.snapshots.iter().find(|(s, _)| s == saved);
        let bytes = found.and_then(|(_, bytes)| bytes.as_ref());
        Snapshot::read(bytes.ok_or(SnapshotError::Damaged)?)
    }

    fn save(&self, snapshot: &Snapshot) -> Result<(), SaveError> {
        let mut m = self.0.lock().unwrap();
        if m.fail.iter().any(|f| f == "save") {
            return Err(SaveError::LittleSpace);
        }
        m.save(snapshot);
        Ok(())
    }

    fn delete_all(&self) -> std::io::Result<Deleted> {
        let mut m = self.0.lock().unwrap();
        let bytes = m.snapshots.iter().map(|(s, _)| s.bytes).sum();
        let failed = usize::from(m.fail.iter().any(|f| f == "delete"));
        let files = m.snapshots.drain(failed..).count();
        Ok(Deleted {
            files,
            bytes,
            failed,
        })
    }
}

/// Jobs wait until the test runs them, one after the other.
#[derive(Clone, Default)]
pub struct Fake {
    machine: Arc<Mutex<Machine>>,
    jobs: Rc<RefCell<VecDeque<Job>>>,
}

pub fn volume(root: &str) -> VolumeInfo {
    VolumeInfo {
        root: root.into(),
        label: "Data".into(),
        file_system: "NTFS".into(),
        total_bytes: 1000 << 20,
        free_bytes: 250 << 20,
        bytes_per_cluster: 4096,
        kind: VolumeKind::Fixed,
        serial: None,
    }
}

/// A Volume that Snapshots are made of.
pub fn numbered(root: &str) -> VolumeInfo {
    VolumeInfo {
        serial: Some(root.bytes().map(u32::from).sum()),
        ..volume(root)
    }
}

pub fn no_answer(root: &str) -> VolumeEntry {
    VolumeEntry::NoAnswer { root: root.into() }
}

impl Fake {
    pub fn with(roots: &[&str]) -> Self {
        let fake = Fake::default();
        for root in roots {
            fake.add(VolumeEntry::Ready(volume(root)));
        }
        fake
    }

    pub fn add(&self, v: VolumeEntry) {
        self.machine.lock().unwrap().volumes.push(v);
    }

    pub fn snapshots(&self) -> Vec<Saved> {
        let m = self.machine.lock().unwrap();
        m.snapshots.iter().map(|(s, _)| s.clone()).collect()
    }

    /// Saves one of the Volume with this root, so many ticks from now.
    pub fn add_snapshot(&self, root: &str, when: i64, tree: impl Fn(&str) -> Tree) {
        self.add_snapshot_of(result(tree(root)), root, when);
    }

    pub fn add_snapshot_of(&self, scan: ScanResult, root: &str, when: i64) {
        let mut m = self.machine.lock().unwrap();
        let taken = NOW + m.clock + when;
        let info = SnapshotInfo::of(&numbered(root), &scan, taken).unwrap();
        m.save(&Snapshot::of(&scan.tree, info));
    }

    /// The same of a time when so much of the Volume was used.
    pub fn add_snapshot_with(&self, root: &str, when: i64, used: u64, tree: impl Fn(&str) -> Tree) {
        let scan = result(tree(root));
        let mut m = self.machine.lock().unwrap();
        let taken = NOW + m.clock + when;
        let mut info = SnapshotInfo::of(&numbered(root), &scan, taken).unwrap();
        info.used_bytes = used;
        m.save(&Snapshot::of(&scan.tree, info));
    }

    /// The file gets damaged. 0 is the newest.
    pub fn lose_snapshot(&self, at: usize) {
        self.machine.lock().unwrap().snapshots[at].1 = None;
    }

    /// So many ticks go by.
    pub fn wait(&self, ticks: i64) {
        self.machine.lock().unwrap().clock += ticks;
    }

    /// From now on this is free, but nobody has listed the Volumes again.
    pub fn set_free(&self, bytes: u64) {
        self.machine.lock().unwrap().free = Some(bytes);
    }

    /// The list of Volumes says so too, once it is asked.
    pub fn list_free(&self, bytes: u64) {
        let mut m = self.machine.lock().unwrap();
        for volume in &mut m.volumes {
            if let VolumeEntry::Ready(volume) = volume {
                volume.free_bytes = bytes;
            }
        }
    }

    pub fn remove(&self, root: &str) {
        let volumes = &mut self.machine.lock().unwrap().volumes;
        volumes.retain(|v| root_of(v) != root);
    }

    pub fn fail(&self, root: &str) {
        self.machine.lock().unwrap().fail.push(root.into());
    }

    /// Its Scan ends without a result.
    pub fn break_off(&self, root: &str) {
        self.machine.lock().unwrap().break_off.push(root.into());
    }

    pub fn waits(&self) -> Vec<Duration> {
        self.machine.lock().unwrap().waits.clone()
    }

    pub fn scanned(&self) -> Vec<String> {
        self.machine.lock().unwrap().scanned.clone()
    }

    pub fn cancelled(&self) -> Vec<String> {
        self.machine.lock().unwrap().cancelled.clone()
    }

    /// Where files were read.
    pub fn compared(&self) -> Vec<String> {
        self.machine.lock().unwrap().compared.clone()
    }

    pub fn stopped_comparing(&self) -> usize {
        self.machine.lock().unwrap().stopped_comparing
    }

    pub fn run_as(&self, elevated: bool, signed_in: bool) {
        let mut m = self.machine.lock().unwrap();
        (m.elevated, m.other_account) = (elevated, !signed_in);
    }

    pub fn answer_restart(&self, answer: Result<Relaunch, &'static str>) {
        self.machine.lock().unwrap().restart = Some(answer);
    }

    /// What a Scan finds, in place of the usual tree.
    pub fn set_tree(&self, tree: fn(&str) -> Tree) {
        self.machine.lock().unwrap().tree = Some(tree);
    }

    /// The whole of what a Scan gives, in place of the usual.
    pub fn set_result(&self, result: fn(&str) -> ScanResult) {
        self.machine.lock().unwrap().result = Some(result);
    }

    /// The text of `space-hunter.toml`.
    pub fn set_config(&self, text: &str) {
        self.machine.lock().unwrap().config = text.into();
    }

    pub fn config(&self) -> String {
        self.machine.lock().unwrap().config.clone()
    }

    pub fn set_appearance(&self, appearance: Appearance) {
        self.machine.lock().unwrap().appearance = appearance;
    }

    pub fn set_running(&self, apps: &[&str]) {
        self.machine.lock().unwrap().running = apps.iter().map(|a| a.to_string()).collect();
    }

    /// What the Recycle Bin can take; a lot if not set.
    pub fn set_bin(&self, bin: RecycleCapacity) {
        self.machine.lock().unwrap().bin = Some(bin);
    }

    /// Every run cleans all of its items, and frees 1 MiB with each, if not
    /// set.
    pub fn set_report(&self, report: MakeReport) {
        self.machine.lock().unwrap().report = Some(report);
    }

    /// Comes up at the next step of putting a file in its place.
    pub fn fail_place(&self, error: PlaceError) {
        self.machine.lock().unwrap().place_errors.push_back(error);
    }

    pub fn add_file(&self, path: &str) {
        let file = (path.into(), b"old".to_vec());
        self.machine.lock().unwrap().files.push(file);
    }

    /// Exported files with what is in them.
    pub fn files(&self) -> Vec<(String, String)> {
        let m = self.machine.lock().unwrap();
        let file = |(path, bytes): &(PathBuf, Vec<u8>)| {
            let text = String::from_utf8(bytes.clone()).unwrap();
            (path.display().to_string(), text)
        };
        m.files.iter().map(file).collect()
    }

    /// Files that are not complete, and how many were begun.
    pub fn unfinished(&self) -> (usize, usize) {
        self.machine.lock().unwrap().unfinished
    }

    /// The newest release on GitHub.
    pub fn release(&self, version: &str) {
        self.machine.lock().unwrap().release = Some(version.into());
    }

    pub fn fail_check(&self, error: CheckError) {
        self.machine.lock().unwrap().check_error = Some(error);
    }

    /// Of the next download.
    pub fn fail_update(&self, error: PrepareError) {
        self.machine.lock().unwrap().load_error = Some(error);
    }

    /// When the next one is put in place.
    pub fn fail_swap(&self, error: SwapError) {
        self.machine.lock().unwrap().swap_error = Some(error);
    }

    pub fn update_steps(&self) -> Vec<String> {
        self.machine.lock().unwrap().update_steps.clone()
    }

    pub fn runs(&self) -> Vec<Vec<String>> {
        self.machine.lock().unwrap().runs.clone()
    }

    /// Runs all jobs but the ones whose name begins with this. The result
    /// puts those back.
    pub fn hold_jobs(&self, name: &str, cx: &mut TestAppContext) -> impl FnOnce() + use<> {
        let mut held = VecDeque::new();
        cx.run_until_parked();
        loop {
            let job = self.jobs.borrow_mut().pop_front();
            let Some(job) = job else { break };
            if job.0.starts_with(name) {
                held.push_back(job);
            } else {
                job.1();
                cx.run_until_parked();
            }
        }
        let jobs = self.jobs.clone();
        move || jobs.borrow_mut().extend(held)
    }

    /// The jobs break off.
    pub fn drop_jobs(&self) {
        self.jobs.borrow_mut().clear();
    }

    /// Whether the last run was told to stop before it began.
    pub fn was_stopped(&self) -> bool {
        self.machine.lock().unwrap().stopped
    }

    pub fn logs(&self) -> Vec<PathBuf> {
        self.machine.lock().unwrap().logs.clone()
    }

    /// None, if not set.
    pub fn set_settings(&self, settings: MakeSettings) {
        self.machine.lock().unwrap().settings = Some(settings);
    }

    /// What the next revert comes to.
    pub fn answer_revert(&self, answer: Result<RevertReport, RevertError>) {
        self.machine
            .lock()
            .unwrap()
            .revert_answers
            .push_back(answer);
    }

    pub fn reverts(&self) -> Vec<String> {
        self.machine.lock().unwrap().reverts.clone()
    }

    /// What was shown in File Explorer.
    pub fn shown(&self) -> Vec<String> {
        self.machine.lock().unwrap().shown.clone()
    }

    /// The arguments of each restart.
    pub fn restarts(&self) -> Vec<Vec<String>> {
        self.machine.lock().unwrap().restarts.clone()
    }

    pub fn new_session(&self, cx: &mut App) -> Entity<Session> {
        self.session_for(None, cx)
    }

    /// One started with a Volume to scan.
    pub fn session_for(&self, first: Option<&str>, cx: &mut App) -> Entity<Session> {
        let first = first.map(str::to_string);
        let (account, restart) = (self.machine.clone(), self.machine.clone());
        let show = self.machine.clone();
        let (setup, context) = (self.machine.clone(), self.machine.clone());
        let (clean, open_text) = (self.machine.clone(), self.machine.clone());
        let (settings, revert) = (self.machine.clone(), self.machine.clone());
        let (config, create) = (self.machine.clone(), self.machine.clone());
        let (list, clock) = (self.machine.clone(), self.machine.clone());
        let (scan, looks) = (self.machine.clone(), self.machine.clone());
        let (compare, free) = (self.machine.clone(), self.machine.clone());
        let (jobs, broken) = (self.jobs.clone(), self.machine.clone());
        let system = System {
            elevated: self.machine.lock().unwrap().elevated,
            appearance: Arc::new(move || looks.lock().unwrap().appearance),
            list: Arc::new(move |wait| {
                let mut m = list.lock().unwrap();
                m.waits.push(wait);
                m.volumes.clone()
            }),
            scan: Arc::new(move |volume, _, cancel| {
                let mut m = scan.lock().unwrap();
                m.scanned.push(volume.root.clone());
                if cancel.is_cancelled() {
                    m.cancelled.push(volume.root.clone());
                }
                if m.fail.contains(&volume.root) {
                    return Err(ScanError::Io(std::io::Error::other("unplugged")));
                }
                if let Some(result) = m.result {
                    return Ok(result(&volume.root));
                }
                let tree = m.tree.unwrap_or(|root| tree_of(root, 0));
                Ok(result(tree(&volume.root)))
            }),
            duplicates: Arc::new(move |tree, from, volume, progress, cancel| {
                let mut m = compare.lock().unwrap();
                m.compared.push(volume.root.clone());
                m.stopped_comparing += usize::from(cancel.is_cancelled());
                if m.fail.iter().any(|f| f == "compare") {
                    return Err(std::io::Error::other("cloud files look like others"));
                }
                let (mut files, mut left) = (HashMap::new(), vec![tree.root()]);
                while let Some(at) = left.pop() {
                    files.insert(tree.path_utf16(at), tree.sizes(at).logical);
                    left.extend(tree.children(at));
                }
                let files = ByName(files);
                Ok(duplicates::search(tree, from, &files, 1, progress, cancel))
            }),
            session_user: Arc::new(move || !account.lock().unwrap().other_account),
            restart: Arc::new(move |args| {
                let mut m = restart.lock().unwrap();
                m.restarts.push(args.to_vec());
                m.restart.unwrap().map_err(std::io::Error::other)
            }),
            show: Arc::new(move |path| {
                let mut m = show.lock().unwrap();
                m.shown.push(String::from_utf16(path).unwrap());
                if m.fail.iter().any(|f| f == "explorer") {
                    return Err(std::io::Error::other("it is gone"));
                }
                Ok(())
            }),
            setup: Arc::new(move |_| {
                let m = setup.lock().unwrap();
                if m.fail.iter().any(|f| f == "setup") {
                    return Err(std::io::Error::other("no config folder"));
                }
                let env = environment();
                let config = parse_config(&m.config, &env);
                Ok(Setup::new(env, config))
            }),
            context: Arc::new(move |_| {
                let m = context.lock().unwrap();
                PlanContext {
                    elevated: m.elevated,
                    running: m.running.clone(),
                    recycle: m.bin.unwrap_or(RecycleCapacity::Free(1 << 40)),
                }
            }),
            settings: Arc::new(move |_| {
                let make = settings.lock().unwrap().settings;
                make.map_or_else(
                    || Settings {
                        states: Vec::new(),
                        facts: facts(),
                        reverts: Ok(RevertStore::default()),
                    },
                    |make| make(),
                )
            }),
            revert: Arc::new(move |id, _, how| {
                let mut m = revert.lock().unwrap();
                let (force, accepted) = (how.even_if_changed, &how.accepted);
                m.reverts.push(format!("{id} {force} {accepted:?}"));
                m.revert_answers.pop_front().unwrap()
            }),
            clean: Arc::new(move |plan, _, _, cancel| {
                let mut m = clean.lock().unwrap();
                let name = |i: &PlanItem| {
                    let mark = if i.confirmed { "!" } else { "" };
                    format!("{mark}{}", i.name)
                };
                m.runs.push(plan.items().iter().map(name).collect());
                m.stopped = cancel.is_cancelled();
                m.report.unwrap_or(|plan| Ok(report_of(plan)))(plan)
            }),
            open_text: Arc::new(move |path| {
                open_text.lock().unwrap().logs.push(path.into());
                Ok(())
            }),
            config: Arc::new(move |_| {
                let m = config.lock().unwrap();
                if m.fail.iter().any(|f| f == "setup") {
                    return Err(std::io::Error::other("no config folder"));
                }
                Ok(ConfigFile {
                    path: r"C:\app\space-hunter.toml".into(),
                    exists: !m.config.is_empty(),
                    config: parse_config(&m.config, &environment()),
                    log: r"C:\app\space-hunter.log".into(),
                    reverts: r"C:\data\space-hunter-revert.toml".into(),
                    snapshots: r"C:\data\Snapshots".into(),
                })
            }),
            create_config: Arc::new(move || {
                let mut m = create.lock().unwrap();
                if !m.config.is_empty() {
                    return Err(std::io::ErrorKind::AlreadyExists.into());
                }
                m.config = CONFIG_TEMPLATE.into();
                Ok(())
            }),
            snapshots: Arc::new(InMemory(self.machine.clone())),
            place: Arc::new(OnNoDisk(self.machine.clone())),
            updates: Arc::new(NoGitHub(self.machine.clone())),
            now: Arc::new(move || NOW + clock.lock().unwrap().clock),
            free: Arc::new(move |volume| {
                let m = free.lock().unwrap();
                let there = m.volumes.iter().any(|v| {
                    matches!(v, VolumeEntry::Ready(v)
                        if v.root == volume.root && same_volume(volume, v))
                });
                m.free.filter(|_| there)
            }),
            utc_offset: |_| 60,
            run: Box::new(move |name, work| {
                let m = broken.lock().unwrap();
                if !m
                    .break_off
                    .iter()
                    .any(|root| name.contains(&format!("{root:?}")))
                {
                    jobs.borrow_mut().push_back((name, work));
                }
            }),
        };
        cx.new(|cx| Session::new(system, first, cx))
    }

    /// One that has listed the Volumes.
    pub fn session(&self, cx: &mut TestAppContext) -> Entity<Session> {
        let session = cx.update(|cx| self.new_session(cx));
        self.run_jobs(cx);
        session
    }

    pub fn waiting_jobs(&self) -> usize {
        self.jobs.borrow().len()
    }

    pub fn take_job(&self) -> Work {
        self.jobs.borrow_mut().pop_front().expect("no job waits").1
    }

    pub fn run_one(&self, cx: &mut TestAppContext) {
        self.take_job()();
        cx.run_until_parked();
    }

    /// Runs what waits, and what comes of it.
    pub fn run_jobs(&self, cx: &mut TestAppContext) {
        cx.run_until_parked();
        while self.waiting_jobs() > 0 {
            self.run_one(cx);
        }
    }
}

/// 16 GiB of RAM and a 500 GiB system Volume. Only hibernation, System
/// Restore and the Recycle Bin limit can be changed.
pub fn facts() -> Facts {
    const GIB: u64 = 1 << 30;
    Facts {
        volume: VolumeFacts {
            root: r"C:\".into(),
            total_bytes: 500 * GIB,
            has_windows: true,
        },
        elevated: true,
        session_user: true,
        ram_bytes: 16 * GIB,
        commit_peak_bytes: 10 * GIB,
        hibernation: Fact::Known(HibernationFacts {
            enabled: true,
            can_hibernate: true,
            percent: 0,
            file_bytes: 6 * GIB,
        }),
        pagefile: Fact::Unsupported,
        shadow: Fact::Known(Some(ShadowFacts {
            max: Some(100 * GIB),
            allocated: 40 * GIB,
            used: 39 * GIB,
            copies: 4,
            on_same_volume: true,
        })),
        reserved: Fact::NeedsElevation,
        bin: Fact::Known(BinFacts {
            max: None,
            used: 0,
            policy: false,
            nuke: false,
        }),
        disks: Vec::new(),
    }
}

/// Each item freed 1 MiB, whatever its estimate.
pub fn report_of(plan: &CleanupPlan) -> CleanupReport {
    let item = |item| ItemReport {
        item,
        status: ItemStatus::Done,
        freed_now: 1 << 20,
        sent_to_bin: 0,
        unverified_recycle: 0,
        files: 1,
        skipped: Vec::new(),
        skipped_count: 0,
        restart_needed: false,
    };
    let items: Vec<ItemReport> = (0..plan.items().len()).map(item).collect();
    CleanupReport {
        freed_now: (items.len() as u64) << 20,
        sent_to_bin: 0,
        free_space_delta: 3 << 20,
        free_space: Some((10 << 20, 13 << 20)),
        cancelled: false,
        restart_needed: false,
        elapsed: Duration::from_secs(2),
        log_path: PathBuf::from("space-hunter.log"),
        log_error: None,
        items,
    }
}

/// 2026-12-23 14:05 UTC.
pub const NOW: i64 = 134_425_083_000_000_000;

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn environment() -> Environment {
    Environment {
        volume_root: utf16("C:"),
        windir: Some(utf16(r"C:\Windows")),
        users: vec![UserProfile {
            sid: "S-1-5-21-1".into(),
            path: utf16(r"C:\Users\me"),
        }],
        current_user: Some(0),
        now: NOW,
        ..Environment::default()
    }
}

/// Something for each kind of row: files that are old enough.
pub fn cleanable(root: &str) -> Tree {
    const FILES: [(&str, u64); 9] = [
        (r"Users\me\AppData\Local\Temp\x.tmp", 10),
        (r"Users\me\AppData\Local\Temp\y.tmp", 6),
        (r"Users\me\AppData\Local\npm-cache\c", 20),
        (
            r"Users\me\AppData\Local\Google\Chrome\User Data\Default\Cache\f",
            30,
        ),
        (
            r"Users\me\AppData\Local\Google\Chrome\User Data\Default\Code Cache\g",
            10,
        ),
        (r"Users\me\Downloads\setup.exe", 40),
        (r"Windows\Temp\w", 5),
        (r"stuff\mine\one", 50),
        (r"stuff\kept\two", 60),
    ];
    tree_of_files(root, &FILES)
}

/// Files by path and MiB.
/// Files whose names begin with the same letter are the same.
pub fn copies(root: &str) -> Tree {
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

pub fn tree_of_files(root: &str, files: &[(&'static str, u64)]) -> Tree {
    let mut b = TreeBuilder::new(0, &utf16(root.trim_end_matches('\\')));
    let mut folders: Vec<&str> = Vec::new();
    for &(path, mib) in files {
        let mut parent = 0;
        for (i, _) in path.match_indices('\\') {
            let folder = &path[..i];
            let known = folders.iter().position(|f| *f == folder);
            let at = known.unwrap_or(folders.len());
            let key = at as u64 + 1;
            if known.is_none() {
                folders.push(folder);
                let name = folder.rsplit('\\').next().unwrap();
                b.push_dir(key, parent, &utf16(name), 0, NodeFlags::empty());
            }
            parent = key;
        }
        let sizes = Sizes {
            allocated: mib << 20,
            logical: mib << 20,
        };
        let name = path.rsplit('\\').next().unwrap();
        b.push_file(parent, &utf16(name), sizes, 0, NodeFlags::empty(), None);
    }
    b.build()
}

/// 700 MiB in two folders and two files, and `more` files of 1 GiB each.
pub fn tree_of(root: &str, more: usize) -> Tree {
    const MIB: u64 = 1 << 20;
    let sizes = |mib: u64| Sizes {
        allocated: mib * MIB,
        logical: mib * MIB,
    };
    let time = NOW;
    let none = NodeFlags::empty();
    let mut b = TreeBuilder::new(0, &utf16(root.trim_end_matches('\\')));
    b.push_dir(1, 0, &utf16("docs"), time, none);
    b.push_dir(2, 1, &utf16("old"), time, none);
    b.push_file(1, &utf16("big.bin"), sizes(400), time, none, None);
    b.push_file(2, &utf16("note.txt"), sizes(100), time, none, None);
    b.push_file(0, &utf16("a"), sizes(150), time, none, None);
    let odd = utf16("exe\u{202E}txt.b");
    b.push_file(0, &odd, sizes(50), time, NodeFlags::COMPRESSED, None);
    for i in 0..more {
        let name = utf16(&format!("f{i:06}"));
        b.push_file(0, &name, sizes(1024), time, none, None);
    }
    b.build()
}

pub fn result(tree: Tree) -> ScanResult {
    ScanResult {
        tree,
        method: ScanMethod::Walk,
        fallback: None,
        unaccounted: 50 << 20,
        breakdown: Breakdown {
            total: 50 << 20,
            rest: 50 << 20,
            ..Breakdown::default()
        },
        elapsed: Duration::from_millis(1500),
    }
}

pub fn is_idle(s: &Session, root: &str) -> bool {
    matches!(s.state(root), VolumeState::Idle)
}

pub fn is_queued(s: &Session, root: &str) -> bool {
    matches!(s.state(root), VolumeState::Queued)
}

pub fn is_scanning(s: &Session, root: &str) -> bool {
    matches!(s.state(root), VolumeState::Scanning { .. })
}

pub fn is_ready(s: &Session, root: &str) -> bool {
    matches!(s.state(root), VolumeState::Ready(_))
}
