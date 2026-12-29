import { readFileSync, readdirSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it, vi } from "vitest";

import {
  analysisContextStore,
  createAnalysisContextStore,
  type AnalysisDatasetDescriptor,
  type AnalysisSource,
} from "@/kernel/analysis";
import { analyzeSessionTabs } from "@/kernel/layout/analyzeSessionTabs";
import type { CommandContext } from "@/kernel/commands/commandTypes";
import type {
  HysteresisBranchesResource,
  HysteresisMetricsResource,
  HysteresisMinorLoopsResource,
  HysteresisPointSchema,
  HysteresisPointsResource,
} from "@/kernel/api/apiTypes";
import type { ResolvedChartThemePalette } from "@/shared/charts/ScientificEChart";
import type { TableRowsLike } from "@/shared/domain/analysis/scalarTableChart";
import type { RunScopedHysteresisRequest } from "@/shared/domain/analysis/trajectoryPostprocessingApi";

import {
  buildArchivedScalarTraceOption,
  buildArchivedScalarTracesFromHysteresis,
  buildCompareMetricsDeltas,
  buildHysteresisLoopChartOption,
  buildHysteresisResultFieldRef,
  computeExtendedHysteresisPhysics,
  computeLoopMetricsSummary,
  convertFieldFromMt,
  DEFAULT_HYSTERESIS_VIEW_SETTINGS,
  discoverHysteresisStagesFromDatasets,
  exportHysteresisPointsCsv,
  extractMajorLoopPoints,
  formatFieldWithUnit,
  generateHysteresisPythonScript,
  getActiveHysteresisViewStore,
  getHysteresisViewStoreForTab,
  HysteresisViewStore,
  loadSessionlessHysteresisStage,
  MU0_MT_PER_KA_M,
  resetHysteresisTabStoresForTests,
  resolveHysteresisTargetFromSource,
  resolvePreferredStageIdForSource,
  selectHysteresisPointIntoContext,
  type HysteresisStageData,
} from "./hysteresisAnalysisModel";
import { hysteresisAnalysisPlugin } from "./hysteresisAnalysisPlugin";

const MODULE_DIR = path.dirname(fileURLToPath(import.meta.url));

function collectFilesRecursive(dir: string): string[] {
  const out: string[] = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      out.push(...collectFilesRecursive(full));
    } else if (/\.(ts|tsx)$/.test(entry.name) && !entry.name.includes(".test.")) {
      out.push(full);
    }
  }
  return out;
}

const SAMPLE_POINTS: HysteresisPointSchema[] = [
  {
    point_id: 0,
    field_value_mT: 100,
    m_parallel: 0.99,
    m_oop: 0.02,
    m_ip: 0.99,
    m_avg: [0.99, 0.01, 0.02],
    branch_id: "descending",
    snapshot_id: "snap-000",
    status: "converged",
  },
  {
    point_id: 1,
    field_value_mT: 0,
    m_parallel: 0.85,
    m_oop: 0.01,
    m_ip: 0.85,
    m_avg: [0.85, 0.02, 0.01],
    branch_id: "descending",
    snapshot_id: "snap-001",
    status: "converged",
  },
  {
    point_id: 2,
    field_value_mT: -25,
    m_parallel: -0.15,
    m_oop: -0.02,
    m_ip: 0.15,
    m_avg: [-0.15, 0.03, -0.02],
    branch_id: "descending",
    snapshot_id: "snap-002",
    status: "converged",
  },
  {
    point_id: 3,
    field_value_mT: -100,
    m_parallel: -0.99,
    m_oop: -0.02,
    m_ip: 0.99,
    m_avg: [-0.99, -0.01, -0.02],
    branch_id: "descending",
    snapshot_id: "snap-003",
    is_reversal_field: true,
    status: "converged",
  },
  {
    point_id: 4,
    field_value_mT: 0,
    m_parallel: -0.84,
    m_oop: -0.01,
    m_ip: 0.84,
    m_avg: [-0.84, -0.02, -0.01],
    branch_id: "ascending",
    snapshot_id: "snap-004",
    status: "converged",
  },
  {
    point_id: 5,
    field_value_mT: 26,
    m_parallel: 0.2,
    m_oop: 0.02,
    m_ip: 0.2,
    m_avg: [0.2, -0.02, 0.02],
    branch_id: "ascending",
    snapshot_id: "snap-005",
    status: "converged",
  },
];

const TEST_PALETTE: ResolvedChartThemePalette = {
  theme: "dark",
  fontFamily: "Inter, sans-serif",
  monoFontFamily: "JetBrains Mono, monospace",
  symbolFontFamily: "STIX Two Text, serif",
  fontSize: 12,
  background: "var(--fm-bg-app)",
  panelBackground: "var(--fm-bg-panel)",
  fieldBackground: "var(--fm-field-bg)",
  tooltipBackground: "var(--fm-glass-strong)",
  borderControl: "var(--fm-border-control)",
  borderSubtle: "var(--fm-border-subtle)",
  textPrimary: "var(--fm-text-primary)",
  textSecondary: "var(--fm-text-secondary)",
  textMuted: "var(--fm-text-muted)",
  accent: "var(--fm-accent)",
  accentText: "var(--fm-accent-text)",
  success: "var(--fm-success)",
  warning: "var(--fm-warning)",
  danger: "var(--fm-danger)",
  info: "var(--fm-info)",
  live: "var(--fm-live)",
  axisX: "var(--fm-axis-x)",
  axisY: "var(--fm-axis-y)",
  axisZ: "var(--fm-axis-z)",
  series: [
    "var(--fm-chart-blue)",
    "var(--fm-chart-teal)",
    "var(--fm-chart-green)",
    "var(--fm-chart-peach)",
    "var(--fm-chart-mauve)",
    "var(--fm-chart-red)",
    "var(--fm-chart-yellow)",
    "var(--fm-chart-sky)",
  ],
};

describe("analysis-hysteresis sessionless model & #82 fix", () => {
  it("binds directly to analysisContextStore.activeSource regardless of SelectionRef type (fixing #82)", () => {
    const savedRun: AnalysisSource = {
      kind: "saved-run",
      id: "saved-run:fem-hyst-1",
      runId: "fem-hyst-1",
      folderPath: "/data/runs/fem-hyst-1",
      label: "FEM Permalloy Hysteresis",
      discretization: "fem",
    };

    // Even with zero kernel selection or analysis-result selection, target resolves directly from activeSource + focus
    const target = resolveHysteresisTargetFromSource(savedRun, { stageId: "hyst-stage-2" });
    expect(target).not.toBeNull();
    expect(target?.runId).toBe("fem-hyst-1");
    expect(target?.stageId).toBe("hyst-stage-2");
    expect(target?.folderPath).toBe("/data/runs/fem-hyst-1");
    expect(target?.discretization).toBe("fem");

    // Standalone trajectory file returns null cleanly (routes user to Postprocess)
    const standalone: AnalysisSource = {
      kind: "standalone-file",
      id: "standalone-file:/data/m.zarr",
      path: "/data/m.zarr",
      format: "zarr_v2",
      label: "m.zarr",
    };
    expect(resolveHysteresisTargetFromSource(standalone)).toBeNull();

    // Discovers hysteresis stages from catalog descriptors
    const descriptors: AnalysisDatasetDescriptor[] = [
      {
        datasetId: "ds-h1",
        sourceId: savedRun.id,
        kind: "hysteresis_loop",
        label: "Easy Axis Loop",
        stageId: "stage-hyst-easy",
        revision: "1",
        isDerived: false,
      },
      {
        datasetId: "ds-fmr",
        sourceId: savedRun.id,
        kind: "fmr_spectrum",
        label: "FMR",
        stageId: "stage-fmr",
        revision: "1",
        isDerived: false,
      },
    ];
    expect(discoverHysteresisStagesFromDatasets(descriptors)).toEqual([
      { stageId: "stage-hyst-easy", label: "Easy Axis Loop" },
    ]);
  });

  it("loads hysteresis points, metrics, branches, and minor-loops sessionlessly via fetchRunScopedHysteresis and tolerates partial files (Decision 1B)", async () => {
    const calls: RunScopedHysteresisRequest[] = [];
    const mockFetcher = vi.fn(async <T,>(req: RunScopedHysteresisRequest): Promise<T> => {
      calls.push(req);
      if (req.endpoint === "points") {
        const res: HysteresisPointsResource = {
          points: SAMPLE_POINTS,
          revision: 7,
          stage_id: req.stageId,
          stage_index: 0,
        };
        return res as unknown as T;
      }
      if (req.endpoint === "metrics") {
        const res: HysteresisMetricsResource = {
          metrics: {
            H_c_plus: 21.4,
            H_c_minus: -21.2,
            M_r_plus: 0.85,
            M_r_minus: -0.84,
            saturation_preparation_field_mT: 100,
            loop_area: 142.3,
            saturation_status: "saturated",
          },
          revision: 7,
          stage_id: req.stageId,
          stage_index: 0,
        };
        return res as unknown as T;
      }
      if (req.endpoint === "branches") {
        const res: HysteresisBranchesResource = {
          branches: [
            {
              branch_id: "descending",
              branch_index: 0,
              branch_role: "return",
              direction: -1,
              start_field_mT: 100,
              end_field_mT: -100,
              start_point_id: 0,
              end_point_id: 3,
              point_count: 4,
              points: SAMPLE_POINTS.slice(0, 4),
            },
            {
              branch_id: "ascending",
              branch_index: 1,
              branch_role: "forward",
              direction: 1,
              start_field_mT: -100,
              end_field_mT: 26,
              start_point_id: 3,
              end_point_id: 5,
              point_count: 3,
              points: SAMPLE_POINTS.slice(3),
            },
          ],
          revision: 7,
          stage_id: req.stageId,
          stage_index: 0,
        };
        return res as unknown as T;
      }
      // Simulate partial run without minor-loops artifact (404)
      throw new Error("minor-loops artifact absent");
    });

    const loaded = await loadSessionlessHysteresisStage(
      {
        runId: "fem-hyst-1",
        stageId: "hysteresis",
        folderPath: "/data/runs/fem-hyst-1",
        discretization: "fem",
        sourceId: "saved-run:fem-hyst-1",
        sourceLabel: "FEM Run",
      },
      { fetchHysteresis: mockFetcher },
    );

    expect(calls.map((c) => c.endpoint)).toEqual([
      "points",
      "metrics",
      "branches",
      "minor-loops",
      "supervisor-log",
    ]);
    expect(loaded.points.length).toBe(6);
    expect(loaded.branches.length).toBe(2);
    expect(loaded.minorLoops.length).toBe(0);
    expect(loaded.metrics?.H_c_plus).toBe(21.4);
  });

  it("loads clicked field point H_i snapshot into analysisContextStore.activeResultFieldRef without leaving Analyze", () => {
    const store = createAnalysisContextStore({
      activeModuleId: "analysis.hysteresis",
      viewSurface: "charts",
      splitMode: "solo",
    });
    const viewStore = new HysteresisViewStore();
    const source: AnalysisSource = {
      kind: "saved-run",
      id: "saved-run:hyst-42",
      runId: "hyst-42",
      folderPath: "/data/hyst-42",
      label: "Run 42",
      discretization: "fem",
    };
    store.setActiveSource(source);

    const clickedPoint = SAMPLE_POINTS[2]!;
    const ref = selectHysteresisPointIntoContext({
      point: clickedPoint,
      source,
      stageId: "stage-0",
      settings: viewStore.get(),
      revision: 7,
      store,
      viewStore,
    });

    expect(ref).not.toBeNull();
    expect(ref!.sourceKind).toBe("hysteresis-step");
    expect(ref!.pointId).toBe(2);
    expect(ref!.snapshotId).toBe("snap-002");
    expect(ref!.folderPath).toBe("/data/hyst-42");
    expect(ref!.fieldValueT).toBeCloseTo(-0.025, 6);
    expect(ref!.label).toContain("\u221225.00\u2009mT");

    // Must remain inside Analyze (activeModuleId unchanged, activeResultFieldRef & focus updated)
    expect(store.get().activeModuleId).toBe("analysis.hysteresis");
    expect(store.get().activeResultFieldRef?.id).toBe(ref!.id);
    expect(store.get().focus?.pointIndex).toBe(2);
    expect(viewStore.get().activePointId).toBe(2);

    // Direct builder check with kA/m unit
    const refKam = buildHysteresisResultFieldRef({
      point: clickedPoint,
      source,
      stageId: "stage-0",
      settings: { ...DEFAULT_HYSTERESIS_VIEW_SETTINGS, fieldUnit: "kA/m" },
    });
    expect(refKam.label).toContain("kA/m");

    // P0-02 regression: a hysteresis point WITHOUT snapshot_id MUST NOT emit a snapshot-less
    // field ref (which would fall back to `fields/m/latest.json` and mislabel the final state).
    const noSnapshotPoint = { ...clickedPoint, point_id: 99, snapshot_id: null };
    const missingRef = selectHysteresisPointIntoContext({
      point: noSnapshotPoint,
      source,
      stageId: "stage-0",
      settings: viewStore.get(),
      revision: 7,
      store,
      viewStore,
    });
    expect(missingRef).toBeNull();
    expect(store.get().activeResultFieldRef).toBeNull();
    expect(store.get().analyticOnlyNotice).toBe(true);
    expect(store.get().analyticOnlyNoticeMessage).toContain("pt #99");
  });

  it("converts mT <-> kA/m accurately, formats metrics with Unicode minus, builds loop options with compare overlays, and renders non-live archived E(t)/<m(t)> traces", () => {
    expect(convertFieldFromMt(MU0_MT_PER_KA_M, "kA/m")).toBeCloseTo(1, 8);
    expect(formatFieldWithUnit(-25, "mT", 2)).toBe("\u221225.00\u2009mT");

    const metricsSummary = computeLoopMetricsSummary(null, SAMPLE_POINTS, "mT");
    expect(metricsSummary.length).toBe(5);
    expect(metricsSummary[0]?.estimated).toBe(true);
    expect(metricsSummary[4]?.formattedValue).toBe("100.0\u2009mT");

    const stageData: HysteresisStageData = {
      runId: "run-1",
      stageId: "hysteresis",
      revision: 3,
      points: SAMPLE_POINTS,
      branches: [
        {
          branch_id: "descending",
          branch_index: 0,
          branch_role: "return",
          direction: -1,
          start_field_mT: 100,
          end_field_mT: -100,
          start_point_id: 0,
          end_point_id: 3,
          point_count: 4,
          points: SAMPLE_POINTS.slice(0, 4),
        },
        {
          branch_id: "ascending",
          branch_index: 1,
          branch_role: "forward",
          direction: 1,
          start_field_mT: -100,
          end_field_mT: 26,
          start_point_id: 3,
          end_point_id: 5,
          point_count: 3,
          points: SAMPLE_POINTS.slice(3),
        },
      ],
      minorLoops: [] as HysteresisMinorLoopsResource["minor_loops"],
      metrics: {
        H_c_plus: 21.4,
        H_c_minus: -21.2,
        M_r_plus: 0.85,
        M_r_minus: -0.84,
        saturation_preparation_field_mT: 100,
        loop_area: 142.3,
        saturation_status: "saturated",
      },
      warnings: [],
    };

    const compareSource: AnalysisSource = {
      kind: "saved-run",
      id: "saved-run:ref-2",
      runId: "ref-2",
      label: "Ref Run 2",
      discretization: "fdm",
    };

    const loopOption = buildHysteresisLoopChartOption({
      stageData,
      settings: DEFAULT_HYSTERESIS_VIEW_SETTINGS,
      palette: TEST_PALETTE,
      overlays: [
        {
          source: compareSource,
          label: "Ref Run 2",
          stageId: "hysteresis",
          points: SAMPLE_POINTS,
          metrics: { ...stageData.metrics!, H_c_plus: 26.4, M_r_plus: 0.9 },
        },
      ],
    });
    expect(loopOption.animation).toBe(false);
    expect(JSON.stringify(loopOption)).not.toMatch(/shadowBlur|shadowColor/);
    const xAxis = loopOption.xAxis as { splitLine?: { show?: boolean } };
    expect(xAxis.splitLine?.show).toBe(false);
    const seriesList = (loopOption.series ?? []) as Array<{ id?: string }>;
    expect(seriesList.some((s) => s.id === "compare:saved-run:ref-2")).toBe(true);

    // Compare deltas
    const deltas = buildCompareMetricsDeltas(
      stageData.metrics,
      stageData.points,
      [
        {
          source: compareSource,
          label: "Ref Run 2",
          stageId: "hysteresis",
          points: SAMPLE_POINTS,
          metrics: { ...stageData.metrics!, H_c_plus: 26.4, M_r_plus: 0.9 },
        },
      ],
      [],
      "mT",
    );
    expect(deltas.length).toBe(1);
    expect(deltas[0]?.hcDeltaDisplay).toBe("+5.00\u2009mT");
    expect(deltas[0]?.mrDeltaDisplay).toBe("+0.050");

    // Non-live archived scalar traces: magnetization + archived energy table
    const energyTable: TableRowsLike = {
      columns: [
        { column_id: "time", label: "Time", unit: "ns" },
        { column_id: "e_total", label: "E_tot", unit: "J" },
        { column_id: "e_ex", label: "E_ex", unit: "J" },
        { column_id: "mx", label: "⟨mx⟩", unit: "M/Ms" },
      ],
      rows: [
        [0, -1.2e-18, 0.3e-18, 0.99],
        [1, -1.5e-18, 0.25e-18, 0.85],
        [2, -1.8e-18, 0.2e-18, -0.15],
      ],
    };
    const archived = buildArchivedScalarTracesFromHysteresis(
      SAMPLE_POINTS,
      "FEM Run",
      energyTable,
    );
    expect(archived.energySeries.length).toBe(2);
    expect(archived.magnetizationSeries.length).toBe(1);

    const energyOption = buildArchivedScalarTraceOption(archived, "energies", TEST_PALETTE);
    expect(energyOption.animation).toBe(false);
    expect(((energyOption.series ?? []) as unknown[]).length).toBe(2);

    // CSV & Python exports
    const csv = exportHysteresisPointsCsv(SAMPLE_POINTS, "kA/m");
    expect(csv).toContain("H_kA_per_m");
    expect(csv.split("\n").length).toBe(SAMPLE_POINTS.length + 1);

    const py = generateHysteresisPythonScript(
      {
        runId: "fem-hyst-1",
        stageId: "hysteresis",
        folderPath: "/data/runs/fem-hyst-1",
        discretization: "fem",
        sourceId: "saved-run:fem-hyst-1",
        sourceLabel: "FEM Run",
      },
      "kA/m",
      "full",
    );
    expect(py).toContain("/data/runs/fem-hyst-1");
    expect(py).toContain("kA/m");
  });

  it("isolates hysteresis view state per Analyze tab and prevents stage selection bleed across tabs", async () => {
    analyzeSessionTabs.resetForTests();
    resetHysteresisTabStoresForTests();
    analysisContextStore.reset();
    try {
      const sourceA: AnalysisSource = {
        kind: "saved-run",
        id: "saved-run:run-a",
        runId: "run-a",
        label: "Run A",
      };
      const sourceB: AnalysisSource = {
        kind: "saved-run",
        id: "saved-run:run-b",
        runId: "run-b",
        label: "Run B",
      };

      const tabA = analyzeSessionTabs.openNew({
        initialAnalysisState: {
          activeModuleId: "analysis.hysteresis",
          activeSource: sourceA,
          focus: { stageId: "sweep-A" },
        },
      });
      const storeA = getActiveHysteresisViewStore();
      expect(storeA).toBe(getHysteresisViewStoreForTab(tabA.id));
      storeA.patch({ stageId: "sweep-A", stageSourceId: sourceA.id });

      const toggleCmd = hysteresisAnalysisPlugin.commands.find(
        (cmd) => cmd.id === "analysis.hysteresis.toggle-field-unit",
      );
      expect(toggleCmd).toBeDefined();
      await toggleCmd!.run({ source: "test" } as CommandContext);
      expect(storeA.get().fieldUnit).toBe("kA/m");

      const tabB = analyzeSessionTabs.openNew({
        initialAnalysisState: {
          activeModuleId: "analysis.hysteresis",
          activeSource: sourceB,
          focus: { stageId: "sweep-B" },
        },
      });
      const storeB = getActiveHysteresisViewStore();
      expect(storeB).not.toBe(storeA);
      expect(storeB.get().stageId).toBeNull();
      expect(storeB.get().fieldUnit).toBe("mT");

      const preferredForB = resolvePreferredStageIdForSource(storeB.get(), sourceB);
      const targetB = resolveHysteresisTargetFromSource(
        sourceB,
        analysisContextStore.get().focus,
        preferredForB,
      );
      expect(targetB?.stageId).toBe("sweep-B");

      // Switching back to tab A preserves sweep-A and kA/m without affecting tab B.
      analyzeSessionTabs.activate(tabA.id);
      expect(getActiveHysteresisViewStore()).toBe(storeA);
      expect(storeA.get().stageId).toBe("sweep-A");
      expect(storeA.get().fieldUnit).toBe("kA/m");

      // Even within the same store, switching to another source ignores stale stageId from sourceA.
      expect(resolvePreferredStageIdForSource(storeA.get(), sourceB)).toBeNull();

      // Closing tab B prunes its store instance.
      analyzeSessionTabs.close(tabB.id);
      expect(getHysteresisViewStoreForTab(tabB.id)).not.toBe(storeB);
    } finally {
      analyzeSessionTabs.resetForTests();
      resetHysteresisTabStoresForTests();
      analysisContextStore.reset();
    }
  });

  it("switches to charts surface when invoking open-field-state-2d from Analyze 2D or 3D solo views", async () => {
    analysisContextStore.reset();
    try {
      const open2dCmd = hysteresisAnalysisPlugin.commands.find(
        (cmd) => cmd.id === "analysis.hysteresis.open-field-state-2d",
      );
      expect(open2dCmd).toBeDefined();

      analysisContextStore.setViewSurface("analyze-3d");
      analysisContextStore.setSplitMode("solo");
      await open2dCmd!.run({ source: "test" } as CommandContext);
      expect(analysisContextStore.get().viewSurface).toBe("charts");
      expect(analysisContextStore.get().splitMode).toBe("split-2d");

      analysisContextStore.setViewSurface("analyze-2d");
      analysisContextStore.setSplitMode("solo");
      await open2dCmd!.run({ source: "test" } as CommandContext);
      expect(analysisContextStore.get().viewSurface).toBe("charts");
      expect(analysisContextStore.get().splitMode).toBe("split-2d");
    } finally {
      analysisContextStore.reset();
    }
  });

  it("separates virgin curves, finds true 99% saturation field, computes extended physics, and never plots frequency-domain bundles onto M(H)", () => {
    const loopWithVirginAndOversweep: HysteresisPointSchema[] = [
      // Virgin branch starting at H=0, M=0 (must NOT corrupt major loop M_r or H_c!)
      { point_id: 0, field_value_mT: 0, m_parallel: 0, m_oop: 0, m_ip: 0, m_avg: [0, 0, 0], branch_id: "virgin", status: "converged" },
      { point_id: 1, field_value_mT: 60, m_parallel: 0.7, m_oop: 0, m_ip: 0.7, m_avg: [0.7, 0, 0], branch_id: "virgin", status: "converged" },
      // Major descending branch over-swept to 500 mT but already saturated at 120 mT
      { point_id: 2, field_value_mT: 500, m_parallel: 1.0, m_oop: 0, m_ip: 1.0, m_avg: [1, 0, 0], branch_id: "descending", status: "converged" },
      { point_id: 3, field_value_mT: 120, m_parallel: 0.995, m_oop: 0, m_ip: 0.995, m_avg: [0.995, 0, 0], branch_id: "descending", status: "converged" },
      { point_id: 4, field_value_mT: 0, m_parallel: 0.8, m_oop: 0, m_ip: 0.8, m_avg: [0.8, 0, 0], branch_id: "descending", status: "converged" },
      { point_id: 5, field_value_mT: -30, m_parallel: -0.2, m_oop: 0, m_ip: 0.2, m_avg: [-0.2, 0, 0], branch_id: "descending", status: "converged" },
      { point_id: 6, field_value_mT: -500, m_parallel: -1.0, m_oop: 0, m_ip: 1.0, m_avg: [-1, 0, 0], branch_id: "descending", status: "converged" },
      // Major ascending branch (exchange-biased: switches at +16 mT instead of +24 mT)
      { point_id: 7, field_value_mT: 0, m_parallel: -0.8, m_oop: 0, m_ip: 0.8, m_avg: [-0.8, 0, 0], branch_id: "ascending", status: "converged" },
      { point_id: 8, field_value_mT: 20, m_parallel: 0.2, m_oop: 0, m_ip: 0.2, m_avg: [0.2, 0, 0], branch_id: "ascending", status: "converged" },
      { point_id: 9, field_value_mT: 500, m_parallel: 1.0, m_oop: 0, m_ip: 1.0, m_avg: [1, 0, 0], branch_id: "ascending", status: "converged" },
    ];

    const summary = computeLoopMetricsSummary(null, loopWithVirginAndOversweep, "mT");
    // True 99% saturation field is 120 mT (NOT max sweep endpoint 500 mT!)
    expect(summary[4]?.formattedValue).toBe("120.0\u2009mT");
    // Major remanence is +0.800 (NOT corrupted to 0.000 by virgin branch!)
    expect(summary[2]?.formattedValue).toBe("0.800");

    const ext = computeExtendedHysteresisPhysics(null, loopWithVirginAndOversweep);
    expect(ext.squareness).toBeCloseTo(0.8, 3);
    // H_c- = -24 mT, H_c+ = +16 mT => H_eb = -4 mT, H_c = 20 mT
    expect(ext.exchangeBiasMt).toBeCloseTo(-4.0, 2);
    expect(ext.intrinsicCoercivityMt).toBeCloseTo(20.0, 2);
    expect(ext.loopAreaMt).toBeGreaterThan(0);
    expect(ext.maxDiffSusceptibilityPerT).toBeGreaterThan(10);

    // Passing a frequency-domain folder_overlay_bundle must NOT plot GHz/PSD traces onto M(H)
    const option = buildHysteresisLoopChartOption({
      stageData: {
        runId: "r1",
        stageId: "hyst",
        revision: 1,
        points: loopWithVirginAndOversweep,
        branches: [],
        minorLoops: [],
        metrics: null,
        warnings: [],
      },
      settings: DEFAULT_HYSTERESIS_VIEW_SETTINGS,
      palette: TEST_PALETTE,
      overlayBundle: {
        kind: "folder_overlay_bundle",
        sweepParamName: "H",
        sweepParamUnit: "mT",
        series: [
          {
            label: "FMR 10 GHz",
            memberPath: "/a.zarr",
            cacheKey: "k1",
            paramValue: 100,
            frequenciesHz: [10e9, 12e9],
            psd: [0.5, 1.0],
            chiReal: [0, 0],
            chiImag: [0.5, 1.0],
          },
        ],
      },
    });
    const seriesIds = ((option.series ?? []) as Array<{ id?: string }>).map((s) => s.id ?? "");
    expect(seriesIds.some((id) => id.startsWith("bundle:"))).toBe(false);
  });

  it("rejects open/unsaturated paths for H_sat, S, and loopArea, handles strongly shifted exchange bias and untagged virgin+major loops, and checks revision coherence", async () => {
    // 1. Open unsaturated ramp: [-80, -40, 0, +80] mT with m = [-0.5, -0.4, -0.3, -0.1]
    const openUnsaturated: HysteresisPointSchema[] = [
      { point_id: 0, field_value_mT: -80, m_parallel: -0.5, m_oop: 0, m_ip: 0.5, m_avg: [-0.5, 0, 0], status: "converged" },
      { point_id: 1, field_value_mT: -40, m_parallel: -0.4, m_oop: 0, m_ip: 0.4, m_avg: [-0.4, 0, 0], status: "converged" },
      { point_id: 2, field_value_mT: 0, m_parallel: -0.3, m_oop: 0, m_ip: 0.3, m_avg: [-0.3, 0, 0], status: "converged" },
      { point_id: 3, field_value_mT: 80, m_parallel: -0.1, m_oop: 0, m_ip: 0.1, m_avg: [-0.1, 0, 0], status: "converged" },
    ];
    const openExt = computeExtendedHysteresisPhysics(null, openUnsaturated);
    expect(openExt.squareness).toBeNull();
    expect(openExt.loopAreaMt).toBeNull();
    expect(openExt.isClosedLoop).toBe(false);
    expect(openExt.energyLossJPerM3).toBeNull();

    // saturation_preparation_field_mT alone must NOT fabricate physical H_sat on an unsaturated curve
    const openCards = computeLoopMetricsSummary(
      { saturation_preparation_field_mT: 500, saturation_status: "not_evaluated" } as unknown as NonNullable<HysteresisStageData["metrics"]>,
      openUnsaturated,
      "mT",
    );
    expect(openCards.find((c) => c.id === "hsat")?.formattedValue).toBe("—");

    // 2. Strongly exchange-biased closed loop where BOTH coercive fields are positive (+25 mT descending, +55 mT ascending)
    const shiftedBiasLoop: HysteresisPointSchema[] = [
      { point_id: 0, field_value_mT: 150, m_parallel: 1.0, m_oop: 0, m_ip: 1.0, m_avg: [1, 0, 0], status: "converged" },
      { point_id: 1, field_value_mT: 100, m_parallel: 0.995, m_oop: 0, m_ip: 0.995, m_avg: [0.995, 0, 0], status: "converged" },
      { point_id: 2, field_value_mT: 40, m_parallel: 0.6, m_oop: 0, m_ip: 0.6, m_avg: [0.6, 0, 0], status: "converged" },
      { point_id: 3, field_value_mT: 10, m_parallel: -0.6, m_oop: 0, m_ip: 0.6, m_avg: [-0.6, 0, 0], status: "converged" }, // crosses 0 at +25 mT (descending)
      { point_id: 4, field_value_mT: -100, m_parallel: -1.0, m_oop: 0, m_ip: 1.0, m_avg: [-1, 0, 0], status: "converged" },
      { point_id: 5, field_value_mT: 40, m_parallel: -0.6, m_oop: 0, m_ip: 0.6, m_avg: [-0.6, 0, 0], status: "converged" },
      { point_id: 6, field_value_mT: 70, m_parallel: 0.6, m_oop: 0, m_ip: 0.6, m_avg: [0.6, 0, 0], status: "converged" }, // crosses 0 at +55 mT (ascending)
      { point_id: 7, field_value_mT: 150, m_parallel: 1.0, m_oop: 0, m_ip: 1.0, m_avg: [1, 0, 0], status: "converged" },
    ];
    const shiftedExt = computeExtendedHysteresisPhysics(null, shiftedBiasLoop, { msApm: 800e3 });
    expect(shiftedExt.isClosedLoop).toBe(true);
    expect(shiftedExt.intrinsicCoercivityMt).toBeCloseTo(15.0, 4);
    expect(shiftedExt.exchangeBiasMt).toBeCloseTo(40.0, 4);
    expect(shiftedExt.loopAreaMt).toBeGreaterThan(0);
    expect(shiftedExt.energyLossJPerM3).toBeCloseTo(shiftedExt.loopAreaMt! * 1e-3 * 800e3, 2);

    // 3. Untagged 3-segment virgin-then-major loop (both ascending legs tagged "ascending" without "virgin")
    const untaggedVirginMajor: HysteresisPointSchema[] = [
      { point_id: 0, field_value_mT: 0, m_parallel: 0.0, m_oop: 0, m_ip: 0, m_avg: [0, 0, 0], branch_id: "ascending", status: "converged" },
      { point_id: 1, field_value_mT: 50, m_parallel: 0.6, m_oop: 0, m_ip: 0.6, m_avg: [0.6, 0, 0], branch_id: "ascending", status: "converged" },
      { point_id: 2, field_value_mT: 100, m_parallel: 1.0, m_oop: 0, m_ip: 1.0, m_avg: [1, 0, 0], branch_id: "descending", status: "converged" },
      { point_id: 3, field_value_mT: 0, m_parallel: 0.8, m_oop: 0, m_ip: 0.8, m_avg: [0.8, 0, 0], branch_id: "descending", status: "converged" },
      { point_id: 4, field_value_mT: -20, m_parallel: -0.2, m_oop: 0, m_ip: 0.2, m_avg: [-0.2, 0, 0], branch_id: "descending", status: "converged" },
      { point_id: 5, field_value_mT: -100, m_parallel: -1.0, m_oop: 0, m_ip: 1.0, m_avg: [-1, 0, 0], branch_id: "descending", status: "converged" },
      { point_id: 6, field_value_mT: 0, m_parallel: -0.8, m_oop: 0, m_ip: 0.8, m_avg: [-0.8, 0, 0], branch_id: "ascending", status: "converged" },
      { point_id: 7, field_value_mT: 20, m_parallel: 0.2, m_oop: 0, m_ip: 0.2, m_avg: [0.2, 0, 0], branch_id: "ascending", status: "converged" },
      { point_id: 8, field_value_mT: 100, m_parallel: 1.0, m_oop: 0, m_ip: 1.0, m_avg: [1, 0, 0], branch_id: "ascending", status: "converged" },
    ];
    const majorOnly = extractMajorLoopPoints(untaggedVirginMajor);
    expect(majorOnly[0]?.point_id).toBe(2);
    expect(majorOnly.length).toBe(7);
    const virginExt = computeExtendedHysteresisPhysics(null, untaggedVirginMajor);
    expect(virginExt.isClosedLoop).toBe(true);
    expect(virginExt.squareness).toBeCloseTo(0.8, 4);

    // 4. Revision coherence check across the 4 independent hysteresis fetches
    const staleFetcher = vi.fn(async <T,>(req: RunScopedHysteresisRequest): Promise<T> => {
      if (req.endpoint === "points") {
        return { points: SAMPLE_POINTS, revision: 10, stage_id: req.stageId, stage_index: 0 } as unknown as T;
      }
      if (req.endpoint === "metrics") {
        // Stale revision 9! Must be discarded instead of combined with rev-10 points!
        return {
          metrics: { H_c_plus: 999, loop_area: 999 },
          revision: 9,
          stage_id: req.stageId,
          stage_index: 0,
        } as unknown as T;
      }
      if (req.endpoint === "branches") {
        return { branches: [], revision: 10, stage_id: req.stageId, stage_index: 0 } as unknown as T;
      }
      return { minor_loops: [{ loop_id: "m1", points: [] }], revision: 8, stage_id: req.stageId, stage_index: 0 } as unknown as T;
    });
    const coherent = await loadSessionlessHysteresisStage(
      {
        runId: "r-rev",
        stageId: "hyst",
        discretization: "fdm",
        sourceId: "saved-run:r-rev",
        sourceLabel: "Rev Test",
      },
      { fetchHysteresis: staleFetcher },
    );
    expect(coherent.revision).toBe(10);
    expect(coherent.revisionConsistent).toBe(false);
    expect(coherent.metrics).toBeNull();
    expect(coherent.minorLoops).toEqual([]);
    expect(coherent.warnings.some((w) => w.includes("revision 9"))).toBe(true);
  });

  it("enforces strict modularity, zero live-chart Follow/Pause leaks, and zero visual/API hygiene violations", () => {
    const sourceFiles = collectFilesRecursive(MODULE_DIR);
    expect(sourceFiles.length).toBeGreaterThanOrEqual(6);

    for (const filePath of sourceFiles) {
      const content = readFileSync(filePath, "utf8");
      // Strict Modularity: zero imports from sibling analysis-* or analysis-plots
      expect(content).not.toMatch(/@\/modules\/analysis-(?!hysteresis)/);
      expect(content).not.toMatch(/@\/modules\/results-navigator/);
      // Strict non-live separation: NO Follow/Pause live chart controls or live table tail
      expect(content).not.toMatch(/Follow\s*\/\s*Pause|returnToLive|live-table-tail/);
      // Visual & API Hygiene
      expect(content).not.toMatch(/shadowBlur|shadowColor/);
      expect(content).not.toMatch(/data-state="active"|data-state='active'/);
      expect(content).not.toMatch(/#[0-9a-fA-F]{3,8}\b/);
      expect(content).not.toMatch(/\brgb\s*\(/);
      expect(content).not.toMatch(/\bfetch\s*\(/);
      expect(content).not.toMatch(/Math\.(min|max)\s*\(\s*\.\.\./);
      expect(content).not.toMatch(/"\/v2\//);
    }
  });
});
