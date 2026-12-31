import { describe, expect, it } from "vitest";

import { readStudyStageSource } from "@/shared/domain/study/studyStageSource";
import { DEFAULT_HYSTERESIS_TORQUE_APM, DEFAULT_RELAX_TORQUE_APM } from "@/shared/domain/physics/torqueUnits";
import { buildStudyPipelineStageMergePatch, createDefaultStudyStageDraft } from "../../../panels/StudyStageAuthoringModel";
import { createPipelineStudyStageDrafts } from "../../../panels/studyPipelineStageDrafts";
import { relaxStageDraftFromStudy, toRelaxStudyStageDraft } from "./stageShared";

function pipeline(payload: Record<string, unknown>) {
  const node = { id: "relax", node_kind: "primitive", stage_kind: "relax", payload };
  const study = { study_pipeline: { version: "study_pipeline.v1", nodes: [node] } };
  const [base] = createPipelineStudyStageDrafts(readStudyStageSource(study).entries);
  return { base: base!, study };
}

function save(base: ReturnType<typeof pipeline>["base"], study: ReturnType<typeof pipeline>["study"],
  edit: Partial<ReturnType<typeof relaxStageDraftFromStudy>>) {
  const view = relaxStageDraftFromStudy(base, "relax", "auto");
  const patch = buildStudyPipelineStageMergePatch(toRelaxStudyStageDraft({ ...view, ...edit }, base), 7, { study });
  if (patch.kind !== "merge_patch") throw new Error("Expected a pipeline merge patch");
  return patch;
}

describe("relaxation stop criteria in imported pipelines", () => {
  it("retains the defaults for new Relax and Hysteresis stages", () => {
    const relax = createDefaultStudyStageDraft("relax", 0);
    const hysteresis = createDefaultStudyStageDraft("hysteresis", 0);
    expect(relaxStageDraftFromStudy(relax, "relax", "auto").torqueToleranceApm).toBe(DEFAULT_RELAX_TORQUE_APM);
    expect(Number(hysteresis.torqueTolerance)).toBe(DEFAULT_HYSTERESIS_TORQUE_APM);
    expect(relaxStageDraftFromStudy(relax, "relax", "auto").maxSteps).toBe(50000);
  });

  it("preserves an imported Tangent Newton method and its stricter threshold", () => {
    const { base } = pipeline({ relax_algorithm: "tangent_newton", torque_tolerance: 0.001, max_steps: 40 });
    const view = relaxStageDraftFromStudy(base, "relax", "cpu");
    expect(view.method).toBe("tangent_newton");
    expect(view.torqueToleranceApm).toBe(0.001);
    expect(toRelaxStudyStageDraft(view, base).algorithm).toBe("tangent_newton");
  });

  it.each([
    { energy_tolerance_j: 2e-20 },
    { max_steps: 123 },
    { max_relaxation_time_s: 2e-9 },
    { max_physical_time_s: 2e-9 },
    { max_pseudotime_s: 2e-9 },
  ])("preserves absent criteria when editing another property: %j", (stop) => {
    const payload = { relax_algorithm: "llg_overdamped", ...stop };
    const { base, study } = pipeline(payload);
    const view = relaxStageDraftFromStudy(base, "relax", "auto");
    expect(view.torqueToleranceApm).toBeNull();
    if (!("max_steps" in stop)) expect(view.maxSteps).toBeNull();
    const patch = save(base, study, { relaxAlpha: 0.6 });
    const result = patch.merge_patch as { study: { study_pipeline: { nodes: { payload: Record<string, unknown> }[] } } };
    const saved = result.study.study_pipeline.nodes[0]!.payload;
    expect(saved).toMatchObject(payload);
    expect(saved).not.toHaveProperty("torque_tolerance_apm");
    expect(saved).not.toHaveProperty("torque_tolerance");
    for (const key of ["max_steps", "max_relaxation_time_s", "max_physical_time_s", "max_pseudotime_s", "energy_tolerance_j"]) {
      if (!(key in stop)) expect(saved).not.toHaveProperty(key);
    }
  });

  it("removes a threshold without introducing another stop criterion", () => {
    const { base, study } = pipeline({ relax_algorithm: "llg_overdamped", torque_tolerance: 1e-4, max_steps: 123 });
    const patch = save(base, study, { torqueToleranceApm: null });
    const result = patch.merge_patch as { study: { study_pipeline: { nodes: { payload: Record<string, unknown> }[] } } };
    const saved = result.study.study_pipeline.nodes[0]!.payload;
    expect(saved).not.toHaveProperty("torque_tolerance");
    expect(saved).not.toHaveProperty("torque_tolerance_apm");
    expect(saved.max_steps).toBe(123);
  });

  it("writes an explicitly selected Medium threshold without adding a step limit", () => {
    const { base, study } = pipeline({ relax_algorithm: "llg_overdamped", energy_tolerance_j: 2e-20 });
    const patch = save(base, study, { torqueToleranceApm: DEFAULT_RELAX_TORQUE_APM });
    const result = patch.merge_patch as { study: { study_pipeline: { nodes: { payload: Record<string, unknown> }[] } } };
    const saved = result.study.study_pipeline.nodes[0]!.payload;
    expect(saved.torque_tolerance_apm).toBe(DEFAULT_RELAX_TORQUE_APM);
    expect(saved).not.toHaveProperty("max_steps");
    expect(saved.energy_tolerance_j).toBe(2e-20);
  });
});
