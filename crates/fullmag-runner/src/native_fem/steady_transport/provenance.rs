use crate::types::{RunError, TransportExecutionProvenance};
use fullmag_ir::ResolvedSpinTransportPlanIR;

impl TransportExecutionProvenance {
    /// Record the stage realization after the enclosing native run succeeds.
    pub(crate) fn record_fem_oersted_stage_execution(&mut self, execution_engine: &str) {
        if execution_engine == fullmag_engine::fem::FemBackendId::GpuNative.provenance_name()
            && self.stage_coupling == super::super::stage_oersted::FEM_STAGE_OERSTED_CALLBACK_POLICY
        {
            self.stage_coupling = "fem_gpu_scaled_oersted_basis.v1".into();
        }
    }
}

pub(super) fn transport_provenance(
    resolved: &ResolvedSpinTransportPlanIR,
) -> Result<TransportExecutionProvenance, RunError> {
    let descriptor = resolved.fem_cpu_double.as_ref().ok_or_else(|| RunError {
        message: format!(
            "FEM spin transport '{}' lacks provenance descriptor",
            resolved.module_id
        ),
    })?;
    Ok(TransportExecutionProvenance {
        module_id: resolved.module_id.clone(),
        current_source_id: resolved.current_source_id.clone(),
        requested_discretization: format!("{:?}", resolved.requested_execution.discretization)
            .to_ascii_lowercase(),
        requested_device: format!("{:?}", resolved.requested_execution.device).to_ascii_lowercase(),
        requested_precision: format!("{:?}", resolved.requested_execution.precision)
            .to_ascii_lowercase(),
        requested_execution_mode: format!("{:?}", resolved.requested_execution.execution_mode)
            .to_ascii_lowercase(),
        resolved_discretization: "fem".into(),
        resolved_device: "cpu".into(),
        resolved_precision: "double".into(),
        resolved_execution_mode: "strict".into(),
        runtime_family: "fullmag_fem".into(),
        runtime_id: "fullmag_fem_managed".into(),
        engine_id: "fem_cpu_native".into(),
        charge_solver_engine: descriptor.resolved_charge_engine.clone(),
        spin_solver_engine: descriptor.resolved_spin_engine.clone(),
        constitutive_version: resolved.constitutive_version.clone(),
        operator_version: resolved.operator_version.clone(),
        physical_residual_version: resolved.physical_residual_version.clone(),
        charge_operator_version: None,
        spin_operator_version: None,
        interface_formula_versions: Vec::new(),
        torque_formula_version: descriptor
            .torque_target
            .as_ref()
            .map(|target| target.formula_version.clone()),
        interface_realization: descriptor.interface_realization.clone(),
        stage_coupling: descriptor.stage_coupling.clone(),
        capability_status: descriptor.capability_status.clone(),
        implementation_state: descriptor.implementation_state.clone(),
        validation_state: descriptor.validation_state.clone(),
        validation_scope: descriptor.validation_scope.clone(),
        inserted_default_boundaries: resolved.inserted_default_boundaries.clone(),
        charge_domain: descriptor.charge_domain.clone(),
        spin_domain: descriptor.spin_domain.clone(),
        charge_insulating_boundaries: descriptor.charge_insulating_boundaries.clone(),
        spin_insulating_boundaries: descriptor.spin_insulating_boundaries.clone(),
        interfaces: descriptor.interfaces.clone(),
        torque_target: descriptor.torque_target.clone(),
        fdm_interfaces: Vec::new(),
        fdm_torque_target_cells: Vec::new(),
        fallback: None,
        degradation: None,
        oersted_source_kind: None,
        oersted_source_current_sha256: None,
        oersted_mesh_source_sha256: None,
        oersted_field_sha256: None,
        conservative_current_view_identity_digest: None,
        conservative_current_balance_certificate_digest: None,
        stage_cache_policy: None,
        stage_cache_key_digest: None,
        stage_cache_last_observation: None,
        stage_cache_hit_count: None,
        stage_cache_miss_count: None,
        stage_cache_invalidation_count: None,
    })
}
