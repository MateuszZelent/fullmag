import { ShaderMaterial, type ShaderMaterialParameters, type Side } from "three";
import { Viewport3DFieldPresentationMaterial, type Viewport3DFieldPresentation } from "./viewport3dFieldPresentationMaterial";
import {
  getScalarColorPaletteStops,
  SCALAR_COLOR_PALETTE_ITEMS,
  type ScalarColorPalette,
} from "@/shared/visualization/scalarColorPalette";

import {
  floquetPhaseAdapter,
  phasorAdapter,
} from "@/shared/domain/analysis/phasorConventionAdapter";

import {
  isLivePhaseUniform,
  type LivePhaseUniform,
} from "@/kernel/visualization/livePhaseUniform";

import type { ScalarColorBuffer } from "./viewport3dFieldMapping";
import {
  normalizeViewport3DColorPalette,
  normalizeViewport3DVectorColorMode,
} from "./viewport3dVectorColoring";
import {
  createViewport3DScalarShaderTrimUniforms,
  VIEWPORT_3D_TRIM_FRAGMENT_PARS_GLSL,
  VIEWPORT_3D_TRIM_SHADER_VERTEX_BODY_GLSL,
  VIEWPORT_3D_TRIM_VERTEX_PARS_GLSL,
} from "./viewport3dTrimShader";

export const VIEWPORT_3D_SCALAR_VALUE_ATTRIBUTE = "fmScalarValue";
export const VIEWPORT_3D_ALPHA_WEIGHT_ATTRIBUTE = "fmAlphaWeight";
export const VIEWPORT_3D_TENSOR_ROW_ATTRIBUTES = ["fmTensorRow0", "fmTensorRow1", "fmTensorRow2"] as const;

export const VIEWPORT_3D_VECTOR_VALUE_ATTRIBUTE = "fmVectorValue";
export const VIEWPORT_3D_COMPLEX_REAL_VALUE_ATTRIBUTE = "fmComplexRealValue";
export const VIEWPORT_3D_COMPLEX_IMAG_VALUE_ATTRIBUTE = "fmComplexImagValue";

export interface Viewport3DScalarSurfaceShaderOptions {
  depthTest: boolean;
  depthWrite: boolean;
  opacity: number;
  polygonOffset: boolean;
  polygonOffsetFactor: number;
  polygonOffsetUnits: number;
  shadeStrength?: number;
  side: Side;
  toneMapped?: boolean;
  transparent: boolean;
  amplitudeAlpha?: boolean;
  presentation?: Viewport3DFieldPresentation | null;
}

export type Viewport3DScalarSurfaceMaterial = ShaderMaterial | Viewport3DFieldPresentationMaterial;

export function applyScalarSurfaceMaterialPolicy(
  material: Viewport3DScalarSurfaceMaterial,
  policy: Pick<Viewport3DScalarSurfaceShaderOptions,
    "transparent" | "side" | "depthTest" | "depthWrite" | "polygonOffset" | "polygonOffsetFactor" | "polygonOffsetUnits">,
): void {
  const programChanged = material instanceof Viewport3DFieldPresentationMaterial &&
    (material.transparent !== policy.transparent || material.side !== policy.side);
  Object.assign(material, policy);
  // StandardMaterial compiles OPAQUE/DOUBLE_SIDED/FLIP_SIDED into its program.
  // Plain opacity changes remain uniforms and do not relink the program.
  if (programChanged) material.needsUpdate = true;
}

export function canApplyScalarShaderColorBuffer(
  buffer: ScalarColorBuffer | null | undefined,
  vertexCount: number,
): boolean {
  if (!buffer) return false;
  const hasScalarValues = Boolean(
    buffer.scalarValues && buffer.scalarValues.length === vertexCount,
  );
  const hasVectorValues = Boolean(
    buffer.vectorValues && buffer.vectorValues.length === vertexCount * 3,
  );
  const hasComplexValues = canApplyComplexShaderColorBuffer(buffer, vertexCount);
  return Boolean(
    (hasScalarValues || hasVectorValues || hasComplexValues || hasTensorShaderValues(buffer, vertexCount)) &&
      Number.isFinite(buffer.range.min) &&
      Number.isFinite(buffer.range.max),
  );
}

export function createScalarSurfaceShaderMaterial(
  buffer: ScalarColorBuffer,
  options: Omit<Viewport3DScalarSurfaceShaderOptions, "presentation"> & { presentation?: null },
): ShaderMaterial;
export function createScalarSurfaceShaderMaterial(
  buffer: ScalarColorBuffer,
  options: Viewport3DScalarSurfaceShaderOptions,
): Viewport3DScalarSurfaceMaterial;
export function createScalarSurfaceShaderMaterial(
  buffer: ScalarColorBuffer,
  options: Viewport3DScalarSurfaceShaderOptions,
): Viewport3DScalarSurfaceMaterial {
  const colorModeId = shaderColorModeId(buffer.colorMode);
  const orientationMode = colorModeId === 1;
  const complexMode = hasComplexShaderValues(buffer);
  const spatialPhaseSign = buffer.floquetSpatialConvention
    ? floquetPhaseAdapter(buffer.floquetSpatialConvention as Parameters<typeof floquetPhaseAdapter>[0]).spatialPhaseSign
    : -1;
  const temporalPhaseSign = buffer.phasorConvention
    ? phasorAdapter(buffer.phasorConvention as Parameters<typeof phasorAdapter>[0]).phaseAnimationDirection
    : 1;
  const floquetActive = buffer.wavevectorKf ? 1 : 0;
  const parameters: ShaderMaterialParameters = {
    clipping: true,
    depthTest: options.depthTest,
    depthWrite: options.depthWrite,
    fragmentShader: hasTensorShaderValues(buffer) ? TENSOR_SURFACE_FRAGMENT_SHADER : orientationMode
      ? ORIENTATION_SURFACE_FRAGMENT_SHADER
      : SCALAR_SURFACE_FRAGMENT_SHADER,
    name: "FullmagScalarSurfaceShaderMaterial",
    polygonOffset: options.polygonOffset,
    polygonOffsetFactor: options.polygonOffsetFactor,
    polygonOffsetUnits: options.polygonOffsetUnits,
    side: options.side,
    transparent: options.transparent,
    uniforms: {
      fmColorModeId: { value: colorModeId },
      fmAmplitudeScale: { value: finiteAmplitudeScale(buffer.amplitudeScale) },
      fmAmplitudeAlphaEnabled: { value: options.amplitudeAlpha ? 1 : 0 },
      fmOpacity: { value: options.opacity },
      fmPaletteId: { value: scalarPaletteId(buffer.colorPalette) },
      fmPhaseRad: scalarSurfacePhaseUniform(buffer),
      fmRepresentationId: {
        value: complexRepresentationId(buffer.complexRepresentation),
      },
      fmScalarMax: { value: buffer.range.max / (buffer.tensorScale ?? 1) },
      fmScalarMin: { value: buffer.range.min / (buffer.tensorScale ?? 1) },
      fmShadeStrength: { value: options.shadeStrength ?? 0 },
      fmWavevectorKf: { value: buffer.wavevectorKf ?? [0, 0, 0] },
      fmCellOrigin: { value: buffer.cellOrigin ?? [0, 0, 0] },
      fmSpatialPhaseSign: { value: spatialPhaseSign },
      fmTemporalPhaseSign: { value: temporalPhaseSign },
      fmFloquetActive: { value: floquetActive },
      ...createViewport3DScalarShaderTrimUniforms(),
    },
    vertexShader: resolveSurfaceVertexShader(orientationMode, complexMode, hasTensorShaderValues(buffer)),
  };
  const material = options.presentation
    ? new Viewport3DFieldPresentationMaterial(parameters, options.presentation)
    : new ShaderMaterial(parameters);
  material.opacity = options.opacity;
  material.toneMapped = options.toneMapped ?? false;
  return material;
}

/**
 * Stable identifier for "which of the four vertex/fragment shader variants"
 * a given buffer would select (scalar/orientation × real/complex). Used by
 * consumers (MeshPartLayer.tsx) to decide when a ShaderMaterial must be
 * recreated (program shape changed) vs. merely updated in place via
 * updateScalarSurfaceShaderMaterial (data changed, e.g. per-frame phase
 * animation) — see S-08.
 */
export function scalarSurfaceShaderVariantKey(buffer: ScalarColorBuffer): string {
  const colorModeId = shaderColorModeId(buffer.colorMode);
  const orientationMode = colorModeId === 1;
  const complexMode = hasComplexShaderValues(buffer);
  if (hasTensorShaderValues(buffer)) return "scalar:tensor-frobenius";
  return `${orientationMode ? "orientation" : "scalar"}:${complexMode ? "complex" : "real"}`;
}

export function setScalarSurfaceRangeUniforms(
  material: Viewport3DScalarSurfaceMaterial,
  min: number,
  max: number,
): void {
  const { fmScalarMin, fmScalarMax } = material.uniforms;
  if (fmScalarMin) fmScalarMin.value = min;
  if (fmScalarMax) fmScalarMax.value = max;
}

export function updateScalarSurfaceShaderMaterial(
  material: Viewport3DScalarSurfaceMaterial,
  buffer: ScalarColorBuffer,
  opacity: number,
  shadeStrength?: number,
  presentation?: Viewport3DFieldPresentation | null,
): void {
  const nextColorModeId = shaderColorModeId(buffer.colorMode);
  const orientationMode = nextColorModeId === 1;
  const nextVertexShader = resolveSurfaceVertexShader(
    orientationMode,
    hasComplexShaderValues(buffer),
    hasTensorShaderValues(buffer),
  );
  const nextFragmentShader = hasTensorShaderValues(buffer) ? TENSOR_SURFACE_FRAGMENT_SHADER : orientationMode
    ? ORIENTATION_SURFACE_FRAGMENT_SHADER
    : SCALAR_SURFACE_FRAGMENT_SHADER;

  if (
    material.vertexShader !== nextVertexShader ||
    material.fragmentShader !== nextFragmentShader
  ) {
    material.vertexShader = nextVertexShader;
    material.fragmentShader = nextFragmentShader;
    material.needsUpdate = true;
  }

  const spatialPhaseSign = buffer.floquetSpatialConvention
    ? floquetPhaseAdapter(buffer.floquetSpatialConvention as Parameters<typeof floquetPhaseAdapter>[0]).spatialPhaseSign
    : -1;
  const temporalPhaseSign = buffer.phasorConvention
    ? phasorAdapter(buffer.phasorConvention as Parameters<typeof phasorAdapter>[0]).phaseAnimationDirection
    : 1;
  const floquetActive = buffer.wavevectorKf ? 1 : 0;

  material.uniforms.fmColorModeId.value = nextColorModeId;
  material.uniforms.fmAmplitudeScale.value = finiteAmplitudeScale(
    buffer.amplitudeScale,
  );
  material.uniforms.fmOpacity.value = opacity;
  material.opacity = opacity;
  if (material instanceof Viewport3DFieldPresentationMaterial && presentation) {
    material.roughness = presentation.roughness;
    material.metalness = presentation.metalness;
  }
  if (typeof shadeStrength === "number" && Number.isFinite(shadeStrength)) {
    material.uniforms.fmShadeStrength.value = shadeStrength;
  }
  material.uniforms.fmPaletteId.value = scalarPaletteId(buffer.colorPalette);
  bindScalarSurfacePhaseUniform(material, buffer);
  material.uniforms.fmRepresentationId.value = complexRepresentationId(
    buffer.complexRepresentation,
  );
  const tensorScale = buffer.tensorScale ?? 1;
  setScalarSurfaceRangeUniforms(material, buffer.range.min / tensorScale, buffer.range.max / tensorScale);
  material.uniforms.fmWavevectorKf.value = buffer.wavevectorKf ?? [0, 0, 0];
  material.uniforms.fmCellOrigin.value = buffer.cellOrigin ?? [0, 0, 0];
  material.uniforms.fmSpatialPhaseSign.value = spatialPhaseSign;
  material.uniforms.fmTemporalPhaseSign.value = temporalPhaseSign;
  material.uniforms.fmFloquetActive.value = floquetActive;
}

/**
 * A buffer with a live phase uniform shares that cell with the material, so
 * phase animation never touches the buffer or the material. Without one the
 * material owns a private cell holding the buffer's static phase.
 */
function scalarSurfacePhaseUniform(buffer: ScalarColorBuffer): LivePhaseUniform | { value: number } {
  return buffer.complexPhaseUniform ?? { value: finitePhaseRad(buffer.complexPhaseRad) ?? 0 };
}

export function bindScalarSurfacePhaseUniform(
  material: Viewport3DScalarSurfaceMaterial,
  buffer: ScalarColorBuffer,
): void {
  const current = material.uniforms.fmPhaseRad;
  if (buffer.complexPhaseUniform) {
    if (current !== buffer.complexPhaseUniform) {
      material.uniforms.fmPhaseRad = buffer.complexPhaseUniform;
    }
    return;
  }
  const staticPhaseRad = finitePhaseRad(buffer.complexPhaseRad) ?? 0;
  if (!current || isLivePhaseUniform(current)) {
    // Never write a static phase into a shared live cell.
    material.uniforms.fmPhaseRad = { value: staticPhaseRad };
    return;
  }
  current.value = staticPhaseRad;
}

function canApplyComplexShaderColorBuffer(
  buffer: ScalarColorBuffer | null | undefined,
  vertexCount: number,
): boolean {
  return Boolean(
    buffer?.complexRealValues &&
      buffer.complexImagValues &&
      buffer.complexRealValues.length === vertexCount * 3 &&
      buffer.complexImagValues.length === vertexCount * 3,
  );
}

function hasComplexShaderValues(buffer: ScalarColorBuffer): boolean {
  return canApplyComplexShaderColorBuffer(
    buffer,
    (buffer.complexRealValues?.length ?? 0) / 3,
  );
}

function finitePhaseRad(value: number | null | undefined): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function finiteAmplitudeScale(value: number | null | undefined): number {
  return typeof value === "number" && Number.isFinite(value) ? value : 1;
}

export function complexRepresentationId(
  representation: ScalarColorBuffer["complexRepresentation"],
): number {
  switch (representation) {
    case "real":
      return 1;
    case "imag":
      return 2;
    case "abs":
      return 3;
    case "phase":
      return 4;
    case "phase_rotated_real":
    default:
      return 0;
  }
}

function resolveSurfaceVertexShader(
  orientationMode: boolean,
  complexMode: boolean,
  tensorMode = false,
): string {
  if (tensorMode) return TENSOR_SURFACE_VERTEX_SHADER;
  if (complexMode) {
    return orientationMode
      ? COMPLEX_ORIENTATION_SURFACE_VERTEX_SHADER
      : COMPLEX_SCALAR_SURFACE_VERTEX_SHADER;
  }
  return orientationMode
    ? ORIENTATION_SURFACE_VERTEX_SHADER
    : SCALAR_SURFACE_VERTEX_SHADER;
}

function shaderColorModeId(mode: string | null | undefined): number {
  switch (normalizeViewport3DVectorColorMode(mode, "magnitude")) {
    case "orientation":
      return 1;
    case "x":
      return 2;
    case "y":
      return 3;
    case "z":
      return 4;
    case "magnitude":
    case "monochrome":
      return 0;
  }
}

// Preserve the existing phase/scalar IDs, and derive new IDs from the shared
// catalog. GPU surfaces, CPU glyphs and CSS legends interpolate the same stops.
const SHADER_PALETTES: readonly (ScalarColorPalette | "twilight")[] = [
  "viridis", "coolwarm", "inferno", "jet", "magma", "twilight",
  ...(() => {
    const existing = new Set(["viridis", "coolwarm", "inferno", "jet", "magma"]);
    const palettes: ScalarColorPalette[] = [];
    for (const { value } of SCALAR_COLOR_PALETTE_ITEMS) {
      if (!existing.has(value)) palettes.push(value);
    }
    return palettes;
  })(),
];

export function scalarPaletteId(palette: string | null | undefined): number {
  const normalized = palette?.trim().toLowerCase().replace(/[\s-]+/g, "_");
  return SHADER_PALETTES.indexOf(
    normalized === "twilight" ? "twilight" : normalizeViewport3DColorPalette(palette),
  );
}

/** GLSL body of `vec3 paletteColor(float t)`; requires `uniform int fmPaletteId`. */
export function scalarPaletteGlsl(): string {
  const number = (value: number) => value.toFixed(10);
  return SHADER_PALETTES.map((palette, id) => {
    const stops = getScalarColorPaletteStops(palette);
    const segments = stops.slice(0, -1).map((start, index) => {
      const end = stops[index + 1];
      const lower = index / (stops.length - 1);
      const upper = (index + 1) / (stops.length - 1);
      const color = (stop: readonly number[]) => `vec3(${stop.map(number).join(", ")})`;
      const expression = `mix(${color(start)}, ${color(end)}, (t - ${number(lower)}) * ${number(stops.length - 1)})`;
      return index === stops.length - 2
        ? `return ${expression};`
        : `if (t < ${number(upper)}) return ${expression};`;
    });
    return `if (fmPaletteId == ${id}) {\n${segments.join("\n")}\n}`;
  }).join("\n");
}

const SCALAR_SURFACE_VERTEX_SHADER = `
#include <clipping_planes_pars_vertex>
${VIEWPORT_3D_TRIM_VERTEX_PARS_GLSL}
attribute float ${VIEWPORT_3D_SCALAR_VALUE_ATTRIBUTE};
attribute float ${VIEWPORT_3D_ALPHA_WEIGHT_ATTRIBUTE};
varying float vScalarValue;
varying float vAlphaWeight;
varying vec3 vNormalView;

void main() {
  vScalarValue = ${VIEWPORT_3D_SCALAR_VALUE_ATTRIBUTE};
  vAlphaWeight = ${VIEWPORT_3D_ALPHA_WEIGHT_ATTRIBUTE};
  vNormalView = normalize(normalMatrix * normal);
  ${VIEWPORT_3D_TRIM_SHADER_VERTEX_BODY_GLSL}
  vec4 mvPosition = modelViewMatrix * vec4(position, 1.0);
  #include <clipping_planes_vertex>
  gl_Position = projectionMatrix * mvPosition;
}
`;

const ORIENTATION_SURFACE_VERTEX_SHADER = `
#include <clipping_planes_pars_vertex>
${VIEWPORT_3D_TRIM_VERTEX_PARS_GLSL}
attribute vec3 ${VIEWPORT_3D_VECTOR_VALUE_ATTRIBUTE};
attribute float ${VIEWPORT_3D_ALPHA_WEIGHT_ATTRIBUTE};
varying vec3 vVectorValue;
varying float vAlphaWeight;
varying vec3 vNormalView;

void main() {
  vVectorValue = ${VIEWPORT_3D_VECTOR_VALUE_ATTRIBUTE};
  vAlphaWeight = ${VIEWPORT_3D_ALPHA_WEIGHT_ATTRIBUTE};
  vNormalView = normalize(normalMatrix * normal);
  ${VIEWPORT_3D_TRIM_SHADER_VERTEX_BODY_GLSL}
  vec4 mvPosition = modelViewMatrix * vec4(position, 1.0);
  #include <clipping_planes_vertex>
  gl_Position = projectionMatrix * mvPosition;
}
`;

const COMPLEX_SCALAR_SURFACE_VERTEX_SHADER = `
#include <clipping_planes_pars_vertex>
${VIEWPORT_3D_TRIM_VERTEX_PARS_GLSL}
attribute vec3 ${VIEWPORT_3D_COMPLEX_REAL_VALUE_ATTRIBUTE};
attribute vec3 ${VIEWPORT_3D_COMPLEX_IMAG_VALUE_ATTRIBUTE};
uniform int fmColorModeId;
uniform int fmRepresentationId;
uniform float fmPhaseRad;
uniform float fmAmplitudeScale;
uniform vec3 fmWavevectorKf;
uniform vec3 fmCellOrigin;
uniform float fmSpatialPhaseSign;
uniform float fmTemporalPhaseSign;
uniform int fmFloquetActive;
uniform float fmScalarMin;
uniform float fmScalarMax;
varying float vScalarValue;
varying float vAlphaWeight;
varying vec3 vNormalView;

float safeAtan2(float y, float x) {
  return (abs(x) < 1e-30 && abs(y) < 1e-30) ? 0.0 : atan(y, x);
}

const float FM_PI = 3.141592653589793;
const float FM_TWO_PI = 6.283185307179586;

float wrapPhase(float value) {
  return mod(value + FM_PI, FM_TWO_PI) - FM_PI;
}

float scalarFromVector(vec3 value) {
  if (fmColorModeId == 2) return value.x;
  if (fmColorModeId == 3) return value.y;
  if (fmColorModeId == 4) return value.z;
  return length(value);
}

vec3 projectComplex(vec3 complexReal, vec3 complexImag, float theta) {
  if (fmRepresentationId == 1) return fmAmplitudeScale * complexReal;
  if (fmRepresentationId == 2) return fmAmplitudeScale * complexImag;
  if (fmRepresentationId == 3) {
    return fmAmplitudeScale * sqrt(complexReal * complexReal + complexImag * complexImag);
  }
  if (fmRepresentationId == 4) {
    if (fmColorModeId == 2) return vec3(safeAtan2(complexImag.x, complexReal.x));
    if (fmColorModeId == 3) return vec3(safeAtan2(complexImag.y, complexReal.y));
    if (fmColorModeId == 4) return vec3(safeAtan2(complexImag.z, complexReal.z));
    return vec3(safeAtan2(sign(dot(complexImag, complexReal)) * length(complexImag), length(complexReal)));
  }
  return fmAmplitudeScale * (complexReal * cos(theta) - complexImag * sin(theta));
}

void main() {
  float theta = fmTemporalPhaseSign * fmPhaseRad;
  if (fmFloquetActive == 1) {
    theta += fmSpatialPhaseSign * dot(fmWavevectorKf, position - fmCellOrigin);
    theta = wrapPhase(theta);
  }
  vec3 complexReal = ${VIEWPORT_3D_COMPLEX_REAL_VALUE_ATTRIBUTE};
  vec3 complexImag = ${VIEWPORT_3D_COMPLEX_IMAG_VALUE_ATTRIBUTE};
  vec3 projected = projectComplex(complexReal, complexImag, theta);
  vScalarValue = scalarFromVector(projected);
  float scalarSpan = fmScalarMax - fmScalarMin;
  // Leave invalid samples for the fragment's diagnostic color.
  if (vScalarValue == vScalarValue && abs(vScalarValue) <= 3.0e38) {
    vScalarValue = scalarSpan > 0.0 ? (vScalarValue - fmScalarMin) / scalarSpan : 0.5;
  }
  vAlphaWeight = 1.0;
  vNormalView = normalize(normalMatrix * normal);
  ${VIEWPORT_3D_TRIM_SHADER_VERTEX_BODY_GLSL}
  vec4 mvPosition = modelViewMatrix * vec4(position, 1.0);
  #include <clipping_planes_vertex>
  gl_Position = projectionMatrix * mvPosition;
}
`;

const COMPLEX_ORIENTATION_SURFACE_VERTEX_SHADER = `
#include <clipping_planes_pars_vertex>
${VIEWPORT_3D_TRIM_VERTEX_PARS_GLSL}
attribute vec3 ${VIEWPORT_3D_COMPLEX_REAL_VALUE_ATTRIBUTE};
attribute vec3 ${VIEWPORT_3D_COMPLEX_IMAG_VALUE_ATTRIBUTE};
uniform float fmPhaseRad;
uniform int fmRepresentationId;
uniform float fmAmplitudeScale;
uniform vec3 fmWavevectorKf;
uniform vec3 fmCellOrigin;
uniform float fmSpatialPhaseSign;
uniform float fmTemporalPhaseSign;
uniform int fmFloquetActive;
varying vec3 vVectorValue;
varying float vAlphaWeight;
varying vec3 vNormalView;

float safeAtan2(float y, float x) {
  return (abs(x) < 1e-30 && abs(y) < 1e-30) ? 0.0 : atan(y, x);
}

const float FM_PI = 3.141592653589793;
const float FM_TWO_PI = 6.283185307179586;

float wrapPhase(float value) {
  return mod(value + FM_PI, FM_TWO_PI) - FM_PI;
}

vec3 projectComplex(vec3 complexReal, vec3 complexImag, float theta) {
  if (fmRepresentationId == 1) return fmAmplitudeScale * complexReal;
  if (fmRepresentationId == 2) return fmAmplitudeScale * complexImag;
  if (fmRepresentationId == 3) {
    return fmAmplitudeScale * sqrt(complexReal * complexReal + complexImag * complexImag);
  }
  if (fmRepresentationId == 4) {
    return vec3(
      safeAtan2(complexImag.x, complexReal.x),
      safeAtan2(complexImag.y, complexReal.y),
      safeAtan2(complexImag.z, complexReal.z)
    );
  }
  return fmAmplitudeScale * (complexReal * cos(theta) - complexImag * sin(theta));
}

void main() {
  float theta = fmTemporalPhaseSign * fmPhaseRad;
  if (fmFloquetActive == 1) {
    theta += fmSpatialPhaseSign * dot(fmWavevectorKf, position - fmCellOrigin);
    theta = wrapPhase(theta);
  }
  vec3 complexReal = ${VIEWPORT_3D_COMPLEX_REAL_VALUE_ATTRIBUTE};
  vec3 complexImag = ${VIEWPORT_3D_COMPLEX_IMAG_VALUE_ATTRIBUTE};
  vVectorValue = projectComplex(complexReal, complexImag, theta);
  vAlphaWeight = 1.0;
  vNormalView = normalize(normalMatrix * normal);
  ${VIEWPORT_3D_TRIM_SHADER_VERTEX_BODY_GLSL}
  vec4 mvPosition = modelViewMatrix * vec4(position, 1.0);
  #include <clipping_planes_vertex>
  gl_Position = projectionMatrix * mvPosition;
}
`;

const SCALAR_SURFACE_FRAGMENT_SHADER = `
precision highp float;

#include <clipping_planes_pars_fragment>
${VIEWPORT_3D_TRIM_FRAGMENT_PARS_GLSL}
uniform float fmOpacity;
uniform int fmAmplitudeAlphaEnabled;
uniform float fmShadeStrength;
uniform int fmPaletteId;
uniform float fmScalarMin;
uniform float fmScalarMax;
varying float vScalarValue;
varying float vAlphaWeight;
varying vec3 vNormalView;

vec3 paletteColor(float t) {
  ${scalarPaletteGlsl()}
  return vec3(0.0);
}

vec3 srgbToLinearVec3(vec3 c) {
  vec3 lower = c / 12.92;
  vec3 higher = pow((c + 0.055) / 1.055, vec3(2.4));
  return mix(lower, higher, step(vec3(0.04045), c));
}

void main() {
  #include <clipping_planes_fragment>

  float v = vScalarValue;
  bool bad = !(v == v) || abs(v) > 3.0e38;

  // CPU-uploaded scalars are already normalized. The complex vertex shader
  // normalizes after projection so both paths supply palette coordinates.
  float t = bad ? 0.5 : clamp(v, 0.0, 1.0);
  vec3 base = bad ? vec3(0.85, 0.0, 0.85) : paletteColor(t);
  vec3 shaded = base;
  if (fmShadeStrength > 0.0) {
    vec3 n = normalize(vNormalView) * (gl_FrontFacing ? 1.0 : -1.0);
    float ndl = clamp(dot(n, normalize(vec3(0.35, 0.55, 0.75))) * 0.5 + 0.5, 0.0, 1.0);
    shaded = base * mix(1.0, 0.55 + 0.75 * ndl, fmShadeStrength);
  }
  vec3 color = srgbToLinearVec3(shaded);
  float alpha = fmOpacity;
  if (fmAmplitudeAlphaEnabled == 1) {
    alpha *= clamp(vAlphaWeight, 0.0, 1.0);
    if (alpha < 0.01) discard;
  }
  fmEvaluateTrimAndPeel(color, alpha);
  gl_FragColor = vec4(color, alpha);
  #include <colorspace_fragment>
}
`;

/** Shared exact direction/HSL colour contract for interpolated vector surfaces. */
export const VIEWPORT_3D_ORIENTATION_COLOR_GLSL = `const float FM_PI = 3.141592653589793;

float positiveModulo(float value, float modulus) {
  return mod(mod(value, modulus) + modulus, modulus);
}

vec3 orientationHslToRgb(float hueRadians, float saturation, float lightness) {
  float h = positiveModulo(hueRadians * 180.0 / FM_PI / 60.0, 6.0);
  float c = (1.0 - abs(2.0 * lightness - 1.0)) * saturation;
  float x = c * (1.0 - abs(positiveModulo(h, 2.0) - 1.0));
  float m = lightness - c / 2.0;

  if (h < 1.0) return vec3(c + m, x + m, m);
  if (h < 2.0) return vec3(x + m, c + m, m);
  if (h < 3.0) return vec3(m, c + m, x + m);
  if (h < 4.0) return vec3(m, x + m, c + m);
  if (h < 5.0) return vec3(x + m, m, c + m);
  return vec3(c + m, m, x + m);
}

vec3 srgbToLinearVec3(vec3 c) {
  vec3 lower = c / 12.92;
  vec3 higher = pow((c + 0.055) / 1.055, vec3(2.4));
  return mix(lower, higher, step(vec3(0.04045), c));
}

// Mirrors magnetizationHslRgb() in orientation/magnetizationColor.ts exactly.
// Saturation is the same constant the CPU path uses; the polar angle is
// carried by the lightness alone. Deriving saturation from
// length(normalized.xy) = sin(theta) double-counted that angle -- chroma came
// out as (1 - |nz|) * sin(theta) instead of (1 - |nz|) -- so this shader drew
// mid-latitudes noticeably greyer than the glyphs and the HUD legend drew the
// very same vector.
//
// The lightness also runs the full [0, 1] range again. Compressing it into
// [0.25, 0.75] kept the poles off pure white and pure black, but it treated a
// symptom: what actually washed the colours out was uploading sRGB values into
// buffers three.js reads as linear (see viewport3dColorSpace.ts). With that
// fixed, the poles belong at the ends of the scale, where the HUD legend and
// mumax3 both put them.
vec3 orientationColor(vec3 vectorValue) {
  float magnitude = length(vectorValue);
  if (magnitude <= 1e-30) {
    return vec3(0.6, 0.6, 0.6);
  }

  vec3 normalized = vectorValue / magnitude;
  float hueRadians = atan(normalized.y, normalized.x);
  float saturation = 1.0;
  float lightness = clamp(normalized.z * 0.5 + 0.5, 0.0, 1.0);
  return orientationHslToRgb(hueRadians, saturation, lightness);
}
`;

const ORIENTATION_SURFACE_FRAGMENT_SHADER = `
precision highp float;

#include <clipping_planes_pars_fragment>
${VIEWPORT_3D_TRIM_FRAGMENT_PARS_GLSL}
uniform float fmOpacity;
uniform int fmAmplitudeAlphaEnabled;
uniform float fmShadeStrength;
varying vec3 vVectorValue;
varying float vAlphaWeight;
varying vec3 vNormalView;

${VIEWPORT_3D_ORIENTATION_COLOR_GLSL}

void main() {
  #include <clipping_planes_fragment>

  vec3 base = orientationColor(vVectorValue);
  vec3 shaded = base;
  if (fmShadeStrength > 0.0) {
    vec3 n = normalize(vNormalView) * (gl_FrontFacing ? 1.0 : -1.0);
    float ndl = clamp(dot(n, normalize(vec3(0.35, 0.55, 0.75))) * 0.5 + 0.5, 0.0, 1.0);
    shaded = base * mix(1.0, 0.55 + 0.75 * ndl, fmShadeStrength);
  }
  // Same colour-space handling as SCALAR_SURFACE_FRAGMENT_SHADER. Writing the
  // sRGB value straight out happened to look right on the default canvas, but
  // PostProcessingLayer renders the scene into a linear target whenever Bloom
  // or AO is enabled -- there the unencoded orientation surface washed out
  // while scalar surfaces stayed correct.
  vec3 color = srgbToLinearVec3(shaded);
  float alpha = fmOpacity;
  if (fmAmplitudeAlphaEnabled == 1) {
    alpha *= clamp(vAlphaWeight, 0.0, 1.0);
    if (alpha < 0.01) discard;
  }
  fmEvaluateTrimAndPeel(color, alpha);
  gl_FragColor = vec4(color, alpha);
  #include <colorspace_fragment>
}
`;

function hasTensorShaderValues(buffer: ScalarColorBuffer, vertexCount = (buffer.tensorRows?.[0].length ?? 0) / 3): boolean {
  return Boolean(buffer.tensorRows && vertexCount > 0 && buffer.tensorRows.every(row => row.length === vertexCount * 3) &&
    Number.isFinite(buffer.tensorScale) && buffer.tensorScale! > 0);
}

export const TENSOR_SURFACE_VERTEX_SHADER = `
#include <clipping_planes_pars_vertex>
${VIEWPORT_3D_TRIM_VERTEX_PARS_GLSL}
attribute vec3 fmTensorRow0;
attribute vec3 fmTensorRow1;
attribute vec3 fmTensorRow2;
varying vec3 vTensorRow0;
varying vec3 vTensorRow1;
varying vec3 vTensorRow2;
varying float vAlphaWeight;
varying vec3 vNormalView;
void main() {
  vTensorRow0 = fmTensorRow0;
  vTensorRow1 = fmTensorRow1;
  vTensorRow2 = fmTensorRow2;
  vAlphaWeight = 1.0;
  vNormalView = normalize(normalMatrix * normal);
  ${VIEWPORT_3D_TRIM_SHADER_VERTEX_BODY_GLSL}
  vec4 mvPosition = modelViewMatrix * vec4(position, 1.0);
  #include <clipping_planes_vertex>
  gl_Position = projectionMatrix * mvPosition;
}
`;

export const TENSOR_SURFACE_FRAGMENT_SHADER = SCALAR_SURFACE_FRAGMENT_SHADER
  .replace("varying float vScalarValue;", "varying vec3 vTensorRow0;\nvarying vec3 vTensorRow1;\nvarying vec3 vTensorRow2;")
  .replace("float v = vScalarValue;", `
  float norm = sqrt(dot(vTensorRow0, vTensorRow0) + dot(vTensorRow1, vTensorRow1) + dot(vTensorRow2, vTensorRow2));
  float span = fmScalarMax - fmScalarMin;
  float v = span > 0.0 ? (norm - fmScalarMin) / span : 0.5;`);
