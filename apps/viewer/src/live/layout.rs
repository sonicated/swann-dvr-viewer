//! Live View grid layouts (spec "Grid layouts"): which channel goes in which
//! cell, and where each cell is. Pure, so it is tested without a window.

use recorder_core::ChannelId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Layout {
    One,
    TwoByTwo,
    ThreeByThree,
    FourByTwo,
}

impl Layout {
    pub const ALL: [Layout; 4] = [
        Layout::One,
        Layout::TwoByTwo,
        Layout::ThreeByThree,
        Layout::FourByTwo,
    ];

    /// (columns, rows).
    pub fn grid(self) -> (usize, usize) {
        match self {
            Self::One => (1, 1),
            Self::TwoByTwo => (2, 2),
            Self::ThreeByThree => (3, 3),
            Self::FourByTwo => (4, 2),
        }
    }

    pub fn capacity(self) -> usize {
        let (c, r) = self.grid();
        c * r
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::One => "1×1",
            Self::TwoByTwo => "2×2",
            Self::ThreeByThree => "3×3",
            Self::FourByTwo => "4×2",
        }
    }

    /// The default for `n` selected channels, showing all of them: 2×2 for
    /// two to four cameras (the spec default for four), 3×3 for five or six
    /// (larger pictures than 4×2 on a wide window), 4×2 for seven or eight.
    pub fn default_for(n: usize) -> Self {
        match n {
            0 | 1 => Self::One,
            2..=4 => Self::TwoByTwo,
            5 | 6 => Self::ThreeByThree,
            _ => Self::FourByTwo,
        }
    }
}

/// The channel shown in each cell, row by row; `None` cells stay empty.
/// Channels beyond the layout's capacity are not shown (and so not opened).
pub fn assign(layout: Layout, selected: &[ChannelId]) -> Vec<Option<ChannelId>> {
    (0..layout.capacity())
        .map(|i| selected.get(i).copied())
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cell {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Cell rectangles filling `(x, y, w, h)` with `gap` between cells.
pub fn cells(layout: Layout, area: Cell, gap: f32) -> Vec<Cell> {
    let (cols, rows) = layout.grid();
    let w = ((area.w - gap * (cols as f32 - 1.0)) / cols as f32).max(0.0);
    let h = ((area.h - gap * (rows as f32 - 1.0)) / rows as f32).max(0.0);
    (0..rows)
        .flat_map(|r| (0..cols).map(move |c| (r, c)))
        .map(|(r, c)| Cell {
            x: area.x + c as f32 * (w + gap),
            y: area.y + r as f32 * (h + gap),
            w,
            h,
        })
        .collect()
}

/// The largest `width`×`height` picture fitting `cell`, centred.
pub fn fit(cell: Cell, width: usize, height: usize) -> Cell {
    if width == 0 || height == 0 || cell.w <= 0.0 || cell.h <= 0.0 {
        return Cell {
            w: 0.0,
            h: 0.0,
            ..cell
        };
    }
    let scale = (cell.w / width as f32).min(cell.h / height as f32);
    let (w, h) = (width as f32 * scale, height as f32 * scale);
    Cell {
        x: cell.x + (cell.w - w) / 2.0,
        y: cell.y + (cell.h - h) / 2.0,
        w,
        h,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chans(n: u8) -> Vec<ChannelId> {
        (1..=n).filter_map(ChannelId::new).collect()
    }

    const AREA: Cell = Cell {
        x: 10.0,
        y: 20.0,
        w: 1600.0,
        h: 900.0,
    };

    #[test]
    fn default_layout_shows_every_selected_channel() {
        assert_eq!(
            Layout::default_for(4),
            Layout::TwoByTwo,
            "spec default for four"
        );
        for n in 1..=8u8 {
            let layout = Layout::default_for(n.into());
            let cells = assign(layout, &chans(n));
            let shown: Vec<_> = cells.iter().flatten().copied().collect();
            assert_eq!(shown, chans(n), "{n} channels in {layout:?}");
            assert_eq!(
                cells.iter().filter(|c| c.is_none()).count(),
                layout.capacity() - n as usize
            );
            if n <= 4 {
                assert!(layout.capacity() <= 4, "{n}: no needlessly small tiles");
            }
        }
        // 3×3 for five or six: on a 16:9 window its cells fit a 704×480
        // picture larger than 4×2 cells do.
        let wide = Cell {
            x: 0.0,
            y: 0.0,
            w: 1600.0,
            h: 900.0,
        };
        let in_3x3 = fit(cells(Layout::ThreeByThree, wide, 0.0)[0], 704, 480);
        let in_4x2 = fit(cells(Layout::FourByTwo, wide, 0.0)[0], 704, 480);
        assert!(in_3x3.w > in_4x2.w);
        assert_eq!(Layout::default_for(6), Layout::ThreeByThree);
        assert_eq!(Layout::default_for(7), Layout::FourByTwo);
    }

    #[test]
    fn every_layout_with_one_to_eight_tiles() {
        for layout in Layout::ALL {
            for n in 1..=8u8 {
                let a = assign(layout, &chans(n));
                assert_eq!(a.len(), layout.capacity());
                let shown = n.min(layout.capacity() as u8);
                assert_eq!(
                    a.iter().flatten().count(),
                    usize::from(shown),
                    "{layout:?} {n}"
                );
                assert_eq!(
                    a[0],
                    ChannelId::new(1),
                    "{layout:?}: first cell is the first channel"
                );
                // Shown channels keep the selection order, empty cells trail.
                let first_empty = a.iter().position(Option::is_none).unwrap_or(a.len());
                assert!(a[first_empty..].iter().all(Option::is_none));
            }
        }
    }

    #[test]
    fn non_contiguous_selection_keeps_its_order() {
        let sel: Vec<_> = [2, 5, 7].into_iter().filter_map(ChannelId::new).collect();
        let a = assign(Layout::TwoByTwo, &sel);
        assert_eq!(
            a,
            vec![
                ChannelId::new(2),
                ChannelId::new(5),
                ChannelId::new(7),
                None
            ]
        );
    }

    #[test]
    fn cells_tile_the_area_without_overlap() {
        let gap = 4.0;
        for layout in Layout::ALL {
            let cs = cells(layout, AREA, gap);
            let (cols, rows) = layout.grid();
            assert_eq!(cs.len(), cols * rows);
            for (i, a) in cs.iter().enumerate() {
                assert!(a.x >= AREA.x && a.y >= AREA.y);
                assert!(a.x + a.w <= AREA.x + AREA.w + 0.01 && a.y + a.h <= AREA.y + AREA.h + 0.01);
                for b in &cs[i + 1..] {
                    let apart = a.x + a.w <= b.x
                        || b.x + b.w <= a.x
                        || a.y + a.h <= b.y
                        || b.y + b.h <= a.y;
                    assert!(apart, "{layout:?}: {a:?} overlaps {b:?}");
                }
            }
            let used: f32 = cs.iter().map(|c| c.w * c.h).sum();
            let gaps = gap * ((cols - 1) as f32 * AREA.h + (rows - 1) as f32 * AREA.w);
            assert!(
                (used + gaps - AREA.w * AREA.h).abs() < AREA.w * AREA.h * 0.01,
                "{layout:?}"
            );
        }
        assert!(
            cells(
                Layout::FourByTwo,
                Cell {
                    w: 2.0,
                    h: 2.0,
                    ..AREA
                },
                4.0
            )
            .iter()
            .all(|c| c.w == 0.0 && c.h == 0.0),
            "tiny window: no negative sizes"
        );
    }

    #[test]
    fn pictures_keep_their_aspect_ratio() {
        let cell = Cell {
            x: 0.0,
            y: 0.0,
            w: 800.0,
            h: 400.0,
        };
        let f = fit(cell, 704, 480);
        assert!((f.w / f.h - 704.0 / 480.0).abs() < 0.001);
        assert_eq!(f.h, 400.0, "height-limited");
        assert!((f.x - (800.0 - f.w) / 2.0).abs() < 0.001, "centred");
        assert_eq!(fit(cell, 0, 480).w, 0.0);
    }
}
