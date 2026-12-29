import { describe, expect, it } from "vitest";

import {
  buildActiveStudySourceId,
  buildDerivedDatasetOwnerKey,
  createAnalysisContextStore,
  createDerivedDatasetRegistry,
  type FolderBatchSweepMapPayload,
} from "@/kernel/analysis";
import { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import { MU0 } from "@/shared/domain/analysis/magnonicsPhysics";
import {
  evalKittelCurveGHz,
  evalKittelEllipticity,
} from "@/shared/domain/analysis/spectroscopyFitting";
import {
  buildAnalyticResonanceModes,
  buildFieldMapPixels,
  computeFieldMapColumnBoundsPx,
  computeLockInDerivative,
  DEFAULT_RESONANCE_MATERIAL,
  extractAntennaModesFromEigenPayload,
  extractRidgeFromMatrix,
  formatResonanceNumber,
  generateResonancePythonSnippet,
  handleFieldMapPointPick,
  landeGFactorFromGamma,
  parseMagneticFieldSweepAxis,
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
      material: { ...DEFAULT_RESONANCE_MATERIAL, ellipticity: 1.0, useExactEllipticity: false },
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

  it("recovers exact Gilbert damping with field-dependent Kittel ellipticity, signed lock-in on descending sweeps, and high-res analytic map", () => {
    const registry = createDerivedDatasetRegistry();
    const sourceId = "folder-batch:h-sweep-exact";

    // Descending field sweep to verify signed dP/dH derivative!
    const paramValuesMt = [300, 250, 200, 150, 100, 50];
    const fieldsT = paramValuesMt.map((mT) => mT * 1e-3);
    const trueMeffT = MU0 * 800e3;
    const trueHkT = 0.01;
    const trueAlpha = 0.011;
    const trueDf0 = 0.06;
    const trueFreqsGHz = evalKittelCurveGHz(fieldsT, {
      Meff_T: trueMeffT,
      Hk_T: trueHkT,
      gamma: DEFAULT_RESONANCE_MATERIAL.gamma,
    });
    const trueEllip = fieldsT.map((h) =>
      evalKittelEllipticity(h, { Meff_T: trueMeffT, Hk_T: trueHkT }),
    );

    const nFreq = 220;
    const frequenciesHz = Array.from({ length: nFreq }, (_, c) => (4.0 + (c / (nFreq - 1)) * 18.0) * 1e9);
    const values = new Float64Array(fieldsT.length * nFreq);
    for (let r = 0; r < fieldsT.length; r++) {
      const fr = trueFreqsGHz[r]!;
      const fwhm = trueDf0 + 2 * trueAlpha * trueEllip[r]! * fr;
      const g = 0.5 * fwhm;
      const g2 = g * g;
      for (let c = 0; c < nFreq; c++) {
        const df = frequenciesHz[c]! * 1e-9 - fr;
        values[r * nFreq + c] = g2 / (df * df + g2);
      }
    }

    // Verify signed lock-in derivative matches ascending order at the same (H, f) point
    const ascFieldsT = [...fieldsT].reverse();
    const ascValues = new Float64Array(values.length);
    for (let r = 0; r < fieldsT.length; r++) {
      const srcRow = fieldsT.length - 1 - r;
      ascValues.set(values.subarray(srcRow * nFreq, (srcRow + 1) * nFreq), r * nFreq);
    }
    const lockDesc = computeLockInDerivative(values, fieldsT, fieldsT.length, nFreq);
    const lockAsc = computeLockInDerivative(ascValues, ascFieldsT, ascFieldsT.length, nFreq);
    // Interior row r=2 of descending corresponds to row (n-1-2)=3 of ascending
    for (let c = 0; c < nFreq; c++) {
      expect(lockDesc[2 * nFreq + c]).toBeCloseTo(lockAsc[3 * nFreq + c]!, 6);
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
      cacheKey: "sweep-exact-ellip",
      label: "Exact Ellipticity Sweep",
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
        label: "Exact Sweep",
        memberPaths: sweepPayload.memberPaths,
        discoveryRevision: 1,
      },
      activeDerivedDatasetId: ds.id,
      registry,
      material: { ...DEFAULT_RESONANCE_MATERIAL, useExactEllipticity: true },
      analyticOverlayEnabled: true,
      antennaPreset: "uniform",
      antennaConfig: {},
      useAntennaReweighting: false,
      fitModel: "lorentzian",
      fitChannel: "chi_imag",
      cursorWindowGHz: null,
    });

    expect(bundle.gilbertFit).not.toBeNull();
    expect(bundle.gilbertFit!.alpha).toBeCloseTo(trueAlpha, 3);
    expect(Math.abs(bundle.gilbertFit!.df0GHz - trueDf0)).toBeLessThan(0.01);

    // Analytic map is high-resolution (96 x 192) and supports OOP saturation range
    const oopBundle = resolveResonanceBundle({
      activeSource: null,
      activeDerivedDatasetId: null,
      registry: createDerivedDatasetRegistry(),
      material: { ...DEFAULT_RESONANCE_MATERIAL, geometry: "oop", H0_mT: 1200 },
      analyticOverlayEnabled: true,
      antennaPreset: "uniform",
      antennaConfig: {},
      useAntennaReweighting: true,
      fitModel: "lorentzian",
      fitChannel: "chi_imag",
      cursorWindowGHz: null,
    });
    expect(oopBundle.fieldMap.nFields).toBe(96);
    expect(oopBundle.fieldMap.nFreqs).toBe(192);
    expect(oopBundle.analyticGilbertFreqsGHz.every((f) => f > 0.05)).toBe(true);
    expect(oopBundle.analyticGilbertDeltaHmT.length).toBe(oopBundle.analyticGilbertFreqsGHz.length);
  });

  it("rejects non-magnetic sweeps (temperature K, categories) from Kittel/Gilbert/dP/dH while preserving P(param, f)", () => {
    const tempAxis = parseMagneticFieldSweepAxis("T", [100, 200, 300], "K");
    expect(tempAxis.isMagneticFieldAxis).toBe(false);
    expect(tempAxis.fieldQuantityKind).toBe("non_field");
    expect(tempAxis.fieldsT.every((v) => Number.isNaN(v))).toBe(true);
    expect(tempAxis.paramAxisDisplay).toEqual([100, 200, 300]);

    const catAxis = parseMagneticFieldSweepAxis("sample", ["runA", "runB", "runC"], "");
    expect(catAxis.isMagneticFieldAxis).toBe(false);
    expect(catAxis.isNumericAxis).toBe(false);
    expect(catAxis.categoryLabels).toEqual(["runA", "runB", "runC"]);
    expect(catAxis.fieldsT.every((v) => Number.isNaN(v))).toBe(true);

    // Non-mT magnetic units (Oe, kA/m) keep exact physical display values & displayScaleFromT
    const oeAxis = parseMagneticFieldSweepAxis("H", [1000, 2000, 3000], "Oe");
    expect(oeAxis.isMagneticFieldAxis).toBe(true);
    expect(oeAxis.fieldQuantityKind).toBe("field_strength_H");
    expect(oeAxis.fieldsT).toEqual([0.1, 0.2, 0.3]);
    expect(oeAxis.paramAxisDisplay).toEqual([1000, 2000, 3000]);
    expect(oeAxis.displayScaleFromT).toBeCloseTo(1e4, 6);

    const registry = createDerivedDatasetRegistry();
    const sourceId = "folder-batch:temp-scan";
    const nFreq = 50;
    const freqsHz = Array.from({ length: nFreq }, (_, i) => (8 + i * 0.1) * 1e9);
    const values = new Float64Array(3 * nFreq).fill(1.0);
    const ds = registry.register({
      cacheKey: "temp-scan-map",
      label: "Temperature Scan",
      parentSourceId: sourceId,
      parentSourceKind: "folder-batch",
      datasetKind: "folder_sweep_map",
      recipe: {
        kind: "folder-batch",
        aggregationMode: "sweep-map",
        sweepParamName: "T",
        sweepParamUnit: "K",
        memberCount: 3,
        spec: {
          path: "/temp",
          baseline: "initial",
          roi_crop_absorber: false,
          window: "hann",
          zero_pad_factor: 1,
          component: "mz",
          operation: "temporal_fft",
          persist_to_results: false,
        },
      },
      payload: {
        kind: "folder_sweep_map",
        sweepParamName: "T",
        sweepParamUnit: "K",
        paramValues: [100, 200, 300],
        memberPaths: ["/temp/100K.zarr", "/temp/200K.zarr", "/temp/300K.zarr"],
        frequenciesHz: freqsHz,
        values,
        shape: [3, nFreq],
        peakFrequenciesHz: [10e9, 9.8e9, 9.5e9],
      },
    });

    const bundle = resolveResonanceBundle({
      activeSource: {
        kind: "folder-batch",
        id: sourceId,
        rootPath: "/temp",
        label: "Temp Scan",
        memberPaths: ["/temp/100K.zarr", "/temp/200K.zarr", "/temp/300K.zarr"],
        discoveryRevision: 1,
      },
      activeDerivedDatasetId: ds.id,
      registry,
      material: { ...DEFAULT_RESONANCE_MATERIAL },
      analyticOverlayEnabled: true,
      antennaPreset: "uniform",
      antennaConfig: {},
      useAntennaReweighting: false,
      fitModel: "lorentzian",
      fitChannel: "chi_imag",
      cursorWindowGHz: null,
    });

    expect(bundle.fieldMap.isSimulated).toBe(true);
    expect(bundle.fieldMap.isMagneticFieldAxis).toBe(false);
    expect(bundle.fieldMap.hasValidLockIn).toBe(false);
    expect(bundle.kittelFit).toBeNull();
    expect(bundle.gilbertFit).toBeNull();
    expect(bundle.analyticKittelFieldsT).toEqual([]);
  });

  it("extracts exact FWHM on non-zero baseline (0.20 GHz, not 2.00 GHz) and excludes truncated peaks lacking crossings", () => {
    // Benchmark: P(f) = 1.0 + 1.0 / (1 + ((f - 10) / 0.1)^2) on f in [9, 11] GHz => true FWHM = 0.20 GHz
    const nFreq = 201;
    const freqsGHz = Array.from({ length: nFreq }, (_, c) => 9.0 + (2.0 * c) / (nFreq - 1));
    const mat = new Float64Array(2 * nFreq);
    for (let c = 0; c < nFreq; c++) {
      const f = freqsGHz[c]!;
      const df0 = (f - 10.0) / 0.1;
      mat[c] = 1.0 + 1.0 / (1 + df0 * df0);
      // Row 1: peak right at the left boundary (9.02 GHz) — left half-maximum crossing is missing!
      const df1 = (f - 9.02) / 0.15;
      mat[nFreq + c] = 1.0 + 1.0 / (1 + df1 * df1);
    }

    const ridge = extractRidgeFromMatrix([0.1, 0.2], freqsGHz, mat, 2, nFreq);
    expect(ridge.ridgeFreqsGHz[0]).toBeCloseTo(10.0, 3);
    expect(ridge.ridgeFwhmGHz[0]).toBeCloseTo(0.2, 3);
    expect(Number.isNaN(ridge.ridgeFwhmGHz[1])).toBe(true);
  });

  it("sorts descending sweeps ascending, positions irregular columns physically, flags duplicate dP/dH as NaN, uses finite-k DE ellipticity, and enforces source isolation", () => {
    // Irregular column placement: [0, 10, 100] mT places 10 mT at exactly 10% of plot width
    const bounds = computeFieldMapColumnBoundsPx([0, 10, 100], 50, 200);
    expect(bounds[0]!.centerPx).toBeCloseTo(50, 6);
    expect(bounds[1]!.centerPx).toBeCloseTo(50 + 0.1 * 200, 6);
    expect(bounds[2]!.centerPx).toBeCloseTo(250, 6);
    expect(bounds[1]!.pxLo).toBeCloseTo(50 + 0.05 * 200, 6);
    expect(bounds[1]!.pxHi).toBeCloseTo(50 + 0.55 * 200, 6);

    // Duplicate field rows produce NaN in lock-in derivative and transparent RGBA pixels
    const dupLockIn = computeLockInDerivative(new Float64Array([1, 2, 3, 4]), [0.1, 0.1], 2, 2);
    expect(Array.from(dupLockIn).every((v) => Number.isNaN(v))).toBe(true);

    // Finite-k DE mode uses exact finite-k ellipticity (FWHM ~ 0.364 GHz for default Permalloy, not k=0 0.379 GHz)
    const analyticModes = buildAnalyticResonanceModes(DEFAULT_RESONANCE_MATERIAL, {
      signalWidthUm: 2.0,
      gapUm: 1.0,
    });
    const deMode = analyticModes.find((m) => m.id === "analytic-de-1")!;
    expect(deMode.fwhmGHz!).toBeLessThan(0.372);
    expect(deMode.fwhmGHz!).toBeGreaterThan(0.355);

    // Source ownership & scoped eigen_spectrum wiring:
    // Source B has a sweep map, Source A has an eigen_spectrum dataset — activating A must ignore B's sweep map and use A's eigen modes!
    const registry = createDerivedDatasetRegistry();
    registry.register({
      cacheKey: "source-b-sweep",
      label: "Source B Sweep",
      parentSourceId: "saved-run:B",
      parentSourceKind: "saved-run",
      datasetKind: "folder_sweep_map",
      recipe: {
        kind: "folder-batch",
        aggregationMode: "sweep-map",
        sweepParamName: "H",
        sweepParamUnit: "mT",
        memberCount: 2,
        spec: {
          path: "/b",
          baseline: "initial",
          roi_crop_absorber: false,
          window: "hann",
          zero_pad_factor: 1,
          component: "mz",
          operation: "temporal_fft",
          persist_to_results: false,
        },
      },
      payload: {
        kind: "folder_sweep_map",
        sweepParamName: "H",
        sweepParamUnit: "mT",
        paramValues: [200, 100],
        memberPaths: ["/b/200.zarr", "/b/100.zarr"],
        frequenciesHz: [8e9, 10e9, 12e9],
        values: new Float64Array([0.1, 1, 0.1, 0.2, 0.8, 0.2]),
        shape: [2, 3],
        peakFrequenciesHz: [10e9, 10e9],
      },
    });
    registry.register({
      cacheKey: "source-a-eigen",
      label: "Source A Eigenmodes",
      parentSourceId: "saved-run:A",
      parentSourceKind: "saved-run",
      datasetKind: "eigen_spectrum",
      recipe: {
        kind: "single-trajectory",
        spec: {
          path: "/a",
          baseline: "initial",
          roi_crop_absorber: false,
          window: "hann",
          zero_pad_factor: 1,
          component: "mz",
          operation: "temporal_fft",
          persist_to_results: false,
        },
      },
      payload: {
        modes: [
          { id: "eig-0", label: "Fund", frequency_real_hz: 9.5e9, frequency_imag_hz: 0.12e9 },
          { id: "eig-1", label: "Radial", frequency_real_hz: 13.2e9, frequency_imag_hz: 0.18e9 },
        ],
      },
    });

    const bundleA = resolveResonanceBundle({
      activeSource: { kind: "saved-run", id: "saved-run:A", runId: "A", label: "Run A" },
      activeDerivedDatasetId: null,
      registry,
      material: { ...DEFAULT_RESONANCE_MATERIAL },
      analyticOverlayEnabled: true,
      antennaPreset: "uniform",
      antennaConfig: {},
      useAntennaReweighting: true,
      fitModel: "lorentzian",
      fitChannel: "chi_imag",
      cursorWindowGHz: null,
    });
    expect(bundleA.fieldMap.isSimulated).toBe(false); // did NOT steal Source B's map!
    expect(bundleA.spectrumBadge).toBe("ANTENNA RE-WEIGHTED");
    expect(bundleA.antennaResult.weights.map((w) => w.id)).toEqual(["eig-0", "eig-1"]);

    // Activating B sorts its descending [200, 100] mT sweep into ascending [100, 200] mT
    const bundleB = resolveResonanceBundle({
      activeSource: { kind: "saved-run", id: "saved-run:B", runId: "B", label: "Run B" },
      activeDerivedDatasetId: null,
      registry,
      material: { ...DEFAULT_RESONANCE_MATERIAL },
      analyticOverlayEnabled: true,
      antennaPreset: "uniform",
      antennaConfig: {},
      useAntennaReweighting: false,
      fitModel: "lorentzian",
      fitChannel: "chi_imag",
      cursorWindowGHz: null,
    });
    expect(bundleB.fieldMap.isSimulated).toBe(true);
    expect(bundleB.fieldMap.paramAxisDisplay).toEqual([100, 200]);

    // NaN pixels in buildFieldMapPixels render transparently (alpha = 0)
    const nanMap = {
      ...bundleB.fieldMap,
      powerMatrix: new Float64Array([Number.NaN, 1, 0.5, 0.2, 0.8, 0.2]),
    };
    const px = buildFieldMapPixels(nanMap, "power");
    // Row r=0, freqIdx=0 is at bottom-left: c = height - 1 = 2, r = 0
    const bottomLeftAlpha = px.rgba[(2 * 2 + 0) * 4 + 3];
    expect(bottomLeftAlpha).toBe(0);
  });

  it("does not auto-select or load a prior session epoch's temporal_fft derived dataset after session reopen", () => {
    const scopeA1 = "session=sess-a&epoch=ep-a1&request_scope_epoch=inst-1%3A1";
    const scopeA2 = "session=sess-a&epoch=ep-a2&request_scope_epoch=inst-1%3A2";
    const api = new ControlRoomApi({
      baseUrl: "https://resonance-scope.example/api",
      sessionId: "sess-a",
      expectedApiInstance: null,
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
    });
    api.setSessionScopeKey(scopeA1);

    const sourceIdA1 = buildActiveStudySourceId({
      apiBaseUrl: api.getBaseUrl(),
      sessionId: "sess-a",
      runId: "run-1",
      sessionScopeKey: scopeA1,
    });
    const sourceIdA2 = buildActiveStudySourceId({
      apiBaseUrl: api.getBaseUrl(),
      sessionId: "sess-a",
      runId: "run-1",
      sessionScopeKey: scopeA2,
    });

    const registry = createDerivedDatasetRegistry();
    const dsA1 = registry.register({
      cacheKey: "res-a1-fft",
      label: "A@1 12 GHz FFT",
      ownerKey: buildDerivedDatasetOwnerKey({ api, sessionScopeKey: scopeA1 }),
      parentSourceId: sourceIdA1,
      parentSourceKind: "active-study",
      datasetKind: "fmr_spectrum",
      recipe: {
        kind: "single-trajectory",
        spec: {
          path: "/a1/m.zarr",
          baseline: "initial",
          roi_crop_absorber: false,
          window: "hann",
          zero_pad_factor: 1,
          component: "mz",
          operation: "temporal_fft",
          persist_to_results: false,
        },
      },
      payload: {
        freqsHz: [10e9, 12e9, 14e9],
        chiReal: [-0.2, 0.0, 0.2],
        chiImag: [0.05, 1.0, 0.05],
      },
    });

    const bundleA1 = resolveResonanceBundle({
      activeSource: {
        kind: "active-study",
        id: sourceIdA1,
        sessionId: "sess-a",
        runId: "run-1",
        status: "completed",
        label: "Study A@1",
      },
      activeDerivedDatasetId: null,
      registry,
      material: { ...DEFAULT_RESONANCE_MATERIAL },
      analyticOverlayEnabled: true,
      antennaPreset: "uniform",
      antennaConfig: {},
      useAntennaReweighting: false,
      fitModel: "lorentzian",
      fitChannel: "chi_imag",
      cursorWindowGHz: null,
      api,
    });
    expect(bundleA1.isAnalyticSpectrum).toBe(false);
    expect(bundleA1.spectrumBadge).toBe("SIMULATED");
    expect(bundleA1.activeDerivedDataset?.id).toBe(dsA1.id);

    // Transition SAME sessionId & runId to A@2 -> MUST NOT auto-select or load A@1's 12 GHz FFT!
    api.setSessionScopeKey(scopeA2);

    const bundleA2NoSource = resolveResonanceBundle({
      activeSource: null,
      activeDerivedDatasetId: null,
      registry,
      material: { ...DEFAULT_RESONANCE_MATERIAL },
      analyticOverlayEnabled: true,
      antennaPreset: "uniform",
      antennaConfig: {},
      useAntennaReweighting: false,
      fitModel: "lorentzian",
      fitChannel: "chi_imag",
      cursorWindowGHz: null,
      api,
    });
    expect(bundleA2NoSource.isAnalyticSpectrum).toBe(true);
    expect(bundleA2NoSource.spectrumBadge).toBe("ANALYTIC MODEL");
    expect(bundleA2NoSource.activeDerivedDataset).toBeNull();

    const bundleA2ExplicitStaleId = resolveResonanceBundle({
      activeSource: {
        kind: "active-study",
        id: sourceIdA2,
        sessionId: "sess-a",
        runId: "run-1",
        status: "completed",
        label: "Study A@2",
      },
      activeDerivedDatasetId: dsA1.id,
      registry,
      material: { ...DEFAULT_RESONANCE_MATERIAL },
      analyticOverlayEnabled: true,
      antennaPreset: "uniform",
      antennaConfig: {},
      useAntennaReweighting: false,
      fitModel: "lorentzian",
      fitChannel: "chi_imag",
      cursorWindowGHz: null,
      api,
    });
    expect(bundleA2ExplicitStaleId.isAnalyticSpectrum).toBe(true);
    expect(bundleA2ExplicitStaleId.spectrumBadge).toBe("ANALYTIC MODEL");
    expect(bundleA2ExplicitStaleId.activeDerivedDataset).toBeNull();
  });

  it("consumes native run-scoped magnetic_response_sweep payload as SIMULATED spectrum", () => {
    const registry = createDerivedDatasetRegistry();
    const nativePayload = {
      points: [
        { frequency_hz: 1.0e9, chi_real: 0.2, chi_imag: 0.4 },
        { frequency_hz: 1.5e9, chi_real: 0.0, chi_imag: 2.5 },
        { frequency_hz: 2.0e9, chi_real: -0.2, chi_imag: 0.5 },
      ],
    };
    const bundle = resolveResonanceBundle({
      activeSource: {
        kind: "saved-run",
        id: "saved-run:fr-1",
        runId: "fr-1",
        label: "FMR #1",
      },
      activeDerivedDatasetId: null,
      registry,
      material: { ...DEFAULT_RESONANCE_MATERIAL },
      analyticOverlayEnabled: true,
      antennaPreset: "uniform",
      antennaConfig: {},
      useAntennaReweighting: false,
      fitModel: "lorentzian",
      fitChannel: "chi_imag",
      cursorWindowGHz: null,
      nativeResponseSweepPayload: nativePayload,
    });
    expect(bundle.isAnalyticSpectrum).toBe(false);
    expect(bundle.spectrumBadge).toBe("SIMULATED");
    expect(bundle.spectrum.freqsGHz).toEqual([1.0, 1.5, 2.0]);
  });

  it("extracts simulated antenna modes from spectrum.v2 samples[].modes[] and dataset items[] payloads", () => {
    const spectrumV2Modes = extractAntennaModesFromEigenPayload({
      samples: [
        {
          sample_index: 0,
          k_vec: [0, 0, 0],
          modes: [
            { raw_mode_index: 0, frequency_ghz: 5.42, linewidth_ghz: 0.12 },
            { mode_index: 1, frequency_real_hz: 7.15e9, frequency_imag_hz: 0.045e9 },
          ],
        },
      ],
    });
    expect(spectrumV2Modes).toHaveLength(2);
    expect(spectrumV2Modes[0]?.id).toBe(0);
    expect(spectrumV2Modes[0]?.frequencyGHz).toBeCloseTo(5.42, 4);
    expect(spectrumV2Modes[0]?.fwhmGHz).toBeCloseTo(0.12, 4);
    expect(spectrumV2Modes[1]?.id).toBe(1);
    expect(spectrumV2Modes[1]?.frequencyGHz).toBeCloseTo(7.15, 4);
    expect(spectrumV2Modes[1]?.fwhmGHz).toBeCloseTo(0.09, 4);

    const datasetItemModes = extractAntennaModesFromEigenPayload({
      items: [
        {
          item_kind: "eigen_mode",
          mode_index: 3,
          frequency_hz: 9.25e9,
          linewidth_hz: 1.5e8,
          effective_damping: 0.008,
        },
        {
          item_kind: "metadata_only",
          mode_index: 99,
          frequency_hz: 1.0e9,
        },
      ],
    });
    expect(datasetItemModes).toHaveLength(1);
    expect(datasetItemModes[0]?.id).toBe(3);
    expect(datasetItemModes[0]?.frequencyGHz).toBeCloseTo(9.25, 4);
    expect(datasetItemModes[0]?.fwhmGHz).toBeCloseTo(0.15, 4);
    expect(datasetItemModes[0]?.alphaEff).toBeCloseTo(0.008, 5);

    // Multi-sample field sweep MUST select a single sample (never sum resonances from
    // distinct bias fields onto one single-field FMR susceptibility spectrum).
    const multiSamplePayload = {
      samples: [
        {
          sample_index: 0,
          bias_field_t: 0.05,
          modes: [{ raw_mode_index: 0, frequency_ghz: 5.1 }],
        },
        {
          sample_index: 1,
          bias_field_t: 0.15,
          modes: [
            { raw_mode_index: 0, frequency_ghz: 11.4 },
            { raw_mode_index: 1, frequency_ghz: 13.2 },
          ],
        },
      ],
    };
    const nearestTo150mT = extractAntennaModesFromEigenPayload(multiSamplePayload, {
      targetFieldT: 0.15,
    });
    expect(nearestTo150mT).toHaveLength(2);
    expect(nearestTo150mT.map((m) => m.frequencyGHz)).toEqual([11.4, 13.2]);

    const defaultSample0 = extractAntennaModesFromEigenPayload(multiSamplePayload);
    expect(defaultSample0).toHaveLength(1);
    expect(defaultSample0[0]?.frequencyGHz).toBeCloseTo(5.1, 4);
  });

  it("marks analytic/antenna fallback uncalibrated, never fabricates Gilbert linewidths, and gates cuDSS provenance", () => {
    const registry = createDerivedDatasetRegistry();

    // 1. Analytic/antenna curve MUST report isCalibratedSusceptibility=false and isCudssProvenance=false,
    // and modes without explicit fwhmGHz MUST NOT fabricate Gilbert linewidth points from material.alpha.
    const noFwhmBundle = resolveResonanceBundle({
      activeSource: null,
      activeDerivedDatasetId: null,
      registry,
      material: { ...DEFAULT_RESONANCE_MATERIAL },
      analyticOverlayEnabled: true,
      antennaPreset: "uniform",
      antennaConfig: {},
      useAntennaReweighting: true,
      fitModel: "lorentzian",
      fitChannel: "chi_imag",
      cursorWindowGHz: null,
      simulatedModes: [
        { id: 0, frequencyGHz: 8.0 },
        { id: 1, frequencyGHz: 12.0 },
        { id: 2, frequencyGHz: 16.0 },
      ],
    });
    expect(noFwhmBundle.spectrum.isCalibratedSusceptibility).toBe(false);
    expect(noFwhmBundle.isCudssProvenance).toBe(false);
    expect(noFwhmBundle.gilbertPoints).toHaveLength(0);
    expect(noFwhmBundle.gilbertFit).toBeNull();

    // 2. Non-cuDSS simulated sweep keeps isCudssProvenance=false; cuDSS sweep sets it true.
    const krylovBundle = resolveResonanceBundle({
      activeSource: { kind: "saved-run", id: "saved-run:krylov", runId: "krylov", label: "Krylov" },
      activeDerivedDatasetId: null,
      registry,
      material: { ...DEFAULT_RESONANCE_MATERIAL },
      analyticOverlayEnabled: true,
      antennaPreset: "uniform",
      antennaConfig: {},
      useAntennaReweighting: false,
      fitModel: "lorentzian",
      fitChannel: "chi_imag",
      cursorWindowGHz: null,
      nativeResponseSweepPayload: {
        solver_method: "gpu_device_krylov",
        points: [
          { frequency_hz: 8e9, chi_real: 1, chi_imag: -1 },
          { frequency_hz: 10e9, chi_real: 0, chi_imag: -5 },
        ],
      },
    });
    expect(krylovBundle.isCudssProvenance).toBe(false);

    const cudssBundle = resolveResonanceBundle({
      activeSource: { kind: "saved-run", id: "saved-run:cudss", runId: "cudss", label: "cuDSS" },
      activeDerivedDatasetId: null,
      registry,
      material: { ...DEFAULT_RESONANCE_MATERIAL },
      analyticOverlayEnabled: true,
      antennaPreset: "uniform",
      antennaConfig: {},
      useAntennaReweighting: false,
      fitModel: "lorentzian",
      fitChannel: "chi_imag",
      cursorWindowGHz: null,
      nativeResponseSweepPayload: {
        direct_solver_package: "cudss",
        points: [
          { frequency_hz: 8e9, chi_real: 1, chi_imag: -1 },
          { frequency_hz: 10e9, chi_real: 0, chi_imag: -5 },
        ],
      },
    });
    expect(cudssBundle.isCudssProvenance).toBe(true);

    // 3. Separate solver.v1.json diagnostics payload also propagates cuDSS provenance,
    // and antenna re-weighting inherits exp_plus_i_omega_t sign convention from simulated sweep.
    const diagCudssBundle = resolveResonanceBundle({
      activeSource: { kind: "saved-run", id: "saved-run:diag", runId: "diag", label: "Diag" },
      activeDerivedDatasetId: null,
      registry,
      material: { ...DEFAULT_RESONANCE_MATERIAL },
      analyticOverlayEnabled: true,
      antennaPreset: "uniform",
      antennaConfig: {},
      useAntennaReweighting: false,
      fitModel: "lorentzian",
      fitChannel: "chi_imag",
      cursorWindowGHz: null,
      nativeResponseSweepPayload: {
        phase_convention: "exp_plus_i_omega_t",
        points: [
          { frequency_hz: 8e9, chi_real: 1, chi_imag: -1 },
          { frequency_hz: 10e9, chi_real: 0, chi_imag: -5 },
        ],
      },
      nativeSolverDiagnosticsPayload: {
        resolved_solver_method: "gpu_sparse_direct",
        direct_solver_package: "cudss",
      },
    });
    expect(diagCudssBundle.isCudssProvenance).toBe(true);

    const reweightedExpPlus = resolveResonanceBundle({
      activeSource: { kind: "saved-run", id: "saved-run:diag", runId: "diag", label: "Diag" },
      activeDerivedDatasetId: null,
      registry,
      material: { ...DEFAULT_RESONANCE_MATERIAL },
      analyticOverlayEnabled: true,
      antennaPreset: "uniform",
      antennaConfig: {},
      useAntennaReweighting: true,
      fitModel: "lorentzian",
      fitChannel: "chi_imag",
      cursorWindowGHz: null,
      simulatedModes: [{ id: 0, frequencyGHz: 10.0, fwhmGHz: 0.4 }],
      nativeResponseSweepPayload: {
        phase_convention: "exp_plus_i_omega_t",
        points: [
          { frequency_hz: 8e9, chi_real: 1, chi_imag: -1 },
          { frequency_hz: 10e9, chi_real: 0, chi_imag: -5 },
        ],
      },
    });
    expect(reweightedExpPlus.spectrum.timeConvention).toBe("exp_plus_i_omega_t");
    expect(reweightedExpPlus.spectrum.chiImag.some((v) => v < 0)).toBe(true);
    expect(reweightedExpPlus.spectrum.powerAbs.every((v) => v >= 0)).toBe(true);
  });
});
