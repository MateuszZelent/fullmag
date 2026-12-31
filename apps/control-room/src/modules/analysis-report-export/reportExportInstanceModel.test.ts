import { describe, expect, it } from "vitest";

import {
  DEFAULT_REPORT_EXPORT_PARAMS,
  prepareReportExportBundle,
} from "./reportExportInstanceModel";

describe("reportExportInstanceModel", () => {
  const baseExecution = {
    solverExecution: {
      requested: "auto",
      resolved: "fem_gpu",
      discretization: "fem" as const,
      precision: "fp64",
    },
    analysisExecution: {
      requested_execution: "auto",
      resolved_execution: "cpu",
      discretization: "fem" as const,
      analysis_device: "cpu" as const,
    },
  };

  it("prepares a valid 7-section 16:9 PPTX request and canonical Python script bound to exact input revisions", () => {
    const bundle = prepareReportExportBundle({
      draft: {
        ...DEFAULT_REPORT_EXPORT_PARAMS,
        title: "Skyrmion Study Q4",
        outputFilename: "skyrmion_q4.pptx",
        theme: "presentation_dark",
      },
      inputBindings: [
        {
          instanceId: "inst-modes-1",
          resultId: "measured-modes",
          resultCacheKey: "cache-key-4",
          moduleId: "analysis.topological-modes",
          sourceId: "run-42",
          runId: "run-42",
          stageId: "eigen-1",
          outputId: "modes",
          datasetRevision: "rev-88",
          sourceSha256: "f00ba4",
          label: "Topological Modes",
        },
      ],
      metrics: [
        {
          metricId: "doublet-split",
          label: "Gyroscopic Splitting",
          value: 480e6,
          unit: "Hz",
          sourceInstanceId: "inst-modes-1",
          datasetRevision: "rev-88",
          qualification: "verified",
        },
      ],
      plots: [
        {
          plotId: "multiplet-plot",
          sectionId: "spectrum_multiplets",
          label: "f(n_r, m) Multiplets",
          provenanceKind: "data_render",
          sourceInstanceId: "inst-modes-1",
          outputRevision: "rev-88",
        },
      ],
      ...baseExecution,
    });

    expect(bundle.validation.valid).toBe(true);
    expect(bundle.request).not.toBeNull();
    expect(bundle.request?.include_sections).toHaveLength(7);
    expect(bundle.request?.theme).toBe("presentation_dark");
    expect(bundle.request).toMatchObject({
      result_id: "measured-modes", expected_result_cache_key: "cache-key-4", expected_dataset_revision: "rev-88",
    });
    expect(bundle.manifest.pythonScript).toContain("from fullmag.analysis.textures.report_job import export_texture_report");
    expect(bundle.manifest.pythonScript).toContain("cache-key-4");
    expect(bundle.manifest.aspectRatio).toBe("16:9");
    expect(bundle.manifest.pythonScript).toContain("rev-88");
    expect(bundle.manifest.pythonScript).toContain("fem_gpu");
  });

  it("requires measured result IDs and rejects conflicting revisions or a run alone", () => {
    const first = {
      instanceId: "first", moduleId: "analysis.core-tracking" as const, label: "Tracks", sourceId: "film",
      resultId: "result-1", resultCacheKey: "key-a", outputId: "tracks", datasetRevision: "rev-a",
    };
    const second = { ...first, instanceId: "second", resultId: "result-2", resultCacheKey: "key-b" };
    const args = { draft: DEFAULT_REPORT_EXPORT_PARAMS, metrics: [], plots: [], ...baseExecution };
    const compared = prepareReportExportBundle({ ...args, inputBindings: [first, second] });
    expect(compared.request).toMatchObject({ result_id: "result-1", comparison_result_ids: ["result-2"] });
    expect(compared.request).not.toHaveProperty("compare_run_ids");
    const needsCapture = { ...args, draft: { ...args.draft, attachUiCaptures: true }, inputBindings: [first] };
    expect(prepareReportExportBundle(needsCapture).request).toBeNull();
    const captured = prepareReportExportBundle({
      ...needsCapture,
      uiCaptureAttachments: [{ label: "Track", slot_id: "tracks", png_base64: "image", sha256: "a".repeat(64) }],
    });
    expect(captured.manifest.pythonScript).toContain("a".repeat(64));
    expect(captured.request?.ui_capture_attachments).toHaveLength(1);
    for (const inputBindings of [
      [{ ...first, resultId: undefined }],
      [first, { ...first, instanceId: "other", datasetRevision: "stale" }],
      [first, { ...first, instanceId: "other", resultCacheKey: "unexpected" }],
    ]) {
      const bad = prepareReportExportBundle({ ...args, inputBindings, runId: "film" });
      expect(bad.request).toBeNull();
      expect(bad.validation.valid).toBe(false);
    }
  });

  it("blocks PPTX request generation when an input is synthetic or filename attempts path traversal", () => {
    const bundle = prepareReportExportBundle({
      draft: {
        ...DEFAULT_REPORT_EXPORT_PARAMS,
        outputFilename: "../../bad.pptx",
      },
      inputBindings: [
        {
          instanceId: "inst-syn",
          moduleId: "analysis.core-tracking",
          sourceId: "syn-1",
          outputId: "tracks",
          datasetRevision: "rev-1",
          isSynthetic: true,
          label: "Synthetic Preview",
        },
      ],
      metrics: [],
      plots: [],
      ...baseExecution,
    });

    expect(bundle.validation.valid).toBe(false);
    expect(bundle.request).toBeNull();
    expect(bundle.validation.errors.length).toBeGreaterThanOrEqual(2);
  });
});
