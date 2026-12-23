//! A computer that does what a test says.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{App, AppContext, Entity, TestAppContext};
use space_hunter_core::scan::{ScanError, ScanMethod, ScanResult};
use space_hunter_core::system::Relaunch;
use space_hunter_core::tree::{NodeFlags, Sizes, TreeBuilder};
use space_hunter_core::volume::{VolumeEntry, VolumeInfo, VolumeKind};

use super::{Session, System, VolumeState, root_of};

type Job = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct Machine {
    volumes: Vec<VolumeEntry>,
    fail: Vec<String>,
    break_off: Vec<String>,
    waits: Vec<Duration>,
    scanned: Vec<String>,
    cancelled: Vec<String>,
    elevated: bool,
    other_account: bool,
    restarts: Vec<Vec<String>>,
    restart: Option<Result<Relaunch, &'static str>>,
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

    pub fn run_as(&self, elevated: bool, signed_in: bool) {
        let mut m = self.machine.lock().unwrap();
        (m.elevated, m.other_account) = (elevated, !signed_in);
    }

    pub fn answer_restart(&self, answer: Result<Relaunch, &'static str>) {
        self.machine.lock().unwrap().restart = Some(answer);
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
        let list = self.machine.clone();
        let scan = self.machine.clone();
        let (jobs, broken) = (self.jobs.clone(), self.machine.clone());
        let system = System {
            elevated: self.machine.lock().unwrap().elevated,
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
                Ok(result(&volume.root))
            }),
            session_user: Arc::new(move || !account.lock().unwrap().other_account),
            restart: Arc::new(move |args| {
                let mut m = restart.lock().unwrap();
                m.restarts.push(args.to_vec());
                m.restart.unwrap().map_err(std::io::Error::other)
            }),
            run: Box::new(move |name, work| {
                let m = broken.lock().unwrap();
                if !m
                    .break_off
                    .iter()
                    .any(|root| name.contains(&format!("{root:?}")))
                {
                    jobs.borrow_mut().push_back(work);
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

    pub fn take_job(&self) -> Job {
        self.jobs.borrow_mut().pop_front().expect("no job waits")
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

/// One file of 700 MiB.
fn result(root: &str) -> ScanResult {
    let name: Vec<u16> = root.trim_end_matches('\\').encode_utf16().collect();
    let mut tree = TreeBuilder::new(0, &name);
    let sizes = Sizes {
        allocated: 700 << 20,
        logical: 700 << 20,
    };
    tree.push_file(0, &[u16::from(b'a')], sizes, 1, NodeFlags::empty(), None);
    ScanResult {
        tree: tree.build(),
        method: ScanMethod::Walk,
        fallback: None,
        unaccounted: 50 << 20,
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
