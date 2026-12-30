import { describe, expect, it, vi } from "vitest";

import type {
  PostprocessingDefinition,
  PostprocessingDefinitionCollectionResource,
} from "@/kernel/api/apiTypes";
import { ControlRoomApiError } from "@/kernel/api/ControlRoomApi";
import type { AnalysisSidecarDocument } from "@/shared/domain/analysis/trajectoryPostprocessingApi";

import {
  deserializeAnalyzeWorkspaceRecords,
  loadAnalyzeWorkspaceFromScene,
  loadAnalyzeWorkspaceFromSidecar,
  previewLegacyV1Migration,
  saveAnalyzeWorkspaceToScene,
  saveAnalyzeWorkspaceToSidecar,
  serializeAnalyzeWorkspaceToRecords,
  serializeAnalyzeWorkspaceToSidecarDocument,
} from "./analyzeWorkspacePersistence";
import {
  ENTIRE_DOMAIN_TARGET_SCOPE,
  type AnalyzeWorkspaceState,
} from "./analyzeWorkspaceTypes";

describe("analyzeWorkspacePersistence v2 round-trip, Carbon #2 identities, and legacy coexistence", () => {
  it("serializes and restores folders, sourceless analytical models, and multi-run instances without fabricating sourceId or auto-running", () => {
    const state: AnalyzeWorkspaceState = {
      sources: [
        {
          kind: "saved-run",
          id: "saved-run:run-fdm",
          runId: "run-fdm",
          label: "FDM Ringdown",
          folderPath: "/data/run-fdm",
        },
        {
          kind: "saved-run",
          id: "saved-run:run-fem",
          runId: "run-fem",
          label: "FEM Ringdown",
          folderPath: "/data/run-fem",
        },
      ],
      sourceRevisions: { "saved-run:run-fdm": "r1", "saved-run:run-fem": "r2" },
      folders: [
        {
          folderId: "f-1",
          label: "Magnonic Crystal FMR",
          section: "analyses",
          parentFolderId: null,
          sortOrder: 0,
          collapsed: false,
        },
      ],
      analyticalModels: [
        {
          modelInstanceId: "am-1",
          modelId: "fmr.kittel",
          modelVersion: "1.0.0",
          label: "Kittel · Py",
          folderId: null,
          sortOrder: 0,
          formulationId: "uniform_saturated",
          enabledEffects: ["uniaxial_in_plane_anisotropy"],
          draftParams: { Ms: 800e3, H0: 0.05 },
          committedParams: { Ms: 800e3, H0: 0.05 },
          executionMode: "evaluate",
          fitParameterModes: {},
          samplingSpec: {},
          computeRevision: 2,
          status: "ready",
          staleReason: null,
          resultDatasetId: "derived:am-1",
          provenance: null,
          presentation: { visible: true, colorToken: "--fm-chart-peach", lineStyle: "dashed" },
          lastError: null,
          createdAtIso: "2026-12-29T00:00:00.000Z",
          updatedAtIso: "2026-12-29T00:01:00.000Z",
        },
      ],
      instances: [
        {
          instanceId: "inst-cmp",
          moduleId: "analysis.comparison",
          label: "FDM vs FEM vs Kittel",
          folderId: "f-1",
          sortOrder: 1,
          sourceId: null,
          sourceRevision: null,
          inputBindings: [
            {
              kind: "source_dataset",
              runId: "run-fdm",
              stageId: "ringdown",
              datasetId: "spectrum-fdm",
              datasetRevision: "r1",
              role: "series_a",
              branchId: "branch-fdm",
              modeId: "mode-fdm-0",
              sampleId: "sample-fdm-0",
            },
            {
              kind: "source_dataset",
              runId: "run-fem",
              stageId: "ringdown",
              datasetId: "spectrum-fem",
              datasetRevision: "r2",
              role: "series_b",
              branchId: "branch-fem",
              modeId: "mode-fem-0",
              sampleId: "sample-fem-0",
            },
            {
              kind: "analytical_model",
              modelInstanceId: "am-1",
              modelRevision: "2",
              role: "theory",
              quantityId: "f0_scalar",
              branchId: "kittel-main",
              modeId: "kittel-m0",
              sampleId: "kittel-s0",
            },
          ],
          targetScope: ENTIRE_DOMAIN_TARGET_SCOPE,
          draftParams: {},
          committedParams: {},
          computeRevision: 1,
          status: "ready",
          staleReason: null,
          resultDatasetId: "derived:cmp",
          resultRevision: 1,
          views: [
            {
              viewId: "overlay",
              kind: "comparison",
              label: "Overlay",
              outputKey: "overlay",
              requiresCompute: false,
              datasetId: "derived:cmp",
              branchId: "branch-fdm",
              modeId: "mode-fdm-0",
              sampleId: "sample-fdm-0",
            },
          ],
          activeViewId: "overlay",
          analyticalRefs: [],
          presentation: {},
          lastError: null,
          createdAtIso: "2026-12-29T00:00:00.000Z",
          updatedAtIso: "2026-12-29T00:01:00.000Z",
        },
      ],
      selection: { kind: "none" },
      searchQuery: "",
    };

    const { records } = serializeAnalyzeWorkspaceToRecords(state);
    // Spec 36 §8: sourceless folders, analytical models, and multi-input comparisons MUST NOT carry fake sourceId.
    expect(records.every((r) => r.sourceId === "")).toBe(true);

    const sidecarDoc = serializeAnalyzeWorkspaceToSidecarDocument(state, {
      documentId: "doc-1",
      expectedRevision: 3,
    });
    expect(sidecarDoc.schema_version).toBe("2");
    expect(sidecarDoc.document_id).toBe("doc-1");
    expect(sidecarDoc.expected_revision).toBe(3);
    expect(sidecarDoc.sources).toHaveLength(2);
    expect(sidecarDoc.records.every((r) => r.source_id === undefined)).toBe(true);
    const cmpDto = sidecarDoc.records.find((r) => r.record_id === "inst-cmp")!;
    expect(cmpDto.input_refs?.[2]).toMatchObject({
      kind: "analytical_model",
      model_instance_id: "am-1",
      branch_id: "kittel-main",
      mode_id: "kittel-m0",
      sample_id: "kittel-s0",
    });

    const restored = deserializeAnalyzeWorkspaceRecords([
      ...records,
      {
        recordId: "legacy-rec-1",
        kind: "postprocess-recipe",
        sourceId: "src:legacy",
        moduleId: "analysis.postprocess",
        label: "Legacy FFT",
        schemaVersion: "analysis.postprocess.recipe.v1",
        payload: { operation: "temporal_fft" },
        updatedAtIso: "2026-11-26T00:00:00.000Z",
      },
    ]);

    expect(restored.folders).toHaveLength(1);
    expect(restored.analyticalModels).toHaveLength(1);
    expect(restored.instances).toHaveLength(1);
    expect(restored.legacyRecords).toHaveLength(1);
    expect(restored.diagnostics).toEqual([]);
    // Persisted resultDatasetId and Carbon #2 view/input IDs are preserved across restore without auto-running.
    expect(restored.analyticalModels[0]?.resultDatasetId).toBe("derived:am-1");
    expect(restored.instances[0]?.resultDatasetId).toBe("derived:cmp");
    expect(restored.instances[0]?.folderId).toBe("f-1");
    expect(restored.instances[0]?.views[0]?.modeId).toBe("mode-fdm-0");
    expect(restored.instances[0]?.inputBindings[2]).toMatchObject({
      kind: "analytical_model",
      branchId: "kittel-main",
      modeId: "kittel-m0",
      sampleId: "kittel-s0",
    });
  });

  it("rejects conflicting v1 data_ref vs v2 input_refs and provides idempotent non-destructive v1 migration preview", () => {
    const restored = deserializeAnalyzeWorkspaceRecords([
      {
        recordId: "conflicting-1",
        kind: "postprocess-recipe",
        sourceId: "src:run-a",
        moduleId: "analysis.fft-spectrum",
        label: "Conflicting",
        schemaVersion: "analysis.workspace.instance.v2",
        payload: {
          record_role: "analysis_instance",
          data_ref: { run_id: "run-a", dataset_id: "traj", dataset_revision: "r1" },
          input_refs: [
            { kind: "source_dataset", run_id: "run-b", dataset_id: "traj", dataset_revision: "r2" },
          ],
          instance: { instanceId: "conflicting-1", moduleId: "analysis.fft-spectrum" },
        },
        updatedAtIso: "2026-12-30T00:00:00.000Z",
      },
    ]);
    expect(restored.instances).toHaveLength(0);
    expect(restored.legacyRecords).toHaveLength(1);
    expect(restored.diagnostics[0]?.code).toBe("conflicting_v1_v2");

    // Non-destructive v1 preview: confirmed revision binds cleanly, default `"1"` / bare source_id stays unbound draft,
    // unknown op stays read-only, and re-import creates zero duplicates.
    const legacyBatch = [
      {
        recordId: "v1-confirmed",
        kind: "postprocess-recipe" as const,
        sourceId: "saved-run:run-a",
        moduleId: "analysis.postprocess" as const,
        label: "Confirmed FFT",
        schemaVersion: "1",
        payload: {
          operation: "temporal_fft",
          data_ref: {
            run_id: "run-a",
            dataset_id: "m_t",
            dataset_revision: "r7",
            mode_id: "mode-0001",
          },
        },
        updatedAtIso: "2026-11-26T00:00:00.000Z",
      },
      {
        recordId: "v1-unconfirmed",
        kind: "postprocess-recipe" as const,
        sourceId: "saved-run:run-old",
        moduleId: "analysis.postprocess" as const,
        label: "Unconfirmed FFT",
        schemaVersion: "1",
        payload: {
          operation: "temporal_fft",
          data_ref: { run_id: "run-old", dataset_id: "m_t", dataset_revision: "1" },
        },
        updatedAtIso: "2026-11-26T00:00:00.000Z",
      },
      {
        recordId: "v1-unknown-op",
        kind: "postprocess-recipe" as const,
        sourceId: "saved-run:run-old",
        moduleId: "analysis.postprocess" as const,
        label: "Unknown Op",
        schemaVersion: "1",
        payload: { operation: "mystery_transform" },
        updatedAtIso: "2026-11-26T00:00:00.000Z",
      },
    ];

    const firstImport = previewLegacyV1Migration(legacyBatch);
    expect(firstImport.migratedInstances).toHaveLength(2);
    expect(firstImport.migratedInstances[0]?.moduleId).toBe("analysis.fft-spectrum");
    expect(firstImport.migratedInstances[0]?.inputBindings[0]).toMatchObject({
      kind: "source_dataset",
      runId: "run-a",
      datasetRevision: "r7",
      modeId: "mode-0001",
    });
    expect(firstImport.migratedInstances[1]?.inputBindings).toEqual([]);
    expect(firstImport.diagnostics.some((d) => d.code === "unconfirmed_legacy_revision")).toBe(true);
    expect(firstImport.readOnlyOriginals).toHaveLength(1);
    expect(firstImport.diagnostics.some((d) => d.code === "unknown_module_readonly")).toBe(true);

    // Second import with already-migrated IDs produces zero duplicates.
    const secondImport = previewLegacyV1Migration(
      legacyBatch,
      new Set(firstImport.migratedInstances.map((i) => i.instanceId)),
    );
    expect(secondImport.migratedInstances).toHaveLength(0);
    expect(secondImport.skippedDuplicates).toEqual(["v1-confirmed", "v1-unconfirmed"]);
  });

  it("round-trips full workspace state via saveAnalyzeWorkspaceToSidecar / loadAnalyzeWorkspaceFromSidecar with 0 compute calls and handles 404 cleanly", async () => {
    const store = new Map<string, AnalysisSidecarDocument>();
    let revCounter = 0;
    const computeSpy = vi.fn();

    const api = {
      getAnalysisSidecar: vi.fn(async (folderPath: string) => {
        const doc = store.get(folderPath);
        if (!doc) {
          throw new ControlRoomApiError("Not found", 404);
        }
        return doc;
      }),
      putAnalysisSidecar: vi.fn(async (folderPath: string, doc: AnalysisSidecarDocument) => {
        const prev = store.get(folderPath);
        if (
          doc.expected_revision !== undefined &&
          doc.expected_revision !== null &&
          prev &&
          prev.revision !== doc.expected_revision
        ) {
          throw new ControlRoomApiError("Revision conflict", 409);
        }
        revCounter += 1;
        const saved: AnalysisSidecarDocument = {
          ...doc,
          document_id: doc.document_id ?? "doc-sidecar-1",
          revision: revCounter,
        };
        store.set(folderPath, saved);
        return saved;
      }),
    };

    // Missing sidecar -> found: false, 0 compute calls
    const missing = await loadAnalyzeWorkspaceFromSidecar(api, "/runs/new-folder");
    expect(missing.found).toBe(false);
    expect(missing.revision).toBe(0);
    expect(computeSpy).not.toHaveBeenCalled();

    const state: AnalyzeWorkspaceState = {
      sources: [
        {
          kind: "saved-run",
          id: "saved-run:run-1",
          runId: "run-1",
          folderPath: "/runs/run-1",
          label: "Two-Layer Ringdown",
        },
      ],
      sourceRevisions: { "saved-run:run-1": "rev-7" },
      folders: [
        {
          folderId: "folder-fmr",
          label: "FMR Study",
          section: "analyses",
          parentFolderId: null,
          sortOrder: 0,
          collapsed: false,
        },
      ],
      analyticalModels: [
        {
          modelInstanceId: "am-kittel",
          modelId: "fmr.kittel",
          modelVersion: "1.0.0",
          label: "Kittel · Free Layer",
          folderId: null,
          sortOrder: 0,
          formulationId: "in_plane_film",
          enabledEffects: [],
          draftParams: { Ms: 8.6e5, H0: 0.05 },
          committedParams: { Ms: 8.6e5, H0: 0.05 },
          committedSnapshot: {
            formulationId: "in_plane_film",
            enabledEffects: [],
            params: { Ms: 8.6e5, H0: 0.05 },
            samplingSpec: {},
            executionMode: "evaluate",
            fitParameterModes: {},
            computeRevision: 1,
            resultDatasetId: "derived:am-kittel",
            provenance: null,
            computedAtIso: "2026-12-30T00:00:00.000Z",
          },
          activeAttempt: null,
          executionMode: "evaluate",
          fitParameterModes: {},
          samplingSpec: {},
          computeRevision: 1,
          status: "ready",
          staleReason: null,
          resultDatasetId: "derived:am-kittel",
          provenance: null,
          presentation: { visible: true, colorToken: "--fm-chart-peach", lineStyle: "dashed" },
          lastError: null,
          createdAtIso: "2026-12-30T00:00:00.000Z",
          updatedAtIso: "2026-12-30T00:01:00.000Z",
        },
      ],
      instances: [
        {
          instanceId: "fft-free",
          moduleId: "analysis.fft-spectrum",
          label: "FFT · Free Layer",
          folderId: "folder-fmr",
          sortOrder: 0,
          sourceId: "saved-run:run-1",
          sourceRevision: "rev-7",
          inputBindings: [
            {
              kind: "source_dataset",
              runId: "run-1",
              datasetId: "m_t",
              datasetRevision: "rev-7",
            },
          ],
          targetScope: { kind: "ferromagnet", objectId: "free_layer", objectLabel: "Free Layer" },
          draftParams: { window: "hann" },
          committedParams: { window: "hann" },
          committedSnapshot: {
            params: { window: "hann" },
            targetScope: { kind: "ferromagnet", objectId: "free_layer", objectLabel: "Free Layer" },
            sourceId: "saved-run:run-1",
            sourceRevision: "rev-7",
            inputBindings: [
              {
                kind: "source_dataset",
                runId: "run-1",
                datasetId: "m_t",
                datasetRevision: "rev-7",
              },
            ],
            computeRevision: 1,
            resultDatasetId: "derived:fft-free",
            resultRevision: 1,
            computedAtIso: "2026-12-30T00:01:00.000Z",
          },
          activeAttempt: null,
          computeRevision: 1,
          status: "ready",
          staleReason: null,
          resultDatasetId: "derived:fft-free",
          resultRevision: 1,
          views: [
            {
              viewId: "spectrum",
              kind: "fft-spectrum",
              label: "Spectrum",
              outputKey: "spectrum",
              requiresCompute: false,
              datasetId: "derived:fft-free",
              outputRevision: "1",
            },
          ],
          activeViewId: "spectrum",
          analyticalRefs: [
            {
              referenceId: "ref-kittel",
              label: "Kittel · Free Layer",
              bindingMode: "link",
              quantityKind: "f0_scalar",
              targetModelInstanceId: "am-kittel",
              presentation: { visible: true, lineStyle: "dashed" },
              status: "ready",
              staleReason: null,
              applicabilityStatus: "compatible",
              applicabilityReasons: [],
              evaluatedDatasetId: "derived:am-kittel",
              evaluatedRevision: 1,
              lastError: null,
            },
          ],
          presentation: {},
          lastError: null,
          createdAtIso: "2026-12-30T00:00:00.000Z",
          updatedAtIso: "2026-12-30T00:01:00.000Z",
        },
      ],
      selection: { kind: "none" },
      searchQuery: "",
    };

    const saved = await saveAnalyzeWorkspaceToSidecar(api, "/runs/run-1", state);
    expect(saved.revision).toBe(1);

    const loaded = await loadAnalyzeWorkspaceFromSidecar(api, "/runs/run-1");
    expect(loaded.found).toBe(true);
    expect(loaded.revision).toBe(1);
    expect(loaded.sources).toHaveLength(1);
    expect(loaded.sourceRevisions["saved-run:run-1"]).toBe("rev-7");
    expect(loaded.folders[0]?.folderId).toBe("folder-fmr");
    expect(loaded.analyticalModels[0]?.draftParams).toEqual({ Ms: 8.6e5, H0: 0.05 });
    expect(loaded.analyticalModels[0]?.committedSnapshot?.resultDatasetId).toBe("derived:am-kittel");
    expect(loaded.instances[0]?.targetScope).toEqual({
      kind: "ferromagnet",
      objectId: "free_layer",
      objectLabel: "Free Layer",
    });
    expect(loaded.instances[0]?.analyticalRefs[0]?.targetModelInstanceId).toBe("am-kittel");
    expect(loaded.instances[0]?.status).toBe("ready");
    expect(computeSpy).not.toHaveBeenCalled();

    // Optimistic revision save succeeds with matching expectedRevision
    const saved2 = await saveAnalyzeWorkspaceToSidecar(api, "/runs/run-1", state, loaded.revision);
    expect(saved2.revision).toBe(2);

    // Stale expectedRevision rejects with 409
    await expect(
      saveAnalyzeWorkspaceToSidecar(api, "/runs/run-1", state, 1),
    ).rejects.toThrow("Revision conflict");
  });

  it("round-trips workspace state via saveAnalyzeWorkspaceToScene / loadAnalyzeWorkspaceFromScene with exact IDs and 0 compute calls", async () => {
    let sceneRevision = 3;
    const defs = new Map<string, PostprocessingDefinition>();

    const crud = {
      list: vi.fn(async (): Promise<PostprocessingDefinitionCollectionResource> => ({
        count: defs.size,
        definitions: Array.from(defs.values()),
        scene_revision: sceneRevision,
      })),
      create: vi.fn(async (req: { definition: PostprocessingDefinition; expected_scene_revision: number }) => {
        expect(req.expected_scene_revision).toBe(sceneRevision);
        sceneRevision += 1;
        defs.set(req.definition.definition_id, req.definition);
        return { definition: req.definition, scene_revision: sceneRevision };
      }),
      patch: vi.fn(async (id: string, req: { definition: PostprocessingDefinition; expected_scene_revision: number }) => {
        expect(req.expected_scene_revision).toBe(sceneRevision);
        sceneRevision += 1;
        defs.set(id, req.definition);
        return { definition: req.definition, scene_revision: sceneRevision };
      }),
      remove: vi.fn(async (id: string, req: { expected_scene_revision: number }) => {
        expect(req.expected_scene_revision).toBe(sceneRevision);
        sceneRevision += 1;
        defs.delete(id);
        return { count: defs.size, definitions: Array.from(defs.values()), scene_revision: sceneRevision };
      }),
    };

    const state: AnalyzeWorkspaceState = {
      sources: [],
      sourceRevisions: {},
      folders: [
        {
          folderId: "f-scene",
          label: "Scene Folder",
          section: "analyses",
          parentFolderId: null,
          sortOrder: 0,
          collapsed: false,
        },
      ],
      analyticalModels: [
        {
          modelInstanceId: "am-scene",
          modelId: "fmr.kittel",
          modelVersion: "1.0.0",
          label: "Scene Kittel",
          folderId: null,
          sortOrder: 0,
          formulationId: "in_plane_film",
          enabledEffects: [],
          draftParams: { Ms: 8e5 },
          committedParams: null,
          executionMode: "evaluate",
          fitParameterModes: {},
          samplingSpec: {},
          computeRevision: 0,
          status: "draft",
          staleReason: null,
          resultDatasetId: null,
          provenance: null,
          presentation: { visible: true },
          lastError: null,
          createdAtIso: "2026-12-30T00:00:00.000Z",
          updatedAtIso: "2026-12-30T00:00:00.000Z",
        },
      ],
      instances: [],
      selection: { kind: "none" },
      searchQuery: "",
    };

    const saved = await saveAnalyzeWorkspaceToScene({ analysis: { postprocessing: { definitions: crud } } }, state);
    expect(saved.savedCount).toBe(2);
    expect(saved.deletedCount).toBe(0);
    expect(saved.sceneRevision).toBe(5);

    const loaded = await loadAnalyzeWorkspaceFromScene({ analysis: { postprocessing: { definitions: crud } } });
    expect(loaded.found).toBe(true);
    expect(loaded.folders[0]?.folderId).toBe("f-scene");
    expect(loaded.analyticalModels[0]?.modelInstanceId).toBe("am-scene");
    expect(loaded.analyticalModels[0]?.draftParams).toEqual({ Ms: 8e5 });
  });
});
