//! Accepted FEM CPU state identity.
//!
//! This module is deliberately separate from the FDM observation snapshots.
//! It consumes the application field codec and the native receipt emitted by
//! the runner; it never reconstructs native identity from a plan or a trace.

use fullmag_application::MagnetizationStateArtifact;
use fullmag_ir::{FemPlanIR, ProblemIR, StaticFieldQuantityIR};
use fullmag_quantities::{
    accepted_state_digests, AcceptedPrimaryCarrier, AcceptedStateGeneration, AcceptedStateId,
    AcceptedStateRef, ObservationClock,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const FEM_CPU_ACCEPTED_STATE_SNAPSHOT_SCHEMA: &str =
    "fullmag.fem.cpu.accepted-state-snapshot.v1";
pub const FEM_CPU_ACCEPTED_STATE_SNAPSHOT_FILE: &str =
    "solver/fem_cpu_accepted_state_snapshot.v1.json";

pub const FEM_CPU_NATIVE_LOCAL_NODE_VALUES_CARRIER: &str =
    "fem.cpu.native-local-node-values-f64le.v1";
pub const FEM_CPU_NATIVE_LOCAL_NODE_MAP_CARRIER: &str = "fem.cpu.native-local-node-map.v1";
pub const FEM_CPU_NATIVE_INDEXED_GEOMETRY_CARRIER: &str = "fem.cpu.native-indexed-geometry.v1";

const FEM_CPU_PRIMARY_CARRIERS: [&str; 3] = [
    FEM_CPU_NATIVE_LOCAL_NODE_VALUES_CARRIER,
    FEM_CPU_NATIVE_LOCAL_NODE_MAP_CARRIER,
    FEM_CPU_NATIVE_INDEXED_GEOMETRY_CARRIER,
];

/// A static probe requires an explicit observation in both immutable
/// inputs. A receipt, an observation file, or a zero clock alone cannot opt in.
pub(crate) struct AcceptedFemStaticProbe {
    pub(crate) quantity: StaticFieldQuantityIR,
    pub(crate) start_time_s: f64,
    geometry_sha256: String,
}

impl AcceptedFemStaticProbe {
    pub(crate) fn from_plan(
        problem: &ProblemIR,
        plan: &FemPlanIR,
        until_seconds: Option<f64>,
    ) -> Result<Option<Self>, String> {
        let request = problem.static_field_probe()?;
        if request != plan.time_stage.static_field_probe {
            return Err("accepted FEM probe differs between problem and execution plan".into());
        }
        let Some(probe) = request else {
            return Ok(None);
        };
        let start_time_s = plan.time_stage.start_time_s;
        let requested_time = problem.problem_meta.runtime_metadata.get("stage_start_time_s")
            .map_or(Some(0.0), Value::as_f64);
        if until_seconds.is_some()
            || plan.fe_order != 1
            || plan.relaxation.is_some()
            || plan.time_stage.study_kind != problem.study.kind()
            || !start_time_s.is_finite()
            || start_time_s < 0.0
            || requested_time.map(f64::to_bits) != Some(start_time_s.to_bits())
            || (probe.quantity == StaticFieldQuantityIR::Demag && !plan.enable_demag)
            || (probe.quantity == StaticFieldQuantityIR::Exchange && !plan.enable_exchange)
        {
            return Err("accepted FEM probe has an incompatible clock, operator or study".into());
        }
        let geometry_sha256 = fullmag_ir::native_indexed_geometry::fem_native_indexed_geometry_sha256(
            &plan.mesh.nodes,
            &plan.mesh.cells,
        )?;
        Ok(Some(Self { quantity: probe.quantity, start_time_s, geometry_sha256 }))
    }

    pub(crate) fn validate_sample(&self, bytes: &[u8]) -> Result<(), String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct FieldSample {
            quantity: StaticFieldQuantityIR,
            unit: String,
            average: [f64; 3],
            magnetic_volume_m3: f64,
            time_s: f64,
            step: u64,
        }
        let sample: FieldSample = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
        if sample.quantity != self.quantity
            || sample.unit != "A/m"
            || sample.step != 0
            || sample.time_s.to_bits() != self.start_time_s.to_bits()
            || !sample.magnetic_volume_m3.is_finite()
            || sample.magnetic_volume_m3 <= 0.0
            || sample.average.iter().any(|value| !value.is_finite())
        {
            return Err("static field observation differs from the accepted FEM request".into());
        }
        Ok(())
    }
}

/// Preserve native solver time steps. Direct minimization and an explicit
/// observation have no physical increment. The native receipt is validated
/// against the artifact's exact clock bits before this check.
pub(crate) fn accepted_fem_clock_dt_seconds(
    state: &MagnetizationStateArtifact,
    probe: Option<&AcceptedFemStaticProbe>,
) -> Result<Option<f64>, String> {
    if let Some(probe) = probe {
        let geometry = state.native_state_snapshot.as_ref()
            .and_then(|native| native.native_indexed_geometry_sha256.as_deref());
        if state.step != 0
            || state.time_s.to_bits() != probe.start_time_s.to_bits()
            || state.solver_dt_s.to_bits() != 0
            || geometry != Some(probe.geometry_sha256.as_str())
            || state.provenance.get("execution_mode").and_then(Value::as_str) != Some("strict")
            || [
                "timestep_policy",
                "requested_energy_minimizer",
                "resolved_energy_minimizer",
                "energy_minimizer_realization",
                "fem_gpu_minimizer_execution_receipt",
            ].iter().any(|key| state.provenance.get(*key).is_some_and(|v| !v.is_null()))
        {
            return Err("accepted FEM probe differs from its native initial state".into());
        }
        return Ok(None);
    }
    if state.step == 0
        || !state.time_s.is_finite()
        || state.time_s < 0.0
        || !state.solver_dt_s.is_finite()
        || state.solver_dt_s < 0.0
    {
        return Err("accepted FEM state has an invalid native clock".into());
    }

    if state.solver_dt_s > 0.0 {
        return Ok(Some(state.solver_dt_s));
    }
    if state.solver_dt_s.to_bits() != 0 {
        return Err("accepted FEM state has a non-canonical zero solver dt".into());
    }

    validate_native_minimizer(&state.provenance)?;
    Ok(None)
}

pub(crate) fn p2_layout_formulation(space: &Value) -> Option<fullmag_ir::FemP2FormulationIR> {
    let formulation = match space.get("p2_formulation") {
        Some(value) => Some(value.as_str()?),
        None => None,
    };
    fullmag_application::p2_magnetization_formulation(
        space["schema_version"].as_str()?, space["basis"].as_str()?, formulation,
    )
}

fn validate_native_minimizer(provenance: &Value) -> Result<(), String> {
    let requested = provenance
        .get("requested_energy_minimizer")
        .and_then(Value::as_str);
    let resolved = provenance
        .get("resolved_energy_minimizer")
        .and_then(Value::as_str);
    let realization = provenance
        .get("energy_minimizer_realization")
        .and_then(Value::as_str);
    let execution_engine = provenance
        .get("execution_engine")
        .and_then(Value::as_str);
    let expected_realization = match (execution_engine, requested) {
        (Some("fem_cpu_native"), Some("projected_gradient_bb")) => Some("native_mfem_pgbb"),
        (Some("fem_cpu_native"), Some("nonlinear_cg")) => Some("native_mfem_nonlinear_cg"),
        (Some("fem_cpu_native"), Some("tangent_newton")) => Some("native_mfem_tangent_newton"),
        (Some("fem_native_gpu"), Some("projected_gradient_bb")) => Some("native_cuda_pgbb"),
        (Some("fem_native_gpu"), Some("nonlinear_cg")) => Some("native_cuda_nonlinear_cg"),
        _ => None,
    };
    if requested != resolved
        || expected_realization.is_none()
        || realization != expected_realization
    {
        return Err(
            "accepted FEM state with zero solver dt requires matching native direct-minimizer provenance".into(),
        );
    }
    Ok(())
}

/// Accepted-state identity for one completed native FEM CPU endpoint.
///
/// The three payload fields are digests of producer-owned bytes. Keeping the
/// bytes out of this envelope prevents a second state-sized allocation in the
/// durable control plane; the field output remains the typed study artifact.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FemCpuAcceptedStateSnapshotV1 {
    pub schema_version: String,
    pub clock: ObservationClock,
    pub values_sha256: String,
    pub native_node_map_sha256: String,
    pub native_indexed_geometry_sha256: String,
    pub clock_digest: String,
    pub state_digest: String,
    pub primary_carrier_ids: Vec<String>,
}

impl FemCpuAcceptedStateSnapshotV1 {
    /// Build the accepted state only from an application-decoded native FEM
    /// field. All producer-owned receipts and map digests are mandatory.
    pub(crate) fn from_magnetization_state(
        state: &MagnetizationStateArtifact,
        probe: Option<&AcceptedFemStaticProbe>,
    ) -> Result<Self, String> {
        let dt_seconds = accepted_fem_clock_dt_seconds(state, probe)?;
        Self::from_native_snapshot(state, probe, dt_seconds)
    }

    /// Only a verified unchanged Relax input may terminate at iteration
    /// zero without an explicit probe. Modal handoffs have separate checks.
    pub(crate) fn from_stationary_relax(
        state: &MagnetizationStateArtifact,
        plan: &FemPlanIR,
        completion: &fullmag_ir::StageCompletionIR,
    ) -> Result<Self, String> {
        let relax = plan.relaxation.as_ref().ok_or("missing FEM relaxation plan")?;
        crate::accepted_field_materialization_worker::validate_completion(completion)
            .map_err(|error| error.to_string())?;
        let geometry = fullmag_ir::native_indexed_geometry::fem_native_indexed_geometry_sha256(
            &plan.mesh.nodes, &plan.mesh.cells,
        )?;
        let initial_matches = if plan.is_p2_magnetization() {
            let space = fullmag_runner::p2_magnetization_space(&plan.mesh)
                .map_err(|error| error.to_string())?;
            space.expand_initial(&plan.initial_magnetization)
                .map_err(|error| error.to_string())? == state.values
        } else {
            plan.fe_order == 1 && state.values == plan.initial_magnetization
        };
        if !initial_matches
            || plan.time_stage.study_kind != fullmag_ir::StudyKindIR::Relaxation
            || plan.time_stage.static_field_probe.is_some()
            || state.step != 0
            || !state.time_s.is_finite() || state.time_s < 0.0
            || state.time_s.to_bits() != plan.time_stage.start_time_s.to_bits()
            || state.solver_dt_s.to_bits() != 0
            || state.native_state_snapshot.as_ref()
                .and_then(|r| r.native_indexed_geometry_sha256.as_deref()) != Some(geometry.as_str())
            || state.provenance.get("execution_mode").and_then(Value::as_str) != Some("strict")
            || state.provenance.get("requested_energy_minimizer").and_then(Value::as_str)
                != Some(relax.algorithm.as_str())
            || state.provenance.get("fem_gpu_execution_receipt").is_some_and(|v| !v.is_null())
            || !completion.converged
            || completion.reason != Some(fullmag_ir::StageStopReason::Torque)
            || completion.threshold != relax.torque_tolerance_apm()
        {
            return Err("FEM Relax step zero requires the unchanged certified initial state".into());
        }
        validate_native_minimizer(&state.provenance)?;
        Self::from_native_snapshot(state, None, None)
    }

    fn from_native_snapshot(
        state: &MagnetizationStateArtifact,
        probe: Option<&AcceptedFemStaticProbe>,
        dt_seconds: Option<f64>,
    ) -> Result<Self, String> {
        let order = state.layout.get("fe_order").and_then(Value::as_u64);
        if state.layout.get("backend").and_then(Value::as_str) != Some("fem")
            || !matches!(order, Some(1 | 2))
            || state
                .layout
                .get("n_nodes")
                .and_then(Value::as_u64)
                .and_then(|count| usize::try_from(count).ok())
                != Some(state.values.len())
        {
            return Err("accepted FEM CPU state requires an identified H1 coefficient layout".into());
        }
        let newton = state.provenance.get("requested_energy_minimizer").and_then(Value::as_str)
            == Some("tangent_newton");
        if newton && (order != Some(2) || state.solver_dt_s.to_bits() != 0) {
            return Err("Tangent Newton requires a static FEM P2 state".into());
        }
        if order == Some(2) {
            let formulation = p2_layout_formulation(&state.layout["p2_magnetization"])
                .ok_or("accepted P2 state requires an identified coefficient basis and formulation")?;
            if probe.is_some() || newton != (formulation == fullmag_ir::FemP2FormulationIR::LagrangeConsistent) {
                return Err("accepted P2 state differs from the native equilibrium formulation".into());
            }
        } else if fullmag_application::decode_magnetization_field_semantics(state)
            .map_err(|error| error.to_string())?
            .is_none()
        {
            return Err(
                "accepted FEM CPU state requires explicit H1/P1 field_semantics metadata".into(),
            );
        }
        if state
            .provenance
            .get("execution_engine")
            .and_then(Value::as_str)
            != Some("fem_cpu_native")
            || state
                .provenance
                .get("resolved_execution_engine")
                .and_then(Value::as_str)
                .is_some_and(|engine| engine != "fem_cpu_native")
            || state
                .provenance
                .get("resolved_fallback")
                .is_some_and(|fallback| !fallback.is_null())
            || state
                .provenance
                .get("lossy_fallback_used")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        {
            return Err("accepted FEM CPU state has non-native or fallback provenance".into());
        }
        if probe.is_some() && state.provenance.get("fem_gpu_execution_receipt")
            .is_some_and(|receipt| !receipt.is_null())
        {
            return Err("accepted FEM CPU probe cannot carry a GPU execution receipt".into());
        }

        let receipt = state
            .native_state_snapshot
            .as_ref()
            .ok_or_else(|| "accepted FEM CPU state has no native snapshot receipt".to_string())?;
        let map = state
            .native_node_map
            .as_ref()
            .ok_or_else(|| "accepted FEM CPU state has no native node map".to_string())?;
        receipt.validate_snapshot(state.step, state.time_s, state.solver_dt_s, &state.values)?;
        receipt.validate_node_map(Some(map))?;
        let native_node_map_sha256 = receipt
            .native_node_map_sha256
            .as_deref()
            .ok_or_else(|| "native snapshot receipt has no node-map digest".to_string())?;
        let native_indexed_geometry_sha256 = receipt
            .native_indexed_geometry_sha256
            .as_deref()
            .ok_or_else(|| "native snapshot receipt has no indexed-geometry digest".to_string())?;
        if !receipt.snapshot_solver_dt_s.is_finite()
            || !fullmag_quantities::is_canonical_sha256(&receipt.values_sha256)
            || !fullmag_quantities::is_canonical_sha256(native_node_map_sha256)
            || !fullmag_quantities::is_canonical_sha256(native_indexed_geometry_sha256)
        {
            return Err(
                "accepted FEM CPU final state requires a valid native time and canonical native digests".into(),
            );
        }
        if map.content_sha256()? != native_node_map_sha256 {
            return Err("native node map differs from its snapshot receipt".into());
        }

        let clock = ObservationClock {
            accepted_step: receipt.snapshot_step,
            time_seconds: receipt.snapshot_time_s,
            dt_seconds,
        };
        let digests = accepted_state_digests(
            clock,
            &[
                AcceptedPrimaryCarrier {
                    carrier_id: FEM_CPU_NATIVE_LOCAL_NODE_VALUES_CARRIER,
                    canonical_bytes: receipt.values_sha256.as_bytes(),
                },
                AcceptedPrimaryCarrier {
                    carrier_id: FEM_CPU_NATIVE_LOCAL_NODE_MAP_CARRIER,
                    canonical_bytes: native_node_map_sha256.as_bytes(),
                },
                AcceptedPrimaryCarrier {
                    carrier_id: FEM_CPU_NATIVE_INDEXED_GEOMETRY_CARRIER,
                    canonical_bytes: native_indexed_geometry_sha256.as_bytes(),
                },
            ],
        )
        .map_err(|error| error.to_string())?;
        let snapshot = Self {
            schema_version: FEM_CPU_ACCEPTED_STATE_SNAPSHOT_SCHEMA.into(),
            clock,
            values_sha256: receipt.values_sha256.clone(),
            native_node_map_sha256: native_node_map_sha256.into(),
            native_indexed_geometry_sha256: native_indexed_geometry_sha256.into(),
            clock_digest: digests.clock_digest,
            state_digest: digests.state_digest,
            primary_carrier_ids: FEM_CPU_PRIMARY_CARRIERS
                .iter()
                .map(|carrier| (*carrier).to_owned())
                .collect(),
        };
        snapshot.validate()?;
        Ok(snapshot)
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.schema_version != FEM_CPU_ACCEPTED_STATE_SNAPSHOT_SCHEMA
            || !fullmag_quantities::is_canonical_sha256(&self.values_sha256)
            || !fullmag_quantities::is_canonical_sha256(&self.native_node_map_sha256)
            || !fullmag_quantities::is_canonical_sha256(&self.native_indexed_geometry_sha256)
            || self.primary_carrier_ids
                != FEM_CPU_PRIMARY_CARRIERS
                    .iter()
                    .map(|carrier| (*carrier).to_owned())
                    .collect::<Vec<_>>()
        {
            return Err("invalid accepted FEM CPU state snapshot identity".into());
        }
        let digests = accepted_state_digests(
            self.clock,
            &[
                AcceptedPrimaryCarrier {
                    carrier_id: FEM_CPU_NATIVE_LOCAL_NODE_VALUES_CARRIER,
                    canonical_bytes: self.values_sha256.as_bytes(),
                },
                AcceptedPrimaryCarrier {
                    carrier_id: FEM_CPU_NATIVE_LOCAL_NODE_MAP_CARRIER,
                    canonical_bytes: self.native_node_map_sha256.as_bytes(),
                },
                AcceptedPrimaryCarrier {
                    carrier_id: FEM_CPU_NATIVE_INDEXED_GEOMETRY_CARRIER,
                    canonical_bytes: self.native_indexed_geometry_sha256.as_bytes(),
                },
            ],
        )
        .map_err(|error| error.to_string())?;
        if self.clock_digest != digests.clock_digest || self.state_digest != digests.state_digest {
            return Err("accepted FEM CPU state digest does not match its carriers".into());
        }
        Ok(())
    }

    pub(crate) fn to_accepted_state_ref(
        &self,
        run_id: &str,
        stage_id: &str,
        runtime_epoch: u64,
        domain_digest: &str,
        plan_digest: &str,
    ) -> Result<AcceptedStateRef, String> {
        self.validate()?;
        if domain_digest.is_empty() || plan_digest.is_empty() {
            return Err("accepted FEM CPU state requires domain and plan digests".into());
        }
        let identity = AcceptedStateId::from_canonical_state(
            run_id.to_owned(),
            Some(stage_id.to_owned()),
            self.clock,
            &[
                AcceptedPrimaryCarrier {
                    carrier_id: FEM_CPU_NATIVE_LOCAL_NODE_VALUES_CARRIER,
                    canonical_bytes: self.values_sha256.as_bytes(),
                },
                AcceptedPrimaryCarrier {
                    carrier_id: FEM_CPU_NATIVE_LOCAL_NODE_MAP_CARRIER,
                    canonical_bytes: self.native_node_map_sha256.as_bytes(),
                },
                AcceptedPrimaryCarrier {
                    carrier_id: FEM_CPU_NATIVE_INDEXED_GEOMETRY_CARRIER,
                    canonical_bytes: self.native_indexed_geometry_sha256.as_bytes(),
                },
            ],
            domain_digest.to_owned(),
            plan_digest.to_owned(),
        )
        .map_err(|error| error.to_string())?;
        Ok(AcceptedStateRef {
            id: identity,
            generation: AcceptedStateGeneration {
                runtime_epoch,
                accepted_revision: self.clock.accepted_step,
            },
        })
    }
}
