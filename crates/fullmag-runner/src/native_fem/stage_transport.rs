//! Rust-side adapter for the native CPU reciprocal transport torque callback.
//!
//! The callback owns one full FEM M2 solve per exact RK stage.  It publishes
//! the solver's raw Gilbert-form torque source in 1/s; the native backend
//! converts it once with the local damping before adding it to the LLG RHS
//! (0970 §2.6.2a) and keeps the attempt transaction separate from the
//! Oersted interaction.

use super::stage_coupled::{StageM2CoupledProvider, FEM_STAGE_TRANSPORT_OERSTED_CALLBACK_POLICY};
use super::steady_transport::{
    preflight_transport_plans, solve_native_fem_steady_transport,
    NativeFemSteadyTransportConstitutiveModel, NativeFemSteadyTransportGauge,
    NativeFemSteadyTransportRequest,
};
use super::PackedNativeMesh;
use crate::time_envelope::evaluate_time_envelope;
use crate::types::RunError;
use fullmag_fem_sys as ffi;
use fullmag_ir::{FemPlanIR, TimeEnvelopeIR, TransportCouplingIR};
use sha2::{Digest, Sha256};
use std::ffi::{c_char, c_void, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr;

pub(crate) const FEM_STAGE_TRANSPORT_CALLBACK_POLICY: &str = "fem_stage_transport_callback.v1";

pub(crate) fn plan_requests_stage_transport_callback(plan: &FemPlanIR) -> bool {
    plan.spin_transport_plans.iter().any(|transport| {
        transport.fem_tier2_broken_h1.is_none()
            && transport.resolved_coupling == TransportCouplingIR::Bidirectional
            && transport.fem_cpu_double.as_ref().is_some_and(|descriptor| {
                matches!(
                    descriptor.stage_coupling.as_str(),
                    FEM_STAGE_TRANSPORT_CALLBACK_POLICY
                        | FEM_STAGE_TRANSPORT_OERSTED_CALLBACK_POLICY
                ) && descriptor.torque_target.is_some()
            })
    })
}

/// Safe RAII wrapper around the native opaque persistent steady-transport
/// session handle.  Holds pre-packed static metadata and reusable output
/// buffers so RK substep evaluations never clone `MeshIR`, never re-import
/// `mfem::Mesh`, and reuse warm-started spin/coupled solutions.
struct PersistentSteadyTransportSession {
    handle: *mut ffi::fullmag_fem_steady_transport_session_v1,
    is_reciprocal_m2: bool,
    node_count: usize,
    constitutive_version: CString,
    operator_version: CString,
    physical_residual_version: CString,
    charge_attributes: Vec<u32>,
    charge_base_values: Vec<f64>,
    charge_scaled_values: Vec<f64>,
    spin_attributes: Vec<u32>,
    spin_values: Vec<f64>,
    // Reusable scratch output buffers (zero per-stage Vec allocation).
    electric_potential: Vec<f64>,
    charge_current: Vec<f64>,
    spin_potential: Vec<f64>,
    spin_current: Vec<f64>,
    torque: Vec<f64>,
    session_id: u64,
    charge_cache_hits: u64,
    charge_solve_count: u64,
    mesh_rebuild_count: u64,
    warm_start_hits: u64,
}

// SAFETY: The opaque C++ session has no thread-local affinity and is only
// accessed exclusively through `&mut self` inside `StageTransportProvider`
// (`Send` only, NOT `Sync`, matching `fullmag_fem.h` and `steady_transport.hpp`).
unsafe impl Send for PersistentSteadyTransportSession {}

impl Drop for PersistentSteadyTransportSession {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                ffi::fullmag_fem_steady_transport_session_destroy_v1(self.handle);
            }
            self.handle = ptr::null_mut();
        }
    }
}

enum SessionCreateOutcome {
    Ready(PersistentSteadyTransportSession),
    Unavailable,
}

impl PersistentSteadyTransportSession {
    fn try_create(request: &NativeFemSteadyTransportRequest) -> Result<SessionCreateOutcome, String> {
        let constitutive_version = CString::new(request.constitutive_version.as_str())
            .map_err(|_| "FEM steady transport constitutive_version contains NUL".to_string())?;
        let operator_version = CString::new(request.operator_version.as_str())
            .map_err(|_| "FEM steady transport operator_version contains NUL".to_string())?;
        let physical_residual_version = CString::new(request.physical_residual_version.as_str())
            .map_err(|_| "FEM steady transport physical_residual_version contains NUL".to_string())?;

        let packed_mesh = PackedNativeMesh::new(&request.mesh);
        let node_count = request.mesh.nodes.len();
        let charge_attributes: Vec<u32> = request.charge_dirichlet.iter().map(|e| e.0).collect();
        let charge_base_values: Vec<f64> = request.charge_dirichlet.iter().map(|e| e.1).collect();
        let charge_scaled_values = charge_base_values.clone();
        let spin_attributes: Vec<u32> = request.spin_dirichlet.iter().map(|e| e.0).collect();
        let spin_values: Vec<f64> = request
            .spin_dirichlet
            .iter()
            .flat_map(|e| e.1)
            .collect();
        let flat_m: Vec<f64> = request.magnetization.iter().flatten().copied().collect();
        let is_reciprocal_m2 =
            request.constitutive_model == NativeFemSteadyTransportConstitutiveModel::ReciprocalM2;

        let base = ffi::fullmag_fem_steady_transport_request_v1 {
            abi_version: ffi::FULLMAG_FEM_STEADY_TRANSPORT_ABI_VERSION,
            reserved_flags: 0,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_steady_transport_request_v1>() as u64,
            execution_lane: ffi::fullmag_fem_steady_transport_execution_lane::FULLMAG_FEM_STEADY_TRANSPORT_CPU_DOUBLE,
            interface_model: ffi::fullmag_fem_steady_transport_interface_model::FULLMAG_FEM_STEADY_TRANSPORT_TRANSPARENT_CONFORMING_H1,
            charge_gauge: match request.gauge {
                NativeFemSteadyTransportGauge::BoundaryReference => {
                    ffi::fullmag_fem_steady_transport_charge_gauge::FULLMAG_FEM_STEADY_TRANSPORT_BOUNDARY_REFERENCE
                }
                NativeFemSteadyTransportGauge::ZeroMeanPotential => {
                    ffi::fullmag_fem_steady_transport_charge_gauge::FULLMAG_FEM_STEADY_TRANSPORT_ZERO_MEAN_POTENTIAL
                }
            },
            constitutive_version: constitutive_version.as_ptr(),
            operator_version: operator_version.as_ptr(),
            physical_residual_version: physical_residual_version.as_ptr(),
            mesh: packed_mesh.descriptor(&request.mesh),
            charge_conductivity_spm_per_element: slice_const_ptr(
                &request.charge_conductivity_spm_per_element,
            ),
            charge_conductivity_spm_per_element_len: request
                .charge_conductivity_spm_per_element
                .len() as u64,
            magnetization_xyz: slice_const_ptr(&flat_m),
            magnetization_xyz_len: flat_m.len() as u64,
            sigma_s_spm: request.sigma_s_spm,
            polarization_p: request.polarization_p,
            theta_sh: request.theta_sh,
            lambda_sf_m: request.lambda_sf_m,
            has_lambda_j: i32::from(request.lambda_j_m.is_some()),
            lambda_j_m: request.lambda_j_m.unwrap_or(0.0),
            has_lambda_phi: i32::from(request.lambda_phi_m.is_some()),
            lambda_phi_m: request.lambda_phi_m.unwrap_or(0.0),
            gamma_e_per_ts: request.gamma_e_per_ts,
            saturation_magnetization_apm: request.saturation_magnetization_apm,
            relative_tolerance: request.relative_tolerance,
            absolute_tolerance: request.absolute_tolerance,
            maximum_iterations: request.maximum_iterations,
            charge_dirichlet_boundary_attributes: slice_const_ptr(&charge_attributes),
            charge_dirichlet_values_v: slice_const_ptr(&charge_base_values),
            charge_dirichlet_count: charge_attributes.len() as u64,
            spin_dirichlet_boundary_attributes: slice_const_ptr(&spin_attributes),
            spin_dirichlet_values_v: slice_const_ptr(&spin_values),
            spin_dirichlet_count: spin_attributes.len() as u64,
        };

        let create_req = ffi::fullmag_fem_steady_transport_session_create_request_v1 {
            abi_version: ffi::FULLMAG_FEM_STEADY_TRANSPORT_SESSION_ABI_VERSION,
            reserved_flags: 0,
            struct_size: std::mem::size_of::<
                ffi::fullmag_fem_steady_transport_session_create_request_v1,
            >() as u64,
            base,
            is_reciprocal_m2: u32::from(is_reciprocal_m2),
            reserved_model: 0,
            sigma_parallel_spm: request.sigma_parallel_spm.unwrap_or(0.0),
            sigma_perpendicular_spm: request.sigma_perpendicular_spm.unwrap_or(0.0),
            sigma_ahe_spm: request.sigma_ahe_spm.unwrap_or(0.0),
            session_flags: 0,
        };

        let mut handle: *mut ffi::fullmag_fem_steady_transport_session_v1 = ptr::null_mut();
        let mut error_buf = [0 as c_char; 256];
        let status = unsafe {
            ffi::fullmag_fem_steady_transport_session_create_v1(
                &create_req,
                &mut handle,
                error_buf.as_mut_ptr(),
                error_buf.len() as u64,
            )
        };
        if status == ffi::FULLMAG_FEM_ERR_UNAVAILABLE {
            return Ok(SessionCreateOutcome::Unavailable);
        }
        if status != ffi::FULLMAG_FEM_OK || handle.is_null() {
            let msg = unsafe { CStr::from_ptr(error_buf.as_ptr()) }
                .to_string_lossy()
                .into_owned();
            return Err(if msg.is_empty() {
                format!("steady transport session create failed with status {status}")
            } else {
                msg
            });
        }

        Ok(SessionCreateOutcome::Ready(Self {
            handle,
            is_reciprocal_m2,
            node_count,
            constitutive_version,
            operator_version,
            physical_residual_version,
            charge_attributes,
            charge_base_values,
            charge_scaled_values,
            spin_attributes,
            spin_values,
            electric_potential: vec![0.0; node_count],
            charge_current: vec![0.0; 3 * node_count],
            spin_potential: vec![0.0; 3 * node_count],
            spin_current: vec![0.0; 9 * node_count],
            torque: vec![0.0; 3 * node_count],
            session_id: 0,
            charge_cache_hits: 0,
            charge_solve_count: 0,
            mesh_rebuild_count: 0,
            warm_start_hits: 0,
        }))
    }

    fn evaluate(
        &mut self,
        request_template: &NativeFemSteadyTransportRequest,
        m_flat: &[f64],
        envelope_multiplier: f64,
    ) -> Result<&[f64], String> {
        if m_flat.len() != 3 * self.node_count {
            return Err(format!(
                "stage transport session magnetization length {} differs from 3 * node_count {}",
                m_flat.len(),
                3 * self.node_count
            ));
        }
        // Apply affine voltage envelope about the first electrode reference
        // without allocating or cloning MeshIR.
        let reference_v = self.charge_base_values.first().copied().unwrap_or(0.0);
        if !reference_v.is_finite() {
            return Err("stage transport charge reference is non-finite".into());
        }
        for (dst, &src) in self
            .charge_scaled_values
            .iter_mut()
            .zip(self.charge_base_values.iter())
        {
            let scaled = reference_v + envelope_multiplier * (src - reference_v);
            if !scaled.is_finite() {
                return Err("stage transport envelope produced a non-finite voltage drive".into());
            }
            *dst = scaled;
        }

        let base_req = ffi::fullmag_fem_steady_transport_request_v1 {
            abi_version: ffi::FULLMAG_FEM_STEADY_TRANSPORT_ABI_VERSION,
            reserved_flags: 0,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_steady_transport_request_v1>() as u64,
            execution_lane: ffi::fullmag_fem_steady_transport_execution_lane::FULLMAG_FEM_STEADY_TRANSPORT_CPU_DOUBLE,
            interface_model: ffi::fullmag_fem_steady_transport_interface_model::FULLMAG_FEM_STEADY_TRANSPORT_TRANSPARENT_CONFORMING_H1,
            charge_gauge: match request_template.gauge {
                NativeFemSteadyTransportGauge::BoundaryReference => {
                    ffi::fullmag_fem_steady_transport_charge_gauge::FULLMAG_FEM_STEADY_TRANSPORT_BOUNDARY_REFERENCE
                }
                NativeFemSteadyTransportGauge::ZeroMeanPotential => {
                    ffi::fullmag_fem_steady_transport_charge_gauge::FULLMAG_FEM_STEADY_TRANSPORT_ZERO_MEAN_POTENTIAL
                }
            },
            constitutive_version: self.constitutive_version.as_ptr(),
            operator_version: self.operator_version.as_ptr(),
            physical_residual_version: self.physical_residual_version.as_ptr(),
            mesh: unsafe { std::mem::zeroed() },
            charge_conductivity_spm_per_element: ptr::null(),
            charge_conductivity_spm_per_element_len: 0,
            magnetization_xyz: m_flat.as_ptr(),
            magnetization_xyz_len: m_flat.len() as u64,
            sigma_s_spm: request_template.sigma_s_spm,
            polarization_p: request_template.polarization_p,
            theta_sh: request_template.theta_sh,
            lambda_sf_m: request_template.lambda_sf_m,
            has_lambda_j: i32::from(request_template.lambda_j_m.is_some()),
            lambda_j_m: request_template.lambda_j_m.unwrap_or(0.0),
            has_lambda_phi: i32::from(request_template.lambda_phi_m.is_some()),
            lambda_phi_m: request_template.lambda_phi_m.unwrap_or(0.0),
            gamma_e_per_ts: request_template.gamma_e_per_ts,
            saturation_magnetization_apm: request_template.saturation_magnetization_apm,
            relative_tolerance: request_template.relative_tolerance,
            absolute_tolerance: request_template.absolute_tolerance,
            maximum_iterations: request_template.maximum_iterations,
            charge_dirichlet_boundary_attributes: slice_const_ptr(&self.charge_attributes),
            charge_dirichlet_values_v: slice_const_ptr(&self.charge_scaled_values),
            charge_dirichlet_count: self.charge_attributes.len() as u64,
            spin_dirichlet_boundary_attributes: slice_const_ptr(&self.spin_attributes),
            spin_dirichlet_values_v: slice_const_ptr(&self.spin_values),
            spin_dirichlet_count: self.spin_attributes.len() as u64,
        };

        let mut ffi_result = ffi::fullmag_fem_steady_transport_result_v1 {
            abi_version: ffi::FULLMAG_FEM_STEADY_TRANSPORT_ABI_VERSION,
            reserved_flags: 0,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_steady_transport_result_v1>() as u64,
            electric_potential_v: self.electric_potential.as_mut_ptr(),
            electric_potential_v_len: self.electric_potential.len() as u64,
            charge_current_density_xyz_apm2: self.charge_current.as_mut_ptr(),
            charge_current_density_xyz_apm2_len: self.charge_current.len() as u64,
            spin_potential_xyz_v: self.spin_potential.as_mut_ptr(),
            spin_potential_xyz_v_len: self.spin_potential.len() as u64,
            spin_current_tensor_row_major_qia_apm2: self.spin_current.as_mut_ptr(),
            spin_current_tensor_row_major_qia_apm2_len: self.spin_current.len() as u64,
            torque_xyz_per_s: self.torque.as_mut_ptr(),
            torque_xyz_len: self.torque.len() as u64,
            charge_converged: 0,
            charge_iterations: 0,
            charge_relative_residual: f64::NAN,
            net_boundary_current_a: f64::NAN,
            current_density_volume_average_apm2: [f64::NAN; 3],
            spin_converged: 0,
            spin_iterations: 0,
            spin_relative_residual: f64::NAN,
            boundary_spin_flux_a: [f64::NAN; 3],
            reaction_integral_a: [f64::NAN; 3],
            angular_momentum_balance_apm2: [f64::NAN; 3],
            torque_volume_average_per_s: [f64::NAN; 3],
            torque_l2_per_s: f64::NAN,
            error_message: [0; 256],
            diagnostics_json: [0; 1024],
        };

        let mut diag = ffi::fullmag_fem_steady_transport_session_diagnostics_v1 {
            abi_version: ffi::FULLMAG_FEM_STEADY_TRANSPORT_SESSION_ABI_VERSION,
            reserved_flags: 0,
            struct_size: std::mem::size_of::<
                ffi::fullmag_fem_steady_transport_session_diagnostics_v1,
            >() as u64,
            session_id: 0,
            charge_cache_hits: 0,
            charge_solve_count: 0,
            mesh_rebuild_count: 0,
            warm_start_iterations: 0,
            warm_start_used: 0,
            charge_scaled_from_cache: 0,
            reserved: 0,
            error_message: [0; 256],
        };

        let status = if self.is_reciprocal_m2 {
            let m2_req = ffi::fullmag_fem_steady_transport_m2_request_v1 {
                base: base_req,
                sigma_parallel_spm: request_template.sigma_parallel_spm.unwrap_or(0.0),
                sigma_perpendicular_spm: request_template.sigma_perpendicular_spm.unwrap_or(0.0),
                sigma_ahe_spm: request_template.sigma_ahe_spm.unwrap_or(0.0),
            };
            unsafe {
                ffi::fullmag_fem_steady_transport_session_evaluate_m2_v1(
                    self.handle,
                    &m2_req,
                    &mut ffi_result,
                    &mut diag,
                )
            }
        } else {
            unsafe {
                ffi::fullmag_fem_steady_transport_session_evaluate_v1(
                    self.handle,
                    &base_req,
                    &mut ffi_result,
                    &mut diag,
                )
            }
        };

        if status != ffi::FULLMAG_FEM_OK {
            let msg = unsafe { CStr::from_ptr(ffi_result.error_message.as_ptr()) }
                .to_string_lossy()
                .into_owned();
            return Err(if msg.is_empty() {
                format!("steady transport session evaluate failed with status {status}")
            } else {
                msg
            });
        }
        if ffi_result.charge_converged == 0 || ffi_result.spin_converged == 0 {
            return Err(
                "persistent FEM steady transport session returned success without converged solves"
                    .into(),
            );
        }
        if self.torque.iter().any(|value| !value.is_finite()) {
            return Err("stage transport session returned a non-finite torque field".into());
        }

        self.session_id = diag.session_id;
        self.charge_cache_hits = diag.charge_cache_hits;
        self.charge_solve_count = diag.charge_solve_count;
        self.mesh_rebuild_count = diag.mesh_rebuild_count;
        if diag.warm_start_used != 0 {
            self.warm_start_hits = self.warm_start_hits.saturating_add(1);
        }
        Ok(&self.torque)
    }

    fn invalidate_warm_start(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                ffi::fullmag_fem_steady_transport_session_invalidate_v1(self.handle);
            }
        }
    }
}

fn slice_const_ptr<T>(values: &[T]) -> *const T {
    if values.is_empty() {
        ptr::null()
    } else {
        values.as_ptr()
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub(crate) struct StageTransportObservation {
    pub stage_identity: u64,
    pub evaluation_time_s: f64,
    pub envelope_multiplier: f64,
    pub source_state_revision: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_state_digest: Option<String>,
    pub torque_sha256: String,
    pub torque_l2_per_s: f64,
}

pub(crate) struct StageTransportProvider {
    request_template: NativeFemSteadyTransportRequest,
    time_envelope: Option<TimeEnvelopeIR>,
    coupled_evaluator: Option<StageM2CoupledProvider>,
    persistent_session: Option<PersistentSteadyTransportSession>,
    session_unavailable: bool,
    attempt_active: bool,
    pending_observation: Option<StageTransportObservation>,
    accepted_observation: Option<StageTransportObservation>,
    last_observation: Option<StageTransportObservation>,
    begin_count: u64,
    commit_count: u64,
    rollback_count: u64,
    evaluate_count: u64,
}

impl StageTransportProvider {
    #[cfg(test)]
    pub(crate) fn from_plan(plan: &FemPlanIR) -> Result<Option<Self>, RunError> {
        Self::from_plan_with_coupled(plan, None)
    }

    pub(crate) fn from_plan_with_coupled(
        plan: &FemPlanIR,
        coupled_evaluator: Option<StageM2CoupledProvider>,
    ) -> Result<Option<Self>, RunError> {
        if !plan_requests_stage_transport_callback(plan) {
            return Ok(None);
        }
        let Some(prepared) = preflight_transport_plans(plan)?.into_iter().next() else {
            return Ok(None);
        };
        let Some(descriptor) = prepared.resolved.fem_cpu_double.as_ref() else {
            return Ok(None);
        };
        let is_combined = descriptor.stage_coupling == FEM_STAGE_TRANSPORT_OERSTED_CALLBACK_POLICY;
        if (!is_combined && descriptor.stage_coupling != FEM_STAGE_TRANSPORT_CALLBACK_POLICY)
            || descriptor.torque_target.is_none()
        {
            return Ok(None);
        }
        if is_combined && coupled_evaluator.is_none() {
            return Err(RunError {
                message: "combined FEM M2 stage transport callback was requested but its shared evaluator could not be materialized".into(),
            });
        }
        if prepared.request.constitutive_model
            != super::steady_transport::NativeFemSteadyTransportConstitutiveModel::ReciprocalM2
        {
            return Err(RunError {
                message: "stage transport callback requires a reciprocal FEM M2 request".into(),
            });
        }
        Ok(Some(Self::new(
            prepared.request,
            descriptor.time_envelope.clone(),
            coupled_evaluator,
        )))
    }

    fn new(
        request_template: NativeFemSteadyTransportRequest,
        time_envelope: Option<TimeEnvelopeIR>,
        coupled_evaluator: Option<StageM2CoupledProvider>,
    ) -> Self {
        Self {
            request_template,
            time_envelope,
            coupled_evaluator,
            persistent_session: None,
            session_unavailable: false,
            attempt_active: false,
            pending_observation: None,
            accepted_observation: None,
            last_observation: None,
            begin_count: 0,
            commit_count: 0,
            rollback_count: 0,
            evaluate_count: 0,
        }
    }

    pub(super) fn for_observation(&self) -> Self {
        Self::new(
            self.request_template.clone(),
            self.time_envelope.clone(),
            self.coupled_evaluator.as_ref().map(StageM2CoupledProvider::for_observation),
        )
    }

    pub(super) fn shared_source(&self) -> Option<StageM2CoupledProvider> {
        self.coupled_evaluator.clone()
    }

    pub(crate) fn callback(&mut self) -> ffi::fullmag_fem_stage_transport_callback_v1 {
        ffi::fullmag_fem_stage_transport_callback_v1 {
            abi_version: ffi::FULLMAG_FEM_STAGE_TRANSPORT_CALLBACK_ABI_VERSION,
            reserved_flags: 0,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_stage_transport_callback_v1>() as u64,
            user_data: self as *mut Self as *mut c_void,
            evaluate: Some(Self::evaluate_callback),
            begin_attempt: Some(Self::begin_attempt_callback),
            commit_attempt: Some(Self::commit_attempt_callback),
            rollback_attempt: Some(Self::rollback_attempt_callback),
        }
    }

    pub(crate) fn telemetry(&self) -> serde_json::Value {
        let policy = if self.coupled_evaluator.is_some() {
            FEM_STAGE_TRANSPORT_OERSTED_CALLBACK_POLICY
        } else {
            FEM_STAGE_TRANSPORT_CALLBACK_POLICY
        };
        serde_json::json!({
            "schema": "fem_stage_transport_callback.v1",
            "policy": policy,
            "device_lane": "cpu_native",
            "begin_count": self.begin_count,
            "commit_count": self.commit_count,
            "rollback_count": self.rollback_count,
            "evaluate_count": self.evaluate_count,
            "accepted_observation": self.accepted_observation,
            "last_observation": self.last_observation,
            "shared_evaluator": self.coupled_evaluator.as_ref().map(StageM2CoupledProvider::telemetry),
            "persistent_session_active": self.persistent_session.is_some(),
            "session_id": self.persistent_session.as_ref().map(|s| s.session_id),
            "session_charge_cache_hits": self.persistent_session.as_ref().map_or(0, |s| s.charge_cache_hits),
            "session_charge_solve_count": self.persistent_session.as_ref().map_or(0, |s| s.charge_solve_count),
            "session_mesh_rebuild_count": self.persistent_session.as_ref().map_or(0, |s| s.mesh_rebuild_count),
            "session_warm_start_hits": self.persistent_session.as_ref().map_or(0, |s| s.warm_start_hits),
        })
    }

    fn evaluate(
        &mut self,
        m_xyz: *const f64,
        m_xyz_len: u64,
        evaluation_time_s: f64,
        stage_identity: u64,
        out_torque_xyz_per_s: *mut f64,
        out_torque_xyz_len: u64,
        out_source_state_revision: *mut u64,
    ) -> Result<(), String> {
        if !evaluation_time_s.is_finite() {
            return Err("stage transport evaluation time is non-finite".into());
        }
        if m_xyz_len == 0 || m_xyz_len % 3 != 0 {
            return Err(
                "stage transport magnetization length must be a non-zero xyz multiple".into(),
            );
        }
        if out_torque_xyz_len != m_xyz_len {
            return Err(format!(
                "stage transport output length {} differs from magnetization length {}",
                out_torque_xyz_len, m_xyz_len
            ));
        }
        if m_xyz.is_null() || out_torque_xyz_per_s.is_null() || out_source_state_revision.is_null()
        {
            return Err("stage transport callback received a null data pointer".into());
        }
        let m_flat = unsafe { std::slice::from_raw_parts(m_xyz, m_xyz_len as usize) };
        if m_flat.iter().any(|value| !value.is_finite()) {
            return Err("stage transport magnetization contains a non-finite value".into());
        }
        let (
            flat_torque,
            envelope_multiplier,
            source_state_revision,
            source_state_digest,
            torque_sha256,
        ) = if let Some(coupled) = self.coupled_evaluator.as_ref() {
            let magnetization = m_flat
                .chunks_exact(3)
                .map(|chunk| [chunk[0], chunk[1], chunk[2]])
                .collect::<Vec<_>>();
            let evaluation = coupled.evaluate(&magnetization, evaluation_time_s, stage_identity)?;
            (
                evaluation.torque_xyz_per_s,
                evaluation.envelope_multiplier,
                evaluation.source_state_revision,
                Some(evaluation.source_state_digest),
                evaluation.torque_sha256,
            )
        } else {
            let envelope_multiplier = self
                .time_envelope
                .as_ref()
                .map(|envelope| evaluate_time_envelope(envelope, evaluation_time_s))
                .transpose()?
                .unwrap_or(1.0);
            if !envelope_multiplier.is_finite() {
                return Err(
                    "stage transport time envelope evaluated to a non-finite multiplier".into(),
                );
            }
            // Lazily create the persistent C++ session once per provider so
            // mesh import, FE spaces, and torque mass matrix are built ONCE.
            if self.persistent_session.is_none() && !self.session_unavailable {
                match PersistentSteadyTransportSession::try_create(&self.request_template)? {
                    SessionCreateOutcome::Ready(session) => {
                        self.persistent_session = Some(session);
                    }
                    SessionCreateOutcome::Unavailable => {
                        self.session_unavailable = true;
                    }
                }
            }
            let flat_torque = if let Some(session) = self.persistent_session.as_mut() {
                session
                    .evaluate(&self.request_template, m_flat, envelope_multiplier)?
                    .to_vec()
            } else {
                // Fallback to one-shot C ABI when persistent session is unavailable.
                let magnetization = m_flat
                    .chunks_exact(3)
                    .map(|chunk| [chunk[0], chunk[1], chunk[2]])
                    .collect::<Vec<_>>();
                let mut request = self.request_template.clone();
                request.magnetization = magnetization;
                apply_charge_source_envelope(&mut request.charge_dirichlet, envelope_multiplier)?;
                let result =
                    solve_native_fem_steady_transport(&request).map_err(|error| error.message)?;
                if result.torque_xyz_per_s.len() * 3 != m_xyz_len as usize
                    || result
                        .torque_xyz_per_s
                        .iter()
                        .flatten()
                        .any(|value| !value.is_finite())
                {
                    return Err("stage transport solve returned an invalid torque field".into());
                }
                result
                    .torque_xyz_per_s
                    .iter()
                    .flatten()
                    .copied()
                    .collect::<Vec<_>>()
            };
            let source_state_revision = if envelope_has_discontinuity_at(
                self.time_envelope.as_ref(),
                evaluation_time_s,
            ) {
                0
            } else {
                let rev = source_state_revision(
                    &self.request_template.constitutive_version,
                    evaluation_time_s,
                    stage_identity,
                    envelope_multiplier,
                );
                if rev == 0 { 1 } else { rev }
            };
            let torque_sha256 = sha256_f64_slice(&flat_torque);
            (
                flat_torque,
                envelope_multiplier,
                source_state_revision,
                None,
                torque_sha256,
            )
        };
        let torque_l2_per_s = flat_torque
            .iter()
            .map(|value| value * value)
            .sum::<f64>()
            .sqrt();
        unsafe {
            ptr::copy_nonoverlapping(
                flat_torque.as_ptr(),
                out_torque_xyz_per_s,
                flat_torque.len(),
            );
            *out_source_state_revision = source_state_revision;
        }
        let observation = StageTransportObservation {
            stage_identity,
            evaluation_time_s,
            envelope_multiplier,
            source_state_revision,
            source_state_digest,
            torque_sha256,
            torque_l2_per_s,
        };
        self.last_observation = Some(observation.clone());
        self.pending_observation = Some(observation);
        self.evaluate_count = self.evaluate_count.saturating_add(1);
        Ok(())
    }

    fn begin_attempt(
        &mut self,
        target_step: u64,
        attempt_identity: u64,
        time_start_s: f64,
        dt_seconds: f64,
    ) -> Result<(), String> {
        if self.attempt_active {
            return Err("stage transport attempt is already active".into());
        }
        if !time_start_s.is_finite() || !dt_seconds.is_finite() || dt_seconds <= 0.0 {
            return Err("stage transport attempt carries invalid time or dt".into());
        }
        let _ = (target_step, attempt_identity);
        self.attempt_active = true;
        self.pending_observation = None;
        self.begin_count = self.begin_count.saturating_add(1);
        Ok(())
    }

    fn commit_attempt(&mut self) -> Result<(), String> {
        if !self.attempt_active {
            return Err("stage transport commit has no active attempt".into());
        }
        let observation = self
            .pending_observation
            .take()
            .ok_or_else(|| "stage transport commit has no evaluated stage".to_string())?;
        self.accepted_observation = Some(observation);
        self.attempt_active = false;
        self.commit_count = self.commit_count.saturating_add(1);
        Ok(())
    }

    fn rollback_attempt(&mut self) -> Result<(), String> {
        if !self.attempt_active {
            return Err("stage transport rollback has no active attempt".into());
        }
        self.pending_observation = None;
        self.attempt_active = false;
        self.rollback_count = self.rollback_count.saturating_add(1);
        if let Some(session) = self.persistent_session.as_mut() {
            session.invalidate_warm_start();
        }
        Ok(())
    }

    unsafe extern "C" fn evaluate_callback(
        user_data: *mut c_void,
        m_xyz: *const f64,
        m_xyz_len: u64,
        evaluation_time_s: f64,
        stage_identity: u64,
        out_torque_xyz_per_s: *mut f64,
        out_torque_xyz_len: u64,
        out_source_state_revision: *mut u64,
        error_message: *mut c_char,
        error_message_capacity: u64,
    ) -> i32 {
        let result = catch_unwind(AssertUnwindSafe(|| {
            if user_data.is_null() {
                return Err("stage transport evaluate user_data is null".to_string());
            }
            (*user_data.cast::<Self>()).evaluate(
                m_xyz,
                m_xyz_len,
                evaluation_time_s,
                stage_identity,
                out_torque_xyz_per_s,
                out_torque_xyz_len,
                out_source_state_revision,
            )
        }));
        finish_callback(result, error_message, error_message_capacity)
    }

    unsafe extern "C" fn begin_attempt_callback(
        user_data: *mut c_void,
        target_step: u64,
        attempt_identity: u64,
        time_start_s: f64,
        dt_seconds: f64,
        error_message: *mut c_char,
        error_message_capacity: u64,
    ) -> i32 {
        let result = catch_unwind(AssertUnwindSafe(|| {
            if user_data.is_null() {
                return Err("stage transport begin user_data is null".to_string());
            }
            (*user_data.cast::<Self>()).begin_attempt(
                target_step,
                attempt_identity,
                time_start_s,
                dt_seconds,
            )
        }));
        finish_callback(result, error_message, error_message_capacity)
    }

    unsafe extern "C" fn commit_attempt_callback(
        user_data: *mut c_void,
        _target_step: u64,
        _attempt_identity: u64,
        _time_start_s: f64,
        _dt_seconds: f64,
        error_message: *mut c_char,
        error_message_capacity: u64,
    ) -> i32 {
        let result = catch_unwind(AssertUnwindSafe(|| {
            if user_data.is_null() {
                return Err("stage transport commit user_data is null".to_string());
            }
            (*user_data.cast::<Self>()).commit_attempt()
        }));
        finish_callback(result, error_message, error_message_capacity)
    }

    unsafe extern "C" fn rollback_attempt_callback(
        user_data: *mut c_void,
        _target_step: u64,
        _attempt_identity: u64,
        _time_start_s: f64,
        _dt_seconds: f64,
        error_message: *mut c_char,
        error_message_capacity: u64,
    ) -> i32 {
        let result = catch_unwind(AssertUnwindSafe(|| {
            if user_data.is_null() {
                return Err("stage transport rollback user_data is null".to_string());
            }
            (*user_data.cast::<Self>()).rollback_attempt()
        }));
        finish_callback(result, error_message, error_message_capacity)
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

fn source_state_revision(
    constitutive_version: &str,
    evaluation_time_s: f64,
    stage_identity: u64,
    envelope_multiplier: f64,
) -> u64 {
    let mut hasher = Sha256::new();
    hasher.update(constitutive_version.as_bytes());
    hasher.update(evaluation_time_s.to_le_bytes());
    hasher.update(stage_identity.to_le_bytes());
    hasher.update(envelope_multiplier.to_le_bytes());
    let digest = hasher.finalize();
    u64::from_le_bytes(
        digest[..8]
            .try_into()
            .expect("sha256 prefix has eight bytes"),
    )
}

pub(crate) fn apply_charge_source_envelope(
    charge_dirichlet: &mut [(u32, f64)],
    envelope_multiplier: f64,
) -> Result<(), String> {
    if !envelope_multiplier.is_finite() {
        return Err("stage transport envelope produced a non-finite multiplier".into());
    }
    let reference_potential_v = charge_dirichlet
        .first()
        .map(|(_, value)| *value)
        .unwrap_or(0.0);
    if !reference_potential_v.is_finite() {
        return Err("stage transport charge reference is non-finite".into());
    }
    for (_, value) in charge_dirichlet {
        *value = reference_potential_v + envelope_multiplier * (*value - reference_potential_v);
        if !value.is_finite() {
            return Err("stage transport envelope produced a non-finite voltage drive".into());
        }
    }
    Ok(())
}

fn sha256_f64_slice(values: &[f64]) -> String {
    let mut hasher = Sha256::new();
    for value in values {
        hasher.update(value.to_le_bytes());
    }
    format!("{:x}", hasher.finalize())
}

fn finish_callback(
    result: Result<Result<(), String>, Box<dyn std::any::Any + Send>>,
    error_message: *mut c_char,
    error_message_capacity: u64,
) -> i32 {
    match result {
        Ok(Ok(())) => 0,
        Ok(Err(error)) => {
            write_error(error_message, error_message_capacity, &error);
            -1
        }
        Err(_) => {
            write_error(
                error_message,
                error_message_capacity,
                "panic in stage transport callback",
            );
            -1
        }
    }
}

fn write_error(error_message: *mut c_char, capacity: u64, error: &str) {
    if error_message.is_null() || capacity == 0 {
        return;
    }
    let bytes = error.as_bytes();
    let limit = (capacity as usize).saturating_sub(1);
    let length = bytes.len().min(limit);
    unsafe {
        ptr::copy_nonoverlapping(bytes.as_ptr().cast::<c_char>(), error_message, length);
        *error_message.add(length) = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::{
        apply_charge_source_envelope, envelope_has_discontinuity_at,
        solve_native_fem_steady_transport, StageTransportProvider,
    };
    use fullmag_ir::{TimeEnvelopeIR, TimeEnvelopePointIR};

    #[test]
    fn source_envelope_scales_voltage_differences_about_reference() {
        let mut values = vec![(11_u32, 2.0), (12_u32, 5.0), (13_u32, -1.0)];
        apply_charge_source_envelope(&mut values, 0.25).expect("finite envelope");
        assert_eq!(values, vec![(11, 2.0), (12, 2.75), (13, 1.25)]);
    }

    #[test]
    fn discontinuity_detector_flags_pulse_and_pwl_jumps() {
        let pulse = TimeEnvelopeIR::Pulse {
            amplitude: 1.0,
            t_on_s: 1.0e-9,
            t_off_s: 2.0e-9,
        };
        assert!(envelope_has_discontinuity_at(Some(&pulse), 1.0e-9));
        assert!(envelope_has_discontinuity_at(Some(&pulse), 2.0e-9));
        assert!(!envelope_has_discontinuity_at(Some(&pulse), 1.5e-9));

        let pwl_jump = TimeEnvelopeIR::PiecewiseLinear {
            points: vec![
                TimeEnvelopePointIR {
                    time_s: 0.0,
                    value: 0.0,
                },
                TimeEnvelopePointIR {
                    time_s: 1.0e-9,
                    value: 0.0,
                },
                TimeEnvelopePointIR {
                    time_s: 1.0e-9,
                    value: 1.0,
                },
            ],
        };
        assert!(envelope_has_discontinuity_at(Some(&pwl_jump), 1.0e-9));
        assert!(!envelope_has_discontinuity_at(Some(&pwl_jump), 0.5e-9));
    }

    #[test]
    fn stage_transport_provider_uses_persistent_session_with_exact_cold_parity() {
        let mut plan = super::super::steady_transport::test_reciprocal_m2_oersted_stage_plan();
        // Switch coupling to standalone stage transport callback so the provider
        // exercises PersistentSteadyTransportSession directly.
        for transport in &mut plan.spin_transport_plans {
            if let Some(desc) = transport.fem_cpu_double.as_mut() {
                desc.oersted_source_bound = false;
                desc.stage_coupling = super::FEM_STAGE_TRANSPORT_CALLBACK_POLICY.into();
            }
        }
        let mut provider = StageTransportProvider::from_plan(&plan)
            .expect("stage transport provider preflight")
            .expect("plan must materialize stage transport provider");
        let n_nodes = provider.request_template.mesh.nodes.len();
        let mut m_flat: Vec<f64> = provider
            .request_template
            .magnetization
            .iter()
            .flatten()
            .copied()
            .collect();
        let mut torque_session = vec![0.0_f64; 3 * n_nodes];
        let mut rev = 0_u64;

        provider
            .begin_attempt(1, 0, 0.0, 1.0e-13)
            .expect("begin attempt 1");
        provider
            .evaluate(
                m_flat.as_ptr(),
                m_flat.len() as u64,
                0.0,
                1,
                torque_session.as_mut_ptr(),
                torque_session.len() as u64,
                &mut rev,
            )
            .expect("first persistent session evaluate");
        assert_ne!(rev, 0);

        // Rotate magnetization slightly for a second RK substep.
        let theta = 1.0e-3_f64;
        for chunk in m_flat.chunks_exact_mut(3) {
            let (mx, my, mz) = (chunk[0], chunk[1], chunk[2]);
            let nx = mx * theta.cos() - my * theta.sin();
            let ny = mx * theta.sin() + my * theta.cos();
            let norm = (nx * nx + ny * ny + mz * mz).sqrt();
            chunk[0] = nx / norm;
            chunk[1] = ny / norm;
            chunk[2] = mz / norm;
        }
        provider
            .evaluate(
                m_flat.as_ptr(),
                m_flat.len() as u64,
                0.5e-13,
                2,
                torque_session.as_mut_ptr(),
                torque_session.len() as u64,
                &mut rev,
            )
            .expect("second persistent session evaluate");
        provider.commit_attempt().expect("commit attempt 1");

        // Compare against cold one-shot solve at the rotated magnetization.
        let mut cold_req = provider.request_template.clone();
        cold_req.magnetization = m_flat
            .chunks_exact(3)
            .map(|c| [c[0], c[1], c[2]])
            .collect();
        let envelope_multiplier = provider
            .time_envelope
            .as_ref()
            .map(|env| crate::time_envelope::evaluate_time_envelope(env, 0.5e-13))
            .transpose()
            .expect("envelope")
            .unwrap_or(1.0);
        apply_charge_source_envelope(&mut cold_req.charge_dirichlet, envelope_multiplier)
            .expect("apply envelope");
        let cold_res = solve_native_fem_steady_transport(&cold_req).expect("cold one-shot solve");
        let cold_flat: Vec<f64> = cold_res
            .torque_xyz_per_s
            .iter()
            .flatten()
            .copied()
            .collect();
        let mut max_diff = 0.0_f64;
        let mut max_ref = 1.0_f64;
        for (&a, &b) in torque_session.iter().zip(cold_flat.iter()) {
            max_diff = max_diff.max((a - b).abs());
            max_ref = max_ref.max(b.abs());
        }
        assert!(
            max_diff <= 1.0e-11 * max_ref,
            "persistent session torque diverged from cold one-shot: max_diff={max_diff} max_ref={max_ref}"
        );

        let telemetry = provider.telemetry();
        assert_eq!(telemetry["persistent_session_active"], true);
        assert_eq!(telemetry["session_mesh_rebuild_count"], 0);
        assert_eq!(telemetry["evaluate_count"], 2);

        // Verify rollback invalidates warm-start cleanly and still converges identically.
        provider
            .begin_attempt(2, 0, 1.0e-13, 1.0e-13)
            .expect("begin attempt 2");
        provider
            .rollback_attempt()
            .expect("rollback attempt 2 invalidates warm-start");
        let mut torque_after_rollback = vec![0.0_f64; 3 * n_nodes];
        provider
            .begin_attempt(2, 1, 1.0e-13, 0.5e-13)
            .expect("begin retry attempt");
        provider
            .evaluate(
                m_flat.as_ptr(),
                m_flat.len() as u64,
                0.5e-13,
                3,
                torque_after_rollback.as_mut_ptr(),
                torque_after_rollback.len() as u64,
                &mut rev,
            )
            .expect("evaluate after rollback");
        for (&a, &b) in torque_after_rollback.iter().zip(cold_flat.iter()) {
            assert!(
                (a - b).abs() <= 1.0e-11 * max_ref,
                "post-rollback torque mismatch: {} vs {}",
                a,
                b
            );
        }
    }
}
