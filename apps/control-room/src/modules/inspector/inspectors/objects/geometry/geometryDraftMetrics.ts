import type { PrimitiveDraft } from "@/kernel/authoring/geometryLifecycleCommands";
import { validateWoodpile, woodpileMetrics } from "@/shared/domain/geometry/woodpile";

import {
  formatSpanAuto,
  formatVolumeAuto,
  type SceneObjectItem as SceneObject,
} from "../../../panels/model-roots/SpecInspectorHost";
import type { InspectorTone } from "../../../template";

import {
  axisVectorFromSymmetryAxis,
  hasValidPrimitiveMetricsDimensions,
  type ObjectGeometrySpecDraft,
} from "./geometryShared";

export function resolvePreviewOverlayDraft(
  draft: ObjectGeometrySpecDraft,
  lastValid?: Partial<ObjectGeometrySpecDraft> | null,
  externalErrors?: ReadonlyMap<string, string>,
): PrimitiveDraft {
  const errors: Record<string, string> = {};
  if (externalErrors) {
    for (const [k, v] of externalErrors.entries()) {
      errors[k] = v;
    }
  }

  const positiveValue = (
    value: number,
    fallback: number | undefined,
    key: string,
    label: string,
  ): number | null => {
    if (Number.isFinite(value) && value > 0) return value;
    errors[key] ??= !Number.isFinite(value)
      ? `${label} must be a finite SI value.`
      : `${label} must be greater than 0.`;
    return typeof fallback === "number" && Number.isFinite(fallback) && fallback > 0
      ? fallback
      : null;
  };

  const nonNegativeValue = (
    value: number,
    fallback: number | undefined,
    key: string,
    label: string,
  ): number | null => {
    if (Number.isFinite(value) && value >= 0) return value;
    errors[key] ??= !Number.isFinite(value)
      ? `${label} must be a finite SI value.`
      : `${label} must be non-negative.`;
    return typeof fallback === "number" && Number.isFinite(fallback) && fallback >= 0
      ? fallback
      : null;
  };

  const finiteValue = (
    value: number,
    fallback: number | undefined,
    key: string,
    label: string,
  ): number | null => {
    if (Number.isFinite(value)) return value;
    errors[key] ??= `${label} must be a finite SI value.`;
    return typeof fallback === "number" && Number.isFinite(fallback) ? fallback : null;
  };

  const kind: PrimitiveDraft["kind"] = draft.primitiveKind === "Woodpile" ? "Woodpile" :
    draft.primitiveKind === "Cylinder" ||
    draft.primitiveKind === "Tube" ||
    draft.primitiveKind === "Cone"
      ? "Cylinder"
      : draft.primitiveKind === "Sphere"
        ? "Sphere"
        : "Box";

  let dims: [number, number, number] | null = null;
  let cylinderDraft: PrimitiveDraft["cylinder"] | undefined;
  let woodpile: PrimitiveDraft["woodpile"];
  if (draft.primitiveKind === "Cylinder") {
    const r = positiveValue(draft.radius, lastValid?.radius, "radius", "Radius");
    const h = positiveValue(draft.height, lastValid?.height, "height", "Height");
    const axis = axisVectorFromSymmetryAxis(draft.symmetryAxis);
    if (r !== null && h !== null) {
      const absAxis = axis.map(Math.abs);
      dims = [
        2 * (absAxis[0]! * (h * 0.5) + r * Math.sqrt(Math.max(0, 1 - absAxis[0]! * absAxis[0]!))),
        2 * (absAxis[1]! * (h * 0.5) + r * Math.sqrt(Math.max(0, 1 - absAxis[1]! * absAxis[1]!))),
        2 * (absAxis[2]! * (h * 0.5) + r * Math.sqrt(Math.max(0, 1 - absAxis[2]! * absAxis[2]!))),
      ];
      cylinderDraft = { axis, height: h, radius: r };
    }
  } else if (draft.primitiveKind === "Sphere") {
    const r = positiveValue(draft.radius, lastValid?.radius, "radius", "Radius");
    dims = r !== null ? [2 * r, 2 * r, 2 * r] : null;
  } else if (draft.primitiveKind === "Tube") {
    const outR = positiveValue(
      draft.outerRadius,
      lastValid?.outerRadius,
      "outerRadius",
      "Outer radius",
    );
    const inR = positiveValue(
      draft.innerRadius,
      lastValid?.innerRadius,
      "innerRadius",
      "Inner radius",
    );
    if (inR !== null && outR !== null && inR >= outR && draft.innerRadius >= draft.outerRadius) {
      errors.innerRadius ??= "Inner radius R_in must be strictly smaller than outer radius R_out.";
    }
    const effOutR =
      draft.innerRadius >= draft.outerRadius &&
      typeof lastValid?.outerRadius === "number" &&
      lastValid.outerRadius > 0
        ? lastValid.outerRadius
        : outR;
    const h = positiveValue(draft.height, lastValid?.height, "height", "Height");
    dims = effOutR !== null && h !== null ? [2 * effOutR, h, 2 * effOutR] : null;
  } else if (draft.primitiveKind === "Cone") {
    const bR = nonNegativeValue(
      draft.bottomRadius,
      lastValid?.bottomRadius,
      "bottomRadius",
      "Bottom radius",
    );
    const tR = nonNegativeValue(
      draft.topRadius,
      lastValid?.topRadius,
      "topRadius",
      "Top radius",
    );
    const h = positiveValue(draft.height, lastValid?.height, "height", "Height");
    let maxR = bR !== null && tR !== null ? Math.max(bR, tR) : null;
    if (maxR !== null && maxR <= 0) {
      errors.bottomRadius ??= "At least one cone radius must be strictly positive.";
      const fallbackMax = Math.max(lastValid?.bottomRadius ?? 0, lastValid?.topRadius ?? 0);
      maxR = fallbackMax > 0 ? fallbackMax : null;
    }
    dims = maxR !== null && h !== null ? [2 * maxR, h, 2 * maxR] : null;
  } else if (draft.primitiveKind === "Torus") {
    const majR = positiveValue(
      draft.majorRadius,
      lastValid?.majorRadius,
      "majorRadius",
      "Major radius",
    );
    const minR = positiveValue(
      draft.minorRadius,
      lastValid?.minorRadius,
      "minorRadius",
      "Minor radius",
    );
    if (majR !== null && minR !== null) {
      const d = 2 * (majR + minR);
      dims = [d, d, 2 * minR];
    }
  } else if (draft.primitiveKind === "ArchWaveguide") {
    const len = positiveValue(draft.length, lastValid?.length, "length", "Span length");
    const wid = positiveValue(draft.width, lastValid?.width, "width", "Strip width");
    const h = positiveValue(draft.height, lastValid?.height, "height", "Height");
    const archH = nonNegativeValue(
      draft.archHeight,
      lastValid?.archHeight,
      "archHeight",
      "Apex arch height",
    );
    dims =
      len !== null && wid !== null && h !== null && archH !== null
        ? [len, wid, h + archH]
        : null;
  } else if (draft.primitiveKind === "Woodpile") {
    const error = validateWoodpile(draft.woodpile);
    if (error) errors.woodpile = error;
    woodpile = error ? lastValid?.woodpile : draft.woodpile;
    if (woodpile && !validateWoodpile(woodpile)) dims = woodpileMetrics(woodpile).size;
    else woodpile = undefined;
  } else if (draft.primitiveKind === "WrinkleShell") {
    const wid = positiveValue(draft.width, lastValid?.width, "width", "Wrinkle width");
    const py = positiveValue(
      draft.wrinklePeriodY,
      lastValid?.wrinklePeriodY,
      "wrinklePeriodY",
      "Period Y",
    );
    const t = positiveValue(
      draft.wrinkleThickness,
      lastValid?.wrinkleThickness,
      "wrinkleThickness",
      "Thickness",
    );
    if (!draft.wrinkleProfileExpr.trim()) {
      errors.wrinkleProfileExpr ??= "Profile expression h(x) must not be empty.";
    }
    dims = wid !== null && py !== null && t !== null ? [wid, py, t] : null;
  } else if (draft.primitiveKind === "PolygonExtrusion") {
    const h = positiveValue(draft.height, lastValid?.height, "height", "Height");
    const verts =
      draft.polygonVertices.length >= 3
        ? draft.polygonVertices
        : lastValid?.polygonVertices ?? [];
    if (h !== null && verts.length >= 3) {
      const xs = verts.map((v) => v.x_m);
      const ys = verts.map((v) => v.y_m);
      const spanX = Math.max(...xs) - Math.min(...xs);
      const spanY = Math.max(...ys) - Math.min(...ys);
      dims = [Math.max(spanX, 1e-9), Math.max(spanY, 1e-9), h];
    }
  } else {
    const sx = positiveValue(draft.sizeX, lastValid?.sizeX, "sizeX", "Extent X");
    const sy = positiveValue(draft.sizeY, lastValid?.sizeY, "sizeY", "Extent Y");
    const sz = positiveValue(draft.sizeZ, lastValid?.sizeZ, "sizeZ", "Thickness Z");
    dims = sx !== null && sy !== null && sz !== null ? [sx, sy, sz] : null;
  }

  const fbTrans = lastValid?.translation;
  const tx = finiteValue(draft.translation[0], fbTrans?.[0], "translation.0", "Position X");
  const ty = finiteValue(draft.translation[1], fbTrans?.[1], "translation.1", "Position Y");
  const tz = finiteValue(draft.translation[2], fbTrans?.[2], "translation.2", "Position Z");

  return {
    ...(woodpile ? { woodpile } : {}),
    ...(cylinderDraft ? { cylinder: cylinderDraft } : {}),
    kind,
    dimensions: dims,
    translation: tx !== null && ty !== null && tz !== null ? [tx, ty, tz] : null,
    errors,
  };
}

export function updateLastValidDraftSnapshot(
  prev: ObjectGeometrySpecDraft,
  current: ObjectGeometrySpecDraft,
): ObjectGeometrySpecDraft {
  const pos = (next: number, fb: number) => (Number.isFinite(next) && next > 0 ? next : fb);
  const nonNeg = (next: number, fb: number) => (Number.isFinite(next) && next >= 0 ? next : fb);
  const fin = (next: number, fb: number) => (Number.isFinite(next) ? next : fb);

  const coneRadiiValid =
    Number.isFinite(current.bottomRadius) &&
    current.bottomRadius >= 0 &&
    Number.isFinite(current.topRadius) &&
    current.topRadius >= 0 &&
    current.bottomRadius + current.topRadius > 0;

  return {
    ...current,
    woodpile: current.primitiveKind === "Woodpile" && validateWoodpile(current.woodpile)
      ? prev.woodpile : current.woodpile,
    sizeX: pos(current.sizeX, prev.sizeX),
    sizeY: pos(current.sizeY, prev.sizeY),
    sizeZ: pos(current.sizeZ, prev.sizeZ),
    radius: pos(current.radius, prev.radius),
    height: pos(current.height, prev.height),
    innerRadius:
      Number.isFinite(current.innerRadius) &&
      current.innerRadius > 0 &&
      current.innerRadius < pos(current.outerRadius, prev.outerRadius)
        ? current.innerRadius
        : prev.innerRadius,
    outerRadius:
      Number.isFinite(current.outerRadius) &&
      current.outerRadius > 0 &&
      current.outerRadius > pos(current.innerRadius, prev.innerRadius)
        ? current.outerRadius
        : prev.outerRadius,
    bottomRadius: coneRadiiValid ? current.bottomRadius : prev.bottomRadius,
    topRadius: coneRadiiValid ? current.topRadius : prev.topRadius,
    majorRadius: pos(current.majorRadius, prev.majorRadius),
    minorRadius: pos(current.minorRadius, prev.minorRadius),
    length: pos(current.length, prev.length),
    width: pos(current.width, prev.width),
    archHeight: nonNeg(current.archHeight, prev.archHeight),
    wrinklePeriodY: pos(current.wrinklePeriodY, prev.wrinklePeriodY),
    wrinkleThickness: pos(current.wrinkleThickness, prev.wrinkleThickness),
    wrinkleMembraneStrain: fin(current.wrinkleMembraneStrain, prev.wrinkleMembraneStrain),
    wrinkleC13OverC33: fin(current.wrinkleC13OverC33, prev.wrinkleC13OverC33),
    translation: [
      fin(current.translation[0], prev.translation[0]),
      fin(current.translation[1], prev.translation[1]),
      fin(current.translation[2], prev.translation[2]),
    ],
  };
}

export function resolveMeshStatusFromObject(sceneObj: SceneObject): {
  tone: InspectorTone;
  label: string;
} {
  const tags = Array.isArray(sceneObj.tags) ? sceneObj.tags : [];
  if (tags.includes("validation:blocked")) {
    return { tone: "err", label: "Validation blocked" };
  }
  if (tags.includes("mesh:building")) {
    return { tone: "live", label: "Mesh building" };
  }
  if (tags.includes("mesh:failed")) {
    return { tone: "err", label: "Mesh failed" };
  }
  if (tags.includes("mesh:dirty")) {
    return { tone: "stale", label: "Mesh build required" };
  }
  if (tags.includes("mesh:ready")) {
    return { tone: "ok", label: "Mesh current" };
  }
  return { tone: "info", label: "Parametric" };
}

export function computeDraftSummaryMetrics(draft: ObjectGeometrySpecDraft): {
  spanText: string | null;
  volumeText: string | null;
} {
  if (draft.compositeSummary) {
    const size = draft.compositeSummary.boundsMeters?.size;
    return {
      spanText: size ? formatSpanAuto([size[0], size[1], size[2]]) : null,
      volumeText: null,
    };
  }
  if (!hasValidPrimitiveMetricsDimensions(draft)) {
    return { spanText: null, volumeText: null };
  }

  switch (draft.primitiveKind) {
    case "Box":
      return {
        spanText: formatSpanAuto([draft.sizeX, draft.sizeY, draft.sizeZ]),
        volumeText: formatVolumeAuto(draft.sizeX * draft.sizeY * draft.sizeZ),
      };
    case "Ellipsoid":
      return {
        spanText: formatSpanAuto([draft.sizeX, draft.sizeY, draft.sizeZ]),
        volumeText: formatVolumeAuto((Math.PI / 6) * draft.sizeX * draft.sizeY * draft.sizeZ),
      };
    case "Cylinder":
      return {
        spanText: formatSpanAuto([2 * draft.radius, 2 * draft.radius, draft.height]),
        volumeText: formatVolumeAuto(Math.PI * draft.radius * draft.radius * draft.height),
      };
    case "Sphere":
      return {
        spanText: formatSpanAuto([2 * draft.radius, 2 * draft.radius, 2 * draft.radius]),
        volumeText: formatVolumeAuto((4 / 3) * Math.PI * Math.pow(draft.radius, 3)),
      };
    case "Tube":
      return {
        spanText: formatSpanAuto([2 * draft.outerRadius, 2 * draft.outerRadius, draft.height]),
        volumeText:
          draft.outerRadius > draft.innerRadius
            ? formatVolumeAuto(
                Math.PI *
                  (draft.outerRadius * draft.outerRadius -
                    draft.innerRadius * draft.innerRadius) *
                  draft.height,
              )
            : null,
      };
    case "Cone":
      return {
        spanText: formatSpanAuto([
          2 * Math.max(draft.bottomRadius, draft.topRadius),
          2 * Math.max(draft.bottomRadius, draft.topRadius),
          draft.height,
        ]),
        volumeText: formatVolumeAuto(
          ((Math.PI * draft.height) / 3) *
            (draft.bottomRadius * draft.bottomRadius +
              draft.bottomRadius * draft.topRadius +
              draft.topRadius * draft.topRadius),
        ),
      };
    case "Torus": {
      const outerD = 2 * (draft.majorRadius + draft.minorRadius);
      return {
        spanText: formatSpanAuto([outerD, outerD, 2 * draft.minorRadius]),
        volumeText: formatVolumeAuto(
          2 * Math.PI * Math.PI * draft.majorRadius * draft.minorRadius * draft.minorRadius,
        ),
      };
    }
    case "ArchWaveguide": {
      const rise =
        draft.archProfile === "circular_arc"
          ? draft.archRadius * (1 - Math.cos(Math.abs(draft.archAngleRad) / 2))
          : draft.archHeight;
      return {
        spanText: formatSpanAuto([draft.length, draft.width, draft.height + rise]),
        volumeText: formatVolumeAuto(draft.length * draft.width * draft.height),
      };
    }
    case "Woodpile":
      return { spanText: formatSpanAuto(woodpileMetrics(draft.woodpile).size), volumeText: null };
    case "WrinkleShell":
      return {
        spanText: formatSpanAuto([draft.width, draft.wrinklePeriodY, draft.wrinkleThickness]),
        volumeText: formatVolumeAuto(draft.width * draft.wrinklePeriodY * draft.wrinkleThickness),
      };
    default:
      return { spanText: null, volumeText: null };
  }
}
