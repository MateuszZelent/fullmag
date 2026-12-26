//! Shared FEM M2 stage evaluation for the transport torque and Oersted field.
//!
//! The reciprocal M2 contract has one physical source state per exact RK
//! stage.  This adapter owns that solve and lets the two legacy native
//! callbacks read the same result, so the backend can keep its append-only
//! callback ABI while avoiding two independent charge--spin solves.

use super::steady_transport::{
    preflight_transport_plans, solve_native_fem_steady_transport,
    solved_current_midpoint_biot_savart_field_masked, NativeFemSteadyTransportRequest,
};
use crate::time_envelope::evaluate_time_envelope;
use crate::types::RunError;
use fullmag_ir::{FemPlanIR, TimeEnvelopeIR, TransportCouplingIR};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};

pub(crate) const FEM_STAGE_TRANSPORT_OERSTED_CALLBACK_POLICY: &str =
    "fem_stage_transport_oersted_callback.v1";

#[derive(Debug, Clone)]
pub(crate) struct StageM2CoupledEvaluation {
    pub envelope_multiplier: f64,
    pub source_state_revision: u64,
    pub source_state_digest: String,
    pub torque_xyz_per_s: Vec<f64>,
    pub oersted_h_xyz_apm: Vec<f64>,
    pub torque_sha256: String,
    pub field_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct StageM2Key {
    magnetization_sha256: String,
    evaluation_time_bits: u64,
    envelope_bits: u64,
}

#[derive(Default)]
struct StageM2Cache {
    key: Option<StageM2Key>,
    evaluation: Option<StageM2CoupledEvaluation>,
    /// Separable unit-envelope cache for the last solved magnetization when
    /// spin Dirichlet boundary conditions are homogeneous (all zero / empty).
    /// When m is unchanged and only I(t) changes, both torque and H_oe scale
    /// linearly with I(t) in O(N_nodes).
    unit_magnetization_sha256: Option<String>,
    unit_torque_xyz_per_s: Vec<f64>,
    unit_oersted_h_xyz_apm: Vec<f64>,
    solve_count: u64,
    cache_hit_count: u64,
    separable_hit_count: u64,
}

struct StageM2CoupledInner {
    request_template: NativeFemSteadyTransportRequest,
    charge_element_mask: Vec<bool>,
    /// Optional magnetic node mask (Some only when non-magnetic airbox nodes
    /// exist) so Biot-Savart skips non-magnetic airbox target nodes.
    magnetic_node_mask: Option<Vec<bool>>,
    /// True when spin_dirichlet has no nonzero boundary values, making the
    /// coupled steady transport solution strictly linear in charge_dirichlet.
    spin_dirichlet_is_homogeneous: bool,
    time_envelope: Option<TimeEnvelopeIR>,
    cache: Mutex<StageM2Cache>,
}

/// Cloneable handle shared by the stage Oersted and stage transport adapters.
/// The cache is deliberately bounded to the last exact stage and is replaced
/// when the RK driver advances to a new stage or retries an attempt.
#[derive(Clone)]
pub(crate) struct StageM2CoupledProvider {
    inner: Arc<StageM2CoupledInner>,
}

impl StageM2CoupledProvider {
    pub(crate) fn from_plan(plan: &FemPlanIR) -> Result<Option<Self>, RunError> {
        if !super::stage_transport::plan_requests_stage_transport_callback(plan)
            && !super::stage_oersted::plan_requests_stage_oersted_callback(plan)
        {
            return Ok(None);
        }
        let Some(prepared) = preflight_transport_plans(plan)?.into_iter().next() else {
            return Ok(None);
        };
        let Some(descriptor) = prepared.resolved.fem_cpu_double.as_ref() else {
            return Ok(None);
        };
        if prepared.resolved.resolved_coupling != TransportCouplingIR::Bidirectional
            || descriptor.stage_coupling != FEM_STAGE_TRANSPORT_OERSTED_CALLBACK_POLICY
        {
            return Ok(None);
        }
        if descriptor.conservative_current_view.is_some() {
            return Err(RunError {
                message: "combined FEM M2 stage Oersted currently requires the H1/P1 solved-current realization; closure-aware RT0/external-lead coupling remains fail-closed".into(),
            });
        }
        if descriptor.charge_domain.element_mask.len() != plan.mesh.cell_count()
            || descriptor
                .charge_domain
                .element_mask
                .iter()
                .any(|selected| !selected)
        {
            return Err(RunError {
                message: "combined FEM M2 stage Oersted requires a complete charge element mask"
                    .into(),
            });
        }
        let magnetic_node_mask = crate::preview::mesh_quantity_active_mask("m", &plan.mesh)
            .filter(|mask| {
                mask.len() == plan.mesh.nodes.len()
                    && mask.iter().any(|&active| !active)
                    && mask.iter().any(|&active| active)
            });
        let spin_dirichlet_is_homogeneous = prepared
            .request
            .spin_dirichlet
            .iter()
            .all(|(_, values)| values.iter().all(|&v| v == 0.0));
        Ok(Some(Self {
            inner: Arc::new(StageM2CoupledInner {
                request_template: prepared.request,
                charge_element_mask: descriptor.charge_domain.element_mask.clone(),
                magnetic_node_mask,
                spin_dirichlet_is_homogeneous,
                time_envelope: descriptor.time_envelope.clone(),
                cache: Mutex::new(StageM2Cache::default()),
            }),
        }))
    }

    /// A snapshot may share one solve between its two sources, never with an RK attempt.
    pub(super) fn for_observation(&self) -> Self {
        Self {
            inner: Arc::new(StageM2CoupledInner {
                request_template: self.inner.request_template.clone(),
                charge_element_mask: self.inner.charge_element_mask.clone(),
                magnetic_node_mask: self.inner.magnetic_node_mask.clone(),
                spin_dirichlet_is_homogeneous: self.inner.spin_dirichlet_is_homogeneous,
                time_envelope: self.inner.time_envelope.clone(),
                cache: Mutex::new(StageM2Cache::default()),
            }),
        }
    }

    pub(crate) fn evaluate(
        &self,
        magnetization: &[[f64; 3]],
        evaluation_time_s: f64,
        _stage_identity: u64,
    ) -> Result<StageM2CoupledEvaluation, String> {
        if !evaluation_time_s.is_finite() {
            return Err("combined FEM M2 stage evaluation time is non-finite".into());
        }
        if magnetization.len() != self.inner.request_template.mesh.nodes.len()
            || magnetization.is_empty()
            || magnetization
                .iter()
                .flatten()
                .any(|value| !value.is_finite())
        {
            return Err(
                "combined FEM M2 stage magnetization does not match the native mesh or is non-finite"
                    .into(),
            );
        }
        let envelope_multiplier = self
            .inner
            .time_envelope
            .as_ref()
            .map(|envelope| evaluate_time_envelope(envelope, evaluation_time_s))
            .transpose()?
            .unwrap_or(1.0);
        if !envelope_multiplier.is_finite() {
            return Err("combined FEM M2 stage envelope multiplier is non-finite".into());
        }
        let magnetization_sha256 = sha256_vec3_slice(magnetization);
        // stage_identity is intentionally excluded from StageM2Key: the physical
        // solution depends only on (m, t, I(t)), allowing hits across shared
        // oersted/transport callbacks, FSAL reuse, retries, and consecutive steps.
        let key = StageM2Key {
            magnetization_sha256,
            evaluation_time_bits: evaluation_time_s.to_bits(),
            envelope_bits: envelope_multiplier.to_bits(),
        };
        let expected_len = magnetization.len() * 3;
        {
            let mut cache = self
                .inner
                .cache
                .lock()
                .map_err(|_| "combined FEM M2 stage cache lock is poisoned".to_string())?;
            if cache.key.as_ref() == Some(&key) {
                if let Some(evaluation) = cache.evaluation.clone() {
                    cache.cache_hit_count = cache.cache_hit_count.saturating_add(1);
                    return Ok(evaluation);
                }
            }
            // Separable I(t) fast path: when spin BCs are homogeneous and either
            // I(t) == 0 or magnetization is unchanged from the cached unit solve,
            // both torque and Oersted field scale linearly with I(t) in O(N_nodes).
            if self.inner.spin_dirichlet_is_homogeneous {
                let scaled_pair = if envelope_multiplier == 0.0 {
                    Some((vec![0.0; expected_len], vec![0.0; expected_len]))
                } else if cache.unit_magnetization_sha256.as_deref()
                    == Some(key.magnetization_sha256.as_str())
                    && cache.unit_torque_xyz_per_s.len() == expected_len
                    && cache.unit_oersted_h_xyz_apm.len() == expected_len
                {
                    let torque = cache
                        .unit_torque_xyz_per_s
                        .iter()
                        .map(|&v| v * envelope_multiplier)
                        .collect::<Vec<_>>();
                    let field = cache
                        .unit_oersted_h_xyz_apm
                        .iter()
                        .map(|&v| v * envelope_multiplier)
                        .collect::<Vec<_>>();
                    Some((torque, field))
                } else {
                    None
                };
                if let Some((torque_xyz_per_s, field)) = scaled_pair {
                    if torque_xyz_per_s
                        .iter()
                        .chain(field.iter())
                        .all(|value| value.is_finite())
                    {
                        let torque_sha256 = sha256_f64_slice(&torque_xyz_per_s);
                        let field_sha256 = sha256_f64_slice(&field);
                        let source_state_digest = source_state_digest(
                            &self.inner.request_template.constitutive_version,
                            &self.inner.request_template.operator_version,
                            &key,
                            envelope_multiplier,
                            &torque_sha256,
                            &field_sha256,
                        );
                        let source_state_revision = coupled_source_state_revision(
                            &source_state_digest,
                            self.inner.time_envelope.as_ref(),
                            evaluation_time_s,
                        );
                        let evaluation = StageM2CoupledEvaluation {
                            envelope_multiplier,
                            source_state_revision,
                            source_state_digest,
                            torque_xyz_per_s,
                            oersted_h_xyz_apm: field,
                            torque_sha256,
                            field_sha256,
                        };
                        cache.key = Some(key);
                        cache.evaluation = Some(evaluation.clone());
                        cache.cache_hit_count = cache.cache_hit_count.saturating_add(1);
                        cache.separable_hit_count = cache.separable_hit_count.saturating_add(1);
                        return Ok(evaluation);
                    }
                }
            }
        }

        let mut request = self.inner.request_template.clone();
        request.magnetization = magnetization.to_vec();
        super::stage_transport::apply_charge_source_envelope(
            &mut request.charge_dirichlet,
            envelope_multiplier,
        )?;
        let result = solve_native_fem_steady_transport(&request).map_err(|error| error.message)?;
        let field = solved_current_midpoint_biot_savart_field_masked(
            &request.mesh,
            &self.inner.charge_element_mask,
            &result.charge_current_density_xyz_apm2,
            self.inner.magnetic_node_mask.as_deref(),
        )
        .map_err(|error| error.message)?;
        let torque_xyz_per_s = result
            .torque_xyz_per_s
            .iter()
            .flatten()
            .copied()
            .collect::<Vec<_>>();
        if torque_xyz_per_s.len() != expected_len
            || field.len() != expected_len
            || torque_xyz_per_s
                .iter()
                .chain(field.iter())
                .any(|value| !value.is_finite())
        {
            return Err("combined FEM M2 solve returned an invalid torque or Oersted field".into());
        }
        let torque_sha256 = sha256_f64_slice(&torque_xyz_per_s);
        let field_sha256 = sha256_f64_slice(&field);
        let source_state_digest = source_state_digest(
            &request.constitutive_version,
            &request.operator_version,
            &key,
            envelope_multiplier,
            &torque_sha256,
            &field_sha256,
        );
        let source_state_revision = coupled_source_state_revision(
            &source_state_digest,
            self.inner.time_envelope.as_ref(),
            evaluation_time_s,
        );
        let evaluation = StageM2CoupledEvaluation {
            envelope_multiplier,
            source_state_revision,
            source_state_digest,
            torque_xyz_per_s,
            oersted_h_xyz_apm: field,
            torque_sha256,
            field_sha256,
        };
        let mut cache = self
            .inner
            .cache
            .lock()
            .map_err(|_| "combined FEM M2 stage cache lock is poisoned".to_string())?;
        if self.inner.spin_dirichlet_is_homogeneous && envelope_multiplier != 0.0 {
            let inv_env = 1.0 / envelope_multiplier;
            if inv_env.is_finite() {
                let (unit_torque, unit_oersted) = if envelope_multiplier == 1.0 {
                    (
                        evaluation.torque_xyz_per_s.clone(),
                        evaluation.oersted_h_xyz_apm.clone(),
                    )
                } else {
                    (
                        evaluation
                            .torque_xyz_per_s
                            .iter()
                            .map(|&v| v * inv_env)
                            .collect::<Vec<_>>(),
                        evaluation
                            .oersted_h_xyz_apm
                            .iter()
                            .map(|&v| v * inv_env)
                            .collect::<Vec<_>>(),
                    )
                };
                if unit_torque
                    .iter()
                    .chain(unit_oersted.iter())
                    .all(|v| v.is_finite())
                {
                    cache.unit_magnetization_sha256 = Some(key.magnetization_sha256.clone());
                    cache.unit_torque_xyz_per_s = unit_torque;
                    cache.unit_oersted_h_xyz_apm = unit_oersted;
                }
            }
        }
        cache.key = Some(key);
        cache.evaluation = Some(evaluation.clone());
        cache.solve_count = cache.solve_count.saturating_add(1);
        Ok(evaluation)
    }

    pub(crate) fn telemetry(&self) -> serde_json::Value {
        let cache = self.inner.cache.lock().ok();
        serde_json::json!({
            "policy": FEM_STAGE_TRANSPORT_OERSTED_CALLBACK_POLICY,
            "solve_count": cache.as_ref().map_or(0, |state| state.solve_count),
            "cache_hit_count": cache.as_ref().map_or(0, |state| state.cache_hit_count),
            "separable_hit_count": cache.as_ref().map_or(0, |state| state.separable_hit_count),
        })
    }
}

fn envelope_has_discontinuity_at(envelope: Option<&TimeEnvelopeIR>, time_s: f64) -> bool {
    match envelope {
        Some(TimeEnvelopeIR::Pulse {
            t_on_s, t_off_s, ..
        }) => {
            let tol = 1.0e-15 * (1.0 + time_s.abs());
            (time_s - *t_on_s).abs() <= tol || (time_s - *t_off_s).abs() <= tol
        }
        Some(TimeEnvelopeIR::PiecewiseLinear { points }) => {
            let tol = 1.0e-15 * (1.0 + time_s.abs());
            points.windows(2).any(|pair| {
                (pair[0].time_s - pair[1].time_s).abs() <= tol
                    && (pair[0].value - pair[1].value).abs() > 0.0
                    && (time_s - pair[0].time_s).abs() <= tol
            })
        }
        _ => false,
    }
}

fn coupled_source_state_revision(
    source_state_digest: &str,
    time_envelope: Option<&TimeEnvelopeIR>,
    evaluation_time_s: f64,
) -> u64 {
    if envelope_has_discontinuity_at(time_envelope, evaluation_time_s) {
        // Zero revision sentinel tells RK FSAL (rk_explicit_step.cpp) not to
        // reuse this stage across a waveform discontinuity.
        return 0;
    }
    let raw = u64::from_le_bytes(
        Sha256::digest(source_state_digest.as_bytes())[..8]
            .try_into()
            .expect("sha256 prefix has eight bytes"),
    );
    if raw == 0 { 1 } else { raw }
}

fn sha256_vec3_slice(values: &[[f64; 3]]) -> String {
    let mut hasher = Sha256::new();
    for value in values {
        for component in value {
            hasher.update(component.to_le_bytes());
        }
    }
    format!("sha256:{:x}", hasher.finalize())
}

fn sha256_f64_slice(values: &[f64]) -> String {
    let mut hasher = Sha256::new();
    for value in values {
        hasher.update(value.to_le_bytes());
    }
    format!("sha256:{:x}", hasher.finalize())
}

fn source_state_digest(
    constitutive_version: &str,
    operator_version: &str,
    key: &StageM2Key,
    envelope_multiplier: f64,
    torque_sha256: &str,
    field_sha256: &str,
) -> String {
    let mut hasher = Sha256::new();
    for value in [
        constitutive_version,
        operator_version,
        key.magnetization_sha256.as_str(),
    ] {
        hasher.update((value.len() as u64).to_le_bytes());
        hasher.update(value.as_bytes());
    }
    hasher.update(key.evaluation_time_bits.to_le_bytes());
    hasher.update(envelope_multiplier.to_le_bytes());
    hasher.update(torque_sha256.as_bytes());
    hasher.update(field_sha256.as_bytes());
    format!("sha256:{:x}", hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::{source_state_digest, StageM2CoupledProvider, StageM2Key};

    #[test]
    fn empty_gpu_transport_plan_does_not_materialize_a_coupled_provider() {
        let mut plan = crate::dispatch::test_tiny_fem_plan();
        plan.mfem_device_string = Some("cuda".into());

        let provider = StageM2CoupledProvider::from_plan(&plan)
            .expect("an empty transport plan must not enter CPU-only transport preflight");

        assert!(provider.is_none());
    }

    #[test]
    fn source_identity_changes_when_stage_inputs_change() {
        let base = StageM2Key {
            magnetization_sha256: "sha256:m".into(),
            evaluation_time_bits: 1,
            envelope_bits: 3,
        };
        let first = source_state_digest("c", "o", &base, 1.0, "sha256:t", "sha256:h");
        let mut changed = base.clone();
        changed.evaluation_time_bits += 1;
        let second = source_state_digest("c", "o", &changed, 1.0, "sha256:t", "sha256:h");
        assert_ne!(first, second);
    }

    #[test]
    fn coupled_cache_hits_across_distinct_stage_identities_and_separable_envelopes() {
        let mut plan = super::super::steady_transport::test_reciprocal_m2_oersted_stage_plan();
        let envelope = fullmag_ir::TimeEnvelopeIR::PiecewiseLinear {
            points: vec![
                fullmag_ir::TimeEnvelopePointIR { time_s: 0.0, value: 1.0 },
                fullmag_ir::TimeEnvelopePointIR { time_s: 1.0e-9, value: 0.5 },
                fullmag_ir::TimeEnvelopePointIR { time_s: 2.0e-9, value: 0.0 },
            ],
        };
        if let Some(desc) = plan.spin_transport_plans[0].fem_cpu_double.as_mut() {
            desc.time_envelope = Some(envelope);
        }
        let provider = StageM2CoupledProvider::from_plan(&plan)
            .expect("coupled preflight")
            .expect("coupled provider");
        let m = plan.initial_magnetization.clone();

        let eval_a = provider.evaluate(&m, 0.0, 101).expect("stage 101 solve");
        let eval_b = provider
            .evaluate(&m, 0.0, 202)
            .expect("stage 202 cache hit despite different stage_identity");
        assert_eq!(eval_a.torque_xyz_per_s, eval_b.torque_xyz_per_s);
        assert_eq!(eval_a.oersted_h_xyz_apm, eval_b.oersted_h_xyz_apm);
        assert_eq!(provider.telemetry()["solve_count"], 1);
        assert_eq!(provider.telemetry()["cache_hit_count"], 1);

        let eval_half = provider
            .evaluate(&m, 1.0e-9, 303)
            .expect("separable 0.5x envelope evaluation");
        let eval_zero = provider
            .evaluate(&m, 2.0e-9, 404)
            .expect("separable 0.0x envelope evaluation");
        assert_eq!(provider.telemetry()["solve_count"], 1);
        assert_eq!(provider.telemetry()["separable_hit_count"], 2);

        for (u, h) in eval_a
            .oersted_h_xyz_apm
            .iter()
            .zip(eval_half.oersted_h_xyz_apm.iter())
        {
            assert!((h - 0.5 * u).abs() <= 1.0e-13 * u.abs().max(1.0));
        }
        for (u, t) in eval_a
            .torque_xyz_per_s
            .iter()
            .zip(eval_half.torque_xyz_per_s.iter())
        {
            assert!((t - 0.5 * u).abs() <= 1.0e-13 * u.abs().max(1.0));
        }
        assert!(eval_zero.oersted_h_xyz_apm.iter().all(|&v| v == 0.0));
        assert!(eval_zero.torque_xyz_per_s.iter().all(|&v| v == 0.0));
    }
}
