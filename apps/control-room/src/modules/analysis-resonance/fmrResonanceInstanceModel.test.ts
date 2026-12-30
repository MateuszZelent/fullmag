import { describe, expect, it } from "vitest";

import { evaluateFmrResonancePeakFit } from "./fmrResonanceInstanceModel";

function syntheticLorentzian(f0GHz: number, fwhmGHz: number): {
  freqsHz: number[];
  intensity: number[];
} {
  const freqsHz: number[] = [];
  const intensity: number[] = [];
  const gamma = 0.5 * fwhmGHz;
  for (let i = 0; i <= 200; i += 1) {
    const fGHz = 5.0 + i * 0.05; // 5..15 GHz
    freqsHz.push(fGHz * 1e9);
    const df = fGHz - f0GHz;
    intensity.push(1.0 / (df * df + gamma * gamma));
  }
  return { freqsHz, intensity };
}

describe("analysis-resonance fmrResonanceInstanceModel", () => {
  it("distinguishes raw FFT parent output from calibrated susceptibility and recovers Lorentzian f0/FWHM", () => {
    const { freqsHz, intensity } = syntheticLorentzian(10.0, 0.4);

    const rawFftRes = evaluateFmrResonancePeakFit({
      origin: "parent-fft-output",
      frequenciesHz: freqsHz,
      intensity,
      spectrumQuantity: "power_spectral_density",
      parentInstanceId: "inst:fft-1",
      outputRevision: "r2",
    });
    expect(rawFftRes.calibration.kind).toBe("raw_fft_power");
    expect(rawFftRes.calibration.calibrated).toBe(false);
    expect(rawFftRes.fitQualityWarnings.some((w) => w.includes("NOT calibrated susceptibility"))).toBe(
      true,
    );
    expect(rawFftRes.f0Hz).not.toBeNull();
    expect(rawFftRes.f0Hz!).toBeCloseTo(10.0e9, -7);
    expect(rawFftRes.fwhmHz!).toBeCloseTo(0.4e9, -7);
    expect(rawFftRes.autoAnalyticOverlayEnabled).toBe(false);

    const calibratedRes = evaluateFmrResonancePeakFit({
      origin: "ready-response-sweep",
      frequenciesHz: freqsHz,
      intensity,
      spectrumQuantity: "dynamic_susceptibility_chi",
      calibratedSusceptibility: true,
      excitationFieldAmplitudeT: 1e-4,
    });
    expect(calibratedRes.calibration.kind).toBe("calibrated_susceptibility");
    expect(calibratedRes.calibration.calibrated).toBe(true);
    expect(calibratedRes.fitQualityWarnings).toEqual([]);
  });

  it("preserves fit quality warnings when sample count is insufficient", () => {
    const res = evaluateFmrResonancePeakFit({
      origin: "ready-response-sweep",
      frequenciesHz: [9e9, 10e9, 11e9],
      intensity: [0.1, 1.0, 0.1],
      calibratedSusceptibility: true,
    });
    expect(res.fit).toBeNull();
    expect(res.fitQualityWarnings.some((w) => w.includes("Insufficient samples"))).toBe(true);
  });
});
