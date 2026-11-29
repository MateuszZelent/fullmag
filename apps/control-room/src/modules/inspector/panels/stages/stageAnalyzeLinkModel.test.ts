import { describe, expect, it } from "vitest";

import { OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID } from "@/kernel/analysis";
import type { StudyStageResult } from "@/kernel/api/apiTypes";
import type { KernelApi } from "@/kernel/types";

import {
  buildSavedStageResultAnalyzeInput,
  buildStageLiveTelemetryAnalyzeAction,
  openStageResultInAnalyze,
  stageAnalyzeModuleLabel,
} from "./stageAnalyzeLinkModel";

function makeSavedResult(
  overrides: Partial<StudyStageResult> = {},
): StudyStageResult {
  return {
    authored_stage_id: "hyst-1",
    authored_relation: "matching_authored_input",
    accepted_at: "2026-11-26T00:00:00Z",
    source: {
      run_id: "run-42",
      step_id: "step-1",
      case_id: "case-0",
      artifact_id: "art-9",
      content_sha256: "abc123",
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
    expect(stageAnalyzeModuleLabel("analysis.postprocess")).toBe("Postprocess");
  });

  it("builds partial active-study Analyze CTA during running stages and includes Live Charts for time-domain", () => {
    const runningRun = buildStageLiveTelemetryAnalyzeAction(
      { kind: "run", label: "Time Run", stageId: "run-1", status: "running" },
      { runId: "run-7", sessionId: "sess-1" },
    );
    expect(runningRun.moduleLabel).toBe("Postprocess");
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
    expect(completedDispersion.moduleLabel).toBe("Dispersion");
    expect(completedDispersion.isTimeDomain).toBe(false);
    expect(completedDispersion.input.moduleId).toBe("analysis.dispersion");
    if (completedDispersion.input.source.kind === "active-study") {
      expect(completedDispersion.input.source.status).toBe("completed");
    }
  });

  it("routes saved stage result preview through analyze.openForSource instead of viewport-3d", () => {
    const input = buildSavedStageResultAnalyzeInput(
      makeSavedResult({ authored_stage_id: "relax-1" }),
      "relax",
    );
    expect(input.source.kind).toBe("saved-run");
    expect(input.moduleId).toBe("analysis.postprocess");
    expect(input.viewSurface).toBe("analyze-3d");
    expect(input.focus?.stageId).toBe("relax-1");

    const executed: Array<{ id: string; input: unknown }> = [];
    const fakeKernel = {
      commands: {
        get: (id: string) =>
          id === OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID ? { id } : undefined,
        execute: (id: string, ctx: { input?: unknown }) => {
          executed.push({ id, input: ctx.input });
          return Promise.resolve({ status: "completed" });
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

    openStageResultInAnalyze(fakeKernel, makeSavedResult(), "hysteresis");
    expect(executed).toHaveLength(1);
    expect(executed[0]?.id).toBe(OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID);
    expect((executed[0]?.input as { moduleId?: string })?.moduleId).toBe(
      "analysis.hysteresis",
    );
  });
});
