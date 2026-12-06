import { execFileSync } from "node:child_process";
import { describe, expect, it } from "vitest";

import { dispersionAnalysisPlugin } from "./dispersionAnalysisPlugin";

import {
  buildActiveStudySourceId,
  buildDerivedDatasetOwnerKey,
  createAnalysisContextStore,
  createDerivedDatasetRegistry,
  DEFAULT_ANALYTIC_ONLY_NOTICE_MESSAGE,
} from "@/kernel/analysis";
import { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import {
  evalDispersionFreqGHz,
  evalKalinikosSlavinFreqGHz,
  type DispersionModelId,
} from "@/shared/domain/analysis/magnonicsPhysics";
import type { TrajectoryPostprocessResult } from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import {
  buildDispersion3DScene,
  DEFAULT_DISPERSION_MATERIAL,
  formatScientificNumber,
  generateDispersionPythonSnippet,
  handleDispersionPointPick,
  resolveDispersionBundle,
} from "./dispersionModel";
import { createDispersionModuleStore } from "./dispersionStore";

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
    expect(outcome.triggeredAnalyticNotice).toBe(true);
    expect(outcome.loadedSimulatedFieldRef).toBeNull();
    expect(outcome.selectedPoint.isAnalyticOnly).toBe(true);
    expect(outcome.selectedPoint.grad.vgMagKmPerS).toBeGreaterThan(0);

    expect(store.get().analyticOnlyNotice).toBe(true);
    expect(store.get().analyticOnlyNoticeMessage).toBe(DEFAULT_ANALYTIC_ONLY_NOTICE_MESSAGE);
    expect(store.get().activeResultFieldRef).toBeNull();
    expect(store.get().focus?.kRadPerM).toEqual([1.2e6, 2.4e6]);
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

    // Clicking a point with simulated spatial mode loads ActiveResultFieldRef cleanly
    const store = createAnalysisContextStore();
    const pickSim = handleDispersionPointPick(0, 2.0, bundle3D, store);
    expect(pickSim.triggeredAnalyticNotice).toBe(false);
    expect(pickSim.loadedSimulatedFieldRef?.sourceKind).toBe("trajectory-mode-slice");
    expect(store.get().analyticOnlyNotice).toBe(false);
    expect(store.get().activeResultFieldRef?.modeSlice2D?.nx).toBe(2);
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
});
