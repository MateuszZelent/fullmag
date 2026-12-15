import type { JsonValue, SceneResource } from "@/kernel/api/apiTypes";
import { describe, expect, it } from "vitest";

import {
  buildAddMechanicalLoadMergePatch,
  buildDeleteMechanicalLoadMergePatch,
  buildUpdateMechanicalLoadMergePatch,
  extractSceneMechanicalLoads,
  parseMechanicalLoad,
} from "./mechanicalLoadAuthoring";

describe("mechanical load authoring", () => {
  it("parses the three canonical uniform load vectors and rejects unknown or malformed entries", () => {
    expect(parseMechanicalLoad({ kind: "body_force", f: [1, 2, 3] })).toEqual({
      kind: "body_force",
      f: [1, 2, 3],
    });
    expect(parseMechanicalLoad({ kind: "prescribed_strain", strain: [1, 2, 3, 4, 5, 6] })).toEqual({
      kind: "prescribed_strain",
      strain: [1, 2, 3, 4, 5, 6],
    });
    expect(parseMechanicalLoad({ kind: "prescribed_stress", stress: [1, 2, 3, 4, 5, 6] })).toEqual({
      kind: "prescribed_stress",
      stress: [1, 2, 3, 4, 5, 6],
    });
    expect(parseMechanicalLoad({ kind: "body_force", f: [1, 2] })).toBeNull();
    expect(parseMechanicalLoad({ kind: "future_load", payload: 4 })).toBeNull();
  });

  it("reads scene loads and only patches the complete mechanical_loads collection", () => {
    const rawLoads: JsonValue[] = [
      { kind: "body_force", f: [1, 2, 3], source: "catalog" },
      { kind: "prescribed_stress", stress: [0, 0, 1, 0, 0, 0] },
    ];
    const scene = { revision: 12, mechanical_loads: rawLoads } as unknown as SceneResource;

    expect(extractSceneMechanicalLoads(scene)).toEqual(rawLoads);
    expect(buildAddMechanicalLoadMergePatch(rawLoads, "prescribed_strain")).toEqual({
      mechanical_loads: [
        rawLoads[0],
        rawLoads[1],
        { kind: "prescribed_strain", strain: [0, 0, 0, 0, 0, 0] },
      ],
    });
    expect(extractSceneMechanicalLoads(null)).toEqual([]);
  });

  it("preserves opaque entries and extension fields when updating or deleting one load", () => {
    const rawLoads: JsonValue[] = [
      { kind: "body_force", f: [1, 2, 3], source: "catalog", metadata: { keep: true } },
      { kind: "future_load", payload: [4, 5] },
      { kind: "prescribed_stress", stress: [0, 0, 0, 0, 0, 0] },
    ];
    const update = buildUpdateMechanicalLoadMergePatch(rawLoads, 0, {
      kind: "prescribed_strain",
      strain: [0.1, 0, 0, 0, 0, 0],
    });

    expect(update).toEqual({
      mechanical_loads: [
        {
          kind: "prescribed_strain",
          strain: [0.1, 0, 0, 0, 0, 0],
          source: "catalog",
          metadata: { keep: true },
        },
        rawLoads[1],
        rawLoads[2],
      ],
    });
    expect(buildDeleteMechanicalLoadMergePatch(rawLoads, 1)).toEqual({
      mechanical_loads: [rawLoads[0], rawLoads[2]],
    });
  });
});
