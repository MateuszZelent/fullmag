import type { JsonObject } from "@/kernel/api/apiTypes";
import {
  array3DDimensionsLabel,
  computeArray3DInstanceCount,
  parseArray3DGeometry,
  type Array3DAxes,
  type ArrayRealizationMode,
} from "@/kernel/authoring/array3dModel";
import type { GeometryObjectDraft } from "@/kernel/authoring/object-edit/objectEditTypes";
import { parseDraftQuantityField } from "@/kernel/authoring/object-edit/quantityDraftFields";
import { primitiveDraftBaseName } from "@/kernel/authoring/uniqueObjectName";
import { parseCompositeGeometry } from "@/kernel/authoring/compositeGeometryModel";
import {
  computeSceneGeometryBoundsMeters,
  type SceneGeometryBoundsMeters,
} from "@/shared/domain/geometry/sceneGeometryBounds";

import { validateWoodpile, type WoodpileParams } from "@/shared/domain/geometry/woodpile";

import type { InspectorPanelProps } from "../../../inspectorTypes";
import { formatLengthAuto } from "../../../panels/model-roots/SpecInspectorHost";
import type { InspectorTone } from "../../../template";

/* ── Canonical Primitive Kinds & Polygon Vertex Row ── */

export type CanonicalPrimitiveKind =
  | "Box"
  | "Cylinder"
  | "Ellipsoid"
  | "Sphere"
  | "Tube"
  | "Cone"
  | "Torus"
  | "ArchWaveguide"
  | "Woodpile"
  | "WrinkleShell"
  | "PolygonExtrusion"
  | "ImportedMesh";

export function primitiveKindDisplayLabel(kind: CanonicalPrimitiveKind): string {
  if (kind === "PolygonExtrusion") return "Polygon Prism";
  if (kind === "WrinkleShell") return "Wrinkle Shell";
  return kind;
}

export type ArchProfileMode = "parabolic_arch" | "circular_arc";
export type CsgOperationMode = "none" | "union" | "difference" | "intersection";
export type RevisionConflictPhase =
  | "conflict"
  | "refreshing"
  | "refetched"
  | "rebased"
  | "refresh-error";

export interface PolygonVertexRow {
  readonly _rowId: string;
  readonly x_m: number;
  readonly y_m: number;
}

export interface CompositeGeometrySummary {
  readonly boundsMeters: SceneGeometryBoundsMeters | null;
  readonly dimensionsLabel: string | null;
  readonly displayLabel: string;
  readonly enabledOperandCount: number;
  readonly instanceCount: number | null;
  readonly kind: string;
  readonly op: "union" | "subtract" | "intersect" | "xor" | "slice" | "array";
  readonly operandCount: number;
}

export function buildCompositeGeometrySummary(
  geometry: unknown,
): CompositeGeometrySummary | null {
  const parsed = parseCompositeGeometry(geometry);
  if (!parsed.op) return null;

  const boundsMeters = computeSceneGeometryBoundsMeters(geometry);
  if (parsed.op === "array") {
    const parsedArray = parseArray3DGeometry(geometry);
    const instanceCount = parsedArray ? computeArray3DInstanceCount(parsedArray.axes) : 1;
    const dimensionsLabel = parsedArray ? array3DDimensionsLabel(parsedArray.axes) : "1×1×1";
    return {
      boundsMeters,
      dimensionsLabel,
      displayLabel: "Array 3D Lattice",
      enabledOperandCount: 1,
      instanceCount,
      kind: "Array3D",
      op: "array",
      operandCount: 1,
    };
  }

  const labelByOp: Record<Exclude<CompositeGeometrySummary["op"], "array">, string> = {
    intersect: "Boolean Intersection",
    slice: "Slice Plane Geometry",
    subtract: "Boolean Difference",
    union: "Boolean Union",
    xor: "Boolean XOR",
  };
  const kindByOp: Record<Exclude<CompositeGeometrySummary["op"], "array">, string> = {
    intersect: "Intersection",
    slice: "SlicePlane",
    subtract: "Difference",
    union: "Union",
    xor: "Xor",
  };

  return {
    boundsMeters,
    dimensionsLabel: null,
    displayLabel: labelByOp[parsed.op],
    enabledOperandCount: parsed.operands.filter((op) => op.enabled).length,
    instanceCount: null,
    kind: parsed.rawKind ?? kindByOp[parsed.op],
    op: parsed.op,
    operandCount: parsed.operands.length,
  };
}

export interface Array3DDraftConfig {
  readonly axes: Array3DAxes;
  readonly mergeOverlapping: boolean;
  readonly realization: ArrayRealizationMode;
}

export interface InlineOperandEditPatch {
  readonly enabled?: boolean;
  readonly label?: string;
  readonly symmetryAxis?: "x" | "y" | "z";
  readonly sizeX?: number;
  readonly sizeY?: number;
  readonly sizeZ?: number;
  readonly radius?: number;
  readonly height?: number;
  readonly bottomRadius?: number;
  readonly topRadius?: number;
  readonly majorRadius?: number;
  readonly minorRadius?: number;
  readonly translation?: readonly [number, number, number];
  readonly eulerDeg?: readonly [number, number, number];
  readonly scale?: readonly [number, number, number];
  readonly array3dConfig?: Array3DDraftConfig | null;
}

export interface ObjectGeometrySpecDraft {
  mode: "committed" | "draft-new" | "missing";
  objectId: string;
  draftName: string;
  materialRef: string | null;
  regionName: string;
  primitiveKind: CanonicalPrimitiveKind;
  compositeSummary: CompositeGeometrySummary | null;
  symmetryAxis: "x" | "y" | "z";
  // Box / Ellipsoid
  sizeX: number;
  sizeY: number;
  sizeZ: number;
  // Cylinder / Sphere
  radius: number;
  height: number;
  // Tube
  innerRadius: number;
  outerRadius: number;
  // Cone
  bottomRadius: number;
  topRadius: number;
  // Torus
  majorRadius: number;
  minorRadius: number;
  // ArchWaveguide
  archProfile: ArchProfileMode;
  length: number;
  width: number;
  archHeight: number;
  z0: number;
  archRadius: number;
  archAngleRad: number;
  woodpile: WoodpileParams;
  // WrinkleShell (extruded curved vdW shell)
  wrinklePeriodY: number;
  wrinkleThickness: number;
  wrinkleProfileExpr: string;
  wrinkleMembraneStrain: number;
  wrinkleC13OverC33: number;
  // PolygonExtrusion
  polygonVertices: readonly PolygonVertexRow[];
  // ImportedMesh
  meshAssetPath: string;
  meshUnitScale: number;
  // Transform
  translation: readonly [number, number, number];
  eulerDeg: readonly [number, number, number];
  pivotMode: "centroid" | "origin" | "custom";
  pivotCustom: readonly [number, number, number];
  uniformScale: boolean;
  scale: readonly [number, number, number];
  // Boolean CSG & Staged Modifiers / Inline Stack Edits
  csgOperation: CsgOperationMode;
  csgToolObjectId: string;
  csgKeepTool: boolean;
  array3dConfig: Array3DDraftConfig | null;
  inlineNodePatches: Readonly<Record<string, InlineOperandEditPatch>>;
  preservedComplexCsg: JsonObject | null;
  preservedRawGeometry: JsonObject | null;
  hasRealizedOrDirtyMesh: boolean;
  meshStatusPill: { tone: InspectorTone; label: string };
}

let nextVertexSeq = 1;
export function createPolygonVertexRow(x_m: number, y_m: number, id?: string): PolygonVertexRow {
  return {
    _rowId: id ?? `poly-vtx-${nextVertexSeq++}`,
    x_m,
    y_m,
  };
}

export function normalizeZero(value: number): number {
  return Object.is(value, -0) || value === 0 ? 0 : value;
}

export function axisVectorFromSymmetryAxis(axis: "x" | "y" | "z"): [number, number, number] {
  if (axis === "x") return [1, 0, 0];
  if (axis === "y") return [0, 1, 0];
  return [0, 0, 1];
}

export function parseSymmetryAxis(raw: unknown): "x" | "y" | "z" {
  if (raw === "x" || raw === "y" || raw === "z") return raw;
  if (Array.isArray(raw) && raw.length >= 3) {
    const ax = Math.abs(Number(raw[0]) || 0);
    const ay = Math.abs(Number(raw[1]) || 0);
    const az = Math.abs(Number(raw[2]) || 0);
    if (ax > ay && ax > az) return "x";
    if (ay > ax && ay > az) return "y";
  }
  return "z";
}

export function vec3ApproxEqual(
  a: readonly [number, number, number],
  b: readonly [number, number, number],
  epsilon = 1e-15,
): boolean {
  return (
    Math.abs(a[0] - b[0]) <= epsilon &&
    Math.abs(a[1] - b[1]) <= epsilon &&
    Math.abs(a[2] - b[2]) <= epsilon
  );
}

export function parseImportedMeshUnitScale(raw: unknown): number {
  if (typeof raw === "number" && Number.isFinite(raw) && raw > 0) {
    return raw;
  }
  switch (raw) {
    case "nm":
      return 1e-9;
    case "um":
      return 1e-6;
    case "mm":
      return 1e-3;
    case "m":
      return 1;
    default:
      return 1e-9;
  }
}

export function normalizePrimitiveKind(raw: string | null | undefined): CanonicalPrimitiveKind {
  const clean = (raw ?? "").trim().toLowerCase().replace(/[\s_-]+/g, "");
  switch (clean) {
    case "cylinder":
    case "disk":
      return "Cylinder";
    case "ellipsoid":
      return "Ellipsoid";
    case "sphere":
      return "Sphere";
    case "tube":
    case "ring":
    case "hollowcylinder":
      return "Tube";
    case "cone":
    case "frustum":
      return "Cone";
    case "torus":
      return "Torus";
    case "archwaveguide":
      return "ArchWaveguide";
    case "woodpile":
      return "Woodpile";
    case "wrinkleshell":
    case "wrinkle":
      return "WrinkleShell";
    case "polygonextrusion":
    case "polygonprism":
    case "extrudedpolygon":
    case "polygon":
      return "PolygonExtrusion";
    case "importedmesh":
    case "importedgeometry":
    case "importedsolid":
    case "importedsurface":
    case "mesh":
      return "ImportedMesh";
    default:
      return "Box";
  }
}

export function resolveDefaultDraftBaseName(
  selection: InspectorPanelProps["selection"],
  primitiveKind: CanonicalPrimitiveKind,
): string {
  const slug = (selection.nodeId?.split(":").at(-1) ?? "").toLowerCase();
  if (
    slug === "box" ||
    slug === "cylinder" ||
    slug === "sphere" ||
    slug === "thin-film" ||
    slug === "ellipsoid" ||
    slug === "woodpile" ||
    slug === "cone" ||
    slug === "torus" ||
    slug === "polygon-prism" ||
    slug === "polygon_prism"
  ) {
    return primitiveDraftBaseName(selection.nodeId);
  }
  const trimmedLabel = selection.label?.trim();
  if (trimmedLabel) return trimmedLabel;
  return `New ${primitiveKind}`;
}

export function extractTranslationSIFromSessionDraft(
  draft: GeometryObjectDraft,
): readonly [number, number, number] | null {
  const axes = ["translation.0", "translation.1", "translation.2"] as const;
  const parsed = axes.map((field) => parseDraftQuantityField(draft, field));
  const values = parsed.map((entry) =>
    entry?.parseStatus === "valid" ? entry.parsedSI : entry?.lastValidSI ?? null,
  );
  if (values[0] === null || values[1] === null || values[2] === null) {
    return null;
  }
  return [values[0], values[1], values[2]];
}

/* ── Pure Validators & Coupled Helpers (Exported for Direct Unit Testing) ── */

export interface ArchWaveguideValidationInput {
  archProfile: ArchProfileMode;
  length: number;
  width: number;
  height: number;
  archHeight: number;
  archRadius: number;
  archAngleRad: number;
}

export function validateArchWaveguide(input: ArchWaveguideValidationInput): {
  valid: boolean;
  errors: Partial<
    Record<"length" | "width" | "height" | "archHeight" | "archRadius" | "archAngleRad", string>
  >;
} {
  const errors: Partial<
    Record<"length" | "width" | "height" | "archHeight" | "archRadius" | "archAngleRad", string>
  > = {};

  if (!Number.isFinite(input.length) || input.length <= 0) {
    errors.length = "Waveguide length L must be strictly positive.";
  }
  if (!Number.isFinite(input.width) || input.width <= 0) {
    errors.width = "Strip width w must be strictly positive.";
  }
  if (!Number.isFinite(input.height) || input.height <= 0) {
    errors.height = "Thickness h must be strictly positive.";
  }

  if (input.archProfile === "parabolic_arch") {
    if (!Number.isFinite(input.archHeight) || input.archHeight < 0) {
      errors.archHeight = "Apex arch height must be non-negative.";
    }
  } else {
    const halfWidth = input.width > 0 ? input.width / 2 : 0;
    if (!Number.isFinite(input.archRadius) || input.archRadius <= 0) {
      errors.archRadius = "Centerline arc radius R_arc must be strictly positive.";
    } else if (input.archRadius <= halfWidth) {
      errors.archRadius = `Arc radius R_arc must exceed half-width w/2 (${formatLengthAuto(halfWidth) ?? `${halfWidth} m`}) to prevent inner-edge self-intersection.`;
    }
    const absAngle = Math.abs(input.archAngleRad);
    if (!Number.isFinite(absAngle) || absAngle <= 0) {
      errors.archAngleRad = "Opening angle Δθ must be strictly greater than 0°.";
    } else if (absAngle >= 2 * Math.PI - 1e-9) {
      errors.archAngleRad =
        "Opening angle |Δθ| must be strictly less than 360° to prevent self-overlap.";
    }
  }

  return {
    valid: Object.keys(errors).length === 0,
    errors,
  };
}

export function validateTubeRadii(innerRadius: number, outerRadius: number): string | null {
  if (!Number.isFinite(innerRadius) || innerRadius <= 0) {
    return "Inner radius R_in must be strictly greater than 0.";
  }
  if (!Number.isFinite(outerRadius) || outerRadius <= 0) {
    return "Outer radius R_out must be strictly greater than 0.";
  }
  if (innerRadius >= outerRadius) {
    return "Inner radius R_in must be strictly smaller than outer radius R_out.";
  }
  return null;
}

export function validateTorusRadii(majorRadius: number, minorRadius: number): string | null {
  if (!Number.isFinite(majorRadius) || majorRadius <= 0) {
    return "Major radius R_maj must be strictly greater than 0.";
  }
  if (!Number.isFinite(minorRadius) || minorRadius <= 0) {
    return "Minor tube radius r_min must be strictly greater than 0.";
  }
  if (minorRadius >= majorRadius) {
    return "Minor tube radius r_min must be strictly smaller than major radius R_maj to avoid spindle self-intersection.";
  }
  return null;
}

export interface WrinkleShellValidationInput {
  width: number;
  wrinklePeriodY: number;
  wrinkleThickness: number;
  wrinkleProfileExpr: string;
  wrinkleMembraneStrain: number;
  wrinkleC13OverC33: number;
  z0: number;
}

export function validateWrinkleShell(input: WrinkleShellValidationInput): {
  valid: boolean;
  errors: Partial<
    Record<
      | "width"
      | "wrinklePeriodY"
      | "wrinkleThickness"
      | "wrinkleProfileExpr"
      | "wrinkleMembraneStrain"
      | "wrinkleC13OverC33"
      | "z0",
      string
    >
  >;
} {
  const errors: Partial<
    Record<
      | "width"
      | "wrinklePeriodY"
      | "wrinkleThickness"
      | "wrinkleProfileExpr"
      | "wrinkleMembraneStrain"
      | "wrinkleC13OverC33"
      | "z0",
      string
    >
  > = {};
  if (!Number.isFinite(input.width) || input.width <= 0) {
    errors.width = "Wrinkle span width W must be strictly positive.";
  }
  if (!Number.isFinite(input.wrinklePeriodY) || input.wrinklePeriodY <= 0) {
    errors.wrinklePeriodY = "Periodic ribbon length L_y must be strictly positive.";
  }
  if (!Number.isFinite(input.wrinkleThickness) || input.wrinkleThickness <= 0) {
    errors.wrinkleThickness = "Shell thickness t must be strictly positive.";
  }
  if (typeof input.wrinkleProfileExpr !== "string" || input.wrinkleProfileExpr.trim().length === 0) {
    errors.wrinkleProfileExpr = "Profile expression h(x) must not be empty.";
  }
  if (!Number.isFinite(input.wrinkleMembraneStrain)) {
    errors.wrinkleMembraneStrain = "Membrane strain ε_0 must be finite.";
  }
  if (!Number.isFinite(input.wrinkleC13OverC33)) {
    errors.wrinkleC13OverC33 = "Poisson ratio coupling C13/C33 must be finite.";
  }
  if (!Number.isFinite(input.z0)) {
    errors.z0 = "Base elevation z0 must be finite.";
  }
  return { valid: Object.keys(errors).length === 0, errors };
}

export function hasValidPrimitiveMetricsDimensions(draft: ObjectGeometrySpecDraft): boolean {
  const positiveFinite = (...values: number[]) =>
    values.every((value) => Number.isFinite(value) && value > 0);

  switch (draft.primitiveKind) {
    case "Box":
    case "Ellipsoid":
      return positiveFinite(draft.sizeX, draft.sizeY, draft.sizeZ);
    case "Cylinder":
      return positiveFinite(draft.radius, draft.height);
    case "Sphere":
      return positiveFinite(draft.radius);
    case "Tube":
      return (
        positiveFinite(draft.height) &&
        validateTubeRadii(draft.innerRadius, draft.outerRadius) === null
      );
    case "Cone":
      return (
        positiveFinite(draft.height) &&
        Number.isFinite(draft.bottomRadius) &&
        Number.isFinite(draft.topRadius) &&
        draft.bottomRadius >= 0 &&
        draft.topRadius >= 0 &&
        draft.bottomRadius + draft.topRadius > 0
      );
    case "Torus":
      return validateTorusRadii(draft.majorRadius, draft.minorRadius) === null;
    case "ArchWaveguide":
      return validateArchWaveguide(draft).valid;
    case "Woodpile":
      return !validateWoodpile(draft.woodpile);
    case "WrinkleShell":
      return validateWrinkleShell(draft).valid;
    default:
      return false;
  }
}

function segmentsIntersectProperly(
  a1: PolygonVertexRow,
  a2: PolygonVertexRow,
  b1: PolygonVertexRow,
  b2: PolygonVertexRow,
): boolean {
  const ccw = (p1: PolygonVertexRow, p2: PolygonVertexRow, p3: PolygonVertexRow) =>
    (p3.y_m - p1.y_m) * (p2.x_m - p1.x_m) - (p2.y_m - p1.y_m) * (p3.x_m - p1.x_m);
  const d1 = ccw(b1, b2, a1);
  const d2 = ccw(b1, b2, a2);
  const d3 = ccw(a1, a2, b1);
  const d4 = ccw(a1, a2, b2);
  return (
    ((d1 > 0 && d2 < 0) || (d1 < 0 && d2 > 0)) && ((d3 > 0 && d4 < 0) || (d3 < 0 && d4 > 0))
  );
}

export function validateSimplePolygon(vertices: readonly PolygonVertexRow[]): string | null {
  if (vertices.length < 3) {
    return "Polygon extrusion requires at least 3 vertices.";
  }
  const n = vertices.length;
  for (let i = 0; i < n; i++) {
    const a1 = vertices[i]!;
    const a2 = vertices[(i + 1) % n]!;
    if (Math.hypot(a2.x_m - a1.x_m, a2.y_m - a1.y_m) < 1e-15) {
      return "Adjacent polygon vertices must not coincide.";
    }
    for (let j = i + 2; j < n; j++) {
      if (i === 0 && j === n - 1) continue;
      const b1 = vertices[j]!;
      const b2 = vertices[(j + 1) % n]!;
      if (segmentsIntersectProperly(a1, a2, b1, b2)) {
        return "Polygon contour self-intersects; reorder vertices to form a simple closed polygon.";
      }
    }
  }
  return null;
}

export function applyUniformScaleChange(
  prevScale: readonly [number, number, number],
  nextScale: readonly [number, number, number],
  uniformScale: boolean,
): readonly [number, number, number] {
  if (!uniformScale) return nextScale;
  const changedIndices: number[] = [];
  for (let i = 0; i < 3; i++) {
    if (!Object.is(prevScale[i], nextScale[i])) {
      changedIndices.push(i);
    }
  }
  if (changedIndices.length !== 1) {
    return nextScale;
  }
  const idx = changedIndices[0]!;
  const newVal = nextScale[idx]!;
  if (!Number.isFinite(newVal) || newVal <= 0) {
    return nextScale;
  }
  const prevVal = prevScale[idx]!;
  if (!Number.isFinite(prevVal) || prevVal <= 0) {
    return [newVal, newVal, newVal];
  }
  const ratio = newVal / prevVal;
  return ([0, 1, 2] as const).map((axis) => {
    if (axis === idx) return newVal;
    const base = prevScale[axis]!;
    if (!Number.isFinite(base) || base <= 0) return newVal;
    return Number((base * ratio).toPrecision(12));
  }) as unknown as readonly [number, number, number];
}

export function normalizeScaleForUniformLock(
  scale: readonly [number, number, number],
): readonly [number, number, number] {
  const firstValid = scale.find((v) => Number.isFinite(v) && v > 0) ?? 1;
  return [
    Number.isFinite(scale[0]) && scale[0] > 0 ? scale[0] : firstValid,
    Number.isFinite(scale[1]) && scale[1] > 0 ? scale[1] : firstValid,
    Number.isFinite(scale[2]) && scale[2] > 0 ? scale[2] : firstValid,
  ];
}

export function isUniformPositiveScale(
  scale: readonly [number, number, number],
): boolean {
  const [sx, sy, sz] = scale;
  if (!Number.isFinite(sx) || !Number.isFinite(sy) || !Number.isFinite(sz)) {
    return false;
  }
  if (sx <= 0 || sy <= 0 || sz <= 0) {
    return false;
  }
  const tol = 1e-9 * Math.max(1, Math.abs(sx));
  return Math.abs(sx - sy) <= tol && Math.abs(sx - sz) <= tol;
}

export function canBakeScaleIntoDraft(
  draft: Pick<ObjectGeometrySpecDraft, "primitiveKind" | "scale"> & {
    compositeSummary?: CompositeGeometrySummary | null;
  },
): { ok: true } | { ok: false; reason: string } {
  if (draft.compositeSummary != null) {
    return {
      ok: false,
      reason: "Bake Scale applies to primitive solids only.",
    };
  }
  if (draft.scale.some((c) => !Number.isFinite(c) || c <= 0)) {
    return {
      ok: false,
      reason: "All scale factors must be strictly positive before baking.",
    };
  }
  if (draft.primitiveKind === "Woodpile" && !isUniformPositiveScale(draft.scale)) {
    return { ok: false, reason: "Woodpile preserves its shell and alternating rods only under uniform scaling." };
  }
  if (draft.primitiveKind === "ImportedMesh" && !isUniformPositiveScale(draft.scale)) {
    return {
      ok: false,
      reason: "ImportedMesh only supports uniform unit_scale baking (sx = sy = sz).",
    };
  }
  return { ok: true };
}

export function bakeScaleIntoDraft(
  draft: ObjectGeometrySpecDraft,
): Partial<ObjectGeometrySpecDraft> {
  if (draft.compositeSummary != null) {
    return {};
  }
  const [sx, sy, sz] = draft.scale;
  if (!Number.isFinite(sx) || !Number.isFinite(sy) || !Number.isFinite(sz)) {
    return {};
  }
  if (sx <= 0 || sy <= 0 || sz <= 0) {
    return {};
  }
  const uni = Math.cbrt(Math.abs(sx * sy * sz)) || 1;
  const resetScale: readonly [number, number, number] = [1, 1, 1];
  switch (draft.primitiveKind) {
    case "Box":
    case "Ellipsoid":
      return {
        sizeX: draft.sizeX * Math.abs(sx),
        sizeY: draft.sizeY * Math.abs(sy),
        sizeZ: draft.sizeZ * Math.abs(sz),
        scale: resetScale,
      };
    case "Cylinder":
      return {
        radius: draft.radius * Math.sqrt(Math.abs(sx * sy)),
        height: draft.height * Math.abs(sz),
        scale: resetScale,
      };
    case "Sphere":
      return {
        radius: draft.radius * uni,
        scale: resetScale,
      };
    case "Tube":
      return {
        innerRadius: draft.innerRadius * Math.sqrt(Math.abs(sx * sy)),
        outerRadius: draft.outerRadius * Math.sqrt(Math.abs(sx * sy)),
        height: draft.height * Math.abs(sz),
        scale: resetScale,
      };
    case "Cone":
      return {
        bottomRadius: draft.bottomRadius * Math.sqrt(Math.abs(sx * sy)),
        topRadius: draft.topRadius * Math.sqrt(Math.abs(sx * sy)),
        height: draft.height * Math.abs(sz),
        scale: resetScale,
      };
    case "Torus":
      return {
        majorRadius: draft.majorRadius * Math.sqrt(Math.abs(sx * sy)),
        minorRadius: draft.minorRadius * Math.abs(sz),
        scale: resetScale,
      };
    case "ArchWaveguide":
      return {
        length: draft.length * Math.abs(sx),
        width: draft.width * Math.abs(sy),
        height: draft.height * Math.abs(sz),
        archHeight: draft.archHeight * Math.abs(sz),
        archRadius: draft.archRadius * Math.abs(sy),
        scale: resetScale,
      };
    case "Woodpile": {
      if (!isUniformPositiveScale(draft.scale)) return {};
      const p = draft.woodpile;
      return {
        woodpile: {
          ...p, length: p.length * sx, radius: p.radius * sx, half_height: p.half_height * sx,
          pitch: p.pitch * sx, axis_spacing: p.axis_spacing * sx,
          shell_thickness: p.shell_thickness * sx, stagger: p.stagger * sx,
        },
        scale: resetScale,
      };
    }
    case "WrinkleShell":
      return {
        width: draft.width * Math.abs(sx),
        wrinklePeriodY: draft.wrinklePeriodY * Math.abs(sy),
        wrinkleThickness: draft.wrinkleThickness * Math.abs(sz),
        scale: resetScale,
      };
    case "PolygonExtrusion":
      return {
        height: draft.height * Math.abs(sz),
        polygonVertices: draft.polygonVertices.map((v) => ({
          ...v,
          x_m: v.x_m * sx,
          y_m: v.y_m * sy,
        })),
        scale: resetScale,
      };
    case "ImportedMesh":
      if (!isUniformPositiveScale(draft.scale)) {
        return {};
      }
      return {
        meshUnitScale: Number((draft.meshUnitScale * Math.abs(sx)).toPrecision(12)),
        scale: resetScale,
      };
  }
}
