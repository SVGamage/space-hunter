//! The picture of a treemap: every cell in one colour, with a thin gap to the
//! next one.

use super::kinds::{FileKind, kind_of};
use super::treemap::{Cell, CellKind, Treemap};
use crate::scan::CancelToken;
use crate::tree::Tree;

/// Red, green and blue by [`FileKind`], then for smaller items, for headings
/// and for the gaps.
pub type Palette = [[u8; 3]; COLOURS];
pub const COLOURS: usize = FileKind::COUNT + 3;

/// A cell has to be this many times as wide and high as the gap, or little
/// would be left of it.
const LEAST_FOR_GAP: f32 = 4.0;

/// Draws the cells: blue, green, red and an opaque alpha for each pixel, row
/// by row. The last `gap` pixels of a cell, at the right and below, are left
/// free. `None` when cancelled.
pub fn paint(
    map: &Treemap,
    tree: &Tree,
    palette: &Palette,
    gap: u32,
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
            s.spawn(move || paint_band(map, tree, palette, gap, cancel, band, i * rows));
        }
    });
    (!cancel.is_cancelled()).then_some(pixels)
}

/// Paints what falls into `band`, whole rows that begin with row `top`.
fn paint_band(
    map: &Treemap,
    tree: &Tree,
    palette: &Palette,
    gap: u32,
    cancel: &CancelToken,
    band: &mut [u8],
    top: usize,
) {
    let width = map.dimensions().0 as usize;
    let bottom = top + band.len() / (width * 4);
    let bytes = |[red, green, blue]: [u8; 3]| [blue, green, red, 255];
    let free = bytes(palette[FileKind::COUNT + 2]);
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
        let colour = bytes(
            palette[match cell.kind {
                CellKind::File(n) => kind_of(tree.name_utf16(n)) as usize,
                CellKind::Rest { .. } | CellKind::EmptyFolderSpace(_) => FileKind::COUNT,
                CellKind::Heading(_) => FileKind::COUNT + 1,
            }],
        );
        let gap = gap_of(cell, gap);
        let (right, below) = (r.w as usize - gap, (r.y + r.h) as usize - gap);
        for y in from..to {
            let row = &mut band[(y - top) * width * 4..][..width * 4];
            let row = &mut row[r.x as usize * 4..][..r.w as usize * 4];
            let (filled, rest) = row.split_at_mut(if y < below { right * 4 } else { 0 });
            fill(filled, colour);
            fill(rest, free);
        }
    }
}

fn gap_of(cell: &Cell, gap: u32) -> usize {
    let least = gap as f32 * LEAST_FOR_GAP;
    let has_one = cell.rect.w >= least && cell.rect.h >= least;
    if has_one { gap as usize } else { 0 }
}

fn fill(row: &mut [u8], colour: [u8; 4]) {
    for pixel in row.chunks_exact_mut(4) {
        pixel.copy_from_slice(&colour);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::testing::{Rng, random_tree, tree};
    use crate::view::treemap::layout;

    const FREE: u8 = 7;

    /// Every kind in a grey of its own.
    fn greys() -> Palette {
        let mut palette = [[FREE; 3]; COLOURS];
        for (i, colour) in palette[..COLOURS - 1].iter_mut().enumerate() {
            *colour = [100 + i as u8; 3];
        }
        palette
    }

    fn picture(t: &Tree, palette: &Palette, w: u32, h: u32, gap: u32) -> (Treemap, Vec<u8>) {
        let cancel = CancelToken::default();
        let map = layout(t, t.root(), w, h, 20, &cancel).unwrap();
        let pixels = paint(&map, t, palette, gap, &cancel).unwrap();
        (map, pixels)
    }

    #[test]
    fn picture_is_opaque_and_sized() {
        let t = random_tree(&mut Rng(9), 2000);
        for (w, h) in [(0, 0), (0, 5), (1, 1), (333, 77), (64, 200)] {
            let (_, p) = picture(&t, &greys(), w, h, 1);
            assert_eq!(p.len(), (w * h * 4) as usize);
            assert!(p.chunks(4).all(|p| p[3] == 255 && p[0] >= FREE));
        }
    }

    #[test]
    fn colours_are_blue_green_red_by_kind() {
        let mut palette = greys();
        palette[FileKind::Video as usize] = [250, 100, 0];
        let (_, p) = picture(&tree(&[("film.mp4", 1)]), &palette, 100, 100, 1);
        assert_eq!(p[(50 * 100 + 50) * 4..][..4], [0, 100, 250, 255]);
    }

    /// What a cell should look like at a place inside it.
    fn check_cells(gap: u32) -> usize {
        let palette = greys();
        let t = random_tree(&mut Rng(5), 3000);
        let (map, p) = picture(&t, &palette, 400, 300, gap);
        let mut without = 0;
        for cell in &map.cells {
            let r = cell.rect;
            let kind = match cell.kind {
                CellKind::File(n) => kind_of(t.name_utf16(n)) as usize,
                CellKind::Heading(_) => FileKind::COUNT + 1,
                _ => FileKind::COUNT,
            };
            let own = gap_of(cell, gap) as u32;
            without += usize::from(own == 0);
            for y in 0..r.h as u32 {
                for x in 0..r.w as u32 {
                    let free = x >= r.w as u32 - own || y >= r.h as u32 - own;
                    let want = if free { FREE } else { palette[kind][0] };
                    let at = ((r.y as u32 + y) * 400 + r.x as u32 + x) as usize * 4;
                    assert_eq!(p[at], want, "{x}, {y} of {cell:?}");
                }
            }
        }
        without
    }

    #[test]
    fn flat_cells_have_their_colour() {
        check_cells(0);
    }

    #[test]
    fn cells_have_gaps() {
        check_cells(1);
        check_cells(2);
    }

    #[test]
    fn tiny_cells_are_not_lost() {
        // With a wide gap there are many that would be.
        assert!(check_cells(3) > 0);
    }
}
