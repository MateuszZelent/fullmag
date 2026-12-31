import { parseBuildIdentity } from "./buildIdentity";
import { isMicroLabDeviceStatusResource, normalizeUploadConflictPolicy } from "./apiTypes";
import {
  downloadBinaryToDevice as performAuthenticatedBinaryDownload,
  fetchAuthenticatedBlob as performAuthenticatedBlobFetch,
  type AuthenticatedBinaryFetchClient,
  type AuthenticatedBinaryFetchOptions,
  type AuthenticatedBlobResult,
  type AuthenticatedQueryParams,
  type BinaryDownloadResult,
} from "./authenticatedMedia";
import { createServerFsApi, type ServerFsApi, type ServerFsTransport } from "./serverFsApi";
import { createSessionFilesApi, type SessionFilesApi } from "./sessionFilesApi";
import type { LimitApprovalResource, LimitDecisionRequest, WorkspaceLimitsPatch, WorkspaceLimitsResource } from "./apiTypes";
import type {
  RunnerControl, RunnerControlReceipt, RunnerDetail, RunnerList, RunnerLog,
  RunnerPartition, RunnerReadiness, RunnerReceipt, RunnerReserve,
} from "./microLabRunners";
import { SESSION_LIMIT_APPROVALS_PATH, SESSION_LIMIT_APPROVAL_PATH, PLATFORM_MICROLAB_STUDY_SWEEPS_FMR_MAP_PATH, PLATFORM_MICROLAB_STUDY_SWEEPS_RUN_CANCEL_PATH } from "./apiPaths";
import { decodeFmrMap, type DecodedFmrMap } from "./codecs/fmrMapCodec";
import type { MaterialLibraryResource, MaterialLibraryMutationResource, MaterialLibraryWriteRequest, MaterialLibraryUpdateRequest, MaterialLibraryDeleteRequest, MaterialLibraryDeleteResource, SceneMaterialSource } from "./apiTypes";
import type { MaterialVersionMutationResource, MaterialVersionPublishRequest, MaterialVersionUpdateRequest } from "./apiTypes";
import type {
  AnalyticalModelEvaluateRequest,
  AnalyticalModelEvaluateResult,
  AnalyticalModelFitRequest,
  AnalyticalModelFitResult,
  AnalyticalModelLibraryDeleteRequest,
  AnalyticalModelLibraryDeleteResource,
  AnalyticalModelLibraryResource,
  AnalyticalModelLibraryUpdateRequest,
  AnalyticalModelValidateRequest,
  AnalyticalModelValidateResult,
  UserAnalyticalModelMutationResource,
  UserAnalyticalModelWriteRequest,
} from "./apiTypes";
import {
  WORKSPACE_MATERIAL_LIBRARY_PATH, WORKSPACE_MATERIAL_LIBRARY_ENTRY_PATH,
  WORKSPACE_MATERIAL_LIBRARY_VERSIONS_PATH, WORKSPACE_MATERIAL_LIBRARY_VERSION_PATH,
  WORKSPACE_ANALYTICAL_MODELS_PATH, WORKSPACE_ANALYTICAL_MODEL_ENTRY_PATH,
} from "./apiPaths";
import { MODEL_OBJECT_SOURCE_SURFACE_PATH, MODEL_OBJECT_SOURCE_SURFACE_TOPOLOGY_PATH } from "./apiPaths";
import type { ImportedSourceSurfaceResource, ImportedSourceSurfaceQuery } from "./apiTypes";

import { microLabModule } from "../remote/microLabModule";
import { savedPlanarFrameMatches } from "./savedPlanarIdentity";
import type { SavedPlanarQuery, SavedPlanarResource } from "./apiTypes";
import { PROJECT_SAVED_PLANAR_META_PATH, PROJECT_SAVED_PLANAR_SCALAR_PATH, PROJECT_SAVED_PLANAR_VECTORS_PATH, PROJECT_SAVED_PLANAR_OCCUPANCY_PATH } from "./apiPaths";
import { WORKSPACE_ITEM_PLAYBACK_PATH, WORKSPACE_ITEM_PLAYBACK_FRAME_PATH, WORKSPACE_ITEM_PLAYBACK_GEOMETRY_PATH } from "./apiPaths";
import type { SavedPlaybackResource } from "./savedResultsPlayback";
import { artifactFieldResponseIdentityError } from "./artifactFieldResponseIdentity";
import { objectMeshPolicyWireRequest } from "./objectMeshPolicyWire";
import { safeRandomUuid } from "../../shared/utils/safeRandomUuid";
import { decodeParametricCubeFmpc01 } from "../../shared/codecs/parametricCubeCodec";
import { API_INSTANCE_HEADER, isApiInstanceId, resolveApiInstancePin } from "./apiInstancePin";
import {
  canonicalizeApiDiagnosticPath,
  normalizeControlRoomApiBase,
  resolveControlRoomApiBase,
  resolveLocalWindowBridgeCapability,
  rewriteSessionScopedApiPath,
  sameControlRoomApiOrigin,
} from "./apiRuntimeTarget";
import {
  ANALYSIS_FREQUENCY_DOMAIN_MANIFEST_V1_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_BRANCHES_V2_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_DIAGNOSTICS_V2_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_SOLVER_DIAGNOSTICS_V1_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_DISPERSION_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_FIELD_SWEEP_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_MODE_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_MODE_FIELD_META_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_SPECTRUM_V2_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_SPECTRUM_V3_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_FOURIER_SPECTRUM_V1_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_FOURIER_SPECTRUM_V2_PATH,
  RUN_EIGEN_FOURIER_QUERY_PATH,
  SESSION_EIGEN_FOURIER_QUERY_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_FMR_KITTEL_FIT_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_FMR_PEAKS_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_FMR_RESONANCE_FITS_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_DIAGNOSTICS_V1_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_FIELD_META_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_FREQUENCY_POINT_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_MAGNETIC_SWEEP_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_CANCEL_REQUESTED_V1_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_PROGRESS_V1_PATH,
  ANALYSIS_FREQUENCY_RESPONSE_MAGNETIC_SWEEP_V1_PATH,
  ANALYSIS_DYNAMIC_STRUCTURE_FACTOR_V1_PATH,
  ANALYSIS_RESULT_AXIS_VALUES_PATH,
  ANALYSIS_RESULT_BRANCH_PATH,
  ANALYSIS_RESULT_BRANCH_POINTS_PATH,
  ANALYSIS_RESULT_BRANCHES_PATH,
  ANALYSIS_RESULT_DATASET_PATH,
  ANALYSIS_RESULT_DATASETS_PATH,
  ANALYSIS_RESULT_ITEM_PATH,
  ANALYSIS_RESULT_ITEMS_PATH,
  ANALYSIS_RESULT_PROJECTION_PATH,
  ANALYSIS_RESULT_RELATION_PATH,
  ANALYSIS_RESULT_RELATIONS_PATH,
  ANALYSIS_RESULT_SAMPLES_PATH,
  ANALYSIS_MTJ_BIAS_CURRENT_SWEEP_PATH,
  ANALYSIS_MTJ_IV_SWEEP_PATH,
  ANALYSIS_MTJ_RF_FREQUENCY_SWEEP_PATH,
  ANALYSIS_MTJ_SPATIAL_FFT_FIELD_PATH,
  ANALYSIS_MTJ_SPATIAL_FFT_PATH,
  ANALYSIS_PARAMETRIC_CUBE_MANIFEST_PATH,
  ANALYSIS_PARAMETRIC_CUBE_MODE_FIELD_PATH,
  ANALYSIS_PARAMETRIC_CUBE_TENSOR_PATH,
  ANALYSIS_RUN_PARAMETRIC_CUBE_MANIFEST_PATH,
  ANALYSIS_RUN_PARAMETRIC_CUBE_MODE_FIELD_PATH,
  ANALYSIS_RUN_PARAMETRIC_CUBE_TENSOR_PATH,
  ANALYSIS_SPIN_WAVE_GAMMA_V1_PATH,
  ANALYSIS_MFM_LIFT_SCAN_PATH,
  ANALYSIS_RUN_MFM_LIFT_SCAN_PATH,
  ANALYSIS_ANALYTICAL_MODEL_EVALUATE_PATH,
  ANALYSIS_ANALYTICAL_MODEL_FIT_PATH,
  ANALYSIS_ANALYTICAL_MODEL_VALIDATE_PATH,
  ANALYSIS_OBJECT_TOPOLOGICAL_CHARGE_PATH,
  ANALYSIS_HYSTERESIS_POINTS_PATH,
  ANALYSIS_HYSTERESIS_METRICS_PATH,
  ANALYSIS_HYSTERESIS_SATURATION_PATH,
  ANALYSIS_HYSTERESIS_ADAPTIVE_REFINEMENT_PATH,
  ANALYSIS_HYSTERESIS_BRANCHES_PATH,
  ANALYSIS_HYSTERESIS_BOOKMARKS_PATH,
  ANALYSIS_HYSTERESIS_FAMILY_PATH,
  ANALYSIS_HYSTERESIS_FAMILY_VARIANT_POINTS_PATH,
  ANALYSIS_HYSTERESIS_MINOR_LOOPS_PATH,
  ANALYSIS_HYSTERESIS_REVERSAL_FIELDS_PATH,
  ANALYSIS_HYSTERESIS_POINT_PATH,
  ANALYSIS_HYSTERESIS_STAGE_SETTLE_TRACE_PATH,
  ANALYSIS_HYSTERESIS_SETTLE_TRACE_PATH,
  ANALYSIS_HYSTERESIS_SUPERVISOR_LOG_PATH,
  ANALYSIS_HYSTERESIS_SUPERVISOR_COMPARISON_VARIANT_PATH,
  API_CONTRACT_VERSION_HEADER,
  SCRIPT_AUTHORING_PIN_HEADER,
  DATA_FIELD_AVAILABILITY_PATH,
  DATA_FIELDS_PATH,
  DATA_FROZEN_SPINS_RESOLVED_MASK_PATH,
  DATA_QUANTITIES_PATH,
  DATA_ARTIFACT_CONTENT_PATH,
  DATA_ARTIFACT_PATH,
  DATA_ARTIFACTS_PATH,
  MODEL_SCRIPT_SAVE_AS_PATH,
  SESSION_TEXTURES_FRAME_PATH,
  SESSION_TEXTURES_STATUS_PATH,
  SESSION_TEXTURES_SUBSCRIPTION_PATH,
  SESSION_TEXTURES_SUBSCRIPTIONS_PATH,
  ANALYSIS_TEXTURES_JOB_CANCEL_PATH,
  ANALYSIS_TEXTURES_JOB_PATH,
  ANALYSIS_TEXTURES_JOBS_PATH,
  ANALYSIS_TEXTURES_RESULT_BLOCK_PATH,
  ANALYSIS_TEXTURES_RESULT_EVENTS_PATH,
  ANALYSIS_TEXTURES_RESULT_PATH,
  ANALYSIS_TEXTURES_RESULT_TRACKS_PATH,
  ANALYSIS_REPORT_PPTX_DOWNLOAD_PATH,
  ANALYSIS_REPORTS_PPTX_PATH,
  PERSISTENCE_ASSET_IMPORT_FROM_SESSION_PATH,
  PERSISTENCE_IMPORT_INSPECTIONS_FROM_PATH_PATH,
  PERSISTENCE_IMPORTS_FROM_PATH_PATH,
  PERSISTENCE_IMPORTS_UPLOAD_PATH,
  PERSISTENCE_PROJECT_DOWNLOAD_PATH,
  PERSISTENCE_PROJECT_OPEN_PATH_PATH,
  PERSISTENCE_PROJECT_RECORD_OUTCOME_PATH,
  PERSISTENCE_PROJECT_SAVE_PATH,
  PERSISTENCE_PROJECT_UPLOAD_PATH,
  PLATFORM_PUBLIC_CONTEXT_PATH,
  PLATFORM_RUNTIME_CONTEXT_PATH,
  WORKSPACE_ITEM_ARCHIVE_PATH,
  WORKSPACE_ITEM_CONTENT_PATH,
  WORKSPACE_ITEM_DOWNLOAD_PATH,
  WORKSPACE_ITEM_THUMBNAIL_PATH,
  DATA_ANTENNA_FIELD_SOLUTION_PATH,
  DATA_ANTENNA_FIELD_SOLUTION_PAYLOAD_PATH,
  DATA_ANTENNA_EXTERNAL_LEAD_INSPECTION_PATH,
  DATA_ANTENNA_EXTERNAL_LEAD_INSPECTION_DISPLAY_PATH,
  DATA_ANTENNA_EXTERNAL_LEAD_INSPECTION_PAYLOAD_PATH,
  DATA_ANTENNA_STAGE_OUTPUT_CATALOG_PATH,
  DATA_ANTENNA_SOURCE_SPECTRUM_PATH,
  DATA_ANTENNA_SOURCE_SPECTRUM_PAYLOAD_PATH,
  DATA_DOMAIN_META_PATH,
  DATA_DOMAIN_FDM_MULTILAYER_LAYOUT_PATH,
  DATA_DOMAIN_FDM_MULTILAYER_LAYER_ACTIVE_MASK_PATH,
  DATA_DOMAIN_FDM_MULTILAYER_LAYER_REGION_MEMBERSHIP_PATH,
  DATA_DOMAIN_FDM_MULTILAYER_LAYER_REGION_MEMBERSHIPS_PATH,
  DATA_DOMAIN_TOPOLOGY_PATH,
  DATA_FDM_REGION_MEMBERSHIP_BINARY_PATH,
  DATA_FDM_REGION_MEMBERSHIP_SCOPED_PATH,
  DATA_FDM_REGION_MEMBERSHIPS_PATH,
  DATA_FIELD_META_PATH,
  DATA_PLANAR_FIELD_EMPTY_MASK_PATH,
  DATA_PLANAR_FIELD_MESH_OVERLAY_PATH,
  DATA_PLANAR_FIELD_META_PATH,
  DATA_PLANAR_FIELD_PROBE_PATH,
  DATA_PLANAR_FIELD_PROFILE_PATH,
  DATA_PLANAR_FIELD_RENDER_PNG_PATH,
  DATA_PLANAR_FIELD_SCALAR_PATH,
  DATA_PLANAR_FIELD_VECTORS_PATH,
  DATA_PLANAR_DEFAULT_FIELD_EMPTY_MASK_PATH,
  DATA_PLANAR_DEFAULT_FIELD_MESH_OVERLAY_PATH,
  DATA_PLANAR_DEFAULT_FIELD_META_PATH,
  DATA_PLANAR_DEFAULT_FIELD_PROBE_PATH,
  DATA_PLANAR_DEFAULT_FIELD_PROFILE_PATH,
  DATA_PLANAR_DEFAULT_FIELD_RENDER_PNG_PATH,
  DATA_PLANAR_DEFAULT_FIELD_SCALAR_PATH,
  DATA_PLANAR_DEFAULT_FIELD_VECTORS_PATH,
  DATA_FIELD_VECTOR_PATH,
  DATA_OBSERVATION_FRAME_MAGNETIZATION_PATH,
  DATA_OBSERVATION_FRAME_PATH,
  DATA_OBSERVATION_FRAMES_PATH,
  DATA_MESH_REGION_MEMBERSHIP_PATH,
  DATA_MESH_REGION_MEMBERSHIPS_PATH,
  EXPECTED_API_CONTRACT_VERSION,
  DATA_SCALARS_PATH,
  DATA_TABLE_COLUMNS_PATH,
  DATA_TABLE_PATH,
  DATA_TABLE_ROWS_PATH,
  DATA_TABLE_ROWS_BINARY_PATH,
  DATA_TABLES_PATH,
  DIAGNOSTICS_CPU_PATH,
  DIAGNOSTICS_ENGINE_LOG_PATH,
  DIAGNOSTICS_GPU_PATH,
  DIAGNOSTICS_SESSION_ERRORS_PATH,
  DIAGNOSTICS_RUN_PERFORMANCE_PATH,
  DIAGNOSTICS_SOLVER_PROFILE_PATH,
  MESHING_CAPABILITIES_PATH,
  MESHING_BUILDS_PATH,
  MESHING_BUILDS_CURRENT_PATH,
  MESH_BUILD_CURRENT_CANCEL_PATH,
  MESHING_BUILDS_LATEST_SUCCESSFUL_PATH,
  MESHING_HISTOGRAM_BIN_ELEMENTS_PATH,
  MESHING_PERIODIC_PAIRS_PATH,
  MESHING_CAD_ENTITIES_PATH,
  MESHING_PERIODIC_PAIRS_BINARY_PATH,
  MESHING_SHARED_DOMAIN_CROSS_SECTION_IMAGE_PATH,
  MESHING_SHARED_DOMAIN_CROSS_SECTION_PATH,
  MESHING_SHARED_DOMAIN_CROSS_SECTION_QUALITY_PATH,
  MESHING_SEMANTICS_PATH,
  MESHING_SHARED_DOMAIN_POLICY_PATH,
  MESHING_SHARED_DOMAIN_QUALITY_DATA_PATH,
  MESHING_SHARED_DOMAIN_QUALITY_GATES_PATH,
  MESHING_SHARED_DOMAIN_QUALITY_PATH,
  MESHING_SHARED_DOMAIN_REALIZED_SIZE_FIELDS_PATH,
  MESHING_SHARED_DOMAIN_REPORT_PATH,
  MESHING_OBJECT_POLICY_PATH,
  MESHING_OBJECT_TOPOLOGY_PATH,
  MESHING_OBJECT_QUALITY_PATH,
  MESHING_OBJECT_REPORT_PATH,
  MESHING_OBJECT_SIZE_FIELD_PATH,
  MESHING_PART_TOPOLOGY_PATH,
  MESHING_REGION_QUALITY_PATH,
  MESHING_SHARED_DOMAIN_MANIFEST_PATH,
  MESHING_SHARED_DOMAIN_TOPOLOGY_PATH,
  MESHING_SUMMARY_PATH,
  MESHING_AIRBOX_ESTIMATE_PATH,
  MESHING_UNIVERSE_POLICY_PATH,
  MESHING_UNIVERSE_QUALITY_PATH,
  MESHING_UNIVERSE_REPORT_PATH,
  MODEL_GEOMETRY_CAPABILITIES_PATH,
  MODEL_GEOMETRY_DIAGNOSTIC_PATH,
  MODEL_GEOMETRY_DIAGNOSTICS_PATH,
  MODEL_GEOMETRY_REALIZATION_CURRENT_PATH,
  MODEL_GEOMETRY_REALIZATIONS_PATH,
  MODEL_GEOMETRY_VALIDATION_PATH,
  MODEL_READINESS_PATH,
  MODEL_FROZEN_SPIN_PATH,
  MODEL_FROZEN_SPINS_PATH,
  MODEL_FROZEN_SPINS_PREVIEW_ACTIVATE_PATH,
  MODEL_FROZEN_SPINS_PREVIEW_PATH,
  MODEL_FROZEN_SPINS_PREVIEWS_PATH,
  MODEL_COUPLINGS_PATH,
  MODEL_CURRENT_TRANSPORT_PATH,
  MODEL_CURRENT_TRANSPORTS_PATH,
  MODEL_FIELD_DRIVE_PATH,
  MODEL_FIELD_DRIVES_PATH,
  MODEL_MASK_FIELD_DRIVE_PATH,
  MODEL_MASK_FIELD_DRIVES_PATH,
  MODEL_READY_ANTENNA_TERMS_PATH,
  MODEL_READY_ANTENNAS_PATH,
  MODEL_SPIN_TRANSPORT_PATH,
  MODEL_SPIN_TRANSPORTS_PATH,
  MODEL_SPIN_INTERFACES_PATH,
  MODEL_TRANSPORT_VALIDATION_PATH,
  MODEL_TUNNEL_BARRIER_PATH,
  MODEL_TUNNEL_BARRIERS_PATH,
  MODEL_EXCHANGE_BIAS_INTERFACE_PATH,
  MODEL_EXCHANGE_BIAS_INTERFACES_PATH,
  MODEL_INTERFACIAL_ANISOTROPY_PATH,
  MODEL_INTERFACIAL_ANISOTROPIES_PATH,
  MODEL_EXTERNAL_CIRCUIT_PATH,
  MODEL_EXTERNAL_CIRCUITS_PATH,
  MODEL_MTJ_VALIDATION_PATH,
  MODEL_MAGNETIZATION_ASSET_PATH,
  MODEL_MATERIAL_FIELDS_PATH,
  MODEL_MATERIAL_PATH,
  MODEL_OBJECT_GEOMETRY_PATH,
  MODEL_OBJECT_INTERACTION_PATH,
  MODEL_OBJECT_PATH,
  MODEL_OBJECT_REGION_DUPLICATE_PATH,
  MODEL_OBJECT_REGION_PATH,
  MODEL_OBJECT_REGIONS_REORDER_PATH,
  MODEL_OBJECT_REGIONS_PATH,
  MODEL_OBJECTS_PATH,
  MODEL_PHYSICS_GRAPH_PATH,
  ANALYSIS_FDM_BLOCH_CANCEL_PATH,
  ANALYSIS_FDM_BLOCH_JOB_PATH,
  ANALYSIS_FDM_BLOCH_JOBS_PATH,
  ANALYSIS_FDM_BLOCH_MODE_PATH,
  ANALYSIS_POSTPROCESSING_DEFINITION_PATH,
  ANALYSIS_ANALYTIC_REFERENCE_MODELS_PATH,
  ANALYSIS_POSTPROCESSING_DEFINITIONS_PATH,
  MODEL_PLANAR_MONITOR_DUPLICATE_PATH,
  MODEL_PLANAR_MONITOR_PATH,
  MODEL_PLANAR_MONITORS_PATH,
  MODEL_REGION_PATH,
  MODEL_REGION_DIAGNOSTICS_PATH,
  MODEL_REALIZED_REGIONS_PATH,
  MODEL_REGIONS_PATH,
  MODEL_SCENE_PATH,
  MODEL_SPIN_TORQUE_PATH,
  MODEL_SPIN_TORQUES_PATH,
  MODEL_OERSTED_FIELD_PATH,
  MODEL_OERSTED_FIELDS_PATH,
  MODEL_SCRIPT_PATH,
  MODEL_SCRIPT_ANALYZE_PATH,
  MODEL_SCRIPT_APPLY_PATH,
  MODEL_SCRIPT_BIND_PATH,
  MODEL_SCRIPT_PATCH_PATH,
  MODEL_SCRIPT_RESTORE_PATH,
  MODEL_SCRIPT_SAVE_PATH,
  MODEL_STUDY_PATH,
  MODEL_TRANSACTIONS_PATH,
  MODEL_SYNCS_PATH,
  MODEL_UNIVERSE_PATH,
  PERSISTENCE_ASSET_IMPORT_PATH,
  PERSISTENCE_CHECKPOINT_PATH,
  PERSISTENCE_CHECKPOINT_RESTORE_PATH,
  PERSISTENCE_CHECKPOINTS_PATH,
  PERSISTENCE_EXPORTS_PATH,
  PERSISTENCE_FIELD_STATE_EXPORTS_PATH,
  PERSISTENCE_FIELD_STATE_IMPORT_INSPECTIONS_PATH,
  PERSISTENCE_FIELD_STATE_IMPORTS_PATH,
  PERSISTENCE_IMPORT_INSPECTIONS_PATH,
  PERSISTENCE_IMPORTS_PATH,
  PERSISTENCE_PROJECT_OPEN_PATH,
  PERSISTENCE_PROJECT_AUTHORING_PATH,
  PERSISTENCE_PROJECT_FROM_SCRIPT_PATH,
  PERSISTENCE_PROJECTS_PATH,
  PROJECT_MATERIALIZED_DATASET_PATH,
  PROJECT_MATERIALIZED_DATASET_SLICE_PATH,
  PROJECT_SOLUTION_SCALAR_PATH,
  PROJECT_SAVED_FIELD_GEOMETRY_PATH,
  PROJECT_SAVED_FIELD_TOPOLOGY_PATH,
  PROJECT_SAVED_FIELD_SUPPORT_PATH,
  PROJECT_SOLUTION_SET_ARTIFACTS_PATH,
  PROJECT_SOLUTION_SET_MEMBERS_PATH,
  PROJECT_SOLUTION_SET_PATH,
  PROJECT_SOLUTION_SET_DISCOVERY_PATH,
  PROJECT_RUN_SUBMIT_PATH,
  PROJECT_RUN_MATERIALIZATION_PATH,
  PROJECT_RUN_PATH,
  PROJECT_STUDY_RESULT_MAGNETIZATION_PATH,
  PROJECT_STUDY_RESULT_SCALARS_PATH,
  PROJECT_STUDY_RESULT_STATE_PATH,
  PROJECT_STUDY_RESULT_SUPPORT_PATH,
  PROJECT_STUDY_RESULT_TOPOLOGY_PATH,
  PROJECT_RUN_TASK_CANCELLATION_PATH,
  PROJECT_RUN_TASK_RETRY_PATH,
  PROJECT_BATCHES_PATH,
  PROJECT_BATCH_CASES_PATH,
  PROJECT_BATCH_COMMANDS_PATH,
  PLATFORM_CAPABILITIES_PATH,
  PLATFORM_DSL_SCHEMA_PATH,
  PLATFORM_GPUS_PATH,
  PLATFORM_GPUS_RECOMMEND_PATH,
  PLATFORM_OUTPUT_STORAGE_PATH,
  PLATFORM_COMPUTE_PROFILES_PATH,
  PLATFORM_COMPUTE_PREVIEW_PATH,
  PLATFORM_COMPUTE_NODES_PATH,
  PLATFORM_MICROLAB_SESSION_PATH,
  PLATFORM_MICROLAB_DEVICE_PATH,
  PLATFORM_MICROLAB_WORKSPACE_PATH,
  PLATFORM_MICROLAB_RUNNERS_PATH,
  PLATFORM_MICROLAB_RUNNERS_READINESS_PATH,
  PLATFORM_MICROLAB_RUNNERS_DETAIL_PATH,
  PLATFORM_MICROLAB_RUNNERS_LOG_PATH,
  PLATFORM_MICROLAB_RUNNERS_CONTROL_PATH,
  PLATFORM_MICROLAB_QUEUE_PATH,
  PLATFORM_MICROLAB_CHUNK_PATH,
  PLATFORM_MICROLAB_POOLS_PATH,
  PLATFORM_MICROLAB_POOL_DETAIL_PATH,
  PLATFORM_MICROLAB_POOL_CONTROL_PATH,
  PLATFORM_MICROLAB_STUDY_SWEEPS_PLAN_PATH,
  PLATFORM_MICROLAB_STUDY_SWEEPS_RUNS_PATH,
  PLATFORM_MICROLAB_STUDY_SWEEPS_RUN_DETAIL_PATH,
  PLATFORM_MICROLAB_STUDY_SWEEPS_RUN_RETRY_PATH,
  PLATFORM_MICROLAB_REMOTE_ENGINE_CATALOG_PATH,
  PLATFORM_MICROLAB_REMOTE_ENGINE_STATE_PATH,
  PLATFORM_MICROLAB_REMOTE_ENGINE_POLICY_PATH,
  PLATFORM_MICROLAB_REMOTE_ENGINE_RESERVATIONS_PATH,
  PLATFORM_MICROLAB_REMOTE_ENGINE_RESERVATION_CONTROL_PATH,
  PLATFORM_MICROLAB_REMOTE_ENGINE_PLAN_PATH,
  PLATFORM_MICROLAB_REMOTE_ENGINE_RUNS_PATH,
  PLATFORM_MICROLAB_REMOTE_ENGINE_RUN_DETAIL_PATH,
  PLATFORM_MICROLAB_REMOTE_ENGINE_RUN_CONTROL_PATH,
  PLATFORM_COMPUTE_NODE_POLICY_PATH,
  PLATFORM_HEALTH_PATH,
  PLATFORM_OPENAPI_PATH,
  PLATFORM_INSTANCES_PATH,
  PLATFORM_RUNTIME_SERVICE_PATH,
  WORKSPACE_ARCHIVED_RESULTS_PATH,
  WORKSPACE_ARCHIVED_RESULT_RESTORE_PATH,
  WORKSPACE_DRAFTS_PATH,
  WORKSPACE_DRAFT_PATH,
  WORKSPACE_DRAFT_RESTORE_PATH,
  WORKSPACE_ITEMS_PATH,
  WORKSPACE_ITEM_FORGET_PATH,
  WORKSPACE_ITEM_FRAMES_PATH,
  WORKSPACE_ITEM_HISTORY_PATH,
  WORKSPACE_ITEM_PATH,
  WORKSPACE_ITEM_PIN_PATH,
  WORKSPACE_ROOTS_PATH,
  WORKSPACE_LIMITS_PATH,
  WORKSPACE_SETTING_PATH,
  WORKSPACE_SCAN_PATH,
  workspaceItemArchiveUrl,
  workspaceItemThumbnailUrl,
  SESSIONS_PATH,
  SESSION_BY_ID_PATH,
  SESSION_PREVIEW_PATH,
  SESSION_PREVIEW_FROM_SCRIPT_PATH,
  SESSION_EVENTS_COMMUNICATION_POLICY_PATH,
  SESSION_GPU_RESERVATION_PATH,
  SESSION_STATUS_PATH,
  SESSION_THUMBNAIL_PATH,
  sessionThumbnailUrl,
  SIMULATION_COMMAND_DETAIL_PATH,
  SIMULATION_COMMAND_FAILURE_PATH,
  SIMULATION_COMMANDS_PATH,
  SIMULATION_OBJECT_METRICS_PATH,
  SIMULATION_PREPARATION_MATERIALIZATION_PATH,
  SIMULATION_PREPARATION_PATH,
  SIMULATION_RUN_CURRENT_PATH,
  SIMULATION_RUN_PATH,
  SIMULATION_STAGE_RECOVERY_PATH,
  SIMULATION_STAGE_RECOVERY_RETRY_PATH,
  SIMULATION_SOLVER_ENERGIES_CURRENT_PATH,
  SIMULATION_SOLVER_ENERGIES_HISTORY_PATH,
  SIMULATION_SOLVER_STATUS_PATH,
  SIMULATION_STAGE_HYSTERESIS_EXECUTION_TREE_PATH,
  SIMULATION_STAGE_HYSTERESIS_ORIENTATION_PATH,
  SIMULATION_STAGE_HYSTERESIS_PLAN_PATH,
  SIMULATION_STAGE_HYSTERESIS_PROGRESS_PATH,
  SIMULATION_STAGE_HYSTERESIS_PROTOCOL_PATH,
  SIMULATION_STAGE_HYSTERESIS_SATURATION_PATH,
  SIMULATION_STAGE_HYSTERESIS_SETTLE_PIPELINE_PATH,
  SIMULATION_STAGES_EXECUTION_PATH,
  SIMULATION_STAGES_RESULTS_PATH,
  VISUALIZATION_CLIENT_ACKS_PATH,
  VISUALIZATION_DISPLAY_PATH,
  VISUALIZATION_MODE_COMPOSITION_ACTIVE_PATH,
  VISUALIZATION_STATE_PATH,
} from "./apiPaths";
import {
  canonicalFieldVectorQuery,
  canonicalFieldVectorQueryParams,
  fieldVectorComponentEvidenceIdentity,
  isCanonicalU64Decimal,
} from "./fieldQueryIdentity";
import {
  fieldDisplayScale,
  resolveCanonicalQuantityId,
  storedFieldQuantityId,
} from "./quantityIds";
import type { OutputStorageDefaultsResource, OutputStorageDefaultsRequest } from "./apiTypes";
import type {
  ExecutionProfileCatalogQuery, ExecutionProfileCatalogResource,
  ComputePreviewRequest, ComputePreviewResource,
  ComputeNodesResource,
  MicroLabDeviceStatusResource, MicroLabProfileSettings,
  MicroLabLoginResource, MicroLabIdentityResource, MicroLabWorkspaceResource,
  MicroLabCommand, MicroLabQueueReply, MicroLabChunkRequest,
  MicroLabCreatePoolRequest, MicroLabListPoolsResource, MicroLabPoolControlAction, MicroLabPoolDetail,
  RetryStudySweepCasesRequest, StudySweepDagPlanPreview, StudySweepDagRunResponse, SubmitStudySweepDagRequest,
  ComputeStageRoutingCatalog, CreateHybridRunRequest, CreateReservationRequest,
  HybridExecutionPlan, HybridRunControlAction, HybridRunDetail, PlanDagRequest,
  RemoteEnginePolicy, RemoteEngineStateResource, ReservationControlRequest, ReservedEngineLease,
  ComputeNodePolicyResource,
  ComputeNodePolicyUpdateRequest,
  PublishExecutionProfileRequest, PublishExecutionProfileResource,
} from "./apiTypes";
import type {
  BinaryRequestOptions,
  BinaryResourceResult,
  DecodedTextureBlockPayload,
  TextureAnalysisJobAcceptedV2,
  TextureAnalysisJobRequestV2,
  TextureAnalysisJobStatusResourceV2,
  TextureEventPageResourceV2,
  TextureLiveFrameResourceV2,
  TextureLiveStatusResourceV2,
  TextureLiveSubscriptionRequestV2,
  TextureLiveSubscriptionResourceV2,
  TextureResultManifestResourceV2,
  TextureTrackPageQueryV2,
  TextureTrackPageResourceV2,
  ThieleTrajectoryFitRequestV2,
  ThreeMagnonBicoherenceRequestV2,
  TopologicalModeClassificationRequestV2,
  TopologicalPptxExportReceiptV2,
  TopologicalPptxExportRequestV2,
  AuthoringTransactionRequest,
  AuthoringTransactionResponse,
  MaterialClass,
  MagnetizationApplyTarget,
  CheckpointCreateRequest,
  CheckpointCreateResponse,
  CheckpointEntry,
  CheckpointListResource,
  CheckpointRestoreRequest,
  CheckpointRestoreResponse,
  CommandDetailResource,
  CommandFailureRequest,
  CommandQueueStatusResource,
  CommandResponse,
  CouplingListResource,
  DynamicStructureFactorResource,
  AnalysisResultAxisValuesResource,
  AnalysisResultBranchPageResource,
  AnalysisResultBranchPointPageResource,
  AnalysisResultBranchResource,
  AnalysisResultDatasetCatalogResource,
  AnalysisResultDatasetManifestResource,
  AnalysisResultItemPageResource,
  AnalysisResultPageQuery,
  AnalysisResultProjectionResource,
  AnalysisResultRelationPageResource,
  AnalysisResultRelationResource,
  AnalysisResultSamplePageResource,
  AnalysisResultSpectralItemSummary,
  FieldDriveCreateRequest,
  FieldDriveDeleteRequest,
  FieldDriveListResource,
  FieldDriveReplaceRequest,
  MaskFieldDriveCreateRequest,
  MaskFieldDriveListResource,
  MaskFieldDriveReplaceRequest,
  ReadyAntennaListResource,
  ReadyAntennaTermsRequest,
  ReadyAntennaTermsResource,
  SpinWaveGammaResource,
  CpuTelemetryResource,
  CrossSectionImageQuery,
  CrossSectionQuery,
  CrossSectionQualityQuery,
  CurrentRunResource,
  DomainMetaResource,
  FdmMultilayerLayoutResource,
  FdmNativeLayerRegionMembershipResource,
  EngineLogResource,
  FieldAvailabilityQuery,
  FieldAvailabilityResource,
  ArtifactFieldCatalogQuery,
  FieldCatalogResource,
  QuantityCatalogResource,
  FieldVectorIdentityIssue,
  FieldVectorPendingResponse,
  FieldVectorResponseMetadata,
  FieldMetaResource,
  ArtifactCarrierGeometryQuery,
  FieldMetaQuery,
  FieldStateExportRequest,
  FieldStateExportResponse,
  FieldStateImportRequest,
  FieldStateImportResponse,
  FieldStateInspectRequest,
  FieldStateInspectResponse,
  FdmBlochJob,
  FdmBlochRequest,
  FdmScopedFieldVectorQuery,
  FieldVectorQuery,
  PlanarFieldMetaResource,
  PlanarFieldProbeQuery,
  PlanarFieldProbeResource,
  PlanarFieldProfileQuery,
  PlanarFieldProfileResource,
  PlanarFieldQuery,
  PlanarFieldSource,
  AnalyticReferenceModelCollectionResource,
  PostprocessingDefinitionCollectionResource,
  PostprocessingDefinitionCreateRequest,
  PostprocessingDefinitionDeleteRequest,
  PostprocessingDefinitionPatchRequest,
  PostprocessingDefinitionResource,
  PlanarMonitorCollectionResource,
  PlanarMonitorCreateRequest,
  PlanarMonitorDeleteRequest,
  PlanarMonitorDuplicateRequest,
  PlanarMonitorPatchRequest,
  PlanarMonitorResource,
  GeometryCapabilitiesResource,
  GeometryDiagnosticsResource,
  GeometryRealizationRequest,
  GeometryRealizationResource,
  GeometryValidationResource,
  GpuTelemetryResource,
  PlatformGpuInventoryResource,
  GpuRecommendationRequest,
  GpuRecommendationResource,
  SessionGpuReservationRequest,
  SessionGpuReservationResource,
  SessionErrorAppendRequest,
  SessionErrorHistoryResource,
  RunPerformanceResource,
  HealthResource,
  RuntimeServiceStatusResource,
  WorkspaceItemsQuery,
  WorkspaceRootWire,
  ImportSessionAssetRequest,
  JsonObject,
  LiveStatusResource,
  PlatformCapabilitiesResource,
  InstanceDiscoveryResource,
  MagnetizationAssetPatchRequest,
  MagnetizationAssetResource,
  ModeCompositionPatch,
  ModeCompositionResource,
  MagneticResponseSweepResource,
  FrequencyDomainManifestResource,
  FrequencyDomainJsonArtifactResource,
  FrequencyDomainTextArtifactResource,
  ArtifactResource,
  AntennaFieldSolutionResource,
  AntennaFieldPayloadKind,
  AntennaExternalLeadInspectionResource,
  AntennaInspectionDisplayResource,
  AntennaInspectionPayloadKind,
  AntennaStageOutputCatalogResource,
  AntennaSpectrumPayloadKind,
  AntennaSourceSpectrumResource,
  FrequencyDomainFieldResource,
  FrequencyDomainSweepProgressResource,
  HysteresisAdaptiveRefinementResource,
  HysteresisAngularFamilyResource,
  HysteresisBookmarkPointRequest,
  HysteresisBookmarksResource,
  HysteresisBranchesResource,
  HysteresisExecutionTreeResource,
  HysteresisMinorLoopsResource,
  HysteresisMetricsResource,
  HysteresisPointSchema,
  HysteresisPointsResource,
  HysteresisOrientationSchema,
  HysteresisProgressSchema,
  HysteresisProtocolSchema,
  HysteresisReversalFieldsResource,
  HysteresisSaturationResource,
  HysteresisSettlePipelineSchema,
  HysteresisSettleTraceEntrySchema,
  HysteresisSettleTraceResource,
  HysteresisSupervisorLogResource,
  HysteresisSupervisorComparisonVariantRequest,
  HysteresisSupervisorComparisonVariantResponse,
  HysteresisStagePlanSchema,
  HysteresisStageSaturationSchema,
  MaterialParameterFieldListResource,
  MaterialPatchRequest,
  MaterialPropertiesResource,
  MaterialReferenceResource,
  MaterialResource,
  MeshActiveBuildResource,
  MeshAirboxEstimateRequest,
  MeshAirboxEstimateResource,
  MeshBuildHistoryResource,
  MeshCapabilitiesResource,
  MeshHistogramBinElementsResource,
  MeshHistogramBinMetric,
  MeshLastSuccessfulBuildResource,
  MeshObjectConfigReplaceRequest,
  MeshObjectConfigResource,
  MeshObjectQualityResource,
  MeshObjectReportResource,
  MeshObjectSizeFieldResource,
  MeshPeriodicPairsResource,
  MeshQualityGatesResource,
  MeshRealizedSizeFieldsResource,
  MeshRegionMembershipListResource,
  MeshRegionMembershipResource,
  FdmRegionMembershipResource,
  PendingJsonResourceResult,
  MeshRegionQualityResource,
  MeshSemanticsResource,
  MeshSharedDomainConfigReplaceRequest,
  MeshSharedDomainConfigResource,
  MeshSharedDomainQualityResource,
  MeshSharedDomainReportResource,
  MeshSharedDomainManifestResource,
  ModelReadinessResource,
  MeshSummaryResource,
  MeshUniverseConfigReplaceRequest,
  MeshUniverseConfigResource,
  MeshUniverseQualityResource,
  MeshUniverseReportResource,
  ObjectCreateRequest,
  ObjectGeometryPatchRequest,
  ObjectMetricsResource,
  ObjectInteractionKind,
  ObjectInteractionPatchRequest,
  ObjectInteractionResource,
  ObjectPatchRequest,
  ObjectRegionCreateRequest,
  ObjectRegionDuplicateRequest,
  ObjectRegionPatchRequest,
  ObjectRegionReorderRequest,
  RealtimeCommunicationPolicyPatch,
  RealtimeCommunicationPolicyResource,
  RegionDiagnosticsResource,
  RegionListResource,
  RegionPatchRequest,
  RequestOptions,
  ScalarWindowQuery,
  ScalarWindowResource,
  TableColumnMeta,
  TableListResource,
  TableResource,
  TableRowsQuery,
  TableRowsResource,
  SceneResource,
  FrozenSpinsCollectionResource,
  FrozenSpinsDefinitionResource,
  FrozenSpinsMutationRequest,
  FrozenSpinsDeleteRequest,
  FrozenSpinsPreviewActivationRequest,
  FrozenSpinsPreviewActivationResponse,
  FrozenSpinsPreviewRequest,
  FrozenSpinsPreviewResponse,
  SceneCurrentTransport,
  SceneSpinTransport,
  SceneSpinTorque,
  SceneOerstedField,
  CurrentTransportListResource,
  CurrentTransportMutationRequest,
  CurrentTransportCommitResource,
  SpinTransportListResource,
  SpinTransportMutationRequest,
  SpinTransportCommitResource,
  SpinInterfaceListResource,
  TransportValidationRequest,
  TransportValidationResponse,
  SpinTorqueListResource,
  SpinTorqueMutationRequest,
  SpinTorqueCommitResource,
  OerstedFieldListResource,
  OerstedFieldMutationRequest,
  OerstedFieldCommitResource,
  SpinAuthoringDeleteRequest,
  TunnelBarrierCommitResource,
  TunnelBarrierListResource,
  TunnelBarrierMutationRequest,
  SceneTunnelBarrier,
  ExchangeBiasCommitResource,
  ExchangeBiasListResource,
  ExchangeBiasMutationRequest,
  SceneExchangeBiasInterface,
  InterfacialAnisotropyCommitResource,
  InterfacialAnisotropyListResource,
  InterfacialAnisotropyMutationRequest,
  SceneInterfacialAnisotropy,
  ExternalCircuitCommitResource,
  ExternalCircuitListResource,
  ExternalCircuitMutationRequest,
  SceneExternalCircuit,
  MtjAuthoringDeleteRequest,
  MtjValidationRequest,
  MtjValidationResponse,
  MtjIvSweepResource,
  MtjBiasCurrentSweepResource,
  MtjRfFrequencySweepResource,
  MtjSpatialFftMetadataResource,
  MtjSpatialFftQuery,
  DecodedSpatialFftField,
  DecodedParametricCube,
  ModeFieldOmittedByRetentionErrorPayload,
  ParametricCubeManifestResource,
  ParametricCubeModeFieldMetadata,
  ParametricCubeRunScope,
  ParametricModeFieldQuery,
  StaleEigenModeMeshErrorPayload,
  PhysicsGraphResource,
  DslSchemaResource,
  ScriptAnalyzeRequest,
  ScriptAnalyzeResponse,
  ScriptApplyRequest,
  ScriptApplyResponse,
  ScriptBindRequest,
  ScriptBindResponse,
  ScriptDiskConflictErrorPayload,
  ScriptPatchRequest,
  ScriptPatchResponse,
  ScriptRestoreRequest,
  ScriptRestoreResponse,
  ScriptSaveRequest,
  ScriptSaveResponse,
  ScriptSyncRequest,
  ScriptSyncResponse,
  ScriptSourceResponse,
  MfmLiftScanRequest,
  MfmLiftScanResource,
  TopologicalChargeQuery,
  TopologicalChargeResource,
  SessionAssetImportResponse,
  SessionExportRequest,
  SessionExportResponse,
  SessionListResource,
  SessionThumbnailUploadRequest,
  SessionThumbnailUploadResponse,
  SessionImportCommitRequest,
  SessionImportCommitResponse,
  SessionImportInspectRequest,
  SessionImportInspectResponse,
  ProjectArchiveRequest,
  ProjectAuthoringUpdateRequest,
  ProjectFromScriptRequest,
  ProjectFromScriptResource,
  ProjectCreateRequest,
  ProjectDocumentResource,
  ProjectServerRecordOutcomeRequest,
  ProjectServerSaveRequest,
  ProjectServerSaveResource,
  PublicRuntimeContextResource,
  RuntimeContextResource,
  ScriptSaveAsRequest,
  ScriptSaveAsResponse,
  ServerProjectDocumentResource,
  ServerProjectDownloadQuery,
  ServerProjectOpenPathRequest,
  ServerProjectUploadOptions,
  ServerProjectUploadResponse,
  SessionArchiveRequiresImportErrorResource,
  SessionAssetImportFromSessionRequest,
  SessionAssetImportFromSessionResponse,
  SessionImportFromPathCommitRequest,
  SessionImportFromPathInspectRequest,
  StagedSessionImportUploadResponse,
  StreamingUploadHandle,
  StreamingUploadOptions,
  BinaryDownloadOptions,
  DeleteSessionOptions,
  WorkspaceItemContentResource,
  ProjectRunSubmitRequest,
  ProjectRunSubmitResource,
  ProjectRunMaterializationResource,
  ProjectRunResource,
  ProjectRunListQuery,
  ProjectRunListResource,
  ProjectRunTaskCancellationRequest,
  ProjectRunTaskCancellationResource,
  ProjectRunTaskRetryRequest,
  ProjectRunTaskRetryResource,
  ProjectBatchSubmitRequest,
  ProjectBatchSubmitResource,
  ProjectBatchCommandRequest,
  ProjectBatchCommandResource,
  ProjectBatchListQuery,
  ProjectBatchListResource,
  ProjectBatchCasesQuery,
  ProjectBatchCasesResource,
  SolutionSetArtifactPageQuery,
  SolutionSetArtifactPageResource,
  SolutionScalarResource,
  SolutionSetMemberPageQuery,
  SolutionSetMemberPageResource,
  SolutionSetResource,
  SolutionSetDiscoveryPageQuery,
  SolutionSetDiscoveryPageResource,
  MaterializedDatasetResource,
  SavedFieldGeometryResource,
  SavedFieldGeometryQuery,
  SolutionSetRevision,
  ObservationFrameListQuery,
  ObservationFrameListResource,
  ObservationFrameResource,
  LivePreparationMaterializationRequest,
  LivePreparationMaterializationResource,
  SolverEnergyCurrentResource,
  SolverEnergyHistoryResource,
  SolverProfileResource,
  SimulationPreparationResource,
  SolverStatusResource,
  StageRecoveryResource,
  StageRecoveryRetryRequest,
  StageRecoveryRetryResource,
  StageExecutionResource,
  StudyResultSeriesIdentity,
  StudyResultScalarWindow,
  StudyResultStateResource,
  StudyStageResult,
  StudyStageResultsQuery,
  StudyStageResultsResource,
  TableSeriesResponseMetadata,
  StructuredCommandRequest,
  StudyRuntimePatchRequest,
  StudyRuntimeResource,
  UniversePatchRequest,
  UniverseResource,
  VisualizationClientAckEntry,
  VisualizationClientAckRequest,
  VisualizationClientAckResource,
  DisplaySelection,
  VisualizationStatePatch,
  VisualizationStateResource,
} from "./apiTypes";

type CreateSessionRequest = components["schemas"]["CreateSessionRequest"] & {
  replace_session_scope?: string | null;
};
type CreateSessionResponse = components["schemas"]["CreateSessionResponse"] & {
  replaced_session_scope?: string | null;
};

function optionalIntegerHeader(headers: Headers, name: string): number | null {
  const raw = headers.get(name);
  if (raw === null || raw.trim() === "") return null;
  const value = Number(raw);
  return Number.isSafeInteger(value) && value >= 0 ? value : null;
}

export function parseFieldVectorResponseMetadata(
  headers: Headers,
): FieldVectorResponseMetadata {
  return {
    carrierId: headers.get("x-fullmag-carrier-id"),
    carrierRevision: headers.get("x-fullmag-carrier-revision"),
    carrierDigest: headers.get("x-fullmag-carrier-digest"),
    component: headers.get("x-fullmag-component"),
    domainGenerationId: headers.get("x-fullmag-domain-generation-id"),
    artifactGenerationId: headers.get("x-fullmag-artifact-generation-id"),
    encoding: headers.get("x-fullmag-encoding"),
    fieldIndexing: headers.get("x-fullmag-field-indexing"),
    fieldGenerationId: headers.get("x-fullmag-field-generation-id"),
    fieldRevision: headers.get("x-fullmag-field-revision"),
    identityIssues: [],
    meshTopologyHash: headers.get("x-fullmag-mesh-topology-hash"),
    nComp: optionalIntegerHeader(headers, "x-fullmag-n-comp"),
    nodeIndexCount: optionalIntegerHeader(headers, "x-fullmag-node-index-count"),
    pointCount: optionalIntegerHeader(headers, "x-fullmag-point-count"),
    quantityId: headers.get("x-fullmag-quantity-id"),
    scopeId: headers.get("x-fullmag-scope-id"),
    scopeKind: headers.get("x-fullmag-scope-kind"),
    sourceId: headers.get("x-fullmag-source-id"),
    sourceKind: headers.get("x-fullmag-source-kind"),
    sourceRevision: headers.get("x-fullmag-source-revision"),
    snapshotId: headers.get("x-fullmag-snapshot-id"),
    valueCount: optionalIntegerHeader(headers, "x-fullmag-value-count"),
  };
}

export function parseTableSeriesIdentityHeader(
  value: string | null,
): StudyResultSeriesIdentity | null | undefined {
  if (value === null) return undefined;
  if (value === "none") return null;
  const encoded = /^v1\.([A-Za-z0-9_-]+)$/.exec(value)?.[1];
  if (!encoded || encoded.length > 4_096) {
    throw new Error("Table row response has an invalid series identity header.");
  }
  let identity: unknown;
  try {
    const base64 = encoded.replace(/-/g, "+").replace(/_/g, "/");
    const bytes = Uint8Array.from(atob(base64 + "=".repeat((4 - base64.length % 4) % 4)), (char) => char.charCodeAt(0));
    identity = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes));
  } catch {
    throw new Error("Table row response has an invalid series identity header.");
  }
  if (!identity || typeof identity !== "object" || Array.isArray(identity)) {
    throw new Error("Table row response has an invalid series identity header.");
  }
  const candidate = identity as Record<string, unknown>;
  const keys = Object.keys(candidate).sort();
  const expectedKeys = ["attempt_id", "case_id", "ownership_epoch", "run_id", "step_id", "task_id"].sort();
  if (keys.length !== expectedKeys.length || keys.some((key, index) => key !== expectedKeys[index]) ||
      ["run_id", "task_id", "step_id", "case_id", "attempt_id"].some((key) =>
        typeof candidate[key] !== "string" || candidate[key].length === 0 || candidate[key].length > 256 || /[\u0000-\u001f\u007f]/.test(candidate[key] as string)) ||
      !Number.isSafeInteger(candidate.ownership_epoch) || (candidate.ownership_epoch as number) < 0) {
    throw new Error("Table row response has an invalid series identity header.");
  }
  return {
    run_id: candidate.run_id as string,
    task_id: candidate.task_id as string,
    step_id: candidate.step_id as string,
    case_id: candidate.case_id as string,
    attempt_id: candidate.attempt_id as string,
    ownership_epoch: candidate.ownership_epoch as number,
  };
}

function resolveLegacyFieldVectorQuantityId(
  payload: DecodedFieldVector,
  headerId: string | null,
  requestedId: unknown,
): DecodedFieldVector {
  // Versions 2–4 carry a fixed 16-byte quantity ID. The response header
  // can complete it only when it agrees exactly with the request and prefix.
  if (
    (payload.formatVersion === 2 || payload.formatVersion === 3 || payload.formatVersion === 4) &&
    headerId && headerId === requestedId && /^[A-Za-z0-9_]{17,}$/.test(headerId) &&
    payload.quantityId === headerId.slice(0, 16)
  ) {
    return { ...payload, quantityId: headerId };
  }
  return payload;
}

export function collectFieldVectorIdentityIssues(
  payload: DecodedFieldVector,
  metadata: FieldVectorResponseMetadata,
): FieldVectorIdentityIssue[] {
  const issues: FieldVectorIdentityIssue[] = [];
  const compare = (
    field: string,
    headerValue: number | string | null,
    payloadValue: number | string | null,
  ) => {
    if (headerValue !== null && String(headerValue) !== String(payloadValue)) {
      issues.push({ field, headerValue, payloadValue });
    }
  };
  compare("quantityId", metadata.quantityId, payload.quantityId);
  compare("pointCount", metadata.pointCount, payload.pointCount);
  compare("valueCount", metadata.valueCount, payload.valueCount);
  compare("nComp", metadata.nComp, payload.nComp);
  if (
    payload.formatVersion === 3 ||
    payload.formatVersion === 4 ||
    payload.formatVersion === 5 ||
    payload.formatVersion === 6
  ) {
    compare("scopeKind", metadata.scopeKind, payload.scopeKind ?? null);
    compare("scopeId", metadata.scopeId, payload.scopeId ?? null);
    const payloadMeshTopologyHash = payload.meshTopologyHash ?? null;
    if (
      metadata.meshTopologyHash !== null &&
      canonicalFieldVectorTopologyHash(metadata.meshTopologyHash) !==
        canonicalFieldVectorTopologyHash(payloadMeshTopologyHash)
    ) {
      issues.push({
        field: "meshTopologyHash",
        headerValue: metadata.meshTopologyHash,
        payloadValue: payloadMeshTopologyHash,
      });
    }
    compare("fieldIndexing", metadata.fieldIndexing, payload.indexing ?? null);
    compare(
      "nodeIndexCount",
      metadata.nodeIndexCount,
      payload.nodeIndices?.length ?? 0,
    );
    compare(
      "domainGenerationId",
      metadata.domainGenerationId,
      payload.domainGenerationId ?? null,
    );
  }
  if (payload.formatVersion === 4 || payload.formatVersion === 5 || payload.formatVersion === 6) {
    compare("sourceKind", metadata.sourceKind ?? null, payload.sourceKind ?? null);
    compare("sourceId", metadata.sourceId ?? null, payload.sourceId ?? null);
    compare(
      "sourceRevision",
      metadata.sourceRevision ?? null,
      payload.sourceRevision ?? null,
    );
    compare(
      "fieldGenerationId",
      metadata.fieldGenerationId ?? null,
      payload.fieldGenerationId ?? null,
    );
  }
  if (payload.formatVersion === 6) {
    compare("carrierRevision", metadata.carrierRevision ?? null, payload.meshTopologyRevision ?? null);
    compare("carrierDigest", metadata.carrierDigest ?? null, payload.meshTopologyHash ?? null);
  }
  return issues;
}

function canonicalFieldVectorTopologyHash(value: string | null): string | null {
  const match = /^(?:sha256:)?([0-9a-f]{64})$/i.exec(value ?? "");
  return match?.[1]?.toLowerCase() ?? value;
}

export function withDerivedDriveFluxDensity(
  catalog: FieldCatalogResource,
): FieldCatalogResource {
  if (catalog.quantities.some((quantity) => quantity.quantity_id === "B_drive")) {
    return catalog;
  }
  const source = catalog.quantities.find(
    (quantity) => quantity.quantity_id === "H_drive",
  );
  if (!source) return catalog;
  return {
    ...catalog,
    quantities: [
      ...catalog.quantities,
      {
        ...source,
        label: "Drive flux density",
        quantity_id: "B_drive",
        unit: "T",
      },
    ],
  };
}

export function transformFieldMetaForDisplay(
  requestedQuantityId: string,
  meta: FieldMetaResource,
): FieldMetaResource {
  const scale = fieldDisplayScale(requestedQuantityId);
  if (scale === 1) return meta;
  return {
    ...meta,
    label: "Drive flux density",
    quantity_id: requestedQuantityId,
    stats: meta.stats
      ? {
          max: meta.stats.max * scale,
          mean: meta.stats.mean * scale,
          min: meta.stats.min * scale,
        }
      : meta.stats,
    unit: "T",
  };
}

export function transformFieldVectorForDisplay(
  requestedQuantityId: string,
  result: BinaryResourceResult<DecodedFieldVector, FieldVectorResponseMetadata>,
): BinaryResourceResult<DecodedFieldVector, FieldVectorResponseMetadata> {
  const scale = fieldDisplayScale(requestedQuantityId);
  if (scale === 1 || result.status !== "ready") return result;
  // The backend projects H before this display conversion. A squared norm
  // therefore needs the squared unit conversion as well.
  const projectionScale =
    fieldVectorComponentEvidenceIdentity(result.responseMetadata.component ?? "full") ===
    "magnitude_squared"
      ? scale * scale
      : scale;
  let data: DecodedFieldVector;
  if (result.data.dtype === "float32") {
    const values = Float32Array.from(
      result.data.values,
      (value) => value * projectionScale,
    );
    if (values.some((value) => !Number.isFinite(value))) {
      throw new Error("Display conversion produced non-finite float32 values");
    }
    data = { ...result.data, quantityId: requestedQuantityId, values };
  } else {
    data = {
      ...result.data,
      quantityId: requestedQuantityId,
      values: Float64Array.from(
        result.data.values,
        (value) => value * projectionScale,
      ),
    };
  }
  return {
    ...result,
    data,
    responseMetadata: {
      ...result.responseMetadata,
      quantityId: requestedQuantityId,
    },
  };
}
import { decodeCrossSection } from "./codecs/crossSectionCodec";
import { decodeCrossSectionQuality } from "./codecs/crossSectionQualityCodec";
import { decodeFieldVector } from "./codecs/fieldVectorCodec";
import { decodeMeshQualityData } from "./codecs/meshQualityDataCodec";
import { decodeSavedSupport, decodeSavedSupportBody, MAX_SAVED_SUPPORT_BYTES, savedSupportByteLimit } from "./codecs/savedSupportCodec";
import {
  MAX_STUDY_RESULT_BYTES,
  validateStudyResultDisplay,
  validateStudyResultScalars,
  validateStudyResultState,
  verifyStudyResultBinary,
} from "./studyResultPlayback";
import { savedTopologyByteLimit, validateSavedGeometry, verifySavedTopologyBody } from "./savedGeometryIdentity";
import { boundedBinaryResponse } from "./boundedBinaryResponse";
import {
  decodeMaterializedDatasetSlice,
  materializedDatasetSliceByteLimit,
  type MaterializedDatasetSliceRange,
} from "./codecs/materializedDatasetSliceCodec";
import { decodeCadEntities } from "./codecs/cadEntitiesCodec";
import { decodePeriodicPairs } from "./codecs/periodicPairsCodec";
import { decodeTableRows } from "./codecs/tableRowsCodec";
import {
  decodeTopology,
  decodeTopologyHeader,
  decodeTopologySections,
  expectedTopologyByteLength,
  FMMT_HEADER_LEN,
  topologyByteLayout,
  type TopologyHeader,
  type TopologySections,
} from "./codecs/topologyCodec";
import type {
  DecodedCrossSection,
  DecodedCrossSectionQuality,
  DecodedFieldVector,
  DecodedMeshQualityData,
  DecodedTableRows,
  DecodedTopology,
} from "./codecs/types";
import {
  createBinaryDecodeScheduler,
  type BinaryDecoderKind,
  type BinaryDecodeScheduler,
} from "./binaryDecodeScheduler";
import {
  createOpenApiV2Transport,
  type OpenApiV2Transport,
} from "./generated/openapi-v2-client";
import type { OpenApiV2Path } from "./generated/openapi-v2-paths";
import type { RequestDiagnosticsController } from "./RequestDiagnosticsController";
import type { components } from "./generated/openapi-v2-types";
import { recordVisualizationDebugPerformanceMetric } from "@/kernel/performance/visualizationDebugPerformanceProbe";

type FetchLike = typeof fetch;
type PathParams = Record<string, string | number>;
type StudyResultBinaryPath =
  | typeof PLATFORM_MICROLAB_STUDY_SWEEPS_FMR_MAP_PATH
  | typeof PROJECT_STUDY_RESULT_MAGNETIZATION_PATH
  | typeof PROJECT_STUDY_RESULT_TOPOLOGY_PATH
  | typeof PROJECT_STUDY_RESULT_SUPPORT_PATH
  | typeof ANALYSIS_TEXTURES_RESULT_BLOCK_PATH;

type PendingMagneticTexturesJsonGetPath =
  | typeof SESSION_TEXTURES_STATUS_PATH
  | typeof SESSION_TEXTURES_FRAME_PATH
  | typeof ANALYSIS_TEXTURES_JOB_PATH
  | typeof ANALYSIS_TEXTURES_RESULT_PATH
  | typeof ANALYSIS_TEXTURES_RESULT_TRACKS_PATH
  | typeof ANALYSIS_TEXTURES_RESULT_EVENTS_PATH;

type PendingMagneticTexturesJsonPostPath =
  | typeof SESSION_TEXTURES_SUBSCRIPTIONS_PATH
  | typeof ANALYSIS_TEXTURES_JOBS_PATH
  | typeof ANALYSIS_TEXTURES_JOB_CANCEL_PATH
  | typeof ANALYSIS_REPORTS_PPTX_PATH;

type PendingMagneticTexturesJsonDeletePath =
  typeof SESSION_TEXTURES_SUBSCRIPTION_PATH;

export function decodeTextureBinaryBlock(buffer: ArrayBuffer): DecodedTextureBlockPayload {
  const bytes = new Uint8Array(buffer);
  if (bytes.byteLength < 24) {
    throw new ControlRoomApiError("Texture binary block payload is truncated (< 24 bytes).", 0);
  }

  // Canonical `FMTB.v1\0` wire format from `crates/fullmag-api/src/analysis/texture_jobs.rs`:
  // [0..8] = "FMTB.v1\0", [8..12] = dtype u32 LE (1 = float64_le), [12..16] = ndim u32 LE,
  // [16 .. 16+8*ndim] = shape u64[ndim] LE, [16+8*ndim .. 48+8*ndim] = 32-byte payload SHA-256,
  // [48+8*ndim ..] = raw payload bytes.
  const magic8 = String.fromCharCode(
    bytes[0]!,
    bytes[1]!,
    bytes[2]!,
    bytes[3]!,
    bytes[4]!,
    bytes[5]!,
    bytes[6]!,
  );
  if (magic8 === "FMTB.v1" && bytes[7] === 0) {
    const view = new DataView(buffer);
    const dtypeCode = view.getUint32(8, true);
    const ndim = view.getUint32(12, true);
    if (ndim > 16) {
      throw new ControlRoomApiError(`Unsupported FMTB.v1 ndim: ${ndim}`, 0);
    }
    const headerLen = 8 + 4 + 4 + ndim * 8 + 32;
    if (bytes.byteLength < headerLen) {
      throw new ControlRoomApiError("FMTB.v1 binary block header is truncated.", 0);
    }
    const shape: number[] = [];
    let elementCount = 1;
    for (let d = 0; d < ndim; d += 1) {
      const dim = Number(view.getBigUint64(16 + d * 8, true));
      shape.push(dim);
      elementCount *= dim;
    }
    const digestOffset = 16 + ndim * 8;
    let payloadSha256 = "";
    for (let i = 0; i < 32; i += 1) {
      payloadSha256 += (bytes[digestOffset + i] ?? 0).toString(16).padStart(2, "0");
    }
    const payloadSlice = buffer.slice(headerLen);
    let dtype: DecodedTextureBlockPayload["dtype"] = "f64";
    let values: DecodedTextureBlockPayload["values"];
    if (dtypeCode === 1) {
      dtype = "f64";
      values = new Float64Array(
        payloadSlice,
        0,
        Math.min(elementCount, Math.floor(payloadSlice.byteLength / 8)),
      );
    } else if (dtypeCode === 2) {
      dtype = "f32";
      values = new Float32Array(
        payloadSlice,
        0,
        Math.min(elementCount, Math.floor(payloadSlice.byteLength / 4)),
      );
    } else if (dtypeCode === 3) {
      dtype = "i32";
      values = new Int32Array(
        payloadSlice,
        0,
        Math.min(elementCount, Math.floor(payloadSlice.byteLength / 4)),
      );
    } else if (dtypeCode === 4) {
      dtype = "u8";
      values = new Uint8Array(payloadSlice, 0, Math.min(elementCount, payloadSlice.byteLength));
    } else {
      dtype = "f64";
      values = new Float64Array(
        payloadSlice,
        0,
        Math.min(elementCount, Math.floor(payloadSlice.byteLength / 8)),
      );
    }
    return {
      magic: "FMTB.v1",
      version: 1,
      dtype,
      shape,
      values,
      byteLength: buffer.byteLength,
      payloadSha256,
    };
  }

  const magic = String.fromCharCode(bytes[0]!, bytes[1]!, bytes[2]!, bytes[3]!);
  if (magic !== "FMTB" && magic !== "FMVP") {
    throw new ControlRoomApiError(`Unsupported texture binary block magic: ${magic}`, 0);
  }
  const view = new DataView(buffer);
  const version = view.getUint16(4, true);
  const dtypeCode = view.getUint8(6);
  const ndim = view.getUint8(7);
  const headerLen = 8 + ndim * 4;
  const alignedHeader = Math.ceil(headerLen / 8) * 8;
  if (bytes.byteLength < alignedHeader) {
    throw new ControlRoomApiError("Texture binary block shape header is truncated.", 0);
  }
  const shape: number[] = [];
  let elementCount = 1;
  for (let d = 0; d < ndim; d += 1) {
    const dim = view.getUint32(8 + d * 4, true);
    shape.push(dim);
    elementCount *= dim;
  }
  const payloadSlice = buffer.slice(alignedHeader);
  let dtype: DecodedTextureBlockPayload["dtype"] = "f64";
  let values: DecodedTextureBlockPayload["values"];
  if (dtypeCode === 1) {
    dtype = "f32";
    values = new Float32Array(payloadSlice, 0, Math.min(elementCount, Math.floor(payloadSlice.byteLength / 4)));
  } else if (dtypeCode === 2) {
    dtype = "i32";
    values = new Int32Array(payloadSlice, 0, Math.min(elementCount, Math.floor(payloadSlice.byteLength / 4)));
  } else if (dtypeCode === 3) {
    dtype = "u8";
    values = new Uint8Array(payloadSlice, 0, Math.min(elementCount, payloadSlice.byteLength));
  } else {
    dtype = "f64";
    values = new Float64Array(payloadSlice, 0, Math.min(elementCount, Math.floor(payloadSlice.byteLength / 8)));
  }
  return {
    magic,
    version,
    dtype,
    shape,
    values,
    byteLength: buffer.byteLength,
  };
}

function asWireRecord(val: unknown): Record<string, unknown> {
  return typeof val === "object" && val !== null && !Array.isArray(val)
    ? (val as Record<string, unknown>)
    : {};
}

export function normalizeTextureJobSourceWire(input: {
  readonly source?: import("./apiTypes").TextureJobSourceSpecV2 | null;
  readonly run_id?: string | null;
  readonly stage_id?: string | null;
  readonly dataset_id?: string | null;
  readonly folder_path?: string | null;
  readonly trajectory_path?: string | null;
}): import("./apiTypes").TextureJobSourceSpecV2 {
  if (input.source) return input.source;
  const artifactPath = input.trajectory_path?.trim() || input.folder_path?.trim() || "";
  if (artifactPath.length > 0) {
    return {
      kind: "artifact_path",
      path: artifactPath,
      ...(input.stage_id != null ? { stage_id: input.stage_id } : {}),
      ...(input.dataset_id != null ? { dataset_id: input.dataset_id } : {}),
    };
  }
  const runId = input.run_id?.trim() || "";
  if (
    runId.length > 0 &&
    runId !== "current" &&
    runId !== "run:current" &&
    !runId.startsWith("active-study:")
  ) {
    return {
      kind: "saved_run",
      run_id: runId,
      ...(input.stage_id != null ? { stage_id: input.stage_id } : {}),
      ...(input.dataset_id != null ? { dataset_id: input.dataset_id } : {}),
    };
  }
  return {
    kind: "active_session",
    ...(input.stage_id != null ? { stage_id: input.stage_id } : {}),
  };
}

export function normalizeTextureJobRequestWire(
  request: TextureAnalysisJobRequestV2,
): Record<string, unknown> {
  return {
    operation: request.operation,
    source: normalizeTextureJobSourceWire(request),
    ...(request.reference_source ? { reference_source: request.reference_source } : {}),
    ...(request.object_id != null ? { object_id: request.object_id } : {}),
    ...(request.support != null ? { support: request.support } : {}),
    analysis_device: request.analysis_device ?? "cpu",
    ...(request.phasor_convention != null
      ? { phasor_convention: request.phasor_convention }
      : {}),
    ...(request.parameters !== undefined ? { parameters: request.parameters } : {}),
  };
}

export function normalizePptxExportRequestWire(
  request: TopologicalPptxExportRequestV2,
): Record<string, unknown> {
  const hasExplicitSourceInputs =
    Boolean(request.source) ||
    Boolean(request.run_id?.trim()) ||
    Boolean(request.folder_path?.trim());
  const source =
    request.source ??
    (!request.result_id && hasExplicitSourceInputs
      ? normalizeTextureJobSourceWire({
          run_id: request.run_id,
          folder_path: request.folder_path,
        })
      : undefined);

  return {
    ...(request.result_id != null ? { result_id: request.result_id } : {}),
    ...(source ? { source } : {}),
    ...(request.expected_result_cache_key != null ? { expected_result_cache_key: request.expected_result_cache_key } : {}),
    ...(request.expected_dataset_revision != null ? { expected_dataset_revision: request.expected_dataset_revision } : {}),
    output_filename: request.output_filename,
    ...(request.output_dir != null ? { output_dir: request.output_dir } : {}),
    theme: request.theme,
    overwrite: request.overwrite,
    include_sections: [...request.include_sections],
    ...(request.selected_mode_ids ? { selected_mode_ids: [...request.selected_mode_ids] } : {}),
    ...(request.compare_run_ids ? { compare_run_ids: [...request.compare_run_ids] } : {}),
    ...(request.comparison_result_ids ? { comparison_result_ids: [...request.comparison_result_ids] } : {}),
    ui_capture_attachments: (request.ui_capture_attachments ?? []).map((att) => ({
      slot_id: att.slot_id,
      png_base64: att.png_base64,
      sha256: att.sha256,
      label: att.label,
    })),
    ...(request.title != null ? { title: request.title } : {}),
  };
}

function normalizeTextureProvenanceWire(raw: unknown): import("./apiTypes").TextureExecutionProvenanceV2 {
  const rec = asWireRecord(raw);
  const formatLane = (lane: unknown, fallback: string): string => {
    if (typeof lane === "string" && lane.length > 0) return lane;
    const l = asWireRecord(lane);
    if (typeof l.backend === "string" && typeof l.device === "string") {
      return `${l.backend}:${l.device}`;
    }
    return fallback;
  };
  const disc = rec.discretization === "fem" || rec.discretization === "fem_tet4_p1" || rec.discretization === "fem_p1" ? "fem"
    : rec.discretization === "fdm" ? "fdm" : "unknown";
  const rawDevice = rec.resolved_analysis_device ?? rec.analysis_device;
  const dev = rawDevice === "gpu" || rawDevice === "cpu" ? rawDevice : "unknown";
  return {
    requested_execution: formatLane(rec.requested_execution, "unknown"),
    resolved_execution: formatLane(rec.resolved_execution, "unknown"),
    discretization: disc,
    analysis_device: dev,
    field_revision: (rec.field_revision as string | number | null | undefined) ?? null,
    mesh_revision: (rec.mesh_revision as string | number | null | undefined) ?? null,
    python_script: (rec.python_script as string | null | undefined) ?? null,
  };
}

function normalizeTextureSupportWire(raw: unknown): import("./apiTypes").TextureSupportWireV2 {
  const rec = asWireRecord(raw);
  const plane: "xy" | "xz" | "yz" =
    rec.plane === "xz" || rec.plane === "yz" ? rec.plane : "xy";
  const origin_m: readonly [number, number, number] = Array.isArray(rec.origin_m) &&
    rec.origin_m.length === 3
      ? [Number(rec.origin_m[0] ?? 0), Number(rec.origin_m[1] ?? 0), Number(rec.origin_m[2] ?? 0)]
      : [0, 0, 0];
  const slice_offset_m =
    typeof rec.slice_offset_m === "number"
      ? rec.slice_offset_m
      : typeof rec.slice_coordinate_m === "number"
        ? rec.slice_coordinate_m
        : 0;

  let periodic_axes: readonly ("u" | "v")[] | undefined;
  if (Array.isArray(rec.periodic_axes)) {
    if (rec.periodic_axes.every((v) => typeof v === "boolean")) {
      const bools = rec.periodic_axes as boolean[];
      const axisIndex = (axis: unknown, fallback: number) => {
        if (!Array.isArray(axis) || axis.length !== 3) return fallback;
        const index = axis.findIndex(value => typeof value === "number" && Math.abs(value) > 0.5);
        return index < 0 ? fallback : index;
      };
      const uIdx = axisIndex(rec.u_axis, plane === "yz" ? 1 : 0);
      const vIdx = axisIndex(rec.v_axis, plane === "xy" ? 1 : 2);
      const mapped: ("u" | "v")[] = [];
      if (bools[uIdx]) mapped.push("u");
      if (bools[vIdx]) mapped.push("v");
      periodic_axes = mapped;
    } else {
      periodic_axes = rec.periodic_axes.filter(
        (v): v is "u" | "v" => v === "u" || v === "v",
      );
    }
  }

  let periodic_bounds_uv_m: readonly [number, number, number, number] | null = null;
  if (Array.isArray(rec.periodic_bounds_uv_m) && rec.periodic_bounds_uv_m.length === 4) {
    periodic_bounds_uv_m = [
      Number(rec.periodic_bounds_uv_m[0] ?? 0),
      Number(rec.periodic_bounds_uv_m[1] ?? 0),
      Number(rec.periodic_bounds_uv_m[2] ?? 0),
      Number(rec.periodic_bounds_uv_m[3] ?? 0),
    ];
  }

  return {
    object_id: typeof rec.object_id === "string" ? rec.object_id : null,
    plane,
    origin_m,
    ...(Array.isArray(rec.u_axis) && rec.u_axis.length === 3
      ? { u_axis: [Number(rec.u_axis[0]), Number(rec.u_axis[1]), Number(rec.u_axis[2])] as const }
      : {}),
    ...(Array.isArray(rec.v_axis) && rec.v_axis.length === 3
      ? { v_axis: [Number(rec.v_axis[0]), Number(rec.v_axis[1]), Number(rec.v_axis[2])] as const }
      : {}),
    ...(Array.isArray(rec.normal) && rec.normal.length === 3
      ? { normal: [Number(rec.normal[0]), Number(rec.normal[1]), Number(rec.normal[2])] as const }
      : {}),
    slice_offset_m,
    cell_size_m:
      Array.isArray(rec.cell_size_m) && rec.cell_size_m.length === 2
        ? [Number(rec.cell_size_m[0]), Number(rec.cell_size_m[1])]
        : null,
    ...(periodic_axes !== undefined ? { periodic_axes } : {}),
    periodic_bounds_uv_m,
  };
}

export function normalizeLiveTextureStatusWire(raw: unknown): TextureLiveStatusResourceV2 {
  const rec = asWireRecord(raw);
  const monitorsRaw = Array.isArray(rec.monitors) ? rec.monitors : [];
  const subscriptions = (Array.isArray(rec.subscriptions) ? rec.subscriptions : []).map(asWireRecord);
  const capRec = asWireRecord(rec.capabilities);
  const rawDevices = Array.isArray(capRec.analysis_devices)
    ? capRec.analysis_devices
    : Array.isArray(capRec.supported_analysis_devices)
      ? capRec.supported_analysis_devices
      : ["cpu"];
  const filteredDevices = rawDevices.filter(
    (d): d is "cpu" | "gpu" => d === "cpu" || d === "gpu",
  );

  return {
    revision: Number(rec.revision ?? rec.resource_revision ?? 0),
    session_id: typeof rec.session_id === "string" ? rec.session_id : null,
    ownership_epoch:
      (rec.ownership_epoch as string | number | null | undefined) ??
      (rec.session_epoch as string | number | null | undefined) ??
      null,
    run_id: typeof rec.run_id === "string" ? rec.run_id : null,
    monitors: monitorsRaw.map((item) => {
      const m = asWireRecord(item);
      const sup = asWireRecord(m.support);
      const rawPlane = m.plane ?? sup.plane;
      const plane: "xy" | "xz" | "yz" =
        rawPlane === "xz" || rawPlane === "yz" ? rawPlane : "xy";
      return {
        monitor_id: String(m.monitor_id ?? ""),
        subscription_id: (() => {
          const id = subscriptions.find(sub => sub.monitor_id === m.monitor_id)?.subscription_id;
          return typeof id === "string" ? id : null;
        })(),
        status: typeof m.status === "string" ? m.status : undefined,
        warnings: Array.isArray(m.warnings) ? m.warnings.filter((w): w is string => typeof w === "string") : [],
        support: Object.keys(sup).length ? sup : null,
        texture_family: ["auto","vortex","skyrmion","lattice"].includes(String(m.texture_family))
          ? m.texture_family as "auto" | "vortex" | "skyrmion" | "lattice" : undefined,
        requested_analysis_device: ["cpu","gpu","auto"].includes(String(m.requested_analysis_device))
          ? m.requested_analysis_device as "cpu" | "gpu" | "auto" : undefined,
        name: String(m.name ?? m.monitor_id ?? ""),
        stage_id: typeof m.stage_id === "string" ? m.stage_id : null,
        object_id: typeof m.object_id === "string" ? m.object_id : null,
        plane,
        slice_coordinate_m:
          typeof m.slice_coordinate_m === "number"
            ? m.slice_coordinate_m
            : typeof sup.slice_coordinate_m === "number"
              ? sup.slice_coordinate_m
              : null,
        every_s: Number(m.every_s ?? 0),
        storage_policy: String(m.storage_policy ?? "replayable"),
        latest_frame_id: typeof m.latest_frame_id === "string" ? m.latest_frame_id : null,
        latest_sequence: Number(m.latest_sequence ?? 0),
        latest_time_s:
          typeof m.latest_time_s === "number"
            ? m.latest_time_s
            : typeof m.latest_source_time_s === "number"
              ? m.latest_source_time_s
              : null,
        lag_frames: Number(m.lag_frames ?? 0),
        dropped_frames: Number(m.dropped_frames ?? m.dropped_frame_count ?? 0),
        gap_count: Number(m.gap_count ?? 0),
        active_track_count: Number(m.active_track_count ?? 0),
      };
    }),
    capabilities: {
      live_tracking: Boolean(capRec.live_tracking ?? capRec.live_tracking_supported ?? true),
      replayable_storage: Boolean(capRec.replayable_storage ?? true),
      analysis_devices: filteredDevices.length > 0 ? filteredDevices : ["cpu"],
    },
  };
}

export function normalizeLiveTextureFrameWire(raw: unknown): TextureLiveFrameResourceV2 {
  const rec = asWireRecord(raw);
  const samplesRaw = Array.isArray(rec.track_samples) ? rec.track_samples : [];
  const detsRaw = Array.isArray(rec.detections) ? rec.detections : [];
  const eventsRaw = Array.isArray(rec.events) ? rec.events : [];

  return {
    monitor_id: String(rec.monitor_id ?? ""),
    frame_id: String(rec.frame_id ?? ""),
    revision: Number(rec.revision ?? rec.sequence ?? 0),
    sequence: Number(rec.sequence ?? rec.revision ?? 0),
    source_step: Number(rec.source_step ?? 0),
    source_time_s: Number(rec.source_time_s ?? 0),
    field_revision: (rec.field_revision as string | number | null | undefined) ?? null,
    mesh_revision: (rec.mesh_revision as string | number | null | undefined) ?? null,
    support: normalizeTextureSupportWire(rec.support),
    detections: detsRaw.map((item) => {
      const d = asWireRecord(item);
      const posUnc = d.position_uncertainty_m;
      const uncertainty =
        typeof d.uncertainty_m === "number"
          ? d.uncertainty_m
          : Array.isArray(posUnc) && posUnc.length >= 2
            ? Math.hypot(Number(posUnc[0] ?? 0), Number(posUnc[1] ?? 0))
            : null;
      return {
        ...(d as unknown as import("./apiTypes").TextureDetectionWireV2),
        uncertainty_m: uncertainty,
      };
    }),
    track_samples: samplesRaw.map((item) => {
      const s = asWireRecord(item);
      return {
        ...(s as unknown as import("./apiTypes").TextureTrackSampleWireV2),
        time_s: Number(s.time_s ?? s.source_time_s ?? 0),
      };
    }),
    events: eventsRaw as import("./apiTypes").TextureEventWireV2[],
    overlay_block_id: typeof rec.overlay_block_id === "string" ? rec.overlay_block_id : null,
    field_available: rec.field_available === true,
  };
}

export function normalizeTextureResultManifestWire(
  raw: unknown,
): TextureResultManifestResourceV2 {
  const rec = asWireRecord(raw);
  const srcRec = asWireRecord(rec.source);
  const provenanceRec = asWireRecord(rec.provenance);
  const laneEvidence = (value: unknown, resolved: boolean) => {
    const lane = asWireRecord(value);
    const fields = [lane.backend, lane.device, lane.precision, lane.mode];
    return fields.every(v => typeof v === "string" && /^[A-Za-z0-9_.-]+$/.test(v) &&
      !/^(?:unknown|unresolved)$/i.test(v) && (!resolved || !/^auto$/i.test(v))) &&
      typeof lane.lossy_fallback_used === "boolean" ? [...fields, lane.lossy_fallback_used] : null;
  };
  const requestedLane = laneEvidence(provenanceRec.requested_execution, false);
  const resolvedLane = laneEvidence(provenanceRec.resolved_execution, true);
  const analysisDevice = provenanceRec.resolved_analysis_device ?? provenanceRec.analysis_device;
  const executionEvidence = requestedLane && resolvedLane && (analysisDevice === "cpu" || analysisDevice === "gpu")
    ? JSON.stringify([requestedLane, resolvedLane, analysisDevice, provenanceRec.requested_analysis_device ?? null]) : null;
  const compRec = asWireRecord(rec.completeness);
  const blocksRaw = Array.isArray(rec.blocks) ? rec.blocks : [];

  let modeClass = rec.mode_classification as
    | import("./apiTypes").TopologicalModeClassificationResourceV2
    | null
    | undefined;
  if (modeClass && typeof modeClass === "object") {
    const mcRec = asWireRecord(modeClass);
    const invRec = asWireRecord(mcRec.texture_invariants);
    modeClass = {
      ...modeClass,
      modes: (modeClass.modes ?? []).map(mode => ({
        ...mode,
        source_kind: mode.source_kind === "modal_eigen" || mode.source_kind === "driven_response" ||
          mode.source_kind === "spatial_fft" || mode.source_kind === "phase_reconstruction" ? mode.source_kind : null,
      })),
      provenance: normalizeTextureProvenanceWire(mcRec.provenance),
      texture_invariants: {
        ...(modeClass.texture_invariants ?? {}),
        q: typeof invRec.q === "number" ? invRec.q : null,
        trust:
          invRec.trust === "qualified" || invRec.trust === "diagnostic"
            ? invRec.trust
            : "unavailable",
        p: ((invRec.p ?? invRec.polarity ?? null) as -1 | 0 | 1 | null),
        c: ((invRec.c ?? invRec.circulation ?? null) as -1 | 0 | 1 | null),
        w: typeof (invRec.w ?? invRec.winding) === "number" ? Number(invRec.w ?? invRec.winding) : null,
        helicity_rad: typeof invRec.helicity_rad === "number" ? invRec.helicity_rad : null,
        texture_class: String(invRec.texture_class ?? "Uniform / Unresolved"),
        center_xy_m:
          Array.isArray(invRec.center_xy_m) && invRec.center_xy_m.length === 2
            ? [Number(invRec.center_xy_m[0]), Number(invRec.center_xy_m[1])]
            : null,
        core_radius_m: typeof invRec.core_radius_m === "number" ? invRec.core_radius_m : null,
        core_local_energy_j:
          typeof invRec.core_local_energy_j === "number" ? invRec.core_local_energy_j : null,
        multi_core_detected: Boolean(invRec.multi_core_detected),
      },
    };
  }

  const rawBic = rec.bicoherence ?? rec.bicoherence_3ms;
  let bicNorm: import("./apiTypes").ThreeMagnonBicoherenceResourceV2 | null = null;
  if (rawBic && typeof rawBic === "object") {
    const bRec = asWireRecord(rawBic);
    bicNorm = {
      schema_version: "bicoherence_3ms.v1",
      f_axis_hz: Array.isArray(bRec.f_axis_hz) ? (bRec.f_axis_hz as number[]) : [],
      bicoherence_sq: Array.isArray(bRec.bicoherence_sq) ? (bRec.bicoherence_sq as number[]) : [],
      segment_count: Number(bRec.segment_count ?? 0),
      significance_threshold_95: Number(bRec.significance_threshold_95 ?? 0),
      detected_channels: Array.isArray(bRec.detected_channels)
        ? (bRec.detected_channels as import("./apiTypes").ThreeMagnonBicoherenceResourceV2["detected_channels"])
        : [],
      provenance: normalizeTextureProvenanceWire(bRec.provenance),
    };
  }

  const rawThiele = rec.thiele_fit;
  let thieleNorm: import("./apiTypes").ThieleTrajectoryFitResourceV2 | null = null;
  if (rawThiele && typeof rawThiele === "object") {
    const tRec = asWireRecord(rawThiele);
    const regime = typeof tRec.fit_regime === "string" ? tRec.fit_regime : "unknown";
    const to2x2 = (val: unknown): readonly [readonly [number, number], readonly [number, number]] | null => {
      if (!Array.isArray(val) || val.length !== 2 || !val.every(row => Array.isArray(row) &&
          row.length === 2 && row.every(v => typeof v === "number" && Number.isFinite(v)))) return null;
      return [[val[0][0], val[0][1]], [val[1][0], val[1][1]]];
    };
    thieleNorm = {
      schema_version: "thiele_fit.v1",
      gyromagnetic_z: typeof tRec.gyromagnetic_z === "number" ? tRec.gyromagnetic_z : null,
      mass_kg: typeof tRec.mass_kg === "number" ? tRec.mass_kg : null,
      dissipation_tensor_2x2: to2x2(tRec.dissipation_tensor_2x2),
      spring_tensor_2x2: to2x2(tRec.spring_tensor_2x2),
      skyrmion_hall_angle_rad:
        typeof tRec.skyrmion_hall_angle_rad === "number" ? tRec.skyrmion_hall_angle_rad : null,
      hall_angle_qualified: Boolean(
        tRec.hall_angle_qualified ?? (typeof tRec.skyrmion_hall_angle_rad === "number"),
      ),
      hall_angle_gate_reason:
        typeof tRec.hall_angle_gate_reason === "string" ? tRec.hall_angle_gate_reason : null,
      std_errors: (typeof tRec.std_errors === "object" && tRec.std_errors !== null
        ? tRec.std_errors
        : {}) as Readonly<Record<string, number | null>>,
      r_squared: typeof tRec.r_squared === "number" && Number.isFinite(tRec.r_squared) ? tRec.r_squared : null,
      residual_rms_n: typeof tRec.residual_rms_n === "number" ? tRec.residual_rms_n : null,
      fit_regime: regime,
      condition_number: typeof tRec.condition_number === "number" ? tRec.condition_number : null,
      provenance: normalizeTextureProvenanceWire(tRec.provenance),
    };
  }

  return {
    schema_version: "fullmag.magnetic_textures.v1",
    result_id: String(rec.result_id ?? ""),
    cache_key: typeof rec.cache_key === "string" ? rec.cache_key : null,
    dataset_revision: typeof srcRec.dataset_revision === "string" ? srcRec.dataset_revision : null,
    revision: String(rec.revision ?? rec.cache_key ?? rec.result_id ?? "0"),
    source_id: String(rec.source_id ?? srcRec.source_id ?? ""),
    sourceIdentity: {kind:typeof srcRec.source_kind === "string" ? srcRec.source_kind : "",
      sourceId:typeof srcRec.source_id === "string" ? srcRec.source_id : "",
      stageId:typeof srcRec.stage_id === "string" ? srcRec.stage_id : null,
      datasetId:typeof srcRec.dataset_id === "string" ? srcRec.dataset_id : null,
      portableSha256:typeof srcRec.portable_content_sha256 === "string" ? srcRec.portable_content_sha256 : null,
      execution:executionEvidence},
    summary: asWireRecord(rec.summary),
    completeness: compRec,
    support: normalizeTextureSupportWire(rec.support),
    frame_count: Number(rec.frame_count ?? compRec.recorded_sample_count ?? 0),
    track_count: Number(rec.track_count ?? 0),
    event_count: Number(rec.event_count ?? 0),
    gap_count: Number(rec.gap_count ?? compRec.gap_count ?? 0),
    q_total_mean: typeof rec.q_total_mean === "number" ? rec.q_total_mean : null,
    blocks: blocksRaw.map((item) => {
      const b = asWireRecord(item);
      return {
        block_id: String(b.block_id ?? ""),
        kind: String(b.kind ?? ""),
        codec: String(b.codec ?? "FMTB.v1"),
        dtype: String(b.dtype ?? "float64_le"),
        shape: Array.isArray(b.shape) ? b.shape.map((n) => Number(n)) : [],
        unit: String(b.unit ?? b.units ?? ""),
        byte_length: Number(b.byte_length ?? 0),
        sha256: String(b.sha256 ?? ""),
      };
    }),
    mode_classification: modeClass ?? null,
    thiele_fit: thieleNorm,
    bicoherence: bicNorm,
    provenance: normalizeTextureProvenanceWire(rec.provenance),
    warnings: Array.isArray(rec.warnings) ? rec.warnings.map((w) => String(w)) : [],
  };
}

export function normalizeTextureTracksPageWire(raw: unknown): TextureTrackPageResourceV2 {
  const rec = asWireRecord(raw);
  const rawList = Array.isArray(rec.items)
    ? rec.items
    : Array.isArray(rec.samples)
      ? rec.samples
      : [];
  return {
    tracks: Array.isArray(rec.tracks) ? rec.tracks as import("./apiTypes").TextureTrackPageResourceV2["tracks"] : [],
    result_id: String(rec.result_id ?? ""),
    revision: String(rec.revision ?? rec.result_id ?? "0"),
    items: rawList.map((item) => {
      const s = asWireRecord(item);
      return {
        ...(s as unknown as import("./apiTypes").TextureTrackSampleWireV2),
        time_s: Number(s.time_s ?? s.source_time_s ?? 0),
      };
    }),
    next_cursor: typeof rec.next_cursor === "string" ? rec.next_cursor
      : typeof rec.total_samples === "number" && Number(rec.offset ?? 0) + rawList.length < rec.total_samples && rawList.length > 0
        ? String(Number(rec.offset ?? 0) + rawList.length) : null,
  };
}

export function normalizeTextureEventsPageWire(raw: unknown): TextureEventPageResourceV2 {
  const rec = asWireRecord(raw);
  const rawList = Array.isArray(rec.items)
    ? rec.items
    : Array.isArray(rec.events)
      ? rec.events
      : [];
  return {
    result_id: String(rec.result_id ?? ""),
    revision: String(rec.revision ?? rec.result_id ?? "0"),
    items: rawList as import("./apiTypes").TextureEventWireV2[],
    next_cursor: typeof rec.next_cursor === "string" ? rec.next_cursor
      : typeof rec.total_events === "number" && Number(rec.offset ?? 0) + rawList.length < rec.total_events && rawList.length > 0
        ? String(Number(rec.offset ?? 0) + rawList.length) : null,
  };
}

function studyResultPath(result: Pick<StudyStageResult, "project_id" | "source" | "artifact_id">): PathParams {
  return {
    project_id: assertSolutionSetProjectId(result.project_id),
    run_id: assertSolutionSetRunId(result.source.run_id),
    artifact_id: assertMaterializedDatasetPathId("artifact id", result.artifact_id),
  };
}
type QueryParams = Record<string, unknown>;
type BinaryOpenApiTransportResult = {
  data?: unknown;
  error?: unknown;
  response: Response;
};

export interface JsonResponseIdentity<T> {
  data: T;
  requestId: string | null;
}

/**
 * Splits interleaved FMVP v2 `[amplitude, phase_rad]` pairs (`nComp === 2`)
 * served by `/v2/sessions/current/analysis/spatial-fft/{stage_id}/field.bin`.
 */
export function decodeSpatialFftAmplitudePhase(
  field: DecodedFieldVector,
): DecodedSpatialFftField {
  if (field.nComp !== 2) {
    throw new Error(
      `MTJ spatial-FFT FMVP buffer must have nComp=2 ([amplitude, phase_rad]), got ${field.nComp}`,
    );
  }
  if (field.dtype !== "float64" || !(field.values instanceof Float64Array)) {
    throw new Error(
      `MTJ spatial-FFT FMVP buffer must use float64 values, got ${field.dtype}`,
    );
  }
  const pointCount = field.pointCount;
  if (field.values.length !== pointCount * 2) {
    throw new Error(
      `MTJ spatial-FFT FMVP buffer length mismatch: expected ${pointCount * 2}, got ${field.values.length}`,
    );
  }
  const amplitudes = new Float64Array(pointCount);
  const phasesRad = new Float64Array(pointCount);
  for (let i = 0; i < pointCount; i++) {
    amplitudes[i] = field.values[i * 2] ?? 0;
    phasesRad[i] = field.values[i * 2 + 1] ?? 0;
  }
  return {
    amplitudes,
    grid: field.grid,
    nComp: 2,
    phasesRad,
    pointCount,
    quantityId: field.quantityId,
  };
}

function mtjSpatialFftQueryParams(query: MtjSpatialFftQuery = {}): QueryParams {
  return {
    ...(query.point_index !== undefined ? { point_index: query.point_index } : {}),
    ...(query.frequency_hz !== undefined ? { frequency_hz: query.frequency_hz } : {}),
    ...(query.window_function !== undefined ? { window_function: query.window_function } : {}),
    ...(query.source_component !== undefined ? { source_component: query.source_component } : {}),
  };
}

function parametricRunScopeQueryParams(runScope: ParametricCubeRunScope): QueryParams {
  return {
    ...(runScope.folderPath ? { folder_path: runScope.folderPath } : {}),
    ...(runScope.projectId ? { project_id: runScope.projectId } : {}),
  };
}

function parametricModeFieldQueryParams(query: ParametricModeFieldQuery): QueryParams {
  return {
    case_index: query.case_index,
    ...(query.field_kind !== undefined ? { field_kind: query.field_kind } : {}),
    ...(query.k_index !== undefined ? { k_index: query.k_index } : {}),
    ...(query.mode_index !== undefined ? { mode_index: query.mode_index } : {}),
    ...(query.view !== undefined ? { view: query.view } : {}),
    ...(query.phase_rad !== undefined ? { phase_rad: query.phase_rad } : {}),
    ...(query.expected_topology_fingerprint !== undefined
      ? { expected_topology_fingerprint: query.expected_topology_fingerprint }
      : {}),
  };
}

function planarRequestSpec(
  source: PlanarFieldSource,
  quantityId: string,
  monitorPath: OpenApiV2Path,
  defaultPath: OpenApiV2Path,
): { path: OpenApiV2Path; pathParams: PathParams } {
  return source.kind === "default"
    ? { path: defaultPath, pathParams: { quantity_id: quantityId } }
    : {
        path: monitorPath,
        pathParams: { monitor_id: source.monitorId, quantity_id: quantityId },
      };
}

export interface AuthoringWriteOptions extends RequestOptions {
  baseRevision?: number;
}

export interface MeshHistogramBinElementsParams {
  binIndex: number;
  meshId: string;
  metric: MeshHistogramBinMetric;
  partId: string;
}

export interface HysteresisExecutionTreeQuery {
  "window"?: "active" | string;
  before?: number;
  after?: number;
  include_bookmarks?: boolean;
  include_warnings?: boolean;
  include_snapshots?: boolean;
}

const CHUNKED_TOPOLOGY_THRESHOLD_BYTES = 16 * 1024 * 1024;

function savedGeometryPath(dataset: MaterializedDatasetResource) {
  return {
    project_id: assertSolutionSetProjectId(dataset.project_id),
    run_id: assertSolutionSetRunId(dataset.run_id),
    solution_set_id: assertSolutionSetLogicalId(dataset.solution_set_id),
    revision: assertSolutionSetRevision(dataset.containing_solution_revision),
    member_id: assertMaterializedDatasetPathId("member id", dataset.member_id),
    artifact_id: assertMaterializedDatasetPathId("artifact id", dataset.artifact_id),
  };
}

function savedGeometryBinaryQuery(geometry: SavedFieldGeometryResource, limit: number) {
  return {
    expected_dataset_manifest_object_ref: geometry.dataset_manifest.object_ref,
    expected_geometry_manifest_object_ref: geometry.geometry_manifest.object_ref,
    expected_geometry_object_ref: geometry.geometry_payload.object_ref,
    max_response_bytes: String(limit),
  };
}
const TOPOLOGY_RANGE_CHUNK_BYTES = 8 * 1024 * 1024;
export const MAX_TOPOLOGY_BYTES = 512 * 1024 * 1024;
export const MAX_ANTENNA_INSPECTION_BYTES = 128 * 1024 * 1024;
const FIELD_MATERIALIZATION_TIMEOUT_MS = 5_000;
const FIELD_MATERIALIZATION_RETRY_MS = 250;
const FIELD_MATERIALIZATION_REQUEST_KEY = "current-field-cache";

const CONTROL_CHARACTERS = /[\u0000-\u001f\u007f-\u009f]/;
const PROJECT_ID_PATTERN = /^[A-Za-z0-9._-]+$/;
const PROJECT_ID_MAX_BYTES = 200;
const RUN_ID_MAX_BYTES = 256;
const SOLUTION_SET_ID_MAX_BYTES = 1024;

function utf8ByteLength(value: string): number {
  return new TextEncoder().encode(value).byteLength;
}

function assertNonEmptyId(label: string, value: string): string {
  if (
    typeof value !== "string" ||
    value.trim().length === 0 ||
    CONTROL_CHARACTERS.test(value)
  ) {
    throw new Error(`Invalid ${label}.`);
  }
  return value;
}

export function assertSolutionSetProjectId(value: string): string {
  assertNonEmptyId("project id", value);
  if (
    utf8ByteLength(value) > PROJECT_ID_MAX_BYTES ||
    value !== value.trim() ||
    value === "." ||
    value === ".." ||
    value.endsWith(".") ||
    !PROJECT_ID_PATTERN.test(value)
  ) {
    throw new Error("Invalid project id.");
  }
  const stem = (value.split(".")[0] ?? "").toUpperCase();
  if (
    new Set(["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"]).has(stem) ||
    ((stem.startsWith("COM") || stem.startsWith("LPT")) &&
      stem.length === 4 &&
      /^[1-9]$/.test(stem.slice(3)))
  ) {
    throw new Error("Invalid project id.");
  }
  return value;
}

export function assertSolutionSetRunId(value: string): string {
  assertNonEmptyId("run id", value);
  if (
    utf8ByteLength(value) > RUN_ID_MAX_BYTES ||
    /[\\/]/.test(value)
  ) {
    throw new Error("Invalid run id.");
  }
  return value;
}

export function assertSolutionSetLogicalId(value: string): string {
  assertNonEmptyId("solution set id", value);
  if (utf8ByteLength(value) > SOLUTION_SET_ID_MAX_BYTES) {
    throw new Error("Invalid solution set id.");
  }
  return value;
}

export function assertSolutionSetMemberId(
  label: string,
  value: string,
): string {
  return assertNonEmptyId(label, value);
}

export function assertSolutionSetRevision(
  revision: SolutionSetRevision,
): SolutionSetRevision {
  if (revision === "0" || !isCanonicalU64Decimal(revision)) {
    throw new Error("SolutionSet revision must be a positive canonical u64 string.");
  }
  return revision;
}

export function assertMaterializedDatasetPathId(label: string, value: string): string {
  assertSolutionSetMemberId(label, value);
  if (utf8ByteLength(value) > 1024) {
    throw new Error(`Invalid ${label}.`);
  }
  return value;
}

function normalizeSolutionSetPageQuery<
  T extends {
    after_artifact_id?: string | null;
    after_member_id?: string | null;
    limit?: number | null;
  },
>(
  query: T,
): T {
  const limit = query.limit ?? 50;
  if (!Number.isSafeInteger(limit) || limit < 1 || limit > 100) {
    throw new Error("SolutionSet page limit must be an integer between 1 and 100.");
  }
  if (query.after_member_id != null) {
    assertSolutionSetMemberId("member cursor", query.after_member_id);
  }
  if (query.after_artifact_id != null) {
    assertSolutionSetMemberId("artifact cursor", query.after_artifact_id);
  }
  return {
    ...query,
    after_artifact_id: query.after_artifact_id ?? undefined,
    after_member_id: query.after_member_id ?? undefined,
    limit,
  };
}

function workspaceQueryParams(query: WorkspaceItemsQuery): Record<string, unknown> {
  const wire: Record<string, unknown> = {};
  if (query.kind) wire.kind = query.kind;
  if (query.sort) wire.sort = query.sort;
  if (query.search) wire.search = query.search;
  if (query.limit !== undefined) wire.limit = query.limit;
  if (query.includeMissing !== undefined) wire.include_missing = query.includeMissing;
  return wire;
}

const FULLMAG_SESSION_SCOPE_HEADER = "x-fullmag-session-scope";
const INTERNAL_TIMEOUT_HEADER = "x-fullmag-client-timeout-ms";
const INTERNAL_PRIORITY_HEADER = "x-fullmag-client-priority";

function sessionScopeHeaders(options: RequestOptions): Record<string, string> {
  const headers: Record<string, string> = {};
  if (options.sessionScopeKey?.startsWith("empty-texture=")) {
    headers["x-fullmag-empty-texture-scope"] = options.sessionScopeKey.slice("empty-texture=".length);
  } else if (options.sessionScopeKey) {
    headers[FULLMAG_SESSION_SCOPE_HEADER] = options.sessionScopeKey;
  }
  if (
    typeof options.timeoutMs === "number" &&
    Number.isFinite(options.timeoutMs) &&
    options.timeoutMs >= 0
  ) {
    headers[INTERNAL_TIMEOUT_HEADER] = String(Math.trunc(options.timeoutMs));
  }
  if (options.priority) {
    headers[INTERNAL_PRIORITY_HEADER] = options.priority;
  }
  return headers;
}

interface ComputeNodePolicyWriteOptions extends RequestOptions {
  readonly operatorCapability: string;
  readonly expectedRevision: number;
}

interface ComputeProfileWriteOptions extends RequestOptions {
  readonly operatorCapability: string;
}

function baseRevisionPayload(options?: AuthoringWriteOptions): { base_revision?: number } {
  return options?.baseRevision === undefined
    ? {}
    : { base_revision: options.baseRevision };
}

function shouldMaterializeFieldAfterJsonError(error: unknown): boolean {
  return (
    error instanceof ControlRoomApiError &&
    error.status === 404 &&
    error.message.toLowerCase().includes("not available")
  );
}

function throwIfAborted(signal?: AbortSignal | null): void {
  if (signal?.aborted) {
    throw new DOMException("Aborted", "AbortError");
  }
}

function delay(ms: number, signal?: AbortSignal | null): Promise<void> {
  return new Promise((resolve, reject) => {
    if (signal?.aborted) {
      reject(new DOMException("Aborted", "AbortError"));
      return;
    }

    const timeout = globalThis.setTimeout(resolve, ms);
    signal?.addEventListener(
      "abort",
      () => {
        globalThis.clearTimeout(timeout);
        reject(new DOMException("Aborted", "AbortError"));
      },
      { once: true },
    );
  });
}

export interface ControlRoomApiOptions {
  /**
   * Whether this API client targets the local sidecar owned by this window and
   * may attach the local Tauri authoring/operator capability (`x-fullmag-authoring-pin`
   * / `x-fullmag-operator-token`). Must be `false` for remote backends.
   */
  allowLocalAuthoringPin?: boolean;
  /**
   * Whether this API client targets the local Tauri desktop window bridge and
   * may lazily resolve its exact-origin `local_window_bridge_capability` token
   * over Tauri IPC when no explicit `authToken` is configured.
   * Must be `false` for remote backends.
   */
  allowLocalBridgeCapability?: boolean;
  authToken?: string | null;
  credentialsMode?: RequestCredentials;
  expectedApiInstance?: string | null;
  baseUrl?: string;
  binaryDecodeScheduler?: BinaryDecodeScheduler;
  defaultTimeoutMs?: number;
  diagnostics?: RequestDiagnosticsController;
  fetchImpl?: FetchLike;
  getDiagnosticSessionScope?: () => string | null;
  subscribeSessionScope?: (listener: (scopeKey: string | null) => void) => () => void;
  maxGetRetries?: number;
  retryDelayMs?: number;
  requestIdFactory?: () => string;
  sessionId?: string | null;
}

export interface ScriptApplyOptions extends RequestOptions {
  /** Optional desktop/Tauri authoring pin forwarded in `x-fullmag-authoring-pin`. */
  readonly authoringPin?: string | null;
  /** Optional local compute operator capability forwarded in `x-fullmag-authoring-pin` and `Authorization`. */
  readonly operatorCapability?: string | null;
}

export type ControlRoomMutationPath =
  | OpenApiV2Path
  | typeof MESH_BUILD_CURRENT_CANCEL_PATH
  | PendingMagneticTexturesJsonPostPath
  | PendingMagneticTexturesJsonDeletePath;

export interface BeforeModelMutationContext {
  readonly method: "POST" | "PATCH" | "PUT" | "DELETE";
  readonly path: ControlRoomMutationPath;
  readonly body?: unknown;
  readonly params?: Record<string, unknown>;
}

export type BeforeModelMutationDecision = "proceed" | "abort";

export type BeforeModelMutationGuard = (
  context: BeforeModelMutationContext,
) => BeforeModelMutationDecision | Promise<BeforeModelMutationDecision>;

export class ModelMutationCancelledError extends Error {
  readonly code = "model_mutation_cancelled" as const;
  readonly method: BeforeModelMutationContext["method"];
  readonly path: ControlRoomMutationPath;

  constructor(context: BeforeModelMutationContext, message?: string) {
    super(
      message ??
        `Model mutation cancelled by No-Divergence Fence before ${context.method} ${context.path}.`,
    );
    this.name = "ModelMutationCancelledError";
    this.method = context.method;
    this.path = context.path;
  }
}

export function isModelMutationCancelledError(
  error: unknown,
): error is ModelMutationCancelledError {
  return (
    error instanceof ModelMutationCancelledError ||
    (typeof error === "object" &&
      error !== null &&
      "code" in error &&
      (error as { code?: unknown }).code === "model_mutation_cancelled")
  );
}

const MODEL_MUTATION_GUARD_PREFIX = MODEL_SCRIPT_PATH.slice(
  0,
  MODEL_SCRIPT_PATH.lastIndexOf("/") + 1,
);
const MESHING_MUTATION_GUARD_PREFIX = MESHING_SUMMARY_PATH.slice(
  0,
  MESHING_SUMMARY_PATH.lastIndexOf("/") + 1,
);

const NON_MUTATING_MODEL_PATHS = new Set<string>([
  MODEL_TRANSPORT_VALIDATION_PATH,
  MODEL_TUNNEL_BARRIER_PATH,
  MODEL_TUNNEL_BARRIERS_PATH,
  MODEL_EXCHANGE_BIAS_INTERFACE_PATH,
  MODEL_EXCHANGE_BIAS_INTERFACES_PATH,
  MODEL_INTERFACIAL_ANISOTROPY_PATH,
  MODEL_INTERFACIAL_ANISOTROPIES_PATH,
  MODEL_EXTERNAL_CIRCUIT_PATH,
  MODEL_EXTERNAL_CIRCUITS_PATH,
  MODEL_MTJ_VALIDATION_PATH,
  MODEL_READY_ANTENNA_TERMS_PATH,
  MODEL_FROZEN_SPINS_PREVIEWS_PATH,
]);

/**
 * Returns true for mutating requests targeting `/v2/sessions/current/model/...`
 * or `/v2/sessions/current/meshing/...`, strictly excluding
 * `/v2/sessions/current/model/script`, `/v2/sessions/current/model/script/*`,
 * and non-mutating validation/preview POST routes under `/model/*`.
 */
export function isGuardedModelMutationPath(path: string): boolean {
  if (
    path === MODEL_SCRIPT_PATH ||
    path.startsWith(`${MODEL_SCRIPT_PATH}/`) ||
    NON_MUTATING_MODEL_PATHS.has(path)
  ) {
    return false;
  }
  return (
    path.startsWith(MODEL_MUTATION_GUARD_PREFIX) ||
    path.startsWith(MESHING_MUTATION_GUARD_PREFIX)
  );
}

const LOCAL_LOOPBACK_HOSTNAMES = new Set(["localhost", "127.0.0.1", "::1", "[::1]"]);
const OPERATOR_TOKEN_HEADER = "x-fullmag-operator-token";

function isLoopbackApiBase(baseUrl: string): boolean {
  try {
    const parsed = new URL(baseUrl);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
      return false;
    }
    return LOCAL_LOOPBACK_HOSTNAMES.has(parsed.hostname.toLowerCase());
  } catch {
    return false;
  }
}

function sameApiOrigin(a: string, b: string): boolean {
  return sameControlRoomApiOrigin(a, b);
}

function resolveAllowLocalAuthoringPin(
  explicit: boolean | undefined,
  resolvedBaseUrl: string,
  rawBaseUrl: string | undefined,
): boolean {
  if (explicit === false) {
    return false;
  }
  const localBase = resolveControlRoomApiBase();
  const matchesLocalBase = sameApiOrigin(resolvedBaseUrl, localBase);
  if (explicit === true) {
    return matchesLocalBase || isLoopbackApiBase(resolvedBaseUrl);
  }
  if (rawBaseUrl === undefined) {
    return matchesLocalBase || isLoopbackApiBase(resolvedBaseUrl);
  }
  if (typeof window !== "undefined") {
    return matchesLocalBase;
  }
  if (localBase !== "http://localhost") {
    return matchesLocalBase;
  }
  return isLoopbackApiBase(resolvedBaseUrl);
}

function resolveAllowLocalBridgeCapability(
  explicit: boolean | undefined,
  resolvedBaseUrl: string,
  rawBaseUrl: string | undefined,
): boolean {
  if (explicit === false) {
    return false;
  }
  if (!isLoopbackApiBase(resolvedBaseUrl)) {
    return false;
  }
  if (explicit === true) {
    return true;
  }
  if (rawBaseUrl === undefined) {
    return true;
  }
  if (typeof window !== "undefined") {
    return sameApiOrigin(resolvedBaseUrl, resolveControlRoomApiBase());
  }
  return false;
}

function scriptAuthoringHeaders(
  options?: ScriptApplyOptions,
  allowLocalAuthoringPin = true,
): Record<string, string> | undefined {
  if (!allowLocalAuthoringPin) {
    return undefined;
  }
  const headers: Record<string, string> = {};
  if (options?.authoringPin) {
    headers[SCRIPT_AUTHORING_PIN_HEADER] = options.authoringPin;
  }
  if (options?.operatorCapability) {
    if (!headers[SCRIPT_AUTHORING_PIN_HEADER]) {
      headers[SCRIPT_AUTHORING_PIN_HEADER] = options.operatorCapability;
    }
    headers.Authorization = `Bearer ${options.operatorCapability}`;
  }
  return Object.keys(headers).length > 0 ? headers : undefined;
}

export class ControlRoomApiError extends Error {
  constructor(
    message: string,
    readonly status: number,
    readonly requestId: string | null = null,
    readonly code: string | null = null,
    readonly details: Readonly<Record<string, unknown>> | null = null,
  ) {
    super(message);
    this.name = "ControlRoomApiError";
  }
}

export function isScriptDiskConflictError(
  error: unknown,
): error is ControlRoomApiError & { readonly details: ScriptDiskConflictErrorPayload } {
  return (
    error instanceof ControlRoomApiError &&
    error.status === 409 &&
    error.code === "script_disk_conflict" &&
    error.details !== null &&
    typeof error.details.actual_disk_sha256 === "string" &&
    typeof error.details.disk_source === "string"
  );
}

export function isScriptPathReadOnlyError(error: unknown): boolean {
  return (
    error instanceof ControlRoomApiError &&
    error.status === 403 &&
    error.code === "script_path_read_only_in_container"
  );
}

export function isScriptSceneUnpatchedConflictError(
  error: unknown,
): error is ControlRoomApiError {
  return (
    error instanceof ControlRoomApiError &&
    error.status === 409 &&
    error.code === "script_scene_unpatched_conflict"
  );
}

export function isScriptRestoreHistoryExpiredError(
  error: unknown,
): error is ControlRoomApiError {
  return (
    error instanceof ControlRoomApiError &&
    error.status === 409 &&
    error.code === "script_restore_history_expired"
  );
}

export function isSessionArchiveRequiresImportError(
  error: unknown,
): error is ControlRoomApiError & {
  readonly details: SessionArchiveRequiresImportErrorResource;
} {
  return (
    error instanceof ControlRoomApiError &&
    error.status === 422 &&
    error.code === "session_archive_requires_import" &&
    error.details !== null
  );
}

export function isModeFieldOmittedByRetentionError(
  error: unknown,
): error is ControlRoomApiError & {
  readonly details: ModeFieldOmittedByRetentionErrorPayload;
} {
  return (
    error instanceof ControlRoomApiError &&
    error.status === 409 &&
    error.code === "mode_field_omitted_by_retention" &&
    error.details !== null &&
    typeof error.details.dataset_id === "string" &&
    typeof error.details.case_index === "number" &&
    error.details.retention_policy !== null &&
    typeof error.details.retention_policy === "object"
  );
}

export function isStaleEigenModeMeshError(
  error: unknown,
): error is ControlRoomApiError & {
  readonly details: StaleEigenModeMeshErrorPayload;
} {
  return (
    error instanceof ControlRoomApiError &&
    error.status === 409 &&
    error.code === "stale_eigen_mode_mesh" &&
    error.details !== null &&
    typeof error.details.dataset_id === "string" &&
    typeof error.details.expected_topology_fingerprint === "string" &&
    typeof error.details.active_viewport_topology_fingerprint === "string"
  );
}

function isHeldStudyRetirementPending(error: unknown): boolean {
  return error instanceof ControlRoomApiError &&
    error.status === 503 && error.code === "accepted_held_supersession_pending";
}

function parseSessionScopeKeyIdentity(scopeKey: string | null | undefined): {
  readonly sessionId: string;
  readonly requestScopeEpoch: string;
  readonly apiInstancePrefix: string | null;
} | null {
  if (!scopeKey) {
    return null;
  }
  const params = new URLSearchParams(scopeKey);
  const sessionId = params.get("session")?.trim() ?? "";
  const requestScopeEpoch = params.get("request_scope_epoch")?.trim() ?? "";
  if (!sessionId || !requestScopeEpoch) {
    return null;
  }
  const colonIndex = requestScopeEpoch.lastIndexOf(":");
  const apiInstancePrefix =
    colonIndex > 0 ? requestScopeEpoch.slice(0, colonIndex).trim() || null : null;
  return { sessionId, requestScopeEpoch, apiInstancePrefix };
}

function parseReplaceScopeIdentity(
  scope: string | null | undefined,
  fallbackSessionId: string | null,
): {
  readonly sessionId: string;
  readonly requestScopeEpoch: string;
  readonly apiInstancePrefix: string | null;
  readonly isQueryScope: boolean;
} | null {
  const trimmed = scope?.trim() ?? "";
  if (!trimmed) {
    return null;
  }
  const parsedQuery = parseSessionScopeKeyIdentity(trimmed);
  if (parsedQuery) {
    return { ...parsedQuery, isQueryScope: true };
  }
  const colonIndex = trimmed.lastIndexOf(":");
  const apiInstancePrefix =
    colonIndex > 0 ? trimmed.slice(0, colonIndex).trim() || null : null;
  const epochSuffix = colonIndex > 0 ? trimmed.slice(colonIndex + 1).trim() : "";
  if (fallbackSessionId && apiInstancePrefix && epochSuffix) {
    return {
      sessionId: fallbackSessionId,
      requestScopeEpoch: `${apiInstancePrefix}:${epochSuffix}`,
      apiInstancePrefix,
      isQueryScope: false,
    };
  }
  return null;
}

export class ControlRoomApi implements AuthenticatedBinaryFetchClient {
  /** Unique cache namespace for this API client instance. */
  readonly resourceCacheScope: string;

  private activeSessionId: string | null;
  private activeSessionGeneration = 0;
  private readonly allowLocalAuthoringPin: boolean;
  private readonly allowLocalBridgeCapability: boolean;
  private localBridgeCapabilityPromise: Promise<string | null> | null = null;
  private authToken: string | null;
  private readonly authTokenListeners = new Set<(token: string | null) => void>();
  private readonly credentialsMode: RequestCredentials | undefined;
  private readonly sessionListeners = new Set<(sessionId: string | null) => void>();
  private readonly sessionScopeListeners = new Set<(scopeKey: string | null) => void>();
  private readonly externalSubscribeSessionScope?: (
    listener: (scopeKey: string | null) => void,
  ) => () => void;
  private externalSessionScopeUnsubscribe: (() => void) | null = null;
  private explicitSessionScopeKey: string | null = null;
  private lastNotifiedSessionScopeKey: string | null | undefined = undefined;
  private readonly expectedApiInstance: string | null;
  private apiInstanceMismatch = false;
  private readonly baseUrl: string;
  private readonly binaryDecodeScheduler: BinaryDecodeScheduler;
  private readonly defaultTimeoutMs: number | undefined;
  private readonly requestDiagnostics: RequestDiagnosticsController | null;
  private readonly fetchImpl: FetchLike;
  private readonly hasCustomFetchImpl: boolean;
  private readonly getDiagnosticSessionScope: () => string | null;
  private readonly retiredSessionScopeKeys = new Set<string>();
  private readonly retiredReplacedSessions: Array<{
    readonly sessionId: string;
    readonly requestScopeEpoch: string;
  }> = [];
  private readonly maxGetRetries: number;
  private readonly retryDelayMs: number;
  private readonly requestIdFactory: () => string;
  private readonly transport: OpenApiV2Transport;
  private readonly fieldMaterializationRequests = new Map<string, Promise<void>>();
  private readonly meshFreshnessRequests = new Map<string, Promise<boolean>>();
  private readonly beforeModelMutationGuards = new Set<BeforeModelMutationGuard>();
  private cachedDslSchema: { readonly etag: string; readonly data: DslSchemaResource } | null =
    null;

  /**
   * Registers a workspace-level guard invoked before mutating REST calls to
   * `/v2/sessions/current/model/*` (excluding `/model/script/*`) and
   * `/v2/sessions/current/meshing/*` (ADR 0091 No-Divergence Fence).
   */
  registerBeforeModelMutationGuard(guard: BeforeModelMutationGuard): () => void {
    this.beforeModelMutationGuards.add(guard);
    return () => {
      this.beforeModelMutationGuards.delete(guard);
    };
  }

  readonly sessions = {
    previews: {
      fromScript: (request: ProjectFromScriptRequest, options?: RequestOptions) =>
        this.postJson<components["schemas"]["SessionSummaryResource"], ProjectFromScriptRequest>(
          SESSION_PREVIEW_FROM_SCRIPT_PATH,
          request,
          options,
        ),
      scene: (sessionId: string, options?: RequestOptions) =>
        this.requestJson<SceneResource>(SESSION_PREVIEW_PATH, options, { path: { session_id: sessionId } }),
      close: (sessionId: string, options?: RequestOptions) =>
        this.deleteJson<void>(SESSION_PREVIEW_PATH, options, { path: { session_id: sessionId } }),
    },
    list: (options?: RequestOptions) =>
      this.requestJson<SessionListResource>(SESSIONS_PATH, options),
    thumbnailUrl: (sessionId: string, revision?: string | null) =>
      sessionThumbnailUrl(this.baseUrl, sessionId, revision),
    uploadThumbnail: (
      payload: SessionThumbnailUploadRequest,
      options?: RequestOptions,
    ) =>
      this.putJson<SessionThumbnailUploadResponse, SessionThumbnailUploadRequest>(
        SESSION_THUMBNAIL_PATH,
        payload,
        options,
      ),
    create: async (input: CreateSessionRequest, options?: RequestOptions) => {
      // Match API precedence: when `create_new_slot: true` is requested (even alongside
      // a contradictory `replace_current: true`), no predecessor session is replaced or retired.
      const isReplaceRequest = Boolean(input.replace_current) && input.create_new_slot !== true;
      const explicitReplaceSessionId =
        isReplaceRequest && typeof input.replace_session_id === "string"
          ? input.replace_session_id.trim() || null
          : null;
      const explicitReplaceEpoch =
        isReplaceRequest && typeof input.replace_session_epoch === "number"
          ? input.replace_session_epoch
          : null;
      const explicitReplaceScope =
        isReplaceRequest && typeof input.replace_session_scope === "string"
          ? input.replace_session_scope.trim() || null
          : null;
      const diagnosticScopeBeforeCreate = isReplaceRequest
        ? this.getSessionScopeKey()
        : null;
      const previousSessionScopeKey =
        isReplaceRequest && !explicitReplaceSessionId
          ? diagnosticScopeBeforeCreate
          : null;
      const { data: response, apiInstanceId: postResponseApiInstanceId } =
        await this.postJsonWithResponseMeta<CreateSessionResponse, CreateSessionRequest>(
          SESSIONS_PATH,
          input,
          options,
        );
      if (isReplaceRequest) {
        const serverConfirmedScope =
          typeof response.replaced_session_scope === "string"
            ? response.replaced_session_scope.trim() || null
            : null;
        if (serverConfirmedScope) {
          const parsedServerScope = parseReplaceScopeIdentity(
            serverConfirmedScope,
            explicitReplaceSessionId,
          );
          if (parsedServerScope?.apiInstancePrefix) {
            this.retiredReplacedSessions.push({
              sessionId: parsedServerScope.sessionId,
              requestScopeEpoch: parsedServerScope.requestScopeEpoch,
            });
          }
          if (parsedServerScope?.isQueryScope) {
            this.retiredSessionScopeKeys.add(serverConfirmedScope);
          }
        } else if (explicitReplaceSessionId) {
          const parsedInputScope = parseReplaceScopeIdentity(
            explicitReplaceScope,
            explicitReplaceSessionId,
          );
          const parsedDiagnosticBeforeCreate = parseSessionScopeKeyIdentity(
            diagnosticScopeBeforeCreate,
          );
          const diagnosticMatchesReplaced =
            parsedDiagnosticBeforeCreate !== null &&
            parsedDiagnosticBeforeCreate.sessionId === explicitReplaceSessionId;
          if (parsedInputScope?.apiInstancePrefix) {
            this.retiredReplacedSessions.push({
              sessionId: parsedInputScope.sessionId,
              requestScopeEpoch: parsedInputScope.requestScopeEpoch,
            });
            if (parsedInputScope.isQueryScope && explicitReplaceScope) {
              this.retiredSessionScopeKeys.add(explicitReplaceScope);
            }
          } else if (explicitReplaceEpoch !== null) {
            // Only retire using the API instance header captured from THIS EXACT
            // POST response (or the pinned expectedApiInstance), never a mutable
            // shared field that a concurrent GET could overwrite.
            const confirmedApiInstanceId =
              postResponseApiInstanceId ?? this.expectedApiInstance ?? null;
            if (confirmedApiInstanceId) {
              this.retiredReplacedSessions.push({
                sessionId: explicitReplaceSessionId,
                requestScopeEpoch: `${confirmedApiInstanceId}:${explicitReplaceEpoch}`,
              });
            } else if (
              diagnosticMatchesReplaced &&
              diagnosticScopeBeforeCreate
            ) {
              this.retiredSessionScopeKeys.add(diagnosticScopeBeforeCreate);
            }
          } else if (diagnosticMatchesReplaced && diagnosticScopeBeforeCreate) {
            this.retiredSessionScopeKeys.add(diagnosticScopeBeforeCreate);
          }
        } else if (previousSessionScopeKey) {
          this.retiredSessionScopeKeys.add(previousSessionScopeKey);
        }
      }
      return response;
    },
    delete: (sessionId: string, options?: DeleteSessionOptions) =>
      this.deleteJson<void>(SESSION_BY_ID_PATH, options, {
        path: { session_id: sessionId },
        ...(options?.purgeFiles !== undefined
          ? { query: { purge_files: options.purgeFiles } }
          : {}),
      }),
    current: {
      status: (options?: RequestOptions) =>
        this.requestJson<LiveStatusResource>(SESSION_STATUS_PATH, options),
      gpuReservation: (options?: RequestOptions) =>
        this.requestJson<SessionGpuReservationResource>(
          SESSION_GPU_RESERVATION_PATH,
          options,
        ),
      reserveGpu: (
        input: SessionGpuReservationRequest,
        options?: RequestOptions,
      ) =>
        this.putJson<SessionGpuReservationResource, SessionGpuReservationRequest>(
          SESSION_GPU_RESERVATION_PATH,
          input,
          options,
        ),
      releaseGpu: (options?: RequestOptions) =>
        this.deleteJson<SessionGpuReservationResource>(
          SESSION_GPU_RESERVATION_PATH,
          options,
        ),
    },
  };

  /**
   * The workspace database (projects, scripts, result folders) as the start
   * screen reads it. Answers are `unknown` on purpose: the caller validates
   * them (modules/start/model/workspaceApiTypes.ts) until generated types exist.
   */
  readonly workspace = {
    limitApprovals: (options?: RequestOptions) =>
      this.requestJson<LimitApprovalResource[]>(SESSION_LIMIT_APPROVALS_PATH, options),
    decideLimit: (id: string, input: LimitDecisionRequest, options?: RequestOptions) =>
      this.postJson<LimitApprovalResource, LimitDecisionRequest>(
        SESSION_LIMIT_APPROVAL_PATH, input, options, { path: { id } },
      ),
    limits: (options?: RequestOptions) =>
      this.requestJson<WorkspaceLimitsResource>(WORKSPACE_LIMITS_PATH, options),
    updateLimits: (input: WorkspaceLimitsPatch, options?: RequestOptions) =>
      this.patchJson<WorkspaceLimitsResource, WorkspaceLimitsPatch>(WORKSPACE_LIMITS_PATH, input, options),
    listMaterials: (options?: RequestOptions) =>
      this.requestJson<MaterialLibraryResource>(WORKSPACE_MATERIAL_LIBRARY_PATH, options),
    publishMaterialVersion: (input: MaterialVersionPublishRequest, options?: RequestOptions) =>
      this.postJson<MaterialVersionMutationResource, MaterialVersionPublishRequest>(
        WORKSPACE_MATERIAL_LIBRARY_VERSIONS_PATH, input, options,
      ),
    updateMaterialVersion: (family: string, version: string, input: MaterialVersionUpdateRequest, options?: RequestOptions) =>
      this.patchJson<MaterialVersionMutationResource, MaterialVersionUpdateRequest>(
        WORKSPACE_MATERIAL_LIBRARY_VERSION_PATH, input, options, { path: { family, version } },
      ),
    createMaterial: (input: MaterialLibraryWriteRequest, options?: RequestOptions) =>
      this.postJson<MaterialLibraryMutationResource, MaterialLibraryWriteRequest>(WORKSPACE_MATERIAL_LIBRARY_PATH, input, options),
    updateMaterial: (id: string, input: MaterialLibraryUpdateRequest, options?: RequestOptions) =>
      this.putJson<MaterialLibraryMutationResource, MaterialLibraryUpdateRequest>(WORKSPACE_MATERIAL_LIBRARY_ENTRY_PATH, input, options, { path: { id } }),
    deleteMaterial: (id: string, input: MaterialLibraryDeleteRequest, options?: RequestOptions) =>
      this.deleteJsonWithBody<MaterialLibraryDeleteResource, MaterialLibraryDeleteRequest>(WORKSPACE_MATERIAL_LIBRARY_ENTRY_PATH, input, options, { path: { id } }),
    analyticalModels: {
      list: (options?: RequestOptions) =>
        this.requestJson<AnalyticalModelLibraryResource>(WORKSPACE_ANALYTICAL_MODELS_PATH, options),
      create: (input: UserAnalyticalModelWriteRequest, options?: RequestOptions) =>
        this.postJson<UserAnalyticalModelMutationResource, UserAnalyticalModelWriteRequest>(
          WORKSPACE_ANALYTICAL_MODELS_PATH,
          input,
          options,
        ),
      update: (
        id: string,
        input: AnalyticalModelLibraryUpdateRequest,
        options?: RequestOptions,
      ) =>
        this.putJson<UserAnalyticalModelMutationResource, AnalyticalModelLibraryUpdateRequest>(
          WORKSPACE_ANALYTICAL_MODEL_ENTRY_PATH,
          input,
          options,
          { path: { id } },
        ),
      remove: (
        id: string,
        input: AnalyticalModelLibraryDeleteRequest,
        options?: RequestOptions,
      ) =>
        this.deleteJsonWithBody<
          AnalyticalModelLibraryDeleteResource,
          AnalyticalModelLibraryDeleteRequest
        >(WORKSPACE_ANALYTICAL_MODEL_ENTRY_PATH, input, options, { path: { id } }),
    },
    playback: (id: string, options?: RequestOptions) =>
      this.requestJson<SavedPlaybackResource>(WORKSPACE_ITEM_PLAYBACK_PATH, options, {path: {id}}),
    playbackGeometry: (id: string, revision: string, part: "topology"|"support", options?: BinaryRequestOptions) =>
      this.requestBinaryBytes(WORKSPACE_ITEM_PLAYBACK_GEOMETRY_PATH, {...options, maxResponseBytes: part === "support" ? 1024*1024 : 64*1024*1024},
        {id}, {revision, part}),
    playbackFrame: (id: string, stageId: string, frameIndex: number, revision: string, options?: BinaryRequestOptions) =>
      this.requestBinaryBytes(WORKSPACE_ITEM_PLAYBACK_FRAME_PATH, {...options, maxResponseBytes: 64 * 1024 * 1024},
        {id, frame_index: String(frameIndex)}, {stage_id: stageId, revision}),

    items: (query: WorkspaceItemsQuery = {}, options?: RequestOptions) =>
      this.requestJson<unknown>(WORKSPACE_ITEMS_PATH, options, {
        query: workspaceQueryParams(query),
      }),
    /** Unsaved scene edits of closed sessions. */
    drafts: (options?: RequestOptions) =>
      this.requestJson<components["schemas"]["WorkspaceDraftList"]>(
        WORKSPACE_DRAFTS_PATH,
        options,
      ),
    discardDraft: (id: string, options?: RequestOptions) =>
      this.deleteJson<components["schemas"]["WorkspaceDraftList"]>(
        WORKSPACE_DRAFT_PATH,
        options,
        { path: { id } },
      ),
    /** Opens the draft in a new session; it stays a draft until it is saved. */
    restoreDraft: (id: string, options?: RequestOptions) =>
      this.postJson<
        components["schemas"]["WorkspaceDraftRestored"],
        Record<string, never>
      >(WORKSPACE_DRAFT_RESTORE_PATH, {}, options, { path: { id } }),
    archivedResults: (options?: RequestOptions) =>
      this.requestJson<components["schemas"]["WorkspaceArchivedResultList"]>(
        WORKSPACE_ARCHIVED_RESULTS_PATH,
        options,
      ),
    restoreArchivedResult: (id: string, options?: RequestOptions) =>
      this.postJson<
        components["schemas"]["WorkspaceItem"],
        Record<string, never>
      >(WORKSPACE_ARCHIVED_RESULT_RESTORE_PATH, {}, options, { path: { id } }),
    item: (id: string, options?: RequestOptions) =>
      this.requestJson<unknown>(WORKSPACE_ITEM_PATH, options, { path: { id } }),
    history: (id: string, limit?: number, options?: RequestOptions) =>
      this.requestJson<unknown>(WORKSPACE_ITEM_HISTORY_PATH, options, {
        path: { id },
        query: limit === undefined ? {} : { limit },
      }),
    /** One page of the saved-frame index (`frames.json`) of a result folder. */
    frames: (id: string, from: number, limit: number, options?: RequestOptions) =>
      this.requestJson<unknown>(WORKSPACE_ITEM_FRAMES_PATH, options, {
        path: { id },
        query: { from, limit },
      }),
    /** An allow-listed per-user setting (`telemetry.enabled`, `update.available`). */
    setting: (key: string, options?: RequestOptions) =>
      this.requestJson<unknown>(WORKSPACE_SETTING_PATH, options, { path: { key } }),
    saveSetting: (key: string, value: boolean, options?: RequestOptions) =>
      this.putJson<unknown, { value: boolean }>(
        WORKSPACE_SETTING_PATH,
        { value },
        options,
        { path: { key } },
      ),
    thumbnailUrl: (id: string) => workspaceItemThumbnailUrl(this.baseUrl, id),
    archiveUrl: (id: string) => workspaceItemArchiveUrl(this.baseUrl, id),
    setPinned: (id: string, pinned: boolean, options?: RequestOptions) =>
      this.postJson<unknown, { pinned: boolean }>(
        WORKSPACE_ITEM_PIN_PATH,
        { pinned },
        options,
        { path: { id } },
      ),
    forget: (id: string, options?: RequestOptions) =>
      this.postJson<unknown, Record<string, never>>(WORKSPACE_ITEM_FORGET_PATH, {}, options, {
        path: { id },
      }),
    roots: (options?: RequestOptions) =>
      this.requestJson<unknown>(WORKSPACE_ROOTS_PATH, options),
    saveRoots: (roots: readonly WorkspaceRootWire[], expectedRevision: string, options?: RequestOptions) =>
      this.putJson<unknown, { roots: readonly WorkspaceRootWire[]; expected_revision: string }>(
        WORKSPACE_ROOTS_PATH,
        { roots, expected_revision: expectedRevision },
        options,
      ),
    scan: (roots?: readonly string[], options?: RequestOptions) =>
      this.postJson<unknown, { roots?: readonly string[] }>(
        WORKSPACE_SCAN_PATH,
        roots ? { roots } : {},
        options,
      ),
    addItem: (path: string, kind?: "project" | "script" | "result", options?: RequestOptions) =>
      this.postJson<unknown, { path: string; kind?: string }>(
        WORKSPACE_ITEMS_PATH,
        kind ? { path, kind } : { path },
        options,
      ),
    itemContent: (id: string, options?: RequestOptions) =>
      this.requestJson<WorkspaceItemContentResource>(
        WORKSPACE_ITEM_CONTENT_PATH,
        options,
        { path: { id } },
      ),
    downloadItem: (id: string, options?: BinaryDownloadOptions) =>
      this.downloadBinaryToDevice(WORKSPACE_ITEM_DOWNLOAD_PATH, {
        ...options,
        pathParams: { id },
      }),
    downloadArchive: (id: string, options?: BinaryDownloadOptions) =>
      this.downloadBinaryToDevice(WORKSPACE_ITEM_ARCHIVE_PATH, {
        ...options,
        fallbackFileName: options?.fallbackFileName ?? `${id}.zip`,
        pathParams: { id },
      }),
    fetchThumbnailBlob: (id: string, options?: RequestOptions) =>
      this.fetchAuthenticatedBlob(WORKSPACE_ITEM_THUMBNAIL_PATH, {
        ...options,
        pathParams: { id },
      }),
  };

  // Credentials belong to the app's own API, never a user-selected remote workspace.
  // Keep them out of model mutation hooks, resource caches and session-scope headers.
  readonly microLab = {
    resumeTarget: () => this.allowLocalAuthoringPin && isLoopbackApiBase(this.baseUrl) ? this.baseUrl : null,
    available: () => this.allowLocalAuthoringPin && (
      isLoopbackApiBase(this.baseUrl) ||
      (typeof window !== "undefined" && window.location?.protocol === "https:" &&
        sameApiOrigin(this.baseUrl, window.location.origin))
    ),
    device: async (
      signal?: AbortSignal,
    ): Promise<MicroLabDeviceStatusResource> => {
      this.requireMicroLabTarget(true);
      if (
        !this.allowLocalAuthoringPin ||
        !isLoopbackApiBase(this.baseUrl) ||
        typeof window === "undefined" ||
        !window.location?.origin ||
        !sameApiOrigin(this.baseUrl, window.location.origin)
      ) {
        return { available: false, host_token_saved: false, can_resume: false };
      }
      const result = await this.transport.GET(
        PLATFORM_MICROLAB_DEVICE_PATH,
        {
          cache: "no-store",
          redirect: "error",
          signal,
        } as never,
      );
      this.requireApiInstanceCurrent();
      const status = readOpenApiResult<unknown>(result);
      if (!isMicroLabDeviceStatusResource(status)) {
        throw new ControlRoomApiError("MicroLab profile status is invalid.", 502, null, "microlab_device_response_invalid");
      }
      return status;
    },
    configureDevice: async (
      settings: MicroLabProfileSettings,
      signal?: AbortSignal,
    ): Promise<MicroLabDeviceStatusResource> => {
      this.requireMicroLabTarget(true);
      if (!this.allowLocalAuthoringPin || !isLoopbackApiBase(this.baseUrl) ||
          typeof window === "undefined" || !window.location?.origin ||
          !sameApiOrigin(this.baseUrl, window.location.origin)) {
        throw new ControlRoomApiError("Open this local Fullmag build to update MicroLab settings.", 403);
      }
      const result = await this.transport.PUT(PLATFORM_MICROLAB_DEVICE_PATH, {
        body: settings,
        cache: "no-store",
        redirect: "error",
        signal,
      });
      this.requireApiInstanceCurrent();
      const status = readOpenApiResult<unknown>(result);
      if (!isMicroLabDeviceStatusResource(status)) {
        throw new ControlRoomApiError("MicroLab profile settings response is invalid.", 502, null, "microlab_device_response_invalid");
      }
      return status;
    },
    deviceLogin: async (
      options?: { readonly explicit?: boolean; readonly signal?: AbortSignal },
    ): Promise<MicroLabLoginResource | null> => {
      this.requireMicroLabTarget();
      if (!this.allowLocalAuthoringPin || !isLoopbackApiBase(this.baseUrl) || typeof window === "undefined" ||
          !window.location?.origin || !sameApiOrigin(this.baseUrl, window.location.origin)) return null;
      const body = options?.explicit === undefined
        ? { device_login: true as const }
        : { device_login: true as const, explicit: options.explicit };
      const result = await this.transport.POST(PLATFORM_MICROLAB_SESSION_PATH, {
        body: body as never,
        cache: "no-store",
        redirect: "error",
        signal: options?.signal,
      });
      this.requireApiInstanceCurrent();
      return result.response.status === 204 ? null : readOpenApiResult<MicroLabLoginResource>(result);
    },
    signIn: async (
      cliToken: string,
      options?: { readonly rememberOnHost?: boolean; readonly signal?: AbortSignal },
    ) => {
      this.requireMicroLabTarget();
      const body = options?.rememberOnHost === undefined
        ? { cli_token: cliToken }
        : { cli_token: cliToken, remember_on_host: options.rememberOnHost };
      const result = await this.transport.POST(PLATFORM_MICROLAB_SESSION_PATH, {
        body: body as never,
        cache: "no-store",
        redirect: "error",
        signal: options?.signal,
      });
      this.requireApiInstanceCurrent();
      return readOpenApiResult<MicroLabLoginResource>(result);
    },
    check: async (handle: string, signal?: AbortSignal) => {
      this.requireMicroLabTarget();
      const result = await this.transport.GET(PLATFORM_MICROLAB_SESSION_PATH, {
        params: { header: { "x-fullmag-microlab-session": handle } },
        cache: "no-store",
        redirect: "error",
        signal,
      });
      this.requireApiInstanceCurrent();
      return readOpenApiResult<MicroLabIdentityResource>(result);
    },
    workspace: async (handle: string, signal?: AbortSignal) => {
      this.requireMicroLabTarget();
      const result = await this.transport.GET(PLATFORM_MICROLAB_WORKSPACE_PATH, {
        params: { header: { "x-fullmag-microlab-session": handle } },
        cache: "no-store",
        redirect: "error",
        signal,
      });
      this.requireApiInstanceCurrent();
      return readOpenApiResult<MicroLabWorkspaceResource>(result);
    },
    queue: async (handle: string, body: MicroLabCommand, signal?: AbortSignal) => {
      this.requireMicroLabTarget();
      const result = await this.transport.POST(PLATFORM_MICROLAB_QUEUE_PATH, {
        body: body as never, params: { header: { "x-fullmag-microlab-session": handle } },
        cache: "no-store", redirect: "error", signal,
      });
      this.requireApiInstanceCurrent();
      return readOpenApiResult<MicroLabQueueReply>(result);
    },
    chunk: async (handle: string, body: MicroLabChunkRequest, signal?: AbortSignal) => {
      this.requireMicroLabTarget();
      const result = await this.transport.POST(PLATFORM_MICROLAB_CHUNK_PATH, {
        body, params: { header: { "x-fullmag-microlab-session": handle } },
        cache: "no-store", redirect: "error", signal, parseAs: "arrayBuffer",
      });
      this.requireApiInstanceCurrent();
      return readOpenApiResult<ArrayBuffer>(result);
    },
    signOut: async (
      handle: string | null,
      options?: { readonly forgetHost?: boolean; readonly signal?: AbortSignal },
    ) => {
      this.requireMicroLabTarget(true);
      const params: Record<string, unknown> = {};
      if (typeof handle === "string" && handle.length > 0) {
        params.header = { "x-fullmag-microlab-session": handle };
      }
      if (options?.forgetHost !== undefined) {
        params.query = { forget_host: options.forgetHost };
      }
      const result = await this.transport.DELETE(PLATFORM_MICROLAB_SESSION_PATH, {
        ...(Object.keys(params).length > 0 ? { params: params as never } : {}),
        cache: "no-store",
        redirect: "error",
        signal: options?.signal,
      } as never);
      this.requireApiInstanceCurrent();
      readOpenApiResult(result);
    },
    listPools: async (
      handle: string,
      signal?: AbortSignal,
    ): Promise<MicroLabListPoolsResource> => {
      this.requireMicroLabTarget();
      const result = await this.transport.GET(PLATFORM_MICROLAB_POOLS_PATH, {
        params: { header: { "x-fullmag-microlab-session": handle } },
        cache: "no-store",
        redirect: "error",
        signal,
      } as never);
      this.requireApiInstanceCurrent();
      return readOpenApiResult<MicroLabListPoolsResource>(result);
    },
    createPool: async (
      handle: string,
      body: MicroLabCreatePoolRequest,
      signal?: AbortSignal,
    ): Promise<MicroLabPoolDetail> => {
      this.requireMicroLabTarget();
      if (body.requested_device === "gpu" && body.partition !== "proxima") {
        throw new ControlRoomApiError(
          "GPU execution requires the Proxima GPU partition. CPU-only partitions cannot satisfy forced GPU runs.",
          400,
          null,
          "microlab_gpu_partition_required",
        );
      }
      const result = await this.transport.POST(PLATFORM_MICROLAB_POOLS_PATH, {
        body: body as never,
        params: { header: { "x-fullmag-microlab-session": handle } },
        cache: "no-store",
        redirect: "error",
        signal,
      } as never);
      this.requireApiInstanceCurrent();
      return readOpenApiResult<MicroLabPoolDetail>(result);
    },
    getPool: async (
      handle: string,
      poolId: string,
      signal?: AbortSignal,
    ): Promise<MicroLabPoolDetail> => {
      this.requireMicroLabTarget();
      const result = await this.transport.GET(
        PLATFORM_MICROLAB_POOL_DETAIL_PATH,
        {
          params: {
            path: { pool_id: poolId },
            header: { "x-fullmag-microlab-session": handle },
          },
          cache: "no-store",
          redirect: "error",
          signal,
        } as never,
      );
      this.requireApiInstanceCurrent();
      return readOpenApiResult<MicroLabPoolDetail>(result);
    },
    controlPool: async (
      handle: string,
      poolId: string,
      action: MicroLabPoolControlAction,
      signal?: AbortSignal,
    ): Promise<MicroLabPoolDetail> => {
      this.requireMicroLabTarget();
      const result = await this.transport.POST(
        PLATFORM_MICROLAB_POOL_CONTROL_PATH,
        {
          body: { action } as never,
          params: {
            path: { pool_id: poolId },
            header: { "x-fullmag-microlab-session": handle },
          },
          cache: "no-store",
          redirect: "error",
          signal,
        } as never,
      );
      this.requireApiInstanceCurrent();
      return readOpenApiResult<MicroLabPoolDetail>(result);
    },
    planStudySweep: async (
      handle: string | null,
      body: SubmitStudySweepDagRequest,
      signal?: AbortSignal,
    ): Promise<StudySweepDagPlanPreview> => {
      if (handle) this.requireMicroLabTarget();
      if (body.requested_device === "gpu" && body.partition !== "proxima") {
        throw new ControlRoomApiError(
          "GPU execution requires the Proxima GPU partition. CPU-only partitions cannot satisfy forced GPU runs.",
          400,
          null,
          "microlab_gpu_partition_required",
        );
      }
      const result = await this.transport.POST(
        PLATFORM_MICROLAB_STUDY_SWEEPS_PLAN_PATH,
        {
          body,
          params: handle ? { header: { "x-fullmag-microlab-session": handle } } : {},
          cache: "no-store",
          redirect: "error",
          signal,
        } as never,
      );
      this.requireApiInstanceCurrent();
      return readOpenApiResult<StudySweepDagPlanPreview>(result);
    },
    launchStudySweep: async (
      handle: string | null,
      body: SubmitStudySweepDagRequest,
      signal?: AbortSignal,
    ): Promise<StudySweepDagRunResponse> => {
      if (handle) this.requireMicroLabTarget();
      if (body.requested_device === "gpu" && body.partition !== "proxima") {
        throw new ControlRoomApiError(
          "GPU execution requires the Proxima GPU partition. CPU-only partitions cannot satisfy forced GPU runs.",
          400,
          null,
          "microlab_gpu_partition_required",
        );
      }
      const result = await this.transport.POST(
        PLATFORM_MICROLAB_STUDY_SWEEPS_RUNS_PATH,
        {
          body,
          params: handle ? { header: { "x-fullmag-microlab-session": handle } } : {},
          cache: "no-store",
          redirect: "error",
          signal,
        } as never,
      );
      this.requireApiInstanceCurrent();
      return readOpenApiResult<StudySweepDagRunResponse>(result);
    },
    getStudySweepRun: async (
      handle: string | null,
      poolId: string,
      signal?: AbortSignal,
    ): Promise<StudySweepDagRunResponse> => {
      if (handle) this.requireMicroLabTarget();
      const result = await this.transport.GET(
        PLATFORM_MICROLAB_STUDY_SWEEPS_RUN_DETAIL_PATH,
        {
          params: {
            path: { pool_id: poolId },
            ...(handle ? { header: { "x-fullmag-microlab-session": handle } } : {}),
          },
          cache: "no-store",
          redirect: "error",
          signal,
        } as never,
      );
      this.requireApiInstanceCurrent();
      return readOpenApiResult<StudySweepDagRunResponse>(result);
    },
    getStudySweepFmrMap: async (
      handle: string | null,
      poolId: string,
      signal?: AbortSignal,
    ): Promise<BinaryResourceResult<DecodedFmrMap>> => {
      if (handle) this.requireMicroLabTarget();
      return this.requestBinaryResource(
        PLATFORM_MICROLAB_STUDY_SWEEPS_FMR_MAP_PATH,
        "fmr-map",
        decodeFmrMap,
        { signal, maxResponseBytes: 256 * 1024 * 1024 },
        { pool_id: poolId },
        undefined,
        undefined,
        handle ? { "x-fullmag-microlab-session": handle } : undefined,
      );
    },
    cancelStudySweepRun: async (
      handle: string | null,
      poolId: string,
      signal?: AbortSignal,
    ): Promise<StudySweepDagRunResponse> => {
      if (handle) this.requireMicroLabTarget();
      const result = await this.transport.POST(
        PLATFORM_MICROLAB_STUDY_SWEEPS_RUN_CANCEL_PATH as never,
        {
          params: {
            path: { pool_id: poolId },
            ...(handle ? { header: { "x-fullmag-microlab-session": handle } } : {}),
          },
          cache: "no-store",
          redirect: "error",
          signal,
        } as never,
      );
      this.requireApiInstanceCurrent();
      return readOpenApiResult<StudySweepDagRunResponse>(result);
    },
    retryStudySweepCases: async (
      handle: string | null,
      poolId: string,
      body: RetryStudySweepCasesRequest,
      signal?: AbortSignal,
    ): Promise<StudySweepDagRunResponse> => {
      if (handle) this.requireMicroLabTarget();
      const result = await this.transport.POST(
        PLATFORM_MICROLAB_STUDY_SWEEPS_RUN_RETRY_PATH,
        {
          body,
          params: {
            path: { pool_id: poolId },
            ...(handle ? { header: { "x-fullmag-microlab-session": handle } } : {}),
          },
          cache: "no-store",
          redirect: "error",
          signal,
        } as never,
      );
      this.requireApiInstanceCurrent();
      return readOpenApiResult<StudySweepDagRunResponse>(result);
    },
    runners: {
      list: async (handle: string, before?: number, signal?: AbortSignal): Promise<RunnerList> => {
        this.requireMicroLabTarget();
        const result = await this.transport.GET(PLATFORM_MICROLAB_RUNNERS_PATH, {
          params: { header: { "x-fullmag-microlab-session": handle }, query: { before } },
          cache: "no-store",
          redirect: "error",
          signal,
        });
        this.requireApiInstanceCurrent();
        return readOpenApiResult<RunnerList>(result);
      },
      readiness: async (handle: string, projectId: number | null, partition: RunnerPartition, signal?: AbortSignal): Promise<RunnerReadiness> => {
        this.requireMicroLabTarget();
        const result = await this.transport.GET(PLATFORM_MICROLAB_RUNNERS_READINESS_PATH, {
          params: { header: { "x-fullmag-microlab-session": handle }, query: { ...(projectId == null ? {} : { project_id: projectId }), partition } },
          cache: "no-store",
          redirect: "error",
          signal,
        });
        this.requireApiInstanceCurrent();
        return readOpenApiResult<RunnerReadiness>(result);
      },
      reserve: async (handle: string, body: RunnerReserve, signal?: AbortSignal): Promise<RunnerReceipt> => {
        this.requireMicroLabTarget();
        const result = await this.transport.POST(PLATFORM_MICROLAB_RUNNERS_PATH, {
          params: { header: { "x-fullmag-microlab-session": handle } },
          body,
          cache: "no-store",
          redirect: "error",
          signal,
        });
        this.requireApiInstanceCurrent();
        return readOpenApiResult<RunnerReceipt>(result);
      },
      detail: async (handle: string, id: string, offset?: number, signal?: AbortSignal): Promise<RunnerDetail> => {
        this.requireMicroLabTarget();
        const result = await this.transport.GET(PLATFORM_MICROLAB_RUNNERS_DETAIL_PATH, {
          params: { header: { "x-fullmag-microlab-session": handle }, path: { runner_id: id }, query: { offset } },
          cache: "no-store",
          redirect: "error",
          signal,
        });
        this.requireApiInstanceCurrent();
        return readOpenApiResult<RunnerDetail>(result);
      },
      log: async (handle: string, id: string, slurmId: string, signal?: AbortSignal): Promise<RunnerLog> => {
        this.requireMicroLabTarget();
        const result = await this.transport.GET(PLATFORM_MICROLAB_RUNNERS_LOG_PATH, {
          params: { header: { "x-fullmag-microlab-session": handle }, path: { runner_id: id }, query: { slurm_job_id: slurmId } },
          cache: "no-store",
          redirect: "error",
          signal,
        });
        this.requireApiInstanceCurrent();
        return readOpenApiResult<RunnerLog>(result);
      },
      control: async (handle: string, id: string, body: RunnerControl, signal?: AbortSignal): Promise<RunnerControlReceipt> => {
        this.requireMicroLabTarget();
        const result = await this.transport.POST(PLATFORM_MICROLAB_RUNNERS_CONTROL_PATH, {
          params: { header: { "x-fullmag-microlab-session": handle }, path: { runner_id: id } },
          body,
          cache: "no-store",
          redirect: "error",
          signal,
        });
        this.requireApiInstanceCurrent();
        return readOpenApiResult<RunnerControlReceipt>(result);
      },
    },
    remoteEngine: {
      catalog: async (signal?: AbortSignal): Promise<ComputeStageRoutingCatalog> => {
        const result = await this.transport.GET(PLATFORM_MICROLAB_REMOTE_ENGINE_CATALOG_PATH, {
          cache: "no-store",
          redirect: "error",
          signal,
        } as never);
        this.requireApiInstanceCurrent();
        return readOpenApiResult<ComputeStageRoutingCatalog>(result);
      },
      state: async (
        handle?: string,
        signal?: AbortSignal,
      ): Promise<RemoteEngineStateResource> => {
        const useHandle =
          microLabModule.getSnapshot() && typeof handle === "string" && handle.length > 0;
        const result = await this.transport.GET(PLATFORM_MICROLAB_REMOTE_ENGINE_STATE_PATH, {
          ...(useHandle
            ? { params: { header: { "x-fullmag-microlab-session": handle } } }
            : {}),
          cache: "no-store",
          redirect: "error",
          signal,
        } as never);
        this.requireApiInstanceCurrent();
        return readOpenApiResult<RemoteEngineStateResource>(result);
      },
      updatePolicy: async (
        policy: RemoteEnginePolicy,
        handle?: string,
        signal?: AbortSignal,
      ): Promise<RemoteEngineStateResource> => {
        if (
          policy.pcss_defaults.requested_device === "gpu" &&
          policy.pcss_defaults.partition !== "proxima"
        ) {
          throw new ControlRoomApiError(
            "Forced GPU execution requires the 'proxima' GPU partition. CPU-only partitions cannot satisfy GPU requests.",
            400,
            null,
            "microlab_gpu_partition_required",
          );
        }
        const useHandle =
          microLabModule.getSnapshot() && typeof handle === "string" && handle.length > 0;
        const result = await this.transport.PUT(PLATFORM_MICROLAB_REMOTE_ENGINE_POLICY_PATH, {
          body: policy as never,
          ...(useHandle
            ? { params: { header: { "x-fullmag-microlab-session": handle } } }
            : {}),
          cache: "no-store",
          redirect: "error",
          signal,
        } as never);
        this.requireApiInstanceCurrent();
        return readOpenApiResult<RemoteEngineStateResource>(result);
      },
      createReservation: async (
        handle: string,
        body: CreateReservationRequest,
        signal?: AbortSignal,
      ): Promise<ReservedEngineLease> => {
        this.requireMicroLabTarget();
        if (body.requested_device === "gpu" && body.partition !== "proxima") {
          throw new ControlRoomApiError(
            "Forced GPU execution requires the 'proxima' GPU partition.",
            400,
            null,
            "microlab_gpu_partition_required",
          );
        }
        const result = await this.transport.POST(
          PLATFORM_MICROLAB_REMOTE_ENGINE_RESERVATIONS_PATH,
          {
            body: body as never,
            params: { header: { "x-fullmag-microlab-session": handle } },
            cache: "no-store",
            redirect: "error",
            signal,
          } as never,
        );
        this.requireApiInstanceCurrent();
        return readOpenApiResult<ReservedEngineLease>(result);
      },
      controlReservation: async (
        handle: string,
        reservationId: string,
        body: ReservationControlRequest,
        signal?: AbortSignal,
      ): Promise<ReservedEngineLease> => {
        this.requireMicroLabTarget();
        const result = await this.transport.POST(
          PLATFORM_MICROLAB_REMOTE_ENGINE_RESERVATION_CONTROL_PATH,
          {
            body: body as never,
            params: {
              path: { reservation_id: reservationId },
              header: { "x-fullmag-microlab-session": handle },
            },
            cache: "no-store",
            redirect: "error",
            signal,
          } as never,
        );
        this.requireApiInstanceCurrent();
        return readOpenApiResult<ReservedEngineLease>(result);
      },
      planDag: async (
        body: PlanDagRequest,
        handle?: string,
        signal?: AbortSignal,
      ): Promise<HybridExecutionPlan> => {
        const useHandle =
          microLabModule.getSnapshot() && typeof handle === "string" && handle.length > 0;
        const result = await this.transport.POST(PLATFORM_MICROLAB_REMOTE_ENGINE_PLAN_PATH, {
          body: body as never,
          ...(useHandle
            ? { params: { header: { "x-fullmag-microlab-session": handle } } }
            : {}),
          cache: "no-store",
          redirect: "error",
          signal,
        } as never);
        this.requireApiInstanceCurrent();
        return readOpenApiResult<HybridExecutionPlan>(result);
      },
      createRun: async (
        handle: string,
        body: CreateHybridRunRequest,
        signal?: AbortSignal,
      ): Promise<HybridRunDetail> => {
        this.requireMicroLabTarget();
        const result = await this.transport.POST(PLATFORM_MICROLAB_REMOTE_ENGINE_RUNS_PATH, {
          body: body as never,
          params: { header: { "x-fullmag-microlab-session": handle } },
          cache: "no-store",
          redirect: "error",
          signal,
        } as never);
        this.requireApiInstanceCurrent();
        return readOpenApiResult<HybridRunDetail>(result);
      },
      getRun: async (
        handle: string,
        runId: string,
        signal?: AbortSignal,
      ): Promise<HybridRunDetail> => {
        this.requireMicroLabTarget();
        const result = await this.transport.GET(
          PLATFORM_MICROLAB_REMOTE_ENGINE_RUN_DETAIL_PATH,
          {
            params: {
              path: { run_id: runId },
              header: { "x-fullmag-microlab-session": handle },
            },
            cache: "no-store",
            redirect: "error",
            signal,
          } as never,
        );
        this.requireApiInstanceCurrent();
        return readOpenApiResult<HybridRunDetail>(result);
      },
      controlRun: async (
        handle: string,
        runId: string,
        action: HybridRunControlAction,
        signal?: AbortSignal,
      ): Promise<HybridRunDetail> => {
        this.requireMicroLabTarget();
        const result = await this.transport.POST(
          PLATFORM_MICROLAB_REMOTE_ENGINE_RUN_CONTROL_PATH,
          {
            body: { action } as never,
            params: {
              path: { run_id: runId },
              header: { "x-fullmag-microlab-session": handle },
            },
            cache: "no-store",
            redirect: "error",
            signal,
          } as never,
        );
        this.requireApiInstanceCurrent();
        return readOpenApiResult<HybridRunDetail>(result);
      },
    },
  };

  private requireMicroLabTarget(cleanup = false): void {
    if (!cleanup && !microLabModule.getSnapshot()) {
      throw new ControlRoomApiError("MicroLab is disabled in Settings.", 403);
    }
    if (!this.microLab.available()) {
      throw new ControlRoomApiError("Open Fullmag locally to sign in to MicroLab.", 403);
    }
  }

  readonly platform = {
    computeNodes: (options?: RequestOptions) =>
      this.requestJson<ComputeNodesResource>(PLATFORM_COMPUTE_NODES_PATH, options),
    computeNodePolicy: (nodeId: string, options?: RequestOptions) =>
      this.requestJson<ComputeNodePolicyResource>(
        PLATFORM_COMPUTE_NODE_POLICY_PATH,
        options,
        { path: { node_id: nodeId } },
      ),
    updateComputeNodePolicy: (
      nodeId: string,
      input: ComputeNodePolicyUpdateRequest,
      options: ComputeNodePolicyWriteOptions,
    ) =>
      this.putJson<ComputeNodePolicyResource, ComputeNodePolicyUpdateRequest>(
        PLATFORM_COMPUTE_NODE_POLICY_PATH,
        input,
        { sessionScopeKey: options.sessionScopeKey, signal: options.signal },
        { path: { node_id: nodeId } },
        {
          ...(this.allowLocalAuthoringPin
            ? { [OPERATOR_TOKEN_HEADER]: options.operatorCapability }
            : {}),
          "If-Match": `"compute-node-policy:${nodeId}:${options.expectedRevision}"`,
        },
      ),
    computeExecutionPreview: (input: ComputePreviewRequest, options?: RequestOptions) =>
      this.postJson<ComputePreviewResource, ComputePreviewRequest>(PLATFORM_COMPUTE_PREVIEW_PATH, input, options),
    computeProfiles: (query: ExecutionProfileCatalogQuery = {}, options?: RequestOptions) =>
      this.requestJson<ExecutionProfileCatalogResource>(PLATFORM_COMPUTE_PROFILES_PATH, options, { query }),
    publishComputeProfile: (input: PublishExecutionProfileRequest, options: ComputeProfileWriteOptions) =>
      this.postJson<PublishExecutionProfileResource, PublishExecutionProfileRequest>(
        PLATFORM_COMPUTE_PROFILES_PATH,
        input,
        { sessionScopeKey: options.sessionScopeKey, signal: options.signal },
        undefined,
        this.allowLocalAuthoringPin
          ? { [OPERATOR_TOKEN_HEADER]: options.operatorCapability }
          : undefined,
      ),
    outputStorageDefaults: (options?: RequestOptions) =>
      this.requestJson<OutputStorageDefaultsResource>(PLATFORM_OUTPUT_STORAGE_PATH, options),
    saveOutputStorageDefaults: (input: OutputStorageDefaultsRequest, options?: RequestOptions) =>
      this.putJson<OutputStorageDefaultsResource, OutputStorageDefaultsRequest>(PLATFORM_OUTPUT_STORAGE_PATH, input, options),
    capabilities: (options?: RequestOptions) =>
      this.requestJson<PlatformCapabilitiesResource>(
        PLATFORM_CAPABILITIES_PATH,
        options,
      ),
    getPublicContext: (options?: RequestOptions) =>
      this.requestJson<PublicRuntimeContextResource>(
        PLATFORM_PUBLIC_CONTEXT_PATH,
        options,
      ),
    getRuntimeContext: (options?: RequestOptions) =>
      this.requestJson<RuntimeContextResource>(
        PLATFORM_RUNTIME_CONTEXT_PATH,
        options,
      ),
    dslSchema: async (options?: RequestOptions): Promise<DslSchemaResource> => {
      const cached = this.cachedDslSchema;
      const headers: Record<string, string> = {
        ...sessionScopeHeaders(options ?? {}),
        ...(cached?.etag ? { "If-None-Match": cached.etag } : {}),
      };
      const result = await this.transport.GET(
        this.rewritePath(PLATFORM_DSL_SCHEMA_PATH) as never,
        {
        cache: "no-store",
        headers,
        signal: options?.signal,
      } as never);
      this.requireApiInstanceCurrent();
      if (result.response?.status === 304 && cached) {
        return cached.data;
      }
      const data = readOpenApiResult<DslSchemaResource>(result);
      const etag = result.response?.headers.get("etag");
      if (etag) {
        this.cachedDslSchema = { etag, data };
      }
      return data;
    },
    gpus: (options?: RequestOptions) =>
      this.requestJson<PlatformGpuInventoryResource>(
        PLATFORM_GPUS_PATH,
        options,
      ),
    recommendGpu: (
      input: GpuRecommendationRequest,
      options?: RequestOptions,
    ) =>
      this.postJson<GpuRecommendationResource, GpuRecommendationRequest>(
        PLATFORM_GPUS_RECOMMEND_PATH,
        input,
        options,
      ),
    buildIdentity: (options?: RequestOptions) =>
      this.requestJson<unknown>(PLATFORM_OPENAPI_PATH, options).then(parseBuildIdentity),
    health: (options?: RequestOptions) =>
      this.requestJson<HealthResource>(PLATFORM_HEALTH_PATH, options),
    instances: (options?: RequestOptions) =>
      this.requestJson<InstanceDiscoveryResource>(PLATFORM_INSTANCES_PATH, options),
    runtimeService: (options?: RequestOptions) =>
      this.requestJson<RuntimeServiceStatusResource>(PLATFORM_RUNTIME_SERVICE_PATH, options),
  };

  readonly events = {
    communicationPolicy: (options?: RequestOptions) =>
      this.requestJson<RealtimeCommunicationPolicyResource>(
        SESSION_EVENTS_COMMUNICATION_POLICY_PATH,
        options,
      ),
    patchCommunicationPolicy: (
      patch: RealtimeCommunicationPolicyPatch,
      options?: RequestOptions,
    ) =>
      this.patchJson<
        RealtimeCommunicationPolicyResource,
        RealtimeCommunicationPolicyPatch
      >(SESSION_EVENTS_COMMUNICATION_POLICY_PATH, patch, options),
  };

  readonly commands = {
    detail: (commandId: string, options?: RequestOptions) =>
      this.requestJson<CommandDetailResource>(
        SIMULATION_COMMAND_DETAIL_PATH,
        options,
        { path: { command_id: commandId } },
      ),
    failure: (
      commandId: string,
      request: CommandFailureRequest,
      options?: RequestOptions,
    ) =>
      this.postJson<CommandDetailResource, CommandFailureRequest>(
        SIMULATION_COMMAND_FAILURE_PATH,
        request,
        options,
        { path: { command_id: commandId } },
      ),
    list: (options?: RequestOptions) =>
      this.requestJson<CommandQueueStatusResource>(
        SIMULATION_COMMANDS_PATH,
        options,
      ),
    submit: (command: StructuredCommandRequest, options?: RequestOptions) => {
      const compute = command.kind === "solve" || command.kind === "run" || command.kind === "relax";
      const mesh = command.kind === "mesh_build";
      const key = compute || mesh ? command.client_intent_id : undefined;
      // Preserve the exact request across an ambiguous acknowledgement. Mesh options
      // can contain nested size fields that the author may edit during the request.
      const pinned = mesh && key ? structuredClone(command) : command;
      const submit = () =>
        this.postJson<CommandResponse, StructuredCommandRequest>(
          SIMULATION_COMMANDS_PATH,
          pinned,
          // Applied scripts may realize the FEM mesh before acknowledgement.
          // Allow 1800 s plus staging, within the 1920.25 s dev proxy budget.
          compute && options?.timeoutMs === undefined && this.defaultTimeoutMs === undefined
            ? { ...options, timeoutMs: 1_900_000 }
            : options,
          undefined,
          key ? { "Idempotency-Key": key } : undefined,
        );
      if (!key) return submit();
      if (mesh) {
        return this.retryHeldStudyRetirement(submit, options, {
          maxRetries: 1,
          shouldRetry: (error) => error instanceof ControlRoomApiError &&
            [0, 408, 502, 503, 504].includes(error.status),
        });
      }
      return this.retryHeldStudyRetirement(submit, options);
    },
  };

  readonly analysis = {
    /** Analytic reference models with their declared assumptions (spec 32 §9). */
    references: {
      analyticModels: (options?: RequestOptions) =>
        this.requestJson<AnalyticReferenceModelCollectionResource>(
          ANALYSIS_ANALYTIC_REFERENCE_MODELS_PATH,
          options,
        ),
    },
    analyticalModels: {
      evaluate: (
        modelId: string,
        request: AnalyticalModelEvaluateRequest,
        options?: RequestOptions,
      ) =>
        this.postJson<AnalyticalModelEvaluateResult, AnalyticalModelEvaluateRequest>(
          ANALYSIS_ANALYTICAL_MODEL_EVALUATE_PATH,
          request,
          options,
          { path: { model_id: modelId } },
        ),
      fit: (
        modelId: string,
        request: AnalyticalModelFitRequest,
        options?: RequestOptions,
      ) =>
        this.postJson<AnalyticalModelFitResult, AnalyticalModelFitRequest>(
          ANALYSIS_ANALYTICAL_MODEL_FIT_PATH,
          request,
          options,
          { path: { model_id: modelId } },
        ),
      validate: (
        modelId: string,
        request: AnalyticalModelValidateRequest,
        options?: RequestOptions,
      ) =>
        this.postJson<AnalyticalModelValidateResult, AnalyticalModelValidateRequest>(
          ANALYSIS_ANALYTICAL_MODEL_VALIDATE_PATH,
          request,
          options,
          { path: { model_id: modelId } },
        ),
    },
    /** User-created Results nodes saved with the project (ADR 0054, spec 32 §8). */
    postprocessing: {
      fdmBloch: {
        submit: (request: FdmBlochRequest, options?: RequestOptions) =>
          this.postJson<FdmBlochJob, FdmBlochRequest>(ANALYSIS_FDM_BLOCH_JOBS_PATH, request, options),
        get: (jobId: string, options?: RequestOptions) =>
          this.requestJson<FdmBlochJob>(
            ANALYSIS_FDM_BLOCH_JOB_PATH, options, { path: { job_id: jobId } },
          ),
        cancel: (jobId: string, options?: RequestOptions) =>
          this.postJson<FdmBlochJob, undefined>(
            ANALYSIS_FDM_BLOCH_CANCEL_PATH, undefined, options, { path: { job_id: jobId } },
          ),
        mode: (jobId: string, sampleIndex: number, modeIndex: number, options?: BinaryRequestOptions) =>
          this.requestBinaryResource<DecodedFieldVector>(
            ANALYSIS_FDM_BLOCH_MODE_PATH, "field-vector", decodeFieldVector,
            // One FMVP v2 header plus six doubles per grid cell.
            { ...options, maxResponseBytes: Math.min(options?.maxResponseBytes ?? Infinity, 48 + 65536 * 6 * 8) },
            { job_id: jobId, sample_index: sampleIndex, mode_index: modeIndex },
          ),
      },
      definitions: {
        list: (options?: RequestOptions) =>
          this.requestJson<PostprocessingDefinitionCollectionResource>(
            ANALYSIS_POSTPROCESSING_DEFINITIONS_PATH,
            options,
          ),
        get: (definitionId: string, options?: RequestOptions) =>
          this.requestJson<PostprocessingDefinitionResource>(
            ANALYSIS_POSTPROCESSING_DEFINITION_PATH,
            options,
            { path: { definition_id: definitionId } },
          ),
        create: (request: PostprocessingDefinitionCreateRequest, options?: RequestOptions) =>
          this.postJson<PostprocessingDefinitionResource, PostprocessingDefinitionCreateRequest>(
            ANALYSIS_POSTPROCESSING_DEFINITIONS_PATH,
            request,
            options,
          ),
        patch: (
          definitionId: string,
          request: PostprocessingDefinitionPatchRequest,
          options?: RequestOptions,
        ) =>
          this.patchJson<PostprocessingDefinitionResource, PostprocessingDefinitionPatchRequest>(
            ANALYSIS_POSTPROCESSING_DEFINITION_PATH,
            request,
            options,
            { path: { definition_id: definitionId } },
          ),
        remove: (
          definitionId: string,
          request: PostprocessingDefinitionDeleteRequest,
          options?: RequestOptions,
        ) =>
          this.deleteJsonWithBody<
            PostprocessingDefinitionCollectionResource,
            PostprocessingDefinitionDeleteRequest
          >(ANALYSIS_POSTPROCESSING_DEFINITION_PATH, request, options, {
            path: { definition_id: definitionId },
          }),
      },
    },
    spinWave: {
      gamma: (options?: RequestOptions) =>
        this.requestJson<SpinWaveGammaResource>(
          ANALYSIS_SPIN_WAVE_GAMMA_V1_PATH,
          options,
        ),
      dynamicStructureFactor: (options?: RequestOptions) =>
        this.requestJson<DynamicStructureFactorResource>(
          ANALYSIS_DYNAMIC_STRUCTURE_FACTOR_V1_PATH,
          options,
        ),
    },
    mtj: {
      ivSweep: (stageId: string, options?: RequestOptions) =>
        this.requestJson<MtjIvSweepResource>(
          ANALYSIS_MTJ_IV_SWEEP_PATH,
          options,
          { path: { stage_id: stageId } },
        ),
      biasCurrentSweep: (stageId: string, options?: RequestOptions) =>
        this.requestJson<MtjBiasCurrentSweepResource>(
          ANALYSIS_MTJ_BIAS_CURRENT_SWEEP_PATH,
          options,
          { path: { stage_id: stageId } },
        ),
      rfFrequencySweep: (stageId: string, options?: RequestOptions) =>
        this.requestJson<MtjRfFrequencySweepResource>(
          ANALYSIS_MTJ_RF_FREQUENCY_SWEEP_PATH,
          options,
          { path: { stage_id: stageId } },
        ),
      spatialFftMetadata: (
        stageId: string,
        query: MtjSpatialFftQuery = {},
        options?: RequestOptions,
      ) =>
        this.requestJson<MtjSpatialFftMetadataResource>(
          ANALYSIS_MTJ_SPATIAL_FFT_PATH,
          options,
          {
            path: { stage_id: stageId },
            query: mtjSpatialFftQueryParams(query),
          },
        ),
      spatialFftField: (
        stageId: string,
        query: MtjSpatialFftQuery = {},
        options?: BinaryRequestOptions,
      ) =>
        this.requestBinaryResource<DecodedSpatialFftField>(
          ANALYSIS_MTJ_SPATIAL_FFT_FIELD_PATH,
          "field-vector",
          (buffer) => decodeSpatialFftAmplitudePhase(decodeFieldVector(buffer)),
          options,
          { stage_id: stageId },
          mtjSpatialFftQueryParams(query),
        ),
    },
    parametricCubes: {
      manifest: (datasetId: string, options?: RequestOptions) =>
        this.requestJson<ParametricCubeManifestResource>(
          ANALYSIS_PARAMETRIC_CUBE_MANIFEST_PATH,
          options,
          { path: { dataset_id: datasetId } },
        ),
      tensor: (datasetId: string, options?: BinaryRequestOptions) =>
        this.requestBinaryResource<DecodedParametricCube>(
          ANALYSIS_PARAMETRIC_CUBE_TENSOR_PATH,
          "raw-bytes",
          decodeParametricCubeFmpc01,
          options,
          { dataset_id: datasetId },
        ),
      modeField: (
        datasetId: string,
        query: ParametricModeFieldQuery,
        options?: BinaryRequestOptions,
      ) =>
        this.requestBinaryResource<DecodedFieldVector, ParametricCubeModeFieldMetadata>(
          ANALYSIS_PARAMETRIC_CUBE_MODE_FIELD_PATH,
          "field-vector",
          decodeFieldVector,
          options,
          { dataset_id: datasetId },
          parametricModeFieldQueryParams(query),
          (response) => ({
            topologyHash: response.headers.get("x-fullmag-mesh-topology-hash"),
          }),
        ),
      runManifest: (
        runScope: ParametricCubeRunScope,
        datasetId: string,
        options?: RequestOptions,
      ) =>
        this.requestJson<ParametricCubeManifestResource>(
          ANALYSIS_RUN_PARAMETRIC_CUBE_MANIFEST_PATH,
          options,
          {
            path: { run_id: runScope.runId, dataset_id: datasetId },
            query: parametricRunScopeQueryParams(runScope),
          },
        ),
      runTensor: (
        runScope: ParametricCubeRunScope,
        datasetId: string,
        options?: BinaryRequestOptions,
      ) =>
        this.requestBinaryResource<DecodedParametricCube>(
          ANALYSIS_RUN_PARAMETRIC_CUBE_TENSOR_PATH,
          "raw-bytes",
          decodeParametricCubeFmpc01,
          options,
          { run_id: runScope.runId, dataset_id: datasetId },
          parametricRunScopeQueryParams(runScope),
        ),
      runModeField: (
        runScope: ParametricCubeRunScope,
        datasetId: string,
        query: ParametricModeFieldQuery,
        options?: BinaryRequestOptions,
      ) =>
        this.requestBinaryResource<DecodedFieldVector, ParametricCubeModeFieldMetadata>(
          ANALYSIS_RUN_PARAMETRIC_CUBE_MODE_FIELD_PATH,
          "field-vector",
          decodeFieldVector,
          options,
          { run_id: runScope.runId, dataset_id: datasetId },
          {
            ...parametricRunScopeQueryParams(runScope),
            ...parametricModeFieldQueryParams(query),
          },
          (response) => ({
            topologyHash: response.headers.get("x-fullmag-mesh-topology-hash"),
          }),
        ),
    },
    results: {
      datasets: (
        runId: string,
        query: AnalysisResultPageQuery = {},
        options?: RequestOptions,
      ) =>
        this.requestJson<AnalysisResultDatasetCatalogResource>(
          ANALYSIS_RESULT_DATASETS_PATH,
          options,
          { path: { run_id: runId }, query },
        ),
      dataset: (
        runId: string,
        datasetId: string,
        options?: RequestOptions,
      ) =>
        this.requestJson<AnalysisResultDatasetManifestResource>(
          ANALYSIS_RESULT_DATASET_PATH,
          options,
          { path: { run_id: runId, dataset_id: datasetId } },
        ),
      axisValues: (
        runId: string,
        datasetId: string,
        axisId: string,
        query: AnalysisResultPageQuery = {},
        options?: RequestOptions,
      ) =>
        this.requestJson<AnalysisResultAxisValuesResource>(
          ANALYSIS_RESULT_AXIS_VALUES_PATH,
          options,
          {
            path: { run_id: runId, dataset_id: datasetId, axis_id: axisId },
            query,
          },
        ),
      samples: (
        runId: string,
        datasetId: string,
        query: AnalysisResultPageQuery = {},
        options?: RequestOptions,
      ) =>
        this.requestJson<AnalysisResultSamplePageResource>(
          ANALYSIS_RESULT_SAMPLES_PATH,
          options,
          { path: { run_id: runId, dataset_id: datasetId }, query },
        ),
      items: (
        runId: string,
        datasetId: string,
        query: AnalysisResultPageQuery = {},
        options?: RequestOptions,
      ) =>
        this.requestJson<AnalysisResultItemPageResource>(
          ANALYSIS_RESULT_ITEMS_PATH,
          options,
          { path: { run_id: runId, dataset_id: datasetId }, query },
        ),
      item: (
        runId: string,
        datasetId: string,
        itemId: string,
        options?: RequestOptions,
      ) =>
        this.requestJson<AnalysisResultSpectralItemSummary>(
          ANALYSIS_RESULT_ITEM_PATH,
          options,
          { path: { run_id: runId, dataset_id: datasetId, item_id: itemId } },
        ),
      branches: (
        runId: string,
        datasetId: string,
        query: AnalysisResultPageQuery = {},
        options?: RequestOptions,
      ) =>
        this.requestJson<AnalysisResultBranchPageResource>(
          ANALYSIS_RESULT_BRANCHES_PATH,
          options,
          { path: { run_id: runId, dataset_id: datasetId }, query },
        ),
      branch: (
        runId: string,
        datasetId: string,
        branchId: string,
        options?: RequestOptions,
      ) =>
        this.requestJson<AnalysisResultBranchResource>(
          ANALYSIS_RESULT_BRANCH_PATH,
          options,
          {
            path: {
              branch_id: branchId,
              dataset_id: datasetId,
              run_id: runId,
            },
          },
        ),
      branchPoints: (
        runId: string,
        datasetId: string,
        branchId: string,
        query: AnalysisResultPageQuery = {},
        options?: RequestOptions,
      ) =>
        this.requestJson<AnalysisResultBranchPointPageResource>(
          ANALYSIS_RESULT_BRANCH_POINTS_PATH,
          options,
          {
            path: {
              branch_id: branchId,
              dataset_id: datasetId,
              run_id: runId,
            },
            query,
          },
        ),
      relations: (
        runId: string,
        datasetId: string,
        query: AnalysisResultPageQuery = {},
        options?: RequestOptions,
      ) =>
        this.requestJson<AnalysisResultRelationPageResource>(
          ANALYSIS_RESULT_RELATIONS_PATH,
          options,
          { path: { run_id: runId, dataset_id: datasetId }, query },
        ),
      relation: (
        runId: string,
        datasetId: string,
        relationId: string,
        options?: RequestOptions,
      ) =>
        this.requestJson<AnalysisResultRelationResource>(
          ANALYSIS_RESULT_RELATION_PATH,
          options,
          {
            path: {
              dataset_id: datasetId,
              relation_id: relationId,
              run_id: runId,
            },
          },
        ),
      projection: (
        runId: string,
        datasetId: string,
        projectionId: string,
        options?: RequestOptions,
      ) =>
        this.requestJson<AnalysisResultProjectionResource>(
          ANALYSIS_RESULT_PROJECTION_PATH,
          options,
          {
            path: {
              run_id: runId,
              dataset_id: datasetId,
              projection_id: projectionId,
            },
          },
        ),
    },
    eigen: {
      eigenBranchesV2: (options?: RequestOptions) =>
        this.requestJson<FrequencyDomainJsonArtifactResource>(
          ANALYSIS_FREQUENCY_DOMAIN_EIGEN_BRANCHES_V2_PATH,
          options,
        ),
      eigenDiagnosticsV2: (options?: RequestOptions) =>
        this.requestJson<FrequencyDomainJsonArtifactResource>(
          ANALYSIS_FREQUENCY_DOMAIN_EIGEN_DIAGNOSTICS_V2_PATH,
          options,
        ),
      eigenSolverDiagnosticsV1: (options?: RequestOptions) =>
        this.requestJson<FrequencyDomainJsonArtifactResource>(
          ANALYSIS_FREQUENCY_DOMAIN_EIGEN_SOLVER_DIAGNOSTICS_V1_PATH,
          options,
        ),
      eigenDispersion: (options?: RequestOptions) =>
        this.requestJson<FrequencyDomainTextArtifactResource>(
          ANALYSIS_FREQUENCY_DOMAIN_EIGEN_DISPERSION_PATH,
          options,
        ),
      eigenModeFieldMeta: (
        sampleIndex: number,
        modeIndex: number,
        options?: RequestOptions,
      ) =>
        this.requestJson<FrequencyDomainFieldResource>(
          ANALYSIS_FREQUENCY_DOMAIN_EIGEN_MODE_FIELD_META_PATH,
          options,
          {
            path: {
              sample_index: sampleIndex,
              mode_index: modeIndex,
            },
          },
        ),
      eigenSpectrumV2: (options?: RequestOptions) =>
        this.requestJson<FrequencyDomainJsonArtifactResource>(
          ANALYSIS_FREQUENCY_DOMAIN_EIGEN_SPECTRUM_V2_PATH,
          options,
        ),
      eigenSpectrumV3: (options?: RequestOptions) =>
        this.requestJson<FrequencyDomainJsonArtifactResource>(
          ANALYSIS_FREQUENCY_DOMAIN_EIGEN_SPECTRUM_V3_PATH,
          options,
        ),
      fourierQuery: (
        runId: string | null,
        query: {
          kx: number; ky: number; kz: number; component: string;
          generation_id?: string; folder_path?: string; project_id?: string;
          f_min_hz?: number; f_max_hz?: number;
        },
        options?: RequestOptions,
      ) => this.requestJson<components["schemas"]["EigenFourierKQueryResponse"]>(
        runId ? RUN_EIGEN_FOURIER_QUERY_PATH : SESSION_EIGEN_FOURIER_QUERY_PATH,
        options,
        runId ? { path: { run_id: runId }, query } : { query },
      ),
      eigenFourierSpectrumV1: (options?: RequestOptions) =>
        this.requestJson<FrequencyDomainJsonArtifactResource>(
          ANALYSIS_FREQUENCY_DOMAIN_EIGEN_FOURIER_SPECTRUM_V1_PATH,
          options,
        ),
      eigenFourierSpectrumV2: (options?: RequestOptions) =>
        this.requestJson<FrequencyDomainJsonArtifactResource>(
          ANALYSIS_FREQUENCY_DOMAIN_EIGEN_FOURIER_SPECTRUM_V2_PATH,
          options,
        ),
    },
    frequencyDomain: {
      eigenBranchesV2: (options?: RequestOptions) =>
        this.analysis.eigen.eigenBranchesV2(options),
      eigenDiagnosticsV2: (options?: RequestOptions) =>
        this.analysis.eigen.eigenDiagnosticsV2(options),
      eigenSolverDiagnosticsV1: (options?: RequestOptions) =>
        this.analysis.eigen.eigenSolverDiagnosticsV1(options),
      eigenDispersion: (options?: RequestOptions) =>
        this.analysis.eigen.eigenDispersion(options),
      eigenMode: (
        sampleIndex: number,
        modeIndex: number,
        options?: RequestOptions,
      ) =>
        this.requestJson<FrequencyDomainJsonArtifactResource>(
          ANALYSIS_FREQUENCY_DOMAIN_EIGEN_MODE_PATH,
          options,
          {
            path: {
              sample_index: sampleIndex,
              mode_index: modeIndex,
            },
          },
        ),
      eigenModeFieldMeta: (
        sampleIndex: number,
        modeIndex: number,
        options?: RequestOptions,
      ) => this.analysis.eigen.eigenModeFieldMeta(sampleIndex, modeIndex, options),
      eigenSpectrumV2: (options?: RequestOptions) =>
        this.analysis.eigen.eigenSpectrumV2(options),
      eigenSpectrumV3: (options?: RequestOptions) =>
        this.analysis.eigen.eigenSpectrumV3(options),
      eigenFourierSpectrumV1: (options?: RequestOptions) =>
        this.analysis.eigen.eigenFourierSpectrumV1(options),
      eigenFourierSpectrumV2: (options?: RequestOptions) =>
        this.analysis.eigen.eigenFourierSpectrumV2(options),
      eigenFieldSweep: (options?: RequestOptions) =>
        this.requestJson<FrequencyDomainJsonArtifactResource>(
          ANALYSIS_FREQUENCY_DOMAIN_EIGEN_FIELD_SWEEP_PATH,
          options,
        ),
      fmrKittelFit: (options?: RequestOptions) =>
        this.requestJson<FrequencyDomainJsonArtifactResource>(
          ANALYSIS_FREQUENCY_DOMAIN_FMR_KITTEL_FIT_PATH,
          options,
        ),
      fmrPeaks: (options?: RequestOptions) =>
        this.requestJson<FrequencyDomainJsonArtifactResource>(
          ANALYSIS_FREQUENCY_DOMAIN_FMR_PEAKS_PATH,
          options,
        ),
      fmrResonanceFits: (options?: RequestOptions) =>
        this.requestJson<FrequencyDomainJsonArtifactResource>(
          ANALYSIS_FREQUENCY_DOMAIN_FMR_RESONANCE_FITS_PATH,
          options,
        ),
      manifestV1: (options?: RequestOptions) =>
        this.requestJson<FrequencyDomainManifestResource>(
          ANALYSIS_FREQUENCY_DOMAIN_MANIFEST_V1_PATH,
          options,
        ),
      responseDiagnosticsV1: (options?: RequestOptions) =>
        this.requestJson<FrequencyDomainJsonArtifactResource>(
          ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_DIAGNOSTICS_V1_PATH,
          options,
        ),
      responseFieldMeta: (frequencyIndex: number, options?: RequestOptions) =>
        this.requestJson<FrequencyDomainFieldResource>(
          ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_FIELD_META_PATH,
          options,
          { path: { frequency_index: frequencyIndex } },
        ),
      responseFrequencyPoint: (
        frequencyIndex: number,
        options?: RequestOptions,
      ) =>
        this.requestJson<FrequencyDomainJsonArtifactResource>(
          ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_FREQUENCY_POINT_PATH,
          options,
          { path: { frequency_index: frequencyIndex } },
        ),
      responseMagneticSweep: (options?: RequestOptions) =>
        this.requestJson<FrequencyDomainJsonArtifactResource>(
          ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_MAGNETIC_SWEEP_PATH,
          options,
        ),
      responseCancelRequestedV1: (options?: RequestOptions) =>
        this.requestJson<FrequencyDomainSweepProgressResource>(
          ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_CANCEL_REQUESTED_V1_PATH,
          options,
        ),
      responseProgressV1: (options?: RequestOptions) =>
        this.requestJson<FrequencyDomainSweepProgressResource>(
          ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_PROGRESS_V1_PATH,
          options,
        ),
    },
    frequencyResponse: {
      fieldMeta: (frequencyIndex: number, options?: RequestOptions) =>
        this.analysis.frequencyDomain.responseFieldMeta(frequencyIndex, options),
      frequencyPoint: (frequencyIndex: number, options?: RequestOptions) =>
        this.analysis.frequencyDomain.responseFrequencyPoint(
          frequencyIndex,
          options,
        ),
      magneticSweepV1: (options?: RequestOptions) =>
        this.requestJson<MagneticResponseSweepResource>(
          ANALYSIS_FREQUENCY_RESPONSE_MAGNETIC_SWEEP_V1_PATH,
          options,
        ),
      magneticSweepV2: (options?: RequestOptions) =>
        this.analysis.frequencyDomain.responseMagneticSweep(options),
    },
    extensions: {
      mfmLiftScan: (
        request: MfmLiftScanRequest,
        options?: RequestOptions,
      ) =>
        this.postJson<MfmLiftScanResource, MfmLiftScanRequest>(
          ANALYSIS_MFM_LIFT_SCAN_PATH,
          request,
          options,
        ),
      savedMfmLiftScan: (
        runId: string,
        scanId: string,
        query: { readonly folder_path?: string; readonly project_id?: string } = {},
        options?: RequestOptions,
      ) =>
        this.requestJson<MfmLiftScanResource>(
          ANALYSIS_RUN_MFM_LIFT_SCAN_PATH,
          options,
          {
            path: { run_id: runId, scan_id: scanId },
            query,
          },
        ),
      objects: {
        topologicalCharge: (
          objectId: string,
          query: TopologicalChargeQuery = {},
          options?: RequestOptions,
        ) =>
          this.requestJson<TopologicalChargeResource>(
            ANALYSIS_OBJECT_TOPOLOGICAL_CHARGE_PATH,
            options,
            {
              path: { object_id: objectId },
              query: topologicalChargeQueryParams(query),
            },
          ),
      },
    },
    textures: {
      liveStatus: async (options?: RequestOptions) =>
        normalizeLiveTextureStatusWire(
          await this.requestJson<unknown>(
            SESSION_TEXTURES_STATUS_PATH,
            options,
          ),
        ),
      createSubscription: async (
        request: TextureLiveSubscriptionRequestV2,
        options?: RequestOptions,
      ) => {
        const wireBody = {
          ...(request.storage_policy != null ? { storage_policy: request.storage_policy } : {}),
          ...(request.monitor_id != null ? { monitor_id: request.monitor_id } : {}),
          ...(request.stage_id != null ? { stage_id: request.stage_id } : {}),
          ...(request.config ? {config:request.config} : {}),
          object_id: request.object_id ?? "default",
          support: request.support ?? {
            plane: request.plane ?? "xy",
            slice_mode: request.slice_coordinate_m != null ? "coordinate" : "midplane",
            slice_coordinate_m: request.slice_coordinate_m ?? null,
          },
          ...(request.texture_family ? { texture_family: request.texture_family } : {}),
          ...(request.analysis_device ? { analysis_device: request.analysis_device } : {}),
        };
        const raw = await this.postJson<Record<string, unknown>, Record<string, unknown>>(
          SESSION_TEXTURES_SUBSCRIPTIONS_PATH,
          wireBody,
          options,
          undefined,
          { "x-idempotency-key": safeRandomUuid() },
        );
        return {
          subscription_id: String(raw.subscription_id ?? ""),
          monitor_id: String(raw.monitor_id ?? ""),
          revision: Number(raw.revision ?? raw.resource_revision ?? 0),
          ...(typeof raw.created_at_iso === "string" ? { created_at_iso: raw.created_at_iso } : {}),
        } satisfies TextureLiveSubscriptionResourceV2;
      },
      deleteSubscription: async (
        subscriptionId: string,
        options?: RequestOptions,
      ) => {
        const raw = await this.deleteJson<Record<string, unknown>>(
          SESSION_TEXTURES_SUBSCRIPTION_PATH,
          options,
          { path: { subscription_id: subscriptionId } },
        );
        return {
          deleted: Boolean(raw.deleted ?? raw.released ?? true),
        };
      },
      liveFrame: async (
        monitorId: string,
        frameId: string,
        options?: RequestOptions,
      ) =>
        normalizeLiveTextureFrameWire(
          await this.requestJson<unknown>(
            SESSION_TEXTURES_FRAME_PATH,
            options,
            { path: { monitor_id: monitorId, frame_id: frameId } },
          ),
        ),
      submitJob: (
        request: TextureAnalysisJobRequestV2,
        options?: RequestOptions,
      ) =>
        this.postJson<TextureAnalysisJobAcceptedV2, Record<string, unknown>>(
          ANALYSIS_TEXTURES_JOBS_PATH,
          normalizeTextureJobRequestWire(request),
          options,
          undefined,
          { "x-idempotency-key": safeRandomUuid() },
        ),
      getJob: (jobId: string, options?: RequestOptions) =>
        this.requestJson<TextureAnalysisJobStatusResourceV2>(
          ANALYSIS_TEXTURES_JOB_PATH,
          options,
          { path: { job_id: jobId } },
        ),
      cancelJob: (jobId: string, options?: RequestOptions) =>
        this.postJson<TextureAnalysisJobStatusResourceV2, Record<string, never>>(
          ANALYSIS_TEXTURES_JOB_CANCEL_PATH,
          {},
          options,
          { path: { job_id: jobId } },
        ),
      result: async (resultId: string, options?: RequestOptions) =>
        normalizeTextureResultManifestWire(
          await this.requestJson<unknown>(
            ANALYSIS_TEXTURES_RESULT_PATH,
            options,
            { path: { result_id: resultId } },
          ),
        ),
      tracks: async (
        resultId: string,
        query: TextureTrackPageQueryV2 = {},
        options?: RequestOptions,
      ) =>
        normalizeTextureTracksPageWire(
          await this.requestJson<unknown>(
            ANALYSIS_TEXTURES_RESULT_TRACKS_PATH,
            options,
            { path: { result_id: resultId }, query: { ...query, ...(query.cursor ? { offset: Number(query.cursor), cursor: undefined } : {}) } },
          ),
        ),
      events: async (
        resultId: string,
        query: { readonly limit?: number; readonly cursor?: string; readonly offset?: number } = {},
        options?: RequestOptions,
      ) =>
        normalizeTextureEventsPageWire(
          await this.requestJson<unknown>(
            ANALYSIS_TEXTURES_RESULT_EVENTS_PATH,
            options,
            { path: { result_id: resultId }, query: { ...query, ...(query.cursor ? { offset: Number(query.cursor), cursor: undefined } : {}) } },
          ),
        ),
      block: (
        resultId: string,
        blockId: string,
        options?: BinaryRequestOptions,
      ) =>
        this.requestBinaryResource<DecodedTextureBlockPayload>(
          ANALYSIS_TEXTURES_RESULT_BLOCK_PATH,
          "raw-bytes",
          decodeTextureBinaryBlock,
          options,
          { result_id: resultId, block_id: blockId },
        ),
      classifyModes: (
        request: TopologicalModeClassificationRequestV2,
        options?: RequestOptions,
      ) =>
        this.postJson<TextureAnalysisJobAcceptedV2, Record<string, unknown>>(
          ANALYSIS_TEXTURES_JOBS_PATH,
          normalizeTextureJobRequestWire({
            operation: "classify_modes",
            run_id: request.run_id ?? null,
            stage_id: request.stage_id ?? null,
            dataset_id: request.dataset_id ?? null,
            folder_path: request.folder_path ?? null,
            trajectory_path: request.trajectory_path ?? null,
            phasor_convention: request.phasor_convention ?? null,
            parameters: { ...request },
          }),
          options,
          undefined,
          { "x-idempotency-key": safeRandomUuid() },
        ),
      fitThiele: (
        request: ThieleTrajectoryFitRequestV2,
        options?: RequestOptions,
      ) =>
        this.postJson<TextureAnalysisJobAcceptedV2, Record<string, unknown>>(
          ANALYSIS_TEXTURES_JOBS_PATH,
          normalizeTextureJobRequestWire({
            operation: "thiele_fit",
            parameters: { ...request },
          }),
          options,
          undefined,
          { "x-idempotency-key": safeRandomUuid() },
        ),
      computeBicoherence: (
        request: ThreeMagnonBicoherenceRequestV2,
        options?: RequestOptions,
      ) =>
        this.postJson<TextureAnalysisJobAcceptedV2, Record<string, unknown>>(
          ANALYSIS_TEXTURES_JOBS_PATH,
          normalizeTextureJobRequestWire({
            operation: "bicoherence_3ms",
            parameters: { ...request },
          }),
          options,
          undefined,
          { "x-idempotency-key": safeRandomUuid() },
        ),
    },
    reports: {
      exportPptx: (
        request: TopologicalPptxExportRequestV2,
        options?: RequestOptions,
      ) =>
        this.postJson<TopologicalPptxExportReceiptV2, Record<string, unknown>>(
          ANALYSIS_REPORTS_PPTX_PATH,
          normalizePptxExportRequestWire(request),
          options,
          undefined,
          { "x-idempotency-key": safeRandomUuid() },
        ),
      fetchPptx: (reportId: string, options?: RequestOptions) =>
        this.fetchAuthenticatedBlob(ANALYSIS_REPORT_PPTX_DOWNLOAD_PATH, {
          ...options,
          pathParams: { report_id: reportId },
        }),
      downloadPptx: (
        reportId: string,
        fallbackFileName = "fullmag-magnetic-textures-report.pptx",
        options?: RequestOptions,
      ) =>
        this.downloadBinaryToDevice(ANALYSIS_REPORT_PPTX_DOWNLOAD_PATH, {
          ...options,
          fallbackFileName,
          pathParams: { report_id: reportId },
        }),
    },
    hysteresis: {
      points: (stageId: string, options?: RequestOptions) =>
        this.requestJson<HysteresisPointsResource>(
          ANALYSIS_HYSTERESIS_POINTS_PATH,
          options,
          { path: { stage_id: stageId } },
        ),
      metrics: (stageId: string, options?: RequestOptions) =>
        this.requestJson<HysteresisMetricsResource>(
          ANALYSIS_HYSTERESIS_METRICS_PATH,
          options,
          { path: { stage_id: stageId } },
        ),
      saturation: (stageId: string, options?: RequestOptions) =>
        this.requestJson<HysteresisSaturationResource>(
          ANALYSIS_HYSTERESIS_SATURATION_PATH,
          options,
          { path: { stage_id: stageId } },
        ),
      adaptiveRefinement: (stageId: string, options?: RequestOptions) =>
        this.requestJson<HysteresisAdaptiveRefinementResource>(
          ANALYSIS_HYSTERESIS_ADAPTIVE_REFINEMENT_PATH,
          options,
          { path: { stage_id: stageId } },
        ),
      branches: (stageId: string, options?: RequestOptions) =>
        this.requestJson<HysteresisBranchesResource>(
          ANALYSIS_HYSTERESIS_BRANCHES_PATH,
          options,
          { path: { stage_id: stageId } },
        ),
      bookmarks: (stageId: string, options?: RequestOptions) =>
        this.requestJson<HysteresisBookmarksResource>(
          ANALYSIS_HYSTERESIS_BOOKMARKS_PATH,
          options,
          { path: { stage_id: stageId } },
        ),
      bookmarkPoint: (
        stageId: string,
        bookmark: HysteresisBookmarkPointRequest,
        options?: RequestOptions,
      ) =>
        this.postJson<HysteresisBookmarksResource, HysteresisBookmarkPointRequest>(
          ANALYSIS_HYSTERESIS_BOOKMARKS_PATH,
          bookmark,
          options,
          { path: { stage_id: stageId } },
        ),
      family: (stageId: string, options?: RequestOptions) =>
        this.requestJson<HysteresisAngularFamilyResource>(
          ANALYSIS_HYSTERESIS_FAMILY_PATH,
          options,
          { path: { stage_id: stageId } },
        ),
      familyVariantPoints: (
        stageId: string,
        variantId: string,
        options?: RequestOptions,
      ) =>
        this.requestJson<HysteresisPointSchema[]>(
          ANALYSIS_HYSTERESIS_FAMILY_VARIANT_POINTS_PATH,
          options,
          { path: { stage_id: stageId, variant_id: variantId } },
        ),
      minorLoops: (stageId: string, options?: RequestOptions) =>
        this.requestJson<HysteresisMinorLoopsResource>(
          ANALYSIS_HYSTERESIS_MINOR_LOOPS_PATH,
          options,
          { path: { stage_id: stageId } },
        ),
      reversalFields: (stageId: string, options?: RequestOptions) =>
        this.requestJson<HysteresisReversalFieldsResource>(
          ANALYSIS_HYSTERESIS_REVERSAL_FIELDS_PATH,
          options,
          { path: { stage_id: stageId } },
        ),
      point: (stageId: string, pointId: number, options?: RequestOptions) =>
        this.requestJson<HysteresisPointSchema>(
          ANALYSIS_HYSTERESIS_POINT_PATH,
          options,
          { path: { stage_id: stageId, point_id: pointId } },
        ),
      stageSettleTrace: (stageId: string, options?: RequestOptions) =>
        this.requestJson<HysteresisSettleTraceResource>(
          ANALYSIS_HYSTERESIS_STAGE_SETTLE_TRACE_PATH,
          options,
          { path: { stage_id: stageId } },
        ),
      settleTrace: (stageId: string, pointId: number, options?: RequestOptions) =>
        this.requestJson<HysteresisSettleTraceEntrySchema[]>(
          ANALYSIS_HYSTERESIS_SETTLE_TRACE_PATH,
          options,
          { path: { stage_id: stageId, point_id: pointId } },
        ),
      supervisorLog: (stageId: string, options?: RequestOptions) =>
        this.requestJson<HysteresisSupervisorLogResource>(
          ANALYSIS_HYSTERESIS_SUPERVISOR_LOG_PATH,
          options,
          { path: { stage_id: stageId } },
        ),
      launchSupervisorComparisonVariant: (
        stageId: string,
        request: HysteresisSupervisorComparisonVariantRequest,
        options?: RequestOptions,
      ) =>
        this.postJson<
          HysteresisSupervisorComparisonVariantResponse,
          HysteresisSupervisorComparisonVariantRequest
        >(
          ANALYSIS_HYSTERESIS_SUPERVISOR_COMPARISON_VARIANT_PATH,
          request,
          options,
          { path: { stage_id: stageId } },
        ),
    },
  };

  readonly data = {
    antenna: {
      fieldSolution: (solutionId: string, options?: RequestOptions) =>
        this.requestJson<AntennaFieldSolutionResource>(
          DATA_ANTENNA_FIELD_SOLUTION_PATH,
          options,
          { path: { solution_id: solutionId } },
        ),
      fieldSolutionPayload: (
        solutionId: string,
        payloadKind: AntennaFieldPayloadKind,
        portModeId?: string,
        options?: BinaryRequestOptions,
      ) =>
        this.requestBinaryBytes(
          DATA_ANTENNA_FIELD_SOLUTION_PAYLOAD_PATH,
          options,
          { solution_id: solutionId, payload_kind: payloadKind },
          portModeId ? { port_mode_id: portModeId } : undefined,
        ),
      stageOutputCatalog: (stageId: string, options?: RequestOptions) =>
        this.requestJson<AntennaStageOutputCatalogResource>(
          DATA_ANTENNA_STAGE_OUTPUT_CATALOG_PATH,
          options,
          { path: { stage_id: stageId } },
        ),
      externalLeadInspection: (stageId: string, options?: RequestOptions) =>
        this.requestJson<AntennaExternalLeadInspectionResource>(
          DATA_ANTENNA_EXTERNAL_LEAD_INSPECTION_PATH,
          options,
          { path: { stage_id: stageId } },
        ),
      externalLeadInspectionDisplay: (
        stageId: string,
        contentDigest: string,
        options?: RequestOptions,
      ) =>
        this.requestJson<AntennaInspectionDisplayResource>(
          DATA_ANTENNA_EXTERNAL_LEAD_INSPECTION_DISPLAY_PATH,
          options,
          { path: { stage_id: stageId }, query: { content_digest: contentDigest } },
        ),
      externalLeadInspectionPayload: (
        stageId: string,
        payloadKind: AntennaInspectionPayloadKind,
        contentDigest: string,
        options?: BinaryRequestOptions,
      ) =>
        this.requestBinaryBytes(
          DATA_ANTENNA_EXTERNAL_LEAD_INSPECTION_PAYLOAD_PATH,
          {
            ...options,
            maxResponseBytes: Math.min(
              options?.maxResponseBytes ?? MAX_ANTENNA_INSPECTION_BYTES,
              MAX_ANTENNA_INSPECTION_BYTES,
            ),
          },
          { stage_id: stageId, payload_kind: payloadKind },
          { content_digest: contentDigest },
        ),
      sourceSpectrum: (outputId: string, options?: RequestOptions) =>
        this.requestJson<AntennaSourceSpectrumResource>(
          DATA_ANTENNA_SOURCE_SPECTRUM_PATH,
          options,
          { path: { output_id: outputId } },
        ),
      sourceSpectrumPayload: (
        outputId: string,
        payloadKind: AntennaSpectrumPayloadKind,
        options?: BinaryRequestOptions,
      ) =>
        this.requestBinaryBytes(
          DATA_ANTENNA_SOURCE_SPECTRUM_PAYLOAD_PATH,
          options,
          { output_id: outputId, payload_kind: payloadKind },
        ),
    },
    artifacts: {
      list: (options?: RequestOptions) =>
        this.requestJson<ArtifactResource[]>(DATA_ARTIFACTS_PATH, options),
      bytes: (artifactRef: string, options?: BinaryRequestOptions) =>
        this.requestBinaryBytes(
          DATA_ARTIFACT_PATH,
          options,
          { artifact_id: artifactRef },
        ),
      contentBlob: (path: string, options?: RequestOptions) =>
        this.fetchAuthenticatedBlob(DATA_ARTIFACT_CONTENT_PATH, {
          ...options,
          query: { path },
        }),
      downloadContent: (path: string, options?: BinaryDownloadOptions) =>
        this.downloadBinaryToDevice(DATA_ARTIFACT_CONTENT_PATH, {
          ...options,
          fallbackFileName: options?.fallbackFileName ?? path.split(/[\\/]/).pop(),
          query: { path },
        }),
    },
    domain: {
      meta: (options?: RequestOptions) =>
        this.requestJson<DomainMetaResource>(DATA_DOMAIN_META_PATH, options),
      fdmMultilayerLayout: (options?: RequestOptions) =>
        this.requestJson<FdmMultilayerLayoutResource>(
          DATA_DOMAIN_FDM_MULTILAYER_LAYOUT_PATH,
          options,
        ),
      fdmMultilayerLayerActiveMaskBytes: (
        layerId: string,
        options?: BinaryRequestOptions,
      ) =>
        this.requestBinaryBytes(
          DATA_DOMAIN_FDM_MULTILAYER_LAYER_ACTIVE_MASK_PATH,
          options,
          { layer_id: layerId },
        ),
      fdmMultilayerLayerRegionMemberships: (
        layerId: string,
        options?: RequestOptions,
      ) =>
        this.requestJson<FdmNativeLayerRegionMembershipResource>(
          DATA_DOMAIN_FDM_MULTILAYER_LAYER_REGION_MEMBERSHIPS_PATH,
          options,
          { path: { layer_id: layerId } },
        ),
      fdmMultilayerLayerRegionMembershipBytes: (
        layerId: string,
        options?: BinaryRequestOptions,
      ) =>
        this.requestBinaryBytes(
          DATA_DOMAIN_FDM_MULTILAYER_LAYER_REGION_MEMBERSHIP_PATH,
          options,
          { layer_id: layerId },
        ),
      topology: (options?: BinaryRequestOptions, query?: ArtifactCarrierGeometryQuery) =>
        this.requestTopology(DATA_DOMAIN_TOPOLOGY_PATH, options, undefined, query ? {
          carrier_id: query.carrier_id, stage_id: query.stage_id, expected_carrier_revision: query.expected_carrier_revision,
        } : undefined),
      topologyBytes: (options?: BinaryRequestOptions) =>
        this.requestBinaryBytes(DATA_DOMAIN_TOPOLOGY_PATH, options),
      topologyChunked: (options?: BinaryRequestOptions) =>
        this.requestTopologyChunked(DATA_DOMAIN_TOPOLOGY_PATH, options),
    },
    observationFrames: {
      list: (
        query: ObservationFrameListQuery = {},
        options?: RequestOptions,
      ) =>
        this.requestJson<ObservationFrameListResource>(
          DATA_OBSERVATION_FRAMES_PATH,
          options,
          { query },
        ),
      get: (frameId: string, options?: RequestOptions) =>
        this.requestJson<ObservationFrameResource>(
          DATA_OBSERVATION_FRAME_PATH,
          options,
          { path: { frame_id: frameId } },
        ),
      magnetization: (frameId: string, options?: BinaryRequestOptions) =>
        this.requestFieldVector(
          DATA_OBSERVATION_FRAME_MAGNETIZATION_PATH,
          { frame_id: frameId },
          {},
          options,
        ),
    },
    fields: {
      catalog: (options?: RequestOptions, query: ArtifactFieldCatalogQuery = {}) =>
        this.requestJson<FieldCatalogResource>(DATA_FIELDS_PATH, options, { query }).then(
          withDerivedDriveFluxDensity,
        ),
      availability: (
        quantityId: string,
        query: FieldAvailabilityQuery = {},
        options?: RequestOptions,
      ) => {
        const requestedQuantityId = resolveCanonicalQuantityId(quantityId);
        const storedQuantityId = storedFieldQuantityId(requestedQuantityId);
        return this.requestJson<FieldAvailabilityResource>(
          DATA_FIELD_AVAILABILITY_PATH,
          options,
          {
            path: { quantity_id: storedQuantityId },
            query: fieldAvailabilityQueryParams(query),
          },
        ).then((availability) =>
          requestedQuantityId === storedQuantityId
            ? availability
            : { ...availability, quantity_id: requestedQuantityId },
        );
      },
      meta: (
        quantityId: string,
        query: FieldMetaQuery = {},
        options?: RequestOptions,
      ) => {
        const requestedQuantityId = resolveCanonicalQuantityId(quantityId);
        const storedQuantityId = storedFieldQuantityId(requestedQuantityId);
        return this.requestFieldMeta(
          storedQuantityId,
          DATA_FIELD_META_PATH,
          {
            path: { quantity_id: storedQuantityId },
            query: fieldMetaQueryParams(query),
          },
          options,
        ).then((meta) => transformFieldMetaForDisplay(requestedQuantityId, meta));
      },
      vector: (
        quantityId: string,
        query: FieldVectorQuery = {},
        options?: BinaryRequestOptions,
      ) => {
        const requestedQuantityId = resolveCanonicalQuantityId(quantityId);
        const storedQuantityId = storedFieldQuantityId(requestedQuantityId);
        return this.requestFieldVectorOnDemand(
          storedQuantityId,
          DATA_FIELD_VECTOR_PATH,
          { quantity_id: storedQuantityId },
          fieldVectorQueryParams(query),
          fieldMetaQueryParams(query),
          options,
        ).then((result) => transformFieldVectorForDisplay(requestedQuantityId, result));
      },
      preparedMagnetization: async (
        source: { observation_frame_id: string; domain_generation_id: string },
        query: FieldVectorQuery = {},
        options?: BinaryRequestOptions,
      ) => {
        if (!source.observation_frame_id?.trim() || !source.domain_generation_id?.trim()) {
          throw new ControlRoomApiError("The prepared magnetization has no complete source identity.", 409);
        }
        const result = await this.requestFieldVector(
          DATA_FIELD_VECTOR_PATH,
          { quantity_id: "m" },
          fieldVectorQueryParams({
            ...query,
            expected_generation_id: source.domain_generation_id,
          }),
          options,
          source.observation_frame_id,
        );
        if (result.status !== "ready" && result.status !== "not-modified") {
          throw new ControlRoomApiError("This prepared magnetization is no longer available.", 409);
        }
        return result;
      },
      fdmVector: (
        quantityId: string,
        query: FdmScopedFieldVectorQuery,
        options?: BinaryRequestOptions,
      ) => this.data.fields.vector(quantityId, query, options),
      planar: {
        meta: (
          quantityId: string,
          source: PlanarFieldSource,
          query: PlanarFieldQuery = {},
          options?: RequestOptions,
        ) => {
          const request = planarRequestSpec(
            source,
            quantityId,
            DATA_PLANAR_FIELD_META_PATH,
            DATA_PLANAR_DEFAULT_FIELD_META_PATH,
          );
          return this.requestJson<PlanarFieldMetaResource>(request.path, options, {
            path: request.pathParams,
            query,
          });
        },
        scalar: (
          quantityId: string,
          source: PlanarFieldSource,
          query: PlanarFieldQuery = {},
          options?: BinaryRequestOptions,
        ) => {
          const request = planarRequestSpec(
            source,
            quantityId,
            DATA_PLANAR_FIELD_SCALAR_PATH,
            DATA_PLANAR_DEFAULT_FIELD_SCALAR_PATH,
          );
          return this.requestBinaryBytes(
            request.path,
            options,
            request.pathParams,
            query,
          );
        },
        vectors: (
          quantityId: string,
          source: PlanarFieldSource,
          query: PlanarFieldQuery = {},
          options?: BinaryRequestOptions,
        ) => {
          const request = planarRequestSpec(
            source,
            quantityId,
            DATA_PLANAR_FIELD_VECTORS_PATH,
            DATA_PLANAR_DEFAULT_FIELD_VECTORS_PATH,
          );
          return this.requestBinaryBytes(
            request.path,
            options,
            request.pathParams,
            query,
          );
        },
        emptyMask: (
          quantityId: string,
          source: PlanarFieldSource,
          query: PlanarFieldQuery = {},
          options?: BinaryRequestOptions,
        ) => {
          const request = planarRequestSpec(
            source,
            quantityId,
            DATA_PLANAR_FIELD_EMPTY_MASK_PATH,
            DATA_PLANAR_DEFAULT_FIELD_EMPTY_MASK_PATH,
          );
          return this.requestBinaryBytes(
            request.path,
            options,
            request.pathParams,
            query,
          );
        },
        meshOverlay: (
          quantityId: string,
          source: PlanarFieldSource,
          query: PlanarFieldQuery = {},
          options?: BinaryRequestOptions,
        ) => {
          const request = planarRequestSpec(
            source,
            quantityId,
            DATA_PLANAR_FIELD_MESH_OVERLAY_PATH,
            DATA_PLANAR_DEFAULT_FIELD_MESH_OVERLAY_PATH,
          );
          return this.requestBinaryBytes(
            request.path,
            options,
            request.pathParams,
            query,
          );
        },
        probe: (
          quantityId: string,
          source: PlanarFieldSource,
          query: PlanarFieldProbeQuery,
          options?: RequestOptions,
        ) => {
          const request = planarRequestSpec(
            source,
            quantityId,
            DATA_PLANAR_FIELD_PROBE_PATH,
            DATA_PLANAR_DEFAULT_FIELD_PROBE_PATH,
          );
          return this.requestJson<PlanarFieldProbeResource>(request.path, options, {
            path: request.pathParams,
            query,
          });
        },
        profile: (
          quantityId: string,
          source: PlanarFieldSource,
          query: PlanarFieldProfileQuery,
          options?: RequestOptions,
        ) => {
          const request = planarRequestSpec(
            source,
            quantityId,
            DATA_PLANAR_FIELD_PROFILE_PATH,
            DATA_PLANAR_DEFAULT_FIELD_PROFILE_PATH,
          );
          return this.requestJson<PlanarFieldProfileResource>(request.path, options, {
            path: request.pathParams,
            query,
          });
        },
        renderPng: (
          quantityId: string,
          source: PlanarFieldSource,
          query: PlanarFieldQuery = {},
          options?: BinaryRequestOptions,
        ) => {
          const request = planarRequestSpec(
            source,
            quantityId,
            DATA_PLANAR_FIELD_RENDER_PNG_PATH,
            DATA_PLANAR_DEFAULT_FIELD_RENDER_PNG_PATH,
          );
          return this.requestBinaryBytes(
            request.path,
            options,
            request.pathParams,
            query,
          );
        },
      },
    },
    quantities: {
      catalog: (options?: RequestOptions, query: ArtifactFieldCatalogQuery = {}) =>
        this.requestJson<QuantityCatalogResource>(DATA_QUANTITIES_PATH, options, { query }),
    },
    meshRegionMembership: (
      ownerObjectId: string,
      regionId: string,
      options?: RequestOptions,
    ) =>
      this.requestJson<MeshRegionMembershipResource>(
        DATA_MESH_REGION_MEMBERSHIP_PATH,
        options,
        {
          path: { region_id: regionId },
          query: { owner_object_id: ownerObjectId },
        },
      ),
    meshRegionMemberships: (options?: RequestOptions) =>
      this.requestJson<MeshRegionMembershipListResource>(
        DATA_MESH_REGION_MEMBERSHIPS_PATH,
        options,
      ),
    fdmRegionMemberships: (options?: RequestOptions) =>
      this.requestPendingJson<FdmRegionMembershipResource>(
        DATA_FDM_REGION_MEMBERSHIPS_PATH,
        options,
      ),
    fdmRegionMembershipBytes: (options?: BinaryRequestOptions) =>
      this.requestBinaryBytes(DATA_FDM_REGION_MEMBERSHIP_BINARY_PATH, options),
    fdmRegionMembershipRegionBytes: (
      ownerObjectId: string | null,
      regionId: string,
      options?: BinaryRequestOptions,
    ) =>
      this.requestBinaryBytes(
        DATA_FDM_REGION_MEMBERSHIP_SCOPED_PATH,
        options,
        { region_id: regionId },
        ownerObjectId ? { owner_object_id: ownerObjectId } : undefined,
      ),
    scalars: {
      window: (
        query: ScalarWindowQuery = {},
        options?: RequestOptions,
      ) =>
        this.requestJson<ScalarWindowResource>(
          DATA_SCALARS_PATH,
          options,
          { query: scalarWindowQueryParams(query) },
        ),
    },
    tables: {
      list: (options?: RequestOptions) =>
        this.requestJson<TableListResource>(DATA_TABLES_PATH, options),
      detail: (tableId: string, options?: RequestOptions) =>
        this.requestJson<TableResource>(
          DATA_TABLE_PATH,
          options,
          { path: { table_id: tableId } },
        ),
      columns: (tableId: string, options?: RequestOptions) =>
        this.requestJson<TableColumnMeta[]>(
          DATA_TABLE_COLUMNS_PATH,
          options,
          { path: { table_id: tableId } },
        ),
      rows: (
        tableId: string,
        query: TableRowsQuery = {},
        options?: RequestOptions,
      ) =>
        this.requestJson<TableRowsResource>(
          DATA_TABLE_ROWS_PATH,
          options,
          {
            path: { table_id: tableId },
            query: tableRowsQueryParams(query),
          },
        ),
      rowsBinary: (
        tableId: string,
        query: TableRowsQuery = {},
        options?: BinaryRequestOptions,
      ) =>
        this.requestTableRowsBinary(
          DATA_TABLE_ROWS_BINARY_PATH,
          { table_id: tableId },
          query,
          options,
        ),
    },
  };

  readonly diagnostics = {
    engineLog: (options?: RequestOptions) =>
      this.requestJson<EngineLogResource>(
        DIAGNOSTICS_ENGINE_LOG_PATH,
        options,
      ),
    cpuTelemetry: (options?: RequestOptions) =>
      this.requestJson<CpuTelemetryResource>(DIAGNOSTICS_CPU_PATH, options),
    gpuTelemetry: (options?: RequestOptions) =>
      this.requestJson<GpuTelemetryResource>(DIAGNOSTICS_GPU_PATH, options),
    solverProfile: (options?: RequestOptions) =>
      this.requestJson<SolverProfileResource>(
        DIAGNOSTICS_SOLVER_PROFILE_PATH,
        options,
      ),
    sessionErrors: (options?: RequestOptions) =>
      this.requestJson<SessionErrorHistoryResource>(
        DIAGNOSTICS_SESSION_ERRORS_PATH,
        options,
      ),
    appendSessionErrors: (body: SessionErrorAppendRequest, options?: RequestOptions) =>
      this.postJson<SessionErrorHistoryResource, SessionErrorAppendRequest>(
        DIAGNOSTICS_SESSION_ERRORS_PATH,
        body,
        options,
      ),
    clearSessionErrors: (options?: RequestOptions) =>
      this.deleteJson<SessionErrorHistoryResource>(
        DIAGNOSTICS_SESSION_ERRORS_PATH,
        options,
      ),
    runPerformance: (options?: RequestOptions) =>
      this.requestJson<RunPerformanceResource>(
        DIAGNOSTICS_RUN_PERFORMANCE_PATH,
        options,
      ),
  };

  readonly meshing = {
    capabilities: (options?: RequestOptions) =>
      this.requestJson<MeshCapabilitiesResource>(
        MESHING_CAPABILITIES_PATH,
        options,
      ),
    semantics: (options?: RequestOptions) =>
      this.requestJson<MeshSemanticsResource>(MESHING_SEMANTICS_PATH, options),
    summary: (options?: RequestOptions) =>
      this.requestJson<MeshSummaryResource>(MESHING_SUMMARY_PATH, options),
    periodicPairs: (options?: RequestOptions) =>
      this.requestJson<MeshPeriodicPairsResource>(
        MESHING_PERIODIC_PAIRS_PATH,
        options,
      ),
    cadEntities: async (revision: number, options?: BinaryRequestOptions) => {
      if (!Number.isSafeInteger(revision) || revision < 0) throw Error("Invalid CAD scene revision.");
      const result = await this.requestBinaryResource(
        MESHING_CAD_ENTITIES_PATH, "cad-entities", decodeCadEntities,
        { ...options, maxResponseBytes: 128 * 1024 * 1024 }, undefined, { revision },
      );
      if (result.status === "ready" && result.data.revision !== revision) {
        throw Error("CAD catalog revision changed. Reload the current scene.");
      }
      return result;
    },
    periodicPairsBinary: (options?: BinaryRequestOptions) =>
      this.requestBinaryResource(
        MESHING_PERIODIC_PAIRS_BINARY_PATH,
        "periodic-pairs",
        decodePeriodicPairs,
        options,
      ),
    builds: {
      history: (options?: RequestOptions) =>
        this.requestJson<MeshBuildHistoryResource>(MESHING_BUILDS_PATH, options),
      current: (options?: RequestOptions) =>
        this.requestJson<MeshActiveBuildResource>(
          MESHING_BUILDS_CURRENT_PATH,
          options,
        ),
      cancelCurrent: (options?: RequestOptions) =>
        this.postJson<JsonObject, Record<string, never>>(
          MESH_BUILD_CURRENT_CANCEL_PATH,
          {},
          options,
        ),
      latestSuccessful: (options?: RequestOptions) =>
        this.requestJson<MeshLastSuccessfulBuildResource>(
          MESHING_BUILDS_LATEST_SUCCESSFUL_PATH,
          options,
        ),
    },
    objectPolicy: (objectId: string, options?: RequestOptions) =>
      this.requestJson<MeshObjectConfigResource>(
        MESHING_OBJECT_POLICY_PATH,
        options,
        {
          path: { object_id: objectId },
        },
      ),
    objectQuality: (objectId: string, options?: RequestOptions) =>
      this.requestJson<MeshObjectQualityResource>(
        MESHING_OBJECT_QUALITY_PATH,
        options,
        {
          path: { object_id: objectId },
        },
      ),
    regionQuality: (regionId: string, options?: RequestOptions) =>
      this.requestJson<MeshRegionQualityResource>(
        MESHING_REGION_QUALITY_PATH,
        options,
        {
          path: { region_id: regionId },
        },
      ),
    objectReport: (objectId: string, options?: RequestOptions) =>
      this.requestJson<MeshObjectReportResource>(
        MESHING_OBJECT_REPORT_PATH,
        options,
        {
          path: { object_id: objectId },
        },
      ),
    objectSizeField: (objectId: string, options?: RequestOptions) =>
      this.requestJson<MeshObjectSizeFieldResource>(
        MESHING_OBJECT_SIZE_FIELD_PATH,
        options,
        {
          path: { object_id: objectId },
        },
      ),
    objectTopology: (objectId: string, options?: BinaryRequestOptions) =>
      this.requestTopology(
        MESHING_OBJECT_TOPOLOGY_PATH,
        options,
        { object_id: objectId },
      ),
    partTopology: (partId: string, options?: BinaryRequestOptions) =>
      this.requestTopology(
        MESHING_PART_TOPOLOGY_PATH,
        options,
        { part_id: partId },
      ),
    histogramBinElements: (
      params: MeshHistogramBinElementsParams,
      options?: RequestOptions,
    ) =>
      this.requestJson<MeshHistogramBinElementsResource>(
        MESHING_HISTOGRAM_BIN_ELEMENTS_PATH,
        options,
        {
          path: {
            bin_index: params.binIndex,
            mesh_id: params.meshId,
            metric: params.metric,
            part_id: params.partId,
          },
        },
      ),
    replaceObjectPolicy: (
      objectId: string,
      request: MeshObjectConfigReplaceRequest,
      options?: RequestOptions,
    ) => {
      const pinned = typeof request.expected_revision === "number" && Boolean(options?.sessionScopeKey);
      const body = objectMeshPolicyWireRequest(pinned ? structuredClone(request) : request);
      const scope = pinned ? { ...options } : options;
      const submit = () => this.putJson<MeshObjectConfigResource, MeshObjectConfigReplaceRequest>(
        MESHING_OBJECT_POLICY_PATH, body, scope, { path: { object_id: objectId } },
      );
      // Only a retirement-pending response guarantees that publication has not started.
      return pinned ? this.retryHeldStudyRetirement(submit, scope) : submit();
    },
    sharedDomain: {
      manifest: (options?: RequestOptions) =>
        this.requestOptionalJson<MeshSharedDomainManifestResource>(
          MESHING_SHARED_DOMAIN_MANIFEST_PATH,
          options,
        ),
      policy: (options?: RequestOptions) =>
        this.requestJson<MeshSharedDomainConfigResource>(
          MESHING_SHARED_DOMAIN_POLICY_PATH,
          options,
        ),
      quality: (options?: RequestOptions) =>
        this.requestJson<MeshSharedDomainQualityResource>(
          MESHING_SHARED_DOMAIN_QUALITY_PATH,
          options,
        ),
      crossSection: (
        query: CrossSectionQuery,
        options?: BinaryRequestOptions,
      ) =>
        this.requestCrossSection(
          MESHING_SHARED_DOMAIN_CROSS_SECTION_PATH,
          query,
          options,
        ),
      crossSectionImage: (
        query: CrossSectionImageQuery,
        options?: BinaryRequestOptions,
      ) =>
        this.requestCrossSectionImage(
          MESHING_SHARED_DOMAIN_CROSS_SECTION_IMAGE_PATH,
          query,
          options,
        ),
      crossSectionQuality: (
        query: CrossSectionQualityQuery,
        options?: BinaryRequestOptions,
      ) =>
        this.requestCrossSectionQuality(
          MESHING_SHARED_DOMAIN_CROSS_SECTION_QUALITY_PATH,
          query,
          options,
        ),
      qualityData: (options?: BinaryRequestOptions) =>
        this.requestMeshQualityData(
          MESHING_SHARED_DOMAIN_QUALITY_DATA_PATH,
          options,
        ),
      qualityGates: (options?: RequestOptions) =>
        this.requestJson<MeshQualityGatesResource>(
          MESHING_SHARED_DOMAIN_QUALITY_GATES_PATH,
          options,
        ),
      realizedSizeFields: (options?: RequestOptions) =>
        this.requestJson<MeshRealizedSizeFieldsResource>(
          MESHING_SHARED_DOMAIN_REALIZED_SIZE_FIELDS_PATH,
          options,
        ),
      report: (options?: RequestOptions) =>
        this.requestJson<MeshSharedDomainReportResource>(
          MESHING_SHARED_DOMAIN_REPORT_PATH,
          options,
        ),
      replacePolicy: (
        request: MeshSharedDomainConfigReplaceRequest,
        options?: RequestOptions,
      ) =>
        this.putJson<
          MeshSharedDomainConfigResource,
          MeshSharedDomainConfigReplaceRequest
        >(MESHING_SHARED_DOMAIN_POLICY_PATH, request, options),
      topology: (options?: BinaryRequestOptions) =>
        this.requestTopology(MESHING_SHARED_DOMAIN_TOPOLOGY_PATH, options),
    },
    sharedDomainManifest: (options?: RequestOptions) =>
      this.requestOptionalJson<MeshSharedDomainManifestResource>(
        MESHING_SHARED_DOMAIN_MANIFEST_PATH,
        options,
      ),
    sharedDomainTopology: (options?: BinaryRequestOptions) =>
      this.requestTopology(MESHING_SHARED_DOMAIN_TOPOLOGY_PATH, options),
    estimateAirbox: (request: MeshAirboxEstimateRequest, options?: RequestOptions) =>
      this.postJson<MeshAirboxEstimateResource, MeshAirboxEstimateRequest>(
        MESHING_AIRBOX_ESTIMATE_PATH,
        request,
        { timeoutMs: 190_000, ...options },
      ),
    universePolicy: (options?: RequestOptions) =>
      this.requestJson<MeshUniverseConfigResource>(
        MESHING_UNIVERSE_POLICY_PATH,
        options,
      ),
    universeQuality: (options?: RequestOptions) =>
      this.requestJson<MeshUniverseQualityResource>(
        MESHING_UNIVERSE_QUALITY_PATH,
        options,
      ),
    universeReport: (options?: RequestOptions) =>
      this.requestJson<MeshUniverseReportResource>(
        MESHING_UNIVERSE_REPORT_PATH,
        options,
      ),
    replaceUniversePolicy: (
      request: MeshUniverseConfigReplaceRequest,
      options?: RequestOptions,
    ) =>
      this.putJson<MeshUniverseConfigResource, MeshUniverseConfigReplaceRequest>(
        MESHING_UNIVERSE_POLICY_PATH,
        request,
        options,
      ),
  };

  readonly model = {
    sourceSurface: (objectId: string, options?: RequestOptions) =>
      this.requestJson<ImportedSourceSurfaceResource>(MODEL_OBJECT_SOURCE_SURFACE_PATH, options,
        { path: { object_id: objectId } }),
    sourceSurfaceTopology: (objectId: string, query: ImportedSourceSurfaceQuery, options?: BinaryRequestOptions) =>
      this.requestTopology(MODEL_OBJECT_SOURCE_SURFACE_TOPOLOGY_PATH, options,
        { object_id: objectId }, { ...query }),

    frozenSpins: {
      list: (options?: RequestOptions) =>
        this.requestJson<FrozenSpinsCollectionResource>(
          MODEL_FROZEN_SPINS_PATH,
          options,
        ),
      get: (constraintId: string, options?: RequestOptions) =>
        this.requestJson<FrozenSpinsDefinitionResource>(
          MODEL_FROZEN_SPIN_PATH,
          options,
          { path: { constraint_id: constraintId } },
        ),
      create: (
        request: FrozenSpinsMutationRequest,
        options?: RequestOptions,
      ) =>
        this.postJson<FrozenSpinsDefinitionResource, FrozenSpinsMutationRequest>(
          MODEL_FROZEN_SPINS_PATH,
          request,
          options,
        ),
      patch: (
        constraintId: string,
        request: FrozenSpinsMutationRequest,
        options?: RequestOptions,
      ) =>
        this.patchJson<FrozenSpinsDefinitionResource, FrozenSpinsMutationRequest>(
          MODEL_FROZEN_SPIN_PATH,
          request,
          options,
          { path: { constraint_id: constraintId } },
        ),
      delete: (
        constraintId: string,
        request: FrozenSpinsDeleteRequest,
        options?: RequestOptions,
      ) =>
        this.deleteJsonWithBody<
          FrozenSpinsCollectionResource,
          FrozenSpinsDeleteRequest
        >(MODEL_FROZEN_SPIN_PATH, request, options, {
          path: { constraint_id: constraintId },
        }),
      createPreview: (
        request: FrozenSpinsPreviewRequest,
        options?: RequestOptions,
      ) =>
        this.postJson<FrozenSpinsPreviewResponse, FrozenSpinsPreviewRequest>(
          MODEL_FROZEN_SPINS_PREVIEWS_PATH,
          request,
          options,
        ),
      getPreview: (previewId: string, options?: RequestOptions) =>
        this.requestJson<FrozenSpinsPreviewResponse>(
          MODEL_FROZEN_SPINS_PREVIEW_PATH,
          options,
          { path: { preview_id: previewId } },
        ),
      activatePreview: (
        previewId: string,
        request: FrozenSpinsPreviewActivationRequest,
        options?: RequestOptions,
      ) =>
        this.postJson<
          FrozenSpinsPreviewActivationResponse,
          FrozenSpinsPreviewActivationRequest
        >(
          MODEL_FROZEN_SPINS_PREVIEW_ACTIVATE_PATH,
          request,
          options,
          { path: { preview_id: previewId } },
        ),
      resolvedMask: (
        maskId: string,
        options?: BinaryRequestOptions,
      ): Promise<BinaryResourceResult<ArrayBuffer>> =>
        this.requestBinaryBytes(
          DATA_FROZEN_SPINS_RESOLVED_MASK_PATH,
          options,
          { mask_id: maskId },
        ),
    },
    currentTransports: (options?: RequestOptions) =>
      this.requestJson<CurrentTransportListResource>(MODEL_CURRENT_TRANSPORTS_PATH, options),
    currentTransport: (id: string, options?: RequestOptions) =>
      this.requestJson<SceneCurrentTransport>(MODEL_CURRENT_TRANSPORT_PATH, options, { path: { id } }),
    createCurrentTransport: (request: CurrentTransportMutationRequest, options?: RequestOptions) =>
      this.postJson<CurrentTransportCommitResource, CurrentTransportMutationRequest>(MODEL_CURRENT_TRANSPORTS_PATH, request, options),
    replaceCurrentTransport: (id: string, request: CurrentTransportMutationRequest, options?: RequestOptions) =>
      this.patchJson<CurrentTransportCommitResource, CurrentTransportMutationRequest>(MODEL_CURRENT_TRANSPORT_PATH, request, options, { path: { id } }),
    deleteCurrentTransport: (id: string, request: SpinAuthoringDeleteRequest, options?: RequestOptions) =>
      this.deleteJsonWithBody<CurrentTransportCommitResource, SpinAuthoringDeleteRequest>(MODEL_CURRENT_TRANSPORT_PATH, request, options, { path: { id } }),
    spinTransports: (options?: RequestOptions) =>
      this.requestJson<SpinTransportListResource>(MODEL_SPIN_TRANSPORTS_PATH, options),
    spinTransport: (id: string, options?: RequestOptions) =>
      this.requestJson<SceneSpinTransport>(MODEL_SPIN_TRANSPORT_PATH, options, { path: { id } }),
    createSpinTransport: (request: SpinTransportMutationRequest, options?: RequestOptions) =>
      this.postJson<SpinTransportCommitResource, SpinTransportMutationRequest>(MODEL_SPIN_TRANSPORTS_PATH, request, options),
    replaceSpinTransport: (id: string, request: SpinTransportMutationRequest, options?: RequestOptions) =>
      this.patchJson<SpinTransportCommitResource, SpinTransportMutationRequest>(MODEL_SPIN_TRANSPORT_PATH, request, options, { path: { id } }),
    deleteSpinTransport: (id: string, request: SpinAuthoringDeleteRequest, options?: RequestOptions) =>
      this.deleteJsonWithBody<SpinTransportCommitResource, SpinAuthoringDeleteRequest>(MODEL_SPIN_TRANSPORT_PATH, request, options, { path: { id } }),
    spinInterfaces: (options?: RequestOptions) =>
      this.requestJson<SpinInterfaceListResource>(MODEL_SPIN_INTERFACES_PATH, options),
    validateTransport: (request: TransportValidationRequest, options?: RequestOptions) =>
      this.postJson<TransportValidationResponse, TransportValidationRequest>(MODEL_TRANSPORT_VALIDATION_PATH, request, options),
    spinTorques: (options?: RequestOptions) =>
      this.requestJson<SpinTorqueListResource>(MODEL_SPIN_TORQUES_PATH, options),
    spinTorque: (id: string, options?: RequestOptions) =>
      this.requestJson<SceneSpinTorque>(MODEL_SPIN_TORQUE_PATH, options, { path: { id } }),
    createSpinTorque: (request: SpinTorqueMutationRequest, options?: RequestOptions) =>
      this.postJson<SpinTorqueCommitResource, SpinTorqueMutationRequest>(MODEL_SPIN_TORQUES_PATH, request, options),
    replaceSpinTorque: (id: string, request: SpinTorqueMutationRequest, options?: RequestOptions) =>
      this.patchJson<SpinTorqueCommitResource, SpinTorqueMutationRequest>(MODEL_SPIN_TORQUE_PATH, request, options, { path: { id } }),
    deleteSpinTorque: (id: string, request: SpinAuthoringDeleteRequest, options?: RequestOptions) =>
      this.deleteJsonWithBody<SpinTorqueCommitResource, SpinAuthoringDeleteRequest>(MODEL_SPIN_TORQUE_PATH, request, options, { path: { id } }),
    oerstedFields: (options?: RequestOptions) =>
      this.requestJson<OerstedFieldListResource>(MODEL_OERSTED_FIELDS_PATH, options),
    oerstedField: (id: string, options?: RequestOptions) =>
      this.requestJson<SceneOerstedField>(MODEL_OERSTED_FIELD_PATH, options, { path: { id } }),
    createOerstedField: (request: OerstedFieldMutationRequest, options?: RequestOptions) =>
      this.postJson<OerstedFieldCommitResource, OerstedFieldMutationRequest>(MODEL_OERSTED_FIELDS_PATH, request, options),
    replaceOerstedField: (id: string, request: OerstedFieldMutationRequest, options?: RequestOptions) =>
      this.patchJson<OerstedFieldCommitResource, OerstedFieldMutationRequest>(MODEL_OERSTED_FIELD_PATH, request, options, { path: { id } }),
    deleteOerstedField: (id: string, request: SpinAuthoringDeleteRequest, options?: RequestOptions) =>
      this.deleteJsonWithBody<OerstedFieldCommitResource, SpinAuthoringDeleteRequest>(MODEL_OERSTED_FIELD_PATH, request, options, { path: { id } }),
    tunnelBarriers: (options?: RequestOptions) =>
      this.requestJson<TunnelBarrierListResource>(MODEL_TUNNEL_BARRIERS_PATH, options),
    tunnelBarrier: (id: string, options?: RequestOptions) =>
      this.requestJson<SceneTunnelBarrier>(MODEL_TUNNEL_BARRIER_PATH, options, { path: { id } }),
    createTunnelBarrier: (request: TunnelBarrierMutationRequest, options?: RequestOptions) =>
      this.postJson<TunnelBarrierCommitResource, TunnelBarrierMutationRequest>(MODEL_TUNNEL_BARRIERS_PATH, request, options),
    replaceTunnelBarrier: (id: string, request: TunnelBarrierMutationRequest, options?: RequestOptions) =>
      this.patchJson<TunnelBarrierCommitResource, TunnelBarrierMutationRequest>(MODEL_TUNNEL_BARRIER_PATH, request, options, { path: { id } }),
    deleteTunnelBarrier: (id: string, request: MtjAuthoringDeleteRequest, options?: RequestOptions) =>
      this.deleteJsonWithBody<TunnelBarrierCommitResource, MtjAuthoringDeleteRequest>(MODEL_TUNNEL_BARRIER_PATH, request, options, { path: { id } }),
    exchangeBiasInterfaces: (options?: RequestOptions) =>
      this.requestJson<ExchangeBiasListResource>(MODEL_EXCHANGE_BIAS_INTERFACES_PATH, options),
    exchangeBiasInterface: (id: string, options?: RequestOptions) =>
      this.requestJson<SceneExchangeBiasInterface>(MODEL_EXCHANGE_BIAS_INTERFACE_PATH, options, { path: { id } }),
    createExchangeBiasInterface: (request: ExchangeBiasMutationRequest, options?: RequestOptions) =>
      this.postJson<ExchangeBiasCommitResource, ExchangeBiasMutationRequest>(MODEL_EXCHANGE_BIAS_INTERFACES_PATH, request, options),
    replaceExchangeBiasInterface: (id: string, request: ExchangeBiasMutationRequest, options?: RequestOptions) =>
      this.patchJson<ExchangeBiasCommitResource, ExchangeBiasMutationRequest>(MODEL_EXCHANGE_BIAS_INTERFACE_PATH, request, options, { path: { id } }),
    deleteExchangeBiasInterface: (id: string, request: MtjAuthoringDeleteRequest, options?: RequestOptions) =>
      this.deleteJsonWithBody<ExchangeBiasCommitResource, MtjAuthoringDeleteRequest>(MODEL_EXCHANGE_BIAS_INTERFACE_PATH, request, options, { path: { id } }),
    interfacialAnisotropies: (options?: RequestOptions) =>
      this.requestJson<InterfacialAnisotropyListResource>(MODEL_INTERFACIAL_ANISOTROPIES_PATH, options),
    interfacialAnisotropy: (id: string, options?: RequestOptions) =>
      this.requestJson<SceneInterfacialAnisotropy>(MODEL_INTERFACIAL_ANISOTROPY_PATH, options, { path: { id } }),
    createInterfacialAnisotropy: (request: InterfacialAnisotropyMutationRequest, options?: RequestOptions) =>
      this.postJson<InterfacialAnisotropyCommitResource, InterfacialAnisotropyMutationRequest>(MODEL_INTERFACIAL_ANISOTROPIES_PATH, request, options),
    replaceInterfacialAnisotropy: (id: string, request: InterfacialAnisotropyMutationRequest, options?: RequestOptions) =>
      this.patchJson<InterfacialAnisotropyCommitResource, InterfacialAnisotropyMutationRequest>(MODEL_INTERFACIAL_ANISOTROPY_PATH, request, options, { path: { id } }),
    deleteInterfacialAnisotropy: (id: string, request: MtjAuthoringDeleteRequest, options?: RequestOptions) =>
      this.deleteJsonWithBody<InterfacialAnisotropyCommitResource, MtjAuthoringDeleteRequest>(MODEL_INTERFACIAL_ANISOTROPY_PATH, request, options, { path: { id } }),
    externalCircuits: (options?: RequestOptions) =>
      this.requestJson<ExternalCircuitListResource>(MODEL_EXTERNAL_CIRCUITS_PATH, options),
    externalCircuit: (id: string, options?: RequestOptions) =>
      this.requestJson<SceneExternalCircuit>(MODEL_EXTERNAL_CIRCUIT_PATH, options, { path: { id } }),
    createExternalCircuit: (request: ExternalCircuitMutationRequest, options?: RequestOptions) =>
      this.postJson<ExternalCircuitCommitResource, ExternalCircuitMutationRequest>(MODEL_EXTERNAL_CIRCUITS_PATH, request, options),
    replaceExternalCircuit: (id: string, request: ExternalCircuitMutationRequest, options?: RequestOptions) =>
      this.patchJson<ExternalCircuitCommitResource, ExternalCircuitMutationRequest>(MODEL_EXTERNAL_CIRCUIT_PATH, request, options, { path: { id } }),
    deleteExternalCircuit: (id: string, request: MtjAuthoringDeleteRequest, options?: RequestOptions) =>
      this.deleteJsonWithBody<ExternalCircuitCommitResource, MtjAuthoringDeleteRequest>(MODEL_EXTERNAL_CIRCUIT_PATH, request, options, { path: { id } }),
    validateMtj: (request: MtjValidationRequest, options?: RequestOptions) =>
      this.postJson<MtjValidationResponse, MtjValidationRequest>(MODEL_MTJ_VALIDATION_PATH, request, options),
    planarMonitors: {
      list: (options?: RequestOptions) =>
        this.requestJson<PlanarMonitorCollectionResource>(
          MODEL_PLANAR_MONITORS_PATH,
          options,
        ),
      get: (monitorId: string, options?: RequestOptions) =>
        this.requestJson<PlanarMonitorResource>(
          MODEL_PLANAR_MONITOR_PATH,
          options,
          { path: { monitor_id: monitorId } },
        ),
      create: (
        request: PlanarMonitorCreateRequest,
        options?: RequestOptions,
      ) =>
        this.postJson<PlanarMonitorResource, PlanarMonitorCreateRequest>(
          MODEL_PLANAR_MONITORS_PATH,
          request,
          options,
        ),
      patch: (
        monitorId: string,
        request: PlanarMonitorPatchRequest,
        options?: RequestOptions,
      ) =>
        this.patchJson<PlanarMonitorResource, PlanarMonitorPatchRequest>(
          MODEL_PLANAR_MONITOR_PATH,
          request,
          options,
          { path: { monitor_id: monitorId } },
        ),
      remove: (
        monitorId: string,
        request: PlanarMonitorDeleteRequest,
        options?: RequestOptions,
      ) =>
        this.deleteJsonWithBody<
          PlanarMonitorCollectionResource,
          PlanarMonitorDeleteRequest
        >(MODEL_PLANAR_MONITOR_PATH, request, options, {
          path: { monitor_id: monitorId },
        }),
      duplicate: (
        monitorId: string,
        request: PlanarMonitorDuplicateRequest,
        options?: RequestOptions,
      ) =>
        this.postJson<PlanarMonitorResource, PlanarMonitorDuplicateRequest>(
          MODEL_PLANAR_MONITOR_DUPLICATE_PATH,
          request,
          options,
          { path: { monitor_id: monitorId } },
        ),
    },
    commitTransaction: async (
      transaction: AuthoringTransactionRequest,
      options?: RequestOptions,
    ) => {
      const pinned = transaction.kind === "replace_scene" &&
        typeof transaction.base_revision === "number" && Boolean(options?.sessionScopeKey);
      const request = pinned ? structuredClone(transaction) : transaction;
      const submit = () => this.postJson<AuthoringTransactionResponse, AuthoringTransactionRequest>(
        MODEL_TRANSACTIONS_PATH, request, options,
      );
      if (!pinned) return submit();
      // This specific response is returned before scene publication. Keep the
      // same request scope and scene CAS while the durable retirement settles.
      return this.retryHeldStudyRetirement(submit, options);
    },
    applyMagnetization: async (
      target: MagnetizationApplyTarget,
      options: RequestOptions & { baseRevision: number; sessionScopeKey: string },
    ) => {
      if (!options.sessionScopeKey || !Number.isSafeInteger(options.baseRevision) || options.baseRevision < 0) {
        throw new Error("The saved scene and session are required to apply magnetization.");
      }
      const operationId = createRequestId().replaceAll("-", "");
      const pinnedTarget = structuredClone(target);
      const transaction: AuthoringTransactionRequest = {
        kind: "apply_magnetization",
        operation_id: operationId,
        base_revision: options.baseRevision,
        target: pinnedTarget,
      };
      const submit = () => this.postJson<AuthoringTransactionResponse, AuthoringTransactionRequest>(
        MODEL_TRANSACTIONS_PATH, transaction, options, undefined, { "Idempotency-Key": operationId },
      );
      let unavailableRetries = 0;
      const response = await this.retryHeldStudyRetirement(submit, options, {
        shouldRetry: (error) => {
          if (isHeldStudyRetirementPending(error)) return true;
          if (error instanceof ControlRoomApiError && error.code === API_UNAVAILABLE_CODE && unavailableRetries < 1) {
            unavailableRetries += 1;
            return true;
          }
          return false;
        },
      });
      const receipt = response.magnetization_apply;
      const regionId = pinnedTarget.kind === "region" ? pinnedTarget.region_id : null;
      if (!receipt || receipt.operation_id !== operationId ||
          receipt.scene_revision !== options.baseRevision + 1 ||
          response.scene_revision !== receipt.scene_revision ||
          response.committed_scene?.revision !== receipt.scene_revision ||
          !Array.isArray(receipt.scopes) || receipt.scopes.length !== 1 ||
          receipt.scopes[0]?.object_id !== pinnedTarget.object_id ||
          (receipt.scopes[0]?.region_id ?? null) !== regionId ||
          (receipt.status !== "initial_state_ready" && receipt.status !== "initial_state_pending")) {
        throw new Error("The server did not confirm the magnetization apply. Refresh the scene before retrying.");
      }
      return { ...response, magnetization_apply: receipt };
    },
    patchMagnetization: (
      objectId: string,
      regionId: string | null,
      asset: JsonObject | null,
      magnetizationRef: string | null,
      options?: AuthoringWriteOptions,
    ) =>
      this.model.commitTransaction(
        {
          ...baseRevisionPayload(options),
          ...(asset ? { asset } : {}),
          kind: "patch_magnetization",
          magnetization_ref: magnetizationRef,
          object_id: objectId,
          ...(regionId ? { region_id: regionId } : {}),
        },
        options,
      ),
    createObject: (request: ObjectCreateRequest, options?: RequestOptions) =>
      this.postJson<SceneResource, ObjectCreateRequest>(
        MODEL_OBJECTS_PATH,
        request,
        options,
      ),
    deleteObject: (objectId: string, options?: RequestOptions) =>
      this.deleteJson<SceneResource>(MODEL_OBJECT_PATH, options, {
        path: { object_id: objectId },
      }),
    createRegion: (
      objectId: string,
      region: components["schemas"]["SceneObjectRegion"],
      options?: AuthoringWriteOptions,
    ) =>
      this.postJson<SceneResource, ObjectRegionCreateRequest>(
        MODEL_OBJECT_REGIONS_PATH,
        {
          ...baseRevisionPayload(options),
          region,
        },
        options,
        { path: { object_id: objectId } },
      ),
    patchObjectRegionResource: (
      objectId: string,
      regionId: string,
      patch: components["schemas"]["SceneObjectRegionPatch"],
      options?: AuthoringWriteOptions,
    ) =>
      this.patchJson<SceneResource, ObjectRegionPatchRequest>(
        MODEL_OBJECT_REGION_PATH,
        {
          ...baseRevisionPayload(options),
          patch,
        },
        options,
        { path: { object_id: objectId, region_id: regionId } },
      ),
    deleteRegion: (objectId: string, regionId: string, options?: RequestOptions) =>
      this.deleteJson<SceneResource>(MODEL_OBJECT_REGION_PATH, options, {
        path: { object_id: objectId, region_id: regionId },
      }),
    duplicateObjectRegion: (
      objectId: string,
      regionId: string,
      request: Omit<ObjectRegionDuplicateRequest, "base_revision"> = {},
      options?: AuthoringWriteOptions,
    ) =>
      this.postJson<SceneResource, ObjectRegionDuplicateRequest>(
        MODEL_OBJECT_REGION_DUPLICATE_PATH,
        {
          ...baseRevisionPayload(options),
          ...request,
        },
        options,
        { path: { object_id: objectId, region_id: regionId } },
      ),
    reorderObjectRegions: (
      objectId: string,
      regionIds: string[],
      options?: AuthoringWriteOptions,
    ) =>
      this.postJson<SceneResource, ObjectRegionReorderRequest>(
        MODEL_OBJECT_REGIONS_REORDER_PATH,
        {
          ...baseRevisionPayload(options),
          region_ids: regionIds,
        },
        options,
        { path: { object_id: objectId } },
      ),
    geometry: {
      capabilities: (options?: RequestOptions) =>
        this.requestJson<GeometryCapabilitiesResource>(
          MODEL_GEOMETRY_CAPABILITIES_PATH,
          options,
        ),
      diagnostic: (diagnosticId: string, options?: RequestOptions) =>
        this.requestJson<GeometryDiagnosticsResource>(
          MODEL_GEOMETRY_DIAGNOSTIC_PATH,
          options,
          { path: { diagnostic_id: diagnosticId } },
        ),
      diagnostics: (options?: RequestOptions) =>
        this.requestJson<GeometryDiagnosticsResource>(
          MODEL_GEOMETRY_DIAGNOSTICS_PATH,
          options,
        ),
      realization: (options?: RequestOptions) =>
        this.requestJson<GeometryRealizationResource>(
          MODEL_GEOMETRY_REALIZATION_CURRENT_PATH,
          options,
        ),
      realize: (request: GeometryRealizationRequest, options?: RequestOptions) =>
        this.postJson<GeometryRealizationResource, GeometryRealizationRequest>(
          MODEL_GEOMETRY_REALIZATIONS_PATH,
          request,
          options,
        ),
      validation: (options?: RequestOptions) =>
        this.requestJson<GeometryValidationResource>(
          MODEL_GEOMETRY_VALIDATION_PATH,
          options,
        ),
    },
    patchObject: (
      objectId: string,
      patch: ObjectPatchRequest,
      options?: RequestOptions,
    ) =>
      this.patchJson<SceneResource, ObjectPatchRequest>(
        MODEL_OBJECT_PATH,
        patch,
        options,
        { path: { object_id: objectId } },
      ),
    patchObjectGeometry: (
      objectId: string,
      patch: ObjectGeometryPatchRequest,
      options?: RequestOptions,
    ) =>
      this.patchJson<SceneResource, ObjectGeometryPatchRequest>(
        MODEL_OBJECT_GEOMETRY_PATH,
        patch,
        options,
        { path: { object_id: objectId } },
      ),
    objectInteraction: (
      objectId: string,
      interactionKind: ObjectInteractionKind,
      options?: RequestOptions,
    ) =>
      this.requestJson<ObjectInteractionResource>(
        MODEL_OBJECT_INTERACTION_PATH,
        options,
        { path: { object_id: objectId, interaction_kind: interactionKind } },
      ),
    patchObjectInteraction: (
      objectId: string,
      interactionKind: ObjectInteractionKind,
      patch: ObjectInteractionPatchRequest,
      options?: RequestOptions,
    ) =>
      this.patchJson<ObjectInteractionResource, ObjectInteractionPatchRequest>(
        MODEL_OBJECT_INTERACTION_PATH,
        patch,
        options,
        { path: { object_id: objectId, interaction_kind: interactionKind } },
      ),
    material: (materialId: string, options?: RequestOptions) =>
      this.requestJson<MaterialResource>(MODEL_MATERIAL_PATH, options, {
        path: { material_id: materialId },
      }),
    createMaterial: (
      materialId: string,
      name: string,
      properties: MaterialPropertiesResource,
      references: MaterialReferenceResource[] = [],
      options?: AuthoringWriteOptions,
      asset?: {
        source?: SceneMaterialSource | null;
        assignToObjectId?: string;
        materialClass?: MaterialClass;
      },
    ) =>
      this.model.commitTransaction(
        {
          ...baseRevisionPayload(options),
          kind: "create_material",
          ...(asset?.materialClass ? { material_class: asset.materialClass } : {}),
          ...(asset?.source ? { source: asset.source } : {}),
          ...(asset?.assignToObjectId ? { assign_to_object_id: asset.assignToObjectId } : {}),
          material_id: materialId,
          name,
          properties,
          references,
        },
        options,
      ),
    magnetizationAsset: (assetId: string, options?: RequestOptions) =>
      this.requestJson<MagnetizationAssetResource>(
        MODEL_MAGNETIZATION_ASSET_PATH,
        options,
        { path: { asset_id: assetId } },
      ),
    patchMaterial: (
      materialId: string,
      patch: MaterialPatchRequest,
      options?: RequestOptions,
    ) =>
      this.patchJson<MaterialResource, MaterialPatchRequest>(
        MODEL_MATERIAL_PATH,
        patch,
        options,
        { path: { material_id: materialId } },
      ),
    patchMaterialAsset: (
      materialId: string,
      patch: MaterialPatchRequest,
      options?: AuthoringWriteOptions,
    ) =>
      this.model.commitTransaction(
        {
          ...baseRevisionPayload(options),
          kind: "patch_material",
          material_id: materialId,
          patch,
        },
        options,
      ),
    deleteMaterial: (materialId: string, options?: AuthoringWriteOptions) =>
      this.model.commitTransaction(
        {
          ...baseRevisionPayload(options),
          kind: "delete_material",
          material_id: materialId,
        },
        options,
      ),
    patchMagnetizationAsset: (
      assetId: string,
      patch: MagnetizationAssetPatchRequest,
      options?: RequestOptions,
    ) =>
      this.patchJson<MagnetizationAssetResource, MagnetizationAssetPatchRequest>(
        MODEL_MAGNETIZATION_ASSET_PATH,
        patch,
        options,
        { path: { asset_id: assetId } },
      ),
    regions: (options?: RequestOptions) =>
      this.requestJson<RegionListResource>(MODEL_REGIONS_PATH, options),
    realizedRegions: (options?: RequestOptions) =>
      this.requestJson<RegionListResource>(
        MODEL_REALIZED_REGIONS_PATH,
        options,
      ),
    regionDiagnostics: (options?: RequestOptions) =>
      this.requestJson<RegionDiagnosticsResource>(
        MODEL_REGION_DIAGNOSTICS_PATH,
        options,
      ),
    materialFields: (options?: RequestOptions) =>
      this.requestJson<MaterialParameterFieldListResource>(
        MODEL_MATERIAL_FIELDS_PATH,
        options,
      ),
    couplings: (options?: RequestOptions) =>
      this.requestJson<CouplingListResource>(MODEL_COUPLINGS_PATH, options),
    fieldDrives: (options?: RequestOptions) =>
      this.requestJson<FieldDriveListResource>(MODEL_FIELD_DRIVES_PATH, options),
    createFieldDrive: (
      request: FieldDriveCreateRequest,
      options?: RequestOptions,
    ) =>
      this.postJson<AuthoringTransactionResponse, FieldDriveCreateRequest>(
        MODEL_FIELD_DRIVES_PATH,
        request,
        options,
      ),
    replaceFieldDrive: (
      driveId: string,
      request: FieldDriveReplaceRequest,
      options?: RequestOptions,
    ) =>
      this.putJson<AuthoringTransactionResponse, FieldDriveReplaceRequest>(
        MODEL_FIELD_DRIVE_PATH,
        request,
        options,
        { path: { drive_id: driveId } },
      ),
    deleteFieldDrive: (
      driveId: string,
      request: FieldDriveDeleteRequest,
      options?: RequestOptions,
    ) =>
      this.deleteJsonWithBody<AuthoringTransactionResponse, FieldDriveDeleteRequest>(
        MODEL_FIELD_DRIVE_PATH,
        request,
        options,
        { path: { drive_id: driveId } },
      ),
    maskFieldDrives: (options?: RequestOptions) =>
      this.requestJson<MaskFieldDriveListResource>(
        MODEL_MASK_FIELD_DRIVES_PATH,
        options,
      ),
    createMaskFieldDrive: (
      request: MaskFieldDriveCreateRequest,
      options?: RequestOptions,
    ) =>
      this.postJson<AuthoringTransactionResponse, MaskFieldDriveCreateRequest>(
        MODEL_MASK_FIELD_DRIVES_PATH,
        request,
        options,
      ),
    replaceMaskFieldDrive: (
      driveId: string,
      request: MaskFieldDriveReplaceRequest,
      options?: RequestOptions,
    ) =>
      this.putJson<AuthoringTransactionResponse, MaskFieldDriveReplaceRequest>(
        MODEL_MASK_FIELD_DRIVE_PATH,
        request,
        options,
        { path: { drive_id: driveId } },
      ),
    deleteMaskFieldDrive: (
      driveId: string,
      request: FieldDriveDeleteRequest,
      options?: RequestOptions,
    ) =>
      this.deleteJsonWithBody<AuthoringTransactionResponse, FieldDriveDeleteRequest>(
        MODEL_MASK_FIELD_DRIVE_PATH,
        request,
        options,
        { path: { drive_id: driveId } },
      ),
    readyAntennas: (options?: RequestOptions) =>
      this.requestJson<ReadyAntennaListResource>(MODEL_READY_ANTENNAS_PATH, options),
    readyAntennaTerms: (
      request: ReadyAntennaTermsRequest,
      options?: RequestOptions,
    ) =>
      this.postJson<ReadyAntennaTermsResource, ReadyAntennaTermsRequest>(
        MODEL_READY_ANTENNA_TERMS_PATH,
        request,
        options,
      ),
    createObjectRegion: (
      objectId: string,
      region: components["schemas"]["SceneObjectRegion"],
      options?: AuthoringWriteOptions,
    ) =>
      this.model.commitTransaction(
        {
          ...baseRevisionPayload(options),
          kind: "create_object_region",
          object_id: objectId,
          region,
        },
        options,
      ),
    patchObjectRegion: (
      objectId: string,
      regionId: string,
      patch: components["schemas"]["SceneObjectRegionPatch"],
      options?: AuthoringWriteOptions,
    ) =>
      this.model.commitTransaction(
        {
          ...baseRevisionPayload(options),
          kind: "patch_object_region",
          object_id: objectId,
          patch,
          region_id: regionId,
        },
        options,
      ),
    patchObjectMaterialFields: (
      objectId: string,
      fields: components["schemas"]["SceneMaterialParameterAssignment"][],
      options?: AuthoringWriteOptions,
    ) =>
      this.model.commitTransaction(
        {
          ...baseRevisionPayload(options),
          fields,
          kind: "patch_object_material_fields",
          object_id: objectId,
        },
        options,
      ),
    deleteObjectRegion: (
      objectId: string,
      regionId: string,
      options?: AuthoringWriteOptions,
    ) =>
      this.model.commitTransaction(
        {
          ...baseRevisionPayload(options),
          kind: "delete_object_region",
          object_id: objectId,
          region_id: regionId,
        },
        options,
      ),
    createCoupling: (
      coupling: components["schemas"]["SceneCoupling"],
      options?: AuthoringWriteOptions,
    ) =>
      this.model.commitTransaction(
        {
          ...baseRevisionPayload(options),
          coupling,
          kind: "create_coupling",
        },
        options,
      ),
    patchCoupling: (
      couplingId: string,
      patch: components["schemas"]["SceneCouplingPatch"],
      options?: AuthoringWriteOptions,
    ) =>
      this.model.commitTransaction(
        {
          ...baseRevisionPayload(options),
          coupling_id: couplingId,
          kind: "patch_coupling",
          patch,
        },
        options,
      ),
    deleteCoupling: (couplingId: string, options?: AuthoringWriteOptions) =>
      this.model.commitTransaction(
        {
          ...baseRevisionPayload(options),
          coupling_id: couplingId,
          kind: "delete_coupling",
        },
        options,
      ),
    patchRegion: (
      regionId: string,
      patch: RegionPatchRequest,
      options?: AuthoringWriteOptions,
    ) =>
      this.patchJson<SceneResource, RegionPatchRequest>(
        MODEL_REGION_PATH,
        { ...baseRevisionPayload(options), ...patch },
        options,
        { path: { region_id: regionId } },
      ),
    scene: (options?: RequestOptions) =>
      this.requestJson<SceneResource>(MODEL_SCENE_PATH, options),
    readiness: (options?: RequestOptions) =>
      this.requestJson<ModelReadinessResource>(MODEL_READINESS_PATH, options),
    physicsGraph: (options?: RequestOptions) =>
      this.requestJson<PhysicsGraphResource>(MODEL_PHYSICS_GRAPH_PATH, options),
    getScript: (options?: RequestOptions) =>
      this.requestJson<ScriptSourceResponse>(MODEL_SCRIPT_PATH, options),
    authoringScript: (options?: RequestOptions) =>
      this.requestJson<ScriptSourceResponse>(MODEL_SCRIPT_PATH, options),
    analyzeScript: (
      request: ScriptAnalyzeRequest,
      options?: RequestOptions,
    ) =>
      this.postJson<ScriptAnalyzeResponse, ScriptAnalyzeRequest>(
        MODEL_SCRIPT_ANALYZE_PATH,
        request,
        options,
      ),
    patchScript: (
      request: ScriptPatchRequest,
      options?: RequestOptions,
    ) =>
      this.postJson<ScriptPatchResponse, ScriptPatchRequest>(
        MODEL_SCRIPT_PATCH_PATH,
        request,
        options,
      ),
    applyScript: (
      request: ScriptApplyRequest,
      options?: ScriptApplyOptions,
    ) =>
      this.postJson<ScriptApplyResponse, ScriptApplyRequest>(
        MODEL_SCRIPT_APPLY_PATH,
        request,
        options,
        undefined,
        scriptAuthoringHeaders(options, this.allowLocalAuthoringPin),
      ),
    bindScript: (
      request: ScriptBindRequest,
      options?: ScriptApplyOptions,
    ) =>
      this.postJson<ScriptBindResponse, ScriptBindRequest>(
        MODEL_SCRIPT_BIND_PATH,
        request,
        options,
        undefined,
        scriptAuthoringHeaders(options, this.allowLocalAuthoringPin),
      ),
    saveScript: (
      request: ScriptSaveRequest,
      options?: RequestOptions,
    ) =>
      this.postJson<ScriptSaveResponse, ScriptSaveRequest>(
        MODEL_SCRIPT_SAVE_PATH,
        request,
        options,
      ),
    saveScriptAs: (
      request: ScriptSaveAsRequest,
      options?: RequestOptions,
    ) =>
      this.postJson<ScriptSaveAsResponse, ScriptSaveAsRequest>(
        MODEL_SCRIPT_SAVE_AS_PATH,
        request,
        options,
      ),
    restoreScript: (
      request: ScriptRestoreRequest,
      options?: ScriptApplyOptions,
    ) =>
      this.postJson<ScriptRestoreResponse, ScriptRestoreRequest>(
        MODEL_SCRIPT_RESTORE_PATH,
        request,
        options,
        undefined,
        scriptAuthoringHeaders(options, this.allowLocalAuthoringPin),
      ),
    syncAuthoringScript: (
      request: ScriptSyncRequest,
      options?: RequestOptions,
    ) =>
      this.postJson<ScriptSyncResponse, ScriptSyncRequest>(
        MODEL_SYNCS_PATH,
        request,
        options,
      ),
    study: (options?: RequestOptions) =>
      this.requestJson<StudyRuntimeResource>(MODEL_STUDY_PATH, options),
    patchStudy: (
      patch: StudyRuntimePatchRequest,
      options?: RequestOptions,
    ) =>
      this.patchJson<StudyRuntimeResource, StudyRuntimePatchRequest>(
        MODEL_STUDY_PATH,
        patch,
        options,
      ),
    universe: (options?: RequestOptions) =>
      this.requestJson<UniverseResource>(MODEL_UNIVERSE_PATH, options),
    updateUniverse: (patch: UniversePatchRequest, options?: RequestOptions) =>
      this.patchJson<UniverseResource, UniversePatchRequest>(
        MODEL_UNIVERSE_PATH,
        patch,
        options,
      ),
  };

  readonly persistence = {
    assets: {
      import: (
        request: ImportSessionAssetRequest,
        options?: RequestOptions,
      ) =>
        this.postJson<SessionAssetImportResponse, ImportSessionAssetRequest>(
          PERSISTENCE_ASSET_IMPORT_PATH,
          request,
          options,
        ),
      importFromSession: (
        request: SessionAssetImportFromSessionRequest,
        options?: RequestOptions,
      ) =>
        this.postJson<
          SessionAssetImportFromSessionResponse,
          SessionAssetImportFromSessionRequest
        >(PERSISTENCE_ASSET_IMPORT_FROM_SESSION_PATH, request, options),
    },
    checkpoints: {
      create: (request: CheckpointCreateRequest, options?: RequestOptions) =>
        this.postJson<CheckpointCreateResponse, CheckpointCreateRequest>(
          PERSISTENCE_CHECKPOINTS_PATH,
          request,
          options,
        ),
      /** 204 on success; 404 for an unknown id; 409 while still referenced. */
      delete: (checkpointId: string, options?: RequestOptions) =>
        this.deleteJson<void>(PERSISTENCE_CHECKPOINT_PATH, options, {
          path: { checkpoint_id: checkpointId },
        }),
      detail: (checkpointId: string, options?: RequestOptions) =>
        this.requestJson<CheckpointEntry>(
          PERSISTENCE_CHECKPOINT_PATH,
          options,
          { path: { checkpoint_id: checkpointId } },
        ),
      list: (options?: RequestOptions) =>
        this.requestJson<CheckpointListResource>(
          PERSISTENCE_CHECKPOINTS_PATH,
          options,
        ),
      restore: (
        checkpointId: string,
        request: CheckpointRestoreRequest,
        options?: RequestOptions,
      ) =>
        this.postJson<CheckpointRestoreResponse, CheckpointRestoreRequest>(
          PERSISTENCE_CHECKPOINT_RESTORE_PATH,
          request,
          options,
          { path: { checkpoint_id: checkpointId } },
        ),
    },
    exports: {
      create: (request: SessionExportRequest, options?: RequestOptions) =>
        this.postJson<SessionExportResponse, SessionExportRequest>(
          PERSISTENCE_EXPORTS_PATH,
          request,
          options,
        ),
    },
    fieldStates: {
      export: (
        request: FieldStateExportRequest,
        options?: RequestOptions,
      ) =>
        this.postJson<FieldStateExportResponse, FieldStateExportRequest>(
          PERSISTENCE_FIELD_STATE_EXPORTS_PATH,
          request,
          options,
        ),
      inspectImport: (
        request: FieldStateInspectRequest,
        options?: RequestOptions,
      ) =>
        this.postJson<FieldStateInspectResponse, FieldStateInspectRequest>(
          PERSISTENCE_FIELD_STATE_IMPORT_INSPECTIONS_PATH,
          request,
          options,
        ),
      import: (
        request: FieldStateImportRequest,
        options?: RequestOptions,
      ) =>
        this.postJson<FieldStateImportResponse, FieldStateImportRequest>(
          PERSISTENCE_FIELD_STATE_IMPORTS_PATH,
          request,
          options,
        ),
    },
    imports: {
      commit: (request: SessionImportCommitRequest, options?: RequestOptions) =>
        this.postJson<SessionImportCommitResponse, SessionImportCommitRequest>(
          PERSISTENCE_IMPORTS_PATH,
          request,
          options,
        ),
      inspect: (
        request: SessionImportInspectRequest,
        options?: RequestOptions,
      ) =>
        this.postJson<
          SessionImportInspectResponse,
          SessionImportInspectRequest
        >(PERSISTENCE_IMPORT_INSPECTIONS_PATH, request, options),
      uploadArchive: (
        file: File,
        options?: StreamingUploadOptions,
      ): StreamingUploadHandle<StagedSessionImportUploadResponse> => {
        const formData = new FormData();
        formData.append("file", file, file.name);
        return this.uploadMultipart<StagedSessionImportUploadResponse>(
          PERSISTENCE_IMPORTS_UPLOAD_PATH,
          formData,
          options,
        );
      },
      inspectFromPath: (
        request: SessionImportFromPathInspectRequest,
        options?: RequestOptions,
      ) =>
        this.postJson<
          SessionImportInspectResponse,
          SessionImportFromPathInspectRequest
        >(PERSISTENCE_IMPORT_INSPECTIONS_FROM_PATH_PATH, request, options),
      commitFromPath: (
        request: SessionImportFromPathCommitRequest,
        options?: RequestOptions,
      ) =>
        this.postJson<
          SessionImportCommitResponse,
          SessionImportFromPathCommitRequest
        >(PERSISTENCE_IMPORTS_FROM_PATH_PATH, request, options),
    },
    projects: {
      listRuns: (
        projectId: string,
        query: ProjectRunListQuery = {},
        options?: RequestOptions,
      ) =>
        this.requestJson<ProjectRunListResource>(
          PROJECT_RUN_SUBMIT_PATH,
          options,
          { path: { project_id: projectId }, query },
        ),
      listBatches: (
        projectId: string,
        query: ProjectBatchListQuery = {},
        options?: RequestOptions,
      ) =>
        this.requestJson<ProjectBatchListResource>(
          PROJECT_BATCHES_PATH,
          options,
          { path: { project_id: projectId }, query },
        ),
      listBatchCases: (
        projectId: string,
        batchId: string,
        query: ProjectBatchCasesQuery = {},
        options?: RequestOptions,
      ) =>
        this.requestJson<ProjectBatchCasesResource>(
          PROJECT_BATCH_CASES_PATH,
          options,
          { path: { project_id: projectId, batch_id: batchId }, query },
        ),
      commandBatch: (
        projectId: string,
        batchId: string,
        request: ProjectBatchCommandRequest,
        options?: RequestOptions,
      ) =>
        this.postJson<ProjectBatchCommandResource, ProjectBatchCommandRequest>(
          PROJECT_BATCH_COMMANDS_PATH,
          request,
          options,
          { path: { project_id: projectId, batch_id: batchId } },
        ),
      getRun: (projectId: string, runId: string, options?: RequestOptions) =>
        this.requestJson<ProjectRunResource>(
          PROJECT_RUN_PATH,
          options,
          { path: { project_id: projectId, run_id: runId } },
        ),
      studyResultState: async (result: StudyStageResult, options?: RequestOptions) => {
        const state = await this.requestJson<StudyResultStateResource>(
          PROJECT_STUDY_RESULT_STATE_PATH, options, { path: studyResultPath(result) },
        );
        return validateStudyResultState(state, result);
      },
      studyResultMagnetization: async (state: StudyResultStateResource, options?: RequestOptions) =>
        (await this.requestStudyDisplay(state, options, false)).samples,
      studyResultDisplay: (state: StudyResultStateResource, options?: RequestOptions) =>
        this.requestStudyDisplay(state, options, state.geometry.kind === "fem"),
      studyResultTopology: async (state: StudyResultStateResource, options?: RequestOptions) => {
        const geometry = state.geometry;
        if (geometry.kind !== "fem") return null;
        const binary = await this.requestBinaryResource(
          PROJECT_STUDY_RESULT_TOPOLOGY_PATH, "topology", decodeTopology,
          { signal: options?.signal, maxResponseBytes: MAX_STUDY_RESULT_BYTES },
          studyResultPath(state), undefined,
          (response) => verifyStudyResultBinary(response.headers, state),
        );
        if (binary.status !== "ready" || (binary.data.formatVersion !== 2 && binary.data.formatVersion !== 3) ||
            binary.data.nodeCount !== geometry.node_count || binary.data.elementCount !== geometry.element_count) {
          throw new Error("Saved FEM topology differs from the pinned Study state.");
        }
        return {
          ...binary.data,
          topologyFingerprint: state.topology_fingerprint,
          domainGenerationId: state.domain_generation_id,
        };
      },
      studyResultSupport: async (state: StudyResultStateResource, options?: RequestOptions) => {
        if (!state.support_available) return null;
        const binary = await this.requestBinaryResource(
          PROJECT_STUDY_RESULT_SUPPORT_PATH, "raw-bytes", (buffer) => buffer,
          { signal: options?.signal, maxResponseBytes: MAX_SAVED_SUPPORT_BYTES },
          studyResultPath(state), undefined,
          (response) => verifyStudyResultBinary(response.headers, state),
        );
        if (binary.status !== "ready") throw new Error("Saved Study magnetic support is unavailable.");
        return decodeSavedSupportBody(binary.data, state.sample_count);
      },
      studyResultScalars: async (
        result: StudyStageResult,
        start: number,
        options?: RequestOptions & { limit?: number },
      ) => {
        const limit = options?.limit ?? 50;
        if (!Number.isSafeInteger(start) || start < 0 || !Number.isSafeInteger(limit) || limit < 1 || limit > 2_048) {
          throw new Error("Saved Study scalar window must use a start >= 0 and limit between 1 and 2048.");
        }
        const window = await this.requestJson<StudyResultScalarWindow>(
          PROJECT_STUDY_RESULT_SCALARS_PATH, options, {
            path: studyResultPath(result),
            query: { start, limit },
          },
        );
        return validateStudyResultScalars(window, result);
      },
      solutionSets: (
        projectId: string,
        runId: string,
        query: SolutionSetDiscoveryPageQuery = {},
        options?: RequestOptions,
      ) => {
        const limit = query.limit ?? 25;
        if (!Number.isInteger(limit) || limit < 1 || limit > 50) {
          throw new Error("Solution discovery limit must be between 1 and 50.");
        }
        const cursor = query.cursor ?? undefined;
        if (cursor !== undefined &&
          (cursor.length > 4096 || !/^[A-Za-z0-9_-]+$/.test(cursor))) {
          throw new Error("Invalid solution discovery cursor.");
        }
        return this.requestJson<SolutionSetDiscoveryPageResource>(
          PROJECT_SOLUTION_SET_DISCOVERY_PATH,
          options,
          {
            path: {
              project_id: assertSolutionSetProjectId(projectId),
              run_id: assertSolutionSetRunId(runId),
            },
            query: { cursor, limit },
          },
        );
      },
      solutionSet: (
        projectId: string,
        runId: string,
        solutionSetId: string,
        revision: SolutionSetRevision,
        options?: RequestOptions,
      ) =>
        this.requestJson<SolutionSetResource>(
          PROJECT_SOLUTION_SET_PATH,
          options,
          {
            path: {
              project_id: assertSolutionSetProjectId(projectId),
              revision: assertSolutionSetRevision(revision),
              run_id: assertSolutionSetRunId(runId),
              solution_set_id: assertSolutionSetLogicalId(solutionSetId),
            },
          },
        ),
      solutionSetMembers: (
        projectId: string,
        runId: string,
        solutionSetId: string,
        revision: SolutionSetRevision,
        query: SolutionSetMemberPageQuery = {},
        options?: RequestOptions,
      ) =>
        this.requestJson<SolutionSetMemberPageResource>(
          PROJECT_SOLUTION_SET_MEMBERS_PATH,
          options,
          {
            path: {
              project_id: assertSolutionSetProjectId(projectId),
              revision: assertSolutionSetRevision(revision),
              run_id: assertSolutionSetRunId(runId),
              solution_set_id: assertSolutionSetLogicalId(solutionSetId),
            },
            query: normalizeSolutionSetPageQuery(query),
          },
        ),
      solutionSetArtifacts: (
        projectId: string,
        runId: string,
        solutionSetId: string,
        revision: SolutionSetRevision,
        memberId: string,
        query: SolutionSetArtifactPageQuery = {},
        options?: RequestOptions,
      ) =>
        this.requestJson<SolutionSetArtifactPageResource>(
          PROJECT_SOLUTION_SET_ARTIFACTS_PATH,
          options,
          {
            path: {
              member_id: assertSolutionSetMemberId("member id", memberId),
              project_id: assertSolutionSetProjectId(projectId),
              revision: assertSolutionSetRevision(revision),
              run_id: assertSolutionSetRunId(runId),
              solution_set_id: assertSolutionSetLogicalId(solutionSetId),
            },
            query: normalizeSolutionSetPageQuery(query),
          },
        ),
      materializedDataset: (
        projectId: string,
        runId: string,
        solutionSetId: string,
        revision: SolutionSetRevision,
        memberId: string,
        artifactId: string,
        options?: RequestOptions,
      ) =>
        this.requestJson<MaterializedDatasetResource>(
          PROJECT_MATERIALIZED_DATASET_PATH,
          options,
          {
            path: {
              project_id: assertSolutionSetProjectId(projectId),
              run_id: assertSolutionSetRunId(runId),
              solution_set_id: assertSolutionSetLogicalId(solutionSetId),
              revision: assertSolutionSetRevision(revision),
              member_id: assertMaterializedDatasetPathId("member id", memberId),
              artifact_id: assertMaterializedDatasetPathId("artifact id", artifactId),
            },
          },
        ),
      solutionScalar: (
        projectId: string,
        runId: string,
        solutionSetId: string,
        revision: SolutionSetRevision,
        memberId: string,
        artifactId: string,
        options?: RequestOptions,
      ) =>
        this.requestJson<SolutionScalarResource>(
          PROJECT_SOLUTION_SCALAR_PATH,
          options,
          {
            path: {
              project_id: assertSolutionSetProjectId(projectId),
              run_id: assertSolutionSetRunId(runId),
              solution_set_id: assertSolutionSetLogicalId(solutionSetId),
              revision: assertSolutionSetRevision(revision),
              member_id: assertMaterializedDatasetPathId("member id", memberId),
              artifact_id: assertMaterializedDatasetPathId("artifact id", artifactId),
            },
          },
        ),
      materializedDatasetSlice: async (
        dataset: MaterializedDatasetResource,
        range: MaterializedDatasetSliceRange,
        options?: RequestOptions,
      ) => {
        const result = await this.requestBinaryBytes(
          PROJECT_MATERIALIZED_DATASET_SLICE_PATH,
          { signal: options?.signal, maxResponseBytes: materializedDatasetSliceByteLimit(range) },
          {
            project_id: assertSolutionSetProjectId(dataset.project_id),
            run_id: assertSolutionSetRunId(dataset.run_id),
            solution_set_id: assertSolutionSetLogicalId(dataset.solution_set_id),
            revision: assertSolutionSetRevision(dataset.containing_solution_revision),
            member_id: assertMaterializedDatasetPathId("member id", dataset.member_id),
            artifact_id: assertMaterializedDatasetPathId("artifact id", dataset.artifact_id),
          },
          {
            schema_version: "1.0.0",
            dataset_id: dataset.dataset.dataset_id,
            dataset_revision: assertSolutionSetRevision(dataset.dataset.revision),
            sample_id: dataset.sample_id,
            item_id: dataset.item_id,
            field_id: dataset.field_id,
            expected_manifest_object_ref: dataset.manifest_object_ref,
            element_offset: range.elementOffset,
            element_count: range.elementCount,
            max_response_bytes: range.maxResponseBytes,
          },
        );
        if (result.status !== "ready") {
          throw new ControlRoomApiError("Expected a complete pinned dataset slice response", 0);
        }
        return decodeMaterializedDatasetSlice(result.data, dataset, range, options?.signal);
      },
      savedPlanar: async (
        dataset: MaterializedDatasetResource,
        geometry: SavedFieldGeometryResource,
        query: SavedPlanarQuery,
        options?: RequestOptions,
      ) => {
        validateSavedGeometry(geometry, dataset);
        const path = savedGeometryPath(dataset);
        const meta = await this.requestJson<SavedPlanarResource>(
          PROJECT_SAVED_PLANAR_META_PATH, options, { path, query },
        );
        validateSavedGeometry(meta.source, dataset);
        if (meta.source.geometry_payload.object_ref !== geometry.geometry_payload.object_ref ||
            meta.source.geometry_manifest.object_ref !== geometry.geometry_manifest.object_ref ||
            meta.reconstruction !== "tet4_linear_inspection_v1" || meta.qualification !== "not_verified" ||
            meta.resolution[0] !== query.width || meta.resolution[1] !== query.height ||
            meta.component !== query.component || !meta.request_identity ||
            !savedPlanarFrameMatches(meta, query) ||
            JSON.stringify(meta.bounds_uv_m) !== JSON.stringify([query.u_min_m, query.u_max_m, query.v_min_m, query.v_max_m]) ||
            meta.occupancy_encoding !== "uint8.planar_occupancy.v1") {
          throw new ControlRoomApiError("Saved planar source or request identity mismatch", 0);
        }
        const read = async (route: OpenApiV2Path) => {
          const result = await this.requestBinaryResource(route, "raw-bytes", buffer => buffer,
            { signal: options?.signal, maxResponseBytes: Number(query.max_response_bytes) }, path, query,
            response => {
              if (response.headers.get("x-fullmag-planar-identity") !== meta.request_identity) {
                throw new ControlRoomApiError("Saved planar binary identity mismatch", 0);
              }
            });
          if (result.status !== "ready") throw new ControlRoomApiError("Saved planar body is incomplete", 0);
          return result.data;
        };
        const [scalarBody, vectorBody, maskBody] = await Promise.all([
          read(PROJECT_SAVED_PLANAR_SCALAR_PATH), read(PROJECT_SAVED_PLANAR_VECTORS_PATH),
          read(PROJECT_SAVED_PLANAR_OCCUPANCY_PATH),
        ]);
        const scalar = decodeFieldVector(scalarBody);
        const vectors = decodeFieldVector(vectorBody);
        const mask = new Uint8Array(maskBody);
        const count = query.width * query.height;
        if (scalar.nComp !== 1 || vectors.nComp !== 3 || scalar.pointCount !== count ||
            vectors.pointCount !== count || mask.length !== count ||
            scalar.grid[0] !== query.width || scalar.grid[1] !== query.height ||
            vectors.grid[0] !== query.width || vectors.grid[1] !== query.height ||
            mask.some(value => value > 4)) {
          throw new ControlRoomApiError("Saved planar raster layout mismatch", 0);
        }
        for (let index = 0; index < count; index += 1) {
          if (mask[index] === 0 && (!Number.isFinite(scalar.values[index]) ||
              ![0, 1, 2].every(axis => Number.isFinite(vectors.values[index * 3 + axis])))) {
            throw new ControlRoomApiError("Saved planar occupied sample is nonfinite", 0);
          }
        }
        this.requireApiInstanceCurrent();
        return { meta, scalar: scalar.values, vectors: vectors.values, mask };
      },
      savedFieldGeometry: async (
        dataset: MaterializedDatasetResource,
        options?: RequestOptions,
        query: SavedFieldGeometryQuery = {},
      ) => {
        const geometry = await this.requestJson<SavedFieldGeometryResource>(
          PROJECT_SAVED_FIELD_GEOMETRY_PATH, options, { path: savedGeometryPath(dataset), query },
        );
        return validateSavedGeometry(geometry, dataset);
      },
      savedFieldTopology: async (
        dataset: MaterializedDatasetResource,
        geometry: SavedFieldGeometryResource,
        options?: RequestOptions,
      ) => {
        validateSavedGeometry(geometry, dataset);
        if (geometry.topology_binary_byte_length == null || geometry.topology_binary_sha256 == null) {
          return null;
        }
        const limit = savedTopologyByteLimit(geometry);
        const result = await this.requestBinaryBytes(
          PROJECT_SAVED_FIELD_TOPOLOGY_PATH,
          { signal: options?.signal, maxResponseBytes: limit },
          savedGeometryPath(dataset), savedGeometryBinaryQuery(geometry, limit),
        );
        if (result.status === "not-applicable") return null;
        if (result.status !== "ready") throw new ControlRoomApiError("Expected a complete pinned topology body", 0);
        await verifySavedTopologyBody(result.data, geometry, options?.signal);
        this.requireApiInstanceCurrent();
        const topology = await this.binaryDecodeScheduler({
          buffer: result.data,
          decodeInline: decodeTopology,
          kind: "topology",
          path: PROJECT_SAVED_FIELD_TOPOLOGY_PATH,
          signal: options?.signal,
        });
        this.requireApiInstanceCurrent();
        if (geometry.topology_binary_schema !== `fullmag.binary.fem_mesh_topology.v${topology.formatVersion}` ||
            String(topology.nodeCount) !== geometry.node_count ||
            String(topology.cellCount) !== geometry.cell_count || String(topology.facetCount) !== geometry.facet_count) {
          throw new ControlRoomApiError("Pinned topology extents differ from saved geometry", 0);
        }
        return topology;
      },
      savedFieldSupport: async (
        dataset: MaterializedDatasetResource,
        geometry: SavedFieldGeometryResource,
        options?: RequestOptions,
      ) => {
        validateSavedGeometry(geometry, dataset);
        if (geometry.support_binary_byte_length == null || geometry.support_binary_sha256 == null) {
          return null;
        }
        const identity = { nodeCount: geometry.node_count, byteLength: geometry.support_binary_byte_length, sha256: geometry.support_binary_sha256 };
        const limit = savedSupportByteLimit(identity);
        const result = await this.requestBinaryBytes(
          PROJECT_SAVED_FIELD_SUPPORT_PATH,
          { signal: options?.signal, maxResponseBytes: limit },
          savedGeometryPath(dataset), savedGeometryBinaryQuery(geometry, limit),
        );
        if (result.status === "not-applicable") return null;
        if (result.status !== "ready") throw new ControlRoomApiError("Expected a complete pinned support body", 0);
        const support = await decodeSavedSupport(result.data, identity, options?.signal);
        this.requireApiInstanceCurrent();
        let active = 0;
        for (const byte of support.bits) {
          let remaining = byte;
          while (remaining !== 0) { remaining &= remaining - 1; active += 1; }
        }
        if (String(active) !== geometry.active_node_count) throw new ControlRoomApiError("Pinned support active count mismatch", 0);
        return support;
      },
      create: (request: ProjectCreateRequest, options?: RequestOptions) =>
        this.postJson<ProjectDocumentResource, ProjectCreateRequest>(
          PERSISTENCE_PROJECTS_PATH,
          request,
          options,
        ),
      open: (request: ProjectArchiveRequest, options?: RequestOptions) =>
        this.postJson<ProjectDocumentResource, ProjectArchiveRequest>(
          PERSISTENCE_PROJECT_OPEN_PATH,
          request,
          options,
        ),
      openPath: (
        request: ServerProjectOpenPathRequest,
        options?: RequestOptions,
      ) =>
        this.postJson<ServerProjectDocumentResource, ServerProjectOpenPathRequest>(
          PERSISTENCE_PROJECT_OPEN_PATH_PATH,
          request,
          options,
        ),
      saveToServer: (
        request: ProjectServerSaveRequest,
        options?: RequestOptions,
      ) =>
        this.postJson<ProjectServerSaveResource, ProjectServerSaveRequest>(
          PERSISTENCE_PROJECT_SAVE_PATH,
          request,
          options,
        ),
      recordOutcomeOnServer: (
        request: ProjectServerRecordOutcomeRequest,
        options?: RequestOptions,
      ) =>
        this.postJson<
          ProjectServerSaveResource,
          ProjectServerRecordOutcomeRequest
        >(PERSISTENCE_PROJECT_RECORD_OUTCOME_PATH, request, options),
      uploadArchive: (
        file: File,
        options: ServerProjectUploadOptions = {},
      ): StreamingUploadHandle<ServerProjectUploadResponse> => {
        const formData = new FormData();
        if (options.targetDir !== undefined && options.targetDir.length > 0) {
          formData.append("target_dir", options.targetDir);
        }
        if (options.open !== undefined) {
          formData.append("open", options.open ? "true" : "false");
        }
        const normalizedPolicy = normalizeUploadConflictPolicy(
          options.conflictPolicy,
        );
        if (normalizedPolicy) {
          formData.append("conflict_policy", normalizedPolicy);
        }
        formData.append("file", file, file.name);
        return this.uploadMultipart<ServerProjectUploadResponse>(
          PERSISTENCE_PROJECT_UPLOAD_PATH,
          formData,
          options,
        );
      },
      downloadArchive: (
        query: ServerProjectDownloadQuery,
        options?: BinaryDownloadOptions,
      ) =>
        this.downloadBinaryToDevice(PERSISTENCE_PROJECT_DOWNLOAD_PATH, {
          ...options,
          fallbackFileName:
            options?.fallbackFileName ??
            (query.path ? query.path.split(/[\\/]/).pop() : undefined) ??
            "fullmag-project.fms",
          query: {
            ...(query.path ? { path: query.path } : {}),
            ...(query.workspace_item_id
              ? { workspace_item_id: query.workspace_item_id }
              : {}),
          },
        }),
      /**
       * Executes the supplied script in the Python helper (the request must
       * carry `consent.executed_by_user: true`) and returns a project with the
       * script embedded plus a fidelity verdict.
       */
      fromScript: (request: ProjectFromScriptRequest, options?: RequestOptions) =>
        this.postJson<ProjectFromScriptResource, ProjectFromScriptRequest>(
          PERSISTENCE_PROJECT_FROM_SCRIPT_PATH,
          request,
          options,
        ),
      authoringUpdate: (request: ProjectAuthoringUpdateRequest, options?: RequestOptions) =>
        this.postJson<ProjectDocumentResource, ProjectAuthoringUpdateRequest>(
          PERSISTENCE_PROJECT_AUTHORING_PATH,
          request,
          options,
        ),
      submitBatch: (
        projectId: string,
        request: ProjectBatchSubmitRequest,
        options?: RequestOptions,
      ) =>
        this.postJson<ProjectBatchSubmitResource, ProjectBatchSubmitRequest>(
          PROJECT_BATCHES_PATH,
          request,
          options,
          { path: { project_id: projectId } },
        ),
      submitRun: (
        projectId: string,
        request: ProjectRunSubmitRequest,
        options?: RequestOptions,
      ) =>
        this.postJson<ProjectRunSubmitResource, ProjectRunSubmitRequest>(
          PROJECT_RUN_SUBMIT_PATH,
          request,
          options,
          { path: { project_id: projectId } },
        ),
      materializeRun: (
        projectId: string,
        runId: string,
        options?: RequestOptions,
      ) =>
        this.postJson<ProjectRunMaterializationResource, undefined>(
          PROJECT_RUN_MATERIALIZATION_PATH,
          undefined,
          options,
          { path: { project_id: projectId, run_id: runId } },
        ),
      cancelRunTask: (
        projectId: string,
        runId: string,
        taskId: string,
        request: ProjectRunTaskCancellationRequest,
        options?: RequestOptions,
      ) =>
        this.postJson<
          ProjectRunTaskCancellationResource,
          ProjectRunTaskCancellationRequest
        >(
          PROJECT_RUN_TASK_CANCELLATION_PATH,
          request,
          options,
          {
            path: {
              project_id: projectId,
              run_id: runId,
              task_id: taskId,
            },
          },
        ),
      retryRunTask: (
        projectId: string,
        runId: string,
        taskId: string,
        request: ProjectRunTaskRetryRequest,
        options?: RequestOptions,
      ) =>
        this.postJson<ProjectRunTaskRetryResource, ProjectRunTaskRetryRequest>(
          PROJECT_RUN_TASK_RETRY_PATH,
          request,
          options,
          {
            path: {
              project_id: projectId,
              run_id: runId,
              task_id: taskId,
            },
          },
        ),
    },
  };

  readonly simulation = {
    currentRun: (options?: RequestOptions) =>
      this.requestJson<CurrentRunResource>(
        SIMULATION_RUN_CURRENT_PATH,
        options,
      ),
    preparation: (options?: RequestOptions) =>
      this.requestJson<SimulationPreparationResource>(
        SIMULATION_PREPARATION_PATH,
        options,
      ),
    stageRecovery: {
      current: (options?: RequestOptions) =>
        this.requestJson<StageRecoveryResource>(
          SIMULATION_STAGE_RECOVERY_PATH,
          options,
        ),
      retry: (
        request: StageRecoveryRetryRequest,
        options?: RequestOptions,
      ) =>
        this.postJson<StageRecoveryRetryResource, StageRecoveryRetryRequest>(
          SIMULATION_STAGE_RECOVERY_RETRY_PATH,
          request,
          options,
        ),
    },
    materializePreparation: (
      request: LivePreparationMaterializationRequest,
      options?: RequestOptions,
    ) =>
      this.postJson<
        LivePreparationMaterializationResource,
        LivePreparationMaterializationRequest
      >(
        SIMULATION_PREPARATION_MATERIALIZATION_PATH,
        request,
        options,
      ),
    objects: {
      metrics: (objectId: string, options?: RequestOptions) =>
        this.requestJson<ObjectMetricsResource>(
          SIMULATION_OBJECT_METRICS_PATH,
          options,
          { path: { object_id: objectId } },
        ),
    },
    run: (runId: string, options?: RequestOptions) =>
      this.requestJson<CurrentRunResource>(
        SIMULATION_RUN_PATH,
        options,
        { path: { run_id: runId } },
      ),
    stages: {
      execution: (options?: RequestOptions) =>
        this.requestOptionalJson<StageExecutionResource>(
          SIMULATION_STAGES_EXECUTION_PATH,
          options,
        ),
      results: (query: StudyStageResultsQuery = {}, options?: RequestOptions) =>
        this.requestJson<StudyStageResultsResource>(
          SIMULATION_STAGES_RESULTS_PATH,
          options,
          { query },
        ),
      hysteresis: {
        plan: (stageId: string, options?: RequestOptions) =>
          this.requestJson<HysteresisStagePlanSchema>(
            SIMULATION_STAGE_HYSTERESIS_PLAN_PATH,
            options,
            { path: { stage_id: stageId } },
          ),
        protocol: (stageId: string, options?: RequestOptions) =>
          this.requestJson<HysteresisProtocolSchema>(
            SIMULATION_STAGE_HYSTERESIS_PROTOCOL_PATH,
            options,
            { path: { stage_id: stageId } },
          ),
        saturation: (stageId: string, options?: RequestOptions) =>
          this.requestJson<HysteresisStageSaturationSchema>(
            SIMULATION_STAGE_HYSTERESIS_SATURATION_PATH,
            options,
            { path: { stage_id: stageId } },
          ),
        orientation: (stageId: string, options?: RequestOptions) =>
          this.requestJson<HysteresisOrientationSchema>(
            SIMULATION_STAGE_HYSTERESIS_ORIENTATION_PATH,
            options,
            { path: { stage_id: stageId } },
          ),
        settlePipeline: (stageId: string, options?: RequestOptions) =>
          this.requestJson<HysteresisSettlePipelineSchema>(
            SIMULATION_STAGE_HYSTERESIS_SETTLE_PIPELINE_PATH,
            options,
            { path: { stage_id: stageId } },
          ),
        executionTree: (
          stageId: string,
          query?: HysteresisExecutionTreeQuery,
          options?: RequestOptions,
        ) =>
          this.requestJson<HysteresisExecutionTreeResource>(
            SIMULATION_STAGE_HYSTERESIS_EXECUTION_TREE_PATH,
            options,
            { path: { stage_id: stageId }, query },
          ),
        progress: (stageId: string, options?: RequestOptions) =>
          this.requestJson<HysteresisProgressSchema>(
            SIMULATION_STAGE_HYSTERESIS_PROGRESS_PATH,
            options,
            { path: { stage_id: stageId } },
          ),
      },
    },
    solver: {
      energies: {
        current: (options?: RequestOptions) =>
          this.requestOptionalJson<SolverEnergyCurrentResource>(
            SIMULATION_SOLVER_ENERGIES_CURRENT_PATH,
            options,
          ),
        history: (limit?: number, options?: RequestOptions) =>
          this.requestJson<SolverEnergyHistoryResource>(
            SIMULATION_SOLVER_ENERGIES_HISTORY_PATH,
            options,
            limit === undefined ? undefined : { query: { limit } },
          ),
      },
      status: (options?: RequestOptions) =>
        this.requestJson<SolverStatusResource>(
          SIMULATION_SOLVER_STATUS_PATH,
          options,
        ),
    },
  };

  readonly visualization = {
    display: (options?: RequestOptions) =>
      this.requestJson<DisplaySelection>(VISUALIZATION_DISPLAY_PATH, options),
    replaceDisplay: (display: DisplaySelection, options?: RequestOptions) =>
      this.putJson<DisplaySelection, DisplaySelection>(
        VISUALIZATION_DISPLAY_PATH,
        display,
        options,
      ),
    ack: (ack: VisualizationClientAckRequest, options?: RequestOptions) =>
      this.postJson<VisualizationClientAckEntry, VisualizationClientAckRequest>(
        VISUALIZATION_CLIENT_ACKS_PATH,
        ack,
        options,
      ),
    acks: (options?: RequestOptions) =>
      this.requestJson<VisualizationClientAckResource>(
        VISUALIZATION_CLIENT_ACKS_PATH,
        options,
      ),
    modeComposition: {
      active: (options?: RequestOptions) =>
        this.requestJson<ModeCompositionResource>(
          VISUALIZATION_MODE_COMPOSITION_ACTIVE_PATH,
          options,
        ),
      patch: (patch: ModeCompositionPatch, options?: RequestOptions) =>
        this.patchJson<ModeCompositionResource, ModeCompositionPatch>(
          VISUALIZATION_MODE_COMPOSITION_ACTIVE_PATH,
          patch,
          options,
        ),
    },
    patch: (patch: VisualizationStatePatch, options?: RequestOptions) =>
      this.patchJson<VisualizationStateResource, VisualizationStatePatch>(
        VISUALIZATION_STATE_PATH,
        patch,
        options,
      ),
    patchWithResponseIdentity: (
      patch: VisualizationStatePatch,
      options?: RequestOptions,
    ) =>
      this.patchJsonWithResponseIdentity<
        VisualizationStateResource,
        VisualizationStatePatch
      >(VISUALIZATION_STATE_PATH, patch, options),
    state: (options?: RequestOptions) =>
      this.requestJson<VisualizationStateResource>(
        VISUALIZATION_STATE_PATH,
        options,
      ),
    replaceState: (
      replacement: VisualizationStateResource,
      options?: RequestOptions,
    ) =>
      this.putJson<VisualizationStateResource, VisualizationStateResource>(
        VISUALIZATION_STATE_PATH,
        replacement,
        options,
      ),
  };

  readonly fs: ServerFsApi = createServerFsApi(this.createServerFsTransport());

  readonly sessionFiles: SessionFilesApi = createSessionFilesApi(
    this.createServerFsTransport(),
  );

  get persistenceProjects() {
    return this.persistence.projects;
  }

  private createServerFsTransport(): ServerFsTransport {
    return {
      requestJson: (path, options, params) =>
        this.requestJson(path as OpenApiV2Path, options, params),
      postJson: (path, body, options, params) =>
        this.postJson(path as OpenApiV2Path, body, options, params),
      deleteJson: (path, options, params) =>
        this.deleteJson(path as OpenApiV2Path, options, params),
      uploadMultipart: (path, formData, options) =>
        this.uploadMultipart(path, formData, options),
      downloadBinaryToDevice: (path, options) =>
        this.downloadBinaryToDevice(path, options),
      fetchAuthenticatedBlob: (path, options) =>
        this.fetchAuthenticatedBlob(path, options),
    };
  }

  constructor({
    allowLocalAuthoringPin,
    allowLocalBridgeCapability,
    authToken = null,
    credentialsMode,
    baseUrl,
    expectedApiInstance = resolveApiInstancePin(),
    binaryDecodeScheduler = createBinaryDecodeScheduler(),
    defaultTimeoutMs,
    diagnostics,
    fetchImpl,
    getDiagnosticSessionScope = () => null,
    subscribeSessionScope,
    maxGetRetries = 2,
    retryDelayMs = 100,
    requestIdFactory = createRequestId,
    sessionId = null,
  }: ControlRoomApiOptions = {}) {
    this.baseUrl = resolveBaseUrl(baseUrl);
    this.allowLocalAuthoringPin = resolveAllowLocalAuthoringPin(
      allowLocalAuthoringPin,
      this.baseUrl,
      baseUrl,
    );
    this.allowLocalBridgeCapability = resolveAllowLocalBridgeCapability(
      allowLocalBridgeCapability,
      this.baseUrl,
      baseUrl,
    );
    this.activeSessionId = sanitizeSessionIdOption(sessionId);
    this.authToken = normalizeAuthTokenOption(authToken);
    this.credentialsMode = credentialsMode;
    this.resourceCacheScope = `${this.baseUrl}::${this.activeSessionId ?? "default"}::${createRequestId()}`;
    if (expectedApiInstance !== null && !isApiInstanceId(expectedApiInstance)) {
      throw new ControlRoomApiError("Invalid API instance pin", 0, null, "API_INSTANCE_MISMATCH");
    }
    this.expectedApiInstance = expectedApiInstance;
    this.binaryDecodeScheduler = binaryDecodeScheduler;
    this.defaultTimeoutMs = defaultTimeoutMs;
    this.requestDiagnostics = diagnostics ?? null;
    this.hasCustomFetchImpl = fetchImpl !== undefined;
    this.fetchImpl = fetchImpl ?? resolveDefaultFetch();
    this.getDiagnosticSessionScope = getDiagnosticSessionScope;
    this.externalSubscribeSessionScope = subscribeSessionScope;
    this.maxGetRetries = maxGetRetries;
    this.retryDelayMs = retryDelayMs;
    this.requestIdFactory = requestIdFactory;
    this.transport = createOpenApiV2Transport({
      baseUrl: this.baseUrl,
      fetch: (input: Request, init?: RequestInit) =>
        this.executeOpenApiFetch(input, init),
    });
  }

  getBaseUrl(): string {
    return this.baseUrl;
  }

  isLocalAuthoringPinAllowed(): boolean {
    return this.allowLocalAuthoringPin;
  }

  isLocalBridgeCapabilityAllowed(): boolean {
    return this.allowLocalBridgeCapability;
  }

  /**
   * Resolves the effective Bearer token for this client: returns an explicit
   * `authToken` immediately, or (only for local bridged desktop clients)
   * lazily queries Tauri IPC `local_window_bridge_capability` scoped to this
   * client's exact `baseUrl` origin and caches the token in memory only.
   */
  resolveAuthToken(): Promise<string | null> {
    if (this.authToken) {
      return Promise.resolve(this.authToken);
    }
    return this.resolveLocalBridgeCapabilityToken();
  }

  private resolveLocalBridgeCapabilityToken(): Promise<string | null> {
    if (!this.allowLocalBridgeCapability || this.authToken) {
      return Promise.resolve(null);
    }
    if (this.localBridgeCapabilityPromise !== null) {
      return this.localBridgeCapabilityPromise;
    }
    if (typeof window === "undefined" || typeof window.__TAURI__?.core?.invoke !== "function") {
      return Promise.resolve(null);
    }
    const lookup = resolveLocalWindowBridgeCapability(this.baseUrl);
    this.localBridgeCapabilityPromise = lookup;
    return lookup;
  }

  getActiveSessionId(): string | null {
    return this.activeSessionId;
  }

  getActiveSessionGeneration(): number {
    return this.activeSessionGeneration;
  }

  private isSessionScopeKeyRetired(requestedScopeKey: string): boolean {
    if (this.retiredSessionScopeKeys.has(requestedScopeKey)) {
      return true;
    }
    if (this.retiredReplacedSessions.length === 0) {
      return false;
    }
    const parsed = parseSessionScopeKeyIdentity(requestedScopeKey);
    if (!parsed) {
      return false;
    }
    return this.retiredReplacedSessions.some(
      (entry) =>
        entry.sessionId === parsed.sessionId &&
        entry.requestScopeEpoch === parsed.requestScopeEpoch,
    );
  }

  setActiveSessionId(sessionId: string | null): void {
    const normalized = sanitizeSessionIdOption(sessionId);
    if (this.activeSessionId === normalized) {
      return;
    }
    this.activeSessionId = normalized;
    this.activeSessionGeneration += 1;
    for (const listener of this.sessionListeners) {
      listener(normalized);
    }
    this.notifySessionScopeListenersIfChanged();
  }

  subscribeActiveSessionId(
    listener: (sessionId: string | null) => void,
  ): () => void {
    this.sessionListeners.add(listener);
    return () => {
      this.sessionListeners.delete(listener);
    };
  }

  getSessionScopeKey(): string | null {
    return this.explicitSessionScopeKey ?? (this.getDiagnosticSessionScope()?.trim() || null);
  }

  setSessionScopeKey(scopeKey: string | null): void {
    const normalized = scopeKey?.trim() || null;
    if (this.explicitSessionScopeKey === normalized) {
      return;
    }
    this.explicitSessionScopeKey = normalized;
    this.notifySessionScopeListenersIfChanged();
  }

  subscribeSessionScope(
    listener: (scopeKey: string | null) => void,
  ): () => void {
    if (this.sessionScopeListeners.size === 0) {
      this.lastNotifiedSessionScopeKey = this.getSessionScopeKey();
      if (this.externalSubscribeSessionScope && this.externalSessionScopeUnsubscribe === null) {
        this.externalSessionScopeUnsubscribe = this.externalSubscribeSessionScope(() => {
          this.notifySessionScopeListenersIfChanged();
        });
      }
    }
    this.sessionScopeListeners.add(listener);
    return () => {
      this.sessionScopeListeners.delete(listener);
      if (this.sessionScopeListeners.size === 0 && this.externalSessionScopeUnsubscribe !== null) {
        this.externalSessionScopeUnsubscribe();
        this.externalSessionScopeUnsubscribe = null;
        this.lastNotifiedSessionScopeKey = undefined;
      }
    };
  }

  private notifySessionScopeListenersIfChanged(): void {
    if (this.sessionScopeListeners.size === 0) {
      return;
    }
    const nextScopeKey = this.getSessionScopeKey();
    if (this.lastNotifiedSessionScopeKey === nextScopeKey) {
      return;
    }
    this.lastNotifiedSessionScopeKey = nextScopeKey;
    for (const listener of [...this.sessionScopeListeners]) {
      listener(nextScopeKey);
    }
  }

  getAuthToken(): string | null {
    return this.authToken;
  }

  /**
   * Updates the runtime Bearer token in memory (e.g. after same-origin
   * `RemoteAuthGate` sign-in or sign-out) without recreating the kernel.
   */
  setAuthToken(token: string | null): void {
    const normalized = normalizeAuthTokenOption(token);
    if (this.authToken === normalized) {
      return;
    }
    this.authToken = normalized;
    this.localBridgeCapabilityPromise = null;
    for (const listener of [...this.authTokenListeners]) {
      listener(normalized);
    }
  }

  subscribeAuthToken(listener: (token: string | null) => void): () => void {
    this.authTokenListeners.add(listener);
    return () => {
      this.authTokenListeners.delete(listener);
    };
  }

  private buildRequestUrl(
    path: string,
    pathParams?: Record<string, string>,
    query?: AuthenticatedQueryParams,
  ): string {
    let resolved = this.rewritePath(path);
    if (pathParams) {
      for (const [key, value] of Object.entries(pathParams)) {
        resolved = resolved.replace(`{${key}}`, encodeURIComponent(value));
      }
    }
    const search = new URLSearchParams();
    if (query) {
      for (const [key, value] of Object.entries(query)) {
        if (value === undefined || value === null) continue;
        search.set(key, String(value));
      }
    }
    const queryString = search.toString();
    const suffix = queryString.length > 0 ? `?${queryString}` : "";
    return `${this.baseUrl}${resolved}${suffix}`;
  }

  async fetchAuthenticatedResponse(
    path: string,
    options: AuthenticatedBinaryFetchOptions = {},
  ): Promise<Response> {
    const url = this.buildRequestUrl(path, options.pathParams, options.query);
    const headers = new Headers(sessionScopeHeaders(options));
    headers.set(API_CONTRACT_VERSION_HEADER, EXPECTED_API_CONTRACT_VERSION);
    const response = await this.executeFetchRequest(
      url,
      "GET",
      {
        cache: "no-store",
        headers,
        signal: options.signal,
      },
      new Set(),
      true,
    );
    this.requireApiInstanceCurrent();
    if (!response.ok) {
      const requestId = response.headers.get("x-request-id");
      const text = await response.text().catch(() => "");
      let parsed: ParsedOpenApiError = {
        code: null,
        details: null,
        message: `Request failed with status ${response.status}`,
      };
      if (text) {
        try {
          parsed = parseOpenApiError(JSON.parse(text), response.status);
        } catch {
          parsed = parseOpenApiError(text, response.status);
        }
      }
      throw new ControlRoomApiError(
        parsed.message,
        response.status,
        requestId,
        parsed.code,
        parsed.details,
      );
    }
    return response;
  }

  fetchAuthenticatedBlob(
    path: string,
    options?: AuthenticatedBinaryFetchOptions,
  ): Promise<AuthenticatedBlobResult> {
    return performAuthenticatedBlobFetch(this, path, options);
  }

  downloadBinaryToDevice(
    path: string,
    options?: BinaryDownloadOptions & {
      readonly pathParams?: Record<string, string>;
      readonly query?: AuthenticatedQueryParams;
    },
  ): Promise<BinaryDownloadResult> {
    return performAuthenticatedBinaryDownload(this, path, options);
  }

  uploadMultipart<T>(
    path: string,
    formData: FormData,
    options: StreamingUploadOptions = {},
  ): StreamingUploadHandle<T> {
    let activeXhr: XMLHttpRequest | null = null;
    let fetchAbortController: AbortController | null = null;
    let aborted = false;

    const triggerAbort = () => {
      if (aborted) return;
      aborted = true;
      if (activeXhr) {
        activeXhr.abort();
      }
      if (fetchAbortController) {
        fetchAbortController.abort();
      }
    };

    if (options.signal) {
      if (options.signal.aborted) {
        aborted = true;
      } else {
        options.signal.addEventListener("abort", triggerAbort, { once: true });
      }
    }

    const promise = (async (): Promise<T> => {
      if (aborted) {
        throw new DOMException("Aborted", "AbortError");
      }
      this.requireApiInstanceCurrent();

      const url = this.buildRequestUrl(path);
      const requestId = this.requestIdFactory();
      const scopeHeaders = sessionScopeHeaders({
        sessionScopeKey: options.sessionScopeKey ?? undefined,
      });
      const requestedSessionScopeKey = scopeHeaders[FULLMAG_SESSION_SCOPE_HEADER];
      if (
        requestedSessionScopeKey &&
        this.isSessionScopeKeyRetired(requestedSessionScopeKey)
      ) {
        throw new DOMException(
          "session scope retired after current-session replacement",
          "AbortError",
        );
      }

      const bridgeToken =
        this.authToken === null
          ? await this.resolveLocalBridgeCapabilityToken()
          : null;
      if (aborted) {
        throw new DOMException("Aborted", "AbortError");
      }
      this.requireApiInstanceCurrent();

      const effectiveAuthToken =
        bridgeToken && sameApiOrigin(url, this.baseUrl)
          ? bridgeToken
          : this.authToken;
      const diagnosticPath = pathFromUrl(url);
      const sessionScopeKey =
        requestedSessionScopeKey ?? this.getSessionScopeKey();
      const started = Date.now();

      this.requestDiagnostics?.record({
        byteLength: null,
        channel: "http",
        contentType: "multipart/form-data",
        detail: "multipart upload",
        direction: "tx",
        durationMs: null,
        etag: null,
        method: "POST",
        outcome: "sent",
        path: diagnosticPath,
        requestId,
        resourceKey: diagnosticPath,
        sessionScopeKey,
        status: null,
      });

      if (typeof XMLHttpRequest === "function") {
        return await new Promise<T>((resolve, reject) => {
          if (aborted) {
            reject(new DOMException("Aborted", "AbortError"));
            return;
          }
          const xhr = new XMLHttpRequest();
          activeXhr = xhr;
          xhr.open("POST", url, true);
          xhr.withCredentials = this.credentialsMode === "include";
          xhr.setRequestHeader(
            API_CONTRACT_VERSION_HEADER,
            EXPECTED_API_CONTRACT_VERSION,
          );
          xhr.setRequestHeader("x-request-id", requestId);
          if (this.expectedApiInstance) {
            xhr.setRequestHeader(API_INSTANCE_HEADER, this.expectedApiInstance);
          }
          if (requestedSessionScopeKey) {
            xhr.setRequestHeader(
              FULLMAG_SESSION_SCOPE_HEADER,
              requestedSessionScopeKey,
            );
          }
          if (effectiveAuthToken) {
            xhr.setRequestHeader("Authorization", `Bearer ${effectiveAuthToken}`);
          }

          if (xhr.upload && options.onProgress) {
            const onProgress = options.onProgress;
            xhr.upload.onprogress = (event) => {
              const total =
                event.lengthComputable && event.total > 0 ? event.total : null;
              const fraction =
                total !== null
                  ? Math.max(0, Math.min(1, event.loaded / total))
                  : null;
              onProgress({
                fraction,
                loaded: event.loaded,
                total,
              });
            };
          }

          xhr.onload = () => {
            activeXhr = null;
            const status = xhr.status;
            const responseRequestId =
              xhr.getResponseHeader("x-request-id") ?? requestId;
            const observedApiInstance =
              xhr.getResponseHeader(API_INSTANCE_HEADER)?.trim() || null;
            if (
              this.expectedApiInstance &&
              status < 500 &&
              observedApiInstance !== this.expectedApiInstance
            ) {
              this.apiInstanceMismatch = true;
              reject(
                new ControlRoomApiError(
                  "API instance changed; reopen Fullmag",
                  409,
                  responseRequestId,
                  "API_INSTANCE_MISMATCH",
                ),
              );
              return;
            }
            const ok = status >= 200 && status < 300;
            this.requestDiagnostics?.record({
              byteLength: xhr.responseText ? xhr.responseText.length : null,
              channel: "http",
              contentType: xhr.getResponseHeader("content-type"),
              detail: ok ? "multipart upload completed" : `HTTP ${status}`,
              direction: "rx",
              durationMs: Date.now() - started,
              etag: null,
              method: "POST",
              outcome: ok ? "ok" : "error",
              path: diagnosticPath,
              requestId: responseRequestId,
              resourceKey: diagnosticPath,
              sessionScopeKey,
              status,
            });
            const rawText = xhr.responseText ?? "";
            if (!ok) {
              let parsed: ParsedOpenApiError = {
                code: null,
                details: null,
                message: `Request failed with status ${status}`,
              };
              if (rawText) {
                try {
                  parsed = parseOpenApiError(JSON.parse(rawText), status);
                } catch {
                  parsed = parseOpenApiError(rawText, status);
                }
              }
              reject(
                new ControlRoomApiError(
                  parsed.message,
                  status,
                  responseRequestId,
                  parsed.code,
                  parsed.details,
                ),
              );
              return;
            }
            if (!rawText) {
              resolve(undefined as T);
              return;
            }
            try {
              resolve(JSON.parse(rawText) as T);
            } catch {
              reject(
                new ControlRoomApiError(
                  "Upload response was not valid JSON",
                  status,
                  responseRequestId,
                ),
              );
            }
          };

          xhr.onerror = () => {
            activeXhr = null;
            this.requestDiagnostics?.record({
              byteLength: null,
              channel: "http",
              contentType: null,
              detail: "multipart upload network error",
              direction: "rx",
              durationMs: Date.now() - started,
              etag: null,
              method: "POST",
              outcome: "network-error",
              path: diagnosticPath,
              requestId,
              resourceKey: diagnosticPath,
              sessionScopeKey,
              status: null,
            });
            reject(
              new ControlRoomApiError(
                API_UNAVAILABLE_MESSAGE,
                0,
                requestId,
                API_UNAVAILABLE_CODE,
              ),
            );
          };

          xhr.onabort = () => {
            activeXhr = null;
            this.requestDiagnostics?.record({
              byteLength: null,
              channel: "http",
              contentType: null,
              detail: "multipart upload aborted",
              direction: "rx",
              durationMs: Date.now() - started,
              etag: null,
              method: "POST",
              outcome: "aborted",
              path: diagnosticPath,
              requestId,
              resourceKey: diagnosticPath,
              sessionScopeKey,
              status: null,
            });
            reject(new DOMException("Aborted", "AbortError"));
          };

          xhr.send(formData);
        });
      }

      fetchAbortController = new AbortController();
      const headers = new Headers(scopeHeaders);
      headers.set(API_CONTRACT_VERSION_HEADER, EXPECTED_API_CONTRACT_VERSION);
      const response = await this.executeFetchRequest(
        url,
        "POST",
        {
          body: formData,
          cache: "no-store",
          headers,
          signal: fetchAbortController.signal,
        },
        new Set(),
        false,
      );
      this.requireApiInstanceCurrent();
      const text = await response.text();
      if (!response.ok) {
        let parsed: ParsedOpenApiError = {
          code: null,
          details: null,
          message: `Request failed with status ${response.status}`,
        };
        if (text) {
          try {
            parsed = parseOpenApiError(JSON.parse(text), response.status);
          } catch {
            parsed = parseOpenApiError(text, response.status);
          }
        }
        throw new ControlRoomApiError(
          parsed.message,
          response.status,
          response.headers.get("x-request-id") ?? requestId,
          parsed.code,
          parsed.details,
        );
      }
      return (text ? JSON.parse(text) : undefined) as T;
    })().finally(() => {
      options.signal?.removeEventListener("abort", triggerAbort);
    });

    return {
      abort: triggerAbort,
      promise,
    };
  }

  getCredentialsMode(): RequestCredentials | undefined {
    return this.credentialsMode;
  }

  /**
   * Returns the caller-supplied custom `fetchImpl` if one was injected into
   * this `ControlRoomApi` instance (or `undefined` when using the global `fetch`).
   */
  getFetchImpl(): FetchLike | undefined {
    return this.hasCustomFetchImpl ? this.fetchImpl : undefined;
  }

  getExpectedApiInstance(): string | null {
    return this.expectedApiInstance;
  }

  private rewritePath(path: string, sessionIdOverride?: string | null): string {
    return rewriteSessionScopedApiPath(path, sessionIdOverride ?? this.activeSessionId);
  }

  private requireApiInstanceCurrent(): void {
    if (this.apiInstanceMismatch) {
      throw new ControlRoomApiError("API instance changed; reopen Fullmag", 409, null, "API_INSTANCE_MISMATCH");
    }
  }

  private async requestJson<T>(
    path:
      | OpenApiV2Path
      | typeof SIMULATION_STAGES_RESULTS_PATH
      | typeof PROJECT_STUDY_RESULT_STATE_PATH
      | typeof PROJECT_STUDY_RESULT_SCALARS_PATH
      | PendingMagneticTexturesJsonGetPath,
    options: RequestOptions = {},
    params?: Record<string, unknown>,
  ): Promise<T> {
    const result = await this.transport.GET(this.rewritePath(path, options.sessionId) as never, {
      cache: "no-store",
      headers: sessionScopeHeaders(options),
      params,
      signal: options.signal,
    } as never);
    this.requireApiInstanceCurrent();
    return readOpenApiResult<T>(result);
  }

  private async requestOptionalJson<T>(
    path: OpenApiV2Path,
    options: RequestOptions = {},
    params?: Record<string, unknown>,
  ): Promise<T | null> {
    const result = await this.transport.GET(this.rewritePath(path, options.sessionId) as never, {
      cache: "no-store",
      headers: sessionScopeHeaders(options),
      params,
      signal: options.signal,
    } as never);
    this.requireApiInstanceCurrent();

    if (result.response?.status === 204 || result.response?.status === 304) {
      return null;
    }

    return readOpenApiResult<T>(result);
  }

  private async requestPendingJson<T>(
    path: OpenApiV2Path,
    options: RequestOptions = {},
    params?: Record<string, unknown>,
  ): Promise<PendingJsonResourceResult<T>> {
    const result = await this.transport.GET(this.rewritePath(path, options.sessionId) as never, {
      cache: "no-store",
      headers: sessionScopeHeaders(options),
      params,
      signal: options.signal,
    } as never);
    this.requireApiInstanceCurrent();

    if (result.response?.status === 204) {
      return { data: null, status: "pending" };
    }

    return { data: readOpenApiResult<T>(result), status: "ready" };
  }

  private async requestFieldMeta(
    quantityId: string,
    path: OpenApiV2Path,
    params: Record<string, unknown>,
    options: RequestOptions = {},
  ): Promise<FieldMetaResource> {
    try {
      return await this.requestJson<FieldMetaResource>(path, options, params);
    } catch (error) {
      if (!shouldMaterializeFieldAfterJsonError(error)) {
        throw error;
      }
      if (await this.meshIsStale(options)) {
        throw error;
      }
      await this.materializeFieldsForQuantity(quantityId, options);
      return this.retryFieldMetaUntilReady(quantityId, path, params, options);
    }
  }

  private async assertBeforeModelMutationAllowed(
    context: BeforeModelMutationContext,
  ): Promise<void> {
    if (
      this.beforeModelMutationGuards.size === 0 ||
      !isGuardedModelMutationPath(context.path)
    ) {
      return;
    }
    for (const guard of [...this.beforeModelMutationGuards]) {
      const decision = await guard(context);
      if (decision === "abort") {
        throw new ModelMutationCancelledError(context);
      }
    }
  }

  private async postJsonWithResponseMeta<TResponse, TBody>(
    path:
      | OpenApiV2Path
      | typeof MESH_BUILD_CURRENT_CANCEL_PATH
      | PendingMagneticTexturesJsonPostPath,
    body: TBody,
    options: RequestOptions = {},
    params?: Record<string, unknown>,
    additionalHeaders?: Record<string, string>,
  ): Promise<{ readonly data: TResponse; readonly apiInstanceId: string | null }> {
    await this.assertBeforeModelMutationAllowed({
      method: "POST",
      path,
      body,
      params,
    });
    const result = await this.transport.POST(this.rewritePath(path, options.sessionId) as never, {
      body,
      cache: "no-store",
      headers: { ...sessionScopeHeaders(options), ...additionalHeaders },
      params,
      signal: options.signal,
    } as never);
    this.requireApiInstanceCurrent();
    const apiInstanceId =
      result.response?.headers.get(API_INSTANCE_HEADER)?.trim() || null;
    return {
      data: readOpenApiResult<TResponse>(result),
      apiInstanceId,
    };
  }

  private async postJson<TResponse, TBody>(
    path:
      | OpenApiV2Path
      | typeof MESH_BUILD_CURRENT_CANCEL_PATH
      | PendingMagneticTexturesJsonPostPath,
    body: TBody,
    options: RequestOptions = {},
    params?: Record<string, unknown>,
    additionalHeaders?: Record<string, string>,
  ): Promise<TResponse> {
    const { data } = await this.postJsonWithResponseMeta<TResponse, TBody>(
      path,
      body,
      options,
      params,
      additionalHeaders,
    );
    return data;
  }

  private async patchJson<TResponse, TBody>(
    path: OpenApiV2Path,
    body: TBody,
    options: RequestOptions = {},
    params?: Record<string, unknown>,
  ): Promise<TResponse> {
    await this.assertBeforeModelMutationAllowed({
      method: "PATCH",
      path,
      body,
      params,
    });
    if (options.keepalive && path === VISUALIZATION_STATE_PATH && !params) {
      return this.patchJsonKeepalive<TResponse, TBody>(path, body, options);
    }
    const result = await this.transport.PATCH(this.rewritePath(path, options.sessionId) as never, {
      body,
      cache: "no-store",
      headers: sessionScopeHeaders(options),
      params,
      signal: options.signal,
    } as never);
    this.requireApiInstanceCurrent();
    return readOpenApiResult<TResponse>(result);
  }

  /**
   * The generated transport reads the request body back asynchronously, which
   * an unloading page never finishes. This path hands the serialized body to
   * `fetch` without leaving the microtask queue.
   */
  private async patchJsonKeepalive<TResponse, TBody>(
    path: OpenApiV2Path,
    body: TBody,
    options: RequestOptions,
  ): Promise<TResponse> {
    const response = await this.executeFetchRequest(
      `${this.baseUrl}${this.rewritePath(path, options.sessionId)}`,
      "PATCH",
      {
        body: JSON.stringify(body),
        cache: "no-store",
        headers: { "Content-Type": "application/json", ...sessionScopeHeaders(options) },
        keepalive: true,
        signal: options.signal,
      },
      new Set(),
      false,
    );
    this.requireApiInstanceCurrent();
    const text = await response.text();
    let payload: unknown = text;
    try {
      payload = JSON.parse(text);
    } catch {
      // An error body may be plain text; readOpenApiResult reports it as is.
    }
    return readOpenApiResult<TResponse>(
      response.ok ? { data: payload, response } : { error: payload, response },
    );
  }

  private async patchJsonWithResponseIdentity<TResponse, TBody>(
    path: OpenApiV2Path,
    body: TBody,
    options: RequestOptions = {},
    params?: Record<string, unknown>,
  ): Promise<JsonResponseIdentity<TResponse>> {
    await this.assertBeforeModelMutationAllowed({
      method: "PATCH",
      path,
      body,
      params,
    });
    const result = await this.transport.PATCH(this.rewritePath(path, options.sessionId) as never, {
      body,
      cache: "no-store",
      headers: sessionScopeHeaders(options),
      params,
      signal: options.signal,
    } as never);
    this.requireApiInstanceCurrent();
    return {
      data: readOpenApiResult<TResponse>(result),
      requestId: result.response.headers.get("x-request-id"),
    };
  }

  private async putJson<TResponse, TBody>(
    path: OpenApiV2Path,
    body: TBody,
    options: RequestOptions = {},
    params?: Record<string, unknown>,
    additionalHeaders: Readonly<Record<string, string>> = {},
  ): Promise<TResponse> {
    await this.assertBeforeModelMutationAllowed({
      method: "PUT",
      path,
      body,
      params,
    });
    const result = await this.transport.PUT(this.rewritePath(path, options.sessionId) as never, {
      body,
      cache: "no-store",
      headers: { ...sessionScopeHeaders(options), ...additionalHeaders },
      params,
      signal: options.signal,
    } as never);
    this.requireApiInstanceCurrent();
    return readOpenApiResult<TResponse>(result);
  }

  private async deleteJson<TResponse>(
    path: OpenApiV2Path | PendingMagneticTexturesJsonDeletePath,
    options: RequestOptions = {},
    params?: Record<string, unknown>,
  ): Promise<TResponse> {
    await this.assertBeforeModelMutationAllowed({
      method: "DELETE",
      path,
      params,
    });
    const result = await this.transport.DELETE(this.rewritePath(path, options.sessionId) as never, {
      cache: "no-store",
      headers: sessionScopeHeaders(options),
      params,
      signal: options.signal,
    } as never);
    this.requireApiInstanceCurrent();
    return readOpenApiResult<TResponse>(result);
  }

  private async deleteJsonWithBody<TResponse, TBody>(
    path: OpenApiV2Path,
    body: TBody,
    options: RequestOptions = {},
    params?: Record<string, unknown>,
  ): Promise<TResponse> {
    await this.assertBeforeModelMutationAllowed({
      method: "DELETE",
      path,
      body,
      params,
    });
    const result = await this.transport.DELETE(this.rewritePath(path, options.sessionId) as never, {
      body,
      cache: "no-store",
      headers: sessionScopeHeaders(options),
      params,
      signal: options.signal,
    } as never);
    this.requireApiInstanceCurrent();
    return readOpenApiResult<TResponse>(result);
  }

  private requestTopology(
    path: OpenApiV2Path,
    options: BinaryRequestOptions = {},
    pathParams?: PathParams,
    query?: QueryParams,
  ): Promise<BinaryResourceResult<DecodedTopology>> {
    return this.requestBinaryResource(
      path,
      "topology",
      decodeTopology,
      options,
      pathParams,
      query,
      (response, data) => {
        if (!query?.carrier_id) {
          // This is the newly decoded topology, before resource publication.
          if (data.quadraticGeometry) {
            data.topologyFingerprint = response.headers.get("x-fullmag-mesh-topology-hash");
            data.domainGenerationId = response.headers.get("x-fullmag-domain-generation-id");
          }
          return undefined;
        }
        const carrierId = response.headers.get("x-fullmag-carrier-id");
        const carrierRevision = response.headers.get("x-fullmag-carrier-revision");
        const carrierDigest = response.headers.get("x-fullmag-carrier-digest");
        if (carrierId !== query.carrier_id || carrierRevision !== query.expected_carrier_revision
          || !carrierRevision || !/^[1-9][0-9]*$/.test(carrierRevision) || BigInt(carrierRevision) > BigInt("18446744073709551615")
          || !carrierDigest || !/^[0-9a-f]{64}$/.test(carrierDigest)
          || response.headers.get("x-fullmag-mesh-topology-hash")?.replace(/^sha256:/, "") !== carrierDigest
          || response.headers.get("x-fullmag-coordinate-frame") !== "world"
          || response.headers.get("x-fullmag-coordinate-unit") !== "m") {
          throw new ControlRoomApiError("Artifact topology owner headers differ", 409);
        }
        return { carrierId, carrierRevision, carrierDigest, coordinateFrame: "world", coordinateUnit: "m" };
      },
    );
  }

  private async requestTopologyChunked(
    path: OpenApiV2Path,
    options: BinaryRequestOptions = {},
    pathParams?: PathParams,
    retryPublication = true,
  ): Promise<BinaryResourceResult<DecodedTopology>> {
    const readTopologyFingerprint = (response: Response) => ({
      topologyFingerprint: response.headers.get("x-fullmag-mesh-topology-hash"),
      domainGenerationId: response.headers.get("x-fullmag-domain-generation-id"),
    });
    const headerResult = await this.requestBinaryResource(
      path,
      "raw-bytes",
      (buffer) => buffer,
      { ...options, range: `bytes=0-${FMMT_HEADER_LEN - 1}` },
      pathParams,
      undefined,
      readTopologyFingerprint,
    );
    if (headerResult.status !== "ready") {
      return headerResult;
    }

    const headerContentRange = requireExactContentRange(
      headerResult.contentRange,
      0,
      FMMT_HEADER_LEN - 1,
    );
    if (headerResult.byteLength !== headerContentRange.end + 1) {
      throw new ControlRoomApiError(
        `Expected topology header byte range 0-${headerContentRange.end} to contain ${headerContentRange.end + 1} bytes, got ${headerResult.byteLength}`,
        0,
      );
    }
    if (!isStrongEtag(headerResult.etag)) {
      throw new ControlRoomApiError(
        "Chunked FMMT topology requires a strong ETag",
        0,
      );
    }
    const header = decodeTopologyHeader(headerResult.data);
    const expectedByteLength = expectedTopologyByteLength(header, headerContentRange.total);
    if (expectedByteLength > MAX_TOPOLOGY_BYTES) {
      throw new ControlRoomApiError(
        `FMMT topology exceeds ${MAX_TOPOLOGY_BYTES} byte limit: ${expectedByteLength}`,
        0,
      );
    }
    if (headerContentRange.total !== expectedByteLength) {
      throw new ControlRoomApiError(
        `FMMT content length mismatch: expected ${expectedByteLength}, got ${headerContentRange.total}`,
        0,
      );
    }
    if (expectedByteLength <= CHUNKED_TOPOLOGY_THRESHOLD_BYTES) {
      const result = await this.requestBinaryResource(
        path,
        "topology",
        decodeTopology,
        options,
        pathParams,
        undefined,
        readTopologyFingerprint,
      );
      if (result.status !== "ready") return result;
      // Build can replace v3 with v2 between the 64-byte probe and the
      // complete body. Re-probe once under the original scope so the new
      // size and range policy apply before publishing a cache entry.
      if (result.etag !== headerResult.etag) {
        if (retryPublication && isStrongEtag(result.etag)) {
          this.requireApiInstanceCurrent();
          return this.requestTopologyChunked(path, options, pathParams, false);
        }
        throw new ControlRoomApiError("FMMT topology ETag mismatch after header probe", 0);
      }
      if (result.byteLength !== expectedByteLength) {
        throw new ControlRoomApiError("FMMT topology body length differs from its header", 0);
      }
      return {
        ...result,
        data: { ...result.data, ...result.responseMetadata },
      };
    }

    const data = await this.loadTopologySectionsByRange(
      path,
      header,
      headerResult.etag,
      expectedByteLength,
      options,
      pathParams,
    );
    this.requireApiInstanceCurrent();
    return {
      byteLength: expectedByteLength,
      data: { ...data, ...headerResult.responseMetadata },
      etag: headerResult.etag,
      status: "ready",
    };
  }

  private async loadTopologySectionsByRange(
    path: OpenApiV2Path,
    header: TopologyHeader,
    expectedEtag: string | null,
    expectedTotal: number,
    options: BinaryRequestOptions,
    pathParams?: PathParams,
  ): Promise<DecodedTopology> {
    const layout = topologyByteLayout(header);
    const edgeCount = header.geometryEdgeCount ?? 0;
    const geometryEdges = new Uint32Array(2 * edgeCount);
    const geometryPointsM = new Float64Array(3 * edgeCount);
    const sections: TopologySections = {
      quadraticGeometry: edgeCount ? { edges: geometryEdges, pointsM: geometryPointsM } : undefined,
      cellGlobalOrdinals: new BigUint64Array(header.cellGlobalOrdinalCount),
      cellMarkers: new Uint32Array(header.cellMarkerCount),
      cellNodes: new Uint32Array(header.cellConnectivityCount),
      cellOffsets:
        header.version === 1
          ? sequentialTopologyOffsets(header.cellCount, 4)
          : new Uint32Array(header.cellCount + 1),
      cellTypes: new Uint32Array(header.cellCount).fill(1),
      facetGlobalOrdinals: new BigUint64Array(header.facetGlobalOrdinalCount),
      facetMarkers: new Uint32Array(header.facetMarkerCount),
      facetNodes: new Uint32Array(header.facetConnectivityCount),
      facetOffsets:
        header.version === 1
          ? sequentialTopologyOffsets(header.facetCount, 3)
          : new Uint32Array(header.facetCount + 1),
      facetRoles: new Uint32Array(header.facetCount).fill(1),
      facetTypes: new Uint32Array(header.facetCount).fill(1),
      positions: new Float64Array(header.nodeCount * 3),
    };

    for (const [range, target] of [
      [layout.positions, sections.positions],
      [layout.cellNodes, sections.cellNodes],
      [layout.facetNodes, sections.facetNodes],
      [layout.cellMarkers, sections.cellMarkers],
      [layout.facetMarkers, sections.facetMarkers],
      [layout.cellGlobalOrdinals, sections.cellGlobalOrdinals],
      [layout.facetGlobalOrdinals, sections.facetGlobalOrdinals],
      [layout.cellTypes, sections.cellTypes],
      [layout.cellOffsets, sections.cellOffsets],
      [layout.facetTypes, sections.facetTypes],
      [layout.facetRoles, sections.facetRoles],
      [layout.facetOffsets, sections.facetOffsets],
      [layout.geometryEdges, geometryEdges],
      [layout.geometryPointsM, geometryPointsM],
    ] as const) {
      if (range) {
        await this.loadTopologySectionByRange(
          path,
          options,
          pathParams,
          range,
          new Uint8Array(target.buffer),
          expectedEtag,
          expectedTotal,
        );
      }
    }

    return decodeTopologySections(header, sections);
  }

  private async loadTopologySectionByRange(
    path: OpenApiV2Path,
    options: BinaryRequestOptions,
    pathParams: PathParams | undefined,
    range: { end: number; start: number },
    target: Uint8Array,
    expectedEtag: string | null,
    expectedTotal: number,
  ): Promise<void> {
    if (target.byteLength === 0 || range.end < range.start) return;

    let written = 0;
    for (
      let start = range.start;
      start <= range.end;
      start += TOPOLOGY_RANGE_CHUNK_BYTES
    ) {
      const end = Math.min(start + TOPOLOGY_RANGE_CHUNK_BYTES - 1, range.end);
      const result = await this.requestBinaryBytes(
        path,
        {
          ...options,
          etag: null,
          range: `bytes=${start}-${end}`,
        },
        pathParams,
      );
      if (result.status !== "ready") {
        throw new ControlRoomApiError(
          `Expected topology byte range ${start}-${end}, got ${result.status}`,
          0,
        );
      }

      if (expectedEtag !== null && result.etag !== expectedEtag) {
        throw new ControlRoomApiError(
          `FMMT topology ETag mismatch for byte range ${start}-${end}: expected ${expectedEtag}, got ${result.etag ?? "missing"}`,
          0,
        );
      }
      requireExactContentRange(result.contentRange, start, end, expectedTotal);

      const bytes = new Uint8Array(result.data);
      const expectedChunkLength = end - start + 1;
      if (bytes.byteLength !== expectedChunkLength) {
        throw new ControlRoomApiError(
          `Expected topology byte range ${start}-${end} to contain ${expectedChunkLength} bytes, got ${bytes.byteLength}`,
          0,
        );
      }
      target.set(bytes, written);
      written += bytes.byteLength;
    }
  }

  private requestBinaryBytes(
    path: OpenApiV2Path,
    options: BinaryRequestOptions = {},
    pathParams?: PathParams,
    query?: QueryParams,
  ): Promise<BinaryResourceResult<ArrayBuffer>> {
    return this.requestBinaryResource(
      path,
      "raw-bytes",
      (buffer) => buffer,
      options,
      pathParams,
      query,
    );
  }

  private requestMeshQualityData(
    path: OpenApiV2Path,
    options: BinaryRequestOptions = {},
  ): Promise<BinaryResourceResult<DecodedMeshQualityData>> {
    return this.requestBinaryResource(
      path,
      "mesh-quality-data",
      decodeMeshQualityData,
      options,
    );
  }

  private requestTableRowsBinary(
    path: OpenApiV2Path,
    pathParams: PathParams,
    query: TableRowsQuery = {},
    options: BinaryRequestOptions = {},
  ): Promise<BinaryResourceResult<DecodedTableRows, TableSeriesResponseMetadata>> {
    return this.requestBinaryResource(
      path,
      "table-rows",
      decodeTableRows,
      options,
      pathParams,
      tableRowsQueryParams(query),
      (response) => parseTableSeriesIdentityHeader(
        response.headers.get("x-fullmag-table-series"),
      ),
    );
  }

  private requestCrossSection(
    path: OpenApiV2Path,
    query: CrossSectionQuery,
    options: BinaryRequestOptions = {},
  ): Promise<BinaryResourceResult<DecodedCrossSection>> {
    return this.requestBinaryResource(
      path,
      "cross-section",
      decodeCrossSection,
      options,
      undefined,
      {
        include_polygons: query.includePolygons,
        include_wireframe: query.includeWireframe,
        plane: query.plane,
        position_percent: query.positionPercent,
      },
    );
  }

  private requestCrossSectionImage(
    path: OpenApiV2Path,
    query: CrossSectionImageQuery,
    options: BinaryRequestOptions = {},
  ): Promise<BinaryResourceResult<ArrayBuffer>> {
    return this.requestBinaryBytes(path, options, undefined, {
      color_scale: query.colorScale,
      dpr: query.dpr,
      edge_width: query.edgeWidth,
      filter_expression: query.filterExpression,
      legend: query.legend,
      metric: query.metric,
      plane: query.plane,
      position_percent: query.positionPercent,
      resolution: query.resolution,
      rotation_degrees: query.rotationDegrees,
      shrink_factor: query.shrinkFactor,
      wireframe: query.wireframe,
    });
  }

  private requestCrossSectionQuality(
    path: OpenApiV2Path,
    query: CrossSectionQualityQuery,
    options: BinaryRequestOptions = {},
  ): Promise<BinaryResourceResult<DecodedCrossSectionQuality>> {
    return this.requestBinaryResource(
      path,
      "cross-section-quality",
      decodeCrossSectionQuality,
      options,
      undefined,
      {
        metric: query.metric,
        plane: query.plane,
        position_percent: query.positionPercent,
      },
    );
  }

  private async requestStudyDisplay(
    state: StudyResultStateResource, options: RequestOptions | undefined, prefer: boolean,
  ) {
    const maxResponseBytes = prefer ? MAX_STUDY_RESULT_BYTES
      : Math.min(MAX_STUDY_RESULT_BYTES, state.sample_count * 24 + 4096);
    const binary = await this.requestBinaryResource(
      PROJECT_STUDY_RESULT_MAGNETIZATION_PATH, "field-vector", decodeFieldVector,
      { signal: options?.signal, maxResponseBytes }, studyResultPath(state), undefined,
      (response) => verifyStudyResultBinary(response.headers, state),
      prefer ? { prefer: "fullmag-p2-midpoints-v1" } : undefined,
    );
    if (binary.status !== "ready") throw new Error("Saved Study magnetization is unavailable.");
    if (!prefer && binary.data.scopeKind === "bernstein_p2_midpoints_v1") {
      throw new Error("Unrequested P2 Study samples.");
    }
    return validateStudyResultDisplay(binary.data, state);
  }

  private async requestFieldVector(
    path: OpenApiV2Path,
    pathParams: PathParams,
    query: QueryParams,
    options: BinaryRequestOptions = {},
    expectedObservationFrameId?: string,
  ): Promise<BinaryResourceResult<DecodedFieldVector, FieldVectorResponseMetadata>> {
    const result = await this.requestBinaryResource(
      path,
      "field-vector",
      decodeFieldVector,
      options,
      pathParams,
      query,
      (response, data) => {
        if (expectedObservationFrameId &&
            response.headers.get("x-fullmag-observation-frame-id") !== expectedObservationFrameId) {
          throw new ControlRoomApiError("The prepared magnetization frame changed.", 409);
        }
        const metadata = parseFieldVectorResponseMetadata(response.headers);
        if (expectedObservationFrameId &&
            metadata.domainGenerationId !== query["expected_generation_id"]) {
          throw new ControlRoomApiError("The prepared magnetization domain changed.", 409);
        }
        const expectedArtifactGenerationId = query[
          "expected_artifact_generation_id"
        ];
        if (
          typeof expectedArtifactGenerationId === "string" &&
          expectedArtifactGenerationId.trim().length > 0 &&
          metadata.artifactGenerationId !== expectedArtifactGenerationId
        ) {
          throw new ControlRoomApiError(
            "Field vector artifact generation did not match the requested generation.",
            409,
          );
        }
        const field = resolveLegacyFieldVectorQuantityId(data, metadata.quantityId, pathParams.quantity_id);
        const identityIssues = collectFieldVectorIdentityIssues(field, metadata);
        if (field.scopeKind === "bernstein_p2_midpoints_v1" &&
            (!options.preferFemMidpoints || !metadata.artifactGenerationId ||
             identityIssues.length || metadata.quantityId !== pathParams.quantity_id)) {
          throw new ControlRoomApiError("P2 RF display has inconsistent field identity.", 409);
        }
        const artifactIdentityError = artifactFieldResponseIdentityError(String(pathParams.quantity_id), query, field, { ...metadata, identityIssues });
        if (artifactIdentityError) throw new ControlRoomApiError(artifactIdentityError, 409);
        return {
          ...metadata,
          identityIssues,
          ...(expectedObservationFrameId
            ? { preparedObservationFrameId: expectedObservationFrameId }
            : {}),
        };
      },
      expectedObservationFrameId
        ? { "x-fullmag-expected-observation-frame-id": expectedObservationFrameId }
        : options.preferFemMidpoints ? { prefer: "fullmag-p2-midpoints-v1" } : undefined,
    );
    if (result.status !== "ready") return result;
    const field = resolveLegacyFieldVectorQuantityId(result.data, result.responseMetadata.quantityId, pathParams.quantity_id);
    return field === result.data ? result : { ...result, data: field };
  }

  private async requestFieldVectorOnDemand(
    quantityId: string,
    path: OpenApiV2Path,
    pathParams: PathParams,
    query: QueryParams,
    metaQuery: QueryParams,
    options: BinaryRequestOptions = {},
  ): Promise<BinaryResourceResult<DecodedFieldVector, FieldVectorResponseMetadata>> {
    let effectiveQuery = query;
    const eigenMatch =
      !query["expected_artifact_generation_id"]
        ? /^analysis:eigen:sample-(\d+):mode-(\d+)$/.exec(quantityId)
        : null;
    if (eigenMatch) {
      try {
        const meta = await this.analysis.eigen.eigenModeFieldMeta(
          Number.parseInt(eigenMatch[1]!, 10),
          Number.parseInt(eigenMatch[2]!, 10),
          {
            sessionScopeKey: options.sessionScopeKey,
            signal: options.signal,
          },
        );
        if (typeof meta?.generation_id === "string" && meta.generation_id.trim().length > 0) {
          effectiveQuery = {
            ...query,
            expected_artifact_generation_id: meta.generation_id,
          };
        }
      } catch {
        // Fall through to the direct vector request when metadata lookup is unavailable.
      }
    }
    const result = await this.requestFieldVector(path, pathParams, effectiveQuery, options);
    if (result.status === "pending") {
      return this.retryFieldVectorUntilReady(
        path,
        pathParams,
        effectiveQuery,
        options,
        result,
      );
    }
    if (result.status !== "not-applicable") {
      return result;
    }
    if (await this.livePublisherOwnsFieldMaterialization(quantityId, metaQuery, options)) {
      return result;
    }
    if (await this.meshIsStale(options)) {
      return result;
    }
    await this.materializeFieldsForQuantity(quantityId, options);
    return this.retryFieldVectorUntilReady(
      path,
      pathParams,
      effectiveQuery,
      options,
      result,
    );
  }

  private async livePublisherOwnsFieldMaterialization(
    quantityId: string,
    query: QueryParams,
    options: RequestOptions,
  ): Promise<boolean> {
    try {
      const meta = await this.requestJson<FieldMetaResource>(
        DATA_FIELD_META_PATH,
        options,
        {
          path: { quantity_id: quantityId },
          query,
        },
      );
      if (["complete", "pending", "stale_complete", "error"].includes(meta.state)) {
        return true;
      }
    } catch (error) {
      if (!shouldMaterializeFieldAfterJsonError(error)) {
        throw error;
      }
    }
    // An unmaterialized field can still be waiting for the active solver's first observation.
    const solver = await this.requestOptionalJson<SolverStatusResource>(
      SIMULATION_SOLVER_STATUS_PATH,
      options,
    );
    return solver?.is_busy === true || solver?.runtime_state === "running";
  }

  private async materializeFieldsForQuantity(
    quantityId: string,
    options: RequestOptions = {},
  ): Promise<void> {
    if (quantityId.startsWith("analysis:")) {
      return;
    }
    throwIfAborted(options.signal);
    const key = options.sessionScopeKey ?? FIELD_MATERIALIZATION_REQUEST_KEY;
    const existing = this.fieldMaterializationRequests.get(key);
    if (existing) {
      return existing;
    }
    const requestedQuantityId = resolveCanonicalQuantityId(quantityId);
    const request = this.commands
      .submit(
        {
          client_intent_id: `field-on-demand:${requestedQuantityId}:${Date.now()}`,
          kind: "compute_fields",
          reason: "field_on_demand",
          requested_at_unix_ms: Date.now(),
          target: { kind: "study" },
        },
        options,
      )
      .then(() => undefined)
      .finally(() => {
        this.fieldMaterializationRequests.delete(key);
      });
    this.fieldMaterializationRequests.set(key, request);
    return request;
  }

  private async meshIsStale(options: RequestOptions = {}): Promise<boolean> {
    throwIfAborted(options.signal);
    const key = options.sessionScopeKey ?? FIELD_MATERIALIZATION_REQUEST_KEY;
    const existing = this.meshFreshnessRequests.get(key);
    if (existing) {
      const stale = await existing;
      throwIfAborted(options.signal);
      return stale;
    }

    const request = (async () => {
      try {
        // Do not bind the shared request to one component's abort signal.
        return (await this.model.geometry.validation({
          sessionScopeKey: options.sessionScopeKey,
        })).dirty;
      } catch (error) {
        if (error instanceof DOMException && error.name === "AbortError") {
          throw error;
        }
        // Field materialization is unsafe without authoritative freshness.
        return true;
      }
    })();
    this.meshFreshnessRequests.set(key, request);
    void request
      .finally(() => {
        if (this.meshFreshnessRequests.get(key) === request) {
          this.meshFreshnessRequests.delete(key);
        }
      })
      .catch(() => undefined);
    const stale = await request;
    throwIfAborted(options.signal);
    return stale;
  }

  private async retryFieldMetaUntilReady(
    quantityId: string,
    path: OpenApiV2Path,
    params: Record<string, unknown>,
    options: RequestOptions,
  ): Promise<FieldMetaResource> {
    const deadline = Date.now() + FIELD_MATERIALIZATION_TIMEOUT_MS;
    let lastError: unknown = null;
    while (Date.now() <= deadline) {
      throwIfAborted(options.signal);
      await delay(FIELD_MATERIALIZATION_RETRY_MS, options.signal);
      try {
        return await this.requestJson<FieldMetaResource>(path, options, params);
      } catch (error) {
        if (!shouldMaterializeFieldAfterJsonError(error)) {
          throw error;
        }
        lastError = error;
      }
    }
    throw lastError ?? new ControlRoomApiError(
      `Timed out waiting for field metadata materialization for quantity '${quantityId}'`,
      0,
    );
  }

  private async retryFieldVectorUntilReady(
    path: OpenApiV2Path,
    pathParams: PathParams,
    query: QueryParams,
    options: BinaryRequestOptions,
    initialResult: BinaryResourceResult<DecodedFieldVector, FieldVectorResponseMetadata>,
  ): Promise<BinaryResourceResult<DecodedFieldVector, FieldVectorResponseMetadata>> {
    const deadline = Date.now() + FIELD_MATERIALIZATION_TIMEOUT_MS;
    let lastResult = initialResult;
    while (Date.now() < deadline) {
      throwIfAborted(options.signal);
      const retryDelay =
        lastResult.status === "pending"
          ? lastResult.retry_after_ms
          : FIELD_MATERIALIZATION_RETRY_MS;
      await delay(
        Math.min(Math.max(1, retryDelay), deadline - Date.now()),
        options.signal,
      );
      if (Date.now() >= deadline) {
        return lastResult;
      }
      const result = await this.requestFieldVector(path, pathParams, query, options);
      if (result.status === "ready" || result.status === "not-modified") {
        return result;
      }
      lastResult = result;
    }
    return lastResult;
  }

  private async requestBinaryResource<TData, TMetadata = undefined>(
    path: OpenApiV2Path | StudyResultBinaryPath,
    decoderKind: BinaryDecoderKind,
    decode: (buffer: ArrayBuffer) => TData,
    options: BinaryRequestOptions = {},
    pathParams?: PathParams,
    query?: QueryParams,
    responseMetadata?: (response: Response, data: TData) => TMetadata,
    additionalHeaders?: Record<string, string>,
  ): Promise<BinaryResourceResult<TData, TMetadata>> {
    const measureBase = `fullmag.api.requestBinaryResource.${decoderKind}`;
    return measureControlRoomApiPerformance(
      measureBase,
      async () => {
        const headers = { ...sessionScopeHeaders(options), ...additionalHeaders };
        const sessionScopeKey = options.sessionScopeKey ?? this.getSessionScopeKey();
        if (options.etag) {
          headers["if-none-match"] = options.etag;
        }
        if (options.range) {
          headers.range = options.range;
        }

        const rewrittenPath = this.rewritePath(path as string);
        const requestState: {
          lastRequestPath: string;
          lastResponse: Response | null;
        } = {
          lastRequestPath: rewrittenPath,
          lastResponse: null,
        };
        let result: BinaryOpenApiTransportResult | null = null;
        try {
          result = await measureControlRoomApiPerformance(
            `${measureBase}.transport`,
            async () =>
              this.transport.GET(rewrittenPath as never, {
                cache: "no-store",
                fetch: async (input: RequestInfo | URL, init?: RequestInit) => {
                  requestState.lastRequestPath = pathFromUrl(
                    typeof input === "string"
                      ? input
                      : input instanceof Request
                        ? input.url
                        : String(input),
                  );
                  const resp = await this.executeBinaryOpenApiFetch(input, init);
                  requestState.lastResponse = resp;
                  return boundedBinaryResponse(resp, options.maxResponseBytes);
                },
                headers,
                params: { path: pathParams, query },
                parseAs: "arrayBuffer",
                signal: options.signal,
              } as never) as unknown as BinaryOpenApiTransportResult,
          );
        } catch (error) {
          this.requireApiInstanceCurrent();
          const lastResponse = requestState.lastResponse;
          if (lastResponse && !lastResponse.ok) {
            throw new ControlRoomApiError(
              `Request failed with status ${lastResponse.status}`,
              lastResponse.status,
            );
          }
          throw error;
        }
        this.requireApiInstanceCurrent();
        if (!result) {
          throw new ControlRoomApiError("Binary resource request did not return a response", 0);
        }
        const response = result.response;
        const etag = response.headers.get("etag");

        if (response.status === 304) {
          return { etag, status: "not-modified" };
        }

        if (response.status === 204) {
          return { etag, status: "not-applicable" };
        }

        if (response.status === 202 && decoderKind === "field-vector") {
          const pending = parseFieldVectorPendingResponse(result.data);
          return {
            ...pending,
            etag,
            status: "pending",
          } as unknown as BinaryResourceResult<TData, TMetadata>;
        }

        if (!response.ok || result.error) {
          const parsedError = parseOpenApiError(result.error, response.status);
          const apiError =
            parsedError.details === null && !response.bodyUsed
              ? await parseResponseError(response)
              : parsedError;
          throw new ControlRoomApiError(
            apiError.message === "Request failed"
              ? `Request failed with status ${response.status}`
              : apiError.message,
            response.status,
            response.headers.get("x-request-id"),
            apiError.code,
            apiError.details,
          );
        }

        const buffer = result.data as unknown;
        if (!(buffer instanceof ArrayBuffer)) {
          throw new ControlRoomApiError("Expected binary response body", 0);
        }
        const byteLength = buffer.byteLength;

        const decodeStartedAt = nowMs();
        let data: TData;
        try {
          data = await measureControlRoomApiPerformance(
            `${measureBase}.decode`,
            async () =>
              decoderKind === "raw-bytes"
                ? decode(buffer)
                : await this.binaryDecodeScheduler({
                    buffer,
                    decodeInline: decode,
                    kind: decoderKind,
                    path: requestState.lastRequestPath,
                    signal: options.signal,
                  }),
          );
          this.requireApiInstanceCurrent();
        } catch (error) {
          const isAbortedOrSuperseded =
            Boolean(options.signal?.aborted) ||
            (error instanceof Error && error.name === "AbortError") ||
            (error instanceof ControlRoomApiError &&
              error.code === "API_INSTANCE_MISMATCH");
          if (!isAbortedOrSuperseded) {
            this.requestDiagnostics?.record({
              byteLength,
              channel: "http",
              contentType: response.headers.get("content-type"),
              detail: "binary decode failed",
              direction: "rx",
              durationMs: Math.max(0, nowMs() - decodeStartedAt),
              etag,
              method: "GET",
              outcome: "error",
              path: requestState.lastRequestPath,
              requestId:
                response.headers.get("x-request-id") ?? "binary-payload",
              resourceKey: requestState.lastRequestPath,
              sessionScopeKey,
              status: response.status,
            });
          }
          throw error;
        }
        const decodeDurationMs = Math.max(0, nowMs() - decodeStartedAt);
        if (decoderKind === "field-vector") {
          recordVisualizationDebugPerformanceMetric("fieldDecodes");
        }

        this.requestDiagnostics?.record({
          byteLength,
          channel: "http",
          contentType: response.headers.get("content-type"),
          detail: "decoded binary payload",
          direction: "rx",
          durationMs: decodeDurationMs,
          etag,
          method: "GET",
          outcome: "ok",
          path: requestState.lastRequestPath,
          requestId: response.headers.get("x-request-id") ?? "binary-payload",
          resourceKey: requestState.lastRequestPath,
          sessionScopeKey,
          status: response.status,
        });

        return {
          byteLength,
          contentRange: response.headers.get("content-range"),
          data,
          etag,
          ...(responseMetadata
            ? { responseMetadata: responseMetadata(response, data) }
            : {}),
          status: "ready",
        } as BinaryResourceResult<TData, TMetadata>;
      },
    );
  }

  private async executeBinaryOpenApiFetch(
    input: RequestInfo | URL,
    init: RequestInit | undefined,
  ): Promise<Response> {
    const request = await normalizeFetchInput(input, init);
    return this.executeFetchRequest(
      request.url,
      request.method,
      request.init,
      new Set([204, 304]),
      true,
    );
  }

  private async executeOpenApiFetch(
    input: RequestInfo | URL,
    init: RequestInit | undefined,
  ): Promise<Response> {
    const request = await normalizeFetchInput(input, init);
    const acceptedStatuses = new Headers(request.init.headers).has("if-none-match")
      ? new Set([304])
      : new Set<number>();
    return this.executeFetchRequest(
      request.url,
      request.method,
      request.init,
      acceptedStatuses,
      false,
    );
  }

  private async retryHeldStudyRetirement<T>(
    submit: () => Promise<T>,
    options?: RequestOptions,
    config?: {
      readonly maxRetries?: number;
      readonly shouldRetry?: (error: unknown) => boolean;
    },
  ): Promise<T> {
    const maxRetries = config?.maxRetries ?? HELD_STUDY_RETIREMENT_MAX_RETRIES;
    const shouldRetry = config?.shouldRetry ?? isHeldStudyRetirementPending;
    let attempt = 0;
    while (true) {
      try {
        return await submit();
      } catch (error) {
        if (attempt >= maxRetries || !shouldRetry(error)) {
          throw error;
        }
        attempt += 1;
        options?.signal?.throwIfAborted();
        const baseDelay = this.retryDelayMs > 0 ? Math.max(this.retryDelayMs, 200) : 0;
        await delayRetry(computeRetryDelayMs(baseDelay, attempt, null), options?.signal);
      }
    }
  }

  private async executeFetchRequest(
    url: string,
    method: string,
    init: RequestInit,
    acceptedStatuses: Set<number>,
    allowMissingContractVersion: boolean,
  ): Promise<Response> {
    if (this.apiInstanceMismatch) {
      throw new ControlRoomApiError("API instance changed; reopen Fullmag", 409, null, "API_INSTANCE_MISMATCH");
    }
    const headers = new Headers(init.headers);
    if (!this.allowLocalAuthoringPin) {
      headers.delete(SCRIPT_AUTHORING_PIN_HEADER);
      headers.delete(OPERATOR_TOKEN_HEADER);
    }
    const rawTimeoutHeader = headers.get(INTERNAL_TIMEOUT_HEADER);
    headers.delete(INTERNAL_TIMEOUT_HEADER);
    const rawPriorityHeader = headers.get(INTERNAL_PRIORITY_HEADER);
    headers.delete(INTERNAL_PRIORITY_HEADER);
    if (this.expectedApiInstance) {
      headers.set(API_INSTANCE_HEADER, this.expectedApiInstance);
    }
    const bridgeToken =
      this.authToken === null
        ? await this.resolveLocalBridgeCapabilityToken()
        : null;
    if (bridgeToken && sameApiOrigin(url, this.baseUrl)) {
      // Behind LocalAuthorizedWindowBridge, the exact-origin bridge capability
      // must own `Authorization` so `/v2/...` requests never hit `403` even if
      // `scriptAuthoringHeaders` also carried an `operatorCapability` (which
      // remains forwarded in `x-fullmag-authoring-pin`).
      headers.set("Authorization", `Bearer ${bridgeToken}`);
    } else if (this.authToken && !headers.has("authorization")) {
      headers.set("Authorization", `Bearer ${this.authToken}`);
    }
    const requestId = this.requestIdFactory();
    const sessionScopeKey =
      headers.get(FULLMAG_SESSION_SCOPE_HEADER) ?? this.getSessionScopeKey();
    headers.set("x-request-id", requestId);

    const started = Date.now();
    const path = pathFromUrl(url);
    const explicitTimeoutMs = parseInternalTimeoutHeader(rawTimeoutHeader);
    const timeoutMs = resolveRequestTimeoutMs(
      method,
      path,
      explicitTimeoutMs ?? this.defaultTimeoutMs,
    );
    const fetchPriority = parseInternalPriorityHeader(rawPriorityHeader);
    const maxAttempts = method === "GET" ? this.maxGetRetries + 1 : 1;
    let lastError: unknown = null;
    let localAbortDetail: string | null = null;
    let lastAttemptTimedOut = false;

    for (let attempt = 1; attempt <= maxAttempts; attempt++) {
      const attemptSignal = composeAttemptSignal(init.signal, timeoutMs);
      try {
        const requestedSessionScopeKey = headers.get(FULLMAG_SESSION_SCOPE_HEADER);
        if (
          requestedSessionScopeKey &&
          this.isSessionScopeKeyRetired(requestedSessionScopeKey)
        ) {
          localAbortDetail = "session scope retired after current-session replacement";
          throw new DOMException(localAbortDetail, "AbortError");
        }
        if (this.apiInstanceMismatch) {
          throw new ControlRoomApiError("API instance changed; reopen Fullmag", 409, null, "API_INSTANCE_MISMATCH");
        }
        this.requestDiagnostics?.record({
          byteLength: byteLengthFromBody(init.body),
          channel: "http",
          contentType: headers.get("content-type"),
          detail: `attempt ${attempt}`,
          direction: "tx",
          durationMs: null,
          etag: null,
          method,
          outcome: "sent",
          path,
          requestId,
          resourceKey: path,
          sessionScopeKey,
          status: null,
        });

        const fetchImpl = this.fetchImpl;
        const credentials = init.credentials ?? this.credentialsMode;
        const fetchInit: RequestInit & { priority?: "high" | "low" | "auto" } = {
          ...init,
          ...(credentials ? { credentials } : {}),
          cache: init.cache ?? "no-store",
          headers,
          method,
          signal: attemptSignal.signal,
          ...(fetchPriority ? { priority: fetchPriority } : {}),
        };
        const response = await fetchImpl(url, fetchInit);
        attemptSignal.cleanup();

        const transportUnavailable = isTransportUnavailableResponse(
          response,
          this.expectedApiInstance,
        );
        const observedApiInstance = response.headers.get(API_INSTANCE_HEADER)?.trim() || null;
        if (!transportUnavailable && (this.apiInstanceMismatch || (this.expectedApiInstance && observedApiInstance !== this.expectedApiInstance))) {
          this.apiInstanceMismatch = true;
          throw new ControlRoomApiError("API instance changed; reopen Fullmag", 409, response.headers.get("x-request-id"), "API_INSTANCE_MISMATCH");
        }

        const contractVersionError = transportUnavailable
          ? null
          : resolveContractVersionError(response, {
              allowMissing: allowMissingContractVersion,
            });
        const accepted =
          (response.ok || acceptedStatuses.has(response.status)) &&
          !contractVersionError &&
          !transportUnavailable;
        const responseDetail = await resolveResponseDiagnosticDetail({
          attempt,
          method,
          path,
          response,
        });
        const deferred = this.requestDiagnostics &&
          !contractVersionError && !transportUnavailable &&
          method === "GET" &&
          canonicalizeApiDiagnosticPath(path) === DIAGNOSTICS_RUN_PERFORMANCE_PATH &&
          response.status === 409 &&
          await hasApiErrorCode(response, PERFORMANCE_OBSERVATION_BUSY_CODE);
        this.requireApiInstanceCurrent();
        this.requestDiagnostics?.record({
          byteLength: byteLengthFromHeaders(response.headers),
          channel: "http",
          contentType: response.headers.get("content-type"),
          detail: deferred
            ? `${responseDetail}; ${PERFORMANCE_OBSERVATION_BUSY_CODE}`
            : responseDetail,
          direction: "rx",
          durationMs: Date.now() - started,
          etag: response.headers.get("etag"),
          method,
          outcome: deferred ? "deferred" : accepted ? "ok" : "error",
          path,
          requestId,
          resourceKey: path,
          sessionScopeKey,
          status: response.status,
        });

        if (attempt < maxAttempts && retryableGetStatus(method, response.status)) {
          const delay = computeRetryDelayMs(
            this.retryDelayMs,
            attempt,
            response.headers.get("retry-after"),
          );
          await delayRetry(delay, init.signal);
          continue;
        }

        if (contractVersionError) {
          throw contractVersionError;
        }

        if (transportUnavailable) {
          throw new ControlRoomApiError(
            API_UNAVAILABLE_MESSAGE,
            response.status,
            response.headers.get("x-request-id") ?? requestId,
            API_UNAVAILABLE_CODE,
          );
        }

        return response;
      } catch (error) {
        attemptSignal.cleanup();
        if (error instanceof ControlRoomApiError) {
          throw error;
        }

        const timedOut =
          !init.signal?.aborted &&
          (attemptSignal.didTimeout() || isTimeoutError(error));
        lastError = error;
        lastAttemptTimedOut = timedOut;
        if (attempt < maxAttempts && (timedOut || !isAbortError(error))) {
          const delay = computeRetryDelayMs(this.retryDelayMs, attempt, null);
          await delayRetry(delay, init.signal);
          continue;
        }
        break;
      }
    }

    this.requestDiagnostics?.record({
      byteLength: null,
      channel: "http",
      contentType: null,
      detail:
        localAbortDetail ??
        (lastAttemptTimedOut && timeoutMs !== null ? `timed out after ${timeoutMs} ms` : null),
      direction: "rx",
      durationMs: Date.now() - started,
      etag: null,
      method,
      outcome: !lastAttemptTimedOut && isAbortError(lastError) ? "aborted" : "network-error",
      path,
      requestId,
      resourceKey: path,
      sessionScopeKey,
      status: null,
    });

    if (!lastAttemptTimedOut && isAbortError(lastError)) {
      throw lastError;
    }
    if (lastAttemptTimedOut) {
      throw new ControlRoomApiError(
        API_TIMEOUT_MESSAGE,
        408,
        requestId,
        REQUEST_TIMEOUT_CODE,
      );
    }
    throw new ControlRoomApiError(
      API_UNAVAILABLE_MESSAGE,
      0,
      requestId,
      API_UNAVAILABLE_CODE,
    );
  }
}

const API_UNAVAILABLE_CODE = "API_UNAVAILABLE";
const REQUEST_TIMEOUT_CODE = "REQUEST_TIMEOUT";
export const PERFORMANCE_OBSERVATION_BUSY_CODE = "performance_observation_busy";
export const API_UNAVAILABLE_MESSAGE = "Fullmag API unavailable";
const API_TIMEOUT_MESSAGE = "Fullmag API request timed out";
const HELD_STUDY_RETIREMENT_MAX_RETRIES = 3;
const FAST_POLL_TIMEOUT_MS = 15_000;
const STANDARD_REQUEST_TIMEOUT_MS = 30_000;
const LONG_OPERATION_TIMEOUT_MS = 180_000;
const MAX_RETRY_BACKOFF_MS = 5_000;
const MAX_RETRY_AFTER_MS = 15_000;

function isTransportUnavailableResponse(
  response: Response,
  expectedApiInstance: string | null,
): boolean {
  return (
    !response.ok &&
    response.status >= 500 &&
    response.headers.get(API_CONTRACT_VERSION_HEADER) == null &&
    (expectedApiInstance == null ||
      response.headers.get(API_INSTANCE_HEADER) == null ||
      response.headers.get(API_INSTANCE_HEADER) === expectedApiInstance)
  );
}

function isAbortError(error: unknown): boolean {
  return (
    (error instanceof DOMException && error.name === "AbortError") ||
    (error instanceof Error && error.name === "AbortError")
  );
}

function isTimeoutError(error: unknown): boolean {
  return (
    (error instanceof DOMException && error.name === "TimeoutError") ||
    (error instanceof Error && error.name === "TimeoutError")
  );
}

function parseInternalTimeoutHeader(raw: string | null): number | undefined {
  if (raw === null) return undefined;
  const parsed = Number.parseInt(raw, 10);
  return Number.isFinite(parsed) && parsed >= 0 ? parsed : undefined;
}

function parseInternalPriorityHeader(
  raw: string | null,
): "high" | "low" | "auto" | undefined {
  if (raw === "high" || raw === "low" || raw === "auto") return raw;
  return undefined;
}

function resolveRequestTimeoutMs(
  method: string,
  path: string,
  overrideMs: number | undefined,
): number | null {
  if (overrideMs === 0) return null;
  if (typeof overrideMs === "number" && overrideMs > 0) return overrideMs;
  const pathname = path.split("?", 1)[0];
  if (
    pathname === PLATFORM_HEALTH_PATH ||
    pathname === PLATFORM_PUBLIC_CONTEXT_PATH ||
    pathname === PLATFORM_RUNTIME_CONTEXT_PATH ||
    pathname === PLATFORM_RUNTIME_SERVICE_PATH ||
    pathname === PLATFORM_GPUS_PATH ||
    pathname === PLATFORM_COMPUTE_NODES_PATH ||
    pathname === SESSION_STATUS_PATH ||
    pathname === DIAGNOSTICS_SESSION_ERRORS_PATH
  ) {
    return FAST_POLL_TIMEOUT_MS;
  }
  if (
    pathname.endsWith("/download") ||
    pathname.endsWith("/upload") ||
    pathname.endsWith("/archive") ||
    pathname.endsWith("/data/artifacts/content")
  ) {
    return null;
  }
  // Apply runs a bounded 30 s Python helper. Leave time for staging and
  // returning its diagnostic before aborting the single POST attempt.
  if (method === "POST" && pathname.endsWith("/model/script/apply")) {
    return 45_000;
  }
  // Cold OCC assembly and tessellation have a 360 s server budget. Allow
  // the binary response to arrive before an expensive GET would be retried.
  if (method === "GET" && pathname.endsWith("/meshing/cad-entities.bin")) {
    return 375_000;
  }
  if (
    pathname.includes("/analysis/") ||
    pathname.includes("/meshing/") ||
    pathname.includes("/simulation/commands") ||
    pathname.includes("/simulation/preparation") ||
    pathname.includes("/data/fields") ||
    pathname.includes("/playback") ||
    pathname.includes("/export") ||
    pathname.includes("/persistence/projects/") ||
    pathname.includes("/persistence/imports/") ||
    pathname.includes("/persistence/assets/") ||
    method === "PUT"
  ) {
    return LONG_OPERATION_TIMEOUT_MS;
  }
  return STANDARD_REQUEST_TIMEOUT_MS;
}

function composeAttemptSignal(
  userSignal: AbortSignal | null | undefined,
  timeoutMs: number | null,
): {
  readonly signal: AbortSignal | undefined;
  readonly didTimeout: () => boolean;
  readonly cleanup: () => void;
} {
  if (timeoutMs === null || timeoutMs <= 0) {
    return {
      signal: userSignal ?? undefined,
      didTimeout: () => false,
      cleanup: () => {},
    };
  }

  const abortSignalCtor = globalThis.AbortSignal as
    | (typeof AbortSignal & {
        timeout?: (ms: number) => AbortSignal;
        any?: (signals: AbortSignal[]) => AbortSignal;
      })
    | undefined;

  if (typeof abortSignalCtor?.timeout === "function") {
    const timeoutSignal = abortSignalCtor.timeout(timeoutMs);
    if (!userSignal) {
      return {
        signal: timeoutSignal,
        didTimeout: () => timeoutSignal.aborted,
        cleanup: () => {},
      };
    }
    if (typeof abortSignalCtor.any === "function") {
      return {
        signal: abortSignalCtor.any([userSignal, timeoutSignal]),
        didTimeout: () => !userSignal.aborted && timeoutSignal.aborted,
        cleanup: () => {},
      };
    }
  }

  const controller = new AbortController();
  let timedOut = false;
  const timer = globalThis.setTimeout(() => {
    timedOut = true;
    controller.abort(new DOMException("The operation timed out.", "TimeoutError"));
  }, timeoutMs);
  const onUserAbort = () => {
    globalThis.clearTimeout(timer);
    controller.abort(userSignal?.reason);
  };
  if (userSignal) {
    if (userSignal.aborted) {
      onUserAbort();
    } else {
      userSignal.addEventListener("abort", onUserAbort, { once: true });
    }
  }
  return {
    signal: controller.signal,
    didTimeout: () => timedOut,
    cleanup: () => {
      globalThis.clearTimeout(timer);
      userSignal?.removeEventListener("abort", onUserAbort);
    },
  };
}

function parseRetryAfterMs(headerValue: string | null): number | null {
  if (!headerValue) return null;
  const trimmed = headerValue.trim();
  if (!trimmed) return null;
  if (/^\d+$/.test(trimmed)) {
    const seconds = Number.parseInt(trimmed, 10);
    return Number.isFinite(seconds) && seconds >= 0 ? seconds * 1000 : null;
  }
  const timestamp = Date.parse(trimmed);
  if (Number.isNaN(timestamp)) return null;
  return Math.max(0, timestamp - Date.now());
}

function computeRetryDelayMs(
  baseDelayMs: number,
  attempt: number,
  retryAfterHeader: string | null,
): number {
  if (baseDelayMs <= 0) return 0;
  const retryAfterMs = parseRetryAfterMs(retryAfterHeader);
  if (retryAfterMs !== null) {
    return Math.min(Math.max(retryAfterMs, baseDelayMs), MAX_RETRY_AFTER_MS);
  }
  const exponential = Math.min(
    baseDelayMs * Math.pow(2, Math.max(0, attempt - 1)),
    MAX_RETRY_BACKOFF_MS,
  );
  const jitterFactor = 0.75 + 0.5 * Math.random();
  return Math.round(exponential * jitterFactor);
}

function retryableGetStatus(method: string, status: number): boolean {
  return (
    method === "GET" &&
    (status === 408 ||
      status === 429 ||
      status === 502 ||
      status === 503 ||
      status === 504)
  );
}

async function delayRetry(
  delayMs: number,
  signal: AbortSignal | null | undefined,
): Promise<void> {
  if (delayMs <= 0) return;
  await new Promise<void>((resolve, reject) => {
    const timer = globalThis.setTimeout(resolve, delayMs);
    signal?.addEventListener(
      "abort",
      () => {
        globalThis.clearTimeout(timer);
        reject(new DOMException("Aborted", "AbortError"));
      },
      { once: true },
    );
  });
}

function sanitizeSessionIdOption(sessionId: string | null | undefined): string | null {
  const trimmed = sessionId?.trim();
  if (!trimmed || trimmed === "current") {
    return null;
  }
  return trimmed;
}

function normalizeAuthTokenOption(authToken: string | null | undefined): string | null {
  const trimmed = authToken?.trim();
  return trimmed ? trimmed : null;
}

function resolveBaseUrl(baseUrl: string | undefined): string {
  if (baseUrl !== undefined) {
    return normalizeControlRoomApiBase(baseUrl) ?? baseUrl.replace(/\/+$/, "");
  }

  if (typeof window !== "undefined") {
    return window.location.origin;
  }

  return "http://localhost";
}

function resolveDefaultFetch(): FetchLike {
  if (typeof globalThis.fetch !== "function") {
    throw new ControlRoomApiError("Fetch API is not available", 0);
  }

  return globalThis.fetch.bind(globalThis);
}

function createRequestId(): string {
  return safeRandomUuid();
}

async function normalizeFetchInput(
  input: RequestInfo | URL,
  init: RequestInit | undefined,
): Promise<{ init: RequestInit; method: string; url: string }> {
  if (typeof Request !== "undefined" && input instanceof Request) {
    const method = init?.method ?? input.method;
    let body = init?.body;

    if (
      body === undefined &&
      method !== "GET" &&
      method !== "HEAD" &&
      input.body != null
    ) {
      body = await input.clone().arrayBuffer();
    }

    return {
      init: {
        ...init,
        body,
        cache: init?.cache ?? input.cache,
        headers: init?.headers ?? input.headers,
        redirect: init?.redirect ?? input.redirect,
        signal: init?.signal ?? input.signal,
      },
      method,
      url: input.url,
    };
  }

  return {
    init: init ?? {},
    method: init?.method ?? "GET",
    url: String(input),
  };
}

function pathFromUrl(url: string): string {
  try {
    const parsed = new URL(url);
    return `${parsed.pathname}${parsed.search}`;
  } catch {
    return url;
  }
}

function requireExactContentRange(
  value: string | null | undefined,
  expectedStart: number,
  requestedEnd: number,
  expectedTotal?: number,
): { end: number; start: number; total: number } {
  const match = value ? /^bytes\s+(\d+)-(\d+)\/(\d+)$/i.exec(value.trim()) : null;
  if (!match) {
    throw new ControlRoomApiError("Expected an exact topology Content-Range header", 0);
  }
  const start = Number(match[1]);
  const end = Number(match[2]);
  const total = Number(match[3]);
  if (
    !Number.isSafeInteger(start) ||
    !Number.isSafeInteger(end) ||
    !Number.isSafeInteger(total) ||
    total <= 0 ||
    start !== expectedStart ||
    end !== Math.min(requestedEnd, total - 1) ||
    (expectedTotal !== undefined && total !== expectedTotal)
  ) {
    throw new ControlRoomApiError(
      `Unexpected topology Content-Range: expected bytes ${expectedStart}-${Math.min(requestedEnd, (expectedTotal ?? total) - 1)}/${expectedTotal ?? total}, got ${value}`,
      0,
    );
  }
  return { end, start, total };
}

function isStrongEtag(value: string | null | undefined): value is string {
  return Boolean(value && !value.startsWith("W/") && /^"[^"\r\n]*"$/.test(value));
}

function sequentialTopologyOffsets(count: number, arity: number): Uint32Array {
  const offsets = new Uint32Array(count + 1);
  for (let index = 0; index <= count; index += 1) {
    offsets[index] = index * arity;
  }
  return offsets;
}

function scalarWindowQueryParams(query: ScalarWindowQuery): QueryParams {
  return {
    columns:
      query.columns && query.columns.length > 0
        ? query.columns.join(",")
        : undefined,
    limit: query.limit,
    since_revision: query.sinceRevision,
    tail: query.tail,
  };
}

function fieldMetaQueryParams(query: FieldMetaQuery): QueryParams {
  return {
    carrier_id: query.carrier_id ?? undefined,
    expected_carrier_revision: query.expected_carrier_revision ?? undefined,
    view: query.view ?? undefined,
    component: query.component ?? undefined,
    owner_object_id: query.owner_object_id ?? undefined,
    scope_id: normalizeFieldMetaScopeId(
      query.scope_kind,
      query.scope_id,
    ) ?? undefined,
    scope_kind: query.scope_kind ?? undefined,
    snapshot_id: query.snapshot_id ?? undefined,
    stage_id: query.stage_id ?? undefined,
  };
}

function fieldAvailabilityQueryParams(query: FieldAvailabilityQuery): QueryParams {
  return {
    stage_id: query.stage_id ?? undefined,
    carrier_id: query.carrier_id ?? undefined,
    expected_carrier_revision: query.expected_carrier_revision ?? undefined,
    view: query.view ?? undefined,
    target_id: query.target_id ?? undefined,
    scope_kind: query.scope_kind ?? undefined,
    scope_id: query.scope_id ?? undefined,
    owner_object_id: query.owner_object_id ?? undefined,
  };
}

function fieldVectorQueryParams(query: FieldVectorQuery): QueryParams {
  return canonicalFieldVectorQueryParams(canonicalFieldVectorQuery("m", query));
}

function parseFieldVectorPendingResponse(
  data: unknown,
): FieldVectorPendingResponse {
  let value: unknown = data;
  if (value instanceof ArrayBuffer) {
    try {
      value = JSON.parse(new TextDecoder().decode(value));
    } catch {
      throw new ControlRoomApiError(
        "Invalid pending field-vector response body",
        202,
      );
    }
  }
  if (!value || typeof value !== "object") {
    throw new ControlRoomApiError("Invalid pending field-vector response body", 202);
  }
  const pending = value as Record<string, unknown>;
  if (
    pending.state !== "pending" ||
    typeof pending.reason_code !== "string" ||
    typeof pending.retry_after_ms !== "number" ||
    !Number.isFinite(pending.retry_after_ms) ||
    pending.retry_after_ms < 0 ||
    typeof pending.generation_id !== "string" ||
    typeof pending.quantity_id !== "string" ||
    typeof pending.scope_kind !== "string"
  ) {
    throw new ControlRoomApiError("Invalid pending field-vector response body", 202);
  }
  return pending as unknown as FieldVectorPendingResponse;
}

function topologicalChargeQueryParams(
  query: TopologicalChargeQuery,
): QueryParams {
  return {
    plane: query.plane,
    support: query.support,
    profile_samples:
      typeof query.profile_samples === "number"
        ? String(query.profile_samples)
        : query.profile_samples,
    snapshot_id: query.snapshot_id ?? undefined,
    stage_id: query.stage_id ?? undefined,
  };
}

function normalizeFieldMetaScopeId(
  scopeKind: FieldMetaQuery["scope_kind"],
  scopeId: FieldMetaQuery["scope_id"],
): string | null | undefined {
  if (
    scopeKind === "object" &&
    typeof scopeId === "string" &&
    scopeId.startsWith("object:")
  ) {
    return scopeId.slice("object:".length);
  }
  return scopeId;
}

function tableRowsQueryParams(query: TableRowsQuery): QueryParams {
  return {
    columns:
      query.columns && query.columns.length > 0
        ? query.columns.join(",")
        : undefined,
    cursor: query.cursor,
    decimation: query.decimation,
    from_row: query.fromRow,
    from_t: query.fromT,
    include_tail: query.includeTail,
    limit: query.limit,
    target_points: query.targetPoints,
    to_row: query.toRow,
    to_t: query.toT,
  };
}

function byteLengthFromHeaders(headers: Headers): number | null {
  const contentLength = headers.get("content-length");
  if (!contentLength) {
    return null;
  }

  const parsed = Number.parseInt(contentLength, 10);
  return Number.isFinite(parsed) ? parsed : null;
}

async function measureControlRoomApiPerformance<T>(
  name: string,
  task: () => Promise<T>,
): Promise<T> {
  const performanceTarget =
    typeof performance !== "undefined" ? performance : null;
  if (
    !performanceTarget ||
    typeof performanceTarget.mark !== "function" ||
    typeof performanceTarget.measure !== "function"
  ) {
    return task();
  }

  const startMark = `${name}:start`;
  const endMark = `${name}:end`;
  performanceTarget.mark(startMark);
  try {
    return await task();
  } finally {
    performanceTarget.mark(endMark);
    try {
      performanceTarget.measure(name, startMark, endMark);
    } catch {
      // Gracefully ignore measurement errors to prevent crashing the API
    }
    performanceTarget.clearMarks?.(startMark);
    performanceTarget.clearMarks?.(endMark);
  }
}

function nowMs(): number {
  return typeof performance !== "undefined" &&
    typeof performance.now === "function"
    ? performance.now()
    : Date.now();
}

function byteLengthFromBody(body: BodyInit | null | undefined): number | null {
  if (body == null) {
    return 0;
  }

  if (typeof body === "string") {
    return new TextEncoder().encode(body).byteLength;
  }

  if (body instanceof ArrayBuffer) {
    return body.byteLength;
  }

  if (ArrayBuffer.isView(body)) {
    return body.byteLength;
  }

  if (typeof URLSearchParams !== "undefined" && body instanceof URLSearchParams) {
    return new TextEncoder().encode(body.toString()).byteLength;
  }

  if (typeof Blob !== "undefined" && body instanceof Blob) {
    return body.size;
  }

  return null;
}

async function hasApiErrorCode(response: Response, code: string): Promise<boolean> {
  try {
    const payload: unknown = await response.clone().json();
    return parseOpenApiError(payload, response.status).code === code;
  } catch {
    return false;
  }
}

async function resolveResponseDiagnosticDetail({
  attempt,
  method,
  path,
  response,
}: {
  attempt: number;
  method: string;
  path: string;
  response: Response;
}): Promise<string> {
  const base = `attempt ${attempt}`;
  if (method !== "POST" || path !== SIMULATION_COMMANDS_PATH) {
    return base;
  }

  try {
    const payload = (await response.clone().json()) as Record<string, unknown>;
    const details = [base];
    const commandId = stringField(payload.command_id);
    if (commandId) {
      details.push(`command_id=${commandId}`);
    }
    if (typeof payload.accepted === "boolean") {
      details.push(`accepted=${payload.accepted}`);
    }
    const error = stringField(payload.error);
    if (error) {
      details.push(`error=${error}`);
    }
    return details.join("; ");
  } catch {
    return base;
  }
}

function stringField(value: unknown): string | null {
  return typeof value === "string" && value.length > 0 ? value : null;
}

function resolveContractVersionError(
  response: Response,
  options: { allowMissing?: boolean } = {},
): ControlRoomApiError | null {
  const actual = response.headers.get(API_CONTRACT_VERSION_HEADER);
  if (actual == null && options.allowMissing) {
    return null;
  }
  if (actual === EXPECTED_API_CONTRACT_VERSION) {
    return null;
  }

  return new ControlRoomApiError(
    `API contract version mismatch: expected ${EXPECTED_API_CONTRACT_VERSION}, got ${actual ?? "missing"}`,
    0,
  );
}

function readOpenApiResult<T>(result: {
  data?: unknown;
  error?: unknown;
  response?: Response;
}): T {
  const response = result.response;

  if (!response) {
    throw new ControlRoomApiError("OpenAPI transport returned no response", 0);
  }

  if (response.status === 304) {
    return undefined as T;
  }

  if (!response.ok) {
    const apiError = parseOpenApiError(result.error, response.status);
    throw new ControlRoomApiError(
      apiError.message,
      response.status,
      response.headers.get("x-request-id"),
      apiError.code,
      apiError.details,
    );
  }

  return result.data as T;
}

interface ParsedOpenApiError {
  code: string | null;
  details: Readonly<Record<string, unknown>> | null;
  message: string;
}

function parseOpenApiError(error: unknown, status?: number): ParsedOpenApiError {
  if (error == null) {
    return { code: null, details: null, message: "Request failed" };
  }

  if (error instanceof ArrayBuffer) {
    const text = new TextDecoder().decode(error);
    if (!text) {
      return { code: null, details: null, message: "Request failed" };
    }
    try {
      return parseOpenApiError(JSON.parse(text), status);
    } catch {
      return { code: null, details: null, message: formatPlainErrorBody(status ?? 0, text) };
    }
  }

  if (typeof error === "string") {
    return { code: null, details: null, message: formatPlainErrorBody(status ?? 0, error) };
  }

  if (typeof error === "object" && !Array.isArray(error)) {
    const record = error as Record<string, unknown>;
    const code =
      typeof record.code === "string"
        ? record.code
        : typeof record.error_code === "string"
          ? record.error_code
          : null;
    if (typeof record.message === "string") {
      return { code, details: record, message: record.message };
    }
    if (typeof record.error === "string") {
      return { code, details: record, message: record.error };
    }
    return { code, details: record, message: "Request failed" };
  }

  return { code: null, details: null, message: "Request failed" };
}

async function parseResponseError(response: Response): Promise<ParsedOpenApiError> {
  try {
    const text = await response.text();
    if (!text) {
      return {
        code: null,
        details: null,
        message: `Request failed with status ${response.status}`,
      };
    }

    try {
      return parseOpenApiError(JSON.parse(text), response.status);
    } catch {
      return {
        code: null,
        details: null,
        message: formatPlainErrorBody(response.status, text),
      };
    }
  } catch {
    return {
      code: null,
      details: null,
      message: `Request failed with status ${response.status}`,
    };
  }
}

const MAX_PLAIN_ERROR_CHARS = 240;

/**
 * Gateways and proxies may answer with HTML or long plain text. Present a
 * short, markup-free summary with the HTTP status instead of the raw body.
 */
function formatPlainErrorBody(status: number, text: string): string {
  const looksLikeMarkup = /<\s*(?:!doctype|html|head|body)\b/i.test(text);
  const titleMatch = looksLikeMarkup ? /<title[^>]*>([^<]*)<\/title>/i.exec(text) : null;
  const plain = (titleMatch?.[1] ?? (looksLikeMarkup ? "" : text))
    .replace(/<[^>]*>/g, " ")
    .replace(/\s+/g, " ")
    .trim();
  if (!plain) {
    return `Request failed with status ${status} (non-JSON response)`;
  }
  const bounded = plain.length > MAX_PLAIN_ERROR_CHARS
    ? `${plain.slice(0, MAX_PLAIN_ERROR_CHARS)}…`
    : plain;
  return looksLikeMarkup ? `Request failed with status ${status}: ${bounded}` : bounded;
}
