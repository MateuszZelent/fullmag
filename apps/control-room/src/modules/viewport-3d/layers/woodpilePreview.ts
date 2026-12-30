import { BufferGeometry, Float32BufferAttribute } from "three";
import { woodpileMetrics, type WoodpileParams } from "@/shared/domain/geometry/woodpile";
import type { MeshVector } from "@/shared/domain/mesh/localRules";

export interface WoodpileCrossing {
  id: string;
  layer: number;
  center: MeshVector;
  state: "overlap" | "gap" | "tangent";
  inner_state?: "overlap" | "gap" | "tangent";
  width: number;
}

export function woodpileRods(p: WoodpileParams) {
  const rods = [];
  for (let layer = 0; layer < p.layers; layer++) {
    const z = (layer - (p.layers - 1) / 2) * p.axis_spacing;
    const shift = layer % 4 >= 2 ? p.stagger : 0;
    for (let j = 0; j < p.rods_per_layer; j++) {
      const offset = (j - (p.rods_per_layer - 1) / 2) * p.pitch + shift;
      const center: MeshVector = layer % 2 ? [offset, 0, z] : [0, offset, z];
      rods.push({ layer, center, id: `L${layer}:R${j}` });
    }
  }
  return rods;
}

export function woodpileCrossings(p: WoodpileParams, layerFilter?: number, rodFilter?: number): WoodpileCrossing[] {
  const rods = woodpileRods(p);
  const hits: WoodpileCrossing[] = [];
  const n = p.rods_per_layer;
  const { state, width, inner_state } = woodpileMetrics(p);
  for (let layer = 0; layer + 1 < p.layers; layer++) {
    if (layerFilter !== undefined && layer !== layerFilter) continue;
    for (let i = 0; i < n; i++) {
      if (rodFilter != null && rodFilter !== i) continue;
      const a = rods[layer * n + i]!;
      for (let j = 0; j < n; j++) {
        const b = rods[(layer + 1) * n + j]!;
        hits.push({
          id: a.id + "/" + b.id, state, width, layer, ...(inner_state ? { inner_state } : {}),
          center: [a.center[0] + b.center[0], a.center[1] + b.center[1], (a.center[2] + b.center[2]) / 2],
        });
      }
    }
  }
  return hits;
}

/** Boundary of hypot(max(abs(x),abs(y))-radius,z) <= thickness. */
export function rimPreview(radius: number, thickness: number) {
  const values: number[] = [], indices: number[] = [];
  const steps = 20;
  const end = Math.acos(-Math.min(1,radius/thickness));
  for (let i=0; i<=steps; i++) {
    const angle = end*(2*i/steps-1);
    const r = Math.max(0, radius + thickness*Math.cos(angle));
    const z = thickness*Math.sin(angle);
    values.push(r,r,z, -r,r,z, -r,-r,z, r,-r,z);
    if (!i) continue;
    for (let side=0; side<4; side++) {
      const a=(i-1)*4+side, b=(i-1)*4+(side+1)%4;
      indices.push(a,b,a+4, b,b+4,a+4);
    }
  }
  return { points: Float32Array.from(values), index: Uint16Array.from(indices) };
}

/** Straight sides need intermediate vertices in the CAD Points view. */
export function shaftPreviewSegments(length: number, minorRadius: number): number {
  return Math.max(2, Math.min(32, Math.ceil(length / minorRadius)));
}

/** Outer envelope only. Shared-domain cut faces come from the published topology. */
export function buildWoodpileEnvelope(p: WoodpileParams): BufferGeometry {
  const rods = woodpileRods(p);
  const segments = rods.length > 128 ? 12 : 32;
  const steps = segments / 4;
  const straight = p.length / 2 - p.radius;
  const shaftSteps = rods.length > 128 ? 4 : shaftPreviewSegments(2 * straight, Math.min(p.radius, p.half_height));
  const lastRing = 2 * steps + shaftSteps;
  const vertices: number[] = [];
  const normals: number[] = [];
  const indices: number[] = [];
  for (const { layer, center: [x, y, z] } of rods) {
    const start = vertices.length / 3;
    for (let ring = 0; ring <= lastRing; ring++) {
      // Hold the cap angle at zero along the shaft, then resume the cap arc.
      const shaftRing = Math.max(0, Math.min(shaftSteps, ring - steps));
      const angle = (ring - steps - shaftRing) * Math.PI / (2 * steps);
      const longitudinal = straight * (2 * shaftRing / shaftSteps - 1) + p.radius * Math.sin(angle);
      for (let j = 0; j < segments; j++) {
        const theta = 2 * Math.PI * j / segments;
        const lateral = Math.cos(theta) * Math.cos(angle);
        const vertical = Math.sin(theta) * Math.cos(angle);
        const cross = p.radius * lateral;
        vertices.push(x + (layer % 2 ? -cross : longitudinal),
          y + (layer % 2 ? longitudinal : cross), z + p.half_height * vertical);
        const normal: MeshVector = [Math.sin(angle) / p.radius, lateral / p.radius, vertical / p.half_height];
        const len = Math.hypot(...normal);
        normals.push((layer % 2 ? -normal[1] : normal[0]) / len,
          (layer % 2 ? normal[0] : normal[1]) / len, normal[2] / len);
        if (!ring) continue;
        const a = start + (ring - 1) * segments + j;
        const b = start + (ring - 1) * segments + (j + 1) % segments;
        if (ring > 1) indices.push(a, b, a + segments);
        if (ring < lastRing) indices.push(b, b + segments, a + segments);
      }
    }
  }
  const geometry = new BufferGeometry();
  geometry.setAttribute("position", new Float32BufferAttribute(vertices, 3));
  geometry.setAttribute("normal", new Float32BufferAttribute(normals, 3));
  geometry.setIndex(indices);
  geometry.computeBoundingBox();
  geometry.computeBoundingSphere();
  return geometry;
}
