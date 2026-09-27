// Gamepad Shell - on-screen keyboard controller navigation
//
// Where the D-pad/stick cursor goes next, computed from the layout's own
// geometry rather than GTK's focus chain. GTK's directional focus is
// allocation-based guesswork that this codebase has repeatedly had to
// work around (see settings_ui.rs's Left/Right fixups), and it has no
// notion of a "sticky column": pressing Up then Down on a staggered
// keyboard should land back where you started, not drift a key sideways
// every time rows of different key widths are crossed. Pure logic, so
// every one of those rules is unit-tested below.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use super::layout::Layer;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    /// Left edge, quarter-key units - see `layout::U`.
    pub start: u32,
    pub width: u32,
    pub selectable: bool,
}

impl Cell {
    /// Doubled center, so it stays an integer for odd widths.
    fn center2(&self) -> u32 {
        self.start * 2 + self.width
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grid {
    pub rows: Vec<Vec<Cell>>,
}

impl Grid {
    pub fn from_layer(layer: &Layer) -> Grid {
        let rows = layer
            .rows
            .iter()
            .map(|row| {
                let mut start = 0;
                row.keys
                    .iter()
                    .map(|key| {
                        let cell = Cell { start, width: key.width as u32, selectable: key.action.selectable() };
                        start += key.width as u32;
                        cell
                    })
                    .collect()
            })
            .collect();
        Grid { rows }
    }

    fn total_width(&self) -> u32 {
        self.rows.iter().map(|row| row.iter().map(|c| c.width).sum::<u32>()).max().unwrap_or(1).max(1)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    pub row: usize,
    pub col: usize,
    /// Doubled x the cursor is "aiming for" on vertical moves - only
    /// horizontal moves (and entering the grid) update it.
    pub sticky_x2: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Move {
    To(Cursor),
    /// Up from the top row: the caller moves the cursor into whatever sits
    /// above the keys (the suggestion strip), carrying this horizontal
    /// position as a 0.0..=1.0 fraction of the keyboard's width.
    ExitTop(f64),
}

/// Top-left selectable key.
pub fn home(grid: &Grid) -> Cursor {
    let col = grid.rows[0].iter().position(|c| c.selectable).unwrap_or(0);
    Cursor { row: 0, col, sticky_x2: grid.rows[0][col].center2() }
}

/// Where the cursor lands coming down into the top row from above, at
/// horizontal fraction `x` (0.0..=1.0) of the keyboard.
pub fn enter_top(grid: &Grid, x: f64) -> Cursor {
    let x2 = (x.clamp(0.0, 1.0) * grid.total_width() as f64 * 2.0).round() as u32;
    let col = nearest_in_row(&grid.rows[0], x2);
    Cursor { row: 0, col, sticky_x2: x2 }
}

/// Clamps a cursor from a previous layer into this grid (switching layers
/// keeps the cursor near where it was, rather than resetting it).
pub fn clamp(grid: &Grid, cursor: Cursor) -> Cursor {
    let row = cursor.row.min(grid.rows.len() - 1);
    let col = nearest_in_row(&grid.rows[row], cursor.sticky_x2);
    Cursor { row, col, sticky_x2: cursor.sticky_x2 }
}

/// Keys at least this wide (quarter units) win a vertical move outright
/// whenever they span the cursor's column - the space bar, essentially.
/// Narrower keys, modifiers included, compete on nearest center instead:
/// on a staggered keyboard the left Shift technically spans the column Q
/// sits in, but Down from A is expected to reach Z, not Shift.
const WIDE_KEY: u32 = 5 * super::layout::U as u32;

fn nearest_in_row(row: &[Cell], x2: u32) -> usize {
    if let Some(index) =
        row.iter().position(|c| c.selectable && c.width >= WIDE_KEY && c.start * 2 <= x2 && x2 < (c.start + c.width) * 2)
    {
        return index;
    }
    // Spacers are never a landing spot.
    row.iter()
        .enumerate()
        .filter(|(_, c)| c.selectable)
        .min_by_key(|(_, c)| c.center2().abs_diff(x2))
        .map(|(index, _)| index)
        .unwrap_or(0)
}

pub fn step(grid: &Grid, cursor: Cursor, dir: Dir) -> Move {
    let row = &grid.rows[cursor.row];
    match dir {
        Dir::Left | Dir::Right => {
            // Wraps within the row, like every console keyboard - holding
            // Right never dead-ends at the edge.
            let len = row.len();
            let mut col = cursor.col;
            for _ in 0..len {
                col = if dir == Dir::Right { (col + 1) % len } else { (col + len - 1) % len };
                if row[col].selectable {
                    break;
                }
            }
            Move::To(Cursor { row: cursor.row, col, sticky_x2: row[col].center2() })
        }
        Dir::Up => {
            if cursor.row == 0 {
                let fraction = cursor.sticky_x2 as f64 / (grid.total_width() * 2) as f64;
                return Move::ExitTop(fraction);
            }
            let target = cursor.row - 1;
            Move::To(Cursor { row: target, col: nearest_in_row(&grid.rows[target], cursor.sticky_x2), sticky_x2: cursor.sticky_x2 })
        }
        Dir::Down => {
            let target = (cursor.row + 1) % grid.rows.len();
            Move::To(Cursor { row: target, col: nearest_in_row(&grid.rows[target], cursor.sticky_x2), sticky_x2: cursor.sticky_x2 })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::osk::layout::{self, Action, LayerId, Special};

    fn us_letters() -> Grid {
        Grid::from_layer(layout::default_layout().layer(LayerId::Letters))
    }

    fn action_at(cursor: Cursor, layer: LayerId) -> Action {
        layout::default_layout().layer(layer).rows[cursor.row].keys[cursor.col].action.clone()
    }

    fn walk(grid: &Grid, mut cursor: Cursor, dirs: &[Dir]) -> Cursor {
        for &dir in dirs {
            match step(grid, cursor, dir) {
                Move::To(next) => cursor = next,
                Move::ExitTop(_) => panic!("unexpected exit"),
            }
        }
        cursor
    }

    #[test]
    fn home_is_top_left() {
        let grid = us_letters();
        assert_eq!(home(&grid).row, 0);
        assert_eq!(home(&grid).col, 0);
    }

    #[test]
    fn horizontal_wraps() {
        let grid = us_letters();
        let start = home(&grid);
        let left = walk(&grid, start, &[Dir::Left]);
        assert_eq!(left.col, grid.rows[0].len() - 1, "Left from the first key wraps to the last");
        let back = walk(&grid, left, &[Dir::Right]);
        assert_eq!(back.col, 0);
    }

    #[test]
    fn vertical_round_trip_returns_to_start() {
        // The whole point of the sticky column: Down-Down-Up-Up through
        // rows of different key widths lands exactly where it began, for
        // every starting key in the top row.
        let grid = us_letters();
        for col in 0..grid.rows[0].len() {
            let start = Cursor { row: 0, col, sticky_x2: grid.rows[0][col].center2() };
            let end = walk(&grid, start, &[Dir::Down, Dir::Down, Dir::Down, Dir::Up, Dir::Up, Dir::Up]);
            assert_eq!((end.row, end.col), (0, col), "drifted from top-row key {col}");
        }
    }

    #[test]
    fn down_from_q_reaches_a_then_z() {
        let grid = us_letters();
        let q = Cursor { row: 1, col: 1, sticky_x2: grid.rows[1][1].center2() };
        assert_eq!(action_at(q, LayerId::Letters), Action::Char { base: 'q', shifted: 'Q' });
        let a = walk(&grid, q, &[Dir::Down]);
        assert_eq!(action_at(a, LayerId::Letters), Action::Char { base: 'a', shifted: 'A' });
        let z = walk(&grid, a, &[Dir::Down]);
        assert_eq!(action_at(z, LayerId::Letters), Action::Char { base: 'z', shifted: 'Z' });
    }

    #[test]
    fn space_bar_catches_the_middle_of_the_keyboard() {
        // v/b/n/m/,/. all sit over the space bar; Down from any of them
        // must reach it rather than the narrow keys beside it.
        let grid = us_letters();
        for letter in ['v', 'b', 'n', 'm', ',', '.'] {
            let col = layout::default_layout().layer(LayerId::Letters).rows[3]
                .keys
                .iter()
                .position(|k| matches!(k.action, Action::Char { base, .. } if base == letter))
                .unwrap();
            let start = Cursor { row: 3, col, sticky_x2: grid.rows[3][col].center2() };
            assert_eq!(action_at(walk(&grid, start, &[Dir::Down]), LayerId::Letters), Action::Space, "Down from {letter}");
        }
    }

    #[test]
    fn down_from_bottom_wraps_to_top() {
        let grid = us_letters();
        let bottom = Cursor { row: 4, col: 0, sticky_x2: grid.rows[4][0].center2() };
        let next = walk(&grid, bottom, &[Dir::Down]);
        assert_eq!(next.row, 0);
    }

    #[test]
    fn up_from_top_exits_with_position() {
        let grid = us_letters();
        let start = home(&grid);
        match step(&grid, start, Dir::Up) {
            Move::ExitTop(x) => assert!(x < 0.1, "first key should exit near the left edge, got {x}"),
            other => panic!("expected ExitTop, got {other:?}"),
        }
        let back = enter_top(&grid, 0.03);
        assert_eq!(back.col, 0);
        let right = enter_top(&grid, 0.99);
        assert_eq!(action_at(right, LayerId::Letters), Action::Special(Special::Backspace));
    }

    #[test]
    fn space_bar_is_reachable_from_the_middle() {
        let grid = us_letters();
        let g = Cursor { row: 2, col: 5, sticky_x2: grid.rows[2][5].center2() };
        let space = walk(&grid, g, &[Dir::Down, Dir::Down]);
        assert_eq!(action_at(space, LayerId::Letters), Action::Space);
    }

    #[test]
    fn clamp_keeps_position_across_layers() {
        let letters = us_letters();
        let symbols = Grid::from_layer(layout::default_layout().layer(LayerId::Symbols));
        let cursor = Cursor { row: 2, col: 3, sticky_x2: letters.rows[2][3].center2() };
        let clamped = clamp(&symbols, cursor);
        assert_eq!(clamped.row, 2);
        let cell = symbols.rows[2][clamped.col];
        assert!(cell.start * 2 <= cursor.sticky_x2 && cursor.sticky_x2 < (cell.start + cell.width) * 2);
    }

    #[test]
    fn spacers_are_skipped() {
        let grid = Grid {
            rows: vec![vec![
                Cell { start: 0, width: 4, selectable: true },
                Cell { start: 4, width: 4, selectable: false },
                Cell { start: 8, width: 4, selectable: true },
            ]],
        };
        let start = Cursor { row: 0, col: 0, sticky_x2: 4 };
        assert_eq!(walk(&grid, start, &[Dir::Right]).col, 2);
        assert_eq!(nearest_in_row(&grid.rows[0], 13), 2, "a column over a spacer snaps to the nearest real key");
    }
}
