import { describe, expect, it } from "vitest";

import { diffMeshPolicies } from "./meshPolicyDiff";

describe("mesh policy diff", () => {
  it("normalizes equivalent numeric strings before comparing values", () => {
    const rows = diffMeshPolicies({
      current: { airbox_hmax: "1e-8" },
      draft: { airbox_hmax: "0.00000001" },
      realized: { airbox_hmax: "10e-9" },
      scope: "airbox",
    });

    expect(rows).toEqual([
      {
        currentValue: "1e-8",
        draftValue: "0.00000001",
        impact: "resolution",
        label: "airbox_hmax",
        path: "airbox_hmax",
        realizedValue: "10e-9",
        scope: "airbox",
        state: "unchanged",
      },
    ]);
  });

  it("classifies changed, added, removed, and realized-drift rows with domain impacts", () => {
    const rows = diffMeshPolicies({
      current: {
        algorithm_3d: 1,
        airbox_hmax: 2e-8,
        removed_knob: true,
      },
      draft: {
        added_knob: "Netgen",
        algorithm_3d: 1,
        airbox_hmax: 1e-8,
      },
      impacts: {
        added_knob: "backend",
        airbox_hmax: "resolution",
        removed_knob: "quality",
      },
      realized: {
        algorithm_3d: 2,
        airbox_hmax: 1e-8,
      },
      scope: "airbox",
    });

    expect(rows.map((row) => [row.path, row.state, row.impact])).toEqual([
      ["added_knob", "added", "backend"],
      ["airbox_hmax", "changed", "resolution"],
      ["algorithm_3d", "realized-drift", "optimizer"],
      ["removed_knob", "removed", "quality"],
    ]);
  });

  it("filters out internal plumbing keys and ignores empty-value null/unset transitions", () => {
    const rows = diffMeshPolicies({
      current: {
        build_requested: false,
        config_synchronized: true,
        hmax: null,
        present: false,
        resolved_hmax: 22e-9,
        schema_version: 1,
        source: "none",
      },
      draft: {
        build_requested: true,
        calibrate_for: "micromagnetics_relaxation",
        config_synchronized: false,
        hmax: "",
        mesh_strategy: "free_tetrahedral",
        order: 2,
        padding: [1e-7, 1e-7, 1e-7],
        present: true,
        resolved_hmax: 22e-9,
        schema_version: 2,
        source: "authored",
      },
      scope: "object",
      scopeLabel: "mini_buckyball_csg",
    });

    const changed = rows.filter((row) => row.state !== "unchanged");
    expect(changed.map((row) => [row.path, row.impact, row.scopeLabel])).toEqual([
      ["calibrate_for", "optimizer", "mini_buckyball_csg"],
      ["mesh_strategy", "topology", "mini_buckyball_csg"],
      ["order", "order", "mini_buckyball_csg"],
      ["padding", "airbox", "mini_buckyball_csg"],
    ]);
    // Must NEVER emit "unknown" impact or leak plumbing keys
    expect(rows.some((row) => row.path.includes("build_requested"))).toBe(false);
    expect(rows.some((row) => row.path.includes("resolved_"))).toBe(false);
    expect(rows.every((row) => (row.impact as string) !== "unknown")).toBe(true);
  });

  it("treats empty arrays as unset and ignores backend per_geometry identity keys (MO-7b)", () => {
    const rows = diffMeshPolicies({
      current: {
        geometry: "bottom_fm",
        geometry_name: "bottom_fm",
        mesh_strategy: "free_tetrahedral",
        object_id: "bottom-fm-1",
        object_name: "bottom_fm",
        size_fields: [],
      },
      draft: {
        mesh_strategy: "swept_hex",
      },
      scope: "object",
      scopeLabel: "bottom_fm",
    });

    const changed = rows.filter((row) => row.state !== "unchanged");
    expect(changed.map((row) => [row.path, row.currentValue, row.draftValue])).toEqual([
      ["mesh_strategy", "free_tetrahedral", "swept_hex"],
    ]);
  });
});
