//! Shared FDM multilayer runner helpers.

use crate::scalar_metrics::weighted_average_m_from_object_scalars;
use crate::types::{StateObservables, StepStats};
use fullmag_engine::mtj_observables::{
    MtjElectricalObservables, VortexCoreObservables, VortexTrackerConfig,
};
use fullmag_ir::{FdmMultilayerPlanIR, IntegratorChoice, OutputIR};
use fullmag_quantities::step_data::{MtjElectricalObservablesRow, VortexCoreObservablesRow};

#[derive(Debug, Clone)]
pub(crate) struct ResolvedVortexTrackerParams {
    pub target_layer_index: usize,
    pub target_object_id: Option<String>,
    pub config: VortexTrackerConfig,
}

pub(crate) fn resolve_vortex_tracker_config(
    runtime_metadata: Option<&std::collections::BTreeMap<String, serde_json::Value>>,
) -> (Option<String>, VortexTrackerConfig) {
    let mut target_object_id = None;
    let mut config = VortexTrackerConfig::default();
    if let Some(vortex_meta) = runtime_metadata.and_then(|meta| meta.get("vortex_diagnostics")) {
        if let Some(target_id) = vortex_meta
            .get("target_object_id")
            .and_then(serde_json::Value::as_str)
        {
            let trimmed = target_id.trim();
            if !trimmed.is_empty() {
                target_object_id = Some(trimmed.to_string());
            }
        }
        if let Some(v) = vortex_meta
            .get("min_abs_mz")
            .and_then(serde_json::Value::as_f64)
            .filter(|v| v.is_finite() && *v > 0.0 && *v < 1.0)
        {
            config.min_abs_mz = v;
        }
        if let Some(v) = vortex_meta
            .get("weight_power")
            .or_else(|| vortex_meta.get("centroid_exponent"))
            .and_then(serde_json::Value::as_f64)
            .filter(|v| v.is_finite() && *v > 0.0)
        {
            config.weight_power = v;
        }
        if let Some(v) = vortex_meta
            .get("chirality_r_in_m")
            .or_else(|| vortex_meta.get("chirality_inner_radius"))
            .and_then(serde_json::Value::as_f64)
            .filter(|v| v.is_finite() && *v >= 0.0)
        {
            config.chirality_r_in_m = v;
        }
        if let Some(v) = vortex_meta
            .get("local_energy_aperture_m")
            .or_else(|| vortex_meta.get("aperture_radius"))
            .and_then(serde_json::Value::as_f64)
            .filter(|v| v.is_finite() && *v > 0.0)
        {
            config.local_energy_aperture_m = v;
        }
    }
    (target_object_id, config)
}

pub(crate) fn resolve_vortex_tracker_params(
    plan: &FdmMultilayerPlanIR,
    runtime_metadata: Option<&std::collections::BTreeMap<String, serde_json::Value>>,
) -> ResolvedVortexTrackerParams {
    let mut target_layer_index = plan.layers.len().saturating_sub(1);
    let (target_object_id, config) = resolve_vortex_tracker_config(runtime_metadata);
    if let Some(ref target_id) = target_object_id {
        if let Some(idx) = plan.layers.iter().position(|layer| {
            layer.object_id == *target_id || layer.magnet_name == *target_id
        }) {
            target_layer_index = idx;
        }
    }
    ResolvedVortexTrackerParams {
        target_layer_index,
        target_object_id,
        config,
    }
}

pub(crate) fn outputs_request_vortex_core(outputs: &[OutputIR]) -> bool {
    outputs.iter().any(|output| match output {
        OutputIR::Scalar { name, .. }
        | OutputIR::ScalarAuto { name, .. }
        | OutputIR::ScalarResolvedAuto { name, .. } => name.starts_with("vortex_core_"),
        _ => false,
    })
}

pub(crate) fn mtj_electrical_row_from_engine(
    obs: &MtjElectricalObservables,
) -> MtjElectricalObservablesRow {
    MtjElectricalObservablesRow {
        mtj_resistance_ohm: obs.mtj_resistance_ohm,
        mtj_conductance_s: obs.mtj_conductance_s,
        mtj_voltage_v: obs.mtj_voltage_v,
        mtj_current_a: obs.mtj_current_a,
        mtj_tmr_ratio: obs.mtj_tmr_ratio,
        mtj_joule_power_w: obs.mtj_joule_power_w,
        mtj_breakdown_ratio: obs.mtj_breakdown_ratio,
        spin_diode_rectified_voltage_v: obs.spin_diode_rectified_voltage_v,
        spin_diode_in_phase_v: obs.spin_diode_in_phase_v,
        spin_diode_quadrature_v: obs.spin_diode_quadrature_v,
        spin_diode_sensitivity_v_per_w: obs.spin_diode_sensitivity_v_per_w,
    }
}

pub(crate) fn vortex_core_row_from_engine(
    obs: &VortexCoreObservables,
) -> VortexCoreObservablesRow {
    VortexCoreObservablesRow {
        x_m: obs.x_m,
        y_m: obs.y_m,
        polarity: obs.polarity,
        chirality: obs.chirality,
        core_radius_m: obs.core_radius_m,
        core_local_energy_j: obs.core_local_energy_j,
        multi_core_detected: obs.multi_core_detected,
    }
}

/// Compute a conservative Heun exchange/demag/anisotropy/interlayer CFL-safe timestep [s].
pub(crate) fn compute_cfl_safe_heun_dt(plan: &FdmMultilayerPlanIR, dt_cap_s: f64) -> f64 {
    let gamma = plan.gyromagnetic_ratio.abs().max(1.0e4);
    let mut omega_max = 1.0_f64;
    for layer in &plan.layers {
        let ms = layer.material.saturation_magnetisation.abs().max(1.0);
        let aex = layer.material.exchange_stiffness.abs();
        let [nx, ny, nz] = layer.native_grid;
        let [dx, dy, dz] = layer.native_cell_size;
        let mut inv_h2 = 0.0;
        if nx > 1 && dx > 0.0 {
            inv_h2 += 1.0 / (dx * dx);
        }
        if ny > 1 && dy > 0.0 {
            inv_h2 += 1.0 / (dy * dy);
        }
        if nz > 1 && dz > 0.0 {
            inv_h2 += 1.0 / (dz * dz);
        }
        let h_ex_max = (4.0 * aex) / (fullmag_engine::MU0 * ms) * inv_h2;
        let h_demag_max = if plan.enable_demag { ms } else { 0.0 };
        let h_ani_max = (2.0 * layer.material.uniaxial_anisotropy_ku1.unwrap_or(0.0).abs())
            / (fullmag_engine::MU0 * ms);
        let h_ext_max = plan.external_field.map_or(0.0, |h| {
            (h[0] * h[0] + h[1] * h[1] + h[2] * h[2]).sqrt()
        });
        let alpha = layer.material.damping.abs();
        let h_tot = h_ex_max + h_demag_max + h_ani_max + h_ext_max;
        omega_max = omega_max.max(gamma * (1.0 + alpha) * h_tot);
    }
    for iec in &plan.interlayer_couplings {
        let j_eff = iec.local_samples.iter().fold(
            iec.j1_j_per_m2.abs() + 2.0 * iec.j2_j_per_m2.abs(),
            |bound, s| bound.max(s.j1_j_per_m2.abs() + 2.0 * s.j2_j_per_m2.abs()),
        );
        for &li in &[iec.lower_layer_index as usize, iec.upper_layer_index as usize] {
            if let Some(layer) = plan.layers.get(li) {
                let ms = layer.material.saturation_magnetisation.abs().max(1.0);
                let dz = layer.native_cell_size[2].max(1.0e-12);
                let h_ie = j_eff / (fullmag_engine::MU0 * ms * dz);
                omega_max = omega_max.max(gamma * (1.0 + layer.material.damping.abs()) * h_ie);
            }
        }
    }
    for eb in &plan.exchange_bias_interfaces {
        if let Some(layer) = plan.layers.get(eb.target_layer_index as usize) {
            let ms = layer.material.saturation_magnetisation.abs().max(1.0);
            let dz = layer.native_cell_size[2].max(1.0e-12);
            let h_eb = (eb.j_eb_j_per_m2.abs() + 2.0 * eb.k_rot_j_per_m2.abs())
                / (fullmag_engine::MU0 * ms * dz);
            omega_max = omega_max.max(gamma * (1.0 + layer.material.damping.abs()) * h_eb);
        }
    }
    (0.25 / omega_max).clamp(1.0e-15, dt_cap_s.max(1.0e-15))
}

pub(crate) type MultilayerVectorState = Vec<Vec<[f64; 3]>>;

pub(crate) fn explicit_rk_step<F>(
    initial: &MultilayerVectorState,
    dt: f64,
    integrator: IntegratorChoice,
    mut rhs: F,
) -> Result<MultilayerVectorState, String>
where
    F: FnMut(&MultilayerVectorState) -> Result<MultilayerVectorState, String>,
{
    explicit_rk_step_staged(initial, 0.0, dt, integrator, |_stage_idx, _t, _dt_s, y| {
        rhs(y)
    })
}

/// Staged explicit Runge-Kutta step passing `(stage_index, t_stage, dt_stage, m_stage)`
/// to `rhs` so stage-coupled external circuits, tunnel-barrier transport, VCMA, and
/// dynamic Oersted fields advance on exact Butcher abscissae.
pub(crate) fn explicit_rk_step_staged<F>(
    initial: &MultilayerVectorState,
    t0: f64,
    dt: f64,
    integrator: IntegratorChoice,
    mut rhs: F,
) -> Result<MultilayerVectorState, String>
where
    F: FnMut(usize, f64, f64, &MultilayerVectorState) -> Result<MultilayerVectorState, String>,
{
    let k1 = rhs(0, t0, 0.0, initial)?;
    match integrator {
        IntegratorChoice::Heun => {
            let y2 = combine_normalized(initial, &[(&k1, dt)])?;
            let k2 = rhs(1, t0 + dt, dt, &y2)?;
            combine_normalized(initial, &[(&k1, 0.5 * dt), (&k2, 0.5 * dt)])
        }
        IntegratorChoice::Rk4 => {
            let y2 = combine_normalized(initial, &[(&k1, 0.5 * dt)])?;
            let k2 = rhs(1, t0 + 0.5 * dt, 0.5 * dt, &y2)?;
            let y3 = combine_normalized(initial, &[(&k2, 0.5 * dt)])?;
            let k3 = rhs(2, t0 + 0.5 * dt, 0.5 * dt, &y3)?;
            let y4 = combine_normalized(initial, &[(&k3, dt)])?;
            let k4 = rhs(3, t0 + dt, dt, &y4)?;
            combine_normalized(
                initial,
                &[
                    (&k1, dt / 6.0),
                    (&k2, dt / 3.0),
                    (&k3, dt / 3.0),
                    (&k4, dt / 6.0),
                ],
            )
        }
        IntegratorChoice::Rk23 => {
            let y2 = combine_normalized(initial, &[(&k1, 0.5 * dt)])?;
            let k2 = rhs(1, t0 + 0.5 * dt, 0.5 * dt, &y2)?;
            let y3 = combine_normalized(initial, &[(&k2, 0.75 * dt)])?;
            let k3 = rhs(2, t0 + 0.75 * dt, 0.75 * dt, &y3)?;
            combine_normalized(
                initial,
                &[
                    (&k1, 2.0 * dt / 9.0),
                    (&k2, dt / 3.0),
                    (&k3, 4.0 * dt / 9.0),
                ],
            )
        }
        unsupported => Err(format!(
            "staged multilayer explicit RK does not implement {unsupported:?}"
        )),
    }
}

fn combine_normalized(
    initial: &MultilayerVectorState,
    increments: &[(&MultilayerVectorState, f64)],
) -> Result<MultilayerVectorState, String> {
    initial
        .iter()
        .enumerate()
        .map(|(layer_index, layer)| {
            layer
                .iter()
                .enumerate()
                .map(|(cell_index, m)| {
                    let mut value = *m;
                    for (stage, coefficient) in increments {
                        for component in 0..3 {
                            value[component] +=
                                coefficient * stage[layer_index][cell_index][component];
                        }
                    }
                    let norm = value
                        .iter()
                        .map(|component| component * component)
                        .sum::<f64>()
                        .sqrt();
                    // An inactive native-mask cell carries m = 0 and an exactly
                    // zero RHS; it stays empty rather than being normalized.
                    if norm == 0.0 && *m == [0.0; 3] {
                        return Ok([0.0; 3]);
                    }
                    if !norm.is_finite() || norm == 0.0 {
                        return Err(
                            "explicit RK stage produced a non-normalizable magnetization"
                                .to_string(),
                        );
                    }
                    Ok([value[0] / norm, value[1] / norm, value[2] / norm])
                })
                .collect()
        })
        .collect()
}

pub(crate) fn make_multilayer_step_stats(
    step: u64,
    time: f64,
    solver_dt: f64,
    wall_time_ns: u64,
    observables: &StateObservables,
) -> StepStats {
    let mut stats = StepStats {
        step,
        time,
        dt: solver_dt,
        e_ex: observables.exchange_energy,
        e_demag: observables.demag_energy,
        e_ext: observables.external_energy,
        e_ani: observables.anisotropy_energy,
        e_mel: observables.per_object_scalars.values().filter_map(|s| s.get("e_mel")).sum(),
        e_total: observables.total_energy,
        max_dm_dt: observables.max_dm_dt,
        max_rhs_norm_per_s: observables.max_dm_dt,
        max_h_eff: observables.max_h_eff,
        max_h_demag: observables.max_h_demag,
        max_torque_Apm: observables.max_torque_Apm,
        max_torque_T: observables.max_torque_Apm * crate::MU0,
        wall_time_ns,
        ..StepStats::default()
    };
    stats.set_dmi_energy_components(
        observables.dmi_energy - observables.rotated_dmi_energy,
        0.0,
        observables.rotated_dmi_energy,
    );
    stats.per_object_scalars = observables.per_object_scalars.clone();
    let averaged = weighted_average_m_from_object_scalars(&stats.per_object_scalars)
        .unwrap_or_else(|| {
            crate::scalar_metrics::average_magnetization_components(&observables.magnetization)
        });
    stats.mx = averaged[0];
    stats.my = averaged[1];
    stats.mz = averaged[2];
    stats
}

#[cfg(test)]
mod tests {
    use super::{explicit_rk_step, make_multilayer_step_stats, MultilayerVectorState};
    use crate::types::StateObservables;
    use fullmag_ir::IntegratorChoice;

    fn manufactured_rhs(state: &MultilayerVectorState) -> Result<MultilayerVectorState, String> {
        Ok(state
            .iter()
            .map(|layer| {
                layer
                    .iter()
                    .map(|m| [m[1] + 0.25 * m[0], -0.5 * m[0] + m[2], m[0] - 0.2 * m[2]])
                    .collect()
            })
            .collect())
    }

    fn assert_vector_close(actual: [f64; 3], expected: [f64; 3]) {
        for component in 0..3 {
            assert!((actual[component] - expected[component]).abs() < 1.0e-8);
        }
    }

    #[test]
    fn multilayer_heun_executes_heun_tableau() {
        let initial = vec![vec![[1.0, 0.0, 0.0]]];
        let actual =
            explicit_rk_step(&initial, 0.2, IntegratorChoice::Heun, manufactured_rhs).unwrap();
        assert_vector_close(actual[0][0], [0.98021667, -0.07564913, 0.18290020]);
    }

    #[test]
    fn multilayer_rk_keeps_inactive_mask_cells_empty() {
        // The second cell is an inactive native-mask slot: m = 0, zero RHS.
        let initial = vec![vec![[1.0, 0.0, 0.0], [0.0; 3]]];
        for integrator in [IntegratorChoice::Heun, IntegratorChoice::Rk4, IntegratorChoice::Rk23] {
            let actual = explicit_rk_step(&initial, 0.2, integrator, manufactured_rhs).unwrap();
            assert_eq!(actual[0][1], [0.0; 3]);
            let norm = actual[0][0].iter().map(|c| c * c).sum::<f64>().sqrt();
            assert!((norm - 1.0).abs() < 1.0e-12);
        }
        let collapsed = |state: &MultilayerVectorState| {
            Ok(state.iter().map(|layer| layer.iter().map(|m| [-5.0 * m[0], 0.0, 0.0]).collect()).collect())
        };
        assert!(explicit_rk_step(&initial, 0.2, IntegratorChoice::Heun, collapsed).is_err());
    }

    #[test]
    fn multilayer_rk4_executes_rk4_tableau() {
        let initial = vec![vec![[1.0, 0.0, 0.0]]];
        let heun =
            explicit_rk_step(&initial, 0.2, IntegratorChoice::Heun, manufactured_rhs).unwrap();
        let rk4 = explicit_rk_step(&initial, 0.2, IntegratorChoice::Rk4, manufactured_rhs).unwrap();
        assert_ne!(rk4, heun, "RK4 must not route through the Heun tableau");
        assert_vector_close(rk4[0][0], [0.98012969, -0.07565319, 0.18336407]);
    }

    #[test]
    fn multilayer_rk23_executes_bogacki_shampine_tableau() {
        let initial = vec![vec![[1.0, 0.0, 0.0]]];
        let heun =
            explicit_rk_step(&initial, 0.2, IntegratorChoice::Heun, manufactured_rhs).unwrap();
        let rk23 =
            explicit_rk_step(&initial, 0.2, IntegratorChoice::Rk23, manufactured_rhs).unwrap();
        assert_ne!(rk23, heun, "RK23 must not route through the Heun tableau");
        assert_vector_close(rk23[0][0], [0.98013383, -0.07563269, 0.18335039]);
    }

    #[test]
    fn multilayer_stats_keep_exact_torque_separate_from_rhs_norm() {
        let observables = StateObservables {
            magnetization: vec![[1.0, 0.0, 0.0]],
            torque_field: Vec::new(),
            exchange_field: Vec::new(),
            demag_field: Vec::new(),
            external_field: Vec::new(),
            antenna_field: Vec::new(),
            drive_field: Vec::new(),
            effective_field: Vec::new(),
            anisotropy_field: Vec::new(),
            dmi_field: Vec::new(),
            rotated_dmi_field: Vec::new(),
            magnetoelastic_field: Vec::new(),
            cubic_anisotropy_field: Vec::new(),
            bulk_dmi_field: Vec::new(),
            oersted_field: Vec::new(),
            thermal_field: Vec::new(),
            exchange_energy: 0.0,
            demag_energy: 0.0,
            external_energy: 0.0,
            drive_energy: 0.0,
            anisotropy_energy: 0.0,
            dmi_energy: 0.0,
            rotated_dmi_energy: 0.0,
            total_energy: 0.0,
            max_dm_dt: 13.0,
            max_rhs_all_norm_per_s: 13.0,
            max_h_eff: 0.0,
            max_h_demag: 0.0,
            max_torque_Apm: 0.0,
            max_torque_all_Apm: 0.0,
            per_object_scalars: std::collections::HashMap::new(),
        };

        let stats = make_multilayer_step_stats(1, 2.0, 0.1, 3, &observables);

        assert_eq!(stats.max_torque_Apm, 0.0);
        assert_eq!(stats.max_torque_T, 0.0);
        assert_eq!(stats.max_rhs_norm_per_s, 13.0);
    }
}
