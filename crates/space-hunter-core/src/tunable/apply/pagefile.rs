//! The pagefile setting, through WMI.
//!
//! The order is chosen so that there is a pagefile configured at every
//! point: new entries are written before old ones are removed. What fails
//! is put back, and if that fails too, Windows is left to manage the
//! pagefile itself, which always works.

use std::io;

use super::SetError;
use crate::tunable::facts::paging_files;
use crate::tunable::wmi::{WRITE_TIMEOUT, WmiValue, with_wmi};
use crate::tunable::{PagefileEntry, PagefileSetting};

/// The writes a change consists of. [`Wmi`] is the real one.
pub(super) trait PagefileWrites {
    /// What is configured now.
    fn configured(&self) -> io::Result<PagefileSetting>;
    fn set_automatic(&self, on: bool) -> io::Result<()>;
    /// The paths that have an entry.
    fn entries(&self) -> io::Result<Vec<String>>;
    fn create(&self, e: &PagefileEntry) -> io::Result<()>;
    fn update(&self, e: &PagefileEntry) -> io::Result<()>;
    fn delete(&self, path: &str) -> io::Result<()>;
}

pub(super) fn set(
    from: &PagefileSetting,
    to: &PagefileSetting,
    w: &dyn PagefileWrites,
) -> Result<(), SetError> {
    let Err(e) = change(to, w) else {
        return Ok(());
    };
    // WMI may still do what it was asked: only the record can undo that.
    let late = e.kind() == io::ErrorKind::TimedOut;
    if w.configured().is_ok_and(|now| now.same_as(from)) {
        return Err(if late {
            SetError::Unknown(e.to_string())
        } else {
            SetError::unchanged(e)
        });
    }
    if change(from, w).is_ok() {
        if late {
            return Err(SetError::Unknown(e.to_string()));
        }
        return Err(SetError::Failed {
            message: e.to_string(),
            rolled_back: Some(true),
        });
    }
    let automatic = change(&PagefileSetting::Automatic, w).is_ok();
    Err(SetError::Failed {
        message: if automatic {
            format!("{e}; Windows now manages the pagefile automatically")
        } else {
            format!("{e}; check the pagefile in Windows' performance options before restarting")
        },
        rolled_back: Some(false),
    })
}

fn change(to: &PagefileSetting, w: &dyn PagefileWrites) -> io::Result<()> {
    match to {
        PagefileSetting::Automatic => w.set_automatic(true)?,
        PagefileSetting::Files(files) if files.is_empty() => {
            return Err(io::Error::other("Windows needs a pagefile"));
        }
        PagefileSetting::Files(files) => {
            if w.configured()?.same_as(&PagefileSetting::Automatic) {
                w.set_automatic(false)?;
            }
            // Windows may have left entries of its own.
            let there = w.entries()?;
            for f in files {
                if there.iter().any(|p| f.is_at(p)) {
                    w.update(f)?;
                } else {
                    w.create(f)?;
                }
            }
            for p in &there {
                if !files.iter().any(|f| f.is_at(p)) {
                    w.delete(p)?;
                }
            }
        }
    }
    let now = w.configured()?;
    if now.same_as(to) {
        Ok(())
    } else {
        Err(io::Error::other(format!("Windows set {now} instead")))
    }
}

/// `Win32_ComputerSystem` and `Win32_PageFileSetting`.
pub(super) struct Wmi;

/// One entry, by its path. WQL escapes backslashes; a path is checked to
/// be `X:\pagefile.sys` before it gets here.
fn by_path(path: &str) -> io::Result<String> {
    if path.contains(['\'', '"']) {
        return Err(io::Error::other("a quote in a pagefile path"));
    }
    Ok(format!(
        "SELECT * FROM Win32_PageFileSetting WHERE Name = '{}'",
        path.replace('\\', r"\\")
    ))
}

fn sizes(e: &PagefileEntry) -> [(&'static str, WmiValue); 2] {
    [
        ("InitialSize", WmiValue::Number(e.initial_mb.into())),
        ("MaximumSize", WmiValue::Number(e.maximum_mb.into())),
    ]
}

impl PagefileWrites for Wmi {
    fn configured(&self) -> io::Result<PagefileSetting> {
        paging_files()
    }

    fn set_automatic(&self, on: bool) -> io::Result<()> {
        with_wmi(WRITE_TIMEOUT, move |s| {
            s.update(
                "SELECT * FROM Win32_ComputerSystem",
                &[("AutomaticManagedPagefile", WmiValue::Bool(on))],
            )
        })
    }

    fn entries(&self) -> io::Result<Vec<String>> {
        with_wmi(WRITE_TIMEOUT, |s| {
            let rows = s.query("SELECT * FROM Win32_PageFileSetting", &["Name"])?;
            Ok(rows
                .iter()
                .filter_map(|r| r.text("Name").map(str::to_string))
                .collect())
        })
    }

    fn create(&self, e: &PagefileEntry) -> io::Result<()> {
        let e = e.clone();
        with_wmi(WRITE_TIMEOUT, move |s| {
            let [initial, maximum] = sizes(&e);
            let name = ("Name", WmiValue::Text(e.path.clone()));
            s.create("Win32_PageFileSetting", &[name, initial, maximum])
        })
    }

    fn update(&self, e: &PagefileEntry) -> io::Result<()> {
        let (query, sizes) = (by_path(&e.path)?, sizes(e));
        with_wmi(WRITE_TIMEOUT, move |s| s.update(&query, &sizes))
    }

    fn delete(&self, path: &str) -> io::Result<()> {
        let query = by_path(path)?;
        with_wmi(WRITE_TIMEOUT, move |s| s.delete(&query))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    /// Pagefile settings kept in memory. Fails the calls listed in `fail`,
    /// counting from 0.
    struct Fake {
        automatic: RefCell<bool>,
        files: RefCell<Vec<PagefileEntry>>,
        calls: RefCell<Vec<String>>,
        fail: Box<dyn Fn(usize) -> bool>,
        kind: io::ErrorKind,
    }

    impl Fake {
        fn new(s: &PagefileSetting, fail: impl Fn(usize) -> bool + 'static) -> Self {
            let (automatic, files) = match s {
                PagefileSetting::Automatic => (true, Vec::new()),
                PagefileSetting::Files(f) => (false, f.clone()),
            };
            Fake {
                automatic: automatic.into(),
                files: files.into(),
                calls: RefCell::default(),
                fail: Box::new(fail),
                kind: io::ErrorKind::Other,
            }
        }

        fn call(&self, what: String) -> io::Result<()> {
            let mut calls = self.calls.borrow_mut();
            calls.push(what);
            if (self.fail)(calls.len() - 1) {
                Err(io::Error::new(self.kind, "injected"))
            } else {
                Ok(())
            }
        }
    }

    impl PagefileWrites for Fake {
        fn configured(&self) -> io::Result<PagefileSetting> {
            Ok(if *self.automatic.borrow() {
                PagefileSetting::Automatic
            } else {
                PagefileSetting::Files(self.files.borrow().clone())
            })
        }
        fn set_automatic(&self, on: bool) -> io::Result<()> {
            self.call(format!("automatic {on}"))?;
            *self.automatic.borrow_mut() = on;
            // Like Windows, leave an entry behind.
            *self.files.borrow_mut() = vec![PagefileEntry::system_managed(r"C:\pagefile.sys")];
            Ok(())
        }
        fn entries(&self) -> io::Result<Vec<String>> {
            Ok(self.files.borrow().iter().map(|f| f.path.clone()).collect())
        }
        fn create(&self, e: &PagefileEntry) -> io::Result<()> {
            self.call(format!("create {}", e.path))?;
            self.files.borrow_mut().push(e.clone());
            Ok(())
        }
        fn update(&self, e: &PagefileEntry) -> io::Result<()> {
            self.call(format!("update {}", e.path))?;
            for f in self.files.borrow_mut().iter_mut() {
                if f.is_at(&e.path) {
                    *f = e.clone();
                }
            }
            Ok(())
        }
        fn delete(&self, path: &str) -> io::Result<()> {
            self.call(format!("delete {path}"))?;
            self.files.borrow_mut().retain(|f| !f.is_at(path));
            Ok(())
        }
    }

    fn files(list: &[(&str, u32, u32)]) -> PagefileSetting {
        PagefileSetting::Files(
            list.iter()
                .map(|&(d, initial_mb, maximum_mb)| PagefileEntry {
                    path: format!(r"{d}:\pagefile.sys"),
                    initial_mb,
                    maximum_mb,
                })
                .collect(),
        )
    }

    fn calls(from: &PagefileSetting, to: &PagefileSetting) -> Vec<String> {
        let w = Fake::new(from, |_| false);
        set(from, to, &w).unwrap();
        w.calls.into_inner()
    }

    #[test]
    fn existing_entry_is_updated_not_duplicated() {
        assert_eq!(
            calls(
                &PagefileSetting::Automatic,
                &files(&[("C", 2048, 9000), ("D", 0, 0)])
            ),
            [
                "automatic false",
                r"update C:\pagefile.sys",
                r"create D:\pagefile.sys"
            ]
        );
    }

    #[test]
    fn steps_back_to_automatic() {
        assert_eq!(
            calls(&files(&[("C", 1, 2)]), &PagefileSetting::Automatic),
            ["automatic true"]
        );
    }

    #[test]
    fn steps_put_before_delete() {
        assert_eq!(
            calls(&files(&[("D", 1, 2)]), &files(&[("C", 1, 2)])),
            [r"create C:\pagefile.sys", r"delete D:\pagefile.sys"]
        );
    }

    #[test]
    fn failed_write_restores_previous() {
        let settings = [
            PagefileSetting::Automatic,
            files(&[("C", 100, 200)]),
            files(&[("D", 0, 0), ("E", 5, 6)]),
        ];
        for from in &settings {
            for to in &settings {
                if from.same_as(to) {
                    continue;
                }
                for n in 0..calls(from, to).len() {
                    let w = Fake::new(from, move |i| i == n);
                    let e = set(from, to, &w).unwrap_err();
                    assert!(w.configured().unwrap().same_as(from), "{from} {to} {n}");
                    assert!(!matches!(
                        e,
                        SetError::Failed {
                            rolled_back: Some(false),
                            ..
                        }
                    ));
                }
            }
        }
    }

    #[test]
    fn failed_restore_falls_back_to_automatic() {
        let (from, to) = (
            files(&[("C", 100, 200), ("D", 5, 6)]),
            files(&[("C", 50, 200), ("E", 1, 2)]),
        );
        // `create E:` fails, and then putting `C:` back.
        let w = Fake::new(&from, |i| i == 1 || i == 2);
        let e = set(&from, &to, &w).unwrap_err();
        assert!(matches!(
            e,
            SetError::Failed {
                rolled_back: Some(false),
                ..
            }
        ));
        assert_eq!(w.configured().unwrap(), PagefileSetting::Automatic);
    }

    #[test]
    fn late_answer_is_an_unknown_outcome() {
        let from = PagefileSetting::Automatic;
        let to = files(&[("C", 100, 200)]);
        // The first write has done nothing yet; the second one is put back.
        for n in [0, 1] {
            let mut w = Fake::new(&from, move |i| i == n);
            w.kind = io::ErrorKind::TimedOut;
            let e = set(&from, &to, &w).unwrap_err();
            assert!(matches!(e, SetError::Unknown(_)), "{e:?}");
            assert_eq!(w.configured().unwrap(), from);
        }
    }

    #[test]
    fn no_pagefile_is_refused() {
        let from = files(&[("C", 100, 200)]);
        let w = Fake::new(&from, |_| false);
        set(&from, &PagefileSetting::Files(Vec::new()), &w).unwrap_err();
        assert!(w.calls.borrow().is_empty());
    }

    #[test]
    fn wmi_entries_match_the_registry() {
        // Read only.
        let PagefileSetting::Files(f) = Wmi.configured().unwrap() else {
            return;
        };
        let entries = Wmi.entries().unwrap();
        assert!(f.iter().all(|f| entries.iter().any(|p| f.is_at(p))));
    }
}
