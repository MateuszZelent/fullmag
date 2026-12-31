import { describe, expect, it } from "vitest";

import { buildMeshSnapshotRows } from "./meshBuildSnapshots";

describe("mesh build snapshots", () => {
  it("creates clean formatted summary rows with em-dash fallbacks instead of raw unknown", () => {
    const rows = buildMeshSnapshotRows({
      current: {
        manifest: {
          element_count: 10399,
          mesh_name: "old",
          node_count: 2085,
          source_scene_revision: 7,
        },
        quality: { quality: { gamma_min: 0.2, sicn_p5: 0.45 } },
      },
      next: {
        build: {
          published_resources: { mesh_revision: 12 },
          source_scene_revision: 8,
        },
        manifest: {
          element_count: 14000,
          mesh_name: "new",
          node_count: 2800,
          revision: 12,
          source_scene_revision: 8,
        },
        quality: { quality: { gamma_min: 0.3000123, sicn_p5: 0.55 } },
      },
    });

    expect(rows).toEqual([
      {
        currentValue: "old",
        group: "identity",
        id: "mesh_name",
        label: "Mesh",
        nextValue: "new",
      },
      {
        currentValue: "7",
        group: "provenance",
        id: "source_scene_revision",
        label: "Scene revision",
        nextValue: "8",
      },
      {
        currentValue: "2,085",
        group: "topology",
        id: "node_count",
        label: "Nodes",
        nextValue: "2,800",
      },
      {
        currentValue: "10,399",
        group: "topology",
        id: "element_count",
        label: "Elements",
        nextValue: "14,000",
      },
      {
        currentValue: "0.45",
        group: "quality",
        id: "sicn_p5",
        label: "SICN p05",
        nextValue: "0.55",
      },
      {
        currentValue: "0.2",
        group: "quality",
        id: "gamma_min",
        label: "Gamma min",
        nextValue: "0.3",
      },
      {
        currentValue: "—",
        group: "publish",
        id: "mesh_revision",
        label: "Published mesh revision",
        nextValue: "12",
      },
    ]);
    expect(
      rows.every(
        (r) =>
          !r.currentValue.toLowerCase().includes("unknown") &&
          !r.nextValue.toLowerCase().includes("unknown"),
      ),
    ).toBe(true);
  });

  it("resolves topology_counts and nested last_success mesh_revision fallbacks", () => {
    const rows = buildMeshSnapshotRows({
      current: {
        build: { last_success: { published_resources: { mesh_revision: 9 } } },
        manifest: { topology_counts: { element_count: 500, node_count: 150 } },
        quality: { sicn: { p05: 0.41234 }, gamma: { min: 0.19 } },
      },
      next: {
        manifest: {
          revision: 10,
          topology_counts: { element_count: 620, node_count: 190 },
        },
      },
    });

    const byId = Object.fromEntries(rows.map((r) => [r.id, r]));
    expect(byId.element_count).toMatchObject({
      currentValue: "500",
      nextValue: "620",
    });
    expect(byId.sicn_p5?.currentValue).toBe("0.4123");
    expect(byId.mesh_revision).toMatchObject({
      currentValue: "9",
      nextValue: "10",
    });
  });
});
