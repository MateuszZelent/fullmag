import { describe, expect, it } from "vitest";

import { evaluateDefinitionAvailability } from "./analyzeModuleDefinition";
import { ANALYZE_MODULE_REGISTRY } from "./analyzeModuleRegistry";

describe("evaluateDefinitionAvailability (Stage 1C)", () => {
  it("keeps Analytical Study available even with zero sources and no active session", () => {
    const def = ANALYZE_MODULE_REGISTRY.getDefinition("analysis.analytical-study")!;
    const result = evaluateDefinitionAvailability(def, {
      activeSource: null,
      capabilities: null,
      datasets: null,
    });
    expect(result.status).toBe("available");
    expect(result.reason).toBeNull();
  });

  it("explains concrete unavailability reasons for missing source, inspecting state, FEM nodal rejection, and synthetic preview", () => {
    const stfft = ANALYZE_MODULE_REGISTRY.getDefinition("analysis.space-time-fft")!;
    const compare = ANALYZE_MODULE_REGISTRY.getDefinition("analysis.comparison")!;

    // No source selected
    const noSrc = evaluateDefinitionAvailability(stfft, {
      activeSource: null,
      capabilities: null,
      datasets: null,
    });
    expect(noSrc.status).toBe("unavailable");
    expect(noSrc.reason).toMatch(/select a data source/i);

    // Source currently inspecting
    const inspecting = evaluateDefinitionAvailability(stfft, {
      activeSource: {
        kind: "standalone-file",
        id: "standalone-file:/tmp/a.zarr",
        path: "/tmp/a.zarr",
        format: "zarr_v3",
        label: "a.zarr",
      },
      capabilities: null,
      datasets: null,
      isInspecting: true,
    });
    expect(inspecting.status).toBe("inspecting");
    expect(inspecting.reason).toMatch(/inspect/i);

    // FEM nodal trajectory rejected for regular-grid Space-Time FFT
    const femRejected = evaluateDefinitionAvailability(stfft, {
      activeSource: {
        kind: "saved-run",
        id: "saved-run:fem-1",
        runId: "fem-1",
        label: "FEM Run",
        discretization: "fem",
      },
      capabilities: {
        discretization: "fem",
        availableDatasets: ["time_trajectory"],
        supportedModules: ["analysis.fft-spectrum"],
        supportsSpatial2D: true,
        supportsSpatial3D: true,
        supportsComparison: true,
        isPartial: false,
        hasMaterialParamsForAnalytic: false,
      },
      datasets: null,
      isFemNodalTrajectory: true,
      spatialAxisCount: 2,
    });
    expect(femRejected.status).toBe("unavailable");
    expect(femRejected.reason).toMatch(/FEM|regular/i);

    // Synthetic preview rejected for quantitative Comparison
    const syntheticBlocked = evaluateDefinitionAvailability(compare, {
      activeSource: {
        kind: "saved-run",
        id: "saved-run:synth",
        runId: "synth",
        label: "Synthetic Preview",
      },
      capabilities: null,
      datasets: null,
      isSyntheticSource: true,
    });
    expect(syntheticBlocked.status).toBe("unavailable");
    expect(syntheticBlocked.reason).toMatch(/synthetic/i);
  });

  it("allows parent-output modules when a compatible producer output exists even if raw source lacks precomputed dispersion", () => {
    const dispersion = ANALYZE_MODULE_REGISTRY.getDefinition("analysis.dispersion")!;

    const withoutParent = evaluateDefinitionAvailability(dispersion, {
      activeSource: {
        kind: "saved-run",
        id: "saved-run:traj-only",
        runId: "traj-only",
        label: "Raw Trajectory",
        discretization: "fdm",
      },
      capabilities: {
        discretization: "fdm",
        availableDatasets: ["time_trajectory"],
        supportedModules: ["analysis.fft-spectrum"],
        supportsSpatial2D: true,
        supportsSpatial3D: true,
        supportsComparison: true,
        isPartial: false,
        hasMaterialParamsForAnalytic: false,
      },
      datasets: null,
      availableParentOutputKinds: [],
    });
    expect(withoutParent.status).toBe("unavailable");

    const withParent = evaluateDefinitionAvailability(dispersion, {
      activeSource: {
        kind: "saved-run",
        id: "saved-run:traj-only",
        runId: "traj-only",
        label: "Raw Trajectory",
        discretization: "fdm",
      },
      capabilities: {
        discretization: "fdm",
        availableDatasets: ["time_trajectory"],
        supportedModules: ["analysis.fft-spectrum"],
        supportsSpatial2D: true,
        supportsSpatial3D: true,
        supportsComparison: true,
        isPartial: false,
        hasMaterialParamsForAnalytic: false,
      },
      datasets: null,
      availableParentOutputKinds: ["dsf_1d"],
    });
    expect(withParent.status).toBe("available");
  });
});
