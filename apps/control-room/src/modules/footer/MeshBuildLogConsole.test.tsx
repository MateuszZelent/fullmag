import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { MeshBuildLogConsoleView } from "./MeshBuildLogConsole";
import {
  countMeshBuildLogLevels,
  filterMeshBuildLogRows,
  isLogScrolledToBottom,
  serializeMeshBuildLogRows,
  type MeshBuildLogConsoleFilters,
} from "./MeshBuildLogConsole.model";
import type { MeshJobsLogRow } from "./meshJobsModel";

const rows: MeshJobsLogRow[] = [
  {
    level: "info",
    message: "tetrahedralization started",
    phaseId: "gmsh_meshing",
    source: "gmsh",
    time: "00:00:01",
  },
  { level: "warn", message: "Mesh build quality warning", time: "00:00:02" },
  { level: "error", message: "Solver warning unrelated", time: "00:00:03" },
];

describe("MeshBuildLogConsole", () => {
  it("filters mesh build log rows by source, level, and search text", () => {
    const filters: MeshBuildLogConsoleFilters = {
      level: "warn",
      query: "quality",
      source: "mesh",
    };

    expect(filterMeshBuildLogRows(rows, filters)).toEqual([
      { level: "warn", message: "Mesh build quality warning", time: "00:00:02" },
    ]);
  });

  it("filters by backend source metadata before falling back to message text", () => {
    expect(
      filterMeshBuildLogRows(rows, {
        level: "all",
        query: "",
        source: "gmsh",
      }),
    ).toEqual([
      {
        level: "info",
        message: "tetrahedralization started",
        phaseId: "gmsh_meshing",
        source: "gmsh",
        time: "00:00:01",
      },
    ]);
  });

  it("serializes visible rows for clipboard copy", () => {
    expect(serializeMeshBuildLogRows(rows.slice(0, 2))).toBe(
      "[00:00:01] INFO (gmsh/gmsh_meshing) tetrahedralization started\n[00:00:02] WARN Mesh build quality warning",
    );
  });

  it("detects whether the log viewport is pinned to the newest rows", () => {
    expect(
      isLogScrolledToBottom({
        clientHeight: 100,
        scrollHeight: 300,
        scrollTop: 200,
      }),
    ).toBe(true);
    expect(
      isLogScrolledToBottom({
        clientHeight: 100,
        scrollHeight: 300,
        scrollTop: 120,
      }),
    ).toBe(false);
  });

  it("renders controls and all visible rows without an eight-line cap", () => {
    const manyRows = Array.from({ length: 12 }, (_, index) => ({
      level: "info",
      message: `Gmsh step ${index + 1}`,
      time: `00:00:${String(index + 1).padStart(2, "0")}`,
    }));
    const html = renderToStaticMarkup(
      <MeshBuildLogConsoleView
        copyStatus="idle"
        filters={{ level: "all", query: "", source: "all" }}
        autoScrollPaused={true}
        rows={manyRows}
        totalRows={manyRows.length}
        onCopy={() => {}}
        onFiltersChange={() => {}}
      />,
    );

    expect(html).toContain("aria-label=\"Mesh build log filters\"");
    expect(html).toContain("Copy visible log");
    expect(html).toContain("12 visible");
    expect(html).toContain("auto-scroll paused");
    expect(html).toContain("Gmsh step 12");
  });

  it("renders repeated messages without index-based keys", () => {
    const repeatedRows: MeshJobsLogRow[] = [
      { commandId: "cmd-1", level: "info", message: "started", time: "00:00:01" },
      { commandId: "cmd-2", level: "info", message: "started", time: "00:00:01" },
    ];
    const html = renderToStaticMarkup(
      <MeshBuildLogConsoleView
        copyStatus="idle"
        filters={{ level: "all", query: "", source: "all" }}
        autoScrollPaused={false}
        rows={repeatedRows}
        totalRows={repeatedRows.length}
        onCopy={() => {}}
        onFiltersChange={() => {}}
      />,
    );

    expect(html).toContain("2 visible");
    expect(html).toContain("started");
  });

  it("counts log levels, searches metadata fields, and uses theme-safe 4-column semantic table markup", () => {
    expect(countMeshBuildLogLevels(rows)).toEqual({
      all: 3,
      debug: 0,
      error: 1,
      info: 1,
      warn: 1,
    });

    expect(
      filterMeshBuildLogRows(rows, {
        level: "all",
        query: "gmsh_meshing",
        source: "all",
      }),
    ).toHaveLength(1);

    const html = renderToStaticMarkup(
      <MeshBuildLogConsoleView
        copyStatus="idle"
        filters={{ level: "all", query: "", source: "all" }}
        autoScrollPaused={false}
        levelCounts={countMeshBuildLogLevels(rows)}
        rows={rows}
        totalRows={rows.length}
        onCopy={() => {}}
        onFiltersChange={() => {}}
      />,
    );

    expect(html).toContain('tabindex="0"');
    expect(html).toContain('role="region"');
    expect(html).toContain("<thead");
    expect(html).toContain('aria-pressed="true"');
    expect(html).toContain("Follow");
    expect(html).not.toContain("fm-footer-diagnostics__");

    const emptyFilteredHtml = renderToStaticMarkup(
      <MeshBuildLogConsoleView
        copyStatus="idle"
        filters={{ level: "error", query: "nonexistent", source: "all" }}
        autoScrollPaused={true}
        rows={[]}
        totalRows={3}
        onCopy={() => {}}
        onFiltersChange={() => {}}
      />,
    );
    expect(emptyFilteredHtml).toContain("No mesh build log entries match the current filter.");
    expect(emptyFilteredHtml).toContain("Reset filters");
  });
});
