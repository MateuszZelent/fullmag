import { describe, expect, it, vi } from "vitest";

import type { TrajectoryPostprocessResult } from "@/shared/domain/analysis/trajectoryPostprocessingApi";

import {
  DEFAULT_SWEEP_SHARED_PARAMS,
  deserializeSweepMapConfig,
  executeMultiSourceSweepMap,
  serializeSweepMapConfig,
  type SweepBatchRunner,
  type SweepMapInstanceConfig,
} from "./sweepMapModel";

function okSpectrum(peakHz: number, synthetic = false): TrajectoryPostprocessResult {
  return {
    cache_key: `k-${peakHz}`,
    cached: false,
    operation: "temporal_fft",
    frequencies_hz: [5e9, 10e9, 15e9],
    psd: [0.1, peakHz > 9e9 ? 1.0 : 0.4, 0.2],
    chi_real: [0, 0, 0],
    chi_imag: [0, 0, 0],
    peaks: [{ frequency_hz: peakHz, power: 1.0 }],
    k_axis_rad_per_m: [],
    k2_axis_rad_per_m: [],
    stft_times_s: [],
    python_script: "",
    ...(synthetic ? { synthetic_fallback: true } : {}),
  };
}

describe("analysis-sweep-map sweepMapModel", () => {
  it("handles duplicate parameter values, mixed compatible units, missing/gap item, and config round-trip", async () => {
    const config: SweepMapInstanceConfig = {
      sweepParameterName: "B_ext",
      sharedParams: {
        ...DEFAULT_SWEEP_SHARED_PARAMS,
        targetScope: { kind: "ferromagnet", objectId: "obj:free-layer" },
      },
      items: [
        {
          itemId: "item-50mT-a",
          sourceId: "src:run-1",
          path: "/data/H_50mT_a.zarr",
          label: "50 mT (A)",
          parameterValue: 50,
          parameterUnit: "mT",
        },
        {
          itemId: "item-50mT-b",
          sourceId: "src:run-2",
          path: "/data/H_50mT_b.zarr",
          label: "0.05 T (B)",
          parameterValue: 0.05,
          parameterUnit: "T",
          overrides: { window: "blackman_harris" },
        },
        {
          itemId: "item-100mT-missing",
          sourceId: "src:run-3",
          path: "",
          label: "100 mT (missing)",
          parameterValue: 100,
          parameterUnit: "mT",
        },
        {
          itemId: "item-150mT",
          sourceId: "src:run-4",
          path: "/data/H_150mT.zarr",
          label: "1500 Oe",
          parameterValue: 1500,
          parameterUnit: "Oe",
        },
      ],
    };

    // Round-trip persistence preserves per-item IDs, shared params, and individual overrides!
    const restoredConfig = deserializeSweepMapConfig(serializeSweepMapConfig(config));
    expect(restoredConfig.items.map((i) => i.itemId)).toEqual([
      "item-50mT-a",
      "item-50mT-b",
      "item-100mT-missing",
      "item-150mT",
    ]);
    expect(restoredConfig.items[1]?.overrides?.window).toBe("blackman_harris");
    expect(restoredConfig.sharedParams.targetScope).toEqual({
      kind: "ferromagnet",
      objectId: "obj:free-layer",
    });

    const runPipeline = vi.fn(async (spec) => okSpectrum(spec.path.includes("150") ? 14e9 : 8e9));
    const runner: SweepBatchRunner = { runPipeline };

    const res = await executeMultiSourceSweepMap(restoredConfig, runner);
    expect(res.ok).toBe(true);
    expect(res.canonicalUnitSi).toBe("T");
    // 3 valid files executed; missing file does NOT shift coordinates of item-150mT!
    expect(runPipeline).toHaveBeenCalledTimes(3);
    expect(res.rows).toHaveLength(4);
    expect(res.rows[0]?.parameterValueSi).toBeCloseTo(0.05, 12);
    expect(res.rows[1]?.parameterValueSi).toBeCloseTo(0.05, 12);
    expect(res.rows[1]?.effectiveParams.window).toBe("blackman_harris");
    expect(res.rows[2]?.isGap).toBe(true);
    expect(res.rows[2]?.status).toBe("missing");
    expect(res.rows[3]?.parameterValueSi).toBeCloseTo(0.15, 12);
    expect(res.rows[3]?.status).toBe("ready");
    // Gap row holds NaN in matrix; row 3 remains at its exact coordinate!
    expect(Number.isNaN(res.matrixValues[2 * 3 + 0]!)).toBe(true);
    expect(res.matrixValues[3 * 3 + 1]).toBe(1.0);
    expect(res.duplicateParameterValuesSi).toHaveLength(1);
    expect(res.gapItemIds).toEqual(["item-100mT-missing"]);
    expect(res.allowedForComparisonOrExport).toBe(true);
  });

  it("refuses incompatible units, respects AbortSignal cancellation, and blocks synthetic previews from export/comparison", async () => {
    const runner: SweepBatchRunner = {
      runPipeline: vi.fn(async () => okSpectrum(10e9, true)),
    };

    const incompatible = await executeMultiSourceSweepMap(
      {
        sweepParameterName: "mixed",
        sharedParams: DEFAULT_SWEEP_SHARED_PARAMS,
        items: [
          { itemId: "a", sourceId: "s1", path: "/a.zarr", label: "A", parameterValue: 50, parameterUnit: "mT" },
          { itemId: "b", sourceId: "s2", path: "/b.zarr", label: "B", parameterValue: 300, parameterUnit: "K" },
        ],
      },
      runner,
    );
    expect(incompatible.ok).toBe(false);
    expect(incompatible.blockedReason).toContain("Incompatible parameter units");

    // Synthetic preview quarantine
    const syntheticRes = await executeMultiSourceSweepMap(
      {
        sweepParameterName: "B_ext",
        sharedParams: DEFAULT_SWEEP_SHARED_PARAMS,
        items: [
          { itemId: "a", sourceId: "s1", path: "/a.zarr", label: "A", parameterValue: 50, parameterUnit: "mT" },
        ],
      },
      runner,
    );
    expect(syntheticRes.containsSyntheticPreview).toBe(true);
    expect(syntheticRes.allowedForComparisonOrExport).toBe(false);

    // Cancellation stops subsequent runs cleanly
    const controller = new AbortController();
    const cancelRunner: SweepBatchRunner = {
      runPipeline: vi.fn(async () => {
        controller.abort();
        return okSpectrum(9e9);
      }),
    };
    const cancelledRes = await executeMultiSourceSweepMap(
      {
        sweepParameterName: "B_ext",
        sharedParams: DEFAULT_SWEEP_SHARED_PARAMS,
        items: [
          { itemId: "a", sourceId: "s1", path: "/a.zarr", label: "A", parameterValue: 50, parameterUnit: "mT" },
          { itemId: "b", sourceId: "s2", path: "/b.zarr", label: "B", parameterValue: 100, parameterUnit: "mT" },
        ],
      },
      cancelRunner,
      { signal: controller.signal },
    );
    expect(cancelledRes.cancelled).toBe(true);
    expect(cancelledRes.rows[0]?.status).toBe("ready");
    expect(cancelledRes.rows[1]?.status).toBe("cancelled");
  });
});
