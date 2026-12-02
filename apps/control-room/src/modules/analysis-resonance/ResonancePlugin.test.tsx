import { describe, expect, it } from "vitest";

import {
  createAnalysisContextStore,
  createDerivedDatasetRegistry,
  type FolderBatchSweepMapPayload,
} from "@/kernel/analysis";
import { MU0 } from "@/shared/domain/analysis/magnonicsPhysics";
import { evalKittelCurveGHz } from "@/shared/domain/analysis/spectroscopyFitting";
import {
  buildFieldMapPixels,
  computeLockInDerivative,
  DEFAULT_RESONANCE_MATERIAL,
  formatResonanceNumber,
  generateResonancePythonSnippet,
  handleFieldMapPointPick,
  landeGFactorFromGamma,
  resolveResonanceBundle,
} from "./resonanceModel";
import { createResonanceModuleStore } from "./resonanceStore";

describe("analysis-resonance plugin (FMR, Virtual Antenna, Kittel & Gilbert Decision 2B)", () => {
  it("renders ANALYTIC MODEL Kittel & Gilbert guides pre-run and performs virtual antenna re-weighting", () => {
    const registry = createDerivedDatasetRegistry();

    const uniformBundle = resolveResonanceBundle({
      activeSource: null,
      activeDerivedDatasetId: null,
      registry,
      material: { ...DEFAULT_RESONANCE_MATERIAL },
      analyticOverlayEnabled: true,
      antennaPreset: "uniform",
      antennaConfig: { signalWidthUm: 2.0, gapUm: 1.0, standoffUm: 0.25, spotDiameterUm: 0.3 },
      useAntennaReweighting: true,
      fitModel: "lorentzian",
      fitChannel: "chi_imag",
      cursorWindowGHz: null,
    });

    expect(uniformBundle.isAnalyticSpectrum).toBe(true);
    expect(uniformBundle.spectrumBadge).toBe("ANALYTIC MODEL");
    expect(uniformBundle.spectrum.chiImag.length).toBeGreaterThan(50);
    expect(uniformBundle.spectrum.chiReal.length).toBe(uniformBundle.spectrum.chiImag.length);
    expect(uniformBundle.analyticKittelFreqsGHz.length).toBe(uniformBundle.analyticKittelFieldsT.length);
    expect(uniformBundle.analyticGilbertFwhmGHz.length).toBe(uniformBundle.analyticGilbertFreqsGHz.length);
    expect(uniformBundle.kittelFit).toBeNull();
    expect(uniformBundle.gilbertFit).toBeNull();

    // Virtual antenna selectivity: uniform RF couples predominantly to symmetric Kittel (m=0) mode,
    // while CPW / mu-BLS strongly boosts asymmetric (m=1) & localized modes
    const cpwBundle = resolveResonanceBundle({
      activeSource: null,
      activeDerivedDatasetId: null,
      registry,
      material: { ...DEFAULT_RESONANCE_MATERIAL },
      analyticOverlayEnabled: true,
      antennaPreset: "cpw",
      antennaConfig: { signalWidthUm: 1.5, gapUm: 0.8, standoffUm: 0.2 },
      useAntennaReweighting: true,
      fitModel: "lorentzian",
      fitChannel: "chi_imag",
      cursorWindowGHz: null,
    });

    const ublsBundle = resolveResonanceBundle({
      activeSource: null,
      activeDerivedDatasetId: null,
      registry,
      material: { ...DEFAULT_RESONANCE_MATERIAL },
      analyticOverlayEnabled: true,
      antennaPreset: "ubls",
      antennaConfig: { spotDiameterUm: 0.25 },
      useAntennaReweighting: true,
      fitModel: "lorentzian",
      fitChannel: "chi_imag",
      cursorWindowGHz: null,
    });

    const uniformM1 = uniformBundle.antennaResult.weights.find((w) => w.id === "analytic-de-1")!;
    const cpwM1 = cpwBundle.antennaResult.weights.find((w) => w.id === "analytic-de-1")!;
    const ublsM1 = ublsBundle.antennaResult.weights.find((w) => w.id === "analytic-de-1")!;
    expect(cpwM1.eta).toBeGreaterThan(uniformM1.eta * 3);
    expect(ublsM1.eta).toBeGreaterThan(uniformM1.eta * 3);
  });

  it("extracts separated chi''/chi' from fmr_spectrum and performs inline A/B Lorentzian & Dyson fits", () => {
    const registry = createDerivedDatasetRegistry();
    const sourceId = "saved-run:fmr-1";

    // Synthesize exact asymmetric Dyson lineshape at f_r = 12.5 GHz, FWHM = 0.6 GHz, phi = 0.45 rad
    const fResGHz = 12.5;
    const gammaHalf = 0.3;
    const phi = 0.45;
    const nPts = 180;
    const freqsHz: number[] = [];
    const chiImag: number[] = [];
    const chiReal: number[] = [];
    for (let i = 0; i < nPts; i++) {
      const fGHz = 9.0 + (i / (nPts - 1)) * 7.0;
      const df = fGHz - fResGHz;
      const denom = df * df + gammaHalf * gammaHalf;
      const dyson = (gammaHalf * gammaHalf * Math.cos(phi) + gammaHalf * df * Math.sin(phi)) / denom;
      const disp = (-gammaHalf * df) / denom;
      freqsHz.push(fGHz * 1e9);
      chiImag.push(dyson);
      chiReal.push(disp);
    }

    const ds = registry.register({
      cacheKey: "fmr-spec-1",
      label: "FMR Spectrum",
      parentSourceId: sourceId,
      parentSourceKind: "saved-run",
      datasetKind: "fmr_spectrum",
      recipe: {
        kind: "single-trajectory",
        spec: {
          path: "/runs/fmr1/m.zarr",
          baseline: "initial",
          roi_crop_absorber: false,
          window: "hann",
          zero_pad_factor: 1,
          component: "mx",
          operation: "temporal_fft",
          persist_to_results: false,
        },
      },
      payload: { freqsHz, chiReal, chiImag },
    });

    const bundle = resolveResonanceBundle({
      activeSource: {
        kind: "saved-run",
        id: sourceId,
        runId: "fmr-1",
        label: "FMR Run 1",
      },
      activeDerivedDatasetId: ds.id,
      registry,
      material: { ...DEFAULT_RESONANCE_MATERIAL },
      analyticOverlayEnabled: true,
      antennaPreset: "uniform",
      antennaConfig: {},
      useAntennaReweighting: false,
      fitModel: "dyson",
      fitChannel: "chi_imag",
      cursorWindowGHz: [10.5, 14.5],
    });

    expect(bundle.isAnalyticSpectrum).toBe(false);
    expect(bundle.spectrumBadge).toBe("SIMULATED");
    expect(bundle.peakFit.model).toBe("dyson");
    expect(bundle.peakFit.fResHz * 1e-9).toBeCloseTo(12.5, 2);
    expect(bundle.peakFit.fwhmHz * 1e-9).toBeCloseTo(0.6, 2);
    expect(bundle.peakFit.phaseRad).toBeCloseTo(phi, 2);
    expect(bundle.peakFit.rSquared).toBeGreaterThan(0.999);
    expect(bundle.peakFit.residuals).toHaveLength(nPts);
  });

  it("consumes folder_sweep_map from derivedDatasetRegistry, computes lock-in dP/dH, fits Kittel & Gilbert", () => {
    const registry = createDerivedDatasetRegistry();
    const sourceId = "folder-batch:h-sweep";

    const trueMs = 800e3;
    const trueMeffT = MU0 * trueMs;
    const trueHkT = 0.015;
    const trueAlpha = 0.012;
    const trueDf0 = 0.08;
    const paramValuesMt = [40, 80, 120, 160, 200, 240, 280];
    const fieldsT = paramValuesMt.map((mT) => mT * 1e-3);
    const trueFreqsGHz = evalKittelCurveGHz(fieldsT, {
      Meff_T: trueMeffT,
      Hk_T: trueHkT,
      gamma: DEFAULT_RESONANCE_MATERIAL.gamma,
    });

    const nFreq = 160;
    const frequenciesHz = new Array<number>(nFreq);
    for (let c = 0; c < nFreq; c++) {
      frequenciesHz[c] = (4.0 + (c / (nFreq - 1)) * 18.0) * 1e9;
    }

    const values = new Float64Array(fieldsT.length * nFreq);
    for (let r = 0; r < fieldsT.length; r++) {
      const fr = trueFreqsGHz[r]!;
      const fwhm = trueDf0 + 2 * trueAlpha * fr;
      const g = 0.5 * fwhm;
      const g2 = g * g;
      for (let c = 0; c < nFreq; c++) {
        const fGHz = frequenciesHz[c]! * 1e-9;
        const df = fGHz - fr;
        values[r * nFreq + c] = g2 / (df * df + g2);
      }
    }

    const sweepPayload: FolderBatchSweepMapPayload = {
      kind: "folder_sweep_map",
      sweepParamName: "H",
      sweepParamUnit: "mT",
      paramValues: paramValuesMt,
      memberPaths: paramValuesMt.map((v) => `/sweep/H_${v}mT.zarr`),
      frequenciesHz,
      values,
      shape: [fieldsT.length, nFreq],
      peakFrequenciesHz: trueFreqsGHz.map((f) => f * 1e9),
    };

    const ds = registry.register({
      cacheKey: "sweep-h-kittel",
      label: "Field Sweep P(H, f)",
      parentSourceId: sourceId,
      parentSourceKind: "folder-batch",
      datasetKind: "folder_sweep_map",
      recipe: {
        kind: "folder-batch",
        aggregationMode: "sweep-map",
        sweepParamName: "H",
        sweepParamUnit: "mT",
        memberCount: fieldsT.length,
        spec: {
          path: "/sweep",
          baseline: "initial",
          roi_crop_absorber: false,
          window: "hann",
          zero_pad_factor: 1,
          component: "mz",
          operation: "temporal_fft",
          persist_to_results: false,
        },
      },
      payload: sweepPayload,
    });

    const bundle = resolveResonanceBundle({
      activeSource: {
        kind: "folder-batch",
        id: sourceId,
        rootPath: "/sweep",
        label: "Field Sweep",
        memberPaths: sweepPayload.memberPaths,
        discoveryRevision: 1,
      },
      activeDerivedDatasetId: ds.id,
      registry,
      material: { ...DEFAULT_RESONANCE_MATERIAL, ellipticity: 1.0 },
      analyticOverlayEnabled: true,
      antennaPreset: "uniform",
      antennaConfig: {},
      useAntennaReweighting: false,
      fitModel: "lorentzian",
      fitChannel: "chi_imag",
      cursorWindowGHz: null,
    });

    expect(bundle.fieldMap.isSimulated).toBe(true);
    expect(bundle.fieldMap.nFields).toBe(7);
    expect(bundle.fieldMap.nFreqs).toBe(nFreq);

    // Lock-in derivative dP/dH contains both positive and negative lobes
    const lockIn = computeLockInDerivative(values, fieldsT, fieldsT.length, nFreq);
    let hasPos = false;
    let hasNeg = false;
    for (let i = 0; i < lockIn.length; i++) {
      if (lockIn[i]! > 0.1) hasPos = true;
      if (lockIn[i]! < -0.1) hasNeg = true;
    }
    expect(hasPos).toBe(true);
    expect(hasNeg).toBe(true);

    // Kittel fit recovers M_eff and H_k accurately
    expect(bundle.kittelFit).not.toBeNull();
    expect(bundle.kittelFit!.Meff_T).toBeCloseTo(trueMeffT, 1);
    expect(bundle.kittelFit!.Hk_T).toBeCloseTo(trueHkT, 1);
    expect(bundle.kittelFitGFactor!).toBeCloseTo(landeGFactorFromGamma(DEFAULT_RESONANCE_MATERIAL.gamma), 4);

    // Gilbert fit recovers damping alpha
    expect(bundle.gilbertFit).not.toBeNull();
    expect(bundle.gilbertFit!.alpha).toBeGreaterThan(0.008);
    expect(bundle.gilbertFit!.alpha).toBeLessThan(0.02);

    // Pixel buffers generate cleanly for both power and lock-in modes
    const powerPx = buildFieldMapPixels(bundle.fieldMap, "power");
    const lockInPx = buildFieldMapPixels(bundle.fieldMap, "lockin_dpdh");
    expect(powerPx.rgba.length).toBe(7 * nFreq * 4);
    expect(lockInPx.rgba.length).toBe(7 * nFreq * 4);
  });

  it("handles click focus, analytic-only notice, store updates, and Python export cleanly", () => {
    const store = createAnalysisContextStore();
    const registry = createDerivedDatasetRegistry();
    const resStore = createResonanceModuleStore();

    resStore.setAntennaPreset("microstrip");
    expect(resStore.get().antennaPreset).toBe("microstrip");
    expect(resStore.get().useAntennaReweighting).toBe(true);

    const analyticBundle = resolveResonanceBundle({
      activeSource: null,
      activeDerivedDatasetId: null,
      registry,
      material: resStore.get().material,
      analyticOverlayEnabled: true,
      antennaPreset: resStore.get().antennaPreset,
      antennaConfig: resStore.get().antennaConfig,
      useAntennaReweighting: true,
      fitModel: "lorentzian",
      fitChannel: "chi_imag",
      cursorWindowGHz: null,
    });

    handleFieldMapPointPick(0.22, 14.5, analyticBundle, store);
    expect(store.get().focus?.fieldValueT).toBe(0.22);
    expect(store.get().focus?.frequencyHz).toBe(14.5e9);
    expect(store.get().analyticOnlyNotice).toBe(true);

    expect(formatResonanceNumber(-1.5, 2, "mT")).toBe("\u22121.50\u2009mT");

    const py = generateResonancePythonSnippet(
      resStore.get().material,
      "microstrip",
      "lorentzian",
      analyticBundle.peakFit,
    );
    expect(py).toContain('antenna_preset = "microstrip"');
  });
});
