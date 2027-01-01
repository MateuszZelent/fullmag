import type { components, paths } from "./generated/openapi-v2-types";

export type FdmBlochRequest = components["schemas"]["FdmBlochRequest"];
export type FdmBlochJob = components["schemas"]["FdmBlochJob"];
export type FdmBlochResult = components["schemas"]["FdmBlochResult"];

export type AbsorbingBoundaryConfig = components["schemas"]["AbsorbingBoundaryIR"];
export type SpatialAbsorbingLayer = components["schemas"]["SpatialAbsorbingLayerIR"];
export type AbsorbingBoundaryGeometry = components["schemas"]["SpatialAbsorbingGeometryIR"];

export interface MicroLabDeviceStatusResource {
  readonly available: boolean;
  readonly host_token_saved: boolean;
  readonly can_resume: boolean;
  readonly preferences?: MicroLabProfilePreferences;
}

export interface MicroLabProfilePreferences {
  readonly module_enabled: boolean;
  readonly remember_on_host: boolean;
  readonly auto_sign_in: boolean;
  readonly profile_revision: string;
}

export type MicroLabProfileSettings = MicroLabProfilePreferences;

export function isMicroLabDeviceStatusResource(value: unknown): value is MicroLabDeviceStatusResource {
  if (!value || typeof value !== "object") return false;
  const status = value as Record<string, unknown>;
  if (typeof status.available !== "boolean" || typeof status.host_token_saved !== "boolean" ||
      typeof status.can_resume !== "boolean") return false;
  if (status.preferences === undefined) return true;
  if (!status.preferences || typeof status.preferences !== "object") return false;
  const preferences = status.preferences as Record<string, unknown>;
  return typeof preferences.module_enabled === "boolean" &&
    typeof preferences.remember_on_host === "boolean" &&
    typeof preferences.auto_sign_in === "boolean" &&
    typeof preferences.profile_revision === "string" &&
    /^[0-9a-f]{32}$/i.test(preferences.profile_revision);
}

type MicroLabSessionPath = paths["/v2/platform/microlab/session"];
export type MicroLabLoginResource =
  MicroLabSessionPath["post"]["responses"][200]["content"]["application/json"] & {
    host_token_saved?: boolean;
  };
export type MicroLabIdentityResource =
  MicroLabSessionPath["get"]["responses"][200]["content"]["application/json"] & {
    host_token_saved?: boolean;
  };

type GeneratedMicroLabWorkspace =
  paths["/v2/platform/microlab/workspace"]["get"]["responses"][200]["content"]["application/json"];

export type MicroLabWorkspaceSession = GeneratedMicroLabWorkspace["sessions"][number] & {
  template_name?: string | null;
  access_url?: string | null;
  created_at_ms?: number | null;
  started_at_ms?: number | null;
  ended_at_ms?: number | null;
  state_reason?: string | null;
  error_summary?: string | null;
};

export type MicroLabWorkspaceTask = GeneratedMicroLabWorkspace["tasks"][number] & {
  partition?: string | null;
  num_cpus?: number | null;
  memory_gb?: number | null;
  time_limit?: string | null;
  created_at_ms?: number | null;
  started_at_ms?: number | null;
  ended_at_ms?: number | null;
  exit_code?: number | null;
  state_reason?: string | null;
  error_summary?: string | null;
  error_details?: string | null;
  script_path?: string | null;
};

export interface MicroLabWorkspaceResource {
  sessions: MicroLabWorkspaceSession[];
  tasks: MicroLabWorkspaceTask[];
  tasks_available: boolean;
  history_sessions?: MicroLabWorkspaceSession[];
  history_tasks?: MicroLabWorkspaceTask[];
  fetched_at_ms?: number;
}

export type ResourceRevision = string | number;
type JsonPrimitive = boolean | null | number | string;
export type JsonValue = JsonPrimitive | JsonObject | JsonValue[];
export type JsonObject = { [key: string]: JsonValue };

export type SessionSummaryResource =
  components["schemas"]["SessionSummaryResource"] & {
    session_epoch?: number | string | null;
    session_scope?: string | null;
  };
export type SessionThumbnailUploadRequest =
  components["schemas"]["SessionThumbnailUploadRequest"];
export type SessionThumbnailUploadResponse =
  components["schemas"]["SessionThumbnailUploadResponse"];
export type SessionListResource = Omit<
  components["schemas"]["SessionListResource"],
  "sessions"
> & {
  sessions: SessionSummaryResource[];
};
export type InstanceDiscoveryResource = components["schemas"]["InstanceDiscoveryResource"];
export type DiscoveredInstance = components["schemas"]["DiscoveredInstance"];
export type ModelReadinessResource =
  components["schemas"]["ModelReadinessResource"] & {
    prepared_initial_state?: PreparedInitialStateResource | null;
  };

export interface PreparedInitialStateResource {
  scene_revision: number;
  initial_state_revision: number;
  publication_id: string;
  observation_frame_id: string;
  domain_generation_id: string;
  values_sha256: string;
}
export type ModelReadinessCheck = components["schemas"]["ModelReadinessCheck"];

export type ObjectInteractionKind =
  | "exchange"
  | "demag"
  | "interfacial_dmi"
  | "bulk_dmi"
  | "uniaxial_anisotropy"
  | "cubic_anisotropy"
  | "elasticity"
  | "magnetoelastic";

interface BaseAuthoringTransaction {
  base_revision?: number | null;
}

/** Pending managed OpenAPI export of accepted command provenance. */
export interface CommandExecutionBinding {
  requested_target?: RuntimeCommandTarget | null;
  run_id: string;
  step_id?: string | null;
}

export type CommandDetailResource =
  components["schemas"]["CommandDetailResource"] & {
    precondition?: RuntimeCommandPrecondition | null;
    execution_binding?: CommandExecutionBinding | null;
  };
export type CommandQueueStatusResource =
  components["schemas"]["CommandQueueStatusResource"];
export type CommandResponse = components["schemas"]["CommandResponse"] & {
  execution_binding?: CommandExecutionBinding | null;
};
export type CommandFailureRequest = components["schemas"]["CommandFailureRequest"];
export type CheckpointCreateRequest =
  components["schemas"]["CheckpointCreateRequest"];
export type CheckpointCreateResponse =
  components["schemas"]["CheckpointCreateResponse"];
export type CheckpointEntry = components["schemas"]["CheckpointEntry"];
export type CheckpointListResource =
  components["schemas"]["CheckpointListResponse"];
export type CheckpointRestoreRequest =
  components["schemas"]["CheckpointRestoreRequest"];
export type CheckpointRestoreResponse =
  components["schemas"]["CheckpointRestoreResponse"];
export type CurrentRunResource = components["schemas"]["CurrentRunResource"];
export type DomainMetaResource = components["schemas"]["DomainMeta"];
export type FdmMultilayerLayoutResource =
  components["schemas"]["FdmMultilayerLayoutResource"];
export type FdmNativeLayerRegionMembershipResource =
  components["schemas"]["FdmNativeLayerRegionMembershipResource"];
export type EngineLogResource = components["schemas"]["EngineLogResource"];
export type FieldCatalogResource = components["schemas"]["FieldCatalog"];
export type ArtifactFieldCatalogQuery = NonNullable<paths["/v2/sessions/current/data/fields"]["get"]["parameters"]["query"]>;
export type FieldAvailabilityResource =
  components["schemas"]["FieldAvailabilityResource"];
export type FieldMetaResource = components["schemas"]["FieldMeta"];
/** Pending managed export: schemas/quantities.rs::QuantityTensorDescriptor/QuantityCatalogEntry. */
export interface QuantityTensorDescriptor {
  rank: number;
  shape: number[];
  layout: string;
  axes: string[];
  component_labels: string[];
}
export type QuantityCatalogResource = Omit<components["schemas"]["QuantityCatalogResponse"], "quantities"> & {
  quantities: (components["schemas"]["QuantityCatalogEntry"] & { tensor?: QuantityTensorDescriptor | null })[];
};
export interface FieldAvailabilityQuery {
  stage_id?: string | null;
  carrier_id?: string | null;
  expected_carrier_revision?: string | null;
  view?: string | null;
  target_id?: string | null;
  scope_kind?: string | null;
  scope_id?: string | null;
  owner_object_id?: string | null;
}
export interface FieldMetaQuery {
  carrier_id?: string | null;
  expected_carrier_revision?: string | null;
  view?: string | null;
  component?: string | null;
  owner_object_id?: string | null;
  scope_id?: string | null;
  scope_kind?: string | null;
  snapshot_id?: string | null;
  stage_id?: string | null;
}
export type FieldStateExportRequest =
  components["schemas"]["FieldStateExportRequest"];
export type FieldStateExportResponse =
  components["schemas"]["FieldStateExportResponse"];
export type FieldStateImportRequest =
  components["schemas"]["FieldStateImportRequest"];
export type FieldStateImportResponse =
  components["schemas"]["FieldStateImportResponse"];
export type FieldStateInspectRequest =
  components["schemas"]["FieldStateInspectRequest"];
export type FieldStateInspectResponse =
  components["schemas"]["FieldStateInspectResponse"];
export type FieldStateTargetRef =
  components["schemas"]["FieldStateTargetRef"];
export type FieldVectorQuery = components["schemas"]["FieldVectorQuery"] & {
  carrier_id?: string | null;
};
/** Existing provider-owned geometry selector; generated schema follows runtime export. */
export interface ArtifactCarrierGeometryQuery {
  carrier_id: string;
  stage_id?: string;
  expected_carrier_revision: string;
}
export type FieldVectorPendingResponse =
  components["schemas"]["FieldVectorPendingResponse"];
type FdmFieldVectorQueryBase = Omit<
  FieldVectorQuery,
  "geometry_scope" | "scope_id" | "scope_kind"
> & {
  geometry_scope?: never;
};
type FdmIdentifiedFieldVectorQueryBase = FdmFieldVectorQueryBase & {
  scope_id: string;
};
export type FdmSingleGridFieldVectorQuery =
  | (FdmIdentifiedFieldVectorQueryBase & {
      scope_kind: "object" | "region";
    })
  | (FdmFieldVectorQueryBase & {
      scope_id?: string | null;
      scope_kind: "airbox";
    });
export type FdmMultilayerFieldVectorQuery =
  | (FdmIdentifiedFieldVectorQueryBase & {
      scope_kind: "layer" | "object";
    })
  | (Omit<FdmIdentifiedFieldVectorQueryBase, "geometry_scope"> & {
      geometry_scope?: "full" | "surface";
      scope_kind: "airbox";
    });
export type FdmScopedFieldVectorQuery =
  | FdmSingleGridFieldVectorQuery
  | FdmMultilayerFieldVectorQuery;
export type PlanarFieldMetaResource =
  components["schemas"]["PlanarFieldMetaResource"];
export type PlanarSampleSourceResource =
  components["schemas"]["PlanarSampleSourceResource"];
export type PlanarFieldProbeResource =
  components["schemas"]["PlanarFieldProbeResource"];
export type PlanarFieldProfileResource =
  components["schemas"]["PlanarFieldProfileResource"];
export type PostprocessingDataRef = components["schemas"]["PostprocessingDataRef"];
export type AnalysisInputRef = components["schemas"]["AnalysisInputRef"];
export type AnalyticalReferencePresentationDto =
  components["schemas"]["AnalyticalReferencePresentation"];
export type AnalyticalReferenceBindingDto =
  components["schemas"]["AnalyticalReferenceBinding"];
export type PostprocessingDefinition = components["schemas"]["PostprocessingDefinition"];
export type AnalyticReferenceModelCollectionResource =
  components["schemas"]["AnalyticReferenceModelCollectionResource"];
export type AnalyticReferenceModelResource = components["schemas"]["AnalyticReferenceModelResource"];
export type AnalyticalModelLibraryResource =
  components["schemas"]["AnalyticalModelLibraryResource"];
export type UserAnalyticalModelWriteRequest =
  components["schemas"]["UserAnalyticalModelWriteRequest"];
export type UserAnalyticalModelMutationResource =
  components["schemas"]["UserAnalyticalModelMutationResource"];
export type AnalyticalModelLibraryUpdateRequest =
  components["schemas"]["AnalyticalModelLibraryUpdateRequest"];
export type AnalyticalModelLibraryDeleteRequest =
  components["schemas"]["AnalyticalModelLibraryDeleteRequest"];
export type AnalyticalModelLibraryDeleteResource =
  components["schemas"]["AnalyticalModelLibraryDeleteResource"];
export type AnalyticalModelEvaluateRequest = components["schemas"]["EvaluateRequest"];
export type AnalyticalModelEvaluateResult = components["schemas"]["EvaluateResult"];
export type AnalyticalModelFitRequest = components["schemas"]["FitRequest"];
export type AnalyticalModelFitResult = components["schemas"]["FitResult"];
export type AnalyticalModelValidateRequest = components["schemas"]["ValidateRequest"];
export type AnalyticalModelValidateResult = components["schemas"]["ValidateResult"];
export type PostprocessingDefinitionCollectionResource =
  components["schemas"]["PostprocessingDefinitionCollectionResource"];
export type PostprocessingDefinitionCreateRequest =
  components["schemas"]["PostprocessingDefinitionCreateRequest"];
export type PostprocessingDefinitionDeleteRequest =
  components["schemas"]["PostprocessingDefinitionDeleteRequest"];
export type PostprocessingDefinitionPatchRequest =
  components["schemas"]["PostprocessingDefinitionPatchRequest"];
export type PostprocessingDefinitionResource =
  components["schemas"]["PostprocessingDefinitionResource"];
export type PlanarMonitorCollectionResource =
  components["schemas"]["PlanarMonitorCollectionResource"];
export type PlanarMonitorCreateRequest =
  components["schemas"]["PlanarMonitorCreateRequest"];
export type PlanarMonitorDeleteRequest =
  components["schemas"]["PlanarMonitorDeleteRequest"];
export type PlanarMonitorDuplicateRequest =
  components["schemas"]["PlanarMonitorDuplicateRequest"];
export type PlanarMonitorPatchRequest =
  components["schemas"]["PlanarMonitorPatchRequest"];
export type PlanarMonitorResource =
  components["schemas"]["PlanarMonitorResource"];
export type PlanarViewScopeState =
  components["schemas"]["PlanarViewScopeState"];

export type PlanarFieldSource =
  /**
   * `sliceKey` is client-only resource identity for the session default slice:
   * the server resolves the slice from visualization state, so a slice change
   * must produce a new resource key even though the HTTP query is unchanged.
   */
  | { kind: "default"; sliceKey?: string }
  | { kind: "monitor"; monitorId: string };

export interface PlanarFieldQuery {
  [key: string]: boolean | number | string | undefined;
  sample_token?: string;
  component?: string;
  expected_carrier_revision?: string;
  expected_field_revision?: string;
  expected_mesh_revision?: string;
  expected_monitor_revision?: string;
  expected_source_revision?: string;
  expected_scene_revision?: string;
  include_mesh?: boolean;
  /** Default source only: multislice panel position along the plane normal (note 0970). */
  position_fraction?: number;
  /** Exact physical default-plane coordinate in metres; mutually exclusive with fraction. */
  position_m?: number;
  quality?: string;
  resolution_x?: number;
  resolution_y?: number;
  scope_id?: string;
  scope_kind?: string;
  /** Region within the `scope_id` object when `scope_kind` is `region`. */
  scope_region_id?: string;
  snapshot_id?: string;
  stage_id?: string;
  vector_budget?: number;
  /**
   * Sampling window in frame coordinates (ADR 0080, note 0970
   * `eq-planar-sampling-window`): all four or none. Kept as the exact
   * decimal strings sent on the wire so the window is part of the
   * canonical query identity without float re-formatting.
   */
  window_u_min_m?: string;
  window_u_max_m?: string;
  window_v_min_m?: string;
  window_v_max_m?: string;
}
export interface PlanarFieldProbeQuery
  extends Pick<
    PlanarFieldQuery,
    | "component"
    | "sample_token"
    | "expected_carrier_revision"
    | "expected_field_revision"
    | "expected_mesh_revision"
    | "expected_monitor_revision"
    | "expected_source_revision"
    | "expected_scene_revision"
    | "position_fraction"
    | "position_m"
    | "quality"
    | "resolution_x"
    | "resolution_y"
    | "scope_id"
    | "scope_kind"
    | "scope_region_id"
    | "snapshot_id"
    | "stage_id"
    | "window_u_min_m"
    | "window_u_max_m"
    | "window_v_min_m"
    | "window_v_max_m"
  > {
  /** `node` also returns the nearest FEM node or FDM cell centre (ADR 0080). */
  nearest?: "node";
  u_m: number;
  v_m: number;
}
/** Line profile of one planar sample (note 0970, `eq-planar-line-profile`). */
export interface PlanarFieldProfileQuery
  extends Omit<PlanarFieldProbeQuery, "nearest" | "u_m" | "v_m"> {
  samples?: number;
  u0_m: number;
  u1_m: number;
  v0_m: number;
  v1_m: number;
}
export type CrossSectionPlane = "xy" | "xz" | "yz";
export type CrossSectionQualityMetric =
  components["schemas"]["CrossSectionQualityMetric"];
type CrossSectionImageColorScale =
  components["schemas"]["CrossSectionImageColorScale"];
export type SliceMeshColorScale = components["schemas"]["SliceMeshColorScale"];
export interface CrossSectionQuery {
  includePolygons?: boolean;
  includeWireframe?: boolean;
  plane: CrossSectionPlane;
  positionPercent: number;
}
export interface CrossSectionImageQuery {
  colorScale?: CrossSectionImageColorScale;
  dpr?: number;
  edgeWidth?: number;
  filterExpression?: string | null;
  legend?: boolean;
  metric: CrossSectionQualityMetric;
  plane: CrossSectionPlane;
  positionPercent: number;
  resolution?: number;
  rotationDegrees?: number;
  shrinkFactor?: number;
  wireframe?: boolean;
}
export interface CrossSectionQualityQuery {
  metric: CrossSectionQualityMetric;
  plane: CrossSectionPlane;
  positionPercent: number;
}
export type GeometryCapabilitiesResource =
  components["schemas"]["GeometryCapabilitiesResource"];
export type GeometryDiagnosticsResource =
  components["schemas"]["GeometryDiagnosticsResource"];
export type GeometryRealizationRequest =
  components["schemas"]["GeometryRealizationRequest"];
export type GeometryRealizationResource =
  components["schemas"]["GeometryRealizationSnapshot"];
export type GeometryValidationResource =
  components["schemas"]["GeometryValidationResource"];
export type HealthResource = components["schemas"]["HealthResponse"];
export type RuntimeServiceStatusResource =
  components["schemas"]["RuntimeServiceStatusResource"];
export type ImportSessionAssetRequest =
  components["schemas"]["ImportSessionAssetRequest"];
export type SessionAssetImportResponse =
  components["schemas"]["SessionAssetImportResponse"];
export type CpuTelemetryResource =
  components["schemas"]["CpuTelemetryResponse"];
export type GpuTelemetryResource =
  components["schemas"]["GpuTelemetryResponse"];
export type PlatformGpuInventoryResource =
  components["schemas"]["PlatformGpuInventoryResource"];
export type PlatformGpuDeviceResource =
  components["schemas"]["PlatformGpuDeviceResource"];
export type GpuRecommendationRequest =
  components["schemas"]["GpuRecommendationRequest"];
export type GpuRecommendationResource =
  components["schemas"]["GpuRecommendationResource"];
export type GpuSelectionRequestSchema =
  components["schemas"]["GpuSelectionRequestSchema"];
export type GpuReservationResource =
  components["schemas"]["GpuReservationResource"];
export type SessionGpuReservationRequest =
  components["schemas"]["SessionGpuReservationRequest"];
export type SessionGpuReservationResource =
  components["schemas"]["SessionGpuReservationResource"];
export type SessionGpuReservationSummary =
  components["schemas"]["SessionGpuReservationSummary"];
export type DomainSummary = components["schemas"]["DomainSummary"] & {
  source_scene_revision?: number | null;
};
export type LiveStatusResource = Omit<components["schemas"]["LiveStatus"], "domain"> & {
  domain: DomainSummary;
};
export type PlatformCapabilitiesResource =
  components["schemas"]["RuntimeCapabilityMatrix"];
export type MagneticResponseSweepResource = JsonObject & {
  schema_version: string;
};
export type TopologicalChargeResource =
  components["schemas"]["TopologicalChargeResourceV2"];
export interface TopologicalChargeQuery {
  plane?: "auto" | "xy" | "xz" | "yz";
  support?: "midplane" | "layer_profile";
  profile_samples?: "auto" | number;
  snapshot_id?: string | null;
  stage_id?: string | null;
}

export type MfmTipSpecResource =
  components["schemas"]["MfmTipSpecResource"];
export type MfmAirboxCrossCheckResource =
  components["schemas"]["MfmAirboxCrossCheckResource"];
export type MfmLiftScanStatus =
  components["schemas"]["MfmLiftScanStatus"];
export type MfmLiftScanRequest =
  components["schemas"]["MfmLiftScanRequest"];
export type MfmLiftScanResource =
  components["schemas"]["MfmLiftScanResource"];
export type StudyDynamicsResource =
  components["schemas"]["StudyDynamicsResource"];
export type StrainThermodynamicLawResource =
  components["schemas"]["StrainThermodynamicLawResource"];
export type StudyThermodynamicsResource =
  components["schemas"]["StudyThermodynamicsResource"];
export type FrequencyDomainManifestResource =
  components["schemas"]["FrequencyDomainManifestResource"];
export type FrequencyDomainJsonArtifactResource =
  components["schemas"]["FrequencyDomainJsonArtifactResource"];
export type FrequencyDomainJsonArtifactPayload =
  components["schemas"]["FrequencyDomainJsonArtifactPayload"];
export type FrequencyDomainSpectrumArtifactPayload =
  components["schemas"]["FrequencyDomainSpectrumArtifactPayload"];
export type FrequencyDomainBranchesArtifactPayload =
  components["schemas"]["FrequencyDomainBranchesArtifactPayload"];
export type FrequencyDomainFieldSweepArtifactPayload =
  components["schemas"]["FrequencyDomainFieldSweepArtifactPayload"];
export type FrequencyDomainResponseSweepArtifactPayload =
  components["schemas"]["FrequencyDomainResponseSweepArtifactPayload"];
export type FrequencyDomainFmrPeaksArtifactPayload =
  components["schemas"]["FrequencyDomainFmrPeaksArtifactPayload"];
export type FrequencyDomainTextArtifactResource =
  components["schemas"]["FrequencyDomainTextArtifactResource"];
export type ArtifactResource = components["schemas"]["ArtifactResource"];
export type AntennaFieldSolutionResource =
  components["schemas"]["AntennaFieldSolutionResource"];
export type AntennaFieldPayloadKind =
  | "conductor_positions"
  | "sample_positions"
  | "sample_topology"
  | "electric_potential_per_ampere"
  | "current_density_per_ampere"
  | "magnetic_field_per_ampere";
export type AntennaStageOutputCatalogResource =
  components["schemas"]["AntennaStageOutputCatalogResource"];
export type AntennaExternalLeadInspectionResource =
  components["schemas"]["AntennaExternalLeadInspectionResource"];
export type AntennaInspectionDisplayResource =
  components["schemas"]["AntennaInspectionDisplayResource"];
export type AntennaInspectionCurrentPayloadKind =
  | "current_center_positions"
  | "current_center_density"
  | "current_trace_positions"
  | "current_trace_density"
  | "current_snapshot";
export type AntennaInspectionPayloadKind =
  | AntennaInspectionCurrentPayloadKind
  | "bundle"
  | "sample_positions"
  | "magnetic_field"
  | "device_vertex_ids"
  | "device_potential"
  | "device_positions"
  | "device_topology";
export type AntennaInspectionManifestPayloadKind = Exclude<
  AntennaInspectionPayloadKind, "device_positions" | "device_topology" | AntennaInspectionCurrentPayloadKind
>;
export type AntennaSourceSpectrumResource =
  components["schemas"]["AntennaSourceSpectrumResource"];
export type AntennaSpectrumPayloadKind =
  | "k_u_rad_per_m"
  | "k_v_rad_per_m"
  | "amplitudes_re_im"
  | "power";
export type FrequencyDomainKPathMetadataResource =
  components["schemas"]["FrequencyDomainKPathMetadataResource"];
export type FrequencyDomainKPathSamplingResource =
  components["schemas"]["FrequencyDomainKPathSamplingResource"];
export type FrequencyDomainKPathControlPointResource =
  components["schemas"]["FrequencyDomainKPathControlPointResource"];
export type FrequencyDomainFieldResource =
  components["schemas"]["FrequencyDomainFieldResource"];
export type FrequencyDomainSweepProgressResource =
  components["schemas"]["FrequencyDomainSweepProgressResource"];
export type RealtimeCommunicationPolicy =
  components["schemas"]["RealtimeCommunicationPolicy"];
export type RealtimeCommunicationPolicyPatch =
  components["schemas"]["RealtimeCommunicationPolicyPatch"];
export type RealtimeCommunicationPolicyResource =
  components["schemas"]["RealtimeCommunicationPolicyResource"];
export type SessionErrorHistoryResource = components["schemas"]["SessionErrorHistoryResource"];
export type SessionErrorAppendRequest = components["schemas"]["SessionErrorAppendRequest"];
export type SessionErrorOccurrence = components["schemas"]["SessionErrorOccurrence"];
export type SessionErrorEntry = components["schemas"]["SessionErrorEntry"];

export type RunPerformanceResource =
  components["schemas"]["RunPerformanceResource"];
export type SolverProfileResource =
  components["schemas"]["SolverProfileResource"];
export type MaterialClass = components["schemas"]["MaterialClass"];
export type MaterialElasticSymmetry =
  components["schemas"]["MaterialElasticSymmetry"];
export type MaterialMechanicalDamping =
  components["schemas"]["MaterialMechanicalDamping"];
export type MaterialMagnetoelasticKind =
  components["schemas"]["MaterialMagnetoelasticKind"];
export type MaterialAnisotropyReference =
  components["schemas"]["MaterialAnisotropyReference"];
export type MaterialPropertiesPatchRequest =
  components["schemas"]["MaterialPropertiesPatchRequest"];
export type MaterialPatchRequest =
  components["schemas"]["MaterialPatchRequest"];
export type MaterialPropertiesResource =
  components["schemas"]["MaterialPropertiesResource"];
export type MaterialReferenceResource =
  components["schemas"]["MaterialReferenceResource"];
export type MaterialResource = components["schemas"]["MaterialResource"];
export type MagnetizationAssetPatchRequest =
  components["schemas"]["MagnetizationAssetPatchRequest"];
export type MagnetizationAssetResource =
  components["schemas"]["MagnetizationAssetResource"];
export type MeshActiveBuildResource =
  components["schemas"]["MeshActiveBuildResource"];
export type MeshBuildHistoryResource =
  components["schemas"]["MeshBuildHistoryResource"];
export type MeshCapabilitiesResource =
  components["schemas"]["MeshCapabilitiesResource"];
export type MeshCapabilityMatrixResource =
  components["schemas"]["MeshCapabilityMatrixResource"];
export type MeshFeatureCapabilityResource =
  components["schemas"]["MeshFeatureCapabilityResource"];
export type MeshHistogramBinElementsResource =
  components["schemas"]["MeshHistogramBinElementsResource"];
export type MeshHistogramBinMetric =
  | "characteristic_size"
  | "edge_length"
  | "gamma"
  | "sicn"
  | "volume";
export type MeshLastSuccessfulBuildResource =
  components["schemas"]["MeshLastSuccessfulBuildResource"];
export type MeshObjectQualityResource =
  components["schemas"]["MeshObjectQualityResource"];
export type MeshObjectReportResource =
  components["schemas"]["MeshObjectReportResource"];
export type MeshObjectSizeFieldResource =
  components["schemas"]["MeshObjectSizeFieldResource"];
export type MeshPeriodicPairsResource =
  components["schemas"]["MeshPeriodicPairsResource"];
export type PeriodicValidationStatus =
  components["schemas"]["PeriodicValidationStatus"];
export type MeshQualityGatesResource =
  components["schemas"]["MeshQualityGatesResource"];
export type MeshRealizedSizeFieldsResource =
  components["schemas"]["MeshRealizedSizeFieldsResource"];
export type MeshRegionMembershipListResource =
  components["schemas"]["MeshRegionMembershipListResource"];
export type MeshRegionMembershipResource =
  components["schemas"]["MeshRegionMembershipResource"];
export type FdmRegionMembershipResource =
  components["schemas"]["FdmRegionMembershipResource"];
export type PendingJsonResourceResult<TData> =
  | { data: TData; status: "ready" }
  | { data: null; status: "pending" };
export type MeshRegionQualityResource =
  components["schemas"]["MeshRegionQualityResource"];
export type MeshSemanticsResource =
  components["schemas"]["MeshSemanticsResource"];
export type MeshSharedDomainConfigResource =
  components["schemas"]["MeshSharedDomainConfigResource"];
export type MeshSharedDomainQualityResource =
  components["schemas"]["MeshSharedDomainQualityResource"];
export type MeshSharedDomainReportResource =
  components["schemas"]["MeshSharedDomainReportResource"];
export type MeshSummaryResource =
  components["schemas"]["MeshSummaryResource"];
export type MeshUniverseQualityResource =
  components["schemas"]["MeshUniverseQualityResource"];
export type MeshUniverseReportResource =
  components["schemas"]["MeshUniverseReportResource"];
export interface MeshObjectConfigReplaceRequest {
  config?: JsonObject | null;
  /** Scene used to resolve active CAD entity selections. */
  expected_scene_revision?: number;
  /** Mesh revision from which this replacement draft was created. */
  expected_revision?: number;
}
export interface MeshObjectConfigResource {
  config?: JsonObject | null;
  effective_config?: JsonObject | null;
  object_id: string;
  revision: number;
}
export type MeshAirboxEstimateRequest =
  components["schemas"]["MeshAirboxEstimateRequest"];
export type MeshAirboxEstimateResource =
  components["schemas"]["MeshAirboxEstimateResource"];
export interface MeshUniverseConfigReplaceRequest {
  config: JsonObject;
  /** Resource revision the draft was based on; stale values return 409. */
  expected_revision?: number;
}
export interface MeshUniverseConfigResource {
  config?: JsonObject | null;
  effective_config?: JsonObject | null;
  revision: number;
}
export interface MeshSharedDomainConfigReplaceRequest {
  config: JsonObject;
}
export type MeshSharedDomainManifestResource =
  components["schemas"]["MeshSharedDomainManifestResource"] & {
    validated_for_scene_revision?: number | null;
  };
export type CouplingListResource =
  components["schemas"]["CouplingListResource"];
export type SpinWaveGammaResource =
  components["schemas"]["SpinWaveGammaResource"];
export type DynamicStructureFactorResource =
  components["schemas"]["DynamicStructureFactorResource"];
export type AnalysisResultProductKind =
  components["schemas"]["AnalysisResultProductKind"];
export type AnalysisResultItemKind =
  components["schemas"]["AnalysisResultItemKind"];
export type AnalysisResultAxisProjection =
  components["schemas"]["AnalysisResultAxisProjection"];
export type AnalysisResultAxisValueResource =
  components["schemas"]["AnalysisResultAxisValueResource"];
export type AnalysisResultAxisResource =
  components["schemas"]["AnalysisResultAxisResource"];
export type AnalysisResultCoordinateResource =
  components["schemas"]["AnalysisResultCoordinateResource"];
export type AnalysisResultMeshRef =
  components["schemas"]["AnalysisResultMeshRef"];
export type AnalysisResultStatusFacets =
  components["schemas"]["AnalysisResultStatusFacets"];
export type AnalysisResultDatasetCapabilities =
  components["schemas"]["AnalysisResultDatasetCapabilities"];
export type AnalysisResultProjectionDescriptor =
  components["schemas"]["AnalysisResultProjectionDescriptor"];
export type AnalysisResultDefaultCursor =
  components["schemas"]["AnalysisResultDefaultCursor"];
export type AnalysisResultDatasetSummaryResource =
  components["schemas"]["AnalysisResultDatasetSummaryResource"];
export type AnalysisResultDatasetCatalogResource =
  components["schemas"]["AnalysisResultDatasetCatalogResource"];
export type AnalysisResultDatasetManifestResource =
  components["schemas"]["AnalysisResultDatasetManifestResource"];
export type AnalysisResultSampleIndexEntry =
  components["schemas"]["AnalysisResultSampleIndexEntry"];
export type AnalysisResultFieldRef =
  components["schemas"]["AnalysisResultFieldRef"];
export type AnalysisResultQualitySummary =
  components["schemas"]["AnalysisResultQualitySummary"];
export type AnalysisResultItemRelation =
  components["schemas"]["AnalysisResultItemRelation"];
export type AnalysisResultSpectralItemSummary =
  components["schemas"]["AnalysisResultSpectralItemSummary"];
export type AnalysisResultSamplePageResource =
  components["schemas"]["AnalysisResultSamplePageResource"];
export type AnalysisResultItemPageResource =
  components["schemas"]["AnalysisResultItemPageResource"];
export type AnalysisResultBranchPointResource =
  components["schemas"]["AnalysisResultBranchPointResource"];
export type AnalysisResultBranchSummaryResource =
  components["schemas"]["AnalysisResultBranchSummaryResource"];
export type AnalysisResultBranchPageResource =
  components["schemas"]["AnalysisResultBranchPageResource"];
export type AnalysisResultBranchResource =
  components["schemas"]["AnalysisResultBranchResource"];
export type AnalysisResultBranchPointPageResource =
  components["schemas"]["AnalysisResultBranchPointPageResource"];
export type AnalysisResultRelationResource =
  components["schemas"]["AnalysisResultRelationResource"];
export type AnalysisResultRelationPageResource =
  components["schemas"]["AnalysisResultRelationPageResource"];
export type AnalysisResultProjectionSelectionEntry =
  components["schemas"]["AnalysisResultProjectionSelectionEntry"];
export type AnalysisResultProjectionPoint =
  components["schemas"]["AnalysisResultProjectionPoint"];
export type AnalysisResultProjectionSeries =
  components["schemas"]["AnalysisResultProjectionSeries"];
export type AnalysisResultProjectionResource =
  components["schemas"]["AnalysisResultProjectionResource"];
export type AnalysisResultAxisValuesResource =
  components["schemas"]["AnalysisResultAxisValuesResource"];
export interface AnalysisResultPageQuery {
  cursor?: string;
  limit?: number;
  stage_id?: string;
  product_kind?: AnalysisResultProductKind;
  search?: string;
  from_si?: number;
  to_si?: number;
  sample_id?: string;
  item_kind?: AnalysisResultItemKind;
  branch_id?: string;
  status?: string;
  has_field?: boolean;
  has_fields?: boolean;
  frequency_min_hz?: number;
  frequency_max_hz?: number;
  residual_max?: number;
  sort?: string;
  [coordinate: `coordinate.${string}`]: string | undefined;
}
export type FieldDriveListResource =
  components["schemas"]["FieldDriveListResource"];
export type PhysicsGraphResource =
  components["schemas"]["PhysicsGraphResource"];
export type PhysicsGraphActivationResource =
  components["schemas"]["PhysicsGraphActivationResource"];
export type PhysicsGraphEdgeResource =
  components["schemas"]["PhysicsGraphEdgeResource"];
export type PhysicsGraphModuleResource =
  components["schemas"]["PhysicsGraphModuleResource"];
export type PhysicsGraphProvenanceResource =
  components["schemas"]["PhysicsGraphProvenanceResource"];
export type PhysicsGraphScopeResource =
  components["schemas"]["PhysicsGraphScopeResource"];
export type RegionalFieldDriveResource =
  components["schemas"]["RegionalFieldDriveResource"];
export type FieldDriveCreateRequest =
  components["schemas"]["FieldDriveCreateRequest"];
export type FieldDriveReplaceRequest =
  components["schemas"]["FieldDriveReplaceRequest"];
export type FieldDriveDeleteRequest =
  components["schemas"]["FieldDriveDeleteRequest"];
export type MaskFieldDriveListResource =
  components["schemas"]["MaskFieldDriveListResource"];
export type MaskFieldDriveResource =
  components["schemas"]["MaskFieldDriveResource"];
export type MaskFieldDriveCreateRequest =
  components["schemas"]["MaskFieldDriveCreateRequest"];
export type MaskFieldDriveReplaceRequest =
  components["schemas"]["MaskFieldDriveReplaceRequest"];
export type MaskTermResource = components["schemas"]["MaskTermResource"];
export type MaskFunctionResource =
  components["schemas"]["MaskFunctionResource"];
export type ReadyAntennaListResource =
  components["schemas"]["ReadyAntennaListResource"];
export type ReadyAntennaResource =
  components["schemas"]["ReadyAntennaResource"];
export type ReadyAntennaTermsRequest =
  components["schemas"]["ReadyAntennaTermsRequest"];
export type ReadyAntennaTermsResource =
  components["schemas"]["ReadyAntennaTermsResource"];
export type RegionListResource = components["schemas"]["RegionListResource"];
export type RegionDiagnosticsResource =
  components["schemas"]["RegionDiagnosticsResource"];
export type MaterialParameterFieldListResource =
  components["schemas"]["MaterialParameterFieldListResource"];
export type RegionPatchRequest = components["schemas"]["RegionPatchRequest"];
export type SolverEnergyCurrentResource =
  components["schemas"]["SolverEnergyCurrentResource"];
export type SolverEnergyHistoryResource =
  components["schemas"]["SolverEnergyHistoryResource"];
export type SimulationPreparationResource =
  components["schemas"]["SimulationPreparationResource"];
export type LivePreparationMaterializationRequest =
  components["schemas"]["LivePreparationMaterializationRequest"];
export type LivePreparationMaterializationResource =
  components["schemas"]["LivePreparationMaterializationResource"];
export type SolverStatusResource = components["schemas"]["SolverStatusResource"];
export type StageExecutionResource =
  components["schemas"]["StageExecutionResource"];
export type StageRecoveryResource =
  components["schemas"]["StageRecoveryResource"];
export type StageRecoveryNotice =
  components["schemas"]["StageRecoveryNotice"];
export type StageRecoveryRetryRequest =
  components["schemas"]["StageRecoveryRetryRequest"];
export type StageRecoveryRetryResource =
  components["schemas"]["StageRecoveryRetryResource"];
export type HysteresisAutoFieldEstimateSchema =
  components["schemas"]["HysteresisAutoFieldEstimateSchema"];
export type HysteresisStagePlanSchema =
  components["schemas"]["HysteresisStagePlanSchema"];
export type HysteresisStageSaturationSchema =
  components["schemas"]["HysteresisStageSaturationSchema"];
export type HysteresisProtocolSchema =
  components["schemas"]["HysteresisProtocolSchema"];
export type HysteresisOrientationSchema =
  components["schemas"]["HysteresisOrientationSchema"];
export type HysteresisSettlePipelineSchema =
  components["schemas"]["HysteresisSettlePipelineSchema"];
export type HysteresisExecutionTreeResource =
  components["schemas"]["HysteresisExecutionTreeResource"];
export type HysteresisExecutionTreeNode =
  components["schemas"]["HysteresisExecutionTreeNode"];
export type HysteresisBookmarkPointRequest =
  components["schemas"]["HysteresisBookmarkPointRequest"];
export type HysteresisBookmarkSchema =
  components["schemas"]["HysteresisBookmarkSchema"];
export type HysteresisBookmarksResource =
  components["schemas"]["HysteresisBookmarksResource"];
export type HysteresisAngularFamilyResource =
  components["schemas"]["HysteresisAngularFamilyResource"];
export type HysteresisAdaptiveRefinementResource =
  components["schemas"]["HysteresisAdaptiveRefinementResource"];
export type HysteresisBranchesResource =
  components["schemas"]["HysteresisBranchesResource"];
export type HysteresisMinorLoopsResource =
  components["schemas"]["HysteresisMinorLoopsResource"];
export type HysteresisPointsResource =
  components["schemas"]["HysteresisPointsResource"];
export type HysteresisMetricsResource =
  components["schemas"]["HysteresisMetricsResource"];
export type HysteresisReversalFieldsResource =
  components["schemas"]["HysteresisReversalFieldsResource"];
export type HysteresisSettleTraceResource =
  components["schemas"]["HysteresisSettleTraceResource"];
export type HysteresisSupervisorEventMetricsSchema =
  components["schemas"]["HysteresisSupervisorEventMetricsSchema"];
export type HysteresisSupervisorEventSchema =
  components["schemas"]["HysteresisSupervisorEventSchema"];
export type HysteresisSupervisorSummarySchema =
  components["schemas"]["HysteresisSupervisorSummarySchema"];
export type HysteresisSupervisorLogResource =
  components["schemas"]["HysteresisSupervisorLogResource"];
export type HysteresisSupervisorComparisonVariantRequest =
  components["schemas"]["HysteresisSupervisorComparisonVariantRequest"];
export type HysteresisSupervisorComparisonVariantResponse =
  components["schemas"]["HysteresisSupervisorComparisonVariantResponse"];
export type HysteresisProgressSchema =
  components["schemas"]["HysteresisProgressSchema"];
export type StudyRuntimePatchRequest =
  components["schemas"]["StudyRuntimePatchRequest"];
export type StudyRuntimeResource =
  components["schemas"]["StudyRuntimeResource"];
export type MagnetizationApplyTarget =
  | { kind: "object"; object_id: string; asset: JsonObject | null }
  | { kind: "region"; object_id: string; region_id: string; texture_override: components["schemas"]["SceneTextureOverride"] | null };

export interface MagnetizationApplyReceipt {
  operation_id: string;
  scene_revision: number;
  scopes: { object_id: string; region_id?: string | null }[];
  status: "initial_state_ready" | "initial_state_pending";
  reason?: string | null;
  prepared_initial_state?: PreparedInitialStateResource | null;
}

export type AuthoringTransactionRequest =
  | { base_revision: number; kind: "assign_study_execution"; execution_profile: ExecutionProfile; execution_layers: ExecutionRequestLayer[] }
  | { base_revision?: number | null; kind: "replace_scene"; scene: JsonObject }
  | { base_revision: number; kind: "apply_magnetization"; operation_id: string; target: MagnetizationApplyTarget }
  | (BaseAuthoringTransaction & {
      kind: "merge_patch";
      merge_patch: JsonObject;
    })
  | (BaseAuthoringTransaction & {
      asset?: JsonObject | null;
      kind: "patch_magnetization";
      magnetization_ref?: string | null;
      object_id: string;
      region_id?: string | null;
    })
  | (BaseAuthoringTransaction & ObjectGeometryPatchRequest & {
      kind: "patch_object_geometry";
      object_id: string;
    })
  | (BaseAuthoringTransaction & ObjectCreateRequest & {
      kind: "create_object";
    })
  | (BaseAuthoringTransaction & {
      kind: "create_material";
      material_class?: MaterialClass;
      source?: SceneMaterialSource | null;
      assign_to_object_id?: string | null;
      material_id: string;
      name: string;
      properties: MaterialPropertiesResource;
      references?: MaterialReferenceResource[];
    })
  | (BaseAuthoringTransaction & {
      kind: "patch_material";
      material_id: string;
      patch: MaterialPatchRequest;
    })
  | (BaseAuthoringTransaction & {
      kind: "delete_material";
      material_id: string;
    })
  | (BaseAuthoringTransaction & {
      kind: "delete_object";
      object_id: string;
    })
  | (BaseAuthoringTransaction & {
      kind: "rename_object";
      name: string;
      object_id: string;
    })
  | (BaseAuthoringTransaction & {
      kind: "commit_object_transform";
      object_id: string;
      transform: JsonObject;
    })
  | (BaseAuthoringTransaction & {
      kind: "patch_universe";
      sync_study_universe_mesh?: boolean;
      universe: JsonObject;
    })
  | (BaseAuthoringTransaction & {
      kind: "create_object_region";
      object_id: string;
      region: components["schemas"]["SceneObjectRegion"];
    })
  | (BaseAuthoringTransaction & {
      kind: "patch_object_region";
      object_id: string;
      patch: components["schemas"]["SceneObjectRegionPatch"];
      region_id: string;
    })
  | (BaseAuthoringTransaction & {
      fields: components["schemas"]["SceneMaterialParameterAssignment"][];
      kind: "patch_object_material_fields";
      object_id: string;
    })
  | (BaseAuthoringTransaction & {
      kind: "delete_object_region";
      object_id: string;
      region_id: string;
    })
  | (BaseAuthoringTransaction & {
      kind: "reorder_object_regions";
      object_id: string;
      region_ids: string[];
    })
  | (BaseAuthoringTransaction & {
      coupling: components["schemas"]["SceneCoupling"];
      kind: "create_coupling";
    })
  | (BaseAuthoringTransaction & {
      coupling_id: string;
      kind: "patch_coupling";
      patch: components["schemas"]["SceneCouplingPatch"];
    })
  | (BaseAuthoringTransaction & {
      coupling_id: string;
      kind: "delete_coupling";
    });
export interface AuthoringTransactionResponse {
  magnetization_apply?: MagnetizationApplyReceipt | null;
  committed_scene: SceneResource;
  scene_revision: number;
  transaction_kind: string;
}
export interface ObjectCreateRequest extends BaseAuthoringTransaction {
  geometry: JsonObject;
  magnetization_asset?: JsonObject | null;
  magnetization_ref?: string | null;
  material_asset?: JsonObject | null;
  material_ref?: string | null;
  name: string;
  object_id: string;
  region_name?: string | null;
  study_universe_mesh?: JsonObject | null;
  transform?: JsonObject | null;
  universe?: JsonObject | null;
}
export interface ObjectGeometryPatchRequest extends BaseAuthoringTransaction {
  geometry: JsonObject;
  transform?: JsonObject | null;
}
export interface ObjectRegionCreateRequest extends BaseAuthoringTransaction {
  region: components["schemas"]["SceneObjectRegion"];
}
export type ObjectRegionDuplicateRequest =
  components["schemas"]["ObjectRegionDuplicateRequest"];
export interface ObjectRegionPatchRequest extends BaseAuthoringTransaction {
  patch: components["schemas"]["SceneObjectRegionPatch"];
}
export type ObjectRegionReorderRequest =
  components["schemas"]["ObjectRegionReorderRequest"];
export interface ObjectInteractionPatchRequest {
  base_revision?: number | null;
  enabled?: boolean | null;
  params?: JsonObject;
  present?: boolean | null;
}
export interface ObjectInteractionResource {
  enabled: boolean;
  interaction_kind: ObjectInteractionKind | string;
  object_id: string;
  params: JsonObject;
  present: boolean;
  scene_revision: number;
}
export interface ObjectPatchRequest extends BaseAuthoringTransaction {
  absorbing_boundary?: AbsorbingBoundaryConfig | null;
  geometry?: JsonObject | null;
  magnetization_ref?: string | null;
  material_ref?: string | null;
  name?: string | null;
  notes?: string | null;
  region_name?: string | null;
  transform?: JsonObject | null;
  visible?: boolean | null;
}
export type ObjectMetricsResource = components["schemas"]["ObjectMetricsResource"];

export type SceneResource = components["schemas"]["SceneResource"];
export type FrozenSpinsCollectionResource =
  components["schemas"]["FrozenSpinsCollectionResource"];
export type FrozenSpinsDefinitionResource =
  components["schemas"]["FrozenSpinsDefinitionResource"];
export type FrozenSpinsMutationRequest =
  components["schemas"]["FrozenSpinsMutationRequest"];
export type FrozenSpinsDeleteRequest =
  components["schemas"]["FrozenSpinsDeleteRequest"];
export type FrozenSpinsPreviewRequest =
  components["schemas"]["FrozenSpinsPreviewRequest"];
export type FrozenSpinsPreviewResponse =
  components["schemas"]["FrozenSpinsPreviewResponse"];
export type FrozenSpinsPreviewActivationRequest =
  components["schemas"]["FrozenSpinsPreviewActivationRequest"];
export type FrozenSpinsPreviewActivationResponse =
  components["schemas"]["FrozenSpinsPreviewActivationResponse"];
export type FrozenSpinsRuntimeApplication =
  components["schemas"]["FrozenSpinsRuntimeApplication"];
export type FrozenSpinsSolverRuntimeStatus =
  components["schemas"]["FrozenSpinsSolverRuntimeStatus"];
export type FrozenSpinsDefinition = components["schemas"]["FrozenSpinsSchema"];
export type FrozenSpinsSelectionExpression =
  components["schemas"]["SelectionExprSchema"];
export type FrozenSpinsReferencePolicy =
  components["schemas"]["FrozenReferencePolicySchema"];
export type FrozenSpinsMembershipPolicy =
  components["schemas"]["SelectionMembershipPolicySchema"];
export type FrozenSpinsActivation =
  components["schemas"]["ConstraintActivationSchema"];
export type SelectionScalarExpression =
  components["schemas"]["SelectionScalarExprSchema"];
export type SelectionGeometryPredicate =
  components["schemas"]["SelectionGeometryPredicateSchema"];
export type SceneCurrentTransport = components["schemas"]["SceneCurrentTransport"];
export type SceneSpinTransport = components["schemas"]["SceneSpinTransport"];
export type KnownSceneCurrentTransport = components["schemas"]["KnownSceneCurrentTransport"];
export type KnownSceneSpinTransport = components["schemas"]["KnownSceneSpinTransport"];
export type SceneImpressedPotentialJump = components["schemas"]["SceneImpressedPotentialJump"];
export type SceneStructuredCurrentClosure = components["schemas"]["SceneStructuredCurrentClosure"];
export type SceneStructuredCurrentDrive = components["schemas"]["SceneStructuredCurrentDrive"];
export type SceneStructuredCurrentSourceCut = components["schemas"]["SceneStructuredCurrentSourceCut"];
export type SceneStructuredCutPlane = components["schemas"]["SceneStructuredCutPlane"];
export type SceneSpinTorque = components["schemas"]["SceneSpinTorque"];
export type SceneOerstedField = components["schemas"]["SceneOerstedField"];
export type CurrentTransportListResource = components["schemas"]["CurrentTransportListResource"];
export type CurrentTransportMutationRequest = components["schemas"]["CurrentTransportMutationRequest"];
export type CurrentTransportCommitResource = components["schemas"]["CurrentTransportCommitResource"];
export type SpinTransportListResource = components["schemas"]["SpinTransportListResource"];
export type SpinTransportMutationRequest = components["schemas"]["SpinTransportMutationRequest"];
export type SpinTransportCommitResource = components["schemas"]["SpinTransportCommitResource"];
export type SpinInterfaceListResource = components["schemas"]["SpinInterfaceListResource"];
export type TransportValidationRequest = components["schemas"]["TransportValidationRequest"];
export type TransportValidationResponse = components["schemas"]["TransportValidationResponse"];
export type TransportAuthoringCapabilityMap = components["schemas"]["TransportAuthoringCapabilityMap"];
export type SpinTorqueListResource = components["schemas"]["SpinTorqueListResource"];
export type SpinTorqueMutationRequest = components["schemas"]["SpinTorqueMutationRequest"];
export type SpinTorqueCommitResource = components["schemas"]["SpinTorqueCommitResource"];
export type OerstedFieldListResource = components["schemas"]["OerstedFieldListResource"];
export type OerstedFieldMutationRequest = components["schemas"]["OerstedFieldMutationRequest"];
export type OerstedFieldCommitResource = components["schemas"]["OerstedFieldCommitResource"];
export type SpinAuthoringDeleteRequest = components["schemas"]["SpinAuthoringDeleteRequest"];
export type KnownSceneTunnelBarrier = components["schemas"]["KnownSceneTunnelBarrier"];
export type SceneTunnelBarrier = components["schemas"]["SceneTunnelBarrier"];
export type SceneTunnelBarrierFormulation = components["schemas"]["SceneTunnelBarrierFormulation"];
export type TunnelBarrierListResource = components["schemas"]["TunnelBarrierListResource"];
export type TunnelBarrierMutationRequest = components["schemas"]["TunnelBarrierMutationRequest"];
export type TunnelBarrierCommitResource = components["schemas"]["TunnelBarrierCommitResource"];
export type KnownSceneExchangeBiasInterface = components["schemas"]["KnownSceneExchangeBiasInterface"];
export type SceneExchangeBiasInterface = components["schemas"]["SceneExchangeBiasInterface"];
export type SceneExchangeBiasAfModel = components["schemas"]["SceneExchangeBiasAfModel"];
export type ExchangeBiasListResource = components["schemas"]["ExchangeBiasListResource"];
export type ExchangeBiasMutationRequest = components["schemas"]["ExchangeBiasMutationRequest"];
export type ExchangeBiasCommitResource = components["schemas"]["ExchangeBiasCommitResource"];
export type KnownSceneInterfacialAnisotropy = components["schemas"]["KnownSceneInterfacialAnisotropy"];
export type SceneInterfacialAnisotropy = components["schemas"]["SceneInterfacialAnisotropy"];
export type InterfacialAnisotropyListResource = components["schemas"]["InterfacialAnisotropyListResource"];
export type InterfacialAnisotropyMutationRequest = components["schemas"]["InterfacialAnisotropyMutationRequest"];
export type InterfacialAnisotropyCommitResource = components["schemas"]["InterfacialAnisotropyCommitResource"];
export type KnownSceneExternalCircuit = components["schemas"]["KnownSceneExternalCircuit"];
export type SceneExternalCircuit = components["schemas"]["SceneExternalCircuit"];
export type SceneExternalCircuitTopology = components["schemas"]["SceneExternalCircuitTopology"];
export type ExternalCircuitListResource = components["schemas"]["ExternalCircuitListResource"];
export type ExternalCircuitMutationRequest = components["schemas"]["ExternalCircuitMutationRequest"];
export type ExternalCircuitCommitResource = components["schemas"]["ExternalCircuitCommitResource"];
export type MtjAuthoringDeleteRequest = components["schemas"]["MtjAuthoringDeleteRequest"];
export type MtjAuthoringOperation = components["schemas"]["MtjAuthoringOperation"];
export type MtjValidationCandidate = components["schemas"]["MtjValidationCandidate"];
export type MtjValidationIssue = components["schemas"]["MtjValidationIssue"];
export type MtjValidationRequest = components["schemas"]["MtjValidationRequest"];
export type MtjValidationResponse = components["schemas"]["MtjValidationResponse"];
export type MtjAuthoringCapability = components["schemas"]["MtjAuthoringCapability"];
export type MtjAuthoringCapabilityMap = components["schemas"]["MtjAuthoringCapabilityMap"];
export type MtjIvSweepPointSchema = components["schemas"]["MtjIvSweepPointSchema"];
export type MtjIvSweepResource = components["schemas"]["MtjIvSweepResource"];
export type MtjBiasCurrentSweepPointSchema = components["schemas"]["MtjBiasCurrentSweepPointSchema"];
export type MtjBiasCurrentSweepResource = components["schemas"]["MtjBiasCurrentSweepResource"];
export type MtjSpinDiodeSweepPointSchema = components["schemas"]["MtjSpinDiodeSweepPointSchema"];
export type MtjRfFrequencySweepResource = components["schemas"]["MtjRfFrequencySweepResource"];
export type MtjSweepExecutionProvenanceSchema = components["schemas"]["MtjSweepExecutionProvenanceSchema"];
export type MtjSweepManifestSchema = components["schemas"]["MtjSweepManifestSchema"];
export type MtjSpatialFftPointSummary = components["schemas"]["MtjSpatialFftPointSummary"];
export type MtjSpatialFftMetadataResource = components["schemas"]["MtjSpatialFftMetadataResource"];
export interface MtjSpatialFftQuery {
  frequency_hz?: number;
  point_index?: number;
  source_component?: "mx" | "my" | "mz" | "amplitude";
  window_function?: "hann" | "rectangular";
}
export interface DecodedSpatialFftField {
  amplitudes: Float64Array;
  grid: [number, number, number];
  nComp: 2;
  phasesRad: Float64Array;
  pointCount: number;
  quantityId: string;
}
export type RuntimeCommandPrecondition =
  components["schemas"]["RuntimeCommandPrecondition"] & {
    // Pending managed OpenAPI export.
    current_run?: { kind: "none" } | { kind: "run"; run_id: string };
    domain_generation_id?: string;
  };
export type RuntimeCommandTarget =
  components["schemas"]["RuntimeCommandTarget"];
export type ScalarWindowResource = components["schemas"]["ScalarWindow"];
export interface ScalarWindowQuery {
  columns?: readonly string[];
  limit?: number;
  sinceRevision?: number;
  tail?: boolean;
}
export type TableRowsResource = components["schemas"]["TableRowsResource"];
export type TableColumnMeta = components["schemas"]["TableColumnMeta"];
export type TableListResource = components["schemas"]["TableListResource"];
export type TableResource = components["schemas"]["TableResource"];
export type TableSeriesResponseMetadata = StudyResultSeriesIdentity | null | undefined;
export interface TableRowsQuery {
  columns?: readonly string[];
  cursor?: number;
  decimation?: "minmax_lttb" | "none";
  fromRow?: number;
  fromT?: number;
  includeTail?: boolean;
  limit?: number;
  targetPoints?: number;
  toRow?: number;
  toT?: number;
}
export type SessionExportRequest =
  components["schemas"]["SessionExportRequest"];
// The intersections cover fields added in `crates/fullmag-api/src/types.rs`
// (revision-bound canonical export) until the OpenAPI artifacts are
// regenerated with `pnpm run generate:api`; they are no-ops afterwards.
export type ScriptSyncRequest = components["schemas"]["ScriptSyncRequest"] & {
  expected_scene_revision?: number | null;
};
/** `not_checked` unless the exported script was actually lowered and compared. */
export type ScriptExportFidelity = "not_checked" | (string & {});
export type ScriptSyncResponse = components["schemas"]["ScriptSyncResponse"] & {
  source?: string | null;
  scene_revision?: number | null;
  fidelity?: ScriptExportFidelity;
};
export type ScriptSourceResponse = components["schemas"]["ScriptSourceResponse"];
export type DslSchemaResource = components["schemas"]["DslSchema"];
export type ScriptAnalysisResource = components["schemas"]["ScriptAnalysis"];
export type ScriptAnalyzeRequest = components["schemas"]["ScriptAnalyzeRequest"];
export type ScriptAnalyzeResponse = components["schemas"]["ScriptAnalyzeResponse"];
export type ScriptBindRequest = components["schemas"]["ScriptBindRequest"];
export type ScriptBindResponse = components["schemas"]["ScriptBindResponse"];
export type ScriptPatchRequest = components["schemas"]["ScriptPatchRequest"];
export type ScriptPatchResponse = components["schemas"]["ScriptPatchResponse"];
export type ScriptExecutionConsent = components["schemas"]["ScriptExecutionConsent"];
export type ScriptApplyRequest = components["schemas"]["ScriptApplyRequest"];
export type ScriptApplyResponse = components["schemas"]["ScriptApplyResponse"];
export type ScriptSaveTarget = components["schemas"]["ScriptSaveTarget"];
export type ScriptSaveRequest = components["schemas"]["ScriptSaveRequest"];
export type ScriptSaveResponse = components["schemas"]["ScriptSaveResponse"];
export type ScriptDiskConflictErrorPayload = components["schemas"]["ScriptDiskConflictError"];
export type ScriptRestoreRequest = components["schemas"]["ScriptRestoreRequest"];
export type ScriptRestoreResponse = components["schemas"]["ScriptRestoreResponse"];
export type ScriptEntityBindingResource = components["schemas"]["ScriptEntityBinding"];
export type ScriptDiskWritePolicy = components["schemas"]["DiskWritePolicy"];
export type DeleteImpactPreviewResource = components["schemas"]["DeleteImpactPreview"];
export type DeleteReferenceHitResource = components["schemas"]["DeleteReferenceHit"];
export type SurgicalPatchResultResource = components["schemas"]["SurgicalPatchResult"];
export type ProposedTargetPath = components["schemas"]["ProposedTargetPath"];
export type SessionExportResponse =
  components["schemas"]["SessionExportResponse"];
export type SessionImportCommitRequest =
  components["schemas"]["SessionImportCommitRequest"];
export type SessionImportCommitResponse =
  components["schemas"]["SessionImportCommitResponse"];
export type SessionImportInspectRequest =
  components["schemas"]["SessionImportInspectRequest"];
export type SessionImportInspectResponse =
  components["schemas"]["SessionImportInspectResponse"];
export type ProjectCreateRequest =
  components["schemas"]["ProjectCreateRequest"];
export type ProjectArchiveRequest =
  components["schemas"]["ProjectArchiveRequest"];
export type ProjectAuthoringUpdateRequest =
  components["schemas"]["ProjectAuthoringUpdateRequest"];
export type ProjectDocumentResource =
  components["schemas"]["ProjectDocumentResource"];
export type ProjectFromScriptRequest =
  components["schemas"]["ProjectFromScriptRequest"];
export type ProjectFromScriptResource =
  components["schemas"]["ProjectFromScriptResource"];
export type ProjectFromScriptLimitConsent =
  components["schemas"]["ProjectFromScriptLimitConsent"];
export type ProjectFromScriptLimitConsentAction =
  components["schemas"]["ProjectFromScriptLimitConsentAction"];
export type ProjectFromScriptLimitGateResource =
  components["schemas"]["ProjectFromScriptLimitGateResource"];
export type ProjectScriptImportResource =
  components["schemas"]["ProjectScriptImportResource"];
export type ScriptFidelityResource =
  components["schemas"]["ScriptFidelityResource"];
export type ProjectRunSubmitRequest =
  components["schemas"]["ProjectRunSubmitRequest"];
export type ProjectRunSubmitResource =
  components["schemas"]["ProjectRunSubmitResource"];
export type ProjectRunMaterializationResource =
  components["schemas"]["ProjectRunMaterializationResource"];
export type ProjectRunResource = components["schemas"]["ProjectRunResource"];
export type ProjectRunListQuery = components["schemas"]["ProjectRunListQuery"];
export type ProjectRunListResource = components["schemas"]["ProjectRunListResource"];
export type ProjectBatchSubmitRequest = components["schemas"]["ProjectBatchSubmitRequest"];
export type ProjectBatchSubmitResource = components["schemas"]["ProjectBatchSubmitResource"];
export type ProjectBatchListQuery = components["schemas"]["ProjectBatchListQuery"];
export type ProjectBatchListResource = components["schemas"]["ProjectBatchListResource"];
export type ProjectBatchSummaryResource = components["schemas"]["ProjectBatchSummaryResource"];
export type ProjectBatchCommandAction = components["schemas"]["ProjectBatchCommandAction"];
export type ProjectBatchCommandRequest = components["schemas"]["ProjectBatchCommandRequest"];
export type ProjectBatchCommandResource = components["schemas"]["ProjectBatchCommandResource"];
export type ProjectBatchAxisSummaryResource = components["schemas"]["ProjectBatchAxisSummaryResource"];
export type ProjectBatchCasesQuery = components["schemas"]["ProjectBatchCasesQuery"];
export type ProjectBatchCasesResource = components["schemas"]["ProjectBatchCasesResource"];
export type ProjectBatchCaseSummaryResource = components["schemas"]["ProjectBatchCaseSummaryResource"];
export type ProjectRunTaskCancellationRequest =
  components["schemas"]["ProjectRunTaskCancellationRequest"];
export type ProjectRunTaskCancellationResource =
  components["schemas"]["ProjectRunTaskCancellationResource"];
export type ProjectRunTaskRetryRequest =
  components["schemas"]["ProjectRunTaskRetryRequest"];
export type ProjectRunTaskRetryResource =
  components["schemas"]["ProjectRunTaskRetryResource"];
export type SolutionSetDiscoveryPageResource =
  components["schemas"]["SolutionSetDiscoveryPageResource"];
export type SolutionSetDiscoveryPageQuery =
  components["schemas"]["SolutionSetDiscoveryPageQuery"];
export type SolutionSetResource =
  components["schemas"]["SolutionSetResource"];
export type SolutionSetMemberResource =
  components["schemas"]["SolutionSetMemberResource"];
export type SolutionSetArtifactResource =
  components["schemas"]["SolutionSetArtifactResource"];
export type SolutionSetMemberPageResource =
  components["schemas"]["SolutionSetMemberPageResource"];
export type SolutionSetArtifactPageResource =
  components["schemas"]["SolutionSetArtifactPageResource"];
export type SolutionSetMemberPageQuery =
  components["schemas"]["SolutionSetMemberPageQuery"];
export type SolutionSetArtifactPageQuery =
  components["schemas"]["SolutionSetArtifactPageQuery"];
export type SolutionScalarResource =
  components["schemas"]["SolutionScalarResource"];
export type SolutionSetRevision = Extract<SolutionSetResource["revision"], string>;
export type MaterializedDatasetResource =
  components["schemas"]["MaterializedDatasetResource"];
export type MaterializedDatasetSliceEnvelopeResource =
  components["schemas"]["MaterializedDatasetSliceEnvelopeResource"];
export type SavedFieldGeometryResource =
  components["schemas"]["SavedFieldGeometryResource"];
export type SavedFieldGeometryQuery =
  components["schemas"]["SavedFieldGeometryQuery"];
export type SavedAntennaGeometrySourceContextResource =
  components["schemas"]["SavedAntennaGeometrySourceContextResource"];
export type ObservationFrameListQuery =
  components["schemas"]["ObservationFrameListQuery"];
export type ObservationFrameListResource =
  components["schemas"]["ObservationFrameListResource"];
export type ObservationFrameResource =
  components["schemas"]["ObservationFrameResource"];
type GeneratedStructuredCommandRequest =
  components["schemas"]["StructuredCommandRequest"];
type RuntimeCommandIntent = components["schemas"]["RuntimeCommandIntent"];
type MeshBuildCommandRequest = RuntimeCommandIntent & {
  kind: "mesh_build";
  mesh_options?: JsonObject | null;
  mesh_reason?: string | null;
  mesh_target?: components["schemas"]["MeshCommandTarget"] | null;
};
type FdmGridRefreshCommandRequest = RuntimeCommandIntent & {
  kind: "fdm_grid_refresh";
  mesh_options?: JsonObject | null;
};
/** Pending managed OpenAPI export from schemas/commands.rs. */
export type RuntimeStageInitialStateRequest =
  | { kind: "default_for_target" }
  | { kind: "authored_initial_state"; source:
      | { kind: "study"; scene_revision: number }
      | { kind: "stage"; stage_id: string; scene_revision: number }
      | { kind: "prepared"; scene_revision: number; initial_state_revision: number; publication_id: string }
    }
  | { kind: "latest_compatible_state" }
  | {
      kind: "stage_result";
      run_id: string;
      step_id: string;
      case_id: string;
      artifact_id: string;
      content_sha256: string;
      allow_stale_model?: boolean;
    };

/** Pending managed OpenAPI export from schemas/stage_results.rs. */
export interface StudyStageResult {
  project_id: string;
  study_id: string;
  source: StudyResultSeriesIdentity;
  authored_stage_id?: string;
  artifact_id: string;
  artifact_sha256: string;
  codec_id: string;
  codec_version: string;
  accepted_at: string;
  authored_relation: "matching_authored_input" | "authored_input_changed" | "stage_absent" | "authoring_unavailable";
  domain_relation?: "matching_published_layout" | "different_published_layout" | "unavailable";
  predecessor_relation?:
    | "newer_different_output"
    | "earlier_predecessor_changed"
    | "newer_same_output"
    | "no_later_matching_input"
    | "not_applicable"
    | "unavailable";
  supports_magnetization_input: boolean;
  completion?: StudyResultCompletion;
  initial_state?: StudyResultInitialState;
}

export interface StudyResultCompletion {
  converged?: boolean;
  reason?: components["schemas"]["StageStopReason"];
  metric_kind?: components["schemas"]["StageMetricKind"];
  metric_unit?: components["schemas"]["StageMetricUnit"];
  metric_name?: string;
  metric_value?: number;
  threshold?: number;
}

export interface StudyResultInitialState {
  source:
    | { kind: "authored"; reference: string }
    | { kind: "prepared"; publication_id: string; artifact_id: string; content_sha256: string }
    | {
        kind: "stage_result";
        run_id: string;
        step_id: string;
        case_id: string;
        artifact_id: string;
        content_sha256: string;
        selection: "predecessor" | "selected_result" | "latest_compatible" | "pinned_result";
      };
  reset_scopes: { object_id: string; region_id?: string }[];
}

export interface StudyResultSeriesIdentity {
  run_id: string;
  task_id: string;
  step_id: string;
  case_id: string;
  attempt_id: string;
  ownership_epoch: number;
}

export interface StudyResultGridGeometry {
  grid_cells: [number, number, number];
  origin_m: [number, number, number];
  cell_size_m: [number, number, number];
}

export interface StudyResultLayerGeometry extends StudyResultGridGeometry {
  layer_id: string;
  object_id: string;
  value_offset: number;
  value_count: number;
}

export type StudyResultGeometry =
  | (StudyResultGridGeometry & { kind: "fdm" })
  | { kind: "fdm_multilayer"; layers: StudyResultLayerGeometry[] }
  | { kind: "fem"; node_count: number; element_count: number };

export interface StudyResultStateResource {
  project_id: string;
  source: StudyResultSeriesIdentity;
  artifact_id: string;
  artifact_sha256: string;
  step: number;
  time_s: number;
  sample_count: number;
  domain_generation_id: string;
  topology_fingerprint: string;
  geometry: StudyResultGeometry;
  support_available: boolean;
}

export interface StudyResultScalarWindow {
  series: StudyResultSeriesIdentity;
  artifact_id: string;
  content_sha256: string;
  coverage: "solver_series" | "terminal_sample";
  total_rows: number;
  next_start?: number | null;
  columns: string[];
  rows: number[][];
}

export interface StudyStageResultsResource {
  revision: string;
  project_id: string;
  scene_revision: number | null;
  authored_input_sha256: string | null;
  authored_stage_ids: string[];
  results: StudyStageResult[];
  next_cursor: string | null;
}

export interface StudyStageResultsQuery {
  stage_id?: string;
  run_id?: string;
  cursor?: string;
  limit?: number;
}

/** Exact authored-stage requests use the captured settings and state policy. */
type AuthoredPhysicalStageCommandRequest = Omit<
  Extract<GeneratedStructuredCommandRequest, { kind: "run" | "relax" }>,
  "target" | "until_seconds" | "initial_state"
> & {
  initial_state: RuntimeStageInitialStateRequest;
  target: Extract<RuntimeCommandTarget, { kind: "stage_id" }>;
  until_seconds?: never;
};
export type StructuredCommandRequest =
  | Exclude<
      GeneratedStructuredCommandRequest,
      { kind: "mesh_build" } | { kind: "fdm_grid_refresh" }
    >
  | MeshBuildCommandRequest
  | FdmGridRefreshCommandRequest
  | AuthoredPhysicalStageCommandRequest;
export type UniversePatchRequest = components["schemas"]["UniversePatchRequest"];
export type UniverseResource = components["schemas"]["UniverseResource"];
/** Pending managed export: schemas/visualization_state.rs tensor and planar serde fields. */
type VisualizationStyleOverride = components["schemas"]["VisualizationTargetStyleOverride"] & {
  tensor_projection?: string | null;
};
type VisualizationOverride = Omit<components["schemas"]["VisualizationOverrideState"], "style"> & {
  style?: VisualizationStyleOverride | null;
};
type VisualizationTargetEntry = Omit<components["schemas"]["VisualizationTargetRegistryEntry"], "settings" | "override"> & {
  settings: components["schemas"]["VisualizationResolvedTargetSettings"] & { tensor_projection?: string | null };
  override?: VisualizationOverride | null;
};
type VisualizationTargets = Omit<components["schemas"]["VisualizationTargetRegistryState"], "airbox" | "objects" | "parts"> & {
  airbox: VisualizationTargetEntry;
  objects: VisualizationTargetEntry[];
  parts: VisualizationTargetEntry[];
};
type PlanarFieldComponent = components["schemas"]["PlanarFieldComponent"] | import("./tensorFieldProjection").TensorProjectionToken;
export type PlanarFieldOverlayState = Omit<components["schemas"]["PlanarFieldOverlayState"], "component"> & {
  component: PlanarFieldComponent;
};
export type PlanarCropState = components["schemas"]["PlanarCropState"];
export type PlanarLayerModel = components["schemas"]["PlanarLayerModel"];
export type PlanarProbeNodeResource = components["schemas"]["PlanarProbeNodeResource"];
type PlanarVisualizationPatch = Omit<components["schemas"]["PlanarVisualizationPatch"], "component" | "field_overlays"> & {
  field_overlays?: PlanarFieldOverlayState[] | null;
  component?: PlanarFieldComponent | null;
};
export type VisualizationStatePatch = Omit<components["schemas"]["VisualizationStatePatch"], "overrides" | "planar"> & {
  overrides?: VisualizationOverride[] | null;
  planar?: PlanarVisualizationPatch | null;
};
export type DisplaySelection = components["schemas"]["DisplaySelection"];
export type VisualizationStateResource = Omit<components["schemas"]["VisualizationStateResource"], "overrides" | "targets" | "planar"> & {
  overrides: VisualizationOverride[];
  targets?: VisualizationTargets;
  planar?: Omit<components["schemas"]["PlanarVisualizationState"], "component" | "field_overlays"> & {
    component: PlanarFieldComponent;
    field_overlays?: PlanarFieldOverlayState[];
  };
};
export type ModeCompositionDatasetPatch =
  components["schemas"]["ModeCompositionDatasetPatch"];
export type EigenModeResourceRef =
  components["schemas"]["EigenModeResourceRef"];
export type ModeCompositionLayer =
  components["schemas"]["ModeCompositionLayer"];
export type ModeCompositionLifecycle =
  components["schemas"]["ModeCompositionLifecycle"];
export type ModeCompositionOperation =
  components["schemas"]["ModeCompositionOperation"];
export type ModeCompositionPatch =
  components["schemas"]["ModeCompositionPatch"];
export type ModeCompositionPhaseClock =
  components["schemas"]["ModeCompositionPhaseClock"];
export type ModeCompositionResource =
  components["schemas"]["ModeCompositionResource"];
export type ModeFieldComponent = components["schemas"]["ModeFieldComponent"];
export type ModeFieldNormalization =
  components["schemas"]["ModeFieldNormalization"];
export type ModeFieldRepresentation =
  components["schemas"]["ModeFieldRepresentation"];
export type ModeLayerAnimation = components["schemas"]["ModeLayerAnimation"];
export type ModeLayerAppearance = components["schemas"]["ModeLayerAppearance"];
export type VisualizationClientAckEntry =
  components["schemas"]["VisualizationClientAckEntry"];
export type VisualizationClientAckRequest =
  components["schemas"]["VisualizationClientAckRequest"];
export type VisualizationClientAckResource =
  components["schemas"]["VisualizationClientAckResource"];

export type HysteresisPointSchema = components["schemas"]["HysteresisPointSchema"];
export type HysteresisAdaptiveRefinementCandidateSchema =
  components["schemas"]["HysteresisAdaptiveRefinementCandidateSchema"];
export type HysteresisAdaptiveRefinementSchema =
  components["schemas"]["HysteresisAdaptiveRefinementSchema"];
export type HysteresisBranchSchema = components["schemas"]["HysteresisBranchSchema"];
export type HysteresisMinorLoopSchema =
  components["schemas"]["HysteresisMinorLoopSchema"];
export type HysteresisMetricsSchema = components["schemas"]["HysteresisMetricsSchema"];
export type HysteresisSaturationResultSchema =
  components["schemas"]["HysteresisSaturationResultSchema"];
export type HysteresisSaturationResource =
  components["schemas"]["HysteresisSaturationResource"];
export type HysteresisSettleTraceEntrySchema =
  components["schemas"]["HysteresisSettleTraceEntrySchema"];

export interface FieldVectorIdentityIssue {
  field: string;
  headerValue: number | string | null;
  payloadValue: number | string | null;
}

export interface FieldVectorResponseMetadata {
  carrierId?: string | null;
  carrierRevision?: string | null;
  carrierDigest?: string | null;
  component: string | null;
  domainGenerationId: string | null;
  artifactGenerationId?: string | null;
  encoding: string | null;
  fieldIndexing: string | null;
  fieldGenerationId?: string | null;
  preparedObservationFrameId?: string;
  fieldRevision: string | null;
  identityIssues: FieldVectorIdentityIssue[];
  meshTopologyHash: string | null;
  nComp: number | null;
  nodeIndexCount: number | null;
  pointCount: number | null;
  quantityId: string | null;
  scopeId: string | null;
  scopeKind: string | null;
  sourceId?: string | null;
  sourceKind?: string | null;
  sourceRevision?: string | null;
  snapshotId: string | null;
  stageId?: string | null;
  phaseRad?: number | null;
  view?: string | null;
  valueCount: number | null;
}

export type PendingBinaryResourceResult = FieldVectorPendingResponse & {
  etag: string | null;
  status: "pending";
};

type PendingBinaryResourceFor<TMetadata> =
  Extract<TMetadata, FieldVectorResponseMetadata> extends never
    ? never
    : PendingBinaryResourceResult;

type ReadyBinaryResourceResult<TData, TMetadata> = {
      byteLength: number;
      contentRange?: string | null;
      data: TData;
      etag: string | null;
      status: "ready";
    } & (unknown extends TMetadata
      ? { responseMetadata?: TMetadata }
      : { responseMetadata: TMetadata });

export type BinaryResourceResult<TData, TMetadata = unknown> =
  | ReadyBinaryResourceResult<TData, TMetadata>
  | PendingBinaryResourceFor<TMetadata>
  | {
      etag: string | null;
      status: "not-applicable";
    }
  | {
      etag: string | null;
      status: "not-modified";
    };

export interface RequestOptions {
  /**
   * Optional explicit session ID override for `/v2/sessions/current/...` paths
   * so atomic multi-session activation can populate a new slot before switching
   * the global active session in the UI.
   */
  sessionId?: string;
  /**
   * Canonical session, scientific epoch and request_scope_epoch identity used for
   * coalescing and the x-fullmag-session-scope HTTP precondition header.
   * It is never serialized into URLs.
   */
  sessionScopeKey?: string;
  signal?: AbortSignal;
  /**
   * Optional per-request client timeout in milliseconds. Set to `0` to disable
   * the automatic client deadline for a request.
   */
  timeoutMs?: number;
  /**
   * Optional Fetch Priority API hint (`"low"` for background polls/telemetry,
   * `"high"` for user-initiated actions).
   */
  priority?: "high" | "low" | "auto";
  /**
   * Lets the request outlive the page (`fetch` keepalive). Only small JSON
   * PATCH writes support it: browsers cap keepalive bodies at 64 KiB.
   */
  keepalive?: boolean;
}

export interface BinaryRequestOptions extends RequestOptions {
  /** Opt into verified edge samples only for consumers of FMMT v3. */
  preferFemMidpoints?: boolean;
  /** Optional hard body cap enforced while reading, before binary decoding. */
  maxResponseBytes?: number;
  etag?: string | null;
  range?: string | null;
}

export function isOptionalObjectInteractionKind(
  kind: ObjectInteractionKind,
): boolean {
  return (
    kind === "interfacial_dmi" ||
    kind === "bulk_dmi" ||
    kind === "uniaxial_anisotropy" ||
    kind === "cubic_anisotropy" ||
    kind === "elasticity" ||
    kind === "magnetoelastic"
  );
}

export type OutputStorageDefaultsResource = components["schemas"]["OutputStorageDefaultsResource"];
export type ExecutionProfileCatalogResource = components["schemas"]["ExecutionProfileCatalogResource"];
export type ComputePreviewRequest = components["schemas"]["ComputePreviewRequest"];
export type ExecutionRequestLayer = components["schemas"]["ExecutionLayerSchema"];
export type ComputePreviewResource = components["schemas"]["ComputePreviewResource"];
export type ComputeNodesResource = components["schemas"]["ComputeNodesResource"];
export type ComputeNodesState = components["schemas"]["ComputeNodesState"];
export type ComputeNodePolicyResource = components["schemas"]["ComputeNodePolicyResource"];
export type ComputeNodePolicyUpdateRequest = components["schemas"]["ComputeNodePolicyUpdateRequest"];
export type ExecutionProfileVersionResource = components["schemas"]["ExecutionProfileVersionResource"];
export type ExecutionProfile = ExecutionProfileVersionResource["profile"];
export type PublishExecutionProfileRequest = components["schemas"]["PublishExecutionProfileRequest"];
export type PublishExecutionProfileResource = components["schemas"]["PublishExecutionProfileResource"];
export type ExecutionProfileCatalogQuery = NonNullable<paths["/v2/platform/compute/profiles"]["get"]["parameters"]["query"]>;
export type OutputStorageDefaultsRequest = components["schemas"]["OutputStorageDefaultsRequest"];
export type OutputStorageSettings = components["schemas"]["OutputStorageSettingsSchema"];

/** Query shape of the workspace item list, whose legacy response remains runtime-validated. */
export interface WorkspaceItemsQuery {
  readonly kind?: "all" | "project" | "script" | "result";
  readonly sort?: "last_used" | "name" | "modified" | "use_count";
  readonly search?: string;
  readonly limit?: number;
  readonly includeMissing?: boolean;
}

export type WorkspaceDraft = components["schemas"]["WorkspaceDraft"];
export type WorkspaceDraftList = components["schemas"]["WorkspaceDraftList"];
export type WorkspaceDraftRestored = components["schemas"]["WorkspaceDraftRestored"];
export type WorkspaceArchivedResult = components["schemas"]["WorkspaceArchivedResult"];
export type WorkspaceArchivedResultList = components["schemas"]["WorkspaceArchivedResultList"];
export type WorkspaceItem = components["schemas"]["WorkspaceItem"];

export interface WorkspaceRootWire {
  readonly path: string;
  readonly kinds: readonly string[];
  readonly recursive: boolean;
  readonly enabled: boolean;
}

export type ImportedSourceSurfaceResource = components["schemas"]["ImportedSourceSurfaceResource"];
export type ImportedSourceSurfaceQuery = components["schemas"]["ImportedSourceSurfaceQuery"];

export type MaterialLibraryResource = components["schemas"]["MaterialLibraryResource"];
export type MaterialLibraryMutationResource = components["schemas"]["MaterialLibraryMutationResource"];
export type MaterialLibraryEntryResource = components["schemas"]["MaterialLibraryEntryResource"];
export type MaterialLibraryWriteRequest = components["schemas"]["MaterialLibraryWriteRequest"];
export type MaterialLibraryUpdateRequest = components["schemas"]["MaterialLibraryUpdateRequest"];
export type MaterialLibraryDeleteRequest = components["schemas"]["MaterialLibraryDeleteRequest"];
export type MaterialLibraryDeleteResource = components["schemas"]["MaterialLibraryDeleteResource"];
export type SceneMaterialSource = components["schemas"]["SceneMaterialSource"];
export type PublishedMaterialVersion = components["schemas"]["PublishedMaterialVersion"];
export type MaterialVersionPublishRequest = components["schemas"]["MaterialVersionPublishRequest"];
export type MaterialVersionUpdateRequest = components["schemas"]["MaterialVersionUpdateRequest"];
export type MaterialVersionMutationResource = components["schemas"]["MaterialVersionMutationResource"];
export type SceneMaterialResource = components["schemas"]["SceneMaterialResource"];

export type SavedPlanarQuery = components["schemas"]["SavedPlanarQuery"];
export type SavedPlanarResource = components["schemas"]["SavedPlanarResource"];

export type WorkspaceLimitsResource = components["schemas"]["WorkspaceLimitsResource"];
export type WorkspaceLimitsPatch = components["schemas"]["WorkspaceLimitsPatch"];
export type WorkspaceLimitChange = components["schemas"]["WorkspaceLimitChange"];
export type LimitApprovalResource = components["schemas"]["LimitApprovalResource"];
export type LimitDecisionRequest = components["schemas"]["LimitDecisionRequest"];

// ── Remote mode, server filesystem, server projects, and session files ────────

export type ServerDeploymentMode = components["schemas"]["ServerDeploymentMode"];
export type PublicRuntimeContextResource =
  components["schemas"]["PublicRuntimeContextResource"];
export type RuntimeContextCapabilities =
  components["schemas"]["RuntimeContextCapabilities"];
export type RuntimeContextResource = components["schemas"]["RuntimeContextResource"];

export type ServerFsRootKind = components["schemas"]["ServerFsRootKind"];
export type ServerFsRootResource = components["schemas"]["ServerFsRootResource"];
export type ServerFsRootsResponse = components["schemas"]["ServerFsRootsResponse"];
export type ServerFsEntryKind = components["schemas"]["ServerFsEntryKind"];
export type ServerFsEntryResource = components["schemas"]["ServerFsEntryResource"];
export type ServerFsBrowseResponse = components["schemas"]["ServerFsBrowseResponse"];
export type ServerFsMkdirRequest = components["schemas"]["ServerFsMkdirRequest"];
export type ServerFsRenameRequest = components["schemas"]["ServerFsRenameRequest"];
export type ServerFsDeleteResponse = components["schemas"]["ServerFsDeleteResponse"];
export type ServerFsReadResponse = components["schemas"]["ServerFsReadResponse"];
export type ServerFsUploadResponse = components["schemas"]["ServerFsUploadResponse"];
export type ServerFsUploadedFileResource =
  components["schemas"]["ServerFsUploadedFileResource"];

export type WorkspaceItemContentResource =
  components["schemas"]["WorkspaceItemContentResource"];

export type ServerProjectDocumentMode =
  components["schemas"]["ServerProjectDocumentMode"];
export type ServerProjectDocumentResource =
  components["schemas"]["ServerProjectDocumentResource"];
export type ServerProjectOpenPathRequest =
  components["schemas"]["ServerProjectOpenPathRequest"];
export type ServerProjectDownloadQuery =
  components["schemas"]["ServerProjectDownloadQuery"];
export type ServerProjectUploadResponse =
  components["schemas"]["ServerProjectUploadResponse"];
export type ProjectServerSaveRequest =
  components["schemas"]["ProjectServerSaveRequest"];
export type ProjectServerSaveResource =
  components["schemas"]["ProjectServerSaveResource"];
export type ProjectServerSaveDurabilityResource =
  components["schemas"]["ProjectServerSaveDurabilityResource"];
export type ProjectServerRecordOutcomeRequest =
  components["schemas"]["ProjectServerRecordOutcomeRequest"];
export type ProjectOutcomePreviewInput =
  components["schemas"]["ProjectOutcomePreviewInput"];
export type SessionArchiveRequiresImportErrorResource =
  components["schemas"]["SessionArchiveRequiresImportErrorResource"];

export type StagedSessionImportUploadResponse =
  components["schemas"]["StagedSessionImportUploadResponse"];
export type SessionImportFromPathInspectRequest =
  components["schemas"]["SessionImportFromPathInspectRequest"];
export type SessionImportFromPathCommitRequest =
  components["schemas"]["SessionImportFromPathCommitRequest"];

export type SessionFileEntryResource =
  components["schemas"]["SessionFileEntryResource"];
export type SessionFileListResource =
  components["schemas"]["SessionFileListResource"];
export type SessionFileMkdirRequest =
  components["schemas"]["SessionFileMkdirRequest"];
export type SessionFileRenameRequest =
  components["schemas"]["SessionFileRenameRequest"];
export type SessionFileDeleteResponse =
  components["schemas"]["SessionFileDeleteResponse"];
export type SessionFileReadResponse =
  components["schemas"]["SessionFileReadResponse"];
export type SessionFileUploadResponse =
  components["schemas"]["SessionFileUploadResponse"];
export type SessionUploadedFileResource =
  components["schemas"]["SessionUploadedFileResource"];

export type SessionAssetImportFromSessionRequest =
  components["schemas"]["SessionAssetImportFromSessionRequest"];
export type SessionAssetImportFromSessionResponse =
  components["schemas"]["SessionAssetImportFromSessionResponse"];

export type ScriptSaveAsRequest = components["schemas"]["ScriptSaveAsRequest"];
export type ScriptSaveAsResponse = components["schemas"]["ScriptSaveAsResponse"];

export type UploadConflictPolicy =
  | "fail"
  | "reject"
  | "auto_rename"
  | "overwrite"
  | "error"
  | "rename";

export function normalizeUploadConflictPolicy(
  policy: UploadConflictPolicy | undefined,
): "fail" | "auto_rename" | "overwrite" | undefined {
  if (!policy) return undefined;
  switch (policy) {
    case "error":
    case "reject":
    case "fail":
      return "fail";
    case "rename":
    case "auto_rename":
      return "auto_rename";
    case "overwrite":
      return "overwrite";
  }
}

export interface UploadProgressEvent {
  readonly loaded: number;
  readonly total: number | null;
  readonly fraction: number | null;
}

export interface StreamingUploadOptions {
  readonly signal?: AbortSignal;
  readonly sessionScopeKey?: string | null;
  readonly onProgress?: (event: UploadProgressEvent) => void;
}

export interface StreamingUploadHandle<T> {
  readonly promise: Promise<T>;
  abort(): void;
}

export interface ServerFsRootsQuery {
  readonly session_id?: string | null;
}

export interface ServerFsBrowseQuery {
  readonly path?: string;
  readonly include_hidden?: boolean;
  readonly filter_ext?: string | readonly string[];
  readonly session_id?: string | null;
}

export interface ServerFsDeleteQuery {
  readonly path: string;
  readonly recursive?: boolean;
}

export interface ServerFsReadQuery {
  readonly path: string;
  readonly max_bytes?: number;
}

export interface ServerFsUploadOptions extends StreamingUploadOptions {
  readonly targetDir: string;
  readonly conflictPolicy?: UploadConflictPolicy;
}

export interface SessionFileUploadOptions extends StreamingUploadOptions {
  readonly targetDir?: string;
  readonly conflictPolicy?: UploadConflictPolicy;
}

export interface ServerProjectUploadOptions extends StreamingUploadOptions {
  readonly targetDir?: string;
  readonly open?: boolean;
  readonly conflictPolicy?: UploadConflictPolicy;
}

export interface BinaryDownloadOptions extends RequestOptions {
  readonly fallbackFileName?: string;
}

export interface DeleteSessionOptions extends RequestOptions {
  readonly purgeFiles?: boolean;
}

type QueueOperation = paths["/v2/platform/microlab/queue"]["post"];
type GeneratedMicroLabCommand = QueueOperation["requestBody"]["content"]["application/json"];
type GeneratedMicroLabQueueReply = QueueOperation["responses"][200]["content"]["application/json"];

export interface MicroLabCancelReply {
  operation: "cancel";
  cancelled?: boolean;
  task_id?: number;
  status?: string;
  message?: string | null;
}

export interface MicroLabCancelJobReply {
  operation: "cancel_job";
  cancelled?: boolean;
  job_id?: number;
  status?: string;
  message?: string | null;
}

export interface MicroLabTaskDetailsReply {
  operation: "details";
  task_id: number;
  status: string;
  state_reason?: string | null;
  exit_code?: number | null;
  error_summary?: string | null;
  error_details?: string | null;
  stdout_tail?: string | null;
  stderr_tail?: string | null;
  started_at_ms?: number | null;
  ended_at_ms?: number | null;
}

export interface MicroLabConnectSessionReply {
  operation: "connect_session";
  slurm_job_id: string;
  base_url: string;
  token: string;
}

export interface MicroLabLogReply {
  operation: "log";
  target: "session" | "task";
  id: number;
  slurm_job_id: string | null;
  diagnostic: string;
  stdout: string;
  stderr: string;
  truncated: boolean;
}

export interface MicroLabCatalogActivity {
  id: number;
  temporary_engine?: boolean;
  mode: "remote" | "remote-controlled" | "headless";
  name: string;
  status: string;
  project_id: number | null;
  partition: string;
  slurm_job_id: string | null;
  created_at: string | null;
  submitted_at: string | null;
  started_at: string | null;
  finished_at: string | null;
  expires_at: string | null;
  time_limit: string;
  retry_count: number;
  next_retry_at: string | null;
  error_code: string | null;
  exit_code: number | null;
}

export type MicroLabCommand =
  | GeneratedMicroLabCommand
  | { operation: "connect_session"; job_id: number; slurm_job_id: string }
  | { operation: "log"; target: "session" | "task"; id: number; slurm_job_id: string | null }
  | { operation: "cancel"; task_id: number }
  | { operation: "cancel_job"; job_id: number }
  | { operation: "details"; task_id: number };

export type MicroLabQueueReply =
  | (GeneratedMicroLabQueueReply extends infer R
      ? R extends { operation: "catalog" }
        ? R & { activity?: readonly MicroLabCatalogActivity[] }
        : R
      : never)
  | MicroLabConnectSessionReply
  | MicroLabLogReply
  | MicroLabCancelReply
  | MicroLabCancelJobReply
  | MicroLabTaskDetailsReply;

export type MicroLabChunkRequest = paths["/v2/platform/microlab/chunk"]["post"]["requestBody"]["content"]["application/json"];

export type MicroLabPoolPartition = "proxima" | "proxima-cpu" | "standard";
export type MicroLabRequestedDevice = "auto" | "gpu" | "cpu";
export type MicroLabPoolFailurePolicy = "continue_independent" | "stop_on_first_error";
export type MicroLabPoolStatus =
  | "provisioning"
  | "running"
  | "paused"
  | "completed"
  | "failed"
  | "cancelled";
export type MicroLabPoolShardStatusKind =
  | "queued"
  | "running"
  | "completed"
  | "failed"
  | "cancelled";
export type MicroLabPoolControlAction = "pause" | "resume" | "cancel";

export interface MicroLabPoolInputFile {
  readonly remote_name: string;
  readonly local_path?: string;
  readonly content_utf8?: string;
  readonly content_base64?: string;
  readonly expected_sha256?: string;
}

export type MicroLabShardArtifactCarrySpec = components["schemas"]["ShardArtifactCarrySpec"];

export interface MicroLabPoolTaskSpec {
  readonly shard_id: string;
  readonly label: string;
  readonly script_source: string;
  readonly input_files?: readonly MicroLabPoolInputFile[];
  readonly parameters?: Record<string, unknown>;
  readonly depends_on_shards?: readonly string[];
  readonly carry_artifacts_from?: readonly MicroLabShardArtifactCarrySpec[];
}

export interface MicroLabCreatePoolRequest {
  readonly name: string;
  readonly project_id: number;
  readonly partition: MicroLabPoolPartition;
  readonly max_workers: number;
  readonly num_cpus: number;
  readonly memory_gb: number;
  readonly time_limit: string;
  readonly requested_device: MicroLabRequestedDevice;
  readonly failure_policy?: MicroLabPoolFailurePolicy;
  readonly output_directory?: string;
  readonly shared_files?: readonly MicroLabPoolInputFile[];
  readonly tasks: readonly MicroLabPoolTaskSpec[];
}

export interface MicroLabPoolOutputFile {
  readonly path: string;
  readonly size: number;
  readonly sha256?: string;
}

export interface MicroLabPoolWorkerStatus {
  readonly slot: number;
  readonly task_id?: number;
  readonly status: string;
  readonly current_shard_id?: string;
  readonly last_error?: string;
}

export interface MicroLabPoolShardStatus {
  readonly shard_id: string;
  readonly label: string;
  readonly status: MicroLabPoolShardStatusKind;
  readonly worker_task_id?: number;
  readonly attempts: number;
  readonly started_at_ms?: number;
  readonly ended_at_ms?: number;
  readonly elapsed_ms?: number;
  readonly resolved_execution?: unknown;
  readonly output_files: readonly MicroLabPoolOutputFile[];
  readonly error_summary?: string;
  readonly error_details?: string;
}

export interface MicroLabPoolSummary {
  readonly pool_id: string;
  readonly name: string;
  readonly status: MicroLabPoolStatus;
  readonly project_id: number;
  readonly partition: MicroLabPoolPartition;
  readonly requested_device: MicroLabRequestedDevice;
  readonly failure_policy?: MicroLabPoolFailurePolicy;
  readonly max_workers: number;
  readonly num_cpus: number;
  readonly memory_gb: number;
  readonly time_limit: string;
  readonly total_tasks: number;
  readonly completed_tasks: number;
  readonly running_tasks: number;
  readonly failed_tasks: number;
  readonly queued_tasks: number;
  readonly output_directory: string;
  readonly created_at_ms: number;
  readonly updated_at_ms: number;
  readonly ended_at_ms?: number;
}

export interface MicroLabListPoolsResource {
  readonly pools: readonly MicroLabPoolSummary[];
}

export interface MicroLabPoolDetail extends MicroLabPoolSummary {
  readonly workers: readonly MicroLabPoolWorkerStatus[];
  readonly shards: readonly MicroLabPoolShardStatus[];
}

export type SweepStatePolicyKind = components["schemas"]["SweepStatePolicyKind"];
export type SweepInvalidationScope = components["schemas"]["SweepInvalidationScope"];
export type SubmitStudySweepDagRequest = components["schemas"]["SubmitStudySweepDagRequest"];
export type StudySweepDagPlanPreview = components["schemas"]["StudySweepDagPlanPreview"];
export type PilotSizingEstimate = components["schemas"]["PilotSizingEstimate"];
export type RetryStudySweepCasesRequest = components["schemas"]["RetryStudySweepCasesRequest"];
export type StudySweepDagRunResponse = Omit<
  components["schemas"]["StudySweepDagRunResponse"],
  "pool"
> & {
  readonly pool: MicroLabPoolDetail;
};

export type EngineTarget = "local" | "pcss_reserved" | "pcss_per_compute" | "pcss_runner";
export type LocalExecutionLane = "auto" | "fdm_cpu" | "fdm_gpu" | "fem_cpu" | "fem_gpu";
export type TransferMode = "smart_sync" | "full_mirror" | "metadata_only";
export type StageFamilyId =
  | "domain_mesh_aux"
  | "equilibrium_time"
  | "spectral_modal_nonlinear"
  | "sweeps_macro";

export interface StageFamilyDescriptor {
  readonly group_id: StageFamilyId;
  readonly label: string;
  readonly description: string;
}

export interface ComputeStageCatalogEntry {
  readonly stage_kind: string;
  readonly display_name: string;
  readonly group_id: StageFamilyId;
  readonly supports_pool: boolean;
  readonly sequential_only: boolean;
  readonly recommended_hybrid_target: EngineTarget;
  readonly description: string;
  readonly handoff_artifacts: readonly string[];
}

export interface PipelineInputNodeEntry {
  readonly stage_kind: string;
  readonly display_name: string;
  readonly role: string;
}

export interface ComputeStageRoutingCatalog {
  readonly schema_version: string;
  readonly groups: readonly StageFamilyDescriptor[];
  readonly compute_stages: readonly ComputeStageCatalogEntry[];
  readonly pipeline_input_nodes: readonly PipelineInputNodeEntry[];
  readonly reserved_duration_presets_minutes: readonly number[];
  readonly min_reserved_minutes: number;
  readonly max_reserved_minutes: number;
}

export type MicroLabMpiMode = "pcss_per_compute" | "pcss_reserved" | "pcss_runner" | "headless" | "remote-controlled" | "remote" | "pool";

export interface PcssEngineDefaults {
  readonly cpu_mpi?: {
    readonly mode?: MicroLabMpiMode;
    readonly nodes: number;
    readonly ranks_per_node: number;
    readonly fabric: "infiniband_required";
  };
  readonly project_id?: number;
  readonly partition: MicroLabPoolPartition;
  readonly requested_device: MicroLabRequestedDevice;
  readonly num_cpus: number;
  readonly memory_gb: number;
  readonly reserved_duration_minutes: number;
  readonly idle_auto_release_minutes: number;
  readonly pool_max_workers: number;
  readonly per_compute_time_limit: string;
  readonly failure_policy: MicroLabPoolFailurePolicy;
  readonly share_reservation_across_projects: boolean;
  readonly non_blocking_per_compute: boolean;
  readonly output_directory?: string;
}

export interface RemoteEnginePolicy {
  readonly runner_id?: string;
  readonly continue_run_id?: string;
  readonly default_target: EngineTarget;
  readonly local_lane: LocalExecutionLane;
  readonly transfer_mode: TransferMode;
  readonly stage_kind_routes: Record<string, EngineTarget>;
  readonly stage_overrides: Record<string, EngineTarget>;
  readonly stage_override_session_id?: string;
  readonly pcss_defaults: PcssEngineDefaults;
}

export type ReservationStatus =
  | "provisioning"
  | "ready"
  | "busy"
  | "detached"
  | "releasing"
  | "released"
  | "failed";

export interface ReservedEngineLease {
  readonly reservation_id: string;
  readonly task_id?: number;
  readonly name: string;
  readonly project_id: number | null;
  readonly attached_workspace_project_id?: string;
  readonly partition: MicroLabPoolPartition;
  readonly requested_device: MicroLabRequestedDevice;
  readonly resolved_execution?: unknown;
  readonly num_cpus: number;
  readonly memory_gb: number;
  readonly duration_minutes: number;
  readonly time_limit: string;
  readonly idle_auto_release_minutes: number;
  readonly status: ReservationStatus;
  readonly worker_host_summary?: string;
  readonly cached_assets_count: number;
  readonly cached_bytes: number;
  readonly jwt_auto_refresh_ready: boolean;
  readonly warnings: readonly string[];
  readonly last_error?: string;
  readonly created_at_ms: number;
  readonly ready_at_ms?: number;
  readonly expires_at_ms?: number;
  readonly last_activity_ms?: number;
  readonly updated_at_ms: number;
}

export interface RemoteEngineCacheStats {
  readonly entries: number;
  readonly total_bytes: number;
  readonly hit_count: number;
  readonly saved_bytes: number;
}

export interface RemoteEngineAuthPreflight {
  readonly signed_in: boolean;
  readonly username?: string;
  readonly host_token_saved: boolean;
  readonly jwt_expires_at_ms?: number;
  readonly multi_day_safe: boolean;
}

export type HybridRunStatus = "planned" | "running" | "cancelling" | "completed" | "failed" | "cancelled";
export type HybridStageStatus =
  | "pending"
  | "provisioning"
  | "syncing"
  | "running"
  | "completed"
  | "failed"
  | "cancelled";
export type HandoffDirection =
  | "local_to_local"
  | "local_to_remote"
  | "remote_to_remote_same_worker"
  | "remote_to_remote_via_local"
  | "remote_to_local";

export interface StageHandoffPlan {
  readonly from_stage_id: string;
  readonly to_stage_id: string;
  readonly direction: HandoffDirection;
  readonly transport_channel: string;
  readonly artifacts: readonly string[];
  readonly estimated_transfer_bytes: number;
  readonly zero_home_bounce: boolean;
}

export interface HybridRunSummary {
  readonly current_stage_status?: HybridStageStatus;
  readonly runner_id?: string;
  readonly run_id: string;
  readonly name: string;
  readonly workspace_project_id?: string;
  readonly status: HybridRunStatus;
  readonly recovery?: "resume_or_stop" | "confirm_stop";
  readonly transfer_mode: TransferMode;
  readonly total_stages: number;
  readonly completed_stages: number;
  readonly failed_stages: number;
  readonly output_directory: string;
  readonly created_at_ms: number;
  readonly updated_at_ms: number;
  readonly ended_at_ms?: number;
}

export interface HybridStageExecution {
  readonly stage_index: number;
  readonly stage_id: string;
  readonly label: string;
  readonly stage_kind: string;
  readonly resolved_target: EngineTarget;
  readonly status: HybridStageStatus;
  readonly planned_workers: number;
  readonly worker_task_ids?: readonly number[];
  readonly checkpoint_path?: string;
  readonly cache_hits: number;
  readonly uploaded_bytes: number;
  readonly downloaded_bytes: number;
  readonly resolved_execution?: unknown;
  readonly output_files: readonly MicroLabPoolOutputFile[];
  readonly error_summary?: string;
  readonly started_at_ms?: number;
  readonly ended_at_ms?: number;
}

export interface HybridRunDetail {
  readonly runner_id?: string;
  readonly run_id: string;
  readonly name: string;
  readonly workspace_project_id?: string;
  readonly project_id?: number;
  readonly reservation_id?: string;
  readonly status: HybridRunStatus;
  readonly recovery?: "resume_or_stop" | "confirm_stop";
  readonly transfer_mode: TransferMode;
  readonly output_directory: string;
  readonly stages: readonly HybridStageExecution[];
  readonly handoffs: readonly StageHandoffPlan[];
  readonly created_at_ms: number;
  readonly updated_at_ms: number;
  readonly ended_at_ms?: number;
}

export interface RemoteEngineStateResource {
  readonly locked_sessions?: readonly string[];
  readonly session_policies?: Readonly<Record<string, RemoteEnginePolicy>>;
  readonly schema_version: string;
  readonly policy: RemoteEnginePolicy;
  readonly reservations: readonly ReservedEngineLease[];
  readonly runs: readonly HybridRunSummary[];
  readonly cache_stats: RemoteEngineCacheStats;
  readonly auth_preflight: RemoteEngineAuthPreflight;
  readonly canonical_python_snippet: string;
}

export interface CreateReservationRequest {
  readonly request_id?: string;
  readonly name: string;
  readonly project_id?: number | null;
  readonly workspace_project_id?: string;
  readonly partition: MicroLabPoolPartition;
  readonly requested_device: MicroLabRequestedDevice;
  readonly num_cpus: number;
  readonly memory_gb: number;
  readonly duration_minutes: number;
  readonly idle_auto_release_minutes?: number;
}

export type ReservationControlAction = "attach" | "detach" | "release";

export interface ReservationControlRequest {
  readonly action: ReservationControlAction;
  readonly workspace_project_id?: string;
  readonly assets?: readonly MicroLabPoolInputFile[];
}

export interface PlanStageInput {
  readonly stage_id: string;
  readonly label: string;
  readonly stage_kind: string;
  readonly target_override?: EngineTarget;
  readonly sweep_points?: number;
  readonly estimated_output_bytes?: number;
  readonly input_asset_sha256s?: readonly string[];
}

export interface PlanDagRequest {
  readonly workspace_project_id?: string;
  readonly reservation_id?: string;
  readonly stages: readonly PlanStageInput[];
}

export interface PlannedStageNode {
  readonly stage_id: string;
  readonly label: string;
  readonly stage_kind: string;
  readonly resolved_target: EngineTarget;
  readonly source: "stage_override" | "stage_kind_policy" | "default_policy";
  readonly supports_pool: boolean;
  readonly planned_workers: number;
  readonly requested_device: string;
  readonly resolved_lane_label: string;
}

export interface HybridExecutionPlan {
  readonly cpu_mpi_allocation?: NonNullable<PcssEngineDefaults["cpu_mpi"]> & {
    readonly schema: "fullmag.microlab.cpu_mpi.v1";
    readonly threads_per_rank: number;
    readonly memory_mib_per_node: number;
  };
  readonly ready: boolean;
  readonly blockers: readonly string[];
  readonly warnings: readonly string[];
  readonly stages: readonly PlannedStageNode[];
  readonly handoffs: readonly StageHandoffPlan[];
  readonly total_estimated_upload_bytes: number;
  readonly total_estimated_download_bytes: number;
  readonly cache_saved_bytes: number;
}

export interface CreateHybridRunStageInput {
  readonly stage_id: string;
  readonly label: string;
  readonly stage_kind: string;
  readonly target_override?: EngineTarget;
  readonly script_source: string;
  readonly max_workers?: number;
  readonly input_assets?: readonly MicroLabPoolInputFile[];
}

export interface CreateHybridRunRequest {
  readonly name: string;
  readonly workspace_project_id?: string;
  readonly project_id?: number;
  readonly reservation_id?: string;
  readonly output_directory?: string;
  readonly transfer_mode?: TransferMode;
  readonly shared_assets?: readonly MicroLabPoolInputFile[];
  readonly stages?: readonly CreateHybridRunStageInput[];
  readonly current_study?: {
    readonly session_id: string;
    readonly scene_revision: number;
    readonly request_id: string;
  };
  readonly expected_policy?: RemoteEnginePolicy;
}

export type HybridRunControlAction = "cancel" | "resume_from_failed_stage";

export type ParametricCubeManifestResource =
  components["schemas"]["ParametricCubeManifestResponse"];
export type ParametricCubeAxisSummary =
  components["schemas"]["ParametricCubeAxisSummary"];
export type ParametricCubeNominalMeshSummary =
  components["schemas"]["ParametricCubeNominalMeshSummary"];
export type ParametricCubeCaseExecutionSummary =
  components["schemas"]["ParametricCubeCaseExecutionSummary"];
export type ParametricModeFieldKind =
  components["schemas"]["ParametricModeFieldKind"];
export type ParametricModeFieldView = components["schemas"]["ModeFieldView"];
export type ModeFieldOmittedByRetentionErrorPayload =
  components["schemas"]["ModeFieldOmittedByRetentionError"];
export type StaleEigenModeMeshErrorPayload =
  components["schemas"]["StaleEigenModeMeshError"];
export type ParametricCubeModeFieldConflictErrorPayload =
  components["schemas"]["ParametricCubeModeFieldConflictError"];

export interface ParametricCubeRunScope {
  readonly runId: string;
  readonly folderPath?: string;
  readonly projectId?: string;
}

export interface ParametricModeFieldQuery {
  readonly case_index: number;
  readonly field_kind?: ParametricModeFieldKind;
  readonly k_index?: number;
  readonly mode_index?: number;
  readonly view?: ParametricModeFieldView;
  readonly phase_rad?: number;
  readonly expected_topology_fingerprint?: string;
}

export interface ParametricCubeModeFieldMetadata {
  readonly topologyHash: string | null;
}

export type { DecodedParametricCube } from "../../shared/codecs/parametricCubeCodec";

// ── Magnetic Textures & Topological Excitation Spectroscopy / PPTX Report DTOs ─

export type TextureQualityReasonCodeV2 =
  | "ok"
  | "under_resolved"
  | "ambiguous"
  | "edge_clipped"
  | "missing_frame"
  | "unsupported_geometry"
  | "insufficient_sampling"
  | "insufficient_reference"
  | "not_identifiable";

export type TextureStoragePolicyV2 = "tracks" | "replayable" | "transient_buffer";

export interface TextureExecutionProvenanceV2 {
  readonly requested_execution: string;
  readonly resolved_execution: string;
  readonly discretization: "fdm" | "fem" | "unknown";
  readonly analysis_device: "cpu" | "gpu" | "unknown";
  readonly field_revision?: string | number | null;
  readonly mesh_revision?: string | number | null;
  readonly python_script?: string | null;
}

export interface TextureMonitorSummaryV2 {
  readonly subscription_id?: string | null;
  readonly status?: string;
  readonly warnings?: readonly string[];
  readonly support?: Readonly<Record<string, unknown>> | null;
  readonly texture_family?: "auto" | "vortex" | "skyrmion" | "lattice";
  readonly requested_analysis_device?: "cpu" | "gpu" | "auto";
  readonly monitor_id: string;
  readonly name: string;
  readonly stage_id?: string | null;
  readonly object_id?: string | null;
  readonly plane: "xy" | "xz" | "yz";
  readonly slice_coordinate_m?: number | null;
  readonly every_s: number;
  readonly storage_policy: string;
  readonly latest_frame_id?: string | null;
  readonly latest_sequence: number;
  readonly latest_time_s?: number | null;
  readonly lag_frames: number;
  readonly dropped_frames: number;
  readonly gap_count: number;
  readonly active_track_count: number;
}

export interface TextureLiveStatusResourceV2 {
  readonly revision: number;
  readonly session_id?: string | null;
  readonly ownership_epoch?: string | number | null;
  readonly run_id?: string | null;
  readonly monitors: readonly TextureMonitorSummaryV2[];
  readonly capabilities: {
    readonly live_tracking: boolean;
    readonly replayable_storage: boolean;
    readonly analysis_devices: readonly ("cpu" | "gpu")[];
  };
}

export interface TextureStudyResultIdentityV2 {
  readonly project_id: string;
  readonly run_id: string;
  readonly task_id: string;
  readonly step_id: string;
  readonly case_id: string;
  readonly attempt_id: string;
  readonly ownership_epoch: number;
  readonly artifact_id: string;
  readonly artifact_sha256: string;
}

export type TextureJobSourceSpecV2 =
  | { readonly kind: "study_result"; readonly identity: TextureStudyResultIdentityV2 }
  | {
      readonly kind: "active_session";
      readonly stage_id?: string | null;
      readonly monitor_id?: string | null;
      readonly expected_scene_revision?: number | null;
      readonly expected_field_revision?: number | null;
    }
  | {
      readonly kind: "saved_run";
      readonly run_id: string;
      readonly stage_id?: string | null;
      readonly dataset_id?: string | null;
      readonly expected_dataset_revision?: string | null;
    }
  | {
      readonly kind: "artifact_path";
      readonly path: string;
      readonly stage_id?: string | null;
      readonly dataset_id?: string | null;
    };

export interface TextureLiveSubscriptionRequestV2 {
  readonly storage_policy?: "preview" | "tracks" | "replayable";
  readonly stage_id?: string | null;
  readonly config?: Readonly<Record<string, unknown>> | null;
  readonly monitor_id?: string | null;
  readonly object_id?: string | null;
  readonly plane?: "xy" | "xz" | "yz";
  readonly slice_coordinate_m?: number | null;
  readonly max_trail_samples?: number;
  readonly support?: Readonly<Record<string, unknown>> | null;
  readonly texture_family?: "auto" | "vortex" | "skyrmion" | "lattice";
  readonly analysis_device?: "cpu" | "gpu" | "auto";
}

export interface TextureLiveSubscriptionResourceV2 {
  readonly subscription_id: string;
  readonly monitor_id: string;
  readonly revision: number;
  readonly created_at_iso?: string;
}

export interface TextureDetectionWireV2 {
  readonly detection_id: string;
  readonly object_id?: string | null;
  readonly texture_class: string;
  readonly center_m: readonly [number, number];
  readonly center_method: string;
  readonly q_local: number | null;
  readonly winding: number | null;
  readonly polarity: -1 | 0 | 1 | null;
  readonly circulation: -1 | 0 | 1 | null;
  readonly helicity_rad: number | null;
  readonly radius_m: number | null;
  readonly axes_m?: readonly [number, number] | null;
  readonly orientation_rad?: number | null;
  readonly uncertainty_m?: number | null;
  readonly quality_code: TextureQualityReasonCodeV2;
}

export interface TextureTrackSampleWireV2 {
  readonly analysis_id?: string;
  readonly track_id: string;
  readonly segment_id: string;
  readonly frame_id: string;
  readonly detection_id: string | null;
  readonly sequence?: number;
  readonly time_s: number;
  readonly wrapped_m: readonly [number, number] | null;
  readonly unwrapped_m?: readonly [number, number] | null;
  readonly image_shift?: readonly [number, number] | null;
  readonly velocity_m_s?: readonly [number, number] | null;
  readonly polarity?: -1 | 0 | 1 | null;
  readonly q_local?: number | null;
  readonly radius_m?: number | null;
  readonly association_cost?: number | null;
  readonly ambiguity_margin?: number | null;
  readonly quality_code?: TextureQualityReasonCodeV2;
}

export type TextureEventKindV2 =
  | "birth"
  | "exit_roi"
  | "edge_escape"
  | "annihilation_candidate"
  | "polarity_switch"
  | "pair_creation"
  | "pair_annihilation"
  | "merged_detection"
  | "lost";

export interface TextureEventWireV2 {
  readonly event_id: string;
  readonly kind: TextureEventKindV2;
  readonly status: "candidate" | "confirmed" | "unresolved";
  readonly t_begin_s: number;
  readonly t_end_s: number;
  readonly before_ids: readonly string[];
  readonly after_ids: readonly string[];
  readonly confidence?: number | null;
  readonly reason_codes: readonly string[];
}

export interface TextureSupportWireV2 {
  readonly object_id?: string | null;
  readonly plane: "xy" | "xz" | "yz";
  readonly origin_m: readonly [number, number, number];
  readonly u_axis?: readonly [number, number, number];
  readonly v_axis?: readonly [number, number, number];
  readonly normal?: readonly [number, number, number];
  readonly slice_offset_m?: number;
  readonly cell_size_m?: readonly [number, number] | null;
  readonly periodic_axes?: readonly ("u" | "v")[];
  readonly periodic_bounds_uv_m?: readonly [number, number, number, number] | null;
}

export interface TextureLiveFrameResourceV2 {
  readonly monitor_id: string;
  readonly frame_id: string;
  readonly revision: number;
  readonly sequence: number;
  readonly source_step: number;
  readonly source_time_s: number;
  readonly field_revision?: string | number | null;
  readonly mesh_revision?: string | number | null;
  readonly support: TextureSupportWireV2;
  readonly detections: readonly TextureDetectionWireV2[];
  readonly track_samples: readonly TextureTrackSampleWireV2[];
  readonly events: readonly TextureEventWireV2[];
  readonly overlay_block_id?: string | null;
  readonly field_available: boolean;
}

export type TextureAnalysisJobOperationV2 =
  | "detect"
  | "track"
  | "lattice"
  | "collective"
  | "waveguide"
  | "classify_modes"
  | "thiele_fit"
  | "bicoherence_3ms";

export interface TextureAnalysisJobRequestV2 {
  readonly operation: TextureAnalysisJobOperationV2;
  readonly source?: TextureJobSourceSpecV2 | null;
  readonly reference_source?: TextureJobSourceSpecV2 | null;
  readonly object_id?: string | null;
  readonly support?: Readonly<Record<string, unknown>> | null;
  readonly phasor_convention?: "exp_plus_i_omega_t" | "exp_minus_i_omega_t" | null;
  readonly run_id?: string | null;
  readonly stage_id?: string | null;
  readonly dataset_id?: string | null;
  readonly folder_path?: string | null;
  readonly trajectory_path?: string | null;
  readonly analysis_device?: "cpu" | "gpu" | "auto";
  readonly parameters?: Readonly<Record<string, unknown>>;
}

export interface TextureAnalysisJobAcceptedV2 {
  readonly job_id: string;
  readonly operation: TextureAnalysisJobOperationV2;
  readonly status: "queued" | "running" | "completed";
  readonly result_id?: string | null;
  readonly cache_hit?: boolean;
}

export interface TextureAnalysisJobStatusResourceV2 {
  readonly job_id: string;
  readonly operation: TextureAnalysisJobOperationV2;
  readonly status: "queued" | "running" | "completed" | "cancelled" | "failed";
  readonly progress_fraction?: number | null;
  readonly result_id?: string | null;
  readonly error_code?: string | null;
  readonly error_message?: string | null;
  readonly warnings?: readonly string[];
}

export interface TopologicalModeRecordWireV2 {
  readonly source_kind?: "modal_eigen" | "driven_response" | "spatial_fft" | "phase_reconstruction" | null;
  readonly mode_id: string;
  readonly frequency_hz: number;
  readonly n_r: number;
  readonly m: number;
  readonly m_lab_plus?: number | null;
  readonly m_lab_minus?: number | null;
  readonly n_z: number | null;
  readonly rotary_sense: "ccw" | "cw" | "standing" | "radial" | "hybrid";
  readonly purity: number;
  readonly rotary_asymmetry: number;
  readonly classification_confidence: number;
  readonly classification_status:
    | "classified"
    | "hybrid_unclassified"
    | "under_resolved"
    | "unsupported";
  readonly core_localization_eta: number;
  readonly top_harmonics: readonly { readonly m: number; readonly weight: number }[];
  readonly radial_nodes_m: readonly number[];
  readonly rf_coupling?: {
    readonly eta_x: number;
    readonly eta_y: number;
    readonly eta_z: number;
    readonly eta_plus: number;
    readonly eta_minus: number;
  } | null;
  readonly ellipticity_factor?: number | null;
  readonly alpha_eff?: number | null;
  readonly quality_factor?: number | null;
  readonly veff_ratio?: number | null;
  readonly krein_symplectic_norm?: number | null;
  readonly radial_profile?: {
    readonly r_m: readonly number[];
    readonly c_re: readonly number[];
    readonly c_im: readonly number[];
    readonly c_abs: readonly number[];
  } | null;
}

export interface TopologicalModeClassificationRequestV2 {
  readonly run_id?: string | null;
  readonly folder_path?: string | null;
  readonly trajectory_path?: string | null;
  readonly stage_id?: string | null;
  readonly dataset_id?: string | null;
  readonly drive_y_stage_id?: string | null;
  readonly susceptibility_tensor_dataset_id?: string | null;
  readonly phasor_convention?: "exp_plus_i_omega_t" | "exp_minus_i_omega_t";
  readonly center_mode?: "auto_core" | "manual";
  readonly center_xy_m?: readonly [number, number] | null;
  readonly r_min_m?: number;
  readonly r_max_m?: number;
  readonly m_max?: number;
  readonly n_r?: number;
  readonly n_phi?: number;
  readonly projection?: "tangent_psi" | "mz";
  readonly purity_threshold?: number;
  readonly standing_asymmetry_threshold?: number;
  readonly radial_node_noise_rel?: number;
  readonly z_mode?: "midplane" | "mean" | "profile_nz";
  readonly include_profiles?: boolean;
}

export interface TopologicalModeClassificationResourceV2 {
  readonly schema_version: "topological_modes.v1";
  readonly cache_key: string;
  readonly phasor_convention: "exp_plus_i_omega_t" | "exp_minus_i_omega_t";
  readonly texture_invariants: {
    readonly q: number | null;
    readonly trust: "qualified" | "diagnostic" | "unavailable";
    readonly p: -1 | 0 | 1 | null;
    readonly c: -1 | 0 | 1 | null;
    readonly w: number | null;
    readonly helicity_rad: number | null;
    readonly texture_class: string;
    readonly center_xy_m: readonly [number, number] | null;
    readonly core_radius_m: number | null;
    readonly core_local_energy_j: number | null;
    readonly multi_core_detected: boolean;
  };
  readonly modes: readonly TopologicalModeRecordWireV2[];
  readonly doublets: readonly {
    readonly n_r: number;
    readonly abs_m: number;
    readonly mode_plus_id: string;
    readonly mode_minus_id: string;
    readonly splitting_hz: number;
  }[];
  readonly circular_dichroism?: {
    readonly frequencies_hz: readonly number[];
    readonly chi_plus_imag: readonly number[];
    readonly chi_minus_imag: readonly number[];
    readonly d_cd: readonly number[];
  } | null;
  readonly provenance: TextureExecutionProvenanceV2;
  readonly warnings: readonly string[];
}

export interface ThieleTrajectoryFitRequestV2 {
  readonly result_id?: string | null;
  readonly track_id: string;
  readonly t_min_s?: number | null;
  readonly t_max_s?: number | null;
  readonly include_mass_term?: boolean;
  readonly savgol_window?: number;
  readonly savgol_polyorder?: number;
  readonly calibrated_force_scale_n?: number | null;
}

export interface ThieleTrajectoryFitResourceV2 {
  readonly schema_version: "thiele_fit.v1";
  readonly gyromagnetic_z: number | null;
  readonly mass_kg: number | null;
  readonly dissipation_tensor_2x2: readonly [readonly [number, number], readonly [number, number]] | null;
  readonly spring_tensor_2x2: readonly [readonly [number, number], readonly [number, number]] | null;
  readonly skyrmion_hall_angle_rad: number | null;
  readonly hall_angle_qualified: boolean;
  readonly hall_angle_gate_reason?: string | null;
  readonly std_errors: Readonly<Record<string, number | null>>;
  readonly r_squared: number | null;
  readonly residual_rms_n: number | null;
  readonly fit_regime: string;
  readonly condition_number?: number | null;
  readonly provenance: TextureExecutionProvenanceV2;
}

export interface ThreeMagnonBicoherenceRequestV2 {
  readonly result_id?: string | null;
  readonly track_id?: string | null;
  readonly segment_length?: number;
  readonly overlap_fraction?: number;
  readonly window?: "hann" | "hamming" | "blackman";
  readonly significance_alpha?: number;
}

export interface ThreeMagnonBicoherenceResourceV2 {
  readonly schema_version: "bicoherence_3ms.v1";
  readonly f_axis_hz: readonly number[];
  readonly bicoherence_sq: readonly number[];
  readonly segment_count: number;
  readonly significance_threshold_95: number;
  readonly detected_channels: readonly {
    readonly f_pump_hz: number;
    readonly f_1_hz: number;
    readonly f_2_hz: number;
    readonly b2_peak: number;
    readonly m_pump: number | null;
    readonly m_1: number | null;
    readonly m_2: number | null;
    readonly selection_rule_residual_hz: number;
    readonly confirmed_3ms: boolean;
    readonly channel_kind: string;
    readonly angular_momentum_conserved: boolean | null;
  }[];
  readonly provenance: TextureExecutionProvenanceV2;
}

export interface TextureSourceIdentityV2 {
  readonly kind: string;
  readonly sourceId: string;
  readonly stageId: string | null;
  readonly datasetId: string | null;
  readonly portableSha256: string | null;
  readonly execution: string | null;
}

export interface TextureResultManifestResourceV2 {
  readonly sourceIdentity?: TextureSourceIdentityV2;
  readonly summary: Readonly<Record<string, unknown>>;
  readonly completeness?: Readonly<Record<string, unknown>>;
  readonly cache_key?: string | null;
  readonly dataset_revision?: string | null;
  readonly schema_version: "fullmag.magnetic_textures.v1";
  readonly result_id: string;
  readonly revision: string;
  readonly source_id: string;
  readonly support: TextureSupportWireV2;
  readonly frame_count: number;
  readonly track_count: number;
  readonly event_count: number;
  readonly gap_count: number;
  readonly q_total_mean?: number | null;
  readonly blocks: readonly {
    readonly block_id: string;
    readonly kind: string;
    readonly codec: string;
    readonly dtype: string;
    readonly shape: readonly number[];
    readonly unit: string;
    readonly byte_length: number;
    readonly sha256: string;
  }[];
  readonly mode_classification?: TopologicalModeClassificationResourceV2 | null;
  readonly thiele_fit?: ThieleTrajectoryFitResourceV2 | null;
  readonly bicoherence?: ThreeMagnonBicoherenceResourceV2 | null;
  readonly provenance: TextureExecutionProvenanceV2;
  readonly warnings: readonly string[];
}

export interface TextureTrackPageQueryV2 {
  readonly track_id?: string;
  readonly t_min_s?: number;
  readonly t_max_s?: number;
  readonly limit?: number;
  readonly cursor?: string;
  readonly offset?: number;
}

export interface TextureTrackPageResourceV2 {
  readonly tracks?: readonly { readonly track_id: string; readonly object_id: string; readonly dominant_class: string }[];
  readonly result_id: string;
  readonly revision: string;
  readonly items: readonly TextureTrackSampleWireV2[];
  readonly next_cursor?: string | null;
}

export interface TextureEventPageResourceV2 {
  readonly result_id: string;
  readonly revision: string;
  readonly items: readonly TextureEventWireV2[];
  readonly next_cursor?: string | null;
}

export interface DecodedTextureBlockPayload {
  readonly magic: string;
  readonly version: number;
  readonly dtype: "f64" | "f32" | "i32" | "u8";
  readonly shape: readonly number[];
  readonly values: Float64Array | Float32Array | Int32Array | Uint8Array;
  readonly byteLength: number;
  readonly payloadSha256?: string;
}

export type PptxReportThemeV2 = "publication_light" | "presentation_dark";

export type PptxReportSectionIdV2 =
  | "title_provenance"
  | "equilibrium_topology"
  | "spectrum_multiplets"
  | "classification_table"
  | "mode_deep_dive_cards"
  | "nonlinear_lattice_waveguide"
  | "validity_limitations_bibliography";

export interface PptxUiCaptureAttachmentV2 {
  readonly slot_id: string;
  readonly png_base64: string;
  readonly sha256: string;
  readonly label: string;
  readonly provenance_kind?: "ui_capture";
}

export interface TopologicalPptxExportRequestV2 {
  readonly expected_result_cache_key?: string | null;
  readonly expected_dataset_revision?: string | null;
  readonly result_id?: string | null;
  readonly source?: TextureJobSourceSpecV2 | null;
  readonly run_id?: string | null;
  readonly folder_path?: string | null;
  readonly output_filename: string;
  readonly output_dir?: string | null;
  readonly theme: PptxReportThemeV2;
  readonly overwrite: boolean;
  readonly include_sections: readonly PptxReportSectionIdV2[];
  readonly selected_mode_ids?: readonly string[];
  readonly compare_run_ids?: readonly string[];
  readonly comparison_result_ids?: readonly string[];
  readonly ui_capture_attachments?: readonly PptxUiCaptureAttachmentV2[];
  readonly title?: string | null;
}

export interface TopologicalPptxExportReceiptV2 {
  readonly provenance_binding?: components["schemas"]["TopologicalPptxProvenanceBindingV2"] | null;
  readonly schema_version: "fullmag.topological_report_pptx.v1";
  readonly report_id: string;
  readonly download_path?: string;
  readonly output_path: string;
  readonly size_bytes: number;
  readonly sha256: string;
  readonly slide_count: number;
  readonly notes_count: number;
  readonly embedded_image_count: number;
  readonly verified_zip_integrity: boolean;
  readonly theme: PptxReportThemeV2;
  readonly plot_provenance_summary: {
    readonly data_render_count: number;
    readonly ui_capture_count: number;
  };
  readonly warnings: readonly string[];
}
