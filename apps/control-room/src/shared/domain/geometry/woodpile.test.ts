import { describe, expect, it } from "vitest";

import {
  DEFAULT_WOODPILE, readWoodpileParams, validateWoodpile, withWoodpilePenetration,
  woodpileMetrics, woodpileShellPreset,
} from "./woodpile";
import { woodpilePenetrationSeries } from "../mesh/woodpileSeries";
import type { LocalMeshRule } from "../mesh/localRules";
import { computeSceneGeometryBoundsMeters } from "./sceneGeometryBounds";

describe("Woodpile geometry authoring", () => {
  it("requires rebind when only the hollow cores separate", () => {
    const rule: LocalMeshRule = {
      id: "c", name: "Contact", enabled: true, hmax: 5e-9, frame: "object", transition: 0,
      target: { kind: "layers", state: "overlap", inner_state: "overlap" },
    };
    const rows = woodpilePenetrationSeries(woodpileShellPreset(2), [70e-9, 60e-9, 50e-9], [rule]);
    expect(rows.map(r => r.inner_state)).toEqual(["overlap", "tangent", "gap"]);
    expect(rows.map(r => r.rule_hits.c)).toEqual([9, 0, 0]);
    expect(rows[2].rebind_rule_ids).toEqual(["c"]);
  });

  it("keeps the entire analytic crossing off the rounded end caps", () => {
    expect(validateWoodpile({ ...DEFAULT_WOODPILE, length: 242e-9 })).toMatch(/end caps/);
    expect(validateWoodpile({ ...DEFAULT_WOODPILE, length: 270e-9 })).toBeNull();
  });

  it("uses the same 3 × 3 control and signed penetration as the Python generator", () => {
    const p = readWoodpileParams({});
    expect(p).toEqual(DEFAULT_WOODPILE);
    const m = woodpileMetrics(p);
    expect(m.crossings).toBe(9);
    expect(m.state).toBe("overlap");
    expect(m.penetration * 1e9).toBeCloseTo(2);
    expect(m.area * 1e18).toBeCloseTo(684);
    const gap = withWoodpilePenetration(p, -2e-9);
    expect(gap.axis_spacing * 1e9).toBeCloseTo(22);
    expect(woodpileMetrics(gap)).toMatchObject({ state: "gap", area: 0 });
    const tangent = withWoodpilePenetration(p, 0);
    expect(woodpileMetrics(tangent).state).toBe("tangent");
    expect(validateWoodpile(tangent)).toMatch(/tangent/i);
  });

  it("counts nominal crossings separately from connected pairs and saved rule hits", () => {
    const rule: LocalMeshRule = {
      id: "r", name: "Rim", frame: "object", enabled: true, hmax: 2e-9, transition: 0,
      target: { kind: "layers", state: "overlap" }, exclude: ["L0:R0/L1:R1"],
      overrides: { "L0:R0/L1:R0": 1e-9 },
    };
    const depths = [-1, 0, 1, 2, -1, 2].map((nm) => nm * 1e-9);
    const rows = woodpilePenetrationSeries(DEFAULT_WOODPILE, depths, [rule]);
    expect(rows.map((r) => r.crossings)).toEqual([9, 9, 9, 9, 9, 9]);
    expect(rows.map((r) => r.overlaps)).toEqual([0, 0, 9, 9, 0, 9]);
    expect(rows.map((r) => r.rule_hits.r)).toEqual([0, 0, 8, 8, 0, 8]);
    expect(rows[1]).toMatchObject({ valid: false, state: "tangent", rebind_rule_ids: ["r"] });
    expect(rows[3].area_m2 / 1e-18).toBeCloseTo(684);
    expect(rows[3]).toEqual(rows[5]);
    expect(rule.target.state).toBe("overlap");
    const [missing] = woodpilePenetrationSeries(DEFAULT_WOODPILE, [2e-9], [
      { ...rule, target: { kind: "layers", layer: 3, state: "overlap" } },
    ]);
    expect(missing.missing_rule_ids).toEqual(["r"]);
    expect(missing.rebind_rule_ids).toEqual([]);
  });

  it.each([2, 4, 8])("builds a finite %i-layer reference reconstruction with a continuous shell", (layers) => {
    const p = woodpileShellPreset(layers);
    expect(validateWoodpile(p)).toBeNull();
    expect(p).toMatchObject({ radius: 125e-9, half_height: 350e-9, shell_thickness: 30e-9 });
    expect(woodpileMetrics(p).crossings).toBe((layers - 1) * 9);
    expect(woodpileMetrics(p).verticalPeriod * 1e6).toBeCloseTo(Math.SQRT2);
    const bounds = computeSceneGeometryBoundsMeters({ geometry_kind: "Woodpile", geometry_params: p });
    expect(bounds?.size).toEqual(woodpileMetrics(p).size);
  });

  it.each([
    { mode: "separate" }, { layers: 2.5 }, { layers: 0 }, { rods_per_layer: 5000 },
    { radius: 0 }, { axis_spacing: Number.NaN }, { length: 60e-9 }, { pitch: 60e-9 },
    { layers: 3, axis_spacing: 10e-9 }, { layers: 3, stagger: 90e-9 },
    { shell_thickness: 4e-9 }, { shell_thickness: 1e-9 },
  ])("rejects invalid configurations %j", (params) => {
    expect(validateWoodpile(readWoodpileParams(params))).toBeTruthy();
  });
});
