import { Color, type ColorRepresentation, type Material, Vector3 } from "three";

import type { Viewport3DBounds } from "./viewport3dRenderModel";
import {
  resolveViewport3DDynamicPeelRange,
  resolveViewport3DTrimBoxWorld,
  resolveViewport3DTrimCornerWorld,
  resolveViewport3DTrimPlane,
  type Viewport3DDynamicCameraPeelState,
  type Viewport3DTrimState,
} from "./viewport3dTrimModel";

export interface Viewport3DSharedTrimUniforms {
  readonly uFmTrimMode: { value: number };
  readonly uFmTrimInvert: { value: number };
  readonly uFmTrimPlaneNormal: { value: Vector3 };
  readonly uFmTrimPlaneConstant: { value: number };
  readonly uFmTrimBoxMin: { value: Vector3 };
  readonly uFmTrimBoxMax: { value: Vector3 };
  readonly uFmTrimCornerOrigin: { value: Vector3 };
  readonly uFmTrimCornerSign: { value: Vector3 };
  readonly uFmPeelEnabled: { value: number };
  readonly uFmPeelMode: { value: number };
  readonly uFmPeelStyle: { value: number };
  readonly uFmPeelNear: { value: number };
  readonly uFmPeelFar: { value: number };
  readonly uFmPeelCamPos: { value: Vector3 };
  readonly uFmPeelCamForward: { value: Vector3 };
  readonly uFmPeelHighlightRim: { value: number };
  readonly uFmPeelRimColor: { value: Color };
}

export interface Viewport3DMaterialTrimGateUniforms {
  readonly uFmTrimApply: { value: number };
  readonly uFmPeelApply: { value: number };
  readonly uFmIsCutCap: { value: number };
}

export function createViewport3DSharedTrimUniforms(): Viewport3DSharedTrimUniforms {
  return {
    uFmTrimMode: { value: 0 },
    uFmTrimInvert: { value: 0 },
    uFmTrimPlaneNormal: { value: new Vector3(-1, 0, 0) },
    uFmTrimPlaneConstant: { value: 0 },
    uFmTrimBoxMin: { value: new Vector3(-1e30, -1e30, -1e30) },
    uFmTrimBoxMax: { value: new Vector3(1e30, 1e30, 1e30) },
    uFmTrimCornerOrigin: { value: new Vector3(0, 0, 0) },
    uFmTrimCornerSign: { value: new Vector3(1, -1, 1) },
    uFmPeelEnabled: { value: 0 },
    uFmPeelMode: { value: 0 },
    uFmPeelStyle: { value: 0 },
    uFmPeelNear: { value: 0 },
    uFmPeelFar: { value: 1 },
    uFmPeelCamPos: { value: new Vector3(0, 0, 1) },
    uFmPeelCamForward: { value: new Vector3(0, 0, -1) },
    uFmPeelHighlightRim: { value: 1 },
    uFmPeelRimColor: { value: new Color().setRGB(0.22, 0.74, 0.97) },
  };
}

/**
 * Single imperative uniform block shared by all 3D viewport geometry materials.
 * Mutating `.value` inside `useFrame` updates every shader in O(1) with zero
 * React re-renders and zero program recompilation.
 */
export const sharedViewport3DTrimUniforms: Viewport3DSharedTrimUniforms =
  createViewport3DSharedTrimUniforms();

const SCRATCH_RIM_COLOR = new Color();

/**
 * Updates the shared GPU uniforms from trim/peel state and current camera pose.
 * Returns `true` if any uniform value meaningfully changed.
 */
export function syncViewport3DSharedTrimUniforms({
  bounds,
  cameraForward,
  cameraPosition,
  orthographicViewSpan = null,
  peel,
  peelBounds,
  rimColor,
  trim,
  uniforms = sharedViewport3DTrimUniforms,
}: {
  readonly bounds: Viewport3DBounds | null;
  readonly cameraForward: readonly [number, number, number];
  readonly cameraPosition: readonly [number, number, number];
  readonly orthographicViewSpan?: number | null;
  readonly peel: Viewport3DDynamicCameraPeelState;
  readonly peelBounds?: Viewport3DBounds | null;
  readonly rimColor?: ColorRepresentation;
  readonly trim: Viewport3DTrimState;
  readonly uniforms?: Viewport3DSharedTrimUniforms;
}): boolean {
  let changed = false;
  const setNum = (cell: { value: number }, next: number, eps = 1e-12) => {
    if (Math.abs(cell.value - next) > eps) {
      cell.value = next;
      changed = true;
    }
  };
  const setVec = (
    cell: { value: Vector3 },
    x: number,
    y: number,
    z: number,
    eps = 1e-12,
  ) => {
    const v = cell.value;
    if (
      Math.abs(v.x - x) > eps ||
      Math.abs(v.y - y) > eps ||
      Math.abs(v.z - z) > eps
    ) {
      v.set(x, y, z);
      changed = true;
    }
  };

  const modeCode =
    !bounds || trim.mode === "off"
      ? 0
      : trim.mode === "plane"
        ? 1
        : trim.mode === "box"
          ? 2
          : 3;
  setNum(uniforms.uFmTrimMode, modeCode, 0.1);
  setNum(uniforms.uFmTrimInvert, trim.invert ? 1 : 0, 0.1);

  if (bounds) {
    const posEps = Math.max(bounds.radius * 1e-7, 1e-15);
    if (modeCode === 1) {
      const plane = resolveViewport3DTrimPlane(trim, bounds);
      setVec(
        uniforms.uFmTrimPlaneNormal,
        plane.normal[0],
        plane.normal[1],
        plane.normal[2],
        1e-7,
      );
      setNum(uniforms.uFmTrimPlaneConstant, plane.constant, posEps);
    } else if (modeCode === 2) {
      const box = resolveViewport3DTrimBoxWorld(trim, bounds);
      setVec(uniforms.uFmTrimBoxMin, box.min[0], box.min[1], box.min[2], posEps);
      setVec(uniforms.uFmTrimBoxMax, box.max[0], box.max[1], box.max[2], posEps);
    } else if (modeCode === 3) {
      const corner = resolveViewport3DTrimCornerWorld(trim, bounds);
      setVec(
        uniforms.uFmTrimCornerOrigin,
        corner.origin[0],
        corner.origin[1],
        corner.origin[2],
        posEps,
      );
      setVec(
        uniforms.uFmTrimCornerSign,
        corner.sign[0],
        corner.sign[1],
        corner.sign[2],
        0.1,
      );
    }
  }

  const effectivePeelBounds = peelBounds ?? bounds;
  const peelRange = resolveViewport3DDynamicPeelRange({
    bounds: effectivePeelBounds,
    cameraForward,
    cameraPosition,
    orthographicViewSpan,
    peel,
  });
  const peelEnabledNum = peel.enabled && effectivePeelBounds ? 1 : 0;
  setNum(uniforms.uFmPeelEnabled, peelEnabledNum, 0.1);
  setNum(uniforms.uFmPeelMode, peel.mode === "radial-sphere" ? 1 : 0, 0.1);
  setNum(uniforms.uFmPeelStyle, peel.style === "dither" ? 1 : 0, 0.1);
  setNum(uniforms.uFmPeelHighlightRim, peel.highlightRim ? 1 : 0, 0.1);

  if (peelEnabledNum === 1 && effectivePeelBounds) {
    const peelEps = Math.max(effectivePeelBounds.radius * 1e-6, 1e-15);
    setNum(uniforms.uFmPeelNear, peelRange.near, peelEps);
    setNum(uniforms.uFmPeelFar, peelRange.far, peelEps);
    const fwdLen = Math.hypot(
      cameraForward[0],
      cameraForward[1],
      cameraForward[2],
    );
    const fx = fwdLen > 1e-24 ? cameraForward[0] / fwdLen : 0;
    const fy = fwdLen > 1e-24 ? cameraForward[1] / fwdLen : 0;
    const fz = fwdLen > 1e-24 ? cameraForward[2] / fwdLen : -1;
    setVec(
      uniforms.uFmPeelCamPos,
      cameraPosition[0],
      cameraPosition[1],
      cameraPosition[2],
      peelEps,
    );
    setVec(uniforms.uFmPeelCamForward, fx, fy, fz, 1e-6);
  }

  if (rimColor) {
    SCRATCH_RIM_COLOR.set(rimColor);
    if (
      Math.abs(uniforms.uFmPeelRimColor.value.r - SCRATCH_RIM_COLOR.r) > 1e-4 ||
      Math.abs(uniforms.uFmPeelRimColor.value.g - SCRATCH_RIM_COLOR.g) > 1e-4 ||
      Math.abs(uniforms.uFmPeelRimColor.value.b - SCRATCH_RIM_COLOR.b) > 1e-4
    ) {
      uniforms.uFmPeelRimColor.value.copy(SCRATCH_RIM_COLOR);
      changed = true;
    }
  }

  return changed;
}

export const VIEWPORT_3D_TRIM_VERTEX_PARS_GLSL = `
varying vec3 vFmTrimWorldPos;
`;

export const VIEWPORT_3D_TRIM_VERTEX_BODY_GLSL = `
{
  vec4 fmTrimWp = vec4(transformed, 1.0);
  #ifdef USE_INSTANCING
    fmTrimWp = instanceMatrix * fmTrimWp;
  #endif
  fmTrimWp = modelMatrix * fmTrimWp;
  vFmTrimWorldPos = fmTrimWp.xyz;
}
`;

export const VIEWPORT_3D_TRIM_SHADER_VERTEX_BODY_GLSL = `
{
  vec4 fmTrimWp = modelMatrix * vec4(position, 1.0);
  vFmTrimWorldPos = fmTrimWp.xyz;
}
`;

export const VIEWPORT_3D_TRIM_FRAGMENT_PARS_GLSL = `
uniform float uFmTrimMode;
uniform float uFmTrimInvert;
uniform vec3 uFmTrimPlaneNormal;
uniform float uFmTrimPlaneConstant;
uniform vec3 uFmTrimBoxMin;
uniform vec3 uFmTrimBoxMax;
uniform vec3 uFmTrimCornerOrigin;
uniform vec3 uFmTrimCornerSign;
uniform float uFmPeelEnabled;
uniform float uFmPeelMode;
uniform float uFmPeelStyle;
uniform float uFmPeelNear;
uniform float uFmPeelFar;
uniform vec3 uFmPeelCamPos;
uniform vec3 uFmPeelCamForward;
uniform float uFmPeelHighlightRim;
uniform vec3 uFmPeelRimColor;
uniform float uFmTrimApply;
uniform float uFmPeelApply;
uniform float uFmIsCutCap;
varying vec3 vFmTrimWorldPos;

float fmTrimInterleavedGradientNoise(vec2 screenPos) {
  vec3 magic = vec3(0.06711056, 0.00583715, 52.9829189);
  return fract(magic.z * fract(dot(screenPos, magic.xy)));
}

void fmEvaluateTrimAndPeel(inout vec3 fmRgb, inout float fmAlpha) {
  if (uFmTrimApply > 0.5 && uFmIsCutCap < 0.5 && uFmTrimMode > 0.5) {
    if (uFmTrimMode < 1.5) {
      float d = dot(uFmTrimPlaneNormal, vFmTrimWorldPos) + uFmTrimPlaneConstant;
      if (d < 0.0) discard;
    } else if (uFmTrimMode < 2.5) {
      bool insideBox =
        vFmTrimWorldPos.x >= uFmTrimBoxMin.x && vFmTrimWorldPos.x <= uFmTrimBoxMax.x &&
        vFmTrimWorldPos.y >= uFmTrimBoxMin.y && vFmTrimWorldPos.y <= uFmTrimBoxMax.y &&
        vFmTrimWorldPos.z >= uFmTrimBoxMin.z && vFmTrimWorldPos.z <= uFmTrimBoxMax.z;
      if (uFmTrimInvert > 0.5 ? insideBox : !insideBox) discard;
    } else {
      vec3 rel = (vFmTrimWorldPos - uFmTrimCornerOrigin) * uFmTrimCornerSign;
      bool inCorner = rel.x > 0.0 && rel.y > 0.0 && rel.z > 0.0;
      if (uFmTrimInvert > 0.5 ? !inCorner : inCorner) discard;
    }
  }

  if (uFmPeelApply > 0.5 && uFmPeelEnabled > 0.5) {
    vec3 fromCam = vFmTrimWorldPos - uFmPeelCamPos;
    float camDist = uFmPeelMode > 0.5
      ? length(fromCam)
      : dot(fromCam, uFmPeelCamForward);
    if (camDist <= uFmPeelNear) discard;
    if (camDist < uFmPeelFar) {
      float denom = max(uFmPeelFar - uFmPeelNear, 1e-30);
      float peelFactor = smoothstep(0.0, 1.0, (camDist - uFmPeelNear) / denom);
      if (uFmPeelStyle > 0.5) {
        if (peelFactor < fmTrimInterleavedGradientNoise(gl_FragCoord.xy)) {
          discard;
        }
      } else {
        fmAlpha *= peelFactor;
      }
      if (uFmPeelHighlightRim > 0.5) {
        float rim = 4.0 * peelFactor * (1.0 - peelFactor);
        fmRgb = mix(fmRgb, uFmPeelRimColor, rim * 0.28);
      }
    }
  }
}
`;

const MATERIAL_TRIM_GATE_KEY = "__fmTrimGateUniforms";
const MATERIAL_TRIM_PATCHED_KEY = "__fmTrimPatched";
const MATERIAL_TRIM_LAST_TRANSPARENT_KEY = "__fmTrimLastTransparent";
const MATERIAL_TRIM_LAST_SIDE_KEY = "__fmTrimLastSide";

/**
 * Built-in Three.js materials bake `#define OPAQUE` and `#define DOUBLE_SIDED`
 * into the compiled shader program and do not recompile when `transparent` or
 * `side` mutates declaratively unless `material.needsUpdate = true`.
 * Tracks the last applied pair on `material.userData` and marks `needsUpdate`
 * strictly when either flag transitions.
 */
export function syncViewport3DMaterialProgramFlags(
  material: Material | null | undefined,
): void {
  if (!material || !material.userData) return;
  const userData = material.userData as Record<string, unknown>;
  const prevTransparent = userData[MATERIAL_TRIM_LAST_TRANSPARENT_KEY];
  const prevSide = userData[MATERIAL_TRIM_LAST_SIDE_KEY];
  const nextTransparent = Boolean(material.transparent);
  const nextSide = material.side;
  userData[MATERIAL_TRIM_LAST_TRANSPARENT_KEY] = nextTransparent;
  userData[MATERIAL_TRIM_LAST_SIDE_KEY] = nextSide;
  if (
    (prevTransparent !== undefined && prevTransparent !== nextTransparent) ||
    (prevSide !== undefined && prevSide !== nextSide)
  ) {
    material.needsUpdate = true;
  }
}

export interface ApplyViewport3DTrimPatchOptions {
  readonly trimApply?: boolean;
  readonly peelApply?: boolean;
  readonly isCutCap?: boolean;
  readonly uniforms?: Viewport3DSharedTrimUniforms;
}

/**
 * Patches any built-in Three.js material (`MeshBasicMaterial`, `MeshLambertMaterial`,
 * `MeshStandardMaterial`, `MeshMatcapMaterial`, `LineBasicMaterial`, `PointsMaterial`)
 * with 3D Trim and Dynamic Camera Proximity Peel uniforms and GLSL logic.
 * Safe to call repeatedly — updates gate uniforms in-place without recompiling.
 */
export function applyViewport3DTrimShaderPatch(
  material: Material | null | undefined,
  options: ApplyViewport3DTrimPatchOptions = {},
): Viewport3DMaterialTrimGateUniforms | null {
  if (!material || !material.userData) return null;
  const userData = material.userData as Record<string, unknown>;
  let gate = userData[MATERIAL_TRIM_GATE_KEY] as
    | Viewport3DMaterialTrimGateUniforms
    | undefined;
  if (!gate) {
    gate = {
      uFmTrimApply: { value: options.trimApply === false ? 0 : 1 },
      uFmPeelApply: { value: options.peelApply === false ? 0 : 1 },
      uFmIsCutCap: { value: options.isCutCap ? 1 : 0 },
    };
    userData[MATERIAL_TRIM_GATE_KEY] = gate;
  } else {
    if (options.trimApply !== undefined) {
      gate.uFmTrimApply.value = options.trimApply ? 1 : 0;
    }
    if (options.peelApply !== undefined) {
      gate.uFmPeelApply.value = options.peelApply ? 1 : 0;
    }
    if (options.isCutCap !== undefined) {
      gate.uFmIsCutCap.value = options.isCutCap ? 1 : 0;
    }
  }

  if (userData[MATERIAL_TRIM_PATCHED_KEY]) {
    syncViewport3DMaterialProgramFlags(material);
    return gate;
  }
  userData[MATERIAL_TRIM_PATCHED_KEY] = true;
  userData[MATERIAL_TRIM_LAST_TRANSPARENT_KEY] = Boolean(material.transparent);
  userData[MATERIAL_TRIM_LAST_SIDE_KEY] = material.side;

  const shared = options.uniforms ?? sharedViewport3DTrimUniforms;
  const previousOnBeforeCompile = material.onBeforeCompile;
  const previousCacheKey = material.customProgramCacheKey?.bind(material);

  material.onBeforeCompile = (shader, renderer) => {
    previousOnBeforeCompile?.call(material, shader, renderer);
    Object.assign(shader.uniforms, shared, gate);

    if (!shader.vertexShader.includes("vFmTrimWorldPos")) {
      shader.vertexShader = shader.vertexShader
        .replace(
          "#include <common>",
          `#include <common>\n${VIEWPORT_3D_TRIM_VERTEX_PARS_GLSL}`,
        )
        .replace(
          "#include <begin_vertex>",
          `#include <begin_vertex>\n${VIEWPORT_3D_TRIM_VERTEX_BODY_GLSL}`,
        );
    }

    if (!shader.fragmentShader.includes("fmEvaluateTrimAndPeel")) {
      shader.fragmentShader = shader.fragmentShader
        .replace(
          "#include <common>",
          `#include <common>\n${VIEWPORT_3D_TRIM_FRAGMENT_PARS_GLSL}`,
        )
        .replace(
          "#include <color_fragment>",
          `#include <color_fragment>\nfmEvaluateTrimAndPeel(diffuseColor.rgb, diffuseColor.a);`,
        );
    }
  };

  material.customProgramCacheKey = () => {
    const base = previousCacheKey ? previousCacheKey() : material.type;
    return `${base}:fm-trim-v1`;
  };
  material.needsUpdate = true;

  return gate;
}

/**
 * Updates per-material gate uniforms in place (zero shader recompilation).
 */
export function syncViewport3DMaterialTrimGate(
  material: Material | null | undefined,
  options: {
    readonly trimApply: boolean;
    readonly peelApply: boolean;
    readonly isCutCap?: boolean;
  },
): void {
  if (!material || !material.userData) return;
  const uniforms = (
    material as Material & { uniforms?: Record<string, { value: number }> }
  ).uniforms;
  if (uniforms?.uFmTrimApply && uniforms?.uFmPeelApply) {
    uniforms.uFmTrimApply.value = options.trimApply ? 1 : 0;
    uniforms.uFmPeelApply.value = options.peelApply ? 1 : 0;
    if (uniforms.uFmIsCutCap && options.isCutCap !== undefined) {
      uniforms.uFmIsCutCap.value = options.isCutCap ? 1 : 0;
    }
    return;
  }
  const gate = (material.userData as Record<string, unknown>)[
    MATERIAL_TRIM_GATE_KEY
  ] as Viewport3DMaterialTrimGateUniforms | undefined;
  if (gate) {
    gate.uFmTrimApply.value = options.trimApply ? 1 : 0;
    gate.uFmPeelApply.value = options.peelApply ? 1 : 0;
    if (options.isCutCap !== undefined) {
      gate.uFmIsCutCap.value = options.isCutCap ? 1 : 0;
    }
  }
}

export function createViewport3DScalarShaderTrimUniforms(
  options: {
    readonly trimApply?: boolean;
    readonly peelApply?: boolean;
    readonly isCutCap?: boolean;
    readonly shared?: Viewport3DSharedTrimUniforms;
  } = {},
): Record<string, { value: unknown }> {
  const shared = options.shared ?? sharedViewport3DTrimUniforms;
  return {
    ...shared,
    uFmTrimApply: { value: options.trimApply === false ? 0 : 1 },
    uFmPeelApply: { value: options.peelApply === false ? 0 : 1 },
    uFmIsCutCap: { value: options.isCutCap ? 1 : 0 },
  };
}
