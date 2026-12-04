import { describe, expect, it, vi } from "vitest";

import type {
  FieldAvailabilityResource,
  FieldCatalogResource,
  MeshSharedDomainManifestResource,
  QuantityCatalogResource,
  VisualizationStateResource,
} from "@/kernel/api/apiTypes";
import { DATA_FIELD_VECTOR_PATH } from "@/kernel/api/apiPaths";
import type { VisualizationDebugSnapshot } from "@/kernel/visualization/visualizationDebugTypes";
import {
  DEFAULT_AIRBOX_VISUALIZATION,
  DEFAULT_FDM_UNIVERSE_OUTSIDE_SUPPORT_VISUALIZATION,
  DEFAULT_OBJECT_VISUALIZATION,
  ObjectVisualizationController,
  resolveEffectiveVisualizationSettings,
  resolveTargetVisualization,
} from "@/kernel/visualization/ObjectVisualizationController";

import {
  buildAirboxVectorDiagnostic,
  canonicalVisualizationStateForBaseline,
  queuePartVectorVisibilityPatch,
  queueTargetVectorVisibilityPatch,
  buildAirboxVisibilityDiagnostic,
  buildVisualizationPanelSections,
  colorPickerInputValue,
  displayPassTogglePatch,
  fieldMetaScopeQueryForVisualizationTarget,
  formatScalarColorbarValueWithUnit,
  formatScalarColorbarValueWithDisplayUnit,
  geometryScopeDisplayPatch,
  geometryScopeVectorBudgetPatch,
  groupVisualizationQuantityItems,
  isElasticOnlySceneDocument,
  quantitySourcePatch,
  resolveDefaultObjectVisualizationQuantityId,
  resolveObjectVisualizationMaterialScope,
  resolveObjectVisualizationPanelTarget,
  resolveAirboxFieldCarrierIdentity,
  resolveSelectedTargetVectorMeshPartRows,
  resolveSelectedTargetVectorMeshParts,
  visualizationVectorSurfaceActionTargetLabel,
  resolveObjectVisualizationPanelSelectionTarget,
  resolveSurfaceColorSourceItems,
  resolveVisualizationDisplayMode,
  resolveObjectVisualizationPanelTopologyFreshness,
  resolveObjectChildRegionVisualizationTargets,
  resolveChildRegionOverrideTargetIds,
  removeOwnerChildRegionVisualizationOverrides,
  resolveRegionVisualizationCarrier,
  scalarColorPalettePatch,
  resolveVisualizationVectorBudgetRange,
  resolveVisualizationVectorSceneCap,
  visualizationOverridesForTargetReset,
  restoreVisualizationAppliedBaseline,
  resolveVisualizationVectorAccounting,
  resolveVisualizationVectorEffectiveBudget,
  resolveVisualizationVectorBudgetValues,
  resolveVisualizationTargetMutationStatus,
  resolvePendingVisualizationFields,
  resolveVisualizationPanelIdentityKey,
  resolvePendingVisualizationFieldKeys,
  resolveVisualizationVectorScopeForTarget,
  shouldShowPrimitiveDisplayToggle,
  shouldLoadObjectVisualizationFieldCatalog,
  shouldShowSurfaceFieldColorbar,
  shouldShowVectorFieldColorbar,
  surfaceFieldProjectionModePatch,
  SURFACE_COLOR_SOURCE_ITEMS,
  SURFACE_FIELD_PROJECTION_ITEMS,
  surfaceColorSourceFieldMetaComponent,
  vectorColorModeFieldMetaComponent,
  surfaceSolidColorPatch,
  renderModeDisplayPatch,
  regionVisualizationCarrierSupportsFieldMeta,
  regionVisualizationFieldWarning,
  VISUALIZATION_COLOR_MODE_ITEMS,
  visualizationOverrideStateLabel,
  visualizationQuantityItems,
  visualizationQuantitySelectionState,
  resolveSceneObjectAuthoredMagnetizationAvailable,
  resolveSceneRegionAuthoredMagnetizationAvailable,
  fieldCatalogQuantityAvailable,
  fieldAvailabilityQueryForVisualizationTarget,
  visualizationResetActionLabel,
  fdmGridCellCount,
  fdmVisualizationResourceNotice,
  isVisualizationBaselineReady,
  isFdmVisualizationTarget,
  resolveObjectVisualizationLane,
  resolveObjectVisualizationResourceGates,
  resolveObjectVisualizationTargetForLane,
  resolveObjectVisualizationDataState,
  targetFieldCarrierDescriptorFromDebugSnapshots,
  resolveTargetFieldAvailabilityMap,
} from "./ObjectVisualizationPanelModel";
import {
  resolveVisualizationVectorCapacityDescriptor,
  type VisualizationVectorCapacitySource,
} from "@/kernel/visualization/visualizationVectorCapacity";
import { resolveVisualizationTargetFromSelection } from "@/kernel/visualization/ObjectVisualizationController";
import { OBJECT_VISUALIZATION_TARGET_KINDS } from "./ObjectVisualizationHelpers";

type MeshPart = NonNullable<MeshSharedDomainManifestResource["mesh_parts"]>[number];

describe("ObjectVisualizationPanelModel", () => {
  it("resolves one explicit Airbox field carrier identity per backend lane", () => {
    expect(
      resolveAirboxFieldCarrierIdentity({ lane: "fdm", airboxPartIds: [] }),
    ).toEqual({ scopeId: "airbox", scopeKind: "airbox" });
    expect(
      resolveAirboxFieldCarrierIdentity({
        lane: "fem",
        airboxPartIds: ["airbox-shell", "part:__air__"],
      }),
    ).toEqual({ scopeId: "part:__air__", scopeKind: "airbox" });
    expect(
      resolveAirboxFieldCarrierIdentity({
        lane: "fem",
        airboxPartIds: ["airbox-only"],
      }),
    ).toEqual({ scopeId: "airbox-only", scopeKind: "airbox" });
    expect(
      resolveAirboxFieldCarrierIdentity({
        lane: "fem",
        airboxPartIds: ["airbox-a", "airbox-b"],
      }),
    ).toBeNull();
    expect(
      resolveAirboxFieldCarrierIdentity({ lane: "unresolved", airboxPartIds: [] }),
    ).toBeNull();
  });

  it("maps each visualization target to the backend availability scope", () => {
    expect(
      fieldAvailabilityQueryForVisualizationTarget({
        id: "object:film",
        kind: "object",
      }),
    ).toEqual({
      owner_object_id: null,
      scope_id: "film",
      scope_kind: "object",
      target_id: "object:film",
    });
    expect(
      fieldAvailabilityQueryForVisualizationTarget({
        id: "region:film:core%3Ainner",
        kind: "region",
      }),
    ).toEqual({
      owner_object_id: "film",
      scope_id: "core:inner",
      scope_kind: "region",
      target_id: "region:film:core%3Ainner",
    });
    expect(
      fieldAvailabilityQueryForVisualizationTarget({
        id: "fdm-native-layer:layer%3Abottom",
        kind: "fdm-native-layer",
      }),
    ).toEqual({
      owner_object_id: null,
      scope_id: "layer:bottom",
      scope_kind: "layer",
      target_id: "fdm-native-layer:layer%3Abottom",
    });
    expect(
      fieldAvailabilityQueryForVisualizationTarget({
        id: "fdm-universe-outside-support",
        kind: "fdm-domain",
      }),
    ).toEqual({
      owner_object_id: null,
      scope_id: null,
      scope_kind: "full",
      target_id: "fdm-universe-outside-support",
    });
    expect(
      fieldAvailabilityQueryForVisualizationTarget(
        { id: "airbox", kind: "airbox" },
        { scopeId: "airbox", scopeKind: "airbox" },
      ),
    ).toEqual({
      owner_object_id: null,
      scope_id: "airbox",
      scope_kind: "airbox",
      target_id: "airbox",
    });
  });

  it("marks target-unavailable quantities disabled while keeping pending quantities selectable", () => {
    const fieldCatalog: FieldCatalogResource = {
      domain_generation_id: "generation-7",
      quantities: [
        {
          available: true,
          components: 3,
          domain: "full_domain",
          domain_generation_id: "generation-7",
          field_revision: 42,
          kind: "vector_field",
          label: "Demagnetizing field",
          location: "cell",
          materialized_at_unix_ms: 1,
          materialization_wall_time_ns: 0,
          quantity_id: "H_demag",
          source_revision: 42,
          source_step: 12,
          spatial: true,
          stale_by_steps: 0,
          state: "complete",
          ui_exposed: true,
          unit: "A/m",
        },
        {
          available: true,
          components: 3,
          domain: "full_domain",
          domain_generation_id: "generation-7",
          field_revision: 0,
          kind: "vector_field",
          label: "Exchange field",
          location: "cell",
          materialized_at_unix_ms: 0,
          materialization_wall_time_ns: 0,
          materialization_reason_code: "field_not_materialized",
          quantity_id: "H_exch",
          source_revision: 0,
          source_step: 0,
          spatial: true,
          stale_by_steps: 0,
          state: "error",
          ui_exposed: true,
          unit: "A/m",
        },
      ],
      revision: 42,
    };
    const target = { id: "airbox", kind: "airbox" as const };
    const availability = resolveTargetFieldAvailabilityMap({
      fieldCatalog,
      quantityIds: ["H_demag", "H_exch"],
      target,
    });

    const items = visualizationQuantityItems(
      "H_demag",
      "airbox",
      fieldCatalog,
      null,
      availability,
    );

    expect(items.find((item) => item.value === "H_exch")).toMatchObject({
      disabled: true,
    });
    expect(
      availability.get("H_demag")?.state,
    ).toBe("supported");
  });

  it("does not call a globally ready catalog Live without adopted target payload", () => {
    const fieldCatalog: FieldCatalogResource = {
      domain_generation_id: "generation-7",
      quantities: [
        {
          available: true,
          components: 3,
          domain: "full_domain",
          domain_generation_id: "generation-7",
          field_revision: 42,
          kind: "vector_field",
          label: "Demagnetizing field",
          location: "cell",
          materialization_wall_time_ns: 0,
          materialized_at_unix_ms: 1,
          quantity_id: "H_demag",
          source_revision: 42,
          source_step: 12,
          spatial: true,
          stale_by_steps: 0,
          state: "complete",
          ui_exposed: true,
          unit: "A/m",
        },
      ],
      revision: 42,
    };

    expect(
      resolveObjectVisualizationDataState({
        carrier: null,
        fieldCatalog,
        fieldCatalogStatus: "ready",
        quantityId: "H_demag",
        requiresFieldData: true,
        target: { id: "airbox", kind: "airbox" },
      }),
    ).toBe("Supported");
  });

  it("uses target availability as the canonical active-quantity state", () => {
    const fieldCatalog: FieldCatalogResource = {
      domain_generation_id: "generation-7",
      quantities: [
        {
          available: true,
          components: 3,
          domain: "full_domain",
          domain_generation_id: "generation-7",
          field_revision: 42,
          kind: "vector_field",
          label: "Demagnetizing field",
          location: "cell",
          materialization_wall_time_ns: 0,
          materialized_at_unix_ms: 1,
          quantity_id: "H_demag",
          source_revision: 42,
          source_step: 12,
          spatial: true,
          stale_by_steps: 0,
          state: "complete",
          ui_exposed: true,
          unit: "A/m",
        },
      ],
      revision: 42,
    };
    const availability: FieldAvailabilityResource = {
      carrier_id: null,
      generation: "generation-7",
      materialized: false,
      pending: true,
      quantity_id: "H_demag",
      reason_code: "field_materialization_pending",
      revision: 42,
      scope_id: null,
      scope_kind: "full",
      state: "materializing",
      supported: true,
      target_id: "fdm-universe-outside-support",
    };

    expect(
      resolveObjectVisualizationDataState({
        backendAvailability: availability,
        backendAvailabilityStatus: "ready",
        carrier: null,
        fieldCatalog,
        fieldCatalogStatus: "ready",
        quantityId: "H_demag",
        requiresFieldData: true,
        target: {
          id: "fdm-universe-outside-support",
          kind: "fdm-domain",
        },
      }),
    ).toBe("Materializing");
  });

  it("reports backend-ready data as ready while the catalog is not requested", () => {
    const availability: FieldAvailabilityResource = {
      carrier_id: "carrier:object",
      generation: "generation-7",
      materialized: true,
      pending: false,
      quantity_id: "m",
      reason_code: null,
      revision: 1,
      scope_id: "body",
      scope_kind: "object",
      state: "ready",
      supported: true,
      target_id: "object:body",
    };
    const input = {
      backendAvailability: availability,
      backendAvailabilityStatus: "ready",
      carrier: null,
      fieldCatalog: null,
      fieldCatalogStatus: "idle",
      quantityId: "m",
      requiresFieldData: true,
      target: { id: "object:body", kind: "object" as const, objectId: "body" },
    };

    expect(
      resolveObjectVisualizationDataState({ ...input, fieldCatalogRequested: false }),
    ).toBe("Ready");
    expect(resolveObjectVisualizationDataState(input)).toBe("Loading");
  });

  it("keeps a target last-good payload stale while backend rematerializes", () => {
    const availability: FieldAvailabilityResource = {
      carrier_id: "carrier:airbox",
      generation: "generation-7",
      materialized: true,
      pending: true,
      quantity_id: "H_demag",
      reason_code: "field_materialization_pending",
      revision: 42,
      scope_id: null,
      scope_kind: "airbox",
      state: "materializing",
      supported: true,
      target_id: "airbox",
    };

    expect(
      resolveObjectVisualizationDataState({
        backendAvailability: availability,
        backendAvailabilityStatus: "ready",
        carrier: {
          adopted: false,
          carrierId: "carrier:airbox",
          fieldRevision: 42,
          generationId: "generation-7",
          payloadPointCount: 4,
          payloadState: "ready",
          quantityId: "H_demag",
          scopeId: null,
          scopeKind: "airbox",
        },
        fieldCatalog: null,
        fieldCatalogStatus: "idle",
        quantityId: "H_demag",
        requiresFieldData: true,
        target: { id: "airbox", kind: "airbox" },
      }),
    ).toBe("Stale");
  });

  it("converts an adopted viewport snapshot into target carrier proof", () => {
    const snapshot = {
      capturedAtMs: 10,
      carriers: [
        {
          carrierId: "carrier:airbox",
          payload: {
            component: "full",
            formatVersion: 3,
            grid: [2, 2, 1],
            indexing: "sampled_node_indices",
            nComp: 3,
            nodeIndexCount: 4,
            pointCount: 4,
            quantityId: "H_demag",
            scopeId: "airbox",
            scopeKind: "airbox",
            valueCount: 12,
          },
          render: {
            adoption: {
              surface: {
                adoptedAtMs: 10,
                adoptedFieldBufferId: "field-buffer",
                adoptedResourceKey: "field-key",
                adoptedScalarBufferKey: "scalar-key",
                adoptionSequence: 1,
              },
              vector: {
                adoptedAtMs: 10,
                adoptedFieldBufferId: "field-buffer",
                adoptedResourceKey: "field-key",
                adoptedVectorBuildKey: "vector-key",
                adoptedVectorItemCount: 4,
                adoptionSequence: 1,
              },
            },
            fieldBufferState: "ready",
            requestedFieldBufferId: "field-buffer",
            vectors: { buildKey: "vector-key", segmentCount: 4 },
          },
          request: { resourceKey: "field-key" },
          revisions: {
            domainGenerationId: "generation-7",
            fieldBufferRevision: "buffer-42",
            fieldRevision: "42",
          },
        },
      ],
      target: { id: "airbox", kind: "airbox" },
    } as unknown as VisualizationDebugSnapshot;

    expect(
      targetFieldCarrierDescriptorFromDebugSnapshots({
        pass: "vector",
        quantityId: "H_demag",
        snapshots: [snapshot],
        target: { id: "airbox", kind: "airbox" },
      }),
    ).toMatchObject({
      adopted: true,
      carrierId: "carrier:airbox",
      fieldRevision: "42",
      generationId: "generation-7",
      payloadPointCount: 4,
      payloadState: "ready",
      quantityId: "H_demag",
    });
  });

  it("uses target capacity for FDM accounting and exposes requested/effective budgets", () => {
    const source: VisualizationVectorCapacitySource = {
      activeCellCount: 1_600,
      carrierId: "fdm:grid-7",
      domainGenerationId: "generation-7",
      gridFingerprint: "grid-7",
      inactiveCellCount: 198_080,
      kind: "fdm",
      realizedRegionIds: null,
      revision: "mesh-3:membership-4",
      shape: [199_680, 1, 1],
    };
    const capacity = resolveVisualizationVectorCapacityDescriptor({
      geometryScope: "full",
      source,
      target: { id: "airbox", kind: "airbox" },
    });

    expect(capacity).toMatchObject({
      anchorKind: "cell",
      fullCount: 198_080,
      targetId: "airbox",
    });
    expect(
      resolveVisualizationVectorEffectiveBudget({
        availableAnchorCount: capacity?.fullCount ?? null,
        requestedBudget: 50_000,
        sceneCap: 1_200,
      }),
    ).toBe(1_200);
  });

  it("keeps requested, normalized, and effective vector budgets explicit", () => {
    const range = {
      availableAnchorCount: 50_000,
      availableNodeCount: 50_000,
      exact: true,
      max: 2_048,
      min: 0,
      step: 1,
    } as const;

    expect(
      resolveVisualizationVectorBudgetValues({
        range,
        requestedBudget: 50_000,
      }),
    ).toEqual({
      effective: 2_048,
      max: 2_048,
      normalizedRequested: 2_048,
      policyCap: 2_048,
      requested: 50_000,
    });
  });

  it("uses the session sampling policy as the Inspector scene cap", () => {
    expect(
      resolveVisualizationVectorSceneCap({
        sampling: { max_glyphs: 384 },
      } as VisualizationStateResource),
    ).toBe(384);
    expect(
      resolveVisualizationVectorBudgetValues({
        range: {
          availableAnchorCount: 10_000,
          availableNodeCount: 10_000,
          exact: true,
          max: 10_000,
          min: 0,
          step: 1,
        },
        requestedBudget: 10_000,
        sceneCap: 384,
      }),
    ).toMatchObject({
      effective: 384,
      max: 384,
      normalizedRequested: 384,
      policyCap: 384,
    });
    expect(resolveVisualizationVectorSceneCap(null)).toBe(2_048);
  });

  it("preserves the requested budget when the next geometry scope is unknown", () => {
    expect(
      geometryScopeVectorBudgetPatch({
        currentRange: {
          availableAnchorCount: 20,
          availableNodeCount: 20,
          exact: true,
          max: 20,
          min: 0,
          step: 1,
        },
        geometryScope: "full",
        nextRange: {
          availableAnchorCount: null,
          availableNodeCount: 0,
          exact: false,
          max: null,
          min: 0,
          step: 1,
        },
        settings: {
          ...DEFAULT_OBJECT_VISUALIZATION,
          geometryScope: "surface",
          vectorBudget: 7,
        },
      }),
    ).toEqual({ geometryScope: "full" });
  });

  it("maps mutation state per target and exposes rejected recovery", () => {
    expect(
      resolveVisualizationTargetMutationStatus({
        snapshot: {
          error: new Error("display update rejected"),
          inflightTargetIds: ["object:film"],
          mutation: {
            error: "display update rejected",
            requestId: "req-7",
            status: "retrying",
            targetId: "object:film",
          },
          pendingTargetIds: [],
          rejectedTargetIds: [],
        },
        targetIds: ["object:film", "region:film:core"],
      }),
    ).toMatchObject({
      error: "display update rejected",
      pending: true,
      state: "retrying",
    });

    expect(
      resolveVisualizationTargetMutationStatus({
        snapshot: {
          error: new Error("display update rejected"),
          inflightTargetIds: [],
          mutation: {
            error: "display update rejected",
            requestId: "req-7",
            status: "rejected",
            targetId: "object:film",
          },
          pendingTargetIds: [],
          rejectedTargetIds: ["object:film"],
        },
        targetIds: ["object:film"],
      }),
    ).toEqual({
      error: "display update rejected",
      pending: false,
      retryable: true,
      state: "rejected",
    });

    expect(
      resolveVisualizationTargetMutationStatus({
        snapshot: {
          error: null,
          inflightTargetIds: ["object:other"],
          mutation: {
            error: null,
            requestId: null,
            status: "inflight",
            targetId: "object:other",
          },
          pendingTargetIds: [],
          rejectedTargetIds: [],
        },
        targetIds: ["object:film"],
      }),
    ).toEqual({
      error: null,
      pending: false,
      retryable: false,
      state: "idle",
    });
  });

  it("scopes pending visualization fields to the inspected targets", () => {
    const controller = new ObjectVisualizationController();
    const film = { id: "object:film", kind: "object" as const };
    const other = { id: "object:other", kind: "object" as const };
    controller.patchTargetPending(
      film,
      { surfaceColorSource: "component_x" },
      7,
      "tx-film",
    );
    controller.patchTargetPending(
      other,
      { vectorsVisible: true },
      7,
      "tx-other",
    );

    expect(
      [...resolvePendingVisualizationFields({
        snapshot: controller.getSnapshot(),
        targetIds: ["object:film"],
      })],
    ).toEqual(["surfaceColorSource"]);
    expect(controller.getSnapshot().pendingOverrides?.["object:film"]?.transactionId).toBe(
      "tx-film",
    );
  });

  it("keys pending controls by target, field, and transaction", () => {
    expect(
      resolvePendingVisualizationFieldKeys({
        patch: { surfaceColorSource: "component_x", vectorsVisible: true },
        targetId: "object:film",
        transactionId: "tx-42",
      }),
    ).toEqual(
      new Set([
        "object:film\u0000surfaceColorSource\u0000tx-42",
        "object:film\u0000vectorsVisible\u0000tx-42",
      ]),
    );
  });

  it("keeps a distinct transaction identity for each batched pending field", () => {
    const controller = new ObjectVisualizationController();
    const film = { id: "object:film", kind: "object" as const };

    controller.patchTargetPending(film, { surfaceColorSource: "component_x" }, 7, "tx-1");
    controller.patchTargetPending(film, { vectorsVisible: true }, 7, "tx-2");

    expect(controller.getSnapshot().pendingOverrides?.["object:film"]?.fieldTransactionIds).toEqual({
      surfaceColorSource: "tx-1",
      vectorsVisible: "tx-2",
    });
  });

  it("does not retain a last-good panel when the carrier identity changes", () => {
    const baseline = resolveVisualizationPanelIdentityKey({
      carrierFingerprint: "carrier:film-a",
      sessionIdentityKey: "session-1\u00001",
      targetId: "object:film",
      topologyHash: "topology-7",
    });
    const changedCarrier = resolveVisualizationPanelIdentityKey({
      carrierFingerprint: "carrier:film-b",
      sessionIdentityKey: "session-1\u00001",
      targetId: "object:film",
      topologyHash: "topology-7",
    });

    expect(baseline).not.toBe(changedCarrier);
  });

  it("keeps accounting stale when the current target identity changes", () => {
    const capacity = {
      anchorKind: "cell" as const,
      carrierId: "fdm:grid-7",
      exact: true,
      fullCount: 198_080,
      generation: "generation-7",
      revision: "visualization-7",
      surfaceCount: 4_000,
      targetId: "airbox",
      topologyHash: "grid-7",
    };
    const snapshot = {
      capturedAtMs: 10,
      carriers: [{
        payload: {
          component: "full",
          pointCount: 120,
          quantityId: "m",
          scopeId: null,
          scopeKind: "airbox",
        },
        request: { resourceKey: "field-key" },
        revisions: {
          domainGenerationId: "generation-7",
          meshTopologyHash: "grid-7",
          visualizationRevision: "visualization-7",
        },
        render: {
          requestedFieldBufferId: "field-buffer",
          vectors: { buildKey: "vector-build" },
          adoption: {
            vector: {
              adoptedFieldBufferId: "field-buffer",
              adoptedResourceKey: "field-key",
              adoptedVectorBuildKey: "vector-build",
              adoptedVectorItemCount: 120,
            },
          },
        },
      }],
      target: { id: "airbox", kind: "airbox" },
    } as unknown as VisualizationDebugSnapshot;

    expect(resolveVisualizationVectorAccounting({
      capacity,
      currentTargetId: "airbox:new-generation",
      expectedGeneration: "generation-7",
      expectedQuantityId: "m",
      expectedScopeKind: "airbox",
      effectiveAllocation: 120,
      requestedBudget: 120,
      snapshots: [snapshot],
    })).toMatchObject({
      adoptedGlyphCount: null,
      decodedSampleCount: null,
      status: "stale",
    });
  });

  it("uses the renderer-published allocation instead of a local scene-cap clamp", () => {
    const snapshot = {
      capturedAtMs: 10,
      carriers: [{
        payload: {
          component: "full",
          pointCount: 600,
          quantityId: "m",
          scopeId: null,
          scopeKind: "full",
        },
        request: { resourceKey: "field-key" },
        revisions: {
          domainGenerationId: "generation-7",
          meshTopologyHash: "grid-7",
          visualizationRevision: "visualization-7",
        },
        render: {
          requestedFieldBufferId: "field-buffer",
          vectors: { buildKey: "vector-build", segmentCount: 600 },
          adoption: {
            vector: {
              adoptedFieldBufferId: "field-buffer",
              adoptedResourceKey: "field-key",
              adoptedVectorBuildKey: "vector-build",
              adoptedVectorItemCount: 600,
            },
          },
        },
      }],
      target: { id: "fdm-domain", kind: "object" },
    } as unknown as VisualizationDebugSnapshot;

    expect(resolveVisualizationVectorAccounting({
      availableAnchorCount: 10_000,
      anchorKind: "cell",
      currentTargetId: "fdm-domain",
      expectedQuantityId: "m",
      expectedScopeKind: "full",
      effectiveAllocation: 1_200,
      requestedBudget: 1_200,
      snapshots: [snapshot],
    })).toMatchObject({
      allocatedBudget: 600,
      adoptedGlyphCount: 600,
      decodedSampleCount: 600,
      status: "ready",
    });
  });

  it("does not leave a non-Airbox target in a permanent waiting state", () => {
    const accounting = resolveVisualizationVectorAccounting({
      availableAnchorCount: 18,
      anchorKind: "node",
      currentTargetId: "object:film",
      effectiveAllocation: 12,
      requestedBudget: 12,
      snapshots: [],
    });

    expect(accounting.status).toBe("unavailable");
    expect(accounting.decodedSampleCount).toBeNull();
    expect(accounting.adoptedGlyphCount).toBeNull();
  });

  it.each([
    {
      targetId: "object:film",
      targetKind: "object" as const,
      scopeId: null,
      scopeKind: null,
      anchorKind: "node" as const,
    },
    {
      targetId: "region:film:core",
      targetKind: "region" as const,
      scopeId: "core",
      scopeKind: "region",
      anchorKind: "node" as const,
    },
    {
      targetId: "part:film:core",
      targetKind: "part" as const,
      scopeId: "part:film:core",
      scopeKind: "part",
      anchorKind: "node" as const,
    },
    {
      targetId: "fdm-native-layer:layer%3Abottom",
      targetKind: "fdm-native-layer" as const,
      scopeId: "layer:bottom",
      scopeKind: "layer",
      anchorKind: "cell" as const,
    },
  ])(
    "publishes ready accounting for the target-scoped $targetKind carrier",
    ({ anchorKind, scopeId, scopeKind, targetId, targetKind }) => {
      const accounting = resolveVisualizationVectorAccounting({
        anchorKind,
        availableAnchorCount: 10,
        currentTargetId: targetId,
        expectedQuantityId: "H_demag",
        expectedScopeId: scopeId,
        expectedScopeKind: scopeKind,
        snapshots: [
          {
            capturedAtMs: 10,
            carriers: [
              {
                payload: {
                  component: "full",
                  pointCount: 4,
                  quantityId: "H_demag",
                  scopeId,
                  scopeKind,
                },
                request: { resourceKey: `field:${targetId}` },
                revisions: {
                  domainGenerationId: "generation-7",
                  meshTopologyHash: "topology-7",
                  visualizationRevision: "visualization-7",
                },
                render: {
                  requestedFieldBufferId: `buffer:${targetId}`,
                  vectors: { buildKey: `vectors:${targetId}`, segmentCount: 4 },
                  adoption: {
                    vector: {
                      adoptedFieldBufferId: `buffer:${targetId}`,
                      adoptedResourceKey: `field:${targetId}`,
                      adoptedVectorBuildKey: `vectors:${targetId}`,
                      adoptedVectorItemCount: 4,
                    },
                  },
                },
              },
            ],
            target: {
              id: targetId,
              kind: targetKind,
            },
          },
        ] as unknown as VisualizationDebugSnapshot[],
      });

      expect(accounting).toMatchObject({
        adoptedGlyphCount: 4,
        decodedSampleCount: 4,
        status: "ready",
      });
    },
  );

  it("keeps the current effective allocation visible before a snapshot arrives", () => {
    const accounting = resolveVisualizationVectorAccounting({
      availableAnchorCount: 18,
      anchorKind: "node",
      currentTargetId: "object:film",
      effectiveAllocation: 9,
      requestedBudget: 12,
      snapshots: [],
    });

    expect(accounting).toMatchObject({
      allocatedBudget: 9,
      requestedBudget: 12,
      status: "unavailable",
    });
  });

  it("rejects a snapshot whose carrier revision no longer matches capacity", () => {
    const snapshot = {
      capturedAtMs: 10,
      carriers: [{
        payload: {
          component: "full",
          pointCount: 9,
          quantityId: "m",
          scopeId: null,
          scopeKind: "full",
        },
        request: { resourceKey: "field-key" },
        revisions: {
          domainGenerationId: "generation-7",
          meshTopologyHash: "topology-7",
          topologyRevision: "capacity-revision-old",
          visualizationRevision: "visualization-7",
        },
        render: {
          requestedFieldBufferId: "field-buffer",
          vectors: { buildKey: "vector-build", segmentCount: 9 },
          adoption: {
            vector: {
              adoptedFieldBufferId: "field-buffer",
              adoptedResourceKey: "field-key",
              adoptedVectorBuildKey: "vector-build",
              adoptedVectorItemCount: 9,
            },
          },
        },
      }],
      target: { id: "object:film", kind: "object" },
    } as unknown as VisualizationDebugSnapshot;

    const accounting = resolveVisualizationVectorAccounting({
      capacity: {
        anchorKind: "node",
        carrierId: "mesh-7",
        exact: true,
        fullCount: 18,
        generation: "generation-7",
        revision: "capacity-revision-current",
        surfaceCount: 10,
        targetId: "object:film",
        topologyHash: "topology-7",
      },
      currentTargetId: "object:film",
      expectedQuantityId: "m",
      expectedScopeKind: "full",
      snapshots: [snapshot],
    });

    expect(accounting).toMatchObject({
      adoptedGlyphCount: null,
      decodedSampleCount: null,
      status: "stale",
    });
  });

  it("does not compare FDM membership tokens with FMVP topology revisions", () => {
    const accounting = resolveVisualizationVectorAccounting({
      capacity: {
        anchorKind: "cell",
        carrierId: "fdm:grid-7",
        exact: true,
        fullCount: 100,
        generation: "generation-7",
        revision: "mesh-3:membership-4",
        surfaceCount: 100,
        targetId: "fdm-domain",
        topologyHash: "grid-7",
      },
      currentTargetId: "fdm-domain",
      expectedQuantityId: "m",
      expectedScopeKind: "full",
      snapshots: [
        {
          capturedAtMs: 10,
          carriers: [
            {
              payload: {
                component: "full",
                pointCount: 12,
                quantityId: "m",
                scopeId: null,
                scopeKind: "full",
              },
              request: { resourceKey: "field-key" },
              revisions: {
                domainGenerationId: "generation-7",
                meshTopologyHash: "grid-7",
                topologyRevision: "42",
                visualizationRevision: "visualization-7",
              },
              render: {
                requestedFieldBufferId: "field-buffer",
                vectors: { buildKey: "vector-build", segmentCount: 12 },
                adoption: {
                  vector: {
                    adoptedFieldBufferId: "field-buffer",
                    adoptedResourceKey: "field-key",
                    adoptedVectorBuildKey: "vector-build",
                    adoptedVectorItemCount: 12,
                  },
                },
              },
            },
          ],
          target: { id: "fdm-domain", kind: "object" },
        },
      ] as unknown as VisualizationDebugSnapshot[],
    });

    expect(accounting).toMatchObject({
      adoptedGlyphCount: 12,
      decodedSampleCount: 12,
      status: "ready",
    });
  });

  it("maps only unambiguous target scopes for vector accounting", () => {
    expect(
      resolveVisualizationVectorScopeForTarget({
        id: "fdm-domain",
        kind: "fdm-domain",
      }),
    ).toEqual({ scopeId: null, scopeKind: "full" });
    expect(
      resolveVisualizationVectorScopeForTarget(
        { id: "airbox", kind: "airbox" },
        { scopeId: "part:__air__", scopeKind: "airbox" },
      ),
    ).toEqual({ scopeId: "part:__air__", scopeKind: "airbox" });
    expect(
      resolveVisualizationVectorScopeForTarget({
        id: "fdm-native-layer:layer%3Atop",
        kind: "fdm-native-layer",
      }),
    ).toEqual({ scopeId: "layer:top", scopeKind: "layer" });
    expect(
      resolveVisualizationVectorScopeForTarget({
        id: "object:film",
        kind: "object",
      }),
    ).toEqual({ scopeId: null, scopeKind: null });
  });
  it("uses canonical visualization data for reset baselines", () => {
    const canonical = {
      overrides: [{ scope: "object", scope_id: "object:film" }],
      targets: {},
      version: 4,
    } as unknown as VisualizationStateResource;
    const optimistic = {
      overrides: [{ scope: "object", scope_id: "object:film:pending" }],
      targets: {},
      version: 5,
    } as unknown as VisualizationStateResource;

    expect(canonicalVisualizationStateForBaseline(canonical, optimistic)).toBe(canonical);
  });

  it("waits for the session visualization resource before capturing an applied baseline", () => {
    const target = { id: "object:film", kind: "object" } as const;
    const state = {} as VisualizationStateResource;

    expect(
      isVisualizationBaselineReady({
        target,
        visualizationState: null,
        visualizationStateEnabled: true,
      }),
    ).toBe(false);
    expect(
      isVisualizationBaselineReady({
        target,
        visualizationState: state,
        visualizationStateEnabled: true,
      }),
    ).toBe(true);
    expect(
      isVisualizationBaselineReady({
        target,
        visualizationState: null,
        visualizationStateEnabled: false,
      }),
    ).toBe(true);
  });

  it("keeps an FDM object visualization selection on the object target", () => {
    const selection = {
      kind: "object.visualization",
      label: "Film visualization",
      moduleSource: "inspector",
      nodeId: "model:object:film:visualization",
      objectId: "film",
      ref: {
        kind: "object.visualization",
        nodeId: "model:object:film:visualization",
        objectId: "film",
        type: "scene-object",
        visualizationTargetId: "object:film",
      },
    } as const;
    const selectionTarget = resolveVisualizationTargetFromSelection(selection);

    expect(selectionTarget).toEqual({
      id: "object:film",
      kind: "object",
      label: "Film visualization",
    });
    expect(
      resolveObjectVisualizationTargetForLane({
        lane: "fdm",
        selection,
        selectionTarget,
      }),
    ).toEqual(selectionTarget);
    expect(
      resolveObjectVisualizationTargetForLane({
        lane: "fem",
        selection,
        selectionTarget,
      }),
    ).toEqual(selectionTarget);
  });

  it("keeps an explicit object visualization target while the lane is unresolved", () => {
    const selection = {
      kind: "object.visualization",
      label: "Film visualization",
      moduleSource: "inspector",
      nodeId: "model:object:film:visualization",
      objectId: "film",
      ref: {
        kind: "object.visualization",
        nodeId: "model:object:film:visualization",
        objectId: "film",
        type: "scene-object",
        visualizationTargetId: "object:film",
      },
    } as const;
    const selectionTarget = resolveVisualizationTargetFromSelection(selection);

    expect(resolveObjectVisualizationLane(undefined)).toBe("unresolved");
    const unresolvedTarget = resolveObjectVisualizationTargetForLane({
      lane: "unresolved",
      selection,
      selectionTarget,
    });
    expect(unresolvedTarget).toEqual(selectionTarget);
    expect(
      resolveObjectVisualizationResourceGates({
        lane: "unresolved",
        target: unresolvedTarget,
      }),
    ).toEqual({ fdm: false, fem: false });
  });

  it("withholds structured-grid targets until the lane is explicit", () => {
    const selection = {
      kind: "mesh.grid.descriptor",
      label: "Structured Grid",
      moduleSource: "inspector",
      nodeId: "model:mesh:grid",
      objectId: null,
      ref: {
        kind: "mesh.grid.descriptor",
        nodeId: "model:mesh:grid",
        scope: "descriptor",
        type: "fdm-domain",
        visualizationTargetId: "fdm-domain",
      },
    } as const;
    const selectionTarget = resolveVisualizationTargetFromSelection(selection);

    const unresolvedTarget = resolveObjectVisualizationTargetForLane({
      lane: "unresolved",
      selection,
      selectionTarget,
    });
    expect(unresolvedTarget).toBeNull();
  });

  it("keeps lane-specific resource gates independent of target resolution", () => {
    expect(
      resolveObjectVisualizationResourceGates({
        lane: "unresolved",
        target: null,
      }),
    ).toEqual({ fdm: false, fem: false });
    expect(
      resolveObjectVisualizationResourceGates({
        lane: "fdm",
        target: { id: "fdm-domain", kind: "fdm-domain" },
      }),
    ).toEqual({ fdm: true, fem: false });
    expect(
      resolveObjectVisualizationResourceGates({
        lane: "fdm",
        target: { id: "object:film", kind: "object" },
      }),
    ).toEqual({ fdm: true, fem: false });
    expect(
      resolveObjectVisualizationResourceGates({
        lane: "fdm",
        target: { id: "region:film:core", kind: "region" },
      }),
    ).toEqual({ fdm: true, fem: false });
    expect(
      resolveObjectVisualizationResourceGates({
        lane: "fem",
        target: { id: "object:film", kind: "object" },
      }),
    ).toEqual({ fdm: false, fem: true });
  });

  it("routes an FDM multilayer object visualization to its native layer target", () => {
    const selection = {
      kind: "object.visualization",
      label: "Layer Bottom visualization",
      moduleSource: "inspector",
      nodeId: "model:object:layer_bottom:visualization",
      objectId: "layer_bottom",
      ref: {
        kind: "object.visualization",
        nodeId: "model:object:layer_bottom:visualization",
        objectId: "layer_bottom",
        type: "scene-object",
        visualizationTargetId: "object:layer_bottom",
      },
    } as const;

    expect(
      resolveObjectVisualizationTargetForLane({
        fdmNativeLayers: [
          {
            layer_id: "layer:bottom",
            magnet_name: "Layer Bottom",
            object_id: "layer_bottom",
          },
          {
            layer_id: "layer:top",
            magnet_name: "Layer Top",
            object_id: "layer_top",
          },
        ],
        lane: "fdm",
        selection,
        selectionTarget: resolveVisualizationTargetFromSelection(selection),
      }),
    ).toEqual({
      id: "fdm-native-layer:layer%3Abottom",
      kind: "fdm-native-layer",
      label: "Layer Bottom",
    });
  });

  it("keeps public FDM Airbox visualization on the canonical Airbox target", () => {
    for (const kind of ["airbox.visualization"]) {
      const selection = {
        kind,
        label: "FDM visualization",
        moduleSource: "inspector",
        nodeId: `model:${kind}`,
        objectId: "film",
        ref: null,
      } as const;
      const selectionTarget = resolveVisualizationTargetFromSelection(selection);

      expect(
        resolveObjectVisualizationTargetForLane({
          lane: "fdm",
          selection,
          selectionTarget,
        }),
      ).toMatchObject({ id: "airbox", kind: "airbox" });
    }
  });

  it("keeps an FDM region visualization selection on its region target", () => {
    const selection = {
      kind: "object.region.visualization",
      label: "Core visualization",
      moduleSource: "inspector",
      nodeId: "model:object:film:region:core:visualization",
      objectId: "film",
      ref: {
        kind: "object.region.visualization",
        nodeId: "model:object:film:region:core:visualization",
        objectId: "film",
        regionId: "core",
        type: "scene-object",
        visualizationTargetId: "region:film:core",
      },
    } as const;
    const selectionTarget = resolveVisualizationTargetFromSelection(selection);

    expect(selectionTarget).toMatchObject({
      id: "region:film:core",
      kind: "region",
    });
    expect(
      resolveObjectVisualizationTargetForLane({
        lane: "fdm",
        selection,
        selectionTarget,
      }),
    ).toEqual(selectionTarget);
  });

  it("restores an FDM baseline through the session VisualizationState resource", () => {
    const target = { id: "fdm-domain", kind: "fdm-domain" as const };
    const visualization = {
      clearTarget: vi.fn(),
      patchTarget: vi.fn(),
      patchViewportPreferences: vi.fn(),
    };
    const queuePatch = vi.fn();
    const settings = {
      ...DEFAULT_OBJECT_VISUALIZATION,
      visible: true,
      shaderVisible: true,
    };

    restoreVisualizationAppliedBaseline({
      baseline: {
        overrides: [
          {
            scope: "fdm_domain",
            scope_id: target.id,
            display: { visible: true },
          },
        ] as never,
        targets: [
          {
            preferences: { primitiveVisible: true },
            settings,
            target,
          },
        ],
      },
      currentOverrides: [],
      queuePatch,
      visualization,
    });

    expect(queuePatch).toHaveBeenCalledWith(
      {
        overrides: [
          {
            scope: "fdm_domain",
            scope_id: target.id,
            display: { visible: true },
          },
        ],
      },
      ["fdm-domain"],
    );
    expect(visualization.clearTarget).toHaveBeenCalledWith(target);
    expect(visualization.patchTarget).not.toHaveBeenCalled();
    expect(visualization.patchViewportPreferences).toHaveBeenCalledWith(target, {
      primitiveVisible: true,
    });
  });

  it("builds target reset from the optimistic override snapshot", () => {
    const target = { id: "object:film", kind: "object" as const };
    const optimistic = {
      overrides: [
        { scope: "object", scope_id: "film", visible: false },
        { scope: "object", scope_id: "other", visible: false },
      ],
    } as VisualizationStateResource;

    expect(visualizationOverridesForTargetReset(optimistic, target)).toEqual([
      { scope: "object", scope_id: "other", visible: false },
    ]);
  });

  it("resets only the target's explicit Full wireframe scope", () => {
    const target = { id: "object:film", kind: "object" as const };
    const state = {
      overrides: [
        {
          scope: "object",
          scope_id: "film",
          display: {
            geometry_scope: "full",
            wireframe_geometry_scope: "full",
          },
        },
        {
          scope: "object",
          scope_id: "other",
          display: { wireframe_geometry_scope: "full" },
        },
      ],
    } as VisualizationStateResource;

    expect(visualizationOverridesForTargetReset(state, target)).toEqual([
      {
        scope: "object",
        scope_id: "other",
        display: { wireframe_geometry_scope: "full" },
      },
    ]);
  });

  it("restores one target baseline without dropping an optimistic sibling target", () => {
    const target = { id: "object:film", kind: "object" as const };
    const visualization = {
      clearTarget: vi.fn(),
      patchTarget: vi.fn(),
      patchViewportPreferences: vi.fn(),
    };
    const queuePatch = vi.fn();

    restoreVisualizationAppliedBaseline({
      baseline: {
        overrides: [{ scope: "object", scope_id: "film", visible: true }],
        targets: [{ preferences: null, settings: DEFAULT_OBJECT_VISUALIZATION, target }],
      },
      currentOverrides: [
        { scope: "object", scope_id: "film", visible: false },
        { scope: "object", scope_id: "other", visible: false },
      ],
      queuePatch,
      visualization,
    });

    expect(queuePatch).toHaveBeenCalledWith(
      {
        overrides: [
          { scope: "object", scope_id: "other", visible: false },
          { scope: "object", scope_id: "film", visible: true },
        ],
      },
      ["object:film"],
    );
  });

  it("restores an FDM region baseline through the session VisualizationState resource", () => {
    const target = { id: "region:film:core", kind: "region" as const };
    const visualization = {
      clearTarget: vi.fn(),
      patchTarget: vi.fn(),
      patchViewportPreferences: vi.fn(),
    };
    const queuePatch = vi.fn();

    restoreVisualizationAppliedBaseline({
      baseline: {
        overrides: [
          {
            scope: "region",
            scope_id: target.id,
            visible: true,
          },
        ],
        targets: [{ preferences: null, settings: DEFAULT_OBJECT_VISUALIZATION, target }],
      },
      currentOverrides: [],
      queuePatch,
      visualization,
    });

    expect(queuePatch).toHaveBeenCalledWith(
      {
        overrides: [
          {
            scope: "region",
            scope_id: target.id,
            visible: true,
          },
        ],
      },
      ["region:film:core"],
    );
    expect(visualization.patchTarget).not.toHaveBeenCalled();
  });

  it("keeps FEM baseline restoration on the backend queue path", () => {
    const target = { id: "object:sample", kind: "object" as const };
    const visualization = {
      clearTarget: vi.fn(),
      patchTarget: vi.fn(),
      patchViewportPreferences: vi.fn(),
    };
    const queuePatch = vi.fn();

    restoreVisualizationAppliedBaseline({
      baseline: {
        overrides: [{ scope: "object", scope_id: "sample", visible: true }],
        targets: [
          {
            preferences: null,
            settings: DEFAULT_OBJECT_VISUALIZATION,
            target,
          },
        ],
      },
      currentOverrides: [],
      queuePatch,
      visualization,
    });

    expect(queuePatch).toHaveBeenCalledWith(
      { overrides: [{ scope: "object", scope_id: "sample", visible: true }] },
      ["object:sample"],
    );
    expect(visualization.clearTarget).toHaveBeenCalledWith(target);
    expect(visualization.patchTarget).not.toHaveBeenCalled();
  });

  it("keeps the FDM domain in the shared target registry without an API scope", () => {
    expect(OBJECT_VISUALIZATION_TARGET_KINDS).toContain("fdm-domain");
    expect(
      fieldMetaScopeQueryForVisualizationTarget({
        id: "fdm-domain",
        kind: "fdm-domain",
      }),
    ).toEqual({ scope_id: null, scope_kind: null });
  });

  it("uses the structured-grid descriptor for FDM visualization capacity", () => {
    const domain = {
      domain_id: "domain-1",
      generation_id: "generation-1",
      discretization: "fdm",
      bounds: { min: [0, 0, 0], max: [4, 3, 2] },
      units: { length: "m" },
      grid: {
        shape: [4, 3, 2],
        origin: [0, 0, 0],
        spacing: [1, 1, 1],
      },
    } as never;

    expect(isFdmVisualizationTarget({ id: "fdm-domain", kind: "fdm-domain" })).toBe(
      true,
    );
    expect(fdmGridCellCount(domain)).toBe(24);
    expect(
      resolveVisualizationVectorBudgetRange({
        fdmCellCount: fdmGridCellCount(domain),
        meshParts: null,
        target: { id: "fdm-domain", kind: "fdm-domain" },
      }),
    ).toEqual({
      anchorKind: "cell",
      availableNodeCount: 24,
      exact: true,
      max: 24,
      min: 0,
      step: 1,
    });
  });

  it("reports FDM resource state without inventing FEM airbox errors", () => {
    const notice = fdmVisualizationResourceNotice({
      domain: {
        domain_id: "domain-1",
        generation_id: "generation-1",
        discretization: "fdm",
        bounds: { min: [0, 0, 0], max: [4, 3, 2] },
        units: { length: "m" },
        grid: {
          shape: [4, 3, 2],
          origin: [0, 0, 0],
          spacing: [1, 1, 1],
        },
      } as never,
      domainStatus: "ready",
      membership: null,
      membershipStatus: "ready",
    });

    expect(notice).toContain("cell membership/field overlays are not materialized");
    expect(notice).not.toContain("airbox mesh part");
    expect(notice).not.toContain("shared-domain manifest");
  });

  it("reports an unmaterialized FDM membership mask separately from its descriptor", () => {
    const notice = fdmVisualizationResourceNotice({
      domain: {
        domain_id: "domain-1",
        generation_id: "generation-1",
        discretization: "fdm",
        bounds: { min: [0, 0, 0], max: [4, 3, 2] },
        units: { length: "m" },
        grid: {
          shape: [4, 3, 2],
          origin: [0, 0, 0],
          spacing: [1, 1, 1],
        },
      } as never,
      domainStatus: "ready",
      membership: {
        binary_path: "fdm.bin",
        cell_count: 24,
        cell_m: [1, 1, 1],
        counts: [4, 3, 2],
        domain_generation_id: "generation-1",
        encoding: "u32le",
        freshness: "current",
        grid_fingerprint: "grid-1",
        mesh_revision: 1,
        origin_m: [0, 0, 0],
        region_legend: [],
        region_membership_revision: 2,
        schema_version: "fdm_region_membership.v1",
      } as never,
      membershipStatus: "ready",
      membershipBinaryReason: "not-materialized",
      membershipBinaryStatus: "pending",
    });

    expect(notice).toContain("membership mask is not materialized");
    expect(notice).toContain("re-plan or run the study");
  });

  it("reports decoded and adopted vector counts only for matching identities", () => {
    const snapshot = {
      capturedAtMs: 10,
      carriers: [{
        payload: { pointCount: 10_586 },
        request: { resourceKey: "field-key" },
        revisions: { meshTopologyHash: "topology-a" },
        render: {
          requestedFieldBufferId: "field-buffer",
          vectors: { buildKey: "vector-build" },
          adoption: {
            vector: {
              adoptedFieldBufferId: "field-buffer",
              adoptedResourceKey: "field-key",
              adoptedVectorBuildKey: "vector-build",
              adoptedVectorItemCount: 10_586,
            },
          },
        },
      }],
    } as unknown as VisualizationDebugSnapshot;

    expect(resolveVisualizationVectorAccounting({
      availableNodeCount: 10_586,
      currentTopologyHash: "topology-a",
      snapshots: [snapshot],
    })).toEqual({
      adoptedGlyphCount: 10_586,
      availableNodeCount: 10_586,
      decodedSampleCount: 10_586,
    });
  });

  it("rejects oversized decoded payloads from vector accounting", () => {
    const snapshot = {
      capturedAtMs: 10,
      carriers: [{
        payload: { pointCount: 16_940 },
        request: { resourceKey: "field-key" },
        revisions: { meshTopologyHash: "topology-a" },
        render: {
          requestedFieldBufferId: "field-buffer",
          vectors: { buildKey: "vector-build" },
          adoption: {
            vector: {
              adoptedFieldBufferId: "field-buffer",
              adoptedResourceKey: "field-key",
              adoptedVectorBuildKey: "vector-build",
              adoptedVectorItemCount: 16_940,
            },
          },
        },
      }],
    } as unknown as VisualizationDebugSnapshot;

    expect(resolveVisualizationVectorAccounting({
      availableNodeCount: 10_586,
      currentTopologyHash: "topology-a",
      snapshots: [snapshot],
    })).toEqual({
      adoptedGlyphCount: null,
      availableNodeCount: 10_586,
      decodedSampleCount: null,
    });
  });

  it.each([
    "scope-kind-mismatch",
    "scope-id-mismatch",
    "quantity-mismatch",
  ])("rejects blocked %s payload identity from vector accounting", (code) => {
    const snapshot = {
      capturedAtMs: 10,
      carriers: [{
        payload: { pointCount: 10_586 },
        request: { resourceKey: "field-key" },
        revisions: { meshTopologyHash: "topology-a" },
        render: {
          requestedFieldBufferId: "field-buffer",
          vectors: { buildKey: "vector-build" },
          adoption: {
            vector: {
              adoptedFieldBufferId: "field-buffer",
              adoptedResourceKey: "field-key",
              adoptedVectorBuildKey: "vector-build",
              adoptedVectorItemCount: 10_586,
            },
          },
        },
      }],
      disposition: "blocked",
      issues: [{
        code,
        evidence: [],
        message: "Decoded field identity does not match its request.",
        severity: "error",
        source: "decoded-payload",
      }],
    } as unknown as VisualizationDebugSnapshot;

    expect(resolveVisualizationVectorAccounting({
      availableNodeCount: 10_586,
      currentTopologyHash: "topology-a",
      snapshots: [snapshot],
    })).toEqual({
      adoptedGlyphCount: null,
      availableNodeCount: 10_586,
      decodedSampleCount: null,
    });
  });

  it("reports waiting until a current debug snapshot exists", () => {
    expect(resolveVisualizationVectorAccounting({
      availableNodeCount: 10_586,
      currentTopologyHash: "topology-a",
      snapshots: [],
    })).toEqual({
      adoptedGlyphCount: null,
      availableNodeCount: 10_586,
      decodedSampleCount: null,
    });
  });

  it("clears decoded and adopted counts from a stale topology", () => {
    const snapshot = {
      capturedAtMs: 10,
      carriers: [{
        payload: { pointCount: 10_586 },
        request: { resourceKey: "field-key" },
        revisions: { meshTopologyHash: "topology-old" },
        render: {
          requestedFieldBufferId: "field-buffer",
          vectors: { buildKey: "vector-build" },
          adoption: {
            vector: {
              adoptedFieldBufferId: "field-buffer",
              adoptedResourceKey: "field-key",
              adoptedVectorBuildKey: "vector-build",
              adoptedVectorItemCount: 10_586,
            },
          },
        },
      }],
    } as unknown as VisualizationDebugSnapshot;

    expect(resolveVisualizationVectorAccounting({
      availableNodeCount: 10_586,
      currentTopologyHash: "topology-current",
      snapshots: [snapshot],
    })).toEqual({
      adoptedGlyphCount: null,
      availableNodeCount: 10_586,
      decodedSampleCount: null,
    });
  });

  it("keeps decoded samples but clears adoption on a stale build identity", () => {
    const snapshot = {
      capturedAtMs: 10,
      carriers: [{
        payload: { pointCount: 10_586 },
        request: { resourceKey: "field-key" },
        revisions: { meshTopologyHash: "topology-a" },
        render: {
          requestedFieldBufferId: "field-buffer",
          vectors: { buildKey: "vector-build-current" },
          adoption: {
            vector: {
              adoptedFieldBufferId: "field-buffer",
              adoptedResourceKey: "field-key",
              adoptedVectorBuildKey: "vector-build-old",
              adoptedVectorItemCount: 10_586,
            },
          },
        },
      }],
    } as unknown as VisualizationDebugSnapshot;

    expect(resolveVisualizationVectorAccounting({
      availableNodeCount: 10_586,
      currentTopologyHash: "topology-a",
      snapshots: [snapshot],
    })).toEqual({
      adoptedGlyphCount: null,
      availableNodeCount: 10_586,
      decodedSampleCount: 10_586,
    });
  });

  it("counts backend-only child region overrides after reload", () => {
    const childTargets = [
      { id: "region:object-a:core", kind: "region" as const },
      { id: "region:object-a:shell", kind: "region" as const },
    ];

    expect(
      resolveChildRegionOverrideTargetIds({
        backendOverrides: [
          {
            scope: "region",
            scope_id: "region:object-a:core",
            style: { surface_color_source: "component_x" },
          },
        ],
        childTargets,
        objectId: "object-a",
        snapshot: { overrides: {} },
      }),
    ).toEqual(new Set(["region:object-a:core"]));
  });

  it("deduplicates backend and pending child region overrides", () => {
    const childTargets = [{ id: "region:object-a:core", kind: "region" as const }];

    expect(
      resolveChildRegionOverrideTargetIds({
        backendOverrides: [
          {
            scope: "region",
            scope_id: "region:object-a:core",
            display: { vectors: { visible: false } },
          },
        ],
        childTargets,
        objectId: "object-a",
        snapshot: {
          overrides: {},
          pendingOverrides: {
            "region:object-a:core": {
              baseRevision: 4,
              patch: { vectorsVisible: false },
              target: { id: "region:object-a:core", kind: "region" },
              transactionId: "tx-region-vectors",
            },
          },
        },
      }),
    ).toEqual(new Set(["region:object-a:core"]));
  });

  it("counts and clears a backend-only owner region when no child targets are loaded", () => {
    const overrides = [
      { scope: "region", scope_id: "region:object-a:core" },
      { scope: "region", scope_id: "region:object-b:core" },
    ] as const;

    expect(
      resolveChildRegionOverrideTargetIds({
        backendOverrides: overrides,
        childTargets: [],
        objectId: "object-a",
        snapshot: { overrides: {} },
      }),
    ).toEqual(new Set(["region:object-a:core"]));
    expect(
      removeOwnerChildRegionVisualizationOverrides({ objectId: "object-a", overrides }),
    ).toEqual([{ scope: "region", scope_id: "region:object-b:core" }]);
  });

  it("resets only region overrides owned by the current object", () => {
    expect(
      removeOwnerChildRegionVisualizationOverrides({
        objectId: "object-a",
        overrides: [
          { scope: "region", scope_id: "region:object-a:core" },
          { scope: "region", scope_id: "region:object-b:core" },
          { scope: "object", scope_id: "object-a" },
        ],
      }),
    ).toEqual([
      { scope: "region", scope_id: "region:object-b:core" },
      { scope: "object", scope_id: "object-a" },
    ]);
  });
  it.each([
    [{ id: "region:object-a:shell", kind: "region" } as const, "Target: region:object-a:shell"],
    [{ id: "airbox", kind: "airbox" } as const, "Target: airbox"],
  ])("labels every scoped surface row with its canonical action target", (target, label) => {
    expect(visualizationVectorSurfaceActionTargetLabel(target)).toBe(label);
  });

  it("limits object surface rows to the selected object target", () => {
    const meshParts = [
      { id: "part-a", label: "Object A", object_id: "object-a", role: "magnetic" },
      { id: "part-b", label: "Object B", object_id: "object-b", role: "magnetic" },
    ] as MeshPart[];

    expect(
      resolveSelectedTargetVectorMeshParts({
        meshParts,
        manifestRegions: [],
        sceneObjectIds: new Set(["object-a", "object-b"]),
        target: { id: "object:object-a", kind: "object" },
        visualizationState: null,
      }).map((part) => part.id),
    ).toEqual(["part-a"]);
  });

  it("uses only manifest region mesh-part carriers for a selected region", () => {
    const meshParts = [
      { id: "part-region", label: "Region", object_id: "object-a", role: "magnetic" },
      { id: "part-other", label: "Other", object_id: "object-a", role: "magnetic" },
    ] as MeshPart[];

    expect(
      resolveSelectedTargetVectorMeshParts({
        meshParts,
        manifestRegions: [
          {
            mesh_part_ids: ["part-region"],
            source_object_ids: ["object-a"],
            source_region_candidate_id: "shell",
          },
        ] as never,
        sceneObjectIds: new Set(["object-a"]),
        target: { id: "region:object-a:shell", kind: "region" },
        visualizationState: null,
      }).map((part) => part.id),
    ).toEqual(["part-region"]);
  });

  it("uses only air carriers for a selected airbox", () => {
    const meshParts = [
      { id: "part-air", label: "Air", role: "air" },
      { id: "part-a", label: "Object A", object_id: "object-a", role: "magnetic" },
    ] as MeshPart[];

    expect(
      resolveSelectedTargetVectorMeshParts({
        meshParts,
        manifestRegions: [],
        sceneObjectIds: new Set(["object-a"]),
        target: { id: "airbox", kind: "airbox" },
        visualizationState: null,
      }).map((part) => part.id),
    ).toEqual(["part-air"]);
  });

  it("does not expose FEM mesh-part rows for the FDM domain target", () => {
    expect(
      resolveSelectedTargetVectorMeshParts({
        meshParts: [
          { id: "part-air", label: "Air", role: "air" },
          { id: "part-object", label: "Object", object_id: "object-a", role: "object" },
        ] as MeshPart[],
        manifestRegions: [],
        sceneObjectIds: new Set(["object-a"]),
        target: { id: "fdm-domain", kind: "fdm-domain" },
        visualizationState: null,
      }),
    ).toEqual([]);
  });

  it("labels every multi-carrier region and airbox row with its selected target", () => {
    const regionRows = resolveSelectedTargetVectorMeshPartRows({
      meshParts: [
        { id: "part-region-a", label: "Region A", object_id: "object-a", role: "magnetic" },
        { id: "part-region-b", label: "Region B", object_id: "object-a", role: "magnetic" },
      ] as MeshPart[],
      manifestRegions: [{ mesh_part_ids: ["part-region-a", "part-region-b"], source_object_ids: ["object-a"], source_region_candidate_id: "shell" }] as never,
      sceneObjectIds: new Set(["object-a"]),
      target: { id: "region:object-a:shell", kind: "region" },
      visualizationState: null,
    });
    const airboxRows = resolveSelectedTargetVectorMeshPartRows({
      meshParts: [
        { id: "part-air-a", label: "Air A", role: "air" },
        { id: "part-air-b", label: "Air B", role: "airbox" },
      ] as MeshPart[],
      manifestRegions: [],
      sceneObjectIds: new Set(),
      target: { id: "airbox", kind: "airbox" },
      visualizationState: null,
    });

    expect(regionRows.map((row) => row.actionTargetLabel)).toEqual([
      "Target: region:object-a:shell",
      "Target: region:object-a:shell",
    ]);
    expect(airboxRows.map((row) => row.actionTargetLabel)).toEqual([
      "Target: airbox",
      "Target: airbox",
    ]);
    expect(airboxRows.map((row) => row.label)).toEqual(["Airbox", "Airbox"]);
  });

  it("patches the selected region target instead of a listed mesh-part carrier", () => {
    const queuedPatches: unknown[] = [];
    const controller = new ObjectVisualizationController();
    const state = { revision: 7, overrides: [], targets: { airbox: {}, objects: [], parts: [] } } as never;
    const target = { id: "region:object-a:shell", kind: "region" } as const;

    expect(
      queueTargetVectorVisibilityPatch({
        controller,
        state,
        sync: { queuePatch: (patch) => { queuedPatches.push(patch); return { transactionId: "test-region" }; } },
        target,
        visible: false,
      }),
    ).toEqual(target);
    expect(queuedPatches).toEqual([
      {
        overrides: [
          {
            display: { vectors: { visible: false } },
            scope: "region",
            scope_id: "region:object-a:shell",
          },
        ],
      },
    ]);
  });

  it.each([
    { scopeId: "object-a", target: { id: "object:object-a", kind: "object" } as const },
    { scopeId: "region:object-a:shell", target: { id: "region:object-a:shell", kind: "region" } as const },
    { scopeId: "airbox", target: { id: "airbox", kind: "airbox" } as const },
  ])("keeps vector actions on the selected $target.kind target", ({ scopeId, target }) => {
    const queuedPatches: unknown[] = [];
    const controller = new ObjectVisualizationController();
    const state = { revision: 7, overrides: [], targets: { airbox: {}, objects: [], parts: [] } } as never;

    expect(
      queueTargetVectorVisibilityPatch({
        controller,
        state,
        sync: { queuePatch: (patch) => { queuedPatches.push(patch); return { transactionId: "test-target" }; } },
        target,
        visible: false,
      }),
    ).toEqual(target);
    expect(queuedPatches[0]).toMatchObject({
      overrides: [
        expect.objectContaining({
          scope: target.kind,
          scope_id: scopeId,
        }),
      ],
    });
  });
  it("exposes the surface color source options used by Surface Coloring", () => {
    expect(SURFACE_COLOR_SOURCE_ITEMS.map((item) => item.value)).toEqual([
      "solid",
      "orientation",
      "component_x",
      "component_y",
      "component_z",
      "magnitude",
      "colormap",
    ]);
  });

  it("exposes the surface field projection options used by Surface Coloring", () => {
    expect(SURFACE_FIELD_PROJECTION_ITEMS.map((item) => item.value)).toEqual([
      "raw_nodal",
      "surface_faces",
      "thickness_average_z",
    ]);
    expect(surfaceFieldProjectionModePatch("surface_faces")).toEqual({
      surfaceProjectionMode: "surface_faces",
    });
    expect(surfaceFieldProjectionModePatch("unknown")).toEqual({
      surfaceProjectionMode: "raw_nodal",
    });
  });

  it("exposes the production color mode options used by Global Display", () => {
    expect(VISUALIZATION_COLOR_MODE_ITEMS.map((item) => item.value)).toEqual([
      "orientation",
      "x",
      "y",
      "z",
      "magnitude",
      "monochrome",
    ]);
  });

  it("resolves object child region visualization targets from scene and manifest data", () => {
    expect(
      resolveObjectChildRegionVisualizationTargets({
        manifestRegions: [
          {
            mesh_part_ids: ["part:film:shell"],
            name: "Shell",
            source_object_ids: ["film_geom"],
            source_region_candidate_id: "film:shell",
          },
          {
            mesh_part_ids: ["part:other:core"],
            name: "Other",
            source_object_ids: ["other"],
            source_region_candidate_id: "other:core",
          },
        ] as never,
        objectId: "film",
        scene: {
          objects: [
            {
              id: "film",
              regions: [
                { name: "Core", region_id: "film:core" },
                { id: "film:shell", name: "Shell duplicate" },
              ],
            },
          ],
        },
      }).map((target) => [target.id, target.label]),
    ).toEqual([
      ["region:film:film%3Acore", "Core"],
      ["region:film:film%3Ashell", "Shell duplicate"],
    ]);
  });

  it("does not expose duplicate orientation aliases as inspector option values", () => {
    const surfaceValues: string[] = SURFACE_COLOR_SOURCE_ITEMS.map(
      (item) => item.value,
    );
    const vectorValues: string[] = VISUALIZATION_COLOR_MODE_ITEMS.map(
      (item) => item.value,
    );

    expect(surfaceValues).not.toContain("hsl_orientation");
    expect(vectorValues).not.toContain("hsl_orientation");
    expect(new Set(surfaceValues).size).toBe(surfaceValues.length);
    expect(new Set(vectorValues).size).toBe(vectorValues.length);
  });

  it("does not invent quantity options before a canonical catalog arrives", () => {
    expect(visualizationQuantityItems("exchange_field")[0]).toEqual({
      label: "exchange_field",
      value: "exchange_field",
    });
  });

  it("waits for the realized field catalog before offering Airbox quantities", () => {
    expect(visualizationQuantityItems("H_demag", "airbox")).toEqual([]);
  });

  it("lists Airbox fields the solver has not provided yet as disabled", () => {
    const pending = (id: string, label: string, domain: string) => ({
      capability_state: "unsupported",
      description: label,
      domain,
      id,
      interactive_preview: true,
      label,
      location: "node",
      materializable: false,
      materialization_state: "unavailable",
      n_comp: 3,
      normalization_hint: "max_abs",
      requestable: false,
      shape: "vector_field",
      supports_export: true,
      supports_history: false,
      supports_preview_2d: true,
      supports_preview_3d: true,
      unit: "A/m",
    });
    const quantityCatalog = {
      schema_version: "quantities.v2",
      quantities: [
        pending("H_ex", "Exchange field", "magnetic_only"),
        pending("H_demag", "Demag field", "full_domain"),
        pending("H_eff", "Effective field", "full_domain"),
      ],
    } as unknown as QuantityCatalogResource;

    expect(visualizationQuantityItems("H_eff", "airbox", null, quantityCatalog)).toEqual([
      { disabled: true, label: "Demag field (not available yet)", value: "H_demag" },
      { disabled: true, label: "Effective field (not available yet)", value: "H_eff" },
    ]);

    const zeeman = {
      ...pending("H_ext", "External field", "full_domain"),
      resolved_capability: { reason_code: "quantity_unsupported" },
    };
    expect(
      visualizationQuantityItems("H_ext", "airbox", null, {
        ...quantityCatalog,
        quantities: [zeeman],
      } as unknown as QuantityCatalogResource),
    ).toEqual([
      { disabled: true, label: "External field (not in this study)", value: "H_ext" },
    ]);
  });

  it("keeps a ready target-scoped active quantity selectable without a global catalog entry", () => {
    const targetAvailability = new Map([
      [
        "H_demag",
        {
          adopted: false,
          carrierId: "fixture:airbox",
          generationId: "generation-1",
          materialized: true,
          quantityId: "H_demag",
          reasonCode: null,
          revision: 1,
          scopeId: null,
          scopeKind: "airbox",
          state: "ready" as const,
          supported: true,
          targetId: "airbox",
        },
      ],
    ]);

    expect(
      visualizationQuantityItems(
        "H_demag",
        "airbox",
        null,
        null,
        targetAvailability,
      ),
    ).toEqual([{ label: "H_demag", value: "H_demag" }]);
  });

  it("offers advertised quantities before their field payloads reach the inspector", () => {
    const fieldCatalog = {
      domain_generation_id: "fdm-generation-1",
      quantities: [],
      revision: 3,
    } as FieldCatalogResource;
    const quantityCatalog = {
      schema_version: "quantities.v2",
      quantities: [
        {
          capability_state: "supported",
          description: "Demagnetization field",
          domain: "full_domain",
          id: "H_demag",
          interactive_preview: true,
          label: "Demag field",
          location: "node",
          materializable: true,
          materialization_state: "unmaterialized",
          n_comp: 3,
          normalization_hint: "max_abs",
          publication_state: "interactive",
          renderable: true,
          requestable: true,
          shape: "vector_field",
          solver_capability: "supported",
          supports_export: true,
          supports_history: false,
          supports_preview_2d: true,
          supports_preview_3d: true,
          unit: "A/m",
        },
        {
          capability_state: "supported",
          description: "Demagnetization energy density",
          domain: "magnetic_only",
          id: "eden_demag",
          interactive_preview: true,
          label: "Demag energy density",
          location: "cell",
          materializable: true,
          materialization_state: "unmaterialized",
          n_comp: 1,
          normalization_hint: "signed",
          publication_state: "interactive",
          renderable: true,
          requestable: true,
          shape: "spatial_scalar",
          solver_capability: "supported",
          supports_export: true,
          supports_history: false,
          supports_preview_2d: true,
          supports_preview_3d: true,
          unit: "J/m³",
        },
      ],
    } as QuantityCatalogResource;

    expect(
      visualizationQuantityItems(
        "H_demag",
        "airbox",
        fieldCatalog,
        quantityCatalog,
      ).map((item) => item.value),
    ).toEqual(["H_demag"]);
    expect(
      visualizationQuantityItems(
        "eden_demag",
        "object",
        fieldCatalog,
        quantityCatalog,
      ).map((item) => item.value),
    ).toEqual(["H_demag", "eden_demag"]);
  });

  it("does not reintroduce magnetic-only fields when capability and field catalogs are merged for Airbox", () => {
    const fieldCatalog = {
      domain_generation_id: "fdm-generation-1",
      quantities: [
        { available: true, domain: "magnetic_only", quantity_id: "m", label: "Magnetization" },
        { available: true, domain: "full_domain", quantity_id: "H_demag", label: "Demag field" },
      ],
      revision: 3,
    } as FieldCatalogResource;
    const quantityCatalog = {
      schema_version: "quantities.v2",
      quantities: [
        {
          capability_state: "supported",
          description: "Magnetization",
          domain: "magnetic_only",
          id: "m",
          interactive_preview: true,
          label: "Magnetization",
          location: "node",
          materializable: true,
          materialization_state: "complete",
          n_comp: 3,
          normalization_hint: "max_abs",
          shape: "vector_field",
          supports_export: true,
          supports_history: false,
          supports_preview_2d: true,
          supports_preview_3d: true,
          unit: "1",
        },
        {
          capability_state: "supported",
          description: "Demagnetization field",
          domain: "full_domain",
          id: "H_demag",
          interactive_preview: true,
          label: "Demag field",
          location: "node",
          materializable: true,
          materialization_state: "complete",
          n_comp: 3,
          normalization_hint: "max_abs",
          shape: "vector_field",
          supports_export: true,
          supports_history: false,
          supports_preview_2d: true,
          supports_preview_3d: true,
          unit: "A/m",
        },
      ],
    } as QuantityCatalogResource;

    expect(
      visualizationQuantityItems("H_demag", "airbox", fieldCatalog, quantityCatalog).map(
        (item) => item.value,
      ),
    ).toEqual(["H_demag"]);
  });

  it("offers only catalog-available full-domain quantities for an Airbox", () => {
    const catalog = {
      domain_generation_id: "fdm-generation-1",
      quantities: [
        { available: true, domain: "magnetic_only", quantity_id: "m", label: "Magnetization" },
        { available: true, domain: "magnetic_only", quantity_id: "H_ex", label: "Exchange field" },
        { available: true, domain: "full_domain", quantity_id: "H_demag", label: "Demag field" },
        { available: true, domain: "full_domain", quantity_id: "H_ext", label: "External field" },
        { available: true, domain: "full_domain", quantity_id: "H_eff", label: "Effective field" },
        { available: true, domain: "magnetic_only", quantity_id: "H_ant", label: "Antenna field" },
        { available: true, domain: "full_domain", quantity_id: "H_oe", label: "Oersted field" },
        { available: true, domain: "magnetic_only", quantity_id: "eden_demag", label: "Demag energy" },
        { available: false, domain: "magnetic_only", quantity_id: "H_drive", label: "Drive field" },
      ],
      revision: 3,
    } as FieldCatalogResource;

    expect(
      visualizationQuantityItems("H_demag", "airbox", catalog).map(
        (item) => item.value,
      ),
    ).toEqual(["H_demag", "H_ext", "H_eff", "H_oe"]);
    expect(fieldCatalogQuantityAvailable(catalog, "H_ant")).toBe(true);
    expect(fieldCatalogQuantityAvailable(catalog, "H_drive")).toBe(false);
  });

  it("filters quantity options by the realized field catalog", () => {
    const catalog = {
      domain_generation_id: "fdm-generation-1",
      quantities: [
        {
          available: true,
          quantity_id: "m",
          label: "Magnetization",
        },
      ],
      revision: 3,
    } as FieldCatalogResource;

    expect(
      visualizationQuantityItems("m", "object", catalog).map(
        (item) => item.value,
      ),
    ).toEqual(["m"]);
    expect(
      visualizationQuantityItems("H_demag", "object", catalog),
    ).toEqual([
      { disabled: true, label: "Unavailable / H_demag", value: "H_demag" },
      { label: "Magnetization", value: "m" },
    ]);
    expect(fieldCatalogQuantityAvailable(catalog, "m")).toBe(true);
    expect(fieldCatalogQuantityAvailable(catalog, "H_demag")).toBe(false);
    expect(fieldCatalogQuantityAvailable(null, "H_demag")).toBe(true);
  });

  it("keeps object magnetization while omitting it completely from the Airbox list", () => {
    const catalog = {
      domain_generation_id: "fdm-generation-1",
      quantities: [
        { available: true, ui_exposed: true, kind: "vector_field", location: "node", domain: "magnetic_only", quantity_id: "m", label: "Magnetization", unit: "1" },
        { available: true, ui_exposed: true, kind: "vector_field", location: "node", domain: "full_domain", quantity_id: "H_demag", label: "Demag field", unit: "A/m" },
      ],
      revision: 3,
    } as FieldCatalogResource;

    expect(
      visualizationQuantityItems("m", "object", catalog).map((item) => item.value),
    ).toEqual(["m", "H_demag"]);
    expect(visualizationQuantityItems("m", "airbox", catalog)).toEqual([
      { label: "Demag field", value: "H_demag" },
    ]);
  });

  it("switches scalar material quantities to colormap surface coloring", () => {
    expect(
      quantitySourcePatch(
        {
          ...DEFAULT_OBJECT_VISUALIZATION,
          tensorProjection: "spin_flow_z",
          surfaceColorSource: "orientation",
        },
        "material_ms",
      ),
    ).toEqual({
      tensorProjection: null,
      activeQuantityId: "mat_ms",
      surfaceColorSource: "colormap",
    });
  });

  it("limits surface color source options to scalar colormap for scalar quantities", () => {
    expect(resolveSurfaceColorSourceItems("mat_ms").map((item) => item.value)).toEqual([
      "colormap",
    ]);
    expect(resolveSurfaceColorSourceItems("m").map((item) => item.value)).toEqual(
      SURFACE_COLOR_SOURCE_ITEMS.map((item) => item.value),
    );
  });

  it("maps data-driven surface color modes to field metadata components", () => {
    expect(surfaceColorSourceFieldMetaComponent("component_x", "m")).toBe("x");
    expect(surfaceColorSourceFieldMetaComponent("component_y", "m")).toBe("y");
    expect(surfaceColorSourceFieldMetaComponent("component_z", "m")).toBe("z");
    expect(surfaceColorSourceFieldMetaComponent("magnitude", "m")).toBe("magnitude");
    expect(surfaceColorSourceFieldMetaComponent("colormap", "m")).toBe("magnitude");
    expect(surfaceColorSourceFieldMetaComponent("colormap", "mat_ms")).toBeNull();
    expect(surfaceColorSourceFieldMetaComponent("orientation", "m")).toBeUndefined();
    expect(surfaceColorSourceFieldMetaComponent("solid", "m")).toBeUndefined();
  });

  it("formats scalar colorbar values with physical units when available", () => {
    expect(formatScalarColorbarValueWithUnit(1250, "A/m")).toBe("1250 A/m");
    expect(formatScalarColorbarValueWithUnit(2.5e-4, "J/m³")).toBe("0.00025 J/m³");
    expect(formatScalarColorbarValueWithUnit(0.25, "1")).toBe("0.25");
    expect(formatScalarColorbarValueWithUnit(0.25, "")).toBe("0.25");
  });

  it("formats A/m magnetic colorbar limits as equivalent tesla values on request", () => {
    expect(
      formatScalarColorbarValueWithDisplayUnit(1_000_000, "A/m", "T"),
    ).toBe("1.257 T");
    expect(
      formatScalarColorbarValueWithDisplayUnit(1_000_000, "A/m", "A/m"),
    ).toBe("1000000 A/m");
    expect(
      formatScalarColorbarValueWithDisplayUnit(0.25, "1", "T"),
    ).toBe("0.25");
  });

  it("shows inspector colorbars only for numeric surface color modes", () => {
    expect(shouldShowSurfaceFieldColorbar("component_x", "m")).toBe(true);
    expect(shouldShowSurfaceFieldColorbar("magnitude", "m")).toBe(true);
    expect(shouldShowSurfaceFieldColorbar("colormap", "mat_ms")).toBe(true);
    expect(
      shouldShowSurfaceFieldColorbar(
        "magnitude",
        "analysis:frequency-response:frequency-0002",
      ),
    ).toBe(false);
    expect(
      shouldShowSurfaceFieldColorbar(
        "magnitude",
        "analysis:eigen:sample-0000:mode-0002",
      ),
    ).toBe(false);
    expect(shouldShowSurfaceFieldColorbar("orientation", "m")).toBe(false);
    expect(shouldShowSurfaceFieldColorbar("solid", "m")).toBe(false);
  });

  it("shows vector colorbars only for numeric component color modes", () => {
    expect(vectorColorModeFieldMetaComponent("x", "m")).toBe("x");
    expect(vectorColorModeFieldMetaComponent("y", "H_eff")).toBe("y");
    expect(vectorColorModeFieldMetaComponent("z", "H_demag")).toBe("z");
    expect(vectorColorModeFieldMetaComponent("magnitude", "m")).toBe("magnitude");
    expect(vectorColorModeFieldMetaComponent("orientation", "m")).toBeUndefined();
    expect(vectorColorModeFieldMetaComponent("monochrome", "m")).toBeUndefined();
    expect(shouldShowVectorFieldColorbar("x", "m")).toBe(true);
    expect(shouldShowVectorFieldColorbar("magnitude", "H_demag")).toBe(true);
    expect(shouldShowVectorFieldColorbar("orientation", "m")).toBe(false);
    expect(shouldShowVectorFieldColorbar("monochrome", "m")).toBe(false);
    expect(
      shouldShowVectorFieldColorbar(
        "x",
        "analysis:eigen:sample-0000:mode-0002",
      ),
    ).toBe(false);
  });

  it("maps visualization targets to scoped field metadata queries", () => {
    expect(
      fieldMetaScopeQueryForVisualizationTarget({
        id: "body",
        kind: "object",
        label: "Body",
      }),
    ).toEqual({ scope_id: "body", scope_kind: "object" });
    expect(
      fieldMetaScopeQueryForVisualizationTarget({
        id: "object:permalloy_layer",
        kind: "object",
        label: "Permalloy layer",
      }),
    ).toEqual({ scope_id: "permalloy_layer", scope_kind: "object" });
    expect(
      fieldMetaScopeQueryForVisualizationTarget({
        id: "part:body",
        kind: "part",
        label: "Body part",
      }),
    ).toEqual({ scope_id: "part:body", scope_kind: "part" });
    expect(
      fieldMetaScopeQueryForVisualizationTarget(
        {
          id: "airbox",
          kind: "airbox",
          label: "Airbox",
        },
        undefined,
        { scopeId: "airbox", scopeKind: "airbox" },
      ),
    ).toEqual({ scope_id: "airbox", scope_kind: "airbox" });
    expect(
      fieldMetaScopeQueryForVisualizationTarget({
        id: "fdm-domain",
        kind: "fdm-domain",
        label: "FDM domain",
      }),
    ).toEqual({ scope_id: null, scope_kind: null });
    // The Explorer identity is stable (`layer_id`) and may differ from the
    // runtime magnet name.  The API resolves this opaque layer scope against
    // the native multilayer layout; the UI must not substitute the label.
    expect(
      fieldMetaScopeQueryForVisualizationTarget({
        id: "fdm-native-layer:layer%3Abottom",
        kind: "fdm-native-layer",
        label: "bottom",
      }),
    ).toEqual({ scope_id: "layer:bottom", scope_kind: "layer" });
    expect(
      fieldMetaScopeQueryForVisualizationTarget({
        id: "region-a",
        kind: "region",
        label: "Region A",
      }),
    ).toEqual({ scope_id: null, scope_kind: null });
    expect(
      fieldMetaScopeQueryForVisualizationTarget(
        {
          id: "region:film:film%3Acore",
          kind: "region",
          label: "Core",
        },
        {
          kind: "mesh-parts",
          objectId: "film",
          partIds: ["part:film:core"],
          regionId: "film:core",
        },
      ),
    ).toEqual({ scope_id: "part:film:core", scope_kind: "part" });
    expect(
      fieldMetaScopeQueryForVisualizationTarget(
        {
          id: "region:film:film%3Acore",
          kind: "region",
          label: "Core",
        },
        {
          kind: "mesh-parts",
          objectId: "film",
          partIds: ["part:film:core", "part:film:shell"],
          regionId: "film:core",
        },
      ),
    ).toEqual({ scope_id: null, scope_kind: null });
  });

  it("describes region field carrier capability without confusing overlays with textures", () => {
    expect(
      regionVisualizationFieldWarning({
        kind: "mesh-parts",
        objectId: "film",
        partIds: ["part:film:core"],
        regionId: "film:core",
      }),
    ).toBeNull();
    expect(
      regionVisualizationCarrierSupportsFieldMeta({
        kind: "mesh-parts",
        objectId: "film",
        partIds: ["part:film:core"],
        regionId: "film:core",
      }),
    ).toBe(true);
    expect(
      regionVisualizationFieldWarning({
        kind: "mesh-parts",
        objectId: "film",
        partIds: ["part:film:core", "part:film:shell"],
        regionId: "film:core",
      }),
    ).toContain("Scoped colorbar statistics");
    expect(
      regionVisualizationCarrierSupportsFieldMeta({
        kind: "mesh-parts",
        objectId: "film",
        partIds: ["part:film:core", "part:film:shell"],
        regionId: "film:core",
      }),
    ).toBe(false);
    expect(
      regionVisualizationFieldWarning({
        kind: "membership",
        objectId: "film",
        regionId: "film:shell",
        syntheticPartId: "membership:film:film%3Ashell",
      }),
    ).toContain("diagnostic");
    expect(
      regionVisualizationFieldWarning({
        kind: "unavailable",
        reason: "No mesh manifest regions are available.",
      }),
    ).toContain("Physical field coloring");
  });

  it("maps both FDM and FEM Airbox selections to the canonical Airbox target", () => {
    const fdmSelection = {
      kind: "mesh.grid.universe-outside-support",
      label: "Airbox",
      moduleSource: "inspector",
      nodeId: "model:airbox:visualization",
      objectId: null,
      ref: {
        kind: "mesh.grid.universe-outside-support",
        nodeId: "model:airbox:visualization",
        scope: "universe-outside-support",
        type: "fdm-domain",
        visualizationTargetId: "fdm-universe-outside-support",
      },
    } as const;
    const fdmTarget = resolveVisualizationTargetFromSelection(fdmSelection);
    expect(fdmTarget).toEqual({ id: "airbox", kind: "airbox", label: "Airbox" });
    expect(
      resolveObjectVisualizationTargetForLane({
        lane: "fdm",
        selection: fdmSelection,
        selectionTarget: fdmTarget,
      }),
    ).toEqual(fdmTarget);

    const femSelection = {
      kind: "airbox.visualization",
      label: "Airbox",
      moduleSource: "inspector",
      nodeId: "model:airbox:visualization",
      objectId: null,
      ref: {
        kind: "airbox.visualization",
        nodeId: "model:airbox:visualization",
        type: "airbox",
        visualizationTargetId: "airbox",
      },
    } as const;
    const femTarget = resolveVisualizationTargetFromSelection(femSelection);
    expect(femTarget).toEqual({
      id: "airbox",
      kind: "airbox",
      label: "Airbox",
    });
    expect(
      resolveObjectVisualizationTargetForLane({
        lane: "fem",
        selection: femSelection,
        selectionTarget: femTarget,
      }),
    ).toEqual(femTarget);
  });

  it("keeps an FDM region selection on its owner-scoped visualization target", () => {
    const selection = {
      kind: "mesh.grid.region",
      label: "Core",
      moduleSource: "inspector",
      nodeId: "model:mesh:region:core",
      objectId: "film",
      ref: {
        kind: "mesh.grid.region",
        nodeId: "model:mesh:region:core",
        objectId: "film",
        regionId: "core",
        scope: "region",
        type: "fdm-domain",
        visualizationTargetId: "region:film:core",
      },
    } as const;
    const selectionTarget = resolveVisualizationTargetFromSelection(selection);

    expect(selectionTarget).toEqual({
      id: "region:film:core",
      kind: "region",
      label: "Core",
    });
    expect(
      resolveObjectVisualizationTargetForLane({
        lane: "fdm",
        selection,
        selectionTarget,
      }),
    ).toEqual(selectionTarget);
  });

  it("labels region override state as inherited until a local override exists", () => {
    expect(
      visualizationOverrideStateLabel({
        hasOverride: false,
        targetKind: "region",
      }),
    ).toBe("Inherited from parent");
    expect(
      visualizationOverrideStateLabel({
        hasOverride: true,
        targetKind: "region",
      }),
    ).toBe("Overridden locally");
    expect(visualizationResetActionLabel("region")).toBe("Reset to parent");
    expect(visualizationResetActionLabel("object")).toBe("Reset display");
  });

  it("keeps geometry-only parts scoped to the backend registry target", () => {
    expect(
      resolveObjectVisualizationPanelTarget({
        part: {
          geometry_id: "projection-film",
          id: "part-film",
          object_id: null,
        } as MeshPart,
        sceneObjectIds: new Set(),
        visualizationState: {
          targets: {
            airbox: {},
            objects: [],
            parts: [{ scope: "part", scope_id: "part-film" }],
          },
        } as never,
      }),
    ).toMatchObject({ id: "part-film", kind: "part" });
  });

  it("keeps a selected mesh part scoped to the part while its manifest is unavailable", () => {
    expect(
      resolveObjectVisualizationPanelSelectionTarget({
        selectedMeshPart: null,
        selection: {
          kind: "mesh-part",
          label: "Film mesh",
          nodeId: "part-film",
          objectId: "projection-film",
          ref: {
            kind: "mesh-part",
            nodeId: "part-film",
            objectId: "projection-film",
            type: "mesh-part",
            visualizationTargetId: "mesh-part:part-film",
          },
        } as never,
        selectionTarget: { id: "object:projection-film", kind: "object" },
        sceneObjectIds: new Set(),
        visualizationState: null,
      }),
    ).toMatchObject({ id: "part-film", kind: "part" });
  });

  it("uses the semantic target id rather than an Explorer node id when an orphan manifest is unavailable", () => {
    expect(
      resolveObjectVisualizationPanelSelectionTarget({
        selectedMeshPart: null,
        selection: {
          kind: "mesh-part",
          label: "Recovered volume",
          nodeId: "model:mesh:unassigned:part%3Aorphan",
          objectId: null,
          ref: {
            carrierPartId: "part:orphan",
            kind: "mesh-part",
            nodeId: "model:mesh:unassigned:part%3Aorphan",
            objectId: null,
            type: "mesh-part",
            visualizationTargetId: "part:orphan",
          },
        } as never,
        selectionTarget: { id: "part:orphan", kind: "part" },
        sceneObjectIds: new Set(),
        visualizationState: null,
      }),
    ).toMatchObject({ id: "part:orphan", kind: "part" });
  });

  it("maps a selected degraded object-segment carrier back to its object target", () => {
    expect(
      resolveObjectVisualizationPanelSelectionTarget({
        selectedMeshPart: {
          carrierKind: "object-segment",
          fieldCapable: false,
          id: "segment:projection-film:0",
          label: "projection-film",
          object_id: "projection-film",
          role: "magnetic",
        } as never,
        selection: {
          kind: "mesh-part",
          label: "Projection film fallback",
          nodeId: "segment:projection-film:0",
          objectId: "projection-film",
          ref: {
            kind: "mesh-part",
            nodeId: "segment:projection-film:0",
            objectId: "projection-film",
            type: "mesh-part",
          },
        } as never,
        selectionTarget: { id: "segment:projection-film:0", kind: "part" },
        sceneObjectIds: new Set(["projection-film"]),
        visualizationState: null,
      }),
    ).toMatchObject({ id: "object:projection-film", kind: "object" });
  });

  it("keeps a part-vector patch until the backend returns the matching override", () => {
    const controller = new ObjectVisualizationController();
    const queuedPatches: unknown[] = [];
    const state = {
      revision: 7,
      overrides: [],
      targets: {
        airbox: {},
        objects: [],
        parts: [
          {
            scope: "part",
            scope_id: "part-film",
            settings: { vectors_visible: true },
          },
        ],
      },
    };

    const target = queuePartVectorVisibilityPatch({
      controller,
      part: { id: "part-film", object_id: "projection-film" } as MeshPart,
      sceneObjectIds: new Set(["projection-film"]),
      state: state as never,
      sync: { queuePatch: (patch) => { queuedPatches.push(patch); return { transactionId: "test-part" }; } },
      visible: false,
    });

    expect(target).toMatchObject({ id: "part-film", kind: "part" });
    expect(queuedPatches).toEqual([
      {
        overrides: [
          {
            display: { vectors: { visible: false } },
            scope: "part",
            scope_id: "part-film",
          },
        ],
      },
    ]);
    expect(
      resolveTargetVisualization({
        snapshot: controller.getSnapshot(),
        target,
        visualizationState: state as never,
      }).settings.vectorsVisible,
    ).toBe(false);

    const acknowledgedState = {
      ...state,
      revision: 8,
      overrides: [
        {
          display: { vectors: { visible: false } },
          scope: "part",
          scope_id: "part-film",
        },
      ],
      targets: {
        ...state.targets,
        parts: state.targets.parts.map((entry) => ({
          ...entry,
          settings: { ...entry.settings, vectors_visible: false },
        })),
      },
    };
    controller.acknowledgePendingTargetPatches(acknowledgedState as never);
    expect(
      resolveTargetVisualization({
        snapshot: controller.getSnapshot(),
        target,
        visualizationState: acknowledgedState as never,
      }).settings.vectorsVisible,
    ).toBe(false);
    expect(controller.getSnapshot().pendingOverrides).toEqual({});
  });

  it("builds scalar palette patches for the visualization quantity colormap", () => {
    expect(scalarColorPalettePatch("inferno")).toEqual({
      scalarColorPalette: "inferno",
    });
    expect(scalarColorPalettePatch("unknown")).toEqual({
      scalarColorPalette: "viridis",
    });
  });

  it("clears stale scalar colormap mode when switching back to vector quantities", () => {
    expect(
      quantitySourcePatch(
        {
          ...DEFAULT_OBJECT_VISUALIZATION,
          tensorProjection: "spin_flow_z",
          surfaceColorSource: "colormap",
          vectorColorMode: "orientation",
        },
        "H_eff",
      ),
    ).toEqual({
      tensorProjection: null,
      activeQuantityId: "H_eff",
      surfaceColorSource: "orientation",
    });
  });

  it("preserves explicit vector component coloring when switching vector quantities", () => {
    expect(
      quantitySourcePatch(
        {
          ...DEFAULT_OBJECT_VISUALIZATION,
          tensorProjection: "spin_flow_z",
          surfaceColorSource: "component_z",
          vectorColorMode: "orientation",
        },
        "H_demag",
      ),
    ).toEqual({
      tensorProjection: null,
      activeQuantityId: "H_demag",
    });
  });

  it("uses the shared freshness resolver for region visualization", () => {
    const scene = { objects: [{ id: "film", tags: ["mesh:ready"] }], revision: 12 };
    const staleManifest = {
      mesh_parts: [{ object_id: "film" }],
      source_scene_revision: 11,
    };

    expect(
      resolveObjectVisualizationPanelTopologyFreshness({
        manifest: staleManifest,
        scene,
        targetKind: "region",
      }),
    ).toBe("stale");
    expect(
      resolveObjectVisualizationPanelTopologyFreshness({
        manifest: staleManifest,
        scene,
        targetKind: "object",
      }),
    ).toBe("stale");
  });

  it("scopes panel freshness to the selected object", () => {
    expect(
      resolveObjectVisualizationPanelTopologyFreshness({
        manifest: {
          mesh_parts: [{ object_id: "film" }],
          revision: 4,
        },
        scene: {
          objects: [
            { id: "film", visible: true },
            { id: "antenna", visible: true },
          ],
          revision: 4,
        },
        targetKind: "object",
        targetObjectId: "object:film",
      }),
    ).toBe("current");
  });

  it("does not load the field catalog on object selection until surface coloring requests it", () => {
    expect(
      shouldLoadObjectVisualizationFieldCatalog({
        requested: false,
        surfaceColorSource: "orientation",
        targetActive: true,
      }),
    ).toBe(false);
    expect(
      shouldLoadObjectVisualizationFieldCatalog({
        requested: true,
        surfaceColorSource: "orientation",
        targetActive: true,
      }),
    ).toBe(true);
    expect(
      shouldLoadObjectVisualizationFieldCatalog({
        requested: true,
        surfaceColorSource: "solid",
        targetActive: true,
      }),
    ).toBe(false);
    expect(
      shouldLoadObjectVisualizationFieldCatalog({
        requested: true,
        surfaceColorSource: "orientation",
        targetActive: false,
      }),
    ).toBe(false);
  });

  it("loads the field catalog for airbox vectors even when surface coloring is solid", () => {
    expect(
      shouldLoadObjectVisualizationFieldCatalog({
        requested: true,
        surfaceColorSource: "solid",
        targetActive: true,
        vectorsVisible: true,
      }),
    ).toBe(true);
  });

  it("keeps color picker input compatible with CSS token defaults", () => {
    expect(colorPickerInputValue("#00ffaa")).toBe("#00ffaa");
    expect(colorPickerInputValue("#00FFAA")).toBe("#00FFAA");
    expect(colorPickerInputValue("#babbf1")).toBe("#babbf1");
    expect(colorPickerInputValue("var(--fm-any-token)")).toBe("#ffffff");
  });

  it("turns a surface color picker value into a visible solid-color patch", () => {
    expect(surfaceSolidColorPatch("#00ffaa")).toEqual({
      shaderMonoColor: "#00ffaa",
      surfaceColorSource: "solid",
    });
  });

  it("uses one display mode as the source of truth for drawable passes", () => {
    expect(renderModeDisplayPatch("off")).toEqual({
      pointsVisible: false,
      shaderVisible: false,
      wireframeVisible: false,
    });
    expect(resolveVisualizationDisplayMode({
      ...DEFAULT_OBJECT_VISUALIZATION,
      pointsVisible: false,
      shaderVisible: false,
      wireframeVisible: false,
    })).toBe("off");
    expect(renderModeDisplayPatch("off")).not.toHaveProperty("vectorsVisible");
  });

  it("preserves a hidden target while computing pass-only patches", () => {
    const hiddenRegionSettings = {
      ...DEFAULT_OBJECT_VISUALIZATION,
      boundsVisible: false,
      pointsVisible: false,
      primitiveVisible: false,
      shaderVisible: false,
      vectorsVisible: false,
      visible: false,
      wireframeVisible: false,
    };

    expect(
      displayPassTogglePatch(hiddenRegionSettings, "boundsVisible"),
    ).toEqual({ boundsVisible: true });
    expect(renderModeDisplayPatch("points")).toMatchObject({
      pointsVisible: true,
    });
    expect(renderModeDisplayPatch("points")).not.toHaveProperty("visible");
  });

  it("restores configured passes after a hidden target becomes visible", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "object:free-layer", kind: "object" as const };
    controller.patchTarget(target, {
      visible: false,
      wireframeVisible: true,
    });

    const hidden = resolveTargetVisualization({
      snapshot: controller.getSnapshot(),
      target,
    });
    expect(hidden.settings).toMatchObject({ visible: false, wireframeVisible: true });
    expect(hidden.effectiveSettings.wireframeVisible).toBe(false);

    controller.patchTarget(target, { visible: true });
    expect(
      resolveTargetVisualization({ snapshot: controller.getSnapshot(), target })
        .effectiveSettings,
    ).toMatchObject({ visible: true, wireframeVisible: true });
  });

  it("keeps display passes unchanged when selecting Full geometry scope", () => {
    expect(
      geometryScopeDisplayPatch(
        {
          ...DEFAULT_OBJECT_VISUALIZATION,
          pointsVisible: false,
          renderMode: "surface",
          shaderVisible: true,
          wireframeVisible: false,
        },
        "full",
      ),
    ).toEqual({ geometryScope: "full" });
  });

  it("keeps Full geometry scope scoped-only when a volume-capable pass is already active", () => {
    expect(
      geometryScopeDisplayPatch(
        {
          ...DEFAULT_OBJECT_VISUALIZATION,
          renderMode: "wireframe",
          shaderVisible: false,
          wireframeVisible: true,
        },
        "full",
      ),
    ).toEqual({ geometryScope: "full" });
  });

  it("builds pass-specific sections for a visible object target", () => {
    const sections = buildVisualizationPanelSections({
      lane: "fem",
      effectiveSettings: resolveEffectiveVisualizationSettings(
        DEFAULT_OBJECT_VISUALIZATION,
      ),
      settings: DEFAULT_OBJECT_VISUALIZATION,
      target: { id: "film", kind: "object" },
    });

    expect(sections.map((section) => section.id)).toEqual([
      "display-passes",
      "quantity-source",
      "surface-coloring",
      "points",
      "wireframe",
      "wireframe-mesh",
      "vectors",
      "geometry-scope",
      "overrides",
    ]);
    expect(sections.find((section) => section.id === "surface-coloring"))
      .toMatchObject({
        disabled: false,
        fields: expect.arrayContaining([
          expect.objectContaining({ id: "surfaceColorSource" }),
          expect.objectContaining({ id: "shaderMonoColor" }),
          expect.objectContaining({
            id: "surfaceOpacityPercent",
            label: "Surface opacity",
          }),
        ]),
      });
    expect(sections.find((section) => section.id === "quantity-source"))
      .toMatchObject({
        disabled: false,
        fields: [expect.objectContaining({ id: "activeQuantityId" })],
      });
  });

  it("exposes points, wireframe, quantity, and vector controls for the FDM Airbox target", () => {
    const sections = buildVisualizationPanelSections({
      effectiveSettings: resolveEffectiveVisualizationSettings(
        DEFAULT_FDM_UNIVERSE_OUTSIDE_SUPPORT_VISUALIZATION,
      ),
      settings: DEFAULT_FDM_UNIVERSE_OUTSIDE_SUPPORT_VISUALIZATION,
      target: {
        id: "fdm-universe-outside-support",
        kind: "fdm-domain",
      },
    });

    expect(sections.map((section) => section.id)).toEqual([
      "display-passes",
      "quantity-source",
      "points",
      "wireframe",
      "vectors",
      "overrides",
    ]);
    expect(sections.map((section) => section.id)).not.toEqual(
      expect.arrayContaining(["surface-coloring", "points", "geometry-scope"]),
    );
    expect(sections.find((section) => section.id === "vectors")?.fields).not.toEqual(
      expect.arrayContaining([expect.objectContaining({ id: "geometryScope" })]),
    );
    expect(sections.find((section) => section.id === "display-passes")?.fields).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ id: "visible" }),
        expect.objectContaining({ id: "boundsVisible" }),
      ]),
    );
  });

  it("offers wireframe mesh scope only for the FEM lane", () => {
    const base = {
      effectiveSettings: resolveEffectiveVisualizationSettings(
        DEFAULT_OBJECT_VISUALIZATION,
      ),
      settings: DEFAULT_OBJECT_VISUALIZATION,
      target: { id: "film", kind: "object" as const },
    };

    expect(
      buildVisualizationPanelSections({ ...base, lane: "fem" }).map(
        (section) => section.id,
      ),
    ).toContain("wireframe-mesh");
    expect(
      buildVisualizationPanelSections({ ...base, lane: "fdm" }).map(
        (section) => section.id,
      ),
    ).not.toContain("wireframe-mesh");
    expect(
      buildVisualizationPanelSections({ ...base, lane: "unresolved" }).map(
        (section) => section.id,
      ),
    ).not.toContain("wireframe-mesh");
  });

  it("does not expose unsupported surface-offset controls for the FDM Airbox target", () => {
    const sections = buildVisualizationPanelSections({
      effectiveSettings: resolveEffectiveVisualizationSettings(
        DEFAULT_FDM_UNIVERSE_OUTSIDE_SUPPORT_VISUALIZATION,
      ),
      settings: DEFAULT_FDM_UNIVERSE_OUTSIDE_SUPPORT_VISUALIZATION,
      target: {
        id: "fdm-universe-outside-support",
        kind: "fdm-domain",
      },
    });

    const vectorFieldIds = sections
      .find((section) => section.id === "vectors")
      ?.fields.map((field) => field.id);
    expect(vectorFieldIds).not.toEqual(
      expect.arrayContaining([
        "vectorSurfaceOffsetEnabled",
        "vectorSurfaceOffsetScale",
      ]),
    );
  });

  it("marks pass-specific controls inactive while preserving configured values", () => {
    const hidden = {
      ...DEFAULT_OBJECT_VISUALIZATION,
      vectorsVisible: true,
      visible: false,
    };
    const sections = buildVisualizationPanelSections({
      effectiveSettings: resolveEffectiveVisualizationSettings(hidden),
      settings: hidden,
    });

    expect(sections.find((section) => section.id === "surface-coloring"))
      .toMatchObject({ disabled: true });
    expect(sections.find((section) => section.id === "vectors"))
      .toMatchObject({ disabled: true });
  });

  it("keeps object vector controls active when the target inherits global vector visibility", () => {
    const visualization = new ObjectVisualizationController();
    const resolved = resolveTargetVisualization({
      snapshot: visualization.getSnapshot(),
      target: {
        id: "free-layer",
        kind: "object",
        label: "Free layer",
      },
      visualizationState: {
        layers: {
          vectors: {
            density: 512,
            domain: "full_domain",
            visible: true,
          },
        },
        revision: 11,
        vector_glyphs: true,
      } as never,
    });
    const sections = buildVisualizationPanelSections({
      effectiveSettings: resolved.effectiveSettings,
      settings: resolved.settings,
    });

    expect(resolved.settings.vectorsVisible).toBe(true);
    expect(sections.find((section) => section.id === "vectors")).toMatchObject({
      disabled: false,
    });
  });

  it("shows primitive display toggle only when primitive fallback can render", () => {
    expect(shouldShowPrimitiveDisplayToggle("geometry", "object", null)).toBe(true);
    expect(shouldShowPrimitiveDisplayToggle("geometry", "object", "unknown")).toBe(true);
    expect(shouldShowPrimitiveDisplayToggle("geometry", "object", "stale")).toBe(true);
    expect(shouldShowPrimitiveDisplayToggle("geometry", "object", "current")).toBe(false);
    expect(shouldShowPrimitiveDisplayToggle("study", "object", "stale")).toBe(false);
    expect(shouldShowPrimitiveDisplayToggle("results", "object", "unknown")).toBe(false);
    expect(shouldShowPrimitiveDisplayToggle("geometry", "part", "stale")).toBe(false);
    expect(shouldShowPrimitiveDisplayToggle("geometry", "airbox", null)).toBe(false);
  });

  it("keeps surface vector and wireframe fields addressable by target setting keys", () => {
    const sections = buildVisualizationPanelSections({
      effectiveSettings: resolveEffectiveVisualizationSettings(
        DEFAULT_OBJECT_VISUALIZATION,
      ),
      settings: DEFAULT_OBJECT_VISUALIZATION,
    });
    const fieldIds = sections.flatMap((section) =>
      section.fields.map((field) => field.id),
    );

    expect(fieldIds).toEqual(expect.arrayContaining([
      "surfaceColorSource",
      "activeQuantityId",
      "shaderMonoColor",
      "pointColor",
      "wireframeColor",
      "wireframeOpacityPercent",
      "vectorColorMode",
      "vectorMonoColor",
      "vectorAlphaPercent",
      "vectorThickness",
      "vectorSurfaceOffsetEnabled",
      "vectorSurfaceOffsetScale",
    ]));
  });

  it("scales the airbox arrow budget to the air-only node count", () => {
    const meshParts: MeshPart[] = [
      meshPart({
        id: "part:__air__",
        label: "Airbox",
        node_count: 16_940,
        node_indices: Array.from({ length: 16_940 }, (_, index) => index),
        role: "carrier",
      }),
      meshPart({
        id: "arch_waveguide",
        label: "Arch",
        node_count: 6_354,
        node_indices: Array.from({ length: 6_354 }, (_, index) => index),
        role: "magnetic",
      }),
    ];

    expect(
      resolveVisualizationVectorBudgetRange({
        meshParts,
        target: { id: "airbox", kind: "airbox" },
      }),
    ).toEqual({
      anchorKind: "node",
      availableNodeCount: 10_586,
      exact: true,
      max: 10_586,
      min: 0,
      step: 1,
    });
  });

  it("preserves an exact zero budget when magnetic membership covers the Airbox carrier", () => {
    const sharedNodes = [0, 1, 2, 3];
    const meshParts: MeshPart[] = [
      meshPart({
        id: "part:__air__",
        label: "Airbox",
        node_count: sharedNodes.length,
        node_indices: sharedNodes,
        role: "carrier",
      }),
      meshPart({
        id: "magnet",
        label: "Magnet",
        node_count: sharedNodes.length,
        node_indices: sharedNodes,
        role: "magnetic",
      }),
    ];

    expect(
      resolveVisualizationVectorBudgetRange({
        meshParts,
        target: { id: "airbox", kind: "airbox" },
      }),
    ).toEqual({
      anchorKind: "node",
      availableNodeCount: 0,
      exact: true,
      max: 0,
      min: 0,
      step: 1,
    });
  });

  it("scales object and part arrow budgets to their mesh node counts", () => {
    const meshParts: MeshPart[] = [
      meshPart({
        geometry_id: "arch_waveguide_geom",
        id: "part:arch_waveguide_geom",
        label: "Arch",
        node_count: 34229,
        object_id: "arch_waveguide_geom",
        role: "object",
      }),
      meshPart({
        id: "cap",
        label: "Cap",
        node_count: 912,
        role: "object",
      }),
    ];

    expect(
      resolveVisualizationVectorBudgetRange({
        meshParts,
        target: { id: "arch_waveguide", kind: "object" },
      }),
    ).toMatchObject({
      availableNodeCount: 34229,
      exact: true,
      max: 34229,
    });
    expect(
      resolveVisualizationVectorBudgetRange({
        meshParts,
        target: { id: "cap", kind: "part" },
      }),
    ).toMatchObject({
      availableNodeCount: 912,
      exact: true,
      max: 912,
    });
  });

  it("counts shared FEM target anchors as a union for full and surface scopes", () => {
    const meshParts: MeshPart[] = [
      meshPart({
        id: "part:film:a",
        label: "Film A",
        node_count: 100,
        node_indices: Array.from({ length: 100 }, (_, index) => index),
        object_id: "film",
        role: "object",
        surface_node_indices: [0, 1, 2, 3],
      }),
      meshPart({
        id: "part:film:b",
        label: "Film B",
        node_count: 100,
        node_indices: Array.from({ length: 100 }, (_, index) => index + 90),
        object_id: "film",
        role: "object",
        surface_node_indices: [3, 4, 5],
      }),
    ];

    expect(
      resolveVisualizationVectorBudgetRange({
        meshParts,
        target: { id: "film", kind: "object" },
      }),
    ).toMatchObject({
      anchorKind: "node",
      availableNodeCount: 190,
      exact: true,
    });
    expect(
      resolveVisualizationVectorBudgetRange({
        geometryScope: "surface",
        meshParts,
        target: { id: "film", kind: "object" },
      }),
    ).toMatchObject({
      anchorKind: "node",
      availableNodeCount: 6,
      exact: true,
    });
  });

  it("scales region arrow budgets to mesh parts with encoded region target ids", () => {
    const meshParts: MeshPart[] = [
      meshPart({
        geometry_id: "hole_refinement",
        id: "part:permalloy_box:hole_refinement",
        label: "Hole refinement",
        node_count: 512,
        object_id: "permalloy_box",
        role: "object",
      }),
      meshPart({
        geometry_id: "permalloy_box_geom",
        id: "part:permalloy_box",
        label: "Permalloy box",
        node_count: 2048,
        object_id: "permalloy_box",
        role: "object",
      }),
    ];

    expect(
      resolveVisualizationVectorBudgetRange({
        meshParts,
        target: {
          id: "region:permalloy_box:hole_refinement",
          kind: "region",
        },
      }),
    ).toMatchObject({
      availableNodeCount: 512,
      exact: true,
      max: 512,
    });
  });

  it("scales region arrow budgets when region ids are URL-encoded", () => {
    const meshParts: MeshPart[] = [
      meshPart({
        geometry_id: "film:core",
        id: "part:film:core",
        label: "Core",
        node_count: 123,
        object_id: "film",
        role: "object",
      }),
    ];

    expect(
      resolveVisualizationVectorBudgetRange({
        meshParts,
        target: {
          id: "region:film:film%3Acore",
          kind: "region",
        },
      }),
    ).toMatchObject({
      availableNodeCount: 123,
      exact: true,
      max: 123,
    });
  });

  it("uses manifest region mesh parts before region id aliases for arrow budgets", () => {
    const meshParts: MeshPart[] = [
      meshPart({
        geometry_id: "film:core",
        id: "part:film:alias-core",
        label: "Alias core",
        node_count: 123,
        object_id: "film",
        role: "object",
      }),
      meshPart({
        geometry_id: "realized-core",
        id: "part:film:realized-core",
        label: "Realized core",
        node_count: 456,
        object_id: "film",
        role: "object",
      }),
    ];
    const manifestRegions: NonNullable<
      MeshSharedDomainManifestResource["regions"]
    > = [
      {
        material_ref: "material:film",
        mesh_part_ids: ["part:film:realized-core"],
        name: "Core",
        region_id: "manifest:film:core",
        source_object_ids: ["film"],
        source_region_candidate_id: "film:core",
      },
    ];

    expect(
      resolveVisualizationVectorBudgetRange({
        manifestRegions,
        meshParts,
        target: {
          id: "region:film:film%3Acore",
          kind: "region",
        },
      }),
    ).toMatchObject({
      availableNodeCount: 456,
      exact: true,
      max: 456,
    });
  });

  it("resolves region visualization carriers from manifest mesh parts", () => {
    const manifestRegions: NonNullable<
      MeshSharedDomainManifestResource["regions"]
    > = [
      {
        material_ref: "material:film",
        mesh_part_ids: ["part:film:core"],
        name: "Core",
        region_id: "manifest:film:core",
        source_object_ids: ["film"],
        source_region_candidate_id: "film:core",
      },
      {
        material_ref: "material:film",
        mesh_part_ids: [],
        name: "Shell",
        region_id: "manifest:film:shell",
        source_object_ids: ["film"],
        source_region_candidate_id: "film:shell",
      },
    ];

    expect(
      resolveRegionVisualizationCarrier({
        manifestRegions,
        target: {
          id: "region:film:film%3Acore",
          kind: "region",
        },
      }),
    ).toEqual({
      kind: "mesh-parts",
      objectId: "film",
      partIds: ["part:film:core"],
      regionId: "film:core",
    });
    expect(
      resolveRegionVisualizationCarrier({
        manifestRegions: [
          {
            material_ref: "material:film",
            mesh_part_ids: ["part:film:geom-core"],
            name: "Core",
            region_id: "manifest:film:geom-core",
            source_object_ids: ["film_geom"],
            source_region_candidate_id: "film:core",
          },
        ],
        target: {
          id: "region:film:film%3Acore",
          kind: "region",
        },
      }),
    ).toEqual({
      kind: "mesh-parts",
      objectId: "film",
      partIds: ["part:film:geom-core"],
      regionId: "film:core",
    });
    expect(
      resolveRegionVisualizationCarrier({
        manifestRegions,
        target: {
          id: "region:film:film%3Ashell",
          kind: "region",
        },
      }),
    ).toMatchObject({
      kind: "unavailable",
    });
  });

  it("resolves region visualization carriers from memberships when not present in manifest regions", () => {
    const memberships = [
      {
        boundary_face_indices: [],
        element_indices: [1, 2, 3],
        mesh_id: "shared-domain",
        mesh_part_ids: [],
        mesh_revision: 1,
        freshness: "current",
        realization: "realized",
        region_membership_revision: 1,
        node_indices: [1, 2, 3, 4],
        owner_object_id: "film",
        region_id: "film:shell",
        source: "test",
      },
    ];

    expect(
      resolveRegionVisualizationCarrier({
        manifestRegions: [],
        memberships,
        target: {
          id: "region:film:film%3Ashell",
          kind: "region",
        },
      }),
    ).toEqual({
      kind: "membership",
      objectId: "film",
      syntheticPartId: "membership:film:film%3Ashell",
      regionId: "film:shell",
    });
  });

  it("qualifies fallback region memberships by their owning object", () => {
    const memberships = [
      {
        boundary_face_indices: [],
        element_indices: [21, 22],
        mesh_id: "shared-domain",
        mesh_part_ids: [],
        mesh_revision: 1,
        freshness: "current",
        realization: "realized",
        region_membership_revision: 1,
        node_indices: [21, 22],
        owner_object_id: "other-film",
        region_id: "shared",
        source: "test",
      },
      {
        boundary_face_indices: [],
        element_indices: [1, 2, 3],
        mesh_id: "shared-domain",
        mesh_part_ids: [],
        mesh_revision: 1,
        freshness: "current",
        realization: "realized",
        region_membership_revision: 2,
        node_indices: [1, 2, 3, 4, 5],
        owner_object_id: "film",
        region_id: "shared",
        source: "test",
      },
    ];
    const target = {
      id: "region:film:shared",
      kind: "region" as const,
    };

    expect(
      resolveRegionVisualizationCarrier({
        manifestRegions: [],
        memberships,
        target,
      }),
    ).toEqual({
      kind: "membership",
      objectId: "film",
      syntheticPartId: "membership:film:shared",
      regionId: "shared",
    });
    expect(
      resolveVisualizationVectorBudgetRange({
        manifestRegions: [],
        memberships,
        meshParts: [
          meshPart({
            id: "part:other",
            label: "Other",
            node_count: 1,
            object_id: "other-film",
            role: "object",
          }),
        ],
        target,
      }),
    ).toMatchObject({
      availableNodeCount: 5,
      exact: true,
      max: 5,
    });
    expect(
      fieldMetaScopeQueryForVisualizationTarget(target, {
        kind: "membership",
        objectId: "film",
        syntheticPartId: "membership:film:shared",
        regionId: "shared",
      }),
    ).toEqual({
      owner_object_id: "film",
      scope_id: "shared",
      scope_kind: "region",
    });
  });

  it("does not use alias-matched mesh parts for unrealized manifest regions", () => {
    const meshParts: MeshPart[] = [
      meshPart({
        geometry_id: "film:core",
        id: "part:film:alias-core",
        label: "Alias core",
        node_count: 123,
        object_id: "film",
        role: "object",
      }),
    ];
    const manifestRegions: NonNullable<
      MeshSharedDomainManifestResource["regions"]
    > = [
      {
        material_ref: "material:film",
        mesh_part_ids: [],
        name: "Core",
        region_id: "manifest:film:core",
        source_object_ids: ["film"],
        source_region_candidate_id: "film:core",
      },
    ];

    expect(
      resolveVisualizationVectorBudgetRange({
        manifestRegions,
        meshParts,
        target: {
          id: "region:film:film%3Acore",
          kind: "region",
        },
      }),
    ).toEqual({
      anchorKind: null,
      availableAnchorCount: null,
      availableNodeCount: 0,
      exact: false,
      max: null,
      min: 0,
      step: 1,
    });
  });

  it("keeps an unknown vector capacity fail-closed for the budget control", () => {
    const range = resolveVisualizationVectorBudgetRange({
      target: { id: "part:film:unknown", kind: "part" },
    });

    expect(range).toMatchObject({
      availableAnchorCount: null,
      exact: false,
      max: null,
    });
    expect(
      resolveVisualizationVectorBudgetValues({
        range,
        requestedBudget: 120,
      }),
    ).toMatchObject({
      effective: null,
      max: null,
      normalizedRequested: 120,
      requested: 120,
    });
  });

  it("caps a known target range at the renderer policy while retaining full capacity", () => {
    const range = resolveVisualizationVectorBudgetRange({
      capacity: {
        anchorKind: "cell",
        carrierId: "fdm:grid",
        exact: true,
        fullCount: 50_000,
        generation: "generation-1",
        revision: 1,
        surfaceCount: 2_000,
        targetId: "airbox",
        topologyHash: "grid-1",
      },
      target: { id: "airbox", kind: "airbox" },
    });

    expect(range).toMatchObject({
      availableAnchorCount: 50_000,
      max: 2_048,
      exact: true,
    });
  });

  it("does not expose an inexact capacity through accounting", () => {
    const accounting = resolveVisualizationVectorAccounting({
      availableAnchorCount: null,
      capacity: {
        anchorKind: "node",
        carrierId: "mesh:unknown",
        exact: false,
        fullCount: 200,
        generation: null,
        revision: null,
        surfaceCount: 100,
        targetId: "object:film",
        topologyHash: null,
      },
      currentTargetId: "object:film",
      requestedBudget: 20,
      snapshots: [],
    });

    expect(accounting).toMatchObject({
      availableAnchorCount: null,
      status: "unavailable",
    });
  });

  it("scales surface arrow budgets to surface node counts", () => {
    const meshParts: MeshPart[] = [
      meshPart({
        id: "part:arch_waveguide",
        label: "Arch",
        node_count: 8,
        object_id: "arch_waveguide",
        role: "object",
        surface_faces: [
          [0, 1, 2],
          [2, 3, 4],
        ],
      }),
    ];

    expect(
      resolveVisualizationVectorBudgetRange({
        geometryScope: "surface",
        meshParts,
        target: { id: "arch_waveguide", kind: "object" },
      }),
    ).toEqual({
      anchorKind: "node",
      availableNodeCount: 5,
      exact: true,
      max: 5,
      min: 0,
      step: 1,
    });
  });

  it("uses canonical surface-node membership when inline surface faces are absent", () => {
    const meshParts: MeshPart[] = [
      meshPart({
        id: "part:__air__",
        label: "Airbox",
        node_count: 8,
        node_indices: [0, 1, 2, 3, 4, 5, 6, 7],
        role: "carrier",
        surface_faces: [],
        surface_node_indices: [0, 1, 4, 5, 6],
      }),
      meshPart({
        id: "magnet",
        label: "Magnet",
        node_count: 4,
        node_indices: [0, 1, 2, 3],
        role: "magnetic",
      }),
    ];

    expect(
      resolveVisualizationVectorBudgetRange({
        geometryScope: "surface",
        meshParts,
        target: { id: "airbox", kind: "airbox" },
      }),
    ).toMatchObject({
      availableNodeCount: 3,
      exact: true,
      max: 3,
    });
  });

  it("keeps Airbox Surface accounting non-exact without canonical membership", () => {
    const meshParts: MeshPart[] = [
      meshPart({
        id: "part:__air__",
        label: "Airbox",
        node_count: 8,
        node_indices: [0, 1, 2, 3, 4, 5, 6, 7],
        role: "air",
        surface_faces: [],
      }),
    ];

    expect(
      resolveVisualizationVectorBudgetRange({
        geometryScope: "surface",
        meshParts,
        target: { id: "airbox", kind: "airbox" },
      }),
    ).toMatchObject({ exact: false });
  });

  it("expands full arrow budgets from the current surface coverage", () => {
    expect(
      geometryScopeVectorBudgetPatch({
        currentRange: {
          availableNodeCount: 5,
          exact: true,
          max: 5,
          min: 0,
          step: 1,
        },
        geometryScope: "full",
        nextRange: {
          availableNodeCount: 20,
          exact: true,
          max: 20,
          min: 0,
          step: 1,
        },
        settings: {
          ...DEFAULT_OBJECT_VISUALIZATION,
          geometryScope: "surface",
          vectorBudget: 5,
        },
      }),
    ).toEqual({
      geometryScope: "full",
      vectorBudget: 20,
    });
  });

  it("preserves partial arrow budget coverage when the vector extent changes", () => {
    expect(
      geometryScopeVectorBudgetPatch({
        currentRange: {
          availableNodeCount: 10,
          exact: true,
          max: 10,
          min: 0,
          step: 1,
        },
        geometryScope: "full",
        nextRange: {
          availableNodeCount: 40,
          exact: true,
          max: 40,
          min: 0,
          step: 1,
        },
        settings: {
          ...DEFAULT_OBJECT_VISUALIZATION,
          geometryScope: "surface",
          vectorBudget: 3,
        },
      }),
    ).toEqual({
      geometryScope: "full",
      vectorBudget: 12,
    });
  });

  it("uses the session scene cap when preserving budget across geometry scopes", () => {
    expect(
      geometryScopeVectorBudgetPatch({
        currentRange: {
          availableNodeCount: 10_000,
          exact: true,
          max: 10_000,
          min: 0,
          step: 1,
        },
        geometryScope: "full",
        nextRange: {
          availableNodeCount: 20_000,
          exact: true,
          max: 20_000,
          min: 0,
          step: 1,
        },
        sceneCap: 384,
        settings: {
          ...DEFAULT_OBJECT_VISUALIZATION,
          geometryScope: "surface",
          vectorBudget: 10_000,
        },
      }),
    ).toEqual({
      geometryScope: "full",
      vectorBudget: 384,
    });
  });

  it("explains an airbox Visible request that is still off in backend state", () => {
    const diagnostic = buildAirboxVisibilityDiagnostic({
      displaySettings: {
        ...DEFAULT_AIRBOX_VISUALIZATION,
        visible: false,
        wireframeVisible: true,
      },
      renderWarning: null,
      settings: {
        ...DEFAULT_AIRBOX_VISUALIZATION,
        visible: false,
        wireframeVisible: true,
      },
    });

    expect(diagnostic).toMatchObject({
      status: "backend-off",
      title: "Airbox visibility not confirmed",
    });
    expect(diagnostic?.message).toContain("layers.airbox.visible=false");
    expect(diagnostic?.details).toEqual(
      expect.arrayContaining([
        { label: "Backend master", value: "off" },
        { label: "Wireframe pass", value: "on" },
      ]),
    );
  });

  it("confirms when airbox master visibility and a drawable pass are both active", () => {
    const diagnostic = buildAirboxVisibilityDiagnostic({
      displaySettings: {
        ...DEFAULT_AIRBOX_VISUALIZATION,
        visible: true,
        wireframeVisible: true,
      },
      renderWarning: null,
      settings: {
        ...DEFAULT_AIRBOX_VISUALIZATION,
        visible: true,
        wireframeVisible: true,
      },
    });

    expect(diagnostic).toMatchObject({
      status: "confirmed",
      title: "Airbox visibility confirmed",
    });
  });

  it("does not treat stale airbox surface and points flags as drawable passes", () => {
    const diagnostic = buildAirboxVisibilityDiagnostic({
      displaySettings: {
        ...DEFAULT_AIRBOX_VISUALIZATION,
        pointsVisible: true,
        shaderVisible: true,
        visible: true,
      },
      renderWarning: null,
      settings: {
        ...DEFAULT_AIRBOX_VISUALIZATION,
        pointsVisible: true,
        shaderVisible: true,
        visible: true,
      },
    });

    expect(diagnostic).toMatchObject({
      status: "no-drawable-pass",
      title: "Airbox has no active pass",
    });
    expect(diagnostic.message).toContain("Wireframe, Frame, or Vectors");
    expect(diagnostic.details.map((detail) => detail.label)).not.toEqual(
      expect.arrayContaining(["Surface pass", "Points pass"]),
    );
  });

  it("keeps airbox vector diagnostics sampled when a stale shader flag is present", () => {
    const diagnostic = buildAirboxVectorDiagnostic({
      airboxPartIds: ["part:__air__"],
      displaySettings: {
        ...DEFAULT_AIRBOX_VISUALIZATION,
        activeQuantityId: "H_eff",
        shaderVisible: true,
        surfaceColorSource: "magnitude",
        vectorBudget: 300,
        vectorsVisible: true,
        visible: true,
      },
      fieldCatalog: null,
      fieldCatalogStatus: "idle",
      renderWarning: null,
      settings: {
        ...DEFAULT_AIRBOX_VISUALIZATION,
        activeQuantityId: "H_eff",
        shaderVisible: true,
        surfaceColorSource: "magnitude",
        vectorBudget: 300,
        vectorsVisible: true,
        visible: true,
      },
      vectorDomain: "auto",
    });

    expect(diagnostic.details).toEqual(
      expect.arrayContaining([
        {
          label: "Expected resource",
          value:
            `${DATA_FIELD_VECTOR_PATH.replace("{quantity_id}", "H_eff")}?component=full&max_samples=300&scope_kind=airbox`,
        },
      ]),
    );
  });

  it("confirms airbox H_eff vectors when gates and catalog are available", () => {
    const fieldCatalog: FieldCatalogResource = {
      domain_generation_id: "1",
      quantities: [
        {
          available: true,
          components: 3,
          domain: "full_domain",
          domain_generation_id: "1",
          field_revision: 3,
          kind: "vector",
          label: "Effective field",
          location: "full_domain",
          materialization_wall_time_ns: 0,
          materialized_at_unix_ms: 0,
          quantity_id: "H_eff",
          source_revision: 3,
          source_step: 0,
          spatial: true,
          stale_by_steps: 0,
          state: "complete",
          ui_exposed: true,
          unit: "A/m",
        },
      ],
      revision: 4,
    };
    const diagnostic = buildAirboxVectorDiagnostic({
      airboxPartIds: ["part:__air__"],
      displaySettings: {
        ...DEFAULT_AIRBOX_VISUALIZATION,
        activeQuantityId: "H_eff",
        vectorBudget: 1200,
        vectorsVisible: true,
        visible: true,
      },
      fieldCatalog,
      fieldCatalogStatus: "ready",
      renderWarning: null,
      settings: {
        ...DEFAULT_AIRBOX_VISUALIZATION,
        activeQuantityId: "H_eff",
        vectorBudget: 1200,
        vectorsVisible: true,
        visible: true,
      },
      vectorDomain: "auto",
    });

    expect(diagnostic).toMatchObject({
      status: "confirmed",
      title: "Airbox vectors should be displayed",
    });
    expect(diagnostic.details).toEqual(
      expect.arrayContaining([
        { label: "Quantity", value: "H_eff" },
        {
          label: "Expected resource",
          value:
            `${DATA_FIELD_VECTOR_PATH.replace("{quantity_id}", "H_eff")}?component=full&max_samples=1200&scope_kind=airbox`,
        },
        { label: "Catalog quantity", value: "available r3 full_domain" },
      ]),
    );
  });

  it("explains magnetic-only quantities blocking airbox vectors", () => {
    const diagnostic = buildAirboxVectorDiagnostic({
      airboxPartIds: ["part:__air__"],
      displaySettings: {
        ...DEFAULT_AIRBOX_VISUALIZATION,
        activeQuantityId: "m",
        vectorsVisible: true,
        visible: true,
      },
      fieldCatalog: {
        domain_generation_id: "1",
        quantities: [
          {
            available: true,
            components: 3,
            domain: "magnetic_only",
            domain_generation_id: "1",
            field_revision: 3,
            kind: "vector",
            label: "Magnetization",
            location: "magnetic_only",
            materialization_wall_time_ns: 0,
            materialized_at_unix_ms: 0,
            quantity_id: "m",
            source_revision: 3,
            source_step: 0,
            spatial: true,
            stale_by_steps: 0,
            state: "complete",
            ui_exposed: true,
            unit: "1",
          },
        ],
        revision: 4,
      },
      fieldCatalogStatus: "ready",
      renderWarning: null,
      settings: {
        ...DEFAULT_AIRBOX_VISUALIZATION,
        activeQuantityId: "m",
        vectorsVisible: true,
        visible: true,
      },
      vectorDomain: "auto",
    });

    expect(diagnostic).toMatchObject({
      status: "blocked",
      title: "Airbox vectors are not scheduled",
    });
    expect(diagnostic.message).toContain("magnetic-only");
  });

  it("exposes authored initial magnetization (m) in Quantity source before grid preparation without breaking unauthored objects", () => {
    const emptyFieldCatalog: FieldCatalogResource = {
      domain_generation_id: "0",
      quantities: [],
      revision: 0,
    };
    const scene = {
      objects: [
        {
          id: "new-box",
          magnetization_ref: "mag:new-box:skyrmion",
          regions: [
            {
              region_id: "reg-1",
              enabled: true,
              texture_override: { initial_magnetization: { kind: "uniform", direction: [0, 0, 1] } },
            },
          ],
        },
        {
          id: "plain-box",
          magnetization_ref: null,
          regions: [],
        },
      ],
      magnetization_assets: [
        {
          id: "mag:new-box:skyrmion",
          kind: "preset_texture",
          preset_kind: "bloch_skyrmion",
        },
      ],
    };

    expect(resolveSceneObjectAuthoredMagnetizationAvailable(scene, "new-box")).toBe(true);
    expect(resolveSceneObjectAuthoredMagnetizationAvailable(scene, "plain-box")).toBe(false);
    expect(resolveSceneRegionAuthoredMagnetizationAvailable(scene, "new-box", "reg-1")).toBe(true);

    const authoredItems = visualizationQuantityItems(
      "m",
      "object",
      emptyFieldCatalog,
      null,
      undefined,
      true,
    );
    const authoredState = visualizationQuantitySelectionState({
      activeQuantityId: "m",
      items: authoredItems,
      loading: false,
    });
    expect(authoredItems[0]).toMatchObject({
      value: "m",
      label: "Magnetization (initial texture)",
    });
    expect(authoredItems[0]?.disabled).toBeFalsy();
    expect(authoredState.status).toBe("selected");
    expect(authoredState.selectedValue).toBe("m");

    const plainItems = visualizationQuantityItems(
      "",
      "object",
      emptyFieldCatalog,
      null,
      undefined,
      false,
    );
    const plainState = visualizationQuantitySelectionState({
      activeQuantityId: "",
      items: plainItems,
      loading: false,
    });
    expect(plainItems).toEqual([]);
    expect(plainState.status).toBe("empty");
    expect(plainState.placeholder).toBe("No compatible field available");
  });

  it("unlocks Vectors and Surface Coloring inspector sections for authored magnetization targets before solver fields exist", () => {
    const preMeshSettings = {
      ...DEFAULT_OBJECT_VISUALIZATION,
      activeQuantityId: "",
      shaderVisible: true,
      vectorsVisible: true,
      visible: true,
    };
    const effectiveSettings = resolveEffectiveVisualizationSettings(preMeshSettings);
    // Without activeQuantityId, effectiveSettings forces shaderVisible & vectorsVisible false
    expect(effectiveSettings.shaderVisible).toBe(false);
    expect(effectiveSettings.vectorsVisible).toBe(false);

    const objectTarget = { id: "object:disk", kind: "object" as const };
    const lockedSections = buildVisualizationPanelSections({
      authoredMagnetizationAvailable: false,
      effectiveSettings,
      settings: preMeshSettings,
      target: objectTarget,
    });
    expect(lockedSections.find((s) => s.id === "vectors")?.disabled).toBe(true);
    expect(lockedSections.find((s) => s.id === "surface-coloring")?.disabled).toBe(true);

    const unlockedSections = buildVisualizationPanelSections({
      authoredMagnetizationAvailable: true,
      effectiveSettings,
      settings: preMeshSettings,
      target: objectTarget,
    });
    expect(unlockedSections.find((s) => s.id === "vectors")?.disabled).toBe(false);
    expect(unlockedSections.find((s) => s.id === "surface-coloring")?.disabled).toBe(false);

    // Airbox never unlocks authored magnetization controls, and hidden or vectors-off stays disabled
    const airboxSections = buildVisualizationPanelSections({
      authoredMagnetizationAvailable: true,
      effectiveSettings,
      settings: preMeshSettings,
      target: { id: "airbox", kind: "airbox" },
    });
    expect(airboxSections.find((s) => s.id === "vectors")?.disabled).toBe(true);

    const vectorsOffSections = buildVisualizationPanelSections({
      authoredMagnetizationAvailable: true,
      effectiveSettings,
      settings: { ...preMeshSettings, vectorsVisible: false },
      target: objectTarget,
    });
    expect(vectorsOffSections.find((s) => s.id === "vectors")?.disabled).toBe(true);
  });

  it("defaults solid / elastic_solid / elastic_only targets to u, excludes m, and groups Magnetic / Magnetoelastic / Mechanical / Transport", () => {
    const elasticScene = {
      objects: [{ id: "sub", role: "solid", material_ref: "mat:ggg" }],
      materials: [{ id: "mat:ggg", name: "GGG", material_class: "elastic_solid" as const, properties: {} }],
      elasticity_modules: [{ id: "sub_el", object_id: "sub" }],
    };
    expect(isElasticOnlySceneDocument(elasticScene)).toBe(true);
    expect(
      resolveObjectVisualizationMaterialScope({
        object: elasticScene.objects[0],
        scene: elasticScene,
      }),
    ).toBe("elastic_solid");
    expect(
      resolveDefaultObjectVisualizationQuantityId(
        { role: "solid", materialScope: "elastic_solid" },
        ["m", "sigma", "u"],
      ),
    ).toBe("u");
    expect(
      resolveDefaultObjectVisualizationQuantityId({ role: "magnet", materialScope: "magnetic" }),
    ).toBe("m");

    const mixedScene = {
      objects: [
        { id: "yig", role: "magnet", material_ref: "mat:yig" },
        { id: "sub", role: "solid", material_ref: "mat:ggg" },
      ],
      materials: [
        { id: "mat:yig", name: "YIG", material_class: "magnetoelastic" as const, properties: {} },
        { id: "mat:ggg", name: "GGG", material_class: "elastic_solid" as const, properties: {} },
      ],
      elasticity_modules: [{ id: "yig_el", object_id: "yig" }, { id: "sub_el", object_id: "sub" }],
      magnetoelastic_modules: [{ id: "yig_mel", object_id: "yig" }],
    };
    expect(isElasticOnlySceneDocument(mixedScene)).toBe(false);
    expect(
      resolveObjectVisualizationMaterialScope({ object: mixedScene.objects[0], scene: mixedScene }),
    ).toBe("magnetoelastic");

    const mixedFieldCatalog: FieldCatalogResource = {
      domain_generation_id: "gen-mel",
      revision: 1,
      quantities: [
        { available: true, components: 3, domain: "magnetic_only", domain_generation_id: "gen-mel", field_revision: 1, kind: "vector_field", label: "Magnetization m", location: "node", materialization_wall_time_ns: 0, materialized_at_unix_ms: 1, quantity_id: "m", source_revision: 1, source_step: 1, spatial: true, stale_by_steps: 0, state: "complete", ui_exposed: true, unit: "1" },
        { available: true, components: 3, domain: "magnetic_only", domain_generation_id: "gen-mel", field_revision: 1, kind: "vector_field", label: "Magnetoelastic field", location: "node", materialization_wall_time_ns: 0, materialized_at_unix_ms: 1, quantity_id: "H_mel", source_revision: 1, source_step: 1, spatial: true, stale_by_steps: 0, state: "complete", ui_exposed: true, unit: "A/m" },
        { available: true, components: 3, domain: "mechanical_domain", domain_generation_id: "gen-mel", field_revision: 1, kind: "vector_field", label: "Displacement u", location: "node", materialization_wall_time_ns: 0, materialized_at_unix_ms: 1, quantity_id: "u", source_revision: 1, source_step: 1, spatial: true, stale_by_steps: 0, state: "complete", ui_exposed: true, unit: "m" },
        { available: true, components: 6, domain: "mechanical_domain", domain_generation_id: "gen-mel", field_revision: 1, kind: "tensor_field", label: "Cauchy stress", location: "node", materialization_wall_time_ns: 0, materialized_at_unix_ms: 1, quantity_id: "sigma", source_revision: 1, source_step: 1, spatial: true, stale_by_steps: 0, state: "complete", ui_exposed: true, unit: "Pa" },
        { available: true, components: 1, domain: "full_domain", domain_generation_id: "gen-mel", field_revision: 1, kind: "spatial_scalar", label: "Electric potential", location: "node", materialization_wall_time_ns: 0, materialized_at_unix_ms: 1, quantity_id: "V_electric", source_revision: 1, source_step: 1, spatial: true, stale_by_steps: 0, state: "complete", ui_exposed: true, unit: "V" },
      ],
    };

    // Elastic solid excludes m, H_mel, and transport quantities (even if authoredMagnetizationAvailable is true)
    const solidItems = visualizationQuantityItems(
      "u",
      "object",
      mixedFieldCatalog,
      null,
      undefined,
      true,
      false,
      true,
      true,
    );
    expect(solidItems.map((i) => i.value)).toEqual(["u", "sigma"]);

    // Even when a stale activeQuantityId="m" is passed for an elasticSolid target,
    // "m" / "Unavailable / m" must NEVER be injected into the selector.
    const solidItemsWithStaleM = visualizationQuantityItems(
      "m",
      "object",
      mixedFieldCatalog,
      null,
      undefined,
      true,
      false,
      true,
      true,
    );
    expect(solidItemsWithStaleM.map((i) => i.value)).toEqual(["u", "sigma"]);
    expect(solidItemsWithStaleM.some((i) => i.label.includes("Unavailable"))).toBe(false);

    // Magnetoelastic grouping produces Magnetic, Magnetoelastic, Mechanical, Transport groups in order
    const melItems = visualizationQuantityItems(
      "m",
      "object",
      mixedFieldCatalog,
      null,
      undefined,
      false,
      true,
      true,
      false,
    );
    const grouped = groupVisualizationQuantityItems(melItems);
    expect(grouped.map((g) => [g.group, g.label, g.items.map((i) => i.value)])).toEqual([
      ["magnetic", "Magnetic", ["m"]],
      ["magnetoelastic", "Magnetoelastic", ["H_mel"]],
      ["mechanical", "Mechanical", ["u", "sigma"]],
      ["transport", "Transport", ["V_electric"]],
    ]);

    // Selecting displacement u from orientation coloring switches to magnitude coloring
    expect(quantitySourcePatch(DEFAULT_OBJECT_VISUALIZATION, "u")).toEqual({
      activeQuantityId: "u",
      tensorProjection: null,
      surfaceColorSource: "magnitude",
    });
  });
});

function meshPart(
  part: Partial<MeshPart> &
    Pick<MeshPart, "id" | "label" | "node_count" | "role">,
): MeshPart {
  return {
    boundary_face_count: 0,
    boundary_face_start: 0,
    element_count: 0,
    element_start: 0,
    node_start: 0,
    ...part,
  };
}
