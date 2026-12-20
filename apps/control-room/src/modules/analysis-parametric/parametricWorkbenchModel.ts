import type {
  ActiveResultFieldRef,
  AnalysisContextState,
  DerivedDatasetRegistry,
} from "@/kernel/analysis";
import type {
  ParametricCubeManifestResource,
  ParametricModeFieldKind,
  ParametricModeFieldView,
} from "@/kernel/api/apiTypes";
import type { ParametricModeFieldConflict } from "@/kernel/resources/studyRuntimeResources";
import { minMaxFinite } from "@/shared/charts/ScientificEChart";
import {
  getEdgeOverlapAxis0,
  getEdgeOverlapK,
  type DecodedParametricAxis,
  type DecodedParametricCube,
  type Fmpc01RetentionPolicyMeta,
  type Fmpc01SwitchingBoundaryMeta,
} from "@/shared/codecs/parametricCubeCodec";

export const MU_0_T_M_PER_A = 4 * Math.PI * 1e-7;
const UNICODE_MINUS = "\u2212";
const THIN_SPACE = "\u2009";

export type ParametricXAxisChoice =
  | { readonly kind: "sweep_axis"; readonly axisIndex: number }
  | { readonly kind: "k_axis" };

export type ParametricColorEncoding =
  | "branch_id"
  | "raw_mode_index"
  | "eta_fmr"
  | "bls_intensity"
  | "ipr"
  | "overlap_confidence";

export type Parametric2DMetric = "freq_ghz" | "eta_fmr" | "bls_intensity" | "ipr";

export type ParametricHysteresisObservable = "mx" | "my" | "mz" | "e_total_j";

export interface ParametricPointSelection {
  readonly caseIndex: number;
  readonly kIndex: number;
  readonly modeIndex: number;
  readonly branchId: number;
  readonly freqHz: number;
  readonly fieldRetained: boolean;
}

export type ParametricFieldSyncStatus =
  | "idle"
  | "loading"
  | "ready"
  | "omitted_by_retention"
  | "stale_mesh"
  | "error";

export interface ParametricFieldSyncState {
  readonly status: ParametricFieldSyncStatus;
  readonly selection: ParametricPointSelection | null;
  readonly noticeMessage: string | null;
  readonly retentionPolicySummary: string | null;
  readonly canFallbackEquilibriumM: boolean;
  readonly activeFieldKind?: ParametricModeFieldKind | null;
}

export type ModeFieldSyncInputOutcome =
  | { readonly status: "idle" }
  | { readonly status: "loading" }
  | { readonly status: "ready"; readonly fieldKind?: ParametricModeFieldKind }
  | { readonly status: "conflict"; readonly conflict: ParametricModeFieldConflict }
  | { readonly status: "error"; readonly error: Error | null };

export interface ResolvedPointFieldSyncOutcome extends ParametricFieldSyncState {
  /**
   * Review Focus #3 invariant: when `true`, the caller MUST keep the existing
   * live `ActiveResultFieldRef` intact in `analysisContextStore` and MUST NEVER
   * call `setActiveResultFieldRef(null)`.
   */
  readonly preserveExistingViewportField: boolean;
  readonly blockStaleMeshRender: boolean;
  readonly showMaterializeSingleModeCue: boolean;
  readonly staleMeshDetails: {
    readonly expectedTopologyFingerprint: string;
    readonly activeViewportTopologyFingerprint: string;
  } | null;
}

export interface ParametricBranchSamplePoint {
  readonly samplePosition: number;
  readonly xDisplay: number;
  readonly xSi: number;
  readonly xLabel: string;
  readonly freqGHz: number;
  readonly freqHz: number;
  readonly caseIndex: number;
  readonly kIndex: number;
  readonly modeIndex: number;
  readonly branchId: number;
  readonly fieldRetained: boolean;
  readonly etaFmr: number | null;
  readonly blsIntensity: number | null;
  readonly ipr: number | null;
  readonly overlapConfidence: number | null;
  readonly linewidthGHz: number | null;
  readonly encodingValue: number | null;
}

export interface ParametricBranchSeries {
  readonly seriesId: string;
  readonly label: string;
  readonly branchId: number;
  readonly isTracked: boolean;
  readonly segments: readonly (readonly ParametricBranchSamplePoint[])[];
  readonly points: readonly (ParametricBranchSamplePoint | null)[];
  readonly finitePointCount: number;
}

export interface SwitchingBoundaryChartMarker {
  readonly axisIndex: number;
  readonly fromSamplePos: number;
  readonly toSamplePos: number;
  readonly fromCaseIndex: number;
  readonly toCaseIndex: number;
  readonly xFromDisplay: number;
  readonly xToDisplay: number;
  readonly xMidDisplay: number;
  readonly maxDeltaM: number;
  readonly antiparallelTriggered: boolean;
  readonly label: string;
}

export interface PlaquetteHolonomyChartBadge {
  readonly axis0Index: number;
  readonly kIndex: number;
  readonly kind: string;
  readonly detail: string;
  readonly xDisplay: number | null;
  readonly label: string;
}

export interface Extract1DBranchSeriesOptions {
  readonly xAxis: ParametricXAxisChoice;
  readonly fixedCaseIndex: number;
  readonly fixedKIndex: number;
  readonly colorEncoding: ParametricColorEncoding;
  readonly useTrackedBranches: boolean;
  readonly displayUnitOverride?: string;
}

export interface Extracted1DParametricSeries {
  readonly xAxis: ParametricXAxisChoice;
  readonly xAxisName: string;
  readonly xAxisSiUnit: string;
  readonly xAxisDisplayUnit: string;
  readonly isMonotonicAscending: boolean;
  readonly isStrictDescending: boolean;
  readonly isDescendingOrNonMonotonic: boolean;
  readonly xCoordsDisplay: readonly number[];
  readonly xCoordsSi: readonly number[];
  readonly xLabels: readonly string[];
  readonly caseIndices: readonly number[];
  readonly kIndices: readonly number[];
  readonly series: readonly ParametricBranchSeries[];
  readonly switchingBoundaryMarkers: readonly SwitchingBoundaryChartMarker[];
  readonly holonomyBadges: readonly PlaquetteHolonomyChartBadge[];
  readonly freqRangeGHz: { readonly min: number; readonly max: number } | null;
  readonly encodingRange: { readonly min: number; readonly max: number } | null;
}

export interface Extract2DParametricMapOptions {
  readonly modeOrBranchIndex: number;
  readonly useTrackedBranches: boolean;
  readonly metric: Parametric2DMetric;
  readonly fixedCaseIndex?: number;
}

export interface Parametric2DMapCell {
  readonly xIdx: number;
  readonly yIdx: number;
  readonly caseIndex: number;
  readonly kIndex: number;
  readonly modeIndex: number;
  readonly branchId: number;
  readonly value: number | null;
  readonly freqHz: number;
  readonly fieldRetained: boolean;
}

export interface Extracted2DParametricMap {
  readonly xAxisName: string;
  readonly xAxisDisplayUnit: string;
  readonly xCoordsDisplay: readonly number[];
  readonly xLabels: readonly string[];
  readonly caseIndices: readonly number[];
  readonly yAxisName: string;
  readonly yAxisDisplayUnit: string;
  readonly yCoordsDisplay: readonly number[];
  readonly yLabels: readonly string[];
  readonly kIndices: readonly number[];
  readonly metric: Parametric2DMetric;
  readonly metricLabel: string;
  readonly metricUnit: string;
  readonly cells: readonly Parametric2DMapCell[];
  readonly valueRange: { readonly min: number; readonly max: number } | null;
  readonly switchingBoundaryMarkers: readonly SwitchingBoundaryChartMarker[];
  readonly holonomyMarkers: readonly PlaquetteHolonomyChartBadge[];
}

export interface ExtractCoupledHysteresisStripOptions {
  readonly observable: ParametricHysteresisObservable;
  readonly axisIndex?: number;
  readonly fixedInnerSlice?: number;
}

export interface ExtractedCoupledHysteresisStrip {
  readonly observable: ParametricHysteresisObservable;
  readonly label: string;
  readonly unit: string;
  readonly xAxisName: string;
  readonly xAxisDisplayUnit: string;
  readonly xCoordsDisplay: readonly number[];
  readonly xLabels: readonly string[];
  readonly caseIndices: readonly number[];
  readonly isStrictDescending: boolean;
  readonly isDescendingOrNonMonotonic: boolean;
  readonly values: readonly (number | null)[];
  readonly valueRange: { readonly min: number; readonly max: number } | null;
  readonly switchingBoundaryMarkers: readonly SwitchingBoundaryChartMarker[];
}

export interface BranchStepResult {
  readonly selection: ParametricPointSelection;
  readonly moved: boolean;
  readonly blockedBy: "switching_boundary" | "axis_bound" | "missing_sample" | null;
  readonly boundary: Fmpc01SwitchingBoundaryMeta | null;
}

export interface AxisGridLayout {
  readonly isCartesianProduct: boolean;
  readonly lengths: readonly number[];
  readonly strides: readonly number[];
}

export function canonicalizeTopologyFingerprint(
  fingerprint: string | null | undefined,
): string | null {
  if (!fingerprint) return null;
  const trimmed = fingerprint.trim().toLowerCase();
  if (!trimmed) return null;
  return trimmed.startsWith("sha256:") ? trimmed.slice("sha256:".length) : trimmed;
}

export function resolveAxisLabelPrecision(
  coords: readonly number[],
  minDigits = 1,
  maxDigits = 4,
): number {
  let minDelta = Number.POSITIVE_INFINITY;
  for (let i = 1; i < coords.length; i += 1) {
    const prev = coords[i - 1]!;
    const curr = coords[i]!;
    if (!Number.isFinite(prev) || !Number.isFinite(curr)) continue;
    const delta = Math.abs(curr - prev);
    if (delta > 1e-12 && delta < minDelta) {
      minDelta = delta;
    }
  }
  if (!Number.isFinite(minDelta) || minDelta >= 1) {
    return minDigits;
  }
  const needed = Math.ceil(-Math.log10(minDelta));
  return Math.max(minDigits, Math.min(maxDigits, needed));
}

export function formatParametricNumber(
  value: number,
  digits = 2,
  unit?: string,
): string {
  if (!Number.isFinite(value)) return "—";
  const absVal = Math.abs(value);
  const sign = value < 0 && absVal > 1e-15 ? UNICODE_MINUS : "";
  const formatted =
    absVal !== 0 && (absVal < 1e-3 || absVal >= 1e5)
      ? absVal.toExponential(Math.max(1, digits))
      : absVal.toFixed(digits);
  return unit ? `${sign}${formatted}${THIN_SPACE}${unit}` : `${sign}${formatted}`;
}

export function normalizeDisplayUnit(siUnit: string, displayUnit?: string): string {
  const trimmed = displayUnit?.trim() ?? "";
  if (trimmed.length > 0) {
    if (trimmed === "rad/um") return "rad/μm";
    if (trimmed === "um") return "μm";
    return trimmed;
  }
  switch (siUnit) {
    case "A/m":
      return "mT";
    case "rad/m":
      return "rad/μm";
    case "Hz":
      return "GHz";
    case "rad":
      return "deg";
    default:
      return siUnit || "1";
  }
}

export function convertSiToDisplayUnit(
  valueSi: number,
  siUnit: string,
  displayUnit: string,
): number {
  if (!Number.isFinite(valueSi)) return Number.NaN;
  const target = normalizeDisplayUnit(siUnit, displayUnit);
  if (siUnit === "A/m") {
    if (target === "mT") return valueSi * MU_0_T_M_PER_A * 1e3;
    if (target === "T") return valueSi * MU_0_T_M_PER_A;
    if (target === "kA/m") return valueSi * 1e-3;
    return valueSi;
  }
  if (siUnit === "rad/m") {
    if (target === "rad/μm" || target === "rad/um") return valueSi * 1e-6;
    return valueSi;
  }
  if (siUnit === "Hz") {
    if (target === "GHz") return valueSi * 1e-9;
    if (target === "MHz") return valueSi * 1e-6;
    return valueSi;
  }
  if (siUnit === "rad") {
    if (target === "deg") return (valueSi * 180) / Math.PI;
    return valueSi;
  }
  if (siUnit === "m") {
    if (target === "nm") return valueSi * 1e9;
    if (target === "μm" || target === "um") return valueSi * 1e6;
    if (target === "mm") return valueSi * 1e3;
    return valueSi;
  }
  return valueSi;
}

export function axisValueToTesla(
  axis: DecodedParametricAxis | undefined,
  valueSi: number,
): number | undefined {
  if (!axis || axis.siUnit !== "A/m" || !Number.isFinite(valueSi)) {
    return undefined;
  }
  return valueSi * MU_0_T_M_PER_A;
}

export function getAxisScalarValueSi(
  axis: DecodedParametricAxis,
  caseIndex: number,
): number {
  const clamped = Math.max(0, Math.min(caseIndex, Math.max(0, Math.floor(axis.values.length / Math.max(1, axis.componentsPerEntry)) - 1)));
  if (axis.componentsPerEntry <= 1) {
    return axis.values[clamped] ?? Number.NaN;
  }
  const base = clamped * axis.componentsPerEntry;
  const vx = axis.values[base] ?? 0;
  const vy = axis.values[base + 1] ?? 0;
  const vz = axis.values[base + 2] ?? 0;
  if (Math.abs(vy) < 1e-15 && Math.abs(vz) < 1e-15) return vx;
  if (Math.abs(vx) < 1e-15 && Math.abs(vz) < 1e-15) return vy;
  if (Math.abs(vx) < 1e-15 && Math.abs(vy) < 1e-15) return vz;
  return Math.hypot(vx, vy, vz);
}

export function resolveAxisGridLayout(cube: DecodedParametricCube): AxisGridLayout {
  const lengths = cube.axes.map((ax) => Math.max(1, ax.shape[0] ?? cube.header.caseCount));
  let product = 1;
  for (let i = 0; i < lengths.length; i += 1) {
    product *= lengths[i]!;
  }
  const isCartesianProduct = lengths.length > 0 && product === cube.header.caseCount;
  if (!isCartesianProduct) {
    return {
      isCartesianProduct: false,
      lengths: [cube.header.caseCount],
      strides: [1],
    };
  }
  const strides = new Array<number>(lengths.length);
  let acc = 1;
  for (let i = lengths.length - 1; i >= 0; i -= 1) {
    strides[i] = acc;
    acc *= lengths[i]!;
  }
  return { isCartesianProduct: true, lengths, strides };
}

export function decodeCaseMultiIndex(
  caseIndex: number,
  layout: AxisGridLayout,
): number[] {
  const clamped = Math.max(0, caseIndex);
  if (!layout.isCartesianProduct) {
    return [clamped];
  }
  const coords = new Array<number>(layout.lengths.length);
  let rem = clamped;
  for (let i = 0; i < layout.lengths.length; i += 1) {
    const stride = layout.strides[i]!;
    const len = layout.lengths[i]!;
    coords[i] = Math.min(len - 1, Math.floor(rem / stride));
    rem %= stride;
  }
  return coords;
}

export function encodeCaseMultiIndex(
  coords: readonly number[],
  layout: AxisGridLayout,
): number {
  if (!layout.isCartesianProduct) {
    return Math.max(0, coords[0] ?? 0);
  }
  let idx = 0;
  for (let i = 0; i < layout.lengths.length; i += 1) {
    const c = Math.max(0, Math.min(layout.lengths[i]! - 1, coords[i] ?? 0));
    idx += c * layout.strides[i]!;
  }
  return idx;
}

export function resolveCaseIndicesAlongSweepAxis(
  cube: DecodedParametricCube,
  axisIndex: number,
  fixedCaseIndex: number,
): number[] {
  const clampedFixed = Math.max(0, Math.min(cube.header.caseCount - 1, fixedCaseIndex));
  const layout = resolveAxisGridLayout(cube);
  if (!layout.isCartesianProduct || axisIndex < 0 || axisIndex >= layout.lengths.length) {
    return Array.from({ length: cube.header.caseCount }, (_, i) => i);
  }
  const coords = decodeCaseMultiIndex(clampedFixed, layout);
  const len = layout.lengths[axisIndex]!;
  const indices: number[] = [];
  for (let pos = 0; pos < len; pos += 1) {
    const nextCoords = [...coords];
    nextCoords[axisIndex] = pos;
    indices.push(encodeCaseMultiIndex(nextCoords, layout));
  }
  return indices;
}

export function cubeCellIndex(
  caseIndex: number,
  kIndex: number,
  modeIndex: number,
  kCount: number,
  modeCount: number,
): number {
  return (caseIndex * kCount + kIndex) * modeCount + modeIndex;
}

export function isModeFieldRetained(
  cube: DecodedParametricCube,
  caseIndex: number,
  kIndex: number,
  modeIndex: number,
): boolean {
  const { caseCount, kCount, modeCount } = cube.header;
  if (
    caseIndex < 0 ||
    caseIndex >= caseCount ||
    kIndex < 0 ||
    kIndex >= kCount ||
    modeIndex < 0 ||
    modeIndex >= modeCount
  ) {
    return false;
  }
  const idx = cubeCellIndex(caseIndex, kIndex, modeIndex, kCount, modeCount);
  if (cube.fieldRetainedMask && idx < cube.fieldRetainedMask.length) {
    return cube.fieldRetainedMask[idx] === 1;
  }
  const policy = cube.fieldRetention.policy;
  if (policy === "all") return true;
  if (policy === "spectrum_only") return false;
  if (policy === "top_modes") {
    return modeIndex < (cube.fieldRetention.top_k ?? 0);
  }
  if (policy === "stride") {
    const stride = Math.max(1, cube.fieldRetention.stride ?? 1);
    const { axis0Len } = cube.header;
    const innerLen =
      axis0Len > 0 && caseCount % axis0Len === 0 ? Math.max(1, caseCount / axis0Len) : 1;
    const outerLen = Math.floor(caseCount / innerLen);
    const outerIdx = Math.floor(caseIndex / innerLen);
    return outerIdx % stride === 0 || (outerLen > 0 && outerIdx + 1 === outerLen);
  }
  return false;
}

function readKCoordSi(cube: DecodedParametricCube, kIndex: number): number {
  if (cube.kPathS && kIndex < cube.kPathS.length) {
    const s = cube.kPathS[kIndex]!;
    if (Number.isFinite(s)) return s;
  }
  if (cube.kVec && kIndex * 3 + 2 < cube.kVec.length) {
    const kx = cube.kVec[kIndex * 3]!;
    const ky = cube.kVec[kIndex * 3 + 1]!;
    const kz = cube.kVec[kIndex * 3 + 2]!;
    if (Math.abs(ky) < 1e-15 && Math.abs(kz) < 1e-15) return kx;
    return Math.hypot(kx, ky, kz);
  }
  return kIndex;
}

function readOverlapConfidence(
  cube: DecodedParametricCube,
  caseIndex: number,
  kIndex: number,
  modeIndex: number,
  xAxis: ParametricXAxisChoice,
): number | null {
  const { caseCount, kCount, axis0Len } = cube.header;
  if (xAxis.kind === "k_axis") {
    if (!cube.overlapPrevK || kCount <= 1) return null;
    if (kIndex === 0) return 1.0;
    const v = getEdgeOverlapK(cube, caseIndex, kIndex - 1, modeIndex);
    return Number.isFinite(v) ? v : null;
  }
  if (
    xAxis.axisIndex !== 0 ||
    !cube.overlapPrevAxis0 ||
    axis0Len <= 1 ||
    caseCount % axis0Len !== 0
  ) {
    return null;
  }
  const innerLen = caseCount / axis0Len;
  const outerPos = Math.floor(caseIndex / innerLen);
  const innerPos = caseIndex % innerLen;
  if (outerPos === 0) return 1.0;
  const v = getEdgeOverlapAxis0(cube, outerPos - 1, innerPos, kIndex, modeIndex);
  return Number.isFinite(v) ? v : null;
}

function analyzeSequenceOrder(coords: readonly number[]): {
  readonly isMonotonicAscending: boolean;
  readonly isStrictDescending: boolean;
  readonly isDescendingOrNonMonotonic: boolean;
} {
  let sawAsc = false;
  let sawDesc = false;
  for (let i = 1; i < coords.length; i += 1) {
    const prev = coords[i - 1]!;
    const curr = coords[i]!;
    if (!Number.isFinite(prev) || !Number.isFinite(curr)) continue;
    if (curr > prev + 1e-12) sawAsc = true;
    else if (curr < prev - 1e-12) sawDesc = true;
  }
  const isMonotonicAscending = !sawDesc;
  const isStrictDescending = sawDesc && !sawAsc;
  const isDescendingOrNonMonotonic = sawDesc;
  return {
    isMonotonicAscending,
    isStrictDescending,
    isDescendingOrNonMonotonic,
  };
}

function buildSwitchingBoundaryMarkersForAxis(
  cube: DecodedParametricCube,
  axisIndex: number,
  caseIndices: readonly number[],
  xCoordsDisplay: readonly number[],
  displayUnit: string,
): {
  readonly markers: SwitchingBoundaryChartMarker[];
  readonly breakAfterSamplePos: Set<number>;
} {
  const markers: SwitchingBoundaryChartMarker[] = [];
  const breakAfterSamplePos = new Set<number>();
  for (const boundary of cube.switchingBoundaries) {
    if (boundary.axis_index !== axisIndex) continue;
    const [rawFrom, rawTo] = boundary.between_samples;
    // Match against sample position along the axis OR linear case index
    let fromPos = -1;
    let toPos = -1;
    if (
      rawFrom >= 0 &&
      rawTo >= 0 &&
      rawFrom < caseIndices.length &&
      rawTo < caseIndices.length &&
      Math.abs(rawTo - rawFrom) === 1
    ) {
      fromPos = Math.min(rawFrom, rawTo);
      toPos = Math.max(rawFrom, rawTo);
    } else {
      const idxA = caseIndices.indexOf(rawFrom);
      const idxB = caseIndices.indexOf(rawTo);
      if (idxA >= 0 && idxB >= 0 && Math.abs(idxB - idxA) === 1) {
        fromPos = Math.min(idxA, idxB);
        toPos = Math.max(idxA, idxB);
      }
    }
    if (fromPos < 0 || toPos < 0) continue;
    breakAfterSamplePos.add(fromPos);
    const xFrom = xCoordsDisplay[fromPos] ?? Number.NaN;
    const xTo = xCoordsDisplay[toPos] ?? Number.NaN;
    const xMid =
      Number.isFinite(xFrom) && Number.isFinite(xTo) ? 0.5 * (xFrom + xTo) : Number.NaN;
    markers.push({
      axisIndex,
      fromSamplePos: fromPos,
      toSamplePos: toPos,
      fromCaseIndex: caseIndices[fromPos]!,
      toCaseIndex: caseIndices[toPos]!,
      xFromDisplay: xFrom,
      xToDisplay: xTo,
      xMidDisplay: xMid,
      maxDeltaM: boundary.max_delta_m,
      antiparallelTriggered: boundary.antiparallel_triggered,
      label: boundary.antiparallel_triggered
        ? `Switch (${formatParametricNumber(xMid, 1, displayUnit)}, Δm=${boundary.max_delta_m.toFixed(2)})`
        : `Jump (Δm=${boundary.max_delta_m.toFixed(2)})`,
    });
  }
  return { markers, breakAfterSamplePos };
}

function encodingNumericValue(
  encoding: ParametricColorEncoding,
  point: {
    readonly branchId: number;
    readonly modeIndex: number;
    readonly etaFmr: number | null;
    readonly blsIntensity: number | null;
    readonly ipr: number | null;
    readonly overlapConfidence: number | null;
  },
): number | null {
  switch (encoding) {
    case "branch_id":
      return point.branchId >= 0 ? point.branchId : point.modeIndex;
    case "raw_mode_index":
      return point.modeIndex;
    case "eta_fmr":
      return point.etaFmr;
    case "bls_intensity":
      return point.blsIntensity;
    case "ipr":
      return point.ipr;
    case "overlap_confidence":
      return point.overlapConfidence;
  }
}

export function extract1DTrackedBranchSeries(
  cube: DecodedParametricCube,
  options: Extract1DBranchSeriesOptions,
): Extracted1DParametricSeries {
  const { xAxis, fixedCaseIndex, fixedKIndex, colorEncoding, useTrackedBranches } = options;
  const { caseCount, kCount, modeCount } = cube.header;
  const clampedCase = Math.max(0, Math.min(caseCount - 1, fixedCaseIndex));
  const clampedK = Math.max(0, Math.min(kCount - 1, fixedKIndex));

  const isKAxis = xAxis.kind === "k_axis";
  const axisIndex = isKAxis
    ? -1
    : Math.max(0, Math.min(cube.axes.length - 1, xAxis.axisIndex));
  const axis = !isKAxis ? cube.axes[axisIndex] : undefined;

  const xAxisName = isKAxis ? "k" : (axis?.name ?? `axis_${axisIndex}`);
  const xAxisSiUnit = isKAxis ? "rad/m" : (axis?.siUnit ?? "1");
  const xAxisDisplayUnit = normalizeDisplayUnit(
    xAxisSiUnit,
    options.displayUnitOverride ?? (isKAxis ? "rad/μm" : axis?.displayUnit),
  );

  const sampleCaseIndices: number[] = [];
  const sampleKIndices: number[] = [];
  const xCoordsSi: number[] = [];
  const xCoordsDisplay: number[] = [];
  const xLabels: string[] = [];

  if (isKAxis) {
    for (let ik = 0; ik < kCount; ik += 1) {
      const kSi = readKCoordSi(cube, ik);
      const kDisp = convertSiToDisplayUnit(kSi, xAxisSiUnit, xAxisDisplayUnit);
      sampleCaseIndices.push(clampedCase);
      sampleKIndices.push(ik);
      xCoordsSi.push(kSi);
      xCoordsDisplay.push(kDisp);
    }
  } else {
    const sliceCases = resolveCaseIndicesAlongSweepAxis(cube, axisIndex, clampedCase);
    for (let pos = 0; pos < sliceCases.length; pos += 1) {
      const ci = sliceCases[pos]!;
      const valSi = axis ? getAxisScalarValueSi(axis, ci) : ci;
      const valDisp = convertSiToDisplayUnit(valSi, xAxisSiUnit, xAxisDisplayUnit);
      sampleCaseIndices.push(ci);
      sampleKIndices.push(clampedK);
      xCoordsSi.push(valSi);
      xCoordsDisplay.push(valDisp);
    }
  }
  const xLabelDigits = resolveAxisLabelPrecision(xCoordsDisplay, isKAxis ? 2 : 1);
  for (let i = 0; i < xCoordsDisplay.length; i += 1) {
    xLabels.push(formatParametricNumber(xCoordsDisplay[i]!, xLabelDigits));
  }

  const orderInfo = analyzeSequenceOrder(xCoordsDisplay);
  const { markers: switchingBoundaryMarkers, breakAfterSamplePos } = isKAxis
    ? { markers: [] as SwitchingBoundaryChartMarker[], breakAfterSamplePos: new Set<number>() }
    : buildSwitchingBoundaryMarkersForAxis(
        cube,
        axisIndex,
        sampleCaseIndices,
        xCoordsDisplay,
        xAxisDisplayUnit,
      );

  // Elementary plaquette (i, j) spans k-indices [j, j + 1]; include plaquettes touching clampedK.
  const holonomyBadges: PlaquetteHolonomyChartBadge[] = cube.plaquetteHolonomy
    .filter((h) =>
      isKAxis ? true : h.k_index === clampedK || h.k_index + 1 === clampedK || kCount === 1,
    )
    .map((h) => {
      const axis0Pos = Math.max(0, Math.min(xCoordsDisplay.length - 1, h.axis0_index));
      const xDisp = !isKAxis && axisIndex === 0 ? (xCoordsDisplay[axis0Pos] ?? null) : null;
      return {
        axis0Index: h.axis0_index,
        kIndex: h.k_index,
        kind: h.kind,
        detail: h.detail,
        xDisplay: xDisp,
        label: `Holonomy (${h.axis0_index}, k${h.k_index}): ${h.detail}`,
      };
    });

  const requestedTracked = useTrackedBranches && cube.branchId !== null && cube.header.hasTracking;
  const sampleCount = sampleCaseIndices.length;

  // Discover all distinct branch keys present along this 1D slice in deterministic order.
  // In tracked mode, exclude untracked (`branch_id < 0`) slots rather than aliasing them
  // onto tracked ID `im` (consistent with `extract2DParametricMap` & `listSelectableBranchOrModeIds`).
  const branchKeyOrder: number[] = [];
  const branchKeySet = new Set<number>();
  let effectiveTracked = requestedTracked;

  if (modeCount > 0 && cube.freqHz) {
    if (requestedTracked) {
      for (let pos = 0; pos < sampleCount; pos += 1) {
        const ci = sampleCaseIndices[pos]!;
        const ki = sampleKIndices[pos]!;
        for (let im = 0; im < modeCount; im += 1) {
          const cell = cubeCellIndex(ci, ki, im, kCount, modeCount);
          const f = cube.freqHz[cell]!;
          if (!Number.isFinite(f)) continue;
          const bId = cube.branchId![cell]!;
          if (bId < 0) continue;
          if (!branchKeySet.has(bId)) {
            branchKeySet.add(bId);
            branchKeyOrder.push(bId);
          }
        }
      }
      branchKeyOrder.sort((a, b) => a - b);
      if (branchKeyOrder.length === 0) {
        effectiveTracked = false;
        for (let im = 0; im < modeCount; im += 1) {
          branchKeyOrder.push(im);
        }
      }
    } else {
      for (let im = 0; im < modeCount; im += 1) {
        branchKeyOrder.push(im);
      }
    }
  }

  const allFreqs: number[] = [];
  const allEncodings: number[] = [];
  const series: ParametricBranchSeries[] = [];

  for (const key of branchKeyOrder) {
    const segments: ParametricBranchSamplePoint[][] = [];
    const points: (ParametricBranchSamplePoint | null)[] = [];
    let currentSegment: ParametricBranchSamplePoint[] = [];
    let finitePointCount = 0;

    const flushSegment = (insertBreakSentinel: boolean) => {
      if (currentSegment.length > 0) {
        segments.push(currentSegment);
        currentSegment = [];
        if (insertBreakSentinel) {
          points.push(null);
        }
      }
    };

    for (let pos = 0; pos < sampleCount; pos += 1) {
      const ci = sampleCaseIndices[pos]!;
      const ki = sampleKIndices[pos]!;

      let matchedMode = -1;
      if (cube.freqHz) {
        if (effectiveTracked) {
          for (let im = 0; im < modeCount; im += 1) {
            const cell = cubeCellIndex(ci, ki, im, kCount, modeCount);
            const f = cube.freqHz[cell]!;
            if (!Number.isFinite(f)) continue;
            const bId = cube.branchId![cell]!;
            if (bId >= 0 && bId === key) {
              matchedMode = im;
              break;
            }
          }
        } else if (key < modeCount) {
          const cell = cubeCellIndex(ci, ki, key, kCount, modeCount);
          if (Number.isFinite(cube.freqHz[cell]!)) {
            matchedMode = key;
          }
        }
      }

      if (matchedMode < 0) {
        // Missing or NaN slot breaks line continuity cleanly.
        flushSegment(true);
        if (points.length === 0 || points[points.length - 1] !== null) {
          points.push(null);
        }
        continue;
      }

      const cell = cubeCellIndex(ci, ki, matchedMode, kCount, modeCount);
      const freqHz = cube.freqHz![cell]!;
      const freqGHz = freqHz * 1e-9;
      const bId = cube.branchId ? cube.branchId[cell]! : matchedMode;
      const eta = cube.etaFmr && Number.isFinite(cube.etaFmr[cell]!) ? cube.etaFmr[cell]! : null;
      const bls =
        cube.blsIntensity && Number.isFinite(cube.blsIntensity[cell]!)
          ? cube.blsIntensity[cell]!
          : null;
      const iprVal = cube.ipr && Number.isFinite(cube.ipr[cell]!) ? cube.ipr[cell]! : null;
      const lwGHz =
        cube.linewidthHz && Number.isFinite(cube.linewidthHz[cell]!)
          ? cube.linewidthHz[cell]! * 1e-9
          : null;
      const overlap = readOverlapConfidence(cube, ci, ki, matchedMode, xAxis);
      const encVal = encodingNumericValue(colorEncoding, {
        branchId: bId,
        modeIndex: matchedMode,
        etaFmr: eta,
        blsIntensity: bls,
        ipr: iprVal,
        overlapConfidence: overlap,
      });

      const samplePoint: ParametricBranchSamplePoint = {
        samplePosition: pos,
        xDisplay: xCoordsDisplay[pos]!,
        xSi: xCoordsSi[pos]!,
        xLabel: xLabels[pos]!,
        freqGHz,
        freqHz,
        caseIndex: ci,
        kIndex: ki,
        modeIndex: matchedMode,
        branchId: bId,
        fieldRetained: isModeFieldRetained(cube, ci, ki, matchedMode),
        etaFmr: eta,
        blsIntensity: bls,
        ipr: iprVal,
        overlapConfidence: overlap,
        linewidthGHz: lwGHz,
        encodingValue: encVal,
      };

      currentSegment.push(samplePoint);
      points.push(samplePoint);
      finitePointCount += 1;
      allFreqs.push(freqGHz);
      if (encVal !== null && Number.isFinite(encVal)) {
        allEncodings.push(encVal);
      }

      // Break line continuity cleanly at SwitchingBoundary between pos and pos + 1!
      if (breakAfterSamplePos.has(pos)) {
        flushSegment(true);
      }
    }

    flushSegment(false);
    // Trim trailing null break sentinel if it ended on a boundary
    while (points.length > 0 && points[points.length - 1] === null && segments.length > 0) {
      points.pop();
    }

    series.push({
      seriesId: effectiveTracked ? `branch-${key}` : `mode-${key}`,
      label: effectiveTracked ? `Branch ${key}` : `Mode ${key}`,
      branchId: key,
      isTracked: effectiveTracked,
      segments,
      points,
      finitePointCount,
    });
  }

  return {
    xAxis,
    xAxisName,
    xAxisSiUnit,
    xAxisDisplayUnit,
    ...orderInfo,
    xCoordsDisplay,
    xCoordsSi,
    xLabels,
    caseIndices: sampleCaseIndices,
    kIndices: sampleKIndices,
    series,
    switchingBoundaryMarkers,
    holonomyBadges,
    freqRangeGHz: minMaxFinite(allFreqs),
    encodingRange: minMaxFinite(allEncodings),
  };
}

export function extract2DParametricMap(
  cube: DecodedParametricCube,
  options: Extract2DParametricMapOptions,
): Extracted2DParametricMap {
  const { modeOrBranchIndex, useTrackedBranches, metric, fixedCaseIndex = 0 } = options;
  const { kCount, modeCount } = cube.header;
  const axis0 = cube.axes[0];
  const xAxisName = axis0?.name ?? "axis_0";
  const xAxisSiUnit = axis0?.siUnit ?? "1";
  const xAxisDisplayUnit = normalizeDisplayUnit(xAxisSiUnit, axis0?.displayUnit);

  const caseIndices = resolveCaseIndicesAlongSweepAxis(cube, 0, fixedCaseIndex);
  const xCoordsDisplay = caseIndices.map((ci) =>
    convertSiToDisplayUnit(axis0 ? getAxisScalarValueSi(axis0, ci) : ci, xAxisSiUnit, xAxisDisplayUnit),
  );
  const xLabelDigits = resolveAxisLabelPrecision(xCoordsDisplay, 1);
  const xLabels = xCoordsDisplay.map((v) => formatParametricNumber(v, xLabelDigits));

  const yAxisName = "k";
  const yAxisDisplayUnit = "rad/μm";
  const kIndices = Array.from({ length: kCount }, (_, i) => i);
  const yCoordsDisplay = kIndices.map((ik) =>
    convertSiToDisplayUnit(readKCoordSi(cube, ik), "rad/m", yAxisDisplayUnit),
  );
  const yLabelDigits = resolveAxisLabelPrecision(yCoordsDisplay, 2);
  const yLabels = yCoordsDisplay.map((v) => formatParametricNumber(v, yLabelDigits));

  const canTrack = useTrackedBranches && cube.branchId !== null && cube.header.hasTracking;
  const cells: Parametric2DMapCell[] = [];
  const finiteValues: number[] = [];

  for (let xIdx = 0; xIdx < caseIndices.length; xIdx += 1) {
    const ci = caseIndices[xIdx]!;
    for (let yIdx = 0; yIdx < kIndices.length; yIdx += 1) {
      const ki = kIndices[yIdx]!;
      let matchedMode = -1;
      if (cube.freqHz && modeCount > 0) {
        if (canTrack) {
          for (let im = 0; im < modeCount; im += 1) {
            const cell = cubeCellIndex(ci, ki, im, kCount, modeCount);
            const bId = cube.branchId![cell]!;
            if (bId === modeOrBranchIndex) {
              matchedMode = im;
              break;
            }
          }
        } else if (modeOrBranchIndex >= 0 && modeOrBranchIndex < modeCount) {
          matchedMode = modeOrBranchIndex;
        }
      }

      if (matchedMode < 0 || !cube.freqHz) {
        cells.push({
          xIdx,
          yIdx,
          caseIndex: ci,
          kIndex: ki,
          modeIndex: Math.max(0, modeOrBranchIndex),
          branchId: modeOrBranchIndex,
          value: null,
          freqHz: Number.NaN,
          fieldRetained: false,
        });
        continue;
      }

      const cell = cubeCellIndex(ci, ki, matchedMode, kCount, modeCount);
      const freqHz = cube.freqHz[cell]!;
      const bId = cube.branchId ? cube.branchId[cell]! : matchedMode;
      let rawVal = Number.NaN;
      if (Number.isFinite(freqHz)) {
        switch (metric) {
          case "freq_ghz":
            rawVal = freqHz * 1e-9;
            break;
          case "eta_fmr":
            rawVal = cube.etaFmr?.[cell] ?? Number.NaN;
            break;
          case "bls_intensity":
            rawVal = cube.blsIntensity?.[cell] ?? Number.NaN;
            break;
          case "ipr":
            rawVal = cube.ipr?.[cell] ?? Number.NaN;
            break;
        }
      }
      const value = Number.isFinite(rawVal) ? rawVal : null;
      if (value !== null) {
        finiteValues.push(value);
      }
      cells.push({
        xIdx,
        yIdx,
        caseIndex: ci,
        kIndex: ki,
        modeIndex: matchedMode,
        branchId: bId,
        value,
        freqHz,
        fieldRetained: Number.isFinite(freqHz) && isModeFieldRetained(cube, ci, ki, matchedMode),
      });
    }
  }

  const { markers: switchingBoundaryMarkers } = buildSwitchingBoundaryMarkersForAxis(
    cube,
    0,
    caseIndices,
    xCoordsDisplay,
    xAxisDisplayUnit,
  );

  const holonomyMarkers: PlaquetteHolonomyChartBadge[] = cube.plaquetteHolonomy.map((h) => {
    const pos = Math.max(0, Math.min(xCoordsDisplay.length - 1, h.axis0_index));
    return {
      axis0Index: h.axis0_index,
      kIndex: h.k_index,
      kind: h.kind,
      detail: h.detail,
      xDisplay: xCoordsDisplay[pos] ?? null,
      label: `Holonomy (${h.axis0_index}, k${h.k_index}): ${h.detail}`,
    };
  });

  const metricMeta: Record<Parametric2DMetric, { readonly label: string; readonly unit: string }> = {
    freq_ghz: { label: "Eigenfrequency f", unit: "GHz" },
    eta_fmr: { label: "FMR Coupling η", unit: "1" },
    bls_intensity: { label: "BLS Intensity", unit: "1" },
    ipr: { label: "Localization (IPR)", unit: "1" },
  };

  return {
    xAxisName,
    xAxisDisplayUnit,
    xCoordsDisplay,
    xLabels,
    caseIndices,
    yAxisName,
    yAxisDisplayUnit,
    yCoordsDisplay,
    yLabels,
    kIndices,
    metric,
    metricLabel: metricMeta[metric].label,
    metricUnit: metricMeta[metric].unit,
    cells,
    valueRange: minMaxFinite(finiteValues),
    switchingBoundaryMarkers,
    holonomyMarkers,
  };
}

export function extractCoupledHysteresisStrip(
  cube: DecodedParametricCube,
  options: ExtractCoupledHysteresisStripOptions,
): ExtractedCoupledHysteresisStrip {
  const axisIndex = Math.max(0, Math.min(cube.axes.length - 1, options.axisIndex ?? 0));
  const fixedInnerSlice = options.fixedInnerSlice ?? 0;
  const axis = cube.axes[axisIndex];
  const xAxisName = axis?.name ?? `axis_${axisIndex}`;
  const xAxisSiUnit = axis?.siUnit ?? "1";
  const xAxisDisplayUnit = normalizeDisplayUnit(xAxisSiUnit, axis?.displayUnit);

  const caseIndices = resolveCaseIndicesAlongSweepAxis(cube, axisIndex, fixedInnerSlice);
  const xCoordsDisplay = caseIndices.map((ci) =>
    convertSiToDisplayUnit(axis ? getAxisScalarValueSi(axis, ci) : ci, xAxisSiUnit, xAxisDisplayUnit),
  );
  const xLabelDigits = resolveAxisLabelPrecision(xCoordsDisplay, 1);
  const xLabels = xCoordsDisplay.map((v) => formatParametricNumber(v, xLabelDigits));
  const orderInfo = analyzeSequenceOrder(xCoordsDisplay);

  const values: (number | null)[] = [];
  const finiteValues: number[] = [];

  for (let i = 0; i < caseIndices.length; i += 1) {
    const ci = caseIndices[i]!;
    let raw = Number.NaN;
    if (options.observable === "e_total_j") {
      raw = cube.eTotalJ?.[ci] ?? Number.NaN;
    } else if (cube.mAvg) {
      const compOffset =
        options.observable === "mx" ? 0 : options.observable === "my" ? 1 : 2;
      raw = cube.mAvg[ci * 3 + compOffset] ?? Number.NaN;
    }
    if (Number.isFinite(raw)) {
      values.push(raw);
      finiteValues.push(raw);
    } else {
      values.push(null);
    }
  }

  const { markers: switchingBoundaryMarkers } = buildSwitchingBoundaryMarkersForAxis(
    cube,
    axisIndex,
    caseIndices,
    xCoordsDisplay,
    xAxisDisplayUnit,
  );

  const observableMeta: Record<
    ParametricHysteresisObservable,
    { readonly label: string; readonly unit: string }
  > = {
    mx: { label: "⟨mₓ⟩", unit: "1" },
    my: { label: "⟨mᵧ⟩", unit: "1" },
    mz: { label: "⟨m_z⟩", unit: "1" },
    e_total_j: { label: "E_total", unit: "J" },
  };

  return {
    observable: options.observable,
    label: observableMeta[options.observable].label,
    unit: observableMeta[options.observable].unit,
    xAxisName,
    xAxisDisplayUnit,
    xCoordsDisplay,
    xLabels,
    caseIndices,
    isStrictDescending: orderInfo.isStrictDescending,
    isDescendingOrNonMonotonic: orderInfo.isDescendingOrNonMonotonic,
    values,
    valueRange: minMaxFinite(finiteValues),
    switchingBoundaryMarkers,
  };
}

export function stepAlongTrackedBranch(
  cube: DecodedParametricCube,
  currentSelection: ParametricPointSelection,
  direction: -1 | 1,
  xAxis: ParametricXAxisChoice,
  options: { readonly useTrackedBranches?: boolean } = {},
): BranchStepResult {
  const { kCount, modeCount } = cube.header;
  const canTrack =
    (options.useTrackedBranches ?? true) &&
    cube.branchId !== null &&
    cube.header.hasTracking &&
    currentSelection.branchId >= 0;

  if (!cube.freqHz || modeCount === 0) {
    return {
      selection: currentSelection,
      moved: false,
      blockedBy: "missing_sample",
      boundary: null,
    };
  }

  if (xAxis.kind === "k_axis") {
    const nextK = currentSelection.kIndex + direction;
    if (nextK < 0 || nextK >= kCount) {
      return {
        selection: currentSelection,
        moved: false,
        blockedBy: "axis_bound",
        boundary: null,
      };
    }
    return findPointAtTarget(
      cube,
      currentSelection,
      currentSelection.caseIndex,
      nextK,
      canTrack,
    );
  }

  const axisIndex = Math.max(0, Math.min(cube.axes.length - 1, xAxis.axisIndex));
  const sliceCases = resolveCaseIndicesAlongSweepAxis(
    cube,
    axisIndex,
    currentSelection.caseIndex,
  );
  const currentPos = sliceCases.indexOf(currentSelection.caseIndex);
  if (currentPos < 0) {
    return {
      selection: currentSelection,
      moved: false,
      blockedBy: "missing_sample",
      boundary: null,
    };
  }
  const nextPos = currentPos + direction;
  if (nextPos < 0 || nextPos >= sliceCases.length) {
    return {
      selection: currentSelection,
      moved: false,
      blockedBy: "axis_bound",
      boundary: null,
    };
  }

  const nextCaseIndex = sliceCases[nextPos]!;
  // Stop cleanly at any SwitchingBoundary separating currentPos and nextPos!
  for (const boundary of cube.switchingBoundaries) {
    if (boundary.axis_index !== axisIndex) continue;
    const [bFrom, bTo] = boundary.between_samples;
    const matchesPos =
      (bFrom === currentPos && bTo === nextPos) ||
      (bFrom === nextPos && bTo === currentPos);
    const matchesCase =
      (bFrom === currentSelection.caseIndex && bTo === nextCaseIndex) ||
      (bFrom === nextCaseIndex && bTo === currentSelection.caseIndex);
    if (matchesPos || matchesCase) {
      return {
        selection: currentSelection,
        moved: false,
        blockedBy: "switching_boundary",
        boundary,
      };
    }
  }

  return findPointAtTarget(
    cube,
    currentSelection,
    nextCaseIndex,
    currentSelection.kIndex,
    canTrack,
  );
}

function findPointAtTarget(
  cube: DecodedParametricCube,
  currentSelection: ParametricPointSelection,
  targetCaseIndex: number,
  targetKIndex: number,
  canTrack: boolean,
): BranchStepResult {
  const { kCount, modeCount } = cube.header;
  let matchedMode = -1;
  if (canTrack && cube.branchId) {
    for (let im = 0; im < modeCount; im += 1) {
      const cell = cubeCellIndex(targetCaseIndex, targetKIndex, im, kCount, modeCount);
      const f = cube.freqHz![cell]!;
      if (!Number.isFinite(f)) continue;
      if (cube.branchId[cell] === currentSelection.branchId) {
        matchedMode = im;
        break;
      }
    }
  } else if (currentSelection.modeIndex >= 0 && currentSelection.modeIndex < modeCount) {
    const cell = cubeCellIndex(
      targetCaseIndex,
      targetKIndex,
      currentSelection.modeIndex,
      kCount,
      modeCount,
    );
    if (Number.isFinite(cube.freqHz![cell]!)) {
      matchedMode = currentSelection.modeIndex;
    }
  }

  if (matchedMode < 0) {
    return {
      selection: currentSelection,
      moved: false,
      blockedBy: "missing_sample",
      boundary: null,
    };
  }

  const cell = cubeCellIndex(targetCaseIndex, targetKIndex, matchedMode, kCount, modeCount);
  const freqHz = cube.freqHz![cell]!;
  const branchId = cube.branchId ? cube.branchId[cell]! : matchedMode;

  return {
    selection: {
      caseIndex: targetCaseIndex,
      kIndex: targetKIndex,
      modeIndex: matchedMode,
      branchId,
      freqHz,
      fieldRetained: isModeFieldRetained(cube, targetCaseIndex, targetKIndex, matchedMode),
    },
    moved: true,
    blockedBy: null,
    boundary: null,
  };
}

export function formatRetentionPolicySummary(
  policy: Fmpc01RetentionPolicyMeta | { readonly policy?: string; readonly top_k?: number | null; readonly stride?: number | null; readonly store_equilibrium_m?: boolean },
): string {
  const kind = policy.policy ?? "unknown";
  if (kind === "top_modes") {
    return `top_modes (top_k=${policy.top_k ?? "?"})`;
  }
  if (kind === "stride") {
    return `stride (every ${policy.stride ?? "?"} cases)`;
  }
  if (kind === "spectrum_only") {
    return "spectrum_only (no 3D eigenmode fields stored)";
  }
  if (kind === "all") {
    return "all (full 3D modal retention)";
  }
  return kind;
}

export function isEquilibriumAvailableForCase(
  cube: DecodedParametricCube,
  caseIndex: number,
  manifest?: ParametricCubeManifestResource | null,
): boolean {
  if (cube.fieldRetention.store_equilibrium_m === false) {
    return false;
  }
  const caseEntry = manifest?.cases?.find((c) => c.case_index === caseIndex);
  if (caseEntry && caseEntry.equilibrium_m_retained === false) {
    return false;
  }
  return true;
}

export function resolvePointFieldSyncOutcome(
  cube: DecodedParametricCube,
  selection: ParametricPointSelection | null,
  modeFieldOutcome: ModeFieldSyncInputOutcome,
  options: {
    readonly manifest?: ParametricCubeManifestResource | null;
    readonly requestedFieldKind?: ParametricModeFieldKind;
  } = {},
): ResolvedPointFieldSyncOutcome {
  const requestedKind = options.requestedFieldKind ?? "eigenmode_dm";
  if (!selection) {
    return {
      status: "idle",
      selection: null,
      noticeMessage: null,
      retentionPolicySummary: formatRetentionPolicySummary(cube.fieldRetention),
      canFallbackEquilibriumM: cube.fieldRetention.store_equilibrium_m !== false,
      activeFieldKind: null,
      preserveExistingViewportField: true,
      blockStaleMeshRender: false,
      showMaterializeSingleModeCue: false,
      staleMeshDetails: null,
    };
  }

  const canFallbackEq = isEquilibriumAvailableForCase(
    cube,
    selection.caseIndex,
    options.manifest,
  );
  const policySummary = formatRetentionPolicySummary(cube.fieldRetention);

  // 1. Stale mesh 409 ALWAYS blocks rendering and surfaces an actionable warning.
  if (
    modeFieldOutcome.status === "conflict" &&
    modeFieldOutcome.conflict.kind === "stale_eigen_mode_mesh"
  ) {
    const p = modeFieldOutcome.conflict.payload;
    return {
      status: "stale_mesh",
      selection,
      noticeMessage:
        p.message ||
        `stale_eigen_mode_mesh: persisted mesh (${p.expected_topology_fingerprint}) does not match active viewport mesh (${p.active_viewport_topology_fingerprint}). Re-select the matching nominal mesh to render 3D mode slices.`,
      retentionPolicySummary: policySummary,
      canFallbackEquilibriumM: canFallbackEq,
      activeFieldKind: null,
      preserveExistingViewportField: true,
      blockStaleMeshRender: true,
      showMaterializeSingleModeCue: false,
      staleMeshDetails: {
        expectedTopologyFingerprint: p.expected_topology_fingerprint,
        activeViewportTopologyFingerprint: p.active_viewport_topology_fingerprint,
      },
    };
  }

  // 2. Review Focus #3: Retention omission (from local mask OR 409 conflict) NEVER clears live ActiveResultFieldRef!
  if (
    modeFieldOutcome.status === "conflict" &&
    modeFieldOutcome.conflict.kind === "mode_field_omitted_by_retention"
  ) {
    const p = modeFieldOutcome.conflict.payload;
    const conflictSummary = formatRetentionPolicySummary(p.retention_policy);
    return {
      status: "omitted_by_retention",
      selection,
      noticeMessage:
        p.message ||
        `3D eigenmode field (case=${selection.caseIndex}, k=${selection.kIndex}, mode=${selection.modeIndex}) was omitted by retention policy ${conflictSummary}. Keeping active 3D viewport buffer live.`,
      retentionPolicySummary: conflictSummary,
      canFallbackEquilibriumM: canFallbackEq,
      activeFieldKind: null,
      preserveExistingViewportField: true,
      blockStaleMeshRender: false,
      showMaterializeSingleModeCue: true,
      staleMeshDetails: null,
    };
  }

  if (requestedKind === "eigenmode_dm" && !selection.fieldRetained) {
    return {
      status: "omitted_by_retention",
      selection,
      noticeMessage: `3D eigenmode field (case=${selection.caseIndex}, k=${selection.kIndex}, mode=${selection.modeIndex}) was omitted by retention policy ${policySummary}. Keeping active 3D viewport buffer live.`,
      retentionPolicySummary: policySummary,
      canFallbackEquilibriumM: canFallbackEq,
      activeFieldKind: null,
      preserveExistingViewportField: true,
      blockStaleMeshRender: false,
      showMaterializeSingleModeCue: true,
      staleMeshDetails: null,
    };
  }

  if (modeFieldOutcome.status === "loading") {
    return {
      status: "loading",
      selection,
      noticeMessage: null,
      retentionPolicySummary: policySummary,
      canFallbackEquilibriumM: canFallbackEq,
      activeFieldKind: requestedKind,
      preserveExistingViewportField: true,
      blockStaleMeshRender: false,
      showMaterializeSingleModeCue: false,
      staleMeshDetails: null,
    };
  }

  if (modeFieldOutcome.status === "ready") {
    const resolvedKind = modeFieldOutcome.fieldKind ?? requestedKind;
    return {
      status: "ready",
      selection,
      noticeMessage:
        resolvedKind === "equilibrium_m"
          ? `Showing equilibrium m₀(B) fallback for case ${selection.caseIndex}.`
          : null,
      retentionPolicySummary: policySummary,
      canFallbackEquilibriumM: canFallbackEq,
      activeFieldKind: resolvedKind,
      preserveExistingViewportField: false,
      blockStaleMeshRender: false,
      showMaterializeSingleModeCue: resolvedKind === "equilibrium_m" && !selection.fieldRetained,
      staleMeshDetails: null,
    };
  }

  if (modeFieldOutcome.status === "error") {
    return {
      status: "error",
      selection,
      noticeMessage:
        modeFieldOutcome.error?.message ?? "Could not load parametric 3D mode field slice.",
      retentionPolicySummary: policySummary,
      canFallbackEquilibriumM: canFallbackEq,
      activeFieldKind: null,
      preserveExistingViewportField: true,
      blockStaleMeshRender: false,
      showMaterializeSingleModeCue: false,
      staleMeshDetails: null,
    };
  }

  return {
    status: "idle",
    selection,
    noticeMessage: null,
    retentionPolicySummary: policySummary,
    canFallbackEquilibriumM: canFallbackEq,
    activeFieldKind: null,
    preserveExistingViewportField: true,
    blockStaleMeshRender: false,
    showMaterializeSingleModeCue: false,
    staleMeshDetails: null,
  };
}

export function parametricModeFieldLeaseId(input: {
  readonly datasetId: string;
  readonly revision: number;
  readonly fieldKind: ParametricModeFieldKind;
  readonly caseIndex: number;
  readonly kIndex: number;
  readonly modeIndex: number;
  readonly view: ParametricModeFieldView;
  readonly phaseRad: number;
}): string {
  return `parametric-cube:${input.datasetId}:r${input.revision}:${input.fieldKind}:c${input.caseIndex}:k${input.kIndex}:m${input.modeIndex}:${input.view}:p${input.phaseRad.toFixed(4)}`;
}

export function buildParametricModeFieldRef(input: {
  readonly cube: DecodedParametricCube;
  readonly manifest?: ParametricCubeManifestResource | null;
  readonly selection: ParametricPointSelection;
  readonly fieldKind: ParametricModeFieldKind;
  readonly view: ParametricModeFieldView;
  readonly phaseRad: number;
  readonly sourceId: string;
  readonly payloadLeaseId: string;
  readonly topologyHash?: string | null;
}): ActiveResultFieldRef {
  const { cube, manifest, selection, fieldKind, view, sourceId, payloadLeaseId, topologyHash } =
    input;
  const axis0 = cube.axes[0];
  const axis0Si = axis0 ? getAxisScalarValueSi(axis0, selection.caseIndex) : Number.NaN;
  const axis0Unit = axis0 ? normalizeDisplayUnit(axis0.siUnit, axis0.displayUnit) : "";
  const axis0Disp = axis0
    ? convertSiToDisplayUnit(axis0Si, axis0.siUnit, axis0Unit)
    : selection.caseIndex;
  const axisSummary = axis0
    ? `${axis0.name}=${formatParametricNumber(axis0Disp, 1, axis0Unit)}`
    : `case ${selection.caseIndex}`;
  const magneticFieldAxis = cube.axes.find((ax) => ax.siUnit === "A/m");
  const fieldValueT = magneticFieldAxis
    ? axisValueToTesla(
        magneticFieldAxis,
        getAxisScalarValueSi(magneticFieldAxis, selection.caseIndex),
      )
    : undefined;

  const kVectorRadPerM =
    cube.kVec && selection.kIndex * 3 + 2 < cube.kVec.length
      ? ([
          cube.kVec[selection.kIndex * 3]!,
          cube.kVec[selection.kIndex * 3 + 1]!,
          cube.kVec[selection.kIndex * 3 + 2]!,
        ] as readonly [number, number, number])
      : undefined;

  const discretization: "fdm" | "fem" =
    manifest?.nominal_mesh?.discretization === "fem" ? "fem" : "fdm";
  const isEquilibrium = fieldKind === "equilibrium_m";
  const branchLabel =
    selection.branchId >= 0 ? `Branch ${selection.branchId}` : `Mode ${selection.modeIndex}`;
  const label = isEquilibrium
    ? `Equilibrium m₀ · ${axisSummary}`
    : `${branchLabel} · ${axisSummary} (${formatParametricNumber(selection.freqHz * 1e-9, 2, "GHz")})`;

  return {
    id: `parametric-cube:${cube.datasetId}:r${cube.revision}:${fieldKind}:c${selection.caseIndex}:k${selection.kIndex}:m${selection.modeIndex}:${view}`,
    sourceId,
    sourceKind: isEquilibrium ? "hysteresis-step" : "eigen-mode",
    discretization,
    label,
    datasetId: cube.datasetId,
    datasetRevision: String(cube.revision),
    quantityId: isEquilibrium ? "m" : "eigenmode_dm",
    meshIdentity: topologyHash ?? cube.topologyFingerprint ?? null,
    sampleIndex: selection.kIndex,
    modeIndex: selection.modeIndex,
    modeId: `case-${selection.caseIndex}/k-${selection.kIndex}/mode-${selection.modeIndex}`,
    pointId: selection.caseIndex,
    ...(isEquilibrium ? {} : { frequencyHz: selection.freqHz }),
    ...(fieldValueT !== undefined ? { fieldValueT } : {}),
    ...(kVectorRadPerM ? { kVectorRadPerM } : {}),
    ...(cube.header.hasKAxis ? { kProvenance: "bloch" as const } : {}),
    payloadLeaseId,
    representation: isEquilibrium
      ? "phasor"
      : view === "abs"
        ? "amplitude"
        : view === "phase"
          ? "phase"
          : "phasor",
    showNodes: !isEquilibrium,
    showArrows: isEquilibrium,
    plane: "xy",
    sliceFraction: 0.5,
  };
}

/**
 * Resolves the active parametric cube `dataset_id` from `AnalysisContextState`
 * or `DerivedDatasetRegistry` without touching unrelated non-parametric runs.
 */
export function resolveActiveParametricCubeDatasetId(
  state: Pick<
    AnalysisContextState,
    "activeSource" | "activeDerivedDatasetId" | "parametricCubeDatasetId" | "focus"
  >,
  derivedRegistry?: DerivedDatasetRegistry | null,
): string | null {
  const direct = state.parametricCubeDatasetId?.trim();
  if (direct) return direct;
  const fromFocus = state.focus?.parametricCubeDatasetId?.trim();
  if (fromFocus) return fromFocus;
  if (derivedRegistry && state.activeDerivedDatasetId) {
    const activeDerived = derivedRegistry.get(state.activeDerivedDatasetId);
    if (activeDerived?.datasetKind === "parametric_cube") {
      return activeDerived.cacheKey || activeDerived.id;
    }
  }
  if (derivedRegistry && state.activeSource) {
    const matching = derivedRegistry
      .listForSource(state.activeSource.id)
      .find((ds) => ds.datasetKind === "parametric_cube");
    if (matching) {
      return matching.cacheKey || matching.id;
    }
  }
  return null;
}

export function listSelectableBranchOrModeIds(
  cube: DecodedParametricCube,
  useTrackedBranches: boolean,
): number[] {
  const { caseCount, kCount, modeCount } = cube.header;
  if (modeCount <= 0) return [];
  if (!useTrackedBranches || !cube.branchId || !cube.header.hasTracking) {
    return Array.from({ length: modeCount }, (_, i) => i);
  }
  const seen = new Set<number>();
  const total = caseCount * kCount * modeCount;
  for (let i = 0; i < total; i += 1) {
    const bId = cube.branchId[i]!;
    if (bId >= 0) seen.add(bId);
  }
  if (seen.size === 0) {
    return Array.from({ length: modeCount }, (_, i) => i);
  }
  return Array.from(seen).sort((a, b) => a - b);
}
