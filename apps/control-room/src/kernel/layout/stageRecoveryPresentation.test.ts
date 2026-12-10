import { describe, expect, it } from "vitest";

import { stageDescription, stageRecoveryMessage } from "./stageRecoveryPresentation";

describe("stage recovery presentation", () => {
  it("distinguishes a missing GPU identity from a memory budget failure", () => {
    const message = stageRecoveryMessage(
      "k0_poisson_airbox_gpu_attestation_unavailable; native solve error: session_scoped_gpu_context_identity_unavailable",
    );
    expect(message).toContain("GPU context");
    expect(message).not.toContain("memory");
    expect(stageRecoveryMessage("cudss_peak_memory_budget_exceeded")).toContain("VRAM");
  });

  it("preserves unfamiliar messages and operator-provided labels", () => {
    const reason = "The solver stopped after a numerical error.";
    expect(stageRecoveryMessage(reason)).toBe(reason);
    expect(stageDescription("relax-equilibrium", "relax")).toBe("Relax · relax-equilibrium");
    expect(stageDescription("custom stage", null)).toBe("custom stage");
  });

  it("keeps generated identifiers out of the main label without losing the stage kind", () => {
    const id = "script-execution-" + "a".repeat(64);
    expect(stageDescription(id, "eigenmodes")).toBe("Eigensolve");
    expect(stageDescription(id, null)).toBe(id);
    expect(stageDescription("script-execution-demo", "relax")).toBe("Relax · script-execution-demo");
  });
});
