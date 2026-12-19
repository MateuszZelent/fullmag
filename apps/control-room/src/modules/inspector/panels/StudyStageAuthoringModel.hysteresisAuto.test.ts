import { describe, expect, it } from "vitest";

import {
  createDefaultStudyStageDraft,
  createStudyStageDraft,
  studyStageDraftToSceneStage,
  validateStudyStageDraft,
} from "./StudyStageAuthoringModel";

describe("StudyStageAuthoringModel hysteresis auto field schedule", () => {
  it("serializes and rehydrates fieldScheduleMode='auto' without numeric bounds", () => {
    const draft = {
      ...createDefaultStudyStageDraft("hysteresis", 0),
      fieldScheduleMode: "auto",
      autoFieldMode: "physics_and_probe",
      autoFieldMarginFactor: "1.35",
      autoFieldTargetPoints: "25",
      autoFieldAdaptiveRefinement: true,
      autoFieldMaxProbeMt: "2000",
    };

    const issues = validateStudyStageDraft(draft);
    expect(issues.filter((issue) => issue.severity === "error")).toEqual([]);

    const sceneStage = studyStageDraftToSceneStage(draft);
    expect(sceneStage.field_min_mT).toBeUndefined();
    expect(sceneStage.field_max_mT).toBeUndefined();
    expect(sceneStage.field_step_mT).toBeUndefined();
    expect(sceneStage.auto_field_schedule).toEqual({
      kind: "auto_field_schedule",
      mode: "physics_and_probe",
      auto_min: true,
      auto_max: true,
      auto_step: true,
      margin_factor: 1.35,
      target_points_per_branch: 25,
      enable_adaptive_refinement: true,
      adaptive_min_step_ratio: 0.1,
      angular_policy: "per_variant",
      max_probe_field_mT: 2000,
    });

    const roundTripped = createStudyStageDraft(sceneStage, 0);
    expect(roundTripped.fieldScheduleMode).toBe("auto");
    expect(roundTripped.autoFieldMode).toBe("physics_and_probe");
    expect(roundTripped.autoFieldMarginFactor).toBe("1.35");
    expect(roundTripped.autoFieldTargetPoints).toBe("25");
    expect(roundTripped.autoFieldAdaptiveRefinement).toBe(true);
    expect(roundTripped.autoFieldMaxProbeMt).toBe("2000");
  });

  it("validates auto field schedule bounds and rejects invalid margin/points", () => {
    const invalidDraft = {
      ...createDefaultStudyStageDraft("hysteresis", 0),
      fieldScheduleMode: "auto",
      autoFieldMarginFactor: "0.5",
      autoFieldTargetPoints: "2",
      autoFieldMaxProbeMt: "-10",
    };
    const errors = validateStudyStageDraft(invalidDraft)
      .filter((issue) => issue.severity === "error")
      .map((issue) => issue.message);
    expect(errors.some((m) => m.includes("safety margin"))).toBe(true);
    expect(errors.some((m) => m.includes("Target points per branch"))).toBe(true);
    expect(errors.some((m) => m.includes("Max probe cap"))).toBe(true);
  });
});
