//! Choosing what to clean. Nothing in here deletes anything.

use std::cmp::Reverse;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, Entity, FocusHandle, Focusable, FontWeight, Hsla, IntoElement,
    KeyDownEvent, Pixels, Role, ScrollStrategy, SharedString, Stateful, TextStyle,
    UniformListScrollHandle, WeakEntity, Window, div, px, relative, uniform_list,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::checkbox::Checkbox;
use gpui_component::menu::ShowContextMenu;
use gpui_component::table::{Column, DataTable, TableDelegate, TableEvent, TableState};
use gpui_component::{ActiveTheme, Disableable, FocusableExt, Icon, IconName, Sizable};
use space_hunter_core::cleanup::{
    Basket, Category, CategoryAction, ChoiceId, Disposal, Finding, PlanItem, PlanWarning,
    RiskLevel, Source, builtin_categories,
};
use space_hunter_core::tree::NodeId;
use space_hunter_core::tunable::{Blocked, Choice, TunableId, TunableState};
use space_hunter_core::view::format::{count, display_name, size};

use super::columns::{self, HasWidths, Widths, fitted};
use super::details::tip_of_lines;
use super::icons::Extra;
use super::overview::WIDEST;
use super::parts::{
    amount, button, card, figure_in, figure_of, on_strip, risk_dot, risk_tag, seen_on_strip, strip,
    subheading, text,
};
use super::ring::ring;
use super::theme::{
    BOX_CORNER, CARD_CORNER, FIGURE, HEADLINE, LOW_FIGURE, NOTE, PART, SMALL, TICK_CORNER, TITLE,
    chosen_line, current, edge, focus_ring, soft_blue, strip_look, tint, track,
};
use super::tree_table::name;
use super::volume::{AddToPlan, Collapse, CopyPath, Expand, GoInto, GoUp, Tick};
use super::{LEFT, RIGHT, beside_page};
use crate::session::{Checked, Cleanup, Found, Looking, Planned, Scanned, Session, stops};
use crate::strings;

/// Problems in the config file that are shown; the rest are counted.
const PROBLEMS: usize = 3;
const PLAN_ROW: Pixels = px(44.);
/// In windows narrower than this, and in low ones, the plan is a bar at the
/// bottom.
const PLAN_BESIDE_FROM: Pixels = px(960.);
/// Nor is the plan beside the list if that leaves less than this for it:
/// names or columns would be cut off.
const LIST_FROM: Pixels = px(620.);
/// A window lower than this is a low one.
const LOW_BELOW: Pixels = px(680.);
/// How wide the plan is beside the list.
const PLAN: Pixels = px(300.);
/// So many lines a tooltip has at most.
const MOST_IN_TIP: usize = 8;
/// With less room than this for the tabs, each has only its figures.
const WIDE_TABS_FROM: Pixels = px(760.);
/// Between cards.
const BETWEEN: Pixels = px(12.);

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum Col {
    /// With the group next to it, and what there is to know below it.
    Name,
    What,
    Size,
    /// Not columns: the tabs and the line below the name say them.
    Risk,
    Note,
}

/// A Risk Level with more entries than this has headings of its own, by where
/// they come from (R108).
const MOST_TOGETHER: usize = 12;

/// How many rows are brought into sight when a row is opened.
const MOST_SHOWN: usize = 4;

const COLUMNS: [(Col, &str, f32); 3] = [
    (Col::Name, strings::NAME, 240.),
    (Col::What, strings::WHAT_HAPPENS, 168.),
    (Col::Size, strings::ESTIMATE, 100.),
];
/// Room for a name and two lines below it.
const ROW: Pixels = px(60.);
/// In a low window, for one line below the name.
const LOW_ROW: Pixels = px(48.);
const HEAD_ROW: Pixels = px(32.);
const LOW_HEAD_ROW: Pixels = px(24.);
/// So many rows are always in sight, whatever there is to say below them.
const LEAST_ROWS: f32 = 2.;
/// About what stands beside the text of a row: arrow, tick box and gaps.
const BESIDE_TEXT: Pixels = px(88.);

const RISKS: [RiskLevel; 3] = [RiskLevel::Safe, RiskLevel::Review, RiskLevel::Expert];

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum Row {
    /// A heading in a long Risk Level: where its entries come from.
    Part(RiskLevel, &'static str),
    /// By its place in what was found.
    Finding(usize),
    Target(usize, usize),
    /// How many protected items a Finding left out.
    Protected(usize),
    Picked(NodeId),
    /// All copies that are ticked in Duplicates.
    Copies,
    /// A Windows setting, by its place in what was read.
    Setting(usize),
    /// A value that a setting can be given.
    Choice(usize, usize),
    /// The settings are not there yet.
    NoSettings,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum Ticked {
    No,
    Some,
    All,
}

/// What stands in the tab of a Risk Level.
#[derive(Default)]
struct Level {
    /// The largest first, and what has no size yet after it. Then the
    /// settings, in their own order.
    entries: Vec<Row>,
    /// The headings of a long one, each with its entries. The one that frees
    /// most comes first.
    parts: Vec<(&'static str, Vec<Row>)>,
}

struct CleanupDelegate {
    view: WeakEntity<CleanupView>,
    session: Entity<Session>,
    /// `None` once the page is closed, as in `TreeDelegate`.
    scanned: Option<Arc<Scanned>>,
    /// What `rows` were made from.
    looking: Looking,
    picked: Vec<NodeId>,
    /// How many are ticked in Duplicates, and what they take.
    copies: (usize, u64),
    settings: Checked,
    /// Findings and settings with their rows shown.
    open: Vec<Row>,
    /// The other way round for headings: they start open, whenever they turn
    /// up.
    closed: Vec<Row>,
    /// Of each Risk Level, in the order of `RISKS`.
    levels: [Level; 3],
    /// The one whose tab is in front.
    tab: RiskLevel,
    /// What is listed in it.
    rows: Vec<Row>,
    widths: Widths,
    /// `ROW`, or `LOW_ROW` with one line below a name.
    row_height: Pixels,
    /// Of the table.
    focus: Option<FocusHandle>,
}

fn category(source: &Source) -> Option<&'static Category> {
    match source {
        Source::Category(id) => builtin_categories().iter().find(|c| c.id == *id),
        Source::CustomRule(_) | Source::HandPicked | Source::Duplicates | Source::Tunable(_) => {
            None
        }
    }
}

fn group(source: &Source) -> &'static str {
    category(source).map_or(strings::CUSTOM_RULES, |c| &c.group)
}

/// What happens to a Finding if nothing else is chosen.
fn usual_disposal(f: &Finding) -> Disposal {
    category(&f.source).map_or_else(|| f.risk.default_disposal(), Category::disposal)
}

pub(super) fn what_happens(disposal: Disposal, source: &Source) -> &'static str {
    match (disposal, category(source).map(|c| &c.action)) {
        (Disposal::Delete, _) => strings::DELETED,
        (Disposal::Recycle, _) => strings::RECYCLED,
        (Disposal::Command, Some(CategoryAction::EmptyRecycleBin)) => strings::EMPTIES_BIN,
        (Disposal::Command, None) => strings::CHANGES_SETTING,
        (Disposal::Command, Some(_)) => strings::RUNS_COMMAND,
    }
}

impl CleanupDelegate {
    fn found(&self) -> Option<&Found> {
        match &self.looking {
            Looking::Done(found) => Some(found),
            Looking::NotYet | Looking::Running | Looking::Failed(_) => None,
        }
    }

    fn finding(&self, i: usize) -> Option<&Finding> {
        self.found()?.findings.get(i)
    }

    fn setting(&self, i: usize) -> Option<&TunableState> {
        match &self.settings {
            Checked::Done(settings) => settings.states.get(i),
            Checked::NotYet | Checked::Running | Checked::Failed => None,
        }
    }

    fn cleanup<'a>(&self, cx: &'a App) -> Option<&'a Cleanup> {
        let root = &self.scanned.as_ref()?.volume.root;
        self.session.read(cx).cleanup(root)
    }

    /// For when the page is closed.
    fn let_go(&mut self) {
        self.scanned = None;
        self.looking = Looking::NotYet;
        self.settings = Checked::NotYet;
        self.rows.clear();
    }

    fn planned<'a>(&self, cx: &'a App) -> Option<&'a Planned> {
        self.cleanup(cx)?.planned.as_deref()
    }

    /// The row that shows and hides this one.
    fn parent(&self, row: Row) -> Option<Row> {
        match row {
            Row::Target(i, _) | Row::Protected(i) => Some(Row::Finding(i)),
            Row::Choice(i, _) => Some(Row::Setting(i)),
            Row::Finding(_) | Row::Picked(_) | Row::Copies | Row::Setting(_) | Row::NoSettings => {
                let (risk, part) = (self.risk(row)?, self.part(row)?);
                let is_there = self.level(risk).parts.iter().any(|p| p.0 == part);
                is_there.then_some(Row::Part(risk, part))
            }
            Row::Part(..) => None,
        }
    }

    /// The part of a long Risk Level that an entry stands in.
    fn part(&self, row: Row) -> Option<&'static str> {
        match row {
            Row::NoSettings => Some(strings::WINDOWS_SETTINGS),
            _ => self.origin(row),
        }
    }

    fn level(&self, risk: RiskLevel) -> &Level {
        let at = RISKS.iter().position(|r| *r == risk);
        &self.levels[at.unwrap_or(0)]
    }

    /// The headings of a Risk Level. None if it is short, or if there would
    /// be only one.
    fn split(&self, entries: &[Row]) -> Vec<(&'static str, Vec<Row>)> {
        if entries.len() <= MOST_TOGETHER {
            return Vec::new();
        }
        let mut parts: Vec<(&'static str, Vec<Row>)> = Vec::new();
        for &row in entries {
            let Some(part) = self.part(row) else { continue };
            match parts.iter_mut().find(|(p, _)| *p == part) {
                Some((_, rows)) => rows.push(row),
                None => parts.push((part, vec![row])),
            }
        }
        if parts.len() < 2 {
            return Vec::new();
        }
        // The settings stay at the end, as they do without headings.
        parts.sort_by_key(|(p, rows)| (*p == strings::WINDOWS_SETTINGS, Reverse(self.sum(rows).0)));
        parts
    }

    /// The entries that a heading is about.
    fn under(&self, heading: Row) -> &[Row] {
        let Row::Part(risk, part) = heading else {
            return &[];
        };
        let parts = &self.level(risk).parts;
        parts.iter().find(|p| p.0 == part).map_or(&[], |p| &p.1)
    }

    fn is_open(&self, row: Row) -> bool {
        match row {
            Row::Part(..) => !self.closed.contains(&row),
            _ => self.open.contains(&row),
        }
    }

    fn set_open(&mut self, row: Row, open: bool) {
        let (list, listed) = match row {
            Row::Part(..) => (&mut self.closed, !open),
            _ => (&mut self.open, open),
        };
        list.retain(|r| *r != row);
        if listed {
            list.push(row);
        }
    }

    /// Whether `row` is somewhere below `of`.
    fn is_in(&self, row: Row, of: Row) -> bool {
        let parent = self.parent(row);
        parent.is_some_and(|p| p == of || self.is_in(p, of))
    }

    /// The entries of a Risk Level, in their order.
    fn entries(&self, risk: RiskLevel) -> Vec<Row> {
        let findings = self.found().map_or(&[][..], |f| &f.findings);
        let findings = (0..findings.len()).map(Row::Finding);
        let picked = self.picked.iter().map(|&n| Row::Picked(n));
        let mut rows: Vec<Row> = findings
            .chain(picked)
            .chain((self.copies.0 > 0).then_some(Row::Copies))
            .filter(|&r| self.risk(r) == Some(risk))
            .collect();
        rows.sort_by_key(|&r| Reverse(self.estimate(r)));
        // They need the whole list to be there, as the plan does.
        if risk == RiskLevel::Expert && self.found().is_some() {
            match &self.settings {
                Checked::Done(settings) => {
                    rows.extend((0..settings.states.len()).map(Row::Setting))
                }
                Checked::NotYet | Checked::Running | Checked::Failed => rows.push(Row::NoSettings),
            }
        }
        rows
    }

    /// What an entry would free. Of a setting, with the usual choice.
    fn estimate(&self, row: Row) -> Option<u64> {
        match row {
            Row::Finding(i) => Some(self.finding(i)?.estimate?.allocated),
            Row::Picked(node) => {
                let tree = &self.scanned.as_ref()?.result.tree;
                Some(tree.sizes(node).allocated)
            }
            Row::Copies => Some(self.copies.1),
            Row::Setting(i) => {
                let s = self.setting(i)?;
                s.choices.get(s.recommended?)?.gain
            }
            Row::Part(..)
            | Row::Target(..)
            | Row::Protected(_)
            | Row::Choice(..)
            | Row::NoSettings => None,
        }
    }

    /// Lists everything again. All else reads what is kept here, so that
    /// scrolling sorts and adds up nothing.
    fn list_rows(&mut self) {
        self.levels = RISKS.map(|risk| {
            let entries = self.entries(risk);
            let parts = self.split(&entries);
            Level { entries, parts }
        });
        self.rows = self.listed(self.tab);
    }

    /// The rows in the tab of a Risk Level.
    fn listed(&self, risk: RiskLevel) -> Vec<Row> {
        let level = self.level(risk);
        let mut rows = Vec::new();
        if level.parts.is_empty() {
            self.list_entries(&level.entries, &mut rows);
        }
        for (part, entries) in &level.parts {
            let heading = Row::Part(risk, part);
            rows.push(heading);
            if self.is_open(heading) {
                self.list_entries(entries, &mut rows);
            }
        }
        rows
    }

    /// Entries, each with its own rows if they are shown.
    fn list_entries(&self, entries: &[Row], rows: &mut Vec<Row>) {
        for &row in entries {
            rows.push(row);
            if !self.is_open(row) {
                continue;
            }
            match row {
                Row::Finding(i) => {
                    let Some(f) = self.finding(i) else { continue };
                    rows.extend((0..f.targets.len()).map(|t| Row::Target(i, t)));
                    if f.blocked > 0 {
                        rows.push(Row::Protected(i));
                    }
                }
                Row::Setting(i) => {
                    let choices = self.setting(i).map_or(0, |s| s.choices.len());
                    rows.extend((0..choices).map(|c| Row::Choice(i, c)));
                }
                _ => {}
            }
        }
    }

    /// The choice that a row belongs to.
    fn choice(&self, row: Row) -> Option<ChoiceId> {
        match row {
            Row::Part(..) | Row::NoSettings => None,
            Row::Setting(i) | Row::Choice(i, _) => {
                Some(ChoiceId::Tunable(self.setting(i)?.id.clone()))
            }
            Row::Finding(i) | Row::Target(i, _) | Row::Protected(i) => {
                Some(ChoiceId::Finding(self.finding(i)?.source.clone()))
            }
            Row::Picked(node) => Some(ChoiceId::Picked(node)),
            Row::Copies => Some(ChoiceId::Duplicates),
        }
    }

    fn can_open(&self, row: Row) -> bool {
        match row {
            Row::Finding(i) => {
                let f = self.finding(i);
                f.is_some_and(|f| !f.targets.is_empty() || f.blocked > 0)
            }
            Row::Setting(i) => self.setting(i).is_some_and(|s| !s.choices.is_empty()),
            Row::Part(..) => true,
            _ => false,
        }
    }

    /// `None` if there is nothing to tick.
    fn ticked(&self, row: Row, cx: &App) -> Option<Ticked> {
        let all = |on| if on { Ticked::All } else { Ticked::No };
        let basket = self.cleanup(cx).map(|c| &c.basket);
        match row {
            Row::Part(..) => self.group_ticked(row, cx),
            Row::Protected(_) | Row::NoSettings => None,
            Row::Setting(i) | Row::Choice(i, _) => {
                let s = self.setting(i).filter(|s| !s.choices.is_empty())?;
                let chosen = basket.and_then(|b| b.tunable_choice(&s.id));
                Some(all(match row {
                    Row::Choice(_, c) => chosen == Some(c),
                    _ => chosen.is_some(),
                }))
            }
            Row::Picked(_) | Row::Copies => Some(Ticked::All),
            Row::Target(i, t) => {
                let source = &self.finding(i)?.source;
                Some(all(basket.is_some_and(|b| b.has_target(source, t))))
            }
            Row::Finding(i) => {
                let f = self.finding(i)?;
                let id = ChoiceId::Finding(f.source.clone());
                let Some(basket) = basket.filter(|b| b.has(&id)) else {
                    return Some(Ticked::No);
                };
                let of = f.targets.len();
                let some = basket.ticked_targets(&f.source, of) < of;
                Some(if some { Ticked::Some } else { Ticked::All })
            }
        }
    }

    /// The Findings that the tick box of a heading ticks. Only Safe Categories
    /// are ever ticked together, and Custom Rules are not (R39), so nowhere
    /// else is there such a box.
    fn ticked_together(&self, heading: Row) -> impl Iterator<Item = (Row, &Finding)> {
        let entries = self.under(heading).iter();
        let findings = entries.filter_map(|&row| match row {
            Row::Finding(i) => Some((row, self.finding(i)?)),
            _ => None,
        });
        findings.filter(|(_, f)| f.goes_with_all_safe())
    }

    /// Of a heading: whether all it can tick is ticked, or anything below it.
    fn group_ticked(&self, heading: Row, cx: &App) -> Option<Ticked> {
        let mut together = self.ticked_together(heading).peekable();
        together.peek()?;
        Some(
            if together.all(|(row, _)| self.ticked(row, cx) == Some(Ticked::All)) {
                Ticked::All
            } else if self.count_ticked(self.under(heading), cx) > 0 {
                Ticked::Some
            } else {
                Ticked::No
            },
        )
    }

    /// How many of these entries are ticked, also if only in part.
    fn count_ticked(&self, entries: &[Row], cx: &App) -> usize {
        let ticked = |r: &&Row| !matches!(self.ticked(**r, cx), None | Some(Ticked::No));
        entries.iter().filter(ticked).count()
    }

    fn name(&self, row: Row) -> Option<String> {
        let tree = &self.scanned.as_ref()?.result.tree;
        Some(match row {
            Row::Part(_, part) => part.into(),
            Row::Finding(i) => self.finding(i)?.name.clone(),
            Row::Target(i, t) => display_name(&self.finding(i)?.targets.get(t)?.path),
            Row::Protected(i) => strings::left_out(&count(self.finding(i)?.blocked)),
            Row::Picked(node) => display_name(&tree.path_utf16(node)),
            Row::Copies => strings::EXTRA_COPIES.into(),
            Row::Setting(i) => self.setting(i)?.name.clone(),
            Row::Choice(i, c) => {
                let s = self.setting(i)?;
                let value = strings::value(&s.choices.get(c)?.value);
                if s.recommended == Some(c) {
                    strings::recommended(&value)
                } else {
                    value
                }
            }
            Row::NoSettings => match self.settings {
                Checked::Failed => strings::SETTINGS_FAILED.into(),
                _ => strings::CHECKING_SETTINGS.into(),
            },
        })
    }

    fn cell(&self, row: Row, col: Col, cx: &App) -> Option<String> {
        if col == Col::Name {
            return self.name(row);
        }
        let (source, estimate, usual) = match row {
            Row::Part(..) => {
                let (known, unknown) = self.sum(self.under(row));
                return match col {
                    Col::Size => sum_says(known, unknown),
                    Col::What => also_unknown(known, unknown),
                    Col::Name | Col::Risk | Col::Note => None,
                };
            }
            Row::Protected(_) | Row::NoSettings => return None,
            _ if col == Col::Risk => {
                // Its places stand below it.
                let of_place = matches!(row, Row::Target(..) | Row::Choice(..));
                let risk = self.risk(row).filter(|_| !of_place);
                return risk.map(|r| strings::risk(r).into());
            }
            Row::Setting(i) => return self.setting_cell(i, col, cx),
            Row::Choice(i, c) => {
                let choice = self.setting(i)?.choices.get(c)?;
                return match col {
                    Col::Size => Some(gain(choice)),
                    Col::What => Some(strings::when(choice.restart).into()),
                    Col::Name | Col::Risk | Col::Note => None,
                };
            }
            Row::Target(i, t) => {
                let target = self.finding(i)?.targets.get(t)?;
                return (col == Col::Size).then(|| size(target.sizes.allocated));
            }
            Row::Finding(i) => {
                let f = self.finding(i)?;
                let estimate = f.estimate.map(|s| s.allocated);
                (f.source.clone(), estimate, usual_disposal(f))
            }
            Row::Picked(node) => {
                let bytes = self.scanned.as_ref()?.result.tree.sizes(node).allocated;
                let usual = RiskLevel::Review.default_disposal();
                (Source::HandPicked, Some(bytes), usual)
            }
            Row::Copies => (Source::Duplicates, Some(self.copies.1), Disposal::Recycle),
        };
        let planned = self.planned(cx);
        let id = self.choice(row)?;
        let item = planned.and_then(|p| p.item(&id));
        Some(match col {
            Col::Name | Col::Risk => return None,
            Col::Size => estimate.map_or_else(|| strings::UNKNOWN.into(), size),
            Col::What => what_happens(item.map_or(usual, |i| i.1.disposal), &source).into(),
            Col::Note => return self.note(&id, cx),
        })
    }

    /// What stands in the way of something chosen.
    fn note(&self, id: &ChoiceId, cx: &App) -> Option<String> {
        let planned = self.planned(cx)?;
        if let Some(why) = planned.refused(id) {
            return Some(strings::refused(why).into());
        }
        let item = planned.item(id);
        // What keeps it from running comes first.
        let first = item.and_then(|(i, _)| planned.warnings(i).find(|w| stops(w)));
        let held = planned.built.held_back.len();
        if first.is_none() && *id == ChoiceId::Duplicates && held > 0 {
            return Some(strings::held_back(held));
        }
        let (i, _) = item?;
        let first = first.or_else(|| planned.warnings(i).next())?;
        Some(strings::warning_note(first))
    }

    fn setting_cell(&self, i: usize, col: Col, cx: &App) -> Option<String> {
        let s = self.setting(i)?;
        let id = ChoiceId::Tunable(s.id.clone());
        let chosen = self
            .cleanup(cx)
            .and_then(|c| c.basket.tunable_choice(&s.id));
        // Without a choice, what it would free if the user made the usual one.
        let choice = chosen.or(s.recommended).and_then(|c| s.choices.get(c));
        match col {
            Col::Name | Col::Risk => None,
            Col::Size => choice.map(gain),
            Col::What => s.current.as_ref().map(strings::is_now),
            Col::Note => match (&s.blocked, s.choices.is_empty()) {
                (Some(why), _) => Some(strings::blocked(why)),
                (None, true) => Some(strings::NOTHING_TO_GAIN.into()),
                (None, false) => self.note(&id, cx),
            },
        }
    }

    /// Of an entry and what belongs to it.
    fn risk(&self, row: Row) -> Option<RiskLevel> {
        match row {
            Row::Part(risk, _) => Some(risk),
            Row::Finding(i) | Row::Target(i, _) | Row::Protected(i) => Some(self.finding(i)?.risk),
            Row::Picked(_) | Row::Copies => Some(RiskLevel::Review),
            Row::Setting(_) | Row::Choice(..) | Row::NoSettings => Some(RiskLevel::Expert),
        }
    }

    /// What these entries would free, if any size is known, and how many
    /// sizes are not.
    fn sum(&self, entries: &[Row]) -> (Option<u64>, usize) {
        // What can't be changed frees nothing.
        let counts = |r: &&Row| match **r {
            Row::Setting(i) => self.setting(i).is_some_and(|s| !s.choices.is_empty()),
            Row::NoSettings => false,
            _ => true,
        };
        let sizes = entries.iter().filter(counts).map(|&r| self.estimate(r));
        sizes.fold((None, 0), |(known, unknown), size| match size {
            Some(size) => (Some(known.unwrap_or(0) + size), unknown),
            None => (known, unknown + 1),
        })
    }

    /// The line below a name, and whether it is about something in the way.
    fn below(&self, row: Row, cx: &App) -> Option<(String, bool)> {
        if let Some(note) = self.cell(row, Col::Note, cx) {
            return Some((note, true));
        }
        let about = match row {
            Row::Part(..) => {
                let entries = self.under(row);
                strings::entries_ticked(count_entries(entries), self.count_ticked(entries, cx))
            }
            Row::Finding(i) => match category(&self.finding(i)?.source) {
                Some(c) => c.description.clone(),
                None => strings::ABOUT_CUSTOM_RULE.into(),
            },
            Row::Picked(_) => strings::ABOUT_PICKED.into(),
            Row::Copies => strings::about_copies(self.copies.0),
            Row::Setting(i) => self.setting(i)?.description.clone(),
            Row::Target(..) | Row::Protected(_) | Row::Choice(..) | Row::NoSettings => return None,
        };
        Some((about, false))
    }

    /// Where an entry comes from, in a word.
    fn origin(&self, row: Row) -> Option<&'static str> {
        match row {
            Row::Finding(i) => Some(group(&self.finding(i)?.source)),
            Row::Picked(_) => Some(strings::PICKED_BY_HAND),
            Row::Copies => Some(strings::PLACE_DUPLICATES),
            Row::Setting(_) => Some(strings::WINDOWS_SETTINGS),
            _ => None,
        }
    }

    fn name_cell(&self, at: usize, cx: &App) -> Option<AnyElement> {
        let row = *self.rows.get(at)?;
        let name = self.name(row)?;
        let theme = cx.theme();
        let (muted, warning) = (theme.muted_foreground, theme.warning);
        let is_heading = matches!(row, Row::Part(..));
        let is_entry = !matches!(
            row,
            Row::Target(..) | Row::Protected(_) | Row::Choice(..) | Row::NoSettings
        );
        let entry = match row {
            Row::Target(..) | Row::Protected(_) | Row::Choice(..) => self.parent(row),
            _ => Some(row),
        };
        let in_part = entry.is_some_and(|e| self.parent(e).is_some());
        let title = div()
            .min_w_0()
            .truncate()
            .when(is_heading, |title| title.text_size(PART))
            .when(is_entry, |title| title.font_weight(FontWeight::SEMIBOLD))
            .child(name.clone());
        // The heading says it already.
        let origin = self.origin(row).filter(|_| !in_part).map(|origin| {
            div()
                .flex_none()
                .text_size(SMALL)
                .text_color(muted)
                .child(origin)
        });
        let title = div()
            .flex()
            .items_baseline()
            .gap_2()
            .child(title)
            .children(origin);
        let below = self.below(row, cx).map(|(line, in_the_way)| {
            div()
                .whitespace_normal()
                .line_clamp(if self.row_height == LOW_ROW { 1 } else { 2 })
                .text_ellipsis()
                .line_height(relative(1.3))
                .text_size(SMALL)
                .text_color(if in_the_way { warning } else { muted })
                .child(line)
        });
        let label = div().flex_1().min_w_0().child(title).children(below);
        let indent = if in_part { STEP } else { px(0.) }
            + match row {
                Row::Part(..) | Row::Finding(_) | Row::Setting(_) => px(0.),
                // They have no arrow.
                Row::Picked(_) | Row::Copies | Row::NoSettings => STEP,
                Row::Target(..) | Row::Protected(_) | Row::Choice(..) => STEP * 2.,
            };
        let cell = div().flex().items_center().gap_2().size_full();
        let mut cell = cell.pl(indent);
        if is_heading || matches!(row, Row::Finding(_) | Row::Setting(_)) {
            let arrow = div().id(("cleanup-arrow", at)).w(px(16.)).flex_none();
            cell = cell.child(arrow.when(self.can_open(row), |arrow| {
                let view = self.view.clone();
                let icon = if self.is_open(row) {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                };
                arrow
                    .debug_selector(|| format!("cleanup-arrow-{at}"))
                    .child(Icon::new(icon).small())
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        // It fails when the page is closed.
                        let _ = view.update(cx, |v, cx| v.toggle(row, cx));
                    })
            }));
        }
        if let Some(ticked) = self.ticked(row, cx) {
            let view = self.view.clone();
            let tick = Checkbox::new(("tick", at))
                .checked(ticked == Ticked::All)
                .indeterminate(ticked == Ticked::Some)
                // The space bar ticks the selected row.
                .tab_stop(false)
                .accessibility_label(name)
                .on_click(move |_, _, cx| {
                    let _ = view.update(cx, |v, cx| v.tick(row, cx));
                });
            let tick = div()
                .flex_none()
                .debug_selector(|| format!("tick-{at}"))
                .child(tick);
            cell = cell.child(tick);
        }
        if let Row::Part(_, part) = row {
            let icon = Icon::new(part_icon(part)).small().text_color(theme.link);
            let tile = div()
                .flex_none()
                .size(px(32.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(theme.radius)
                .bg(soft_blue(cx));
            cell = cell.child(tile.child(icon));
        }
        Some(cell.child(label).into_any_element())
    }

    /// Whether the name of a row and the line below it can be read in full, or
    /// seem to: when in doubt they can't.
    fn fits(&self, row: Row, window: &Window, cx: &App) -> (bool, bool) {
        let family = cx.theme().font_family.clone();
        let wide = |says: &str, size: Pixels, font_weight: FontWeight| {
            let style = TextStyle {
                font_family: family.clone(),
                font_weight,
                ..window.text_style()
            };
            let says = says.replace(['\n', '\r'], " ");
            let run = style.to_run(says.len());
            let text = window.text_system();
            text.shape_line(says.into(), size, &[run], None).width
        };
        let in_part = self.parent(row).is_some();
        let room = self.widths.get(0) - BESIDE_TEXT - if in_part { STEP } else { px(0.) };
        let origin = self.origin(row).filter(|_| !in_part);
        let origin = origin.map_or(px(0.), |o| wide(o, SMALL, FontWeight::NORMAL) + px(8.));
        let name = self.name(row).unwrap_or_default();
        let name = wide(
            &name,
            window.text_style().font_size.to_pixels(window.rem_size()),
            FontWeight::SEMIBOLD,
        );
        let below = self.below(row, cx).map(|below| below.0).unwrap_or_default();
        let below = wide(&below, SMALL, FontWeight::NORMAL);
        // Two lines are never full to the end.
        let lines = if self.row_height == LOW_ROW { 1. } else { 1.7 };
        (name + origin <= room, below <= room * lines)
    }

    /// Why the settings are not among the entries of a Risk Level.
    fn without_settings(&self, risk: RiskLevel) -> Option<&'static str> {
        let missing = self.level(risk).entries.contains(&Row::NoSettings);
        missing.then_some(match self.settings {
            Checked::Failed => strings::SETTINGS_FAILED,
            _ => strings::CHECKING_SETTINGS,
        })
    }

    /// How many are ticked in the tab of a Risk Level. A setting is, also
    /// while it is not listed.
    fn ticked_in(&self, risk: RiskLevel, cx: &App) -> usize {
        let basket = self.cleanup(cx).map(|c| &c.basket);
        let settings = basket.filter(|_| self.without_settings(risk).is_some());
        let settings = settings.map_or(0, |b| b.tunable_count());
        self.count_ticked(&self.level(risk).entries, cx) + settings
    }

    /// What a screen reader says of the tab of a Risk Level.
    fn level_says(&self, risk: RiskLevel, cx: &App) -> String {
        let name = strings::risk(risk);
        if self.found().is_none() {
            return format!("{name}, {}", strings::about_risk(risk));
        }
        let entries = &self.level(risk).entries;
        let (known, unknown) = self.sum(entries);
        let ticked = self.ticked_in(risk, cx);
        let about = match self.without_settings(risk) {
            Some(why) => {
                let ticked = (ticked > 0).then(|| format!("{}. ", strings::ticked(ticked)));
                let about = strings::about_risk(risk);
                format!("{}{why} {about}", ticked.unwrap_or_default())
            }
            None => strings::about_level(risk, count_entries(entries), ticked),
        };
        let parts = [
            Some(name.into()),
            sum_says(known, unknown),
            also_unknown(known, unknown),
            Some(about),
        ];
        let parts: Vec<String> = parts.into_iter().flatten().collect();
        parts.join(", ")
    }

    /// What a screen reader says of a cell.
    fn label(&self, row: Row, col: Col, cx: &App) -> Option<String> {
        let label = self.cell(row, col, cx)?;
        if col != Col::Name {
            return Some(label);
        }
        let ticked = self.ticked(row, cx).map(|ticked| match ticked {
            Ticked::No => strings::NOT_TICKED.to_string(),
            Ticked::Some => strings::PARTLY_TICKED.into(),
            Ticked::All => strings::TICKED.into(),
        });
        let parts = [
            Some(label),
            ticked,
            self.cell(row, Col::Risk, cx),
            self.origin(row).map(str::to_string),
            self.below(row, cx).map(|below| below.0),
        ];
        let parts: Vec<String> = parts.into_iter().flatten().collect();
        Some(parts.join(", "))
    }

    /// How much there is under a heading, next to the largest one.
    fn part_bar(&self, heading: Row, cx: &App) -> Option<Div> {
        let bytes = |entries| self.sum(entries).0.unwrap_or(0);
        let parts = &self.level(self.risk(heading)?).parts;
        let largest = parts.iter().map(|p| bytes(&p.1)).max()?.max(1);
        let share = bytes(self.under(heading)) as f32 / largest as f32;
        Some(amount(share, cx.theme().progress_bar.into(), cx).w_full())
    }
}

/// How far the rows of a heading or an entry stand to the right.
const STEP: Pixels = px(24.);

fn part_icon(part: &str) -> Icon {
    match part {
        "AI models" => IconName::Bot.into(),
        "Apps" => Extra::LayoutGrid.into(),
        "Browsers" => IconName::Globe.into(),
        "Developer" => Extra::Code.into(),
        "Graphics" => IconName::Cpu.into(),
        "Windows" => Extra::Layers.into(),
        strings::WINDOWS_SETTINGS => IconName::Settings.into(),
        strings::CUSTOM_RULES | strings::PICKED_BY_HAND => IconName::User.into(),
        strings::PLACE_DUPLICATES => IconName::Copy.into(),
        _ => IconName::Folder.into(),
    }
}

/// How many there are, without the line that says that the settings are not
/// there.
fn count_entries(entries: &[Row]) -> usize {
    entries.iter().filter(|r| **r != Row::NoSettings).count()
}

/// The size of several entries.
fn sum_says(known: Option<u64>, unknown: usize) -> Option<String> {
    match known {
        Some(bytes) => Some(size(bytes)),
        None => (unknown > 0).then(|| strings::UNKNOWN.into()),
    }
}

/// What that leaves out.
fn also_unknown(known: Option<u64>, unknown: usize) -> Option<String> {
    (unknown > 0 && known.is_some()).then(|| strings::plus_unknown(unknown))
}

fn gain(choice: &Choice) -> String {
    choice.gain.map_or_else(|| strings::UNKNOWN.into(), size)
}

/// The name of a Category or Custom Rule.
pub(super) fn source_name(source: &Source) -> String {
    match source {
        Source::Category(id) => category(source).map_or(id, |c| &c.name).clone(),
        Source::CustomRule(name) => name.clone(),
        Source::Duplicates => strings::EXTRA_COPIES.into(),
        Source::HandPicked | Source::Tunable(_) => String::new(),
    }
}

/// The totals. They are never added up: only the first is sure to come
/// at once, and is the large figure.
fn totals(planned: &Planned) -> Vec<(&'static str, String)> {
    let s = &planned.summary;
    let mut lines = vec![
        (strings::FREED_NOW, size(s.freed_now)),
        (strings::FREED_AFTER_EMPTYING, size(s.freed_after_empty)),
    ];
    if s.freed_after_restart > 0 {
        lines.push((strings::FREED_AFTER_RESTART, size(s.freed_after_restart)));
    }
    if s.unknown > 0 {
        lines.push((strings::NOT_KNOWN, strings::plus_unknown(s.unknown)));
    }
    lines
}

/// What is freed at once.
pub(super) fn total_figure(planned: &Planned, size: Pixels, cx: &App) -> Stateful<Div> {
    let (what, value) = totals(planned).swap_remove(0);
    figure_of(size, what, value, cx)
}

/// All that comes later, or is not known.
pub(super) fn total_lines(planned: &Planned, muted: Hsla) -> Div {
    let lines = totals(planned).into_iter().skip(1);
    let lines = lines.map(|(what, value)| total_line(what, value, muted));
    div().flex().flex_col().gap_1().children(lines)
}

pub(super) fn total_line(what: &'static str, value: String, muted: Hsla) -> Stateful<Div> {
    div()
        .id(what)
        .debug_selector(|| what.into())
        .role(gpui::Role::Label)
        .aria_value(format!("{what}: {value}"))
        .flex()
        .justify_between()
        .gap_2()
        .child(div().min_w_0().text_color(muted).child(what))
        .child(div().flex_none().child(value))
}

/// What happens to how much of the plan, in the words of the list. What is
/// deleted, recycled and changed is said also if there is none of it.
fn amounts(planned: &Planned) -> Vec<(&'static str, String)> {
    let mut all = [
        strings::DELETED,
        strings::EMPTIES_BIN,
        strings::RUNS_COMMAND,
        strings::RECYCLED,
        strings::CHANGES_SETTING,
    ]
    .map(|what| (what, 0, None, 0));
    for item in planned.built.plan.items() {
        let what = what_happens(item.disposal, &item.source);
        if let Some((_, n, bytes, unknown)) = all.iter_mut().find(|a| a.0 == what) {
            *n += 1;
            match item.estimate {
                Some(more) => *bytes = Some(bytes.unwrap_or(0) + more),
                None => *unknown += 1,
            }
        }
    }
    let rare = [strings::EMPTIES_BIN, strings::RUNS_COMMAND];
    let shown = all
        .iter()
        .filter(|(what, n, ..)| *n > 0 || !rare.contains(what));
    let mut lines: Vec<_> = shown
        .map(|&(what, n, bytes, unknown)| match n {
            0 => (what, strings::NONE.to_string()),
            n => (what, strings::so_many(n, bytes, unknown)),
        })
        .collect();
    // Why is said below, and with all entries of the plan.
    let refused = planned.built.refused.len();
    if refused > 0 {
        lines.push((strings::CANT_BE_CLEANED, refused.to_string()));
    }
    lines
}

/// What won't run as things are.
fn blocked_line(planned: &Planned, danger: Hsla) -> Option<Stateful<Div>> {
    let (n, bytes) = planned.blocked();
    (n > 0).then(|| text("blocked", strings::blocked_items(n, bytes)).text_color(danger))
}

/// How full the Volume would be, and what it gains. The figures stand below.
fn gain_bar(now: u64, after: u64, total: u64, cx: &App) -> Div {
    let theme = cx.theme();
    let part = |bytes: u64, colour: Hsla| {
        let share = bytes as f32 / total as f32;
        let part = div().h_full().flex_none().bg(colour);
        (bytes > 0).then(|| part.w(relative(share.min(1.))).min_w(px(4.)))
    };
    let contrast = current(cx).windows.contrast.is_some();
    div()
        .w_full()
        .h(px(14.))
        .flex()
        .gap(px(2.))
        .rounded(TICK_CORNER)
        .overflow_hidden()
        .bg(track(cx))
        .when(contrast, |bar| {
            let bar = bar.bg(theme.background);
            bar.border_1().border_color(theme.border)
        })
        .children(
            part(total.saturating_sub(after), theme.progress_bar)
                .map(|used| used.rounded_l(TICK_CORNER)),
        )
        .children(part(after - now.min(after), theme.success))
}

/// How many are ticked in a tab.
fn ticked_tag(n: usize, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex_none()
        .px_2()
        .rounded(TICK_CORNER)
        .bg(theme.primary)
        .text_color(theme.primary_foreground)
        .text_size(SMALL)
        .font_weight(FontWeight::SEMIBOLD)
        .child(strings::ticked(n))
}

/// The tick that shows the tab in front in a contrast theme, which has no
/// shades for that.
fn in_front(on: bool, cx: &App) -> Option<Icon> {
    let contrast = current(cx).windows.contrast.is_some();
    (on && contrast).then(|| Icon::new(IconName::Check).small().flex_none())
}

/// How the tabs of the Risk Levels look.
#[derive(Copy, Clone)]
enum Tabs {
    /// All in one line, where the window is low or narrow.
    Line,
    /// Narrow cards, beside the plan in a window that isn't wide.
    Slim,
    Wide,
}

/// The tab of a Risk Level as a card.
fn wide_tab(
    risk: RiskLevel,
    on: bool,
    (bytes, more): (Option<String>, Option<String>),
    line: Option<String>,
    ticked: Option<Div>,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let more = more.map(|more| div().text_size(SMALL).text_color(muted).child(more));
    let figure = div()
        .flex()
        .items_baseline()
        .gap_1()
        .whitespace_nowrap()
        .children(bytes.map(|bytes| {
            let figure = div().text_size(HEADLINE).child(bytes);
            figure.font_weight(FontWeight::SEMIBOLD)
        }))
        .children(more);
    let above = div()
        .h(px(28.))
        .flex()
        .items_center()
        .gap_2()
        .child(risk_tag(risk, cx))
        .child(div().flex_1())
        .child(figure);
    let line = div()
        .flex_1()
        .min_w_0()
        .truncate()
        .text_size(NOTE)
        .text_color(muted)
        .children(line);
    let below = div().min_h(px(22.)).flex().items_center().gap_2();
    card(cx)
        .flex_1()
        .min_w_0()
        .px_4()
        .py_3()
        .flex()
        .flex_col()
        .gap_1()
        .when(on, |tab| {
            tab.border_color(theme.ring).shadow(chosen_line(cx))
        })
        .child(above)
        .child(
            below
                .children(in_front(on, cx))
                .child(line)
                .children(ticked),
        )
}

/// The same with what matters most, below each other.
fn slim_tab(
    risk: RiskLevel,
    on: bool,
    bytes: Option<String>,
    more: bool,
    ticked: Option<Div>,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let bytes = bytes.map(|bytes| if more { format!("{bytes} +") } else { bytes });
    let above = div()
        .flex()
        .items_center()
        .gap_2()
        .child(risk_tag(risk, cx))
        .children(in_front(on, cx));
    let figure = div()
        .min_h(px(24.))
        .text_size(PART)
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .children(bytes);
    card(cx)
        .flex_1()
        .min_w_0()
        .p_3()
        .flex()
        .flex_col()
        .gap_1()
        .when(on, |tab| {
            tab.border_color(theme.ring).shadow(chosen_line(cx))
        })
        .child(above)
        .child(figure)
        .child(div().min_h(px(20.)).flex().children(ticked))
}

/// The same in one line, where there is little room.
fn low_tab(
    risk: RiskLevel,
    on: bool,
    bytes: Option<String>,
    more: bool,
    ticked: Option<Div>,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let bytes = bytes.map(|bytes| if more { format!("{bytes} +") } else { bytes });
    let bytes = bytes.map(|bytes| {
        let bytes = div().min_w_0().truncate().child(bytes);
        bytes.text_color(theme.muted_foreground)
    });
    div()
        .flex_1()
        .min_w_0()
        .h(px(32.))
        .px_1()
        .flex()
        .items_center()
        .justify_center()
        .gap_1p5()
        .rounded(theme.radius)
        .border_1()
        .border_color(gpui::transparent_black())
        .text_size(NOTE)
        .when(on, |tab| tab.bg(theme.background).border_color(theme.ring))
        .child(match in_front(on, cx) {
            Some(tick) => tick.into_any_element(),
            None => risk_dot(risk, cx).into_any_element(),
        })
        .child(
            div()
                .flex_none()
                .font_weight(FontWeight::SEMIBOLD)
                .child(strings::risk(risk)),
        )
        .children(bytes)
        .children(ticked)
}

/// How a setting is, or how it would be.
fn setting_box(after: bool, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .p_3()
        .rounded(BOX_CORNER)
        .border_1()
        .border_color(if after { theme.ring } else { theme.input })
        .when(after, |inside| inside.bg(soft_blue(cx)))
}

/// Free space on the Volume now, and once the plan has run. What goes to
/// the Recycle Bin or needs a restart is not free then.
fn free_space(session: &Session, scanned: &Scanned, planned: &Planned) -> (u64, u64) {
    let volume = session.volume(&scanned.volume.root);
    let volume = volume.unwrap_or(&scanned.volume);
    let after = volume.free_bytes.saturating_add(planned.summary.freed_now);
    (volume.free_bytes, after.min(volume.total_bytes))
}

/// What is chosen, at the bottom of the Volume's other pages. `open` leads
/// to Clean up. `None` if nothing is.
pub(super) fn plan_bar(
    session: &Entity<Session>,
    scanned: &Arc<Scanned>,
    open: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> Option<Div> {
    let state = session.read(cx).cleanup(&scanned.volume.root)?;
    let chosen = state.basket.len();
    if chosen == 0 {
        return None;
    }
    let planned = state.planned.as_ref();
    let look = strip_look(cx);
    let frees = planned.map(|p| {
        let frees = strings::frees_at_once(&size(p.summary.freed_now));
        text("plan-frees", frees).text_color(look.muted)
    });
    let blocked = planned.map(|p| p.blocked()).filter(|(n, _)| *n > 0);
    let blocked = blocked.map(|(n, bytes)| {
        text("plan-blocked", strings::blocked_items(n, bytes))
            .debug_selector(|| "plan-blocked".into())
            .text_color(look.danger)
    });
    let says = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_wrap()
        .gap_x_3()
        .child(text("plan-chosen", strings::in_the_plan(chosen)).font_weight(FontWeight::SEMIBOLD))
        .children(frees)
        .children(blocked);
    let (to, of) = (session.clone(), scanned.clone());
    // Not blue: the page has its own button to press next.
    let review = button("plan-review", strings::REVIEW_AND_RUN)
        .disabled(planned.is_none_or(|p| p.built.items.is_empty()))
        .on_click(move |_, _, cx| to.update(cx, |s, cx| s.review(&of, cx)));
    let open =
        button("plan-open", strings::OPEN_PLAN).on_click(move |_, window, cx| open(window, cx));
    let buttons = [open, review].map(|b| on_strip(b, cx));
    let bar = strip(cx)
        .debug_selector(|| "plan-bar".into())
        .child(says)
        .child(div().flex_none().flex().gap_2().children(buttons));
    Some(bar)
}

impl HasWidths for CleanupDelegate {
    fn widths(&mut self) -> &mut Widths {
        &mut self.widths
    }
}

impl TableDelegate for CleanupDelegate {
    fn columns_count(&self, _: &App) -> usize {
        COLUMNS.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col: usize, _: &App) -> Column {
        let (what, title, _) = COLUMNS[col];
        let column = Column::new(title, title).width(self.widths.get(col));
        match what {
            Col::Size => column.text_right(),
            _ => column,
        }
    }

    fn render_tr(
        &mut self,
        row: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        let this = self.rows.get(row);
        let view = self.view.upgrade();
        let selected = view.and_then(|v| v.read(cx).selected);
        let selected = this.is_some() && this == selected.as_ref();
        let line = cx.theme().border;
        let at = row;
        let row = columns::row(row, selected, self.focus.as_ref(), window, cx);
        row.border_b_1()
            .border_color(line)
            .debug_selector(move || format!("row-{at}"))
    }

    fn render_td(
        &mut self,
        row: usize,
        col: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        if COLUMNS[col].0 == Col::Name {
            return div()
                .size_full()
                .children(self.name_cell(row, cx))
                .into_any_element();
        }
        let Some(&at) = self.rows.get(row) else {
            return div().into_any_element();
        };
        let says = self.cell(at, COLUMNS[col].0, cx);
        if let (Col::What, Row::Part(..)) = (COLUMNS[col].0, at) {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .justify_center()
                .gap_1()
                .children(self.part_bar(at, cx))
                .children(says.map(|says| {
                    let says = div().truncate().text_size(SMALL).child(says);
                    says.text_color(cx.theme().muted_foreground)
                }))
                .into_any_element();
        }
        let is_size = COLUMNS[col].0 == Col::Size;
        let unknown = is_size && says.as_deref() == Some(strings::UNKNOWN);
        div()
            .size_full()
            .flex()
            .items_center()
            .when(is_size, |cell| cell.justify_end())
            .when(is_size && !unknown, |cell| {
                cell.font_weight(FontWeight::SEMIBOLD)
            })
            .when(unknown || !is_size, |cell| {
                cell.text_color(cx.theme().muted_foreground)
            })
            .children(says.map(|says| div().min_w_0().truncate().child(says)))
            .into_any_element()
    }

    fn cell_label(&self, row: usize, col: usize, cx: &App) -> Option<SharedString> {
        let label = self.label(*self.rows.get(row)?, COLUMNS[col].0, cx)?;
        Some(label.into())
    }

    fn loading(&self, _: &App) -> bool {
        matches!(self.looking, Looking::NotYet | Looking::Running)
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        // Why nothing could be looked for stands above.
        let says = self.found().map(|_| {
            let nothing = self.levels.iter().all(|l| l.entries.is_empty());
            match self.tab {
                _ if nothing => strings::NOTHING_TO_CLEAN,
                RiskLevel::Safe => strings::NOTHING_SAFE,
                RiskLevel::Review | RiskLevel::Expert => strings::NOTHING_TO_REVIEW,
            }
        });
        let says = says.map(|says| {
            text("nothing-found", says)
                .debug_selector(|| "nothing-found".into())
                .text_color(cx.theme().muted_foreground)
        });
        let middle = div().size_full().flex().items_center().justify_center();
        middle.p_4().children(says)
    }
}

pub struct CleanupView {
    session: Entity<Session>,
    scanned: Arc<Scanned>,
    table: Entity<TableState<CleanupDelegate>>,
    selected: Option<Row>,
    /// What was selected when the page was last drawn.
    drawn: Option<Row>,
    /// A setting to select once the list is there.
    wanted: Option<TunableId>,
    /// Of the tabs, in the order of `RISKS`.
    tabs: [FocusHandle; 3],
    /// Whether the plan shows its entries in place of its figures.
    all: bool,
    /// How far those are scrolled.
    entries: UniformListScrollHandle,
    /// Has the keyboard while there is no table.
    page: FocusHandle,
}

impl CleanupView {
    pub fn new(
        session: Entity<Session>,
        scanned: Arc<Scanned>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let delegate = CleanupDelegate {
            view: cx.weak_entity(),
            session: session.clone(),
            scanned: Some(scanned.clone()),
            looking: Looking::NotYet,
            picked: Vec::new(),
            copies: (0, 0),
            settings: Checked::NotYet,
            open: Vec::new(),
            closed: Vec::new(),
            levels: Default::default(),
            tab: RiskLevel::Safe,
            rows: Vec::new(),
            widths: Widths::new(COLUMNS.map(|c| c.2)),
            row_height: ROW,
            focus: None,
        };
        let table = cx.new(|cx| {
            TableState::new(delegate, window, cx)
                .loop_selection(false)
                .col_movable(false)
                .col_selectable(false)
        });
        table.update(cx, |t, cx| {
            t.delegate_mut().focus = Some(t.focus_handle(cx));
        });
        cx.subscribe(&table, Self::on_table_event).detach();
        cx.observe(&session, |this, _, cx| this.follow(cx)).detach();
        cx.on_release(|this, cx| this.table.update(cx, |t, _| t.delegate_mut().let_go()))
            .detach();
        CleanupView {
            session,
            scanned,
            table,
            selected: None,
            drawn: None,
            wanted: None,
            tabs: RISKS.map(|_| cx.focus_handle().tab_stop(true)),
            all: false,
            entries: UniformListScrollHandle::new(),
            page: cx.focus_handle(),
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        // What is not drawn gets no keys, not even Tab.
        if self.is_out_of_date(cx) {
            self.page.focus(window, cx);
        } else {
            self.table.focus_handle(cx).focus(window, cx);
        }
    }

    fn is_out_of_date(&self, cx: &App) -> bool {
        self.state(cx).is_some_and(|c| c.out_of_date)
    }

    fn state<'a>(&self, cx: &'a App) -> Option<&'a Cleanup> {
        self.session.read(cx).cleanup(&self.scanned.volume.root)
    }

    /// Lists the rows again if there are others now.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let seen = self.sees_selected(cx);
        self.list_again(cx);
        // There may be more to say about it now, which takes room.
        if seen {
            self.table.update(cx, |t, _| {
                let rows = &t.delegate().rows;
                if let Some(at) = rows.iter().position(|r| Some(*r) == self.selected) {
                    let list = &t.vertical_scroll_handle;
                    list.scroll_to_item(at, ScrollStrategy::Nearest);
                }
            });
        }
    }

    fn list_again(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(state) = self.state(cx) else { return };
        let delegate = self.table.read(cx).delegate();
        let same = match (&state.looking, &delegate.looking) {
            (Looking::NotYet, Looking::NotYet) | (Looking::Running, Looking::Running) => true,
            (Looking::Done(a), Looking::Done(b)) => Arc::ptr_eq(a, b),
            (Looking::Failed(a), Looking::Failed(b)) => a == b,
            _ => false,
        };
        let same_settings = match (&state.settings, &delegate.settings) {
            (Checked::Done(a), Checked::Done(b)) => Arc::ptr_eq(a, b),
            (a, b) => std::mem::discriminant(a) == std::mem::discriminant(b),
        };
        let tree = &self.scanned.result.tree;
        let copies = state.basket.copies();
        let copies = (
            copies.len(),
            copies.map(|n| tree.sizes(n).allocated).sum::<u64>(),
        );
        let same_ticks = state.basket.picked() == delegate.picked && copies == delegate.copies;
        if same && same_settings && same_ticks {
            return;
        }
        let (looking, picked) = (state.looking.clone(), state.basket.picked().to_vec());
        let settings = state.settings.clone();
        self.table.update(cx, |t, _| {
            let d = t.delegate_mut();
            (d.looking, d.picked, d.settings) = (looking, picked, settings);
            d.copies = copies;
            if !same {
                // They are places in a list that is another one now.
                d.open.retain(|r| !matches!(r, Row::Finding(_)));
            }
        });
        let of_finding =
            |r: Row| matches!(r, Row::Finding(_) | Row::Target(..) | Row::Protected(_));
        if !same && self.selected.is_some_and(of_finding) {
            self.selected = None;
        }
        self.rows_changed(cx);
        self.select_wanted(cx);
    }

    /// Selects a setting, as soon as it is listed. Nothing gets ticked.
    pub fn show_setting(&mut self, id: TunableId, cx: &mut Context<Self>) {
        self.wanted = Some(id);
        self.select_wanted(cx);
    }

    #[cfg(test)]
    pub fn selected_setting(&self, cx: &App) -> Option<TunableId> {
        let d = self.table.read(cx).delegate();
        let row = self.selected.filter(|row| d.rows.contains(row))?;
        match row {
            Row::Setting(i) => Some(d.setting(i)?.id.clone()),
            _ => None,
        }
    }

    /// The place of a row, and what a screen reader says there.
    #[cfg(test)]
    pub fn row_with(&self, name: &str, cx: &App) -> Option<(usize, String)> {
        let d = self.table.read(cx).delegate();
        let rows = self.all_rows(cx);
        let at = rows
            .iter()
            .position(|(_, r)| r.is_some_and(|r| d.name(r).as_deref() == Some(name)))?;
        let row = rows[at].1?;
        let cells = COLUMNS.iter().filter_map(|c| d.label(row, c.0, cx));
        Some((at, cells.collect::<Vec<_>>().join(", ")))
    }

    /// The rows of all tabs below each other, each tab first.
    #[cfg(test)]
    fn all_rows(&self, cx: &App) -> Vec<(RiskLevel, Option<Row>)> {
        let d = self.table.read(cx).delegate();
        let there = RISKS
            .into_iter()
            .filter(|r| !d.level(*r).entries.is_empty());
        let rows = there.flat_map(|risk| {
            let listed = d.listed(risk).into_iter().map(Some);
            std::iter::once(None)
                .chain(listed)
                .map(move |row| (risk, row))
        });
        rows.collect()
    }

    #[cfg(test)]
    pub fn select_row(&mut self, at: usize, cx: &mut Context<Self>) {
        let (risk, row) = self.all_rows(cx)[at];
        self.show(risk, cx);
        self.select(row.expect("a tab"), cx);
    }

    #[cfg(test)]
    pub fn close_everything(&mut self, cx: &mut Context<Self>) {
        self.table.update(cx, |t, _| {
            let d = t.delegate_mut();
            for (risk, at) in RISKS.into_iter().zip(0..) {
                let parts: Vec<_> = d.levels[at].parts.iter().map(|p| p.0).collect();
                for part in parts {
                    d.set_open(Row::Part(risk, part), false);
                }
            }
        });
        self.rows_changed(cx);
    }

    fn select_wanted(&mut self, cx: &mut Context<Self>) {
        let Some(id) = &self.wanted else { return };
        let d = self.table.read(cx).delegate();
        let Checked::Done(settings) = &d.settings else {
            return;
        };
        // The settings are listed together with what was found.
        if d.found().is_none() {
            return;
        }
        let at = settings.states.iter().position(|s| s.id == *id);
        self.wanted = None;
        let Some(row) = at.map(Row::Setting) else {
            return;
        };
        let above: Vec<Row> = std::iter::successors(d.parent(row), |&row| d.parent(row)).collect();
        self.table.update(cx, |t, _| {
            let d = t.delegate_mut();
            d.tab = RiskLevel::Expert;
            for heading in above {
                d.set_open(heading, true);
            }
        });
        // First, or the row that was selected before is reported as well.
        self.selected = Some(row);
        self.rows_changed(cx);
        self.select(row, cx);
    }

    fn rows_changed(&mut self, cx: &mut Context<Self>) {
        let selected = self.selected;
        self.selected = self.table.update(cx, |t, cx| {
            t.delegate_mut().list_rows();
            t.refresh(cx);
            let rows = &t.delegate().rows;
            let at = rows.iter().position(|r| Some(*r) == selected);
            let first = || rows.iter().position(|r| !matches!(r, Row::Part(..)));
            let at = at.or_else(first);
            let row = at.map(|i| rows[i]);
            match at {
                Some(i) => t.set_selected_row(i, cx),
                None => t.clear_selection(cx),
            }
            row
        });
        cx.notify();
    }

    fn on_table_event(
        &mut self,
        table: Entity<TableState<CleanupDelegate>>,
        event: &TableEvent,
        cx: &mut Context<Self>,
    ) {
        let get = |row: usize, cx: &App| table.read(cx).delegate().rows.get(row).copied();
        match event {
            TableEvent::SelectRow(row) => {
                self.selected = get(*row, cx).or(self.selected);
                cx.notify();
            }
            TableEvent::DoubleClickedRow(row) => {
                if let Some(row) = get(*row, cx) {
                    self.toggle(row, cx);
                }
            }
            TableEvent::ClearSelection => {
                let t = table.read(cx);
                let rows = &t.delegate().rows;
                let at = rows.iter().position(|r| Some(*r) == self.selected);
                if columns::was_let_go(t, at) {
                    self.selected = None;
                    cx.notify();
                }
            }
            TableEvent::ColumnWidthsChanged(widths) => {
                let widths = widths.clone();
                table.update(cx, |t, _| t.delegate_mut().widths.dragged(&widths));
            }
            _ => {}
        }
    }

    /// Brings the tab of a Risk Level to the front. What is ticked in the
    /// others stays, and is counted on them.
    fn show(&mut self, risk: RiskLevel, cx: &mut Context<Self>) {
        if self.table.read(cx).delegate().tab == risk {
            return;
        }
        self.table.update(cx, |t, _| t.delegate_mut().tab = risk);
        self.selected = None;
        self.rows_changed(cx);
        if let Some(row) = self.selected {
            self.select(row, cx);
        }
        self.table.update(cx, |t, cx| t.scroll_to_row(0, cx));
    }

    /// The arrows go from tab to tab.
    fn tab_key(&mut self, key: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.tabs.iter().position(|h| h.is_focused(window)) else {
            return;
        };
        let to = match key.keystroke.key.as_str() {
            "right" | "down" => at + 1,
            "left" | "up" => at.wrapping_sub(1),
            _ => return,
        };
        if let Some(&risk) = RISKS.get(to) {
            self.show(risk, cx);
            self.tabs[to].focus(window, cx);
        }
        cx.stop_propagation();
    }

    /// Shows or hides what belongs to a Finding or a setting.
    fn toggle(&mut self, row: Row, cx: &mut Context<Self>) {
        self.table.update(cx, |t, _| {
            let d = t.delegate_mut();
            let open = !d.is_open(row) && d.can_open(row);
            d.set_open(row, open);
        });
        let d = self.table.read(cx).delegate();
        if self.selected.is_some_and(|selected| d.is_in(selected, row)) {
            self.selected = Some(row);
        }
        self.rows_changed(cx);
        self.table.update(cx, |t, _| {
            let d = t.delegate();
            let Some(at) = d.rows.iter().position(|r| *r == row) else {
                return;
            };
            // Otherwise nothing seems to happen in the last row. The row
            // itself stays in sight, however much belongs to it.
            let below = d.rows[at + 1..].iter();
            let below = below.take_while(|r| d.is_in(**r, row));
            let last = at + below.take(MOST_SHOWN).count();
            if last > at {
                let list = &t.vertical_scroll_handle;
                list.scroll_to_item(last, ScrollStrategy::Nearest);
            }
        });
    }

    fn select(&mut self, row: Row, cx: &mut Context<Self>) {
        self.selected = Some(row);
        self.table.update(cx, |t, cx| {
            if let Some(i) = t.delegate().rows.iter().position(|r| *r == row) {
                t.set_selected_row(i, cx);
                t.scroll_to_row(i, cx);
            }
        });
        cx.notify();
    }

    /// Whether the selected row was drawn as such, and all of it is in sight.
    fn sees_selected(&self, cx: &App) -> bool {
        let t = self.table.read(cx);
        let rows = &t.delegate().rows;
        let at = rows.iter().position(|r| Some(*r) == self.selected);
        !t.delegate().loading(cx)
            && self.drawn == self.selected
            && at.is_some_and(|at| columns::is_in_sight(t, at, t.delegate().row_height))
    }

    /// What the space bar does. Nobody ticks what they don't see: a row that
    /// is out of sight only comes into it.
    fn tick_selected(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.selected else { return };
        if self.sees_selected(cx) {
            self.tick(row, cx);
        } else {
            self.select(row, cx);
        }
    }

    /// Ticks a row, or unticks it if all of it is ticked.
    fn tick(&mut self, row: Row, cx: &mut Context<Self>) {
        let delegate = self.table.read(cx).delegate();
        let Some(ticked) = delegate.ticked(row, cx) else {
            return;
        };
        let on = ticked != Ticked::All;
        let scanned = self.scanned.clone();
        match row {
            Row::Part(..) => self.tick_group(row, on, cx),
            Row::Protected(_) | Row::NoSettings => {}
            Row::Setting(i) | Row::Choice(i, _) => {
                let Some(s) = delegate.setting(i) else { return };
                let choice = match row {
                    Row::Choice(_, c) => Some(c),
                    _ => s.recommended,
                };
                if on && choice.is_none() {
                    // None stands out, so the user has to look at them.
                    if !self.is_open(row, cx) {
                        self.toggle(row, cx);
                    }
                    return;
                }
                let (id, choice) = (s.id.clone(), choice.filter(|_| on));
                self.session.update(cx, |s, cx| {
                    s.choose(&scanned, |b| b.set_tunable(&id, choice), cx);
                });
            }
            Row::Picked(node) => {
                self.session
                    .update(cx, |s, cx| s.set_picked(&scanned, node, on, cx));
            }
            // Which ones they are is chosen in Duplicates.
            Row::Copies => self.session.update(cx, |s, cx| {
                s.choose(&scanned, |b| b.remove(&ChoiceId::Duplicates), cx);
            }),
            Row::Finding(i) => {
                let Some(source) = delegate.finding(i).map(|f| f.source.clone()) else {
                    return;
                };
                self.session.update(cx, |s, cx| {
                    s.choose(&scanned, |b| b.set_finding(&source, on), cx);
                });
            }
            Row::Target(i, t) => {
                let Some(f) = delegate.finding(i) else { return };
                let (source, of) = (f.source.clone(), f.targets.len());
                self.session.update(cx, |s, cx| {
                    s.set_target(&scanned, (&source, of), t, on, cx);
                });
            }
        }
    }

    /// Ticks what may be ticked together under a heading, or unticks all
    /// below it.
    fn tick_group(&mut self, heading: Row, on: bool, cx: &mut Context<Self>) {
        let d = self.table.read(cx).delegate();
        let Looking::Done(found) = d.looking.clone() else {
            return;
        };
        let below: Vec<usize> = d
            .under(heading)
            .iter()
            .filter_map(|row| match row {
                Row::Finding(i) => Some(*i),
                _ => None,
            })
            .collect();
        let below = below.into_iter().filter_map(|i| found.findings.get(i));
        self.session.update(cx, |s, cx| {
            let change = |b: &mut Basket| {
                if on {
                    b.select_all_safe(below);
                } else {
                    below.for_each(|f| b.set_finding(&f.source, false));
                }
            };
            s.choose(&self.scanned, change, cx);
        });
    }

    fn select_all_safe(&mut self, cx: &mut Context<Self>) {
        let looking = self.state(cx).map(|c| c.looking.clone());
        if let Some(Looking::Done(found)) = looking {
            self.session.update(cx, |s, cx| {
                s.choose(&self.scanned, |b| b.select_all_safe(&found.findings), cx);
            });
        }
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        self.session
            .update(cx, |s, cx| s.open_cleanup(&self.scanned, cx));
    }

    fn is_open(&self, row: Row, cx: &App) -> bool {
        self.table.read(cx).delegate().is_open(row)
    }

    fn on_expand(&mut self, _: &Expand, _: &mut Window, cx: &mut Context<Self>) {
        let Some(row @ (Row::Part(..) | Row::Finding(_) | Row::Setting(_))) = self.selected else {
            return;
        };
        if !self.is_open(row, cx) {
            self.toggle(row, cx);
            return;
        }
        let rows = &self.table.read(cx).delegate().rows;
        let at = rows.iter().position(|r| *r == row);
        if let Some(&next) = at.and_then(|at| rows.get(at + 1)) {
            self.select(next, cx);
        }
    }

    fn on_collapse(&mut self, _: &Collapse, _: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.selected else { return };
        if self.is_open(row, cx) {
            self.toggle(row, cx);
        } else if let Some(parent) = self.table.read(cx).delegate().parent(row) {
            self.select(parent, cx);
        }
    }

    /// The three Risk Levels: how much each holds, and how much of it is
    /// ticked. The list below shows one of them.
    fn risk_tabs(&self, look: Tabs, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let d = self.table.read(cx).delegate();
        let (now, found) = (d.tab, d.found().is_some());
        let of_level = |risk| {
            let entries = &d.level(risk).entries;
            let ticked = d.ticked_in(risk, cx);
            (risk, count_entries(entries), ticked, d.sum(entries))
        };
        let levels = RISKS.map(of_level);
        let tabs: Vec<_> = levels
            .into_iter()
            .enumerate()
            .map(|(i, (risk, entries, ticked, (known, unknown)))| {
                let on = risk == now;
                let says = d.level_says(risk, cx);
                let ticked = (ticked > 0)
                    .then(|| ticked_tag(ticked, cx).debug_selector(move || format!("ticked-{i}")));
                let bytes = sum_says(known, unknown).filter(|_| found);
                let more = also_unknown(known, unknown);
                let missing = d.without_settings(risk);
                let plus = more.is_some() || missing.is_some();
                let inside = match look {
                    Tabs::Line => low_tab(risk, on, bytes, plus, ticked, cx),
                    Tabs::Slim => slim_tab(risk, on, bytes, plus, ticked, cx),
                    Tabs::Wide => {
                        let says = || match missing {
                            Some(why) => why.into(),
                            None => strings::in_level(risk, entries),
                        };
                        let line = found.then(says);
                        wide_tab(risk, on, (bytes, more), line, ticked, cx)
                    }
                };
                let focus = focus_ring(cx);
                inside
                    .id(("level", i))
                    .debug_selector(move || format!("level-{i}"))
                    .role(Role::Tab)
                    .aria_label(says)
                    .aria_selected(on)
                    .aria_position_in_set(i + 1)
                    .aria_size_of_set(RISKS.len())
                    .track_focus(&self.tabs[i])
                    .focus_visible(move |s| s.shadow(focus))
                    .on_click(cx.listener(move |this, _, _, cx| this.show(risk, cx)))
            })
            .collect();
        let contrast = current(cx).windows.contrast.is_some();
        div()
            .id("levels")
            .role(Role::TabList)
            .aria_label(strings::RISK_LEVELS)
            .on_key_down(cx.listener(Self::tab_key))
            .flex_none()
            .flex()
            .map(|tabs| match look {
                Tabs::Line => tabs
                    .gap_1()
                    .p_1()
                    .rounded(BOX_CORNER)
                    .when(!contrast, |tabs| tabs.bg(track(cx)))
                    .when(contrast, |tabs| {
                        tabs.border_1().border_color(cx.theme().border)
                    }),
                Tabs::Slim | Tabs::Wide => tabs.gap(BETWEEN),
            })
            .children(tabs)
    }

    /// Ticks all Safe Categories, once it is known which there are. It stands
    /// at the same place whatever is ticked, so that no other button comes
    /// under the mouse.
    fn safe_button(&self, cx: &mut Context<Self>) -> Option<Button> {
        let state = self.state(cx)?;
        let Looking::Done(found) = &state.looking else {
            return None;
        };
        let safe = found.findings.iter().filter(|f| f.goes_with_all_safe());
        let bytes = safe.clone().filter_map(|f| f.estimate);
        let bytes = bytes.map(|sizes| sizes.allocated).sum();
        let button = Button::new("select-safe")
            .debug_selector(|| "select-safe".into())
            .label(strings::select_all_safe(bytes))
            .disabled(safe.count() == 0)
            // Next comes the review, once anything is ticked.
            .when(state.basket.is_empty(), |b| b.primary());
        Some(button.on_click(cx.listener(|this, _, _, cx| this.select_all_safe(cx))))
    }

    /// Above the list: what this Risk Level means, and what went wrong.
    fn above(&self, short: bool, cx: &mut Context<Self>) -> Div {
        let risk = self.table.read(cx).delegate().tab;
        let theme = cx.theme();
        let (muted, danger, line) = (theme.muted_foreground, theme.danger, theme.border);
        let retry = cx.listener(|this, _, _, cx| this.open(cx));
        let about = text("about-level", strings::about_risk(risk));
        let about = about.debug_selector(|| "about-level".into());
        let about = about.flex_1().min_w_0();
        let head = div()
            .flex()
            .items_center()
            .gap_3()
            .px_4()
            .py_2()
            .min_h(if short { px(33.) } else { px(49.) })
            .when(short, |head| head.py_1())
            .border_b_1()
            .border_color(line)
            .rounded_t(CARD_CORNER);
        let head = match risk {
            RiskLevel::Safe => {
                head // One line: the rows need the room.
                    .child(
                        about
                            .text_color(muted)
                            .when(short, |about| about.truncate()),
                    )
                    .children(self.safe_button(cx).map(|b| {
                        let b = if short { b.small() } else { b };
                        b.flex_none()
                    }))
            }
            RiskLevel::Review => head.child(about.text_color(muted)),
            RiskLevel::Expert => {
                let icon = Icon::new(IconName::TriangleAlert).small().flex_none();
                head.border_color(edge(danger, cx))
                    .bg(tint(danger, 0.1, cx))
                    .child(icon.text_color(danger))
                    .child(about.font_weight(FontWeight::SEMIBOLD))
            }
        };
        let above = div().flex_none().flex().flex_col().child(head);
        let below = div().flex().flex_col().gap_1().px_4().py_2();
        match self.state(cx).map(|c| &c.looking) {
            Some(Looking::Done(found)) => {
                let problems = &found.setup.config.problems;
                let more = problems.len().saturating_sub(PROBLEMS);
                let shown = problems.iter().take(PROBLEMS).map(strings::config_problem);
                let shown = shown.chain((more > 0).then(|| strings::more_problems(more)));
                let shown = shown.enumerate().map(|(i, p)| {
                    let line = text(("problem", i), p).text_color(danger);
                    line.debug_selector(move || format!("problem-{i}"))
                });
                above.when(!problems.is_empty(), |above| {
                    above.child(below.children(shown))
                })
            }
            Some(Looking::Failed(why)) => above.child(
                below
                    .child(text("find-failed", why.clone()).text_color(danger))
                    .child(
                        div()
                            .flex()
                            .child(button("find-again", strings::TRY_AGAIN).on_click(retry)),
                    ),
            ),
            Some(Looking::NotYet | Looking::Running) | None => {
                above.child(below.child(text("finding", strings::FINDING)))
            }
        }
    }

    /// About the selected row: what it is, and what stands in its way. Where
    /// there is little room, nothing if the row says all of it.
    fn details(&self, low: bool, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let mut lines = div().flex().flex_col().gap_2().px_4();
        let delegate = self.table.read(cx).delegate();
        if self.selected == Some(Row::NoSettings) && matches!(delegate.settings, Checked::Failed) {
            let again = cx.listener(|this, _, _, cx| {
                this.session
                    .update(cx, |s, cx| s.read_settings(&this.scanned, cx));
            });
            let again = button("settings-again", strings::TRY_AGAIN).on_click(again);
            return Some(lines.child(div().flex().child(again)));
        }
        let choice = |row| Some((row, delegate.choice(row)?));
        let Some((row, id)) = self.selected.and_then(choice) else {
            return (!low).then_some(lines);
        };
        let (name_fits, below_fits) = delegate.fits(row, window, cx);
        // In full: the list cuts off what is long.
        let named = !low || !name_fits || matches!(row, Row::Target(..));
        let name = delegate.name(row).filter(|_| named);
        let below = delegate.below(row, cx).map(|below| below.0);
        let mut more = named || matches!(row, Row::Setting(_) | Row::Choice(..));
        let name = name.map(|name| text("selected", name).font_weight(FontWeight::SEMIBOLD));
        lines = match row {
            // There what is lost comes before all else.
            Row::Setting(i) | Row::Choice(i, _) if low => {
                self.setting_details(lines, i, low, cx).children(name)
            }
            Row::Setting(i) | Row::Choice(i, _) => {
                self.setting_details(lines.children(name), i, low, cx)
            }
            _ => lines.children(name),
        };
        let about = match &id {
            ChoiceId::Finding(source) => match category(source) {
                Some(c) => c.description.as_str(),
                None => strings::ABOUT_CUSTOM_RULE,
            },
            ChoiceId::Picked(_) => strings::ABOUT_PICKED,
            ChoiceId::Duplicates => strings::ABOUT_COPIES,
            ChoiceId::Tunable(_) => "",
        };
        let muted = cx.theme().muted_foreground;
        more |= !about.is_empty() && (!below_fits || below.as_deref() != Some(about));
        let about = (!about.is_empty()).then(|| {
            let about = text("about", about).text_color(muted);
            about.debug_selector(|| "about".into())
        });
        // Where there is little room, what stands in the way comes first.
        let (first, last) = if low { (None, about) } else { (about, None) };
        lines = lines.children(first);
        let Some(planned) = self.state(cx).and_then(|c| c.planned.clone()) else {
            return more.then_some(lines.children(last));
        };
        if let Some(why) = planned.refused(&id) {
            let why = text("refused", strings::refused(why));
            return Some(lines.child(why).children(last));
        }
        let Some((i, item)) = planned.item(&id) else {
            return more.then_some(lines.children(last));
        };
        for (n, warning) in planned.warnings(i).enumerate() {
            let line = text(("warning", n), strings::warning(warning));
            let line = div().flex().items_center().gap_2().child(line);
            let line = line.debug_selector(|| "warning".into());
            lines = lines.child(self.answers(&id, warning, line, low, cx));
            more = true;
        }
        let switch = self.switch(id, item, cx);
        more |= switch.is_some();
        more.then(|| lines.children(switch).children(last))
    }

    /// What a setting is, what is lost, and the way back.
    fn setting_details(&self, mut lines: Div, i: usize, low: bool, cx: &mut Context<Self>) -> Div {
        let delegate = self.table.read(cx).delegate();
        let Checked::Done(settings) = &delegate.settings else {
            return lines;
        };
        let settings = settings.clone();
        let Some(s) = settings.states.get(i) else {
            return lines;
        };
        let muted = cx.theme().muted_foreground;
        let about = text("about-setting", s.description.clone()).text_color(muted);
        // Where there is little room, what changes comes first.
        let (first, last) = if low {
            (None, Some(about))
        } else {
            (Some(about), None)
        };
        let chosen = self.state(cx).and_then(|c| c.basket.tunable_choice(&s.id));
        let shown = match self.selected {
            Some(Row::Choice(_, c)) => Some(c),
            _ => chosen.or(s.recommended),
        };
        // Before all else: it must not be missed where there is little room.
        let lost = shown.and_then(|c| strings::what_is_lost(s.choices.get(c)?));
        let lost = lost.map(|lost| text("lost", lost).debug_selector(|| "lost".into()));
        lines = lines.children(lost).children(first);
        if let Some(why) = &s.blocked {
            lines = lines.child(text("blocked", strings::blocked(why)));
        }
        // In full: the columns cut them off.
        let now = s.current.as_ref().map(|now| {
            let what = text("now-is", strings::NOW);
            let value = text("now", strings::value(now)).font_weight(FontWeight::SEMIBOLD);
            setting_box(false, cx)
                .debug_selector(|| "setting-now".into())
                .child(what.text_size(SMALL).text_color(muted))
                .child(value)
        });
        let after = shown.and_then(|c| Some((c, s.choices.get(c)?)));
        let after = after.map(|(c, choice)| {
            let what = match s.recommended == Some(c) {
                true => strings::AFTERWARDS_RECOMMENDED,
                false => strings::AFTERWARDS,
            };
            let what = text("becomes-what", what);
            let value = text("becomes", strings::value(&choice.value));
            setting_box(true, cx)
                .debug_selector(|| "setting-afterwards".into())
                .child(what.text_size(SMALL).text_color(muted))
                .child(value.font_weight(FontWeight::SEMIBOLD))
                .child(text("frees", strings::frees(choice)).text_color(muted))
                .child(text("reversible", strings::reversible(s.reversible)))
        });
        if now.is_some() || after.is_some() {
            let boxes = div().flex().gap_3().text_size(NOTE);
            lines = lines.child(boxes.children(now).children(after));
        }
        lines = lines.children(last);
        if s.blocked == Some(Blocked::NeedsElevation) {
            lines = lines.child(div().flex().child(self.restart_button(cx)));
        }
        if let Err(why) = &settings.reverts {
            return lines.child(text("no-reverts", strings::no_reverts(why)));
        }
        let Some((to, changed)) = settings.original(s) else {
            return lines;
        };
        let line = div()
            .flex()
            .items_center()
            .gap_2()
            .child(text("was", strings::was_before(&to, changed)));
        if s.elevated && !self.session.read(cx).elevated() {
            let why = text("revert-admin", strings::REVERT_NEEDS_ADMIN);
            return lines.child(line.child(why).child(self.restart_button(cx)));
        }
        let id = s.id.clone();
        let revert = cx.listener(move |this, _, _, cx| {
            this.session
                .update(cx, |s, cx| s.ask_revert(&this.scanned, &id, cx));
        });
        lines.child(line.child(button("revert", strings::REVERT_ASK).on_click(revert)))
    }

    fn restart_button(&self, cx: &mut Context<Self>) -> Button {
        let restart = cx.listener(|this, _, _, cx| {
            let root = this.scanned.volume.root.clone();
            this.session
                .update(cx, |s, cx| s.restart_as_admin(Some(&root), cx));
        });
        button("restart-item", strings::RESTART_AS_ADMIN).on_click(restart)
    }

    /// Adds the buttons that help with a warning.
    fn answers(
        &self,
        id: &ChoiceId,
        warning: &PlanWarning,
        line: gpui::Div,
        low: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let sized = |b: Button| if low { b.small() } else { b };
        match warning {
            PlanWarning::AppRunning { .. } => {
                let check = cx.listener(|this, _, _, cx| {
                    this.session
                        .update(cx, |s, cx| s.refresh_context(&this.scanned, cx));
                });
                let id = id.clone();
                let anyway = cx.listener(move |this, _, _, cx| {
                    this.session
                        .update(cx, |s, cx| s.clean_anyway(&this.scanned, &id, cx));
                });
                line.child(sized(button("check-again", strings::CHECK_AGAIN)).on_click(check))
                    .child(sized(button("clean-anyway", strings::CLEAN_ANYWAY)).on_click(anyway))
            }
            PlanWarning::NeedsElevation { .. } => line.child(sized(self.restart_button(cx))),
            PlanWarning::RecycleOverflow { .. }
            | PlanWarning::RecycleDisabled { .. }
            | PlanWarning::NeedsConfirmation { .. }
            | PlanWarning::NotCancellable { .. }
            | PlanWarning::NeedsRestart { .. } => line,
        }
    }

    /// Recycling in place of deleting, or the other way round.
    fn switch(
        &self,
        id: ChoiceId,
        item: &PlanItem,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let always = category(&item.source).is_some_and(|c| c.always_delete);
        let (to, label) = match item.disposal {
            // They only ever go to the bin (R137).
            Disposal::Recycle if item.source == Source::Duplicates => return None,
            Disposal::Recycle => (Disposal::Delete, strings::DELETE_INSTEAD),
            Disposal::Delete if item.risk != RiskLevel::Safe && !always => {
                (Disposal::Recycle, strings::RECYCLE_INSTEAD)
            }
            Disposal::Delete | Disposal::Command => return None,
        };
        let switch = cx.listener(move |this, _, _, cx| {
            this.session
                .update(cx, |s, cx| s.set_disposal(&this.scanned, &id, to, cx));
        });
        Some(div().flex().child(button("switch", label).on_click(switch)))
    }

    /// What a choice is called.
    fn name_of(&self, planned: &Planned, id: &ChoiceId) -> String {
        match id {
            ChoiceId::Picked(node) => name(&self.scanned.result.tree, *node),
            ChoiceId::Finding(source) => source_name(source),
            ChoiceId::Duplicates => strings::EXTRA_COPIES.into(),
            ChoiceId::Tunable(id) => planned.setting_name(id),
        }
    }

    /// What can't be cleaned, and why.
    fn refused_lines(&self, planned: &Planned) -> Vec<SharedString> {
        let refused = planned.built.refused.iter();
        let says = refused
            .map(|(id, why)| strings::left_out_of_plan(&self.name_of(planned, id), why).into());
        says.collect()
    }

    /// The first of them on the strip, and the rest in its tooltip.
    fn refused_on_strip(&self, planned: &Planned) -> Option<Stateful<Div>> {
        let mut lines = self.refused_lines(planned);
        let more = lines.len().saturating_sub(1);
        let mut says = lines.first()?.to_string();
        if more > 0 {
            says = format!("{says} {}", strings::more_problems(more));
        }
        let hidden = lines.len().saturating_sub(MOST_IN_TIP);
        lines.truncate(MOST_IN_TIP);
        lines.extend((hidden > 0).then(|| strings::more_problems(hidden).into()));
        Some(
            text("plan-refused", says)
                .debug_selector(|| "plan-refused".into())
                .max_w_full()
                .truncate()
                .tooltip(tip_of_lines(lines)),
        )
    }

    /// The first of them in the card, and the way to the rest. Without it
    /// nobody could tell why there is nothing to review.
    fn refused_in_card(&self, planned: &Planned, cx: &mut Context<Self>) -> Option<Div> {
        let (id, why) = planned.built.refused.first()?;
        let name = strings::say(strings::CANT_BE_CLEANED, &self.name_of(planned, id));
        let lines = self.refused_lines(planned);
        let more = lines.len() - 1;
        let first = div()
            .id("plan-refused")
            .debug_selector(|| "plan-refused".into())
            .role(Role::Label)
            .aria_value(lines[0].clone())
            // A long name is cut off, the reason is not.
            .child(div().truncate().child(name))
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(strings::refused(why)),
            )
            .tooltip(tip_of_lines(vec![lines[0].clone()]));
        let at = planned.built.items.len();
        let more = (more > 0).then(|| {
            let more = Button::new("plan-refused-more")
                .debug_selector(|| "plan-refused-more".into())
                .ghost()
                .xsmall()
                .label(strings::more_problems(more))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.all = true;
                    this.entries.scroll_to_item(at, ScrollStrategy::Top);
                    cx.notify();
                }));
            div().flex().child(more)
        });
        Some(div().text_size(NOTE).child(first).children(more))
    }

    /// The Cleanup Plan as a strip at the bottom. Its button is always in
    /// sight.
    fn plan_strip(&self, short: bool, cx: &mut Context<Self>) -> Div {
        let look = strip_look(cx);
        let bar = strip(cx).debug_selector(|| "plan".into());
        let Some(state) = self.state(cx).filter(|c| !c.basket.is_empty()) else {
            let empty = text("plan-empty", strings::PLAN_EMPTY);
            let hint = text("plan-hint", strings::TICK_WHAT_CAN_GO);
            let says = div()
                .flex_1()
                .min_w_0()
                .child(empty.font_weight(FontWeight::SEMIBOLD))
                .child(hint.truncate().text_size(SMALL).text_color(look.muted));
            return bar.child(says);
        };
        let Some(planned) = state.planned.clone() else {
            return bar.child(text("plan-waits", strings::PLAN_WAITS).text_color(look.muted));
        };
        let (what, value) = totals(&planned).swap_remove(0);
        let (large, small) = match short {
            true => (TITLE, SMALL),
            false => (LOW_FIGURE, NOTE),
        };
        let figure = figure_in(large, what, value, look.muted);
        let figure = figure.flex().items_baseline().gap_2().text_size(small);
        let blocked = blocked_line(&planned, look.danger);
        // One line has room beside the figure. More would make a column of it.
        let refused = self.refused_on_strip(&planned);
        let more = blocked.is_some() || refused.is_some();
        let below = short && (more || totals(&planned).len() > 2);
        let lines = total_lines(&planned, look.muted);
        let lines = lines.flex_row().flex_wrap().gap_x_4().gap_y_0();
        let lines = lines.text_size(small).children(blocked).children(refused);
        let review = seen_on_strip(self.review_button(&planned, cx), cx).flex_none();
        let bar = bar.child(figure.flex_none().line_height(relative(1.15)));
        if below {
            let bar = bar.flex_wrap().gap_y_0();
            return bar
                .child(div().flex_1())
                .child(review)
                .child(lines.w_full());
        }
        bar.child(lines.flex_1().min_w_0()).child(review)
    }

    fn review_button(&self, planned: &Planned, cx: &mut Context<Self>) -> Button {
        let review = cx.listener(|this, _, _, cx| {
            this.session.update(cx, |s, cx| s.review(&this.scanned, cx));
        });
        button("review", strings::REVIEW_AND_RUN)
            .primary()
            .disabled(planned.built.items.is_empty())
            .on_click(review)
    }

    /// The Cleanup Plan beside the list: its figure and its button always,
    /// and in between what it does or its entries.
    fn plan_card(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, border, danger) = (theme.muted_foreground, theme.border, theme.danger);
        let panel = card(cx)
            .debug_selector(|| "plan".into())
            .flex_none()
            .w(PLAN)
            .h_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_5()
            .child(subheading("plan-title", strings::CLEANUP_PLAN));
        let Some(state) = self.state(cx).filter(|c| !c.basket.is_empty()) else {
            let icon = Icon::new(Extra::Clean).text_color(muted);
            let empty = text("plan-empty", strings::PLAN_EMPTY);
            let hint = text("plan-hint", strings::TICK_WHAT_CAN_GO);
            let middle = div()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_3()
                .text_center()
                .child(ring(px(132.), px(14.), Vec::new(), track(cx), None, cx).child(icon))
                .child(empty.text_size(PART).font_weight(FontWeight::SEMIBOLD))
                .child(hint.text_size(NOTE).text_color(muted));
            return panel.child(middle);
        };
        let Some(planned) = state.planned.clone() else {
            return panel.child(text("plan-waits", strings::PLAN_WAITS).text_color(muted));
        };
        let entries = planned.built.items.len() + planned.built.refused.len();
        let middle = if self.all {
            let (this, plan) = (cx.weak_entity(), planned.clone());
            let list = uniform_list("plan-items", entries, move |range, _, cx| {
                let view = this.upgrade();
                let rows =
                    range.filter_map(|i| Some(view.as_ref()?.read(cx).plan_row(&plan, i, cx)));
                rows.collect::<Vec<_>>()
            });
            div()
                .border_t_1()
                .border_color(border)
                .child(list.track_scroll(&self.entries).size_full())
        } else {
            let figures = div()
                .id("plan-figures")
                .size_full()
                .overflow_y_scroll()
                .child(self.plan_figures(&planned, cx));
            div().child(figures)
        };
        let label = match self.all {
            true => strings::SHOW_FIGURES.into(),
            false => strings::see_all(entries),
        };
        let all = Button::new("plan-all")
            .debug_selector(|| "plan-all".into())
            .ghost()
            .label(label)
            .toggled(self.all)
            .on_click(cx.listener(|this, _, _, cx| {
                this.all = !this.all;
                cx.notify();
            }));
        let figure = total_figure(&planned, FIGURE, cx).line_height(relative(1.2));
        panel
            .child(figure.whitespace_nowrap())
            // Never out of sight, as they are what the figure leaves out.
            .child(total_lines(&planned, muted).text_size(NOTE))
            .child(middle.flex_1().min_h_0())
            .children(blocked_line(&planned, danger))
            .children(self.refused_in_card(&planned, cx))
            .child(self.review_button(&planned, cx).h(px(40.)))
            .child(all)
    }

    /// Free space before and after, and what happens to what is in the plan.
    fn plan_figures(&self, planned: &Planned, cx: &App) -> Div {
        let theme = cx.theme();
        let (muted, border, good) = (theme.muted_foreground, theme.border, theme.success);
        let session = self.session.read(cx);
        let (now, after) = free_space(session, &self.scanned, planned);
        let total = session.volume(&self.scanned.volume.root);
        let total = total.unwrap_or(&self.scanned.volume).total_bytes;
        let free = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(total_line(strings::FREE_NOW, size(now), muted))
            .child(
                total_line(strings::FREE_AFTERWARDS, size(after), muted)
                    .when(after > now, |line| line.text_color(good)),
            );
        let what = amounts(planned).into_iter();
        let what = what.map(|(what, says)| total_line(what, says, muted));
        let what = div().flex().flex_col().gap_2().children(what);
        let line = || div().border_t_1().border_color(border);
        div()
            .flex()
            .flex_col()
            .gap_3()
            .text_size(NOTE)
            .children((total > 0).then(|| gain_bar(now, after, total, cx)))
            .child(free)
            .child(line())
            .child(what)
    }

    /// An entry of the plan: which one, and what happens to it, or why it
    /// is left out.
    fn plan_entry<'a>(&self, planned: &'a Planned, i: usize) -> (&'a ChoiceId, String) {
        let items = &planned.built.items;
        match items.get(i) {
            Some(id) => {
                let item = &planned.built.plan.items()[i];
                let bytes = item.estimate.map_or_else(|| strings::UNKNOWN.into(), size);
                let what = what_happens(item.disposal, &item.source);
                (id, format!("{what}  ·  {bytes}"))
            }
            None => {
                let (id, why) = &planned.built.refused[i - items.len()];
                (id, strings::refused(why).to_string())
            }
        }
    }

    fn plan_row(&self, planned: &Planned, i: usize, cx: &App) -> AnyElement {
        let (id, about) = self.plan_entry(planned, i);
        let name = self.name_of(planned, id);
        let (session, scanned, gone) = (self.session.clone(), self.scanned.clone(), id.clone());
        let remove = Button::new(("take-out", i))
            .debug_selector(|| format!("take-out-{i}"))
            .ghost()
            .xsmall()
            .icon(IconName::Close)
            .accessibility_label(strings::take_out(&name))
            .on_click(move |_, _, cx| {
                session.update(cx, |s, cx| s.choose(&scanned, |b| b.remove(&gone), cx));
            });
        let muted = cx.theme().muted_foreground;
        div()
            .w_full()
            .h(PLAN_ROW)
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(text(("plan-name", i), name).truncate())
                    .child(
                        text(("plan-about", i), about)
                            .truncate()
                            .text_size(SMALL)
                            .text_color(muted),
                    ),
            )
            .child(remove)
            .into_any_element()
    }
}

impl Render for CleanupView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.is_out_of_date(cx) {
            // What is listed is gone, so it would promise too much.
            let says = text("nothing-to-choose", strings::SCAN_TO_CLEAN_MORE);
            let icon = Icon::new(Extra::Clean).text_color(cx.theme().muted_foreground);
            let page = div().size_full().max_w(WIDEST + LEFT + RIGHT);
            let card = card(cx).px_4().py_5().flex().items_center().gap_3();
            return page
                .pl(LEFT)
                .pr(RIGHT)
                .child(card.child(icon).child(says.track_focus(&self.page)))
                .into_any_element();
        }
        self.drawn = self.selected;
        let size = window.viewport_size();
        let short = size.height < LOW_BELOW;
        let list = size.width - beside_page(window) - PLAN - BETWEEN;
        let low = short || size.width < PLAN_BESIDE_FROM || list < LIST_FROM;
        let tabs = match list {
            _ if low => Tabs::Line,
            _ if list < WIDE_TABS_FROM => Tabs::Slim,
            _ => Tabs::Wide,
        };
        let between = if short { px(6.) } else { BETWEEN };
        let (row, head_row) = match short {
            true => (LOW_ROW, LOW_HEAD_ROW),
            false => (ROW, HEAD_ROW),
        };
        self.table
            .update(cx, |t, _| t.delegate_mut().row_height = row);
        let border = cx.theme().border;
        let rows = head_row + row * LEAST_ROWS + px(1.);
        let details = self.details(low, window, cx);
        // It gives way before the rows do.
        let details = details.map(|details| {
            div()
                .id("cleanup-details")
                .debug_selector(|| "cleanup-details".into())
                .min_h_0()
                .max_h(relative(0.4))
                .map(|details| {
                    if short {
                        details.py_1()
                    } else {
                        details.py_3()
                    }
                })
                // The list stays as it is from one simple entry to the next.
                .when(!low, |details| details.min_h(px(72.)))
                .overflow_y_scroll()
                .border_t_1()
                .border_color(border)
                .child(details)
        });
        let list = card(cx)
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(self.above(short, cx))
            .child(
                div()
                    .flex_1()
                    .min_h(rows)
                    .px_2()
                    .child(fitted(
                        &self.table,
                        DataTable::new(&self.table)
                            .bordered(false)
                            .with_size(gpui_component::Size::Size(row))
                            .header_row_height(head_row)
                            .focus_ring(false)
                            .accessibility_label(strings::CLEANUP_TABLE),
                    ))
                    // No row is drawn then that the menu could be for.
                    .capture_action(cx.listener(|this, _: &ShowContextMenu, _, cx| {
                        if this.table.read(cx).delegate().loading(cx) {
                            cx.stop_propagation();
                        }
                    })),
            )
            .children(details);
        let left = div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .when(!low, |left| left.h_full())
            .flex()
            .flex_col()
            .gap(between)
            .child(self.risk_tabs(tabs, cx))
            .child(list);
        let plan = match low {
            true => self.plan_strip(short, cx).when(short, |bar| bar.py_1()),
            false => self.plan_card(cx),
        };
        div()
            .size_full()
            .key_context("Cleanup")
            .on_action(cx.listener(Self::on_expand))
            .on_action(cx.listener(Self::on_collapse))
            .on_action(cx.listener(|this, _: &GoInto, _, cx| {
                if let Some(row) = this.selected {
                    this.toggle(row, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Tick, _, cx| {
                this.tick_selected(cx);
            }))
            // They are for the entry selected in the tree, which is out of
            // sight.
            .on_action(|_: &AddToPlan, _, _| {})
            .on_action(|_: &CopyPath, _, _| {})
            .on_action(|_: &GoUp, _, _| {})
            .max_w(WIDEST + LEFT + RIGHT)
            .pl(LEFT)
            .pr(RIGHT)
            .map(|page| if short { page.pb_1() } else { page.pb_4() })
            .flex()
            .when(low, |page| page.flex_col())
            .gap(between)
            .child(left)
            .child(plan)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use space_hunter_core::cleanup::RecycleCapacity;
    use space_hunter_core::system::Relaunch;
    use space_hunter_core::tree::Tree;
    use space_hunter_core::tunable::revert::RevertStore;

    use super::super::volume::tests::{find, open};
    use super::super::volume::{Place, VolumeView};
    use super::*;
    use crate::session::Settings;
    use crate::session::testing::{Fake, cleanable, facts};

    const CONFIG: &str = r#"
        [protect]
        paths = ['C:\stuff\kept']
        [[rule]]
        name = "My stuff"
        risk = "safe"
        paths = ['C:\stuff\*']
    "#;

    fn fake() -> Fake {
        let fake = Fake::with(&["C:\\"]);
        fake.set_tree(cleanable);
        fake.set_config(CONFIG);
        fake
    }

    fn open_cleanup(
        fake: &Fake,
        cx: &mut TestAppContext,
    ) -> (Entity<VolumeView>, VisualTestContext) {
        let (view, mut cx) = open(fake, cx);
        view.update_in(&mut cx, |v, window, cx| {
            v.set_place(Place::Cleanup, window, cx)
        });
        fake.run_jobs(&mut cx);
        (view, cx)
    }

    fn cleanup<R>(
        view: &Entity<VolumeView>,
        cx: &VisualTestContext,
        f: impl FnOnce(&CleanupView, &App) -> R,
    ) -> R {
        view.read_with(cx, |v, cx| f(v.cleanup().read(cx), cx))
    }

    /// The rows of all tabs, each tab first, as `[x] name | risk | size |
    /// what | note`.
    fn rows(view: &Entity<VolumeView>, cx: &VisualTestContext) -> Vec<String> {
        cleanup(view, cx, |v, cx| {
            let d = v.table.read(cx).delegate();
            let row = |(risk, row): (RiskLevel, Option<Row>)| {
                let Some(row) = row else {
                    let (known, unknown) = d.sum(&d.level(risk).entries);
                    let more = also_unknown(known, unknown);
                    let says = [
                        Some(strings::risk(risk).into()),
                        sum_says(known, unknown),
                        more,
                    ];
                    return says.into_iter().flatten().collect::<Vec<_>>().join(" | ");
                };
                let tick = match d.ticked(row, cx) {
                    None => "",
                    Some(Ticked::No) => "[ ] ",
                    Some(Ticked::Some) => "[-] ",
                    Some(Ticked::All) => "[x] ",
                };
                let cols = [Col::Name, Col::Risk, Col::Size, Col::What, Col::Note];
                let cells = cols.into_iter().filter_map(|c| d.cell(row, c, cx));
                format!("{tick}{}", cells.collect::<Vec<_>>().join(" | "))
            };
            v.all_rows(cx).into_iter().map(row).collect()
        })
    }

    fn row(view: &Entity<VolumeView>, name: &str, cx: &VisualTestContext) -> String {
        let rows = rows(view, cx);
        let found = rows.iter().find(|r| r.contains(name));
        found
            .unwrap_or_else(|| panic!("no {name}: {rows:#?}"))
            .clone()
    }

    /// Ticks the row with this name in its tab, as with a click.
    fn tick(view: &Entity<VolumeView>, name: &str, fake: &Fake, cx: &mut VisualTestContext) {
        let at = rows(view, cx).iter().position(|r| r.contains(name));
        let at = at.unwrap_or_else(|| panic!("no {name}"));
        view.update(cx, |v, cx| {
            v.cleanup().clone().update(cx, |v, cx| {
                v.select_row(at, cx);
                v.tick(v.selected.unwrap(), cx);
            });
        });
        fake.run_jobs(cx);
    }

    fn click(selector: &'static str, fake: &Fake, cx: &mut VisualTestContext) {
        cx.run_until_parked();
        let bounds = cx.debug_bounds(selector);
        let bounds = bounds.unwrap_or_else(|| panic!("no {selector}"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        fake.run_jobs(cx);
    }

    fn totals(view: &Entity<VolumeView>, cx: &VisualTestContext) -> Vec<String> {
        cleanup(view, cx, |v, cx| {
            let planned = v.state(cx).unwrap().planned.clone().unwrap();
            let lines = super::totals(&planned).into_iter();
            lines
                .map(|(what, value)| format!("{what}: {value}"))
                .collect()
        })
    }

    #[gpui::test]
    fn groups_are_risk_levels(cx: &mut TestAppContext) {
        let fake = fake();
        let (view, mut cx) = open_cleanup(&fake, cx);
        let cx = &mut cx;
        let tabs = cleanup(&view, cx, |v, cx| {
            let rows = v.all_rows(cx).into_iter();
            rows.filter(|r| r.1.is_none())
                .map(|r| r.0)
                .collect::<Vec<_>>()
        });
        assert_eq!(tabs, RISKS);
        cx.run_until_parked();
        let tab = |i: usize, cx: &mut VisualTestContext| {
            let selector = ["level-0", "level-1", "level-2"][i];
            cx.debug_bounds(selector).expect("no tab")
        };
        let lefts = [0, 1, 2].map(|i| tab(i, cx).left());
        assert!(lefts.is_sorted(), "{lefts:?}");
        // One that isn't in sight still says how many are ticked.
        tick(&view, "npm", &fake, cx);
        click("level-1", &fake, cx);
        let (selected, says) = cleanup(&view, cx, |v, cx| {
            let d = v.table.read(cx).delegate();
            assert_eq!(d.tab, RiskLevel::Review);
            let selected = d.name(v.selected.unwrap()).unwrap();
            (selected, d.level_says(RiskLevel::Safe, cx))
        });
        assert!(selected.starts_with("Old installers"), "{selected}");
        assert!(says.contains(", 5 entries, 1 ticked"), "{says}");
        cx.run_until_parked();
        assert!(cx.debug_bounds("ticked-0").is_some());
        assert!(cx.debug_bounds("ticked-1").is_none());
        click("level-0", &fake, cx);
        assert_eq!(rows(&view, cx).len(), 10);
        assert!(row(&view, "npm", cx).starts_with("[x]"));
    }

    /// Fourteen Safe entries from four groups, and one to review.
    fn many(root: &str) -> Tree {
        const FILES: [(&str, u64); 17] = [
            (r"Users\me\AppData\Local\Temp\x.tmp", 10),
            (r"Windows\Temp\w", 5),
            (r"Users\me\AppData\Local\D3DSCache\s", 7),
            (r"Users\me\AppData\Local\NVIDIA\DXCache\s", 300),
            (
                r"Users\me\AppData\Local\Google\Chrome\User Data\Default\Cache\f",
                30,
            ),
            (r"Users\me\AppData\Local\npm-cache\c", 20),
            (r"Users\me\AppData\Local\pip\Cache\c", 21),
            (r"Users\me\AppData\Local\Yarn\Cache\c", 22),
            (r"Users\me\AppData\Local\pnpm\store\c", 23),
            (r"Users\me\AppData\Local\electron\Cache\c", 24),
            (r"Users\me\.gradle\caches\c", 25),
            (r"Users\me\.nuget\packages\c", 26),
            (r"Users\me\.cargo\registry\src\c", 27),
            (r"p\package.json", 1),
            (r"p\node_modules\a", 28),
            (r"q\.terraform\providers\x", 29),
            (r"Users\me\Downloads\setup.exe", 40),
        ];
        crate::session::testing::tree_of_files(root, &FILES)
    }

    fn open_many(cx: &mut TestAppContext) -> (Fake, Entity<VolumeView>, VisualTestContext) {
        let fake = Fake::with(&["C:\\"]);
        fake.set_tree(many);
        let (view, cx) = open_cleanup(&fake, cx);
        (fake, view, cx)
    }

    fn headings(view: &Entity<VolumeView>, cx: &VisualTestContext) -> Vec<String> {
        cleanup(view, cx, |v, cx| {
            let d = v.table.read(cx).delegate();
            let is_part = |i: &usize| matches!(d.rows[*i], Row::Part(..));
            let at = (0..d.rows.len()).filter(is_part);
            let says = |i| {
                [
                    d.name(d.rows[i]),
                    d.cell(d.rows[i], Col::Size, cx),
                    d.below(d.rows[i], cx).map(|b| b.0),
                ]
            };
            at.map(|i| {
                says(i)
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" | ")
            })
            .collect()
        })
    }

    const PARTS: [&str; 4] = [
        "Graphics | 307.0 MiB | 2 entries",
        "Developer | 245.0 MiB | 10 entries",
        "Browsers | 30.0 MiB | 1 entry",
        "Windows | 15.0 MiB | 2 entries",
    ];

    #[gpui::test]
    fn headings_show_count_and_sum(cx: &mut TestAppContext) {
        let (_, view, cx) = open_many(cx);
        assert_eq!(headings(&view, &cx), PARTS);
        // Few entries need no second level.
        let (view, cx) = open_cleanup(&fake(), &mut cx.cx.clone());
        assert!(headings(&view, &cx).is_empty());
    }

    #[gpui::test]
    fn largest_comes_first_in_a_heading(cx: &mut TestAppContext) {
        let (_, view, cx) = open_many(cx);
        let all = rows(&view, &cx);
        let at = |name: &str| all.iter().position(|r| r.contains(name)).unwrap();
        assert!(all[0].starts_with("Safe") && all[1].starts_with("[ ] Graphics"));
        assert!(all[2].contains("NVIDIA") && all[3].contains("DirectX"));
        assert!(all[4].starts_with("[ ] Developer") && all[5].contains("Terraform"));
        assert_eq!(at("npm cache"), at("Browsers") - 1);
        // Only the long level has them.
        assert!(all[at("Review") + 1].contains("Old installers"));
    }

    #[gpui::test]
    fn a_heading_can_be_closed_and_opened(cx: &mut TestAppContext) {
        let (fake, view, mut cx) = open_many(cx);
        let cx = &mut cx;
        let before = rows(&view, cx);
        click("cleanup-arrow-0", &fake, cx);
        assert_eq!(rows(&view, cx).len(), before.len() - 2);
        click("cleanup-arrow-0", &fake, cx);
        assert_eq!(rows(&view, cx), before);
        // With the keyboard: from an entry to its heading, and further up.
        let selected = |cx: &VisualTestContext| cleanup(&view, cx, |v, _| v.selected.unwrap());
        let graphics = Row::Part(RiskLevel::Safe, "Graphics");
        view.update(cx, |v, cx| {
            v.cleanup().clone().update(cx, |v, cx| {
                let first = v.table.read(cx).delegate().rows[1];
                v.select(first, cx);
            });
        });
        cx.simulate_keystrokes("left");
        assert_eq!(selected(cx), graphics);
        cx.simulate_keystrokes("left");
        assert_eq!(rows(&view, cx).len(), before.len() - 2);
        // There is nothing further up.
        cx.simulate_keystrokes("left");
        assert_eq!(selected(cx), graphics);
        cx.simulate_keystrokes("right");
        assert_eq!(selected(cx), graphics);
        assert_eq!(rows(&view, cx), before);
    }

    #[gpui::test]
    fn closing_a_heading_keeps_the_ticks(cx: &mut TestAppContext) {
        let (fake, view, mut cx) = open_many(cx);
        let cx = &mut cx;
        tick(&view, "DirectX", &fake, cx);
        let before = totals(&view, cx);
        click("cleanup-arrow-0", &fake, cx);
        assert_eq!(totals(&view, cx), before);
        // It says what is ticked in it.
        assert_eq!(
            headings(&view, cx)[0],
            "Graphics | 307.0 MiB | 2 entries, 1 ticked"
        );
        click("cleanup-arrow-0", &fake, cx);
        assert!(row(&view, "DirectX", cx).starts_with("[x]"));
    }

    #[gpui::test]
    fn ticks_follow_the_right_finding_after_sorting(cx: &mut TestAppContext) {
        let (fake, view, mut cx) = open_many(cx);
        let cx = &mut cx;
        tick(&view, "Terraform", &fake, cx);
        let ticked: Vec<String> = rows(&view, cx)
            .into_iter()
            .filter(|r| r.starts_with("[x]"))
            .collect();
        assert_eq!(ticked.len(), 1);
        assert!(ticked[0].contains("Terraform") && ticked[0].contains("29.0 MiB"));
        assert!(totals(&view, cx)[0].ends_with("29.0 MiB"));
    }

    #[gpui::test]
    fn select_all_safe_ticks_closed_headings_too(cx: &mut TestAppContext) {
        let (fake, view, mut cx) = open_many(cx);
        let cx = &mut cx;
        click("cleanup-arrow-0", &fake, cx);
        click("select-safe", &fake, cx);
        let says = headings(&view, cx);
        assert_eq!(says[0], "Graphics | 307.0 MiB | 2 entries, 2 ticked");
        assert_eq!(says[1], "Developer | 245.0 MiB | 10 entries, 10 ticked");
        assert!(row(&view, "Old installers", cx).starts_with("[ ]"));
    }

    #[gpui::test]
    fn picked_entries_are_under_review(cx: &mut TestAppContext) {
        let fake = fake();
        let (view, mut cx) = open_cleanup(&fake, cx);
        let cx = &mut cx;
        let mine = find(&view, "mine", cx);
        view.update(cx, |v, cx| v.pick(mine, cx));
        fake.run_jobs(cx);
        cleanup(&view, cx, |v, cx| {
            let d = v.table.read(cx).delegate();
            for risk in RISKS {
                let there = d.listed(risk).contains(&Row::Picked(mine));
                assert_eq!(there, risk == RiskLevel::Review, "{risk:?}");
            }
            assert_eq!(d.origin(Row::Picked(mine)), Some(strings::PICKED_BY_HAND));
        });
    }

    #[gpui::test]
    fn an_expert_setting_never_stands_under_safe(cx: &mut TestAppContext) {
        let fake = fake();
        fake.set_settings(|| Settings::new(facts(), Ok(RevertStore::default())));
        let (view, cx) = open_cleanup(&fake, cx);
        cleanup(&view, &cx, |v, cx| {
            let d = v.table.read(cx).delegate();
            for risk in RISKS {
                let mut rows = d.listed(risk).into_iter();
                let there = rows.any(|r| matches!(r, Row::Setting(_)));
                assert_eq!(there, risk == RiskLevel::Expert, "{risk:?}");
            }
        });
    }

    #[gpui::test]
    fn description_is_in_the_row(cx: &mut TestAppContext) {
        let fake = fake();
        fake.set_running(&["chrome.exe"]);
        let (view, mut cx) = open_cleanup(&fake, cx);
        let cx = &mut cx;
        let below = |name: &str, cx: &VisualTestContext| {
            let at = rows(&view, cx).iter().position(|r| r.contains(name));
            cleanup(&view, cx, |v, cx| {
                let d = v.table.read(cx).delegate();
                let row = v.all_rows(cx)[at.unwrap()].1;
                d.below(row.unwrap(), cx).unwrap()
            })
        };
        let about = category(&Source::Category("browser.chrome".into())).unwrap();
        assert_eq!(below("Chrome", cx), (about.description.clone(), false));
        assert_eq!(below("My stuff", cx).0, strings::ABOUT_CUSTOM_RULE);
        tick(&view, "Chrome", &fake, cx);
        // What is in the way matters more.
        assert_eq!(below("Chrome", cx), ("Close chrome.exe first".into(), true));
    }

    #[gpui::test]
    fn plan_bar_is_there_while_something_is_chosen(cx: &mut TestAppContext) {
        let fake = fake();
        fake.set_running(&["chrome.exe"]);
        let (view, mut cx) = open_cleanup(&fake, cx);
        let cx = &mut cx;
        let go = |place, cx: &mut VisualTestContext| {
            view.update_in(cx, |v, window, cx| v.set_place(place, window, cx));
            fake.run_jobs(cx);
            cx.run_until_parked();
        };
        let places = [Place::Overview, Place::Files, Place::Find, Place::Growth];
        for place in places {
            go(place, cx);
            assert!(cx.debug_bounds("plan-bar").is_none(), "{place:?}");
        }
        go(Place::Cleanup, cx);
        tick(&view, "Chrome", &fake, cx);
        cx.run_until_parked();
        assert!(cx.debug_bounds("plan-bar").is_none());
        for place in places {
            go(place, cx);
            // It says that something is in the way.
            for what in ["plan-bar", "plan-review", "plan-blocked"] {
                assert!(cx.debug_bounds(what).is_some(), "{what} on {place:?}");
            }
        }
        click("plan-open", &fake, cx);
        view.read_with(cx, |v, _| assert_eq!(v.place(), Place::Cleanup));
        tick(&view, "Chrome", &fake, cx);
        go(Place::Files, cx);
        assert!(cx.debug_bounds("plan-bar").is_none());
    }

    #[gpui::test]
    fn free_afterwards_leaves_out_the_recycle_bin(cx: &mut TestAppContext) {
        let fake = fake();
        let (view, mut cx) = open_cleanup(&fake, cx);
        let cx = &mut cx;
        let free = |cx: &VisualTestContext| {
            cleanup(&view, cx, |v, cx| {
                let planned = v.state(cx).unwrap().planned.clone().unwrap();
                free_space(v.session.read(cx), &v.scanned, &planned)
            })
        };
        tick(&view, "Old installers", &fake, cx);
        let (now, after) = free(cx);
        assert_eq!(now, after);
        tick(&view, "npm", &fake, cx);
        assert_eq!(free(cx), (now, now + (20 << 20)));
    }

    #[gpui::test]
    fn nothing_is_ticked_at_first(cx: &mut TestAppContext) {
        let fake = fake();
        let (view, cx) = open_cleanup(&fake, cx);
        assert_eq!(
            rows(&view, &cx),
            [
                "Safe | 131.0 MiB",
                "[ ] My stuff | Safe | 50.0 MiB | Deleted for good",
                "[ ] Chrome cache | Safe | 40.0 MiB | Deleted for good",
                "[ ] npm cache | Safe | 20.0 MiB | Deleted for good",
                "[ ] User Temp files | Safe | 16.0 MiB | Deleted for good",
                "[ ] System Temp files | Safe | 5.0 MiB | Deleted for good",
                "Review | 40.0 MiB",
                "[ ] Old installers in Downloads | Review | 40.0 MiB | Recycle Bin",
                "Expert | Unknown",
                "[ ] Component store cleanup | Expert | Unknown | Runs a Windows tool",
            ]
        );
    }

    #[gpui::test]
    fn select_all_safe_ticks_only_safe_categories(cx: &mut TestAppContext) {
        let fake = fake();
        let (view, mut cx) = open_cleanup(&fake, cx);
        let cx = &mut cx;
        click("select-safe", &fake, cx);
        let ticked = rows(&view, cx).into_iter().filter(|r| r.starts_with("[x]"));
        let mut ticked: Vec<String> = ticked
            .map(|r| r[4..].split(" |").next().unwrap().into())
            .collect();
        ticked.sort_by_key(|name| {
            ["User", "System", "Chrome", "npm"]
                .iter()
                .position(|n| name.starts_with(n))
        });
        let safe = [
            "User Temp files",
            "System Temp files",
            "Chrome cache",
            "npm cache",
        ];
        assert_eq!(ticked, safe);
    }

    #[gpui::test]
    fn totals_are_shown_apart(cx: &mut TestAppContext) {
        let fake = fake();
        let (view, mut cx) = open_cleanup(&fake, cx);
        let cx = &mut cx;
        tick(&view, "npm", &fake, cx);
        tick(&view, "Old installers", &fake, cx);
        let both = [
            "Freed at once: 20.0 MiB",
            "Freed after emptying the bin: 40.0 MiB",
        ];
        assert_eq!(totals(&view, cx), both);
        click("plan-all", &fake, cx);
        click("take-out-0", &fake, cx);
        assert!(row(&view, "Old installers", cx).starts_with("[ ]"));
        assert_eq!(totals(&view, cx)[1], "Freed after emptying the bin: 0 B");
    }

    #[gpui::test]
    fn unknown_estimates_are_counted(cx: &mut TestAppContext) {
        let fake = fake();
        let (view, mut cx) = open_cleanup(&fake, cx);
        let cx = &mut cx;
        tick(&view, "Component store", &fake, cx);
        assert_eq!(totals(&view, cx).last().unwrap(), "Not known: + 1 unknown");
    }

    #[gpui::test]
    fn refused_choice_shows_why(cx: &mut TestAppContext) {
        let fake = fake();
        let (view, mut cx) = open_cleanup(&fake, cx);
        let cx = &mut cx;
        for name in ["Windows", "mine"] {
            let node = find(&view, name, cx);
            view.update(cx, |v, cx| v.pick(node, cx));
            fake.run_jobs(cx);
        }
        let windows = "[x] C:\\Windows | Review";
        let refused = row(&view, windows, cx);
        assert!(refused.ends_with("Protected, so it stays"), "{refused}");
        assert!(row(&view, "[x] C:\\stuff\\mine", cx).ends_with("| Recycle Bin"));
        // Unticking a picked entry takes it out.
        tick(&view, "C:\\Windows", &fake, cx);
        assert!(!rows(&view, cx).iter().any(|r| r.contains("C:\\Windows")));
    }

    /// Also if nothing else is chosen, so that no plan can be run.
    #[gpui::test]
    fn the_plan_says_why_something_can_not_be_cleaned(cx: &mut TestAppContext) {
        let fake = fake();
        let (view, mut cx) = open_cleanup(&fake, cx);
        let cx = &mut cx;
        cx.simulate_accessibility_activation();
        let pick = |name: &str, cx: &mut VisualTestContext| {
            let node = find(&view, name, cx);
            view.update(cx, |v, cx| v.pick(node, cx));
            fake.run_jobs(cx);
        };
        let read = |cx: &mut VisualTestContext| {
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
            let tree = cx.update(|window, _| window.debug_a11y_tree_json());
            tree.unwrap()
        };
        let why = "Won't be cleaned: Windows (Protected, so it stays)";
        for others in [0, 1, 2] {
            if others > 0 {
                pick(["Users", "me"][others - 1], cx);
            } else {
                pick("Windows", cx);
            }
            for (width, height) in SIZES.into_iter().chain([(720., 700.)]) {
                let at = format!("{others} others at {width}x{height}");
                cx.simulate_resize(gpui::size(px(width), px(height)));
                let tree = read(cx);
                assert!(tree.contains(why), "{at}: {tree}");
                let plan = cx.debug_bounds("plan").unwrap();
                let line = cx.debug_bounds("plan-refused").expect("no reason");
                assert!(plan.contains(&line.origin), "{at}: {line:?}");
                assert!(line.bottom() <= plan.bottom(), "{at}: {line:?}");
                assert!(line.right() <= plan.right() && line.size.width > px(150.));
                // Not in what scrolls.
                let figures = cx.debug_bounds("plan-figures");
                assert!(figures.is_none_or(|f| line.top() >= f.bottom()), "{at}");
                let more = format!("and {others} more");
                assert_eq!(tree.contains(&more), others > 0, "{at}");
            }
        }
        cleanup(&view, cx, |v, cx| {
            let planned = v.state(cx).unwrap().planned.clone().unwrap();
            assert!(planned.built.items.is_empty());
        });
        // The others are in the list, which it opens.
        cx.simulate_resize(gpui::size(px(1360.), px(860.)));
        cx.run_until_parked();
        assert!(cx.debug_bounds("take-out-2").is_none());
        click("plan-refused-more", &fake, cx);
        cx.run_until_parked();
        assert!(cx.debug_bounds("take-out-2").is_some());
        // Once they are taken out, there is nothing to say.
        for _ in 0..3 {
            click("take-out-0", &fake, cx);
        }
        cx.run_until_parked();
        assert!(cx.debug_bounds("plan-refused").is_none());
    }

    /// They are at the end of the list.
    #[gpui::test]
    fn the_list_opens_at_what_can_not_be_cleaned(cx: &mut TestAppContext) {
        let (fake, view, mut cx) = with_many_picked(cx);
        let cx = &mut cx;
        for name in ["Users", "me"] {
            let node = find(&view, name, cx);
            view.update(cx, |v, cx| v.pick(node, cx));
        }
        fake.run_jobs(cx);
        // The line leaves the list its room.
        for (width, height) in SIZES {
            cx.simulate_resize(gpui::size(px(width), px(height)));
            cx.run_until_parked();
            assert!(cx.debug_bounds("plan-refused").is_some());
            let whole = whole_rows(&view, cx);
            assert!(whole >= 2, "{width}x{height}: {whole}");
        }
        cx.simulate_resize(gpui::size(px(1360.), px(700.)));
        cx.run_until_parked();
        click("plan-refused-more", &fake, cx);
        cx.run_until_parked();
        assert!(cx.debug_bounds("take-out-15").is_some());
    }

    #[gpui::test]
    fn targets_have_their_own_ticks(cx: &mut TestAppContext) {
        let fake = fake();
        let (view, mut cx) = open_cleanup(&fake, cx);
        let cx = &mut cx;
        // The first Finding is selected; Chrome's is next, with two folders.
        cx.simulate_keystrokes("down");
        cx.simulate_keystrokes("right right space");
        fake.run_jobs(cx);
        assert!(row(&view, "Chrome cache", cx).starts_with("[-]"));
        assert!(row(&view, "\\Cache", cx).starts_with("[x]"));
        assert!(row(&view, "\\Code Cache", cx).starts_with("[ ]"));
        assert_eq!(totals(&view, cx)[0], "Freed at once: 30.0 MiB");
        cx.simulate_keystrokes("space");
        assert!(row(&view, "Chrome cache", cx).starts_with("[ ]"));
        // Unticking the last target of a ticked Finding unticks it too.
        cx.simulate_keystrokes("left space");
        assert!(row(&view, "Chrome cache", cx).starts_with("[x]"));
        cx.simulate_keystrokes("right space down space");
        fake.run_jobs(cx);
        assert!(row(&view, "Chrome cache", cx).starts_with("[ ]"));
        cx.simulate_keystrokes("left left");
        assert_eq!(rows(&view, cx).len(), 10);
        tick(&view, "My stuff", &fake, cx);
        cx.simulate_keystrokes("right");
        assert_eq!(
            row(&view, "left out", cx),
            "2 protected items were left out"
        );
    }

    #[gpui::test]
    fn running_app_warning_can_be_checked_again(cx: &mut TestAppContext) {
        let fake = fake();
        fake.set_running(&["chrome.exe"]);
        let (view, mut cx) = open_cleanup(&fake, cx);
        let cx = &mut cx;
        tick(&view, "Chrome", &fake, cx);
        let blocked = |view: &Entity<VolumeView>, cx: &VisualTestContext| {
            cleanup(view, cx, |v, cx| {
                v.state(cx).unwrap().planned.as_ref().unwrap().blocked().0
            })
        };
        assert!(row(&view, "Chrome", cx).ends_with("Close chrome.exe first"));
        assert_eq!(blocked(&view, cx), 1);
        click("check-again", &fake, cx);
        assert_eq!(blocked(&view, cx), 1);
        fake.set_running(&[]);
        click("check-again", &fake, cx);
        assert_eq!(blocked(&view, cx), 0);
        // It was started again, and the user does not mind.
        fake.set_running(&["chrome.exe"]);
        view.update(cx, |v, cx| v.refresh(cx));
        fake.run_jobs(cx);
        assert_eq!(blocked(&view, cx), 1);
        click("clean-anyway", &fake, cx);
        assert_eq!(blocked(&view, cx), 0);
    }

    #[gpui::test]
    fn too_much_for_the_bin_can_be_deleted_instead(cx: &mut TestAppContext) {
        let fake = fake();
        fake.set_bin(RecycleCapacity::Free(1 << 20));
        let (view, mut cx) = open_cleanup(&fake, cx);
        let cx = &mut cx;
        tick(&view, "Old installers", &fake, cx);
        let installers = row(&view, "Old installers", cx);
        assert!(
            installers.ends_with("Too big for the Recycle Bin"),
            "{installers}"
        );
        click("switch", &fake, cx);
        let installers = row(&view, "Old installers", cx);
        assert!(
            installers.ends_with("Deleted for good | Asks you again first"),
            "{installers}"
        );
        click("switch", &fake, cx);
        assert!(row(&view, "Old installers", cx).contains("| Recycle Bin |"));
    }

    #[gpui::test]
    fn a_bad_config_line_does_not_stop_the_view(cx: &mut TestAppContext) {
        let fake = fake();
        fake.set_config("[[rule]]\nname = \"broken\"\nrisk = \"none\"\npaths = []\n");
        let (view, mut cx) = open_cleanup(&fake, cx);
        let cx = &mut cx;
        cx.run_until_parked();
        assert!(cx.debug_bounds("problem-0").is_some());
        assert!(row(&view, "npm", cx).starts_with("[ ]"));
    }

    #[gpui::test]
    fn no_config_folder_is_told_and_tried_again(cx: &mut TestAppContext) {
        let fake = fake();
        fake.fail("setup");
        let (view, mut cx) = open_cleanup(&fake, cx);
        let cx = &mut cx;
        assert!(rows(&view, cx).is_empty());
        cx.run_until_parked();
        assert!(cx.debug_bounds("find-again").is_some());
        click("find-again", &fake, cx);
        assert!(cx.debug_bounds("find-again").is_some());
    }

    #[gpui::test]
    fn restart_asks_before_the_plan_is_lost(cx: &mut TestAppContext) {
        let fake = fake();
        fake.answer_restart(Ok(Relaunch::Declined));
        let (view, mut cx) = open_cleanup(&fake, cx);
        let cx = &mut cx;
        tick(&view, "System Temp", &fake, cx);
        assert!(row(&view, "System Temp", cx).ends_with("Needs administrator rights"));
        click("restart-item", &fake, cx);
        assert!(fake.restarts().is_empty());
        click("restart-no", &fake, cx);
        assert!(fake.restarts().is_empty());
        cx.run_until_parked();
        assert!(cx.debug_bounds("restart-no").is_none());
        click("restart-item", &fake, cx);
        click("restart-yes", &fake, cx);
        assert_eq!(fake.restarts(), [["--scan", "C:\\"]]);
        // Windows was told no, so the plan is still there.
        assert!(row(&view, "System Temp", cx).starts_with("[x]"));
    }

    #[gpui::test]
    fn settings_are_listed_with_their_values(cx: &mut TestAppContext) {
        let fake = fake();
        fake.set_settings(|| Settings::new(facts(), Ok(RevertStore::default())));
        let (view, mut cx) = open_cleanup(&fake, cx);
        let cx = &mut cx;
        let all = rows(&view, cx);
        let at = all.iter().position(|r| r.contains("Hibernation file"));
        assert_eq!(
            all[at.unwrap()..],
            [
                "[ ] Hibernation file | Expert | 2.8 GiB | Now: full",
                "Pagefile | Expert | Can't be changed: this Windows does not support it",
                "[ ] System Restore limit | Expert | 15.0 GiB | Now: at most 100.0 GiB",
                "Reserved Storage | Expert | Can't be changed: it needs administrator rights",
                "[ ] Recycle Bin limit | Expert | Now: no set limit",
            ]
        );
        // A tick takes the recommended value.
        tick(&view, "System Restore", &fake, cx);
        cx.simulate_keystrokes("right");
        let ticked = rows(&view, cx);
        let ticked: Vec<_> = ticked.iter().filter(|r| r.starts_with("[x]")).collect();
        assert_eq!(
            ticked,
            [
                "[x] System Restore limit | Expert | 15.0 GiB | Now: at most 100.0 GiB | \
                 Needs administrator rights",
                "[x] at most 25.0 GiB (recommended) | 15.0 GiB | At once",
            ]
        );
        // One value at a time.
        tick(&view, "at most 15.0 GiB", &fake, cx);
        assert!(row(&view, "at most 25.0 GiB", cx).starts_with("[ ]"));
        assert_eq!(totals(&view, cx)[0], "Freed at once: 25.0 GiB");
        tick(&view, "System Restore", &fake, cx);
        assert!(row(&view, "at most 15.0 GiB", cx).starts_with("[ ]"));
    }

    #[gpui::test]
    fn blocked_settings_show_a_reason(cx: &mut TestAppContext) {
        const ALL: [Blocked; 15] = [
            Blocked::NeedsElevation,
            Blocked::Unsupported,
            Blocked::OtherUser,
            Blocked::Policy,
            Blocked::ReadFailed(String::new()),
            Blocked::WrongVolume,
            Blocked::TemporaryPagefile,
            Blocked::RestartPending,
            Blocked::InUse,
            Blocked::Sparse,
            Blocked::Compressed,
            Blocked::Encrypted,
            Blocked::NotExpandable,
            Blocked::Redirected,
            Blocked::Protected,
        ];
        let fake = fake();
        fake.set_settings(|| {
            let mut s = Settings::new(facts(), Ok(RevertStore::default()));
            let blocked = |(i, b): (usize, &Blocked)| {
                let mut state = s.states[0].clone();
                state.id = TunableId::VirtualDisk(i.to_string());
                state.name = format!("setting {i}.");
                state.choices.clear();
                state.blocked = Some(b.clone());
                state
            };
            s.states = ALL.iter().enumerate().map(blocked).collect();
            s
        });
        let (view, cx) = open_cleanup(&fake, cx);
        for (i, why) in ALL.iter().enumerate() {
            let row = row(&view, &format!("setting {i}."), &cx);
            assert!(!row.starts_with('['), "{row}");
            assert!(row.ends_with(&format!("Can't be changed: {why}")), "{row}");
        }
    }

    #[gpui::test]
    fn slow_facts_do_not_block_the_rest(cx: &mut TestAppContext) {
        let fake = fake();
        fake.set_settings(|| Settings::new(facts(), Ok(RevertStore::default())));
        let (view, mut cx) = open(&fake, cx);
        let cx = &mut cx;
        view.update_in(cx, |v, window, cx| v.set_place(Place::Cleanup, window, cx));
        let settings = fake.hold_jobs("Settings", cx);
        assert!(row(&view, "Checking", cx).contains("half a minute"));
        tick(&view, "npm", &fake, cx);
        assert_eq!(totals(&view, cx)[0], "Freed at once: 20.0 MiB");
        settings();
        fake.run_jobs(cx);
        assert!(row(&view, "Hibernation", cx).starts_with("[ ]"));
        assert!(row(&view, "npm", cx).starts_with("[x]"));
    }

    /// Only what the plan says is said: files picked by hand may be anything.
    #[gpui::test]
    fn hand_picked_items_are_not_called_caches(cx: &mut TestAppContext) {
        let fake = fake();
        let (view, mut cx) = open_cleanup(&fake, cx);
        let cx = &mut cx;
        let mine = find(&view, "mine", cx);
        view.update(cx, |v, cx| v.pick(mine, cx));
        fake.run_jobs(cx);
        let said = cleanup(&view, cx, |v, cx| {
            let planned = v.state(cx).unwrap().planned.clone().unwrap();
            let (id, about) = v.plan_entry(&planned, 0);
            assert_eq!(id, &ChoiceId::Picked(mine));
            vec![v.name_of(&planned, id), about]
        });
        assert_eq!(said, ["mine", "Recycle Bin  ·  50.0 MiB"]);
        let all = [said, totals(&view, cx), vec![row(&view, "mine", cx)]].concat();
        for text in all {
            assert!(!text.to_lowercase().contains("cache"), "{text}");
        }
    }

    #[gpui::test]
    fn run_button_is_in_sight_at_720_by_480(cx: &mut TestAppContext) {
        let fake = fake();
        fake.set_running(&["chrome.exe"]);
        let (view, mut cx) = open_cleanup(&fake, cx);
        let cx = &mut cx;
        tick(&view, "Old installers", &fake, cx);
        // The row that says the most about itself.
        tick(&view, "Chrome", &fake, cx);
        for (width, height) in [(720., 480.), (959., 480.), (960., 480.), (1360., 860.)] {
            cx.simulate_resize(gpui::size(px(width), px(height)));
            cx.run_until_parked();
            for what in ["review", "figure", "select-safe", "level-2", "ticked-0"] {
                let bounds = cx.debug_bounds(what).expect("not there");
                assert!(
                    bounds.bottom() <= px(height),
                    "{what} at {width}: {bounds:?}"
                );
                assert!(bounds.right() <= px(width), "{what} at {width}: {bounds:?}");
            }
            let table = cx.debug_bounds("table").expect("no table");
            assert!(table.size.height >= px(64.), "{width}: {table:?}");
        }
    }

    #[gpui::test]
    fn every_column_fits_beside_the_plan(cx: &mut TestAppContext) {
        let fake = fake();
        let (_view, mut cx) = open_cleanup(&fake, cx);
        let cx = &mut cx;
        let columns: f32 = COLUMNS.iter().map(|c| c.2).sum();
        for width in [720., 959., 960., 1000., 1110., 1130., 1200., 1360.] {
            cx.simulate_resize(gpui::size(px(width), px(860.)));
            cx.run_until_parked();
            let table = cx.debug_bounds("table").expect("no table");
            assert!(table.size.width >= px(columns), "{width}: {table:?}");
        }
    }

    #[gpui::test]
    fn what_is_opened_comes_into_view(cx: &mut TestAppContext) {
        let fake = fake();
        let (view, mut cx) = open_cleanup(&fake, cx);
        let cx = &mut cx;
        let at = cleanup(&view, cx, |v, cx| {
            let d = v.table.read(cx).delegate();
            let is_it = |r: &Row| matches!(r, Row::Finding(_)) && d.can_open(*r);
            d.rows.iter().rposition(is_it).unwrap()
        });
        let seen = |cx: &VisualTestContext| {
            cleanup(&view, cx, |v, cx| {
                v.table.read(cx).visible_range().rows().clone()
            })
        };
        cx.simulate_resize(gpui::size(px(900.), px(400.)));
        cx.run_until_parked();
        assert!(seen(cx).end < at, "the window is too large");
        // The arrow keys scroll no further than they have to.
        let is_there = |v: &CleanupView, cx: &App| v.table.read(cx).selected_row() == Some(at);
        while !cleanup(&view, cx, is_there) {
            cx.simulate_keystrokes("down");
            cx.run_until_parked();
        }
        cx.simulate_keystrokes("right");
        cx.run_until_parked();
        let seen = seen(cx);
        assert!(seen.contains(&at) && seen.contains(&(at + 1)), "{seen:?}");
    }

    #[gpui::test]
    fn a_new_scan_forgets_the_choices(cx: &mut TestAppContext) {
        let fake = fake();
        let (view, mut cx) = open_cleanup(&fake, cx);
        let cx = &mut cx;
        tick(&view, "npm", &fake, cx);
        let (session, scanned) =
            view.read_with(cx, |v, _| (v.session().clone(), v.scanned().clone()));
        // What was found for the old Scan comes too late.
        session.update(cx, |s, cx| {
            s.refresh_context(&scanned, cx);
            s.scan("C:\\", cx);
        });
        fake.run_jobs(cx);
        session.read_with(cx, |s, _| {
            assert_eq!(s.chosen_count("C:\\"), 0);
            assert!(s.cleanup("C:\\").is_none_or(|c| c.planned.is_none()));
        });
    }

    /// Clicks the tick box of the row with this name.
    fn click_box(view: &Entity<VolumeView>, name: &str, fake: &Fake, cx: &mut VisualTestContext) {
        let at = cleanup(view, cx, |v, cx| {
            let d = v.table.read(cx).delegate();
            let named = |r: &Row| d.name(*r).is_some_and(|n| n.starts_with(name));
            d.rows.iter().position(named).expect("not in this tab")
        });
        cx.run_until_parked();
        let selector: &'static str = format!("tick-{at}").leak();
        click(selector, fake, cx);
    }

    fn ticked_names(view: &Entity<VolumeView>, cx: &VisualTestContext) -> Vec<String> {
        let is_entry = |r: &String| r.starts_with("[x]") && r.contains(" | ");
        let ticked = rows(view, cx).into_iter().filter(is_entry);
        let entries = ticked.filter(|r| r.matches(" | ").count() > 1);
        entries
            .map(|r| r[4..].split(" |").next().unwrap().into())
            .collect()
    }

    /// Fifteen Safe Categories from four groups, a Custom Rule that its user
    /// calls Safe, and one to review.
    fn many_with_a_rule(cx: &mut TestAppContext) -> (Fake, Entity<VolumeView>, VisualTestContext) {
        let fake = Fake::with(&["C:\\"]);
        fake.set_tree(many);
        fake.set_config(
            "[[rule]]\nname = \"My p\"\nrisk = \"safe\"\npaths = ['C:\\p\\package.json']\n",
        );
        let (view, cx) = open_cleanup(&fake, cx);
        (fake, view, cx)
    }

    #[gpui::test]
    fn a_group_ticks_only_safe_things(cx: &mut TestAppContext) {
        let (fake, view, mut cx) = many_with_a_rule(cx);
        let cx = &mut cx;
        cx.simulate_resize(gpui::size(px(1360.), px(2400.)));
        assert!(ticked_names(&view, cx).is_empty());
        click_box(&view, "Graphics", &fake, cx);
        let graphics = ["NVIDIA shader cache", "DirectX shader cache"];
        assert_eq!(ticked_names(&view, cx), graphics);
        assert!(row(&view, "Graphics", cx).starts_with("[x]"));
        // Partly, and then all of it again.
        click_box(&view, "DirectX", &fake, cx);
        assert!(row(&view, "Graphics", cx).starts_with("[-]"));
        assert_eq!(ticked_names(&view, cx), graphics[..1]);
        click_box(&view, "Graphics", &fake, cx);
        assert_eq!(ticked_names(&view, cx), graphics);
        click_box(&view, "Graphics", &fake, cx);
        assert!(ticked_names(&view, cx).is_empty());
        assert!(row(&view, "Graphics", cx).starts_with("[ ]"));
        // All groups together tick what "Select all Safe" does, and no more:
        // not the user's own rule, whatever they call it (R39).
        for name in ["Graphics", "Developer", "Browsers", "Windows"] {
            click_box(&view, name, &fake, cx);
        }
        let ticked = ticked_names(&view, cx);
        assert_eq!(ticked.len(), 15, "{ticked:?}");
        assert!(row(&view, "My p", cx).starts_with("[ ]"));
        assert!(row(&view, "Custom Rules", cx).starts_with("Custom Rules"));
        assert!(row(&view, "Old installers", cx).starts_with("[ ]"));
        assert!(row(&view, "Component store", cx).starts_with("[ ]"));
        for name in ["Graphics", "Developer", "Browsers", "Windows"] {
            click_box(&view, name, &fake, cx);
        }
        assert!(ticked_names(&view, cx).is_empty());
        click("select-safe", &fake, cx);
        assert_eq!(ticked_names(&view, cx), ticked);
    }

    #[gpui::test]
    fn the_space_bar_ticks_a_group(cx: &mut TestAppContext) {
        let (fake, view, mut cx) = many_with_a_rule(cx);
        let cx = &mut cx;
        // From the first entry to its heading.
        cx.simulate_keystrokes("left space");
        fake.run_jobs(cx);
        assert!(row(&view, "Graphics", cx).starts_with("[x]"));
        assert_eq!(ticked_names(&view, cx).len(), 2);
        // Closing it is something else.
        cx.simulate_keystrokes("enter");
        assert_eq!(ticked_names(&view, cx).len(), 0);
        assert_eq!(totals(&view, cx)[0], "Freed at once: 307.0 MiB");
        cx.simulate_keystrokes("space");
        fake.run_jobs(cx);
        assert!(row(&view, "Graphics", cx).starts_with("[ ]"));
    }

    #[gpui::test]
    fn review_and_expert_have_no_group_tick(cx: &mut TestAppContext) {
        let fake = Fake::with(&["C:\\"]);
        fake.set_tree(many);
        fake.set_settings(|| {
            let mut s = Settings::new(facts(), Ok(RevertStore::default()));
            let one = s.states[0].clone();
            for i in 0..12 {
                let id = TunableId::VirtualDisk(i.to_string());
                s.states.push(TunableState { id, ..one.clone() });
            }
            s
        });
        let (view, mut cx) = open_cleanup(&fake, cx);
        let cx = &mut cx;
        cx.simulate_resize(gpui::size(px(1360.), px(2400.)));
        let scanned = view.read_with(cx, |v, _| v.scanned().clone());
        let tree = &scanned.result.tree;
        let (mut files, mut left) = (Vec::new(), vec![tree.root()]);
        while let Some(node) = left.pop() {
            left.extend(tree.children(node));
            if tree.kind(node) == space_hunter_core::tree::NodeKind::File {
                files.push(node);
            }
        }
        files.truncate(13);
        assert_eq!(files.len(), 13);
        for node in files {
            view.update(cx, |v, cx| v.pick(node, cx));
        }
        fake.run_jobs(cx);
        let chosen = |cx: &VisualTestContext| {
            let session = view.read_with(cx, |v, _| v.session().clone());
            session.read_with(cx, |s, _| s.chosen_count("C:\\"))
        };
        let before = chosen(cx);
        for (tab, risk) in [
            ("level-1", RiskLevel::Review),
            ("level-2", RiskLevel::Expert),
        ] {
            click(tab, &fake, cx);
            let headings = cleanup(&view, cx, |v, cx| {
                let d = v.table.read(cx).delegate();
                assert_eq!(d.tab, risk);
                let rows = d.rows.iter().copied().enumerate();
                let headings = rows.filter(|(_, r)| matches!(r, Row::Part(..)));
                headings.collect::<Vec<_>>()
            });
            assert_eq!(headings.len(), 2, "{risk:?}");
            for (at, heading) in headings {
                let ticked = cleanup(&view, cx, |v, cx| {
                    v.table.read(cx).delegate().ticked(heading, cx)
                });
                assert_eq!(ticked, None, "{heading:?}");
                let selector: &'static str = format!("tick-{at}").leak();
                assert!(cx.debug_bounds(selector).is_none(), "{heading:?}");
                // Nor in any other way.
                view.update(cx, |v, cx| {
                    v.cleanup().clone().update(cx, |v, cx| {
                        v.select(heading, cx);
                        v.tick(heading, cx);
                    });
                });
                cx.simulate_keystrokes("space");
                fake.run_jobs(cx);
                assert_eq!(chosen(cx), before, "{heading:?}");
            }
        }
    }

    #[gpui::test]
    fn what_is_ticked_out_of_sight_is_counted(cx: &mut TestAppContext) {
        let fake = fake();
        let (view, mut cx) = open_cleanup(&fake, cx);
        let cx = &mut cx;
        for name in ["npm", "Chrome", "Old installers", "Component store"] {
            tick(&view, name, &fake, cx);
        }
        for width in [1360., 720.] {
            cx.simulate_resize(gpui::size(px(width), px(860.)));
            for tab in ["level-0", "level-1", "level-2"] {
                click(tab, &fake, cx);
                cx.run_until_parked();
                for count in ["ticked-0", "ticked-1", "ticked-2"] {
                    let bounds = cx.debug_bounds(count).expect(count);
                    assert!(bounds.right() <= px(width), "{count}: {bounds:?}");
                }
                let counts = cleanup(&view, cx, |v, cx| {
                    let d = v.table.read(cx).delegate();
                    RISKS.map(|risk| d.count_ticked(&d.level(risk).entries, cx))
                });
                assert_eq!(counts, [2, 1, 1]);
            }
        }
    }

    #[gpui::test]
    fn tabs_work_with_the_keyboard(cx: &mut TestAppContext) {
        let fake = fake();
        let (view, mut cx) = open_cleanup(&fake, cx);
        let cx = &mut cx;
        let tab =
            |cx: &VisualTestContext| cleanup(&view, cx, |v, cx| v.table.read(cx).delegate().tab);
        let focus = |i: usize, cx: &mut VisualTestContext| {
            let handle = cleanup(&view, cx, |v, _| v.tabs[i].clone());
            cx.update(|window, cx| handle.focus(window, cx));
        };
        focus(0, cx);
        cx.simulate_keystrokes("right");
        assert_eq!(tab(cx), RiskLevel::Review);
        cx.simulate_keystrokes("right right");
        assert_eq!(tab(cx), RiskLevel::Expert);
        cx.simulate_keystrokes("left");
        assert_eq!(tab(cx), RiskLevel::Review);
        focus(0, cx);
        cx.simulate_keystrokes("enter");
        cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("enter").unwrap(),
        });
        assert_eq!(tab(cx), RiskLevel::Safe);
        let session = view.read_with(cx, |v, _| v.session().clone());
        assert_eq!(session.read_with(cx, |s, _| s.chosen_count("C:\\")), 0);
    }

    #[gpui::test]
    fn only_the_box_ticks(cx: &mut TestAppContext) {
        let fake = fake();
        let (view, mut cx) = open_cleanup(&fake, cx);
        let cx = &mut cx;
        cx.run_until_parked();
        let session = view.read_with(cx, |v, _| v.session().clone());
        let chosen = |cx: &VisualTestContext| session.read_with(cx, |s, _| s.chosen_count("C:\\"));
        // "My stuff", whose protected items were left out.
        let tick = cx.debug_bounds("tick-0").expect("no tick box");
        let name = gpui::point(tick.right() + px(60.), tick.top());
        let about = gpui::point(tick.right() + px(60.), tick.bottom() + px(8.));
        for place in [name, about] {
            cx.simulate_click(place, Modifiers::default());
            fake.run_jobs(cx);
            assert_eq!(chosen(cx), 0);
        }
        click("cleanup-arrow-0", &fake, cx);
        cx.simulate_keystrokes("enter enter");
        assert_eq!(chosen(cx), 0);
        // What is protected has no box, and the space bar does nothing.
        let at = cleanup(&view, cx, |v, cx| {
            let d = v.table.read(cx).delegate();
            let is_it = |r: &Row| matches!(r, Row::Protected(_));
            let at = d.rows.iter().position(is_it).expect("nothing left out");
            assert_eq!(d.ticked(d.rows[at], cx), None);
            at
        });
        cx.simulate_resize(gpui::size(px(1360.), px(1600.)));
        cx.run_until_parked();
        let selector: &'static str = format!("tick-{at}").leak();
        assert!(cx.debug_bounds(selector).is_none());
        view.update(cx, |v, cx| {
            v.cleanup().clone().update(cx, |v, cx| {
                let row = v.table.read(cx).delegate().rows[at];
                v.select(row, cx);
            });
        });
        cx.simulate_keystrokes("space");
        fake.run_jobs(cx);
        assert_eq!(chosen(cx), 0);
    }

    #[gpui::test]
    fn a_setting_shows_now_and_afterwards(cx: &mut TestAppContext) {
        let fake = fake();
        fake.set_settings(|| Settings::new(facts(), Ok(RevertStore::default())));
        let (view, mut cx) = open_cleanup(&fake, cx);
        let cx = &mut cx;
        let select = |name: &str, cx: &mut VisualTestContext| {
            let at = rows(&view, cx).iter().position(|r| r.contains(name));
            view.update(cx, |v, cx| {
                let cleanup = v.cleanup().clone();
                cleanup.update(cx, |v, cx| v.select_row(at.unwrap(), cx));
            });
            cx.run_until_parked();
        };
        select("System Restore", cx);
        let now = cx.debug_bounds("setting-now").expect("no value");
        let after = cx.debug_bounds("setting-afterwards").expect("no choice");
        assert!(now.right() < after.left() && now.top() == after.top());
        // None of its values stands out.
        select("Recycle Bin limit", cx);
        assert!(cx.debug_bounds("setting-now").is_some());
        assert!(cx.debug_bounds("setting-afterwards").is_none());
    }

    #[gpui::test]
    fn the_plan_says_what_happens_to_how_much(cx: &mut TestAppContext) {
        let fake = fake();
        let (view, mut cx) = open_cleanup(&fake, cx);
        let cx = &mut cx;
        for name in ["npm", "Chrome", "Old installers", "Component store"] {
            tick(&view, name, &fake, cx);
        }
        let windows = find(&view, "Windows", cx);
        view.update(cx, |v, cx| v.pick(windows, cx));
        fake.run_jobs(cx);
        let says = cleanup(&view, cx, |v, cx| {
            let planned = v.state(cx).unwrap().planned.clone().unwrap();
            let lines = amounts(&planned).into_iter();
            lines.map(|(a, b)| format!("{a}: {b}")).collect::<Vec<_>>()
        });
        let expected = [
            "Deleted for good: 2  ·  60.0 MiB",
            "Runs a Windows tool: 1  ·  Unknown",
            "Recycle Bin: 1  ·  40.0 MiB",
            "Changes a Windows setting: None",
            "Can't be cleaned: 1",
        ];
        assert_eq!(says, expected);
        // All of it, with the reason, is one click away.
        cx.run_until_parked();
        assert!(cx.debug_bounds("take-out-0").is_none());
        click("plan-all", &fake, cx);
        cx.run_until_parked();
        assert!(cx.debug_bounds("take-out-4").is_some());
        click("plan-all", &fake, cx);
        cx.run_until_parked();
        assert!(cx.debug_bounds("take-out-0").is_none());
    }

    /// Many files picked by hand, which stand above the only Finding of
    /// their Risk Level, and settings.
    fn with_many_picked(cx: &mut TestAppContext) -> (Fake, Entity<VolumeView>, VisualTestContext) {
        let fake = Fake::with(&["C:\\"]);
        fake.set_tree(|root| {
            const DOWNLOAD: (&str, u64) = (r"Users\me\Downloads\setup.exe", 1);
            const PICKED: [&str; 14] = [
                r"p\a", r"p\b", r"p\c", r"p\d", r"p\e", r"p\f", r"p\g", r"p\h", r"p\i", r"p\j",
                r"p\k", r"p\l", r"p\m", r"p\n",
            ];
            let mut files: Vec<_> = PICKED.iter().map(|p| (*p, 50)).collect();
            files.push(DOWNLOAD);
            files.extend([
                (r"Users\me\AppData\Local\npm-cache\c", 20),
                (r"Users\me\AppData\Local\pip\Cache\c", 21),
            ]);
            crate::session::testing::tree_of_files(root, &files)
        });
        fake.set_settings(|| Settings::new(facts(), Ok(RevertStore::default())));
        let (view, mut cx) = open_cleanup(&fake, cx);
        let picked: Vec<NodeId> = view.read_with(&cx, |v, _| {
            let tree = &v.scanned().result.tree;
            let name = |n: NodeId| name(tree, n);
            let folder = tree.children(tree.root()).find(|&n| name(n) == "p");
            tree.children(folder.unwrap()).collect()
        });
        assert_eq!(picked.len(), 14);
        for node in picked {
            view.update(&mut cx, |v, cx| v.pick(node, cx));
        }
        fake.run_jobs(&mut cx);
        cx.simulate_resize(gpui::size(px(1000.), px(700.)));
        cx.run_until_parked();
        (fake, view, cx)
    }

    /// Whether all of the selected row's tick box can be seen.
    fn selected_is_drawn(view: &Entity<VolumeView>, cx: &mut VisualTestContext) -> bool {
        cx.run_until_parked();
        let at = cleanup(view, cx, |v, cx| {
            let d = v.table.read(cx).delegate();
            d.rows.iter().position(|r| Some(*r) == v.selected)
        });
        let selector: &'static str = format!("tick-{}", at.expect("none selected")).leak();
        let table = cx.debug_bounds("table").expect("no table");
        let tick = cx.debug_bounds(selector);
        tick.is_some_and(|t| t.top() >= table.top() + HEAD_ROW && t.bottom() <= table.bottom())
    }

    fn chosen(view: &Entity<VolumeView>, cx: &VisualTestContext) -> usize {
        let session = view.read_with(cx, |v, _| v.session().clone());
        session.read_with(cx, |s, _| s.chosen_count("C:\\"))
    }

    #[gpui::test]
    fn the_selected_row_is_in_sight_in_each_tab(cx: &mut TestAppContext) {
        let (fake, view, mut cx) = with_many_picked(cx);
        let cx = &mut cx;
        for tab in ["level-1", "level-2", "level-0", "level-1"] {
            click(tab, &fake, cx);
            assert!(selected_is_drawn(&view, cx), "{tab}");
            let heading = cleanup(&view, cx, |v, _| matches!(v.selected, Some(Row::Part(..))));
            assert!(!heading, "{tab}");
        }
    }

    #[gpui::test]
    fn the_space_bar_ticks_nothing_out_of_sight(cx: &mut TestAppContext) {
        let (fake, view, mut cx) = with_many_picked(cx);
        let cx = &mut cx;
        click("level-1", &fake, cx);
        let before = chosen(&view, cx);
        let select = |name: &str, cx: &mut VisualTestContext| {
            let at = rows(&view, cx).iter().position(|r| r.contains(name));
            view.update_in(cx, |v, window, cx| {
                v.cleanup().clone().update(cx, |v, cx| {
                    v.select_row(at.unwrap(), cx);
                    v.focus(window, cx);
                });
            });
            assert!(selected_is_drawn(&view, cx), "{name}");
        };
        let space = |cx: &mut VisualTestContext| {
            cx.simulate_keystrokes("space");
            fake.run_jobs(cx);
        };
        // With the wheel, from the end of the list to its start.
        select("Old installers", cx);
        let table = cx.debug_bounds("table").unwrap();
        cx.simulate_event(gpui::ScrollEvent {
            position: table.center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(5000.))),
            ..Default::default()
        });
        assert!(!selected_is_drawn(&view, cx));
        space(cx);
        assert_eq!(chosen(&view, cx), before);
        // It only came into sight. Now it is clear what is ticked.
        assert!(selected_is_drawn(&view, cx));
        space(cx);
        assert_eq!(chosen(&view, cx), before + 1);
        assert!(selected_is_drawn(&view, cx));
        space(cx);
        assert_eq!(chosen(&view, cx), before);
        // In a window that has become lower.
        cx.simulate_resize(gpui::size(px(1000.), px(1000.)));
        click("level-2", &fake, cx);
        select("Recycle Bin limit", cx);
        select("System Restore", cx);
        cx.simulate_resize(gpui::size(px(1000.), px(500.)));
        assert!(!selected_is_drawn(&view, cx), "the window is too large");
        space(cx);
        assert_eq!(chosen(&view, cx), before);
        assert!(selected_is_drawn(&view, cx));
        space(cx);
        assert_eq!(chosen(&view, cx), before + 1);
    }

    /// What was selected is gone, and nobody has seen yet what is now.
    #[gpui::test]
    fn the_space_bar_waits_until_the_selection_is_drawn(cx: &mut TestAppContext) {
        let (fake, view, mut cx) = with_many_picked(cx);
        let cx = &mut cx;
        click("level-1", &fake, cx);
        let before = chosen(&view, cx);
        view.update(cx, |v, cx| {
            v.cleanup().clone().update(cx, |v, cx| {
                v.show(RiskLevel::Safe, cx);
                v.tick_selected(cx);
            });
        });
        fake.run_jobs(cx);
        assert_eq!(chosen(&view, cx), before);
    }

    /// While it looks again, no row is in sight.
    #[gpui::test]
    fn the_space_bar_does_nothing_while_looking(cx: &mut TestAppContext) {
        let (fake, view, mut cx) = with_many_picked(cx);
        let cx = &mut cx;
        // One that no rule found is still an entry of the plan meanwhile.
        click("level-1", &fake, cx);
        view.update_in(cx, |v, window, cx| {
            v.cleanup().clone().update(cx, |v, cx| {
                let rows = &v.table.read(cx).delegate().rows;
                let picked = rows.iter().find(|r| matches!(r, Row::Picked(_)));
                v.select(*picked.expect("nothing is picked"), cx);
                v.focus(window, cx);
            });
        });
        let before = chosen(&view, cx);
        assert!(selected_is_drawn(&view, cx));
        view.update(cx, |v, cx| {
            v.session().update(cx, |s, cx| s.load_config(cx));
        });
        fake.run_one(cx);
        assert!(cx.debug_bounds("row-0").is_none(), "rows are drawn");
        cx.simulate_keystrokes("space");
        assert_eq!(chosen(&view, cx), before);
        fake.run_jobs(cx);
        assert_eq!(chosen(&view, cx), before);
    }

    #[gpui::test]
    fn escape_lets_go_of_the_selected_row(cx: &mut TestAppContext) {
        let (fake, view, mut cx) = with_many_picked(cx);
        let cx = &mut cx;
        let before = chosen(&view, cx);
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(cleanup(&view, cx, |v, _| v.selected.is_none()));
        for key in ["space", "enter", "delete", "right", "left"] {
            cx.simulate_keystrokes(key);
            fake.run_jobs(cx);
            assert_eq!(chosen(&view, cx), before, "{key}");
        }
        cx.simulate_keystrokes("down");
        cx.run_until_parked();
        assert!(cleanup(&view, cx, |v, _| v.selected.is_some()));
        cx.simulate_keystrokes("space");
        fake.run_jobs(cx);
        assert_ne!(chosen(&view, cx), before);
    }

    /// Ticks something of each kind, so that there is as much to say as
    /// there can be.
    fn tick_all_kinds(view: &Entity<VolumeView>, fake: &Fake, cx: &mut VisualTestContext) {
        for name in ["npm", "Old installers", "Component store", "Hibernation"] {
            tick(view, name, fake, cx);
        }
    }

    /// How many rows can be seen from top to bottom.
    fn whole_rows(view: &Entity<VolumeView>, cx: &mut VisualTestContext) -> usize {
        cx.run_until_parked();
        let (rows, head) = cleanup(view, cx, |v, cx| {
            let d = v.table.read(cx).delegate();
            let head = if d.row_height == LOW_ROW {
                LOW_HEAD_ROW
            } else {
                HEAD_ROW
            };
            (d.rows.len(), head)
        });
        let table = cx.debug_bounds("table").expect("no table");
        let mut whole = 0;
        for at in 0..rows {
            let selector: &'static str = format!("row-{at}").leak();
            let row = cx.debug_bounds(selector);
            let is_whole = row.is_some_and(|row| {
                row.top() >= table.top() + head - px(1.) && row.bottom() <= table.bottom() + px(1.)
            });
            whole += usize::from(is_whole);
        }
        whole
    }

    const SIZES: [(f32, f32); 5] = [
        (720., 480.),
        (720., 560.),
        (1000., 700.),
        (1200., 700.),
        (1360., 860.),
    ];

    #[gpui::test]
    fn two_rows_are_in_sight_in_every_window(cx: &mut TestAppContext) {
        let (fake, view, mut cx) = with_many_picked(cx);
        let cx = &mut cx;
        tick_all_kinds(&view, &fake, cx);
        for (width, height) in SIZES {
            cx.simulate_resize(gpui::size(px(width), px(height)));
            for tab in ["level-0", "level-1", "level-2"] {
                click(tab, &fake, cx);
                assert!(whole_rows(&view, cx) >= 2, "{tab} at {width}x{height}");
                // Also with what there is to say about each row.
                for _ in 0..8 {
                    cx.simulate_keystrokes("down");
                    let whole = whole_rows(&view, cx);
                    assert!(whole >= 2, "{tab} at {width}x{height}: {whole}");
                    assert!(selected_is_drawn(&view, cx), "{tab} at {width}x{height}");
                }
                let table = cx.debug_bounds("table").unwrap();
                let plan = cx.debug_bounds("plan").unwrap();
                assert!(plan.bottom() <= px(height), "{plan:?}");
                assert!(plan.left() >= table.right() || table.bottom() <= plan.top());
            }
        }
    }

    /// The red line, what is lost, and what the plan's figure leaves out.
    #[gpui::test]
    fn no_warning_or_figure_goes_for_want_of_room(cx: &mut TestAppContext) {
        let (fake, view, mut cx) = with_many_picked(cx);
        let cx = &mut cx;
        tick_all_kinds(&view, &fake, cx);
        let lines = [
            strings::FREED_AFTER_EMPTYING,
            strings::FREED_AFTER_RESTART,
            strings::NOT_KNOWN,
        ];
        let said = cleanup(&view, cx, |v, cx| {
            let planned = v.state(cx).unwrap().planned.clone().unwrap();
            super::totals(&planned)
        });
        for (width, height) in SIZES {
            cx.simulate_resize(gpui::size(px(width), px(height)));
            cx.run_until_parked();
            let plan = cx.debug_bounds("plan").unwrap();
            for (what, _) in &said {
                if !lines.contains(what) {
                    continue;
                }
                let line = cx.debug_bounds(what).expect(what);
                assert!(plan.contains(&line.origin), "{what} at {width}x{height}");
                assert!(line.bottom() <= plan.bottom(), "{what} at {width}x{height}");
                // Not in what scrolls.
                if let Some(figures) = cx.debug_bounds("plan-figures") {
                    assert!(line.bottom() <= figures.top(), "{what} at {width}x{height}");
                }
            }
            let at = rows(&view, cx)
                .iter()
                .position(|r| r.contains("Hibernation"));
            view.update(cx, |v, cx| {
                v.cleanup()
                    .clone()
                    .update(cx, |v, cx| v.select_row(at.unwrap(), cx));
            });
            cx.run_until_parked();
            assert!(cx.debug_bounds("about-level").is_some());
            let lost = cx.debug_bounds("lost").expect("no loss");
            let details = cx.debug_bounds("cleanup-details").unwrap();
            assert!(
                lost.bottom() <= details.bottom(),
                "{width}x{height}: {lost:?} {details:?}"
            );
            assert!(lost.bottom() <= cx.debug_bounds("setting-now").unwrap().top());
        }
        assert!(said.len() >= 3, "{said:?}");
    }

    #[gpui::test]
    fn unknown_sizes_are_said_with_the_known_ones(cx: &mut TestAppContext) {
        let fake = fake();
        fake.set_settings(|| {
            let mut s = Settings::new(facts(), Ok(RevertStore::default()));
            let known = s
                .states
                .iter()
                .find(|s| s.name.contains("Hibernation"))
                .unwrap();
            let mut other = known.clone();
            other.id = TunableId::VirtualDisk("x".into());
            other.name = "Of no known size".into();
            other.choices.iter_mut().for_each(|c| c.gain = None);
            s.states.push(other);
            s
        });
        let (view, mut cx) = open_cleanup(&fake, cx);
        let cx = &mut cx;
        for name in ["Hibernation", "Of no known size"] {
            tick(&view, name, &fake, cx);
        }
        let says = cleanup(&view, cx, |v, cx| {
            let planned = v.state(cx).unwrap().planned.clone().unwrap();
            amounts(&planned)
        });
        let settings = says
            .iter()
            .find(|s| s.0 == strings::CHANGES_SETTING)
            .unwrap();
        assert!(settings.1.starts_with("2  ·  "), "{says:?}");
        assert!(settings.1.ends_with(" + 1 unknown"), "{says:?}");
    }

    /// With little room, what the row says is not said again.
    #[gpui::test]
    fn details_are_there_when_they_say_more(cx: &mut TestAppContext) {
        let fake = fake();
        fake.set_settings(|| Settings::new(facts(), Ok(RevertStore::default())));
        fake.set_running(&["chrome.exe"]);
        let (view, mut cx) = open_cleanup(&fake, cx);
        let cx = &mut cx;
        let details = |name: &str, cx: &mut VisualTestContext| {
            let at = rows(&view, cx).iter().position(|r| r.contains(name));
            view.update(cx, |v, cx| {
                v.cleanup()
                    .clone()
                    .update(cx, |v, cx| v.select_row(at.unwrap(), cx));
            });
            cx.run_until_parked();
            cx.debug_bounds("cleanup-details").is_some()
        };
        let mine = find(&view, "mine", cx);
        cx.simulate_resize(gpui::size(px(940.), px(1000.)));
        assert!(!details("npm", cx));
        // Cut off.
        cx.simulate_resize(gpui::size(px(720.), px(480.)));
        assert!(details("npm", cx));
        cx.simulate_resize(gpui::size(px(940.), px(1000.)));
        tick(&view, "Chrome", &fake, cx);
        assert!(details("Chrome", cx), "the app is running");
        // That comes first where little of it is in sight.
        cx.simulate_resize(gpui::size(px(720.), px(480.)));
        assert!(details("Chrome", cx));
        let warning = cx.debug_bounds("warning").expect("no warning");
        let seen = cx.debug_bounds("cleanup-details").unwrap();
        assert!(
            warning.bottom() <= seen.bottom() && warning.top() >= seen.top(),
            "{warning:?} {seen:?}"
        );
        assert!(warning.bottom() <= cx.debug_bounds("about").unwrap().top());
        cx.simulate_resize(gpui::size(px(940.), px(1000.)));
        assert!(details("Hibernation", cx));
        // It can be deleted instead.
        view.update(cx, |v, cx| v.pick(mine, cx));
        fake.run_jobs(cx);
        assert!(details("mine", cx));
        // Refused.
        let windows = find(&view, "Windows", cx);
        view.update(cx, |v, cx| v.pick(windows, cx));
        fake.run_jobs(cx);
        assert!(details("C:\\Windows", cx));
        // With enough room they never go, so that the list stays as it is.
        cx.simulate_resize(gpui::size(px(1360.), px(860.)));
        assert!(details("npm", cx));
    }

    #[gpui::test]
    fn the_expert_tab_says_that_settings_are_missing(cx: &mut TestAppContext) {
        let fake = fake();
        fake.set_settings(|| Settings::new(facts(), Ok(RevertStore::default())));
        let (view, mut cx) = open_cleanup(&fake, cx);
        let cx = &mut cx;
        tick(&view, "Hibernation", &fake, cx);
        let says = |settings: Checked, cx: &mut VisualTestContext| {
            view.update(cx, |v, cx| {
                v.cleanup().clone().update(cx, |v, cx| {
                    v.table.update(cx, |t, _| {
                        let d = t.delegate_mut();
                        d.settings = settings;
                        d.list_rows();
                    });
                });
            });
            cleanup(&view, cx, |v, cx| {
                let d = v.table.read(cx).delegate();
                let missing = d.without_settings(RiskLevel::Expert);
                assert_eq!(d.without_settings(RiskLevel::Safe), None);
                // It is still in the plan.
                assert_eq!(d.ticked_in(RiskLevel::Expert, cx), 1);
                assert_eq!(d.ticked_in(RiskLevel::Safe, cx), 0);
                (missing, d.level_says(RiskLevel::Expert, cx))
            })
        };
        let done = cleanup(&view, cx, |v, cx| {
            v.table.read(cx).delegate().settings.clone()
        });
        for (settings, why) in [
            (Checked::Running, strings::CHECKING_SETTINGS),
            (Checked::Failed, strings::SETTINGS_FAILED),
        ] {
            let (missing, heard) = says(settings, cx);
            assert_eq!(missing, Some(why));
            assert!(heard.contains(why) && heard.contains("1 ticked"), "{heard}");
            assert!(!heard.contains("entr"), "{heard}");
        }
        let (missing, heard) = says(done, cx);
        assert_eq!(missing, None);
        assert!(heard.contains(", 1 ticked"), "{heard}");
    }
}
