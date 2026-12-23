//! What each Tunable could be changed to, from facts about the machine.
//! Pure: reading the facts is `facts.rs`, changing anything is `apply`.

use super::parse::{percent_of, round_up};
use super::{HibernationMode, PagefileEntry, PagefileSetting, TunableId, TunableValue};

const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;

/// One thing read from Windows, or why it could not be.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Fact<T> {
    Known(T),
    NeedsElevation,
    Unsupported,
    Failed(String),
}

/// What was read about one Volume and the machine, without any judgement.
#[derive(Clone, Debug)]
pub struct Facts {
    pub volume: VolumeFacts,
    pub elevated: bool,
    /// False when running as another account than the one signed in (R33),
    /// or when that cannot be told.
    pub session_user: bool,
    pub ram_bytes: u64,
    /// The most memory committed at once since Windows started.
    pub commit_peak_bytes: u64,
    pub hibernation: Fact<HibernationFacts>,
    pub pagefile: Fact<PagefileFacts>,
    /// `None` when the Volume has no shadow copy storage.
    pub shadow: Fact<Option<ShadowFacts>>,
    pub reserved: Fact<ReservedFacts>,
    pub bin: Fact<BinFacts>,
    pub disks: Vec<DiskFacts>,
}

#[derive(Clone, Debug)]
pub struct VolumeFacts {
    /// `C:\`
    pub root: String,
    pub total_bytes: u64,
    /// Windows is on it.
    pub has_windows: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HibernationFacts {
    pub enabled: bool,
    /// Whether the machine can hibernate now, which a reduced file does not
    /// allow.
    pub can_hibernate: bool,
    /// The configured size as a percentage of RAM; 0 is the default.
    pub percent: u8,
    /// The size of `hiberfil.sys`; 0 when there is none.
    pub file_bytes: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PagefileFacts {
    pub setting: PagefileSetting,
    /// The files Windows made at startup, with their sizes now.
    pub in_use: Vec<(String, u64)>,
    /// Windows could not create the configured file and made a temporary one.
    pub temporary: bool,
    /// `CrashDumpEnabled`: 1 complete, 2 kernel, 3 small, 7 automatic.
    pub crash_dump: u32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShadowFacts {
    /// `None` is no limit.
    pub max: Option<u64>,
    pub allocated: u64,
    pub used: u64,
    pub copies: u32,
    /// The Volume keeps its shadow copies on itself.
    pub on_same_volume: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReservedFacts {
    pub enabled: bool,
    /// What Windows records as its size; undocumented, so only "about".
    pub about_bytes: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BinFacts {
    /// `None` is Windows' default.
    pub max: Option<u64>,
    pub used: u64,
    /// Group Policy sets the limit or turns the bin off.
    pub policy: bool,
    /// Deletes skip the bin (`NukeOnDelete`).
    pub nuke: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DiskFacts {
    pub path: String,
    pub name: String,
    pub allocated: u64,
    pub state: DiskState,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum DiskState {
    Ready,
    InUse,
    Sparse,
    Compressed,
    Encrypted,
    /// Of fixed size, or a differencing disk.
    NotExpandable,
    /// A link leads to it.
    Redirected,
    Missing,
    /// It could not be opened for another reason.
    Unreadable,
}

/// One Tunable: what it is set to and what it could be.
#[derive(Clone, Debug)]
pub struct TunableState {
    pub id: TunableId,
    pub name: String,
    pub description: String,
    /// Changing it needs admin rights.
    pub elevated: bool,
    /// `None` when it could not be read; see `blocked`.
    pub current: Option<TunableValue>,
    /// What it takes up now.
    pub current_bytes: Option<u64>,
    /// Smallest change first; empty when blocked or nothing is worth it.
    pub choices: Vec<Choice>,
    pub recommended: Option<usize>,
    pub blocked: Option<Blocked>,
    pub reversible: Reversible,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Choice {
    /// For a virtual disk this is `FileSize(0)`: as small as it gets.
    pub value: TunableValue,
    /// Bytes given back; `None` is unknown until it has run.
    pub gain: Option<u64>,
    /// Takes effect, and gives the space back, after a restart.
    pub restart: bool,
    pub loses: Vec<Loss>,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Reversible {
    Yes,
    /// The setting can be put back, what was deleted cannot.
    SettingOnly,
    NothingToRevert,
}

/// What the user gives up.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Loss {
    Hibernate,
    FastStartup,
    /// Restore points may be deleted for good, of the `copies` there are.
    OldestRestorePoints {
        copies: u32,
    },
    /// Updates may fail when the Volume is nearly full.
    UpdateSpaceGuarantee,
    /// After a crash there may be no memory dump to examine.
    CrashDumpMayNotFit,
}

impl Loss {
    /// Whether both are the same kind of loss, whatever the numbers.
    pub fn same_kind(&self, other: &Loss) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }
}

impl std::fmt::Display for Loss {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Loss::Hibernate => "the PC can no longer hibernate",
            Loss::FastStartup => "Fast Startup no longer works",
            Loss::OldestRestorePoints { copies } => {
                return write!(
                    f,
                    "the oldest of {copies} restore points may be deleted for good"
                );
            }
            Loss::UpdateSpaceGuarantee => "updates may fail when the drive is nearly full",
            Loss::CrashDumpMayNotFit => "after a crash there may be no memory dump",
        })
    }
}

/// Why a Tunable cannot be changed now.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Blocked {
    /// Reading it needs admin rights.
    NeedsElevation,
    Unsupported,
    /// It belongs to the signed-in user, and this is another account (R33).
    OtherUser,
    Policy,
    ReadFailed(String),
    /// The space is on another Volume.
    WrongVolume,
    /// Windows could not create the configured pagefile, so changing its
    /// size frees nothing.
    TemporaryPagefile,
    /// An earlier change waits for a restart.
    RestartPending,
    InUse,
    Sparse,
    Compressed,
    Encrypted,
    NotExpandable,
    Redirected,
    /// Under a user's Protected Path.
    Protected,
}

impl std::fmt::Display for Blocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Blocked::NeedsElevation => "it needs administrator rights",
            Blocked::Unsupported => "this Windows does not support it",
            Blocked::OtherUser => {
                "it belongs to the signed-in user, and Space Hunter runs as another account"
            }
            Blocked::Policy => "your organization manages it",
            Blocked::ReadFailed(e) => return write!(f, "it could not be read: {e}"),
            Blocked::WrongVolume => "its space is on another drive",
            Blocked::TemporaryPagefile => {
                "Windows could not create the configured pagefile and uses a temporary one"
            }
            Blocked::RestartPending => "an earlier change takes effect after a restart",
            Blocked::InUse => "it is in use",
            Blocked::Sparse => "it is a sparse file, which gives space back by itself",
            Blocked::Compressed => "it is compressed by Windows",
            Blocked::Encrypted => "it is encrypted by Windows",
            Blocked::NotExpandable => "it is not a disk that grows as needed",
            Blocked::Redirected => "a link leads to it from another place",
            Blocked::Protected => "it is under a Protected Path",
        })
    }
}

/// Windows' smallest size limit for shadow copy storage.
pub(crate) const MIN_SHADOW: u64 = 320 * MIB;
/// Pagefile sizes are rounded up to this.
const PAGEFILE_STEP: u64 = 256 * MIB;
/// A pagefile change that saves less is not proposed (R26).
const PAGEFILE_MIN_GAIN: u64 = GIB;

/// Every Tunable that concerns the Volume, with its choices.
pub fn propose(facts: &Facts) -> Vec<TunableState> {
    let mut out = Vec::new();
    if facts.volume.has_windows {
        out.push(hibernation(facts));
    }
    out.extend(pagefile(facts));
    out.extend(system_restore(facts));
    if facts.volume.has_windows {
        out.push(reserved_storage(facts));
    }
    out.push(recycle_bin(facts));
    out.extend(facts.disks.iter().filter_map(|d| virtual_disk(facts, d)));
    out
}

fn state(id: TunableId, name: &str, description: &str) -> TunableState {
    TunableState {
        id,
        name: name.into(),
        description: description.into(),
        elevated: true,
        current: None,
        current_bytes: None,
        choices: Vec::new(),
        recommended: None,
        blocked: None,
        reversible: Reversible::Yes,
    }
}

/// The value, or why there is none.
fn known<T>(fact: &Fact<T>) -> Result<&T, Blocked> {
    match fact {
        Fact::Known(v) => Ok(v),
        Fact::NeedsElevation => Err(Blocked::NeedsElevation),
        Fact::Unsupported => Err(Blocked::Unsupported),
        Fact::Failed(m) => Err(Blocked::ReadFailed(m.clone())),
    }
}

impl HibernationFacts {
    pub fn mode(&self) -> HibernationMode {
        if !self.enabled || self.file_bytes == 0 {
            HibernationMode::Off
        } else if self.can_hibernate {
            HibernationMode::Full {
                percent: self.percent,
            }
        } else {
            HibernationMode::Reduced
        }
    }
}

fn hibernation(facts: &Facts) -> TunableState {
    let mut s = state(
        TunableId::Hibernation,
        "Hibernation file",
        "Space Windows keeps to save memory in when the PC hibernates or uses Fast Startup.",
    );
    let h = match known(&facts.hibernation) {
        Ok(h) => h,
        Err(b) => {
            s.blocked = Some(b);
            return s;
        }
    };
    let mode = h.mode();
    s.current = Some(TunableValue::Hibernation(mode));
    s.current_bytes = Some(h.file_bytes);
    if let HibernationMode::Full { .. } = mode {
        // A reduced file is 20% of RAM unless configured otherwise.
        let reduced = h.file_bytes.saturating_sub(percent_of(facts.ram_bytes, 20));
        if reduced > 0 {
            s.choices.push(Choice {
                value: TunableValue::Hibernation(HibernationMode::Reduced),
                gain: Some(reduced),
                restart: false,
                loses: vec![Loss::Hibernate],
            });
            s.recommended = Some(0);
        }
    }
    if mode != HibernationMode::Off {
        let mut loses = vec![Loss::FastStartup];
        if mode != HibernationMode::Reduced {
            loses.insert(0, Loss::Hibernate);
        }
        s.choices.push(Choice {
            value: TunableValue::Hibernation(HibernationMode::Off),
            gain: Some(h.file_bytes),
            restart: false,
            loses,
        });
    }
    s
}

fn on_volume(path: &str, root: &str) -> bool {
    path.get(..root.len())
        .is_some_and(|p| p.eq_ignore_ascii_case(root))
}

/// How large the pagefile has to start (R26), in bytes.
fn pagefile_need(facts: &Facts, crash_dump: u32) -> u64 {
    let ram = facts.ram_bytes;
    let committed = facts.commit_peak_bytes.saturating_sub(ram);
    let mut need = (ram / 8).min(32 * GIB).max(committed + committed / 4);
    if crash_dump == 1 {
        need = need.max(ram + 257 * MIB);
    }
    round_up(need, PAGEFILE_STEP)
}

/// Whether the files in use on the Volume are not what is configured there.
fn restart_pending(p: &PagefileFacts, root: &str) -> bool {
    let PagefileSetting::Files(files) = &p.setting else {
        return false;
    };
    let here = |path: &str| on_volume(path, root);
    let as_configured = |e: &PagefileEntry| {
        p.in_use.iter().any(|(path, bytes)| {
            let mb = bytes / MIB;
            e.is_at(path)
                && (e.is_system_managed()
                    || (mb + 1 >= u64::from(e.initial_mb) && mb <= u64::from(e.maximum_mb) + 1))
        })
    };
    files.iter().any(|e| here(&e.path) && !as_configured(e))
        || p.in_use
            .iter()
            .any(|(path, _)| here(path) && !files.iter().any(|e| e.is_at(path)))
}

fn pagefile(facts: &Facts) -> Option<TunableState> {
    let mut s = state(
        TunableId::Pagefile,
        "Pagefile",
        "Disk space Windows uses as extra memory. A smaller starting size frees space, and it can still grow when needed.",
    );
    let p = match known(&facts.pagefile) {
        Ok(p) => p,
        Err(b) => {
            s.blocked = Some(b);
            return facts.volume.has_windows.then_some(s);
        }
    };
    let root = &facts.volume.root;
    let in_use = p.in_use.iter().find(|(path, _)| on_volume(path, root));
    let configured = match &p.setting {
        PagefileSetting::Automatic => None,
        PagefileSetting::Files(f) => f.iter().find(|e| on_volume(&e.path, root)),
    };
    if in_use.is_none() && configured.is_none() {
        return None;
    }
    s.current = Some(TunableValue::Pagefile(p.setting.clone()));
    s.current_bytes = in_use.map(|(_, b)| *b);
    if p.temporary {
        s.blocked = Some(Blocked::TemporaryPagefile);
        return Some(s);
    }
    if restart_pending(p, root) {
        s.blocked = Some(Blocked::RestartPending);
        return Some(s);
    }
    let Some((path, bytes)) = in_use else {
        return Some(s);
    };
    let target = pagefile_need(facts, p.crash_dump);
    // The next start already shrinks it to its configured size.
    let at_start = match configured {
        Some(e) if !e.is_system_managed() => (*bytes).min(u64::from(e.initial_mb) * MIB),
        _ => *bytes,
    };
    let gain = at_start.saturating_sub(target);
    if gain < PAGEFILE_MIN_GAIN {
        return Some(s);
    }
    let mb = |bytes: u64| u32::try_from(bytes.div_ceil(MIB)).unwrap_or(u32::MAX);
    let entry = PagefileEntry {
        path: path.clone(),
        initial_mb: mb(target),
        maximum_mb: mb(*bytes).max(configured.map_or(0, |e| e.maximum_mb)),
    };
    let files = match &p.setting {
        // The other files Windows chose stay, now by name.
        PagefileSetting::Automatic => p
            .in_use
            .iter()
            .map(|(other, _)| {
                if entry.is_at(other) {
                    entry.clone()
                } else {
                    PagefileEntry::system_managed(other)
                }
            })
            .collect(),
        PagefileSetting::Files(f) => f
            .iter()
            .map(|e| {
                if e.is_at(path) {
                    entry.clone()
                } else {
                    e.clone()
                }
            })
            .collect(),
    };
    s.choices.push(Choice {
        value: TunableValue::Pagefile(PagefileSetting::Files(files)),
        gain: Some(gain),
        restart: true,
        loses: if matches!(p.crash_dump, 2 | 7) {
            vec![Loss::CrashDumpMayNotFit]
        } else {
            Vec::new()
        },
    });
    s.recommended = Some(0);
    Some(s)
}

/// `percent`% of the Volume in whole MiB.
fn volume_share(facts: &Facts, percent: u64) -> u64 {
    percent_of(facts.volume.total_bytes, percent) / MIB * MIB
}

impl ShadowFacts {
    fn loses(&self, limit: Option<u64>) -> Vec<Loss> {
        if self.copies > 0 && limit.is_some_and(|l| l < self.allocated) {
            vec![Loss::OldestRestorePoints {
                copies: self.copies,
            }]
        } else {
            Vec::new()
        }
    }
}

/// What is deleted for good when a Tunable is reverted `to` a recorded
/// value. That happens when something else raised the limit since.
pub fn revert_loses(facts: &Facts, id: &TunableId, to: &TunableValue) -> Vec<Loss> {
    match (id, to, &facts.shadow) {
        (TunableId::SystemRestore, TunableValue::MaxBytes(max), Fact::Known(Some(sh))) => {
            sh.loses(*max)
        }
        _ => Vec::new(),
    }
}

fn system_restore(facts: &Facts) -> Option<TunableState> {
    let mut s = state(
        TunableId::SystemRestore,
        "System Restore limit",
        "The most space Windows uses for restore points and earlier versions of files.",
    );
    s.reversible = Reversible::SettingOnly;
    let sh = match known(&facts.shadow) {
        Ok(Some(sh)) => sh,
        Ok(None) => return None,
        Err(b) => {
            s.blocked = Some(b);
            return Some(s);
        }
    };
    s.current = Some(TunableValue::MaxBytes(sh.max));
    s.current_bytes = Some(sh.allocated);
    if !sh.on_same_volume {
        s.blocked = Some(Blocked::WrongVolume);
        return Some(s);
    }
    for percent in [10, 5, 3] {
        let limit = volume_share(facts, percent).max(MIN_SHADOW);
        let value = TunableValue::MaxBytes(Some(limit));
        if sh.max.is_some_and(|m| limit >= m) || s.choices.iter().any(|c| c.value == value) {
            continue;
        }
        if percent == 5 {
            s.recommended = Some(s.choices.len());
        }
        s.choices.push(Choice {
            value,
            gain: Some(sh.allocated.saturating_sub(limit)),
            restart: false,
            loses: sh.loses(Some(limit)),
        });
    }
    Some(s)
}

fn reserved_storage(facts: &Facts) -> TunableState {
    let mut s = state(
        TunableId::ReservedStorage,
        "Reserved Storage",
        "Space Windows sets aside so that updates always have room.",
    );
    match known(&facts.reserved) {
        Err(b) => s.blocked = Some(b),
        Ok(r) => {
            s.current = Some(TunableValue::Enabled(r.enabled));
            if r.enabled {
                s.current_bytes = r.about_bytes;
                s.choices.push(Choice {
                    value: TunableValue::Enabled(false),
                    gain: None,
                    restart: false,
                    loses: vec![Loss::UpdateSpaceGuarantee],
                });
            } else {
                s.current_bytes = Some(0);
            }
        }
    }
    s
}

/// The Recycle Bin's limit when none is configured (R19).
pub(crate) fn default_bin_limit(total_bytes: u64) -> u64 {
    total_bytes / 20
}

fn recycle_bin(facts: &Facts) -> TunableState {
    let mut s = state(
        TunableId::RecycleBinLimit,
        "Recycle Bin limit",
        "The most the Recycle Bin may hold. A lower limit frees nothing now, but keeps the bin from growing.",
    );
    s.elevated = false;
    if !facts.session_user {
        s.blocked = Some(Blocked::OtherUser);
        return s;
    }
    let b = match known(&facts.bin) {
        Ok(b) => b,
        Err(why) => {
            s.blocked = Some(why);
            return s;
        }
    };
    s.current = Some(TunableValue::MaxBytes(b.max));
    s.current_bytes = Some(b.used);
    if b.policy {
        s.blocked = Some(Blocked::Policy);
        return s;
    }
    let now = b
        .max
        .unwrap_or_else(|| default_bin_limit(facts.volume.total_bytes));
    for percent in [5, 3, 1] {
        let limit = volume_share(facts, percent);
        // Below what it holds, the next delete would remove the oldest
        // items for good (R30).
        if b.nuke || limit == 0 || limit >= now || limit < b.used {
            continue;
        }
        // The default is not in whole MiB: 5% of it is no change.
        if now - limit < MIB {
            continue;
        }
        s.choices.push(Choice {
            value: TunableValue::MaxBytes(Some(limit)),
            gain: Some(0),
            restart: false,
            loses: Vec::new(),
        });
    }
    s
}

fn virtual_disk(facts: &Facts, d: &DiskFacts) -> Option<TunableState> {
    let blocked = match d.state {
        DiskState::Missing => return None,
        DiskState::Ready => None,
        DiskState::InUse => Some(Blocked::InUse),
        DiskState::Sparse => Some(Blocked::Sparse),
        DiskState::Compressed => Some(Blocked::Compressed),
        DiskState::Encrypted => Some(Blocked::Encrypted),
        DiskState::NotExpandable => Some(Blocked::NotExpandable),
        DiskState::Redirected => Some(Blocked::Redirected),
        DiskState::Unreadable => Some(Blocked::ReadFailed("it could not be opened".into())),
    };
    let mut s = state(
        TunableId::VirtualDisk(d.path.clone()),
        &format!("{} disk", d.name),
        "A virtual disk that grows as Linux writes to it and does not shrink by itself. Compacting gives back the parts that are empty.",
    );
    // Whoever may write to the disk may compact it.
    s.elevated = false;
    s.reversible = Reversible::NothingToRevert;
    // 0 is a file whose size could not be read.
    if d.allocated > 0 {
        s.current = Some(TunableValue::FileSize(d.allocated));
        s.current_bytes = Some(d.allocated);
    }
    s.blocked = if facts.session_user {
        blocked
    } else {
        Some(Blocked::OtherUser)
    };
    if s.blocked.is_none() {
        s.choices.push(Choice {
            value: TunableValue::FileSize(0),
            gain: None,
            restart: false,
            loses: Vec::new(),
        });
        s.recommended = Some(0);
    }
    Some(s)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// 16 GiB of RAM and a 500 GiB system Volume with everything readable.
    pub(crate) fn facts() -> Facts {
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
                file_bytes: percent_of(16 * GIB, 40),
            }),
            pagefile: Fact::Known(PagefileFacts {
                setting: PagefileSetting::Automatic,
                in_use: vec![(r"C:\pagefile.sys".into(), 16 * GIB)],
                temporary: false,
                crash_dump: 3,
            }),
            shadow: Fact::Known(Some(ShadowFacts {
                max: Some(100 * GIB),
                allocated: 40 * GIB,
                used: 39 * GIB,
                copies: 4,
                on_same_volume: true,
            })),
            reserved: Fact::Known(ReservedFacts {
                enabled: true,
                about_bytes: Some(7 * GIB),
            }),
            bin: Fact::Known(BinFacts {
                max: None,
                used: 0,
                policy: false,
                nuke: false,
            }),
            disks: vec![DiskFacts {
                path: r"C:\w\ext4.vhdx".into(),
                name: "Ubuntu".into(),
                allocated: 9 * GIB,
                state: DiskState::Ready,
            }],
        }
    }

    pub(crate) fn get(f: &Facts, id: TunableId) -> TunableState {
        find(f, &id).unwrap_or_else(|| panic!("{id:?} is not listed"))
    }

    fn find(f: &Facts, id: &TunableId) -> Option<TunableState> {
        propose(f).into_iter().find(|s| s.id == *id)
    }

    fn hib(f: &mut Facts) -> &mut HibernationFacts {
        match &mut f.hibernation {
            Fact::Known(h) => h,
            _ => unreachable!(),
        }
    }

    fn page(f: &mut Facts) -> &mut PagefileFacts {
        match &mut f.pagefile {
            Fact::Known(p) => p,
            _ => unreachable!(),
        }
    }

    fn shadow(f: &mut Facts) -> &mut ShadowFacts {
        match &mut f.shadow {
            Fact::Known(Some(s)) => s,
            _ => unreachable!(),
        }
    }

    fn bin(f: &mut Facts) -> &mut BinFacts {
        match &mut f.bin {
            Fact::Known(b) => b,
            _ => unreachable!(),
        }
    }

    fn entry(path: &str, initial_mb: u32, maximum_mb: u32) -> PagefileEntry {
        PagefileEntry {
            path: path.into(),
            initial_mb,
            maximum_mb,
        }
    }

    /// The limits offered, in bytes.
    fn limits(s: &TunableState) -> Vec<u64> {
        s.choices
            .iter()
            .map(|c| match c.value {
                TunableValue::MaxBytes(Some(n)) => n,
                _ => panic!("{c:?}"),
            })
            .collect()
    }

    /// The pagefile entry a choice gives `C:`.
    fn new_c(s: &TunableState) -> PagefileEntry {
        match &s.choices[0].value {
            TunableValue::Pagefile(PagefileSetting::Files(f)) => {
                f.iter().find(|e| e.path.starts_with("C:")).unwrap().clone()
            }
            v => panic!("{v:?}"),
        }
    }

    #[test]
    fn hibernation_offers_reduced_and_off() {
        let s = get(&facts(), TunableId::Hibernation);
        let full = percent_of(16 * GIB, 40);
        assert_eq!(s.choices.len(), 2);
        assert_eq!(s.choices[0].gain, Some(full - percent_of(16 * GIB, 20)));
        assert_eq!(s.choices[0].loses, vec![Loss::Hibernate]);
        assert_eq!(s.choices[1].gain, Some(full));
        assert_eq!(s.choices[1].loses, vec![Loss::Hibernate, Loss::FastStartup]);
        assert_eq!(s.recommended, Some(0));
    }

    #[test]
    fn hibernation_off_offers_nothing() {
        let mut f = facts();
        hib(&mut f).enabled = false;
        hib(&mut f).file_bytes = 0;
        let s = get(&f, TunableId::Hibernation);
        assert_eq!(
            s.current,
            Some(TunableValue::Hibernation(HibernationMode::Off))
        );
        assert!(s.choices.is_empty() && s.blocked.is_none());
    }

    #[test]
    fn reduced_offers_only_off() {
        let mut f = facts();
        hib(&mut f).can_hibernate = false;
        let s = get(&f, TunableId::Hibernation);
        assert_eq!(s.choices.len(), 1);
        assert_eq!(s.choices[0].loses, vec![Loss::FastStartup]);
        assert_eq!(s.recommended, None);
    }

    #[test]
    fn windows_tunables_only_on_its_volume() {
        let mut f = facts();
        f.volume.root = r"D:\".into();
        f.volume.has_windows = false;
        for id in [
            TunableId::Hibernation,
            TunableId::ReservedStorage,
            TunableId::Pagefile,
        ] {
            assert!(find(&f, &id).is_none(), "{id:?}");
        }
    }

    #[test]
    fn pagefile_initial_is_largest_need() {
        // An eighth of RAM.
        let mut f = facts();
        assert_eq!(new_c(&get(&f, TunableId::Pagefile)).initial_mb, 2048);
        // 1.25 times what was committed beyond RAM: 4 GiB over is 5 GiB.
        f.commit_peak_bytes = 20 * GIB;
        assert_eq!(new_c(&get(&f, TunableId::Pagefile)).initial_mb, 5120);
        // A complete dump: RAM + 257 MB, rounded up to 256 MB.
        page(&mut f).crash_dump = 1;
        page(&mut f).in_use[0].1 = 30 * GIB;
        assert_eq!(
            new_c(&get(&f, TunableId::Pagefile)).initial_mb,
            16 * 1024 + 512
        );
    }

    #[test]
    fn pagefile_maximum_never_below_current_file() {
        let mut f = facts();
        let s = get(&f, TunableId::Pagefile);
        assert_eq!(new_c(&s).maximum_mb, 16 * 1024);
        assert_eq!(s.choices[0].gain, Some(14 * GIB));
        assert!(s.choices[0].restart);
        // Nor below what the user configured.
        page(&mut f).setting =
            PagefileSetting::Files(vec![entry(r"C:\pagefile.sys", 16_000, 40_000)]);
        assert_eq!(new_c(&get(&f, TunableId::Pagefile)).maximum_mb, 40_000);
    }

    #[test]
    fn pagefile_small_gain_is_not_offered() {
        let mut f = facts();
        page(&mut f).in_use[0].1 = 2 * GIB + 900 * MIB;
        let s = get(&f, TunableId::Pagefile);
        assert!(s.choices.is_empty() && s.blocked.is_none());
    }

    #[test]
    fn temporary_pagefile_is_blocked() {
        let mut f = facts();
        page(&mut f).setting =
            PagefileSetting::Files(vec![PagefileEntry::system_managed(r"e:\pagefile.sys")]);
        page(&mut f).temporary = true;
        let s = get(&f, TunableId::Pagefile);
        assert_eq!(s.blocked, Some(Blocked::TemporaryPagefile));
        assert!(s.choices.is_empty());
        // Its owner Volume says the same.
        f.volume.root = r"E:\".into();
        f.volume.has_windows = false;
        let s = get(&f, TunableId::Pagefile);
        assert_eq!(s.blocked, Some(Blocked::TemporaryPagefile));
    }

    #[test]
    fn pagefile_pending_restart_is_blocked() {
        for files in [
            // Smaller than the file in use, and moved to another Volume.
            vec![entry(r"C:\pagefile.sys", 2048, 4096)],
            vec![PagefileEntry::system_managed(r"D:\pagefile.sys")],
        ] {
            let mut f = facts();
            page(&mut f).setting = PagefileSetting::Files(files);
            let s = get(&f, TunableId::Pagefile);
            assert_eq!(s.blocked, Some(Blocked::RestartPending));
        }
        // In range is as configured.
        let mut f = facts();
        page(&mut f).setting =
            PagefileSetting::Files(vec![entry(r"c:\PAGEFILE.SYS", 2048, 16 * 1024)]);
        assert_eq!(get(&f, TunableId::Pagefile).blocked, None);
    }

    #[test]
    fn pagefile_change_is_not_offered_again_before_the_restart() {
        let mut f = facts();
        let TunableValue::Pagefile(new) = get(&f, TunableId::Pagefile).choices.remove(0).value
        else {
            unreachable!()
        };
        page(&mut f).setting = new;
        assert!(get(&f, TunableId::Pagefile).choices.is_empty());
    }

    #[test]
    fn automatic_becomes_explicit_list() {
        let mut f = facts();
        page(&mut f)
            .in_use
            .push((r"D:\pagefile.sys".into(), 4 * GIB));
        let s = get(&f, TunableId::Pagefile);
        let TunableValue::Pagefile(PagefileSetting::Files(files)) = &s.choices[0].value else {
            panic!("{s:?}");
        };
        assert_eq!(files.len(), 2);
        assert!(files[1].is_at(r"D:\pagefile.sys") && files[1].is_system_managed());
    }

    #[test]
    fn no_pagefile_is_never_a_choice() {
        for ram in [1, 4, 16, 64, 512] {
            for peak in [0, 8, 100, 2000] {
                for file in [0, 1, 3, 20, 700] {
                    for dump in [0, 1, 2, 3, 7] {
                        let mut f = facts();
                        f.ram_bytes = ram * GIB;
                        f.commit_peak_bytes = peak * GIB;
                        page(&mut f).in_use[0].1 = file * GIB;
                        page(&mut f).crash_dump = dump;
                        let s = get(&f, TunableId::Pagefile);
                        if s.choices.is_empty() {
                            continue;
                        }
                        let e = new_c(&s);
                        assert!(e.initial_mb >= 256 && e.maximum_mb >= e.initial_mb);
                        assert!(u64::from(e.maximum_mb) * MIB >= file * GIB);
                    }
                }
            }
        }
    }

    #[test]
    fn crash_dump_loss_is_listed_when_unknown() {
        for (dump, listed) in [(0, false), (1, false), (2, true), (3, false), (7, true)] {
            let mut f = facts();
            page(&mut f).in_use[0].1 = 40 * GIB;
            page(&mut f).crash_dump = dump;
            let s = get(&f, TunableId::Pagefile);
            assert_eq!(
                s.choices[0].loses.contains(&Loss::CrashDumpMayNotFit),
                listed,
                "{dump}"
            );
        }
    }

    #[test]
    fn shadow_choices_are_below_current_limit() {
        let mut f = facts();
        assert_eq!(
            limits(&get(&f, TunableId::SystemRestore)),
            [50 * GIB, 25 * GIB, 15 * GIB]
        );
        shadow(&mut f).max = Some(20 * GIB);
        let s = get(&f, TunableId::SystemRestore);
        assert_eq!(limits(&s), [15 * GIB]);
        assert_eq!(s.recommended, None);
    }

    #[test]
    fn shadow_unlimited_offers_all() {
        let mut f = facts();
        shadow(&mut f).max = None;
        let s = get(&f, TunableId::SystemRestore);
        assert_eq!(s.choices.len(), 3);
        assert_eq!(s.recommended, Some(1));
    }

    #[test]
    fn shadow_choice_says_what_is_lost() {
        let mut f = facts();
        let s = get(&f, TunableId::SystemRestore);
        // 40 GiB allocated fit in 50 GiB, not in 25.
        assert_eq!((s.choices[0].gain, s.choices[0].loses.len()), (Some(0), 0));
        assert_eq!(s.choices[1].gain, Some(15 * GIB));
        assert_eq!(
            s.choices[1].loses,
            vec![Loss::OldestRestorePoints { copies: 4 }]
        );
        assert_eq!(s.reversible, Reversible::SettingOnly);
        shadow(&mut f).copies = 0;
        let s = get(&f, TunableId::SystemRestore);
        assert!(s.choices.iter().all(|c| c.loses.is_empty()));
    }

    #[test]
    fn shadow_never_below_320_mb() {
        let mut f = facts();
        f.volume.total_bytes = 4 * GIB;
        shadow(&mut f).max = Some(2 * GIB);
        // 10% is above it; 5% and 3% are both raised to it.
        assert_eq!(
            limits(&get(&f, TunableId::SystemRestore)),
            [409 * MIB, 320 * MIB]
        );
    }

    #[test]
    fn shadow_on_other_volume_is_blocked() {
        let mut f = facts();
        shadow(&mut f).on_same_volume = false;
        let s = get(&f, TunableId::SystemRestore);
        assert_eq!(s.blocked, Some(Blocked::WrongVolume));
        assert!(s.choices.is_empty());
        f.shadow = Fact::Known(None);
        assert!(find(&f, &TunableId::SystemRestore).is_none());
    }

    #[test]
    fn reserved_storage_can_only_be_turned_off() {
        let mut f = facts();
        let s = get(&f, TunableId::ReservedStorage);
        assert_eq!(s.choices.len(), 1);
        assert_eq!(s.choices[0].gain, None);
        f.reserved = Fact::Known(ReservedFacts {
            enabled: false,
            about_bytes: Some(7 * GIB),
        });
        let s = get(&f, TunableId::ReservedStorage);
        assert!(s.choices.is_empty());
        assert_eq!(s.current_bytes, Some(0));
    }

    #[test]
    fn bin_limit_below_contents_is_not_offered() {
        let mut f = facts();
        bin(&mut f).max = Some(100 * GIB);
        assert_eq!(
            limits(&get(&f, TunableId::RecycleBinLimit)),
            [25 * GIB, 15 * GIB, 5 * GIB]
        );
        bin(&mut f).used = 16 * GIB;
        assert_eq!(limits(&get(&f, TunableId::RecycleBinLimit)), [25 * GIB]);
        bin(&mut f).nuke = true;
        assert!(get(&f, TunableId::RecycleBinLimit).choices.is_empty());
    }

    #[test]
    fn bin_limit_gains_nothing_now() {
        let s = get(&facts(), TunableId::RecycleBinLimit);
        // The default is 5% already.
        assert_eq!(limits(&s), [15 * GIB, 5 * GIB]);
        assert!(s.choices.iter().all(|c| c.gain == Some(0)));
        assert!(!s.elevated);
    }

    #[test]
    fn bin_policy_blocks() {
        let mut f = facts();
        bin(&mut f).policy = true;
        let s = get(&f, TunableId::RecycleBinLimit);
        assert_eq!(s.blocked, Some(Blocked::Policy));
        assert!(s.choices.is_empty());
    }

    #[test]
    fn disk_states_block() {
        let id = TunableId::VirtualDisk(r"C:\w\ext4.vhdx".into());
        for (state, blocked) in [
            (DiskState::Ready, None),
            (DiskState::InUse, Some(Blocked::InUse)),
            (DiskState::Sparse, Some(Blocked::Sparse)),
            (DiskState::Compressed, Some(Blocked::Compressed)),
            (DiskState::Encrypted, Some(Blocked::Encrypted)),
            (DiskState::NotExpandable, Some(Blocked::NotExpandable)),
            (DiskState::Redirected, Some(Blocked::Redirected)),
        ] {
            let mut f = facts();
            f.disks[0].state = state;
            let s = get(&f, id.clone());
            assert_eq!(s.choices.len(), usize::from(blocked.is_none()), "{state:?}");
            assert_eq!(s.blocked, blocked);
        }
        let mut f = facts();
        f.disks[0].state = DiskState::Missing;
        assert!(find(&f, &id).is_none());
    }

    #[test]
    fn other_user_blocks_per_user_tunables() {
        let mut f = facts();
        f.session_user = false;
        for s in propose(&f) {
            let per_user = matches!(s.id, TunableId::RecycleBinLimit | TunableId::VirtualDisk(_));
            assert_eq!(s.blocked == Some(Blocked::OtherUser), per_user, "{s:?}");
            assert_eq!(s.choices.is_empty(), per_user);
        }
    }

    #[test]
    fn not_elevated_still_shows_readable_values() {
        let mut f = facts();
        f.elevated = false;
        f.shadow = Fact::NeedsElevation;
        f.reserved = Fact::NeedsElevation;
        let s = get(&f, TunableId::Pagefile);
        assert!(s.elevated && !s.choices.is_empty());
        for id in [TunableId::SystemRestore, TunableId::ReservedStorage] {
            let s = get(&f, id);
            assert_eq!(s.blocked, Some(Blocked::NeedsElevation));
            assert_eq!(s.current, None);
        }
    }

    #[test]
    fn unreadable_facts_block() {
        let mut f = facts();
        f.pagefile = Fact::Failed("odd".into());
        let s = get(&f, TunableId::Pagefile);
        assert_eq!(s.blocked, Some(Blocked::ReadFailed("odd".into())));
        assert!(s.choices.is_empty());
    }
}
