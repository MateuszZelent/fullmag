import { describe, expect, it } from "vitest";

import {
  deserializeAnalyzeWorkspaceRecords,
  serializeAnalyzeWorkspaceToRecords,
} from "./analyzeWorkspacePersistence";
import {
  ENTIRE_DOMAIN_TARGET_SCOPE,
  type AnalyzeWorkspaceState,
} from "./analyzeWorkspaceTypes";

describe("analyzeWorkspacePersistence v2 round-trip and legacy coexistence", () => {
  it("serializes and restores folders, sourceless analytical models, and multi-input instances without auto-running", () => {
    const state: AnalyzeWorkspaceState = {
      sources: [],
      sourceRevisions: {},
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
              kind: "analytical_model",
              modelInstanceId: "am-1",
              modelRevision: "2",
              quantityId: "f0_scalar",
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
          views: [],
          activeViewId: null,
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
    // Saved records never auto-compute on restore; restored state starts in draft.
    expect(restored.analyticalModels[0]?.status).toBe("draft");
    expect(restored.instances[0]?.status).toBe("draft");
    expect(restored.instances[0]?.folderId).toBe("f-1");
  });
});
