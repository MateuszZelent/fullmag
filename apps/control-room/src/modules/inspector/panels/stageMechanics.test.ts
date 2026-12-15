import { describe, expect, it } from "vitest";

import { readStudyStageSource } from "@/shared/domain/study/studyStageSource";
import {
  buildStudyPipelineStageMergePatch,
  createStudyStageDraft,
  studyStageDraftToSceneStage,
  validateStudyStageDraft,
} from "./StudyStageAuthoringModel";
import { createPipelineStudyStageDrafts } from "./studyPipelineStageDrafts";

const dynamic = {
  mechanics: "elastodynamics", mechanical_scheme: "implicit_hht", mechanical_dt: 1e-14,
  mechanical_solver: "direct", kinematics: "green_lagrange",
  newton_max_iterations: 23, newton_rtol: 1e-9, newton_atol: 0, load_steps: 4,
};
const state = {
  u0_tensor_id: "u.bin", eps0_tensor_id: "eps.bin",
  elastic_residual_norm: 5e-12, u0_sha256: "de".repeat(32),
};

describe("mechanical study parameters", () => {
  it("keeps all SI parameters on unrelated Run and Relax edits", () => {
    const run = createStudyStageDraft({ kind: "run", until_seconds: 1e-9, ...dynamic }, 0);
    expect(studyStageDraftToSceneStage({ ...run, untilSeconds: "4 ns" })).toMatchObject(dynamic);
    const statics = { mechanics: "quasistatic", elastic_rtol: 7e-12, mechanical_solver: "iterative" };
    const relax = createStudyStageDraft({ kind: "relax", ...statics }, 0);
    expect(studyStageDraftToSceneStage({ ...relax, maxSteps: "90" })).toMatchObject(statics);
    run.preservedMechanics = { ...dynamic, mechanical_dt: "25 fs" };
    expect(studyStageDraftToSceneStage(run).mechanical_dt).toBeCloseTo(25e-15, 26);
  });

  it.each(["eigenmodes", "frequency_response"])("preserves %s equilibrium and allows removal", (kind) => {
    const prefix = kind === "eigenmodes" ? "eigen" : "frequency";
    const spectral = {
      [prefix + "_include_mechanics"]: true,
      [prefix + "_mechanical_damping_policy"]: "include",
      [prefix + "_equilibrium_mechanics"]: state,
    };
    const draft = createStudyStageDraft({ kind, ...spectral, frequencies_hz: [1e9] }, 0);
    expect(studyStageDraftToSceneStage(draft)).toMatchObject(spectral);
    const disabled = studyStageDraftToSceneStage({
      ...draft, preservedMechanics: { [prefix + "_include_mechanics"]: false },
    });
    expect(disabled[prefix + "_include_mechanics"]).toBe(false);
    expect(disabled).not.toHaveProperty(prefix + "_equilibrium_mechanics");
  });

  it.each([
    ["mechanical_dt", "-5 ps"], ["newton_rtol", "NaN"], ["load_steps", "1.5"],
    ["newton_atol", "-1"], ["newton_max_iterations", "4294967296"],
  ])("rejects invalid %s before serialization", (key, value) => {
    const draft = createStudyStageDraft({ kind: "run", until_seconds: 1e-9, ...dynamic, [key]: value }, 0);
    expect(validateStudyStageDraft(draft).some((i) => i.severity === "error" && i.message.includes(key))).toBe(true);
    expect(() => studyStageDraftToSceneStage(draft)).toThrow(key);
  });

  it("requires a certified residual for files and leaves Relax measurements to the solver", () => {
    const draft = createStudyStageDraft({ kind: "eigenmodes", eigen_include_mechanics: true }, 0);
    const serialize = (eq: typeof state | { u0_tensor_id: string }) =>
      studyStageDraftToSceneStage({
        ...draft, preservedMechanics: { ...draft.preservedMechanics, eigen_equilibrium_mechanics: eq },
      });
    expect(() => serialize({ u0_tensor_id: "file.bin" })).toThrow(/residual/);
    expect(() => serialize({ ...state, elastic_residual_norm: 1e-8 })).toThrow(/residual/);
    expect(() => serialize({ ...state, u0_sha256: "dead" })).toThrow(/SHA-256/);
    const handoff = { u0_tensor_id: "stage_handoff:previous_relax" };
    expect(serialize(handoff).eigen_equilibrium_mechanics).toEqual(handoff);
  });

  it.each(["run", "relax", "eigenmodes", "frequency_response"])("patches only the %s pipeline node", (kind) => {
    const key = kind === "run" ? "mechanical_dt" : kind === "relax" ? "elastic_rtol"
      : kind === "eigenmodes" ? "eigen_include_mechanics" : "frequency_include_mechanics";
    const spectral = key.endsWith("include_mechanics");
    const payload = {
      stage_id: "captured", until_seconds: "1e-9", frequencies_hz: [1e9], future: { tag: "keep" },
      [key]: spectral ? false : 1e-13,
    };
    const node = { node_kind: "primitive", id: "selected", stage_kind: kind, payload };
    const pipeline = { version: "study_pipeline.v2", nodes: [node] };
    const scene = { study: { study_pipeline: pipeline, stages: [{ id: "dormant" }] } };
    const [draft] = createPipelineStudyStageDrafts(readStudyStageSource(scene.study).entries);
    expect(draft.preservedMechanics?.[key]).toBe(payload[key]);
    const next = spectral ? true : 2e-14;
    const updated = { ...draft, preservedMechanics: { ...draft.preservedMechanics, [key]: next } };
    expect(buildStudyPipelineStageMergePatch(updated, 23, scene)).toEqual({
      kind: "merge_patch", base_revision: 23,
      merge_patch: { study: { study_pipeline: {
        ...pipeline, nodes: [{ ...node, payload: { ...payload, [key]: next } }],
      } } },
    });
    const removed = buildStudyPipelineStageMergePatch({ ...draft, preservedMechanics: {} }, 24, scene);
    expect(JSON.stringify(removed)).not.toContain(key);
  });
});
