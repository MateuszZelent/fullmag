//! Application-level project lifecycle primitives.
//!
//! This crate deliberately has no HTTP, UI, solver, or filesystem dependency.
//! A repository adapter owns archive parsing and durable publication.  The
//! application layer owns the document lifecycle and its revision/dirty
//! policy, so every entry point can use the same Create/Open/Save/Save As/
//! Close semantics.

pub mod adaptive_sweep_refinement;
pub mod agent_control;
mod antenna_inspection_bundle;
mod application;
mod batch_expansion;
mod coordinator;
mod declared_execution;
mod execution;
mod execution_profile;
mod execution_profile_binding;
mod file_repository;
mod legacy_live_execution;
mod preparation;
mod closed_loop_preparation;
mod retained_current_preparation;
mod retained_asset_field_preparation;
mod script_pipeline_acceptance;
mod project;
mod repository;
mod run_intent_materialization;
mod run_spec;
mod script_antenna_inspection_planning;
mod script_pipeline_compilation;
pub mod script_source_capture;
pub mod script_stage_contract;
pub mod script_stage_materialization;
mod study_artifact;
mod study_frequency_response_artifact;
pub mod fem_equilibrium_handoff;
mod modal_eigen_bundle;
mod modal_eigen_manifest;
pub mod parametric_cube_writer;

pub use study_frequency_response_artifact::{
    decode_frequency_response_index_bundle, decode_frequency_response_point_bundle,
    encode_frequency_response_index_bundle, encode_frequency_response_point_bundle,
    validate_frequency_response_sweep_bundles, FrequencyResponseBundle,
    FrequencyResponseBundleIdentity, FrequencyResponseBundleManifest,
    FrequencyResponsePayloadReference, FrequencyResponsePointMetadata,
    FrequencyResponsePointReference, FREQUENCY_RESPONSE_BUNDLE_MAX_BYTES,
    FREQUENCY_RESPONSE_CODEC_VERSION, FREQUENCY_RESPONSE_INDEX_CODEC_ID,
    FREQUENCY_RESPONSE_MANIFEST_MAX_BYTES, FREQUENCY_RESPONSE_POINT_CODEC_ID,
};
pub use modal_eigen_bundle::{
    decode_modal_eigen_bundle, encode_modal_eigen_bundle, ModalEigenBundle,
    MODAL_EIGEN_BUNDLE_CODEC_ID, MODAL_EIGEN_BUNDLE_CODEC_VERSION,
    MODAL_EIGEN_BUNDLE_MAX_BYTES, MODAL_EIGEN_OUTPUT_PORT,
};
pub use modal_eigen_manifest::{
    decode_modal_eigen_manifest_v2, encode_modal_eigen_manifest_v2,
    modal_eigen_manifest_v2_member_refs, ModalEigenManifestMember, ModalEigenManifestOwner,
    ModalEigenManifestRecovery, ModalEigenManifestV2, MODAL_EIGEN_MANIFEST_CODEC_ID,
    MODAL_EIGEN_MANIFEST_CODEC_VERSION, MODAL_EIGEN_MANIFEST_MAX_MEMBERS,
    MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES, MODAL_EIGEN_MANIFEST_SCHEMA_V2,
};
pub use parametric_cube_writer::{
    equilibrium_m_chunk_rel_path, mode_field_chunk_rel_path, should_retain_mode_field,
    CaseFailureRecord, CaseSlotStatus, CommittedCubeRevision, CompletedCasePayload,
    CubeCompleteness, CubeWriteError, EquilibriumScalarsPayload, ModalPointScalarsPayload,
    ModeField3DPayload, NominalMeshIdentity, ParametricAxisData, ParametricAxisInitSpec,
    ParametricAxisManifestEntry, ParametricCaseSlotManifest, ParametricCubeInitSpec,
    ParametricCubeManifest, ParametricCubeSnapshot, ParametricCubeWriter,
    FULLMAG_STUDY_MANIFEST_SCHEMA_V1, MAX_CHUNK_FILE_BYTES, MAX_CUBE_ARRAY_ELEMENTS,
    MAX_MANIFEST_JSON_BYTES, PARAMETRIC_CUBE_SCHEMA_V1,
};

mod study_execution_materialization;
mod task_execution;

pub use adaptive_sweep_refinement::{
    propose_bisection_midpoints_1d, propose_bisection_midpoints_2d, AdaptiveBisectionReport,
    BisectionTriggerReason, ProposedBisectionPoint, PLAQUETTE_HOLONOMY_NONTRIVIAL_KIND,
};
pub use antenna_inspection_bundle::{
    decode_antenna_inspection_bundle, encode_antenna_inspection_bundle, AntennaInspectionBundle,
    ANTENNA_INSPECTION_BUNDLE_CODEC_ID, ANTENNA_INSPECTION_BUNDLE_CODEC_VERSION,
    ANTENNA_INSPECTION_BUNDLE_MAX_BYTES,
};
pub use application::{
    ActiveExecution, ActiveExecutionPolicy, ApplicationError, CloseRequest, CloseResult,
    CreateProjectRequest, DirtyClosePolicy, DocumentMode, DocumentView, OpenProjectResult,
    ProjectApplication, SaveAsProjectRequest, SaveProjectRequest, SaveReceipt,
};
pub use batch_expansion::{
    bind_batch_case_output_storage, expand_independent_batch, materialize_independent_batch_case,
    BatchAxis, BatchAxisJoin, BatchAxisTarget, BatchAxisValues, BatchAxisValueKind, BatchCase,
    BatchExecutionStrategy, BatchExpansionError, BatchExpansionManifest, BatchExpansionRequest,
    BatchFailurePolicy,
    BatchRangeEndpoint, MaterializedBatchCase, validate_independent_batch_cases,
    BATCH_EXPANSION_MANIFEST_SCHEMA, BATCH_EXPANSION_MAX_CASES,
};
pub use coordinator::{
    CoordinatorCheckpoint, CoordinatorDisposition, CoordinatorError, CoordinatorMessage,
    CoordinatorPhase, CoordinatorTransition, DurableWorkerCoordinator, WorkerCoordinator,
    COORDINATOR_CHECKPOINT_SCHEMA, COORDINATOR_TRANSITION_SCHEMA, COORDINATOR_TRANSPORT_SCHEMA,
};
pub use declared_execution::bind_declared_execution;
pub use execution::{
    FrozenStageContextRefV1, FrozenStageSourceManifestRef,
    TERMINAL_RESOLVED_TASK_INPUT_SCHEMA, TERMINAL_WORKER_PROTOCOL_SCHEMA,
    RETAINED_CURRENT_RESOLVED_TASK_INPUT_SCHEMA, RETAINED_CURRENT_WORKER_PROTOCOL_SCHEMA,
    RETAINED_ASSET_FIELD_RESOLVED_TASK_INPUT_SCHEMA, RETAINED_ASSET_FIELD_WORKER_PROTOCOL_SCHEMA,
    resolved_inputs_sha256, study_task_input_fingerprint, AttemptId, ClaimIdentity, ExecutionError,
    LeaseToken, ObservationState, OwnershipEpoch, ProtocolDisposition, ResolvedInput,
    ResolvedStudyArtifact, ResolvedTaskInput, ResourceBudget, ResourceKind, ResourceLease,
    ResourceLeaseRegistry, RetryAction, RetryDecision, RetryTrigger, ScientificAssessment,
    TaskClaim, TaskId, TaskLifecycle, TaskReadiness, TaskRecord, WorkerCommand,
    WorkerCommandEnvelope, WorkerCommandInbox, WorkerEvent, WorkerEventEnvelope,
    WorkerInboxCheckpoint, WorkerProtocolLedger, LEGACY_RESOLVED_TASK_INPUT_SCHEMA,
    CLOSED_LOOP_RESOLVED_TASK_INPUT_SCHEMA, CLOSED_LOOP_WORKER_PROTOCOL_SCHEMA, RESOLVED_TASK_INPUT_SCHEMA, RETRY_DECISION_SCHEMA, WORKER_INBOX_SCHEMA, WORKER_PROTOCOL_SCHEMA,
};
pub use execution_profile::{
    materialize_execution_request, materialize_referenced_execution,
    validate_execution_materialization,
};
pub use execution_profile_binding::bind_materialized_execution;
pub use legacy_live_execution::{
    legacy_live_execution_profile, migrate_legacy_live_execution,
    LegacyLiveExecutionMigration, LEGACY_LIVE_EXECUTION_PROFILE_ID,
    LEGACY_LIVE_EXECUTION_PROFILE_VERSION,
};
pub use file_repository::{FileProjectRepository, FileRepositoryError};
pub use fem_equilibrium_handoff::{
    decode_fem_relax_stage_handoff, encode_fem_relax_stage_handoff,
    FemRelaxStageHandoff, FemRelaxStageHandoffProducer,
    FEM_RELAX_STAGE_HANDOFF_CODEC_ID, FEM_RELAX_STAGE_HANDOFF_CODEC_VERSION,
    FEM_RELAX_STAGE_HANDOFF_MAX_BYTES, FEM_RELAX_STAGE_HANDOFF_PORT_ID,
};
pub use closed_loop_preparation::{AcceptedPreparationProof, AcceptedPreparationReceipt, ClosedLoopPreparationPlan, ClosedLoopPreparationReceipt, CLOSED_LOOP_PREPARATION_SCHEMA, CLOSED_LOOP_PREPARATION_BINDING_SCHEMA};
pub use retained_current_preparation::{RetainedCurrentPreparationPlan, RetainedCurrentPreparationReceipt, RETAINED_CURRENT_PREPARATION_SCHEMA, RETAINED_CURRENT_PREPARATION_PLAN_SCHEMA, RETAINED_CURRENT_PREPARATION_BINDING_SCHEMA};
pub use retained_asset_field_preparation::{RetainedAssetFieldPreparationPlan, RetainedAssetFieldPreparationReceipt,
    RETAINED_ASSET_FIELD_PREPARATION_PLAN_SCHEMA, RETAINED_ASSET_FIELD_PREPARATION_SCHEMA,
    RETAINED_ASSET_FIELD_PREPARATION_BINDING_SCHEMA};
pub use script_pipeline_acceptance::{bind_fmr_map_handoff_contract, bind_scene_study_authored_initial_state_ports, bind_scene_study_authored_initial_states, bind_scene_study_physical_state_flow, compile_accepted_closed_loop_pipeline, validate_accepted_script_pipeline_source, validate_script_source_assets, AcceptedScriptPipeline, SCRIPT_PIPELINE_SOURCE_ASSET_ID, SCRIPT_PIPELINE_SOURCE_SCHEMA};
pub use preparation::{
    materialize_antenna_external_lead_inspection_preparation_from_problem,
    materialize_fdm_preparation_from_problem, materialize_fem_preparation_from_problem,
    AcceptedRunPreparationSource, PreparationBinding, PreparationMaterializationError,
    PreparationReceipt, PreparationReceiptError, ACCEPTED_RUN_PREPARATION_SOURCE_SCHEMA,
    PREPARATION_BINDING_SCHEMA, PREPARATION_RECEIPT_SCHEMA,
};
pub use project::{
    DefinitionRevision, JsonEnvelopeError, MigrationReport, OpaqueAsset, OpaqueDocument,
    ProjectDefinition, ProjectDefinitionError, ProjectEnvelope, ProjectId, ProjectIdError,
    ProjectPathError, ProjectSource, ProjectTarget, RawJsonEnvelope, CURRENT_PROJECT_SCHEMA,
    CURRENT_SCENE_SCHEMA,
};
pub use repository::{
    CommitOverwritePolicy, DurabilityGuarantee, ProjectRepository, RepositoryCommitRequest,
    RepositoryCommitResult, RepositoryOpenResult,
};
pub use run_spec::{
    ImmutableAssetReference, ProjectSnapshot, RequestedExecution, RequestedResourceBudget,
    RunDependency, RunId, RunIntent, RunIntentLedger, RunSpecError, RunSpecification, StudyId,
    StudyReference, SubmitDisposition, SubmitReceipt, RUN_INTENT_SCHEMA, RUN_SPEC_SCHEMA,
};
pub use run_intent_materialization::{
    materialize_run_intent, prepare_run_intent_materialization, PreparedRunIntentMaterialization,
    RunIntentAuthoring,
};
pub use script_antenna_inspection_planning::plan_script_antenna_inspection;
pub use script_pipeline_compilation::{
    materialize_script_pipeline_with_output_policy_bounded, script_execution_id, CompiledScriptExecution,
    ScriptPipelineCompilation, ScriptPipelineNodeBinding, ScriptPipelineNodeKind,
};
pub use study_artifact::{
    validate_study_history_field, validate_study_history_scalar_row, STUDY_HISTORY_SCALAR_COLUMNS,
    materialize_study_state_at_terminal_clock, encode_frozen_study_state, FrozenMagnetizationStateArtifact, STUDY_FROZEN_STATE_CODEC_ID,
    STUDY_FROZEN_STATE_CODEC_VERSION, STUDY_FROZEN_STATE_SCHEMA,
    decode_magnetization_field_semantics, decode_study_artifact, decode_study_artifact_bytes,
    encode_study_scalar_artifact, p2_magnetization_formulation, study_artifact_content_sha256,
    study_state_layout_sha256,
    AntennaInspectionArtifact, DecodedStudyArtifact, MagnetizationStateArtifact,
    StudyScalarArtifact, MAGNETIZATION_STATE_IDENTITY_SCHEMA, STUDY_ANTENNA_INSPECTION_CODEC_ID,
    STUDY_ANTENNA_INSPECTION_CODEC_VERSION, STUDY_MAGNETIZATION_CODEC_ID,
    STUDY_MAGNETIZATION_CODEC_VERSION, STUDY_SCALAR_ARTIFACT_SCHEMA, STUDY_SCALAR_CODEC_ID,
    STUDY_SCALAR_CODEC_VERSION,
};
pub use study_execution_materialization::{
    bind_study_execution_entries, materialize_captured_study_input, materialize_study_execution,
    CapturedStudyExecutionInput,
    StudyStepExecutionInput,
};
