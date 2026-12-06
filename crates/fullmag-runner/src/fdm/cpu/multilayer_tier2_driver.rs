//! CPU stage-coupled driver for variable-`dz` multilayer FDM Tier-2
//! 3D coupled `(\Phi, \boldsymbol{\mu}_s)` Valet-Fert spin transport.

use fullmag_engine::multilayer_tier2_spin_transport::{
    MultilayerTier2InterfaceObs, MultilayerTier2Solution, MultilayerTier2SpinTransportSolver,
    MultilayerTier2Telemetry,
};
use fullmag_ir::{ExecutionDevice, FdmMultilayerPlanIR, TimeEnvelopeIR};
use serde::{Deserialize, Serialize};

use super::multilayer_mtj_driver::MtjStageCoupling;
use crate::time_envelope::evaluate_time_envelope;
use crate::types::RunError;

/// Canonical relative path for the final Tier-2 spin transport telemetry artifact.
pub(crate) const MTJ_TIER2_FINAL_ARTIFACT_PATH: &str =
    "mtj/tier2_spin_transport_final.v1.json";

/// Serializable per-interface Tier-2 observables matching
/// `fullmag_fdm_tier2_interface_obs_v1` in `mtj_tier2_abi_v1.h`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(crate) struct Tier2InterfaceObsArtifactV1 {
    pub charge_current_a: f64,
    pub incoming_longitudinal_a: [f64; 3],
    pub backflow_longitudinal_a: [f64; 3],
    pub absorbed_transverse_a: [f64; 3],
    pub normal_to_reservoir_a: [f64; 3],
    pub ferromagnet_to_reservoir_a: [f64; 3],
    pub reservoir_to_lattice_a: [f64; 3],
    pub from_side_outgoing_a: [f64; 3],
    pub to_side_transmitted_a: [f64; 3],
    pub sml_surface_power_w: f64,
    pub onsager_matrix_asymmetry: f64,
    pub flux_balance_abs_error_a: f64,
}

impl From<&MultilayerTier2InterfaceObs> for Tier2InterfaceObsArtifactV1 {
    fn from(obs: &MultilayerTier2InterfaceObs) -> Self {
        Self {
            charge_current_a: obs.charge_current_a,
            incoming_longitudinal_a: obs.incoming_longitudinal_a,
            backflow_longitudinal_a: obs.backflow_longitudinal_a,
            absorbed_transverse_a: obs.absorbed_transverse_a,
            normal_to_reservoir_a: obs.normal_to_reservoir_a,
            ferromagnet_to_reservoir_a: obs.ferromagnet_to_reservoir_a,
            reservoir_to_lattice_a: obs.reservoir_to_lattice_a,
            from_side_outgoing_a: obs.from_side_outgoing_a,
            to_side_transmitted_a: obs.to_side_transmitted_a,
            sml_surface_power_w: obs.sml_surface_power_w,
            onsager_matrix_asymmetry: obs.onsager_matrix_asymmetry,
            flux_balance_abs_error_a: obs.flux_balance_abs_error_a,
        }
    }
}

/// Serializable final Tier-2 spin transport telemetry artifact emitted by
/// both CPU reference and CUDA `cuDSS` multilayer FDM lanes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(crate) struct MultilayerTier2FinalArtifactV1 {
    pub schema_version: String,
    pub time_s: f64,
    pub solve_count: u64,
    pub warm_step_h2d_bytes: u64,
    pub warm_step_d2h_bytes: u64,
    pub linear_iterations: u64,
    pub relative_residual: f64,
    pub max_onsager_asymmetry: f64,
    pub max_sml_flux_balance_err_a: f64,
    pub total_sml_power_w: f64,
    pub total_charge_current_a: f64,
    pub max_torque_per_s: f64,
    pub torque_balance_rel_error: f64,
    pub interfaces: Vec<Tier2InterfaceObsArtifactV1>,
}

/// Atomic pre-step rollback snapshot for [`MultilayerTier2Driver`].
#[derive(Debug, Clone)]
pub(crate) struct MultilayerTier2DriverRollback {
    solve_count: u64,
    last_time_s: f64,
    last_solution: Option<MultilayerTier2Solution>,
    last_per_mag_tg: Option<Vec<Vec<[f64; 3]>>>,
}

/// CPU driver executing the Tier-2 3D Valet-Fert FVM solver inside multilayer RK stages.
pub(crate) struct MultilayerTier2Driver {
    solver: MultilayerTier2SpinTransportSolver,
    mag_layer_cell_counts: Vec<usize>,
    time_envelope: Option<TimeEnvelopeIR>,
    apply_torque_in_rk: bool,
    solve_count: u64,
    last_time_s: f64,
    last_solution: Option<MultilayerTier2Solution>,
    last_per_mag_tg: Option<Vec<Vec<[f64; 3]>>>,
}

impl MultilayerTier2Driver {
    /// Construct the Tier-2 driver when `plan.tier2_spin_transport` is present,
    /// failing closed on GPU-targeted descriptors or M1.2 transport conflicts.
    pub(crate) fn from_plan(plan: &FdmMultilayerPlanIR) -> Result<Option<Self>, RunError> {
        let Some(ref st_plan) = plan.tier2_spin_transport else {
            return Ok(None);
        };
        if plan.mtj_transport.is_some() || plan.mtj_circuit.is_some() {
            return Err(RunError {
                message: "mtj_tier2_conflict: cannot combine Tier-2 spin transport with M1.2 mtj_transport or mtj_circuit".to_string(),
            });
        }
        if st_plan.resolved_device == ExecutionDevice::Gpu
            || st_plan.requested_execution.device == ExecutionDevice::Gpu
        {
            return Err(RunError {
                message: "mtj_forced_gpu_fallback_forbidden: multilayer FDM Tier-2 spin transport requested/resolved GPU; CPU fallback is forbidden".to_string(),
            });
        }
        let Some(ref tier2_ir) = st_plan.fdm_multilayer_tier2 else {
            return Err(RunError {
                message: "mtj_tier2_unsupported_lane: ResolvedSpinTransportPlanIR lacks fdm_multilayer_tier2 descriptor".to_string(),
            });
        };
        let mag_layer_cell_counts: Vec<usize> = plan
            .layers
            .iter()
            .map(|l| {
                (l.native_grid[0] as usize)
                    * (l.native_grid[1] as usize)
                    * (l.native_grid[2] as usize)
            })
            .collect();
        let solver = MultilayerTier2SpinTransportSolver::new(
            tier2_ir.clone(),
            mag_layer_cell_counts.clone(),
        )
        .map_err(|err| RunError {
            message: format!("initializing CPU multilayer Tier-2 spin transport solver: {err}"),
        })?;
        Ok(Some(Self {
            solver,
            mag_layer_cell_counts,
            time_envelope: tier2_ir.time_envelope.clone(),
            apply_torque_in_rk: tier2_ir.apply_torque_in_rk,
            solve_count: 0,
            last_time_s: 0.0,
            last_solution: None,
            last_per_mag_tg: None,
        }))
    }

    fn eval_envelope(&self, t_s: f64) -> Result<f64, RunError> {
        match self.time_envelope.as_ref() {
            Some(env) => {
                let val = evaluate_time_envelope(env, t_s).map_err(|msg| RunError {
                    message: format!("Tier-2 time_envelope evaluation failed: {msg}"),
                })?;
                if !val.is_finite() {
                    return Err(RunError {
                        message: "Tier-2 time_envelope evaluated non-finite multiplier".to_string(),
                    });
                }
                Ok(val)
            }
            None => Ok(1.0),
        }
    }

    fn map_torque_per_mag_layer(&self, sol: &MultilayerTier2Solution) -> Vec<Vec<[f64; 3]>> {
        if !self.apply_torque_in_rk {
            return self
                .mag_layer_cell_counts
                .iter()
                .map(|&n| vec![[0.0; 3]; n])
                .collect();
        }
        self.mag_layer_cell_counts
            .iter()
            .enumerate()
            .map(|(li, &n)| {
                sol.magnetic_layer_torque_g_per_s
                    .get(li)
                    .filter(|v| v.len() == n)
                    .cloned()
                    .unwrap_or_else(|| vec![[0.0; 3]; n])
            })
            .collect()
    }

    /// Solve initial consistent state at `t0_s`.
    pub(crate) fn initialize_consistent_state(
        &mut self,
        mag_layers: &[Vec<[f64; 3]>],
        t0_s: f64,
    ) -> Result<(), RunError> {
        let _ = self.evaluate_stage(mag_layers, t0_s)?;
        Ok(())
    }

    pub(crate) fn begin_step_snapshot(&self) -> MultilayerTier2DriverRollback {
        MultilayerTier2DriverRollback {
            solve_count: self.solve_count,
            last_time_s: self.last_time_s,
            last_solution: self.last_solution.clone(),
            last_per_mag_tg: self.last_per_mag_tg.clone(),
        }
    }

    pub(crate) fn rollback_step(&mut self, snap: MultilayerTier2DriverRollback) {
        self.solve_count = snap.solve_count;
        self.last_time_s = snap.last_time_s;
        self.last_solution = snap.last_solution;
        self.last_per_mag_tg = snap.last_per_mag_tg;
    }

    /// Evaluate Tier-2 `(Phi, mu_s)` and pre-Gilbert torque `T_G` [1/s] for an RK stage.
    pub(crate) fn evaluate_stage(
        &mut self,
        mag_layers: &[Vec<[f64; 3]>],
        t_stage_s: f64,
    ) -> Result<MtjStageCoupling, RunError> {
        let env_scale = self.eval_envelope(t_stage_s)?;
        let sol = self
            .solver
            .evaluate(mag_layers, env_scale)
            .map_err(|err| RunError {
                message: format!("CPU multilayer Tier-2 solve failed: {err}"),
            })?;
        self.solve_count += 1;
        let stt_gilbert_sources = self.map_torque_per_mag_layer(&sol);
        self.last_time_s = t_stage_s;
        self.last_per_mag_tg = Some(stt_gilbert_sources.clone());
        self.last_solution = Some(sol);
        Ok(MtjStageCoupling {
            vcma_modulations: Vec::new(),
            stt_gilbert_sources,
            oersted_fields: None,
        })
    }

    /// Re-evaluate at the accepted normalized post-step state `(m_next, t_next_s)`.
    pub(crate) fn commit_accepted_step(
        &mut self,
        mag_layers: &[Vec<[f64; 3]>],
        t_next_s: f64,
    ) -> Result<(), RunError> {
        let _ = self.evaluate_stage(mag_layers, t_next_s)?;
        Ok(())
    }

    /// Cached stage coupling for `observe_multilayer_with_extra_and_mtj` without re-solving.
    pub(crate) fn latest_observation_coupling(&self) -> Option<MtjStageCoupling> {
        let stt_gilbert_sources = self.last_per_mag_tg.as_ref()?.clone();
        Some(MtjStageCoupling {
            vcma_modulations: Vec::new(),
            stt_gilbert_sources,
            oersted_fields: None,
        })
    }

    /// Serialize the final Tier-2 spin transport telemetry artifact.
    pub(crate) fn final_tier2_artifact(&self) -> Option<MultilayerTier2FinalArtifactV1> {
        let sol = self.last_solution.as_ref()?;
        let tel: &MultilayerTier2Telemetry = &sol.telemetry;
        Some(MultilayerTier2FinalArtifactV1 {
            schema_version: "mtj_tier2_spin_transport_final.v1".to_string(),
            time_s: self.last_time_s,
            solve_count: self.solve_count,
            warm_step_h2d_bytes: 0,
            warm_step_d2h_bytes: 0,
            linear_iterations: tel.linear_iterations as u64,
            relative_residual: tel.relative_residual,
            max_onsager_asymmetry: tel.max_onsager_asymmetry,
            max_sml_flux_balance_err_a: tel.max_sml_flux_balance_err_a,
            total_sml_power_w: tel.total_sml_power_w,
            total_charge_current_a: tel.total_charge_current_a,
            max_torque_per_s: tel.max_torque_per_s,
            torque_balance_rel_error: tel.torque_balance_rel_error,
            interfaces: sol
                .interface_observations
                .iter()
                .map(Tier2InterfaceObsArtifactV1::from)
                .collect(),
        })
    }
}
