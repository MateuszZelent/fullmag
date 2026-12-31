import { execFileSync } from "node:child_process";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";

import { dispersionAnalysisPlugin } from "./dispersionAnalysisPlugin";
import {
  buildCanonicalEigenModeFieldRef,
  getSavedModeAvailabilityForActiveRun,
} from "./fourierColormap";
import { dispersionModuleStore } from "./dispersionStore";
import { useDispersionSessionSync } from "./useDispersionSessionSync";

import {
  analysisRunCatalogStore,
  buildActiveStudySourceId,
  buildDerivedDatasetOwnerKey,
  createAnalysisContextStore,
  createDerivedDatasetRegistry,
  DEFAULT_ANALYTIC_ONLY_NOTICE_MESSAGE,
} from "@/kernel/analysis";
import { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import { KernelContext } from "@/kernel/KernelContext";
import { installSimulationPreparationTestDom } from "@/kernel/layout/simulationPreparationTestDom.test-support";
import type { KernelApi } from "@/kernel/types";
import type { AnalysisRunCatalogItem } from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import {
  evalDispersionFreqGHz,
  evalKalinikosSlavinFreqGHz,
  type DispersionModelId,
} from "@/shared/domain/analysis/magnonicsPhysics";
import type { TrajectoryPostprocessResult } from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import {
  buildDispersion3DScene,
  buildFourierDispersionHeatmap,
  computeNiceTicks,
  computeSkfSignalFitRange,
  DEFAULT_DISPERSION_MATERIAL,
  DISPERSION_MATERIAL_PRESETS,
  evaluateAnalyticOverlayCurvesForSkf,
  extractDispersionMaterialFromScene,
  extractFilteredSkfRidgePoints,
  formatScientificNumber,
  fullSkfHeatmapRange,
  generateDispersionPythonSnippet,
  handleDispersionPointPick,
  openDispersionFrequencySlice,
  isSkfRangeZoomed,
  panSkfViewRange,
  parseNativeFourierSpectrumPayload,
  resolveDispersionBundle,
  resolveWaveguideConfinement,
  zoomSkfViewRange,
} from "./dispersionModel";
import { createDispersionModuleStore } from "./dispersionStore";
import {
  buildCanonicalBlochModeFieldRef,
  jumpToBlochModeVisualization,
  jumpToFourierModeVisualization,
  syncBlochModeFieldSelection,
} from "./fourierColormap";

function makeBaseRecipe(operation: "dispersion_1d" | "dispersion_3d") {
  return {
    kind: "single-trajectory" as const,
    spec: {
      path: "/sim/py_film.zarr",
      baseline: "initial" as const,
      roi_crop_absorber: false,
      window: "hann" as const,
      zero_pad_factor: 1 as const,
      component: "mz" as const,
      operation,
      axis_angle_deg: 90,
      persist_to_results: false,
    },
  };
}

describe("analysis-dispersion plugin (Decision 2B & Review Focus #4)", () => {
  it("auto-renders Kalinikos-Slavin + DMI ANALYTIC MODEL 3D/IFC + caustics when no 2D grid exists", () => {
    const registry = createDerivedDatasetRegistry();
    const bundle = resolveDispersionBundle({
      activeSource: null,
      activeDerivedDatasetId: null,
      registry,
      material: { ...DEFAULT_DISPERSION_MATERIAL, D_int_mJpm2: 0 },
      uiRegime: "dipolar_de_bv",
      analyticOverlayEnabled: true,
      showPssw: true,
      f0GHz: null,
      pathKind: "de",
      angleDeg: 45,
      surfaceGridSize: 24,
      ifcGridSize: 36,
    });

    expect(bundle.isAnalyticModel).toBe(true);
    expect(bundle.hasSimulated2DGrid).toBe(false);
    expect(bundle.provenanceBadge).toBe("ANALYTIC MODEL");
    expect(bundle.surfaceGrid.psswFreqGHz?.length).toBe(24 * 24);
    expect(bundle.contours.length).toBeGreaterThanOrEqual(5);
    expect(bundle.caustics.isIsotropic).toBe(false);
    expect(bundle.caustics.inflections.length).toBeGreaterThan(0);
    expect(bundle.caustics.meanConeHalfAngleDeg).not.toBeNull();
    expect(bundle.caustics.maxFocusingGain).toBeGreaterThanOrEqual(1);

    // Z-sorted 3D Canvas2D scene includes back-to-front sorted quads (fundamental + PSSW), base IFCs, ROI box & f0 plane
    const scene = buildDispersion3DScene(
      bundle,
      560,
      360,
      { azimuthDeg: -38, elevationDeg: 28, zoom: 1.0 },
      { showPssw: true, showBaseIfcs: true, f0GHz: bundle.defaultF0GHz, selectedPoint: null },
    );
    expect(scene.quads.length).toBe(2 * 23 * 23);
    for (let i = 1; i < scene.quads.length; i++) {
      expect(scene.quads[i]!.depth).toBeGreaterThanOrEqual(scene.quads[i - 1]!.depth - 1e-12);
    }
    expect(scene.baseIfcSegments.length).toBeGreaterThan(10);
    expect(scene.roiBoxCorners).toHaveLength(4);
    expect(scene.f0PlaneCorners).toHaveLength(4);
  });

  it("maintains smooth DE |v_g(k)| across k = 0 (no downward cusp dip) and detects DMI non-reciprocity", () => {
    const registry = createDerivedDatasetRegistry();
    const bundle = resolveDispersionBundle({
      activeSource: null,
      activeDerivedDatasetId: null,
      registry,
      material: { ...DEFAULT_DISPERSION_MATERIAL, D_int_mJpm2: 1.2 },
      uiRegime: "dipolar_de_bv",
      analyticOverlayEnabled: true,
      showPssw: false,
      f0GHz: null,
      pathKind: "de",
      angleDeg: 45,
      surfaceGridSize: 28,
      ifcGridSize: 32,
    });

    const mid = Math.floor(bundle.path1D.k.length / 2);
    // Group velocity near k=0 must stay high & smooth (no artificial drop to 0)
    expect(bundle.path1D.vgKmPerS[mid]!).toBeGreaterThan(2.0);
    expect(bundle.path1D.vgKmPerS[mid - 1]!).toBeGreaterThan(2.0);
    expect(bundle.path1D.vgKmPerS[mid + 1]!).toBeGreaterThan(2.0);

    // Non-zero interfacial DMI creates non-reciprocity shift Delta f(k) = f(k) - f(-k)
    expect(bundle.nonReciprocity.maxAbsShiftGHz).toBeGreaterThan(0.1);
    expect(bundle.nonReciprocity.estimatedDintMJpm2).not.toBeNull();
    expect(bundle.nonReciprocity.estimatedDintMJpm2!).toBeCloseTo(1.2, 1);

    // OOP FVMSW regime (above saturation H0 = 1200 mT > mu0*Ms) is rotationally isotropic (zero caustics)
    const oopBundle = resolveDispersionBundle({
      activeSource: null,
      activeDerivedDatasetId: null,
      registry,
      material: { ...DEFAULT_DISPERSION_MATERIAL, H0_mT: 1200, theta_H_deg: 90 },
      uiRegime: "oop_fvmsw",
      analyticOverlayEnabled: true,
      showPssw: false,
      f0GHz: null,
      pathKind: "bz",
      angleDeg: 45,
      surfaceGridSize: 20,
      ifcGridSize: 24,
    });
    expect(oopBundle.physicsRegime).toBe("oop_fvmsw");
    expect(oopBundle.caustics.isIsotropic).toBe(true);
    expect(oopBundle.path1D.highSymmetryLabels.map((m) => m.label)).toEqual(["Γ", "X", "M", "Γ"]);
  });

  it("uses the configured PSSW order once in the fixed-axis analytical overlay", () => {
    const material = { ...DEFAULT_DISPERSION_MATERIAL, subbandIndex: 1 };
    const curves = evaluateAnalyticOverlayCurvesForSkf({
      kMin: -2, kMax: 2, material,
      physicsRegime: "dipolar_saddle", pathKind: "de", angleDeg: 90,
      modelShortName: "KS", secondaryBranchLabel: "PSSW n=2",
      includeSecondary: true, includeOrthogonalComparison: false,
    });
    const first = curves.primaryPoints[0]!;
    expect(first.freqGHz).toBeCloseTo(evalDispersionFreqGHz(0, first.kRadPerUm, material, 0, "dipolar_saddle"), 10);
    expect(curves.secondaryPoints[0]!.freqGHz).toBeCloseTo(
      evalDispersionFreqGHz(0, first.kRadPerUm, material, 1, "dipolar_saddle"), 10,
    );
  });

  it("Review Focus #4: clicking an analytic-only point emits analyticOnlyNotice gracefully without crashing", () => {
    const store = createAnalysisContextStore();
    const registry = createDerivedDatasetRegistry();
    const bundle = resolveDispersionBundle({
      activeSource: null,
      activeDerivedDatasetId: null,
      registry,
      material: { ...DEFAULT_DISPERSION_MATERIAL },
      uiRegime: "dipolar_de_bv",
      analyticOverlayEnabled: true,
      showPssw: false,
      f0GHz: null,
      pathKind: "de",
      angleDeg: 45,
      surfaceGridSize: 20,
      ifcGridSize: 24,
    });

    const outcome = handleDispersionPointPick(1.2, 2.4, bundle, store);
    expect(outcome.selectedPoint.isAnalyticOnly).toBe(true);
    expect(outcome.selectedPoint.grad.vgMagKmPerS).toBeGreaterThan(0);

    expect(store.get().analyticOnlyNotice).toBe(true);
    expect(store.get().analyticOnlyNoticeMessage).toBe(DEFAULT_ANALYTIC_ONLY_NOTICE_MESSAGE);
    expect(store.get().activeResultFieldRef).toBeNull();
    expect(store.get().focus?.kRadPerM).toEqual([1.2e6, 2.4e6]);
  });

  it("reads square and folded S(k,f) arrays in the native frequency-major order", () => {
    const registry = createDerivedDatasetRegistry();
    const sourceId = "file:square";
    const map = { shape: [3, 3], values: [0, 0, 0, 0, 0, 1, 0, 0, 0] };
    const ds = registry.register({
      cacheKey: "square", label: "Wave", parentSourceId: sourceId, parentSourceKind: "standalone-file",
      datasetKind: "dsf_1d", recipe: makeBaseRecipe("dispersion_1d"),
      payload: {
        operation: "dispersion_1d", frequencies_hz: [0, 2e9, 4e9], k_axis_rad_per_m: [-1e6, 0, 1e6],
        heatmap_2d: map, folded_k_axis_rad_per_m: [-1e6, 0, 1e6], folded_heatmap_2d: map,
      },
    });
    const data = resolveDispersionBundle({
      activeSource: { kind: "standalone-file", id: sourceId, path: "wave.zarr", format: "zarr_v2", label: "Wave" },
      activeDerivedDatasetId: ds.id, registry, material: { ...DEFAULT_DISPERSION_MATERIAL },
      uiRegime: "dipolar_de_bv", analyticOverlayEnabled: false, showPssw: false, f0GHz: null,
      pathKind: "de", angleDeg: 0, surfaceGridSize: 20, ifcGridSize: 24,
    });
    for (const heatmap of [data.simulated1DHeatmap, data.simulated1DFoldedHeatmap]) {
      expect(heatmap?.values[2 * 3 + 1]).toBe(1);
      expect(heatmap?.values[1 * 3 + 2]).toBe(0);
    }
  });

  it("projects 1D simulated S(k,f) ridge points onto ANALYTIC MODEL and consumes dsf_3d simulated 2D grids immediately", () => {
    const registry = createDerivedDatasetRegistry();
    const sourceId = "standalone-file:py-film";

    // 1. Register a 1D dsf_1d DerivedDataset -> projects simulated points onto ANALYTIC MODEL
    const kAxis1D = [-3e6, -1.5e6, 0, 1.5e6, 3e6];
    const freqs1D = [12e9, 14e9, 16e9, 18e9];
    const heatVals = new Array<number>(kAxis1D.length * freqs1D.length).fill(0.05);
    for (let ik = 0; ik < kAxis1D.length; ik++) {
      heatVals[ik * freqs1D.length + 2] = 0.95; // peak at 16 GHz
    }
    const dsf1dPayload: TrajectoryPostprocessResult = {
      cache_key: "dsf1d-test",
      cached: false,
      operation: "dispersion_1d",
      frequencies_hz: freqs1D,
      psd: [0.1, 0.2, 0.9, 0.1],
      chi_real: [],
      chi_imag: [],
      peaks: [],
      k_axis_rad_per_m: kAxis1D,
      k2_axis_rad_per_m: [],
      heatmap_2d: { values: heatVals, shape: [kAxis1D.length, freqs1D.length] },
      stft_times_s: [],
      python_script: "",
    };

    const ds1d = registry.register({
      cacheKey: "dsf1d-test",
      label: "1D DE S(k,f)",
      parentSourceId: sourceId,
      parentSourceKind: "standalone-file",
      datasetKind: "dsf_1d",
      recipe: makeBaseRecipe("dispersion_1d"),
      payload: dsf1dPayload,
    });

    const bundle1D = resolveDispersionBundle({
      activeSource: {
        kind: "standalone-file",
        id: sourceId,
        path: "/sim/py_film.zarr",
        format: "zarr_v2",
        label: "py_film.zarr",
      },
      activeDerivedDatasetId: ds1d.id,
      registry,
      material: { ...DEFAULT_DISPERSION_MATERIAL },
      uiRegime: "dipolar_de_bv",
      analyticOverlayEnabled: true,
      showPssw: false,
      f0GHz: null,
      pathKind: "de",
      angleDeg: 45,
      surfaceGridSize: 20,
      ifcGridSize: 24,
    });

    expect(bundle1D.isAnalyticModel).toBe(true);
    expect(bundle1D.provenanceBadge).toBe("ANALYTIC MODEL + 1D SIM");
    expect(bundle1D.simulated1DPoints).toHaveLength(5);
    expect(bundle1D.simulated1DHeatmap?.nK).toBe(5);

    // 2. Register a 2D dsf_3d DerivedDataset with mode_slice_2d -> consumes simulated 2D grid immediately
    const kzAxis = [-4e6, 0, 4e6];
    const kyAxis = [-4e6, 0, 4e6];
    const surfHz: number[] = [];
    for (let i = 0; i < kzAxis.length; i++) {
      for (let j = 0; j < kyAxis.length; j++) {
        const fGHz = evalKalinikosSlavinFreqGHz(
          kzAxis[i]! * 1e-6,
          kyAxis[j]! * 1e-6,
          DEFAULT_DISPERSION_MATERIAL,
        );
        surfHz.push(fGHz * 1e9);
      }
    }
    const dsf3dPayload: TrajectoryPostprocessResult = {
      cache_key: "dsf3d-test",
      cached: false,
      operation: "dispersion_3d",
      frequencies_hz: freqs1D,
      psd: [],
      chi_real: [],
      chi_imag: [],
      peaks: [],
      k_axis_rad_per_m: kzAxis,
      k2_axis_rad_per_m: kyAxis,
      surface_3d_freq_hz: {
        values: surfHz,
        shape: [kzAxis.length, kyAxis.length],
        focus_frequency_hz: 15e9,
      },
      mode_slice_2d: {
        amplitude: [1, 0.5, 0.5, 1],
        phase: [0, 1, -1, 0],
        nx: 2,
        ny: 2,
        focus_frequency_hz: 15e9,
      },
      stft_times_s: [],
      python_script: "",
    };

    const ds3d = registry.register({
      cacheKey: "dsf3d-test",
      label: "3D S(kz,ky,f)",
      parentSourceId: sourceId,
      parentSourceKind: "standalone-file",
      datasetKind: "dsf_3d",
      recipe: makeBaseRecipe("dispersion_3d"),
      hasSpatialModeSlice: true,
      payload: dsf3dPayload,
    });

    const bundle3D = resolveDispersionBundle({
      activeSource: {
        kind: "standalone-file",
        id: sourceId,
        path: "/sim/py_film.zarr",
        format: "zarr_v2",
        label: "py_film.zarr",
      },
      activeDerivedDatasetId: ds3d.id,
      registry,
      material: { ...DEFAULT_DISPERSION_MATERIAL },
      uiRegime: "dipolar_de_bv",
      analyticOverlayEnabled: true,
      showPssw: false,
      f0GHz: null,
      pathKind: "de",
      angleDeg: 45,
    });

    expect(bundle3D.hasSimulated2DGrid).toBe(true);
    expect(bundle3D.isAnalyticModel).toBe(false);
    expect(bundle3D.provenanceBadge).toBe("SIMULATED 2D");
    expect(bundle3D.hasSimulatedSpatialMode).toBe(true);

    const store = createAnalysisContextStore();
    const savedSlice = openDispersionFrequencySlice(bundle3D, store);
    expect(savedSlice).toMatchObject({
      sourceKind: "trajectory-mode-slice",
      sourceId,
      frequencyHz: 15e9,
      modeSlice2D: { nx: 2 },
    });
    expect(savedSlice?.kVectorRadPerM).toBeUndefined();
    expect(store.get().focus?.kRadPerM).toBeUndefined();

    handleDispersionPointPick(0, 2, bundle3D, store, {
      frequencyGHz: 16,
      fromSimulation: true,
    });
    expect(store.get().focus).toMatchObject({ frequencyHz: 16e9, kRadPerM: [0, 2e6] });
    expect(store.get().activeResultFieldRef).toBeNull();
    handleDispersionPointPick(3, -1, bundle3D, store, {
      frequencyGHz: 18,
      fromSimulation: true,
    });
    expect(store.get().activeResultFieldRef).toBeNull();
    expect(openDispersionFrequencySlice(bundle3D, store)?.id).toBe(savedSlice?.id);
    expect(store.get().focus?.frequencyHz).toBe(15e9);

  });

  it("manages dispersion module store, Unicode formatting, and Python export cleanly", () => {
    const modStore = createDispersionModuleStore();
    modStore.setUiRegime("oop_fvmsw");
    expect(modStore.get().uiRegime).toBe("oop_fvmsw");
    expect(modStore.get().material.theta_H_deg).toBe(90);

    modStore.patchMaterial({ D_int_mJpm2: 0.75, theta_H_deg: 0 });
    expect(modStore.get().uiRegime).toBe("dipolar_de_bv");
    expect(modStore.get().material.D_int_mJpm2).toBe(0.75);

    expect(formatScientificNumber(-3.25, 2, "GHz")).toBe("\u22123.25\u2009GHz");

    const py = generateDispersionPythonSnippet(modStore.get().material, "dipolar_de_bv", 15.2, "de");
    expect(py).toContain("D_int_mJpm2 = 0.75");
    expect(py).toContain("f0_GHz = 15.2000");
  });

  it("executes generated Python scripts for ALL 6 dispersion models and matches TypeScript f(0) and f_max", () => {
    const models: readonly DispersionModelId[] = [
      "ks_diagonal",
      "ks_matrix",
      "damon_eshbach",
      "herring_kittel",
      "exchange_only",
      "saf_bilayer",
    ];
    for (const model of models) {
      const material = {
        ...DEFAULT_DISPERSION_MATERIAL,
        model,
        ...(model === "saf_bilayer"
          ? {
              Ms: 1200e3,
              Aex: 15e-12,
              d_nm: 15,
              H0_mT: 50,
              Hk_inplane_mT: 5,
            }
          : {}),
      };
      const script = generateDispersionPythonSnippet(material, "dipolar_de_bv", 15.0, "de");
      const probe = `${script}\nprint(f"PROBE_F0={f_GHz[20,20]:.6f} PROBE_END={f_GHz[40,40]:.6f}")\n`;
      const stdout = execFileSync("python3", ["-c", probe], { encoding: "utf8" });
      const match = /PROBE_F0=([0-9.eE+-]+) PROBE_END=([0-9.eE+-]+)/.exec(stdout);
      expect(match).not.toBeNull();
      const pyF0 = Number(match![1]);
      const pyFEnd = Number(match![2]);
      const tsF0 = evalDispersionFreqGHz(0, 0, material, 0, "dipolar_saddle");
      const tsFEnd = evalDispersionFreqGHz(30.0, 4.5, material, 0, "dipolar_saddle");
      expect(pyF0).toBeCloseTo(tsF0, 3);
      expect(pyFEnd).toBeCloseTo(tsFEnd, 2);
    }

    // Verify pinned + discrete-FDM-exchange ks_matrix Python export also matches TypeScript
    const pinnedFdmMat = {
      ...DEFAULT_DISPERSION_MATERIAL,
      model: "ks_matrix" as const,
      pinningMode: "pinned" as const,
      matrixModeCount: 10,
      fdmCellSizeNm: 5,
    };
    const pinnedScript = generateDispersionPythonSnippet(pinnedFdmMat, "dipolar_de_bv", 15.0, "de");
    const pinnedOut = execFileSync(
      "python3",
      ["-c", `${pinnedScript}\nprint(f"PROBE_F0={f_GHz[20,20]:.6f} PROBE_END={f_GHz[40,40]:.6f}")\n`],
      { encoding: "utf8" },
    );
    const pinnedMatch = /PROBE_F0=([0-9.eE+-]+) PROBE_END=([0-9.eE+-]+)/.exec(pinnedOut);
    expect(pinnedMatch).not.toBeNull();
    expect(Number(pinnedMatch![1])).toBeCloseTo(evalDispersionFreqGHz(0, 0, pinnedFdmMat, 0, "dipolar_saddle"), 3);
    expect(Number(pinnedMatch![2])).toBeCloseTo(evalDispersionFreqGHz(30.0, 4.5, pinnedFdmMat, 0, "dipolar_saddle"), 2);
  });

  it("exposes 3D and PNG export commands and store dialog state", () => {
    const modStore = createDispersionModuleStore();
    expect(modStore.get().exportDialog).toBeNull();
    modStore.openExportDialog("3d", "3d");
    expect(modStore.get().exportDialog).toEqual({ target: "3d", mode: "3d" });
    modStore.openExportDialog("ifc-2d", "png");
    expect(modStore.get().exportDialog).toEqual({ target: "ifc-2d", mode: "png" });
    modStore.closeExportDialog();
    expect(modStore.get().exportDialog).toBeNull();

    const commandIds = (dispersionAnalysisPlugin.commands ?? []).map((c) => c.id);
    expect(commandIds).toContain("analysis.dispersion.export-png");
    expect(commandIds).toContain("analysis.dispersion.export-3d");
  });

  it("parses eigen_fourier_spectrum.v1, synthesizes I(k, f) heatmap, and matches CoFeB SP4 Kittel f(0)=1.067 GHz", () => {
    const cofebSp4 = DISPERSION_MATERIAL_PRESETS.find((p) => p.id === "cofeb_sp4");
    expect(cofebSp4).toBeDefined();
    const f0 = evalKalinikosSlavinFreqGHz(
      0,
      0,
      { ...DEFAULT_DISPERSION_MATERIAL, ...cofebSp4!.patch },
      0,
      "dipolar_saddle",
    );
    expect(f0).toBeCloseTo(1.0665, 2);

    const parsed = parseNativeFourierSpectrumPayload({
      schema_version: "eigen_fourier_spectrum.v1",
      weighting: "fem_volume",
      components: ["x", "y", "z"],
      k_vectors_rad_per_m: [
        [-20e6, 0, 0],
        [-10e6, 0, 0],
        [0, 0, 0],
        [10e6, 0, 0],
        [20e6, 0, 0],
      ],
      modes: [
        {
          mode_index: 0,
          frequency_hz: 1.07e9,
          intensity_total: [0.05, 0.2, 1.0, 0.2, 0.05],
          intensity_by_component: {
            x: [0.01, 0.05, 0.6, 0.05, 0.01],
            y: [0.0, 0.0, 0.0, 0.0, 0.0],
            z: [0.04, 0.15, 0.4, 0.15, 0.04],
          },
        },
        {
          mode_index: 1,
          frequency_hz: 1.8e9,
          intensity_total: [1.0, 0.15, 0.02, 0.15, 1.0],
          intensity_by_component: {
            x: [0.6, 0.1, 0.01, 0.1, 0.6],
            y: [0.0, 0.0, 0.0, 0.0, 0.0],
            z: [0.4, 0.05, 0.01, 0.05, 0.4],
          },
        },
      ],
    });
    expect(parsed).not.toBeNull();
    const grid = buildFourierDispersionHeatmap(parsed!, {
      component: "total",
      broadeningGHz: 0.1,
      nFreqBins: 80,
    });
    expect(grid.axisLabel).toBe("k_x (rad/μm)");
    expect(grid.nK).toBe(5);
    expect(grid.nF).toBe(80);
    expect(grid.modePeaks).toHaveLength(2);
    expect(grid.modePeaks[0]!.kCoordRadPerUm).toBeCloseTo(0, 6);
    expect(Math.abs(grid.modePeaks[1]!.kCoordRadPerUm)).toBeCloseTo(20, 6);
    expect(grid.simulated1DPoints.length).toBeGreaterThanOrEqual(2);

    const sharpGrid = buildFourierDispersionHeatmap(parsed!, {
      component: "total",
      broadeningGHz: 0.005,
      kernel: "gaussian",
      nFreqBins: 600,
    });
    expect(sharpGrid.nF).toBe(600);
    // Gaussian tails decay far more sharply away from f0 than Lorentzian tails.
    const midIdx = Math.floor(sharpGrid.nF / 2);
    expect(sharpGrid.linearValues[2 * sharpGrid.nF + midIdx]!).toBeLessThan(1e-6);

    // Bundle provenance uses true eigenmode count (2), not symmetric ±k marker count (3).
    const emptyReg = createDerivedDatasetRegistry();
    const fourierBundle = resolveDispersionBundle({
      activeSource: null,
      activeDerivedDatasetId: null,
      registry: emptyReg,
      material: { ...DEFAULT_DISPERSION_MATERIAL, ...cofebSp4!.patch },
      uiRegime: "dipolar_de_bv",
      analyticOverlayEnabled: true,
      showPssw: false,
      f0GHz: null,
      pathKind: "de_bv_angle",
      angleDeg: 0,
      nativeFourierHeatmap: grid.heatmap1D,
      nativeFourierPoints: grid.simulated1DPoints,
      nativeFourierModeCount: parsed!.modes.length,
    });
    expect(fourierBundle.hasSimulatedFourierSpectrum).toBe(true);
    expect(fourierBundle.simulatedFourierModeCount).toBe(2);
    expect(fourierBundle.provenanceBadge).toBe("SIMULATED FEM + MODEL");
    expect(fourierBundle.provenanceSummary).toContain("2 modes");
  });

  it("does not auto-select or load a prior session epoch's dispersion_1d derived dataset after session reopen", () => {
    const scopeA1 = "session=sess-a&epoch=ep-a1&request_scope_epoch=inst-1%3A1";
    const scopeA2 = "session=sess-a&epoch=ep-a2&request_scope_epoch=inst-1%3A2";
    const api = new ControlRoomApi({
      baseUrl: "https://dispersion-scope.example/api",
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
    const kzAxis = [-4e6, 0, 4e6];
    const kyAxis = [-4e6, 0, 4e6];
    const surfHz = [10e9, 11e9, 12e9, 11e9, 12e9, 13e9, 12e9, 13e9, 14e9];
    const simResult: TrajectoryPostprocessResult = {
      cache_key: "disp-a1",
      cached: false,
      operation: "dispersion_3d",
      frequencies_hz: [10e9, 12e9, 14e9],
      psd: [],
      chi_real: [],
      chi_imag: [],
      peaks: [],
      k_axis_rad_per_m: kzAxis,
      k2_axis_rad_per_m: kyAxis,
      surface_3d_freq_hz: {
        values: surfHz,
        shape: [kzAxis.length, kyAxis.length],
      },
      stft_times_s: [],
      python_script: "",
    };
    const dsA1 = registry.register({
      cacheKey: "disp-a1",
      label: "A@1 Dispersion 3D",
      ownerKey: buildDerivedDatasetOwnerKey({ api, sessionScopeKey: scopeA1 }),
      parentSourceId: sourceIdA1,
      parentSourceKind: "active-study",
      datasetKind: "dsf_3d",
      recipe: makeBaseRecipe("dispersion_3d"),
      payload: simResult,
    });

    const bundleA1 = resolveDispersionBundle({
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
      material: { ...DEFAULT_DISPERSION_MATERIAL },
      uiRegime: "dipolar_de_bv",
      analyticOverlayEnabled: true,
      showPssw: true,
      f0GHz: null,
      pathKind: "de",
      angleDeg: 45,
      surfaceGridSize: 16,
      ifcGridSize: 16,
      api,
    });
    expect(bundleA1.isAnalyticModel).toBe(false);
    expect(bundleA1.activeDerivedDataset?.id).toBe(dsA1.id);

    // Transition SAME sessionId & runId to A@2 -> MUST NOT auto-select or load A@1's dispersion dataset!
    api.setSessionScopeKey(scopeA2);

    const bundleA2NoSource = resolveDispersionBundle({
      activeSource: null,
      activeDerivedDatasetId: null,
      registry,
      material: { ...DEFAULT_DISPERSION_MATERIAL },
      uiRegime: "dipolar_de_bv",
      analyticOverlayEnabled: true,
      showPssw: true,
      f0GHz: null,
      pathKind: "de",
      angleDeg: 45,
      surfaceGridSize: 16,
      ifcGridSize: 16,
      api,
    });
    expect(bundleA2NoSource.isAnalyticModel).toBe(true);
    expect(bundleA2NoSource.activeDerivedDataset).toBeNull();

    const bundleA2ExplicitStaleId = resolveDispersionBundle({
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
      material: { ...DEFAULT_DISPERSION_MATERIAL },
      uiRegime: "dipolar_de_bv",
      analyticOverlayEnabled: true,
      showPssw: true,
      f0GHz: null,
      pathKind: "de",
      angleDeg: 45,
      surfaceGridSize: 16,
      ifcGridSize: 16,
      api,
    });
    expect(bundleA2ExplicitStaleId.isAnalyticModel).toBe(true);
    expect(bundleA2ExplicitStaleId.activeDerivedDataset).toBeNull();
  });

  it("supports S(k, f) heatmap fit-signal, cursor-anchored zoom, pan, and Kalinikos-Slavin + Kittel FMR overlays", () => {
    const nK = 101;
    const nF = 81;
    const kAxisRadPerUm = Array.from({ length: nK }, (_, i) => -600 + (i / (nK - 1)) * 1200);
    const freqAxisGHz = Array.from({ length: nF }, (_, j) => (j / (nF - 1)) * 40);
    const values = new Float64Array(nK * nF);
    // Inject synthetic DE V-branch signal inside |k| <= 140 rad/um, f in [9.5, 30] GHz
    for (let ik = 0; ik < nK; ik++) {
      const k = kAxisRadPerUm[ik]!;
      if (Math.abs(k) > 140) continue;
      const fBranch = 9.5 + (Math.abs(k) / 140) * 20.5;
      const jf = Math.round((fBranch / 40) * (nF - 1));
      if (jf >= 0 && jf < nF) {
        values[ik * nF + jf] = 1.0;
      }
    }
    const heatmap = {
      kAxisRadPerUm,
      freqAxisGHz,
      values,
      nK,
      nF,
      label: "py_sw_de.h5",
      axisAngleDeg: 0,
    };

    const full = fullSkfHeatmapRange(heatmap);
    expect(full).toEqual({ kMin: -600, kMax: 600, fMin: 0, fMax: 40 });
    expect(isSkfRangeZoomed(full, full)).toBe(false);

    const fitted = computeSkfSignalFitRange(heatmap);
    expect(isSkfRangeZoomed(fitted, full)).toBe(true);
    expect(fitted.kMin).toBeLessThan(-140);
    expect(fitted.kMax).toBeGreaterThan(140);
    expect(fitted.kMax).toBeLessThan(250);
    expect(fitted.fMax).toBeGreaterThan(30);
    expect(fitted.fMax).toBeLessThanOrEqual(40);

    // Cursor-anchored zoom preserves the anchor point's relative position
    const zoomed = zoomSkfViewRange(fitted, full, 50, 15, 0.5, 0.5);
    expect(zoomed.kMax - zoomed.kMin).toBeCloseTo(0.5 * (fitted.kMax - fitted.kMin), 5);
    expect((50 - zoomed.kMin) / (zoomed.kMax - zoomed.kMin)).toBeCloseTo(
      (50 - fitted.kMin) / (fitted.kMax - fitted.kMin),
      5,
    );

    // 2D pan translates while preserving span and staying clamped within full extent
    const panned = panSkfViewRange(zoomed, full, 25, -3);
    expect(panned.kMax - panned.kMin).toBeCloseTo(zoomed.kMax - zoomed.kMin, 6);
    expect(panned.kMin).toBeGreaterThanOrEqual(full.kMin);
    expect(panned.kMax).toBeLessThanOrEqual(full.kMax);
    expect(panned.fMin).toBeGreaterThanOrEqual(full.fMin);
    expect(panned.fMax).toBeLessThanOrEqual(full.fMax);

    const ticks = computeNiceTicks(-160, 160, 5);
    expect(ticks).toContain(0);
    expect(ticks.length).toBeGreaterThanOrEqual(3);

    // Analytical Kalinikos-Slavin + Kittel FMR overlay for Py 5 nm @ 0.1 T
    const pyMaterial = {
      ...DEFAULT_DISPERSION_MATERIAL,
      Ms: 800e3,
      Aex: 13e-12,
      H0_mT: 100,
      d_nm: 5,
      theta_H_deg: 0,
      D_int_mJpm2: 0,
      alpha: 0.008,
    };
    const overlays = evaluateAnalyticOverlayCurvesForSkf({
      kMin: -150,
      kMax: 150,
      material: pyMaterial,
      physicsRegime: "dipolar_saddle",
      pathKind: "de",
      angleDeg: 0,
      modelShortName: "Kalinikos–Slavin",
      secondaryBranchLabel: "PSSW n=1",
      includeSecondary: true,
      includeOrthogonalComparison: true,
      sampleCount: 121,
    });
    // Kittel f0 = 28.025 * sqrt(0.1 * (0.1 + 1.0053)) ≈ 9.317 GHz
    expect(overlays.fKittelGHz).toBeCloseTo(9.32, 1);
    expect(overlays.primaryPoints).toHaveLength(121);
    expect(overlays.secondaryPoints).toHaveLength(121);
    expect(overlays.comparisonPoints).toHaveLength(121);
    const fAtZero = overlays.primaryPoints[60]!.freqGHz;
    const fAtHighK = overlays.primaryPoints[120]!.freqGHz;
    expect(fAtZero).toBeCloseTo(overlays.fKittelGHz, 2);
    expect(fAtHighK).toBeGreaterThan(22);
    // BV branch at moderate k sits below DE branch
    expect(overlays.comparisonPoints[75]!.freqGHz).toBeLessThan(overlays.primaryPoints[75]!.freqGHz);
  });

  it("extracts active study material, Zeeman field, and thickness and syncs without clobbering manual edits", () => {
    const extracted = extractDispersionMaterialFromScene({
      materials: [
        {
          id: "py",
          name: "Permalloy (Ni80Fe20)",
          properties: { Ms: 800000, Aex: 1.3e-11, alpha: 0.008 },
        },
      ],
      objects: [
        {
          id: "py-film",
          name: "Py_film",
          geometry: { kind: "box", size: [2e-6, 2e-7, 5e-9] },
        },
      ],
      study: {
        external_field: [0, 0.1, 0],
      },
    });
    expect(extracted).not.toBeNull();
    expect(extracted!.patch.Ms).toBe(800000);
    expect(extracted!.patch.Aex).toBe(1.3e-11);
    expect(extracted!.patch.H0_mT).toBe(100);
    expect(extracted!.patch.theta_H_deg).toBe(0);
    expect(extracted!.patch.d_nm).toBe(5);

    const store = createDispersionModuleStore();
    expect(store.syncMaterialFromStudy(extracted!.patch, extracted!.summary, false)).toBe(true);
    expect(store.get().material.H0_mT).toBe(100);
    expect(store.get().material.d_nm).toBe(5);
    expect(store.get().syncedStudySummary).toContain("100 mT");

    // Manual edit locks out automatic sync unless forced
    store.patchMaterial({ H0_mT: 250 });
    expect(store.get().userEditedMaterial).toBe(true);
    expect(store.syncMaterialFromStudy(extracted!.patch, extracted!.summary, false)).toBe(false);
    expect(store.get().material.H0_mT).toBe(250);
    expect(store.syncMaterialFromStudy(extracted!.patch, extracted!.summary, true)).toBe(true);
    expect(store.get().material.H0_mT).toBe(100);
    expect(extracted!.patch.waveguideWidthNm).toBe(200);
  });

  it("models 2D rectangular waveguide confinement (auto demag, Guslienko w_eff, n_y=2,4 subbands, FDM Δx) and filters Sim Ridge SNR/cutoff artifacts", () => {
    const pyWg = {
      ...DEFAULT_DISPERSION_MATERIAL,
      Ms: 800e3,
      Aex: 13e-12,
      H0_mT: 100,
      d_nm: 5,
      theta_H_deg: 0,
      D_int_mJpm2: 0,
      alpha: 0.008,
      waveguideWidthNm: 200,
      waveguideHintMode: "auto_demag" as const,
      waveguideHint_mT: null,
      fdmCellSizeNm: 5,
    };

    const wgDe = resolveWaveguideConfinement(pyWg, "de");
    expect(wgDe.active).toBe(true);
    expect(wgDe.demagField_mT).toBeCloseTo(-16.0, 1);
    expect(wgDe.internalField_mT).toBeCloseTo(84.0, 1);
    expect(wgDe.effectiveWidthNm).toBeCloseTo(213.3, 0);
    expect(wgDe.kPerpFundamentalRadPerUm).toBeCloseTo(14.73, 1);

    const wgBv = resolveWaveguideConfinement(pyWg, "bv");
    expect(wgBv.demagField_mT).toBe(0);
    expect(wgBv.internalField_mT).toBe(100);

    const wgCustom = resolveWaveguideConfinement(
      { ...pyWg, waveguideHintMode: "custom", waveguideHint_mT: 80.6 },
      "de",
    );
    expect(wgCustom.internalField_mT).toBeCloseTo(80.6, 3);

    const overlaysWg = evaluateAnalyticOverlayCurvesForSkf({
      kMin: -120,
      kMax: 120,
      material: pyWg,
      physicsRegime: "dipolar_saddle",
      pathKind: "de",
      angleDeg: 0,
      modelShortName: "Kalinikos–Slavin",
      secondaryBranchLabel: "PSSW n=1",
      includeSecondary: false,
      includeOrthogonalComparison: false,
      showTransverseSubbands: true,
      sampleCount: 121,
    });

    // Waveguide cutoff f_c(k=0, n_y=0) drops below infinite-film Kittel f0 (9.32 GHz -> ~8.71 GHz)
    expect(overlaysWg.fKittelGHz).toBeCloseTo(9.32, 1);
    expect(overlaysWg.fWaveguideCutoffGHz).not.toBeNull();
    expect(overlaysWg.fWaveguideCutoffGHz!).toBeLessThan(overlaysWg.fKittelGHz - 0.4);
    expect(overlaysWg.fWaveguideCutoffGHz!).toBeCloseTo(8.71, 1);
    expect(overlaysWg.transverseSubbands).toHaveLength(2);
    expect(overlaysWg.transverseSubbands[0]!.modeNy).toBe(2);
    expect(overlaysWg.transverseSubbands[1]!.modeNy).toBe(4);
    // Higher transverse modes sit strictly above fundamental at k = 0
    const mid = 60;
    const f0 = overlaysWg.primaryPoints[mid]!.freqGHz;
    const f2 = overlaysWg.transverseSubbands[0]!.points[mid]!.freqGHz;
    const f4 = overlaysWg.transverseSubbands[1]!.points[mid]!.freqGHz;
    expect(f2).toBeGreaterThan(f0 + 1.5);
    expect(f4).toBeGreaterThan(f2 + 2.5);

    // FDM discrete exchange (dx = 5 nm) softens high-k frequency slightly compared to continuum
    const overlaysCont = evaluateAnalyticOverlayCurvesForSkf({
      kMin: -120,
      kMax: 120,
      material: { ...pyWg, fdmCellSizeNm: undefined },
      physicsRegime: "dipolar_saddle",
      pathKind: "de",
      angleDeg: 0,
      modelShortName: "Kalinikos–Slavin",
      secondaryBranchLabel: "PSSW n=1",
      includeSecondary: false,
      includeOrthogonalComparison: false,
      showTransverseSubbands: false,
      sampleCount: 121,
    });
    expect(overlaysWg.primaryPoints[120]!.freqGHz).toBeLessThan(
      overlaysCont.primaryPoints[120]!.freqGHz - 0.15,
    );

    // SNR + constant-frequency cutoff artifact ridge filter
    const nK = 65;
    const nF = 81;
    const kAxis = Array.from({ length: nK }, (_, i) => -320 + (i / (nK - 1)) * 640);
    const fAxis = Array.from({ length: nF }, (_, j) => (j / (nF - 1)) * 40);
    const norm = new Float64Array(nK * nF);
    const jfCutoff = Math.round((30 / 40) * (nF - 1)); // 30 GHz sinc-cutoff artifact
    for (let ik = 0; ik < nK; ik++) {
      const k = kAxis[ik]!;
      // Low-level background + ubiquitous 30 GHz horizontal Gibbs cutoff line
      for (let jf = 0; jf < nF; jf++) norm[ik * nF + jf] = 1e-7;
      norm[ik * nF + jfCutoff] = Math.abs(k) <= 125 ? 0.02 : 2e-6;
      // Real spin-wave branch for |k| <= 120 rad/um
      if (Math.abs(k) <= 120) {
        const fSw = 8.9 + (Math.abs(k) / 120) * 19.0;
        const jfSw = Math.round((fSw / 40) * (nF - 1));
        norm[ik * nF + jfSw] = Math.abs(k) < 100 ? 0.2 : 0.01;
      }
    }

    const filtered = extractFilteredSkfRidgePoints({
      kAxisRadPerUm: kAxis,
      freqAxisGHz: fAxis,
      normValues: norm,
      snrThresholdDb: -30,
      suppressCutoffArtifacts: true,
    });
    expect(filtered.artifactFreqsGHz).toContain(30);
    expect(filtered.points.length).toBeGreaterThan(15);
    expect(filtered.points.length).toBeLessThan(30);
    for (const pt of filtered.points) {
      expect(Math.abs(pt.kCoordRadPerUm)).toBeLessThanOrEqual(120.5);
      expect(pt.freqGHz).toBeLessThan(29.0);
    }

    const raw = extractFilteredSkfRidgePoints({
      kAxisRadPerUm: kAxis,
      freqAxisGHz: fAxis,
      normValues: norm,
      snrThresholdDb: null,
      suppressCutoffArtifacts: false,
    });
    expect(raw.points).toHaveLength(nK);
  });

  it("preserves wavevector metadata for Fourier and Bloch mode jumps and promotes Bloch provenance", () => {
    const contextStore = createAnalysisContextStore({
      activeSource: {
        kind: "saved-run",
        id: "run:cofeb-k-test",
        runId: "cofeb-k-test",
        label: "CoFeB",
        discretization: "fem",
      },
    });

    const fourierRef = jumpToFourierModeVisualization(
      {
        modeIndex: 13,
        frequencyGHz: 1.01,
        kCoordRadPerUm: -29.5,
        peakIntensity: 0.9,
        fieldAvailable: true,
        axisLabel: "k_x",
        kVectorRadPerM: [-29.5e6, 0, 0],
      },
      "split-3d",
      contextStore,
    );
    expect(fourierRef?.sampleIndex).toBe(0);
    expect(fourierRef?.kVectorRadPerM).toEqual([-29.5e6, 0, 0]);
    expect(fourierRef?.kProvenance).toBe("fourier-peak");
    expect(fourierRef?.wavevectorLabel).toContain("FT k_x*");
    expect(contextStore.get().focus.kRadPerM).toEqual([-29.5e6, 0]);

    const directFourierRef = buildCanonicalEigenModeFieldRef(
      {
        modeIndex: 4,
        frequencyGHz: 0.55,
        kCoordRadPerUm: -23.0,
        peakIntensity: 0.8,
        fieldAvailable: true,
        kVectorRadPerM: [-23.0e6, 0, 0],
      },
      contextStore.get().activeSource,
    );
    expect(directFourierRef?.kVectorRadPerM).toEqual([-23.0e6, 0, 0]);
    expect(directFourierRef?.sampleIndex).toBe(0);

    const blochMode = {
      id: "sample-2:mode-1",
      sampleIndex: 2,
      sampleId: "k-2",
      sampleLabel: "DE · k_y=8.0",
      modeIndex: 1,
      label: "Mode 2",
      frequencyGHz: 4.15,
      kVectorRadPerM: [0, 8e6, 0] as readonly [number, number, number],
      kCoordRadPerUm: 8.0,
      quantityId: "analysis:eigen:sample-0002:mode-0001",
      hasSpatialVector: true,
      runId: "bloch-run-9",
      discretization: "fem" as const,
    };
    expect(buildCanonicalBlochModeFieldRef(blochMode, contextStore.get().activeSource)).toBeNull();
    expect(jumpToBlochModeVisualization(blochMode, "pin-b", contextStore)).toBeNull();
    contextStore.setActiveSource({
      kind: "saved-run", id: "run:bloch-run-9", runId: "bloch-run-9", label: "Bloch", discretization: "fem",
    });
    const blochRef = buildCanonicalBlochModeFieldRef(blochMode, contextStore.get().activeSource);
    expect(blochRef?.sampleIndex).toBe(2);
    expect(blochRef?.modeIndex).toBe(1);
    expect(blochRef?.quantityId).toBe("analysis:eigen:sample-0002:mode-0001");
    expect(blochRef?.kVectorRadPerM).toEqual([0, 8e6, 0]);
    expect(blochRef?.kProvenance).toBe("bloch");
    expect(blochRef?.wavevectorLabel).toContain("k_y = 8.00");

    jumpToBlochModeVisualization(blochMode, "eigensolve", contextStore);
    expect(contextStore.get().activeModuleId).toBe("analysis.eigensolve");
    expect(contextStore.get().activeResultFieldRef?.sampleIndex).toBe(2);
    expect(contextStore.get().focus.sampleIndex).toBe(2);
    expect(contextStore.get().focus.kRadPerM).toEqual([0, 8e6]);

    const previous = contextStore.get().activeResultFieldRef;
    const spectrumOnly = { ...blochMode, id: "spectrum-only", hasSpatialVector: false, quantityId: undefined };
    expect(syncBlochModeFieldSelection(spectrumOnly, contextStore)).toBeNull();
    for (const target of ["split-2d", "split-3d", "pin-b"] as const) {
      expect(jumpToBlochModeVisualization(spectrumOnly, target, contextStore)).toBeNull();
      expect(contextStore.get().activeResultFieldRef).toBe(previous);
      expect(contextStore.get().secondaryResultFieldRef).toBeNull();
    }
    const registry = createDerivedDatasetRegistry();
    const blochBundle = resolveDispersionBundle({
      activeSource: contextStore.get().activeSource,
      activeDerivedDatasetId: null,
      registry,
      material: DEFAULT_DISPERSION_MATERIAL,
      uiRegime: "dipolar_de_bv",
      analyticOverlayEnabled: true,
      showPssw: false,
      f0GHz: null,
      pathKind: "de",
      angleDeg: 0,
      nativeBlochPoints: [
        { kCoordRadPerUm: 0, kzRadPerUm: 0, kyRadPerUm: 0, freqGHz: 2.1, intensity: 1 },
        { kCoordRadPerUm: 8.0, kzRadPerUm: 0, kyRadPerUm: 8.0, freqGHz: 4.15, intensity: 1 },
      ],
      nativeBlochModeCount: 2,
      nativeBlochKPointCount: 2,
    });
    expect(blochBundle.provenanceBadge).toBe("SIMULATED BLOCH + MODEL");
    expect(blochBundle.simulated1DPoints).toHaveLength(2);
  });

  it("displays 5-state honesty, Recovered badge, Incomplete window warning, explicit failed analytic warning, and K0 spatial FT projection count in DispersionCenterWorkspace", async () => {
    const dom = installSimulationPreparationTestDom();
    const prevHtmlInput = (globalThis.window as Record<string, unknown>).HTMLInputElement;
    const prevRaf = globalThis.requestAnimationFrame;
    const prevCancelRaf = globalThis.cancelAnimationFrame;
    const prevWinRaf = (globalThis.window as Record<string, unknown>).requestAnimationFrame;
    const prevWinCancelRaf = (globalThis.window as Record<string, unknown>).cancelAnimationFrame;
    (globalThis.window as Record<string, unknown>).HTMLInputElement =
      (globalThis as Record<string, unknown>).HTMLElement;
    const pendingRafTimers = new Set<ReturnType<typeof setTimeout>>();
    const asyncRaf = (cb: FrameRequestCallback) => {
      const handle = setTimeout(() => {
        pendingRafTimers.delete(handle);
        cb(Date.now());
      }, 16);
      pendingRafTimers.add(handle);
      return handle as unknown as number;
    };
    const cancelRaf = (id: number) => {
      const handle = id as unknown as ReturnType<typeof setTimeout>;
      pendingRafTimers.delete(handle);
      clearTimeout(handle);
    };
    globalThis.requestAnimationFrame = asyncRaf;
    globalThis.cancelAnimationFrame = cancelRaf;
    (globalThis.window as Record<string, unknown>).requestAnimationFrame = asyncRaf;
    (globalThis.window as Record<string, unknown>).cancelAnimationFrame = cancelRaf;
    const noopCtx = new Proxy(
      {
        canvas: { width: 400, height: 300 },
        measureText: (t: string) => ({ width: t.length * 6 }),
        createImageData: (w: number, h: number) => ({
          data: new Uint8ClampedArray(Math.max(1, w * h * 4)),
          width: w,
          height: h,
        }),
        createLinearGradient: () => ({ addColorStop: () => undefined }),
        createRadialGradient: () => ({ addColorStop: () => undefined }),
        createPattern: () => ({}),
        getImageData: () => ({ data: new Uint8ClampedArray(4), width: 1, height: 1 }),
      },
      {
        get(target, prop) {
          if (prop in target) return (target as Record<PropertyKey, unknown>)[prop];
          return () => undefined;
        },
      },
    );
    const originalCreateElement = dom.document.createElement.bind(dom.document);
    dom.document.createElement = ((tagName: string) => {
      const el = originalCreateElement(tagName);
      if (tagName.toLowerCase() === "canvas") {
        (el as unknown as { getContext?: () => unknown }).getContext = () => noopCtx;
      }
      return el;
    }) as typeof dom.document.createElement;

    const kVectors: [number, number, number][] = Array.from(
      { length: 161 },
      (_, i) => [(i - 80) * 1e6, 0, 0],
    );
    const cofebFourier = {
      schema_version: "eigen_fourier_spectrum.v1",
      axis: "x",
      k_vectors_rad_per_m: kVectors,
      components: ["mz"],
      modes: [
        {
          mode_index: 0,
          frequency_hz: 11.2e9,
          intensity_total: kVectors.map((_, i) => (i === 80 ? 1.0 : 0.05)),
          intensity_by_component: {
            mz: kVectors.map((_, i) => (i === 80 ? 1.0 : 0.05)),
          },
        },
        {
          mode_index: 1,
          frequency_hz: 14.5e9,
          intensity_total: kVectors.map((_, i) => (i === 95 ? 0.8 : 0.02)),
          intensity_by_component: {
            mz: kVectors.map((_, i) => (i === 95 ? 0.8 : 0.02)),
          },
        },
      ],
      weighting: "area",
    };

    const api = new ControlRoomApi({
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
      baseUrl: "https://dispersion-honesty.example/api",
      expectedApiInstance: null,
      sessionId: "S2",
      fetchImpl: async (input) => {
        const url =
          typeof input === "string"
            ? input
            : input instanceof URL
              ? input.toString()
              : input.url;
        if (url.endsWith("/eigen/diagnostics/solver.v1")) {
          return new Response(
            JSON.stringify({
              schema_version: "analysis_frequency_domain_eigen_solver_diagnostics.v1",
              status: "ready",
              payload: {
                window_complete: false,
                frequency_window_complete: false,
                truncated_by_requested_count: true,
                certified_mode_count: 230,
                accepted_mode_count: 160,
                requested_mode_count: 160,
                spectrum_completeness: "incomplete_window",
                mode_count: 160,
              },
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }
        if (url.endsWith("/eigen/spectrum.v2")) {
          return new Response(
            JSON.stringify({
              schema_version: "analysis_frequency_domain_eigen_spectrum.v1",
              status: "ready",
              payload: {
                window_complete: false,
                spectrum_completeness: "incomplete_window",
                mode_count: 160,
                samples: [{ sample_index: 0, k_point: [0, 0, 0] }],
              },
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }
        if (url.endsWith("/eigen/fourier-spectrum.v1")) {
          return new Response(
            JSON.stringify({
              schema_version: "eigen_fourier_spectrum.v1",
              status: "ready",
              payload: cofebFourier,
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }
        return new Response("{}", { status: 404 });
      },
    });

    const recoveredRun: AnalysisRunCatalogItem = {
      run_id: "cofeb-disp-160",
      project_id: "proj-1",
      session_id: "S2",
      label: "CoFeB 160 Dispersion",
      lifecycle: "failed",
      recovery_status: "recovered",
      recovered_generation_id: "gen-cofeb-disp-rec",
      failure_reason: "Timed out flushing post-solve cache",
      backend: "fem",
      device: "gpu",
      precision: "double",
      is_active_session_run: true,
      can_delete: false,
      capabilities: {
        has_fourier_spectrum: true,
        has_eigenmodes: true,
        has_response: false,
        has_hysteresis: false,
        has_tables: false,
      },
      mode_count: 160,
      saved_mode_count: 160,
      // Real CoFeB backend sets k_point_count = k_vectors_rad_per_m.length (161), not samples.length (1).
      k_point_count: 161,
      tasks: [],
    };

    const store = createAnalysisContextStore();
    const derived = createDerivedDatasetRegistry();
    store.setActiveSource({
      kind: "saved-run",
      id: "saved-run:cofeb-disp-160",
      runId: "cofeb-disp-160",
      label: "Dispersion #1",
      discretization: "fem",
      status: "completed",
      capabilities: {
        hasFourierSpectrum: true,
        hasEigenmodes: true,
      },
    });
    analysisRunCatalogStore.setRunsForTesting([recoveredRun], "cofeb-disp-160");

    const host = dom.document.createElement("div");
    dom.document.body.appendChild(host);
    const root = createRoot(host);
    const CenterWorkspace = dispersionAnalysisPlugin.CenterWorkspace;
    const SyncController = dispersionAnalysisPlugin.SyncController!;
    const KsRightToolPanel = dispersionAnalysisPlugin.RightToolPanels.find(
      (panel) => panel.id === "dispersion-ks",
    )!.Component;

    const flush = async () => {
      for (let i = 0; i < 6; i += 1) {
        await act(async () => {
          await new Promise((r) => setTimeout(r, 10));
        });
      }
    };

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider
            value={
              {
                api,
                analysisContext: store,
                derivedDatasets: derived,
                commands: {
                  execute: vi.fn(),
                  subscribe: () => () => undefined,
                  getSessionScopeKey: () => null,
                },
                session: { activeSessionId: "S2" },
                project: null,
              } as unknown as KernelApi
            }
          >
            <SyncController />
            <CenterWorkspace
              store={store}
              datasetRegistry={derived}
              isActive={true}
            />
            <div data-testid="right-tool-panel-host">
              <KsRightToolPanel
                store={store}
                datasetRegistry={derived}
                isActive={true}
              />
            </div>
          </KernelContext.Provider>,
        );
      });
      await flush();

      expect(host.textContent).toContain("Recovered");
      expect(host.textContent).toContain("Incomplete window: 160 / 230 certified modes");
      expect(host.textContent).toContain(
        "161 projection samples of one eigensolve sample",
      );
      const rightModelBadge = host.querySelector(
        '[data-testid="dispersion-right-model-badge"]',
      );
      expect(rightModelBadge?.textContent).toBe("SIMULATED FEM FOURIER");
      expect(rightModelBadge?.textContent).not.toBe("ANALYTIC MODEL");

      // Routine catalog refresh keeps nativeFourierSpectrum, selection, and zoom intact.
      await act(async () => {
        dispersionModuleStore.patchState({
          fourierKMinRadPerUm: -12,
          fourierKMaxRadPerUm: 12,
          selectedFourierMode: {
            modeIndex: 0,
            frequencyGHz: 11.2,
            kCoordRadPerUm: 0,
            peakIntensity: 1,
          },
        });
        analysisRunCatalogStore.setRunsForTesting([{ ...recoveredRun }], "cofeb-disp-160");
      });
      await flush();
      expect(dispersionModuleStore.get().nativeFourierSpectrum).not.toBeNull();
      expect(dispersionModuleStore.get().fourierKMinRadPerUm).toBe(-12);
      expect(dispersionModuleStore.get().fourierKMaxRadPerUm).toBe(12);
      expect(dispersionModuleStore.get().selectedFourierMode?.modeIndex).toBe(0);

      // Non-modal folder-batch / missing source does not show false "0 modes found in window".
      await act(async () => {
        dispersionModuleStore.reset();
        analysisRunCatalogStore.setRunsForTesting([], null);
        store.setActiveSource({
          kind: "folder-batch",
          id: "folder-batch:/tmp/hyst",
          rootPath: "/tmp/hyst",
          label: "Hyst Batch",
          memberPaths: [],
          discoveryRevision: 1,
        });
      });
      await flush();
      expect(host.textContent).not.toContain("0 modes found in window");

      // Re-restore recovered run before failed transition check.
      await act(async () => {
        analysisRunCatalogStore.setRunsForTesting([recoveredRun], "cofeb-disp-160");
        store.setActiveSource({
          kind: "saved-run",
          id: "saved-run:cofeb-disp-160",
          runId: "cofeb-disp-160",
          label: "Dispersion #1",
          discretization: "fem",
          status: "completed",
          capabilities: {
            hasFourierSpectrum: true,
            hasEigenmodes: true,
          },
        });
      });
      await flush();

      // Publication failed run explicitly banners failure AND tags analytic curves explicitly.
      await act(async () => {
        dispersionModuleStore.reset();
        analysisRunCatalogStore.setRunsForTesting(
          [
            {
              ...recoveredRun,
              run_id: "cofeb-disp-failed",
              recovery_status: null,
              recovered_generation_id: null,
              failure_reason: "Boundary leakage exceeded eigen tolerance",
              stage_kinds: ["eigenmodes"],
              mode_count: 0,
              capabilities: {
                has_fourier_spectrum: false,
                has_eigenmodes: false,
                has_response: false,
                has_hysteresis: false,
                has_tables: false,
              },
            },
          ],
          "cofeb-disp-failed",
        );
        store.setActiveSource({
          kind: "saved-run",
          id: "saved-run:cofeb-disp-failed",
          runId: "cofeb-disp-failed",
          label: "Dispersion #2",
          discretization: "fem",
          status: "failed",
        });
      });
      await flush();

      expect(host.textContent).toContain("Publication failed — computed modes not published");
      expect(host.textContent).toContain("Boundary leakage exceeded eigen tolerance");
      expect(host.textContent).toContain("ANALYTIC MODEL (no published simulation modes)");
    } finally {
      for (const timer of pendingRafTimers) {
        clearTimeout(timer);
      }
      pendingRafTimers.clear();
      await act(async () => {
        root.unmount();
      });
      analysisRunCatalogStore.reset();
      dispersionModuleStore.reset();
      globalThis.requestAnimationFrame = prevRaf;
      globalThis.cancelAnimationFrame = prevCancelRaf;
      (globalThis.window as Record<string, unknown>).requestAnimationFrame = prevWinRaf;
      (globalThis.window as Record<string, unknown>).cancelAnimationFrame = prevWinCancelRaf;
      if (prevHtmlInput === undefined) {
        Reflect.deleteProperty(globalThis.window as Record<string, unknown>, "HTMLInputElement");
      } else {
        (globalThis.window as Record<string, unknown>).HTMLInputElement = prevHtmlInput;
      }
      dom.restore();
    }
  });

  it("reports truthful 3D field availability from saved_mode_indices and omits quantityId for spectrum-only modes", () => {
    analysisRunCatalogStore.setRunsForTesting(
      [
        {
          run_id: "run-2holes-1saved",
          session_id: "S-2holes",
          session_name: "cofeb_2300x700_2holes_h16",
          label: "Run 9efb2bf3",
          lifecycle: "succeeded",
          is_active_session_run: true,
          can_delete: true,
          mode_count: 160,
          saved_mode_count: 2,
          saved_mode_indices: [0, 4],
          saved_mode_indices_by_sample: { "0": [0], "2": [4] },
          capabilities: {
            has_fourier_spectrum: true,
            has_eigenmodes: true,
            has_response: false,
            has_hysteresis: false,
            has_tables: true,
          },
          tasks: [],
        },
      ],
      "run-2holes-1saved",
      "S-2holes",
    );

    try {
      const source = {
        kind: "saved-run" as const,
        id: "saved-run:run-2holes-1saved",
        runId: "run-2holes-1saved",
        sessionId: "S-2holes",
        label: "Dispersion #1",
        discretization: "fem" as const,
      };
      expect(getSavedModeAvailabilityForActiveRun({ ...source, sessionId: "other-session" }).isModeSaved(0)).toBeNull();
      const availability = getSavedModeAvailabilityForActiveRun(source);
      expect(availability.savedModeCount).toBe(2);
      expect(availability.savedModeIndices).toEqual([0]);
      expect(availability.summaryLabel).toBe("#1");
      expect(availability.isModeSaved(0)).toBe(true);
      expect(availability.isModeSaved(4)).toBe(false);
      expect(availability.isModeSaved(4, 2)).toBe(true);

      const savedRef = buildCanonicalEigenModeFieldRef(
        {
          modeIndex: 0,
          frequencyGHz: 0.4,
          kCoordRadPerUm: 0,
          kVectorRadPerM: [0, 0, 0],
          peakIntensity: 1,
        },
        source,
      );
      expect(savedRef?.quantityId).toBe("analysis:eigen:sample-0000:mode-0000");

      const unsavedMode = {
        modeIndex: 4,
        frequencyGHz: 0.72,
        kCoordRadPerUm: 1.2,
        kVectorRadPerM: [1.2e6, 0, 0] as const,
        peakIntensity: 0.5,
        fieldAvailable: true,
      };
      expect(buildCanonicalEigenModeFieldRef(unsavedMode, source)).toBeNull();
      const unsavedRef = buildCanonicalEigenModeFieldRef(unsavedMode, source, null, true);
      expect(unsavedRef?.quantityId).toBeUndefined();

      // Explicit host folder or different project_id with a colliding run_id MUST NOT
      // inherit global catalog saved_mode_indices restrictions.
      const folderSource = {
        kind: "saved-run" as const,
        id: "saved-run:folder-copy",
        runId: "run-2holes-1saved",
        folderPath: "/tmp/local-copy-with-all-modes",
        label: "Folder copy",
        discretization: "fem" as const,
      };
      expect(getSavedModeAvailabilityForActiveRun(folderSource).isModeSaved(4)).toBeNull();
      expect(getSavedModeAvailabilityForActiveRun(folderSource).savedModeCount).toBeNull();

      const otherProjectSource = {
        kind: "saved-run" as const,
        id: "saved-run:project-copy",
        runId: "run-2holes-1saved",
        projectId: "project-local-override",
        label: "Project local copy",
        discretization: "fem" as const,
      };
      expect(getSavedModeAvailabilityForActiveRun(otherProjectSource).isModeSaved(4)).toBeNull();

      const [run] = analysisRunCatalogStore.get().runs;
      analysisRunCatalogStore.setRunsForTesting(
        [{ ...run!, saved_mode_count: 2, saved_mode_indices: null, saved_mode_indices_by_sample: null }],
        source.runId,
        source.sessionId,
      );
      const countOnly = getSavedModeAvailabilityForActiveRun(source);
      expect(countOnly.summaryLabel).toBe("2 saved");
      expect(countOnly.isModeSaved(0)).toBeNull();
      expect(countOnly.isModeSaved(7)).toBeNull();
      expect(buildCanonicalEigenModeFieldRef(
        { modeIndex: 7, frequencyGHz: 0.72, kCoordRadPerUm: 1.2, kVectorRadPerM: [1.2e6, 0, 0], peakIntensity: 0.5 },
        source,
      )).toBeNull();
      expect(getSavedModeAvailabilityForActiveRun(otherProjectSource).savedModeCount).toBeNull();
    } finally {
      analysisRunCatalogStore.reset();
    }
  });

  it("ignores delayed /model/scene material response from Session A after switching to saved run B", async () => {
    const dom = installSimulationPreparationTestDom();
    dispersionModuleStore.reset();
    analysisRunCatalogStore.reset();

    let resolveSceneA!: (res: Response) => void;
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:13009",
      sessionId: "S-A",
      fetchImpl: async (input) => {
        const url =
          typeof input === "string"
            ? input
            : input instanceof URL
              ? input.toString()
              : input.url;
        if (url.includes("/model/scene")) {
          return new Promise<Response>((resolve) => {
            resolveSceneA = resolve;
          });
        }
        return new Response(
          JSON.stringify({
            schema_version: "eigen_fourier_spectrum.v1",
            status: "ready",
            payload: {
              schema_version: "eigen_fourier_spectrum.v1",
              k_vectors_rad_per_m: [[0, 0, 0]],
              modes: [{ mode_index: 0, frequency_hz: 5.0e9, intensity: [1.0] }],
            },
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      },
    });
    const store = createAnalysisContextStore();
    const derived = createDerivedDatasetRegistry();
    const initialMs = dispersionModuleStore.get().material.Ms;

    const host = dom.document.createElement("div");
    dom.document.body.appendChild(host);
    const root = createRoot(host);
    function DispersionSyncProbe() {
      useDispersionSessionSync();
      return null;
    }

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider
            value={
              {
                api,
                analysisContext: store,
                derivedDatasets: derived,
                commands: {
                  execute: vi.fn(),
                  subscribe: () => () => undefined,
                  getSessionScopeKey: () => null,
                },
                session: { activeSessionId: "S-A" },
                project: null,
              } as unknown as KernelApi
            }
          >
            <DispersionSyncProbe />
          </KernelContext.Provider>,
        );
      });
      // Let Fourier spectrum resolve while /model/scene is STILL pending.
      await act(async () => {
        await new Promise((r) => setTimeout(r, 20));
      });
      expect(typeof resolveSceneA).toBe("function");

      // Switch to saved run B before Session A's /model/scene arrives.
      await act(async () => {
        store.setActiveSource({
          kind: "saved-run",
          id: "saved-run:run-B",
          runId: "run-B",
          label: "Saved Run B",
          discretization: "fem",
        });
      });

      // Now delayed Session A /model/scene resolves with a totally different Ms (1.6 MA/m).
      await act(async () => {
        resolveSceneA(
          new Response(
            JSON.stringify({
              scene_document: {
                materials: [{ id: "cofeb", name: "CoFeB", properties: { Ms: 1.6e6 } }],
                objects: [{ id: "film", name: "Film", geometry: { kind: "box", size: [1e-6, 1e-6, 16e-9] } }],
              },
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          ),
        );
        await new Promise((r) => setTimeout(r, 20));
      });

      expect(dispersionModuleStore.get().material.Ms).toBe(initialMs);
    } finally {
      await act(async () => {
        root.unmount();
      });
      dispersionModuleStore.reset();
      analysisRunCatalogStore.reset();
      dom.restore();
    }
  });
});
