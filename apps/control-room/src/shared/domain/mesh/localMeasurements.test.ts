import { describe, expect, it } from "vitest";
import {
  compareLocalHit, currentMeasurementLevel, localMeasurementHistory, localMeasurementReport,
} from "./localMeasurements";

const field = {
  owner_object_id: "bars", rule_name: "Rims", rule_id: "r1", hit_id: "L0:R0/L1:R0",
  kind: "LocalZone", status: "applied",
  resolved_target: { kind: "ball", radius: 5e-9, center: [0,0,0] },
    measurement: { status: "measured", metric: "tet4_longest_edge", basis: "centroid", count: 10,
    median_m: 2e-9, p95_m: 3e-9, min_mean_ratio: 0.4, weak_groups: [] },
  coverage: { expected: 9, found: 9, measured: 8, unmeasured: 1, applied: 9, excluded: 0, complete: false },
};
function previous(generation: string, fields: unknown[], status = "completed") {
  return { mesh_generation_id: generation, status, input_sha256: "hash-" + generation,
    mesh_provenance: { shared_domain_build_report: { size_fields_realized: fields } } };
}

describe("FEM local measurement comparison", () => {
  const current = currentMeasurementLevel("g2", "hash-g2", [field])!;
  it("does not compare pairs whose connected patches changed", () => {
    const pair = { ...field, pair_components: 2, pair_component_basis: "shared_triangles" };
    const before = currentMeasurementLevel("g1", "hash", [{ ...pair, pair_components: 1 }])!;
    expect(compareLocalHit(pair, before).p95DeltaM).toBeNull();
  });
  it("uses only other successful generations and matches stable IDs after a rename and reorder", () => {
    const old = { ...field, rule_name: "Old name", measurement: { ...field.measurement, p95_m: 6e-9 } };
    const levels = localMeasurementHistory([
      previous("g1", [{ ...old, owner_object_id: "tip" }, old]),
      previous("failed", [old], "failed"), previous("g2", [field]),
    ], current.generationId);
    expect(levels.map((l) => l.generationId)).toEqual(["g1"]);
    const comparison = compareLocalHit(current.fields[0], levels[0]);
    expect(comparison.previous?.rule_name).toBe("Old name");
    expect(comparison.p95DeltaM).toBeCloseTo(-3e-9, 15);
    const report = localMeasurementReport(current, levels[0]);
    expect(report.levels.map((l) => l.input_sha256)).toEqual(["hash-g1", "hash-g2"]);
    expect(report.levels[1].size_fields_realized[0].coverage?.complete).toBe(false);
  });

  it("does not compare missing, ambiguous, stale or excluded measurements", () => {
    expect(currentMeasurementLevel(null, null, [field])).toBeNull();
    expect(currentMeasurementLevel("g2", null, [{ kind: "Box" }])).toBeNull();
    for (const fields of [
      [field, field], [{ ...field, owner_object_id: "other" }],
      [{ ...field, measurement: { status: "excluded", count: 0 } }],
      [{ ...field, measurement: { ...field.measurement, metric: "unknown" } }],
      [{ ...field, measurement: null }],
      [{ ...field, resolved_target: { kind: "ball", radius: 9e-9, center: [0,0,0] } }],
      [{ ...field, measurement: { ...field.measurement, basis: "different" } }],
    ]) {
      const earlier = currentMeasurementLevel("g1", null, fields)!;
      expect(compareLocalHit(current.fields[0], earlier).p95DeltaM).toBeNull();
    }
  });
});
