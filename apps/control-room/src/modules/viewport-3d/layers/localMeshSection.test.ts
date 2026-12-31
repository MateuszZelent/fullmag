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

describe("quadratic sections of a conforming material interface", () => {
  // Analytic deformation z' = z - .4*x*(2-x-y-|z|). The exterior stays fixed.
  const positions = Float64Array.of(...mesh.positions, 0,0,-2);
  const edges = Uint32Array.of(0,1, 0,2, 0,3, 0,4, 1,2, 1,3, 1,4, 2,3, 2,4);
  const pointsM = Float64Array.from({ length: 27 }, (_, i) => {
    const j = 2*Math.floor(i/3), k = i%3;
    return i === 2 ? -.4 : (positions[3*edges[j]+k] + positions[3*edges[j+1]+k])/2;
  });
  const sample = { ...mesh, positions, offset:-.2, nodes:Uint32Array.of(0,1,2,3, 0,2,1,4),
    markers:Uint32Array.of(5,0), quadraticGeometry:{ edges, pointsM } };
  const probe = { start:[.5,.25,-2], end:[.5,.25,2], scan:{ axis:0, span:.5, count:3, marker:5 } };

  it("uses the curved boundary in both directions and across a parallel scan", () => {
    const cut = sectionMesh({ ...sample, probe });
    expect(cut.probeError).toBeUndefined();
    expect(cut.runs?.map(r => r.marker)).toEqual([null,0,5,null]);
    const back = lineProbe(sample,probe.end,probe.start).reverse();
    [.75,1,1.5,.75].forEach((value,i) => {
      expect(cut.runs?.[i].length).toBeCloseTo(value,8);
      expect(back[i].length).toBeCloseTo(value,8);
    });
    expect(cut.minimum?.best).toMatchObject({ cells:1, index:2 });
    expect(cut.minimum?.best?.length).toBeCloseTo(1.3,8);
    expect(cut.minimum?.best?.start[2]).toBeCloseTo(-.3,8);
    expect(sectionMesh({ ...sample, probe:{ ...probe, end:[.5,.25,.5] } }).minimum?.clipped).toBe(3);
  });
  it("counts a reentered parent once in a continuous run", () => {
    const a = [-.2,.25,-.2], b = [2.1,.25,-.2];
    const runs = lineProbe(sample,a,b);
    expect(runs.map(r => r.marker)).toEqual([null,0,5,0,null]);
    expect(runs[2].length).toBeCloseTo(Math.sqrt(1.75**2-2),8);
    const joined = lineProbe({ ...sample, markers:Uint32Array.of(5,5) },a,b);
    expect(joined[1].cells).toBe(2);
    expect(joined[1].length).toBeCloseTo(1.55,8);
  });
  it("shows a bulge missed by the corners and counts only parent cells", () => {
    const cut = sectionMesh(sample);
    expect(cut.cells).toBe(2);
    expect(sectionMesh({ ...sample,offset:-.41 }).cells).toBe(1);
    // The lower cell touches z=0 along two edges without a section of positive area.
    expect(sectionMesh({ ...sample,offset:0 }).cells).toBe(1);
    for (let i=2; i<cut.lines.length; i+=3) expect(cut.lines[i]).toBeCloseTo(-.2,6);
    expect(() => sectionMesh(sample,1)).toThrow(/limit/);
  });
  it("skips a tangent line even if display subdivision splits it into several segments", () => {
    const corners = positions.map((x, i) => i%3 === 2 ? x + (positions[i-2]-1)**2 : x);
    const midpoints = pointsM.map((_, i) => {
      const j = 2*Math.floor(i/3), k = i%3;
      const mid = (n:number) => (positions[3*edges[j]+n]+positions[3*edges[j+1]+n])/2;
      return k === 2 ? mid(k) + (mid(0)-1)**2 : mid(k);
    });
    const data = { ...sample, positions:corners, quadraticGeometry:{ edges, pointsM:midpoints } };
    expect(sectionMesh({ ...data, offset:0 }).cells).toBe(1);
    expect(sectionMesh({ ...data, offset:.125 }).cells).toBe(2);
  });
  it("ignores a tangency on the extension beyond the finite segment", () => {
    const a = [.1,.25,-.30625], b = [.3,.25,-.30625];
    for (const [start,end] of [[a,b],[b,a]]) {
      const runs = lineProbe(sample,start,end);
      expect(runs.map(r => r.marker)).toEqual([0]);
      expect(runs[0].length).toBeCloseTo(.2,10);
    }
  });
  it("does not mistake a clipped end very near a curved boundary for a full chord", () => {
    const scan = { axis:0, span:.002, count:3, marker:5 };
    const a = [.78101,1.21099,-.002189627998], b = [.78101,1.21099,.015];
    for (const [start,end] of [[a,b],[b,a]]) {
      expect(sectionMesh({ ...sample,probe:{ start,end,scan } }).minimum)
        .toEqual({ measured:0, clipped:3, count:3, best:null });
    }
  });
  it("preserves SI coordinates and rejects missing edges or a coplanar probe", () => {
    const nm = (v:number) => v*1e-9;
    const small = { ...sample, positions:positions.map(nm), quadraticGeometry:{ edges, pointsM:pointsM.map(nm) } };
    expect(lineProbe(small,probe.start.map(nm),probe.end.map(nm))[2].length*1e9).toBeCloseTo(1.5,8);
    expect(() => lineProbe(sample,[0,0,0],[0,1,0])).toThrow(/ambiguous/);
    const broken = { ...sample, quadraticGeometry:{ edges:edges.slice(2), pointsM:pointsM.slice(3) } };
    expect(() => sectionMesh(broken)).toThrow(/edge/);
    expect(() => lineProbe(broken,probe.start,probe.end)).toThrow(/edge/);
  });
});
