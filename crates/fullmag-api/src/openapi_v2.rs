//! Native OpenAPI v2 spec assembly.

use serde_json::{json, Value};
use utoipa::OpenApi;

/// Fullmag OpenAPI v2 document assembled from bounded `#[derive(OpenApi)]` sub-docs
/// so `rustc` never overflows its default stack while expanding `utoipa` builders.
pub struct ApiDoc;

impl utoipa::OpenApi for ApiDoc {
    fn openapi() -> utoipa::openapi::OpenApi {
        let mut doc = ApiDocPart1::openapi();
        doc.merge(ApiDocPart2::openapi());
        doc.merge(ApiDocPart3::openapi());
        doc.merge(ApiDocPart4::openapi());
        doc.merge(ApiDocPart5::openapi());
        doc.merge(ApiDocPart6::openapi());
        doc.merge(ApiDocPart7::openapi());
        doc.merge(ApiDocPart8::openapi());
        doc.merge(ApiDocPart9::openapi());
        doc.merge(ApiDocPart10::openapi());
        doc.merge(ApiDocPart11::openapi());
        doc.merge(ApiDocPart12::openapi());
        doc.merge(ApiDocStudySweeps::openapi());
        doc.merge(ApiDocFmrStudy::openapi());
        doc.merge(ApiDocParametricCube::openapi());
        doc.merge(ApiDocSessionlessAnalysis::openapi());
        doc.merge(ApiDocMagneticTextures::openapi());
        doc.merge(ApiDocAnalyticalModels::openapi());
        doc.merge(crate::router_v2::handlers::platform::microlab::RunnerApi::openapi());
        doc
    }
}

#[derive(OpenApi)]
#[openapi(
    paths(
        crate::router_v2::handlers::sessions::fmr_study::export_relax_handoff,
        crate::router_v2::handlers::sessions::fmr_study::export_relax_reference,
        crate::router_v2::handlers::sessions::fmr_study::import_relax_handoff,
        crate::router_v2::handlers::sessions::fmr_study::export_fmr_band,
    ),
    components(schemas(
        crate::router_v2::handlers::sessions::fmr_study::FmrBand,
        crate::router_v2::handlers::sessions::fmr_study::FmrPoint,
        crate::router_v2::handlers::sessions::fmr_study::HandoffPayload,
        crate::router_v2::handlers::sessions::fmr_study::HandoffPin,
    ))
)]
struct ApiDocFmrStudy;

#[derive(OpenApi)]
#[openapi(
    paths(
        crate::router_v2::handlers::model::imported_surface::get_imported_source_surface,
        crate::router_v2::handlers::model::imported_surface::get_imported_source_surface_topology,
        crate::router_v2::handlers::platform::compute_profiles::get_compute_profiles,
        crate::router_v2::handlers::platform::compute_profiles::post_compute_profile,
        crate::router_v2::handlers::platform::compute_preview::post_compute_preview,
        crate::router_v2::handlers::platform::compute_nodes::get_compute_nodes,
        crate::router_v2::handlers::platform::compute_nodes::get_compute_node,
        crate::router_v2::handlers::platform::compute_nodes::get_compute_node_policy,
        crate::router_v2::handlers::platform::compute_nodes::put_compute_node_policy,
        crate::router_v2::handlers::platform::compute_queue::get_compute_queue,
        crate::router_v2::handlers::platform::compute_allocations::get_compute_allocation,
        crate::router_v2::handlers::platform::gpus::get_platform_gpus,
        crate::router_v2::handlers::platform::gpus::post_recommend_gpu,
        crate::router_v2::handlers::platform::realtime::get_asyncapi_document,
        crate::router_v2::handlers::platform::realtime::get_asyncapi_docs,
        crate::router_v2::handlers::platform::realtime::get_communication_policy,
        crate::router_v2::handlers::platform::realtime::patch_communication_policy,
        crate::router_v2::handlers::platform::realtime::ws_current_live,
        crate::router_v2::handlers::sessions::create,
        crate::router_v2::handlers::sessions::status::get_status,
        crate::router_v2::handlers::sessions::thumbnail::get_thumbnail,
        crate::router_v2::handlers::sessions::thumbnail::put_thumbnail,
        crate::router_v2::handlers::sessions::files::list_session_files,
        crate::router_v2::handlers::sessions::files::upload_session_files,
        crate::router_v2::handlers::sessions::files::mkdir_session_files,
        crate::router_v2::handlers::sessions::files::rename_session_files,
        crate::router_v2::handlers::sessions::files::delete_session_file,
        crate::router_v2::handlers::sessions::files::download_session_file,
        crate::router_v2::handlers::sessions::files::read_session_file,
        crate::router_v2::handlers::sessions::files::import_asset_from_session,
        crate::router_v2::handlers::sessions::gpu_reservation::get_session_gpu_reservation,
        crate::router_v2::handlers::sessions::gpu_reservation::put_session_gpu_reservation,
        crate::router_v2::handlers::sessions::gpu_reservation::delete_session_gpu_reservation,
        crate::router_v2::handlers::sessions::preview::create_preview,
        crate::router_v2::handlers::sessions::preview::create_preview_from_script,
        crate::router_v2::handlers::sessions::preview::get_preview,
        crate::router_v2::handlers::sessions::preview::close_preview,
        crate::router_v2::handlers::data::domain::get_domain_meta,
        crate::router_v2::handlers::data::domain::get_fdm_multilayer_layout,
        crate::router_v2::handlers::data::domain::get_fdm_multilayer_layer_active_mask,
        crate::router_v2::handlers::data::domain::get_fdm_multilayer_layer_region_membership,
        crate::router_v2::handlers::data::domain::get_fdm_multilayer_layer_region_memberships,
        crate::router_v2::handlers::data::domain::get_domain_topology,
        crate::router_v2::handlers::data::domain::get_domain_slice_mesh_overlay,
    ),
    components(schemas(
        crate::schemas::imported_surface::ImportedSourceSurfaceQuery,
        crate::schemas::instances::InstanceSessionSummary,
        crate::schemas::instances::DiscoveredInstance,
        crate::schemas::instances::InstanceDiscoveryResource,
        crate::schemas::runtime_service::RuntimeServiceStatusResource,
        crate::schemas::runtime_service::RuntimeServiceStatusState,
        crate::schemas::runtime_service::RuntimeServiceStatusReason,
        crate::schemas::output_storage::OutputDataFormatSchema,
        crate::schemas::output_storage::TempCleanupSchema,
        crate::schemas::output_storage::ExistingOutputSchema,
        crate::schemas::output_storage::OutputStorageSettingsSchema,
        crate::schemas::output_storage::OutputStorageDefaultsRequest,
        crate::schemas::output_storage::OutputStorageDefaultsResource,
        crate::server_mode::ServerDeploymentMode,
        crate::schemas::runtime_context::PublicRuntimeContextResource,
        crate::schemas::runtime_context::RuntimeContextCapabilities,
        crate::schemas::runtime_context::RuntimeContextResource,
        crate::schemas::server_fs::ServerFsEntryKind,
        crate::schemas::server_fs::ServerFsRootKind,
        crate::schemas::server_fs::ServerFsRootResource,
        crate::schemas::server_fs::ServerFsRootsResponse,
        crate::schemas::server_fs::ServerFsEntryResource,
        crate::schemas::server_fs::ServerFsBrowseResponse,
        crate::schemas::server_fs::ServerFsMkdirRequest,
        crate::schemas::server_fs::ServerFsRenameRequest,
        crate::schemas::server_fs::ServerFsDeleteResponse,
        crate::schemas::server_fs::ServerFsReadResponse,
        crate::schemas::server_fs::UploadConflictPolicy,
        crate::schemas::server_fs::ServerFsUploadedFileResource,
        crate::schemas::server_fs::ServerFsUploadResponse,
        crate::schemas::server_fs::WorkspaceItemContentResource,
        crate::schemas::session_files::SessionFileEntryResource,
        crate::schemas::session_files::SessionFileListResource,
        crate::schemas::session_files::SessionFileMkdirRequest,
        crate::schemas::session_files::SessionFileRenameRequest,
        crate::schemas::session_files::SessionFileDeleteResponse,
        crate::schemas::session_files::SessionFileReadResponse,
        crate::schemas::session_files::SessionUploadedFileResource,
        crate::schemas::session_files::SessionFileUploadResponse,
        crate::schemas::session_files::SessionAssetImportFromSessionRequest,
        crate::schemas::session_files::SessionAssetImportFromSessionResponse,
        crate::schemas::server_projects::ServerProjectOpenPathRequest,
        crate::schemas::server_projects::ServerProjectDocumentMode,
        crate::schemas::server_projects::ServerProjectDocumentResource,
        crate::schemas::server_projects::ProjectServerSaveRequest,
        crate::schemas::server_projects::ProjectServerSaveDurabilityResource,
        crate::schemas::server_projects::ProjectServerSaveResource,
        crate::schemas::server_projects::ProjectOutcomePreviewInput,
        crate::schemas::server_projects::ProjectServerRecordOutcomeRequest,
        crate::schemas::server_projects::SessionArchiveRequiresImportErrorResource,
        crate::schemas::server_projects::ServerProjectDownloadQuery,
        crate::schemas::server_projects::ServerProjectUploadResponse,
        crate::schemas::server_projects::StagedSessionImportUploadResponse,
        crate::material_library::MaterialLibraryResource,
        crate::material_library::MaterialLibraryEntryResource,
        crate::material_library::MaterialLibraryMutationResource,
        crate::material_library::MaterialLibraryWriteRequest,
        crate::material_library::MaterialVersionPublishRequest,
        crate::material_library::MaterialVersionUpdateRequest,
        crate::material_library::MaterialVersionMutationResource,
        crate::material_library::PublishedMaterialVersion,
        crate::router_v2::handlers::material_library::MaterialLibraryUpdateRequest,
        crate::router_v2::handlers::material_library::MaterialLibraryDeleteRequest,
        crate::router_v2::handlers::material_library::MaterialLibraryDeleteResource,
        fullmag_authoring::MaterialClass,
        fullmag_authoring::MaterialElasticSymmetry,
        fullmag_authoring::MaterialMechanicalDamping,
        fullmag_authoring::MaterialMagnetoelasticKind,
        fullmag_authoring::MaterialAnisotropyReference,
        fullmag_authoring::SceneMaterialSource,
        fullmag_authoring::SceneMaterialVersionSource,
        fullmag_authoring::SceneMaterialSourceKind,
        fullmag_authoring::SceneMaterialSourceProperties,
        fullmag_authoring::SceneMaterialReference,
        crate::schemas::workspace_items::WorkspaceItemKind,
        crate::schemas::workspace_items::WorkspaceItemStatus,
        crate::schemas::workspace_items::WorkspaceItem,
        crate::schemas::workspace_items::WorkspaceOpenState,
        crate::schemas::workspace_items::WorkspaceOutcome,
        crate::schemas::workspace_items::WorkspaceItemList,
        crate::schemas::workspace_items::WorkspaceArchivedResult,
        crate::schemas::workspace_items::WorkspaceArchivedResultList,
        crate::schemas::workspace_items::WorkspaceEvent,
        crate::schemas::workspace_items::WorkspaceItemDetail,
        crate::schemas::workspace_items::WorkspaceHistory,
        crate::schemas::workspace_items::WorkspacePinRequest,
    )),
    tags(
        (name = "platform", description = "Server-level health, capabilities, and API documents"),
        (name = "server_fs", description = "Jailed server filesystem browser, text readback, streaming upload and download"),
        (name = "sessions", description = "Session discovery, current session summary, status, and realtime events"),
        (name = "model", description = "Canonical simulation model, authoring scene, study, script, and transactions"),
        (name = "meshing", description = "Meshing policies, builds, solver meshes, topology, quality, and reports"),
        (name = "simulation", description = "Commands, runs, stages, solver status, and energy read-models"),
        (name = "data", description = "Quantities, fields, scalar histories, domain data, and artifacts"),
        (name = "visualization", description = "Renderer display selection and presentation state"),
        (name = "workspace", description = "Workspace shell state owned by the frontend"),
        (name = "workspace_items", description = "Per-user recent projects, scripts and result folders (shared workspace database)"),
        (name = "analysis", description = "Analysis products such as eigenmodes and dispersion"),
        (name = "persistence", description = "Session checkpoints, exports, imports, assets, and recovery"),
        (name = "diagnostics", description = "Runtime diagnostics, GPU telemetry, and engine logs"),
    ),
    info(
        title = "Fullmag API v2",
        version = "2.0.0",
        description = "Professional session-scoped API for Fullmag platform, simulation control, data, visualization, and diagnostics.",
    )
)]
struct ApiDocPart1;

#[derive(OpenApi)]
#[openapi(
    paths(
        crate::router_v2::handlers::data::material_fields::get_material_field_data_catalog,
        crate::router_v2::handlers::data::material_fields::get_material_field_data,
        crate::router_v2::handlers::data::mesh_region_membership::get_mesh_region_memberships,
        crate::router_v2::handlers::data::mesh_region_membership::get_mesh_region_membership,
        crate::router_v2::handlers::data::fdm_region_membership::get_fdm_region_memberships,
        crate::router_v2::handlers::data::fdm_region_membership::get_fdm_region_membership_binary,
        crate::router_v2::handlers::data::fdm_region_membership::get_fdm_region_membership_binary_scoped,
        crate::router_v2::handlers::data::frozen_spins::get_frozen_spins_resolved_mask,
        crate::router_v2::handlers::data::quantities::get_quantities_catalog,
        crate::router_v2::handlers::data::observation_frames::list_observation_frames,
        crate::router_v2::handlers::data::observation_frames::get_observation_frame,
        crate::router_v2::handlers::data::observation_frames::get_observation_frame_magnetization,
        crate::router_v2::handlers::data::fields::get_field_catalog,
        crate::router_v2::handlers::data::fields::get_field_availability,
        crate::router_v2::handlers::data::fields::get_field_meta,
        crate::router_v2::handlers::data::fields::get_field_vector,
        crate::router_v2::handlers::data::fields::get_field_projection_meta,
        crate::router_v2::handlers::data::fields::get_field_projection_scalar,
        crate::router_v2::handlers::data::fields::get_field_projection_matrix_json,
        crate::router_v2::handlers::data::fields::get_field_projection_render_png,
        crate::router_v2::handlers::data::fields::get_field_projection_empty_mask,
        crate::router_v2::handlers::data::fields::get_field_projection_profile,
        crate::router_v2::handlers::data::fields::get_field_slice_meta,
        crate::router_v2::handlers::data::fields::get_field_slice_scalar,
        crate::router_v2::handlers::data::fields::get_field_slice_matrix_json,
        crate::router_v2::handlers::data::fields::get_field_slice_render_png,
        crate::router_v2::handlers::data::fields::get_field_slice_arrows,
        crate::router_v2::handlers::data::planar_fields::get_planar_field_meta,
        crate::router_v2::handlers::data::planar_fields::get_planar_field_scalar,
        crate::router_v2::handlers::data::planar_fields::get_planar_field_vectors,
        crate::router_v2::handlers::data::planar_fields::get_planar_field_empty_mask,
        crate::router_v2::handlers::data::planar_fields::get_planar_field_mesh_overlay,
        crate::router_v2::handlers::data::planar_fields::get_planar_field_probe,
        crate::router_v2::handlers::data::planar_fields::get_planar_field_render_png,
        crate::router_v2::handlers::data::planar_fields::get_planar_default_field_meta,
        crate::router_v2::handlers::data::planar_fields::get_planar_default_field_scalar,
        crate::router_v2::handlers::data::planar_fields::get_planar_default_field_vectors,
        crate::router_v2::handlers::data::planar_fields::get_planar_default_field_empty_mask,
        crate::router_v2::handlers::data::planar_fields::get_planar_default_field_mesh_overlay,
        crate::router_v2::handlers::data::planar_fields::get_planar_default_field_probe,
        crate::router_v2::handlers::data::planar_fields::planar_profile::get_planar_field_profile,
        crate::router_v2::handlers::data::planar_fields::planar_profile::get_planar_default_field_profile,
    ),
    components(schemas(
        crate::schemas::workspace_items::WorkspaceForgetResult,
        crate::schemas::workspace_items::WorkspaceAddRequest,
        crate::schemas::workspace_items::WorkspaceRoot,
        crate::schemas::workspace_items::WorkspaceRootsSource,
        crate::schemas::workspace_items::WorkspaceRoots,
        crate::schemas::workspace_items::WorkspaceRootsRequest,
        crate::schemas::workspace_items::WorkspaceScanRequest,
        crate::schemas::workspace_items::WorkspaceThumbnailOrigin,
        crate::schemas::workspace_items::WorkspaceScanReport,
        crate::schemas::workspace_items::ItemDetail,
        crate::schemas::workspace_items::ProjectDetail,
        crate::schemas::workspace_items::ProjectSummary,
        crate::schemas::workspace_items::ModelSummary,
        crate::schemas::workspace_items::ExecutionSummary,
        crate::schemas::workspace_items::OutputsSummary,
        crate::schemas::workspace_items::Author,
        crate::schemas::workspace_items::Citation,
        crate::schemas::workspace_items::HistoryEntry,
        crate::schemas::workspace_items::ProjectRun,
        crate::schemas::workspace_items::PreviewInfo,
        crate::schemas::workspace_items::ScriptDetail,
        crate::schemas::workspace_items::ResultDetail,
        crate::schemas::workspace_items::ResultGrid,
        crate::schemas::workspace_items::FrameEntry,
        crate::schemas::workspace_items::FramesStageCount,
        crate::schemas::workspace_items::FramesSummary,
        crate::schemas::workspace_items::FramesPage,
        crate::schemas::workspace_items::SavedPlaybackResource,
        crate::schemas::workspace_items::SavedPlaybackFemMesh,
        crate::schemas::workspace_items::SavedPlaybackStage,
        crate::schemas::workspace_items::WorkspacePlaybackGeometryQuery,
        crate::schemas::workspace_items::WorkspaceSetting,
        crate::schemas::workspace_items::WorkspaceSettingRequest,
        crate::router_v2::handlers::workspace_drafts::WorkspaceDraft,
        crate::router_v2::handlers::workspace_drafts::WorkspaceDraftList,
        crate::router_v2::handlers::workspace_drafts::WorkspaceDraftRestored,
        crate::router_v2::handlers::workspace_limits::WorkspaceLimitsResource,
        crate::router_v2::handlers::workspace_limits::WorkspaceLimitsPatch,
        crate::resource_limits::WorkspaceLimit,
        crate::resource_limits::WorkspaceLimitChange,
        crate::resource_limits::LimitId,
        crate::resource_limits::LimitCategory,
        crate::resource_limits::LimitUnit,
        crate::resource_limits::LimitEnforcement,
        crate::resource_limits::LimitScope,
        crate::resource_limits::LimitWarning,
        crate::resource_limit_approval::LimitApprovalResource,
        crate::resource_limit_approval::LimitApprovalPhase,
        crate::resource_limit_approval::LimitApprovalStatus,
        crate::resource_limit_approval::LimitDecisionAction,
        crate::router_v2::handlers::workspace_limit_approvals::LimitDecisionRequest,
        fullmag_workspace_inspect::manifest::RunSource,
        fullmag_workspace_inspect::manifest::StageSummary,
        fullmag_workspace_inspect::manifest::RunOutput,
        crate::schemas::sessions::CreateSessionRequest,
        crate::schemas::sessions::CreateSessionResponse,
        crate::schemas::sessions::SessionListResource,
        crate::schemas::sessions::SessionSummaryResource,
        crate::schemas::sessions::SessionThumbnailUploadRequest,
        crate::schemas::sessions::SessionThumbnailUploadResponse,
        crate::router_v2::handlers::sessions::preview::CreateSessionPreviewRequest,
        crate::schemas::sessions::ScratchSceneSchemaVersion,
        crate::schemas::sessions::ScratchSceneDocumentResource,
        crate::schemas::sessions::ScratchSessionBackend,
        crate::schemas::sessions::ScratchSessionDevice,
        crate::schemas::sessions::ScratchSessionPrecision,
        crate::schemas::sessions::ScratchSessionRevisionsResource,
        crate::schemas::sessions::ScratchSessionStatusResource,
        crate::schemas::sessions::SessionExecutionResource,
        crate::schemas::status::LiveStatus,
        crate::schemas::status::SessionSummary,
        crate::schemas::status::RunSummary,
        crate::schemas::status::SolverSummary,
        crate::schemas::status::SessionLifecycleSummary,
        crate::schemas::status::SessionResourceLifecycle,
        crate::schemas::status::SessionConnectivity,
        crate::schemas::status::SessionCommandability,
        crate::schemas::status::DisplaySelection,
        crate::schemas::status::DomainSummary,
        crate::schemas::status::ResourceRevisionMap,
        crate::schemas::mode_composition::ModeCompositionResource,
        crate::schemas::mode_composition::ModeCompositionLifecycle,
        crate::schemas::mode_composition::ModeCompositionPatch,
        crate::schemas::mode_composition::ModeCompositionDatasetPatch,
        crate::schemas::mode_composition::ModeCompositionOperation,
        crate::schemas::mode_composition::ModeCompositionLayer,
        crate::schemas::mode_composition::EigenModeResourceRef,
        crate::schemas::mode_composition::ModeCompositionPhaseClock,
        crate::schemas::mode_composition::ModeFieldRepresentation,
        crate::schemas::mode_composition::ModeFieldComponent,
        crate::schemas::mode_composition::ModeFieldNormalization,
    ))
)]
struct ApiDocPart2;

#[derive(OpenApi)]
#[openapi(
    paths(
        crate::router_v2::handlers::data::planar_fields::get_planar_default_field_render_png,
        crate::router_v2::handlers::data::scalars::get_scalars,
        crate::router_v2::handlers::data::scalars::get_historical_scalars,
        crate::router_v2::handlers::data::stage_results::get_study_stage_results,
        crate::router_v2::handlers::persistence::solutions::study_state::list_project_study_results,
        crate::router_v2::handlers::persistence::solutions::study_state::get_study_result_state,
        crate::router_v2::handlers::persistence::solutions::study_state::get_study_result_magnetization,
        crate::router_v2::handlers::persistence::solutions::study_state::get_study_result_topology,
        crate::router_v2::handlers::persistence::solutions::study_state::get_study_result_support,
        crate::router_v2::handlers::persistence::solutions::study_state::get_study_result_scalars,
        crate::router_v2::handlers::data::tables::list_tables,
        crate::router_v2::handlers::data::tables::get_table,
        crate::router_v2::handlers::data::tables::get_table_columns,
        crate::router_v2::handlers::data::tables::get_table_rows,
        crate::router_v2::handlers::data::tables::get_table_rows_binary,
        crate::router_v2::handlers::visualization::display::get_display,
        crate::router_v2::handlers::visualization::display::replace_display,
        crate::router_v2::handlers::visualization::display::patch_display,
        crate::router_v2::handlers::visualization::display::get_visualization_state,
        crate::router_v2::handlers::visualization::display::replace_visualization_state,
        crate::router_v2::handlers::visualization::display::patch_visualization_state,
        crate::router_v2::handlers::visualization::display::get_visualization_client_acks,
        crate::router_v2::handlers::sessions::clients::get_session_clients,
        crate::router_v2::handlers::sessions::clients::put_session_client,
        crate::router_v2::handlers::sessions::clients::delete_session_client,
        crate::router_v2::handlers::visualization::display::post_visualization_client_ack,
        crate::router_v2::handlers::visualization::mode_composition::get_active_mode_composition,
        crate::router_v2::handlers::visualization::mode_composition::patch_active_mode_composition,
        crate::router_v2::handlers::workspace::workspace::get_workspace_selection,
        crate::router_v2::handlers::workspace::workspace::replace_workspace_selection,
        crate::router_v2::handlers::workspace::workspace::get_workspace_active_node,
        crate::router_v2::handlers::workspace::workspace::replace_workspace_active_node,
        crate::router_v2::handlers::workspace::workspace::get_workspace_ribbon,
        crate::router_v2::handlers::workspace::workspace::replace_workspace_ribbon,
        crate::router_v2::handlers::workspace::workspace::get_workspace_layout,
        crate::router_v2::handlers::workspace::workspace::replace_workspace_layout,
        crate::router_v2::handlers::material_library::list_materials,
        crate::router_v2::handlers::material_library::create_material,
        crate::router_v2::handlers::material_library::update_material,
        crate::router_v2::handlers::material_library::delete_material,
        crate::router_v2::handlers::material_library::publish_version,
        crate::router_v2::handlers::material_library::patch_version,
    ),
    components(schemas(
        crate::schemas::mode_composition::ModeLayerAnimation,
        crate::schemas::mode_composition::ModeLayerAppearance,
        crate::schemas::status::CapabilityMap,
        crate::schemas::status::TransportAuthoringCapability,
        crate::schemas::status::TransportAuthoringCapabilityMap,
        crate::schemas::status::MtjAuthoringCapability,
        crate::schemas::status::MtjAuthoringCapabilityMap,
        crate::schemas::status::ScriptAuthoringCapabilityMap,
        crate::schemas::status::EnergySummary,
        crate::schemas::status::MetricsSummary,
        crate::schemas::domain::DomainMeta,
        crate::schemas::domain::Bounds3,
        crate::schemas::domain::Bounds2,
        crate::schemas::domain::DomainCounts,
        crate::schemas::domain::StructuredGridDescriptor,
        crate::schemas::domain::FdmMultilayerLayoutResource,
        crate::schemas::domain::FdmCommonTransformLayoutResource,
        crate::schemas::domain::FdmLayerLayoutResource,
        crate::schemas::domain::FdmMultilayerAirboxResource,
        crate::schemas::domain::FemCpuRelaxationQualificationMetadata,
        crate::schemas::domain::FemCpuRelaxationDemagPolicyMetadata,
        crate::schemas::domain::FemCpuRelaxationDemagTimingsNs,
        crate::schemas::domain::FemCpuRelaxationEnergyTerms,
        crate::schemas::domain::DomainSliceMeshOverlay,
        crate::schemas::domain::DomainSliceMeshOverlaySegment,
        crate::schemas::quantities::QuantityCatalogResponse,
        crate::schemas::quantities::QuantityCatalogEntry,
        crate::schemas::quantities::QuantityTensorDescriptor,
        crate::schemas::quantities::QuantityProjectionCapability,
        crate::schemas::fields::AcceptedInspectionArtifactOwner,
        crate::schemas::fields::ArtifactFieldOwnerBinding,
        crate::schemas::fields::ArtifactSampleIndexing,
        crate::schemas::fields::ArtifactFieldLocatorResource,
        crate::schemas::fields::ArtifactCarrierGeometryQuery,
        crate::schemas::fields::FieldCatalog,
        crate::schemas::fields::FieldAvailabilityResource,
        crate::schemas::fields::FieldDescriptor,
        crate::schemas::fields::FieldMaterializationState,
        crate::schemas::fields::TargetFieldAvailabilityState,
        crate::schemas::fields::FieldMeta,
        crate::schemas::common::AcceptedObservationFrameRef,
        crate::schemas::common::AuthoredInitialStateOrigin,
        crate::schemas::common::AcceptedStateRefResource,
        crate::schemas::common::AcceptedStateIdResource,
        crate::schemas::solutions::SolutionScalarResource,
        crate::schemas::solutions::SolutionScalarIntegrityResource,
        crate::schemas::solutions::SolutionSetArtifactPageResource,
        crate::schemas::solutions::SolutionSetMemberPageResource,
        crate::schemas::solutions::SolutionSetArtifactResource,
        crate::schemas::solutions::SolutionArtifactIntegrityStatusResource,
        crate::schemas::solutions::SolutionAcceptedStateIdResource,
        crate::schemas::solutions::SolutionCoverageSummaryResource,
        crate::schemas::solutions::SolutionSetMemberResource,
        crate::schemas::solutions::SolutionSetResource,
        crate::schemas::solutions::SolutionProvenanceResource,
        crate::schemas::solutions::SolutionScientificAssessmentResource,
        crate::schemas::solutions::SolutionCoverageStateResource,
        crate::schemas::solutions::SolutionArtifactKindResource,
        crate::schemas::solutions::ScientificAssessmentStatusResource,
        crate::schemas::solutions::SolutionExecutionStatusResource,
        crate::schemas::solutions::SolutionSetManifestStateResource,
        crate::schemas::solutions::SolutionSetMemberPageQuery,
        crate::schemas::solutions::SolutionSetArtifactPageQuery,
        crate::schemas::solutions::SolutionSetDiscoveryPageQuery,
        crate::schemas::solutions::SolutionSetDiscoveryPageResource,
        crate::schemas::solutions::SolutionSetDiscoveryRefResource,
        crate::schemas::materialized_dataset::MaterializedDatasetResource,
        crate::schemas::materialized_dataset_slice::MaterializedDatasetSliceEnvelopeResource,
        crate::schemas::materialized_dataset_slice::MaterializedDatasetSliceManifestResource,
        crate::schemas::materialized_dataset_slice::MaterializedDatasetSlicePartResource,
        crate::schemas::materialized_dataset_slice::MaterializedDatasetSlicePrecisionResource,
        crate::schemas::materialized_dataset_slice::MaterializedDatasetSliceByteOrderResource,
        crate::schemas::materialized_dataset_slice::MaterializedDatasetSliceIntegrityResource,
        crate::schemas::saved_field_geometry::SavedFieldGeometryResource,
        crate::schemas::saved_field_geometry::SavedFieldGeometryQuery,
        crate::schemas::saved_field_geometry::SavedAntennaGeometrySourceContextResource,
        crate::schemas::saved_field_geometry::SavedAntennaGeometrySourcePurposeResource,
        crate::schemas::saved_field_geometry::SavedAntennaGeometryParentResource,
        crate::schemas::saved_planar::SavedPlanarQuery,
        crate::schemas::saved_planar::SavedPlanarResource,
        crate::schemas::saved_planar::SavedPlanarProbeQuery,
        crate::schemas::saved_planar::SavedPlanarProbeResource,
        crate::schemas::saved_field_geometry::SavedFieldGeometryArtifactResource,
        crate::schemas::saved_field_geometry::SavedFieldGeometryPayloadResource,
        crate::schemas::saved_field_geometry::SavedFieldGeometryPinnedSourceResource,
        crate::schemas::saved_field_geometry::SavedFieldGeometryDatasetResource,
    ))
)]
struct ApiDocPart3;

#[derive(OpenApi)]
#[openapi(
    paths(
        crate::router_v2::handlers::workspace_archived_results::list_archived_results,
        crate::router_v2::handlers::workspace_archived_results::restore_archived_result,
        crate::router_v2::handlers::workspace_drafts::list_drafts,
        crate::router_v2::handlers::workspace_drafts::discard_draft,
        crate::router_v2::handlers::workspace_drafts::restore_draft,
        crate::router_v2::handlers::workspace_items::list_items,
        crate::router_v2::handlers::workspace_items::post_item,
        crate::router_v2::handlers::workspace_items::get_item,
        crate::router_v2::handlers::workspace_items::get_item_content,
        crate::router_v2::handlers::workspace_items::get_item_download,
        crate::router_v2::handlers::workspace_items::get_item_thumbnail,
        crate::router_v2::handlers::workspace_items::get_item_archive,
        crate::router_v2::handlers::workspace_items::pin_item,
        crate::router_v2::handlers::workspace_items::forget_item,
        crate::router_v2::handlers::workspace_items::get_item_history,
        crate::router_v2::handlers::workspace_items::get_item_frames,
        crate::router_v2::handlers::workspace_items::get_item_playback,
        crate::router_v2::handlers::workspace_items::get_item_playback_frame,
        crate::router_v2::handlers::workspace_items::get_item_playback_geometry,
        crate::router_v2::handlers::workspace_items::get_setting,
        crate::router_v2::handlers::workspace_items::put_setting,
        crate::router_v2::handlers::workspace_limits::get_workspace_limits,
        crate::router_v2::handlers::workspace_limits::patch_workspace_limits,
        crate::router_v2::handlers::workspace_limit_approvals::get_limit_approvals,
        crate::router_v2::handlers::workspace_limit_approvals::post_limit_decision,
        crate::router_v2::handlers::workspace_items::get_roots,
        crate::router_v2::handlers::workspace_items::put_roots,
        crate::router_v2::handlers::workspace_items::post_scan,
        crate::router_v2::handlers::meshing::mesh::get_mesh_summary,
        crate::router_v2::handlers::meshing::mesh::get_mesh_capabilities,
        crate::router_v2::handlers::meshing::mesh::get_mesh_semantics,
        crate::router_v2::handlers::meshing::mesh::get_mesh_active_build,
        crate::router_v2::handlers::meshing::mesh::cancel_mesh_active_build,
        crate::router_v2::handlers::meshing::mesh::get_mesh_build_history,
        crate::router_v2::handlers::meshing::mesh::get_mesh_last_successful_build,
        crate::router_v2::handlers::meshing::mesh::estimate_mesh_airbox,
        crate::router_v2::handlers::meshing::mesh::get_mesh_universe_config,
        crate::router_v2::handlers::meshing::mesh::replace_mesh_universe_config,
        crate::router_v2::handlers::meshing::mesh::get_mesh_universe_report,
        crate::router_v2::handlers::meshing::mesh::get_mesh_universe_quality,
        crate::router_v2::handlers::meshing::mesh::get_mesh_shared_domain_config,
        crate::router_v2::handlers::meshing::mesh::replace_mesh_shared_domain_config,
        crate::router_v2::handlers::meshing::mesh::get_mesh_shared_domain_report,
        crate::router_v2::handlers::meshing::mesh::get_mesh_shared_domain_cross_section,
        crate::router_v2::handlers::meshing::mesh::get_mesh_shared_domain_cross_section_image,
    ),
    components(schemas(
        crate::schemas::saved_field_geometry::SavedFieldGeometryRepresentationEvidenceResource,
        crate::schemas::saved_field_geometry::SavedFieldGeometryBinaryIntegrityResource,
        crate::schemas::materialized_dataset::MaterializedDatasetIntegrityResource,
        crate::schemas::materialized_dataset::MaterializedDatasetQuantityResource,
        crate::schemas::materialized_dataset::MaterializedDatasetFrameKindResource,
        crate::schemas::materialized_dataset::MaterializedDatasetSampleLocationResource,
        crate::schemas::materialized_dataset::MaterializedDatasetFunctionSpaceOrderingResource,
        crate::schemas::materialized_dataset::MaterializedDatasetNormalizationResource,
        crate::schemas::materialized_dataset::MaterializedDatasetValueRepresentationResource,
        crate::schemas::materialized_dataset::MaterializedDatasetResolutionResource,
        crate::schemas::materialized_dataset::MaterializedDatasetComplexEncodingResource,
        crate::schemas::materialized_dataset::MaterializedDatasetHarmonicConventionResource,
        crate::schemas::materialized_dataset::MaterializedDatasetAvailabilityResource,
        crate::schemas::materialized_dataset::MaterializedDatasetUnavailableActionResource,
        crate::schemas::materialized_dataset::MaterializedDatasetEvaluationPrecisionResource,
        crate::schemas::materialized_dataset::MaterializedDatasetApproximationResource,
        crate::schemas::materialized_dataset::MaterializedDatasetUnavailableDataResource,
        crate::schemas::materialized_dataset::MaterializedDatasetAxisKindResource,
        crate::schemas::materialized_dataset::MaterializedDatasetProjectionMethodResource,
        crate::schemas::materialized_dataset::MaterializedDatasetPlaneResource,
        crate::schemas::materialized_dataset::MaterializedDatasetDtypeResource,
        crate::schemas::materialized_dataset::MaterializedDatasetModalReconstructionResource,
        crate::schemas::materialized_dataset::MaterializedDatasetModalAmplitudeResource,
        crate::schemas::materialized_dataset::MaterializedDatasetModalNormalizationKindResource,
        crate::schemas::materialized_dataset::MaterializedDatasetPinnedSourceResource,
        crate::schemas::materialized_dataset::MaterializedDatasetSelectionResource,
        crate::schemas::materialized_dataset::MaterializedDatasetStatusResource,
        crate::schemas::materialized_dataset::MaterializedDatasetEvaluationPolicyResource,
        crate::schemas::materialized_dataset::MaterializedDatasetAxisSelectionResource,
        crate::schemas::materialized_dataset::MaterializedDatasetFieldProjectionResource,
        crate::schemas::materialized_dataset::MaterializedDatasetTransformResource,
        crate::schemas::materialized_dataset::MaterializedDatasetDefinitionResource,
        crate::schemas::materialized_dataset::MaterializedDatasetIdentityResource,
        crate::schemas::materialized_dataset::MaterializedDatasetFrameResource,
        crate::schemas::materialized_dataset::MaterializedDatasetActiveSupportResource,
        crate::schemas::materialized_dataset::MaterializedDatasetFunctionSpaceResource,
        crate::schemas::materialized_dataset::MaterializedDatasetAxisResource,
        crate::schemas::materialized_dataset::MaterializedDatasetModalNormalizationResource,
        crate::schemas::materialized_dataset::MaterializedDatasetModalSemanticsResource,
        crate::schemas::materialized_dataset::MaterializedDatasetFieldDescriptorResource,
        crate::schemas::materialized_dataset::MaterializedDatasetCoverageResource,
        crate::schemas::materialized_dataset::MaterializedDatasetTensorArtifactResource,
        crate::schemas::materialized_dataset::MaterializedDatasetFieldResource,
        crate::schemas::common::AcceptedStateGenerationResource,
        crate::schemas::common::FieldPublicationBundle,
        crate::schemas::common::FieldPublicationResponseRevisions,
        crate::schemas::common::FieldPublicationBinding,
        crate::schemas::fields::FieldStats,
        crate::schemas::fields::FieldVectorQuery,
        crate::schemas::fields::FieldVectorPendingResponse,
        crate::schemas::observations::ObservationFrameListQuery,
        crate::schemas::observations::ObservationFrameStatus,
        crate::schemas::observations::ObservationFrameResource,
        crate::schemas::observations::ObservationFrameListResource,
        crate::schemas::fields::FieldSliceMeta,
        crate::schemas::fields::FieldMatrixResponse,
        crate::schemas::fields::FieldProjectionMeta,
        crate::schemas::fields::FieldProjectionMaskDescriptor,
        crate::schemas::fields::FieldSliceGrid,
        crate::schemas::fields::FieldSliceBounds,
        crate::schemas::fields::FieldSliceBinaryDescriptor,
        crate::schemas::planar_monitors::PlanarMonitorSchema,
        crate::schemas::planar_monitors::PlanarMonitorTargetSchema,
        crate::schemas::planar_monitors::PlanarFrameSchema,
        crate::schemas::planar_monitors::PlanarFramePresetSchema,
        crate::schemas::planar_monitors::PlanarExtentSchema,
        crate::schemas::planar_monitors::PlanarOperatorSchema,
        crate::schemas::planar_monitors::PlanarReductionSchema,
        crate::schemas::planar_monitors::PlanarEmptyPolicySchema,
        crate::schemas::planar_monitors::PlanarSurfaceBoundarySelectorSchema,
        crate::schemas::planar_monitors::PlanarSurfaceVisibilityPolicySchema,
        crate::schemas::planar_monitors::PlanarMonitorCollectionResource,
        crate::schemas::postprocessing_definitions::PostprocessingDataRef,
        crate::schemas::postprocessing_definitions::AnalysisInputRef,
        crate::schemas::postprocessing_definitions::AnalyticalReferencePresentation,
        crate::schemas::postprocessing_definitions::AnalyticalReferenceBinding,
        crate::schemas::postprocessing_definitions::PostprocessingDefinition,
        crate::router_v2::handlers::analysis::analytic_references::AnalyticReferenceModelCollectionResource,
        crate::router_v2::handlers::analysis::analytic_references::AnalyticReferenceModelResource,
        crate::router_v2::handlers::analysis::analytic_references::AnalyticReferenceValidity,
        crate::router_v2::handlers::analysis::run_catalog::AnalysisRunCapabilities,
        crate::router_v2::handlers::analysis::run_catalog::AnalysisRunTaskSummary,
        crate::router_v2::handlers::analysis::run_catalog::AnalysisRunCatalogItem,
        crate::router_v2::handlers::analysis::run_catalog::AnalysisRunCatalogResponse,
        crate::accepted_study_worker::recovered_modal_publication::RecoverModalPublicationRequest,
        crate::accepted_study_worker::recovered_modal_publication::RecoverModalPublicationResponse,
        crate::schemas::postprocessing_definitions::PostprocessingDefinitionCollectionResource,
        crate::schemas::postprocessing_definitions::PostprocessingDefinitionResource,
        crate::schemas::postprocessing_definitions::PostprocessingDefinitionCreateRequest,
    ))
)]
struct ApiDocPart4;

#[derive(OpenApi)]
#[openapi(
    paths(
        crate::router_v2::handlers::meshing::mesh::get_mesh_shared_domain_cross_section_quality,
        crate::router_v2::handlers::meshing::mesh::get_mesh_shared_domain_quality,
        crate::router_v2::handlers::meshing::mesh::get_mesh_shared_domain_quality_data,
        crate::router_v2::handlers::meshing::mesh::get_mesh_realized_size_fields,
        crate::router_v2::handlers::meshing::mesh::get_mesh_quality_gates,
        crate::router_v2::handlers::meshing::mesh::get_mesh_periodic_pairs,
        crate::router_v2::handlers::meshing::cad_entities::get_cad_entities_binary,
        crate::router_v2::handlers::meshing::mesh::get_mesh_periodic_pairs_binary,
        crate::router_v2::handlers::meshing::mesh::get_mesh_shared_domain_manifest,
        crate::router_v2::handlers::meshing::mesh::get_mesh_shared_domain_topology,
        crate::router_v2::handlers::meshing::mesh::get_mesh_object_config,
        crate::router_v2::handlers::meshing::mesh::replace_mesh_object_config,
        crate::router_v2::handlers::meshing::mesh::get_mesh_object_report,
        crate::router_v2::handlers::meshing::mesh::get_mesh_object_quality,
        crate::router_v2::handlers::meshing::mesh::get_mesh_region_quality,
        crate::router_v2::handlers::meshing::mesh::get_mesh_object_size_field,
        crate::router_v2::handlers::meshing::mesh::get_mesh_object_topology,
        crate::router_v2::handlers::meshing::mesh::get_mesh_part_topology,
        crate::router_v2::handlers::meshing::mesh::get_mesh_histogram_bin_elements,
        crate::router_v2::handlers::meshing::mesh::get_mesh_interface_config,
        crate::router_v2::handlers::meshing::mesh::replace_mesh_interface_config,
        crate::router_v2::handlers::meshing::mesh::get_mesh_interface_report,
        crate::router_v2::handlers::meshing::mesh::get_mesh_interface_quality,
        crate::router_v2::handlers::model::authoring::get_authoring_scene,
        crate::router_v2::handlers::model::readiness::get_model_readiness,
        crate::router_v2::handlers::model::authoring::replace_authoring_scene,
        crate::router_v2::handlers::model::authoring::patch_authoring_scene,
        crate::router_v2::handlers::model::physics_graph::get_physics_graph,
        crate::router_v2::handlers::model::authoring::get_current_transports,
        crate::router_v2::handlers::model::authoring::get_current_transport,
        crate::router_v2::handlers::model::authoring::create_current_transport,
        crate::router_v2::handlers::model::authoring::patch_current_transport,
        crate::router_v2::handlers::model::authoring::delete_current_transport,
        crate::router_v2::handlers::model::authoring::get_spin_transports,
        crate::router_v2::handlers::model::authoring::get_spin_transport,
        crate::router_v2::handlers::model::authoring::create_spin_transport,
        crate::router_v2::handlers::model::authoring::patch_spin_transport,
        crate::router_v2::handlers::model::authoring::delete_spin_transport,
        crate::router_v2::handlers::model::authoring::get_spin_torques,
        crate::router_v2::handlers::model::authoring::get_spin_torque,
        crate::router_v2::handlers::model::authoring::create_spin_torque,
        crate::router_v2::handlers::model::authoring::patch_spin_torque,
    ),
    components(schemas(
        crate::schemas::postprocessing_definitions::PostprocessingDefinitionPatchRequest,
        crate::schemas::postprocessing_definitions::PostprocessingDefinitionDeleteRequest,
        crate::schemas::planar_monitors::PlanarMonitorResource,
        crate::schemas::planar_monitors::PlanarMonitorCreateRequest,
        crate::schemas::planar_monitors::PlanarMonitorPatchRequest,
        crate::schemas::planar_monitors::PlanarMonitorDeleteRequest,
        crate::schemas::planar_monitors::PlanarMonitorDuplicateRequest,
        crate::schemas::frozen_spins::FrozenSpinsCollectionResource,
        crate::schemas::frozen_spins::SelectionCartesianComponentSchema,
        crate::schemas::frozen_spins::SelectionComparisonOpSchema,
        crate::schemas::frozen_spins::SelectionClosedIntervalSchema,
        crate::schemas::frozen_spins::SelectionComparisonToleranceSchema,
        crate::schemas::frozen_spins::SelectionFrameSchema,
        crate::schemas::frozen_spins::SelectionSamplingSchema,
        crate::schemas::frozen_spins::SelectionBoundaryMembershipSchema,
        crate::schemas::frozen_spins::SelectionGeometryPredicateSchema,
        crate::schemas::frozen_spins::SelectionScalarExprSchema,
        crate::schemas::frozen_spins::SelectionExprSchema,
        crate::schemas::frozen_spins::SelectionDefinitionSchema,
        crate::schemas::frozen_spins::FrozenReferencePolicySchema,
        crate::schemas::frozen_spins::SelectionMembershipPolicySchema,
        crate::schemas::frozen_spins::ConstraintActivationSchema,
        crate::schemas::frozen_spins::EmptySelectionPolicySchema,
        crate::schemas::frozen_spins::InactiveSelectionPolicySchema,
        crate::schemas::frozen_spins::FrozenSpinsSchema,
        crate::schemas::frozen_spins::MagnetizationConstraintSchema,
        crate::schemas::frozen_spins::FrozenSpinsDefinitionResource,
        crate::schemas::frozen_spins::FrozenSpinsMutationRequest,
        crate::schemas::frozen_spins::FrozenSpinsDeleteRequest,
        crate::schemas::frozen_spins::FrozenSpinsPreviewRequest,
        crate::schemas::frozen_spins::FrozenSpinsWarning,
        crate::schemas::frozen_spins::FrozenSpinsRequestedIntent,
        crate::schemas::frozen_spins::FrozenSpinsResolvedPlanSummary,
        crate::schemas::frozen_spins::FrozenSpinsPreviewResponse,
        crate::schemas::frozen_spins::FrozenSpinsPreviewActivationRequest,
        crate::schemas::frozen_spins::FrozenSpinsPreviewActivationResponse,
        crate::schemas::planar_fields::PlanarFieldFrameResource,
        crate::schemas::planar_fields::PlanarFieldOccupancyResource,
        crate::schemas::planar_fields::PlanarFieldLinksResource,
        crate::schemas::planar_fields::PlanarFieldMetaResource,
        crate::schemas::planar_fields::PlanarSectionResource,
        crate::schemas::planar_fields::PlanarFieldProbeResource,
        crate::schemas::planar_fields::PlanarProbeNodeResource,
        crate::schemas::planar_fields::PlanarFieldProfileResource,
        crate::schemas::planar_fields::PlanarProfilePointResource,
        crate::schemas::planar_fields::PlanarSampleSourceResource,
        crate::router_v2::handlers::diagnostics::session_errors::SessionErrorCategory,
        crate::router_v2::handlers::diagnostics::session_errors::SessionErrorSeverity,
        crate::router_v2::handlers::diagnostics::session_errors::SessionErrorOccurrence,
        crate::router_v2::handlers::diagnostics::session_errors::SessionErrorAppendRequest,
        crate::router_v2::handlers::diagnostics::session_errors::SessionErrorEntry,
        crate::router_v2::handlers::diagnostics::session_errors::SessionErrorHistoryResource,
        crate::schemas::logs::EngineLogResource,
        crate::schemas::scalars::ScalarWindow,
        crate::schemas::scalars::ScalarSeriesIdentity,
        crate::schemas::scalars::HistoricalScalarWindow,
        crate::schemas::stage_results::StudyResultAuthoredRelation,
        crate::schemas::stage_results::StudyResultCompletion,
        crate::schemas::stage_results::StudyResultDomainRelation,
        crate::schemas::stage_results::StudyResultPredecessorRelation,
        crate::schemas::stage_results::StudyResultInputSelection,
        crate::schemas::stage_results::StudyResultInitialStateSource,
        crate::schemas::stage_results::StudyResultResetScope,
        crate::schemas::stage_results::StudyResultInitialState,
        crate::schemas::stage_results::StudyStageResult,
        crate::schemas::stage_results::StudyStageResultsResource,
        crate::schemas::stage_results::StudyResultLayerGeometry,
        crate::schemas::stage_results::StudyResultGeometry,
        crate::schemas::stage_results::StudyResultStateResource,
        crate::schemas::scalars::HistoricalScalarCoverage,
        crate::schemas::scalars::ScalarObservationSource,
        crate::schemas::tables::TableColumnMeta,
        crate::schemas::tables::TableListResource,
        crate::schemas::tables::TableResource,
        crate::schemas::tables::TableRowsResource,
        crate::schemas::tables::TableRowsBinaryDescriptor,
        crate::schemas::tables::TableDecimationMeta,
        crate::schemas::display::DisplayPatch,
        crate::schemas::visualization_state::VisualizationStateResource,
        crate::schemas::visualization_state::VisualizationStatePatch,
        crate::schemas::visualization_state::VisualizationClientAckStatus,
        crate::schemas::session_clients::SessionClientKind,
        crate::schemas::session_clients::SessionClientHeartbeatRequest,
        crate::schemas::session_clients::SessionClientEntry,
        crate::schemas::session_clients::SessionClientsResource,
        crate::schemas::visualization_state::VisualizationClientAckRequest,
    ))
)]
struct ApiDocPart5;

#[derive(OpenApi)]
#[openapi(
    paths(
        crate::router_v2::handlers::model::authoring::delete_spin_torque,
        crate::router_v2::handlers::model::authoring::get_oersted_fields,
        crate::router_v2::handlers::model::authoring::get_oersted_field,
        crate::router_v2::handlers::model::authoring::create_oersted_field,
        crate::router_v2::handlers::model::authoring::patch_oersted_field,
        crate::router_v2::handlers::model::authoring::delete_oersted_field,
        crate::router_v2::handlers::model::authoring::get_authoring_geometry_capabilities,
        crate::router_v2::handlers::model::authoring::get_authoring_geometry_validation,
        crate::router_v2::handlers::model::authoring::create_authoring_geometry_realization,
        crate::router_v2::handlers::model::authoring::get_current_authoring_geometry_realization,
        crate::router_v2::handlers::model::authoring::get_authoring_geometry_diagnostics,
        crate::router_v2::handlers::model::authoring::get_authoring_geometry_diagnostic,
        crate::router_v2::handlers::model::authoring::create_authoring_object,
        crate::router_v2::handlers::model::authoring::patch_authoring_object,
        crate::router_v2::handlers::model::authoring::delete_authoring_object,
        crate::router_v2::handlers::model::authoring::create_authoring_object_region,
        crate::router_v2::handlers::model::authoring::patch_authoring_object_region,
        crate::router_v2::handlers::model::authoring::delete_authoring_object_region,
        crate::router_v2::handlers::model::authoring::duplicate_authoring_object_region,
        crate::router_v2::handlers::model::authoring::reorder_authoring_object_regions,
        crate::router_v2::handlers::model::authoring::patch_authoring_object_geometry,
        crate::router_v2::handlers::model::authoring::get_authoring_regions,
        crate::router_v2::handlers::model::authoring::get_authoring_realized_regions,
        crate::router_v2::handlers::model::authoring::get_authoring_region_diagnostics,
        crate::router_v2::handlers::model::authoring::get_authoring_material_fields,
        crate::router_v2::handlers::model::authoring::get_authoring_couplings,
        crate::router_v2::handlers::model::authoring::get_spin_interfaces,
        crate::router_v2::handlers::model::authoring::validate_transport_candidate,
        crate::router_v2::handlers::model::mtj::get_tunnel_barriers,
        crate::router_v2::handlers::model::mtj::get_tunnel_barrier,
        crate::router_v2::handlers::model::mtj::create_tunnel_barrier,
        crate::router_v2::handlers::model::mtj::patch_tunnel_barrier,
        crate::router_v2::handlers::model::mtj::delete_tunnel_barrier,
        crate::router_v2::handlers::model::mtj::get_exchange_bias_interfaces,
        crate::router_v2::handlers::model::mtj::get_exchange_bias_interface,
        crate::router_v2::handlers::model::mtj::create_exchange_bias_interface,
        crate::router_v2::handlers::model::mtj::patch_exchange_bias_interface,
        crate::router_v2::handlers::model::mtj::delete_exchange_bias_interface,
        crate::router_v2::handlers::model::mtj::get_interfacial_anisotropies,
        crate::router_v2::handlers::model::mtj::get_interfacial_anisotropy,
        crate::router_v2::handlers::model::mtj::create_interfacial_anisotropy,
    ),
    components(schemas(
        crate::schemas::visualization_state::VisualizationClientAckEntry,
        crate::schemas::visualization_state::VisualizationClientAckResource,
        crate::schemas::visualization_state::QuantityVisualizationState,
        crate::schemas::visualization_state::QuantityVisualizationPatch,
        crate::schemas::visualization_state::VisualizationLayerState,
        crate::schemas::visualization_state::VisualizationLayerPatch,
        crate::schemas::visualization_state::BasicLayerState,
        crate::schemas::visualization_state::BasicLayerPatch,
        crate::schemas::visualization_state::VectorLayerState,
        crate::schemas::visualization_state::VectorLayerPatch,
        crate::schemas::visualization_state::VectorLayerDomain,
        crate::schemas::visualization_state::AirboxLayerState,
        crate::schemas::visualization_state::AirboxLayerPatch,
        crate::schemas::visualization_state::DomainVisualizationState,
        crate::schemas::visualization_state::DomainVisualizationPatch,
        crate::schemas::visualization_state::VisualizationScopeKind,
        crate::schemas::visualization_state::SamplingVisualizationState,
        crate::schemas::visualization_state::SamplingVisualizationPatch,
        crate::schemas::visualization_state::SamplingProfile,
        crate::schemas::visualization_state::FdmVisualizationState,
        crate::schemas::visualization_state::FdmVisualizationPatch,
        crate::schemas::visualization_state::FemVisualizationState,
        crate::schemas::visualization_state::FemVisualizationPatch,
        crate::schemas::visualization_state::FemTopologyMode,
        crate::schemas::visualization_state::SliceVisualizationState,
        crate::schemas::visualization_state::SliceVisualizationPatch,
        crate::schemas::visualization_state::SliceVisualizationMode,
        crate::schemas::visualization_state::SliceRenderMode,
        crate::schemas::visualization_state::SliceAirboxRenderMode,
        crate::schemas::visualization_state::TrimVisualizationState,
        crate::schemas::visualization_state::TrimVisualizationPatch,
        crate::schemas::visualization_state::TrimAxisVisualizationAxes,
        crate::schemas::visualization_state::TrimAxisVisualizationAxesPatch,
        crate::schemas::visualization_state::TrimAxisVisualizationState,
        crate::schemas::visualization_state::TrimAxisVisualizationPatch,
        crate::schemas::visualization_state::VisualizationCameraState,
        crate::schemas::visualization_state::VisualizationCameraPatch,
        crate::schemas::visualization_state::VisualizationCameraProjection,
        crate::schemas::visualization_state::ClipVisualizationState,
        crate::schemas::visualization_state::ClipVisualizationPatch,
        crate::schemas::visualization_state::ClipAxis,
        crate::schemas::visualization_state::VectorStyleVisualizationState,
        crate::schemas::visualization_state::VectorStyleVisualizationPatch,
        crate::schemas::visualization_state::VectorColorMode,
        crate::schemas::visualization_state::FerromagnetVisibilityMode,
        crate::schemas::visualization_state::VisualizationOverrideState,
        crate::schemas::visualization_state::VisualizationDiagnostics,
        crate::schemas::visualization_state::PlanarSourceSelectionState,
        crate::schemas::visualization_state::DefaultPlanarSliceState,
        crate::schemas::visualization_state::PlanarAxisPlane,
        crate::schemas::visualization_state::DefaultPlanarOperatorState,
        crate::schemas::visualization_state::PlanarLayerModel,
        crate::schemas::visualization_state::PlanarCropState,
        crate::schemas::workspace::WorkspaceSelectionResource,
        crate::schemas::workspace::WorkspaceSelectionReplaceRequest,
        crate::schemas::workspace::WorkspaceActiveNodeResource,
        crate::schemas::workspace::WorkspaceActiveNodeReplaceRequest,
        crate::schemas::projects::ProjectCreateRequest,
        crate::schemas::projects::ProjectArchiveRequest,
        crate::schemas::projects::ProjectAuthoringUpdateRequest,
        crate::schemas::projects::ProjectFromScriptRequest,
        crate::schemas::projects::ProjectFromScriptSource,
        crate::schemas::projects::ProjectFromScriptConsent,
        crate::schemas::projects::ProjectFromScriptLimitConsent,
        crate::schemas::projects::ProjectFromScriptLimitConsentAction,
        crate::schemas::projects::ProjectFromScriptLimitGateResource,
        crate::schemas::projects::ProjectFromScriptResource,
        crate::schemas::projects::ProjectScriptImportResource,
        crate::schemas::projects::ScriptFidelityResource,
        crate::schemas::projects::ScriptRoundTripState,
        crate::schemas::projects::ProjectDocumentMode,
        crate::schemas::projects::ProjectMigrationResource,
        crate::schemas::projects::ProjectArchiveDurability,
        crate::schemas::projects::ProjectDocumentResource,
        crate::schemas::projects::ProjectRunSubmitRequest,
        crate::schemas::projects::ProjectRunIntentRequest,
        crate::schemas::projects::ProjectRunIntentResource,
        crate::schemas::projects::ProjectBatchSubmitRequest,
        crate::schemas::projects::ProjectBatchSubmitResource,
        crate::schemas::projects::ProjectBatchListQuery,
        crate::schemas::projects::ProjectBatchListResource,
        crate::schemas::projects::ProjectBatchSummaryResource,
        crate::schemas::projects::ProjectBatchFailurePolicy,
        crate::schemas::projects::ProjectBatchExpansionState,
        crate::schemas::projects::ProjectBatchCommandRequest,
        crate::schemas::projects::ProjectBatchCommandAction,
    ))
)]
struct ApiDocPart6;

#[derive(OpenApi)]
#[openapi(
    paths(
        crate::router_v2::handlers::model::mtj::patch_interfacial_anisotropy,
        crate::router_v2::handlers::model::mtj::delete_interfacial_anisotropy,
        crate::router_v2::handlers::model::mtj::get_external_circuits,
        crate::router_v2::handlers::model::mtj::get_external_circuit,
        crate::router_v2::handlers::model::mtj::create_external_circuit,
        crate::router_v2::handlers::model::mtj::patch_external_circuit,
        crate::router_v2::handlers::model::mtj::delete_external_circuit,
        crate::router_v2::handlers::model::mtj::validate_mtj_candidate,
        crate::router_v2::handlers::model::authoring::create_authoring_coupling,
        crate::router_v2::handlers::model::authoring::patch_authoring_coupling,
        crate::router_v2::handlers::model::authoring::delete_authoring_coupling,
        crate::router_v2::handlers::model::authoring::get_authoring_field_drives,
        crate::router_v2::handlers::model::authoring::create_authoring_field_drive,
        crate::router_v2::handlers::model::authoring::replace_authoring_field_drive,
        crate::router_v2::handlers::model::authoring::delete_authoring_field_drive,
        crate::router_v2::handlers::model::authoring::get_authoring_mask_field_drives,
        crate::router_v2::handlers::model::authoring::create_authoring_mask_field_drive,
        crate::router_v2::handlers::model::authoring::replace_authoring_mask_field_drive,
        crate::router_v2::handlers::model::authoring::delete_authoring_mask_field_drive,
        crate::router_v2::handlers::model::authoring::get_ready_antennas,
        crate::router_v2::handlers::model::authoring::build_ready_antenna_terms,
        crate::router_v2::handlers::model::authoring::patch_authoring_region,
        crate::router_v2::handlers::model::authoring::commit_authoring_transaction,
        crate::router_v2::handlers::model::authoring::get_authoring_study_runtime,
        crate::router_v2::handlers::model::authoring::patch_authoring_study_runtime,
        crate::router_v2::handlers::model::authoring::get_authoring_universe,
        crate::router_v2::handlers::model::authoring::patch_authoring_universe,
        crate::router_v2::handlers::model::authoring::fit_authoring_universe,
        crate::router_v2::handlers::model::authoring::get_authoring_material,
        crate::router_v2::handlers::model::authoring::patch_authoring_material,
        crate::router_v2::handlers::model::authoring::get_authoring_magnetization_asset,
        crate::router_v2::handlers::model::authoring::patch_authoring_magnetization_asset,
        crate::router_v2::handlers::model::authoring::get_authoring_object_interaction,
        crate::router_v2::handlers::model::authoring::patch_authoring_object_interaction,
        crate::router_v2::handlers::model::authoring::get_authoring_script_source,
        crate::router_v2::handlers::model::authoring::sync_authoring_script,
        crate::router_v2::handlers::model::script_authoring::get_dsl_schema,
        crate::router_v2::handlers::model::script_authoring::analyze_authoring_script,
        crate::router_v2::handlers::model::script_authoring::patch_authoring_script,
        crate::router_v2::handlers::model::script_authoring::apply_authoring_script,
        crate::router_v2::handlers::model::script_authoring::save_authoring_script,
    ),
    components(schemas(
        crate::schemas::projects::ProjectBatchCommandDisposition,
        crate::schemas::projects::ProjectBatchCommandResource,
        crate::schemas::projects::ProjectBatchCasesQuery,
        crate::schemas::projects::ProjectBatchCasesResource,
        crate::schemas::projects::ProjectBatchAxisSummaryResource,
        crate::schemas::projects::ProjectBatchCaseState,
        crate::schemas::projects::ProjectBatchCaseSummaryResource,
        crate::schemas::projects::ProjectRunSubmitResource,
        crate::schemas::projects::ProjectRunResource,
        crate::schemas::projects::ProjectRunListQuery,
        crate::schemas::projects::ProjectRunListResource,
        crate::schemas::projects::ProjectRunSummaryResource,
        crate::schemas::projects::ProjectRunRequestedExecutionResource,
        crate::schemas::projects::ProjectRunMinimumResourceBudgetResource,
        crate::schemas::projects::ProjectRunCatalogState,
        crate::schemas::projects::ProjectRunTaskResource,
        crate::schemas::projects::ProjectRunTaskLifecycle,
        crate::schemas::projects::ProjectRunTaskReadiness,
        crate::schemas::projects::ProjectRunObservationState,
        crate::schemas::projects::ProjectRunMaterializationResource,
        crate::schemas::projects::ProjectRunTaskCancellationRequest,
        crate::schemas::projects::ProjectRunTaskCancellationResource,
        crate::schemas::projects::ProjectRunTaskCancellationDisposition,
        crate::schemas::projects::ProjectRunSubmitDisposition,
        crate::schemas::projects::ProjectRunExecutionState,
        crate::schemas::workspace::WorkspaceRibbonResource,
        crate::schemas::workspace::WorkspaceRibbonReplaceRequest,
        crate::schemas::workspace::WorkspaceStageLayout,
        crate::schemas::workspace::WorkspaceLayoutResource,
        crate::schemas::workspace::WorkspaceLayoutReplaceRequest,
        crate::schemas::mesh::MeshSummaryResource,
        crate::schemas::mesh::MeshCapabilitiesResource,
        crate::schemas::mesh::MeshCapabilityMatrixResource,
        crate::schemas::mesh::MeshFeatureCapabilityResource,
        crate::schemas::mesh::MeshLayeredPolicyResource,
        crate::schemas::mesh::MeshMixedLayerTopologyCertificateSummaryResource,
        crate::schemas::mesh::MeshMixedLayerTopologyCertificateV2SummaryResource,
        crate::schemas::mesh::MeshMixedMagneticRegionSummaryResource,
        crate::schemas::mesh::MeshMixedExactSweepSummaryResource,
        crate::schemas::mesh::MeshMixedCertificateFamilyQualityGateResource,
        crate::schemas::mesh::MeshMixedCertificateQualityEvidenceResource,
        crate::schemas::mesh::MeshMixedCertificateQualityEvidenceStatus,
        crate::schemas::mesh::MeshMixedP1ExecutionResource,
        crate::schemas::mesh::MeshMixedLayerTopologyRejectionResource,
        crate::schemas::mesh::MeshMixedTopologyProvenanceResource,
        crate::schemas::mesh::MeshSharedDomainBuildReportResource,
        crate::schemas::mesh::MeshSemanticsResource,
        crate::schemas::mesh::MeshAirboxEstimateRequest,
        crate::schemas::mesh::MeshAirboxEstimateResource,
        crate::schemas::mesh::MeshAirboxBodyProposal,
        crate::schemas::mesh::MeshAirboxSizingProposal,
        crate::schemas::mesh::MeshUniverseConfigResource,
        crate::schemas::mesh::MeshUniverseConfigReplaceRequest,
        crate::schemas::mesh::MeshUniverseReportResource,
        crate::schemas::mesh::MeshUniverseQualityResource,
        crate::schemas::mesh::MeshSharedDomainConfigResource,
        crate::schemas::mesh::MeshSharedDomainConfigReplaceRequest,
        crate::schemas::mesh::MeshSharedDomainReportResource,
        crate::schemas::mesh::MeshSharedDomainQualityResource,
        crate::fem_cross_section::CrossSectionQualityMetric,
        crate::fem_cross_section_image::CrossSectionImageColorScale,
        crate::schemas::mesh::MeshRealizedSizeFieldsResource,
        crate::schemas::mesh::MeshQualityGatesResource,
        crate::schemas::mesh::MeshObjectSegmentResource,
        crate::schemas::mesh::MeshPartResource,
        crate::schemas::mesh::MeshRegionMembershipListResource,
        crate::schemas::mesh::MeshRegionMembershipResource,
        crate::schemas::mesh::FdmRegionLegendEntryResource,
        crate::schemas::mesh::FdmMagneticSupportSemanticRole,
        crate::schemas::mesh::FdmMagneticSupportSummaryResource,
        crate::schemas::mesh::FdmRegionMembershipResource,
        crate::schemas::mesh::MeshSharedDomainManifestResource,
        crate::schemas::mesh::MeshObjectConfigResource,
        crate::schemas::mesh::MeshObjectConfigReplaceRequest,
        crate::schemas::mesh::MeshObjectReportResource,
        crate::schemas::mesh::MeshObjectQualityResource,
        crate::schemas::mesh::MeshRegionQualityResource,
        crate::schemas::mesh::MeshObjectSizeFieldResource,
        crate::schemas::mesh::MeshHistogramBinElementsResource,
        crate::schemas::mesh::MeshInterfaceConfigResource,
        crate::schemas::mesh::MeshInterfaceConfigReplaceRequest,
        crate::schemas::mesh::MeshInterfaceReportResource,
        crate::schemas::mesh::MeshInterfaceQualityResource,
        crate::schemas::mesh::MeshActiveBuildResource,
        crate::schemas::mesh::MeshBuildCancelResponse,
        crate::schemas::mesh::MeshBuildPolicyDiffResource,
    ))
)]
struct ApiDocPart7;

#[derive(OpenApi)]
#[openapi(
    paths(
        crate::router_v2::handlers::model::script_authoring::restore_authoring_script,
        crate::router_v2::handlers::model::script_authoring::bind_authoring_script,
        crate::router_v2::handlers::model::script_authoring::save_script_as,
        crate::router_v2::handlers::model::planar_monitors::list_planar_monitors,
        crate::router_v2::handlers::model::planar_monitors::create_planar_monitor,
        crate::router_v2::handlers::model::planar_monitors::get_planar_monitor,
        crate::router_v2::handlers::model::planar_monitors::patch_planar_monitor,
        crate::router_v2::handlers::model::planar_monitors::delete_planar_monitor,
        crate::router_v2::handlers::model::planar_monitors::duplicate_planar_monitor,
        crate::router_v2::handlers::analysis::analytic_references::list_analytic_reference_models,
        crate::router_v2::handlers::analysis::trajectory_postprocessing::inspect_postprocessing_trajectory,
        crate::router_v2::handlers::analysis::trajectory_postprocessing::run_postprocessing_trajectory,
        crate::router_v2::handlers::analysis::trajectory_postprocessing::get_postprocessing_trajectory_fem_mode,
        crate::router_v2::handlers::analysis::postprocessing::list_postprocessing_definitions,
        crate::router_v2::handlers::analysis::postprocessing::create_postprocessing_definition,
        crate::router_v2::handlers::analysis::postprocessing::get_postprocessing_definition,
        crate::router_v2::handlers::analysis::postprocessing::patch_postprocessing_definition,
        crate::router_v2::handlers::analysis::postprocessing::delete_postprocessing_definition,
        crate::router_v2::handlers::model::frozen_spins::list_frozen_spins,
        crate::router_v2::handlers::model::frozen_spins::create_frozen_spins,
        crate::router_v2::handlers::model::frozen_spins::get_frozen_spins,
        crate::router_v2::handlers::model::frozen_spins::patch_frozen_spins,
        crate::router_v2::handlers::model::frozen_spins::delete_frozen_spins,
        crate::router_v2::handlers::model::frozen_spins::create_frozen_spins_preview,
        crate::router_v2::handlers::model::frozen_spins::get_frozen_spins_preview,
        crate::router_v2::handlers::model::frozen_spins::activate_frozen_spins_preview,
        crate::router_v2::handlers::simulation::commands::submit_command,
        crate::router_v2::handlers::simulation::runtime::get_command_status,
        crate::router_v2::handlers::simulation::runtime::get_command_detail,
        crate::router_v2::handlers::simulation::runtime::report_command_failure,
        crate::router_v2::handlers::persistence::assets::import_asset,
        crate::router_v2::handlers::persistence::projects::create,
        crate::router_v2::handlers::persistence::projects::open,
        crate::router_v2::handlers::persistence::projects::authoring_update,
        crate::router_v2::handlers::persistence::script_project::from_script,
        crate::router_v2::handlers::persistence::server_projects::open_project_path,
        crate::router_v2::handlers::persistence::server_projects::save_project_server,
        crate::router_v2::handlers::persistence::server_projects::record_project_outcome_server,
        crate::router_v2::handlers::persistence::server_projects::upload_project_server,
        crate::router_v2::handlers::persistence::server_projects::download_project_server,
        crate::router_v2::handlers::persistence::server_projects::upload_session_import,
        crate::router_v2::handlers::persistence::projects::submit_run,
        crate::router_v2::handlers::persistence::projects::run_intent_preparation::prepare,
        crate::router_v2::handlers::persistence::projects::submit_batch,
    ),
    components(schemas(
        crate::schemas::mesh::MeshBuildProvenanceResource,
        crate::schemas::mesh::MeshBuildPublishedResourcesResource,
        crate::schemas::mesh::MeshBuildHistoryResource,
        crate::schemas::mesh::MeshLastSuccessfulBuildResource,
        crate::schemas::mesh::MeshBuildCommandRequest,
        crate::schemas::commands::RuntimeCommandRunPrecondition,
        crate::schemas::commands::RuntimeInitialStateRequest,
        crate::schemas::commands::RuntimeAuthoredInitialStateSource,
        crate::schemas::commands::StructuredCommandRequest,
        crate::schemas::commands::CommandResponse,
        crate::schemas::commands::CommandExecutionBinding,
        crate::schemas::relaxation::RelaxationAlgorithm,
        crate::schemas::relaxation::StageStopReason,
        crate::schemas::relaxation::StageMetricKind,
        crate::schemas::relaxation::StageMetricUnit,
        crate::schemas::authoring::SceneResource,
        crate::schemas::authoring::ThermalNoiseResource,
        crate::schemas::authoring::StudyDynamicsResource,
        crate::schemas::authoring::StrainThermodynamicLawResource,
        crate::schemas::authoring::StudyThermodynamicsResource,
        crate::schemas::authoring::SceneMetadataResource,
        crate::schemas::authoring::SceneObjectResource,
        crate::schemas::authoring::SceneMaterialResource,
        crate::schemas::authoring::ScenePatchRequest,
        crate::schemas::authoring::PhysicsGraphResource,
        crate::schemas::authoring::PhysicsGraphObjectResource,
        crate::schemas::authoring::PhysicsGraphObjectTypeResource,
        crate::schemas::authoring::PhysicsGraphModuleResource,
        crate::schemas::authoring::PhysicsGraphScopeResource,
        crate::schemas::authoring::PhysicsGraphEdgeResource,
        crate::schemas::authoring::PhysicsGraphActivationResource,
        crate::schemas::authoring::PhysicsGraphPresentationResource,
        crate::schemas::authoring::PhysicsGraphProvenanceResource,
        crate::schemas::authoring::CurrentTransportListResource,
        crate::schemas::authoring::SpinTransportListResource,
        crate::schemas::authoring::SpinTorqueListResource,
        crate::schemas::authoring::OerstedFieldListResource,
        crate::schemas::authoring::CurrentTransportMutationRequest,
        crate::schemas::authoring::SpinTransportMutationRequest,
        crate::schemas::authoring::SpinTorqueMutationRequest,
        crate::schemas::authoring::OerstedFieldMutationRequest,
        crate::schemas::authoring::SpinAuthoringDeleteRequest,
        crate::schemas::authoring::CurrentTransportCommitResource,
        crate::schemas::authoring::SpinTransportCommitResource,
        crate::schemas::authoring::SpinTorqueCommitResource,
        crate::schemas::authoring::OerstedFieldCommitResource,
        fullmag_authoring::SceneRegionRef,
        fullmag_authoring::CurrentTransportKind,
        fullmag_authoring::CurrentTransportModel,
        fullmag_authoring::SceneTransportCoupling,
        fullmag_authoring::SceneStructuredCutAxis,
        fullmag_authoring::SceneStructuredCutCoordinateFrame,
        fullmag_authoring::SceneStructuredCutNormal,
        fullmag_authoring::SceneStructuredCutPlane,
        fullmag_authoring::SceneImpressedPotentialJump,
        fullmag_authoring::SceneStructuredCurrentDrive,
        fullmag_authoring::SceneStructuredCurrentSourceCut,
        fullmag_authoring::SceneStructuredCurrentClosure,
        fullmag_authoring::SceneChargeTransportMaterial,
        fullmag_authoring::SceneChargeTransportMaterialAssignment,
        fullmag_authoring::SceneChargeBoundary,
        fullmag_authoring::SceneChargePotentialGauge,
        fullmag_authoring::SceneChargeSolverPolicy,
        fullmag_authoring::SceneCurrentTransport,
        crate::schemas::mtj::TunnelBarrierListResource,
        crate::schemas::mtj::TunnelBarrierMutationRequest,
        crate::schemas::mtj::TunnelBarrierCommitResource,
        crate::schemas::mtj::ExchangeBiasListResource,
        crate::schemas::mtj::ExchangeBiasMutationRequest,
        crate::schemas::mtj::ExchangeBiasCommitResource,
        crate::schemas::mtj::InterfacialAnisotropyListResource,
        crate::schemas::mtj::InterfacialAnisotropyMutationRequest,
        crate::schemas::mtj::InterfacialAnisotropyCommitResource,
        crate::schemas::mtj::ExternalCircuitListResource,
        crate::schemas::mtj::ExternalCircuitMutationRequest,
        crate::schemas::mtj::ExternalCircuitCommitResource,
        crate::schemas::mtj::MtjAuthoringDeleteRequest,
        crate::schemas::mtj::MtjAuthoringOperation,
        crate::schemas::mtj::MtjValidationCandidate,
        crate::schemas::mtj::MtjValidationRequest,
        crate::schemas::mtj::MtjValidationIssue,
        crate::schemas::mtj::MtjValidationResponse,
        crate::schemas::mtj::MtjSweepExecutionProvenanceSchema,
        crate::schemas::mtj::MtjSweepManifestSchema,
        crate::schemas::mtj::MtjIvSweepPointSchema,
        crate::schemas::mtj::MtjIvSweepResource,
        crate::schemas::mtj::MtjBiasCurrentSweepPointSchema,
        crate::schemas::mtj::MtjBiasCurrentSweepResource,
        crate::schemas::mtj::MtjSpinDiodeSweepPointSchema,
    ))
)]
struct ApiDocPart8;

#[derive(OpenApi)]
#[openapi(
    paths(
        crate::router_v2::handlers::persistence::projects::list_batches,
        crate::router_v2::handlers::persistence::projects::list_batch_cases,
        crate::router_v2::handlers::persistence::projects::command_batch,
        crate::router_v2::handlers::persistence::projects::list_runs,
        crate::router_v2::handlers::persistence::projects::get_run,
        crate::router_v2::handlers::persistence::projects::materialize_run,
        crate::router_v2::handlers::persistence::projects::cancel_run_task,
        crate::router_v2::handlers::persistence::projects::retry_run_task,
        crate::router_v2::handlers::persistence::solutions::get_solution_set_discovery,
        crate::router_v2::handlers::simulation::runtime::get_current_run,
        crate::router_v2::handlers::simulation::runtime::get_simulation_preparation,
        crate::router_v2::handlers::simulation::runtime::materialize_live_preparation,
        crate::router_v2::handlers::simulation::runtime::get_run_by_id,
        crate::router_v2::handlers::simulation::runtime::get_stage_execution,
        crate::router_v2::handlers::simulation::stage_recovery::get_stage_recovery,
        crate::router_v2::handlers::simulation::stage_recovery::retry_failed_stage,
        crate::router_v2::handlers::simulation::runtime::get_hysteresis_plan,
        crate::router_v2::handlers::simulation::runtime::get_hysteresis_protocol,
        crate::router_v2::handlers::simulation::runtime::get_hysteresis_stage_saturation,
        crate::router_v2::handlers::simulation::runtime::get_hysteresis_orientation,
        crate::router_v2::handlers::simulation::runtime::get_hysteresis_settle_pipeline,
        crate::router_v2::handlers::simulation::runtime::get_hysteresis_execution_tree,
        crate::router_v2::handlers::simulation::runtime::get_hysteresis_progress,
        crate::router_v2::handlers::simulation::runtime::get_solver_status,
        crate::router_v2::handlers::simulation::runtime::get_solver_energies_current,
        crate::router_v2::handlers::simulation::runtime::get_solver_energies_history,
        crate::router_v2::handlers::simulation::runtime::get_object_metrics,
        crate::router_v2::handlers::data::artifacts::list_artifacts,
        crate::router_v2::handlers::data::artifacts::get_artifact_content,
        crate::router_v2::handlers::data::artifacts::get_artifact,
        crate::router_v2::handlers::data::antenna::get_antenna_field_solution,
        crate::router_v2::handlers::data::antenna::get_antenna_field_solution_payload,
        crate::router_v2::handlers::data::antenna::get_antenna_stage_output_catalog,
        crate::router_v2::handlers::data::antenna_inspection::get_antenna_external_lead_inspection,
        crate::router_v2::handlers::data::antenna_inspection::get_antenna_external_lead_inspection_display,
        crate::router_v2::handlers::data::antenna_inspection::get_antenna_external_lead_inspection_payload,
        crate::router_v2::handlers::data::accepted_antenna_payload::get_accepted_antenna_payload,
        crate::router_v2::handlers::data::accepted_antenna_resource::get_accepted_antenna_inspection,
        crate::router_v2::handlers::data::accepted_antenna_resource::get_accepted_antenna_catalog,
        crate::router_v2::handlers::data::antenna::get_antenna_source_spectrum,
        crate::router_v2::handlers::data::antenna::get_antenna_source_spectrum_payload,
    ),
    components(schemas(
        crate::schemas::mtj::MtjRfFrequencySweepResource,
        crate::schemas::mtj::MtjSpatialFftPointSummary,
        crate::schemas::mtj::MtjSpatialFftMetadataResource,
        fullmag_authoring::SceneBoxFaceSelector,
        fullmag_authoring::SceneAxialCapSelector,
        fullmag_authoring::SceneMultilayerAxis,
        fullmag_authoring::SceneSurfaceSelector,
        fullmag_authoring::SceneExchangeBiasAfModel,
        fullmag_authoring::KnownSceneExchangeBiasInterface,
        fullmag_authoring::SceneExchangeBiasInterface,
        fullmag_authoring::KnownSceneInterfacialAnisotropy,
        fullmag_authoring::SceneInterfacialAnisotropy,
        fullmag_authoring::SceneTunnelBarrierFormulation,
        fullmag_authoring::SceneTunnelRefreshMode,
        fullmag_authoring::SceneTunnelBreakdownPolicy,
        fullmag_authoring::KnownSceneTunnelBarrier,
        fullmag_authoring::SceneTunnelBarrier,
        fullmag_authoring::SceneExternalCircuitTopology,
        fullmag_authoring::KnownSceneExternalCircuit,
        fullmag_authoring::SceneExternalCircuit,
        fullmag_authoring::SceneVoronoiAxisDistribution,
        fullmag_authoring::SceneVoronoiParameterField,
        fullmag_authoring::SceneSpinTransportMode,
        fullmag_authoring::SceneReactionLength,
        fullmag_authoring::SceneDisabledReaction,
        fullmag_authoring::SceneSpinTransportMaterial,
        fullmag_authoring::SceneSpinTransportMaterialAssignment,
        fullmag_authoring::SceneSurfaceRef,
        fullmag_authoring::SceneSpinInterface,
        fullmag_authoring::SceneSpinBoundary,
        fullmag_authoring::SceneLinearTransportSolverPolicy,
        fullmag_authoring::SceneSpinSolverPolicy,
        fullmag_authoring::SceneTransportDiscretization,
        fullmag_authoring::SceneTransportDevice,
        fullmag_authoring::SceneTransportPrecision,
        fullmag_authoring::SceneTransportExecutionMode,
        fullmag_authoring::SceneRequestedTransportExecution,
        fullmag_authoring::KnownSceneSpinTransport,
        fullmag_authoring::SceneSpinTransport,
        fullmag_authoring::SlonczewskiFormulaVersion,
        fullmag_authoring::SlonczewskiRealization,
        fullmag_authoring::SlonczewskiRealizationKind,
        fullmag_authoring::SlonczewskiRealizationVersion,
        fullmag_authoring::ZhangLiFormulaVersion,
        fullmag_authoring::ZhangLiOperatorVersion,
        fullmag_authoring::PrescribedSotSchemaVersion,
        fullmag_authoring::PrescribedSotFormulaVersion,
        fullmag_authoring::SceneTimeEnvelope,
        fullmag_authoring::SceneTimeEnvelopePoint,
        fullmag_authoring::SceneEnvelopeInterpolation,
        fullmag_authoring::SceneEnvelopeExtrapolation,
        fullmag_authoring::ScenePrescribedSotDrive,
        fullmag_authoring::SceneCompatibilityOrigin,
        fullmag_authoring::SceneSpinTorque,
        fullmag_authoring::SceneOerstedTimeDependence,
        fullmag_authoring::OerstedFieldModel,
        fullmag_authoring::SceneOerstedRealization,
        fullmag_authoring::SceneOerstedField,
        crate::schemas::authoring::AuthoringTransactionRequest,
        crate::schemas::authoring::AuthoringTransactionResponse,
        crate::schemas::authoring::BooleanOperandToggle,
        crate::schemas::authoring::BooleanOperandInput,
        fullmag_authoring::SceneArrayAxisSpec,
        fullmag_authoring::SceneArrayDirection,
        fullmag_authoring::SceneArraySpacingMode,
        crate::schemas::authoring::MagnetizationApplyRequest,
        crate::schemas::authoring::MagnetizationApplyTarget,
        crate::schemas::authoring::MagnetizationApplyScope,
        crate::schemas::authoring::MagnetizationApplyReceiptResource,
        crate::schemas::authoring::MagnetizationApplyStatus,
        crate::schemas::authoring::PreparedInitialStateResource,
        crate::schemas::authoring::StudyRuntimeResource,
        crate::schemas::authoring::StudyRuntimePatchRequest,
        crate::schemas::gpu::GpuSelectionPolicySchema,
        crate::schemas::gpu::GpuAllocationModeSchema,
        crate::schemas::gpu::GpuEligibilityStatusSchema,
        crate::schemas::gpu::GpuReservationOwnerKindSchema,
        crate::schemas::gpu::GpuReservationResource,
        crate::schemas::gpu::GpuSelectionRequestSchema,
        crate::schemas::gpu::SessionGpuReservationRequest,
        crate::schemas::gpu::SessionGpuReservationSummary,
        crate::schemas::gpu::SessionGpuReservationResource,
        crate::schemas::gpu::PlatformGpuDeviceResource,
        crate::schemas::gpu::PlatformGpuInventoryResource,
        crate::schemas::gpu::GpuCandidateEvaluationResource,
        crate::schemas::gpu::GpuRecommendationRequest,
    ))
)]
struct ApiDocPart9;

#[derive(OpenApi)]
#[openapi(
    paths(
        crate::router_v2::handlers::analysis::eigen::get_spectrum,
        crate::router_v2::handlers::analysis::eigen::get_spectrum_v2,
        crate::router_v2::handlers::analysis::eigen::get_mode,
        crate::router_v2::handlers::analysis::eigen::get_mode_v2,
        crate::router_v2::handlers::analysis::eigen::get_dispersion,
        crate::router_v2::handlers::analysis::eigen::get_dispersion_csv,
        crate::router_v2::handlers::analysis::eigen::get_branches,
        crate::router_v2::handlers::analysis::eigen::get_branches_v2,
        crate::router_v2::handlers::analysis::frequency_domain::get_frequency_domain_manifest_v1,
        crate::router_v2::handlers::analysis::frequency_domain::get_frequency_domain_eigen_spectrum_v2,
        crate::router_v2::handlers::analysis::frequency_domain::get_frequency_domain_eigen_spectrum_v3,
        crate::router_v2::handlers::analysis::frequency_domain::get_frequency_domain_eigen_fourier_spectrum_v1,
        crate::router_v2::handlers::analysis::frequency_domain::get_frequency_domain_eigen_fourier_spectrum_v2,
        crate::router_v2::handlers::analysis::frequency_domain::query_frequency_domain_eigen_fourier_k,
        crate::router_v2::handlers::analysis::run_catalog::get_sessionless_run_eigen_fourier_spectrum_v2,
        crate::router_v2::handlers::analysis::run_catalog::query_sessionless_run_eigen_fourier_k,
        crate::router_v2::handlers::analysis::frequency_domain::get_frequency_domain_eigen_branches_v2,
        crate::router_v2::handlers::analysis::frequency_domain::get_frequency_domain_eigen_field_sweep,
        crate::router_v2::handlers::analysis::frequency_domain::get_frequency_domain_eigen_dispersion,
        crate::router_v2::handlers::analysis::frequency_domain::get_frequency_domain_eigen_diagnostics_v2,
        crate::router_v2::handlers::analysis::frequency_domain::get_frequency_domain_eigen_solver_diagnostics_v1,
        crate::router_v2::handlers::analysis::frequency_domain::get_frequency_domain_eigen_mode,
        crate::router_v2::handlers::analysis::frequency_domain::get_frequency_domain_eigen_mode_field_meta,
        crate::router_v2::handlers::analysis::frequency_domain::get_frequency_domain_fmr_peaks,
        crate::router_v2::handlers::analysis::frequency_domain::get_frequency_domain_fmr_resonance_fits,
        crate::router_v2::handlers::analysis::frequency_domain::get_frequency_domain_fmr_kittel_fit,
        crate::router_v2::handlers::analysis::frequency_domain::get_frequency_domain_response_magnetic_sweep,
        crate::router_v2::handlers::analysis::frequency_domain::get_frequency_domain_response_progress_v1,
        crate::router_v2::handlers::analysis::frequency_domain::get_frequency_domain_response_cancel_requested_v1,
        crate::router_v2::handlers::analysis::frequency_domain::get_frequency_domain_response_solver_diagnostics_v1,
        crate::router_v2::handlers::analysis::frequency_domain::get_frequency_domain_response_diagnostics_v1,
        crate::router_v2::handlers::analysis::frequency_domain::get_frequency_domain_response_frequency_point,
        crate::router_v2::handlers::analysis::frequency_domain::get_frequency_domain_response_field_meta,
        crate::router_v2::handlers::analysis::results::get_analysis_result_dataset_catalog,
        crate::router_v2::handlers::analysis::results::get_analysis_result_dataset_manifest,
        crate::router_v2::handlers::analysis::results::get_analysis_result_axis_values,
        crate::router_v2::handlers::analysis::results::get_analysis_result_samples,
        crate::router_v2::handlers::analysis::results::get_analysis_result_items,
        crate::router_v2::handlers::analysis::results::get_analysis_result_item,
        crate::router_v2::handlers::analysis::results::get_analysis_result_branches,
        crate::router_v2::handlers::analysis::results::get_analysis_result_branch,
    ),
    components(schemas(
        crate::schemas::gpu::GpuRecommendationResource,
        crate::schemas::authoring::ParallelExecutionResource,
        crate::schemas::authoring::ParallelExecutionModeResource,
        crate::schemas::authoring::SamplingPeriodPolicyResource,
        crate::schemas::authoring::AutomaticOutputSamplingResource,
        crate::schemas::authoring::AutomaticTableAutosaveResource,
        crate::schemas::authoring::StageAutosaveLayoutResource,
        crate::schemas::authoring::StageAutosaveFormatResource,
        crate::schemas::authoring::StageTableAutosaveResource,
        crate::schemas::authoring::FieldAutosaveResource,
        crate::schemas::authoring::StageAutosaveResource,
        crate::schemas::authoring::NullableU32PatchValue,
        crate::schemas::authoring::NullableF64PatchValue,
        crate::schemas::authoring::NullableStringPatchValue,
        crate::schemas::authoring::MaterialPropertiesResource,
        crate::schemas::authoring::MaterialResource,
        crate::schemas::authoring::MagnetizationAssetResource,
        crate::schemas::authoring::MagnetizationAssetPatchRequest,
        crate::schemas::authoring::MaterialPropertiesPatchRequest,
        crate::schemas::authoring::MaterialPatchRequest,
        crate::schemas::authoring::ObjectInteractionResource,
        crate::schemas::authoring::ObjectInteractionPatchRequest,
        crate::schemas::authoring::ObjectGeometryPatchRequest,
        crate::schemas::authoring::ObjectCreateRequest,
        crate::schemas::authoring::ObjectPatchRequest,
        crate::schemas::authoring::ObjectRegionCreateRequest,
        crate::schemas::authoring::ObjectRegionPatchRequest,
        crate::schemas::authoring::SceneObjectRegionPatch,
        crate::schemas::authoring::SceneCouplingPatch,
        crate::schemas::authoring::CouplingCreateRequest,
        crate::schemas::authoring::CouplingPatchRequest,
        crate::schemas::authoring::CouplingDeleteRequest,
        crate::schemas::authoring::ObjectRegionDuplicateRequest,
        crate::schemas::authoring::ObjectRegionReorderRequest,
        crate::schemas::authoring::GeometryRealizationRequest,
        fullmag_authoring::GeometryBackendTarget,
        fullmag_authoring::GeometrySupportStatus,
        fullmag_authoring::GeometryDiagnosticSeverity,
        fullmag_authoring::GeometryDiagnostic,
        fullmag_authoring::PrimitiveGeometryCapability,
        fullmag_authoring::BooleanGeometryCapability,
        fullmag_authoring::GeometryCapabilitiesResource,
        fullmag_authoring::GeometryValidationResource,
        fullmag_authoring::GeometryDiagnosticsResource,
        fullmag_authoring::GeometryRealizationSnapshot,
        fullmag_authoring::RealizedGeometryBody,
        fullmag_authoring::GeometryRegionCandidate,
        fullmag_authoring::GeometryProvenanceEntry,
        crate::schemas::authoring::RegionResource,
        crate::schemas::authoring::RegionListResource,
        crate::schemas::authoring::RegionDiagnosticResource,
        crate::schemas::authoring::RegionDiagnosticsResource,
        crate::schemas::authoring::RegionPatchRequest,
        crate::schemas::authoring::MaterialParameterFieldResource,
        crate::schemas::authoring::MaterialParameterFieldListResource,
        crate::schemas::authoring::MaterialParameterFieldDataSummaryResource,
        fullmag_authoring::SceneSurfaceNormalPolarity,
        fullmag_authoring::SceneSurfaceNormalSource,
        crate::schemas::authoring::MaterialParameterFieldDataListResource,
        crate::schemas::authoring::MaterialParameterFieldDataResource,
        crate::schemas::authoring::CouplingEndpointResolutionResource,
        crate::schemas::authoring::CouplingResource,
        crate::schemas::authoring::CouplingListResource,
        crate::schemas::authoring::UniverseResource,
        crate::schemas::authoring::UniversePatchRequest,
        crate::schemas::authoring::UniverseFitRequest,
        crate::schemas::runtime::CurrentRunResource,
        crate::schemas::runtime::ResolvedFallbackResource,
        crate::schemas::preparation::SimulationPreparationResource,
        crate::schemas::preparation::LivePreparationMaterializationRequest,
        crate::schemas::preparation::LivePreparationMaterializationResource,
        crate::schemas::preparation::PreparationMaterializationDisposition,
        crate::schemas::preparation::PreparationStatus,
        crate::schemas::preparation::PreparationStageId,
        crate::schemas::preparation::PreparationStageStatus,
        crate::schemas::preparation::PreparationLogLevel,
        crate::schemas::preparation::PreparationExecutionSummary,
        crate::schemas::preparation::PreparationClockAdjustment,
        crate::schemas::preparation::PreparationProgressStage,
        crate::schemas::preparation::PreparationLogEntryResource,
        crate::schemas::preparation::PreparationFailureResource,
        crate::schemas::runtime::StageExecutionResource,
        crate::schemas::stage_recovery::StageRecoveryResource,
        crate::schemas::stage_recovery::StageRecoveryNotice,
        crate::schemas::stage_recovery::StageRecoveryPhase,
        crate::schemas::stage_recovery::StageRecoveryRetryRequest,
        crate::schemas::stage_recovery::StageRecoveryRetryResource,
        crate::schemas::stage_recovery::StageRecoveryRetryDisposition,
    ))
)]
struct ApiDocPart10;

#[derive(OpenApi)]
#[openapi(
    paths(
        crate::router_v2::handlers::analysis::results::get_analysis_result_branch_points,
        crate::router_v2::handlers::analysis::results::get_analysis_result_relations,
        crate::router_v2::handlers::analysis::results::get_analysis_result_relation,
        crate::router_v2::handlers::analysis::results::get_analysis_result_projection,
        crate::router_v2::handlers::analysis::run_catalog::list_analysis_runs,
        crate::router_v2::handlers::analysis::run_catalog::recover_modal_publication_handler,
        crate::router_v2::handlers::persistence::solutions::get_solution_revision,
        crate::router_v2::handlers::persistence::solutions::get_solution_members,
        crate::router_v2::handlers::persistence::solutions::get_solution_artifacts,
        crate::router_v2::handlers::persistence::solutions::scalar::get_solution_scalar,
        crate::router_v2::handlers::persistence::solutions::get_materialized_dataset,
        crate::router_v2::handlers::persistence::solutions::get_materialized_dataset_slice,
        crate::router_v2::handlers::persistence::solutions::saved_geometry::get_saved_field_geometry,
        crate::router_v2::handlers::persistence::solutions::saved_planar::get_saved_planar_meta,
        crate::router_v2::handlers::persistence::solutions::saved_planar::get_saved_planar_scalar,
        crate::router_v2::handlers::persistence::solutions::saved_planar::get_saved_planar_vectors,
        crate::router_v2::handlers::persistence::solutions::saved_planar::get_saved_planar_occupancy,
        crate::router_v2::handlers::persistence::solutions::saved_planar::get_saved_planar_probe,
        crate::router_v2::handlers::persistence::solutions::saved_geometry::get_saved_field_geometry_topology,
        crate::router_v2::handlers::persistence::solutions::saved_geometry::get_saved_field_geometry_support,
        crate::router_v2::handlers::analysis::response::get_magnetic_response_sweep_v1,
        crate::router_v2::handlers::analysis::spin_wave_response::get_spin_wave_gamma,
        crate::router_v2::handlers::analysis::spin_wave_response::get_dynamic_structure_factor,
        crate::router_v2::handlers::analysis::extensions::get_object_topological_charge,
        crate::router_v2::handlers::analysis::extensions::post_mfm_lift_scan,
        crate::router_v2::handlers::analysis::mtj::get_mtj_iv_sweep,
        crate::router_v2::handlers::analysis::mtj::get_mtj_bias_current_sweep,
        crate::router_v2::handlers::analysis::mtj::get_mtj_rf_frequency_sweep,
        crate::router_v2::handlers::analysis::mtj::get_mtj_spatial_fft_metadata,
        crate::router_v2::handlers::analysis::mtj::get_mtj_spatial_fft_field_binary,
        crate::router_v2::handlers::analysis::hysteresis::get_points,
        crate::router_v2::handlers::analysis::hysteresis::get_metrics,
        crate::router_v2::handlers::analysis::hysteresis::get_saturation,
        crate::router_v2::handlers::analysis::hysteresis::get_adaptive_refinement,
        crate::router_v2::handlers::analysis::hysteresis::get_branches,
        crate::router_v2::handlers::analysis::hysteresis::get_bookmarks,
        crate::router_v2::handlers::analysis::hysteresis::post_bookmark,
        crate::router_v2::handlers::analysis::hysteresis::get_angular_family,
        crate::router_v2::handlers::analysis::hysteresis::get_angular_family_variant_points,
        crate::router_v2::handlers::analysis::hysteresis::get_minor_loops,
        crate::router_v2::handlers::analysis::hysteresis::get_reversal_fields,
        crate::router_v2::handlers::analysis::hysteresis::get_point_by_id,
    ),
    components(schemas(
        crate::schemas::runtime::StageExecutionRecordResource,
        crate::schemas::runtime::AntennaOperationProgressResource,
        crate::schemas::runtime::AntennaInspectionDiscoveryResource,
        crate::schemas::runtime::AntennaInspectionDiscoveryState,
        crate::schemas::runtime::ParallelExecutionTelemetryResource,
        crate::schemas::hysteresis::HysteresisAutoFieldEstimateSchema,
        crate::schemas::hysteresis::HysteresisStagePlanSchema,
        crate::schemas::hysteresis::HysteresisStorageEstimateSchema,
        crate::schemas::hysteresis::HysteresisProtocolSchema,
        crate::schemas::hysteresis::HysteresisStageSaturationSchema,
        crate::schemas::hysteresis::HysteresisOrientationSchema,
        crate::schemas::hysteresis::HysteresisSettlePipelineSchema,
        crate::schemas::hysteresis::HysteresisBookmarkPointRequest,
        crate::schemas::hysteresis::HysteresisBookmarkSchema,
        crate::schemas::hysteresis::HysteresisBookmarksResource,
        crate::schemas::hysteresis::HysteresisExecutionTreeResource,
        crate::schemas::hysteresis::HysteresisExecutionTreeNode,
        crate::schemas::hysteresis::HysteresisProgressSchema,
        crate::schemas::runtime::SolverStatusResource,
        crate::schemas::runtime::SolverEnergyCurrentResource,
        crate::schemas::runtime::SolverEnergyHistoryResource,
        crate::schemas::runtime::SolverEnergyRow,
        crate::schemas::runtime::ObjectMetricsResource,
        crate::schemas::runtime::ObjectMagnetizationAverage,
        crate::schemas::runtime::ObjectEnergySummary,
        crate::schemas::runtime::CommandQueueStatusResource,
        crate::schemas::runtime::CommandStatusResource,
        crate::schemas::runtime::CommandDetailResource,
        crate::schemas::common::ApiErrorResponse,
        crate::schemas::common::HealthResponse,
        crate::schemas::common::HostEngineEntry,
        crate::schemas::common::RuntimeCapabilityMatrix,
        crate::types::ArtifactEntry,
        crate::types::ArtifactResource,
        crate::types::StageAutosaveArtifactMetadata,
        crate::types::StageAutosaveArtifactStageMetadata,
        crate::types::RegionOwnedArtifactProvenance,
        crate::field_slice::SlicePlane,
        crate::types::ImportSessionAssetRequest,
        crate::types::SessionAssetImportResponse,
        crate::types::ImportedAssetSummary,
        crate::types::BoundsSummary,
        crate::types::ScriptSyncRequest,
        crate::types::ScriptSyncResponse,
        crate::types::ScriptSourceResponse,
        crate::types::DiskWritePolicy,
        crate::types::SessionScriptSummary,
        crate::router_v2::handlers::model::script_authoring::ScriptAnalyzeRequest,
        crate::router_v2::handlers::model::script_authoring::ScriptAnalyzeResponse,
        crate::router_v2::handlers::model::script_authoring::ProposedTargetPath,
        crate::router_v2::handlers::model::script_authoring::DeleteEntityPreviewRequest,
        crate::router_v2::handlers::model::script_authoring::ScriptPatchRequest,
        crate::router_v2::handlers::model::script_authoring::ScriptPatchResponse,
        crate::router_v2::handlers::model::script_authoring::ScriptExecutionConsent,
        crate::router_v2::handlers::model::script_authoring::ScriptApplyRequest,
        crate::router_v2::handlers::model::script_authoring::ScriptApplyResponse,
        crate::router_v2::handlers::model::script_authoring::ScriptSaveTarget,
        crate::router_v2::handlers::model::script_authoring::ScriptSaveRequest,
        crate::router_v2::handlers::model::script_authoring::ScriptSaveResponse,
        crate::router_v2::handlers::model::script_authoring::ScriptDiskConflictError,
        crate::router_v2::handlers::model::script_authoring::ScriptRestoreRequest,
        crate::router_v2::handlers::model::script_authoring::ScriptRestoreResponse,
        crate::router_v2::handlers::model::script_authoring::ScriptBindRequest,
        crate::router_v2::handlers::model::script_authoring::ScriptBindResponse,
        crate::router_v2::handlers::model::script_authoring::ScriptSaveAsRequest,
        crate::router_v2::handlers::model::script_authoring::ScriptSaveAsResponse,
        fullmag_script_cst::ByteRange,
        fullmag_script_cst::LineCol,
        fullmag_script_cst::EditabilityClass,
        fullmag_script_cst::CursorContextKind,
        fullmag_script_cst::ParsedCallArg,
        fullmag_script_cst::CursorContext,
        fullmag_script_cst::CellSection,
        fullmag_script_cst::ConstDefinition,
        fullmag_script_cst::DiagnosticSeverity,
        fullmag_script_cst::ScriptDiagnostic,
        fullmag_script_cst::ParsedCommand,
        fullmag_script_cst::ScriptEntityBinding,
        fullmag_script_cst::LineEnding,
        fullmag_script_cst::QuoteStyle,
        fullmag_script_cst::DetectedStyle,
        fullmag_script_cst::ScriptSurface,
        fullmag_script_cst::ScriptAnalysis,
        fullmag_script_cst::TextEdit,
        fullmag_script_cst::PatchMode,
        fullmag_script_cst::ConstEditStrategy,
    ))
)]
struct ApiDocPart11;

#[derive(OpenApi)]
#[openapi(
    paths(
        crate::router_v2::handlers::analysis::hysteresis::get_stage_settle_trace,
        crate::router_v2::handlers::analysis::hysteresis::get_settle_trace,
        crate::router_v2::handlers::analysis::hysteresis::get_supervisor_log,
        crate::router_v2::handlers::analysis::hysteresis::launch_supervisor_comparison_variant,
        crate::router_v2::handlers::analysis::sessionless_data::get_sessionless_hysteresis_supervisor_log,
        crate::router_v2::handlers::platform::system::get_engine_log,
        crate::router_v2::handlers::platform::system::get_cpu_telemetry,
        crate::router_v2::handlers::platform::system::get_gpu_telemetry,
        crate::router_v2::handlers::platform::system::get_solver_profile,
        crate::router_v2::handlers::diagnostics::session_errors::get_session_errors,
        crate::router_v2::handlers::diagnostics::session_errors::append_session_errors,
        crate::router_v2::handlers::diagnostics::session_errors::clear_session_errors,
        crate::router_v2::handlers::platform::system::get_run_performance,
        crate::router_v2::handlers::persistence::session::export_session,
        crate::router_v2::handlers::persistence::session::inspect_project_archive,
        crate::router_v2::handlers::persistence::session::inspect_project_archive_from_path,
        crate::router_v2::handlers::persistence::session::commit_session,
        crate::router_v2::handlers::persistence::session::commit_session_from_path,
        crate::router_v2::handlers::persistence::session::list_checkpoints,
        crate::router_v2::handlers::persistence::session::get_checkpoint,
        crate::router_v2::handlers::persistence::session::delete_checkpoint,
        crate::router_v2::handlers::persistence::session::create_checkpoint,
        crate::router_v2::handlers::persistence::session::restore_checkpoint,
        crate::router_v2::handlers::persistence::session::export_field_state,
        crate::router_v2::handlers::persistence::session::inspect_field_state,
        crate::router_v2::handlers::persistence::session::import_field_state,
        crate::router_v2::handlers::persistence::session::list_recovery,
        crate::router_v2::handlers::persistence::session::clear_recovery,
        crate::router_v2::handlers::platform::system::get_capabilities,
        crate::router_v2::handlers::platform::system::get_health,
        crate::router_v2::handlers::platform::instances::get_instances,
        crate::router_v2::handlers::platform::runtime_service::get_runtime_service,
        crate::router_v2::handlers::platform::output_storage::get_output_storage_defaults,
        crate::router_v2::handlers::platform::output_storage::put_output_storage_defaults,
        crate::router_v2::handlers::platform::runtime_context::get_public_context,
        crate::router_v2::handlers::platform::runtime_context::get_runtime_context,
        crate::router_v2::handlers::fs::fs_roots,
        crate::router_v2::handlers::fs::fs_browse,
        crate::router_v2::handlers::fs::fs_mkdir,
        crate::router_v2::handlers::fs::fs_rename,
        crate::router_v2::handlers::fs::fs_delete_entry,
        crate::router_v2::handlers::fs::fs_read,
        crate::router_v2::handlers::fs::fs_download,
        crate::router_v2::handlers::fs::fs_upload,
    ),
    components(schemas(
        fullmag_script_cst::ScenePatchOp,
        fullmag_script_cst::UnpatchableItem,
        fullmag_script_cst::RebaseConflict,
        fullmag_script_cst::SurgicalPatchResult,
        fullmag_script_cst::DeleteReferenceSurface,
        fullmag_script_cst::DeleteReferenceHit,
        fullmag_script_cst::DeleteImpactPreview,
        fullmag_script_cst::DslSchema,
        fullmag_script_cst::CommandSpec,
        fullmag_script_cst::ParamSpec,
        fullmag_script_cst::AttributeSpec,
        fullmag_script_cst::ParamGroupSpec,
        fullmag_script_cst::EnumSpec,
        fullmag_script_cst::QuantitySchemaEntry,
        crate::types::EngineLogEntry,
        crate::types::CpuTelemetryResponse,
        crate::types::GpuTelemetryDevice,
        crate::types::GpuTelemetryResponse,
        crate::session_persistence::AcceptedRunExportSource,
        crate::session_persistence::SessionExportRequest,
        crate::session_persistence::SessionExportResponse,
        crate::session_persistence::SessionImportInspectRequest,
        crate::session_persistence::SessionImportFromPathInspectRequest,
        crate::session_persistence::SessionImportInspectResponse,
        crate::session_persistence::SessionImportCommitRequest,
        crate::session_persistence::SessionImportFromPathCommitRequest,
        crate::session_persistence::SessionImportCommitResponse,
        crate::session_persistence::CheckpointListResponse,
        crate::session_persistence::CheckpointEntry,
        crate::session_persistence::CheckpointCreateRequest,
        crate::session_persistence::CheckpointCreateResponse,
        crate::session_persistence::CheckpointRestoreRequest,
        crate::session_persistence::CheckpointRestoreResponse,
        crate::session_persistence::FieldStateTargetRef,
        crate::session_persistence::FieldStateExportRequest,
        crate::session_persistence::FieldStateExportResponse,
        crate::session_persistence::FieldStateInspectRequest,
        crate::session_persistence::FieldStateInspectResponse,
        crate::session_persistence::FieldStateImportRequest,
        crate::session_persistence::FieldStateImportResponse,
        crate::session_persistence::RecoveryListResponse,
        crate::session_persistence::RecoveryEntry,
        crate::session_persistence::RecoveryClearResponse,
        fullmag_session::SaveProfile,
        fullmag_session::RestoreClass,
        fullmag_session::CompressionProfile,
        fullmag_session::SessionInspection,
        fullmag_session::CheckpointSummary,
        crate::schemas::hysteresis::HysteresisPointSchema,
        crate::schemas::hysteresis::HysteresisPointsResource,
        crate::schemas::hysteresis::HysteresisBranchSchema,
        crate::schemas::hysteresis::HysteresisBranchesResource,
        crate::schemas::hysteresis::HysteresisAngularFamilyResource,
        crate::schemas::hysteresis::HysteresisAngularFamilySeriesSchema,
        crate::schemas::hysteresis::HysteresisMinorLoopSchema,
        crate::schemas::hysteresis::HysteresisMinorLoopsResource,
        crate::schemas::hysteresis::HysteresisSettleTraceEntrySchema,
        crate::schemas::hysteresis::HysteresisSettleTraceResource,
        crate::schemas::hysteresis::HysteresisSupervisorEventMetricsSchema,
        crate::schemas::hysteresis::HysteresisSupervisorEventSchema,
        crate::schemas::hysteresis::HysteresisSupervisorSummarySchema,
        crate::schemas::hysteresis::HysteresisSupervisorLogResource,
        crate::schemas::hysteresis::HysteresisSupervisorComparisonVariantRequest,
        crate::schemas::hysteresis::HysteresisSupervisorComparisonVariantResponse,
        crate::schemas::hysteresis::HysteresisMetricsSchema,
        crate::schemas::hysteresis::HysteresisMetricsResource,
        crate::schemas::hysteresis::HysteresisMetricStatusSchema,
        crate::schemas::hysteresis::HysteresisLoopClosureSummarySchema,
        crate::schemas::hysteresis::HysteresisSwitchingFieldCandidateSchema,
        crate::schemas::hysteresis::HysteresisConvergenceQualitySummarySchema,
        crate::schemas::hysteresis::HysteresisSaturationProbePointSchema,
        crate::schemas::hysteresis::HysteresisSaturationResultSchema,
        crate::schemas::hysteresis::HysteresisSaturationResource,
        crate::schemas::hysteresis::HysteresisReversalFieldsResource,
        crate::schemas::hysteresis::HysteresisAdaptiveRefinementResource,
        crate::schemas::analysis_extensions::TopologicalChargePlane,
        crate::schemas::analysis_extensions::TopologicalChargeSupportMode,
        crate::schemas::analysis_extensions::TopologicalChargeProfileSamples,
        crate::schemas::analysis_extensions::TopologicalChargeMethod,
        crate::schemas::analysis_extensions::TopologicalChargeStatus,
        crate::schemas::analysis_extensions::TopologicalChargeTrust,
        crate::schemas::analysis_extensions::TopologicalChargeQueryV2,
        crate::schemas::analysis_extensions::TopologicalChargeRequestEcho,
        crate::schemas::analysis_extensions::TopologicalChargeResolvedSupport,
        crate::schemas::analysis_extensions::TopologicalChargeSupportFrame,
        crate::schemas::analysis_extensions::TopologicalChargeLayerSample,
        crate::schemas::analysis_extensions::TopologicalChargeQuality,
        crate::schemas::analysis_extensions::TopologicalChargeProvenance,
        crate::schemas::analysis_extensions::TopologicalChargeMethodDescriptor,
        crate::schemas::analysis_extensions::TopologicalChargeWarning,
        crate::schemas::analysis_extensions::TopologicalChargeResourceV2,
        crate::schemas::analysis_extensions::MfmTipSpecResource,
        crate::schemas::analysis_extensions::MfmAirboxCrossCheckResource,
        crate::schemas::analysis_extensions::MfmLiftScanStatus,
        crate::schemas::analysis_extensions::MfmLiftScanRequest,
        crate::schemas::analysis_extensions::MfmLiftScanResource,
    ))
)]
struct ApiDocPart12;

#[derive(OpenApi)]
#[openapi(components(schemas(
    crate::router_v2::handlers::platform::microlab::pools::RequestedDevice,
    crate::router_v2::handlers::platform::microlab::pools::FailurePolicy,
    crate::router_v2::handlers::platform::microlab::pools::PoolStatus,
    crate::router_v2::handlers::platform::microlab::pools::ShardStatus,
    crate::router_v2::handlers::platform::microlab::pools::PoolInputFile,
    crate::router_v2::handlers::platform::microlab::pools::ShardArtifactCarrySpec,
    crate::router_v2::handlers::platform::microlab::pools::PoolOutputFile,
    crate::router_v2::handlers::platform::microlab::pools::PoolWorkerStatus,
    crate::router_v2::handlers::platform::microlab::pools::PoolShardStatus,
    crate::router_v2::handlers::platform::microlab::pools::MicroLabPoolDetail,
    fullmag_ir::SweepInvalidationScope,
    crate::router_v2::handlers::platform::microlab::study_dag_orchestrator::SweepStatePolicyKind,
    crate::router_v2::handlers::platform::microlab::study_dag_orchestrator::SubmitStudySweepDagRequest,
    crate::router_v2::handlers::platform::microlab::study_dag_orchestrator::FmrFrequencyBandPreview,
    crate::router_v2::handlers::platform::microlab::study_dag_orchestrator::StudySweepDagPlanPreview,
    crate::router_v2::handlers::platform::microlab::study_dag_orchestrator::PilotSizingEstimate,
    crate::router_v2::handlers::platform::microlab::study_dag_orchestrator::StudySweepDagRunResponse,
    crate::router_v2::handlers::platform::microlab::study_dag_orchestrator::RetryStudySweepCasesRequest,
)))]
struct ApiDocStudySweeps;

#[derive(OpenApi)]
#[openapi(
    paths(
        crate::router_v2::handlers::analysis::parametric_cube::get_parametric_cube_manifest,
        crate::router_v2::handlers::analysis::parametric_cube::get_parametric_cube_tensor,
        crate::router_v2::handlers::analysis::parametric_cube::get_parametric_cube_mode_field,
        crate::router_v2::handlers::analysis::parametric_cube::get_saved_run_parametric_cube_manifest,
        crate::router_v2::handlers::analysis::parametric_cube::get_saved_run_parametric_cube_tensor,
        crate::router_v2::handlers::analysis::parametric_cube::get_saved_run_parametric_cube_mode_field,
    ),
    components(schemas(
        fullmag_ir::ModalFieldRetentionKind,
        fullmag_ir::ModalFieldRetentionPolicy,
        fullmag_ir::SwitchingBoundaryMarkerIR,
        fullmag_ir::PlaquetteHolonomyWarningIR,
        crate::router_v2::handlers::analysis::parametric_cube::ParametricCubeAxisSummary,
        crate::router_v2::handlers::analysis::parametric_cube::ParametricCubeNominalMeshSummary,
        crate::router_v2::handlers::analysis::parametric_cube::ParametricCubeCaseExecutionSummary,
        crate::router_v2::handlers::analysis::parametric_cube::ParametricCubeManifestResponse,
        crate::router_v2::handlers::analysis::parametric_cube::ParametricModeFieldKind,
        crate::router_v2::handlers::analysis::parametric_cube::ModeFieldView,
        crate::router_v2::handlers::analysis::parametric_cube::ModeFieldOmittedByRetentionError,
        crate::router_v2::handlers::analysis::parametric_cube::StaleEigenModeMeshError,
        crate::router_v2::handlers::analysis::parametric_cube::ParametricCubeModeFieldConflictError,
    ))
)]
struct ApiDocParametricCube;

#[derive(OpenApi)]
#[openapi(
    paths(
        crate::router_v2::handlers::workspace_items::browse_directory,
        crate::router_v2::handlers::analysis::sessionless_data::get_analysis_sidecar,
        crate::router_v2::handlers::analysis::sessionless_data::put_analysis_sidecar,
        crate::router_v2::handlers::analysis::trajectory_postprocessing::list_postprocessing_trajectories,
        crate::router_v2::handlers::analysis::trajectory_postprocessing::scan_postprocessing_folder,
        crate::router_v2::handlers::analysis::trajectory_postprocessing::get_postprocessing_trajectory_frame,
        crate::router_v2::handlers::analysis::fdm_bloch::submit_fdm_bloch_job,
        crate::router_v2::handlers::analysis::fdm_bloch::get_fdm_bloch_job,
        crate::router_v2::handlers::analysis::fdm_bloch::cancel_fdm_bloch_job,
        crate::router_v2::handlers::analysis::fdm_bloch::get_fdm_bloch_mode,
        crate::router_v2::handlers::analysis::extensions::get_sessionless_mfm_lift_scan,
    ),
    components(schemas(
        crate::schemas::analysis_sessionless::WorkspaceBrowseEntryKind,
        crate::schemas::analysis_sessionless::WorkspaceBrowseEntry,
        crate::schemas::analysis_sessionless::WorkspaceBrowseResponse,
        crate::schemas::analysis_sessionless::AnalysisSidecarSourceEntry,
        crate::schemas::analysis_sessionless::AnalysisSidecarPersistedResultRef,
        crate::schemas::analysis_sessionless::SavedAnalysisRecordDto,
        crate::schemas::analysis_sessionless::AnalysisSidecarDocument,
        crate::schemas::trajectory_postprocessing::TrajectoryFileSummary,
        crate::schemas::trajectory_postprocessing::TrajectoryListResponse,
        crate::schemas::trajectory_postprocessing::TrajectoryFrameRequest,
        crate::schemas::trajectory_postprocessing::TrajectoryFrameResponse,
        crate::schemas::trajectory_postprocessing::TrajectoryFolderScanRequest,
        crate::schemas::trajectory_postprocessing::FolderScanMemberKind,
        crate::schemas::trajectory_postprocessing::FolderScanMember,
        crate::schemas::trajectory_postprocessing::DetectedSweepParameter,
        crate::schemas::trajectory_postprocessing::TrajectoryFolderScanResponse,
        crate::schemas::trajectory_postprocessing::TargetDiscretizationKind,
        crate::schemas::trajectory_postprocessing::AnalysisTargetKind,
        crate::schemas::trajectory_postprocessing::TargetCoordinateFrame,
        crate::schemas::trajectory_postprocessing::TargetWeightRule,
        crate::schemas::trajectory_postprocessing::PhysicalRoiBoxM,
        crate::schemas::trajectory_postprocessing::AnalysisTargetScope,
        crate::schemas::trajectory_postprocessing::TargetCatalogObjectEntry,
        crate::schemas::trajectory_postprocessing::TargetCatalogRegionEntry,
        crate::schemas::trajectory_postprocessing::TargetCatalogMethodSupport,
        crate::schemas::trajectory_postprocessing::TrajectoryTargetCatalog,
        crate::schemas::trajectory_postprocessing::SimulationExecutionProvenance,
        crate::schemas::trajectory_postprocessing::ResolvedTargetScopeSummary,
        crate::schemas::fdm_bloch::FdmBlochRequest,
        crate::schemas::fdm_bloch::FdmBlochRoute,
        crate::schemas::fdm_bloch::FdmBlochJob,
        crate::schemas::fdm_bloch::FdmBlochState,
        crate::schemas::fdm_bloch::FdmBlochResult,
        crate::schemas::fdm_bloch::FdmBlochSample,
        crate::schemas::fdm_bloch::FdmBlochMode,
    ))
)]
struct ApiDocSessionlessAnalysis;

#[derive(OpenApi)]
#[openapi(
    paths(
        crate::router_v2::handlers::analysis::magnetic_textures::get_live_textures_analysis,
        crate::router_v2::handlers::analysis::magnetic_textures::create_live_texture_subscription,
        crate::router_v2::handlers::analysis::magnetic_textures::delete_live_texture_subscription,
        crate::router_v2::handlers::analysis::magnetic_textures::get_live_texture_frame,
        crate::router_v2::handlers::analysis::magnetic_textures::submit_texture_analysis_job,
        crate::router_v2::handlers::analysis::magnetic_textures::get_texture_analysis_job,
        crate::router_v2::handlers::analysis::magnetic_textures::cancel_texture_analysis_job,
        crate::router_v2::handlers::analysis::magnetic_textures::get_texture_analysis_result,
        crate::router_v2::handlers::analysis::magnetic_textures::get_texture_analysis_result_tracks,
        crate::router_v2::handlers::analysis::magnetic_textures::get_texture_analysis_result_events,
        crate::router_v2::handlers::analysis::magnetic_textures::get_texture_analysis_result_block,
        crate::router_v2::handlers::analysis::magnetic_textures::export_topological_pptx_report,
        crate::router_v2::handlers::analysis::magnetic_textures::download_topological_pptx_report,
    ),
    components(schemas(
        crate::schemas::magnetic_textures::TextureSupportPlaneV2,
        crate::schemas::magnetic_textures::TextureSliceModeV2,
        crate::schemas::magnetic_textures::TextureStoragePolicyV2,
        crate::schemas::magnetic_textures::TextureFamilyV2,
        crate::schemas::magnetic_textures::TextureAnalysisDeviceV2,
        crate::schemas::magnetic_textures::PhasorConventionV2,
        crate::schemas::magnetic_textures::TextureRoiBoundsV2,
        crate::schemas::magnetic_textures::TextureSupportRequestV2,
        crate::schemas::magnetic_textures::TextureSupportSummaryV2,
        crate::schemas::magnetic_textures::TextureExecutionLaneProvenanceV2,
        crate::schemas::magnetic_textures::TextureExecutionProvenanceV2,
        crate::schemas::magnetic_textures::LiveTextureCapabilitiesV2,
        crate::schemas::magnetic_textures::LiveTextureMonitorStatusV2,
        crate::schemas::magnetic_textures::LiveTextureMonitorSummaryV2,
        crate::schemas::magnetic_textures::CreateTextureSubscriptionRequestV2,
        crate::schemas::magnetic_textures::LiveTextureSubscriptionResourceV2,
        crate::schemas::magnetic_textures::DeleteTextureSubscriptionResponseV2,
        crate::schemas::magnetic_textures::LiveTexturesAnalysisResourceV2,
        crate::schemas::magnetic_textures::TextureDetectionSummaryV2,
        crate::schemas::magnetic_textures::TextureTrackSampleSummaryV2,
        crate::schemas::magnetic_textures::TextureTrackSummaryV2,
        crate::schemas::magnetic_textures::TextureEventSummaryV2,
        crate::schemas::magnetic_textures::LiveTextureFrameResourceV2,
        crate::schemas::magnetic_textures::TextureJobOperationV2,
        crate::schemas::magnetic_textures::TextureStudyResultIdentityV2,
        crate::schemas::magnetic_textures::TextureJobSourceSpecV2,
        crate::schemas::magnetic_textures::CreateTextureAnalysisJobRequestV2,
        crate::schemas::magnetic_textures::TextureJobStatusV2,
        crate::schemas::magnetic_textures::TextureAnalysisJobResourceV2,
        crate::schemas::magnetic_textures::TextureSourceSummaryV2,
        crate::schemas::magnetic_textures::TextureGapRecordV2,
        crate::schemas::magnetic_textures::TextureResultCompletenessV2,
        crate::schemas::magnetic_textures::TextureBinaryBlockDescriptorV2,
        crate::schemas::magnetic_textures::TopologicalEquilibriumInvariantsV2,
        crate::schemas::magnetic_textures::AzimuthalHarmonicWeightV2,
        crate::schemas::magnetic_textures::TopologicalModeEntryV2,
        crate::schemas::magnetic_textures::GyroscopicDoubletEntryV2,
        crate::schemas::magnetic_textures::CircularDichroismSummaryV2,
        crate::schemas::magnetic_textures::TopologicalModeClassificationResourceV2,
        crate::schemas::magnetic_textures::ThieleTrajectoryFitResourceV2,
        crate::schemas::magnetic_textures::ThreeMagnonChannelCandidateV2,
        crate::schemas::magnetic_textures::ThreeMagnonBicoherenceResourceV2,
        crate::schemas::magnetic_textures::TextureAnalysisResultManifestV2,
        crate::schemas::magnetic_textures::TextureTracksQueryV2,
        crate::schemas::magnetic_textures::TextureTracksPageResourceV2,
        crate::schemas::magnetic_textures::TextureEventsQueryV2,
        crate::schemas::magnetic_textures::TextureEventsPageResourceV2,
        crate::schemas::magnetic_textures::PptxReportThemeV2,
        crate::schemas::magnetic_textures::PptxUiCaptureAttachmentV2,
        crate::schemas::magnetic_textures::TopologicalPptxExportRequestV2,
        crate::schemas::magnetic_textures::TopologicalPptxProvenanceBindingV2,
        crate::schemas::magnetic_textures::PlotProvenanceSummaryV2,
        crate::schemas::magnetic_textures::TopologicalPptxExportReceiptV2,
    ))
)]
struct ApiDocMagneticTextures;

#[derive(OpenApi)]
#[openapi(
    paths(
        crate::router_v2::handlers::analytical_models::list_analytical_models,
        crate::router_v2::handlers::analytical_models::create_analytical_model,
        crate::router_v2::handlers::analytical_models::update_analytical_model,
        crate::router_v2::handlers::analytical_models::delete_analytical_model,
        crate::router_v2::handlers::analytical_models::inspect_saved_analytical_model_record,
        crate::router_v2::handlers::analytical_models::evaluate_analytical_model,
        crate::router_v2::handlers::analytical_models::fit_analytical_model,
        crate::router_v2::handlers::analytical_models::validate_analytical_model,
    ),
    components(schemas(
        crate::router_v2::handlers::analytical_models::AnalyticalModelLibraryResource,
        crate::router_v2::handlers::analytical_models::UserAnalyticalModelLibraryEntry,
        crate::router_v2::handlers::analytical_models::AnalyticalModelLibraryUpdateRequest,
        crate::router_v2::handlers::analytical_models::AnalyticalModelLibraryDeleteRequest,
        crate::router_v2::handlers::analytical_models::AnalyticalModelLibraryDeleteResource,
        fullmag_workspace::analytical_model_catalog::UserAnalyticalModelEntry,
        fullmag_workspace::analytical_model_catalog::UserAnalyticalModelWriteRequest,
        fullmag_workspace::analytical_model_catalog::UserAnalyticalModelMutationResource,
        fullmag_analytical_models::AnalyticalModelCategory,
        fullmag_analytical_models::AnalyticalModelManifest,
        fullmag_analytical_models::AnalyticalQuantityDescriptor,
        fullmag_analytical_models::AnalyticalQuantityKind,
        fullmag_analytical_models::ApplicabilityStatus,
        fullmag_analytical_models::AxisSamplingSpec,
        fullmag_analytical_models::EquationDoc,
        fullmag_analytical_models::EvaluateRequest,
        fullmag_analytical_models::EvaluateResult,
        fullmag_analytical_models::EvaluatedBranch,
        fullmag_analytical_models::EvaluatedGrid2D,
        fullmag_analytical_models::EvaluatedQuantityPayload,
        fullmag_analytical_models::FitParameterSpec,
        fullmag_analytical_models::FitRequest,
        fullmag_analytical_models::FitResult,
        fullmag_analytical_models::ForbiddenCompositionRule,
        fullmag_analytical_models::ImplementationValidationStatus,
        fullmag_analytical_models::ModelCapabilities,
        fullmag_analytical_models::ModelDocumentation,
        fullmag_analytical_models::ModelExtensionDescriptor,
        fullmag_analytical_models::ModelFormulationDescriptor,
        fullmag_analytical_models::ParameterDescriptor,
        fullmag_analytical_models::PresetReferencePoint,
        fullmag_analytical_models::PublicationCitation,
        fullmag_analytical_models::PublicationPreset,
        fullmag_analytical_models::SamplingSpec,
        fullmag_analytical_models::SavedModelCompatibilityReport,
        fullmag_analytical_models::SavedModelCompatibilityStatus,
        fullmag_analytical_models::SavedModelRecordInput,
        fullmag_analytical_models::ScientificModelProvenance,
        fullmag_analytical_models::SimulationApplicabilityReport,
        fullmag_analytical_models::SimulationContextMetadata,
        fullmag_analytical_models::ValidateRequest,
        fullmag_analytical_models::ValidateResult,
    ))
)]
struct ApiDocAnalyticalModels;

pub fn openapi_json() -> Value {
    std::thread::Builder::new()
        .name("fullmag-openapi-schema".to_string())
        .stack_size(32 * 1024 * 1024)
        .spawn(openapi_json_on_large_stack)
        .expect("OpenAPI schema thread should start")
        .join()
        .expect("OpenAPI schema thread should finish")
}

fn openapi_json_on_large_stack() -> Value {
    let mut doc = serde_json::to_value(ApiDoc::openapi()).expect("OpenAPI v2 should serialize");
    add_platform_document_paths(&mut doc);
    add_session_collection_paths(&mut doc);
    if let Some(paths) = doc["paths"].as_object_mut() {
        for action in ["inspect", "run"] {
            let session_path = format!("/v2/sessions/current/analysis/postprocessing/trajectories/{action}");
            if let Some(mut operation) = paths.get(&session_path).cloned() {
                operation["post"]["operationId"] =
                    json!(format!("{action}_sessionless_postprocessing_trajectory"));
                paths.insert(format!("/v2/analysis/postprocessing/trajectories/{action}"), operation);
            }
        }
        if let Some(mut operation) = paths
            .get("/v2/sessions/current/analysis/postprocessing/trajectories/list")
            .cloned()
        {
            operation["get"]["operationId"] =
                json!("list_sessionless_postprocessing_trajectories");
            paths.insert(
                "/v2/analysis/postprocessing/trajectories/list".to_string(),
                operation,
            );
        }
        for (action, session_op_id) in [
            ("scan-folder", "scan_session_postprocessing_folder"),
            ("frame", "get_session_postprocessing_trajectory_frame"),
        ] {
            let sessionless_path =
                format!("/v2/analysis/postprocessing/trajectories/{action}");
            if let Some(mut operation) = paths.get(&sessionless_path).cloned() {
                operation["post"]["operationId"] = json!(session_op_id);
                paths.insert(
                    format!("/v2/sessions/current/analysis/postprocessing/trajectories/{action}"),
                    operation,
                );
            }
        }
    }
    add_session_scope_header_parameter(&mut doc);
    add_empty_texture_scope_header_parameter(&mut doc);
    add_explicit_session_id_paths(&mut doc);
    add_bearer_security_scheme(&mut doc);
    let build_identity = fullmag_build_info::identity();
    doc["x-fullmag-build-identity"] = json!({
        "built_at_utc": build_identity.built_at_utc,
        "git_commit": build_identity.git_commit,
        "worktree_state": build_identity.worktree_state,
        "source_snapshot_sha256": build_identity.source_snapshot_sha256,
    });
    doc["x-fullmag-study-primitive-stage-kinds"] =
        serde_json::to_value(fullmag_authoring::StudyPrimitiveStageKind::ALL)
            .expect("study primitive stage catalog should serialize");
    doc["components"]["schemas"]["ThermalNoiseResource"]["properties"]["temperature"]
        ["exclusiveMinimum"] = json!(0.0);
    doc["components"]["schemas"]["ThermalNoiseResource"]["properties"]["seed"]
        ["pattern"] = json!("^[1-9][0-9]{0,19}$");
    // Keep extensible study metadata while exposing the lossless thermal, LLB dynamics, and thermodynamics contracts.
    doc["components"]["schemas"]["SceneResource"]["properties"]["study"]
        ["properties"]["thermal_noise"] = json!({
            "anyOf": [
                {"$ref": "#/components/schemas/ThermalNoiseResource"},
                {"type": "null"}
            ]
        });
    doc["components"]["schemas"]["SceneResource"]["properties"]["study"]
        ["properties"]["dynamics"] = json!({
            "anyOf": [
                {"$ref": "#/components/schemas/StudyDynamicsResource"},
                {"type": "null"}
            ]
        });
    doc["components"]["schemas"]["SceneResource"]["properties"]["study"]
        ["properties"]["thermodynamics"] = json!({
            "anyOf": [
                {"$ref": "#/components/schemas/StudyThermodynamicsResource"},
                {"type": "null"}
            ]
        });
    normalize_operation_ids(&mut doc);
    doc
}

fn add_bearer_security_scheme(doc: &mut Value) {
    if let Some(components) = doc.get_mut("components").and_then(Value::as_object_mut) {
        let schemes = components
            .entry("securitySchemes")
            .or_insert_with(|| json!({}));
        if let Some(schemes_obj) = schemes.as_object_mut() {
            schemes_obj.insert(
                "bearerAuth".to_string(),
                json!({
                    "type": "http",
                    "scheme": "bearer",
                    "description": "Optional Bearer token required when FULLMAG_API_AUTH_TOKEN is configured"
                }),
            );
        }
    }
    doc["security"] = json!([{}, {"bearerAuth": []}]);
    if let Some(paths) = doc.get_mut("paths").and_then(Value::as_object_mut) {
        for (path, path_item) in paths.iter_mut() {
            if path == "/healthz" {
                continue;
            }
            let Some(item_obj) = path_item.as_object_mut() else {
                continue;
            };
            for method in ["get", "post", "put", "patch", "delete", "head"] {
                let Some(operation) = item_obj.get_mut(method).and_then(Value::as_object_mut) else {
                    continue;
                };
                let responses = operation
                    .entry("responses")
                    .or_insert_with(|| json!({}));
                if let Some(responses_obj) = responses.as_object_mut() {
                    let resp_401 = responses_obj.entry("401".to_string()).or_insert_with(|| {
                        json!({
                            "description": "Unauthorized — missing or invalid Bearer token when FULLMAG_API_AUTH_TOKEN is configured",
                            "headers": {
                                "WWW-Authenticate": {
                                    "description": "Authentication challenge scheme",
                                    "schema": {
                                        "type": "string",
                                        "example": "Bearer"
                                    }
                                }
                            },
                            "content": {
                                "application/json": {
                                    "schema": {
                                        "$ref": "#/components/schemas/ApiErrorResponse"
                                    }
                                }
                            }
                        })
                    });
                    if let Some(resp_obj) = resp_401.as_object_mut() {
                        let headers = resp_obj
                            .entry("headers")
                            .or_insert_with(|| json!({}));
                        if let Some(headers_obj) = headers.as_object_mut() {
                            headers_obj
                                .entry("WWW-Authenticate".to_string())
                                .or_insert_with(|| {
                                    json!({
                                        "description": "Authentication challenge scheme",
                                        "schema": {
                                            "type": "string",
                                            "example": "Bearer"
                                        }
                                    })
                                });
                        }
                        resp_obj.entry("content").or_insert_with(|| {
                            json!({
                                "application/json": {
                                    "schema": {
                                        "$ref": "#/components/schemas/ApiErrorResponse"
                                    }
                                }
                            })
                        });
                    }
                }
            }
        }
    }
}

fn add_platform_document_paths(doc: &mut Value) {
    doc["components"]["schemas"]["MicroLabRemoteEngineReadPolicy"] =
        serde_json::from_str(include_str!(
            "router_v2/handlers/platform/microlab.remote_engine_read_policy.schema.json"
        ))
        .expect("MicroLab engine state policy must be valid OpenAPI JSON");
    let Some(paths) = doc.get_mut("paths").and_then(Value::as_object_mut) else {
        return;
    };
    paths.insert(
        "/v2/".to_string(),
        json!({
            "get": {
                "tags": ["platform"],
                "operationId": "platform_get_v2_index",
                "responses": {"200": {"description": "V2 API discovery index"}}
            }
        }),
    );
    paths.insert(
        "/v2/platform/microlab/session".to_string(),
        serde_json::from_str(include_str!(
            "router_v2/handlers/platform/microlab.openapi.json"
        ))
        .expect("MicroLab session path must be valid OpenAPI JSON"),
    );
    paths.insert(
        "/v2/platform/microlab/device".to_string(),
        serde_json::from_str(include_str!(
            "router_v2/handlers/platform/microlab.device.openapi.json"
        ))
        .expect("MicroLab device path must be valid OpenAPI JSON"),
    );
    paths.insert(
        "/v2/platform/microlab/workspace".to_string(),
        serde_json::from_str(include_str!(
            "router_v2/handlers/platform/microlab.workspace.openapi.json"
        ))
        .expect("MicroLab workspace path must be valid OpenAPI JSON"),
    );
    paths.insert(
        "/v2/platform/microlab/queue".to_string(),
        serde_json::from_str(include_str!(
            "router_v2/handlers/platform/microlab.queue.openapi.json"
        ))
        .expect("MicroLab queue path must be valid OpenAPI JSON"),
    );
    paths.insert(
        "/v2/platform/microlab/chunk".to_string(),
        serde_json::from_str(include_str!(
            "router_v2/handlers/platform/microlab.chunk.openapi.json"
        ))
        .expect("MicroLab chunk path must be valid OpenAPI JSON"),
    );
    paths.insert(
        "/v2/platform/microlab/pools".to_string(),
        serde_json::from_str(include_str!(
            "router_v2/handlers/platform/microlab.pools.openapi.json"
        ))
        .expect("MicroLab pools path must be valid OpenAPI JSON"),
    );
    paths.insert(
        "/v2/platform/microlab/pools/{pool_id}".to_string(),
        serde_json::from_str(include_str!(
            "router_v2/handlers/platform/microlab.pool_detail.openapi.json"
        ))
        .expect("MicroLab pool detail path must be valid OpenAPI JSON"),
    );
    paths.insert(
        "/v2/platform/microlab/pools/{pool_id}/control".to_string(),
        serde_json::from_str(include_str!(
            "router_v2/handlers/platform/microlab.pool_control.openapi.json"
        ))
        .expect("MicroLab pool control path must be valid OpenAPI JSON"),
    );
    insert_microlab_remote_engine_paths(paths);
    insert_microlab_study_sweep_paths(paths);
    paths.insert(
        "/v2/platform/openapi.json".to_string(),
        json!({
            "get": {
                "tags": ["platform"],
                "operationId": "platform_get_openapi_json",
                "responses": {"200": {"description": "OpenAPI v2 document"}}
            }
        }),
    );
}

#[inline(never)]
fn insert_microlab_remote_engine_paths(paths: &mut serde_json::Map<String, Value>) {
    for (route, raw_json) in [
        (
            "/v2/platform/microlab/remote-engine/catalog",
            include_str!("router_v2/handlers/platform/microlab.remote_engine_catalog.openapi.json"),
        ),
        (
            "/v2/platform/microlab/remote-engine/state",
            include_str!("router_v2/handlers/platform/microlab.remote_engine_state.openapi.json"),
        ),
        (
            "/v2/platform/microlab/remote-engine/policy",
            include_str!("router_v2/handlers/platform/microlab.remote_engine_policy.openapi.json"),
        ),
        (
            "/v2/platform/microlab/remote-engine/reservations",
            include_str!(
                "router_v2/handlers/platform/microlab.remote_engine_reservations.openapi.json"
            ),
        ),
        (
            "/v2/platform/microlab/remote-engine/reservations/{reservation_id}/control",
            include_str!(
                "router_v2/handlers/platform/microlab.remote_engine_reservation_control.openapi.json"
            ),
        ),
        (
            "/v2/platform/microlab/remote-engine/plan",
            include_str!("router_v2/handlers/platform/microlab.remote_engine_plan.openapi.json"),
        ),
        (
            "/v2/platform/microlab/remote-engine/runs",
            include_str!("router_v2/handlers/platform/microlab.remote_engine_runs.openapi.json"),
        ),
        (
            "/v2/platform/microlab/remote-engine/runs/{run_id}",
            include_str!(
                "router_v2/handlers/platform/microlab.remote_engine_run_detail.openapi.json"
            ),
        ),
        (
            "/v2/platform/microlab/remote-engine/runs/{run_id}/control",
            include_str!(
                "router_v2/handlers/platform/microlab.remote_engine_run_control.openapi.json"
            ),
        ),
    ] {
        paths.insert(
            route.to_string(),
            serde_json::from_str(raw_json)
                .expect("MicroLab remote engine path must be valid OpenAPI JSON"),
        );
    }
}

#[inline(never)]
fn insert_microlab_study_sweep_paths(paths: &mut serde_json::Map<String, Value>) {
    for (route, raw_json) in [
        (
            "/v2/platform/microlab/study-sweeps/plan",
            include_str!("router_v2/handlers/platform/microlab.study_sweeps_plan.openapi.json"),
        ),
        (
            "/v2/platform/microlab/study-sweeps/runs",
            include_str!("router_v2/handlers/platform/microlab.study_sweeps_runs.openapi.json"),
        ),
        (
            "/v2/platform/microlab/study-sweeps/runs/{pool_id}",
            include_str!(
                "router_v2/handlers/platform/microlab.study_sweeps_run_detail.openapi.json"
            ),
        ),
        (
            "/v2/platform/microlab/study-sweeps/runs/{pool_id}/fmr-map",
            include_str!("router_v2/handlers/platform/microlab.study_sweeps_fmr_map.openapi.json"),
        ),
        (
            "/v2/platform/microlab/study-sweeps/runs/{pool_id}/retry",
            include_str!(
                "router_v2/handlers/platform/microlab.study_sweeps_run_retry.openapi.json"
            ),
        ),
        (
            "/v2/platform/microlab/study-sweeps/runs/{pool_id}/cancel",
            include_str!(
                "router_v2/handlers/platform/microlab.study_sweeps_run_cancel.openapi.json"
            ),
        ),
    ] {
        paths.insert(
            route.to_string(),
            serde_json::from_str(raw_json)
                .expect("MicroLab study sweep path must be valid OpenAPI JSON"),
        );
    }
}

fn add_session_collection_paths(doc: &mut Value) {
    let Some(paths) = doc.get_mut("paths").and_then(Value::as_object_mut) else {
        return;
    };
    paths.insert(
        "/v2/sessions".to_string(),
        json!({
            "get": {
                "tags": ["sessions"],
                "operationId": "sessions_list_sessions",
                "responses": {
                    "200": {
                        "description": "Available sessions",
                        "content": {
                            "application/json": {
                                "schema": {"$ref": "#/components/schemas/SessionListResource"}
                            }
                        }
                    }
                }
            },
            "post": {
                "tags": ["sessions"],
                "operationId": "sessions_create_session",
                "requestBody": {
                    "required": true,
                    "content": {
                        "application/json": {
                            "schema": {"$ref": "#/components/schemas/CreateSessionRequest"}
                        }
                    }
                },
                "responses": {
                    "201": {
                        "description": "Scratch session created",
                        "content": {
                            "application/json": {
                                "schema": {"$ref": "#/components/schemas/CreateSessionResponse"}
                            }
                        }
                    },
                    "400": {"description": "Invalid scratch session request"},
                    "409": {"description": "An active local session already exists"}
                }
            }
        }),
    );
    paths.insert(
        "/v2/sessions/current".to_string(),
        json!({
            "get": {
                "tags": ["sessions"],
                "operationId": "sessions_get_current_session",
                "responses": {"200": {"description": "Current session summary"}}
            },
            "patch": {
                "tags": ["sessions"],
                "operationId": "sessions_patch_current_session",
                "responses": {
                    "200": {"description": "Current session summary"},
                    "400": {"description": "Session mutation is not yet supported"}
                }
            }
        }),
    );
}

fn add_session_scope_header_parameter(doc: &mut Value) {
    let parameter = json!({
        "name": "x-fullmag-session-scope",
        "in": "header",
        "required": false,
        "description": "Optional current-session identity in canonical form `session=<encodeURIComponent(session_id)>&epoch=<encodeURIComponent(session_epoch)>&request_scope_epoch=<encodeURIComponent(request_scope_epoch)>`. Bootstrap, legacy, and input-only inspection requests may omit it; context-bound current-session handlers reject a stale value with 409.",
        "schema": {
            "type": "string",
            "minLength": 1,
            "pattern": "^session=[^&]+&epoch=[^&]+&request_scope_epoch=[^&]+$"
        }
    });

    if let Some(parameters) = doc
        .get_mut("components")
        .and_then(Value::as_object_mut)
        .map(|components| {
            components
                .entry("parameters".to_string())
                .or_insert_with(|| json!({}))
        })
        .and_then(Value::as_object_mut)
    {
        parameters.insert("FullmagSessionScope".to_string(), parameter);
    } else {
        return;
    }

    let Some(paths) = doc.get_mut("paths").and_then(Value::as_object_mut) else {
        return;
    };
    for (path, path_item) in paths {
        if !path.starts_with("/v2/sessions/current") {
            continue;
        }
        let Some(path_item) = path_item.as_object_mut() else {
            continue;
        };
        for method in ["get", "post", "put", "patch", "delete"] {
            if !session_scope_header_applies(path, method) {
                continue;
            }
            let Some(operation) = path_item.get_mut(method).and_then(Value::as_object_mut) else {
                continue;
            };
            let parameters = operation
                .entry("parameters".to_string())
                .or_insert_with(|| json!([]));
            let Some(parameters) = parameters.as_array_mut() else {
                continue;
            };
            if !parameters
                .iter()
                .any(|candidate| candidate["$ref"] == "#/components/parameters/FullmagSessionScope")
            {
                parameters.push(json!({
                    "$ref": "#/components/parameters/FullmagSessionScope"
                }));
            }
        }
    }
}

fn add_empty_texture_scope_header_parameter(doc: &mut Value) {
    doc["components"]["parameters"]["FullmagEmptyTextureScope"] = json!({
        "name": "x-fullmag-empty-texture-scope",
        "in": "header",
        "required": false,
        "description": "Opaque empty workspace incarnation from the session collection. Applies only to portable texture analysis and PPTX resources. Mutually exclusive with x-fullmag-session-scope.",
        "schema": {"type": "string", "minLength": 1, "maxLength": 160}
    });
    let Some(paths) = doc.get_mut("paths").and_then(Value::as_object_mut) else { return };
    for (path, item) in paths {
        if !(path == "/v2/analysis/textures" || path.starts_with("/v2/analysis/textures/")
            || path == "/v2/analysis/reports/pptx" || path.starts_with("/v2/analysis/reports/pptx/")) {
            continue;
        }
        for method in ["get", "post", "put", "patch", "delete"] {
            if let Some(operation) = item.get_mut(method).and_then(Value::as_object_mut) {
                let parameters = operation.entry("parameters".to_string()).or_insert_with(|| json!([]));
                if let Some(parameters) = parameters.as_array_mut() {
                    parameters.push(json!({"$ref": "#/components/parameters/FullmagEmptyTextureScope"}));
                }
            }
        }
    }
}

fn session_scope_header_applies(path: &str, method: &str) -> bool {
    if path == "/v2/sessions/current/events/ws"
        || path == "/v2/sessions/current/diagnostics/cpu"
        || path == "/v2/sessions/current/diagnostics/gpu"
    {
        return false;
    }

    // The metadata PATCH is an explicitly unsupported no-op and has no
    // current-session handler contract to protect.
    !(path == "/v2/sessions/current" && method == "patch")
}

fn add_explicit_session_id_paths(doc: &mut Value) {
    let Some(paths) = doc.get_mut("paths").and_then(Value::as_object_mut) else {
        return;
    };

    let session_id_param = json!({
        "name": "session_id",
        "in": "path",
        "required": true,
        "description": "Live session identifier",
        "schema": { "type": "string" }
    });

    let mut cloned_entries: Vec<(String, Value)> = Vec::new();
    for (path, path_item) in paths.iter() {
        let Some(rest) = path.strip_prefix("/v2/sessions/current") else {
            continue;
        };
        if !rest.is_empty() && !rest.starts_with('/') {
            continue;
        }
        let explicit_path = format!("/v2/sessions/{{session_id}}{rest}");
        let mut cloned_item = path_item.clone();
        if let Some(item_obj) = cloned_item.as_object_mut() {
            for method in ["get", "post", "put", "patch", "delete"] {
                let Some(operation) = item_obj.get_mut(method).and_then(Value::as_object_mut)
                else {
                    continue;
                };
                let params = operation
                    .entry("parameters".to_string())
                    .or_insert_with(|| Value::Array(Vec::new()));
                if let Some(array) = params.as_array_mut() {
                    let already_present = array.iter().any(|param| {
                        param.get("name").and_then(Value::as_str) == Some("session_id")
                            && param.get("in").and_then(Value::as_str) == Some("path")
                    });
                    if !already_present {
                        array.insert(0, session_id_param.clone());
                    }
                }
            }
        }
        cloned_entries.push((explicit_path, cloned_item));
    }

    for (explicit_path, cloned_item) in cloned_entries {
        paths.insert(explicit_path, cloned_item);
    }

    // Ensure `DELETE /v2/sessions/{session_id}` is documented on the explicit session root.
    let session_root = paths
        .entry("/v2/sessions/{session_id}".to_string())
        .or_insert_with(|| json!({}));
    if let Some(item_obj) = session_root.as_object_mut() {
        item_obj.insert(
            "delete".to_string(),
            json!({
                "tags": ["sessions"],
                "operationId": "sessions_delete_sessions_session_id",
                "parameters": [
                    session_id_param,
                    {
                        "name": "purge_files",
                        "in": "query",
                        "required": false,
                        "description": "When true, also removes this session's dedicated <session_dir> under session_files_root.",
                        "schema": { "type": "boolean" }
                    },
                    { "$ref": "#/components/parameters/FullmagSessionScope" }
                ],
                "responses": {
                    "204": { "description": "Live session closed and removed" },
                    "404": { "description": "Live session not found" },
                    "409": { "description": "Stale session scope or session replaced" }
                }
            }),
        );
    }
}

fn normalize_operation_ids(doc: &mut Value) {
    let Some(paths) = doc.get_mut("paths").and_then(Value::as_object_mut) else {
        return;
    };
    for (path, path_item) in paths {
        let Some(path_item) = path_item.as_object_mut() else {
            continue;
        };
        for method in ["get", "post", "put", "patch", "delete"] {
            let Some(operation) = path_item.get_mut(method).and_then(Value::as_object_mut) else {
                continue;
            };
            let tag = operation
                .get("tags")
                .and_then(Value::as_array)
                .and_then(|tags| tags.first())
                .and_then(Value::as_str)
                .unwrap_or("v2");
            operation.insert(
                "operationId".to_string(),
                Value::String(format!(
                    "{}_{}_{}",
                    sanitize_operation_token(tag),
                    method,
                    sanitize_operation_token(path.trim_start_matches("/v2/"))
                )),
            );
        }
    }
}

fn sanitize_operation_token(value: &str) -> String {
    let mut out = String::new();
    let mut previous_was_separator = false;
    for ch in value.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            previous_was_separator = false;
        } else if !previous_was_separator {
            out.push('_');
            previous_was_separator = true;
        }
    }
    out.trim_matches('_').to_string()
}

#[cfg(test)]
mod tests {
    use super::openapi_json;

    #[test]
    fn router_v2_microlab_session_separates_login_from_handle_based_requests() {
        let doc = openapi_json();
        let path = &doc["paths"]["/v2/platform/microlab/session"];
        let json = "application/json";
        assert_eq!(
            path["post"]["requestBody"]["content"][json]["schema"]["oneOf"][0]["properties"]["cli_token"]
                ["writeOnly"],
            true
        );
        for method in ["get", "delete"] {
            assert_eq!(path[method]["parameters"][0]["in"], "header");
            assert_eq!(
                path[method]["parameters"][0]["name"],
                "x-fullmag-microlab-session"
            );
            assert!(path[method].get("requestBody").is_none());
        }
        for method in ["post", "get", "delete"] {
            let properties =
                &path[method]["responses"]["200"]["content"][json]["schema"]["properties"];
            assert!(properties.get("cli_token").is_none());
            assert!(properties.get("access_token").is_none());
            assert_eq!(properties.get("session_handle").is_some(), method == "post");
        }
    }

    #[test]
    fn router_v2_microlab_workspace_is_read_only_and_requires_a_login_handle() {
        let doc = openapi_json();
        let path = &doc["paths"]["/v2/platform/microlab/workspace"];
        assert_eq!(path.as_object().unwrap().len(), 1);
        let operation = &path["get"];
        let header = &operation["parameters"][0];
        assert_eq!(header["name"], "x-fullmag-microlab-session");
        assert_eq!(header["in"], "header");
        assert_eq!(header["required"], true);
        let output = &operation["responses"]["200"]["content"]["application/json"]["schema"];
        assert_eq!(output["properties"]["sessions"]["type"], "array");
        assert_eq!(output["properties"]["tasks"]["type"], "array");
        assert_eq!(output["properties"]["tasks_available"]["type"], "boolean");
        assert_eq!(output["properties"]["history_sessions"]["type"], "array");
        assert_eq!(output["properties"]["history_tasks"]["type"], "array");
        assert_eq!(output["properties"]["fetched_at_ms"]["type"], "integer");
        for list in ["sessions", "tasks", "history_sessions", "history_tasks"] {
            let item = &output["properties"][list]["items"]["properties"];
            for key in [
                "cli_token",
                "access_token",
                "session_handle",
                "script",
                "tunnels",
            ] {
                assert!(item.get(key).is_none());
            }
        }
    }

    #[test]
    fn router_v2_microlab_device_and_pools_document_contracts_without_secrets() {
        let doc = openapi_json();
        let json = "application/json";

        let device_props =
            &doc["paths"]["/v2/platform/microlab/device"]["get"]["responses"]["200"]["content"][json]
                ["schema"]["properties"];
        assert_eq!(device_props["available"]["type"], "boolean");
        assert_eq!(device_props["host_token_saved"]["type"], "boolean");
        assert_eq!(device_props["can_resume"]["type"], "boolean");
        assert!(device_props.get("cli_token").is_none());

        for (path, method) in [
            ("/v2/platform/microlab/pools", "get"),
            ("/v2/platform/microlab/pools", "post"),
            ("/v2/platform/microlab/pools/{pool_id}", "get"),
            ("/v2/platform/microlab/pools/{pool_id}/control", "post"),
        ] {
            let op = &doc["paths"][path][method];
            assert_eq!(op["parameters"][0]["name"], "x-fullmag-microlab-session");
            assert_eq!(op["parameters"][0]["in"], "header");
            assert_eq!(op["parameters"][0]["required"], true);
        }
    }

    #[test]
    fn openapi_exposes_the_serving_binary_build_identity() {
        let document = openapi_json();
        let identity = fullmag_build_info::identity();

        assert_eq!(
            document["x-fullmag-build-identity"],
            serde_json::json!({
                "built_at_utc": identity.built_at_utc,
                "git_commit": identity.git_commit,
                "worktree_state": identity.worktree_state,
                "source_snapshot_sha256": identity.source_snapshot_sha256,
            })
        );
    }

    #[test]
    fn openapi_declares_complete_study_primitive_stage_catalog() {
        let document = openapi_json();

        assert_eq!(
            document["x-fullmag-study-primitive-stage-kinds"],
            serde_json::json!([
                "relax",
                "run",
                "eigenmodes",
                "nonlinear_dispersion",
                "floquet_stability",
                "dispersive_nep",
                "frequency_response",
                "hysteresis",
                "iv_sweep",
                "bias_current_sweep",
                "rf_frequency_sweep",
                "antenna_field_solve",
                "change_device",
                "add_field_drive",
                "add_mask_field_drive",
                "update_mask_field_drive",
                "remove_field_drive",
                "table_autosave",
                "autosave",
                "fft_response",
                "set_field",
                "set_current",
                "set_transport_current",
                "set_spin_torque_enabled",
                "save_state",
                "load_state",
                "export"
            ])
        );
    }

    #[test]
    fn openapi_exposes_interactive_study_commands_and_exact_result_reads() {
        let document = openapi_json();
        let schemas = &document["components"]["schemas"];
        let preconditions = &schemas["RuntimeCommandPrecondition"];
        for field in ["scene_revision", "mesh_revision", "domain_generation_id", "current_run"] {
            assert!(
                preconditions["properties"].get(field).is_some(),
                "RuntimeCommandPrecondition.{field} must be exported"
            );
            assert!(
                !preconditions["required"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|required| required == field),
                "Legacy clients must be able to omit {field}"
            );
        }
        assert!(schemas["RuntimeCommandIntent"]["properties"].get("initial_state").is_some());
        assert!(
            schemas["RuntimeCommandIntent"]["properties"]
                .get("allow_canonical_scene_fallback")
                .is_some(),
            "RuntimeCommandIntent.allow_canonical_scene_fallback must be exported"
        );
        assert!(
            !schemas["RuntimeCommandIntent"]["required"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|required| required == "allow_canonical_scene_fallback"),
            "Legacy clients must be able to omit allow_canonical_scene_fallback"
        );
        assert!(
            schemas["ScriptPatchRequest"]["properties"]
                .get("commit")
                .is_some(),
            "ScriptPatchRequest.commit must be exported"
        );
        assert!(
            !schemas["ScriptPatchRequest"]["required"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|required| required == "commit"),
            "Legacy clients must be able to omit ScriptPatchRequest.commit"
        );
        assert!(
            schemas["ScriptPatchResponse"]["properties"]
                .get("committed")
                .is_some(),
            "ScriptPatchResponse.committed must be exported"
        );
        assert!(
            schemas["ScriptPatchResponse"]["properties"]
                .get("unpatched_scene_drift")
                .is_some(),
            "ScriptPatchResponse.unpatched_scene_drift must be exported"
        );
        assert!(
            schemas["ScriptSourceResponse"]["properties"]
                .get("disk_source")
                .is_some(),
            "ScriptSourceResponse.disk_source must be exported"
        );
        assert!(
            document["paths"]
                .get("/v2/sessions/current/model/script/bind")
                .and_then(|p| p.get("post"))
                .is_some(),
            "POST /v2/sessions/current/model/script/bind must be exported"
        );
        assert!(
            schemas["ScriptBindRequest"]["properties"]
                .get("workspace_item_id")
                .is_some(),
            "ScriptBindRequest.workspace_item_id must be exported"
        );
        for field in [
            "script_binding_id",
            "binding_revision",
            "script_revision",
            "disk_write_policy",
        ] {
            assert!(
                schemas["ScriptBindResponse"]["properties"]
                    .get(field)
                    .is_some(),
                "ScriptBindResponse.{field} must be exported"
            );
        }
        assert!(schemas["RuntimeAuthoredInitialStateSource"].to_string().contains("publication_id"));
        assert!(schemas["CommandResponse"]["properties"].get("execution_binding").is_some());

        let live = "/v2/sessions/current/simulation/stages/results";
        let project = "/v2/persistence/projects/{project_id}/runs/{run_id}/study-results";
        let state = format!("{project}/{{artifact_id}}");
        for (path, schema, live_scope) in [
            (live.to_string(), "StudyStageResultsResource", true),
            (format!("{live}/scalars"), "HistoricalScalarWindow", true),
            (project.to_string(), "StudyStageResultsResource", false),
            (state.clone(), "StudyResultStateResource", false),
            (format!("{state}/scalars"), "HistoricalScalarWindow", false),
        ] {
            let operation = &document["paths"][&path]["get"];
            assert_eq!(
                operation["responses"]["200"]["content"]["application/json"]["schema"]["$ref"],
                format!("#/components/schemas/{schema}"),
                "{path} must expose its typed response"
            );
            let has_scope_header = operation["parameters"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|item| item["$ref"] == "#/components/parameters/FullmagSessionScope");
            assert_eq!(has_scope_header, live_scope, "{path} has incorrect session scope");
        }
        for kind in ["magnetization", "topology", "support"] {
            let path = format!("{state}/{kind}");
            let operation = &document["paths"][&path]["get"];
            let response = &operation["responses"]["200"];
            assert!(response["content"].get("application/octet-stream").is_some(), "{path}");
            for header in [
                "ETag",
                "x-fullmag-source-id",
                "x-fullmag-field-generation-id",
                "x-fullmag-domain-generation-id",
                "x-fullmag-mesh-topology-hash",
            ] {
                assert!(response["headers"].get(header).is_some(), "{path} omitted {header}");
            }
            assert!(
                operation["parameters"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|item| item["in"] == "header" && item["name"] == "If-None-Match"),
                "{path} omitted its conditional request parameter"
            );
        }
    }

    #[test]
    fn openapi_declares_automatic_sampling_authoring_fragments() {
        let document = openapi_json();
        let schemas = &document["components"]["schemas"];

        assert!(schemas["SamplingPeriodPolicyResource"]
            .to_string()
            .contains("auto_sinc_cutoff"));
        assert!(schemas["AutomaticOutputSamplingResource"]
            .to_string()
            .contains("field_auto"));
        assert!(schemas["AutomaticOutputSamplingResource"]
            .to_string()
            .contains("scalar_auto"));
    }

    #[test]
    fn openapi_declares_stage_autosave_authoring_contract() {
        let document = openapi_json();
        let schemas = &document["components"]["schemas"];
        let stage = schemas["StageAutosaveResource"].to_string();
        assert!(stage.contains("target"));
        assert!(stage.contains("layout"));
        assert!(stage.contains("format"));
        assert!(schemas["StageAutosaveFormatResource"]
            .to_string()
            .contains("hdf5"));
        assert!(schemas["StageAutosaveLayoutResource"]
            .to_string()
            .contains("continuous"));
    }

    #[test]
    fn openapi_exposes_lossless_study_thermal_noise() {
        let document = openapi_json();
        let schemas = &document["components"]["schemas"];
        let study = &schemas["SceneResource"]["properties"]["study"];
        assert_eq!(study["additionalProperties"], true);
        assert_eq!(study["properties"]["thermal_noise"]["anyOf"][0]["$ref"],
                   "#/components/schemas/ThermalNoiseResource");
        let seed = &schemas["ThermalNoiseResource"]["properties"]["seed"];
        assert!(seed.to_string().contains("string"));
        assert!(!seed.to_string().contains("integer"));
    }

    #[test]
    fn openapi_exposes_vdw_llb_thermodynamics_and_mfm_lift_scan() {
        let document = openapi_json();
        let schemas = &document["components"]["schemas"];
        let study = &schemas["SceneResource"]["properties"]["study"];
        assert_eq!(
            study["properties"]["dynamics"]["anyOf"][0]["$ref"],
            "#/components/schemas/StudyDynamicsResource"
        );
        assert_eq!(
            study["properties"]["thermodynamics"]["anyOf"][0]["$ref"],
            "#/components/schemas/StudyThermodynamicsResource"
        );
        let mat_props = &schemas["MaterialPropertiesResource"]["properties"];
        assert!(mat_props.get("A_perp").is_some(), "MaterialPropertiesResource must expose A_perp");
        assert!(mat_props.get("Tc").is_some(), "MaterialPropertiesResource must expose Tc");
        let mat_patch_props = &schemas["MaterialPropertiesPatchRequest"]["properties"];
        assert!(mat_patch_props.get("A_perp").is_some());
        assert!(mat_patch_props.get("Tc").is_some());
        let mfm_path = &document["paths"]["/v2/sessions/current/analysis/extensions/mfm-lift-scan"]["post"];
        assert!(mfm_path.is_object(), "MFM lift-scan POST endpoint must be exposed in OpenAPI v2");
        let mfm_sessionless_path =
            &document["paths"]["/v2/analysis/runs/{run_id}/mfm-lift-scans/{scan_id}"]["get"];
        assert!(
            mfm_sessionless_path.is_object(),
            "Sessionless MFM lift-scan GET endpoint must be exposed in OpenAPI v2"
        );
        let mfm_req_schema = &schemas["MfmLiftScanRequest"]["properties"];
        assert!(mfm_req_schema.get("persist_to_results").is_some());
        assert!(mfm_req_schema.get("scan_id").is_some());
        let mfm_schema = &schemas["MfmLiftScanResource"]["properties"];
        for key in [
            "scan_points_m",
            "Hz_Apm",
            "dHz_dz",
            "d2Hz_dz2",
            "dFz_dz",
            "phase_rad",
            "phase_deg",
            "lift_m",
            "top_surface_z_m",
            "phase_peak_to_peak_deg",
            "min_clearance_m",
            "scan_id",
            "artifact_path",
        ] {
            assert!(
                mfm_schema.get(key).is_some(),
                "MfmLiftScanResource must expose '{key}'"
            );
        }
        assert!(
            schemas["TopologicalPptxProvenanceBindingV2"].is_object(),
            "TopologicalPptxProvenanceBindingV2 must be exported in OpenAPI v2"
        );
        assert!(
            schemas["TopologicalPptxExportReceiptV2"]["properties"]
                .get("provenance_binding")
                .is_some(),
            "TopologicalPptxExportReceiptV2 must expose provenance_binding"
        );
        assert!(
            schemas["TopologicalPptxExportRequestV2"]["properties"]
                .get("expected_result_cache_key")
                .is_some()
        );
        assert!(
            schemas["TopologicalPptxExportRequestV2"]["properties"]
                .get("expected_dataset_revision")
                .is_some()
        );
    }

    #[test]
    fn openapi_exposes_typed_antenna_composition_contract() {
        let document = openapi_json();
        let schemas = &document["components"]["schemas"];
        let scene = &schemas["SceneResource"]["properties"];
        for (property, schema) in [
            ("antenna_port_modes", "AntennaPortModeResource"),
            ("antenna_field_solve_stages", "AntennaFieldSolveStageResource"),
            ("antenna_target_projections", "AntennaTargetProjectionResource"),
            ("solved_antenna_drives", "SolvedAntennaDriveResource"),
            ("antenna_spectrum_requests", "AntennaSpectrumRequestResource"),
        ] {
            assert_eq!(
                scene[property]["items"]["$ref"],
                serde_json::json!(format!("#/components/schemas/{schema}")),
                "SceneResource.{property} must remain semantically typed"
            );
        }
        assert!(schemas["AntennaPortModeResource"]["properties"]["branches"]
            .to_string()
            .contains("AntennaPortBranchResource"));
        assert!(schemas["AntennaFieldSolveStageResource"]["properties"]["target_refs"]
            .to_string()
            .contains("FieldTargetResource"));
        let field_solve = &schemas["AntennaFieldSolveStageResource"];
        assert!(field_solve["properties"]
            .get("conservative_current_view_ref")
            .is_some());
        assert!(!field_solve["required"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|field| field == "conservative_current_view_ref"));
        assert!(schemas["AntennaSpectrumRequestResource"]["properties"]["sampling_plane"]
            .to_string()
            .contains("AntennaSpectrumSamplingPlaneResource"));
    }

    #[test]
    fn openapi_types_antenna_spectrum_payload_and_topology_errors() {
        let document = openapi_json();
        for path in [
            "/v2/sessions/current/data/antenna/source-spectra/{output_id}",
            "/v2/sessions/current/data/antenna/source-spectra/{output_id}/payloads/{payload_kind}",
        ] {
            let responses = &document["paths"][path]["get"]["responses"];
            for status in ["404", "422"] {
                assert_eq!(
                    responses[status]["content"]["application/json"]["schema"]["$ref"],
                    "#/components/schemas/ApiErrorResponse",
                    "{path} status {status} must expose the typed error body"
                );
            }
            assert!(responses["404"]["description"]
                .as_str()
                .unwrap_or_default()
                .contains("missing_payload"));
            assert!(responses["422"]["description"]
                .as_str()
                .unwrap_or_default()
                .contains("unsupported_topology"));
        }
    }

    #[test]
    fn openapi_current_transport_preserves_conservative_current_view_payload() {
        let document = openapi_json();
        let property = &document["components"]["schemas"]["KnownSceneCurrentTransport"]
            ["properties"]["conservative_current_view"];

        assert_eq!(
            property["additionalProperties"],
            serde_json::json!(true),
            "the scene boundary must accept every validated RT0/H(div) descriptor field"
        );
    }

    #[test]
    fn openapi_current_transport_preserves_current_driven_source_payload() {
        let document = openapi_json();
        let property = &document["components"]["schemas"]["KnownSceneCurrentTransport"]
            ["properties"]["conservative_current_source"];
        assert_eq!(property["additionalProperties"], serde_json::json!(true));
    }

    #[test]
    fn openapi_current_transport_exposes_typed_structured_current_closure() {
        let document = openapi_json();
        let schemas = &document["components"]["schemas"];
        let property =
            &schemas["KnownSceneCurrentTransport"]["properties"]["structured_current_closure"];

        assert!(property
            .to_string()
            .contains("#/components/schemas/SceneStructuredCurrentClosure"));
        assert!(schemas["SceneStructuredCurrentClosure"]
            .to_string()
            .contains("closed_geometry"));
        assert!(!schemas["SceneStructuredCurrentClosure"]
            .to_string()
            .contains("certified_import"));
        assert!(schemas["SceneStructuredCurrentDrive"]
            .to_string()
            .contains("impressed_potential_jump"));
    }

    #[test]
    fn openapi_topological_charge_v2_is_closed_and_versioned() {
        let document = openapi_json();
        let operation = &document["paths"]
            ["/v2/sessions/current/analysis/extensions/objects/{object_id}/topological-charge"]
            ["get"];
        let parameters = operation["parameters"]
            .as_array()
            .expect("topological-charge parameters array");
        let plane = parameters
            .iter()
            .find(|parameter| parameter["name"] == "plane")
            .expect("topological-charge plane parameter");

        assert_eq!(
            plane["schema"]["$ref"],
            serde_json::json!("#/components/schemas/TopologicalChargePlane")
        );
        let plane_schema = &document["components"]["schemas"]["TopologicalChargePlane"];
        assert_eq!(
            plane_schema["enum"],
            serde_json::json!(["auto", "xy", "xz", "yz"])
        );
        assert!(
            !parameters
                .iter()
                .any(|parameter| parameter["name"] == "quantity_id"),
            "the production resource is fixed to canonical magnetization m"
        );

        let status_schema = &document["components"]["schemas"]["TopologicalChargeStatus"];
        assert_eq!(
            status_schema["enum"],
            serde_json::json!([
                "ready",
                "no_current_magnetization",
                "empty_support",
                "invalid_magnetization",
                "degenerate_support",
                "under_resolved",
                "unsupported_geometry",
                "unsupported_discretization"
            ])
        );
        assert!(
            !status_schema.to_string().contains("\"stale\""),
            "stale is a frontend resource lifecycle state, not scientific status"
        );

        let resource = &document["components"]["schemas"]["TopologicalChargeResourceV2"];
        assert!(
            resource["properties"].get("polarity").is_none(),
            "charge sign is not core polarity"
        );
        assert_eq!(
            resource["properties"]["schema_version"]["example"],
            serde_json::json!("topological_charge.v2")
        );
    }

    #[test]
    fn openapi_401_responses_include_error_schema_and_www_authenticate_header() {
        let document = openapi_json();
        let paths = document["paths"]
            .as_object()
            .expect("OpenAPI paths must be an object");
        let mut checked = 0usize;
        for (path, path_item) in paths {
            if path == "/healthz" {
                continue;
            }
            let Some(item_obj) = path_item.as_object() else {
                continue;
            };
            for method in ["get", "post", "put", "patch", "delete", "head"] {
                let Some(operation) = item_obj.get(method) else {
                    continue;
                };
                let resp_401 = &operation["responses"]["401"];
                assert_eq!(
                    resp_401["content"]["application/json"]["schema"]["$ref"],
                    "#/components/schemas/ApiErrorResponse",
                    "{method} {path} 401 response must reference ApiErrorResponse"
                );
                assert!(
                    resp_401["headers"]["WWW-Authenticate"].is_object(),
                    "{method} {path} 401 response must declare WWW-Authenticate header"
                );
                checked += 1;
            }
        }
        assert!(checked > 100, "expected to verify >100 OpenAPI operations, checked {checked}");
    }

    #[test]
    fn openapi_exposes_script_authoring_explicit_session_paths_and_401_responses() {
        let document = openapi_json();
        let paths = document["paths"]
            .as_object()
            .expect("OpenAPI paths must be an object");

        // Verify GET /v2/platform/dsl-schema exposes 401 ApiErrorResponse + WWW-Authenticate.
        let dsl_get = paths
            .get("/v2/platform/dsl-schema")
            .and_then(|item| item.get("get"))
            .expect("GET /v2/platform/dsl-schema must exist in OpenAPI");
        assert_eq!(
            dsl_get["responses"]["401"]["content"]["application/json"]["schema"]["$ref"],
            "#/components/schemas/ApiErrorResponse"
        );
        assert!(dsl_get["responses"]["401"]["headers"]["WWW-Authenticate"].is_object());

        for action in ["analyze", "apply", "bind", "patch", "restore", "save"] {
            let current_path = format!("/v2/sessions/current/model/script/{action}");
            let explicit_path = format!("/v2/sessions/{{session_id}}/model/script/{action}");

            for (path, expect_session_id_param) in
                [(&current_path, false), (&explicit_path, true)]
            {
                let post_op = paths
                    .get(path)
                    .and_then(|item| item.get("post"))
                    .unwrap_or_else(|| panic!("POST {path} must exist in OpenAPI"));
                let resp_401 = &post_op["responses"]["401"];
                assert_eq!(
                    resp_401["content"]["application/json"]["schema"]["$ref"],
                    "#/components/schemas/ApiErrorResponse",
                    "POST {path} 401 response must reference ApiErrorResponse"
                );
                assert!(
                    resp_401["headers"]["WWW-Authenticate"].is_object(),
                    "POST {path} 401 response must declare WWW-Authenticate header"
                );
                let params = post_op["parameters"]
                    .as_array()
                    .unwrap_or_else(|| panic!("POST {path} must declare parameters"));
                assert!(
                    params
                        .iter()
                        .any(|p| p["$ref"] == "#/components/parameters/FullmagSessionScope"),
                    "POST {path} must declare FullmagSessionScope header parameter"
                );
                let has_session_id_param = params
                    .iter()
                    .any(|p| p["name"] == "session_id" && p["in"] == "path" && p["required"] == true);
                assert_eq!(
                    has_session_id_param, expect_session_id_param,
                    "POST {path} session_id path parameter mismatch"
                );
            }
        }
    }

    #[test]
    fn router_v2_microlab_study_sweeps_document_contracts_without_secrets() {
        let doc = openapi_json();
        let json = "application/json";

        // 1. Existing pools POST task spec must declare DAG dependency & artifact-carry fields.
        let pool_task_props = &doc["paths"]["/v2/platform/microlab/pools"]["post"]["requestBody"]
            ["content"][json]["schema"]["properties"]["tasks"]["items"]["properties"];
        assert_eq!(pool_task_props["depends_on_shards"]["type"], "array");
        assert_eq!(pool_task_props["carry_artifacts_from"]["type"], "array");

        // 2. All 4 study-sweep DAG routes must be registered with required session header.
        for (path, method, ok_status, schema_name) in [
            (
                "/v2/platform/microlab/study-sweeps/plan",
                "post",
                "200",
                "StudySweepDagPlanPreview",
            ),
            (
                "/v2/platform/microlab/study-sweeps/runs",
                "post",
                "202",
                "StudySweepDagRunResponse",
            ),
            (
                "/v2/platform/microlab/study-sweeps/runs/{pool_id}",
                "get",
                "200",
                "StudySweepDagRunResponse",
            ),
            (
                "/v2/platform/microlab/study-sweeps/runs/{pool_id}/retry",
                "post",
                "202",
                "StudySweepDagRunResponse",
            ),
        ] {
            let op = &doc["paths"][path][method];
            assert!(op.is_object(), "{method} {path} must be registered in OpenAPI v2");
            let params = op["parameters"]
                .as_array()
                .unwrap_or_else(|| panic!("{method} {path} must declare parameters"));
            assert!(
                params.iter().any(|p| {
                    p["name"] == "x-fullmag-microlab-session"
                        && p["in"] == "header"
                        && p["required"] == true
                }),
                "{method} {path} must require x-fullmag-microlab-session header"
            );
            assert_eq!(
                op["responses"][ok_status]["content"][json]["schema"]["$ref"],
                format!("#/components/schemas/{schema_name}"),
                "{method} {path} {ok_status} response must reference {schema_name}"
            );
            let resp_401 = &op["responses"]["401"];
            assert_eq!(
                resp_401["content"][json]["schema"]["$ref"],
                "#/components/schemas/ApiErrorResponse"
            );
            assert!(resp_401["headers"]["WWW-Authenticate"].is_object());
            assert_eq!(
                op["responses"]["403"]["content"][json]["schema"]["$ref"],
                "#/components/schemas/ApiErrorResponse",
                "{method} {path} must document 403 ApiErrorResponse"
            );
        }

        // 3. Registered study sweep schemas must never expose secrets.
        for saved_path in [
            "/v2/analysis/runs/{run_id}/parametric-cubes/{dataset_id}",
            "/v2/analysis/runs/{run_id}/parametric-cubes/{dataset_id}/tensor.bin",
            "/v2/analysis/runs/{run_id}/parametric-cubes/{dataset_id}/mode-field",
        ] {
            let op = &doc["paths"][saved_path]["get"];
            assert!(
                op.is_object(),
                "saved-run parametric cube route {saved_path} must be registered"
            );
            let params = op["parameters"]
                .as_array()
                .expect("saved-run parametric cube route must declare parameters");
            assert!(
                params
                    .iter()
                    .any(|p| p["in"] == "path" && p["name"] == "run_id"),
                "{saved_path} must declare run_id path parameter"
            );
            assert!(
                params
                    .iter()
                    .any(|p| p["in"] == "header" && p["name"] == "If-None-Match"),
                "{saved_path} must declare If-None-Match"
            );
        }

        let schemas = &doc["components"]["schemas"];
        for schema_name in [
            "SubmitStudySweepDagRequest",
            "StudySweepDagPlanPreview",
            "PilotSizingEstimate",
            "StudySweepDagRunResponse",
            "RetryStudySweepCasesRequest",
            "ShardArtifactCarrySpec",
        ] {
            let schema = &schemas[schema_name];
            assert!(schema.is_object(), "schema {schema_name} must be exported");
            let text = schema.to_string();
            for secret in ["cli_token", "access_token", "session_handle"] {
                assert!(!text.contains(secret), "{schema_name} must not expose {secret}");
            }
        }
    }

    #[test]
    fn openapi_exposes_thin_parametric_cube_v2_routes_and_409_schemas() {
        let doc = openapi_json();
        let manifest_path = "/v2/sessions/current/analysis/parametric-cubes/{dataset_id}";
        let tensor_path = "/v2/sessions/current/analysis/parametric-cubes/{dataset_id}/tensor.bin";
        let field_path = "/v2/sessions/current/analysis/parametric-cubes/{dataset_id}/mode-field";

        let manifest_op = &doc["paths"][manifest_path]["get"];
        assert_eq!(
            manifest_op["responses"]["200"]["content"]["application/json"]["schema"]["$ref"],
            "#/components/schemas/ParametricCubeManifestResponse"
        );
        assert!(manifest_op["responses"]["304"].is_object());
        assert!(manifest_op["responses"]["200"]["headers"]["ETag"].is_object());
        assert_eq!(
            manifest_op["responses"]["409"]["content"]["application/json"]["schema"]["$ref"],
            "#/components/schemas/ApiErrorResponse"
        );

        let tensor_op = &doc["paths"][tensor_path]["get"];
        assert!(tensor_op["responses"]["200"]["content"]["application/octet-stream"].is_object());
        assert!(tensor_op["responses"]["304"].is_object());
        assert_eq!(
            tensor_op["responses"]["409"]["content"]["application/json"]["schema"]["$ref"],
            "#/components/schemas/ApiErrorResponse"
        );

        let field_op = &doc["paths"][field_path]["get"];
        assert!(field_op["responses"]["200"]["content"]["application/octet-stream"].is_object());
        assert_eq!(
            field_op["responses"]["409"]["content"]["application/json"]["schema"]["$ref"],
            "#/components/schemas/ParametricCubeModeFieldConflictError"
        );

        for path in [manifest_path, tensor_path, field_path] {
            let params = doc["paths"][path]["get"]["parameters"]
                .as_array()
                .expect("parametric cube route must declare parameters");
            assert!(
                params
                    .iter()
                    .any(|p| p["$ref"] == "#/components/parameters/FullmagSessionScope"),
                "{path} must declare FullmagSessionScope"
            );
            assert!(
                params
                    .iter()
                    .any(|p| p["in"] == "header" && p["name"] == "If-None-Match"),
                "{path} must declare If-None-Match"
            );
            let explicit_path = path.replace("/sessions/current/", "/sessions/{session_id}/");
            assert!(
                doc["paths"][&explicit_path]["get"].is_object(),
                "explicit session path {explicit_path} must be projected"
            );
        }

        for saved_path in [
            "/v2/analysis/runs/{run_id}/parametric-cubes/{dataset_id}",
            "/v2/analysis/runs/{run_id}/parametric-cubes/{dataset_id}/tensor.bin",
            "/v2/analysis/runs/{run_id}/parametric-cubes/{dataset_id}/mode-field",
        ] {
            let op = &doc["paths"][saved_path]["get"];
            assert!(
                op.is_object(),
                "saved-run parametric cube route {saved_path} must be registered"
            );
            let params = op["parameters"]
                .as_array()
                .expect("saved-run parametric cube route must declare parameters");
            assert!(
                params
                    .iter()
                    .any(|p| p["in"] == "path" && p["name"] == "run_id"),
                "{saved_path} must declare run_id path parameter"
            );
            assert!(
                params
                    .iter()
                    .any(|p| p["in"] == "header" && p["name"] == "If-None-Match"),
                "{saved_path} must declare If-None-Match"
            );
        }

        let schemas = &doc["components"]["schemas"];
        for schema_name in [
            "ParametricCubeManifestResponse",
            "ModeFieldOmittedByRetentionError",
            "StaleEigenModeMeshError",
            "ParametricCubeModeFieldConflictError",
        ] {
            assert!(
                schemas[schema_name].is_object(),
                "schema {schema_name} must be exported"
            );
        }
    }

    #[test]
    fn openapi_exposes_sessionless_browse_sidecar_and_trajectory_routes() {
        let doc = openapi_json();
        assert!(doc["paths"]["/v2/workspace/browse"]["get"].is_object());
        assert!(doc["paths"]["/v2/analysis/persistence/sidecar"]["get"].is_object());
        assert!(doc["paths"]["/v2/analysis/persistence/sidecar"]["put"].is_object());
        assert!(doc["paths"]["/v2/analysis/postprocessing/trajectories/list"]["get"].is_object());
        assert!(doc["paths"]["/v2/analysis/postprocessing/trajectories/scan-folder"]["post"].is_object());
        assert!(doc["paths"]["/v2/analysis/postprocessing/trajectories/frame"]["post"].is_object());
        let jobs = "/v2/analysis/postprocessing/fdm-bloch/jobs";
        assert!(doc["paths"][jobs]["post"]["responses"]["202"].is_object());
        assert!(doc["paths"][format!("{jobs}/{{job_id}}")]["get"].is_object());
        assert!(doc["paths"][format!("{jobs}/{{job_id}}/cancel")]["post"].is_object());
        let mode = format!("{jobs}/{{job_id}}/modes/{{sample_index}}/{{mode_index}}");
        assert!(doc["paths"][mode]["get"]["responses"]["200"]["content"]["application/octet-stream"].is_object());
        assert!(doc["paths"]["/v2/sessions/current/analysis/postprocessing/trajectories/list"]["get"].is_object());
        assert!(doc["paths"]["/v2/sessions/current/analysis/postprocessing/trajectories/scan-folder"]["post"].is_object());
        assert!(doc["paths"]["/v2/sessions/current/analysis/postprocessing/trajectories/frame"]["post"].is_object());

        let schemas = &doc["components"]["schemas"];
        for schema_name in [
            "WorkspaceBrowseResponse",
            "AnalysisSidecarSourceEntry",
            "AnalysisSidecarPersistedResultRef",
            "AnalysisSidecarDocument",
            "TrajectoryListResponse",
            "TrajectoryFolderScanResponse",
            "TrajectoryFrameResponse",
        ] {
            assert!(
                schemas[schema_name].is_object(),
                "schema {schema_name} must be exported"
            );
        }
    }

    #[test]
    fn openapi_exposes_analytical_model_library_routes_and_schemas() {
        let doc = openapi_json();
        assert!(doc["paths"]["/v2/workspace/analytical-models"]["get"].is_object());
        assert!(doc["paths"]["/v2/workspace/analytical-models"]["post"].is_object());
        assert!(doc["paths"]["/v2/workspace/analytical-models/{id}"]["put"].is_object());
        assert!(doc["paths"]["/v2/workspace/analytical-models/{id}"]["delete"].is_object());
        assert!(doc["paths"]["/v2/analysis/analytical-models/{model_id}/evaluate"]["post"].is_object());
        assert!(doc["paths"]["/v2/analysis/analytical-models/{model_id}/fit"]["post"].is_object());
        assert!(doc["paths"]["/v2/analysis/analytical-models/{model_id}/validate"]["post"].is_object());

        let schemas = &doc["components"]["schemas"];
        for schema_name in [
            "AnalyticalModelLibraryResource",
            "UserAnalyticalModelEntry",
            "AnalyticalModelManifest",
            "EvaluateRequest",
            "EvaluateResult",
            "EvaluatedBranch",
            "EvaluatedGrid2D",
            "EvaluatedQuantityPayload",
            "FitRequest",
            "FitResult",
            "ValidateRequest",
            "ValidateResult",
            "ScientificModelProvenance",
        ] {
            assert!(
                schemas[schema_name].is_object(),
                "schema {schema_name} must be exported"
            );
        }
        let branch_props = &schemas["EvaluatedBranch"]["properties"];
        assert!(branch_props["branch_id"].is_object());
        assert!(branch_props["mode_id"].is_object());
        assert!(branch_props["sample_ids"].is_object());
    }

    #[test]
    fn openapi_exposes_stage1d_target_scope_and_provenance_schemas() {
        let doc = openapi_json();
        let schemas = &doc["components"]["schemas"];
        for schema_name in [
            "TargetDiscretizationKind",
            "AnalysisTargetKind",
            "TargetCoordinateFrame",
            "TargetWeightRule",
            "PhysicalRoiBoxM",
            "AnalysisTargetScope",
            "TargetCatalogObjectEntry",
            "TargetCatalogRegionEntry",
            "TargetCatalogMethodSupport",
            "TrajectoryTargetCatalog",
            "SimulationExecutionProvenance",
            "ResolvedTargetScopeSummary",
        ] {
            assert!(
                schemas[schema_name].is_object(),
                "Stage 1D schema {schema_name} must be exported in OpenAPI v2"
            );
        }
        assert!(schemas["TrajectoryInspectResponse"]["properties"]["target_catalog"].is_object());
        assert!(
            schemas["TrajectoryInspectResponse"]["properties"]["simulation_provenance"].is_object()
        );
        assert!(schemas["TrajectoryPipelineSpec"]["properties"]["target_scope"].is_object());
        assert!(schemas["TrajectoryPostprocessResult"]["properties"]["resolved_target"].is_object());
        assert!(
            schemas["TrajectoryPostprocessResult"]["properties"]["simulation_provenance"]
                .is_object()
        );
        assert!(
            schemas["PostprocessComputeTelemetry"]["properties"]["resolved_device"].is_object()
        );
        assert!(schemas["PostprocessComputeTelemetry"]["properties"]["precision"].is_object());
    }
}
