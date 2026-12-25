//! Finding Removable space in a Scan: one pass over the [`Tree`] that turns
//! built-in Categories and Custom Rules into [`Finding`]s.
//!
//! The walk is depth-first with an explicit stack (a Tree can be far deeper
//! than the thread stack allows). Each frame carries the states of every
//! pattern still live there and a protection [`Cursor`]; a subtree where
//! every pattern is dead is never visited. At a node where a pattern
//! accepts, the first rule in order (built-in Categories in file order, then
//! Custom Rules) whose filters pass claims it, and no other rule looks below.

use std::collections::{HashMap, HashSet};

use super::category::{Category, CategoryAction, CustomRule, KindFilter, Rule};
use super::env::Environment;
use super::path::{eq_ignore_case, segments};
use super::pattern::{NamePattern, Pattern, States, child_names};
use super::plan::Filter;
use super::protect::{Cursor, ProtectionIndex};
use super::{RiskLevel, Scope};
use crate::tree::{NodeFlags, NodeId, NodeKind, Sizes, Tree};

/// FILETIME ticks (100 ns) in one day.
const TICKS_PER_DAY: i64 = 864_000_000_000;

/// Recycle Bin folder at a Volume root.
const RECYCLE_BIN: &str = "$Recycle.Bin";

/// Where a Finding or plan item comes from.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub enum Source {
    /// A built-in Category, by id.
    Category(String),
    /// A Custom Rule, by name.
    CustomRule(String),
    /// Picked by the user in the tree.
    HandPicked,
    Tunable(crate::tunable::TunableId),
}

/// One entry a Finding would dispose of.
#[derive(Clone, Debug)]
pub struct FoundTarget {
    pub node: NodeId,
    pub path: Vec<u16>,
    pub scope: Scope,
    /// After the rule's filters (age, hard links).
    pub sizes: Sizes,
}

/// What one Category or Custom Rule found in a Scan.
#[derive(Clone, Debug)]
pub struct Finding {
    pub source: Source,
    pub name: String,
    pub risk: RiskLevel,
    /// Sorted by allocated size, largest first.
    pub targets: Vec<FoundTarget>,
    /// The sum of the targets; for the Recycle Bin, the current user's
    /// `$Recycle.Bin\<SID>` subtree; for DISM, `None` (unknown).
    pub estimate: Option<Sizes>,
    /// Matched entries skipped because they are protected.
    pub blocked: u64,
    /// The rule's filters, which a run re-checks; the default for commands.
    pub filter: Filter,
}

/// What could be freed, by how sure it is that nobody misses it. Expert is
/// left out: that is never "can be freed".
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct Freeable {
    /// Allocated Size of what is Safe.
    pub safe: u64,
    pub review: u64,
    /// How many of these don't know their size.
    pub unknown: usize,
}

/// Adds up what was found. An entry that two of them found counts once, for
/// the first.
pub fn freeable(findings: &[Finding]) -> Freeable {
    let mut sum = Freeable::default();
    let mut seen = HashSet::new();
    for f in findings {
        if f.risk == RiskLevel::Expert {
            continue;
        }
        let bytes = match (f.estimate, f.targets.is_empty()) {
            (None, _) => {
                sum.unknown += 1;
                continue;
            }
            (Some(sizes), true) => sizes.allocated,
            (Some(_), false) => {
                let new = f.targets.iter().filter(|t| seen.insert(t.node));
                new.map(|t| t.sizes.allocated).sum()
            }
        };
        if f.risk == RiskLevel::Safe {
            sum.safe += bytes;
        } else {
            sum.review += bytes;
        }
    }
    sum
}

/// The rules [`find`] applies, in order.
pub struct Rules<'a> {
    pub categories: &'a [Category],
    pub custom: &'a [CustomRule],
}

enum Action<'a> {
    Paths {
        rule: &'a Rule,
        markers: Markers,
        /// Only files last written before this FILETIME count.
        cutoff: Option<i64>,
    },
    EmptyRecycleBin,
    ComponentStoreCleanup,
}

/// What proves that a folder is what its name says.
struct Markers {
    sibling: Option<NamePattern>,
    /// `requires_child` and `without_child`, each as the names on the way.
    inside: Vec<Vec<Vec<u16>>>,
    not_inside: Vec<Vec<Vec<u16>>>,
    /// `nothing_but`.
    only: Vec<NamePattern>,
    /// One of them could not be read, so nothing can be proved.
    broken: bool,
}

impl Markers {
    fn new(rule: &Rule) -> Self {
        let sibling = rule.requires_sibling.as_deref().map(NamePattern::parse);
        let children = |paths: &[String]| -> Result<Vec<_>, _> {
            paths.iter().map(|p| child_names(p)).collect()
        };
        let inside = children(&rule.requires_child);
        let not_inside = children(&rule.without_child);
        let only: Result<Vec<_>, _> = rule
            .nothing_but
            .iter()
            .map(|n| NamePattern::parse(n))
            .collect();
        Markers {
            broken: matches!(sibling, Some(Err(_)))
                || inside.is_err()
                || not_inside.is_err()
                || only.is_err(),
            sibling: sibling.and_then(Result::ok),
            inside: inside.unwrap_or_default(),
            not_inside: not_inside.unwrap_or_default(),
            only: only.unwrap_or_default(),
        }
    }
}

/// A Category or Custom Rule, with what the walk has found for it.
struct Entry<'a> {
    source: Source,
    name: &'a str,
    risk: RiskLevel,
    action: Action<'a>,
    targets: Vec<FoundTarget>,
    blocked: u64,
}

fn entries<'a>(rules: &Rules<'a>, env: &Environment) -> Vec<Entry<'a>> {
    let paths = |rule: &'a Rule| Action::Paths {
        rule,
        markers: Markers::new(rule),
        cutoff: rule.min_age_days.map(|d| {
            env.now
                .saturating_sub(i64::from(d).saturating_mul(TICKS_PER_DAY))
        }),
    };
    let entry = |source, name, risk, action| Entry {
        source,
        name,
        risk,
        action,
        targets: Vec::new(),
        blocked: 0,
    };
    let categories = rules.categories.iter().map(|c| {
        let action = match &c.action {
            CategoryAction::Paths(rule) => paths(rule),
            CategoryAction::EmptyRecycleBin => Action::EmptyRecycleBin,
            CategoryAction::ComponentStoreCleanup => Action::ComponentStoreCleanup,
        };
        entry(Source::Category(c.id.clone()), &c.name[..], c.risk, action)
    });
    let custom = rules.custom.iter().map(|r| {
        entry(
            Source::CustomRule(r.name.clone()),
            &r.name[..],
            r.risk,
            paths(&r.rule),
        )
    });
    categories.chain(custom).collect()
}

/// One expanded template.
struct Template {
    pattern: Pattern,
    /// Index into the entries.
    entry: usize,
    /// Files can't match, so they are not even tried.
    folders_only: bool,
}

struct Frame<'p> {
    node: NodeId,
    /// `(pattern index, states after this node)` for each live pattern.
    live: Vec<(usize, States)>,
    cursor: Cursor<'p>,
}

/// Finds every Category and Custom Rule match in `tree`.
///
/// Returns one Finding per Category or Custom Rule with at least one target
/// or a non-zero estimate, in rule order; component store cleanup is always
/// listed. Nothing protected, nothing in the cloud and never the root is a
/// target.
pub fn find(
    tree: &Tree,
    rules: &Rules,
    protection: &ProtectionIndex,
    env: &Environment,
) -> Vec<Finding> {
    let mut entries = entries(rules, env);
    // Templates are expanded once; each pattern remembers its entry.
    let mut patterns: Vec<Template> = Vec::new();
    for (i, e) in entries.iter().enumerate() {
        let Action::Paths { rule, .. } = &e.action else {
            continue;
        };
        for template in &rule.paths {
            for p in env.expand(template).unwrap_or_default() {
                if let Ok(pattern) = Pattern::parse(&p) {
                    patterns.push(Template {
                        pattern,
                        entry: i,
                        folders_only: rule.folders_only(),
                    });
                }
            }
        }
    }
    if !tree.is_empty() && !patterns.is_empty() {
        walk(tree, &patterns, &mut entries, protection);
    }
    let bin = recycle_bin(tree, env);
    entries
        .into_iter()
        .filter_map(|mut e| {
            let filter = match &e.action {
                Action::Paths { rule, .. } => Filter::from(*rule),
                _ => Filter::default(),
            };
            let estimate = match e.action {
                Action::Paths { .. } => {
                    if e.targets.is_empty() {
                        return None;
                    }
                    e.targets.sort_by(|a, b| {
                        b.sizes
                            .allocated
                            .cmp(&a.sizes.allocated)
                            .then_with(|| a.path.cmp(&b.path))
                    });
                    Some(
                        e.targets
                            .iter()
                            .fold(Sizes::default(), |s, t| add(s, t.sizes)),
                    )
                }
                Action::EmptyRecycleBin => Some(bin.filter(|s| s.allocated > 0 || s.logical > 0)?),
                Action::ComponentStoreCleanup => None,
            };
            Some(Finding {
                source: e.source,
                name: e.name.to_string(),
                risk: e.risk,
                targets: e.targets,
                estimate,
                blocked: e.blocked,
                filter,
            })
        })
        .collect()
}

fn add(a: Sizes, b: Sizes) -> Sizes {
    Sizes {
        allocated: a.allocated + b.allocated,
        logical: a.logical + b.logical,
    }
}

fn walk(tree: &Tree, patterns: &[Template], entries: &mut [Entry], protection: &ProtectionIndex) {
    let root = tree.root();
    // The root's name (`C:`) is the patterns' first segment.
    let mut live: Vec<(usize, States)> = Vec::with_capacity(patterns.len());
    for (i, Template { pattern: p, .. }) in patterns.iter().enumerate() {
        let mut s = p.start();
        for seg in segments(tree.name_utf16(root)) {
            s = p.step(&s, seg);
        }
        if !p.is_dead(&s) {
            live.push((i, s));
        }
    }
    let mut cursor = protection.cursor();
    for seg in segments(tree.name_utf16(root)) {
        cursor = cursor.child(seg);
    }
    if live.is_empty() {
        return;
    }
    // (parent, entry) → how many children carry the entry's sibling name.
    let mut siblings: HashMap<(NodeId, usize), u8> = HashMap::new();
    let mut accepting: Vec<usize> = Vec::new();
    let mut stack = vec![Frame {
        node: root,
        live,
        cursor,
    }];
    while let Some(frame) = stack.pop() {
        let flags = tree.flags(frame.node);
        if flags.intersects(NodeFlags::CLOUD) {
            // Never claimed, never looked into.
            continue;
        }
        if frame.node != root && !flags.intersects(NodeFlags::ACCESS_DENIED) {
            accepting.clear();
            accepting.extend(
                frame
                    .live
                    .iter()
                    .filter(|(i, s)| patterns[*i].pattern.accepts(s))
                    .map(|(i, _)| patterns[*i].entry),
            );
            accepting.sort_unstable();
            accepting.dedup();
            let winner = accepting
                .iter()
                .copied()
                .find(|&e| passes(tree, frame.node, e, &entries[e], &mut siblings));
            if let Some(e) = winner {
                claim(tree, frame.node, frame.cursor, &mut entries[e]);
                continue;
            }
        }
        if tree.kind(frame.node) != NodeKind::Dir {
            continue;
        }
        for child in tree.children(frame.node) {
            let name = tree.name_utf16(child);
            let is_file = tree.kind(child) == NodeKind::File;
            let live: Vec<(usize, States)> = frame
                .live
                .iter()
                .filter_map(|(i, s)| {
                    let p = &patterns[*i].pattern;
                    if is_file && patterns[*i].folders_only {
                        return None;
                    }
                    let next = p.step(s, name);
                    (!p.is_dead(&next)).then_some((*i, next))
                })
                .collect();
            if !live.is_empty() {
                stack.push(Frame {
                    node: child,
                    live,
                    cursor: frame.cursor.child(name),
                });
            }
        }
    }
}

/// The kind filter and the markers.
fn passes(
    tree: &Tree,
    node: NodeId,
    index: usize,
    entry: &Entry,
    siblings: &mut HashMap<(NodeId, usize), u8>,
) -> bool {
    let Action::Paths { rule, markers, .. } = &entry.action else {
        return false;
    };
    let kind = tree.kind(node);
    let kind_ok = match rule.kind {
        KindFilter::Any => true,
        KindFilter::File => kind == NodeKind::File,
        KindFilter::Dir => kind == NodeKind::Dir,
    };
    // Only a folder has contents.
    if !kind_ok || markers.broken || (rule.folders_only() && kind != NodeKind::Dir) {
        return false;
    }
    if !children_ok(tree, node, markers) {
        return false;
    }
    let Some(want) = &markers.sibling else {
        return true;
    };
    let Some(parent) = tree.parent(node) else {
        return false;
    };
    let count = *siblings.entry((parent, index)).or_insert_with(|| {
        let n = tree
            .children(parent)
            .filter(|&c| want.matches(tree.name_utf16(c)))
            .take(2)
            .count();
        n as u8
    });
    // The node itself does not count as its own sibling.
    let own = u8::from(want.matches(tree.name_utf16(node)));
    count > own
}

/// The markers inside `node`. Only asked where the path matches
/// already, so nothing is remembered.
fn children_ok(tree: &Tree, node: NodeId, markers: &Markers) -> bool {
    if markers.inside.is_empty() && markers.not_inside.is_empty() && markers.only.is_empty() {
        return true;
    }
    // Nothing is known of what a link leads to.
    !tree.flags(node).contains(NodeFlags::REPARSE)
        && markers
            .inside
            .iter()
            .all(|p| inside(tree, node, p) == Inside::Real)
        && markers
            .not_inside
            .iter()
            .all(|p| inside(tree, node, p) == Inside::Nothing)
        && (markers.only.is_empty()
            || tree
                .children(node)
                .all(|c| markers.only.iter().any(|p| p.matches(tree.name_utf16(c)))))
}

#[derive(Eq, PartialEq)]
enum Inside {
    Nothing,
    /// A file or folder that is here itself.
    Real,
    /// A link, a cloud file, or behind something that can't be looked into.
    Unsure,
}

fn inside(tree: &Tree, node: NodeId, names: &[Vec<u16>]) -> Inside {
    let mut at = node;
    for (i, name) in names.iter().enumerate() {
        let found = tree
            .children(at)
            .find(|&c| eq_ignore_case(tree.name_utf16(c), name));
        let Some(child) = found else {
            return Inside::Nothing;
        };
        let elsewhere = NodeFlags::REPARSE | NodeFlags::CLOUD | NodeFlags::SPECIAL;
        let closed = i + 1 < names.len() && tree.flags(child).contains(NodeFlags::ACCESS_DENIED);
        if tree.flags(child).intersects(elsewhere) || closed {
            return Inside::Unsure;
        }
        at = child;
    }
    Inside::Real
}

fn unusable(tree: &Tree, node: NodeId) -> bool {
    tree.flags(node)
        .intersects(NodeFlags::CLOUD | NodeFlags::ACCESS_DENIED)
}

/// Turns a claimed node into targets, splitting around protected entries.
/// What is known by a marker inside it goes as one or not at all: a part of
/// it doesn't have the marker, and half a store is a broken one.
fn claim(tree: &Tree, node: NodeId, cursor: Cursor, entry: &mut Entry) {
    let Action::Paths { rule, cutoff, .. } = entry.action else {
        return;
    };
    let as_one = rule.looks_inside();
    match rule.scope {
        Scope::Whole if as_one && !cursor.may_delete_subtree() => entry.blocked += 1,
        Scope::Whole => split(tree, node, cursor, cutoff, entry),
        Scope::Contents => {
            let kids: Vec<(NodeId, Cursor)> = tree
                .children(node)
                .map(|c| (c, cursor.child(tree.name_utf16(c))))
                .collect();
            if kids.is_empty() {
                return;
            }
            if kids
                .iter()
                .all(|(c, cur)| !unusable(tree, *c) && cur.may_delete_subtree())
            {
                add_target(tree, node, Scope::Contents, cutoff, entry);
            } else if as_one {
                entry.blocked += 1;
            } else {
                for (c, cur) in kids {
                    split(tree, c, cur, cutoff, entry);
                }
            }
        }
    }
}

/// Takes `node` whole if protection allows; otherwise takes each deletable
/// part below it, counting protected entries as blocked.
fn split(tree: &Tree, node: NodeId, cursor: Cursor, cutoff: Option<i64>, entry: &mut Entry) {
    let mut work = vec![(node, cursor)];
    while let Some((n, c)) = work.pop() {
        if unusable(tree, n) {
            continue;
        }
        if c.may_delete_subtree() {
            add_target(tree, n, Scope::Whole, cutoff, entry);
            continue;
        }
        if !c.may_delete() {
            entry.blocked += 1;
        }
        work.extend(
            tree.children(n)
                .map(|ch| (ch, c.child(tree.name_utf16(ch)))),
        );
    }
}

/// Adds a target unless no file in it passes the filters.
fn add_target(tree: &Tree, node: NodeId, scope: Scope, cutoff: Option<i64>, entry: &mut Entry) {
    let (sizes, files) = measure(tree, node, cutoff);
    if files == 0 {
        return;
    }
    entry.targets.push(FoundTarget {
        node,
        path: tree.path_utf16(node),
        scope,
        sizes,
    });
}

/// The sizes and file count a target frees. With a cutoff, only files
/// last written before it count. Further hard links never count.
fn measure(tree: &Tree, node: NodeId, cutoff: Option<i64>) -> (Sizes, u64) {
    let Some(cutoff) = cutoff else {
        return match tree.kind(node) {
            NodeKind::Dir => (tree.sizes(node), tree.file_count(node)),
            _ if tree.flags(node).contains(NodeFlags::EXTRA_LINK) => (Sizes::default(), 0),
            NodeKind::File => (tree.sizes(node), 1),
        };
    };
    let mut sizes = Sizes::default();
    let mut files = 0;
    let mut work = vec![node];
    while let Some(n) = work.pop() {
        match tree.kind(n) {
            // A folder's time is the newest in its subtree, so all of it is old.
            NodeKind::Dir if tree.modified(n) < cutoff => {
                sizes = add(sizes, tree.sizes(n));
                files += tree.file_count(n);
            }
            NodeKind::Dir => work.extend(tree.children(n)),
            NodeKind::File => {
                if tree.modified(n) < cutoff && !tree.flags(n).contains(NodeFlags::EXTRA_LINK) {
                    sizes = add(sizes, tree.sizes(n));
                    files += 1;
                }
            }
        }
    }
    (sizes, files)
}

/// The current user's `{volume}\$Recycle.Bin\<SID>` subtree, if scanned.
fn recycle_bin(tree: &Tree, env: &Environment) -> Option<Sizes> {
    if tree.is_empty() {
        return None;
    }
    let sid = env
        .current_user
        .and_then(|i| env.users.get(i))
        .map(|u| &u.sid)
        .filter(|s| !s.is_empty())?;
    let root = tree.root();
    let mut root_segs = segments(tree.name_utf16(root));
    let mut volume_segs = segments(&env.volume_root);
    let same_volume = match (root_segs.next(), volume_segs.next()) {
        (Some(a), Some(b)) => eq_ignore_case(a, b),
        _ => false,
    };
    if !same_volume || root_segs.next().is_some() {
        return None;
    }
    let child = |parent: NodeId, name: &str| {
        let name: Vec<u16> = name.encode_utf16().collect();
        tree.children(parent)
            .find(|&c| eq_ignore_case(tree.name_utf16(c), &name))
    };
    let bin = child(root, RECYCLE_BIN)?;
    let mine = child(bin, sid)?;
    Some(tree.sizes(mine))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::cleanup::env::tests::full_env;
    use crate::cleanup::{
        CustomRule, KindFilter, Protect, ProtectedPaths, RiskLevel, Rule, Scope, UserProfile,
        builtin_categories,
    };
    use crate::tree::{NodeFlags, Sizes, Tree, TreeBuilder};

    const DAY: i64 = 864_000_000_000;
    const NOW: i64 = 1000 * DAY;
    const OLD: i64 = NOW - 10 * DAY;
    const NEW: i64 = NOW - DAY / 2;
    const SID: &str = "S-1-5-21-x";
    const NONE: NodeFlags = NodeFlags::empty();

    fn u(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    type Row<'a> = (&'a str, u64, i64, NodeFlags);

    /// Builds a tree rooted at `C:` from `(path, allocated, modified, flags)`.
    /// A path ending in `\` is a folder (its size is ignored); missing parent
    /// folders are made plain. Logical size equals allocated.
    fn tree(rows: &[Row]) -> Tree {
        let mut b = TreeBuilder::new(1, &u("C:"));
        let dirs: HashMap<&str, (i64, NodeFlags)> = rows
            .iter()
            .filter_map(|(p, _, m, f)| p.strip_suffix('\\').map(|d| (d, (*m, *f))))
            .collect();
        let mut keys: HashMap<String, u64> = HashMap::from([("C:".to_string(), 1)]);
        let mut next = 2;
        for &(path, alloc, modified, flags) in rows {
            let is_dir = path.ends_with('\\');
            let segs: Vec<&str> = path.trim_end_matches('\\').split('\\').collect();
            assert_eq!(segs[0], "C:", "{path}");
            let dir_segs = if is_dir { segs.len() } else { segs.len() - 1 };
            let mut parent = 1;
            for i in 1..dir_segs {
                let prefix = segs[..=i].join("\\");
                parent = match keys.get(&prefix) {
                    Some(&k) => k,
                    None => {
                        let (m, f) = dirs.get(prefix.as_str()).copied().unwrap_or((0, NONE));
                        let k = next;
                        next += 1;
                        b.push_dir(k, parent, &u(segs[i]), m, f);
                        keys.insert(prefix, k);
                        k
                    }
                };
            }
            if !is_dir {
                let sizes = Sizes {
                    allocated: alloc,
                    logical: alloc,
                };
                b.push_file(parent, &u(segs[dir_segs]), sizes, modified, flags, None);
            }
        }
        b.build()
    }

    /// `full_env` with one profile, `C:\Users\a`, as the current user.
    fn env() -> Environment {
        let mut e = full_env();
        e.users = vec![UserProfile {
            sid: SID.into(),
            path: u(r"C:\Users\a"),
        }];
        e.current_user = Some(0);
        e.sync_roots = vec![u(r"C:\Users\a\OneDrive")];
        e.now = NOW;
        e
    }

    fn index(env: &Environment, extra: &[(&str, Protect)]) -> ProtectionIndex {
        let mut p = ProtectedPaths::builtin(env);
        for (path, how) in extra {
            p.add(&u(path), *how);
        }
        ProtectionIndex::new(&p)
    }

    fn run(t: &Tree, custom: &[CustomRule], extra: &[(&str, Protect)]) -> Vec<Finding> {
        let env = env();
        let rules = Rules {
            categories: builtin_categories(),
            custom,
        };
        find(t, &rules, &index(&env, extra), &env)
    }

    fn custom(name: &str, path: &str, scope: Scope) -> CustomRule {
        CustomRule {
            name: name.into(),
            risk: RiskLevel::Safe,
            rule: Rule {
                paths: vec![path.into()],
                scope,
                kind: KindFilter::Any,
                min_age_days: None,
                requires_sibling: None,
                requires_child: Vec::new(),
                without_child: Vec::new(),
                nothing_but: Vec::new(),
            },
        }
    }

    fn category<'a>(f: &'a [Finding], id: &str) -> Option<&'a Finding> {
        f.iter().find(|x| x.source == Source::Category(id.into()))
    }

    fn rule<'a>(f: &'a [Finding], name: &str) -> Option<&'a Finding> {
        f.iter()
            .find(|x| x.source == Source::CustomRule(name.into()))
    }

    fn paths(f: &Finding) -> Vec<String> {
        let mut p: Vec<String> = f
            .targets
            .iter()
            .map(|t| String::from_utf16_lossy(&t.path))
            .collect();
        p.sort();
        p
    }

    fn allocated(f: &Finding) -> u64 {
        f.estimate.expect("an estimate").allocated
    }

    const TEMP: &str = r"C:\Users\a\AppData\Local\Temp";

    #[test]
    fn temp_contents_are_claimed_not_folder() {
        let t = tree(&[
            (r"C:\Users\a\AppData\Local\Temp\x", 100, OLD, NONE),
            (r"C:\Users\a\AppData\Local\Temp\y", 50, OLD, NONE),
            (r"C:\Users\a\Documents\keep.txt", 7, OLD, NONE),
        ]);
        let f = run(&t, &[], &[]);
        let temp = category(&f, "windows.temp.user").expect("a Temp finding");
        assert_eq!(temp.targets.len(), 1);
        assert_eq!(paths(temp), [TEMP]);
        assert_eq!(temp.targets[0].scope, Scope::Contents);
        assert_eq!(allocated(temp), 150);
        assert_eq!(temp.targets[0].sizes.allocated, 150);
        assert_eq!(temp.blocked, 0);
    }

    #[test]
    fn age_filter_skips_young_files() {
        let t = tree(&[
            (r"C:\Users\a\AppData\Local\Temp\old", 100, OLD, NONE),
            (r"C:\Users\a\AppData\Local\Temp\new", 50, NEW, NONE),
            (r"C:\Users\a\AppData\Local\Temp\sub\old2", 7, OLD, NONE),
            (r"C:\Users\a\AppData\Local\Temp\sub\new2", 3, NEW, NONE),
        ]);
        let f = run(&t, &[], &[]);
        let temp = category(&f, "windows.temp.user").unwrap();
        assert_eq!(allocated(temp), 107);
        assert_eq!(temp.estimate.unwrap().logical, 107);

        // Nothing old enough: no finding.
        let t = tree(&[(r"C:\Users\a\AppData\Local\Temp\new", 50, NEW, NONE)]);
        assert!(category(&run(&t, &[], &[]), "windows.temp.user").is_none());
    }

    #[test]
    fn node_modules_needs_package_json() {
        let t = tree(&[
            (r"C:\proj\package.json", 1, OLD, NONE),
            (r"C:\proj\node_modules\a.js", 10, OLD, NONE),
            (r"C:\other\node_modules\b.js", 20, OLD, NONE),
            (r"C:\third\PACKAGE.JSON", 1, OLD, NONE),
            (r"C:\third\Node_Modules\c.js", 30, OLD, NONE),
        ]);
        let f = run(&t, &[], &[]);
        let nm = category(&f, "dev.node_modules").unwrap();
        assert_eq!(
            paths(nm),
            [r"C:\proj\node_modules", r"C:\third\Node_Modules"]
        );
        assert_eq!(nm.targets[0].scope, Scope::Whole);
        // Sorted by allocated, largest first.
        assert_eq!(nm.targets[0].sizes.allocated, 30);
        assert_eq!(allocated(nm), 40);
        // The run re-checks the rule's filters.
        assert_eq!(nm.filter.kind, KindFilter::Dir);
        assert_eq!(nm.filter.requires_sibling.as_deref(), Some("package.json"));
    }

    /// A rule for folders called `x` anywhere, changed by `f`.
    fn marked(f: impl FnOnce(&mut Rule)) -> CustomRule {
        let mut r = custom("x", r"{volume}\**\x", Scope::Whole);
        f(&mut r.rule);
        r
    }

    fn found_x(t: &Tree, r: CustomRule) -> Vec<String> {
        rule(&run(t, &[r], &[]), "x").map(paths).unwrap_or_default()
    }

    #[test]
    fn child_marker_is_needed() {
        let t = tree(&[
            (r"C:\a\x\Marker", 1, OLD, NONE),
            (r"C:\b\x\other", 1, OLD, NONE),
            (r"C:\c\x\sub\marker", 1, OLD, NONE),
            // A link leads who knows where.
            (r"C:\d\x\marker", 1, OLD, NodeFlags::REPARSE),
            (r"C:\d\x\f", 1, OLD, NONE),
            // A file called x has nothing in it.
            (r"C:\e\x", 1, OLD, NONE),
        ]);
        let r = marked(|r| r.requires_child = vec!["marker".into()]);
        assert_eq!(found_x(&t, r), [r"C:\a\x"]);
    }

    #[test]
    fn every_child_marker_is_needed() {
        let t = tree(&[
            (r"C:\a\x\one", 1, OLD, NONE),
            (r"C:\a\x\two", 1, OLD, NONE),
            (r"C:\b\x\one", 1, OLD, NONE),
            (r"C:\c\x\two", 1, OLD, NONE),
        ]);
        let r = marked(|r| r.requires_child = vec!["one".into(), "two".into()]);
        assert_eq!(found_x(&t, r), [r"C:\a\x"]);
    }

    #[test]
    fn child_marker_can_be_a_short_path() {
        let t = tree(&[
            (r"C:\a\x\cache\download\f", 1, OLD, NONE),
            (r"C:\b\x\cache\f", 1, OLD, NONE),
            (r"C:\c\x\download\f", 1, OLD, NONE),
        ]);
        let r = marked(|r| r.requires_child = vec![r"cache\download".into()]);
        assert_eq!(found_x(&t, r), [r"C:\a\x"]);
    }

    #[test]
    fn forbidden_child_stops_a_claim() {
        let t = tree(&[
            (r"C:\a\x\f", 1, OLD, NONE),
            (r"C:\b\x\f", 1, OLD, NONE),
            (r"C:\b\x\src", 1, OLD, NONE),
            // In doubt it is there.
            (r"C:\c\x\f", 1, OLD, NONE),
            (r"C:\c\x\src", 1, OLD, NodeFlags::REPARSE),
        ]);
        let r = marked(|r| r.without_child = vec!["src".into()]);
        assert_eq!(found_x(&t, r), [r"C:\a\x"]);
    }

    #[test]
    fn something_else_inside_stops_a_claim() {
        let t = tree(&[
            (r"C:\a\x\blobs\anything", 1, OLD, NONE),
            (r"C:\a\x\Manifests-v2\f", 1, OLD, NONE),
            (r"C:\b\x\blobs\f", 1, OLD, NONE),
            (r"C:\b\x\holiday.jpg", 1, OLD, NONE),
        ]);
        let r = marked(|r| {
            r.scope = Scope::Contents;
            r.nothing_but = vec!["blobs".into(), "manifests*".into()];
        });
        assert_eq!(found_x(&t, r), [r"C:\a\x"]);
    }

    #[test]
    fn sibling_can_be_a_pattern() {
        let t = tree(&[
            (r"C:\a\x\f", 1, OLD, NONE),
            (r"C:\a\App.CSPROJ", 1, OLD, NONE),
            (r"C:\b\x\f", 1, OLD, NONE),
            (r"C:\b\App.sln", 1, OLD, NONE),
        ]);
        let r = marked(|r| r.requires_sibling = Some("*.{cs,vb}proj".into()));
        assert_eq!(found_x(&t, r), [r"C:\a\x"]);
        // It is no sibling of its own.
        let r = marked(|r| r.requires_sibling = Some("x*".into()));
        assert!(found_x(&t, r).is_empty());
    }

    #[test]
    fn next_rule_gets_what_the_first_refused() {
        let t = tree(&[
            (r"C:\a\x\marker", 1, OLD, NONE),
            (r"C:\b\x\f", 1, OLD, NONE),
        ]);
        let first = marked(|r| r.requires_child = vec!["marker".into()]);
        let rest = custom("rest", r"{volume}\**\x", Scope::Whole);
        let f = run(&t, &[first, rest], &[]);
        assert_eq!(paths(rule(&f, "x").unwrap()), [r"C:\a\x"]);
        assert_eq!(paths(rule(&f, "rest").unwrap()), [r"C:\b\x"]);
    }

    /// Part of it would not have the marker, and the rest would be broken.
    #[test]
    fn a_marked_folder_goes_as_one_or_not_at_all() {
        let t = tree(&[
            (r"C:\a\x\marker", 1, OLD, NONE),
            (r"C:\a\x\keep\f", 1, OLD, NONE),
        ]);
        let keep = [(r"C:\a\x\keep", Protect::Subtree)];
        for scope in [Scope::Whole, Scope::Contents] {
            let r = marked(|r| {
                r.scope = scope;
                r.requires_child = vec!["marker".into()];
            });
            assert_eq!(run(&t, &[r.clone()], &[]).len(), 2, "{scope:?}");
            assert!(rule(&run(&t, &[r], &keep), "x").is_none(), "{scope:?}");
        }
    }

    #[test]
    fn folder_rules_never_look_at_files() {
        let t = tree(&[
            (r"C:\p\package.json", 1, OLD, NONE),
            (r"C:\p\node_modules", 9, OLD, NONE),
            (r"C:\q\package.json", 1, OLD, NONE),
            (r"C:\q\node_modules\f.js", 9, OLD, NONE),
            (r"C:\x", 1, OLD, NONE),
        ]);
        let any = custom("any", r"{volume}\**\x", Scope::Whole);
        let contents = custom("contents", r"{volume}\p\node_modules", Scope::Contents);
        assert!(contents.rule.folders_only() && !any.rule.folders_only());
        let f = run(&t, &[any, contents], &[]);
        assert_eq!(
            paths(category(&f, "dev.node_modules").unwrap()),
            [r"C:\q\node_modules"]
        );
        // A rule for anything still finds files.
        assert_eq!(paths(rule(&f, "any").unwrap()), [r"C:\x"]);
        assert!(rule(&f, "contents").is_none());
    }

    #[test]
    fn same_folder_twice_is_claimed_once() {
        let t = tree(&[(r"C:\Users\a\go\f", 5, OLD, NONE)]);
        let mut r = custom("go", r"{users}\go", Scope::Contents);
        r.rule.paths.push("{env:GOPATH}".into());
        let mut env = env();
        env.stores = vec![("GOPATH".into(), u(r"c:\users\A\go"))];
        let rules = Rules {
            categories: &[],
            custom: &[r],
        };
        let f = find(&t, &rules, &index(&env, &[]), &env);
        assert_eq!(paths(rule(&f, "go").unwrap()), [r"C:\Users\a\go"]);
        assert_eq!(allocated(rule(&f, "go").unwrap()), 5);
    }

    #[test]
    fn nested_node_modules_count_once() {
        let t = tree(&[
            (r"C:\p\package.json", 1, OLD, NONE),
            (r"C:\p\node_modules\dep\package.json", 2, OLD, NONE),
            (r"C:\p\node_modules\dep\node_modules\z\f.js", 40, OLD, NONE),
        ]);
        let f = run(&t, &[], &[]);
        let nm = category(&f, "dev.node_modules").unwrap();
        assert_eq!(paths(nm), [r"C:\p\node_modules"]);
        assert_eq!(allocated(nm), 42);
    }

    #[test]
    fn first_rule_wins() {
        let t = tree(&[(r"C:\Users\a\AppData\Local\Temp\x", 100, OLD, NONE)]);
        let mine = custom("mine", r"{users}\AppData\Local\Temp", Scope::Contents);
        let f = run(&t, &[mine], &[]);
        assert_eq!(paths(category(&f, "windows.temp.user").unwrap()), [TEMP]);
        assert!(rule(&f, "mine").is_none());
    }

    #[test]
    fn catch_all_rule_never_claims_protected() {
        let t = tree(&[
            (r"C:\Windows\System32\x", 100, OLD, NONE),
            (r"C:\Users\a\Documents\d.txt", 5, OLD, NONE),
            (r"C:\Users\a\Documents\proj\package.json", 1, OLD, NONE),
            (r"C:\Users\a\Documents\proj\node_modules\m.js", 9, OLD, NONE),
            (r"C:\Users\a\OneDrive\cloud.txt", 3, OLD, NONE),
        ]);
        let all = custom("all", r"{volume}\**", Scope::Whole);
        let f = run(&t, &[all], &[]);
        let all = rule(&f, "all").expect("a catch-all finding");
        let got = paths(all);
        for p in &got {
            assert!(
                !["C:", r"C:\Users", r"C:\Users\a", r"C:\Users\a\Documents"].contains(&p.as_str()),
                "{p}"
            );
            assert!(!p.starts_with(r"C:\Windows"), "{p}");
            assert!(!p.starts_with(r"C:\Users\a\OneDrive"), "{p}");
        }
        assert!(got.contains(&r"C:\Users\a\Documents\d.txt".to_string()));
        assert!(all.blocked > 0);
        // Every target passes the protection check on its own.
        let idx = index(&env(), &[]);
        for t in &all.targets {
            assert!(idx.may_delete_subtree(&t.path));
        }
    }

    #[test]
    fn protected_below_splits_claim() {
        let t = tree(&[
            (r"C:\data\keep\k1", 100, OLD, NONE),
            (r"C:\data\a.bin", 10, OLD, NONE),
            (r"C:\data\sub\b", 20, OLD, NONE),
        ]);
        let keep = [(r"C:\data\keep", Protect::Subtree)];
        let f = run(&t, &[custom("data", r"C:\data", Scope::Whole)], &keep);
        let data = rule(&f, "data").unwrap();
        assert_eq!(paths(data), [r"C:\data\a.bin", r"C:\data\sub"]);
        assert!(data.targets.iter().all(|t| t.scope == Scope::Whole));
        assert_eq!(allocated(data), 30);
        assert!(data.blocked > 0);

        // Contents scope: the folder can't be emptied whole, so its
        // deletable children are listed instead.
        let f = run(&t, &[custom("data", r"C:\data", Scope::Contents)], &keep);
        let data = rule(&f, "data").unwrap();
        assert_eq!(paths(data), [r"C:\data\a.bin", r"C:\data\sub"]);
        assert!(data.targets.iter().all(|t| t.scope == Scope::Whole));

        // Nothing protected: one Contents target.
        let f = run(&t, &[custom("data", r"C:\data", Scope::Contents)], &[]);
        let data = rule(&f, "data").unwrap();
        assert_eq!(paths(data), [r"C:\data"]);
        assert_eq!(data.targets[0].scope, Scope::Contents);
        assert_eq!(allocated(data), 130);
    }

    #[test]
    fn user_protect_blocks_builtin_allow_claim() {
        let t = tree(&[(
            r"C:\Windows\SoftwareDistribution\Download\pkg",
            100,
            OLD,
            NONE,
        )]);
        let f = run(&t, &[], &[]);
        let update = category(&f, "windows.update_cache").expect("an update cache finding");
        assert_eq!(allocated(update), 100);
        for user in [r"C:\Windows\SoftwareDistribution", "C:"] {
            let f = run(&t, &[], &[(user, Protect::Hard)]);
            let claimed = category(&f, "windows.update_cache").map_or(0, |c| c.targets.len());
            assert_eq!(claimed, 0, "{user}");
        }
    }

    #[test]
    fn cloud_nodes_are_not_claimed() {
        let t = tree(&[
            (r"C:\p\node_modules\", 0, OLD, NodeFlags::CLOUD),
            (r"C:\p\package.json", 1, OLD, NONE),
            (r"C:\p\node_modules\x.js", 10, OLD, NONE),
            (
                r"C:\Users\a\AppData\Local\Temp\c.tmp",
                5,
                OLD,
                NodeFlags::CLOUD,
            ),
            (r"C:\Users\a\AppData\Local\Temp\d.tmp", 6, OLD, NONE),
        ]);
        let f = run(&t, &[], &[]);
        assert!(category(&f, "dev.node_modules").is_none());
        let temp = category(&f, "windows.temp.user").unwrap();
        assert_eq!(paths(temp), [format!(r"{TEMP}\d.tmp")]);
        assert_eq!(allocated(temp), 6);
    }

    #[test]
    fn extra_links_add_nothing() {
        let t = tree(&[
            (r"C:\Users\a\AppData\Local\Temp\x", 100, OLD, NONE),
            (
                r"C:\Users\a\AppData\Local\Temp\l",
                100,
                OLD,
                NodeFlags::EXTRA_LINK,
            ),
            (r"C:\p\package.json", 1, OLD, NONE),
            (r"C:\p\node_modules\a", 10, OLD, NONE),
            (r"C:\p\node_modules\l", 10, OLD, NodeFlags::EXTRA_LINK),
        ]);
        let f = run(&t, &[], &[]);
        assert_eq!(allocated(category(&f, "windows.temp.user").unwrap()), 100);
        assert_eq!(allocated(category(&f, "dev.node_modules").unwrap()), 10);
    }

    #[test]
    fn recycle_bin_estimate_from_tree() {
        let t = tree(&[
            (r"C:\$Recycle.Bin\S-1-5-21-x\$R1.bin", 500, OLD, NONE),
            (r"C:\$Recycle.Bin\S-1-5-21-x\$I1.bin", 1, OLD, NONE),
            (r"C:\$Recycle.Bin\S-1-5-21-other\$R2.bin", 70, OLD, NONE),
        ]);
        let f = run(&t, &[], &[]);
        let bin = category(&f, "windows.recycle_bin").expect("a Recycle Bin finding");
        assert_eq!(allocated(bin), 501);
        assert!(bin.targets.is_empty());
        assert_eq!(bin.risk, RiskLevel::Safe);

        let t = tree(&[(r"C:\$Recycle.Bin\S-1-5-21-other\$R2.bin", 70, OLD, NONE)]);
        assert!(category(&run(&t, &[], &[]), "windows.recycle_bin").is_none());
    }

    #[test]
    fn component_store_always_listed_without_estimate() {
        let f = run(&tree(&[]), &[], &[]);
        assert_eq!(f.len(), 1);
        let cs = category(&f, "windows.component_store").unwrap();
        assert!(cs.estimate.is_none());
        assert!(cs.targets.is_empty());
        assert_eq!(cs.risk, RiskLevel::Expert);
    }

    /// `folders` x (1 + 10 subfolders x 9 files) nodes, plus a chain
    /// `depth` folders deep with a project at the bottom.
    fn wide_and_deep(folders: usize, depth: usize) -> Tree {
        let mut b = TreeBuilder::new(1, &u("C:"));
        let mut next = 2u64;
        let mut key = || {
            next += 1;
            next
        };
        let sizes = Sizes {
            allocated: 4096,
            logical: 100,
        };
        for i in 0..folders {
            let d = key();
            b.push_dir(d, 1, &u(&format!("d{i}")), OLD, NONE);
            for j in 0..10 {
                let s = key();
                b.push_dir(s, d, &u(&format!("s{j}")), OLD, NONE);
                for k in 0..9 {
                    b.push_file(s, &u(&format!("f{k}.txt")), sizes, OLD, NONE, None);
                }
            }
        }
        // A deep chain with a project at the bottom: no recursion anywhere.
        let mut parent = 1;
        for i in 0..depth {
            let d = key();
            b.push_dir(d, parent, &u(&format!("c{i}")), OLD, NONE);
            parent = d;
        }
        b.push_file(parent, &u("package.json"), sizes, OLD, NONE, None);
        let nm = key();
        b.push_dir(nm, parent, &u("node_modules"), OLD, NONE);
        b.push_file(nm, &u("x.js"), sizes, OLD, NONE, None);
        b.build()
    }

    /// The fastest of three runs of `find` over `t`, with its result.
    fn timed_find(t: &Tree) -> (std::time::Duration, Vec<Finding>) {
        let mut best = None;
        let mut found = Vec::new();
        for _ in 0..3 {
            let mine = custom("nm", r"{volume}\**\node_modules", Scope::Whole);
            let start = std::time::Instant::now();
            found = run(t, &[mine], &[]);
            let took = start.elapsed();
            best = Some(best.map_or(took, |b: std::time::Duration| b.min(took)));
        }
        (best.unwrap(), found)
    }

    #[test]
    fn find_is_linear() {
        // Ten times the nodes must take well under a hundred times as long
        // (which quadratic work would). Comparing two runs rather than
        // timing one against a fixed limit keeps the test stable on a
        // loaded machine and in debug builds.
        let small = wide_and_deep(200, 500);
        let large = wide_and_deep(2_000, 5_000);
        assert!(small.len() > 20_000);
        assert!(large.len() > 200_000);

        let (small_took, f) = timed_find(&small);
        let nm = category(&f, "dev.node_modules").unwrap();
        assert_eq!(nm.targets.len(), 1);
        let (large_took, f) = timed_find(&large);
        let nm = category(&f, "dev.node_modules").unwrap();
        assert_eq!(nm.targets.len(), 1);
        assert_eq!(allocated(nm), 4096);

        // Guard against a tiny divisor when the small run is very fast.
        let floor = std::time::Duration::from_millis(5);
        let ratio = large_took.as_secs_f64() / small_took.max(floor).as_secs_f64();
        assert!(
            ratio < 25.0,
            "{small_took:?} for {} nodes, {large_took:?} for {} nodes",
            small.len(),
            large.len()
        );
    }

    fn found(risk: RiskLevel, nodes: &[(NodeId, u64)], known: bool) -> Finding {
        let sizes = |allocated| Sizes {
            allocated,
            logical: allocated,
        };
        let target = |&(node, bytes): &(NodeId, u64)| FoundTarget {
            node,
            path: Vec::new(),
            scope: Scope::Whole,
            sizes: sizes(bytes),
        };
        Finding {
            source: Source::HandPicked,
            name: String::new(),
            risk,
            targets: nodes.iter().map(target).collect(),
            estimate: known.then(|| sizes(nodes.iter().map(|n| n.1).sum())),
            blocked: 0,
            filter: Filter::default(),
        }
    }

    #[test]
    fn an_entry_found_twice_counts_once() {
        let t = crate::view::testing::tree(&[("a", 1), ("b", 1), ("c", 1)]);
        let n: Vec<NodeId> = t.children(t.root()).collect();
        let sum = freeable(&[
            found(RiskLevel::Safe, &[(n[0], 10), (n[1], 20)], true),
            found(RiskLevel::Review, &[(n[1], 20), (n[2], 40)], true),
            found(RiskLevel::Expert, &[(n[2], 400)], true),
        ]);
        let all = Freeable {
            safe: 30,
            review: 40,
            unknown: 0,
        };
        assert_eq!(sum, all);
    }

    #[test]
    fn unknown_sizes_are_counted_not_guessed() {
        let mut bin = found(RiskLevel::Review, &[], true);
        bin.estimate = Some(Sizes {
            allocated: 7,
            logical: 7,
        });
        let sum = freeable(&[found(RiskLevel::Safe, &[], false), bin]);
        assert_eq!((sum.safe, sum.review, sum.unknown), (0, 7, 1));
    }
}
