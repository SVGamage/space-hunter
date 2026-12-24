//! The shading that shows which cells belong together: every level of folders
//! bends the surface a little more, and light falls on it at an angle (van
//! Wijk and van de Wetering, "Cushion Treemaps", 1999; the numbers in
//! brackets are its equations).

use super::kinds::{FileKind, kind_of};
use super::treemap::{Cell, CellKind, Edges, Treemap};
use crate::scan::CancelToken;
use crate::tree::Tree;

/// How high a ridge is for its width, and what that is multiplied by for
/// each level down (4).
pub(super) const HEIGHT: f32 = 0.4;
pub(super) const SCALE: f32 = 0.75;

/// Light from everywhere, and from the lamp, of 255 (6). So no colour loses
/// more than a third, and each kind can be told in every place.
const AMBIENT: f32 = 170.0;
const LAMP: f32 = 85.0;
/// Towards the lamp: [1, 2, 10] made one long. It is above, and here `y`
/// goes down.
const LIGHT: [f32; 3] = [0.09759, -0.19518, 0.9759];

/// Red, green and blue by [`FileKind`], then for what is not a file of its
/// own, and for headings.
pub type Palette = [[u8; 3]; COLOURS];
pub const COLOURS: usize = FileKind::COUNT + 2;

/// Bends `surface` across both directions of a rectangle (2, 3). It holds
/// the linear and the quadratic coefficient for x, then those for y.
pub(super) fn add_ridges(surface: &mut [f32; 4], e: &Edges, height: f32) {
    for (i, (a, b)) in [(e.x0, e.x1), (e.y0, e.y1)].into_iter().enumerate() {
        let width = b - a;
        if width > 0.0 {
            let steep = 4.0 * f64::from(height) / width;
            surface[2 * i] += (steep * (a + b)) as f32;
            surface[2 * i + 1] -= steep as f32;
        }
    }
}

/// Paints the cells: blue, green, red and an opaque alpha for each pixel,
/// row by row. `None` when cancelled.
pub fn shade(
    map: &Treemap,
    tree: &Tree,
    palette: &Palette,
    cancel: &CancelToken,
) -> Option<Vec<u8>> {
    let (width, height) = map.dimensions();
    let (width, height) = (width as usize, height as usize);
    let mut pixels = vec![0u8; width * height * 4];
    if pixels.is_empty() {
        return (!cancel.is_cancelled()).then_some(pixels);
    }
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let rows = height.div_ceil(threads);
    std::thread::scope(|s| {
        for (i, band) in pixels.chunks_mut(rows * width * 4).enumerate() {
            s.spawn(move || paint(map, tree, palette, cancel, band, i * rows));
        }
    });
    (!cancel.is_cancelled()).then_some(pixels)
}

/// Paints what falls into `band`, whole rows that begin with row `top`.
fn paint(
    map: &Treemap,
    tree: &Tree,
    palette: &Palette,
    cancel: &CancelToken,
    band: &mut [u8],
    top: usize,
) {
    let width = map.dimensions().0 as usize;
    let bottom = top + band.len() / (width * 4);
    for (i, cell) in map.cells.iter().enumerate() {
        if i % 1024 == 0 && cancel.is_cancelled() {
            return;
        }
        let r = cell.rect;
        let from = (r.y as usize).max(top);
        let to = ((r.y + r.h) as usize).min(bottom);
        if from >= to {
            continue;
        }
        let colour = palette[match cell.kind {
            CellKind::File(n) => kind_of(tree.name_utf16(n)) as usize,
            CellKind::Rest { .. } | CellKind::EmptyFolderSpace(_) => FileKind::COUNT,
            CellKind::Heading(_) => FileKind::COUNT + 1,
        }];
        for y in from..to {
            let row = &mut band[(y - top) * width * 4..][..width * 4];
            paint_row(
                &mut row[r.x as usize * 4..][..r.w as usize * 4],
                cell,
                y,
                colour,
            );
        }
    }
}

fn paint_row(row: &mut [u8], cell: &Cell, y: usize, [red, green, blue]: [u8; 3]) {
    let [x1, x2, y1, y2] = cell.surface;
    // The normal (5), at the centre of each pixel.
    let ny = -(2.0 * y2 * (y as f32 + 0.5) + y1);
    let from_y = ny * LIGHT[1] + LIGHT[2];
    let length_y = ny * ny + 1.0;
    let [red, green, blue] = [red, green, blue].map(|c| f32::from(c) / 255.0);
    for (i, pixel) in row.chunks_exact_mut(4).enumerate() {
        let x = cell.rect.x + i as f32 + 0.5;
        let nx = -(2.0 * x2 * x + x1);
        let cosine = (nx * LIGHT[0] + from_y) / (nx * nx + length_y).sqrt();
        let light = AMBIENT + (LAMP * cosine).max(0.0);
        pixel.copy_from_slice(&[
            (light * blue) as u8,
            (light * green) as u8,
            (light * red) as u8,
            255,
        ]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::testing::{Rng, random_tree, tree};
    use crate::view::treemap::layout;

    const GREY: Palette = [[255; 3]; COLOURS];

    fn picture(t: &Tree, palette: &Palette, w: u32, h: u32) -> Vec<u8> {
        let cancel = CancelToken::default();
        let map = layout(t, t.root(), w, h, 0, &cancel).unwrap();
        shade(&map, t, palette, &cancel).unwrap()
    }

    #[test]
    fn shade_is_opaque_and_sized() {
        let t = random_tree(&mut Rng(9), 2000);
        for (w, h) in [(0, 0), (0, 5), (1, 1), (333, 77), (64, 200)] {
            let p = picture(&t, &GREY, w, h);
            assert_eq!(p.len(), (w * h * 4) as usize);
            assert!(p.chunks(4).all(|p| p[3] == 255 && p[0] >= AMBIENT as u8));
        }
    }

    #[test]
    fn shade_is_never_darker_than_two_thirds() {
        for n in [1, 40, 3000] {
            let p = picture(&random_tree(&mut Rng(5), n), &GREY, 400, 300);
            assert!(p.iter().all(|&v| v >= 170));
            assert!(p.chunks(4).any(|p| p[0] > 245));
        }
    }

    #[test]
    fn colours_are_blue_green_red_by_kind() {
        let mut palette = GREY;
        palette[FileKind::Video as usize] = [250, 100, 0];
        let p = picture(&tree(&[("film.mp4", 1)]), &palette, 100, 100);
        let centre = &p[(50 * 100 + 50) * 4..][..4];
        assert_eq!(centre[0], 0);
        assert!(
            centre[2] > 230 && (90..=100).contains(&centre[1]),
            "{centre:?}"
        );
    }

    #[test]
    fn light_comes_from_the_top_right() {
        let p = picture(&tree(&[("a", 1)]), &GREY, 100, 100);
        let at = |x: usize, y: usize| p[(y * 100 + x) * 4];
        assert!(at(50, 5) > at(50, 95));
        assert!(at(95, 50) > at(5, 50));
        // The cushion is brightest near its middle, seen along the slope.
        assert!(at(55, 45) > at(5, 95));
    }

    #[test]
    fn surface_matches_the_equations() {
        let mut s = [0.0; 4];
        let e = Edges {
            x0: 10.0,
            x1: 30.0,
            y0: 0.0,
            y1: 8.0,
        };
        add_ridges(&mut s, &e, 0.5);
        // Flat in the middle, and at the edges as steep as 4h.
        let slope = |x: f32| 2.0 * s[1] * x + s[0];
        assert!(slope(20.0).abs() < 1e-5);
        assert!((slope(10.0) - 2.0).abs() < 1e-5);
        assert!((slope(30.0) + 2.0).abs() < 1e-5);
    }
}
