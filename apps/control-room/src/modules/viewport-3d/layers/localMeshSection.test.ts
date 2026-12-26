import { describe, expect, it } from "vitest";
import { lineProbe, sectionMesh, type SectionInput } from "./localMeshSection";

const mesh: SectionInput = {
  nodes: Uint32Array.of(0, 1, 2, 3),
  positions: Float32Array.of(0,0,0, 2,0,0, 0,2,0, 0,0,2),
  axis: 2, offset: 1,
};
describe("local mesh cross-sections", () => {
  it("cuts actual tetrahedra and keeps the requested plane in world coordinates", () => {
    const cut = sectionMesh(mesh);
    expect(cut.cells).toBe(1);
    expect(cut.lines).toHaveLength(18);
    for (let i=0; i<cut.lines.length; i+=3) {
      expect(cut.lines[i+2]).toBe(1);
      expect(cut.lines[i]+cut.lines[i+1]).toBeLessThanOrEqual(1);
    }
    expect(sectionMesh({ ...mesh, offset: 2 }).cells).toBe(0);
    expect(sectionMesh({ ...mesh, offset: 0 }).cells).toBe(1);
  });
  it("separates air, material and intervals outside the mesh and flags ambiguous probes", () => {
    const sample = { ...mesh, nodes: Uint32Array.of(0,1,2,3, 0,2,1,4),
      positions: Float32Array.of(...mesh.positions,0,0,-2), markers: Uint32Array.of(5,0) };
    const runs = lineProbe(sample,[.25,.25,-2],[.25,.25,2]);
    expect(runs.map(r => r.marker)).toEqual([null,0,5,null]);
    expect(runs.map(r => r.length)).toEqual([.5,1.5,1.5,.5]);
    expect(() => lineProbe(sample,[0,0,0],[1,0,0])).toThrow(/ambiguous/);
    expect(() => lineProbe(sample,[0,0,0],[0,0,0])).toThrow(/distinct/);
  });
  it("compares complete chords only and tracks misses and clipped probes", () => {
    const sample = { ...mesh, markers: Uint32Array.of(5) };
    const scan = { axis:0, span:.5, count:3, marker:5 };
    const probe = { start:[.5,.25,-2], end:[.5,.25,2], scan };
    const result = sectionMesh({ ...sample, probe });
    expect(result.minimum).toEqual({ measured:3, clipped:0, count:3, best:{
      index:2, length:1, cells:1, offset:.25, start:[.75,.25,0], end:[.75,.25,1],
    } });
    expect(sectionMesh({ ...sample, probe:{ ...probe, end:[.5,.25,.5] } }).minimum)
      .toEqual({ measured:0, clipped:3, count:3, best:null });
    expect(sectionMesh({ ...sample, probe:{ ...probe, scan:{ ...scan, marker:0 } } }).minimum)
      .toEqual({ measured:0, clipped:0, count:3, best:null });
    for (const change of [{ count:4 }, { count:35 }, { marker:-1 }, { span:0 }, { axis:2 }]) {
      expect(sectionMesh({ ...sample, probe:{ ...probe, scan:{ ...scan, ...change } } }).probeError).toBeTruthy();
    }
  });
  it("orders the edges of a quadrilateral and rejects truncation", () => {
    const positions = Float32Array.of(0,0,0, 0,1,0, 1,0,1, 0,0,1);
    const input = { ...mesh, positions, types: Uint32Array.of(1), offsets: Uint32Array.of(0,4), offset:.5 };
    const { lines } = sectionMesh(input);
    expect(lines).toHaveLength(24);
    for (let i=0; i<lines.length; i+=6) {
      expect(Math.hypot(lines[i]-lines[i+3],lines[i+1]-lines[i+4])).toBeCloseTo(.5);
    }
    expect(() => sectionMesh(input, 0)).toThrow(/limit/);
    expect(() => sectionMesh({ ...input, types: Uint32Array.of(2) })).toThrow(/tetra/);
    expect(() => sectionMesh({ ...input, nodes: Uint32Array.of(0,1,2,4) })).toThrow(/node/);
  });
});
