//! Dense, conservative linear Bloch eigensolver for a laterally uniform FDM slab.
//!
//! This crate-internal kernel is an independent CPU realization for small
//! `1 × 1 × Nz` films. It does not publish or select a production stage.

use fullmag_fdm_demag::{
    BlochExchangeLayer, BlochExchangeOperator, BlochLayer, BlochOperatorError, BlochSlabOperator,
};
use nalgebra::{linalg::Schur, Cholesky, DMatrix, DVector};
use num_complex::Complex;
use std::fmt;

const HERMITIAN_TOLERANCE_FACTOR: f64 = 1024.0;
const SCHUR_TOLERANCE_FACTOR: f64 = 8.0;
const SCHUR_ITERATION_FACTOR: usize = 64;
const RELATIVE_MODE_RESIDUAL_LIMIT: f64 = 1.0e-9;

/// Maximum active z cells handled by the dense reference eigensolver.
///
/// The tangent problem has dimension `2 * layers.len()`. Larger films need a
/// matrix-free Krylov implementation and are rejected instead of silently
/// turning this reference kernel into an unbounded allocation.
pub(crate) const MAX_BLOCH_SLAB_EIGEN_LAYERS: usize = 128;

/// One active z cell and its supplied finite equilibrium magnetization.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct BlochSlabEigenLayer {
    pub center_z_m: f64,
    pub thickness_z_m: f64,
    pub saturation_magnetization_a_per_m: f64,
    pub exchange_stiffness_j_per_m: f64,
    pub equilibrium_magnetization: [f64; 3],
}

/// Inputs to the independently executable conservative slab kernel.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BlochSlabEigenRequest {
    pub layers: Vec<BlochSlabEigenLayer>,
    pub cell_size_xy_m: [f64; 2],
    pub wavevector_rad_per_m: [f64; 2],
    pub bias_field_a_per_m: [f64; 3],
    /// `gamma0` in `m / (A s)`, so it multiplies fields in `A/m` directly.
    pub gamma0_m_per_a_s: f64,
    /// Maximum allowed `|m0 × H0|`, in `A/m`.
    pub equilibrium_tolerance_a_per_m: f64,
    /// When false, demagnetization is omitted both at Γ and at the requested k.
    pub include_demag: bool,
}

/// A positive-frequency conservative Bloch mode.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BlochSlabEigenmode {
    pub frequency_rad_per_s: f64,
    /// Unit-magnetization perturbation in Cartesian coordinates, one vector per z cell.
    /// Normalized so `sum_i Ms_i h_i |delta_m_i|^2 = 1`.
    pub magnetization_delta: Vec<[Complex<f64>; 3]>,
    /// Euclidean residual of the original tangent evolution pencil, in `s^-1`.
    pub pencil_residual_l2_per_s: f64,
    /// A posteriori Hermitian residual bound on the frequency, in `rad/s`.
    pub frequency_error_bound_rad_per_s: f64,
}

/// Full positive-frequency spectrum and its equilibrium/stiffness certificates.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BlochSlabEigenSpectrum {
    pub wavevector_rad_per_m: [f64; 2],
    pub equilibrium_torque_max_a_per_m: f64,
    /// Positive stiffness bound corrected for the computed factorization defect.
    pub stiffness_min_eigenvalue_lower_bound_a_per_m: f64,
    /// Maximum absolute defect before roundoff-level Hermitian symmetrization.
    pub weighted_hermiticity_defect_a_per_m: f64,
    pub modes: Vec<BlochSlabEigenmode>,
}

/// Validation, equilibrium, coercivity, and eigensolver failures.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum BlochSlabEigenError {
    EmptyLayerSet,
    TooManyLayers {
        actual: usize,
        maximum: usize,
    },
    InvalidInput {
        parameter: &'static str,
    },
    InvalidEquilibriumMagnetization {
        layer: usize,
    },
    Operator(String),
    NonEquilibrium {
        maximum_torque_a_per_m: f64,
        tolerance_a_per_m: f64,
    },
    NonHermitianStiffness {
        defect: f64,
        tolerance: f64,
    },
    NonHermitianFrequencyOperator {
        defect: f64,
        tolerance: f64,
    },
    NonPositiveStiffness {
        lower_bound_a_per_m: f64,
    },
    EigensolverDidNotConverge {
        operator: &'static str,
    },
    NonRealSpectrum {
        operator: &'static str,
        imaginary_part: f64,
    },
    UnresolvedPositiveSpectrum {
        positive_modes: usize,
        expected: usize,
    },
    UnresolvedFrequencySign {
        frequency_rad_per_s: f64,
        error_bound_rad_per_s: f64,
    },
    InaccurateMode {
        frequency_rad_per_s: f64,
        relative_error_bound: f64,
        relative_pencil_residual: f64,
    },
    NonFiniteDerivedValue {
        parameter: &'static str,
    },
}

impl fmt::Display for BlochSlabEigenError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyLayerSet => formatter.write_str("Bloch slab eigensolver requires at least one layer"),
            Self::TooManyLayers { actual, maximum } => write!(formatter, "Bloch slab eigensolver received {actual} layers, exceeding the dense limit {maximum}"),
            Self::InvalidInput { parameter } => write!(formatter, "Bloch slab eigensolver input {parameter} is outside its valid finite domain"),
            Self::InvalidEquilibriumMagnetization { layer } => write!(formatter, "equilibrium magnetization for layer {layer} must be finite and unit length"),
            Self::Operator(message) => write!(formatter, "Bloch slab field operator rejected its input: {message}"),
            Self::NonEquilibrium { maximum_torque_a_per_m, tolerance_a_per_m } => write!(formatter, "provided Bloch equilibrium is not stationary: maximum |m0 × H0|={maximum_torque_a_per_m} A/m exceeds {tolerance_a_per_m} A/m"),
            Self::NonHermitianStiffness { defect, tolerance } => write!(formatter, "weighted conservative Bloch stiffness is not Hermitian: defect {defect} exceeds tolerance {tolerance}"),
            Self::NonHermitianFrequencyOperator { defect, tolerance } => write!(formatter, "reduced gyrotropic frequency operator is not Hermitian: defect {defect} exceeds tolerance {tolerance}"),
            Self::NonPositiveStiffness { lower_bound_a_per_m } => write!(formatter, "conservative Bloch stiffness is not certified positive definite: lower bound {lower_bound_a_per_m} A/m"),
            Self::EigensolverDidNotConverge { operator } => write!(formatter, "complex Schur eigensolver did not converge for {operator}"),
            Self::NonRealSpectrum { operator, imaginary_part } => write!(formatter, "Hermitian operator {operator} produced an eigenvalue with imaginary part {imaginary_part}"),
            Self::UnresolvedPositiveSpectrum { positive_modes, expected } => write!(formatter, "stable conservative tangent spectrum has {positive_modes} resolved positive modes; expected {expected}"),
            Self::UnresolvedFrequencySign { frequency_rad_per_s, error_bound_rad_per_s } => write!(formatter, "positive-frequency sign is unresolved for {frequency_rad_per_s} ± {error_bound_rad_per_s} rad/s"),
            Self::InaccurateMode { frequency_rad_per_s, relative_error_bound, relative_pencil_residual } => write!(
                formatter,
                "Bloch mode at {frequency_rad_per_s} rad/s exceeds relative residual tolerance {RELATIVE_MODE_RESIDUAL_LIMIT}: frequency bound {relative_error_bound}, pencil residual {relative_pencil_residual}"
            ),
            Self::NonFiniteDerivedValue { parameter } => write!(formatter, "derived Bloch slab eigensolver value {parameter} is not finite"),
        }
    }
}

impl std::error::Error for BlochSlabEigenError {}

impl From<BlochOperatorError> for BlochSlabEigenError {
    fn from(error: BlochOperatorError) -> Self {
        Self::Operator(error.to_string())
    }
}

/// Solve the complete small-slab conservative spectrum at one signed in-plane k.
///
/// The static field is evaluated at Γ from the same exchange/demag
/// realizations as the dynamic field. The tangent stiffness includes the
/// curvature term `m0 · H0`; the gyrotropic pencil uses `gamma0` directly with
/// fields in `A/m` and the `e^(+i omega t)` convention.
pub(crate) fn solve_fdm_bloch_slab(
    request: &BlochSlabEigenRequest,
) -> Result<BlochSlabEigenSpectrum, BlochSlabEigenError> {
    validate_request(request)?;

    let geometries = request
        .layers
        .iter()
        .map(|layer| BlochLayer::new(layer.center_z_m, layer.thickness_z_m))
        .collect::<Vec<_>>();
    let exchange_layers = request
        .layers
        .iter()
        .map(|layer| {
            BlochExchangeLayer::new(
                BlochLayer::new(layer.center_z_m, layer.thickness_z_m),
                layer.saturation_magnetization_a_per_m,
                layer.exchange_stiffness_j_per_m,
                true,
            )
        })
        .collect::<Vec<_>>();

    let exchange_gamma = BlochExchangeOperator::try_new_contiguous(
        &exchange_layers,
        0.0,
        0.0,
        request.cell_size_xy_m[0],
        request.cell_size_xy_m[1],
    )?;
    let exchange_k = BlochExchangeOperator::try_new_contiguous(
        &exchange_layers,
        request.wavevector_rad_per_m[0],
        request.wavevector_rad_per_m[1],
        request.cell_size_xy_m[0],
        request.cell_size_xy_m[1],
    )?;
    let demag_gamma = request
        .include_demag
        .then(|| BlochSlabOperator::try_new(&geometries, 0.0, 0.0))
        .transpose()?;
    let demag_k = request
        .include_demag
        .then(|| {
            BlochSlabOperator::try_new(
                &geometries,
                request.wavevector_rad_per_m[0],
                request.wavevector_rad_per_m[1],
            )
        })
        .transpose()?;

    let equilibrium = request
        .layers
        .iter()
        .map(|layer| {
            layer
                .equilibrium_magnetization
                .map(|component| Complex::new(component, 0.0))
        })
        .collect::<Vec<_>>();
    let equilibrium_magnetization = request
        .layers
        .iter()
        .zip(&equilibrium)
        .map(|(layer, magnetization)| {
            magnetization.map(|component| component * layer.saturation_magnetization_a_per_m)
        })
        .collect::<Vec<_>>();

    let exchange_h0 = exchange_gamma.apply_exchange_field(&equilibrium)?;
    let demag_h0 = demag_gamma
        .as_ref()
        .map(|operator| operator.apply_demag_field(&equilibrium_magnetization))
        .transpose()?;
    let mut tangent_torque_max = 0.0_f64;
    let mut h_parallel = vec![0.0; request.layers.len()];
    for (index, layer) in request.layers.iter().enumerate() {
        let m0 = layer.equilibrium_magnetization;
        let mut h0 = request.bias_field_a_per_m;
        for component in 0..3 {
            h0[component] += exchange_h0[index][component].re;
            if let Some(fields) = &demag_h0 {
                h0[component] += fields[index][component].re;
            }
        }
        if h0.iter().any(|component| !component.is_finite()) {
            return Err(BlochSlabEigenError::NonFiniteDerivedValue {
                parameter: "static effective field",
            });
        }
        let torque = norm3(cross3(m0, h0));
        let parallel = dot3(m0, h0);
        if !torque.is_finite() || !parallel.is_finite() {
            return Err(BlochSlabEigenError::NonFiniteDerivedValue {
                parameter: "equilibrium torque or parallel field",
            });
        }
        tangent_torque_max = tangent_torque_max.max(torque);
        h_parallel[index] = parallel;
    }
    if tangent_torque_max > request.equilibrium_tolerance_a_per_m {
        return Err(BlochSlabEigenError::NonEquilibrium {
            maximum_torque_a_per_m: tangent_torque_max,
            tolerance_a_per_m: request.equilibrium_tolerance_a_per_m,
        });
    }

    let tangent_frames = request
        .layers
        .iter()
        .map(|layer| tangent_frame(layer.equilibrium_magnetization))
        .collect::<Vec<_>>();
    let dimension = 2 * request.layers.len();
    let mut field_stiffness = DMatrix::<Complex<f64>>::zeros(dimension, dimension);

    for source in 0..request.layers.len() {
        for source_axis in 0..2 {
            let mut delta_m = vec![[Complex::new(0.0, 0.0); 3]; request.layers.len()];
            for component in 0..3 {
                delta_m[source][component] =
                    Complex::new(tangent_frames[source][source_axis][component], 0.0);
            }
            let exchange_jvp = exchange_k.apply_exchange_field(&delta_m)?;
            let demag_jvp = if let Some(operator) = &demag_k {
                let delta_magnetization = request
                    .layers
                    .iter()
                    .zip(&delta_m)
                    .map(|(layer, perturbation)| {
                        perturbation
                            .map(|component| component * layer.saturation_magnetization_a_per_m)
                    })
                    .collect::<Vec<_>>();
                Some(operator.apply_demag_field(&delta_magnetization)?)
            } else {
                None
            };
            for destination in 0..request.layers.len() {
                for destination_axis in 0..2 {
                    let mut projected_jvp = Complex::new(0.0, 0.0);
                    for component in 0..3 {
                        let mut field_component = exchange_jvp[destination][component];
                        if let Some(fields) = &demag_jvp {
                            field_component += fields[destination][component];
                        }
                        projected_jvp += field_component
                            * tangent_frames[destination][destination_axis][component];
                    }
                    let row = 2 * destination + destination_axis;
                    let column = 2 * source + source_axis;
                    field_stiffness[(row, column)] = -projected_jvp;
                    if destination == source && destination_axis == source_axis {
                        field_stiffness[(row, column)] +=
                            Complex::new(h_parallel[destination], 0.0);
                    }
                }
            }
        }
    }

    let sqrt_weights = request
        .layers
        .iter()
        .map(|layer| (layer.saturation_magnetization_a_per_m * layer.thickness_z_m).sqrt())
        .collect::<Vec<_>>();
    if sqrt_weights
        .iter()
        .any(|weight| !weight.is_finite() || *weight <= 0.0)
    {
        return Err(BlochSlabEigenError::InvalidInput {
            parameter: "Ms_i * h_i metric weight",
        });
    }
    let mut stiffness = DMatrix::<Complex<f64>>::zeros(dimension, dimension);
    for row in 0..dimension {
        for column in 0..dimension {
            stiffness[(row, column)] =
                field_stiffness[(row, column)] * (sqrt_weights[row / 2] / sqrt_weights[column / 2]);
        }
    }
    let weighted_hermiticity_defect = hermitian_defect(&stiffness);
    let stiffness_scale = matrix_max_abs(&stiffness);
    let hermitian_tolerance = HERMITIAN_TOLERANCE_FACTOR
        * f64::EPSILON
        * dimension as f64
        * stiffness_scale.max(f64::MIN_POSITIVE);
    if !weighted_hermiticity_defect.is_finite() || weighted_hermiticity_defect > hermitian_tolerance
    {
        return Err(BlochSlabEigenError::NonHermitianStiffness {
            defect: weighted_hermiticity_defect,
            tolerance: hermitian_tolerance,
        });
    }
    symmetrize_hermitian(&mut stiffness);

    let cholesky =
        Cholesky::new(stiffness.clone()).ok_or(BlochSlabEigenError::NonPositiveStiffness {
            lower_bound_a_per_m: 0.0,
        })?;
    let lower = cholesky.l();
    // Complex sqrt can return an imaginary square root for a negative pivot.
    if lower.diagonal().iter().any(|pivot| {
        !pivot.re.is_finite()
            || !pivot.im.is_finite()
            || pivot.re <= 0.0
            || pivot.im.abs() > 64.0 * f64::EPSILON * pivot.re
    }) {
        return Err(BlochSlabEigenError::NonPositiveStiffness {
            lower_bound_a_per_m: 0.0,
        });
    }
    let lower_adjoint = lower.adjoint();
    let factor_defect = (&stiffness - &lower * &lower_adjoint).norm();
    let rounding_margin = 64.0 * f64::EPSILON * dimension as f64 * stiffness_scale;
    let stiffness_lower_bound =
        cholesky_inverse_frobenius_lower_bound(&lower) - factor_defect - rounding_margin;
    if !stiffness_lower_bound.is_finite() || stiffness_lower_bound <= 0.0 {
        return Err(BlochSlabEigenError::NonPositiveStiffness {
            lower_bound_a_per_m: stiffness_lower_bound,
        });
    }

    let gyrotropic = tangent_rotation_matrix(request.layers.len());
    let l_h_j_l = &lower_adjoint * &gyrotropic * &lower;
    let mut frequency_operator = l_h_j_l * Complex::new(0.0, -request.gamma0_m_per_a_s);
    let frequency_hermiticity_defect = hermitian_defect(&frequency_operator);
    let frequency_scale = matrix_max_abs(&frequency_operator);
    let frequency_hermitian_tolerance = HERMITIAN_TOLERANCE_FACTOR
        * f64::EPSILON
        * dimension as f64
        * frequency_scale.max(f64::MIN_POSITIVE);
    if !frequency_hermiticity_defect.is_finite()
        || frequency_hermiticity_defect > frequency_hermitian_tolerance
    {
        return Err(BlochSlabEigenError::NonHermitianFrequencyOperator {
            defect: frequency_hermiticity_defect,
            tolerance: frequency_hermitian_tolerance,
        });
    }
    symmetrize_hermitian(&mut frequency_operator);
    let (schur_vectors, schur_form) =
        hermitian_schur(&frequency_operator, "gyrotropic frequency operator")?;

    let eigenvalue_tolerance = HERMITIAN_TOLERANCE_FACTOR
        * f64::EPSILON
        * dimension as f64
        * frequency_scale.max(f64::MIN_POSITIVE);
    let mut positive_indices = Vec::new();
    for index in 0..dimension {
        let value = schur_form[(index, index)];
        if value.im.abs() > eigenvalue_tolerance {
            return Err(BlochSlabEigenError::NonRealSpectrum {
                operator: "gyrotropic frequency operator",
                imaginary_part: value.im,
            });
        }
        if value.re > 0.0 {
            positive_indices.push((index, value));
        }
    }
    positive_indices.sort_by(|left, right| left.1.re.total_cmp(&right.1.re));
    if positive_indices.len() != request.layers.len() {
        return Err(BlochSlabEigenError::UnresolvedPositiveSpectrum {
            positive_modes: positive_indices.len(),
            expected: request.layers.len(),
        });
    }

    let mut modes = Vec::with_capacity(positive_indices.len());
    for (eigen_index, eigenvalue) in positive_indices {
        let frequency = eigenvalue.re;
        let mut y = DVector::<Complex<f64>>::zeros(dimension);
        for row in 0..dimension {
            y[row] = schur_vectors[(row, eigen_index)];
        }
        let schur_product = &frequency_operator * &y;
        let schur_residual = DVector::from_iterator(
            dimension,
            schur_product
                .iter()
                .zip(y.iter())
                .map(|(product, eigenvector)| *product - *eigenvector * frequency),
        );
        let schur_residual_norm = vector_norm(&schur_residual);
        let y_norm = vector_norm(&y);
        if !frequency.is_finite() || !schur_residual_norm.is_finite() || y_norm <= 0.0 {
            return Err(BlochSlabEigenError::NonFiniteDerivedValue {
                parameter: "frequency eigensolution or residual",
            });
        }
        let frequency_error_bound = schur_residual_norm / y_norm;
        if frequency <= frequency_error_bound {
            return Err(BlochSlabEigenError::UnresolvedFrequencySign {
                frequency_rad_per_s: frequency,
                error_bound_rad_per_s: frequency_error_bound,
            });
        }

        let mut x = solve_lower_adjoint(&lower, &y)?;
        let x_norm = vector_norm(&x);
        if !x_norm.is_finite() || x_norm <= 0.0 {
            return Err(BlochSlabEigenError::NonFiniteDerivedValue {
                parameter: "transformed eigenvector norm",
            });
        }
        x /= Complex::new(x_norm, 0.0);

        let stiffness_x = &stiffness * &x;
        let dynamic_x = &gyrotropic * stiffness_x * Complex::new(request.gamma0_m_per_a_s, 0.0);
        let pencil_residual = DVector::from_iterator(
            dimension,
            dynamic_x
                .iter()
                .zip(x.iter())
                .map(|(product, state)| *product - *state * Complex::new(0.0, frequency)),
        );
        let pencil_residual_l2 = vector_norm(&pencil_residual);
        if !pencil_residual_l2.is_finite() {
            return Err(BlochSlabEigenError::NonFiniteDerivedValue {
                parameter: "original tangent pencil residual",
            });
        }

        let relative_error_bound = frequency_error_bound / frequency;
        let relative_pencil_residual = pencil_residual_l2 / frequency;
        if relative_error_bound.max(relative_pencil_residual) > RELATIVE_MODE_RESIDUAL_LIMIT {
            return Err(BlochSlabEigenError::InaccurateMode {
                frequency_rad_per_s: frequency,
                relative_error_bound,
                relative_pencil_residual,
            });
        }

        let mut magnetization_delta = vec![[Complex::new(0.0, 0.0); 3]; request.layers.len()];
        for layer_index in 0..request.layers.len() {
            let q1 = x[2 * layer_index] / sqrt_weights[layer_index];
            let q2 = x[2 * layer_index + 1] / sqrt_weights[layer_index];
            for component in 0..3 {
                magnetization_delta[layer_index][component] = q1
                    * tangent_frames[layer_index][0][component]
                    + q2 * tangent_frames[layer_index][1][component];
            }
        }

        modes.push(BlochSlabEigenmode {
            frequency_rad_per_s: frequency,
            magnetization_delta,
            pencil_residual_l2_per_s: pencil_residual_l2,
            frequency_error_bound_rad_per_s: frequency_error_bound,
        });
    }

    Ok(BlochSlabEigenSpectrum {
        wavevector_rad_per_m: request.wavevector_rad_per_m,
        equilibrium_torque_max_a_per_m: tangent_torque_max,
        stiffness_min_eigenvalue_lower_bound_a_per_m: stiffness_lower_bound,
        weighted_hermiticity_defect_a_per_m: weighted_hermiticity_defect,
        modes,
    })
}

fn validate_request(request: &BlochSlabEigenRequest) -> Result<(), BlochSlabEigenError> {
    if request.layers.is_empty() {
        return Err(BlochSlabEigenError::EmptyLayerSet);
    }
    if request.layers.len() > MAX_BLOCH_SLAB_EIGEN_LAYERS {
        return Err(BlochSlabEigenError::TooManyLayers {
            actual: request.layers.len(),
            maximum: MAX_BLOCH_SLAB_EIGEN_LAYERS,
        });
    }
    if request
        .cell_size_xy_m
        .iter()
        .any(|value| !value.is_finite() || *value <= 0.0)
    {
        return Err(BlochSlabEigenError::InvalidInput {
            parameter: "cell_size_xy_m",
        });
    }
    if request
        .wavevector_rad_per_m
        .iter()
        .any(|value| !value.is_finite())
    {
        return Err(BlochSlabEigenError::InvalidInput {
            parameter: "wavevector_rad_per_m",
        });
    }
    if request
        .bias_field_a_per_m
        .iter()
        .any(|value| !value.is_finite())
    {
        return Err(BlochSlabEigenError::InvalidInput {
            parameter: "bias_field_a_per_m",
        });
    }
    if !request.gamma0_m_per_a_s.is_finite() || request.gamma0_m_per_a_s <= 0.0 {
        return Err(BlochSlabEigenError::InvalidInput {
            parameter: "gamma0_m_per_a_s",
        });
    }
    if !request.equilibrium_tolerance_a_per_m.is_finite()
        || request.equilibrium_tolerance_a_per_m < 0.0
    {
        return Err(BlochSlabEigenError::InvalidInput {
            parameter: "equilibrium_tolerance_a_per_m",
        });
    }
    for (index, layer) in request.layers.iter().enumerate() {
        if !layer.saturation_magnetization_a_per_m.is_finite()
            || layer.saturation_magnetization_a_per_m <= 0.0
        {
            return Err(BlochSlabEigenError::InvalidInput {
                parameter: "saturation_magnetization_a_per_m",
            });
        }
        if !layer.exchange_stiffness_j_per_m.is_finite() || layer.exchange_stiffness_j_per_m < 0.0 {
            return Err(BlochSlabEigenError::InvalidInput {
                parameter: "exchange_stiffness_j_per_m",
            });
        }
        let m = layer.equilibrium_magnetization;
        let norm = norm3(m);
        if m.iter().any(|component| !component.is_finite())
            || !norm.is_finite()
            || (norm - 1.0).abs() > 1.0e-10
        {
            return Err(BlochSlabEigenError::InvalidEquilibriumMagnetization { layer: index });
        }
    }
    Ok(())
}

fn tangent_frame(magnetization: [f64; 3]) -> [[f64; 3]; 2] {
    let axis_index = (0..3)
        .min_by(|left, right| {
            magnetization[*left]
                .abs()
                .total_cmp(&magnetization[*right].abs())
        })
        .unwrap_or(0);
    let mut axis = [0.0; 3];
    axis[axis_index] = 1.0;
    let projection = dot3(axis, magnetization);
    let mut first = [0.0; 3];
    for component in 0..3 {
        first[component] = axis[component] - projection * magnetization[component];
    }
    let length = norm3(first);
    for component in 0..3 {
        first[component] /= length;
    }
    let second = cross3(magnetization, first);
    [first, second]
}

fn tangent_rotation_matrix(layers: usize) -> DMatrix<Complex<f64>> {
    let mut matrix = DMatrix::<Complex<f64>>::zeros(2 * layers, 2 * layers);
    for layer in 0..layers {
        matrix[(2 * layer, 2 * layer + 1)] = Complex::new(-1.0, 0.0);
        matrix[(2 * layer + 1, 2 * layer)] = Complex::new(1.0, 0.0);
    }
    matrix
}

fn hermitian_defect(matrix: &DMatrix<Complex<f64>>) -> f64 {
    let mut defect = 0.0_f64;
    for row in 0..matrix.nrows() {
        for column in 0..matrix.ncols() {
            defect = defect.max((matrix[(row, column)] - matrix[(column, row)].conj()).norm());
        }
    }
    defect
}

fn symmetrize_hermitian(matrix: &mut DMatrix<Complex<f64>>) {
    for row in 0..matrix.nrows() {
        matrix[(row, row)] = Complex::new(matrix[(row, row)].re, 0.0);
        for column in (row + 1)..matrix.ncols() {
            let average = (matrix[(row, column)] + matrix[(column, row)].conj()) * 0.5;
            matrix[(row, column)] = average;
            matrix[(column, row)] = average.conj();
        }
    }
}

fn matrix_max_abs(matrix: &DMatrix<Complex<f64>>) -> f64 {
    matrix.iter().map(|value| value.norm()).fold(0.0, f64::max)
}

fn cholesky_inverse_frobenius_lower_bound(lower: &DMatrix<Complex<f64>>) -> f64 {
    let dimension = lower.nrows();
    let mut inverse_lower = DMatrix::<Complex<f64>>::zeros(dimension, dimension);
    for column in 0..dimension {
        for row in 0..dimension {
            let mut rhs = if row == column {
                Complex::new(1.0, 0.0)
            } else {
                Complex::new(0.0, 0.0)
            };
            for inner in 0..row {
                rhs -= lower[(row, inner)] * inverse_lower[(inner, column)];
            }
            inverse_lower[(row, column)] = rhs / lower[(row, row)];
        }
    }
    let inverse_norm_squared = inverse_lower
        .iter()
        .map(|value| value.norm_sqr())
        .sum::<f64>();
    if !inverse_norm_squared.is_finite() || inverse_norm_squared <= 0.0 {
        return 0.0;
    }
    let rounding_inflation = 1.0 + 64.0 * f64::EPSILON * dimension as f64;
    1.0 / (inverse_norm_squared * rounding_inflation)
}

fn hermitian_schur(
    matrix: &DMatrix<Complex<f64>>,
    operator: &'static str,
) -> Result<(DMatrix<Complex<f64>>, DMatrix<Complex<f64>>), BlochSlabEigenError> {
    let dimension = matrix.nrows();
    let max_niter = SCHUR_ITERATION_FACTOR
        .saturating_mul(dimension)
        .saturating_mul(dimension)
        .max(256);
    let tolerance = SCHUR_TOLERANCE_FACTOR * f64::EPSILON;
    match Schur::try_new(matrix.clone(), tolerance, max_niter) {
        Some(decomposition) => Ok(decomposition.unpack()),
        None => Err(BlochSlabEigenError::EigensolverDidNotConverge { operator }),
    }
}

fn solve_lower_adjoint(
    lower: &DMatrix<Complex<f64>>,
    rhs: &DVector<Complex<f64>>,
) -> Result<DVector<Complex<f64>>, BlochSlabEigenError> {
    let dimension = lower.nrows();
    let mut solution = DVector::<Complex<f64>>::zeros(dimension);
    for row in (0..dimension).rev() {
        let mut value = rhs[row];
        for column in (row + 1)..dimension {
            value -= lower[(column, row)].conj() * solution[column];
        }
        let diagonal = lower[(row, row)].conj();
        if diagonal.norm() <= f64::MIN_POSITIVE {
            return Err(BlochSlabEigenError::NonPositiveStiffness {
                lower_bound_a_per_m: 0.0,
            });
        }
        solution[row] = value / diagonal;
    }
    Ok(solution)
}

fn vector_norm(vector: &DVector<Complex<f64>>) -> f64 {
    vector
        .iter()
        .map(|value| value.norm_sqr())
        .sum::<f64>()
        .sqrt()
}

fn dot3(left: [f64; 3], right: [f64; 3]) -> f64 {
    left[0] * right[0] + left[1] * right[1] + left[2] * right[2]
}

fn cross3(left: [f64; 3], right: [f64; 3]) -> [f64; 3] {
    [
        left[1] * right[2] - left[2] * right[1],
        left[2] * right[0] - left[0] * right[2],
        left[0] * right[1] - left[1] * right[0],
    ]
}

fn norm3(vector: [f64; 3]) -> f64 {
    dot3(vector, vector).sqrt()
}

#[cfg(test)]
mod tests {
    use super::{
        solve_fdm_bloch_slab, BlochSlabEigenError, BlochSlabEigenLayer, BlochSlabEigenRequest,
    };
    use num_complex::Complex;

    const MU0: f64 = 4.0e-7 * std::f64::consts::PI;

    fn one_layer(k: [f64; 2]) -> BlochSlabEigenRequest {
        BlochSlabEigenRequest {
            layers: vec![BlochSlabEigenLayer {
                center_z_m: 0.0,
                thickness_z_m: 2.4e-9,
                saturation_magnetization_a_per_m: 8.0e5,
                exchange_stiffness_j_per_m: 1.3e-11,
                equilibrium_magnetization: [1.0, 0.0, 0.0],
            }],
            cell_size_xy_m: [1.0e-9, 1.1e-9],
            wavevector_rad_per_m: k,
            bias_field_a_per_m: [2.0e4, 0.0, 0.0],
            gamma0_m_per_a_s: 2.211e5,
            equilibrium_tolerance_a_per_m: 1.0e-10,
            include_demag: true,
        }
    }

    #[test]
    fn one_layer_film_matches_signed_k_kittel_formula_without_directional_shift() {
        let k = [1.7e8, -0.4e8];
        let request = one_layer(k);
        let spectrum = solve_fdm_bloch_slab(&request).expect("stable one-layer film");
        let reversed = solve_fdm_bloch_slab(&one_layer([-k[0], -k[1]]))
            .expect("time-reversed wavevector for a reciprocal film");
        assert_eq!(spectrum.modes.len(), 1);
        assert_eq!(reversed.modes.len(), 1);

        let layer = request.layers[0];
        let [dx, dy] = request.cell_size_xy_m;
        let phase_x = k[0] * dx;
        let phase_y = k[1] * dy;
        let k2 = k[0] * k[0] + k[1] * k[1];
        let kh = k2.sqrt() * layer.thickness_z_m;
        let p = -(-kh).exp_m1() / kh;
        let in_plane_factor = 1.0 - p;
        let exchange_field = 2.0 * layer.exchange_stiffness_j_per_m
            / (MU0 * layer.saturation_magnetization_a_per_m)
            * (4.0 * (0.5 * phase_x).sin().powi(2) / dx.powi(2)
                + 4.0 * (0.5 * phase_y).sin().powi(2) / dy.powi(2));
        let h_in_plane = request.bias_field_a_per_m[0]
            + exchange_field
            + layer.saturation_magnetization_a_per_m * in_plane_factor * k[1] * k[1] / k2;
        let h_out_of_plane = request.bias_field_a_per_m[0]
            + exchange_field
            + layer.saturation_magnetization_a_per_m * p;
        let expected = request.gamma0_m_per_a_s * (h_in_plane * h_out_of_plane).sqrt();
        let actual = spectrum.modes[0].frequency_rad_per_s;
        assert!((actual - expected).abs() <= 2.0e-10 * expected.max(1.0));
        assert!(
            (reversed.modes[0].frequency_rad_per_s - actual).abs() <= 2.0e-12 * actual.max(1.0)
        );
        assert!(spectrum.modes[0]
            .frequency_error_bound_rad_per_s
            .is_finite());
        assert!(spectrum.modes[0].pencil_residual_l2_per_s <= 1.0e-10 * actual);
        assert!(spectrum.stiffness_min_eigenvalue_lower_bound_a_per_m > 0.0);
    }

    #[test]
    fn heterogeneous_touching_layers_are_weighted_hermitian_and_stable() {
        let mut request = one_layer([1.2e8, -0.4e8]);
        request.layers = vec![
            BlochSlabEigenLayer {
                center_z_m: -1.0e-9,
                thickness_z_m: 2.0e-9,
                saturation_magnetization_a_per_m: 8.0e5,
                exchange_stiffness_j_per_m: 1.3e-11,
                equilibrium_magnetization: [1.0, 0.0, 0.0],
            },
            BlochSlabEigenLayer {
                center_z_m: 1.0e-9,
                thickness_z_m: 2.0e-9,
                saturation_magnetization_a_per_m: 1.1e6,
                exchange_stiffness_j_per_m: 0.8e-11,
                equilibrium_magnetization: [1.0, 0.0, 0.0],
            },
        ];
        request.bias_field_a_per_m = [4.0e4, 0.0, 0.0];
        let spectrum = solve_fdm_bloch_slab(&request).expect("stable two-layer open-z film");
        assert_eq!(spectrum.modes.len(), 2);
        assert!(spectrum.weighted_hermiticity_defect_a_per_m <= 1.0e-7);
        assert!(spectrum.stiffness_min_eigenvalue_lower_bound_a_per_m > 0.0);
        assert!(spectrum
            .modes
            .iter()
            .all(|mode| mode.frequency_rad_per_s > 0.0));
    }

    #[test]
    fn modes_reconstruct_as_cartesian_tangent_perturbations() {
        let request = one_layer([-1.2e8, 0.7e8]);
        let spectrum = solve_fdm_bloch_slab(&request).expect("stable oblique-k film");
        let m0 = request.layers[0].equilibrium_magnetization;
        let mode = &spectrum.modes[0];
        let delta = mode.magnetization_delta[0];
        let tangent_dot = (0..3).map(|i| m0[i] * delta[i]).sum::<Complex<f64>>();
        let weighted_norm_squared = request.layers[0].saturation_magnetization_a_per_m
            * request.layers[0].thickness_z_m
            * delta
                .iter()
                .map(|component| component.norm_sqr())
                .sum::<f64>();
        assert!(tangent_dot.norm() <= 1.0e-12);
        assert!((weighted_norm_squared - 1.0).abs() <= 2.0e-12);
    }

    #[test]
    fn rejects_a_torque_free_but_negative_stiffness_state() {
        let mut request = one_layer([0.0, 0.0]);
        request.include_demag = false;
        request.layers[0].exchange_stiffness_j_per_m = 0.0;
        request.bias_field_a_per_m = [-1.0e4, 0.0, 0.0];
        let error = solve_fdm_bloch_slab(&request)
            .expect_err("negative stiffness is outside the positive-energy spectrum");
        assert!(matches!(
            error,
            BlochSlabEigenError::NonPositiveStiffness { .. }
        ));
    }

    #[test]
    fn rejects_a_provided_state_outside_the_tangent_equilibrium_tolerance() {
        let mut request = one_layer([0.0, 0.0]);
        request.bias_field_a_per_m = [0.0, 2.0e4, 0.0];
        let error = solve_fdm_bloch_slab(&request).expect_err("transverse bias is not equilibrium");
        assert!(matches!(error, BlochSlabEigenError::NonEquilibrium { .. }));
    }
}
