//! Saving what is on screen as a file. The file is written on a thread of
//! its own, and gets its name only when it is complete.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

use gpui::Context;
use space_hunter_core::export::{
    CsvStyle, EntryTable, ExportError, ExportProgress, FolderTable, Format, GrowthTable, HTML_ROWS,
    KindTable, NewFile, PageHead, PlaceError, Separator, Source, Target, Which, is_synced, target,
    write_csv, write_html,
};
use space_hunter_core::scan::CancelToken;
use space_hunter_core::snapshot::Comparison;
use space_hunter_core::system::list_separator;
use space_hunter_core::tree::NodeId;
use space_hunter_core::view::format::{date, size};
use space_hunter_core::view::kinds::KindTotal;
use space_hunter_core::view::rows::ChangeKey;

use super::jobs::Slot;
use super::preview::{Preview, preview};
use super::search::{Protection, look};
use super::{Results, Scanned, Session, SessionEvent, UtcOffset};
use crate::strings;

/// What an export asks of the computer.
pub trait Place {
    fn separator(&self) -> Separator;
    fn is_synced(&self, file: &Path) -> bool;
    fn create(
        &self,
        target: &Target,
        needs: u64,
        elevated: bool,
    ) -> Result<Box<dyn Unfinished>, PlaceError>;
}

/// A [`NewFile`]. Nothing is left of it when it is dropped unfinished.
pub trait Unfinished: Write + Send {
    fn allow_replacing(&mut self);
    fn finish(&mut self) -> Result<PathBuf, PlaceError>;
}

impl Unfinished for NewFile {
    fn allow_replacing(&mut self) {
        NewFile::allow_replacing(self);
    }

    fn finish(&mut self) -> Result<PathBuf, PlaceError> {
        NewFile::finish(self)
    }
}

pub struct OnThisPc;

impl Place for OnThisPc {
    fn separator(&self) -> Separator {
        list_separator()
    }

    fn is_synced(&self, file: &Path) -> bool {
        is_synced(file)
    }

    fn create(
        &self,
        target: &Target,
        needs: u64,
        elevated: bool,
    ) -> Result<Box<dyn Unfinished>, PlaceError> {
        Ok(Box::new(NewFile::create(target, needs, elevated)?))
    }
}

/// What to export. It holds what it needs, so that the view can go on.
#[derive(Clone)]
pub enum Subject {
    Folders {
        under: NodeId,
        which: Which,
        levels: Option<u16>,
    },
    Found(Arc<Results>),
    Growth {
        comparison: Arc<Comparison>,
        order: (ChangeKey, bool),
        /// When the Snapshot was taken that it is compared with.
        before: i64,
    },
    Kinds {
        folder: NodeId,
        kinds: Arc<Vec<KindTotal>>,
    },
}

#[derive(Clone)]
pub struct Wish {
    pub subject: Subject,
    pub format: Format,
    pub separator: Separator,
}

impl Wish {
    /// How many of so many rows get into the file.
    pub fn rows_of(&self, all: u64) -> u64 {
        match self.format {
            Format::Csv => all,
            Format::Html => all.min(HTML_ROWS as u64),
        }
    }
}

/// The export of a Volume that the user is busy with.
pub struct Export {
    /// Not what keeps the Tree: another Scan may need the memory.
    scanned: Weak<Scanned>,
    /// What it is about, for the user.
    pub title: String,
    pub wish: Wish,
    /// How many there are; `None` until they are counted.
    pub rows: Option<u64>,
    /// How the file will begin; `None` until that is known.
    pub preview: Option<Preview>,
    pub step: Step,
}

impl Export {
    pub fn is_writing(&self) -> bool {
        matches!(self.step, Step::Writing(_))
    }
}

pub enum Step {
    /// With what went wrong the last time, for the user.
    Choosing(Option<String>),
    Asking(Ask),
    Writing(Writing),
    /// Or why not, when the choices are those of an earlier Scan.
    Done(Result<Saved, String>),
}

pub enum Ask {
    /// The folder is synced. Nothing is written yet.
    Synced(Target),
    /// There is a file with that name. The new one is written already.
    Replace(Pending),
    /// It can't be replaced, because another program has it open.
    InUse(Pending),
}

pub struct Writing {
    pub progress: ExportProgress,
    /// Not the job's own: that one would forget to say how it ended.
    cancel: CancelToken,
}

impl Writing {
    pub fn is_stopping(&self) -> bool {
        self.cancel.is_cancelled()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Saved {
    pub path: PathBuf,
    pub rows: u64,
    pub bytes: u64,
}

/// All is written, but the file has no name yet.
pub struct Pending {
    file: Box<dyn Unfinished>,
    rows: u64,
    bytes: u64,
}

/// How the writing ended.
enum End {
    Saved(Saved),
    Ask(Ask),
    Stopped,
    Failed(String),
}

impl Pending {
    fn finish(mut self) -> End {
        match self.file.finish() {
            Ok(path) => End::Saved(Saved {
                path,
                rows: self.rows,
                bytes: self.bytes,
            }),
            Err(PlaceError::Exists) => End::Ask(Ask::Replace(self)),
            Err(PlaceError::InUse) => End::Ask(Ask::InUse(self)),
            Err(e) => End::Failed(strings::not_exported(&e)),
        }
    }
}

struct Counted<'a> {
    to: &'a mut dyn Unfinished,
    bytes: u64,
}

impl Write for Counted<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let n = self.to.write(bytes)?;
        self.bytes += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.to.flush()
    }
}

/// Gives the rows of a wish to `f`. `found` are those of a search.
pub(super) fn with_rows<T>(
    wish: &Wish,
    scanned: &Scanned,
    found: &[NodeId],
    f: impl FnOnce(&dyn Source) -> T,
) -> T {
    let (tree, words) = (&scanned.result.tree, strings::export_words(wish.format));
    match &wish.subject {
        &Subject::Folders {
            under,
            which,
            levels,
        } => {
            let most = (wish.format == Format::Html).then_some(HTML_ROWS);
            f(&FolderTable::new(tree, under, which, levels, most, &words))
        }
        Subject::Found(_) => f(&EntryTable::new(tree, found, &words)),
        Subject::Growth {
            comparison, order, ..
        } => {
            let root = tree.path_utf16(tree.root());
            f(&GrowthTable::new(comparison, &root, *order, &words))
        }
        Subject::Kinds { kinds, .. } => f(&KindTable::new(kinds, &words)),
    }
}

/// Writes these rows as the wish says.
pub(super) fn write_rows(
    rows: &dyn Source,
    wish: &Wish,
    scanned: &Scanned,
    offset: UtcOffset,
    to: &mut impl Write,
    progress: &ExportProgress,
    cancel: &CancelToken,
) -> Result<u64, ExportError> {
    match wish.format {
        Format::Csv => {
            let style = CsvStyle {
                separator: wish.separator,
                utc_offset: offset,
            };
            write_csv(rows, &style, to, progress, cancel)
        }
        Format::Html => {
            let head = page_head(wish, scanned, offset);
            write_html(rows, &head, offset, to, progress, cancel)
        }
    }
}

/// How many rows there are; `None` when cancelled.
fn count_rows(wish: &Wish, scanned: &Scanned, cancel: &CancelToken) -> Option<u64> {
    match &wish.subject {
        // The list on screen may not have all of them.
        Subject::Found(results) => Some(results.found.count),
        _ => with_rows(wish, scanned, &[], |rows| rows.count(cancel)),
    }
}

/// `C:\Users`, for the user.
fn folder_name(scanned: &Scanned, folder: NodeId) -> String {
    let path = String::from_utf16_lossy(&scanned.result.tree.path_utf16(folder));
    match path.ends_with(':') {
        true => path + "\\",
        false => path,
    }
}

fn folder_of(subject: &Subject, scanned: &Scanned) -> NodeId {
    match subject {
        Subject::Folders { under, .. } => *under,
        Subject::Found(results) => results.under,
        Subject::Growth { .. } => scanned.result.tree.root(),
        Subject::Kinds { folder, .. } => *folder,
    }
}

fn title(subject: &Subject, scanned: &Scanned) -> String {
    let folder = folder_name(scanned, folder_of(subject, scanned));
    strings::export_title(subject, &folder)
}

/// What stands above the table of a page.
fn page_head(wish: &Wish, scanned: &Scanned, offset: UtcOffset) -> PageHead {
    let when = |t: i64| strings::time_with_zone(&date(t, offset(t)), offset(t));
    let volume = &scanned.volume;
    let mut facts = vec![(
        strings::VOLUME.to_string(),
        format!("{} {}", volume.root, volume.label)
            .trim_end()
            .to_string(),
    )];
    let folder = folder_of(&wish.subject, scanned);
    facts.push((strings::IN_FOLDER.into(), folder_name(scanned, folder)));
    let result = &scanned.result;
    facts.push((
        strings::SCANNED.into(),
        format!(
            "{}, {}",
            when(scanned.taken),
            strings::method(result.method)
        ),
    ));
    facts.push((strings::UNACCOUNTED_SPACE.into(), size(result.unaccounted)));
    let mut notes = Vec::new();
    match &wish.subject {
        &Subject::Folders { which, levels, .. } => {
            facts.push((strings::ROWS.into(), strings::which_rows(which, levels)));
            notes.push(strings::FOLDER_SIZES.into());
        }
        Subject::Found(results) => {
            facts.push((
                strings::SEARCHED_FOR.into(),
                strings::wanted(&results.wanted),
            ));
        }
        Subject::Growth { before, .. } => {
            facts.push((strings::COMPARED_WITH.into(), when(*before)));
        }
        Subject::Kinds { .. } => {}
    }
    PageHead {
        title: title(&wish.subject, scanned),
        facts,
        notes,
        cut_off: strings::HTML_CUT_OFF.into(),
    }
}

/// All that the job needs.
struct Work {
    wish: Wish,
    rows: Option<u64>,
    scanned: Arc<Scanned>,
    target: Target,
    /// The user agreed to a synced folder.
    synced: bool,
    elevated: bool,
    offset: UtcOffset,
    place: Arc<dyn Place + Send + Sync>,
    protection: Protection,
    progress: ExportProgress,
    cancel: CancelToken,
}

impl Work {
    fn run(self) -> End {
        if !self.synced && self.place.is_synced(&self.target.file) {
            return End::Ask(Ask::Synced(self.target));
        }
        match self.write() {
            Ok(pending) => pending.finish(),
            Err(end) => end,
        }
    }

    fn write(&self) -> Result<Pending, End> {
        let Work {
            wish,
            scanned,
            cancel,
            progress,
            ..
        } = self;
        let failed = |e: &io::Error| End::Failed(strings::export_failed(e));
        let rows = self.rows.or_else(|| count_rows(wish, scanned, cancel));
        let rows = wish.rows_of(rows.ok_or(End::Stopped)?);
        let needs = wish.format.estimate(rows);
        let file = self.place.create(&self.target, needs, self.elevated);
        let mut file = file.map_err(|e| End::Failed(strings::not_exported(&e)))?;
        let found = self.found().map_err(|e| failed(&e))?;
        let found = found.ok_or(End::Stopped)?;
        let mut to = Counted {
            to: &mut *file,
            bytes: 0,
        };
        let written = with_rows(wish, scanned, &found, |rows| {
            write_rows(rows, wish, scanned, self.offset, &mut to, progress, cancel)
        });
        let bytes = to.bytes;
        match written {
            Ok(rows) => Ok(Pending { file, rows, bytes }),
            Err(ExportError::Cancelled) => Err(End::Stopped),
            Err(ExportError::Io(e)) => Err(failed(&e)),
        }
    }

    /// The rows of a search. The list on screen has a limit, and a CSV file
    /// has none.
    fn found(&self) -> io::Result<Option<Vec<NodeId>>> {
        let Subject::Found(results) = &self.wish.subject else {
            return Ok(Some(Vec::new()));
        };
        let shown = &results.found.rows;
        if self.wish.rows_of(results.found.count) <= shown.len() as u64 {
            return Ok(Some(shown.clone()));
        }
        let found = look(
            &self.scanned,
            &results.wanted,
            results.under,
            usize::try_from(results.found.count).unwrap_or(usize::MAX),
            &self.protection,
            &self.cancel,
        )?;
        Ok(found.map(|found| found.rows))
    }
}

impl Session {
    pub fn export(&self, root: &str) -> Option<&Export> {
        self.exports.get(root)
    }

    /// What Excel takes for the separator here.
    pub fn list_separator(&self) -> Separator {
        self.system.place.separator()
    }

    pub fn is_exporting(&self) -> bool {
        self.exports.values().any(Export::is_writing)
    }

    /// Begins with the usual choices. If there is something to know about an
    /// earlier export, that stays.
    pub fn open_export(
        &mut self,
        scanned: &Arc<Scanned>,
        subject: Subject,
        cx: &mut Context<Self>,
    ) {
        let root = &scanned.volume.root;
        let earlier = self.export(root);
        let stays = earlier.is_some_and(|e| !matches!(e.step, Step::Choosing(None)));
        if !self.is_current(scanned) || self.is_cleaning() || stays {
            return;
        }
        let export = Export {
            scanned: Arc::downgrade(scanned),
            title: title(&subject, scanned),
            wish: Wish {
                subject,
                format: Format::Csv,
                separator: self.list_separator(),
            },
            rows: None,
            preview: None,
            step: Step::Choosing(None),
        };
        self.exports.insert(root.clone(), export);
        self.count_export(root.clone(), cx);
    }

    /// As if there were so many.
    #[cfg(test)]
    pub fn set_export_rows(&mut self, root: &str, rows: u64) {
        self.exports.get_mut(root).expect("no export").rows = Some(rows);
    }

    /// Changes what is chosen, and counts and shows the rows again.
    pub fn change_export(
        &mut self,
        root: &str,
        change: impl FnOnce(&mut Wish),
        cx: &mut Context<Self>,
    ) {
        if let Some(export) = self.exports.get_mut(root)
            && let Step::Choosing(problem) = &mut export.step
        {
            *problem = None;
            change(&mut export.wish);
            self.count_export(root.into(), cx);
        }
    }

    fn count_export(&mut self, root: String, cx: &mut Context<Self>) {
        cx.notify();
        let Some(export) = self.exports.get_mut(&root) else {
            return;
        };
        export.rows = None;
        export.preview = None;
        let Some(scanned) = export.scanned.upgrade() else {
            return;
        };
        let wish = export.wish.clone();
        let (of, first, offset) = (root.clone(), scanned.clone(), self.system.utc_offset);
        let shown = wish.clone();
        self.start(
            Slot::CountExport(root.clone()),
            cx,
            move |cancel| count_rows(&wish, &scanned, cancel),
            move |session, rows, _| {
                if let Some(export) = session.exports.get_mut(&root) {
                    export.rows = rows.flatten();
                }
            },
        );
        // It doesn't wait for the counting, which takes longer.
        self.start(
            Slot::PreviewExport(of.clone()),
            cx,
            move |cancel| preview(&shown, &first, offset, cancel),
            move |session, preview, _| {
                if let Some(export) = session.exports.get_mut(&of) {
                    export.preview = preview.flatten();
                }
            },
        );
    }

    /// The dialog for the file did not open.
    pub fn no_dialog(&mut self, root: &str, why: String, cx: &mut Context<Self>) {
        if let Some(export) = self.exports.get_mut(root)
            && let Step::Choosing(problem) = &mut export.step
        {
            *problem = Some(why);
            cx.notify();
        }
    }

    /// Saves to the file that the user chose in Windows' dialog.
    pub fn save_export(&mut self, root: &str, chosen: &Path, cx: &mut Context<Self>) {
        let Some(export) = self.exports.get(root) else {
            return;
        };
        if matches!(export.step, Step::Choosing(_)) {
            let to = target(chosen, export.wish.format);
            self.write_export(root, to, false, cx);
        }
    }

    fn write_export(&mut self, root: &str, target: Target, synced: bool, cx: &mut Context<Self>) {
        if self.is_cleaning() || self.is_restarting() {
            return;
        }
        let Some(export) = self.exports.get(root) else {
            return;
        };
        let Some(scanned) = export.scanned.upgrade() else {
            return;
        };
        let (progress, cancel) = (ExportProgress::default(), CancelToken::default());
        let work = Work {
            wish: export.wish.clone(),
            rows: export.rows,
            scanned,
            target,
            synced,
            elevated: self.elevated(),
            offset: self.system.utc_offset,
            place: self.system.place.clone(),
            protection: self.protection(root),
            progress: progress.clone(),
            cancel: cancel.clone(),
        };
        self.run_export(root, Writing { progress, cancel }, move || work.run(), cx);
    }

    fn run_export(
        &mut self,
        root: &str,
        writing: Writing,
        work: impl FnOnce() -> End + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if let Some(export) = self.exports.get_mut(root) {
            export.step = Step::Writing(writing);
        }
        let root = root.to_string();
        self.start(
            Slot::Export(root.clone()),
            cx,
            move |_| work(),
            move |session, end, cx| {
                let end = end.unwrap_or_else(|| End::Failed(strings::EXPORT_BROKE_OFF.into()));
                session.export_ended(&root, end, cx);
            },
        );
        self.tick(cx);
        cx.notify();
    }

    fn export_ended(&mut self, root: &str, end: End, cx: &mut Context<Self>) {
        let leaving = self.leaving;
        if let Some(export) = self.exports.get_mut(root) {
            let current = export.scanned.upgrade();
            let again = |why: String| match current {
                Some(_) => Step::Choosing(Some(why)),
                // There is nothing left to choose from.
                None => Step::Done(Err(why)),
            };
            export.step = match end {
                End::Saved(saved) => Step::Done(Ok(saved)),
                // It takes its file with it.
                End::Ask(_) if leaving => Step::Choosing(None),
                End::Ask(ask) => Step::Asking(ask),
                End::Stopped => again(strings::EXPORT_STOPPED.into()),
                End::Failed(why) => again(why),
            };
        }
        self.close_if_leaving(cx);
    }

    /// The answer to what is asked: yes to a synced folder, to replacing the
    /// file, or to trying again. After a no nothing is saved.
    pub fn answer_export(&mut self, root: &str, yes: bool, cx: &mut Context<Self>) {
        let Some(export) = self.exports.get_mut(root) else {
            return;
        };
        if !matches!(export.step, Step::Asking(_)) {
            return;
        }
        let step = std::mem::replace(&mut export.step, Step::Choosing(None));
        cx.notify();
        let Step::Asking(ask) = step else { return };
        if !yes {
            if export.scanned.strong_count() == 0 {
                self.exports.remove(root);
            }
            return;
        }
        let pending = match ask {
            Ask::Synced(target) => return self.write_export(root, target, true, cx),
            Ask::Replace(mut pending) => {
                pending.file.allow_replacing();
                pending
            }
            Ask::InUse(pending) => pending,
        };
        let writing = Writing {
            progress: ExportProgress::default(),
            cancel: CancelToken::default(),
        };
        self.run_export(root, writing, move || pending.finish(), cx);
    }

    /// Back to the choices, for another file.
    pub fn export_again(&mut self, root: &str, cx: &mut Context<Self>) {
        if let Some(export) = self.exports.get_mut(root)
            && matches!(export.step, Step::Done(_))
            && export.scanned.strong_count() > 0
        {
            export.step = Step::Choosing(None);
            cx.notify();
        }
    }

    /// Whether the choices are about the latest Scan.
    pub fn can_export_again(&self, root: &str) -> bool {
        let export = self.exports.get(root);
        let scanned = export.and_then(|e| e.scanned.upgrade());
        scanned.is_some_and(|s| self.is_current(&s))
    }

    pub fn stop_export(&mut self, root: &str, cx: &mut Context<Self>) {
        if let Some(export) = self.exports.get(root)
            && let Step::Writing(writing) = &export.step
        {
            writing.cancel.cancel();
            cx.notify();
        }
    }

    /// Forgets the choices or the result, but nothing that is being written.
    pub fn close_export(&mut self, root: &str, cx: &mut Context<Self>) {
        self.drop_export(root);
        cx.notify();
    }

    pub(super) fn drop_export(&mut self, root: &str) {
        if !self.export(root).is_some_and(Export::is_writing) {
            self.jobs.cancel(&Slot::CountExport(root.into()));
            self.jobs.cancel(&Slot::PreviewExport(root.into()));
            self.exports.remove(root);
        }
    }

    /// Whether the app may end now. If not, what is written is told to stop,
    /// and the app ends right after that.
    pub(super) fn may_leave(&mut self) -> bool {
        self.exports.retain(|_, e| e.is_writing());
        for export in self.exports.values() {
            if let Step::Writing(writing) = &export.step {
                writing.cancel.cancel();
            }
        }
        let update = self.update_is_in_the_way();
        self.leaving = self.is_exporting() || update;
        !self.leaving
    }

    /// Ends the app if it only waited for what is over now.
    pub(super) fn close_if_leaving(&mut self, cx: &mut Context<Self>) {
        if self.leaving && self.may_leave() {
            cx.emit(SessionEvent::Close);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui::{Entity, TestAppContext};

    use super::super::testing::{Fake, cleanable, is_ready, tree_of};
    use super::super::{Stage, View, VolumeState};
    use super::*;

    const C: &str = "C:\\";
    const FILE: &str = r"D:\lists\a.csv";

    fn scan(fake: &Fake, s: &Entity<Session>, cx: &mut TestAppContext) -> Arc<Scanned> {
        s.update(cx, |s, cx| s.scan(C, cx));
        fake.run_jobs(cx);
        s.read_with(cx, |s, _| match s.state(C) {
            VolumeState::Ready(scanned) => scanned,
            _ => panic!("no Scan"),
        })
    }

    fn folders(scanned: &Scanned) -> Subject {
        Subject::Folders {
            under: scanned.result.tree.root(),
            which: Which::Folders,
            levels: Some(3),
        }
    }

    /// A scanned `C:` with the choices open, and the rows counted.
    fn opened(cx: &mut TestAppContext) -> (Fake, Entity<Session>, Arc<Scanned>) {
        let fake = Fake::with(&[C]);
        fake.set_tree(cleanable);
        let s = fake.session(cx);
        let scanned = scan(&fake, &s, cx);
        s.update(cx, |s, cx| s.open_export(&scanned, folders(&scanned), cx));
        fake.run_jobs(cx);
        (fake, s, scanned)
    }

    fn save(s: &Entity<Session>, file: &str, cx: &mut TestAppContext) {
        s.update(cx, |s, cx| s.save_export(C, Path::new(file), cx));
    }

    fn answer(fake: &Fake, s: &Entity<Session>, yes: bool, cx: &mut TestAppContext) {
        s.update(cx, |s, cx| s.answer_export(C, yes, cx));
        fake.run_jobs(cx);
    }

    fn step<T>(s: &Entity<Session>, cx: &TestAppContext, read: impl FnOnce(&Step) -> T) -> T {
        s.read_with(cx, |s, _| read(&s.export(C).expect("an export").step))
    }

    fn saved(s: &Entity<Session>, cx: &TestAppContext) -> Saved {
        step(s, cx, |step| match step {
            Step::Done(Ok(saved)) => saved.clone(),
            Step::Choosing(why) => panic!("not saved: {why:?}"),
            _ => panic!("not saved"),
        })
    }

    fn problem(s: &Entity<Session>, cx: &TestAppContext) -> String {
        step(s, cx, |step| match step {
            Step::Choosing(Some(why)) => why.clone(),
            _ => panic!("no problem"),
        })
    }

    fn rows(s: &Entity<Session>, cx: &TestAppContext) -> Option<u64> {
        s.read_with(cx, |s, _| s.export(C).unwrap().rows)
    }

    #[gpui::test]
    fn rows_are_counted_for_each_choice(cx: &mut TestAppContext) {
        let (fake, s, scanned) = opened(cx);
        let root = scanned.result.tree.root();
        for (which, levels, expected) in [
            (Which::Folders, Some(1), 4),
            (Which::Folders, None, 19),
            (Which::FoldersAndFiles, None, 28),
        ] {
            s.update(cx, |s, cx| {
                let subject = Subject::Folders {
                    under: root,
                    which,
                    levels,
                };
                s.change_export(C, |w| w.subject = subject, cx);
                assert_eq!(s.export(C).unwrap().rows, None);
            });
            fake.run_jobs(cx);
            assert_eq!(rows(&s, cx), Some(expected), "{which:?} {levels:?}");
        }
    }

    #[gpui::test]
    fn a_late_count_is_dropped(cx: &mut TestAppContext) {
        let (fake, s, scanned) = opened(cx);
        let root = scanned.result.tree.root();
        let choose = |levels, cx: &mut TestAppContext| {
            let subject = Subject::Folders {
                under: root,
                which: Which::Folders,
                levels,
            };
            s.update(cx, |s, cx| s.change_export(C, |w| w.subject = subject, cx));
        };
        choose(None, cx);
        let late = fake.take_job();
        choose(Some(1), cx);
        fake.run_jobs(cx);
        late();
        cx.run_until_parked();
        assert_eq!(rows(&s, cx), Some(4));
    }

    #[gpui::test]
    fn saves_what_was_chosen(cx: &mut TestAppContext) {
        let (fake, s, scanned) = opened(cx);
        // The extension is added.
        save(&s, r"D:\lists\a", cx);
        fake.run_jobs(cx);
        let words = strings::export_words(Format::Csv);
        let tree = &scanned.result.tree;
        let table = FolderTable::new(tree, tree.root(), Which::Folders, Some(3), None, &words);
        let mut expected = Vec::new();
        let style = CsvStyle {
            separator: Separator::Semicolon,
            utc_offset: |_| 60,
        };
        let (progress, cancel) = Default::default();
        let n = write_csv(&table, &style, &mut expected, &progress, &cancel).unwrap();
        let expected = String::from_utf8(expected).unwrap();
        assert!(expected.contains("\"C:\\Users\\me\";Folder;2;"));
        let saved = saved(&s, cx);
        assert_eq!(saved.path, Path::new(FILE));
        assert_eq!((saved.rows, saved.bytes), (n, expected.len() as u64));
        assert_eq!(fake.files(), [(FILE.to_string(), expected)]);
        assert_eq!(fake.unfinished(), (0, 1));
    }

    /// Scripts rely on what it says.
    #[test]
    fn the_readme_names_every_column() {
        let readme = include_str!("../../../../README.md");
        let w = strings::export_words(Format::Csv);
        let headings = [
            &w.path,
            &w.extension,
            &w.kind,
            &w.level,
            &w.allocated,
            &w.logical,
            &w.files,
            &w.modified,
            &w.notes,
            &w.state,
            &w.change,
            &w.now,
            &w.before,
            &w.not_compared,
        ];
        let table = readme.lines().filter(|line| line.starts_with('|'));
        let columns: Vec<&str> = table
            .filter_map(|line| line.split('|').nth(1))
            .flat_map(|names| names.split(", "))
            .map(str::trim)
            .collect();
        for heading in headings {
            assert!(columns.contains(&heading.as_str()), "no {heading}");
        }
    }

    #[gpui::test]
    fn a_page_says_what_it_is_about(cx: &mut TestAppContext) {
        let (fake, s, _) = opened(cx);
        s.update(cx, |s, cx| {
            s.change_export(C, |w| w.format = Format::Html, cx);
        });
        save(&s, r"D:\lists\a.html", cx);
        fake.run_jobs(cx);
        let page = &fake.files()[0].1;
        for says in [
            "<title>C:\\</title>",
            "<dt>Volume</dt><dd><bdi>C:\\ Data</bdi></dd>",
            "2026-12-23 15:05 (UTC+01:00)",
            "(UTC+01:00), Walk Scan",
            "<dt>Unaccounted Space</dt>",
            "Folders, 3 levels",
            "Allocated Size</th>",
        ] {
            assert!(page.contains(says), "no {says} in {page}");
        }
        assert!(!page.contains("(bytes)"));
    }

    #[gpui::test]
    fn a_search_is_saved_without_its_limit(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        fake.set_tree(|root| tree_of(root, 10_050));
        let s = fake.session(cx);
        let scanned = scan(&fake, &s, cx);
        let root = scanned.result.tree.root();
        s.update(cx, |s, cx| {
            s.search(&scanned, View::Largest.wanted(), root, cx);
        });
        fake.run_jobs(cx);
        let results = s.read_with(cx, |s, _| s.searched(C).unwrap().results.clone().unwrap());
        assert_eq!(results.found.rows.len(), 10_000);
        for (format, file, expected) in [
            (Format::Csv, FILE, 10_054),
            (Format::Html, r"D:\lists\a.html", 5_000),
        ] {
            s.update(cx, |s, cx| {
                s.close_export(C, cx);
                s.open_export(&scanned, Subject::Found(results.clone()), cx);
                s.change_export(C, |w| w.format = format, cx);
            });
            fake.run_jobs(cx);
            assert_eq!(rows(&s, cx), Some(10_054));
            save(&s, file, cx);
            fake.run_jobs(cx);
            assert_eq!(saved(&s, cx).rows, expected);
        }
        let files = fake.files();
        assert_eq!(files[0].1.lines().count(), 10_055);
        assert!(files[1].1.contains(strings::HTML_CUT_OFF));
        assert!(files[1].1.contains("<dd><bdi>Files</bdi></dd>"));
    }

    #[gpui::test]
    fn synced_folder_asks_before_writing(cx: &mut TestAppContext) {
        let (fake, s, _) = opened(cx);
        let file = r"D:\synced\a.csv";
        save(&s, file, cx);
        fake.run_jobs(cx);
        step(&s, cx, |step| {
            assert!(matches!(step, Step::Asking(Ask::Synced(t)) if t.file == Path::new(file)));
        });
        assert_eq!(fake.unfinished(), (0, 0));
        answer(&fake, &s, true, cx);
        assert_eq!(saved(&s, cx).path, Path::new(file));
    }

    #[gpui::test]
    fn no_to_a_question_writes_nothing(cx: &mut TestAppContext) {
        let (fake, s, _) = opened(cx);
        // Without its extension, so that Windows asked about another name.
        fake.add_file(FILE);
        for file in [r"D:\synced\a.csv", r"D:\lists\a"] {
            save(&s, file, cx);
            fake.run_jobs(cx);
            step(&s, cx, |step| assert!(matches!(step, Step::Asking(_))));
            answer(&fake, &s, false, cx);
            step(&s, cx, |step| assert!(matches!(step, Step::Choosing(None))));
        }
        assert_eq!(fake.files(), [(FILE.to_string(), "old".to_string())]);
        assert_eq!(fake.unfinished().0, 0);
    }

    #[gpui::test]
    fn replace_is_asked_and_not_written_twice(cx: &mut TestAppContext) {
        let (fake, s, _) = opened(cx);
        fake.add_file(FILE);
        save(&s, r"D:\lists\a", cx);
        fake.run_jobs(cx);
        step(&s, cx, |step| {
            assert!(matches!(step, Step::Asking(Ask::Replace(_))));
        });
        assert_eq!(fake.files()[0].1, "old");
        // And then somebody has it open.
        fake.fail_place(PlaceError::InUse);
        answer(&fake, &s, true, cx);
        step(&s, cx, |step| {
            assert!(matches!(step, Step::Asking(Ask::InUse(_))));
        });
        answer(&fake, &s, true, cx);
        assert_eq!(saved(&s, cx).path, Path::new(FILE));
        assert_eq!(fake.files().len(), 1);
        assert!(fake.files()[0].1.contains("Users"));
        assert_eq!(fake.unfinished(), (0, 1));
    }

    #[gpui::test]
    fn stopping_leaves_nothing(cx: &mut TestAppContext) {
        let (fake, s, _) = opened(cx);
        save(&s, FILE, cx);
        s.update(cx, |s, cx| {
            assert!(s.is_exporting());
            s.stop_export(C, cx);
            // It isn't over before the file is gone.
            assert!(s.is_exporting());
        });
        fake.run_jobs(cx);
        assert_eq!(problem(&s, cx), strings::EXPORT_STOPPED);
        assert!(fake.files().is_empty());
        assert_eq!(fake.unfinished().0, 0);
        // The choices are still there.
        save(&s, FILE, cx);
        fake.run_jobs(cx);
        assert_eq!(fake.files().len(), 1);
    }

    fn closed(s: &Entity<Session>, cx: &mut TestAppContext) -> Rc<Cell<bool>> {
        let closed = Rc::new(Cell::new(false));
        let close = closed.clone();
        cx.update(|cx| {
            cx.subscribe(s, move |_, event, _| {
                if matches!(event, SessionEvent::Close) {
                    close.set(true);
                }
            })
            .detach();
        });
        closed
    }

    #[gpui::test]
    fn closing_the_window_leaves_no_half_file(cx: &mut TestAppContext) {
        let (fake, s, _) = opened(cx);
        let closed = closed(&s, cx);
        save(&s, FILE, cx);
        s.update(cx, |s, cx| assert!(!s.may_close(cx)));
        assert!(!closed.get());
        fake.run_jobs(cx);
        assert!(closed.get() && fake.files().is_empty());
        assert_eq!(fake.unfinished().0, 0);
    }

    #[gpui::test]
    fn closing_during_a_question_leaves_no_half_file(cx: &mut TestAppContext) {
        let (fake, s, _) = opened(cx);
        fake.add_file(FILE);
        save(&s, r"D:\lists\a", cx);
        fake.run_jobs(cx);
        assert_eq!(fake.unfinished().0, 1);
        s.update(cx, |s, cx| assert!(s.may_close(cx)));
        assert_eq!(fake.unfinished().0, 0);
    }

    #[gpui::test]
    fn scan_again_does_not_wait_for_an_export(cx: &mut TestAppContext) {
        let (fake, s, scanned) = opened(cx);
        let old = Arc::downgrade(&scanned);
        drop(scanned);
        save(&s, FILE, cx);
        let write = fake.take_job();
        s.update(cx, |s, cx| s.scan(C, cx));
        fake.run_jobs(cx);
        s.read_with(cx, |s, _| assert!(is_ready(s, C) && s.is_exporting()));
        write();
        cx.run_until_parked();
        assert_eq!(saved(&s, cx).path, Path::new(FILE));
        // The result doesn't keep the old Tree.
        assert!(old.upgrade().is_none());
        s.update(cx, |s, cx| {
            assert!(!s.can_export_again(C));
            s.export_again(C, cx);
        });
        saved(&s, cx);
    }

    #[gpui::test]
    fn choices_go_with_their_scan(cx: &mut TestAppContext) {
        let (fake, s, _) = opened(cx);
        s.update(cx, |s, cx| s.scan(C, cx));
        fake.run_jobs(cx);
        s.read_with(cx, |s, _| assert!(s.export(C).is_none()));
    }

    #[gpui::test]
    fn not_during_a_cleanup(cx: &mut TestAppContext) {
        let (fake, s, scanned) = opened(cx);
        let running = |s: &Session| matches!(s.stage(), Some(Stage::Running(_)));
        s.update(cx, |s, cx| s.open_cleanup(&scanned, cx));
        fake.run_jobs(cx);
        let tree = &scanned.result.tree;
        let stuff = tree
            .children(tree.root())
            .find(|&n| tree.name_lossy(n) == "stuff");
        s.update(cx, |s, cx| {
            s.set_picked(&scanned, stuff.unwrap(), true, cx);
        });
        fake.run_jobs(cx);
        s.update(cx, |s, cx| s.review(&scanned, cx));
        fake.run_jobs(cx);
        s.update(cx, |s, cx| {
            s.run_reviewed(cx);
            assert!(running(s));
            s.save_export(C, Path::new(FILE), cx);
            assert!(!s.is_exporting());
            s.close_export(C, cx);
            s.open_export(&scanned, folders(&scanned), cx);
            assert!(s.export(C).is_none());
        });
    }

    #[gpui::test]
    fn each_error_has_its_words(cx: &mut TestAppContext) {
        let (fake, s, _) = opened(cx);
        for (error, says) in [
            (PlaceError::LittleSpace { needs: 5 << 20 }, "about 5.0 MiB"),
            (
                PlaceError::IsALink {
                    real: r"E:\real".into(),
                },
                r"E:\real",
            ),
            (PlaceError::Io(io::Error::other("unplugged")), "unplugged"),
        ] {
            fake.fail_place(error);
            save(&s, FILE, cx);
            fake.run_jobs(cx);
            let why = problem(&s, cx);
            assert!(why.contains(says), "{why}");
        }
        // The job breaks off.
        save(&s, FILE, cx);
        fake.drop_jobs();
        fake.run_jobs(cx);
        assert_eq!(problem(&s, cx), strings::EXPORT_BROKE_OFF);
        assert!(fake.files().is_empty());
    }
}
