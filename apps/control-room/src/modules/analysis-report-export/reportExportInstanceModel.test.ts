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
    expect(bundle.manifest.aspectRatio).toBe("16:9");
    expect(bundle.manifest.pythonScript).toContain("rev-88");
    expect(bundle.manifest.pythonScript).toContain("fem_gpu");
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
