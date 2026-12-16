//! Planner for the bounded, CPU-double Bloch dynamic-matrix realization.

use std::collections::{BTreeMap, BTreeSet};

use fullmag_ir::{
    BackendPlanIR, BackendTarget, BdmmInterfaceIR, BlochBasisIR, CouplingEndpointIR,
    CouplingKindIR, CouplingParametersIR, EigenDampingPolicyIR, EigenOperatorIR,
    EquilibriumSourceIR, ExecutionPlanIR, ExecutionPrecision, FdmDemagPeriodicityIR,
    FdmEigenPlanIR, FdmGridCertificateIR, FdmMaterialIR, FdmPlanIR, FdmRegionLegendEntryIR,
    GridDimensions, KSamplingIR, OutputIR, OutputPlanIR, ProblemIR, ProvenancePlanIR,
    SpinWaveBoundaryKindIR, StudyIR,
};

use crate::{error::PlanError, util::runtime_device_request, validate::validate_eigen_outputs};

fn unsupported(detail: impl AsRef<str>) -> PlanError {
    PlanError {
        reasons: vec![format!("fdm_bdmm: {}; fallback=none", detail.as_ref())],
    }
}

fn close_in_cell(a: f64, b: f64, pitch: f64) -> bool {
    (a - b).abs() <= 1.0e-8 * pitch.abs()
}

fn plus_z(normal: [f64; 3]) -> bool {
    let norm = normal.iter().map(|value| value * value).sum::<f64>().sqrt();
    norm.is_finite()
        && norm > 0.0
        && normal[0].abs() <= 1.0e-12 * norm
        && normal[1].abs() <= 1.0e-12 * norm
        && (normal[2] / norm - 1.0).abs() <= 1.0e-12
}

fn validate_material(base: &FdmPlanIR) -> Result<(), PlanError> {
    let material = &base.material;
    if material.uniaxial_anisotropy_ku2.is_some_and(|v| v != 0.0)
        || material
            .ku2_field
            .as_ref()
            .is_some_and(|v| v.iter().any(|x| *x != 0.0))
        || material.cubic_anisotropy_kc1.is_some_and(|v| v != 0.0)
        || material.cubic_anisotropy_kc2.is_some_and(|v| v != 0.0)
        || material.cubic_anisotropy_kc3.is_some_and(|v| v != 0.0)
        || base.rotated_interfacial_dmi.is_some()
        || base.bulk_dmi.is_some()
        || base.dbulk_field.is_some()
        || material.exchange_face_x_plus.is_some()
        || material.exchange_face_y_plus.is_some()
        || material.exchange_face_z_plus.is_some()
        || !base.inter_region_exchange.is_empty()
    {
        return Err(unsupported(
            "supports Ku1, harmonic exchange and interfacial DMI along +z",
        ));
    }
    if base
        .dmi_interface_normal
        .is_some_and(|normal| !plus_z(normal))
        || material.dmi_vector_field.as_ref().is_some_and(|field| {
            field
                .iter()
                .any(|d| !d.iter().all(|v| v.is_finite()) || d[0] != 0.0 || d[1] != 0.0)
        })
    {
        return Err(unsupported("interfacial DMI must have a +z normal"));
    }
    if base.frozen_spins.is_some()
        || base
            .active_mask
            .as_ref()
            .is_some_and(|mask| mask.iter().any(|active| !active))
        || base.boundary_geometry.is_some()
        || !base.field_drives.is_empty()
        || !base.antenna_zeeman_masks.is_empty()
        || !base.spin_transport_plans.is_empty()
        || !base.fdm_gpu_charge_transports.is_empty()
        || base.temperature.unwrap_or(0.0) > 0.0
        || base.current_density.is_some()
        || base.slonczewski_formula_version.is_some()
    {
        return Err(unsupported(
            "requires fully active, unconstrained cells without drives or transport",
        ));
    }
    Ok(())
}

fn field_value<T: Copy>(
    field: &Option<Vec<T>>,
    index: usize,
    default: T,
    n: usize,
) -> Result<T, PlanError> {
    match field {
        Some(values) if values.len() == n => Ok(values[index]),
        Some(_) => Err(unsupported(
            "material field length does not match the native layer",
        )),
        None => Ok(default),
    }
}

fn authored_material<'a>(
    problem: &'a ProblemIR,
    magnet_name: &str,
) -> Result<&'a fullmag_ir::MaterialIR, PlanError> {
    let magnet = problem.magnets.iter().find(|m| m.name == magnet_name)
        .ok_or_else(|| unsupported("resolved magnet has no authored identity"))?;
    problem.materials.iter().find(|m| m.name == magnet.material)
        .ok_or_else(|| unsupported("resolved magnet has no authored material"))
}

// The legacy per-cell material arrays and the canonical region/field
// assignments have no shared precedence contract. Reject overlapping
// declarations before copying the direct arrays to the resolved BDMM grid.
fn validate_direct_material_fields(problem: &ProblemIR) -> Result<(), PlanError> {
    use fullmag_ir::MaterialParameterNameIR as Parameter;
    for magnet in &problem.magnets {
        let material = authored_material(problem, &magnet.name)?;
        let geometry = problem.regions.iter().find(|r| r.name == magnet.region)
            .map(|r| r.geometry.as_str());
        let owns = |owner: &str| owner == magnet.name
            || magnet.object_id.as_deref() == Some(owner) || geometry == Some(owner);
        for (parameter, direct) in [
            (Parameter::Ms, material.ms_field.is_some()),
            (Parameter::Aex, material.a_field.is_some()),
            (Parameter::Alpha, material.alpha_field.is_some()),
        ] {
            if direct && (
                problem.material_parameter_fields.iter().any(|f| owns(&f.owner_object) && f.parameter == parameter)
                || problem.object_regions.iter().any(|r| r.enabled && owns(&r.owner_object)
                    && r.material_overrides.iter().any(|v| v.parameter == parameter))
            ) {
                return Err(unsupported("direct material arrays cannot overlap canonical assignments for the same parameter"));
            }
        }
    }
    Ok(())
}

/// Flatten a strictly conformal, contiguous stack into the one-grid envelope
/// consumed by the Bloch operator. The original interface resolver certifies
/// the complete touching surfaces before we translate them to z-plane indices.
fn flatten_stack(
    problem: &ProblemIR,
    stack: fullmag_ir::FdmMultilayerPlanIR,
    has_demag: bool,
) -> Result<(FdmPlanIR, Vec<BdmmInterfaceIR>), PlanError> {
    let layers = &stack.layers;
    if layers.is_empty() {
        return Err(unsupported("requires at least one magnetic layer"));
    }
    if !stack.exchange_bias_interfaces.is_empty()
        || !stack.interfacial_anisotropies.is_empty()
        || stack.mtj_transport.is_some()
        || stack.tier2_spin_transport.is_some()
        || stack.frozen_spins.is_some()
    {
        return Err(unsupported(
            "exchange bias, interface anisotropy and transport are unsupported",
        ));
    }
    let mut order: Vec<usize> = (0..layers.len()).collect();
    order.sort_by(|&a, &b| layers[a].native_origin[2].total_cmp(&layers[b].native_origin[2]));
    let first = &layers[order[0]];
    let [nx, ny, _] = first.native_grid;
    let pitch = first.native_cell_size;
    if nx == 0 || ny != 1 || pitch.iter().any(|v| !v.is_finite() || *v <= 0.0) {
        return Err(unsupported(
            "requires an Nx by 1 by Nz grid with positive cell sizes",
        ));
    }
    let mut offsets = vec![0_u32; layers.len()];
    let mut nz = 0_u32;
    for &index in &order {
        let layer = &layers[index];
        if layer.native_grid[0] != nx
            || layer.native_grid[1] != 1
            || layer.native_grid[2] == 0
            || (0..3)
                .any(|axis| !close_in_cell(layer.native_cell_size[axis], pitch[axis], pitch[axis]))
            || (0..2).any(|axis| {
                !close_in_cell(
                    layer.native_origin[axis],
                    first.native_origin[axis],
                    pitch[axis],
                )
            })
            || !close_in_cell(
                layer.native_origin[2],
                first.native_origin[2] + nz as f64 * pitch[2],
                pitch[2],
            )
            || layer
                .native_active_mask
                .as_ref()
                .is_some_and(|m| m.iter().any(|active| !active))
        {
            return Err(unsupported("layers must share the same x/y footprint and cell sizes, touch in z, and be fully active"));
        }
        offsets[index] = nz;
        nz = nz
            .checked_add(layer.native_grid[2])
            .ok_or_else(|| unsupported("z cell count overflow"))?;
    }
    if nz > 128 || u64::from(nx) * u64::from(nz) > 2048 {
        return Err(unsupported("requires Nz <= 128 and Nx*Nz <= 2048"));
    }
    let mut interface_map = BTreeMap::<(usize, usize), (f64, f64)>::new();
    let adjacent: BTreeSet<_> = order.windows(2).map(|p| (p[0], p[1])).collect();
    let face_area = pitch[0] * pitch[1];
    for coupling in &stack.interlayer_couplings {
        let lo = coupling.lower_layer_index as usize;
        let hi = coupling.upper_layer_index as usize;
        if !adjacent.contains(&(lo, hi))
            || !coupling.j1_j_per_m2.is_finite()
            || !coupling.j2_j_per_m2.is_finite()
            || coupling.lower_cell_ids.len() != nx as usize
            || coupling.upper_cell_ids.len() != nx as usize
            || coupling.face_areas_m2.len() != nx as usize
        {
            return Err(unsupported(
                "IEC must connect adjacent complete z-facing layers",
            ));
        }
        let authored = problem
            .couplings
            .iter()
            .find(|c| c.enabled && c.coupling_id == coupling.coupling_id)
            .ok_or_else(|| unsupported("resolved IEC has no authored coupling"))?;
        let (source, target) = match (&authored.source, &authored.target) {
            (
                CouplingEndpointIR::Surface {
                    object: a,
                    selector: sa,
                },
                CouplingEndpointIR::Surface {
                    object: b,
                    selector: sb,
                },
            ) => ((a, sa), (b, sb)),
            _ => return Err(unsupported("IEC requires two surface endpoints")),
        };
        let belongs_to_lower =
            source.0 == &layers[lo].object_id || source.0 == &layers[lo].magnet_name;
        let (lower_selector, upper_selector) = if belongs_to_lower {
            (source.1, target.1)
        } else {
            (target.1, source.1)
        };
        if !is_facing_z(lower_selector, true) || !is_facing_z(upper_selector, false) {
            return Err(unsupported(
                "IEC selectors must select the touching top and bottom faces",
            ));
        }
        let lower_z = layers[lo].native_grid[2] - 1;
        for x in 0..nx {
            let i = x as usize;
            if coupling.lower_cell_ids[i] != lower_z * nx + x
                || coupling.upper_cell_ids[i] != x
                || !close_in_cell(coupling.face_areas_m2[i], face_area, face_area)
            {
                return Err(unsupported(
                    "IEC must cover each pair of facing cells exactly once",
                ));
            }
        }
        if interface_map
            .insert((lo, hi), (coupling.j1_j_per_m2, coupling.j2_j_per_m2))
            .is_some()
        {
            return Err(unsupported("duplicate IEC on a layer interface"));
        }
    }
    let interfaces = order
        .windows(2)
        .map(|pair| {
            let (j1, j2) = interface_map
                .get(&(pair[0], pair[1]))
                .copied()
                .unwrap_or((0.0, 0.0));
            let upper = offsets[pair[1]];
            BdmmInterfaceIR {
                lower: upper - 1,
                upper,
                j1,
                j2,
            }
        })
        .collect();

    let n_total = (nx * nz) as usize;
    let mut magnetization = Vec::with_capacity(n_total);
    let mut ms = Vec::with_capacity(n_total);
    let mut exchange = Vec::with_capacity(n_total);
    let mut alpha = Vec::with_capacity(n_total);
    let mut ku1 = Vec::with_capacity(n_total);
    let mut axes = Vec::with_capacity(n_total);
    let mut dmi = Vec::with_capacity(n_total);
    let mut region_mask = Vec::with_capacity(n_total);
    let mut region_owner = vec![0];
    let mut legend = Vec::new();
    for (layer_position, &index) in order.iter().enumerate() {
        let layer = &layers[index];
        let n = (layer.native_grid[0] * layer.native_grid[2]) as usize;
        if layer.initial_magnetization.len() != n {
            return Err(unsupported(
                "magnetization length does not match the native layer",
            ));
        }
        let mat = &layer.material;
        let authored = authored_material(problem, &layer.magnet_name)?;
        validate_layer_material(mat)?;
        let native_mask = layer
            .native_region_mask
            .as_ref()
            .ok_or_else(|| unsupported("missing native region mask"))?;
        if native_mask.len() != n {
            return Err(unsupported(
                "region mask length does not match the native layer",
            ));
        }
        let mut region_ids = BTreeMap::new();
        for &native_id in native_mask {
            let global_id = if let Some(&id) = region_ids.get(&native_id) {
                id
            } else {
                let id = (legend.len() + 1) as u32;
                let mut entry = if native_id == 0 {
                    FdmRegionLegendEntryIR {
                        numeric_id: id,
                        object_id: layer.object_id.clone(),
                        region_id: layer.layer_id.clone(),
                        priority: 0,
                    }
                } else {
                    layer
                        .native_region_legend
                        .as_ref()
                        .and_then(|entries| entries.iter().find(|e| e.numeric_id == native_id))
                        .cloned()
                        .ok_or_else(|| unsupported("native region has no legend"))?
                };
                entry.numeric_id = id;
                legend.push(entry);
                region_owner.push(layer_position as u32);
                region_ids.insert(native_id, id);
                id
            };
            region_mask.push(global_id);
        }
        for i in 0..n {
            ms.push(field_value(
                if authored.ms_field.is_some() { &authored.ms_field } else { &mat.ms_field },
                i,
                mat.saturation_magnetisation,
                n,
            )?);
            exchange.push(field_value(
                if authored.a_field.is_some() { &authored.a_field } else { &mat.a_field },
                i, mat.exchange_stiffness, n,
            )?);
            alpha.push(field_value(
                if authored.alpha_field.is_some() { &authored.alpha_field } else { &mat.alpha_field },
                i, mat.damping, n,
            )?);
            ku1.push(field_value(
                &mat.ku1_field,
                i,
                mat.uniaxial_anisotropy_ku1.unwrap_or(0.0),
                n,
            )?);
            axes.push(field_value(
                &mat.anisotropy_axis_field,
                i,
                mat.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]),
                n,
            )?);
            let d = stack.interfacial_dmi.unwrap_or(0.0);
            dmi.push(field_value(&mat.dmi_vector_field, i, [0.0, 0.0, d], n)?);
        }
        magnetization.extend_from_slice(&layer.initial_magnetization);
    }
    let mut material = first.material.clone();
    material.ms_field = Some(ms);
    material.a_field = Some(exchange);
    material.alpha_field = Some(alpha);
    material.ku1_field = Some(ku1);
    material.anisotropy_axis_field = Some(axes);
    material.dmi_vector_field = Some(dmi);
    let origin = first.native_origin;
    let counts = [nx, 1, nz];
    let certificate = FdmGridCertificateIR::new_with_masks(
        origin,
        counts,
        pitch,
        n_total as u64,
        n_total as u64 * crate::geometry::FDM_GRID_ESTIMATED_BYTES_PER_CELL,
        None,
        &region_mask,
    )
    .map_err(unsupported)?
    .with_region_legend(legend)
    .with_object_ids(layers.iter().map(|l| l.object_id.clone()).collect());
    let base = FdmPlanIR {
        origin_m: origin,
        grid: GridDimensions { cells: counts },
        cell_size: pitch,
        grid_certificate: Some(certificate),
        region_mask,
        region_owner,
        initial_magnetization: magnetization,
        material,
        enable_exchange: stack.enable_exchange,
        enable_demag: has_demag,
        external_field: stack.external_field,
        interfacial_dmi: stack.interfacial_dmi,
        dmi_interface_normal: stack.dmi_interface_normal,
        gyromagnetic_ratio: stack.gyromagnetic_ratio,
        precision: stack.precision,
        precision_policy: stack.precision_policy,
        exchange_bc: stack.exchange_bc,
        periodicity: problem.pbc.clone(),
        ..Default::default()
    };
    Ok((base, interfaces))
}

fn validate_layer_material(mat: &FdmMaterialIR) -> Result<(), PlanError> {
    if mat.uniaxial_anisotropy_ku2.is_some_and(|v| v != 0.0)
        || mat
            .ku2_field
            .as_ref()
            .is_some_and(|v| v.iter().any(|x| *x != 0.0))
        || mat.cubic_anisotropy_kc1.is_some_and(|v| v != 0.0)
        || mat.cubic_anisotropy_kc2.is_some_and(|v| v != 0.0)
        || mat.cubic_anisotropy_kc3.is_some_and(|v| v != 0.0)
        || mat.exchange_face_x_plus.is_some()
        || mat.exchange_face_y_plus.is_some()
        || mat.exchange_face_z_plus.is_some()
    {
        return Err(unsupported("supports Ku1 and harmonic exchange only"));
    }
    Ok(())
}

pub(crate) fn plan_fdm_bdmm(
    problem: &ProblemIR,
    resolved_backend: BackendTarget,
) -> Result<ExecutionPlanIR, PlanError> {
    let StudyIR::Eigenmodes {
        dynamics,
        operator,
        count,
        target,
        equilibrium,
        k_sampling,
        normalization,
        damping_policy,
        spin_wave_bc,
        magnetostatic_bc,
        mode_tracking,
        include_mechanics,
        equilibrium_mechanics,
        mechanical_damping_policy,
        bias_field_sweep,
        sampling,
    } = &problem.study
    else {
        return Err(unsupported("requires eigenmodes"));
    };
    let EigenOperatorIR::Bdmm(BlochBasisIR {
        harmonics,
        thickness_modes,
    }) = operator.kind
    else {
        return Err(unsupported("requires the BDMM operator"));
    };
    if resolved_backend != BackendTarget::Fdm
        || runtime_device_request(problem) != Some("cpu")
        || problem.backend_policy.execution_precision != ExecutionPrecision::Double
    {
        return Err(unsupported("select FDM, device='cpu' and double precision"));
    }
    if !matches!(
        equilibrium,
        EquilibriumSourceIR::Provided | EquilibriumSourceIR::RelaxedInitialState
    ) || *damping_policy != EigenDampingPolicyIR::Ignore
        || *normalization != fullmag_ir::EigenNormalizationIR::UnitL2
        || spin_wave_bc.kind() != SpinWaveBoundaryKindIR::Floquet
        || !spin_wave_bc.boundary_pair_ids().is_empty()
        || !magnetostatic_bc.is_open()
        || mode_tracking.is_some()
        || bias_field_sweep.is_some()
        || *include_mechanics
        || equilibrium_mechanics.is_some()
        || mechanical_damping_policy.is_some()
        || crate::mechanics::problem_has_v2_mechanics(problem)
    {
        return Err(unsupported("requires a conservative provided or relaxed equilibrium, grid Floquet seams, and open magnetostatics without mechanics, sweeps or explicit tracking"));
    }
    if !problem.pbc.as_ref().is_some_and(|pbc| {
        pbc.is_periodic(0)
            && pbc.is_periodic(1)
            && !pbc.is_periodic(2)
            && pbc.demag == FdmDemagPeriodicityIR::Open
    }) {
        return Err(unsupported(
            "requires periodic x/y, open z and open-space demagnetization",
        ));
    }
    let mut exchange_terms = 0;
    let mut demag_terms = 0;
    let mut zeeman_terms = 0;
    let mut dmi_terms = 0;
    for term in &problem.energy_terms {
        match term {
            fullmag_ir::EnergyTermIR::Exchange => exchange_terms += 1,
            fullmag_ir::EnergyTermIR::Demag { .. } => demag_terms += 1,
            fullmag_ir::EnergyTermIR::Zeeman { .. } => zeeman_terms += 1,
            fullmag_ir::EnergyTermIR::InterfacialDmi { .. } => dmi_terms += 1,
            _ => {
                return Err(unsupported(
                    "only exchange, uniform Zeeman, demag and +z interfacial DMI are supported",
                ))
            }
        }
    }
    if exchange_terms != 1
        || demag_terms > 1
        || zeeman_terms > 1
        || dmi_terms > 1
        || operator.include_demag != (demag_terms == 1)
    {
        return Err(unsupported(
            "requires one exchange term and matching demag intent",
        ));
    }
    if problem.magnets.is_empty()
        || !problem.field_drives.is_empty()
        || !problem.mask_field_drives.is_empty()
        || !problem.current_modules.is_empty()
        || !problem.spin_torque_modules.is_empty()
        || !problem.spin_transport_modules.is_empty()
        || !problem.magnetization_constraints.is_empty()
        || problem.current_density.is_some()
        || problem.temperature.unwrap_or(0.0) > 0.0
        || problem.exchange_bias_interfaces.iter().any(|v| v.enabled)
        || problem.interfacial_anisotropies.iter().any(|v| v.enabled)
        || problem.tunnel_barriers.iter().any(|v| v.enabled)
        || problem.couplings.iter().any(|c| {
            c.enabled
                && !(c.kind == CouplingKindIR::InterlayerExchange
                    && matches!(
                        c.parameters,
                        CouplingParametersIR::InterlayerExchange { .. }
                    )
                    && matches!((&c.source, &c.target),
                    (CouplingEndpointIR::Surface { selector: a, .. },
                     CouplingEndpointIR::Surface { selector: b, .. })
                    if valid_face_selector(a) && valid_face_selector(b)))
        })
    {
        return Err(unsupported("supports magnetic layers and complete z-facing IEC only, without other couplings, drives or constraints"));
    }
    validate_direct_material_fields(problem)?;
    if sampling.outputs.iter().any(|output| {
        !matches!(
            output,
            OutputIR::EigenSpectrum {
                fourier_projection: None,
                ..
            } | OutputIR::DispersionCurve { .. }
        )
    }) {
        return Err(unsupported(
            "supports eigen_spectrum without Fourier projection and dispersion_curve only",
        ));
    }
    if sampling
        .outputs
        .iter()
        .any(|output| matches!(output, OutputIR::DispersionCurve { .. }))
        && !matches!(k_sampling, Some(KSamplingIR::Path { .. }))
    {
        return Err(unsupported(
            "dispersion_curve requires a sampled wavevector path",
        ));
    }
    if k_sampling
        .as_ref()
        .is_some_and(|s| s.sample_count_hint() > 1025)
    {
        return Err(unsupported("supports at most 1025 wavevector samples"));
    }
    let mut output_errors = Vec::new();
    validate_eigen_outputs(
        &sampling.outputs,
        k_sampling.as_ref(),
        false,
        &mut output_errors,
    );
    if !output_errors.is_empty() {
        return Err(PlanError {
            reasons: output_errors,
        });
    }

    // Reuse the native geometry and material realization. The proxy has no
    // demag because the BDMM operator evaluates the open-space Bloch tensor.
    // The multilayer planner's time-domain periodic lane is CUDA-only, so
    // periodicity is restored after its geometry and IEC resolution.
    let mut proxy = problem.clone();
    proxy.physics_graph = None;
    proxy
        .energy_terms
        .retain(|term| !matches!(term, fullmag_ir::EnergyTermIR::Demag { .. }));
    if let Some(hints) = proxy
        .backend_policy
        .discretization_hints
        .as_mut()
        .and_then(|h| h.fdm.as_mut())
    {
        hints.demag = None;
    }
    let fullmag_ir::DynamicsIR::Llg {
        gyromagnetic_ratio, ..
    } = dynamics
    else {
        return Err(unsupported("requires LLG dynamics"));
    };
    proxy.study = StudyIR::TimeEvolution {
        dynamics: fullmag_ir::DynamicsIR::Llg {
            gyromagnetic_ratio: *gyromagnetic_ratio,
            integrator: "heun".into(),
            fixed_timestep: Some(1.0e-13),
            adaptive_timestep: None,
            field_refresh: None,
            mechanics: None,
        },
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![OutputIR::Field {
                name: "m".into(),
                every_seconds: 1.0e-12,
            }],
        },
        mechanics: None,
    };
    let has_demag = demag_terms == 1;
    let (realized, base, interfaces) = if problem.magnets.len() == 1 {
        let plan = crate::fdm::plan_fdm(&proxy, resolved_backend)?;
        let BackendPlanIR::Fdm(mut base) = plan.backend_plan.clone() else {
            return Err(unsupported("requires a resolved FDM grid"));
        };
        let authored = authored_material(problem, &problem.magnets[0].name)?;
        if authored.ms_field.is_some() {
            base.material.ms_field = authored.ms_field.clone();
        }
        if authored.a_field.is_some() {
            base.material.a_field = authored.a_field.clone();
        }
        if authored.alpha_field.is_some() {
            base.material.alpha_field = authored.alpha_field.clone();
        }
        base.enable_demag = has_demag;
        (plan, base, Vec::new())
    } else {
        proxy.pbc = None;
        let plan = crate::fdm::plan_fdm_multilayer(&proxy, resolved_backend)?;
        let BackendPlanIR::FdmMultilayer(stack) = plan.backend_plan.clone() else {
            return Err(unsupported("requires resolved native magnetic layers"));
        };
        let (base, interfaces) = flatten_stack(problem, stack, has_demag)?;
        (plan, base, interfaces)
    };
    validate_material(&base)?;
    let [nx, ny, nz] = base.grid.cells;
    if nx == 0
        || ny != 1
        || !(1..=128).contains(&nz)
        || u64::from(nx) * u64::from(nz) > 2048
        || base.initial_magnetization.len() as u64 != u64::from(nx) * u64::from(nz)
    {
        return Err(unsupported(
            "requires a fully active Nx by 1 by Nz grid with Nz <= 128 and Nx*Nz <= 2048",
        ));
    }
    let nh = match harmonics {
        Some(m) => u64::from(m) * 2 + 1,
        None => u64::from(nx),
    };
    let nt = thickness_modes.unwrap_or(nz);
    if nh > u64::from(nx) || nt == 0 || nt > nz {
        return Err(unsupported(
            "harmonics require 2*M+1 <= Nx and thickness_modes must lie in 1..=Nz",
        ));
    }
    let half_dimension = nh * u64::from(nt);
    if half_dimension * 2 > 512 || *count == 0 || u64::from(*count) > half_dimension {
        return Err(unsupported(
            "reduced dimension must be <= 512 and count must be in 1..=dimension/2",
        ));
    }
    let valid_k = |k: &[f64; 3]| fullmag_ir::bdmm_wavevector_in_first_bz(k, nx, base.cell_size);
    let valid_path = match k_sampling {
        None => true,
        Some(KSamplingIR::Single { k_vector }) => valid_k(k_vector),
        Some(KSamplingIR::Path { points, .. }) => points.iter().all(|p| valid_k(&p.k_vector)),
    };
    if !valid_path {
        return Err(unsupported(
            "wavevectors must lie in the signed first in-plane Brillouin zone with qz=0",
        ));
    }
    let eigen = FdmEigenPlanIR {
        fdm_base: base,
        elastodynamics: None,
        operator: operator.clone(),
        count: *count,
        target: target.clone(),
        equilibrium: equilibrium.clone(),
        equilibrium_mechanics: None,
        k_sampling: k_sampling.clone(),
        normalization: *normalization,
        damping_policy: *damping_policy,
        mechanical_damping_policy: None,
        spin_wave_bc: spin_wave_bc.clone(),
        bdmm_interfaces: interfaces,
    };
    eigen.validate_bdmm().map_err(unsupported)?;
    Ok(ExecutionPlanIR {
        common: realized.common,
        backend_plan: BackendPlanIR::FdmEigen(eigen),
        output_plan: OutputPlanIR { outputs: crate::sampling::runtime_outputs(problem) },
        provenance: ProvenancePlanIR {
            notes: vec!["FDM CPU FP64 Bloch dynamic matrix, signed wavevectors and open-space layered demagnetization".into()],
            ..Default::default()
        },
    })
}

fn valid_face_selector(selector: &str) -> bool {
    matches!(
        selector.trim().to_ascii_lowercase().as_str(),
        "auto" | "auto_facing" | "top" | "bottom" | "axial_cap:top" | "axial_cap:bottom"
    )
}

fn is_facing_z(selector: &str, lower: bool) -> bool {
    let selector = selector.trim().to_ascii_lowercase();
    matches!(selector.as_str(), "auto" | "auto_facing")
        || if lower {
            matches!(selector.as_str(), "top" | "axial_cap:top")
        } else {
            matches!(selector.as_str(), "bottom" | "axial_cap:bottom")
        }
}
