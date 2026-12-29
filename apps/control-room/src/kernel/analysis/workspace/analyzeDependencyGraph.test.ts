import { describe, expect, it } from "vitest";

import {
  applyAnalyticalModelComputeEdit,
  applyAnalyticalModelPresentationEdit,
  applyInstanceComputeEdit,
  applyInstancePresentationEdit,
  applyReferencePresentationEdit,
  applySourceRevisionChange,
  markAnalyticalModelComputed,
  markInstanceComputed,
} from "./analyzeDependencyGraph";
import {
  ENTIRE_DOMAIN_TARGET_SCOPE,
  type AnalysisInstance,
  type AnalyticalModelInstance,
  type AnalyzeWorkspaceState,
} from "./analyzeWorkspaceTypes";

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
    provenance: null,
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
          provenance: {
            modelId: "fmr.kittel",
            modelVersion: "1.0.0",
            implementationVersion: "0.1.0",
            formulationId: "uniform_saturated",
            enabledEffects: [],
            effectiveParametersSi: { Ms: 140e3, H0: 0.1 },
            samplingSpec: {},
            publications: [],
            implementationValidationStatus: "verified_publication_reproduction",
            applicabilityStatus: "compatible",
          },
          quantityKind: "f0_scalar",
          evaluatedData: { f0Hz: 8.88e9 },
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
      },
      {
        kind: "analytical_model",
        modelInstanceId: "amodel:kittel-1",
        modelRevision: "1",
        quantityId: "f0_scalar",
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
      provenance: {
        modelId: "fmr.kittel",
        modelVersion: "1.0.0",
        implementationVersion: "0.1.0",
        formulationId: "uniform_saturated",
        enabledEffects: [],
        effectiveParametersSi: { Ms: 140e3, H0: 0.1 },
        samplingSpec: {},
        publications: [],
        implementationValidationStatus: "verified_publication_reproduction",
        applicabilityStatus: "compatible",
      },
    });
    expect(computedModel.analyticalModels[0]?.status).toBe("ready");
    const hostFft = computedModel.instances.find((i) => i.instanceId === "inst:fft-fdm")!;
    expect(hostFft.status).toBe("ready");
    expect(hostFft.analyticalRefs.find((r) => r.referenceId === "ref:link")?.status).toBe("stale");
  });
});
