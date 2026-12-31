import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { createAnalyzeWorkspaceStore } from "@/kernel/analysis";

import { signalSettingsProblem } from "@/shared/domain/analysis/signalSettings";

import { buildTrajectoryPipelineSpecForInstance } from "./analyzeStudioInspectorHelpers";
import { AnalyzeStudioInspector } from "./AnalyzeStudioInspector";

describe("AnalyzeStudioInspector (unified InspectorTemplate)", () => {
  it("keeps the inspected stage array when building an STFT request", () => {
    const store = createAnalyzeWorkspaceStore();
    const instance = store.createDraftInstance({
      label: "STFT", moduleId: "analysis.stft", targetScope: { kind: "all_recorded_samples" },
    });
    const spec = buildTrajectoryPipelineSpecForInstance(instance, "/run.zarr", null, null, "stages/ringdown/m");
    expect(spec.array_name).toBe("stages/ringdown/m");
  });

  it("renders Data Source with confirmed dt/Nyquist and explicit assumed_1ps warning", () => {
    const store = createAnalyzeWorkspaceStore();
    store.registerSource(
      {
        kind: "standalone-file",
        id: "standalone-file:/runs/m_t.zarr",
        path: "/runs/m_t.zarr",
        format: "zarr_v3",
        label: "m_t.zarr",
        discretization: "fdm",
      },
      { revision: "rev-1", select: true },
    );
    store.setSourceInspection("standalone-file:/runs/m_t.zarr", {
      status: "ready",
      capabilities: null,
      datasets: [],
      isFemNodalTrajectory: false,
      spatialAxisCount: 2,
      isPartial: false,
      isSynthetic: false,
      inspectedRevision: "rev-1",
      errorMessage: null,
      metadata: {
        dtS: 1e-12,
        nyquistHz: 500e9,
        kMaxRadPerM: 7.85e8,
        timeScaleAssumed: "assumed_1ps",
        domainCount: 2,
      },
    });

    const html = renderToStaticMarkup(
      <AnalyzeStudioInspector catalogManifests={[]} workspaceStore={store} />,
    );
    expect(html).toContain("m_t.zarr");
    expect(html).toContain("500.00 GHz");
    expect(html).toContain("assumed_1ps");
    expect(html).toContain("Origin &amp; Provenance");
  });

  it("shows the automatically selected Y axis for an ROI cropped to one column", () => {
    const store = createAnalyzeWorkspaceStore();
    const source = store.registerSource({
      id: "input", label: "Input", kind: "standalone-file", path: "input.h5", format: "hdf5",
    });
    store.setSourceInspection(source.id, {
      status: "ready", capabilities: null, datasets: [], isFemNodalTrajectory: false, spatialAxisCount: 2,
      isPartial: false, isSynthetic: false, inspectedRevision: "r1", errorMessage: null,
      trajectoryInspect: {
        format: "hdf5", path: "input.h5", selected_array: "m", arrays: [], uniform_sampling: true,
        dt_s: 2e-12, nyquist_hz: 2.5e11, k_max_rad_per_m: 1e9,
        cell_size_m: [2e-9, 2e-9, 1e-9], grid_shape: [8, 8, 1],
        time_s_preview: [], mean_m_preview: [[], [], []],
      },
    });
    store.createDraftInstance({
      moduleId: "analysis.space-time-fft", label: "Selected column", sourceId: source.id,
      targetScope: { kind: "spatial_roi", roiBox: [1, 2, 0, 8] },
    });
    const html = renderToStaticMarkup(
      <AnalyzeStudioInspector catalogManifests={[]} workspaceStore={store} />,
    );
    expect(html).toContain("Wavevector angle");
    expect(html).toContain('value="90"');
  });

  it("shows a linked spectrum as a read-only input without a second compute action", () => {
    const store = createAnalyzeWorkspaceStore();
    store.createDraftInstance({
      moduleId: "analysis.resonance", label: "FMR · Pulse", inputBindings: [{
        kind: "instance_output", instanceId: "pulse", outputId: "spectrum", outputRevision: "4", label: "Pulse FFT",
      }],
    });
    const html = renderToStaticMarkup(
      <AnalyzeStudioInspector catalogManifests={[]} workspaceStore={store} />,
    );
    expect(html).toContain("Pulse FFT");
    expect(html).toContain("r4");
    expect(html).not.toContain("Compute");
    expect(html).not.toContain("Copy Python");
  });

  it("renders Analysis Instance through canonical 8-slot InspectorTemplate with Target, Analytical Models, View, and Compute CommitBar", () => {
    const store = createAnalyzeWorkspaceStore();
    store.registerSource(
      {
        kind: "saved-run",
        id: "saved-run:r1",
        runId: "r1",
        label: "Run 1",
        discretization: "fem",
      },
      { revision: "rev-2" },
    );
    const inst = store.createDraftInstance({
      moduleId: "analysis.fft-spectrum",
      label: "FFT Layer 1",
      sourceId: "saved-run:r1",
      sourceRevision: "rev-2",
      draftParams: { component: "mz", window: "hann", zeroPadFactor: 2 },
    });

    const html = renderToStaticMarkup(
      <AnalyzeStudioInspector catalogManifests={[]} workspaceStore={store} />,
    );
    expect(html).toContain("FFT Layer 1");
    expect(html).toContain("Input");
    expect(html).toContain("Target");
    expect(html).toContain("Analytical Models");
    expect(html).toContain("View");
    expect(html).toContain("Compute");
    expect(html).toContain("Copy Python");

    // View presentation edits NEVER mark a ready instance stale
    store.beginInstanceCompute(inst.instanceId, { attemptId: "a1", operation: "temporal_fft" });
    store.markInstanceComputed(inst.instanceId, {
      attemptId: "a1",
      resultDatasetId: "ds-1",
      views: [],
    });
    store.updateInstancePresentation(inst.instanceId, { yScale: "log" });
    expect(store.get().instances[0]?.status).toBe("ready");
  });

  it("limits STFT to supported signals and validates the window and hop before dispatch", () => {
    const store = createAnalyzeWorkspaceStore();
    const params = { component: "my", stftWindowSamples: 32, stftHopSamples: 8, fMinHz: 20e9, fMaxHz: 65e9 };
    const instance = store.createDraftInstance({
      moduleId: "analysis.stft", label: "Local STFT", draftParams: params, targetScope: { kind: "all_recorded_samples" },
    });
    const check = (patch: Record<string, unknown>) =>
      signalSettingsProblem(instance.moduleId, { ...params, ...patch }, instance.targetScope);
    expect(check({})).toBeNull();
    for (const patch of [{ component: "all" }, { component: "mx_my" }, { computeDevice: "gpu" },
      { stftWindowSamples: 3 }, { stftHopSamples: 0 }, { stftHopSamples: 33 }]) {
      expect(check(patch)).toBeTruthy();
    }
    expect(buildTrajectoryPipelineSpecForInstance(instance, "m.zarr", undefined)).toMatchObject({
      operation: "stft", component: "my", stft_window_samples: 32, stft_hop_samples: 8,
      f_min_hz: 20e9, f_max_hz: 65e9,
    });
  });

  it("offers signal settings before computing and describes which direction is averaged", () => {
    const store = createAnalyzeWorkspaceStore();
    const id = store.createDraftInstance({
      moduleId: "analysis.space-time-fft", label: "Waveguide",
      draftParams: { operation: "dispersion_1d", axisAngleDeg: 90 },
    }).instanceId;
    const render = () => renderToStaticMarkup(
      <AnalyzeStudioInspector catalogManifests={[]} workspaceStore={store} />,
    );
    const html = render();
    for (const label of ["Start time", "End time", "Detrend", "Minimum frequency",
      "Maximum frequency", "Remove DC", "Across X and Z", "Mode profile"]) {
      expect(html).toContain(label);
    }
    store.patchInstanceDraftParams(id, { axisAngleDeg: 35 });
    expect(render()).toContain("Across Z");
    expect(render()).not.toContain("Across X and Z");
    expect(store.get().instances[0]?.status).toBe("draft");
  });

  it("renders Analytical Model, Folder, Reference, and Empty selections through InspectorTemplate", () => {
    const store = createAnalyzeWorkspaceStore();

    // Empty
    expect(
      renderToStaticMarkup(<AnalyzeStudioInspector catalogManifests={[]} workspaceStore={store} />),
    ).toContain("Analyze Studio");

    // Analytical Model
    store.createAnalyticalModelInstance({
      modelId: "kittel_fmr",
      modelVersion: "1.0.0",
      formulationId: "in_plane_thin_film",
      label: "Kittel Py",
    });
    expect(
      renderToStaticMarkup(<AnalyzeStudioInspector catalogManifests={[]} workspaceStore={store} />),
    ).toContain("Kittel Py");

    // Folder
    const folder = store.createFolder({ label: "My Folder", section: "analyses" });
    store.select({ kind: "folder", folderId: folder.folderId });
    expect(
      renderToStaticMarkup(<AnalyzeStudioInspector catalogManifests={[]} workspaceStore={store} />),
    ).toContain("My Folder");
  });

  it("passes targetCatalog objects into AnalysisTargetScopeSection and renders SI parameter inputs for analytical models", () => {
    const store = createAnalyzeWorkspaceStore();
    store.registerSource(
      {
        kind: "saved-run",
        id: "saved-run:multilayer",
        runId: "multilayer",
        folderPath: "/runs/multilayer",
        label: "Multilayer Run",
        discretization: "fdm",
      },
      { revision: "rev-1" },
    );
    store.setSourceInspection("saved-run:multilayer", {
      status: "ready",
      capabilities: null,
      datasets: [],
      isFemNodalTrajectory: false,
      spatialAxisCount: 3,
      isPartial: false,
      isSynthetic: false,
      inspectedRevision: "rev-1",
      errorMessage: null,
      trajectoryPath: "/runs/multilayer/m_t.zarr",
      targetCatalog: {
        discretization: "fdm_multilayer",
        domain_source: "zarr_domains_v1",
        has_verified_magnetic_domain: true,
        coordinate_frame: "world_cartesian_m",
        total_sample_count: 1024,
        magnetic_sample_count: 800,
        default_target_kind: "entire_magnetic_domain",
        allowed_target_kinds: ["entire_magnetic_domain", "ferromagnet", "region"],
        supports_index_roi: true,
        supports_physical_roi: true,
        supports_z_slice: true,
        objects: [
          {
            object_id: "obj_free",
            name: "Free Layer",
            active_sample_count: 400,
          },
          {
            object_id: "obj_fixed",
            name: "Fixed Layer",
            active_sample_count: 400,
          },
        ],
        regions: [],
        method_support: [],
        warnings: [],
      },
    });
    store.createDraftInstance({
      moduleId: "analysis.fft-spectrum",
      label: "FFT Free",
      sourceId: "saved-run:multilayer",
      sourceRevision: "rev-1",
      targetScope: { kind: "ferromagnet", objectId: "obj_free", objectLabel: "Free Layer" },
      select: true,
    });

    const fftHtml = renderToStaticMarkup(
      <AnalyzeStudioInspector catalogManifests={[]} workspaceStore={store} />,
    );
    expect(fftHtml).toContain("Free Layer");

    // Analytical Model SI parameters render via NumericDraftInput
    store.createAnalyticalModelInstance({
      modelId: "fmr.kittel",
      modelVersion: "1.0.0",
      formulationId: "uniform_saturated",
      draftParams: { ms_a_per_m: 800000, h_ext_t: 0.1 },
      label: "Kittel · Free Layer",
      select: true,
    });
    const modelHtml = renderToStaticMarkup(
      <AnalyzeStudioInspector catalogManifests={[]} workspaceStore={store} />,
    );
    expect(modelHtml).toContain("Parameters (SI)");
    expect(modelHtml).toContain("ms_a_per_m");
    expect(modelHtml).toContain("h_ext_t");
  });
});
