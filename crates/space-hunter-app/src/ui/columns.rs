//! What the tables have in common: a first column that takes the width that
//! is left, bars for shares, and a frame around the row with the keyboard.

use std::ops::Range;

use gpui::prelude::*;
use gpui::{
    App, Context, Div, Entity, FocusHandle, Pixels, Role, Stateful, Window, canvas, div, point, px,
};
use gpui_component::table::{ColumnSort, TableDelegate, TableState};
use gpui_component::{ActiveTheme, Icon, IconName, Sizable};

use super::parts::{Fill, meter};
use super::theme::{KEY_CORNER, current};
use super::volume::{AddToPlan, CopyPath, GoInto, Tick};
use crate::strings;

/// A name can be told from others in this width.
const LEAST_NAME: Pixels = px(160.);
/// Before names get narrower than this, columns at the right give way.
const GOOD_NAME: Pixels = px(240.);
/// The same, where the second column has long texts too.
const GOOD_SHARED_NAME: Pixels = px(180.);
/// The name, the share and the size are always in sight.
const IN_SIGHT: usize = 3;

/// It lies over the table, and must not hide the ends of the sizes.
pub const SCROLLBAR: Pixels = px(12.);

/// The widths of a table's columns; the first one is for names.
pub struct Widths {
    all: Vec<Pixels>,
    /// The user has dragged the first column, so it stays as it is.
    name_is_chosen: bool,
    /// The least width of the second column, while it shares with the first
    /// one what is left.
    shared: Option<Pixels>,
    /// A column that gets wider where there is room.
    bar: Option<Bar>,
    /// What there is room for.
    panel: Pixels,
}

struct Bar {
    col: usize,
    least: Pixels,
    most: Pixels,
    /// Of the table.
    share: f32,
}

impl Widths {
    pub fn new(columns: impl IntoIterator<Item = f32>) -> Self {
        Widths {
            all: columns.into_iter().map(px).collect(),
            name_is_chosen: false,
            shared: None,
            bar: None,
            panel: px(0.),
        }
    }

    /// The second column is for long texts too.
    pub fn sharing(mut self) -> Self {
        self.shared = self.all.get(1).copied();
        self
    }

    /// The column has a bar, and takes this share of the table where there is
    /// room, but no more than `most`.
    pub fn with_bar(mut self, col: usize, share: f32, most: f32) -> Self {
        self.bar = Some(Bar {
            col,
            least: self.all[col],
            most: px(most),
            share,
        });
        self
    }

    pub fn get(&self, col: usize) -> Pixels {
        self.all[col]
    }

    /// The user has dragged a column.
    pub fn dragged(&mut self, widths: &[Pixels]) {
        self.name_is_chosen |= widths.first() != self.all.first();
        if widths.get(1) != self.all.get(1) {
            self.shared = None;
        }
        let before = &self.all;
        self.bar
            .take_if(|bar| widths.get(bar.col) != before.get(bar.col));
        self.all = widths.to_vec();
    }

    /// Whether the widths are others now.
    fn fit(&mut self, panel: Pixels) -> bool {
        self.panel = panel;
        if self.name_is_chosen {
            return false;
        }
        let before = self.all.clone();
        if let Some(least) = self.shared {
            self.all[1] = least;
        }
        if let Some(bar) = &self.bar {
            let all = self.all.iter().enumerate().skip(1);
            let others = all.filter(|(col, _)| *col != bar.col);
            let left = others.fold(panel - GOOD_NAME, |left, (_, width)| left - *width);
            let wide = (panel * bar.share).min(left).floor();
            self.all[bar.col] = wide.clamp(bar.least, bar.most);
        }
        let good = match self.shared {
            Some(_) => GOOD_SHARED_NAME,
            None => GOOD_NAME,
        };
        let left = |shown: usize| {
            let others = self.all[1..shown].iter();
            panel - others.fold(px(0.), |sum, width| sum + *width)
        };
        let in_sight = IN_SIGHT.min(self.all.len());
        let name = (in_sight..=self.all.len())
            .rev()
            .map(left)
            .find(|name| *name >= good)
            .unwrap_or_else(|| left(in_sight).max(LEAST_NAME));
        self.all[0] = name;
        if self.shared.is_some() && name > good {
            let half = ((name - good) / 2.).floor();
            self.all[0] -= half;
            self.all[1] += half;
        }
        self.all != before
    }
}

pub trait HasWidths: TableDelegate {
    fn widths(&mut self) -> &mut Widths;
}

/// The table, with columns that follow the width it gets.
pub fn fitted<D: HasWidths>(table: &Entity<TableState<D>>, shown: impl IntoElement) -> Div {
    let table = table.clone();
    let measure = canvas(
        move |bounds, window, cx| {
            let width = (bounds.size.width - SCROLLBAR).floor();
            let known = table.update(cx, |t, _| t.delegate_mut().widths().panel);
            if known != width {
                // Not while everything is being drawn.
                window.defer(cx, move |_, cx| {
                    table.update(cx, |t, cx| {
                        if t.delegate_mut().widths().fit(width) {
                            t.refresh(cx);
                            cx.notify();
                        }
                    });
                });
            }
        },
        |_, (), _, _| {},
    );
    div()
        .debug_selector(|| "table".into())
        .relative()
        .size_full()
        .child(measure.absolute().size_full())
        .child(shown)
}

/// Whether the user let go of the selected row with Escape: it is there, but
/// the table doesn't show it as selected. Pages do the same then, or a key
/// would act on what no longer looks selected.
pub fn was_let_go<D: TableDelegate>(table: &TableState<D>, selected: Option<usize>) -> bool {
    selected.is_some() && table.selected_row().is_none()
}

/// Whether all of a row can be seen, as the table was last drawn.
pub fn is_in_sight<D: TableDelegate>(table: &TableState<D>, row: usize, height: Pixels) -> bool {
    let list = table.vertical_scroll_handle.0.borrow();
    let seen = list.base_handle.bounds().size.height;
    let top = height * row as f32 + list.base_handle.offset().y;
    // What a row has lost to rounding is no reason.
    let slack = px(1.);
    top >= -slack && top + height.min(seen) <= seen + slack
}

/// Scrolls the table so that all of a row is in sight, and at its start. Not
/// with the next frame but now, so that `place_of` knows where it is.
pub fn bring_into_sight<D: TableDelegate>(table: &TableState<D>, row: usize, height: Pixels) {
    let list = table.vertical_scroll_handle.0.borrow();
    let list = &list.base_handle;
    let (seen, at) = (list.bounds().size.height, list.offset());
    let top = height * row as f32;
    // The top matters more, if not all of it fits.
    let y = at.y.min(seen - top - height).max(-top);
    list.set_offset(point(at.x, y));
    let mut across = table.horizontal_scroll_handle.offset();
    across.x = px(0.);
    table.horizontal_scroll_handle.set_offset(across);
}

/// From where to where a row is in the window, as the table was last drawn.
pub fn place_of<D: TableDelegate>(
    table: &TableState<D>,
    row: usize,
    height: Pixels,
) -> Range<Pixels> {
    let list = table.vertical_scroll_handle.0.borrow();
    let list = &list.base_handle;
    let top = list.bounds().top() + height * row as f32 + list.offset().y;
    top..top + height
}

/// The name of a column that sorts by it when pressed. gpui-component has a
/// button for that, which no key leads to. Its order of orders is the same.
pub fn sorting<D: TableDelegate>(
    col: usize,
    title: &'static str,
    now: ColumnSort,
    cx: &mut Context<TableState<D>>,
) -> Stateful<Div> {
    let (icon, next, descending) = match now {
        ColumnSort::Default => (None, ColumnSort::Descending, None),
        ColumnSort::Descending => (
            Some(IconName::SortDescending),
            ColumnSort::Ascending,
            Some(true),
        ),
        ColumnSort::Ascending => (
            Some(IconName::SortAscending),
            ColumnSort::Default,
            Some(false),
        ),
    };
    let theme = cx.theme();
    let (ring, hovered) = (theme.ring, theme.foreground);
    div()
        .id(("sort", col))
        .debug_selector(move || format!("sort-{col}"))
        .role(Role::Button)
        .aria_label(strings::sort_by(title, descending))
        .tab_index(0)
        .flex()
        .items_center()
        .gap_1()
        // The name stands above what is in the column, not the frame.
        .mx(px(-5.))
        .px_1()
        .rounded(KEY_CORNER)
        .border_1()
        .border_color(gpui::transparent_black())
        .hover(|s| s.text_color(hovered))
        .focus_visible(|s| s.border_color(ring))
        .child(title)
        .children(icon.map(|icon| Icon::new(icon).xsmall()))
        .on_click(cx.listener(move |t, _, window, cx| {
            t.delegate_mut().perform_sort(col, next, window, cx);
        }))
        // Enter is for the selected row, unless it is pressed here.
        .on_action(cx.listener(move |t, _: &GoInto, window, cx| {
            t.delegate_mut().perform_sort(col, next, window, cx);
        }))
        // So is Space, or it would tick a row that has not the focus.
        .on_action(cx.listener(move |t, _: &Tick, window, cx| {
            t.delegate_mut().perform_sort(col, next, window, cx);
        }))
        .on_action(|_: &AddToPlan, _, _| {})
        .on_action(|_: &CopyPath, _, _| {})
}

/// A share of 0 to 1 as a bar, and what it says.
pub fn share_cell(share: f32, says: String, cx: &App) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .size_full()
        .child(meter(share, Fill::Normal, cx).flex_1())
        .child(div().flex_none().w(px(46.)).text_right().child(says))
}

/// A cell that only has text, in the middle of a row of any height.
pub fn text_cell(says: Option<String>) -> Div {
    let cell = div().size_full().flex().flex_col().justify_center();
    cell.children(says)
}

/// A row, with a frame when the keyboard acts on it. After a click the shade
/// of the selected row says enough; a contrast theme has none, so a thinner
/// frame stays there.
pub fn row<D: TableDelegate>(
    row: usize,
    selected: bool,
    focus: Option<&FocusHandle>,
    window: &Window,
    cx: &Context<TableState<D>>,
) -> Stateful<Div> {
    let framed = selected
        && window.last_input_was_keyboard()
        && focus.is_some_and(|focus| focus.is_focused(window));
    let row = div().id(("row", row)).relative();
    let contrast = current(cx).windows.contrast.is_some();
    row.when(framed || selected && contrast, |row| {
        let frame = div().absolute().inset_0().rounded(px(3.));
        let frame = match framed {
            true => frame.border_2(),
            false => frame.border_1(),
        };
        row.child(frame.border_color(cx.theme().ring))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const COLUMNS: [f32; 6] = [240., 118., 100., 90., 80., 140.];

    fn shown(panel: f32, widths: &Widths) -> f32 {
        let mut right = 0.;
        let fits = |width: &&Pixels| {
            right += f32::from(**width);
            right <= panel
        };
        widths.all.iter().take_while(fits).count() as f32
    }

    #[test]
    fn name_takes_what_is_left() {
        let mut widths = Widths::new(COLUMNS);
        assert!(widths.fit(px(1000.)));
        assert_eq!(widths.get(0), px(1000. - 528.));
        assert!(!widths.fit(px(1000.)));
        // The last two columns have to be scrolled to.
        widths.fit(px(600.));
        assert_eq!(widths.get(0), px(600. - 308.));
        assert_eq!(shown(600., &widths), 4.);
        widths.fit(px(400.));
        assert_eq!(widths.get(0), px(182.));
        widths.fit(px(300.));
        assert_eq!(widths.get(0), LEAST_NAME);
    }

    #[test]
    fn second_column_can_share() {
        let mut widths = Widths::new([240., 150., 100., 150.]).sharing();
        assert!(widths.fit(px(1000.)));
        assert!(!widths.fit(px(1000.)));
        assert_eq!((widths.get(0), widths.get(1)), (px(390.), px(360.)));
        // All columns fit into the smallest window.
        widths.fit(px(586.));
        assert_eq!((widths.get(0), widths.get(1)), (px(183.), px(153.)));
        // With less room it is as in the other tables.
        widths.fit(px(420.));
        assert_eq!((widths.get(0), widths.get(1)), (px(170.), px(150.)));
        let mut dragged = widths.all.clone();
        dragged[1] = px(300.);
        widths.dragged(&dragged);
        widths.fit(px(1000.));
        assert_eq!((widths.get(0), widths.get(1)), (px(450.), px(300.)));
    }

    #[test]
    fn a_bar_gets_wider_where_there_is_room() {
        let mut widths = Widths::new([240., 150., 100.]).with_bar(2, 0.25, 280.);
        assert!(widths.fit(px(1000.)));
        assert!(!widths.fit(px(1000.)));
        assert_eq!((widths.get(0), widths.get(2)), (px(600.), px(250.)));
        widths.fit(px(2000.));
        assert_eq!(widths.get(2), px(280.));
        widths.fit(px(390.));
        assert_eq!((widths.get(0), widths.get(2)), (LEAST_NAME, px(100.)));
        // Not once the user has chosen its width.
        let mut dragged = widths.all.clone();
        dragged[2] = px(120.);
        widths.dragged(&dragged);
        widths.fit(px(1000.));
        assert_eq!((widths.get(0), widths.get(2)), (px(730.), px(120.)));
        // With two columns both are always in sight.
        let mut widths = Widths::new([240., 150.]);
        widths.fit(px(500.));
        assert_eq!(widths.get(0), px(350.));
    }

    #[test]
    fn dragged_widths_stay() {
        let mut widths = Widths::new(COLUMNS);
        widths.fit(px(1000.));
        let mut dragged = widths.all.clone();
        dragged[2] = px(200.);
        widths.dragged(&dragged);
        assert_eq!(widths.get(2), px(200.));
        // The name still takes what is left.
        assert!(widths.fit(px(1200.)));
        assert_eq!(widths.get(0), px(1200. - 628.));
        let mut dragged = widths.all.clone();
        dragged[0] = px(333.);
        widths.dragged(&dragged);
        assert!(!widths.fit(px(800.)));
        assert_eq!(widths.all, dragged);
    }
}
