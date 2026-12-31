import { describe, expect, it } from "vitest";
import { buildSweepPythonSnippet, createFallbackSweepDraft } from "./sweepLoopStageDraft";

describe("FMR sweep Python preview", () => {
  it("preserves the relaxation handoff and driven frequency grid", () => {
    const draft = createFallbackSweepDraft("field");
    const snippet = buildSweepPythonSnippet({
      ...draft,
      childStages: [
        { id: "eq", kind: "relax", payload: { algorithm: "projected_gradient_bb" } },
        { id: "rf", kind: "frequency_response", payload: {
          frequency_values_hz: [1e9, 4e9], frequency_equilibrium_source: "relax",
          frequency_observable: "absorbed_power_density",
        } },
      ],
      statePolicyKind: "pipelined_continuation",
      sequentialPrefixStageId: "eq",
      carryPorts: [{ from_stage_id: "eq", from_port: "final_state", to_stage_id: "eq", to_port: "initial_state" }],
    });
    expect(snippet).toContain("add_relax");
    expect(snippet).toContain("add_frequency_response");
    expect(snippet).toContain('observable="absorbed_power_density"');
    expect(snippet).toContain("fm.PortCarryRule");
    expect(snippet).not.toContain("add_eigenmodes");
  });
});
