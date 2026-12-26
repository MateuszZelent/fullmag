import { describe, expect, it } from "vitest";
import type { LocalMeshRule } from "@/shared/domain/mesh/localRules";
import { targetAtPoint } from "./ruleAtPoint";

const rule: LocalMeshRule = {
  id: "x", name: "Spot", frame: "object", enabled: true, hmax: 2, transition: 2,
  target: { kind: "ball", center:[0,0,0], radius: 2 },
};

describe("size explanation in SI", () => {
  it("uses the local frame, transition, competing upper bounds and background", () => {
    const world: LocalMeshRule = { ...rule, frame:"world", id:"box", name:"Box", hmax:3,
      target: { kind:"box",center:[12,0,0],size:[8,2,2] } };
    expect(targetAtPoint([rule,world],6,[13,0,0],[3,0,0],[]).values)
      .toEqual([{ name:"Box", size:3 },{ name:"Spot", size:4 },{ name:"Bulk", size:6 }]);
    expect(targetAtPoint([{ ...rule,enabled:false }],6,[0,0,0],[0,0,0],[]).values).toHaveLength(1);
  });

  it("distinguishes a square rim from the core and uses exceptions and overrides", () => {
    const hit = { id:"L0:R1/L1:R1", layer:0, width:4, state:"overlap" as const, center:[0,0,0] as [number,number,number] };
    const rim: LocalMeshRule = { ...rule, transition:0, target:{kind:"layers",zone:"rim",state:"overlap"},
      overrides:{ [hit.id]:1 } };
    expect(targetAtPoint([rim],6,[0,0,0],[0,0,0],[hit]).values[0].size).toBe(6);
    expect(targetAtPoint([rim],6,[0,0,0],[2,2,0],[hit]).values[0].size).toBe(1);
    expect(targetAtPoint([{ ...rim,exclude:[hit.id] }],6,[0,0,0],[2,2,0],[hit]).values[0].size).toBe(6);
  });
});
