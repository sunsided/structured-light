//! Camera response from coverage patterns.
//!
//! The monitor lights the scene with stripes that cover a known share of its pixels. The light
//! reaching any point is then that share times a gain of the point, plus whatever ambient light
//! there is. Fitting one curve that makes this true for thousands of pixels at once recovers the
//! camera's response without any reference object; the method is Debevec and Malik's, with
//! coverage in place of exposure time.
//!
//! Two extra patterns check the result independently: the left and the right half of the screen
//! together must give the same light as the whole screen.

use serde::{Deserialize, Serialize};

use crate::{
    error::{Error, Result},
    num::{float, index},
    pattern::Pattern,
    radiometry::Response,
    raster::Raster,
};

/// Coverage steps: [`Pattern::Stripes`] lights `step / STEPS` of the screen.
pub const STEPS: u8 = 16;
/// Step shown repeatedly, to notice when the camera changes its gain.
const REFERENCE: u8 = 8;
/// The other steps, shuffled so that a slow drift does not look like a curve.
const ORDER: [u8; 16] = [3, 12, 1, 15, 6, 10, 0, 14, 5, 9, 2, 13, 7, 11, 4, 16];
/// Most pixels used for the fit.
const PIXELS: usize = 3000;
/// Smallest difference between white and black, in camera levels, for a pixel to be used.
const CONTRAST: f32 = 15.0;
/// Rounds of alternating between curve and pixels.
const ROUNDS: usize = 60;
/// Weight of the curve's smoothness relative to the data.
const SMOOTHNESS: f64 = 1e-2;
/// Largest tolerated drift and inconsistency, as a share of the full-screen signal.
const TOLERANCE: f64 = 0.02;

/// Measured response and how well it holds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Radiometry {
    /// The fitted curve.
    pub response: Response,
    /// Median mismatch between both halves of the screen and the whole, as a share of the
    /// whole.
    pub mismatch: f64,
    /// Highest level that was measured, as a share of the range from black to clip.
    pub range: f64,
}

/// Patterns to show, in order.
#[must_use]
pub fn sequence() -> Vec<Pattern> {
    let (first, second) = ORDER.split_at(ORDER.len() / 2);
    let reference = Pattern::Stripes(REFERENCE);

    [Pattern::Black, reference]
        .into_iter()
        .chain(first.iter().map(|&step| Pattern::Stripes(step)))
        .chain([reference])
        .chain(second.iter().map(|&step| Pattern::Stripes(step)))
        .chain([reference, Pattern::LeftHalf, Pattern::RightHalf])
        .collect()
}

/// Share of the screen a pattern lights, for the patterns that take part in the fit.
fn coverage(pattern: Pattern) -> Option<f64> {
    match pattern {
        Pattern::Black => Some(0.0),
        Pattern::Stripes(step) => Some(f64::from(step) / f64::from(STEPS)),
        _ => None,
    }
}

/// One image per pattern of [`sequence`].
struct Images<'a> {
    /// The patterns.
    patterns: &'a [Pattern],
    /// The images, in the same order.
    images: &'a [Raster],
}

impl Images<'_> {
    /// The first image of `pattern`.
    fn of(&self, pattern: Pattern) -> Result<&Raster> {
        self.patterns
            .iter()
            .position(|&shown| shown == pattern)
            .map(|position| &self.images[position])
            .ok_or_else(|| Error::Unsolvable(format!("the image of {pattern:?} is missing")))
    }

    /// Levels of one pixel in every image of `pattern`.
    fn all(&self, pattern: Pattern, pixel: usize) -> impl Iterator<Item = f64> {
        self.patterns
            .iter()
            .zip(self.images)
            .filter(move |(shown, _)| **shown == pattern)
            .map(move |(_, image)| f64::from(image.data[pixel]))
    }
}

/// Fits the response to images taken under the patterns of [`sequence`].
///
/// # Errors
///
/// Returns [`Error::Unsolvable`] if images are missing, too few pixels are lit, the brightness
/// drifted, or the fitted curve is not monotone.
pub fn fit(patterns: &[Pattern], images: &[Raster]) -> Result<Radiometry> {
    let images = Images { patterns, images };
    let pixels = usable_pixels(&images)?;
    let samples: Vec<Vec<(f64, f64)>> = pixels
        .iter()
        .map(|&pixel| pixel_samples(&images, pixel))
        .collect();

    let mut response = Response::nominal();
    let pins = pins(&response, &samples);
    for _ in 0..ROUNDS {
        let gains: Vec<_> = samples
            .iter()
            .map(|samples| regress(&response, samples))
            .collect();
        response.curve = refit_curve(&response, &samples, &gains, pins)?;
    }

    normalise(&mut response.curve)?;
    make_monotone(&mut response.curve)?;
    check_drift(&response, &images, &pixels)?;
    let mismatch = mismatch(&response, &images, &pixels)?;
    if mismatch > TOLERANCE {
        return Err(Error::Unsolvable(format!(
            "both halves of the screen and the whole disagree by {:.1} %: keep the scene still \
             and the room dark",
            mismatch * 100.0
        )));
    }
    let range = samples
        .iter()
        .flatten()
        .map(|&(_, level)| (level - response.black) / (response.clip - response.black))
        .fold(0.0, f64::max);

    Ok(Radiometry {
        response,
        mismatch,
        range,
    })
}

/// Pixels that are lit well enough by the whole screen, spread evenly over the image.
fn usable_pixels(images: &Images<'_>) -> Result<Vec<usize>> {
    let black = images.of(Pattern::Black)?;
    let white = images.of(Pattern::Stripes(STEPS))?;
    let nominal = Response::nominal();

    let lit: Vec<usize> = (0..white.data.len())
        .filter(|&pixel| {
            white.data[pixel] - black.data[pixel] >= CONTRAST
                || nominal.is_clipped(f64::from(white.data[pixel]))
        })
        .collect();
    if lit.len() < 50 {
        return Err(Error::Unsolvable(
            "too little of the image is lit: point the camera at something within 60 cm of the \
             screen"
                .to_owned(),
        ));
    }

    let stride = lit.len().div_ceil(PIXELS);
    Ok(lit.into_iter().step_by(stride).collect())
}

/// Coverage and level of every unclipped image of a pixel.
fn pixel_samples(images: &Images<'_>, pixel: usize) -> Vec<(f64, f64)> {
    let nominal = Response::nominal();

    images
        .patterns
        .iter()
        .zip(images.images)
        .filter_map(|(&pattern, image)| Some((coverage(pattern)?, f64::from(image.data[pixel]))))
        .filter(|&(_, level)| !nominal.is_clipped(level))
        .collect()
}

/// Gain and ambient light of one pixel under the current curve: the line through its decoded
/// samples over coverage. `None` if the samples do not determine a line.
fn regress(response: &Response, samples: &[(f64, f64)]) -> Option<(f64, f64)> {
    let count = float(samples.len());
    let (mut sx, mut sy, mut sxx, mut sxy) = (0.0, 0.0, 0.0, 0.0);

    for &(coverage, level) in samples {
        let light = response.decode(level);
        sx += coverage;
        sy += light;
        sxx += coverage * coverage;
        sxy += coverage * light;
    }

    let determinant = count * sxx - sx * sx;
    if samples.len() < 4 || determinant <= f64::EPSILON {
        return None;
    }
    let gain = (count * sxy - sx * sy) / determinant;

    Some((gain, (sy - gain * sx) / count))
}

/// Position of a level between the knots of `response`: lower knot and weight of the upper one.
fn knot(response: &Response, level: f64) -> (usize, f64) {
    let intervals = response.curve.len() - 1;
    let position =
        ((level - response.black) / (response.clip - response.black)).min(1.0) * float(intervals);
    let lower = index(position.max(0.0)).min(intervals - 1);

    (lower, position - float(lower))
}

/// Two knots, with their values, that fix the scale and offset of the curve during the fit.
///
/// Gains and ambient light absorb any scale and offset of the curve, so the data determine its
/// shape only. Pinning two well-measured knots fixes the rest; pinning the unmeasured ends instead
/// would bend the curve towards them.
fn pins(response: &Response, samples: &[Vec<(f64, f64)>]) -> Pins {
    let mut levels: Vec<f64> = samples.iter().flatten().map(|&(_, level)| level).collect();
    levels.sort_by(f64::total_cmp);
    let at = |share: f64| levels[index(share * float(levels.len() - 1))];
    let intervals = response.curve.len() - 1;
    let low = knot(response, at(0.1)).0.clamp(1, intervals - 2);
    let high = knot(response, at(0.9)).0.clamp(low + 1, intervals - 1);

    [(low, response.curve[low]), (high, response.curve[high])]
}

/// Knots with fixed values.
type Pins = [(usize, f64); 2];

/// Least-squares curve for fixed pixel gains, with the `pins` held.
fn refit_curve(
    response: &Response,
    samples: &[Vec<(f64, f64)>],
    gains: &[Option<(f64, f64)>],
    pins: Pins,
) -> Result<Vec<f64>> {
    let knots = response.curve.len();
    let unknowns = Unknowns { pins };
    let mut normal = nalgebra::DMatrix::<f64>::zeros(knots - 2, knots - 2);
    let mut right = nalgebra::DVector::<f64>::zeros(knots - 2);
    let mut count = 0.0;

    for (samples, gain) in samples.iter().zip(gains) {
        let Some((gain, ambient)) = gain else {
            continue;
        };
        for &(coverage, level) in samples {
            let (lower, upper_weight) = knot(response, level);
            let terms = [(lower, 1.0 - upper_weight), (lower + 1, upper_weight)];
            let target = gain.mul_add(coverage, *ambient);
            unknowns.add(&mut normal, &mut right, &terms, target);
            count += 1.0;
        }
    }

    let weight = SMOOTHNESS * count / float(knots);
    for middle in 1..knots - 1 {
        let terms = [
            (middle - 1, weight),
            (middle, -2.0 * weight),
            (middle + 1, weight),
        ];
        unknowns.add(&mut normal, &mut right, &terms, 0.0);
    }

    let solution = normal
        .cholesky()
        .ok_or_else(|| Error::Unsolvable("the response curve is undetermined".to_owned()))?
        .solve(&right);

    Ok((0..knots)
        .map(|knot| unknowns.value(knot, &solution))
        .collect())
}

/// Numbering of the knots that are not pinned.
struct Unknowns {
    /// The knots with fixed values.
    pins: Pins,
}

impl Unknowns {
    /// Position of `knot` among the unknowns, or `None` if it is pinned.
    fn position(&self, knot: usize) -> Option<usize> {
        let [(low, _), (high, _)] = self.pins;
        let before = usize::from(knot > low) + usize::from(knot > high);

        (knot != low && knot != high).then(|| knot - before)
    }

    /// Value of a knot from the solution.
    fn value(&self, knot: usize, solution: &nalgebra::DVector<f64>) -> f64 {
        self.position(knot).map_or_else(
            || {
                self.pins
                    .iter()
                    .find(|(pinned, _)| *pinned == knot)
                    .map_or(0.0, |(_, value)| *value)
            },
            |position| solution[position],
        )
    }

    /// Adds the equation `Σ weight · curve[knot] = target` to the normal equations, moving pinned
    /// knots to the right-hand side.
    fn add(
        &self,
        normal: &mut nalgebra::DMatrix<f64>,
        right: &mut nalgebra::DVector<f64>,
        terms: &[(usize, f64)],
        target: f64,
    ) {
        let pinned: f64 = self
            .pins
            .iter()
            .map(|&(pin, value)| {
                terms
                    .iter()
                    .filter(|(knot, _)| *knot == pin)
                    .map(|(_, weight)| weight * value)
                    .sum::<f64>()
            })
            .sum();
        let target = target - pinned;
        let free = terms
            .iter()
            .filter_map(|&(knot, weight)| Some((self.position(knot)?, weight)));

        for (row, row_weight) in free.clone() {
            right[row] += row_weight * target;
            for (column, column_weight) in free.clone() {
                normal[(row, column)] += row_weight * column_weight;
            }
        }
    }
}

/// Scales and shifts the curve so that it runs from 0 at black to 1 at the clip level.
fn normalise(curve: &mut [f64]) -> Result<()> {
    let (first, last) = (curve[0], curve[curve.len() - 1]);
    if last - first <= f64::EPSILON {
        return Err(Error::Unsolvable(
            "the camera did not see the light change".to_owned(),
        ));
    }

    for value in curve {
        *value = (*value - first) / (last - first);
    }

    Ok(())
}

/// Removes small dips from the curve; fails if it falls noticeably anywhere.
fn make_monotone(curve: &mut [f64]) -> Result<()> {
    let mut highest = f64::NEG_INFINITY;

    for value in curve {
        if *value < highest - TOLERANCE {
            return Err(Error::Unsolvable(
                "the measured response falls with more light; keep the scene still".to_owned(),
            ));
        }
        highest = highest.max(*value);
        *value = highest;
    }

    Ok(())
}

/// Median of a list, or 0 for an empty one.
fn median(mut values: Vec<f64>) -> f64 {
    if values.is_empty() {
        return 0.0;
    }

    let middle = values.len() / 2;
    *values.select_nth_unstable_by(middle, f64::total_cmp).1
}

/// Signal of a pixel under the whole screen, after decoding: white minus black.
fn signal(response: &Response, images: &Images<'_>, pixel: usize) -> Result<f64> {
    let white = images.of(Pattern::Stripes(STEPS))?.data[pixel];
    let black = images.of(Pattern::Black)?.data[pixel];

    Ok(response.decode(f64::from(white)) - response.decode(f64::from(black)))
}

/// Fails if the repeated reference pattern changed by more than the tolerance.
fn check_drift(response: &Response, images: &Images<'_>, pixels: &[usize]) -> Result<()> {
    let mut drifts = Vec::with_capacity(pixels.len());

    for &pixel in pixels {
        let decoded: Vec<f64> = images
            .all(Pattern::Stripes(REFERENCE), pixel)
            .map(|level| response.decode(level))
            .collect();
        let spread = decoded.iter().copied().fold(f64::NEG_INFINITY, f64::max)
            - decoded.iter().copied().fold(f64::INFINITY, f64::min);
        drifts.push(spread / signal(response, images, pixel)?.max(f64::EPSILON));
    }

    let drift = median(drifts);
    if drift > TOLERANCE {
        return Err(Error::Unsolvable(format!(
            "the brightness drifted by {:.1} %: the camera may adjust its gain, or the room \
             light changed",
            drift * 100.0
        )));
    }

    Ok(())
}

/// Median mismatch between left plus right half and the whole screen, as a share of the whole.
fn mismatch(response: &Response, images: &Images<'_>, pixels: &[usize]) -> Result<f64> {
    let decode = |pattern, pixel: usize| -> Result<f64> {
        Ok(response.decode(f64::from(images.of(pattern)?.data[pixel])))
    };
    let nominal = Response::nominal();
    let white = images.of(Pattern::Stripes(STEPS))?;
    let mut mismatches = Vec::with_capacity(pixels.len());

    for &pixel in pixels {
        if nominal.is_clipped(f64::from(white.data[pixel])) {
            continue;
        }
        let halves = decode(Pattern::LeftHalf, pixel)? + decode(Pattern::RightHalf, pixel)?;
        let whole = decode(Pattern::Stripes(STEPS), pixel)? + decode(Pattern::Black, pixel)?;
        mismatches
            .push((halves - whole).abs() / signal(response, images, pixel)?.max(f64::EPSILON));
    }

    Ok(median(mismatches))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::num::single;

    /// Linear light to camera level for a camera with a plain power-law response.
    fn encode(light: f64) -> f64 {
        light.clamp(0.0, 1.0).powf(1.0 / 1.8).mul_add(219.0, 16.0)
    }

    /// Images of a scene whose brightest pixel receives `peak` light under the whole screen, under
    /// every pattern of the sequence, scaled per pattern by `drift`, with uniform noise of
    /// `noise` levels either way.
    fn scene(peak: f64, noise: f64, drift: impl Fn(usize) -> f64) -> (Vec<Pattern>, Vec<Raster>) {
        let patterns = sequence();
        let (width, height) = (64, 48);
        let images = patterns
            .iter()
            .enumerate()
            .map(|(number, &pattern)| {
                let mut image = Raster::filled(width, height, 0.0);
                for (pixel, value) in image.data.iter_mut().enumerate() {
                    let gain = peak * (0.02 + 0.98 * float(pixel) / float(width * height));
                    let left = 0.3 + 0.4 * float(pixel % width) / float(width);
                    let share = match pattern {
                        Pattern::LeftHalf => left,
                        Pattern::RightHalf => 1.0 - left,
                        other => coverage(other).unwrap_or(0.0),
                    };
                    let noise = noise * (2.0 * hash(pixel * 31 + number) - 1.0);
                    let light = (gain * share).mul_add(drift(number), 0.000_5);
                    *value = single((encode(light) + noise).round());
                }
                image
            })
            .collect();

        (patterns, images)
    }

    /// Pseudo-random value from 0 to 1.
    fn hash(seed: usize) -> f64 {
        let mixed = (seed as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        f64::from(u32::try_from(mixed >> 32).expect("32 bits")) / f64::from(u32::MAX)
    }

    /// A power-law camera is recovered within one percent of full scale.
    #[test]
    fn recovers_power_law() {
        let (patterns, images) = scene(1.05, 0.2, |_| 1.0);
        let measured = fit(&patterns, &images).expect("the scene is steady");

        for level in (20..230).step_by(10) {
            let level = f64::from(level);
            let truth = ((level - 16.0) / 219.0).powf(1.8);
            let decoded = measured.response.decode(level);
            assert!(
                (decoded - truth).abs() < 0.01,
                "{level}: {decoded} instead of {truth}"
            );
        }
        assert!(measured.mismatch < TOLERANCE, "{measured:?}");
    }

    /// A camera that brightens during the measurement is caught.
    #[test]
    fn notices_drift() {
        let (patterns, images) = scene(1.05, 0.2, |number| 1.0 + 0.004 * float(number));

        let error = fit(&patterns, &images).expect_err("the drift is too large");
        assert!(error.to_string().contains("drifted"), "{error}");
    }

    /// With the exposure that the capture uses, which leaves the top of the range unmeasured,
    /// and realistic noise, decoded light is still proportional to coverage within one percent.
    #[test]
    fn linear_at_capture_exposure() {
        let (patterns, images) = scene(0.7, 0.5, |_| 1.0);
        let measured = fit(&patterns, &images).expect("the scene is steady");
        let decode = |level: f64| measured.response.decode(level);
        let truth = |level: f64| ((level - 16.0) / 219.0).powf(1.8);

        let top = encode(0.7);
        let (low, high) = (20.0, top);
        let scale = (decode(high) - decode(low)) / (truth(high) - truth(low));
        for level in (20..index(top)).step_by(5) {
            let level = float(level);
            let expected = (truth(level) - truth(low)).mul_add(scale, decode(low));
            let error = (decode(level) - expected).abs() / (decode(high) - decode(low));
            assert!(error < 0.01, "{level}: off by {error}");
        }
        println!("{measured:?}");
    }
}
