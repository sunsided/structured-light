//! Levenberg-Marquardt least squares with a numerical Jacobian.
//!
//! Good enough for the few dozen parameters of a calibration; the Jacobian costs one residual
//! evaluation per parameter.

use nalgebra::{DMatrix, DVector};

/// Iterations after which the search stops even if it still improves.
const ITERATIONS: usize = 100;
/// Attempts with a growing damping before an iteration counts as stuck.
const ATTEMPTS: usize = 12;
/// Relative cost decrease below which the search has converged.
const CONVERGED: f64 = 1e-12;

/// Result of [`minimise`].
#[derive(Debug, Clone)]
pub struct Fit {
    /// The best parameters found.
    pub parameters: DVector<f64>,
    /// Root mean square of the residuals at [`Self::parameters`].
    pub rms: f64,
}

/// Minimises the sum of squared `residuals`, starting at `start`.
///
/// `residuals` must return a vector of the same length for every parameter vector.
pub fn minimise(start: DVector<f64>, residuals: impl Fn(&DVector<f64>) -> DVector<f64>) -> Fit {
    let mut parameters = start;
    let mut current = residuals(&parameters);
    let mut cost = current.norm_squared();
    let mut damping = 1e-3;

    for _ in 0..ITERATIONS {
        let jacobian = jacobian(&residuals, &parameters, &current);
        let normal = jacobian.tr_mul(&jacobian);
        let gradient = jacobian.tr_mul(&current);
        let Some((next, next_residuals, next_cost)) = (0..ATTEMPTS).find_map(|_| {
            let attempt = step(&normal, &gradient, damping).map(|step| &parameters - step);
            let candidate = attempt.and_then(|candidate| {
                let candidate_residuals = residuals(&candidate);
                let candidate_cost = candidate_residuals.norm_squared();
                (candidate_cost < cost).then_some((candidate, candidate_residuals, candidate_cost))
            });
            if candidate.is_none() {
                damping *= 10.0;
            }
            candidate
        }) else {
            break;
        };

        let decrease = (cost - next_cost) / cost.max(f64::MIN_POSITIVE);
        (parameters, current, cost) = (next, next_residuals, next_cost);
        damping = (damping / 10.0).max(1e-15);
        if decrease < CONVERGED {
            break;
        }
    }

    let count = current.len().max(1);
    Fit {
        parameters,
        rms: (cost / f64::from(u32::try_from(count).unwrap_or(u32::MAX))).sqrt(),
    }
}

/// Solves the damped normal equations, or returns `None` if they are singular.
fn step(normal: &DMatrix<f64>, gradient: &DVector<f64>, damping: f64) -> Option<DVector<f64>> {
    let mut damped = normal.clone();
    for index in 0..damped.nrows() {
        damped[(index, index)] += damping * normal[(index, index)].max(1e-12);
    }

    damped.cholesky().map(|factor| factor.solve(gradient))
}

/// Derivatives of the residuals by forward differences.
fn jacobian(
    residuals: &impl Fn(&DVector<f64>) -> DVector<f64>,
    parameters: &DVector<f64>,
    current: &DVector<f64>,
) -> DMatrix<f64> {
    let mut jacobian = DMatrix::zeros(current.len(), parameters.len());

    for column in 0..parameters.len() {
        let delta = 1e-7 * parameters[column].abs().max(1.0);
        let mut moved = parameters.clone();
        moved[column] += delta;
        jacobian.set_column(column, &((residuals(&moved) - current) / delta));
    }

    jacobian
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fits the Rosenbrock valley, a classic hard case, from a poor start.
    #[test]
    fn finds_rosenbrock_minimum() {
        let fit = minimise(DVector::from_vec(vec![-1.2, 1.0]), |p| {
            DVector::from_vec(vec![10.0 * (p[1] - p[0] * p[0]), 1.0 - p[0]])
        });

        assert!((fit.parameters[0] - 1.0).abs() < 1e-6, "{}", fit.parameters);
        assert!((fit.parameters[1] - 1.0).abs() < 1e-6, "{}", fit.parameters);
        assert!(fit.rms < 1e-6);
    }
}
