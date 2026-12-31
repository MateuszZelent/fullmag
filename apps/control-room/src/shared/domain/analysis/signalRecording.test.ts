import { describe, expect, it } from "vitest";

import type { AnalysisSource, SourceInspectionRecord } from "@/kernel/analysis";
import { buildFftSpectrumPipelineSpec, normalizeFftDraftParams } from "./fftSpectrumModel";
import { bindSignalDataset, inspectedRecording, resetRecordingParams, resolveSignalRecording } from "./signalRecording";
import type { TrajectoryInspectWithTarget } from "./targetScopeModel";

const path = "/data/run.zarr";
const array = "stages/stage_002_ringdown/fields/m";
const source: AnalysisSource = { kind: "saved-run", id: "s", label: "Run", runId: "r" };
const primary: TrajectoryInspectWithTarget = {
  format: "zarr_v3", path, selected_array: "m_t", arrays: [],
  axis_order: "t_x_y_z_c", grid_shape: [32, 1, 1], total_frames: 64,
  dt_s: 2e-12, uniform_sampling: true, nyquist_hz: 250e9, k_max_rad_per_m: 1e9,
  cell_size_m: [2e-9, 2e-9, 1e-9], time_s_preview: [], mean_m_preview: [[], [], []],
};
const alternate: TrajectoryInspectWithTarget = {
  ...primary, selected_array: array, grid_shape: [1, 32, 1], dt_s: 1e-12, nyquist_hz: 500e9,
};
const base: SourceInspectionRecord = {
  status: "ready", capabilities: null, datasets: [], spatialAxisCount: 2,
  isFemNodalTrajectory: false, isPartial: false, isSynthetic: false,
  inspectedRevision: "r1", errorMessage: null, trajectoryPath: path, trajectoryInspect: primary,
};

describe("recordings and per-analysis metadata", () => {
  it("uses the inspected array for both a spectrum and its mode", () => {
    for (const focusFrequencyHz of [null, 5e9]) {
      const spec = buildFftSpectrumPipelineSpec({
        sourcePath: path, draftParams: normalizeFftDraftParams({}),
        targetScope: { kind: "all_recorded_samples" }, inspectMeta: alternate, focusFrequencyHz,
      });
      expect(spec.array_name).toBe(array);
    }
  });

  it("never substitutes the primary grid while resolving another array", () => {
    const params = { arrayName: array };
    const pending = resolveSignalRecording(source, base, params);
    expect(pending.problem).toMatch(/inspect/i);
    expect(pending.inspection).toBeUndefined();
    expect(() => inspectedRecording(base, path, array, primary)).toThrow(/unavailable/);
    const updated = inspectedRecording(base, path, array, alternate);
    const current = resolveSignalRecording(source, updated, params);
    expect(current.problem).toBeNull();
    expect(current.inspection?.trajectoryInspect).toBe(alternate);
    expect(resolveSignalRecording(source, updated, {}).inspection?.trajectoryInspect).toBe(primary);
    expect(resolveSignalRecording(source, base, params).pending).toBe(true);
  });

  it("binds the correct stage, rejecting ambiguous, stale and missing inputs", () => {
    const datasets = [path, "/data/other.zarr"].map((file, i) => ({
      kind: "time_trajectory" as const, label: file, sourceId: "s", revision: "v1",
      isDerived: false, datasetId: "data", stageId: "stage-" + i, provenance: { path: file },
    }));
    const record = { ...base, datasets };
    expect(resolveSignalRecording(source, record, {}).problem).toMatch(/select/i);
    const binding = bindSignalDataset(source, datasets[1], []);
    const other = { ...alternate, path: datasets[1].provenance.path };
    const updated = inspectedRecording(record, other.path, null, other);
    const r = resolveSignalRecording(source, updated, {}, binding);
    expect(r.path).toBe(other.path);
    expect(r.inspection?.trajectoryInspect).toBe(other);
    expect(r.problem).toBeNull();
    for (const patch of [{ revision: "v2" }, { stageId: "gone" }, { datasetId: "other" }]) {
      const stale = { ...updated, datasets: [datasets[0], { ...datasets[1], ...patch }] };
      expect(resolveSignalRecording(source, stale, {}, binding).problem).toMatch(/unavailable/);
    }
  });

  it("clears file-specific crop and time settings without losing the chosen component", () => {
    expect(resetRecordingParams({
      arrayName: "old", trajectoryPath: "old.zarr", tStartS: 1, frameEnd: 3, axisAngleDeg: 0, component: "mx",
    }, null, true)).toEqual({ arrayName: null, component: "mx" });
  });
});
