//! Coupled FEM (k, omega) magnon-polaron solver runtime wiring (Task 13).
//!
//! Connects `FemEigenPlanIR` and `FemFrequencyResponsePlanIR` (with `include_mechanics == true`)
//! to the native congruently-scaled FEM magnon-polaron C ABI
//! (`fullmag_fem_solve_coupled_magnon_polaron_tracked_v1`) on both FEM CPU
//! (`SLEPc EPS_GNHEP` / `oneMKL PARDISO mtype=13` / parallel `MUMPS` Sylvester inertia)
//! and FEM GPU (complex `cuDSS` `CUDSS_C_64F` Block-Ritz / driven sweep), while enforcing
//! strict fail-closed `EquilibriumMechanicalStateIR` certification.

use crate::types::{
    AuxiliaryArtifact, ExecutedRun, ExecutionProvenance, RunError, RunResult, RunStatus, StepStats,
};
use fullmag_ir::{
    EigenDampingPolicyIR, EigenTargetIR, EquilibriumMechanicalStateIR, ExecutionPrecision,
    FemEigenPlanIR, FemFrequencyResponsePlanIR, FemMechanicalPlanIR, FemPlanIR, KSamplingIR,
    MagnetostaticBoundaryConditionIR, MechanicalBoundaryConditionIR, MeshIR, ResolvedFemDemagIR,
    SpinWaveBoundaryKindIR,
};
use std::path::Path;

/// Maximum permitted static elastic equilibrium residual norm for linearization handoff.
pub const MAX_EQUILIBRIUM_ELASTIC_RESIDUAL_NORM: f64 = 1.0e-10;

/// Strictly validate `EquilibriumMechanicalStateIR` metadata before any coupled
/// FEM spectral execution (`Eigenmodes` or `FrequencyResponse`).
///
/// Never silently substitutes zero strain (`u0 = 0`) when the handoff is missing,
/// `"absent"`, an unresolved `"stage_handoff:*"` sentinel, points to a nonexistent
/// file, or reports an unconverged elastic residual norm.
pub fn validate_equilibrium_mechanics_metadata(
    eq: Option<&EquilibriumMechanicalStateIR>,
    context: &str,
) -> Result<String, RunError> {
    let Some(eq) = eq else {
        return Err(RunError {
            message: format!(
                "InvalidEquilibriumMechanicalState: coupled FEM magnetoelastic {context} requires \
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
                "InvalidEquilibriumMechanicalState: coupled FEM magnetoelastic {context} rejected \
                 uncertified u0_tensor_id='{raw_id}'; a real converged equilibrium displacement file \
                 from a coupled quasistatic relax stage is required"
            ),
        });
    }
    if !eq.elastic_residual_norm.is_finite()
        || eq.elastic_residual_norm < 0.0
        || eq.elastic_residual_norm > MAX_EQUILIBRIUM_ELASTIC_RESIDUAL_NORM
    {
        return Err(RunError {
            message: format!(
                "InvalidEquilibriumMechanicalState: coupled FEM magnetoelastic {context} rejected \
                 equilibrium elastic_residual_norm={:.3e} (must be finite and <= {:.1e})",
                eq.elastic_residual_norm, MAX_EQUILIBRIUM_ELASTIC_RESIDUAL_NORM
            ),
        });
    }
    crate::mechanical_equilibrium::validate_safe_artifact_file_path(raw_id, || {
        format!(
            "InvalidEquilibriumMechanicalState: coupled FEM magnetoelastic {context} could not \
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

/// Load and strictly validate equilibrium mechanical displacement `u0` from the certified
/// `EquilibriumMechanicalStateIR` file path (`3 * expected_parent_nodes` finite floats).
pub(crate) fn load_and_validate_equilibrium_u0(
    eq: &EquilibriumMechanicalStateIR,
    expected_parent_nodes: usize,
    context: &str,
) -> Result<(Vec<f64>, serde_json::Value), RunError> {
    let path_str = validate_equilibrium_mechanics_metadata(Some(eq), context)?;
    let max_u0_json_bytes = (expected_parent_nodes as u64)
        .saturating_mul(128)
        .saturating_add(256 * 1024)
        .max(1024 * 1024);
    let raw_bytes = crate::mechanical_equilibrium::read_validated_artifact_file_bytes(
        &path_str,
        max_u0_json_bytes,
        || {
            format!(
                "InvalidEquilibriumMechanicalState: coupled FEM magnetoelastic {context} could not \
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
    crate::mechanical_equilibrium::validate_carrier(&json_val, "node")?;
    let u0 = crate::mechanical_equilibrium::parent_displacement(
        &json_val, parse_u0_json_values(&json_val)?, expected_parent_nodes,
    )?;
    let expected_len = expected_parent_nodes * 3;
    if u0.len() != expected_len {
        return Err(RunError {
            message: format!(
                "InvalidEquilibriumMechanicalState: equilibrium u0_tensor_id '{path_str}' length mismatch: \
                 got {} values ({} nodes), expected {} values ({} mesh nodes)",
                u0.len(),
                u0.len() / 3,
                expected_len,
                expected_parent_nodes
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

pub(crate) fn magnetization_aos_to_soa(m_aos: &[[f64; 3]]) -> Vec<f64> {
    let n = m_aos.len();
    let mut soa = vec![0.0_f64; 3 * n];
    for (i, v) in m_aos.iter().enumerate() {
        soa[i] = v[0];
        soa[n + i] = v[1];
        soa[2 * n + i] = v[2];
    }
    soa
}

fn axis_bit_from_translation(t: [f64; 3]) -> Result<u32, RunError> {
    let ax = t[0].abs();
    let ay = t[1].abs();
    let az = t[2].abs();
    let max_c = ax.max(ay).max(az);
    if !max_c.is_finite() || max_c <= 0.0 {
        return Err(RunError {
            message: "Periodic boundary pair has zero or non-finite translation vector".to_string(),
        });
    }
    let tol = 1.0e-6 * max_c;
    let mut bit = 0u32;
    let mut non_zero_axes = 0u32;
    if ax > tol {
        bit |= 1u32 << 0;
        non_zero_axes += 1;
    }
    if ay > tol {
        bit |= 1u32 << 1;
        non_zero_axes += 1;
    }
    if az > tol {
        bit |= 1u32 << 2;
        non_zero_axes += 1;
    }
    if non_zero_axes != 1 {
        return Err(RunError {
            message: format!(
                "Coupled FEM magnon-polaron spectral solver requires axis-aligned periodic lattice \
                 translations; got oblique translation [{:.6e}, {:.6e}, {:.6e}]",
                t[0], t[1], t[2]
            ),
        });
    }
    Ok(bit)
}

fn infer_pair_axis_bit_by_id(pair_id: &str, mesh: &MeshIR) -> Result<u32, RunError> {
    if let Some(pair) = mesh
        .periodic_boundary_pairs
        .iter()
        .find(|p| p.pair_id == pair_id)
    {
        if let Some(tr) = pair.translation {
            return axis_bit_from_translation(tr);
        }
    }
    if let Some(np) = mesh
        .periodic_node_pairs
        .iter()
        .find(|p| p.pair_id == pair_id)
    {
        let a = mesh.nodes.get(np.node_a as usize).ok_or_else(|| RunError {
            message: format!("Out-of-range node_a in periodic_node_pairs for pair '{pair_id}'"),
        })?;
        let b = mesh.nodes.get(np.node_b as usize).ok_or_else(|| RunError {
            message: format!("Out-of-range node_b in periodic_node_pairs for pair '{pair_id}'"),
        })?;
        return axis_bit_from_translation([b[0] - a[0], b[1] - a[1], b[2] - a[2]]);
    }
    Err(RunError {
        message: format!(
            "Periodic boundary pair '{pair_id}' not found or lacks both translation vector and \
             periodic_node_pairs on mesh '{}'; refusing ambiguous axis-mask guess",
            mesh.mesh_name
        ),
    })
}

pub(crate) fn resolve_periodic_axis_mask(
    bc: &fullmag_ir::SpinWaveBoundaryConditionIR,
    mesh: &MeshIR,
    magnetostatic_bc: MagnetostaticBoundaryConditionIR,
    mech: &FemMechanicalPlanIR,
    elastic_only: bool,
) -> Result<u32, RunError> {
    let sw_mask = match bc.kind() {
        SpinWaveBoundaryKindIR::Free => {
            if matches!(
                magnetostatic_bc,
                MagnetostaticBoundaryConditionIR::PeriodicAirboxK0
                    | MagnetostaticBoundaryConditionIR::FloquetAirbox
            ) {
                let mut mask = 0u32;
                let mut matched_any = false;
                for pair in &mesh.periodic_boundary_pairs {
                    matched_any = true;
                    mask |= infer_pair_axis_bit_by_id(&pair.pair_id, mesh)?;
                }
                if !matched_any {
                    // Also check periodic_node_pairs when boundary pairs list is empty
                    let mut seen = std::collections::BTreeSet::new();
                    for np in &mesh.periodic_node_pairs {
                        if seen.insert(np.pair_id.as_str()) {
                            matched_any = true;
                            mask |= infer_pair_axis_bit_by_id(&np.pair_id, mesh)?;
                        }
                    }
                }
                if !matched_any || mask == 0 {
                    return Err(RunError {
                        message: format!(
                            "Coupled FEM magnon-polaron requested magnetostatic_bc={magnetostatic_bc:?} \
                             but mesh '{}' has no periodic_boundary_pairs or periodic_node_pairs; \
                             refusing silent open-boundary fallback",
                            mesh.mesh_name
                        ),
                    });
                }
                mask
            } else {
                0u32
            }
        }
        SpinWaveBoundaryKindIR::Pinned | SpinWaveBoundaryKindIR::SurfaceAnisotropy => {
            return Err(RunError {
                message: format!(
                    "Coupled FEM magnon-polaron spectral solver does not yet support spin_wave_bc={:?}",
                    bc.kind()
                ),
            });
        }
        SpinWaveBoundaryKindIR::Periodic | SpinWaveBoundaryKindIR::Floquet => {
            let selected_ids = bc.boundary_pair_ids();
            let mut mask = 0u32;
            let mut matched_any = false;
            if !selected_ids.is_empty() {
                for &pair_id in &selected_ids {
                    matched_any = true;
                    mask |= infer_pair_axis_bit_by_id(pair_id, mesh)?;
                }
            } else {
                for pair in &mesh.periodic_boundary_pairs {
                    matched_any = true;
                    mask |= infer_pair_axis_bit_by_id(&pair.pair_id, mesh)?;
                }
                if !matched_any {
                    let mut seen = std::collections::BTreeSet::new();
                    for np in &mesh.periodic_node_pairs {
                        if seen.insert(np.pair_id.as_str()) {
                            matched_any = true;
                            mask |= infer_pair_axis_bit_by_id(&np.pair_id, mesh)?;
                        }
                    }
                }
            }
            if !matched_any || mask == 0 {
                return Err(RunError {
                    message: format!(
                        "Coupled FEM magnon-polaron spectral solver requested spin_wave_bc={:?} \
                         but no matching periodic_boundary_pairs were found on mesh '{}'; \
                         refusing hardcoded 0x7 axis mask",
                        bc.kind(),
                        mesh.mesh_name
                    ),
                });
            }
            mask
        }
    };

    // NB#4: Explicitly validate MechanicalBoundaryConditionIR::Periodic { pair_id } against
    // mesh periodic pairs AND require exact consistency with the magnetic/airbox periodic axis mask.
    let mut mech_periodic_ids: Vec<&str> = Vec::new();
    for mbc in &mech.boundary_conditions {
        if let MechanicalBoundaryConditionIR::Periodic { pair_id } = mbc {
            mech_periodic_ids.push(pair_id.as_str());
        }
    }
    if !mech_periodic_ids.is_empty() {
        let mut mech_mask = 0u32;
        for pair_id in &mech_periodic_ids {
            mech_mask |= infer_pair_axis_bit_by_id(pair_id, mesh)?;
        }
        if elastic_only && sw_mask == 0 {
            return Ok(mech_mask);
        }
        if sw_mask == 0 || mech_mask != sw_mask {
            return Err(RunError {
                message: format!(
                    "Coupled FEM magnon-polaron mechanical Periodic boundary conditions \
                     (pair_ids={mech_periodic_ids:?}, axis_mask=0x{mech_mask:x}) disagree with \
                     magnetic/airbox spin_wave_bc={:?} / magnetostatic_bc={magnetostatic_bc:?} \
                     (axis_mask=0x{sw_mask:x}); refusing silent drop of mechanical periodicity",
                    bc.kind()
                ),
            });
        }
    }

    Ok(sw_mask)
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn apply_independent_sector_damping_policies(
    damping_policy: EigenDampingPolicyIR,
    mechanical_damping_policy: Option<EigenDampingPolicyIR>,
    fem_plan: &mut FemPlanIR,
    mech: &FemMechanicalPlanIR,
) -> (bool, FemMechanicalPlanIR) {
    let include_mag_damping = matches!(damping_policy, EigenDampingPolicyIR::Include);
    let include_mech_damping = matches!(
        mechanical_damping_policy.unwrap_or(damping_policy),
        EigenDampingPolicyIR::Include
    );
    if !include_mag_damping {
        fem_plan.material.damping = 0.0;
        fem_plan.material.alpha_field = None;
        for rm in &mut fem_plan.region_materials {
            rm.material.damping = 0.0;
            rm.material.alpha_field = None;
        }
    }
    let mut mech_effective = mech.clone();
    if !include_mag_damping {
        for mat in &mut mech_effective.materials_voigt_lab {
            mat.include_barnett_gyromagnetic = false;
        }
    }
    if !include_mech_damping {
        mech_effective.elastic_material.mechanical_damping = Some(0.0);
        for mat in &mut mech_effective.materials_voigt_lab {
            mat.damping = fullmag_ir::MechanicalDampingIR::None;
        }
        for iface in &mut mech_effective.mechanical_interfaces {
            iface.d_principal_pa_s_per_m = [0.0; 3];
            iface.d_lab_upper6_pa_s_per_m = [0.0; 6];
        }
    }
    (include_mag_damping || include_mech_damping, mech_effective)
}

pub(crate) fn spectral_object_marker(
    mesh_parts: &[fullmag_ir::FemMeshPartIR], markers: &[u32], distinct_nonzero_markers: &[u32],
    object_id: &str, geometry_name: &str, fallback: u32,
) -> u32 {
    for part in mesh_parts {
        let matches = part.object_id.as_deref() == Some(object_id)
            || part.id == object_id
            || part.geometry_id.as_deref() == Some(geometry_name);
        if !matches {
            continue;
        }
        match &part.element_selector {
            fullmag_ir::FemMeshPartSelector::ElementMarkerSet { markers } => {
                if let Some(&m) = markers.iter().find(|&&m| m != 0) {
                    return m;
                }
            }
            fullmag_ir::FemMeshPartSelector::ElementRange { start, count } => {
                let s = *start as usize;
                let e = s
                    .saturating_add(*count as usize)
                    .min(markers.len());
                if let Some(&m) = markers.get(s..e).into_iter().flatten().find(|&&m| m != 0) {
                    return m;
                }
            }
            fullmag_ir::FemMeshPartSelector::BoundaryFaceRange { .. }
            | fullmag_ir::FemMeshPartSelector::NodeRange { .. } => {}
        }
    }
    if distinct_nonzero_markers.len() == 1 {
        return distinct_nonzero_markers[0];
    }
    if fallback != 0 {
        fallback
    } else {
        distinct_nonzero_markers.first().copied().unwrap_or(1)
    }
}

pub(crate) fn requested_element_tensors(outputs: &[fullmag_ir::OutputIR]) -> (bool, bool) {
    use fullmag_ir::{OutputIR::FrequencyResponseOutput, ResponseObservableIR::{StrainComplex, StressComplex}};
    (outputs.iter().any(|o| matches!(o, FrequencyResponseOutput { observable: StrainComplex })),
     outputs.iter().any(|o| matches!(o, FrequencyResponseOutput { observable: StressComplex })))
}

/// The frequency pencil uses P1 Tet4/Prism6/Hex8 on the mechanical restriction.
/// A Pyramid5 carrying an air marker simply keeps a zero slot in the parent field.
pub(crate) fn validate_harmonic_element_topology(plan: &FemFrequencyResponsePlanIR, outputs: &[fullmag_ir::OutputIR])
    -> Result<(), RunError>
{
    if requested_element_tensors(outputs) == (false, false) { return Ok(()); }
    let mech = plan.mechanical_plan.as_ref().ok_or_else(|| RunError { message: "FEM strain_complex/stress_complex requires a mechanical region".into() })?;
    if plan.fe_order != 1 {
        return Err(RunError { message: format!("FEM harmonic element fields require first-order shape functions, requested order {}", plan.fe_order) });
    }
    if !plan.mesh.cells.types.contains(&fullmag_ir::FemCellTypeIR::Pyramid5) { return Ok(()); }
    let markers = &plan.mesh.element_markers;
    let distinct = markers.iter().copied().filter(|&m| m != 0).collect::<std::collections::BTreeSet<_>>()
        .into_iter().collect::<Vec<_>>();
    let mut mechanical = mech.materials_voigt_lab.iter().map(|m|
        spectral_object_marker(&plan.mesh_parts, markers, &distinct, &m.object_id, &m.geometry_name, u32::from(m.material_id)))
        .collect::<std::collections::BTreeSet<_>>();
    if mechanical.is_empty() { mechanical.insert(distinct.first().copied().unwrap_or(1)); }
    validate_harmonic_cell_roles(&plan.mesh.cells.types, markers, &mechanical)
}

fn validate_harmonic_cell_roles(types: &[fullmag_ir::FemCellTypeIR], markers: &[u32],
                                mechanical: &std::collections::BTreeSet<u32>) -> Result<(), RunError> {
    for (index, kind) in types.iter().enumerate() {
        let marker = markers.get(index).copied().unwrap_or(1);
        if *kind == fullmag_ir::FemCellTypeIR::Pyramid5 && mechanical.contains(&marker) {
            return Err(RunError { message: format!("FEM strain_complex/stress_complex: Pyramid5 element {index} has mechanical material marker {marker}; Pyramid5 is supported only in air") });
        }
    }
    Ok(())
}

pub(crate) fn validate_coupled_spectral_feature_support(
    context: &str,
    fe_order: u32,
    enable_demag: bool,
    demag_realization: Option<ResolvedFemDemagIR>,
    interfacial_dmi: Option<f64>,
    bulk_dmi: Option<f64>,
    mech: &FemMechanicalPlanIR,
) -> Result<(), RunError> {
    if mech.kinematics == fullmag_ir::ElasticKinematicsIR::GreenLagrange {
        return Err(RunError {
            message: format!(
                "green_lagrange_spectral_unsupported_without_equilibrium_tangent: Coupled FEM \
                 magnon-polaron {context} does not support finite-strain Green-Lagrange kinematics \
                 without a linearized nonlinear equilibrium tangent stiffness"
            ),
        });
    }
    if mech.has_piezoelectricity && mech.potential_order != 1 {
        return Err(RunError {
            message: format!(
                "fem_coupled_spectral_piezo_potential_order_unsupported: Coupled FEM magnon-polaron {context} \
                 currently supports P1 electric potential (potential_order=1) only; requested potential_order={}",
                mech.potential_order
            ),
        });
    }
    if fe_order != 1 {
        return Err(RunError {
            message: format!(
                "Coupled FEM magnon-polaron {context} currently supports first-order (P1) elements \
                 only; requested fe_order={fe_order}"
            ),
        });
    }
    if interfacial_dmi.is_some_and(|d| d != 0.0) || bulk_dmi.is_some_and(|d| d != 0.0) {
        return Err(RunError {
            message: format!(
                "Coupled FEM magnon-polaron {context} does not yet assemble interfacial/bulk DMI \
                 in A_qq(k)"
            ),
        });
    }
    if enable_demag {
        if let Some(realization) = demag_realization {
            match realization {
                ResolvedFemDemagIR::PoissonDirichlet | ResolvedFemDemagIR::PoissonRobin => {}
                other => {
                    return Err(RunError {
                        message: format!(
                            "Coupled FEM magnon-polaron {context} requires airbox Poisson \
                             demagnetization (PoissonDirichlet or PoissonRobin); realization={other:?} \
                             is not supported by the airbox spectral pencil"
                        ),
                    });
                }
            }
        }
    }
    if !mech.absorbing_boundaries.is_empty() {
        return Err(RunError {
            message: format!(
                "Coupled FEM magnon-polaron {context} does not yet support SpongeAbl / \
                 absorbing_boundaries in the frequency-domain pencil"
            ),
        });
    }
    for bc in &mech.boundary_conditions {
        match bc {
            MechanicalBoundaryConditionIR::LysmerKuhlemeyer { .. } => {
                return Err(RunError {
                    message: format!(
                        "Coupled FEM magnon-polaron {context} does not yet assemble \
                         LysmerKuhlemeyer absorbing boundary impedance in D_uu"
                    ),
                });
            }
            MechanicalBoundaryConditionIR::AdeCfsPml { .. } => {
                return Err(RunError {
                    message: format!(
                        "Coupled FEM magnon-polaron {context} does not yet assemble \
                         AdeCfsPml absorbing layers in the frequency-domain pencil"
                    ),
                });
            }
            MechanicalBoundaryConditionIR::TractionFree { .. }
            | MechanicalBoundaryConditionIR::Clamped { .. }
            | MechanicalBoundaryConditionIR::PrescribedDisplacement { .. }
            | MechanicalBoundaryConditionIR::PrescribedTraction { .. }
            | MechanicalBoundaryConditionIR::RollerSymmetry { .. }
            | MechanicalBoundaryConditionIR::Periodic { .. } => {
                // Supported directly (or validated for cross-sector consistency by
                // resolve_periodic_axis_mask / C++ constraint resolver).
            }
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

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn build_fem_plan_from_frequency_response(
    plan: &FemFrequencyResponsePlanIR,
    mech: &FemMechanicalPlanIR,
    use_gpu: bool,
) -> FemPlanIR {
    FemPlanIR {
        gpu_bb_preconditioner: None,
        mesh_name: plan.mesh_name.clone(),
        mesh_source: plan.mesh_source.clone(),
        mesh: plan.mesh.clone(),
        object_segments: plan.object_segments.clone(),
        mesh_parts: plan.mesh_parts.clone(),
        mesh_build_report: plan.mesh_build_report.clone(),
        domain_mesh_mode: plan.domain_mesh_mode,
        domain_frame: plan.domain_frame.clone(),
        fe_order: plan.fe_order,
        hmax: plan.hmax,
        initial_magnetization: plan.equilibrium_magnetization.clone(),
        frozen_spins: None,
        material: plan.material.clone(),
        anisotropy_axis_field: None,
        ms_element_field: None,
        a_element_field: None,
        region_materials: Vec::new(),
        enable_exchange: plan.enable_exchange,
        enable_demag: plan.enable_demag,
        external_field: plan.external_field,
        antenna_zeeman_masks: Vec::new(),
        solved_antenna_drive_bases: Vec::new(),
        field_drives: Vec::new(),
        field_drive_geometry_masks: Vec::new(),
        mask_field_term_bases: Vec::new(),
        time_stage: Default::default(),
        current_modules: Vec::new(),
        charge_transport_plans: Vec::new(),
        spin_transport_plans: Vec::new(),
        gyromagnetic_ratio: plan.gyromagnetic_ratio,
        precision: plan.precision,
        exchange_bc: plan.exchange_bc,
        integrator: Some(fullmag_ir::IntegratorChoice::Heun),
        fixed_timestep: Some(1.0e-13),
        adaptive_timestep: None,
        field_refresh: None,
        relaxation: None,
        demag_realization: plan.demag_realization,
        air_box_config: plan.air_box_config.clone(),
        interfacial_dmi: plan.interfacial_dmi,
        rotated_interfacial_dmi: None,
        dmi_interface_normal: plan.dmi_interface_normal,
        dmi_normal_field: None,
        bulk_dmi: plan.bulk_dmi,
        dind_field: None,
        dbulk_field: None,
        temperature: None,
        current_density: None,
        stt_degree: None,
        stt_beta: None,
        stt_spin_polarization: None,
        stt_lambda: None,
        stt_epsilon_prime: None,
        stt_thickness: None,
        stt_fixed_layer_position: None,
        spin_torque_contract: None,
        has_oersted_cylinder: false,
        oersted_current: None,
        oersted_radius: None,
        oersted_center: None,
        oersted_axis: None,
        oersted_field_xyz: None,
        oersted_time_dep_kind: 0,
        oersted_time_dep_freq: 0.0,
        oersted_time_dep_phase: 0.0,
        oersted_time_dep_offset: 0.0,
        oersted_time_dep_t_on: 0.0,
        oersted_time_dep_t_off: 0.0,
        magnetoelastic: None,
        mechanics: Some(mech.clone()),
        demag_solver_policy: plan.demag_solver_policy.clone(),
        thermal_seed_config: None,
        oersted_realization: None,
        gpu_device_index: None,
        mfem_device_string: Some(if use_gpu { "cuda" } else { "cpu" }.to_string()),
        use_consistent_mass: None,
        mtj_interfaces: None,
        voronoi_realizations: Vec::new(),
        exchange_normal_field: None,
        allow_zero_ms: false,
        llb: None,
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) fn build_fem_plan_from_eigen(
    plan: &FemEigenPlanIR,
    mech: &FemMechanicalPlanIR,
    use_gpu: bool,
) -> FemPlanIR {
    FemPlanIR {
        gpu_bb_preconditioner: None,
        mesh_name: plan.mesh_name.clone(),
        mesh_source: plan.mesh_source.clone(),
        mesh: plan.mesh.clone(),
        object_segments: plan.object_segments.clone(),
        mesh_parts: plan.mesh_parts.clone(),
        mesh_build_report: plan.mesh_build_report.clone(),
        domain_mesh_mode: plan.domain_mesh_mode,
        domain_frame: plan.domain_frame.clone(),
        fe_order: plan.fe_order,
        hmax: plan.hmax,
        initial_magnetization: plan.equilibrium_magnetization.clone(),
        frozen_spins: None,
        material: plan.material.clone(),
        anisotropy_axis_field: None,
        ms_element_field: None,
        a_element_field: None,
        region_materials: Vec::new(),
        enable_exchange: plan.enable_exchange,
        enable_demag: plan.enable_demag,
        external_field: plan.external_field,
        antenna_zeeman_masks: Vec::new(),
        solved_antenna_drive_bases: Vec::new(),
        field_drives: Vec::new(),
        field_drive_geometry_masks: Vec::new(),
        mask_field_term_bases: Vec::new(),
        time_stage: Default::default(),
        current_modules: Vec::new(),
        charge_transport_plans: Vec::new(),
        spin_transport_plans: Vec::new(),
        gyromagnetic_ratio: plan.gyromagnetic_ratio,
        precision: plan.precision,
        exchange_bc: plan.exchange_bc,
        integrator: Some(fullmag_ir::IntegratorChoice::Heun),
        fixed_timestep: Some(1.0e-13),
        adaptive_timestep: None,
        field_refresh: None,
        relaxation: None,
        demag_realization: plan.demag_realization,
        air_box_config: plan.air_box_config.clone(),
        interfacial_dmi: plan.interfacial_dmi,
        rotated_interfacial_dmi: None,
        dmi_interface_normal: plan.dmi_interface_normal,
        dmi_normal_field: None,
        bulk_dmi: plan.bulk_dmi,
        dind_field: None,
        dbulk_field: None,
        temperature: None,
        current_density: None,
        stt_degree: None,
        stt_beta: None,
        stt_spin_polarization: None,
        stt_lambda: None,
        stt_epsilon_prime: None,
        stt_thickness: None,
        stt_fixed_layer_position: None,
        spin_torque_contract: None,
        has_oersted_cylinder: false,
        oersted_current: None,
        oersted_radius: None,
        oersted_center: None,
        oersted_axis: None,
        oersted_field_xyz: None,
        oersted_time_dep_kind: 0,
        oersted_time_dep_freq: 0.0,
        oersted_time_dep_phase: 0.0,
        oersted_time_dep_offset: 0.0,
        oersted_time_dep_t_on: 0.0,
        oersted_time_dep_t_off: 0.0,
        magnetoelastic: None,
        mechanics: Some(mech.clone()),
        demag_solver_policy: None,
        thermal_seed_config: None,
        oersted_realization: None,
        gpu_device_index: None,
        mfem_device_string: Some(if use_gpu { "cuda" } else { "cpu" }.to_string()),
        use_consistent_mass: None,
        mtj_interfaces: None,
        voronoi_realizations: Vec::new(),
        exchange_normal_field: None,
        allow_zero_ms: false,
        llb: None,
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn tet4_volume_m3(nodes: &[[f64; 3]], i0: u32, i1: u32, i2: u32, i3: u32) -> f64 {
    let (Some(p0), Some(p1), Some(p2), Some(p3)) = (
        nodes.get(i0 as usize),
        nodes.get(i1 as usize),
        nodes.get(i2 as usize),
        nodes.get(i3 as usize),
    ) else {
        return 0.0;
    };
    let a = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
    let b = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
    let c = [p3[0] - p0[0], p3[1] - p0[1], p3[2] - p0[2]];
    let cx = b[1] * c[2] - b[2] * c[1];
    let cy = b[2] * c[0] - b[0] * c[2];
    let cz = b[0] * c[1] - b[1] * c[0];
    ((a[0] * cx + a[1] * cy + a[2] * cz).abs()) / 6.0
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn fem_active_physical_volume_m3(mesh: &MeshIR, mesh_parts: &[fullmag_ir::FemMeshPartIR]) -> f64 {
    let mut air_markers = std::collections::HashSet::new();
    air_markers.insert(0u32);
    let mut air_ranges: Vec<(usize, usize)> = Vec::new();
    for part in mesh_parts {
        if part.role == fullmag_ir::FemMeshPartRole::Air {
            match &part.element_selector {
                fullmag_ir::FemMeshPartSelector::ElementMarkerSet { markers } => {
                    air_markers.extend(markers.iter().copied());
                }
                fullmag_ir::FemMeshPartSelector::ElementRange { start, count } => {
                    let s = *start as usize;
                    air_ranges.push((s, s.saturating_add(*count as usize)));
                }
                _ => {}
            }
        }
    }
    let mut vol_m3 = 0.0_f64;
    for (cell_idx, cell) in mesh.cells.iter().enumerate() {
        let is_air_range = air_ranges
            .iter()
            .any(|&(s, e)| cell_idx >= s && cell_idx < e);
        if is_air_range {
            continue;
        }
        if let Some(&marker) = mesh.element_markers.get(cell_idx) {
            if air_markers.contains(&marker) {
                continue;
            }
        }
        let v = cell.nodes;
        vol_m3 += match cell.cell_type {
            fullmag_ir::FemCellTypeIR::Tet4 if v.len() == 4 => {
                tet4_volume_m3(&mesh.nodes, v[0], v[1], v[2], v[3])
            }
            fullmag_ir::FemCellTypeIR::Pyramid5 if v.len() == 5 => {
                tet4_volume_m3(&mesh.nodes, v[0], v[1], v[2], v[4])
                    + tet4_volume_m3(&mesh.nodes, v[0], v[2], v[3], v[4])
            }
            fullmag_ir::FemCellTypeIR::Prism6 if v.len() == 6 => {
                tet4_volume_m3(&mesh.nodes, v[0], v[1], v[2], v[3])
                    + tet4_volume_m3(&mesh.nodes, v[1], v[2], v[3], v[5])
                    + tet4_volume_m3(&mesh.nodes, v[1], v[3], v[4], v[5])
            }
            fullmag_ir::FemCellTypeIR::Hex8 if v.len() == 8 => {
                tet4_volume_m3(&mesh.nodes, v[0], v[1], v[2], v[4])
                    + tet4_volume_m3(&mesh.nodes, v[1], v[2], v[4], v[6])
                    + tet4_volume_m3(&mesh.nodes, v[1], v[4], v[5], v[6])
                    + tet4_volume_m3(&mesh.nodes, v[0], v[2], v[3], v[4])
                    + tet4_volume_m3(&mesh.nodes, v[2], v[3], v[4], v[7])
                    + tet4_volume_m3(&mesh.nodes, v[2], v[4], v[6], v[7])
            }
            _ => 0.0,
        };
    }
    vol_m3
}

/// Execute coupled magnetoelastic FEM `FrequencyResponse` on FEM CPU (`oneMKL PARDISO mtype=13`)
/// or FEM GPU (complex `cuDSS` `CUDSS_C_64F`).
pub(crate) fn execute_fem_coupled_magnon_polaron_frequency_response(
    plan: &FemFrequencyResponsePlanIR,
    outputs: &[fullmag_ir::OutputIR],
    write_u_complex: bool,
    susceptibility: bool,
    resolved_use_gpu: Option<bool>,
    output_dir: &Path,
) -> Result<ExecutedRun, RunError> {
    if plan.precision != ExecutionPrecision::Double {
        return Err(crate::fem_coupled_spectral_pending_error());
    }
    let Some(mech) = plan.mechanical_plan.as_ref() else {
        return Err(RunError {
            message: "Coupled FEM frequency_response requires resolved mechanical_plan".to_string(),
        });
    };
    validate_harmonic_element_topology(plan, outputs)?;
    let (write_strain, write_stress) = requested_element_tensors(outputs);
    let n_parent = plan.mesh.nodes.len();
    let (u0_nodal, equilibrium_provenance) = if let Some(eq) = &plan.equilibrium_mechanics {
        crate::mechanical_equilibrium::verify_consumer(eq, &plan.equilibrium_magnetization, || {
            crate::mechanical_equilibrium::fem_domain(&plan.mesh, &plan.object_segments, &plan.mesh_parts, mech)
        })?;
        let (values, provenance) = load_and_validate_equilibrium_u0(eq, n_parent, "frequency_response")?;
        (values, Some(provenance))
    } else if plan.is_elastic_only() {
        (vec![0.0_f64; 3 * n_parent], None)
    } else {
        return Err(RunError { message: "InvalidEquilibriumMechanicalState: missing equilibrium_mechanics for coupled frequency_response".into() });
    };
    if plan.frequencies_hz.values_hz.is_empty() {
        return Err(RunError {
            message: "Coupled FEM frequency_response requires at least one frequency point"
                .to_string(),
        });
    }
    if matches!(
        plan.excitation.spatial_profile.as_ref(),
        Some(profile) if !matches!(profile, fullmag_ir::SpatialRfProfileIR::Uniform)
    ) {
        return Err(RunError {
            message: "Coupled FEM frequency_response currently supports only uniform RF excitation (excitation.spatial_profile must be omitted or uniform); fallback=none"
                .to_string(),
        });
    }

    validate_coupled_spectral_feature_support(
        "frequency_response",
        plan.fe_order,
        plan.enable_demag,
        plan.demag_realization,
        plan.interfacial_dmi,
        plan.bulk_dmi,
        mech,
    )?;
    let periodic_axis_mask = resolve_periodic_axis_mask(
        &plan.spin_wave_bc,
        &plan.mesh,
        plan.magnetostatic_bc,
        mech,
        plan.is_elastic_only(),
    )?;

    #[cfg(not(any(feature = "fem-gpu", feature = "fem-native")))]
    {
        let _ = (mech, u0_nodal, resolved_use_gpu, output_dir, periodic_axis_mask, write_u_complex, write_strain, write_stress, susceptibility);
        return Err(RunError {
            message: "Coupled FEM frequency_response requires native FEM build".to_string(),
        });
    }

    #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
    {
        let k_vecs = expand_k_sampling(plan.k_sampling.as_ref());
        if k_vecs.len() > 1 {
            return Err(RunError {
                message: format!(
                    "Coupled FEM frequency_response currently supports a single k-vector per sweep \
                     (got {} k-points in k_sampling)",
                    k_vecs.len()
                ),
            });
        }
        let use_gpu = resolved_use_gpu.unwrap_or_else(|| {
            matches!(plan.requested_device, fullmag_ir::ExecutionDevice::Gpu)
        });
        let mut fem_plan = build_fem_plan_from_frequency_response(plan, mech, use_gpu);
        let (include_damping, mech_effective) = apply_independent_sector_damping_policies(
            plan.damping_policy,
            plan.mechanical_damping_policy,
            &mut fem_plan,
            mech,
        );
        fem_plan.mechanics = Some(mech_effective.clone());
        let backend = crate::native_fem::NativeFemBackend::create_for_coupled_spectral(&fem_plan)?;
        let device_name = backend
            .device_info()
            .ok()
            .map(|info| info.name)
            .filter(|name| !name.trim().is_empty());

        let m0_soa = if plan.equilibrium_magnetization.is_empty() {
            vec![0.0_f64; 3 * n_parent]
        } else {
            magnetization_aos_to_soa(&plan.equilibrium_magnetization)
        };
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

        let req = crate::native_fem::NativeCoupledMagnonPolaronRequest {
            mesh: &plan.mesh,
            mesh_parts: &plan.mesh_parts,
            fe_order: plan.fe_order,
            mech: &mech_effective,
            m0_nodal_soa: &m0_soa,
            u0_nodal: &u0_nodal,
            k_vectors_rad_per_m: &k_vecs[..1],
            frequencies_hz: &plan.frequencies_hz.values_hz,
            target_omega_rad_s: 0.0,
            omega_min_rad_s: 0.0,
            omega_max_rad_s: 0.0,
            modal_residual_tol: 1.0e-8,
            requested_mode_count: 1,
            waveguide_2p5d_axis_z: false,
            include_damping,
            use_gpu,
            use_sylvester_inertia: false,
            periodic_axis_mask,
            susceptibility,
            h_rf_re_a_m: h_rf_re,
            h_rf_im_a_m: h_rf_im,
        };
        let resp = backend.solve_coupled_magnon_polaron_with_element_fields(&req, write_strain, write_stress)?;

        let engine_id = if use_gpu {
            "fem_native_gpu"
        } else {
            "fem_cpu_native"
        };
        let solver_model = if use_gpu {
            "coupled_magnon_polaron_cudss_c64f"
        } else {
            "coupled_magnon_polaron_mkl_pardiso_mtype13"
        };

        let write_phi_e_complex = mech.has_piezoelectricity && resp.phi_e_complex.is_some();
        let rank0_write = !crate::artifacts::is_non_zero_mpi_rank();
        let response_dir = output_dir.join("response");
        let points_dir = response_dir.join("frequency_points");
        let fd_dir = output_dir.join("frequency_domain");
        if rank0_write {
            if write_u_complex || write_strain || write_stress || write_phi_e_complex || !plan.is_elastic_only() {
                crate::mtj_sweeps::write_zarr_group(&response_dir.join("field_payloads.zarr"), None)?;
            }
            std::fs::create_dir_all(&points_dir).map_err(|err| RunError {
                message: format!("Failed to create response directory: {err}"),
            })?;
            std::fs::create_dir_all(&fd_dir).map_err(|err| RunError {
                message: format!("Failed to create frequency_domain directory: {err}"),
            })?;
        }

        let mut sweep_points = Vec::with_capacity(plan.frequencies_hz.values_hz.len());
        let mut point_paths = Vec::with_capacity(plan.frequencies_hz.values_hz.len());
        let active_volume_m3 = fem_active_physical_volume_m3(&plan.mesh, &plan.mesh_parts);

        for (fi, &freq_hz) in plan.frequencies_hz.values_hz.iter().enumerate() {
            let omega = resp.omega_re_rad_s[fi];
            let max_res = resp.max_block_residual[fi];
            let p_abs = resp.absorbed_power_w[fi];
            let p_abs_density = if active_volume_m3 > 0.0 {
                p_abs / active_volume_m3
            } else {
                0.0
            };
            let disp_amp = resp.disp_amplitude_m[fi];
            let mean_u_re = [
                resp.mean_delta_u_re_im[6 * fi],
                resp.mean_delta_u_re_im[6 * fi + 2],
                resp.mean_delta_u_re_im[6 * fi + 4],
            ];
            let mean_u_im = [
                resp.mean_delta_u_re_im[6 * fi + 1],
                resp.mean_delta_u_re_im[6 * fi + 3],
                resp.mean_delta_u_re_im[6 * fi + 5],
            ];

            let base = fi * resp.stride_doubles;
            let mut m_complex: Vec<[f64; 2]> = Vec::new();
            if !plan.is_elastic_only() {
                m_complex.reserve(2 * n_parent);
                for k in 0..(2 * n_parent) {
                    let re = resp.modes_q_u_re_im[base + 2 * k];
                    let im = resp.modes_q_u_re_im[base + 2 * k + 1];
                    m_complex.push([re, im]);
                }
            }

            let (response_amplitude, response_phase, response_component_index) = if plan.is_elastic_only() {
                let start = base + 4 * n_parent;
                crate::frequency_response::coupled_response_peak(
                    resp.modes_q_u_re_im[start..start + 6 * n_parent].chunks_exact(2).map(|p| [p[0], p[1]]),
                )?
            } else {
                crate::frequency_response::coupled_response_peak(m_complex.iter().copied())?
            };
            let rel_point_path = format!("response/frequency_points/frequency_{fi:04}.json");
            point_paths.push(rel_point_path.clone());

            let mut pt_json = serde_json::json!({
                "schema_version": "frequency_response_point.v1",
                "frequency_index": fi,
                "frequency_hz": freq_hz,
                "angular_frequency_rad_per_s": omega,
                "frequency_point_artifact_path": rel_point_path,
                "m_complex": m_complex,
                "m_complex_metadata": {"quantity_id": "q", "unit": "1", "location": "parent_mesh_node",
                    "component_basis": "local_tangent_frame", "component_order": ["q1", "q2"],
                    "complex_order": ["real", "imag"], "representation": "periodic_bloch_envelope"},
                "response_amplitude": response_amplitude,
                "response_phase": response_phase,
                "response_phase_status": if response_phase.is_some() { "defined" } else { "undefined_zero_amplitude" },
                "response_component_index": response_component_index,
                "response_component_basis": if plan.is_elastic_only() { "displacement_xyz" } else { "local_tangent_frame" },
                "absorbed_power_w": p_abs,
                "absorbed_power_density": p_abs_density,
                "active_volume_m3": active_volume_m3,
                "displacement_amplitude_m": disp_amp,
                "mean_delta_u_real_m": mean_u_re,
                "mean_delta_u_imag_m": mean_u_im,
                "max_block_residual": max_res,
                "relative_residual_l2_norm": max_res,
                "residual_l2_norm": max_res,
                "coupled_mechanics": true,
            });
            if !plan.is_elastic_only() {
                let group = format!("response/field_payloads.zarr/frequency_{fi:04}");
                let path = format!("{group}/delta_m_complex");
                let shape = [n_parent, 3, 2];
                let attrs = serde_json::json!({
                    "quantity_id": "delta_m", "unit": "1", "location": "parent_mesh_node",
                    "axes": ["parent_mesh_node", "component", "complex"], "component_basis": "global_xyz",
                    "component_order": ["x", "y", "z"], "complex_order": ["real", "imag"],
                    "representation": "periodic_bloch_envelope", "bloch_phase_convention": "exp_minus_i_k_dot_r",
                    "time_convention": "exp_plus_i_omega_t", "mesh_name": plan.mesh_name,
                    "k_rad_per_m": k_vecs[0], "frequency_hz": freq_hz, "backend_engine_id": engine_id,
                    "solver_model": solver_model,
                });
                if rank0_write {
                    let q = resp.modes_q_u_re_im.get(base..base + 4 * n_parent)
                        .ok_or_else(|| RunError { message: format!("Incomplete FEM tangent response at frequency index {fi}") })?;
                    let xyz = crate::eigen::coupled_modes::fem_cartesian_mode(&plan.equilibrium_magnetization, q)?;
                    crate::mtj_sweeps::write_zarr_group(&output_dir.join(&group), None)?;
                    crate::mtj_sweeps::write_zarr_f64_nd(&output_dir.join(&path), &shape, &xyz, Some(&attrs))?;
                }
                pt_json["delta_m_complex"] = serde_json::json!({
                    "zarr_array_path": path, "shape": shape, "unit": "1", "component_basis": "global_xyz",
                    "representation": "periodic_bloch_envelope",
                });
            }
            if let Some(record) = resp.susceptibility.get(fi) {
                crate::frequency_response::publish_coupled_susceptibility(&mut pt_json, record)?;
            }
            if write_u_complex {
                let group_path = format!("response/field_payloads.zarr/frequency_{fi:04}");
                let array_path = format!("{group_path}/u_complex");
                let shape = [n_parent, 3, 2];
                let attrs = serde_json::json!({
                    "schema_version": 1,
                    "quantity_id": "u",
                    "unit": "m",
                    "axes": ["parent_mesh_node", "component", "complex"],
                    "component_basis": "global_xyz",
                    "component_order": ["x", "y", "z"],
                    "complex_order": ["real", "imag"],
                    "representation": "periodic_bloch_envelope",
                    "bloch_phase_convention": "exp_minus_i_k_dot_r",
                    "time_convention": "exp_plus_i_omega_t",
                    "mesh_name": plan.mesh_name,
                    "frequency_hz": freq_hz,
                    "k_rad_per_m": k_vecs[0],
                    "backend_engine_id": engine_id,
                    "solver_model": solver_model,
                });
                if rank0_write {
                    let start = base + 4 * n_parent;
                    let values = resp.modes_q_u_re_im.get(start..start + 6 * n_parent)
                        .ok_or_else(|| RunError { message: format!("Missing native FEM displacement at frequency index {fi}") })?;
                    if values.iter().any(|value| !value.is_finite()) {
                        return Err(RunError { message: format!("Non-finite FEM displacement at frequency index {fi}") });
                    }
                    crate::mtj_sweeps::write_zarr_group(&output_dir.join(&group_path), None)?;
                    crate::mtj_sweeps::write_zarr_f64_nd(&output_dir.join(&array_path), &shape, values, Some(&attrs))?;
                }
                pt_json["u_complex"] = serde_json::json!({
                    "zarr_array_path": array_path,
                    "shape": shape,
                    "unit": "m",
                    "representation": "periodic_bloch_envelope",
                });
            }
            if let Some(phi_e_all) = resp
                .phi_e_complex
                .as_ref()
                .filter(|_| mech.has_piezoelectricity)
            {
                let group_path = format!("response/field_payloads.zarr/frequency_{fi:04}");
                let array_path = format!("{group_path}/phi_e_complex");
                let shape = [n_parent, 2];
                let stride = 2 * n_parent;
                let values = phi_e_all
                    .get(fi * stride..(fi + 1) * stride)
                    .ok_or_else(|| RunError {
                        message: format!(
                            "Missing native FEM piezoelectric potential at frequency index {fi}"
                        ),
                    })?;
                if values.iter().any(|value| !value.is_finite()) {
                    return Err(RunError {
                        message: format!(
                            "Non-finite FEM piezoelectric potential at frequency index {fi}"
                        ),
                    });
                }
                let max_abs_phi_e_v = values
                    .chunks_exact(2)
                    .map(|p| (p[0] * p[0] + p[1] * p[1]).sqrt())
                    .fold(0.0_f64, f64::max);
                let attrs = serde_json::json!({
                    "schema_version": 1,
                    "quantity_id": "phi_e",
                    "unit": "V",
                    "location": "parent_mesh_node",
                    "axes": ["parent_mesh_node", "complex"],
                    "complex_order": ["real", "imag"],
                    "representation": "periodic_bloch_envelope",
                    "bloch_phase_convention": "exp_minus_i_k_dot_r",
                    "time_convention": "exp_plus_i_omega_t",
                    "mesh_name": plan.mesh_name,
                    "frequency_hz": freq_hz,
                    "k_rad_per_m": k_vecs[0],
                    "backend_engine_id": engine_id,
                    "solver_model": solver_model,
                });
                if rank0_write {
                    crate::mtj_sweeps::write_zarr_group(&output_dir.join(&group_path), None)?;
                    crate::mtj_sweeps::write_zarr_f64_nd(
                        &output_dir.join(&array_path),
                        &shape,
                        values,
                        Some(&attrs),
                    )?;
                }
                pt_json["phi_e_complex"] = serde_json::json!({
                    "zarr_array_path": array_path,
                    "shape": shape,
                    "unit": "V",
                    "quantity_id": "phi_e",
                    "complex_order": ["real", "imag"],
                    "location": "parent_mesh_node",
                    "representation": "periodic_bloch_envelope",
                });
                pt_json["max_abs_phi_e_v"] = serde_json::json!(max_abs_phi_e_v);
            }
            for (name, quantity, unit, field) in [
                ("strain_complex", "eps", "1", resp.strain_complex.as_ref()),
                ("stress_complex", "sigma", "Pa", resp.stress_complex.as_ref()),
            ] {
                let Some(field) = field else { continue };
                let n_elem = plan.mesh.cells.len();
                let group = format!("response/field_payloads.zarr/frequency_{fi:04}");
                let path = format!("{group}/{name}");
                let shape = [n_elem, 6, 2];
                let attrs = serde_json::json!({
                    "quantity_id": quantity, "unit": unit, "location": "parent_mesh_element",
                    "axes": ["parent_mesh_element", "tensor_component", "complex"], "component_basis": "global_xyz",
                    "component_order": ["xx", "yy", "zz", "yz", "xz", "xy"], "complex_order": ["real", "imag"],
                    "representation": "periodic_bloch_envelope", "bloch_phase_convention": "exp_minus_i_k_dot_r",
                    "projection": "physical_element_volume_mean_at_assembly_quadrature", "inactive_elements": "zero",
                    "time_convention": "exp_plus_i_omega_t", "mesh_name": plan.mesh_name,
                    "k_rad_per_m": k_vecs[0], "frequency_hz": freq_hz, "backend_engine_id": engine_id,
                    "solver_model": solver_model,
                });
                if rank0_write {
                    let stride = 12 * n_elem;
                    crate::mtj_sweeps::write_zarr_group(&output_dir.join(&group), None)?;
                    crate::mtj_sweeps::write_zarr_f64_nd(&output_dir.join(&path), &shape,
                        &field[fi * stride..(fi + 1) * stride], Some(&attrs))?;
                }
                pt_json[name] = serde_json::json!({"zarr_array_path": path, "shape": shape,
                    "unit": unit, "location": "parent_mesh_element", "representation": "periodic_bloch_envelope"});
            }
            if rank0_write {
                std::fs::write(
                    output_dir.join(&rel_point_path),
                    serde_json::to_vec_pretty(&pt_json).map_err(|err| RunError {
                        message: format!("Failed to serialize coupled frequency point: {err}"),
                    })?,
                )
                .map_err(|err| RunError {
                    message: format!("Failed to write coupled frequency point: {err}"),
                })?;
            }
            sweep_points.push(pt_json);
        }

        let sweep_v1 = serde_json::json!({
            "schema_version": "magnetic_response_sweep.v1",
            "equilibrium_mechanics": equilibrium_provenance,
            "backend_engine_id": engine_id,
            "used_gpu": use_gpu,
            "cudss_npivots_max": resp.measured_cudss_pivots,
            "cudss_npivots_status": resp.cudss_pivot_status,
            "solver_model": solver_model,
            "damping_policy": if include_damping { "include" } else { "ignore" },
            "lane_classification": if use_gpu { "fem_gpu_cudss_coupled" } else { "fem_cpu_pardiso_coupled" },
            "matrix_layout": "congruently_scaled_3block_schur",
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
            "used_gpu": use_gpu,
            "cudss_npivots_max": resp.measured_cudss_pivots,
            "cudss_npivots_status": resp.cudss_pivot_status,
            "solver_model": solver_model,
            "coupled_mechanics": true,
            "frequency_point_artifact_paths": point_paths,
            "points": sweep_points,
        });
        let manifest = serde_json::json!({
            "schema_version": "frequency_domain_manifest.v1",
            "equilibrium_mechanics": equilibrium_provenance,
            "solve_kind": "coupled_magnon_polaron_driven_response",
            "observables": crate::frequency_response::coupled_driven_manifest_observables(plan.is_elastic_only(), susceptibility),
            "backend_engine_id": engine_id,
            "status": "ready",
            "artifacts": {
                "response_sweep_v1_path": "response/magnetic_response_sweep.v1.json",
                "response_sweep_v2_path": "response/magnetic_response_sweep.v2.json",
                "frequency_point_artifact_paths": point_paths,
            }
        });

        let sweep_v1_bytes = serde_json::to_vec_pretty(&sweep_v1).map_err(|err| RunError {
            message: format!("Failed to serialize sweep v1: {err}"),
        })?;
        let sweep_v2_bytes = serde_json::to_vec_pretty(&sweep_v2).map_err(|err| RunError {
            message: format!("Failed to serialize sweep v2: {err}"),
        })?;
        let manifest_bytes = serde_json::to_vec_pretty(&manifest).map_err(|err| RunError {
            message: format!("Failed to serialize frequency_domain manifest: {err}"),
        })?;
        if rank0_write {
            std::fs::write(response_dir.join("magnetic_response_sweep.v1.json"), &sweep_v1_bytes)
                .map_err(|err| RunError {
                    message: format!("Failed to write magnetic_response_sweep.v1.json: {err}"),
                })?;
            std::fs::write(response_dir.join("magnetic_response_sweep.v2.json"), &sweep_v2_bytes)
                .map_err(|err| RunError {
                    message: format!("Failed to write magnetic_response_sweep.v2.json: {err}"),
                })?;
            std::fs::write(fd_dir.join("manifest.v1.json"), &manifest_bytes).map_err(|err| {
                RunError {
                    message: format!("Failed to write frequency_domain/manifest.v1.json: {err}"),
                }
            })?;
        }

        let build_info = if use_gpu {
            Some(crate::native_fem::strict_gpu_runtime_build_info()?)
        } else {
            crate::native_fem::strict_gpu_runtime_build_info().ok()
        };

        Ok(ExecutedRun {
            result: RunResult {
                status: RunStatus::Completed,
                steps: vec![StepStats {
                    step: plan.frequencies_hz.values_hz.len() as u64,
                    time: 0.0,
                    dt: 0.0,
                    ..StepStats::default()
                }],
                final_magnetization: plan.equilibrium_magnetization.clone(),
                completion: Some(crate::relaxation::resolve_stage_completion(
                    RunStatus::Completed,
                    None,
                    crate::relaxation::RelaxationCompletionMetrics::default(),
                )),
            },
            initial_magnetization: plan.equilibrium_magnetization.clone(),
            field_snapshots: Vec::new(),
            field_snapshot_count: 0,
            auxiliary_artifacts: Vec::new(),
            provenance: ExecutionProvenance {
                execution_engine: engine_id.to_string(),
                device_name,
                precision: "double".to_string(),
                mfem_version: build_info.as_ref().map(|b| b.mfem_version.clone()),
                hypre_version: build_info.as_ref().map(|b| b.hypre_version.clone()),
                uses_cuda_kernels: use_gpu.then_some(true),
                resolved_linear_solver: Some(solver_model.to_string()),
                demag_operator_kind: plan
                    .enable_demag
                    .then(|| "coupled_magnon_polaron_dynamic_poisson".to_string()),
                piezoelectric_telemetry: mech.has_piezoelectricity.then(|| {
                    let max_abs_phi_e_v = resp
                        .phi_e_complex
                        .as_ref()
                        .map(|vals| {
                            vals.chunks_exact(2)
                                .map(|p| (p[0] * p[0] + p[1] * p[1]).sqrt())
                                .fold(0.0_f64, f64::max)
                        })
                        .unwrap_or(0.0);
                    let max_res = resp
                        .max_block_residual
                        .iter()
                        .copied()
                        .fold(0.0_f64, f64::max);
                    crate::types::PiezoelectricExecutionTelemetry {
                        piezo_active: true,
                        potential_order: mech.potential_order,
                        potential_dofs: n_parent as u64,
                        floating_electrode_dofs: mech.floating_electrode_count as u64,
                        e_elec_j: 0.0,
                        h_piezo_j: 0.0,
                        gauss_residual_norm: max_res,
                        max_abs_phi_e_v,
                    }
                }),
                ..ExecutionProvenance::default()
            },
        })
    }
}

/// Execute coupled magnetoelastic FEM `Eigenmodes` on FEM CPU (`SLEPc EPS_GNHEP` + parallel
/// `MUMPS` Sylvester inertia) or FEM GPU (complex `cuDSS` `CUDSS_C_64F` Block-Ritz).
pub(crate) fn execute_fem_coupled_magnon_polaron_eigen(
    plan: &FemEigenPlanIR,
    use_gpu: bool,
    outputs: &[fullmag_ir::OutputIR],
) -> Result<ExecutedRun, RunError> {
    if plan.precision != ExecutionPrecision::Double {
        return Err(crate::fem_coupled_spectral_pending_error());
    }
    let Some(mech) = plan.mechanical_plan.as_ref() else {
        return Err(RunError {
            message: "Coupled FEM eigenmodes requires resolved mechanical_plan".to_string(),
        });
    };
    let n_parent = plan.mesh.nodes.len();
    let (u0_nodal, equilibrium_provenance) = if let Some(eq) = &plan.equilibrium_mechanics {
        crate::mechanical_equilibrium::verify_consumer(eq, &plan.equilibrium_magnetization, || {
            crate::mechanical_equilibrium::fem_domain(&plan.mesh, &plan.object_segments, &plan.mesh_parts, mech)
        })?;
        let (values, provenance) = load_and_validate_equilibrium_u0(eq, n_parent, "eigenmodes")?;
        (values, Some(provenance))
    } else if plan.is_elastic_only() {
        (vec![0.0_f64; 3 * n_parent], None)
    } else {
        return Err(RunError { message: "InvalidEquilibriumMechanicalState: missing equilibrium_mechanics for coupled eigenmodes".into() });
    };

    validate_coupled_spectral_feature_support(
        "eigenmodes",
        plan.fe_order,
        plan.enable_demag,
        plan.demag_realization,
        plan.interfacial_dmi,
        plan.bulk_dmi,
        mech,
    )?;
    if !plan.bias_field_samples.is_empty() {
        return Err(RunError {
            message: "Coupled FEM magnon-polaron eigenmodes does not yet support bias_field_sweep"
                .to_string(),
        });
    }
    let periodic_axis_mask = resolve_periodic_axis_mask(
        &plan.spin_wave_bc,
        &plan.mesh,
        plan.magnetostatic_bc,
        mech,
        plan.is_elastic_only(),
    )?;

    #[cfg(not(any(feature = "fem-gpu", feature = "fem-native")))]
    {
        let _ = (mech, u0_nodal, use_gpu, outputs, periodic_axis_mask);
        return Err(RunError {
            message: "Coupled FEM eigenmodes requires native FEM build".to_string(),
        });
    }

    #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
    {
        let mut fem_plan = build_fem_plan_from_eigen(plan, mech, use_gpu);
        let (include_damping, mech_effective) = apply_independent_sector_damping_policies(
            plan.damping_policy,
            plan.mechanical_damping_policy,
            &mut fem_plan,
            mech,
        );
        fem_plan.mechanics = Some(mech_effective.clone());
        let backend = crate::native_fem::NativeFemBackend::create_for_coupled_spectral(&fem_plan)?;
        let device_name = backend
            .device_info()
            .ok()
            .map(|info| info.name)
            .filter(|name| !name.trim().is_empty());

        let m0_soa = if plan.equilibrium_magnetization.is_empty() {
            vec![0.0_f64; 3 * n_parent]
        } else {
            magnetization_aos_to_soa(&plan.equilibrium_magnetization)
        };
        let samples = crate::eigen::expand_k_sampling(plan.k_sampling.as_ref())
            .map_err(|message| RunError { message })?;
        let k_vecs: Vec<_> = samples.iter().map(|sample| sample.k_vector).collect();
        let two_pi = 2.0 * std::f64::consts::PI;
        let (target_omega, omega_min, omega_max, use_sylvester) = match &plan.target {
            EigenTargetIR::Lowest => (0.0, 0.0, 0.0, false),
            EigenTargetIR::Nearest { frequency_hz } => (two_pi * *frequency_hz, 0.0, 0.0, false),
            EigenTargetIR::FrequencyWindow {
                frequency_min_hz,
                frequency_max_hz,
            } => (
                two_pi * 0.5 * (*frequency_min_hz + *frequency_max_hz),
                two_pi * *frequency_min_hz,
                two_pi * *frequency_max_hz,
                !include_damping,
            ),
        };
        let n_req = plan.count.max(1);
        let req = crate::native_fem::NativeCoupledMagnonPolaronRequest {
            mesh: &plan.mesh,
            mesh_parts: &plan.mesh_parts,
            fe_order: plan.fe_order,
            mech: &mech_effective,
            m0_nodal_soa: &m0_soa,
            u0_nodal: &u0_nodal,
            k_vectors_rad_per_m: &k_vecs,
            frequencies_hz: &[],
            target_omega_rad_s: target_omega,
            omega_min_rad_s: omega_min,
            omega_max_rad_s: omega_max,
            modal_residual_tol: 1.0e-8,
            requested_mode_count: n_req,
            waveguide_2p5d_axis_z: false,
            include_damping,
            use_gpu,
            use_sylvester_inertia: use_sylvester,
            periodic_axis_mask,
            susceptibility: false,
            h_rf_re_a_m: [0.0; 3],
            h_rf_im_a_m: [0.0; 3],
        };
        let resp = backend.solve_coupled_magnon_polaron_ext(&req)?;

        let engine_id = if use_gpu {
            "fem_eigen_native_gpu"
        } else {
            "fem_eigen_cpu_baseline"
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
            for (flat, &omega) in resp.omega_re_rad_s.iter().enumerate() {
                if omega > 0.0 {
                    let ki = flat / n_req as usize;
                    let mi = flat % n_req as usize;
                    ids.push((SampleModeId::new(ki, mi), resp.branch_ids[flat] as usize));
                }
            }
            Some(select_coupled_mode_fields(&samples, outputs, &ids)
                .map_err(|err| RunError { message: err.to_string() })?)
        } else {
            None
        };
        let mesh_identity = if field_selection.is_some() {
            serde_json::json!({
                "mesh_id": plan.mesh_name,
                "mesh_generation_id": crate::types::fem_eigen_mesh_generation_id(plan),
                "topology_fingerprint": plan.mesh.mixed_topology_fingerprint_v3().map_err(|message| RunError { message })?,
                "indexing": "full_domain_node_order", "node_count": n_parent,
            })
        } else {
            serde_json::Value::Null
        };
        for (ki, kvec) in k_vecs.iter().enumerate() {
            let mut sample_modes = Vec::new();
            for mi in 0..(n_req as usize) {
                let flat = ki * (n_req as usize) + mi;
                let w_re = resp.omega_re_rad_s[flat];
                if !(w_re > 0.0) {
                    continue;
                }
                let w_im = resp.omega_im_rad_s[flat];
                let freq_hz = w_re / two_pi;
                let chi_ph = resp.hybridization_chi_ph[flat].clamp(0.0, 1.0);
                let max_res = resp.max_block_residual[flat];
                let b_id = resp.branch_ids[flat];
                let (pol_x, pol_y, pol_z) = if resp.stride_doubles >= 10 * n_parent {
                    let u_base = flat * resp.stride_doubles + 4 * n_parent;
                    let mut ex = 0.0_f64;
                    let mut ey = 0.0_f64;
                    let mut ez = 0.0_f64;
                    if u_base + 6 * n_parent <= resp.modes_q_u_re_im.len() {
                        for pv in 0..n_parent {
                            let xr = resp.modes_q_u_re_im[u_base + 6 * pv];
                            let xi = resp.modes_q_u_re_im[u_base + 6 * pv + 1];
                            let yr = resp.modes_q_u_re_im[u_base + 6 * pv + 2];
                            let yi = resp.modes_q_u_re_im[u_base + 6 * pv + 3];
                            let zr = resp.modes_q_u_re_im[u_base + 6 * pv + 4];
                            let zi = resp.modes_q_u_re_im[u_base + 6 * pv + 5];
                            ex += xr * xr + xi * xi;
                            ey += yr * yr + yi * yi;
                            ez += zr * zr + zi * zi;
                        }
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
                    let stride = resp.stride_doubles;
                    let payload = &resp.modes_q_u_re_im[flat * stride..(flat + 1) * stride];
                    crate::eigen::coupled_modes::write_fem_mode(
                        &mut aux_artifacts, &mut mode_obj, ki, mi, n_parent,
                        &plan.equilibrium_magnetization, payload, &mesh_identity, plan.is_elastic_only(),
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
            "coupled_mechanics": true,
            "congruently_scaled": true,
            "mode_count": all_modes.len(),
            "modes": all_modes,
            "samples": samples_json,
        });
        let solver_diag = serde_json::json!({
            "schema_version": "eigen_solver_diagnostics.v1",
            "branch_tracking_metric": "assembled_magnetic_and_mechanical_mass",
            "branch_tracking_omega_ref_rad_s": resp.tracking_omega_ref_rad_s,
            "status": "ready",
            "backend_engine_id": engine_id,
            "cudss_npivots_max": resp.measured_cudss_pivots,
            "cudss_npivots_status": resp.cudss_pivot_status,
            "coupled_mechanics": true,
            "mode_count_found": resp.mode_count_found,
        });
        let manifest = serde_json::json!({
            "schema_version": "frequency_domain_manifest.v1",
            "equilibrium_mechanics": equilibrium_provenance,
            "solve_kind": "coupled_magnon_polaron_modal_eigen",
            "backend_engine_id": engine_id,
            "artifacts": {
                "spectrum_v2_path": "eigen/spectrum.v2.json",
                "dispersion_csv_path": "eigen/dispersion.csv",
                "solver_diagnostics_path": "eigen/diagnostics/solver.v1.json",
                "mode_metadata_paths": mode_metadata_paths,
            }
        });

        let spectrum_bytes = serde_json::to_vec_pretty(&spectrum_v2).map_err(|err| RunError {
            message: format!("Failed to serialize coupled eigen spectrum: {err}"),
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

        let build_info = if use_gpu {
            Some(crate::native_fem::strict_gpu_runtime_build_info()?)
        } else {
            crate::native_fem::strict_gpu_runtime_build_info().ok()
        };
        let solver_model = if use_gpu {
            "coupled_magnon_polaron_gpu_cudss_block_ritz"
        } else {
            "coupled_magnon_polaron_cpu_slepc_gnhep"
        };

        Ok(ExecutedRun {
            result: RunResult {
                status: RunStatus::Completed,
                steps: vec![StepStats {
                    step: resp.mode_count_found as u64,
                    time: 0.0,
                    dt: 0.0,
                    ..StepStats::default()
                }],
                final_magnetization: plan.equilibrium_magnetization.clone(),
                completion: Some(crate::relaxation::resolve_stage_completion(
                    RunStatus::Completed,
                    None,
                    crate::relaxation::RelaxationCompletionMetrics::default(),
                )),
            },
            initial_magnetization: plan.equilibrium_magnetization.clone(),
            field_snapshots: Vec::new(),
            field_snapshot_count: 0,
            auxiliary_artifacts: aux_artifacts,
            provenance: ExecutionProvenance {
                execution_engine: engine_id.to_string(),
                device_name,
                precision: "double".to_string(),
                mfem_version: build_info.as_ref().map(|b| b.mfem_version.clone()),
                hypre_version: build_info.as_ref().map(|b| b.hypre_version.clone()),
                uses_cuda_kernels: use_gpu.then_some(true),
                resolved_linear_solver: Some(solver_model.to_string()),
                demag_operator_kind: plan
                    .enable_demag
                    .then(|| "coupled_magnon_polaron_dynamic_poisson".to_string()),
                piezoelectric_telemetry: mech.has_piezoelectricity.then(|| {
                    let max_abs_phi_e_v = resp
                        .phi_e_complex
                        .as_ref()
                        .map(|vals| {
                            vals.chunks_exact(2)
                                .map(|p| (p[0] * p[0] + p[1] * p[1]).sqrt())
                                .fold(0.0_f64, f64::max)
                        })
                        .unwrap_or(0.0);
                    let max_res = resp
                        .max_block_residual
                        .iter()
                        .copied()
                        .fold(0.0_f64, f64::max);
                    crate::types::PiezoelectricExecutionTelemetry {
                        piezo_active: true,
                        potential_order: mech.potential_order,
                        potential_dofs: n_parent as u64,
                        floating_electrode_dofs: mech.floating_electrode_count as u64,
                        e_elec_j: 0.0,
                        h_piezo_j: 0.0,
                        gauss_residual_norm: max_res,
                        max_abs_phi_e_v,
                    }
                }),
                ..ExecutionProvenance::default()
            },
        })
    }
}

#[cfg(test)]
mod harmonic_element_tests {
    use super::*;

    #[test]
    fn only_air_transition_pyramids_are_allowed_in_harmonic_element_fields() {
        use fullmag_ir::FemCellTypeIR::{Hex8, Prism6, Pyramid5, Tet4};
        let cells = [Hex8, Pyramid5, Prism6, Tet4];
        let materials = [14, 17].into_iter().collect();
        validate_harmonic_cell_roles(&cells, &[14, 0, 17, 14], &materials).unwrap();
        let err = validate_harmonic_cell_roles(&cells, &[14, 17, 17, 14], &materials).unwrap_err();
        assert!(err.message.contains("Pyramid5 element 1") && err.message.contains("marker 17"));
    }
}
