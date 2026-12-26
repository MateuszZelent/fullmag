import type { LocalMeshRule, MeshVector } from "@/shared/domain/mesh/localRules";
import type { WoodpileCrossing } from "./woodpilePreview";

function delta(a: MeshVector, b: MeshVector): MeshVector {
  return [a[0]-b[0], a[1]-b[1], a[2]-b[2]];
}

export function crossingSize(hit: WoodpileCrossing, rule: LocalMeshRule | null) {
  if (!rule?.enabled || rule.exclude?.includes(hit.id)) return null;
  const target = rule.target;
  const matches = target.kind === "crossing" ? target.hit_id === hit.id
    : target.kind === "layers" && (target.layer == null || target.layer === hit.layer);
  return matches && target.inner_state === hit.inner_state && (!target.state || target.state === hit.state) ? rule.overrides?.[hit.id] ?? rule.hmax : null;
}

function manualDistance(rule: LocalMeshRule, cursor: MeshVector) {
  const t = rule.target;
  if (!t.center) return null;
  const d = delta(cursor, t.center);
  if (t.kind === "box" && t.size) return Math.hypot(...d.map((v,i) => Math.max(0, Math.abs(v)-t.size![i]/2)));
  if (t.kind === "point" || t.kind === "ball") return Math.max(0,Math.hypot(...d)-(t.radius ?? rule.hmax));
  const axis = t.end ? delta(t.end,t.center) : t.axis;
  if (!axis || t.radius == null) return null;
  const length = Math.hypot(...axis);
  if (!length) return null;
  const u = axis.map(n => n/length);
  let z = d.reduce((s,n,i) => s+n*u[i],0);
  if (t.end) z = Math.max(0,Math.min(length,z));
  const radial = Math.hypot(...d.map((n,i) => n-z*u[i]));
  const axial = t.end ? 0 : Math.max(0, Math.abs(z)-(t.height ?? t.thickness ?? rule.hmax)/2);
  return Math.hypot(Math.max(0, radial-t.radius), axial);
}

/** Explain geometric upper bounds only. Surface recovery and lower bounds remain mesher-owned. */
export function targetAtPoint(rules: readonly LocalMeshRule[], background: number | null,
  world: MeshVector, local: MeshVector, hits: readonly WoodpileCrossing[], fallbackRadius = 0) {
  const values: { name: string; size: number }[] = [];
  if (background && background > 0) values.push({ name:"Bulk", size:background });
  const unresolved: string[] = [];
  for (const rule of rules) {
    if (!rule.enabled) continue;
    const t = rule.target;
    let size = Infinity;
    function apply(h: number, d: number) {
      if (d <= 0) size = Math.min(size,h);
      else if (d < rule.transition && background) {
        size = Math.min(size,h+Math.max(0,background-h)*d/rule.transition);
      } else if (d < rule.transition) unresolved.push(rule.name);
    }
    if ((t.kind === "layers" || t.kind === "crossing") && t.zone !== "air") {
      for (const hit of hits) {
        const h = crossingSize(hit,rule);
        if (!h) continue;
        const radius = t.radius ?? (hit.width/2 || fallbackRadius);
        const [x,y,z] = delta(local, hit.center);
        apply(h,t.zone === "rim" ? Math.hypot(Math.max(Math.abs(x),Math.abs(y))-radius,z) -
          (t.thickness ?? radius/4) : Math.hypot(x,y,z)-radius);
      }
    } else {
      const d = manualDistance(rule, rule.frame === "world" ? world : local);
      if (d == null) unresolved.push(rule.name);
      else apply(rule.hmax,d);
    }
    if (Number.isFinite(size)) values.push({ name:rule.name, size });
  }
  return { values: values.sort((a,b) => a.size-b.size), unresolved };
}
