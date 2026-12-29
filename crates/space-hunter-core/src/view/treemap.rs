//! Divides a rectangle by size into others that are close to squares (Bruls,
//! Huizing and van Wijk, "Squarified Treemaps").

use crate::tree::{NodeFlags, NodeId, Tree};

/// In whole pixels.
#[derive(Copy, Clone, PartialEq, Debug, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub(super) fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
}

/// A rectangle before rounding. Neighbours share the very same edge, so they
/// still share it once rounded: no gaps and no overlaps.
#[derive(Copy, Clone, Debug)]
pub(super) struct Edges {
    pub x0: f64,
    pub x1: f64,
    pub y0: f64,
    pub y1: f64,
}

impl Edges {
    pub(super) fn width(&self) -> f64 {
        self.x1 - self.x0
    }

    pub(super) fn height(&self) -> f64 {
        self.y1 - self.y0
    }

    /// `None` when no pixel is left.
    pub(super) fn pixels(&self) -> Option<Rect> {
        // Never negative, and `f64::round` is a slow library call.
        let round = |edge: f64| (edge + 0.5) as u32;
        let (x, y) = (round(self.x0), round(self.y0));
        let (w, h) = (round(self.x1) - x, round(self.y1) - y);
        (w > 0 && h > 0).then_some(Rect {
            x: x as f32,
            y: y as f32,
            w: w as f32,
            h: h as f32,
        })
    }
}

/// Splits `rect` into one rectangle per area, in order. The areas are
/// largest first and add up to that of `rect`.
pub(super) fn squarify(areas: &[f64], mut rect: Edges, out: &mut Vec<Edges>) {
    out.clear();
    let mut rest = areas;
    while let Some(&largest) = rest.first() {
        // A row goes along the shorter side, and takes areas for as long as
        // that makes its worst rectangle no longer and thinner.
        let side = rect.width().min(rect.height());
        let worst = |sum: f64, smallest: f64| {
            let (s, t) = (side * side, sum * sum);
            (s * largest / t).max(t / (s * smallest))
        };
        let (mut n, mut sum) = (1, largest);
        let mut ratio = worst(sum, largest);
        for &area in &rest[1..] {
            let with = worst(sum + area, area);
            if with > ratio {
                break;
            }
            (n, sum, ratio) = (n + 1, sum + area, with);
        }
        let (row, after) = rest.split_at(n);
        rest = after;

        let stacked = rect.width() >= rect.height();
        let (start, end) = if stacked {
            (rect.x0, rect.x1)
        } else {
            (rect.y0, rect.y1)
        };
        // The last ones end at the edge itself, whatever rounding did.
        let far = if rest.is_empty() {
            end
        } else {
            (start + sum / side).min(end)
        };
        let (from, to) = if stacked {
            (rect.y0, rect.y1)
        } else {
            (rect.x0, rect.x1)
        };
        let (mut at, mut used) = (from, 0.0);
        for (i, area) in row.iter().enumerate() {
            used += area;
            let next = if i + 1 == n {
                to
            } else {
                (from + (to - from) * (used / sum)).min(to)
            };
            out.push(if stacked {
                Edges {
                    x0: start,
                    x1: far,
                    y0: at,
                    y1: next,
                }
            } else {
                Edges {
                    x0: at,
                    x1: next,
                    y0: start,
                    y1: far,
                }
            });
            at = next;
        }
        if stacked {
            rect.x0 = far;
        } else {
            rect.y0 = far;
        }
    }
}

/// What an entry takes up; a further link to a file takes up nothing.
pub(super) fn size(tree: &Tree, node: NodeId) -> u64 {
    if tree.flags(node).contains(NodeFlags::EXTRA_LINK) {
        0
    } else {
        tree.sizes(node).allocated
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The example in the paper: 6 × 4 with areas 6, 6, 4, 3, 2, 2 and 1.
    #[test]
    fn cells_are_squarish() {
        let mut out = Vec::new();
        let rect = Edges {
            x0: 0.0,
            x1: 6.0,
            y0: 0.0,
            y1: 4.0,
        };
        squarify(&[6.0, 6.0, 4.0, 3.0, 2.0, 2.0, 1.0], rect, &mut out);
        let size = |e: &Edges| (e.width(), e.height());
        let near = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() + (a.1 - b.1).abs() < 1e-9;
        for (got, want) in out.iter().zip([
            (3.0, 2.0),
            (3.0, 2.0),
            (12.0 / 7.0, 7.0 / 3.0),
            (9.0 / 7.0, 7.0 / 3.0),
            (1.2, 5.0 / 3.0),
        ]) {
            assert!(near(size(got), want), "{got:?} is not {want:?}");
        }
        assert_eq!(out.len(), 7);
    }
}
