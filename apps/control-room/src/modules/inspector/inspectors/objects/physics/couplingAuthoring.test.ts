import { describe, expect, it } from "vitest";

import { buildCouplingHamiltonian, buildNewCoupling, couplingDraftError, isIecSurfaceSelector } from "./couplingAuthoring";
import { hydrateCouplingBaseline } from "./couplingShared";

const endpointOptions = [
  { value: "object::a", label: "A" },
  { value: "surface::a", label: "A surface" },
  { value: "object::b", label: "B" },
  { value: "surface::b", label: "B surface" },
];

function hydrate(record: Record<string, unknown> | null) {
  return hydrateCouplingBaseline({
    endpointOptions, isDraftRoute: !record, matchedResourceRecord: null,
    matchedSceneRecord: record, requestedCouplingId: "test",
  });
}

function coupling(parameters: Record<string, unknown>, kind = "interlayer_exchange") {
  return {
    coupling_id: "test", kind, enabled: true,
    source: { kind: "surface", object: "a", selector: "auto_facing" },
    target: { kind: "surface", object: "b", selector: "bottom" },
    parameters,
  };
}

describe("coupling authoring", () => {
  it.each([undefined, null, 0])("defaults absent J2 to zero (input %s)", (j2) => {
    const draft = hydrate(coupling({ kind: "interlayer_exchange", j1: -0.0007, j2 }));
    expect(draft.j2).toBe(0);
    expect(buildCouplingHamiltonian(draft)).toEqual({
      kind: "interlayer_exchange", parameters: { kind: "interlayer_exchange", j1: -0.0007, j2: 0 },
    });
  });

  it("preserves authored nonzero J2 and physical spacer data", () => {
    const binding = { version: "constant_iec.v1", requested_kind: "interlayer_exchange",
      spacer: { object_id: "ru", material: "Ru", thickness_m: 8e-10 } };
    const draft = hydrate(coupling({ kind: "interlayer_exchange", j1: -5e-4, j2: -2e-4, binding }));
    expect(draft.j2).toBe(-2e-4);
    expect(buildCouplingHamiltonian(draft).parameters).toEqual({
      kind: "interlayer_exchange", j1: -5e-4, j2: -2e-4, binding,
    });
  });

  it("creates versioned bilinear RKKY between distinct magnetic surfaces", () => {
    expect(buildNewCoupling("c", "rkky", "a", "b")).toEqual({
      coupling_id: "c", kind: "interlayer_exchange", enabled: true,
      source: { kind: "surface", object: "a", selector: "auto_facing" },
      target: { kind: "surface", object: "b", selector: "auto_facing" },
      parameters: { kind: "interlayer_exchange", j1: -1e-3, j2: 0,
        binding: { version: "constant_iec.v1", requested_kind: "rkky" } },
    });
    const draft = hydrate(null);
    expect(draft.endpointAKey).toBe("surface::a");
    expect(draft.endpointBKey).toBe("surface::b");
    expect(draft.endpointASurfaceSelector).toBe("auto_facing");
    expect(draft.endpointBSurfaceSelector).toBe("auto_facing");
    expect(couplingDraftError(draft)).toBeNull();
  });

  it("round trips versioned RKKY and prevents a nonzero biquadratic term", () => {
    const binding = { version: "constant_iec.v1", requested_kind: "rkky",
      spacer: { object_id: "ru", material: "Ru" } };
    const draft = hydrate(coupling({ kind: "interlayer_exchange", j1: -7e-4, j2: 0, binding }));
    expect(draft.kind).toBe("rkky");
    expect(buildCouplingHamiltonian(draft)).toEqual({
      kind: "interlayer_exchange",
      parameters: { kind: "interlayer_exchange", j1: -7e-4, j2: 0, binding },
    });
    expect(couplingDraftError({ ...draft, j2: -2e-4 })).toContain("J2 = 0");
  });

  it("retains legacy RKKY and direct exchange representations", () => {
    const legacy = hydrate(coupling({ kind: "rkky", j1: -3e-4 }, "rkky"));
    expect(buildCouplingHamiltonian(legacy)).toEqual({
      kind: "rkky", parameters: { kind: "rkky", j1: -3e-4 },
    });
    const direct = hydrate(coupling({ kind: "exchange", mode: "explicit",
      inter_exchange: 8e-12, scale: 0.75 }, "exchange"));
    expect(buildCouplingHamiltonian(direct)).toEqual({
      kind: "exchange", parameters: { kind: "exchange", mode: "explicit",
        inter_exchange: 8e-12, scale: 0.75 },
    });
  });

  it("rejects object endpoints, identical layers and unsupported IEC selectors", () => {
    const draft = hydrate(null);
    expect(couplingDraftError({ ...draft, endpointAKey: "object::a" })).toContain("surface endpoints");
    expect(couplingDraftError({ ...draft, endpointBKey: "surface::a" })).toContain("distinct");
    expect(couplingDraftError({ ...draft, endpointASurfaceSelector: "+z" })).toContain("selectors");
    expect(isIecSurfaceSelector("marker:FM_bottom")).toBe(true);
    expect(isIecSurfaceSelector("marker:")).toBe(false);
  });

  it("retains tabulated laws on edits and initializes new J1 + J2 without a biquadratic term", () => {
    const table = { kind: "interlayer_exchange_table", binding: {
      version: "table_iec.v1", requested_kind: "interlayer_exchange",
      spacer: { object_id: "ru", material: "Ru" },
    }, law: { version: "iec_table.v1", points: [{ d_m: 1e-9, j1: -2e-4, j2: 1e-5 }] } };
    expect(buildCouplingHamiltonian(hydrate(coupling(table))).parameters).toEqual(table);
    expect(buildNewCoupling("c", "interlayer_exchange", "a", "b").parameters).toEqual({
      kind: "interlayer_exchange", j1: -1e-3, j2: 0,
    });
    expect(buildNewCoupling("c", "exchange", "a", "b").parameters).toEqual({
      kind: "exchange", mode: "harmonic_mean",
    });
  });
});
