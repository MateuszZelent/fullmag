import { describe, expect, it } from "vitest";
import { populationComparisonKey, readPopulationWindow } from "./textureSweepDiagnostics";

const measured = {
  available:true, method:"population_centroid_linear_fit", steady_state_verified:false,
  start_s:0, end_s:2e-12, sample_count:3, time_grid_sha256:"a".repeat(64),
  object_counts:[{object_id:"magnet", texture_class:"skyrmion", count:2}],
  velocity_m_s:[2, 0], speed_m_s:2,
};

describe("population sweep evidence", () => {
  it("requires a measured window and never promotes it to steady state", () => {
    expect(readPopulationWindow(measured)?.speedMS).toBe(2);
    expect(readPopulationWindow({...measured, steady_state_verified:true})).toBeNull();
    expect(readPopulationWindow({...measured, available:false})).toBeNull();
    expect(readPopulationWindow({...measured, time_grid_sha256:""})).toBeNull();
    expect(readPopulationWindow({...measured, speed_m_s:NaN})).toBeNull();
  });
  it("compares only equal population scope, clock and support", () => {
    const window = readPopulationWindow(measured);
    const key = populationComparisonKey(window, {plane:"xy"});
    expect(key).not.toBeNull();
    expect(populationComparisonKey(readPopulationWindow({...measured, speed_m_s:4}), {plane:"xy"})).toBe(key);
    expect(populationComparisonKey(readPopulationWindow({...measured, time_grid_sha256:"b".repeat(64)}),
      {plane:"xy"})).not.toBe(key);
    expect(populationComparisonKey(readPopulationWindow({...measured,
      object_counts:[{object_id:"other", texture_class:"skyrmion", count:2}]}), {plane:"xy"})).not.toBe(key);
    expect(populationComparisonKey(window, {plane:"xz"})).not.toBe(key);
    expect(populationComparisonKey(window, null)).toBeNull();
  });
});
