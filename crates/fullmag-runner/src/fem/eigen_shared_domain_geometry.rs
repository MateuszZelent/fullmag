use super::eigen_digest::shared_domain_content_digest;
use crate::native_fem;
use crate::types::RunError;
use fullmag_engine::fem::MeshTopology;
use fullmag_ir::FemEigenPlanIR;

#[derive(Debug, Clone)]
pub(super) struct PeriodicDomainPairStats {
    pub(super) magnetic_pair_count: u64,
    pub(super) airbox_pair_count: u64,
    pub(super) magnetic_pair_masses: Vec<f64>,
    pub(super) airbox_pair_lengths_m: Vec<f64>,
}

fn tetra_volume_abs(a: [f64; 3], b: [f64; 3], c: [f64; 3], d: [f64; 3]) -> f64 {
    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let ad = [d[0] - a[0], d[1] - a[1], d[2] - a[2]];
    let cross = [
        ac[1] * ad[2] - ac[2] * ad[1],
        ac[2] * ad[0] - ac[0] * ad[2],
        ac[0] * ad[1] - ac[1] * ad[0],
    ];
    ((ab[0] * cross[0] + ab[1] * cross[1] + ab[2] * cross[2]) / 6.0).abs()
}

pub(super) fn periodic_domain_pair_stats(
    mesh: &fullmag_ir::MeshIR,
) -> Result<PeriodicDomainPairStats, RunError> {
    if mesh.periodic_node_pairs.is_empty() {
        return Ok(PeriodicDomainPairStats {
            magnetic_pair_count: 0,
            airbox_pair_count: 0,
            magnetic_pair_masses: Vec::new(),
            airbox_pair_lengths_m: Vec::new(),
        });
    }
    let elements = mesh.require_tet4_elements().map_err(|error| RunError {
        message: format!("periodic eigen domain statistics are tet4-only: {error}"),
    })?;
    let mut magnetic_nodes = std::collections::BTreeSet::new();
    let mut airbox_nodes = std::collections::BTreeSet::new();
    let mut magnetic_node_lumped_volumes = vec![0.0; mesh.nodes.len()];
    for (element_index, element) in elements.iter().enumerate() {
        let marker = mesh
            .element_markers
            .get(element_index)
            .copied()
            .unwrap_or(1);
        let target = if marker == 0 {
            &mut airbox_nodes
        } else {
            &mut magnetic_nodes
        };
        target.extend(element.iter().copied());
        if marker != 0 {
            let a = mesh
                .nodes
                .get(element[0] as usize)
                .ok_or_else(|| RunError {
                    message:
                        "PA-E4b periodic_airbox_k0 payload magnetic element references missing node"
                            .to_string(),
                })?;
            let b = mesh
                .nodes
                .get(element[1] as usize)
                .ok_or_else(|| RunError {
                    message:
                        "PA-E4b periodic_airbox_k0 payload magnetic element references missing node"
                            .to_string(),
                })?;
            let c = mesh
                .nodes
                .get(element[2] as usize)
                .ok_or_else(|| RunError {
                    message:
                        "PA-E4b periodic_airbox_k0 payload magnetic element references missing node"
                            .to_string(),
                })?;
            let d = mesh
                .nodes
                .get(element[3] as usize)
                .ok_or_else(|| RunError {
                    message:
                        "PA-E4b periodic_airbox_k0 payload magnetic element references missing node"
                            .to_string(),
                })?;
            let volume = tetra_volume_abs(*a, *b, *c, *d);
            if !(volume.is_finite() && volume > 0.0) {
                return Err(RunError {
                    message: "PA-E4b periodic_airbox_k0 payload requires positive magnetic element volumes".to_string(),
                });
            }
            let lumped = volume / 4.0;
            for node in element {
                magnetic_node_lumped_volumes[*node as usize] += lumped;
            }
        }
    }
    let mut magnetic_count = 0_u64;
    let mut airbox_count = 0_u64;
    let mut magnetic_pair_masses = Vec::new();
    let mut airbox_pair_lengths_m = Vec::new();
    for pair in &mesh.periodic_node_pairs {
        let a_magnetic = magnetic_nodes.contains(&pair.node_a);
        let b_magnetic = magnetic_nodes.contains(&pair.node_b);
        let a_airbox = airbox_nodes.contains(&pair.node_a);
        let b_airbox = airbox_nodes.contains(&pair.node_b);
        if a_magnetic && b_magnetic {
            magnetic_count += 1;
            let mass = (magnetic_node_lumped_volumes[pair.node_a as usize]
                + magnetic_node_lumped_volumes[pair.node_b as usize])
                * 0.5;
            if !(mass.is_finite() && mass > 0.0) {
                return Err(RunError {
                    message:
                        "PA-E4b periodic_airbox_k0 payload requires positive magnetic pair masses"
                            .to_string(),
                });
            }
            magnetic_pair_masses.push(mass);
        } else if !a_magnetic && !b_magnetic && (a_airbox || b_airbox) {
            airbox_count += 1;
            let a = mesh
                .nodes
                .get(pair.node_a as usize)
                .ok_or_else(|| RunError {
                    message:
                        "PA-E4b periodic_airbox_k0 payload airbox pair references missing node"
                            .to_string(),
                })?;
            let b = mesh
                .nodes
                .get(pair.node_b as usize)
                .ok_or_else(|| RunError {
                    message:
                        "PA-E4b periodic_airbox_k0 payload airbox pair references missing node"
                            .to_string(),
                })?;
            let length =
                ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
            if !(length.is_finite() && length > 0.0) {
                return Err(RunError {
                    message: "PA-E4b periodic_airbox_k0 payload requires positive airbox periodic pair lengths".to_string(),
                });
            }
            airbox_pair_lengths_m.push(length);
        }
    }
    Ok(PeriodicDomainPairStats {
        magnetic_pair_count: magnetic_count,
        airbox_pair_count: airbox_count,
        magnetic_pair_masses,
        airbox_pair_lengths_m,
    })
}

pub(super) fn pa_e4b_airbox_size_m(plan: &FemEigenPlanIR) -> Result<f64, RunError> {
    let factor = plan
        .air_box_config
        .as_ref()
        .map(|config| config.factor)
        .filter(|value| value.is_finite() && *value > 0.0)
        .ok_or_else(|| RunError {
            message: "PA-E4b periodic_airbox_k0 payload requires positive air_box_config.factor and mesh extent".to_string(),
        })?;
    let mut min_corner = [f64::INFINITY; 3];
    let mut max_corner = [f64::NEG_INFINITY; 3];
    for node in &plan.mesh.nodes {
        for axis in 0..3 {
            min_corner[axis] = min_corner[axis].min(node[axis]);
            max_corner[axis] = max_corner[axis].max(node[axis]);
        }
    }
    let max_extent = (0..3)
        .map(|axis| max_corner[axis] - min_corner[axis])
        .filter(|extent| extent.is_finite() && *extent > 0.0)
        .fold(0.0_f64, f64::max);
    if !(max_extent.is_finite() && max_extent > 0.0) {
        return Err(RunError {
            message: "PA-E4b periodic_airbox_k0 payload requires positive air_box_config.factor and mesh extent".to_string(),
        });
    }
    Ok(max_extent * factor)
}

/// Resolve the physical Robin coefficient used by both the native static
/// FEM demag path and the shared-domain modal operator.  The coefficient is
/// based on the open-axis extent of the actual mesh; the public airbox
/// `factor` controls domain construction/metadata and is not an additional
/// multiplier for the boundary condition.
fn robin_reference_extent_m(
    min_corner: [f64; 3],
    max_corner: [f64; 3],
    periodic_axis: [bool; 3],
) -> f64 {
    let open_axis_extent = (0..3)
        .filter(|axis| !periodic_axis[*axis])
        .map(|axis| max_corner[axis] - min_corner[axis])
        .filter(|extent| extent.is_finite() && *extent > 0.0)
        .fold(0.0_f64, f64::max);
    if open_axis_extent > 0.0 {
        open_axis_extent
    } else {
        // A fully periodic mesh has no distinguished open axis.  Preserve a
        // deterministic fallback for that invalid-for-airbox configuration,
        // while ensuring a normal x/y-PBC, open-z mesh never uses its periodic
        // cell width to set the Robin length scale.
        (0..3)
            .map(|axis| max_corner[axis] - min_corner[axis])
            .filter(|extent| extent.is_finite() && *extent > 0.0)
            .fold(0.0_f64, f64::max)
    }
}

fn periodic_translation_axes_and_periods_m(
    mesh: &fullmag_ir::MeshIR,
) -> ([bool; 3], [Option<f64>; 3]) {
    let mut periodic_axis = [false; 3];
    let mut periods_m: [Option<f64>; 3] = [None; 3];
    for pair in &mesh.periodic_boundary_pairs {
        let translation = pair.translation.or_else(|| {
            let np = mesh
                .periodic_node_pairs
                .iter()
                .find(|np| np.pair_id == pair.pair_id)?;
            let a = *mesh.nodes.get(np.node_a as usize)?;
            let b = *mesh.nodes.get(np.node_b as usize)?;
            Some([b[0] - a[0], b[1] - a[1], b[2] - a[2]])
        });
        if let Some(translation) = translation {
            let norm = (translation[0] * translation[0]
                + translation[1] * translation[1]
                + translation[2] * translation[2])
                .sqrt();
            let active_count = translation
                .iter()
                .filter(|v| v.is_finite() && v.abs() > 1.0e-9 * norm.max(1.0e-15))
                .count();
            for axis in 0..3 {
                let comp = translation[axis];
                if comp.is_finite() && comp.abs() > 1.0e-15 {
                    periodic_axis[axis] = true;
                    // Record Cartesian period L_axis when translation is axis-aligned.
                    if active_count == 1 {
                        let span = comp.abs();
                        periods_m[axis] = Some(match periods_m[axis] {
                            Some(existing) => existing.min(span),
                            None => span,
                        });
                    }
                }
            }
        }
    }
    (periodic_axis, periods_m)
}

fn periodic_translation_axes(mesh: &fullmag_ir::MeshIR) -> [bool; 3] {
    periodic_translation_axes_and_periods_m(mesh).0
}

fn fold_wavevector_component_to_first_bz(k_rad_per_m: f64, period_m: Option<f64>) -> f64 {
    if !k_rad_per_m.is_finite() {
        return k_rad_per_m;
    }
    let Some(period) = period_m.filter(|p| p.is_finite() && *p > 1.0e-15) else {
        return k_rad_per_m;
    };
    let reduced_cycles = k_rad_per_m * period / std::f64::consts::TAU;
    let nearest_zone = reduced_cycles.round();
    if (reduced_cycles - nearest_zone).abs() <= 64.0 * f64::EPSILON * nearest_zone.abs().max(1.0) {
        0.0
    } else {
        (reduced_cycles - nearest_zone) * (std::f64::consts::TAU / period)
    }
}

pub(super) fn shared_domain_outer_boundary_kind_label(boundary_kind: &str) -> &'static str {
    match boundary_kind {
        "robin" => "poisson_robin",
        "robin_local" => "poisson_robin_local",
        "dtn_robin" => "poisson_dtn_robin",
        "dirichlet" => "poisson_dirichlet",
        "pure_neumann" => "pure_neumann",
        _ => "unknown",
    }
}

/// Outer boundary realized by the shared-domain modal operator at wavevector `k_vector`.
///
/// - For a 2-axis periodic film with planned Robin outer faces:
///   * At `|k_parallel| > 1e-12`, the exterior harmonic field decays as
///     `exp(-|k_parallel| |z|)`, yielding the exact Dirichlet-to-Neumann Robin
///     condition `dn(delta_phi) + |k_parallel| delta_phi = 0` (`"dtn_robin"`).
///   * At `|k_parallel| == 0` (Gamma / k = 0), the in-plane-averaged potential has
///     zero normal derivative outside the film, yielding `"pure_neumann"` with
///     the mean-zero gauge.
/// - For 0-axis (finite isolated body) or 1-axis periodic (waveguide) structures:
///   * Explicit `"dirichlet"` / `"pure_neumann"` / `ResolvedFemDemagIR::PoissonDirichlet`
///     are honored directly.
///   * `robin_beta_mode == "local_dipole"` (or `bc_kind == "robin_local"`) selects
///     spatially varying local dipole Robin `beta(r) = factor * (r.n) / |r|^2`.
///   * Otherwise the constant dipole Robin coefficient `beta = factor / (L_open / 2)` is used.
pub(super) fn shared_domain_modal_outer_boundary_for_k(
    plan: &FemEigenPlanIR,
    k_vector: Option<[f64; 3]>,
) -> Result<(&'static str, f64), RunError> {
    let config = plan.air_box_config.as_ref().ok_or_else(|| RunError {
        message: "shared-domain modal production scope requires air_box_config".to_string(),
    })?;
    let planned = if matches!(
        plan.demag_realization,
        Some(fullmag_ir::ResolvedFemDemagIR::PoissonDirichlet)
    ) && config.bc_kind.as_deref() != Some("pure_neumann")
    {
        "dirichlet"
    } else {
        match config.bc_kind.as_deref() {
            Some("dirichlet") => "dirichlet",
            Some("pure_neumann") => "pure_neumann",
            Some("robin_local") => "robin_local",
            Some("robin") | None => "robin",
            Some(other) => {
                return Err(RunError {
                    message: format!(
                        "unsupported shared-domain modal airbox boundary kind '{other}'"
                    ),
                });
            }
        }
    };
    if matches!(planned, "dirichlet" | "pure_neumann") {
        return Ok((planned, 0.0));
    }
    let (periodic_axis, periodic_periods_m) = periodic_translation_axes_and_periods_m(&plan.mesh);
    let periodic_axis_count = periodic_axis.iter().filter(|periodic| **periodic).count();
    let active_k = k_vector.unwrap_or_else(|| match plan.k_sampling.as_ref() {
        Some(fullmag_ir::KSamplingIR::Single { k_vector }) => *k_vector,
        _ => [0.0, 0.0, 0.0],
    });
    // Fold in-plane wavevector components into the first Brillouin zone so the
    // exterior airbox decay rate matches the fundamental Bloch harmonic enforced
    // by the periodic seam constraint C(k) = C(q_1BZ).
    let q_parallel_sq = (0..3)
        .filter(|axis| periodic_axis[*axis])
        .map(|axis| {
            let q = fold_wavevector_component_to_first_bz(active_k[axis], periodic_periods_m[axis]);
            q * q
        })
        .sum::<f64>();
    let q_parallel = q_parallel_sq.sqrt();
    if periodic_axis_count == 2 && planned == "robin" {
        if q_parallel.is_finite() && q_parallel > 1.0e-12 {
            return Ok(("dtn_robin", q_parallel));
        }
        return Ok(("pure_neumann", 0.0));
    }
    if planned == "robin_local" || config.robin_beta_mode.as_deref() == Some("local_dipole") {
        let factor = config.robin_beta_factor.unwrap_or(2.0);
        if !factor.is_finite() || factor <= 0.0 {
            return Err(RunError {
                message: "shared-domain local dipole Robin beta factor must be positive"
                    .to_string(),
            });
        }
        return Ok(("robin_local", factor));
    }
    let beta0 = shared_domain_robin_beta_m(plan)?.ok_or_else(|| RunError {
        message: "shared-domain modal Robin beta is unavailable".to_string(),
    })?;
    if periodic_axis_count == 1 && planned == "robin" && q_parallel.is_finite() && q_parallel > 1.0e-12 {
        // 1-axis periodic waveguide exterior potential satisfies modified Helmholtz
        // (nabla_perp^2 - q_parallel^2) phi = 0, decaying as K_m(|q_parallel| r_perp).
        // Combine static geometric decay beta0 with |q_parallel| in quadrature so
        // beta -> beta0 at q_parallel -> 0 and beta -> |q_parallel| at high |q_parallel|.
        return Ok(("robin", q_parallel.hypot(beta0)));
    }
    Ok(("robin", beta0))
}

pub(super) fn shared_domain_modal_outer_boundary(
    plan: &FemEigenPlanIR,
) -> Result<(&'static str, f64), RunError> {
    shared_domain_modal_outer_boundary_for_k(plan, None)
}

pub(super) fn shared_domain_robin_beta_m(plan: &FemEigenPlanIR) -> Result<Option<f64>, RunError> {
    let Some(config) = plan.air_box_config.as_ref() else {
        return Ok(None);
    };
    if matches!(
        config.bc_kind.as_deref(),
        Some("dirichlet") | Some("pure_neumann")
    ) {
        return Ok(None);
    }
    let coefficient_factor = match config.robin_beta_mode.as_deref() {
        Some("legacy") => 1.0,
        Some("dipole") | None => 2.0,
        Some("user") => config.robin_beta_factor.unwrap_or(2.0),
        _ => config.robin_beta_factor.unwrap_or(2.0),
    };
    if !coefficient_factor.is_finite() || coefficient_factor <= 0.0 {
        return Err(RunError {
            message: "shared-domain Robin beta factor must be positive".to_string(),
        });
    }
    let mut min_corner = [f64::INFINITY; 3];
    let mut max_corner = [f64::NEG_INFINITY; 3];
    for node in &plan.mesh.nodes {
        for axis in 0..3 {
            min_corner[axis] = min_corner[axis].min(node[axis]);
            max_corner[axis] = max_corner[axis].max(node[axis]);
        }
    }
    let periodic_axis = periodic_translation_axes(&plan.mesh);
    let reference_extent = robin_reference_extent_m(min_corner, max_corner, periodic_axis);
    if !(reference_extent.is_finite() && reference_extent > 0.0) {
        return Err(RunError {
            message: "shared-domain Robin beta requires a positive mesh extent".to_string(),
        });
    }
    Ok(Some(coefficient_factor / (reference_extent * 0.5)))
}

#[cfg(test)]
mod tests {
    use super::{
        robin_reference_extent_m, shared_domain_modal_outer_boundary,
        shared_domain_modal_outer_boundary_for_k,
    };

    fn make_plan_with_periodic_axes(
        periodic_axes: usize,
        bc_kind: Option<&str>,
        robin_beta_mode: Option<&str>,
        demag_realization: fullmag_ir::ResolvedFemDemagIR,
        k_vector: [f64; 3],
    ) -> fullmag_ir::FemEigenPlanIR {
        let mut pairs = Vec::new();
        if periodic_axes >= 1 {
            pairs.push(fullmag_ir::MeshPeriodicBoundaryPairIR {
                pair_id: "x_faces".to_string(),
                source_marker: None,
                destination_marker: None,
                marker_a: 10,
                marker_b: 11,
                translation: Some([100.0e-9, 0.0, 0.0]),
                tolerance: None,
                axis_hint: None,
                orientation: None,
                pairing_policy: None,
            });
        }
        if periodic_axes >= 2 {
            pairs.push(fullmag_ir::MeshPeriodicBoundaryPairIR {
                pair_id: "y_faces".to_string(),
                source_marker: None,
                destination_marker: None,
                marker_a: 12,
                marker_b: 13,
                translation: Some([0.0, 100.0e-9, 0.0]),
                tolerance: None,
                axis_hint: None,
                orientation: None,
                pairing_policy: None,
            });
        }
        let mesh = fullmag_ir::MeshIR {
            quadratic_geometry: None,
            mesh_name: "boundary_routing_test".to_string(),
            nodes: vec![
                [-50.0e-9, -50.0e-9, -25.0e-9],
                [50.0e-9, 50.0e-9, 25.0e-9],
            ],
            cells: fullmag_ir::FemConnectivityIR::empty(),
            element_markers: Vec::new(),
            facets: fullmag_ir::FemFacetConnectivityIR::empty(),
            boundary_markers: Vec::new(),
            periodic_boundary_pairs: pairs,
            periodic_node_pairs: Vec::new(),
            per_domain_quality: std::collections::HashMap::new(),
        };
        fullmag_ir::FemEigenPlanIR {
            mesh_name: mesh.mesh_name.clone(),
            mesh_source: None,
            mesh,
            object_segments: Vec::new(),
            mesh_parts: Vec::new(),
            mesh_build_report: None,
            domain_mesh_mode: fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir,
            domain_frame: None,
            fe_order: 1,
            hmax: 10.0e-9,
            equilibrium_magnetization: Vec::new(),
            material: fullmag_ir::MaterialIR {
                name: "Py".to_string(),
                saturation_magnetisation: 8.0e5,
                exchange_stiffness: 1.3e-11,
                damping: 0.01,
                uniaxial_anisotropy: None,
                uniaxial_anisotropy_k2: None,
                anisotropy_axis: None,
                cubic_anisotropy_kc1: None,
                cubic_anisotropy_kc2: None,
                cubic_anisotropy_kc3: None,
                cubic_anisotropy_axis1: None,
                cubic_anisotropy_axis2: None,
                ms_field: None,
                a_field: None,
                alpha_field: None,
                ku_field: None,
                ku2_field: None,
                kc1_field: None,
                kc2_field: None,
                kc3_field: None,
                interfacial_dmi: None,
                bulk_dmi: None,
                dind_field: None,
                dbulk_field: None,
                exchange_stiffness_perp: None,
                a_perp_field: None,
                curie_temperature: None,
                curie_temperature_field: None,
            },
            operator: fullmag_ir::EigenOperatorConfigIR {
                kind: fullmag_ir::EigenOperatorIR::Full2x2,
                include_demag: true,
            },
            count: 4,
            target: fullmag_ir::EigenTargetIR::FrequencyWindow {
                frequency_min_hz: 0.0,
                frequency_max_hz: 20.0e9,
            },
            equilibrium: fullmag_ir::EquilibriumSourceIR::Provided,
            k_sampling: Some(fullmag_ir::KSamplingIR::Single { k_vector }),
            bias_field_samples: Vec::new(),
            normalization: fullmag_ir::EigenNormalizationIR::UnitL2,
            damping_policy: fullmag_ir::EigenDampingPolicyIR::Ignore,
            enable_exchange: true,
            enable_demag: true,
            interfacial_dmi: None,
            dmi_interface_normal: None,
            bulk_dmi: None,
            external_field: None,
            gyromagnetic_ratio: 2.211e5,
            precision: fullmag_ir::ExecutionPrecision::Double,
            exchange_bc: fullmag_ir::ExchangeBoundaryCondition::Neumann,
            spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::default(),
            demag_realization: Some(demag_realization),
            air_box_config: Some(fullmag_ir::AirBoxConfigIR {
                factor: 4.0,
                grading: 1.4,
                boundary_marker: 20,
                bc_kind: bc_kind.map(str::to_string),
                robin_beta_mode: robin_beta_mode.map(str::to_string),
                robin_beta_factor: Some(2.0),
                shape: Some("bbox".to_string()),
                factor_source: None,
                boundary_marker_source: None,
            }),
            mode_tracking: None,
            dispersion_validation: None,
            k0_kittel_validation: None,
            solver_policy: None,
            magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox,
            include_mechanics: false,
            mechanical_plan: None,
            equilibrium_mechanics: None,
            mechanical_damping_policy: None,
            mtj_interfaces: None,
        }
    }

    #[test]
    fn c1_two_axis_periodic_floquet_emits_exact_dtn_robin_for_nonzero_k_parallel_and_pure_neumann_at_gamma() {
        // 2-axis periodic (x, y), Robin planned:
        // k = 0 -> pure_neumann
        let gamma_plan = make_plan_with_periodic_axes(
            2,
            Some("robin"),
            Some("dipole"),
            fullmag_ir::ResolvedFemDemagIR::PoissonRobin,
            [0.0, 0.0, 0.0],
        );
        assert_eq!(
            shared_domain_modal_outer_boundary(&gamma_plan).unwrap(),
            ("pure_neumann", 0.0)
        );

        // k_parallel != 0 -> exact DtN Robin beta = |k_parallel|
        let k_plan = make_plan_with_periodic_axes(
            2,
            Some("robin"),
            Some("dipole"),
            fullmag_ir::ResolvedFemDemagIR::PoissonRobin,
            [3.0e6, 4.0e6, 9.0e6],
        );
        let (kind, beta) = shared_domain_modal_outer_boundary(&k_plan).unwrap();
        assert_eq!(kind, "dtn_robin");
        assert!((beta - 5.0e6).abs() < 1.0e-6, "expected |k_parallel|=5e6, got {beta}");

        // k_perp only (k_x = k_y = 0, k_z != 0) -> pure_neumann since |k_parallel| = 0
        let (perp_kind, perp_beta) =
            shared_domain_modal_outer_boundary_for_k(&gamma_plan, Some([0.0, 0.0, 7.0e6])).unwrap();
        assert_eq!((perp_kind, perp_beta), ("pure_neumann", 0.0));

        // Explicit dirichlet and pure_neumann remain honored even at nonzero k_parallel
        let dir_plan = make_plan_with_periodic_axes(
            2,
            Some("dirichlet"),
            None,
            fullmag_ir::ResolvedFemDemagIR::PoissonDirichlet,
            [3.0e6, 4.0e6, 0.0],
        );
        assert_eq!(
            shared_domain_modal_outer_boundary(&dir_plan).unwrap(),
            ("dirichlet", 0.0)
        );
        let neu_plan = make_plan_with_periodic_axes(
            2,
            Some("pure_neumann"),
            None,
            fullmag_ir::ResolvedFemDemagIR::PoissonRobin,
            [3.0e6, 4.0e6, 0.0],
        );
        assert_eq!(
            shared_domain_modal_outer_boundary(&neu_plan).unwrap(),
            ("pure_neumann", 0.0)
        );
    }

    #[test]
    fn r3_zero_and_one_axis_periodic_support_robin_local_dipole_and_dirichlet() {
        for periodic_axes in [0_usize, 1_usize] {
            let robin_plan = make_plan_with_periodic_axes(
                periodic_axes,
                Some("robin"),
                Some("dipole"),
                fullmag_ir::ResolvedFemDemagIR::PoissonRobin,
                [1.0e6, 0.0, 0.0],
            );
            let (kind, beta) = shared_domain_modal_outer_boundary(&robin_plan).unwrap();
            assert_eq!(kind, "robin");
            assert!(beta > 0.0);

            let local_plan = make_plan_with_periodic_axes(
                periodic_axes,
                Some("robin"),
                Some("local_dipole"),
                fullmag_ir::ResolvedFemDemagIR::PoissonRobin,
                [0.0, 0.0, 0.0],
            );
            assert_eq!(
                shared_domain_modal_outer_boundary(&local_plan).unwrap(),
                ("robin_local", 2.0)
            );

            let dir_plan = make_plan_with_periodic_axes(
                periodic_axes,
                Some("robin"),
                Some("dipole"),
                fullmag_ir::ResolvedFemDemagIR::PoissonDirichlet,
                [0.0, 0.0, 0.0],
            );
            assert_eq!(
                shared_domain_modal_outer_boundary(&dir_plan).unwrap(),
                ("dirichlet", 0.0)
            );
        }
    }

    #[test]
    fn robin_reference_extent_ignores_periodic_cell_width() {
        let extent = robin_reference_extent_m(
            [-80.0e-9, -40.0e-9, -25.0e-9],
            [80.0e-9, 40.0e-9, 25.0e-9],
            [true, true, false],
        );
        assert!((extent - 50.0e-9).abs() < 1.0e-18);
    }

    #[test]
    fn robin_reference_extent_uses_largest_open_axis() {
        let extent =
            robin_reference_extent_m([-1.0, -5.0, -2.0], [1.0, 5.0, 2.0], [true, false, false]);
        assert!((extent - 10.0).abs() < 1.0e-12);
    }

    #[test]
    fn robin_reference_extent_has_deterministic_all_periodic_fallback() {
        let extent =
            robin_reference_extent_m([-1.0, -2.0, -3.0], [1.0, 2.0, 3.0], [true, true, true]);
        assert!((extent - 6.0).abs() < 1.0e-12);
    }

    #[test]
    fn two_axis_periodic_dtn_robin_folds_wavevector_into_first_brillouin_zone() {
        let period = 100.0e-9;
        let g = std::f64::consts::TAU / period;
        // At exact reciprocal lattice vector k = (G, 0, 0), seam phase exp(-i G L) = 1
        // matches Gamma, so exterior BC must fold to pure_neumann instead of beta = G.
        let reciprocal_gamma = make_plan_with_periodic_axes(
            2,
            Some("robin"),
            Some("dipole"),
            fullmag_ir::ResolvedFemDemagIR::PoissonRobin,
            [g, 0.0, 0.0],
        );
        assert_eq!(
            shared_domain_modal_outer_boundary(&reciprocal_gamma).unwrap(),
            ("pure_neumann", 0.0)
        );

        // Beyond first BZ at k_x = 1.25 * G -> reduced |q_x| = 0.25 * G.
        let folded_plan = make_plan_with_periodic_axes(
            2,
            Some("robin"),
            Some("dipole"),
            fullmag_ir::ResolvedFemDemagIR::PoissonRobin,
            [1.25 * g, 0.0, 0.0],
        );
        let (kind, beta) = shared_domain_modal_outer_boundary(&folded_plan).unwrap();
        assert_eq!(kind, "dtn_robin");
        assert!(
            (beta - 0.25 * g).abs() <= 1.0e-6 * g,
            "expected folded |q_parallel| = {}, got {beta}",
            0.25 * g
        );
    }

    #[test]
    fn one_axis_periodic_waveguide_robin_scales_with_modified_helmholtz_axial_decay() {
        let k0_plan = make_plan_with_periodic_axes(
            1,
            Some("robin"),
            Some("dipole"),
            fullmag_ir::ResolvedFemDemagIR::PoissonRobin,
            [0.0, 0.0, 0.0],
        );
        let (_, beta0) = shared_domain_modal_outer_boundary(&k0_plan).unwrap();
        let kx = 25.0e6; // within 1st BZ (pi / 100 nm = 31.42e6 rad/m)
        let (kind, beta_k) =
            shared_domain_modal_outer_boundary_for_k(&k0_plan, Some([kx, 0.0, 0.0])).unwrap();
        assert_eq!(kind, "robin");
        let expected = kx.hypot(beta0);
        assert!(
            (beta_k - expected).abs() <= 1.0e-9 * expected,
            "expected modified-Helmholtz Robin beta {expected}, got {beta_k}"
        );
    }
}

#[derive(Debug, Clone)]
pub(super) struct OwnedModalEigenCsrMatrix {
    pub(super) row_count: u64,
    pub(super) column_count: u64,
    pub(super) row_offsets: Vec<u32>,
    pub(super) column_indices: Vec<u32>,
    pub(super) values: Vec<f64>,
}

impl OwnedModalEigenCsrMatrix {
    pub(super) fn from_dense(
        row_count: u64,
        column_count: u64,
        values: &[f64],
    ) -> Result<Self, RunError> {
        let expected = row_count
            .checked_mul(column_count)
            .and_then(|count| usize::try_from(count).ok())
            .ok_or_else(|| RunError {
                message: "PA-E4b Poisson-airbox payload dense block dimensions overflow"
                    .to_string(),
            })?;
        if values.len() != expected {
            return Err(RunError {
                message: "PA-E4b Poisson-airbox payload dense block shape mismatch".to_string(),
            });
        }
        let mut row_offsets = Vec::with_capacity(row_count as usize + 1);
        let mut column_indices = Vec::new();
        let mut csr_values = Vec::new();
        row_offsets.push(0);
        for row in 0..row_count {
            for column in 0..column_count {
                let value = values[(row * column_count + column) as usize];
                if value != 0.0 {
                    let column = u32::try_from(column).map_err(|_| RunError {
                        message: "PA-E4b Poisson-airbox payload CSR column index overflow"
                            .to_string(),
                    })?;
                    column_indices.push(column);
                    csr_values.push(value);
                }
            }
            row_offsets.push(u32::try_from(csr_values.len()).map_err(|_| RunError {
                message: "PA-E4b Poisson-airbox payload CSR nnz overflow".to_string(),
            })?);
        }
        Ok(Self {
            row_count,
            column_count,
            row_offsets,
            column_indices,
            values: csr_values,
        })
    }

    pub(super) fn view(&self) -> native_fem::NativeModalEigenCsrMatrixView<'_> {
        native_fem::NativeModalEigenCsrMatrixView {
            row_count: self.row_count,
            column_count: self.column_count,
            row_offsets: &self.row_offsets,
            column_indices: &self.column_indices,
            values: &self.values,
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct OwnedModalEigenPoissonAirboxBlockProblem {
    pub(super) q_dof_count: u64,
    pub(super) phi_dof_count: u64,
    pub(super) a_qq_csr: OwnedModalEigenCsrMatrix,
    pub(super) a_qphi_csr: OwnedModalEigenCsrMatrix,
    pub(super) a_phiq_csr: OwnedModalEigenCsrMatrix,
    pub(super) a_phiphi_csr: OwnedModalEigenCsrMatrix,
    pub(super) b_qq_csr: OwnedModalEigenCsrMatrix,
    pub(super) phi_mean_weights: Vec<f64>,
    pub(super) target_frequency_hz: f64,
    pub(super) expected_reference_frequency_hz: f64,
    pub(super) magnetic_pair_count: u64,
    pub(super) airbox_pair_count: u64,
    pub(super) outer_boundary_kind: &'static str,
    pub(super) robin_beta: f64,
    pub(super) gauge_policy: &'static str,
    pub(super) gauge_reason: &'static str,
    pub(super) assembly_kind: &'static str,
}

pub(super) fn modal_shared_domain_equivalence_classes(
    topology: &MeshTopology,
) -> Result<(Vec<u32>, u64, Vec<u32>, u64), RunError> {
    let node_count = topology.n_nodes;
    let mut parent: Vec<usize> = (0..node_count).collect();
    fn find(parent: &mut [usize], node: usize) -> usize {
        if parent[node] != node {
            let root = find(parent, parent[node]);
            parent[node] = root;
        }
        parent[node]
    }
    for (_, node_a, node_b) in &topology.periodic_node_pairs {
        let a = *node_a as usize;
        let b = *node_b as usize;
        if a >= node_count || b >= node_count {
            return Err(RunError {
                message: "shared-domain modal periodic node pair is outside the mesh".to_string(),
            });
        }
        let root_a = find(&mut parent, a);
        let root_b = find(&mut parent, b);
        if root_a != root_b {
            // Certificate v6 orders classes by their minimum global node.
            // Keep that representative independent of pair direction/order.
            parent[root_a.max(root_b)] = root_a.min(root_b);
        }
    }
    let mut scalar_roots = std::collections::BTreeMap::<usize, u32>::new();
    let mut scalar_classes = vec![0_u32; node_count];
    for node in 0..node_count {
        let root = find(&mut parent, node);
        let class = if let Some(class) = scalar_roots.get(&root) {
            *class
        } else {
            let class = scalar_roots.len() as u32;
            scalar_roots.insert(root, class);
            class
        };
        scalar_classes[node] = class;
    }
    let mut magnetic_roots = std::collections::BTreeMap::<usize, u32>::new();
    let mut root_has_magnetic = std::collections::BTreeMap::<usize, bool>::new();
    let mut root_has_air = std::collections::BTreeMap::<usize, bool>::new();
    for node in 0..node_count {
        let root = find(&mut parent, node);
        if topology.magnetic_node_volumes[node] > 0.0 {
            root_has_magnetic.insert(root, true);
        } else {
            root_has_air.insert(root, true);
        }
    }
    for root in root_has_magnetic.keys() {
        if root_has_air.get(root).copied().unwrap_or(false) {
            return Err(RunError {
                message:
                    "shared-domain modal periodic equivalence class mixes magnetic and air nodes"
                        .to_string(),
            });
        }
        magnetic_roots.insert(*root, magnetic_roots.len() as u32);
    }
    let mut magnetic_classes = vec![u32::MAX; node_count];
    for node in 0..node_count {
        if topology.magnetic_node_volumes[node] > 0.0 {
            let root = find(&mut parent, node);
            magnetic_classes[node] = *magnetic_roots.get(&root).ok_or_else(|| RunError {
                message: "shared-domain modal magnetic equivalence class is incomplete".to_string(),
            })?;
        }
    }
    Ok((
        scalar_classes,
        scalar_roots.len() as u64,
        magnetic_classes,
        magnetic_roots.len() as u64,
    ))
}

/// Bind the class maps handed to native to the accepted periodic certificate.
///
/// The native ABI receives compact class maps rather than the full certificate
/// object.  Rebuilding the maps here and recording their content digests makes
/// that projection fail closed: a stale/tampered map cannot be paired with a
/// current certificate or linearization state and still reach the solver.
pub(super) fn build_modal_certificate_map_binding(
    plan: &FemEigenPlanIR,
    topology: &MeshTopology,
    certificate: &fullmag_ir::PeriodicMeshCertificateV6IR,
    scalar_classes: &[u32],
    scalar_class_count: u64,
    magnetic_classes: &[u32],
    magnetic_class_count: u64,
) -> Result<(serde_json::Value, String), RunError> {
    if certificate.schema_version != "periodic_mesh_certificate.v6"
        || certificate.certificate_status != "accepted"
    {
        return Err(RunError {
            message: "periodic_mesh_certificate_equivalence_map_binding_requires_accepted_v6"
                .to_string(),
        });
    }
    let expected_topology_fingerprint = plan.mesh.topology_fingerprint_v6();
    if certificate.topology_fingerprint != expected_topology_fingerprint {
        return Err(RunError {
            message: format!(
                "periodic_mesh_certificate_equivalence_map_binding_topology_mismatch: certificate='{}' mesh='{}'",
                certificate.topology_fingerprint, expected_topology_fingerprint
            ),
        });
    }
    let (expected_scalar, expected_scalar_count, expected_magnetic, expected_magnetic_count) =
        modal_shared_domain_equivalence_classes(topology)?;
    if scalar_classes != expected_scalar
        || scalar_class_count != expected_scalar_count
        || magnetic_classes != expected_magnetic
        || magnetic_class_count != expected_magnetic_count
    {
        return Err(RunError {
            message: "periodic_mesh_certificate_equivalence_map_binding_map_mismatch".to_string(),
        });
    }

    let scalar_map_sha256 =
        shared_domain_content_digest("periodic_modal_scalar_reduced_node_map", scalar_classes)?;
    let magnetic_map_sha256 =
        shared_domain_content_digest("periodic_modal_magnetic_reduced_node_map", magnetic_classes)?;
    let binding = serde_json::json!({
        "schema_version": "periodic_modal_equivalence_map_binding.v1",
        "certificate_schema": certificate.schema_version,
        "certificate_status": certificate.certificate_status,
        "certificate_topology_fingerprint": certificate.topology_fingerprint,
        "certificate_scalar_equivalence_classes_sha256": certificate.scalar_equivalence_classes_sha256,
        "certificate_magnetic_equivalence_classes_sha256": certificate.magnetic_equivalence_classes_sha256,
        "scalar_reduced_node_count": scalar_classes.len(),
        "scalar_reduced_node_class_count": scalar_class_count,
        "scalar_reduced_node_sha256": scalar_map_sha256,
        "magnetic_reduced_node_count": magnetic_classes.len(),
        "magnetic_reduced_node_class_count": magnetic_class_count,
        "magnetic_reduced_node_sha256": magnetic_map_sha256,
    });
    let binding_digest =
        shared_domain_content_digest("periodic_modal_equivalence_map_binding", &binding)?;
    Ok((binding, binding_digest))
}

#[cfg(test)]
mod canonical_periodic_map_tests {
    use super::*;

    fn topology() -> MeshTopology {
        let mesh = fullmag_ir::MeshIR {
            quadratic_geometry: None,
            mesh_name: "canonical_periodic_map_fixture".to_string(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
            ],
            cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
            element_markers: vec![1],
            facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2]]),
            boundary_markers: vec![1],
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            per_domain_quality: std::collections::HashMap::new(),
        };
        MeshTopology::from_ir(&mesh).expect("valid tet4 fixture")
    }

    #[test]
    fn canonical_periodic_maps_are_pair_order_and_direction_invariant() {
        let mut topology = topology();
        for pairs in [
            vec![(3, 0), (2, 1)],
            vec![(1, 2), (0, 3)],
            vec![(2, 1), (3, 0), (0, 3)],
        ] {
            topology.periodic_node_pairs = pairs
                .into_iter()
                .map(|(a, b)| ("x".to_string(), a, b))
                .collect();
            let (scalar, ns, magnetic, nm) =
                modal_shared_domain_equivalence_classes(&topology).unwrap();
            assert_eq!(scalar, vec![0, 1, 1, 0]);
            assert_eq!(magnetic, vec![0, 1, 1, 0]);
            assert_eq!((ns, nm), (2, 2));
        }
    }

    #[test]
    fn canonical_periodic_maps_preserve_air_sentinel_and_reject_mixed_classes() {
        let mut topology = topology();
        topology.magnetic_node_volumes[1] = 0.0;
        topology.magnetic_node_volumes[2] = 0.0;
        topology.periodic_node_pairs = vec![("x".into(), 3, 0), ("x".into(), 2, 1)];
        let (scalar, ns, magnetic, nm) =
            modal_shared_domain_equivalence_classes(&topology).unwrap();
        assert_eq!(scalar, vec![0, 1, 1, 0]);
        assert_eq!(magnetic, vec![0, u32::MAX, u32::MAX, 0]);
        assert_eq!((ns, nm), (2, 1));
        topology.periodic_node_pairs.push(("x".into(), 0, 1));
        assert!(modal_shared_domain_equivalence_classes(&topology)
            .unwrap_err()
            .message
            .contains("mixes magnetic and air"));
    }

    #[test]
    fn canonical_periodic_maps_reject_out_of_mesh_pairs() {
        let mut topology = topology();
        topology.periodic_node_pairs = vec![("x".into(), 0, 4)];
        assert!(modal_shared_domain_equivalence_classes(&topology)
            .unwrap_err()
            .message
            .contains("outside the mesh"));
    }
}
