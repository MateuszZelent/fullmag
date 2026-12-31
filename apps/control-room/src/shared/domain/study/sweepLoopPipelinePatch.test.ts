import { describe, expect, it } from "vitest";
import { buildAddStudyPipelineSweepMergePatch } from "./sweepLoopPipelinePatch";

describe("FMR sweep preset", () => {
  it("authors two field visits and a relaxation handoff to a driven power response", () => {
    const result = buildAddStudyPipelineSweepMergePatch(7, { study: { stages: [] } }, "fmr");
    const study = result.request.merge_patch.study;
    expect(study).toMatchObject({
      backend: "fem", requested_backend: "fem", fem_magnetization_order: 1,
      requested_precision: "double", requested_mode: "strict",
    });
    expect(result.request.base_revision).toBe(7);
    expect(result.sweepNode).toMatchObject({
      state_policy: { kind: "pipelined_continuation" },
      axes: [{ si_unit: "A/m", generator: { count: 2 } }],
      children: [
        { stage_kind: "relax", payload: { algorithm: "projected_gradient_bb" } },
        { stage_kind: "frequency_response", payload: {
          frequency_equilibrium_source: "relax", frequency_observable: "absorbed_power_density",
        } },
      ],
    });
    const children = result.sweepNode.children as Array<{ payload: Record<string, unknown> }>;
    const axis = (result.sweepNode.axes as Array<{ values_si: number[] }>)[0];
    expect(axis.values_si.map(value => value * 4 * Math.PI * 1e-7)).toEqual([
      expect.closeTo(0.030, 12), expect.closeTo(0.029, 12),
    ]);
    expect(children[0].payload).toMatchObject({ torque_tolerance_apm: 1e-4, max_steps: 50000 });
    expect(children[1].payload.frequency_excitation_field_au_per_m).toEqual([0, 1, 0]);
    const frequencies = children[1].payload.frequency_values_hz as number[];
    expect(frequencies).toHaveLength(301);
    expect(frequencies[0]).toBe(1e9);
    expect(frequencies.at(-1)).toBe(4e9);
    expect(frequencies[1] - frequencies[0]).toBe(1e7);
  });

  it("leaves existing stages and the generic sweep behavior intact", () => {
    const result = buildAddStudyPipelineSweepMergePatch(1, {
      study: { stages: [{ kind: "run", stage_id: "existing" }] },
    });
    expect(result.request.merge_patch.study.study_pipeline.nodes).toHaveLength(2);
    expect(result.sweepNode).toMatchObject({ state_policy: { kind: "independent" } });
    expect(result.request.merge_patch.study.requested_backend).toBeUndefined();
  });
});
