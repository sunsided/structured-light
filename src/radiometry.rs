//! Conversion between camera levels and linear light.

use serde::{Deserialize, Serialize};

use crate::num::{float, index};

/// Number of intervals in a response curve.
const INTERVALS: usize = 32;

/// Share of the usable range above which a sample counts as clipped.
///
/// Averaging several noisy frames pulls a clipped pixel slightly below the clip level, so the
/// threshold sits a little lower.
const CLIP_MARGIN: f64 = 0.985;

/// Monotone mapping from camera levels (0 to 255) to linear light (0 to 1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Response {
    /// Level the camera reports for no light.
    pub black: f64,
    /// Level at which the camera saturates.
    pub clip: f64,
    /// Linear light at evenly spaced levels from black to clip; ascending from 0 to 1.
    pub curve: Vec<f64>,
}

impl Response {
    /// The sRGB curve on the limited video range 16 to 235, for use before calibration.
    #[must_use]
    pub fn nominal() -> Self {
        Self {
            black: 16.0,
            clip: 235.0,
            curve: (0..=INTERVALS)
                .map(|knot| srgb_to_linear(float(knot) / float(INTERVALS)))
                .collect(),
        }
    }

    /// Position of a level between black (0) and clip (1).
    fn fraction(&self, level: f64) -> f64 {
        (level - self.black) / (self.clip - self.black)
    }

    /// Whether a level is too close to the clip level to be trusted.
    #[must_use]
    pub fn is_clipped(&self, level: f64) -> bool {
        self.fraction(level) >= CLIP_MARGIN
    }

    /// Converts a camera level to linear light.
    ///
    /// Levels slightly below black give slightly negative light, so that noise around black
    /// averages to zero instead of to a positive offset.
    #[must_use]
    pub fn decode(&self, level: f64) -> f64 {
        let position = self.fraction(level).min(1.0) * float(self.curve.len() - 1);
        let knot = index(position).min(self.curve.len() - 2);
        let (low, high) = (self.curve[knot], self.curve[knot + 1]);

        (high - low).mul_add(position - float(knot), low)
    }

    /// Converts linear light to the camera level that reports it; the inverse of
    /// [`Self::decode`].
    #[must_use]
    pub fn encode(&self, light: f64) -> f64 {
        let light = light.clamp(0.0, 1.0);
        let knot = self
            .curve
            .partition_point(|&value| value <= light)
            .clamp(1, self.curve.len() - 1);
        let (low, high) = (self.curve[knot - 1], self.curve[knot]);
        let within = (light - low) / (high - low).max(f64::EPSILON);
        let fraction = (float(knot - 1) + within) / float(self.curve.len() - 1);

        fraction.mul_add(self.clip - self.black, self.black)
    }
}

/// Decodes a display or camera value from 0 to 1 with the sRGB transfer function.
#[must_use]
pub fn srgb_to_linear(value: f64) -> f64 {
    if value <= 0.040_45 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encoding and decoding are inverse over the whole usable range.
    #[test]
    fn decode_inverts_encode() {
        let response = Response::nominal();

        for step in 0..=100 {
            let light = float(step) / 100.0;
            let restored = response.decode(response.encode(light));
            assert!((restored - light).abs() < 1e-9, "{light} became {restored}");
        }
    }

    /// Limited-range video saturates at 235, not at 255.
    #[test]
    fn limited_range_clips_early() {
        let response = Response::nominal();

        assert!(response.is_clipped(235.0));
        assert!(!response.is_clipped(225.0));
    }
}
