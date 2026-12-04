/**
 * viewport3DRenderPolicy — Central render pass policy for the v2 3D viewport.
 *
 * Ported from the legacy `renderPolicyV2.ts` pass table.  Each semantic
 * carries the full set of Three.js material/object properties that ensure
 * deterministic draw ordering, correct depth handling, and no Z-fighting
 * between coplanar surface/wireframe/overlay/selection passes.
 *
 * Usage:
 *   import { RENDER_POLICIES, applyRenderPolicy } from "./viewport3DRenderPolicy";
 *   // on a declarative R3F material:
 *   <meshBasicMaterial {...materialPolicyProps("solidSurface")} />
 *   // on the parent <mesh>:
 *   <mesh renderOrder={RENDER_POLICIES.solidSurface.renderOrder}>
 */

import { BackSide, DoubleSide, FrontSide, type Side } from "three";

export type RenderSemantic =
  | "solidSurface"
  | "contextSurface"
  | "contextSurfaceFront"
  | "airSurface"
  | "featureEdges"
  | "hiddenEdges"
  | "selectionShell"
  | "glyphs"
  | "points";

export interface RenderPolicy {
  transparent: boolean;
  depthWrite: boolean;
  depthTest: boolean;
  side: Side;
  renderOrder: number;
  polygonOffset: boolean;
  polygonOffsetFactor: number;
  polygonOffsetUnits: number;
}

export const RENDER_POLICIES: Record<RenderSemantic, RenderPolicy> = {
  solidSurface: {
    transparent: false,
    depthWrite: true,
    depthTest: true,
    side: DoubleSide,
    renderOrder: 0,
    polygonOffset: true,
    polygonOffsetFactor: 1,
    polygonOffsetUnits: 1,
  },
  contextSurface: {
    // Rozdzielone na dwa przebiegi dla powierzchni zamkniętych: BackSide (10) przed FrontSide (11).
    // Daje poprawną kolejność "tył przed przodem" przy non-commutative blending bez sortowania per-trójkąt.
    transparent: true,
    depthWrite: false,
    depthTest: true,
    side: BackSide,
    renderOrder: 10,
    polygonOffset: true,
    polygonOffsetFactor: 1,
    polygonOffsetUnits: 1,
  },
  contextSurfaceFront: {
    transparent: true,
    depthWrite: false,
    depthTest: true,
    side: FrontSide,
    renderOrder: 11,
    polygonOffset: true,
    polygonOffsetFactor: 1,
    polygonOffsetUnits: 1,
  },
  airSurface: {
    // Airbox zawsze po powierzchni magnetycznej — bryły się przenikają,
    // więc sortowanie po środkach bounding sphere dawało skokowe przełączanie.
    transparent: true,
    depthWrite: false,
    depthTest: true,
    side: BackSide,
    renderOrder: 20,
    polygonOffset: true,
    polygonOffsetFactor: 1,
    polygonOffsetUnits: 1,
  },
  featureEdges: {
    transparent: true,
    depthWrite: false,
    depthTest: true,
    side: DoubleSide,
    renderOrder: 30,
    polygonOffset: false,
    polygonOffsetFactor: 0,
    polygonOffsetUnits: 0,
  },
  hiddenEdges: {
    transparent: true,
    depthWrite: false,
    depthTest: false,
    side: DoubleSide,
    renderOrder: 31,
    polygonOffset: false,
    polygonOffsetFactor: 0,
    polygonOffsetUnits: 0,
  },
  selectionShell: {
    transparent: true,
    depthWrite: false,
    depthTest: true,
    side: DoubleSide,
    renderOrder: 50,
    polygonOffset: true,
    polygonOffsetFactor: -1,
    polygonOffsetUnits: -1,
  },
  glyphs: {
    transparent: false,
    depthWrite: true,
    depthTest: true,
    side: FrontSide,
    renderOrder: 6,
    polygonOffset: false,
    polygonOffsetFactor: 0,
    polygonOffsetUnits: 0,
  },
  points: {
    transparent: true,
    depthWrite: false,
    depthTest: true,
    side: DoubleSide,
    renderOrder: 40,
    polygonOffset: false,
    polygonOffsetFactor: 0,
    polygonOffsetUnits: 0,
  },
};

export interface SurfacePolicyOptions {
  /** Closed outward-wound solid can use FrontSide when opaque and uncut to eliminate coplanar bilayer interface fighting. */
  readonly closedSolid?: boolean;
  /** Active clip/trim/peel opens the solid interior and requires DoubleSide. */
  readonly cutOpen?: boolean;
}

/**
 * Resolves the effective surface policy based on opacity.
 * Opaque surfaces use `solidSurface` (no transparency sorting).
 * Semi-transparent surfaces fall back to `contextSurface`.
 */
export function resolveSurfacePolicy(
  opacity: number,
  options?: SurfacePolicyOptions,
): RenderPolicy {
  if (opacity < 1.0) {
    return RENDER_POLICIES.contextSurface;
  }
  if (options?.closedSolid && !options?.cutOpen) {
    return {
      ...RENDER_POLICIES.solidSurface,
      side: FrontSide,
    };
  }
  return RENDER_POLICIES.solidSurface;
}

/**
 * Returns the subset of policy props that can be spread directly onto
 * a declarative R3F material JSX element.
 */
export function materialPolicyProps(semantic: RenderSemantic): {
  transparent: boolean;
  depthWrite: boolean;
  depthTest: boolean;
  side: Side;
  polygonOffset: boolean;
  polygonOffsetFactor: number;
  polygonOffsetUnits: number;
} {
  const policy = RENDER_POLICIES[semantic];
  return {
    transparent: policy.transparent,
    depthWrite: policy.depthWrite,
    depthTest: policy.depthTest,
    side: policy.side,
    polygonOffset: policy.polygonOffset,
    polygonOffsetFactor: policy.polygonOffsetFactor,
    polygonOffsetUnits: policy.polygonOffsetUnits,
  };
}

/**
 * Returns material props for a surface pass that adapts to opacity.
 */
export function surfaceMaterialPolicyProps(
  opacity: number,
  options?: SurfacePolicyOptions,
): {
  transparent: boolean;
  depthWrite: boolean;
  depthTest: boolean;
  side: Side;
  polygonOffset: boolean;
  polygonOffsetFactor: number;
  polygonOffsetUnits: number;
} {
  const policy = resolveSurfacePolicy(opacity, options);
  return {
    transparent: policy.transparent,
    depthWrite: policy.depthWrite,
    depthTest: policy.depthTest,
    side: policy.side,
    polygonOffset: policy.polygonOffset,
    polygonOffsetFactor: policy.polygonOffsetFactor,
    polygonOffsetUnits: policy.polygonOffsetUnits,
  };
}

/**
 * Przebieg przedni dla powierzchni przezroczystej. Zwraca null dla
 * powierzchni nieprzezroczystej (solidSurface rysuje się jednym przebiegiem
 * z depthWrite:true, więc kolejność nie ma znaczenia).
 */
export function surfaceMaterialPolicyPropsFront(
  opacity: number,
): ReturnType<typeof materialPolicyProps> | null {
  return resolveSurfacePolicy(opacity).transparent
    ? materialPolicyProps("contextSurfaceFront")
    : null;
}
