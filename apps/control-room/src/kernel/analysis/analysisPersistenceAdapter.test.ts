import { describe, expect, it, vi } from "vitest";

import { ControlRoomApiError } from "@/kernel/api/ControlRoomApi";
import type { PostprocessingDefinition } from "@/kernel/api/apiTypes";
import type { AnalysisSidecarDocument } from "@/shared/domain/analysis/trajectoryPostprocessingApi";

import {
  createAnalysisPersistenceAdapter,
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

  it("routes live-scene persistence through PostprocessingDefinition CRUD preserving existing pins", async () => {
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
        data_ref: { run_id: "run-7", dataset_id: "ds-1", dataset_revision: "1" },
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

    const saved = await adapter.saveRecord(LIVE_SOURCE, {
      ...SAMPLE_RECORD,
      sourceId: LIVE_SOURCE.id,
    });
    expect(saved.recordId).toBe("recipe:batch-1");
    expect(crud.create).toHaveBeenCalledTimes(1);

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

  it("reads and writes .fullmag-analysis.json in folder-sidecar mode", async () => {
    let sidecar: AnalysisSidecarDocument = { schema_version: "1", records: [] };
    const getSidecar = vi.fn(async () => sidecar);
    const putSidecar = vi.fn(async (_folder: string, doc: AnalysisSidecarDocument) => {
      sidecar = doc;
      return sidecar;
    });

    const adapter = createAnalysisPersistenceAdapter("folder-sidecar", {
      getSidecar,
      putSidecar,
      storage: createMemoryStorage(),
    });

    await adapter.saveRecord(FOLDER_SOURCE, SAMPLE_RECORD);
    expect(putSidecar).toHaveBeenCalledTimes(1);

    const listed = await adapter.listRecords(FOLDER_SOURCE);
    expect(listed).toHaveLength(1);
    expect(listed[0]?.label).toBe("Hann 2x FFT");

    await adapter.deleteRecord(FOLDER_SOURCE, SAMPLE_RECORD.recordId);
    expect(await adapter.listRecords(FOLDER_SOURCE)).toHaveLength(0);
  });

  it("falls back safely to workspace-local when folder-sidecar write returns 403 or 501", async () => {
    const storage = createMemoryStorage();
    const adapter403 = createAnalysisPersistenceAdapter("folder-sidecar", {
      getSidecar: async () => ({ schema_version: "1", records: [] }),
      putSidecar: async () => {
        throw new ControlRoomApiError("Read-only directory", 403);
      },
      storage,
    });

    const saved = await adapter403.saveRecord(FOLDER_SOURCE, SAMPLE_RECORD);
    expect(saved.recordId).toBe(SAMPLE_RECORD.recordId);

    const listed = await adapter403.listRecords(FOLDER_SOURCE);
    expect(listed).toHaveLength(1);
    expect(listed[0]?.recordId).toBe(SAMPLE_RECORD.recordId);

    const adapter501 = createAnalysisPersistenceAdapter("folder-sidecar", {
      getSidecar: async () => {
        throw new ControlRoomApiError("Not Implemented", 501);
      },
      putSidecar: async () => {
        throw new ControlRoomApiError("Not Implemented", 501);
      },
      storage,
    });
    const listed501 = await adapter501.listRecords(FOLDER_SOURCE);
    expect(listed501).toHaveLength(1);
  });

  it("persists v2 sourceless analytical models, multi-input instances, and folders without fabricating data_ref", async () => {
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
      sourceId: LIVE_SOURCE.id,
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
      sourceId: LIVE_SOURCE.id,
      moduleId: "analysis.comparison",
      label: "FDM vs Kittel",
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
          },
          {
            kind: "analytical_model",
            modelInstanceId: "kittel-1",
            modelRevision: "1",
            quantityId: "f_of_H",
          },
        ],
        analytical_refs: [
          {
            referenceId: "ref-1",
            bindingMode: "link",
            targetModelInstanceId: "kittel-1",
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
    });
    expect(definitions[1]?.analytical_refs?.[0]).toMatchObject({
      reference_id: "ref-1",
      binding_mode: "link",
      target_model_instance_id: "kittel-1",
      presentation: { visible: true, color_token: "var(--fm-series-1)", line_style: "dashed" },
    });
  });
});
