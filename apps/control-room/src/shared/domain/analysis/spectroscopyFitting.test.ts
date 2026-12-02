import { describe, expect, it } from "vitest";

import { DEFAULT_GAMMA_GHZ_PER_T, MU0 } from "./magnonicsPhysics";
import {
  computeAntennaCouplingWeights,
  evalKittelCurveGHz,
  extractComplexSusceptibility,
  fitGilbertLinewidth,
  fitKittelCurve,
  fitResonancePeak,
  type AntennaCouplingModeInput,
} from "./spectroscopyFitting";

describe("spectroscopyFitting", () => {
  it("extracts separated chi', chi'', phase, and power from SpinWaveGammaResource (gamma.v1)", () => {
    const gammaPayload = {
      frequency_hz: [8e9, 10e9, 12e9],
      // Source S(f) = 2 + 0i, Response R(f) = [2 + 1i, 0 + 4i, -2 + 1i]
      // => chi = R/S = [1 + 0.5i, 0 + 2i, -1 + 0.5i]
      source_spectrum_real: [2, 2, 2],
      source_spectrum_imag: [0, 0, 0],
      response_spectrum_real: [2, 0, -2],
      response_spectrum_imag: [1, 4, 1],
    };

    const spec = extractComplexSusceptibility(gammaPayload);
    expect(spec.sourceKind).toBe("gamma_v1");
    expect(spec.freqsGHz).toEqual([8, 10, 12]);
    expect(spec.chiReal).toEqual([1, 0, -1]);
    expect(spec.chiImag).toEqual([0.5, 2, 0.5]);
    expect(spec.chiAbs[1]).toBeCloseTo(2, 6);
    expect(spec.phaseRad[1]).toBeCloseTo(Math.PI / 2, 6);
    expect(spec.powerAbs[1]).toBeGreaterThan(spec.powerAbs[0]!);
  });

  it("extracts separated chi' and chi'' from magnetic-sweep susceptibility_tensor points", () => {
    const sweep = {
      points: [
        {
          frequency_hz: 9.5e9,
          susceptibility_tensor: [
            [0.5, 0.2],
            [3.0, 4.0],
          ],
          absorbed_power_density: 12.5,
        },
        {
          frequency_hz: 10.0e9,
          susceptibility_tensor: [
            [0.1, 0.1],
            [-1.0, 6.0],
          ],
          absorbed_power_density: 25.0,
        },
      ],
    };

    const spec = extractComplexSusceptibility(sweep);
    expect(spec.sourceKind).toBe("magnetic_sweep");
    expect(spec.chiReal).toEqual([3.0, -1.0]);
    expect(spec.chiImag).toEqual([4.0, 6.0]);
    expect(spec.chiAbs[0]).toBeCloseTo(5.0, 6);
    expect(spec.powerAbs).toEqual([12.5, 25.0]);
  });

  it("keeps the signed dominant component of a full Cartesian SI tensor", () => {
    const spec = extractComplexSusceptibility({
      points: [{ frequency_hz: 4e9, susceptibility_tensor: [
        [[1, 2], [3, 4], [0, 0]],
        [[-5, 6], [7, -9], [0, 0]],
        [[0, 0], [0, 0], [0, 0]],
      ] }],
    });
    expect(spec.chiReal).toEqual([7]);
    expect(spec.chiImag).toEqual([-9]);
    expect(spec.chiAbs[0]).toBeCloseTo(Math.hypot(7, -9));
  });

  it("fits symmetric Lorentzian resonance peak accurately with non-zero baseline", () => {
    const fTrue = 14.35e9;
    const fwhmTrue = 0.64e9;
    const gTrue = 0.5 * fwhmTrue;
    const ampTrue = 2.8;
    const baseTrue = 0.15;

    const freqsHz = Array.from({ length: 121 }, (_, i) => (11.0 + i * 0.05) * 1e9);
    const values = freqsHz.map((f) => {
      const df = f - fTrue;
      return baseTrue + (ampTrue * gTrue * gTrue) / (df * df + gTrue * gTrue);
    });

    const fit = fitResonancePeak(freqsHz, values, [12.0e9, 16.5e9], "lorentzian");
    expect(fit.converged).toBe(true);
    expect(fit.fResHz).toBeCloseTo(fTrue, -5); // within ~100 kHz on 14.35 GHz!
    expect(fit.fwhmHz).toBeCloseTo(fwhmTrue, -5);
    expect(fit.amplitude).toBeCloseTo(ampTrue, 3);
    expect(fit.baseline).toBeCloseTo(baseTrue, 3);
    expect(fit.qFactor).toBeCloseTo(fTrue / fwhmTrue, 2);
    expect(fit.phaseRad).toBe(0);
    expect(fit.rSquared).toBeGreaterThan(0.9999);
    expect(fit.curve).toHaveLength(freqsHz.length);
    expect(fit.residuals).toHaveLength(freqsHz.length);
  });

  it("fits asymmetric phase-mixed Dyson lineshape accurately", () => {
    const fTrue = 10.8e9;
    const fwhmTrue = 0.9e9;
    const gTrue = 0.5 * fwhmTrue;
    const ampTrue = 3.5;
    const phiTrue = 0.65; // radians phase mixing
    const baseTrue = -0.2;

    const freqsHz = Array.from({ length: 161 }, (_, i) => (7.0 + i * 0.05) * 1e9);
    const values = freqsHz.map((f) => {
      const df = f - fTrue;
      return (
        baseTrue +
        (ampTrue * (gTrue * gTrue * Math.cos(phiTrue) + gTrue * df * Math.sin(phiTrue))) /
          (df * df + gTrue * gTrue)
      );
    });

    const fit = fitResonancePeak(freqsHz, values, [8.0e9, 13.5e9], "dyson");
    expect(fit.converged).toBe(true);
    expect(fit.fResHz).toBeCloseTo(fTrue, -6);
    expect(fit.fwhmHz).toBeCloseTo(fwhmTrue, -6);
    expect(fit.phaseRad).toBeCloseTo(phiTrue, 2);
    expect(fit.amplitude).toBeCloseTo(ampTrue, 2);
    expect(fit.baseline).toBeCloseTo(baseTrue, 2);
    expect(fit.rSquared).toBeGreaterThan(0.999);
  });

  it("evaluates and fits Kittel curves for in-plane, anisotropy, and OOP geometries", () => {
    const fieldsT = [0.05, 0.1, 0.15, 0.2, 0.3, 0.4];
    const Meff_T = MU0 * 800e3;
    const Hk_T = 0.015;
    const freqs = evalKittelCurveGHz(fieldsT, { Meff_T, Hk_T, gamma: DEFAULT_GAMMA_GHZ_PER_T });

    expect(freqs).toHaveLength(fieldsT.length);
    expect(freqs[5]!).toBeGreaterThan(freqs[0]!);

    const fitted = fitKittelCurve(fieldsT, freqs, { gamma: DEFAULT_GAMMA_GHZ_PER_T });
    expect(fitted.Meff_T).toBeCloseTo(Meff_T, 4);
    expect(fitted.Hk_T).toBeCloseTo(Hk_T, 4);
    expect(fitted.rSquared).toBeGreaterThan(0.99999);

    // OOP linear Kittel: f = gamma * (H - Meff)
    const oopFreqs = evalKittelCurveGHz([0.5, 1.2, 1.5], {
      Meff_T: 1.0,
      geometry: "oop",
      gamma: 28.0,
    });
    expect(oopFreqs[0]).toBe(0);
    expect(oopFreqs[1]).toBeCloseTo(28.0 * 0.2, 6);
    expect(oopFreqs[2]).toBeCloseTo(28.0 * 0.5, 6);
  });

  it("fits Gilbert linewidth alpha, inhomogeneous df0, and exposes Two-Magnon Scattering residual", () => {
    const alphaTrue = 0.008;
    const ellip = 1.25;
    const df0True = 0.14;
    const freqsGHz = [6, 8, 10, 12, 14, 16, 18, 20, 22];

    // Pure linear Gilbert data
    const linearFwhm = freqsGHz.map((f) => df0True + 2 * alphaTrue * ellip * f);
    const linFit = fitGilbertLinewidth(freqsGHz, linearFwhm, { ellipticity: ellip });
    expect(linFit.alpha).toBeCloseTo(alphaTrue, 6);
    expect(linFit.df0GHz).toBeCloseTo(df0True, 6);
    expect(linFit.slope).toBeCloseTo(2 * alphaTrue * ellip, 6);
    expect(linFit.tmsRmsGHz).toBeLessThan(1e-10);
    expect(linFit.rSquared).toBeCloseTo(1, 6);

    // Nonlinear Two-Magnon Scattering added
    const tmsFwhm = freqsGHz.map(
      (f) => df0True + 2 * alphaTrue * ellip * f + 0.25 * Math.atan(Math.max(0, f - 6) / 4.5),
    );
    const tmsFit = fitGilbertLinewidth(freqsGHz, tmsFwhm, {
      ellipticity: ellip,
      tmsOnsetGHz: 6,
    });
    expect(tmsFit.tmsRmsGHz).toBeGreaterThan(0.005);
    expect(tmsFit.tmsAmplitudeGHz).toBeGreaterThan(0.1);
    expect(tmsFit.tmsResidual).toHaveLength(freqsGHz.length);
  });

  it("computes TetraX-style virtual antenna coupling weights for uniform vs CPW vs mu-BLS spatial modes", () => {
    // Construct 1D chain of 40 points in x in [-2 um, +2 um]
    const nPts = 40;
    const positions = new Float64Array(nPts * 3);
    const zeros = new Float64Array(nPts);
    const symReX = new Float64Array(nPts);
    const antiReX = new Float64Array(nPts);
    const localReZ = new Float64Array(nPts);

    for (let i = 0; i < nPts; i++) {
      const xUm = -2.0 + (4.0 * i) / (nPts - 1);
      positions[3 * i] = xUm;
      positions[3 * i + 1] = 0;
      positions[3 * i + 2] = 0;
      symReX[i] = 1.0; // uniform symmetric bulk mode
      antiReX[i] = Math.sin((Math.PI * xUm) / 2.0); // antisymmetric odd mode (dark under uniform RF!)
      localReZ[i] = Math.exp(-(xUm * xUm) / (2 * 0.12 * 0.12)); // localized core mode in m_z (bright under mu-BLS!)
    }

    const modes: AntennaCouplingModeInput[] = [
      {
        id: "bulk-sym",
        frequencyGHz: 8.0,
        fwhmGHz: 0.4,
        spatialField: {
          reX: symReX, imX: zeros, reY: zeros, imY: zeros, reZ: zeros, imZ: zeros,
          positions, coordsUnit: "um",
        },
      },
      {
        id: "anti-odd",
        frequencyGHz: 11.0,
        fwhmGHz: 0.4,
        spatialField: {
          reX: antiReX, imX: zeros, reY: zeros, imY: zeros, reZ: zeros, imZ: zeros,
          positions, coordsUnit: "um",
        },
      },
      {
        id: "core-mz",
        frequencyGHz: 14.0,
        fwhmGHz: 0.4,
        spatialField: {
          reX: zeros, imX: zeros, reY: zeros, imY: zeros, reZ: localReZ, imZ: zeros,
          positions, coordsUnit: "um",
        },
      },
    ];

    const uniform = computeAntennaCouplingWeights(modes, "uniform", { polarization: "x" });
    expect(uniform.weights[0]!.eta).toBeCloseTo(1.0, 4); // symmetric bulk mode maximally bright
    expect(uniform.weights[1]!.eta).toBeLessThan(1e-6); // antisymmetric odd mode is DARK under uniform RF!
    expect(uniform.weights[2]!.eta).toBeLessThan(1e-6); // out-of-plane mode is DARK under x-RF
    expect(uniform.chiImag.length).toBe(uniform.freqsGHz.length);
    expect(uniform.chiReal.length).toBe(uniform.freqsGHz.length);

    // mu-BLS laser spot at origin (0, 0) lights up the localized m_z core mode!
    const ubls = computeAntennaCouplingWeights(modes, "ubls", {
      spotDiameterUm: 0.3,
      spotCenterUm: [0, 0],
    });
    expect(ubls.weights[2]!.eta).toBeCloseTo(1.0, 4);
    expect(ubls.weights[0]!.eta).toBeLessThan(1e-6);

    // CPW and Microstrip produce valid non-empty reconstructed chi'/chi'' spectra
    const cpw = computeAntennaCouplingWeights(modes, "cpw", { signalWidthUm: 1.5, gapUm: 0.8 });
    expect(cpw.freqsGHz.length).toBeGreaterThan(50);
    expect(cpw.chiImag.some((v) => v > 0)).toBe(true);
  });
});
