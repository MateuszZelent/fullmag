import { describe, expect, it } from "vitest";

import { DEFAULT_GAMMA_GHZ_PER_T, MU0 } from "./magnonicsPhysics";
import {
  computeAntennaCouplingWeights,
  evalAriasMillsTmsKernel,
  evalKittelCurveGHz,
  evalKittelEllipticity,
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

  it("keeps an unwrapped phase supplied with a polar-only response", () => {
    const spec = extractComplexSusceptibility({
      points: [{ frequency_hz: 1e9, response_amplitude: 1, response_phase: 7 }],
    });
    expect(spec.phaseRad).toEqual([7]);
  });

  it("uses the phase of the selected complex susceptibility and the applied-field sign", () => {
    const spec = extractComplexSusceptibility({
      susceptibility_tensor_provenance: {
        kind: "drive_projected_si_susceptibility",
        basis: "applied_field_a_per_m",
        volume_weighted: true,
      },
      points: [
        { frequency_hz: 2e9, susceptibility_tensor: [[0, -3]], response_phase: 1.25 },
        { frequency_hz: 3e9, susceptibility_tensor: [[-1, 1]], response_phase: 0 },
      ],
    });
    expect(spec.phaseRad[0]).toBeCloseTo(-Math.PI / 2);
    expect(spec.phaseRad[1]).toBeCloseTo(3 * Math.PI / 4);
    expect(spec.powerAbsKind).toBe("relative_omega_chi_imag");
    expect(spec.powerAbs[0]).toBeCloseTo(12 * Math.PI);
    expect(spec.powerAbs[1]).toBeCloseTo(-6 * Math.PI);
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

  it("fits OOP, PMA (negative Meff_T), and free-gamma Kittel curves accurately", () => {
    // 1. Out-of-plane geometry with fitted gamma
    const oopFields = [1.1, 1.25, 1.4, 1.55, 1.7, 1.85];
    const trueMeffOop = 0.95;
    const trueGammaOop = 29.4; // g ~ 2.10
    const oopFreqs = evalKittelCurveGHz(oopFields, {
      Meff_T: trueMeffOop,
      gamma: trueGammaOop,
      geometry: "oop",
    });
    const oopFit = fitKittelCurve(oopFields, oopFreqs, {
      geometry: "oop",
      fitGamma: true,
    });
    expect(oopFit.gammaFitted).toBe(true);
    expect(oopFit.gammaGHzPerT).toBeCloseTo(trueGammaOop, 4);
    expect(oopFit.Meff_T).toBeCloseTo(trueMeffOop, 4);
    expect(oopFit.rSquared).toBeGreaterThan(0.99999);

    // 2. PMA film (negative effective magnetization Meff_T = -0.35 T) in-plane hard-axis fields > |Meff_T|
    const pmaFields = [0.45, 0.55, 0.65, 0.75, 0.9, 1.1];
    const trueMeffPma = -0.35;
    const trueHkPma = 0.01;
    const pmaFreqs = evalKittelCurveGHz(pmaFields, {
      Meff_T: trueMeffPma,
      Hk_T: trueHkPma,
      gamma: DEFAULT_GAMMA_GHZ_PER_T,
      geometry: "in_plane",
    });
    const pmaFit = fitKittelCurve(pmaFields, pmaFreqs, {
      gamma: DEFAULT_GAMMA_GHZ_PER_T,
      geometry: "in_plane",
      fitGamma: true,
    });
    expect(pmaFit.gammaFitted).toBe(true);
    expect(pmaFit.gammaGHzPerT).toBeCloseTo(DEFAULT_GAMMA_GHZ_PER_T, 3);
    expect(pmaFit.Meff_T).toBeCloseTo(trueMeffPma, 3);
    expect(pmaFit.Hk_T).toBeCloseTo(trueHkPma, 3);
  });

  it("evaluates exact Kittel ellipticity, Arias-Mills TMS OOP suppression, and 1/alpha susceptibility scaling", () => {
    const Meff_T = MU0 * 800e3;
    const epsLow = evalKittelEllipticity(0.05, { Meff_T, geometry: "in_plane" });
    const epsHigh = evalKittelEllipticity(0.5, { Meff_T, geometry: "in_plane" });
    const epsOop = evalKittelEllipticity(1.2, { Meff_T, geometry: "oop" });
    expect(epsLow).toBeGreaterThan(epsHigh);
    expect(epsHigh).toBeGreaterThan(1.05);
    expect(epsOop).toBe(1.0);

    // Exact field-dependent ellipticity Gilbert regression recovers exact alpha
    const fieldsT = [0.05, 0.1, 0.15, 0.25, 0.35, 0.5];
    const freqs = evalKittelCurveGHz(fieldsT, { Meff_T, gamma: DEFAULT_GAMMA_GHZ_PER_T });
    const ellips = fieldsT.map((h) => evalKittelEllipticity(h, { Meff_T }));
    const alphaTrue = 0.0075;
    const df0True = 0.05;
    const exactFwhm = freqs.map((f, i) => df0True + 2 * alphaTrue * ellips[i]! * f);
    const fit = fitGilbertLinewidth(freqs, exactFwhm, {
      fieldEllipticities: ellips,
      Meff_T,
      gamma: DEFAULT_GAMMA_GHZ_PER_T,
      geometry: "in_plane",
    });
    expect(fit.alpha).toBeCloseTo(alphaTrue, 5);
    expect(fit.df0GHz).toBeCloseTo(df0True, 5);

    // Arias-Mills TMS kernel increases monotonically in-plane and strictly vanishes for OOP saturation
    const tms12 = evalAriasMillsTmsKernel(12, 28, "in_plane");
    const tms40 = evalAriasMillsTmsKernel(40, 28, "in_plane");
    expect(tms12).toBeCloseTo(0.3789, 3);
    expect(tms40).toBeGreaterThan(tms12);
    expect(tms40).toBeLessThan(Math.PI / 2);
    expect(evalAriasMillsTmsKernel(12, 28, "oop")).toBe(0);
    const oopTmsFit = fitGilbertLinewidth(freqs, exactFwhm, {
      fieldEllipticities: ellips.map(() => 1),
      Meff_T,
      geometry: "oop",
    });
    expect(oopTmsFit.tmsAmplitudeGHz).toBe(0);

    // Susceptibility peak height scales physically as 1/alpha (narrower FWHM -> higher chi'' peak)
    const sharp = computeAntennaCouplingWeights(
      [{ id: "m1", frequencyGHz: 10, fwhmGHz: 0.2, wavevectorRadPerUm: 0 }],
      "uniform",
      { freqsGHz: [10] },
    );
    const broad = computeAntennaCouplingWeights(
      [{ id: "m1", frequencyGHz: 10, fwhmGHz: 0.8, wavevectorRadPerUm: 0 }],
      "uniform",
      { freqsGHz: [10] },
    );
    expect(sharp.chiImag[0]! / broad.chiImag[0]!).toBeCloseTo(4.0, 4);
  });

  it("solves exact Smit-Beljers canted equilibrium for sub-saturation PMA and hard-axis fields, and marks OOP Hk fixed", () => {
    // Sub-saturation PMA film: mu0*Meff = -0.20 T, in-plane H = 0.10 T, gamma/2pi = 28 GHz/T
    // Exact canted equilibrium: sin(theta_M) = sqrt(1 - (0.10/0.20)^2) => cos(theta_M) = 0.5, theta_M = 60 deg
    // h_theta = 0.15 T, h_phi = 0.20 T => f = 28 * sqrt(0.03) = 4.849742 GHz
    const pmaFreqs = evalKittelCurveGHz([0.1], {
      Meff_T: -0.2,
      Hk_T: 0,
      gamma: 28.0,
      geometry: "in_plane",
    });
    expect(pmaFreqs[0]).toBeCloseTo(28.0 * Math.sqrt(0.15 * 0.2), 4);
    expect(pmaFreqs[0]).toBeCloseTo(4.84974, 3);

    // In-plane hard-axis below saturation (Hk_T = -0.05 T, B0 = 0.02 T < |Hk|)
    const hardAxis = evalKittelCurveGHz([0.02], {
      Meff_T: 1.0,
      Hk_T: -0.05,
      gamma: 28.0,
      geometry: "in_plane",
    });
    expect(hardAxis[0]!).toBeGreaterThan(3.0);

    // Single OOP sweep cannot separately identify Meff and Hk => hkFitted === false
    const oopFit = fitKittelCurve([1.2, 1.4, 1.6, 1.8], [5.6, 11.2, 16.8, 22.4], {
      geometry: "oop",
      gamma: 28.0,
    });
    expect(oopFit.hkFitted).toBe(false);
  });

  it("holds susceptibility tensor channel fixed across frequency and preserves physical vs proxy power provenance", () => {
    // Channel 0 ("xx") dominates at f0, channel 1 ("yy") dominates at f1.
    // Fixing channel "xx" or explicit projection must NEVER jump channels across frequency.
    const tensorSweep = {
      susceptibility_tensor_provenance: {
        mode: "drive_projected_si_susceptibility",
        channel: "xx",
      },
      absorbed_power_density_provenance: {
        physical_power_density: true,
        units: "W/m^3",
      },
      points: [
        {
          frequency_hz: 10e9,
          susceptibility_tensor: [
            [1.0, 5.0], // xx
            [0.1, 0.2], // xy
            [0.0, 0.0], // xz
            [0.1, 0.2], // yx
            [0.2, 0.5], // yy
            [0.0, 0.0], // yz
            [0.0, 0.0], // zx
            [0.0, 0.0], // zy
            [0.0, 0.0], // zz
          ],
          absorbed_power_density: 1200,
        },
        {
          frequency_hz: 12e9,
          susceptibility_tensor: [
            [0.4, 1.0], // xx (smaller than yy here, must stay selected!)
            [0.0, 0.0],
            [0.0, 0.0],
            [0.0, 0.0],
            [0.5, 9.0], // yy (larger at f1)
            [0.0, 0.0],
            [0.0, 0.0],
            [0.0, 0.0],
            [0.0, 0.0],
          ],
          absorbed_power_density: 800,
        },
      ],
    };

    const xxSpec = extractComplexSusceptibility(tensorSweep, { channel: "xx" });
    expect(xxSpec.chiImag).toEqual([5.0, 1.0]);
    expect(xxSpec.chiReal).toEqual([1.0, 0.4]);
    expect(xxSpec.isCalibratedSusceptibility).toBe(true);
    expect(xxSpec.powerAbsKind).toBe("physical_w_per_m3");
    expect(xxSpec.powerAbsUnit).toBe("W/m³");

    // Explicit drive/detect projection e_det^H chi e_rf along y extracts yy cleanly
    const yySpec = extractComplexSusceptibility(tensorSweep, {
      driveVector: [0, 1, 0],
      detectVector: [0, 1, 0],
    });
    expect(yySpec.chiImag).toEqual([0.5, 9.0]);

    // Proxy power provenance must NOT claim W/m^3
    const proxySweep = {
      ...tensorSweep,
      absorbed_power_density_provenance: {
        physical_power_density: false,
        units: "arb",
      },
    };
    const proxySpec = extractComplexSusceptibility(proxySweep, { channel: "xx" });
    expect(proxySpec.powerAbsKind).toBe("drive_projected_proxy");
    expect(proxySpec.powerAbsUnit).toBe("arb.");
  });

  it("recovers complete Gilbert+TMS parameters accurately with exact tmsOnsetGHz threshold", () => {
    const trueAlpha = 0.003;
    const trueDf0 = 0.04;
    const trueAmplitude = 0.5;
    const Meff_T = 1.0;
    const gamma = 28.0;
    const fMGHz = gamma * Meff_T;
    const onsetGHz = 6.0;
    const freqs = [4, 5, 6, 8, 10, 12, 14, 16, 18, 20];
    const ellips = freqs.map(() => 1.0);
    const fwhm = freqs.map(
      (f) =>
        trueDf0 +
        2 * trueAlpha * f +
        trueAmplitude * evalAriasMillsTmsKernel(Math.max(0, f - onsetGHz), fMGHz, "in_plane"),
    );

    const fit = fitGilbertLinewidth(freqs, fwhm, {
      fieldEllipticities: ellips,
      Meff_T,
      gamma,
      geometry: "in_plane",
      tmsOnsetGHz: onsetGHz,
    });

    expect(fit.tmsActive).toBe(true);
    expect(fit.tmsAlpha).toBeCloseTo(trueAlpha, 6);
    expect(fit.tmsDf0GHz).toBeCloseTo(trueDf0, 6);
    expect(fit.tmsAmplitudeGHz).toBeCloseTo(trueAmplitude, 6);
    expect(fit.tmsFitRmsGHz).toBeLessThan(1e-10);
    // Linear-only fit is kept separately and shows non-zero residual & inflated effective alpha
    expect(fit.alpha).toBeGreaterThan(trueAlpha + 0.002);
    expect(fit.tmsRmsGHz).toBeGreaterThan(0.005);
    // Exact onset threshold: points at f <= onsetGHz have zero TMS lift above combined linear baseline
    expect(fit.tmsCurveGHz[0]).toBeCloseTo(trueDf0 + 2 * trueAlpha * freqs[0]!, 8);
    expect(fit.tmsCurveGHz[2]).toBeCloseTo(trueDf0 + 2 * trueAlpha * freqs[2]!, 8);
  });

  it("computes positive absorbed power for exp(+i*omega*t) negative-Im susceptibility sweeps and antenna curves", () => {
    const expPlusSweep = {
      phase_convention: "exp_plus_i_omega_t",
      points: [
        { frequency_hz: 8e9, chi_real: 1.0, chi_imag: -0.5 },
        { frequency_hz: 10e9, chi_real: 0.0, chi_imag: -4.0 },
        { frequency_hz: 12e9, chi_real: -1.0, chi_imag: -0.5 },
      ],
    };
    const spec = extractComplexSusceptibility(expPlusSweep);
    expect(spec.timeConvention).toBe("exp_plus_i_omega_t");
    expect(spec.powerAbs[0]).toBeGreaterThan(0);
    expect(spec.powerAbs[1]).toBeCloseTo(2 * Math.PI * 10 * 4.0, 6);
    expect(spec.powerAbs[1]).toBeGreaterThan(spec.powerAbs[0]!);

    // Even when phase_convention is omitted, predominantly negative Im(chi) infers exp(+i*omega*t) cleanly.
    const unmarkedExpPlus = extractComplexSusceptibility({
      freqsHz: [8e9, 10e9, 12e9],
      chiReal: [1.0, 0.0, -1.0],
      chiImag: [-0.4, -3.5, -0.4],
    });
    expect(unmarkedExpPlus.timeConvention).toBe("exp_plus_i_omega_t");
    expect(unmarkedExpPlus.powerAbs[1]).toBeCloseTo(2 * Math.PI * 10 * 3.5, 6);

    // Virtual antenna coupling honors explicit exp_plus_i_omega_t convention cleanly.
    const ant = computeAntennaCouplingWeights(
      [{ id: "kittel", frequencyGHz: 10, fwhmGHz: 0.4, wavevectorRadPerUm: 0 }],
      "uniform",
      { freqsGHz: [10], timeConvention: "exp_plus_i_omega_t" },
    );
    expect(ant.chiImag[0]).toBeLessThan(0);
    expect(ant.powerAbs[0]).toBeGreaterThan(0);

    // Symmetric negative-going exp(+i*omega*t) absorption peak yields canonical |q| -> Infinity (not q = 0).
    const fTrue = 10.0e9;
    const gTrue = 0.25e9;
    const freqsHz = Array.from({ length: 101 }, (_, i) => (8.0 + i * 0.04) * 1e9);
    const negChiImag = freqsHz.map((f) => {
      const df = f - fTrue;
      return (-3.2 * gTrue * gTrue) / (df * df + gTrue * gTrue);
    });
    const negFit = fitResonancePeak(freqsHz, negChiImag, [8.5e9, 11.5e9], "fano");
    expect(negFit.converged).toBe(true);
    expect(negFit.fResHz).toBeCloseTo(fTrue, -5);
    expect(negFit.fwhmHz).toBeCloseTo(2 * gTrue, -5);
    expect(negFit.fanoQ).toBe(Number.POSITIVE_INFINITY);
  });
});
