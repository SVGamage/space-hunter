//! A ring: how full something is, or what it consists of.

use std::f32::consts::TAU;

use gpui::prelude::*;
use gpui::{App, Bounds, Div, Hsla, Pixels, Role, SharedString, Stateful, Window, canvas, div, px};
use gpui_component::ActiveTheme;
use gpui_component::plot::shape::{Arc, ArcData};

use super::theme::current;

/// Less than this can't be seen: 2 degrees.
const LEAST: f32 = TAU / 180.;
/// Between two parts, and before the start if the ring isn't full, in
/// pixels.
const GAP: f32 = 2.;
/// Shares are added up and don't always come to 1.
const FULL: f32 = 0.9999;

/// From where to where each part goes, as angles from the top. A tiny part
/// can still be seen, and only what is full looks full: the large parts give
/// what that takes. A part of nothing is empty.
fn arcs(shares: &[f32], gap: f32) -> Vec<(f32, f32)> {
    let share = |s: &f32| if s.is_finite() { s.max(0.) } else { 0. };
    let shares: Vec<f32> = shares.iter().map(share).collect();
    let sum: f32 = shares.iter().sum();
    let parts = shares.iter().filter(|s| **s > 0.).count();
    let between = if parts > 1 { gap } else { 0. };
    let least = LEAST + between;
    let wide = |s: f32| (s / sum.max(1.) * TAU).max(least);
    let seen = || shares.iter().copied().filter(|s| *s > 0.);
    let room = if sum >= FULL { TAU } else { TAU - gap };
    // What the parts have above the least, and how much of it there is room for.
    let above: f32 = seen().map(|s| wide(s) - least).sum();
    let fits = (room - parts as f32 * least).max(0.);
    let shrink = if above > fits { fits / above } else { 1. };
    let mut at = 0.;
    let part = |s: f32| {
        if s == 0. {
            return (at, at);
        }
        let from = at;
        at += least + (wide(s) - least) * shrink;
        (from + between / 2., at - between / 2.)
    };
    shares.into_iter().map(part).collect()
}

fn paint(
    thickness: Pixels,
    parts: &[(f32, Hsla)],
    behind: Behind,
    bounds: &Bounds<Pixels>,
    window: &mut Window,
) {
    let outer = f32::from(bounds.size.width) / 2.;
    let inner = outer - f32::from(thickness);
    let mut arc = |inner: f32, outer: f32, (from, to): (f32, f32), colour: Hsla| {
        if to > from {
            let shape = Arc::new().inner_radius(inner).outer_radius(outer);
            shape.paint(&ArcData::new(&(), 0, 1., from, to), colour, bounds, window);
        }
    };
    match behind {
        Behind::Track(colour) => arc(inner, outer, (0., TAU), colour),
        Behind::Lines(colour) => {
            arc(outer - 1., outer, (0., TAU), colour);
            arc(inner, inner + 1., (0., TAU), colour);
        }
    }
    let shares: Vec<f32> = parts.iter().map(|part| part.0).collect();
    let gap = GAP * 2. / (inner + outer);
    for (part, place) in parts.iter().zip(arcs(&shares, gap)) {
        arc(inner, outer, place, part.1);
    }
}

/// What the parts are painted on.
#[derive(Copy, Clone)]
enum Behind {
    Track(Hsla),
    /// A contrast theme has no shades.
    Lines(Hsla),
}

/// Parts with their shares of 0 to 1, clockwise from the top. `track` is what
/// is left: another colour on a card than on the ground. What `says` is
/// all that a screen reader finds; it is `None` where the element around the
/// ring says it. Children are in the middle.
pub fn ring(
    size: Pixels,
    thickness: Pixels,
    parts: Vec<(f32, Hsla)>,
    track: Hsla,
    says: Option<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let behind = match current(cx).windows.contrast {
        Some(_) => Behind::Lines(cx.theme().foreground),
        None => Behind::Track(track),
    };
    let picture = canvas(
        |_, _, _| (),
        move |bounds, _, window, _| paint(thickness, &parts, behind, &bounds, window),
    );
    div()
        .id("ring")
        .when_some(says, |ring, says| ring.role(Role::Image).aria_label(says))
        .relative()
        .flex_none()
        .size(size)
        .flex()
        .items_center()
        .justify_center()
        .child(picture.absolute().top(px(0.)).left(px(0.)).size_full())
}

#[cfg(test)]
mod tests {
    use super::*;

    const GAPS: [f32; 3] = [0., 0.02, 0.3];

    #[test]
    fn parts_add_up_to_at_most_the_whole() {
        let many = [
            vec![],
            vec![0.],
            vec![1.],
            vec![0.5, 0.5],
            vec![0.334, 0.076, 0.033, 0.027, 0.013],
            vec![0.9, 0.9, 0.9],
            vec![1., 0.0001, 0.0001, 0.0001],
            vec![f32::NAN, f32::INFINITY, -1., 0.4],
        ];
        for shares in many {
            for gap in GAPS {
                let arcs = arcs(&shares, gap);
                assert_eq!(arcs.len(), shares.len());
                let mut last = 0.;
                for (from, to) in arcs {
                    assert!(last <= from + 1e-4 && from <= to, "{shares:?}");
                    last = to;
                }
                assert!(last <= TAU + 1e-4, "{shares:?}: {last}");
            }
        }
    }

    #[test]
    fn a_part_that_is_not_zero_can_be_seen() {
        for gap in GAPS {
            for shares in [vec![1e-6], vec![0.9999, 1e-6], vec![1e-6, 0.5, 1e-6]] {
                for (from, to) in arcs(&shares, gap) {
                    assert!(to - from >= LEAST - 1e-4, "{shares:?}: {from} to {to}");
                }
            }
            let none = arcs(&[0., 0.5], gap)[0];
            assert_eq!(none.0, none.1);
        }
    }

    #[test]
    fn only_full_looks_full() {
        // Of the smallest ring there is: 18 pixels, 4 thick.
        let gap = GAP / 7.;
        assert_eq!(arcs(&[1.], gap), [(0., TAU)]);
        for share in [0.97, 0.99, 0.999] {
            let (_, end) = arcs(&[share], gap)[0];
            assert!((TAU - end) * 7. >= GAP - 1e-3, "{share}: {end}");
        }
        // Others are as large as they say.
        let (_, half) = arcs(&[0.5], gap)[0];
        assert!((half - TAU / 2.).abs() < 1e-4);
    }
}
