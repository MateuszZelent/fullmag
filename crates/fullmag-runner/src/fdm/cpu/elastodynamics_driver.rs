//! Coupled FDM CPU bidirectional magnetoelastic execution driver for
//! single-grid (`FdmPlanIR`) and shared mechanical-snapshot helpers for
//! multilayer (`FdmMultilayerPlanIR`).
//!
//! Enforces External Audit §3 P0.1 save-list invariance by construction:
//! the coupled magnetic-mechanical physics loop advances identically
//! regardless of `outputs`, and field snapshot reconstruction operates on
//! a non-mutating snapshot clone of `StaggeredMechanicalState`.

use std::time::Instant;

use fullmag_engine::{
    dot, normalized, scale, step_dp45_hermite_coupled, step_rk23_hermite_coupled, sub,
    CoupledMechanicsTarget, CoupledMultirateStepConfig, EngineError, ExchangeLlgProblem,
    ExchangeLlgState, FdmCpuElastodynamicsEngine, FftWorkspace, MechanicalEnergySummary,
    ReconstructedCellMechanics, SingleGridMagneticMapping, StaggeredMechanicalState, Vector3, MU0,
};
use fullmag_ir::{
    AxisBoundary, ExecutionPrecision, FdmElastodynamicsPlanIR, FdmMechanicalModeIR, FdmPlanIR,
    IntegratorChoice, OutputIR, RelaxationAlgorithmIR, StageCompletionIR,
};

use crate::artifact_pipeline::ArtifactRecorder;
use crate::schedules::{mechanical_stage_end, reduced_mechanical_step, FieldScheduleClock};
use crate::relaxation::{
    llg_overdamped_uses_pure_damping, resolve_stage_completion,
    RelaxationCompletionMetrics, RelaxationEnergyPlateauWindow, RelaxationTorqueConfirmation,
};
use crate::types::{
    ExecutedRun, ExecutionProvenance, FieldSnapshot, RunError, RunResult, RunStatus, StepStats,
};

/// Returns true for canonical mechanical field observables exported from `ReconstructedCellMechanics`
/// (or `H_mel` on the magnetic domain).
pub(crate) fn is_mechanical_field_name(name: &str) -> bool {
    matches!(
        name,
        "u" | "u_dot"
            | "eps"
            | "sigma"
            | "eden_el"
            | "eden_mel"
            | "eden_kin_el"
            | "omega_rot"
            | "sigma_rot"
            | "omega_lat_dot"
            | "sigma_edh"
            | "pressure"
            | "gl_strain"
            | "pk2_stress"
            | "pk1_stress"
            | "phi_e"
            | "e_field"
            | "d_field"
            | "H_mel"
    )
}

/// Convert FDM's engineering-shear Green-Lagrange Voigt buffer to the public
/// tensor-shear convention shared with `eps` and the FEM snapshot API.
pub(crate) fn convert_fdm_gl_strain_to_tensor(values: &mut [f64]) -> Result<(), RunError> {
    if values.len() % 6 != 0 {
        return Err(RunError {
            message: format!(
                "FDM gl_strain snapshot has {} values; expected a multiple of 6",
                values.len()
            ),
        });
    }
    for cell in values.chunks_exact_mut(6) {
        for shear in &mut cell[3..6] {
            *shear *= 0.5;
        }
    }
    Ok(())
}

#[cfg(test)]
mod mechanical_output_tests {
    use super::{convert_fdm_gl_strain_to_tensor, is_mechanical_field_name};

    #[test]
    fn finite_strain_fields_are_classified_and_fdm_shear_is_public_tensor_shear() {
        for name in ["gl_strain", "pk1_stress", "pk2_stress"] {
            assert!(is_mechanical_field_name(name), "{name}");
        }

        let mut values = [1.0, 2.0, 3.0, 4.0, -6.0, 8.0, 9.0, 10.0, 11.0, 12.0, 14.0, 16.0];
        convert_fdm_gl_strain_to_tensor(&mut values).unwrap();
        assert_eq!(values, [1.0, 2.0, 3.0, 2.0, -3.0, 4.0, 9.0, 10.0, 11.0, 6.0, 7.0, 8.0]);

        assert!(convert_fdm_gl_strain_to_tensor(&mut [0.0; 7]).is_err());
    }
}

/// Build `PiezoelectricExecutionTelemetry` for FDM runs when piezoelectricity is active.
pub(crate) fn build_fdm_piezo_telemetry(
    elasto_plan: &FdmElastodynamicsPlanIR,
    e_elec_j: f64,
    h_piezo_j: f64,
    gauss_residual_norm: f64,
    max_abs_phi_e_v: f64,
) -> Option<crate::types::PiezoelectricExecutionTelemetry> {
    if !elasto_plan.has_piezoelectricity {
        return None;
    }
    let piezo_mats: Vec<bool> = elasto_plan
        .materials_voigt_lab
        .iter()
        .map(|m| m.piezoelectric.is_some())
        .collect();
    let potential_dofs = elasto_plan
        .material_id_mask
        .iter()
        .filter(|&&mid| {
            mid > 0
                && piezo_mats
                    .get((mid - 1) as usize)
                    .copied()
                    .unwrap_or(false)
        })
        .count() as u64;
    Some(crate::types::PiezoelectricExecutionTelemetry {
        piezo_active: true,
        potential_order: 1,
        potential_dofs,
        floating_electrode_dofs: elasto_plan.floating_electrode_count as u64,
        e_elec_j,
        h_piezo_j,
        gauss_residual_norm,
        max_abs_phi_e_v,
    })
}

/// Build a canonical `FieldSnapshot` for a mechanical observable (on `mech_grid`)
/// or `H_mel` (on the magnetic grid).
pub(crate) fn build_mechanical_field_snapshot(
    name: &str,
    rec: &ReconstructedCellMechanics,
    h_mel_mag: Option<&[[f64; 3]]>,
    step: u64,
    time: f64,
    solver_dt: f64,
) -> Result<FieldSnapshot, RunError> {
    let rev = step.saturating_add(1);
    let snap = match name {
        "u" => FieldSnapshot {
            name: "u".to_string(),
            step,
            time,
            solver_dt,
            component_count: 3,
            component_order: "xyz".to_string(),
            location: "cell".to_string(),
            scope: "mech_grid".to_string(),
            revision: rev,
            values: FieldSnapshot::flatten_vec3(rec.u.clone()),
        },
        "u_dot" => FieldSnapshot {
            name: "u_dot".to_string(),
            step,
            time,
            solver_dt,
            component_count: 3,
            component_order: "xyz".to_string(),
            location: "cell".to_string(),
            scope: "mech_grid".to_string(),
            revision: rev,
            values: FieldSnapshot::flatten_vec3(rec.u_dot.clone()),
        },
        "eps" => FieldSnapshot {
            name: "eps".to_string(),
            step,
            time,
            solver_dt,
            component_count: 6,
            component_order: "xx,yy,zz,yz,xz,xy".to_string(),
            location: "cell".to_string(),
            scope: "mech_grid".to_string(),
            revision: rev,
            values: FieldSnapshot::flatten_vec6(rec.eps_tensor.clone()),
        },
        "sigma" => FieldSnapshot {
            name: "sigma".to_string(),
            step,
            time,
            solver_dt,
            component_count: 6,
            component_order: "xx,yy,zz,yz,xz,xy".to_string(),
            location: "cell".to_string(),
            scope: "mech_grid".to_string(),
            revision: rev,
            values: FieldSnapshot::flatten_vec6(rec.sigma_tensor.clone()),
        },
        "eden_el" => FieldSnapshot {
            name: "eden_el".to_string(),
            step,
            time,
            solver_dt,
            component_count: 1,
            component_order: "scalar".to_string(),
            location: "cell".to_string(),
            scope: "mech_grid".to_string(),
            revision: rev,
            values: rec.eden_el.clone(),
        },
        "eden_mel" => FieldSnapshot {
            name: "eden_mel".to_string(),
            step,
            time,
            solver_dt,
            component_count: 1,
            component_order: "scalar".to_string(),
            location: "cell".to_string(),
            scope: "mech_grid".to_string(),
            revision: rev,
            values: rec.eden_mel.clone(),
        },
        "eden_kin_el" => FieldSnapshot {
            name: "eden_kin_el".to_string(),
            step,
            time,
            solver_dt,
            component_count: 1,
            component_order: "scalar".to_string(),
            location: "cell".to_string(),
            scope: "mech_grid".to_string(),
            revision: rev,
            values: rec.eden_kin_el.clone(),
        },
        "omega_rot" => FieldSnapshot {
            name: "omega_rot".to_string(),
            step,
            time,
            solver_dt,
            component_count: 3,
            component_order: "yz,xz,xy".to_string(),
            location: "cell".to_string(),
            scope: "mech_grid".to_string(),
            revision: rev,
            values: FieldSnapshot::flatten_vec3(rec.omega_rot.clone()),
        },
        "sigma_rot" => FieldSnapshot {
            name: "sigma_rot".to_string(),
            step,
            time,
            solver_dt,
            component_count: 3,
            component_order: "yz,xz,xy".to_string(),
            location: "cell".to_string(),
            scope: "mech_grid".to_string(),
            revision: rev,
            values: FieldSnapshot::flatten_vec3(rec.sigma_rot.clone()),
        },
        "omega_lat_dot" => FieldSnapshot {
            name: "omega_lat_dot".to_string(),
            step,
            time,
            solver_dt,
            component_count: 3,
            component_order: "xyz".to_string(),
            location: "cell".to_string(),
            scope: "mech_grid".to_string(),
            revision: rev,
            values: FieldSnapshot::flatten_vec3(rec.omega_lat_dot.clone()),
        },
        "sigma_edh" => FieldSnapshot {
            name: "sigma_edh".to_string(),
            step,
            time,
            solver_dt,
            component_count: 3,
            component_order: "yz,xz,xy".to_string(),
            location: "cell".to_string(),
            scope: "mech_grid".to_string(),
            revision: rev,
            values: FieldSnapshot::flatten_vec3(rec.sigma_edh.clone()),
        },
        "pressure" => FieldSnapshot {
            name: "pressure".to_string(),
            step,
            time,
            solver_dt,
            component_count: 1,
            component_order: "scalar".to_string(),
            location: "cell".to_string(),
            scope: "mech_grid".to_string(),
            revision: rev,
            values: rec.pressure.clone(),
        },
        "gl_strain" => {
            let mut values = FieldSnapshot::flatten_vec6(rec.gl_strain_voigt.clone());
            convert_fdm_gl_strain_to_tensor(&mut values)?;
            FieldSnapshot {
                name: "gl_strain".to_string(),
                step,
                time,
                solver_dt,
                component_count: 6,
                component_order: "xx,yy,zz,yz,xz,xy".to_string(),
                location: "cell".to_string(),
                scope: "mech_grid".to_string(),
                revision: rev,
                values,
            }
        }
        "pk2_stress" => FieldSnapshot {
            name: "pk2_stress".to_string(),
            step,
            time,
            solver_dt,
            component_count: 6,
            component_order: "xx,yy,zz,yz,xz,xy".to_string(),
            location: "cell".to_string(),
            scope: "mech_grid".to_string(),
            revision: rev,
            values: FieldSnapshot::flatten_vec6(rec.pk2_stress_voigt.clone()),
        },
        "pk1_stress" => FieldSnapshot {
            name: "pk1_stress".to_string(),
            step,
            time,
            solver_dt,
            component_count: 9,
            component_order: "xx,xy,xz,yx,yy,yz,zx,zy,zz".to_string(),
            location: "cell".to_string(),
            scope: "mech_grid".to_string(),
            revision: rev,
            values: rec.pk1_stress_9.iter().flat_map(|v| v.iter().copied()).collect(),
        },
        "phi_e" => FieldSnapshot {
            name: "phi_e".to_string(),
            step,
            time,
            solver_dt,
            component_count: 1,
            component_order: "scalar".to_string(),
            location: "cell".to_string(),
            scope: "mech_grid".to_string(),
            revision: rev,
            values: rec.phi_e.clone(),
        },
        "e_field" => FieldSnapshot {
            name: "e_field".to_string(),
            step,
            time,
            solver_dt,
            component_count: 3,
            component_order: "xyz".to_string(),
            location: "cell".to_string(),
            scope: "mech_grid".to_string(),
            revision: rev,
            values: FieldSnapshot::flatten_vec3(rec.e_field.clone()),
        },
        "d_field" => FieldSnapshot {
            name: "d_field".to_string(),
            step,
            time,
            solver_dt,
            component_count: 3,
            component_order: "xyz".to_string(),
            location: "cell".to_string(),
            scope: "mech_grid".to_string(),
            revision: rev,
            values: FieldSnapshot::flatten_vec3(rec.d_field.clone()),
        },
        "H_mel" => {
            let values = h_mel_mag.ok_or_else(|| RunError {
                message: "H_mel snapshot requested without magnetic-grid H_mel buffer".to_string(),
            })?;
            FieldSnapshot {
                name: "H_mel".to_string(),
                step,
                time,
                solver_dt,
                component_count: 3,
                component_order: "xyz".to_string(),
                location: "sample".to_string(),
                scope: "full".to_string(),
                revision: rev,
                values: FieldSnapshot::flatten_vec3(values.to_vec()),
            }
        }
        other => {
            return Err(RunError {
                message: format!("unsupported mechanical field snapshot '{other}'"),
            });
        }
    };
    Ok(snap)
}

#[derive(Debug, Clone)]
struct SimpleFieldSchedule {
    name: String,
    every_seconds: f64,
    next_time: f64,
    last_sampled_step: Option<u64>,
}

fn collect_simple_field_schedules(outputs: &[OutputIR], start_time_s: f64) -> Vec<SimpleFieldSchedule> {
    let mut schedules = Vec::new();
    for out in outputs {
        match out {
            OutputIR::Field {
                name,
                every_seconds,
            }
            | OutputIR::FieldResolvedAuto {
                name,
                every_seconds,
                ..
            } => {
                if !schedules.iter().any(|s: &SimpleFieldSchedule| s.name == *name) {
                    schedules.push(SimpleFieldSchedule {
                        name: name.clone(),
                        every_seconds: every_seconds.max(0.0),
                        next_time: start_time_s,
                        last_sampled_step: None,
                    });
                }
            }
            OutputIR::Snapshot {
                field,
                every_seconds,
                ..
            } => {
                if !schedules.iter().any(|s: &SimpleFieldSchedule| s.name == *field) {
                    schedules.push(SimpleFieldSchedule {
                        name: field.clone(),
                        every_seconds: every_seconds.max(0.0),
                        next_time: start_time_s,
                        last_sampled_step: None,
                    });
                }
            }
            _ => {}
        }
    }
    schedules
}

fn periodic_axes_from_plan(plan: &FdmPlanIR) -> [bool; 3] {
    match plan.periodicity.as_ref() {
        Some(pbc) => [
            matches!(pbc.axes[0], AxisBoundary::Periodic),
            matches!(pbc.axes[1], AxisBoundary::Periodic),
            matches!(pbc.axes[2], AxisBoundary::Periodic),
        ],
        None => [false, false, false],
    }
}

fn map_h_mel_mech_to_mag(
    mech_grid: &fullmag_engine::fdm::cpu::elastodynamics::staggered_grid::StaggeredVirieuxGrid,
    mapping: &SingleGridMagneticMapping,
    h_mel_mech: &[[f64; 3]],
) -> Vec<[f64; 3]> {
    let [mnx, mny, mnz] = mapping.mag_cells;
    let [ox, oy, oz] = mapping.mag_subgrid_offset;
    let mut h_mag = vec![[0.0_f64; 3]; mnx * mny * mnz];
    for iz in 0..mnz {
        for iy in 0..mny {
            for ix in 0..mnx {
                let mag_idx = iz * mny * mnx + iy * mnx + ix;
                if mapping
                    .active_mask
                    .as_ref()
                    .is_some_and(|mask| !mask.get(mag_idx).copied().unwrap_or(false))
                {
                    continue;
                }
                let gx = ix + ox;
                let gy = iy + oy;
                let gz = iz + oz;
                if gx < mech_grid.nx && gy < mech_grid.ny && gz < mech_grid.nz {
                    h_mag[mag_idx] = h_mel_mech[mech_grid.cell_idx(gx, gy, gz)];
                }
            }
        }
    }
    h_mag
}

fn eval_coupled_fields_and_energies(
    problem: &ExchangeLlgProblem,
    ws: &mut FftWorkspace,
    mech_engine: &mut FdmCpuElastodynamicsEngine,
    mech_state: &mut StaggeredMechanicalState,
    mapping: &SingleGridMagneticMapping,
    m: &[Vector3],
    field_time: impl Into<fullmag_engine::fdm::FieldTime>,
) -> Result<
    (
        fullmag_engine::EffectiveFieldObservables,
        Vec<Vector3>,
        MechanicalEnergySummary,
    ),
    RunError,
> {
    let field_time = field_time.into();
    let t_s = field_time.seconds;
    let mut obs = problem.observe_vectors_with_workspace(m, ws, field_time);
    let mut m_mech = Vec::new();
    mapping.map_aos_to_mech(&mech_engine.grid, m, &mut m_mech);
    let mut h_mel_mech = Vec::new();
    let mech_summary = mech_engine
        .eval_h_mel_and_energies_on_mech_grid(
            mech_state,
            &m_mech,
            &mapping.ani_mech,
            t_s,
            &mut h_mel_mech,
        )
        .map_err(|e| RunError {
            message: format!("FDM CPU elastodynamics H_mel evaluation failed: {e}"),
        })?;
    let h_mel_mag = map_h_mel_mech_to_mag(&mech_engine.grid, mapping, &h_mel_mech);
    let mut max_h_eff = 0.0_f64;
    let mut max_torque = 0.0_f64;
    for i in 0..obs.effective_field.len() {
        let active = problem
            .active_mask
            .as_ref()
            .is_none_or(|mask| mask.get(i).copied().unwrap_or(false));
        if !active {
            continue;
        }
        obs.effective_field[i][0] += h_mel_mag[i][0];
        obs.effective_field[i][1] += h_mel_mag[i][1];
        obs.effective_field[i][2] += h_mel_mag[i][2];
        let h = obs.effective_field[i];
        let h_mag = (h[0] * h[0] + h[1] * h[1] + h[2] * h[2]).sqrt();
        max_h_eff = max_h_eff.max(h_mag);
        let frozen = problem
            .frozen_spins()
            .is_some_and(|fs| fs.is_frozen(i));
        if !frozen {
            let mi = m[i];
            let cx = mi[1] * h[2] - mi[2] * h[1];
            let cy = mi[2] * h[0] - mi[0] * h[2];
            let cz = mi[0] * h[1] - mi[1] * h[0];
            max_torque = max_torque.max((cx * cx + cy * cy + cz * cz).sqrt());
        }
    }
    obs.max_effective_field_amplitude = max_h_eff;
    obs.max_torque_Apm = max_torque;
    obs.max_torque_all_Apm = max_torque;
    Ok((obs, h_mel_mag, mech_summary))
}

fn compute_llg_rhs_from_heff(
    problem: &ExchangeLlgProblem,
    m: &[Vector3],
    h_eff: &[Vector3],
    pure_damping: bool,
) -> (Vec<Vector3>, f64) {
    let gamma = problem.dynamics.gyromagnetic_ratio;
    let mut rhs = vec![[0.0_f64; 3]; m.len()];
    let mut max_rhs = 0.0_f64;
    for i in 0..m.len() {
        let active = problem
            .active_mask
            .as_ref()
            .is_none_or(|mask| mask.get(i).copied().unwrap_or(false));
        let frozen = problem.frozen_spins().is_some_and(|fs| fs.is_frozen(i));
        if !active || frozen {
            continue;
        }
        let mi = m[i];
        let hi = h_eff[i];
        let alpha = problem.alpha_at(i);
        let pre = -gamma / (1.0 + alpha * alpha);
        let mxh = [
            mi[1] * hi[2] - mi[2] * hi[1],
            mi[2] * hi[0] - mi[0] * hi[2],
            mi[0] * hi[1] - mi[1] * hi[0],
        ];
        let mxmxh = [
            mi[1] * mxh[2] - mi[2] * mxh[1],
            mi[2] * mxh[0] - mi[0] * mxh[2],
            mi[0] * mxh[1] - mi[1] * mxh[0],
        ];
        let dm = if pure_damping {
            [
                pre * alpha * mxmxh[0],
                pre * alpha * mxmxh[1],
                pre * alpha * mxmxh[2],
            ]
        } else {
            [
                pre * (mxh[0] + alpha * mxmxh[0]),
                pre * (mxh[1] + alpha * mxmxh[1]),
                pre * (mxh[2] + alpha * mxmxh[2]),
            ]
        };
        rhs[i] = dm;
        let n = (dm[0] * dm[0] + dm[1] * dm[1] + dm[2] * dm[2]).sqrt();
        max_rhs = max_rhs.max(n);
    }
    (rhs, max_rhs)
}

#[allow(clippy::too_many_arguments)]
fn compute_coupled_llg_rhs(
    problem: &ExchangeLlgProblem,
    mech_engine: &FdmCpuElastodynamicsEngine,
    mech_state: &StaggeredMechanicalState,
    mapping: &SingleGridMagneticMapping,
    is_quasistatic: bool,
    m: &[Vector3],
    h_eff: &[Vector3],
    pure_damping: bool,
    field_time: fullmag_engine::fdm::FieldTime,
) -> Result<(Vec<Vector3>, f64), RunError> {
    let (mut rhs, mut max_rhs) = compute_llg_rhs_from_heff(problem, m, h_eff, pure_damping);
    if !pure_damping {
        if let Some(max) = problem
            .add_coupled_direct_torques(m, field_time, &mut rhs)
            .map_err(|e| RunError { message: e.to_string() })?
        {
            max_rhs = max;
        }
    }
    if !is_quasistatic && !pure_damping && mech_engine.has_any_barnett() {
        mech_engine.add_barnett_direct_torque_mag(
            mech_state,
            mapping,
            m,
            |i| problem.alpha_at(i),
            &mut rhs,
        );
        max_rhs = 0.0;
        for i in 0..m.len() {
            let active = problem
                .active_mask
                .as_ref()
                .is_none_or(|mask| mask.get(i).copied().unwrap_or(false));
            let frozen = problem.frozen_spins().is_some_and(|fs| fs.is_frozen(i));
            if !active || frozen {
                rhs[i] = [0.0; 3];
                continue;
            }
            let dm = rhs[i];
            max_rhs = max_rhs.max((dm[0] * dm[0] + dm[1] * dm[1] + dm[2] * dm[2]).sqrt());
        }
    }
    Ok((rhs, max_rhs))
}

fn normalize_active_spins(problem: &ExchangeLlgProblem, m: &mut [Vector3]) {
    for (i, mi) in m.iter_mut().enumerate() {
        let active = problem
            .active_mask
            .as_ref()
            .is_none_or(|mask| mask.get(i).copied().unwrap_or(false));
        if !active {
            *mi = [0.0, 0.0, 0.0];
            continue;
        }
        if let Some(fs) = problem.frozen_spins() {
            if fs.is_frozen(i) {
                if let Some(ref_m) = fs.reference().get(i).copied() {
                    *mi = ref_m;
                    continue;
                }
            }
        }
        let n = (mi[0] * mi[0] + mi[1] * mi[1] + mi[2] * mi[2]).sqrt();
        if n > 1.0e-30 {
            mi[0] /= n;
            mi[1] /= n;
            mi[2] /= n;
        }
    }
}

fn mean_magnetization(problem: &ExchangeLlgProblem, m: &[Vector3]) -> [f64; 3] {
    let mut sum = [0.0_f64; 3];
    let mut count = 0usize;
    for (i, mi) in m.iter().enumerate() {
        let active = problem
            .active_mask
            .as_ref()
            .is_none_or(|mask| mask.get(i).copied().unwrap_or(false));
        if active {
            sum[0] += mi[0];
            sum[1] += mi[1];
            sum[2] += mi[2];
            count += 1;
        }
    }
    if count == 0 {
        [0.0; 3]
    } else {
        let inv = 1.0 / count as f64;
        [sum[0] * inv, sum[1] * inv, sum[2] * inv]
    }
}

/// The planner excludes mixed rotated and conventional DMI. The native aggregate
/// is the exact rotated component when this legal magnetic problem has only rDMI.
pub(super) fn has_rotated_only_dmi(problem: &ExchangeLlgProblem) -> bool {
    problem.terms.rotated_interfacial_dmi.is_some()
        && problem.terms.interfacial_dmi.is_none()
        && problem.terms.bulk_dmi.is_none()
}

fn build_coupled_step_stats(
    step: u64,
    time: f64,
    dt: f64,
    wall_time_ns: u64,
    problem: &ExchangeLlgProblem,
    m: &[Vector3],
    obs: &fullmag_engine::EffectiveFieldObservables,
    mech: MechanicalEnergySummary,
    has_piezo: bool,
    max_dm_dt: f64,
) -> StepStats {
    let mean_m = mean_magnetization(problem, m);
    let e_mech_pot = if has_piezo { mech.h_piezo } else { mech.e_el };
    let e_total = obs.total_energy_joules + e_mech_pot + mech.e_mel + mech.e_kin_el;
    let (e_dmi, e_rotated_dmi) =
        crate::types::split_rotated_only_dmi_energy(has_rotated_only_dmi(problem), obs.dmi_energy_joules);
    StepStats {
        step,
        time,
        dt,
        mx: mean_m[0],
        my: mean_m[1],
        mz: mean_m[2],
        e_ex: obs.exchange_energy_joules,
        e_demag: obs.demag_energy_joules,
        e_ext: obs.external_energy_joules,
        e_ani: obs.anisotropy_energy_joules,
        e_dmi,
        e_rotated_dmi,
        e_mel: mech.e_mel,
        e_el: mech.e_el,
        e_kin_el: mech.e_kin_el,
        e_elec: mech.e_elec,
        h_piezo: mech.h_piezo,
        e_total,
        elastic_residual_norm: mech.elastic_residual_norm,
        gauss_residual_norm: mech.gauss_residual_norm,
        max_dm_dt,
        max_rhs_norm_per_s: max_dm_dt,
        max_rhs_all_norm_per_s: max_dm_dt,
        max_h_eff: obs.max_effective_field_amplitude,
        max_h_demag: obs.max_demag_field_amplitude,
        max_torque_Apm: obs.max_torque_Apm,
        max_torque_all_Apm: obs.max_torque_all_Apm,
        max_torque_T: obs.max_torque_Apm * MU0,
        wall_time_ns,
        ..StepStats::default()
    }
}

/// Record requested magnetic + mechanical field snapshots WITHOUT mutating `mech_state`.
#[allow(clippy::too_many_arguments)]
fn record_coupled_field_snapshots(
    names: &[String],
    problem: &ExchangeLlgProblem,
    ws: &mut FftWorkspace,
    mech_engine: &mut FdmCpuElastodynamicsEngine,
    mech_state: &StaggeredMechanicalState,
    mapping: &SingleGridMagneticMapping,
    m: &[Vector3],
    step: u64,
    time: f64,
    solver_dt: f64,
    artifacts: &mut ArtifactRecorder,
) -> Result<(), RunError> {
    if names.is_empty() {
        return Ok(());
    }
    let need_mech = names
        .iter()
        .any(|n| is_mechanical_field_name(n) || n == "eden_total");
    let mut state_clone = mech_state.clone();
    let (obs, h_mel_mag, _) = eval_coupled_fields_and_energies(
        problem,
        ws,
        mech_engine,
        &mut state_clone,
        mapping,
        m,
        time,
    )?;
    let rec_opt = if need_mech {
        let mut m_mech = Vec::new();
        mapping.map_aos_to_mech(&mech_engine.grid, m, &mut m_mech);
        Some(
            mech_engine
                .reconstruct_cell_observables(
                    &mut state_clone,
                    Some(&m_mech),
                    Some(&mapping.ani_mech),
                    time,
                )
                .map_err(|e| RunError {
                    message: format!("reconstructing mechanical observables failed: {e}"),
                })?,
        )
    } else {
        None
    };

    // Map coupled magnetoelastic energy density from mech_grid -> mag_grid for eden_total.
    let mut eden_mel_mag = vec![0.0_f64; m.len()];
    if let Some(rec) = rec_opt.as_ref() {
        let [mnx, mny, mnz] = mapping.mag_cells;
        let [ox, oy, oz] = mapping.mag_subgrid_offset;
        for iz in 0..mnz {
            for iy in 0..mny {
                for ix in 0..mnx {
                    let mag_idx = iz * mny * mnx + iy * mnx + ix;
                    if mapping
                        .active_mask
                        .as_ref()
                        .is_some_and(|mask| !mask.get(mag_idx).copied().unwrap_or(false))
                    {
                        continue;
                    }
                    let gx = ix + ox;
                    let gy = iy + oy;
                    let gz = iz + oz;
                    if gx < mech_engine.grid.nx
                        && gy < mech_engine.grid.ny
                        && gz < mech_engine.grid.nz
                    {
                        let c = mech_engine.grid.cell_idx(gx, gy, gz);
                        eden_mel_mag[mag_idx] = rec.eden_mel[c];
                    }
                }
            }
        }
    }

    let mut tmp_state = problem
        .new_state(m.to_vec())
        .map_err(|e| RunError {
            message: format!("building snapshot magnetic state failed: {e}"),
        })?;
    tmp_state.time_seconds = time;

    for name in names {
        if is_mechanical_field_name(name) {
            let rec = rec_opt.as_ref().expect("reconstructed above");
            let snap = build_mechanical_field_snapshot(
                name,
                rec,
                Some(&h_mel_mag),
                step,
                time,
                solver_dt,
            )?;
            artifacts.record_field_snapshot(snap)?;
        } else {
            let snap = super::reference::materialize_coupled_magnetic_field_snapshot(
                problem,
                &tmp_state,
                Some(&obs),
                &h_mel_mag,
                &eden_mel_mag,
                name,
                step,
                time,
                solver_dt,
                step.saturating_add(1),
            )?;
            artifacts.record_field_snapshot(snap)?;
        }
    }
    Ok(())
}

/// Publish an equilibrated initial or accepted state. Physical time is fixed
/// here. Only the step schedules can request samples between the endpoints.
pub(crate) fn record_relaxation_state<'a>(
    control: &fullmag_ir::RelaxationControlIR,
    window: &mut RelaxationEnergyPlateauWindow,
    artifacts: &mut ArtifactRecorder,
    steps: &mut Vec<StepStats>,
    stats: StepStats,
    objective_j: f64,
    regular_fields: impl Iterator<Item = &'a str>,
) -> Result<(Vec<String>, Option<StageCompletionIR>), RunError> {
    let step = stats.step;
    let torque = stats.max_torque_Apm;
    if !objective_j.is_finite() || !torque.is_finite() {
        return Err(RunError {
            message: "nonfinite FDM relaxation potential or torque".into(),
        });
    }
    let plateau = if step == 0 {
        None
    } else {
        window.record(objective_j)
    };
    let converged = crate::relaxation::relaxation_stop_criteria_satisfied(control, plateau, torque);
    let terminal = converged || step >= control.max_steps().unwrap_or(5_000);
    let completion = terminal.then(|| {
        resolve_stage_completion(
            RunStatus::Completed,
            Some(control),
            RelaxationCompletionMetrics {
                max_torque_apm: Some(torque),
                torque_confirmed: converged,
                accepted_energy_plateau_range_j: plateau,
                steps: step,
                relaxation_time_s: None,
                numerical_stagnation: false,
            },
        )
    });
    let mut names = artifacts.due_accepted_step_fields(step, terminal);
    if step == 0 || terminal {
        for name in regular_fields {
            if !names.iter().any(|entry| entry == name) {
                names.push(name.to_owned());
            }
        }
    }
    artifacts.record_scalar(&stats)?;
    steps.push(stats);
    Ok((names, completion))
}

/// Execute a single-grid FDM CPU run with active bidirectional `FdmElastodynamicsPlanIR`
/// (`Quasistatic`, `VerletSubcycled`, `ImexZHevi`, or `ImplicitHht`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn execute_coupled_single_grid_fdm_cpu(
    plan: &FdmPlanIR,
    elasto_plan: &FdmElastodynamicsPlanIR,
    drive_events: &crate::time_events::TimeEventSchedule,
    problem: ExchangeLlgProblem,
    mut state: ExchangeLlgState,
    until_seconds: f64,
    outputs: &[OutputIR],
    mut artifacts: ArtifactRecorder,
    mut provenance: ExecutionProvenance,
) -> Result<ExecutedRun, RunError> {
    if plan.precision != ExecutionPrecision::Double {
        return Err(RunError {
            message: "FDM CPU elastodynamics requires double precision".to_string(),
        });
    }
    let periodic = periodic_axes_from_plan(plan);
    let mut mech_engine = FdmCpuElastodynamicsEngine::new(elasto_plan, periodic).map_err(|e| {
        RunError {
            message: format!("initializing FDM CPU elastodynamics engine: {e}"),
        }
    })?;
    mech_engine.set_barnett_magnetic_params(plan.gyromagnetic_ratio, plan.material.damping);
    let mut mech_state = mech_engine.initial_state();
    let mapping = SingleGridMagneticMapping::from_fdm_plan(
        plan,
        &mech_engine.grid,
        elasto_plan.mag_subgrid_offset,
    );
    let mut ws = problem.try_create_workspace().map_err(|error| RunError {
        message: error.to_string(),
    })?;
    let initial_magnetization = state.magnetization().to_vec();
    let mut m = initial_magnetization.clone();
    let start_time = state.time_seconds;

    let is_direct_minimization = plan.relaxation.as_ref().is_some_and(|control| {
        matches!(
            control.algorithm,
            RelaxationAlgorithmIR::ProjectedGradientBb | RelaxationAlgorithmIR::NonlinearCg
        )
    });
    let pure_damping_relax = llg_overdamped_uses_pure_damping(plan.relaxation.as_ref());

    let mut field_schedules = collect_simple_field_schedules(outputs, start_time);
    artifacts.start_field_schedule(start_time, FieldScheduleClock::Mechanics(start_time))?;
    let mut steps: Vec<StepStats> = Vec::new();
    let mut step_count = 0u64;
    let mut mechanical_grid = crate::schedules::MechanicalGrid::default();
    let mut last_dt = 0.0_f64;
    let mut last_piezo_scalars: (f64, f64, f64, f64) = (0.0, 0.0, 0.0, 0.0);

    // Direct minimization solves the initial equilibrium in its first evaluation.
    if !is_direct_minimization && elasto_plan.mode == FdmMechanicalModeIR::Quasistatic {
        let mut m_mech = Vec::new();
        mapping.map_aos_to_mech(&mech_engine.grid, &m, &mut m_mech);
        mech_engine
            .solve_quasistatic(&mut mech_state, Some(&m_mech), Some(&mapping.ani_mech), start_time)
            .map_err(|e| RunError {
                message: format!("initial quasistatic elasticity solve failed: {e}"),
            })?;
    }

    let completion: StageCompletionIR;

    if is_direct_minimization {
        // Minimize the equilibrated potential (internal energy minus external
        // work). The conjugate magnetic gradient uses the equilibrated strain.
        let control = plan.relaxation.as_ref().expect("checked direct minimization");
        let wall_start = Instant::now();

        let eval_red = |m_eval: &[Vector3],
                        ws_in: &mut FftWorkspace,
                        eng: &mut FdmCpuElastodynamicsEngine,
                        mst: &mut StaggeredMechanicalState|
         -> Result<(f64, Vec<Vector3>, fullmag_engine::EffectiveFieldObservables, MechanicalEnergySummary), RunError> {
            let mut m_mech = Vec::new();
            mapping.map_aos_to_mech(&eng.grid, m_eval, &mut m_mech);
            eng.solve_quasistatic(mst, Some(&m_mech), Some(&mapping.ani_mech), start_time)
                .map_err(|e| RunError {
                    message: format!("quasistatic solve during relaxation failed: {e}"),
                })?;
            let (obs, _, mech_e) =
                eval_coupled_fields_and_energies(&problem, ws_in, eng, mst, &mapping, m_eval, start_time)?;
            let e_red = super::quasistatic_objective::reduced_quasistatic_energy(
                obs.total_energy_joules,
                mech_e,
                elasto_plan.has_piezoelectricity,
                eng.scratch.static_load_potential_j,
            );
                        let h_eff = obs.effective_field.clone();
            Ok((e_red, h_eff, obs, mech_e))
        };

        let tangent_grad = |m_cur: &[Vector3], h_eff: &[Vector3]| -> Vec<Vector3> {
            let mut g = vec![[0.0; 3]; m_cur.len()];
            for i in 0..m_cur.len() {
                let active = problem
                    .active_mask
                    .as_ref()
                    .is_none_or(|mask| mask.get(i).copied().unwrap_or(false));
                let frozen = problem.frozen_spins().is_some_and(|fs| fs.is_frozen(i));
                if !active || frozen {
                    continue;
                }
                let mi = m_cur[i];
                let hi = h_eff[i];
                let mh = dot(mi, hi);
                // Gradient of E_red on S^2 is proportional to -H_eff_perp = -(H - (m.H)m).
                g[i] = sub(scale(mi, mh), hi);
            }
            g
        };

        let use_nonlinear_cg = control.algorithm == RelaxationAlgorithmIR::NonlinearCg;
        let (mut e_cur, h_init, mut obs_cur, mut mech_cur) =
            eval_red(&m, &mut ws, &mut mech_engine, &mut mech_state)?;
        let mut g_cur = tangent_grad(&m, &h_init);
        // Initial descent direction d_0 = -g_0 (for both PG-BB and Riemannian Polak-Ribiere+ NCG).
        let mut d_cur: Vec<Vector3> = g_cur.iter().map(|g| [-g[0], -g[1], -g[2]]).collect();
        let mut step_size = 1.0 / (obs_cur.max_effective_field_amplitude.max(1.0));
        let mut energy_window = RelaxationEnergyPlateauWindow::default();
        loop {
            let stats = build_coupled_step_stats(
                step_count,
                state.time_seconds,
                0.0,
                wall_start.elapsed().as_nanos() as u64,
                &problem,
                &m,
                &obs_cur,
                mech_cur,
                elasto_plan.has_piezoelectricity,
                0.0,
            );
            let (due, end) = record_relaxation_state(
                control,
                &mut energy_window,
                &mut artifacts,
                &mut steps,
                stats,
                e_cur,
                field_schedules.iter().map(|s| s.name.as_str()),
            )?;
            record_coupled_field_snapshots(
                &due,
                &problem,
                &mut ws,
                &mut mech_engine,
                &mech_state,
                &mapping,
                &m,
                step_count,
                state.time_seconds,
                0.0,
                &mut artifacts,
            )?;
            if let Some(done) = end {
                completion = done;
                break;
            }

            let mut accepted = false;
            let mut alpha = step_size;
            let mut m_trial = vec![[0.0; 3]; m.len()];
            // Directional derivative dE/dalpha = sum_i mu0 * Ms_i * V_c * <g_i, d_i> (must be < 0!)
            let mut dir_deriv: f64 = g_cur
                .iter()
                .zip(&d_cur)
                .enumerate()
                .map(|(i, (gi, di))| {
                    MU0 * problem.ms_at(i) * problem.cell_size.volume() * dot(*gi, *di)
                })
                .sum();
            if use_nonlinear_cg && dir_deriv >= 0.0 {
                // Non-descent conjugate direction -> restart steepest descent d = -g!
                for i in 0..d_cur.len() {
                    d_cur[i] = [-g_cur[i][0], -g_cur[i][1], -g_cur[i][2]];
                }
                dir_deriv = g_cur
                    .iter()
                    .enumerate()
                    .map(|(i, gi)| {
                        -MU0 * problem.ms_at(i) * problem.cell_size.volume() * dot(*gi, *gi)
                    })
                    .sum();
            }
            if !dir_deriv.is_finite() || dir_deriv >= -1.0e-300 {
                return Err(RunError {
                    message: format!(
                        "coupled FDM relaxation has no descent direction at step {step_count} before meeting its stop criteria"
                    ),
                });
            }
            for _bt in 0..25 {
                for i in 0..m.len() {
                    let active = problem
                        .active_mask
                        .as_ref()
                        .is_none_or(|mask| mask.get(i).copied().unwrap_or(false));
                    if !active {
                        m_trial[i] = [0.0; 3];
                        continue;
                    }
                    let trial = [
                        m[i][0] + alpha * d_cur[i][0],
                        m[i][1] + alpha * d_cur[i][1],
                        m[i][2] + alpha * d_cur[i][2],
                    ];
                    m_trial[i] = normalized(trial).unwrap_or(m[i]);
                }
                normalize_active_spins(&problem, &mut m_trial);
                let mut trial_mech = mech_state.clone();
                let (e_trial, h_trial, obs_trial, mech_trial) =
                    eval_red(&m_trial, &mut ws, &mut mech_engine, &mut trial_mech)?;
                if super::quasistatic_objective::armijo_accepts(e_cur, e_trial, alpha, dir_deriv) {
                    let g_trial = tangent_grad(&m_trial, &h_trial);
                    // Update step size & next search direction according to algorithm:
                    if use_nonlinear_cg {
                        // Riemannian Polak-Ribiere+ (PR+) conjugate gradient with tangent-space transport:
                        let mut g_old_sq = 0.0;
                        let mut pr_num = 0.0;
                        let mut ss = 0.0;
                        let mut sy = 0.0;
                        for i in 0..m.len() {
                            let s_i = sub(m_trial[i], m[i]);
                            let y_i = sub(g_trial[i], g_cur[i]);
                            ss += dot(s_i, s_i);
                            sy += dot(s_i, y_i);
                            g_old_sq += dot(g_cur[i], g_cur[i]);
                            // Transport g_cur[i] to T_{m_trial[i]} S^2
                            let proj_g = dot(g_cur[i], m_trial[i]);
                            let g_prev_t = sub(g_cur[i], scale(m_trial[i], proj_g));
                            let dg = sub(g_trial[i], g_prev_t);
                            pr_num += dot(g_trial[i], dg);
                        }
                        let beta_pr = if g_old_sq > 1.0e-30 && (step_count + 1) % 50 != 0 {
                            (pr_num / g_old_sq).max(0.0).min(10.0)
                        } else {
                            0.0
                        };
                        let mut d_next = vec![[0.0; 3]; m.len()];
                        for i in 0..m.len() {
                            let proj_d = dot(d_cur[i], m_trial[i]);
                            let d_t = sub(d_cur[i], scale(m_trial[i], proj_d));
                            d_next[i] = [
                                -g_trial[i][0] + beta_pr * d_t[0],
                                -g_trial[i][1] + beta_pr * d_t[1],
                                -g_trial[i][2] + beta_pr * d_t[2],
                            ];
                        }
                        d_cur = d_next;
                        step_size = if sy > 1.0e-30 && ss > 0.0 {
                            (ss / sy).clamp(1.0e-15, 1.0e3)
                        } else {
                            (alpha * 1.5).clamp(1.0e-15, 1.0e3)
                        };
                    } else {
                        // Projected Gradient Barzilai-Borwein (PG-BB)
                        let mut ss = 0.0;
                        let mut sy = 0.0;
                        for i in 0..m.len() {
                            let s_i = sub(m_trial[i], m[i]);
                            let y_i = sub(g_trial[i], g_cur[i]);
                            ss += dot(s_i, s_i);
                            sy += dot(s_i, y_i);
                        }
                        step_size = if sy > 1.0e-30 && ss > 0.0 {
                            (ss / sy).clamp(1.0e-15, 1.0e3)
                        } else {
                            alpha
                        };
                        d_cur = g_trial.iter().map(|g| [-g[0], -g[1], -g[2]]).collect();
                    }
                    m = m_trial;
                    mech_state = trial_mech;
                    e_cur = e_trial;
                    obs_cur = obs_trial;
                    mech_cur = mech_trial;
                    g_cur = g_trial;
                    step_count += 1;
                    accepted = true;
                    break;
                }
                alpha *= 0.5;
            }
            if !accepted {
                return Err(RunError {
                    message: format!(
                        "coupled FDM {:?} failed Armijo line search after 25 trials at step {step_count}, potential {e_cur:e} J",
                        control.algorithm
                    ),
                });
            }
        }

        state.set_magnetization(m.clone()).map_err(|e| RunError {
            message: format!("updating relaxed magnetization: {e}"),
        })?;
        last_piezo_scalars = (
            mech_cur.e_elec,
            mech_cur.h_piezo,
            mech_cur.gauss_residual_norm,
            mech_cur.max_abs_phi_e_v,
        );
    } else {
        // Time-domain coupled execution (Heun, RK4, RK23, RK45/DP45+Hermite, ABM3)
        let timestep_policy = crate::resolve_timestep_policy(
            plan.integrator,
            plan.fixed_timestep,
            plan.adaptive_timestep.as_ref(),
            crate::types::TimestepExecutionLane::fdm_cpu(),
        )?;
        let integrator = plan.integrator.unwrap_or(IntegratorChoice::Heun);
        if integrator == IntegratorChoice::Abm3 {
            return Err(RunError {
                message: "IntegratorChoice::Abm3 is not supported for bidirectional FDM CPU elastodynamics; select Rk45, Rk23, Rk4, or Heun".to_string(),
            });
        }
        let mut dt = timestep_policy.initial_dt();
        let target_end_time = mechanical_stage_end(start_time, until_seconds, plan.relaxation.is_some())?;

        let is_quasistatic = elasto_plan.mode == FdmMechanicalModeIR::Quasistatic;
        // Initial observation at step 0
        let (init_obs, _, init_mech) = eval_coupled_fields_and_energies(
            &problem,
            &mut ws,
            &mut mech_engine,
            &mut mech_state,
            &mapping,
            &m,
            state.time_seconds,
        )?;
        let (_, init_dm_dt) = compute_coupled_llg_rhs(
            &problem,
            &mech_engine,
            &mech_state,
            &mapping,
            is_quasistatic,
            &m,
            &init_obs.effective_field,
            pure_damping_relax,
            state.time_seconds.into(),
        )?;
        last_piezo_scalars = (
            init_mech.e_elec,
            init_mech.h_piezo,
            init_mech.gauss_residual_norm,
            init_mech.max_abs_phi_e_v,
        );
        let init_stats = build_coupled_step_stats(
            0,
            state.time_seconds,
            0.0,
            0,
            &problem,
            &m,
            &init_obs,
            init_mech,
            elasto_plan.has_piezoelectricity,
            init_dm_dt,
        );
        artifacts.record_scalar(&init_stats)?;
        steps.push(init_stats);

        let mut init_due = Vec::new();
        for sched in &mut field_schedules {
            if FieldScheduleClock::Mechanics(start_time).advance_autosave_if_due(
                &mut sched.next_time, sched.every_seconds, state.time_seconds,
            ) {
                init_due.push(sched.name.clone());
                sched.last_sampled_step = Some(0);
            }
        }
        record_coupled_field_snapshots(
            &init_due,
            &problem,
            &mut ws,
            &mut mech_engine,
            &mech_state,
            &mapping,
            &m,
            0,
            state.time_seconds,
            0.0,
            &mut artifacts,
        )?;

        let mut energy_plateau = RelaxationEnergyPlateauWindow::default();
        let mut torque_confirmation = RelaxationTorqueConfirmation::default();
        let mut completion_metrics = RelaxationCompletionMetrics::default();
        let mut m_mech_0 = Vec::new();
        let mut m_mech_1 = Vec::new();
        let mut dm_dt_mech = Vec::new();
        let mut fsal_k1: Option<Vec<Vector3>> = None;

        while let Some((mut dt_step, mut next_time, boundary)) =
            drive_events.next_coupled_interval(plan, state.time_seconds, target_end_time, dt)?
        {
            let wall_start = Instant::now();
            let t0 = state.time_seconds;
            let mut step_rejected_attempts = 0u32;
            let mut step_rhs_evals = 0u32;
            let mut step_fsal_reused = false;
            let mut step_error_estimate: Option<f64> = None;
            let mut step_dt_suggested: Option<f64> = None;

            match integrator {
                IntegratorChoice::Abm3 => {
                    return Err(RunError {
                        message: "IntegratorChoice::Abm3 is not supported for bidirectional FDM CPU elastodynamics".to_string(),
                    });
                }
                IntegratorChoice::Heun => {
                    // Coupled Heun predictor-corrector with stage-synchronized mechanics
                    let (obs0, _, _) = eval_coupled_fields_and_energies(
                        &problem, &mut ws, &mut mech_engine, &mut mech_state, &mapping, &m, t0,
                    )?;
                    let (k1, _) = compute_coupled_llg_rhs(
                        &problem,
                        &mech_engine,
                        &mech_state,
                        &mapping,
                        is_quasistatic,
                        &m,
                        &obs0.effective_field,
                        pure_damping_relax,
                        fullmag_engine::fdm::FieldTime::outgoing(t0),
                    )?;
                    let mut m_pred = m.clone();
                    for i in 0..m.len() {
                        m_pred[i][0] += dt_step * k1[i][0];
                        m_pred[i][1] += dt_step * k1[i][1];
                        m_pred[i][2] += dt_step * k1[i][2];
                    }
                    normalize_active_spins(&problem, &mut m_pred);

                    mapping.map_aos_to_mech(&mech_engine.grid, &m, &mut m_mech_0);
                    mapping.map_aos_to_mech(&mech_engine.grid, &m_pred, &mut m_mech_1);
                    let mech_pre = mech_state.clone();
                    if !is_quasistatic && mech_engine.has_any_barnett() {
                        mapping.map_aos_to_mech(&mech_engine.grid, &k1, &mut dm_dt_mech);
                        FdmCpuElastodynamicsEngine::set_dm_dt_mech(
                            &mut mech_state,
                            Some(&dm_dt_mech),
                        );
                    }
                    mech_engine
                        .advance_stage_subcycled(
                            &mut mech_state,
                            t0,
                            dt_step,
                            Some(&m_mech_0),
                            Some(&m_mech_1),
                            Some(&mapping.ani_mech),
                        )
                        .map_err(|e| RunError {
                            message: format!("mechanical step failed at step {step_count}: {e}"),
                        })?;
                    if !is_quasistatic && mech_engine.has_any_barnett() {
                        FdmCpuElastodynamicsEngine::set_dm_dt_mech(&mut mech_state, None);
                    }

                    let (obs1, _, _) = eval_coupled_fields_and_energies(
                        &problem,
                        &mut ws,
                        &mut mech_engine,
                        &mut mech_state,
                        &mapping,
                        &m_pred,
                        fullmag_engine::fdm::FieldTime::incoming(next_time),
                    )?;
                    let (k2, _) = compute_coupled_llg_rhs(
                        &problem,
                        &mech_engine,
                        &mech_state,
                        &mapping,
                        is_quasistatic,
                        &m_pred,
                        &obs1.effective_field,
                        pure_damping_relax,
                        fullmag_engine::fdm::FieldTime::incoming(next_time),
                    )?;
                    let mut m_next = m.clone();
                    for i in 0..m.len() {
                        m_next[i][0] += 0.5 * dt_step * (k1[i][0] + k2[i][0]);
                        m_next[i][1] += 0.5 * dt_step * (k1[i][1] + k2[i][1]);
                        m_next[i][2] += 0.5 * dt_step * (k1[i][2] + k2[i][2]);
                    }
                    normalize_active_spins(&problem, &mut m_next);

                    // Re-evaluate mechanics with final corrected m_next if quasistatic (or Hermite replay if m changed noticeably)
                    if elasto_plan.mode == FdmMechanicalModeIR::Quasistatic {
                        mapping.map_aos_to_mech(&mech_engine.grid, &m_next, &mut m_mech_1);
                        mech_engine
                            .solve_quasistatic(
                                &mut mech_state,
                                Some(&m_mech_1),
                                Some(&mapping.ani_mech),
                                t0 + dt_step,
                            )
                            .map_err(|e| RunError {
                                message: format!("quasistatic corrector failed: {e}"),
                            })?;
                    } else {
                        let m_diff: f64 = m_next
                            .iter()
                            .zip(&m_pred)
                            .map(|(a, b)| (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2))
                            .sum::<f64>()
                            .sqrt();
                        if m_diff > 1.0e-12 {
                            let mut h_dm0 = Vec::new();
                            let mut h_dm1 = Vec::new();
                            let scaled_k1: Vec<[f64; 3]> =
                                k1.iter().map(|v| [dt_step * v[0], dt_step * v[1], dt_step * v[2]]).collect();
                            let scaled_k2: Vec<[f64; 3]> =
                                k2.iter().map(|v| [dt_step * v[0], dt_step * v[1], dt_step * v[2]]).collect();
                            mapping.map_aos_to_mech(&mech_engine.grid, &scaled_k1, &mut h_dm0);
                            mapping.map_aos_to_mech(&mech_engine.grid, &scaled_k2, &mut h_dm1);
                            mapping.map_aos_to_mech(&mech_engine.grid, &m_next, &mut m_mech_1);
                            let mech_pred = mech_state.clone();
                            let _eta_u = mech_engine
                                .advance_hermite_corrector(
                                    &mech_pre,
                                    &mech_pred,
                                    &mut mech_state,
                                    t0,
                                    dt_step,
                                    &m_mech_0,
                                    &h_dm0,
                                    &m_mech_1,
                                    &h_dm1,
                                    Some(&mapping.ani_mech),
                                    1.0e-18,
                                    1.0e-6,
                                )
                                .map_err(|e| RunError {
                                    message: format!("Hermite corrector failed: {e}"),
                                })?;
                            if mech_engine.has_any_barnett() {
                                mapping.map_aos_to_mech(&mech_engine.grid, &k2, &mut dm_dt_mech);
                                FdmCpuElastodynamicsEngine::set_dm_dt_mech(
                                    &mut mech_state,
                                    Some(&dm_dt_mech),
                                );
                            }
                        }
                    }
                    m = m_next;
                    step_rhs_evals = 2;
                }
                IntegratorChoice::Rk4 => {
                    // Coupled fixed-step RK4 + Hermite multirate step
                    let mut mech_work = mech_state.clone();
                    let (obs1, _, _) = eval_coupled_fields_and_energies(
                        &problem, &mut ws, &mut mech_engine, &mut mech_work, &mapping, &m, t0,
                    )?;
                    let (k1, _) = compute_coupled_llg_rhs(
                        &problem,
                        &mech_engine,
                        &mech_work,
                        &mapping,
                        is_quasistatic,
                        &m,
                        &obs1.effective_field,
                        pure_damping_relax,
                        fullmag_engine::fdm::FieldTime::outgoing(t0),
                    )?;
                    let mut m2 = m.clone();
                    for i in 0..m.len() {
                        for a in 0..3 {
                            m2[i][a] += 0.5 * dt_step * k1[i][a];
                        }
                    }
                    normalize_active_spins(&problem, &mut m2);
                    mapping.map_aos_to_mech(&mech_engine.grid, &m, &mut m_mech_0);
                    mapping.map_aos_to_mech(&mech_engine.grid, &m2, &mut m_mech_1);
                    if !is_quasistatic && mech_engine.has_any_barnett() {
                        mapping.map_aos_to_mech(&mech_engine.grid, &k1, &mut dm_dt_mech);
                        FdmCpuElastodynamicsEngine::set_dm_dt_mech(
                            &mut mech_work,
                            Some(&dm_dt_mech),
                        );
                    }
                    mech_engine
                        .advance_stage_subcycled(
                            &mut mech_work,
                            t0,
                            0.5 * dt_step,
                            Some(&m_mech_0),
                            Some(&m_mech_1),
                            Some(&mapping.ani_mech),
                        )
                        .map_err(|e| RunError {
                            message: format!("mechanical stage 2 failed: {e}"),
                        })?;
                    if !is_quasistatic && mech_engine.has_any_barnett() {
                        FdmCpuElastodynamicsEngine::set_dm_dt_mech(&mut mech_work, None);
                    }
                    let (obs2, _, _) = eval_coupled_fields_and_energies(
                        &problem,
                        &mut ws,
                        &mut mech_engine,
                        &mut mech_work,
                        &mapping,
                        &m2,
                        t0 + 0.5 * dt_step,
                    )?;
                    let (k2, _) = compute_coupled_llg_rhs(
                        &problem,
                        &mech_engine,
                        &mech_work,
                        &mapping,
                        is_quasistatic,
                        &m2,
                        &obs2.effective_field,
                        pure_damping_relax,
                        (t0 + 0.5 * dt_step).into(),
                    )?;
                    let mut m3 = m.clone();
                    for i in 0..m.len() {
                        for a in 0..3 {
                            m3[i][a] += 0.5 * dt_step * k2[i][a];
                        }
                    }
                    normalize_active_spins(&problem, &mut m3);
                    let (obs3, _, _) = eval_coupled_fields_and_energies(
                        &problem,
                        &mut ws,
                        &mut mech_engine,
                        &mut mech_work,
                        &mapping,
                        &m3,
                        t0 + 0.5 * dt_step,
                    )?;
                    let (k3, _) = compute_coupled_llg_rhs(
                        &problem,
                        &mech_engine,
                        &mech_work,
                        &mapping,
                        is_quasistatic,
                        &m3,
                        &obs3.effective_field,
                        pure_damping_relax,
                        (t0 + 0.5 * dt_step).into(),
                    )?;
                    let mut m4 = m.clone();
                    for i in 0..m.len() {
                        for a in 0..3 {
                            m4[i][a] += dt_step * k3[i][a];
                        }
                    }
                    normalize_active_spins(&problem, &mut m4);
                    mapping.map_aos_to_mech(&mech_engine.grid, &m3, &mut m_mech_0);
                    mapping.map_aos_to_mech(&mech_engine.grid, &m4, &mut m_mech_1);
                    if !is_quasistatic && mech_engine.has_any_barnett() {
                        mapping.map_aos_to_mech(&mech_engine.grid, &k3, &mut dm_dt_mech);
                        FdmCpuElastodynamicsEngine::set_dm_dt_mech(
                            &mut mech_work,
                            Some(&dm_dt_mech),
                        );
                    }
                    mech_engine
                        .advance_stage_subcycled(
                            &mut mech_work,
                            t0 + 0.5 * dt_step,
                            0.5 * dt_step,
                            Some(&m_mech_0),
                            Some(&m_mech_1),
                            Some(&mapping.ani_mech),
                        )
                        .map_err(|e| RunError {
                            message: format!("mechanical stage 4 failed: {e}"),
                        })?;
                    if !is_quasistatic && mech_engine.has_any_barnett() {
                        FdmCpuElastodynamicsEngine::set_dm_dt_mech(&mut mech_work, None);
                    }
                    let (obs4, _, _) = eval_coupled_fields_and_energies(
                        &problem,
                        &mut ws,
                        &mut mech_engine,
                        &mut mech_work,
                        &mapping,
                        &m4,
                        fullmag_engine::fdm::FieldTime::incoming(next_time),
                    )?;
                    let (k4, _) = compute_coupled_llg_rhs(
                        &problem,
                        &mech_engine,
                        &mech_work,
                        &mapping,
                        is_quasistatic,
                        &m4,
                        &obs4.effective_field,
                        pure_damping_relax,
                        fullmag_engine::fdm::FieldTime::incoming(next_time),
                    )?;
                    let mut m_next = m.clone();
                    for i in 0..m.len() {
                        for a in 0..3 {
                            m_next[i][a] +=
                                (dt_step / 6.0) * (k1[i][a] + 2.0 * k2[i][a] + 2.0 * k3[i][a] + k4[i][a]);
                        }
                    }
                    normalize_active_spins(&problem, &mut m_next);

                    // Mandatory Hermite corrector replay across [t0, t0 + dt_step]
                    let mut h_dm0 = Vec::new();
                    let mut h_dm1 = Vec::new();
                    let sk1: Vec<[f64; 3]> = k1.iter().map(|v| [dt_step * v[0], dt_step * v[1], dt_step * v[2]]).collect();
                    let sk4: Vec<[f64; 3]> = k4.iter().map(|v| [dt_step * v[0], dt_step * v[1], dt_step * v[2]]).collect();
                    mapping.map_aos_to_mech(&mech_engine.grid, &m, &mut m_mech_0);
                    mapping.map_aos_to_mech(&mech_engine.grid, &m_next, &mut m_mech_1);
                    mapping.map_aos_to_mech(&mech_engine.grid, &sk1, &mut h_dm0);
                    mapping.map_aos_to_mech(&mech_engine.grid, &sk4, &mut h_dm1);
                    let mech_pre = mech_state.clone();
                    let _eta_u = mech_engine
                        .advance_hermite_corrector(
                            &mech_pre,
                            &mech_work,
                            &mut mech_state,
                            t0,
                            dt_step,
                            &m_mech_0,
                            &h_dm0,
                            &m_mech_1,
                            &h_dm1,
                            Some(&mapping.ani_mech),
                            1.0e-18,
                            1.0e-6,
                        )
                        .map_err(|e| RunError {
                            message: format!("Hermite corrector failed: {e}"),
                        })?;
                    if !is_quasistatic && mech_engine.has_any_barnett() {
                        mapping.map_aos_to_mech(&mech_engine.grid, &k4, &mut dm_dt_mech);
                        FdmCpuElastodynamicsEngine::set_dm_dt_mech(
                            &mut mech_state,
                            Some(&dm_dt_mech),
                        );
                    }
                    m = m_next;
                    step_rhs_evals = 4;
                }
                IntegratorChoice::Rk45 | IntegratorChoice::Rk23 => {
                    // REAL production stage-synchronized DP45 (RK45) / Bogacki-Shampine 3(2) (RK23)
                    // + Cubic Hermite multirate with adaptive eta = max(eta_m, eta_u), transactional
                    // rollback, and exact FSAL reuse!
                    let is_rk45 = integrator == IntegratorChoice::Rk45;
                    let order_exp = if is_rk45 { 1.0 / 5.0 } else { 1.0 / 3.0 };
                    let adaptive_opt = plan.adaptive_timestep.as_ref();
                    let target = CoupledMechanicsTarget::SingleGrid {
                        ani_mech: &mapping.ani_mech,
                        mapping: Some(&mapping),
                    };
                    let active_mask_ref = problem.active_mask.as_deref();
                    let max_retries = if adaptive_opt.is_some() { 64usize } else { 1usize };

                    let mut dt_try = dt_step;
                    let mut accepted_step = false;
                    for _ in 0..max_retries {
                        let cfg = match adaptive_opt {
                            Some(ad) => CoupledMultirateStepConfig {
                                atol_m: ad.atol.max(1.0e-15),
                                rtol_m: ad.rtol.max(0.0),
                                atol_u: 1.0e-18,
                                rtol_u: ad.rtol.max(ad.atol).max(1.0e-12),
                                renormalize_final_m: true,
                                freeze_mechanics: false,
                                force_accept: false,
                            },
                            None => CoupledMultirateStepConfig {
                                force_accept: true,
                                ..CoupledMultirateStepConfig::default()
                            },
                        };
                        let m_snapshot_for_rot = m.clone();
                        let mech_snapshot_for_rot = mech_state.clone();
                        let fsal_snapshot_for_rot = fsal_k1.clone();

                        let rhs_fn = |eng: &mut FdmCpuElastodynamicsEngine,
                                      st: &mut StaggeredMechanicalState,
                                      m_in: &[[f64; 3]],
                                      t_eval: f64,
                                      dm_out: &mut [[f64; 3]]|
                         -> Result<(), EngineError> {
                            let field_time = crate::time_events::coupled_trial_field_time(
                                t_eval, t0, dt_try, next_time,
                            );
                            let (obs_s, _, _) = eval_coupled_fields_and_energies(
                                &problem, &mut ws, eng, st, &mapping, m_in, field_time,
                            )
                            .map_err(|e| EngineError::new(e.message))?;
                            let (rhs_v, _) = compute_coupled_llg_rhs(
                                &problem,
                                eng,
                                st,
                                &mapping,
                                is_quasistatic,
                                m_in,
                                &obs_s.effective_field,
                                pure_damping_relax,
                                field_time,
                            )
                            .map_err(|e| EngineError::new(e.message))?;
                            dm_out.copy_from_slice(&rhs_v);
                            Ok(())
                        };

                        let outcome = if is_rk45 {
                            step_dp45_hermite_coupled(
                                &mut mech_engine,
                                &mut mech_state,
                                &mut m,
                                active_mask_ref,
                                &mut fsal_k1,
                                &target,
                                t0,
                                dt_try,
                                cfg,
                                rhs_fn,
                            )
                        } else {
                            step_rk23_hermite_coupled(
                                &mut mech_engine,
                                &mut mech_state,
                                &mut m,
                                active_mask_ref,
                                &mut fsal_k1,
                                &target,
                                t0,
                                dt_try,
                                cfg,
                                rhs_fn,
                            )
                        }
                        .map_err(|e| RunError {
                            message: format!("coupled adaptive RK step failed at step {step_count}: {e}"),
                        })?;

                        step_rhs_evals = step_rhs_evals.saturating_add(outcome.rhs_evals as u32);
                        step_fsal_reused |= outcome.fsal_reused;
                        step_error_estimate = Some(outcome.eta_total);

                        let spin_rot_exceeded = adaptive_opt
                            .and_then(|ad| ad.max_spin_rotation)
                            .is_some_and(|lim| outcome.max_spin_rotation_rad > lim);

                        if outcome.accepted && !spin_rot_exceeded {
                            dt_step = dt_try;
                            if let Some(ad) = adaptive_opt {
                                let safety = ad.safety.clamp(0.1, 0.99);
                                let growth = if ad.growth_limit <= 0.0 {
                                    5.0
                                } else {
                                    ad.growth_limit
                                };
                                let shrink = ad.shrink_limit.clamp(0.05, 0.95);
                                let dt_max = ad.dt_max.unwrap_or(f64::INFINITY);
                                let fac = if outcome.eta_total <= 1.0e-16 {
                                    growth
                                } else {
                                    (safety * outcome.eta_total.powf(-order_exp))
                                        .clamp(shrink, growth)
                                };
                                let dt_next = (dt_try * fac).clamp(ad.dt_min, dt_max);
                                step_dt_suggested = Some(dt_next);
                                dt = dt_next;
                            }
                            accepted_step = true;
                            break;
                        }

                        // If spin_rot_exceeded caused rejection after outcome.accepted, restore state!
                        if outcome.accepted && spin_rot_exceeded {
                            m = m_snapshot_for_rot;
                            mech_state = mech_snapshot_for_rot;
                            fsal_k1 = fsal_snapshot_for_rot;
                        }
                        step_rejected_attempts = step_rejected_attempts.saturating_add(1);
                        let Some(ad) = adaptive_opt else {
                            break;
                        };
                        let safety = ad.safety.clamp(0.1, 0.99);
                        let shrink = ad.shrink_limit.clamp(0.05, 0.95);
                        let fac = if outcome.eta_total.is_finite() && outcome.eta_total > 1.0 {
                            (safety * outcome.eta_total.powf(-order_exp)).clamp(shrink, 0.5)
                        } else {
                            shrink.min(0.5)
                        };
                        let next_try = (dt_try * fac).max(ad.dt_min);
                        (dt_try, next_time) = reduced_mechanical_step(t0, dt_try, next_try)?;
                    }
                    if !accepted_step {
                        return Err(RunError {
                            message: format!(
                                "coupled adaptive {:?} failed to accept step after {max_retries} attempts at t={t0:.3e}",
                                integrator
                            ),
                        });
                    }
                }
            }

            state.time_seconds = if plan.adaptive_timestep.is_none() {
                mechanical_grid.advance(t0, dt_step, next_time, boundary)
            } else {
                next_time
            };
            if state.time_seconds == boundary {
                // The next k1 must see the outgoing pulse, even for equal steps.
                fsal_k1 = None;
            }
            state.set_magnetization(m.clone()).map_err(|e| RunError {
                message: format!("updating magnetization at step {step_count}: {e}"),
            })?;
            step_count += 1;
            last_dt = dt_step;

            let wall_ns = wall_start.elapsed().as_nanos() as u64;
            let (obs, _, mech_e) = eval_coupled_fields_and_energies(
                &problem,
                &mut ws,
                &mut mech_engine,
                &mut mech_state,
                &mapping,
                &m,
                state.time_seconds,
            )?;
            let (_, max_dm_dt) = compute_coupled_llg_rhs(
                &problem,
                &mech_engine,
                &mech_state,
                &mapping,
                is_quasistatic,
                &m,
                &obs.effective_field,
                pure_damping_relax,
                state.time_seconds.into(),
            )?;
            last_piezo_scalars = (
                mech_e.e_elec,
                mech_e.h_piezo,
                mech_e.gauss_residual_norm,
                mech_e.max_abs_phi_e_v,
            );
            let mut latest_stats = build_coupled_step_stats(
                step_count,
                state.time_seconds,
                dt_step,
                wall_ns,
                &problem,
                &m,
                &obs,
                mech_e,
                elasto_plan.has_piezoelectricity,
                max_dm_dt,
            );
            latest_stats.rejected_attempts = step_rejected_attempts;
            latest_stats.rhs_evals = step_rhs_evals;
            latest_stats.fsal_reused = step_fsal_reused;
            latest_stats.error_estimate = step_error_estimate;
            latest_stats.dt_suggested = step_dt_suggested;
            artifacts.record_scalar(&latest_stats)?;
            steps.push(latest_stats.clone());

            // Non-mutating due field snapshots (P0.1 save-list invariant!)
            let mut due_names = Vec::new();
            for sched in &mut field_schedules {
                if FieldScheduleClock::Mechanics(start_time).advance_autosave_if_due(
                    &mut sched.next_time, sched.every_seconds, state.time_seconds,
                ) {
                    due_names.push(sched.name.clone());
                    sched.last_sampled_step = Some(step_count);
                }
            }
            record_coupled_field_snapshots(
                &due_names,
                &problem,
                &mut ws,
                &mut mech_engine,
                &mech_state,
                &mapping,
                &m,
                step_count,
                state.time_seconds,
                dt_step,
                &mut artifacts,
            )?;

            // Relaxation stopping check if active
            let energy_plateau_range = energy_plateau.record(latest_stats.e_total);
            let stop_for_relax = plan.relaxation.as_ref().is_some_and(|control| {
                latest_stats.step >= control.stop.max_steps.unwrap_or(u64::MAX)
                    || torque_confirmation.observe_stats(
                        control,
                        &latest_stats,
                        energy_plateau_range,
                        plan.gyromagnetic_ratio,
                        plan.material.damping,
                        pure_damping_relax,
                    )
            });
            completion_metrics = RelaxationCompletionMetrics {
                max_torque_apm: Some(latest_stats.max_torque_Apm),
                torque_confirmed: torque_confirmation.confirmed(),
                accepted_energy_plateau_range_j: energy_plateau_range,
                steps: latest_stats.step,
                relaxation_time_s: Some(latest_stats.time - start_time),
                numerical_stagnation: false,
            };
            if stop_for_relax {
                break;
            }
        }

        // Ensure terminal snapshots exist for every requested field
        let missing_final: Vec<String> = field_schedules
            .iter()
            .filter(|s| s.last_sampled_step != Some(step_count))
            .map(|s| s.name.clone())
            .collect();
        record_coupled_field_snapshots(
            &missing_final,
            &problem,
            &mut ws,
            &mut mech_engine,
            &mech_state,
            &mapping,
            &m,
            step_count,
            state.time_seconds,
            last_dt,
            &mut artifacts,
        )?;

        completion = resolve_stage_completion(
            RunStatus::Completed,
            plan.relaxation.as_ref(),
            completion_metrics,
        );
    }

    if let Some(piezo_tel) = build_fdm_piezo_telemetry(
        elasto_plan,
        last_piezo_scalars.0,
        last_piezo_scalars.1,
        last_piezo_scalars.2,
        last_piezo_scalars.3,
    ) {
        provenance.piezoelectric_telemetry = Some(piezo_tel.clone());
        let mut rec_prov = artifacts.provenance_snapshot();
        rec_prov.piezoelectric_telemetry = Some(piezo_tel);
        artifacts.replace_provenance_synchronously(rec_prov)?;
    }

    let (field_snapshots, field_snapshot_count, _rec_prov) = artifacts.finish();
    Ok(ExecutedRun {
        result: RunResult {
            status: RunStatus::Completed,
            steps,
            final_magnetization: m,
            completion: Some(completion),
        },
        initial_magnetization,
        field_snapshots,
        field_snapshot_count,
        auxiliary_artifacts: Vec::new(),
        provenance,
    })
}

/// Execute a pure-phonon `elastic_only` FDM CPU run (`magnets.is_empty()`, zero LLG/demag):
/// supports both `Quasistatic` (`Relaxation` or quasistatic `TimeEvolution`) and dynamic
/// `Elastodynamics` (`VerletSubcycled`, `ImexZHevi`, `ImplicitHht`).
pub(crate) fn execute_pure_elastic_fdm_cpu(
    plan: &FdmPlanIR,
    until_seconds: f64,
    outputs: &[OutputIR],
    mut artifacts: ArtifactRecorder,
) -> Result<ExecutedRun, RunError> {
    if plan.precision != ExecutionPrecision::Double {
        return Err(RunError {
            message: "FDM CPU elastic_only execution requires double precision".to_string(),
        });
    }
    let Some(elasto_plan) = plan.elastodynamics.as_ref() else {
        return Err(RunError {
            message: "FDM elastic_only plan is missing resolved FdmElastodynamicsPlanIR".to_string(),
        });
    };
    if elasto_plan.mode == FdmMechanicalModeIR::PrescribedStrain {
        return Err(RunError {
            message: "FDM CPU elastic_only execution forbids PrescribedStrain mode".to_string(),
        });
    }
    let periodic = periodic_axes_from_plan(plan);
    let mut mech_engine = FdmCpuElastodynamicsEngine::new(elasto_plan, periodic).map_err(|e| {
        RunError {
            message: format!("initializing FDM CPU elastodynamics engine: {e}"),
        }
    })?;
    mech_engine.set_barnett_magnetic_params(plan.gyromagnetic_ratio, plan.material.damping);
    let mut mech_state = mech_engine.initial_state();
    let start_time_s = plan.time_stage.start_time_s;
    let mut field_schedules = collect_simple_field_schedules(outputs, start_time_s);
    artifacts.start_field_schedule(start_time_s, FieldScheduleClock::Mechanics(start_time_s))?;
    let mut steps = Vec::new();
    let wall_start = Instant::now();

    let record_mech_only = |names: &[String],
                            mech_engine: &mut FdmCpuElastodynamicsEngine,
                            mech_state: &StaggeredMechanicalState,
                            step: u64,
                            time: f64,
                            solver_dt: f64,
                            artifacts: &mut ArtifactRecorder|
     -> Result<(), RunError> {
        if names.is_empty() {
            return Ok(());
        }
        let mut clone_state = mech_state.clone();
        let rec = mech_engine
            .reconstruct_cell_observables(&mut clone_state, None, None, time)
            .map_err(|e| RunError {
                message: format!("reconstructing elastic_only mechanical observables failed: {e}"),
            })?;
        for name in names {
            let snap = build_mechanical_field_snapshot(name, &rec, None, step, time, solver_dt)?;
            artifacts.record_field_snapshot(snap)?;
        }
        Ok(())
    };

    let mut last_piezo_scalars: (f64, f64, f64, f64) = (0.0, 0.0, 0.0, 0.0);
    let build_elastic_stats = |step: u64,
                               time: f64,
                               dt: f64,
                               wall_ns: u64,
                               mech_engine: &mut FdmCpuElastodynamicsEngine,
                               mech_state: &StaggeredMechanicalState,
                               last_piezo: &mut (f64, f64, f64, f64)|
     -> Result<StepStats, RunError> {
        let mut clone_state = mech_state.clone();
        let rec = mech_engine
            .reconstruct_cell_observables(&mut clone_state, None, None, time)
            .map_err(|e| RunError {
                message: format!("evaluating elastic_only mechanical energies failed: {e}"),
            })?;
        let e_el = rec.energies.e_el;
        let e_kin_el = rec.energies.e_kin_el;
        let e_elec = rec.energies.e_elec;
        let h_piezo = rec.energies.h_piezo;
        let gauss_residual_norm = rec.energies.gauss_residual_norm;
        *last_piezo = (
            e_elec,
            h_piezo,
            gauss_residual_norm,
            rec.energies.max_abs_phi_e_v,
        );
        let res_norm = mech_state.last_elastic_residual_norm;
        let e_total = if elasto_plan.has_piezoelectricity {
            h_piezo + e_kin_el
        } else {
            e_el + e_kin_el
        };
        Ok(StepStats {
            step,
            time,
            dt,
            e_el,
            e_kin_el,
            e_elec,
            h_piezo,
            e_total,
            elastic_residual_norm: res_norm,
            gauss_residual_norm,
            wall_time_ns: wall_ns,
            ..StepStats::default()
        })
    };

    if plan.relaxation.is_some() || elasto_plan.mode == FdmMechanicalModeIR::Quasistatic {
        let report = mech_engine
            .solve_quasistatic(&mut mech_state, None, None, start_time_s)
            .map_err(|e| RunError {
                message: format!("FDM CPU elastic_only quasistatic solve failed: {e}"),
            })?;
        mech_state.last_elastic_residual_norm = report.rel_residual;
        let stats = build_elastic_stats(
            1,
            start_time_s,
            0.0,
            wall_start.elapsed().as_nanos() as u64,
            &mut mech_engine,
            &mech_state,
            &mut last_piezo_scalars,
        )?;
        artifacts.record_scalar(&stats)?;
        steps.push(stats);
        let all_names: Vec<String> = field_schedules.iter().map(|s| s.name.clone()).collect();
        record_mech_only(
            &all_names,
            &mut mech_engine,
            &mech_state,
            1,
            start_time_s,
            0.0,
            &mut artifacts,
        )?;
    } else {
        let end_time_s = crate::schedules::mechanical_stage_end(start_time_s, until_seconds, false)?;
        let default_dt = match elasto_plan.mode {
            FdmMechanicalModeIR::ImexZHevi => elasto_plan.dt_imex_z_cfl_s,
            _ => elasto_plan.dt_explicit_cfl_s,
        };
        let dt_nominal = plan
            .fixed_timestep
            .or(elasto_plan.mechanical_dt)
            .unwrap_or(default_dt);

        let stats0 = build_elastic_stats(
            0,
            start_time_s,
            dt_nominal,
            wall_start.elapsed().as_nanos() as u64,
            &mut mech_engine,
            &mech_state,
            &mut last_piezo_scalars,
        )?;
        artifacts.record_scalar(&stats0)?;
        steps.push(stats0);
        let mut last_sampled_steps: Vec<Option<u64>> = vec![None; field_schedules.len()];
        let mut due_init = Vec::new();
        for (idx, sched) in field_schedules.iter_mut().enumerate() {
            if FieldScheduleClock::Mechanics(start_time_s).advance_autosave_if_due(
                &mut sched.next_time, sched.every_seconds, start_time_s,
            ) {
                due_init.push(sched.name.clone());
                last_sampled_steps[idx] = Some(0);
                sched.last_sampled_step = Some(0);
            }
        }
        record_mech_only(
            &due_init,
            &mut mech_engine,
            &mech_state,
            0,
            start_time_s,
            dt_nominal,
            &mut artifacts,
        )?;

        let mut t = start_time_s;
        let mut step_count = 0u64;
        let mut mechanical_grid = crate::schedules::MechanicalGrid::default();
        let mut last_dt = dt_nominal;
        while let Some((dt_step, next_time)) =
            crate::schedules::next_elastic_step(t, end_time_s, dt_nominal)?
        {
            mech_engine
                .advance_stage_subcycled(&mut mech_state, t, dt_step, None, None, None)
                .map_err(|e| RunError {
                    message: format!("FDM CPU elastic_only step failed at t={t:.3e}: {e}"),
                })?;
            t = mechanical_grid.advance(t, dt_step, next_time, end_time_s);
            step_count += 1;
            last_dt = dt_step;

            let stats = build_elastic_stats(
                step_count,
                t,
                dt_step,
                wall_start.elapsed().as_nanos() as u64,
                &mut mech_engine,
                &mech_state,
                &mut last_piezo_scalars,
            )?;
            artifacts.record_scalar(&stats)?;
            steps.push(stats);

            let mut due_names = Vec::new();
            for (idx, sched) in field_schedules.iter_mut().enumerate() {
                if FieldScheduleClock::Mechanics(start_time_s).advance_autosave_if_due(
                    &mut sched.next_time, sched.every_seconds, t,
                ) {
                    due_names.push(sched.name.clone());
                    last_sampled_steps[idx] = Some(step_count);
                    sched.last_sampled_step = Some(step_count);
                }
            }
            record_mech_only(
                &due_names,
                &mut mech_engine,
                &mech_state,
                step_count,
                t,
                dt_step,
                &mut artifacts,
            )?;
        }

        let missing_final: Vec<String> = field_schedules
            .iter()
            .enumerate()
            .filter(|(idx, _)| last_sampled_steps[*idx] != Some(step_count))
            .map(|(_, s)| s.name.clone())
            .collect();
        record_mech_only(
            &missing_final,
            &mut mech_engine,
            &mech_state,
            step_count,
            t,
            last_dt,
            &mut artifacts,
        )?;
    }

    if let Some(piezo_tel) = build_fdm_piezo_telemetry(
        elasto_plan,
        last_piezo_scalars.0,
        last_piezo_scalars.1,
        last_piezo_scalars.2,
        last_piezo_scalars.3,
    ) {
        let mut rec_prov = artifacts.provenance_snapshot();
        rec_prov.piezoelectric_telemetry = Some(piezo_tel);
        artifacts.replace_provenance_synchronously(rec_prov)?;
    }

    let completion = resolve_stage_completion(
        RunStatus::Completed,
        plan.relaxation.as_ref(),
        RelaxationCompletionMetrics::default(),
    );
    let (field_snapshots, field_snapshot_count, provenance) = artifacts.finish();
    Ok(ExecutedRun {
        result: RunResult {
            status: RunStatus::Completed,
            steps,
            final_magnetization: Vec::new(),
            completion: Some(completion),
        },
        initial_magnetization: Vec::new(),
        field_snapshots,
        field_snapshot_count,
        auxiliary_artifacts: Vec::new(),
        provenance,
    })
}
