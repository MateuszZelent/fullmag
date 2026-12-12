//! Strict lowering for the finite-k TW-Bloch-S2 FEM CPU waveguide carrier.
//!
//! The accepted model is intentionally narrow: static exchange, optional
//! finite-air cross-section Dirichlet demagnetization, uniform Zeeman bias,
//! and regionwise constant Ms/A/K1/anisotropy axes. Spatial material fields
//! are accepted only when they are exactly constant; this module never samples
//! them at element centroids and presents that as a P1 realization.

use fullmag_ir::waveguide_mesh::{
    WaveguideCrossSectionBoundaryComponentIR, WaveguideCrossSectionEdgeIR,
    WaveguideCrossSectionLoopKindIR, WaveguideCrossSectionMeshIR, WaveguideCrossSectionRegionIR,
};
use fullmag_ir::{
    BackendTarget, DynamicsIR, EnergyTermIR, ExecutionPrecision, FemWaveguideOrbitPlanIR,
    MaterialIR, MaterialParameterFieldIR, MaterialParameterNameIR, NonlinearOrbitMethodIR,
    NonlinearOrbitRegimeIR, NonlinearWaveguideRequestIR, ObjectRegionIR, PhysicsObjectTypeIR,
    ProblemIR, RequestedFemDemagIR, StudyIR, WaveguideMagnetostaticBoundaryConditionIR,
};
use std::collections::{BTreeMap, BTreeSet};

const MU0_H_PER_M: f64 = 4.0 * std::f64::consts::PI * 1.0e-7;
const REFERENCE_MAGNETIZATION_NORM_TOLERANCE: f64 = 1.0e-10;

#[derive(Debug, Clone, Copy)]
struct RegionCoefficients {
    ms_a_per_m: f64,
    exchange_j_per_m: f64,
    damping: f64,
    ku1_j_per_m3: f64,
    axis_xyz: [f64; 3],
}

#[derive(Debug)]
struct StaticTerms {
    exchange_enabled: bool,
    demag_enabled: bool,
    bias_field_a_per_m: [f64; 3],
}

/// Lower one authored nonlinear waveguide request onto the conservative P1
/// provider contract. The caller owns backend dispatch; this function rejects
/// every request that cannot be represented without physics loss.
pub(crate) fn resolve(
    problem: &ProblemIR,
    request: &NonlinearWaveguideRequestIR,
) -> Result<FemWaveguideOrbitPlanIR, Vec<String>> {
    let mut errors = Vec::new();
    let gamma0_m_per_a_s = match &problem.study {
        StudyIR::NonlinearDispersion {
            dynamics, orbit, ..
        } => {
            if orbit.method != NonlinearOrbitMethodIR::TwBlochS2 {
                errors.push("nonlinear waveguide lowering requires method=tw_bloch_s2".to_string());
            }
            if orbit.regime != NonlinearOrbitRegimeIR::ConservativeNnm {
                errors.push(
                    "nonlinear waveguide lowering requires regime=conservative_nnm".to_string(),
                );
            }
            if orbit.waveguide.as_deref() != Some(request) {
                errors.push(
                    "nonlinear waveguide request does not match study.orbit.waveguide".to_string(),
                );
            }
            if orbit.action_target_j_s.is_some() {
                errors.push("TW-Bloch-S2 uses waveguide.action_target_j_s_per_m".to_string());
            }
            match dynamics {
                DynamicsIR::Llg {
                    gyromagnetic_ratio, ..
                } if gyromagnetic_ratio.is_finite() && *gyromagnetic_ratio > 0.0 => {
                    *gyromagnetic_ratio
                }
                DynamicsIR::Llg { .. } => {
                    errors.push(
                        "nonlinear waveguide gyromagnetic_ratio must be finite and positive"
                            .to_string(),
                    );
                    0.0
                }
            }
        }
        _ => {
            errors.push(
                "nonlinear waveguide lowering requires a nonlinear_dispersion study".to_string(),
            );
            return Err(errors);
        }
    };

    match problem.backend_policy.requested_backend {
        BackendTarget::Auto | BackendTarget::Fem => {}
        other => errors.push(format!(
            "TW-Bloch-S2 requires FEM CPU; requested backend '{}' is unsupported",
            other.as_str()
        )),
    }
    if problem.backend_policy.execution_precision != ExecutionPrecision::Double {
        errors.push("TW-Bloch-S2 requires FP64 execution".to_string());
    }
    match crate::util::runtime_device_request(problem) {
        None | Some("auto") | Some("cpu") => {}
        Some("gpu" | "cuda") => errors.push(
            "TW-Bloch-S2 requires FEM CPU and cannot silently fall back from a GPU request"
                .to_string(),
        ),
        Some(device) => errors.push(format!(
            "TW-Bloch-S2 supports only runtime device auto or cpu, got '{device}'"
        )),
    }
    if request
        .action_target_j_s_per_m
        .is_some_and(|value| !value.is_finite() || value <= 0.0)
    {
        errors.push("waveguide.action_target_j_s_per_m must be finite and positive".to_string());
    }

    let validated_frame = match fullmag_ir::validate_waveguide_frame(request.frame) {
        Ok(frame) => frame,
        Err(error) => {
            errors.push(format!("invalid nonlinear waveguide frame: {error}"));
            return Err(errors);
        }
    };
    let signed_k = match validated_frame.project_global_k(request.k_vector_rad_per_m) {
        Ok(k) => k.signed_k_rad_per_m(),
        Err(error) => {
            errors.push(format!("invalid nonlinear waveguide axial k: {error}"));
            return Err(errors);
        }
    };

    if let Err(error) = fullmag_ir::waveguide_mesh_contours::validate_waveguide_mesh_contours(
        &request.cross_section_mesh,
    ) {
        errors.push(format!(
            "invalid nonlinear waveguide cross-section mesh: {error}"
        ));
        return Err(errors);
    }
    // The contour gate composes element, incidence, embedding, orientation,
    // and nesting validation; all subsequent topology reads use this validated mesh.
    let static_terms = resolve_static_terms(problem, request, &mut errors);
    validate_other_physics(problem, &mut errors);

    let mesh = &request.cross_section_mesh;
    let region_is_magnetic = mesh
        .regions
        .iter()
        .map(|region| {
            (
                mesh_region_id(region).to_string(),
                is_magnetic_region(region),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let magnetic_mesh_region_ids = mesh
        .regions
        .iter()
        .filter_map(|region| match region {
            WaveguideCrossSectionRegionIR::Magnetic { region_id, .. } => Some(region_id.clone()),
            WaveguideCrossSectionRegionIR::Air { .. } => None,
        })
        .collect::<BTreeSet<_>>();
    let magnetic_object_ids = mesh
        .regions
        .iter()
        .filter_map(|region| match region {
            WaveguideCrossSectionRegionIR::Magnetic { object_id, .. } => Some(object_id.as_str()),
            WaveguideCrossSectionRegionIR::Air { .. } => None,
        })
        .collect::<BTreeSet<_>>();
    validate_mesh_registry_coverage(
        problem,
        &magnetic_mesh_region_ids,
        &magnetic_object_ids,
        &mut errors,
    );

    let mut coefficients_by_region = BTreeMap::<String, RegionCoefficients>::new();
    for region in &mesh.regions {
        let WaveguideCrossSectionRegionIR::Magnetic {
            region_id,
            object_id,
            material_id,
        } = region
        else {
            continue;
        };
        match resolve_region_coefficients(problem, region_id, object_id, material_id) {
            Ok(coefficients) => {
                if coefficients.damping != 0.0 {
                    errors.push(format!(
                        "nonlinear waveguide region '{region_id}' requires zero Gilbert damping"
                    ));
                }
                coefficients_by_region.insert(region_id.clone(), coefficients);
            }
            Err(error) => errors.push(format!("nonlinear waveguide region '{region_id}': {error}")),
        }
    }

    let active_nodes = magnetic_node_mask(mesh, &region_is_magnetic);
    if request.reference_m_xyz.len() != mesh.nodes_uv_m.len() {
        errors.push(format!(
            "waveguide.reference_m_xyz must contain one vector per cross-section node: expected {}, got {}",
            mesh.nodes_uv_m.len(),
            request.reference_m_xyz.len()
        ));
    } else {
        for (node_index, (&active, magnetization)) in active_nodes
            .iter()
            .zip(request.reference_m_xyz.iter())
            .enumerate()
        {
            if !magnetization.iter().all(|value| value.is_finite()) {
                errors.push(format!(
                    "waveguide.reference_m_xyz[{node_index}] must be finite"
                ));
                continue;
            }
            if active {
                let norm = magnetization[0]
                    .hypot(magnetization[1])
                    .hypot(magnetization[2]);
                if !norm.is_finite() || (norm - 1.0).abs() > REFERENCE_MAGNETIZATION_NORM_TOLERANCE
                {
                    errors.push(format!(
                        "waveguide.reference_m_xyz[{node_index}] must be normalized on active magnetic nodes"
                    ));
                }
            } else if magnetization.iter().any(|value| *value != 0.0) {
                errors.push(format!(
                    "waveguide.reference_m_xyz[{node_index}] must be zero on inactive air-only nodes"
                ));
            }
        }
    }

    if !errors.is_empty() {
        return Err(errors);
    }

    let static_terms = static_terms.expect("errors are returned before consuming static terms");
    let mut magnetic_element_mask = Vec::with_capacity(mesh.triangles.len());
    let mut ms_a_per_m_by_element = Vec::with_capacity(mesh.triangles.len());
    let mut exchange_j_per_m_by_element = Vec::with_capacity(mesh.triangles.len());
    let mut uniaxial_k1_j_per_m3_by_element = Vec::with_capacity(mesh.triangles.len());
    let mut uniaxial_axis_xyz_by_element = Vec::with_capacity(mesh.triangles.len());
    let mut triangles = Vec::with_capacity(mesh.triangles.len());

    for triangle in &mesh.triangles {
        let nodes = match triangle.nodes.map(u32::try_from) {
            [Ok(first), Ok(second), Ok(third)] => [first, second, third],
            _ => {
                return Err(vec![
                    "waveguide node index exceeds provider u32 range".to_string()
                ]);
            }
        };
        triangles.push(nodes);
        if region_is_magnetic
            .get(&triangle.region_id)
            .copied()
            .unwrap_or(false)
        {
            let coefficients = coefficients_by_region
                .get(&triangle.region_id)
                .expect("validated magnetic region must have resolved material coefficients");
            magnetic_element_mask.push(1);
            ms_a_per_m_by_element.push(coefficients.ms_a_per_m);
            exchange_j_per_m_by_element.push(if static_terms.exchange_enabled {
                coefficients.exchange_j_per_m
            } else {
                0.0
            });
            uniaxial_k1_j_per_m3_by_element.push(coefficients.ku1_j_per_m3);
            uniaxial_axis_xyz_by_element.push(coefficients.axis_xyz);
        } else {
            magnetic_element_mask.push(0);
            ms_a_per_m_by_element.push(0.0);
            exchange_j_per_m_by_element.push(0.0);
            uniaxial_k1_j_per_m3_by_element.push(0.0);
            uniaxial_axis_xyz_by_element.push([0.0, 0.0, 1.0]);
        }
    }

    let outer_dirichlet_edges = if static_terms.demag_enabled {
        resolve_exact_outer_air_edges(mesh, request.magnetostatic_bc.as_ref())
            .map_err(|error| vec![error])?
    } else {
        Vec::new()
    };

    Ok(FemWaveguideOrbitPlanIR {
        frame: request.frame,
        nodes_uv_m: mesh.nodes_uv_m.clone(),
        triangles,
        magnetic_element_mask,
        outer_dirichlet_edges,
        ms_a_per_m_by_element,
        exchange_j_per_m_by_element,
        uniaxial_k1_j_per_m3_by_element,
        uniaxial_axis_xyz_by_element,
        bias_field_a_per_m: static_terms.bias_field_a_per_m,
        gamma0_m_per_a_s,
        demag_enabled: static_terms.demag_enabled,
        wave_number_rad_per_m: signed_k,
        reference_m_xyz: request.reference_m_xyz.clone(),
    })
}

fn resolve_static_terms(
    problem: &ProblemIR,
    request: &NonlinearWaveguideRequestIR,
    errors: &mut Vec<String>,
) -> Option<StaticTerms> {
    let mut exchange_count = 0usize;
    let mut demag_realization = None;
    let mut zeeman = None;

    for term in &problem.energy_terms {
        match term {
            EnergyTermIR::Exchange => exchange_count += 1,
            EnergyTermIR::Demag { realization } => {
                if demag_realization.replace(*realization).is_some() {
                    errors.push("Demag is declared more than once".to_string());
                }
            }
            EnergyTermIR::Zeeman { b } => {
                if zeeman.replace(*b).is_some() {
                    errors.push("Zeeman is declared more than once".to_string());
                }
            }
            other => errors.push(format!(
                "TW-Bloch-S2 cannot lower energy term '{other:?}'; only Exchange, Demag with exact finite-air Dirichlet, and one uniform Zeeman term are supported"
            )),
        }
    }
    if exchange_count > 1 {
        errors.push("Exchange is declared more than once".to_string());
    }

    let demag_enabled = demag_realization.is_some();
    match (demag_enabled, request.magnetostatic_bc.as_ref()) {
        (false, None) => {}
        (true, Some(WaveguideMagnetostaticBoundaryConditionIR::FiniteAirCrossSectionDirichlet { .. })) => {
            if demag_realization.is_some_and(|realization| {
                !matches!(
                    realization,
                    RequestedFemDemagIR::Auto | RequestedFemDemagIR::PoissonDirichlet
                )
            }) {
                errors.push(
                    "TW-Bloch-S2 supports only the finite-air cross-section Dirichlet demag realization"
                        .to_string(),
                );
            }
        }
        (true, None) => errors.push(
            "Demag requires an explicit finite-air cross-section Dirichlet boundary; use no Demag term to disable it"
                .to_string(),
        ),
        (false, Some(_)) => errors.push(
            "waveguide.magnetostatic_bc requires an enabled Demag energy term; omit both to disable demag explicitly"
                .to_string(),
        ),
    }

    let bias_field_a_per_m = match zeeman {
        Some(b) if b.iter().all(|value| value.is_finite()) => {
            let h = b.map(|value| value / MU0_H_PER_M);
            if h.iter().all(|value| value.is_finite()) {
                h
            } else {
                errors.push("Zeeman field is not representable as finite H [A/m]".to_string());
                [0.0; 3]
            }
        }
        Some(_) => {
            errors.push("Zeeman induction must contain finite values".to_string());
            [0.0; 3]
        }
        None => [0.0; 3],
    };

    if errors.is_empty() {
        Some(StaticTerms {
            exchange_enabled: exchange_count == 1,
            demag_enabled,
            bias_field_a_per_m,
        })
    } else {
        None
    }
}

fn validate_other_physics(problem: &ProblemIR, errors: &mut Vec<String>) {
    if problem.couplings.iter().any(|coupling| coupling.enabled) {
        errors.push(
            "TW-Bloch-S2 does not support inter-object or inter-region magnetic couplings"
                .to_string(),
        );
    }
    if problem
        .magnetization_constraints
        .iter()
        .any(|constraint| constraint.frozen_spins().enabled)
    {
        errors.push("TW-Bloch-S2 does not support frozen-spin constraints".to_string());
    }
    if problem
        .field_drives
        .iter()
        .any(|drive| crate::util::field_drive_is_active(drive, problem))
        || problem.mask_field_drives.iter().any(|drive| drive.enabled)
    {
        errors.push(
            "TW-Bloch-S2 requires static Zeeman energy fields; active regional or masked field drives are unsupported"
                .to_string(),
        );
    }
    if !problem.current_modules.is_empty()
        || !problem.spin_torque_modules.is_empty()
        || !problem.spin_transport_modules.is_empty()
        || problem.current_density.is_some()
        || problem.stt_degree.is_some()
        || problem.stt_beta.is_some()
        || problem.stt_spin_polarization.is_some()
        || problem.stt_lambda.is_some()
        || problem.stt_epsilon_prime.is_some()
        || problem.stt_thickness.is_some()
        || problem.stt_fixed_layer_position.is_some()
    {
        errors.push(
            "TW-Bloch-S2 does not support current, spin-torque, or spin-transport terms"
                .to_string(),
        );
    }
    if problem
        .temperature
        .is_some_and(|temperature| temperature != 0.0)
    {
        errors.push("TW-Bloch-S2 requires zero temperature".to_string());
    }
    if problem
        .magnets
        .iter()
        .any(|magnet| magnet.absorbing_boundary.is_some())
    {
        errors.push(
            "TW-Bloch-S2 does not support absorbing boundaries in a conservative orbit".to_string(),
        );
    }
    if !problem.interfacial_anisotropies.is_empty() {
        errors.push("TW-Bloch-S2 does not support interfacial anisotropy terms".to_string());
    }
    if !problem.exchange_bias_interfaces.is_empty() {
        errors.push("TW-Bloch-S2 does not support exchange-bias interface terms".to_string());
    }
}

fn validate_mesh_registry_coverage(
    problem: &ProblemIR,
    magnetic_mesh_region_ids: &BTreeSet<String>,
    magnetic_object_ids: &BTreeSet<&str>,
    errors: &mut Vec<String>,
) {
    let mut aliases_by_magnet = Vec::<BTreeSet<String>>::new();
    let mut seen_magnet_ids = BTreeSet::<String>::new();

    for magnet in &problem.magnets {
        let Some(object_id) = magnet.object_id.as_deref() else {
            errors.push(format!(
                "magnet '{}' requires an authored stable object_id for waveguide binding",
                magnet.name
            ));
            continue;
        };
        if !seen_magnet_ids.insert(object_id.to_string()) {
            errors.push(format!(
                "multiple magnets resolve to object_id '{object_id}'"
            ));
        }
        if !magnetic_object_ids.contains(object_id) {
            errors.push(format!(
                "magnet object_id '{object_id}' is not represented by the waveguide mesh"
            ));
        }
        match resolve_magnet_base_region(problem, magnet, object_id) {
            Ok((_, aliases)) => aliases_by_magnet.push(aliases),
            Err(error) => errors.push(format!("magnet object_id '{object_id}': {error}")),
        }
    }

    for object_id in magnetic_object_ids {
        if !seen_magnet_ids.contains(*object_id) {
            errors.push(format!(
                "waveguide mesh object_id '{object_id}' has no matching ProblemIR magnet"
            ));
        }
    }

    for region in problem
        .object_regions
        .iter()
        .filter(|region| region.enabled)
    {
        let belongs_to_magnet = aliases_by_magnet
            .iter()
            .any(|aliases| aliases.contains(&region.owner_object));
        if belongs_to_magnet && !magnetic_mesh_region_ids.contains(&region.region_id) {
            errors.push(format!(
                "enabled magnetic object region '{}' is missing from the waveguide mesh",
                region.region_id
            ));
        }
    }
}

fn resolve_magnet_base_region<'a>(
    problem: &'a ProblemIR,
    magnet: &'a fullmag_ir::MagnetIR,
    object_id: &str,
) -> Result<(&'a fullmag_ir::RegionIR, BTreeSet<String>), String> {
    if magnet.object_id.as_deref() != Some(object_id) || object_id.trim().is_empty() {
        return Err("waveguide binding requires the exact authored MagnetIR object_id".to_string());
    }

    let base_regions = problem
        .regions
        .iter()
        .filter(|region| region.name == magnet.region)
        .collect::<Vec<_>>();
    if base_regions.len() != 1 {
        return Err(format!(
            "magnet region '{}' must bind to exactly one base ProblemIR region, found {}",
            magnet.region,
            base_regions.len()
        ));
    }
    let base_region = base_regions[0];
    let geometry_matches = problem
        .geometry
        .entries
        .iter()
        .filter(|entry| entry.name() == base_region.geometry)
        .count();
    if geometry_matches != 1 {
        return Err(format!(
            "base region '{}' geometry '{}' must resolve exactly once",
            base_region.name, base_region.geometry
        ));
    }

    let physics_objects = problem
        .physics_objects
        .iter()
        .filter(|object| object.object_id == object_id)
        .collect::<Vec<_>>();
    if physics_objects.len() > 1 {
        return Err(format!(
            "physics_objects contains multiple rows for MagnetIR object_id '{object_id}'"
        ));
    }
    if let Some(object) = physics_objects.first() {
        if object.object_type != PhysicsObjectTypeIR::Ferromagnet {
            return Err(format!(
                "physics_objects row for '{object_id}' must have type ferromagnet"
            ));
        }
        if object.geometry_id != base_region.geometry {
            return Err(format!(
                "physics_objects row for '{object_id}' has geometry_id '{}', inconsistent with MagnetIR base region geometry '{}'",
                object.geometry_id, base_region.geometry
            ));
        }
    }

    // Only canonical identity and its base geometry are valid owner references.
    // The presentation name remains separate from the stable object_id.
    let aliases = BTreeSet::from([object_id.to_string(), base_region.geometry.clone()]);
    Ok((base_region, aliases))
}

fn resolve_region_coefficients(
    problem: &ProblemIR,
    region_id: &str,
    object_id: &str,
    material_id: &str,
) -> Result<RegionCoefficients, String> {
    let magnet_matches = problem
        .magnets
        .iter()
        .filter(|magnet| magnet.object_id.as_deref() == Some(object_id))
        .collect::<Vec<_>>();
    if magnet_matches.len() != 1 {
        return Err(format!(
            "object_id '{object_id}' must bind to exactly one ProblemIR magnet, found {}",
            magnet_matches.len()
        ));
    }
    let magnet = magnet_matches[0];
    let (base_region, aliases) = resolve_magnet_base_region(problem, magnet, object_id)?;

    if magnet.material != material_id {
        return Err(format!(
            "mesh material_id '{material_id}' does not match magnet material '{}'",
            magnet.material
        ));
    }
    let materials = problem
        .materials
        .iter()
        .filter(|material| material.name == material_id)
        .collect::<Vec<_>>();
    if materials.len() != 1 {
        return Err(format!(
            "material_id '{material_id}' must bind to exactly one ProblemIR material, found {}",
            materials.len()
        ));
    }
    let material = materials[0];

    let matching_object_regions = problem
        .object_regions
        .iter()
        .filter(|region| region.region_id == region_id)
        .collect::<Vec<_>>();
    let object_region = if region_id == magnet.region {
        if !matching_object_regions.is_empty() {
            return Err(format!(
                "waveguide region_id '{region_id}' is ambiguous between the base magnet region and an object_region"
            ));
        }
        None
    } else {
        if matching_object_regions.len() != 1 {
            return Err(format!(
                "authored region_id '{region_id}' must match magnet base region '{}' or exactly one ProblemIR object_region, found {}",
                magnet.region,
                matching_object_regions.len()
            ));
        }
        let object_region = matching_object_regions[0];
        if !aliases.contains(&object_region.owner_object) {
            return Err(format!(
                "authored region_id '{region_id}' belongs to '{}', not MagnetIR object_id '{object_id}' or its base geometry '{}'",
                object_region.owner_object, base_region.geometry
            ));
        }
        if !object_region.enabled {
            return Err(format!(
                "authored ProblemIR object_region '{region_id}' is disabled"
            ));
        }
        Some(object_region)
    };

    if let Some(object_region) = object_region {
        if matches!(
            object_region.material_transition,
            Some(
                fullmag_ir::MaterialTransitionSpecIR::MeshRelative { .. }
                    | fullmag_ir::MaterialTransitionSpecIR::Metric { .. }
            )
        ) {
            return Err(
                "non-sharp material transition is not representable as regionwise P1 coefficients"
                    .to_string(),
            );
        }
    }

    let mut coefficients = resolve_base_coefficients(material)?;
    coefficients.ms_a_per_m = resolve_scalar_parameter(
        problem,
        region_id,
        object_region,
        &aliases,
        MaterialParameterNameIR::Ms,
        coefficients.ms_a_per_m,
    )?;
    coefficients.exchange_j_per_m = resolve_scalar_parameter(
        problem,
        region_id,
        object_region,
        &aliases,
        MaterialParameterNameIR::Aex,
        coefficients.exchange_j_per_m,
    )?;
    coefficients.damping = resolve_scalar_parameter(
        problem,
        region_id,
        object_region,
        &aliases,
        MaterialParameterNameIR::Alpha,
        coefficients.damping,
    )?;
    coefficients.ku1_j_per_m3 = resolve_scalar_parameter(
        problem,
        region_id,
        object_region,
        &aliases,
        MaterialParameterNameIR::Ku1,
        coefficients.ku1_j_per_m3,
    )?;
    coefficients.axis_xyz = resolve_axis_parameter(
        problem,
        region_id,
        object_region,
        &aliases,
        coefficients.axis_xyz,
    )?;

    let ku2 = resolve_scalar_parameter(
        problem,
        region_id,
        object_region,
        &aliases,
        MaterialParameterNameIR::Ku2,
        uniform_or_scalar(
            material.uniaxial_anisotropy_k2,
            material.ku2_field.as_ref(),
            "Ku2",
        )?,
    )?;
    let kc1 = resolve_scalar_parameter(
        problem,
        region_id,
        object_region,
        &aliases,
        MaterialParameterNameIR::Kc1,
        uniform_or_scalar(
            material.cubic_anisotropy_kc1,
            material.kc1_field.as_ref(),
            "Kc1",
        )?,
    )?;
    let kc2 = resolve_scalar_parameter(
        problem,
        region_id,
        object_region,
        &aliases,
        MaterialParameterNameIR::Kc2,
        uniform_or_scalar(
            material.cubic_anisotropy_kc2,
            material.kc2_field.as_ref(),
            "Kc2",
        )?,
    )?;
    let kc3 = resolve_scalar_parameter(
        problem,
        region_id,
        object_region,
        &aliases,
        MaterialParameterNameIR::Kc3,
        uniform_or_scalar(
            material.cubic_anisotropy_kc3,
            material.kc3_field.as_ref(),
            "Kc3",
        )?,
    )?;
    let dind = resolve_scalar_parameter(
        problem,
        region_id,
        object_region,
        &aliases,
        MaterialParameterNameIR::Dind,
        uniform_or_scalar(
            material.interfacial_dmi,
            material.dind_field.as_ref(),
            "Dind",
        )?,
    )?;
    let dbulk = resolve_scalar_parameter(
        problem,
        region_id,
        object_region,
        &aliases,
        MaterialParameterNameIR::Dbulk,
        uniform_or_scalar(material.bulk_dmi, material.dbulk_field.as_ref(), "Dbulk")?,
    )?;

    if !(coefficients.ms_a_per_m.is_finite() && coefficients.ms_a_per_m > 0.0) {
        return Err("Ms must be finite and positive".to_string());
    }
    if !(coefficients.exchange_j_per_m.is_finite() && coefficients.exchange_j_per_m > 0.0) {
        return Err("A must be finite and positive".to_string());
    }
    if !coefficients.damping.is_finite() || coefficients.damping != 0.0 {
        return Err("conservative_nnm requires zero Gilbert damping on every region".to_string());
    }
    if !coefficients.ku1_j_per_m3.is_finite() {
        return Err("K1 must be finite".to_string());
    }
    if ku2 != 0.0 {
        return Err("uniaxial K2 is unsupported by the TW-Bloch-S2 provider".to_string());
    }
    if kc1 != 0.0 || kc2 != 0.0 || kc3 != 0.0 {
        return Err("cubic anisotropy is unsupported by the TW-Bloch-S2 provider".to_string());
    }
    if dind != 0.0 || dbulk != 0.0 {
        return Err("DMI is unsupported by the TW-Bloch-S2 provider".to_string());
    }

    Ok(coefficients)
}

fn resolve_base_coefficients(material: &MaterialIR) -> Result<RegionCoefficients, String> {
    let ms_a_per_m = uniform_or_scalar(
        Some(material.saturation_magnetisation),
        material.ms_field.as_ref(),
        "Ms",
    )?;
    let exchange_j_per_m = uniform_or_scalar(
        Some(material.exchange_stiffness),
        material.a_field.as_ref(),
        "A",
    )?;
    let damping = uniform_or_scalar(
        Some(material.damping),
        material.alpha_field.as_ref(),
        "alpha",
    )?;
    let ku1_j_per_m3 = uniform_or_scalar(
        material.uniaxial_anisotropy,
        material.ku_field.as_ref(),
        "K1",
    )?;
    let axis_xyz = normalize_axis(material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]))?;

    Ok(RegionCoefficients {
        ms_a_per_m,
        exchange_j_per_m,
        damping,
        ku1_j_per_m3,
        axis_xyz,
    })
}

fn uniform_or_scalar(
    scalar: Option<f64>,
    field: Option<&Vec<f64>>,
    parameter: &str,
) -> Result<f64, String> {
    let base = scalar.unwrap_or(0.0);
    let Some(values) = field else {
        if base.is_finite() {
            return Ok(base);
        }
        return Err(format!("{parameter} scalar must be finite"));
    };
    let Some(first) = values.first().copied() else {
        return Err(format!(
            "{parameter} field is empty and cannot be resolved on the waveguide mesh"
        ));
    };
    if !first.is_finite() {
        return Err(format!("{parameter} field contains a non-finite value"));
    }
    if values.iter().any(|value| !value.is_finite()) {
        return Err(format!("{parameter} field contains a non-finite value"));
    }
    if values.iter().any(|value| *value != first) {
        return Err(format!(
            "nonuniform {parameter} field cannot be approximated as regionwise P1 material"
        ));
    }
    Ok(first)
}

fn resolve_scalar_parameter(
    problem: &ProblemIR,
    region_id: &str,
    object_region: Option<&ObjectRegionIR>,
    owner_aliases: &BTreeSet<String>,
    parameter: MaterialParameterNameIR,
    base: f64,
) -> Result<f64, String> {
    let candidates =
        parameter_candidates(problem, region_id, object_region, owner_aliases, parameter);
    if candidates.is_empty() {
        return Ok(base);
    }
    let priority = candidates
        .iter()
        .map(|(priority, _, _)| *priority)
        .max()
        .expect("nonempty candidates have a priority");
    let mut resolved = None;
    for (_, source, field) in candidates
        .into_iter()
        .filter(|(candidate_priority, _, _)| *candidate_priority == priority)
    {
        let value = constant_scalar_field(field, parameter)
            .map_err(|error| format!("{source}: {error}"))?;
        if resolved.is_some_and(|previous| previous != value) {
            return Err(format!(
                "conflicting highest-priority {parameter:?} assignments on region '{}'",
                region_id
            ));
        }
        resolved = Some(value);
    }
    Ok(resolved.expect("nonempty highest-priority candidates resolve a value"))
}

fn resolve_axis_parameter(
    problem: &ProblemIR,
    region_id: &str,
    object_region: Option<&ObjectRegionIR>,
    owner_aliases: &BTreeSet<String>,
    base: [f64; 3],
) -> Result<[f64; 3], String> {
    let candidates = parameter_candidates(
        problem,
        region_id,
        object_region,
        owner_aliases,
        MaterialParameterNameIR::AnisotropyAxis,
    );
    if candidates.is_empty() {
        return Ok(base);
    }
    let priority = candidates
        .iter()
        .map(|(priority, _, _)| *priority)
        .max()
        .expect("nonempty candidates have a priority");
    let mut resolved = None;
    for (_, source, field) in candidates
        .into_iter()
        .filter(|(candidate_priority, _, _)| *candidate_priority == priority)
    {
        let value = constant_axis_field(field).map_err(|error| format!("{source}: {error}"))?;
        if resolved.is_some_and(|previous| previous != value) {
            return Err(format!(
                "conflicting highest-priority anisotropy-axis assignments on region '{}'",
                region_id
            ));
        }
        resolved = Some(value);
    }
    Ok(resolved.expect("nonempty highest-priority candidates resolve an axis"))
}

fn parameter_candidates<'a>(
    problem: &'a ProblemIR,
    region_id: &str,
    object_region: Option<&'a ObjectRegionIR>,
    owner_aliases: &BTreeSet<String>,
    parameter: MaterialParameterNameIR,
) -> Vec<(i32, String, &'a MaterialParameterFieldIR)> {
    let mut candidates = Vec::new();
    if let Some(region) = object_region {
        for override_value in &region.material_overrides {
            if override_value.parameter == parameter {
                candidates.push((
                    override_value.priority,
                    format!("object_region:{} override", region.region_id),
                    &override_value.value,
                ));
            }
        }
    }
    for assignment in &problem.material_parameter_fields {
        if !owner_aliases.contains(&assignment.owner_object)
            || assignment.parameter != parameter
            || assignment
                .region_id
                .as_deref()
                .is_some_and(|assigned_region_id| assigned_region_id != region_id)
        {
            continue;
        }
        candidates.push((
            assignment.priority,
            format!("material assignment '{}'", assignment.assignment_id),
            &assignment.value,
        ));
    }
    candidates
}

fn constant_scalar_field(
    field: &MaterialParameterFieldIR,
    parameter: MaterialParameterNameIR,
) -> Result<f64, String> {
    match field {
        MaterialParameterFieldIR::Constant { value, .. } => value
            .as_f64()
            .filter(|value| value.is_finite())
            .ok_or_else(|| format!("{parameter:?} constant must be a finite scalar")),
        MaterialParameterFieldIR::Linear { base, gradient, .. }
            if gradient.iter().all(|value| *value == 0.0) && base.is_finite() =>
        {
            Ok(*base)
        }
        MaterialParameterFieldIR::Radial {
            inside, outside, ..
        } if inside == outside && inside.is_finite() => Ok(*inside),
        _ => Err(format!(
            "nonconstant {parameter:?} field cannot be approximated as regionwise P1 material"
        )),
    }
}

fn constant_axis_field(field: &MaterialParameterFieldIR) -> Result<[f64; 3], String> {
    let MaterialParameterFieldIR::Constant { value, .. } = field else {
        return Err(
            "nonconstant anisotropy-axis field cannot be approximated as regionwise P1 material"
                .to_string(),
        );
    };
    let values = value
        .as_array()
        .filter(|values| values.len() == 3)
        .ok_or_else(|| "anisotropy-axis constant must be a 3-vector".to_string())?;
    let axis = [
        values[0]
            .as_f64()
            .ok_or_else(|| "anisotropy-axis component 0 must be numeric".to_string())?,
        values[1]
            .as_f64()
            .ok_or_else(|| "anisotropy-axis component 1 must be numeric".to_string())?,
        values[2]
            .as_f64()
            .ok_or_else(|| "anisotropy-axis component 2 must be numeric".to_string())?,
    ];
    normalize_axis(axis)
}

fn normalize_axis(axis: [f64; 3]) -> Result<[f64; 3], String> {
    if !axis.iter().all(|value| value.is_finite()) {
        return Err("anisotropy axis must be finite".to_string());
    }
    let norm = axis[0].hypot(axis[1]).hypot(axis[2]);
    if !norm.is_finite() || norm <= 0.0 {
        return Err("anisotropy axis must have a finite positive norm".to_string());
    }
    let normalized = axis.map(|value| value / norm);
    if !normalized.iter().all(|value| value.is_finite()) {
        return Err("normalized anisotropy axis is not representable".to_string());
    }
    Ok(normalized)
}

fn magnetic_node_mask(
    mesh: &WaveguideCrossSectionMeshIR,
    region_is_magnetic: &BTreeMap<String, bool>,
) -> Vec<bool> {
    let mut active = vec![false; mesh.nodes_uv_m.len()];
    for triangle in &mesh.triangles {
        if !region_is_magnetic
            .get(&triangle.region_id)
            .copied()
            .unwrap_or(false)
        {
            continue;
        }
        for node in triangle.nodes {
            active[node as usize] = true;
        }
    }
    active
}

fn resolve_exact_outer_air_edges(
    mesh: &WaveguideCrossSectionMeshIR,
    boundary_condition: Option<&WaveguideMagnetostaticBoundaryConditionIR>,
) -> Result<Vec<[u32; 2]>, String> {
    let Some(WaveguideMagnetostaticBoundaryConditionIR::FiniteAirCrossSectionDirichlet {
        boundary_component_ids,
    }) = boundary_condition
    else {
        return Err(
            "demag requires finite-air cross-section Dirichlet boundary components".to_string(),
        );
    };

    let air_region_ids = mesh
        .regions
        .iter()
        .filter_map(|region| match region {
            WaveguideCrossSectionRegionIR::Air { region_id, .. } => Some(region_id.as_str()),
            WaveguideCrossSectionRegionIR::Magnetic { .. } => None,
        })
        .collect::<BTreeSet<_>>();
    let mut edge_by_half_edge = BTreeMap::<(u64, u8), &WaveguideCrossSectionEdgeIR>::new();
    for edge in &mesh.edges {
        for incidence in &edge.incidences {
            edge_by_half_edge.insert(
                (incidence.triangle_index, incidence.local_edge_index.as_u8()),
                edge,
            );
        }
    }

    let mut expected_external_air_edges = BTreeSet::<[u64; 2]>::new();
    for edge in &mesh.edges {
        if edge.incidences.len() != 1 {
            continue;
        }
        let owner = &edge.incidences[0];
        let Some(triangle) = mesh.triangles.get(owner.triangle_index as usize) else {
            return Err("mesh incidence owner is out of bounds after validation".to_string());
        };
        if air_region_ids.contains(triangle.region_id.as_str()) {
            expected_external_air_edges.insert(edge.nodes);
        }
    }
    if expected_external_air_edges.is_empty() {
        return Err(
            "finite-air Dirichlet requires external air edges on every scalar component"
                .to_string(),
        );
    }
    let mut component_by_id = BTreeMap::<&str, &WaveguideCrossSectionBoundaryComponentIR>::new();
    for component in &mesh.boundary_components {
        component_by_id.insert(component.boundary_component_id.as_str(), component);
    }
    let mut selected_ids = BTreeSet::<&str>::new();
    let mut selected_external_edges = BTreeSet::<[u64; 2]>::new();
    for boundary_id in boundary_component_ids {
        if boundary_id.trim().is_empty() {
            return Err("finite-air Dirichlet boundary_component_id must not be empty".to_string());
        }
        if !selected_ids.insert(boundary_id.as_str()) {
            return Err(format!(
                "finite-air Dirichlet boundary_component_id '{boundary_id}' is duplicated"
            ));
        }
        let Some(component) = component_by_id.get(boundary_id.as_str()).copied() else {
            return Err(format!(
                "finite-air Dirichlet boundary_component_id '{boundary_id}' is unknown"
            ));
        };
        if component.loop_kind != WaveguideCrossSectionLoopKindIR::Outer
            || !air_region_ids.contains(component.region_id.as_str())
        {
            return Err(format!(
                "finite-air Dirichlet component '{boundary_id}' must be an outer air contour"
            ));
        }
        for half_edge in &component.half_edges {
            let key = (half_edge.triangle_index, half_edge.local_edge_index.as_u8());
            let Some(edge) = edge_by_half_edge.get(&key) else {
                return Err(format!(
                    "finite-air Dirichlet component '{boundary_id}' references an unmapped edge"
                ));
            };
            if edge.incidences.len() != 1 {
                return Err(format!(
                    "finite-air Dirichlet component '{boundary_id}' includes an internal interface edge"
                ));
            }
            let Some(triangle) = mesh.triangles.get(half_edge.triangle_index as usize) else {
                return Err(format!(
                    "finite-air Dirichlet component '{boundary_id}' references an out-of-range triangle"
                ));
            };
            if triangle.region_id != component.region_id
                || !air_region_ids.contains(triangle.region_id.as_str())
            {
                return Err(format!(
                    "finite-air Dirichlet component '{boundary_id}' does not belong to its air contour"
                ));
            }
            selected_external_edges.insert(edge.nodes);
        }
    }
    if selected_external_edges != expected_external_air_edges {
        return Err(format!(
            "finite-air Dirichlet must select all and only external air edges (selected {}, expected {})",
            selected_external_edges.len(),
            expected_external_air_edges.len()
        ));
    }

    expected_external_air_edges
        .into_iter()
        .map(|nodes| {
            let first = u32::try_from(nodes[0])
                .map_err(|_| "waveguide node index exceeds provider u32 range".to_string())?;
            let second = u32::try_from(nodes[1])
                .map_err(|_| "waveguide node index exceeds provider u32 range".to_string())?;
            Ok([first, second])
        })
        .collect()
}

fn mesh_region_id(region: &WaveguideCrossSectionRegionIR) -> &str {
    match region {
        WaveguideCrossSectionRegionIR::Magnetic { region_id, .. }
        | WaveguideCrossSectionRegionIR::Air { region_id, .. } => region_id,
    }
}

fn is_magnetic_region(region: &WaveguideCrossSectionRegionIR) -> bool {
    matches!(region, WaveguideCrossSectionRegionIR::Magnetic { .. })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fullmag_ir::{
        MaterialParameterAssignmentIR, NonlinearOrbitParametersIR, PhysicsObjectIR, RegionFrameIR,
        RegionShapeIR, SamplingIR, WaveguideFrameIR,
    };

    const MESH_FIXTURE: &str =
        include_str!("../../fullmag-ir/tests/fixtures/waveguide_cross_section_mesh.v1.json");

    fn frame() -> WaveguideFrameIR {
        WaveguideFrameIR {
            origin_m: [0.0, 0.0, 0.0],
            e_u: [1.0, 0.0, 0.0],
            e_v: [0.0, 1.0, 0.0],
            axis_unit: [0.0, 0.0, 1.0],
        }
    }

    fn problem_with_waveguide(
        magnetostatic_bc: Option<WaveguideMagnetostaticBoundaryConditionIR>,
        demag: bool,
    ) -> (ProblemIR, NonlinearWaveguideRequestIR) {
        let mesh: WaveguideCrossSectionMeshIR =
            serde_json::from_str(MESH_FIXTURE).expect("waveguide mesh fixture parses");
        let mut active = vec![false; mesh.nodes_uv_m.len()];
        for triangle in &mesh.triangles {
            if triangle.region_id == "region-magnetic" {
                for node in triangle.nodes {
                    active[node as usize] = true;
                }
            }
        }
        let reference_m_xyz = active
            .iter()
            .map(|active| if *active { [1.0, 0.0, 0.0] } else { [0.0; 3] })
            .collect::<Vec<_>>();
        let request = NonlinearWaveguideRequestIR {
            frame: frame(),
            cross_section_mesh: mesh.clone(),
            k_vector_rad_per_m: [0.0, 0.0, -2.0e6],
            magnetostatic_bc,
            reference_m_xyz,
            action_target_j_s_per_m: None,
        };

        let mut problem = ProblemIR::bootstrap_example();
        problem.backend_policy.requested_backend = BackendTarget::Fem;
        problem.backend_policy.execution_precision = ExecutionPrecision::Double;
        problem.materials[0].name = "material-waveguide-core".to_string();
        problem.materials[0].damping = 0.0;
        problem.materials[0].uniaxial_anisotropy = Some(2.0e3);
        problem.materials[0].anisotropy_axis = Some([0.0, 1.0, 0.0]);
        problem.magnets[0].object_id = Some("object-waveguide-core".to_string());
        problem.magnets[0].material = "material-waveguide-core".to_string();
        problem.physics_objects.push(PhysicsObjectIR::new(
            "object-waveguide-core",
            "strip",
            PhysicsObjectTypeIR::Ferromagnet,
            "strip",
        ));
        problem.object_regions.push(ObjectRegionIR {
            region_id: "region-magnetic".to_string(),
            owner_object: "strip".to_string(),
            name: "core".to_string(),
            shape: RegionShapeIR::Box {
                size: [3.0e-9, 3.0e-9, 1.0e-9],
                center: [1.5e-9, 1.5e-9, 0.0],
            },
            frame: RegionFrameIR::Object,
            enabled: true,
            priority: 0,
            mesh_policy: None,
            material_overrides: Vec::new(),
            texture_override: None,
            realization_policy: fullmag_ir::RegionRealizationPolicyIR::Inherit,
            material_transition: None,
        });
        let mut energy_terms = vec![
            EnergyTermIR::Exchange,
            EnergyTermIR::Zeeman {
                b: [0.0, 2.0e-3, 0.0],
            },
        ];
        if demag {
            energy_terms.push(EnergyTermIR::Demag {
                realization: RequestedFemDemagIR::Auto,
            });
        }
        problem.energy_terms = energy_terms;
        problem.study = StudyIR::NonlinearDispersion {
            dynamics: DynamicsIR::Llg {
                gyromagnetic_ratio: 2.211e5,
                integrator: "rk4".to_string(),
                fixed_timestep: None,
                adaptive_timestep: None,
                field_refresh: None,
                mechanics: None,
            },
            orbit: NonlinearOrbitParametersIR {
                method: NonlinearOrbitMethodIR::TwBlochS2,
                regime: NonlinearOrbitRegimeIR::ConservativeNnm,
                waveguide: Some(Box::new(request.clone())),
                driven_response: None,
                auto_oscillator: None,
                seed_angle_rad: 1.0,
                frequency_seed_rad_s: 2.0e9,
                action_target_j_s: None,
                harmonics: 1,
                phase_samples: None,
                validation_samples: None,
                output_phase_count: 3,
                llg_residual_rtol: 1.0e-6,
            },
            sampling: SamplingIR {
                outputs: Vec::new(),
                table_autosave: None,
                stage_autosave: None,
            },
        };
        (problem, request)
    }

    #[test]
    fn resolves_finite_k_p1_materials_static_zeeman_and_exact_external_air_edges() {
        let boundary = WaveguideMagnetostaticBoundaryConditionIR::FiniteAirCrossSectionDirichlet {
            boundary_component_ids: vec!["boundary-air-outer".to_string()],
        };
        let (problem, request) = problem_with_waveguide(Some(boundary), true);

        let plan = resolve(&problem, &request).expect("conservative waveguide plan resolves");

        assert_eq!(plan.wave_number_rad_per_m, -2.0e6);
        assert!(plan.demag_enabled);
        assert_eq!(plan.outer_dirichlet_edges.len(), 12);
        assert_eq!(plan.magnetic_element_mask[0], 0);
        assert_eq!(plan.magnetic_element_mask[8], 1);
        assert_eq!(plan.ms_a_per_m_by_element[8], 800.0e3);
        assert_eq!(plan.exchange_j_per_m_by_element[8], 13.0e-12);
        assert_eq!(plan.uniaxial_k1_j_per_m3_by_element[8], 2.0e3);
        assert_eq!(plan.uniaxial_axis_xyz_by_element[8], [0.0, 1.0, 0.0]);
        assert_eq!(plan.bias_field_a_per_m[1], 2.0e-3 / MU0_H_PER_M);
        assert_eq!(plan.gamma0_m_per_a_s, 2.211e5);
    }

    #[test]
    fn resolves_public_whole_body_magnet_without_auxiliary_registries() {
        let (mut problem, mut request) = problem_with_waveguide(None, false);
        problem.magnets[0].object_id = Some("waveguide-core".to_string());
        problem.magnets[0].name = "core".to_string();
        problem.magnets[0].region = "core".to_string();
        problem.magnets[0].material = "mat_core".to_string();
        problem.regions[0].name = "core".to_string();
        problem.materials[0].name = "mat_core".to_string();
        problem.physics_objects.clear();
        problem.object_regions.clear();

        for mesh_region in &mut request.cross_section_mesh.regions {
            if let WaveguideCrossSectionRegionIR::Magnetic {
                region_id,
                object_id,
                material_id,
            } = mesh_region
            {
                *region_id = "core".to_string();
                *object_id = "waveguide-core".to_string();
                *material_id = "mat_core".to_string();
            }
        }
        for triangle in &mut request.cross_section_mesh.triangles {
            if triangle.region_id == "region-magnetic" {
                triangle.region_id = "core".to_string();
            }
        }
        for component in &mut request.cross_section_mesh.boundary_components {
            if component.region_id == "region-magnetic" {
                component.region_id = "core".to_string();
            }
        }
        problem
            .material_parameter_fields
            .push(MaterialParameterAssignmentIR {
                assignment_id: "whole-body-ms".to_string(),
                owner_object: "waveguide-core".to_string(),
                region_id: None,
                parameter: MaterialParameterNameIR::Ms,
                value: MaterialParameterFieldIR::Constant {
                    value: serde_json::json!(900.0e3),
                    unit: Some("A/m".to_string()),
                },
                priority: 1,
                conflict_policy: Default::default(),
            });
        if let StudyIR::NonlinearDispersion { orbit, .. } = &mut problem.study {
            orbit.waveguide = Some(Box::new(request.clone()));
        }

        problem.physics_graph = Some(serde_json::json!({
            "schema_version": "physics_graph.v1",
            "scene_revision": 0,
            "modules": [],
            "edges": [],
        }));
        let execution = crate::plan(&problem)
            .expect("canonical v0.3 whole-body waveguide lowers through the public planner");
        let provenance = execution
            .provenance
            .physics_graph
            .expect("typed graph provenance");
        assert_eq!(provenance.scene_revision, 0);
        assert_ne!(provenance.mesh_revision, 0);
        let realization = provenance.realization.expect("cross-section realization");
        assert_eq!(realization.topology_fingerprint.len(), 64);
        assert!(realization.modules.is_empty());
        let fullmag_ir::BackendPlanIR::FemWaveguideOrbit(plan) = execution.backend_plan else {
            panic!("expected a dedicated FEM waveguide plan");
        };
        assert_eq!(plan.magnetic_element_mask[8], 1);
        assert_eq!(plan.ms_a_per_m_by_element[8], 900.0e3);
        assert_eq!(plan.exchange_j_per_m_by_element[8], 13.0e-12);
        assert_eq!(plan.uniaxial_k1_j_per_m3_by_element[8], 2.0e3);
    }

    #[test]
    fn rejects_inconsistent_optional_physics_object_row() {
        let (mut problem, request) = problem_with_waveguide(None, false);
        problem.physics_objects[0].geometry_id = "different-geometry".to_string();

        let errors = resolve(&problem, &request)
            .expect_err("duplicate registry geometry must agree with the base MagnetIR region");
        assert!(errors
            .iter()
            .any(|error| error.contains("inconsistent with MagnetIR base region geometry")));
    }

    #[test]
    fn rejects_air_hole_instead_of_exact_external_air_dirichlet_selection() {
        let boundary = WaveguideMagnetostaticBoundaryConditionIR::FiniteAirCrossSectionDirichlet {
            boundary_component_ids: vec!["boundary-air-hole".to_string()],
        };
        let (problem, request) = problem_with_waveguide(Some(boundary), true);

        let errors = resolve(&problem, &request).expect_err("air hole is not an exterior boundary");
        assert!(errors
            .iter()
            .any(|error| error.contains("must be an outer air contour")));
    }

    #[test]
    fn rejects_nonzero_material_dmi_instead_of_dropping_it() {
        let (mut problem, request) = problem_with_waveguide(None, false);
        problem.materials[0].interfacial_dmi = Some(1.0e-3);
        if let StudyIR::NonlinearDispersion { orbit, .. } = &mut problem.study {
            orbit.waveguide = Some(Box::new(request.clone()));
        }

        let errors = resolve(&problem, &request).expect_err("DMI is outside the P1 provider slice");
        assert!(errors.iter().any(|error| error.contains("DMI")));
    }
}
