/**
 * Pure TypeScript view-model, DerivedDataset adapter, Decision 2B ANALYTIC MODEL
 * orchestration, Review Focus #4 click handler, and Z-sorted Canvas2D 3D projector
 * for the `analysis.dispersion` Mauve Analyze Studio plugin.
 *
 * Strictly zero cross-plugin imports, zero WebGL, zero raw hex/rgb literals,
 * and zero Math.min/max(...arr) spreads.
 */

import {
  DEFAULT_ANALYTIC_ONLY_NOTICE_MESSAGE,
  type ActiveResultFieldRef,
  type AnalysisContextStore,
  type AnalysisSource,
  type DerivedDataset,
  type DerivedDatasetRegistry,
} from "@/kernel/analysis";
import { minMaxFinite } from "@/shared/charts/ScientificEChart";
import {
  buildDispersionGrid2D,
  computeNonReciprocityShift,
  createDispersionGrid2DFromData,
  DEFAULT_GAMMA_GHZ_PER_T,
  DEFAULT_PERMALLOY_PARAMS,
  detectCaustics,
  evalDispersionGradAndVg,
  evalKalinikosSlavinFreqGHz,
  extractDispersionPath1D,
  extractIsoFrequencyContours,
  getDispersionRegimeConfig,
  type CausticDetectionResult,
  type DispersionGradAndVg,
  type DispersionGrid2D,
  type DispersionPath1DResult,
  type DispersionPathKind,
  type DispersionRegime,
  type IsoFrequencyContourLevel,
  type MagnonicsMaterialParams,
  type NonReciprocityShiftResult,
} from "@/shared/domain/analysis/magnonicsPhysics";
import type {
  TrajectoryModeSlice2D,
  TrajectoryPostprocessResult,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";

export type DispersionUiRegime = "dipolar_de_bv" | "exchange_wide" | "oop_fvmsw";

export interface DispersionMaterialConfig extends MagnonicsMaterialParams {
  /** External field polar angle from film plane in degrees (0 = in-plane, 90 = out-of-plane). */
  theta_H_deg: number;
}

export const DEFAULT_DISPERSION_MATERIAL: Readonly<DispersionMaterialConfig> = Object.freeze({
  ...DEFAULT_PERMALLOY_PARAMS,
  gamma: DEFAULT_GAMMA_GHZ_PER_T,
  theta_H_deg: 0,
});

export interface Dispersion1DSimulatedPoint {
  readonly kCoordRadPerUm: number;
  readonly kzRadPerUm: number;
  readonly kyRadPerUm: number;
  readonly freqGHz: number;
  readonly intensity: number;
}

export interface Dispersion1DHeatmapData {
  readonly kAxisRadPerUm: readonly number[];
  readonly freqAxisGHz: readonly number[];
  /** Row-major `[nK, nF]` normalized spectral weight S(k, f). */
  readonly values: Float64Array;
  readonly nK: number;
  readonly nF: number;
  readonly label: string;
}

export interface DispersionSelectedPoint {
  readonly kzRadPerUm: number;
  readonly kyRadPerUm: number;
  readonly freqGHz: number;
  readonly isAnalyticOnly: boolean;
  readonly grad: DispersionGradAndVg;
}

export interface ResolvedDispersionBundle {
  readonly uiRegime: DispersionUiRegime;
  readonly physicsRegime: DispersionRegime;
  readonly surfaceGrid: DispersionGrid2D;
  readonly ifcGrid: DispersionGrid2D;
  readonly isAnalyticModel: boolean;
  readonly analyticVisible: boolean;
  readonly provenanceBadge: "ANALYTIC MODEL" | "SIMULATED 2D" | "ANALYTIC MODEL + 1D SIM";
  readonly provenanceSummary: string;
  readonly activeDerivedDataset: DerivedDataset | null;
  readonly availableDerivedDatasets: readonly DerivedDataset[];
  readonly simulated1DPoints: readonly Dispersion1DSimulatedPoint[];
  readonly simulated1DHeatmap: Dispersion1DHeatmapData | null;
  readonly simulatedModeSlice2D: TrajectoryModeSlice2D | null;
  readonly hasSimulated2DGrid: boolean;
  readonly hasSimulatedSpatialMode: boolean;
  readonly fMinGHz: number;
  readonly fMaxGHz: number;
  readonly defaultF0GHz: number;
  readonly fKittelGHz: number;
  readonly contours: readonly IsoFrequencyContourLevel[];
  readonly activeF0Contour: IsoFrequencyContourLevel;
  readonly caustics: CausticDetectionResult;
  readonly nonReciprocity: NonReciprocityShiftResult;
  readonly path1D: DispersionPath1DResult;
}

export const UNICODE_MINUS = "\u2212";
export const THIN_SPACE = "\u2009";

/** Formats a finite number using true Unicode minus (U+2212) and optional thin-space SI unit. */
export function formatScientificNumber(
  value: number,
  decimals = 2,
  unit?: string,
): string {
  if (!Number.isFinite(value)) return "—";
  const rounded = Math.abs(value) < Math.pow(10, -(decimals + 1)) ? 0 : value;
  const formatted = rounded.toFixed(decimals).replace(/^-/, UNICODE_MINUS);
  return unit ? `${formatted}${THIN_SPACE}${unit}` : formatted;
}

export function toPhysicsDispersionRegime(
  uiRegime: DispersionUiRegime,
  thetaHDeg = 0,
): DispersionRegime {
  if (uiRegime === "oop_fvmsw" || thetaHDeg >= 75) {
    return "oop_fvmsw";
  }
  if (uiRegime === "exchange_wide") {
    return "exchange_wide";
  }
  return "dipolar_saddle";
}

export function regimeDisplayLabel(uiRegime: DispersionUiRegime): string {
  if (uiRegime === "exchange_wide") return "Exchange Wide";
  if (uiRegime === "oop_fvmsw") return "OOP FVMSW";
  return "Dipolar DE/BV";
}

/**
 * Maps a normalized value `t` in `[0, 1]` to a smooth perceptually ordered HSL color string
 * (deep indigo -> teal -> amber) using pure HSL CSS color syntax.
 */
export function scientificSurfaceHsl(t: number, alpha = 0.92, theme: "dark" | "light" = "dark"): string {
  const clamped = Math.max(0, Math.min(1, Number.isFinite(t) ? t : 0));
  // Sweep hue from 252 deg (indigo/mauve) through 190 deg (teal) to 36 deg (amber/peach)
  const hue = (258 - clamped * 216 + 360) % 360;
  const sat = theme === "light" ? 68 + clamped * 16 : 64 + clamped * 20;
  const light =
    theme === "light"
      ? 36 + clamped * 28
      : 28 + clamped * 40;
  return `hsl(${hue.toFixed(1)}deg ${sat.toFixed(1)}% ${light.toFixed(1)}% / ${alpha.toFixed(2)})`;
}

/**
 * Extracts simulated 2D dispersion grid (`dsf_3d` / `dispersion_2d_ifc`) and/or
 * simulated 1D points & S(k, f) heatmap (`dsf_1d` / `dispersion_1d`) from a
 * `DerivedDataset` payload stored in `DerivedDatasetRegistry`.
 */
function parseDerivedDispersionPayload(
  dataset: DerivedDataset | null,
  payload: unknown,
  material: DispersionMaterialConfig,
  physicsRegime: DispersionRegime,
): {
  grid2D: DispersionGrid2D | null;
  points1D: Dispersion1DSimulatedPoint[];
  heatmap1D: Dispersion1DHeatmapData | null;
  modeSlice2D: TrajectoryModeSlice2D | null;
} {
  if (!dataset || !payload || typeof payload !== "object") {
    return { grid2D: null, points1D: [], heatmap1D: null, modeSlice2D: null };
  }

  const raw = payload as Partial<TrajectoryPostprocessResult> & {
    kzAxisRadPerUm?: ArrayLike<number>;
    kyAxisRadPerUm?: ArrayLike<number>;
    freqGHz?: ArrayLike<number>;
    points1D?: readonly Dispersion1DSimulatedPoint[];
  };

  const modeSlice2D = raw.mode_slice_2d ?? null;

  // Case A: Direct pre-parsed 2D dispersion grid (e.g. `dispersion_2d_ifc` derived payload)
  if (
    raw.kzAxisRadPerUm &&
    raw.kyAxisRadPerUm &&
    raw.freqGHz &&
    raw.kzAxisRadPerUm.length >= 2 &&
    raw.kyAxisRadPerUm.length >= 2
  ) {
    const grid2D = createDispersionGrid2DFromData(
      raw.kzAxisRadPerUm,
      raw.kyAxisRadPerUm,
      raw.freqGHz,
      material,
      physicsRegime,
    );
    return {
      grid2D,
      points1D: raw.points1D ? [...raw.points1D] : [],
      heatmap1D: null,
      modeSlice2D,
    };
  }

  // Case B: `TrajectoryPostprocessResult` from `dispersion_3d` (surface_3d_freq_hz)
  if (
    raw.surface_3d_freq_hz &&
    Array.isArray(raw.k_axis_rad_per_m) &&
    Array.isArray(raw.k2_axis_rad_per_m) &&
    raw.k_axis_rad_per_m.length >= 2 &&
    raw.k2_axis_rad_per_m.length >= 2
  ) {
    const kzAxis = raw.k_axis_rad_per_m.map((v) => v * 1e-6);
    const kyAxis = raw.k2_axis_rad_per_m.map((v) => v * 1e-6);
    const nKz = kzAxis.length;
    const nKy = kyAxis.length;
    const surfVals = raw.surface_3d_freq_hz.values;
    const freqGHz = new Float64Array(nKz * nKy);
    const shape0 = raw.surface_3d_freq_hz.shape[0];
    const shape1 = raw.surface_3d_freq_hz.shape[1];
    // Convert row-major [nk1, nk2] or [nKy, nKz] Hz into row-major [j * nKz + i] GHz
    for (let j = 0; j < nKy; j++) {
      for (let i = 0; i < nKz; i++) {
        const srcIdx =
          shape0 === nKz && shape1 === nKy ? i * nKy + j : j * nKz + i;
        const valHz = surfVals[srcIdx] ?? 0;
        freqGHz[j * nKz + i] = Number.isFinite(valHz) ? valHz * 1e-9 : 0;
      }
    }
    const grid2D = createDispersionGrid2DFromData(
      kzAxis,
      kyAxis,
      freqGHz,
      material,
      physicsRegime,
    );
    return { grid2D, points1D: [], heatmap1D: null, modeSlice2D };
  }

  // Case C: `TrajectoryPostprocessResult` from `dispersion_1d` (`heatmap_2d`: S(k, f))
  if (
    raw.heatmap_2d &&
    Array.isArray(raw.k_axis_rad_per_m) &&
    Array.isArray(raw.frequencies_hz) &&
    raw.k_axis_rad_per_m.length >= 2 &&
    raw.frequencies_hz.length >= 2
  ) {
    const kAxisRadPerUm = raw.k_axis_rad_per_m.map((v) => v * 1e-6);
    const freqAxisGHz = raw.frequencies_hz.map((v) => v * 1e-9);
    const [rows, cols] = raw.heatmap_2d.shape;
    const vals = Float64Array.from(raw.heatmap_2d.values);
    const nK = kAxisRadPerUm.length;
    const nF = freqAxisGHz.length;
    const axisAngleDeg = dataset.recipe.spec.axis_angle_deg ?? 90;
    const angleRad = (axisAngleDeg * Math.PI) / 180;
    const cosA = Math.cos(angleRad);
    const sinA = Math.sin(angleRad);

    // Extract ridge maxima per k bin as 1D simulated dispersion points to project onto ANALYTIC MODEL
    const points1D: Dispersion1DSimulatedPoint[] = [];
    const kMatchesRows = rows === nK && cols === nF;
    const kMatchesCols = cols === nK && rows === nF;
    if (kMatchesRows || kMatchesCols) {
      for (let ik = 0; ik < nK; ik++) {
        let bestFIdx = -1;
        let bestVal = -1;
        for (let jf = 0; jf < nF; jf++) {
          const idx = kMatchesRows ? ik * nF + jf : jf * nK + ik;
          const v = vals[idx] ?? 0;
          if (Number.isFinite(v) && v > bestVal) {
            bestVal = v;
            bestFIdx = jf;
          }
        }
        if (bestFIdx >= 0 && bestVal > 0) {
          const kCoord = kAxisRadPerUm[ik]!;
          points1D.push({
            kCoordRadPerUm: kCoord,
            kzRadPerUm: kCoord * cosA,
            kyRadPerUm: kCoord * sinA,
            freqGHz: freqAxisGHz[bestFIdx]!,
            intensity: bestVal,
          });
        }
      }
    }

    // Normalize heatmap into [nK, nF] row-major for 1D S(k, f) rendering
    const normValues = new Float64Array(nK * nF);
    const extrema = minMaxFinite(vals);
    const maxV = extrema && extrema.max > 0 ? extrema.max : 1;
    for (let ik = 0; ik < nK; ik++) {
      for (let jf = 0; jf < nF; jf++) {
        const srcIdx = kMatchesRows ? ik * nF + jf : jf * nK + ik;
        normValues[ik * nF + jf] = Math.max(0, (vals[srcIdx] ?? 0) / maxV);
      }
    }

    return {
      grid2D: null,
      points1D,
      heatmap1D: {
        kAxisRadPerUm,
        freqAxisGHz,
        values: normValues,
        nK,
        nF,
        label: dataset.label,
      },
      modeSlice2D,
    };
  }

  // Case D: explicit 1D simulated point array
  if (Array.isArray(raw.points1D) && raw.points1D.length > 0) {
    return {
      grid2D: null,
      points1D: [...raw.points1D],
      heatmap1D: null,
      modeSlice2D,
    };
  }

  return { grid2D: null, points1D: [], heatmap1D: null, modeSlice2D };
}

export interface ResolveDispersionBundleInput {
  readonly activeSource: AnalysisSource | null;
  readonly activeDerivedDatasetId: string | null;
  readonly registry: DerivedDatasetRegistry;
  readonly material: DispersionMaterialConfig;
  readonly uiRegime: DispersionUiRegime;
  readonly analyticOverlayEnabled: boolean;
  readonly showPssw: boolean;
  readonly f0GHz: number | null;
  readonly pathKind: DispersionPathKind;
  readonly angleDeg: number;
  readonly surfaceGridSize?: number;
  readonly ifcGridSize?: number;
}

/**
 * Resolves the active 3D surface grid, zoomed 2D IFC grid, caustics, non-reciprocity,
 * 1D cut path, and Decision 2B `ANALYTIC MODEL` provenance for `analysis.dispersion`.
 */
export function resolveDispersionBundle(
  input: ResolveDispersionBundleInput,
): ResolvedDispersionBundle {
  const physicsRegime = toPhysicsDispersionRegime(input.uiRegime, input.material.theta_H_deg);
  const availableDerivedDatasets = input.registry.listForModule(
    "analysis.dispersion",
    input.activeSource?.id,
  );
  // Also allow source-independent derived datasets if activeSource has none directly
  const allDispersionDerived =
    availableDerivedDatasets.length > 0
      ? availableDerivedDatasets
      : input.registry.listForModule("analysis.dispersion");

  let activeDerivedDataset: DerivedDataset | null = null;
  if (input.activeDerivedDatasetId) {
    const direct = input.registry.get(input.activeDerivedDatasetId);
    if (direct && direct.compatibleModules.includes("analysis.dispersion")) {
      activeDerivedDataset = direct;
    }
  }
  if (!activeDerivedDataset && allDispersionDerived.length > 0) {
    // Prefer 2D/3D dispersion grids over 1D cuts
    activeDerivedDataset =
      allDispersionDerived.find(
        (d) => d.datasetKind === "dsf_3d" || d.datasetKind === "dispersion_2d_ifc",
      ) ?? allDispersionDerived[allDispersionDerived.length - 1] ?? null;
  }

  const derivedPayload = activeDerivedDataset
    ? input.registry.getPayload(activeDerivedDataset.payloadLeaseId)
    : undefined;

  const parsed = parseDerivedDispersionPayload(
    activeDerivedDataset,
    derivedPayload,
    input.material,
    physicsRegime,
  );

  const surfaceN = input.surfaceGridSize ?? 36;
  const ifcN = input.ifcGridSize ?? 44;

  const analyticSurfaceGrid = buildDispersionGrid2D(
    input.material,
    physicsRegime,
    surfaceN,
    { includePssw: input.showPssw },
  );
  const analyticIfcGrid = buildDispersionGrid2D(
    input.material,
    physicsRegime,
    ifcN,
    { useRoiBounds: true, includePssw: input.showPssw },
  );

  const hasSimulated2DGrid = parsed.grid2D !== null;
  const surfaceGrid = parsed.grid2D ?? analyticSurfaceGrid;
  const ifcGrid = parsed.grid2D ?? analyticIfcGrid;
  const isAnalyticModel = !hasSimulated2DGrid;
  const analyticVisible = isAnalyticModel ? input.analyticOverlayEnabled : input.analyticOverlayEnabled;

  const fKittelGHz = evalKalinikosSlavinFreqGHz(0, 0, input.material, 0, physicsRegime);
  const defaultF0GHz =
    hasSimulated2DGrid
      ? 0.5 * (surfaceGrid.fMinGHz + surfaceGrid.fMaxGHz)
      : physicsRegime === "dipolar_saddle"
        ? fKittelGHz + 0.35
        : fKittelGHz + 0.25 * Math.max(0.5, surfaceGrid.fMaxGHz - surfaceGrid.fMinGHz);

  const clampedF0 =
    input.f0GHz != null && Number.isFinite(input.f0GHz)
      ? Math.max(ifcGrid.fMinGHz, Math.min(ifcGrid.fMaxGHz, input.f0GHz))
      : Math.max(ifcGrid.fMinGHz, Math.min(ifcGrid.fMaxGHz, defaultF0GHz));

  // Build 7 evenly distributed contour levels across the IFC grid range
  const levelCount = 7;
  const levels: number[] = [];
  const fSpan = Math.max(1e-3, ifcGrid.fMaxGHz - ifcGrid.fMinGHz);
  for (let i = 1; i <= levelCount; i++) {
    levels.push(ifcGrid.fMinGHz + (i / (levelCount + 1)) * fSpan);
  }
  const contours = extractIsoFrequencyContours(ifcGrid, levels);
  const activeF0Contour = extractIsoFrequencyContours(ifcGrid, [clampedF0])[0] ?? {
    levelGHz: clampedF0,
    segments: [],
  };
  const caustics = detectCaustics(ifcGrid, clampedF0);
  const nonReciprocity = computeNonReciprocityShift(ifcGrid);
  const path1D = extractDispersionPath1D(
    surfaceGrid,
    input.pathKind,
    input.angleDeg,
    96,
  );

  const provenanceBadge = hasSimulated2DGrid
    ? "SIMULATED 2D"
    : parsed.points1D.length > 0
      ? "ANALYTIC MODEL + 1D SIM"
      : "ANALYTIC MODEL";

  const provenanceSummary = hasSimulated2DGrid
    ? `2D simulated dispersion grid (${activeDerivedDataset?.label ?? "derived"})`
    : parsed.points1D.length > 0
      ? `Kalinikos–Slavin + DMI analytic surface with ${parsed.points1D.length} projected 1D simulated points`
      : "Kalinikos–Slavin + DMI analytic dispersion model from known material parameters";

  return {
    uiRegime: input.uiRegime,
    physicsRegime,
    surfaceGrid,
    ifcGrid,
    isAnalyticModel,
    analyticVisible,
    provenanceBadge,
    provenanceSummary,
    activeDerivedDataset,
    availableDerivedDatasets: allDispersionDerived,
    simulated1DPoints: parsed.points1D,
    simulated1DHeatmap: parsed.heatmap1D,
    simulatedModeSlice2D: parsed.modeSlice2D,
    hasSimulated2DGrid,
    hasSimulatedSpatialMode: parsed.modeSlice2D !== null,
    fMinGHz: surfaceGrid.fMinGHz,
    fMaxGHz: surfaceGrid.fMaxGHz,
    defaultF0GHz: clampedF0,
    fKittelGHz,
    contours,
    activeF0Contour,
    caustics,
    nonReciprocity,
    path1D,
  };
}

export interface HandleDispersionPointPickResult {
  readonly selectedPoint: DispersionSelectedPoint;
  readonly triggeredAnalyticNotice: boolean;
  readonly loadedSimulatedFieldRef: ActiveResultFieldRef | null;
}

/**
 * Review Focus #4 & Decision 2B:
 * Handles clicking a `(kz, ky)` point on the 3D dispersion surface or 2D IFC canvas.
 * - Always keeps the analytic `k*` marker interactive and computes smooth `v_g`, `psi`, `kappa_IFC`.
 * - If a simulated spatial eigenmode slice exists, loads it into `analysisContextStore`.
 * - If analytic-only (no simulated spatial eigenmode), invokes `setAnalyticOnlyNotice(true, ...)`
 *   gracefully without throwing or fabricating a fake field.
 */
export function handleDispersionPointPick(
  kzRadPerUm: number,
  kyRadPerUm: number,
  bundle: ResolvedDispersionBundle,
  store: AnalysisContextStore,
): HandleDispersionPointPickResult {
  const grad = evalDispersionGradAndVg(
    kzRadPerUm,
    kyRadPerUm,
    bundle.ifcGrid.params,
    bundle.physicsRegime,
    0,
  );
  const freqGHz = Number.isFinite(grad.freqGHz) ? grad.freqGHz : bundle.defaultF0GHz;

  store.patchFocus({
    frequencyHz: freqGHz * 1e9,
    kRadPerM: [kzRadPerUm * 1e6, kyRadPerUm * 1e6],
  });

  if (bundle.hasSimulatedSpatialMode && bundle.simulatedModeSlice2D) {
    const activeSource = store.get().activeSource;
    const fieldRef: ActiveResultFieldRef = {
      id: `dispersion-mode:${kzRadPerUm.toFixed(2)}:${kyRadPerUm.toFixed(2)}:${freqGHz.toFixed(3)}`,
      sourceId: activeSource?.id ?? bundle.activeDerivedDataset?.parentSourceId ?? "derived",
      sourceKind: "trajectory-mode-slice",
      discretization: "trajectory",
      label: `Mode (${formatScientificNumber(kzRadPerUm, 2)}, ${formatScientificNumber(kyRadPerUm, 2)}) rad/μm · ${formatScientificNumber(freqGHz, 2, "GHz")}`,
      frequencyHz: freqGHz * 1e9,
      kVectorRadPerM: [0, kyRadPerUm * 1e6, kzRadPerUm * 1e6],
      modeSlice2D: bundle.simulatedModeSlice2D,
      representation: "amplitude",
      showNodes: true,
      showArrows: false,
      plane: "xy",
      sliceFraction: 0.5,
    };
    store.setActiveResultFieldRef(fieldRef);
    return {
      selectedPoint: {
        kzRadPerUm,
        kyRadPerUm,
        freqGHz,
        isAnalyticOnly: false,
        grad,
      },
      triggeredAnalyticNotice: false,
      loadedSimulatedFieldRef: fieldRef,
    };
  }

  // Analytic-only point: set explicit non-blocking notice without crashing Canvas2D
  store.setAnalyticOnlyNotice(true, DEFAULT_ANALYTIC_ONLY_NOTICE_MESSAGE);
  return {
    selectedPoint: {
      kzRadPerUm,
      kyRadPerUm,
      freqGHz,
      isAnalyticOnly: true,
      grad,
    },
    triggeredAnalyticNotice: true,
    loadedSimulatedFieldRef: null,
  };
}

// ============================================================================
// Pure Z-sorted Canvas2D 3D Projection Geometry (0 WebGL contexts)
// ============================================================================

export interface Projected2DPoint {
  readonly x: number;
  readonly y: number;
  readonly depth: number;
}

export interface ProjectedSurfaceQuad {
  readonly pts: readonly [Projected2DPoint, Projected2DPoint, Projected2DPoint, Projected2DPoint];
  readonly depth: number;
  readonly normFreq: number;
  readonly kzCenter: number;
  readonly kyCenter: number;
  readonly freqCenterGHz: number;
  readonly isPssw: boolean;
}

export interface Dispersion3DCamera {
  readonly azimuthDeg: number;
  readonly elevationDeg: number;
  readonly zoom: number;
}

export interface ProjectedDispersion3DScene {
  readonly quads: readonly ProjectedSurfaceQuad[];
  readonly baseIfcSegments: readonly {
    readonly a: Projected2DPoint;
    readonly b: Projected2DPoint;
    readonly isActiveF0: boolean;
  }[];
  readonly roiBoxCorners: readonly Projected2DPoint[];
  readonly f0PlaneCorners: readonly Projected2DPoint[];
  readonly f0SurfaceContour: readonly {
    readonly a: Projected2DPoint;
    readonly b: Projected2DPoint;
  }[];
  readonly overlaid1DPoints: readonly {
    readonly pt: Projected2DPoint;
    readonly source: Dispersion1DSimulatedPoint;
  }[];
  readonly selectedMarker: Projected2DPoint | null;
  readonly axes: {
    readonly origin: Projected2DPoint;
    readonly kzEnd: Projected2DPoint;
    readonly kyEnd: Projected2DPoint;
    readonly fEnd: Projected2DPoint;
  };
}

/** Projects normalized 3D coordinates `(nx, ny, nz)` in `[-1, 1]` onto 2D viewport `(x, y, depth)`. */
export function projectNormalized3D(
  nx: number,
  ny: number,
  nz: number,
  width: number,
  height: number,
  camera: Dispersion3DCamera,
): Projected2DPoint {
  const az = (camera.azimuthDeg * Math.PI) / 180;
  const el = (camera.elevationDeg * Math.PI) / 180;
  const cosAz = Math.cos(az);
  const sinAz = Math.sin(az);
  const cosEl = Math.cos(el);
  const sinEl = Math.sin(el);

  // Rotate around vertical frequency axis (nz) by azimuth, then tilt by elevation
  const x1 = nx * cosAz - ny * sinAz;
  const y1 = nx * sinAz + ny * cosAz;
  const z2 = nz * cosEl + y1 * sinEl;
  const depth = y1 * cosEl - nz * sinEl;

  const persp = 3.6 / Math.max(1.2, 3.6 - depth * 0.55);
  const scale = Math.min(width, height) * 0.34 * Math.max(0.5, Math.min(2.4, camera.zoom));
  return {
    x: width * 0.5 + x1 * scale * persp,
    y: height * 0.54 - z2 * scale * persp,
    depth,
  };
}

/**
 * Builds the painter's-algorithm Z-sorted Canvas2D 3D scene for `Dispersion3DCanvas`.
 * Pure & deterministic so it can be verified directly in Node unit tests.
 */
export function buildDispersion3DScene(
  bundle: ResolvedDispersionBundle,
  width: number,
  height: number,
  camera: Dispersion3DCamera,
  options: {
    readonly showPssw: boolean;
    readonly showBaseIfcs: boolean;
    readonly f0GHz: number;
    readonly selectedPoint: DispersionSelectedPoint | null;
  },
): ProjectedDispersion3DScene {
  const grid = bundle.surfaceGrid;
  const nKz = grid.nKz;
  const nKy = grid.nKy;
  const kzSpan = Math.max(1e-6, grid.kzMaxRadPerUm - grid.kzMinRadPerUm);
  const kySpan = Math.max(1e-6, grid.kyMaxRadPerUm - grid.kyMinRadPerUm);
  const fMin = grid.fMinGHz;
  const fSpan = Math.max(0.1, grid.fMaxGHz - grid.fMinGHz);

  const normKz = (kz: number) => ((kz - grid.kzMinRadPerUm) / kzSpan) * 2 - 1;
  const normKy = (ky: number) => ((ky - grid.kyMinRadPerUm) / kySpan) * 2 - 1;
  const normF = (f: number) => ((f - fMin) / fSpan) * 1.45 - 0.55;
  const baseZ = -0.78;

  const projectVertex = (kz: number, ky: number, zNorm: number) =>
    projectNormalized3D(normKz(kz), normKy(ky), zNorm, width, height, camera);

  // Project fundamental surface mesh vertices
  const projectedVerts: Projected2DPoint[] = new Array(nKz * nKy);
  for (let j = 0; j < nKy; j++) {
    const ky = grid.kyAxisRadPerUm[j]!;
    const row = j * nKz;
    for (let i = 0; i < nKz; i++) {
      const kz = grid.kzAxisRadPerUm[i]!;
      const f = grid.freqGHz[row + i]!;
      projectedVerts[row + i] = projectVertex(kz, ky, normF(f));
    }
  }

  const quads: ProjectedSurfaceQuad[] = [];
  for (let j = 0; j < nKy - 1; j++) {
    const row0 = j * nKz;
    const row1 = (j + 1) * nKz;
    const kyCenter = 0.5 * (grid.kyAxisRadPerUm[j]! + grid.kyAxisRadPerUm[j + 1]!);
    for (let i = 0; i < nKz - 1; i++) {
      const p00 = projectedVerts[row0 + i]!;
      const p10 = projectedVerts[row0 + i + 1]!;
      const p11 = projectedVerts[row1 + i + 1]!;
      const p01 = projectedVerts[row1 + i]!;
      const fAvg =
        0.25 *
        (grid.freqGHz[row0 + i]! +
          grid.freqGHz[row0 + i + 1]! +
          grid.freqGHz[row1 + i + 1]! +
          grid.freqGHz[row1 + i]!);
      quads.push({
        pts: [p00, p10, p11, p01],
        depth: 0.25 * (p00.depth + p10.depth + p11.depth + p01.depth),
        normFreq: Math.max(0, Math.min(1, (fAvg - fMin) / fSpan)),
        kzCenter: 0.5 * (grid.kzAxisRadPerUm[i]! + grid.kzAxisRadPerUm[i + 1]!),
        kyCenter,
        freqCenterGHz: fAvg,
        isPssw: false,
      });
    }
  }

  // Optional PSSW n=1 subband surface
  if (options.showPssw && grid.psswFreqGHz && grid.psswFreqGHz.length === nKz * nKy) {
    const psswVerts: Projected2DPoint[] = new Array(nKz * nKy);
    for (let j = 0; j < nKy; j++) {
      const ky = grid.kyAxisRadPerUm[j]!;
      const row = j * nKz;
      for (let i = 0; i < nKz; i++) {
        const kz = grid.kzAxisRadPerUm[i]!;
        const f1 = grid.psswFreqGHz[row + i]!;
        psswVerts[row + i] = projectVertex(kz, ky, normF(f1));
      }
    }
    for (let j = 0; j < nKy - 1; j++) {
      const row0 = j * nKz;
      const row1 = (j + 1) * nKz;
      const kyCenter = 0.5 * (grid.kyAxisRadPerUm[j]! + grid.kyAxisRadPerUm[j + 1]!);
      for (let i = 0; i < nKz - 1; i++) {
        const p00 = psswVerts[row0 + i]!;
        const p10 = psswVerts[row0 + i + 1]!;
        const p11 = psswVerts[row1 + i + 1]!;
        const p01 = psswVerts[row1 + i]!;
        const fAvg =
          0.25 *
          (grid.psswFreqGHz[row0 + i]! +
            grid.psswFreqGHz[row0 + i + 1]! +
            grid.psswFreqGHz[row1 + i + 1]! +
            grid.psswFreqGHz[row1 + i]!);
        quads.push({
          pts: [p00, p10, p11, p01],
          depth: 0.25 * (p00.depth + p10.depth + p11.depth + p01.depth),
          normFreq: Math.max(0, Math.min(1, (fAvg - fMin) / fSpan)),
          kzCenter: 0.5 * (grid.kzAxisRadPerUm[i]! + grid.kzAxisRadPerUm[i + 1]!),
          kyCenter,
          freqCenterGHz: fAvg,
          isPssw: true,
        });
      }
    }
  }

  // Painter's algorithm: back-to-front by ascending depth
  quads.sort((a, b) => a.depth - b.depth);

  // Projected base IFCs on z = baseZ
  const baseIfcSegments: { a: Projected2DPoint; b: Projected2DPoint; isActiveF0: boolean }[] = [];
  if (options.showBaseIfcs) {
    const surfaceLevels = bundle.contours.map((c) => c.levelGHz);
    const baseContours = extractIsoFrequencyContours(grid, surfaceLevels);
    for (const contour of baseContours) {
      for (const seg of contour.segments) {
        baseIfcSegments.push({
          a: projectVertex(seg.a[0], seg.a[1], baseZ),
          b: projectVertex(seg.b[0], seg.b[1], baseZ),
          isActiveF0: false,
        });
      }
    }
    const f0OnSurface = extractIsoFrequencyContours(grid, [options.f0GHz])[0];
    if (f0OnSurface) {
      for (const seg of f0OnSurface.segments) {
        baseIfcSegments.push({
          a: projectVertex(seg.a[0], seg.a[1], baseZ),
          b: projectVertex(seg.b[0], seg.b[1], baseZ),
          isActiveF0: true,
        });
      }
    }
  }

  const f0NormZ = normF(options.f0GHz);
  const f0OnSurface = extractIsoFrequencyContours(grid, [options.f0GHz])[0];
  const f0SurfaceContour = (f0OnSurface?.segments ?? []).map((seg) => ({
    a: projectVertex(seg.a[0], seg.a[1], f0NormZ),
    b: projectVertex(seg.b[0], seg.b[1], f0NormZ),
  }));

  const cfg = getDispersionRegimeConfig(bundle.physicsRegime);
  const rKz = Math.min(Math.abs(grid.kzMaxRadPerUm), cfg.roiKzRadPerUm);
  const rKy = Math.min(Math.abs(grid.kyMaxRadPerUm), cfg.roiKyRadPerUm);
  const roiBoxCorners = [
    projectVertex(-rKz, -rKy, baseZ),
    projectVertex(rKz, -rKy, baseZ),
    projectVertex(rKz, rKy, baseZ),
    projectVertex(-rKz, rKy, baseZ),
  ];

  const f0PlaneCorners = [
    projectNormalized3D(-1, -1, f0NormZ, width, height, camera),
    projectNormalized3D(1, -1, f0NormZ, width, height, camera),
    projectNormalized3D(1, 1, f0NormZ, width, height, camera),
    projectNormalized3D(-1, 1, f0NormZ, width, height, camera),
  ];

  const overlaid1DPoints = bundle.simulated1DPoints.map((source) => ({
    pt: projectVertex(source.kzRadPerUm, source.kyRadPerUm, normF(source.freqGHz)),
    source,
  }));

  const selectedMarker = options.selectedPoint
    ? projectVertex(
        options.selectedPoint.kzRadPerUm,
        options.selectedPoint.kyRadPerUm,
        normF(options.selectedPoint.freqGHz),
      )
    : null;

  return {
    quads,
    baseIfcSegments,
    roiBoxCorners,
    f0PlaneCorners,
    f0SurfaceContour,
    overlaid1DPoints,
    selectedMarker,
    axes: {
      origin: projectNormalized3D(-1, -1, baseZ, width, height, camera),
      kzEnd: projectNormalized3D(1.08, -1, baseZ, width, height, camera),
      kyEnd: projectNormalized3D(-1, 1.08, baseZ, width, height, camera),
      fEnd: projectNormalized3D(-1, -1, 0.98, width, height, camera),
    },
  };
}

/** Generates a reproducible Python script for the active Kalinikos–Slavin + DMI configuration. */
export function generateDispersionPythonSnippet(
  material: DispersionMaterialConfig,
  uiRegime: DispersionUiRegime,
  f0GHz: number,
  pathKind: DispersionPathKind,
): string {
  const gamma = material.gamma ?? DEFAULT_GAMMA_GHZ_PER_T;
  return [
    "# Fullmag Analyze Studio — Kalinikos-Slavin + DMI Dispersion Reproduction",
    "import numpy as np",
    "",
    `Ms = ${material.Ms}  # A/m`,
    `Aex = ${material.Aex}  # J/m`,
    `H0_mT = ${material.H0_mT}  # mT`,
    `d_nm = ${material.d_nm}  # nm`,
    `D_int_mJpm2 = ${material.D_int_mJpm2}  # mJ/m^2`,
    `alpha = ${material.alpha}`,
    `gamma_GHz_T = ${gamma}`,
    `theta_H_deg = ${material.theta_H_deg}`,
    `regime = "${uiRegime}"`,
    `f0_GHz = ${f0GHz.toFixed(4)}`,
    `cut_path = "${pathKind}"`,
    "",
    "mu0 = 4e-7 * np.pi",
    "wM = gamma_GHz_T * mu0 * Ms",
    "alpha_ex = 2 * Aex / (mu0 * Ms**2)",
    "d_m = d_nm * 1e-9",
    "kz = np.linspace(-30.0, 30.0, 121) * 1e6",
    "ky = np.linspace(-4.5, 4.5, 121) * 1e6",
    "KZ, KY = np.meshgrid(kz, ky)",
    "K = np.hypot(KZ, KY)",
    "KD = K * d_m",
    "P00 = np.where(KD < 1e-5, 0.5 * KD, 1.0 - (1.0 - np.exp(-KD)) / np.maximum(KD, 1e-12))",
    "Om = gamma_GHz_T * (H0_mT * 1e-3) + wM * alpha_ex * K**2",
    "cos2 = np.where(K > 0, (KZ / np.maximum(K, 1e-12))**2, 0.0)",
    "sin2 = np.where(K > 0, (KY / np.maximum(K, 1e-12))**2, 0.0)",
    "f_GHz = np.sqrt(np.maximum(1e-4, Om * (Om + wM * (1.0 - P00 * cos2)) + 0.25 * wM**2 * (1.0 - np.exp(-2 * KD)) * sin2))",
    "f_GHz = f_GHz + (gamma_GHz_T * 2.0 * (D_int_mJpm2 * 1e-3) / Ms) * KY",
    'print(f"Kittel f(0) = {f_GHz[60, 60]:.3f} GHz, max = {f_GHz.max():.3f} GHz")',
  ].join("\n");
}
