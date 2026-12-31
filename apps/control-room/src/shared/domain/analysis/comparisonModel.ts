import type {
  DerivedDatasetRegistry,
  DerivedPayloadCache,
} from "@/kernel/analysis/derivedDatasetRegistry";
import type {
  AnalysisInstance,
  AnalyticalModelApplicabilityStatus,
  AnalyticalModelCopiedConfig,
  AnalyticalModelInstance,
  AnalyticalQuantityKind,
  AnalyticalReferenceBinding,
  AnalyticalReferenceBindingMode,
  AnalyticalReferencePinnedSnapshot,
  AnalyticalReferencePresentation,
  AnalyzeWorkspaceState,
} from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";
import { minMaxFinite } from "@/shared/charts/ScientificEChart";

import {
  parseTabularDataForFit,
  toScientificModelProvenance,
  type AnalyticalModelManifestDto,
  type EvaluateResultDto,
  type EvaluatedQuantityPayloadDto,
} from "./analyticalStudyModel";
import type { TrajectoryPostprocessResultWithTarget } from "./targetScopeModel";

// ============================================================================
// 1. COMPARISON SERIES & AXIS SEMANTICS (STAGE 1E & 1F)
// ============================================================================

export type ComparisonPhysicalAxis =
  | "frequency_hz"
  | "magnetic_field_t"
  | "wavevector_rad_per_m"
  | "time_s"
  | "position_m"
  | "custom";

export type ComparisonNormalizationKind =
  | "absolute_si"
  | "psd_one_sided"
  | "peak_normalized_unit"
  | "l2_normalized"
  | "unspecified";

export type ComparisonInputSourceKind =
  | "instance_output"
  | "analytical_model"
  | "simulation_data"
  | "imported_table";

export type ComparisonSeriesAvailability =
  | { readonly state: "ready" }
  | { readonly state: "cache_evicted_unavailable"; readonly reason: string }
  | { readonly state: "external_file_missing"; readonly reason: string }
  | { readonly state: "model_missing"; readonly reason: string }
  | { readonly state: "uncomputed_draft"; readonly reason: string };

export interface ComparisonCurve1DPayload {
  readonly kind: "curve_1d";
  readonly xAxis: ComparisonPhysicalAxis;
  readonly yAxis: ComparisonPhysicalAxis;
  readonly xLabel: string;
  readonly xUnitSi: string;
  readonly yLabel: string;
  readonly yUnitSi: string;
  readonly quantityKind?: AnalyticalQuantityKind | "fft_psd" | "fft_amplitude" | "custom";
  readonly normalization: ComparisonNormalizationKind;
  readonly branchId?: string;
  readonly modeId?: string;
  readonly sampleIds: readonly string[];
  readonly xSi: readonly number[];
  readonly ySi: readonly number[];
}

export interface ComparisonScalarMarkerPayload {
  readonly kind: "scalar_marker";
  /** Physical axis on which the scalar marker lies (e.g. `frequency_hz` for `f0_scalar`). */
  readonly axis: ComparisonPhysicalAxis;
  readonly label: string;
  readonly unitSi: string;
  readonly valueSi: number;
  readonly quantityKind: AnalyticalQuantityKind;
  readonly branchId?: string;
  readonly sampleId?: string;
  /** Strictly `false` — `f0_scalar` NEVER fabricates a spectral amplitude! */
  readonly suppliesAmplitude: false;
}

export type ComparisonSeriesPayload =
  | ComparisonCurve1DPayload
  | ComparisonScalarMarkerPayload;

export interface ComparisonSeriesEntry {
  readonly entryId: string;
  readonly label: string;
  readonly sourceKind: ComparisonInputSourceKind;
  readonly provenanceLabel: string;
  readonly bindingMode?: AnalyticalReferenceBindingMode;
  readonly targetModelInstanceId?: string;
  readonly copiedConfig?: AnalyticalModelCopiedConfig;
  readonly pinnedSnapshot?: AnalyticalReferencePinnedSnapshot;
  readonly instanceId?: string;
  readonly outputId?: string;
  readonly outputRevision?: string;
  readonly payloadLeaseId?: string;
  readonly persistedArtifactPath?: string | null;
  readonly externalFilePath?: string | null;
  readonly status: "ready" | "stale" | "unavailable" | "draft";
  readonly staleReason?: string | null;
  readonly availability: ComparisonSeriesAvailability;
  readonly isSynthetic?: boolean;
  readonly syntheticFallback?: boolean;
  readonly applicabilityStatus?: AnalyticalModelApplicabilityStatus;
  readonly applicabilityReasons?: readonly string[];
  readonly presentation: AnalyticalReferencePresentation;
  readonly payload: ComparisonSeriesPayload | null;
}

export type ComparisonBlockerCode =
  | "insufficient_inputs"
  | "synthetic_fallback_forbidden"
  | "series_unavailable"
  | "incompatible_x_axis"
  | "unit_mismatch"
  | "normalization_unspecified"
  | "normalization_mismatch"
  | "scalar_marker_axis_mismatch"
  | "incompatible_model_applicability";

export interface ComparisonCompatibilityBlocker {
  readonly code: ComparisonBlockerCode;
  readonly entryIds: readonly string[];
  readonly message: string;
}

export interface ComparisonCompatibilityReport {
  readonly canPlotOverlay: boolean;
  readonly canComputeDifference: boolean;
  readonly xAxis: ComparisonPhysicalAxis | null;
  readonly xUnitSi: string | null;
  readonly yUnitSi: string | null;
  readonly normalization: ComparisonNormalizationKind | null;
  readonly blockers: readonly ComparisonCompatibilityBlocker[];
  readonly warnings: readonly string[];
  readonly markerEntries: readonly ComparisonSeriesEntry[];
  readonly curveEntries: readonly ComparisonSeriesEntry[];
}

export interface ComparisonAlignmentRule {
  readonly mode: "common_overlap" | "reference_grid" | "explicit_range";
  readonly interpolation: "linear" | "nearest_exact";
  readonly gapPolicy: "break_on_gap" | "fail_on_gap";
  readonly explicitMinSi?: number | null;
  readonly explicitMaxSi?: number | null;
  readonly maxGapMultiple?: number;
}

export const DEFAULT_COMPARISON_ALIGNMENT_RULE: ComparisonAlignmentRule = Object.freeze({
  mode: "common_overlap",
  interpolation: "linear",
  gapPolicy: "break_on_gap",
  maxGapMultiple: 4,
});

export interface ComparisonDifferenceResult {
  readonly ok: true;
  readonly seriesAId: string;
  readonly seriesBId: string;
  readonly xUnitSi: string;
  readonly yUnitSi: string;
  readonly overlapMinSi: number;
  readonly overlapMaxSi: number;
  readonly sampleCount: number;
  readonly skippedGapCount: number;
  readonly xSi: readonly number[];
  readonly yASi: readonly number[];
  readonly yBSi: readonly number[];
  readonly deltaYSi: readonly number[];
  readonly rmseSi: number;
  readonly maxAbsErrorSi: number;
  readonly meanRelativeError: number;
}

export interface ComparisonDifferenceFailure {
  readonly ok: false;
  readonly reason: string;
}

// ============================================================================
// 2. QUANTITY -> AXIS MAPPING (ZERO PUBLICATION-NAME BRANCHES!)
// ============================================================================

export function inferAxisFromUnitSi(unitSi: string | null | undefined): ComparisonPhysicalAxis {
  const norm = (unitSi ?? "").trim();
  switch (norm) {
    case "Hz":
      return "frequency_hz";
    case "T":
      return "magnetic_field_t";
    case "rad/m":
      return "wavevector_rad_per_m";
    case "s":
      return "time_s";
    case "m":
      return "position_m";
    default:
      return "custom";
  }
}

export function buildComparisonPayloadFromEvaluateResult(
  result: EvaluateResultDto,
  branchId?: string | null,
): ComparisonSeriesPayload | null {
  const payload = result.payload;
  if (payload.kind === "scalar") {
    return {
      kind: "scalar_marker",
      axis: inferAxisFromUnitSi(payload.unit_si),
      label: payload.label,
      unitSi: payload.unit_si,
      valueSi: payload.value_si,
      quantityKind: result.quantity,
      branchId: payload.branch_id,
      sampleId: payload.sample_id,
      suppliesAmplitude: false,
    };
  }
  if (payload.kind === "curve1_d") {
    const branch =
      (branchId
        ? payload.branches.find((b) => b.branch_id === branchId)
        : null) ?? payload.branches[0];
    if (!branch) return null;
    return {
      kind: "curve_1d",
      xAxis: inferAxisFromUnitSi(payload.x_unit_si),
      yAxis: inferAxisFromUnitSi(payload.y_unit_si),
      xLabel: payload.x_label,
      xUnitSi: payload.x_unit_si,
      yLabel: payload.y_label,
      yUnitSi: payload.y_unit_si,
      quantityKind: result.quantity,
      normalization: "absolute_si",
      branchId: branch.branch_id,
      ...(branch.mode_id ? { modeId: branch.mode_id } : {}),
      sampleIds:
        branch.sample_ids && branch.sample_ids.length === branch.x_si.length
          ? [...branch.sample_ids]
          : branch.x_si.map((_, idx) => `${branch.branch_id}:s${idx}`),
      xSi: [...branch.x_si],
      ySi: [...branch.y_si],
    };
  }
  return null;
}

// ============================================================================
// 3. COMPATIBILITY GUARD (FAIL-CLOSED, SPEC 36 §6 & MASTERPLAN 1E/1F)
// ============================================================================

export function evaluateComparisonCompatibility(
  entries: readonly ComparisonSeriesEntry[],
): ComparisonCompatibilityReport {
  const blockers: ComparisonCompatibilityBlocker[] = [];
  const warnings: string[] = [];

  if (entries.length < 2) {
    blockers.push({
      code: "insufficient_inputs",
      entryIds: entries.map((e) => e.entryId),
      message: "Comparison requires at least 2 explicit inputs.",
    });
  }

  const curveEntries: ComparisonSeriesEntry[] = [];
  const markerEntries: ComparisonSeriesEntry[] = [];

  for (const entry of entries) {
    if (entry.isSynthetic || entry.syntheticFallback) {
      blockers.push({
        code: "synthetic_fallback_forbidden",
        entryIds: [entry.entryId],
        message: `"${entry.label}" is a synthetic fallback preview and cannot be used in quantitative Comparison or export.`,
      });
      continue;
    }

    if (entry.availability.state !== "ready") {
      blockers.push({
        code: "series_unavailable",
        entryIds: [entry.entryId],
        message: `"${entry.label}" is unavailable: ${entry.availability.reason}`,
      });
      continue;
    }

    if (entry.applicabilityStatus === "incompatible") {
      blockers.push({
        code: "incompatible_model_applicability",
        entryIds: [entry.entryId],
        message: `"${entry.label}" has Incompatible physical applicability${entry.applicabilityReasons?.length ? `: ${entry.applicabilityReasons.join("; ")}` : "."}`,
      });
    } else if (
      entry.applicabilityStatus === "approximation" ||
      entry.applicabilityStatus === "outside_validity_range"
    ) {
      warnings.push(
        `"${entry.label}" applicability is ${entry.applicabilityStatus.replace(/_/g, " ")}${entry.applicabilityReasons?.length ? ` (${entry.applicabilityReasons.join("; ")})` : ""}.`,
      );
    }

    if (!entry.payload) {
      blockers.push({
        code: "series_unavailable",
        entryIds: [entry.entryId],
        message: `"${entry.label}" has no materialized values to compare.`,
      });
      continue;
    }

    if (entry.payload.kind === "scalar_marker") {
      markerEntries.push(entry);
    } else {
      curveEntries.push(entry);
    }
  }

  const refCurve = curveEntries[0]?.payload as ComparisonCurve1DPayload | undefined;
  let sharedXAxis: ComparisonPhysicalAxis | null = refCurve?.xAxis ?? null;
  let sharedXUnitSi: string | null = refCurve?.xUnitSi ?? null;
  let sharedYUnitSi: string | null = refCurve?.yUnitSi ?? null;
  let sharedNormalization: ComparisonNormalizationKind | null =
    refCurve?.normalization ?? null;

  let normalizationMismatch = false;
  let yUnitMismatch = false;

  for (const entry of curveEntries) {
    const payload = entry.payload as ComparisonCurve1DPayload;
    if (payload.normalization === "unspecified") {
      blockers.push({
        code: "normalization_unspecified",
        entryIds: [entry.entryId],
        message: `"${entry.label}" does not declare its normalization; specify normalization explicitly before comparing.`,
      });
    }

    if (refCurve) {
      if (payload.xAxis !== refCurve.xAxis) {
        blockers.push({
          code: "incompatible_x_axis",
          entryIds: [curveEntries[0]!.entryId, entry.entryId],
          message: `Incompatible X axes: "${curveEntries[0]!.label}" uses ${refCurve.xLabel} [${refCurve.xUnitSi}] while "${entry.label}" uses ${payload.xLabel} [${payload.xUnitSi}]. Overlaying them is blocked.`,
        });
        sharedXAxis = null;
      } else if (payload.xUnitSi !== refCurve.xUnitSi) {
        blockers.push({
          code: "unit_mismatch",
          entryIds: [curveEntries[0]!.entryId, entry.entryId],
          message: `Mismatched X SI units: "${curveEntries[0]!.label}" uses [${refCurve.xUnitSi}] while "${entry.label}" uses [${payload.xUnitSi}].`,
        });
        sharedXUnitSi = null;
      }

      if (payload.yUnitSi !== refCurve.yUnitSi) {
        yUnitMismatch = true;
        blockers.push({
          code: "unit_mismatch",
          entryIds: [curveEntries[0]!.entryId, entry.entryId],
          message: `Mismatched Y SI units: "${curveEntries[0]!.label}" uses [${refCurve.yUnitSi}] while "${entry.label}" uses [${payload.yUnitSi}].`,
        });
        sharedYUnitSi = null;
      }

      if (
        payload.normalization !== "unspecified" &&
        refCurve.normalization !== "unspecified" &&
        payload.normalization !== refCurve.normalization
      ) {
        normalizationMismatch = true;
        blockers.push({
          code: "normalization_mismatch",
          entryIds: [curveEntries[0]!.entryId, entry.entryId],
          message: `Normalization mismatch: "${curveEntries[0]!.label}" (${refCurve.normalization}) vs "${entry.label}" (${payload.normalization}).`,
        });
        sharedNormalization = null;
      }
    }
  }

  // Scalar markers (e.g. f0_scalar [Hz]) may mark a frequency X-axis (FFT spectrum)
  // OR a frequency Y-axis (f(H)/f(k) plot) — NEVER fabricating amplitude!
  for (const marker of markerEntries) {
    const mp = marker.payload as ComparisonScalarMarkerPayload;
    if (refCurve) {
      const matchesX = mp.axis === refCurve.xAxis && mp.unitSi === refCurve.xUnitSi;
      const matchesY = mp.axis === refCurve.yAxis && mp.unitSi === refCurve.yUnitSi;
      if (!matchesX && !matchesY) {
        blockers.push({
          code: "scalar_marker_axis_mismatch",
          entryIds: [curveEntries[0]!.entryId, marker.entryId],
          message: `Scalar marker "${marker.label}" [${mp.unitSi}] does not match either axis of "${curveEntries[0]!.label}" (${refCurve.xLabel} [${refCurve.xUnitSi}], ${refCurve.yLabel} [${refCurve.yUnitSi}]).`,
        });
      }
    } else if (sharedXAxis === null) {
      sharedXAxis = mp.axis;
      sharedXUnitSi = mp.unitSi;
    }
  }

  const hasHardPlotBlocker = blockers.some(
    (b) =>
      b.code === "insufficient_inputs" ||
      b.code === "synthetic_fallback_forbidden" ||
      b.code === "series_unavailable" ||
      b.code === "incompatible_x_axis" ||
      b.code === "unit_mismatch" ||
      b.code === "normalization_unspecified" ||
      b.code === "normalization_mismatch" ||
      b.code === "scalar_marker_axis_mismatch" ||
      b.code === "incompatible_model_applicability",
  );

  const canPlotOverlay = !hasHardPlotBlocker;
  const canComputeDifference =
    canPlotOverlay &&
    curveEntries.length >= 2 &&
    !normalizationMismatch &&
    !yUnitMismatch &&
    sharedXAxis !== null;

  return {
    canPlotOverlay,
    canComputeDifference,
    xAxis: sharedXAxis,
    xUnitSi: sharedXUnitSi,
    yUnitSi: sharedYUnitSi,
    normalization: sharedNormalization,
    blockers,
    warnings,
    markerEntries,
    curveEntries,
  };
}

// ============================================================================
// 4. EXPLICIT DIFFERENCE / INTERPOLATION WITH GAP POLICY
// ============================================================================

function sortPoints(
  xSi: readonly number[],
  ySi: readonly number[],
): readonly { readonly x: number; readonly y: number }[] {
  const n = Math.min(xSi.length, ySi.length);
  const pts: { x: number; y: number }[] = [];
  for (let i = 0; i < n; i += 1) {
    const x = xSi[i]!;
    const y = ySi[i]!;
    if (Number.isFinite(x) && Number.isFinite(y)) {
      pts.push({ x, y });
    }
  }
  pts.sort((a, b) => a.x - b.x);
  return pts;
}

function medianStep(points: readonly { readonly x: number }[]): number {
  if (points.length < 2) return 0;
  const steps: number[] = [];
  for (let i = 1; i < points.length; i += 1) {
    const dx = points[i]!.x - points[i - 1]!.x;
    if (dx > 0) steps.push(dx);
  }
  if (steps.length === 0) return 0;
  steps.sort((a, b) => a - b);
  return steps[Math.floor(steps.length / 2)]!;
}

export function computeExplicitComparisonDifference(
  entryA: ComparisonSeriesEntry,
  entryB: ComparisonSeriesEntry,
  rule: ComparisonAlignmentRule = DEFAULT_COMPARISON_ALIGNMENT_RULE,
): ComparisonDifferenceResult | ComparisonDifferenceFailure {
  const report = evaluateComparisonCompatibility([entryA, entryB]);
  if (!report.canComputeDifference) {
    return {
      ok: false,
      reason:
        report.blockers[0]?.message ??
        "Numerical difference requires 2 compatible 1D series with matching axes, SI units, and normalization.",
    };
  }

  const curveA = entryA.payload as ComparisonCurve1DPayload;
  const curveB = entryB.payload as ComparisonCurve1DPayload;
  const ptsA = sortPoints(curveA.xSi, curveA.ySi);
  const ptsB = sortPoints(curveB.xSi, curveB.ySi);
  if (ptsA.length < 2 || ptsB.length < 2) {
    return {
      ok: false,
      reason: "Both series must contain at least 2 finite samples for difference computation.",
    };
  }

  const minA = ptsA[0]!.x;
  const maxA = ptsA[ptsA.length - 1]!.x;
  const minB = ptsB[0]!.x;
  const maxB = ptsB[ptsB.length - 1]!.x;

  let overlapMin = Math.max(minA, minB);
  let overlapMax = Math.min(maxA, maxB);
  if (rule.mode === "explicit_range") {
    if (rule.explicitMinSi != null) overlapMin = Math.max(overlapMin, rule.explicitMinSi);
    if (rule.explicitMaxSi != null) overlapMax = Math.min(overlapMax, rule.explicitMaxSi);
  }
  if (overlapMin >= overlapMax) {
    return {
      ok: false,
      reason: "Selected series have no common overlapping X range.",
    };
  }

  const medStepB = medianStep(ptsB);
  const gapThreshold =
    medStepB > 0 ? medStepB * Math.max(1.5, rule.maxGapMultiple ?? 4) : Number.POSITIVE_INFINITY;

  const xOut: number[] = [];
  const yAOut: number[] = [];
  const yBOut: number[] = [];
  const deltaOut: number[] = [];
  let skippedGapCount = 0;

  let bCursor = 0;
  for (const pt of ptsA) {
    if (pt.x < overlapMin || pt.x > overlapMax) continue;
    while (bCursor + 1 < ptsB.length && ptsB[bCursor + 1]!.x < pt.x) {
      bCursor += 1;
    }
    const left = ptsB[bCursor]!;
    const right = ptsB[Math.min(ptsB.length - 1, bCursor + 1)]!;
    const span = right.x - left.x;

    if (span > gapThreshold) {
      if (rule.gapPolicy === "fail_on_gap") {
        return {
          ok: false,
          reason: `Gap detected in "${entryB.label}" at x = ${pt.x} ${curveB.xUnitSi} (span ${span} exceeds gap threshold).`,
        };
      }
      skippedGapCount += 1;
      continue;
    }

    let yBVal: number;
    if (rule.interpolation === "nearest_exact") {
      const distLeft = Math.abs(pt.x - left.x);
      const distRight = Math.abs(right.x - pt.x);
      const tol = Math.max(1e-12 * Math.max(1, Math.abs(pt.x)), medStepB * 0.25);
      if (Math.min(distLeft, distRight) > tol) {
        skippedGapCount += 1;
        continue;
      }
      yBVal = distLeft <= distRight ? left.y : right.y;
    } else {
      const t = span > 0 ? (pt.x - left.x) / span : 0;
      yBVal = left.y + t * (right.y - left.y);
    }

    xOut.push(pt.x);
    yAOut.push(pt.y);
    yBOut.push(yBVal);
    deltaOut.push(pt.y - yBVal);
  }

  if (xOut.length === 0) {
    return {
      ok: false,
      reason: "No aligned samples survived the overlap and gap policy.",
    };
  }

  let sumSq = 0;
  let maxAbs = 0;
  let relSum = 0;
  let relCount = 0;
  for (let i = 0; i < deltaOut.length; i += 1) {
    const absErr = Math.abs(deltaOut[i]!);
    sumSq += absErr * absErr;
    if (absErr > maxAbs) maxAbs = absErr;
    const denom = Math.max(Math.abs(yAOut[i]!), Math.abs(yBOut[i]!));
    if (denom > 1e-30) {
      relSum += absErr / denom;
      relCount += 1;
    }
  }

  return {
    ok: true,
    seriesAId: entryA.entryId,
    seriesBId: entryB.entryId,
    xUnitSi: curveA.xUnitSi,
    yUnitSi: curveA.yUnitSi,
    overlapMinSi: overlapMin,
    overlapMaxSi: overlapMax,
    sampleCount: xOut.length,
    skippedGapCount,
    xSi: xOut,
    yASi: yAOut,
    yBSi: yBOut,
    deltaYSi: deltaOut,
    rmseSi: Math.sqrt(sumSq / deltaOut.length),
    maxAbsErrorSi: maxAbs,
    meanRelativeError: relCount > 0 ? relSum / relCount : 0,
  };
}

// ============================================================================
// 5. LINK / COPY / PIN LIFECYCLE & RECOVERY (SPEC 36 §6 & MASTERPLAN 1E)
// ============================================================================

export function createLinkedReferenceBinding(params: {
  readonly referenceId: string;
  readonly modelInstance: AnalyticalModelInstance;
  readonly quantityKind: AnalyticalQuantityKind;
  readonly evaluatedDatasetId?: string | null;
  readonly colorToken?: string;
}): AnalyticalReferenceBinding {
  return {
    referenceId: params.referenceId,
    label: params.modelInstance.label,
    bindingMode: "link",
    quantityKind: params.quantityKind,
    targetModelInstanceId: params.modelInstance.modelInstanceId,
    presentation: {
      visible: true,
      lineStyle: "dashed",
      ...(params.colorToken ? { colorToken: params.colorToken } : {}),
    },
    status: params.modelInstance.status === "ready" ? "ready" : "draft",
    staleReason: null,
    applicabilityStatus:
      params.modelInstance.provenance?.applicabilityStatus ?? "unknown",
    applicabilityReasons:
      params.modelInstance.provenance?.applicabilityReasons ?? [],
    evaluatedDatasetId: params.evaluatedDatasetId ?? params.modelInstance.resultDatasetId,
    evaluatedRevision: params.modelInstance.computeRevision,
    lastError: null,
  };
}

export function createCopiedReferenceBinding(params: {
  readonly referenceId: string;
  readonly modelInstance: AnalyticalModelInstance;
  readonly quantityKind: AnalyticalQuantityKind;
  readonly label?: string;
  readonly colorToken?: string;
}): AnalyticalReferenceBinding {
  const copiedConfig: AnalyticalModelCopiedConfig = {
    modelId: params.modelInstance.modelId,
    modelVersion: params.modelInstance.modelVersion,
    formulationId: params.modelInstance.formulationId,
    enabledEffects: [...params.modelInstance.enabledEffects],
    parametersSi: { ...params.modelInstance.draftParams },
    label: params.label ?? `${params.modelInstance.label} (Copy)`,
  };
  return {
    referenceId: params.referenceId,
    label: copiedConfig.label ?? params.modelInstance.label,
    bindingMode: "copy",
    quantityKind: params.quantityKind,
    copiedConfig,
    presentation: {
      visible: true,
      lineStyle: "dotted",
      ...(params.colorToken ? { colorToken: params.colorToken } : {}),
    },
    status: "ready",
    staleReason: null,
    applicabilityStatus:
      params.modelInstance.provenance?.applicabilityStatus ?? "unknown",
    applicabilityReasons:
      params.modelInstance.provenance?.applicabilityReasons ?? [],
    evaluatedDatasetId: null,
    evaluatedRevision: 1,
    lastError: null,
  };
}

export function createPinnedReferenceBinding(params: {
  readonly referenceId: string;
  readonly label: string;
  readonly evaluateResult: EvaluateResultDto;
  readonly artifactPath?: string;
  readonly artifactSha256?: string;
  readonly pinnedAtIso?: string;
  readonly colorToken?: string;
}): { readonly binding: AnalyticalReferenceBinding | null; readonly error: string | null } {
  const payload = params.evaluateResult.payload;
  const hasMaterializedValues =
    (payload.kind === "scalar" && Number.isFinite(payload.value_si)) ||
    (payload.kind === "curve1_d" &&
      payload.branches.some((b) => b.x_si.length > 0 && b.y_si.length > 0)) ||
    (payload.kind === "surface2_d" &&
      payload.grids.some((g) => g.z_si.length > 0));

  if (!hasMaterializedValues) {
    return {
      binding: null,
      error: "Cannot pin reference: evaluated result has no materialized finite values.",
    };
  }

  const provenance = toScientificModelProvenance(
    params.evaluateResult.provenance,
    params.pinnedAtIso,
  );

  const branchId =
    payload.kind === "scalar"
      ? payload.branch_id
      : payload.kind === "curve1_d"
        ? payload.branches[0]?.branch_id
        : payload.grids[0]?.branch_id;
  const modeId =
    payload.kind === "scalar"
      ? (payload.mode_id ?? undefined)
      : payload.kind === "curve1_d"
        ? (payload.branches[0]?.mode_id ?? undefined)
        : (payload.grids[0]?.mode_id ?? undefined);
  const sampleIds =
    payload.kind === "curve1_d"
      ? payload.branches[0]?.sample_ids
      : undefined;

  const pinnedSnapshot: AnalyticalReferencePinnedSnapshot = {
    provenance,
    quantityKind: params.evaluateResult.quantity,
    evaluatedData: JSON.parse(JSON.stringify(payload)) as Readonly<Record<string, unknown>>,
    ...(branchId ? { branchId } : {}),
    ...(modeId ? { modeId } : {}),
    ...(payload.kind === "scalar" && payload.sample_id ? { sampleId: payload.sample_id } : {}),
    ...(sampleIds?.length ? { sampleIds: [...sampleIds] } : {}),
    ...(params.artifactPath ? { artifactPath: params.artifactPath } : {}),
    ...(params.artifactSha256 ? { artifactSha256: params.artifactSha256 } : {}),
    pinnedAtIso: params.pinnedAtIso ?? new Date().toISOString(),
  };

  return {
    binding: {
      referenceId: params.referenceId,
      label: `${params.label} (Pinned)`,
      bindingMode: "pin",
      quantityKind: params.evaluateResult.quantity,
      ...(branchId ? { branchId } : {}),
      ...(modeId ? { modeId } : {}),
      pinnedSnapshot,
      presentation: {
        visible: true,
        lineStyle: "solid",
        ...(params.colorToken ? { colorToken: params.colorToken } : {}),
      },
      status: "ready",
      staleReason: null,
      applicabilityStatus: provenance.applicabilityStatus,
      applicabilityReasons: provenance.applicabilityReasons ?? [],
      evaluatedDatasetId: null,
      evaluatedRevision: 1,
      lastError: null,
    },
    error: null,
  };
}

/**
 * Propagates an edit on `editedModelInstanceId` across Comparison entries:
 * - ONLY `bindingMode === "link"` entries pointing to that model become `stale`.
 * - `copy`, `pin`, and non-model simulation/FFT series remain completely untouched!
 */
export function propagateAnalyticalModelEditToComparison(
  entries: readonly ComparisonSeriesEntry[],
  editedModelInstanceId: string,
  modelLabel: string,
): readonly ComparisonSeriesEntry[] {
  return entries.map((entry) => {
    if (
      entry.sourceKind === "analytical_model" &&
      entry.bindingMode === "link" &&
      entry.targetModelInstanceId === editedModelInstanceId
    ) {
      return {
        ...entry,
        status: "stale",
        staleReason: `Linked model "${modelLabel}" parameters changed since last evaluation.`,
      };
    }
    return entry;
  });
}

/**
 * Re-evaluates availability of Comparison entries on reopen / after `DerivedPayloadCache`
 * eviction / without `My Models` access / with missing external files.
 * - `pin` survives cache eviction AND missing `My Models`!
 * - `copy` survives missing `My Models` (self-contained `copiedConfig`).
 * - `link` resolves against project `analyticalModels` (independent of `My Models`).
 * - `instance_output` evicted from `DerivedPayloadCache` with no persisted artifact
 *   becomes `cache_evicted_unavailable` (NEVER silently recomputes!).
 * - `imported_table` with missing external file becomes `external_file_missing` unless
 *   its values were embedded/materialized.
 */
export function resolveComparisonEntriesAvailability(
  entries: readonly ComparisonSeriesEntry[],
  context: {
    readonly payloadCache?: DerivedPayloadCache | null;
    readonly projectModels?: readonly AnalyticalModelInstance[];
    readonly existingExternalFiles?: ReadonlySet<string>;
    readonly myModelsAvailable?: boolean;
  },
): readonly ComparisonSeriesEntry[] {
  const projectModelIds = new Set(
    (context.projectModels ?? []).map((m) => m.modelInstanceId),
  );

  return entries.map((entry) => {
    if (entry.sourceKind === "analytical_model") {
      if (entry.bindingMode === "pin") {
        // Pinned snapshots contain embedded values & provenance — survive cache eviction AND missing My Models!
        if (entry.pinnedSnapshot?.evaluatedData) {
          return {
            ...entry,
            availability: { state: "ready" },
          };
        }
        return {
          ...entry,
          status: "unavailable",
          availability: {
            state: "cache_evicted_unavailable",
            reason: "Pinned snapshot lacks embedded values or durable artifact.",
          },
        };
      }
      if (entry.bindingMode === "copy") {
        // Independent copy is self-contained inside project — never depends on My Models!
        return entry.copiedConfig
          ? { ...entry, availability: { state: "ready" } }
          : {
              ...entry,
              status: "unavailable",
              availability: {
                state: "model_missing",
                reason: "Copied analytical model configuration is missing.",
              },
            };
      }
      if (entry.bindingMode === "link") {
        if (
          entry.targetModelInstanceId &&
          context.projectModels &&
          !projectModelIds.has(entry.targetModelInstanceId)
        ) {
          return {
            ...entry,
            status: "unavailable",
            availability: {
              state: "model_missing",
              reason: `Linked model "${entry.targetModelInstanceId}" was removed from this project.`,
            },
          };
        }
        return entry;
      }
    }

    if (entry.sourceKind === "instance_output" && entry.payloadLeaseId && context.payloadCache) {
      const inCache = context.payloadCache.has(entry.payloadLeaseId);
      if (!inCache && !entry.persistedArtifactPath) {
        return {
          ...entry,
          status: "unavailable",
          payload: null,
          availability: {
            state: "cache_evicted_unavailable",
            reason: `Derived payload "${entry.payloadLeaseId}" was evicted from DerivedPayloadCache with no persisted artifact. Re-run the producer instance explicitly.`,
          },
        };
      }
    }

    if (
      entry.sourceKind === "imported_table" &&
      entry.externalFilePath &&
      context.existingExternalFiles &&
      !context.existingExternalFiles.has(entry.externalFilePath)
    ) {
      return {
        ...entry,
        status: "unavailable",
        payload: null,
        availability: {
          state: "external_file_missing",
          reason: `External reference file "${entry.externalFilePath}" could not be found. Re-link or re-import the file.`,
        },
      };
    }

    return entry;
  });
}

// ============================================================================
// 6. SCHEMA-VALIDATED CSV / JSON IMPORT FOR COMPARISON
// ============================================================================

export interface ComparisonImportMapping {
  readonly label: string;
  readonly fileName: string;
  readonly externalFilePath?: string | null;
  readonly format: "csv" | "json";
  readonly xColumn: string;
  readonly yColumn: string;
  readonly xAxis: ComparisonPhysicalAxis;
  readonly yAxis: ComparisonPhysicalAxis;
  readonly xLabel: string;
  readonly xUnitSi: string;
  readonly xUnitToSiFactor: number;
  readonly yLabel: string;
  readonly yUnitSi: string;
  readonly yUnitToSiFactor: number;
  readonly normalization: ComparisonNormalizationKind;
  readonly quantityKind?: ComparisonCurve1DPayload["quantityKind"];
}

export function importComparisonTableSeries(
  rawText: string,
  mapping: ComparisonImportMapping,
  entryId: string,
): { readonly entry: ComparisonSeriesEntry | null; readonly errors: readonly string[] } {
  const parsed = parseTabularDataForFit(rawText, mapping.format);
  const errors = [...parsed.errors];
  const xCol = parsed.columns.find((c) => c.name === mapping.xColumn);
  const yCol = parsed.columns.find((c) => c.name === mapping.yColumn);

  if (!xCol) errors.push(`Column "${mapping.xColumn}" not found in ${mapping.fileName}.`);
  if (!yCol) errors.push(`Column "${mapping.yColumn}" not found in ${mapping.fileName}.`);
  if (!mapping.xUnitSi.trim() || !mapping.yUnitSi.trim()) {
    errors.push("Explicit SI units are required for both X and Y columns.");
  }
  if (!Number.isFinite(mapping.xUnitToSiFactor) || mapping.xUnitToSiFactor <= 0) {
    errors.push("X unit conversion factor must be positive and finite.");
  }
  if (!Number.isFinite(mapping.yUnitToSiFactor) || mapping.yUnitToSiFactor <= 0) {
    errors.push("Y unit conversion factor must be positive and finite.");
  }

  if (errors.length > 0 || !xCol || !yCol) {
    return { entry: null, errors };
  }

  const xSi: number[] = [];
  const ySi: number[] = [];
  const sampleIds: string[] = [];
  const n = Math.min(xCol.values.length, yCol.values.length);
  for (let i = 0; i < n; i += 1) {
    const xv = xCol.values[i]! * mapping.xUnitToSiFactor;
    const yv = yCol.values[i]! * mapping.yUnitToSiFactor;
    if (!Number.isFinite(xv) || !Number.isFinite(yv)) continue;
    xSi.push(xv);
    ySi.push(yv);
    sampleIds.push(parsed.sampleIds[i] ?? `${entryId}:s${i}`);
  }

  if (xSi.length < 2) {
    return {
      entry: null,
      errors: ["Imported reference must contain at least 2 finite (x, y) data points."],
    };
  }

  const xExtrema = minMaxFinite(xSi);
  if (!xExtrema) {
    return { entry: null, errors: ["Imported X axis has no finite values."] };
  }

  return {
    entry: {
      entryId,
      label: mapping.label || mapping.fileName,
      sourceKind: "imported_table",
      provenanceLabel: `Imported ${mapping.format.toUpperCase()} · ${mapping.fileName} (${mapping.normalization})`,
      externalFilePath: mapping.externalFilePath ?? null,
      status: "ready",
      staleReason: null,
      availability: { state: "ready" },
      presentation: { visible: true, lineStyle: "solid" },
      payload: {
        kind: "curve_1d",
        xAxis: mapping.xAxis,
        yAxis: mapping.yAxis,
        xLabel: mapping.xLabel,
        xUnitSi: mapping.xUnitSi,
        yLabel: mapping.yLabel,
        yUnitSi: mapping.yUnitSi,
        quantityKind: mapping.quantityKind ?? "custom",
        normalization: mapping.normalization,
        sampleIds,
        xSi,
        ySi,
      },
    },
    errors: [],
  };
}

export function buildComparisonPayloadFromTrajectoryResult(
  result: TrajectoryPostprocessResultWithTarget,
): ComparisonCurve1DPayload | null {
  if (!Array.isArray(result.frequencies_hz) || result.frequencies_hz.length === 0) {
    return null;
  }
  const yValues =
    Array.isArray(result.psd) && result.psd.length === result.frequencies_hz.length
      ? result.psd
      : Array.isArray(result.amplitude_spectrum) &&
          result.amplitude_spectrum.length === result.frequencies_hz.length
        ? result.amplitude_spectrum
        : null;
  if (!yValues) return null;
  return {
    kind: "curve_1d",
    xAxis: "frequency_hz",
    yAxis: "custom",
    xLabel: "Frequency f",
    xUnitSi: "Hz",
    yLabel: "PSD",
    yUnitSi: result.psd_unit || "1/Hz",
    quantityKind: "fft_psd",
    normalization: "psd_one_sided",
    sampleIds: result.frequencies_hz.map((_, idx) => `${result.cache_key}:b${idx}`),
    xSi: [...result.frequencies_hz],
    ySi: [...yValues],
  };
}

export function buildComparisonPayloadFromPinnedSnapshot(
  snapshot: AnalyticalReferencePinnedSnapshot,
): ComparisonSeriesPayload | null {
  const raw = snapshot.evaluatedData as EvaluatedQuantityPayloadDto | undefined;
  if (!raw || typeof raw !== "object") return null;
  if (raw.kind === "scalar" && typeof raw.value_si === "number") {
    return {
      kind: "scalar_marker",
      axis: inferAxisFromUnitSi(raw.unit_si),
      label: raw.label ?? snapshot.quantityKind,
      unitSi: raw.unit_si ?? "Hz",
      valueSi: raw.value_si,
      quantityKind: snapshot.quantityKind,
      branchId: raw.branch_id ?? snapshot.branchId,
      sampleId: raw.sample_id ?? snapshot.sampleId,
      suppliesAmplitude: false,
    };
  }
  if (raw.kind === "curve1_d" && Array.isArray(raw.branches) && raw.branches.length > 0) {
    const branch =
      (snapshot.branchId
        ? raw.branches.find((b) => b.branch_id === snapshot.branchId)
        : null) ?? raw.branches[0]!;
    return {
      kind: "curve_1d",
      xAxis: inferAxisFromUnitSi(raw.x_unit_si),
      yAxis: inferAxisFromUnitSi(raw.y_unit_si),
      xLabel: raw.x_label ?? "X",
      xUnitSi: raw.x_unit_si ?? "1",
      yLabel: raw.y_label ?? "Y",
      yUnitSi: raw.y_unit_si ?? "1",
      quantityKind: snapshot.quantityKind,
      normalization: "absolute_si",
      branchId: branch.branch_id,
      ...(branch.mode_id ? { modeId: branch.mode_id } : {}),
      sampleIds:
        branch.sample_ids && branch.sample_ids.length === branch.x_si.length
          ? [...branch.sample_ids]
          : branch.x_si.map((_value: number, idx: number) => `${branch.branch_id}:s${idx}`),
      xSi: [...branch.x_si],
      ySi: [...branch.y_si],
    };
  }
  return null;
}

function isEvaluateResultDto(value: unknown): value is EvaluateResultDto {
  if (!value || typeof value !== "object") return false;
  const rec = value as Record<string, unknown>;
  return (
    typeof rec.quantity === "string" &&
    rec.payload != null &&
    typeof rec.payload === "object" &&
    rec.provenance != null
  );
}

function isTrajectoryResult(value: unknown): value is TrajectoryPostprocessResultWithTarget {
  if (!value || typeof value !== "object") return false;
  const rec = value as Record<string, unknown>;
  return Array.isArray(rec.frequencies_hz) && Array.isArray(rec.psd);
}

/**
 * Projects a live `AnalysisInstance` (`analysis.comparison`) from `AnalyzeWorkspaceStore`
 * and `DerivedDatasetRegistry` into typed `ComparisonSeriesEntry[]` — binding FFT/producer
 * outputs, linked/copied/pinned analytical models, stale states, and imported references.
 */
export function buildComparisonEntriesFromWorkspaceInstance(
  instance: AnalysisInstance,
  state: AnalyzeWorkspaceState,
  derivedRegistry: DerivedDatasetRegistry,
): readonly ComparisonSeriesEntry[] {
  const entries: ComparisonSeriesEntry[] = [];
  const hiddenIds = new Set<string>(
    Array.isArray(instance.draftParams.hiddenEntryIds)
      ? (instance.draftParams.hiddenEntryIds as unknown[]).filter(
          (id): id is string => typeof id === "string",
        )
      : [],
  );

  // 1. Explicit `inputBindings` (`instance_output`, `analytical_model`, `imported_reference`)
  for (let idx = 0; idx < instance.inputBindings.length; idx += 1) {
    const binding = instance.inputBindings[idx]!;
    if (binding.kind === "instance_output") {
      const producer = state.instances.find((i) => i.instanceId === binding.instanceId);
      const entryId = `binding:inst:${binding.instanceId}:${binding.outputId}`;
      const producerLabel = binding.label ?? producer?.label ?? binding.instanceId;
      const datasetId =
        producer?.resultDatasetId ??
        derivedRegistry.listForProducer(binding.instanceId).at(-1)?.id ??
        null;
      const dataset = datasetId ? derivedRegistry.get(datasetId) : null;
      const rawPayload = datasetId ? derivedRegistry.getPayloadForDataset(datasetId) : undefined;

      let payload: ComparisonSeriesPayload | null = null;
      let isSynthetic = Boolean(dataset?.isSynthetic);
      if (isTrajectoryResult(rawPayload)) {
        payload = buildComparisonPayloadFromTrajectoryResult(rawPayload);
        isSynthetic = isSynthetic || Boolean(rawPayload.synthetic_fallback);
      } else if (isEvaluateResultDto(rawPayload)) {
        payload = buildComparisonPayloadFromEvaluateResult(rawPayload, binding.branchId);
      }

      const availability =
        payload !== null
          ? ({ state: "ready" } as const)
          : !producer || producer.resultRevision === 0
            ? ({
                state: "uncomputed_draft",
                reason: `Producer "${producerLabel}" has not been computed yet.`,
              } as const)
            : ({
                state: "cache_evicted_unavailable",
                reason: `Derived output for "${producerLabel}" is not resident in cache. Re-run "${producerLabel}" explicitly.`,
              } as const);

      const status =
        availability.state !== "ready"
          ? "unavailable"
          : producer?.status === "stale"
            ? "stale"
            : "ready";

      entries.push({
        entryId,
        label: producerLabel,
        sourceKind: "instance_output",
        provenanceLabel: `${producer?.moduleId ?? "analysis"} · rev ${producer?.resultRevision ?? binding.outputRevision}`,
        instanceId: binding.instanceId,
        outputId: binding.outputId,
        outputRevision: String(producer?.resultRevision ?? binding.outputRevision),
        payloadLeaseId: dataset?.payloadLeaseId,
        persistedArtifactPath: dataset?.persistedArtifactPath ?? null,
        status,
        staleReason:
          producer?.status === "stale"
            ? (producer.staleReason ?? `Producer "${producerLabel}" changed since last Compute.`)
            : null,
        availability,
        isSynthetic,
        presentation: {
          visible: !hiddenIds.has(entryId),
          lineStyle: "solid",
        },
        payload,
      });
    } else if (binding.kind === "analytical_model") {
      const model = state.analyticalModels.find(
        (m) => m.modelInstanceId === binding.modelInstanceId,
      );
      const entryId = `binding:model:${binding.modelInstanceId}`;
      const rawEval = model?.resultDatasetId
        ? derivedRegistry.getPayloadForDataset<EvaluateResultDto>(model.resultDatasetId)
        : undefined;
      const payload =
        rawEval && isEvaluateResultDto(rawEval)
          ? buildComparisonPayloadFromEvaluateResult(rawEval, binding.branchId)
          : null;
      const availability = !model
        ? ({
            state: "model_missing",
            reason: `Analytical model "${binding.modelInstanceId}" is not present in this project.`,
          } as const)
        : payload
          ? ({ state: "ready" } as const)
          : ({
              state: "uncomputed_draft",
              reason: `Evaluate "${model.label}" explicitly before comparing.`,
            } as const);

      entries.push({
        entryId,
        label: binding.label ?? model?.label ?? binding.modelInstanceId,
        sourceKind: "analytical_model",
        bindingMode: "link",
        targetModelInstanceId: binding.modelInstanceId,
        provenanceLabel: `${model?.modelId ?? "analytical-model"} · rev ${model?.computeRevision ?? binding.modelRevision}`,
        status:
          availability.state !== "ready"
            ? "unavailable"
            : model?.status === "stale"
              ? "stale"
              : "ready",
        staleReason: model?.staleReason ?? null,
        availability,
        applicabilityStatus: model?.provenance?.applicabilityStatus,
        applicabilityReasons: model?.provenance?.applicabilityReasons,
        presentation: {
          visible: !hiddenIds.has(entryId),
          lineStyle: "dashed",
        },
        payload,
      });
    }
  }

  // 2. Attached `analyticalRefs` (`Link` / `Copy` / `Pin`)
  for (const ref of instance.analyticalRefs) {
    const entryId = `ref:${ref.referenceId}`;
    let payload: ComparisonSeriesPayload | null = null;
    let availability: ComparisonSeriesAvailability = { state: "ready" };
    let status: ComparisonSeriesEntry["status"] =
      ref.status === "stale" ? "stale" : ref.status === "ready" ? "ready" : "draft";
    let staleReason = ref.staleReason ?? null;

    if (ref.bindingMode === "pin") {
      payload = ref.pinnedSnapshot
        ? buildComparisonPayloadFromPinnedSnapshot(ref.pinnedSnapshot)
        : null;
      if (!payload) {
        availability = {
          state: "cache_evicted_unavailable",
          reason: `Pinned snapshot "${ref.label}" lacks materialized values.`,
        };
        status = "unavailable";
      } else {
        status = "ready";
        staleReason = null;
      }
    } else if (ref.bindingMode === "link") {
      const model = ref.targetModelInstanceId
        ? state.analyticalModels.find(
            (m) => m.modelInstanceId === ref.targetModelInstanceId,
          )
        : null;
      if (!model) {
        availability = {
          state: "model_missing",
          reason: `Linked model "${ref.label}" was removed from this project.`,
        };
        status = "unavailable";
      } else {
        const evalPayload = model.resultDatasetId
          ? derivedRegistry.getPayloadForDataset<EvaluateResultDto>(model.resultDatasetId)
          : ref.evaluatedDatasetId
            ? derivedRegistry.getPayloadForDataset<EvaluateResultDto>(ref.evaluatedDatasetId)
            : undefined;
        payload =
          evalPayload && isEvaluateResultDto(evalPayload)
            ? buildComparisonPayloadFromEvaluateResult(evalPayload, ref.branchId)
            : null;
        if (!payload) {
          availability = {
            state: "uncomputed_draft",
            reason: `Evaluate linked model "${model.label}" explicitly to populate values.`,
          };
          status = "unavailable";
        } else if (ref.status === "stale" || model.status === "stale") {
          status = "stale";
          staleReason =
            ref.staleReason ??
            model.staleReason ??
            `Linked model "${model.label}" parameters changed since last evaluation.`;
        } else {
          status = "ready";
        }
      }
    } else if (ref.bindingMode === "copy") {
      const evalPayload = ref.evaluatedDatasetId
        ? derivedRegistry.getPayloadForDataset<EvaluateResultDto>(ref.evaluatedDatasetId)
        : undefined;
      payload =
        evalPayload && isEvaluateResultDto(evalPayload)
          ? buildComparisonPayloadFromEvaluateResult(evalPayload, ref.branchId)
          : null;
      if (!payload) {
        availability = {
          state: "uncomputed_draft",
          reason: `Independent copy "${ref.label}" has not been evaluated yet.`,
        };
        status = "unavailable";
      }
    }

    entries.push({
      entryId,
      label: ref.label,
      sourceKind: "analytical_model",
      bindingMode: ref.bindingMode,
      targetModelInstanceId: ref.targetModelInstanceId,
      copiedConfig: ref.copiedConfig,
      pinnedSnapshot: ref.pinnedSnapshot,
      provenanceLabel: `${ref.bindingMode.toUpperCase()} · ${ref.quantityKind}`,
      status,
      staleReason,
      availability,
      applicabilityStatus: ref.applicabilityStatus,
      applicabilityReasons: ref.applicabilityReasons,
      presentation: { ...ref.presentation },
      payload,
    });
  }

  // 3. Persisted imported CSV/JSON reference entries stored in `draftParams`
  const importedEntries = Array.isArray(instance.draftParams.importedComparisonEntries)
    ? (instance.draftParams.importedComparisonEntries as readonly ComparisonSeriesEntry[])
    : [];
  for (const imp of importedEntries) {
    entries.push({
      ...imp,
      presentation: {
        ...imp.presentation,
        visible: !hiddenIds.has(imp.entryId),
      },
    });
  }

  return entries;
}

export function generateComparisonPythonScript(
  entries: readonly ComparisonSeriesEntry[],
  alignmentRule: ComparisonAlignmentRule,
  manifestMap?: ReadonlyMap<string, AnalyticalModelManifestDto>,
): string {
  const header = [
    "import numpy as np",
    "import fullmag as fm",
    "",
    "# Fullmag Analyze Studio — Quantitative Comparison Script",
    `# Alignment rule: ${alignmentRule.mode} · interpolation=${alignmentRule.interpolation} · gap_policy=${alignmentRule.gapPolicy}`,
    "",
    "series = []",
  ];
  for (const entry of entries) {
    if (entry.isSynthetic || entry.syntheticFallback) continue;
    const manifestTitle =
      entry.copiedConfig?.modelId && manifestMap?.get(entry.copiedConfig.modelId)?.title;
    header.push(
      `# Series: ${entry.label} (${entry.sourceKind}${entry.bindingMode ? ` · ${entry.bindingMode}` : ""}${manifestTitle ? ` · ${manifestTitle}` : ""})`,
    );
    header.push(`# Provenance: ${entry.provenanceLabel}`);
  }
  return header.join("\n");
}
