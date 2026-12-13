//! Safe binding for the bounded native FEM Fourier–Hill solver.
use super::{ffi, NativeFemBackend, RunError};
use serde::Serialize;
use std::{
    ffi::{c_void, CStr},
    mem::size_of,
    sync::atomic::AtomicBool,
};

const HILL_RTOL: f64 = 1.0e-8;
const REFINEMENT_RTOL: f64 = 1.0e-5;
const REPLICA_RTOL: f64 = 1.0e-5;
const OUTER_FRACTION: f64 = 1.0e-3;
// Keep this equal to the growth-cluster relative width in solve_dense_spectrum.
const GROWTH_CLUSTER_RTOL: f64 = 1.0e-8;

fn floquet_error(message: impl Into<String>) -> RunError {
    RunError {
        message: message.into(),
    }
}

#[derive(Clone, Copy)]
pub(crate) enum FloquetOrbitKind {
    Conservative,
    Driven,
    AutoOscillator { current_density_a_per_m2: f64 },
}

impl FloquetOrbitKind {
    fn autonomous(self) -> bool {
        !matches!(self, Self::Driven)
    }

    fn abi(self) -> u32 {
        match self {
            Self::Conservative => ffi::FULLMAG_FEM_FLOQUET_HILL_ORBIT_CONSERVATIVE_2A,
            Self::Driven => ffi::FULLMAG_FEM_FLOQUET_HILL_ORBIT_DRIVEN_2B,
            Self::AutoOscillator { .. } => ffi::FULLMAG_FEM_FLOQUET_HILL_ORBIT_AUTO_OSCILLATOR_2C,
        }
    }
}

pub(crate) struct FloquetOrbitOptions {
    pub phase_count: usize,
    pub angular_frequency_rad_s: f64,
    pub kind: FloquetOrbitKind,
    pub source_residual_tolerance: f64,
    pub rf_cos_a_per_m: [f64; 3],
    pub rf_sin_a_per_m: [f64; 3],
    pub hill_harmonics: u32,
    pub num_exponents: u32,
    pub goldstone_multiplier_tol: f64,
}

#[derive(Serialize)]
pub(crate) struct FloquetSpectrum {
    exponents_per_s: Vec<[f64; 2]>,
    multipliers: Vec<[f64; 2]>,
    max_growth_per_s: f64,
    growth_sign_resolution_per_s: f64,
    leading_exponent_sign: &'static str,
    pub max_backward_error: f64,
    orbit_relative_gilbert_residual: f64,
    spectrum_refinement_relative_error: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    replica_shift_relative_error: Option<f64>,
    maximum_outer_harmonic_fraction: f64,
    goldstone_multiplier_distance: Option<f64>,
    hill_harmonics: u32,
    refinement_hill_harmonics: u32,
    operator_phase_count: u32,
    active_node_count: u64,
    complex_matrix_dimension: u64,
    field_evaluations: u64,
    #[serde(skip_serializing)]
    pub gpu_receipt: Option<ffi::fullmag_fem_nonlinear_gpu_receipt_v1>,
    #[serde(skip_serializing)]
    pub gpu_poisson_receipt: Option<ffi::fullmag_fem_nonlinear_gpu_poisson_v1>,
}

fn classify_growth_sign(
    growth_per_s: f64,
    omega: f64,
    relative_spectral_error: f64,
) -> (&'static str, f64) {
    // When the requested count cuts a near-tied cluster, ordering by frequency
    // can omit its greatest real part. Include the full tie width in the sign resolution.
    let resolution_per_s = omega.max(1.0) * (relative_spectral_error + GROWTH_CLUSTER_RTOL);
    let sign = if growth_per_s > resolution_per_s {
        "positive"
    } else if growth_per_s < -resolution_per_s {
        "negative"
    } else {
        "near_neutral"
    };
    (sign, resolution_per_s)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FloquetSector {
    Volume,
    PeriodicCell {
        independent_nodes: u64,
        bloch_demag: bool,
    },
    TravelingWave {
        gamma: bool,
    },
}

impl FloquetSector {
    fn gpu_executor(self, kind: FloquetOrbitKind) -> Result<&'static str, RunError> {
        match (self, kind) {
            (Self::Volume, FloquetOrbitKind::Conservative | FloquetOrbitKind::Driven) => {
                Ok("mfem_cuda_fourier_hill_v1")
            }
            (Self::Volume, FloquetOrbitKind::AutoOscillator { .. }) => {
                Ok("mfem_cuda_dc_fourier_hill_v1")
            }
            (Self::PeriodicCell { .. }, FloquetOrbitKind::Driven) => {
                Ok("mfem_cuda_periodic_fourier_hill_v1")
            }
            _ => Err(floquet_error("unsupported orbit or sector in GPU Hill receipt")),
        }
    }
}

impl FloquetSpectrum {
    pub(crate) fn require_dc_poisson_work(&self) -> Result<(), RunError> {
        // The decoder already requires P*(1+2N) field samples on this lane.
        // Every one must also have a Poisson solve on a DC demag plan.
        if self.gpu_poisson_receipt.as_ref().map(|record| record.rhs_count)
            != Some(self.field_evaluations)
        {
            return Err(floquet_error(
                "2C DC Hill Poisson count must equal P*(1+2N) field evaluations",
            ));
        }
        Ok(())
    }
}

impl FloquetOrbitOptions {
    fn operator_phases(&self) -> Result<u32, RunError> {
        if !(1..=31).contains(&self.hill_harmonics)
            || !(1..=256).contains(&self.num_exponents)
            || !(2 * self.hill_harmonics as usize + 1..=128).contains(&self.phase_count)
            || !self.angular_frequency_rad_s.is_finite()
            || self.angular_frequency_rad_s <= 0.0
            || !(0.0 < self.source_residual_tolerance && self.source_residual_tolerance < 1.0)
            || self
                .rf_cos_a_per_m
                .iter()
                .chain(&self.rf_sin_a_per_m)
                .any(|x| !x.is_finite())
            || matches!(self.kind,FloquetOrbitKind::AutoOscillator {current_density_a_per_m2: j}
                        if !j.is_finite() || j == 0.)
            || (self.kind.autonomous()
                && (self.rf_cos_a_per_m != [0.0; 3] || self.rf_sin_a_per_m != [0.0; 3]))
            || (self.kind.autonomous()
                && !(0.0 < self.goldstone_multiplier_tol
                    && self.goldstone_multiplier_tol <= 1.0e-2))
        {
            return Err(floquet_error(
                "Floquet input dimensions or numerical controls are invalid",
            ));
        }
        let minimum = 4 * (self.hill_harmonics + 1) + 1;
        Ok(minimum.max(self.phase_count as u32) | 1)
    }
}

// The C ABI returns both quantities. An internally inconsistent pair cannot
// certify growth, even if the two individual buffers contain finite values.
fn multiplier_agrees(mu: &[f64], rho: &[f64], omega: f64) -> bool {
    use std::f64::consts::TAU;
    if mu.iter().chain(rho).any(|x| !x.is_finite()) {
        return false;
    }
    let magnitude = (TAU * mu[0] / omega).exp();
    let (sin, cos) = (TAU * mu[1] / omega).sin_cos();
    let tolerance = (64.0 * f64::EPSILON * magnitude).max(8.0 * f64::from_bits(1));
    magnitude.is_finite() && (rho[0] - magnitude * cos).hypot(rho[1] - magnitude * sin) <= tolerance
}

fn magnetic_class_count(
    active: &[bool],
    pairs: &[fullmag_ir::MeshPeriodicNodePairIR],
) -> Result<u64, RunError> {
    use fullmag_engine::periodic::constraints::PeriodicDofMap;

    // Static connectivity is enough to count classes. The signed Q changes
    // their phases, never which nodes are identified.
    let map = PeriodicDofMap::from_periodic_pairs_static(active.len(), pairs)
        .map_err(|error| floquet_error(error.message))?;
    if pairs
        .iter()
        .any(|pair| active[pair.node_a as usize] != active[pair.node_b as usize])
    {
        return Err(floquet_error(
            "Periodic Floquet class mixes magnetic and inactive nodes",
        ));
    }
    Ok(map
        .representative_nodes
        .into_iter()
        .filter(|&node| active[node])
        .count() as u64)
}

fn decode_floquet_spectrum(
    options: &FloquetOrbitOptions,
    sector: FloquetSector,
    active_nodes: u64,
    cert: &ffi::fullmag_fem_floquet_hill_certificate_v1,
    mu: &[f64],
    rho: &[f64],
) -> Result<FloquetSpectrum, RunError> {
    decode_floquet_spectrum_with_gpu_execution(
        options, sector, active_nodes, cert, mu, rho, None,
    )
}

fn decode_floquet_spectrum_with_gpu_execution(
    options: &FloquetOrbitOptions,
    sector: FloquetSector,
    active_nodes: u64,
    cert: &ffi::fullmag_fem_floquet_hill_certificate_v1,
    mu: &[f64],
    rho: &[f64],
    gpu_execution: Option<&super::nonlinear_gpu_execution::ValidatedGpuExecution>,
) -> Result<FloquetSpectrum, RunError> {
    let gpu_attested = gpu_execution.is_some();
    if let Some(execution) = gpu_execution {
        let executor = sector.gpu_executor(options.kind)?;
        if !execution.attests_executor(executor) {
            return Err(floquet_error(
                "GPU Hill executor does not match the orbit and sector",
            ));
        }
    }
    let phases = options.operator_phases()?;
    let refined = options.hill_harmonics + 1;
    let temporal_replicas = !matches!(sector, FloquetSector::TravelingWave { .. });
    let goldstone = match sector {
        FloquetSector::Volume => options.kind.autonomous(),
        FloquetSector::PeriodicCell { .. } => false,
        FloquetSector::TravelingWave { gamma } => gamma,
    };
    if matches!(options.kind, FloquetOrbitKind::AutoOscillator { .. })
        && sector != FloquetSector::Volume
    {
        return Err(floquet_error(
            "2C LLGS stability requires a finite domain at Q=0",
        ));
    }
    let sector_flag = match sector {
        FloquetSector::Volume
            if matches!(options.kind, FloquetOrbitKind::AutoOscillator { .. }) =>
        {
            ffi::FULLMAG_FEM_FLOQUET_HILL_CERT_DC_TORQUE
        }
        FloquetSector::Volume => 0,
        FloquetSector::PeriodicCell { bloch_demag, .. } => {
            ffi::FULLMAG_FEM_FLOQUET_HILL_CERT_PERIODIC_CELL_BLOCH
                | if bloch_demag {
                    ffi::FULLMAG_FEM_FLOQUET_HILL_CERT_PERIODIC_BLOCH_DEMAG
                } else {
                    0
                }
        }
        FloquetSector::TravelingWave { .. } => ffi::FULLMAG_FEM_FLOQUET_HILL_CERT_WAVEGUIDE_FIXED_Q,
    };
    // Orbit, Hill and truncation checks are mandatory in every sector.
    let flags = 0x07
        | sector_flag
        | if temporal_replicas { 0x08 } else { 0 }
        | if goldstone { 0x30 } else { 0 };
    let dimension = cert.complex_matrix_dimension;
    let bands = u64::from(2 * refined + 1);
    let tangent_dof = dimension / bands;
    // The periodic ABI counts dense source nodes, but the operator has
    // two tangent coordinates per independent magnetic equivalence class.
    let independent_nodes = match sector {
        FloquetSector::PeriodicCell {
            independent_nodes, ..
        } => independent_nodes,
        _ => active_nodes,
    };
    let expected_dimension = independent_nodes
        .checked_mul(2)
        .and_then(|tangent| tangent.checked_mul(bands));
    if cert.abi_version != ffi::FULLMAG_FEM_FLOQUET_HILL_ABI_V1
        || cert.struct_size as usize != size_of::<ffi::fullmag_fem_floquet_hill_certificate_v1>()
        || cert.reserved != 0
        || cert.flags != flags
        || cert.exponent_count != options.num_exponents
        || cert.active_node_count != active_nodes
        || cert.hill_harmonics != options.hill_harmonics
        || cert.refinement_hill_harmonics != refined
        || cert.operator_phase_count != phases
        || expected_dimension != Some(dimension)
        || (if gpu_attested {
            dimension > i32::MAX as u64
        } else {
            dimension > 512
        })
        || dimension % bands != 0
        || tangent_dof % 2 != 0
        || u64::from(cert.exponent_count) > tangent_dof
        || tangent_dof / 2 > active_nodes
        || tangent_dof / 2 != independent_nodes
    {
        return Err(floquet_error(
            "Inconsistent native Floquet dimensions or certificate flags",
        ));
    }
    let columns = if temporal_replicas {
        tangent_dof.checked_mul(2)
    } else {
        Some(dimension)
    };
    let phase_count = u64::from(phases);
    let expected_work = columns
        .and_then(|columns| columns.checked_add(1))
        .and_then(|per_phase| phase_count.checked_mul(per_phase));
    let gpu_expected_work = tangent_dof
        .checked_add(1)
        .and_then(|per_phase| phase_count.checked_mul(per_phase));
    // ABI v1 also permits the original separate K and K+1 assemblies
    // for a traveling wave. Preserve its measured work when decoding it.
    let work = cert.field_sample_count;
    let legacy_work = tangent_dof
        .checked_mul(2)
        .and_then(|columns| dimension.checked_sub(columns))
        .and_then(|extra_columns| phase_count.checked_mul(extra_columns))
        .and_then(|extra_work| expected_work.and_then(|base| base.checked_add(extra_work)));
    let valid_work = if gpu_attested {
        gpu_expected_work == Some(work)
    } else {
        expected_work == Some(work) || (!temporal_replicas && legacy_work == Some(work))
    };
    let cpu_volume_columns_exceed_limit = columns
        .and_then(|columns| phase_count.checked_mul(columns))
        .is_none_or(|samples| samples > 2048);
    let bounded = |value: f64, upper: f64| (0.0..=upper).contains(&value);
    let replica = temporal_replicas.then_some(cert.replica_shift_relative_error);
    let distance = goldstone.then_some(cert.goldstone_multiplier_distance);
    if !valid_work
        || (!gpu_attested && work > 4096)
        || (!gpu_attested
            && sector == FloquetSector::Volume
            && cpu_volume_columns_exceed_limit)
        || !bounded(cert.maximum_unit_norm_error, 1.0e-5)
        || !bounded(
            cert.relative_gilbert_residual,
            options.source_residual_tolerance,
        )
        || !bounded(cert.maximum_hill_relative_residual, HILL_RTOL)
        || !bounded(cert.spectrum_refinement_relative_error, REFINEMENT_RTOL)
        || !bounded(cert.maximum_outer_harmonic_fraction, OUTER_FRACTION)
        || !replica.map_or(cert.replica_shift_relative_error == -1.0, |v| {
            bounded(v, REPLICA_RTOL)
        })
        || !distance.map_or(cert.goldstone_multiplier_distance == -1.0, |v| {
            bounded(v, options.goldstone_multiplier_tol)
        })
    {
        return Err(floquet_error(
            "Invalid native Floquet residual, diagnostic or field count",
        ));
    }
    // A temporal replica mu + i*omega has exactly the same multiplier.
    // Volume and cell modes must use the principal half-open strip.
    let half_band = 0.5 * options.angular_frequency_rad_s;
    if temporal_replicas
        && mu
            .chunks_exact(2)
            .any(|p| !(-half_band..half_band).contains(&p[1]))
    {
        return Err(floquet_error(
            "Native Floquet exponent lies outside the principal strip",
        ));
    }
    let size = 2 * options.num_exponents as usize;
    if mu.len() != size
        || rho.len() != size
        || !mu
            .chunks_exact(2)
            .zip(rho.chunks_exact(2))
            .all(|(m, r)| multiplier_agrees(m, r, options.angular_frequency_rad_s))
    {
        return Err(floquet_error(
            "Native Floquet multipliers disagree with their exponents",
        ));
    }
    let exponents_per_s: Vec<_> = mu.chunks_exact(2).map(|p| [p[0], p[1]]).collect();
    let multipliers = rho.chunks_exact(2).map(|p| [p[0], p[1]]).collect();
    let max_growth_per_s = exponents_per_s
        .iter()
        .map(|p| p[0])
        .fold(f64::NEG_INFINITY, f64::max);
    let error = cert
        .spectrum_refinement_relative_error
        .max(replica.unwrap_or(0.0))
        .max(cert.maximum_hill_relative_residual)
        .max(cert.relative_gilbert_residual);
    let (leading_exponent_sign, growth_sign_resolution_per_s) =
        classify_growth_sign(max_growth_per_s, options.angular_frequency_rad_s, error);
    if let Some(phase_distance) = distance {
        // The certificate takes the minimum over the full spectrum. It
        // may fall outside a truncated set of unstable modes, but must be
        // present if even the slowest rate compatible with |rho - 1|
        // exceeds the last emitted rate by more than the sign resolution.
        let lower = (-phase_distance).ln_1p()
            * (options.angular_frequency_rad_s / std::f64::consts::TAU)
            - growth_sign_resolution_per_s;
        // TW retains raw sidebands. Even 2N leading lines can omit the
        // phase, and only the central strip enters the native diagnostic.
        let required = (temporal_replicas && u64::from(options.num_exponents) == tangent_dof)
            || exponents_per_s.iter().any(|pair| pair[0] < lower);
        let nearest = rho
            .chunks_exact(2)
            .zip(&exponents_per_s)
            .filter(|(_, mu)| temporal_replicas || mu[1].abs() < half_band)
            .map(|(pair, _)| (pair[0] - 1.0).hypot(pair[1]))
            .fold(f64::INFINITY, f64::min);
        let tolerance = 128.0 * f64::EPSILON;
        let matches = nearest <= options.goldstone_multiplier_tol
            && (nearest - phase_distance).abs() <= tolerance;
        if nearest + tolerance < phase_distance || (required && !matches) {
            return Err(floquet_error(
                "Leading native Floquet spectrum contradicts its phase certificate",
            ));
        }
    }
    Ok(FloquetSpectrum {
        exponents_per_s,
        multipliers,
        max_growth_per_s,
        growth_sign_resolution_per_s,
        leading_exponent_sign,
        max_backward_error: cert.maximum_hill_relative_residual,
        orbit_relative_gilbert_residual: cert.relative_gilbert_residual,
        spectrum_refinement_relative_error: cert.spectrum_refinement_relative_error,
        replica_shift_relative_error: replica,
        maximum_outer_harmonic_fraction: cert.maximum_outer_harmonic_fraction,
        goldstone_multiplier_distance: distance,
        hill_harmonics: options.hill_harmonics,
        refinement_hill_harmonics: refined,
        operator_phase_count: phases,
        active_node_count: active_nodes,
        complex_matrix_dimension: dimension,
        field_evaluations: work,
        gpu_receipt: None,
        gpu_poisson_receipt: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ffi::fullmag_fem_floquet_hill_certificate_v1 as Certificate;

    #[test]
    fn validated_gpu_receipt_selects_gpu_work_formula_without_weakening_cpu_limits() {
        let options = FloquetOrbitOptions {
            phase_count: 24,
            angular_frequency_rad_s: std::f64::consts::TAU,
            kind: FloquetOrbitKind::Conservative,
            source_residual_tolerance: 1.0e-8,
            rf_cos_a_per_m: [0.0; 3],
            rf_sin_a_per_m: [0.0; 3],
            hill_harmonics: 9,
            num_exponents: 2,
            goldstone_multiplier_tol: 1.0e-6,
        };
        let certificate = Certificate {
            abi_version: ffi::FULLMAG_FEM_FLOQUET_HILL_ABI_V1,
            struct_size: size_of::<Certificate>() as u32,
            flags: 0x3f,
            exponent_count: 2,
            operator_phase_count: 41,
            hill_harmonics: 9,
            refinement_hill_harmonics: 10,
            active_node_count: 14,
            complex_matrix_dimension: 588,
            field_sample_count: 1189,
            goldstone_multiplier_distance: 0.0,
            ..Default::default()
        };
        let mu = [0.0, 0.0, std::f64::consts::LN_2, std::f64::consts::FRAC_PI_2];
        let rho = [1.0, 0.0, 0.0, 2.0];
        let receipt = ffi::fullmag_fem_nonlinear_gpu_receipt_v1 {
            abi_version: ffi::FULLMAG_FEM_NONLINEAR_GPU_RECEIPT_ABI_V1,
            struct_size: size_of::<ffi::fullmag_fem_nonlinear_gpu_receipt_v1>() as u32,
            precision: ffi::fullmag_fem_precision::FULLMAG_FEM_PRECISION_DOUBLE as u32,
            compute_major: 8,
            compute_minor: 6,
            device_ordinal: 0,
            device_uuid: [1; 16],
            kernel_count: 1,
            linear_solve_count: 2,
            iteration_seconds: 0.001,
            linear_solve_seconds: 0.001,
            total_seconds: 0.001,
            ..Default::default()
        };
        let execution = super::super::nonlinear_gpu_execution::validate_execution(
            &receipt,
            "gpu",
            "double",
            "strict",
            "mfem_cuda_fourier_hill_v1",
            2,
        )
        .unwrap();
        let gpu = decode_floquet_spectrum_with_gpu_execution(
            &options,
            FloquetSector::Volume,
            14,
            &certificate,
            &mu,
            &rho,
            Some(&execution),
        )
        .expect("a receipt-attested GPU K=9, N=14 Hill result is not bound by CPU caps");
        assert_eq!(gpu.complex_matrix_dimension, 588);
        assert_eq!(gpu.field_evaluations, 1189);

        let dc = FloquetOrbitOptions {
            kind: FloquetOrbitKind::AutoOscillator {
                current_density_a_per_m2: -1.0e10,
            },
            ..options
        };
        let mut dc_cert = certificate;
        dc_cert.flags |= ffi::FULLMAG_FEM_FLOQUET_HILL_CERT_DC_TORQUE;
        let decode_dc = |proof: &super::super::nonlinear_gpu_execution::ValidatedGpuExecution| {
            decode_floquet_spectrum_with_gpu_execution(
                &dc, FloquetSector::Volume, 14, &dc_cert, &mu, &rho, Some(proof),
            )
        };
        assert!(decode_dc(&execution).is_err());
        let executor = FloquetSector::Volume.gpu_executor(dc.kind).unwrap();
        assert_eq!(executor, "mfem_cuda_dc_fourier_hill_v1");
        assert!(FloquetSector::TravelingWave { gamma: true }
            .gpu_executor(dc.kind)
            .is_err());
        let dc_execution = super::super::nonlinear_gpu_execution::validate_execution(
            &receipt, "gpu", "double", "strict", executor, 2,
        )
        .unwrap();
        let mut dc_result = decode_dc(&dc_execution).expect("a finite DC GPU orbit and spectrum");
        assert!(dc_result.require_dc_poisson_work().is_err());
        dc_result.gpu_poisson_receipt = Some(ffi::fullmag_fem_nonlinear_gpu_poisson_v1 {
            rhs_count: 1189,
            ..Default::default()
        });
        dc_result.require_dc_poisson_work().unwrap();
        dc_result.gpu_poisson_receipt.as_mut().unwrap().rhs_count -= 1;
        assert!(dc_result.require_dc_poisson_work().is_err());

        let mut false_gpu_counter = certificate;
        false_gpu_counter.field_sample_count = 1188;
        assert!(decode_floquet_spectrum_with_gpu_execution(
            &options,
            FloquetSector::Volume,
            14,
            &false_gpu_counter,
            &mu,
            &rho,
            Some(&execution),
        )
        .is_err());
        false_gpu_counter.field_sample_count = 2337;
        assert!(decode_floquet_spectrum_with_gpu_execution(
            &options,
            FloquetSector::Volume,
            14,
            &false_gpu_counter,
            &mu,
            &rho,
            Some(&execution),
        )
        .is_err());
        assert!(decode_floquet_spectrum(&options, FloquetSector::Volume, 14, &certificate, &mu, &rho).is_err());

        // A driven source has no Goldstone certificate. Check both lane IDs
        // and the independent-node dimension before accepting the GPU work count.
        let driven = FloquetOrbitOptions {
            kind: FloquetOrbitKind::Driven,
            rf_cos_a_per_m: [1.0, 0.0, 0.0],
            ..options
        };
        let mut cell = Certificate {
            flags: 0x0f,
            goldstone_multiplier_distance: -1.0,
            ..certificate
        };
        let finite = decode_floquet_spectrum_with_gpu_execution(
            &driven,
            FloquetSector::Volume,
            14,
            &cell,
            &mu,
            &rho,
            Some(&execution),
        )
        .expect("driven finite spectra use the same GPU field work formula");
        assert!(finite.goldstone_multiplier_distance.is_none());
        let periodic = FloquetSector::PeriodicCell {
            independent_nodes: 14,
            bloch_demag: true,
        };
        cell.active_node_count = 18;
        cell.flags |= ffi::FULLMAG_FEM_FLOQUET_HILL_CERT_PERIODIC_CELL_BLOCH
            | ffi::FULLMAG_FEM_FLOQUET_HILL_CERT_PERIODIC_BLOCH_DEMAG;
        let periodic_execution = super::super::nonlinear_gpu_execution::validate_execution(
            &receipt,
            "gpu",
            "double",
            "strict",
            "mfem_cuda_periodic_fourier_hill_v1",
            2,
        )
        .unwrap();
        let decode_cell = |cert: &Certificate, proof| {
            decode_floquet_spectrum_with_gpu_execution(
                &driven,
                periodic,
                18,
                cert,
                &mu,
                &rho,
                Some(proof),
            )
        };
        assert!(decode_cell(&cell, &execution).is_err());
        assert!(decode_cell(&cell, &periodic_execution).is_ok());
        cell.goldstone_multiplier_distance = 0.0;
        assert!(decode_cell(&cell, &periodic_execution).is_err());
        cell.goldstone_multiplier_distance = -1.0;
        cell.flags |= 0x30;
        assert!(decode_cell(&cell, &periodic_execution).is_err());

        let mut invalid_receipt = receipt;
        invalid_receipt.kernel_count = 0;
        assert!(super::super::nonlinear_gpu_execution::validate_execution(
            &invalid_receipt,
            "gpu",
            "double",
            "strict",
            "mfem_cuda_fourier_hill_v1",
            2,
        )
        .is_err());
    }

    #[test]
    fn growth_sign_resolves_near_tied_cutoff() {
        let omega = 1.0e9;
        let relative_spectral_error = 1.0e-10;
        assert_eq!(
            classify_growth_sign(-5.0, omega, relative_spectral_error).0,
            "near_neutral"
        );
        assert_eq!(
            classify_growth_sign(-11.0, omega, relative_spectral_error).0,
            "negative"
        );
        assert_eq!(
            classify_growth_sign(11.0, omega, relative_spectral_error).0,
            "positive"
        );
    }

    #[test]
    fn native_spectrum_must_bind_the_requested_grid_band_and_multipliers() {
        let options = FloquetOrbitOptions {
            phase_count: 3,
            angular_frequency_rad_s: std::f64::consts::TAU,
            kind: FloquetOrbitKind::Conservative,
            source_residual_tolerance: 1.0e-8,
            rf_cos_a_per_m: [0.0; 3],
            rf_sin_a_per_m: [0.0; 3],
            hill_harmonics: 1,
            num_exponents: 2,
            goldstone_multiplier_tol: 1.0e-6,
        };
        let cert = Certificate {
            abi_version: ffi::FULLMAG_FEM_FLOQUET_HILL_ABI_V1,
            struct_size: size_of::<Certificate>() as u32,
            flags: 0x3f,
            exponent_count: 2,
            operator_phase_count: 9,
            hill_harmonics: 1,
            refinement_hill_harmonics: 2,
            active_node_count: 1,
            complex_matrix_dimension: 10,
            field_sample_count: 45,
            ..Default::default()
        };
        let mu = [
            0.0,
            0.0,
            std::f64::consts::LN_2,
            std::f64::consts::FRAC_PI_2,
        ];
        let rho = [1.0, 0.0, 0.0, 2.0];
        let decode = |certificate: &Certificate, values: &[f64]| {
            decode_floquet_spectrum(&options, FloquetSector::Volume, 1, certificate, &mu, values)
        };
        assert!(decode(&cert, &rho).is_ok());
        let dc = FloquetOrbitOptions {
            kind: FloquetOrbitKind::AutoOscillator {
                current_density_a_per_m2: -1.0e10,
            },
            ..options
        };
        let with_torque = Certificate {
            flags: cert.flags | ffi::FULLMAG_FEM_FLOQUET_HILL_CERT_DC_TORQUE,
            ..cert
        };
        let dc_decode = |input: &FloquetOrbitOptions, c: &Certificate| {
            decode_floquet_spectrum(input, FloquetSector::Volume, 1, c, &mu, &rho)
        };
        assert!(dc_decode(&dc, &with_torque).is_ok());
        // A complete spectrum must include the phase. A leading subset
        // can omit it only if no clearly slower mode has been returned.
        let check_phase = |second: f64, nodes: u64| {
            let certificate = Certificate {
                active_node_count: nodes,
                complex_matrix_dimension: 10 * nodes,
                field_sample_count: 9 * (1 + 4 * nodes),
                ..with_torque
            };
            decode_floquet_spectrum(
                &dc,
                FloquetSector::Volume,
                nodes,
                &certificate,
                &[0.2, 0.0, second, 0.0],
                &[0.2_f64.exp(), 0.0, second.exp(), 0.0],
            )
        };
        assert!(check_phase(-0.15, 2).is_err());
        assert!(check_phase(0.1, 1).is_err());
        assert!(check_phase(0.1, 2).is_ok());
        assert!(check_phase(2.0e-7, 2).is_ok());
        assert!(dc_decode(
            &dc,
            &Certificate {
                goldstone_multiplier_distance: 1.0e-7,
                ..with_torque
            }
        )
        .is_err());
        assert!(dc_decode(&dc, &cert).is_err());
        assert!(dc_decode(&options, &with_torque).is_err());
        assert!(dc_decode(
            &FloquetOrbitOptions {
                rf_cos_a_per_m: [0., 1., 0.],
                ..dc
            },
            &with_torque
        )
        .is_err());
        for j in [0., f64::NAN, f64::INFINITY] {
            let invalid = FloquetOrbitOptions {
                kind: FloquetOrbitKind::AutoOscillator {
                    current_density_a_per_m2: j,
                },
                ..dc
            };
            assert!(dc_decode(&invalid, &with_torque).is_err());
        }
        let mut shifted = mu;
        shifted[1] += std::f64::consts::TAU;
        assert!(
            decode_floquet_spectrum(&options, FloquetSector::Volume, 1, &cert, &shifted, &rho)
                .is_err()
        );
        // The complete HBM spectrum cannot omit its certified phase line.
        let mut missing_phase = mu;
        missing_phase[1] = -std::f64::consts::PI;
        assert!(decode_floquet_spectrum(
            &options,
            FloquetSector::Volume,
            1,
            &cert,
            &missing_phase,
            &[-1.0, 0.0, 0.0, 2.0]
        )
        .is_err());
        let endpoint_rho = [-1.0, 0.0, 1.0, 0.0];
        let mut endpoint = [0.0; 4];
        endpoint[1] = -std::f64::consts::PI;
        assert!(decode_floquet_spectrum(
            &options,
            FloquetSector::Volume,
            1,
            &cert,
            &endpoint,
            &endpoint_rho
        )
        .is_ok());
        endpoint[1] = std::f64::consts::PI;
        assert!(decode_floquet_spectrum(
            &options,
            FloquetSector::Volume,
            1,
            &cert,
            &endpoint,
            &endpoint_rho
        )
        .is_err());
        for corrupt in [
            Certificate {
                reserved: 1,
                ..cert
            },
            Certificate {
                exponent_count: 1,
                ..cert
            },
            Certificate {
                refinement_hill_harmonics: 3,
                ..cert
            },
            Certificate {
                operator_phase_count: 11,
                ..cert
            },
            Certificate {
                complex_matrix_dimension: 20,
                ..cert
            },
            Certificate {
                field_sample_count: 0,
                ..cert
            },
            Certificate {
                maximum_unit_norm_error: f64::NAN,
                ..cert
            },
            Certificate {
                maximum_unit_norm_error: 1.1e-5,
                ..cert
            },
        ] {
            assert!(decode(&corrupt, &rho).is_err(), "{corrupt:?}");
        }
        assert!(decode(&cert, &rho[..2]).is_err());
        assert!(decode(&cert, &[1.0, 0.0, 0.0, -2.0]).is_err());

        let tw = Certificate {
            flags: 0x07 | ffi::FULLMAG_FEM_FLOQUET_HILL_CERT_WAVEGUIDE_FIXED_Q,
            field_sample_count: 99,
            replica_shift_relative_error: -1.0,
            goldstone_multiplier_distance: -1.0,
            ..cert
        };
        let gamma = FloquetSector::TravelingWave { gamma: true };
        let at_gamma = Certificate {
            flags: tw.flags | 0x30,
            goldstone_multiplier_distance: 1.0e-7,
            ..tw
        };
        // At fixed Q the raw band index matters. The exact unit multiplier
        // at i*omega need not realize the phase in the central band.
        assert!(decode_floquet_spectrum(&options, gamma, 1, &at_gamma, &shifted, &rho).is_ok());
        assert!(decode_floquet_spectrum(&options, gamma, 1, &at_gamma, &mu, &rho).is_err());
        // A clearly decaying line cannot precede an omitted neutral phase.
        assert!(decode_floquet_spectrum(
            &options,
            gamma,
            1,
            &Certificate {
                goldstone_multiplier_distance: 0.0,
                ..at_gamma
            },
            &[0.0, std::f64::consts::TAU, -0.5, 0.0],
            &[1.0, 0.0, (-0.5_f64).exp(), 0.0]
        )
        .is_err());
        let sector = FloquetSector::TravelingWave { gamma: false };
        assert!(decode_floquet_spectrum(&options, sector, 1, &tw, &mu, &rho).is_ok());
        assert!(decode_floquet_spectrum(&options, sector, 1, &tw, &shifted, &rho).is_ok());
        let separate = Certificate {
            field_sample_count: 153,
            ..tw
        };
        let legacy = decode_floquet_spectrum(&options, sector, 1, &separate, &mu, &rho).unwrap();
        assert_eq!(legacy.field_evaluations, 153);
        for bad in [
            Certificate {
                field_sample_count: 152,
                ..tw
            },
            Certificate {
                replica_shift_relative_error: 0.0,
                ..tw
            },
            Certificate {
                goldstone_multiplier_distance: 0.0,
                ..tw
            },
        ] {
            assert!(decode_floquet_spectrum(&options, sector, 1, &bad, &mu, &rho).is_err());
        }
        let driven = FloquetOrbitOptions {
            kind: FloquetOrbitKind::Driven,
            rf_cos_a_per_m: [1.0, 0.0, 0.0],
            ..options
        };
        let cell = Certificate {
            flags: 0x0f | ffi::FULLMAG_FEM_FLOQUET_HILL_CERT_PERIODIC_CELL_BLOCH,
            active_node_count: 2,
            goldstone_multiplier_distance: -1.0,
            ..cert
        };
        let one_class = FloquetSector::PeriodicCell {
            independent_nodes: 1,
            bloch_demag: false,
        };
        let two_classes = FloquetSector::PeriodicCell {
            independent_nodes: 2,
            bloch_demag: false,
        };
        assert!(decode_floquet_spectrum(&driven, one_class, 2, &cell, &mu, &rho).is_ok());
        let with_demag = FloquetSector::PeriodicCell {
            independent_nodes: 1,
            bloch_demag: true,
        };
        let poisson = Certificate {
            flags: cell.flags | ffi::FULLMAG_FEM_FLOQUET_HILL_CERT_PERIODIC_BLOCH_DEMAG,
            ..cell
        };
        assert!(decode_floquet_spectrum(&driven, with_demag, 2, &poisson, &mu, &rho).is_ok());
        assert!(decode_floquet_spectrum(&driven, one_class, 2, &poisson, &mu, &rho).is_err());
        assert!(decode_floquet_spectrum(&driven, with_demag, 2, &cell, &mu, &rho).is_err());
        assert!(decode_floquet_spectrum(&driven, one_class, 2, &cell, &shifted, &rho).is_err());
        assert!(decode_floquet_spectrum(&driven, two_classes, 2, &cell, &mu, &rho).is_err());
    }

    #[test]
    fn periodic_floquet_counts_singletons_and_corner_classes_once() {
        let pair = |node_a, node_b| fullmag_ir::MeshPeriodicNodePairIR {
            node_a,
            node_b,
            pair_id: "seam".into(),
        };
        let pairs = [pair(0, 1), pair(0, 2), pair(1, 3), pair(2, 3), pair(5, 6)];
        let mask = [true, true, true, true, true, false, false];
        assert_eq!(magnetic_class_count(&mask, &pairs).unwrap(), 2);
        assert!(magnetic_class_count(&mask, &[pair(1, 5)]).is_err());
        assert!(magnetic_class_count(&mask, &[pair(1, 7)]).is_err());
    }
}

impl NativeFemBackend {
    pub(crate) fn periodic_floquet_node_count(
        &self,
        mesh: &fullmag_ir::MeshIR,
    ) -> Result<u64, RunError> {
        if self.magnetic_node_mask.len() != mesh.nodes.len() {
            return Err(floquet_error(
                "Bloch orbit mesh differs from the native magnetic mask",
            ));
        }
        magnetic_class_count(&self.magnetic_node_mask, &mesh.periodic_node_pairs)
    }

    pub(crate) fn solve_periodic_bloch_floquet_hill(
        &mut self,
        orbit: &[[f64; 3]],
        options: &FloquetOrbitOptions,
        modulation_q_xyz_rad_per_m: [f64; 3],
        independent_nodes: u64,
        expected_bloch_demag: bool,
        interrupt: Option<&AtomicBool>,
    ) -> Result<FloquetSpectrum, RunError> {
        if options.kind.autonomous()
            || options.rf_cos_a_per_m == [0.0; 3] && options.rf_sin_a_per_m == [0.0; 3]
            || modulation_q_xyz_rad_per_m.iter().any(|q| !q.is_finite())
        {
            return Err(floquet_error(
                "periodic Bloch Floquet requires a finite signed Q, driven orbit and nonzero RF pump",
            ));
        }
        self.solve_volume_floquet_hill(
            orbit,
            options,
            Some((
                modulation_q_xyz_rad_per_m,
                independent_nodes,
                expected_bloch_demag,
            )),
            interrupt,
        )
    }

    pub(crate) fn solve_floquet_hill(
        &mut self,
        orbit: &[[f64; 3]],
        options: &FloquetOrbitOptions,
        interrupt: Option<&AtomicBool>,
    ) -> Result<FloquetSpectrum, RunError> {
        self.solve_volume_floquet_hill(orbit, options, None, interrupt)
    }

    fn solve_volume_floquet_hill(
        &mut self,
        orbit: &[[f64; 3]],
        options: &FloquetOrbitOptions,
        periodic_cell: Option<([f64; 3], u64, bool)>,
        interrupt: Option<&AtomicBool>,
    ) -> Result<FloquetSpectrum, RunError> {
        options.operator_phases()?;
        let node_count = self.magnetic_node_mask.len();
        let active_node_count = self
            .magnetic_node_mask
            .iter()
            .filter(|&&active| active)
            .count();
        if active_node_count == 0
            || options.phase_count.checked_mul(node_count) != Some(orbit.len())
        {
            return Err(floquet_error(
                "Floquet input must match the dense orbit mesh and native context",
            ));
        }
        if self.is_gpu_device
            && !matches!(
                options.kind,
                FloquetOrbitKind::Conservative
                    | FloquetOrbitKind::Driven
                    | FloquetOrbitKind::AutoOscillator { .. }
            )
        {
            return Err(floquet_error(
                "the strict FEM GPU Hill lane supports conservative 2A, driven 2B, and finite Q=0 autonomous 2C HBM",
            ));
        }
        let size = 2 * options.num_exponents as usize;
        let mut mu = vec![f64::NAN; size];
        let mut rho = vec![f64::NAN; size];
        let mut cert = ffi::fullmag_fem_floquet_hill_certificate_v1::default();
        let mut gpu_receipt = ffi::fullmag_fem_nonlinear_gpu_receipt_v1::default();
        let mut gpu_poisson_receipt = ffi::fullmag_fem_nonlinear_gpu_poisson_v1::default();
        let (interrupt_poll, interrupt_user_data) =
            interrupt.map_or((None, std::ptr::null_mut()), |flag| {
                (
                    Some(
                        Self::poll_atomic_interrupt_flag
                            as unsafe extern "C" fn(*mut c_void) -> i32,
                    ),
                    flag as *const AtomicBool as *mut c_void,
                )
            });
        let request = ffi::fullmag_fem_floquet_hill_request_v1 {
            abi_version: ffi::FULLMAG_FEM_FLOQUET_HILL_ABI_V1,
            struct_size: size_of::<ffi::fullmag_fem_floquet_hill_request_v1>() as u32,
            orbit_kind: options.kind.abi(),
            hill_harmonics: options.hill_harmonics,
            num_exponents: options.num_exponents,
            reserved: 0,
            phase_count: options.phase_count as u64,
            node_count: node_count as u64,
            active_node_count: active_node_count as u64,
            orbit_m_xyz: orbit.as_ptr().cast(),
            orbit_len: orbit.len() as u64 * 3,
            angular_frequency_rad_s: options.angular_frequency_rad_s,
            drive_cos_a_per_m_xyz: options.rf_cos_a_per_m,
            drive_sin_a_per_m_xyz: options.rf_sin_a_per_m,
            orbit_residual_rtol: options.source_residual_tolerance,
            hill_residual_rtol: HILL_RTOL,
            replica_convergence_rtol: REFINEMENT_RTOL,
            replica_shift_rtol: REPLICA_RTOL,
            max_outer_harmonic_fraction: OUTER_FRACTION,
            goldstone_multiplier_tol: options.goldstone_multiplier_tol,
            interrupt_poll,
            interrupt_user_data,
        };
        // The backend exclusively owns its field workspace during the call.
        let (status, sector) = if let Some((q, independent_nodes, bloch_demag)) = periodic_cell {
            let status = unsafe {
                if self.is_gpu_device {
                    ffi::fullmag_fem_backend_solve_periodic_floquet_hill_gpu_v2(
                        self.handle,
                        &request,
                        q.as_ptr(),
                        mu.as_mut_ptr(),
                        mu.len() as u64,
                        rho.as_mut_ptr(),
                        rho.len() as u64,
                        &mut cert,
                        &mut gpu_receipt,
                        &mut gpu_poisson_receipt,
                    )
                } else {
                    ffi::fullmag_fem_backend_solve_periodic_floquet_hill_v1(
                        self.handle,
                        &request,
                        q.as_ptr(),
                        mu.as_mut_ptr(),
                        mu.len() as u64,
                        rho.as_mut_ptr(),
                        rho.len() as u64,
                        &mut cert,
                    )
                }
            };
            (
                status,
                FloquetSector::PeriodicCell {
                    independent_nodes,
                    bloch_demag,
                },
            )
        } else if let FloquetOrbitKind::AutoOscillator {
            current_density_a_per_m2,
        } = options.kind
        {
            let status = unsafe {
                if self.is_gpu_device {
                    ffi::fullmag_fem_backend_solve_dc_floquet_hill_gpu_v2(
                        self.handle,
                        &request,
                        current_density_a_per_m2,
                        mu.as_mut_ptr(),
                        mu.len() as u64,
                        rho.as_mut_ptr(),
                        rho.len() as u64,
                        &mut cert,
                        &mut gpu_receipt,
                        &mut gpu_poisson_receipt,
                    )
                } else {
                    ffi::fullmag_fem_backend_solve_dc_floquet_hill_v1(
                        self.handle,
                        &request,
                        current_density_a_per_m2,
                        mu.as_mut_ptr(),
                        mu.len() as u64,
                        rho.as_mut_ptr(),
                        rho.len() as u64,
                        &mut cert,
                    )
                }
            };
            (status, FloquetSector::Volume)
        } else if self.is_gpu_device {
            let status = unsafe {
                ffi::fullmag_fem_backend_solve_floquet_hill_gpu_v2(
                    self.handle,
                    &request,
                    mu.as_mut_ptr(),
                    mu.len() as u64,
                    rho.as_mut_ptr(),
                    rho.len() as u64,
                    &mut cert,
                    &mut gpu_receipt,
                    &mut gpu_poisson_receipt,
                )
            };
            (status, FloquetSector::Volume)
        } else {
            let status = unsafe {
                ffi::fullmag_fem_backend_solve_floquet_hill_v1(
                    self.handle,
                    &request,
                    mu.as_mut_ptr(),
                    mu.len() as u64,
                    rho.as_mut_ptr(),
                    rho.len() as u64,
                    &mut cert,
                )
            };
            (status, FloquetSector::Volume)
        };
        if status != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("Native FEM Fourier–Hill stability solve failed"));
        }
        let gpu_execution = if self.is_gpu_device {
            Some(super::nonlinear_gpu_execution::validate_execution(
                &gpu_receipt,
                "gpu",
                "double",
                "strict",
                sector.gpu_executor(options.kind)?,
                2,
            )?)
        } else {
            None
        };
        let mut spectrum = decode_floquet_spectrum_with_gpu_execution(
            options,
            sector,
            request.active_node_count,
            &cert,
            &mu,
            &rho,
            gpu_execution.as_ref(),
        )?;
        if gpu_execution.is_some() {
            spectrum.gpu_receipt = Some(gpu_receipt);
            spectrum.gpu_poisson_receipt = Some(gpu_poisson_receipt);
        }
        Ok(spectrum)
    }

    pub(crate) fn solve_waveguide_floquet_hill(
        plan: &fullmag_ir::FemWaveguideOrbitPlanIR,
        orbit_parameters: &fullmag_ir::NonlinearOrbitParametersIR,
        orbit: &[[f64; 3]],
        options: &FloquetOrbitOptions,
        modulation_q_global_rad_per_m: [f64; 3],
        interrupt: Option<&AtomicBool>,
    ) -> Result<FloquetSpectrum, RunError> {
        if !matches!(options.kind, FloquetOrbitKind::Conservative)
            || options.rf_cos_a_per_m != [0.0; 3]
            || options.rf_sin_a_per_m != [0.0; 3]
            || orbit_parameters.method != fullmag_ir::NonlinearOrbitMethodIR::TwBlochS2
            || orbit_parameters.regime != fullmag_ir::NonlinearOrbitRegimeIR::ConservativeNnm
            || options.phase_count != orbit_parameters.output_phase_count as usize
        {
            return Err(floquet_error(
                "waveguide Floquet requires a conservative autonomous tw_bloch_s2 source",
            ));
        }
        let node_count = plan.nodes_uv_m.len();
        let triangle_count = plan.triangles.len();
        let phase_count = options.phase_count;
        let expected_values = phase_count
            .checked_mul(node_count)
            .ok_or_else(|| floquet_error("waveguide Floquet dimensions overflow"))?;
        if node_count == 0
            || triangle_count == 0
            || plan.reference_m_xyz.len() != node_count
            || plan.magnetic_element_mask.len() != triangle_count
            || plan.ms_a_per_m_by_element.len() != triangle_count
            || plan.exchange_j_per_m_by_element.len() != triangle_count
            || plan.uniaxial_k1_j_per_m3_by_element.len() != triangle_count
            || plan.uniaxial_axis_xyz_by_element.len() != triangle_count
            || orbit.len() != expected_values
            || orbit.iter().flatten().any(|value| !value.is_finite())
        {
            return Err(floquet_error(
                "waveguide Floquet orbit and exact carrier plan dimensions disagree",
            ));
        }
        if plan.wave_number_rad_per_m == 0.0 {
            return Err(floquet_error(
                "waveguide Floquet requires a nonzero carrier wave number k0",
            ));
        }
        let frame = fullmag_ir::validate_waveguide_frame(plan.frame)
            .map_err(|error| floquet_error(format!("invalid TW Floquet frame: {error}")))?;
        let signed_q = frame
            .project_global_k(modulation_q_global_rad_per_m)
            .map_err(|error| floquet_error(format!("invalid TW Floquet modulation Q: {error}")))?
            .signed_k_rad_per_m();
        options.operator_phases()?;
        let mut active_nodes = vec![false; node_count];
        for (element, triangle) in plan.triangles.iter().enumerate() {
            if triangle.iter().any(|&node| node as usize >= node_count)
                || plan.magnetic_element_mask[element] > 1
            {
                return Err(floquet_error(
                    "waveguide Floquet carrier has invalid triangle connectivity or magnetic mask",
                ));
            }
            if plan.magnetic_element_mask[element] == 0 {
                continue;
            }
            for &node in triangle {
                let active = &mut active_nodes[node as usize];
                *active = true;
            }
        }
        let active_node_count = active_nodes.iter().filter(|&&active| active).count();
        if active_node_count == 0 {
            return Err(floquet_error(
                "waveguide Floquet carrier has no active magnetic nodes",
            ));
        }
        let hill_size = (options.num_exponents as usize)
            .checked_mul(2)
            .ok_or_else(|| floquet_error("waveguide Floquet output size overflow"))?;
        let orbit_len = u64::try_from(orbit.len())
            .ok()
            .and_then(|length| length.checked_mul(3))
            .ok_or_else(|| floquet_error("waveguide Floquet orbit buffer size overflow"))?;
        let mut mu = vec![f64::NAN; hill_size];
        let mut rho = vec![f64::NAN; hill_size];
        let (interrupt_poll, interrupt_user_data) =
            interrupt.map_or((None, std::ptr::null_mut()), |flag| {
                (
                    Some(
                        NativeFemBackend::poll_atomic_interrupt_flag
                            as unsafe extern "C" fn(*mut c_void) -> i32,
                    ),
                    flag as *const AtomicBool as *mut c_void,
                )
            });
        // The source seed, reference magnetization and action target are
        // intentionally absent: the accepted dense orbit is the analysis state.
        let carrier = ffi::fullmag_fem_waveguide_orbit_request_v1 {
            abi_version: ffi::FULLMAG_FEM_WAVEGUIDE_ORBIT_ABI_V1,
            struct_size: size_of::<ffi::fullmag_fem_waveguide_orbit_request_v1>() as u32,
            harmonics: orbit_parameters.harmonics,
            phase_samples: orbit_parameters.phase_samples.unwrap_or_default(),
            validation_samples: orbit_parameters.validation_samples.unwrap_or_default(),
            seed_phase_count: orbit_parameters.output_phase_count,
            node_count: node_count as u64,
            triangle_count: triangle_count as u64,
            outer_dirichlet_edge_count: plan.outer_dirichlet_edges.len() as u64,
            nodes_uv_m: plan.nodes_uv_m.as_ptr().cast(),
            triangle_nodes: plan.triangles.as_ptr().cast(),
            magnetic_element_mask: plan.magnetic_element_mask.as_ptr(),
            outer_dirichlet_edges: super::optional_slice_ptr(&plan.outer_dirichlet_edges).cast(),
            saturation_magnetization_a_per_m_by_element: plan.ms_a_per_m_by_element.as_ptr(),
            exchange_a_j_per_m_by_element: plan.exchange_j_per_m_by_element.as_ptr(),
            uniaxial_k1_j_per_m3_by_element: plan.uniaxial_k1_j_per_m3_by_element.as_ptr(),
            uniaxial_axis_xyz_by_element: plan.uniaxial_axis_xyz_by_element.as_ptr().cast(),
            frame_e_u_xyz: plan.frame.e_u,
            frame_e_v_xyz: plan.frame.e_v,
            frame_axis_xyz: plan.frame.axis_unit,
            bias_field_a_per_m_xyz: plan.bias_field_a_per_m,
            wave_number_rad_per_m: plan.wave_number_rad_per_m,
            gamma0_m_per_a_s: plan.gamma0_m_per_a_s,
            demag_enabled: i32::from(plan.demag_enabled),
            reference_m_xyz: std::ptr::null(),
            reference_len: 0,
            seed_m_xyz: std::ptr::null(),
            seed_len: 0,
            frequency_seed_rad_s: 0.0,
            action_target_j_s_per_m: 0.0,
            llg_residual_rtol: options.source_residual_tolerance,
            interrupt_poll,
            interrupt_user_data,
        };
        let request = ffi::fullmag_fem_floquet_hill_request_v1 {
            abi_version: ffi::FULLMAG_FEM_FLOQUET_HILL_ABI_V1,
            struct_size: size_of::<ffi::fullmag_fem_floquet_hill_request_v1>() as u32,
            orbit_kind: ffi::FULLMAG_FEM_FLOQUET_HILL_ORBIT_CONSERVATIVE_2A,
            hill_harmonics: options.hill_harmonics,
            num_exponents: options.num_exponents,
            reserved: 0,
            phase_count: phase_count as u64,
            node_count: node_count as u64,
            active_node_count: active_node_count as u64,
            orbit_m_xyz: orbit.as_ptr().cast(),
            orbit_len,
            angular_frequency_rad_s: options.angular_frequency_rad_s,
            drive_cos_a_per_m_xyz: [0.0; 3],
            drive_sin_a_per_m_xyz: [0.0; 3],
            orbit_residual_rtol: options.source_residual_tolerance,
            hill_residual_rtol: HILL_RTOL,
            replica_convergence_rtol: REFINEMENT_RTOL,
            replica_shift_rtol: REPLICA_RTOL,
            max_outer_harmonic_fraction: OUTER_FRACTION,
            goldstone_multiplier_tol: options.goldstone_multiplier_tol,
            interrupt_poll,
            interrupt_user_data,
        };
        let mut cert = ffi::fullmag_fem_floquet_hill_certificate_v1::default();
        let mut error_message = [0; 1024];
        let status = unsafe {
            ffi::fullmag_fem_solve_waveguide_floquet_hill_v1(
                &carrier,
                &request,
                signed_q,
                mu.as_mut_ptr(),
                mu.len() as u64,
                rho.as_mut_ptr(),
                rho.len() as u64,
                &mut cert,
                error_message.as_mut_ptr(),
                error_message.len() as u64,
            )
        };
        if status == ffi::FULLMAG_FEM_ERR_INTERRUPTED {
            return Err(floquet_error("waveguide Floquet solve was interrupted"));
        }
        if status != ffi::FULLMAG_FEM_OK {
            let reason = unsafe { CStr::from_ptr(error_message.as_ptr()) }.to_string_lossy();
            return Err(floquet_error(format!(
                "Native FEM waveguide Floquet solve failed ({status}): {reason}"
            )));
        }
        decode_floquet_spectrum(
            options,
            FloquetSector::TravelingWave {
                gamma: signed_q == 0.0,
            },
            request.active_node_count,
            &cert,
            &mu,
            &rho,
        )
    }
}
