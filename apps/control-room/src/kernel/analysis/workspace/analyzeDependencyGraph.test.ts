import { describe, expect, it } from "vitest";

import {
  applyAnalyticalModelComputeEdit,
  applyAnalyticalModelPresentationEdit,
  applyInstanceComputeEdit,
  applyInstancePresentationEdit,
  applyReferencePresentationEdit,
  applySourceRevisionChange,
  beginAnalyticalModelCompute,
  beginInstanceCompute,
  cancelAnalyticalModelCompute,
  cancelInstanceCompute,
  listConsumersOfAnalyticalModel,
  listConsumersOfInstance,
  listConsumersOfSource,
  markAnalyticalModelComputed,
  markAnalyticalModelFailed,
  markInstanceComputed,
  markInstanceFailed,
  revertAnalyticalModelToCommitted,
  revertInstanceToCommitted,
  validateAnalyzeWorkspaceGraph,
  wouldCreateFolderCycle,
  wouldCreateInstanceCycle,
} from "./analyzeDependencyGraph";
import {
  ENTIRE_DOMAIN_TARGET_SCOPE,
  type AnalysisInstance,
  type AnalyticalModelInstance,
  type AnalyzeWorkspaceState,
  type ScientificModelProvenance,
} from "./analyzeWorkspaceTypes";

const SAMPLE_PROVENANCE: ScientificModelProvenance = {
  modelId: "fmr.kittel",
  modelVersion: "1.0.0",
  implementationVersion: "0.1.0",
  formulationId: "uniform_saturated",
  enabledEffects: ["uniaxial_in_plane_anisotropy"],
  effectiveParametersSi: { Ms: 140e3, H0: 0.1 },
  samplingSpec: {},
  publications: [],
  implementationValidationStatus: "verified_publication_reproduction",
  applicabilityStatus: "compatible",
};

function buildFixtureState(): AnalyzeWorkspaceState {
  const kittel: AnalyticalModelInstance = {
    modelInstanceId: "amodel:kittel-1",
    modelId: "fmr.kittel",
    modelVersion: "1.0.0",
    label: "Kittel · YIG",
    folderId: null,
    sortOrder: 0,
    formulationId: "uniform_saturated",
    enabledEffects: ["uniaxial_in_plane_anisotropy"],
    draftParams: { Ms: 140e3, H0: 0.1 },
    committedParams: { Ms: 140e3, H0: 0.1 },
    executionMode: "evaluate",
    fitParameterModes: {},
    samplingSpec: {},
    computeRevision: 1,
    status: "ready",
    staleReason: null,
    resultDatasetId: "derived:kittel-1",
    provenance: SAMPLE_PROVENANCE,
    presentation: { visible: true, colorToken: "--fm-chart-peach", lineStyle: "dashed" },
    lastError: null,
    createdAtIso: "2026-12-29T00:00:00.000Z",
    updatedAtIso: "2026-12-29T00:00:00.000Z",
  };

  const fft: AnalysisInstance = {
    instanceId: "inst:fft-fdm",
    moduleId: "analysis.fft-spectrum",
    label: "FFT · FDM",
    folderId: null,
    sortOrder: 0,
    sourceId: "src:fdm",
    sourceRevision: "r1",
    inputBindings: [
      {
        kind: "source_dataset",
        runId: "run-fdm",
        datasetId: "traj-fdm",
        datasetRevision: "r1",
        sourceId: "src:fdm",
        branchId: "branch-fdm-0",
        modeId: "mode-fdm-0",
        sampleId: "sample-fdm-0",
      },
    ],
    targetScope: ENTIRE_DOMAIN_TARGET_SCOPE,
    draftParams: { component: "mz", window: "hann", zeroPad: 2 },
    committedParams: { component: "mz", window: "hann", zeroPad: 2 },
    computeRevision: 1,
    status: "ready",
    staleReason: null,
    resultDatasetId: "derived:fft-fdm",
    resultRevision: 1,
    views: [
      {
        viewId: "spectrum",
        kind: "spectrum",
        label: "Spectrum",
        outputKey: "spectrum",
        requiresCompute: false,
        datasetId: "derived:fft-fdm",
        branchId: "branch-fdm-0",
        modeId: "mode-fdm-0",
        sampleId: "sample-fdm-0",
      },
    ],
    activeViewId: "spectrum",
    analyticalRefs: [
      {
        referenceId: "ref:link",
        label: "Kittel · YIG (Linked)",
        bindingMode: "link",
        quantityKind: "f0_scalar",
        targetModelInstanceId: "amodel:kittel-1",
        branchId: "kittel-main",
        modeId: "kittel-m0",
        sampleId: "kittel-s0",
        presentation: { visible: true, colorToken: "--fm-chart-peach", lineStyle: "dashed" },
        status: "ready",
        applicabilityStatus: "compatible",
        applicabilityReasons: [],
        evaluatedDatasetId: "derived:ref-link",
        evaluatedRevision: 1,
      },
      {
        referenceId: "ref:copy",
        label: "Kittel · Copy",
        bindingMode: "copy",
        quantityKind: "f0_scalar",
        copiedConfig: {
          modelId: "fmr.kittel",
          modelVersion: "1.0.0",
          formulationId: "uniform_saturated",
          enabledEffects: [],
          parametersSi: { Ms: 140e3, H0: 0.1 },
        },
        presentation: { visible: true, lineStyle: "dotted" },
        status: "ready",
        applicabilityStatus: "compatible",
        applicabilityReasons: [],
        evaluatedDatasetId: "derived:ref-copy",
        evaluatedRevision: 1,
      },
      {
        referenceId: "ref:pin",
        label: "Kittel · Pinned",
        bindingMode: "pin",
        quantityKind: "f0_scalar",
        pinnedSnapshot: {
          provenance: SAMPLE_PROVENANCE,
          quantityKind: "f0_scalar",
          evaluatedData: { f0Hz: 8.88e9 },
          branchId: "kittel-main",
          modeId: "kittel-m0",
          sampleId: "kittel-s0",
          pinnedAtIso: "2026-12-29T00:00:00.000Z",
        },
        presentation: { visible: true, lineStyle: "solid" },
        status: "ready",
        applicabilityStatus: "compatible",
        applicabilityReasons: [],
        evaluatedRevision: 1,
      },
    ],
    presentation: { yScale: "linear" },
    lastError: null,
    createdAtIso: "2026-12-29T00:00:00.000Z",
    updatedAtIso: "2026-12-29T00:00:00.000Z",
  };

  const comparison: AnalysisInstance = {
    instanceId: "inst:cmp",
    moduleId: "analysis.comparison",
    label: "FDM vs Kittel",
    folderId: null,
    sortOrder: 1,
    sourceId: null,
    sourceRevision: null,
    inputBindings: [
      {
        kind: "instance_output",
        instanceId: "inst:fft-fdm",
        outputId: "spectrum",
        outputRevision: "1",
        branchId: "branch-fdm-0",
        modeId: "mode-fdm-0",
      },
      {
        kind: "analytical_model",
        modelInstanceId: "amodel:kittel-1",
        modelRevision: "1",
        quantityId: "f0_scalar",
        branchId: "kittel-main",
        modeId: "kittel-m0",
      },
    ],
    targetScope: ENTIRE_DOMAIN_TARGET_SCOPE,
    draftParams: {},
    committedParams: {},
    computeRevision: 1,
    status: "ready",
    staleReason: null,
    resultDatasetId: "derived:cmp",
    resultRevision: 1,
    views: [],
    activeViewId: null,
    analyticalRefs: [],
    presentation: {},
    lastError: null,
    createdAtIso: "2026-12-29T00:00:00.000Z",
    updatedAtIso: "2026-12-29T00:00:00.000Z",
  };

  const unrelatedFft: AnalysisInstance = {
    ...fft,
    instanceId: "inst:fft-fem",
    label: "FFT · FEM",
    sourceId: "src:fem",
    inputBindings: [
      {
        kind: "source_dataset",
        runId: "run-fem",
        datasetId: "traj-fem",
        datasetRevision: "r1",
        sourceId: "src:fem",
      },
    ],
    analyticalRefs: [],
  };

  return {
    sources: [],
    sourceRevisions: { "src:fdm": "r1", "src:fem": "r1" },
    folders: [],
    analyticalModels: [kittel],
    instances: [fft, comparison, unrelatedFft],
    selection: { kind: "analysis-instance", instanceId: "inst:fft-fdm" },
    searchQuery: "",
  };
}

describe("analyzeDependencyGraph (computational vs presentational Stale rules)", () => {
  it("marks FFT and downstream Comparison stale on FFT param edit, leaving linked Kittel ready", () => {
    const next = applyInstanceComputeEdit(buildFixtureState(), "inst:fft-fdm", {
      draftParams: { component: "mx", window: "blackman_harris", zeroPad: 4 },
    });

    expect(next.instances.find((i) => i.instanceId === "inst:fft-fdm")?.status).toBe("stale");
    expect(next.instances.find((i) => i.instanceId === "inst:cmp")?.status).toBe("stale");
    expect(next.instances.find((i) => i.instanceId === "inst:fft-fem")?.status).toBe("ready");
    expect(next.analyticalModels[0]?.status).toBe("ready");
  });

  it("marks Kittel, its link reference, and Comparison stale on Kittel param edit — NEVER host FFT spectrum", () => {
    const next = applyAnalyticalModelComputeEdit(buildFixtureState(), "amodel:kittel-1", {
      draftParams: { Ms: 175e3, H0: 0.1 },
    });

    expect(next.analyticalModels[0]?.status).toBe("stale");
    const hostFft = next.instances.find((i) => i.instanceId === "inst:fft-fdm")!;
    // CRITICAL INVARIANT: Host FFT spectrum stays ready!
    expect(hostFft.status).toBe("ready");
    expect(hostFft.analyticalRefs.find((r) => r.referenceId === "ref:link")?.status).toBe("stale");
    expect(hostFft.analyticalRefs.find((r) => r.referenceId === "ref:copy")?.status).toBe("ready");
    expect(hostFft.analyticalRefs.find((r) => r.referenceId === "ref:pin")?.status).toBe("ready");
    expect(next.instances.find((i) => i.instanceId === "inst:cmp")?.status).toBe("stale");
  });

  it("never marks anything stale on presentation edits (color, visibility, line style, axis zoom)", () => {
    let state = buildFixtureState();
    state = applyInstancePresentationEdit(state, "inst:fft-fdm", {
      colorToken: "--fm-chart-teal",
      xRange: [2, 20],
      yScale: "log",
    });
    state = applyReferencePresentationEdit(state, "inst:fft-fdm", "ref:link", {
      visible: false,
      lineStyle: "dotted",
    });
    state = applyAnalyticalModelPresentationEdit(state, "amodel:kittel-1", {
      colorToken: "--fm-chart-blue",
    });

    expect(state.analyticalModels[0]?.status).toBe("ready");
    for (const instance of state.instances) {
      expect(instance.status).toBe("ready");
      for (const ref of instance.analyticalRefs) {
        expect(ref.status).toBe("ready");
      }
    }
  });

  it("propagates source revision changes only to bound analyses and their dependents", () => {
    const next = applySourceRevisionChange(buildFixtureState(), "src:fdm", "r2");

    expect(next.instances.find((i) => i.instanceId === "inst:fft-fdm")?.status).toBe("stale");
    expect(next.instances.find((i) => i.instanceId === "inst:cmp")?.status).toBe("stale");
    expect(next.instances.find((i) => i.instanceId === "inst:fft-fem")?.status).toBe("ready");
    expect(next.analyticalModels[0]?.status).toBe("ready");
  });

  it("marks downstream instances stale when upstream publishes a new result revision", () => {
    const computedFft = markInstanceComputed(buildFixtureState(), "inst:fft-fdm", {
      resultDatasetId: "derived:fft-fdm-r2",
      views: [
        {
          viewId: "spectrum",
          kind: "spectrum",
          label: "Spectrum",
          outputKey: "spectrum",
          requiresCompute: false,
          datasetId: "derived:fft-fdm-r2",
        },
      ],
    });
    expect(computedFft.instances.find((i) => i.instanceId === "inst:fft-fdm")?.status).toBe("ready");
    expect(computedFft.instances.find((i) => i.instanceId === "inst:cmp")?.status).toBe("stale");

    const computedModel = markAnalyticalModelComputed(buildFixtureState(), "amodel:kittel-1", {
      resultDatasetId: "derived:kittel-r2",
      provenance: SAMPLE_PROVENANCE,
    });
    expect(computedModel.analyticalModels[0]?.status).toBe("ready");
    const hostFft = computedModel.instances.find((i) => i.instanceId === "inst:fft-fdm")!;
    expect(hostFft.status).toBe("ready");
    expect(hostFft.analyticalRefs.find((r) => r.referenceId === "ref:link")?.status).toBe("stale");
  });
});

describe("analyzeDependencyGraph (Carbon #4 mid-run edits, attempt guards, cancel, revert & DAG guards)", () => {
  it("preserves invocation-time params and publishes Stale when analysis parameters are edited during Compute", () => {
    let state = buildFixtureState();
    // 1. Start Compute with Hann / zeroPad 2 / entire_domain.
    state = beginInstanceCompute(
      state,
      "inst:fft-fdm",
      { attemptId: "att-1", operation: "temporal_fft", methodVersion: "1.0.0" },
      "2026-12-30T00:01:00.000Z",
    );
    const runningFft = state.instances.find((i) => i.instanceId === "inst:fft-fdm")!;
    expect(runningFft.status).toBe("running");
    expect(runningFft.activeAttempt?.attemptId).toBe("att-1");
    expect(runningFft.activeAttempt?.invocationSnapshot.params).toEqual({
      component: "mz",
      window: "hann",
      zeroPad: 2,
    });

    // 2. User edits draftParams + targetScope WHILE Compute is running.
    state = applyInstanceComputeEdit(
      state,
      "inst:fft-fdm",
      {
        draftParams: { component: "mx", window: "blackman_harris", zeroPad: 4 },
        targetScope: { kind: "ferromagnet", objectId: "obj:free-layer" },
      },
      "2026-12-30T00:01:05.000Z",
    );
    const editedWhileRunning = state.instances.find((i) => i.instanceId === "inst:fft-fdm")!;
    expect(editedWhileRunning.status).toBe("running");
    // Frozen invocation snapshot MUST NOT be mutated by mid-run draft edits!
    expect(editedWhileRunning.activeAttempt?.invocationSnapshot.params).toEqual({
      component: "mz",
      window: "hann",
      zeroPad: 2,
    });
    expect(editedWhileRunning.activeAttempt?.invocationSnapshot.targetScope).toEqual(
      ENTIRE_DOMAIN_TARGET_SCOPE,
    );

    // 3. Original attempt `att-1` completes.
    state = markInstanceComputed(
      state,
      "inst:fft-fdm",
      {
        attemptId: "att-1",
        resultDatasetId: "derived:fft-fdm-r2",
        views: [
          {
            viewId: "spectrum",
            kind: "spectrum",
            label: "Spectrum",
            outputKey: "spectrum",
            requiresCompute: false,
            datasetId: "derived:fft-fdm-r2",
            branchId: "branch-fdm-0",
            modeId: "mode-fdm-0",
          },
        ],
      },
      "2026-12-30T00:01:10.000Z",
    );

    const published = state.instances.find((i) => i.instanceId === "inst:fft-fdm")!;
    // Result MUST retain invocation-time params and status MUST be "stale" (NOT "ready")!
    expect(published.status).toBe("stale");
    expect(published.staleReason).toContain("invocation-time");
    expect(published.activeAttempt).toBeNull();
    expect(published.resultDatasetId).toBe("derived:fft-fdm-r2");
    expect(published.committedParams).toEqual({ component: "mz", window: "hann", zeroPad: 2 });
    expect(published.committedSnapshot?.params).toEqual({
      component: "mz",
      window: "hann",
      zeroPad: 2,
    });
    expect(published.committedSnapshot?.targetScope).toEqual(ENTIRE_DOMAIN_TARGET_SCOPE);
    // User's newer mid-run draft MUST remain preserved!
    expect(published.draftParams).toEqual({
      component: "mx",
      window: "blackman_harris",
      zeroPad: 4,
    });
    expect(published.targetScope).toEqual({ kind: "ferromagnet", objectId: "obj:free-layer" });
  });

  it("preserves invocation-time params and publishes Stale when analytical model params are edited during Evaluate", () => {
    let state = buildFixtureState();
    state = beginAnalyticalModelCompute(
      state,
      "amodel:kittel-1",
      { attemptId: "m-att-1", operation: "evaluate" },
      "2026-12-30T00:02:00.000Z",
    );
    state = applyAnalyticalModelComputeEdit(
      state,
      "amodel:kittel-1",
      { draftParams: { Ms: 800e3, H0: 0.25 } },
      "2026-12-30T00:02:02.000Z",
    );
    expect(state.analyticalModels[0]?.status).toBe("running");

    state = markAnalyticalModelComputed(
      state,
      "amodel:kittel-1",
      {
        attemptId: "m-att-1",
        resultDatasetId: "derived:kittel-r2",
        provenance: SAMPLE_PROVENANCE,
      },
      "2026-12-30T00:02:05.000Z",
    );

    const model = state.analyticalModels[0]!;
    expect(model.status).toBe("stale");
    expect(model.committedParams).toEqual({ Ms: 140e3, H0: 0.1 });
    expect(model.committedSnapshot?.params).toEqual({ Ms: 140e3, H0: 0.1 });
    expect(model.draftParams).toEqual({ Ms: 800e3, H0: 0.25 });
    // Host FFT spectrum remains untouched & ready!
    expect(state.instances.find((i) => i.instanceId === "inst:fft-fdm")?.status).toBe("ready");
  });

  it("ignores late responses after cancellation or superseded attempts, and preserves prior results on failure", () => {
    let state = buildFixtureState();
    state = beginInstanceCompute(state, "inst:fft-fdm", { attemptId: "att-1" });
    state = cancelInstanceCompute(state, "inst:fft-fdm", "att-1");
    expect(state.instances.find((i) => i.instanceId === "inst:fft-fdm")?.status).toBe("ready");

    // Late completion of cancelled `att-1` must be ignored completely.
    const afterLate = markInstanceComputed(state, "inst:fft-fdm", {
      attemptId: "att-1",
      resultDatasetId: "derived:stale-late",
      views: [],
    });
    expect(afterLate).toBe(state);

    // Superseded attempt `att-2` replaced by `att-3`.
    state = beginInstanceCompute(state, "inst:fft-fdm", { attemptId: "att-2" });
    state = beginInstanceCompute(state, "inst:fft-fdm", { attemptId: "att-3" });
    expect(
      markInstanceComputed(state, "inst:fft-fdm", {
        attemptId: "att-2",
        resultDatasetId: "derived:wrong",
        views: [],
      }),
    ).toBe(state);

    // Failure of `att-3` preserves prior resultDatasetId and committedParams.
    state = markInstanceFailed(state, "inst:fft-fdm", {
      attemptId: "att-3",
      error: "GPU VRAM exceeded",
    });
    const failed = state.instances.find((i) => i.instanceId === "inst:fft-fdm")!;
    expect(failed.status).toBe("failed");
    expect(failed.lastError).toBe("GPU VRAM exceeded");
    expect(failed.resultDatasetId).toBe("derived:fft-fdm");
    expect(failed.committedParams).toEqual({ component: "mz", window: "hann", zeroPad: 2 });

    // Analytical model cancel & failure behave identically.
    state = beginAnalyticalModelCompute(state, "amodel:kittel-1", { attemptId: "m-1" });
    state = applyAnalyticalModelComputeEdit(state, "amodel:kittel-1", {
      draftParams: { Ms: 200e3, H0: 0.1 },
    });
    state = cancelAnalyticalModelCompute(state, "amodel:kittel-1", "m-1");
    expect(state.analyticalModels[0]?.status).toBe("stale");

    state = beginAnalyticalModelCompute(state, "amodel:kittel-1", { attemptId: "m-2" });
    state = markAnalyticalModelFailed(state, "amodel:kittel-1", {
      attemptId: "m-2",
      error: "Invalid composition",
    });
    expect(state.analyticalModels[0]?.status).toBe("failed");
    expect(state.analyticalModels[0]?.resultDatasetId).toBe("derived:kittel-1");
  });

  it("reverts draft to committed config and clears downstream stale warnings when no other dependency changed", () => {
    let state = buildFixtureState();
    state = applyInstanceComputeEdit(state, "inst:fft-fdm", {
      draftParams: { component: "mx", window: "hann", zeroPad: 4 },
    });
    expect(state.instances.find((i) => i.instanceId === "inst:fft-fdm")?.status).toBe("stale");
    expect(state.instances.find((i) => i.instanceId === "inst:cmp")?.status).toBe("stale");

    state = revertInstanceToCommitted(state, "inst:fft-fdm");
    expect(state.instances.find((i) => i.instanceId === "inst:fft-fdm")?.status).toBe("ready");
    expect(state.instances.find((i) => i.instanceId === "inst:fft-fdm")?.draftParams).toEqual({
      component: "mz",
      window: "hann",
      zeroPad: 2,
    });
    expect(state.instances.find((i) => i.instanceId === "inst:cmp")?.status).toBe("ready");

    // Same for analytical model revert: clears stale on model, link ref, and comparison.
    state = applyAnalyticalModelComputeEdit(state, "amodel:kittel-1", {
      draftParams: { Ms: 500e3, H0: 0.2 },
    });
    expect(state.analyticalModels[0]?.status).toBe("stale");
    expect(state.instances.find((i) => i.instanceId === "inst:cmp")?.status).toBe("stale");

    state = revertAnalyticalModelToCommitted(state, "amodel:kittel-1");
    expect(state.analyticalModels[0]?.status).toBe("ready");
    expect(
      state.instances
        .find((i) => i.instanceId === "inst:fft-fdm")
        ?.analyticalRefs.find((r) => r.referenceId === "ref:link")?.status,
    ).toBe("ready");
    expect(state.instances.find((i) => i.instanceId === "inst:cmp")?.status).toBe("ready");
  });

  it("detects compute cycles, folder cycles separately, active consumers, and invalid pins", () => {
    const state = buildFixtureState();
    expect(validateAnalyzeWorkspaceGraph(state)).toEqual([]);

    // Compute cycle detection: inst:fft-fdm -> inst:cmp -> inst:fft-fdm.
    expect(
      wouldCreateInstanceCycle(state.instances, "inst:fft-fdm", [
        {
          kind: "instance_output",
          instanceId: "inst:cmp",
          outputId: "diff",
          outputRevision: "1",
        },
      ]),
    ).toBe(true);
    // Self-reference cycle.
    expect(
      wouldCreateInstanceCycle(state.instances, "inst:fft-fdm", [
        {
          kind: "instance_output",
          instanceId: "inst:fft-fdm",
          outputId: "spectrum",
          outputRevision: "1",
        },
      ]),
    ).toBe(true);

    // Folder cycle detection (separate from compute graph).
    const folders = [
      { folderId: "f-a", label: "A", section: "analyses" as const, parentFolderId: null, sortOrder: 0, collapsed: false },
      { folderId: "f-b", label: "B", section: "analyses" as const, parentFolderId: "f-a", sortOrder: 1, collapsed: false },
    ];
    expect(wouldCreateFolderCycle(folders, "f-a", "f-b")).toBe(true);
    expect(wouldCreateFolderCycle(folders, "f-b", null)).toBe(false);

    // Consumer listing for safe delete guards.
    expect(listConsumersOfSource(state, "src:fdm").map((c) => c.instanceId)).toEqual(["inst:fft-fdm"]);
    expect(listConsumersOfInstance(state, "inst:fft-fdm").map((c) => c.instanceId)).toEqual(["inst:cmp"]);
    expect(listConsumersOfAnalyticalModel(state, "amodel:kittel-1")).toHaveLength(2);
  });
});
