import { describe, expect, it } from "vitest";

import {
  ANALYZE_MODULE_REGISTRY as modules,
  createAnalyzeDraftInstance,
  createAnalyzeWorkspaceStore,
  createAnalysisContextStore,
  createDerivedDatasetRegistry,
  evaluateDefinitionAvailability,
  type AnalysisSource,
} from "@/kernel/analysis";

import { buildAnalyzeAvailabilityContext, catalogSpectrumChoices } from "./analyzeCatalogModel";
import { buildAnalyzeTreeProjection } from "./analyzeTreeModel";

function fixture() {
  const workspace = createAnalyzeWorkspaceStore();
  const registry = createDerivedDatasetRegistry();
  const source = workspace.registerSource({
    id: "archive", path: "wave.zarr", label: "LLG", format: "zarr_v2", kind: "standalone-file",
  }, { revision: "a" });
  const other = workspace.registerSource({ ...source, id: "other", label: "Other" });
  function publish(id: string, spatial = false, bound: AnalysisSource = source) {
    workspace.createDraftInstance({
      instanceId: id, label: id, sourceId: bound.id,
      moduleId: spatial ? "analysis.space-time-fft" : "analysis.fft-spectrum",
    });
    const spec = {
      operation: spatial ? "dispersion_1d" as const : "temporal_fft" as const,
      path: "wave.zarr", component: "mz" as const, baseline: "mean" as const,
      window: "hann" as const, zero_pad_factor: 1, roi_crop_absorber: false,
      persist_to_results: false, target_scope: { kind: "all_recorded_samples" as const },
    };
    registry.register({
      id, cacheKey: id, label: id, parentSourceId: bound.id, parentSourceKind: bound.kind,
      producerInstanceId: id, outputId: spatial ? "dsf" : "spectrum", outputRevision: 1,
      datasetKind: spatial ? "dsf_1d" : "fmr_spectrum", recipe: { kind: "single-trajectory", spec },
      payload: {
        cache_key: id, operation: spec.operation, frequencies_hz: [0, 1e9], psd: [0, 1],
        k_axis_rad_per_m: [-1, 0], heatmap_2d: { shape: [2, 2], values: [0, 0, 1, 0] },
      },
    });
    workspace.beginInstanceCompute(id, { attemptId: id, operation: spec.operation });
    workspace.markInstanceComputed(id, { attemptId: id, operation: spec.operation, resultDatasetId: id });
  }
  return { workspace, registry, source, other, publish };
}

describe("catalog inputs from computed FFT instances", () => {
  it("does not offer an unrelated spectrum, an uncomputed axis, stale data or an evicted payload", () => {
    const { workspace, source, registry, other, publish } = fixture();
    publish("dsf", true, other);
    publish("first", true);
    publish("second", true);
    workspace.patchInstanceDraftParams("first", { window: "hamming" });
    registry.remove("second");
    const context = () => buildAnalyzeAvailabilityContext(workspace.get(), source, modules, false, registry);
    expect(context().availableParentOutputKinds).toEqual([]);
    publish("own", true);
    expect(context().availableParentOutputKinds).toEqual(["dsf_1d"]);
    expect(evaluateDefinitionAvailability(modules.getDefinition("analysis.dispersion")!, context()).status).toBe("available");
  });

  it("binds only the chosen output revision and does not compute when adding a view", () => {
    const { workspace, source, registry, publish } = fixture();
    publish("FFT A");
    publish("FFT B");
    publish("DSF", true);
    const context = buildAnalyzeAvailabilityContext(workspace.get(), source, modules, false, registry);
    const choices = catalogSpectrumChoices(modules.getDefinition("analysis.resonance")!, context);
    expect(choices.map((row) => row.label)).toEqual(["FFT A · r1", "FFT B · r1"]);
    const { instance } = createAnalyzeDraftInstance(choices[1]!.input, {
      analyzeWorkspace: workspace, analysisContext: createAnalysisContextStore(), moduleRegistry: modules,
    });
    expect(instance).toMatchObject({
      status: "draft", sourceId: "archive", sourceRevision: "a", computeRevision: 0,
      inputBindings: [{
        kind: "instance_output", role: "spectrum", instanceId: "FFT B", outputId: "spectrum", outputRevision: "1",
      }],
    });
    const dsf = catalogSpectrumChoices(modules.getDefinition("analysis.dispersion")!, context);
    expect(dsf).toHaveLength(1);
    expect(dsf[0]?.input.inputBindings?.[0]).toMatchObject({
      kind: "instance_output", role: "dispersion_input", instanceId: "DSF", outputId: "dsf",
    });
  });

  it("shows a linked result as stale as soon as its producer changes and identifies the unavailable IFC", () => {
    const { workspace, source, registry, publish } = fixture();
    publish("DSF", true);
    const context = buildAnalyzeAvailabilityContext(workspace.get(), source, modules, false, registry);
    const [option] = catalogSpectrumChoices(modules.getDefinition("analysis.dispersion")!, context);
    const { instance } = createAnalyzeDraftInstance(option!.input, {
      analyzeWorkspace: workspace, analysisContext: createAnalysisContextStore(), moduleRegistry: modules,
    });
    const rows = () => buildAnalyzeTreeProjection(workspace.get(), new Set([instance.instanceId])).sections[1]!.rows;
    const link = () => rows().find((row) => row.id === instance.instanceId);
    expect(link()?.badgeText).toBe("Linked · r1");
    expect(rows().find((row) => row.view?.kind === "ifc")?.disabledReason).toMatch(/two wavevector axes/);
    workspace.patchInstanceDraftParams("DSF", { window: "hamming" });
    expect(link()).toMatchObject({ status: "stale", badgeText: "Stale · r1" });
    workspace.beginInstanceCompute("DSF", { attemptId: "next" });
    workspace.markInstanceComputed("DSF", { attemptId: "next", resultDatasetId: "second" });
    expect(link()?.badgeText).toBe("Stale · r1");
  });

  it("lets a raw LLG study add a resonance view only after a temporal FFT is published", () => {
    const { workspace, source, registry, publish } = fixture();
    const available = () => evaluateDefinitionAvailability(
      modules.getDefinition("analysis.resonance")!,
      buildAnalyzeAvailabilityContext(workspace.get(), source, modules, false, registry),
    ).status;
    expect(available()).not.toBe("available");
    publish("FFT A");
    expect(available()).toBe("available");
  });
});
