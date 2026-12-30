import { describe, expect, it } from "vitest";

import {
  ANALYZE_MODULE_REGISTRY,
  ANALYZE_STARTER_TEMPLATES,
  createAnalyzeWorkspaceStore,
  projectSolverResults,
  type AnalysisDatasetDescriptor,
  type AnalysisSource,
} from "@/kernel/analysis";

import {
  buildAnalyzeAvailabilityContext,
  buildAnalyzeCatalogGroups,
  filterCatalogAnalyticalModels,
  filterCatalogTemplates,
  resolveStageFftDraft,
} from "./analyzeCatalogModel";

describe("analyzeCatalogModel (Stage 1C)", () => {
  it("groups catalog modules by category, filters by name/quantity/method, and surfaces explicit unavailability reasons", () => {
    const definitions = ANALYZE_MODULE_REGISTRY.listDefinitions();

    // Without any source, Analytical Study is available while Space-Time FFT explains missing source
    const emptyGroups = buildAnalyzeCatalogGroups(
      definitions,
      {
        activeSource: null,
        capabilities: null,
        datasets: null,
      },
      "",
    );
    const allItems = emptyGroups.flatMap((g) => g.items);
    // Stage 4 cutover: retired monolithic analysis.postprocess & legacy bridges are absent from catalog.
    expect(allItems.some((i) => i.definition.id === "analysis.postprocess")).toBe(false);
    expect(allItems.some((i) => i.definition.isLegacyBridge)).toBe(false);
    const analytical = allItems.find((i) => i.definition.id === "analysis.analytical-study");
    const stfft = allItems.find((i) => i.definition.id === "analysis.space-time-fft");
    expect(analytical?.availability.status).toBe("available");
    expect(stfft?.availability.status).toBe("unavailable");
    expect(stfft?.availability.reason).toBeTruthy();

    // Search by physical quantity (`f_of_kx_ky`) finds Spin Waves & Analytical Study
    const byQuantity = buildAnalyzeCatalogGroups(
      definitions,
      { activeSource: null, capabilities: null, datasets: null },
      "f_of_kx_ky",
    );
    const ids = byQuantity.flatMap((g) => g.items.map((i) => i.definition.id));
    expect(ids).toContain("analysis.space-time-fft");
    expect(ids).toContain("analysis.dispersion");
  });

  it("finds Eigensolve by ID and reports pending only for the matching preview source", () => {
    const study: AnalysisSource = {
      kind: "active-study",
      status: "running",
      id: "active-study:session",
      sessionId: "session",
      runId: "run",
      label: "Study",
      discretization: "fdm",
    };
    const archive: AnalysisSource = {
      kind: "saved-run",
      id: "saved-run:ringdown",
      runId: "ringdown",
      label: "Ringdown",
      discretization: "fdm",
    };
    const workspace = createAnalyzeWorkspaceStore();
    for (const source of [study, archive]) {
      workspace.registerSource(source, { select: false });
      workspace.setSourceInspection(source.id, {
        status: "ready",
        capabilities: null,
        datasets: [],
        isFemNodalTrajectory: false,
        spatialAxisCount: null,
        isPartial: false,
        isSynthetic: false,
        inspectedRevision: null,
        errorMessage: null,
      });
    }
    workspace.setSolverResults(
      projectSolverResults({
        study: {
          study_pipeline: {
            version: "study_pipeline.v3",
            nodes: [
              {
                id: "eig",
                node_kind: "primitive",
                stage_kind: "eigenmodes",
                enabled: true,
                payload: { calculation_mode: "fmr_modal" },
              },
            ],
          },
        },
        sources: workspace.get().sources,
        sourceInspections: workspace.get().sourceInspections,
        activeStudySourceId: study.id,
      }),
    );
    const availability = (source: AnalysisSource) =>
      buildAnalyzeCatalogGroups(
        ANALYZE_MODULE_REGISTRY.listDefinitions(),
        buildAnalyzeAvailabilityContext(workspace.get(), source, ANALYZE_MODULE_REGISTRY, true),
        "  EIGENSOLVE  ",
      )
        .flatMap((group) => group.items)
        .find((item) => item.definition.id === "analysis.eigensolve")?.availability;
    expect(availability(study)).toMatchObject({
      status: "unavailable",
      reason: expect.stringMatching(/awaiting solve/i),
    });
    expect(availability(archive)).toMatchObject({
      status: "unavailable",
      reason: expect.stringMatching(/requires an eigenmode study stage/i),
    });
    expect(workspace.get().instances).toHaveLength(0);
  });

  it("offers a stage FFT only for one verified, matching time series", () => {
    const source: AnalysisSource = {
      kind: "saved-run",
      id: "saved-run:mixed",
      runId: "mixed",
      label: "Mixed run",
    };
    const trajectory: AnalysisDatasetDescriptor = {
      datasetId: "trace-a",
      stageId: "llg-a",
      revision: "r1",
      sourceId: source.id,
      kind: "saved_scalar_trace",
      label: "Ringdown",
      isDerived: false,
    };
    const datasets: AnalysisDatasetDescriptor[] = [
      { ...trajectory, datasetId: "spectrum", stageId: "eigen", kind: "eigen_spectrum" },
      trajectory,
      { ...trajectory, datasetId: "trace-b", stageId: "llg-b" },
    ];
    const stages = projectSolverResults({
      sources: [source],
      sourceInspections: {
        [source.id]: {
          status: "ready",
          datasets,
          capabilities: null,
          isFemNodalTrajectory: false,
          spatialAxisCount: null,
          isPartial: false,
          isSynthetic: false,
          inspectedRevision: "r1",
          errorMessage: null,
        },
      },
    });
    const eigen = stages.find((stage) => stage.targetModuleId === "analysis.eigensolve")!;
    const llg = stages.find((stage) => stage.targetModuleId === "analysis.time-traces")!;
    const context = { activeSource: source, datasets, capabilities: null };
    expect(resolveStageFftDraft(eigen, context, ANALYZE_MODULE_REGISTRY)).toBeNull();
    expect(resolveStageFftDraft(llg, context, ANALYZE_MODULE_REGISTRY)?.inputBindings)
      .toMatchObject([
        { datasetId: "trace-a", stageId: "llg-a", datasetRevision: "r1" },
      ]);

    const authored = { ...llg, isArchiveBacked: false, stageId: "llg-b" };
    expect(resolveStageFftDraft(authored, context, ANALYZE_MODULE_REGISTRY)?.inputBindings)
      .toMatchObject([{ datasetId: "trace-b", stageId: "llg-b" }]);
    expect(resolveStageFftDraft(
      { ...authored, stageId: "missing" },
      context,
      ANALYZE_MODULE_REGISTRY,
    )).toBeNull();
    expect(resolveStageFftDraft(
      authored,
      { ...context, isInspecting: true },
      ANALYZE_MODULE_REGISTRY,
    )).toBeNull();
  });

  it("filters starter templates and analytical models cleanly", () => {
    const sw = filterCatalogTemplates(ANALYZE_STARTER_TEMPLATES, "skyrmion");
    expect(sw.map((t) => t.templateId)).toEqual(["template.skyrmion-dynamics"]);

    const models = filterCatalogAnalyticalModels(
      [
        {
          modelId: "kittel_fmr",
          modelVersion: "1.0.0",
          title: "Kittel FMR",
          category: "fmr",
          outputQuantities: ["f0_scalar", "f_of_H"],
          supportsEvaluate: true,
          supportsFit: true,
          supportsValidate: true,
          supportsParameterSweep: true,
        },
        {
          modelId: "kalinikos_slavin",
          modelVersion: "1.0.0",
          title: "Kalinikos–Slavin Dispersion",
          category: "spin-waves",
          outputQuantities: ["f_of_k", "f_of_kx_ky"],
          supportsEvaluate: true,
          supportsFit: true,
          supportsValidate: true,
          supportsParameterSweep: true,
        },
      ],
      "f_of_k",
    );
    expect(models.map((m) => m.modelId)).toEqual(["kalinikos_slavin"]);
  });
});
