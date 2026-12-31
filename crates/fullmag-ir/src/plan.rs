#[allow(unused_imports)]
use crate::{
    AdaptiveTimeStepIR, AntennaSpatialProfileIR, BackendTarget, CurrentModuleIR, DomainFrameIR,
    EigenDampingPolicyIR, EigenNormalizationIR, EigenOperatorConfigIR, EigenTargetIR,
    EquilibriumSourceIR, ExchangeBoundaryCondition, ExecutionMode, ExecutionPrecision,
    FdmDemagPeriodicityIR, FdmMultilayerPlanIR, FdmPeriodicityIR, FdmPrecisionPolicyIR,
    FdmProjectionPolicyIR, FemConnectivityIR, FemDomainMeshAssetIR, FemLinearSolverPolicy,
    FemSharedDomainBuildReportIR, FieldRefreshPolicyIR, FieldTargetIR, FieldTimeOriginIR,
    FrequencyExcitationIR, FrequencyResponseNormalizationIR, FrequencySweepIR, GeometryEntryIR,
    IntegratorChoice, KSamplingIR, MagnetostrictionLawIR, MaterialFieldLocationIR, MaterialIR,
    MaterialParameterNameIR, MechanicalBoundaryConditionIR, MechanicalLoadIR, MeshIR,
    ModeTrackingIR, OerstedRealization, OutputIR, PrescribedSotV1DriveIR, RegionRefIR,
    RegionalFieldDriveIR, RelaxStopIR, RelaxationAlgorithmIR, ResolvedChargeTransportPlanIR,
    ResolvedFdmGpuChargeTransportIR, ResolvedPeriodicImagesIR, ResolvedSpinTransportPlanIR,
    SeedPolicy, SolvedAntennaDriveIR, SpinWaveBoundaryConditionIR, StudyKindIR, ThermalSeedConfig,
    TimeDependenceIR, TimeEnvelopeIR,
};
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExecutionPlanSummary {
    pub requested_backend: BackendTarget,
    pub resolved_backend: BackendTarget,
    pub execution_mode: ExecutionMode,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ExecutionPlanIR {
    pub common: CommonPlanMeta,
    pub backend_plan: BackendPlanIR,
    pub output_plan: OutputPlanIR,
    pub provenance: ProvenancePlanIR,
}

impl ExecutionPlanIR {
    pub fn hysteresis_supervisor(&self) -> Option<&crate::PlannedHysteresisSupervisorIR> {
        self.provenance.hysteresis_supervisor.as_ref()
    }

    pub fn supervisor_ring_buffer_slot_count(&self) -> u32 {
        self.provenance
            .hysteresis_supervisor
            .as_ref()
            .map_or(0, |plan| plan.ring_buffer_slot_count)
    }

    pub fn supervisor_needs_thermal_prealloc(&self) -> bool {
        self.provenance
            .hysteresis_supervisor
            .as_ref()
            .is_some_and(|plan| plan.needs_thermal_prealloc)
    }
}

pub const ANTENNA_FIELD_SOLVE_PLAN_SCHEMA_VERSION: &str = "antenna_field_solve_plan.v1";

/// FEM conductor-only payload owned by an antenna field precomputation stage.
///
/// This is deliberately smaller than [`FemPlanIR`]: it has no magnetization,
/// material-energy, time-integrator, or relaxation state and therefore cannot
/// be executed by an LLG runner accidentally.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AntennaConductorFemPlanIR {
    pub mesh_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh_source: Option<String>,
    pub mesh: MeshIR,
    pub object_segments: Vec<FemObjectSegmentIR>,
    pub mesh_parts: Vec<FemMeshPartIR>,
    pub fe_order: u32,
    pub hmax: f64,
    pub charge_transport_plans: Vec<ResolvedChargeTransportPlanIR>,
    pub oersted_realization: OerstedRealization,
}

/// Explicit carrier on which the per-ampere antenna field is evaluated.
/// It is independent from the conductor mesh carrying electric potential and
/// current density.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AntennaFieldSamplingPlanIR {
    pub domain: FieldTargetIR,
    pub carrier_kind: String,
    pub location: String,
    pub topology_digest: String,
    pub positions_xyz_m: Vec<[f64; 3]>,
    /// Full connectivity of the sampling carrier when it is available.
    ///
    /// Older serialized plans omitted this field; an empty connectivity keeps
    /// those plans readable but prevents FEM element interpolation at runtime.
    #[serde(default = "crate::FemConnectivityIR::empty")]
    pub cells: FemConnectivityIR,
}

pub const ANTENNA_RETAINED_CURRENT_FIELD_PLAN_SCHEMA: &str = "antenna_retained_current_field_plan.v1";

/// Unauthenticated H-only intent. Durable preparation must load and bind the parent source.
/// There is deliberately no source mesh, RT0 data or native preparation certificate here.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AntennaRetainedCurrentFieldPlanIR {
    #[serde(deserialize_with = "deserialize_retained_current_field_plan_schema")]
    pub schema_version: String,
    pub stage: crate::AntennaFieldSolveStageIR,
    pub field_sampling: AntennaFieldSamplingPlanIR,
    pub requested_execution: crate::RequestedTransportExecutionIR,
}

fn deserialize_retained_current_field_plan_schema<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<String, D::Error> {
    let version = String::deserialize(deserializer)?;
    if version != ANTENNA_RETAINED_CURRENT_FIELD_PLAN_SCHEMA {
        return Err(serde::de::Error::custom("unsupported retained-current field plan schema"));
    }
    Ok(version)
}

pub const ANTENNA_RETAINED_DIRECT_FIELD_PLAN_SCHEMA_V2: &str = "antenna_retained_direct_field_plan.v2";

/// Direct inspection intent, never interchangeable with the surface v1 plan.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AntennaRetainedDirectFieldPlanV2 {
    #[serde(deserialize_with = "deserialize_retained_direct_field_plan_schema")]
    pub schema_version: String,
    pub stage: crate::AntennaFieldSolveStageIR,
    pub field_sampling: AntennaFieldSamplingPlanIR,
    pub requested_execution: crate::RequestedTransportExecutionIR,
    pub preparation_asset: crate::AntennaSourcePreparationAssetRefIR,
}
fn deserialize_retained_direct_field_plan_schema<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let version = String::deserialize(deserializer)?;
    if version != ANTENNA_RETAINED_DIRECT_FIELD_PLAN_SCHEMA_V2 {
        return Err(serde::de::Error::custom("unsupported retained direct field plan schema"));
    }
    Ok(version)
}

pub const ANTENNA_RETAINED_PREPARATION_FIELD_PLAN_SCHEMA: &str = "antenna_retained_preparation_field_plan.v1";

/// Frozen input-asset intent, separate from the original retained-current plan contract.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AntennaRetainedPreparationFieldPlanIR {
    #[serde(deserialize_with = "deserialize_retained_preparation_field_plan_schema")]
    pub schema_version: String,
    pub stage: crate::AntennaFieldSolveStageIR,
    pub field_sampling: AntennaFieldSamplingPlanIR,
    pub requested_execution: crate::RequestedTransportExecutionIR,
    pub preparation_asset: crate::AntennaSourcePreparationAssetRefIR,
}
fn deserialize_retained_preparation_field_plan_schema<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let version = String::deserialize(deserializer)?;
    if version != ANTENNA_RETAINED_PREPARATION_FIELD_PLAN_SCHEMA {
        return Err(serde::de::Error::custom("unsupported retained-preparation field plan schema"));
    }
    Ok(version)
}

/// Session carriers for a selected static antenna action, without magnetic DOFs.
/// Numerical execution remains owned by the resolved antenna action.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AntennaFieldOnlyPlanIR {
    pub schema_version: String,
    pub stage_id: String,
    pub port_mode_id: String,
    pub source_object_id: String,
    pub source_mesh: MeshIR,
    pub source_object_segments: Vec<FemObjectSegmentIR>,
    pub source_mesh_parts: Vec<FemMeshPartIR>,
    pub field_sampling: AntennaFieldSamplingPlanIR,
}

/// Dedicated static antenna precomputation plan.
///
/// This wrapper deliberately cannot be passed to the ordinary LLG runner as
/// an `ExecutionPlanIR`.  Its only executable payload is the resolved FEM
/// charge/RT0/Oersted plan for one independently normalized port basis.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AntennaFieldSolvePlanIR {
    pub schema_version: String,
    pub stage_id: String,
    pub port_mode_id: String,
    pub source_object_id: String,
    pub solution_id: String,
    pub common: CommonPlanMeta,
    pub conductor: AntennaConductorFemPlanIR,
    pub field_sampling: AntennaFieldSamplingPlanIR,
    pub target_refs: Vec<FieldTargetIR>,
    pub provenance: ProvenancePlanIR,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CommonPlanMeta {
    pub ir_version: String,
    pub requested_backend: BackendTarget,
    pub resolved_backend: BackendTarget,
    pub execution_mode: ExecutionMode,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub material_field_plans: Vec<MaterialFieldPlan>,
}

pub const RESOLVED_FROZEN_SPINS_PLAN_SCHEMA_VERSION: &str = "resolved_frozen_spins_plan.v1";
pub const SELECTION_CERTIFICATE_SCHEMA_VERSION: &str = "selection_certificate.v1";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SelectionAuthoredFingerprintIR {
    pub constraint_id: String,
    pub selector_sha256: String,
}

/// Reproducible evidence for one materialized selection transaction.
///
/// This remains backend-neutral: discretization-specific facts are represented
/// by the evaluator identity and the resolved topology fingerprint.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SelectionCertificateIR {
    pub schema_version: String,
    pub evaluator_id: String,
    pub constraint_ids: Vec<String>,
    pub authored_fingerprints: Vec<SelectionAuthoredFingerprintIR>,
    pub raw_candidate_dof_count: u64,
    pub inactive_candidate_dof_count: u64,
    pub active_dof_count: u64,
    pub frozen_dof_count: u64,
    pub free_dof_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds_m: Option<[[f64; 3]; 2]>,
    pub grid_or_mesh_fingerprint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_state_revision: Option<u64>,
    pub mask_sha256: String,
    pub resolved_reference_sha256: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ResolvedFrozenSpinsPlanIR {
    pub schema_version: String,
    pub constraint_ids: Vec<String>,
    pub frozen_mask: Vec<bool>,
    pub active_dof_count: u64,
    pub frozen_dof_count: u64,
    pub free_dof_count: u64,
    pub mask_sha256: String,
    pub grid_or_mesh_fingerprint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_state_revision: Option<u64>,
    pub all_active_dofs_frozen: bool,
    pub certificate: SelectionCertificateIR,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResolvedFrozenSpinsPlanIRWire {
    schema_version: String,
    constraint_ids: Vec<String>,
    frozen_mask: Vec<bool>,
    active_dof_count: u64,
    frozen_dof_count: u64,
    free_dof_count: u64,
    mask_sha256: String,
    grid_or_mesh_fingerprint: String,
    #[serde(default)]
    source_state_revision: Option<u64>,
    all_active_dofs_frozen: bool,
    certificate: SelectionCertificateIR,
}

impl<'de> Deserialize<'de> for ResolvedFrozenSpinsPlanIR {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let wire = ResolvedFrozenSpinsPlanIRWire::deserialize(deserializer)?;
        let plan = Self {
            schema_version: wire.schema_version,
            constraint_ids: wire.constraint_ids,
            frozen_mask: wire.frozen_mask,
            active_dof_count: wire.active_dof_count,
            frozen_dof_count: wire.frozen_dof_count,
            free_dof_count: wire.free_dof_count,
            mask_sha256: wire.mask_sha256,
            grid_or_mesh_fingerprint: wire.grid_or_mesh_fingerprint,
            source_state_revision: wire.source_state_revision,
            all_active_dofs_frozen: wire.all_active_dofs_frozen,
            certificate: wire.certificate,
        };
        plan.validate_intrinsic()
            .map_err(serde::de::Error::custom)?;
        Ok(plan)
    }
}

impl ResolvedFrozenSpinsPlanIR {
    pub fn validate_intrinsic(&self) -> Result<(), String> {
        let invalid = |message: &str| format!("resolved_frozen_spins_invalid: {message}");
        if self.schema_version != RESOLVED_FROZEN_SPINS_PLAN_SCHEMA_VERSION {
            return Err(invalid("unsupported resolved plan schema version"));
        }
        if self.certificate.schema_version != SELECTION_CERTIFICATE_SCHEMA_VERSION {
            return Err(invalid("unsupported selection certificate schema version"));
        }
        if self.constraint_ids != self.certificate.constraint_ids {
            return Err(invalid("plan and certificate constraint IDs differ"));
        }
        if self.grid_or_mesh_fingerprint.is_empty()
            || self.grid_or_mesh_fingerprint != self.certificate.grid_or_mesh_fingerprint
        {
            return Err(invalid("plan and certificate topology fingerprints differ"));
        }
        if self.source_state_revision != self.certificate.source_state_revision {
            return Err(invalid("plan and certificate source revisions differ"));
        }
        let frozen_dof_count = self.frozen_mask.iter().filter(|value| **value).count() as u64;
        if self.frozen_dof_count != frozen_dof_count
            || self.certificate.frozen_dof_count != frozen_dof_count
        {
            return Err(invalid("frozen DOF counts do not match the dense mask"));
        }
        if self.free_dof_count != self.certificate.free_dof_count {
            return Err(invalid("plan and certificate free DOF counts differ"));
        }
        if self.active_dof_count != self.certificate.active_dof_count {
            return Err(invalid("plan and certificate active DOF counts differ"));
        }
        let derived_active_dof_count = self
            .frozen_dof_count
            .checked_add(self.free_dof_count)
            .ok_or_else(|| invalid("active DOF count overflows"))?;
        if self.active_dof_count != derived_active_dof_count {
            return Err(invalid(
                "active DOF count does not equal frozen plus free DOFs",
            ));
        }
        if self.active_dof_count > self.frozen_mask.len() as u64 {
            return Err(invalid("active DOF count exceeds dense mask length"));
        }
        let all_frozen = self.active_dof_count > 0 && self.free_dof_count == 0;
        if self.all_active_dofs_frozen != all_frozen {
            return Err(invalid("all-active-DOFs-frozen flag is inconsistent"));
        }
        let raw_count = self
            .frozen_dof_count
            .checked_add(self.certificate.inactive_candidate_dof_count)
            .ok_or_else(|| invalid("raw candidate count overflows"))?;
        if self.certificate.raw_candidate_dof_count != raw_count {
            return Err(invalid(
                "raw/inactive/frozen candidate counts are inconsistent",
            ));
        }
        let mask_sha256 = resolved_frozen_mask_sha256(&self.frozen_mask);
        if self.mask_sha256 != mask_sha256 || self.certificate.mask_sha256 != mask_sha256 {
            return Err(invalid(
                "plan or certificate mask hash does not match the dense mask",
            ));
        }
        if self.certificate.authored_fingerprints.len() != self.constraint_ids.len()
            || self
                .certificate
                .authored_fingerprints
                .iter()
                .zip(&self.constraint_ids)
                .any(|(fingerprint, constraint_id)| {
                    fingerprint.constraint_id != *constraint_id
                        || fingerprint.selector_sha256.len() != 64
                })
        {
            return Err(invalid("authored fingerprints do not match constraint IDs"));
        }
        Ok(())
    }

    /// Enforce the post-certificate invariant `frozen_mask` is a subset of the
    /// exact active magnetic domain. Callers must not repair a rejected plan by
    /// intersecting it again.
    pub fn validate_against_active_mask(&self, active_mask: &[bool]) -> Result<(), String> {
        if self.frozen_mask.len() != active_mask.len() {
            return Err(format!(
                "selection_resolved_mask_size_mismatch: frozen mask length {} differs from active mask length {}",
                self.frozen_mask.len(),
                active_mask.len()
            ));
        }
        if let Some(index) = self
            .frozen_mask
            .iter()
            .zip(active_mask)
            .position(|(frozen, active)| *frozen && !*active)
        {
            return Err(format!(
                "selection_resolved_mask_outside_active_domain: frozen DOF {index} is inactive"
            ));
        }
        let active_dof_count = active_mask.iter().filter(|active| **active).count() as u64;
        if self.active_dof_count != active_dof_count
            || self.certificate.active_dof_count != active_dof_count
        {
            return Err(format!(
                "selection_resolved_active_count_mismatch: certified active DOF count {} / {} differs from resolved active mask count {active_dof_count}",
                self.active_dof_count, self.certificate.active_dof_count
            ));
        }
        Ok(())
    }
}

fn resolved_frozen_mask_sha256(mask: &[bool]) -> String {
    let mut hash = Sha256::new();
    hash.update((mask.len() as u64).to_le_bytes());
    hash.update(
        mask.iter()
            .map(|value| u8::from(*value))
            .collect::<Vec<_>>(),
    );
    format!("{:x}", hash.finalize())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BackendPlanIR {
    AntennaRetainedCurrentFieldInspection(AntennaRetainedCurrentFieldPlanIR),
    AntennaRetainedPreparationFieldInspection(AntennaRetainedPreparationFieldPlanIR),
    AntennaRetainedDirectFieldInspection(AntennaRetainedDirectFieldPlanV2),
    AntennaFieldOnly(AntennaFieldOnlyPlanIR),
    AntennaExternalLeadInspection(AntennaExternalLeadInspectionBackendPlanIR),
    Fdm(FdmPlanIR),
    FdmMultilayer(FdmMultilayerPlanIR),
    FdmEigen(FdmEigenPlanIR),
    FdmFrequencyResponse(FdmFrequencyResponsePlanIR),
    Fem(FemPlanIR),
    FemEigen(FemEigenPlanIR),
    FemFrequencyResponse(FemFrequencyResponsePlanIR),
    FemWaveguideOrbit(FemWaveguideOrbitPlanIR),
}

/// Realized P1 cross section for the conservative traveling-wave orbit.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FemWaveguideOrbitPlanIR {
    pub frame: crate::WaveguideFrameIR,
    pub nodes_uv_m: Vec<[f64; 2]>,
    pub triangles: Vec<[u32; 3]>,
    pub magnetic_element_mask: Vec<u8>,
    pub outer_dirichlet_edges: Vec<[u32; 2]>,
    pub ms_a_per_m_by_element: Vec<f64>,
    pub exchange_j_per_m_by_element: Vec<f64>,
    pub uniaxial_k1_j_per_m3_by_element: Vec<f64>,
    pub uniaxial_axis_xyz_by_element: Vec<[f64; 3]>,
    pub bias_field_a_per_m: [f64; 3],
    pub gamma0_m_per_a_s: f64,
    pub demag_enabled: bool,
    pub wave_number_rad_per_m: f64,
    pub reference_m_xyz: Vec<[f64; 3]>,
}

/// A standalone charge/current/Oersted inspection, not a magnetic FEM plan.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AntennaExternalLeadInspectionBackendPlanIR {
    pub input: crate::ResolvedAntennaExternalLeadCurrentInputIR,
    pub requested_execution: crate::RequestedTransportExecutionIR,
    pub output_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct GridDimensions {
    pub cells: [u32; 3],
}

/// Immutable description of one resolved FDM grid realization.
///
/// The certificate records resolved geometry-to-grid facts.  It is deliberately
/// separate from the requested discretization hints and from any PBC policy;
/// PBC, when present, is part of the identity of this same grid.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FdmGridCertificateIR {
    /// Lower world-space corner of the grid [m].
    pub origin_m: [f64; 3],
    /// Number of cells in each axis.
    pub counts: [u32; 3],
    /// Cell edge lengths [m].
    pub cell_m: [f64; 3],
    /// Realized extent `L_i = N_i d_i` [m].
    pub extent_m: [f64; 3],
    /// Number of active magnetic cells in the realized mask.
    pub active_cells: u64,
    /// Planner memory estimate [bytes].
    pub estimated_bytes: u64,
    /// SHA-256 of the canonical resolved grid payload, lowercase hex.
    pub grid_fingerprint: String,
    /// Deterministic legend for numeric region IDs in `FdmPlanIR.region_mask`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub region_legend: Vec<FdmRegionLegendEntryIR>,
    /// Canonical object identities represented by this single-grid realization.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub object_ids: Vec<String>,
    /// Magnetic state owner of a single-grid FDM plan. Other objects in
    /// `object_ids` may participate in transport without owning magnetization.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub magnetic_object_id: Option<String>,
    /// SHA-256 of the canonical region legend, when a realized region mask exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region_legend_fingerprint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FdmRegionLegendEntryIR {
    pub numeric_id: u32,
    pub object_id: String,
    pub region_id: String,
    pub priority: i32,
}

impl FdmGridCertificateIR {
    /// Build and validate a certificate from resolved planner facts.
    pub fn new(
        origin_m: [f64; 3],
        counts: [u32; 3],
        cell_m: [f64; 3],
        active_cells: u64,
        estimated_bytes: u64,
    ) -> Result<Self, String> {
        Self::new_with_masks(
            origin_m,
            counts,
            cell_m,
            active_cells,
            estimated_bytes,
            None,
            &[],
        )
    }

    /// Build a certificate including the resolved active/region topology.
    pub fn new_with_masks(
        origin_m: [f64; 3],
        counts: [u32; 3],
        cell_m: [f64; 3],
        active_cells: u64,
        estimated_bytes: u64,
        active_mask: Option<&[bool]>,
        region_mask: &[u32],
    ) -> Result<Self, String> {
        Self::new_with_payload(
            origin_m,
            counts,
            cell_m,
            active_cells,
            estimated_bytes,
            active_mask,
            region_mask,
        )
    }

    /// Build a certificate fingerprinting multilayer topology tokens rather than
    /// the bounded native FDM region LUT payload.
    pub fn new_with_topology_tokens(
        origin_m: [f64; 3],
        counts: [u32; 3],
        cell_m: [f64; 3],
        active_cells: u64,
        estimated_bytes: u64,
        active_mask: Option<&[bool]>,
        topology_tokens: &[u32],
    ) -> Result<Self, String> {
        Self::new_with_payload(
            origin_m,
            counts,
            cell_m,
            active_cells,
            estimated_bytes,
            active_mask,
            topology_tokens,
        )
    }

    fn new_with_payload(
        origin_m: [f64; 3],
        counts: [u32; 3],
        cell_m: [f64; 3],
        active_cells: u64,
        estimated_bytes: u64,
        active_mask: Option<&[bool]>,
        payload: &[u32],
    ) -> Result<Self, String> {
        let extent_m: [f64; 3] = std::array::from_fn(|axis| counts[axis] as f64 * cell_m[axis]);
        let grid_fingerprint = Self::fingerprint_for(
            origin_m,
            counts,
            cell_m,
            extent_m,
            active_mask.unwrap_or(&[]),
            payload,
        )?;
        let certificate = Self {
            origin_m,
            counts,
            cell_m,
            extent_m,
            active_cells,
            estimated_bytes,
            grid_fingerprint,
            region_legend: Vec::new(),
            object_ids: Vec::new(),
            magnetic_object_id: None,
            region_legend_fingerprint: None,
        };
        certificate.validate()?;
        Ok(certificate)
    }

    /// Attach a canonical realized-region legend without changing the grid
    /// topology fingerprint. The legend has its own identity so membership
    /// edits cannot be mistaken for a geometry-only cache hit.
    pub fn with_region_legend(mut self, legend: Vec<FdmRegionLegendEntryIR>) -> Self {
        let payload = serde_json::to_vec(&legend).unwrap_or_default();
        self.region_legend_fingerprint = Some(format!("sha256:{:x}", Sha256::digest(payload)));
        self.region_legend = legend;
        self
    }

    /// Attach the canonical object aliases represented by the active-cell mask.
    pub fn with_object_ids(mut self, mut object_ids: Vec<String>) -> Self {
        object_ids.sort();
        object_ids.dedup();
        self.object_ids = object_ids;
        self
    }

    /// Record the owner of the magnetic state independently of transport objects.
    pub fn with_magnetic_object_id(mut self, object_id: String) -> Self {
        self.magnetic_object_id = Some(object_id);
        self
    }

    /// Validate intrinsic consistency before a runner consumes the certificate.
    pub fn validate(&self) -> Result<(), String> {
        if self.magnetic_object_id.as_ref().is_some_and(|id| id.trim().is_empty()) {
            return Err("FDM magnetic object ID must not be empty".to_string());
        }
        if self
            .origin_m
            .iter()
            .chain(self.cell_m.iter())
            .chain(self.extent_m.iter())
            .any(|value| !value.is_finite())
        {
            return Err("FDM grid certificate contains a non-finite coordinate".to_string());
        }
        if self.counts.iter().any(|count| *count == 0) {
            return Err(format!(
                "FDM grid certificate counts must be positive, got {:?}",
                self.counts
            ));
        }
        if self.cell_m.iter().any(|cell| *cell <= 0.0) {
            return Err(format!(
                "FDM grid certificate cell sizes must be positive, got {:?}",
                self.cell_m
            ));
        }
        let total_cells = (self.counts[0] as u64)
            .checked_mul(self.counts[1] as u64)
            .and_then(|value| value.checked_mul(self.counts[2] as u64))
            .ok_or_else(|| "FDM grid certificate cell count overflows u64".to_string())?;
        if self.active_cells > total_cells {
            return Err(format!(
                "FDM grid certificate active_cells={} exceeds total_cells={total_cells}",
                self.active_cells
            ));
        }
        if self.estimated_bytes == 0 {
            return Err("FDM grid certificate estimated_bytes must be positive".to_string());
        }
        for axis in 0..3 {
            let expected = self.counts[axis] as f64 * self.cell_m[axis];
            let tolerance = 1.0e-12 * expected.abs().max(1.0e-30);
            if (self.extent_m[axis] - expected).abs() > tolerance {
                return Err(format!(
                    "FDM grid certificate extent_m[{axis}]={} disagrees with N*d={expected}",
                    self.extent_m[axis]
                ));
            }
        }
        if self.grid_fingerprint.len() != 64
            || !self
                .grid_fingerprint
                .chars()
                .all(|character| character.is_ascii_digit() || ('a'..='f').contains(&character))
        {
            return Err(format!(
                "FDM grid certificate fingerprint must be 64 lowercase hexadecimal characters, got {}",
                self.grid_fingerprint
            ));
        }
        Ok(())
    }

    /// Validate the certificate against the exact resolved topology payload.
    pub fn validate_against_masks(
        &self,
        active_mask: Option<&[bool]>,
        region_mask: &[u32],
    ) -> Result<(), String> {
        self.validate_region_legend(region_mask)?;
        self.validate_against_payload(active_mask, region_mask)
    }

    /// Ensure realized numeric region IDs can be decoded without relying on
    /// planner-local ordering or an implicit fallback.  ID zero is reserved
    /// for the unassigned/background cell state; authored regions are
    /// represented by contiguous IDs starting at one.
    pub fn validate_region_legend(&self, region_mask: &[u32]) -> Result<(), String> {
        let max_id = region_mask.iter().copied().max().unwrap_or(0);
        if max_id == 0 && self.region_legend.is_empty() {
            return Ok(());
        }
        if self.region_legend.is_empty() {
            return Err(
                "FDM region mask contains authored numeric IDs but region legend is missing"
                    .to_string(),
            );
        }
        let mut authored_regions = std::collections::HashSet::new();
        for (index, entry) in self.region_legend.iter().enumerate() {
            let expected_id = u32::try_from(index + 1)
                .map_err(|_| "FDM region legend exceeds u32 numeric ID space".to_string())?;
            if entry.numeric_id != expected_id {
                return Err(format!(
                    "FDM region legend numeric IDs must be contiguous starting at 1, expected {}, got {}",
                    expected_id, entry.numeric_id
                ));
            }
            if entry.object_id.is_empty() || entry.region_id.is_empty() {
                return Err(format!(
                    "FDM region legend entry {} must include object_id and region_id",
                    entry.numeric_id
                ));
            }
            if !authored_regions.insert((entry.object_id.as_str(), entry.region_id.as_str())) {
                return Err(format!(
                    "FDM region legend contains duplicate authored region {}:{}",
                    entry.object_id, entry.region_id
                ));
            }
        }
        if max_id > self.region_legend.len() as u32 {
            return Err(format!(
                "FDM region mask numeric ID {} has no legend entry (legend_len={})",
                max_id,
                self.region_legend.len()
            ));
        }
        Ok(())
    }

    /// Validate a certificate against multilayer topology tokens.
    pub fn validate_against_topology_tokens(
        &self,
        active_mask: Option<&[bool]>,
        topology_tokens: &[u32],
    ) -> Result<(), String> {
        self.validate_against_payload(active_mask, topology_tokens)
    }

    fn validate_against_payload(
        &self,
        active_mask: Option<&[bool]>,
        payload: &[u32],
    ) -> Result<(), String> {
        self.validate()?;
        let expected_fingerprint = Self::fingerprint_for(
            self.origin_m,
            self.counts,
            self.cell_m,
            self.extent_m,
            active_mask.unwrap_or(&[]),
            payload,
        )?;
        if self.grid_fingerprint != expected_fingerprint {
            return Err(format!(
                "FDM grid certificate fingerprint mismatch: expected {expected_fingerprint}, got {}",
                self.grid_fingerprint
            ));
        }
        if let Some(mask) = active_mask {
            let active_cells = mask.iter().filter(|active| **active).count() as u64;
            if self.active_cells != active_cells {
                return Err(format!(
                    "FDM grid certificate active count mismatch: certificate={} resolved={active_cells}",
                    self.active_cells
                ));
            }
        }
        Ok(())
    }

    fn fingerprint_for(
        origin_m: [f64; 3],
        counts: [u32; 3],
        cell_m: [f64; 3],
        extent_m: [f64; 3],
        active_mask: &[bool],
        region_mask: &[u32],
    ) -> Result<String, String> {
        let payload = serde_json::json!({
            "origin_m": origin_m,
            "counts": counts,
            "cell_m": cell_m,
            "extent_m": extent_m,
            "active_mask": active_mask,
            "region_mask": region_mask,
        });
        let encoded = serde_json::to_vec(&payload).map_err(|error| {
            format!("FDM grid certificate fingerprint serialization failed: {error}")
        })?;
        Ok(Sha256::digest(encoded)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedAntennaZeemanMaskIR {
    pub source: String,
    pub object: String,
    pub amplitude_b_t: f64,
    pub direction: [f64; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spatial_profile: Option<AntennaSpatialProfileIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waveform: Option<TimeDependenceIR>,
    /// Resolved antenna Zeeman field in A/m at backend sample locations.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub field_xyz: Vec<[f64; 3]>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedRegionalFieldDriveBasisIR {
    pub drive: RegionalFieldDriveIR,
    /// Immutable cell-wise field basis in A/m. The waveform is evaluated by
    /// the integrator at every RK stage and never folded into this vector.
    pub field_xyz: Vec<[f64; 3]>,
    pub projection_signature: String,
}

/// One term of a mask field drive (`mask_field_drive.v1`, physics note 0922)
/// resolved on a lane: the mask in A/m per FDM cell or per FEM mesh node, and
/// the time function as `fullmag_time_expr.v1` bytecode.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedMaskFieldTermBasisIR {
    pub drive_id: String,
    pub term_index: u32,
    pub time_origin: FieldTimeOriginIR,
    /// Canonical text of the time function with locals substituted; `1.0` for
    /// a static term. Provenance only; the solver reads `time_program`.
    pub time_expression: String,
    pub time_program: Vec<f64>,
    /// `true` when the time function reads `t`.
    pub time_dependent: bool,
    /// Immutable basis `B_i / mu0` in A/m, zero outside the support: one value
    /// per cell of the FDM grid, or per node of the FEM mesh.
    pub field_xyz: Vec<[f64; 3]>,
    pub projection_signature: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedSolvedAntennaDriveBasisIR {
    pub drive: SolvedAntennaDriveIR,
    pub solution_id: String,
    pub source_object_id: String,
    /// Immutable projected Oersted field basis in A/m per A. Runtime only
    /// evaluates the authored scalar current waveform at integrator stage time.
    pub field_xyz_apm_per_a: Vec<[f64; 3]>,
    pub projection_signature: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct TimeStageContextIR {
    /// Only an explicit observation can consume a zero execution horizon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub static_field_probe: Option<crate::StaticFieldProbeIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_stage_id: Option<String>,
    #[serde(default)]
    pub start_time_s: f64,
    /// Absolute origin of stage-local waveforms. None preserves legacy plans.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waveform_origin_time_s: Option<f64>,
    /// Original sampling grid when a fixed FEM run resumes in a new segment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_origin_time_s: Option<f64>,
    /// Semantic study family used by stage-scoped drive activation.  Missing
    /// values from older serialized plans remain `Unknown` and therefore do
    /// not enable an `AllTimeEvolution` drive accidentally.
    #[serde(default, skip_serializing_if = "StudyKindIR::is_unknown")]
    pub study_kind: StudyKindIR,
}

impl TimeStageContextIR {
    pub fn output_origin_time_s(&self) -> f64 {
        self.output_origin_time_s.unwrap_or(self.start_time_s)
    }

    pub fn waveform_origin_time_s(&self) -> f64 {
        self.waveform_origin_time_s.unwrap_or(self.start_time_s)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FdmFftPlanIR {
    /// Canonical authoring request. Runtime resolution must preserve this
    /// value and fail closed instead of substituting an unavailable backend.
    pub requested_backend: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct FdmPlanIR {
    /// Physical world-space origin of the resolved FDM grid (lower corner), in metres.
    ///
    /// The planner owns this value; runners and artifacts must consume it rather
    /// than reconstructing an origin from the grid extent.
    #[serde(default)]
    pub origin_m: [f64; 3],
    pub grid: GridDimensions,
    pub cell_size: [f64; 3],
    /// Validated certificate for this resolved geometry-to-grid realization.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grid_certificate: Option<FdmGridCertificateIR>,
    pub region_mask: Vec<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_mask: Option<Vec<bool>>,
    /// Canonically materialized frozen-spin constraint for this resolved FDM
    /// execution plan. `None` preserves the legacy unconstrained runtime.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frozen_spins: Option<ResolvedFrozenSpinsPlanIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spin_transport_plans: Vec<ResolvedSpinTransportPlanIR>,
    /// Bounded standalone FDM CUDA charge-only realizations. The public M1
    /// slice currently permits at most one entry; a vector keeps the resolved
    /// plan aligned with module-owned current semantics.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fdm_gpu_charge_transports: Vec<ResolvedFdmGpuChargeTransportIR>,
    pub initial_magnetization: Vec<[f64; 3]>,
    pub material: FdmMaterialIR,
    pub enable_exchange: bool,
    pub enable_demag: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fft: Option<FdmFftPlanIR>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_field: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub antenna_zeeman_masks: Vec<ResolvedAntennaZeemanMaskIR>,
    /// Canonical regional time-domain magnetic drives. Legacy antenna masks
    /// remain migration-only and must not be populated for the same source.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub field_drives: Vec<RegionalFieldDriveIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub regional_field_drive_bases: Vec<ResolvedRegionalFieldDriveBasisIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mask_field_term_bases: Vec<ResolvedMaskFieldTermBasisIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub solved_antenna_drive_bases: Vec<ResolvedSolvedAntennaDriveBasisIR>,
    #[serde(default)]
    pub time_stage: TimeStageContextIR,
    /// Sparse exchange rules between named regions (physics note 0104,
    /// `material-fdm-connection-coefficient`). Region pairs without a rule
    /// use the guarded harmonic mean of the realized cell stiffnesses when
    /// both regions belong to the same owner object and are decoupled
    /// otherwise. Legacy `(region_i, region_j, A)` triples read as `explicit`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inter_region_exchange: Vec<crate::FdmExchangePairRuleIR>,
    /// Owner object index of each region index (`region_owner[r]`), used when
    /// several objects share one grid. Regions of different owners are
    /// decoupled unless a pair rule says otherwise. Empty means every region
    /// belongs to one object.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub region_owner: Vec<u32>,
    pub gyromagnetic_ratio: f64,
    pub precision: ExecutionPrecision,
    /// Planner-resolved storage/compute/FFT/reduction precision contract.
    #[serde(default)]
    pub precision_policy: FdmPrecisionPolicyIR,
    pub exchange_bc: ExchangeBoundaryCondition,
    /// Periodic boundary conditions configuration.
    /// `None` means fully open (no PBC), equivalent to `axes: [Open, Open, Open]`.
    /// See `docs/physics/0600-periodic-boundary-conditions.md`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub periodicity: Option<FdmPeriodicityIR>,
    /// Planner-resolved periodic image/padding budget consumed by runtime
    /// allocators; requested periodicity remains in `periodicity` above.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_periodic_images: Option<ResolvedPeriodicImagesIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integrator: Option<IntegratorChoice>,
    /// Resolved projected-RK state constraint.  Legacy plans with no field
    /// resolve to the qualified `unit_sphere` policy in the runner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projection_policy: Option<FdmProjectionPolicyIR>,
    pub fixed_timestep: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adaptive_timestep: Option<AdaptiveTimeStepIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_refresh: Option<FieldRefreshPolicyIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relaxation: Option<RelaxationControlIR>,
    /// Boundary correction tier: "none" | "volume" (T0) | "full" (T1)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boundary_correction: Option<String>,
    /// Minimum volume fraction for numerical stability (clamps φ_eff >= phi_floor).
    /// Default in backend: 0.05.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boundary_phi_floor: Option<f64>,
    /// Minimum intersection distance δ for T1 ECB stencil stability [cells].
    /// Default in backend: 0.0 (no clamping).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boundary_delta_min: Option<f64>,
    /// Sub-cell geometry data (computed by planner when boundary_correction is set).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boundary_geometry: Option<BoundaryGeometryIR>,
    /// Global current density for Zhang-Li STT [A/m^2]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_density: Option<[f64; 3]>,
    /// Spin polarization degree for Zhang-Li STT (P)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stt_degree: Option<f64>,
    /// Non-adiabaticity parameter for Zhang-Li STT (beta)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stt_beta: Option<f64>,
    /// Versioned Zhang-Li formula selected by the planner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zhang_li_formula_version: Option<String>,
    /// Versioned Zhang-Li spatial/operator realization.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zhang_li_operator_version: Option<String>,
    /// Authored Zhang-Li target retained for execution provenance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zhang_li_target: Option<RegionRefIR>,
    /// Explicit Landé factor for canonical Zhang-Li formulas.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zhang_li_lande_g: Option<f64>,

    /// Fixed spin polarization vector for Slonczewski STT (p)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stt_spin_polarization: Option<[f64; 3]>,
    /// Slonczewski asymmetry parameter (Lambda)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stt_lambda: Option<f64>,
    /// Slonczewski secondary spin-transfer term (epsilon')
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stt_epsilon_prime: Option<f64>,
    /// Slonczewski free-layer thickness [m]. When None, engine defaults to cell_dz.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stt_thickness: Option<f64>,
    /// Slonczewski fixed-layer position: "top" or "bottom". Controls current sign.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stt_fixed_layer_position: Option<String>,
    /// Versioned Slonczewski evaluator identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slonczewski_formula_version: Option<String>,
    /// Independent signed-current stack normal for canonical Slonczewski v1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slonczewski_stack_normal: Option<[f64; 3]>,
    /// Canonical authored target retained in the execution plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slonczewski_target: Option<RegionRefIR>,
    /// Resolved FDM cells selected by the canonical target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slonczewski_active_mask: Option<Vec<bool>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slonczewski_time_expression: Option<crate::TimeExpressionIR>,

    // ── Spin-Orbit Torque (SOT) ────────────────────────
    /// Prescribed-SOT source current density [A/m²]: signed for v1, raw legacy scalar for v0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sot_current_density: Option<f64>,
    /// Damping-like efficiency ξ_DL (≈ spin Hall angle θ_SH)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sot_xi_dl: Option<f64>,
    /// Field-like efficiency ξ_FL (Rashba term, often ~0)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sot_xi_fl: Option<f64>,
    /// Spin polarisation unit vector σ̂ (normalised at runtime)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sot_sigma: Option<[f64; 3]>,
    /// FM layer thickness t_F [m] (for SOT amplitude)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sot_thickness: Option<f64>,
    /// Versioned prescribed-SOT formula selected by the planner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sot_formula_version: Option<String>,
    /// Authored target retained for provenance and runtime inspection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sot_target: Option<crate::RegionRefIR>,
    /// Per-cell target mask for prescribed SOT, intersected with `active_mask`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sot_active_mask: Option<Vec<bool>>,
    /// Exact authored dimensionless source envelope; source amplitude remains in `sot_current_density`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sot_envelope: Option<crate::TimeEnvelopeIR>,
    /// Exact canonical v1 authored drive identity and axes retained for provenance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sot_drive: Option<crate::PrescribedSotV1DriveIR>,

    // ── Oersted field (cylindrical conductor) ──
    /// Whether to include the Oersted field from a cylindrical conductor.
    #[serde(default)]
    pub has_oersted_cylinder: bool,
    /// DC current [A] for Oersted computation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oersted_current: Option<f64>,
    /// Cylinder radius [m].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oersted_radius: Option<f64>,
    /// Cross-section centre [m].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oersted_center: Option<[f64; 3]>,
    /// Current-flow axis (unit vector).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oersted_axis: Option<[f64; 3]>,
    /// Plan-only per-cell Oersted field used by generalized FDM lowering.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oersted_field_xyz: Option<Vec<[f64; 3]>>,
    /// Static per-cell external field H_ext [A/m], lowered from an authored
    /// induction map B_ext [T]. This is distinct from the Oersted profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub static_external_field_xyz: Option<Vec<[f64; 3]>>,
    /// Time-dependence kind: 0=constant, 1=sinusoidal, 2=pulse
    #[serde(default)]
    pub oersted_time_dep_kind: u32,
    /// Sinusoidal: frequency [Hz]
    #[serde(default)]
    pub oersted_time_dep_freq: f64,
    /// Sinusoidal: phase [rad]
    #[serde(default)]
    pub oersted_time_dep_phase: f64,
    /// Sinusoidal: offset
    #[serde(default)]
    pub oersted_time_dep_offset: f64,
    /// Pulse: t_on [s]
    #[serde(default)]
    pub oersted_time_dep_t_on: f64,
    /// Pulse: t_off [s]
    #[serde(default)]
    pub oersted_time_dep_t_off: f64,
    /// Oersted field realization model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oersted_realization: Option<OerstedRealization>,

    /// Temperature in Kelvin for Brown thermal field (sLLG). None or 0 = no thermal noise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    /// Resolved stochastic seed policy for Brown thermal noise.
    ///
    /// A missing value means thermal noise is disabled.  When temperature is
    /// enabled without an explicit `ThermalNoise` term, the planner records
    /// `SystemEntropy` here so the requested policy remains observable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thermal_seed_config: Option<ThermalSeedConfig>,

    // ── Dzyaloshinskii-Moriya interaction ──
    /// Interfacial DMI constant D [J/m²]. None = disabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interfacial_dmi: Option<f64>,
    /// Uniform interface normal for interfacial DMI (defaults to [0, 0, 1] when omitted).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dmi_interface_normal: Option<[f64; 3]>,
    /// Rotated interfacial DMI constant D [J/m²]. None = disabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotated_interfacial_dmi: Option<f64>,
    /// Bulk (Bloch) DMI constant D [J/m²]. None = disabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bulk_dmi: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dind_field: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dbulk_field: Option<Vec<f64>>,

    // ── Magnetoelastic coupling (prescribed strain) ──
    /// First magnetoelastic coupling constant B₁ [Pa]. None = disabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mel_b1: Option<f64>,
    /// Second magnetoelastic coupling constant B₂ [Pa].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mel_b2: Option<f64>,
    /// Uniform prescribed strain tensor in Voigt order [ε₁₁, ε₂₂, ε₃₃, 2ε₂₃, 2ε₁₃, 2ε₁₂].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mel_uniform_strain: Option<[f64; 6]>,

    // ── Multi-domain elastodynamics / quasistatic mechanics plan ──
    /// Full multi-domain elastodynamics / quasistatic mechanics plan for FDM.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elastodynamics: Option<FdmElastodynamicsPlanIR>,
    /// Voronoi granular realization provenance for this plan.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub voronoi_realizations: Vec<crate::VoronoiRealizationProvenanceIR>,
    /// True when paramagnetic subdomain masking (Ms_i == 0.0) is permitted.
    #[serde(default, skip_serializing_if = "plan_flag_is_false")]
    pub allow_zero_ms: bool,
    /// Resolved singularity-free Brillouin-Landau LLB dynamics plan (R^3 unprojected state).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub llb: Option<ResolvedLlbPlanIR>,
    /// Monotonicity diagnostic for 18-neighbor curvilinear vdW anisotropic exchange.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vdw_exchange_monotonicity: Option<FdmVdwExchangeMonotonicityIR>,
}

/// Resolved singularity-free Brillouin-Landau LLB execution parameters.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedLlbPlanIR {
    pub temperature_k: f64,
    pub spin_s: f64,
    pub lambda_damp: f64,
    pub mu_at: f64,
    pub stochastic: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thermal_seed: Option<u64>,
    pub m_reg: f64,
    /// Scalar fallback Curie temperature Tc [K].
    pub curie_temperature_k: f64,
    /// Optional per-node (FEM) or per-cell (FDM) spatial Curie temperature Tc(r) [K].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curie_temperature_field: Option<Vec<f64>>,
}

/// Monotonicity diagnostic for 18-neighbor curvilinear vdW anisotropic exchange in FDM.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FdmVdwExchangeMonotonicityIR {
    pub min_axial_margin: f64,
    pub monotonic_all_nonnegative: bool,
    pub violating_cell_count: usize,
}

fn default_true_plan() -> bool {
    true
}

fn plan_flag_is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FdmMechanicalModeIR {
    PrescribedStrain,
    Quasistatic,
    #[serde(alias = "explicit_verlet")]
    VerletSubcycled,
    ImexZHevi,
    ImplicitHht,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FdmMechanicalLayoutIR {
    Virieux3d,
    VirieuxSplitAnis,
    #[serde(rename = "lebedev_4grid", alias = "lebedev", alias = "lebedev4_grid")]
    Lebedev4Grid,
    #[serde(rename = "plane_stress_2d", alias = "plane_stress2_d")]
    PlaneStress2D,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum FdmMechanicalSolverKindIR {
    #[default]
    Auto,
    SpectralZThomasPcg,
    DirectCudssMkl,
    GeometricMg,
    ExplicitOnly,
}

/// Lab-frame resolved piezoelectric constitutive tensors lowered by `fullmag-plan`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedPiezoelectricMaterialPlanIR {
    /// Lab-frame 3x6 piezoelectric stress tensor `e^lab = R * e^cryst * M_sigma(R)^T` [C/m^2].
    pub e_voigt_lab_c_per_m2: [[f64; 6]; 3],
    /// Lab-frame symmetric SPD clamped permittivity `eps^{S,lab} = R * eps^{S,cryst} * R^T` [F/m],
    /// row-major upper triangle `[eps_11, eps_12, eps_13, eps_22, eps_23, eps_33]`.
    pub epsilon_s_lab_upper_f_per_m: [f64; 6],
    /// Minimum eigenvalue of `eps^{S,lab}` [F/m] (certified strictly `> 0`).
    pub epsilon_s_min_eigenvalue_f_per_m: f64,
    /// Prescribed free volume charge density `rho_free` [C/m^3].
    #[serde(default)]
    pub free_charge_density_c_per_m3: f64,
}

/// Resolved electrostatic / piezoelectric boundary condition bound to object/material identity.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedElectricBoundaryPlanIR {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material_id: Option<u16>,
    pub surface: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub electrode_index: Option<u32>,
    pub bc: crate::ElectricBoundaryConditionIR,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedElasticMaterialPlanIR {
    pub material_id: u16,
    pub object_id: String,
    pub geometry_name: String,
    pub is_ferromagnet: bool,
    pub density_kg_m3: f64,
    /// Lab-frame symmetric 6x6 Voigt stiffness upper triangle `[C11..C16, C22..C26, ..., C66]` [Pa],
    /// rotated via Bond matrix `C_V^lab = M_sigma(R) C_V^cryst M_sigma(R)^T`.
    pub stiffness_voigt_lab_upper_pa: [f64; 21],
    /// Lab-frame crystal rotation matrix `R in SO(3)` (identity when omitted).
    pub crystal_rotation_so3: [[f64; 3]; 3],
    /// Conditional interface stabilizer `theta_c in (0, 1]` (audit 06 §1.1).
    pub theta_c: f64,
    /// True iff `theta_c < 1.0` was triggered by a sharp adjacent shear-modulus jump.
    pub interface_stabilizer_active: bool,
    /// Minimum eigenvalue of `C_V^lab` [Pa].
    pub stiffness_min_eigenvalue_pa: f64,
    /// Exact Kelvin-Mandel stiffness spectral norm `||C_KM||_2` [Pa] (audit 06 §1.2).
    pub kelvin_mandel_stiffness_norm_pa: f64,
    /// Maximum elastic wave speed `max_{n in S^2} sqrt(lambda_max(Gamma(n)) / rho)` [m/s].
    pub v_max_m_s: f64,
    /// Certified Kelvin-Mandel upper bound `sqrt(||C_KM||_2 / rho)` [m/s].
    pub v_max_kelvin_mandel_upper_m_s: f64,
    /// Maximum kinematic viscosity `max_{n in S^2} lambda_max(Gamma_eta(n)) / rho` [m^2/s].
    pub nu_max_m2_s: f64,
    /// Adaptive vertical elastic HEVI stabilization multiplier `alpha_{z,c} >= 1.0`.
    pub alpha_z: f64,
    /// Adaptive vertical Kelvin-Voigt viscous HEVI multiplier `alpha_{KV,z,c} >= 2.0` (audit 06 §1.2).
    pub alpha_kv_z: f64,
    /// Resolved mechanical damping model (lab frame for Kelvin-Voigt / Combined).
    pub damping: crate::MechanicalDampingIR,
    /// Effective Voigt-average Poisson ratio `nu_eff`.
    pub nu_eff: f64,
    /// Magnetoelastic coupling law (populated for FM objects with coupling).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub magnetostriction_law: Option<MagnetostrictionLawIR>,
    /// Whether antisymmetric lattice-rotation torque & stress are enabled.
    #[serde(default)]
    pub include_lattice_rotation: bool,
    /// Thermodynamic reference state for magnetocrystalline anisotropy.
    #[serde(default)]
    pub anisotropy_reference: crate::AnisotropyReferenceIR,
    /// Cubic anisotropy renormalization `Delta K_{c1}^{ms}` [J/m^3] added under `StressFree`.
    #[serde(default)]
    pub delta_kc1_ms_j_m3: f64,
    /// Whether elastic thermal bath (Langevin stress) is active for this object.
    #[serde(default)]
    pub thermal_bath_enabled: bool,
    /// Whether Xu et al. Nanson surface-tilt shape-anisotropy coupling is enabled.
    #[serde(default)]
    pub include_shape_rotation: bool,
    /// Normalized lab-frame reference surface normal `n_0` for Nanson shape-rotation coupling.
    #[serde(default = "crate::default_shape_normal")]
    pub shape_normal: [f64; 3],
    /// Whether Barnett / Einstein-de Haas gyromagnetic coupling is enabled.
    #[serde(default)]
    pub include_barnett_gyromagnetic: bool,
    /// Resolved continuum strain kinematics (`small_strain` or finite-strain `green_lagrange`).
    #[serde(default, skip_serializing_if = "crate::ElasticKinematicsIR::is_small_strain")]
    pub kinematics: crate::ElasticKinematicsIR,
    /// Resolved finite-strain constitutive model (`saint_venant_kirchhoff` or `neo_hookean`).
    #[serde(
        default,
        skip_serializing_if = "crate::FiniteStrainConstitutiveModelIR::is_default_svk"
    )]
    pub constitutive_model: crate::FiniteStrainConstitutiveModelIR,
    /// Resolved lab-frame piezoelectric constitutive tensors (when piezoelectricity is attached).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub piezoelectric: Option<ResolvedPiezoelectricMaterialPlanIR>,
}

/// Planner-resolved compliant Schoenberg linear-slip mechanical interface between two elastic bodies.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedMechanicalInterfacePlanIR {
    pub id: String,
    pub object_a: String,
    pub object_b: String,
    /// Resolved 1-based elastic material IDs matching `materials_voigt_lab`.
    pub material_id_a: u16,
    pub material_id_b: u16,
    /// Unit interface normal `n` pointing from `object_a` to `object_b` (lab frame).
    pub normal_lab: [f64; 3],
    /// Orthonormal right-handed tangent vectors `(t1, t2)` with `t1 x t2 = n`.
    pub tangent1_lab: [f64; 3],
    pub tangent2_lab: [f64; 3],
    /// Principal interface stiffnesses `[K_n, K_t1, K_t2]` > 0 [N/m^3 = Pa/m].
    pub k_principal_pa_per_m: [f64; 3],
    /// Principal passive viscous damping `[D_n, D_t1, D_t2]` >= 0 [Pa*s/m].
    pub d_principal_pa_s_per_m: [f64; 3],
    /// Pre-assembled symmetric SPD 3x3 lab-frame stiffness `K_if` [N/m^3],
    /// upper triangle `[Kxx, Kxy, Kxz, Kyy, Kyz, Kzz]`.
    pub k_lab_upper6_pa_per_m: [f64; 6],
    /// Pre-assembled symmetric PSD 3x3 lab-frame damping `D_if` [Pa*s/m],
    /// upper triangle `[Dxx, Dxy, Dxz, Dyy, Dyz, Dzz]`.
    pub d_lab_upper6_pa_s_per_m: [f64; 6],
    /// For FDM: resolved axis-aligned interface normal axis (`0=x, 1=y, 2=z`),
    /// `None` for general curved FEM interfaces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fdm_axis: Option<u8>,
    /// Number of active grid cell-face or mesh facet pairs across this interface.
    #[serde(default)]
    pub contact_face_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedFdmMechanicalBcPlanIR {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_id: Option<String>,
    pub surface: String,
    pub bc: MechanicalBoundaryConditionIR,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedAcousticDrivePlanIR {
    pub drive_id: String,
    pub object_id: String,
    pub geometry_name: String,
    pub drive: crate::AcousticDriveIR,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct InterfaceCellThetaPlanIR {
    pub cell_index: u64,
    pub material_id: u16,
    pub theta: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedAbsorbingLayerPlanIR {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_id: Option<String>,
    pub layer: crate::SpatialAbsorbingLayerIR,
    /// Resolved peak mass-proportional damping rate `Delta eta_M^max` [s^-1].
    pub resolved_max_damping_per_s: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FdmElastodynamicsPlanIR {
    pub mode: FdmMechanicalModeIR,
    pub layout: FdmMechanicalLayoutIR,
    #[serde(default)]
    pub requested_linear_solver: FdmMechanicalSolverKindIR,
    pub resolved_linear_solver: FdmMechanicalSolverKindIR,
    pub mech_grid: GridDimensions,
    pub mech_origin_m: [f64; 3],
    pub mech_cell_m: [f64; 3],
    pub mag_subgrid_offset: [u32; 3],
    /// Per-cell elastic material ID on `mech_grid` (`0` = air/void, `1..=N` = `materials_voigt_lab`).
    pub material_id_mask: Vec<u16>,
    /// Whether `mech_grid` contains any air/void cells (`material_id == 0`).
    pub has_air_voids: bool,
    pub materials_voigt_lab: Vec<ResolvedElasticMaterialPlanIR>,
    /// Material IDs for which every active magnetic spin is frozen during this stage.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stationary_magnetic_materials: Vec<u16>,
    /// Sparse per-cell localized interface stabilizers `theta_cell < 1.0` computed from exact
    /// 4-cell Virieux shear-edge harmonic averages; cells not listed retain exact `theta_cell = 1.0`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub interface_cell_thetas: Vec<InterfaceCellThetaPlanIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub boundary_conditions: Vec<ResolvedFdmMechanicalBcPlanIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub acoustic_drives: Vec<ResolvedAcousticDrivePlanIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub loads: Vec<MechanicalLoadIR>,
    #[serde(default)]
    pub include_lattice_rotation: bool,
    #[serde(default)]
    pub thermal_temperature_k: f64,
    #[serde(default)]
    pub thermal_rng_seed: u64,
    #[serde(default)]
    pub hht_alpha: f64,
    pub cfl_safety: f64,
    pub dt_explicit_cfl_s: f64,
    pub dt_imex_z_cfl_s: f64,
    pub v_imex_m_s: f64,
    pub subcycle_ratio_k: u32,
    pub free_component_count: u32,
    pub expected_rbm_nullspace_dim: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_picard_iterations: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picard_tolerance: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mechanical_dt: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub absorbing_layers: Vec<ResolvedAbsorbingLayerPlanIR>,
    /// Whether near-incompressible (`nu_eff >= 0.499`, non-PlaneStress2D) staggered mixed `u-p`
    /// saddle-point formulation is active.
    #[serde(default)]
    pub use_mixed_up_incompressible: bool,
    /// Resolved compliant Schoenberg linear-slip acoustic interfaces on `mech_grid`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mechanical_interfaces: Vec<ResolvedMechanicalInterfacePlanIR>,
    /// Effective stage continuum kinematics (`green_lagrange` if any body or stage policy uses finite strain).
    #[serde(default, skip_serializing_if = "crate::ElasticKinematicsIR::is_small_strain")]
    pub kinematics: crate::ElasticKinematicsIR,
    /// Resolved Newton-Raphson solver configuration when `kinematics == GreenLagrange`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nonlinear_solver: Option<crate::NonlinearMechanicsSolverConfigIR>,
    /// Whether coupled piezoelectricity (quasi-electrostatic Gauss law) is active on `Omega_piezo`.
    #[serde(default)]
    pub has_piezoelectricity: bool,
    /// Resolved electrostatic / piezoelectric boundary conditions and IDT voltage drives.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub electric_bcs: Vec<ResolvedElectricBoundaryPlanIR>,
    /// Number of distinct floating equipotential electrode groups.
    #[serde(default)]
    pub floating_electrode_count: u32,
    /// Number of connected piezoelectric components lacking any Dirichlet voltage pin
    /// (requiring 1 reference-node / zero-mean potential gauge per component at `k = 0`).
    #[serde(default)]
    pub unpinned_piezo_component_count: u32,
}

/// Coupled magnon-phonon eigenmodes plan for the FDM lane (execution pending Task 14).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FdmEigenPlanIR {
    #[serde(alias = "base_fdm")]
    pub fdm_base: FdmPlanIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elastodynamics: Option<FdmElastodynamicsPlanIR>,
    pub operator: EigenOperatorConfigIR,
    pub count: u32,
    pub target: EigenTargetIR,
    pub equilibrium: EquilibriumSourceIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equilibrium_mechanics: Option<crate::EquilibriumMechanicalStateIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub k_sampling: Option<KSamplingIR>,
    pub normalization: EigenNormalizationIR,
    pub damping_policy: EigenDampingPolicyIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mechanical_damping_policy: Option<EigenDampingPolicyIR>,
    #[serde(default)]
    pub spin_wave_bc: SpinWaveBoundaryConditionIR,
    /// Resolved surface coupling between adjacent z cells for the BDMM operator.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bdmm_interfaces: Vec<BdmmInterfaceIR>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BdmmInterfaceIR {
    /// Zero-based global z indices of the magnetic planes on either side.
    pub lower: u32,
    pub upper: u32,
    /// Bilinear and biquadratic surface energy densities, in J/m².
    pub j1: f64,
    pub j2: f64,
}

/// Coupled magnon-phonon frequency-response plan for the FDM lane (execution pending Task 14).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FdmFrequencyResponsePlanIR {
    #[serde(alias = "base_fdm")]
    pub fdm_base: FdmPlanIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elastodynamics: Option<FdmElastodynamicsPlanIR>,
    pub operator: EigenOperatorConfigIR,
    pub equilibrium: EquilibriumSourceIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equilibrium_mechanics: Option<crate::EquilibriumMechanicalStateIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub k_sampling: Option<KSamplingIR>,
    pub normalization: FrequencyResponseNormalizationIR,
    pub damping_policy: EigenDampingPolicyIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mechanical_damping_policy: Option<EigenDampingPolicyIR>,
    #[serde(default)]
    pub spin_wave_bc: SpinWaveBoundaryConditionIR,
    pub excitation: FrequencyExcitationIR,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub acoustic_drives: Vec<ResolvedAcousticDrivePlanIR>,
    pub frequencies_hz: FrequencySweepIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub solver_policy: Option<crate::FrequencyResponseSolverPolicyIR>,
}

impl FdmPlanIR {
    /// Returns `true` when this FDM plan represents a first-class pure-phonon / elastic-only
    /// study (zero magnets, non-empty non-magnetic elastic domain).
    pub fn is_elastic_only(&self) -> bool {
        self.elastodynamics.as_ref().is_some_and(|elasto| {
            !elasto.materials_voigt_lab.is_empty()
                && elasto.materials_voigt_lab.iter().all(|m| !m.is_ferromagnet)
        }) && self.initial_magnetization.is_empty()
            && !self.enable_exchange
            && !self.enable_demag
    }

    /// Whether this resolved magnetic plan has anisotropy or Dzyaloshinskii–Moriya terms.
    pub fn has_anisotropy_or_dmi(&self) -> bool {
        let material = &self.material;
        material.uniaxial_anisotropy_ku1.is_some()
            || material.uniaxial_anisotropy_ku2.is_some()
            || material.ku1_field.is_some()
            || material.ku2_field.is_some()
            || material.cubic_anisotropy_kc1.is_some()
            || material.cubic_anisotropy_kc2.is_some()
            || material.cubic_anisotropy_kc3.is_some()
            || self.interfacial_dmi.is_some()
            || self.rotated_interfacial_dmi.is_some()
            || self.bulk_dmi.is_some()
            || self.dind_field.is_some()
            || self.dbulk_field.is_some()
    }

    /// Reason the native CUDA lane cannot yet realize this plan's
    /// heterogeneous material (note 0104, `material-regions-fdm-lane-realization`).
    ///
    /// Face coefficients only change exchange (including T0/T1); the terms
    /// checked here read the scalar Ms/alpha or a local A. The planner and the
    /// runner share this predicate so forced CUDA fails before execution and
    /// never falls back to the CPU reference.
    pub fn cuda_heterogeneous_material_error(&self) -> Option<String> {
        let variable_ms = self.material.ms_field.is_some();
        let cellwise_ms_or_alpha = variable_ms || self.material.alpha_field.is_some();
        let variable_exchange = self.material.a_field.is_some();
        let has_dmi = self.interfacial_dmi.is_some()
            || self.bulk_dmi.is_some()
            || self.rotated_interfacial_dmi.is_some()
            || self.material.dmi_vector_field.is_some();
        let non_z_dmi_normal = self.dmi_interface_normal.is_some_and(|n| {
            let norm = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            if norm <= 1e-12 {
                true
            } else {
                let ux = n[0] / norm;
                let uy = n[1] / norm;
                let uz = n[2] / norm;
                ((ux * ux) + (uy * uy) + (uz - 1.0) * (uz - 1.0)).sqrt() > 1e-12
            }
        });
        let spatial_anisotropy_or_faces = self.material.ku1_field.is_some()
            || self.material.ku2_field.is_some()
            || self.material.anisotropy_axis_field.is_some()
            || self.material.dmi_vector_field.is_some()
            || self.material.exchange_stiffness_perp.is_some()
            || self.material.a_perp_field.is_some()
            || self.material.exchange_normal_field.is_some()
            || self.material.curie_temperature_field.is_some()
            || self.llb.is_some()
            || self.allow_zero_ms
            || non_z_dmi_normal
            || self.material.exchange_face_x_plus.is_some()
            || self.material.exchange_face_y_plus.is_some()
            || self.material.exchange_face_z_plus.is_some();
        let owner = if spatial_anisotropy_or_faces && self.precision != ExecutionPrecision::Double {
            Some("spatial_material_requires_fp64")
        } else if !cellwise_ms_or_alpha {
            (has_dmi && variable_exchange && self.precision != ExecutionPrecision::Double)
                .then_some("dmi_variable_exchange")
        } else if self
            .boundary_correction
            .as_deref()
            .is_some_and(|tier| tier != "none")
        {
            Some("boundary_correction")
        } else if self.current_density.is_some()
            || self.sot_current_density.is_some()
            || !self.spin_transport_plans.is_empty()
            || !self.fdm_gpu_charge_transports.is_empty()
        {
            Some("spin_torque")
        } else if has_dmi && variable_exchange && self.precision != ExecutionPrecision::Double {
            Some("dmi_variable_exchange")
        } else if self.rotated_interfacial_dmi.is_some()
            && variable_ms
            && self.precision != ExecutionPrecision::Double
        {
            Some("rotated_dmi_variable_ms")
        } else {
            None
        };
        owner.map(|owner| {
            format!(
                "fdm_cuda_heterogeneous_material_unsupported:{owner}: heterogeneous Ms/Aex/alpha does not yet combine with this term on native FDM CUDA; use device='cpu' or a uniform material"
            )
        })
    }
}

/// Sub-cell boundary geometry arrays computed from SDF during planning.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BoundaryGeometryIR {
    /// Per-cell volume fraction φ ∈ [0,1], length = cell_count.
    pub volume_fraction: Vec<f64>,
    /// Face-link fractions per direction, each length = cell_count.
    pub face_link_xp: Vec<f64>,
    pub face_link_xm: Vec<f64>,
    pub face_link_yp: Vec<f64>,
    pub face_link_ym: Vec<f64>,
    pub face_link_zp: Vec<f64>,
    pub face_link_zm: Vec<f64>,
    /// Intersection distances per direction (T1 only), each length = cell_count.
    pub delta_xp: Vec<f64>,
    pub delta_xm: Vec<f64>,
    pub delta_yp: Vec<f64>,
    pub delta_ym: Vec<f64>,
    pub delta_zp: Vec<f64>,
    pub delta_zm: Vec<f64>,
    /// Reserved for a future qualified T1 near-field operator. Empty for T0.
    /// Deserialize old plans so execution can reject stale sparse corrections.
    #[serde(default)]
    pub demag_corr_target_idx: Vec<i32>,
    #[serde(default)]
    pub demag_corr_source_idx: Vec<i32>,
    #[serde(default)]
    pub demag_corr_tensor: Vec<f64>,
    #[serde(default)]
    pub demag_corr_stencil_size: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct FdmMaterialIR {
    pub name: String,
    pub saturation_magnetisation: f64,
    pub exchange_stiffness: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exchange_stiffness_perp: Option<f64>,
    pub damping: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ms_field: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a_field: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a_perp_field: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alpha_field: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ku1_field: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ku2_field: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anisotropy_axis_field: Option<Vec<[f64; 3]>>,
    /// Per-cell vdW layer-normal unit vector field for curvilinear anisotropic exchange.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exchange_normal_field: Option<Vec<[f64; 3]>>,
    /// Per-cell interfacial DMI vector field `d_i = D_i * n_hat_i` [J/m²] for
    /// curvilinear or non-uniform interfacial DMI in the Bond-Moriya operator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dmi_vector_field: Option<Vec<[f64; 3]>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curie_temperature: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curie_temperature_field: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exchange_face_x_plus: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exchange_face_y_plus: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exchange_face_z_plus: Option<Vec<f64>>,
    // ── Uniaxial anisotropy ──
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uniaxial_anisotropy_ku1: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uniaxial_anisotropy_ku2: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anisotropy_axis: Option<[f64; 3]>,
    // ── Cubic anisotropy ──
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cubic_anisotropy_kc1: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cubic_anisotropy_kc2: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cubic_anisotropy_kc3: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cubic_anisotropy_axis1: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cubic_anisotropy_axis2: Option<[f64; 3]>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FemObjectSegmentIR {
    pub object_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geometry_id: Option<String>,
    pub node_start: u32,
    pub node_count: u32,
    pub element_start: u32,
    pub element_count: u32,
    pub boundary_face_start: u32,
    pub boundary_face_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FemMeshPartRole {
    Air,
    MagneticObject,
    Conductor,
    Interface,
    OuterBoundary,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FemMeshPartSelector {
    ElementMarkerSet { markers: Vec<u32> },
    ElementRange { start: u32, count: u32 },
    BoundaryFaceRange { start: u32, count: u32 },
    NodeRange { start: u32, count: u32 },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FemMeshPartIR {
    pub id: String,
    pub label: String,
    pub role: FemMeshPartRole,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geometry_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material_id: Option<String>,
    pub element_selector: FemMeshPartSelector,
    pub boundary_face_selector: FemMeshPartSelector,
    pub node_selector: FemMeshPartSelector,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub boundary_face_indices: Vec<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub node_indices: Vec<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub facet_global_ordinals: Vec<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds_min: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds_max: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FemRegionMaterialIR {
    pub object_id: String,
    pub material: MaterialIR,
    pub element_marker: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FemSpinTorquePlanIR {
    pub formula_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operator_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realization_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<RegionRefIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stack_normal: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lande_g: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_node_mask: Option<Vec<bool>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_element_mask: Option<Vec<bool>>,
    /// Prescribed-SOT signed source current density [A/m²]. These fields are
    /// populated when `formula_version` is `prescribed_sot.fullmag.v1`; STT
    /// contracts leave them empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sot_current_density: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sot_xi_dl: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sot_xi_fl: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sot_sigma: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sot_thickness: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sot_envelope: Option<TimeEnvelopeIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sot_drive: Option<PrescribedSotV1DriveIR>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FemDomainMeshModeIR {
    #[default]
    MergedMagneticMesh,
    SharedDomainMeshWithAir,
}

/// What the user/script requested for FEM demagnetization realization.
///
/// `Auto` lets the planner choose a Poisson realization based on
/// shared-domain mesh metadata and explicit boundary policy.
///
/// Phase-1A: extended to multi-model hierarchy. The serde representation
/// stays as simple strings for backward compatibility with existing Python
/// scripts. The model concept (airbox/BEM/FK/FMM) is expressed through the
/// variant names. Fredkin-Koehler is the executable body-only FEM/BEM path;
/// generic BEM/FMM remain future variants rejected by the planner.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RequestedFemDemagIR {
    #[default]
    Auto,
    /// Airbox Poisson with u=0 BC (COMSOL Dirichlet style).
    #[serde(alias = "airbox_dirichlet")]
    PoissonDirichlet,
    /// Airbox Poisson with Robin BC (default airbox variant).
    #[serde(alias = "poisson_airbox", alias = "airbox_robin", alias = "airbox")]
    PoissonRobin,
    /// Boundary Element Method (tetmag-style). Body-only mesh.
    /// Not yet implemented — planner will reject.
    Bem,
    /// Fredkin–Koehler FEM/BEM hybrid (TetraX-style). Body-only mesh.
    /// Executable through the native FEM dense-reference FEM/BEM path.
    FredkinKoehler,
    /// Fast Multipole Method. Body-only mesh.
    /// Not yet implemented — planner will reject.
    Fmm,
}

impl RequestedFemDemagIR {
    /// Whether this request requires a shared-domain mesh with air elements.
    pub fn requires_airbox(&self) -> bool {
        match self {
            Self::Auto | Self::PoissonDirichlet | Self::PoissonRobin => true,
            Self::Bem | Self::FredkinKoehler | Self::Fmm => false,
        }
    }

    /// Whether this demag model is currently implemented.
    pub fn is_implemented(&self) -> bool {
        match self {
            Self::Auto | Self::PoissonDirichlet | Self::PoissonRobin | Self::FredkinKoehler => true,
            Self::Bem | Self::Fmm => false,
        }
    }

    /// User-facing model name.
    pub fn model_name(&self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::PoissonDirichlet | Self::PoissonRobin => "airbox",
            Self::Bem => "bem",
            Self::FredkinKoehler => "fredkin_koehler",
            Self::Fmm => "fmm",
        }
    }

    /// Normalize: identity (no legacy aliases to collapse in the flat enum).
    pub fn normalized(self) -> Self {
        self
    }
}

/// Planner-resolved FEM demagnetization realization. No `Auto` variant —
/// must be concrete before reaching the runner.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ResolvedFemDemagIR {
    #[serde(alias = "airbox_dirichlet")]
    PoissonDirichlet,
    #[serde(alias = "poisson_airbox", alias = "airbox_robin")]
    PoissonRobin,
    /// Future: BEM-resolved (not yet implemented).
    Bem,
    /// Fredkin–Koehler FEM/BEM-resolved body-only demag.
    FredkinKoehler,
    /// Future: FMM-resolved (not yet implemented).
    Fmm,
}

impl ResolvedFemDemagIR {
    /// Canonical provenance name for artifact metadata.
    pub fn provenance_name(&self) -> &'static str {
        match self {
            Self::PoissonDirichlet => "fem_poisson_dirichlet",
            Self::PoissonRobin => "fem_poisson_robin",
            Self::Bem => "fem_bem",
            Self::FredkinKoehler => "fem_fredkin_koehler",
            Self::Fmm => "fem_fmm",
        }
    }

    /// Whether this realization uses a Poisson-based airbox solver.
    pub fn is_poisson(&self) -> bool {
        matches!(self, Self::PoissonDirichlet | Self::PoissonRobin)
    }

    /// Whether this realization uses Robin boundary conditions.
    pub fn is_robin(&self) -> bool {
        matches!(self, Self::PoissonRobin)
    }

    /// Whether this realization requires a shared-domain mesh with air.
    pub fn requires_airbox(&self) -> bool {
        matches!(self, Self::PoissonDirichlet | Self::PoissonRobin)
    }

    /// Whether this realization is currently implemented in the backend.
    pub fn is_implemented(&self) -> bool {
        matches!(
            self,
            Self::PoissonDirichlet | Self::PoissonRobin | Self::FredkinKoehler
        )
    }

    /// User-facing model name.
    pub fn model_name(&self) -> &'static str {
        match self {
            Self::PoissonDirichlet | Self::PoissonRobin => "airbox",
            Self::Bem => "bem",
            Self::FredkinKoehler => "fredkin_koehler",
            Self::Fmm => "fmm",
        }
    }
}

/// Canonical FEM mesh-topology family preserved in plan provenance.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FemMeshTopologyFamilyIR {
    MixedP1,
    PurePrismP2,
}

/// Capability status of a requested mixed-P1 FEM execution lane.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FemMixedTopologyCapabilityStatusIR {
    Unsupported,
    SourceVisible,
    SemanticOnly,
    ReferenceExecutable,
    DevelopmentExecutable,
    PartialProductionExecutable,
    Implemented,
    ProductionExecutable,
    Validated,
}

/// Requested and resolved execution identity bound to an accepted mixed-mesh certificate.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FemMixedTopologyProvenanceIR {
    pub requested_topology: FemMeshTopologyFamilyIR,
    pub resolved_topology: FemMeshTopologyFamilyIR,
    pub accepted_certificate_fingerprint: String,
    pub requested_device: crate::ExecutionDevice,
    pub precision: ExecutionPrecision,
    pub capability_status: FemMixedTopologyCapabilityStatusIR,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FemPlanIR {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_bb_preconditioner: Option<crate::FemGpuBbPreconditionerIR>,
    pub mesh_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh_source: Option<String>,
    pub mesh: MeshIR,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub object_segments: Vec<FemObjectSegmentIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mesh_parts: Vec<FemMeshPartIR>,
    /// Immutable report describing the requested and realized mesh build.
    /// This is scoped to this plan's mesh generation and is not session status.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh_build_report: Option<FemSharedDomainBuildReportIR>,
    #[serde(default)]
    pub domain_mesh_mode: FemDomainMeshModeIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain_frame: Option<DomainFrameIR>,
    pub fe_order: u32,
    pub hmax: f64,
    pub initial_magnetization: Vec<[f64; 3]>,
    /// Canonically materialized frozen-spin constraint on FEM true DOFs.
    /// `None` preserves the unconstrained FEM plan contract.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frozen_spins: Option<ResolvedFrozenSpinsPlanIR>,
    pub material: MaterialIR,
    /// FEM-only realized nodal uniaxial anisotropy axes. Empty means use
    /// `material.anisotropy_axis` as a uniform axis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anisotropy_axis_field: Option<Vec<[f64; 3]>>,
    /// Per-node vdW layer-normal unit vector field for curvilinear anisotropic exchange.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exchange_normal_field: Option<Vec<[f64; 3]>>,
    /// FEM-only discontinuous per-element saturation magnetization coefficients [A/m].
    /// Used for conformal authored regions that share one magnetization field but need
    /// sharp material jumps across domain markers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ms_element_field: Option<Vec<f64>>,
    /// FEM-only discontinuous per-element exchange stiffness coefficients [J/m].
    /// Used for conformal authored regions that share one magnetization field but need
    /// sharp material jumps across domain markers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a_element_field: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub region_materials: Vec<FemRegionMaterialIR>,
    pub enable_exchange: bool,
    pub enable_demag: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_field: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub antenna_zeeman_masks: Vec<ResolvedAntennaZeemanMaskIR>,
    /// Canonical regional time-domain magnetic drives. Native FEM resolves
    /// their spatial basis against the realized mesh.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub field_drives: Vec<RegionalFieldDriveIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub solved_antenna_drive_bases: Vec<ResolvedSolvedAntennaDriveBasisIR>,
    /// Hand-written mask terms resolved at the mesh nodes (physics note 0922,
    /// section 8.3); native FEM takes them as pre-projected nodal bases.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mask_field_term_bases: Vec<ResolvedMaskFieldTermBasisIR>,
    /// Closed geometry trees referenced by regional-drive geometry masks.
    /// Native FEM consumes these descriptors and owns spatial projection.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub field_drive_geometry_masks: Vec<GeometryEntryIR>,
    #[serde(default)]
    pub time_stage: TimeStageContextIR,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub current_modules: Vec<CurrentModuleIR>,
    /// Standalone charge-only plans are distinct from spin transport plans.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub charge_transport_plans: Vec<ResolvedChargeTransportPlanIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spin_transport_plans: Vec<ResolvedSpinTransportPlanIR>,
    pub gyromagnetic_ratio: f64,
    pub precision: ExecutionPrecision,
    pub exchange_bc: ExchangeBoundaryCondition,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integrator: Option<IntegratorChoice>,
    pub fixed_timestep: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adaptive_timestep: Option<AdaptiveTimeStepIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_refresh: Option<FieldRefreshPolicyIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relaxation: Option<RelaxationControlIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub demag_realization: Option<ResolvedFemDemagIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub air_box_config: Option<AirBoxConfigIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interfacial_dmi: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotated_interfacial_dmi: Option<f64>,
    /// Interface normal direction for interfacial DMI (uniform case).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dmi_interface_normal: Option<[f64; 3]>,
    /// Per-node unit interface normal field for curvilinear interfacial DMI in FEM.
    /// Empty/None means use uniform `dmi_interface_normal`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dmi_normal_field: Option<Vec<[f64; 3]>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bulk_dmi: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dind_field: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dbulk_field: Option<Vec<f64>>,
    /// Temperature in Kelvin for thermal noise (0 = no thermal noise)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,

    /// Global current density for Zhang-Li STT [A/m^2]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_density: Option<[f64; 3]>,
    /// Spin polarization degree for Zhang-Li STT (P)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stt_degree: Option<f64>,
    /// Non-adiabaticity parameter for Zhang-Li STT (beta)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stt_beta: Option<f64>,

    /// Fixed spin polarization vector for Slonczewski STT (p)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stt_spin_polarization: Option<[f64; 3]>,
    /// Slonczewski asymmetry parameter (Lambda)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stt_lambda: Option<f64>,
    /// Slonczewski secondary spin-transfer term (epsilon')
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stt_epsilon_prime: Option<f64>,
    /// Slonczewski free-layer thickness [m]. When None, engine defaults to cell_dz.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stt_thickness: Option<f64>,
    /// Slonczewski fixed-layer position: "top" or "bottom". Controls current sign.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stt_fixed_layer_position: Option<String>,
    /// Versioned FEM spin-torque formula, target and discrete realization.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spin_torque_contract: Option<FemSpinTorquePlanIR>,

    /// Oersted field from cylindrical conductor
    #[serde(default)]
    pub has_oersted_cylinder: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oersted_current: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oersted_radius: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oersted_center: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oersted_axis: Option<[f64; 3]>,
    /// Plan-only per-node Oersted field used by generalized FEM lowering.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oersted_field_xyz: Option<Vec<f64>>,
    #[serde(default)]
    pub oersted_time_dep_kind: u32,
    #[serde(default)]
    pub oersted_time_dep_freq: f64,
    #[serde(default)]
    pub oersted_time_dep_phase: f64,
    #[serde(default)]
    pub oersted_time_dep_offset: f64,
    #[serde(default)]
    pub oersted_time_dep_t_on: f64,
    #[serde(default)]
    pub oersted_time_dep_t_off: f64,

    /// Prescribed-strain magnetoelastic coupling
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub magnetoelastic: Option<FemMagnetoelasticPlanIR>,

    /// Mechanics contract for magnetoelastic execution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mechanics: Option<FemMechanicalPlanIR>,

    /// Policy for the demag linear solver (CG+AMG etc.)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub demag_solver_policy: Option<FemLinearSolverPolicy>,

    /// Seed/stochastic policy for thermal noise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thermal_seed_config: Option<ThermalSeedConfig>,

    /// Oersted field realization model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oersted_realization: Option<OerstedRealization>,

    /// FEM-029 fix: explicit GPU device index. `None` means use env / default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_device_index: Option<i32>,

    /// FEM-030 fix: explicit MFEM device string (e.g. "ceed-cuda:/gpu/cuda/shared", "cuda", "cpu").
    /// `None` means use env var `FULLMAG_FEM_MFEM_DEVICE` or compiled-in default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mfem_device_string: Option<String>,

    /// FND-013: use consistent (full) mass matrix for exchange instead of lumped.
    /// `None` or `false` = lumped (default), `true` = consistent (CG solve).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_consistent_mass: Option<bool>,

    /// Milestone 2.1 resolved FEM MTJ surface/interface interactions (IEC, EB, iPMA/VCMA).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtj_interfaces: Option<crate::ResolvedFemMtjInterfacesIR>,
    /// Voronoi granular realization provenance for this plan.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub voronoi_realizations: Vec<crate::VoronoiRealizationProvenanceIR>,
    /// True when paramagnetic subdomain masking (Ms_i == 0.0) is permitted.
    #[serde(default, skip_serializing_if = "plan_flag_is_false")]
    pub allow_zero_ms: bool,
    /// Resolved singularity-free Brillouin-Landau LLB dynamics plan (R^3 unprojected state).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub llb: Option<ResolvedLlbPlanIR>,
}

/// Empty, non-executable FEM plan scaffold for programmatic builders.
/// Concrete callers must install a valid mesh, material, timestep and
/// integrator before dispatch; runtime validation remains fail-closed.
impl Default for FemPlanIR {
    fn default() -> Self {
        Self {
            gpu_bb_preconditioner: None,
            mesh_name: String::new(),
            mesh_source: None,
            mesh: MeshIR::default(),
            object_segments: Vec::new(),
            mesh_parts: Vec::new(),
            mesh_build_report: None,
            domain_mesh_mode: FemDomainMeshModeIR::default(),
            domain_frame: None,
            fe_order: 0,
            hmax: 0.0,
            initial_magnetization: Vec::new(),
            frozen_spins: None,
            material: MaterialIR::default(),
            anisotropy_axis_field: None,
            exchange_normal_field: None,
            ms_element_field: None,
            a_element_field: None,
            region_materials: Vec::new(),
            enable_exchange: false,
            enable_demag: false,
            external_field: None,
            antenna_zeeman_masks: Vec::new(),
            field_drives: Vec::new(),
            solved_antenna_drive_bases: Vec::new(),
            field_drive_geometry_masks: Vec::new(),
            mask_field_term_bases: Vec::new(),
            time_stage: TimeStageContextIR::default(),
            current_modules: Vec::new(),
            charge_transport_plans: Vec::new(),
            spin_transport_plans: Vec::new(),
            gyromagnetic_ratio: 0.0,
            precision: ExecutionPrecision::default(),
            exchange_bc: ExchangeBoundaryCondition::default(),
            integrator: None,
            fixed_timestep: None,
            adaptive_timestep: None,
            field_refresh: None,
            relaxation: None,
            demag_realization: None,
            air_box_config: None,
            interfacial_dmi: None,
            rotated_interfacial_dmi: None,
            dmi_interface_normal: None,
            dmi_normal_field: None,
            bulk_dmi: None,
            dind_field: None,
            dbulk_field: None,
            temperature: None,
            current_density: None,
            stt_degree: None,
            stt_beta: None,
            stt_spin_polarization: None,
            stt_lambda: None,
            stt_epsilon_prime: None,
            stt_thickness: None,
            stt_fixed_layer_position: None,
            spin_torque_contract: None,
            has_oersted_cylinder: false,
            oersted_current: None,
            oersted_radius: None,
            oersted_center: None,
            oersted_axis: None,
            oersted_field_xyz: None,
            oersted_time_dep_kind: 0,
            oersted_time_dep_freq: 0.0,
            oersted_time_dep_phase: 0.0,
            oersted_time_dep_offset: 0.0,
            oersted_time_dep_t_on: 0.0,
            oersted_time_dep_t_off: 0.0,
            magnetoelastic: None,
            mechanics: None,
            demag_solver_policy: None,
            thermal_seed_config: None,
            oersted_realization: None,
            gpu_device_index: None,
            mfem_device_string: None,
            use_consistent_mass: None,
            mtj_interfaces: None,
            voronoi_realizations: Vec::new(),
            allow_zero_ms: false,
            llb: None,
        }
    }
}

/// Prescribed-strain magnetoelastic coupling plan for FEM backend.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FemMagnetoelasticPlanIR {
    /// First magnetoelastic coupling constant B₁ [Pa].
    pub b1: f64,
    /// Second magnetoelastic coupling constant B₂ [Pa].
    pub b2: f64,
    /// Prescribed strain in Voigt notation [ε₁₁, ε₂₂, ε₃₃, 2ε₂₃, 2ε₁₃, 2ε₁₂].
    /// If Some, treated as uniform strain across the entire body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prescribed_strain: Option<[f64; 6]>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FemMechanicalModeIR {
    PrescribedStrain,
    QuasistaticElasticity,
    Elastodynamics,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum FemMechanicalTimeSchemeIR {
    #[default]
    Quasistatic,
    GeneralizedAlpha,
    CentralDifference,
    PrescribedStrain,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum FemMechanicalSolverKindIR {
    #[default]
    Auto,
    DirectCudssMkl,
    PcgBoomeramgRbm,
    MpiSuperluDistMumps,
    ExplicitLumpedMass,
}

/// Self-contained native FEM mechanics contract.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FemMechanicalPlanIR {
    pub mode: FemMechanicalModeIR,
    pub body: crate::ElasticBodyIR,
    pub elastic_material: crate::ElasticMaterialIR,
    pub magnetostriction_law: MagnetostrictionLawIR,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mech_object_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub boundary_conditions: Vec<MechanicalBoundaryConditionIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub loads: Vec<MechanicalLoadIR>,
    #[serde(default)]
    pub same_mesh_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_picard_iterations: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picard_tolerance: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mechanical_dt: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rho_inf: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub materials_voigt_lab: Vec<ResolvedElasticMaterialPlanIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub acoustic_drives: Vec<ResolvedAcousticDrivePlanIR>,
    #[serde(default)]
    pub time_scheme: FemMechanicalTimeSchemeIR,
    #[serde(default)]
    pub requested_linear_solver: FemMechanicalSolverKindIR,
    #[serde(default, alias = "linear_solver")]
    pub resolved_linear_solver: FemMechanicalSolverKindIR,
    #[serde(default)]
    pub use_mitc6_ans_eas: bool,
    #[serde(default)]
    pub use_b_bar_sri: bool,
    #[serde(default = "default_true_plan")]
    pub exclude_air_elements: bool,
    #[serde(default)]
    pub free_component_count: u32,
    #[serde(default)]
    pub expected_rbm_nullspace_dim: u32,
    #[serde(default)]
    pub thermal_temperature_k: f64,
    #[serde(default)]
    pub thermal_rng_seed: u64,
    #[serde(default, alias = "absorbing_layers")]
    pub absorbing_boundaries: Vec<ResolvedAbsorbingLayerPlanIR>,
    /// Displacement finite-element polynomial order (`1` for P1/Q1, `2` for P2/Tet10).
    #[serde(default = "default_displacement_order")]
    pub displacement_order: u32,
    /// Whether LBB-stable Taylor-Hood `[H1(P2)]^3 x H1(P1^cont)` mixed `u-p` formulation is active.
    #[serde(default)]
    pub use_taylor_hood_p2_p1: bool,
    /// Resolved compliant Schoenberg linear-slip interfaces on shared interior mesh facets.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mechanical_interfaces: Vec<ResolvedMechanicalInterfacePlanIR>,
    /// Effective stage continuum kinematics (`green_lagrange` if any body or stage policy uses finite strain).
    #[serde(default, skip_serializing_if = "crate::ElasticKinematicsIR::is_small_strain")]
    pub kinematics: crate::ElasticKinematicsIR,
    /// Resolved Newton-Raphson solver configuration when `kinematics == GreenLagrange`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nonlinear_solver: Option<crate::NonlinearMechanicsSolverConfigIR>,
    /// Whether coupled piezoelectricity (quasi-electrostatic Gauss law) is active on `Omega_piezo`.
    #[serde(default)]
    pub has_piezoelectricity: bool,
    /// Resolved electrostatic / piezoelectric boundary conditions and IDT voltage drives.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub electric_bcs: Vec<ResolvedElectricBoundaryPlanIR>,
    /// Number of distinct floating equipotential electrode groups.
    #[serde(default)]
    pub floating_electrode_count: u32,
    /// Number of connected piezoelectric components lacking any Dirichlet voltage pin.
    #[serde(default)]
    pub unpinned_piezo_component_count: u32,
    /// H1 finite-element polynomial order for electric scalar potential `phi_e` (`1` or `2`).
    #[serde(default = "default_displacement_order")]
    pub potential_order: u32,
}

fn default_displacement_order() -> u32 {
    1
}

fn default_de_bv_dispersion_max_relative_error() -> f64 {
    0.10
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FemEigenDispersionValidationWindowIR {
    pub min: f64,
    pub max: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FemEigenDispersionValidationScenarioIR {
    pub geometry: String,
    pub branch_id: String,
    pub sample_indices: Vec<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FemEigenDispersionValidationIR {
    pub kind: String,
    pub analytic_model: String,
    pub film_thickness_m: f64,
    pub equilibrium_magnetization: [f64; 3],
    pub film_normal: [f64; 3],
    pub frequency_window_hz: FemEigenDispersionValidationWindowIR,
    pub max_k_rad_per_m: f64,
    #[serde(default = "default_de_bv_dispersion_max_relative_error")]
    pub max_relative_error: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scenarios: Vec<FemEigenDispersionValidationScenarioIR>,
}

/// Optional native modal-solver controls carried by a resolved FEM eigen plan.
///
/// An omitted value delegates resolution to the native PETSc/SLEPc adapter.
/// This keeps backend defaults observable instead of silently imposing a
/// runner-side iteration cap.  Values supplied here are requested limits,
/// while the native diagnostics remain the authority for resolved limits.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FemEigenSolverPolicyIR {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub residual_tolerance: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_outer_iterations: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_linear_iterations: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct FemEigenK0KittelValidationMaterialIR {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_magnetisation: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FemEigenK0KittelValidationSampleIR {
    pub sample_index: u32,
    pub bias_field: [f64; 3],
}

fn default_k0_kittel_relative_tolerance() -> f64 {
    0.05
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FemEigenK0KittelValidationIR {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub case_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub demag_kind: Option<String>,
    pub model: String,
    pub field_units: String,
    #[serde(default = "default_k0_kittel_relative_tolerance")]
    pub relative_tolerance: f64,
    #[serde(default)]
    pub material: FemEigenK0KittelValidationMaterialIR,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub samples: Vec<FemEigenK0KittelValidationSampleIR>,
}

/// Planner-visible engine identity for the bounded FEM K0 periodic-airbox modal lane.
///
/// `Auto` is valid only as requested intent. Resolved plans always carry one
/// concrete CPU or GPU engine.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FemEigenEngineIR {
    Auto,
    K0PoissonAirboxCpuSchurSlepc,
    /// Bounded CPU engine for the nonzero-k Floquet dynamic-demag lane.
    ///
    /// The k-dependent demagnetization operator is assembled by the native
    /// shared-domain Poisson-airbox provider and consumed by the dense
    /// SLEPc modal adapter.  It is intentionally distinct from the k=0
    /// Schur engine so provenance cannot collapse the two physical problems.
    FloquetAirboxCpuSchurSlepc,
    /// Full nodal Bloch pencil without a magnetostatic potential.
    FloquetCpuSlepc,
    /// Canonical planner identity for the production GPU modal lane.
    ///
    /// The native PETSc/SLEPc adapter remains an implementation detail of
    /// this engine and is therefore not exposed as the resolved planner
    /// contract. Older provenance documents may still contain the legacy
    /// adapter token; it is accepted on input but never emitted.
    #[serde(alias = "k0_poisson_airbox_gpu_petsc_slepc")]
    GpuModalDeviceKrylov,
}

/// Requested and resolved execution identity emitted after K0 legality checks.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FemEigenExecutionResolutionIR {
    pub requested_device: crate::ExecutionDevice,
    pub resolved_device: crate::ExecutionDevice,
    pub requested_precision: ExecutionPrecision,
    pub resolved_precision: ExecutionPrecision,
    pub requested_engine: FemEigenEngineIR,
    pub resolved_engine: FemEigenEngineIR,
    pub fallback_used: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_reason: Option<String>,
    pub selection_reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FemEigenBiasFieldSamplePlanIR {
    pub sample_index: u32,
    pub field_a_per_m: [f64; 3],
    pub equilibrium_policy: crate::BiasFieldSweepEquilibriumPolicyIR,
    pub continuation_seed: crate::BiasFieldSweepContinuationSeedIR,
    pub execution: FemEigenExecutionResolutionIR,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FemEigenPlanIR {
    pub mesh_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh_source: Option<String>,
    pub mesh: MeshIR,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub object_segments: Vec<FemObjectSegmentIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mesh_parts: Vec<FemMeshPartIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh_build_report: Option<FemSharedDomainBuildReportIR>,
    #[serde(default)]
    pub domain_mesh_mode: FemDomainMeshModeIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain_frame: Option<DomainFrameIR>,
    pub fe_order: u32,
    pub hmax: f64,
    pub equilibrium_magnetization: Vec<[f64; 3]>,
    pub material: MaterialIR,
    pub operator: EigenOperatorConfigIR,
    pub count: u32,
    pub target: EigenTargetIR,
    pub equilibrium: EquilibriumSourceIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub k_sampling: Option<KSamplingIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bias_field_samples: Vec<FemEigenBiasFieldSamplePlanIR>,
    pub normalization: EigenNormalizationIR,
    pub damping_policy: EigenDampingPolicyIR,
    pub enable_exchange: bool,
    pub enable_demag: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interfacial_dmi: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dmi_interface_normal: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bulk_dmi: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_field: Option<[f64; 3]>,
    pub gyromagnetic_ratio: f64,
    pub precision: ExecutionPrecision,
    pub exchange_bc: ExchangeBoundaryCondition,
    /// Spin-wave boundary condition. Legacy values (`free`, `pinned`, `periodic`)
    /// remain supported for backward compatibility; structured configs enable
    /// richer boundary metadata such as periodic pair ids and surface terms.
    #[serde(default)]
    pub spin_wave_bc: SpinWaveBoundaryConditionIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub demag_realization: Option<ResolvedFemDemagIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub air_box_config: Option<AirBoxConfigIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_tracking: Option<ModeTrackingIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispersion_validation: Option<FemEigenDispersionValidationIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub k0_kittel_validation: Option<FemEigenK0KittelValidationIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub solver_policy: Option<FemEigenSolverPolicyIR>,
    /// Requested modal magnetostatic boundary. Omitted when `open` so plans
    /// serialized before `open_airbox_k0` keep their exact bytes.
    #[serde(
        default,
        skip_serializing_if = "crate::MagnetostaticBoundaryConditionIR::is_open"
    )]
    pub magnetostatic_bc: crate::MagnetostaticBoundaryConditionIR,
    /// Milestone 2.1 resolved FEM MTJ surface/interface interactions & DG0 element fields for `Full2x2`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtj_interfaces: Option<crate::ResolvedFemMtjInterfacesIR>,
    #[serde(default, skip_serializing_if = "plan_flag_is_false")]
    pub include_mechanics: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mechanical_plan: Option<FemMechanicalPlanIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equilibrium_mechanics: Option<crate::EquilibriumMechanicalStateIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mechanical_damping_policy: Option<EigenDampingPolicyIR>,
}

/// Exact piecewise-constant material on each positive marker of a mapped
/// magnetic mesh. Do not serialize two large derived arrays in the plan.
/// The same checked expansion supplies the RF and Poisson assemblers.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FemFrequencyResponseDg0IR {
    /// Filled only after exact PG-BB study-layout transfer. The digest
    /// identifies a state and its space. It does not certify stationarity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_sha256: Option<String>,
    pub topology_fingerprint_v3: String,
    pub material_fingerprint: String,
    pub regions: Vec<FemRegionMaterialIR>,
}

impl FemFrequencyResponseDg0IR {
    /// Recover the same geometry/material binding from either the PG-BB
    /// producer or the auxiliary Poisson plan. Refuse ambiguous coefficients.
    pub fn from_mapped_fem_plan(fem: &FemPlanIR) -> Result<Self, String> {
        let data = Self::bind(&fem.mesh, fem.region_materials.clone(), fem.material.damping)?;
        let (ms, a) = data.cell_fields(&fem.mesh, fem.material.damping)?;
        if fem.ms_element_field.as_ref() != Some(&ms) || fem.a_element_field.as_ref() != Some(&a)
            || !fem.enable_exchange || !fem.enable_demag || fem.use_consistent_mass != Some(false)
            || fem.mtj_interfaces.is_some() || fem.material.ms_field.is_some()
            || fem.material.a_field.is_some() || fem.allow_zero_ms
        {
            return Err("DG0 equilibrium coefficients or physics differ from the RF operator".into());
        }
        Ok(data)
    }

    pub fn bind(
        mesh: &MeshIR,
        mut regions: Vec<FemRegionMaterialIR>,
        damping: f64,
    ) -> Result<Self, String> {
        regions.sort_by_key(|r| r.element_marker);
        let mut data = Self {
            topology_fingerprint_v3: mesh.mixed_topology_fingerprint_v3()?,
            material_fingerprint: String::new(),
            handoff_sha256: None,
            regions,
        };
        data.material_fingerprint = data.fingerprint();
        data.cell_fields(mesh, damping)?;
        Ok(data)
    }

    fn fingerprint(&self) -> String {
        let mut digest = Sha256::new();
        digest.update(b"fullmag.fem.frequency_response.dg0.v1\0");
        digest.update(self.topology_fingerprint_v3.as_bytes());
        for region in &self.regions {
            digest.update(region.element_marker.to_le_bytes());
            for id in [&region.object_id, &region.material.name] {
                digest.update((id.len() as u64).to_le_bytes());
                digest.update(id.as_bytes());
            }
            let m = &region.material;
            for x in [m.saturation_magnetisation, m.exchange_stiffness, m.damping] {
                digest.update(x.to_le_bytes());
            }
        }
        format!("sha256:{:x}", digest.finalize())
    }

    /// Return (Ms [A/m], A [J/m]) in packed cell order, including air.
    pub fn cell_fields(&self, mesh: &MeshIR, damping: f64) -> Result<(Vec<f64>, Vec<f64>), String> {
        use std::collections::{BTreeMap, BTreeSet};
        if mesh.quadratic_geometry.is_none() || self.regions.is_empty()
            || mesh.element_markers.len() != mesh.cell_count()
            || !damping.is_finite() || damping < 0.
        {
            return Err("DG0 RF requires mapped Tet4 cells, complete markers and scalar damping".into());
        }
        mesh.validate_quadratic_geometry()?;
        if self.topology_fingerprint_v3 != mesh.mixed_topology_fingerprint_v3()?
            || self.material_fingerprint != self.fingerprint()
        {
            return Err("DG0 RF topology or material identity is stale".into());
        }
        let mut by_marker = BTreeMap::new();
        for r in &self.regions {
            let m = &r.material;
            if r.element_marker == 0 || r.object_id.trim().is_empty() || m.name.trim().is_empty()
                || by_marker.insert(r.element_marker, m).is_some()
                || !m.saturation_magnetisation.is_finite() || m.saturation_magnetisation <= 0.
                || !m.exchange_stiffness.is_finite() || m.exchange_stiffness <= 0.
                || m.damping != damping || m.ms_field.is_some() || m.a_field.is_some()
                || m.alpha_field.is_some() || m.exchange_stiffness_perp.is_some() || m.a_perp_field.is_some()
                || m.interfacial_dmi.is_some() || m.bulk_dmi.is_some()
                || m.dind_field.is_some() || m.dbulk_field.is_some()
                || m.uniaxial_anisotropy.is_some() || m.uniaxial_anisotropy_k2.is_some()
                || m.cubic_anisotropy_kc1.is_some() || m.cubic_anisotropy_kc2.is_some()
                || m.cubic_anisotropy_kc3.is_some() || m.ku_field.is_some() || m.ku2_field.is_some()
                || m.kc1_field.is_some() || m.kc2_field.is_some() || m.kc3_field.is_some()
            {
                return Err(format!("Invalid or ambiguous DG0 RF region {}", r.element_marker));
            }
        }
        let mut seen = BTreeSet::new();
        let mut ms = Vec::with_capacity(mesh.cell_count());
        let mut a = Vec::with_capacity(mesh.cell_count());
        for &marker in &mesh.element_markers {
            if marker == 0 {
                ms.push(0.);
                a.push(0.);
                continue;
            }
            let m = by_marker.get(&marker)
                .ok_or_else(|| format!("Missing DG0 RF material for marker {marker}"))?;
            seen.insert(marker);
            ms.push(m.saturation_magnetisation);
            a.push(m.exchange_stiffness);
        }
        if seen.len() != by_marker.len() {
            return Err("DG0 RF region outside the active mesh".into());
        }
        Ok((ms, a))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FemFrequencyResponsePlanIR {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dg0_material: Option<FemFrequencyResponseDg0IR>,
    /// Bound only when the runner materializes a mapped PG-BB predecessor.
    /// No authored field can replace a fresh stationarity check at RF entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mapped_uniform_handoff_sha256: Option<String>,
    pub mesh_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh_source: Option<String>,
    pub mesh: MeshIR,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub object_segments: Vec<FemObjectSegmentIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mesh_parts: Vec<FemMeshPartIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh_build_report: Option<FemSharedDomainBuildReportIR>,
    #[serde(default)]
    pub domain_mesh_mode: FemDomainMeshModeIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain_mesh_workflow_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain_frame: Option<DomainFrameIR>,
    pub fe_order: u32,
    pub hmax: f64,
    pub equilibrium_magnetization: Vec<[f64; 3]>,
    pub material: MaterialIR,
    pub operator: EigenOperatorConfigIR,
    pub equilibrium: EquilibriumSourceIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub k_sampling: Option<KSamplingIR>,
    pub normalization: FrequencyResponseNormalizationIR,
    pub damping_policy: EigenDampingPolicyIR,
    #[serde(default)]
    pub spin_wave_bc: SpinWaveBoundaryConditionIR,
    #[serde(default)]
    pub magnetostatic_bc: crate::MagnetostaticBoundaryConditionIR,
    pub excitation: FrequencyExcitationIR,
    pub frequencies_hz: FrequencySweepIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub solver_policy: Option<crate::FrequencyResponseSolverPolicyIR>,
    pub enable_exchange: bool,
    pub enable_demag: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interfacial_dmi: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dmi_interface_normal: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bulk_dmi: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_field: Option<[f64; 3]>,
    pub gyromagnetic_ratio: f64,
    pub precision: ExecutionPrecision,
    #[serde(default)]
    pub requested_device: crate::ExecutionDevice,
    pub exchange_bc: ExchangeBoundaryCondition,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub demag_realization: Option<ResolvedFemDemagIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub air_box_config: Option<AirBoxConfigIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub demag_solver_policy: Option<FemLinearSolverPolicy>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub periodic_constraint_sets: Vec<PeriodicConstraintSetIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equilibrium_provenance: Option<FemFrequencyDomainEquilibriumProvenanceIR>,
    #[serde(default, skip_serializing_if = "plan_flag_is_false")]
    pub include_mechanics: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mechanical_plan: Option<FemMechanicalPlanIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equilibrium_mechanics: Option<crate::EquilibriumMechanicalStateIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mechanical_damping_policy: Option<EigenDampingPolicyIR>,
}

impl BackendPlanIR {
    /// Only the Bloch dynamic matrix uses the FDM modal publication contract.
    pub fn bdmm_eigen(&self) -> Option<&FdmEigenPlanIR> {
        match self {
            Self::FdmEigen(plan) if matches!(plan.operator.kind, crate::EigenOperatorIR::Bdmm(_)) => Some(plan),
            _ => None,
        }
    }
}

impl FdmEigenPlanIR {
    pub fn is_elastic_only(&self) -> bool {
        self.fdm_base.is_elastic_only()
    }

    /// Validate the bounded CPU-double BDMM execution contract before allocating
    /// or applying an operator. This also protects deserialized plans.
    pub fn validate_bdmm(&self) -> Result<(), String> {
        use crate::{EigenOperatorIR, SpinWaveBoundaryKindIR};

        let EigenOperatorIR::Bdmm(basis) = self.operator.kind else {
            return Err("bdmm_operator_required".into());
        };
        let base = &self.fdm_base;
        let [nx, ny, nz] = base.grid.cells;
        let cells = u64::from(nx) * u64::from(nz);
        if nx == 0 || ny != 1 || !(1..=128).contains(&nz) || cells > 2048 {
            return Err("bdmm_grid_requires_nx_by_1_by_nz_with_nz_le_128_and_cells_le_2048".into());
        }
        let n = cells as usize;
        if base.cell_size.iter().any(|v| !v.is_finite() || *v <= 0.0)
            || base.origin_m.iter().any(|v| !v.is_finite())
            || base.precision != ExecutionPrecision::Double
        {
            return Err("bdmm_requires_finite_grid_and_double_precision".into());
        }
        base.precision_policy.validate_for(ExecutionPrecision::Double)?;
        let pbc = base.periodicity.as_ref().ok_or("bdmm_requires_periodic_xy_open_z")?;
        if !pbc.is_periodic(0) || !pbc.is_periodic(1) || pbc.is_periodic(2)
            || pbc.demag != FdmDemagPeriodicityIR::Open
            || self.spin_wave_bc.kind() != SpinWaveBoundaryKindIR::Floquet
            || !self.spin_wave_bc.boundary_pair_ids().is_empty()
        {
            return Err("bdmm_requires_grid_floquet_xy_and_open_z_magnetostatics".into());
        }
        if self.normalization != EigenNormalizationIR::UnitL2 {
            return Err("bdmm_requires_unit_l2_normalization".into());
        }
        if !base.enable_exchange || base.enable_demag != self.operator.include_demag
            || self.damping_policy != EigenDampingPolicyIR::Ignore
            || !matches!(self.equilibrium, EquilibriumSourceIR::Provided | EquilibriumSourceIR::RelaxedInitialState)
            || self.elastodynamics.is_some() || self.equilibrium_mechanics.is_some()
            || self.mechanical_damping_policy.is_some() || base.elastodynamics.is_some()
            || base.mel_b1.is_some() || base.mel_b2.is_some() || base.mel_uniform_strain.is_some()
        {
            return Err("bdmm_requires_conservative_magnetic_exchange_and_matching_demag".into());
        }
        if base.frozen_spins.is_some()
            || base.active_mask.as_ref().is_some_and(|m| m.len() != n || m.iter().any(|v| !v))
            || base.boundary_geometry.is_some()
            || base.boundary_correction.as_deref().is_some_and(|v| v != "none")
            || !base.inter_region_exchange.is_empty()
            || !base.field_drives.is_empty() || !base.antenna_zeeman_masks.is_empty()
            || !base.regional_field_drive_bases.is_empty() || !base.mask_field_term_bases.is_empty()
            || !base.solved_antenna_drive_bases.is_empty() || !base.spin_transport_plans.is_empty()
            || !base.fdm_gpu_charge_transports.is_empty()
            || base.current_density.is_some() || base.slonczewski_formula_version.is_some()
            || base.sot_current_density.is_some() || base.sot_formula_version.is_some()
            || base.has_oersted_cylinder || base.oersted_field_xyz.is_some()
            || base.static_external_field_xyz.is_some() || base.temperature.is_some_and(|v| v != 0.0)
        {
            return Err("bdmm_requires_fully_active_cells_without_drives_constraints_or_custom_exchange".into());
        }
        let nh = match basis.harmonics {
            Some(m) => 2 * u64::from(m) + 1,
            None => u64::from(nx),
        };
        let nt = basis.thickness_modes.unwrap_or(nz);
        if nh > u64::from(nx) || nt == 0 || nt > nz {
            return Err("bdmm_invalid_fourier_or_thickness_basis".into());
        }
        let half_dimension = nh * u64::from(nt);
        if half_dimension * 2 > 512 || self.count == 0 || u64::from(self.count) > half_dimension {
            return Err("bdmm_reduced_dimension_or_count_out_of_range".into());
        }
        if base.region_mask.len() != n || base.initial_magnetization.len() != n
            || base.region_mask.iter().any(|&r| !base.region_owner.is_empty() && r as usize >= base.region_owner.len())
        {
            return Err("bdmm_grid_payload_length_mismatch".into());
        }
        if let Some(cert) = &base.grid_certificate {
            if cert.counts != base.grid.cells || cert.cell_m != base.cell_size || cert.origin_m != base.origin_m {
                return Err("bdmm_grid_certificate_mismatch".into());
            }
            cert.validate_against_masks(base.active_mask.as_deref(), &base.region_mask)?;
        }
        let norm = |v: &[f64; 3]| v.iter().map(|x| x * x).sum::<f64>().sqrt();
        if base.initial_magnetization.iter().any(|v| {
            !v.iter().all(|x| x.is_finite()) || (norm(v) - 1.0).abs() > 1.0e-6
        }) || !base.gyromagnetic_ratio.is_finite() || base.gyromagnetic_ratio <= 0.0
            || base.external_field.is_some_and(|v| v.iter().any(|x| !x.is_finite()))
        {
            return Err("bdmm_invalid_magnetization_or_bias".into());
        }
        let mat = &base.material;
        let scalar_fields = [
            (&mat.ms_field, mat.saturation_magnetisation, true),
            (&mat.a_field, mat.exchange_stiffness, false),
            (&mat.alpha_field, mat.damping, false),
            (&mat.ku1_field, mat.uniaxial_anisotropy_ku1.unwrap_or(0.0), false),
        ];
        for (field, scalar, positive) in scalar_fields {
            if !scalar.is_finite() || (positive && scalar <= 0.0)
                || field.as_ref().is_some_and(|v| v.len() != n || v.iter().any(|x| !x.is_finite() || (positive && *x <= 0.0)))
            {
                return Err("bdmm_invalid_material_field".into());
            }
        }
        if mat.exchange_stiffness < 0.0
            || mat.a_field.as_ref().is_some_and(|v| v.iter().any(|x| *x < 0.0))
        {
            return Err("bdmm_exchange_stiffness_must_be_nonnegative".into());
        }
        if mat.anisotropy_axis.is_some_and(|v| !v.iter().all(|x| x.is_finite()) || norm(&v) <= 0.0)
            || mat.anisotropy_axis_field.as_ref().is_some_and(|v| v.len() != n || v.iter().any(|x| {
                !x.iter().all(|a| a.is_finite()) || norm(x) <= 0.0
            }))
            || mat.ku2_field.as_ref().is_some_and(|v| v.len() != n || v.iter().any(|x| *x != 0.0))
            || mat.uniaxial_anisotropy_ku2.is_some_and(|x| x != 0.0)
            || mat.cubic_anisotropy_kc1.is_some_and(|x| x != 0.0)
            || mat.cubic_anisotropy_kc2.is_some_and(|x| x != 0.0)
            || mat.cubic_anisotropy_kc3.is_some_and(|x| x != 0.0)
            || mat.exchange_face_x_plus.is_some() || mat.exchange_face_y_plus.is_some()
            || mat.exchange_face_z_plus.is_some()
        {
            return Err("bdmm_supports_only_ku1_and_harmonic_exchange".into());
        }
        let plus_z = |v: &[f64; 3]| {
            let length = norm(v);
            length.is_finite() && length > 0.0 && v[0].abs() <= 1e-12 * length
                && v[1].abs() <= 1e-12 * length && (v[2] / length - 1.0).abs() <= 1e-12
        };
        if base.rotated_interfacial_dmi.is_some() || base.bulk_dmi.is_some()
            || base.dind_field.is_some() || base.dbulk_field.is_some()
            || base.dmi_interface_normal.as_ref().is_some_and(|v| !plus_z(v))
            || base.interfacial_dmi.is_some_and(|x| !x.is_finite())
            || mat.dmi_vector_field.as_ref().is_some_and(|v| v.len() != n || v.iter().any(|x| {
                !x.iter().all(|a| a.is_finite()) || x[0] != 0.0 || x[1] != 0.0
            }))
        {
            return Err("bdmm_requires_interfacial_dmi_along_z".into());
        }
        let mut interfaces = std::collections::BTreeSet::new();
        for interface in &self.bdmm_interfaces {
            if interface.lower.checked_add(1) != Some(interface.upper) || interface.upper >= nz
                || !interface.j1.is_finite() || !interface.j2.is_finite()
                || !interfaces.insert(interface.upper)
            {
                return Err("bdmm_invalid_or_duplicate_z_interface".into());
            }
        }
        if !base.region_owner.is_empty() {
            let owner = |i: usize| base.region_owner[base.region_mask[i] as usize];
            for z in 0..nz as usize {
                let first = owner(z * nx as usize);
                if (0..nx as usize).any(|x| owner(z * nx as usize + x) != first) {
                    return Err("bdmm_requires_one_object_per_z_plane".into());
                }
                if z > 0 && first != owner((z - 1) * nx as usize) && !interfaces.contains(&(z as u32)) {
                    return Err("bdmm_missing_object_interface".into());
                }
            }
        }
        let valid_k = |k: &[f64; 3]| crate::bdmm_wavevector_in_first_bz(k, nx, base.cell_size);
        if let Some(k) = &self.k_sampling {
            if !k.validation_errors("bdmm.k_sampling").is_empty() || k.sample_count_hint() > 1025
                || !match k {
                    KSamplingIR::Single { k_vector } => valid_k(k_vector),
                    KSamplingIR::Path { points, .. } => points.iter().all(|p| valid_k(&p.k_vector)),
                }
            {
                return Err("bdmm_invalid_signed_wavevector_path".into());
            }
        }
        match self.target {
            EigenTargetIR::Lowest => {}
            EigenTargetIR::Nearest { frequency_hz } if frequency_hz.is_finite() && frequency_hz >= 0.0 => {}
            EigenTargetIR::FrequencyWindow { frequency_min_hz, frequency_max_hz }
                if frequency_min_hz.is_finite() && frequency_max_hz.is_finite()
                    && frequency_min_hz >= 0.0 && frequency_max_hz > frequency_min_hz => {}
            _ => return Err("bdmm_invalid_frequency_target".into()),
        }
        Ok(())
    }
}

impl FdmFrequencyResponsePlanIR {
    pub fn is_elastic_only(&self) -> bool {
        self.fdm_base.is_elastic_only()
    }
}

impl FemPlanIR {
    /// A refresh interval can leave an accepted state with an earlier field.
    pub fn has_demag_refresh_interval(&self) -> bool {
        self.enable_demag
            && self
                .field_refresh
                .as_ref()
                .and_then(|policy| policy.demag_interval_s)
                .is_some()
    }

    pub fn is_lagrange_consistent(&self) -> bool {
        self.is_p2_magnetization() && self.relaxation.as_ref().is_some_and(|relax| {
            relax.algorithm == crate::RelaxationAlgorithmIR::TangentNewton
        })
    }

    /// Mechanical order two uses its own displacement space.
    pub fn is_p2_magnetization(&self) -> bool {
        self.fe_order == 2 && self.mechanics.is_none()
    }

    pub fn is_elastic_only(&self) -> bool {
        self.mechanics.as_ref().is_some_and(|mech| {
            !mech.materials_voigt_lab.is_empty()
                && mech.materials_voigt_lab.iter().all(|m| !m.is_ferromagnet)
        }) && self.initial_magnetization.is_empty()
            && !self.enable_exchange
            && !self.enable_demag
    }
}

impl FemEigenPlanIR {
    pub fn is_elastic_only(&self) -> bool {
        self.mechanical_plan.as_ref().is_some_and(|mech| {
            !mech.materials_voigt_lab.is_empty()
                && mech.materials_voigt_lab.iter().all(|m| !m.is_ferromagnet)
        }) && self.equilibrium_magnetization.is_empty()
            && !self.enable_exchange
            && !self.enable_demag
    }
}

impl FemFrequencyResponsePlanIR {
    pub fn is_lagrange_consistent(&self) -> bool {
        self.fe_order == 2 && self.solver_policy.as_ref().and_then(|policy| policy.method)
            == Some(crate::FrequencyResponseSolverMethodIR::LagrangeDirectFp32)
    }

    /// Lagrange P2 preserves the requested relaxation through the signed
    /// field handoff. Bernstein P2 still binds its coefficients via Provided.
    pub fn supports_accepted_equilibrium(&self) -> bool {
        if self.is_lagrange_consistent() {
            return matches!(self.equilibrium, EquilibriumSourceIR::RelaxedInitialState);
        }
        matches!(
            (self.fe_order, &self.equilibrium),
            (1 | 2, EquilibriumSourceIR::Provided)
                | (1, EquilibriumSourceIR::RelaxedInitialState)
        )
    }

    /// Match the magnetic tangent layout, retaining original mesh indices.
    pub fn magnetic_response_nodes(&self) -> impl Iterator<Item = usize> + '_ {
        let with_air = self.domain_mesh_mode == FemDomainMeshModeIR::SharedDomainMeshWithAir;
        self.equilibrium_magnetization.iter().enumerate().filter_map(move |(i, m)| {
            (!with_air || (m[0] * m[0] + m[1] * m[1] + m[2] * m[2]).sqrt() > 1.0e-12)
                .then_some(i)
        })
    }

    /// The magnetic RF descriptor has one anisotropy field for all active nodes.
    /// No restriction on nodal exchange coefficients follows when Ku1 is off.
    pub fn uniaxial_response_ms(&self) -> Result<f64, &'static str> {
        let material = &self.material;
        let scalar = material.saturation_magnetisation;
        let ku = material.uniaxial_anisotropy.unwrap_or_default();
        if !ku.is_finite() {
            return Err("FEM frequency response requires finite Ku1");
        }
        if ku.abs() <= 1.0e-30 {
            return Ok(scalar);
        }
        if !scalar.is_finite() || scalar <= 0.0 {
            return Err("FEM frequency response requires positive finite material Ms");
        }
        let Some(values) = material.ms_field.as_deref() else {
            return Ok(scalar);
        };
        if values.len() != self.mesh.nodes.len()
            || values.len() != self.equilibrium_magnetization.len()
            || values.iter().any(|x| !x.is_finite() || *x < 0.0)
        {
            return Err("FEM frequency response requires one nonnegative finite Ms per mesh node");
        }
        let mut nodes = self.magnetic_response_nodes();
        let first = nodes.next().ok_or("FEM frequency response has no active magnetic nodes")?;
        let ms = values[first];
        if ms <= 0.0 {
            return Err("FEM frequency response requires positive Ms on magnetic nodes");
        }
        if nodes.any(|i| values[i] != ms) {
            return Err("FEM frequency response with nonzero Ku1 requires uniform magnetic Ms (A/m). The driven operator cannot represent a different anisotropy field at each node.");
        }
        Ok(ms)
    }

    pub fn is_elastic_only(&self) -> bool {
        self.mechanical_plan.as_ref().is_some_and(|mech| {
            !mech.materials_voigt_lab.is_empty()
                && mech.materials_voigt_lab.iter().all(|m| !m.is_ferromagnet)
        }) && self.equilibrium_magnetization.is_empty()
            && !self.enable_exchange
            && !self.enable_demag
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FemFrequencyDomainEquilibriumProvenanceIR {
    pub schema_version: String,
    pub acceptance_gate: String,
    pub accepted: bool,
    pub source_kind: String,
    pub source_artifact_root: String,
    pub equilibrium_field_path: String,
    pub seam_diagnostics_path: String,
    pub z_padding_report_path: String,
    pub supercell_report_path: String,
    pub magnetostatic_bc: String,
    pub pbc_axes: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PeriodicUnknownFamilyIR {
    MagnetizationStatic,
    MagnetizationDynamic,
    MagnetostaticPotentialStatic,
    MagnetostaticPotentialDynamic,
    DisplacementDynamic,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PeriodicDomainScopeIR {
    MagneticDomain,
    MagnetostaticDomainWithAir,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum PeriodicPhasePolicyIR {
    ZeroPhase,
    BlochPhase {
        phase_convention: crate::PhaseConventionIR,
        k_vector_rad_per_m: [f64; 3],
        real_imag_mixing: bool,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PeriodicPhaseLoopDiagnosticsIR {
    pub checked_loop_count: u64,
    pub max_phase_loop_residual_rad: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PeriodicConstraintSetIR {
    pub unknown_family: PeriodicUnknownFamilyIR,
    pub domain_scope: PeriodicDomainScopeIR,
    pub pair_ids: Vec<String>,
    pub phase_policy: PeriodicPhasePolicyIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase_loop_diagnostics: Option<PeriodicPhaseLoopDiagnosticsIR>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AirBoxConfigIR {
    pub factor: f64,
    pub grading: f64,
    pub boundary_marker: u32,
    /// Boundary condition kind: `"dirichlet"` or `"robin"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bc_kind: Option<String>,
    /// Robin beta mode: `"legacy"` (c=1), `"dipole"` (c=2), `"user"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub robin_beta_mode: Option<String>,
    /// User-specified c in β = c/R*.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub robin_beta_factor: Option<f64>,
    /// Airbox shape: `"bbox"` or `"sphere"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<String>,
    /// How the air-box factor was derived: `"user"`, `"study_universe"`, `"mesh_auto"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub factor_source: Option<String>,
    /// How the boundary marker was selected: `"certified_gamma_out"` or `"user_policy"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boundary_marker_source: Option<String>,
}

/// User-configurable policy for air-box construction.
/// Any field left as `None` will use the planner's default heuristic.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct AirBoxPolicyIR {
    /// Mesh grading factor for the air-box region (default: 1.4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grading: Option<f64>,
    /// Explicit boundary marker to use for the air-box outer surface.
    /// If `None`, the planner picks marker 99 or the mesh maximum.
    /// In executable strict mode, planners may require this value to be set
    /// and refuse heuristic marker selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boundary_marker: Option<u32>,
    /// Robin beta mode override: `"legacy"`, `"dipole"`, or `"user"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub robin_beta_mode: Option<String>,
    /// Robin beta factor override (c in β = c/R*).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub robin_beta_factor: Option<f64>,
    /// Air-box shape override: `"bbox"` or `"sphere"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RelaxationControlIR {
    pub algorithm: RelaxationAlgorithmIR,
    pub stop: RelaxStopIR,
}

impl RelaxationControlIR {
    pub fn torque_tolerance_apm(&self) -> Option<f64> {
        self.stop.torque_tolerance_apm
    }

    pub fn energy_tolerance_j(&self) -> Option<f64> {
        self.stop.energy_tolerance_j
    }

    pub fn max_steps(&self) -> Option<u64> {
        self.stop.max_steps
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OutputPlanIR {
    pub outputs: Vec<OutputIR>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RequestedIntegratorIR {
    Auto,
    Heun,
    Rk4,
    Rk23,
    Rk45,
    Abm3,
}

impl RequestedIntegratorIR {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Heun => "heun",
            Self::Rk4 => "rk4",
            Self::Rk23 => "rk23",
            Self::Rk45 => "rk45",
            Self::Abm3 => "abm3",
        }
    }
}

impl From<IntegratorChoice> for RequestedIntegratorIR {
    fn from(value: IntegratorChoice) -> Self {
        match value {
            IntegratorChoice::Heun => Self::Heun,
            IntegratorChoice::Rk4 => Self::Rk4,
            IntegratorChoice::Rk23 => Self::Rk23,
            IntegratorChoice::Rk45 => Self::Rk45,
            IntegratorChoice::Abm3 => Self::Abm3,
        }
    }
}

/// Canonical record of the authored time-integrator choice and planner result.
///
/// `requested_integrator` retains `auto`; `resolved_integrator` is the concrete
/// choice consumed by an execution backend. Neither field describes a backend
/// implementation detail.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct IntegratorResolutionProvenanceIR {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_integrator: Option<RequestedIntegratorIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_integrator: Option<IntegratorChoice>,
}

/// Versioned, typed provenance for the normalized physics graph carried by a
/// resolved execution plan.  This is intentionally separate from backend
/// solver telemetry: it records authored graph identity and lane resolution
/// before a runner realizes operators on a concrete mesh/grid.
pub const PHYSICS_GRAPH_RUNTIME_PROVENANCE_SCHEMA: &str = "physics_graph.runtime.v1";

/// Versioned certificate for the transition from semantic graph scope to the
/// concrete topology consumed by one backend lane.  A runtime plan may carry
/// semantic marker/mask identities even when this certificate is absent; that
/// distinction is deliberate and prevents a planner identity from being
/// mistaken for an element/cell realization.
pub const PHYSICS_GRAPH_REALIZATION_SCHEMA: &str = "physics_graph.realization.v1";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PhysicsGraphRealizationStateIR {
    /// The authored scope could not be mapped unambiguously to the resolved
    /// mesh/grid.  The semantic module remains visible, but no backend mask is
    /// legal to consume.
    SemanticOnly,
    /// The authored scope was mapped to concrete marker/cell identities in the
    /// resolved plan.  This is a resolution proof, not an execution proof.
    Resolved,
    /// The backend emitted an execution record for the module in this run.
    /// This state is written only after the solver returns a matching runtime
    /// observation; it is never inferred from planning alone.
    Executed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PhysicsGraphModuleRealizationIR {
    pub module_id: String,
    pub state: PhysicsGraphRealizationStateIR,
    /// Fingerprint of the exact mesh/grid used for this resolution.
    pub topology_fingerprint: String,
    /// Concrete FEM element markers selected by the module scope.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub realized_fem_marker_ids: Vec<u32>,
    /// Digest of the concrete FDM cell mask selected by the module scope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realized_fdm_mask_digest: Option<String>,
    /// Number of active cells/elements selected by the concrete scope.
    pub realized_cell_count: u64,
    /// Numeric FDM region IDs consumed by the selected mask, when applicable.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub realized_fdm_region_ids: Vec<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PhysicsGraphRealizationProvenanceIR {
    pub schema_version: String,
    pub topology_fingerprint: String,
    pub resolved_module_ids: Vec<String>,
    /// Empty during planning.  The runner replaces this with an observed set
    /// only after the corresponding backend execution record is available.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub executed_module_ids: Vec<String>,
    pub modules: Vec<PhysicsGraphModuleRealizationIR>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PhysicsGraphRuntimeProvenanceIR {
    pub schema_version: String,
    pub graph_sha256: String,
    pub scene_revision: u64,
    pub mesh_revision: u64,
    pub requested_lane: BackendTarget,
    pub resolved_lane: BackendTarget,
    pub modules: Vec<PhysicsGraphModuleProvenanceIR>,
    /// Concrete mesh/grid realization.  This is optional for compatibility
    /// with pre-certificate plan artifacts and becomes required by the runner
    /// for newly planned graph-bearing executions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realization: Option<PhysicsGraphRealizationProvenanceIR>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PhysicsGraphModuleProvenanceIR {
    pub module_id: String,
    pub kind: String,
    /// Canonical, order-independent scope identity (for example
    /// `object:free-layer` or `cross_object:fixed,free`).
    pub scope: String,
    pub status: String,
    pub depends_on: Vec<String>,
    pub requested_lane: BackendTarget,
    pub resolved_lane: BackendTarget,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fem_marker_ids: Vec<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fdm_cell_mask_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub source_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct GpuSelectionProvenanceIR {
    #[serde(default)]
    pub requested_selector: crate::GpuSelectorIR,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requested_device_uuids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_device_index: Option<i32>,
    #[serde(default)]
    pub selection_policy: crate::GpuSelectionPolicyIR,
    #[serde(default)]
    pub allocation_mode: crate::GpuAllocationModeIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_vram_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_gpu_uuid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_gpu_ordinal: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_gpu_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_compute_capability: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reservation_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct ProvenancePlanIR {
    pub notes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integrator_resolution: Option<IntegratorResolutionProvenanceIR>,
    /// Present only for the bounded K0 periodic-airbox FEM eigen planner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fem_eigen_execution_resolution: Option<FemEigenExecutionResolutionIR>,
    /// SHA-256 of the prepared NEP stage and its coupled FEM operator.
    /// Absent for other studies and for legacy, unbound plans.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispersive_nep_binding_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub physics_graph: Option<PhysicsGraphRuntimeProvenanceIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_selection: Option<GpuSelectionProvenanceIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hysteresis_supervisor: Option<crate::PlannedHysteresisSupervisorIR>,
}

impl ProvenancePlanIR {
    /// A note with this prefix is shown to the user before the stage starts.
    pub const WARNING: &'static str = "warning: ";
}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha256};

    use super::{
        FdmGridCertificateIR, FdmPlanIR, FdmRegionLegendEntryIR, FemEigenEngineIR,
        FemEigenExecutionResolutionIR, FemEigenSolverPolicyIR, FemMeshTopologyFamilyIR,
        FemMixedTopologyCapabilityStatusIR, FemMixedTopologyProvenanceIR, RequestedFemDemagIR,
        ResolvedFemDemagIR, ResolvedFrozenSpinsPlanIR, SelectionAuthoredFingerprintIR,
        SelectionCertificateIR, RESOLVED_FROZEN_SPINS_PLAN_SCHEMA_VERSION,
        TimeStageContextIR,
        SELECTION_CERTIFICATE_SCHEMA_VERSION,
    };

    #[test]
    fn fem_eigen_solver_policy_preserves_partial_fields_and_rejects_unknown_fields() {
        let policy: FemEigenSolverPolicyIR = serde_json::from_value(serde_json::json!({
            "residual_tolerance": 1.0e-8,
            "max_outer_iterations": 24,
        }))
        .expect("known partial modal policy deserializes");
        assert_eq!(
            policy,
            FemEigenSolverPolicyIR {
                residual_tolerance: Some(1.0e-8),
                max_outer_iterations: Some(24),
                max_linear_iterations: None,
            }
        );

        let encoded = serde_json::to_value(&policy).expect("modal policy serializes");
        assert_eq!(
            encoded,
            serde_json::json!({
                "residual_tolerance": 1.0e-8,
                "max_outer_iterations": 24,
            })
        );
        let decoded: FemEigenSolverPolicyIR =
            serde_json::from_value(encoded).expect("partial modal policy round-trips");
        assert_eq!(decoded, policy);

        let error = serde_json::from_value::<FemEigenSolverPolicyIR>(serde_json::json!({
            "residual_tolerence": 1.0e-8,
        }))
        .expect_err("misspelled modal policy fields must not be silently ignored");
        assert!(error.to_string().contains("residual_tolerence"));
    }

    #[test]
    fn stage_waveform_origin_defaults_to_segment_start_and_round_trips() {
        let legacy: TimeStageContextIR = serde_json::from_value(serde_json::json!({
            "start_time_s": 10.5
        }))
        .expect("legacy stage context deserializes");
        assert_eq!(legacy.waveform_origin_time_s(), 10.5);
        assert_eq!(legacy.output_origin_time_s(), 10.5);

        let mut resumed = legacy;
        resumed.waveform_origin_time_s = Some(10.0);
        resumed.output_origin_time_s = Some(9.0);
        let decoded: TimeStageContextIR =
            serde_json::from_value(serde_json::to_value(&resumed).unwrap()).unwrap();
        assert_eq!(decoded.start_time_s, 10.5);
        assert_eq!(decoded.waveform_origin_time_s(), 10.0);
        assert_eq!(decoded.output_origin_time_s(), 9.0);
    }

    fn resolved_frozen_spins_fixture() -> ResolvedFrozenSpinsPlanIR {
        let mut hash = Sha256::new();
        hash.update(2_u64.to_le_bytes());
        hash.update([1_u8, 0_u8]);
        let mask_sha256 = format!("{:x}", hash.finalize());
        ResolvedFrozenSpinsPlanIR {
            schema_version: RESOLVED_FROZEN_SPINS_PLAN_SCHEMA_VERSION.to_string(),
            constraint_ids: vec!["pinned".to_string()],
            frozen_mask: vec![true, false],
            active_dof_count: 2,
            frozen_dof_count: 1,
            free_dof_count: 1,
            mask_sha256: mask_sha256.clone(),
            grid_or_mesh_fingerprint: "grid-v1".to_string(),
            source_state_revision: Some(7),
            all_active_dofs_frozen: false,
            certificate: SelectionCertificateIR {
                schema_version: SELECTION_CERTIFICATE_SCHEMA_VERSION.to_string(),
                evaluator_id: "selection.fdm_cell_center.v1".to_string(),
                constraint_ids: vec!["pinned".to_string()],
                authored_fingerprints: vec![SelectionAuthoredFingerprintIR {
                    constraint_id: "pinned".to_string(),
                    selector_sha256: "b".repeat(64),
                }],
                raw_candidate_dof_count: 1,
                inactive_candidate_dof_count: 0,
                active_dof_count: 2,
                frozen_dof_count: 1,
                free_dof_count: 1,
                bounds_m: Some([[0.5, 0.5, 0.5]; 2]),
                grid_or_mesh_fingerprint: "grid-v1".to_string(),
                source_state_revision: Some(7),
                mask_sha256,
                resolved_reference_sha256: "c".repeat(64),
                warnings: Vec::new(),
            },
        }
    }

    #[test]
    fn resolved_frozen_spins_round_trips_dense_mask_and_certificate() {
        let plan = resolved_frozen_spins_fixture();
        let encoded = serde_json::to_value(&plan).expect("resolved plan serializes");
        assert_eq!(encoded["active_dof_count"], serde_json::json!(2));
        assert_eq!(
            encoded["certificate"]["active_dof_count"],
            serde_json::json!(2)
        );
        let decoded: ResolvedFrozenSpinsPlanIR =
            serde_json::from_value(encoded).expect("resolved plan deserializes");
        assert_eq!(decoded, plan);
        decoded.validate_against_active_mask(&[true, true]).unwrap();
    }

    #[test]
    fn resolved_frozen_spins_rejects_bits_outside_active_domain_without_repair() {
        let plan = resolved_frozen_spins_fixture();
        let error = plan
            .validate_against_active_mask(&[false, true])
            .expect_err("certified frozen bit outside active domain must fail closed");
        assert!(error.contains("selection_resolved_mask_outside_active_domain"));
        assert_eq!(plan.frozen_mask, vec![true, false]);
    }

    #[test]
    fn resolved_frozen_spins_deserialization_rejects_intrinsic_mismatches() {
        let valid = serde_json::to_value(resolved_frozen_spins_fixture()).unwrap();
        let mutations = [
            ("/schema_version", serde_json::json!("wrong-plan.v1")),
            (
                "/certificate/schema_version",
                serde_json::json!("wrong-certificate.v1"),
            ),
            ("/frozen_mask", serde_json::json!([true, true])),
            ("/active_dof_count", serde_json::json!(1)),
            ("/frozen_dof_count", serde_json::json!(2)),
            ("/free_dof_count", serde_json::json!(0)),
            ("/all_active_dofs_frozen", serde_json::json!(true)),
            ("/mask_sha256", serde_json::json!("0".repeat(64))),
            (
                "/certificate/mask_sha256",
                serde_json::json!("0".repeat(64)),
            ),
            ("/certificate/raw_candidate_dof_count", serde_json::json!(2)),
            ("/certificate/active_dof_count", serde_json::json!(1)),
            (
                "/certificate/grid_or_mesh_fingerprint",
                serde_json::json!("other-grid"),
            ),
            ("/certificate/source_state_revision", serde_json::json!(8)),
            ("/certificate/constraint_ids", serde_json::json!(["other"])),
        ];

        for (path, replacement) in mutations {
            let mut payload = valid.clone();
            *payload.pointer_mut(path).expect("fixture path must exist") = replacement;
            let error = serde_json::from_value::<ResolvedFrozenSpinsPlanIR>(payload)
                .expect_err("invalid resolved cache payload must fail closed");
            assert!(
                error.to_string().contains("resolved_frozen_spins_invalid"),
                "path {path}: {error}"
            );
        }

        let mut coherently_mutated = valid;
        coherently_mutated["free_dof_count"] = serde_json::json!(0);
        coherently_mutated["certificate"]["free_dof_count"] = serde_json::json!(0);
        coherently_mutated["all_active_dofs_frozen"] = serde_json::json!(true);
        let error = serde_json::from_value::<ResolvedFrozenSpinsPlanIR>(coherently_mutated)
            .expect_err("active-domain count must reject coherent free/all-frozen mutation");
        assert!(error.to_string().contains("resolved_frozen_spins_invalid"));
    }
    use crate::{
        validate_fdm_exchange_pair_rules, ExecutionDevice, ExecutionPrecision,
        FdmExchangePairModeIR, FdmExchangePairRuleIR,
    };

    #[test]
    fn legacy_fdm_plan_defaults_gpu_charge_transports_to_empty() {
        let encoded = serde_json::to_value(FdmPlanIR::default()).expect("FDM plan serializes");
        assert!(encoded.get("fdm_gpu_charge_transports").is_none());
        let decoded: FdmPlanIR =
            serde_json::from_value(encoded).expect("legacy FDM plan deserializes");
        assert!(decoded.fdm_gpu_charge_transports.is_empty());
    }

    #[test]
    fn fdm_projection_policy_round_trips_with_stable_realization_identity() {
        let mut plan = FdmPlanIR::default();
        plan.projection_policy = Some(crate::FdmProjectionPolicyIR::UnitSphere);
        let encoded = serde_json::to_value(&plan).expect("FDM plan serializes");
        assert_eq!(encoded["projection_policy"], "unit_sphere");

        let decoded: FdmPlanIR = serde_json::from_value(encoded).expect("FDM plan deserializes");
        let policy = decoded
            .projection_policy
            .expect("projection policy must survive round-trip");
        assert_eq!(policy.as_str(), "unit_sphere");
        assert_eq!(
            policy.realization_version(),
            crate::FdmProjectionPolicyIR::UNIT_SPHERE_REALIZATION_VERSION
        );
    }

    #[test]
    fn fdm_single_precision_plan_serializes_complete_numeric_policy() {
        let mut plan = FdmPlanIR::default();
        plan.precision = ExecutionPrecision::Single;
        plan.precision_policy = crate::FdmPrecisionPolicyIR::resolve(ExecutionPrecision::Single);
        let encoded = serde_json::to_value(&plan).expect("FDM plan serializes");

        assert_eq!(encoded["precision_policy"]["storage"], "single");
        assert_eq!(encoded["precision_policy"]["compute"], "single");
        assert_eq!(encoded["precision_policy"]["fft"], "single");
        assert_eq!(encoded["precision_policy"]["reduction"], "double");
        assert_eq!(
            encoded["precision_policy"]["realization_id"],
            "fullmag.fdm.cuda.precision.single_storage_fp64_reduction.v1"
        );

        let decoded: FdmPlanIR =
            serde_json::from_value(encoded).expect("precision policy round-trips");
        decoded
            .precision_policy
            .validate_for(decoded.precision)
            .expect("round-tripped policy remains coherent");
    }

    #[test]
    fn fdm_precision_policy_rejects_unqualified_mixed_combination() {
        let mut policy = crate::FdmPrecisionPolicyIR::resolve(ExecutionPrecision::Single);
        policy.fft = ExecutionPrecision::Double;
        let error = policy
            .validate_for(ExecutionPrecision::Single)
            .expect_err("arbitrary mixed precision must fail closed");
        assert!(error.contains("fdm_precision_policy_mismatch"));
    }

    #[test]
    fn fem_eigen_execution_resolution_round_trips_stable_typed_tokens() {
        let resolution = FemEigenExecutionResolutionIR {
            requested_device: ExecutionDevice::Auto,
            resolved_device: ExecutionDevice::Gpu,
            requested_precision: ExecutionPrecision::Double,
            resolved_precision: ExecutionPrecision::Double,
            requested_engine: FemEigenEngineIR::Auto,
            resolved_engine: FemEigenEngineIR::GpuModalDeviceKrylov,
            fallback_used: false,
            fallback_reason: None,
            selection_reason: "fem_eigen.k0_periodic_airbox.auto_runtime_gpu".to_string(),
        };

        let encoded = serde_json::to_value(&resolution).expect("resolution serializes");
        assert_eq!(encoded["requested_device"], "auto");
        assert_eq!(encoded["resolved_device"], "gpu");
        assert_eq!(encoded["requested_precision"], "double");
        assert_eq!(encoded["resolved_precision"], "double");
        assert_eq!(encoded["requested_engine"], "auto");
        assert_eq!(encoded["resolved_engine"], "gpu_modal_device_krylov");
        assert_eq!(encoded["fallback_used"], false);
        assert!(encoded.get("fallback_reason").is_none());
        let decoded: FemEigenExecutionResolutionIR =
            serde_json::from_value(encoded).expect("resolution deserializes");
        assert_eq!(decoded, resolution);
    }

    #[test]
    fn fem_eigen_execution_resolution_accepts_legacy_gpu_engine_token() {
        let encoded = serde_json::json!({
            "requested_device": "gpu",
            "resolved_device": "gpu",
            "requested_precision": "double",
            "resolved_precision": "double",
            "requested_engine": "auto",
            "resolved_engine": "k0_poisson_airbox_gpu_petsc_slepc",
            "fallback_used": false,
            "selection_reason": "fem_eigen.k0_periodic_airbox.explicit_gpu"
        });
        let decoded: FemEigenExecutionResolutionIR =
            serde_json::from_value(encoded).expect("legacy GPU token deserializes");
        assert_eq!(
            decoded.resolved_engine,
            FemEigenEngineIR::GpuModalDeviceKrylov
        );
        let reencoded = serde_json::to_value(decoded).expect("canonical GPU token serializes");
        assert_eq!(reencoded["resolved_engine"], "gpu_modal_device_krylov");
    }

    #[test]
    fn fem_eigen_execution_resolution_serializes_floquet_dynamic_demag_engine_token() {
        let resolution = FemEigenExecutionResolutionIR {
            requested_device: ExecutionDevice::Cpu,
            resolved_device: ExecutionDevice::Cpu,
            requested_precision: ExecutionPrecision::Double,
            resolved_precision: ExecutionPrecision::Double,
            requested_engine: FemEigenEngineIR::Auto,
            resolved_engine: FemEigenEngineIR::FloquetAirboxCpuSchurSlepc,
            fallback_used: false,
            fallback_reason: None,
            selection_reason: "fem_eigen.floquet_airbox_dynamic_demag.explicit_cpu".to_string(),
        };
        let encoded = serde_json::to_value(&resolution).expect("resolution serializes");
        assert_eq!(encoded["resolved_engine"], "floquet_airbox_cpu_schur_slepc");
        let decoded: FemEigenExecutionResolutionIR =
            serde_json::from_value(encoded).expect("resolution deserializes");
        assert_eq!(decoded, resolution);
    }

    #[test]
    fn fem_mixed_topology_provenance_round_trips_typed_execution_contract() {
        let provenance = FemMixedTopologyProvenanceIR {
            requested_topology: FemMeshTopologyFamilyIR::MixedP1,
            resolved_topology: FemMeshTopologyFamilyIR::MixedP1,
            accepted_certificate_fingerprint: format!("sha256:{}", "a".repeat(64)),
            requested_device: ExecutionDevice::Auto,
            precision: ExecutionPrecision::Double,
            capability_status: FemMixedTopologyCapabilityStatusIR::Unsupported,
        };

        let encoded = serde_json::to_value(&provenance).expect("provenance serializes");
        assert_eq!(encoded["requested_topology"], "mixed_p1");
        assert_eq!(encoded["resolved_topology"], "mixed_p1");
        assert_eq!(encoded["requested_device"], "auto");
        assert_eq!(encoded["precision"], "double");
        assert_eq!(encoded["capability_status"], "unsupported");
        assert_eq!(
            encoded["accepted_certificate_fingerprint"],
            format!("sha256:{}", "a".repeat(64))
        );

        let decoded: FemMixedTopologyProvenanceIR =
            serde_json::from_value(encoded.clone()).expect("provenance deserializes");
        assert_eq!(decoded, provenance);
    }

    #[test]
    fn fredkin_koehler_demag_is_body_only_and_executable() {
        assert!(!RequestedFemDemagIR::FredkinKoehler.requires_airbox());
        assert!(RequestedFemDemagIR::FredkinKoehler.is_implemented());
        assert!(!ResolvedFemDemagIR::FredkinKoehler.requires_airbox());
        assert!(ResolvedFemDemagIR::FredkinKoehler.is_implemented());
        assert_eq!(
            ResolvedFemDemagIR::FredkinKoehler.provenance_name(),
            "fem_fredkin_koehler"
        );
    }

    #[test]
    fn generic_bem_and_fmm_remain_future_models() {
        assert!(!RequestedFemDemagIR::Bem.requires_airbox());
        assert!(!RequestedFemDemagIR::Bem.is_implemented());
        assert!(!RequestedFemDemagIR::Fmm.requires_airbox());
        assert!(!RequestedFemDemagIR::Fmm.is_implemented());
    }

    #[test]
    fn fdm_grid_certificate_round_trips_and_enforces_extent() {
        let certificate = FdmGridCertificateIR::new(
            [-2.0e-9, 0.0, 1.0e-9],
            [4, 3, 2],
            [1.0e-9, 2.0e-9, 3.0e-9],
            17,
            4_096,
        )
        .expect("resolved grid certificate should validate");
        let encoded = serde_json::to_vec(&certificate).expect("certificate serializes");
        let decoded: FdmGridCertificateIR =
            serde_json::from_slice(&encoded).expect("certificate deserializes");
        assert_eq!(decoded, certificate);

        let mut invalid = certificate.clone();
        invalid.extent_m[0] += 1.0e-12;
        let error = invalid.validate().expect_err("N*d mismatch must reject");
        assert!(error.contains("extent_m[0]"));
    }

    #[test]
    fn fdm_grid_certificate_rejects_active_count_and_fingerprint_tampering() {
        let certificate = FdmGridCertificateIR::new([0.0; 3], [2, 2, 1], [1.0e-9; 3], 3, 1_024)
            .expect("resolved grid certificate should validate");
        let mut active_invalid = certificate.clone();
        active_invalid.active_cells = 5;
        assert!(active_invalid
            .validate()
            .expect_err("active count beyond grid must reject")
            .contains("active_cells"));

        let mut hash_invalid = certificate;
        hash_invalid.grid_fingerprint.replace_range(..2, "00");
        assert!(hash_invalid
            .validate_against_masks(None, &[])
            .expect_err("fingerprint tampering must reject")
            .contains("fingerprint mismatch"));

        let topology_certificate = FdmGridCertificateIR::new_with_masks(
            [0.0; 3],
            [2, 2, 1],
            [1.0e-9; 3],
            2,
            1_024,
            Some(&[true, false, true, false]),
            &[1, 1, 2, 2],
        )
        .expect("topology certificate should validate")
        .with_region_legend(vec![
            FdmRegionLegendEntryIR {
                numeric_id: 1,
                object_id: "magnet-a".to_string(),
                region_id: "magnet-a:core".to_string(),
                priority: 0,
            },
            FdmRegionLegendEntryIR {
                numeric_id: 2,
                object_id: "magnet-b".to_string(),
                region_id: "magnet-b:core".to_string(),
                priority: 0,
            },
        ]);
        assert!(topology_certificate
            .validate_against_masks(Some(&[false, true, true, false]), &[1, 1, 2, 2])
            .expect_err("active topology swap must reject")
            .contains("fingerprint mismatch"));
    }

    #[test]
    fn fdm_grid_certificate_binds_deterministic_region_legend() {
        let certificate = FdmGridCertificateIR::new([0.0; 3], [2, 2, 1], [1.0e-9; 3], 2, 1_024)
            .expect("resolved grid certificate should validate")
            .with_region_legend(vec![FdmRegionLegendEntryIR {
                numeric_id: 1,
                object_id: "magnet".to_string(),
                region_id: "magnet:core".to_string(),
                priority: 0,
            }]);
        assert_eq!(certificate.region_legend.len(), 1);
        assert!(certificate
            .region_legend_fingerprint
            .as_deref()
            .is_some_and(|value| value.starts_with("sha256:")));
        let changed = certificate
            .clone()
            .with_region_legend(vec![FdmRegionLegendEntryIR {
                numeric_id: 1,
                object_id: "magnet".to_string(),
                region_id: "magnet:shell".to_string(),
                priority: 0,
            }]);
        assert_ne!(
            certificate.region_legend_fingerprint,
            changed.region_legend_fingerprint
        );
    }

    #[test]
    fn fdm_grid_certificate_rejects_unlisted_realized_region_id() {
        let certificate = FdmGridCertificateIR::new_with_masks(
            [0.0; 3],
            [2, 1, 1],
            [1.0e-9; 3],
            2,
            1_024,
            None,
            &[1, 2],
        )
        .expect("resolved grid certificate should validate")
        .with_region_legend(vec![FdmRegionLegendEntryIR {
            numeric_id: 1,
            object_id: "magnet".to_string(),
            region_id: "magnet:core".to_string(),
            priority: 0,
        }]);
        let error = certificate
            .validate_against_masks(None, &[1, 2])
            .expect_err("unknown realized region ID must fail closed");
        assert!(error.contains("has no legend entry"));
    }

    #[test]
    fn fdm_grid_certificate_rejects_realized_region_mask_without_legend() {
        let certificate = FdmGridCertificateIR::new_with_masks(
            [0.0; 3],
            [2, 1, 1],
            [1.0e-9; 3],
            2,
            1_024,
            None,
            &[1, 1],
        )
        .expect("resolved grid certificate should validate");
        let error = certificate
            .validate_against_masks(None, &[1, 1])
            .expect_err("realized region mask without legend must fail closed");
        assert!(error.contains("region legend is missing"));
    }

    #[test]
    fn region_mask_accepts_ids_above_255() {
        let region_mask = [0u32, 256, 1000];
        let legend = (1..=1000)
            .map(|numeric_id| FdmRegionLegendEntryIR {
                numeric_id,
                object_id: "body".to_string(),
                region_id: format!("grain_{numeric_id}"),
                priority: 0,
            })
            .collect();
        let certificate = FdmGridCertificateIR::new_with_masks(
            [0.0; 3],
            [3, 1, 1],
            [1e-9; 3],
            3,
            1_024,
            None,
            &region_mask,
        )
        .expect("region ids above 255 are valid u32 indices")
        .with_region_legend(legend);
        certificate
            .validate_region_legend(&region_mask)
            .expect("a 1000-entry legend decodes ids 256 and 1000");
    }

    #[test]
    fn cuda_heterogeneous_gate_accepts_uniform_and_core_heterogeneous_material() {
        let mut plan = FdmPlanIR::default();
        assert_eq!(plan.cuda_heterogeneous_material_error(), None);
        plan.material.ms_field = Some(vec![7.5e5; 4]);
        plan.material.alpha_field = Some(vec![0.05; 4]);
        plan.material.a_field = Some(vec![13e-12; 4]);
        assert_eq!(plan.cuda_heterogeneous_material_error(), None);
    }

    #[test]
    fn cuda_heterogeneous_gate_names_each_blocking_owner() {
        let cellwise_ms = || {
            let mut plan = FdmPlanIR::default();
            plan.material.ms_field = Some(vec![7.5e5; 4]);
            plan
        };
        let owner = |plan: &FdmPlanIR| {
            plan.cuda_heterogeneous_material_error()
                .expect("combination must be rejected")
        };

        let mut plan = cellwise_ms();
        plan.boundary_correction = Some("volume".to_string());
        assert!(owner(&plan).starts_with("fdm_cuda_heterogeneous_material_unsupported:boundary_correction"));

        let mut plan = cellwise_ms();
        plan.boundary_correction = Some("none".to_string());
        assert_eq!(plan.cuda_heterogeneous_material_error(), None);

        let mut plan = cellwise_ms();
        plan.temperature = Some(300.0);
        assert_eq!(plan.cuda_heterogeneous_material_error(), None);

        let mut plan = cellwise_ms();
        plan.sot_current_density = Some(1e10);
        assert!(owner(&plan).starts_with("fdm_cuda_heterogeneous_material_unsupported:spin_torque"));

        let mut plan = cellwise_ms();
        plan.rotated_interfacial_dmi = Some(1e-3);
        plan.precision = ExecutionPrecision::Double;
        assert_eq!(plan.cuda_heterogeneous_material_error(), None);
        plan.precision = ExecutionPrecision::Single;
        assert!(owner(&plan).starts_with("fdm_cuda_heterogeneous_material_unsupported:rotated_dmi_variable_ms"));

        let mut plan = FdmPlanIR::default();
        plan.material.ku1_field = Some(vec![1e4; 4]);
        plan.precision = ExecutionPrecision::Double;
        assert_eq!(plan.cuda_heterogeneous_material_error(), None);
        plan.precision = ExecutionPrecision::Single;
        assert!(owner(&plan).starts_with("fdm_cuda_heterogeneous_material_unsupported:spatial_material_requires_fp64"));

        let mut plan = FdmPlanIR::default();
        plan.material.anisotropy_axis_field = Some(vec![[0.0, 0.0, 1.0]; 4]);
        plan.precision = ExecutionPrecision::Double;
        assert_eq!(plan.cuda_heterogeneous_material_error(), None);
        plan.precision = ExecutionPrecision::Single;
        assert!(owner(&plan).starts_with("fdm_cuda_heterogeneous_material_unsupported:spatial_material_requires_fp64"));

        let mut plan = FdmPlanIR::default();
        plan.material.a_field = Some(vec![13e-12; 4]);
        plan.interfacial_dmi = Some(1e-3);
        plan.precision = ExecutionPrecision::Double;
        assert_eq!(plan.cuda_heterogeneous_material_error(), None);
        plan.precision = ExecutionPrecision::Single;
        assert!(owner(&plan).starts_with("fdm_cuda_heterogeneous_material_unsupported:dmi_variable_exchange"));
    }

    #[test]
    fn legacy_tuple_pairs_deserialize_as_explicit() {
        let rules: Vec<FdmExchangePairRuleIR> =
            serde_json::from_value(serde_json::json!([[1, 2, 4e-12]])).expect("legacy triple");
        assert_eq!(
            rules,
            vec![FdmExchangePairRuleIR {
                region_i: 1,
                region_j: 2,
                mode: FdmExchangePairModeIR::Explicit {
                    exchange_stiffness: 4e-12
                },
            }]
        );
        let typed = serde_json::to_value(&rules[0]).expect("typed rule serializes");
        assert_eq!(typed["mode"]["mode"], "explicit");
        let round_trip: FdmExchangePairRuleIR =
            serde_json::from_value(typed).expect("typed rule deserializes");
        assert_eq!(round_trip, rules[0]);
    }

    #[test]
    fn pair_rules_reject_self_pair_negative_and_nonfinite() {
        let rule = |region_i, region_j, mode| FdmExchangePairRuleIR {
            region_i,
            region_j,
            mode,
        };
        for invalid in [
            rule(3, 3, FdmExchangePairModeIR::Disabled),
            rule(0, 3, FdmExchangePairModeIR::Disabled),
            rule(1, 2, FdmExchangePairModeIR::HarmonicScale { scale: -0.5 }),
            rule(1, 2, FdmExchangePairModeIR::Explicit { exchange_stiffness: f64::NAN }),
        ] {
            assert!(validate_fdm_exchange_pair_rules(&[invalid]).is_err());
        }
        validate_fdm_exchange_pair_rules(&[rule(
            700,
            1000,
            FdmExchangePairModeIR::HarmonicScale { scale: 0.5 },
        )])
        .expect("large region ids are valid rule endpoints");
    }

    #[test]
    fn pair_rules_reject_conflicting_duplicates() {
        let disabled = FdmExchangePairRuleIR {
            region_i: 1,
            region_j: 2,
            mode: FdmExchangePairModeIR::Disabled,
        };
        let mirrored = FdmExchangePairRuleIR {
            region_i: 2,
            region_j: 1,
            ..disabled
        };
        validate_fdm_exchange_pair_rules(&[disabled, mirrored])
            .expect("identical duplicates are consistent");
        let conflicting = FdmExchangePairRuleIR {
            mode: FdmExchangePairModeIR::HarmonicScale { scale: 0.5 },
            ..mirrored
        };
        let error = validate_fdm_exchange_pair_rules(&[disabled, conflicting])
            .expect_err("conflicting rules for one pair must fail");
        assert!(error.contains("fdm_exchange_pair_rule_conflict"));
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MaterialFieldPlan {
    pub object_id: String,
    pub parameter: MaterialParameterNameIR,
    pub source_kind: MaterialFieldSourceKind,
    pub realization_location: MaterialFieldLocationIR,
    pub requires_sampling: bool,
    pub requires_mesh_revision: bool,
    pub warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realization_method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub statistics: Option<MaterialFieldStatisticsIR>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MaterialFieldStatisticsIR {
    pub sample_count: usize,
    pub min: f64,
    pub max: f64,
    pub mean: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum MaterialFieldSourceKind {
    Parent,
    #[default]
    Override,
    Gradient,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MaterialFieldAssetIR {
    pub asset_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_path: Option<String>,
    pub parameter: MaterialParameterNameIR,
    pub owner_object_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_region_id: Option<String>,
    #[serde(default)]
    pub mesh_id: String,
    #[serde(default)]
    pub mesh_generation_id: String,
    pub location: MaterialFieldLocationIR,
    pub component_count: u32,
    pub unit: String,
    pub values: Vec<f64>,
    #[serde(default)]
    pub min: f64,
    #[serde(default)]
    pub max: f64,
    #[serde(default)]
    pub mean: f64,
    #[serde(default)]
    pub provenance: MaterialFieldProvenanceIR,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct MaterialFieldProvenanceIR {
    pub source_kind: MaterialFieldSourceKind,
    pub algorithm: String,
    pub timing_ms: f64,
}
