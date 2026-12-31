import { describe, expect, it } from "vitest";

import {
  createAnalyzeWorkspaceStore,
  createDerivedDatasetRegistry,
  DerivedPayloadCache,
} from "@/kernel/analysis";
import type { AnalyticalModelInstance } from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";

import {
  buildAnalyticalDerivedDatasetRecipe,
  toScientificModelProvenance,
  type EvaluateResultDto,
} from "./analyticalStudyModel";
import {
  buildComparisonEntriesFromWorkspaceInstance,
  buildComparisonPayloadFromEvaluateResult,
  computeExplicitComparisonDifference,
  createCopiedReferenceBinding,
  createLinkedReferenceBinding,
  createPinnedReferenceBinding,
  evaluateComparisonCompatibility,
  importComparisonTableSeries,
  propagateAnalyticalModelEditToComparison,
  resolveComparisonEntriesAvailability,
  type ComparisonSeriesEntry,
} from "./comparisonModel";
import type { TrajectoryPostprocessResultWithTarget } from "./targetScopeModel";

function makeFftEntry(overrides: Partial<ComparisonSeriesEntry> = {}): ComparisonSeriesEntry {
  return {
    entryId: "fft-1",
    label: "FFT · Free Layer",
    sourceKind: "instance_output",
    provenanceLabel: "FFT Spectrum rev 1",
    instanceId: "inst-fft-1",
    outputId: "spectrum",
    outputRevision: "1",
    payloadLeaseId: "lease:fft-1",
    status: "ready",
    availability: { state: "ready" },
    presentation: { visible: true, lineStyle: "solid" },
    payload: {
      kind: "curve_1d",
      xAxis: "frequency_hz",
      yAxis: "custom",
      xLabel: "Frequency f",
      xUnitSi: "Hz",
      yLabel: "PSD",
      yUnitSi: "1/Hz",
      quantityKind: "fft_psd",
      normalization: "psd_one_sided",
      sampleIds: ["b0", "b1", "b2"],
      xSi: [5e9, 8.88e9, 15e9],
      ySi: [0.01, 1.0, 0.02],
    },
    ...overrides,
  };
}

function makeDispersionEntry(
  entryId: string,
  label: string,
  yOffsetHz = 0,
  overrides: Partial<ComparisonSeriesEntry> = {},
): ComparisonSeriesEntry {
  return {
    entryId,
    label,
    sourceKind: "simulation_data",
    provenanceLabel: "Dispersion f(k)",
    status: "ready",
    availability: { state: "ready" },
    presentation: { visible: true, lineStyle: "solid" },
    payload: {
      kind: "curve_1d",
      xAxis: "wavevector_rad_per_m",
      yAxis: "frequency_hz",
      xLabel: "Wavevector k",
      xUnitSi: "rad/m",
      yLabel: "Frequency f",
      yUnitSi: "Hz",
      quantityKind: "f_of_k",
      normalization: "absolute_si",
      sampleIds: ["k0", "k1", "k2"],
      xSi: [0, 5e6, 10e6],
      ySi: [8.0e9 + yOffsetHz, 9.2e9 + yOffsetHz, 10.6e9 + yOffsetHz],
    },
    ...overrides,
  };
}

const KITTEL_F0_EVAL: EvaluateResultDto = {
  quantity: "f0_scalar",
  payload: {
    kind: "scalar",
    branch_id: "kittel_f0",
    sample_id: "kittel_f0:s0",
    value_si: 8.88e9,
    unit_si: "Hz",
    label: "Kittel f0",
  },
  provenance: {
    model_id: "fmr.kittel",
    model_version: "1.0.0",
    implementation_version: "0.1.0",
    formulation_id: "uniform_saturated",
    enabled_effects: ["demagnetization_shape"],
    effective_parameters_si: { Ms: 140000, B_ext: 0.1 },
    sampling: {},
    publications: [],
    implementation_validation_status: "verified_publication_reproduction",
    applicability_status: "compatible",
    input_sha256: "abc123",
  },
};

const KS_DISPERSION_EVAL: EvaluateResultDto = {
  quantity: "f_of_k",
  payload: {
    kind: "curve1_d",
    x_label: "Wavevector k",
    x_unit_si: "rad/m",
    y_label: "Frequency f",
    y_unit_si: "Hz",
    branches: [
      {
        branch_id: "ks_n0",
        mode_id: "n0",
        label: "Kalinikos–Slavin n = 0",
        mode_index: 0,
        sample_ids: ["ks_n0:s0", "ks_n0:s1", "ks_n0:s2"],
        x_si: [0, 5e6, 10e6],
        y_si: [8.1e9, 9.3e9, 10.7e9],
      },
    ],
  },
  provenance: {
    model_id: "dispersion.kalinikos_slavin",
    model_version: "1.0.0",
    implementation_version: "0.1.0",
    formulation_id: "diagonal_unpinned",
    enabled_effects: ["dipole_exchange"],
    effective_parameters_si: { Ms: 800000, Aex: 13e-12, thickness_m: 50e-9 },
    sampling: {},
    publications: [],
    implementation_validation_status: "verified_publication_reproduction",
    applicability_status: "compatible",
    input_sha256: "ks456",
  },
};

describe("comparisonModel (Stage 1E & 1F compatibility, Link/Copy/Pin, and Difference)", () => {
  it("requires >= 2 inputs, blocks synthetic fallbacks, unspecified normalization, and f(k) on FFT frequency axis", () => {
    // 1. Insufficient inputs
    const single = evaluateComparisonCompatibility([makeFftEntry()]);
    expect(single.canPlotOverlay).toBe(false);
    expect(single.blockers.map((b) => b.code)).toContain("insufficient_inputs");

    // 2. Synthetic fallback blocked
    const synthetic = evaluateComparisonCompatibility([
      makeFftEntry(),
      makeFftEntry({ entryId: "fft-syn", label: "Preview", syntheticFallback: true }),
    ]);
    expect(synthetic.canPlotOverlay).toBe(false);
    expect(synthetic.blockers.map((b) => b.code)).toContain("synthetic_fallback_forbidden");

    // 3. Unspecified normalization blocked
    const unspec = evaluateComparisonCompatibility([
      makeFftEntry(),
      makeFftEntry({
        entryId: "fft-unspec",
        payload: {
          ...(makeFftEntry().payload as Extract<ComparisonSeriesEntry["payload"], { kind: "curve_1d" }>),
          normalization: "unspecified",
        },
      }),
    ]);
    expect(unspec.canPlotOverlay).toBe(false);
    expect(unspec.blockers.map((b) => b.code)).toContain("normalization_unspecified");

    // 4. Stage 1F guardrail: Kalinikos–Slavin f(k) blocked on FFT frequency axis!
    const ksEntry: ComparisonSeriesEntry = {
      entryId: "ks-1",
      label: "Kalinikos–Slavin f(k)",
      sourceKind: "analytical_model",
      provenanceLabel: "dispersion.kalinikos_slavin",
      status: "ready",
      availability: { state: "ready" },
      presentation: { visible: true, lineStyle: "dashed" },
      payload: buildComparisonPayloadFromEvaluateResult(KS_DISPERSION_EVAL),
    };
    const mismatch = evaluateComparisonCompatibility([makeFftEntry(), ksEntry]);
    expect(mismatch.canPlotOverlay).toBe(false);
    expect(mismatch.blockers.map((b) => b.code)).toContain("incompatible_x_axis");
  });

  it("renders f0_scalar as a vertical frequency marker without faking amplitude and allows KS f(k) vs dispersion f(k)", () => {
    const f0Payload = buildComparisonPayloadFromEvaluateResult(KITTEL_F0_EVAL);
    expect(f0Payload?.kind).toBe("scalar_marker");
    if (f0Payload?.kind === "scalar_marker") {
      expect(f0Payload.suppliesAmplitude).toBe(false);
    }

    const markerEntry: ComparisonSeriesEntry = {
      entryId: "kittel-marker",
      label: "Kittel f0",
      sourceKind: "analytical_model",
      bindingMode: "pin",
      provenanceLabel: "fmr.kittel (Pinned)",
      status: "ready",
      availability: { state: "ready" },
      presentation: { visible: true, lineStyle: "dashed" },
      payload: f0Payload,
    };
    const fftWithF0 = evaluateComparisonCompatibility([makeFftEntry(), markerEntry]);
    expect(fftWithF0.canPlotOverlay).toBe(true);
    expect(fftWithF0.markerEntries).toHaveLength(1);
    expect(fftWithF0.canComputeDifference).toBe(false);

    // Stage 1F automatic compatibility: KS f(k) vs simulation dispersion f(k)
    const simDisp = makeDispersionEntry("sim-disp", "Sim Dispersion");
    const ksDisp: ComparisonSeriesEntry = {
      entryId: "ks-disp",
      label: "Kalinikos–Slavin n = 0",
      sourceKind: "analytical_model",
      bindingMode: "link",
      provenanceLabel: "dispersion.kalinikos_slavin",
      status: "ready",
      availability: { state: "ready" },
      presentation: { visible: true, lineStyle: "dashed" },
      payload: buildComparisonPayloadFromEvaluateResult(KS_DISPERSION_EVAL),
    };
    const compat = evaluateComparisonCompatibility([simDisp, ksDisp]);
    expect(compat.canPlotOverlay).toBe(true);
    expect(compat.canComputeDifference).toBe(true);

    const diff = computeExplicitComparisonDifference(ksDisp, simDisp);
    expect(diff.ok).toBe(true);
    if (diff.ok) {
      expect(diff.sampleCount).toBe(3);
      expect(diff.rmseSi).toBeCloseTo(0.1e9, -4);
      expect(diff.maxAbsErrorSi).toBeCloseTo(0.1e9, -4);
    }
  });

  it("enforces full Link / Copy / Pin lifecycle across model edits, cache eviction, missing My Models, and missing CSV", () => {
    const modelInstance: AnalyticalModelInstance = {
      modelInstanceId: "m-ks-1",
      modelId: "dispersion.kalinikos_slavin",
      modelVersion: "1.0.0",
      label: "KS · Py 50 nm",
      folderId: null,
      sortOrder: 0,
      formulationId: "diagonal_unpinned",
      enabledEffects: ["dipole_exchange"],
      draftParams: { Ms: 800000, Aex: 13e-12, thickness_m: 50e-9 },
      committedParams: { Ms: 800000, Aex: 13e-12, thickness_m: 50e-9 },
      executionMode: "evaluate",
      fitParameterModes: {},
      samplingSpec: {},
      computeRevision: 1,
      status: "ready",
      staleReason: null,
      resultDatasetId: null,
      provenance: null,
      presentation: { visible: true },
      lastError: null,
      createdAtIso: "2026-12-30T00:00:00.000Z",
      updatedAtIso: "2026-12-30T00:00:00.000Z",
    };

    const linkedRef = createLinkedReferenceBinding({
      referenceId: "ref-link",
      modelInstance,
      quantityKind: "f_of_k",
    });
    const copiedRef = createCopiedReferenceBinding({
      referenceId: "ref-copy",
      modelInstance,
      quantityKind: "f_of_k",
    });
    const { binding: pinnedRef } = createPinnedReferenceBinding({
      referenceId: "ref-pin",
      label: modelInstance.label,
      evaluateResult: KS_DISPERSION_EVAL,
    });
    expect(pinnedRef).not.toBeNull();

    const csvImport = importComparisonTableSeries(
      "k_rad_um,f_GHz\n0,8.0\n5,9.2\n10,10.6",
      {
        label: "Experiment CSV",
        fileName: "exp.csv",
        externalFilePath: "/data/exp.csv",
        format: "csv",
        xColumn: "k_rad_um",
        yColumn: "f_GHz",
        xAxis: "wavevector_rad_per_m",
        yAxis: "frequency_hz",
        xLabel: "Wavevector k",
        xUnitSi: "rad/m",
        xUnitToSiFactor: 1e6,
        yLabel: "Frequency f",
        yUnitSi: "Hz",
        yUnitToSiFactor: 1e9,
        normalization: "absolute_si",
      },
      "csv-1",
    );
    expect(csvImport.errors).toEqual([]);
    expect(csvImport.entry).not.toBeNull();

    const initialEntries: ComparisonSeriesEntry[] = [
      makeFftEntry(),
      {
        entryId: linkedRef.referenceId,
        label: linkedRef.label,
        sourceKind: "analytical_model",
        bindingMode: "link",
        targetModelInstanceId: linkedRef.targetModelInstanceId,
        provenanceLabel: "Linked KS",
        status: "ready",
        availability: { state: "ready" },
        presentation: linkedRef.presentation,
        payload: buildComparisonPayloadFromEvaluateResult(KS_DISPERSION_EVAL),
      },
      {
        entryId: copiedRef.referenceId,
        label: copiedRef.label,
        sourceKind: "analytical_model",
        bindingMode: "copy",
        copiedConfig: copiedRef.copiedConfig,
        provenanceLabel: "Copied KS",
        status: "ready",
        availability: { state: "ready" },
        presentation: copiedRef.presentation,
        payload: buildComparisonPayloadFromEvaluateResult(KS_DISPERSION_EVAL),
      },
      {
        entryId: pinnedRef!.referenceId,
        label: pinnedRef!.label,
        sourceKind: "analytical_model",
        bindingMode: "pin",
        pinnedSnapshot: pinnedRef!.pinnedSnapshot,
        provenanceLabel: "Pinned KS",
        status: "ready",
        availability: { state: "ready" },
        presentation: pinnedRef!.presentation,
        payload: buildComparisonPayloadFromEvaluateResult(KS_DISPERSION_EVAL),
      },
      csvImport.entry!,
    ];

    // 1. Model edit -> ONLY `link` becomes stale; `copy`, `pin`, FFT, and CSV stay `ready`!
    const afterEdit = propagateAnalyticalModelEditToComparison(
      initialEntries,
      "m-ks-1",
      modelInstance.label,
    );
    expect(afterEdit.find((e) => e.entryId === "ref-link")?.status).toBe("stale");
    expect(afterEdit.find((e) => e.entryId === "ref-copy")?.status).toBe("ready");
    expect(afterEdit.find((e) => e.entryId === "ref-pin")?.status).toBe("ready");
    expect(afterEdit.find((e) => e.entryId === "fft-1")?.status).toBe("ready");

    // 2. DerivedPayloadCache eviction + missing external CSV + missing My Models
    const emptyCache = new DerivedPayloadCache(1024);
    const afterEviction = resolveComparisonEntriesAvailability(afterEdit, {
      payloadCache: emptyCache,
      projectModels: [modelInstance],
      existingExternalFiles: new Set(),
      myModelsAvailable: false,
    });
    expect(afterEviction.find((e) => e.entryId === "fft-1")?.availability.state).toBe(
      "cache_evicted_unavailable",
    );
    expect(afterEviction.find((e) => e.entryId === "csv-1")?.availability.state).toBe(
      "external_file_missing",
    );
    expect(afterEviction.find((e) => e.entryId === "ref-copy")?.availability.state).toBe(
      "ready",
    );
    expect(afterEviction.find((e) => e.entryId === "ref-pin")?.availability.state).toBe(
      "ready",
    );
  });

  it("projects live workspace FFT outputs + Link/Copy/Pin references via buildComparisonEntriesFromWorkspaceInstance", () => {
    const workspace = createAnalyzeWorkspaceStore();
    const derived = createDerivedDatasetRegistry();

    const model = workspace.createAnalyticalModelInstance({
      modelInstanceId: "m-kittel",
      modelId: "fmr.kittel",
      label: "Kittel · Free Layer",
      draftParams: { Ms: 140000, B_ext: 0.1 },
      select: false,
    });
    const modelDs = derived.register({
      id: "derived:model:m-kittel:f0_scalar:abc123",
      cacheKey: "abc123",
      label: "Kittel f0",
      parentSourceId: model.modelInstanceId,
      parentSourceKind: "standalone-file",
      producerInstanceId: model.modelInstanceId,
      outputId: "f0_scalar",
      outputRevision: 1,
      datasetKind: "fmr_spectrum",
      recipe: buildAnalyticalDerivedDatasetRecipe("fmr.kittel", "f0_scalar"),
      payload: KITTEL_F0_EVAL,
    });
    workspace.beginAnalyticalModelCompute(model.modelInstanceId, {
      attemptId: "att-m",
      operation: "evaluate",
    });
    workspace.markAnalyticalModelComputed(model.modelInstanceId, {
      attemptId: "att-m",
      resultDatasetId: modelDs.id,
      provenance: toScientificModelProvenance(KITTEL_F0_EVAL.provenance),
    });

    const fftFull = workspace.createDraftInstance({
      instanceId: "inst-full",
      moduleId: "analysis.fft-spectrum",
      label: "FFT · Full",
    });
    const fftResult: TrajectoryPostprocessResultWithTarget = {
      cache_key: "ck-full",
      cached: false,
      operation: "temporal_fft",
      frequencies_hz: [5e9, 8.88e9, 15e9],
      psd: [0.01, 1.0, 0.02],
      chi_real: [0, 0, 0],
      chi_imag: [0, 0, 0],
      peaks: [{ frequency_hz: 8.88e9, power: 1.0 }],
      k_axis_rad_per_m: [],
      k2_axis_rad_per_m: [],
      stft_times_s: [],
      python_script: "",
      psd_unit: "1/Hz",
    };
    const fftDs = derived.register({
      id: "derived:ck-full",
      cacheKey: "ck-full",
      label: "FFT · Full",
      parentSourceId: "src-1",
      parentSourceKind: "standalone-file",
      producerInstanceId: fftFull.instanceId,
      outputId: "spectrum",
      outputRevision: 1,
      datasetKind: "fmr_spectrum",
      recipe: {
        kind: "single-trajectory",
        spec: {
          path: "/runs/film/m.zarr",
          baseline: "mean",
          roi_crop_absorber: false,
          window: "hann",
          zero_pad_factor: 2,
          component: "mz",
          operation: "temporal_fft",
          persist_to_results: false,
        },
      },
      payload: fftResult,
    });
    workspace.beginInstanceCompute(fftFull.instanceId, {
      attemptId: "att-f",
      operation: "temporal_fft",
    });
    workspace.markInstanceComputed(fftFull.instanceId, {
      attemptId: "att-f",
      resultDatasetId: fftDs.id,
    });

    const latestModel = workspace
      .get()
      .analyticalModels.find((m) => m.modelInstanceId === model.modelInstanceId)!;
    const pinned = createPinnedReferenceBinding({
      referenceId: "ref-pin",
      label: latestModel.label,
      evaluateResult: KITTEL_F0_EVAL,
    }).binding!;

    const cmp = workspace.createDraftInstance({
      instanceId: "inst-cmp",
      moduleId: "analysis.comparison",
      label: "Compare Full vs Kittel",
      inputBindings: [
        {
          kind: "instance_output",
          instanceId: fftFull.instanceId,
          outputId: "spectrum",
          outputRevision: "1",
          role: "series",
          label: "FFT · Full",
        },
      ],
      analyticalRefs: [
        createLinkedReferenceBinding({
          referenceId: "ref-link",
          modelInstance: latestModel,
          quantityKind: "f0_scalar",
          evaluatedDatasetId: modelDs.id,
        }),
        pinned,
      ],
    });

    const beforeEdit = buildComparisonEntriesFromWorkspaceInstance(
      cmp,
      workspace.getWorkspaceState(),
      derived,
    );
    expect(beforeEdit).toHaveLength(3);
    expect(evaluateComparisonCompatibility(beforeEdit).canPlotOverlay).toBe(true);

    // Edit Kittel Ms -> ONLY `ref:ref-link` turns stale; `ref:ref-pin` & FFT stay ready!
    workspace.updateAnalyticalModelDraft(model.modelInstanceId, {
      draftParams: { Ms: 200000, B_ext: 0.1 },
    });
    const updatedCmp = workspace
      .get()
      .instances.find((i) => i.instanceId === cmp.instanceId)!;
    const afterEdit = buildComparisonEntriesFromWorkspaceInstance(
      updatedCmp,
      workspace.getWorkspaceState(),
      derived,
    );
    expect(afterEdit.find((e) => e.entryId === "ref:ref-link")?.status).toBe("stale");
    expect(afterEdit.find((e) => e.entryId === "ref:ref-pin")?.status).toBe("ready");
    expect(afterEdit.find((e) => e.entryId === "binding:inst:inst-full:spectrum")?.status).toBe(
      "ready",
    );

    // Evict DerivedPayloadCache -> FFT unavailable, Pin STILL ready!
    derived.evictAll();
    const afterEvict = buildComparisonEntriesFromWorkspaceInstance(
      updatedCmp,
      workspace.getWorkspaceState(),
      derived,
    );
    expect(
      afterEvict.find((e) => e.entryId === "binding:inst:inst-full:spectrum")?.availability
        .state,
    ).toBe("cache_evicted_unavailable");
    expect(afterEvict.find((e) => e.entryId === "ref:ref-pin")?.availability.state).toBe(
      "ready",
    );
  });
});
