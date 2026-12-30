import { describe, expect, it, vi } from "vitest";

import {
  createAnalysisContextStore,
  createDerivedDatasetRegistry,
  isSavedStudyStageResultSpatialPayload,
  OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
  openAnalyzeForSource,
} from "@/kernel/analysis";
import type {
  StudyResultStateResource,
  StudyStageResult,
} from "@/kernel/api/apiTypes";
import type { DecodedTopology } from "@/kernel/api/codecs";
import type { DecodedSavedSupport } from "@/kernel/api/codecs/savedSupportCodec";
import type { KernelApi } from "@/kernel/types";

import {
  buildSavedStageResultAnalyzeInput,
  buildStageLiveTelemetryAnalyzeAction,
  openStageResultInAnalyze,
  stageAnalyzeModuleLabel,
} from "./stageAnalyzeLinkModel";

const DIGEST_A = "a".repeat(64);
const DIGEST_B = "b".repeat(64);
const DIGEST_C = "c".repeat(64);

function makeSavedResult(
  overrides: Partial<StudyStageResult> = {},
): StudyStageResult {
  return {
    project_id: "proj-1",
    authored_stage_id: "relax-1",
    artifact_id: "art-9",
    artifact_sha256: `sha256:${DIGEST_A}`,
    supports_magnetization_input: true,
    domain_relation: "matching_published_layout",
    source: {
      run_id: "run-42",
      task_id: "task-1",
      step_id: "step-1",
      case_id: "case-0",
      attempt_id: "attempt-2",
      ownership_epoch: 1,
    },
    ...overrides,
  } as StudyStageResult;
}

describe("stageAnalyzeLinkModel", () => {
  it("formats Analyze module display labels without raw prefix or unknown", () => {
    expect(stageAnalyzeModuleLabel("analysis.eigensolve")).toBe("Eigensolve");
    expect(stageAnalyzeModuleLabel("analysis.dispersion")).toBe("Dispersion");
    expect(stageAnalyzeModuleLabel("analysis.resonance")).toBe("FMR & Resonance");
    expect(stageAnalyzeModuleLabel("analysis.hysteresis")).toBe("Hysteresis");
    expect(stageAnalyzeModuleLabel("analysis.fft-spectrum")).toBe("FFT Spectrum");
    expect(stageAnalyzeModuleLabel("analysis.postprocess")).toBe("FFT Spectrum");
  });

  it("builds partial active-study Analyze CTA during running stages and includes Live Charts for time-domain", () => {
    const runningRun = buildStageLiveTelemetryAnalyzeAction(
      { kind: "run", label: "Time Run", stageId: "run-1", status: "running" },
      { runId: "run-7", sessionId: "sess-1" },
    );
    expect(runningRun.moduleLabel).toBe("Time Traces");
    expect(runningRun.isTimeDomain).toBe(true);
    expect(runningRun.input.source.kind).toBe("active-study");
    if (runningRun.input.source.kind === "active-study") {
      expect(runningRun.input.source.status).toBe("partial");
      expect(runningRun.input.source.stageId).toBe("run-1");
    }

    const completedDispersion = buildStageLiveTelemetryAnalyzeAction(
      {
        kind: "eigenmodes",
        label: "Dispersion f(k)",
        stageId: "eig-k",
        status: "completed",
      },
      { runId: "run-8", stageConfig: { calculation_mode: "dispersion" } },
    );
    expect(completedDispersion.moduleLabel).toBe("Eigensolve");
    expect(completedDispersion.isTimeDomain).toBe(false);
    expect(completedDispersion.input.moduleId).toBe("analysis.eigensolve");
    if (completedDispersion.input.source.kind === "active-study") {
      expect(completedDispersion.input.source.status).toBe("completed");
    }
  });

  it("loads selected saved StudyStageResult topology/magnetization and publishes activeResultFieldRef before entering Analyze 3D", async () => {
    const savedResult = makeSavedResult({ authored_stage_id: "relax-1" });
    const input = buildSavedStageResultAnalyzeInput(savedResult);
    expect(input.source.kind).toBe("saved-run");
    expect(input.moduleId).toBe("analysis.time-traces");
    expect(input.viewId).toBe("magnetization");
    expect(input.resultId).toBe(savedResult.artifact_id);
    expect(input.viewSurface).toBe("analyze-3d");
    expect(input.focus?.stageId).toBe("relax-1");
    expect(input.activeResultFieldRef?.sourceKind).toBe("saved-field");
    expect(input.activeResultFieldRef?.datasetId).toBe(
      "study-result:step-1:case-0:attempt-2",
    );
    expect(input.activeResultFieldRef?.studyStageResult?.source.attempt_id).toBe(
      "attempt-2",
    );

    const femState: StudyResultStateResource = {
      project_id: savedResult.project_id,
      artifact_id: savedResult.artifact_id,
      artifact_sha256: savedResult.artifact_sha256,
      source: savedResult.source,
      domain_generation_id: DIGEST_B,
      topology_fingerprint: DIGEST_C,
      step: 42,
      time_s: 1.5e-9,
      sample_count: 4,
      support_available: true,
      geometry: {
        kind: "fem",
        node_count: 4,
        element_count: 1,
      },
    };
    const femTopology = {
      formatVersion: 2,
      nodeCount: 4,
      elementCount: 1,
      positions: new Float64Array([0, 0, 0, 1e-8, 0, 0, 0, 1e-8, 0, 0, 0, 1e-8]),
      cellOffsets: new Uint32Array([0, 4]),
      cellNodes: new Uint32Array([0, 1, 2, 3]),
      cellTypes: new Uint8Array([10]),
    } as unknown as DecodedTopology;
    const femSupport: DecodedSavedSupport = {
      nodeCount: 4,
      bits: new Uint8Array([0b00001111]),
    };
    const femMagnetization = new Float64Array([
      0, 0, 1,
      0, 1, 0,
      1, 0, 0,
      0, 0, -1,
    ]);

    const registry = createDerivedDatasetRegistry();
    const analysisContext = createAnalysisContextStore({
      activeSource: {
        kind: "saved-run",
        id: "saved-run:old-run",
        runId: "old-run",
        label: "Previous run",
      },
    });
    const setActiveViewportMainModule = vi.fn();
    const callOrder: string[] = [];

    const studyResultState = vi.fn(async () => {
      callOrder.push("state");
      return femState;
    });
    const studyResultTopology = vi.fn(async () => {
      callOrder.push("topology");
      return femTopology;
    });
    const studyResultSupport = vi.fn(async () => {
      callOrder.push("support");
      return femSupport;
    });
    const studyResultMagnetization = vi.fn(async () => {
      callOrder.push("magnetization");
      return femMagnetization;
    });

    const fakeKernel = {
      api: {
        persistence: {
          projects: {
            studyResultState,
            studyResultTopology,
            studyResultSupport,
            studyResultMagnetization,
          },
        },
      },
      analysisContext,
      layout: {
        setActiveViewportMainModule: (id: string) => {
          callOrder.push(`viewport:${id}`);
          setActiveViewportMainModule(id);
        },
      },
      commands: {
        get: (id: string) =>
          id === OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID ? { id } : undefined,
        execute: async (_id: string, ctx: { input?: unknown }) => {
          callOrder.push("openAnalyzeForSource");
          await openAnalyzeForSource(
            ctx.input as Parameters<typeof openAnalyzeForSource>[0],
            {
              analysisContext,
              layout: { setActiveViewportMainModule },
            },
          );
          return { status: "completed" };
        },
        getSessionScopeKey: () => "test",
        refresh: () => undefined,
      },
      selection: {
        get: () => ({ primary: null, items: [] }),
        set: () => undefined,
        clear: () => undefined,
        subscribe: () => () => undefined,
      },
    } as unknown as KernelApi;

    await openStageResultInAnalyze(fakeKernel, savedResult, {
      datasetRegistry: registry,
    });

    // State, topology, support, and magnetization load BEFORE opening Analyze 3D.
    expect(studyResultState).toHaveBeenCalledWith(savedResult, { signal: undefined });
    expect(studyResultTopology).toHaveBeenCalledWith(femState, { signal: undefined });
    expect(studyResultSupport).toHaveBeenCalledWith(femState, { signal: undefined });
    expect(studyResultMagnetization).toHaveBeenCalledWith(femState, { signal: undefined });
    expect(callOrder.indexOf("magnetization")).toBeLessThan(
      callOrder.indexOf("openAnalyzeForSource"),
    );

    // Entering Analyze 3D preserves activeResultFieldRef and does NOT clear it for a new source.
    const nextState = analysisContext.get();
    expect(nextState.viewSurface).toBe("analyze-3d");
    expect(nextState.activeModuleId).toBe("analysis.time-traces");
    expect(nextState.activeResultFieldRef).not.toBeNull();
    expect(nextState.activeResultFieldRef?.discretization).toBe("fem");
    expect(nextState.activeResultFieldRef?.label).toContain("step 42");
    expect(nextState.activeResultFieldRef?.studyStageResult?.source).toEqual(
      savedResult.source,
    );
    expect(setActiveViewportMainModule).toHaveBeenCalledWith("analysis-plots");

    const leaseId = nextState.activeResultFieldRef?.payloadLeaseId;
    expect(leaseId).toBeTruthy();
    const cached = leaseId ? registry.getPayload(leaseId) : null;
    expect(isSavedStudyStageResultSpatialPayload(cached)).toBe(true);
    if (isSavedStudyStageResultSpatialPayload(cached)) {
      expect(cached.magnetization).toBe(femMagnetization);
      expect(cached.topology).toBe(femTopology);
      expect(cached.support).toBe(femSupport);
    }
  });
});
