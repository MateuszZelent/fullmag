export type SectionInput = {
  nodes: Uint32Array;
  positions: Float32Array;
  types?: Uint32Array;
  markers?: Uint32Array;
  probe?: Probe;
  offsets?: Uint32Array;
  axis: number;
  offset: number;
};
export type Probe = { start: number[]; end: number[] };
type Run = { marker: number | null; length: number; cells: number };
export type MeshSection = { lines: Float32Array; cells: number; runs?: Run[]; probeError?: string };
export type SectionReply = MeshSection | { error: string };

/** Plane/tet intersection in SI. Degenerate edge and vertex contacts have no area. */
export function sectionMesh(input: SectionInput, limit = 100_000): MeshSection {
  const { axis, offset, nodes, positions, types, offsets } = input;
  const count = types?.length ?? nodes.length / 4;
  if (!Number.isInteger(count) || count * 4 !== nodes.length || positions.length % 3 ||
      (offsets && (offsets.length !== count + 1 || offsets[count] !== nodes.length)) ||
      ![0,1,2].includes(axis) || !Number.isFinite(offset)) {
    throw new Error("Expected complete tetrahedral topology and a finite plane.");
  }
  const lines: number[] = [];
  let cells = 0;
  const u = (axis+1)%3, v = (axis+2)%3;
  const ids = [0,0,0,0], d = [0,0,0,0];
  for (let i=0; i<count; i++) {
    if ((types && types[i] !== 1) || (offsets && offsets[i] !== i*4)) {
      throw new Error("Cross-sections require tetrahedra (Tet4).");
    }
    let below = 0, above = 0;
    for (let j=0; j<4; j++) {
      const id = 3*nodes[i*4+j];
      if (!Number.isFinite(positions[id]+positions[id+1]+positions[id+2])) {
        throw new Error("Missing or non-finite section node.");
      }
      ids[j] = id;
      const delta = positions[id+axis]-offset;
      d[j] = delta;
      if (delta < 0) below++;
      else if (delta > 0) above++;
    }
    if (below === 4 || above === 4) continue;
    const points: number[][] = [];
    for (let j=0; j<4; j++) {
      const a = ids[j];
      if (d[j] === 0) points.push([positions[a+u],positions[a+v]]);
      for (let k=j+1; k<4; k++) {
        if (d[j]*d[k] >= 0) continue;
        const b = ids[k], t = d[j]/(d[j]-d[k]);
        points.push([positions[a+u]*(1-t)+positions[b+u]*t,positions[a+v]*(1-t)+positions[b+v]*t]);
      }
    }
    if (points.length < 3) continue;
    if (++cells > limit) throw new Error("Section display limit exceeded. Select a smaller cross-section.");
    const x = points.reduce((s,p) => s+p[0],0) / points.length;
    const y = points.reduce((s,p) => s+p[1],0) / points.length;
    points.sort((a,b) => Math.atan2(a[1]-y,a[0]-x) - Math.atan2(b[1]-y,b[0]-x));
    const point = [0,0,0];
    point[axis] = offset;
    for (let j=0; j<points.length; j++) {
      for (const p of [points[j],points[(j+1)%points.length]]) {
        point[u] = p[0];
        point[v] = p[1];
        lines.push(point[0],point[1],point[2]);
      }
    }
  }
  const cut: MeshSection = { lines: Float32Array.from(lines), cells };
  if (input.probe) {
    try {
      cut.runs = lineProbe(input, input.probe.start, input.probe.end);
    } catch (error) {
      cut.probeError = error instanceof Error ? error.message : "Probe failed.";
    }
  }
  return cut;
}

function triple(a: number[], b: number[], c: number[]) {
  return a[0]*(b[1]*c[2]-b[2]*c[1]) + a[1]*(b[2]*c[0]-b[0]*c[2]) + a[2]*(b[0]*c[1]-b[1]*c[0]);
}

/** Intersect the nonnegative barycentric half-spaces of each Tet4 along a segment. */
export function lineProbe(input: SectionInput, start: number[], end: number[]): Run[] {
  const { nodes, positions, types, markers } = input;
  if (!markers || markers.length * 4 !== nodes.length || types?.some(t => t !== 1)) {
    throw new Error("Probe requires complete Tet4 material markers.");
  }
  const vector = end.map((n,j) => n-start[j]);
  const length = Math.hypot(...vector);
  if (start.length !== 3 || end.length !== 3 || !Number.isFinite(length) || !length) {
    throw new Error("Probe endpoints must be finite and distinct.");
  }
  const intervals: { lo: number; hi: number; marker: number }[] = [];
  const min = start.map((v,k) => Math.min(v,end[k]));
  const max = start.map((v,k) => Math.max(v,end[k]));
  const eps = 1e-10;
  cells: for (let i=0; i<nodes.length; i+=4) {
    const a=3*nodes[i], b=3*nodes[i+1], c=3*nodes[i+2], d=3*nodes[i+3];
    for (let j=0; j<3; j++) {
      if (Math.min(positions[a+j],positions[b+j],positions[c+j],positions[d+j]) > max[j] ||
          Math.max(positions[a+j],positions[b+j],positions[c+j],positions[d+j]) < min[j]) continue cells;
    }
    const edge = (k: number) => [positions[k]-positions[a],positions[k+1]-positions[a+1],positions[k+2]-positions[a+2]];
    const x=edge(b), y=edge(c), z=edge(d);
    const det = triple(x,y,z);
    if (!det || !Number.isFinite(det)) throw new Error("Invalid cell on probe.");
    function barycentric(p: number[]) {
      const t = p.map((v,k) => v-positions[a+k]);
      const u=triple(t,y,z)/det, v=triple(x,t,z)/det, w=triple(x,y,t)/det;
      return [u,v,w,1-u-v-w];
    }
    const p=barycentric(start), q=barycentric(end);
    let lo=0, hi=1;
    for (let j=0; j<4; j++) {
      const delta=q[j]-p[j];
      if (Math.abs(delta) <= eps) {
        if (p[j] < -eps) continue cells;
      } else if (delta > 0) lo=Math.max(lo,-p[j]/delta);
      else hi=Math.min(hi,-p[j]/delta);
    }
    if (hi-lo > eps) intervals.push({ lo,hi,marker:markers[i/4] });
    if (intervals.length > 100_000) throw new Error("Probe exceeds 100,000 intersections. Shorten it.");
  }
  const runs: Run[] = [];
  let cursor = 0;
  for (const { lo,hi,marker } of intervals.sort((a,b) => a.lo-b.lo)) {
    if (lo < cursor-eps) throw new Error("Probe ambiguous on a shared face. Offset it slightly.");
    if (lo > cursor+eps) runs.push({ marker:null, length:(lo-cursor)*length, cells:0 });
    if (runs.at(-1)?.marker !== marker) runs.push({ marker, length:0, cells:0 });
    const run = runs[runs.length-1];
    run.length += (hi-lo)*length;
    run.cells++;
    cursor = hi;
  }
  if (cursor < 1-eps) runs.push({marker:null,length:(1-cursor)*length,cells:0});
  return runs;
}
