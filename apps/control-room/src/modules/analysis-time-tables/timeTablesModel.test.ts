import { describe, expect, it } from "vitest";

import { AnalysisContextStore, DerivedDatasetRegistry } from "@/kernel/analysis";
import type { TableRowsResource } from "@/kernel/api/apiTypes";
import type { ResolvedChartThemePalette } from "@/shared/charts/ScientificEChart";

import {
  augmentTableWithMagnetizationNorm,
  buildSpatialGridPayloadFromFrame,
  buildTableFromTrajectoryInspect,
  buildTimeTablesChartOption,
  computeTableSeriesStats,
  createSyntheticDemoTimeTable,
  createSyntheticDemoTrajectoryFrame,
  DEFAULT_TIME_TABLES_SETTINGS,
  discoverSpatialQuantities,
  exportPlottedTableCsv,
  extractXYTrace,
  formatAxisTick,
  getTimeTablesViewStore,
  publishSpatialFrameToContext,
  resolvePresetColumns,
} from "./timeTablesModel";

const TEST_PALETTE: ResolvedChartThemePalette = {
  theme: "dark",
  fontFamily: "Inter, sans-serif",
  monoFontFamily: "monospace",
  symbolFontFamily: "serif",
  fontSize: 12,
  background: "rgb(13 13 22)",
  panelBackground: "rgb(22 22 34)",
  fieldBackground: "rgb(17 17 27 / 0.55)",
  tooltipBackground: "rgb(30 30 46 / 0.84)",
  borderControl: "rgb(115 119 143)",
  borderSubtle: "rgb(205 214 244 / 0.12)",
  textPrimary: "rgb(205 214 244)",
  textSecondary: "rgb(186 194 222)",
  textMuted: "rgb(166 173 200)",
  accent: "rgb(137 180 250)",
  accentText: "rgb(137 180 250)",
  success: "rgb(166 227 161)",
  warning: "rgb(249 226 175)",
  danger: "rgb(243 139 168)",
  info: "rgb(137 220 235)",
  live: "rgb(148 226 213)",
  axisX: "rgb(243 139 168)",
  axisY: "rgb(166 227 161)",
  axisZ: "rgb(137 180 250)",
  series: [
    "rgb(137 180 250)",
    "rgb(148 226 213)",
    "rgb(166 227 161)",
    "rgb(250 179 135)",
  ],
};

describe("timeTablesModel", () => {
  it("augments tables containing mx, my, mz with virtual |m| norm column", () => {
    const raw: TableRowsResource = {
      table_id: "default",
      revision: 2,
      schema_revision: 1,
      cursor_start: 1,
      cursor_end: 2,
      total_rows: 2,
      returned_rows: 2,
      columns: [
        {
          column_id: "t",
          quantity_id: "t",
          label: "t",
          unit: "s",
          dimension: "time",
          component: null,
          reduction: null,
          value_type: "float",
          scope: "global",
          object_id: null,
          expression_id: null,
          weighting: null,
        },
        {
          column_id: "mx",
          quantity_id: "mx",
          label: "mx",
          unit: "1",
          dimension: "normalized_magnetization",
          component: "x",
          reduction: "average",
          value_type: "float",
          scope: "global",
          object_id: null,
          expression_id: null,
          weighting: null,
        },
        {
          column_id: "my",
          quantity_id: "my",
          label: "my",
          unit: "1",
          dimension: "normalized_magnetization",
          component: "y",
          reduction: "average",
          value_type: "float",
          scope: "global",
          object_id: null,
          expression_id: null,
          weighting: null,
        },
        {
          column_id: "mz",
          quantity_id: "mz",
          label: "mz",
          unit: "1",
          dimension: "normalized_magnetization",
          component: "z",
          reduction: "average",
          value_type: "float",
          scope: "global",
          object_id: null,
          expression_id: null,
          weighting: null,
        },
      ],
      rows: [
        [0, 0.6, 0.8, 0],
        [1e-11, 0, 0, -1],
      ],
      decimation: null,
      resync_required: false,
    };

    const augmented = augmentTableWithMagnetizationNorm(raw, {
      sourceId: "saved-run:/runs/llg",
      sourceLabel: "llg",
      origin: "disk-table",
    });

    expect(augmented.columns.map((c) => c.column_id)).toEqual([
      "t",
      "mx",
      "my",
      "mz",
      "m_norm",
    ]);
    expect(augmented.rows[0]?.[4]).toBeCloseTo(1.0, 6);
    expect(augmented.rows[1]?.[4]).toBeCloseTo(1.0, 6);
  });

  it("computes baseline delta, central-difference derivative, stats, and CSV export accurately", () => {
    const { table } = createSyntheticDemoTimeTable();
    const rawTrace = extractXYTrace(table, "t", "mz");
    expect(rawTrace.length).toBe(64);

    const deltaTrace = extractXYTrace(table, "t", "mz", { baselineSubtract: true });
    expect(deltaTrace[0]?.[1]).toBeCloseTo(0, 12);

    const derivTrace = extractXYTrace(table, "t", "mx", { showDerivative: true });
    expect(derivTrace.length).toBe(64);
    expect(Math.abs(derivTrace[1]?.[1] ?? 0)).toBeGreaterThan(1e8);

    const stats = computeTableSeriesStats([table], "t", ["mx", "m_norm"]);
    expect(stats).toHaveLength(2);
    expect(stats[1]?.columnId).toBe("m_norm");
    expect(stats[1]?.min).toBeCloseTo(1.0, 5);
    expect(stats[1]?.max).toBeCloseTo(1.0, 5);

    const csv = exportPlottedTableCsv(table, "t", ["mx", "my"]);
    const lines = csv.split("\n");
    expect(lines[0]).toBe("t (s),mx,my");
    expect(lines.length).toBe(65);
    expect(formatAxisTick(-1.2e-18)).toBe("-1.2e-18");
    expect(formatAxisTick(0.6)).toBe("0.6");
  });

  it("builds dual-unit Twin-Y and split-pane ECharts options with synchronized frame cursor", () => {
    const { table } = createSyntheticDemoTimeTable();
    const palette = TEST_PALETTE;

    const twinOpt = buildTimeTablesChartOption({
      primaryTable: table,
      overlays: [],
      settings: {
        ...DEFAULT_TIME_TABLES_SETTINGS,
        xColumnId: "t",
        yColumnIds: ["mx", "e_total"],
        axisLayout: "dual-unit",
      },
      palette,
      activeFrameTimeS: 200e-12,
    });
    expect(Array.isArray(twinOpt.yAxis)).toBe(true);
    expect((twinOpt.yAxis as unknown[]).length).toBe(2);
    const seriesList = twinOpt.series as Array<{ markLine?: { data?: unknown[] } }>;
    expect(seriesList[0]?.markLine?.data).toHaveLength(1);

    const splitOpt = buildTimeTablesChartOption({
      primaryTable: table,
      overlays: [],
      settings: {
        ...DEFAULT_TIME_TABLES_SETTINGS,
        xColumnId: "t",
        yColumnIds: ["mx", "e_total"],
        axisLayout: "split-panes",
      },
      palette,
    });
    expect(Array.isArray(splitOpt.grid)).toBe(true);
    expect((splitOpt.grid as unknown[]).length).toBe(2);
  });

  it("resolves presets and synthesizes tables from trajectory inspect responses", () => {
    const tbl = buildTableFromTrajectoryInspect(
      {
        format: "zarr_v2",
        path: "/runs/spinwave.zarr",
        selected_array: "m_t",
        arrays: [],
        dt_s: 2e-12,
        uniform_sampling: true,
        nyquist_hz: 250e9,
        k_max_rad_per_m: 1e8,
        cell_size_m: [4e-9, 4e-9, 5e-9],
        time_s_preview: [0, 2e-12, 4e-12],
        mean_m_preview: [
          [1, 0.9, 0.8],
          [0, 0.3, 0.5],
          [0, 0.1, 0.2],
        ],
      },
      "standalone-file:/runs/spinwave.zarr",
      "spinwave.zarr",
    );
    expect(tbl.rows).toHaveLength(3);
    expect(resolvePresetColumns(tbl, "m_t").yColumnIds).toEqual(["mx", "my", "mz"]);
    expect(resolvePresetColumns(tbl, "m_norm").yColumnIds).toEqual(["m_norm"]);
  });

  it("publishes trajectory frames to DerivedDatasetRegistry and isolates view stores per tab", () => {
    const storeA = new AnalysisContextStore();
    const storeB = new AnalysisContextStore();
    const viewA = getTimeTablesViewStore(storeA);
    const viewB = getTimeTablesViewStore(storeB);
    expect(viewA).not.toBe(viewB);
    viewA.patch({ activeFrameIndex: 17 });
    expect(viewB.get().activeFrameIndex).toBe(0);

    const frame = createSyntheticDemoTrajectoryFrame(5, 64);
    const payload = buildSpatialGridPayloadFromFrame(frame);
    expect(payload.kind).toBe("fdm-grid");
    expect(payload.nx).toBe(24);
    expect(payload.vector.reZ.length).toBe(24 * 24);

    const registry = new DerivedDatasetRegistry();
    const ref = publishSpatialFrameToContext({
      frame,
      sourceId: "demo:llg-precession",
      component: "z",
      plane: "xy",
      showArrows: true,
      store: storeA,
      registry,
    });
    expect(ref.representation).toBe("phasor");
    expect(ref.component).toBe("z");
    expect(registry.getPayload(ref.payloadLeaseId!)).toBeDefined();
    expect(storeA.getSnapshot().activeResultFieldRef?.id).toBe(ref.id);
    expect(storeB.getSnapshot().activeResultFieldRef).toBeNull();
  });

  it("discovers multi-quantity spatial fields (m, b_ext, e_dens) and synthesizes 3 demo quantities", () => {
    const discovered = discoverSpatialQuantities(
      {
        format: "zarr_v2",
        path: "/tmp/run/fields.zarr",
        selected_array: "m_t",
        arrays: [
          { name: "time_s", shape: [10], chunks: [10], dtype: "<f8", size_bytes: 80 },
          { name: "mean_m", shape: [10, 3], chunks: [10, 3], dtype: "<f8", size_bytes: 240 },
          { name: "b_ext", shape: [10, 16, 16, 1, 3], chunks: [1, 16, 16, 1, 3], dtype: "<f4", size_bytes: 30720 },
          { name: "e_dens", shape: [10, 16, 16, 1, 1], chunks: [1, 16, 16, 1, 1], dtype: "<f4", size_bytes: 10240 },
          { name: "m_t", shape: [10, 16, 16, 1, 3], chunks: [1, 16, 16, 1, 3], dtype: "<f4", size_bytes: 30720 },
        ],
        dt_s: 1e-11,
        uniform_sampling: true,
        nyquist_hz: 50e9,
        k_max_rad_per_m: 1e8,
        cell_size_m: [5e-9, 5e-9, 5e-9],
        time_s_preview: [],
        mean_m_preview: [[], [], []],
      },
      [],
    );

    expect(discovered.map((q) => ({ id: q.id, unit: q.unit, vector: q.vector }))).toEqual([
      { id: "m", unit: "1", vector: true },
      { id: "b_ext", unit: "T", vector: true },
      { id: "e_dens", unit: "J/m³", vector: false },
    ]);

    const demo = createSyntheticDemoTimeTable();
    expect(demo.spatialQuantities.map((q) => q.id)).toEqual(["m", "b_ext", "e_dens"]);
    const edensFrame = createSyntheticDemoTrajectoryFrame(3, 64, "e_dens");
    expect(edensFrame.selected_array).toBe("e_dens");
    expect(edensFrame.mean_m[0]).toBe(0);
    expect(edensFrame.mean_m[2]).toBeGreaterThan(0);
  });
});
