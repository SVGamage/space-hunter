//! Ctrl+K: a list of everywhere to go, to search in.
//!
//! It holds nothing that ticks, cleans, deletes or puts back: that needs a
//! look at what it is about, and a stray Enter must not be enough.

use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, KeyBinding, MouseButton, SharedString, Window,
    div, px, relative,
};
use gpui_component::command::{Command as List, CommandGroup, CommandItem, CommandState};
use gpui_component::{ActiveTheme, Icon, IconName, Sizable};
use space_hunter_core::volume::{VolumeEntry, VolumeInfo};

use super::Shell;
use super::icons::Extra;
use super::parts::{card, keys, text};
use super::sidebar::{Page, place_icon, volume_icon};
use super::start::volume_name;
use super::volume::Place;
use crate::session::{VolumeState, root_of};
use crate::strings;

gpui::actions!(
    space_hunter,
    [
        /// Tab must not lead to what lies under the list.
        Stay
    ]
);

const CONTEXT: &str = "Palette";

pub(super) fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", Stay, Some(CONTEXT)),
        KeyBinding::new("shift-tab", Stay, Some(CONTEXT)),
    ]);
}

/// What a line does. There is no other kind on purpose.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Run {
    Go(Page),
    /// A page of the scanned Volume with this root.
    Place(String, Place),
    NextPlace,
    Scan(String),
    CancelScan(String),
    Back,
    Details,
    Restart,
    /// Opens the page that says what comes of it.
    CheckForUpdates,
}

/// The parts of the list, from top to bottom.
#[derive(Copy, Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Part {
    /// The pages that are always there come first.
    Pages,
    OtherPages,
    Scans,
}

impl Run {
    fn part(&self) -> Part {
        match self {
            Run::Go(Page::Volumes | Page::Volume(_)) => Part::Pages,
            Run::Go(Page::Settings)
            | Run::Place(..)
            | Run::NextPlace
            | Run::Back
            | Run::Details
            | Run::CheckForUpdates => Part::OtherPages,
            // Restarting is offered for faster Scans.
            Run::Scan(_) | Run::CancelScan(_) | Run::Restart => Part::Scans,
        }
    }
}

pub struct Command {
    pub name: SharedString,
    icon: Icon,
    pub keys: Option<SharedString>,
    pub run: Run,
}

impl Command {
    fn new(name: impl Into<SharedString>, run: Run) -> Self {
        let icon = match &run {
            Run::Go(Page::Volumes) => Extra::LayoutGrid.into(),
            Run::Go(Page::Volume(_)) => IconName::HardDrive.into(),
            Run::Go(Page::Settings) => IconName::Settings.into(),
            Run::Place(_, place) => place_icon(*place),
            Run::NextPlace => IconName::ArrowRight.into(),
            Run::Back => IconName::ArrowLeft.into(),
            Run::Details => IconName::PanelRightOpen.into(),
            Run::CheckForUpdates => IconName::RefreshCw.into(),
            Run::Scan(_) => Extra::ScanSearch.into(),
            Run::CancelScan(_) => IconName::Close.into(),
            Run::Restart => Extra::Shield.into(),
        };
        Command {
            name: name.into(),
            icon,
            keys: None,
            run,
        }
    }

    fn keys(mut self, keys: impl Into<SharedString>) -> Self {
        self.keys = Some(keys.into());
        self
    }
}

pub struct Open {
    state: Entity<CommandState>,
    /// Had the keyboard before.
    before: Option<FocusHandle>,
}

impl Open {
    /// What had the keyboard went away with its page.
    pub(super) fn forget_focus(&mut self) {
        self.before = None;
    }
}

/// All that can be done now, with its keys.
pub fn commands(shell: &Shell, cx: &App) -> Vec<Command> {
    let session = shell.session.read(cx);
    if session.stage().is_some() {
        return Vec::new();
    }
    let mut all =
        vec![Command::new(strings::ALL_VOLUMES, Run::Go(Page::Volumes)).keys(strings::ctrl(1))];
    // As in the sidebar: one that doesn't answer has its number too.
    for (entry, n) in session.volumes().iter().zip(2..) {
        let root = root_of(entry).to_string();
        let VolumeEntry::Ready(VolumeInfo { label, kind, .. }) = entry else {
            continue;
        };
        let name = volume_name(&root, label);
        let page = Command {
            icon: volume_icon(*kind),
            ..Command::new(name.clone(), Run::Go(Page::Volume(root.clone())))
        };
        all.push(if n <= 9 {
            page.keys(strings::ctrl(n))
        } else {
            page
        });
        let on = |what: &str| strings::on_volume(what, &name);
        match session.state(&root) {
            VolumeState::Queued | VolumeState::Scanning { .. } => {
                all.push(Command::new(
                    on(strings::CANCEL_SCAN),
                    Run::CancelScan(root),
                ));
            }
            VolumeState::Idle => all.push(Command::new(on(strings::SCAN), Run::Scan(root))),
            VolumeState::Failed(_) => {
                all.push(Command::new(on(strings::SCAN_AGAIN), Run::Scan(root)));
            }
            VolumeState::Ready(_) => {
                let here = shell.shown() == Some(root.as_str()) && shell.view().is_some();
                all.extend(Place::ALL.map(|place| {
                    let go = Command::new(on(place.name()), Run::Place(root.clone(), place));
                    if here && place == Place::Find {
                        go.keys(strings::CTRL_F)
                    } else {
                        go
                    }
                }));
                all.push(Command::new(on(strings::SCAN_AGAIN), Run::Scan(root)));
            }
        }
    }
    if let Some(view) = shell.view().map(|view| view.read(cx)) {
        all.push(Command::new(strings::NEXT_PAGE, Run::NextPlace).keys(strings::CTRL_TAB));
        if view.place() == Place::Files {
            all.push(Command::new(strings::DETAILS_PANEL, Run::Details).keys(strings::CTRL_I));
        }
    }
    if !shell.before.is_empty() {
        all.push(Command::new(strings::BACK, Run::Back).keys(strings::ALT_LEFT));
    }
    if !session.elevated() && !session.is_restarting() {
        all.push(Command::new(strings::RESTART_AS_ADMIN, Run::Restart));
    }
    all.push(Command::new(
        strings::CHECK_FOR_UPDATES,
        Run::CheckForUpdates,
    ));
    all.push(Command::new(
        strings::SETTINGS_AND_ABOUT,
        Run::Go(Page::Settings),
    ));
    all.sort_by_key(|command| command.run.part());
    all
}

impl Shell {
    /// Opens the list, or closes it.
    pub(super) fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            self.close_palette(window, cx);
            return;
        }
        // Nothing may get in the way of a cleanup, or of a dialog.
        if self.session.read(cx).stage().is_some() || self.dialog(cx).is_some() {
            return;
        }
        let before = window.focused(cx);
        let state = cx.new(|cx| CommandState::new(window, cx));
        state.update(cx, |state, cx| state.focus(window, cx));
        self.palette = Some(Open { state, before });
        cx.notify();
    }

    /// The keyboard goes back to where it was.
    pub(super) fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(open) = self.palette.take() {
            open.before
                .unwrap_or_else(|| self.focus.clone())
                .focus(window, cx);
            cx.notify();
        }
    }

    fn run_command(&mut self, run: Run, window: &mut Window, cx: &mut Context<Self>) {
        self.close_palette(window, cx);
        match run {
            Run::Go(page) => self.go(page, window, cx),
            Run::Place(root, place) => {
                self.go(Page::Volume(root), window, cx);
                self.go_to(place, window, cx);
            }
            Run::NextPlace => {
                if let Some(place) = self.view().map(|view| view.read(cx).place_in_sidebar()) {
                    self.go_to(place.beside(false), window, cx);
                }
            }
            Run::Scan(root) => self.start_scan(&root, window, cx),
            Run::CancelScan(root) => self.cancel_scan(&root, window, cx),
            Run::Back => self.go_back(window, cx),
            Run::Details => {
                if let Some(view) = self.view().cloned() {
                    view.update(cx, |v, cx| v.toggle_details(window, cx));
                }
            }
            Run::CheckForUpdates => {
                self.go(Page::Settings, window, cx);
                self.session.update(cx, |s, cx| s.check_for_updates(cx));
                if let Some(settings) = self.settings.clone() {
                    settings.update(cx, |v, cx| v.show_updates(window, cx));
                }
            }
            Run::Restart => self.restart_as_admin(cx),
        }
    }

    /// Lies over the page while it is open.
    pub(super) fn palette(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.palette.as_ref()?;
        let all: Rc<[Command]> = commands(self, cx).into();
        let line = |i: usize| {
            let all = all.clone();
            CommandItem::new()
                .label(all[i].name.clone())
                .keywords(all[i].keys.clone())
                .child(move |_, cx| {
                    let Command {
                        name,
                        icon,
                        keys: held,
                        ..
                    } = &all[i];
                    let muted = cx.theme().muted_foreground;
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(icon.clone().small().flex_none().text_color(muted))
                        .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                        .children(held.clone().map(|held| keys(held, cx)))
                })
        };
        let pages = all.partition_point(|command| command.run.part() < Part::Scans);
        let group =
            |name, lines: Range<usize>| CommandGroup::new().label(name).items(lines.map(&line));
        let shell = cx.entity();
        let (runs, on_cancel) = (all.clone(), shell.clone());
        let list = List::new(&open.state)
            .group(group(strings::GROUP_GO_TO, 0..pages))
            .group(group(strings::GROUP_SCAN, pages..all.len()))
            .placeholder(strings::WHERE_TO)
            .aria_label(strings::WHERE_TO)
            .bordered(false)
            // Its own has corners that would cover those of the card.
            .bg(gpui::transparent_black())
            .empty(|_, _, cx| {
                text("palette-empty", strings::NOTHING_FOUND)
                    .p_4()
                    .text_color(cx.theme().muted_foreground)
            })
            .on_confirm(move |at, window, cx| {
                let first = if at.section == 0 { 0 } else { pages };
                if let Some(command) = runs.get(first + at.row) {
                    let run = command.run.clone();
                    shell.update(cx, |shell, cx| shell.run_command(run, window, cx));
                }
            })
            .on_cancel(move |window, cx| {
                on_cancel.update(cx, |shell, cx| shell.close_palette(window, cx));
            });
        let theme = cx.theme();
        let panel = card(cx)
            .relative()
            .debug_selector(|| "palette".into())
            .key_context(CONTEXT)
            .on_action(|_: &Stay, _, _| {})
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .w(px(600.))
            .max_w(relative(0.9))
            .border_color(theme.border)
            .overflow_hidden()
            .child(list)
            .child(keys(strings::ESCAPE, cx).absolute().top_1p5().right_3());
        Some(
            div()
                .id("palette-around")
                .debug_selector(|| "palette-around".into())
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .justify_center()
                .items_start()
                .pt_8()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.close_palette(window, cx)),
                )
                .child(panel)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    use super::*;
    use crate::session::testing::Fake;

    const C: &str = "C:\\";

    fn shell<'a>(
        fake: &Fake,
        cx: &'a mut TestAppContext,
    ) -> (Entity<Shell>, &'a mut VisualTestContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            super::super::init(cx);
        });
        let session = cx.update(|cx| fake.new_session(cx));
        let (shell, cx) = cx.add_window_view(|window, cx| Shell::new(session, window, cx));
        cx.run_until_parked();
        fake.run_jobs(cx);
        (shell, cx)
    }

    fn list(shell: &Entity<Shell>, cx: &VisualTestContext) -> Vec<(String, Option<String>, Run)> {
        shell.read_with(cx, |s, cx| {
            let all = commands(s, cx).into_iter();
            all.map(|c| (c.name.into(), c.keys.map(Into::into), c.run))
                .collect()
        })
    }

    fn is_open(cx: &mut VisualTestContext) -> bool {
        cx.run_until_parked();
        cx.debug_bounds("palette").is_some()
    }

    fn keys(keys: &str, cx: &mut VisualTestContext) {
        cx.simulate_keystrokes(keys);
        cx.run_until_parked();
    }

    #[gpui::test]
    fn palette_goes_to_a_page(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C, "D:\\"]);
        let (shell, cx) = shell(&fake, cx);
        keys("ctrl-k", cx);
        assert!(is_open(cx));
        cx.simulate_input("scan: d");
        keys("enter", cx);
        assert!(!is_open(cx));
        fake.run_jobs(cx);
        assert_eq!(fake.scanned(), ["D:\\"]);
        shell.read_with(cx, |s, _| assert_eq!(s.shown(), Some("D:\\")));
        keys("ctrl-1 ctrl-k", cx);
        cx.simulate_input("clean up: d");
        keys("enter", cx);
        shell.read_with(cx, |s, cx| {
            assert_eq!(s.shown(), Some("D:\\"));
            assert_eq!(s.view().unwrap().read(cx).place(), Place::Cleanup);
        });
        keys("ctrl-k", cx);
        cx.simulate_input("sett");
        keys("enter", cx);
        shell.read_with(cx, |s, _| assert_eq!(s.page, Page::Settings));
        // With the mouse beside it, nothing happens.
        keys("ctrl-k", cx);
        let around = cx.debug_bounds("palette-around").unwrap();
        let beside = around.bottom_left() + gpui::point(px(9.), px(-9.));
        cx.simulate_click(beside, Modifiers::default());
        assert!(!is_open(cx));
        shell.read_with(cx, |s, _| assert_eq!(s.page, Page::Settings));
    }

    #[gpui::test]
    fn palette_offers_nothing_that_deletes(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (shell, cx) = shell(&fake, cx);
        shell.update_in(cx, |s, window, cx| s.start_scan(C, window, cx));
        fake.run_jobs(cx);
        let all = list(&shell, cx);
        assert!(all.len() > 8, "{all:?}");
        for (name, _, run) in all {
            // A new kind has to be thought about here.
            match run {
                Run::Go(_)
                | Run::Place(..)
                | Run::NextPlace
                | Run::Scan(_)
                | Run::CancelScan(_)
                | Run::Back
                | Run::Details
                | Run::Restart
                | Run::CheckForUpdates => {}
            }
            let name = name.to_lowercase();
            for word in ["delete", "remove", "select", "run", "revert", "empty"] {
                assert!(!name.contains(word), "{name}");
            }
        }
    }

    #[gpui::test]
    fn palette_is_off_during_a_run(cx: &mut TestAppContext) {
        use super::super::review::tests::{NPM, c, stand};
        let (s, cx) = stand(c(), &[NPM], cx);
        keys("ctrl-k", cx);
        assert!(is_open(cx));
        keys("escape", cx);
        s.click("review", cx);
        for running in [false, true] {
            if running {
                s.start(cx);
            }
            keys("ctrl-k", cx);
            assert!(!is_open(cx));
            assert!(cx.debug_bounds("go-to").is_none());
            assert!(list(&s.shell, cx).is_empty());
        }
    }

    #[gpui::test]
    fn escape_gives_the_focus_back(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (shell, cx) = shell(&fake, cx);
        shell.update_in(cx, |s, window, cx| s.start_scan(C, window, cx));
        fake.run_jobs(cx);
        let focused = |cx: &mut VisualTestContext| cx.update(|window, cx| window.focused(cx));
        let before = focused(cx);
        assert!(before.is_some());
        for close in ["escape", "ctrl-k"] {
            keys("ctrl-k", cx);
            let inside = focused(cx);
            assert_ne!(inside, before);
            // It stays in the list, and the keys of the pages are off.
            keys("tab shift-tab ctrl-1 ctrl-tab alt-left", cx);
            assert_eq!(focused(cx), inside);
            shell.read_with(cx, |s, _| assert_eq!(s.shown(), Some(C)));
            keys(close, cx);
            assert!(!is_open(cx));
            assert_eq!(focused(cx), before);
        }
        // The first Escape takes back what was typed.
        keys("ctrl-k", cx);
        cx.simulate_input("sett");
        keys("escape", cx);
        assert!(is_open(cx));
        keys("escape", cx);
        assert!(!is_open(cx));
        assert_eq!(focused(cx), before);
    }

    #[gpui::test]
    fn every_shortcut_is_listed_once(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C, "D:\\"]);
        let (shell, cx) = shell(&fake, cx);
        shell.update_in(cx, |s, window, cx| s.start_scan(C, window, cx));
        fake.run_jobs(cx);
        shell.update_in(cx, |s, window, cx| s.go_to(Place::Files, window, cx));
        let mut listed: Vec<String> = list(&shell, cx).into_iter().filter_map(|c| c.1).collect();
        listed.sort();
        let all = [
            "Alt+Left", "Ctrl+1", "Ctrl+2", "Ctrl+3", "Ctrl+F", "Ctrl+I", "Ctrl+Tab",
        ];
        assert_eq!(listed, all);
        // And each does what its line says.
        for (stroke, run) in [
            ("ctrl-1", Run::Go(Page::Volumes)),
            ("ctrl-2", Run::Go(Page::Volume(C.into()))),
            ("ctrl-3", Run::Go(Page::Volume("D:\\".into()))),
        ] {
            keys(stroke, cx);
            shell.read_with(cx, |s, _| assert_eq!(Run::Go(s.page.clone()), run));
        }
    }

    #[gpui::test]
    fn title_bar_opens_it(cx: &mut TestAppContext) {
        let fake = Fake::with(&[C]);
        let (shell, cx) = shell(&fake, cx);
        for width in [720., 1360.] {
            cx.simulate_resize(gpui::size(px(width), px(480.)));
            cx.run_until_parked();
            let field = cx.debug_bounds("go-to").expect("no field");
            cx.simulate_click(field.center(), Modifiers::default());
            assert!(is_open(cx));
            let panel = cx.debug_bounds("palette").unwrap();
            assert!(panel.left() >= px(0.) && panel.right() <= px(width));
            keys("escape", cx);
            shell.read_with(cx, |s, _| assert!(s.palette.is_none()));
        }
    }
}
