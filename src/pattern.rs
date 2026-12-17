//! The images shown on the monitor.

use serde::{Deserialize, Serialize};

use crate::num::float;

/// Division of the screen into equally sized area lights.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grid {
    /// Number of cells side by side.
    pub columns: usize,
    /// Number of cells on top of each other.
    pub rows: usize,
}

impl Grid {
    /// The default of 24 nearly square cells on a 32:9 screen.
    pub const DEFAULT: Self = Self {
        columns: 8,
        rows: 3,
    };

    /// Half as many cells, each twice as bright, for subjects that cannot hold still for long.
    pub const FAST: Self = Self {
        columns: 4,
        rows: 3,
    };

    /// A cell near the middle of the screen, which usually lights the object best.
    #[must_use]
    pub fn centre(self) -> usize {
        self.columns * (self.rows / 2) + self.columns / 2
    }

    /// Number of cells.
    #[must_use]
    pub fn cells(self) -> usize {
        self.columns * self.rows
    }

    /// Normalised screen area of a cell, counted row by row from the top left.
    #[must_use]
    pub fn area(self, cell: usize) -> Area {
        let (column, row) = (cell % self.columns, cell / self.columns);
        let (width, height) = (1.0 / float(self.columns), 1.0 / float(self.rows));

        Area {
            left: float(column) * width,
            top: float(row) * height,
            width,
            height,
        }
    }
}

/// An axis-aligned part of the screen in normalised coordinates from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    /// Left edge.
    pub left: f64,
    /// Upper edge.
    pub top: f64,
    /// Horizontal extent.
    pub width: f64,
    /// Vertical extent.
    pub height: f64,
}

/// One image on the monitor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pattern {
    /// The whole screen dark, to measure stray light.
    Black,
    /// The whole screen lit, to set the exposure and measure latency.
    White,
    /// One cell of the capture's [`Grid`] lit, the rest dark.
    Cell(usize),
    /// Vertical stripes that light `step` sixteenths of the screen, to measure the camera's
    /// response.
    Stripes(u8),
    /// The left half of the screen lit.
    LeftHalf,
    /// The right half of the screen lit.
    RightHalf,
    /// A checkerboard to calibrate the lens with, see [`crate::calibrate::lens::layout`].
    Board,
}

/// The photometric stereo sequence: every cell once, between two black references.
///
/// Comparing the references reveals ambient light that changed during the capture.
#[must_use]
pub fn photometric_sequence(grid: Grid) -> Vec<Pattern> {
    let cells = (0..grid.cells()).map(Pattern::Cell);

    std::iter::once(Pattern::Black)
        .chain(cells)
        .chain(std::iter::once(Pattern::Black))
        .collect()
}
