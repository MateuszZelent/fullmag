import { readFileSync as readFileSyncRaw } from "node:fs";
import { act, createElement, useMemo, useState } from "react";
import { createRoot } from "react-dom/client";

import { describe, expect, it } from "vitest";

import { installSimulationPreparationTestDom } from "@/kernel/layout/simulationPreparationTestDom.test-support";

import { DEFAULT_CAMERA_REGISTRY_STATE } from "@/kernel/visualization/CameraRegistryController";
import { DATA_FIELD_VECTOR_PATH, DATA_OBSERVATION_FRAME_MAGNETIZATION_PATH } from "@/kernel/api/apiPaths";
import {
  DEFAULT_OBJECT_VISUALIZATION,
  ObjectVisualizationController,
  resolveGlobalObjectVisualizationSettings,
  resolveTargetVisualization,
  targetForFdmNativeLayer,
} from "@/kernel/visualization/ObjectVisualizationController";
import type { DecodedFieldVector, DecodedTopology } from "@/kernel/api/codecs";
import {
  canonicalFieldVectorQuery,
  fieldVectorResourceKey,
  serializeCanonicalFieldVectorResourceKey,
} from "@/kernel/api/fieldQueryIdentity";
import type { Selection } from "@/kernel/selection/selectionTypes";
import {
  buildHysteresisChartPointSelection,
} from "@/shared/domain/study/HysteresisChart";

import { Viewport3DResourceTracker } from "../viewport3dDiagnostics";
import type { Viewport3DFieldVectorEnvelope } from "../viewport3dResources";
import {
  buildViewport3DAirboxSyntheticVectorField,
  applyViewport3DFieldLayerDiagnosticOverrides,
  resolveViewport3DActiveQuantityId,
  resolveViewport3DModelQuantityId,
  resolveViewport3DPublishedModelQuantityIds,
  resolveViewport3DFdmMembershipBinaryRefreshKey,
  resolveViewport3DFdmMembershipRefreshKey,
  resolveViewport3DAnalysisComplexFieldQuery,
  resolveViewport3DAnalysisComplexProjectionEnabled,
  resolveViewport3DModeFieldOverlaySourceIdentity,
  resolveViewport3DDisplayedLiveValue,
  resolvePrimaryFieldDisplayedEnvelope,
  type Viewport3DPrimaryFieldRetainedState,
  resolveViewport3DFieldMetaScalarComponent,
  resolveViewport3DPrimaryFieldDataOptions,
  resolveViewport3DPrimaryFieldDemandPlan,
  resolveViewport3DPrimaryFieldRenderOptions,
  resolveViewport3DPrimaryFieldVectorEnabled,
  resolveViewport3DPrimaryFieldQuery,
  resolveViewport3DDomainRenderLane,
  hasActiveViewport3DTargetQuantityDemand,
  resolveViewport3DFdmFieldIdentityCompatible,
  resolveFdmNativeLayerFieldVector,
  resolveViewport3DMechanicalDisplacementField,
  resolveViewport3DFieldRenderModelBuildOptions,
  resolveViewport3DSelectedSnapshotId,
  resolveViewport3DSelectedSnapshotQuery,
  filterViewport3DMeshBackedRegionOverlays,
  resolveViewport3DMembershipRegionOverlays,
  resolveViewport3DMeshBackedRegionKeys,
  resolveViewport3DMeshBackedRegionOverlays,
  resolveViewport3DPrimitiveVisualizationSettings,
  resolveViewport3DPartVisualizationSettings,
  resolveAirboxManualColorRange,
  resolveViewport3DPartScalarRangeRequests,
  mergeViewport3DPartScalarRanges,
  resolveViewport3DRegionMembershipIds,
  resolveViewport3DRegionOverlays,
  resolveViewport3DRegionSelectionBounds,
  resolveViewport3DRegionSelectionScope,
  resolveViewport3DRegionTargetByPartId,
  resolveViewport3DRegionTargetsForMembershipOwnerParts,
  resolveViewport3DResourceFrameState,
  resolveViewport3DSceneCameraView,
  resolveViewport3DFdmTargetVisualization,
  resolveViewport3DFdmNativeLayerSettings,
  resolveViewport3DAirboxFieldVectorDemandPlan,
  resolveViewport3DAirboxVectorSampleBudget,
  resolveViewport3DScopedPartVectorFieldDemandPlan,
  resolveViewport3DScopedPartVectorFieldRequests,
  resolveViewport3DScopedVectorFieldQuery,
  resolveViewport3DTargetFieldQuery,
  resolveViewport3DTargetQuantityFieldDemandPlan,
  resolveViewport3DTargetQuantityFieldRequests,
  resolveViewport3DFdmTargetFieldVectorForTarget,
  resolveViewport3DReplayFieldQuery,
  resolveViewport3DFieldDataIssue,
  resolveViewport3DHudStatus,
  resolveViewport3DVisualizationQuantityId,
  VIEWPORT3D_PRIMARY_FIELD_VECTOR_REQUEST_OPTIONS,
  resolveViewport3DFdmGridVectorScale,
  resolveViewport3DVectorScale,
  mergeViewport3DQuantityCapabilityIds,
  mergeViewport3DFieldQuery,
  mergeViewport3DPrimaryTargetFieldBuffers,
  resolveViewport3DResolvedPartFieldBuffers,
  sameViewport3DQuantityId,
} from "./useViewport3DSceneModel";

import {
  resolveHysteresisStepViewportTarget,
} from "../model/viewport3DTargets";
import {
  resolveViewport3DFdmNativeLayerFieldRequests,
  summarizeViewport3DFieldDemandDiagnostics,
} from "../model/viewport3DFieldDataPlan";
import { resolveViewport3DFieldVectorResourceKey } from "../viewport3dResources";
import {
  buildViewport3DFieldRenderModel,
  buildViewport3DTopologyRenderModel,
  viewport3DFieldRenderOptionsNeedFieldData,
} from "../viewport3dRenderModel";
import {
  buildViewport3DTargetFieldBuffer as buildViewport3DTargetFieldBufferWithResourceKey,
} from "../model/viewport3DTargetFieldBuffer";
import {
  DEFAULT_VIEWPORT_3D_CAMERA_STATE,
  type Viewport3DCommandState,
} from "../viewport3dStore";
import { identifyVectorGlyphBuildResult, recordVectorFieldAdoption } from "../layers/VectorFieldLayer.model";
import { resolveFdmVectorGlyphScaleForCellSize } from "../layers/FdmCuboidLayer";
import { recordFdmCuboidSurfaceAdoption } from "../layers/FdmCuboidLayer.model";
import { createViewport3DRenderAdoptionRegistry } from "../model/viewport3DRenderAdoptionRegistry";
import { resolveViewport3DFieldVectorForDomain } from "../model/viewport3DFieldDomainCompatibility";
import { buildFdmSampledScalarColors } from "../viewport3dFieldMapping";

function readFileSync(
  path: Parameters<typeof readFileSyncRaw>[0],
  encoding: "utf8",
): string {
  return readFileSyncRaw(path, encoding).replace(/\r\n/g, "\n");
}

const sceneModelSourceUrl = new URL("./useViewport3DSceneModel.ts", import.meta.url);
const planarPreviewSourceUrl = new URL("../../../kernel/workspace/planarMonitorFramePreview.ts", import.meta.url);
const TEST_SESSION_IDENTITY = {
  requestScopeEpoch: "test-api:1",
  sessionEpoch: "test-session@1000",
  sessionId: "test-session",
} as const;

function currentFieldVectorResourcePath(query: string): string {
  return `${DATA_FIELD_VECTOR_PATH.replace("{quantity_id}", "m")}?${query}`;
}

describe("viewport vector scale", () => {
  it("derives glyphs from effective sample spacing", () => {
    expect(resolveViewport3DVectorScale([500e-9, 125e-9, 54e-9], 1, 1200)).toBeCloseTo(12.1e-9, 1);
    expect(resolveViewport3DVectorScale([500e-9, 125e-9, 54e-9], 2, 1200)).toBeCloseTo(24.2e-9, 1);
  });

  it("removes stale field-catalog ids rejected by the current quantity capabilities", () => {
    const catalog = {
      schema_version: "fullmag.quantity-catalog.v1",
      quantities: [
        {
          capability_state: "unsupported",
          description: "",
          domain: "full_domain",
          id: "H_ext",
          interactive_preview: false,
          label: "External field",
          location: "cell",
          materializable: false,
          materialization_state: "unsupported",
          n_comp: 3,
          normalization_hint: "",
          publication_state: "hidden",
          renderable: false,
          requestable: false,
          shape: "vector_field",
          solver_capability: "unsupported",
          supports_export: false,
          supports_history: false,
          supports_preview_2d: false,
          supports_preview_3d: false,
          unit: "A/m",
        },
      ],
    };

    expect(
      mergeViewport3DQuantityCapabilityIds(
        new Set(["m", "H_ext"]),
        catalog,
      ),
    ).toEqual(new Set(["m"]));
  });

  it("derives multilayer Airbox glyph length from its certified grid", () => {
    expect(
      resolveViewport3DFdmGridVectorScale(
        [160, 40, 18],
        [3.125e-9, 3.125e-9, 3e-9],
        1,
      ),
    ).toBeCloseTo(12.1e-9, 1);
  });

  it("caps the effective Airbox glyph length at the realized cell scale", () => {
    expect(
      resolveFdmVectorGlyphScaleForCellSize([2e-9, 1e-9, 1e-9], 100e-9),
    ).toBeCloseTo(1.5e-9, 12);
    expect(
      resolveFdmVectorGlyphScaleForCellSize([2e-9, 1e-9, 1e-9], 0.5e-9),
    ).toBeCloseTo(0.5e-9, 12);
  });
});

describe("FDM Airbox mesh demand", () => {
  it("adopts an exact terminal FDM scalar grid as the target surface buffer", () => {
    const targetId = "object:sample";
    const quantityId = "scalar_density";
    const demandPlan = resolveViewport3DTargetQuantityFieldDemandPlan({
      availableQuantityIds: new Set([quantityId]),
      fdmSettings: null,
      fdmTargetSettings: [{
        label: "Sample",
        settings: {
          ...DEFAULT_OBJECT_VISUALIZATION,
          activeQuantityId: quantityId,
          shaderVisible: true,
          surfaceColorSource: "colormap",
          vectorsVisible: false,
          visible: true,
        },
        targetId,
      }],
      getPartSettings: () => DEFAULT_OBJECT_VISUALIZATION,
      magneticPartScopedFieldIds: new Set(),
      magneticParts: [],
      maxVectorGlyphs: 384,
      primaryFieldQuantityId: "m",
    });
    const request = Array.from(demandPlan.requests.values())[0]!;
    const resourceKey = resolveViewport3DFieldVectorResourceKey(
      request.quantityId,
      request.query,
    );
    const decoded = fieldVectorFixture({
      formatVersion: 2,
      grid: [2, 2, 2],
      indexing: "legacy_count_only",
      nComp: 1,
      pointCount: 8,
      quantityId,
      valueCount: 8,
      values: new Float64Array([1, 2, 3, 4, 10, 20, 30, 40]),
    });
    const domain = {
      discretization: "fdm" as const,
      domainGenerationId: "fdm-generation",
      gridShape: [2, 2, 2] as const,
      meshTopologyHash: null,
      meshTopologyRevision: null,
      pointCount: 8,
    };
    const accepted = resolveViewport3DFieldVectorForDomain({
      domain,
      fieldVector: decoded,
      responseDomainGenerationId: "fdm-generation",
    });
    const resolved = resolveViewport3DFdmTargetFieldVectorForTarget({
      primaryFieldQuantityId: "m",
      primaryFieldVector: null,
      quantityId,
      targetFieldRequests: demandPlan.requests,
      targetFieldVectors: new Map([[request.requestId, accepted!]]),
      targetId,
    });
    const buffer = buildViewport3DTargetFieldBufferWithResourceKey({
      consumers: request.consumers,
      domain,
      fieldRevision: "field-revision",
      fieldVector: resolved!.fieldVector,
      query: request.query,
      responseDomainGenerationId: "fdm-generation",
      resourceKey,
      targetIds: [targetId],
      topologyRevision: "topology-revision",
    });
    const scalarBuffer = buildFdmSampledScalarColors(
      resolved!.fieldVector,
      Uint32Array.from([0, 1, 2, 3, 4, 5, 6, 7]),
      domain.pointCount,
      "magnitude",
      "viridis",
      undefined,
      domain.gridShape,
    )!;
    scalarBuffer.buildKey = "scalar-surface";
    scalarBuffer.sourceFieldBufferId = buffer.bufferId;
    scalarBuffer.sourceResourceKey = resourceKey;
    const registry = createViewport3DRenderAdoptionRegistry();
    registry.setCarrierTargets(new Map([[targetId, [targetId]]]));
    registry.retainDemand(targetId);
    recordFdmCuboidSurfaceAdoption({
      carrierId: targetId,
      fieldBufferId: buffer.bufferId,
      registry,
      sessionIdentity: TEST_SESSION_IDENTITY,
      scalarBuffer,
    });

    expect(accepted).toBe(decoded);
    expect(request).toMatchObject({
      consumers: [`${targetId}:surface`],
      query: { component: "full", scope_kind: "full" },
      quantityId,
    });
    expect(buffer).toMatchObject({
      capability: "scalar-complete",
      domainCompatibility: { status: "compatible" },
      quantityId,
      resourceKey,
      targetIds: [targetId],
    });
    expect(scalarBuffer.colors.byteLength).toBeGreaterThan(0);
    expect(registry.snapshot(targetId)[0]).toMatchObject({
      carrierId: targetId,
      fieldBufferId: buffer.bufferId,
      kind: "surface",
      resourceKey,
      scalarBufferKey: "scalar-surface",
    });
  });

  it("requests and adopts an FDM object vector pass after global H_demag selection", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");
    const settingsBlock = source.slice(
      source.indexOf("const fdmTargetSettingsById = useMemo"),
      source.indexOf("const fdmTargetSettings = useMemo"),
    );
    const visualization = new ObjectVisualizationController();
    const target = { id: "object:film", kind: "object" as const, label: "film" };
    visualization.patchTarget(target, {
      activeQuantityId: "H_demag",
      vectorsVisible: true,
    });

    const demagSettings = resolveViewport3DFdmTargetVisualization({
      inheritedSettings: resolveGlobalObjectVisualizationSettings({
        quantity: { active_quantity_id: "H_demag" },
      } as never),
      snapshot: visualization.getSnapshot(),
      target,
    }).effectiveSettings;
    visualization.removeTargetOverrideField(target, "activeQuantityId");
    const effectiveSettings = resolveViewport3DFdmTargetVisualization({
      inheritedSettings: resolveGlobalObjectVisualizationSettings({
        quantity: { active_quantity_id: "H_eff" },
      } as never),
      snapshot: visualization.getSnapshot(),
      target,
    }).effectiveSettings;
    const request = Array.from(resolveViewport3DTargetQuantityFieldRequests({
      fdmSettings: null,
      getPartSettings: () => DEFAULT_OBJECT_VISUALIZATION,
      magneticPartScopedFieldIds: new Set(),
      magneticParts: [],
      maxVectorGlyphs: 384,
      primaryFieldQuantityId: "m",
    }).values())[0];
    const demagRequest = Array.from(resolveViewport3DTargetQuantityFieldDemandPlan({
      fdmSettings: null,
      fdmTargetSettings: [{ label: target.label, settings: demagSettings, targetId: target.id }],
      getPartSettings: () => DEFAULT_OBJECT_VISUALIZATION,
      magneticPartScopedFieldIds: new Set(),
      magneticParts: [],
      maxVectorGlyphs: 384,
      primaryFieldQuantityId: "m",
    }).requests.values())[0];
    const effectiveRequest = Array.from(resolveViewport3DTargetQuantityFieldDemandPlan({
      fdmSettings: null,
      fdmTargetSettings: [{ label: target.label, settings: effectiveSettings, targetId: target.id }],
      getPartSettings: () => DEFAULT_OBJECT_VISUALIZATION,
      magneticPartScopedFieldIds: new Set(),
      magneticParts: [],
      maxVectorGlyphs: 384,
      primaryFieldQuantityId: "m",
    }).requests.values())[0];
    const fieldVector = fieldVectorFixture({ quantityId: "H_eff" });
    const resourceKey = resolveViewport3DFieldVectorResourceKey(
      effectiveRequest!.quantityId,
      effectiveRequest!.query,
    );
    const buffer = buildViewport3DTargetFieldBufferWithResourceKey({
      consumers: effectiveRequest!.consumers,
      fieldVector,
      query: effectiveRequest!.query,
      resourceKey,
      targetIds: [target.id],
    });
    const demagField = fieldVectorFixture({ quantityId: "H_demag" });
    const demagResourceKey = resolveViewport3DFieldVectorResourceKey(
      demagRequest!.quantityId,
      demagRequest!.query,
    );
    const demagBuffer = buildViewport3DTargetFieldBufferWithResourceKey({
      consumers: demagRequest!.consumers,
      fieldVector: demagField,
      query: demagRequest!.query,
      resourceKey: demagResourceKey,
      targetIds: [target.id],
    });
    const registry = createViewport3DRenderAdoptionRegistry();
    registry.setCarrierTargets(new Map([[target.id, [target.id]]]));
    registry.retainDemand(target.id);
    recordVectorFieldAdoption({
      buildKey: "fdm-target-vector:H_demag",
      byteLength: 96,
      carrierId: target.id,
      fieldBufferId: demagBuffer.bufferId,
      glyphCount: 4,
      resourceKey: demagResourceKey,
      registry,
      sessionIdentity: TEST_SESSION_IDENTITY,
    });

    expect(demagSettings.activeQuantityId).toBe("H_demag");
    expect(demagSettings.vectorsVisible).toBe(true);
    expect(effectiveSettings.activeQuantityId).toBe("H_eff");
    expect(request).toBeUndefined();
    expect(demagRequest).toMatchObject({
      consumers: expect.arrayContaining([`${target.id}:vector-glyph`]),
      quantityId: "H_demag",
    });
    expect(registry.snapshot(target.id)[0]).toMatchObject({
      fieldBufferId: demagBuffer.bufferId,
      kind: "vector",
      resourceKey: demagResourceKey,
      vectorBuildKey: "fdm-target-vector:H_demag",
    });
    expect(effectiveRequest).toMatchObject({ quantityId: "H_eff" });
    expect(resourceKey).toContain("/H_eff/samples/vector");
    expect(buffer).toMatchObject({
      quantityId: "H_eff",
      resourceKey,
      targetIds: ["object:film"],
    });
    expect(settingsBlock).toContain("inheritedSettings: globalObjectBaseSettings");
    expect(settingsBlock).toContain("globalObjectBaseSettings,");
    expect(source).toContain('id: "object-visualization"');
    expect(source).toContain("revision: objectVisualizationSnapshot.version");
  });

  it("maps the outside-support debug target to its exact render carrier", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");
    const targetsStart = source.indexOf("const visualizationDebugTargets =");
    const targetsBlock = source.slice(
      targetsStart,
      source.indexOf(
        "const visualizationDebugTopologyByteLength",
        targetsStart,
      ),
    );

    expect(targetsBlock).toContain(
      "target.id === AIRBOX_VISUALIZATION_TARGET.id",
    );
    expect(targetsBlock).toContain(
      'carrierIds.add("fdm-universe-outside-support")',
    );
    expect(targetsBlock).toContain("carrierIds.add(target.id)");
    expect(targetsBlock).toMatch(
      /target\.id === AIRBOX_VISUALIZATION_TARGET\.id[\s\S]*fdmUniverseOutsideSupport[\s\S]*\? fdmAirboxDebugRenderPass/,
    );
    expect(source).toContain(
      "const fdmAirboxDebugRenderPass: Viewport3DTargetRenderPassModel",
    );
  });

  it("maps the canonical single-grid Airbox target to the outside-support render carrier", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");
    const targetsStart = source.indexOf("const visualizationDebugTargets =");
    const targetsBlock = source.slice(
      targetsStart,
      source.indexOf(
        "const visualizationDebugTopologyByteLength",
        targetsStart,
      ),
    );

    expect(targetsBlock).toMatch(
      /target\.id === AIRBOX_VISUALIZATION_TARGET\.id[\s\S]*carrierIds\.add\("fdm-universe-outside-support"\)/,
    );
    expect(targetsBlock).toMatch(
      /target\.id === AIRBOX_VISUALIZATION_TARGET\.id[\s\S]*fdmAirboxDebugRenderPass/,
    );
  });

  it("does not block single-grid Airbox vectors or geometry on region membership", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");
    const visibilityBlock = source.slice(
      source.indexOf("const fdmAirboxVectorsVisible ="),
      source.indexOf("const fdmInstanceModelEnabled ="),
    );
    const buildBlock = source.slice(
      source.indexOf("const fdmAirboxInstanceModelEnabled ="),
      source.indexOf("const fdmAirboxVectorOnlyBuildInput ="),
    );

    expect(visibilityBlock).not.toContain("fdmMembershipCurrent");
    expect(buildBlock).not.toContain("fdmMembershipCurrent");
  });

  it("keeps canonical FDM Airbox display settings on the subscribed local controller snapshot", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");
    const settingsStart = source.indexOf("const airboxSettings = useMemo(");
    const settingsBlock = source.slice(
      settingsStart,
      source.indexOf("const fdmSingleGridAirboxSettings", settingsStart),
    );

    expect(settingsBlock).toContain(
      "visualizationState: renderingState",
    );
  });

  it("builds the inactive-cell carrier for wireframe, points, or vectors", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");

    expect(source).toContain(
      "fdmAirboxPassPlan.needsInactiveCellGeometry",
    );
    expect(source).not.toContain(
      "fdmAirboxPassPlan.needsVectorAnchors,\n  );",
    );
    expect(source).toContain('cellSelection: "inactive"');
  });

  it("keeps geometry identity independent while vector-only builds carry field identity", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");
    const keyStart = source.indexOf("const fdmAirboxBuildKey =");
    const keyBlock = source.slice(
      keyStart,
      source.indexOf("const fdmAirboxBuildState =", keyStart),
    );

    expect(keyBlock).toMatch(
      /fieldRevision:\s*fdmAirboxVectorOnlyBuildEnabled\s*\?/,
    );
    expect(keyBlock).toMatch(
      /quantityId:\s*fdmAirboxVectorOnlyBuildEnabled\s*\?/,
    );
    expect(keyBlock).not.toContain(
      'field=${fdmAirboxFieldVector ? "ready" : "pending"}',
    );
    expect(keyBlock).toContain(
      "`fill=${visualProfile.voxelFillRatio}|airbox=true|lengthScale=${fdmSingleGridAirboxSettings?.vectorLengthScale ?? 1}|scale=${fdmAirboxVectorScale}`",
    );
  });

  it("changes the debug publisher resource frame when the multilayer Airbox field arrives", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");
    const resourceKeyStart = source.indexOf(
      "const resourceFrameKey = buildViewport3DResourceFrameKey([",
    );
    const resourceKeyBlock = source.slice(
      resourceKeyStart,
      source.indexOf("const diagnostics =", resourceKeyStart),
    );

    expect(resourceKeyBlock).toContain(
      'id: "fdm-multilayer-airbox-field"',
    );
    expect(resourceKeyBlock).toContain(
      "fdmMultilayerAirboxField.payloadRevision",
    );
    expect(resourceKeyBlock).toContain(
      "fdmMultilayerAirboxField.revision",
    );
    expect(resourceKeyBlock).toContain(
      'id: "fdm-multilayer-airbox-build"',
    );
    expect(resourceKeyBlock).toContain(
      "fdmMultilayerAirboxBuildState?.buildKey",
    );
  });

  it("creates the exact Airbox glyph identity before vector segments are adopted", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");
    const referenceStart = source.indexOf(
      "const fdmAirboxVectorBuildReference",
    );
    const debugPassStart = source.indexOf(
      "const fdmAirboxDebugRenderPass",
      referenceStart,
    );
    const referenceSource = source.slice(referenceStart, debugPassStart);

    expect(referenceSource).toContain(
      "fdmAirboxFieldBuffer && fdmAirboxBuildKey",
    );
    expect(referenceSource).not.toContain(
      "fdmAirboxFieldBuffer && fdmAirboxVectorSegments",
    );
  });

  it("keeps authored Airbox preview geometry independent from unavailable field data", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");
    const domainAdapterStart = source.indexOf(
      "const fdmMultilayerAirboxDomain = useMemo(",
    );
    const fieldCatalogStart = source.indexOf("const fieldCatalog", domainAdapterStart);
    const fieldRequestStart = source.indexOf(
      "const fdmMultilayerAirboxFieldRequest = useMemo(",
    );
    const fieldRequestEnd = source.indexOf(
      "const magneticPartFieldVectors =",
      fieldRequestStart,
    );
    const membershipStart = source.indexOf("const fdmMultilayerAirboxRegionIds = useMemo(");
    const membershipEnd = source.indexOf("const fdmMultilayerCuboidBuildEntries", membershipStart);
    const geometryEntryStart = source.indexOf(
      "if (fdmMultilayerAirboxDomain && airboxSettings.visible)",
    );
    const geometryEntryEnd = source.indexOf("return entries;", geometryEntryStart);
    const diagnosticStart = source.indexOf(
      'id: "fdm-multilayer-airbox-field"',
    );
    const diagnosticEnd = source.indexOf(
      'id: "fdm-multilayer-airbox-build"',
      diagnosticStart,
    );

    expect(source.slice(domainAdapterStart, fieldCatalogStart)).toContain(
      "authoredUniverseBounds",
    );
    expect(source.slice(fieldRequestStart, fieldRequestEnd)).toContain(
      "return request ?? EMPTY_FDM_MULTILAYER_AIRBOX_FIELD_REQUEST",
    );
    expect(source.slice(fieldRequestStart, fieldRequestEnd)).toContain(
      "fdmMultilayerAirboxDomain,\n        ),",
    );
    const membershipSource = source.slice(membershipStart, membershipEnd);
    expect(membershipSource).toContain("buildFdmMultilayerAirboxRegionIds");
    expect(membershipSource).not.toContain("fdmMultilayerAirboxField");
    const geometryEntry = source.slice(geometryEntryStart, geometryEntryEnd);
    expect(geometryEntry).toContain('cellSelection: airboxCellGeometryReady ? "inactive" : "all"');
    expect(geometryEntry).toContain("enabled: airboxCellGeometryReady ||");
    expect(geometryEntry).toContain("realizedRegionIds: fdmMultilayerAirboxRegionIds");
    expect(source.slice(diagnosticStart, diagnosticEnd)).toContain(
      "!fdmMultilayerAirboxDomain?.geometryOnly",
    );
    expect(source.slice(diagnosticStart, diagnosticEnd)).toContain(
      'status:\n        fdmLaneActive && !fdmMultilayerAirboxDomain?.geometryOnly',
    );
  });
});
const visualizationStateResourceSourceUrl = new URL(
  "../../../kernel/visualization/useVisualizationStateResource.ts",
  import.meta.url,
);

type TargetFieldBufferOptions = Parameters<
  typeof buildViewport3DTargetFieldBufferWithResourceKey
>[0];

describe("Airbox manual color range", () => {
  const quantity = {
    active_quantity_id: "H_demag",
    field_component: "magnitude",
    colormap: "viridis",
    auto_contrast: false,
    contrast_min: 0,
    contrast_max: 256_618.6,
  } as const;

  it("uses the manual range only for the same field and component", () => {
    expect(resolveAirboxManualColorRange(quantity, "H_demag", "magnitude"))
      .toEqual({ min: 0, max: 256_618.6 });
    expect(resolveAirboxManualColorRange(quantity, "m", "magnitude")).toBeNull();
    expect(resolveAirboxManualColorRange(quantity, "H_demag", "z")).toBeNull();
    expect(resolveAirboxManualColorRange({ ...quantity, auto_contrast: true }, "H_demag", "magnitude"))
      .toBeNull();
    expect(resolveAirboxManualColorRange({ ...quantity, contrast_max: 0 }, "H_demag", "magnitude"))
      .toBeNull();
  });
});

describe("airbox vector sample budget", () => {
  it("clamps to the effective air-only carrier, not legacy or session limits", () => {
    expect(resolveViewport3DAirboxVectorSampleBudget(16_940, 10_586)).toBe(
      10_586,
    );
    expect(resolveViewport3DAirboxVectorSampleBudget(10_586, 10_586)).toBe(
      10_586,
    );
    expect(resolveViewport3DAirboxVectorSampleBudget(384, 10_586)).toBe(384);

    const query = resolveViewport3DScopedVectorFieldQuery({
      geometryScope: "full",
      maxSamples: resolveViewport3DAirboxVectorSampleBudget(16_940, 10_586),
      surfaceColorMode: null,
      vectorsVisible: true,
    });
    expect(
      resolveViewport3DFieldVectorResourceKey("H_demag", {
        ...query,
        scope_id: "part:__air__",
        scope_kind: "airbox",
      }),
    ).toContain("max_samples=10586");

    expect(
      resolveViewport3DScopedVectorFieldQuery({
        geometryScope: "surface",
        maxSamples: 1024,
        surfaceColorMode: null,
        vectorsVisible: true,
      }),
    ).toMatchObject({
      geometry_scope: "surface",
      max_samples: 1024,
    });
  });
});

describe("FDM target visualization boundary", () => {
  it("uses committed object quantity and component after reloading the browser", () => {
    const visualization = new ObjectVisualizationController();
    const target = { id: "object:film", kind: "object" as const };
    const resolved = resolveViewport3DFdmTargetVisualization({
      snapshot: visualization.getSnapshot(),
      target,
      visualizationState: {
        revision: 8,
        targets: {
          objects: [{
            scope: "object", scope_id: "film",
            settings: {
              active_quantity_id: "H_demag",
              surface_color_source: "component_z",
              surface_visible: true, visible: true,
            },
          }],
          parts: [], airbox: {},
        },
      } as never,
    });
    expect(resolved.effectiveSettings).toMatchObject({
      activeQuantityId: "H_demag", surfaceColorSource: "component_z",
      shaderVisible: true, visible: true,
    });
  });

  it("keeps local FDM object patches effective when a FEM registry entry is present", () => {
    const visualization = new ObjectVisualizationController();
    const target = { id: "object:film", kind: "object" as const };
    visualization.patchTarget(target, {
      shaderVisible: true,
      surfaceColorSource: "component_x",
      visible: true,
      wireframeVisible: false,
    });

    const femRegistryState = {
      revision: 7,
      targets: {
        airbox: {},
        objects: [
          {
            scope: "object",
            scope_id: "film",
            settings: {
              render_mode: "off",
              surface_visible: false,
              visible: false,
            },
          },
        ],
        parts: [],
      },
    } as never;

    expect(
      resolveTargetVisualization({
        snapshot: visualization.getSnapshot(),
        target,
        visualizationState: femRegistryState,
      }).effectiveSettings,
    ).toMatchObject({ shaderVisible: false, visible: false });

    const resolved = resolveViewport3DFdmTargetVisualization({
      snapshot: visualization.getSnapshot(),
      target,
    });

    expect(resolved.effectiveSettings).toMatchObject({
      shaderVisible: true,
      surfaceColorSource: "component_x",
      visible: true,
      wireframeVisible: false,
    });
  });
});

function buildViewport3DTargetFieldBuffer(
  options: Omit<TargetFieldBufferOptions, "resourceKey">,
) {
  return buildViewport3DTargetFieldBufferWithResourceKey({
    ...options,
    resourceKey: serializeCanonicalFieldVectorResourceKey(
      canonicalFieldVectorQuery(options.fieldVector.quantityId, options.query),
    ),
  });
}

function fieldVectorResourceRef(
  quantityId: string,
  snapshotId: string,
  stageId: string,
): string {
  return `${DATA_FIELD_VECTOR_PATH.replace("{quantity_id}", quantityId)}?snapshot_id=${snapshotId}&stage_id=${stageId}`;
}

function fieldVectorFixture(
  overrides: Partial<DecodedFieldVector> = {},
): DecodedFieldVector {
  const nComp = overrides.nComp ?? 3;
  const pointCount = overrides.pointCount ?? 4;
  return {
    dtype: "float64",
    grid: [pointCount, 1, 1],
    nComp,
    pointCount,
    quantityId: "m",
    valueCount: pointCount * nComp,
    values: new Float64Array(pointCount * nComp),
    ...overrides,
  };
}

function nativeLayerFieldDomainFixture() {
  return {
    activeCellCount: 8,
    activeMaskPresent: false,
    bounds: null,
    displayCellBudget: 8,
    displayCellCount: 8,
    gridFingerprint: "a".repeat(64),
    inactiveCellCount: 0,
    kind: "fdm-native-layer" as const,
    layerId: "film",
    magnetName: "film",
    objectId: "object-film",
    origin: [0, 0, 0] as [number, number, number],
    shape: [2, 2, 2] as [number, number, number],
    spacing: [1, 1, 1] as [number, number, number],
    stride: 1,
    totalCells: 8,
    transferKind: "native",
  };
}

describe("resolveFdmNativeLayerFieldVector", () => {
  const domain = nativeLayerFieldDomainFixture();

  it.each(["explicit_node_indices", "sampled_node_indices"] as const)(
    "accepts native-local fields using %s when the FMVP grid describes only the samples",
    (indexing) => {
      const fieldVector = fieldVectorFixture({
        domainGenerationId: "layout-7",
        formatVersion: 3,
        grid: [3, 1, 1],
        indexing,
        meshTopologyHash: domain.gridFingerprint,
        nodeIndices: Uint32Array.from([0, 4, 7]),
        pointCount: 3,
        scopeId: domain.layerId,
        scopeKind: "layer",
      });

      expect(
        resolveFdmNativeLayerFieldVector(domain, "layout-7", fieldVector),
      ).toBe(fieldVector);
    },
  );

  it.each([
    {
      label: "a different layer scope",
      overrides: { scopeId: "cylinder", scopeKind: "layer" as const },
    },
    {
      label: "a different carrier fingerprint",
      overrides: { meshTopologyHash: "b".repeat(64) },
    },
    {
      label: "a different layout generation",
      overrides: { domainGenerationId: "layout-8" },
    },
  ])("rejects sampled fields with $label", ({ overrides }) => {
    const fieldVector = fieldVectorFixture({
      domainGenerationId: "layout-7",
      formatVersion: 3,
      grid: [2, 1, 1],
      indexing: "explicit_node_indices",
      meshTopologyHash: domain.gridFingerprint,
      nodeIndices: Uint32Array.from([0, 7]),
      pointCount: 2,
      scopeId: domain.layerId,
      scopeKind: "layer",
      ...overrides,
    });

    expect(
      resolveFdmNativeLayerFieldVector(domain, "layout-7", fieldVector),
    ).toBeNull();
  });

  it.each([
    { label: "missing", nodeIndices: null },
    { label: "out-of-range", nodeIndices: Uint32Array.from([0, 8]) },
    { label: "duplicated", nodeIndices: Uint32Array.from([0, 0]) },
  ])("rejects $label native-local sample indices", ({ nodeIndices }) => {
    const fieldVector = fieldVectorFixture({
      domainGenerationId: "layout-7",
      formatVersion: 3,
      grid: [2, 1, 1],
      indexing: "sampled_node_indices",
      meshTopologyHash: domain.gridFingerprint,
      nodeIndices,
      pointCount: 2,
      scopeId: domain.layerId,
      scopeKind: "layer",
    });

    expect(
      resolveFdmNativeLayerFieldVector(domain, "layout-7", fieldVector),
    ).toBeNull();
  });

  it("keeps dense native-layer payloads on the exact full-domain shape", () => {
    const fieldVector = fieldVectorFixture({
      domainGenerationId: "layout-7",
      formatVersion: 3,
      grid: [8, 1, 1],
      indexing: "full_domain",
      meshTopologyHash: domain.gridFingerprint,
      pointCount: domain.totalCells,
      scopeId: domain.layerId,
      scopeKind: "layer",
    });

    expect(
      resolveFdmNativeLayerFieldVector(domain, "layout-7", fieldVector),
    ).toBeNull();
  });

  it("keeps dense native-layer payloads at the full-domain point count", () => {
    const fieldVector = fieldVectorFixture({
      domainGenerationId: "layout-7",
      formatVersion: 3,
      grid: domain.shape,
      indexing: "full_domain",
      meshTopologyHash: domain.gridFingerprint,
      pointCount: domain.totalCells - 1,
      scopeId: domain.layerId,
      scopeKind: "layer",
    });

    expect(
      resolveFdmNativeLayerFieldVector(domain, "layout-7", fieldVector),
    ).toBeNull();
  });
});

describe("useViewport3DSceneModel", () => {
  it("surfaces target-vector status only for current resolved-lane demand", () => {
    expect(hasActiveViewport3DTargetQuantityDemand("fdm", 1)).toBe(true);
    expect(hasActiveViewport3DTargetQuantityDemand("fem", 1)).toBe(true);
    expect(hasActiveViewport3DTargetQuantityDemand(null, 1)).toBe(false);
    expect(hasActiveViewport3DTargetQuantityDemand("fdm", 0)).toBe(false);
  });

  it("propagates FEM Airbox per-carrier field states into scene and debug models", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");

    expect(source).toContain(
      "airboxFieldVectorPartStates: airboxFieldVectors.partStates,",
    );
    // Live scene model carries the states directly; the debug source and the
    // memoized scene model drop them while a pinned saved selection is active.
    expect(
      source.match(
        /airboxFieldVectorPartStates: airboxFieldVectors\.partStates,/g,
      ),
    ).toHaveLength(1);
    expect(
      source.match(
        /airboxFieldVectorPartStates: savedSelectionActive\s*\? EMPTY_VIEWPORT_FDM_PART_STATES\s*: airboxFieldVectors\.partStates,/g,
      ),
    ).toHaveLength(2);
  });

  it("resolves FDM native layers through their canonical object owner", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");
    const nativeLayerSettingsBlock = source.slice(
      source.indexOf("const fdmNativeLayerSettingsById = useMemo"),
      source.indexOf("const nativeLayerFieldRequests = useMemo"),
    );

    expect(nativeLayerSettingsBlock).toContain(
      "resolveViewport3DFdmNativeLayerSettings({",
    );
    expect(nativeLayerSettingsBlock).toContain(
      "objectContext: getObjectContext(domain.objectId)",
    );
    expect(nativeLayerSettingsBlock).toContain("globalObjectBaseSettings");
    expect(nativeLayerSettingsBlock).toContain("snapshot: objectVisualizationSnapshot");
    expect(nativeLayerSettingsBlock).toContain("visualizationState: renderingState");
    expect(nativeLayerSettingsBlock).toContain("getObjectContext,");
    expect(nativeLayerSettingsBlock).toContain("globalObjectBaseSettings,");
    expect(nativeLayerSettingsBlock).toContain("renderingState,");
    expect(nativeLayerSettingsBlock).not.toContain("fdmTargetSettingsById");

    const helperStart = source.indexOf(
      "export function resolveViewport3DFdmNativeLayerSettings(",
    );
    const helperBlock = source.slice(
      helperStart,
      source.indexOf("\nfunction viewport3DObjectVisualizationSnapshotEquals", helperStart),
    );
    expect(helperBlock).toContain("canonicalVisualizationSceneObjectId(domain.objectId)");
    expect(helperBlock).toContain("id: `object:${canonicalObjectId}`");
    expect(helperBlock).toContain("inheritedSettings: globalObjectBaseSettings");
    expect(helperBlock).toContain("inheritedSettings: owner.effectiveSettings");
    expect(helperBlock).toContain("resolveFdmViewportVisualizationSettings(");
  });

  it("keeps native-layer ownership keyed by object id when layer ids and names differ", () => {
    const visualization = new ObjectVisualizationController();
    const layerA = {
      ...nativeLayerFieldDomainFixture(),
      layerId: "native-layer-a",
      magnetName: "display-name-a",
      objectId: "canonical-object-a",
    };
    const layerB = {
      ...nativeLayerFieldDomainFixture(),
      layerId: "native-layer-b",
      magnetName: "display-name-b",
      objectId: "canonical-object-b",
    };
    visualization.patchTarget(
      { id: "object:canonical-object-a", kind: "object" },
      { shaderVisible: true, surfaceColorSource: "component_x", visible: true },
    );
    visualization.patchTarget(
      { id: "object:canonical-object-b", kind: "object" },
      { shaderVisible: true, surfaceColorSource: "component_y", visible: true },
    );

    const resolve = (domain: typeof layerA) =>
      resolveViewport3DFdmNativeLayerSettings({
        activeMaskReady: true,
        domain,
        globalObjectBaseSettings: resolveGlobalObjectVisualizationSettings(null),
        objectContext: undefined,
        snapshot: visualization.getSnapshot(),
        target: targetForFdmNativeLayer(domain.layerId, domain.magnetName),
        visualizationState: null,
      });

    expect(resolve(layerA).surfaceColorSource).toBe("component_x");
    expect(resolve(layerB).surfaceColorSource).toBe("component_y");
  });

  it("lets native-layer overrides win over inherited object settings", () => {
    const visualization = new ObjectVisualizationController();
    const domain = {
      ...nativeLayerFieldDomainFixture(),
      layerId: "layer-id-is-independent",
      magnetName: "not-the-owner-id",
      objectId: "owner-id",
    };
    const target = targetForFdmNativeLayer(domain.layerId, domain.magnetName);
    visualization.patchTarget(
      { id: "object:owner-id", kind: "object" },
      { shaderVisible: true, surfaceColorSource: "component_x", visible: true },
    );
    visualization.patchTarget(target, {
      shaderVisible: true,
      surfaceColorSource: "component_z",
      visible: true,
    });

    const settings = resolveViewport3DFdmNativeLayerSettings({
      activeMaskReady: true,
      domain,
      globalObjectBaseSettings: resolveGlobalObjectVisualizationSettings(null),
      objectContext: undefined,
      snapshot: visualization.getSnapshot(),
      target,
      visualizationState: null,
    });

    expect(settings.surfaceColorSource).toBe("component_z");
  });

  it("does not request native-layer fields when the owning object is hidden", () => {
    const visualization = new ObjectVisualizationController();
    const domain = {
      ...nativeLayerFieldDomainFixture(),
      layerId: "hidden-owner-layer",
      objectId: "hidden-owner",
    };
    visualization.patchTarget(
      { id: "object:hidden-owner", kind: "object" },
      { shaderVisible: true, vectorsVisible: true, visible: false },
    );
    const settings = resolveViewport3DFdmNativeLayerSettings({
      activeMaskReady: true,
      domain,
      globalObjectBaseSettings: resolveGlobalObjectVisualizationSettings(null),
      objectContext: undefined,
      snapshot: visualization.getSnapshot(),
      target: targetForFdmNativeLayer(domain.layerId, domain.magnetName),
      visualizationState: null,
    });

    expect(settings).toMatchObject({
      shaderVisible: false,
      vectorsVisible: false,
      visible: false,
    });
    expect(
      resolveViewport3DFdmNativeLayerFieldRequests({
        available: true,
        layers: [{ layerId: domain.layerId, settings }],
        maxSamples: 8,
      }).size,
    ).toBe(0);
  });

  it("keeps a native layer geometry-only while its declared active mask is unavailable", () => {
    const visualization = new ObjectVisualizationController();
    const domain = {
      ...nativeLayerFieldDomainFixture(),
      activeMaskPresent: true,
      layerId: "layer-with-missing-mask",
      objectId: "owner-with-mask",
    };
    visualization.patchTarget(
      { id: "object:owner-with-mask", kind: "object" },
      { shaderVisible: true, vectorsVisible: true, visible: true },
    );
    const settings = resolveViewport3DFdmNativeLayerSettings({
      activeMaskReady: false,
      domain,
      globalObjectBaseSettings: resolveGlobalObjectVisualizationSettings(null),
      objectContext: undefined,
      snapshot: visualization.getSnapshot(),
      target: targetForFdmNativeLayer(domain.layerId, domain.magnetName),
      visualizationState: null,
    });

    expect(settings).toMatchObject({ shaderVisible: false, vectorsVisible: false });
    expect(
      resolveViewport3DFdmNativeLayerFieldRequests({
        available: true,
        layers: [{ layerId: domain.layerId, settings }],
        maxSamples: 8,
      }).size,
    ).toBe(0);
  });

  it("preserves native-layer field scope identity", () => {
    const domain = {
      ...nativeLayerFieldDomainFixture(),
      layerId: "layout-layer-identity",
      magnetName: "different-display-name",
      objectId: "different-object-identity",
    };
    const requests = resolveViewport3DFdmNativeLayerFieldRequests({
      available: true,
      layers: [{
        layerId: domain.layerId,
        settings: {
          ...DEFAULT_OBJECT_VISUALIZATION,
          shaderVisible: true,
          visible: true,
        },
      }],
      maxSamples: 8,
    });

    expect(requests.get(domain.layerId)?.query).toMatchObject({
      scope_id: domain.layerId,
      scope_kind: "layer",
    });
  });

  it("uses canonical Airbox settings only when the multilayer layout is unavailable", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");
    expect(source).toContain(
      "target: AIRBOX_VISUALIZATION_TARGET,\n        visualizationState: renderingState,",
    );
    const fdmSingleGridAirboxBlock = source.slice(
      source.indexOf("const fdmSingleGridAirboxSettings ="),
      source.indexOf("const fdmVectorScale =", source.indexOf("const fdmSingleGridAirboxSettings =")),
    );
    expect(fdmSingleGridAirboxBlock).toMatch(
      /const fdmSingleGridAirboxSettings = fdmMultilayerLayout\.data\?\.available\s*\?\s*null\s*:\s*airboxSettings;/,
    );
    expect(fdmSingleGridAirboxBlock).toContain(": airboxSettings");
    expect(fdmSingleGridAirboxBlock).not.toContain("fdmUniverseOutsideSupportSettings");
  });

  it("uses the canonical remote Airbox target for both FDM renderers", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");
    const airboxSettingsBlock = source.slice(
      source.indexOf("const airboxSettings = useMemo"),
      source.indexOf("const airboxQuantityCompatible", source.indexOf("const airboxSettings = useMemo")),
    );

    expect(airboxSettingsBlock).toContain("resolveTargetVisualization({");
    expect(airboxSettingsBlock).toContain("target: AIRBOX_VISUALIZATION_TARGET");
    expect(airboxSettingsBlock).toContain(
      "visualizationState: renderingState",
    );
    expect(airboxSettingsBlock).not.toContain("resolveViewport3DFdmTargetVisualization({");
    expect(airboxSettingsBlock).not.toContain("femLaneActive ? renderingState : null");

    const singleGridDisplayBlock = source.slice(
      source.indexOf("const fdmAirboxMaxVectorGlyphs ="),
      source.indexOf("const fdmAirboxBuildState =", source.indexOf("const fdmAirboxMaxVectorGlyphs =")),
    );
    expect(singleGridDisplayBlock).toContain("fdmSingleGridAirboxSettings");
    expect(singleGridDisplayBlock).not.toContain("fdmUniverseOutsideSupportSettings");
  });
  it("publishes the central FDM display sampling provenance in the HUD summary", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");

    expect(source).toContain(
      'domainMeta.data?.discretization === "fdm" && domainMeta.data.grid',
    );
    expect(source).toContain(
      "adaptFdmDomainPresentation(fdmDomainPresentation, fdmDisplayCellBudget)",
    );
    expect(source).toContain("formatFdmDisplaySamplingSummary({");
    expect(source).toContain("budget: fdmDomain.displayCellBudget");
    expect(source).toContain("displaySamples: fdmDomain.displayCellCount");
    expect(source).toContain("stride: fdmDomain.stride");
    expect(source).toContain("total: fdmDomain.totalCells");
    expect(source).toContain("material samples");
    expect(source).toContain('fdmInstanceModel.boundaryCoverage === "sampled"');
    expect(source).not.toContain("`${fdmDomain.displayCellCount}/${fdmDomain.totalCells}`");
  });

  it("reports FDM field mismatches only while the FDM lane is active", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");
    const expression = source.match(
      /fieldVector\.error\?\.message \?\?\s*([\s\S]*?)\s*\?\?\s*\(femLaneActive \? magneticPartFieldVectors/,
    )?.[1];
    expect(expression).toBeDefined();
    const resolveWarning = new Function(
      "fdmLaneActive", "fdmFieldCompatibility", `return ${expression}`,
    );
    const mismatch = { status: "mismatch", reason: "fdm-carrier-identity-unknown" };
    expect(resolveWarning(false, mismatch)).toBeNull();
    expect(resolveWarning(true, mismatch)).toBe(
      "FDM field degraded: fdm-carrier-identity-unknown",
    );
    expect(resolveWarning(true, { status: "compatible" })).toBeNull();
    expect(resolveWarning(true, null)).toBeNull();
  });

  it("keeps FEM colorbar identity compatible regardless of FDM-only diagnostics", () => {
    expect(
      resolveViewport3DFdmFieldIdentityCompatible({
        fdmFieldCompatibilityStatus: "mismatch",
        fdmLaneActive: false,
      }),
    ).toBe(true);
    expect(
      resolveViewport3DFdmFieldIdentityCompatible({
        fdmFieldCompatibilityStatus: "mismatch",
        fdmLaneActive: true,
      }),
    ).toBe(false);
  });

  it("suppresses FEM topology and manifest targets while an FDM domain is active", () => {
    const femDomain = {
      airboxParts: [{ id: "airbox" }],
      magneticParts: [{ id: "film" }],
      magneticSurfacePartsByPartId: new Map(),
      objectPartIds: new Map([["film", ["film"]]]),
      partsById: new Map([["film", { id: "film" }]]),
    } as never;

    for (const topologyFreshness of ["current", "stale", "unknown"] as const) {
      const lane = resolveViewport3DDomainRenderLane({
        discretization: "fdm",
        femDomain,
        topologyFreshness,
      });

      expect(lane.femDomain.magneticParts).toEqual([]);
      expect(lane.femDomain.airboxParts).toEqual([]);
      expect(lane.topologyCurrent).toBe(false);
      expect(lane.topologyRenderable).toBe(false);
    }
  });

  it("preserves FEM topology and manifest targets when no FDM domain is active", () => {
    const femDomain = {
      airboxParts: [{ id: "airbox" }],
      magneticParts: [{ id: "film" }],
      magneticSurfacePartsByPartId: new Map(),
      objectPartIds: new Map([["film", ["film"]]]),
      partsById: new Map([["film", { id: "film" }]]),
    } as never;

    const lane = resolveViewport3DDomainRenderLane({
      discretization: "fem",
      femDomain,
      topologyFreshness: "current",
    });

    expect(lane.femDomain).toBe(femDomain);
    expect(lane.topologyCurrent).toBe(true);
    expect(lane.topologyRenderable).toBe(true);
  });

  it("keeps unresolved session mode from opening a stale FEM renderer", () => {
    const femDomain = {
      airboxParts: [{ id: "airbox" }],
      magneticParts: [{ id: "film" }],
      magneticSurfacePartsByPartId: new Map(),
      objectPartIds: new Map([["film", ["film"]]]),
      partsById: new Map([["film", { id: "film" }]]),
    } as never;

    const lane = resolveViewport3DDomainRenderLane({
      discretization: null,
      femDomain,
      topologyFreshness: "current",
    });

    expect(lane.femDomain.magneticParts).toEqual([]);
    expect(lane.topologyCurrent).toBe(false);
    expect(lane.topologyRenderable).toBe(false);
  });

  it("does not surface FEM topology freshness labels in the FDM lane", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");

    expect(source).toContain(
      'const fdmLaneActive = viewportDataDiscretization === "fdm";',
    );
    expect(source).toContain(
      "const viewportDataDiscretization = useSessionStatusSelector((status) =>\n    resolveSessionTopologyDiscretization(status.data),\n  );",
    );
    expect(source).toContain(
      "const topologyFreshnessStatus = femLaneActive\n    ? resolveViewport3DTopologyFreshnessLabel(topologyFreshness)\n    : null;",
    );
    expect(source).toContain(
      "(femLaneActive ? topologyFreshnessStatus ?? topology.status : null)",
    );
    expect(source).toContain("(femLaneActive ? topology.error?.message : null)");
    expect(source).toContain(
      "(fdmLaneActive ? fdmBuildState?.error?.message : null)",
    );
    expect(source).toContain(
      "[objectVisualizationSnapshot, renderingState]",
    );
  });

  it("uses full metadata component for scalar spatial quantities", () => {
    expect(resolveViewport3DFieldMetaScalarComponent("eden_total", "magnitude"))
      .toBe("full");
    expect(resolveViewport3DFieldMetaScalarComponent("m", "magnitude"))
      .toBe("magnitude");
  });

  it("does not request generic field metadata for analysis mode fields", () => {
    const requests = resolveViewport3DPartScalarRangeRequests({
      fieldRenderOptions: {
        partScalarColorModes: new Map([["film-part", "magnitude"]]),
      },
      getPartSettings: () => ({
        ...DEFAULT_OBJECT_VISUALIZATION,
        activeQuantityId: "analysis:frequency-response:frequency-0002",
        shaderVisible: true,
        visible: true,
      }),
      magneticParts: [
        {
          part: {
            geometry_id: "film",
            id: "film-part",
            object_id: "film",
          } as never,
        },
      ],
    });

    expect(requests.size).toBe(0);
  });

  it("subscribes to build diagnostic snapshot versions for live compact diagnostics", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");

    expect(source).toContain("useSyncExternalStore");
    expect(source).toContain("subscribeViewport3DBuildDiagnostics");
    expect(source).toContain("getViewport3DBuildDiagnosticsSnapshotVersion");
    expect(source).toContain("buildDiagnosticsSnapshotVersion");
  });

  it("fails closed for ambiguous legacy FMRM membership", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");

    expect(source).toContain("resolveViewport3DFdmRealizedRegionIds(");
  });

  it("passes a current FDM grid identity to selection focus without a FEM fallback", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");

    expect(source).toContain("const fdmSelectionGrid = useMemo<FdmSelectionGrid | null>");
    expect(source).toContain(
      'fdmDomainPresentation?.resourceStatus === "realized"',
    );
    expect(source).toContain("resolveViewport3DSelectionBounds(");
    expect(source).toContain("fdmSelectionGrid,");
  });

  it("filters live authored region overlays once matching mesh-backed regions exist", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");
    const regionOverlayBlock = source.slice(
      source.indexOf("const regionOverlays = useMemo<RegionOverlayInput[]>"),
      source.indexOf(
        "const topologyFreshness = useMemo",
        source.indexOf("const regionOverlays = useMemo<RegionOverlayInput[]>"),
      ),
    );

    expect(regionOverlayBlock).toContain("resolveViewport3DRegionOverlays");
    expect(regionOverlayBlock).toContain(
      "realizedRegionKeys: meshBackedRegionKeys",
    );
    expect(regionOverlayBlock).toContain("meshBackedRegionKeys");
  });

  it("keeps stale topology geometry separate from every field-dependent model path", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");

    expect(source).toContain(
      "const topologyRenderModelForGeometry = topologyRenderable ? topologyRenderModel : null;",
    );
    expect(source).toContain(
      "const fieldCompatibleTopologyRenderModel = topologyCurrent\n    ? fieldTopologyRenderModel\n    : null;",
    );
    expect(source).toContain("femDomain.fieldCapableMagneticParts ?? femDomain.magneticParts");
    expect(source).toContain(
      "topologyRenderModel: fieldCompatibleTopologyRenderModel",
    );
    expect(source).toContain("topology: fieldCompatibleTopologyRenderModel");
    // The geometry-only topology model stays the live path; pinned saved
    // selections substitute their own saved-viewport topology model.
    expect(source).toContain(
      "const effectiveViewportTopologyModel = savedSelectionActive\n    ? savedViewportSceneModel?.topologyModel ?? null\n    : topologyRenderModelForGeometry;",
    );
    expect(source).toContain("topologyModel: effectiveViewportTopologyModel");
    expect(source).toContain(
      "Boolean(fdmDomain || fieldCompatibleTopologyRenderModel) &&",
    );
    expect(source).toContain(
      "magneticParts: fieldCompatibleTopologyRenderModel?.magneticParts ?? [],",
    );
    expect(source).toContain(
      "fdmSettings: fdmDomain ? fdmSettings : null,",
    );
    expect(source).toContain(
      "const tet4FmmqQualitySupported = useMemo(\n    () => topologySupportsTet4FmmqQuality(topology.data),\n    [topology.data],\n  );",
    );
    expect(source).toContain(
      "useViewport3DMeshQualityData(\n    Boolean(\n      liveViewportResourcesEnabled &&\n        fieldCompatibleTopologyRenderModel &&\n        meshQualityOverlayVisible &&\n        tet4FmmqQualitySupported,\n    ),\n  )",
    );
  });

  it("wraps primary field payloads as target field buffers without mixing legacy maps", () => {
    const primaryVector = fieldVectorFixture({ quantityId: "m" });
    const scopedVector = fieldVectorFixture({ pointCount: 2, quantityId: "m" });
    const scopedBuffer = buildViewport3DTargetFieldBuffer({
      fieldVector: scopedVector,
      query: {
        component: "full",
        scope_id: "part-b",
        scope_kind: "part",
      },
      targetIds: ["part-b"],
    });

    const merged = mergeViewport3DPrimaryTargetFieldBuffers({
      fieldRevision: "field-r1",
      fieldRenderOptions: {
        partFieldVectors: new Map([["part-b", scopedVector]]),
        partTargetFieldBuffers: new Map([["part-b", scopedBuffer]]),
        partVectorBudgets: new Map([
          ["part-a", 32],
          ["part-b", 32],
        ]),
        scalarColorModes: new Set(["x"]),
        scalarColorsVisible: true,
      },
      fieldVector: primaryVector,
      getPartSettings: (part) => ({
        ...DEFAULT_OBJECT_VISUALIZATION,
        activeQuantityId: part.id === "part-c" ? "H_eff" : "m",
        shaderVisible: true,
        vectorsVisible: part.id !== "part-c",
        visible: true,
      }),
      primaryFieldQuantityId: "m",
      primaryFieldRequest: {
        consumers: ["primary-field-vector"],
        quantityId: "m",
        query: {
          component: "full",
          scope_kind: "full",
        },
        requestId: "quantity=m&component=full&scope_kind=full",
      },
      primaryFieldResourceKey: fieldVectorResourceKey("m", {
        component: "full",
        scope_kind: "full",
      }),
      topology: {
        magneticParts: [
          { part: { id: "part-a", label: "A" } },
          { part: { id: "part-b", label: "B" } },
          { part: { id: "part-c", label: "C" } },
        ],
      } as never,
      topologyRevision: "topology-r1",
    });

    expect(merged.partFieldVectors).toBeUndefined();
    expect(merged.partTargetFieldBuffers?.get("part-a")).toMatchObject({
      capability: "full-vector-complete",
      consumers: [
        "part-a:surface",
        "part-a:vector-glyph",
        "primary-field-vector",
      ],
      fieldRevision: "field-r1",
      requestId: expect.stringContaining("component=full"),
      scopeKind: "full",
      topologyRevision: "topology-r1",
    });
    expect(merged.partTargetFieldBuffers?.get("part-b")).toBe(scopedBuffer);
    expect(merged.partTargetFieldBuffers?.has("part-c")).toBe(false);
  });

  it("wraps analysis mode payloads as active target field buffers", () => {
    const modeVector = fieldVectorFixture({
      quantityId: "analysis:eigen:sample-0000:mode-0002",
    });

    const merged = mergeViewport3DPrimaryTargetFieldBuffers({
      fieldRevision: "mode-field-r1",
      fieldRenderOptions: {
        partVectorBudgets: new Map([["part-a", 64]]),
        scalarColorModes: new Set(["magnitude"]),
        scalarColorsVisible: true,
      },
      fieldVector: modeVector,
      getPartSettings: () => ({
        ...DEFAULT_OBJECT_VISUALIZATION,
        activeQuantityId: "m",
        shaderVisible: true,
        vectorsVisible: true,
        visible: true,
      }),
      primaryFieldQuantityId: "analysis:eigen:sample-0000:mode-0002",
      primaryFieldRequest: {
        consumers: ["primary-field-vector"],
        quantityId: "analysis:eigen:sample-0000:mode-0002",
        query: {
          component: "full",
          scope_kind: "full",
          view: "phase_rotated_real",
        },
        requestId: "quantity=analysis:eigen:sample-0000:mode-0002&component=full",
      },
      primaryFieldResourceKey: fieldVectorResourceKey(
        "analysis:eigen:sample-0000:mode-0002",
        {
          component: "full",
          scope_kind: "full",
          view: "phase_rotated_real",
        },
      ),
      topology: {
        magneticParts: [{ part: { id: "part-a", label: "A" } }],
      } as never,
      topologyRevision: "topology-r1",
    });

    expect(merged.partTargetFieldBuffers?.get("part-a")).toMatchObject({
      capability: "full-vector-complete",
      consumers: [
        "part-a:surface",
        "part-a:vector-glyph",
        "primary-field-vector",
      ],
      fieldRevision: "mode-field-r1",
      quantityId: "analysis:eigen:sample-0000:mode-0002",
      scopeKind: "full",
      topologyRevision: "topology-r1",
    });
  });

  it("resolves planned resource payloads into target buffers without mixing legacy maps", () => {
    const targetQuantityVector = fieldVectorFixture({ quantityId: "H_eff" });
    const legacyOnlyVector = fieldVectorFixture({ quantityId: "m" });
    const resolved = resolveViewport3DResolvedPartFieldBuffers({
      getPartSettings: (part) => ({
        ...DEFAULT_OBJECT_VISUALIZATION,
        activeQuantityId: part.id === "part-a" ? "H_eff" : "m",
        shaderVisible: true,
        vectorsVisible: false,
        visible: true,
      }),
      magneticPartFieldVectors: new Map([["part-b", legacyOnlyVector]]),
      targetQuantityFieldRequests: new Map([
        [
          "H_eff",
          {
            consumers: ["part-a:surface"],
            quantityId: "H_eff",
            query: {
              component: "x",
              scope_id: "part-a",
              scope_kind: "part",
            },
            requestId: "quantity=H_eff&component=x&scope_kind=part&scope_id=part-a",
          },
        ],
      ]),
      targetQuantityFieldRevision: "target-r1",
      targetQuantityFieldVectors: new Map([["H_eff", targetQuantityVector]]),
      topology: {
        airboxParts: [],
        magneticParts: [
          { part: { id: "part-a", label: "A" } },
          { part: { id: "part-b", label: "B" } },
        ],
        nodeCount: 4,
      } as never,
      topologyRevision: "topology-r1",
    });

    expect(resolved.partFieldVectors.has("part-a")).toBe(false);
    expect(resolved.partTargetFieldBuffers.get("part-a")).toMatchObject({
      consumers: ["part-a:surface"],
      fieldRevision: "target-r1",
      quantityId: "H_eff",
      requestId: expect.stringContaining("quantity=H_eff"),
      scopeKind: "part",
      topologyRevision: "topology-r1",
    });
    expect(resolved.partFieldVectors.get("part-b")).toBeUndefined();
    expect(resolved.partTargetFieldBuffers.has("part-b")).toBe(false);
  });

  it("does not assign an unplanned quantity-keyed payload to a carrier", () => {
    const resolved = resolveViewport3DResolvedPartFieldBuffers({
      getPartSettings: () => ({
        ...DEFAULT_OBJECT_VISUALIZATION,
        activeQuantityId: "H_eff",
        shaderVisible: true,
        visible: true,
      }),
      targetQuantityFieldVectors: new Map([
        ["H_eff", fieldVectorFixture({ quantityId: "H_eff" })],
      ]),
      topology: {
        airboxParts: [],
        magneticParts: [{ part: { id: "part-a", label: "A" } }],
        nodeCount: 4,
      } as never,
    });

    expect(resolved.partFieldVectors.has("part-a")).toBe(false);
    expect(resolved.partTargetFieldBuffers.has("part-a")).toBe(false);
  });

  it("does not assign a request without a carrier consumer", () => {
    const request = {
      consumers: [],
      quantityId: "H_eff",
      query: {
        component: "full" as const,
        scope_id: "part-a",
        scope_kind: "part" as const,
      },
      requestId: "quantity=H_eff&component=full&scope_id=part-a&scope_kind=part",
    };
    const resolved = resolveViewport3DResolvedPartFieldBuffers({
      getPartSettings: () => ({
        ...DEFAULT_OBJECT_VISUALIZATION,
        activeQuantityId: "H_eff",
        shaderVisible: true,
        visible: true,
      }),
      targetQuantityFieldRequests: new Map([[request.requestId, request]]),
      targetQuantityFieldVectors: new Map([
        [request.requestId, fieldVectorFixture({ quantityId: "H_eff" })],
      ]),
      topology: {
        airboxParts: [],
        magneticParts: [{ part: { id: "part-a", label: "A" } }],
        nodeCount: 4,
      } as never,
    });

    expect(resolved.partFieldVectors.has("part-a")).toBe(false);
    expect(resolved.partTargetFieldBuffers.has("part-a")).toBe(false);
  });

  it("keeps requested resource identity when a decoded scoped payload reports another quantity", () => {
    const resolved = resolveViewport3DResolvedPartFieldBuffers({
      getPartSettings: () => ({
        ...DEFAULT_OBJECT_VISUALIZATION,
        activeQuantityId: "H_eff",
        shaderVisible: true,
        visible: true,
      }),
      magneticPartFieldQueries: new Map([
        [
          "part-a",
          {
            consumers: ["part-a:surface"],
            quantityId: "H_eff",
            query: {
              component: "full",
              scope_id: "part-a",
              scope_kind: "part",
            },
          },
        ],
      ]),
      magneticPartFieldVectors: new Map([
        ["part-a", fieldVectorFixture({ quantityId: "m" })],
      ]),
      topology: {
        airboxParts: [],
        magneticParts: [{ part: { id: "part-a", label: "A" } }],
        nodeCount: 4,
      } as never,
    });

    expect(resolved.partTargetFieldBuffers.get("part-a")).toMatchObject({
      quantityId: "m",
      resourceKey: fieldVectorResourceKey("H_eff", {
        component: "full",
        scope_id: "part-a",
        scope_kind: "part",
      }),
    });
  });

  it.each([undefined, null])("uses the Airbox H_demag target field when its quantity is %s", (airboxQuantityId) => {
    const query = { component: "full", scope_id: "airbox", scope_kind: "airbox" } as const;
    const requestId = fieldVectorResourceKey("H_demag", query);
    const resolved = resolveViewport3DResolvedPartFieldBuffers({
      airboxQuantityCompatible: true,
      airboxQuantityId,
      getPartSettings: () => DEFAULT_OBJECT_VISUALIZATION,
      targetQuantityFieldRequests: new Map([[requestId, {
        consumers: ["airbox:surface"],
        quantityId: "H_demag",
        query,
        requestId,
      }]]),
      targetQuantityFieldVectors: new Map([[requestId, fieldVectorFixture({ quantityId: "H_demag" })]]),
      topology: {
        airboxParts: [{ part: { id: "airbox", label: "Airbox", role: "air" } }],
        magneticParts: [],
        nodeCount: 4,
      } as never,
    });

    expect(resolved.partTargetFieldBuffers.get("airbox")).toMatchObject({ quantityId: "H_demag", scopeKind: "airbox" });
  });

  it("keeps synthetic airbox vectors as target buffers instead of legacy fields", () => {
    const resolved = resolveViewport3DResolvedPartFieldBuffers({
      airboxSyntheticVectorsEnabled: true,
      getPartSettings: () => DEFAULT_OBJECT_VISUALIZATION,
      topology: {
        airboxParts: [
          {
            part: {
              boundary_face_count: 0,
              boundary_face_start: 0,
              id: "airbox",
              label: "Airbox",
              node_indices: [0, 1],
              role: "air",
            },
          },
        ],
        magneticParts: [],
        nodeCount: 2,
      } as never,
      topologyRevision: "topology-r2",
    });

    expect(resolved.partFieldVectors.has("airbox")).toBe(false);
    expect(resolved.partTargetFieldBuffers.get("airbox")).toMatchObject({
      capability: "synthetic-full-vector",
      requestId: null,
      scopeId: "airbox",
      scopeKind: "airbox",
      topologyRevision: "topology-r2",
    });
  });

  it("gives production synthetic airbox vectors a stable topology-local build identity", () => {
    const decodedTopology: DecodedTopology = {
      boundaryFaceCount: 0,
      boundaryFaces: new Uint32Array(),
      boundaryMarkers: new Uint32Array(),
      elementCount: 0,
      elementMarkers: new Uint32Array(),
      indices: new Uint32Array(),
      nodeCount: 2,
      positions: new Float64Array([0, 0, 0, 1, 0, 0]),
    };
    const topology = buildViewport3DTopologyRenderModel(
      decodedTopology,
      [],
      [
        {
          boundary_face_count: 0,
          boundary_face_start: 0,
          element_count: 0,
          element_start: 0,
          id: "airbox",
          label: "Airbox",
          node_count: 2,
          node_indices: [0, 1],
          node_start: 0,
          role: "air" as const,
        },
      ],
      undefined,
      {
        meshGenerationId: "generation-7",
        meshRevision: 7,
        meshTopologyHash: "topology-hash-7",
      },
    );
    expect(topology).not.toBeNull();
    const resolveSyntheticBuffers = () =>
      resolveViewport3DResolvedPartFieldBuffers({
        airboxSyntheticVectorsEnabled: true,
        getPartSettings: () => DEFAULT_OBJECT_VISUALIZATION,
        sessionIdentity: TEST_SESSION_IDENTITY,
        topology,
        topologyRevision: "topology-r2",
      });
    const resolved = resolveSyntheticBuffers();
    const syntheticBuffer = resolved.partTargetFieldBuffers.get("airbox");

    expect(syntheticBuffer?.fieldRevision).not.toBeNull();
    expect(syntheticBuffer?.fieldRevision ?? "").toContain(
      "synthetic:airbox:+z",
    );
    expect(syntheticBuffer?.fieldRevision ?? "").toContain("topology-r2");
    expect(
      resolveSyntheticBuffers().partTargetFieldBuffers.get("airbox")
        ?.fieldRevision,
    ).toBe(syntheticBuffer?.fieldRevision);

    const fieldModel = buildViewport3DFieldRenderModel(topology, null, 1, {
      fieldRevision: "m-332",
      partQuantityIds: new Map([
        ["airbox", syntheticBuffer?.quantityId ?? "unknown"],
      ]),
      partTargetFieldBuffers: resolved.partTargetFieldBuffers,
      partVectorBudgets: new Map([["airbox", 2]]),
      scalarColorsVisible: false,
      topologyRevision: "topology-r2",
    });
    const buildReference = fieldModel?.targetPasses.get("airbox")?.vectors
      .buildReference;

    expect(buildReference).toMatchObject({
      fieldBufferId: syntheticBuffer?.bufferId,
      fieldRevision: syntheticBuffer?.fieldRevision,
      resourceKey: null,
    });
    expect(buildReference?.buildKey).not.toContain("m-332");
    if (!buildReference) {
      throw new Error("Expected a synthetic Airbox vector build reference");
    }
    const identifiedGlyphBuild = identifyVectorGlyphBuildResult(
      {
        colors: null,
        transforms: {
          count: 1,
          directions: new Float32Array(3),
          headCenters: new Float32Array(3),
          headScales: new Float32Array(3),
          shaftCenters: new Float32Array(3),
          shaftScales: new Float32Array(3),
        },
      },
      buildReference,
    );
    const registry = createViewport3DRenderAdoptionRegistry();
    registry.setCarrierTargets(new Map([["airbox", ["airbox"]]]));
    registry.retainDemand("airbox");
    const sourceVectorBuildKey = identifiedGlyphBuild.sourceVectorBuildKey;
    expect(sourceVectorBuildKey).toBe(buildReference.buildKey);
    if (!sourceVectorBuildKey) {
      throw new Error("Expected an identified synthetic vector source key");
    }
    recordVectorFieldAdoption({
      buildKey: sourceVectorBuildKey,
      byteLength: 60,
      carrierId: "airbox",
      fieldBufferId: identifiedGlyphBuild.sourceFieldBufferId ?? null,
      glyphCount: 1,
      resourceKey: identifiedGlyphBuild.sourceResourceKey,
      registry,
      sessionIdentity: TEST_SESSION_IDENTITY,
    });
    const receipt = registry.snapshot("airbox").find(
      ({ kind }) => kind === "vector",
    );

    expect(receipt).toMatchObject({
      fieldBufferId: syntheticBuffer?.bufferId,
      vectorBuildKey: buildReference.buildKey,
    });
    expect(receipt?.vectorBuildKey).not.toContain("m-332");
  });

  it("can disable vector glyphs and field colors independently for diagnostics", () => {
    const options = applyViewport3DFieldLayerDiagnosticOverrides(
      {
        fullVectorBudget: 64,
        partVectorBudgets: new Map([
          ["part-a", 32],
          ["part-b", 16],
        ]),
        scalarColorModes: new Set(["orientation", "magnitude"]),
        scalarColorsVisible: true,
      },
      {
        fieldColorLayersEnabled: false,
        vectorLayersEnabled: false,
      },
    );

    expect(options.fullVectorBudget).toBe(0);
    expect(options.partVectorBudgets).toEqual(new Map());
    expect(options.scalarColorModes).toEqual(new Set());
    expect(options.scalarColorsVisible).toBe(false);
  });

  it("keeps the previously displayed live field value while camera field updates are held", () => {
    expect(resolveViewport3DDisplayedLiveValue("next", "previous", true)).toBe(
      "previous",
    );
    expect(resolveViewport3DDisplayedLiveValue("next", "previous", false)).toBe(
      "next",
    );
  });

  it("retains the last compatible primary field frame across ready response with mismatched identity (LR-03)", () => {
    const tracker = new Viewport3DResourceTracker();
    const frameA: Viewport3DFieldVectorEnvelope = {
      data: {
        dtype: "float64",
        formatVersion: 3,
        domainGenerationId: "gen-1",
        grid: [1, 1, 1],
        indexing: "full_domain",
        meshTopologyRevision: "top-1",
        meshTopologyHash: "top-1",
        nComp: 3,
        pointCount: 1,
        quantityId: "m",
        scopeId: "part-1",
        scopeKind: "part",
        valueCount: 3,
        values: new Float64Array([1, 0, 0]),
      },
      etag: '"m-frame-a"',
      resourceKey:
        currentFieldVectorResourcePath("scope_kind=part&scope_id=part-1&component=full&expected_generation_id=gen-1&expected_carrier_revision=carrier-1&snapshot_id=snap-1"),
      responseMetadata: {
        carrierRevision: "carrier-1",
        component: "full",
        domainGenerationId: "gen-1",
        encoding: "FMVP;version=2",
        fieldIndexing: null,
        fieldRevision: "rev-A",
        identityIssues: [],
        meshTopologyHash: "top-1",
        nComp: 3,
        nodeIndexCount: null,
        pointCount: 1,
        quantityId: "m",
        scopeId: "part-1",
        scopeKind: "part",
        snapshotId: "snap-1",
        stageId: null,
        phaseRad: null,
        view: null,
        valueCount: 3,
      },
    };

    const frameB_MismatchedSnapshot: Viewport3DFieldVectorEnvelope = {
      ...frameA,
      etag: '"m-frame-b"',
      resourceKey:
        currentFieldVectorResourcePath("scope_kind=part&scope_id=part-1&component=full&expected_generation_id=gen-1&expected_carrier_revision=carrier-1&snapshot_id=snap-wrong"),
      responseMetadata: {
        ...frameA.responseMetadata!,
        fieldRevision: "rev-B",
        snapshotId: "snap-wrong",
      },
    };

    const frameC: Viewport3DFieldVectorEnvelope = {
      ...frameA,
      etag: '"m-frame-c"',
      responseMetadata: {
        ...frameA.responseMetadata!,
        fieldRevision: "rev-C",
      },
    };

    const request = {
      quantityId: "m",
      query: {
        component: "full",
        expected_carrier_revision: "carrier-1",
        expected_generation_id: "gen-1",
        scope_id: "part-1",
        scope_kind: "part",
        snapshot_id: "snap-1",
      },
    };

    // Step A: incoming frame A matches and is ready
    const stepA = resolvePrimaryFieldDisplayedEnvelope({
      incomingEnvelope: frameA,
      preparedRevision: "rev-A",
      retained: null,
      request,
      status: "ready",
      tracker,
    });
    expect(stepA.displayedEnvelope).toEqual({ ...frameA, retained: false });
    expect(stepA.displayedRevision).toBe("rev-A");
    expect(stepA.nextRetained).toEqual({
      envelope: { ...frameA, retained: false },
      revision: "rev-A",
    });

    // Step B: incoming frame B is ready but has mismatched snapshot_id
    const stepB = resolvePrimaryFieldDisplayedEnvelope({
      incomingEnvelope: frameB_MismatchedSnapshot,
      preparedRevision: "rev-B",
      retained: stepA.nextRetained,
      request,
      status: "ready",
      tracker,
    });
    // In step B, frame A is displayed with retained: true, and revision is rev-A (not rev-B)
    expect(stepB.displayedEnvelope).toEqual({ ...frameA, retained: true });
    expect(stepB.displayedRevision).toBe("rev-A");
    expect(stepB.nextRetained).toEqual({
      envelope: { ...frameA, retained: true },
      revision: "rev-A",
    });
    expect(tracker.getRetentionRejectionCounts()).toEqual({});

    // Step C: incoming frame C matches and is ready
    const stepC = resolvePrimaryFieldDisplayedEnvelope({
      incomingEnvelope: frameC,
      preparedRevision: "rev-C",
      retained: stepB.nextRetained,
      request,
      status: "ready",
      tracker,
    });
    expect(stepC.displayedEnvelope).toEqual({ ...frameC, retained: false });
    expect(stepC.displayedRevision).toBe("rev-C");
    expect(stepC.nextRetained).toEqual({
      envelope: { ...frameC, retained: false },
      revision: "rev-C",
    });

    // Scenario 2: request has new expected_generation_id -> retention is rejected, returns null, counter incremented
    const requestNewGeneration = {
      ...request,
      query: { ...request.query, expected_generation_id: "gen-2" },
    };
    const stepB_GenMismatch = resolvePrimaryFieldDisplayedEnvelope({
      incomingEnvelope: frameB_MismatchedSnapshot,
      preparedRevision: "rev-B",
      retained: stepA.nextRetained,
      request: requestNewGeneration,
      status: "ready",
      tracker,
    });
    expect(stepB_GenMismatch.displayedEnvelope).toBeNull();
    expect(stepB_GenMismatch.displayedRevision).toBeNull();
    expect(stepB_GenMismatch.nextRetained).toBeNull();
    expect(tracker.getRetentionRejectionCounts()).toEqual({
      generation: 1,
    });
  });

  it("does not retain a live field after switching to an observation frame source", () => {
    const envelope: Viewport3DFieldVectorEnvelope = {
      data: {
        dtype: "float64",
        grid: [1, 1, 1],
        nComp: 3,
        pointCount: 1,
        quantityId: "m",
        valueCount: 3,
        values: new Float64Array([1, 0, 0]),
      },
      etag: '"live-1"',
      resourceKey: DATA_FIELD_VECTOR_PATH.replace("{quantity_id}", "m"),
      responseMetadata: null,
    };
    const request = {
      quantityId: "m",
      query: { component: "full", scope_kind: "full" },
    };
    const live = resolvePrimaryFieldDisplayedEnvelope({
      incomingEnvelope: envelope,
      preparedRevision: "live-1",
      request,
      retained: null,
      sourceResourceKey: envelope.resourceKey,
      status: "ready",
    });

    const historical = resolvePrimaryFieldDisplayedEnvelope({
      incomingEnvelope: null,
      preparedRevision: null,
      request,
      retained: live.nextRetained,
      sourceResourceKey:
        DATA_OBSERVATION_FRAME_MAGNETIZATION_PATH.replace("{frame_id}", "frame-7"),
      status: "loading",
    });

    expect(historical).toEqual({
      displayedEnvelope: null,
      displayedRevision: null,
      nextRetained: null,
    });
  });

  it("reaches a retention fixed point in one step (regression: render loop)", () => {
    const tracker = new Viewport3DResourceTracker();
    const frameA: Viewport3DFieldVectorEnvelope = {
      data: {
        dtype: "float64",
        formatVersion: 3,
        domainGenerationId: "gen-1",
        grid: [1, 1, 1],
        indexing: "full_domain",
        meshTopologyRevision: "top-1",
        meshTopologyHash: "top-1",
        nComp: 3,
        pointCount: 1,
        quantityId: "m",
        scopeId: "part-1",
        scopeKind: "part",
        valueCount: 3,
        values: new Float64Array([1, 0, 0]),
      },
      etag: '"m-frame-a"',
      resourceKey:
        currentFieldVectorResourcePath("scope_kind=part&scope_id=part-1&component=full&expected_generation_id=gen-1&expected_carrier_revision=carrier-1&snapshot_id=snap-1"),
      responseMetadata: {
        carrierRevision: "carrier-1",
        component: "full",
        domainGenerationId: "gen-1",
        encoding: "FMVP;version=2",
        fieldIndexing: null,
        fieldRevision: "rev-A",
        identityIssues: [],
        meshTopologyHash: "top-1",
        nComp: 3,
        nodeIndexCount: null,
        pointCount: 1,
        quantityId: "m",
        scopeId: "part-1",
        scopeKind: "part",
        snapshotId: "snap-1",
        stageId: null,
        phaseRad: null,
        view: null,
        valueCount: 3,
      },
    };

    const frameB_MismatchedSnapshot: Viewport3DFieldVectorEnvelope = {
      ...frameA,
      etag: '"m-frame-b"',
      resourceKey:
        currentFieldVectorResourcePath("scope_kind=part&scope_id=part-1&component=full&expected_generation_id=gen-1&expected_carrier_revision=carrier-1&snapshot_id=snap-wrong"),
      responseMetadata: {
        ...frameA.responseMetadata!,
        fieldRevision: "rev-B",
        snapshotId: "snap-wrong",
      },
    };

    const request = {
      quantityId: "m",
      query: {
        component: "full",
        expected_carrier_revision: "carrier-1",
        expected_generation_id: "gen-1",
        scope_id: "part-1",
        scope_kind: "part",
        snapshot_id: "snap-1",
      },
    };

    // Path 1: Fresh read on ready + compatible incoming
    const freshStep1 = resolvePrimaryFieldDisplayedEnvelope({
      incomingEnvelope: frameA,
      preparedRevision: "rev-A",
      retained: null,
      request,
      status: "ready",
      tracker,
    });
    expect(freshStep1.nextRetained).not.toBeNull();
    const freshStep2 = resolvePrimaryFieldDisplayedEnvelope({
      incomingEnvelope: frameA,
      preparedRevision: "rev-A",
      retained: freshStep1.nextRetained,
      request,
      status: "ready",
      tracker,
    });
    expect(freshStep2.nextRetained).toBe(freshStep1.nextRetained);
    expect(freshStep2.displayedEnvelope).toBe(freshStep1.displayedEnvelope);

    // Path 2: Retention on ready + mismatched incoming identity
    const mismatchStep1 = resolvePrimaryFieldDisplayedEnvelope({
      incomingEnvelope: frameB_MismatchedSnapshot,
      preparedRevision: "rev-B",
      retained: freshStep1.nextRetained,
      request,
      status: "ready",
      tracker,
    });
    expect(mismatchStep1.nextRetained).not.toBeNull();
    const mismatchStep2 = resolvePrimaryFieldDisplayedEnvelope({
      incomingEnvelope: frameB_MismatchedSnapshot,
      preparedRevision: "rev-B",
      retained: mismatchStep1.nextRetained,
      request,
      status: "ready",
      tracker,
    });
    expect(mismatchStep2.nextRetained).toBe(mismatchStep1.nextRetained);
    expect(mismatchStep2.displayedEnvelope).toBe(mismatchStep1.displayedEnvelope);

    // Path 3: Retention on loading/stale with existing retained frame
    const loadingStep1 = resolvePrimaryFieldDisplayedEnvelope({
      incomingEnvelope: null,
      preparedRevision: null,
      retained: freshStep1.nextRetained,
      request,
      status: "loading",
      tracker,
    });
    expect(loadingStep1.nextRetained).not.toBeNull();
    const loadingStep2 = resolvePrimaryFieldDisplayedEnvelope({
      incomingEnvelope: null,
      preparedRevision: null,
      retained: loadingStep1.nextRetained,
      request,
      status: "loading",
      tracker,
    });
    expect(loadingStep2.nextRetained).toBe(loadingStep1.nextRetained);
    expect(loadingStep2.displayedEnvelope).toBe(loadingStep1.displayedEnvelope);

    // Path 4: Stale/loading with retained: null and matching incoming frame
    const staleStep1 = resolvePrimaryFieldDisplayedEnvelope({
      incomingEnvelope: frameA,
      preparedRevision: "rev-A",
      retained: null,
      request,
      status: "stale",
      tracker,
    });
    expect(staleStep1.nextRetained).not.toBeNull();
    const staleStep2 = resolvePrimaryFieldDisplayedEnvelope({
      incomingEnvelope: frameA,
      preparedRevision: "rev-A",
      retained: staleStep1.nextRetained,
      request,
      status: "stale",
      tracker,
    });
    expect(staleStep2.nextRetained).toBe(staleStep1.nextRetained);
    expect(staleStep2.displayedEnvelope).toBe(staleStep1.displayedEnvelope);

    // Iterative loop (up to 10 iterations) for fresh ready path
    let currentRetainedFresh: Viewport3DPrimaryFieldRetainedState | null = null;
    let freshIterations = 0;
    for (let i = 0; i < 10; i++) {
      freshIterations++;
      const result = resolvePrimaryFieldDisplayedEnvelope({
        incomingEnvelope: frameA,
        preparedRevision: "rev-A",
        retained: currentRetainedFresh,
        request,
        status: "ready",
        tracker,
      });
      if (result.nextRetained === currentRetainedFresh) {
        break;
      }
      currentRetainedFresh = result.nextRetained;
    }
    expect(freshIterations).toBe(2);

    // Iterative loop (up to 10 iterations) for retention on mismatch path
    let currentRetainedMismatch: Viewport3DPrimaryFieldRetainedState | null = freshStep1.nextRetained;
    let mismatchIterations = 0;
    for (let i = 0; i < 10; i++) {
      mismatchIterations++;
      const result = resolvePrimaryFieldDisplayedEnvelope({
        incomingEnvelope: frameB_MismatchedSnapshot,
        preparedRevision: "rev-B",
        retained: currentRetainedMismatch,
        request,
        status: "ready",
        tracker,
      });
      if (result.nextRetained === currentRetainedMismatch) {
        break;
      }
      currentRetainedMismatch = result.nextRetained;
    }
    expect(mismatchIterations).toBe(2);

    // Iterative loop (up to 10 iterations) for loading/stale with existing retained frame (Path 3)
    let currentRetainedLoading: Viewport3DPrimaryFieldRetainedState | null = freshStep1.nextRetained;
    let loadingIterations = 0;
    for (let i = 0; i < 10; i++) {
      loadingIterations++;
      const result = resolvePrimaryFieldDisplayedEnvelope({
        incomingEnvelope: null,
        preparedRevision: null,
        retained: currentRetainedLoading,
        request,
        status: "loading",
        tracker,
      });
      if (result.nextRetained === currentRetainedLoading) {
        break;
      }
      currentRetainedLoading = result.nextRetained;
    }
    expect(loadingIterations).toBe(2);

    // Iterative loop (up to 10 iterations) for stale initial adoption (Path 4)
    let currentRetainedStale: Viewport3DPrimaryFieldRetainedState | null = null;
    let staleIterations = 0;
    for (let i = 0; i < 10; i++) {
      staleIterations++;
      const result = resolvePrimaryFieldDisplayedEnvelope({
        incomingEnvelope: frameA,
        preparedRevision: "rev-A",
        retained: currentRetainedStale,
        request,
        status: "stale",
        tracker,
      });
      if (result.nextRetained === currentRetainedStale) {
        break;
      }
      currentRetainedStale = result.nextRetained;
    }
    expect(staleIterations).toBe(2);

    // Rejection path does not double-increment tracker counts when called with null retained
    const rejectionTracker = new Viewport3DResourceTracker();
    const reqGen2 = {
      ...request,
      query: { ...request.query, expected_generation_id: "gen-2" },
    };
    const rejStep1 = resolvePrimaryFieldDisplayedEnvelope({
      incomingEnvelope: frameA,
      preparedRevision: "rev-A",
      retained: freshStep1.nextRetained,
      request: reqGen2,
      status: "ready",
      tracker: rejectionTracker,
    });
    expect(rejStep1.nextRetained).toBeNull();
    expect(rejectionTracker.getRetentionRejectionCounts()).toEqual({ generation: 1 });

    const rejStep2 = resolvePrimaryFieldDisplayedEnvelope({
      incomingEnvelope: frameA,
      preparedRevision: "rev-A",
      retained: rejStep1.nextRetained,
      request: reqGen2,
      status: "ready",
      tracker: rejectionTracker,
    });
    expect(rejStep2.nextRetained).toBeNull();
    expect(rejectionTracker.getRetentionRejectionCounts()).toEqual({ generation: 1 });
  });

  it("stabilizes the render synchronization loop in at most two renders (regression: render loop)", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    const frameA: Viewport3DFieldVectorEnvelope = {
      data: {
        dtype: "float64",
        formatVersion: 3,
        domainGenerationId: "gen-1",
        grid: [1, 1, 1],
        indexing: "full_domain",
        meshTopologyRevision: "top-1",
        meshTopologyHash: "top-1",
        nComp: 3,
        pointCount: 1,
        quantityId: "m",
        scopeId: "part-1",
        scopeKind: "part",
        valueCount: 3,
        values: new Float64Array([1, 0, 0]),
      },
      etag: '"m-frame-a"',
      resourceKey:
        currentFieldVectorResourcePath("scope_kind=part&scope_id=part-1&component=full&expected_generation_id=gen-1&expected_carrier_revision=carrier-1&snapshot_id=snap-1"),
      responseMetadata: {
        carrierRevision: "carrier-1",
        component: "full",
        domainGenerationId: "gen-1",
        encoding: "FMVP;version=2",
        fieldIndexing: null,
        fieldRevision: "rev-A",
        identityIssues: [],
        meshTopologyHash: "top-1",
        nComp: 3,
        nodeIndexCount: null,
        pointCount: 1,
        quantityId: "m",
        scopeId: "part-1",
        scopeKind: "part",
        snapshotId: "snap-1",
        stageId: null,
        phaseRad: null,
        view: null,
        valueCount: 3,
      },
    };

    const frameB_MismatchedSnapshot: Viewport3DFieldVectorEnvelope = {
      ...frameA,
      etag: '"m-frame-b"',
      resourceKey:
        currentFieldVectorResourcePath("scope_kind=part&scope_id=part-1&component=full&expected_generation_id=gen-1&expected_carrier_revision=carrier-1&snapshot_id=snap-wrong"),
      responseMetadata: {
        ...frameA.responseMetadata!,
        fieldRevision: "rev-B",
        snapshotId: "snap-wrong",
      },
    };

    const frameC_Compatible: Viewport3DFieldVectorEnvelope = {
      ...frameA,
      etag: '"m-frame-c"',
      responseMetadata: {
        ...frameA.responseMetadata!,
        fieldRevision: "rev-C",
      },
    };

    const request = {
      quantityId: "m",
      query: {
        component: "full",
        expected_carrier_revision: "carrier-1",
        expected_generation_id: "gen-1",
        scope_id: "part-1",
        scope_kind: "part",
        snapshot_id: "snap-1",
      },
    };

    const tracker = new Viewport3DResourceTracker();

    let renderCount = 0;
    function TestRetentionHarness(props: {
      incomingEnvelope: Viewport3DFieldVectorEnvelope | null;
      status: string;
      preparedRevision: string | null;
      requestOverride?: typeof request;
    }) {
      renderCount++;
      const [primaryFieldRetained, setPrimaryFieldRetained] =
        useState<Viewport3DPrimaryFieldRetainedState | null>(null);
      const activeRequest = props.requestOverride ?? request;
      const { nextRetained } = useMemo(() => {
        return resolvePrimaryFieldDisplayedEnvelope({
          incomingEnvelope: props.incomingEnvelope,
          status: props.status,
          preparedRevision: props.preparedRevision,
          retained: primaryFieldRetained,
          request: activeRequest,
          tracker,
        });
      }, [props.incomingEnvelope, props.status, props.preparedRevision, primaryFieldRetained, activeRequest]);

      if (nextRetained !== primaryFieldRetained) {
        setPrimaryFieldRetained(nextRetained);
      }

      return null;
    }

    try {
      renderCount = 0;
      await act(async () => {
        root.render(
          createElement(TestRetentionHarness, {
            incomingEnvelope: frameA,
            status: "ready",
            preparedRevision: "rev-A",
          }),
        );
      });
      // Initial mount: 1st render has primaryFieldRetained=null -> setState -> 2nd render stabilizes
      expect(renderCount).toBeLessThanOrEqual(2);

      // Re-render with same frame
      const countBeforeRerender = renderCount;
      await act(async () => {
        root.render(
          createElement(TestRetentionHarness, {
            incomingEnvelope: frameA,
            status: "ready",
            preparedRevision: "rev-A",
          }),
        );
      });
      expect(renderCount - countBeforeRerender).toBe(1);

      // Transition to retention (mismatched snapshot arrives)
      const countBeforeMismatch = renderCount;
      await act(async () => {
        root.render(
          createElement(TestRetentionHarness, {
            incomingEnvelope: frameB_MismatchedSnapshot,
            status: "ready",
            preparedRevision: "rev-B",
          }),
        );
      });
      // Stabilizes in at most 2 renders
      expect(renderCount - countBeforeMismatch).toBeLessThanOrEqual(2);

      // Re-render during retention with another mismatched snapshot
      const countBeforeMismatchRerender = renderCount;
      await act(async () => {
        root.render(
          createElement(TestRetentionHarness, {
            incomingEnvelope: frameB_MismatchedSnapshot,
            status: "ready",
            preparedRevision: "rev-B",
          }),
        );
      });
      expect(renderCount - countBeforeMismatchRerender).toBe(1);

      // Transition back to ready (matching frame arrives)
      const countBeforeReturnToReady = renderCount;
      await act(async () => {
        root.render(
          createElement(TestRetentionHarness, {
            incomingEnvelope: frameC_Compatible,
            status: "ready",
            preparedRevision: "rev-C",
          }),
        );
      });
      expect(renderCount - countBeforeReturnToReady).toBeLessThanOrEqual(2);

      // Transition to stale
      const countBeforeStale = renderCount;
      await act(async () => {
        root.render(
          createElement(TestRetentionHarness, {
            incomingEnvelope: frameC_Compatible,
            status: "stale",
            preparedRevision: "rev-C",
          }),
        );
      });
      expect(renderCount - countBeforeStale).toBeLessThanOrEqual(2);

      // Transition to rejected retention (new generation request)
      const reqGen2 = {
        ...request,
        query: { ...request.query, expected_generation_id: "gen-2" },
      };
      const countBeforeRejection = renderCount;
      await act(async () => {
        root.render(
          createElement(TestRetentionHarness, {
            incomingEnvelope: frameC_Compatible,
            status: "ready",
            preparedRevision: "rev-C",
            requestOverride: reqGen2,
          }),
        );
      });
      expect(renderCount - countBeforeRejection).toBeLessThanOrEqual(2);
      expect(tracker.getRetentionRejectionCounts()).toEqual({ generation: 1 });
    } finally {
      await act(async () => {
        root.unmount();
      });
      dom.restore();
    }
  });

  it("keys the render model by the displayed payload revision", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");
    const buildStart = source.indexOf("const fieldRenderModel = useMemo");
    const buildEnd = source.indexOf("const visualizationDebugTargets", buildStart);
    const buildSource = source.slice(buildStart, buildEnd);

    expect(buildSource).toContain("fieldRevision: primaryFieldRevision");
    expect(buildSource).not.toContain(
      "fieldRevision: fieldVector.payloadRevision ?? fieldVector.revision",
    );
  });

  it("keeps camera transport hold outside the React scene model", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");

    expect(source).not.toContain("useViewport3DFieldUpdateHoldActive");
    expect(source).not.toContain("fieldUpdateHoldActive");
  });

  it("keeps the part scalar range revision resolver stable across renders", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");

    expect(source).toContain(
      "resolveRevision: resolveViewport3DPartScalarRangesRevision",
    );
    expect(source).not.toContain("resolveRevision: (data) =>");
  });

  it("keeps large full-domain scalar color builds out of the synchronous render model", () => {
    const options = resolveViewport3DFieldRenderModelBuildOptions({
      complexFieldVector: null,
      fieldRenderOptions: {
        partVectorBudgets: new Map([["part-a", 256]]),
        scalarColorModes: new Set(["x"]),
        scalarColorsVisible: true,
      },
      fieldVector: { pointCount: 75_000 } as never,
      topology: { nodeCount: 75_000 } as never,
    });

    expect(options.partVectorBudgets).toEqual(new Map([["part-a", 256]]));
    expect(options.scalarColorModes).toEqual(new Set());
    expect(options.scalarColorsVisible).toBe(false);
  });

  it("keeps large mapped scalar color builds out of the synchronous render model", () => {
    const options = resolveViewport3DFieldRenderModelBuildOptions({
      complexFieldVector: null,
      fieldRenderOptions: {
        scalarColorModes: new Set(["orientation"]),
        scalarColorsVisible: true,
      },
      fieldVector: { pointCount: 50_001 } as never,
      topology: {
        magneticParts: [
          {
            part: {
              id: "cofeb",
              nodeCount: 50_001,
              nodeStart: 10,
            },
          },
        ],
        nodeCount: 75_000,
      } as never,
    });

    expect(options.scalarColorModes).toEqual(new Set());
    expect(options.scalarColorsVisible).toBe(false);
  });

  it("keeps large per-part scalar color builds out of the synchronous render model", () => {
    const options = resolveViewport3DFieldRenderModelBuildOptions({
      complexFieldVector: null,
      fieldRenderOptions: {
        partFieldVectors: new Map([
          ["part:film", { pointCount: 75_000 } as never],
        ]),
        partScalarColorModes: new Map([["part:film", "y"]]),
        scalarColorModes: new Set(),
        scalarColorsVisible: true,
      },
      fieldVector: { pointCount: 75_000 } as never,
      topology: {
        airboxParts: [],
        magneticParts: [{ part: { id: "part:film" } }],
        nodeCount: 75_000,
      } as never,
    });

    expect(options.scalarColorModes).toEqual(new Set());
    expect(options.scalarColorsVisible).toBe(false);
  });

  it("keeps target-buffer scalar color builds out of the synchronous render model", () => {
    const fieldVector: DecodedFieldVector = {
      dtype: "float64",
      grid: [75_000, 1, 1],
      nComp: 1,
      pointCount: 75_000,
      quantityId: "m",
      valueCount: 75_000,
      values: new Float64Array(75_000),
    };
    const options = resolveViewport3DFieldRenderModelBuildOptions({
      complexFieldVector: null,
      fieldRenderOptions: {
        partScalarColorModes: new Map([["part:film", "y"]]),
        partTargetFieldBuffers: new Map([
          [
            "part:film",
            buildViewport3DTargetFieldBuffer({
              fieldVector,
              query: {
                component: "y",
                scope_id: "part:film",
                scope_kind: "part",
              },
              targetIds: ["part:film"],
            }),
          ],
        ]),
        scalarColorModes: new Set(),
        scalarColorsVisible: true,
      },
      fieldVector: null,
      topology: {
        airboxParts: [],
        magneticParts: [{ part: { id: "part:film" } }],
        nodeCount: 75_000,
      } as never,
    });

    expect(options.scalarColorModes).toEqual(new Set());
    expect(options.scalarColorsVisible).toBe(false);
  });

  it("keeps synchronous scalar colors for small, unmapped, and complex field cases", () => {
    const fieldRenderOptions = {
      scalarColorModes: new Set(["x"]),
      scalarColorsVisible: true,
    };

    expect(
      resolveViewport3DFieldRenderModelBuildOptions({
        complexFieldVector: null,
        fieldRenderOptions,
        fieldVector: { pointCount: 10_000 } as never,
        topology: { nodeCount: 10_000 } as never,
      }),
    ).toBe(fieldRenderOptions);
    expect(
      resolveViewport3DFieldRenderModelBuildOptions({
        complexFieldVector: null,
        fieldRenderOptions,
        fieldVector: { pointCount: 50_000 } as never,
        topology: { magneticParts: [], nodeCount: 75_000 } as never,
      }),
    ).toBe(fieldRenderOptions);
    expect(
      resolveViewport3DFieldRenderModelBuildOptions({
        complexFieldVector: {},
        fieldRenderOptions,
        fieldVector: { pointCount: 75_000 } as never,
        topology: { nodeCount: 75_000 } as never,
      }),
    ).toBe(fieldRenderOptions);
  });

  it("passes the resolved FDM target field vector to the cuboid layer", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");

    expect(source).toContain("const fdmFieldVector =");
    expect(source).toContain("resolveViewport3DFieldVectorForDomain({");
    expect(source).toContain("safeViewport3DDomainGenerationId(");
    expect(source).toContain(
      "resolveViewport3DTargetQuantityFieldVectorForTarget({",
    );
    expect(source).toContain("fieldVector: savedSelectionActive ? null : fdmFieldVector,");
  });

  it("builds synthetic +Z airbox vector fields without backend data", () => {
    const field = buildViewport3DAirboxSyntheticVectorField(
      {
        boundary_face_count: 0,
        boundary_face_start: 0,
        id: "airbox",
        label: "Airbox",
        node_indices: [2, 4, 6],
        role: "air",
      } as never,
      8,
    );

    expect(field).toMatchObject({
      dtype: "float64",
      grid: [3, 1, 1],
      nComp: 3,
      pointCount: 3,
      quantityId: "debug:airbox:synthetic:+z",
      valueCount: 9,
    });
    expect(Array.from(field?.values ?? [])).toEqual([
      0, 0, 1,
      0, 0, 1,
      0, 0, 1,
    ]);
  });

  it("keeps scoped part scalar ranges ahead of full-field fallback ranges", () => {
    const ranges = mergeViewport3DPartScalarRanges({
      baseRanges: new Map([
        ["part:film", new Map([["y", { max: 5, min: -5 }]])],
      ]),
      partFieldVectors: new Map([
        [
          "part:film",
          {
            dtype: "float64",
            grid: [2, 1, 1],
            nComp: 1,
            pointCount: 2,
            quantityId: "m",
            valueCount: 2,
            values: new Float64Array([100, 200]),
          },
        ],
        [
          "part:ring",
          {
            dtype: "float64",
            grid: [2, 1, 1],
            nComp: 1,
            pointCount: 2,
            quantityId: "m",
            valueCount: 2,
            values: new Float64Array([-2, 3]),
          },
        ],
      ]),
      partScalarColorModes: new Map([
        ["part:film", "y"],
        ["part:ring", "y"],
      ]),
    });

    expect(ranges.get("part:film")?.get("y")).toEqual({ max: 5, min: -5 });
    expect(ranges.get("part:ring")?.get("y")).toEqual({ max: 3, min: -2 });
  });

  it("derives part scalar ranges from target field buffers before legacy vectors", () => {
    const legacyVector: DecodedFieldVector = {
      dtype: "float64",
      grid: [2, 1, 1],
      nComp: 1,
      pointCount: 2,
      quantityId: "m",
      valueCount: 2,
      values: new Float64Array([100, 200]),
    };
    const targetVector: DecodedFieldVector = {
      dtype: "float64",
      grid: [2, 1, 1],
      nComp: 1,
      pointCount: 2,
      quantityId: "m",
      valueCount: 2,
      values: new Float64Array([-0.25, 0.75]),
    };
    const ranges = mergeViewport3DPartScalarRanges({
      partFieldVectors: new Map([["part:film", legacyVector]]),
      partScalarColorModes: new Map([["part:film", "y"]]),
      partTargetFieldBuffers: new Map([
        [
          "part:film",
          buildViewport3DTargetFieldBuffer({
            fieldVector: targetVector,
            query: {
              component: "y",
              scope_id: "part:film",
              scope_kind: "part",
            },
            targetIds: ["part:film"],
          }),
        ],
      ]),
    });

    expect(ranges.get("part:film")?.get("y")).toEqual({
      max: 0.75,
      min: -0.25,
    });
  });

  it("wires synthetic airbox vectors as a local render-only fallback", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");

    expect(source).toContain("airboxSettings.airboxSyntheticVectorsEnabled");
    expect(source).toContain("buildViewport3DAirboxSyntheticVectorField");
    expect(source).toContain(
      "airboxVectorsVisible && !airboxSettings.airboxSyntheticVectorsEnabled",
    );
    expect(source).toContain("resolveViewport3DResolvedPartFieldBuffers({");
    expect(source).toContain("if (partFieldVectors.has(partId) || partTargetFieldBuffers.has(partId))");
    expect(source).toContain("synthetic: true");
    expect(source).toContain("partTargetFieldBuffers.set(");
  });

  it("uses frequency-domain analysis overlay fields as the primary 3D field source", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");

    expect(source).toContain("useRenderableAnalysisFieldOverlay");
    expect(source).toContain("startAnalysisFieldOverlayPhaseAnimation");
    expect(source).toContain("const primaryFieldQuantityId = analysisOverlay?.fieldId ??");
    expect(source).toContain('(pinnedObservationActive || preparedSource ? "m" : selectedSnapshotId ? quantityId : modelQuantityId);');
    expect(source).toContain("const analysisPrimaryFieldDemandPlan = useMemo(() => {");
    expect(source).toContain("query: analysisOverlay.query,");
    expect(source).toContain("consumers: [\"primary-field-vector\"],");
    // The phase reaches materials through the clock's shared uniform, never
    // through React state or render options.
    expect(source).toContain("complexPhaseUniform: analysisOverlayPhaseUniform,");
    expect(source).toContain("analysisFieldOverlay.phaseClock.uniform");
    expect(source).not.toContain("analysisOverlay?.visualizationPhaseRad");
    expect(source).toContain("{ ignorePhase: true },");
    expect(source).toContain("resolveViewport3DAnalysisComplexFieldQuery");
    expect(source).toContain("asDecodedComplexFieldVector");
    expect(source).toContain("Boolean(analysisOverlay) ||");
  });

  it("binds modal surface provenance to the active owner and validated binary revision", () => {
    const metadata = {
      binaryQuery: {
        component: "full" as const,
        scope_kind: "full" as const,
        view: "complex" as const,
      },
      fieldId: "eigen-field-a",
      intent: {
        analysisRunId: "run a",
        analysisStageId: "stage/1",
        artifactRevision: "artifact-4",
        modeId: "mode:2",
        sampleId: "sample/3",
      },
      resourceRevision: "field-r9",
    };
    const canonicalResourceKey = resolveViewport3DFieldVectorResourceKey(
      metadata.fieldId,
      metadata.binaryQuery,
    );
    expect(
      resolveViewport3DModeFieldOverlaySourceIdentity({ metadata }),
    ).toEqual({
      fieldBufferId:
        "analysis-mode-field:run%20a:stage%2F1:artifact-4:sample%2F3:mode%3A2:eigen-field-a:field-r9",
      resourceKey: canonicalResourceKey,
    });
    expect(
      resolveViewport3DModeFieldOverlaySourceIdentity({ metadata: null }),
    ).toBeNull();

    const source = readFileSync(sceneModelSourceUrl, "utf8");
    expect(source).toContain("analysisFieldIntentActive: Boolean(analysisFieldIntent)");
    expect(source).toContain("analysisOverlaySourceIdentity,");
    expect(source).toContain("metadata.binaryQuery,");
    const chunkedColorBlock = source.slice(
      source.indexOf("const chunkedScalarColors = useViewport3DChunkedScalarColors({"),
      source.indexOf("const fieldRenderModelBuildOptions = useMemo(", source.indexOf("const chunkedScalarColors = useViewport3DChunkedScalarColors({")),
    );
    expect(chunkedColorBlock).toContain("!analysisFieldIntent");
  });

  it("requests analysis complex field data without making phase part of the resource key", () => {
    expect(
      resolveViewport3DAnalysisComplexFieldQuery({
        component: "full",
        phase_rad: 1.25,
        scope_kind: "full",
        view: "phase_rotated_real",
      }),
    ).toEqual({
      component: "full",
      scope_kind: "full",
      view: "complex",
    });
  });

  it("uses complex projection only for phase-rotated analysis views", () => {
    expect(
      resolveViewport3DAnalysisComplexProjectionEnabled({
        component: "full",
        phase_rad: 0,
        view: "phase_rotated_real",
      }),
    ).toBe(true);

    for (const view of ["real", "imag", "abs", "phase"] as const) {
      expect(
        resolveViewport3DAnalysisComplexProjectionEnabled({
          component: "full",
          phase_rad: 0,
          view,
        }),
      ).toBe(false);
    }
  });

  it("does not fetch authored regions before a scene resource exists", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");

    expect(source).toContain("useModelRegionsResource({");
    expect(source).toContain(
      "enabled: liveViewportResourcesEnabled && Boolean(scene.data)",
    );
  });

  it("does not use domain selections to filter object region overlays", () => {
    expect(
      resolveViewport3DRegionSelectionScope({
        kind: "domain",
        label: "fdm-fixture-domain",
        moduleSource: "viewport-3d",
        nodeId: "domain",
        objectId: "fdm-fixture-domain",
        ref: null,
      }),
    ).toEqual({
      selectedObjectId: null,
      selectedRegionId: null,
    });
  });

  it("requests scalar field components when the primary field is only used for scalar surface colors", () => {
    expect(
      resolveViewport3DPrimaryFieldQuery({
        fdmInstanceModelNeedsFieldVector: false,
        fdmSurfaceColorMode: null,
        fdmTopographyEnabled: false,
        fdmVectorsVisible: false,
        fieldRenderOptions: {
          fullVectorBudget: 0,
          partVectorBudgets: new Map(),
          scalarColorModes: new Set(["magnitude"]),
          scalarColorsVisible: true,
        },
      }),
    ).toEqual({
      component: "magnitude",
      scope_kind: "full",
    });

    expect(
      resolveViewport3DPrimaryFieldQuery({
        fdmInstanceModelNeedsFieldVector: false,
        fdmSurfaceColorMode: null,
        fdmTopographyEnabled: false,
        fdmVectorsVisible: false,
        fieldRenderOptions: {
          fullVectorBudget: 0,
          partVectorBudgets: new Map(),
          scalarColorModes: new Set(["x"]),
          scalarColorsVisible: true,
        },
      }),
    ).toEqual({
      component: "x",
      scope_kind: "full",
    });
  });

  it("plans primary field requests with canonical consumers and request identity", () => {
    const plan = resolveViewport3DPrimaryFieldDemandPlan({
      fdmInstanceModelNeedsFieldVector: false,
      fdmSurfaceColorMode: null,
      fdmTopographyEnabled: false,
      fdmVectorsVisible: false,
      fieldRenderOptions: {
        fullVectorBudget: 0,
        partVectorBudgets: new Map(),
        scalarColorModes: new Set(["x"]),
        scalarColorsVisible: true,
      },
      primaryFieldQuantityId: "m",
      snapshotQuery: {
        snapshot_id: "snapshot-3",
        stage_id: "stage-relax",
      },
    });

    expect(plan.demands).toEqual([
      expect.objectContaining({
        component: "full",
        passId: "primary-field:surface",
        passKind: "surface",
        quantityId: "m",
      }),
    ]);
    expect(plan.request).toMatchObject({
      consumers: ["primary-field:surface"],
      quantityId: "m",
      query: {
        component: "full",
        scope_kind: "full",
        snapshot_id: "snapshot-3",
        stage_id: "stage-relax",
      },
    });
    expect(plan.request?.requestId).toContain("quantity=m");
    expect(plan.request?.requestId).toContain("component=full");
    expect(plan.request?.requestId).toContain("scope_kind=full");
    expect(plan.request?.requestId).toContain("snapshot_id=snapshot-3");
    expect(plan.request?.requestId).toContain("stage_id=stage-relax");
  });

  it("plans one complete primary full-vector request when primary shader and vectors both need field data", () => {
    const plan = resolveViewport3DPrimaryFieldDemandPlan({
      fdmInstanceModelNeedsFieldVector: false,
      fdmSurfaceColorMode: null,
      fdmTopographyEnabled: false,
      fdmVectorsVisible: false,
      fieldRenderOptions: {
        fullVectorBudget: 0,
        partVectorBudgets: new Map([["part:film", 512]]),
        scalarColorModes: new Set(["x"]),
        scalarColorsVisible: true,
      },
      primaryFieldQuantityId: "m",
    });

    expect(plan.demands.map((demand) => demand.passKind).sort()).toEqual([
      "surface",
      "vector-glyph",
    ]);
    expect(plan.request).toMatchObject({
      consumers: [
        "primary-field:surface",
        "primary-field:vector-glyph",
      ],
      query: {
        component: "full",
        scope_kind: "full",
      },
    });
    expect(plan.request?.query).not.toHaveProperty("max_samples");
  });

  it("keeps full vector data when scalar surface colors need multiple components", () => {
    expect(
      resolveViewport3DPrimaryFieldQuery({
        fdmInstanceModelNeedsFieldVector: false,
        fdmSurfaceColorMode: null,
        fdmTopographyEnabled: false,
        fdmVectorsVisible: false,
        fieldRenderOptions: {
          fullVectorBudget: 0,
          partVectorBudgets: new Map(),
          scalarColorModes: new Set(["x", "y"]),
          scalarColorsVisible: true,
        },
      }),
    ).toEqual({
      component: "full",
      scope_kind: "full",
    });

    expect(
      resolveViewport3DPrimaryFieldQuery({
        fdmInstanceModelNeedsFieldVector: false,
        fdmSurfaceColorMode: "x",
        fdmTopographyEnabled: false,
        fdmVectorsVisible: false,
        fieldRenderOptions: {
          fullVectorBudget: 0,
          partVectorBudgets: new Map(),
          scalarColorModes: new Set(["magnitude"]),
          scalarColorsVisible: true,
        },
      }),
    ).toEqual({
      component: "full",
      scope_kind: "full",
    });
  });

  it("keeps magnetic part render options active for analysis eigen overlays", () => {
    const options = resolveViewport3DPrimaryFieldRenderOptions({
      analysisOverlayActive: true,
      fieldRenderOptions: {
        fullVectorBudget: 0,
        partVectorBudgets: new Map(),
        scalarColorModes: new Set(),
        scalarColorsVisible: false,
      },
      getPartSettings: () => ({
        activeQuantityId: "m",
        shaderVisible: true,
        surfaceColorSource: "magnitude",
        vectorBudget: 96,
        vectorsVisible: true,
        visible: true,
      }),
      magneticParts: [{ part: { id: "film" } as never }],
      quantityId: "analysis:eigen:sample-0000:mode-0002",
      vectorDomain: "auto",
    });

    expect(options.scalarColorsVisible).toBe(true);
    expect(options.scalarColorModes).toEqual(new Set(["magnitude"]));
    expect(options.partVectorBudgets?.get("film")).toBe(96);
  });

  it("uses analysis overlay appearance for mode field surface coloring", () => {
    const options = resolveViewport3DPrimaryFieldRenderOptions({
      analysisOverlayActive: true,
      analysisOverlayAppearance: {
        scalarColorPalette: "inferno",
        surfaceColorSource: "component_z",
      },
      fieldRenderOptions: {
        fullVectorBudget: 0,
        partVectorBudgets: new Map(),
        scalarColorModes: new Set(),
        scalarColorsVisible: false,
      },
      getPartSettings: () => ({
        activeQuantityId: "m",
        shaderVisible: true,
        surfaceColorSource: "magnitude",
        vectorBudget: 96,
        vectorsVisible: false,
        visible: true,
      }),
      magneticParts: [{ part: { id: "film" } as never }],
      quantityId: "analysis:eigen:sample-0000:mode-0002",
      vectorDomain: "auto",
    });

    expect(options.scalarColorPalette).toBe("inferno");
    expect(options.scalarColorsVisible).toBe(true);
    expect(options.scalarColorModes).toEqual(new Set(["z"]));
  });

  it("preserves per-part scalar color mode and palette for shared field rendering", () => {
    const options = resolveViewport3DPrimaryFieldRenderOptions({
      fieldRenderOptions: {
        fullVectorBudget: 0,
        partScalarColorModes: new Map([["film", "x"]]),
        partScalarColorPalettes: new Map([["film", "inferno"]]),
        partVectorBudgets: new Map(),
        scalarColorModes: new Set(["x"]),
        scalarColorPalette: "viridis",
        scalarColorsVisible: true,
      },
      getPartSettings: () => ({
        activeQuantityId: "m",
        scalarColorPalette: "inferno",
        shaderVisible: true,
        surfaceColorSource: "component_x",
        vectorBudget: 0,
        vectorsVisible: false,
        visible: true,
      }),
      magneticParts: [{ part: { id: "film" } as never }],
      quantityId: "m",
      vectorDomain: "auto",
    });

    expect(options.scalarColorModes).toEqual(new Set(["x"]));
    expect(options.partScalarColorModes?.get("film")).toBe("x");
    expect(options.partScalarColorPalettes?.get("film")).toBe("inferno");
    expect(options.targetRenderPlans?.get("film")).toMatchObject({
      quantityId: "m",
      shader: {
        palette: "inferno",
        scalarColorMode: "x",
        visible: true,
      },
      targetId: "film",
      vectors: {
        budget: 0,
        visible: false,
      },
    });
  });

  it("preserves per-part scalar color modes for non-primary quantities without making them global", () => {
    const options = resolveViewport3DPrimaryFieldRenderOptions({
      fieldRenderOptions: {
        fullVectorBudget: 0,
        partVectorBudgets: new Map(),
        scalarColorModes: new Set(),
        scalarColorPalette: "viridis",
        scalarColorsVisible: false,
      },
      getPartSettings: () => ({
        activeQuantityId: "H_eff",
        scalarColorPalette: "magma",
        shaderVisible: true,
        surfaceColorSource: "component_y",
        vectorBudget: 0,
        vectorsVisible: false,
        visible: true,
      }),
      magneticParts: [{ part: { id: "part:film" } as never }],
      quantityId: "m",
      vectorDomain: "auto",
    });

    expect(options.scalarColorModes).toEqual(new Set());
    expect(options.scalarColorsVisible).toBe(true);
    expect(options.partScalarColorModes?.get("part:film")).toBe("y");
    expect(options.partScalarColorPalettes?.get("part:film")).toBe("magma");
  });

  it("removes stale scalar color plans for hidden region-backed parts", () => {
    const options = resolveViewport3DPrimaryFieldRenderOptions({
      fieldRenderOptions: {
        fullVectorBudget: 0,
        partScalarColorModes: new Map([["part:film:core", "x"]]),
        partScalarColorPalettes: new Map([["part:film:core", "inferno"]]),
        partVectorBudgets: new Map([["part:film:core", 512]]),
        scalarColorModes: new Set(),
        scalarColorsVisible: true,
      },
      getPartSettings: () => ({
        activeQuantityId: "m",
        scalarColorPalette: "inferno",
        shaderVisible: true,
        surfaceColorSource: "component_x",
        vectorBudget: 512,
        vectorsVisible: true,
        visible: false,
      }),
      magneticParts: [{ part: { id: "part:film:core" } as never }],
      quantityId: "m",
      vectorDomain: "auto",
    });

    expect(Boolean(options.partScalarColorModes?.has("part:film:core"))).toBe(false);
    expect(Boolean(options.partScalarColorPalettes?.has("part:film:core"))).toBe(false);
    expect(Boolean(options.partVectorBudgets?.has("part:film:core"))).toBe(false);
    expect(options.scalarColorsVisible).toBe(false);
    expect(options.targetRenderPlans?.get("part:film:core")).toMatchObject({
      shader: { visible: false },
      vectors: { visible: false },
      visible: false,
    });
  });

  it("builds per-part scalar range metadata requests for numeric component color modes", () => {
    const requests = resolveViewport3DPartScalarRangeRequests({
      fieldRenderOptions: {
        partScalarColorModes: new Map([
          ["part:film", "y"],
          ["part:ring", "orientation"],
          ["part:cap", "magnitude"],
        ]),
      },
      getPartSettings: (part) => ({
        activeQuantityId: part.id === "part:cap" ? "H_eff" : "m",
        shaderVisible: part.id !== "part:ring",
        surfaceColorSource:
          part.id === "part:film"
            ? "component_y"
            : part.id === "part:cap"
              ? "magnitude"
              : "orientation",
        visible: true,
      } as never),
      magneticParts: [
        { part: { id: "part:film", object_id: "film" } as never },
        { part: { id: "part:ring", object_id: "ring" } as never },
        { part: { id: "part:cap" } as never },
      ],
      selectedSnapshotQuery: {
        snapshot_id: "snapshot-4",
        stage_id: "stage-1",
      },
    });

    expect([...requests]).toEqual([
      [
        "part:cap",
        {
          component: "magnitude",
          mode: "magnitude",
          partId: "part:cap",
          quantityId: "H_eff",
          scopeId: "part:cap",
          scopeKind: "part",
          snapshot_id: "snapshot-4",
          stage_id: "stage-1",
        },
      ],
      [
        "part:film",
        {
          component: "y",
          mode: "y",
          partId: "part:film",
          quantityId: "m",
          scopeId: "film",
          scopeKind: "object",
          snapshot_id: "snapshot-4",
          stage_id: "stage-1",
        },
      ],
    ]);
  });

  it("uses full field metadata for scalar spatial per-part color ranges", () => {
    const requests = resolveViewport3DPartScalarRangeRequests({
      fieldRenderOptions: {
        partScalarColorModes: new Map([["part:layer", "magnitude"]]),
      },
      getPartSettings: () => ({
        activeQuantityId: "eden_total",
        shaderVisible: true,
        surfaceColorSource: "colormap",
        visible: true,
      } as never),
      magneticParts: [
        { part: { id: "part:layer", object_id: "permalloy_layer" } as never },
      ],
    });

    expect(requests.get("part:layer")).toMatchObject({
      component: "full",
      mode: "magnitude",
      quantityId: "eden_total",
      scopeId: "permalloy_layer",
      scopeKind: "object",
    });
  });

  it("uses analysis overlay display pass appearance for mode field vectors", () => {
    const options = resolveViewport3DPrimaryFieldRenderOptions({
      analysisOverlayActive: true,
      analysisOverlayAppearance: {
        shaderVisible: false,
        vectorBudget: 512,
        vectorsVisible: true,
      },
      fieldRenderOptions: {
        fullVectorBudget: 0,
        partVectorBudgets: new Map(),
        scalarColorModes: new Set(["magnitude"]),
        scalarColorsVisible: true,
      },
      getPartSettings: () => ({
        activeQuantityId: "m",
        shaderVisible: true,
        surfaceColorSource: "magnitude",
        vectorBudget: 96,
        vectorsVisible: false,
        visible: true,
      }),
      magneticParts: [{ part: { id: "film" } as never }],
      quantityId: "analysis:eigen:sample-0000:mode-0002",
      vectorDomain: "auto",
    });

    expect(options.scalarColorsVisible).toBe(false);
    expect(options.scalarColorModes).toEqual(new Set());
    expect(options.partVectorBudgets?.get("film")).toBe(512);
  });

  it("treats solid analysis overlay coloring as material color, not scalar field coloring", () => {
    const options = resolveViewport3DPrimaryFieldRenderOptions({
      analysisOverlayActive: true,
      analysisOverlayAppearance: {
        shaderMonoColor: "#ff3366",
        surfaceColorSource: "solid",
      },
      fieldRenderOptions: {
        fullVectorBudget: 0,
        partVectorBudgets: new Map(),
        scalarColorModes: new Set(["magnitude"]),
        scalarColorsVisible: true,
      },
      getPartSettings: () => ({
        activeQuantityId: "m",
        shaderVisible: true,
        surfaceColorSource: "magnitude",
        vectorBudget: 96,
        vectorsVisible: false,
        visible: true,
      }),
      magneticParts: [{ part: { id: "film" } as never }],
      quantityId: "analysis:eigen:sample-0000:mode-0002",
      vectorDomain: "auto",
    });

    expect(options.scalarColorsVisible).toBe(false);
    expect(options.scalarColorModes).toEqual(new Set());
  });

  it("loads hysteresis point snapshots through the selected point quantity", () => {
    const selection = {
      kind: "analysis.chart-point",
      label: "Point 4",
      moduleSource: "analysis-plots",
      nodeId: "hysteresis-point-4",
      objectId: null,
      ref: {
        chartId: "hysteresis",
        kind: "analysis.chart-point",
        nodeId: "hysteresis-point-4",
        quantity: "m",
        rowIndex: 4,
        seriesId: "hysteresis",
        snapshotId: "hysteresis-stage-1-point-4",
        tableId: "hysteresis",
        type: "analysis-chart-point",
        x: 20,
        y: 0.82,
      },
    } as const;
    const selectedSnapshotId = resolveViewport3DSelectedSnapshotId(selection);

    expect(selectedSnapshotId).toBe("hysteresis-stage-1-point-4");
    expect(
      resolveViewport3DActiveQuantityId({
        selectedSnapshotId,
        selection,
        visualizationState: {
          active_quantity_id: "H_eff",
        } as never,
      }),
    ).toBe("m");
    expect(
      resolveViewport3DPrimaryFieldVectorEnabled({
        fdmInstanceModelNeedsFieldVector: false,
        fdmSurfaceColorMode: null,
        fdmVectorsVisible: false,
        fieldRenderOptions: {
          fullVectorBudget: 0,
          partVectorBudgets: new Map(),
          scalarColorModes: new Set(),
          scalarColorsVisible: false,
        },
        selectedSnapshotId,
      }),
    ).toBe(true);
    expect(
      resolveViewport3DPrimaryFieldQuery({
        fdmInstanceModelNeedsFieldVector: false,
        fdmSurfaceColorMode: null,
        fdmTopographyEnabled: false,
        fdmVectorsVisible: false,
        fieldRenderOptions: {
          fullVectorBudget: 0,
          partVectorBudgets: new Map(),
          scalarColorModes: new Set(),
          scalarColorsVisible: false,
        },
        snapshotId: selectedSnapshotId,
      }),
    ).toEqual({
      component: "full",
      scope_kind: "full",
      snapshot_id: "hysteresis-stage-1-point-4",
    });
  });

  it("routes chart-built hysteresis selections to snapshot field queries", () => {
    const chartSelection = buildHysteresisChartPointSelection({
      point: {
        branch_id: "descending",
        branch_ids: ["descending"],
        branch_index: 0,
        field_value_mT: -25,
        is_reversal_field: false,
        m_avg: [0.1, 0.2, 0.9],
        m_ip: 0.22,
        m_oop: 0.9,
        m_parallel: 0.82,
        minor_loop_id: null,
        parent_branch_id: null,
        point_id: 7,
        protocol_role: "major_descending",
        recoil_start_point_id: null,
        reversal_index: null,
        snapshot_id: "hysteresis_point_008",
        snapshot_resource_ref: null,
        snapshot_vector_resource_ref: `${DATA_FIELD_VECTOR_PATH.replace("{quantity_id}", "m")}?snapshot_id=hysteresis_point_008&stage_id=hysteresis-1`,
        status: "Completed",
      },
      stageId: "hysteresis-1",
      targetMetadata: {
        fieldOrientation: "in_plane_y",
        fieldRevision: 41,
        measurementAxis: "field_axis",
        meshIdentity: "study_domain",
      },
      yAxisKey: "m_parallel",
    });
    const selection: Selection = {
      kind: chartSelection.kind ?? null,
      label: chartSelection.label ?? null,
      moduleSource: "analysis-plots",
      nodeId: chartSelection.nodeId ?? null,
      objectId: chartSelection.objectId ?? null,
      ref: chartSelection.ref ?? null,
    };

    const target = resolveHysteresisStepViewportTarget(selection);
    const selectedSnapshotId = resolveViewport3DSelectedSnapshotId(selection);

    expect(target).toEqual({
      fieldOrientation: "in_plane_y",
      fieldRevision: 41,
      measurementAxis: "field_axis",
      meshIdentity: "study_domain",
      pointId: 7,
      quantityId: "m",
      resourceRef: `${DATA_FIELD_VECTOR_PATH.replace("{quantity_id}", "m")}?snapshot_id=hysteresis_point_008&stage_id=hysteresis-1`,
      snapshotId: "hysteresis_point_008",
      stageId: "hysteresis-1",
      targetId: "hysteresis-step:hysteresis-1:7",
    });
    expect(selectedSnapshotId).toBe("hysteresis_point_008");
    expect(
      resolveViewport3DActiveQuantityId({
        selectedSnapshotId,
        selection,
        visualizationState: { active_quantity_id: "H_eff" } as never,
      }),
    ).toBe("m");
    expect(
      resolveViewport3DPrimaryFieldQuery({
        fdmInstanceModelNeedsFieldVector: false,
        fdmSurfaceColorMode: null,
        fdmTopographyEnabled: false,
        fdmVectorsVisible: false,
        fieldRenderOptions: {
          fullVectorBudget: 0,
          partVectorBudgets: new Map(),
          scalarColorModes: new Set(),
          scalarColorsVisible: false,
        },
        snapshotId: selectedSnapshotId,
        snapshotQuery: resolveViewport3DSelectedSnapshotQuery(selection),
      }),
    ).toEqual({
      component: "full",
      scope_kind: "full",
      snapshot_id: "hysteresis_point_008",
      stage_id: "hysteresis-1",
    });
  });

  it("routes explorer hysteresis snapshot selections to snapshot field queries", () => {
    const selection: Selection = {
      kind: "study.stage.action",
      label: "Snapshot hysteresis_point_007",
      moduleSource: "explorer",
      nodeId: "model:study:stages:stage:hysteresis-1:field-point:7:snapshot:hysteresis_point_007",
      objectId: null,
      ref: {
        kind: "study.stage.action",
        nodeId:
          "model:study:stages:stage:hysteresis-1:field-point:7:snapshot:hysteresis_point_007",
        pointId: 7,
        quantityId: "m",
        resourceRef: `${DATA_FIELD_VECTOR_PATH.replace("{quantity_id}", "m")}?snapshot_id=hysteresis_point_007&stage_id=hysteresis-1`,
        snapshotId: "hysteresis_point_007",
        stageId: "hysteresis-1",
        stageIndex: 0,
        targetId: "hysteresis-step:hysteresis-1:7",
        type: "hysteresis-snapshot",
      },
    };

    const target = resolveHysteresisStepViewportTarget(selection);
    const selectedSnapshotId = resolveViewport3DSelectedSnapshotId(selection);

    expect(target).toEqual({
      fieldOrientation: null,
      fieldRevision: null,
      measurementAxis: null,
      meshIdentity: null,
      pointId: 7,
      quantityId: "m",
      resourceRef: `${DATA_FIELD_VECTOR_PATH.replace("{quantity_id}", "m")}?snapshot_id=hysteresis_point_007&stage_id=hysteresis-1`,
      snapshotId: "hysteresis_point_007",
      stageId: "hysteresis-1",
      targetId: "hysteresis-step:hysteresis-1:7",
    });
    expect(selectedSnapshotId).toBe("hysteresis_point_007");
    expect(
      resolveViewport3DActiveQuantityId({
        selectedSnapshotId,
        selection,
        visualizationState: { active_quantity_id: "H_eff" } as never,
      }),
    ).toBe("m");
    expect(
      resolveViewport3DPrimaryFieldQuery({
        fdmInstanceModelNeedsFieldVector: false,
        fdmSurfaceColorMode: null,
        fdmTopographyEnabled: false,
        fdmVectorsVisible: false,
        fieldRenderOptions: {
          fullVectorBudget: 0,
          partVectorBudgets: new Map(),
          scalarColorModes: new Set(),
          scalarColorsVisible: false,
        },
        snapshotId: selectedSnapshotId,
        snapshotQuery: resolveViewport3DSelectedSnapshotQuery(selection),
      }),
    ).toEqual({
      component: "full",
      scope_kind: "full",
      snapshot_id: "hysteresis_point_007",
      stage_id: "hysteresis-1",
    });
  });

  it("switches replay field resource keys between saved hysteresis snapshots", () => {
    const buildSelection = (
      stageId: string,
      pointId: number,
      snapshotId: string,
    ): Selection => ({
      kind: "study.stage.action",
      label: `Snapshot ${snapshotId}`,
      moduleSource: "explorer",
      nodeId: `model:study:stages:stage:${stageId}:field-point:${pointId}:snapshot:${snapshotId}`,
      objectId: null,
      ref: {
        kind: "study.stage.action",
        nodeId: `model:study:stages:stage:${stageId}:field-point:${pointId}:snapshot:${snapshotId}`,
        pointId,
        quantityId: "m",
        resourceRef: `${DATA_FIELD_VECTOR_PATH.replace("{quantity_id}", "m")}?snapshot_id=${snapshotId}&stage_id=${stageId}`,
        snapshotId,
        stageId,
        stageIndex: 0,
        targetId: `hysteresis-step:${stageId}:${pointId}`,
        type: "hysteresis-snapshot",
      },
    });
    const fieldQueryForSelection = (selection: Selection) => {
      const selectedSnapshotId = resolveViewport3DSelectedSnapshotId(selection);
      return resolveViewport3DPrimaryFieldQuery({
        fdmInstanceModelNeedsFieldVector: false,
        fdmSurfaceColorMode: null,
        fdmTopographyEnabled: false,
        fdmVectorsVisible: false,
        fieldRenderOptions: {
          fullVectorBudget: 0,
          partVectorBudgets: new Map(),
          scalarColorModes: new Set(),
          scalarColorsVisible: false,
        },
        snapshotId: selectedSnapshotId,
        snapshotQuery: resolveViewport3DSelectedSnapshotQuery(selection),
      });
    };

    const firstKey = resolveViewport3DFieldVectorResourceKey(
      "m",
      fieldQueryForSelection(buildSelection("hysteresis-1", 7, "hysteresis_point_007")),
    );
    const secondKey = resolveViewport3DFieldVectorResourceKey(
      "m",
      fieldQueryForSelection(buildSelection("hysteresis-2", 12, "hysteresis_point_012")),
    );

    expect(firstKey).toBe(
      `${DATA_FIELD_VECTOR_PATH.replace("{quantity_id}", "m")}?component=full&scope_kind=full&snapshot_id=hysteresis_point_007&stage_id=hysteresis-1`,
    );
    expect(secondKey).toBe(
      `${DATA_FIELD_VECTOR_PATH.replace("{quantity_id}", "m")}?component=full&scope_kind=full&snapshot_id=hysteresis_point_012&stage_id=hysteresis-2`,
    );
    expect(secondKey).not.toContain("hysteresis_point_007");
    expect(secondKey).not.toContain("hysteresis-1");
  });

  it("applies hysteresis snapshot queries to target-specific quantity fields", () => {
    expect(
      resolveViewport3DReplayFieldQuery(
        resolveViewport3DTargetFieldQuery({
          surfaceColorMode: "magnitude",
          vectorsVisible: false,
        })!,
        {
          snapshot_id: "hysteresis_point_007",
          stage_id: "hysteresis-1",
        },
      ),
    ).toEqual({
      component: "full",
      scope_kind: "full",
      snapshot_id: "hysteresis_point_007",
      stage_id: "hysteresis-1",
    });

    expect(
      resolveViewport3DReplayFieldQuery(
        resolveViewport3DTargetFieldQuery({
          surfaceColorMode: null,
          vectorsVisible: true,
        })!,
        {
          snapshot_id: "hysteresis_point_007",
          stage_id: "hysteresis-1",
        },
      ),
    ).toEqual({
      component: "full",
      scope_kind: "full",
      snapshot_id: "hysteresis_point_007",
      stage_id: "hysteresis-1",
    });
  });

  it("preserves hysteresis snapshot queries when target field requests merge to full vectors", () => {
    expect(
      mergeViewport3DFieldQuery(
        {
          component: "x",
          scope_kind: "full",
          snapshot_id: "hysteresis_point_007",
          stage_id: "hysteresis-1",
        },
        {
          component: "y",
          scope_kind: "full",
          snapshot_id: "hysteresis_point_007",
          stage_id: "hysteresis-1",
        },
      ),
    ).toEqual({
      component: "full",
      scope_kind: "full",
      snapshot_id: "hysteresis_point_007",
      stage_id: "hysteresis-1",
    });
  });

  it("preserves scoped target queries when target field requests merge to full vectors", () => {
    expect(
      mergeViewport3DFieldQuery(
        {
          component: "x",
          scope_id: "part-a",
          scope_kind: "part",
        },
        {
          component: "y",
          scope_id: "part-a",
          scope_kind: "part",
        },
      ),
    ).toEqual({
      component: "full",
      scope_id: "part-a",
      scope_kind: "part",
    });
  });

  it("plans target-specific quantity fields with request identity and consumers", () => {
    const demandPlan = resolveViewport3DTargetQuantityFieldDemandPlan({
      fdmSettings: null,
      getPartSettings: (part) =>
        ({
          activeQuantityId: part.id === "part:a" ? "H_eff" : "m",
          shaderVisible: true,
          surfaceColorSource: "component_x",
          vectorBudget: part.id === "part:a" ? 512 : 0,
          vectorsVisible: part.id === "part:a",
          visible: true,
        }) as never,
      magneticPartScopedFieldIds: new Set(),
      magneticParts: [
        { part: { id: "part:a" } },
        { part: { id: "part:b" } },
      ] as never,
      maxVectorGlyphs: 2048,
      primaryFieldQuantityId: "m",
      selectedSnapshotQuery: {
        snapshot_id: "hysteresis_point_007",
        stage_id: "hysteresis-1",
      },
    });
    const requests = resolveViewport3DTargetQuantityFieldRequests({
      fdmSettings: null,
      getPartSettings: (part) =>
        ({
          activeQuantityId: part.id === "part:a" ? "H_eff" : "m",
          shaderVisible: true,
          surfaceColorSource: "component_x",
          vectorBudget: part.id === "part:a" ? 512 : 0,
          vectorsVisible: part.id === "part:a",
          visible: true,
        }) as never,
      magneticPartScopedFieldIds: new Set(),
      magneticParts: [
        { part: { id: "part:a" } },
        { part: { id: "part:b" } },
      ] as never,
      maxVectorGlyphs: 2048,
      primaryFieldQuantityId: "m",
      selectedSnapshotQuery: {
        snapshot_id: "hysteresis_point_007",
        stage_id: "hysteresis-1",
      },
    });

    expect(demandPlan.demands).toEqual([
      expect.objectContaining({
        component: "full",
        passId: "part:a:surface",
        passKind: "surface",
        quantityId: "H_eff",
      }),
      expect.objectContaining({
        component: "full",
        passId: "part:a:vector-glyph",
        passKind: "vector-glyph",
        quantityId: "H_eff",
      }),
    ]);
    expect(demandPlan.requests).toHaveLength(1);
    expect(requests.size).toBe(1);
    const request = Array.from(requests.values())[0];
    expect(request).toMatchObject({
      consumers: [
        "part:a:surface",
        "part:a:vector-glyph",
      ],
      quantityId: "H_eff",
      query: {
        component: "full",
        scope_id: "part:a",
        scope_kind: "part",
        snapshot_id: "hysteresis_point_007",
        stage_id: "hysteresis-1",
      },
    });
    expect(request?.query).not.toHaveProperty("max_samples");
    expect(request?.requestId).toContain("quantity=H_eff");
    expect(request?.requestId).toContain("component=full");
    expect(request?.requestId).toContain("scope_kind=part");
    expect(request?.requestId).toContain("scope_id=part:a");
    expect(request?.requestId).toContain("snapshot_id=hysteresis_point_007");
    expect(request?.requestId).toContain("stage_id=hysteresis-1");
  });

  it("plans independent full-grid FDM resources for object and region targets with distinct quantities", () => {
    const demandPlan = resolveViewport3DTargetQuantityFieldDemandPlan({
      fdmSettings: null,
      fdmTargetSettings: [
        {
          label: "Left object",
          settings: {
            ...DEFAULT_OBJECT_VISUALIZATION,
            activeQuantityId: "H_eff",
            shaderVisible: true,
            surfaceColorSource: "component_x",
            vectorBudget: 256,
            vectorsVisible: true,
            visible: true,
          },
          targetId: "object:left",
        },
        {
          label: "Right core",
          settings: {
            ...DEFAULT_OBJECT_VISUALIZATION,
            activeQuantityId: "H_demag",
            shaderVisible: true,
            surfaceColorSource: "magnitude",
            vectorBudget: 0,
            vectorsVisible: false,
            visible: true,
          },
          targetId: "region:right:core",
        },
      ],
      getPartSettings: () => DEFAULT_OBJECT_VISUALIZATION,
      magneticPartScopedFieldIds: new Set(),
      magneticParts: [],
      maxVectorGlyphs: 2048,
      primaryFieldQuantityId: "m",
    });

    expect(demandPlan.requests).toHaveLength(2);
    expect(Array.from(demandPlan.requests.values())).toEqual([
      expect.objectContaining({
        consumers: ["region:right:core:surface"],
        quantityId: "H_demag",
        query: { component: "full", scope_kind: "full" },
      }),
      expect.objectContaining({
        consumers: ["object:left:surface", "object:left:vector-glyph"],
        quantityId: "H_eff",
        query: { component: "full", scope_kind: "full" },
      }),
    ]);
  });

  it("fails closed instead of assigning another quantity's FDM buffer to a target", () => {
    const request = {
      consumers: ["object:left:surface"],
      quantityId: "H_eff",
      query: { component: "full" as const, scope_kind: "full" as const },
      requestId: "quantity=H_eff&component=full&scope_kind=full",
    };

    expect(
      resolveViewport3DFdmTargetFieldVectorForTarget({
        primaryFieldQuantityId: "m",
        primaryFieldVector: fieldVectorFixture({ quantityId: "m" }),
        quantityId: "H_eff",
        targetFieldRequests: new Map([[request.requestId, request]]),
        targetFieldVectors: new Map([
          [request.requestId, fieldVectorFixture({ quantityId: "m" })],
        ]),
        targetId: "object:left",
      }),
    ).toBeNull();
  });

  it("prefers an exact scoped Airbox response over an unscoped primary field of the same quantity", () => {
    const request = {
      consumers: ["fdm-universe-outside-support:vector-glyph"],
      quantityId: "H_eff",
      query: {
        component: "full" as const,
        max_samples: 64,
        scope_kind: "airbox" as const,
      },
      requestId:
        "component=full&max_samples=64&quantity=H_eff&scope_kind=airbox",
    };
    const primaryField = fieldVectorFixture({
      quantityId: "H_eff",
      scopeKind: "full",
    });
    const scopedField = fieldVectorFixture({
      quantityId: "H_eff",
      scopeKind: "airbox",
    });

    expect(
      resolveViewport3DFdmTargetFieldVectorForTarget({
        primaryFieldQuantityId: "H_eff",
        primaryFieldVector: primaryField,
        quantityId: "H_eff",
        targetFieldRequests: new Map([[request.requestId, request]]),
        targetFieldVectors: new Map([[request.requestId, scopedField]]),
        targetId: "fdm-universe-outside-support",
      }),
    ).toMatchObject({
      fieldVector: scopedField,
      request,
      requestId: request.requestId,
    });
  });

  it("keeps stale field resources out of the render frame key when payload data is still visible", () => {
    expect(
      resolveViewport3DResourceFrameState({
        dataAvailable: true,
        error: null,
        id: "field-vector",
        payloadRevision: "etag-1",
        revision: "scalar-tick-2",
        status: "stale",
      }),
    ).toEqual({
      error: null,
      id: "field-vector",
      revision: "etag-1",
      status: "ready",
    });
  });

  it.each(["stale_complete", "pending"] as const)(
    "keeps topology-compatible %s field payloads in the render frame",
    (materializationState) => {
      expect(
        resolveViewport3DResourceFrameState({
          dataAvailable: true,
          error: null,
          id: "field-vector",
          materializationState,
          payloadRevision: "etag-step-40",
          revision: "freshness-step-50",
          status: "ready",
        }),
      ).toEqual({
        error: null,
        id: "field-vector",
        revision: "etag-step-40",
        status: "ready",
      });
    },
  );

  it("builds immediate region overlays from the committed scene while the region resource refreshes", () => {
    expect(
      resolveViewport3DRegionOverlays({
        objectTransformsById: new Map([
          ["film", { translation: [1, 2, 3] }],
        ]),
        regionResource: { geometry_realization_revision: 7, regions: [], scene_revision: 7 },
        scene: {
          objects: [
            {
              id: "film",
              regions: [
                {
                  name: "core",
                  region_id: "film:r1",
                  shape: {
                    axis: [0, 0, 1],
                    center: [0, 0, 0],
                    height: 2e-9,
                    kind: "cylinder",
                    radius: 50e-9,
                  },
                },
              ],
              transform: { translation: [0, 0, 0] },
              visible: true,
            },
          ],
        },
      }),
    ).toMatchObject([
      {
        name: "core",
        owner_object_id: "film",
        owner_transform: { translation: [1, 2, 3] },
        region_id: "film:r1",
      },
    ]);
  });

  it("normalizes fallback scene region shapes through the generated OpenAPI shape contract", () => {
    expect(
      resolveViewport3DRegionOverlays({
        objectTransformsById: new Map(),
        regionResource: { geometry_realization_revision: 7, regions: [], scene_revision: 7 },
        scene: {
          objects: [
            {
              id: "film",
              regions: [
                {
                  name: "good",
                  region_id: "film:good",
                  shape: {
                    center: [0, 0, 0],
                    kind: "sphere",
                    radius: 2,
                  },
                },
                {
                  name: "bad",
                  region_id: "film:bad",
                  shape: {
                    center: [0, 0, 0],
                    kind: "sphere",
                    radius: "2",
                  },
                },
                {
                  name: "csg",
                  region_id: "film:csg",
                  shape: {
                    expression: {},
                    kind: "csg",
                  },
                },
              ],
            },
          ],
        },
      }),
    ).toEqual([
      {
        enabled: true,
        frame: null,
        name: "good",
        owner_object_id: "film",
        owner_transform: null,
        priority: null,
        region_id: "film:good",
        shape: {
          center: [0, 0, 0],
          kind: "sphere",
          radius: 2,
        },
      },
    ]);
  });

  it("deduplicates scene fallback overlays once the region resource is current", () => {
    expect(
      resolveViewport3DRegionOverlays({
        objectTransformsById: new Map(),
        regionResource: {
          geometry_realization_revision: 8,
          regions: [
            {
              bounds_max: [0, 0, 0],
              bounds_min: [0, 0, 0],
              enabled: true,
              interaction_refs: [],
              material_parameter_fields: [],
              material_ref: "permalloy",
              mesh_part_ids: [],
              name: "core",
              owner_object_id: "film",
              owner_path: "film/film:r1",
              region_id: "film:r1",
              source: "authored_object_region",
              source_body_ids: [],
              source_object_ids: ["film"],
            },
          ],
          scene_revision: 8,
        },
        scene: {
          objects: [
            {
              id: "film",
              regions: [{ name: "core", region_id: "film:r1" }],
            },
          ],
        },
      }),
    ).toHaveLength(1);
  });

  it("hides authored primitive overlays once a region is backed by current mesh parts", () => {
    expect(
      resolveViewport3DRegionOverlays({
        objectTransformsById: new Map(),
        realizedRegionKeys: new Set(["film\u0000film:r1"]),
        regionResource: {
          geometry_realization_revision: 8,
          regions: [
            {
              bounds_max: [0, 0, 0],
              bounds_min: [0, 0, 0],
              enabled: true,
              interaction_refs: [],
              material_parameter_fields: [],
              material_ref: "permalloy",
              mesh_part_ids: [],
              name: "core",
              owner_object_id: "film",
              owner_path: "film/film:r1",
              region_id: "film:r1",
              shape: {
                center: [0, 0, 0],
                kind: "sphere",
                radius: 1,
              },
              source: "authored_object_region",
              source_body_ids: [],
              source_object_ids: ["film"],
            },
          ],
          scene_revision: 8,
        },
        scene: {
          objects: [
            {
              id: "film",
              regions: [
                {
                  name: "core",
                  region_id: "film:r1",
                  shape: {
                    center: [0, 0, 0],
                    kind: "sphere",
                    radius: 1,
                  },
                },
              ],
            },
          ],
        },
      }),
    ).toEqual([]);
  });

  it("hides authored primitive overlays for mesh-backed geometry-id region aliases", () => {
    const realizedRegionKeys = resolveViewport3DMeshBackedRegionKeys([
      {
        material_ref: "permalloy",
        mesh_part_ids: ["part:film:r1"],
        name: "core",
        region_id: "mesh:film:r1",
        source_object_ids: ["film_geom"],
        source_region_candidate_id: "film:r1",
      },
    ] as never);

    expect(
      resolveViewport3DRegionOverlays({
        objectTransformsById: new Map(),
        realizedRegionKeys,
        regionResource: {
          geometry_realization_revision: 8,
          regions: [
            {
              bounds_max: [0, 0, 0],
              bounds_min: [0, 0, 0],
              enabled: true,
              interaction_refs: [],
              material_parameter_fields: [],
              material_ref: "permalloy",
              mesh_part_ids: [],
              name: "core",
              owner_object_id: "film",
              owner_path: "film/film:r1",
              region_id: "film:r1",
              shape: {
                center: [0, 0, 0],
                kind: "sphere",
                radius: 1,
              },
              source: "authored_object_region",
              source_body_ids: [],
              source_object_ids: ["film"],
            },
          ],
          scene_revision: 8,
        },
        scene: {
          objects: [
            {
              id: "film",
              regions: [
                {
                  name: "core",
                  region_id: "film:r1",
                  shape: {
                    center: [0, 0, 0],
                    kind: "sphere",
                    radius: 1,
                  },
                },
              ],
            },
          ],
        },
      }),
    ).toEqual([]);
  });

  it("maps mesh-backed region parts to the same visualization target as authored overlays", () => {
    const regions = [
      {
        bounds_max: [1, 1, 1],
        bounds_min: [0, 0, 0],
        element_count: 24,
        mesh_part_ids: ["part:film_geom"],
        name: "Film",
        region_id: "film",
        source_object_ids: ["film"],
        source_region_candidate_id: "film",
      },
      {
        bounds_max: [1, 1, 1],
        bounds_min: [0, 0, 0],
        element_count: 12,
        mesh_part_ids: ["part:film:core"],
        name: "Core",
        region_id: "film:core",
        source_object_ids: ["film"],
        source_region_candidate_id: "film:core",
      },
    ] as never;

    expect(resolveViewport3DMeshBackedRegionKeys(regions)).toEqual(
      new Set(["film\u0000film", "film\u0000film:core"]),
    );
    expect(resolveViewport3DRegionTargetByPartId(regions)).toEqual(
      new Map([
        [
          "part:film:core",
          {
            id: "region:film:film%3Acore",
            kind: "region",
            label: "Core",
          },
        ],
      ]),
    );
  });

  it("fails closed when one mesh-backed region claims multiple source objects", () => {
    const regions = [
      {
        bounds_max: [1, 1, 1],
        bounds_min: [0, 0, 0],
        element_count: 12,
        mesh_part_ids: ["part:shared:core"],
        name: "Shared core",
        region_id: "shared:core",
        source_object_ids: ["film-a", "film-b"],
        source_region_candidate_id: "shared:core",
      },
    ] as never;

    expect(resolveViewport3DRegionTargetByPartId(regions)).toEqual(new Map());
  });

  it("keeps only mesh-backed regions in the realized overlay input", () => {
    const regions = [
      {
        owner_object_id: "film",
        region_id: "film:core",
      },
      {
        owner_object_id: "film",
        region_id: "film:edge",
      },
    ] as never;

    expect(
      filterViewport3DMeshBackedRegionOverlays(
        regions,
        new Set(["film\u0000film:core"]),
      ),
    ).toEqual([regions[0]]);
  });

  it("carries realized mesh part ids into the mesh-backed overlay input", () => {
    const authored = [
      {
        enabled: true,
        name: "Core",
        owner_object_id: "film",
        region_id: "film:core",
        shape: { center: [0, 0, 0], kind: "sphere", radius: 1 },
      },
    ] as never;

    const overlays =
      resolveViewport3DMeshBackedRegionOverlays({
        manifestRegions: [
          {
            mesh_part_ids: ["part:film:core"],
            name: "Core",
            source_object_ids: ["film"],
            source_region_candidate_id: "film:core",
          },
        ] as never,
        regions: authored,
      });

    expect(overlays).toHaveLength(1);
    expect(overlays[0]).toMatchObject(
      {
        enabled: true,
        mesh_part_ids: ["part:film:core"],
        name: "Core",
        owner_object_id: "film",
        region_id: "film:core",
        shape: { center: [0, 0, 0], kind: "sphere", radius: 1 },
      },
    );
  });

  it("maps projected membership indices into realized mesh overlay inputs", () => {
    const authored = [
      {
        enabled: true,
        name: "Core",
        owner_object_id: "film",
        region_id: "film:core",
        shape: { center: [0, 0, 0], kind: "sphere", radius: 1 },
      },
    ] as never;

    const overlays = resolveViewport3DMembershipRegionOverlays({
      memberships: [
        {
          boundary_face_indices: [0],
          element_indices: [0, 2],
          mesh_id: "mesh:shared-domain",
          mesh_part_ids: [],
          mesh_revision: 41,
          node_indices: [0, 1, 2, 3],
          owner_object_id: "film",
          realization_method: "shape_centroid_geometry_projection_v1",
          realization_warnings: [
            "geometry_projection uses node and centroid membership; it is not a conformal mesh part",
          ],
          region_id: "film:core",
          source: "geometry_projection",
        },
      ] as never,
      regions: authored,
    });

    expect(overlays.regions).toEqual([
      {
        enabled: true,
        mesh_part_ids: ["membership:film:film%3Acore"],
        name: "Core",
        owner_object_id: "film",
        region_id: "film:core",
        shape: { center: [0, 0, 0], kind: "sphere", radius: 1 },
      },
    ]);
    expect(overlays.ownerParts).toEqual([
      {
        boundary_face_indices: [0],
        element_indices: [0, 2],
        id: "membership:film:film%3Acore",
        node_indices: [0, 1, 2, 3],
        object_id: "film",
        region_id: "film:core",
      },
    ]);
  });

  it("keeps projected FEM memberships owner-qualified when region ids collide", () => {
    const overlays = resolveViewport3DMembershipRegionOverlays({
      memberships: [
        {
          boundary_face_indices: [0],
          element_indices: [0],
          mesh_id: "mesh:shared-domain",
          mesh_part_ids: [],
          mesh_revision: 41,
          node_indices: [0, 1, 2],
          owner_object_id: "film-a",
          region_id: "core",
          source: "geometry_projection",
        },
        {
          boundary_face_indices: [1],
          element_indices: [1],
          mesh_id: "mesh:shared-domain",
          mesh_part_ids: [],
          mesh_revision: 41,
          node_indices: [3, 4, 5],
          owner_object_id: "film-b",
          region_id: "core",
          source: "geometry_projection",
        },
      ] as never,
      regions: [
        {
          enabled: true,
          name: "Core A",
          owner_object_id: "film-a",
          region_id: "core",
        },
        {
          enabled: true,
          name: "Core B",
          owner_object_id: "film-b",
          region_id: "core",
        },
      ] as never,
    });

    expect(overlays.regions).toEqual([
      expect.objectContaining({
        mesh_part_ids: ["membership:film-a:core"],
        name: "Core A",
        owner_object_id: "film-a",
        region_id: "core",
      }),
      expect.objectContaining({
        mesh_part_ids: ["membership:film-b:core"],
        name: "Core B",
        owner_object_id: "film-b",
        region_id: "core",
      }),
    ]);
    expect(overlays.ownerParts).toEqual([
      expect.objectContaining({
        id: "membership:film-a:core",
        object_id: "film-a",
        region_id: "core",
      }),
      expect.objectContaining({
        id: "membership:film-b:core",
        object_id: "film-b",
        region_id: "core",
      }),
    ]);

    expect(
      resolveViewport3DRegionTargetsForMembershipOwnerParts({
        manifestRegions: [],
        ownerParts: overlays.ownerParts,
        regions: overlays.regions,
      }),
    ).toEqual(
      new Map([
        [
          "membership:film-a:core",
          { id: "region:film-a:core", kind: "region", label: "Core A" },
        ],
        [
          "membership:film-b:core",
          { id: "region:film-b:core", kind: "region", label: "Core B" },
        ],
      ]),
    );
  });

  it("indexes membership regions once while preserving carrier and target ordering", () => {
    let regionIdReads = 0;
    const regionCount = 240;
    const ownerCount = 240;
    const regions = Array.from({ length: regionCount }, (_, index) => {
      const regionId = `film:r${index}`;
      return {
        get region_id() {
          regionIdReads += 1;
          return regionId;
        },
        name: `Region ${index}`,
        owner_object_id: "film",
      };
    });
    const ownerParts = Array.from({ length: ownerCount }, (_, index) => ({
      id: `membership:film:${encodeURIComponent(`film:r${index}`)}`,
      object_id: "film",
      region_id: `film:r${index}`,
    }));

    const targets = resolveViewport3DRegionTargetsForMembershipOwnerParts({
      manifestRegions: [
        {
          mesh_part_ids: ["mesh-backed-first"],
          name: "Mesh-backed first",
          source_object_ids: ["film"],
          source_region_candidate_id: "film:mesh-backed-first",
        },
      ] as never,
      ownerParts: ownerParts as never,
      regions: regions as never,
    });

    expect(Array.from(targets.entries()).slice(0, 3)).toEqual([
      [
        "mesh-backed-first",
        {
          id: "region:film:film%3Amesh-backed-first",
          kind: "region",
          label: "Mesh-backed first",
        },
      ],
      [
        "membership:film:film%3Ar0",
        {
          id: "region:film:film%3Ar0",
          kind: "region",
          label: "Region 0",
        },
      ],
      [
        "membership:film:film%3Ar1",
        {
          id: "region:film:film%3Ar1",
          kind: "region",
          label: "Region 1",
        },
      ],
    ]);
    expect(targets.size).toBe(regionCount + 1);
    expect(regionIdReads).toBeLessThanOrEqual(regionCount + 1);
  });

  it("requests memberships for all non-mesh-backed authored region overlays", () => {
    expect(
      resolveViewport3DRegionMembershipIds({
        meshBackedRegionKeys: new Set(["film\u0000film:mesh-backed"]),
        regions: [
          {
            owner_object_id: "film",
            region_id: "film:core",
          },
          {
            owner_object_id: "film",
            region_id: "film:edge",
          },
          {
            owner_object_id: "film",
            region_id: "film:core",
          },
          {
            owner_object_id: "film",
            region_id: "film:mesh-backed",
          },
          {
            owner_object_id: null,
            region_id: "film:missing-owner",
          },
        ] as never,
      }),
    ).toEqual(["film:core", "film:edge"]);
  });

  it("requires canonical spatial support for the ordinary primary quantity without assuming magnetic support", () => {
    const spatial = { solver_capability: "supported", requestable: true, renderable: true,
      materializable: true, interactive_preview: true, supports_preview_3d: true, location: "cell" };
    const quantityCatalog = { quantities: [
      { ...spatial, id: "m", domain: "magnetic_only" },
      { ...spatial, id: "V", domain: "full_domain" },
      { ...spatial, id: "E_total", domain: "magnetic_only", location: "global" },
    ] } as never;
    const empty = [{ id: "wire", magnetization_ref: null, physics_stack: [], regions: [] }] as never;
    const magnetic = [{ id: "film", magnetization_ref: { kind: "uniform" } }] as never;
    expect(resolveViewport3DModelQuantityId("m", quantityCatalog, empty)).toBe("");
    expect(resolveViewport3DModelQuantityId("V", quantityCatalog, empty)).toBe("V");
    expect(resolveViewport3DModelQuantityId("m", quantityCatalog, magnetic)).toBe("m");
    expect(resolveViewport3DModelQuantityId("E_total", quantityCatalog, magnetic)).toBe("");
    expect(resolveViewport3DModelQuantityId("missing", quantityCatalog, magnetic)).toBe("");
    expect(resolveViewport3DModelQuantityId("m", null, magnetic)).toBe("");
    expect(resolveViewport3DModelQuantityId("m", quantityCatalog, null)).toBe("");
    expect(canonicalFieldVectorQuery(resolveViewport3DModelQuantityId("m", quantityCatalog, empty)).quantityId).toBe("");
  });

  it("admits runtime overlay fields by publication and authored physics, never by presentation type", () => {
    const spatial = { solver_capability: "supported", requestable: true, renderable: true,
      materializable: true, interactive_preview: true, supports_preview_3d: true, location: "cell" };
    const catalog = { quantities: [
      { ...spatial, id: "frozen_spins", domain: "magnetic_only" },
      { ...spatial, id: "m", domain: "magnetic_only" },
      { ...spatial, id: "V", domain: "full_domain" },
      { ...spatial, id: "unsupported", domain: "full_domain", solver_capability: "unsupported", renderable: false },
    ] } as never;
    const published = new Set(["frozen_spins", "m", "V", "unsupported", "unknown"]);
    for (const role of ["antenna", "magnet"]) {
      const objects = [{ id: "sample", role, magnetization_ref: null, physics_stack: [], regions: [] }] as never;
      expect([...resolveViewport3DPublishedModelQuantityIds(published, catalog, objects)]).toEqual(["V"]);
    }
    const magnetic = [{ id: "sample", role: "antenna", magnetization_ref: "texture" }] as never;
    expect([...resolveViewport3DPublishedModelQuantityIds(published, catalog, magnetic)])
      .toEqual(["frozen_spins", "m", "V"]);
    expect(resolveViewport3DPublishedModelQuantityIds(new Set(["V"]), catalog, magnetic).has("frozen_spins")).toBe(false);
    expect(resolveViewport3DPublishedModelQuantityIds(null, catalog, magnetic).size).toBe(0);
    expect(resolveViewport3DPublishedModelQuantityIds(published, null, magnetic).size).toBe(0);
    expect(resolveViewport3DPublishedModelQuantityIds(published, catalog, null).size).toBe(0);
    expect(resolveViewport3DPublishedModelQuantityIds(published, catalog, []).has("frozen_spins")).toBe(false);
    const resolved = { quantities: [{
      ...spatial, id: "frozen_spins", domain: "magnetic_only",
      resolved_capability: { provider: "available", request: "field_vector", render: "renderable",
        publication: "interactive", materialization: "materialized" },
    }] } as never;
    expect(resolveViewport3DPublishedModelQuantityIds(published, resolved, magnetic).has("frozen_spins")).toBe(true);
    const unavailable = { quantities: [{
      ...spatial, id: "frozen_spins", domain: "magnetic_only",
      resolved_capability: { provider: "unavailable", request: "field_vector", render: "renderable",
        publication: "interactive", materialization: "materialized" },
    }] } as never;
    expect(resolveViewport3DPublishedModelQuantityIds(published, unavailable, magnetic).has("frozen_spins")).toBe(false);
  });

  it("passes canonical object context through owned-part and region settings without changing preferences", () => {
    const visualization = new ObjectVisualizationController();
    const target = { id: "object:wire", kind: "object" as const };
    visualization.patchTarget(target, { activeQuantityId: "m", shaderVisible: true, vectorsVisible: true, wireframeVisible: true });
    const before = visualization.getSnapshot();
    const part = { id: "owned-wire", object_id: "wire_geom" } as never;
    const quantityCatalog = { quantities: [{ id: "m", domain: "magnetic_only", solver_capability: "supported", requestable: true,
      renderable: true, materializable: true, interactive_preview: true, supports_preview_3d: true, location: "cell" }] } as never;
    const sceneObjectsById = new Map([["wire", { id: "wire", magnetization_ref: null, physics_stack: [], regions: [] } as never]]);
    const input = { objectVisualizationSnapshot: before, part, sceneObjectIds: new Set(["wire"]) };
    expect(resolveViewport3DPartVisualizationSettings(input).activeQuantityId).toBe("m");
    for (const regionTarget of [undefined, { id: "region:wire:core", kind: "region" as const }]) {
      expect(resolveViewport3DPartVisualizationSettings({ ...input, sceneObjectsById, quantityCatalog, regionTarget }))
        .toMatchObject({ activeQuantityId: "", vectorsVisible: false, wireframeVisible: true });
    }
    expect(resolveViewport3DPartVisualizationSettings({ ...input, sceneObjectsById, quantityCatalog: null }).activeQuantityId).toBe("");
    expect(resolveViewport3DPartVisualizationSettings({ ...input, sceneObjectsById: new Map(), quantityCatalog }).activeQuantityId).toBe("");
    expect(visualization.getSnapshot()).toBe(before);
  });

  it("does not apply an object's catalog to a mesh part without an object owner", () => {
    const visualization = new ObjectVisualizationController();
    const input = { objectVisualizationSnapshot: visualization.getSnapshot(), part: { id: "unowned-carrier" } as never };
    const legacy = resolveViewport3DPartVisualizationSettings(input);
    expect(resolveViewport3DPartVisualizationSettings({ ...input, sceneObjectsById: new Map(), quantityCatalog: null }))
      .toEqual(legacy);
  });

  it("forwards explicit FDM object and region context while leaving legacy targets unchanged", () => {
    const visualization = new ObjectVisualizationController();
    const objectContext = { object: { id: "wire", magnetization_ref: null, physics_stack: [] } as never, quantityCatalog: null };
    for (const target of [{ id: "object:wire", kind: "object" as const }, { id: "region:wire:core", kind: "region" as const }]) {
      const snapshot = visualization.getSnapshot();
      expect(resolveViewport3DFdmTargetVisualization({ snapshot, target, objectContext }).effectiveSettings.activeQuantityId).toBe("");
      expect(resolveViewport3DFdmTargetVisualization({ snapshot, target }).effectiveSettings.activeQuantityId).not.toBe("");
    }
  });

  it("inherits owner passes for mesh-backed regions except sparse overrides", () => {
    const visualization = new ObjectVisualizationController();
    const part = {
      id: "part:film:core",
      label: "Core",
      object_id: "film",
    } as never;
    const regionTarget = {
      id: "region:film:film%3Acore",
      kind: "region" as const,
    };
    visualization.patchTarget(
      { id: "object:film", kind: "object" },
      {
        shaderVisible: false,
        vectorsVisible: true,
        wireframeVisible: true,
      },
    );
    visualization.patchTarget(regionTarget, { wireframeVisible: false });

    expect(
      resolveViewport3DPartVisualizationSettings({
        objectVisualizationSnapshot: visualization.getSnapshot(),
        part,
        regionTarget,
        sceneObjectIds: new Set(["film"]),
      }),
    ).toMatchObject({
      shaderVisible: false,
      vectorsVisible: true,
      visible: true,
      wireframeVisible: false,
    });
  });

  it("keeps prefixed transport scope while normalizing the semantic part target once", () => {
    const visualization = new ObjectVisualizationController();
    const carrierPartId = "part:part-film";
    const renderingState = {
      targets: {
        airbox: {},
        objects: [],
        parts: [{ scope: "part", scope_id: carrierPartId }],
      },
    } as never;
    const resolved = resolveViewport3DResolvedPartFieldBuffers({
      getPartSettings: () => ({
        ...DEFAULT_OBJECT_VISUALIZATION,
        activeQuantityId: "H_eff",
        shaderVisible: true,
        visible: true,
      }),
      magneticPartFieldQueries: new Map([
        [
          carrierPartId,
          {
            quantityId: "H_eff",
            query: {
              component: "full",
              scope_id: carrierPartId,
              scope_kind: "part",
            },
          },
        ],
      ]),
      magneticPartFieldVectors: new Map([
        [carrierPartId, fieldVectorFixture({ quantityId: "H_eff" })],
      ]),
      topology: {
        airboxParts: [],
        magneticParts: [{ part: { id: carrierPartId, label: "Film" } }],
        nodeCount: 4,
      } as never,
    });

    expect(resolved.partTargetFieldBuffers.get(carrierPartId)).toMatchObject({
      resourceKey: fieldVectorResourceKey("H_eff", {
        component: "full",
        scope_id: carrierPartId,
        scope_kind: "part",
      }),
      scopeId: carrierPartId,
    });

    expect(
      resolveViewport3DPartVisualizationSettings({
        objectVisualizationSnapshot: visualization.getSnapshot(),
        part: {
          geometry_id: "projection-film",
          id: carrierPartId,
          object_id: null,
        } as never,
        renderingState,
        sceneObjectIds: new Set(),
      }).target,
    ).toMatchObject({ id: "part-film", kind: "part" });
  });

  it("applies backend region overrides to mesh-backed region parts", () => {
    const visualization = new ObjectVisualizationController();
    const part = {
      id: "part:film:core",
      label: "Core",
      object_id: "film",
    } as never;
    const regionTarget = {
      id: "region:film:film%3Acore",
      kind: "region" as const,
    };
    visualization.patchTarget(
      { id: "object:film", kind: "object" },
      {
        activeQuantityId: "m",
        shaderVisible: true,
        surfaceColorSource: "component_x",
        visible: true,
      },
    );

    expect(
      resolveViewport3DPartVisualizationSettings({
        objectVisualizationSnapshot: visualization.getSnapshot(),
        part,
        regionTarget,
        renderingState: {
          overrides: [
            {
              display: {
                surface: { visible: true },
                visible: false,
              },
              quantity: { active_quantity_id: "H_eff" },
              scope: "region",
              scope_id: "region:film:film%3Acore",
            },
          ],
        } as never,
      }),
    ).toMatchObject({
      activeQuantityId: "H_eff",
      shaderVisible: false,
      visible: false,
    });
  });

  it("allows an explicit region visibility override when its owner is hidden", () => {
    const visualization = new ObjectVisualizationController();
    const part = {
      geometry_id: "periodic_antidot_film:r1",
      id: "part:periodic_antidot_film:r1",
      label: "periodic_antidot_film:r1",
      object_id: "periodic_antidot_film",
    } as never;
    const regionTarget = {
      id: "region:periodic_antidot_film:periodic_antidot_film%3Ar1",
      kind: "region" as const,
    };
    visualization.patchTarget(
      { id: "object:periodic_antidot_film", kind: "object" },
      { visible: false },
    );
    visualization.patchTarget(regionTarget, {
      shaderVisible: true,
      visible: true,
      wireframeVisible: false,
    });

    expect(
      resolveViewport3DPartVisualizationSettings({
        objectVisualizationSnapshot: visualization.getSnapshot(),
        part,
        regionTarget,
        sceneObjectIds: new Set(["periodic_antidot_film"]),
      }),
    ).toMatchObject({
      shaderVisible: true,
      visible: true,
      wireframeVisible: false,
    });
  });

  it("applies region component color overrides to mesh-backed part render plans", () => {
    const visualization = new ObjectVisualizationController();
    const part = {
      id: "part:film:core",
      label: "Core",
      object_id: "film",
    } as never;
    const regionTarget = {
      id: "region:film:film%3Acore",
      kind: "region" as const,
    };
    visualization.patchTarget(
      { id: "object:film", kind: "object" },
      {
        activeQuantityId: "m",
        shaderVisible: true,
        surfaceColorSource: "orientation",
        visible: true,
      },
    );
    visualization.patchTarget(regionTarget, {
      activeQuantityId: "m",
      shaderVisible: true,
      surfaceColorSource: "component_z",
      visible: true,
    });

    const regionSettings = resolveViewport3DPartVisualizationSettings({
      objectVisualizationSnapshot: visualization.getSnapshot(),
      part,
      regionTarget,
    });
    const options = resolveViewport3DPrimaryFieldRenderOptions({
      fieldRenderOptions: {
        fullVectorBudget: 0,
        partVectorBudgets: new Map(),
        scalarColorModes: new Set(),
        scalarColorPalette: "viridis",
        scalarColorsVisible: false,
      },
      getPartSettings: () => regionSettings,
      magneticParts: [{ part }],
      quantityId: "m",
      vectorDomain: "auto",
    });

    expect(options.partScalarColorModes?.get("part:film:core")).toBe("z");
    expect(options.targetRenderPlans?.get("part:film:core")).toMatchObject({
      quantityId: "m",
      shader: {
        scalarColorMode: "z",
        surfaceColorSource: "component_z",
        visible: true,
      },
    });
  });

  it("inherits owner visualization for an unconfigured mesh-backed region", () => {
    const visualization = new ObjectVisualizationController();
    const part = {
      id: "part:film:core",
      label: "Core",
      object_id: "film",
    } as never;

    expect(
      resolveViewport3DPartVisualizationSettings({
        objectVisualizationSnapshot: visualization.getSnapshot(),
        part,
        regionTarget: {
          id: "region:film:film%3Acore",
          kind: "region",
        },
      }),
    ).toMatchObject({
      shaderVisible: true,
      visible: true,
      wireframeVisible: false,
    });
  });

  it("resolves selected region bounds from region overlays instead of whole object bounds", () => {
    expect(
      resolveViewport3DRegionSelectionBounds(
        {
          kind: "object.region.visualization",
          label: "Core",
          moduleSource: "explorer",
          nodeId: "node-region",
          objectId: "film",
          ref: {
            kind: "object.region.visualization",
            nodeId: "node-region",
            objectId: "film",
            regionId: "film:r1",
            type: "scene-object",
            visualizationTargetId: "region:film:film%3Ar1",
          },
        },
        [
          {
            enabled: true,
            frame: "object",
            name: "core",
            owner_object_id: "film",
            owner_transform: { translation: [1, 2, 3] },
            region_id: "film:r1",
            shape: {
              axis: [0, 0, 1],
              center: [0.5, 0, 0],
              height: 2,
              kind: "cylinder",
              radius: 4,
            },
          },
        ],
      ),
    ).toEqual({
      center: [1.5, 2, 3],
      radius: expect.closeTo(Math.hypot(8, 8, 2) / 2),
      size: [8, 8, 2],
    });
  });

  it("prefers canonical visualization quantity over stale compatibility state", () => {
    expect(
      resolveViewport3DVisualizationQuantityId({
        active_quantity_id: "H_demag",
        quantity: {
          active_quantity_id: "m",
        },
      } as never),
    ).toBe("m");
  });

  it("compares target quantities by canonical identity", () => {
    expect(sameViewport3DQuantityId("h_eff", "H_eff")).toBe(true);
    expect(sameViewport3DQuantityId("h_demag", "H_eff")).toBe(false);
    expect(
      sameViewport3DQuantityId(
        "analysis:eigen:sample-0000:mode-0000",
        "m",
      ),
    ).toBe(true);
  });

  it("keeps canonical-equivalent target quantities on the primary render path", () => {
    const primaryOptions = resolveViewport3DPrimaryFieldRenderOptions({
      fieldRenderOptions: {
        fullVectorBudget: 0,
        partVectorBudgets: new Map(),
        scalarColorModes: new Set(),
        scalarColorsVisible: false,
      },
      getPartSettings: () =>
        ({
          activeQuantityId: "h_eff",
          shaderVisible: true,
          surfaceColorSource: "magnitude",
          vectorBudget: 256,
          vectorsVisible: true,
          visible: true,
        }) as never,
      magneticParts: [{ part: { id: "part:free-layer" } }] as never,
      quantityId: "H_eff",
      vectorDomain: "auto",
    });

    expect(primaryOptions.scalarColorModes).toEqual(new Set(["magnitude"]));
    expect(primaryOptions.partVectorBudgets).toEqual(
      new Map([["part:free-layer", 256]]),
    );
  });

  it("keeps full field vectors when glyphs or orientation colors need vector components", () => {
    expect(
      resolveViewport3DPrimaryFieldQuery({
        fdmInstanceModelNeedsFieldVector: false,
        fdmSurfaceColorMode: null,
        fdmTopographyEnabled: false,
        fdmVectorsVisible: false,
        fieldRenderOptions: {
          fullVectorBudget: 256,
          scalarColorModes: new Set(["magnitude"]),
          scalarColorsVisible: true,
        },
      }),
    ).toEqual({
      component: "full",
      scope_kind: "full",
    });
    expect(
      resolveViewport3DPrimaryFieldQuery({
        fdmInstanceModelNeedsFieldVector: false,
        fdmSurfaceColorMode: null,
        fdmTopographyEnabled: false,
        fdmVectorsVisible: false,
        fieldRenderOptions: {
          fullVectorBudget: 0,
          partVectorBudgets: new Map(),
          scalarColorModes: new Set(["orientation"]),
          scalarColorsVisible: true,
        },
      }),
    ).toEqual({
      component: "full",
      scope_kind: "full",
    });
  });

  it("keeps target surface field queries full-vector across color projections", () => {
    expect(
      resolveViewport3DTargetFieldQuery({
        surfaceColorMode: null,
        vectorsVisible: false,
      }),
    ).toBeNull();
    expect(
      resolveViewport3DTargetFieldQuery({
        surfaceColorMode: "x",
        vectorsVisible: false,
      }),
    ).toEqual({
      component: "full",
      scope_kind: "full",
    });
    expect(
      resolveViewport3DTargetFieldQuery({
        surfaceColorMode: "orientation",
        vectorsVisible: false,
      }),
    ).toEqual({
      component: "full",
      scope_kind: "full",
    });
    expect(
      resolveViewport3DTargetFieldQuery({
        surfaceColorMode: "magnitude",
        vectorsVisible: true,
      }),
    ).toEqual({
      component: "full",
      scope_kind: "full",
    });
  });

  it("adds sample limits only for scoped vector-only field queries", () => {
    expect(
      resolveViewport3DScopedVectorFieldQuery({
        geometryScope: "full",
        maxSamples: 384,
        surfaceColorMode: null,
        vectorsVisible: true,
      }),
    ).toEqual({
      component: "full",
      max_samples: 384,
      scope_kind: "full",
    });
    expect(
      resolveViewport3DScopedVectorFieldQuery({
        geometryScope: "full",
        maxSamples: 384,
        surfaceColorMode: "magnitude",
        vectorsVisible: true,
      }),
    ).toEqual({
      component: "full",
      scope_kind: "full",
    });
  });

  it("does not let scoped airbox vectors force a full-domain primary field request", () => {
    const primaryOptions = resolveViewport3DPrimaryFieldRenderOptions({
      fieldRenderOptions: {
        fullVectorBudget: 0,
        partVectorBudgets: new Map([["part:__air__", 1024]]),
        scalarColorModes: new Set(["orientation"]),
        scalarColorsVisible: true,
      },
      getPartSettings: () =>
        ({
          activeQuantityId: "m",
          shaderVisible: true,
          surfaceColorSource: "magnitude",
          vectorBudget: 256,
          vectorsVisible: true,
          visible: true,
        }) as never,
      magneticParts: [
        {
          part: { id: "part:arch_waveguide" },
        },
      ] as never,
      quantityId: "h_demag",
      vectorDomain: "auto",
    });

    expect(primaryOptions.partVectorBudgets).toEqual(
      new Map([
        ["part:__air__", 1024],
        ["part:arch_waveguide", 256],
      ]),
    );
    const primaryDataOptions = resolveViewport3DPrimaryFieldDataOptions(
      primaryOptions,
      new Set(["part:__air__", "part:arch_waveguide"]),
    );

    expect(viewport3DFieldRenderOptionsNeedFieldData(primaryDataOptions)).toBe(false);
    expect(resolveViewport3DPrimaryFieldQuery({
      fdmInstanceModelNeedsFieldVector: false,
      fdmSurfaceColorMode: null,
      fdmTopographyEnabled: false,
      fdmVectorsVisible: false,
      fieldRenderOptions: primaryDataOptions,
    })).toEqual({
      component: "full",
      scope_kind: "full",
    });
  });

  it("builds airbox target buffers from the planned airbox request query", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");

    expect(source).toContain("const airboxFieldDemandPlan = useMemo(");
    expect(source).toContain("resolveViewport3DAirboxFieldVectorDemandPlan({");
    expect(source).toContain(
      "const airboxFieldVectorRequests = airboxFieldDemandPlan.requests;",
    );
    expect(source).toContain("airboxFieldVectorRequests?.get(partId)");
    expect(source).toContain("query: request.query");
    expect(source).not.toContain(
      "query: resolveViewport3DAirboxFieldVectorQuery({\n                ...airboxFieldQuery,\n                scope_id: partId,\n              }),",
    );
  });

  it("derives primary field resource keys and loads from the primary request object", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");

    expect(source).toContain("const analysisPrimaryFieldDemandPlan = useMemo");
    expect(source).toContain("const livePrimaryFieldDemandPlan = useMemo");
    expect(source).toContain("const primaryFieldDemandPlan =");
    expect(source).toContain("resolveViewport3DPrimaryFieldDemandPlan({");
    expect(source).toContain("const primaryFieldRequest = primaryFieldDemandPlan.request;");
    expect(source).toContain(
      "resolveViewport3DFieldVectorRequestResourceKey(primaryFieldRequest, preparedSource)",
    );
    expect(source).toContain("useViewport3DFieldVectorRequest(");
    expect(source).toContain("primaryFieldRequest,");
    expect(source).toContain("useModeFieldOverlayIntentResource({");
    expect(source).toContain("modeFieldOverlay.binary ?? displayedFieldVector");
    expect(source).not.toContain("const analysisComplexFieldVector = useViewport3DFieldVector(");
  });

  it("keeps vector-only magnetic parts on scoped sampled field requests", () => {
    const part = { id: "part:arch_waveguide" };
    const scopedRequests = resolveViewport3DScopedPartVectorFieldRequests({
      getPartSettings: () =>
        ({
          activeQuantityId: "m",
          shaderVisible: false,
          surfaceColorSource: "magnitude",
          vectorBudget: 512,
          vectorsVisible: true,
          visible: true,
        }) as never,
      maxVectorGlyphs: 2048,
      magneticParts: [{ part }] as never,
      vectorDomain: "auto",
    });

    expect(scopedRequests.get("part:arch_waveguide")).toMatchObject({
      quantityId: "m",
      query: {
        component: "full",
        max_samples: 512,
        scope_id: "part:arch_waveguide",
        scope_kind: "part",
      },
    });

    const primaryOptions = resolveViewport3DPrimaryFieldRenderOptions({
      fieldRenderOptions: {
        fullVectorBudget: 0,
        partVectorBudgets: new Map([["part:arch_waveguide", 512]]),
        scalarColorModes: new Set(),
        scalarColorsVisible: false,
      },
      getPartSettings: () =>
        ({
          activeQuantityId: "m",
          shaderVisible: false,
          surfaceColorSource: "magnitude",
          vectorBudget: 512,
          vectorsVisible: true,
          visible: true,
        }) as never,
      magneticParts: [{ part }] as never,
      quantityId: "m",
      vectorDomain: "auto",
    });

    expect(primaryOptions.partVectorBudgets).toEqual(
      new Map([["part:arch_waveguide", 512]]),
    );

    const primaryDataOptions = resolveViewport3DPrimaryFieldDataOptions(
      primaryOptions,
      new Set(["part:arch_waveguide"]),
    );

    expect(primaryDataOptions.partVectorBudgets).toEqual(new Map());
    expect(viewport3DFieldRenderOptionsNeedFieldData(primaryDataOptions)).toBe(
      false,
    );
  });

  it("returns scoped magnetic part requests with planner identity and consumers", () => {
    const scopedRequests = resolveViewport3DScopedPartVectorFieldRequests({
      getPartSettings: () =>
        ({
          activeQuantityId: "m",
          shaderVisible: true,
          surfaceColorSource: "component_y",
          vectorBudget: 512,
          vectorsVisible: true,
          visible: true,
        }) as never,
      maxVectorGlyphs: 2048,
      magneticParts: [{ part: { id: "part:free-layer" } }] as never,
      selectedSnapshotQuery: {
        snapshot_id: "hysteresis_point_009",
        stage_id: "hysteresis-1",
      },
      vectorDomain: "auto",
    });
    const request = scopedRequests.get("part:free-layer");

    expect(request?.consumers).toEqual([
      "part:free-layer:surface",
      "part:free-layer:vector-glyph",
    ]);
    expect(request?.requestId).toContain("quantity=m");
    expect(request?.requestId).toContain("component=full");
    expect(request?.requestId).toContain("scope_id=part:free-layer");
    expect(request?.requestId).toContain("scope_kind=part");
    expect(request?.requestId).toContain("snapshot_id=hysteresis_point_009");
    expect(request?.requestId).toContain("stage_id=hysteresis-1");
  });

  it("keeps vector-only airbox planned requests aligned with query semantics", () => {
    const airboxPlan = resolveViewport3DAirboxFieldVectorDemandPlan({
      airboxParts: [{ id: "part:__air__" }],
      fieldQuery: {
        component: "full",
        max_samples: 1200,
        scope_kind: "airbox",
      },
      quantityId: "H_eff",
      shaderVisible: true,
      surfaceColorSource: "component_x",
      vectorsVisible: true,
    });
    const request = airboxPlan.requests.get("part:__air__");

    expect(request?.query).toEqual({
      component: "full",
      max_samples: 1200,
      scope_id: "part:__air__",
      scope_kind: "airbox",
    });
    const resourceKey = resolveViewport3DFieldVectorResourceKey(
      "H_eff",
      request!.query,
    );
    const resourceQuery = new URLSearchParams(resourceKey.split("?")[1] ?? "");
    expect(resourceQuery.get("component")).toBe("full");
    expect(resourceQuery.get("max_samples")).toBe("1200");
    expect(resourceQuery.get("scope_id")).toBe("part:__air__");
    expect(resourceQuery.get("scope_kind")).toBe("airbox");
    expect(request?.requestId).toContain("component=full");
    expect(request?.requestId).toContain("max_samples=1200");
  });

  it("keeps scoped magnetic and airbox field demands available for diagnostics", () => {
    const scopedPlan = resolveViewport3DScopedPartVectorFieldDemandPlan({
      getPartSettings: () =>
        ({
          activeQuantityId: "m",
          shaderVisible: true,
          surfaceColorSource: "component_y",
          vectorBudget: 512,
          vectorsVisible: true,
          visible: true,
        }) as never,
      maxVectorGlyphs: 2048,
      magneticParts: [{ part: { id: "part:free-layer" } }] as never,
      selectedSnapshotQuery: {
        snapshot_id: "hysteresis_point_009",
        stage_id: "hysteresis-1",
      },
      vectorDomain: "auto",
    });
    const airboxPlan = resolveViewport3DAirboxFieldVectorDemandPlan({
      airboxParts: [{ id: "part:__air__" }],
      fieldQuery: {
        component: "full",
        max_samples: 1200,
        scope_kind: "airbox",
      },
      quantityId: "H_eff",
      replayQuery: {
        snapshot_id: "hysteresis_point_009",
        stage_id: "hysteresis-1",
      },
    });

    const diagnostics = summarizeViewport3DFieldDemandDiagnostics({
      demands: [...scopedPlan.demands, ...airboxPlan.demands],
      requests: [
        ...scopedPlan.requests.values(),
        ...Array.from(airboxPlan.requests.values(), (request) => ({
          consumers: request.consumers ?? [],
          query: request.query,
          quantityId: request.quantityId,
          requestId: request.requestId,
        })),
      ],
    });

    expect(scopedPlan.demands.map((demand) => demand.passKind)).toEqual([
      "surface",
      "vector-glyph",
    ]);
    expect(airboxPlan.demands.map((demand) => demand.passKind)).toEqual([
      "vector-glyph",
    ]);
    expect(diagnostics).toEqual([
      {
        demands: [
          "vector-glyph:full:sampled-ok max_samples=1200",
        ],
        requests: [
          "quantity=H_eff component=full scope=airbox:part:__air__ max_samples=1200 snapshot_id=hysteresis_point_009 stage_id=hysteresis-1 consumers=part:__air__:vector-glyph",
        ],
        targetId: "part:__air__",
      },
      {
        demands: [
          "surface:full:complete",
          "vector-glyph:full:complete",
        ],
        requests: [
          "quantity=m component=full scope=part:part:free-layer snapshot_id=hysteresis_point_009 stage_id=hysteresis-1 consumers=part:free-layer:surface,part:free-layer:vector-glyph",
        ],
        targetId: "part:free-layer",
      },
    ]);
  });

  it("keeps scoped surface demands when scalar aggregate sharing removes per-part requests", () => {
    const scopedPlan = resolveViewport3DScopedPartVectorFieldDemandPlan({
      getPartSettings: () =>
        ({
          activeQuantityId: "m",
          shaderVisible: true,
          surfaceColorSource: "component_x",
          vectorBudget: 0,
          vectorsVisible: false,
          visible: true,
        }) as never,
      maxVectorGlyphs: 2048,
      magneticParts: [
        { part: { id: "part:free-layer" } },
        { part: { id: "part:ring" } },
      ] as never,
      selectedSnapshotQuery: null,
      vectorDomain: "auto",
    });

    expect(scopedPlan.requests.size).toBe(0);
    expect(scopedPlan.demands.map((demand) => demand.passId)).toEqual([
      "part:free-layer:surface",
      "part:ring:surface",
    ]);
    expect(scopedPlan.demands.map((demand) => demand.component)).toEqual([
      "full",
      "full",
    ]);
  });

  it("uses one complete full-vector scoped request for component-colored magnetic parts with vectors", () => {
    const part = { id: "part:arch_waveguide" };
    const scopedRequests = resolveViewport3DScopedPartVectorFieldRequests({
      getPartSettings: () =>
        ({
          activeQuantityId: "m",
          shaderVisible: true,
          surfaceColorSource: "component_x",
          vectorBudget: 512,
          vectorsVisible: true,
          visible: true,
        }) as never,
      maxVectorGlyphs: 2048,
      magneticParts: [{ part }] as never,
      vectorDomain: "auto",
    });

    expect(scopedRequests.get("part:arch_waveguide")).toMatchObject({
      quantityId: "m",
      query: {
        component: "full",
        scope_id: "part:arch_waveguide",
        scope_kind: "part",
      },
    });
    expect(scopedRequests.get("part:arch_waveguide")?.query)
      .not.toHaveProperty("max_samples");
  });

  it("keeps component-colored magnetic parts on scoped full-vector field requests", () => {
    const part = { id: "part:arch_waveguide" };
    const scopedRequests = resolveViewport3DScopedPartVectorFieldRequests({
      getPartSettings: () =>
        ({
          activeQuantityId: "m",
          shaderVisible: true,
          surfaceColorSource: "component_x",
          vectorBudget: 0,
          vectorsVisible: false,
          visible: true,
        }) as never,
      maxVectorGlyphs: 2048,
      magneticParts: [{ part }] as never,
      vectorDomain: "auto",
    });

    expect(scopedRequests.get("part:arch_waveguide")).toMatchObject({
      quantityId: "m",
      query: {
        component: "full",
        scope_id: "part:arch_waveguide",
        scope_kind: "part",
      },
    });

    const primaryOptions = resolveViewport3DPrimaryFieldRenderOptions({
      fieldRenderOptions: {
        fullVectorBudget: 0,
        partVectorBudgets: new Map([["part:arch_waveguide", 512]]),
        scalarColorModes: new Set(),
        scalarColorsVisible: false,
      },
      getPartSettings: () =>
        ({
          activeQuantityId: "m",
          shaderVisible: true,
          surfaceColorSource: "component_x",
          vectorBudget: 0,
          vectorsVisible: false,
          visible: true,
        }) as never,
      magneticParts: [{ part }] as never,
      quantityId: "m",
      vectorDomain: "auto",
    });
    expect(primaryOptions.scalarColorsVisible).toBe(true);
    expect(primaryOptions.scalarColorModes).toEqual(new Set(["x"]));
    expect(primaryOptions.partScalarColorModes?.get("part:arch_waveguide")).toBe(
      "x",
    );
    expect(primaryOptions.partVectorBudgets).toEqual(new Map());
  });

  it("keeps all visible scalar-colored magnetic parts on one aggregate field request", () => {
    const scopedRequests = resolveViewport3DScopedPartVectorFieldRequests({
      getPartSettings: () =>
        ({
          activeQuantityId: "m",
          shaderVisible: true,
          surfaceColorSource: "magnitude",
          vectorBudget: 0,
          vectorsVisible: false,
          visible: true,
        }) as never,
      maxVectorGlyphs: 2048,
      magneticParts: [
        { part: { id: "part:a" } },
        { part: { id: "part:b" } },
      ] as never,
      vectorDomain: "auto",
    });

    expect(scopedRequests).toEqual(new Map());
  });

  it("does not let scalar aggregate sharing suppress vectors on one matching part", () => {
    const scopedRequests = resolveViewport3DScopedPartVectorFieldRequests({
      getPartSettings: (part) =>
        ({
          activeQuantityId: "m",
          shaderVisible: true,
          surfaceColorSource: "component_x",
          vectorBudget: part.id === "part:a" ? 512 : 0,
          vectorsVisible: part.id === "part:a",
          visible: true,
        }) as never,
      maxVectorGlyphs: 2048,
      magneticParts: [
        { part: { id: "part:a" } },
        { part: { id: "part:b" } },
      ] as never,
      vectorDomain: "auto",
    });

    expect(scopedRequests.get("part:a")).toMatchObject({
      quantityId: "m",
      query: {
        component: "full",
        scope_id: "part:a",
        scope_kind: "part",
      },
    });
    expect(scopedRequests.get("part:a")?.query)
      .not.toHaveProperty("max_samples");
  });

  it("keeps scalar-colored subsets on scoped field requests", () => {
    const scopedRequests = resolveViewport3DScopedPartVectorFieldRequests({
      getPartSettings: (part) =>
        ({
          activeQuantityId: "m",
          shaderVisible: part.id === "part:a",
          surfaceColorSource:
            part.id === "part:a" ? "magnitude" : "solid",
          vectorBudget: 0,
          vectorsVisible: false,
          visible: true,
        }) as never,
      maxVectorGlyphs: 2048,
      magneticParts: [
        { part: { id: "part:a" } },
        { part: { id: "part:b" } },
      ] as never,
      vectorDomain: "auto",
    });

    expect(scopedRequests.get("part:a")).toMatchObject({
      quantityId: "m",
      query: {
        component: "full",
        scope_id: "part:a",
        scope_kind: "part",
      },
    });
  });

  it("does not request field data for solid-colored magnetic parts", () => {
    const scopedRequests = resolveViewport3DScopedPartVectorFieldRequests({
      getPartSettings: () =>
        ({
          activeQuantityId: "m",
          shaderVisible: true,
          surfaceColorSource: "solid",
          vectorBudget: 512,
          vectorsVisible: false,
          visible: true,
        }) as never,
      maxVectorGlyphs: 2048,
      magneticParts: [{ part: { id: "part:solid" } }] as never,
      vectorDomain: "auto",
    });

    expect(scopedRequests).toEqual(new Map());
  });

  it("caps scoped vector-only requests to the interactive glyph budget", () => {
    const scopedRequests = resolveViewport3DScopedPartVectorFieldRequests({
      getPartSettings: () =>
        ({
          activeQuantityId: "m",
          shaderVisible: false,
          surfaceColorSource: "magnitude",
          vectorBudget: 48_461,
          vectorsVisible: true,
          visible: true,
        }) as never,
      maxVectorGlyphs: 2048,
      magneticParts: [{ part: { id: "part:arch_waveguide" } }] as never,
      vectorDomain: "auto",
    });

    expect(scopedRequests.get("part:arch_waveguide")?.query).toEqual({
      component: "full",
      max_samples: 2048,
      scope_id: "part:arch_waveguide",
      scope_kind: "part",
    });
  });

  it("feeds every visible FDM and FEM vector carrier through the global allocator", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");
    const allocationBlock = source.slice(
      source.indexOf("const fdmTargetVectorAllocations ="),
      source.indexOf("const fdmTargetViews: "),
    );

    expect(allocationBlock).toContain("fdmTargetViewsResult");
    expect(allocationBlock).toContain("fdmNativeLayerDomains");
    expect(allocationBlock).toContain("fdmMultilayerAirboxDomain");
    expect(allocationBlock).toContain("fieldCompatibleTopologyRenderModel");
    expect(allocationBlock).toContain('targetId: `fdm-target:${view.target.id}`');
    expect(allocationBlock).toContain('targetId: "fdm-airbox"');
    expect(allocationBlock).toContain('targetId: `fdm-native:${domain.layerId}`');
    expect(allocationBlock).toContain('targetId: "fdm-multilayer-airbox"');
    expect(allocationBlock).toContain(
      'targetId: `fem-part:${partModel.part.id}`',
    );
    expect(allocationBlock).toContain(
      "resolveViewport3DGlobalVectorAllocation(",
    );
    expect(source).toContain(
      "const globalFieldRenderOptionsWithPrimaryTargetBuffers = useMemo(",
    );
    expect(source).toContain(
      "applyViewport3DGlobalVectorAllocationsToFieldRenderOptions(",
    );
    expect(source).toContain(
      "fieldRenderOptions: globalFieldRenderOptionsWithPrimaryTargetBuffers",
    );
  });

  it("consumes visualization resources separately from the camera registry", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");

    expect(source).toContain(
      'import { useVisualizationStateResource } from "@/kernel/visualization/useVisualizationStateResource";',
    );
    expect(source).toContain(
      'import { useCameraRegistryCamera } from "@/kernel/visualization/useCameraRegistry";',
    );
    expect(source).toContain("const visualizationState = useVisualizationStateResource();");
    expect(source).toContain("const cameraRegistryCamera = useCameraRegistryCamera();");
    expect(source).toContain("const cameraView = resolveViewport3DSceneCameraView({");
    expect(source).toContain("const cameraResource = savedSelectionActive");
    expect(source).toContain("? savedViewportCamera.cameraResource");
    expect(source).toContain(": cameraView.cameraResource;");
    expect(source).not.toContain("useViewport3DVisualizationState");
  });

  it("subscribes to camera registry camera data without rendering on interactionActive flips", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");

    expect(source).toContain("useCameraRegistryCamera()");
    expect(source).not.toContain("useCameraRegistrySnapshot()");
    expect(source).not.toContain("interactionActive: cameraView.interactionActive");
    expect(source).not.toContain("resolveCommittedViewport3DFieldVector({");
  });

  it("observes backend camera state in the kernel registry without remote camera overwrite logic in the scene model", () => {
    const sceneModelSource = readFileSync(sceneModelSourceUrl, "utf8");
    const visualizationStateResourceSource = readFileSync(
      visualizationStateResourceSourceUrl,
      "utf8",
    );

    expect(visualizationStateResourceSource).toContain(
      "cameraRegistry.observeRemoteState(resource.data);",
    );
    expect(sceneModelSource).not.toContain("hasUnsatisfiedCameraPatch");
    expect(sceneModelSource).not.toContain("useViewport3DRemoteCameraSync");
  });

  it("surfaces field-vector load failures as explicit viewport issues", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");

    expect(source).toContain("fieldDataIssue");
    expect(source).toContain("fieldVectorEnabled && fieldVector.error");
    expect(source).toContain("resolveViewport3DFieldVectorRequestResourceKey");
  });

  it("keeps the issue banner as the single foreground surface for field-vector failures", () => {
    const message =
      "quantity 'm' is not requestable as a field vector: quantity_not_requestable";
    const issue = { message };

    expect(
      resolveViewport3DHudStatus({
        bannerOwnedMessages: [],
        fieldDataIssue: issue,
        status: ` ${message} `,
      }),
    ).toBe("");
    expect(
      resolveViewport3DHudStatus({
        bannerOwnedMessages: ["FDM field degraded: fdm-carrier-identity-unknown"],
        fieldDataIssue: { message: "Field grid does not match the FDM domain." },
        status: "FDM field degraded: fdm-carrier-identity-unknown",
      }),
    ).toBe("");
    // Higher-priority, unrelated failures stay visible next to the banner.
    expect(
      resolveViewport3DHudStatus({
        bannerOwnedMessages: [],
        fieldDataIssue: issue,
        status: "topology request failed",
      }),
    ).toBe("topology request failed");
    // Without a banner the HUD status is the only surface and is kept.
    expect(
      resolveViewport3DHudStatus({
        bannerOwnedMessages: [message],
        fieldDataIssue: null,
        status: message,
      }),
    ).toBe(message);
  });

  it("does not raise a global toast for primary field-vector failures the banner owns", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8").replace(/\r\n/g, "\n");

    expect(VIEWPORT3D_PRIMARY_FIELD_VECTOR_REQUEST_OPTIONS).toEqual({
      notifyOnError: false,
    });
    expect(source).toMatch(
      /const liveFieldVector = useViewport3DFieldVectorRequest\([\s\S]*?\{\s*\.\.\.VIEWPORT3D_PRIMARY_FIELD_VECTOR_REQUEST_OPTIONS,\s*pauseLoad: waitingForAuthoredFieldCatalog,\s*preparedSource,?\s*\},\s*\);/,
    );
    expect(source).toMatch(
      /const observationFieldVector = useViewport3DObservationFrameMagnetization\([\s\S]*?VIEWPORT3D_PRIMARY_FIELD_VECTOR_REQUEST_OPTIONS,\n {2}\);/,
    );
    // Other field-vector consumers have no banner and keep the default toast.
    expect(
      source.match(/\bVIEWPORT3D_PRIMARY_FIELD_VECTOR_REQUEST_OPTIONS\b/g),
    ).toHaveLength(3);
    expect(source).toContain(": hudStatus,");
  });

  it("surfaces a retryable issue when an enabled field is settled without a payload", () => {
    const retry = () => undefined;
    const resourceKey = fieldVectorResourceRef("m", "full", "current");

    expect(
      resolveViewport3DFieldDataIssue({
        fieldVectorDataAvailable: false,
        fieldVectorEnabled: true,
        fieldVectorErrorMessage: null,
        fieldVectorRefetch: retry,
        fieldVectorResourceKey: resourceKey,
        fieldVectorRevision: null,
        fieldVectorStatus: "ready",
        hysteresisReplayMeshCompatibility: {
          actualMeshIdentity: null,
          reason: null,
          requiredMeshIdentity: null,
          status: "compatible",
        },
        primaryFieldQuantityId: "m",
      }),
    ).toEqual({
      key: `${resourceKey}:none:not-materialized`,
      message:
        "Field vector is not materialized for the selected quantity. Retry to request it again.",
      quantityId: "m",
      resourceKey,
      retry,
    });
  });

  it("blocks hysteresis 3D replay field loads on mesh identity mismatch", () => {
    const retry = () => undefined;

    expect(
      resolveViewport3DFieldDataIssue({
        fieldVectorEnabled: false,
        fieldVectorErrorMessage: null,
        fieldVectorRefetch: retry,
        fieldVectorResourceKey: fieldVectorResourceRef(
          "m",
          "hysteresis_point_005",
          "hysteresis-1",
        ),
        fieldVectorRevision: null,
        hysteresisReplayMeshCompatibility: {
          actualMeshIdentity: "study_domain:rev-13",
          reason:
            "Snapshot was computed on mesh study_domain:rev-12, but the current 3D topology is study_domain:rev-13.",
          requiredMeshIdentity: "study_domain:rev-12",
          status: "mismatch",
        },
        primaryFieldQuantityId: "m",
      }),
    ).toEqual({
      key:
        `${fieldVectorResourceRef(
          "m",
          "hysteresis_point_005",
          "hysteresis-1",
        )}:mesh-mismatch:study_domain:rev-12:study_domain:rev-13`,
      message:
        "Snapshot was computed on mesh study_domain:rev-12, but the current 3D topology is study_domain:rev-13.",
      quantityId: "m",
      resourceKey: fieldVectorResourceRef(
        "m",
        "hysteresis_point_005",
        "hysteresis-1",
      ),
      retry,
    });
  });

  it("loads airbox field data through scoped airbox requests instead of full-domain target requests", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");

    expect(source).toContain(
      "const airboxFieldVectorEnabled =\n    airboxVectorsVisible && !airboxSettings.airboxSyntheticVectorsEnabled;",
    );
    expect(source).toContain("surfaceColorMode: null");
    expect(source).not.toContain("airboxSurfaceColorMode");
    expect(source).toContain("useViewport3DAirboxFieldVectors(");
    expect(source).not.toContain("ids.add(airboxSettings.activeQuantityId)");
  });

  it("gates FDM field demands and metadata on catalog availability", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");

    expect(source).toContain(
      "const sessionDiscretization = useSessionStatusSelector((status) =>\n    resolveSessionDiscretization(status.data),\n  );",
    );
    expect(source).not.toContain(
      'domainMeta.data?.discretization === "fem"',
    );
    const planningQuantities = source.slice(
      source.indexOf("const availableQuantityIdsForPlanning = useMemo("),
      source.indexOf("const fdmRegionMembership ="),
    );
    expect(planningQuantities).toContain("mergeViewport3DQuantityCapabilityIds(");
    expect(planningQuantities).toContain("availableFieldQuantityIds,");
    expect(planningQuantities).toContain("quantityCatalog.data,");
    expect(planningQuantities).toContain("?? EMPTY_VIEWPORT_3D_FIELD_QUANTITY_IDS");
    expect(source).toContain(
      "availableQuantityIds: availableQuantityIdsForPlanning",
    );
    const metadataBlock = source.slice(
      source.indexOf("const primaryFieldMetaEnabled ="),
      source.indexOf("const primaryMagnitudeFieldMeta ="),
    );
    expect(metadataBlock).toContain("viewport3DFieldQuantityAvailable");
  });

  it("keeps cross-section draft previews separate from the canonical clip resource path", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");

    expect(source).toContain("activeCrossSectionFramePreview");
    expect(source).toContain("crossSectionFramePreviewToClip");
    expect(source).toContain(
      "liveViewportResourcesEnabled &&\n      Boolean(renderingState?.clip?.enabled && topologyCurrent)",
    );
    expect(source).toContain("crossSectionFrameClip");
    expect(source).toContain("clipFrameRotationDegrees: 0");
  });

  it("adapts the canonical planar monitor draft into the existing 3D frame renderer input", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");
    const adapter = readFileSync(planarPreviewSourceUrl, "utf8");

    expect(source).toContain("state.planarMonitorDraft");
    expect(source).toContain("planarMonitorFramePreviewFromDraft");
    expect(adapter).toContain("operator: draft.monitor.operator");
    expect(source).toContain("planarMonitorFramePreview,");
  });

  it("uses the committed camera registry snapshot for live scene rendering", () => {
    const commandState = {
      camera: {
        position: [3, 2, 1],
        target: [0.5, 0.25, 0],
        up: [0, 0, 1],
      },
      widgets: {
        cameraOrthographicScale: 4e-6,
        cameraProjection: "perspective",
      },
    } as Pick<Viewport3DCommandState, "camera" | "widgets">;
    const registryCamera = {
      ...DEFAULT_CAMERA_REGISTRY_STATE,
      position: DEFAULT_VIEWPORT_3D_CAMERA_STATE.position,
      target: DEFAULT_VIEWPORT_3D_CAMERA_STATE.target,
      up: DEFAULT_VIEWPORT_3D_CAMERA_STATE.up,
    };

    expect(
      resolveViewport3DSceneCameraView({
        cameraRegistryCamera: registryCamera,
        commandState,
      }).cameraState,
    ).toEqual({
      position: registryCamera.position,
      target: registryCamera.target,
      up: registryCamera.up,
    });
    expect(
      resolveViewport3DSceneCameraView({
        cameraRegistryCamera: { ...registryCamera, fov_degrees: 35 },
        commandState,
      }).cameraFov,
    ).toBe(35);
    expect(
      resolveViewport3DSceneCameraView({
        cameraRegistryCamera: { ...registryCamera, fov_degrees: 180 },
        commandState,
      }).cameraFov,
    ).toBe(42);
    expect(
      resolveViewport3DSceneCameraView({
        cameraRegistryCamera: {
          ...registryCamera,
          orthographic_scale: 2.5e-6,
          projection: "orthographic",
        },
        commandState,
      }).cameraOrthographicScale,
    ).toBe(2.5e-6);
    expect(
      resolveViewport3DSceneCameraView({
        cameraRegistryCamera: {
          ...registryCamera,
          orthographic_scale: 2.5e-6,
          projection: "orthographic",
        },
        commandState,
      }).cameraState,
    ).toEqual({
      position: registryCamera.position,
      target: registryCamera.target,
      up: registryCamera.up,
    });
    expect(
      resolveViewport3DSceneCameraView({
        cameraRegistryCamera: {
          ...registryCamera,
          orthographic_scale: 2.5e-6,
          projection: "orthographic",
        },
        commandState,
      }).cameraOrthographicScale,
    ).toBe(2.5e-6);
    expect(readFileSync(sceneModelSourceUrl, "utf8")).not.toContain(
      "useViewport3DCameraRegistryStoreSync",
    );
  });

  it("routes FDM cuboid model builds through the build-engine lane without camera coupling", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");

    expect(source).toContain("const fdmInstanceModelEnabled = Boolean(");
    expect(source).toContain("const fdmInstanceModelNeedsFieldVector =");
    expect(source).toContain("const fdmInstanceModelFieldVector = fdmInstanceModelNeedsFieldVector");
    expect(source).toContain("buildViewport3DFdmCuboidJobKey");
    expect(source).toContain("useFdmCuboidBuildResult");
    expect(source).toContain("modelFieldVector: fdmInstanceModelFieldVector");
    expect(source).toContain("realizedRegionIds: fdmRealizedRegionIds");
    expect(source).toContain("membership=${fdmRegionMembershipDataRevision ?? \"none\"}");
    // A1: FDM build keys use the settled payload identity, not the pending revision.
    expect(source).toContain("const fdmRegionMembershipDataRevision =");
    expect(source).not.toContain("domainMeta.revision == null ? null : String(domainMeta.revision)");
    expect(source).toContain("const fdmRealizedRegionIds = useMemo");
    expect(source).toContain("adaptDomainPresentation({");
    expect(source).toContain("expectedFdmGridFingerprint:");
    expect(source).toContain(
      "fdmRegionMembershipBinary.data?.gridFingerprint ?? null",
    );
    expect(source).toContain(
      "resolveViewport3DFdmRealizedRegionIds(",
    );
    expect(source).toContain(
      "fdmRegionMembership.error || fdmRegionMembershipBinary.error",
    );
    expect(source).toContain("fdmBuildFieldRevision");
    expect(source).toContain(
      "fdmInstanceModel: savedSelectionActive ? null : fdmInstanceModel",
    );
    expect(source).toContain("fdmVectorSegments");
    expect(source).not.toContain("const fdmInstanceModel = useMemo<");
    expect(source).not.toContain("buildFdmCuboidInstanceModel(");
    expect(source).not.toContain("const fdmSurfaceInstanceModel");
  });

  it("keeps the single-grid Airbox vector-only build enabled without inactive-cell geometry", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");

    expect(source).toContain("const fdmAirboxVectorOnlyBuildEnabled = Boolean(");
    expect(source).toContain(
      "const fdmAirboxBuildEnabled = Boolean(\n    fdmAirboxInstanceModelEnabled ||\n    fdmAirboxVectorOnlyBuildEnabled",
    );
    expect(source).toContain("enabled: fdmAirboxBuildEnabled,");
    expect(source).toContain("const fdmAirboxBuildKey = fdmAirboxBuildEnabled");
  });

  it("keeps the shared FDM model build key independent of target render settings", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");
    const enablement = source.slice(
      source.indexOf("const fdmInstanceModelEnabled ="),
      source.indexOf("const fdmInstanceModelNeedsFieldVector ="),
    );
    const buildIdentity = source.slice(
      source.indexOf("const fdmBuildFieldRevision ="),
      source.indexOf("const fdmBuildGroupKey ="),
    );

    expect(buildIdentity).not.toContain("renderingState?.revision");
    expect(buildIdentity).not.toContain("fdmBuildTargetRevision");
    expect(buildIdentity).not.toContain("fdmPointsVisible");
    expect(buildIdentity).not.toContain("fdmVectorsVisible");
    expect(buildIdentity).not.toContain("vectorBudget");
    expect(buildIdentity).not.toContain("activeQuantityId");
    expect(buildIdentity).toContain("fdmInstanceModelNeedsFieldVector");
    expect(buildIdentity).toContain("fdmVoxelTopography");
    expect(enablement).toContain("fdmMembershipCurrent");
    expect(enablement).toContain("fdmTargetDefinitionsResult.status");
    expect(enablement).not.toContain("fdmTargetSettings");
    expect(enablement).not.toContain("resolveFdmCuboidPassPlan");
  });

  it("derives magnetic FDM topology independently of live conductor field refreshes", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");
    const start = source.indexOf("const fdmMagneticTargetViews = useMemo(");
    const end = source.indexOf("const fdmTargetViewsResult = useMemo(", start);
    expect(start).toBeGreaterThan(0);
    expect(end).toBeGreaterThan(start);
    const magneticBuild = source.slice(start, end);
    expect(magneticBuild).toContain("buildViewport3DFdmTargetViews");
    expect(magneticBuild).not.toMatch(/fdmConductorBuild|targetQuantityFieldVectors/);
  });

  it("passes the FDM target Surface scope and lift settings to the vector builder", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");
    const targetBlock = source.slice(
      source.indexOf("const fdmTargetRenderState ="),
      source.indexOf("const fdmMultilayerVoxelFillRatio"),
    );
    expect(targetBlock).toContain("geometryScope: settings.geometryScope");
    expect(targetBlock).toMatch(/surfaceOffsetEnabled:\s*settings.vectorSurfaceOffsetEnabled/);
    expect(targetBlock).toMatch(/surfaceOffsetScale:\s*settings.vectorSurfaceOffsetScale/);

    const airboxBuildBlock = source.slice(
      source.indexOf("const fdmAirboxBuildState ="),
      source.indexOf("const fdmAirboxInstanceModel", source.indexOf("const fdmAirboxBuildState =")),
    );
    expect(airboxBuildBlock).toContain(
      "vectorSurfaceOffsetEnabled:\n      fdmSingleGridAirboxSettings?.vectorSurfaceOffsetEnabled ?? false",
    );
    expect(airboxBuildBlock).toContain(
      "vectorSurfaceOffsetScale:\n      fdmSingleGridAirboxSettings?.vectorSurfaceOffsetScale ?? 0",
    );
  });

  it("builds FDM scalar colors from the FDM target palette, not the FEM/global palette", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");
    const fdmColorBlock = source.slice(
      source.indexOf("const fdmTargetViews:"),
      source.indexOf("const chunkedScalarColors = useViewport3DChunkedScalarColors"),
    );

    expect(fdmColorBlock).toContain("settings.scalarColorPalette");
    expect(fdmColorBlock).not.toContain("fdmSurfaceColorMode,\n      scalarColorPalette,");
  });

  it("builds a separate FDM vector color buffer for vector-only colorbars", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");
    const fdmVectorColorBlock = source.slice(
      source.indexOf("const fdmTargetViews:"),
      source.indexOf("const chunkedScalarColors = useViewport3DChunkedScalarColors"),
    );

    expect(fdmVectorColorBlock).toContain("settings.visible && settings.vectorsVisible");
    expect(fdmVectorColorBlock).toContain("settings.vectorColorMode");
    expect(fdmVectorColorBlock).toContain("settings.scalarColorPalette");
    expect(source).toContain("fdmVectorColors,");
  });

  it("binds FMVP v2 FDM rendering to trusted response domain identity", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");

    expect(source).toContain(
      "resolveTrustedViewport3DResponseDomainGenerationId(",
    );
    expect(source).toContain("fieldVector.responseMetadata");
    expect(source).toContain(
      "targetQuantityFieldVectors.responseMetadataByRequestId",
    );
    expect(source).toContain("responseDomainGenerationId:");
  });

  it("uses the field buffer adopted by a visible FDM render pass for frame ACK identity", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");
    const adoptionStart = source.indexOf("const adoptedFdmFieldBuffer =");
    const debugSourceStart = source.indexOf(
      "const visualizationDebugSource =",
      adoptionStart,
    );
    const adoptionSource = source.slice(adoptionStart, debugSourceStart);
    const identitySource = source.slice(
      debugSourceStart,
      source.indexOf("fullFieldVector:", debugSourceStart),
    );

    expect(adoptionSource).toContain("view.settings.visible");
    expect(adoptionSource).toContain("view.fieldBuffer !== null");
    expect(adoptionSource).toContain(
      "view.surfaceColors !== null || view.vectorSegments !== null",
    );
    expect(adoptionSource).toContain("?.fieldBuffer ?? fdmAirboxFieldBuffer");
    expect(identitySource).toContain(
      "fullFieldBufferIdentity: !savedSelectionActive && adoptedFdmFieldBuffer",
    );
    expect(identitySource).toContain("bufferId: adoptedFdmFieldBuffer.bufferId");
    expect(identitySource).not.toContain(
      "fullFieldBufferIdentity: fdmAirboxFieldBuffer",
    );
  });

  it("exposes revision quad and threads tracker to field collections in scene model (LR-14)", () => {
    const source = readFileSync(sceneModelSourceUrl, "utf8");

    expect(source).toContain("requestedRevision: reportedFieldRequestedRevision");
    expect(source).toContain("receivedRevision: reportedFieldReceivedRevision");
    expect(source).toContain("preparedRevision: reportedFieldPreparedRevision");
    expect(source).toContain("displayedRevision: reportedFieldDisplayedRevision");
    expect(source).toContain("const reportedFieldResource = scopedFdmFieldResource ?? fieldVector");
    expect(source).toContain("selectedTargetId: selectedVisualizationTargetId, tracker");
  });
});

describe("primitive geometry without a compatible field", () => {
  function resolve(patch: Partial<typeof DEFAULT_OBJECT_VISUALIZATION> = {}) {
    const controller = new ObjectVisualizationController();
    const target = { kind: "object" as const, id: "object:antenna" };
    controller.patchTarget(target, {
      activeQuantityId: "m", surfaceColorSource: "orientation",
      shaderVisible: true, primitiveVisible: false, vectorsVisible: true,
      ...patch,
    });
    const snapshot = controller.getSnapshot();
    const result = resolveViewport3DPrimitiveVisualizationSettings({
      target, snapshot,
      objectContext: { object: { id: "antenna", role: "antenna" }, quantityCatalog: null },
    });
    expect(controller.getSnapshot()).toBe(snapshot);
    return result;
  }

  it("keeps the requested geometry while refusing unavailable magnetic surface and vectors", () => {
    expect(resolve()).toMatchObject({
      activeQuantityId: "", primitiveVisible: true,
      shaderVisible: false, vectorsVisible: false, visible: true,
    });
  });

  it("respects explicitly hidden objects and disabled surface requests", () => {
    expect(resolve({ visible: false })).toMatchObject({
      visible: false, primitiveVisible: false, shaderVisible: false, vectorsVisible: false,
    });
    expect(resolve({ shaderVisible: false, wireframeVisible: true })).toMatchObject({
      primitiveVisible: false, shaderVisible: false, wireframeVisible: true,
    });
  });

  it("retains explicit primitive visibility independently of surface shading", () => {
    expect(resolve({ primitiveVisible: true, shaderVisible: false })).toMatchObject({
      primitiveVisible: true, shaderVisible: false, vectorsVisible: false,
    });
  });
});

describe("FDM region membership reconciliation after grid.build-fdm", () => {
  const builtDomainMeta = {
    bounds: { min: [0, 0, 0], max: [100e-9, 100e-9, 20e-9] },
    coordinate_system: "cartesian",
    counts: { cells: 3125, nodes: 0 },
    dimension: 3,
    discretization: "fdm",
    domain_id: "fdm-domain",
    generation_id: "gen-25x25x5",
    grid: {
      origin: [0, 0, 0],
      shape: [25, 25, 5],
      spacing: [4e-9, 4e-9, 4e-9],
    },
    units: { length: "m" },
  };

  it("triggers a membership refetch when domainMeta materializes while membership is stuck at pre-build null", () => {
    const key = resolveViewport3DFdmMembershipRefreshKey({
      domainMeta: builtDomainMeta as never,
      fdmLaneActive: true,
      liveViewportResourcesEnabled: true,
      membership: null,
      membershipStatus: "ready",
    });
    expect(key).toContain("missing:gen-25x25x5:25x25x5");

    // Does not double-trigger while already loading or when FEM lane is active
    expect(
      resolveViewport3DFdmMembershipRefreshKey({
        domainMeta: builtDomainMeta as never,
        fdmLaneActive: true,
        liveViewportResourcesEnabled: true,
        membership: null,
        membershipStatus: "loading",
      }),
    ).toBeNull();
    expect(
      resolveViewport3DFdmMembershipRefreshKey({
        domainMeta: builtDomainMeta as never,
        fdmLaneActive: false,
        liveViewportResourcesEnabled: true,
        membership: null,
        membershipStatus: "ready",
      }),
    ).toBeNull();
  });

  it("triggers a membership and binary refetch when domainMeta advances to a newer grid generation", () => {
    const staleMembership = {
      binary_path: "mesh/fdm_region_membership.fmrm",
      cell_count: 1000,
      cell_m: [10e-9, 10e-9, 10e-9],
      counts: [10, 10, 10],
      domain_generation_id: "gen-old",
      encoding: "fmrm.v2",
      freshness: "current",
      grid_fingerprint: "fp-old",
      mesh_revision: 1,
      object_ids: ["new-box-1"],
      origin_m: [0, 0, 0],
      region_legend: [],
      region_membership_revision: 0,
      schema_version: "fdm_region_membership.v2",
    };
    const currentMembership = {
      ...staleMembership,
      cell_count: 3125,
      counts: [25, 25, 5],
      domain_generation_id: "gen-25x25x5",
      grid_fingerprint: "fp-new",
    };

    expect(
      resolveViewport3DFdmMembershipRefreshKey({
        domainMeta: builtDomainMeta as never,
        fdmLaneActive: true,
        liveViewportResourcesEnabled: true,
        membership: staleMembership as never,
        membershipStatus: "ready",
      }),
    ).toContain("stale:gen-25x25x5:25x25x5");

    expect(
      resolveViewport3DFdmMembershipRefreshKey({
        domainMeta: builtDomainMeta as never,
        fdmLaneActive: true,
        liveViewportResourcesEnabled: true,
        membership: currentMembership as never,
        membershipStatus: "ready",
      }),
    ).toBeNull();

    expect(
      resolveViewport3DFdmMembershipBinaryRefreshKey({
        binary: { cellCount: 1000, gridFingerprint: "fp-old" } as never,
        binaryStatus: "ready",
        fdmLaneActive: true,
        liveViewportResourcesEnabled: true,
        membership: currentMembership as never,
      }),
    ).toBe("gen-25x25x5:fp-new:3125");

    expect(
      resolveViewport3DFdmMembershipBinaryRefreshKey({
        binary: { cellCount: 3125, gridFingerprint: "fp-new" } as never,
        binaryStatus: "ready",
        fdmLaneActive: true,
        liveViewportResourcesEnabled: true,
        membership: currentMembership as never,
      }),
    ).toBeNull();
  });

  it("preserves requested vectorsVisible on primitive objects with committed authored magnetization before solver fields exist", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "object:disk", kind: "object" as const, label: "Disk" };
    controller.patchTarget(target, { vectorsVisible: true, visible: true });
    const snapshot = controller.getSnapshot();
    const input = {
      objectContext: {
        object: {
          id: "disk",
          magnetization_ref: "mag:disk",
          physics_stack: [],
          role: "magnet",
        },
        quantityCatalog: null,
      },
      snapshot,
      target,
    };

    expect(
      resolveViewport3DPrimitiveVisualizationSettings(input).vectorsVisible,
    ).toBe(false);
    expect(
      resolveViewport3DPrimitiveVisualizationSettings(input, {
        authoredMagnetizationAvailable: true,
      }).vectorsVisible,
    ).toBe(true);
  });

  it("preserves requested vectorsVisible for uncommitted brand-new objects when a live texture preview is active and wires texture draft bridge subscription", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "object:brand-new-film", kind: "object" as const, label: "New film" };
    controller.patchTarget(target, { vectorsVisible: true, visible: true });
    const snapshot = controller.getSnapshot();
    const input = {
      objectContext: {
        object: {
          id: "brand-new-film",
          physics_stack: [],
          role: "magnet",
        },
        quantityCatalog: null,
      },
      snapshot,
      target,
    };

    const resolved = resolveViewport3DPrimitiveVisualizationSettings(input, {
      authoredMagnetizationAvailable: true,
    });
    expect(resolved.activeQuantityId).toBe("");
    expect(resolved.vectorsVisible).toBe(true);

    const source = readFileSync(sceneModelSourceUrl, "utf8");
    expect(source).toContain("subscribeTextureDraftBridge");
    expect(source).toContain("getActiveLiveTextureSurfaceKey");
    expect(source).toContain(
      "textureTransformModel.hasAuthoredMagnetization(object.objectId) ||",
    );
    expect(source).toContain("activeLiveTextureObjectId === object.objectId");
  });

  it("prevents stale backend fdm_native_layer overrides from shadowing explicit object:<id> edits while preserving local native-layer edits", () => {
    const visualization = new ObjectVisualizationController();
    const domain = {
      ...nativeLayerFieldDomainFixture(),
      layerId: "layer:TopLayer",
      magnetName: "TopLayer",
      objectId: "toplayer-mwtopvuc",
    };
    const layerTarget = targetForFdmNativeLayer(domain.layerId, domain.magnetName);
    const visualizationState = {
      overrides: [
        {
          scope: "fdm_native_layer",
          scope_id: layerTarget.id,
          display: {
            bounds: { visible: true },
            vectors: { visible: false },
          },
        },
        {
          scope: "object",
          scope_id: "toplayer-mwtopvuc",
          display: {
            vectors: { visible: true },
          },
        },
      ],
    } as never;

    // Explicit backend object:<id> override wins over stale backend fdm_native_layer vectors:false,
    // while unrelated fdm_native_layer overrides (boundsVisible: true) are preserved.
    const resolvedFromBackend = resolveViewport3DFdmNativeLayerSettings({
      activeMaskReady: true,
      domain,
      globalObjectBaseSettings: resolveGlobalObjectVisualizationSettings(null),
      objectContext: undefined,
      snapshot: visualization.getSnapshot(),
      target: layerTarget,
      visualizationState,
    });
    expect(resolvedFromBackend.vectorsVisible).toBe(true);
    expect(resolvedFromBackend.boundsVisible).toBe(true);

    // Explicit local native-layer override still wins when the user directly edits the native layer.
    visualization.patchTarget(layerTarget, { vectorsVisible: false });
    const resolvedWithLocalLayerEdit = resolveViewport3DFdmNativeLayerSettings({
      activeMaskReady: true,
      domain,
      globalObjectBaseSettings: resolveGlobalObjectVisualizationSettings(null),
      objectContext: undefined,
      snapshot: visualization.getSnapshot(),
      target: layerTarget,
      visualizationState,
    });
    expect(resolvedWithLocalLayerEdit.vectorsVisible).toBe(false);
  });

  it("gates mechanical displacement warp carrier against current domain generation, topology, and availability", () => {
    const meshHashV1 = "sha256:" + "1".repeat(64);
    const meshHashV2 = "sha256:" + "2".repeat(64);
    const femTopologyV1 = {
      meshGenerationId: "gen-1",
      meshRevision: 1,
      meshTopologyHash: meshHashV1,
      nodeCount: 6,
    };
    const femTopologyV2 = {
      meshGenerationId: "gen-2",
      meshRevision: 2,
      meshTopologyHash: meshHashV2,
      nodeCount: 6,
    };
    const femDisplacementV1: DecodedFieldVector = {
      domainGenerationId: "gen-1",
      dtype: "float64",
      formatVersion: 5,
      grid: [2, 1, 1],
      indexing: "explicit_node_indices",
      meshTopologyHash: meshHashV1,
      meshTopologyRevision: "1",
      nComp: 3,
      nodeIndices: new Uint32Array([0, 3]),
      pointCount: 2,
      quantityId: "u",
      scopeKind: "mechanical_domain",
      valueCount: 6,
      values: new Float64Array([1e-9, 0, 0, 0, 2e-9, 0]),
    };

    // Compatible FEM mechanical submesh displacement passes
    expect(
      resolveViewport3DMechanicalDisplacementField({
        discretization: "fem",
        enabled: true,
        fdmDomain: null,
        femTopology: femTopologyV1,
        fieldVector: femDisplacementV1,
        status: "ready",
      }),
    ).toBe(femDisplacementV1);

    // Post-remesh generation / topology mismatch is suppressed even if cached buffer is retained
    expect(
      resolveViewport3DMechanicalDisplacementField({
        discretization: "fem",
        enabled: true,
        fdmDomain: null,
        femTopology: femTopologyV2,
        fieldVector: femDisplacementV1,
        status: "ready",
      }),
    ).toBeNull();

    // Same generation but different topology hash or out-of-range node indices is suppressed
    expect(
      resolveViewport3DMechanicalDisplacementField({
        discretization: "fem",
        enabled: true,
        fdmDomain: null,
        femTopology: { ...femTopologyV1, meshTopologyHash: meshHashV2 },
        fieldVector: femDisplacementV1,
        status: "ready",
      }),
    ).toBeNull();
    expect(
      resolveViewport3DMechanicalDisplacementField({
        discretization: "fem",
        enabled: true,
        fdmDomain: null,
        femTopology: { ...femTopologyV1, nodeCount: 3 },
        fieldVector: femDisplacementV1,
        status: "ready",
      }),
    ).toBeNull();

    // Mid-remesh (femTopology unavailable), disabled ("u" unavailable), or non-ready/error states are suppressed
    expect(
      resolveViewport3DMechanicalDisplacementField({
        discretization: "fem",
        enabled: true,
        fdmDomain: null,
        femTopology: null,
        fieldVector: femDisplacementV1,
        status: "ready",
      }),
    ).toBeNull();
    expect(
      resolveViewport3DMechanicalDisplacementField({
        discretization: "fem",
        enabled: false,
        fdmDomain: null,
        femTopology: femTopologyV1,
        fieldVector: femDisplacementV1,
        status: "ready",
      }),
    ).toBeNull();
    expect(
      resolveViewport3DMechanicalDisplacementField({
        discretization: "fem",
        enabled: true,
        fdmDomain: null,
        femTopology: femTopologyV1,
        fieldVector: femDisplacementV1,
        status: "error",
      }),
    ).toBeNull();

    // FDM displacement passes when grid + generation match and is suppressed after re-gridding
    const fdmDomainV1 = {
      discretization: "fdm" as const,
      domainGenerationId: "fdm-gen-1",
      gridShape: [2, 1, 1] as const,
      meshTopologyHash: meshHashV1,
      meshTopologyRevision: null,
      pointCount: 2,
    };
    const fdmDisplacementV1: DecodedFieldVector = {
      domainGenerationId: "fdm-gen-1",
      dtype: "float64",
      formatVersion: 5,
      grid: [2, 1, 1],
      indexing: "legacy_count_only",
      meshTopologyHash: null,
      meshTopologyRevision: null,
      nComp: 3,
      pointCount: 2,
      quantityId: "u",
      scopeKind: "mechanical_domain",
      valueCount: 6,
      values: new Float64Array([1e-9, 0, 0, -1e-9, 0, 0]),
    };
    expect(
      resolveViewport3DMechanicalDisplacementField({
        discretization: "fdm",
        enabled: true,
        fdmDomain: fdmDomainV1,
        femTopology: null,
        fieldVector: fdmDisplacementV1,
        status: "ready",
      }),
    ).toBe(fdmDisplacementV1);
    expect(
      resolveViewport3DMechanicalDisplacementField({
        discretization: "fdm",
        enabled: true,
        fdmDomain: { ...fdmDomainV1, domainGenerationId: "fdm-gen-2" },
        femTopology: null,
        fieldVector: fdmDisplacementV1,
        status: "ready",
      }),
    ).toBeNull();

    // Scene model wires mechanical warp without retaining cached payloads on not-applicable responses
    const source = readFileSync(sceneModelSourceUrl, "utf8");
    expect(source).toContain("retainCachedOnNotApplicable: false");
    expect(source).toContain("resolveViewport3DMechanicalDisplacementField({");
  });
});
