import type { AnalyzeCatalogModuleDescriptor } from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";
import {
  fitResonancePeak,
  type ResonanceFitModel,
  type ResonancePeakFitResult,
} from "@/shared/domain/analysis/spectroscopyFitting";
import {
  classifyFmrSpectrumOrigin,
  type FmrSpectrumCalibrationClassification,
} from "@/shared/domain/analysis/stage2SignalPipeline";

/**
 * Modular `FMR & Resonance` (`analysis.resonance`) instance model (spec 36 §4, masterplan Stage 2).
 *
 * Guarantees:
 * - Works on ready susceptibility/response sweeps OR parent `FFT Spectrum` outputs.
 * - Strictly distinguishes raw FFT `fmr_spectrum` from calibrated susceptibility `χ(f)`
 *   based on metadata (never misrepresenting raw FFT PSD as calibrated χ(f)).
 * - Preserves quantitative fit diagnostics and warnings (low R², low sample count, high SE).
 * - Zero automatic analytical overlays (`f0_scalar` / `f_of_H` are strictly opt-in).
 */

export const FMR_RESONANCE_MODULE_DESCRIPTOR: AnalyzeCatalogModuleDescriptor = {
  id: "analysis.resonance",
  title: "FMR & Resonance",
  shortTitle: "FMR",
  category: "spectroscopy",
  description:
    "Fit FMR peaks (Lorentzian / Dyson), inspect calibrated susceptibility χ(f) vs raw FFT spectra, and analyze field-frequency maps.",
  inputContract: "single-source",
  requiredDatasetKinds: ["fmr_spectrum", "fmr_field_map"],
  supportsFemNodal: true,
  acceptedReferenceQuantities: ["f0_scalar", "f_of_H", "chi_of_f", "ellipticity_of_H"],
  defaultViewKind: "fmr-spectrum",
  defaultViewLabel: "Resonance Spectrum",
};

export interface FmrResonanceInputSpectrum {
  readonly origin: "ready-response-sweep" | "parent-fft-output" | "imported";
  readonly frequenciesHz: readonly number[];
  readonly intensity: readonly number[];
  readonly spectrumQuantity?: string | null;
  readonly psdUnit?: string | null;
  readonly calibratedSusceptibility?: boolean;
  readonly excitationFieldAmplitudeT?: number | null;
  readonly parentInstanceId?: string | null;
  readonly outputRevision?: string | null;
}

export interface FmrPeakFitAssessment {
  readonly calibration: FmrSpectrumCalibrationClassification;
  readonly fit: ResonancePeakFitResult | null;
  readonly f0Hz: number | null;
  readonly fwhmHz: number | null;
  readonly qFactor: number | null;
  readonly fitQualityWarnings: readonly string[];
  readonly autoAnalyticOverlayEnabled: false;
}

/**
 * Evaluates a resonance peak fit over `[fMinHz, fMaxHz]` (or full spectrum when omitted),
 * classifying spectrum calibration honestly and surfacing all fit-quality warnings.
 */
export function evaluateFmrResonancePeakFit(
  input: FmrResonanceInputSpectrum,
  options: {
    readonly model?: ResonanceFitModel;
    readonly fMinHz?: number;
    readonly fMaxHz?: number;
  } = {},
): FmrPeakFitAssessment {
  const calibration = classifyFmrSpectrumOrigin({
    spectrumQuantity: input.spectrumQuantity,
    psdUnit: input.psdUnit,
    calibratedSusceptibility: input.calibratedSusceptibility,
    excitationFieldAmplitudeT: input.excitationFieldAmplitudeT,
    sourceKind:
      input.origin === "ready-response-sweep"
        ? "response_sweep"
        : input.origin === "parent-fft-output"
          ? "temporal_fft"
          : "imported",
  });

  const warnings: string[] = [];
  if (calibration.warning) {
    warnings.push(calibration.warning);
  }

  const freqsHz: number[] = [];
  const power: number[] = [];
  const n = Math.min(input.frequenciesHz.length, input.intensity.length);
  for (let i = 0; i < n; i += 1) {
    const fHz = input.frequenciesHz[i]!;
    const y = input.intensity[i]!;
    if (!Number.isFinite(fHz) || !Number.isFinite(y)) continue;
    if (options.fMinHz !== undefined && fHz < options.fMinHz) continue;
    if (options.fMaxHz !== undefined && fHz > options.fMaxHz) continue;
    freqsHz.push(fHz);
    power.push(y);
  }

  if (freqsHz.length < 5) {
    warnings.push(
      `Insufficient samples in fit window (${freqsHz.length} < 5 required for reliable Lorentzian/Dyson fit).`,
    );
    return {
      calibration,
      fit: null,
      f0Hz: null,
      fwhmHz: null,
      qFactor: null,
      fitQualityWarnings: warnings,
      autoAnalyticOverlayEnabled: false,
    };
  }

  const windowHz: readonly [number, number] | null =
    options.fMinHz !== undefined && options.fMaxHz !== undefined
      ? [options.fMinHz, options.fMaxHz]
      : null;
  const fit = fitResonancePeak(freqsHz, power, windowHz, options.model ?? "lorentzian");
  if (!fit.converged) {
    warnings.push("Resonance peak fit did not converge on the selected spectral window.");
    return {
      calibration,
      fit: null,
      f0Hz: null,
      fwhmHz: null,
      qFactor: null,
      fitQualityWarnings: warnings,
      autoAnalyticOverlayEnabled: false,
    };
  }

  if (fit.rSquared < 0.85) {
    warnings.push(
      `Low resonance fit quality (R² = ${fit.rSquared.toFixed(3)} < 0.85); inspect baseline or overlapping modes.`,
    );
  }
  if (!Number.isFinite(fit.fwhmHz) || fit.fwhmHz <= 0) {
    warnings.push("Fitted FWHM linewidth is non-positive; check frequency resolution and cursor bounds.");
  }

  const f0Hz = fit.fResHz;
  const fwhmHz = fit.fwhmHz;
  const qFactor = fwhmHz > 0 ? f0Hz / fwhmHz : null;

  return {
    calibration,
    fit,
    f0Hz,
    fwhmHz,
    qFactor,
    fitQualityWarnings: warnings,
    autoAnalyticOverlayEnabled: false,
  };
}
