import {
  fitGilbertLinewidth,
  type GilbertLinewidthFitResult,
} from "@/shared/domain/analysis/spectroscopyFitting";

/**
 * Pure per-instance domain model for `Linewidth & Damping` (`analysis.linewidth-damping`),
 * split cleanly out of monolithic `analysis.resonance` (spec 36 §4, masterplan Stage 2).
 *
 * Guarantees:
 * - Works on ready linewidth tables OR parent `FMR & Resonance` / `Sweep Map` outputs.
 * - Enforces consistent linewidth definition (`fwhm_hz` vs `hwhm_hz` mismatch is explicitly
 *   blocked before fitting or overlaying analytical `delta_f_of_f` models!).
 * - Preserves Carbon #2 `sampleId`/`itemId`/`branchId` per data point and surfaces
 *   all fit-quality warnings (insufficient points, negative inhomogeneous broadening Δf₀,
 *   low R², raw uncalibrated FFT origin).
 * - Zero automatic analytical overlays (`delta_f_of_f` is strictly opt-in).
 */

export type LinewidthDefinitionKind = "fwhm_hz" | "hwhm_hz";

export interface LinewidthDataPoint {
  readonly sampleId: string;
  readonly itemId?: string;
  readonly branchId?: string;
  readonly frequencyHz: number;
  readonly linewidthHz: number;
  readonly definition: LinewidthDefinitionKind;
  readonly ellipticity?: number;
  readonly calibrated?: boolean;
}

export interface LinewidthDampingFitAssessment {
  readonly ok: boolean;
  readonly blockedReason: string | null;
  readonly definitionUsed: LinewidthDefinitionKind;
  readonly pointCount: number;
  readonly alpha: number | null;
  readonly deltaF0Hz: number | null;
  readonly rSquared: number | null;
  readonly meanEllipticity: number | null;
  readonly rawFit: GilbertLinewidthFitResult | null;
  readonly sampleIdsUsed: readonly string[];
  readonly warnings: readonly string[];
  readonly autoAnalyticOverlayEnabled: false;
}

/**
 * Checks whether an attached `delta_f_of_f` analytical reference uses a matching
 * linewidth definition (`fwhm_hz` vs `hwhm_hz`) per spec 36 §6 ("Obie serie muszą
 * stosować zgodną definicję szerokości").
 */
export function checkLinewidthReferenceCompatibility(
  seriesDefinition: LinewidthDefinitionKind,
  referenceDefinition: LinewidthDefinitionKind | null | undefined,
): { readonly compatible: boolean; readonly reason: string | null } {
  if (!referenceDefinition) {
    return {
      compatible: false,
      reason:
        "Analytical linewidth reference does not specify whether Δf is FWHM or HWHM; overlay is blocked until definition is confirmed.",
    };
  }
  if (seriesDefinition !== referenceDefinition) {
    return {
      compatible: false,
      reason: `Linewidth definition mismatch: data series uses ${seriesDefinition} while analytical reference uses ${referenceDefinition}.`,
    };
  }
  return { compatible: true, reason: null };
}

/**
 * Evaluates Gilbert damping `α` and inhomogeneous broadening `Δf₀` from a sequence
 * of resonance frequency/linewidth points using `Δf_FWHM = Δf₀ + 2 α E(f) f`.
 */
export function evaluateLinewidthDampingFit(
  points: readonly LinewidthDataPoint[],
  options: {
    readonly requiredDefinition?: LinewidthDefinitionKind;
    readonly fallbackEllipticity?: number;
  } = {},
): LinewidthDampingFitAssessment {
  const requiredDef = options.requiredDefinition ?? "fwhm_hz";
  const warnings: string[] = [];

  if (points.length === 0) {
    return {
      ok: false,
      blockedReason: "No resonance linewidth points provided.",
      definitionUsed: requiredDef,
      pointCount: 0,
      alpha: null,
      deltaF0Hz: null,
      rSquared: null,
      meanEllipticity: null,
      rawFit: null,
      sampleIdsUsed: [],
      warnings,
      autoAnalyticOverlayEnabled: false,
    };
  }

  // Reject mixed linewidth definitions within one series (fail-closed!).
  const distinctDefs = new Set(points.map((p) => p.definition));
  if (distinctDefs.size > 1) {
    return {
      ok: false,
      blockedReason:
        "Mixed linewidth definitions (FWHM and HWHM) detected in the same series; harmonize definitions before fitting.",
      definitionUsed: requiredDef,
      pointCount: points.length,
      alpha: null,
      deltaF0Hz: null,
      rSquared: null,
      meanEllipticity: null,
      rawFit: null,
      sampleIdsUsed: [],
      warnings,
      autoAnalyticOverlayEnabled: false,
    };
  }

  const seriesDef = points[0]!.definition;
  if (seriesDef !== requiredDef) {
    return {
      ok: false,
      blockedReason: `Series uses ${seriesDef} but Gilbert fit requires ${requiredDef}; convert explicitly before fitting.`,
      definitionUsed: seriesDef,
      pointCount: points.length,
      alpha: null,
      deltaF0Hz: null,
      rSquared: null,
      meanEllipticity: null,
      rawFit: null,
      sampleIdsUsed: [],
      warnings,
      autoAnalyticOverlayEnabled: false,
    };
  }

  const valid = points.filter(
    (p) =>
      Number.isFinite(p.frequencyHz) &&
      p.frequencyHz > 0 &&
      Number.isFinite(p.linewidthHz) &&
      p.linewidthHz > 0,
  );
  if (valid.length < 2) {
    return {
      ok: false,
      blockedReason: `At least 2 positive finite (f, Δf) points are required for Gilbert damping fit (got ${valid.length}).`,
      definitionUsed: seriesDef,
      pointCount: valid.length,
      alpha: null,
      deltaF0Hz: null,
      rSquared: null,
      meanEllipticity: null,
      rawFit: null,
      sampleIdsUsed: valid.map((p) => p.sampleId),
      warnings,
      autoAnalyticOverlayEnabled: false,
    };
  }

  if (valid.some((p) => p.calibrated === false)) {
    warnings.push(
      "One or more linewidth points originate from uncalibrated FFT spectra; verify window broadening bias.",
    );
  }

  const freqsGHz = valid.map((p) => p.frequencyHz * 1e-9);
  const fwhmGHz = valid.map((p) => p.linewidthHz * 1e-9);
  const hasPerPointEllip = valid.every(
    (p) => p.ellipticity !== undefined && Number.isFinite(p.ellipticity) && p.ellipticity >= 1,
  );
  const fit = fitGilbertLinewidth(freqsGHz, fwhmGHz, {
    ellipticity: options.fallbackEllipticity ?? 1.0,
    ...(hasPerPointEllip
      ? { fieldEllipticities: valid.map((p) => p.ellipticity!) }
      : {}),
  });

  if (valid.length < 3) {
    warnings.push("Only 2 points available; R² is exact by construction and fit uncertainty is unconstrained.");
  } else if (fit.rSquared < 0.9) {
    warnings.push(
      `Low linear Gilbert fit quality (R² = ${fit.rSquared.toFixed(3)} < 0.90); consider two-magnon scattering or mode crossing.`,
    );
  }
  if (fit.df0GHz < 0) {
    warnings.push(
      `Fitted inhomogeneous broadening Δf₀ = ${(fit.df0GHz * 1e3).toFixed(2)} MHz is negative; check ellipticity factor or low-field saturation.`,
    );
  }
  if (fit.alpha < 0) {
    warnings.push("Fitted Gilbert damping α is negative (non-physical); inspect linewidth extraction.");
  }

  return {
    ok: true,
    blockedReason: null,
    definitionUsed: seriesDef,
    pointCount: valid.length,
    alpha: fit.alpha,
    deltaF0Hz: fit.df0GHz * 1e9,
    rSquared: fit.rSquared,
    meanEllipticity: fit.ellipticity,
    rawFit: fit,
    sampleIdsUsed: valid.map((p) => p.sampleId),
    warnings,
    autoAnalyticOverlayEnabled: false,
  };
}
