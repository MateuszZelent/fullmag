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
  DEFAULT_SAF_PARAMS,
  detectCaustics,
  evalDispersionFreqGHz,
  evalGridGradAndVg,
  extractDispersionPath1D,
  extractIsoFrequencyContours,
  getDispersionModelMetadata,
  getDispersionRegimeConfig,
  solveSafEquilibriumAngles,
  solveSmitBeljersEquilibrium,
  type CausticDetectionResult,
  type DispersionGradAndVg,
  type DispersionGrid2D,
  type DispersionModelId,
  type DispersionModelMetadata,
  type DispersionPath1DResult,
  type DispersionPathKind,
  type DispersionRegime,
  type IsoFrequencyContourLevel,
  type MagnonicsMaterialParams,
  type NonReciprocityShiftResult,
  type SafBilayerParams,
  type SafEquilibriumState,
  type SmitBeljersEquilibrium,
  type SurfacePinningMode,
} from "@/shared/domain/analysis/magnonicsPhysics";
import type {
  TrajectoryModeSlice2D,
  TrajectoryPostprocessResult,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";

export type DispersionUiRegime = "dipolar_de_bv" | "exchange_wide" | "oop_fvmsw";
export type DispersionMaterialPresetId = "permalloy" | "yig" | "cofeb" | "cofeb_sp4" | "saf_cofeb_ru";

export interface DispersionMaterialConfig extends MagnonicsMaterialParams {
  model: DispersionModelId;
  /** External field polar angle from film plane in degrees (0 = in-plane, 90 = out-of-plane). */
  theta_H_deg: number;
  Hk_inplane_mT: number;
  Ku_perp_kJpm3: number;
  D_bulk_mJpm2: number;
  pinningMode: SurfacePinningMode;
  Ks_surf_mJpm2: number;
  subbandIndex: number;
  matrixModeCount: number;
  saf: SafBilayerParams;
}

export const DEFAULT_DISPERSION_MATERIAL: Readonly<DispersionMaterialConfig> = Object.freeze({
  ...DEFAULT_PERMALLOY_PARAMS,
  model: "ks_diagonal",
  gamma: DEFAULT_GAMMA_GHZ_PER_T,
  theta_H_deg: 0,
  Hk_inplane_mT: 0,
  Ku_perp_kJpm3: 0,
  D_bulk_mJpm2: 0,
  pinningMode: "unpinned",
  Ks_surf_mJpm2: 0,
  subbandIndex: 0,
  matrixModeCount: 4,
  saf: { ...DEFAULT_SAF_PARAMS },
});

export interface DispersionMaterialPreset {
  readonly id: DispersionMaterialPresetId;
  readonly label: string;
  readonly description: string;
  readonly patch: Partial<DispersionMaterialConfig>;
}

export const DISPERSION_MATERIAL_PRESETS: readonly DispersionMaterialPreset[] = Object.freeze([
  {
    id: "permalloy",
    label: "Permalloy (Ni₈₀Fe₂₀) — 50 nm",
    description: "Standard metallic thin film: M_s=800 kA/m, A_ex=13 pJ/m, α=0.008",
    patch: {
      Ms: 800e3,
      Aex: 13e-12,
      gamma: DEFAULT_GAMMA_GHZ_PER_T,
      H0_mT: 220,
      d_nm: 50,
      D_int_mJpm2: 0,
      D_bulk_mJpm2: 0,
      Hk_inplane_mT: 0,
      Ku_perp_kJpm3: 0,
      alpha: 0.008,
    },
  },
  {
    id: "yig",
    label: "YIG (Y₃Fe₅O₁₂) — 100 nm",
    description: "Ultra-low damping ferrimagnet: M_s=140 kA/m, A_ex=3.7 pJ/m, α=0.0002",
    patch: {
      Ms: 140e3,
      Aex: 3.7e-12,
      gamma: 28.0,
      H0_mT: 150,
      d_nm: 100,
      D_int_mJpm2: 0,
      D_bulk_mJpm2: 0,
      Hk_inplane_mT: 0,
      Ku_perp_kJpm3: 0,
      alpha: 0.0002,
    },
  },
  {
    id: "cofeb",
    label: "Pt/CoFeB — 20 nm (Chiral DMI + PMA)",
    description: "Heavy-metal interface with Néel DMI: M_s=1200 kA/m, D_int=1.2 mJ/m², K_u=350 kJ/m³",
    patch: {
      Ms: 1200e3,
      Aex: 15e-12,
      gamma: 29.0,
      H0_mT: 200,
      d_nm: 20,
      D_int_mJpm2: 1.2,
      D_bulk_mJpm2: 0,
      Hk_inplane_mT: 0,
      Ku_perp_kJpm3: 350,
      alpha: 0.006,
    },
  },
  {
    id: "cofeb_sp4",
    label: "CoFeB 1.7 nm (SP4, 25 mT, PMA)",
    description: "Finite thin film benchmark: M_s=521 kA/m, A_ex=15 pJ/m, K_u1=161.95 kJ/m³, B=25 mT",
    patch: {
      model: "ks_diagonal",
      Ms: 521e3,
      Aex: 15e-12,
      gamma: 28.0033,
      H0_mT: 25,
      theta_H_deg: 0,
      d_nm: 1.7,
      D_int_mJpm2: 0,
      D_bulk_mJpm2: 0,
      Hk_inplane_mT: 0,
      Ku_perp_kJpm3: 161.95,
      alpha: 0.004,
    },
  },
  {
    id: "saf_cofeb_ru",
    label: "CoFeB(15 nm)/Ru(1 nm)/CoFeB(15 nm) SAF",
    description: "Gallardo (2019) antiferromagnetic bilayer: J₁=−1.5 mJ/m², giant dipolar nonreciprocity",
    patch: {
      model: "saf_bilayer",
      Ms: 1200e3,
      Aex: 15e-12,
      gamma: DEFAULT_GAMMA_GHZ_PER_T,
      H0_mT: 0,
      theta_H_deg: 0,
      d_nm: 15,
      D_int_mJpm2: 0,
      D_bulk_mJpm2: 0,
      Hk_inplane_mT: 5,
      Ku_perp_kJpm3: 0,
      alpha: 0.005,
      saf: { ...DEFAULT_SAF_PARAMS },
    },
  },
]);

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
  readonly modelMeta: DispersionModelMetadata;
  readonly equilibrium: SmitBeljersEquilibrium;
  readonly safEquilibrium: SafEquilibriumState | null;
  readonly secondaryBranchLabel: string;
  readonly surfaceGrid: DispersionGrid2D;
  readonly ifcGrid: DispersionGrid2D;
  readonly isAnalyticModel: boolean;
  readonly analyticVisible: boolean;
  readonly provenanceBadge:
    | "ANALYTIC MODEL"
    | "SIMULATED 2D"
    | "ANALYTIC MODEL + 1D SIM"
    | "SIMULATED FEM + KS";
  readonly provenanceSummary: string;
  readonly activeDerivedDataset: DerivedDataset | null;
  readonly availableDerivedDatasets: readonly DerivedDataset[];
  readonly simulated1DPoints: readonly Dispersion1DSimulatedPoint[];
  readonly simulated1DHeatmap: Dispersion1DHeatmapData | null;
  readonly simulatedModeSlice2D: TrajectoryModeSlice2D | null;
  readonly hasSimulated2DGrid: boolean;
  readonly hasSimulatedFourierSpectrum: boolean;
  readonly simulatedFourierModeCount: number;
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
  // Continuous Smit–Beljers tilt handles oblique 0° < theta_H < 89.5° without artificial jumps;
  // pure OOP FVMSW activates when explicitly selected or at theta_H >= 89.5°.
  if (uiRegime === "oop_fvmsw" || thetaHDeg >= 89.5) {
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
  readonly nativeFourierHeatmap?: Dispersion1DHeatmapData | null;
  readonly nativeFourierPoints?: readonly Dispersion1DSimulatedPoint[];
  readonly nativeFourierModeCount?: number | null;
}

function isSyntheticPayload(payload: unknown): boolean {
  if (!payload || typeof payload !== "object") return false;
  const rec = payload as { synthetic_fallback?: unknown; isSynthetic?: unknown };
  return rec.synthetic_fallback === true || rec.isSynthetic === true;
}

/**
 * Resolves the active 3D surface grid, zoomed 2D IFC grid, caustics, non-reciprocity,
 * 1D cut path, and Decision 2B `ANALYTIC MODEL` provenance for `analysis.dispersion`.
 */
export function resolveDispersionBundle(
  input: ResolveDispersionBundleInput,
): ResolvedDispersionBundle {
  const physicsRegime = toPhysicsDispersionRegime(input.uiRegime, input.material.theta_H_deg);
  const activeSourceId = input.activeSource?.id;
  // Strictly enforce source ownership whenever an activeSource is selected, and never admit synthetic fallback previews as SIMULATED.
  const rawModuleDatasets =
    activeSourceId !== undefined
      ? input.registry.listForModule("analysis.dispersion", activeSourceId)
      : input.registry.listForModule("analysis.dispersion");
  const allDispersionDerived = rawModuleDatasets.filter((d) => {
    if (d.isSynthetic === true) return false;
    const payload = input.registry.getPayload(d.payloadLeaseId);
    return !isSyntheticPayload(payload);
  });

  let activeDerivedDataset: DerivedDataset | null = null;
  if (input.activeDerivedDatasetId) {
    const direct = input.registry.get(input.activeDerivedDatasetId);
    const matchesSource =
      activeSourceId === undefined || direct?.parentSourceId === activeSourceId;
    if (
      direct &&
      matchesSource &&
      direct.isSynthetic !== true &&
      direct.compatibleModules.includes("analysis.dispersion") &&
      !isSyntheticPayload(input.registry.getPayload(direct.payloadLeaseId))
    ) {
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

  const modelMeta = getDispersionModelMetadata(input.material.model);
  const effectiveThetaH = physicsRegime === "oop_fvmsw" ? 90 : input.material.theta_H_deg;
  const equilibrium = solveSmitBeljersEquilibrium(
    input.material.H0_mT,
    effectiveThetaH,
    input.material.Ms,
    input.material.Ku_perp_kJpm3 ?? 0,
    input.material.Hk_inplane_mT ?? 0,
  );
  const safParams = { ...DEFAULT_SAF_PARAMS, ...(input.material.saf ?? {}) };
  const safEquilibrium =
    input.material.model === "saf_bilayer"
      ? solveSafEquilibriumAngles(
          input.material.H0_mT,
          input.material.Ms,
          input.material.d_nm,
          safParams.Ms2,
          safParams.d2_nm,
          safParams.J1_mJpm2,
          safParams.J2_mJpm2,
          input.material.Hk_inplane_mT ?? 0,
          safParams.Hk2_mT,
        )
      : null;

  const baseN = Math.max(0, Math.round(input.material.subbandIndex ?? 0));
  const secondaryBranchLabel =
    input.material.model === "saf_bilayer"
      ? safParams.branch === "optical"
        ? "Acoustic Branch"
        : "Optical Branch"
      : input.material.model === "ks_matrix"
        ? `Hybridized n=${baseN + 1}`
        : `PSSW n=${baseN + 1}`;

  const fKittelGHz = evalDispersionFreqGHz(0, 0, input.material, 0, physicsRegime);
  const defaultF0GHz =
    hasSimulated2DGrid
      ? 0.5 * (surfaceGrid.fMinGHz + surfaceGrid.fMaxGHz)
      : physicsRegime === "dipolar_saddle"
        ? Math.min(surfaceGrid.fMaxGHz - 0.05, Math.max(surfaceGrid.fMinGHz + 0.05, fKittelGHz + 0.35))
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

  const effectivePoints1D =
    parsed.points1D.length > 0
      ? parsed.points1D
      : input.nativeFourierPoints
        ? [...input.nativeFourierPoints]
        : [];
  const effectiveHeatmap1D = parsed.heatmap1D ?? input.nativeFourierHeatmap ?? null;
  const simulatedFourierModeCount =
    typeof input.nativeFourierModeCount === "number" && input.nativeFourierModeCount > 0
      ? input.nativeFourierModeCount
      : 0;
  const hasSimulatedFourierSpectrum =
    !hasSimulated2DGrid && simulatedFourierModeCount > 0 && effectiveHeatmap1D !== null;

  const provenanceBadge = hasSimulated2DGrid
    ? "SIMULATED 2D"
    : hasSimulatedFourierSpectrum
      ? "SIMULATED FEM + KS"
      : effectivePoints1D.length > 0
        ? "ANALYTIC MODEL + 1D SIM"
        : "ANALYTIC MODEL";

  const provenanceSummary = hasSimulated2DGrid
    ? `2D simulated dispersion grid (${activeDerivedDataset?.label ?? "derived"})`
    : hasSimulatedFourierSpectrum
      ? `Simulated FEM Fourier spectrum (${simulatedFourierModeCount} modes) with ${modelMeta.name} analytic overlay`
      : effectivePoints1D.length > 0
        ? `${modelMeta.name} analytic surface with ${effectivePoints1D.length} simulated dispersion modes`
        : `${modelMeta.name} analytic dispersion model`;

  return {
    uiRegime: input.uiRegime,
    physicsRegime,
    modelMeta,
    equilibrium,
    safEquilibrium,
    secondaryBranchLabel,
    surfaceGrid,
    ifcGrid,
    isAnalyticModel,
    analyticVisible,
    provenanceBadge,
    provenanceSummary,
    activeDerivedDataset,
    availableDerivedDatasets: allDispersionDerived,
    simulated1DPoints: effectivePoints1D,
    simulated1DHeatmap: effectiveHeatmap1D,
    simulatedModeSlice2D: parsed.modeSlice2D,
    hasSimulated2DGrid,
    hasSimulatedFourierSpectrum,
    simulatedFourierModeCount,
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
  const grad = evalGridGradAndVg(bundle.ifcGrid, kzRadPerUm, kyRadPerUm);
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

/** Generates a complete, runnable NumPy Python script matching ALL 6 spin-wave dispersion models & parameters. */
export function generateDispersionPythonSnippet(
  material: DispersionMaterialConfig,
  uiRegime: DispersionUiRegime,
  f0GHz: number,
  pathKind: DispersionPathKind,
): string {
  const gamma = material.gamma ?? DEFAULT_GAMMA_GHZ_PER_T;
  const meta = getDispersionModelMetadata(material.model);
  const physRegime = toPhysicsDispersionRegime(uiRegime, material.theta_H_deg);
  const cfg = getDispersionRegimeConfig(physRegime);
  const effectiveThetaHDeg = physRegime === "oop_fvmsw" ? 90 : material.theta_H_deg;
  const eq = solveSmitBeljersEquilibrium(
    material.H0_mT,
    effectiveThetaHDeg,
    material.Ms,
    material.Ku_perp_kJpm3,
    material.Hk_inplane_mT,
  );

  const header = [
    `# Fullmag Analyze Studio — ${meta.name}`,
    `# Reference: ${meta.citation}`,
    "import numpy as np",
    "",
    `model = "${material.model}"`,
    `Ms = ${material.Ms}  # A/m`,
    `Aex = ${material.Aex}  # J/m`,
    `H0_mT = ${material.H0_mT}  # mT`,
    `Hk_inplane_mT = ${material.Hk_inplane_mT}  # mT`,
    `Ku_perp_kJpm3 = ${material.Ku_perp_kJpm3}  # kJ/m^3`,
    `d_nm = ${material.d_nm}  # nm`,
    `D_int_mJpm2 = ${material.D_int_mJpm2}  # mJ/m^2 (Neel DMI)`,
    `D_bulk_mJpm2 = ${material.D_bulk_mJpm2}  # mJ/m^2 (Bloch DMI)`,
    `pinning = "${material.pinningMode}"`,
    `Ks_surf_mJpm2 = ${material.Ks_surf_mJpm2}  # mJ/m^2`,
    `subband_n = ${material.subbandIndex}`,
    `matrix_modes = ${material.matrixModeCount}`,
    `alpha = ${material.alpha}`,
    `gamma_GHz_T = ${gamma}`,
    `theta_H_deg = ${effectiveThetaHDeg}`,
    `theta_M_deg = ${eq.thetaMDeg.toFixed(6)}  # Smit-Beljers equilibrium`,
    `h_theta_T = ${eq.hTheta_T.toFixed(9)}  # Tangent polar Hessian curvature`,
    `h_phi_T = ${eq.hPhi_T.toFixed(9)}  # Tangent azimuthal Hessian curvature`,
    `mu0Meff_T = ${eq.mu0Meff_T.toFixed(9)}`,
    `regime = "${uiRegime}"`,
    `f0_GHz = ${f0GHz.toFixed(4)}`,
    `cut_path = "${pathKind}"`,
    "",
    "mu0 = 4e-7 * np.pi",
    "d_m = d_nm * 1e-9",
    "wM = gamma_GHz_T * mu0 * Ms",
    "alpha_ex = 2.0 * Aex / (mu0 * Ms**2)",
    "cos_M, sin_M = np.cos(np.deg2rad(theta_M_deg)), np.sin(np.deg2rad(theta_M_deg))",
    `kz = np.linspace(${(-cfg.kzMaxRadPerUm).toFixed(1)}, ${cfg.kzMaxRadPerUm.toFixed(1)}, 41) * 1e6`,
    `ky = np.linspace(${(-cfg.kyMaxRadPerUm).toFixed(1)}, ${cfg.kyMaxRadPerUm.toFixed(1)}, 41) * 1e6`,
    "KZ, KY = np.meshgrid(kz, ky)",
    "K = np.hypot(KZ, KY)",
  ];

  const rwHelper = [
    "",
    "def rado_weertman_mode(k_m, n):",
    "    kd = k_m * d_m",
    "    if pinning == 'unpinned' or (pinning == 'partial' and abs(Ks_surf_mJpm2) < 1e-6):",
    "        kap = n * np.pi / d_m",
    "        if n == 0:",
    "            p = 0.5 * kd if kd < 1e-5 else 1.0 - (1.0 - np.exp(-kd)) / kd",
    "        else:",
    "            frac = (k_m**2) / max(1e-30, k_m**2 + kap**2)",
    "            sgn = 1.0 if n % 2 == 0 else -1.0",
    "            surf = 0.0 if kd < 1e-5 else (2.0 * frac / kd) * (1.0 - sgn * np.exp(-kd))",
    "            p = max(0.0, min(1.0, frac * (1.0 - surf)))",
    "        return kap**2, p",
    "    if pinning == 'pinned':",
    "        m = n + 1",
    "        kap = m * np.pi / d_m",
    "        k2, kt2 = k_m**2, k_m**2 + kap**2",
    "        sgn = 1.0 if m % 2 == 0 else -1.0",
    "        t2 = 0.0 if kd < 1e-9 else (2.0 * k_m * kap**2 / (d_m * kt2**2)) * (1.0 - sgn * np.exp(-kd))",
    "        return kap**2, max(0.0, min(1.0, k2 / kt2 + t2))",
    "    xi = 0.5 * ((Ks_surf_mJpm2 * 1e-3) / max(1e-15, Aex)) * d_m",
    "    is_even = (n % 2 == 0)",
    "    if (n == 0 and xi < 0) or (n == 1 and xi < -1.0):",
    "        lo, hi = 1e-9, max(20.0, abs(xi) + 5.0)",
    "        for _ in range(64):",
    "            mid = 0.5 * (lo + hi)",
    "            val = (mid * np.tanh(mid) + xi) if is_even else (mid / np.tanh(mid) + xi)",
    "            if val < 0: lo = mid",
    "            else: hi = mid",
    "        v = 0.5 * (lo + hi)",
    "        kap = 2.0 * v / d_m",
    "        s = 1.0 if is_even else -1.0",
    "        e2v = np.exp(-2.0 * v)",
    "        n2 = 0.25 * ((1.0 - e2v**2) / kap + 2.0 * s * d_m * e2v)",
    "        phi1 = lambda z: (1.0 - 0.5*z + z*z/6.0) if abs(z) < 1e-5 else (1.0 - np.exp(-z)) / z",
    "        jtri = lambda z: (0.5 - z/6.0 + z*z/24.0) if abs(z) < 1e-4 else (1.0 - phi1(z)) / z",
    "        if kd < 1e-7:",
    "            p = 0.5 * k_m * (((1.0 - e2v) / kap)**2 / n2) if is_even else 0.0",
    "        else:",
    "            if abs(k_m - kap) * d_m > 1e-4:",
    "                i_same = k_m * d_m * (phi1(2*kap*d_m) - phi1((kap + k_m)*d_m)) / (k_m - kap)",
    "            else:",
    "                z = 2.0 * kap * d_m",
    "                j1 = d_m**2 * (1.0 - (1.0 + z) * np.exp(-z)) / (z**2)",
    "                j2 = d_m**3 * (2.0 - (2.0 + 2.0*z + z**2) * np.exp(-z)) / (z**3)",
    "                i_same = k_m * (j1 - 0.5 * (k_m - kap) * j2)",
    "            i_opp = 0.5 * k_m * d_m**2 * np.exp(-kap * d_m) * (jtri((k_m + kap)*d_m) + jtri((k_m - kap)*d_m))",
    "            p = max(0.0, min(1.0, 0.25 * (2.0 * i_same + 2.0 * s * i_opp) / n2))",
    "        return -(kap**2), p",
    "    lo = ((n if xi >= 0 else n - 1) * 0.5 * np.pi) + 1e-9",
    "    hi = (((n + 1) if xi >= 0 else n) * 0.5 * np.pi) - 1e-9",
    "    for _ in range(54):",
    "        mid = 0.5 * (lo + hi)",
    "        val = (mid * np.tan(mid) - xi) if is_even else (-mid / np.tan(mid) - xi)",
    "        if val < 0: lo = mid",
    "        else: hi = mid",
    "    u = 0.5 * (lo + hi)",
    "    kap = 2.0 * u / d_m",
    "    sinc2u = 1.0 if abs(2*u) < 1e-7 else np.sin(2*u) / (2*u)",
    "    nd = 1.0 + (sinc2u if is_even else -sinc2u)",
    "    kt2 = max(1e-30, k_m**2 + kap**2)",
    "    if kd < 1e-7:",
    "        p = 0.5 * k_m * (2.0 * d_m * np.sin(u)**2 / max(1e-12, u*u*nd)) if is_even else 0.0",
    "    else:",
    "        cu, su, em = np.cos(u), np.sin(u), np.exp(-kd)",
    "        cp = (k_m * cu - kap * su) if is_even else (k_m * su + kap * cu)",
    "        bp = (k_m * cu + kap * su - cp * em) if is_even else (k_m * su - kap * cu + cp * em)",
    "        p = max(0.0, min(1.0, k_m**2 / kt2 - (2.0 * k_m * cp * bp) / (d_m * nd * kt2**2)))",
    "    return kap**2, p",
  ];

  if (material.model === "herring_kittel") {
    return [
      ...header,
      "Om = gamma_GHz_T * max(0.0, h_phi_T) + wM * alpha_ex * K**2",
      "sin2_tk = np.where(K > 0, 1.0 - (KZ * cos_M / np.maximum(K, 1e-12))**2, 1.0)",
      "f_GHz = np.sqrt(np.maximum(0.0, Om * (Om + wM * sin2_tk)))",
      "f_GHz = np.maximum(0.0, f_GHz + (gamma_GHz_T * 2.0 / Ms) * ((D_int_mJpm2 * 1e-3) * KY + (D_bulk_mJpm2 * 1e-3) * KZ) * cos_M)",
      'print(f"Herring-Kittel f(0) = {f_GHz[20, 20]:.4f} GHz, max = {f_GHz.max():.4f} GHz")',
    ].join("\n");
  }

  if (material.model === "exchange_only") {
    return [
      ...header,
      ...rwHelper,
      "f0 = gamma_GHz_T * np.sqrt(max(0.0, h_theta_T * h_phi_T))",
      "kap_sq, _ = rado_weertman_mode(0.0, subband_n)",
      "Dex = gamma_GHz_T * (2.0 * Aex / Ms)",
      "f_GHz = f0 + Dex * (K**2 + kap_sq)",
      "f_GHz = np.maximum(0.0, f_GHz + (gamma_GHz_T * 2.0 / Ms) * ((D_int_mJpm2 * 1e-3) * KY + (D_bulk_mJpm2 * 1e-3) * KZ) * cos_M)",
      'print(f"Exchange-only f(0) = {f_GHz[20, 20]:.4f} GHz, max = {f_GHz.max():.4f} GHz")',
    ].join("\n");
  }

  if (material.model === "damon_eshbach") {
    return [
      ...header,
      "",
      "def eval_damon_eshbach_point(kz_m, ky_m, n=subband_n):",
      "    k = np.hypot(kz_m, ky_m)",
      "    kd = k * d_m",
      "    if abs(theta_M_deg - 90.0) < 0.1:",
      "        wH = gamma_GHz_T * max(0.0, h_phi_T)",
      "        wTop = np.sqrt(max(wH*wH, wH*(wH + wM)))",
      "        if kd < 1e-9: return wH",
      "        lo, hi = 1e-11, 0.5*np.pi - 1e-11",
      "        for _ in range(54):",
      "            mid = 0.5 * (lo + hi)",
      "            u = mid + n * 0.5 * np.pi",
      "            if np.tan(mid) < kd / (2.0 * u): lo = mid",
      "            else: hi = mid",
      "        u = 0.5 * (lo + hi) + n * 0.5 * np.pi",
      "        neg_mu = (2.0 * u / kd)**2",
      "        return float(np.sqrt((wTop**2 + neg_mu * wH**2) / (1.0 + neg_mu)))",
      "    wH = max(1e-6, gamma_GHz_T * max(0.0, h_phi_T))",
      "    w02 = max(wH**2, gamma_GHz_T**2 * max(0.0, h_theta_T * h_phi_T))",
      "    w0 = np.sqrt(w02)",
      "    wMeff = max(0.0, w02 / wH - wH)",
      "    if k < 1e-12 or wMeff < 1e-12: return float(w0)",
      "    abs_sin = abs(ky_m) / k",
      "    sin2, cos2 = (ky_m / k)**2, (kz_m / k)**2",
      "    sin_c = np.sqrt(wH / (wH + wMeff))",
      "    if n == 0 and abs_sin > sin_c + 1e-12:",
      "        if cos2 < 1e-14:",
      "            return float(np.sqrt(w02 + 0.25 * wMeff**2 * (1.0 - np.exp(-2.0 * kd))))",
      "        wMax = 0.5 * (wH / abs_sin + (wH + wMeff) * abs_sin)",
      "        def res(w):",
      "            den = wH**2 - w**2",
      "            mu = (w02 - w**2) / den",
      "            nu = (w * wMeff) / den",
      "            p = np.sqrt(sin2 + cos2 / mu)",
      "            return (1.0 - nu**2 * sin2 + mu**2 * (p**2)) * np.tanh(p * kd) + 2.0 * mu * p",
      "        lo, hi = w0 * (1.0 + 1e-12), wMax",
      "        flo = res(lo)",
      "        for _ in range(60):",
      "            mid = 0.5 * (lo + hi)",
      "            fmid = res(mid)",
      "            if (flo <= 0 and fmid <= 0) or (flo >= 0 and fmid >= 0): lo, flo = mid, fmid",
      "            else: hi = mid",
      "        return float(0.5 * (lo + hi))",
      "    vol_n = (n - 1) if (n > 0 and abs_sin > sin_c + 1e-12) else n",
      "    wB = np.sqrt(wH * (wH + wMeff * sin2))",
      "    def phase(w):",
      "        den = wH**2 - w**2",
      "        mu = (w02 - w**2) / den",
      "        nu = (w * wMeff) / den",
      "        q = np.sqrt(max(0.0, -(sin2 + cos2 / mu)))",
      "        return q * kd - np.arctan2(-2.0 * mu * q, 1.0 - nu**2 * sin2 - mu**2 * q**2) - vol_n * np.pi",
      "    span = w0 - wB",
      "    lo, hi = wB + 1e-12 * span, w0 - 1e-12 * span",
      "    for _ in range(64):",
      "        mid = 0.5 * (lo + hi)",
      "        if phase(mid) < 0: lo = mid",
      "        else: hi = mid",
      "    return float(0.5 * (lo + hi))",
      "",
      "f_GHz = np.vectorize(eval_damon_eshbach_point)(KZ, KY)",
      'print(f"Damon-Eshbach f(0) = {f_GHz[20, 20]:.4f} GHz, max = {f_GHz.max():.4f} GHz")',
    ].join("\n");
  }

  if (material.model === "ks_matrix") {
    return [
      ...header,
      "",
      "def eval_ks_matrix_branches(kz_m, ky_m, N=matrix_modes):",
      "    k2 = kz_m**2 + ky_m**2",
      "    k = np.sqrt(k2)",
      "    kd = k * d_m",
      "    kappa = np.arange(N) * np.pi / d_m",
      "    dmi = (gamma_GHz_T * 2.0 / Ms) * ((D_int_mJpm2 * 1e-3) * ky_m + (D_bulk_mJpm2 * 1e-3) * kz_m) * cos_M",
      "    if k < 1e-12:",
      "        ex = wM * alpha_ex * kappa**2",
      "        f = np.sqrt(np.maximum(0.0, (gamma_GHz_T * h_theta_T + ex) * (gamma_GHz_T * h_phi_T + ex)))",
      "        return np.sort(np.maximum(0.0, f + dmi))",
      "    cos_p, sin_p = kz_m / k, ky_m / k",
      "    P = np.zeros((N, N))",
      "    Q = np.zeros((N, N))",
      "    for n in range(N):",
      "        cn = 1.0 if n == 0 else np.sqrt(2.0)",
      "        kn, sgn = kappa[n], (1.0 if n % 2 == 0 else -1.0)",
      "        for m in range(N):",
      "            cm, km = (1.0 if m == 0 else np.sqrt(2.0)), kappa[m]",
      "            if n == m:",
      "                if n == 0: P[n, m] = 0.5 * kd if kd < 1e-5 else 1.0 - (1.0 - np.exp(-kd)) / kd",
      "                else:",
      "                    fr = k2 / (k2 + kn**2)",
      "                    P[n, m] = fr * (1.0 - (0.0 if kd < 1e-5 else (2.0 * fr / kd) * (1.0 - sgn * np.exp(-kd))))",
      "            elif (n + m) % 2 == 0 and kd >= 1e-5:",
      "                P[n, m] = -(k2/(k2+kn**2)) * (k2/(k2+km**2)) * (cn * cm / kd) * (1.0 - sgn * np.exp(-kd))",
      "            elif (n + m) % 2 == 1 and kd >= 1e-7:",
      "                t1 = 2.0 * k * kn**2 / (d_m * (k2 + kn**2) * (kn**2 - km**2))",
      "                t2 = k * k2 * (1.0 + sgn * np.exp(-kd)) / (d_m * (k2 + kn**2) * (k2 + km**2))",
      "                Q[n, m] = cn * cm * (t1 - t2)",
      "    ex = wM * alpha_ex * (k2 + kappa**2)",
      "    A = np.diag(gamma_GHz_T * h_theta_T + ex) + wM * P * (sin_M**2 * cos_p**2 - cos_M**2) - 1j * wM * np.sin(2*np.deg2rad(theta_M_deg)) * cos_p * Q",
      "    B = np.diag(gamma_GHz_T * h_phi_T + ex) + wM * P * sin_p**2",
      "    C = -wM * P * sin_M * sin_p * cos_p + 1j * wM * cos_M * sin_p * Q",
      "    H = np.block([[A, C], [C.conj().T, B]])",
      "    L = np.linalg.cholesky(H)",
      "    Sigma = np.block([[np.zeros((N, N)), -1j * np.eye(N)], [1j * np.eye(N), np.zeros((N, N))]])",
      "    eigs = np.linalg.eigvalsh(L.conj().T @ Sigma @ L)",
      "    return np.sort(np.maximum(0.0, eigs[eigs > 0] + dmi))",
      "",
      "idx = min(matrix_modes - 1, subband_n)",
      "f_GHz = np.array([[eval_ks_matrix_branches(KZ[j, i], KY[j, i])[idx] for i in range(KZ.shape[1])] for j in range(KZ.shape[0])])",
      'print(f"KS-Matrix (N={matrix_modes}) f(0) = {f_GHz[20, 20]:.4f} GHz, max = {f_GHz.max():.4f} GHz")',
    ].join("\n");
  }

  if (material.model === "saf_bilayer") {
    const saf = material.saf;
    const safEq = solveSafEquilibriumAngles(
      material.H0_mT,
      material.Ms,
      material.d_nm,
      saf.Ms2,
      saf.d2_nm,
      saf.J1_mJpm2,
      saf.J2_mJpm2,
      material.Hk_inplane_mT,
      saf.Hk2_mT,
    );
    return [
      ...header,
      `Ms2 = ${saf.Ms2}  # A/m`,
      `Aex2 = ${saf.Aex2}  # J/m`,
      `d2_nm = ${saf.d2_nm}  # nm`,
      `ts_nm = ${saf.ts_nm}  # nm (spacer)`,
      `J1_mJpm2 = ${saf.J1_mJpm2}  # mJ/m^2 (bilinear IEC)`,
      `J2_mJpm2 = ${saf.J2_mJpm2}  # mJ/m^2 (biquadratic IEC)`,
      `Hk2_mT = ${saf.Hk2_mT}  # mT`,
      `branch = "${saf.branch}"  # Equilibrium: ${safEq.stateLabel}, H_sat_local=${safEq.Hsat_mT.toFixed(2)} mT`,
      `phi1, phi2 = np.deg2rad(${safEq.phi1Deg.toFixed(6)}), np.deg2rad(${safEq.phi2Deg.toFixed(6)})`,
      "",
      "d1, d2, ts = d_nm * 1e-9, d2_nm * 1e-9, ts_nm * 1e-9",
      "J1, J2 = J1_mJpm2 * 1e-3, J2_mJpm2 * 1e-3",
      "H0_T, Bk1, Bk2 = H0_mT * 1e-3, Hk_inplane_mT * 1e-3, Hk2_mT * 1e-3",
      "dphi = phi1 - phi2",
      "cosD, cos2D = np.cos(dphi), np.cos(2.0 * dphi)",
      "sNorm = np.sqrt(Ms * d1 * Ms2 * d2)",
      "BiecX1, BiecX2 = (J1 * cosD + 2.0 * J2 * cosD**2) / (Ms * d1), (J1 * cosD + 2.0 * J2 * cosD**2) / (Ms2 * d2)",
      "BiecY1, BiecY2 = (J1 * cosD + 2.0 * J2 * cos2D) / (Ms * d1), (J1 * cosD + 2.0 * J2 * cos2D) / (Ms2 * d2)",
      "Ku1 = Ku_perp_kJpm3 * 1e3",
      "wEff1, wEff2 = gamma_GHz_T * (mu0 * Ms - 2.0 * Ku1 / Ms), gamma_GHz_T * (mu0 * Ms2 - 2.0 * Ku1 / Ms2)",
      "wM1, wM2 = gamma_GHz_T * mu0 * Ms, gamma_GHz_T * mu0 * Ms2",
      "wExXX = -gamma_GHz_T * (J1 + 2.0 * J2 * cosD) / sNorm",
      "wExYY = -gamma_GHz_T * (J1 * cosD + 2.0 * J2 * cos2D) / sNorm",
      "J2_sym = np.array([[0,0,1,0],[0,0,0,1],[1,0,0,0],[0,1,0,0]], dtype=float)",
      "",
      "def eval_saf_point(kz_m, ky_m):",
      "    k = np.hypot(kz_m, ky_m)",
      "    k2 = k**2",
      "    phiK = np.arctan2(ky_m, kz_m)",
      "    sin1 = np.sin(phiK - phi1) if k > 1e-12 else 0.0",
      "    sin2 = np.sin(phiK - phi2) if k > 1e-12 else 0.0",
      "    P1 = 0.5*k*d1 if k*d1 < 1e-5 else 1.0 - (1.0 - np.exp(-k*d1)) / (k*d1)",
      "    P2 = 0.5*k*d2 if k*d2 < 1e-5 else 1.0 - (1.0 - np.exp(-k*d2)) / (k*d2)",
      "    g = (((1.0 - np.exp(-k*d1)) * (1.0 - np.exp(-k*d2))) / (2.0 * k)) * np.exp(-k * ts) if k > 1e-12 else 0.0",
      "    wDip12 = gamma_GHz_T * mu0 * (Ms * Ms2 * g) / sNorm",
      "    Om1x = gamma_GHz_T * (H0_T * np.cos(phi1) + Bk1 * np.cos(phi1)**2 + BiecX1 + (2.0 * Aex / Ms) * k2)",
      "    Om2x = gamma_GHz_T * (H0_T * np.cos(phi2) + Bk2 * np.cos(phi2)**2 + BiecX2 + (2.0 * Aex2 / Ms2) * k2)",
      "    Om1y = gamma_GHz_T * (H0_T * np.cos(phi1) + Bk1 * np.cos(2.0 * phi1) + BiecY1 + (2.0 * Aex / Ms) * k2)",
      "    Om2y = gamma_GHz_T * (H0_T * np.cos(phi2) + Bk2 * np.cos(2.0 * phi2) + BiecY2 + (2.0 * Aex2 / Ms2) * k2)",
      "    H = np.array([",
      "        [Om1x + wEff1 - wM1 * P1, wExXX - wDip12, 0.0, -wDip12 * sin2],",
      "        [wExXX - wDip12, Om2x + wEff2 - wM2 * P2, wDip12 * sin1, 0.0],",
      "        [0.0, wDip12 * sin1, Om1y + wM1 * P1 * sin1**2, wExYY + wDip12 * sin1 * sin2],",
      "        [-wDip12 * sin2, 0.0, wExYY + wDip12 * sin1 * sin2, Om2y + wM2 * P2 * sin2**2],",
      "    ], dtype=float)",
      "    try: L = np.linalg.cholesky(H)",
      "    except np.linalg.LinAlgError: L = np.linalg.cholesky(H + 1e-4 * np.eye(4))",
      "    pos = np.sort(np.linalg.eigvalsh(L.T @ J2_sym @ L))[2:]",
      "    dmi = (gamma_GHz_T * 2.0 * (D_int_mJpm2 * 1e-3) / (0.5 * (Ms + Ms2))) * (0.5 * (np.cos(phi1) + np.cos(phi2))) * ky_m",
      "    return float(max(0.0, (pos[1] if branch == 'optical' else pos[0]) + dmi))",
      "",
      "f_GHz = np.vectorize(eval_saf_point)(KZ, KY)",
      `print(f"SAF ({branch}, H_sat=${safEq.Hsat_mT.toFixed(2)} mT) f(0) = {f_GHz[20, 20]:.4f} GHz, max = {f_GHz.max():.4f} GHz")`,
    ].join("\n");
  }

  // Default: ks_diagonal with full Smit-Beljers tangent Hessian + exact Rado-Weertman pinning
  return [
    ...header,
    ...rwHelper,
    "",
    "def eval_ks_diagonal_point(kz_m, ky_m, n=subband_n):",
    "    k2 = kz_m**2 + ky_m**2",
    "    k = np.sqrt(k2)",
    "    kap_sq, pnn = rado_weertman_mode(k, n)",
    "    ex = wM * alpha_ex * (k2 + kap_sq)",
    "    cos_p = kz_m / k if k > 1e-12 else 1.0",
    "    sin_p = ky_m / k if k > 1e-12 else 0.0",
    "    Ftt = gamma_GHz_T * h_theta_T + ex + wM * pnn * (sin_M**2 * cos_p**2 - cos_M**2)",
    "    Fpp = gamma_GHz_T * h_phi_T + ex + wM * pnn * sin_p**2",
    "    Ftp = -wM * pnn * sin_M * sin_p * cos_p",
    "    f = np.sqrt(max(0.0, Ftt * Fpp - Ftp**2))",
    "    dmi = (gamma_GHz_T * 2.0 / Ms) * ((D_int_mJpm2 * 1e-3) * ky_m + (D_bulk_mJpm2 * 1e-3) * kz_m) * cos_M",
    "    return float(max(0.0, f + dmi))",
    "",
    "f_GHz = np.vectorize(eval_ks_diagonal_point)(KZ, KY)",
    'print(f"KS-Diagonal f(0) = {f_GHz[20, 20]:.4f} GHz, max = {f_GHz.max():.4f} GHz")',
  ].join("\n");
}

// ============================================================================
// Finite-Sample FEM Volume-Weighted Fourier Dispersion Spectrum I(k, f)
// ============================================================================

export interface NativeEigenFourierSpectrumMode {
  readonly modeIndex: number;
  readonly frequencyGHz: number;
  readonly frequencyImagGHz: number | null;
  readonly intensityTotal: readonly number[];
  readonly intensityByComponent: Readonly<Record<string, readonly number[]>>;
}

export interface NativeEigenFourierSpectrumPayload {
  readonly schemaVersion: string;
  readonly weighting: string;
  readonly components: readonly string[];
  readonly kVectorsRadPerM: readonly (readonly [number, number, number])[];
  readonly modes: readonly NativeEigenFourierSpectrumMode[];
}

export interface FourierDispersionModePeak {
  readonly modeIndex: number;
  readonly frequencyGHz: number;
  readonly kCoordRadPerUm: number;
  readonly peakIntensity: number;
  readonly totalPower: number;
}

export interface FourierDispersionSpectrumGrid {
  readonly kAxisRadPerUm: readonly number[];
  readonly axisLabel: string;
  readonly freqAxisGHz: readonly number[];
  /** Row-major `[nK, nF]` linear intensity normalized to `[0, 1]`. */
  readonly linearValues: Float64Array;
  /** Row-major `[nK, nF]` log10 intensity normalized to `[0, 1]` across `dynamicRangeDb`. */
  readonly logValues: Float64Array;
  readonly nK: number;
  readonly nF: number;
  readonly fMinGHz: number;
  readonly fMaxGHz: number;
  readonly kMinRadPerUm: number;
  readonly kMaxRadPerUm: number;
  readonly maxRawIntensity: number;
  readonly dynamicRangeDb: number;
  readonly modePeaks: readonly FourierDispersionModePeak[];
  readonly heatmap1D: Dispersion1DHeatmapData;
  readonly simulated1DPoints: readonly Dispersion1DSimulatedPoint[];
}

export function parseNativeFourierSpectrumPayload(
  raw: unknown,
): NativeEigenFourierSpectrumPayload | null {
  if (!raw || typeof raw !== "object") return null;
  const obj = raw as Record<string, unknown>;
  if (obj.schema_version !== "eigen_fourier_spectrum.v1") return null;
  const rawK = obj.k_vectors_rad_per_m;
  const rawModes = obj.modes;
  if (!Array.isArray(rawK) || rawK.length < 2 || !Array.isArray(rawModes) || rawModes.length === 0) {
    return null;
  }

  const kVectors: [number, number, number][] = [];
  for (let i = 0; i < rawK.length; i++) {
    const entry = rawK[i];
    if (!Array.isArray(entry) || entry.length < 3) return null;
    const kx = Number(entry[0]);
    const ky = Number(entry[1]);
    const kz = Number(entry[2]);
    if (!Number.isFinite(kx) || !Number.isFinite(ky) || !Number.isFinite(kz)) return null;
    kVectors.push([kx, ky, kz]);
  }

  const components = Array.isArray(obj.components)
    ? obj.components.filter((c): c is string => typeof c === "string")
    : [];

  const modes: NativeEigenFourierSpectrumMode[] = [];
  for (let i = 0; i < rawModes.length; i++) {
    const item = rawModes[i];
    if (!item || typeof item !== "object") continue;
    const rec = item as Record<string, unknown>;
    const freqHz = Number(rec.frequency_hz);
    const total = rec.intensity_total;
    if (!Number.isFinite(freqHz) || !Array.isArray(total) || total.length !== kVectors.length) {
      continue;
    }
    const intensityTotal: number[] = new Array(kVectors.length);
    for (let j = 0; j < kVectors.length; j++) {
      const v = Number(total[j]);
      intensityTotal[j] = Number.isFinite(v) && v > 0 ? v : 0;
    }
    const byComp: Record<string, readonly number[]> = {};
    if (rec.intensity_by_component && typeof rec.intensity_by_component === "object") {
      for (const [key, arr] of Object.entries(rec.intensity_by_component as Record<string, unknown>)) {
        if (Array.isArray(arr) && arr.length === kVectors.length) {
          const parsedArr: number[] = new Array(kVectors.length);
          for (let j = 0; j < kVectors.length; j++) {
            const v = Number(arr[j]);
            parsedArr[j] = Number.isFinite(v) && v > 0 ? v : 0;
          }
          byComp[key] = parsedArr;
        }
      }
    }
    const imagHz = rec.frequency_imag_hz != null ? Number(rec.frequency_imag_hz) : Number.NaN;
    modes.push({
      modeIndex: Number.isFinite(Number(rec.mode_index)) ? Number(rec.mode_index) : i,
      frequencyGHz: freqHz * 1e-9,
      frequencyImagGHz: Number.isFinite(imagHz) ? imagHz * 1e-9 : null,
      intensityTotal,
      intensityByComponent: byComp,
    });
  }

  if (modes.length === 0) return null;
  return {
    schemaVersion: "eigen_fourier_spectrum.v1",
    weighting: typeof obj.weighting === "string" ? obj.weighting : "fem_volume",
    components,
    kVectorsRadPerM: kVectors,
    modes,
  };
}

/**
 * Synthesizes a 2D Lorentzian-broadened finite-sample FEM dispersion spectrum `I(k, f)`
 * directly from `eigen/fourier_spectrum.v1.json`.
 */
export function buildFourierDispersionHeatmap(
  payload: NativeEigenFourierSpectrumPayload,
  options: {
    readonly component?: string;
    readonly broadeningGHz?: number;
    readonly nFreqBins?: number;
    readonly dynamicRangeDb?: number;
  } = {},
): FourierDispersionSpectrumGrid {
  const nK = payload.kVectorsRadPerM.length;
  const firstK = payload.kVectorsRadPerM[0]!;
  const lastK = payload.kVectorsRadPerM[nK - 1]!;
  const dx = lastK[0] - firstK[0];
  const dy = lastK[1] - firstK[1];
  const dz = lastK[2] - firstK[2];
  const span = Math.hypot(dx, dy, dz);
  const ux = span > 1e-12 ? dx / span : 1;
  const uy = span > 1e-12 ? dy / span : 0;
  const uz = span > 1e-12 ? dz / span : 0;

  let axisLabel = "k (rad/μm)";
  if (Math.abs(ux) >= 0.98) axisLabel = "k_x (rad/μm)";
  else if (Math.abs(uy) >= 0.98) axisLabel = "k_y (rad/μm)";
  else if (Math.abs(uz) >= 0.98) axisLabel = "k_z (rad/μm)";

  const kAxisRadPerUm: number[] = new Array(nK);
  let kMin = Number.POSITIVE_INFINITY;
  let kMax = Number.NEGATIVE_INFINITY;
  for (let i = 0; i < nK; i++) {
    const kv = payload.kVectorsRadPerM[i]!;
    const projRadPerUm = (kv[0] * ux + kv[1] * uy + kv[2] * uz) * 1e-6;
    kAxisRadPerUm[i] = projRadPerUm;
    if (projRadPerUm < kMin) kMin = projRadPerUm;
    if (projRadPerUm > kMax) kMax = projRadPerUm;
  }

  let rawFMin = Number.POSITIVE_INFINITY;
  let rawFMax = Number.NEGATIVE_INFINITY;
  for (let m = 0; m < payload.modes.length; m++) {
    const f = payload.modes[m]!.frequencyGHz;
    if (f < rawFMin) rawFMin = f;
    if (f > rawFMax) rawFMax = f;
  }
  const fSpan = Math.max(0.5, rawFMax - rawFMin);
  const fMinGHz = Math.max(0, Math.floor((rawFMin - 0.12 * fSpan) * 4) / 4);
  const fMaxGHz = Math.ceil((rawFMax + 0.14 * fSpan) * 4) / 4;

  const nF = Math.max(48, Math.min(320, options.nFreqBins ?? 180));
  const gamma = Math.max(0.02, Math.min(1.0, options.broadeningGHz ?? 0.12));
  const gammaSq = gamma * gamma;
  const dynamicRangeDb = Math.max(10, Math.min(60, options.dynamicRangeDb ?? 35));
  const selectedComp = options.component && options.component !== "total" ? options.component : null;

  const freqAxisGHz: number[] = new Array(nF);
  for (let jf = 0; jf < nF; jf++) {
    freqAxisGHz[jf] = fMinGHz + ((fMaxGHz - fMinGHz) * jf) / (nF - 1);
  }

  const rawGrid = new Float64Array(nK * nF);
  const modePeaks: FourierDispersionModePeak[] = [];
  const simulated1DPoints: Dispersion1DSimulatedPoint[] = [];

  for (let m = 0; m < payload.modes.length; m++) {
    const mode = payload.modes[m]!;
    const weights =
      selectedComp && mode.intensityByComponent[selectedComp]
        ? mode.intensityByComponent[selectedComp]!
        : mode.intensityTotal;
    const f0 = mode.frequencyGHz;

    let bestIdx = 0;
    let bestVal = -1;
    let totalPower = 0;
    for (let ik = 0; ik < nK; ik++) {
      const w = weights[ik] ?? 0;
      totalPower += w;
      if (w > bestVal) {
        bestVal = w;
        bestIdx = ik;
      }
    }
    const peakK = kAxisRadPerUm[bestIdx] ?? 0;
    modePeaks.push({
      modeIndex: mode.modeIndex,
      frequencyGHz: f0,
      kCoordRadPerUm: peakK,
      peakIntensity: Math.max(0, bestVal),
      totalPower,
    });
    if (bestVal > 0) {
      simulated1DPoints.push({
        kCoordRadPerUm: peakK,
        kzRadPerUm: 0,
        kyRadPerUm: peakK,
        freqGHz: f0,
        intensity: bestVal,
      });
      if (Math.abs(peakK) > 0.25) {
        // Also record symmetric peak if opposite sign has >= 60% of peak power (standing wave)
        const mirrorIdx = nK - 1 - bestIdx;
        const mirrorVal = weights[mirrorIdx] ?? 0;
        if (mirrorVal >= 0.6 * bestVal && mirrorIdx !== bestIdx) {
          const mirrorK = kAxisRadPerUm[mirrorIdx] ?? -peakK;
          simulated1DPoints.push({
            kCoordRadPerUm: mirrorK,
            kzRadPerUm: 0,
            kyRadPerUm: mirrorK,
            freqGHz: f0,
            intensity: mirrorVal,
          });
        }
      }
    }

    // Precompute Lorentzian frequency profile for this mode
    const lorentz = new Float64Array(nF);
    for (let jf = 0; jf < nF; jf++) {
      const df = freqAxisGHz[jf]! - f0;
      lorentz[jf] = gammaSq / (df * df + gammaSq);
    }
    for (let ik = 0; ik < nK; ik++) {
      const w = weights[ik] ?? 0;
      if (w <= 0) continue;
      const rowOffset = ik * nF;
      for (let jf = 0; jf < nF; jf++) {
        rawGrid[rowOffset + jf] = rawGrid[rowOffset + jf]! + w * lorentz[jf]!;
      }
    }
  }

  let maxRawIntensity = 0;
  for (let i = 0; i < rawGrid.length; i++) {
    const v = rawGrid[i]!;
    if (v > maxRawIntensity) maxRawIntensity = v;
  }

  const linearValues = new Float64Array(nK * nF);
  const logValues = new Float64Array(nK * nF);
  const invMax = maxRawIntensity > 0 ? 1 / maxRawIntensity : 0;
  const floorLin = Math.pow(10, -dynamicRangeDb / 10);

  for (let i = 0; i < rawGrid.length; i++) {
    const norm = Math.max(0, Math.min(1, rawGrid[i]! * invMax));
    linearValues[i] = norm;
    if (norm <= floorLin) {
      logValues[i] = 0;
    } else {
      const db = 10 * Math.log10(norm);
      logValues[i] = Math.max(0, Math.min(1, (db + dynamicRangeDb) / dynamicRangeDb));
    }
  }

  return {
    kAxisRadPerUm,
    axisLabel,
    freqAxisGHz,
    linearValues,
    logValues,
    nK,
    nF,
    fMinGHz,
    fMaxGHz,
    kMinRadPerUm: kMin,
    kMaxRadPerUm: kMax,
    maxRawIntensity,
    dynamicRangeDb,
    modePeaks,
    heatmap1D: {
      kAxisRadPerUm,
      freqAxisGHz,
      values: logValues,
      nK,
      nF,
      label: `FEM Fourier (${payload.modes.length} modes)`,
    },
    simulated1DPoints,
  };
}
