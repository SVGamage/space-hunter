//! Choosing what to clean. Nothing in here deletes anything.

use std::cmp::Reverse;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, Entity, FocusHandle, Focusable, FontWeight, Hsla, IntoElement,
    Pixels, ScrollStrategy, SharedString, Stateful, WeakEntity, Window, div, px, relative,
    uniform_list,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::checkbox::Checkbox;
use gpui_component::table::{Column, DataTable, TableDelegate, TableEvent, TableState};
use gpui_component::{ActiveTheme, Disableable, FocusableExt, Icon, IconName, Sizable};
use space_hunter_core::cleanup::{
    Category, CategoryAction, ChoiceId, Disposal, Finding, PlanItem, PlanWarning, RiskLevel,
    Source, builtin_categories,
};
use space_hunter_core::tree::NodeId;
use space_hunter_core::tunable::{Blocked, Choice, TunableId, TunableState};
use space_hunter_core::view::format::{count, display_name, size};

use super::columns::{self, HasWidths, Widths, fitted};
use super::parts::{bottom_bar, button, figure_of, risk_dot, subheading, text};
use super::theme::{FIGURE, LOW_FIGURE, SMALL};
use super::tree_table::name;
use super::volume::{AddToPlan, Collapse, CopyPath, Expand, GoInto, GoUp, Tick};
use crate::session::{Checked, Cleanup, Found, Looking, Planned, Scanned, Session, stops};
use crate::strings;

/// Problems in the config file that are shown; the rest are counted.
const PROBLEMS: usize = 3;
const PLAN_ROW: Pixels = px(44.);
/// In windows narrower than this, and in low ones, the plan is a bar at the
/// bottom.
const PLAN_BESIDE_FROM: Pixels = px(960.);
/// A window lower than this is a low one. The button above the table goes
/// below it there.
const BUTTON_ABOVE_FROM: Pixels = px(560.);

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum Col {
    /// With the group next to it, and what there is to know below it.
    Name,
    What,
    Size,
    /// Not columns: the headings and the line below the name say them.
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
    (Col::What, strings::WHAT_HAPPENS, 176.),
    (Col::Size, strings::ESTIMATE, 100.),
];
/// Room for two lines.
const ROW: Pixels = px(48.);
const HEAD_ROW: Pixels = px(32.);

const RISKS: [RiskLevel; 3] = [RiskLevel::Safe, RiskLevel::Review, RiskLevel::Expert];

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum Row {
    Group(RiskLevel),
    /// A heading inside a long Risk Level: where its entries come from.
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
    /// Headings, Findings and settings with their rows shown.
    open: Vec<Row>,
    /// The other way round for parts: they start open, whenever they turn up.
    closed: Vec<Row>,
    /// The parts there are now.
    parts: Vec<Row>,
    rows: Vec<Row>,
    widths: Widths,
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
                let risk = self.risk(row)?;
                let part = self.part(row).map(|p| Row::Part(risk, p));
                Some(
                    part.filter(|p| self.parts.contains(p))
                        .unwrap_or(Row::Group(risk)),
                )
            }
            Row::Part(risk, _) => Some(Row::Group(risk)),
            Row::Group(_) => None,
        }
    }

    /// The part of a long Risk Level that an entry stands in.
    fn part(&self, row: Row) -> Option<&'static str> {
        match row {
            Row::NoSettings => Some(strings::WINDOWS_SETTINGS),
            _ => self.origin(row),
        }
    }

    /// The headings inside a Risk Level, the one that frees most first. None
    /// if it is short, or if there would be only one.
    fn split(&self, risk: RiskLevel, entries: &[Row]) -> Vec<Row> {
        if entries.len() <= MOST_TOGETHER {
            return Vec::new();
        }
        let mut parts: Vec<(&'static str, Option<u64>)> = Vec::new();
        for &row in entries {
            let Some(part) = self.part(row) else { continue };
            let bytes = self.estimate(row);
            match parts.iter_mut().find(|(p, _)| *p == part) {
                Some((_, sum)) => *sum = sum.map_or(bytes, |s| Some(s + bytes.unwrap_or(0))),
                None => parts.push((part, bytes)),
            }
        }
        if parts.len() < 2 {
            return Vec::new();
        }
        // The settings stay at the end, as they do without parts.
        parts.sort_by_key(|&(p, sum)| (p == strings::WINDOWS_SETTINGS, Reverse(sum)));
        parts.into_iter().map(|(p, _)| Row::Part(risk, p)).collect()
    }

    /// The entries that a heading is about.
    fn under(&self, heading: Row) -> Vec<Row> {
        match heading {
            Row::Group(risk) => self.entries(risk),
            Row::Part(risk, part) => {
                let mut rows = self.entries(risk);
                rows.retain(|&r| self.part(r) == Some(part));
                rows
            }
            _ => Vec::new(),
        }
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

    /// What stands under a heading: the largest first, and what has no size
    /// yet after it. Then the settings, in their own order.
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
            Row::Group(_)
            | Row::Part(..)
            | Row::Target(..)
            | Row::Protected(_)
            | Row::Choice(..)
            | Row::NoSettings => None,
        }
    }

    fn list_rows(&mut self) {
        let mut rows = Vec::new();
        let mut all_parts = Vec::new();
        for risk in RISKS {
            let entries = self.entries(risk);
            if entries.is_empty() {
                continue;
            }
            rows.push(Row::Group(risk));
            let parts = self.split(risk, &entries);
            all_parts.extend_from_slice(&parts);
            if !self.is_open(Row::Group(risk)) {
                continue;
            }
            if parts.is_empty() {
                self.list_entries(entries, &mut rows);
            }
            for part in parts {
                rows.push(part);
                if self.is_open(part) {
                    self.list_entries(self.under(part), &mut rows);
                }
            }
        }
        self.rows = rows;
        self.parts = all_parts;
    }

    /// Entries, each with its own rows if they are shown.
    fn list_entries(&self, entries: Vec<Row>, rows: &mut Vec<Row>) {
        for row in entries {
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
            Row::Group(_) | Row::Part(..) | Row::NoSettings => None,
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
            Row::Group(_) | Row::Part(..) => true,
            _ => false,
        }
    }

    /// `None` if there is nothing to tick.
    fn ticked(&self, row: Row, cx: &App) -> Option<Ticked> {
        let all = |on| if on { Ticked::All } else { Ticked::No };
        let basket = self.cleanup(cx).map(|c| &c.basket);
        match row {
            Row::Group(_) | Row::Part(..) | Row::Protected(_) | Row::NoSettings => None,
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

    fn name(&self, row: Row) -> Option<String> {
        let tree = &self.scanned.as_ref()?.result.tree;
        Some(match row {
            Row::Group(risk) => strings::risk(risk).into(),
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

    fn cell(&self, at: usize, col: Col, cx: &App) -> Option<String> {
        let row = *self.rows.get(at)?;
        if col == Col::Name {
            return self.name(row);
        }
        let (source, estimate, usual) = match row {
            Row::Group(_) | Row::Part(..) => return self.heading_cell(row, col),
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
            Row::Group(risk) | Row::Part(risk, _) => Some(risk),
            Row::Finding(i) | Row::Target(i, _) | Row::Protected(i) => Some(self.finding(i)?.risk),
            Row::Picked(_) | Row::Copies => Some(RiskLevel::Review),
            Row::Setting(_) | Row::Choice(..) | Row::NoSettings => Some(RiskLevel::Expert),
        }
    }

    /// The sum of what stands under a heading, and what it leaves out.
    fn heading_cell(&self, heading: Row, col: Col) -> Option<String> {
        let entries = self.under(heading);
        // What can't be changed frees nothing.
        let counts = |r: &Row| match *r {
            Row::Setting(i) => self.setting(i).is_some_and(|s| !s.choices.is_empty()),
            Row::NoSettings => false,
            _ => true,
        };
        let sizes = entries.into_iter().filter(counts).map(|r| self.estimate(r));
        let sizes: Vec<Option<u64>> = sizes.collect();
        let known: Vec<u64> = sizes.iter().copied().flatten().collect();
        let unknown = sizes.len() - known.len();
        match col {
            Col::Size if known.is_empty() && unknown > 0 => Some(strings::UNKNOWN.into()),
            Col::Size if known.is_empty() => None,
            Col::Size => Some(size(known.iter().sum())),
            Col::What => (unknown > 0 && !known.is_empty()).then(|| strings::plus_unknown(unknown)),
            Col::Name | Col::Risk | Col::Note => None,
        }
    }

    /// The line below a name, and whether it is about something in the way.
    fn below(&self, at: usize, cx: &App) -> Option<(String, bool)> {
        let row = *self.rows.get(at)?;
        if let Some(note) = self.cell(at, Col::Note, cx) {
            return Some((note, true));
        }
        let about = match row {
            Row::Group(_) | Row::Part(..) => {
                let entries = self.under(row);
                let is_entry = |r: &&Row| **r != Row::NoSettings;
                let ticked = |r: &&Row| !matches!(self.ticked(**r, cx), None | Some(Ticked::No));
                let of = entries.iter().filter(is_entry).count();
                let ticked = entries.iter().filter(ticked).count();
                match row {
                    Row::Group(risk) => strings::about_level(risk, of, ticked),
                    _ => strings::entries_ticked(of, ticked),
                }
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
        let is_heading = matches!(row, Row::Group(_) | Row::Part(..));
        let in_part = matches!(self.parent(row), Some(Row::Part(..)));
        let title = div()
            .min_w_0()
            .truncate()
            .when(is_heading, |title| title.font_weight(FontWeight::SEMIBOLD))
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
        let below = self.below(at, cx).map(|(line, in_the_way)| {
            div()
                .truncate()
                .text_size(SMALL)
                .text_color(if in_the_way { warning } else { muted })
                .child(line)
        });
        let label = div().flex_1().min_w_0().child(title).children(below);
        let indent = match row {
            Row::Group(_) => 0.,
            Row::Part(..) | Row::Finding(_) | Row::Setting(_) => 16.,
            Row::Picked(_) | Row::Copies | Row::NoSettings => 40.,
            Row::Target(..) | Row::Protected(_) | Row::Choice(..) => 64.,
        };
        let entry = match row {
            Row::Target(..) | Row::Protected(_) | Row::Choice(..) => self.parent(row),
            _ => Some(row),
        };
        let above = entry.and_then(|entry| self.parent(entry));
        let indent = indent
            + if matches!(above, Some(Row::Part(..))) {
                16.
            } else {
                0.
            };
        let cell = div().flex().items_center().gap_2().size_full();
        let mut cell = cell.pl(px(indent));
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
        if let Row::Group(risk) = row {
            cell = cell.child(risk_dot(risk, cx));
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
        Some(cell.child(label).into_any_element())
    }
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
        .role(gpui::Role::Label)
        .aria_value(format!("{what}: {value}"))
        .flex()
        .justify_between()
        .gap_2()
        .child(div().min_w_0().text_color(muted).child(what))
        .child(div().flex_none().child(value))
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
) -> Option<AnyElement> {
    let state = session.read(cx).cleanup(&scanned.volume.root)?;
    let chosen = state.basket.len();
    if chosen == 0 {
        return None;
    }
    let planned = state.planned.as_ref();
    let (muted, danger) = (cx.theme().muted_foreground, cx.theme().danger);
    let frees = planned.map(|p| {
        let frees = strings::frees_at_once(&size(p.summary.freed_now));
        text("plan-frees", frees).text_color(muted)
    });
    let blocked = planned.map(|p| p.blocked()).filter(|(n, _)| *n > 0);
    let blocked = blocked.map(|(n, bytes)| {
        text("plan-blocked", strings::blocked_items(n, bytes))
            .debug_selector(|| "plan-blocked".into())
            .text_color(danger)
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
    let review = button("plan-review", strings::REVIEW_AND_RUN)
        .disabled(planned.is_none_or(|p| p.built.items.is_empty()))
        .on_click(move |_, _, cx| to.update(cx, |s, cx| s.review(&of, cx)));
    let open = button("plan-open", strings::OPEN_PLAN)
        .ghost()
        .on_click(move |_, window, cx| open(window, cx));
    let bar = bottom_bar(cx)
        .debug_selector(|| "plan-bar".into())
        .child(says)
        .child(div().flex_none().flex().gap_2().child(open).child(review));
    Some(bar.into_any_element())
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
        columns::row(row, selected, self.focus.as_ref(), window, cx)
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
        let says = self.cell(row, COLUMNS[col].0, cx);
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
            .when(unknown, |cell| cell.text_color(cx.theme().muted_foreground))
            .children(says.map(|says| div().min_w_0().truncate().child(says)))
            .into_any_element()
    }

    fn cell_label(&self, row: usize, col: usize, cx: &App) -> Option<SharedString> {
        let label = self.cell(row, COLUMNS[col].0, cx)?;
        if COLUMNS[col].0 != Col::Name {
            return Some(label.into());
        }
        let at = *self.rows.get(row)?;
        let ticked = self.ticked(at, cx).map(|ticked| match ticked {
            Ticked::No => strings::NOT_TICKED.to_string(),
            Ticked::Some => strings::PARTLY_TICKED.into(),
            Ticked::All => strings::TICKED.into(),
        });
        let parts = [
            Some(label),
            ticked,
            self.cell(row, Col::Risk, cx),
            self.origin(at).map(str::to_string),
            self.below(row, cx).map(|below| below.0),
        ];
        let parts: Vec<String> = parts.into_iter().flatten().collect();
        Some(parts.join(", ").into())
    }

    fn loading(&self, _: &App) -> bool {
        matches!(self.looking, Looking::NotYet | Looking::Running)
    }
}

pub struct CleanupView {
    session: Entity<Session>,
    scanned: Arc<Scanned>,
    table: Entity<TableState<CleanupDelegate>>,
    selected: Option<Row>,
    /// A setting to select once the list is there.
    wanted: Option<TunableId>,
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
            open: RISKS.map(Row::Group).to_vec(),
            closed: Vec::new(),
            parts: Vec::new(),
            rows: Vec::new(),
            widths: Widths::new(COLUMNS.map(|c| c.2)),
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
            wanted: None,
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
        let at = (0..d.rows.len()).find(|&i| d.cell(i, Col::Name, cx).as_deref() == Some(name))?;
        Some((at, d.row_label(at, cx)?.to_string()))
    }

    #[cfg(test)]
    pub fn select_row(&mut self, at: usize, cx: &mut Context<Self>) {
        let row = self.table.read(cx).delegate().rows[at];
        self.select(row, cx);
    }

    #[cfg(test)]
    pub fn close_everything(&mut self, cx: &mut Context<Self>) {
        self.table.update(cx, |t, _| {
            let d = t.delegate_mut();
            let headings = d.parts.iter().copied().chain(RISKS.map(Row::Group));
            for heading in headings.collect::<Vec<_>>() {
                d.set_open(heading, false);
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
            for heading in above {
                t.delegate_mut().set_open(heading, true);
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
            let first = || rows.iter().position(|r| matches!(r, Row::Finding(_)));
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
            TableEvent::ColumnWidthsChanged(widths) => {
                let widths = widths.clone();
                table.update(cx, |t, _| t.delegate_mut().widths.dragged(&widths));
            }
            _ => {}
        }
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

    /// Ticks a row, or unticks it if all of it is ticked.
    fn tick(&mut self, row: Row, cx: &mut Context<Self>) {
        let delegate = self.table.read(cx).delegate();
        let Some(ticked) = delegate.ticked(row, cx) else {
            return;
        };
        let on = ticked != Ticked::All;
        let scanned = self.scanned.clone();
        match row {
            Row::Group(_) | Row::Part(..) | Row::Protected(_) | Row::NoSettings => {}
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
        let Some(row @ (Row::Group(_) | Row::Part(..) | Row::Finding(_) | Row::Setting(_))) =
            self.selected
        else {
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

    /// Once there is something to select.
    fn safe_button(&self, cx: &mut Context<Self>) -> Option<Button> {
        let looking = self.state(cx).map(|c| &c.looking);
        matches!(looking, Some(Looking::Done(_))).then(|| {
            let select = cx.listener(|this, _, _, cx| this.select_all_safe(cx));
            button("select-safe", strings::SELECT_ALL_SAFE).on_click(select)
        })
    }

    fn toolbar(&self, short: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let all = self.safe_button(cx).filter(|_| !short);
        let retry = cx.listener(|this, _, _, cx| this.open(cx));
        let danger = cx.theme().danger;
        let mut bar = div().flex().flex_col().gap_1();
        match self.state(cx).map(|c| &c.looking) {
            Some(Looking::Done(found)) => {
                bar = bar.children(all.map(|all| div().flex().child(all)));
                let problems = &found.setup.config.problems;
                let more = problems.len().saturating_sub(PROBLEMS);
                let shown = problems.iter().take(PROBLEMS).map(strings::config_problem);
                let shown = shown.chain((more > 0).then(|| strings::more_problems(more)));
                bar = bar.children(shown.enumerate().map(|(i, p)| {
                    let line = text(("problem", i), p).text_color(danger);
                    line.debug_selector(move || format!("problem-{i}"))
                }));
            }
            Some(Looking::Failed(why)) => {
                bar = bar
                    .child(text("find-failed", why.clone()).text_color(danger))
                    .child(
                        div()
                            .flex()
                            .child(button("find-again", strings::TRY_AGAIN).on_click(retry)),
                    );
            }
            Some(Looking::NotYet | Looking::Running) | None => {
                bar = bar.child(text("finding", strings::FINDING));
            }
        }
        bar
    }

    /// About the selected row: what it is, and what stands in its way.
    fn details(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut lines = div().flex().flex_col().gap_2();
        let delegate = self.table.read(cx).delegate();
        if self.selected == Some(Row::NoSettings) && matches!(delegate.settings, Checked::Failed) {
            let again = cx.listener(|this, _, _, cx| {
                this.session
                    .update(cx, |s, cx| s.read_settings(&this.scanned, cx));
            });
            let again = button("settings-again", strings::TRY_AGAIN).on_click(again);
            return lines.child(div().flex().child(again));
        }
        let Some(id) = self.selected.and_then(|row| delegate.choice(row)) else {
            return lines;
        };
        if let Some(Row::Setting(i) | Row::Choice(i, _)) = self.selected {
            lines = self.setting_details(lines, i, cx);
        }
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
        if !about.is_empty() {
            lines = lines.child(text("about", about).text_color(muted));
        }
        let Some(planned) = self.state(cx).and_then(|c| c.planned.clone()) else {
            return lines;
        };
        if let Some(why) = planned.refused(&id) {
            return lines.child(text("refused", strings::refused(why)));
        }
        let Some((i, item)) = planned.item(&id) else {
            return lines;
        };
        for (n, warning) in planned.warnings(i).enumerate() {
            let line = text(("warning", n), strings::warning(warning));
            let line = div().flex().items_center().gap_2().child(line);
            lines = lines.child(self.answers(&id, warning, line, cx));
        }
        lines.children(self.switch(id, item, cx))
    }

    /// What a setting is, what is lost, and the way back.
    fn setting_details(&self, mut lines: Div, i: usize, cx: &mut Context<Self>) -> Div {
        let delegate = self.table.read(cx).delegate();
        let Checked::Done(settings) = &delegate.settings else {
            return lines;
        };
        let settings = settings.clone();
        let Some(s) = settings.states.get(i) else {
            return lines;
        };
        let muted = cx.theme().muted_foreground;
        lines = lines.child(text("about-setting", s.description.clone()).text_color(muted));
        // In full: the columns cut them off.
        if let Some(now) = &s.current {
            lines = lines.child(text("now", strings::is_now(now)));
        }
        if let Some(why) = &s.blocked {
            lines = lines.child(text("blocked", strings::blocked(why)));
        }
        let chosen = self.state(cx).and_then(|c| c.basket.tunable_choice(&s.id));
        let shown = match self.selected {
            Some(Row::Choice(_, c)) => Some(c),
            _ => chosen.or(s.recommended),
        };
        if let Some(choice) = shown.and_then(|c| s.choices.get(c)) {
            lines = lines.child(text("becomes", strings::becomes(choice)));
            lines = lines.child(text("reversible", strings::reversible(s.reversible)));
        }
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
        cx: &mut Context<Self>,
    ) -> gpui::Div {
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
                line.child(button("check-again", strings::CHECK_AGAIN).on_click(check))
                    .child(button("clean-anyway", strings::CLEAN_ANYWAY).on_click(anyway))
            }
            PlanWarning::NeedsElevation { .. } => line.child(self.restart_button(cx)),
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

    /// The Cleanup Plan at the right, or as a bar at the bottom. Either way
    /// its button is in sight.
    fn plan_panel(&self, low: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let (muted, border, danger) = (theme.muted_foreground, theme.border, theme.danger);
        let panel = div()
            .debug_selector(|| "plan".into())
            .flex_none()
            .flex()
            .border_color(border);
        let panel = if low {
            bottom_bar(cx).debug_selector(|| "plan".into())
        } else {
            let title = subheading("plan-title", strings::CLEANUP_PLAN);
            panel
                .w(px(300.))
                .h_full()
                .flex_col()
                .gap_3()
                .pl_4()
                .border_l_1()
                .child(title)
        };
        let Some(state) = self.state(cx).filter(|c| !c.basket.is_empty()) else {
            return panel.child(text("plan-empty", strings::PLAN_EMPTY).text_color(muted));
        };
        let Some(planned) = state.planned.clone() else {
            return panel.child(text("plan-waits", strings::PLAN_WAITS).text_color(muted));
        };
        let blocked = match planned.blocked() {
            (0, _) => None,
            (n, bytes) => {
                Some(text("blocked", strings::blocked_items(n, bytes)).text_color(danger))
            }
        };
        let review = cx.listener(|this, _, _, cx| {
            this.session.update(cx, |s, cx| s.review(&this.scanned, cx));
        });
        let review = button("review", strings::REVIEW_AND_RUN)
            .primary()
            .disabled(planned.built.items.is_empty())
            .on_click(review);
        let figure = total_figure(&planned, if low { LOW_FIGURE } else { FIGURE }, cx);
        let lines = total_lines(&planned, muted);
        if low {
            let lines = lines.flex_row().flex_wrap().gap_x_4();
            let lines = div().flex_1().min_w_0().child(lines).children(blocked);
            return panel
                .child(figure.flex_none())
                .child(lines)
                .child(review.flex_none());
        }
        let (this, plan) = (cx.weak_entity(), planned.clone());
        let entries = planned.built.items.len() + planned.built.refused.len();
        let list = uniform_list("plan-items", entries, move |range, _, cx| {
            let view = this.upgrade();
            let rows = range.filter_map(|i| Some(view.as_ref()?.read(cx).plan_row(&plan, i, cx)));
            rows.collect::<Vec<_>>()
        });
        let (now, after) = free_space(self.session.read(cx), &self.scanned, &planned);
        let free = [(strings::FREE_NOW, now), (strings::FREE_AFTERWARDS, after)];
        let free = free.map(|(what, bytes)| total_line(what, size(bytes), muted));
        let free = div()
            .flex()
            .flex_col()
            .gap_1()
            .pt_2()
            .border_t_1()
            .border_color(border)
            .children(free);
        panel
            .child(figure)
            .child(lines)
            .child(free)
            .child(list.flex_1().min_h_0())
            .children(blocked)
            .child(review)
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
            return text("nothing-to-choose", strings::SCAN_TO_CLEAN_MORE)
                .track_focus(&self.page)
                .into_any_element();
        }
        let size = window.viewport_size();
        let short = size.height < BUTTON_ABOVE_FROM;
        let low = short || size.width < PLAN_BESIDE_FROM;
        let safe = self.safe_button(cx).filter(|_| short);
        let details = div()
            .id("cleanup-details")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .child(self.details(cx));
        // It must not push the button out of sight.
        let below = div()
            .flex_none()
            .flex()
            .gap_3()
            .max_h(relative(if low { 0.25 } else { 0.4 }))
            .when(!low, |below| below.min_h(px(72.)))
            .child(details)
            .children(safe.map(|safe| div().flex_none().child(safe)));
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
                if let Some(row) = this.selected {
                    this.tick(row, cx);
                }
            }))
            // They are for the entry selected in the tree, which is out of
            // sight.
            .on_action(|_: &AddToPlan, _, _| {})
            .on_action(|_: &CopyPath, _, _| {})
            .on_action(|_: &GoUp, _, _| {})
            .flex()
            .when(low, |page| page.flex_col())
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .when(!low, |left| left.h_full())
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(self.toolbar(short, cx))
                    .child(
                        div().flex_1().min_h_0().child(fitted(
                            &self.table,
                            DataTable::new(&self.table)
                                .bordered(false)
                                .with_size(gpui_component::Size::Size(ROW))
                                .header_row_height(HEAD_ROW)
                                .focus_ring(false)
                                .accessibility_label(strings::CLEANUP_TABLE),
                        )),
                    )
                    .child(below),
            )
            .child(self.plan_panel(low, cx))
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

    /// The rows as `[x] name | risk | size | what | note`.
    fn rows(view: &Entity<VolumeView>, cx: &VisualTestContext) -> Vec<String> {
        cleanup(view, cx, |v, cx| {
            let d = v.table.read(cx).delegate();
            let row = |i: usize| {
                let tick = match d.ticked(d.rows[i], cx) {
                    None => "",
                    Some(Ticked::No) => "[ ] ",
                    Some(Ticked::Some) => "[-] ",
                    Some(Ticked::All) => "[x] ",
                };
                let cols = [Col::Name, Col::Risk, Col::Size, Col::What, Col::Note];
                let cells = cols.into_iter().filter_map(|c| d.cell(i, c, cx));
                format!("{tick}{}", cells.collect::<Vec<_>>().join(" | "))
            };
            (0..d.rows.len()).map(row).collect()
        })
    }

    fn row(view: &Entity<VolumeView>, name: &str, cx: &VisualTestContext) -> String {
        let rows = rows(view, cx);
        let found = rows.iter().find(|r| r.contains(name));
        found
            .unwrap_or_else(|| panic!("no {name}: {rows:#?}"))
            .clone()
    }

    /// Ticks the row with this name, as with a click.
    fn tick(view: &Entity<VolumeView>, name: &str, fake: &Fake, cx: &mut VisualTestContext) {
        let at = rows(view, cx).iter().position(|r| r.contains(name));
        let at = at.unwrap_or_else(|| panic!("no {name}"));
        view.update(cx, |v, cx| {
            v.cleanup().clone().update(cx, |v, cx| {
                let row = v.table.read(cx).delegate().rows[at];
                v.select(row, cx);
                v.tick(row, cx);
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
        let headings = cleanup(&view, cx, |v, cx| {
            let rows = &v.table.read(cx).delegate().rows;
            let is_heading = |r: &Row| matches!(r, Row::Group(_));
            rows.iter().copied().filter(is_heading).collect::<Vec<_>>()
        });
        assert_eq!(headings, RISKS.map(Row::Group));
        // A closed one still says how many are ticked.
        tick(&view, "npm", &fake, cx);
        let safe = Row::Group(RiskLevel::Safe);
        view.update(cx, |v, cx| {
            v.cleanup().clone().update(cx, |v, cx| v.toggle(safe, cx));
        });
        let (selected, says) = cleanup(&view, cx, |v, cx| {
            let d = v.table.read(cx).delegate();
            (v.selected, d.below(0, cx).unwrap().0)
        });
        assert_eq!(selected, Some(safe));
        assert!(says.starts_with("5 entries, 1 ticked"), "{says}");
        let all = rows(&view, cx);
        assert!(all[1].starts_with("Review"), "{all:?}");
        cx.simulate_keystrokes("right");
        assert_eq!(rows(&view, cx).len(), 10);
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
                    d.cell(i, Col::Size, cx),
                    d.below(i, cx).map(|b| b.0),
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
        assert!(all[0].starts_with("Safe") && all[1].starts_with("Graphics"));
        assert!(all[2].contains("NVIDIA") && all[3].contains("DirectX"));
        assert!(all[4].starts_with("Developer") && all[5].contains("Terraform"));
        assert_eq!(at("npm cache"), at("Browsers") - 1);
        // Only the long level has them.
        assert!(all[at("Review") + 1].contains("Old installers"));
    }

    #[gpui::test]
    fn a_heading_can_be_closed_and_opened(cx: &mut TestAppContext) {
        let (fake, view, mut cx) = open_many(cx);
        let cx = &mut cx;
        let before = rows(&view, cx);
        click("cleanup-arrow-1", &fake, cx);
        assert_eq!(rows(&view, cx).len(), before.len() - 2);
        click("cleanup-arrow-1", &fake, cx);
        assert_eq!(rows(&view, cx), before);
        // With the keyboard: from an entry to its heading, and further up.
        let selected = |cx: &VisualTestContext| cleanup(&view, cx, |v, _| v.selected.unwrap());
        let graphics = Row::Part(RiskLevel::Safe, "Graphics");
        view.update(cx, |v, cx| {
            v.cleanup().clone().update(cx, |v, cx| {
                let first = v.table.read(cx).delegate().rows[2];
                v.select(first, cx);
            });
        });
        cx.simulate_keystrokes("left");
        assert_eq!(selected(cx), graphics);
        cx.simulate_keystrokes("left");
        assert_eq!(rows(&view, cx).len(), before.len() - 2);
        cx.simulate_keystrokes("left");
        assert_eq!(selected(cx), Row::Group(RiskLevel::Safe));
        cx.simulate_keystrokes("right right");
        assert_eq!(selected(cx), graphics);
        assert_eq!(rows(&view, cx), before);
    }

    #[gpui::test]
    fn closing_a_heading_keeps_the_ticks(cx: &mut TestAppContext) {
        let (fake, view, mut cx) = open_many(cx);
        let cx = &mut cx;
        tick(&view, "DirectX", &fake, cx);
        let before = totals(&view, cx);
        click("cleanup-arrow-1", &fake, cx);
        assert_eq!(totals(&view, cx), before);
        // It says what is ticked in it.
        assert_eq!(
            headings(&view, cx)[0],
            "Graphics | 307.0 MiB | 2 entries, 1 ticked"
        );
        click("cleanup-arrow-1", &fake, cx);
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
        click("cleanup-arrow-1", &fake, cx);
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
            let at = |row| d.rows.iter().position(|r| *r == row).unwrap();
            let review = at(Row::Group(RiskLevel::Review));
            assert!((review..at(Row::Group(RiskLevel::Expert))).contains(&at(Row::Picked(mine))));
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
            let expert = Row::Group(RiskLevel::Expert);
            let from = d.rows.iter().position(|r| *r == expert).unwrap();
            for (at, row) in d.rows.iter().enumerate() {
                assert!(!matches!(row, Row::Setting(_)) || at > from, "{row:?}");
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
                d.below(at.unwrap(), cx).unwrap()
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
            for what in ["review", "figure", "select-safe"] {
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
        cx.simulate_resize(gpui::size(px(900.), px(500.)));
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
}
