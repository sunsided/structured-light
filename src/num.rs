//! Lossy numeric conversions, kept in one place so that each has a stated reason to be safe.

/// Converts an image dimension, index or count to `f64`.
///
/// Exact below 2^53, which is far beyond any pixel count handled here.
#[must_use]
#[expect(
    clippy::cast_precision_loss,
    reason = "counts stay far below 2^53, where the conversion is exact"
)]
pub fn float(value: usize) -> f64 {
    value as f64
}

/// Rounds a measurement to storage precision.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    reason = "f32 carries about 7 digits, well beyond the sensor's precision"
)]
pub fn single(value: f64) -> f32 {
    value as f32
}

/// Truncates a non-negative coordinate to an index; negative and NaN inputs become 0.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "float to integer casts saturate, which is the documented behaviour"
)]
pub fn index(value: f64) -> usize {
    value as usize
}

/// Rounds to the nearest 8-bit level, clamping to 0..=255.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "float to integer casts saturate, which is the documented behaviour"
)]
pub fn level8(value: f64) -> u8 {
    value.round() as u8
}

/// Rounds to the nearest 16-bit level, clamping to 0..=65535.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "float to integer casts saturate, which is the documented behaviour"
)]
pub fn level16(value: f64) -> u16 {
    value.round() as u16
}
