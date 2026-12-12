//! Exact continuous-k magnetostatic blocks and the one-cell Bloch exchange
//! stencil for a layered FDM slab (`Nx = Ny = 1`, open z).
//!
//! The demagnetizing blocks are cell averages of the infinite-space
//! Bloch-Poisson Green function. They are continuous in the in-plane
//! wavevector. Exchange is deliberately the finite-difference realization on
//! a one-cell in-plane period, so its symbol is periodic in each `k * dx`.

use rustfft::num_complex::Complex;
use std::fmt;

const MU0: f64 = 4.0e-7 * std::f64::consts::PI;
const P00_SERIES_CUTOFF: f64 = 1.0e-1;

/// Geometry of one laterally uniform magnetic layer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlochLayer {
    /// Layer center along the open z axis, in metres.
    pub center_z_m: f64,
    /// Layer thickness along z, in metres.
    pub thickness_z_m: f64,
}

impl BlochLayer {
    pub const fn new(center_z_m: f64, thickness_z_m: f64) -> Self {
        Self {
            center_z_m,
            thickness_z_m,
        }
    }
}

/// Material and activity data for one layer in the discrete exchange stencil.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlochExchangeLayer {
    pub geometry: BlochLayer,
    /// Saturation magnetization, in A/m. Must be positive for active layers.
    pub saturation_magnetization_a_per_m: f64,
    /// Exchange stiffness, in J/m. Zero disables exchange in this layer.
    pub exchange_stiffness_j_per_m: f64,
    /// Inactive layers are omitted from exchange faces and return a zero field.
    pub active: bool,
}

impl BlochExchangeLayer {
    pub const fn new(
        geometry: BlochLayer,
        saturation_magnetization_a_per_m: f64,
        exchange_stiffness_j_per_m: f64,
        active: bool,
    ) -> Self {
        Self {
            geometry,
            saturation_magnetization_a_per_m,
            exchange_stiffness_j_per_m,
            active,
        }
    }
}

/// Errors from checked Bloch slab operator construction and application.
#[derive(Debug, Clone, PartialEq)]
pub enum BlochOperatorError {
    EmptyLayerSet,
    LayerMatrixSizeOverflow,
    InvalidWavevector {
        axis: usize,
        value: f64,
    },
    InvalidLayerGeometry {
        layer: usize,
        parameter: &'static str,
        value: f64,
    },
    OverlappingLayers {
        first: usize,
        second: usize,
    },
    NonContiguousLayers {
        first: usize,
        second: usize,
    },
    InvalidCellSize {
        axis: usize,
        value: f64,
    },
    InvalidLayerMaterial {
        layer: usize,
        parameter: &'static str,
        value: f64,
    },
    NonFiniteDerivedValue {
        parameter: &'static str,
    },
    DimensionMismatch {
        expected: usize,
        actual: usize,
    },
}

impl fmt::Display for BlochOperatorError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyLayerSet => formatter.write_str("Bloch slab requires at least one layer"),
            Self::LayerMatrixSizeOverflow => {
                formatter.write_str("Bloch layer-pair tensor count overflows addressable memory")
            }
            Self::InvalidWavevector { axis, value } => write!(
                formatter,
                "Bloch wavevector component {axis} must be finite (got {value})"
            ),
            Self::InvalidLayerGeometry {
                layer,
                parameter,
                value,
            } => write!(
                formatter,
                "layer {layer} {parameter} must be finite and in its valid domain (got {value})"
            ),
            Self::OverlappingLayers { first, second } => write!(
                formatter,
                "layers {first} and {second} overlap; a slab stack requires disjoint z intervals"
            ),
            Self::NonContiguousLayers { first, second } => write!(
                formatter,
                "consecutive layers {first} and {second} must meet in increasing z order"
            ),
            Self::InvalidCellSize { axis, value } => write!(
                formatter,
                "in-plane cell size on axis {axis} must be finite and positive (got {value})"
            ),
            Self::InvalidLayerMaterial {
                layer,
                parameter,
                value,
            } => write!(
                formatter,
                "active layer {layer} {parameter} is outside its valid domain (got {value})"
            ),
            Self::NonFiniteDerivedValue { parameter } => {
                write!(
                    formatter,
                    "derived Bloch operator value {parameter} is not finite"
                )
            }
            Self::DimensionMismatch { expected, actual } => write!(
                formatter,
                "Bloch field has {actual} layers, expected {expected}"
            ),
        }
    }
}

impl std::error::Error for BlochOperatorError {}

/// One complex, dimensionless demagnetization tensor block.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlochTensor {
    /// Tensor entries indexed as `[field_component][magnetization_component]`.
    pub components: [[Complex<f64>; 3]; 3],
}

impl BlochTensor {
    const ZERO: Self = Self {
        components: [[Complex::new(0.0, 0.0); 3]; 3],
    };
}

/// Reusable exact demagnetization operator for a 1D-z multilayer slab.
///
/// The block `tensor(dst, src)` maps the source layer's complex magnetization
/// amplitude to the destination layer's averaged demagnetizing field. The
/// applied field uses Fullmag's `H_demag = -N M` convention. `kx` and `ky` are
/// continuous signed wavevector components in rad/m; z is open.
#[derive(Debug, Clone)]
pub struct BlochSlabOperator {
    layers: Vec<BlochLayer>,
    kx_rad_per_m: f64,
    ky_rad_per_m: f64,
    tensors_dst_src: Vec<BlochTensor>,
}

impl BlochSlabOperator {
    /// Build all exact self and transfer tensors in FP64.
    pub fn try_new(
        layers: &[BlochLayer],
        kx_rad_per_m: f64,
        ky_rad_per_m: f64,
    ) -> Result<Self, BlochOperatorError> {
        if layers.is_empty() {
            return Err(BlochOperatorError::EmptyLayerSet);
        }
        validate_wavevector(kx_rad_per_m, ky_rad_per_m)?;
        validate_geometries(layers)?;
        let k_rad_per_m = kx_rad_per_m.hypot(ky_rad_per_m);
        let tensor_count = layers
            .len()
            .checked_mul(layers.len())
            .ok_or(BlochOperatorError::LayerMatrixSizeOverflow)?;
        let mut tensors_dst_src = vec![BlochTensor::ZERO; tensor_count];
        for (dst, destination) in layers.iter().copied().enumerate() {
            for (src, source) in layers.iter().copied().enumerate() {
                tensors_dst_src[dst * layers.len() + src] = slab_pair_tensor(
                    dst == src,
                    destination,
                    source,
                    kx_rad_per_m,
                    ky_rad_per_m,
                    k_rad_per_m,
                );
            }
        }
        Ok(Self {
            layers: layers.to_vec(),
            kx_rad_per_m,
            ky_rad_per_m,
            tensors_dst_src,
        })
    }

    pub fn len(&self) -> usize {
        self.layers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }

    pub fn wavevector_rad_per_m(&self) -> [f64; 2] {
        [self.kx_rad_per_m, self.ky_rad_per_m]
    }

    pub fn layers(&self) -> &[BlochLayer] {
        &self.layers
    }

    /// Return the exact tensor block for one destination/source pair.
    pub fn tensor(&self, dst: usize, src: usize) -> Option<&BlochTensor> {
        if dst >= self.len() || src >= self.len() {
            return None;
        }
        Some(&self.tensors_dst_src[dst * self.len() + src])
    }

    /// Apply `H_demag = -N(k) M` to one complex three-vector per layer.
    pub fn apply_demag_field(
        &self,
        magnetization: &[[Complex<f64>; 3]],
    ) -> Result<Vec<[Complex<f64>; 3]>, BlochOperatorError> {
        if magnetization.len() != self.len() {
            return Err(BlochOperatorError::DimensionMismatch {
                expected: self.len(),
                actual: magnetization.len(),
            });
        }
        let mut field = vec![[Complex::new(0.0, 0.0); 3]; self.len()];
        for dst in 0..self.len() {
            for src in 0..self.len() {
                let tensor = self.tensors_dst_src[dst * self.len() + src].components;
                for row in 0..3 {
                    for col in 0..3 {
                        field[dst][row] -= tensor[row][col] * magnetization[src][col];
                    }
                }
            }
        }
        Ok(field)
    }
}

/// Reusable one-cell-per-period discrete exchange operator for a layered slab.
///
/// In-plane neighbors wrap to the same cell with phases `exp(∓ i k Δ)`, which
/// gives the periodic finite-difference symbol `-4 sin²(k Δ/2)/Δ²`. Open-z
/// faces contribute only when two active layer intervals meet. Missing faces
/// are Neumann faces and are omitted, so they cannot couple across a vacuum gap
/// or an inactive layer.
#[derive(Debug, Clone)]
pub struct BlochExchangeOperator {
    layers: Vec<BlochExchangeLayer>,
    kx_rad_per_m: f64,
    ky_rad_per_m: f64,
    cell_dx_m: f64,
    cell_dy_m: f64,
    lateral_laplacian_per_m2: f64,
    faces: Vec<ExchangeFace>,
}

#[derive(Debug, Clone, Copy)]
struct ExchangeFace {
    first: usize,
    second: usize,
    coefficient_first: f64,
    coefficient_second: f64,
}

impl BlochExchangeOperator {
    pub fn try_new(
        layers: &[BlochExchangeLayer],
        kx_rad_per_m: f64,
        ky_rad_per_m: f64,
        cell_dx_m: f64,
        cell_dy_m: f64,
    ) -> Result<Self, BlochOperatorError> {
        Self::build(
            layers,
            kx_rad_per_m,
            ky_rad_per_m,
            cell_dx_m,
            cell_dy_m,
            false,
        )
    }

    /// Construct exchange for a stack with a shared face at each consecutive cell pair.
    ///
    /// Cell order defines the topology. Geometries must be in increasing z and
    /// adjacent cells must touch within the precision of the supplied coordinates.
    pub fn try_new_contiguous(
        layers: &[BlochExchangeLayer],
        kx_rad_per_m: f64,
        ky_rad_per_m: f64,
        cell_dx_m: f64,
        cell_dy_m: f64,
    ) -> Result<Self, BlochOperatorError> {
        Self::build(
            layers,
            kx_rad_per_m,
            ky_rad_per_m,
            cell_dx_m,
            cell_dy_m,
            true,
        )
    }

    fn build(
        layers: &[BlochExchangeLayer],
        kx_rad_per_m: f64,
        ky_rad_per_m: f64,
        cell_dx_m: f64,
        cell_dy_m: f64,
        contiguous: bool,
    ) -> Result<Self, BlochOperatorError> {
        if layers.is_empty() {
            return Err(BlochOperatorError::EmptyLayerSet);
        }
        validate_wavevector(kx_rad_per_m, ky_rad_per_m)?;
        validate_geometries(
            &layers
                .iter()
                .map(|layer| layer.geometry)
                .collect::<Vec<_>>(),
        )?;
        for (index, layer) in layers.iter().enumerate() {
            if !layer.active {
                continue;
            }
            if !layer.saturation_magnetization_a_per_m.is_finite()
                || layer.saturation_magnetization_a_per_m <= 0.0
            {
                return Err(BlochOperatorError::InvalidLayerMaterial {
                    layer: index,
                    parameter: "saturation magnetization (A/m)",
                    value: layer.saturation_magnetization_a_per_m,
                });
            }
            if !layer.exchange_stiffness_j_per_m.is_finite()
                || layer.exchange_stiffness_j_per_m < 0.0
            {
                return Err(BlochOperatorError::InvalidLayerMaterial {
                    layer: index,
                    parameter: "exchange stiffness (J/m)",
                    value: layer.exchange_stiffness_j_per_m,
                });
            }
        }
        for (axis, value) in [cell_dx_m, cell_dy_m].into_iter().enumerate() {
            if !value.is_finite() || value <= 0.0 {
                return Err(BlochOperatorError::InvalidCellSize { axis, value });
            }
        }
        let phase_x = kx_rad_per_m * cell_dx_m;
        let phase_y = ky_rad_per_m * cell_dy_m;
        if !phase_x.is_finite() || !phase_y.is_finite() {
            return Err(BlochOperatorError::NonFiniteDerivedValue {
                parameter: "in-plane Bloch phase k Δ",
            });
        }
        let symbol_x = -4.0 * (0.5 * phase_x).sin().powi(2) / cell_dx_m.powi(2);
        let symbol_y = -4.0 * (0.5 * phase_y).sin().powi(2) / cell_dy_m.powi(2);
        let lateral_laplacian_per_m2 = symbol_x + symbol_y;
        if !lateral_laplacian_per_m2.is_finite() {
            return Err(BlochOperatorError::NonFiniteDerivedValue {
                parameter: "in-plane exchange symbol",
            });
        }

        let mut faces = Vec::new();
        for first in 0..layers.len() {
            let neighbor_end = if contiguous {
                (first + 2).min(layers.len())
            } else {
                layers.len()
            };
            for second in (first + 1)..neighbor_end {
                let left = layers[first];
                let right = layers[second];
                let gap = layer_gap_m(left.geometry, right.geometry);
                if contiguous
                    && (gap != 0.0 || left.geometry.center_z_m >= right.geometry.center_z_m)
                {
                    return Err(BlochOperatorError::NonContiguousLayers { first, second });
                }
                if gap != 0.0 || !left.active || !right.active {
                    continue;
                }
                let center_distance = adjacent_center_distance(left.geometry, right.geometry);
                let exchange_face = face_exchange_stiffness(left, right, center_distance);
                let coefficient_first = 2.0 * exchange_face
                    / (MU0
                        * layers[first].saturation_magnetization_a_per_m
                        * layers[first].geometry.thickness_z_m
                        * center_distance);
                let coefficient_second = 2.0 * exchange_face
                    / (MU0
                        * layers[second].saturation_magnetization_a_per_m
                        * layers[second].geometry.thickness_z_m
                        * center_distance);
                if !coefficient_first.is_finite() || !coefficient_second.is_finite() {
                    return Err(BlochOperatorError::NonFiniteDerivedValue {
                        parameter: "exchange face field coefficient",
                    });
                }
                faces.push(ExchangeFace {
                    first,
                    second,
                    coefficient_first,
                    coefficient_second,
                });
            }
        }
        let operator = Self {
            layers: layers.to_vec(),
            kx_rad_per_m,
            ky_rad_per_m,
            cell_dx_m,
            cell_dy_m,
            lateral_laplacian_per_m2,
            faces,
        };
        // Validate the active-layer diagonal coefficient during setup, not in
        // the repeated application path.
        for layer in &operator.layers {
            if layer.active {
                let coefficient = 2.0 * layer.exchange_stiffness_j_per_m
                    / (MU0 * layer.saturation_magnetization_a_per_m)
                    * operator.lateral_laplacian_per_m2;
                if !coefficient.is_finite() {
                    return Err(BlochOperatorError::NonFiniteDerivedValue {
                        parameter: "in-plane exchange field coefficient",
                    });
                }
            }
        }
        Ok(operator)
    }

    pub fn len(&self) -> usize {
        self.layers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }

    pub fn wavevector_rad_per_m(&self) -> [f64; 2] {
        [self.kx_rad_per_m, self.ky_rad_per_m]
    }

    pub fn cell_size_xy_m(&self) -> [f64; 2] {
        [self.cell_dx_m, self.cell_dy_m]
    }

    pub fn lateral_laplacian_symbol_per_m2(&self) -> f64 {
        self.lateral_laplacian_per_m2
    }

    /// Apply the discrete exchange effective field component-wise.
    pub fn apply_exchange_field(
        &self,
        magnetization: &[[Complex<f64>; 3]],
    ) -> Result<Vec<[Complex<f64>; 3]>, BlochOperatorError> {
        if magnetization.len() != self.len() {
            return Err(BlochOperatorError::DimensionMismatch {
                expected: self.len(),
                actual: magnetization.len(),
            });
        }
        let mut field = vec![[Complex::new(0.0, 0.0); 3]; self.len()];
        for (index, layer) in self.layers.iter().enumerate() {
            if !layer.active {
                continue;
            }
            let coefficient = 2.0 * layer.exchange_stiffness_j_per_m
                / (MU0 * layer.saturation_magnetization_a_per_m)
                * self.lateral_laplacian_per_m2;
            for component in 0..3 {
                field[index][component] += magnetization[index][component] * coefficient;
            }
        }
        for face in &self.faces {
            for component in 0..3 {
                let difference =
                    magnetization[face.second][component] - magnetization[face.first][component];
                field[face.first][component] += difference * face.coefficient_first;
                field[face.second][component] -= difference * face.coefficient_second;
            }
        }
        Ok(field)
    }
}

fn validate_wavevector(kx: f64, ky: f64) -> Result<(), BlochOperatorError> {
    for (axis, value) in [kx, ky].into_iter().enumerate() {
        if !value.is_finite() {
            return Err(BlochOperatorError::InvalidWavevector { axis, value });
        }
    }
    if !kx.hypot(ky).is_finite() {
        return Err(BlochOperatorError::NonFiniteDerivedValue {
            parameter: "in-plane wavevector magnitude",
        });
    }
    Ok(())
}

fn validate_geometries(layers: &[BlochLayer]) -> Result<(), BlochOperatorError> {
    if layers.is_empty() {
        return Err(BlochOperatorError::EmptyLayerSet);
    }
    for (index, layer) in layers.iter().copied().enumerate() {
        for (parameter, value, strictly_positive) in [
            ("center z (m)", layer.center_z_m, false),
            ("thickness z (m)", layer.thickness_z_m, true),
        ] {
            if !value.is_finite() || (strictly_positive && value <= 0.0) {
                return Err(BlochOperatorError::InvalidLayerGeometry {
                    layer: index,
                    parameter,
                    value,
                });
            }
        }
    }
    for first in 0..layers.len() {
        for second in (first + 1)..layers.len() {
            if layers[first].center_z_m == layers[second].center_z_m
                || layer_gap_m(layers[first], layers[second]) < 0.0
            {
                return Err(BlochOperatorError::OverlappingLayers { first, second });
            }
        }
    }
    Ok(())
}

fn adjacent_center_distance(first: BlochLayer, second: BlochLayer) -> f64 {
    0.5 * first.thickness_z_m + 0.5 * second.thickness_z_m
}

fn layer_gap_m(first: BlochLayer, second: BlochLayer) -> f64 {
    let center_distance = (first.center_z_m - second.center_z_m).abs();
    let gap = center_distance - adjacent_center_distance(first, second);
    let local_scale = center_distance
        .max(first.thickness_z_m)
        .max(second.thickness_z_m);
    let coordinate_scale = first.center_z_m.abs().max(second.center_z_m.abs());
    let roundoff = (32.0 * f64::EPSILON) * local_scale + (2.0 * f64::EPSILON) * coordinate_scale;
    // Extremely large offsets must not hide an overlap comparable to a layer thickness.
    let contact_tolerance = roundoff.min(0.125 * first.thickness_z_m.min(second.thickness_z_m));
    if gap.abs() <= contact_tolerance {
        0.0
    } else {
        gap
    }
}

fn slab_pair_tensor(
    same_layer: bool,
    destination: BlochLayer,
    source: BlochLayer,
    kx: f64,
    ky: f64,
    k: f64,
) -> BlochTensor {
    let mut tensor = BlochTensor::ZERO;
    if k == 0.0 {
        if same_layer {
            tensor.components[2][2] = Complex::new(1.0, 0.0);
        }
        return tensor;
    }
    let khat_x = kx / k;
    let khat_y = ky / k;
    if same_layer {
        let p00 = thin_film_p00(k * destination.thickness_z_m);
        tensor.components[0][0] = Complex::new(p00 * khat_x * khat_x, 0.0);
        tensor.components[1][1] = Complex::new(p00 * khat_y * khat_y, 0.0);
        tensor.components[0][1] = Complex::new(p00 * khat_x * khat_y, 0.0);
        tensor.components[1][0] = tensor.components[0][1];
        tensor.components[2][2] = Complex::new(1.0 - p00, 0.0);
        return tensor;
    }

    let delta_z = destination.center_z_m - source.center_z_m;
    let orientation = delta_z.signum();
    let gap = layer_gap_m(destination, source);
    let source_extent = k * source.thickness_z_m;
    let destination_extent = k * destination.thickness_z_m;
    let gap_extent = k * gap;
    let coupling = 0.5
        * one_minus_exp_neg(source_extent)
        * expm1_ratio_neg(destination_extent)
        * (-gap_extent).exp();
    let cross_x = Complex::new(0.0, -orientation * coupling * khat_x);
    let cross_y = Complex::new(0.0, -orientation * coupling * khat_y);
    tensor.components[0][0] = Complex::new(coupling * khat_x * khat_x, 0.0);
    tensor.components[1][1] = Complex::new(coupling * khat_y * khat_y, 0.0);
    tensor.components[0][1] = Complex::new(coupling * khat_x * khat_y, 0.0);
    tensor.components[1][0] = tensor.components[0][1];
    tensor.components[0][2] = cross_x;
    tensor.components[2][0] = cross_x;
    tensor.components[1][2] = cross_y;
    tensor.components[2][1] = cross_y;
    tensor.components[2][2] = Complex::new(-coupling, 0.0);
    tensor
}

/// Stable `P00(x) = 1 + expm1(-x)/x`, with its Taylor limit near zero.
fn thin_film_p00(x: f64) -> f64 {
    if x == 0.0 {
        return 0.0;
    }
    if x.is_infinite() {
        return 1.0;
    }
    if x < P00_SERIES_CUTOFF {
        // x/2 - x²/6 + x³/24 - ... + x⁸/9! - x⁹/10!
        return x
            * (0.5
                + x * (-1.0 / 6.0
                    + x * (1.0 / 24.0
                        + x * (-1.0 / 120.0
                            + x * (1.0 / 720.0
                                + x * (-1.0 / 5040.0
                                    + x * (1.0 / 40_320.0
                                        + x * (-1.0 / 362_880.0 + x / 3_628_800.0))))))));
    }
    1.0 + (-x).exp_m1() / x
}

/// `1 - exp(-x)` without cancellation for small nonnegative `x`.
fn one_minus_exp_neg(x: f64) -> f64 {
    if x.is_infinite() {
        1.0
    } else {
        -(-x).exp_m1()
    }
}

/// `(1 - exp(-x))/x`, with its continuous value at zero.
fn expm1_ratio_neg(x: f64) -> f64 {
    if x == 0.0 {
        1.0
    } else if x.is_infinite() {
        0.0
    } else {
        -(-x).exp_m1() / x
    }
}

fn face_exchange_stiffness(
    left: BlochExchangeLayer,
    right: BlochExchangeLayer,
    center_distance: f64,
) -> f64 {
    let left_a = left.exchange_stiffness_j_per_m;
    let right_a = right.exchange_stiffness_j_per_m;
    let low = left_a.min(right_a);
    if low == 0.0 {
        return 0.0;
    }
    let left_weight = (0.5 * left.geometry.thickness_z_m) / center_distance;
    let right_weight = (0.5 * right.geometry.thickness_z_m) / center_distance;
    low / (left_weight * (low / left_a) + right_weight * (low / right_a))
}
