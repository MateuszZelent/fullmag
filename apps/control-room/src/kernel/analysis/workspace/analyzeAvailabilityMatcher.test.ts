import { describe, expect, it } from "vitest";

import {
  evaluateModuleAvailability,
  matchCompatibleAnalyticalModels,
} from "./analyzeAvailabilityMatcher";
import type {
  AnalyticalModelCatalogSummary,
  AnalyzeCatalogModuleDescriptor,
} from "./analyzeWorkspaceTypes";

const FFT_DESC: AnalyzeCatalogModuleDescriptor = {
  id: "analysis.fft-spectrum",
  title: "FFT Spectrum",
  shortTitle: "FFT",
  category: "spectroscopy",
  description: "Temporal FFT and spatial mode extraction",
  inputContract: "single-source",
  requiredDatasetKinds: ["time_trajectory"],
  supportsFemNodal: true,
  acceptedReferenceQuantities: ["f0_scalar"],
  defaultViewKind: "spectrum",
  defaultViewLabel: "Spectrum",
};

const SPACETIME_DESC: AnalyzeCatalogModuleDescriptor = {
  id: "analysis.spacetime-fft",
  title: "Space-Time FFT",
  shortTitle: "S(k, f)",
  category: "spin-waves",
  description: "Space-time dispersion",
  inputContract: "single-source",
  requiredDatasetKinds: ["time_trajectory"],
  supportsFemNodal: false,
  acceptedReferenceQuantities: ["f_of_k", "f_of_kx_ky"],
  defaultViewKind: "dispersion_2d",
  defaultViewLabel: "S(k, f)",
};

const ANALYTICAL_STUDY_DESC: AnalyzeCatalogModuleDescriptor = {
  id: "analysis.analytical-study",
  title: "Analytical Study",
  shortTitle: "Analytical",
  category: "analytical-models",
  description: "Standalone analytical exploration",
  inputContract: "none",
  requiredDatasetKinds: [],
  acceptedReferenceQuantities: ["f_of_H", "f_of_k", "f_of_kx_ky", "f0_scalar"],
  defaultViewKind: "plot",
  defaultViewLabel: "Curves",
};

const MFM_DESC: AnalyzeCatalogModuleDescriptor = {
  id: "analysis.mfm",
  title: "MFM Lift-Scan",
  shortTitle: "MFM",
  category: "magnetic-imaging",
  description: "Dual-pass MFM lift scan",
  inputContract: "single-source",
  requiredDatasetKinds: [],
  requiresLiveSessionScene: true,
  acceptedReferenceQuantities: [],
  defaultViewKind: "mfm",
  defaultViewLabel: "MFM Map",
};

describe("evaluateModuleAvailability (fail-closed)", () => {
  it("keeps Analytical Study available with no data source", () => {
    const result = evaluateModuleAvailability(ANALYTICAL_STUDY_DESC, {
      activeSource: null,
      capabilities: null,
      datasets: null,
    });
    expect(result.status).toBe("available");
  });

  it("fails closed to inspecting while capabilities and datasets are unresolved", () => {
    const result = evaluateModuleAvailability(FFT_DESC, {
      activeSource: {
        kind: "saved-run",
        id: "saved:run-1",
        runId: "run-1",
        label: "Run 1",
      },
      capabilities: null,
      datasets: null,
    });
    expect(result.status).toBe("inspecting");
  });

  it("rejects dataset mismatch even when source.kind is saved-run", () => {
    const result = evaluateModuleAvailability(FFT_DESC, {
      activeSource: {
        kind: "saved-run",
        id: "saved:run-1",
        runId: "run-1",
        label: "Eigen Run",
      },
      capabilities: {
        discretization: "fem",
        availableDatasets: ["eigen_spectrum"],
        supportedModules: ["analysis.eigensolve"],
        supportsSpatial2D: true,
        supportsSpatial3D: true,
        supportsComparison: false,
        isPartial: false,
        hasMaterialParamsForAnalytic: true,
      },
      datasets: [],
    });
    expect(result.status).toBe("unavailable");
  });

  it("rejects regular-grid transforms on FEM nodal trajectories", () => {
    const result = evaluateModuleAvailability(SPACETIME_DESC, {
      activeSource: {
        kind: "standalone-file",
        id: "file:fem.zarr",
        path: "/runs/fem.zarr",
        format: "zarr_v2",
        label: "fem.zarr",
      },
      capabilities: {
        discretization: "fem",
        availableDatasets: ["time_trajectory"],
        supportedModules: ["analysis.fft-spectrum"],
        supportsSpatial2D: true,
        supportsSpatial3D: true,
        supportsComparison: false,
        isPartial: false,
        hasMaterialParamsForAnalytic: false,
      },
      datasets: [],
      isFemNodalTrajectory: true,
    });
    expect(result.status).toBe("unavailable");
  });

  it("gates live-scene imaging modules when no live session exists", () => {
    const noScene = evaluateModuleAvailability(MFM_DESC, {
      activeSource: null,
      capabilities: null,
      datasets: null,
      hasLiveSessionScene: false,
    });
    expect(noScene.status).toBe("unavailable");
    const withScene = evaluateModuleAvailability(MFM_DESC, {
      activeSource: null,
      capabilities: null,
      datasets: null,
      hasLiveSessionScene: true,
    });
    expect(withScene.status).toBe("available");
  });
});

describe("matchCompatibleAnalyticalModels", () => {
  const catalog: readonly AnalyticalModelCatalogSummary[] = [
    {
      modelId: "fmr.kittel",
      modelVersion: "1.0.0",
      title: "Kittel",
      category: "Ferromagnetic Resonance",
      outputQuantities: ["f_of_H", "f0_scalar", "ellipticity_of_H"],
      supportsEvaluate: true,
      supportsFit: true,
      supportsValidate: true,
      supportsParameterSweep: true,
    },
    {
      modelId: "dispersion.kalinikos_slavin",
      modelVersion: "1.0.0",
      title: "Kalinikos–Slavin",
      category: "Spin Wave Dispersion",
      outputQuantities: ["f_of_k", "f_of_kx_ky", "v_g_of_k", "f0_scalar"],
      supportsEvaluate: true,
      supportsFit: true,
      supportsValidate: true,
      supportsParameterSweep: true,
    },
  ];

  it("automatically pairs FFT Spectrum with every model emitting f0_scalar", () => {
    const matches = matchCompatibleAnalyticalModels(
      FFT_DESC.acceptedReferenceQuantities,
      catalog,
    );
    expect(matches.map((m) => m.model.modelId)).toEqual([
      "fmr.kittel",
      "dispersion.kalinikos_slavin",
    ]);
  });

  it("pairs Space-Time FFT only with wavevector dispersion models", () => {
    const matches = matchCompatibleAnalyticalModels(
      SPACETIME_DESC.acceptedReferenceQuantities,
      catalog,
    );
    expect(matches.map((m) => m.model.modelId)).toEqual(["dispersion.kalinikos_slavin"]);
    expect(matches[0]?.matchedQuantities).toEqual(["f_of_k", "f_of_kx_ky"]);
  });
});
