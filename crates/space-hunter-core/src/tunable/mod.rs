//! Tunables: space Windows reserves that a system setting can shrink.
//!
//! The parts that decide are pure and build on every OS. Nothing here is
//! changed outside a Cleanup Plan, except to put back a recorded value.

#[cfg(windows)]
pub(crate) mod apply;
#[cfg(windows)]
pub(crate) mod command;
#[cfg(windows)]
mod facts;
pub mod parse;
pub(crate) mod propose;
#[cfg(windows)]
pub(crate) mod reg;
#[cfg(windows)]
mod reserved;
pub mod revert;
#[cfg(windows)]
mod wmi;

#[cfg(windows)]
pub use facts::read_facts;
pub use propose::*;

use std::fmt;

use serde::{Deserialize, Serialize};

/// Which Tunable.
#[derive(Clone, Debug, Eq, PartialEq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TunableId {
    Hibernation,
    Pagefile,
    SystemRestore,
    ReservedStorage,
    RecycleBinLimit,
    /// A WSL or Docker disk, by its normalized path.
    VirtualDisk(String),
}

/// What a Tunable is set to.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TunableValue {
    Hibernation(HibernationMode),
    Pagefile(PagefileSetting),
    /// The System Restore or Recycle Bin limit. `None` is no limit for the
    /// first and Windows' default for the second.
    MaxBytes(#[serde(with = "limit")] Option<u64>),
    /// Reserved Storage.
    Enabled(bool),
    /// A virtual disk's Allocated Size.
    FileSize(u64),
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HibernationMode {
    Off,
    /// Only Fast Startup works.
    Reduced,
    /// `percent` of RAM; 0 is Windows' default size.
    Full {
        percent: u8,
    },
}

/// The whole machine's pagefile setting, since Windows keeps it as one list.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PagefileSetting {
    /// Windows chooses the Volume and the size.
    Automatic,
    /// These files; an empty list is no pagefile.
    Files(Vec<PagefileEntry>),
}

/// One configured pagefile. Both sizes 0 means system-managed.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PagefileEntry {
    pub path: String,
    pub initial_mb: u32,
    pub maximum_mb: u32,
}

impl PagefileEntry {
    pub fn system_managed(path: &str) -> Self {
        PagefileEntry {
            path: path.to_string(),
            initial_mb: 0,
            maximum_mb: 0,
        }
    }

    pub fn is_system_managed(&self) -> bool {
        self.initial_mb == 0 && self.maximum_mb == 0
    }

    /// Whether this is the same file as `path`, going by its name.
    pub fn is_at(&self, path: &str) -> bool {
        self.path.eq_ignore_ascii_case(path)
    }
}

impl PagefileSetting {
    /// Whether both configure the same, whatever the case and order of the
    /// paths.
    pub fn same_as(&self, other: &PagefileSetting) -> bool {
        match (self, other) {
            (PagefileSetting::Automatic, PagefileSetting::Automatic) => true,
            (PagefileSetting::Files(a), PagefileSetting::Files(b)) => {
                a.len() == b.len()
                    && a.iter().all(|x| {
                        b.iter().any(|y| {
                            x.is_at(&y.path)
                                && (x.initial_mb, x.maximum_mb) == (y.initial_mb, y.maximum_mb)
                        })
                    })
            }
            _ => false,
        }
    }
}

impl TunableValue {
    /// Whether both are the same setting. Unlike `==`, pagefile paths
    /// compare without regard to case or order.
    pub fn same_as(&self, other: &TunableValue) -> bool {
        match (self, other) {
            (TunableValue::Pagefile(a), TunableValue::Pagefile(b)) => a.same_as(b),
            _ => self == other,
        }
    }
}

impl fmt::Display for TunableId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TunableId::Hibernation => f.write_str("hibernation"),
            TunableId::Pagefile => f.write_str("pagefile"),
            TunableId::SystemRestore => f.write_str("system_restore"),
            TunableId::ReservedStorage => f.write_str("reserved_storage"),
            TunableId::RecycleBinLimit => f.write_str("recycle_bin_limit"),
            TunableId::VirtualDisk(path) => write!(f, "virtual_disk:{path}"),
        }
    }
}

impl fmt::Display for HibernationMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HibernationMode::Off => f.write_str("off"),
            HibernationMode::Reduced => f.write_str("reduced"),
            HibernationMode::Full { percent: 0 } => f.write_str("full"),
            HibernationMode::Full { percent } => write!(f, "full ({percent}% of RAM)"),
        }
    }
}

impl fmt::Display for PagefileSetting {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let files = match self {
            PagefileSetting::Automatic => return f.write_str("automatic"),
            PagefileSetting::Files(files) if files.is_empty() => return f.write_str("none"),
            PagefileSetting::Files(files) => files,
        };
        for (i, e) in files.iter().enumerate() {
            f.write_str(if i > 0 { ", " } else { "" })?;
            if e.is_system_managed() {
                write!(f, "{} system-managed", e.path)?;
            } else {
                write!(f, "{} {}-{} MB", e.path, e.initial_mb, e.maximum_mb)?;
            }
        }
        Ok(())
    }
}

/// Exact, for the log and error messages; sizes are in bytes.
impl fmt::Display for TunableValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TunableValue::Hibernation(m) => m.fmt(f),
            TunableValue::Pagefile(p) => p.fmt(f),
            TunableValue::MaxBytes(None) => f.write_str("no set limit"),
            TunableValue::MaxBytes(Some(n)) => write!(f, "at most {n} bytes"),
            TunableValue::Enabled(on) => f.write_str(if *on { "on" } else { "off" }),
            TunableValue::FileSize(n) => write!(f, "{n} bytes"),
        }
    }
}

/// One change a Cleanup Plan makes: `from` is the value the user saw.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TunableChange {
    pub id: TunableId,
    pub from: TunableValue,
    pub to: TunableValue,
}

/// TOML has no null and no integers above `i64::MAX`.
mod limit {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    const NONE: &str = "none";

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Raw {
        Bytes(u64),
        Text(String),
    }

    pub fn serialize<S: Serializer>(v: &Option<u64>, s: S) -> Result<S::Ok, S::Error> {
        match v {
            Some(n) => s.serialize_u64(*n),
            None => s.serialize_str(NONE),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
        match Raw::deserialize(d)? {
            Raw::Bytes(n) => Ok(Some(n)),
            Raw::Text(t) if t == NONE => Ok(None),
            Raw::Text(t) => Err(D::Error::custom(format!("`{t}` is not a size"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Doc {
        id: TunableId,
        value: TunableValue,
    }

    #[test]
    fn values_round_trip_through_toml() {
        use HibernationMode::*;
        use TunableValue as V;
        let files = PagefileSetting::Files(vec![
            PagefileEntry::system_managed(r"C:\pagefile.sys"),
            PagefileEntry {
                path: r"D:\page file.sys".into(),
                initial_mb: 1024,
                maximum_mb: 4096,
            },
        ]);
        for (id, value) in [
            (TunableId::Hibernation, V::Hibernation(Off)),
            (TunableId::Hibernation, V::Hibernation(Reduced)),
            (TunableId::Hibernation, V::Hibernation(Full { percent: 75 })),
            (TunableId::Pagefile, V::Pagefile(PagefileSetting::Automatic)),
            (TunableId::Pagefile, V::Pagefile(files)),
            (
                TunableId::Pagefile,
                V::Pagefile(PagefileSetting::Files(vec![])),
            ),
            (TunableId::SystemRestore, V::MaxBytes(None)),
            (TunableId::RecycleBinLimit, V::MaxBytes(Some(5 << 30))),
            (TunableId::ReservedStorage, V::Enabled(true)),
            (
                TunableId::VirtualDisk(r"C:\w\ext4.vhdx".into()),
                V::FileSize(7),
            ),
        ] {
            let doc = Doc { id, value };
            let text = toml::to_string(&doc).unwrap();
            assert_eq!(toml::from_str::<Doc>(&text).unwrap(), doc, "{text}");
        }
        assert!(
            toml::from_str::<Doc>("id = \"system_restore\"\nvalue = { max_bytes = \"lots\" }")
                .is_err()
        );
    }

    #[test]
    fn pagefile_settings_compare_without_case_or_order() {
        let e = PagefileEntry::system_managed;
        let a = PagefileSetting::Files(vec![e(r"C:\pagefile.sys"), e(r"D:\pagefile.sys")]);
        let b = PagefileSetting::Files(vec![e(r"d:\PAGEFILE.sys"), e(r"c:\pagefile.sys")]);
        assert!(a.same_as(&b));
        assert!(!a.same_as(&PagefileSetting::Automatic));
        assert!(!a.same_as(&PagefileSetting::Files(vec![e(r"C:\pagefile.sys")])));
        let mut c = b.clone();
        if let PagefileSetting::Files(f) = &mut c {
            f[0].maximum_mb = 5;
        }
        assert!(!a.same_as(&c));
    }
}
