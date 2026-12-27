//! Puts a file where the user wants it. Windows only.
//!
//! The name appears only when everything is written, and nothing is replaced
//! that the user didn't agree to. The app may run as administrator while
//! other programs can change the chosen folder: then the file only goes to a
//! real folder, which is held in place meanwhile (R127).

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS, ERROR_SHARING_VIOLATION,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, MOVEFILE_REPLACE_EXISTING,
    MOVEFILE_WRITE_THROUGH, MoveFileExW,
};

use crate::cleanup::env::Environment;
use crate::cleanup::path::{eq_ignore_case, is_within, normalize};
use crate::fs::{
    Held, final_path, hold, long_path, open_entry, open_following, real_path, verbatim,
};
use crate::system::free_for_user;

const BUFFER: usize = 1 << 20;

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum Format {
    Csv,
    Html,
}

impl Format {
    /// Roughly what so many rows take. One real Volume had 149 bytes per row
    /// as CSV.
    pub fn estimate(self, rows: u64) -> u64 {
        rows.saturating_mul(match self {
            Format::Csv => 160,
            Format::Html => 250,
        })
    }

    pub fn extension(self) -> &'static str {
        match self {
            Format::Csv => "csv",
            Format::Html => "html",
        }
    }
}

#[derive(Clone, Eq, PartialEq, Debug)]
pub struct Target {
    pub file: PathBuf,
    /// The user agreed to replace this very name.
    pub replace: bool,
}

/// Where a file goes that the user named in Windows' dialog, which has asked
/// before it gives the name of a file that exists. The dialog adds no
/// extension. If one is added here, it asked about another name. So the app
/// never writes a file that Windows would run.
pub fn target(chosen: &Path, format: Format) -> Target {
    let mut name: Vec<u16> = chosen.as_os_str().encode_wide().collect();
    let ends = |ext: &str| {
        let ext: Vec<u16> = ext.encode_utf16().collect();
        let at = name.len().checked_sub(ext.len());
        at.is_some_and(|at| eq_ignore_case(&name[at..], &ext))
    };
    let has = match format {
        Format::Csv => ends(".csv"),
        Format::Html => ends(".html") || ends(".htm"),
    };
    if has {
        return Target {
            file: chosen.to_path_buf(),
            replace: true,
        };
    }
    // Windows drops them at the end of a name.
    while matches!(name.last(), Some(&u) if u == u16::from(b'.') || u == u16::from(b' ')) {
        name.pop();
    }
    name.extend(format!(".{}", format.extension()).encode_utf16());
    Target {
        file: std::ffi::OsString::from_wide(&name).into(),
        replace: false,
    }
}

#[derive(Debug)]
pub enum PlaceError {
    /// A file with this name is there already, and nobody agreed to replace
    /// it. What was written is kept until the [`NewFile`] is dropped.
    Exists,
    /// The folder is a link or lies below one, and the app is administrator.
    IsALink {
        real: PathBuf,
    },
    LittleSpace {
        needs: u64,
    },
    /// Another program has the file open. What was written is kept.
    InUse,
    Io(io::Error),
}

impl std::fmt::Display for PlaceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Exists => f.write_str("the file exists"),
            Self::IsALink { real } => write!(f, "the folder is a link to {}", real.display()),
            Self::LittleSpace { needs } => write!(f, "{needs} bytes are needed"),
            Self::InUse => f.write_str("the file is open in another program"),
            Self::Io(e) => write!(f, "I/O error: {e}"),
        }
    }
}

impl std::error::Error for PlaceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for PlaceError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// A file that isn't finished yet. It is deleted when it is dropped before
/// [`NewFile::finish`] succeeded.
pub struct NewFile {
    target: Target,
    part: PathBuf,
    /// `None` once everything is written.
    to: Option<BufWriter<File>>,
    done: bool,
    _held: Option<Held>,
}

impl NewFile {
    /// `needs` is about how many bytes will be written. Nothing is started if
    /// less than twice that is free. `elevated` allows no links (R127).
    pub fn create(target: &Target, needs: u64, elevated: bool) -> Result<Self, PlaceError> {
        let (Some(folder), Some(name)) = (target.file.parent(), target.file.file_name()) else {
            return Err(io::Error::from(io::ErrorKind::InvalidInput).into());
        };
        if free_for_user(folder)? < needs.saturating_mul(2) {
            return Err(PlaceError::LittleSpace { needs });
        }
        let held = match elevated {
            true => hold_real(folder)?,
            false => None,
        };
        let mut n = 0;
        let (part, file) = loop {
            let mut part = name.to_os_string();
            part.push(match n {
                0 => format!(".{}.part", std::process::id()),
                n => format!(".{}-{n}.part", std::process::id()),
            });
            let part = folder.join(part);
            // Nobody else may write to it or put another one in its place.
            let file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .share_mode(FILE_SHARE_READ)
                .open(long(&part));
            match file {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && n < 100 => n += 1,
                file => break (part, file?),
            }
        };
        let new = NewFile {
            target: target.clone(),
            part,
            to: Some(BufWriter::with_capacity(BUFFER, file)),
            done: false,
            _held: held,
        };
        if elevated {
            new.is_where_it_should_be(folder)?;
        }
        Ok(new)
    }

    fn is_where_it_should_be(&self, folder: &Path) -> Result<(), PlaceError> {
        let Some(to) = &self.to else { return Ok(()) };
        let mut real = real_path(to.get_ref().as_raw_handle())?;
        let last = real.iter().rposition(|&u| u == u16::from(b'\\'));
        real.truncate(last.unwrap_or(0));
        same_folder(&real, folder)
    }

    /// Whether [`NewFile::finish`] may replace a file with the chosen name.
    pub fn allow_replacing(&mut self) {
        self.target.replace = true;
    }

    /// Writes the rest to the disk, and opens the file to read it from its
    /// start. Nobody else can write to it meanwhile, and more can be added.
    pub(crate) fn read_back(&mut self) -> io::Result<File> {
        self.flush()?;
        if let Some(to) = &self.to {
            to.get_ref().sync_all()?;
        }
        File::open(long(&self.part))
    }

    /// Writes the rest to the disk and gives the file its name. After
    /// [`PlaceError::Exists`] and [`PlaceError::InUse`] it can be tried
    /// again.
    pub fn finish(&mut self) -> Result<PathBuf, PlaceError> {
        if let Some(mut to) = self.to.take() {
            to.flush()?;
            to.get_ref().sync_all()?;
        }
        let (from, to) = (wide(&self.part), wide(&self.target.file));
        let how = match self.target.replace {
            true => MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            false => MOVEFILE_WRITE_THROUGH,
        };
        // SAFETY: both are NUL terminated.
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), how) } != 0 {
            self.done = true;
            return Ok(self.target.file.clone());
        }
        let e = io::Error::last_os_error();
        Err(match e.raw_os_error().map(|code| code as u32) {
            Some(ERROR_ALREADY_EXISTS | ERROR_FILE_EXISTS) => PlaceError::Exists,
            Some(ERROR_SHARING_VIOLATION) => PlaceError::InUse,
            Some(ERROR_ACCESS_DENIED) if is_in_use(&self.target.file) => PlaceError::InUse,
            _ => PlaceError::Io(e),
        })
    }
}

impl Write for NewFile {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match &mut self.to {
            Some(to) => to.write(bytes),
            None => Err(io::Error::other("already finished")),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.to.as_mut().map_or(Ok(()), Write::flush)
    }
}

impl Drop for NewFile {
    fn drop(&mut self) {
        if let Some(to) = self.to.take() {
            // Without writing what is still in the buffer.
            drop(to.into_parts());
        }
        if !self.done {
            let _ = fs::remove_file(long(&self.part));
        }
    }
}

/// Holds a folder in place, if it is where its name says.
fn hold_real(folder: &Path) -> Result<Option<Held>, PlaceError> {
    let path: Vec<u16> = folder.as_os_str().encode_wide().collect();
    let real = real_path(open_following(&with_backslash(&path), FILE_READ_ATTRIBUTES)?.raw())?;
    same_folder(&real, folder)?;
    // Folders of other computers are not held: a server keeps to its own
    // rules.
    let Ok(path) = normalize(&path) else {
        return Ok(None);
    };
    match hold(&path)? {
        Some(held) => Ok(Some(held)),
        // It became one just now.
        None => Err(PlaceError::IsALink {
            real: path_of(&real),
        }),
    }
}

/// Without upper and lower case, short names and a backslash at the end.
fn same_folder(real: &[u16], folder: &Path) -> Result<(), PlaceError> {
    let named: Vec<u16> = folder.as_os_str().encode_wide().collect();
    let named = normalize(&named)
        .map(|n| long_path(&n).unwrap_or(n))
        .unwrap_or(named);
    let real_form = normalize(real).unwrap_or_else(|_| real.to_vec());
    let trim = |p: &[u16]| {
        let end = p.iter().rposition(|&u| u != u16::from(b'\\'));
        p[..end.map_or(0, |i| i + 1)].to_vec()
    };
    if eq_ignore_case(&trim(&real_form), &trim(&named)) {
        Ok(())
    } else {
        Err(PlaceError::IsALink {
            real: path_of(real),
        })
    }
}

fn path_of(wide: &[u16]) -> PathBuf {
    std::ffi::OsString::from_wide(wide).into()
}

fn with_backslash(path: &[u16]) -> Vec<u16> {
    let mut path = path.to_vec();
    if path.last() != Some(&u16::from(b'\\')) {
        path.push(u16::from(b'\\'));
    }
    path
}

/// In the form that has no limit of 260 units.
fn long(path: &Path) -> PathBuf {
    let path: Vec<u16> = path.as_os_str().encode_wide().collect();
    path_of(&verbatim(&path))
}

fn wide(path: &Path) -> Vec<u16> {
    let path: Vec<u16> = path.as_os_str().encode_wide().collect();
    let mut path = verbatim(&path);
    path.push(0);
    path
}

/// Whether another program keeps this file from being replaced.
fn is_in_use(file: &Path) -> bool {
    let path: Vec<u16> = file.as_os_str().encode_wide().collect();
    let code = open_entry(&path, DELETE)
        .err()
        .and_then(|e| e.raw_os_error());
    code == Some(ERROR_SHARING_VIOLATION as i32)
}

/// Whether a cloud service takes what is in the folder of this file off the
/// PC. Only services that tell Windows about themselves are known, and
/// OneDrive.
pub fn is_synced(file: &Path) -> bool {
    let Some(folder) = file.parent() else {
        return false;
    };
    let path: Vec<u16> = folder.as_os_str().encode_wide().collect();
    let named = normalize(&path).ok();
    // A link may lead there.
    let real = open_following(&with_backslash(&path), FILE_READ_ATTRIBUTES)
        .and_then(|h| final_path(&h))
        .ok();
    [named, real].into_iter().flatten().any(|path| {
        let Some(volume) = path.get(..2) else {
            return false;
        };
        let root = format!("{}\\", String::from_utf16_lossy(volume));
        let roots = Environment::detect(&root).sync_roots;
        roots.iter().any(|root| is_within(&path, root))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleanup::delete::tests::{Fixture, junction};

    fn at(file: PathBuf, replace: bool) -> Target {
        Target { file, replace }
    }

    fn names(folder: &Path) -> Vec<String> {
        let entries = fs::read_dir(folder).unwrap();
        let mut names: Vec<String> = entries
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn save(target: &Target, elevated: bool) -> Result<PathBuf, PlaceError> {
        let mut new = NewFile::create(target, 10, elevated)?;
        new.write_all(b"new")?;
        new.finish()
    }

    #[test]
    fn extension_is_added_when_missing() {
        for (chosen, format, file, replace) in [
            (r"C:\x\a", Format::Csv, r"C:\x\a.csv", false),
            (r"C:\x\a.v2", Format::Csv, r"C:\x\a.v2.csv", false),
            (r"C:\x\a.CSV", Format::Csv, r"C:\x\a.CSV", true),
            (r"C:\x\a.txt", Format::Csv, r"C:\x\a.txt.csv", false),
            (r"C:\x\a.", Format::Csv, r"C:\x\a.csv", false),
            (r"C:\x\a.exe", Format::Html, r"C:\x\a.exe.html", false),
            (r"C:\x\a.htm", Format::Html, r"C:\x\a.htm", true),
            (r"C:\x\a.HTML", Format::Html, r"C:\x\a.HTML", true),
            (r"C:\x\a.csv", Format::Html, r"C:\x\a.csv.html", false),
        ] {
            let t = target(Path::new(chosen), format);
            assert_eq!(t, at(file.into(), replace), "{chosen}");
        }
    }

    #[test]
    fn an_added_extension_asks_again() {
        let f = Fixture::new("export-ext");
        let old = f.file("a.csv", 5);
        let result = save(&target(&f.path("a"), Format::Csv), false);
        assert!(matches!(result, Err(PlaceError::Exists)), "{result:?}");
        assert_eq!(fs::read(&old).unwrap().len(), 5);
        assert_eq!(names(&f.path("")), ["a.csv"]);
    }

    #[test]
    fn never_replaces_without_a_yes() {
        let f = Fixture::new("export-yes");
        let file = f.file("a.csv", 5);
        let mut new = NewFile::create(&at(file.clone(), false), 10, false).unwrap();
        new.write_all(b"new").unwrap();
        for _ in 0..2 {
            assert!(matches!(new.finish(), Err(PlaceError::Exists)));
            assert_eq!(fs::read(&file).unwrap(), [7; 5]);
        }
        // After a yes nothing has to be written twice.
        new.allow_replacing();
        assert_eq!(new.finish().unwrap(), file);
        drop(new);
        assert_eq!(fs::read(&file).unwrap(), b"new");
        assert_eq!(names(&f.path("")), ["a.csv"]);
    }

    #[test]
    fn replaces_after_a_yes() {
        let f = Fixture::new("export-replace");
        let file = f.file("a.csv", 5);
        for elevated in [false, true] {
            save(&at(file.clone(), true), elevated).unwrap();
            assert_eq!(fs::read(&file).unwrap(), b"new");
        }
        assert_eq!(names(&f.path("")), ["a.csv"]);
    }

    #[test]
    fn the_name_appears_only_when_all_is_written() {
        let f = Fixture::new("export-name");
        let file = f.path("a.csv");
        let mut new = NewFile::create(&at(file.clone(), false), 10, false).unwrap();
        new.write_all(&vec![1; 3 * BUFFER]).unwrap();
        assert!(!file.exists());
        let part = names(&f.path(""));
        assert_eq!(part, [format!("a.csv.{}.part", std::process::id())]);
        new.finish().unwrap();
        assert_eq!(names(&f.path("")), ["a.csv"]);
        assert_eq!(fs::metadata(&file).unwrap().len(), 3 * BUFFER as u64);
    }

    #[test]
    fn dropping_it_leaves_nothing() {
        for elevated in [false, true] {
            let f = Fixture::new("export-drop");
            let mut new = NewFile::create(&at(f.path("a.csv"), false), 10, elevated).unwrap();
            new.write_all(&vec![1; BUFFER + 5]).unwrap();
            drop(new);
            assert!(names(&f.path("")).is_empty());
        }
    }

    #[test]
    fn a_taken_part_name_is_left_alone() {
        let f = Fixture::new("export-part");
        let taken = f.file(&format!("a.csv.{}.part", std::process::id()), 5);
        save(&at(f.path("a.csv"), false), false).unwrap();
        assert_eq!(fs::read(&taken).unwrap(), [7; 5]);
        assert_eq!(names(&f.path("")).len(), 2);
    }

    #[test]
    fn a_link_with_the_chosen_name_is_replaced_not_followed() {
        let mut f = Fixture::new("export-link");
        let other = f.file("other.txt", 5);
        let file = f.path("a.csv");
        fs::hard_link(&other, &file).unwrap();
        save(&at(file.clone(), true), true).unwrap();
        assert_eq!(fs::read(&other).unwrap(), [7; 5]);
        assert_eq!(fs::read(&file).unwrap(), b"new");
        // Needs a right that not everyone has.
        if f.mklink("/D", "folder-link", &f.path("")) {
            fs::remove_dir(f.path("folder-link")).unwrap();
            let link = f.path("b.csv");
            std::os::windows::fs::symlink_file(&other, &link).unwrap();
            save(&at(link.clone(), true), true).unwrap();
            assert_eq!(fs::read(&other).unwrap(), [7; 5]);
            assert!(fs::symlink_metadata(&link).unwrap().is_file());
        }
    }

    #[test]
    fn a_folder_that_is_a_link_is_refused_as_administrator() {
        let mut f = Fixture::new("export-junction");
        let real = f.mkdir("real");
        let link = f.path("link");
        junction(&link, &real);
        f.add_link(link.clone());
        let result = save(&at(link.join("a.csv"), false), true);
        let Err(PlaceError::IsALink { real: named }) = result else {
            panic!("{result:?}");
        };
        assert_eq!(named, real);
        assert!(names(&real).is_empty());
        // The folder that was named is accepted.
        save(&at(named.join("a.csv"), false), true).unwrap();
    }

    #[test]
    fn a_link_further_up_is_refused_too() {
        let mut f = Fixture::new("export-above");
        let inside = f.mkdir(r"real\inside");
        let link = f.path("link");
        junction(&link, &f.path("real"));
        f.add_link(link.clone());
        let result = save(&at(link.join(r"inside\a.csv"), false), true);
        assert!(
            matches!(&result, Err(PlaceError::IsALink { real }) if *real == inside),
            "{result:?}"
        );
        assert!(names(&inside).is_empty());
    }

    #[test]
    fn links_work_without_administrator() {
        let mut f = Fixture::new("export-user");
        let real = f.mkdir("real");
        let link = f.path("link");
        junction(&link, &real);
        f.add_link(link.clone());
        let file = link.join("a.csv");
        assert_eq!(save(&at(file.clone(), false), false).unwrap(), file);
        assert_eq!(names(&real), ["a.csv"]);
    }

    #[test]
    fn the_folder_cannot_be_moved_meanwhile() {
        let f = Fixture::new("export-held");
        let folder = f.mkdir(r"up\here");
        let new = NewFile::create(&at(folder.join("a.csv"), false), 10, true).unwrap();
        assert!(fs::rename(&folder, f.path(r"up\there")).is_err());
        assert!(fs::rename(f.path("up"), f.path("down")).is_err());
        drop(new);
        fs::rename(&folder, f.path(r"up\there")).unwrap();
    }

    #[test]
    fn upper_and_lower_case_are_the_same_folder() {
        let f = Fixture::new("export-case");
        let folder = f.mkdir("Folder");
        let other = PathBuf::from(folder.to_str().unwrap().to_uppercase());
        save(&at(other.join("a.csv"), false), true).unwrap();
        assert_eq!(names(&folder), ["a.csv"]);
    }

    #[test]
    fn an_open_target_says_so() {
        let f = Fixture::new("export-open");
        let file = f.file("a.csv", 5);
        // As Excel does.
        let open = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&file)
            .unwrap();
        let mut new = NewFile::create(&at(file.clone(), true), 10, false).unwrap();
        new.write_all(b"new").unwrap();
        let result = new.finish();
        assert!(matches!(result, Err(PlaceError::InUse)), "{result:?}");
        drop(open);
        new.finish().unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"new");
    }

    #[test]
    fn a_read_only_target_stays() {
        let f = Fixture::new("export-ro");
        let file = f.file("a.csv", 5);
        let set = |on: bool| {
            let mut p = fs::metadata(&file).unwrap().permissions();
            p.set_readonly(on);
            fs::set_permissions(&file, p).unwrap();
        };
        set(true);
        let result = save(&at(file.clone(), true), false);
        assert!(matches!(result, Err(PlaceError::Io(_))), "{result:?}");
        assert_eq!(names(&f.path("")), ["a.csv"]);
        set(false);
        assert_eq!(fs::read(&file).unwrap(), [7; 5]);
    }

    #[test]
    fn little_space_starts_nothing() {
        let f = Fixture::new("export-space");
        let target = at(f.path("a.csv"), false);
        let result = NewFile::create(&target, u64::MAX / 4, false);
        assert!(matches!(result, Err(PlaceError::LittleSpace { .. })));
        assert!(names(&f.path("")).is_empty());
    }

    #[test]
    fn a_missing_folder_is_an_error() {
        let f = Fixture::new("export-missing");
        for elevated in [false, true] {
            let result = save(&at(f.path(r"no\a.csv"), false), elevated);
            assert!(matches!(result, Err(PlaceError::Io(_))), "{result:?}");
        }
    }

    #[test]
    fn long_paths_work() {
        let f = Fixture::new("export-long");
        let mut folder = f.path("");
        while folder.as_os_str().len() < 300 {
            folder.push("a folder with a long name");
        }
        fs::create_dir_all(long(&folder)).unwrap();
        for elevated in [false, true] {
            save(&at(folder.join("a.csv"), true), elevated).unwrap();
        }
        assert_eq!(fs::read(long(&folder.join("a.csv"))).unwrap(), b"new");
        fs::remove_dir_all(long(&f.path("a folder with a long name"))).unwrap();
    }

    #[test]
    fn a_plain_folder_is_not_synced() {
        let f = Fixture::new("export-sync");
        assert!(!is_synced(&f.path("a.csv")));
        assert!(!is_synced(Path::new(r"\\server\share\a.csv")));
        assert!(!is_synced(Path::new("a.csv")));
    }
}
