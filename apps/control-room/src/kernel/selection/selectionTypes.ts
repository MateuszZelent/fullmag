import type { SceneObjectPresentationRole } from "@/shared/domain/physics/objectMagneticModel";
import type { ModuleId } from "../types";
import type { CrossSectionQualityMetric, ResourceRevision } from "../api/apiTypes";
import type {
  ResourceAvailability,
  ResourceExecutionState,
  ResourceStatus,
} from "../resources/resourceTypes";
import type {
  PostprocessingDefinitionKind,
  PostprocessingFreshness,
  PostprocessingOwnerKind,
  PostprocessingOwnerReadiness,
} from "@/shared/domain/analysis/postprocessingTypes";
import type {
  AnalysisFieldOverlayKContextKind,
  AnalysisFieldOverlayRepresentation,
  AnalysisFieldOverlaySource,
} from "../visualization/AnalysisFieldOverlayController";
import type { AnalysisResultSelectionRef } from "@/shared/domain/analysis/results";

type ObjectSelectionKind =
  | "object.root"
  | "object.geometry"
  | "object.geometry.node"
  | "object.antenna"
  | "object.antenna.geometry"
  | "object.antenna.regional"
  | "object.antenna.terminals"
  | "object.antenna.conductor"
  | "object.antenna.port"
  | "object.antenna.solution"
  | "object.antenna.projection"
  | "object.antenna.drive"
  | "object.antenna.spectrum"
  | "object.antenna.visualization"
  | "object.material"
  | "object.physics"
  | "object.physics.scope"
  | "object.regions"
  | "object.region"
  | "object.region.geometry"
  | "object.region.shape"
  | "object.region.mesh"
  | "object.region.magnetic-parameters"
  | "object.region.material"
  | "object.region.texture"
  | "object.region.visualization"
  | "object.region.visualization.debug"
  | "object.region.regions"
  | "object.region.diagnostics"
  | "object.region-magnetic-texture"
  | "object.magnetic-parameters"
  | "object.absorbing-boundary"
  | "object.magnetic-texture"
  | "object.magnetic-texture.asset"
  | "object.magnetic-texture.load"
  | "object.magnetic-texture.transform"
  | "object.mesh"
  | "object.extension.topological-charge"
  | "object.visualization"
  | "object.visualization.debug"
  | "object.mode_visualization";

type MeshQualitySelectionMetric = CrossSectionQualityMetric;
export type RegionVisualizationTargetId = `region:${string}:${string}`;

export type LiveChartSelection = {
  kind: "live.chart";
  descriptorId: string;
};

export type LiveChartPointSelection = {
  kind: "live.chart-point";
  descriptorId: string;
  seriesId: string;
  pointIndex: number;
  revision: string | number;
};

export type LiveChartSelectionRef = LiveChartSelection & {
  nodeId: string;
  type: "live-chart";
};

export type LiveChartPointSelectionRef = LiveChartPointSelection & {
  nodeId: string;
  type: "live-chart-point";
};

export const LIVE_CHART_SELECTION_IDENTITY_MAX_LENGTH = 256;
const LIVE_CHART_DESCRIPTOR_ID_MAX_LENGTH = 128;
const LIVE_CHART_IDENTITY_PREFIX = "live:chart:";
const LEGACY_LIVE_CHART_IDENTITY = "analysis:charts:default";

export type LiveChartSelectionMigrationSource = "legacy-live-preference";

function parseLiveChartDescriptorId(encoded: string): string | null {
  if (
    encoded.length === 0 ||
    encoded.length > LIVE_CHART_DESCRIPTOR_ID_MAX_LENGTH ||
    !/^(?:[A-Za-z0-9\-_.!~*'()]|%[0-9A-F]{2})+$/.test(encoded)
  ) {
    return null;
  }

  try {
    const descriptorId = decodeURIComponent(encoded);
    return descriptorId.length > 0 &&
      descriptorId.length <= LIVE_CHART_DESCRIPTOR_ID_MAX_LENGTH &&
      !/[/:\\\u0000-\u001F\u007F]/.test(descriptorId) &&
      encodeURIComponent(descriptorId) === encoded
      ? descriptorId
      : null;
  } catch {
    return null;
  }
}

/**
 * Parses only the current live-chart identity namespace. Legacy Analysis
 * identities remain Analysis identities outside the explicit migration reader.
 */
export function parseLiveChartSelectionIdentity(
  identity: string,
): LiveChartSelection | null {
  if (
    identity.length > LIVE_CHART_SELECTION_IDENTITY_MAX_LENGTH ||
    !identity.startsWith(LIVE_CHART_IDENTITY_PREFIX)
  ) {
    return null;
  }
  const descriptorId = parseLiveChartDescriptorId(
    identity.slice(LIVE_CHART_IDENTITY_PREFIX.length),
  );
  return descriptorId !== null
    ? { descriptorId, kind: "live.chart" }
    : null;
}

export function serializeLiveChartSelectionIdentity(
  selection: LiveChartSelection,
): string | null {
  if (
    selection.descriptorId.length === 0 ||
    selection.descriptorId.length > LIVE_CHART_DESCRIPTOR_ID_MAX_LENGTH ||
    /[/:\\\u0000-\u001F\u007F]/.test(selection.descriptorId)
  ) {
    return null;
  }
  const identity = `${LIVE_CHART_IDENTITY_PREFIX}${encodeURIComponent(selection.descriptorId)}`;
  return identity.length <= LIVE_CHART_SELECTION_IDENTITY_MAX_LENGTH
    ? identity
    : null;
}

/**
 * Read the one legacy live identity only while migrating old live preferences.
 * Remove after one released schema version has written `fm:live-chart-preferences:v1`
 * and browser migration tests prove no old live identity remains.
 */
export function readLegacyLiveChartSelectionIdentity(
  identity: string,
  source: LiveChartSelectionMigrationSource | "current-selection",
): LiveChartSelection | null {
  return source === "legacy-live-preference" && identity === LEGACY_LIVE_CHART_IDENTITY
    ? { descriptorId: "default", kind: "live.chart" }
    : null;
}
export interface VisualizationMeshPartLike {
  geometry_id?: string | null;
  id: string;
  label?: string | null;
  object_id?: string | null;
  role?: string | null;
}

const AIRBOX_ROLES = new Set(["air", "airbox"]);
const AIRBOX_IDS = new Set(["airbox", "__air__", "__airbox__"]);

export function isVisualizationAirboxRole(role: string | null | undefined): boolean {
  return AIRBOX_ROLES.has(role?.trim().toLowerCase() ?? "");
}

export function isVisualizationAirboxId(id: string | null | undefined): boolean {
  let normalized = id?.trim().toLowerCase() ?? "";
  while (normalized.startsWith("part:") || normalized.startsWith("object:")) {
    normalized = normalized.slice(normalized.indexOf(":") + 1);
  }
  if (normalized.endsWith("_geom")) {
    normalized = normalized.slice(0, -"_geom".length);
  }
  return AIRBOX_IDS.has(normalized);
}

export function isVisualizationAirboxIdentity(value: {
  geometry_id?: string | null;
  id?: string | null;
  object_id?: string | null;
  role?: string | null;
}): boolean {
  return (
    isVisualizationAirboxRole(value.role) ||
    [value.id, value.object_id, value.geometry_id].some(isVisualizationAirboxId)
  );
}

export function visualizationTargetIdForSceneObject(
  objectId: string,
  regionId?: string | null,
): `object:${string}` | RegionVisualizationTargetId {
  const targetObjectId = canonicalVisualizationSceneObjectId(objectId);
  if (!regionId) return `object:${targetObjectId}`;
  return `region:${targetObjectId}:${encodeURIComponent(regionId)}`;
}

export function modeVisualizationTargetId(
  objectId: string,
  source: AnalysisFieldOverlaySource,
  fieldId: string,
): `mode:${string}:${AnalysisFieldOverlaySource}:${string}` {
  return `mode:${objectId}:${source}:${encodeURIComponent(fieldId)}`;
}

export function canonicalVisualizationSceneObjectId(objectId: string): string {
  return objectId.endsWith("_geom") ? objectId.slice(0, -5) : objectId;
}

export function canonicalVisualizationPartTargetId(partId: string): string {
  return `part:${partId}`;
}

export function visualizationPartScopeIdFromTargetId(targetId: string): string {
  return targetId.startsWith("part:")
    ? targetId.slice("part:".length)
    : targetId;
}

export function visualizationObjectIdForMeshPartLike(part: {
  geometry_id?: string | null;
  object_id?: string | null;
  role?: string | null;
}): string | null {
  if (isVisualizationAirboxIdentity(part)) return null;
  const objectId = part.object_id ?? part.geometry_id;
  return objectId ? canonicalVisualizationSceneObjectId(objectId) : null;
}

export type MeshElementFamily = "hex8" | "prism6" | "pyramid5" | "tet4";
export type FdmCellMaskState = "inactive" | "active-unassigned" | "region";
export type FdmDomainSelectionKind =
  | "mesh.grid"
  | "mesh.grid.descriptor"
  | "mesh.grid.common"
  | "mesh.grid.layers"
  | "mesh.grid.layer"
  | "mesh.grid.layer.native-grid"
  | "mesh.grid.layer.mask"
  | "mesh.grid.layer.transfer"
  | "mesh.grid.layer.provenance"
  | "mesh.grid.magnetic-support"
  | "mesh.grid.active-unassigned"
  | "mesh.grid.mask"
  | "mesh.grid.provenance"
  | "mesh.grid.region"
  | "mesh.grid.universe-outside-support";

export type FdmDomainSelectionScope =
  | "domain"
  | "descriptor"
  | "common"
  | "layers"
  | "layer"
  | "layer-native-grid"
  | "layer-mask"
  | "layer-transfer"
  | "layer-provenance"
  | "magnetic-support"
  | "active-unassigned"
  | "mask"
  | "provenance"
  | "region"
  | "universe-outside-support";

export type ModelScopeSelectionKind =
  | "session.root"
  | "universe.root"
  | "objects.root"
  | "definitions.root"
  | "model.frozen-spins"
  | "model.planar.monitors"
  | "visualizations-2d.root"
  | "physics.couplings"
  | "physics.field-drives"
  | "physics.mechanical-bcs"
  | "physics.acoustic-drives"
  | "physics.electric-bcs"
  | "physics.mechanical-interfaces"
  | "physics.scope.global"
  | "physics.scope.cross-object"
  | "physics.scope.unresolved"
  | "resources.root"
  | "results.root"
  | "jobs.root"
  | "diagnostics.root";

export type CanonicalNewSelectionKind =
  | "study.stage.mask_field_drive"
  | "results.hysteresis.point"
  | "results.resonance.modal.field_sweep"
  | "results.resonance.driven.fits"
  | "results.resonance.kittel_fit"
  | "mesh.part.visualization.debug"
  | "model.frozen-spins";

export type ScriptCursorSelectionKind =
  | "script.command"
  | "script.incomplete"
  | "script.constant"
  | "script.cell"
  | "script.document";

export function isScriptCursorSelectionKind(
  kind: string | null | undefined,
): kind is ScriptCursorSelectionKind {
  return (
    kind === "script.command" ||
    kind === "script.incomplete" ||
    kind === "script.constant" ||
    kind === "script.cell" ||
    kind === "script.document"
  );
}

export interface ScriptCursorSelectionRef {
  type: "script-cursor";
  kind: ScriptCursorSelectionKind;
  nodeId: string;
  line: number;
  column: number;
  byteStart: number;
  byteEnd: number;
  callee?: string | null;
  commandId?: string | null;
  domain?: string | null;
  entityId?: string | null;
  handleVar?: string | null;
  attributeName?: string | null;
  constName?: string | null;
  cellIndex?: number | null;
  cellTitle?: string | null;
}

export type SelectionKind =
  | ObjectSelectionKind
  | FdmDomainSelectionKind
  | ModelScopeSelectionKind
  | CanonicalNewSelectionKind
  | ScriptCursorSelectionKind
  | (string & {});

export interface ModelScopeSelectionRef {
  kind: ModelScopeSelectionKind;
  nodeId: string;
  scopeId: string;
  type: "model-scope";
}

export type SelectionRef =
  | ModelScopeSelectionRef
  | ScriptCursorSelectionRef
  | LiveChartSelectionRef
  | LiveChartPointSelectionRef
  | AnalysisResultSelectionRef
  | PinnedMaterializedDatasetSelectionRef
  | {
      acceptedRevision: number;
      acceptedStep: number;
      adapterId: string;
      frameId: string;
      kind: "results.observation_frame";
      nodeId: string;
      runId: string;
      runtimeEpoch: number;
      stageId: string;
      stateDigest: string;
      type: "observation-frame";
    }
  | {
      kind: "results.pinned_visualizations.root";
      moduleId: string;
      nodeId: string;
      runId: string;
      type: "analysis-pinned-group";
    }
  | {
      constraintId: string;
      kind: "object.frozen-spins";
      nodeId: string;
      objectId?: string;
      regionId?: string;
      type: "frozen-spins";
    }
  | {
      descriptorId: string;
      kind: string;
      nodeId: string;
      resourceKey: string;
      type: "runtime-explorer";
    }
  | {
      artifactKind: string | null;
      catalogRevision: ResourceRevision | null;
      contractGap: string | null;
      definitionKind: PostprocessingDefinitionKind;
      freshness: PostprocessingFreshness;
      kind: string;
      nodeId: string;
      ownerId: string | null;
      ownerKind: PostprocessingOwnerKind | null;
      ownerReadiness: PostprocessingOwnerReadiness;
      ownerResourceRevision: ResourceRevision | null;
      ownerSchemaRevision: number | null;
      resourceRef: string | null;
      scope: "definition" | "root";
      type: "postprocessing";
    }
  | {
      kind: "model.planar.monitor";
      monitorId: string;
      nodeId: string;
      type: "planar-monitor";
      visualizationTargetId: `planar-monitor:${string}`;
    }
  | {
      kind: FdmDomainSelectionKind;
      nodeId: string;
      /**
       * Optional owner identity for region-scoped FDM mesh selections.
       *
       * Region identifiers are scoped by ferromagnetic object in the
       * membership legend. Keep this optional for legacy nodes that only
       * published a region id; new nodes must carry it when available.
       */
      objectId?: string;
      layerId?: string;
      regionId?: string;
      scope: FdmDomainSelectionScope;
      type: "fdm-domain";
      visualizationTargetId:
        | "airbox"
        | "fdm-domain"
        | `fdm-native-layer:${string}`
        | "fdm-universe-outside-support"
        | RegionVisualizationTargetId;
    }
  | {
      cellOrdinal: string;
      gridFingerprint: string;
      ijk: readonly [number, number, number];
      kind: "fdm.cell";
      maskState: FdmCellMaskState;
      membershipRevision: string;
      nodeId: "model:mesh:grid";
      numericRegionId: number | null;
      regionId: string | null;
      type: "fdm-cell";
      visualizationTargetId: "fdm-domain";
    }
  | {
      boundaryFaceIndex?: number | null;
      carrierPartId?: string;
      elementFamily?: MeshElementFamily | null;
      globalCellOrdinal?: string | null;
      kind: ObjectSelectionKind;
      initialMeshTab?: "refinement";
      cadRequest?: string;
      nodeId: string;
      objectId: string;
      objectRole?: SceneObjectPresentationRole;
      antennaResourceId?: string;
      antennaResourceKind?:
        | "terminals"
        | "conductor"
        | "port"
        | "solution"
        | "projection"
        | "drive"
        | "spectrum";
      extensionId?: string;
      geometryNodeId?: string;
      operandId?: string;
      regionId?: string;
      type: "scene-object";
      visualizationTargetId: `object:${string}` | RegionVisualizationTargetId;
    }
  | {
      boundaryFaceIndex?: number | null;
      carrierPartId?: string;
      elementFamily?: MeshElementFamily | null;
      globalCellOrdinal?: string | null;
      availability?: ResourceAvailability;
      contractGap?: string | null;
      executionState?: ResourceExecutionState;
      kind:
        | "airbox.root"
        | "airbox.mesh"
        | "airbox.mesh.parameters"
        | "airbox.mesh.quality-gates"
        | "airbox.mesh.statistics"
        | "airbox.mesh.topology"
        | "airbox.mesh.build"
        | "airbox.visualization"
        | "airbox.visualization.debug"
        | "airbox.multilayer.target";
      nodeId: string;
      resourceState?: ResourceStatus;
      type: "airbox";
      visualizationTargetId: "airbox" | "fdm-universe-outside-support";
    }
  | {
      boundaryFaceIndex?: number | null;
      carrierPartId?: string;
      elementFamily?: MeshElementFamily | null;
      globalCellOrdinal?: string | null;
      kind: "mesh-part" | "mesh-part-airbox" | "mesh.part.visualization.debug";
      nodeId: string;
      objectId: string | null;
      type: "mesh-part";
      visualizationTargetId: string;
    }
  | {
      artifactId?: string | null;
      centroid: [number, number, number] | null;
      elementIndex: number;
      generationId?: string | null;
      kind: "mesh.quality.element";
      meshRevision?: number | null;
      metric?: MeshQualitySelectionMetric;
      nodeId: string;
      type: "mesh-quality-element";
      visualizationTargetId: `mesh:quality:element:${number}`;
    }
  | {
      kind: "mesh.quality.metric";
      metric: MeshQualitySelectionMetric;
      nodeId: string;
      type: "mesh-quality-metric";
      visualizationTargetId: `mesh:quality:metric:${MeshQualitySelectionMetric}`;
    }
  | {
      draftId: "draft";
      kind: "visualizations-2d.draft" | "mesh.cross-section.draft";
      nodeId: string;
      type: "cross-section-draft";
      visualizationTargetId: "cross-section:draft";
    }
  | {
      draftId: "draft";
      kind: "model.planar.monitor.draft";
      nodeId: string;
      type: "planar-monitor-draft";
      visualizationTargetId: "planar-monitor:draft";
    }
  | {
      kind: "visualizations-2d.plot" | "mesh.cross-section.plot";
      nodeId: string;
      plotId: string;
      type: "cross-section-plot";
      visualizationTargetId: `cross-section:plot:${string}`;
    }
  | {
      couplingId: string;
      kind: "physics.coupling";
      nodeId: string;
      type: "physics-coupling";
    }
  | {
      currentTransportId?: string;
      currentTransportIndex?: number;
      kind: "physics.current-transport";
      nodeId: string;
      type: "current-transport";
    }
  | {
      currentTransportId: string;
      kind: "physics.structured-current-closure";
      nodeId: string;
      structuredCurrentClosureId: string;
      type: "structured-current-closure";
    }
  | {
      currentTransportId: string;
      kind: "physics.structured-current-source-cut";
      nodeId: string;
      structuredCurrentClosureId: string;
      structuredCurrentSourceCutId: string;
      type: "structured-current-source-cut";
    }
  | {
      draft?: boolean;
      kind: "physics.spin-transport";
      nodeId: string;
      regionId?: string;
      spinTransportId?: string;
      spinTransportIndex?: number;
      type: "spin-transport";
    }
  | {
      draft?: boolean;
      kind: "physics.spin-interface";
      nodeId: string;
      spinInterfaceId?: string;
      spinInterfaceIndex?: number;
      spinInterfaceOwnerId?: string;
      type: "spin-interface";
    }
  | {
      kind: "physics.spin-torque";
      nodeId: string;
      spinTorqueId?: string;
      spinTorqueIndex?: number;
      type: "spin-torque";
    }
  | {
      kind: "physics.oersted-field";
      nodeId: string;
      oerstedFieldId?: string;
      oerstedFieldIndex?: number;
      type: "oersted-field";
    }
  | {
      draft?: boolean;
      exchangeBiasId?: string;
      exchangeBiasIndex?: number;
      kind: "physics.exchange-bias";
      nodeId: string;
      type: "exchange-bias";
    }
  | {
      draft?: boolean;
      externalCircuitId?: string;
      externalCircuitIndex?: number;
      kind: "physics.external-circuit";
      nodeId: string;
      type: "external-circuit";
    }
  | {
      draft?: boolean;
      interfacialAnisotropyId?: string;
      interfacialAnisotropyIndex?: number;
      kind: "physics.interfacial-anisotropy";
      nodeId: string;
      type: "interfacial-anisotropy";
    }
  | {
      draft?: boolean;
      kind: "physics.tunnel-barrier";
      nodeId: string;
      tunnelBarrierId?: string;
      tunnelBarrierIndex?: number;
      type: "tunnel-barrier";
    }
  | {
      kind: "physics.module";
      nodeId: string;
      physicsActivation?: string;
      physicsModuleId: string;
      physicsModuleKind: string;
      physicsScopeKind: string;
      physicsScopeObjectIds?: readonly string[];
      regionId?: string;
      type: "physics-module";
    }
  | {
      draft?: boolean;
      /** Explicit source geometry for a newly authored regional field. */
      sourceObjectId?: string;
      fieldDriveId?: string;
      /** Hand-written mask antenna; absent for a regional field drive. */
      fieldDriveKind?: "mask";
      kind: "physics.field-drives" | "physics.field-drive";
      nodeId: string;
      type: "physics-field-drive";
    }
  | {
      defaultKind?: string;
      draft?: boolean;
      kind: "physics.mechanical-bcs" | "physics.mechanical-bc";
      mechanicalBcIndex?: number;
      nodeId: string;
      type: "mechanical-bc";
    }
  | {
      acousticDriveId?: string;
      defaultKind?: string;
      draft?: boolean;
      kind: "physics.acoustic-drives" | "physics.acoustic-drive";
      nodeId: string;
      type: "acoustic-drive";
    }
  | {
      defaultKind?: string;
      draft?: boolean;
      electricBcIndex?: number;
      kind: "physics.electric-bcs" | "physics.electric-bc";
      nodeId: string;
      type: "electric-bc";
    }
  | {
      defaultKind?: string;
      draft?: boolean;
      kind: "physics.mechanical-interfaces" | "physics.mechanical-interface";
      mechanicalInterfaceId?: string;
      nodeId: string;
      type: "mechanical-interface";
    }
  | {
      chartId: string;
      kind: "analysis.chart";
      nodeId: string;
      tableId: string;
      type: "analysis-chart";
    }
  | {
      chartId: string;
      kind: "analysis.chart-point";
      nodeId: string;
      quantity: string;
      rowIndex: number;
      seriesId: string;
      stageId?: string | null;
      pointId?: number | null;
      tableId: string;
      type: "analysis-chart-point";
      x: number;
      y: number;
      snapshotId?: string | null;
      resourceRef?: string | null;
      targetId?: string | null;
      targetKind?: "hysteresis-step" | null;
      quantityId?: string | null;
      meshIdentity?: string | null;
      fieldOrientation?: string | null;
      measurementAxis?: string | null;
      fieldRevision?: string | number | null;
    }
  | {
      chartId: string;
      displayUnits: Record<string, string>;
      kind: "results.quick_chart";
      nodeId: string;
      range: { fromSI: number; toSI: number } | null;
      selectedSeriesIds: readonly string[];
      tableId: string;
      type: "quick-chart";
      xAxisId: string;
    }
  | {
      kind: "study.execution" | "study.recovery" | "study.root" | "study.stages";
      nodeId: string;
      type: "study";
    }
  | {
      kind: "study.stage.action";
      fieldOrientation?: string | null;
      fieldRevision?: string | number | null;
      measurementAxis?: string | null;
      meshIdentity?: string | null;
      nodeId: string;
      pointId: number;
      quantityId: string;
      resourceRef?: string;
      snapshotId: string;
      stageId: string;
      stageIndex: number;
      targetId: `hysteresis-step:${string}:${number}`;
      type: "hysteresis-snapshot";
    }
  | {
      kind:
        | "study.stage.action"
        | "study.stage.add_field_drive"
        | "study.stage.antenna_field_solve"
        | "study.stage.autosave"
        | "study.stage.eigenmodes"
        | "study.stage.eigenmodes.setup"
        | "study.stage.eigenmodes.calculation_mode"
        | "study.stage.eigenmodes.equilibrium"
        | "study.stage.eigenmodes.operator"
        | "study.stage.eigenmodes.boundary"
        | "study.stage.eigenmodes.periodic_pairs"
        | "study.stage.eigenmodes.k_path"
        | "study.stage.eigenmodes.solver"
        | "study.stage.eigenmodes.outputs"
        | "study.stage.eigenmodes.diagnostics"
        | "study.stage.frequency_response"
        | "study.stage.frequency_response.setup"
        | "study.stage.frequency_response.calculation_mode"
        | "study.stage.frequency_response.equilibrium"
        | "study.stage.frequency_response.operator"
        | "study.stage.frequency_response.boundary"
        | "study.stage.frequency_response.periodic_pairs"
        | "study.stage.frequency_response.k_grid"
        | "study.stage.frequency_response.excitation"
        | "study.stage.frequency_response.sweep"
        | "study.stage.frequency_response.solver"
        | "study.stage.frequency_response.outputs"
        | "study.stage.frequency_response.diagnostics"
        | "study.stage.fft_response"
        | "study.stage.hysteresis"
        | "study.stage.mask_field_drive"
        | "study.stage.relax"
        | "study.stage.run"
        | "study.stage.table_autosave"
        | "study.stage.change_device"
        | "study.stage.save_state"
        | "study.stage.set_field"
        | "study.stage.sweep_loop";
      hysteresisExecutionNodeId?: string;
      hysteresisExecutionNodeKind?: string;
      hysteresisPointId?: number;
      hysteresisSelectionRef?: string;
      nodeId: string;
      resourceRef?: string;
      stageId: string;
      stageIndex: number;
      type: "study-stage";
    }
  | {
      artifactRevision: string;
      kind: "results.eigen.spectrum";
      nodeId: string;
      runId: string;
      stageId: string;
      type: "eigen-spectrum";
    }
  | {
      artifactRevision: string;
      kind: "results.eigen.mode";
      modeId: string;
      nodeId: string;
      runId: string;
      sampleId: string;
      stageId: string;
      type: "eigen-mode";
    }
  | {
      compositionId: string;
      kind: "results.eigen.composition";
      nodeId: string;
      revision: string;
      type: "mode-composition";
    }
  | {
      compositionId: string;
      kind: "results.eigen.composition.objects";
      nodeId: string;
      revision: string;
      type: "mode-composition-objects";
    }
  | {
      compositionId: string;
      compositionRevision: string;
      kind: "results.eigen.composition.object";
      layerId?: string;
      nodeId: string;
      objectId: string;
      targetId: `object:${string}`;
      type: "mode-composition-object";
    }
  | {
      analysisRunId?: string;
      analysisStageId?: string;
      artifactRevision?: number | string;
      datasetId?: string;
      datasetRevision?: string;
      availability?: ResourceAvailability;
      contractGap?: string | null;
      equilibriumId?: string;
      executionState?: ResourceExecutionState;
      kContextKind?: AnalysisFieldOverlayKContextKind;
      artifactPath?: string;
      branchId?: string;
      calculationMode?: string;
      detail?: string;
      fieldId?: string;
      fitId?: string;
      fmrPeakIndex?: number;
      frequencyHz?: number;
      frequencyIndex?: number;
      kPathCoordinateRadPerM?: number;
      normalization?: string;
      kind: string;
      modeId?: string;
      modeIndex?: number;
      nodeId: string;
      observableId?: string;
      pointId?: string;
      rawModeIndex?: number;
      representation?: AnalysisFieldOverlayRepresentation | string;
      resourceRef?: string;
      resourceState?: ResourceStatus;
      sampleId?: string;
      sampleIndex?: number;
      source?: AnalysisFieldOverlaySource;
      studyProduct?: string;
      type: "frequency-domain";
      viewId?: string;
      wavevectorKf?: readonly [number, number, number];
    }
  | {
      analysisRunId?: string;
      analysisStageId?: string;
      artifactRevision?: number | string;
      equilibriumId?: string;
      fieldId: string;
      frequencyHz?: number;
      frequencyIndex?: number;
      kContextKind?: AnalysisFieldOverlayKContextKind;
      kPathCoordinateRadPerM?: number;
      normalization?: string;
      kind:
        | "object.mode_visualization"
        | "object.mode_visualization.group"
        | "object.mode_visualization.field"
        | "object.mode_visualization.view";
      modeIndex?: number;
      nodeId: string;
      objectId: string;
      resourceRef?: string;
      representation?: AnalysisFieldOverlayRepresentation;
      sampleIndex?: number;
      source: AnalysisFieldOverlaySource;
      studyProduct?: string;
      type: "mode-visualization";
      view?: string;
      visualizationTargetId: `mode:${string}:${AnalysisFieldOverlaySource}:${string}`;
      wavevectorKf?: readonly [number, number, number];
    };

export interface PinnedMaterializedDatasetSelectionRef {
  artifactId: string;
  containingRevision: string;
  datasetId: string;
  datasetRevision: string;
  fieldId: string;
  itemId: string;
  kind: "results.materialized_dataset";
  manifestObjectRef: string;
  memberId: string;
  nodeId: string;
  projectId: string;
  runId: string;
  sampleId: string;
  solutionSetId: string;
  type: "materialized-dataset";
}

type PinnedMaterializedDatasetSelectionInput = Omit<
  PinnedMaterializedDatasetSelectionRef,
  "kind" | "nodeId" | "type"
>;

function encodeMaterializedDatasetIdentity(value: string): string {
  return encodeURIComponent(value);
}

export function buildPinnedMaterializedDatasetNodeId(
  input: PinnedMaterializedDatasetSelectionInput,
): string {
  return [
    ["project", input.projectId],
    ["run", input.runId],
    ["solution", input.solutionSetId],
    ["containing", input.containingRevision],
    ["member", input.memberId],
    ["artifact", input.artifactId],
    ["manifest", input.manifestObjectRef],
    ["sample", input.sampleId],
    ["item", input.itemId],
    ["field", input.fieldId],
    ["dataset", input.datasetId],
    ["datasetRevision", input.datasetRevision],
  ]
    .map(([label, value]) => `${label}=${encodeMaterializedDatasetIdentity(value)}`)
    .join("|");
}

export function pinnedMaterializedDatasetSelectionRef(
  input: PinnedMaterializedDatasetSelectionInput,
): PinnedMaterializedDatasetSelectionRef {
  return {
    ...input,
    kind: "results.materialized_dataset",
    nodeId: buildPinnedMaterializedDatasetNodeId(input),
    type: "materialized-dataset",
  };
}

export interface Selection {
  /** Selected scene object ID (geometry body, mesh region, etc.) */
  objectId: string | null;
  /** Ordered multi-selection of scene object IDs (index 0 = Base [A], 1..k = Tools [B1..Bk]). */
  selectedObjectIds?: readonly string[];
  /** Selected explorer tree node ID */
  nodeId: string | null;
  /** Typed semantic kind for inspector and command gating. */
  kind: string | null;
  /** Human-readable selected label for panels and diagnostics. */
  label: string | null;
  /** Discriminated semantic selection ref shared by explorer, inspector, and viewport. */
  ref: SelectionRef | null;
  /** Module that last set the selection */
  moduleSource: ModuleId | null;
}

export function orderedSelectedObjectIds(
  selection: Pick<Selection, "objectId" | "selectedObjectIds">,
): readonly string[] {
  if (selection.selectedObjectIds && selection.selectedObjectIds.length > 0) {
    return selection.selectedObjectIds;
  }
  return selection.objectId ? [selection.objectId] : [];
}

export function selectionRoleBadgeForObject(
  selection: Pick<Selection, "objectId" | "selectedObjectIds">,
  objectId: string | null | undefined,
): string | null {
  if (!objectId) return null;
  const ids = orderedSelectedObjectIds(selection);
  if (ids.length < 2) return null;
  const index = ids.indexOf(objectId);
  if (index < 0) return null;
  return index === 0 ? "A · Base" : `B${index}`;
}

export const EMPTY_SELECTION: Selection = {
  kind: null,
  label: null,
  objectId: null,
  nodeId: null,
  ref: null,
  moduleSource: null,
};

function nullableStringEquals(
  left: string | null | undefined,
  right: string | null | undefined,
): boolean {
  return (left ?? null) === (right ?? null);
}

function arrayEquals(
  left: readonly string[] | undefined,
  right: readonly string[] | undefined,
): boolean {
  if (left === right) return true;
  if (!left || !right || left.length !== right.length) return false;
  return left.every((value, index) => value === right[index]);
}

function centroidEquals(
  left: readonly [number, number, number] | null | undefined,
  right: readonly [number, number, number] | null | undefined,
): boolean {
  if (left === right) return true;
  if (!left || !right) return false;
  return left[0] === right[0] && left[1] === right[1] && left[2] === right[2];
}

function recordEquals(
  left: Readonly<Record<string, string>>,
  right: Readonly<Record<string, string>>,
): boolean {
  const entries = Object.entries(left);
  return entries.length === Object.keys(right).length &&
    entries.every(([key, value]) => right[key] === value);
}

export function selectionRefEquals(
  left: Selection["ref"],
  right: Selection["ref"],
): boolean {
  if (left === right) return true;
  if (!left || !right) return false;
  if (left.type !== right.type) return false;

  switch (left.type) {
    case "model-scope":
      return (
        right.type === "model-scope" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.scopeId === right.scopeId
      );
    case "observation-frame":
      return (
        right.type === "observation-frame" &&
        left.acceptedRevision === right.acceptedRevision &&
        left.acceptedStep === right.acceptedStep &&
        left.adapterId === right.adapterId &&
        left.frameId === right.frameId &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.runId === right.runId &&
        left.runtimeEpoch === right.runtimeEpoch &&
        left.stageId === right.stageId &&
        left.stateDigest === right.stateDigest
      );
    case "analysis-pinned-group":
      return (
        right.type === "analysis-pinned-group" &&
        left.kind === right.kind &&
        left.moduleId === right.moduleId &&
        left.nodeId === right.nodeId &&
        left.runId === right.runId
      );
    case "analysis-result":
      return (
        right.type === "analysis-result" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.focus === right.focus &&
        left.runId === right.runId &&
        left.stageId === right.stageId &&
        left.datasetId === right.datasetId &&
        left.datasetRevision === right.datasetRevision &&
        left.itemKind === right.itemKind &&
        nullableStringEquals(left.sampleId, right.sampleId) &&
        nullableStringEquals(left.itemId, right.itemId) &&
        nullableStringEquals(left.branchId, right.branchId) &&
        nullableStringEquals(left.axisId, right.axisId) &&
        nullableStringEquals(left.axisValueToken, right.axisValueToken) &&
        recordEquals(left.axisFilters ?? {}, right.axisFilters ?? {}) &&
        nullableStringEquals(left.fieldId, right.fieldId) &&
        nullableStringEquals(left.fieldRevision, right.fieldRevision) &&
        analysisResultFieldRefEquals(left.fieldRef, right.fieldRef) &&
        nullableStringEquals(left.projectionId, right.projectionId) &&
        nullableStringEquals(left.projectionRevision, right.projectionRevision) &&
        (left.projectionOrdinal ?? null) === (right.projectionOrdinal ?? null)
      );
    case "materialized-dataset":
      return (
        right.type === "materialized-dataset" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.projectId === right.projectId &&
        left.runId === right.runId &&
        left.solutionSetId === right.solutionSetId &&
        left.containingRevision === right.containingRevision &&
        left.memberId === right.memberId &&
        left.artifactId === right.artifactId &&
        left.manifestObjectRef === right.manifestObjectRef &&
        left.sampleId === right.sampleId &&
        left.itemId === right.itemId &&
        left.fieldId === right.fieldId &&
        left.datasetId === right.datasetId &&
        left.datasetRevision === right.datasetRevision
      );
    case "frozen-spins":
      return (
        right.type === "frozen-spins" &&
        left.constraintId === right.constraintId &&
        left.nodeId === right.nodeId &&
        nullableStringEquals(left.objectId, right.objectId) &&
        nullableStringEquals(left.regionId, right.regionId)
      );
    case "eigen-spectrum":
      return (
        right.type === "eigen-spectrum" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.artifactRevision === right.artifactRevision &&
        left.runId === right.runId &&
        left.stageId === right.stageId
      );
    case "eigen-mode":
      return (
        right.type === "eigen-mode" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.artifactRevision === right.artifactRevision &&
        left.modeId === right.modeId &&
        left.runId === right.runId &&
        left.sampleId === right.sampleId &&
        left.stageId === right.stageId
      );
    case "mode-composition":
      return (
        right.type === "mode-composition" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.compositionId === right.compositionId &&
        left.revision === right.revision
      );
    case "mode-composition-objects":
      return (
        right.type === "mode-composition-objects" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.compositionId === right.compositionId &&
        left.revision === right.revision
      );
    case "mode-composition-object":
      return (
        right.type === "mode-composition-object" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.compositionId === right.compositionId &&
        left.compositionRevision === right.compositionRevision &&
        left.objectId === right.objectId &&
        nullableStringEquals(left.layerId, right.layerId) &&
        left.targetId === right.targetId
      );
    case "runtime-explorer":
      return (
        right.type === "runtime-explorer" &&
        left.descriptorId === right.descriptorId &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.resourceKey === right.resourceKey
      );
    case "postprocessing":
      return (
        right.type === "postprocessing" &&
        left.artifactKind === right.artifactKind &&
        left.catalogRevision === right.catalogRevision &&
        nullableStringEquals(left.contractGap, right.contractGap) &&
        left.definitionKind === right.definitionKind &&
        left.freshness === right.freshness &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        nullableStringEquals(left.ownerId, right.ownerId) &&
        left.ownerKind === right.ownerKind &&
        left.ownerReadiness === right.ownerReadiness &&
        left.ownerResourceRevision === right.ownerResourceRevision &&
        left.ownerSchemaRevision === right.ownerSchemaRevision &&
        nullableStringEquals(left.resourceRef, right.resourceRef) &&
        left.scope === right.scope
      );
    case "live-chart":
      return (
        right.type === "live-chart" &&
        left.kind === right.kind &&
        left.descriptorId === right.descriptorId &&
        left.nodeId === right.nodeId
      );
    case "live-chart-point":
      return (
        right.type === "live-chart-point" &&
        left.kind === right.kind &&
        left.descriptorId === right.descriptorId &&
        left.seriesId === right.seriesId &&
        left.pointIndex === right.pointIndex &&
        left.revision === right.revision &&
        left.nodeId === right.nodeId
      );
    case "planar-monitor":
      return (
        right.type === "planar-monitor" &&
        left.kind === right.kind &&
        left.monitorId === right.monitorId &&
        left.nodeId === right.nodeId &&
        left.visualizationTargetId === right.visualizationTargetId
      );
    case "fdm-domain":
      return (
        right.type === "fdm-domain" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        nullableStringEquals(left.objectId, right.objectId) &&
        nullableStringEquals(left.layerId, right.layerId) &&
        nullableStringEquals(left.regionId, right.regionId) &&
        left.scope === right.scope &&
        left.visualizationTargetId === right.visualizationTargetId
      );
    case "fdm-cell":
      return (
        right.type === "fdm-cell" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.visualizationTargetId === right.visualizationTargetId &&
        left.cellOrdinal === right.cellOrdinal &&
        left.ijk[0] === right.ijk[0] &&
        left.ijk[1] === right.ijk[1] &&
        left.ijk[2] === right.ijk[2] &&
        left.maskState === right.maskState &&
        left.numericRegionId === right.numericRegionId &&
        left.regionId === right.regionId &&
        left.gridFingerprint === right.gridFingerprint &&
        left.membershipRevision === right.membershipRevision
      );
    case "scene-object":
      return (
        right.type === "scene-object" &&
        left.initialMeshTab === right.initialMeshTab &&
        left.cadRequest === right.cadRequest &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.objectId === right.objectId &&
        left.objectRole === right.objectRole &&
        nullableStringEquals(left.antennaResourceId, right.antennaResourceId) &&
        left.antennaResourceKind === right.antennaResourceKind &&
        nullableStringEquals(left.extensionId, right.extensionId) &&
        nullableStringEquals(left.geometryNodeId, right.geometryNodeId) &&
        nullableStringEquals(left.operandId, right.operandId) &&
        nullableStringEquals(left.regionId, right.regionId) &&
        nullableStringEquals(left.carrierPartId, right.carrierPartId) &&
        (left.boundaryFaceIndex ?? null) ===
          (right.boundaryFaceIndex ?? null) &&
        (left.globalCellOrdinal ?? null) ===
          (right.globalCellOrdinal ?? null) &&
        nullableStringEquals(left.elementFamily, right.elementFamily) &&
        left.visualizationTargetId === right.visualizationTargetId
      );
    case "airbox":
      return (
        right.type === "airbox" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.availability === right.availability &&
        nullableStringEquals(left.contractGap, right.contractGap) &&
        left.executionState === right.executionState &&
        left.resourceState === right.resourceState &&
        nullableStringEquals(left.carrierPartId, right.carrierPartId) &&
        (left.boundaryFaceIndex ?? null) ===
          (right.boundaryFaceIndex ?? null) &&
        (left.globalCellOrdinal ?? null) ===
          (right.globalCellOrdinal ?? null) &&
        nullableStringEquals(left.elementFamily, right.elementFamily) &&
        left.visualizationTargetId === right.visualizationTargetId
      );
    case "mesh-part":
      return (
        right.type === "mesh-part" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        nullableStringEquals(left.carrierPartId, right.carrierPartId) &&
        nullableStringEquals(left.objectId, right.objectId) &&
        (left.boundaryFaceIndex ?? null) ===
          (right.boundaryFaceIndex ?? null) &&
        (left.globalCellOrdinal ?? null) ===
          (right.globalCellOrdinal ?? null) &&
        nullableStringEquals(left.elementFamily, right.elementFamily) &&
        left.visualizationTargetId === right.visualizationTargetId
      );
    case "mesh-quality-element":
      return (
        right.type === "mesh-quality-element" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.elementIndex === right.elementIndex &&
        nullableStringEquals(left.metric, right.metric) &&
        centroidEquals(left.centroid, right.centroid) &&
        nullableStringEquals(left.artifactId, right.artifactId) &&
        nullableStringEquals(left.generationId, right.generationId) &&
        left.meshRevision === right.meshRevision &&
        left.visualizationTargetId === right.visualizationTargetId
      );
    case "mesh-quality-metric":
      return (
        right.type === "mesh-quality-metric" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.metric === right.metric &&
        left.visualizationTargetId === right.visualizationTargetId
      );
    case "cross-section-draft":
      return (
        right.type === "cross-section-draft" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.draftId === right.draftId &&
        left.visualizationTargetId === right.visualizationTargetId
      );
    case "planar-monitor-draft":
      return (
        right.type === "planar-monitor-draft" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.draftId === right.draftId &&
        left.visualizationTargetId === right.visualizationTargetId
      );
    case "cross-section-plot":
      return (
        right.type === "cross-section-plot" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.plotId === right.plotId &&
        left.visualizationTargetId === right.visualizationTargetId
      );
    case "physics-coupling":
      return (
        right.type === "physics-coupling" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.couplingId === right.couplingId
      );
    case "spin-transport":
      return (
        right.type === "spin-transport" &&
        left.draft === right.draft &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.regionId === right.regionId &&
        left.spinTransportId === right.spinTransportId &&
        left.spinTransportIndex === right.spinTransportIndex
      );
    case "tunnel-barrier":
      return (
        right.type === "tunnel-barrier" &&
        left.draft === right.draft &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.tunnelBarrierId === right.tunnelBarrierId &&
        left.tunnelBarrierIndex === right.tunnelBarrierIndex
      );
    case "exchange-bias":
      return (
        right.type === "exchange-bias" &&
        left.draft === right.draft &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.exchangeBiasId === right.exchangeBiasId &&
        left.exchangeBiasIndex === right.exchangeBiasIndex
      );
    case "interfacial-anisotropy":
      return (
        right.type === "interfacial-anisotropy" &&
        left.draft === right.draft &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.interfacialAnisotropyId === right.interfacialAnisotropyId &&
        left.interfacialAnisotropyIndex === right.interfacialAnisotropyIndex
      );
    case "external-circuit":
      return (
        right.type === "external-circuit" &&
        left.draft === right.draft &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.externalCircuitId === right.externalCircuitId &&
        left.externalCircuitIndex === right.externalCircuitIndex
      );
    case "current-transport":
      return (
        right.type === "current-transport" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.currentTransportId === right.currentTransportId &&
        left.currentTransportIndex === right.currentTransportIndex
      );
    case "structured-current-closure":
      return (
        right.type === "structured-current-closure" &&
        left.currentTransportId === right.currentTransportId &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.structuredCurrentClosureId === right.structuredCurrentClosureId
      );
    case "structured-current-source-cut":
      return (
        right.type === "structured-current-source-cut" &&
        left.currentTransportId === right.currentTransportId &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.structuredCurrentClosureId === right.structuredCurrentClosureId &&
        left.structuredCurrentSourceCutId === right.structuredCurrentSourceCutId
      );
    case "spin-interface":
      return (
        right.type === "spin-interface" &&
        left.draft === right.draft &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.spinInterfaceId === right.spinInterfaceId &&
        left.spinInterfaceIndex === right.spinInterfaceIndex &&
        left.spinInterfaceOwnerId === right.spinInterfaceOwnerId
      );
    case "spin-torque":
      return (
        right.type === "spin-torque" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.spinTorqueId === right.spinTorqueId &&
        left.spinTorqueIndex === right.spinTorqueIndex
      );
    case "oersted-field":
      return (
        right.type === "oersted-field" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.oerstedFieldId === right.oerstedFieldId &&
        left.oerstedFieldIndex === right.oerstedFieldIndex
      );
    case "physics-module":
      return (
        right.type === "physics-module" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.physicsModuleId === right.physicsModuleId &&
        left.physicsModuleKind === right.physicsModuleKind &&
        left.physicsScopeKind === right.physicsScopeKind &&
        left.physicsActivation === right.physicsActivation &&
        left.regionId === right.regionId &&
        arrayEquals(left.physicsScopeObjectIds, right.physicsScopeObjectIds)
      );
    case "physics-field-drive":
      return (
        right.type === "physics-field-drive" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.fieldDriveId === right.fieldDriveId &&
        left.fieldDriveKind === right.fieldDriveKind &&
        left.draft === right.draft &&
        left.sourceObjectId === right.sourceObjectId
      );
    case "mechanical-bc":
      return (
        right.type === "mechanical-bc" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.mechanicalBcIndex === right.mechanicalBcIndex &&
        left.draft === right.draft &&
        left.defaultKind === right.defaultKind
      );
    case "acoustic-drive":
      return (
        right.type === "acoustic-drive" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.acousticDriveId === right.acousticDriveId &&
        left.draft === right.draft &&
        left.defaultKind === right.defaultKind
      );
    case "electric-bc":
      return (
        right.type === "electric-bc" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.electricBcIndex === right.electricBcIndex &&
        left.draft === right.draft &&
        left.defaultKind === right.defaultKind
      );
    case "mechanical-interface":
      return (
        right.type === "mechanical-interface" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.mechanicalInterfaceId === right.mechanicalInterfaceId &&
        left.draft === right.draft &&
        left.defaultKind === right.defaultKind
      );
    case "analysis-chart":
      return (
        right.type === "analysis-chart" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.chartId === right.chartId &&
        left.tableId === right.tableId
      );
    case "analysis-chart-point":
      return (
        right.type === "analysis-chart-point" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.chartId === right.chartId &&
        left.tableId === right.tableId &&
        left.seriesId === right.seriesId &&
        nullableStringEquals(left.stageId, right.stageId) &&
        (left.pointId ?? null) === (right.pointId ?? null) &&
        left.quantity === right.quantity &&
        left.rowIndex === right.rowIndex &&
        left.x === right.x &&
        left.y === right.y &&
        left.snapshotId === right.snapshotId &&
        nullableStringEquals(left.resourceRef, right.resourceRef) &&
        nullableStringEquals(left.targetId, right.targetId) &&
        nullableStringEquals(left.targetKind, right.targetKind) &&
        nullableStringEquals(left.quantityId, right.quantityId) &&
        nullableStringEquals(left.meshIdentity, right.meshIdentity) &&
        nullableStringEquals(left.fieldOrientation, right.fieldOrientation) &&
        nullableStringEquals(left.measurementAxis, right.measurementAxis) &&
        (left.fieldRevision ?? null) === (right.fieldRevision ?? null)
      );
    case "quick-chart":
      return (
        right.type === "quick-chart" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.chartId === right.chartId &&
        left.tableId === right.tableId &&
        left.xAxisId === right.xAxisId &&
        left.selectedSeriesIds.length === right.selectedSeriesIds.length &&
        left.selectedSeriesIds.every((id, index) => id === right.selectedSeriesIds[index]) &&
        left.range?.fromSI === right.range?.fromSI &&
        left.range?.toSI === right.range?.toSI &&
        recordEquals(left.displayUnits, right.displayUnits)
      );
    case "study":
      return (
        right.type === "study" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId
      );
    case "hysteresis-snapshot":
      return (
        right.type === "hysteresis-snapshot" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.stageId === right.stageId &&
        left.stageIndex === right.stageIndex &&
        left.pointId === right.pointId &&
        left.snapshotId === right.snapshotId &&
        left.quantityId === right.quantityId &&
        nullableStringEquals(left.resourceRef, right.resourceRef) &&
        nullableStringEquals(left.meshIdentity, right.meshIdentity) &&
        nullableStringEquals(left.fieldOrientation, right.fieldOrientation) &&
        nullableStringEquals(left.measurementAxis, right.measurementAxis) &&
        (left.fieldRevision ?? null) === (right.fieldRevision ?? null) &&
        left.targetId === right.targetId
      );
    case "study-stage":
      return (
        right.type === "study-stage" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.stageId === right.stageId &&
        left.stageIndex === right.stageIndex &&
        nullableStringEquals(
          left.hysteresisExecutionNodeId,
          right.hysteresisExecutionNodeId,
        ) &&
        nullableStringEquals(
          left.hysteresisExecutionNodeKind,
          right.hysteresisExecutionNodeKind,
        ) &&
        (left.hysteresisPointId ?? null) ===
          (right.hysteresisPointId ?? null) &&
        nullableStringEquals(
          left.hysteresisSelectionRef,
          right.hysteresisSelectionRef,
        ) &&
        nullableStringEquals(left.resourceRef, right.resourceRef)
      );
    case "frequency-domain":
      return (
        right.type === "frequency-domain" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.availability === right.availability &&
        nullableStringEquals(left.contractGap, right.contractGap) &&
        nullableStringEquals(left.analysisRunId, right.analysisRunId) &&
        nullableStringEquals(left.analysisStageId, right.analysisStageId) &&
        nullableStringEquals(left.datasetId, right.datasetId) &&
        nullableStringEquals(left.datasetRevision, right.datasetRevision) &&
        nullableStringEquals(left.artifactPath, right.artifactPath) &&
        nullableStringEquals(left.branchId, right.branchId) &&
        nullableStringEquals(left.calculationMode, right.calculationMode) &&
        nullableStringEquals(left.detail, right.detail) &&
        (left.artifactRevision ?? null) === (right.artifactRevision ?? null) &&
        nullableStringEquals(left.equilibriumId, right.equilibriumId) &&
        nullableStringEquals(left.fieldId, right.fieldId) &&
        nullableStringEquals(left.fitId, right.fitId) &&
        (left.fmrPeakIndex ?? null) === (right.fmrPeakIndex ?? null) &&
        (left.frequencyHz ?? null) === (right.frequencyHz ?? null) &&
        left.frequencyIndex === right.frequencyIndex &&
        nullableStringEquals(left.kContextKind, right.kContextKind) &&
        nullableStringEquals(left.normalization, right.normalization) &&
        (left.kPathCoordinateRadPerM ?? null) ===
          (right.kPathCoordinateRadPerM ?? null) &&
        left.modeIndex === right.modeIndex &&
        nullableStringEquals(left.modeId, right.modeId) &&
        nullableStringEquals(left.observableId, right.observableId) &&
        nullableStringEquals(left.pointId, right.pointId) &&
        left.rawModeIndex === right.rawModeIndex &&
        nullableStringEquals(left.representation, right.representation) &&
        nullableStringEquals(left.resourceRef, right.resourceRef) &&
        left.resourceState === right.resourceState &&
        nullableStringEquals(left.sampleId, right.sampleId) &&
        left.sampleIndex === right.sampleIndex &&
        left.executionState === right.executionState &&
        nullableStringEquals(left.source, right.source) &&
        nullableStringEquals(left.studyProduct, right.studyProduct) &&
        nullableStringEquals(left.viewId, right.viewId) &&
        centroidEquals(left.wavevectorKf, right.wavevectorKf)
      );
    case "mode-visualization":
      return (
        right.type === "mode-visualization" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.objectId === right.objectId &&
        nullableStringEquals(left.analysisRunId, right.analysisRunId) &&
        nullableStringEquals(left.analysisStageId, right.analysisStageId) &&
        (left.artifactRevision ?? null) === (right.artifactRevision ?? null) &&
        nullableStringEquals(left.equilibriumId, right.equilibriumId) &&
        left.fieldId === right.fieldId &&
        left.source === right.source &&
        (left.frequencyHz ?? null) === (right.frequencyHz ?? null) &&
        left.frequencyIndex === right.frequencyIndex &&
        nullableStringEquals(left.kContextKind, right.kContextKind) &&
        nullableStringEquals(left.normalization, right.normalization) &&
        (left.kPathCoordinateRadPerM ?? null) ===
          (right.kPathCoordinateRadPerM ?? null) &&
        left.modeIndex === right.modeIndex &&
        nullableStringEquals(left.representation, right.representation) &&
        nullableStringEquals(left.resourceRef, right.resourceRef) &&
        left.sampleIndex === right.sampleIndex &&
        nullableStringEquals(left.studyProduct, right.studyProduct) &&
        nullableStringEquals(left.view, right.view) &&
        left.visualizationTargetId === right.visualizationTargetId &&
        centroidEquals(left.wavevectorKf, right.wavevectorKf)
      );
    case "script-cursor":
      return (
        right.type === "script-cursor" &&
        left.kind === right.kind &&
        left.nodeId === right.nodeId &&
        left.line === right.line &&
        left.column === right.column &&
        left.byteStart === right.byteStart &&
        left.byteEnd === right.byteEnd &&
        nullableStringEquals(left.callee, right.callee) &&
        nullableStringEquals(left.commandId, right.commandId) &&
        nullableStringEquals(left.domain, right.domain) &&
        nullableStringEquals(left.entityId, right.entityId) &&
        nullableStringEquals(left.handleVar, right.handleVar) &&
        nullableStringEquals(left.attributeName, right.attributeName) &&
        nullableStringEquals(left.constName, right.constName) &&
        (left.cellIndex ?? null) === (right.cellIndex ?? null) &&
        nullableStringEquals(left.cellTitle, right.cellTitle)
      );
  }
}

function analysisResultFieldRefEquals(
  left: AnalysisResultSelectionRef["fieldRef"],
  right: AnalysisResultSelectionRef["fieldRef"],
): boolean {
  if (left === right) return true;
  if (!left || !right) return false;
  return (
    left.field_id === right.field_id &&
    left.field_revision === right.field_revision &&
    left.resource_key === right.resource_key &&
    left.status === right.status &&
    left.quantity_id === right.quantity_id &&
    left.representation === right.representation &&
    left.mesh_ref?.mesh_id === right.mesh_ref?.mesh_id &&
    left.mesh_ref?.mesh_revision === right.mesh_ref?.mesh_revision &&
    left.mesh_ref?.topology_fingerprint === right.mesh_ref?.topology_fingerprint
  );
}

export function selectionSnapshotEquals(
  previous: Selection,
  next: Selection,
): boolean {
  return (
    previous.kind === next.kind &&
    previous.label === next.label &&
    previous.objectId === next.objectId &&
    arrayEquals(
      orderedSelectedObjectIds(previous),
      orderedSelectedObjectIds(next),
    ) &&
    previous.nodeId === next.nodeId &&
    previous.moduleSource === next.moduleSource &&
    selectionRefEquals(previous.ref, next.ref)
  );
}
