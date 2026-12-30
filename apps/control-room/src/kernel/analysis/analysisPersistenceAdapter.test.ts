import { describe, expect, it, vi } from "vitest";

import { ControlRoomApiError } from "@/kernel/api/ControlRoomApi";
import type { PostprocessingDefinition } from "@/kernel/api/apiTypes";
import type { AnalysisSidecarDocument } from "@/shared/domain/analysis/trajectoryPostprocessingApi";

import {
  AnalysisPersistenceConflictError,
  createAnalysisPersistenceAdapter,
  detectLegacyWorkspaceLocalRecords,
  resolvePersistenceScopeForSource,
  type PostprocessingDefinitionsCrudLike,
  type StorageLike,
} from "./analysisPersistenceAdapter";
import type { AnalysisSource, SavedAnalysisRecord } from "./analysisContextTypes";

function createMemoryStorage(): StorageLike {
  const map = new Map<string, string>();
  return {
    getItem: (k) => map.get(k) ?? null,
    setItem: (k, v) => {
      map.set(k, v);
    },
    removeItem: (k) => {
      map.delete(k);
    },
  };
}

const FOLDER_SOURCE: AnalysisSource = {
  kind: "folder-batch",
  id: "folder-batch:/data/sweep-h",
  rootPath: "/data/sweep-h",
  label: "H Sweep",
  memberPaths: ["/data/sweep-h/H_010mT.zarr"],
  discoveryRevision: 1,
};

const LIVE_SOURCE: AnalysisSource = {
  kind: "active-study",
  id: "active-study:run-7",
  sessionId: "sess-1",
  runId: "run-7",
  status: "completed",
  label: "Active Study",
};

const SAMPLE_RECORD: SavedAnalysisRecord = {
  recordId: "recipe:batch-1",
  kind: "postprocess-recipe",
  sourceId: FOLDER_SOURCE.id,
  moduleId: "analysis.postprocess",
  label: "Hann 2x FFT",
  schemaVersion: "1",
  payload: { window: "hann", zero_pad_factor: 2 },
  updatedAtIso: "2026-11-26T00:10:00.000Z",
};

describe("AnalysisPersistenceAdapter", () => {
  it("resolves live-scene vs folder-sidecar vs workspace-local scope cleanly", () => {
    expect(resolvePersistenceScopeForSource(LIVE_SOURCE, true)).toBe("live-scene");
    expect(resolvePersistenceScopeForSource(FOLDER_SOURCE, false)).toBe("folder-sidecar");
    expect(resolvePersistenceScopeForSource(LIVE_SOURCE, false)).toBe("workspace-local");
    expect(resolvePersistenceScopeForSource(null, false)).toBe("workspace-local");
  });

  it("routes live-scene persistence through PostprocessingDefinition CRUD preserving existing v1 pins without fabricating revision '1'", async () => {
    let sceneRevision = 4;
    const definitions: PostprocessingDefinition[] = [
      {
        definition_id: "existing-pin-1",
        revision: 1,
        module_id: "analysis.dispersion",
        module_version: "0.1.0",
        definition_schema: "analysis.dispersion.mode_visualization.v1",
        node_kind: "analysis.dispersion.mode_visualization",
        label: "Pinned Mode 1",
        data_ref: {
          run_id: "run-7",
          dataset_id: "ds-1",
          dataset_revision: "r7",
          mode_id: "mode-0001",
        },
        settings: { placement: "beside" },
      },
    ];

    const crud: PostprocessingDefinitionsCrudLike = {
      list: vi.fn(async () => ({
        count: definitions.length,
        definitions: [...definitions],
        scene_revision: sceneRevision,
      })),
      create: vi.fn(async (req) => {
        sceneRevision += 1;
        definitions.push(req.definition);
        return { definition: req.definition, scene_revision: sceneRevision };
      }),
      patch: vi.fn(async (id, req) => {
        sceneRevision += 1;
        const idx = definitions.findIndex((d) => d.definition_id === id);
        if (idx >= 0) definitions[idx] = req.definition;
        return { definition: req.definition, scene_revision: sceneRevision };
      }),
      remove: vi.fn(async (id) => {
        sceneRevision += 1;
        const idx = definitions.findIndex((d) => d.definition_id === id);
        if (idx >= 0) definitions.splice(idx, 1);
        return { count: definitions.length, definitions: [...definitions], scene_revision: sceneRevision };
      }),
    };

    const adapter = createAnalysisPersistenceAdapter("live-scene", {
      postprocessingDefinitions: crud,
      storage: createMemoryStorage(),
    });

    const initial = await adapter.listRecords(LIVE_SOURCE);
    expect(initial).toHaveLength(1);
    expect(initial[0]?.kind).toBe("pinned-view");
    expect((initial[0]?.payload.data_ref as { mode_id?: string })?.mode_id).toBe("mode-0001");

    const saved = await adapter.saveRecord(LIVE_SOURCE, {
      ...SAMPLE_RECORD,
      sourceId: LIVE_SOURCE.id,
    });
    expect(saved.recordId).toBe("recipe:batch-1");
    expect(crud.create).toHaveBeenCalledTimes(1);
    // Spec 36 §8: missing dataset_revision must NOT fabricate fake `dataset_revision: "1"`.
    const createdDef = definitions.find((d) => d.definition_id === "recipe:batch-1")!;
    expect(createdDef.data_ref).toBeUndefined();
    expect(createdDef.record_role).toBe("analysis_instance");
    expect(createdDef.settings?.__unconfirmed_legacy_source_revision).toBe(true);

    // Updating an existing record uses patch
    await adapter.saveRecord(LIVE_SOURCE, {
      ...SAMPLE_RECORD,
      sourceId: LIVE_SOURCE.id,
      label: "Hann 4x FFT",
    });
    expect(crud.patch).toHaveBeenCalledTimes(1);

    await adapter.deleteRecord(LIVE_SOURCE, "recipe:batch-1");
    expect(crud.remove).toHaveBeenCalledTimes(1);
    expect(await adapter.listRecords(LIVE_SOURCE)).toHaveLength(1);
  });

  it("reads and writes .fullmag-analysis.json in folder-sidecar mode with expected_revision and Carbon #2 IDs", async () => {
    let sidecar: AnalysisSidecarDocument = { schema_version: "1", revision: 0, records: [] };
    const getSidecar = vi.fn(async () => sidecar);
    const putSidecar = vi.fn(async (_folder: string, doc: AnalysisSidecarDocument) => {
      sidecar = { ...doc, revision: (sidecar.revision ?? 0) + 1, expected_revision: undefined };
      return sidecar;
    });

    const adapter = createAnalysisPersistenceAdapter("folder-sidecar", {
      getSidecar,
      putSidecar,
      storage: createMemoryStorage(),
    });

    await adapter.saveRecord(FOLDER_SOURCE, SAMPLE_RECORD);
    expect(putSidecar).toHaveBeenCalledTimes(1);
    expect(putSidecar.mock.calls[0]?.[1].expected_revision).toBe(0);

    // Adding a v2 record upgrades sidecar schema_version to "2" and omits fake source_id on sourceless model.
    await adapter.saveRecord(FOLDER_SOURCE, {
      recordId: "amodel:kittel-1",
      kind: "reference-overlay",
      sourceId: "",
      moduleId: "analysis.analytical-model",
      label: "Kittel · Free Layer",
      schemaVersion: "analysis.workspace.analytical_model.v2",
      updatedAtIso: "2026-12-30T00:00:00.000Z",
      payload: {
        record_role: "analytical_model_instance",
        sort_order: 0,
      },
    });
    expect(sidecar.schema_version).toBe("2");
    expect(putSidecar.mock.calls[1]?.[1].expected_revision).toBe(1);
    const savedModelDto = sidecar.records.find((r) => r.record_id === "amodel:kittel-1")!;
    expect(savedModelDto.source_id).toBeUndefined();
    expect(savedModelDto.record_role).toBe("analytical_model_instance");

    const listed = await adapter.listRecords(FOLDER_SOURCE);
    expect(listed).toHaveLength(2);

    await adapter.deleteRecord(FOLDER_SOURCE, SAMPLE_RECORD.recordId);
    expect(await adapter.listRecords(FOLDER_SOURCE)).toHaveLength(1);
  });

  it("supports explicit workspace-local fallback for legacy v1 records while refusing silent localStorage fallback on v2 writes and 409 conflicts", async () => {
    const storage = createMemoryStorage();
    const legacyAdapter403 = createAnalysisPersistenceAdapter("folder-sidecar", {
      getSidecar: async () => ({ schema_version: "1", records: [] }),
      putSidecar: async () => {
        throw new ControlRoomApiError("Read-only directory", 403);
      },
      storage,
      allowWorkspaceLocalFallback: true,
    });

    const saved = await legacyAdapter403.saveRecord(FOLDER_SOURCE, SAMPLE_RECORD);
    expect(saved.recordId).toBe(SAMPLE_RECORD.recordId);
    expect(detectLegacyWorkspaceLocalRecords(FOLDER_SOURCE.id, storage)).toHaveLength(1);

    const legacyAdapter501 = createAnalysisPersistenceAdapter("folder-sidecar", {
      getSidecar: async () => {
        throw new ControlRoomApiError("Not Implemented", 501);
      },
      putSidecar: async () => {
        throw new ControlRoomApiError("Not Implemented", 501);
      },
      storage,
      allowWorkspaceLocalFallback: true,
    });
    expect(await legacyAdapter501.listRecords(FOLDER_SOURCE)).toHaveLength(1);

    // Spec 36 §8: v2 save on 403 read-only MUST throw cleanly instead of silently writing to localStorage.
    const v2Storage = createMemoryStorage();
    const v2Adapter403 = createAnalysisPersistenceAdapter("folder-sidecar", {
      getSidecar: async () => ({ schema_version: "2", revision: 1, records: [] }),
      putSidecar: async () => {
        throw new ControlRoomApiError("Read-only directory", 403);
      },
      storage: v2Storage,
    });
    await expect(
      v2Adapter403.saveRecord(FOLDER_SOURCE, {
        recordId: "inst:v2-draft",
        kind: "postprocess-recipe",
        sourceId: "",
        moduleId: "analysis.fft-spectrum",
        label: "FFT v2",
        schemaVersion: "analysis.workspace.instance.v2",
        updatedAtIso: "2026-12-30T00:00:00.000Z",
        payload: { record_role: "analysis_instance" },
      }),
    ).rejects.toThrow("Read-only directory");
    expect(detectLegacyWorkspaceLocalRecords(FOLDER_SOURCE.id, v2Storage)).toHaveLength(0);

    // 409 revision conflict NEVER falls back silently to localStorage even for v1 records.
    const conflictAdapter = createAnalysisPersistenceAdapter("folder-sidecar", {
      getSidecar: async () => ({ schema_version: "1", revision: 2, records: [] }),
      putSidecar: async () => {
        throw new ControlRoomApiError("sidecar_revision_conflict", 409);
      },
      storage: v2Storage,
      allowWorkspaceLocalFallback: true,
    });
    await expect(conflictAdapter.saveRecord(FOLDER_SOURCE, SAMPLE_RECORD)).rejects.toThrow(
      "sidecar_revision_conflict",
    );
  });

  it("persists v2 sourceless analytical models, multi-input instances, folders, and Carbon #2 IDs while rejecting conflicting v1/v2 fields", async () => {
    let sceneRevision = 10;
    const definitions: PostprocessingDefinition[] = [];
    const crud: PostprocessingDefinitionsCrudLike = {
      list: vi.fn(async () => ({
        count: definitions.length,
        definitions: [...definitions],
        scene_revision: sceneRevision,
      })),
      create: vi.fn(async (req) => {
        sceneRevision += 1;
        definitions.push(req.definition);
        return { definition: req.definition, scene_revision: sceneRevision };
      }),
      patch: vi.fn(async (id, req) => {
        sceneRevision += 1;
        const idx = definitions.findIndex((d) => d.definition_id === id);
        if (idx >= 0) definitions[idx] = req.definition;
        return { definition: req.definition, scene_revision: sceneRevision };
      }),
      remove: vi.fn(async (id) => {
        sceneRevision += 1;
        const idx = definitions.findIndex((d) => d.definition_id === id);
        if (idx >= 0) definitions.splice(idx, 1);
        return { count: definitions.length, definitions: [...definitions], scene_revision: sceneRevision };
      }),
    };

    const adapter = createAnalysisPersistenceAdapter("live-scene", {
      postprocessingDefinitions: crud,
      storage: createMemoryStorage(),
    });

    await adapter.saveRecord(LIVE_SOURCE, {
      recordId: "amodel:kittel-1",
      kind: "reference-overlay",
      sourceId: "",
      moduleId: "analysis.analytical-model",
      label: "Kittel · YIG",
      schemaVersion: "analysis.workspace.analytical_model.v2",
      updatedAtIso: "2026-12-29T12:00:00.000Z",
      payload: {
        record_role: "analytical_model_instance",
        node_kind: "analysis.analytical-model.instance",
        sort_order: 0,
      },
    });

    await adapter.saveRecord(LIVE_SOURCE, {
      recordId: "instance:cmp-1",
      kind: "postprocess-recipe",
      sourceId: "",
      moduleId: "analysis.comparison",
      label: "FDM vs FEM vs Kittel",
      schemaVersion: "analysis.workspace.instance.v2",
      updatedAtIso: "2026-12-29T12:01:00.000Z",
      payload: {
        record_role: "analysis_instance",
        node_kind: "analysis.comparison.instance",
        folder_id: "folder-fmr",
        sort_order: 1,
        input_refs: [
          {
            kind: "instance_output",
            instanceId: "fft-1",
            outputId: "spectrum",
            outputRevision: "2",
            role: "series_a",
            branchId: "branch-fdm",
            modeId: "mode-fdm-0",
            sampleId: "sample-fdm-0",
          },
          {
            kind: "analytical_model",
            modelInstanceId: "kittel-1",
            modelRevision: "1",
            role: "theory",
            quantityId: "f_of_H",
            branchId: "kittel-main",
            modeId: "kittel-m0",
            sampleId: "kittel-s0",
          },
        ],
        analytical_refs: [
          {
            referenceId: "ref-1",
            bindingMode: "link",
            quantityKind: "f_of_H",
            targetModelInstanceId: "kittel-1",
            branchId: "kittel-main",
            modeId: "kittel-m0",
            sampleId: "kittel-s0",
            presentation: { visible: true, colorToken: "var(--fm-series-1)", lineStyle: "dashed" },
          },
        ],
      },
    });

    expect(definitions).toHaveLength(2);
    expect(definitions[0]?.data_ref).toBeUndefined();
    expect(definitions[0]?.record_role).toBe("analytical_model_instance");
    expect(definitions[1]?.data_ref).toBeUndefined();
    expect(definitions[1]?.folder_id).toBe("folder-fmr");
    expect(definitions[1]?.input_refs).toHaveLength(2);
    expect(definitions[1]?.input_refs?.[0]).toMatchObject({
      kind: "instance_output",
      instance_id: "fft-1",
      output_id: "spectrum",
      output_revision: "2",
      branch_id: "branch-fdm",
      mode_id: "mode-fdm-0",
      sample_id: "sample-fdm-0",
    });
    expect(definitions[1]?.analytical_refs?.[0]).toMatchObject({
      reference_id: "ref-1",
      binding_mode: "link",
      quantity_id: "f_of_H",
      target_model_instance_id: "kittel-1",
      branch_id: "kittel-main",
      mode_id: "kittel-m0",
      sample_id: "kittel-s0",
      presentation: { visible: true, color_token: "var(--fm-series-1)", line_style: "dashed" },
    });

    // Reject conflicting v1 data_ref vs v2 input_refs before even calling backend CRUD!
    await expect(
      adapter.saveRecord(LIVE_SOURCE, {
        recordId: "instance:conflict",
        kind: "postprocess-recipe",
        sourceId: LIVE_SOURCE.id,
        moduleId: "analysis.fft-spectrum",
        label: "Conflicting",
        schemaVersion: "analysis.workspace.instance.v2",
        updatedAtIso: "2026-12-30T00:00:00.000Z",
        payload: {
          record_role: "analysis_instance",
          data_ref: { run_id: "run-7", dataset_id: "traj-a", dataset_revision: "r1" },
          input_refs: [
            {
              kind: "source_dataset",
              runId: "run-9",
              datasetId: "traj-b",
              datasetRevision: "r2",
            },
          ],
        },
      }),
    ).rejects.toThrow(AnalysisPersistenceConflictError);
  });
});
