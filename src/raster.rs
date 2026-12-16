//! Single-channel images with the few operations the pipeline needs.

use std::path::Path;

use nalgebra::Vector2;

use crate::{
    error::{Error, Result},
    geometry::Intrinsics,
    num::{float, index, level16, single},
    parallel,
};

/// A row-major single-channel image.
#[derive(Debug, Clone, PartialEq)]
pub struct Raster {
    /// Width in pixels.
    pub width: usize,
    /// Height in pixels.
    pub height: usize,
    /// Samples in row-major order; always `width * height` long.
    pub data: Vec<f32>,
}

impl Raster {
    /// Creates an image with every sample set to `value`.
    #[must_use]
    pub fn filled(width: usize, height: usize, value: f32) -> Self {
        Self {
            width,
            height,
            data: vec![value; width * height],
        }
    }

    /// Samples at a fractional position with bilinear weights, clamping to the image border.
    #[must_use]
    pub fn sample(&self, column: f64, row: f64) -> f32 {
        let column = column.clamp(0.0, float(self.width - 1));
        let row = row.clamp(0.0, float(self.height - 1));
        let (left, top) = (index(column), index(row));
        let (right, bottom) = (
            (left + 1).min(self.width - 1),
            (top + 1).min(self.height - 1),
        );
        let (across, down) = (single(column.fract()), single(row.fract()));
        let at = |x: usize, y: usize| self.data[y * self.width + x];

        let upper = at(left, top).mul_add(1.0 - across, at(right, top) * across);
        let lower = at(left, bottom).mul_add(1.0 - across, at(right, bottom) * across);

        upper.mul_add(1.0 - down, lower * down)
    }

    /// Samples the image at every position of a map, such as that of [`undistortion`].
    #[must_use]
    pub fn resample(&self, map: &[Vector2<f64>]) -> Self {
        Self {
            data: map
                .iter()
                .map(|position| self.sample(position.x, position.y))
                .collect(),
            ..*self
        }
    }

    /// Writes a 16-bit PNG in which `full_scale` maps to white.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Image`] if the file cannot be written.
    ///
    /// # Panics
    ///
    /// Panics if `data` does not match the dimensions.
    pub fn save_png(&self, path: &Path, full_scale: f64) -> Result<()> {
        let samples: Vec<u16> = self
            .data
            .iter()
            .map(|&value| level16(f64::from(value) / full_scale * f64::from(u16::MAX)))
            .collect();
        let image = image::ImageBuffer::<image::Luma<u16>, _>::from_raw(
            dimension(self.width),
            dimension(self.height),
            samples,
        )
        .expect("the buffer always holds width * height samples");

        image.save(path).map_err(Error::image(path))
    }

    /// Reads a grey PNG, mapping white to `full_scale`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Image`] if the file is missing or not a readable image.
    pub fn load_png(path: &Path, full_scale: f64) -> Result<Self> {
        let image = image::open(path).map_err(Error::image(path))?.into_luma16();
        let (width, height) = (image.width() as usize, image.height() as usize);
        let scale = single(full_scale / f64::from(u16::MAX));
        let data = image
            .into_raw()
            .into_iter()
            .map(|sample| f32::from(sample) * scale)
            .collect();

        Ok(Self {
            width,
            height,
            data,
        })
    }
}

/// For every pixel of an ideal lens, the position at which the real camera saw the same ray.
#[must_use]
pub fn undistortion(camera: &Intrinsics) -> Vec<Vector2<f64>> {
    let ideal = camera.ideal();

    parallel::map(camera.width * camera.height, |pixel| {
        let (column, row) = (pixel % camera.width, pixel / camera.width);
        camera.project(&ideal.ray(float(column), float(row)))
    })
}

/// Converts an image dimension to the type the codec expects.
///
/// # Panics
///
/// Panics above 2^32 pixels, which no supported camera reaches.
#[must_use]
pub fn dimension(pixels: usize) -> u32 {
    u32::try_from(pixels).expect("image dimensions fit in 32 bits")
}

/// Keeps only the largest 4-connected region of a row-major mask.
///
/// Stray bright pixels outside the object would otherwise form islands whose relative depth is
/// undefined.
#[must_use]
pub fn largest_region(mask: &[bool], width: usize) -> Vec<bool> {
    let mut label = vec![0_usize; mask.len()];
    let mut best = (0, 0);
    let mut next = 0;

    for start in 0..mask.len() {
        if mask[start] && label[start] == 0 {
            next += 1;
            let size = flood(mask, width, start, next, &mut label);
            best = best.max((size, next));
        }
    }

    label
        .iter()
        .map(|&region| region != 0 && region == best.1)
        .collect()
}

/// Labels the region that contains `start` and returns its size in pixels.
fn flood(mask: &[bool], width: usize, start: usize, region: usize, label: &mut [usize]) -> usize {
    let mut pending = vec![start];
    let mut size = 0;
    label[start] = region;

    while let Some(pixel) = pending.pop() {
        size += 1;

        for neighbour in neighbours(pixel, width, mask.len()).into_iter().flatten() {
            if mask[neighbour] && label[neighbour] == 0 {
                label[neighbour] = region;
                pending.push(neighbour);
            }
        }
    }

    size
}

/// The left, right, upper and lower neighbours of a pixel, `None` beyond the border.
#[must_use]
pub fn neighbours(pixel: usize, width: usize, len: usize) -> [Option<usize>; 4] {
    let column = pixel % width;

    [
        (column > 0).then(|| pixel - 1),
        (column + 1 < width).then_some(pixel + 1),
        pixel.checked_sub(width),
        (pixel + width < len).then_some(pixel + width),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only the bigger of two separate regions survives.
    #[test]
    fn largest_region_drops_islands() {
        let mask = [true, false, true, false, false, true];

        assert_eq!(
            largest_region(&mask, 3),
            [false, false, true, false, false, true]
        );
    }

    /// Interpolation is exact on a linear ramp and clamps outside the image.
    #[test]
    fn sample_interpolates_and_clamps() {
        let ramp = Raster {
            width: 2,
            height: 2,
            data: vec![0.0, 1.0, 2.0, 3.0],
        };

        assert!((ramp.sample(0.5, 0.5) - 1.5).abs() < 1e-6);
        assert!((ramp.sample(9.0, 9.0) - 3.0).abs() < 1e-6);
    }
}
