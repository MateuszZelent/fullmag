//! Coupled FDM (kx, ky, omega) 1D-in-z Multilayer Virieux Floquet-Bloch Eigensolver
//! and 3D Virieux Harmonic Balance Driven Frequency-Response Solver (Task 14).
//!
//! Connects `FdmEigenPlanIR` and `FdmFrequencyResponsePlanIR` to the native congruently-scaled
//! FDM spectral C ABI (`fullmag_fdm_solve_floquet_1d_ext_v1`, `fullmag_fdm_solve_harmonic_balance_3d_v1`)
//! on BOTH:
//!   - FDM CPU (`oneMKL LAPACK zgeev` + `oneMKL PARDISO mtype=13`, GNU `libgomp.so.1` ONLY)
//!   - FDM GPU (`cusolverDnXgeev` `CUDA_C_64F` + `cuDSS` `CUDSS_C_64F` with `NPIVOTS == 0`)
//!
//! Enforces strict fail-closed contracts:
//!   - Double precision ONLY (`ExecutionPrecision::Single` rejected fail-closed).
//!   - Certified `EquilibriumMechanicalStateIR` (`u0_tensor_id` real file, exact mechanical cell
//!     count, finite displacements, `elastic_residual_norm <= 1e-10`) loaded and used in K_qq^{mel,0}.
//!   - Independent magnetic (`damping_policy`) vs mechanical (`mechanical_damping_policy`) damping
//!     policies (zeroing both scalar `alpha` and `alpha_field` when ignored).
//!   - Zero silent CPU fallback when `use_gpu == true`.

use std::path::Path;

use fullmag_ir::{
    AcousticDriveIR, EigenDampingPolicyIR, EigenTargetIR, ElectricBoundaryConditionIR,
    EquilibriumMechanicalStateIR, ExchangeBoundaryCondition, ExecutionPrecision,
    FdmDemagPeriodicityIR, FdmEigenPlanIR, FdmElastodynamicsPlanIR, FdmFrequencyResponsePlanIR,
    FdmMechanicalLayoutIR, FdmPlanIR, KSamplingIR, MagnetostrictionLawIR,
    MechanicalBoundaryConditionIR, MechanicalDampingIR, PhaseConventionIR, SpinWaveBoundaryKindIR,
};

use crate::solver_runtime::engine::{fdm_engine_id, FdmEngine};
use crate::types::{
    AuxiliaryArtifact, ExecutedRun, ExecutionProvenance, RunError, RunResult, RunStatus, StepStats,
};

/// Maximum permitted static elastic equilibrium residual norm for FDM coupled spectral handoff.
pub const MAX_FDM_EQUILIBRIUM_ELASTIC_RESIDUAL_NORM: f64 = 1.0e-10;

/// Strictly validate `EquilibriumMechanicalStateIR` metadata before any coupled FDM spectral run.
pub fn validate_fdm_equilibrium_mechanics_metadata(
    eq: Option<&EquilibriumMechanicalStateIR>,
    context: &str,
) -> Result<String, RunError> {
    let Some(eq) = eq else {
        return Err(RunError {
            message: format!(
                "InvalidEquilibriumMechanicalState: coupled FDM magnetoelastic {context} requires \
                 certified equilibrium_mechanics (EquilibriumMechanicalStateIR with valid u0_tensor_id); \
                 refusing silent zero-strain fallback"
            ),
        });
    };
    let raw_id = eq.u0_tensor_id.trim();
    let lower = raw_id.to_ascii_lowercase();
    if raw_id.is_empty()
        || matches!(
            lower.as_str(),
            "absent" | "none" | "null" | "zero" | "uninitialized" | "missing"
        )
        || lower.starts_with("stage_handoff:")
    {
        return Err(RunError {
            message: format!(
                "InvalidEquilibriumMechanicalState: coupled FDM magnetoelastic {context} rejected \
                 uncertified u0_tensor_id='{raw_id}'; a real converged equilibrium displacement file \
                 from a coupled quasistatic relax stage is required"
            ),
        });
    }
    if !eq.elastic_residual_norm.is_finite()
        || eq.elastic_residual_norm < 0.0
        || eq.elastic_residual_norm > MAX_FDM_EQUILIBRIUM_ELASTIC_RESIDUAL_NORM
    {
        return Err(RunError {
            message: format!(
                "InvalidEquilibriumMechanicalState: coupled FDM magnetoelastic {context} rejected \
                 equilibrium elastic_residual_norm={:.3e} (must be finite and <= {:.1e})",
                eq.elastic_residual_norm, MAX_FDM_EQUILIBRIUM_ELASTIC_RESIDUAL_NORM
            ),
        });
    }
    crate::mechanical_equilibrium::validate_safe_artifact_file_path(raw_id, || {
        format!(
            "InvalidEquilibriumMechanicalState: coupled FDM magnetoelastic {context} could not \
             find equilibrium u0_tensor_id file at '{raw_id}'"
        )
    })?;
    Ok(raw_id.to_string())
}

fn parse_u0_json_values(val: &serde_json::Value) -> Result<Vec<f64>, RunError> {
    let arr = if let Some(a) = val.as_array() {
        a
    } else if let Some(obj) = val.as_object() {
        if let Some(a) = obj.get("values").and_then(serde_json::Value::as_array) {
            a
        } else if let Some(a) = obj.get("u0_m").and_then(serde_json::Value::as_array) {
            a
        } else if let Some(a) = obj.get("u0").and_then(serde_json::Value::as_array) {
            a
        } else {
            return Err(RunError {
                message: "InvalidEquilibriumMechanicalState: equilibrium u0 JSON object must contain \
                          'values', 'u0_m', or 'u0' array"
                    .to_string(),
            });
        }
    } else {
        return Err(RunError {
            message: "InvalidEquilibriumMechanicalState: equilibrium u0 JSON must be an array or object"
                .to_string(),
        });
    };

    let mut flat = Vec::new();
    for item in arr {
        if let Some(x) = item.as_f64() {
            flat.push(x);
        } else if let Some(inner) = item.as_array() {
            for elem in inner {
                let Some(x) = elem.as_f64() else {
                    return Err(RunError {
                        message: "InvalidEquilibriumMechanicalState: non-numeric entry in nested u0 array"
                            .to_string(),
                    });
                };
                flat.push(x);
            }
        } else {
            return Err(RunError {
                message: "InvalidEquilibriumMechanicalState: unsupported element type in u0 array"
                    .to_string(),
            });
        }
    }
    Ok(flat)
}

/// Load and strictly validate equilibrium cell displacement `u0` (`3 * expected_mech_cells` finite f64).
fn load_and_validate_fdm_equilibrium_u0(
    eq: &EquilibriumMechanicalStateIR,
    expected_mech_cells: usize,
    context: &str,
) -> Result<(Vec<f64>, serde_json::Value), RunError> {
    let path_str = validate_fdm_equilibrium_mechanics_metadata(Some(eq), context)?;
    let max_u0_json_bytes = (expected_mech_cells as u64)
        .saturating_mul(128)
        .saturating_add(256 * 1024)
        .max(1024 * 1024);
    let raw_bytes = crate::mechanical_equilibrium::read_validated_artifact_file_bytes(
        &path_str,
        max_u0_json_bytes,
        || {
            format!(
                "InvalidEquilibriumMechanicalState: coupled FDM magnetoelastic {context} could not \
                 find equilibrium u0_tensor_id file at '{path_str}'"
            )
        },
        "equilibrium u0_tensor_id",
    )?;
    let provenance = crate::mechanical_equilibrium::verify_bytes(eq, &raw_bytes)?;
    let json_val: serde_json::Value = serde_json::from_slice(&raw_bytes).map_err(|err| RunError {
        message: format!(
            "InvalidEquilibriumMechanicalState: failed to parse equilibrium u0_tensor_id '{path_str}' as JSON: {err}"
        ),
    })?;
    crate::mechanical_equilibrium::validate_carrier(&json_val, "cell")?;
    let u0 = parse_u0_json_values(&json_val)?;
    let expected_len = expected_mech_cells * 3;
    if u0.len() != expected_len {
        return Err(RunError {
            message: format!(
                "InvalidEquilibriumMechanicalState: equilibrium u0_tensor_id '{path_str}' length mismatch: \
                 got {} values ({} cells), expected {} values ({} mechanical grid cells)",
                u0.len(),
                u0.len() / 3,
                expected_len,
                expected_mech_cells
            ),
        });
    }
    if let Some((idx, v)) = u0.iter().enumerate().find(|(_, v)| !v.is_finite()) {
        return Err(RunError {
            message: format!(
                "InvalidEquilibriumMechanicalState: non-finite displacement value {v} at index {idx} in '{path_str}'"
            ),
        });
    }
    Ok((u0, provenance))
}

pub(crate) fn validate_fdm_eigen_execution_support(
    plan: &FdmEigenPlanIR,
) -> Result<(), RunError> {
    if matches!(plan.operator.kind, fullmag_ir::EigenOperatorIR::Bdmm(_)) {
        return super::bdmm_run::validate(plan);
    }
    let Some(elasto) = plan.elastodynamics.as_ref() else {
        return validate_fdm_bloch_slab_eigen(plan);
    };
    if plan.fdm_base.precision != ExecutionPrecision::Double {
        return Err(RunError {
            message: "UnsupportedPrecision(\"fdm_coupled_spectral_requires_double\"): coupled FDM \
                      eigenmodes requires double precision (single precision is rejected fail-closed)"
                .to_string(),
        });
    }
    validate_common_fdm_spectral_features("eigenmodes", &plan.fdm_base, elasto)?;
    if !plan.is_elastic_only() || plan.equilibrium_mechanics.is_some() {
        validate_fdm_equilibrium_mechanics_metadata(plan.equilibrium_mechanics.as_ref(), "eigenmodes")?;
    }
    if !elasto.absorbing_layers.is_empty() {
        return Err(RunError {
            message: "UnsupportedCapability(\"fdm_eigen_absorbing_layers_unsupported\"): \
                      coupled FDM 1D-in-z Floquet eigenmodes does not support Sponge ABL absorbing_layers; \
                      use free, clamped, roller, or Lysmer-Kuhlemeyer z-boundary conditions"
                .to_string(),
        });
    }
    if !elasto.loads.is_empty() {
        return Err(RunError {
            message: "UnsupportedCapability(\"fdm_eigen_static_loads_unsupported\"): \
                      coupled FDM 1D-in-z Floquet eigenmodes is a homogeneous linear eigenproblem \
                      (apply static loads during equilibrium relaxation so their effect enters via u0)"
                .to_string(),
        });
    }
    if !elasto.acoustic_drives.is_empty() {
        return Err(RunError {
            message: "UnsupportedCapability(\"fdm_eigen_acoustic_drives_unsupported\"): \
                      coupled FDM 1D-in-z Floquet eigenmodes is a homogeneous linear eigenproblem \
                      (use frequency_response for harmonically driven acoustic excitation)"
                .to_string(),
        });
    }
    if elasto
        .interface_cell_thetas
        .iter()
        .any(|entry| (entry.theta - 1.0).abs() > 1.0e-12)
    {
        return Err(RunError {
            message: "UnsupportedCapability(\"fdm_eigen_interface_theta_unsupported\"): \
                      coupled FDM 1D-in-z Floquet eigenmodes does not support localized interface \
                      stabilizer weights theta != 1.0"
                .to_string(),
        });
    }
    Ok(())
}

pub(crate) fn validate_fdm_frequency_response_execution_support(
    plan: &FdmFrequencyResponsePlanIR,
) -> Result<(), RunError> {
    if plan.fdm_base.precision != ExecutionPrecision::Double {
        return Err(RunError {
            message: "UnsupportedPrecision(\"fdm_coupled_spectral_requires_double\"): coupled FDM \
                      frequency_response requires double precision (single precision is rejected fail-closed)"
                .to_string(),
        });
    }
    let Some(elasto) = plan.elastodynamics.as_ref() else {
        return Err(RunError {
            message: "Coupled FDM frequency_response requires resolved elastodynamics plan"
                .to_string(),
        });
    };
    validate_common_fdm_spectral_features("frequency_response", &plan.fdm_base, elasto)?;
    if !plan.is_elastic_only() || plan.equilibrium_mechanics.is_some() {
        validate_fdm_equilibrium_mechanics_metadata(
            plan.equilibrium_mechanics.as_ref(),
            "frequency_response",
        )?;
    }
    if elasto
        .boundary_conditions
        .iter()
        .any(|bc_plan| matches!(bc_plan.bc, MechanicalBoundaryConditionIR::AdeCfsPml { .. }))
    {
        return Err(RunError {
            message: "UnsupportedCapability(\"fdm_harmonic_balance_pml_unsupported\"): \
                      coupled FDM 3D frequency_response does not support ADE-CFS-PML boundaries \
                      (use Lysmer-Kuhlemeyer dashpots, Sponge ABL, Free, or Clamped BCs)"
                .to_string(),
        });
    }
    if plan.frequencies_hz.values_hz.is_empty() {
        return Err(RunError {
            message: "Coupled FDM frequency_response requires at least one frequency point"
                .to_string(),
        });
    }
    Ok(())
}

fn validate_common_fdm_spectral_features(
    context: &str,
    fdm: &FdmPlanIR,
    elasto: &FdmElastodynamicsPlanIR,
) -> Result<(), RunError> {
    if elasto.layout == FdmMechanicalLayoutIR::Lebedev4Grid
        || elasto.layout == FdmMechanicalLayoutIR::PlaneStress2D
    {
        return Err(RunError {
            message: format!(
                "UnsupportedCapability(\"fdm_spectral_layout_unsupported\"): coupled FDM {context} \
                 requires 3D Virieux staggered layout (got {:?})",
                elasto.layout
            ),
        });
    }
    if fdm.interfacial_dmi.is_some()
        || fdm.bulk_dmi.is_some()
        || fdm.rotated_interfacial_dmi.is_some()
        || fdm
            .dind_field
            .as_ref()
            .is_some_and(|v| v.iter().any(|x| x.abs() > 0.0))
        || fdm
            .dbulk_field
            .as_ref()
            .is_some_and(|v| v.iter().any(|x| x.abs() > 0.0))
    {
        return Err(RunError {
            message: format!(
                "UnsupportedCapability(\"fdm_spectral_dmi_unsupported\"): coupled FDM {context} \
                 does not yet support scalar or spatially varying interfacial/bulk/rotated DMI"
            ),
        });
    }
    if fdm.temperature.unwrap_or(0.0) > 0.0
        || elasto.thermal_temperature_k > 0.0
        || elasto
            .materials_voigt_lab
            .iter()
            .any(|m| m.thermal_bath_enabled)
    {
        return Err(RunError {
            message: format!(
                "UnsupportedCapability(\"fdm_spectral_thermal_unsupported\"): coupled FDM {context} \
                 is deterministic linear frequency-domain (thermal bath must be disabled)"
            ),
        });
    }
    if fdm.frozen_spins.is_some() {
        return Err(RunError {
            message: format!(
                "UnsupportedCapability(\"fdm_spectral_frozen_spins_unsupported\"): coupled FDM {context} \
                 does not yet support frozen_spins constraints"
            ),
        });
    }
    if !fdm.inter_region_exchange.is_empty() {
        return Err(RunError {
            message: format!(
                "UnsupportedCapability(\"fdm_spectral_inter_region_exchange_unsupported\"): coupled FDM \
                 {context} does not yet support explicit inter_region_exchange pair rules"
            ),
        });
    }
    if fdm
        .boundary_correction
        .as_deref()
        .is_some_and(|s| !s.is_empty() && !s.eq_ignore_ascii_case("none"))
        || fdm.boundary_geometry.is_some()
    {
        return Err(RunError {
            message: format!(
                "UnsupportedCapability(\"fdm_spectral_boundary_correction_unsupported\"): coupled FDM \
                 {context} does not yet support T0/T1 sub-cell boundary_correction geometry"
            ),
        });
    }
    if fdm.mel_uniform_strain.is_some() {
        return Err(RunError {
            message: format!(
                "UnsupportedCapability(\"fdm_spectral_prescribed_strain_unsupported\"): coupled FDM \
                 {context} does not support legacy mel_uniform_strain (use equilibrium_mechanics u0)"
            ),
        });
    }
    if fdm.exchange_bc != ExchangeBoundaryCondition::Neumann {
        return Err(RunError {
            message: format!(
                "UnsupportedCapability(\"fdm_spectral_exchange_bc_unsupported\"): coupled FDM {context} \
                 requires Neumann exchange boundary conditions (got {:?})",
                fdm.exchange_bc
            ),
        });
    }
    if fdm
        .current_density
        .is_some_and(|j| j.iter().any(|v| v.abs() > 0.0))
        || fdm.sot_current_density.is_some_and(|j| j.abs() > 0.0)
        || fdm.sot_drive.is_some()
        || fdm.stt_spin_polarization.is_some()
        || fdm.slonczewski_formula_version.is_some()
        || fdm.has_oersted_cylinder
        || fdm.oersted_current.is_some_and(|v| v.abs() > 0.0)
        || fdm.oersted_field_xyz.is_some()
        || !fdm.spin_transport_plans.is_empty()
        || !fdm.fdm_gpu_charge_transports.is_empty()
    {
        return Err(RunError {
            message: format!(
                "UnsupportedCapability(\"fdm_spectral_spintronics_oersted_unsupported\"): coupled FDM \
                 {context} does not yet support STT/Slonczewski/SOT/spin-transport/Oersted terms"
            ),
        });
    }
    if !fdm.field_drives.is_empty()
        || !fdm.antenna_zeeman_masks.is_empty()
        || !fdm.regional_field_drive_bases.is_empty()
        || !fdm.mask_field_term_bases.is_empty()
        || !fdm.solved_antenna_drive_bases.is_empty()
    {
        return Err(RunError {
            message: format!(
                "UnsupportedCapability(\"fdm_spectral_time_domain_field_drives_unsupported\"): coupled FDM \
                 {context} does not support time-domain magnetic field_drives or antenna Zeeman masks"
            ),
        });
    }
    /* Guard against multi-FM distinct delta_kc1_ms / anisotropy_reference mismatch:
     * planner incorporates a single delta_kc1_ms offset into fdm.material.cubic_anisotropy_kc1. */
    let mut fm_ref: Option<(f64, fullmag_ir::AnisotropyReferenceIR)> = None;
    for m in &elasto.materials_voigt_lab {
        if !m.is_ferromagnet {
            continue;
        }
        if let Some((ref_dkc1, ref_aniso)) = fm_ref {
            if (m.delta_kc1_ms_j_m3 - ref_dkc1).abs() > 1.0e-6 || m.anisotropy_reference != ref_aniso
            {
                return Err(RunError {
                    message: format!(
                        "UnsupportedCapability(\"fdm_spectral_multi_fm_distinct_delta_kc1_unsupported\"): \
                         coupled FDM {context} found multiple ferromagnet materials with distinct \
                         delta_kc1_ms_j_m3 ({ref_dkc1:.3e} vs {:.3e}) or anisotropy_reference \
                         ({ref_aniso:?} vs {:?})",
                        m.delta_kc1_ms_j_m3, m.anisotropy_reference
                    ),
                });
            }
        } else {
            fm_ref = Some((m.delta_kc1_ms_j_m3, m.anisotropy_reference));
        }
    }
    Ok(())
}

fn expand_k_sampling(k_sampling: Option<&KSamplingIR>) -> Vec<[f64; 3]> {
    match k_sampling {
        None => vec![[0.0, 0.0, 0.0]],
        Some(KSamplingIR::Single { k_vector }) => vec![*k_vector],
        Some(KSamplingIR::Path {
            points,
            samples_per_segment,
            closed,
        }) => {
            if points.is_empty() {
                return vec![[0.0, 0.0, 0.0]];
            }
            if points.len() == 1 {
                return vec![points[0].k_vector];
            }
            let mut out = Vec::new();
            let seg_count = if *closed {
                points.len()
            } else {
                points.len() - 1
            };
            for seg in 0..seg_count {
                let p0 = points[seg].k_vector;
                let p1 = points[(seg + 1) % points.len()].k_vector;
                let n_steps = samples_per_segment
                    .get(seg)
                    .copied()
                    .unwrap_or(4)
                    .max(1) as usize;
                let start_i = if seg == 0 { 0 } else { 1 };
                for i in start_i..=n_steps {
                    let t = (i as f64) / (n_steps as f64);
                    out.push([
                        p0[0] + t * (p1[0] - p0[0]),
                        p0[1] + t * (p1[1] - p0[1]),
                        p0[2] + t * (p1[2] - p0[2]),
                    ]);
                }
            }
            if out.is_empty() {
                out.push([0.0, 0.0, 0.0]);
            }
            out
        }
    }
}

fn unpack_voigt_upper_to_6x6(u: &[f64; 21]) -> [f64; 36] {
    let mut m = [0.0_f64; 36];
    let mut k = 0usize;
    for i in 0..6 {
        for j in i..6 {
            m[i * 6 + j] = u[k];
            m[j * 6 + i] = u[k];
            k += 1;
        }
    }
    m
}

fn normalize3(v: [f64; 3]) -> [f64; 3] {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if n > 1.0e-30 {
        [v[0] / n, v[1] / n, v[2] / n]
    } else {
        [0.0, 0.0, 1.0]
    }
}

fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn resolve_cubic_axes(a1: Option<[f64; 3]>, a2: Option<[f64; 3]>) -> ([f64; 3], [f64; 3], [f64; 3]) {
    let c1 = normalize3(a1.unwrap_or([1.0, 0.0, 0.0]));
    let raw2 = a2.unwrap_or([0.0, 1.0, 0.0]);
    let dot12 = c1[0] * raw2[0] + c1[1] * raw2[1] + c1[2] * raw2[2];
    let c2 = normalize3([
        raw2[0] - dot12 * c1[0],
        raw2[1] - dot12 * c1[1],
        raw2[2] - dot12 * c1[2],
    ]);
    let c3 = normalize3(cross3(c1, c2));
    (c1, c2, c3)
}

fn extract_lk_impedance(rho: f64, c_lab: &[f64; 36]) -> [f64; 3] {
    let zx = (rho * c_lab[4 * 6 + 4].max(0.0)).sqrt();
    let zy = (rho * c_lab[3 * 6 + 3].max(0.0)).sqrt();
    let zz = (rho * c_lab[2 * 6 + 2].max(0.0)).sqrt();
    [zx, zy, zz]
}

fn surface_face_flags(surface: &str) -> Result<[bool; 6], RunError> {
    let mut flags = [false; 6];
    let spec = surface.rsplit(':').next().unwrap_or(surface).trim().to_ascii_lowercase();
    match spec.as_str() {
        "x-" | "xmin" | "left" => flags[0] = true,
        "x+" | "xmax" | "right" => flags[1] = true,
        "y-" | "ymin" | "front" => flags[2] = true,
        "y+" | "ymax" | "back" => flags[3] = true,
        "z-" | "zmin" | "bottom" => flags[4] = true,
        "z+" | "zmax" | "top" => flags[5] = true,
        "x" | "x_faces" => {
            flags[0] = true;
            flags[1] = true;
        }
        "y" | "y_faces" => {
            flags[2] = true;
            flags[3] = true;
        }
        "z" | "z_faces" => {
            flags[4] = true;
            flags[5] = true;
        }
        "all" | "all_exterior" => flags = [true; 6],
        other => {
            return Err(RunError {
                message: format!(
                    "Coupled FDM 1D-z Floquet eigenmodes: unrecognized mechanical BC surface '{other}'"
                ),
            });
        }
    }
    Ok(flags)
}

fn c_error_buf_to_string(buf: &[u8]) -> String {
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).trim().to_string()
}

const FDM_BLOCH_SLAB_SOLVER_MODEL: &str = "fdm_bloch_slab_hermitian";

fn validate_fdm_bloch_slab_eigen(plan: &FdmEigenPlanIR) -> Result<(), RunError> {
    use super::bloch_slab_eigen::MAX_BLOCH_SLAB_EIGEN_LAYERS;
    let base = &plan.fdm_base;
    let [nx, ny, nz] = base.grid.cells;
    if plan.spin_wave_bc.kind() != SpinWaveBoundaryKindIR::Floquet
        || !matches!(plan.equilibrium, fullmag_ir::EquilibriumSourceIR::Provided)
        || plan.damping_policy != EigenDampingPolicyIR::Ignore
        || !plan.spin_wave_bc.boundary_pair_ids().is_empty()
        || base.precision != ExecutionPrecision::Double
        || plan.operator.kind != fullmag_ir::EigenOperatorIR::Full2x2
        || base.enable_demag != plan.operator.include_demag
        || base.temperature.unwrap_or(0.0) > 0.0
        || nx != 1
        || ny != 1
        || !(1..=MAX_BLOCH_SLAB_EIGEN_LAYERS).contains(&(nz as usize))
        || !(1..=nz).contains(&plan.count)
        || !base.periodicity.as_ref().is_some_and(|pbc| {
            pbc.is_periodic(0)
                && pbc.is_periodic(1)
                && !pbc.is_periodic(2)
                && pbc.demag == FdmDemagPeriodicityIR::Open
        })
        || base
            .active_mask
            .as_ref()
            .is_some_and(|mask| mask.len() != nz as usize || mask.iter().any(|active| !active))
        || base.frozen_spins.is_some()
        || base.boundary_geometry.is_some()
        || !base.spin_transport_plans.is_empty()
        || !base.antenna_zeeman_masks.is_empty()
        || base.current_density.is_some()
        || base.sot_current_density.is_some()
        || base.slonczewski_formula_version.is_some()
        || base.has_anisotropy_or_dmi()
        || plan.equilibrium_mechanics.is_some()
        || plan.mechanical_damping_policy.is_some()
        || !base.inter_region_exchange.is_empty()
        || !base.field_drives.is_empty()
        || base.initial_magnetization.len() != nz as usize
        || base
            .material
            .ms_field
            .as_ref()
            .is_some_and(|v| v.len() != nz as usize)
        || base
            .material
            .a_field
            .as_ref()
            .is_some_and(|v| v.len() != nz as usize)
    {
        return Err(RunError {
            message: "FDM Bloch slab execution requires the validated single-grid CPU FP64 plan"
                .into(),
        });
    }
    Ok(())
}

pub(crate) fn validate_fdm_eigen_engine(
    plan: &FdmEigenPlanIR,
    engine: FdmEngine,
) -> Result<(), RunError> {
    if plan.elastodynamics.is_none() && engine != FdmEngine::CpuReference {
        return Err(RunError {
            message: format!(
                "FDM Bloch slab eigenmodes require fdm_cpu_reference, resolved {}; fallback=none",
                fdm_engine_id(engine),
            ),
        });
    }
    Ok(())
}

pub(crate) fn execute_fdm_eigen(
    plan: &FdmEigenPlanIR,
    engine: FdmEngine,
    outputs: &[fullmag_ir::OutputIR],
) -> Result<ExecutedRun, RunError> {
    validate_fdm_eigen_engine(plan, engine)?;
    if let fullmag_ir::EigenOperatorIR::Bdmm(basis) = plan.operator.kind {
        return super::bdmm_run::execute(plan, basis, outputs);
    }
    if plan.elastodynamics.is_some() {
        return execute_fdm_coupled_eigen(plan, engine == FdmEngine::CudaFdm, outputs);
    }
    execute_fdm_bloch_slab_eigen(plan, outputs)
}

fn execute_fdm_bloch_slab_eigen(
    plan: &FdmEigenPlanIR,
    outputs: &[fullmag_ir::OutputIR],
) -> Result<ExecutedRun, RunError> {
    use super::bloch_slab_eigen::{
        solve_fdm_bloch_slab, BlochSlabEigenLayer, BlochSlabEigenRequest,
    };
    use serde_json::{json, Value};

    validate_fdm_bloch_slab_eigen(plan)?;
    if outputs.iter().any(|output| {
        !matches!(
            output,
            fullmag_ir::OutputIR::EigenSpectrum {
                fourier_projection: None,
                ..
            }
        )
    }) {
        return Err(RunError {
            message: "FDM Bloch slab supports spectrum output without Fourier projection".into(),
        });
    }
    let base = &plan.fdm_base;
    let [dx, dy, dz] = base.cell_size;
    let material = &base.material;
    let layers: Vec<_> = base
        .initial_magnetization
        .iter()
        .enumerate()
        .map(|(index, &m0)| BlochSlabEigenLayer {
            // A regular slab's operator depends on layer separation, not the world origin.
            center_z_m: (index as f64 + 0.5) * dz,
            thickness_z_m: dz,
            saturation_magnetization_a_per_m: material
                .ms_field
                .as_ref()
                .map_or(material.saturation_magnetisation, |values| values[index]),
            exchange_stiffness_j_per_m: if base.enable_exchange {
                material
                    .a_field
                    .as_ref()
                    .map_or(material.exchange_stiffness, |values| values[index])
            } else {
                0.0
            },
            equilibrium_magnetization: m0,
        })
        .collect();
    let mut request = BlochSlabEigenRequest {
        layers,
        cell_size_xy_m: [dx, dy],
        wavevector_rad_per_m: [0.0, 0.0],
        bias_field_a_per_m: base.external_field.unwrap_or([0.0; 3]),
        gamma0_m_per_a_s: base.gyromagnetic_ratio,
        include_demag: base.enable_demag,
        equilibrium_tolerance_a_per_m: 1.0e-3,
    };
    if plan
        .k_sampling
        .as_ref()
        .is_some_and(|sampling| sampling.sample_count_hint() > 128)
    {
        return Err(RunError {
            message: "FDM Bloch slab wavevector path exceeds the supported sample count".into(),
        });
    }
    let samples = crate::eigen::path::expand_k_sampling(plan.k_sampling.as_ref())
        .map_err(|message| RunError { message })?;
    let mut sample_payloads = Vec::with_capacity(samples.len());
    let mut first_modes = Vec::new();
    let mut csv = String::from("sample_index,kx_rad_per_m,ky_rad_per_m,kz_rad_per_m,raw_mode_index,frequency_hz,omega_re_rad_s,omega_im_rad_s,pencil_residual_l2_per_s,frequency_error_bound_rad_per_s\n");
    let mut total_modes = 0usize;
    for sample in samples {
        let [kx, ky, kz] = sample.k_vector;
        if kz != 0.0
            || (kx * dx).abs() > std::f64::consts::PI
            || (ky * dy).abs() > std::f64::consts::PI
        {
            return Err(RunError {
                message: format!(
                    "FDM Bloch slab sample {} lies outside the in-plane first Brillouin zone",
                    sample.sample_index,
                ),
            });
        }
        request.wavevector_rad_per_m = [kx, ky];
        let spectrum = solve_fdm_bloch_slab(&request).map_err(|reason| RunError {
            message: format!("FDM Bloch slab sample {}: {reason}", sample.sample_index),
        })?;
        let mut indexed: Vec<_> = spectrum.modes.into_iter().enumerate().collect();
        match plan.target {
            EigenTargetIR::Lowest => {}
            EigenTargetIR::Nearest { frequency_hz } => {
                indexed.sort_by(|(_, a), (_, b)| {
                    (a.frequency_rad_per_s / std::f64::consts::TAU - frequency_hz)
                        .abs()
                        .total_cmp(
                            &(b.frequency_rad_per_s / std::f64::consts::TAU - frequency_hz).abs(),
                        )
                });
            }
            EigenTargetIR::FrequencyWindow {
                frequency_min_hz,
                frequency_max_hz,
            } => {
                indexed.retain(|(_, mode)| {
                    let hz = mode.frequency_rad_per_s / std::f64::consts::TAU;
                    (frequency_min_hz..=frequency_max_hz).contains(&hz)
                });
            }
        }
        indexed.truncate(plan.count as usize);
        let mut modes: Vec<Value> = Vec::with_capacity(indexed.len());
        for (index, (raw_index, mode)) in indexed.into_iter().enumerate() {
            let omega = mode.frequency_rad_per_s;
            let frequency = omega / std::f64::consts::TAU;
            let residual = mode.pencil_residual_l2_per_s;
            let error_bound = mode.frequency_error_bound_rad_per_s;
            modes.push(json!({
                "sample_index": sample.sample_index,
                "sample_label": sample.label,
                "raw_mode_index": raw_index,
                "mode_index": index,
                "k_rad_per_m": sample.k_vector,
                "frequency_hz": frequency,
                "omega_re_rad_s": omega,
                "omega_im_rad_s": 0.0,
                "pencil_residual_l2_per_s": residual,
                "frequency_error_bound_rad_per_s": error_bound,
            }));
            csv.push_str(&format!(
                "{},{kx:.15e},{ky:.15e},{kz:.15e},{raw_index},{frequency:.15e},{omega:.15e},0,{residual:.12e},{error_bound:.12e}\n",
                sample.sample_index,
            ));
        }
        total_modes += modes.len();
        if sample.sample_index == 0 {
            first_modes = modes.clone();
        }
        sample_payloads.push(json!({
            "sample_index": sample.sample_index,
            "sample_label": sample.label,
            "path_s": sample.path_s,
            "k_rad_per_m": sample.k_vector,
            "equilibrium_torque_max_a_per_m": spectrum.equilibrium_torque_max_a_per_m,
            "stiffness_min_eigenvalue_lower_bound_a_per_m": spectrum.stiffness_min_eigenvalue_lower_bound_a_per_m,
            "weighted_hermiticity_defect_a_per_m": spectrum.weighted_hermiticity_defect_a_per_m,
            "modes": modes,
        }));
    }

    let engine_id = crate::capabilities::RuntimeEngineId::FdmCpuReference.as_str();
    let spectrum = json!({
        "schema_version": "eigen_spectrum.v2",
        "backend_engine_id": engine_id,
        "solver_model": FDM_BLOCH_SLAB_SOLVER_MODEL,
        "used_gpu": false,
        "coupled_mechanics": false,
        "mode_count": first_modes.len(),
        "modes": first_modes,
        "samples": sample_payloads,
    });
    let manifest = json!({
        "schema_version": "frequency_domain_manifest.v1",
        "solve_kind": "fdm_magnetic_bloch_slab_eigen",
        "backend_engine_id": engine_id,
        "solver_model": FDM_BLOCH_SLAB_SOLVER_MODEL,
        "artifacts": {
            "spectrum_v2_path": "eigen/spectrum.v2.json",
            "dispersion_csv_path": "eigen/dispersion.csv",
        },
    });
    let to_bytes = |value: &Value| {
        serde_json::to_vec_pretty(value).map_err(|reason| RunError {
            message: format!("Could not serialize the FDM Bloch slab spectrum: {reason}"),
        })
    };
    let spectrum_bytes = to_bytes(&spectrum)?;
    let auxiliary_artifacts = vec![
        AuxiliaryArtifact {
            relative_path: "eigen/spectrum.v2.json".into(),
            bytes: spectrum_bytes.clone(),
        },
        AuxiliaryArtifact {
            relative_path: "eigen/spectrum.json".into(),
            bytes: spectrum_bytes,
        },
        AuxiliaryArtifact {
            relative_path: "eigen/dispersion.csv".into(),
            bytes: csv.into_bytes(),
        },
        AuxiliaryArtifact {
            relative_path: "frequency_domain/manifest.v1.json".into(),
            bytes: to_bytes(&manifest)?,
        },
    ];
    Ok(ExecutedRun {
        result: RunResult {
            status: RunStatus::Completed,
            steps: vec![StepStats {
                step: total_modes as u64,
                ..StepStats::default()
            }],
            final_magnetization: base.initial_magnetization.clone(),
            completion: Some(crate::relaxation::resolve_stage_completion(
                RunStatus::Completed,
                None,
                crate::relaxation::RelaxationCompletionMetrics::default(),
            )),
        },
        initial_magnetization: base.initial_magnetization.clone(),
        field_snapshots: Vec::new(),
        field_snapshot_count: 0,
        auxiliary_artifacts,
        provenance: ExecutionProvenance {
            execution_engine: engine_id.into(),
            precision: "double".into(),
            resolved_linear_solver: Some("hermitian_cholesky".into()),
            demag_operator_kind: request.include_demag.then(|| "fdm_bloch_slab_exact".into()),
            ..ExecutionProvenance::default()
        },
    })
}

/// Execute coupled FDM 1D-in-z Virieux Floquet-Bloch `Eigenmodes` on FDM CPU (`oneMKL LAPACK zgeev`)
/// or FDM GPU (`cusolverDnXgeev`, NO silent CPU fallback!).
fn execute_fdm_coupled_eigen(
    plan: &FdmEigenPlanIR,
    use_gpu: bool,
    outputs: &[fullmag_ir::OutputIR],
) -> Result<ExecutedRun, RunError> {
    validate_fdm_eigen_execution_support(plan)?;
    let elasto = plan
        .elastodynamics
        .as_ref()
        .expect("validated elastodynamics");

    let [nx_m, ny_m, nz_m] = elasto.mech_grid.cells;
    let mech_cells = (nx_m as usize) * (ny_m as usize) * (nz_m as usize);
    let (u0, equilibrium_provenance) = if let Some(eq) = &plan.equilibrium_mechanics {
        crate::mechanical_equilibrium::verify_consumer(eq, &plan.fdm_base.initial_magnetization, || {
            crate::mechanical_equilibrium::fdm_domain(&plan.fdm_base, elasto)
        })?;
        let (values, provenance) = load_and_validate_fdm_equilibrium_u0(eq, mech_cells, "eigenmodes")?;
        (values, Some(provenance))
    } else if plan.is_elastic_only() {
        (vec![0.0_f64; 3 * mech_cells], None)
    } else {
        return Err(RunError { message: "InvalidEquilibriumMechanicalState: missing equilibrium_mechanics for coupled eigenmodes".into() });
    };

    if nz_m == 0 || nx_m == 0 || ny_m == 0 {
        return Err(RunError {
            message: "Coupled FDM eigenmodes: empty mechanical grid".to_string(),
        });
    }

    /* Check periodic lateral BCs & strict lateral uniformity for 1D-in-z Floquet-Bloch multilayer operator */
    let [nx_f, ny_f, nz_f] = plan.fdm_base.grid.cells;
    let [ox, oy, oz] = elasto.mag_subgrid_offset;
    let pbc_x = plan
        .fdm_base
        .periodicity
        .as_ref()
        .is_some_and(|p| p.is_periodic(0));
    let pbc_y = plan
        .fdm_base
        .periodicity
        .as_ref()
        .is_some_and(|p| p.is_periodic(1));
    let periodic_z = plan
        .fdm_base
        .periodicity
        .as_ref()
        .is_some_and(|p| p.is_periodic(2));

    if !pbc_x || !pbc_y {
        return Err(RunError {
            message: "UnsupportedCapability(\"fdm_eigen_requires_periodic_xy\"): coupled FDM 1D-in-z \
                      Floquet-Bloch eigenmodes requires periodic lateral (x, y) boundary conditions \
                      (finite non-periodic lateral boxes are rejected fail-closed)"
                .to_string(),
        });
    }
    if ox != 0 || oy != 0 || nx_f != nx_m || ny_f != ny_m {
        return Err(RunError {
            message: format!(
                "UnsupportedCapability(\"fdm_eigen_lateral_subgrid_mismatch\"): coupled FDM 1D-in-z \
                 Floquet-Bloch eigenmodes requires identical lateral magnetic and mechanical extents \
                 with zero lateral offset (got mag=({nx_f},{ny_f}) at offset ({ox},{oy}) vs mech=({nx_m},{ny_m}))"
            ),
        });
    }
    if nz_m == 1 && u0.iter().any(|v| v.abs() > 1.0e-18) {
        return Err(RunError {
            message: "UnsupportedCapability(\"fdm_eigen_nz1_nonzero_u0_unsupported\"): coupled FDM \
                      1D-in-z Floquet eigenmodes cannot reconstruct vertical static strain du0/dz on a \
                      1-cell-thick (nz=1) stack with nonzero u0; use nz >= 2 cells along z"
                .to_string(),
        });
    }

    let u0_max_abs = u0.iter().fold(0.0_f64, |acc, &v| acc.max(v.abs()));
    let u0_tol = 1.0e-12 * u0_max_abs + 1.0e-24;
    for iz in 0..nz_m {
        let ref_c = (iz * ny_m) as usize * (nx_m as usize);
        let ref_mid = elasto.material_id_mask[ref_c];
        if ref_mid == 0 {
            return Err(RunError {
                message: format!(
                    "Coupled FDM 1D-z Floquet eigenmodes requires a continuous z-stack without air voids \
                     (air void found at layer iz={iz})"
                ),
            });
        }
        let ref_u0 = [u0[3 * ref_c], u0[3 * ref_c + 1], u0[3 * ref_c + 2]];
        for iy in 0..ny_m {
            for ix in 0..nx_m {
                let c = ((iz * ny_m + iy) * nx_m + ix) as usize;
                if elasto.material_id_mask[c] != ref_mid {
                    return Err(RunError {
                        message: format!(
                            "Coupled FDM 1D-z Floquet eigenmodes requires laterally uniform material layers \
                             along x,y (material jump inside layer iz={iz})"
                        ),
                    });
                }
                for comp in 0..3 {
                    if (u0[3 * c + comp] - ref_u0[comp]).abs() > u0_tol {
                        return Err(RunError {
                            message: format!(
                                "Coupled FDM 1D-z Floquet eigenmodes requires laterally uniform equilibrium \
                                 displacement u0(z) along x,y (non-uniform u0 detected inside layer iz={iz})"
                            ),
                        });
                    }
                }
            }
        }
    }

    /* Check lateral uniformity across ALL magnetic fields on fdm_base.grid */
    if !plan.is_elastic_only() {
    for iz_f in 0..nz_f {
        let ref_cf = (iz_f * ny_f) as usize * (nx_f as usize);
        let ref_active = plan
            .fdm_base
            .active_mask
            .as_ref()
            .map(|mask| mask.get(ref_cf).copied().unwrap_or(false))
            .unwrap_or(true);
        let ref_m0 = plan
            .fdm_base
            .initial_magnetization
            .get(ref_cf)
            .copied()
            .unwrap_or([0.0, 0.0, 1.0]);
        let ref_ms = plan
            .fdm_base
            .material
            .ms_field
            .as_ref()
            .and_then(|f| f.get(ref_cf).copied());
        let ref_aex = plan
            .fdm_base
            .material
            .a_field
            .as_ref()
            .and_then(|f| f.get(ref_cf).copied());
        let ref_alpha = plan
            .fdm_base
            .material
            .alpha_field
            .as_ref()
            .and_then(|f| f.get(ref_cf).copied());
        let ref_hext = plan
            .fdm_base
            .static_external_field_xyz
            .as_ref()
            .and_then(|f| f.get(ref_cf).copied());

        for iy_f in 0..ny_f {
            for ix_f in 0..nx_f {
                let cf = ((iz_f * ny_f + iy_f) * nx_f + ix_f) as usize;
                let act = plan
                    .fdm_base
                    .active_mask
                    .as_ref()
                    .map(|mask| mask.get(cf).copied().unwrap_or(false))
                    .unwrap_or(true);
                if act != ref_active {
                    return Err(RunError {
                        message: format!(
                            "Coupled FDM 1D-z Floquet eigenmodes requires laterally uniform active_mask \
                             along x,y (pattern detected inside magnetic layer iz={iz_f})"
                        ),
                    });
                }
                if !act {
                    continue;
                }
                let m0 = plan
                    .fdm_base
                    .initial_magnetization
                    .get(cf)
                    .copied()
                    .unwrap_or([0.0, 0.0, 1.0]);
                for comp in 0..3 {
                    if (m0[comp] - ref_m0[comp]).abs() > 1.0e-12 {
                        return Err(RunError {
                            message: format!(
                                "Coupled FDM 1D-z Floquet eigenmodes requires laterally uniform equilibrium \
                                 magnetization m0(z) along x,y (patterned m0 detected inside magnetic layer iz={iz_f})"
                            ),
                        });
                    }
                }
                if let (Some(rm), Some(f)) = (ref_ms, plan.fdm_base.material.ms_field.as_ref()) {
                    let v = f.get(cf).copied().unwrap_or(rm);
                    if (v - rm).abs() > 1.0e-12 * rm.abs().max(1.0) {
                        return Err(RunError {
                            message: format!(
                                "Coupled FDM 1D-z Floquet eigenmodes requires laterally uniform ms_field \
                                 along x,y (variation detected inside magnetic layer iz={iz_f})"
                            ),
                        });
                    }
                }
                if let (Some(ra), Some(f)) = (ref_aex, plan.fdm_base.material.a_field.as_ref()) {
                    let v = f.get(cf).copied().unwrap_or(ra);
                    if (v - ra).abs() > 1.0e-12 * ra.abs().max(1.0e-15) {
                        return Err(RunError {
                            message: format!(
                                "Coupled FDM 1D-z Floquet eigenmodes requires laterally uniform a_field \
                                 along x,y (variation detected inside magnetic layer iz={iz_f})"
                            ),
                        });
                    }
                }
                if let (Some(ral), Some(f)) = (ref_alpha, plan.fdm_base.material.alpha_field.as_ref())
                {
                    let v = f.get(cf).copied().unwrap_or(ral);
                    if (v - ral).abs() > 1.0e-12 * ral.abs().max(1.0) {
                        return Err(RunError {
                            message: format!(
                                "Coupled FDM 1D-z Floquet eigenmodes requires laterally uniform alpha_field \
                                 along x,y (variation detected inside magnetic layer iz={iz_f})"
                            ),
                        });
                    }
                }
                if let (Some(rh), Some(f)) =
                    (ref_hext, plan.fdm_base.static_external_field_xyz.as_ref())
                {
                    let v = f.get(cf).copied().unwrap_or(rh);
                    for comp in 0..3 {
                        if (v[comp] - rh[comp]).abs() > 1.0e-12 * rh[comp].abs().max(1.0) {
                            return Err(RunError {
                                message: format!(
                                    "Coupled FDM 1D-z Floquet eigenmodes requires laterally uniform \
                                     static_external_field_xyz along x,y (variation inside layer iz={iz_f})"
                                ),
                            });
                        }
                    }
                }
            }
        }
    }
    }

    /* Resolve mechanical z-boundary conditions & reject ANY lateral non-periodic BCs */
    let mut bc_z_minus: u32 = 0; // free
    let mut bc_z_plus: u32 = 0;  // free
    for bc_plan in &elasto.boundary_conditions {
        match &bc_plan.bc {
            MechanicalBoundaryConditionIR::Periodic { .. } => {}
            MechanicalBoundaryConditionIR::AdeCfsPml { .. } => {
                return Err(RunError {
                    message: "UnsupportedCapability(\"fdm_eigen_pml_unsupported\"): ADE-CFS-PML is not \
                              supported in 1D-z Floquet eigenmodes; use free, clamped, roller, or Lysmer-Kuhlemeyer"
                        .to_string(),
                });
            }
            MechanicalBoundaryConditionIR::PrescribedDisplacement { .. }
            | MechanicalBoundaryConditionIR::PrescribedTraction { .. } => {
                return Err(RunError {
                    message: "UnsupportedCapability(\"fdm_eigen_inhomogeneous_bc_unsupported\"): \
                              prescribed displacement/traction BCs are not homogeneous eigenmode BCs"
                        .to_string(),
                });
            }
            MechanicalBoundaryConditionIR::TractionFree { surface }
            | MechanicalBoundaryConditionIR::Clamped { surface }
            | MechanicalBoundaryConditionIR::RollerSymmetry { surface }
            | MechanicalBoundaryConditionIR::LysmerKuhlemeyer { surface } => {
                let flags = surface_face_flags(surface)?;
                let code = match &bc_plan.bc {
                    MechanicalBoundaryConditionIR::TractionFree { .. } => 0u32,
                    MechanicalBoundaryConditionIR::Clamped { .. } => 1u32,
                    MechanicalBoundaryConditionIR::RollerSymmetry { .. } => 2u32,
                    MechanicalBoundaryConditionIR::LysmerKuhlemeyer { .. } => 7u32,
                    _ => unreachable!(),
                };
                if flags[0] || flags[1] || flags[2] || flags[3] {
                    return Err(RunError {
                        message: format!(
                            "Coupled FDM 1D-z Floquet eigenmodes requires periodic/Floquet lateral (x, y) \
                             boundaries; non-periodic lateral mechanical BC on '{surface}' is unsupported"
                        ),
                    });
                }
                if flags[4] {
                    bc_z_minus = code;
                }
                if flags[5] {
                    bc_z_plus = code;
                }
            }
        }
    }

    /* Validate SpinWaveBoundaryConditionIR phase convention */
    if plan.spin_wave_bc.kind() == SpinWaveBoundaryKindIR::Floquet
        && plan.spin_wave_bc.phase_convention() != PhaseConventionIR::ExpMinusIKDotDeltaR
    {
        return Err(RunError {
            message: format!(
                "Coupled FDM Floquet eigenmodes only supports phase_convention='exp_minus_i_k_dot_delta_r' \
                 (got '{:?}')",
                plan.spin_wave_bc.phase_convention()
            ),
        });
    }

    let mag_damp_include = matches!(plan.damping_policy, EigenDampingPolicyIR::Include);
    let mech_damp_include = matches!(
        plan.mechanical_damping_policy.unwrap_or(plan.damping_policy),
        EigenDampingPolicyIR::Include
    );

    #[cfg(not(any(feature = "cuda", feature = "fdm-native-cpu")))]
    {
        let _ = (
            u0,
            nx_f,
            ny_f,
            nz_f,
            ox,
            oy,
            oz,
            periodic_z,
            bc_z_minus,
            bc_z_plus,
            mag_damp_include,
            mech_damp_include,
            outputs,
            use_gpu,
        );
        return Err(RunError {
            message: "Coupled FDM eigenmodes requires native libfullmag_fdm build".to_string(),
        });
    }

    #[cfg(any(feature = "cuda", feature = "fdm-native-cpu"))]
    {
        use fullmag_fdm_sys as ffi;

        let dz = elasto.mech_cell_m[2];
        let inv_dz = 1.0 / dz;

        /* Average u0 over (x, y) per layer iz to obtain 1D-z column u0[iz] and static strain eps0[iz] */
        let mut u0_layer = vec![[0.0_f64; 3]; nz_m as usize];
        let inv_xy = 1.0 / ((nx_m as f64) * (ny_m as f64));
        for iz in 0..nz_m {
            let mut sum = [0.0_f64; 3];
            for iy in 0..ny_m {
                for ix in 0..nx_m {
                    let c = ((iz * ny_m + iy) * nx_m + ix) as usize;
                    sum[0] += u0[3 * c];
                    sum[1] += u0[3 * c + 1];
                    sum[2] += u0[3 * c + 2];
                }
            }
            u0_layer[iz as usize] = [sum[0] * inv_xy, sum[1] * inv_xy, sum[2] * inv_xy];
        }

        let mut layers: Vec<ffi::fullmag_fdm_floquet_1d_layer_v1> =
            Vec::with_capacity(nz_m as usize);
        let mut piezo_layers: Vec<ffi::fullmag_fdm_floquet_1d_piezo_layer_v1> =
            Vec::with_capacity(if elasto.has_piezoelectricity { nz_m as usize } else { 0 });
        let mut layer_include_barnett: Vec<u8> = Vec::with_capacity(nz_m as usize);
        let mut layer_include_shape: Vec<u8> = Vec::with_capacity(nz_m as usize);
        let mut layer_shape_normal_xyz: Vec<f64> = Vec::with_capacity(3 * nz_m as usize);
        let mut layer_mat_ids: Vec<u16> = Vec::with_capacity(nz_m as usize);
        let h_ext = plan.fdm_base.external_field.unwrap_or([0.0, 0.0, 0.0]);
        let (cub_c1, cub_c2, cub_c3) = resolve_cubic_axes(
            plan.fdm_base.material.cubic_anisotropy_axis1,
            plan.fdm_base.material.cubic_anisotropy_axis2,
        );

        for iz in 0..nz_m {
            let c_mech = ((iz * ny_m) * nx_m) as usize;
            let mid = elasto.material_id_mask[c_mech] as usize;
            layer_mat_ids.push(mid as u16);
            let mat = &elasto.materials_voigt_lab[mid - 1];

            /* Reconstruct static 1D-z equilibrium strain [0, 0, duz/dz, duy/dz, dux/dz, 0] */
            let du_dz = |comp: usize| -> f64 {
                if nz_m <= 1 {
                    return 0.0;
                }
                let k = iz as usize;
                let nz_u = nz_m as usize;
                if periodic_z {
                    let km = (k + nz_u - 1) % nz_u;
                    let kp = (k + 1) % nz_u;
                    0.5 * (u0_layer[kp][comp] - u0_layer[km][comp]) * inv_dz
                } else if k == 0 {
                    (u0_layer[1][comp] - u0_layer[0][comp]) * inv_dz
                } else if k + 1 == nz_u {
                    (u0_layer[k][comp] - u0_layer[k - 1][comp]) * inv_dz
                } else {
                    0.5 * (u0_layer[k + 1][comp] - u0_layer[k - 1][comp]) * inv_dz
                }
            };
            let eps0_voigt = [0.0, 0.0, du_dz(2), du_dz(1), du_dz(0), 0.0];
            let rot0_xyz = [0.5 * du_dz(1), 0.5 * du_dz(0), 0.0];

            let c_lab = unpack_voigt_upper_to_6x6(&mat.stiffness_voigt_lab_upper_pa);
            let (eta_mass, beta_k, eta_kv_lab) = if mech_damp_include {
                match &mat.damping {
                    MechanicalDampingIR::None => (0.0, 0.0, [0.0; 36]),
                    MechanicalDampingIR::MassProportional { eta_m_per_s } => {
                        (*eta_m_per_s, 0.0, [0.0; 36])
                    }
                    MechanicalDampingIR::KelvinVoigt { viscosity_voigt_pa_s } => {
                        (0.0, 0.0, unpack_voigt_upper_to_6x6(viscosity_voigt_pa_s))
                    }
                    MechanicalDampingIR::Rayleigh {
                        alpha_r_per_s,
                        beta_r_s,
                    } => (*alpha_r_per_s, *beta_r_s, [0.0; 36]),
                    MechanicalDampingIR::Combined {
                        eta_m_per_s,
                        viscosity_voigt_pa_s,
                    } => (
                        *eta_m_per_s,
                        0.0,
                        unpack_voigt_upper_to_6x6(viscosity_voigt_pa_s),
                    ),
                }
            } else {
                (0.0, 0.0, [0.0; 36])
            };

            let (mel_kind, b1, b2, b3, b4, iso_b) = match &mat.magnetostriction_law {
                None => (0u32, 0.0, 0.0, 0.0, 0.0, 0.0),
                Some(MagnetostrictionLawIR::Cubic { b1, b2, .. }) => (1u32, *b1, *b2, 0.0, 0.0, 0.0),
                Some(MagnetostrictionLawIR::Isotropic { lambda_s, .. }) => {
                    /* Canonical FullMag Voigt average shear modulus (staggered_grid.rs:474-483):
                     *   mu_voigt = (C11 + C22 + C33 - C12 - C13 - C23)/15 + (C44 + C55 + C66)/5
                     *   b_iso    = -3 * lambda_s * mu_voigt */
                    let mu_voigt = (c_lab[0] + c_lab[7] + c_lab[14] - c_lab[1] - c_lab[2] - c_lab[8])
                        / 15.0
                        + (c_lab[21] + c_lab[28] + c_lab[35]) / 5.0;
                    let b_iso = -3.0 * (*lambda_s) * mu_voigt;
                    (2u32, b_iso, b_iso, 0.0, 0.0, b_iso)
                }
                Some(MagnetostrictionLawIR::Hexagonal {
                    b1_pa,
                    b2_pa,
                    b3_pa,
                    b4_pa,
                    ..
                }) => (3u32, *b1_pa, *b2_pa, *b3_pa, *b4_pa, 0.0),
            };

            let rot_flat = [
                mat.crystal_rotation_so3[0][0],
                mat.crystal_rotation_so3[0][1],
                mat.crystal_rotation_so3[0][2],
                mat.crystal_rotation_so3[1][0],
                mat.crystal_rotation_so3[1][1],
                mat.crystal_rotation_so3[1][2],
                mat.crystal_rotation_so3[2][0],
                mat.crystal_rotation_so3[2][1],
                mat.crystal_rotation_so3[2][2],
            ];

            /* Check whether layer iz lies inside the ferromagnetic magnetic subgrid */
            let in_mag_z = iz >= oz && iz < oz + nz_f && ox < nx_m && oy < ny_m && nx_f > 0 && ny_f > 0;
            let mut is_fm = false;
            let mut m0 = [0.0, 0.0, 1.0];
            let mut ms_val = 0.0;
            let mut aex_val = 0.0;
            let mut alpha_val = 0.0;
            let mut h_ext_layer = h_ext;

            if in_mag_z && mat.is_ferromagnet {
                let iz_f = iz - oz;
                let c_mag = ((iz_f * ny_f) * nx_f) as usize;
                let active_mag = plan
                    .fdm_base
                    .active_mask
                    .as_ref()
                    .map(|mask| mask.get(c_mag).copied().unwrap_or(false))
                    .unwrap_or(true);
                if active_mag {
                    ms_val = plan
                        .fdm_base
                        .material
                        .ms_field
                        .as_ref()
                        .and_then(|f| f.get(c_mag).copied())
                        .unwrap_or(plan.fdm_base.material.saturation_magnetisation);
                    if ms_val > 0.0 {
                        is_fm = true;
                        m0 = plan
                            .fdm_base
                            .initial_magnetization
                            .get(c_mag)
                            .copied()
                            .unwrap_or([0.0, 0.0, 1.0]);
                        aex_val = plan
                            .fdm_base
                            .material
                            .a_field
                            .as_ref()
                            .and_then(|f| f.get(c_mag).copied())
                            .unwrap_or(plan.fdm_base.material.exchange_stiffness);
                        alpha_val = if mag_damp_include {
                            plan.fdm_base
                                .material
                                .alpha_field
                                .as_ref()
                                .and_then(|f| f.get(c_mag).copied())
                                .unwrap_or(plan.fdm_base.material.damping)
                        } else {
                            0.0
                        };
                        if let Some(sf) = plan.fdm_base.static_external_field_xyz.as_ref() {
                            if let Some(dh) = sf.get(c_mag) {
                                h_ext_layer[0] += dh[0];
                                h_ext_layer[1] += dh[1];
                                h_ext_layer[2] += dh[2];
                            }
                        }
                    }
                }
            }

            let mut ku1 = 0.0;
            let mut ku2 = 0.0;
            let mut kc1 = 0.0;
            let mut kc2 = 0.0;
            let mut kc3 = 0.0;
            let mut anis_u = plan
                .fdm_base
                .material
                .anisotropy_axis
                .unwrap_or([0.0, 0.0, 1.0]);
            if is_fm {
                let iz_f = iz - oz;
                let c_mag = ((iz_f * ny_f) * nx_f) as usize;
                ku1 = plan
                    .fdm_base
                    .material
                    .ku1_field
                    .as_ref()
                    .and_then(|f| f.get(c_mag).copied())
                    .or(plan.fdm_base.material.uniaxial_anisotropy_ku1)
                    .unwrap_or(0.0);
                ku2 = plan
                    .fdm_base
                    .material
                    .ku2_field
                    .as_ref()
                    .and_then(|f| f.get(c_mag).copied())
                    .or(plan.fdm_base.material.uniaxial_anisotropy_ku2)
                    .unwrap_or(0.0);
                if let Some(axis_cell) = plan
                    .fdm_base
                    .material
                    .anisotropy_axis_field
                    .as_ref()
                    .and_then(|f| f.get(c_mag).copied())
                {
                    anis_u = axis_cell;
                }
                /* Note: planner (fdm.rs:5966) already added delta_kc1_ms into cubic_anisotropy_kc1
                 * for stress_free ferromagnets; pass delta_kc1_ms_j_m3 = 0.0 to avoid double-counting! */
                kc1 = plan.fdm_base.material.cubic_anisotropy_kc1.unwrap_or(0.0);
                kc2 = plan.fdm_base.material.cubic_anisotropy_kc2.unwrap_or(0.0);
                kc3 = plan.fdm_base.material.cubic_anisotropy_kc3.unwrap_or(0.0);
            }

            layers.push(ffi::fullmag_fdm_floquet_1d_layer_v1 {
                m0,
                eps0_voigt,
                rot0_xyz,
                ms_a_m: ms_val,
                aex_j_m: aex_val,
                aex_z_plus: 0.0,
                alpha_llg: alpha_val,
                h_ext: h_ext_layer,
                ku1_j_m3: ku1,
                ku2_j_m3: ku2,
                anis_u,
                kc1_j_m3: kc1,
                kc2_j_m3: kc2,
                kc3_j_m3: kc3,
                cubic_c1: cub_c1,
                cubic_c2: cub_c2,
                cubic_c3: cub_c3,
                c_voigt_lab: c_lab,
                eta_kv_voigt_lab: eta_kv_lab,
                rho_kg_m3: mat.density_kg_m3,
                eta_mass_1_s: eta_mass,
                beta_k_s: beta_k,
                b1_pa: b1,
                b2_pa: b2,
                b3_pa: b3,
                b4_pa: b4,
                iso_b_pa: iso_b,
                delta_kc1_ms_j_m3: 0.0,
                crystal_rot_row_major: rot_flat,
                mel_law_kind: if is_fm { mel_kind } else { 0u32 },
                is_ferromagnet: if is_fm { 1u32 } else { 0u32 },
                include_rotation: if mat.include_lattice_rotation || elasto.include_lattice_rotation {
                    1u32
                } else {
                    0u32
                },
                aniso_ref_stress_free: 0u32,
                has_uniaxial: if ku1 != 0.0 || ku2 != 0.0 { 1u32 } else { 0u32 },
                has_cubic: if kc1 != 0.0 || kc2 != 0.0 || kc3 != 0.0 {
                    1u32
                } else {
                    0u32
                },
            });
            layer_include_barnett.push(u8::from(
                is_fm && mag_damp_include && mat.include_barnett_gyromagnetic,
            ));
            layer_include_shape.push(u8::from(is_fm && mat.include_shape_rotation));
            layer_shape_normal_xyz.extend_from_slice(&mat.shape_normal);
            if elasto.has_piezoelectricity {
                if let Some(pz) = mat.piezoelectric.as_ref() {
                    let mut e_flat = [0.0_f64; 18];
                    for r in 0..3 {
                        for c in 0..6 {
                            e_flat[r * 6 + c] = pz.e_voigt_lab_c_per_m2[r][c];
                        }
                    }
                    piezo_layers.push(ffi::fullmag_fdm_floquet_1d_piezo_layer_v1 {
                        piezo_active: 1u32,
                        reserved0: 0u32,
                        e_voigt_lab_c_m2: e_flat,
                        epsilon_s_lab_upper: pz.epsilon_s_lab_upper_f_per_m,
                    });
                } else {
                    piezo_layers.push(ffi::fullmag_fdm_floquet_1d_piezo_layer_v1 {
                        piezo_active: 0u32,
                        reserved0: 0u32,
                        e_voigt_lab_c_m2: [0.0; 18],
                        epsilon_s_lab_upper: [0.0; 6],
                    });
                }
            }
        }

        let lk_z_minus = if bc_z_minus == 7 {
            extract_lk_impedance(layers[0].rho_kg_m3, &layers[0].c_voigt_lab)
        } else {
            [0.0; 3]
        };
        let lk_z_plus = if bc_z_plus == 7 {
            let last = layers.last().unwrap();
            extract_lk_impedance(last.rho_kg_m3, &last.c_voigt_lab)
        } else {
            [0.0; 3]
        };

        let samples = crate::eigen::expand_k_sampling(plan.k_sampling.as_ref())
            .map_err(|message| RunError { message })?;
        let k_vecs: Vec<_> = samples.iter().map(|sample| sample.k_vector).collect();
        let mut k_flat = Vec::with_capacity(3 * k_vecs.len());
        for k in &k_vecs {
            k_flat.extend_from_slice(k);
        }

        let two_pi = 2.0 * std::f64::consts::PI;
        let (target_kind, target_omega, omega_min, omega_max) = match &plan.target {
            EigenTargetIR::Lowest => (0u32, 0.0, 0.0, 0.0),
            EigenTargetIR::Nearest { frequency_hz } => (1u32, two_pi * *frequency_hz, 0.0, 0.0),
            EigenTargetIR::FrequencyWindow {
                frequency_min_hz,
                frequency_max_hz,
            } => (
                2u32,
                two_pi * 0.5 * (*frequency_min_hz + *frequency_max_hz),
                two_pi * *frequency_min_hz,
                two_pi * *frequency_max_hz,
            ),
        };

        let req_count = plan.count.max(1);
        let desc = ffi::fullmag_fdm_floquet_1d_ext_desc_v1 {
            abi_version: ffi::FULLMAG_FDM_FLOQUET_1D_EXT_ABI_V1,
            struct_size: std::mem::size_of::<ffi::fullmag_fdm_floquet_1d_ext_desc_v1>() as u32,
            nz: nz_m,
            use_gpu: if use_gpu { 1u32 } else { 0u32 },
            include_demag: if plan.operator.include_demag && plan.fdm_base.enable_demag {
                1u32
            } else {
                0u32
            },
            include_exchange: if plan.fdm_base.enable_exchange {
                1u32
            } else {
                0u32
            },
            include_mechanics: 1u32,
            periodic_z: if periodic_z { 1u32 } else { 0u32 },
            bc_z_minus,
            bc_z_plus,
            target_kind,
            requested_mode_count: req_count,
            k_point_count: k_vecs.len() as u32,
            include_k_rot_uu: 1u32,
            dx_m: elasto.mech_cell_m[0],
            dy_m: elasto.mech_cell_m[1],
            dz_m: elasto.mech_cell_m[2],
            gamma0_m_a_s: plan.fdm_base.gyromagnetic_ratio,
            lk_impedance_z_minus: lk_z_minus,
            lk_impedance_z_plus: lk_z_plus,
            target_omega_rad_s: target_omega,
            omega_min_rad_s: omega_min,
            omega_max_rad_s: omega_max,
            modal_residual_tol: 1.0e-8,
            layers: layers.as_ptr(),
            k_vectors_rad_per_m: k_flat.as_ptr(),
        };

        let total_slots = k_vecs.len() * (req_count as usize);
        let max_nq_est = 2usize * (nz_m as usize);
        let max_nu_est = 3usize * (nz_m as usize) + 1usize;
        let mode_stride = 2usize * (max_nq_est + max_nu_est);
        let mut out_w_re = vec![0.0_f64; total_slots];
        let mut out_w_im = vec![0.0_f64; total_slots];
        let mut out_chi = vec![0.0_f64; total_slots];
        let mut out_eq = vec![0.0_f64; total_slots];
        let mut out_eu = vec![0.0_f64; total_slots];
        let mut out_ev = vec![0.0_f64; total_slots];
        let mut out_res = vec![0.0_f64; total_slots];
        let mut out_bid = vec![0u32; total_slots];
        let mut out_nf = vec![0u32; k_vecs.len()];
        let mut out_modes_qu = vec![0.0_f64; total_slots * mode_stride];

        let mut res = ffi::fullmag_fdm_floquet_1d_ext_result_v1 {
            abi_version: ffi::FULLMAG_FDM_FLOQUET_1D_EXT_ABI_V1,
            struct_size: std::mem::size_of::<ffi::fullmag_fdm_floquet_1d_ext_result_v1>() as u32,
            capacity_modes_per_k: req_count,
            mode_stride_doubles: mode_stride as u32,
            out_omega_re_rad_s: out_w_re.as_mut_ptr(),
            out_omega_im_rad_s: out_w_im.as_mut_ptr(),
            out_chi_ph: out_chi.as_mut_ptr(),
            out_eps_q: out_eq.as_mut_ptr(),
            out_eps_u: out_eu.as_mut_ptr(),
            out_eps_v: out_ev.as_mut_ptr(),
            out_max_block_residual: out_res.as_mut_ptr(),
            out_branch_id: out_bid.as_mut_ptr(),
            out_modes_found_per_k: out_nf.as_mut_ptr(),
            out_modes_q_u_re_im: out_modes_qu.as_mut_ptr(),
            out_used_gpu: 0,
            out_n_q_dof: 0,
            out_n_u_dof: 0,
            out_total_modes_found: 0,
            out_raw_si_scale_ratio: 0.0,
            out_scaled_scale_ratio: 0.0,
        };

        let mut floquet_ifaces: Vec<ffi::fullmag_fdm_schoenberg_interface_v1> = Vec::new();
        let mut floquet_z_indices: Vec<u32> = Vec::new();
        for iface in &elasto.mechanical_interfaces {
            if iface.fdm_axis != Some(2) {
                return Err(RunError {
                    message: format!(
                        "schoenberg_floquet_1d_requires_z_interface: Schoenberg interface '{}' has \
                         fdm_axis={:?}; 1D Floquet layered spectral solver requires a z-normal planar \
                         interface between adjacent z-layers",
                        iface.id, iface.fdm_axis
                    ),
                });
            }
            for iz in 0..layer_mat_ids.len().saturating_sub(1) {
                let m0 = layer_mat_ids[iz];
                let m1 = layer_mat_ids[iz + 1];
                if (m0 == iface.material_id_a && m1 == iface.material_id_b)
                    || (m0 == iface.material_id_b && m1 == iface.material_id_a)
                {
                    floquet_ifaces.push(ffi::fullmag_fdm_schoenberg_interface_v1 {
                        material_id_a: u32::from(iface.material_id_a),
                        material_id_b: u32::from(iface.material_id_b),
                        axis: 2,
                        reserved0: 0,
                        normal_lab: iface.normal_lab,
                        tangent1_lab: iface.tangent1_lab,
                        tangent2_lab: iface.tangent2_lab,
                        k_principal_pa_per_m: iface.k_principal_pa_per_m,
                        d_principal_pa_s_per_m: if mech_damp_include {
                            iface.d_principal_pa_s_per_m
                        } else {
                            [0.0; 3]
                        },
                        k_lab_upper6_pa_per_m: iface.k_lab_upper6_pa_per_m,
                        d_lab_upper6_pa_s_per_m: if mech_damp_include {
                            iface.d_lab_upper6_pa_s_per_m
                        } else {
                            [0.0; 6]
                        },
                    });
                    floquet_z_indices.push(iz as u32);
                }
            }
        }

        let mut err_buf = vec![0u8; 4096];
        let any_floquet_v21 = layer_include_barnett.iter().any(|&v| v != 0)
            || layer_include_shape.iter().any(|&v| v != 0);
        let any_floquet_v22 = !floquet_ifaces.is_empty();
        let rc = if elasto.has_piezoelectricity {
            if any_floquet_v21 || any_floquet_v22 {
                return Err(RunError {
                    message: "UnsupportedCapability(\"fdm_floquet_1d_piezo_v21_v22_combined_unsupported\"): combined piezoelectricity + Barnett/shape-rotation/Schoenberg-interfaces in 1D Floquet eigenmodes is not supported in v1".to_string(),
                });
            }
            let mut elec_bc_z_minus: u32 = ffi::FULLMAG_FDM_ELECTRIC_BC_OPEN_CIRCUIT;
            let mut elec_bc_z_plus: u32 = ffi::FULLMAG_FDM_ELECTRIC_BC_OPEN_CIRCUIT;
            for bc_plan in &elasto.electric_bcs {
                let flags = surface_face_flags(&bc_plan.surface)?;
                let code = match &bc_plan.bc {
                    ElectricBoundaryConditionIR::OpenCircuit { .. } => {
                        ffi::FULLMAG_FDM_ELECTRIC_BC_OPEN_CIRCUIT
                    }
                    ElectricBoundaryConditionIR::Grounded { .. }
                    | ElectricBoundaryConditionIR::DirichletPotential { .. }
                    | ElectricBoundaryConditionIR::IdtVoltageDrive { .. }
                    | ElectricBoundaryConditionIR::FloatingElectrode { .. } => {
                        ffi::FULLMAG_FDM_ELECTRIC_BC_GROUNDED
                    }
                };
                if flags[4] {
                    elec_bc_z_minus = code;
                }
                if flags[5] {
                    elec_bc_z_plus = code;
                }
            }
            let piezo_desc = ffi::fullmag_fdm_floquet_1d_piezo_desc_v1 {
                abi_version: ffi::FULLMAG_FDM_PIEZOELECTRIC_ABI_V1,
                struct_size: std::mem::size_of::<ffi::fullmag_fdm_floquet_1d_piezo_desc_v1>()
                    as u32,
                layer_count: piezo_layers.len() as u32,
                electric_bc_z_minus: elec_bc_z_minus,
                electric_bc_z_plus: elec_bc_z_plus,
                reserved0: 0u32,
                layers: piezo_layers.as_ptr(),
            };
            unsafe {
                ffi::fullmag_fdm_solve_floquet_1d_piezo_v1(
                    &desc,
                    &piezo_desc,
                    &mut res,
                    err_buf.as_mut_ptr() as *mut std::os::raw::c_char,
                    err_buf.len() as u64,
                )
            }
        } else if any_floquet_v22 {
            let v21 = ffi::fullmag_fdm_spectral_v21_physics_desc_v1 {
                abi_version: ffi::FULLMAG_FDM_ELASTODYNAMICS_V21_PHYSICS_ABI_V1,
                struct_size: std::mem::size_of::<ffi::fullmag_fdm_spectral_v21_physics_desc_v1>()
                    as u32,
                entry_count: nz_m,
                reserved0: 0,
                include_barnett_gyromagnetic: layer_include_barnett.as_ptr(),
                include_shape_rotation: layer_include_shape.as_ptr(),
                shape_normal_xyz: layer_shape_normal_xyz.as_ptr(),
            };
            let v22 = ffi::fullmag_fdm_spectral_v22_interfaces_desc_v1 {
                abi_version: ffi::FULLMAG_FDM_ELASTODYNAMICS_V22_ABI_V1,
                struct_size: std::mem::size_of::<ffi::fullmag_fdm_spectral_v22_interfaces_desc_v1>()
                    as u32,
                interface_count: floquet_ifaces.len() as u32,
                reserved0: 0,
                interfaces: floquet_ifaces.as_ptr(),
                floquet_layer_z_index: floquet_z_indices.as_ptr(),
            };
            unsafe {
                ffi::fullmag_fdm_solve_floquet_1d_v22_v1(
                    &desc,
                    if any_floquet_v21 {
                        &v21
                    } else {
                        std::ptr::null()
                    },
                    &v22,
                    &mut res,
                    err_buf.as_mut_ptr() as *mut std::os::raw::c_char,
                    err_buf.len() as u64,
                )
            }
        } else if any_floquet_v21 {
            let v21 = ffi::fullmag_fdm_spectral_v21_physics_desc_v1 {
                abi_version: ffi::FULLMAG_FDM_ELASTODYNAMICS_V21_PHYSICS_ABI_V1,
                struct_size: std::mem::size_of::<ffi::fullmag_fdm_spectral_v21_physics_desc_v1>()
                    as u32,
                entry_count: nz_m,
                reserved0: 0,
                include_barnett_gyromagnetic: layer_include_barnett.as_ptr(),
                include_shape_rotation: layer_include_shape.as_ptr(),
                shape_normal_xyz: layer_shape_normal_xyz.as_ptr(),
            };
            unsafe {
                ffi::fullmag_fdm_solve_floquet_1d_v21_v1(
                    &desc,
                    &v21,
                    &mut res,
                    err_buf.as_mut_ptr() as *mut std::os::raw::c_char,
                    err_buf.len() as u64,
                )
            }
        } else {
            unsafe {
                ffi::fullmag_fdm_solve_floquet_1d_ext_v1(
                    &desc,
                    &mut res,
                    err_buf.as_mut_ptr() as *mut std::os::raw::c_char,
                    err_buf.len() as u64,
                )
            }
        };
        if rc != ffi::FULLMAG_FDM_OK {
            let msg = c_error_buf_to_string(&err_buf);
            return Err(RunError {
                message: format!(
                    "fullmag_fdm_solve_floquet_1d_ext_v1 failed (rc={rc}): {msg}"
                ),
            });
        }
        if use_gpu && res.out_used_gpu == 0 {
            return Err(RunError {
                message: "FDM GPU Floquet solver unexpectedly did not execute on GPU".to_string(),
            });
        }

        let engine_id = if use_gpu {
            "fdm_cuda"
        } else {
            "fdm_cpu_native_hpc"
        };
        let solver_model = if use_gpu {
            "fdm_virieux_floquet_1d_gpu_cusolver_xgeev"
        } else {
            "fdm_virieux_floquet_1d_cpu_mkl_zgeev"
        };

        let mut all_modes = Vec::new();
        let mut samples_json = Vec::with_capacity(k_vecs.len());
        let mut dispersion_csv = String::from(
            "sample_index,kx_rad_per_m,ky_rad_per_m,kz_rad_per_m,mode_index,branch_id,frequency_hz,omega_re_rad_s,omega_im_rad_s,mode_hybridization_index,max_block_residual\n",
        );
        let mut aux_artifacts = Vec::new();
        let mut mode_metadata_paths = Vec::new();

        let field_selection = if outputs.iter().any(|output| matches!(output, fullmag_ir::OutputIR::EigenMode { .. })) {
            use crate::eigen::output_selection::{select_coupled_mode_fields, SampleModeId};
            let mut ids = Vec::new();
            for (ki, &found) in out_nf.iter().enumerate() {
                if found > req_count {
                    return Err(RunError { message: "FDM native mode count exceeds output capacity".into() });
                }
                for mi in 0..found as usize {
                    ids.push((SampleModeId::new(ki, mi), out_bid[ki * req_count as usize + mi] as usize));
                }
            }
            Some(select_coupled_mode_fields(&samples, outputs, &ids)
                .map_err(|err| RunError { message: err.to_string() })?)
        } else {
            None
        };
        let layer_m0: Vec<_> = layers.iter().map(|layer| layer.m0).collect();
        let magnetic_layers: Vec<_> = layers.iter().enumerate().filter_map(|(index, layer)| {
            (layer.is_ferromagnet != 0 && layer.ms_a_m > 0.0).then_some(index)
        }).collect();
        let mode_grid = crate::eigen::coupled_modes::FdmModeGrid {
            origin_m: elasto.mech_origin_m,
            cell_m: elasto.mech_cell_m,
            m0: &layer_m0,
            magnetic_layers: &magnetic_layers,
            periodic_z,
            fixed_bottom: matches!(bc_z_minus, 1 | 2),
            fixed_top: matches!(bc_z_plus, 1 | 2),
        };
        let actual_nq = res.out_n_q_dof as usize;
        let actual_nu = res.out_n_u_dof as usize;
        let nz_u = nz_m as usize;
        for (ki, kvec) in k_vecs.iter().enumerate() {
            let nf = out_nf[ki] as usize;
            let mut sample_modes = Vec::with_capacity(nf);
            for mi in 0..nf {
                let slot = ki * (req_count as usize) + mi;
                let w_re = out_w_re[slot];
                let w_im = out_w_im[slot];
                let freq_hz = w_re / two_pi;
                let chi_ph = out_chi[slot].clamp(0.0, 1.0);
                let max_res = out_res[slot];
                let b_id = out_bid[slot];
                let (pol_x, pol_y, pol_z) = if actual_nu > 0 && mode_stride >= 2 * (actual_nq + actual_nu) {
                    let base = slot * mode_stride + 2 * actual_nq;
                    let mut ex = 0.0_f64;
                    let mut ey = 0.0_f64;
                    let mut ez = 0.0_f64;
                    let nx_end = nz_u.min(actual_nu);
                    let ny_end = (2 * nz_u).min(actual_nu);
                    for i in 0..nx_end {
                        let re = out_modes_qu[base + 2 * i];
                        let im = out_modes_qu[base + 2 * i + 1];
                        ex += re * re + im * im;
                    }
                    for i in nx_end..ny_end {
                        let re = out_modes_qu[base + 2 * i];
                        let im = out_modes_qu[base + 2 * i + 1];
                        ey += re * re + im * im;
                    }
                    for i in ny_end..actual_nu {
                        let re = out_modes_qu[base + 2 * i];
                        let im = out_modes_qu[base + 2 * i + 1];
                        ez += re * re + im * im;
                    }
                    let etot = ex + ey + ez;
                    if etot > 0.0 {
                        (ex / etot, ey / etot, ez / etot)
                    } else {
                        (0.0, 0.0, 0.0)
                    }
                } else {
                    (0.0, 0.0, 0.0)
                };
                let mut mode_obj = serde_json::json!({
                    "sample_index": ki,
                    "sample_label": samples[ki].label,
                    "raw_mode_index": mi,
                    "mode_index": mi,
                    "branch_id": b_id,
                    "k_rad_per_m": kvec,
                    "frequency_hz": freq_hz,
                    "omega_re_rad_s": w_re,
                    "omega_im_rad_s": w_im,
                    "damping_rate_rad_s": w_im,
                    "mode_hybridization_index": chi_ph,
                    "chi_ph": chi_ph,
                    "eps_q": out_eq[slot],
                    "eps_u": out_eu[slot],
                    "eps_v": out_ev[slot],
                    "max_block_residual": max_res,
                    "coupled_mechanics": true,
                    "polarization_fractions": {
                        "ux": pol_x,
                        "uy": pol_y,
                        "uz": pol_z,
                    },
                });
                dispersion_csv.push_str(&format!(
                    "{ki},{:.15e},{:.15e},{:.15e},{mi},{b_id},{:.15e},{:.15e},{:.15e},{:.12e},{:.12e}\n",
                    kvec[0], kvec[1], kvec[2], freq_hz, w_re, w_im, chi_ph, max_res
                ));
                let mode_rel_path = format!("eigen/modes/sample_{ki:04}/mode_{mi:04}.json");
                let save_field = field_selection.as_ref().is_some_and(|selection| selection.contains_field_mode(ki, mi));
                if save_field {
                    let payload = &out_modes_qu[slot * mode_stride..(slot + 1) * mode_stride];
                    crate::eigen::coupled_modes::write_fdm_mode(
                        &mut aux_artifacts, &mut mode_obj, ki, mi, &mode_grid, *kvec,
                        actual_nq, actual_nu, payload,
                    )?;
                    mode_obj["mode_artifact_path"] = serde_json::json!(&mode_rel_path);
                }
                if field_selection.is_none() || save_field {
                    mode_metadata_paths.push(mode_rel_path.clone());
                    aux_artifacts.push(AuxiliaryArtifact {
                        relative_path: mode_rel_path,
                        bytes: serde_json::to_vec_pretty(&mode_obj).map_err(|err| RunError {
                            message: format!("Failed to serialize coupled mode metadata: {err}"),
                        })?,
                    });
                }
                if ki == 0 {
                    all_modes.push(mode_obj.clone());
                }
                sample_modes.push(mode_obj);
            }
            samples_json.push(serde_json::json!({
                "sample_index": ki,
                "sample_label": samples[ki].label,
                "k_rad_per_m": kvec,
                "modes": sample_modes,
            }));
        }

        let spectrum_v2 = serde_json::json!({
            "schema_version": "eigen_spectrum.v2",
            "equilibrium_mechanics": equilibrium_provenance,
            "backend_engine_id": engine_id,
            "solver_model": solver_model,
            "used_gpu": res.out_used_gpu != 0,
            "coupled_mechanics": true,
            "congruently_scaled": true,
            "raw_si_scale_ratio": res.out_raw_si_scale_ratio,
            "scaled_scale_ratio": res.out_scaled_scale_ratio,
            "mode_count": all_modes.len(),
            "modes": all_modes,
            "samples": samples_json,
        });
        let solver_diag = serde_json::json!({
            "schema_version": "eigen_solver_diagnostics.v1",
            "status": "ready",
            "backend_engine_id": engine_id,
            "solver_model": solver_model,
            "used_gpu": res.out_used_gpu != 0,
            "coupled_mechanics": true,
            "n_q_dof": res.out_n_q_dof,
            "n_u_dof": res.out_n_u_dof,
            "mode_count_found": res.out_total_modes_found,
        });
        let manifest = serde_json::json!({
            "schema_version": "frequency_domain_manifest.v1",
            "equilibrium_mechanics": equilibrium_provenance,
            "solve_kind": "fdm_coupled_floquet_1d_modal_eigen",
            "backend_engine_id": engine_id,
            "solver_model": solver_model,
            "artifacts": {
                "spectrum_v2_path": "eigen/spectrum.v2.json",
                "dispersion_csv_path": "eigen/dispersion.csv",
                "solver_diagnostics_path": "eigen/diagnostics/solver.v1.json",
                "mode_metadata_paths": mode_metadata_paths,
            }
        });

        let spectrum_bytes = serde_json::to_vec_pretty(&spectrum_v2).map_err(|err| RunError {
            message: format!("Failed to serialize FDM coupled eigen spectrum: {err}"),
        })?;
        aux_artifacts.push(AuxiliaryArtifact {
            relative_path: "eigen/spectrum.v2.json".to_string(),
            bytes: spectrum_bytes.clone(),
        });
        aux_artifacts.push(AuxiliaryArtifact {
            relative_path: "eigen/spectrum.json".to_string(),
            bytes: spectrum_bytes,
        });
        aux_artifacts.push(AuxiliaryArtifact {
            relative_path: "eigen/dispersion.csv".to_string(),
            bytes: dispersion_csv.into_bytes(),
        });
        aux_artifacts.push(AuxiliaryArtifact {
            relative_path: "eigen/diagnostics/solver.v1.json".to_string(),
            bytes: serde_json::to_vec_pretty(&solver_diag).unwrap_or_default(),
        });
        aux_artifacts.push(AuxiliaryArtifact {
            relative_path: "frequency_domain/manifest.v1.json".to_string(),
            bytes: serde_json::to_vec_pretty(&manifest).unwrap_or_default(),
        });

        Ok(ExecutedRun {
            result: RunResult {
                status: RunStatus::Completed,
                steps: vec![StepStats {
                    step: res.out_total_modes_found as u64,
                    time: 0.0,
                    dt: 0.0,
                    ..StepStats::default()
                }],
                final_magnetization: plan.fdm_base.initial_magnetization.clone(),
                completion: Some(crate::relaxation::resolve_stage_completion(
                    RunStatus::Completed,
                    None,
                    crate::relaxation::RelaxationCompletionMetrics::default(),
                )),
            },
            initial_magnetization: plan.fdm_base.initial_magnetization.clone(),
            field_snapshots: Vec::new(),
            field_snapshot_count: 0,
            auxiliary_artifacts: aux_artifacts,
            provenance: ExecutionProvenance {
                execution_engine: engine_id.to_string(),
                precision: "double".to_string(),
                uses_cuda_kernels: use_gpu.then_some(true),
                resolved_linear_solver: Some(solver_model.to_string()),
                demag_operator_kind: (plan.operator.include_demag && plan.fdm_base.enable_demag)
                    .then(|| "fdm_floquet_1d_exact_layer_demag".to_string()),
                piezoelectric_telemetry: elasto.has_piezoelectricity.then(|| {
                    let max_res_eigen = out_res
                        .iter()
                        .copied()
                        .filter(|v| v.is_finite())
                        .fold(0.0_f64, f64::max);
                    crate::fdm::cpu::elastodynamics_driver::build_fdm_piezo_telemetry(
                        elasto,
                        0.0,
                        0.0,
                        max_res_eigen,
                        0.0,
                    )
                }).flatten(),
                ..ExecutionProvenance::default()
            },
        })
    }
}

/// Execute coupled FDM 3D Virieux Harmonic Balance `FrequencyResponse` on FDM CPU
/// (`oneMKL PARDISO mtype=13`) or FDM GPU (complex `cuDSS` `CUDSS_C_64F`) with SI residual certification.
pub(crate) fn execute_fdm_coupled_frequency_response(
    plan: &FdmFrequencyResponsePlanIR,
    use_gpu: bool,
    outputs: &[fullmag_ir::OutputIR],
    output_dir: &Path,
) -> Result<ExecutedRun, RunError> {
    crate::frequency_response::validate_coupled_driven_outputs(outputs, plan.is_elastic_only(), true)?;
    validate_fdm_frequency_response_execution_support(plan)?;
    let elasto_orig = plan
        .elastodynamics
        .as_ref()
        .expect("validated elastodynamics");

    let [nx_m, ny_m, nz_m] = elasto_orig.mech_grid.cells;
    let mech_cells = (nx_m as usize) * (ny_m as usize) * (nz_m as usize);
    let (u0, equilibrium_provenance) = if let Some(eq) = &plan.equilibrium_mechanics {
        crate::mechanical_equilibrium::verify_consumer(eq, &plan.fdm_base.initial_magnetization, || {
            crate::mechanical_equilibrium::fdm_domain(&plan.fdm_base, elasto_orig)
        })?;
        let (values, provenance) = load_and_validate_fdm_equilibrium_u0(eq, mech_cells, "frequency_response")?;
        (values, Some(provenance))
    } else if plan.is_elastic_only() {
        (vec![0.0_f64; 3 * mech_cells], None)
    } else {
        return Err(RunError { message: "InvalidEquilibriumMechanicalState: missing equilibrium_mechanics for coupled frequency_response".into() });
    };

    let k_vecs = expand_k_sampling(plan.k_sampling.as_ref());
    if k_vecs.len() > 1 {
        return Err(RunError {
            message: format!(
                "Coupled FDM 3D frequency_response supports a single k-vector per sweep \
                 (got {} k-points in k_sampling)",
                k_vecs.len()
            ),
        });
    }
    if k_vecs[0]
        .iter()
        .any(|v| !v.is_finite() || v.abs() > 1.0e-12)
    {
        return Err(RunError {
            message: format!(
                "UnsupportedCapability(\"fdm_harmonic_balance_nonzero_k_unsupported\"): \
                 coupled FDM 3D harmonic balance currently requires k = [0, 0, 0] \
                 (got k = {:?}; use 1D-in-z Floquet eigenmodes for nonzero Bloch wavevectors)",
                k_vecs[0]
            ),
        });
    }
    let include_demag = plan.operator.include_demag && plan.fdm_base.enable_demag;
    let has_any_pbc = plan
        .fdm_base
        .periodicity
        .as_ref()
        .is_some_and(|p| p.is_periodic(0) || p.is_periodic(1) || p.is_periodic(2));
    if include_demag && has_any_pbc {
        return Err(RunError {
            message: "UnsupportedCapability(\"fdm_harmonic_balance_periodic_demag_unsupported\"): \
                      coupled FDM 3D Newell demagnetization does not support periodic boundary conditions"
                .to_string(),
        });
    }

    /* Validate acoustic drives: only HarmonicSurfaceTraction is allowed in harmonic balance */
    let active_drives = if !plan.acoustic_drives.is_empty() {
        &plan.acoustic_drives
    } else {
        &elasto_orig.acoustic_drives
    };
    for d in active_drives {
        if !matches!(d.drive, AcousticDriveIR::HarmonicSurfaceTraction { .. }) {
            return Err(RunError {
                message: format!(
                    "UnsupportedCapability(\"fdm_harmonic_balance_transient_drive_unsupported\"): \
                     coupled FDM frequency_response only supports HarmonicSurfaceTraction drives \
                     (got drive '{}')",
                    d.drive_id
                ),
            });
        }
    }

    let mag_damp_include = matches!(plan.damping_policy, EigenDampingPolicyIR::Include);
    let mech_damp_include = matches!(
        plan.mechanical_damping_policy.unwrap_or(plan.damping_policy),
        EigenDampingPolicyIR::Include
    );

    #[cfg(not(any(feature = "cuda", feature = "fdm-native-cpu")))]
    {
        let _ = (
            u0,
            k_vecs,
            include_demag,
            mag_damp_include,
            mech_damp_include,
            use_gpu,
            outputs,
            output_dir,
        );
        return Err(RunError {
            message: "Coupled FDM frequency_response requires native libfullmag_fdm build"
                .to_string(),
        });
    }

    #[cfg(any(feature = "cuda", feature = "fdm-native-cpu"))]
    {
        use fullmag_fdm_sys as ffi;

        /* Clone elastodynamics plan with synchronized drives & independent mechanical damping policy.
         * Also zero delta_kc1_ms_j_m3 on the cloned elastodynamics plan because fdm_base.material
         * already has delta_kc1_ms incorporated by the planner (fdm.rs:5966). */
        let mut elasto_eff = elasto_orig.clone();
        if !plan.acoustic_drives.is_empty() {
            elasto_eff.acoustic_drives = plan.acoustic_drives.clone();
        }
        elasto_eff.mode = fullmag_ir::FdmMechanicalModeIR::Quasistatic;
        for m in &mut elasto_eff.materials_voigt_lab {
            if !mech_damp_include {
                m.damping = MechanicalDampingIR::None;
            }
            m.delta_kc1_ms_j_m3 = 0.0;
        }
        if !mech_damp_include {
            elasto_eff.absorbing_layers.clear();
        }

        let [nx_f, ny_f, nz_f] = plan.fdm_base.grid.cells;
        let [ox, oy, oz] = elasto_eff.mag_subgrid_offset;

        /* Build per-mech-cell magnetic equilibrium arrays (zero outside magnetic subgrid!) */
        let mut m0_mech = vec![0.0_f64; 3 * mech_cells];
        let mut ms_mech = vec![0.0_f64; mech_cells];
        let mut aex_mech = vec![0.0_f64; mech_cells];
        let mut alpha_mech = vec![0.0_f64; mech_cells];
        let mut ku1_mech = vec![0.0_f64; mech_cells];
        let mut ku2_mech = vec![0.0_f64; mech_cells];
        let mut anis_u_mech = vec![0.0_f64; 3 * mech_cells];
        let mut kc1_mech = vec![0.0_f64; mech_cells];
        let mut kc2_mech = vec![0.0_f64; mech_cells];
        let mut kc3_mech = vec![0.0_f64; mech_cells];
        let mut c1_mech = vec![0.0_f64; 3 * mech_cells];
        let mut c2_mech = vec![0.0_f64; 3 * mech_cells];
        let mut c3_mech = vec![0.0_f64; 3 * mech_cells];

        let anis_u_def = plan
            .fdm_base
            .material
            .anisotropy_axis
            .unwrap_or([0.0, 0.0, 1.0]);
        let (cub_c1, cub_c2, cub_c3) = resolve_cubic_axes(
            plan.fdm_base.material.cubic_anisotropy_axis1,
            plan.fdm_base.material.cubic_anisotropy_axis2,
        );
        for c in 0..mech_cells {
            m0_mech[3 * c + 2] = 1.0;
            anis_u_mech[3 * c..3 * c + 3].copy_from_slice(&anis_u_def);
            c1_mech[3 * c..3 * c + 3].copy_from_slice(&cub_c1);
            c2_mech[3 * c..3 * c + 3].copy_from_slice(&cub_c2);
            c3_mech[3 * c..3 * c + 3].copy_from_slice(&cub_c3);
        }

        let h_ext = plan.fdm_base.external_field.unwrap_or([0.0, 0.0, 0.0]);
        let mut h_ext_mech: Option<Vec<f64>> = plan.fdm_base.static_external_field_xyz.as_ref().map(|_| {
            let mut v = vec![0.0_f64; 3 * mech_cells];
            for c in 0..mech_cells {
                v[3 * c..3 * c + 3].copy_from_slice(&h_ext);
            }
            v
        });

        if !plan.is_elastic_only() {
        for iz_f in 0..nz_f {
            for iy_f in 0..ny_f {
                for ix_f in 0..nx_f {
                    let ix_m = ox + ix_f;
                    let iy_m = oy + iy_f;
                    let iz_m = oz + iz_f;
                    if ix_m >= nx_m || iy_m >= ny_m || iz_m >= nz_m {
                        continue;
                    }
                    let c_f = ((iz_f * ny_f + iy_f) * nx_f + ix_f) as usize;
                    let c_m = ((iz_m * ny_m + iy_m) * nx_m + ix_m) as usize;
                    let active = plan
                        .fdm_base
                        .active_mask
                        .as_ref()
                        .map(|mask| mask.get(c_f).copied().unwrap_or(false))
                        .unwrap_or(true);
                    if !active {
                        continue;
                    }
                    let ms = plan
                        .fdm_base
                        .material
                        .ms_field
                        .as_ref()
                        .and_then(|f| f.get(c_f).copied())
                        .unwrap_or(plan.fdm_base.material.saturation_magnetisation);
                    if ms <= 0.0 {
                        continue;
                    }
                    let m0 = plan
                        .fdm_base
                        .initial_magnetization
                        .get(c_f)
                        .copied()
                        .unwrap_or([0.0, 0.0, 1.0]);
                    m0_mech[3 * c_m..3 * c_m + 3].copy_from_slice(&m0);
                    ms_mech[c_m] = ms;
                    aex_mech[c_m] = plan
                        .fdm_base
                        .material
                        .a_field
                        .as_ref()
                        .and_then(|f| f.get(c_f).copied())
                        .unwrap_or(plan.fdm_base.material.exchange_stiffness);
                    alpha_mech[c_m] = if mag_damp_include {
                        plan.fdm_base
                            .material
                            .alpha_field
                            .as_ref()
                            .and_then(|f| f.get(c_f).copied())
                            .unwrap_or(plan.fdm_base.material.damping)
                    } else {
                        0.0
                    };
                    if let (Some(dst), Some(sf)) = (
                        h_ext_mech.as_mut(),
                        plan.fdm_base.static_external_field_xyz.as_ref(),
                    ) {
                        if let Some(dh) = sf.get(c_f) {
                            dst[3 * c_m] += dh[0];
                            dst[3 * c_m + 1] += dh[1];
                            dst[3 * c_m + 2] += dh[2];
                        }
                    }
                    ku1_mech[c_m] = plan
                        .fdm_base
                        .material
                        .ku1_field
                        .as_ref()
                        .and_then(|f| f.get(c_f).copied())
                        .unwrap_or(plan.fdm_base.material.uniaxial_anisotropy_ku1.unwrap_or(0.0));
                    ku2_mech[c_m] = plan
                        .fdm_base
                        .material
                        .ku2_field
                        .as_ref()
                        .and_then(|f| f.get(c_f).copied())
                        .unwrap_or(plan.fdm_base.material.uniaxial_anisotropy_ku2.unwrap_or(0.0));
                    kc1_mech[c_m] = plan.fdm_base.material.cubic_anisotropy_kc1.unwrap_or(0.0);
                    kc2_mech[c_m] = plan.fdm_base.material.cubic_anisotropy_kc2.unwrap_or(0.0);
                    kc3_mech[c_m] = plan.fdm_base.material.cubic_anisotropy_kc3.unwrap_or(0.0);
                }
            }
        }
        }

        if matches!(
            plan.excitation.spatial_profile.as_ref(),
            Some(profile) if !matches!(profile, fullmag_ir::SpatialRfProfileIR::Uniform)
        ) {
            return Err(RunError {
                message: "FDM 3D harmonic balance currently supports only uniform RF excitation (excitation.spatial_profile must be omitted or uniform); fallback=none"
                    .to_string(),
            });
        }
        let phase_c = plan.excitation.phase_rad.cos();
        let phase_s = plan.excitation.phase_rad.sin();
        let h_rf_re = [
            plan.excitation.field_au_per_m[0] * phase_c,
            plan.excitation.field_au_per_m[1] * phase_c,
            plan.excitation.field_au_per_m[2] * phase_c,
        ];
        let h_rf_im = [
            plan.excitation.field_au_per_m[0] * phase_s,
            plan.excitation.field_au_per_m[1] * phase_s,
            plan.excitation.field_au_per_m[2] * phase_s,
        ];
        let freqs = &plan.frequencies_hz.values_hz;
        let nf = freqs.len();

        let field_stride = mech_cells.checked_mul(6).ok_or_else(|| RunError {
            message: "FDM complex field size exceeds the address space".into(),
        })?;
        let field_len = nf.checked_mul(field_stride).ok_or_else(|| RunError {
            message: "FDM frequency sweep field size exceeds the address space".into(),
        })?;
        let write_u = crate::frequency_response::requests_displacement_field(outputs, plan.is_elastic_only());
        let requested = |target| outputs.iter().any(|output| matches!(output,
            fullmag_ir::OutputIR::FrequencyResponseOutput { observable } if *observable == target));
        let write_strain = requested(fullmag_ir::ResponseObservableIR::StrainComplex);
        let write_stress = requested(fullmag_ir::ResponseObservableIR::StressComplex);
        let tensor_len = if write_strain || write_stress {
            field_len.checked_mul(2).filter(|n| *n <= isize::MAX as usize / std::mem::size_of::<f64>())
                .ok_or_else(|| RunError { message: "FDM frequency sweep tensor fields exceed the address space".into() })?
        } else { 0 };
        let mut out_strain = write_strain.then(|| vec![0.0_f64; tensor_len]);
        let mut out_stress = write_stress.then(|| vec![0.0_f64; tensor_len]);
        let mut out_u = (write_u || plan.is_elastic_only()).then(|| vec![0.0_f64; field_len]);
        let has_piezo = elasto_eff.has_piezoelectricity;
        let phi_stride = mech_cells.checked_mul(2).ok_or_else(|| RunError {
            message: "FDM complex phi_e field size exceeds the address space".into(),
        })?;
        let phi_len = if has_piezo {
            nf.checked_mul(phi_stride).ok_or_else(|| RunError {
                message: "FDM frequency sweep phi_e field size exceeds the address space".into(),
            })?
        } else {
            0
        };
        let mut out_phi_e = has_piezo.then(|| vec![0.0_f64; phi_len]);
        let mut out_m_re_im = vec![0.0_f64; field_len];
        let mut out_mean_u = vec![0.0_f64; nf * 6];
        let mut out_disp_amp = vec![0.0_f64; nf];
        let mut out_p_abs = vec![0.0_f64; nf];
        let mut susceptibility = if crate::frequency_response::requests_coupled_susceptibility(outputs) {
            vec![[f64::NAN; 22]; nf]
        } else { Vec::new() };
        let mut out_eq = vec![0.0_f64; nf];
        let mut out_eu = vec![0.0_f64; nf];
        let mut out_max_res = vec![0.0_f64; nf];

        let (used_gpu_flag, cudss_npivots_total) =
            crate::fdm::cpu::native_hpc::with_elastodynamics_ffi_descs(
                &elasto_eff,
                Some(&plan.fdm_base),
                |mech_desc, mech_ext, _engine| {
                    let hb_desc = ffi::fullmag_fdm_harmonic_balance_3d_desc_v1 {
                        abi_version: ffi::FULLMAG_FDM_HARMONIC_BALANCE_3D_ABI_V1,
                        struct_size:
                            std::mem::size_of::<ffi::fullmag_fdm_harmonic_balance_3d_desc_v1>()
                                as u32,
                        mech_desc,
                        mech_ext,
                        use_gpu: if use_gpu { 1u32 } else { 0u32 },
                        include_demag: if include_demag { 1u32 } else { 0u32 },
                        include_exchange: if plan.fdm_base.enable_exchange {
                            1u32
                        } else {
                            0u32
                        },
                        include_mechanics: 1u32,
                        include_mag_damping: if mag_damp_include { 1u32 } else { 0u32 },
                        include_mech_damping: if mech_damp_include { 1u32 } else { 0u32 },
                        freq_count: nf as u32,
                        pad0: 0,
                        gamma0_m_a_s: plan.fdm_base.gyromagnetic_ratio,
                        k_vector_rad_per_m: k_vecs[0],
                        h_ext_a_m: h_ext,
                        h_rf_re_a_m: h_rf_re,
                        h_rf_im_a_m: h_rf_im,
                        m0_aos: m0_mech.as_ptr(),
                        u0_cell_aos: u0.as_ptr(),
                        ms_cell: ms_mech.as_ptr(),
                        aex_cell: aex_mech.as_ptr(),
                        alpha_cell: alpha_mech.as_ptr(),
                        h_ext_cell_aos: h_ext_mech
                            .as_ref()
                            .map_or(std::ptr::null(), |v| v.as_ptr()),
                        h_rf_cell_re_im: std::ptr::null(),
                        ku1_cell: ku1_mech.as_ptr(),
                        ku2_cell: ku2_mech.as_ptr(),
                        anis_u_cell_aos: anis_u_mech.as_ptr(),
                        kc1_cell: kc1_mech.as_ptr(),
                        kc2_cell: kc2_mech.as_ptr(),
                        kc3_cell: kc3_mech.as_ptr(),
                        cubic_c1_cell_aos: c1_mech.as_ptr(),
                        cubic_c2_cell_aos: c2_mech.as_ptr(),
                        cubic_c3_cell_aos: c3_mech.as_ptr(),
                        frequencies_hz: freqs.as_ptr(),
                    };

                    let extended_desc = ffi::fullmag_fdm_harmonic_balance_3d_desc_susceptibility_v1::with_output(hb_desc, &mut susceptibility);
                    let mut hb_res = ffi::fullmag_fdm_harmonic_balance_3d_result_v1 {
                        abi_version: ffi::FULLMAG_FDM_HARMONIC_BALANCE_3D_ABI_V1,
                        struct_size:
                            std::mem::size_of::<ffi::fullmag_fdm_harmonic_balance_3d_result_v1>()
                                as u32,
                        freq_count: nf as u32,
                        n_cells: mech_cells as u32,
                        out_m_complex_re_im: out_m_re_im.as_mut_ptr(),
                        out_q_complex_re_im: std::ptr::null_mut(),
                        out_mean_delta_u_re_im: out_mean_u.as_mut_ptr(),
                        out_disp_amplitude_m: out_disp_amp.as_mut_ptr(),
                        out_absorbed_power_w: out_p_abs.as_mut_ptr(),
                        out_eps_q: out_eq.as_mut_ptr(),
                        out_eps_u: out_eu.as_mut_ptr(),
                        out_max_block_residual: out_max_res.as_mut_ptr(),
                        out_cudss_npivots_total: 0,
                        out_used_gpu: 0,
                        out_n_q_dof: 0,
                        out_n_u_dof: 0,
                        out_n_ghost_dof: 0,
                    };

                    let hb_include_barnett: Vec<u8> = elasto_eff
                        .materials_voigt_lab
                        .iter()
                        .map(|m| {
                            u8::from(
                                m.is_ferromagnet
                                    && mag_damp_include
                                    && m.include_barnett_gyromagnetic,
                            )
                        })
                        .collect();
                    let hb_include_shape: Vec<u8> = elasto_eff
                        .materials_voigt_lab
                        .iter()
                        .map(|m| u8::from(m.is_ferromagnet && m.include_shape_rotation))
                        .collect();
                    let mut hb_shape_normal_xyz =
                        Vec::with_capacity(3 * elasto_eff.materials_voigt_lab.len());
                    for m in &elasto_eff.materials_voigt_lab {
                        hb_shape_normal_xyz.extend_from_slice(&m.shape_normal);
                    }
                    let hb_ifaces: Vec<ffi::fullmag_fdm_schoenberg_interface_v1> = elasto_eff
                        .mechanical_interfaces
                        .iter()
                        .map(|iface| ffi::fullmag_fdm_schoenberg_interface_v1 {
                            material_id_a: u32::from(iface.material_id_a),
                            material_id_b: u32::from(iface.material_id_b),
                            axis: u32::from(iface.fdm_axis.unwrap_or(2)),
                            reserved0: 0,
                            normal_lab: iface.normal_lab,
                            tangent1_lab: iface.tangent1_lab,
                            tangent2_lab: iface.tangent2_lab,
                            k_principal_pa_per_m: iface.k_principal_pa_per_m,
                            d_principal_pa_s_per_m: if mech_damp_include {
                                iface.d_principal_pa_s_per_m
                            } else {
                                [0.0; 3]
                            },
                            k_lab_upper6_pa_per_m: iface.k_lab_upper6_pa_per_m,
                            d_lab_upper6_pa_s_per_m: if mech_damp_include {
                                iface.d_lab_upper6_pa_s_per_m
                            } else {
                                [0.0; 6]
                            },
                        })
                        .collect();
                    let any_hb_v21 = hb_include_barnett.iter().any(|&v| v != 0)
                        || hb_include_shape.iter().any(|&v| v != 0);
                    let any_hb_v22 = !hb_ifaces.is_empty();

                    let mut err_buf = vec![0u8; 4096];
                    let rc = if has_piezo {
                        if any_hb_v21 || any_hb_v22 {
                            return Err(RunError {
                                message: "UnsupportedCapability(\"fdm_harmonic_balance_3d_piezo_v21_v22_combined_unsupported\"): combined piezoelectricity + Barnett/shape-rotation/Schoenberg-interfaces in 3D harmonic balance is not supported in v1".to_string(),
                            });
                        }
                        let packed_piezo =
                            crate::fdm::cpu::native_hpc::pack_piezo_ffi_desc(&elasto_eff)?;
                        let piezo_desc = packed_piezo.as_ffi();
                        unsafe {
                            ffi::fullmag_fdm_solve_harmonic_balance_3d_piezo_v1(
                                &extended_desc.base,
                                &piezo_desc,
                                &mut hb_res,
                                out_u.as_mut().map_or(std::ptr::null_mut(), |v| v.as_mut_ptr()),
                                out_u.as_ref().map_or(0, |v| v.len() as u64),
                                out_phi_e
                                    .as_mut()
                                    .map_or(std::ptr::null_mut(), |v| v.as_mut_ptr()),
                                out_phi_e.as_ref().map_or(0, |v| v.len() as u64),
                                out_strain.as_mut().map_or(std::ptr::null_mut(), |v| v.as_mut_ptr()),
                                out_stress.as_mut().map_or(std::ptr::null_mut(), |v| v.as_mut_ptr()),
                                tensor_len as u64,
                                err_buf.as_mut_ptr() as *mut std::os::raw::c_char,
                                err_buf.len() as u64,
                            )
                        }
                    } else if any_hb_v22 {
                        let v21 = ffi::fullmag_fdm_spectral_v21_physics_desc_v1 {
                            abi_version: ffi::FULLMAG_FDM_ELASTODYNAMICS_V21_PHYSICS_ABI_V1,
                            struct_size: std::mem::size_of::<
                                ffi::fullmag_fdm_spectral_v21_physics_desc_v1,
                            >() as u32,
                            entry_count: elasto_eff.materials_voigt_lab.len() as u32,
                            reserved0: 0,
                            include_barnett_gyromagnetic: if hb_include_barnett.is_empty() {
                                std::ptr::null()
                            } else {
                                hb_include_barnett.as_ptr()
                            },
                            include_shape_rotation: if hb_include_shape.is_empty() {
                                std::ptr::null()
                            } else {
                                hb_include_shape.as_ptr()
                            },
                            shape_normal_xyz: if hb_shape_normal_xyz.is_empty() {
                                std::ptr::null()
                            } else {
                                hb_shape_normal_xyz.as_ptr()
                            },
                        };
                        let v22 = ffi::fullmag_fdm_spectral_v22_interfaces_desc_v1 {
                            abi_version: ffi::FULLMAG_FDM_ELASTODYNAMICS_V22_ABI_V1,
                            struct_size: std::mem::size_of::<
                                ffi::fullmag_fdm_spectral_v22_interfaces_desc_v1,
                            >() as u32,
                            interface_count: hb_ifaces.len() as u32,
                            reserved0: 0,
                            interfaces: hb_ifaces.as_ptr(),
                            floquet_layer_z_index: std::ptr::null(),
                        };
                        unsafe {
                            ffi::fullmag_fdm_solve_harmonic_balance_3d_v22_v1(
                                &extended_desc.base,
                                if any_hb_v21 { &v21 } else { std::ptr::null() },
                                &v22,
                                &mut hb_res,
                                out_u.as_mut().map_or(std::ptr::null_mut(), |v| v.as_mut_ptr()),
                                out_u.as_ref().map_or(0, |v| v.len() as u64),
                                out_strain.as_mut().map_or(std::ptr::null_mut(), |v| v.as_mut_ptr()),
                                out_stress.as_mut().map_or(std::ptr::null_mut(), |v| v.as_mut_ptr()),
                                tensor_len as u64,
                                err_buf.as_mut_ptr() as *mut std::os::raw::c_char,
                                err_buf.len() as u64,
                            )
                        }
                    } else if any_hb_v21 {
                        let v21 = ffi::fullmag_fdm_spectral_v21_physics_desc_v1 {
                            abi_version: ffi::FULLMAG_FDM_ELASTODYNAMICS_V21_PHYSICS_ABI_V1,
                            struct_size: std::mem::size_of::<
                                ffi::fullmag_fdm_spectral_v21_physics_desc_v1,
                            >() as u32,
                            entry_count: elasto_eff.materials_voigt_lab.len() as u32,
                            reserved0: 0,
                            include_barnett_gyromagnetic: if hb_include_barnett.is_empty() {
                                std::ptr::null()
                            } else {
                                hb_include_barnett.as_ptr()
                            },
                            include_shape_rotation: if hb_include_shape.is_empty() {
                                std::ptr::null()
                            } else {
                                hb_include_shape.as_ptr()
                            },
                            shape_normal_xyz: if hb_shape_normal_xyz.is_empty() {
                                std::ptr::null()
                            } else {
                                hb_shape_normal_xyz.as_ptr()
                            },
                        };
                        unsafe {
                            ffi::fullmag_fdm_solve_harmonic_balance_3d_v21_v1(
                                &extended_desc.base,
                                &v21,
                                &mut hb_res,
                                out_u.as_mut().map_or(std::ptr::null_mut(), |v| v.as_mut_ptr()),
                                out_u.as_ref().map_or(0, |v| v.len() as u64),
                                out_strain.as_mut().map_or(std::ptr::null_mut(), |v| v.as_mut_ptr()),
                                out_stress.as_mut().map_or(std::ptr::null_mut(), |v| v.as_mut_ptr()),
                                tensor_len as u64,
                                err_buf.as_mut_ptr() as *mut std::os::raw::c_char,
                                err_buf.len() as u64,
                            )
                        }
                    } else {
                        unsafe {
                            ffi::fullmag_fdm_solve_harmonic_balance_3d_tensors_v1(
                                &extended_desc.base,
                                &mut hb_res,
                                out_u.as_mut().map_or(std::ptr::null_mut(), |v| v.as_mut_ptr()),
                                out_u.as_ref().map_or(0, |v| v.len() as u64),
                                out_strain.as_mut().map_or(std::ptr::null_mut(), |v| v.as_mut_ptr()),
                                out_stress.as_mut().map_or(std::ptr::null_mut(), |v| v.as_mut_ptr()),
                                tensor_len as u64,
                                err_buf.as_mut_ptr() as *mut std::os::raw::c_char,
                                err_buf.len() as u64,
                            )
                        }
                    };
                    if rc != ffi::FULLMAG_FDM_OK {
                        let msg = c_error_buf_to_string(&err_buf);
                        return Err(RunError {
                            message: format!(
                                "fullmag_fdm_solve_harmonic_balance_3d_v1 failed (rc={rc}): {msg}"
                            ),
                        });
                    }
                    if use_gpu && hb_res.out_used_gpu == 0 {
                        return Err(RunError {
                            message: "FDM GPU 3D Harmonic Balance solver unexpectedly did not execute on GPU"
                                .to_string(),
                        });
                    }
                    Ok((hb_res.out_used_gpu != 0, hb_res.out_cudss_npivots_total))
                },
            )?;

        /* Strict fail-closed residual certification gate (04 §3.4.5: finite & <= 1e-8) */
        for (fi, &r) in out_max_res.iter().enumerate() {
            if !r.is_finite() || r > 1.0e-8 {
                return Err(RunError {
                    message: format!(
                        "Coupled FDM 3D harmonic balance unscaled per-block residual {r:.3e} \
                         (eps_q={:.3e}, eps_u={:.3e}) at freq_idx={fi} exceeded certification gate 1.0e-8",
                        out_eq[fi], out_eu[fi]
                    ),
                });
            }
        }

        let engine_id = if use_gpu {
            "fdm_cuda"
        } else {
            "fdm_cpu_native_hpc"
        };
        let solver_model = if use_gpu {
            "fdm_virieux_harmonic_balance_3d_gpu_cudss_c64f"
        } else {
            "fdm_virieux_harmonic_balance_3d_cpu_mkl_pardiso_mtype13"
        };

        let rank0_write = !crate::artifacts::is_non_zero_mpi_rank();
        let response_dir = output_dir.join("response");
        let points_dir = response_dir.join("frequency_points");
        if (write_u || write_strain || write_stress || has_piezo) && rank0_write {
            crate::mtj_sweeps::write_zarr_group(&response_dir.join("field_payloads.zarr"), None)?;
        }
        let pivot_count = (used_gpu_flag && cudss_npivots_total != u64::MAX).then_some(cudss_npivots_total);
        let pivot_status = if !used_gpu_flag { "not_applicable" }
            else if pivot_count.is_some() { "measured" } else { "unsupported" };
        let fd_dir = output_dir.join("frequency_domain");
        if rank0_write {
            std::fs::create_dir_all(&points_dir).map_err(|err| RunError {
                message: format!("Failed to create response directory: {err}"),
            })?;
            std::fs::create_dir_all(&fd_dir).map_err(|err| RunError {
                message: format!("Failed to create frequency_domain directory: {err}"),
            })?;
        }

        let two_pi = 2.0 * std::f64::consts::PI;
        let mag_cells = (nx_f as usize) * (ny_f as usize) * (nz_f as usize);
        let cell_vol_m3 =
            elasto_eff.mech_cell_m[0] * elasto_eff.mech_cell_m[1] * elasto_eff.mech_cell_m[2];
        let active_cell_count = (0..mech_cells)
            .filter(|&c| elasto_eff.material_id_mask[c] > 0 || ms_mech[c] > 0.0)
            .count();
        let active_volume_m3 = (active_cell_count.max(1) as f64) * cell_vol_m3;
        let mut sweep_points = Vec::with_capacity(nf);
        let mut point_paths = Vec::with_capacity(nf);
        let mut max_abs_phi_e_global = 0.0_f64;

        for (fi, &freq_hz) in freqs.iter().enumerate() {
            let omega = two_pi * freq_hz;
            let base_m = fi * 6 * mech_cells;
            /* Extract m_complex strictly on plan.fdm_base.grid (3 * mag_cells) via subgrid offset (ox, oy, oz) */
            let mut m_complex: Vec<[f64; 2]> = Vec::new();
            if !plan.is_elastic_only() {
                m_complex.reserve(3 * mag_cells);
                for iz_f in 0..nz_f {
                    for iy_f in 0..ny_f {
                        for ix_f in 0..nx_f {
                            let ix_m = ox + ix_f;
                            let iy_m = oy + iy_f;
                            let iz_m = oz + iz_f;
                            if ix_m < nx_m && iy_m < ny_m && iz_m < nz_m {
                                let c_m = ((iz_m * ny_m + iy_m) * nx_m + ix_m) as usize;
                                for comp in 0..3usize {
                                    let re = out_m_re_im[base_m + 6 * c_m + 2 * comp];
                                    let im = out_m_re_im[base_m + 6 * c_m + 2 * comp + 1];
                                    m_complex.push([re, im]);
                                }
                            } else {
                                for _ in 0..3 {
                                    m_complex.push([0.0, 0.0]);
                                }
                            }
                        }
                    }
                }
            }

            let (response_amplitude, response_phase, response_component_index) = if plan.is_elastic_only() {
                let field = out_u.as_ref().ok_or_else(|| RunError { message: "Missing FDM displacement response".into() })?;
                let values = &field[fi * field_stride..(fi + 1) * field_stride];
                crate::frequency_response::coupled_response_peak(values.chunks_exact(2).map(|p| [p[0], p[1]]))?
            } else {
                crate::frequency_response::coupled_response_peak(m_complex.iter().copied())?
            };
            let mean_u_re = [
                out_mean_u[6 * fi],
                out_mean_u[6 * fi + 2],
                out_mean_u[6 * fi + 4],
            ];
            let mean_u_im = [
                out_mean_u[6 * fi + 1],
                out_mean_u[6 * fi + 3],
                out_mean_u[6 * fi + 5],
            ];
            let p_abs_w = out_p_abs[fi];
            let p_abs_density = p_abs_w / active_volume_m3;

            let rel_point_path = format!("response/frequency_points/frequency_{fi:04}.json");
            point_paths.push(rel_point_path.clone());

            let mut pt_json = serde_json::json!({
                "schema_version": "frequency_response_point.v1",
                "frequency_index": fi,
                "frequency_hz": freq_hz,
                "angular_frequency_rad_per_s": omega,
                "frequency_point_artifact_path": rel_point_path,
                "m_complex": m_complex,
                "m_complex_metadata": {"quantity_id": "delta_m", "unit": "1", "location": "magnetic_cell_center",
                    "component_basis": "global_xyz", "component_order": ["x", "y", "z"], "complex_order": ["real", "imag"]},
                "response_amplitude": response_amplitude,
                "response_phase": response_phase,
                "response_phase_status": if response_phase.is_some() { "defined" } else { "undefined_zero_amplitude" },
                "response_component_index": response_component_index,
                "response_component_basis": if plan.is_elastic_only() { "displacement_xyz" } else { "global_xyz" },
                "absorbed_power_w": p_abs_w,
                "absorbed_power_density": p_abs_density,
                "active_volume_m3": active_volume_m3,
                "displacement_amplitude_m": out_disp_amp[fi],
                "mean_delta_u_real_m": mean_u_re,
                "mean_delta_u_imag_m": mean_u_im,
                "eps_q": out_eq[fi],
                "eps_u": out_eu[fi],
                "max_block_residual": out_max_res[fi],
                "relative_residual_l2_norm": out_max_res[fi],
                "residual_l2_norm": out_max_res[fi],
                "coupled_mechanics": true,
            });
            if let Some(record) = susceptibility.get(fi) {
                crate::frequency_response::publish_coupled_susceptibility(&mut pt_json, record)?;
            }
            if let Some(fields) = out_u.as_ref().filter(|_| write_u) {
                let values = &fields[fi * field_stride..(fi + 1) * field_stride];
                if values.iter().any(|v| !v.is_finite()) {
                    return Err(RunError { message: format!("Non-finite FDM displacement at frequency index {fi}") });
                }
                let shape = [nz_m as usize, ny_m as usize, nx_m as usize, 3, 2];
                let group = format!("response/field_payloads.zarr/frequency_{fi:04}");
                let path = format!("{group}/u_complex");
                if rank0_write {
                    let attrs = serde_json::json!({
                        "quantity_id": "u", "unit": "m", "location": "mechanical_cell_center",
                        "axes": ["z", "y", "x", "component", "complex"],
                        "component_order": ["x", "y", "z"], "complex_order": ["real", "imag"],
                        "origin_m": elasto_orig.mech_origin_m, "cell_size_m": elasto_orig.mech_cell_m,
                        "frequency_hz": freq_hz, "time_convention": "exp_plus_i_omega_t",
                        "backend_engine_id": engine_id, "solver_model": solver_model,
                    });
                    crate::mtj_sweeps::write_zarr_group(&output_dir.join(&group), None)?;
                    crate::mtj_sweeps::write_zarr_f64_nd(&output_dir.join(&path), &shape, values, Some(&attrs))?;
                }
                pt_json["u_complex"] = serde_json::json!({
                    "zarr_array_path": path, "shape": shape, "unit": "m", "location": "mechanical_cell_center",
                });
            }
            for (name, quantity, unit, field) in [
                ("strain_complex", "eps", "1", out_strain.as_ref()),
                ("stress_complex", "sigma", "Pa", out_stress.as_ref()),
            ] {
                let Some(field) = field else { continue };
                let group = format!("response/field_payloads.zarr/frequency_{fi:04}");
                let path = format!("{group}/{name}");
                let shape = [nz_m as usize, ny_m as usize, nx_m as usize, 6, 2];
                let attrs = serde_json::json!({
                    "quantity_id": quantity, "unit": unit, "location": "mechanical_cell_center",
                    "axes": ["z","y","x","tensor_component","complex"],
                    "component_order": ["xx","yy","zz","yz","xz","xy"], "complex_order": ["real","imag"],
                    "component_basis": "global_xyz", "tensor_shear": true, "inactive_cells": "zero",
                    "projection": "assembled_virieux_faces_edges_and_traction_ghosts",
                    "time_convention": "exp_plus_i_omega_t", "frequency_hz": freq_hz,
                    "origin_m": elasto_orig.mech_origin_m, "cell_size_m": elasto_orig.mech_cell_m,
                    "backend_engine_id": engine_id, "solver_model": solver_model,
                });
                if rank0_write {
                    crate::mtj_sweeps::write_zarr_group(&output_dir.join(&group), None)?;
                    let stride = 2 * field_stride;
                    crate::mtj_sweeps::write_zarr_f64_nd(&output_dir.join(&path), &shape,
                        &field[fi * stride..(fi + 1) * stride], Some(&attrs))?;
                }
                pt_json[name] = serde_json::json!({
                    "zarr_array_path": path, "shape": shape, "unit": unit, "location": "mechanical_cell_center",
                });
            }
            if let Some(phi_fields) = out_phi_e.as_ref() {
                let values = &phi_fields[fi * phi_stride..(fi + 1) * phi_stride];
                if values.iter().any(|v| !v.is_finite()) {
                    return Err(RunError {
                        message: format!(
                            "Non-finite FDM piezoelectric potential phi_e at frequency index {fi}"
                        ),
                    });
                }
                let max_abs_phi_e_v = values
                    .chunks_exact(2)
                    .map(|p| p[0].hypot(p[1]))
                    .fold(0.0_f64, f64::max);
                max_abs_phi_e_global = max_abs_phi_e_global.max(max_abs_phi_e_v);
                let shape = [nz_m as usize, ny_m as usize, nx_m as usize, 2];
                let group = format!("response/field_payloads.zarr/frequency_{fi:04}");
                let path = format!("{group}/phi_e_complex");
                if rank0_write {
                    let attrs = serde_json::json!({
                        "quantity_id": "phi_e", "unit": "V", "location": "mechanical_cell_center",
                        "axes": ["z", "y", "x", "complex"],
                        "complex_order": ["real", "imag"],
                        "origin_m": elasto_orig.mech_origin_m, "cell_size_m": elasto_orig.mech_cell_m,
                        "frequency_hz": freq_hz, "time_convention": "exp_plus_i_omega_t",
                        "backend_engine_id": engine_id, "solver_model": solver_model,
                    });
                    crate::mtj_sweeps::write_zarr_group(&output_dir.join(&group), None)?;
                    crate::mtj_sweeps::write_zarr_f64_nd(
                        &output_dir.join(&path),
                        &shape,
                        values,
                        Some(&attrs),
                    )?;
                }
                pt_json["phi_e_complex"] = serde_json::json!({
                    "zarr_array_path": path,
                    "shape": shape,
                    "unit": "V",
                    "location": "mechanical_cell_center",
                });
                pt_json["max_abs_phi_e_v"] = serde_json::json!(max_abs_phi_e_v);
            }
            if rank0_write {
                std::fs::write(
                    output_dir.join(&rel_point_path),
                    serde_json::to_vec_pretty(&pt_json).map_err(|err| RunError {
                        message: format!("Failed to serialize FDM frequency point: {err}"),
                    })?,
                )
                .map_err(|err| RunError {
                    message: format!("Failed to write FDM frequency point: {err}"),
                })?;
            }
            sweep_points.push(pt_json);
        }

        let sweep_v1 = serde_json::json!({
            "schema_version": "magnetic_response_sweep.v1",
            "equilibrium_mechanics": equilibrium_provenance,
            "backend_engine_id": engine_id,
            "solver_model": solver_model,
            "used_gpu": used_gpu_flag,
            "cudss_npivots_total": pivot_count,
            "cudss_npivots_status": pivot_status,
            "damping_policy": if mag_damp_include { "include" } else { "ignore" },
            "mechanical_damping_policy": if mech_damp_include { "include" } else { "ignore" },
            "lane_classification": if use_gpu { "fdm_gpu_cudss_harmonic_balance_3d" } else { "fdm_cpu_pardiso_harmonic_balance_3d" },
            "matrix_layout": "congruently_scaled_virieux_3d_harmonic_balance",
            "excitation_kind": "coupled_magnetic_and_mechanical",
            "si_units": {
                "frequency": "Hz",
                "angular_frequency": "rad/s",
                "displacement": "m",
                "response_amplitude": if plan.is_elastic_only() { "m" } else { "1" },
                "response_phase": "rad",
                "absorbed_power": "W",
                "absorbed_power_density": "W/m^3"
            },
            "coupled_mechanics": true,
            "congruently_scaled": true,
            "active_volume_m3": active_volume_m3,
            "point_count": sweep_points.len(),
            "points": sweep_points,
        });
        let sweep_v2 = serde_json::json!({
            "schema_version": "magnetic_response_sweep.v2",
            "equilibrium_mechanics": equilibrium_provenance,
            "source_sweep_artifact": "response/magnetic_response_sweep.v1.json",
            "status": "completed",
            "complete": true,
            "interrupted": false,
            "backend_engine_id": engine_id,
            "solver_model": solver_model,
            "used_gpu": used_gpu_flag,
            "cudss_npivots_total": pivot_count,
            "cudss_npivots_status": pivot_status,
            "coupled_mechanics": true,
            "frequency_point_artifact_paths": point_paths,
            "points": sweep_points,
        });
        let manifest = serde_json::json!({
            "schema_version": "frequency_domain_manifest.v1",
            "equilibrium_mechanics": equilibrium_provenance,
            "solve_kind": "fdm_coupled_3d_harmonic_balance_response",
            "observables": crate::frequency_response::coupled_driven_manifest_observables(plan.is_elastic_only(), !susceptibility.is_empty()),
            "backend_engine_id": engine_id,
            "solver_model": solver_model,
            "status": "ready",
            "artifacts": {
                "response_sweep_v1_path": "response/magnetic_response_sweep.v1.json",
                "response_sweep_v2_path": "response/magnetic_response_sweep.v2.json",
                "frequency_point_artifact_paths": point_paths,
            }
        });

        if rank0_write {
            std::fs::write(
                response_dir.join("magnetic_response_sweep.v1.json"),
                serde_json::to_vec_pretty(&sweep_v1).map_err(|err| RunError {
                    message: format!("Failed to serialize FDM sweep v1: {err}"),
                })?,
            )
            .map_err(|err| RunError {
                message: format!("Failed to write FDM magnetic_response_sweep.v1.json: {err}"),
            })?;
            std::fs::write(
                response_dir.join("magnetic_response_sweep.v2.json"),
                serde_json::to_vec_pretty(&sweep_v2).map_err(|err| RunError {
                    message: format!("Failed to serialize FDM sweep v2: {err}"),
                })?,
            )
            .map_err(|err| RunError {
                message: format!("Failed to write FDM magnetic_response_sweep.v2.json: {err}"),
            })?;
            std::fs::write(
                fd_dir.join("manifest.v1.json"),
                serde_json::to_vec_pretty(&manifest).map_err(|err| RunError {
                    message: format!("Failed to serialize FDM frequency_domain manifest: {err}"),
                })?,
            )
            .map_err(|err| RunError {
                message: format!("Failed to write FDM frequency_domain/manifest.v1.json: {err}"),
            })?;
        }

        Ok(ExecutedRun {
            result: RunResult {
                status: RunStatus::Completed,
                steps: vec![StepStats {
                    step: nf as u64,
                    time: 0.0,
                    dt: 0.0,
                    ..StepStats::default()
                }],
                final_magnetization: plan.fdm_base.initial_magnetization.clone(),
                completion: Some(crate::relaxation::resolve_stage_completion(
                    RunStatus::Completed,
                    None,
                    crate::relaxation::RelaxationCompletionMetrics::default(),
                )),
            },
            initial_magnetization: plan.fdm_base.initial_magnetization.clone(),
            field_snapshots: Vec::new(),
            field_snapshot_count: 0,
            auxiliary_artifacts: Vec::new(),
            provenance: ExecutionProvenance {
                execution_engine: engine_id.to_string(),
                precision: "double".to_string(),
                uses_cuda_kernels: use_gpu.then_some(true),
                resolved_linear_solver: Some(solver_model.to_string()),
                demag_operator_kind: (plan.operator.include_demag && plan.fdm_base.enable_demag)
                    .then(|| "fdm_harmonic_balance_3d_newell_demag".to_string()),
                piezoelectric_telemetry: has_piezo.then(|| {
                    let max_res_hb = out_max_res
                        .iter()
                        .copied()
                        .filter(|v| v.is_finite())
                        .fold(0.0_f64, f64::max);
                    crate::fdm::cpu::elastodynamics_driver::build_fdm_piezo_telemetry(
                        elasto_orig,
                        0.0,
                        0.0,
                        max_res_hb,
                        max_abs_phi_e_global,
                    )
                }).flatten(),
                ..ExecutionProvenance::default()
            },
        })
    }
}

/// Execute a kernel-level verification probe on the Task 14 FDM spectral solvers (`fdm-spectral-probe`).
pub fn run_fdm_spectral_probe(case: &str) -> Result<String, RunError> {
    #[cfg(any(feature = "cuda", feature = "fdm-native-cpu"))]
    {
        use fullmag_fdm_sys as ffi;
        let c_case = std::ffi::CString::new(case).map_err(|_| RunError {
            message: "fdm-spectral-probe case contains interior NUL byte".to_string(),
        })?;
        let mut buf = vec![0u8; 65536];
        let rc = unsafe {
            ffi::fullmag_fdm_spectral_probe_v1(
                c_case.as_ptr(),
                buf.as_mut_ptr() as *mut std::os::raw::c_char,
                buf.len() as u64,
            )
        };
        let text = c_error_buf_to_string(&buf);
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(RunError {
                message: format!("fdm-spectral-probe failed (rc={rc}): {text}"),
            });
        }
        Ok(text)
    }
    #[cfg(not(any(feature = "cuda", feature = "fdm-native-cpu")))]
    {
        let _ = case;
        Err(RunError {
            message: "fdm-spectral-probe requires native libfullmag_fdm build".to_string(),
        })
    }
}
