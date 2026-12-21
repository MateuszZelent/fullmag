import type {
  FdmDomainSelectionScope,
  FdmDomainSelectionKind,
  ModelScopeSelectionKind,
  RegionVisualizationTargetId,
  Selection,
  SelectionRef,
} from "@/kernel/selection/selectionTypes";
import {
  modeVisualizationTargetId,
  visualizationTargetIdForSceneObject,
} from "@/kernel/selection/selectionTypes";
export {
  LEGACY_SELECTION_KIND_REDIRECTS,
  resolveCanonicalSelection,
  resolveCanonicalSelectionKind,
} from "@/kernel/selection/legacySelectionRedirects";
import type { KernelApi, ModuleId } from "@/kernel/types";
import type { AnalysisFieldOverlaySource } from "@/kernel/visualization/AnalysisFieldOverlayController";
import type { PostprocessingDefinitionKind } from "@/shared/domain/analysis/postprocessingTypes";
import { targetForFdmNativeLayer } from "@/kernel/visualization/ObjectVisualizationController";
import { selectCrossSectionPlot } from "@/kernel/workspace/crossSectionWorkspace";
import { parsePinnedQuickChart } from "@/kernel/workspace/quickChartWorkspace";
import { analysisResultSelectionRef } from "@/shared/domain/analysis/results";

import type { ExplorerNode } from "./explorerTypes";
import { legacyStatusFacets } from "./builders/explorerNodeState";
import { buildPhysicsGraphTree, MASK_FIELD_DRIVE_MODULE_KIND } from "./builders/physicsGraphTree";

type StudyStageSelectionKind = Extract<
  SelectionRef,
  { type: "study-stage" }
>["kind"];

const STUDY_STAGE_SELECTION_KINDS = new Set<string>([
  "study.stage.action",
  "study.stage.add_field_drive",
  "study.stage.antenna_field_solve",
  "study.stage.autosave",
  "study.stage.eigenmodes",
  "study.stage.eigenmodes.setup",
  "study.stage.eigenmodes.calculation_mode",
  "study.stage.eigenmodes.equilibrium",
  "study.stage.eigenmodes.operator",
  "study.stage.eigenmodes.boundary",
  "study.stage.eigenmodes.periodic_pairs",
  "study.stage.eigenmodes.k_path",
  "study.stage.eigenmodes.solver",
  "study.stage.eigenmodes.outputs",
  "study.stage.eigenmodes.diagnostics",
  "study.stage.frequency_response",
  "study.stage.frequency_response.setup",
  "study.stage.frequency_response.calculation_mode",
  "study.stage.frequency_response.equilibrium",
  "study.stage.frequency_response.operator",
  "study.stage.frequency_response.boundary",
  "study.stage.frequency_response.periodic_pairs",
  "study.stage.frequency_response.k_grid",
  "study.stage.frequency_response.excitation",
  "study.stage.frequency_response.sweep",
  "study.stage.frequency_response.solver",
  "study.stage.frequency_response.outputs",
  "study.stage.frequency_response.diagnostics",
  "study.stage.fft_response",
  "study.stage.hysteresis",
  "study.stage.mask_field_drive",
  "study.stage.relax",
  "study.stage.run",
  "study.stage.table_autosave",
  "study.stage.change_device",
  "study.stage.save_state",
  "study.stage.set_field",
  "study.stage.sweep_loop",
]);

const FDM_DOMAIN_SELECTION_KINDS = new Set<FdmDomainSelectionKind>([
  "mesh.grid",
  "mesh.grid.descriptor",
  "mesh.grid.common",
  "mesh.grid.layers",
  "mesh.grid.layer",
  "mesh.grid.layer.native-grid",
  "mesh.grid.layer.mask",
  "mesh.grid.layer.transfer",
  "mesh.grid.layer.provenance",
  "mesh.grid.magnetic-support",
  "mesh.grid.active-unassigned",
  "mesh.grid.mask",
  "mesh.grid.provenance",
  "mesh.grid.region",
  "mesh.grid.universe-outside-support",
]);

const FDM_DOMAIN_SELECTION_SCOPES: Record<
  FdmDomainSelectionKind,
  FdmDomainSelectionScope
> = {
  "mesh.grid": "domain",
  "mesh.grid.active-unassigned": "active-unassigned",
  "mesh.grid.descriptor": "descriptor",
  "mesh.grid.common": "common",
  "mesh.grid.layers": "layers",
  "mesh.grid.layer": "layer",
  "mesh.grid.layer.native-grid": "layer-native-grid",
  "mesh.grid.layer.mask": "layer-mask",
  "mesh.grid.layer.transfer": "layer-transfer",
  "mesh.grid.layer.provenance": "layer-provenance",
  "mesh.grid.magnetic-support": "magnetic-support",
  "mesh.grid.mask": "mask",
  "mesh.grid.provenance": "provenance",
  "mesh.grid.region": "region",
  "mesh.grid.universe-outside-support": "universe-outside-support",
};

const MODEL_SCOPE_IDS: Readonly<Partial<Record<ExplorerNode["kind"], string>>> = {
  "session.root": "session",
  "universe.root": "universe",
  "objects.root": "objects",
  "definitions.root": "definitions",
  "model.frozen-spins": "frozen-spins",
  "model.planar.monitors": "planar-monitors",
  "visualizations-2d.root": "visualizations-2d",
  "physics.couplings": "couplings",
  "physics.field-drives": "field-drives",
  "physics.mechanical-bcs": "mechanical-bcs",
  "physics.acoustic-drives": "acoustic-drives",
  "physics.electric-bcs": "electric-bcs",
  "physics.mechanical-interfaces": "mechanical-interfaces",
  "physics.scope.global": "global",
  "physics.scope.cross-object": "cross-object",
  "physics.scope.unresolved": "unresolved",
  "resources.root": "resources",
  "results.root": "results",
  "jobs.root": "jobs",
  "diagnostics.root": "diagnostics",
};

function isFdmDomainSelectionKind(
  kind: ExplorerNode["kind"],
): kind is FdmDomainSelectionKind {
  return FDM_DOMAIN_SELECTION_KINDS.has(kind as FdmDomainSelectionKind);
}

function isStudyStageSelectionKind(
  kind: ExplorerNode["kind"],
): kind is StudyStageSelectionKind {
  return STUDY_STAGE_SELECTION_KINDS.has(kind);
}

function extensionIdFromNode(node: ExplorerNode): string | undefined {
  if (node.extensionId) return node.extensionId;
  if (node.kind === "object.extension.topological-charge") {
    return "topological_charge";
  }
  return undefined;
}

function modeVisualizationSourceFromNode(
  node: ExplorerNode,
): AnalysisFieldOverlaySource | null {
  if (node.analysisFieldSource) return node.analysisFieldSource;
  if (node.fieldId?.startsWith("analysis:eigen:")) return "eigen-mode";
  if (node.fieldId?.startsWith("analysis:frequency-response:")) {
    return "frequency-response";
  }
  return null;
}

function postprocessingDefinitionKindFromNode(
  node: ExplorerNode,
): PostprocessingDefinitionKind | null {
  if (node.kind.startsWith("results.analysis_views")) return "analysis_view";
  if (node.kind.startsWith("results.derived_values")) return "derived_value";
  if (node.kind.startsWith("results.tables")) return "table";
  if (node.kind.startsWith("results.exports")) return "export";
  return null;
}

function postprocessingRootKind(
  definitionKind: PostprocessingDefinitionKind,
): ExplorerNode["kind"] {
  if (definitionKind === "analysis_view") return "results.analysis_views.root";
  if (definitionKind === "derived_value") return "results.derived_values.root";
  if (definitionKind === "table") return "results.tables.root";
  return "results.exports.root";
}

export function selectionRefFromNode(node: ExplorerNode): SelectionRef | null {
  if (
    node.kind === "results.pinned_visualizations.root" &&
    node.analysisPinnedGroup === true
  ) {
    if (!node.analysisRunId || !node.analysisModuleId) return null;
    return {
      kind: "results.pinned_visualizations.root",
      moduleId: node.analysisModuleId,
      nodeId: node.id,
      runId: node.analysisRunId,
      type: "analysis-pinned-group",
    };
  }

  if (node.kind === "results.observation_frame" && node.observationFrame) {
    const frame = node.observationFrame;
    return {
      acceptedRevision: frame.accepted_state_ref.generation.accepted_revision,
      acceptedStep: frame.accepted_state_ref.id.accepted_step,
      adapterId: frame.adapter_id,
      frameId: frame.frame_id,
      kind: "results.observation_frame",
      nodeId: node.id,
      runId: frame.run_id,
      runtimeEpoch: frame.accepted_state_ref.generation.runtime_epoch,
      stageId: frame.stage_id,
      stateDigest: frame.accepted_state_ref.id.state_digest,
      type: "observation-frame",
    };
  }

  if (node.kind === "results.hysteresis.dataset") {
    if (
      !node.analysisRunId ||
      !node.analysisStageId ||
      !node.datasetId ||
      !node.datasetRevision
    ) {
      return null;
    }
    return analysisResultSelectionRef({
      datasetId: node.datasetId,
      datasetRevision: node.datasetRevision,
      focus: "dataset",
      runId: node.analysisRunId,
      stageId: node.analysisStageId,
      nodeId: node.id,
    });
  }

  if (
    node.kind === "object.frozen-spins" &&
    node.constraintId
  ) {
    return {
      constraintId: node.constraintId,
      kind: "object.frozen-spins",
      nodeId: node.id,
      ...(node.objectId ? { objectId: node.objectId } : {}),
      ...(node.objectRole ? { objectRole: node.objectRole } : {}),
      ...(node.regionId ? { regionId: node.regionId } : {}),
      type: "frozen-spins",
    };
  }

  if (node.runtimeDescriptorId && node.runtimeResourceKey) {
    return {
      descriptorId: node.runtimeDescriptorId,
      kind: node.kind,
      nodeId: node.id,
      resourceKey: node.runtimeResourceKey,
      type: "runtime-explorer",
    };
  }

  if (node.kind === "results.quick_chart") {
    const descriptor = parsePinnedQuickChart(node);
    if (!descriptor) return null;
    return {
      chartId: descriptor.chartId,
      displayUnits: descriptor.displayUnits,
      kind: "results.quick_chart",
      nodeId: node.id,
      range: descriptor.range,
      selectedSeriesIds: descriptor.selectedSeriesIds,
      tableId: descriptor.tableId,
      type: "quick-chart",
      xAxisId: descriptor.xAxisId,
    };
  }

  const postprocessingKind = postprocessingDefinitionKindFromNode(node);
  if (postprocessingKind) {
    return {
      artifactKind: node.postprocessingArtifactKind ?? null,
      catalogRevision: node.postprocessingCatalogRevision ?? null,
      contractGap: node.postprocessingContractGap ?? null,
      definitionKind: postprocessingKind,
      freshness: node.postprocessingFreshness ?? "unknown",
      kind: node.kind,
      nodeId: node.id,
      ownerId: node.postprocessingOwnerId ?? null,
      ownerKind: node.postprocessingOwnerKind ?? null,
      ownerReadiness: node.postprocessingOwnerReadiness ?? "unavailable",
      ownerResourceRevision: node.postprocessingResourceRevision ?? null,
      ownerSchemaRevision: node.postprocessingSchemaRevision ?? null,
      resourceRef: node.resourceRef ?? null,
      scope: node.kind.endsWith(".root") ? "root" : "definition",
      type: "postprocessing",
    };
  }

  if (node.kind === "mesh.unassigned.part" && node.meshPartId) {
    return {
      carrierPartId: node.meshPartId,
      kind: "mesh-part",
      nodeId: node.id,
      objectId: null,
      type: "mesh-part",
      visualizationTargetId:
        node.visualizationTargetId ?? node.meshPartId,
    };
  }

  // Visualization and Debug are public Airbox controls.  The FDM structured
  // grid is a renderer carrier, not a second user-facing target.  Normalize
  // old persisted FDM selections here as well as newly authored nodes.
  if (
    node.kind === "airbox.visualization" ||
    node.kind === "airbox.visualization.debug"
  ) {
    return {
      ...airboxStateFacets(node),
      ...(node.contractGap !== undefined ? { contractGap: node.contractGap } : {}),
      kind: node.kind,
      nodeId: node.id,
      type: "airbox",
      visualizationTargetId: "airbox",
    };
  }

  if (isFdmDomainSelectionKind(node.kind)) {
    if (node.kind === "mesh.grid.region" && !node.regionId) return null;
    const nativeLayerTarget =
      node.layerId && node.kind.startsWith("mesh.grid.layer")
        ? (targetForFdmNativeLayer(node.layerId).id as `fdm-native-layer:${string}`)
        : null;
    return {
      kind: node.kind,
      nodeId: node.id,
      ...(node.objectId ? { objectId: node.objectId } : {}),
      ...(node.layerId ? { layerId: node.layerId } : {}),
      ...(node.kind === "mesh.grid.region" ? { regionId: node.regionId } : {}),
      scope: FDM_DOMAIN_SELECTION_SCOPES[node.kind],
      type: "fdm-domain",
      visualizationTargetId:
        node.kind === "mesh.grid.universe-outside-support"
          ? "airbox"
          : node.kind === "mesh.grid.region" && node.objectId && node.regionId
            ? visualizationTargetIdForSceneObject(
                node.objectId,
                node.regionId,
              ) as RegionVisualizationTargetId
            : nativeLayerTarget ?? "fdm-domain",
    };
  }

  if (
    node.kind === "fdm.cell" &&
    node.cellOrdinal &&
    node.cellIJK &&
    node.gridFingerprint &&
    node.membershipRevision &&
    node.cellMaskState
  ) {
    return {
      cellOrdinal: node.cellOrdinal,
      gridFingerprint: node.gridFingerprint,
      ijk: node.cellIJK,
      kind: "fdm.cell",
      maskState: node.cellMaskState,
      membershipRevision: node.membershipRevision,
      nodeId: "model:mesh:grid",
      numericRegionId: node.numericRegionId ?? null,
      regionId: node.regionId ?? null,
      type: "fdm-cell",
      visualizationTargetId: "fdm-domain",
    };
  }

  if (node.kind === "mesh.unassigned") {
    return {
      kind: "mesh-part",
      nodeId: "model:mesh:unassigned",
      objectId: null,
      type: "mesh-part",
      visualizationTargetId: "mesh:unassigned",
    };
  }

  if (isFrequencyDomainSelectionNode(node)) {
    return {
      ...(node.analysisRunId ? { analysisRunId: node.analysisRunId } : {}),
      ...(node.analysisStageId ? { analysisStageId: node.analysisStageId } : {}),
      ...(node.artifactRevision !== undefined
        ? { artifactRevision: node.artifactRevision }
        : {}),
      ...(node.datasetId ? { datasetId: node.datasetId } : {}),
      ...(node.datasetRevision ? { datasetRevision: node.datasetRevision } : {}),
      ...(node.availability ? { availability: node.availability } : {}),
      ...(node.contractGap !== undefined ? { contractGap: node.contractGap } : {}),
      ...(node.equilibriumId ? { equilibriumId: node.equilibriumId } : {}),
      ...(node.executionState ? { executionState: node.executionState } : {}),
      ...(node.kContextKind ? { kContextKind: node.kContextKind } : {}),
      ...(node.normalization ? { normalization: node.normalization } : {}),
      ...(node.artifactPath ? { artifactPath: node.artifactPath } : {}),
      ...(node.branchId ? { branchId: node.branchId } : {}),
      ...(node.calculationMode ? { calculationMode: node.calculationMode } : {}),
      ...(node.fieldId ? { fieldId: node.fieldId } : {}),
      ...(node.fmrPeakIndex !== undefined
        ? { fmrPeakIndex: node.fmrPeakIndex }
        : {}),
      ...(node.frequencyIndex !== undefined
        ? { frequencyIndex: node.frequencyIndex }
        : {}),
      ...(node.frequencyHz !== undefined ? { frequencyHz: node.frequencyHz } : {}),
      kind: node.kind,
      ...(node.kPathCoordinateRadPerM !== undefined
        ? { kPathCoordinateRadPerM: node.kPathCoordinateRadPerM }
        : {}),
      ...(node.modeIndex !== undefined ? { modeIndex: node.modeIndex } : {}),
      ...(node.modeId ? { modeId: node.modeId } : {}),
      nodeId: node.id,
      ...(node.observableId ? { observableId: node.observableId } : {}),
      ...(node.resourceRef ? { resourceRef: node.resourceRef } : {}),
      ...(node.resourceState ? { resourceState: node.resourceState } : {}),
      ...(node.sampleId ? { sampleId: node.sampleId } : {}),
      ...(node.analysisFieldRepresentation
        ? { representation: node.analysisFieldRepresentation }
        : {}),
      ...(node.sampleIndex !== undefined ? { sampleIndex: node.sampleIndex } : {}),
      ...(node.analysisFieldSource ? { source: node.analysisFieldSource } : {}),
      ...(node.studyProduct ? { studyProduct: node.studyProduct } : {}),
      type: "frequency-domain",
      ...(node.wavevectorKf ? { wavevectorKf: node.wavevectorKf } : {}),
    };
  }

  if (
    node.objectId &&
    node.fieldId &&
    node.kind === "object.mode_visualization"
  ) {
    const source = modeVisualizationSourceFromNode(node);
    if (!source) return null;
    return {
      ...(node.analysisRunId ? { analysisRunId: node.analysisRunId } : {}),
      ...(node.analysisStageId ? { analysisStageId: node.analysisStageId } : {}),
      ...(node.artifactRevision !== undefined
        ? { artifactRevision: node.artifactRevision }
        : {}),
      ...(node.equilibriumId ? { equilibriumId: node.equilibriumId } : {}),
      fieldId: node.fieldId,
      ...(node.frequencyIndex !== undefined
        ? { frequencyIndex: node.frequencyIndex }
        : {}),
      ...(node.frequencyHz !== undefined ? { frequencyHz: node.frequencyHz } : {}),
      kind: node.kind,
      ...(node.kContextKind ? { kContextKind: node.kContextKind } : {}),
      ...(node.normalization ? { normalization: node.normalization } : {}),
      ...(node.kPathCoordinateRadPerM !== undefined
        ? { kPathCoordinateRadPerM: node.kPathCoordinateRadPerM }
        : {}),
      ...(node.modeIndex !== undefined ? { modeIndex: node.modeIndex } : {}),
      nodeId: node.id,
      objectId: node.objectId,
      ...(node.resourceRef ? { resourceRef: node.resourceRef } : {}),
      ...(node.analysisFieldRepresentation
        ? { representation: node.analysisFieldRepresentation }
        : {}),
      ...(node.sampleIndex !== undefined ? { sampleIndex: node.sampleIndex } : {}),
      source,
      ...(node.studyProduct ? { studyProduct: node.studyProduct } : {}),
      type: "mode-visualization",
      ...(node.analysisFieldView ? { view: node.analysisFieldView } : {}),
      visualizationTargetId: modeVisualizationTargetId(
        node.objectId,
        source,
        node.fieldId,
      ),
      ...(node.wavevectorKf ? { wavevectorKf: node.wavevectorKf } : {}),
    };
  }

  if (
    node.objectId &&
    (node.kind === "object.root" ||
      node.kind === "object.geometry" ||
      node.kind === "object.geometry.node" ||
      node.kind === "object.antenna" ||
      node.kind === "object.antenna.geometry" ||
      node.kind === "object.antenna.regional" ||
      node.kind === "object.antenna.terminals" ||
      node.kind === "object.antenna.conductor" ||
      node.kind === "object.antenna.port" ||
      node.kind === "object.antenna.solution" ||
      node.kind === "object.antenna.projection" ||
      node.kind === "object.antenna.drive" ||
      node.kind === "object.antenna.spectrum" ||
      node.kind === "object.antenna.visualization" ||
      node.kind === "object.material" ||
      node.kind === "object.physics" ||
      node.kind === "object.physics.scope" ||
      node.kind === "object.regions" ||
      node.kind === "object.region" ||
      node.kind === "object.region.geometry" ||
      node.kind === "object.region.shape" ||
      node.kind === "object.region.mesh" ||
      node.kind === "object.region.magnetic-parameters" ||
      node.kind === "object.region.material" ||
      node.kind === "object.region.texture" ||
      node.kind === "object.region.visualization" ||
      node.kind === "object.region.visualization.debug" ||
      node.kind === "object.region.regions" ||
      node.kind === "object.region.diagnostics" ||
      node.kind === "object.region-magnetic-texture" ||
      node.kind === "object.magnetic-parameters" ||
      node.kind === "object.absorbing-boundary" ||
      node.kind === "object.magnetic-texture" ||
      node.kind === "object.magnetic-texture.asset" ||
      node.kind === "object.magnetic-texture.load" ||
      node.kind === "object.magnetic-texture.transform" ||
      node.kind === "object.mesh" ||
      node.kind === "object.extension.topological-charge" ||
      node.kind === "object.visualization" ||
      node.kind === "object.visualization.debug")
  ) {
    const extensionId = extensionIdFromNode(node);
    return {
      kind: node.kind,
      nodeId: node.id,
      objectId: node.objectId,
      ...(node.antennaResourceId
        ? { antennaResourceId: node.antennaResourceId }
        : {}),
      ...(node.antennaResourceKind
        ? { antennaResourceKind: node.antennaResourceKind }
        : {}),
      ...(extensionId ? { extensionId } : {}),
      ...(node.geometryNodeId ? { geometryNodeId: node.geometryNodeId } : {}),
      ...(node.operandId ? { operandId: node.operandId } : {}),
      ...(node.regionId ? { regionId: node.regionId } : {}),
      type: "scene-object",
      visualizationTargetId: visualizationTargetIdForSceneObject(
        node.objectId,
        node.regionId,
      ),
    };
  }

  if (
    node.kind === "airbox.root" ||
    node.kind === "airbox.mesh" ||
    node.kind === "airbox.mesh.parameters" ||
    node.kind === "airbox.mesh.quality-gates" ||
    node.kind === "airbox.mesh.statistics" ||
    node.kind === "airbox.mesh.topology" ||
    node.kind === "airbox.mesh.build" ||
    node.kind === "airbox.multilayer.target"
  ) {
    const isPublicAirboxVisualization =
      node.kind === "airbox.root" ||
      node.kind === "airbox.multilayer.target";
    return {
      ...airboxStateFacets(node),
      ...(node.contractGap !== undefined
        ? { contractGap: node.contractGap }
        : node.statusReason
          ? { contractGap: node.statusReason }
          : {}),
      kind: node.kind,
      nodeId: node.id,
      type: "airbox",
      visualizationTargetId:
        !isPublicAirboxVisualization &&
        node.visualizationTargetId === "fdm-universe-outside-support"
          ? "airbox"
          : "airbox",
    };
  }

  if (node.kind === "model.planar.monitor" && node.monitorId) {
    return {
      kind: "model.planar.monitor",
      monitorId: node.monitorId,
      nodeId: node.id,
      type: "planar-monitor",
      visualizationTargetId: `planar-monitor:${node.monitorId}`,
    };
  }

  if (node.kind === "model.planar.monitor.draft") {
    return {
      draftId: "draft",
      kind: "model.planar.monitor.draft",
      nodeId: node.id,
      type: "planar-monitor-draft",
      visualizationTargetId: "planar-monitor:draft",
    };
  }

  if (
    node.kind === "visualizations-2d.draft" ||
    (node.kind === "visualizations-2d.parameter" && node.crossSectionDraftId)
  ) {
    return {
      draftId: node.crossSectionDraftId ?? "draft",
      kind: "visualizations-2d.draft",
      nodeId: node.id,
      type: "cross-section-draft",
      visualizationTargetId: "cross-section:draft",
    };
  }

  if (
    (node.kind === "visualizations-2d.plot" ||
      node.kind === "visualizations-2d.parameter") &&
    node.crossSectionPlotId
  ) {
    return {
      kind: "visualizations-2d.plot",
      nodeId: node.id,
      plotId: node.crossSectionPlotId,
      type: "cross-section-plot",
      visualizationTargetId: `cross-section:plot:${node.crossSectionPlotId}`,
    };
  }

  if (
    node.kind === "study.root" ||
    node.kind === "study.stages" ||
    node.kind === "study.execution" ||
    node.kind === "study.recovery"
  ) {
    return {
      kind: node.kind,
      nodeId: node.id,
      type: "study",
    };
  }

  if (
    node.kind === "study.stage.action" &&
    node.stageId &&
    node.stageIndex !== undefined &&
    node.hysteresisSnapshotId &&
    node.hysteresisPointId !== undefined
  ) {
    return {
      ...(node.fieldOrientation ? { fieldOrientation: node.fieldOrientation } : {}),
      ...(node.fieldRevision !== undefined ? { fieldRevision: node.fieldRevision } : {}),
      kind: "study.stage.action",
      ...(node.measurementAxis ? { measurementAxis: node.measurementAxis } : {}),
      ...(node.meshIdentity ? { meshIdentity: node.meshIdentity } : {}),
      nodeId: node.id,
      pointId: node.hysteresisPointId,
      quantityId: "m",
      ...(node.resourceRef ? { resourceRef: node.resourceRef } : {}),
      snapshotId: node.hysteresisSnapshotId,
      stageId: node.stageId,
      stageIndex: node.stageIndex,
      targetId: `hysteresis-step:${node.stageId}:${node.hysteresisPointId}`,
      type: "hysteresis-snapshot",
    };
  }

  if (
    node.stageId &&
    node.stageIndex !== undefined &&
    isStudyStageSelectionKind(node.kind)
  ) {
    return {
      ...(node.hysteresisExecutionNodeId
        ? { hysteresisExecutionNodeId: node.hysteresisExecutionNodeId }
        : {}),
      ...(node.hysteresisExecutionNodeKind
        ? { hysteresisExecutionNodeKind: node.hysteresisExecutionNodeKind }
        : {}),
      ...(node.hysteresisPointId !== undefined
        ? { hysteresisPointId: node.hysteresisPointId }
        : {}),
      ...(node.hysteresisSelectionRef
        ? { hysteresisSelectionRef: node.hysteresisSelectionRef }
        : {}),
      ...(node.resourceRef ? { resourceRef: node.resourceRef } : {}),
      kind: node.kind,
      nodeId: node.id,
      stageId: node.stageId,
      stageIndex: node.stageIndex,
      type: "study-stage",
    };
  }

  if (node.kind === "physics.coupling" && node.couplingId) {
    return {
      couplingId: node.couplingId,
      kind: "physics.coupling",
      nodeId: node.id,
      type: "physics-coupling",
    };
  }

  if (node.kind === "physics.mechanical-bc" && node.mechanicalBcIndex !== undefined) {
    return {
      kind: "physics.mechanical-bc",
      mechanicalBcIndex: node.mechanicalBcIndex,
      nodeId: node.id,
      type: "mechanical-bc",
    };
  }

  if (node.kind === "physics.acoustic-drive" && node.acousticDriveId) {
    return {
      acousticDriveId: node.acousticDriveId,
      kind: "physics.acoustic-drive",
      nodeId: node.id,
      type: "acoustic-drive",
    };
  }

  if (node.kind === "physics.electric-bc" && node.electricBcIndex !== undefined) {
    return {
      electricBcIndex: node.electricBcIndex,
      kind: "physics.electric-bc",
      nodeId: node.id,
      type: "electric-bc",
    };
  }

  if (node.kind === "physics.mechanical-interface" && node.mechanicalInterfaceId) {
    return {
      kind: "physics.mechanical-interface",
      mechanicalInterfaceId: node.mechanicalInterfaceId,
      nodeId: node.id,
      type: "mechanical-interface",
    };
  }

  if (
    node.kind === "physics.structured-current-closure" &&
    node.currentTransportId &&
    node.structuredCurrentClosureId
  ) {
    return {
      currentTransportId: node.currentTransportId,
      kind: "physics.structured-current-closure",
      nodeId: node.id,
      structuredCurrentClosureId: node.structuredCurrentClosureId,
      type: "structured-current-closure",
    };
  }

  if (
    node.kind === "physics.structured-current-source-cut" &&
    node.currentTransportId &&
    node.structuredCurrentClosureId &&
    node.structuredCurrentSourceCutId
  ) {
    return {
      currentTransportId: node.currentTransportId,
      kind: "physics.structured-current-source-cut",
      nodeId: node.id,
      structuredCurrentClosureId: node.structuredCurrentClosureId,
      structuredCurrentSourceCutId: node.structuredCurrentSourceCutId,
      type: "structured-current-source-cut",
    };
  }

  if (
    node.kind === "physics.module" &&
    node.physicsModuleId &&
    node.physicsModuleKind &&
    node.physicsScopeKind
  ) {
    if (node.physicsModuleKind === "current_transport") {
      return {
        currentTransportId: node.physicsModuleId,
        kind: "physics.current-transport",
        nodeId: node.id,
        type: "current-transport",
      };
    }
    if (node.physicsModuleKind === "spin_transport") {
      return {
        kind: "physics.spin-transport",
        nodeId: node.id,
        spinTransportId: node.physicsModuleId,
        type: "spin-transport",
      };
    }
    if (node.physicsModuleKind === "spin_interface") {
      return {
        kind: "physics.spin-interface",
        nodeId: node.id,
        spinInterfaceId: node.physicsModuleId,
        ...(node.physicsDependencyIds?.[0]
          ? { spinInterfaceOwnerId: node.physicsDependencyIds[0] }
          : {}),
        type: "spin-interface",
      };
    }
    if (node.physicsModuleKind === "spin_torque") {
      return {
        kind: "physics.spin-torque",
        nodeId: node.id,
        spinTorqueId: node.physicsModuleId,
        type: "spin-torque",
      };
    }
    if (node.physicsModuleKind === "oersted_field") {
      return {
        kind: "physics.oersted-field",
        nodeId: node.id,
        oerstedFieldId: node.physicsModuleId,
        type: "oersted-field",
      };
    }
    if (node.physicsModuleKind === "tunnel_barrier") {
      return {
        kind: "physics.tunnel-barrier",
        nodeId: node.id,
        tunnelBarrierId: node.physicsModuleId,
        type: "tunnel-barrier",
      };
    }
    if (node.physicsModuleKind === "exchange_bias") {
      return {
        kind: "physics.exchange-bias",
        nodeId: node.id,
        exchangeBiasId: node.physicsModuleId,
        type: "exchange-bias",
      };
    }
    if (node.physicsModuleKind === "interfacial_anisotropy") {
      return {
        kind: "physics.interfacial-anisotropy",
        nodeId: node.id,
        interfacialAnisotropyId: node.physicsModuleId,
        type: "interfacial-anisotropy",
      };
    }
    if (node.physicsModuleKind === "external_circuit") {
      return {
        kind: "physics.external-circuit",
        nodeId: node.id,
        externalCircuitId: node.physicsModuleId,
        type: "external-circuit",
      };
    }
    if (node.physicsModuleKind === "regional_field_drive") {
      return {
        fieldDriveId: node.physicsModuleId,
        kind: "physics.field-drive",
        nodeId: node.id,
        type: "physics-field-drive",
      };
    }
    if (node.physicsModuleKind === MASK_FIELD_DRIVE_MODULE_KIND) {
      return {
        fieldDriveId: node.physicsModuleId,
        fieldDriveKind: "mask",
        kind: "physics.field-drive",
        nodeId: node.id,
        type: "physics-field-drive",
      };
    }
    if (node.physicsModuleKind === "acoustic_drive") {
      return {
        acousticDriveId: node.physicsModuleId,
        kind: "physics.acoustic-drive",
        nodeId: node.id,
        type: "acoustic-drive",
      };
    }
    return {
      kind: "physics.module",
      nodeId: node.id,
      physicsActivation: node.physicsActivation,
      physicsModuleId: node.physicsModuleId,
      physicsModuleKind: node.physicsModuleKind,
      physicsScopeKind: node.physicsScopeKind,
      ...(node.physicsScopeObjectIds
        ? { physicsScopeObjectIds: node.physicsScopeObjectIds }
        : {}),
      ...(node.regionId ? { regionId: node.regionId } : {}),
      type: "physics-module",
    };
  }

  const scopeId = MODEL_SCOPE_IDS[node.kind];
  if (scopeId) {
    return {
      kind: node.kind as ModelScopeSelectionKind,
      nodeId: node.id,
      scopeId,
      type: "model-scope",
    };
  }

  return null;
}

function findExplorerNode(
  nodes: readonly ExplorerNode[],
  nodeId: string | null,
): ExplorerNode | null {
  if (!nodeId) return null;
  for (const node of nodes) {
    if (node.id === nodeId) return node;
    const child = findExplorerNode(node.children ?? [], nodeId);
    if (child) return child;
  }
  return null;
}

function findExplorerNodeByKind(
  nodes: readonly ExplorerNode[],
  kind: ExplorerNode["kind"],
): ExplorerNode | null {
  for (const node of nodes) {
    if (node.kind === kind) return node;
    const child = findExplorerNodeByKind(node.children ?? [], kind);
    if (child) return child;
  }
  return null;
}

export function resolveCurrentExplorerSelectionNode(
  nodes: readonly ExplorerNode[],
  selectedNodeId: string | null,
  ref: SelectionRef | null,
  currentTree: readonly ExplorerNode[] = nodes,
): ExplorerNode | null {
  const selected = findExplorerNode(nodes, selectedNodeId);
  if (selected) return selected;
  if (ref?.type === "scene-object" && ref.kind === "object.absorbing-boundary") {
    return findExplorerNode(currentTree, `model:object:${ref.objectId}`);
  }
  if (ref?.type !== "postprocessing") return null;
  // A definition selection is tied to an immutable owner identity. If that
  // owner is no longer in the current snapshot, never silently retarget the
  // selection to a family root with different semantics.
  if (ref.scope === "definition") return null;
  const rootKind = postprocessingRootKind(ref.definitionKind);
  const familyRoot = findExplorerNodeByKind(currentTree, rootKind);
  if (familyRoot) return familyRoot;
  const resultsRoot = findExplorerNodeByKind(currentTree, "results.root");
  return resultsRoot?.availability === "unavailable" ? resultsRoot : null;
}

const FREQUENCY_DOMAIN_RESULT_KINDS = new Set<ExplorerNode["kind"]>([
  "results.resonance.root",
  "results.resonance.modal.stage",
  "results.resonance.driven.stage",
  "results.resonance.modal.spectrum",
  "results.resonance.modal.modes",
  "results.resonance.modal.mode",
  "results.resonance.modal.coupling",
  "results.resonance.modal.field_sweep",
  "results.resonance.modal.provenance",
  "results.resonance.driven.spectrum",
  "results.resonance.driven.peaks",
  "results.resonance.driven.fits",
  "results.resonance.driven.frequency_points",
  "results.resonance.driven.fields",
  "results.resonance.driven.field",
  "results.resonance.driven.provenance",
  "results.resonance.kittel_fit",
  "results.dispersion.root",
  "results.dispersion.modal.stage",
  "results.dispersion.driven.stage",
  "results.dispersion.k_sampling",
  "results.dispersion.modal.relation",
  "results.dispersion.modal.branches",
  "results.dispersion.modal.modes_at_k",
  "results.dispersion.modal.mode_at_k",
  "results.dispersion.modal.provenance",
  "results.dispersion.driven.response_map",
  "results.dispersion.driven.field_at_k",
  "results.dispersion.driven.provenance",
  "results.frequency_domain.root",
  "results.frequency_domain.run",
  "results.frequency_domain.calculation_modes",
  "results.frequency_domain.fmr",
  "results.frequency_domain.fmr_modal_spectrum",
  "results.frequency_domain.fmr_response_sweep",
  "results.frequency_domain.fmr_peaks",
  "results.frequency_domain.fmr_peak",
  "results.frequency_domain.dispersion",
  "results.frequency_domain.response_map",
  "results.eigen.root",
  "results.eigen.study",
  "results.eigen.spectrum",
  "results.eigen.modes",
  "results.eigen.modes.visualization",
  "results.eigen.mode",
  "results.eigen.dispersion",
  "results.eigen.k_path",
  "results.eigen.branches",
  "results.eigen.branch",
  "results.eigen.diagnostics",
  "results.eigen.provenance",
  "results.frequency_response.root",
  "results.frequency_response.study",
  "results.frequency_response.sweep",
  "results.frequency_response.progress",
  "results.frequency_response.cancel_requested",
  "results.frequency_response.frequency_points",
  "results.frequency_response.frequency_point",
  "results.frequency_response.observables",
  "results.frequency_response.observable",
  "results.frequency_response.diagnostics",
  "results.frequency_response.provenance",
  "results.frequency_domain.comparison",
  "results.frequency_domain.exports",
]);

function isFrequencyDomainSelectionNode(node: ExplorerNode): boolean {
  return FREQUENCY_DOMAIN_RESULT_KINDS.has(node.kind);
}

/** Resolve the same graph identity and scope that the Model Explorer presents. */
export function selectionForPhysicsGraphModule(
  graph: unknown,
  kind: string,
  id: string,
): Omit<Selection, "moduleSource"> | null {
  const node = buildPhysicsGraphTree({ graph })
    .flatMap((scope) => scope.children ?? [])
    .find((entry) => entry.physicsModuleKind === kind && entry.physicsModuleId === id);
  return node ? selectionFromExplorerNode(node) : null;
}

/** The selection an Explorer node stands for (also used by the Inspector path). */
export function selectionFromExplorerNode(node: ExplorerNode): Omit<Selection, "moduleSource"> {
  const ref = selectionRefFromNode(node);
  const specializedPhysicsKind =
    node.kind === "physics.module" &&
    (ref?.type === "current-transport" ||
      ref?.type === "spin-transport" ||
      ref?.type === "spin-interface" ||
      ref?.type === "spin-torque" ||
      ref?.type === "oersted-field" ||
      ref?.type === "tunnel-barrier" ||
      ref?.type === "exchange-bias" ||
      ref?.type === "interfacial-anisotropy" ||
      ref?.type === "external-circuit" ||
      ref?.type === "physics-field-drive" ||
      ref?.type === "physics-module")
      ? ref.kind
      : null;
  return {
    kind: specializedPhysicsKind ?? node.kind,
    label: node.label,
    nodeId: node.id,
    objectId: node.objectId ?? null,
    ref,
  };
}

export function selectExplorerNode(
  kernel: KernelApi,
  node: ExplorerNode,
  source: ModuleId,
): void {
  if (node.selectable === false) return;
  if (node.crossSectionPlotId) {
    selectCrossSectionPlot(node.crossSectionPlotId);
  }
  kernel.selection.set(selectionFromExplorerNode(node), source);
}

// Airbox nodes publish one mesh-derived status; the inspector reads the three
// state facets, so derive them from that status unless the node states them.
function airboxStateFacets(node: ExplorerNode) {
  const derived = node.status ? legacyStatusFacets(node.status) : null;
  const availability = node.availability ?? derived?.availability;
  const executionState = node.executionState ?? derived?.executionState;
  const resourceState = node.resourceState ?? derived?.resourceState;
  return {
    ...(availability ? { availability } : {}),
    ...(executionState ? { executionState } : {}),
    ...(resourceState ? { resourceState } : {}),
  };
}
