import { geometryEdgeIndex } from "@/kernel/api/codecs/quadraticGeometry";
import type { QuadraticGeometry } from "@/kernel/api/codecs/types";
import type { SectionInput } from "./localMeshSection";

type Point = number[];
type Net = Point[];
type Hit = { t:number; positive:boolean };
export type Interval = { lo:number; hi:number; marker:number; parent:number };
const faces = [[1,2,3,7,8,9],[0,3,2,6,5,9],[0,1,3,4,6,8],[0,2,1,5,4,7]];
const ambiguous = "Probe ambiguous along a face or at a tangency. Move it slightly.";

function mid(a:Point, b:Point) {
  return [(a[0]+b[0])*.5, (a[1]+b[1])*.5, (a[2]+b[2])*.5];
}

/** de Casteljau split of a triangular control net ordered A, B, C, AB, AC, BC. */
function split([a,b,c,ab,ac,bc]:Net) {
  const aa = mid(a,ab), bb = mid(b,ab), ad = mid(a,ac), cc = mid(c,ac), bd = mid(b,bc), cd = mid(c,bc);
  const u = mid(aa,bb), v = mid(ad,cc), w = mid(bd,cd);
  const uv = mid(aa,mid(ac,bc)), uw = mid(bb,mid(ac,bc)), vw = mid(cc,mid(ab,bc));
  return [[a,u,v,aa,ad,uv],[u,b,w,bb,uw,bd],[v,w,c,vw,cc,cd],[u,w,v,uw,uv,vw]];
}

function straddles(p:Net, k:number) {
  return p.some(a => a[k] <= 0) && p.some(a => a[k] >= 0);
}

/** Draw the trace of each original face without artificial child edges. */
function trace(p:Net, axis:number, depth:number, segments:Map<string,Net>) {
  if (!straddles(p,axis)) return;
  if (depth) {
    for (const child of split(p)) trace(child,axis,depth-1,segments);
    return;
  }
  const points = p.slice(0,3).filter(a => a[axis] === 0);
  for (let i=0; i<3; i++) {
    for (let j=i+1; j<3; j++) {
      const a = p[i], b = p[j];
      if (a[axis]*b[axis] < 0) {
        const t = a[axis]/(a[axis]-b[axis]);
        points.push(a.map((x,k) => k === axis ? 0 : (1-t)*x + t*b[k]));
      }
    }
  }
  if (points.length !== 2) return;
  const a = points[0].join(","), b = points[1].join(",");
  if (a !== b) segments.set(a < b ? a+"|"+b : b+"|"+a, points);
}

/** Subdivision can split one line of tangency into many collinear segments. */
function spansArea(segments:Map<string,Net>, axis:number) {
  const u=(axis+1)%3, v=(axis+2)%3;
  const points=Array.from(segments.values()).flat();
  const origin=points.reduce((a,b) => (a[0]-b[0] || a[1]-b[1] || a[2]-b[2]) <= 0 ? a : b);
  let length2=0, dx=0, dy=0;
  for (const p of points) {
    const x=p[u]-origin[u], y=p[v]-origin[v], radius2=x*x + y*y;
    if (radius2 > length2) {
      dx=x;
      dy=y;
      length2=radius2;
    }
  }
  return points.some(p => Math.abs(dx*(p[v]-origin[v])-dy*(p[u]-origin[u])) > 1e-14*length2);
}

function drawCell(net:Net, axis:number, offset:number, lines:number[]) {
  for (const point of net) point[axis] -= offset;
  const area = net.some(a => a[axis] < 0) && net.some(a => a[axis] > 0);
  if (!area && !faces.some(face => face.every(i => net[i][axis] === 0))) return false;
  const segments = new Map<string,Net>();
  for (const face of faces) {
    if (face.some(i => net[i][axis] !== 0)) trace(face.map(i => net[i]),axis,3,segments);
  }
  if (segments.size < 3 || !spansArea(segments,axis)) return false;
  if (lines.length/6 + segments.size > 1_000_000) {
    throw new Error("Section display limit exceeded (1,000,000 segments). Select a smaller cross-section.");
  }
  for (const points of segments.values()) {
    for (const p of points) {
      lines.push(axis === 0 ? offset : p[0], axis === 1 ? offset : p[1], axis === 2 ? offset : p[2]);
    }
  }
  return true;
}

function cross(a:Point, b:Point) {
  return a[0]*b[1]-a[1]*b[0];
}

/** Correct the flat approximation in local patch coordinates before clipping. */
function blend(x:Point, y:Point, z:Point, u:number, v:number) {
  return x.map((p,k) => (1-u-v)*p + u*y[k] + v*z[k]);
}

function refine([a,b,c,ab,ac,bc]:Net, u:number, v:number):Hit | undefined {
  if (Math.min(1-u-v,u,v) < -.1) return;
  for (let i=0; i<5; i++) {
    const w=1-u-v;
    const l=blend(a,ab,ac,u,v), m=blend(ab,b,bc,u,v), n=blend(ac,bc,c,u,v);
    const r=blend(l,m,n,u,v);
    const x=[2*(m[0]-l[0]),2*(m[1]-l[1])], y=[2*(n[0]-l[0]),2*(n[1]-l[1])];
    const det=cross(x,y);
    if (Math.abs(det)<=1e-14*Math.max(...x.map(Math.abs),...y.map(Math.abs))**2) throw new Error(ambiguous);
    const du=cross(r,y)/det, dv=cross(x,r)/det;
    if (Math.max(Math.abs(du),Math.abs(dv)) < 1e-13) {
      return Math.min(w,u,v)>=-1e-9 ? { t:r[2], positive:det>0 } : undefined;
    }
    u -= du;
    v -= dv;
    if (Math.min(1-u-v,u,v) < -.1) return;
  }
  throw new Error(ambiguous);
}

/** The first two coordinates vanish on the line. The last coordinate is its parameter. */
function crossings(p:Net, depth:number, hits:Hit[], budget:{ left:number }, finite:boolean) {
  if (!straddles(p,0) || !straddles(p,1)) return;
  if (finite && (p.every(q => q[2] < 0) || p.every(q => q[2] > 1))) return;
  if (--budget.left < 0) throw new Error(ambiguous);
  if (depth) {
    for (const child of split(p)) crossings(child,depth-1,hits,budget,finite);
    return;
  }
  const [a,b,c] = p;
  const x = cross(b,c), y = cross(c,a), z = cross(a,b), det = x+y+z;
  const scale = Math.max(...p.map(q => Math.max(Math.abs(q[0]),Math.abs(q[1]))));
  if (Math.abs(det) <= 1e-14*scale**2) {
    if (Math.max(Math.abs(x),Math.abs(y),Math.abs(z)) <= 1e-14*scale**2) throw new Error(ambiguous);
    return;
  }
  const hit = refine(p,y/det,z/det);
  if (hit && (!finite || (hit.t > 1e-10 && hit.t < 1-1e-10))) hits.push(hit);
}

function boundaryHits(net:Net, finite:boolean) {
  const hits:Hit[] = [];
  for (const face of faces) crossings(face.map(i => net[i]),18,hits,{ left:4096 },finite);
  const distinct:Hit[] = [];
  for (const hit of hits.sort((a,b) => a.t-b.t)) {
    const last = distinct.at(-1);
    if (last && hit.t-last.t <= 1e-10) {
      if (last.positive !== hit.positive) throw new Error(ambiguous);
      continue;
    }
    if (last?.positive === hit.positive) throw new Error(ambiguous);
    distinct.push(hit);
  }
  return distinct.map(hit => hit.t);
}

/** For an interior segment, classify one open interval by transverse ray parity. */
function contains(net:Net, t:number) {
  const [sx,sy,st] = [0,1,2].map(k => Math.max(...net.map(p => p[k]))-Math.min(...net.map(p => p[k])));
  if (Math.min(sx,sy,st)<=0) throw new Error(ambiguous);
  for (const [k,h] of [[.37,-.61],[-.71,.31],[.83,.91]]) {
    const ray = net.map(([x,y,z]) => [y/sy-k*x/sx,(z-t)/st-h*x/sx,x/sx]);
    try {
      const hits = boundaryHits(ray,false);
      if (hits.length%2===0 && hits.every(v => Math.abs(v)>1e-10)) {
        return hits.filter(v => v>0).length%2===1;
      }
    } catch (error) {
      if (!(error instanceof Error) || error.message !== ambiguous) throw error;
    }
  }
  throw new Error(ambiguous);
}

function collect(net:Net, parent:number, marker:number, intervals:Interval[]) {
  if (!straddles(net,0) || !straddles(net,1) || net.every(p => p[2] < 0) || net.every(p => p[2] > 1)) return;
  const bounds = [0,...boundaryHits(net,true),1];
  const startOutside = net.every(p => p[2] > 1e-10);
  const endOutside = net.every(p => p[2] < 1-1e-10);
  let inside = false;
  if (startOutside) {
    if (endOutside && bounds.length%2) throw new Error(ambiguous);
  } else if (endOutside) {
    inside = bounds.length%2===1;
  } else {
    let j=0;
    for (let i=1; i<bounds.length-1; i++) {
      if (bounds[i+1]-bounds[i] > bounds[j+1]-bounds[j]) j=i;
    }
    inside = contains(net,.5*(bounds[j]+bounds[j+1])) !== (j%2===1);
  }
  for (let i=0; i<bounds.length-1; i++) {
    if (inside) intervals.push({ lo:bounds[i], hi:bounds[i+1], marker, parent });
    inside = !inside;
    if (intervals.length > 100_000) throw new Error("Probe exceeds 100,000 intersections. Shorten it.");
  }
}

/** Cache the control net indices once per worker job, including all probes in the scan. */
export function quadraticQuery(input:SectionInput, geometry:QuadraticGeometry) {
  const { nodes, positions, types, offsets } = input;
  const { edges, pointsM } = geometry;
  if (edges.length%2 || pointsM.length*2 !== edges.length*3) throw new Error("Incomplete quadratic edge table.");
  const coords = new Float64Array(positions.length + pointsM.length);
  coords.set(positions);
  for (let i=0; i<edges.length; i+=2) {
    const a=3*edges[i], b=3*edges[i+1], e=3*i/2;
    for (let k=0; k<3; k++) {
      coords[positions.length+e+k] = 2*pointsM[e+k] - .5*(positions[a+k]+positions[b+k]);
    }
  }
  if (coords.some(x => !Number.isFinite(x))) throw new Error("Invalid quadratic control point.");
  const count = nodes.length/4;
  const indices = new Uint32Array(10*count);
  for (let i=0; i<count; i++) {
    if ((types && types[i] !== 1) || (offsets && offsets[i] !== i*4)) {
      throw new Error("Cross-sections require tetrahedra (Tet4).");
    }
    let at = 10*i+4;
    for (let j=0; j<4; j++) {
      const a = nodes[4*i+j];
      if (3*a >= positions.length) throw new Error("Missing section node.");
      indices[10*i+j] = 3*a;
      for (let k=j+1; k<4; k++) {
        indices[at++] = positions.length + 3*geometryEdgeIndex(edges,a,nodes[4*i+k]);
      }
    }
  }

  // The convex hull of all ten controls contains the mapped tetrahedron.
  function outside(i:number, axis:number, lo:number, hi:number) {
    let lower=false, upper=false;
    for (let j=10*i; j<10*i+10; j++) {
      const x = coords[indices[j]+axis];
      if (x<=hi) lower=true;
      if (x>=lo) upper=true;
      if (lower && upper) return false;
    }
    return true;
  }
  function net(i:number) {
    const points:Net = [];
    for (let j=10*i; j<10*i+10; j++) {
      const at = indices[j];
      points.push([coords[at],coords[at+1],coords[at+2]]);
    }
    return points;
  }

  function slice(axis:number, offset:number, limit:number) {
    const lines:number[] = [];
    let cells = 0;
    for (let i=0; i<count; i++) {
      if (outside(i,axis,offset,offset)) continue;
      if (drawCell(net(i),axis,offset,lines) && ++cells > limit) {
        throw new Error("Section display limit exceeded. Select a smaller cross-section.");
      }
    }
    return { lines:Float32Array.from(lines), cells };
  }

  function probe(start:Point, end:Point, markers:Uint32Array) {
    const d=end.map((x,k) => x-start[k]);
    const axis=d.map(Math.abs).indexOf(Math.max(...d.map(Math.abs)));
    const u=(axis+1)%3, v=(axis+2)%3;
    const lo=start.map((x,k) => Math.min(x,end[k])), hi=start.map((x,k) => Math.max(x,end[k]));
    const hits:Interval[] = [];
    for (let i=0; i<count; i++) {
      if (outside(i,u,lo[u],hi[u]) || outside(i,v,lo[v],hi[v]) || outside(i,axis,lo[axis],hi[axis])) continue;
      const projected = net(i).map(p => {
        const t=(p[axis]-start[axis])/d[axis];
        return [p[u]-start[u]-t*d[u],p[v]-start[v]-t*d[v],t];
      });
      collect(projected,i,markers[i],hits);
    }
    return hits;
  }
  return { slice, probe };
}
