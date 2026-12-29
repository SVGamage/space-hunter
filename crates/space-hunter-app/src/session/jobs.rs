//! Work off the UI thread.

use std::collections::HashMap;
use std::ops::Deref;

use futures_channel::oneshot;
use gpui::Context;
use space_hunter_core::scan::CancelToken;

use super::Session;

/// What a job is for. Each has one job at a time.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub enum Slot {
    Volumes,
    /// Of the Volume with this root.
    Scan(String),
    Account,
    Restart,
    /// These four belong to the page of the Volume with this root. Several
    /// pages are kept, and none may stop the work of another.
    Sort(String),
    Layout(String),
    Types(String),
    Details(String),
    /// What can be cleaned on the Volume with this root.
    Find(String),
    Context(String),
    Plan(String),
    /// Which files on the Volume with this root could be Duplicates.
    LookAhead(String),
    /// Reads them.
    Duplicates(String),
    /// The settings file: making or reading it.
    Config,
    /// The Windows settings of the Volume with this root.
    Settings(String),
    /// All of them: counting or deleting.
    Snapshots,
    /// Saves one of the Volume with this root.
    SaveSnapshot(String),
    /// What grew on the Volume with this root.
    Compare(String),
    /// For files and folders on the Volume with this root.
    Search(String),
    /// These three are about a file with rows of the Volume with this root.
    CountExport(String),
    PreviewExport(String),
    Export(String),
    /// The one run of a Cleanup Plan, or putting a setting back.
    Clean,
    Explorer,
    /// Looking for a new version of the app, or downloading it.
    Update,
}

/// Runs work on a thread with this name. Tests put it aside instead.
pub type Runner = Box<dyn Fn(String, Box<dyn FnOnce() + Send>)>;

/// One plain thread per job: rayon's and GPUI's own are few and shared.
pub fn on_a_thread(name: String, work: Box<dyn FnOnce() + Send>) {
    // If there is no thread to be had, `work` is dropped, and the job ends
    // without a result.
    let _ = std::thread::Builder::new().name(name).spawn(work);
}

/// The running jobs.
#[derive(Default)]
pub struct Jobs {
    started: u64,
    running: HashMap<Slot, (u64, CancelToken)>,
}

impl Jobs {
    pub fn is_running(&self, slot: &Slot) -> bool {
        self.running.contains_key(slot)
    }

    pub fn any(&self, of: impl Fn(&Slot) -> bool) -> bool {
        self.running.keys().any(of)
    }

    /// Tells the job to stop, and forgets it: its result is dropped.
    pub fn cancel(&mut self, slot: &Slot) {
        if let Some((_, cancel)) = self.running.remove(slot) {
            cancel.cancel();
        }
    }

    fn begin(&mut self, slot: &Slot) -> (u64, CancelToken) {
        self.cancel(slot);
        self.started += 1;
        let job = (self.started, CancelToken::default());
        self.running.insert(slot.clone(), job.clone());
        job
    }

    /// Whether this is still the slot's job, which is then over.
    fn end(&mut self, slot: &Slot, number: u64) -> bool {
        let current = self.running.get(slot).is_some_and(|job| job.0 == number);
        if current {
            self.running.remove(slot);
        }
        current
    }
}

impl Session {
    /// Runs `work` on its own thread, in place of the job that `slot` has.
    /// `done` gets the result on the UI thread, or `None` if the work broke
    /// off, unless the job was cancelled or replaced by then.
    pub(super) fn start<T: Send + 'static>(
        &mut self,
        slot: Slot,
        cx: &mut Context<Self>,
        work: impl FnOnce(&CancelToken) -> T + Send + 'static,
        done: impl FnOnce(&mut Session, Option<T>, &mut Context<Self>) + 'static,
    ) {
        let (number, cancel) = self.jobs.begin(&slot);
        let (tx, rx) = oneshot::channel();
        let work = move || {
            let _ = tx.send(work(&cancel));
        };
        (self.system.run)(format!("{slot:?}"), Box::new(work));
        cx.spawn(async move |this, cx| {
            let result = rx.await.ok();
            // It fails when the window is gone; then nobody is waiting.
            let _ = this.update(cx, |session, cx| {
                if session.jobs.end(&slot, number) {
                    done(session, result, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

/// Something big, freed on another thread: a Tree with millions of entries
/// would hold up the window.
pub struct Big<T: Send + 'static>(Option<T>);

impl<T: Send> Big<T> {
    pub fn new(value: T) -> Self {
        Big(Some(value))
    }
}

impl<T: Send> Deref for Big<T> {
    type Target = T;

    fn deref(&self) -> &T {
        self.0.as_ref().expect("only taken in drop")
    }
}

impl<T: Send + 'static> Drop for Big<T> {
    fn drop(&mut self) {
        let value = self.0.take();
        on_a_thread("free".into(), Box::new(move || drop(value)));
    }
}
