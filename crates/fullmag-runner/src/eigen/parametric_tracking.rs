//! Physics-accurate 1D and 2D parametric eigenmode tracking with minimal-rotation
//! $\mathrm{SO}(3)$ parallel transport, discontinuous switching boundaries,
//! rectangular Kuhn–Munkres assignment, and 2D $(B, \mathbf{k})$ MCST +
//! plaquette holonomy diagnostics.
//!
//! Implements Physics Note `0835-parametric-field-mode-transport-and-switching-boundaries.md`
//! Eqs. `eq-minimal-rotation-parallel-transport` through `eq-plaquette-holonomy-diagnostic`
//! against shared IR contracts in `fullmag_ir::parametric_tracking`.
//!
//! Unlike legacy standalone $\mathbf{k}$-only `eigen::tracking` (which retains
//! its unsquared amplitude overlap and `overlap_floor = 0.50` default for
//! backward compatibility), this module evaluates the **squared** mass-weighted
//! phase-invariant overlap $O_{mn} \in [0, 1]$ uniformly on both outer-axis
//! ($B$) and inner-axis ($\mathbf{k}$) edges with default `overlap_floor = 0.55`.

use fullmag_ir::{
    ModeTrackingMethodIR, ParametricModeTrackingIR, PlaquetteHolonomyWarningIR,
    SwitchingBoundaryMarkerIR, TrackedParametricPointIR, TrackedParametricSheets2DIR,
    TrackedParametricSummary1DIR,
};
use num_complex::Complex64;
use std::collections::{BTreeSet, VecDeque};
use std::fmt;

/// Canonical `PlaquetteHolonomyWarningIR::kind` emitted when a $2 \times 2$
/// elementary plaquette exhibits non-trivial loop permutation holonomy
/// ($\Pi_{\square_{i,j}} \ne \mathrm{id}$).
pub const PLAQUETTE_HOLONOMY_NONTRIVIAL_KIND: &str = "plaquette_holonomy_nontrivial";

/// Canonical `PlaquetteHolonomyWarningIR::kind` emitted when one or more
/// boundary edges of a $2 \times 2$ elementary plaquette are severed by a
/// `SwitchingBoundary`, empty ($\pi_e^* = \emptyset$), or drop a tracked mode
/// partway around the loop.
pub const PLAQUETTE_INCOMPLETE_KIND: &str = "plaquette_incomplete";

const COMPONENTS_PER_SITE: usize = 3;
const MASS_WEIGHT_REL_TOL: f64 = 1.0e-12;
const EQUILIBRIUM_K_INVARIANCE_TOL: f64 = 1.0e-6;
const BLOCK_PRUNE_EPS: f64 = 1.0e-9;

/// Single raw complex linearized eigenmode sample at one `(case_index, k_index)` point.
///
/// `eigenvector` stores Cartesian components `[mx, my, mz]` per active site,
/// so `eigenvector.len() == 3 * node_count`.
#[derive(Debug, Clone, PartialEq)]
pub struct ParametricModeSample {
    pub mode_index: usize,
    pub freq_hz: f64,
    pub eigenvector: Vec<Complex64>,
}

/// Complete modal spectrum and equilibrium magnetization snapshot at one
/// parametric sample `(case_index, k_index)`.
#[derive(Debug, Clone, PartialEq)]
pub struct ParametricStepSpectrum {
    pub case_index: usize,
    pub k_index: usize,
    pub m0_unit: Vec<[f64; 3]>,
    pub mass_weights: Vec<f64>,
    pub topology_fingerprint: Option<String>,
    pub modes: Vec<ParametricModeSample>,
}

/// Typed validation and fail-closed contract errors for parametric mode tracking.
#[derive(Debug, Clone, PartialEq)]
pub enum ParametricTrackingError {
    /// `ParametricModeTrackingIR::validate()` rejected the configuration.
    InvalidConfig(String),
    /// Fixed-mesh pointwise transport cannot pair steps with differing
    /// `topology_fingerprint` values (e.g., `geometry_and_mesh` sweeps).
    TopologyMismatch {
        expected: Option<String>,
        found: Option<String>,
        location: String,
    },
    /// Inconsistent vector, equilibrium, or mass-weight lengths.
    LengthMismatch {
        context: String,
        expected: usize,
        actual: usize,
    },
    /// Non-finite (`NaN` or `Inf`) scalar or complex component in input data.
    NonFiniteValue { context: String },
    /// Negative or non-finite site mass weight, or all weights zero.
    InvalidMassWeight { node_index: usize, weight: f64 },
    /// Site mass weights disagreed across steps of a fixed-topology sweep.
    MassWeightMismatch {
        node_index: usize,
        expected: f64,
        actual: f64,
        location: String,
    },
    /// Zero-norm active equilibrium or modal eigenvector.
    ZeroNormVector { context: String },
    /// Non-rectangular 2D `(axis0, k)` input grid.
    InvalidGridShape { detail: String },
    /// Equilibrium magnetization $\mathbf{m}_0$ varied along the inner $\mathbf{k}$-axis
    /// at fixed outer parameter step `axis0_index`, violating the $R = \mathbf{I}$
    /// invariant for $\mathbf{k}$-edges (Note 0835 §2).
    EquilibriumMismatchAlongK {
        axis0_index: usize,
        k_index: usize,
        site_index: usize,
        max_delta: f64,
    },
    /// Duplicate `mode_index` within the same step spectrum.
    DuplicateModeIndex { location: String, mode_index: usize },
    /// Index cannot be represented as `u32` or `i32` in IR output.
    IndexOverflow { context: String, value: usize },
}

impl fmt::Display for ParametricTrackingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(msg) => write!(f, "invalid parametric tracking config: {msg}"),
            Self::TopologyMismatch {
                expected,
                found,
                location,
            } => write!(
                f,
                "topology fingerprint mismatch at {location}: expected {expected:?}, found {found:?}"
            ),
            Self::LengthMismatch {
                context,
                expected,
                actual,
            } => write!(
                f,
                "length mismatch in {context}: expected {expected}, got {actual}"
            ),
            Self::NonFiniteValue { context } => {
                write!(f, "non-finite value encountered in {context}")
            }
            Self::InvalidMassWeight { node_index, weight } => {
                write!(f, "invalid mass weight at site {node_index}: {weight}")
            }
            Self::MassWeightMismatch {
                node_index,
                expected,
                actual,
                location,
            } => write!(
                f,
                "mass weight mismatch at {location} site {node_index}: expected {expected}, got {actual}"
            ),
            Self::ZeroNormVector { context } => {
                write!(f, "zero-norm vector encountered in {context}")
            }
            Self::InvalidGridShape { detail } => write!(f, "invalid 2D grid shape: {detail}"),
            Self::EquilibriumMismatchAlongK {
                axis0_index,
                k_index,
                site_index,
                max_delta,
            } => write!(
                f,
                "equilibrium m0 mismatch along k-axis at cell ({axis0_index}, {k_index}) site {site_index}: max_delta={max_delta:.3e} exceeds {EQUILIBRIUM_K_INVARIANCE_TOL:.1e}"
            ),
            Self::DuplicateModeIndex {
                location,
                mode_index,
            } => write!(f, "duplicate mode_index {mode_index} at {location}"),
            Self::IndexOverflow { context, value } => {
                write!(f, "index overflow in {context}: {value}")
            }
        }
    }
}

impl std::error::Error for ParametricTrackingError {}

#[inline]
fn normalize_unit_vec3(v: [f64; 3]) -> Option<[f64; 3]> {
    if !v[0].is_finite() || !v[1].is_finite() || !v[2].is_finite() {
        return None;
    }
    let scale = v[0].abs().max(v[1].abs()).max(v[2].abs());
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let sx = v[0] / scale;
    let sy = v[1] / scale;
    let sz = v[2] / scale;
    let norm = (sx * sx + sy * sy + sz * sz).sqrt();
    if !norm.is_finite() || norm <= 0.0 {
        return None;
    }
    Some([sx / norm, sy / norm, sz / norm])
}

#[inline]
fn to_u32(value: usize, context: &str) -> Result<u32, ParametricTrackingError> {
    u32::try_from(value).map_err(|_| ParametricTrackingError::IndexOverflow {
        context: context.to_string(),
        value,
    })
}

/// Compute the minimal-rotation $\mathrm{SO}(3)$ parallel-transport matrix
/// $R_i(\mathbf{r}_q)$ mapping unit vector $\mathbf{m}_{\mathrm{from}}$ to
/// $\mathbf{m}_{\mathrm{to}}$ (Note 0835 Eq. `eq-minimal-rotation-parallel-transport`):
///
/// $$R = \mathbf{I} + [\mathbf{v}]_\times + \frac{1}{1 + c} [\mathbf{v}]_\times^2,$$
///
/// where $\mathbf{v} = \mathbf{m}_{\mathrm{from}} \times \mathbf{m}_{\mathrm{to}}$
/// and $c = \mathbf{m}_{\mathrm{from}} \cdot \mathbf{m}_{\mathrm{to}}$.
///
/// Returns `None` whenever either input is non-finite or zero-norm, or when
/// $c \le -1 + \varepsilon_{\mathrm{rot}}$ (antiparallel guard), guaranteeing
/// zero division by zero and zero `NaN`/`Inf`.
pub fn minimal_rotation_so3(
    m_from: [f64; 3],
    m_to: [f64; 3],
    antiparallel_eps: f64,
) -> Option<[[f64; 3]; 3]> {
    if !antiparallel_eps.is_finite() || antiparallel_eps < 0.0 {
        return None;
    }
    let a = normalize_unit_vec3(m_from)?;
    let b = normalize_unit_vec3(m_to)?;

    let c = (a[0] * b[0] + a[1] * b[1] + a[2] * b[2]).clamp(-1.0, 1.0);
    if c <= -1.0 + antiparallel_eps {
        return None;
    }
    let denom = 1.0 + c;
    if !denom.is_finite() || denom <= 0.0 {
        return None;
    }

    let vx = a[1] * b[2] - a[2] * b[1];
    let vy = a[2] * b[0] - a[0] * b[2];
    let vz = a[0] * b[1] - a[1] * b[0];
    let f = 1.0 / denom;

    // R = I + [v]_x + (1 / (1 + c)) * [v]_x^2
    let r = [
        [
            1.0 - f * (vy * vy + vz * vz),
            -vz + f * (vx * vy),
            vy + f * (vx * vz),
        ],
        [
            vz + f * (vx * vy),
            1.0 - f * (vx * vx + vz * vz),
            -vx + f * (vy * vz),
        ],
        [
            -vy + f * (vx * vz),
            vx + f * (vy * vz),
            1.0 - f * (vx * vx + vy * vy),
        ],
    ];

    for row in &r {
        for &entry in row {
            if !entry.is_finite() {
                return None;
            }
        }
    }
    Some(r)
}

#[inline]
fn apply_real_mat3_to_complex_vec3(r: &[[f64; 3]; 3], v: &[Complex64]) -> Option<[Complex64; 3]> {
    let mut out = [Complex64::new(0.0, 0.0); 3];
    for row in 0..3 {
        let re = r[row][0] * v[0].re + r[row][1] * v[1].re + r[row][2] * v[2].re;
        let im = r[row][0] * v[0].im + r[row][1] * v[1].im + r[row][2] * v[2].im;
        if !re.is_finite() || !im.is_finite() {
            return None;
        }
        out[row] = Complex64::new(re, im);
    }
    Some(out)
}

/// Apply site-wise minimal-rotation $\mathrm{SO}(3)$ parallel transport
/// $R_i(\mathbf{r}_q)$ to complex modal eigenvector `mode_from` (length
/// `3 * m0_from.len()`), rotating real and imaginary parts independently.
///
/// Every site in `m0_from` / `m0_to` is treated as an active magnetic site;
/// zero-norm or inactive padding sites return `None` (padded full-mesh buffers
/// with `mass_weights[q] == 0.0` are handled automatically by
/// [`track_parametric_branches_1d`] and [`track_parametric_sheets_2d`]).
///
/// Returns `None` if lengths disagree, any entry is non-finite or zero-norm, or
/// any site trips the antiparallel guard $c_i(\mathbf{r}_q) \le -1 + \varepsilon_{\mathrm{rot}}$.
pub fn transport_mode_vector(
    m0_from: &[[f64; 3]],
    m0_to: &[[f64; 3]],
    mode_from: &[Complex64],
    antiparallel_eps: f64,
) -> Option<Vec<Complex64>> {
    if !antiparallel_eps.is_finite() || antiparallel_eps < 0.0 {
        return None;
    }
    if m0_from.len() != m0_to.len() {
        return None;
    }
    let expected_len = m0_from.len().checked_mul(COMPONENTS_PER_SITE)?;
    if mode_from.len() != expected_len {
        return None;
    }
    if mode_from
        .iter()
        .any(|c| !c.re.is_finite() || !c.im.is_finite())
    {
        return None;
    }

    let mut out = Vec::with_capacity(expected_len);
    for q in 0..m0_from.len() {
        let r = minimal_rotation_so3(m0_from[q], m0_to[q], antiparallel_eps)?;
        let base = q * COMPONENTS_PER_SITE;
        let rotated = apply_real_mat3_to_complex_vec3(&r, &mode_from[base..base + 3])?;
        out.extend_from_slice(&rotated);
    }
    Some(out)
}

/// Precompute site-wise minimal-rotation matrices for all active sites (`w_q > 0`).
/// Inactive padding sites (`w_q == 0`) store `None` and zero out transported DOFs.
fn precompute_site_rotations(
    m0_from: &[[f64; 3]],
    m0_to: &[[f64; 3]],
    mass_weights: &[f64],
    antiparallel_eps: f64,
) -> Option<Vec<Option<[[f64; 3]; 3]>>> {
    let mut rotations = Vec::with_capacity(mass_weights.len());
    for q in 0..mass_weights.len() {
        if mass_weights[q] > 0.0 {
            let r = minimal_rotation_so3(m0_from[q], m0_to[q], antiparallel_eps)?;
            rotations.push(Some(r));
        } else {
            rotations.push(None);
        }
    }
    Some(rotations)
}

fn apply_precomputed_rotations(
    rotations: &[Option<[[f64; 3]; 3]>],
    mode_from: &[Complex64],
) -> Option<Vec<Complex64>> {
    let expected_len = rotations.len().checked_mul(COMPONENTS_PER_SITE)?;
    if mode_from.len() != expected_len {
        return None;
    }
    let mut out = Vec::with_capacity(expected_len);
    for (q, rot) in rotations.iter().enumerate() {
        let base = q * COMPONENTS_PER_SITE;
        match rot {
            Some(r) => {
                let rotated = apply_real_mat3_to_complex_vec3(r, &mode_from[base..base + 3])?;
                out.extend_from_slice(&rotated);
            }
            None => {
                out.extend_from_slice(&[Complex64::new(0.0, 0.0); 3]);
            }
        }
    }
    Some(out)
}

/// Evaluate the discontinuous magnetic switching-boundary criterion between
/// adjacent parameter steps (Note 0835 Eqs. `eq-switching-boundary-criterion`
/// and `eq-switching-boundary-trigger`) **before** any parallel transport
/// matrix $R_i(\mathbf{r}_q)$ is computed.
///
/// Computes over all active magnetic sites $q$ ($w_q > 0$):
/// - $\Delta m_{\max} = \max_{q: w_q > 0} \|\mathbf{m}_0^{(i+1)}(\mathbf{r}_q) - \mathbf{m}_0^{(i)}(\mathbf{r}_q)\|_2$,
/// - $c_{\min} = \min_{q: w_q > 0} (\mathbf{m}_0^{(i)}(\mathbf{r}_q) \cdot \mathbf{m}_0^{(i+1)}(\mathbf{r}_q))$.
///
/// Emits `Some(SwitchingBoundaryMarkerIR)` whenever
/// $\Delta m_{\max} > \Delta m_{\mathrm{switch}}$ or
/// $c_{\min} \le -1 + \varepsilon_{\mathrm{rot}}$.
pub fn check_switching_boundary(
    axis_index: usize,
    from_idx: usize,
    to_idx: usize,
    m0_from: &[[f64; 3]],
    m0_to: &[[f64; 3]],
    mass_weights: &[f64],
    switching_threshold: f64,
    antiparallel_eps: f64,
) -> (f64, f64, Option<SwitchingBoundaryMarkerIR>) {
    let site_count = m0_from.len().min(m0_to.len()).min(mass_weights.len());
    let mut saw_active = false;
    let mut max_delta_m = 0.0_f64;
    let mut min_cos = 1.0_f64;

    for q in 0..site_count {
        let w = mass_weights[q];
        if !(w.is_finite() && w > 0.0) {
            continue;
        }
        saw_active = true;
        match (
            normalize_unit_vec3(m0_from[q]),
            normalize_unit_vec3(m0_to[q]),
        ) {
            (Some(a), Some(b)) => {
                let dx = b[0] - a[0];
                let dy = b[1] - a[1];
                let dz = b[2] - a[2];
                let delta_m = (dx * dx + dy * dy + dz * dz).sqrt();
                let c = (a[0] * b[0] + a[1] * b[1] + a[2] * b[2]).clamp(-1.0, 1.0);
                max_delta_m = max_delta_m.max(delta_m);
                min_cos = min_cos.min(c);
            }
            _ => {
                // Defensive fail-safe: never emit NaN; treat corrupt unit vector as maximal jump.
                max_delta_m = 2.0;
                min_cos = -1.0;
            }
        }
    }

    let invalid_threshold = !switching_threshold.is_finite() || switching_threshold <= 0.0;
    let invalid_eps = !antiparallel_eps.is_finite() || antiparallel_eps < 0.0;

    if !saw_active {
        if invalid_threshold || invalid_eps {
            return (
                0.0,
                1.0,
                Some(SwitchingBoundaryMarkerIR {
                    axis_index,
                    between_samples: (from_idx, to_idx),
                    max_delta_m: 0.0,
                    antiparallel_triggered: invalid_eps,
                }),
            );
        }
        return (0.0, 1.0, None);
    }

    let antiparallel_triggered = invalid_eps || min_cos <= -1.0 + antiparallel_eps;
    let triggered =
        invalid_threshold || max_delta_m > switching_threshold || antiparallel_triggered;
    let marker = if triggered {
        Some(SwitchingBoundaryMarkerIR {
            axis_index,
            between_samples: (from_idx, to_idx),
            max_delta_m,
            antiparallel_triggered,
        })
    } else {
        None
    };
    (max_delta_m, min_cos, marker)
}

/// Compute the normalized, phase-invariant **squared** mass-weighted modal
/// overlap $O_{mn} \in [0, 1]$ (Note 0835 Eq. `eq-transported-modal-overlap`):
///
/// $$O_{mn} = \frac{\left|\sum_q w_q \mathbf{u}_q^\dagger \cdot \mathbf{v}_q\right|^2}
/// {\left(\sum_q w_q \|\mathbf{u}_q\|_2^2\right)\left(\sum_q w_q \|\mathbf{v}_q\|_2^2\right)}.$$
///
/// Uses max-norm rescaling on both modal vectors and mass weights to prevent
/// FP64 overflow/underflow on realistic nanometric SI cell volumes ($w_q \sim 10^{-27}\,\mathrm{m}^3$).
pub fn squared_mass_weighted_overlap(
    u: &[Complex64],
    v: &[Complex64],
    mass_weights: &[f64],
) -> Result<f64, ParametricTrackingError> {
    if mass_weights.is_empty() {
        return Err(ParametricTrackingError::LengthMismatch {
            context: "mass_weights (must be non-empty)".to_string(),
            expected: 1,
            actual: 0,
        });
    }
    let expected_vec_len = mass_weights
        .len()
        .checked_mul(COMPONENTS_PER_SITE)
        .ok_or(ParametricTrackingError::IndexOverflow {
            context: "3 * mass_weights.len()".to_string(),
            value: mass_weights.len(),
        })?;
    if u.len() != expected_vec_len {
        return Err(ParametricTrackingError::LengthMismatch {
            context: "left eigenvector u".to_string(),
            expected: expected_vec_len,
            actual: u.len(),
        });
    }
    if v.len() != expected_vec_len {
        return Err(ParametricTrackingError::LengthMismatch {
            context: "right eigenvector v".to_string(),
            expected: expected_vec_len,
            actual: v.len(),
        });
    }

    let mut scale_w = 0.0_f64;
    for (q, &w) in mass_weights.iter().enumerate() {
        if !w.is_finite() || w < 0.0 {
            return Err(ParametricTrackingError::InvalidMassWeight {
                node_index: q,
                weight: w,
            });
        }
        scale_w = scale_w.max(w);
    }
    if !(scale_w.is_finite() && scale_w > 0.0) {
        return Err(ParametricTrackingError::InvalidMassWeight {
            node_index: 0,
            weight: 0.0,
        });
    }

    let mut scale_u = 0.0_f64;
    let mut scale_v = 0.0_f64;
    for (q, &w) in mass_weights.iter().enumerate() {
        let base = q * COMPONENTS_PER_SITE;
        for c in 0..COMPONENTS_PER_SITE {
            let uc = u[base + c];
            let vc = v[base + c];
            if !uc.re.is_finite() || !uc.im.is_finite() {
                return Err(ParametricTrackingError::NonFiniteValue {
                    context: format!("left eigenvector u[{}]", base + c),
                });
            }
            if !vc.re.is_finite() || !vc.im.is_finite() {
                return Err(ParametricTrackingError::NonFiniteValue {
                    context: format!("right eigenvector v[{}]", base + c),
                });
            }
            if w > 0.0 {
                scale_u = scale_u.max(uc.re.abs().max(uc.im.abs()));
                scale_v = scale_v.max(vc.re.abs().max(vc.im.abs()));
            }
        }
    }

    if !(scale_u.is_finite() && scale_u > 0.0) {
        return Err(ParametricTrackingError::ZeroNormVector {
            context: "left eigenvector u on active sites".to_string(),
        });
    }
    if !(scale_v.is_finite() && scale_v > 0.0) {
        return Err(ParametricTrackingError::ZeroNormVector {
            context: "right eigenvector v on active sites".to_string(),
        });
    }

    let mut inner = Complex64::new(0.0, 0.0);
    let mut norm_u_sq = 0.0_f64;
    let mut norm_v_sq = 0.0_f64;
    for (q, &w) in mass_weights.iter().enumerate() {
        if w == 0.0 {
            continue;
        }
        let w_hat = w / scale_w;
        let base = q * COMPONENTS_PER_SITE;
        for c in 0..COMPONENTS_PER_SITE {
            let uh = Complex64::new(u[base + c].re / scale_u, u[base + c].im / scale_u);
            let vh = Complex64::new(v[base + c].re / scale_v, v[base + c].im / scale_v);
            inner += (uh.conj() * vh) * w_hat;
            norm_u_sq += w_hat * uh.norm_sqr();
            norm_v_sq += w_hat * vh.norm_sqr();
        }
    }

    let denom = norm_u_sq.sqrt() * norm_v_sq.sqrt();
    if !(norm_u_sq.is_finite()
        && norm_v_sq.is_finite()
        && denom.is_finite()
        && denom > 0.0
        && inner.re.is_finite()
        && inner.im.is_finite())
    {
        return Err(ParametricTrackingError::NonFiniteValue {
            context: "squared_mass_weighted_overlap accumulation".to_string(),
        });
    }

    let ratio = inner.norm() / denom;
    if !ratio.is_finite() {
        return Err(ParametricTrackingError::NonFiniteValue {
            context: "squared_mass_weighted_overlap ratio".to_string(),
        });
    }
    let overlap = ratio.clamp(0.0, 1.0).powi(2);
    Ok(overlap.clamp(0.0, 1.0))
}

/// Primal-dual rectangular Kuhn–Munkres (Hungarian) algorithm for minimum-cost
/// matching of fixed cardinality `rows` over a non-negative `rows x cols` cost
/// matrix with `rows <= cols`.
///
/// Returns `assignment[row] = col` for every `row in 0..rows`.
fn hungarian_min_cost_rectangular(cost: &[Vec<f64>]) -> Vec<usize> {
    let rows = cost.len();
    if rows == 0 {
        return Vec::new();
    }
    let cols = cost[0].len();
    debug_assert!(rows <= cols);
    debug_assert!(cost.iter().all(|r| r.len() == cols));

    let mut u = vec![0.0_f64; rows + 1];
    let mut v = vec![0.0_f64; cols + 1];
    let mut p = vec![0usize; cols + 1];
    let mut way = vec![0usize; cols + 1];

    for i in 1..=rows {
        p[0] = i;
        let mut j0 = 0usize;
        let mut minv = vec![f64::INFINITY; cols + 1];
        let mut used = vec![false; cols + 1];

        loop {
            used[j0] = true;
            let i0 = p[j0];
            let mut delta = f64::INFINITY;
            let mut j1 = 0usize;

            for j in 1..=cols {
                if used[j] {
                    continue;
                }
                let cur = cost[i0 - 1][j - 1] - u[i0] - v[j];
                if cur < minv[j] {
                    minv[j] = cur;
                    way[j] = j0;
                }
                if minv[j] < delta {
                    delta = minv[j];
                    j1 = j;
                }
            }

            if !delta.is_finite() || j1 == 0 {
                return Vec::new();
            }

            for j in 0..=cols {
                if used[j] {
                    u[p[j]] += delta;
                    v[j] -= delta;
                } else {
                    minv[j] -= delta;
                }
            }
            j0 = j1;
            if p[j0] == 0 {
                break;
            }
        }

        loop {
            let j1 = way[j0];
            p[j0] = p[j1];
            j0 = j1;
            if j0 == 0 {
                break;
            }
        }
    }

    let mut assignment = vec![0usize; rows];
    for j in 1..=cols {
        if p[j] != 0 {
            assignment[p[j] - 1] = j - 1;
        }
    }
    assignment
}

/// Solve fixed-cardinality rectangular mode assignment with overlap floor and
/// optional frequency window (Note 0835 Eq. `eq-hungarian-branch-assignment`).
///
/// Builds the $M_i \times M_{i+1}$ cost matrix with $r = \min(M_i, M_{i+1})$
/// and blocking sentinel $C_{\mathrm{block}} = r + 1.0$:
/// - Allowed pairs ($O_{mn} \ge O_{\mathrm{floor}}$ and within `frequency_window_hz`
///   if configured) receive cost $1 - O_{mn} \in [0, 1]$.
/// - Disallowed pairs receive cost $C_{\mathrm{block}}$.
///
/// Supports both `ModeTrackingMethodIR::OverlapHungarian` (exact rectangular
/// Kuhn–Munkres, handling $M_i \le M_{i+1}$ and $M_i > M_{i+1}$ via transpose)
/// and `ModeTrackingMethodIR::OverlapGreedy`. Prunes blocked edges after optimal
/// matching and returns sorted `(from_slot, to_slot, overlap)` tuples.
pub fn solve_rectangular_hungarian_assignment(
    overlap_matrix: &[Vec<f64>],
    freqs_from: &[f64],
    freqs_to: &[f64],
    config: &ParametricModeTrackingIR,
) -> Vec<(usize, usize, f64)> {
    let m_from = overlap_matrix.len();
    if m_from == 0 || config.validate().is_err() {
        return Vec::new();
    }
    let m_to = overlap_matrix[0].len();
    if m_to == 0
        || overlap_matrix.iter().any(|row| row.len() != m_to)
        || freqs_from.len() != m_from
        || freqs_to.len() != m_to
    {
        return Vec::new();
    }

    let r = m_from.min(m_to);
    let c_block = (r as f64) + 1.0;

    let mut allowed = vec![vec![false; m_to]; m_from];
    let mut cost = vec![vec![c_block; m_to]; m_from];
    for m in 0..m_from {
        for n in 0..m_to {
            let o = overlap_matrix[m][n];
            if !o.is_finite() || o < config.overlap_floor {
                continue;
            }
            let freq_ok = match config.frequency_window_hz {
                None => true,
                Some(window) => {
                    freqs_from[m].is_finite()
                        && freqs_to[n].is_finite()
                        && (freqs_to[n] - freqs_from[m]).abs() <= window
                }
            };
            if freq_ok {
                let o_clamped = o.clamp(0.0, 1.0);
                allowed[m][n] = true;
                cost[m][n] = 1.0 - o_clamped;
            }
        }
    }

    let mut pairs: Vec<(usize, usize, f64)> = match config.method {
        ModeTrackingMethodIR::OverlapHungarian => {
            let mut matched = Vec::new();
            if m_from <= m_to {
                let assign = hungarian_min_cost_rectangular(&cost);
                for (m, n) in assign.into_iter().enumerate() {
                    if allowed[m][n] && cost[m][n] < c_block - BLOCK_PRUNE_EPS {
                        matched.push((m, n, overlap_matrix[m][n].clamp(0.0, 1.0)));
                    }
                }
            } else {
                let mut transposed = vec![vec![c_block; m_from]; m_to];
                for m in 0..m_from {
                    for n in 0..m_to {
                        transposed[n][m] = cost[m][n];
                    }
                }
                let assign = hungarian_min_cost_rectangular(&transposed);
                for (n, m) in assign.into_iter().enumerate() {
                    if allowed[m][n] && cost[m][n] < c_block - BLOCK_PRUNE_EPS {
                        matched.push((m, n, overlap_matrix[m][n].clamp(0.0, 1.0)));
                    }
                }
            }
            matched
        }
        ModeTrackingMethodIR::OverlapGreedy => {
            let mut candidates = Vec::new();
            for m in 0..m_from {
                for n in 0..m_to {
                    if allowed[m][n] {
                        candidates.push((m, n, overlap_matrix[m][n].clamp(0.0, 1.0)));
                    }
                }
            }
            candidates.sort_by(|lhs, rhs| {
                rhs.2
                    .total_cmp(&lhs.2)
                    .then_with(|| lhs.0.cmp(&rhs.0))
                    .then_with(|| lhs.1.cmp(&rhs.1))
            });
            let mut used_from = vec![false; m_from];
            let mut used_to = vec![false; m_to];
            let mut matched = Vec::new();
            for (m, n, o) in candidates {
                if !used_from[m] && !used_to[n] {
                    used_from[m] = true;
                    used_to[n] = true;
                    matched.push((m, n, o));
                }
            }
            matched
        }
    };

    pairs.sort_by_key(|&(m, n, _)| (m, n));
    pairs
}

fn validate_step(
    step: &ParametricStepSpectrum,
    reference: Option<&ParametricStepSpectrum>,
    location: &str,
) -> Result<(), ParametricTrackingError> {
    if step.m0_unit.is_empty() {
        return Err(ParametricTrackingError::LengthMismatch {
            context: format!("{location}.m0_unit (must be non-empty)"),
            expected: 1,
            actual: 0,
        });
    }
    if step.mass_weights.len() != step.m0_unit.len() {
        return Err(ParametricTrackingError::LengthMismatch {
            context: format!("{location}.mass_weights"),
            expected: step.m0_unit.len(),
            actual: step.mass_weights.len(),
        });
    }

    let _ = to_u32(step.case_index, &format!("{location}.case_index"))?;
    let _ = to_u32(step.k_index, &format!("{location}.k_index"))?;

    let mut active_sites = 0usize;
    for (q, (&w, &m0)) in step
        .mass_weights
        .iter()
        .zip(step.m0_unit.iter())
        .enumerate()
    {
        if !w.is_finite() || w < 0.0 {
            return Err(ParametricTrackingError::InvalidMassWeight {
                node_index: q,
                weight: w,
            });
        }
        if w > 0.0 {
            active_sites += 1;
            if !m0[0].is_finite() || !m0[1].is_finite() || !m0[2].is_finite() {
                return Err(ParametricTrackingError::NonFiniteValue {
                    context: format!("{location}.m0_unit[{q}]"),
                });
            }
            if normalize_unit_vec3(m0).is_none() {
                return Err(ParametricTrackingError::ZeroNormVector {
                    context: format!("{location}.m0_unit[{q}]"),
                });
            }
        }
    }
    if active_sites == 0 {
        return Err(ParametricTrackingError::InvalidMassWeight {
            node_index: 0,
            weight: 0.0,
        });
    }

    if let Some(ref_step) = reference {
        if step.topology_fingerprint != ref_step.topology_fingerprint {
            return Err(ParametricTrackingError::TopologyMismatch {
                expected: ref_step.topology_fingerprint.clone(),
                found: step.topology_fingerprint.clone(),
                location: location.to_string(),
            });
        }
        if step.m0_unit.len() != ref_step.m0_unit.len() {
            return Err(ParametricTrackingError::LengthMismatch {
                context: format!("{location}.m0_unit vs reference"),
                expected: ref_step.m0_unit.len(),
                actual: step.m0_unit.len(),
            });
        }
        for (q, (&w_ref, &w_cur)) in ref_step
            .mass_weights
            .iter()
            .zip(step.mass_weights.iter())
            .enumerate()
        {
            let active_mismatch = (w_ref == 0.0) != (w_cur == 0.0);
            let rel_mismatch = (w_cur - w_ref).abs() > MASS_WEIGHT_REL_TOL * w_cur.max(w_ref);
            if active_mismatch || rel_mismatch {
                return Err(ParametricTrackingError::MassWeightMismatch {
                    node_index: q,
                    expected: w_ref,
                    actual: w_cur,
                    location: location.to_string(),
                });
            }
        }
    }

    let expected_vec_len = step.m0_unit.len().checked_mul(COMPONENTS_PER_SITE).ok_or(
        ParametricTrackingError::IndexOverflow {
            context: format!("{location}.eigenvector expected length"),
            value: step.m0_unit.len(),
        },
    )?;

    let mut seen_mode_indices = BTreeSet::new();
    for (slot, mode) in step.modes.iter().enumerate() {
        let _ = to_u32(
            mode.mode_index,
            &format!("{location}.modes[{slot}].mode_index"),
        )?;
        if !seen_mode_indices.insert(mode.mode_index) {
            return Err(ParametricTrackingError::DuplicateModeIndex {
                location: location.to_string(),
                mode_index: mode.mode_index,
            });
        }
        if !mode.freq_hz.is_finite() {
            return Err(ParametricTrackingError::NonFiniteValue {
                context: format!("{location}.modes[{slot}].freq_hz"),
            });
        }
        if mode.eigenvector.len() != expected_vec_len {
            return Err(ParametricTrackingError::LengthMismatch {
                context: format!("{location}.modes[{slot}].eigenvector"),
                expected: expected_vec_len,
                actual: mode.eigenvector.len(),
            });
        }
        let mut active_scale = 0.0_f64;
        for (q, &w) in step.mass_weights.iter().enumerate() {
            let base = q * COMPONENTS_PER_SITE;
            for c in 0..COMPONENTS_PER_SITE {
                let val = mode.eigenvector[base + c];
                if !val.re.is_finite() || !val.im.is_finite() {
                    return Err(ParametricTrackingError::NonFiniteValue {
                        context: format!("{location}.modes[{slot}].eigenvector[{}]", base + c),
                    });
                }
                if w > 0.0 {
                    active_scale = active_scale.max(val.re.abs().max(val.im.abs()));
                }
            }
        }
        if !(active_scale.is_finite() && active_scale > 0.0) {
            return Err(ParametricTrackingError::ZeroNormVector {
                context: format!("{location}.modes[{slot}].eigenvector on active sites"),
            });
        }
    }

    Ok(())
}

fn compute_overlap_matrix(
    left_vectors: &[Vec<Complex64>],
    right_modes: &[ParametricModeSample],
    mass_weights: &[f64],
) -> Result<Vec<Vec<f64>>, ParametricTrackingError> {
    let mut matrix = vec![vec![0.0_f64; right_modes.len()]; left_vectors.len()];
    for (m, u) in left_vectors.iter().enumerate() {
        for (n, right_mode) in right_modes.iter().enumerate() {
            matrix[m][n] = squared_mass_weighted_overlap(u, &right_mode.eigenvector, mass_weights)?;
        }
    }
    Ok(matrix)
}

#[derive(Debug, Clone)]
struct DormantBranch {
    branch_id: i32,
    last_step_idx: usize,
    freq_hz: f64,
    /// Eigenvector parallel-transported step-by-step onto the current step's tangent space.
    transported_vec: Vec<Complex64>,
}

fn allocate_branch_id(next_branch_id: &mut i32) -> Result<i32, ParametricTrackingError> {
    let id = *next_branch_id;
    *next_branch_id = id.checked_add(1).ok_or(ParametricTrackingError::IndexOverflow {
        context: "branch_id".to_string(),
        value: id as usize,
    })?;
    Ok(id)
}

/// Track eigenmode branches along a 1D swept parameter sequence with
/// minimal-rotation $\mathrm{SO}(3)$ parallel transport, discontinuous
/// switching-boundary detection, rectangular Kuhn–Munkres assignment, and
/// `max_branch_gap` gap bridging (never crossing a `SwitchingBoundary`).
///
/// Interval diagnostics (`matched_min_overlap_per_interval`,
/// `unmatched_count_per_interval`, `max_delta_m_per_interval`) report direct
/// adjacent-step $(i \to i+1)$ transitions for downstream `AdaptiveBisection`.
/// Each point records its matched squared overlap along the swept 1D axis in
/// `overlap_prev_axis0` (with `overlap_prev_k = None`), and inactive padding
/// sites (`mass_weights[q] == 0.0`) are skipped cleanly.
pub fn track_parametric_branches_1d(
    steps: &[ParametricStepSpectrum],
    config: &ParametricModeTrackingIR,
) -> Result<TrackedParametricSummary1DIR, ParametricTrackingError> {
    config
        .validate()
        .map_err(ParametricTrackingError::InvalidConfig)?;

    if steps.is_empty() {
        return Ok(TrackedParametricSummary1DIR {
            axis_len: 0,
            mode_count: 0,
            matched_min_overlap_per_interval: Vec::new(),
            unmatched_count_per_interval: Vec::new(),
            max_delta_m_per_interval: Vec::new(),
            switching_boundaries: Vec::new(),
            points: Vec::new(),
        });
    }

    for (idx, step) in steps.iter().enumerate() {
        let loc = format!(
            "1D step {idx} (case={}, k={})",
            step.case_index, step.k_index
        );
        validate_step(step, if idx == 0 { None } else { Some(&steps[0]) }, &loc)?;
    }

    let axis_len = steps.len();
    let mode_count = steps.iter().map(|s| s.modes.len()).max().unwrap_or(0);
    let interval_count = axis_len.saturating_sub(1);

    let mut matched_min_overlap_per_interval = Vec::with_capacity(interval_count);
    let mut unmatched_count_per_interval = Vec::with_capacity(interval_count);
    let mut max_delta_m_per_interval = Vec::with_capacity(interval_count);
    let mut switching_boundaries = Vec::new();
    let mut points = Vec::new();

    let mut next_branch_id: i32 = 0;

    // Seed step 0 with fresh branch identifiers.
    let mut prev_branch_ids: Vec<i32> = Vec::with_capacity(steps[0].modes.len());
    for mode in &steps[0].modes {
        let branch_id = allocate_branch_id(&mut next_branch_id)?;
        prev_branch_ids.push(branch_id);
        points.push(TrackedParametricPointIR {
            case_index: to_u32(steps[0].case_index, "case_index")?,
            k_index: to_u32(steps[0].k_index, "k_index")?,
            raw_mode_index: to_u32(mode.mode_index, "raw_mode_index")?,
            branch_id,
            overlap_prev_axis0: None,
            overlap_prev_k: None,
        });
    }

    let mut dormant_branches: Vec<DormantBranch> = Vec::new();

    for i in 0..interval_count {
        let prev = &steps[i];
        let next = &steps[i + 1];
        let next_step_idx = i + 1;

        // Evaluate switching criterion BEFORE calling minimal-rotation Rodrigues.
        let (max_delta_m, _min_cos, marker) = check_switching_boundary(
            0,
            i,
            next_step_idx,
            &prev.m0_unit,
            &next.m0_unit,
            &prev.mass_weights,
            config.switching_threshold,
            config.antiparallel_eps,
        );
        max_delta_m_per_interval.push(max_delta_m);

        if let Some(boundary_marker) = marker {
            switching_boundaries.push(boundary_marker);
            matched_min_overlap_per_interval.push(None);
            unmatched_count_per_interval.push(prev.modes.len().max(next.modes.len()));
            // Discontinuous magnetic jump: terminate all pre-jump & dormant branches cleanly.
            dormant_branches.clear();

            let mut cur_branch_ids = Vec::with_capacity(next.modes.len());
            for mode in &next.modes {
                let branch_id = allocate_branch_id(&mut next_branch_id)?;
                cur_branch_ids.push(branch_id);
                points.push(TrackedParametricPointIR {
                    case_index: to_u32(next.case_index, "case_index")?,
                    k_index: to_u32(next.k_index, "k_index")?,
                    raw_mode_index: to_u32(mode.mode_index, "raw_mode_index")?,
                    branch_id,
                    overlap_prev_axis0: None,
                    overlap_prev_k: None,
                });
            }
            prev_branch_ids = cur_branch_ids;
            continue;
        }

        // Smooth non-switching transition: precompute site-wise SO(3) transport matrices.
        let rotations = precompute_site_rotations(
            &prev.m0_unit,
            &next.m0_unit,
            &prev.mass_weights,
            config.antiparallel_eps,
        )
        .ok_or_else(|| ParametricTrackingError::NonFiniteValue {
            context: format!("SO(3) rotation across interval ({i}, {next_step_idx})"),
        })?;

        let mut transported_prev: Vec<Vec<Complex64>> = Vec::with_capacity(prev.modes.len());
        for (slot, mode) in prev.modes.iter().enumerate() {
            let tv = apply_precomputed_rotations(&rotations, &mode.eigenvector).ok_or_else(
                || ParametricTrackingError::NonFiniteValue {
                    context: format!(
                        "parallel transport of step {i} mode slot {slot} to step {next_step_idx}"
                    ),
                },
            )?;
            transported_prev.push(tv);
        }

        // Advance any surviving dormant branches along this smooth step as well.
        for dormant in &mut dormant_branches {
            let tv = apply_precomputed_rotations(&rotations, &dormant.transported_vec).ok_or_else(
                || ParametricTrackingError::NonFiniteValue {
                    context: format!(
                        "parallel transport of dormant branch {} across interval ({i}, {next_step_idx})",
                        dormant.branch_id
                    ),
                },
            )?;
            dormant.transported_vec = tv;
        }

        // Direct step-to-step assignment pi* (Eq. eq-hungarian-branch-assignment).
        let freqs_prev: Vec<f64> = prev.modes.iter().map(|m| m.freq_hz).collect();
        let freqs_next: Vec<f64> = next.modes.iter().map(|m| m.freq_hz).collect();
        let matches = if !transported_prev.is_empty() && !next.modes.is_empty() {
            let overlap_mat =
                compute_overlap_matrix(&transported_prev, &next.modes, &prev.mass_weights)?;
            solve_rectangular_hungarian_assignment(&overlap_mat, &freqs_prev, &freqs_next, config)
        } else {
            Vec::new()
        };

        let min_overlap = if matches.is_empty() {
            None
        } else {
            Some(
                matches
                    .iter()
                    .map(|&(_, _, o)| o)
                    .fold(f64::INFINITY, f64::min),
            )
        };
        matched_min_overlap_per_interval.push(min_overlap);
        unmatched_count_per_interval
            .push(prev.modes.len().max(next.modes.len()).saturating_sub(matches.len()));

        let mut prev_matched = vec![false; prev.modes.len()];
        let mut next_assigned: Vec<Option<(i32, f64)>> = vec![None; next.modes.len()];
        for &(m, n, overlap) in &matches {
            prev_matched[m] = true;
            next_assigned[n] = Some((prev_branch_ids[m], overlap));
        }

        // Optional gap bridging (max_branch_gap > 0) for modes unmatched on the direct edge.
        let mut matched_dormant_indices: BTreeSet<usize> = BTreeSet::new();
        if config.max_branch_gap > 0 && !dormant_branches.is_empty() {
            let unmatched_next_slots: Vec<usize> = next_assigned
                .iter()
                .enumerate()
                .filter_map(|(n, slot)| slot.is_none().then_some(n))
                .collect();

            if !unmatched_next_slots.is_empty() {
                let eligible_dormant_indices: Vec<usize> = dormant_branches
                    .iter()
                    .enumerate()
                    .filter_map(|(d_idx, d)| {
                        let skipped_steps = next_step_idx.saturating_sub(d.last_step_idx + 1);
                        (skipped_steps >= 1 && skipped_steps <= config.max_branch_gap as usize)
                            .then_some(d_idx)
                    })
                    .collect();

                if !eligible_dormant_indices.is_empty() {
                    let mut dormant_ov =
                        vec![vec![0.0_f64; unmatched_next_slots.len()]; eligible_dormant_indices.len()];
                    let mut dormant_freqs = Vec::with_capacity(eligible_dormant_indices.len());
                    for (row, &d_idx) in eligible_dormant_indices.iter().enumerate() {
                        dormant_freqs.push(dormant_branches[d_idx].freq_hz);
                        for (col, &n_slot) in unmatched_next_slots.iter().enumerate() {
                            dormant_ov[row][col] = squared_mass_weighted_overlap(
                                &dormant_branches[d_idx].transported_vec,
                                &next.modes[n_slot].eigenvector,
                                &prev.mass_weights,
                            )?;
                        }
                    }
                    let unmatched_freqs: Vec<f64> = unmatched_next_slots
                        .iter()
                        .map(|&n_slot| next.modes[n_slot].freq_hz)
                        .collect();
                    let gap_matches = solve_rectangular_hungarian_assignment(
                        &dormant_ov,
                        &dormant_freqs,
                        &unmatched_freqs,
                        config,
                    );
                    for (row, col, overlap) in gap_matches {
                        let d_idx = eligible_dormant_indices[row];
                        let n_slot = unmatched_next_slots[col];
                        matched_dormant_indices.insert(d_idx);
                        next_assigned[n_slot] = Some((dormant_branches[d_idx].branch_id, overlap));
                    }
                }
            }
        }

        // Emit points for step `next_step_idx` and record active branch IDs.
        let mut cur_branch_ids = Vec::with_capacity(next.modes.len());
        for (n_slot, mode) in next.modes.iter().enumerate() {
            let (branch_id, overlap_prev_axis0) = match next_assigned[n_slot] {
                Some((bid, ov)) => (bid, Some(ov)),
                None => (allocate_branch_id(&mut next_branch_id)?, None),
            };
            cur_branch_ids.push(branch_id);
            points.push(TrackedParametricPointIR {
                case_index: to_u32(next.case_index, "case_index")?,
                k_index: to_u32(next.k_index, "k_index")?,
                raw_mode_index: to_u32(mode.mode_index, "raw_mode_index")?,
                branch_id,
                overlap_prev_axis0,
                overlap_prev_k: None,
            });
        }

        // Update dormant branch pool for future steps (respecting max_branch_gap).
        if config.max_branch_gap > 0 {
            let max_gap = config.max_branch_gap as usize;
            let mut next_dormant = Vec::new();
            for (d_idx, d) in dormant_branches.into_iter().enumerate() {
                if !matched_dormant_indices.contains(&d_idx)
                    && next_step_idx.saturating_sub(d.last_step_idx) <= max_gap
                {
                    next_dormant.push(d);
                }
            }
            for (m, tv) in transported_prev.into_iter().enumerate() {
                if !prev_matched[m] && next_step_idx.saturating_sub(i) <= max_gap {
                    next_dormant.push(DormantBranch {
                        branch_id: prev_branch_ids[m],
                        last_step_idx: i,
                        freq_hz: prev.modes[m].freq_hz,
                        transported_vec: tv,
                    });
                }
            }
            dormant_branches = next_dormant;
        } else {
            dormant_branches.clear();
        }

        prev_branch_ids = cur_branch_ids;
    }

    Ok(TrackedParametricSummary1DIR {
        axis_len,
        mode_count,
        matched_min_overlap_per_interval,
        unmatched_count_per_interval,
        max_delta_m_per_interval,
        switching_boundaries,
        points,
    })
}

#[derive(Debug, Clone)]
enum GridEdgeState {
    SeveredBySwitching {
        max_delta_m: f64,
        antiparallel_triggered: bool,
    },
    EmptyMatching,
    Active {
        /// `(from_mode_slot, to_mode_slot, squared_overlap)` in canonical edge direction.
        matches: Vec<(usize, usize, f64)>,
        /// Edge confidence score $s(e) = \min_{(m,n) \in \pi_e^*} O_{mn}(e)$.
        confidence: f64,
    },
}

impl GridEdgeState {
    fn map_forward(&self, from_slot: usize) -> Option<usize> {
        match self {
            Self::Active { matches, .. } => matches
                .iter()
                .find_map(|&(m, n, _)| (m == from_slot).then_some(n)),
            _ => None,
        }
    }

    fn map_reverse(&self, to_slot: usize) -> Option<usize> {
        match self {
            Self::Active { matches, .. } => matches
                .iter()
                .find_map(|&(m, n, _)| (n == to_slot).then_some(m)),
            _ => None,
        }
    }

    fn overlap_for_to_slot(&self, to_slot: usize) -> Option<f64> {
        match self {
            Self::Active { matches, .. } => matches
                .iter()
                .find_map(|&(_, n, o)| (n == to_slot).then_some(o)),
            _ => None,
        }
    }
}

struct DisjointSet {
    parent: Vec<usize>,
    rank: Vec<u8>,
}

impl DisjointSet {
    fn new(size: usize) -> Self {
        Self {
            parent: (0..size).collect(),
            rank: vec![0; size],
        }
    }

    fn find(&mut self, mut x: usize) -> usize {
        while self.parent[x] != x {
            let p = self.parent[x];
            self.parent[x] = self.parent[p];
            x = p;
        }
        x
    }

    fn union(&mut self, a: usize, b: usize) -> bool {
        let ra = self.find(a);
        let rb = self.find(b);
        if ra == rb {
            return false;
        }
        if self.rank[ra] < self.rank[rb] {
            self.parent[ra] = rb;
        } else if self.rank[ra] > self.rank[rb] {
            self.parent[rb] = ra;
        } else {
            self.parent[rb] = ra;
            self.rank[ra] += 1;
        }
        true
    }
}

struct CandidateEdge {
    u: usize,
    v: usize,
    axis: u8,
    confidence: f64,
    matches: Vec<(usize, usize, f64)>,
}

/// Track global 2D $(B, \mathbf{k})$ eigenmode sheets via Maximum-Confidence
/// Spanning Forest $T^*$ (Note 0835 Eq. `eq-2d-mcst-sheet-labeling`) and
/// optional $2 \times 2$ elementary plaquette holonomy diagnostics
/// (Eq. `eq-plaquette-holonomy-diagnostic`).
///
/// `grid` is indexed as `grid[axis0_idx][k_idx]` of rectangular shape `N_B × N_k`:
/// - Along axis 0 ($B$): checks `SwitchingBoundary` first, applies minimal-rotation
///   $\mathrm{SO}(3)$ parallel transport $R_i$, then squared overlap + assignment.
/// - Along axis 1 ($\mathbf{k}$): uses $R = \mathbf{I}$ with the identical
///   squared mass-weighted overlap metric so edge confidences $s(e)$ are directly
///   comparable across both axes.
pub fn track_parametric_sheets_2d(
    grid: &[Vec<ParametricStepSpectrum>],
    config: &ParametricModeTrackingIR,
) -> Result<TrackedParametricSheets2DIR, ParametricTrackingError> {
    config
        .validate()
        .map_err(ParametricTrackingError::InvalidConfig)?;

    let axis0_len = grid.len();
    if axis0_len == 0 {
        return Ok(TrackedParametricSheets2DIR {
            axis0_len: 0,
            k_len: 0,
            mode_count: 0,
            switching_boundaries: Vec::new(),
            holonomy_warnings: Vec::new(),
            points: Vec::new(),
        });
    }

    let k_len = grid[0].len();
    for (i, row) in grid.iter().enumerate() {
        if row.len() != k_len {
            return Err(ParametricTrackingError::InvalidGridShape {
                detail: format!(
                    "row {i} has length {}, expected {k_len} to match row 0",
                    row.len()
                ),
            });
        }
    }
    if k_len == 0 {
        return Ok(TrackedParametricSheets2DIR {
            axis0_len,
            k_len: 0,
            mode_count: 0,
            switching_boundaries: Vec::new(),
            holonomy_warnings: Vec::new(),
            points: Vec::new(),
        });
    }

    let reference = &grid[0][0];
    let mut mode_count = 0usize;
    for (i, row) in grid.iter().enumerate() {
        let mut row_ref_m0_unit: Vec<Option<[f64; 3]>> = Vec::new();
        for (j, cell) in row.iter().enumerate() {
            let loc = format!(
                "2D cell ({i}, {j}) (case={}, k={})",
                cell.case_index, cell.k_index
            );
            validate_step(
                cell,
                if i == 0 && j == 0 {
                    None
                } else {
                    Some(reference)
                },
                &loc,
            )?;
            mode_count = mode_count.max(cell.modes.len());

            if j == 0 {
                row_ref_m0_unit = cell
                    .mass_weights
                    .iter()
                    .zip(cell.m0_unit.iter())
                    .map(|(&w, &m0)| (w > 0.0).then(|| normalize_unit_vec3(m0)).flatten())
                    .collect();
            } else {
                // Fail-closed check: equilibrium magnetization m0 must be invariant along
                // the inner k-axis at fixed outer parameter step i (Note 0835: R = I on k-edges).
                let mut worst_delta = 0.0_f64;
                let mut worst_site = 0usize;
                for (q, ref_m0) in row_ref_m0_unit.iter().enumerate() {
                    let Some(a) = ref_m0 else {
                        continue;
                    };
                    let b = normalize_unit_vec3(cell.m0_unit[q]).ok_or_else(|| {
                        ParametricTrackingError::ZeroNormVector {
                            context: format!("{loc}.m0_unit[{q}]"),
                        }
                    })?;
                    let dx = b[0] - a[0];
                    let dy = b[1] - a[1];
                    let dz = b[2] - a[2];
                    let delta = (dx * dx + dy * dy + dz * dz).sqrt();
                    if delta > worst_delta {
                        worst_delta = delta;
                        worst_site = q;
                    }
                }
                if worst_delta > EQUILIBRIUM_K_INVARIANCE_TOL {
                    return Err(ParametricTrackingError::EquilibriumMismatchAlongK {
                        axis0_index: i,
                        k_index: j,
                        site_index: worst_site,
                        max_delta: worst_delta,
                    });
                }
            }
        }
    }

    // 1. Evaluate all axis-0 (B) edges: (i, j) -> (i + 1, j).
    //    Because m0 is verified invariant along k for each row i, check_switching_boundary
    //    and precompute_site_rotations are computed once per interval (i -> i + 1).
    let b_intervals = axis0_len.saturating_sub(1);
    let mut b_edges: Vec<Vec<GridEdgeState>> = Vec::with_capacity(b_intervals);
    let mut switching_boundaries: Vec<SwitchingBoundaryMarkerIR> = Vec::new();

    for i in 0..b_intervals {
        let row_from_ref = &grid[i][0];
        let row_to_ref = &grid[i + 1][0];

        let (_max_dm, _min_cos, marker) = check_switching_boundary(
            0,
            i,
            i + 1,
            &row_from_ref.m0_unit,
            &row_to_ref.m0_unit,
            &row_from_ref.mass_weights,
            config.switching_threshold,
            config.antiparallel_eps,
        );
        if let Some(m) = marker {
            let edge_state = GridEdgeState::SeveredBySwitching {
                max_delta_m: m.max_delta_m,
                antiparallel_triggered: m.antiparallel_triggered,
            };
            switching_boundaries.push(m);
            b_edges.push(vec![edge_state; k_len]);
            continue;
        }

        let rotations = precompute_site_rotations(
            &row_from_ref.m0_unit,
            &row_to_ref.m0_unit,
            &row_from_ref.mass_weights,
            config.antiparallel_eps,
        )
        .ok_or_else(|| ParametricTrackingError::NonFiniteValue {
            context: format!("SO(3) rotation across 2D B-interval ({i} -> {})", i + 1),
        })?;

        let mut row_edges = Vec::with_capacity(k_len);
        for j in 0..k_len {
            let u = &grid[i][j];
            let v = &grid[i + 1][j];

            if u.modes.is_empty() || v.modes.is_empty() {
                row_edges.push(GridEdgeState::EmptyMatching);
                continue;
            }

            let mut transported_u = Vec::with_capacity(u.modes.len());
            for (slot, mode) in u.modes.iter().enumerate() {
                let tv = apply_precomputed_rotations(&rotations, &mode.eigenvector).ok_or_else(
                    || ParametricTrackingError::NonFiniteValue {
                        context: format!(
                            "parallel transport on 2D B-edge ({i},{j})->({},{j}) mode slot {slot}",
                            i + 1
                        ),
                    },
                )?;
                transported_u.push(tv);
            }

            let overlap_mat = compute_overlap_matrix(&transported_u, &v.modes, &u.mass_weights)?;
            let freqs_u: Vec<f64> = u.modes.iter().map(|m| m.freq_hz).collect();
            let freqs_v: Vec<f64> = v.modes.iter().map(|m| m.freq_hz).collect();
            let matches =
                solve_rectangular_hungarian_assignment(&overlap_mat, &freqs_u, &freqs_v, config);
            if matches.is_empty() {
                row_edges.push(GridEdgeState::EmptyMatching);
            } else {
                let confidence = matches
                    .iter()
                    .map(|&(_, _, o)| o)
                    .fold(f64::INFINITY, f64::min);
                row_edges.push(GridEdgeState::Active {
                    matches,
                    confidence,
                });
            }
        }
        b_edges.push(row_edges);
    }

    // 2. Evaluate all axis-1 (k) edges: (i, j) -> (i, j + 1) with R = I and squared overlap.
    let k_intervals = k_len.saturating_sub(1);
    let mut k_edges: Vec<Vec<GridEdgeState>> = Vec::with_capacity(axis0_len);
    for i in 0..axis0_len {
        let mut row_edges = Vec::with_capacity(k_intervals);
        for j in 0..k_intervals {
            let u = &grid[i][j];
            let v = &grid[i][j + 1];

            if u.modes.is_empty() || v.modes.is_empty() {
                row_edges.push(GridEdgeState::EmptyMatching);
                continue;
            }

            let mut overlap_mat = vec![vec![0.0_f64; v.modes.len()]; u.modes.len()];
            for (m, mu) in u.modes.iter().enumerate() {
                for (n, mv) in v.modes.iter().enumerate() {
                    overlap_mat[m][n] = squared_mass_weighted_overlap(
                        &mu.eigenvector,
                        &mv.eigenvector,
                        &u.mass_weights,
                    )?;
                }
            }
            let freqs_u: Vec<f64> = u.modes.iter().map(|m| m.freq_hz).collect();
            let freqs_v: Vec<f64> = v.modes.iter().map(|m| m.freq_hz).collect();
            let matches =
                solve_rectangular_hungarian_assignment(&overlap_mat, &freqs_u, &freqs_v, config);
            if matches.is_empty() {
                row_edges.push(GridEdgeState::EmptyMatching);
            } else {
                let confidence = matches
                    .iter()
                    .map(|&(_, _, o)| o)
                    .fold(f64::INFINITY, f64::min);
                row_edges.push(GridEdgeState::Active {
                    matches,
                    confidence,
                });
            }
        }
        k_edges.push(row_edges);
    }

    // 3. Build Maximum-Confidence Spanning Forest T* via Kruskal (Eq. eq-2d-mcst-sheet-labeling).
    let vertex_id = |i: usize, j: usize| i * k_len + j;
    let num_vertices = axis0_len * k_len;
    let mut candidates: Vec<CandidateEdge> = Vec::new();

    for i in 0..b_intervals {
        for j in 0..k_len {
            if let GridEdgeState::Active {
                matches,
                confidence,
            } = &b_edges[i][j]
            {
                candidates.push(CandidateEdge {
                    u: vertex_id(i, j),
                    v: vertex_id(i + 1, j),
                    axis: 0,
                    confidence: *confidence,
                    matches: matches.clone(),
                });
            }
        }
    }
    for i in 0..axis0_len {
        for j in 0..k_intervals {
            if let GridEdgeState::Active {
                matches,
                confidence,
            } = &k_edges[i][j]
            {
                candidates.push(CandidateEdge {
                    u: vertex_id(i, j),
                    v: vertex_id(i, j + 1),
                    axis: 1,
                    confidence: *confidence,
                    matches: matches.clone(),
                });
            }
        }
    }

    candidates.sort_by(|lhs, rhs| {
        rhs.confidence
            .total_cmp(&lhs.confidence)
            .then_with(|| lhs.u.cmp(&rhs.u))
            .then_with(|| lhs.v.cmp(&rhs.v))
            .then_with(|| lhs.axis.cmp(&rhs.axis))
    });

    let mut dsu = DisjointSet::new(num_vertices);
    // Forest adjacency list: adj[u] stores (neighbor_v, vec![(u_mode_slot, v_mode_slot)]).
    let mut forest_adj: Vec<Vec<(usize, Vec<(usize, usize)>)>> = vec![Vec::new(); num_vertices];
    for edge in candidates {
        if dsu.union(edge.u, edge.v) {
            let fwd: Vec<(usize, usize)> = edge.matches.iter().map(|&(m, n, _)| (m, n)).collect();
            let rev: Vec<(usize, usize)> = edge.matches.iter().map(|&(m, n, _)| (n, m)).collect();
            forest_adj[edge.u].push((edge.v, fwd));
            forest_adj[edge.v].push((edge.u, rev));
        }
    }
    for neighbors in &mut forest_adj {
        neighbors.sort_by_key(|(v, _)| *v);
    }

    // 4. Propagate global sheet identifiers across every connected component of T*.
    let mut branch_ids: Vec<Vec<Option<i32>>> = Vec::with_capacity(num_vertices);
    for i in 0..axis0_len {
        for j in 0..k_len {
            branch_ids.push(vec![None; grid[i][j].modes.len()]);
        }
    }

    let mut visited = vec![false; num_vertices];
    let mut next_branch_id: i32 = 0;

    for root in 0..num_vertices {
        if visited[root] {
            continue;
        }
        visited[root] = true;
        for slot in &mut branch_ids[root] {
            *slot = Some(allocate_branch_id(&mut next_branch_id)?);
        }

        let mut queue = VecDeque::new();
        queue.push_back(root);
        while let Some(u) = queue.pop_front() {
            for (v, pairs) in &forest_adj[u] {
                let v = *v;
                if visited[v] {
                    continue;
                }
                visited[v] = true;
                for &(u_slot, v_slot) in pairs {
                    if let Some(bid) = branch_ids[u][u_slot] {
                        branch_ids[v][v_slot] = Some(bid);
                    }
                }
                for slot in &mut branch_ids[v] {
                    if slot.is_none() {
                        *slot = Some(allocate_branch_id(&mut next_branch_id)?);
                    }
                }
                queue.push_back(v);
            }
        }
    }

    // 5. Materialize TrackedParametricPointIR records in deterministic (i, j, mode_slot) order.
    let mut points = Vec::new();
    for i in 0..axis0_len {
        for j in 0..k_len {
            let cell = &grid[i][j];
            let v_idx = vertex_id(i, j);
            for (slot, mode) in cell.modes.iter().enumerate() {
                let branch_id = branch_ids[v_idx][slot].unwrap_or(-1);
                let overlap_prev_axis0 = if i > 0 {
                    b_edges[i - 1][j].overlap_for_to_slot(slot)
                } else {
                    None
                };
                let overlap_prev_k = if j > 0 {
                    k_edges[i][j - 1].overlap_for_to_slot(slot)
                } else {
                    None
                };
                points.push(TrackedParametricPointIR {
                    case_index: to_u32(cell.case_index, "case_index")?,
                    k_index: to_u32(cell.k_index, "k_index")?,
                    raw_mode_index: to_u32(mode.mode_index, "raw_mode_index")?,
                    branch_id,
                    overlap_prev_axis0,
                    overlap_prev_k,
                });
            }
        }
    }

    // 6. Elementary 2x2 plaquette holonomy check (Note 0835 Eq. eq-plaquette-holonomy-diagnostic).
    let mut holonomy_warnings = Vec::new();
    if config.plaquette_holonomy_check && axis0_len >= 2 && k_len >= 2 {
        for i in 0..b_intervals {
            for j in 0..k_intervals {
                let e1 = &b_edges[i][j]; // (i, j) -> (i + 1, j)
                let e2 = &k_edges[i + 1][j]; // (i + 1, j) -> (i + 1, j + 1)
                let e3 = &b_edges[i][j + 1]; // reverse: (i + 1, j + 1) -> (i, j + 1)
                let e4 = &k_edges[i][j]; // reverse: (i, j + 1) -> (i, j)

                let edge_specs = [
                    (format!("({i},{j})->({},{j})", i + 1), e1),
                    (format!("({},{j})->({},{})", i + 1, i + 1, j + 1), e2),
                    (format!("({},{})->({i},{})", i + 1, j + 1, j + 1), e3),
                    (format!("({i},{})->({i},{j})", j + 1), e4),
                ];

                let mut broken_reasons = Vec::new();
                for (label, edge) in &edge_specs {
                    match edge {
                        GridEdgeState::SeveredBySwitching {
                            max_delta_m,
                            antiparallel_triggered,
                        } => {
                            broken_reasons.push(format!(
                                "switching_boundary on {label} (max_delta_m={max_delta_m:.4}, antiparallel={antiparallel_triggered})"
                            ));
                        }
                        GridEdgeState::EmptyMatching => {
                            broken_reasons.push(format!("empty_matching on {label}"));
                        }
                        GridEdgeState::Active { .. } => {}
                    }
                }

                if !broken_reasons.is_empty() {
                    holonomy_warnings.push(PlaquetteHolonomyWarningIR {
                        axis0_index: i,
                        k_index: j,
                        kind: PLAQUETTE_INCOMPLETE_KIND.to_string(),
                        detail: format!(
                            "plaquette ({i}, {j}) incomplete: {}",
                            broken_reasons.join("; ")
                        ),
                    });
                    continue;
                }

                // All 4 boundary edges are active: compose closed-loop permutation on surviving modes.
                let start_modes = grid[i][j].modes.len();
                let mut dropped_edges: BTreeSet<String> = BTreeSet::new();
                let mut surviving_map: Vec<(usize, usize)> = Vec::new();

                // Check rotational-symmetric edge completeness across all four corners.
                let corner_counts = [
                    (grid[i][j].modes.len(), grid[i + 1][j].modes.len()),
                    (grid[i + 1][j].modes.len(), grid[i + 1][j + 1].modes.len()),
                    (grid[i + 1][j + 1].modes.len(), grid[i][j + 1].modes.len()),
                    (grid[i][j + 1].modes.len(), grid[i][j].modes.len()),
                ];
                for ((label, edge), (m_src, m_dst)) in edge_specs.iter().zip(corner_counts) {
                    if let GridEdgeState::Active { matches, .. } = edge {
                        if matches.len() < m_src || matches.len() < m_dst {
                            dropped_edges.insert(label.clone());
                        }
                    }
                }

                for m0 in 0..start_modes {
                    let Some(m1) = e1.map_forward(m0) else {
                        dropped_edges.insert(edge_specs[0].0.clone());
                        continue;
                    };
                    let Some(m2) = e2.map_forward(m1) else {
                        dropped_edges.insert(edge_specs[1].0.clone());
                        continue;
                    };
                    let Some(m3) = e3.map_reverse(m2) else {
                        dropped_edges.insert(edge_specs[2].0.clone());
                        continue;
                    };
                    let Some(m4) = e4.map_reverse(m3) else {
                        dropped_edges.insert(edge_specs[3].0.clone());
                        continue;
                    };
                    surviving_map.push((m0, m4));
                }

                if !dropped_edges.is_empty() {
                    let edges_list: Vec<String> = dropped_edges.into_iter().collect();
                    holonomy_warnings.push(PlaquetteHolonomyWarningIR {
                        axis0_index: i,
                        k_index: j,
                        kind: PLAQUETTE_INCOMPLETE_KIND.to_string(),
                        detail: format!(
                            "plaquette ({i}, {j}) dropped tracked mode(s) on boundary edge(s): {}",
                            edges_list.join(", ")
                        ),
                    });
                }

                let permuted: Vec<(usize, usize)> = surviving_map
                    .iter()
                    .copied()
                    .filter(|&(src, dst)| src != dst)
                    .collect();
                if !permuted.is_empty() {
                    let mapping_str = surviving_map
                        .iter()
                        .map(|&(src, dst)| {
                            let src_mode_id = grid[i][j].modes[src].mode_index;
                            let dst_mode_id = grid[i][j].modes[dst].mode_index;
                            format!("{src_mode_id}->{dst_mode_id}")
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    holonomy_warnings.push(PlaquetteHolonomyWarningIR {
                        axis0_index: i,
                        k_index: j,
                        kind: PLAQUETTE_HOLONOMY_NONTRIVIAL_KIND.to_string(),
                        detail: format!(
                            "plaquette ({i}, {j}) non-trivial closed-loop holonomy permutation: {mapping_str}"
                        ),
                    });
                }
            }
        }
    }

    Ok(TrackedParametricSheets2DIR {
        axis0_len,
        k_len,
        mode_count,
        switching_boundaries,
        holonomy_warnings,
        points,
    })
}
