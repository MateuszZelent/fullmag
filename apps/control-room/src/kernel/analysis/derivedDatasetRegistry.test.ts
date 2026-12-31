import { describe, expect, it } from "vitest";

import {
  createDerivedDatasetRegistry,
  DerivedPayloadCache,
} from "./derivedDatasetRegistry";
import type { TrajectoryPipelineSpec } from "@/shared/domain/analysis/trajectoryPostprocessingApi";

const SPEC_3D: TrajectoryPipelineSpec = {
  path: "/data/run01.zarr",
  baseline: "mean",
  roi_crop_absorber: true,
  window: "hann",
  zero_pad_factor: 2,
  component: "mz",
  operation: "dispersion_3d",
  persist_to_results: false,
};

describe("DerivedDatasetRegistry & DerivedPayloadCache", () => {
  it("registers a dispersion_3d DerivedDataset discoverable by source and compatible module", () => {
    const registry = createDerivedDatasetRegistry({ maxPayloadBytes: 1024 * 1024 });
    const payload = {
      surface: new Float64Array(64),
      ifc: new Float64Array(64),
    };

    const registered = registry.register({
      cacheKey: "sha256_disp3d_01",
      label: "3D S(kz, ky, f) · run01",
      parentSourceId: "standalone-file:/data/run01.zarr",
      parentSourceKind: "standalone-file",
      datasetKind: "dsf_3d",
      recipe: {
        kind: "single-trajectory",
        spec: SPEC_3D,
      },
      hasSpatialModeSlice: true,
      payload,
    });

    expect(registered.id).toBe("derived:sha256_disp3d_01");
    expect(registered.compatibleModules).toContain("analysis.dispersion");
    expect(registry.listForModule("analysis.dispersion")).toHaveLength(1);
    expect(registry.listForSource("standalone-file:/data/run01.zarr")).toHaveLength(1);
    expect(registry.listForModule("analysis.hysteresis")).toHaveLength(0);
    expect(registry.getPayload<typeof payload>(registered.payloadLeaseId)).toBe(payload);
    expect(registry.getPayloadForDataset<typeof payload>(registered.id)).toBe(payload);
  });

  it("evicts oldest LRU payload leases once byte budget is exceeded without mutating active identities", () => {
    const registry = createDerivedDatasetRegistry({ maxPayloadBytes: 200 });

    const d1 = registry.register({
      cacheKey: "k1",
      label: "First",
      parentSourceId: "src-1",
      parentSourceKind: "folder-batch",
      datasetKind: "folder_sweep_map",
      recipe: { kind: "folder-batch", spec: SPEC_3D, aggregationMode: "sweep-map" },
      payload: new Float64Array(10), // 80 bytes
    });

    const d2 = registry.register({
      cacheKey: "k2",
      label: "Second",
      parentSourceId: "src-1",
      parentSourceKind: "folder-batch",
      datasetKind: "folder_sweep_map",
      recipe: { kind: "folder-batch", spec: SPEC_3D, aggregationMode: "sweep-map" },
      payload: new Float64Array(10), // 80 bytes (total 160 <= 200)
    });

    // Access d1 so d2 becomes the least-recently-used lease
    expect(registry.getPayload(d1.payloadLeaseId)).toBeDefined();

    const d3 = registry.register({
      cacheKey: "k3",
      label: "Third",
      parentSourceId: "src-1",
      parentSourceKind: "folder-batch",
      datasetKind: "folder_sweep_map",
      recipe: { kind: "folder-batch", spec: SPEC_3D, aggregationMode: "sweep-map" },
      payload: new Float64Array(10), // 80 bytes -> evicts d2 (LRU)
    });

    expect(registry.cacheStats().usedBytes).toBe(160);
    expect(registry.hasPayload(d1.payloadLeaseId)).toBe(true);
    expect(registry.hasPayload(d2.payloadLeaseId)).toBe(false);
    expect(registry.hasPayload(d3.payloadLeaseId)).toBe(true);

    // Active dataset metadata identities remain intact even after payload eviction!
    expect(registry.listForSource("src-1").map((d) => d.id)).toEqual([d1.id, d2.id, d3.id]);
    expect(registry.get(d2.id)?.label).toBe("Second");

    // evictAll clears payload buffers while preserving identities
    registry.evictAll();
    expect(registry.cacheStats().usedBytes).toBe(0);
    expect(registry.listForSource("src-1")).toHaveLength(3);

    // dispose releases both buffers and identities safely
    registry.dispose();
    expect(registry.listAll()).toHaveLength(0);
  });

  it("enforces DerivedPayloadCache byte cap even when shrinking maxBytes or receiving oversized buffers", () => {
    const cache = new DerivedPayloadCache(128);
    const r1 = cache.put("a", new Uint8Array(64));
    const r2 = cache.put("b", new Uint8Array(64));
    expect(r1.stored).toBe(true);
    expect(r2.stored).toBe(true);
    expect(cache.stats().usedBytes).toBe(128);

    const evicted = cache.setMaxBytes(80);
    expect(evicted).toEqual(["a"]);
    expect(cache.stats().usedBytes).toBe(64);

    // Oversized single item is rejected WITHOUT evicting existing valid entries
    const rBig = cache.put("huge", new Uint8Array(256));
    expect(rBig.stored).toBe(false);
    expect(rBig.evictedLeaseIds).toEqual([]);
    expect(cache.has("b")).toBe(true);
    expect(cache.stats().usedBytes).toBe(64);
    expect(cache.stats().entryCount).toBe(1);
  });

  it("tracks multi-parent descriptors, output revisions, availability, and TTL lease expiry without mutating identities", () => {
    const registry = createDerivedDatasetRegistry({ maxPayloadBytes: 1024 * 1024 });

    const produced = registry.register({
      cacheKey: "fft_inst_1_r3",
      label: "FFT Spectrum · Layer A (r3)",
      parentSourceId: "saved-run:run-1",
      parentSourceKind: "saved-run",
      parentInputs: [
        { kind: "source_dataset", id: "saved-run:run-1", revision: "rev-1" },
        { kind: "instance_output", id: "inst-stfft-1", outputId: "dsf", revision: "2" },
      ],
      producerInstanceId: "inst-fft-1",
      outputId: "spectrum",
      outputRevision: 3,
      datasetKind: "fmr_spectrum",
      recipe: { kind: "single-trajectory", spec: SPEC_3D },
      payload: new Float64Array(32),
      leaseTtlMs: 5_000,
      nowMs: 1_000,
    });

    expect(produced.parentInputs).toHaveLength(2);
    expect(produced.producerInstanceId).toBe("inst-fft-1");
    expect(produced.outputId).toBe("spectrum");
    expect(produced.outputRevision).toBe(3);

    expect(registry.listForProducer("inst-fft-1")).toHaveLength(1);
    expect(registry.getByOutputRevision("inst-fft-1", "spectrum", 3)?.id).toBe(produced.id);
    expect(registry.getByOutputRevision("inst-fft-1", "spectrum", 2)).toBeNull();
    expect(registry.listConsumersOfParent("inst-stfft-1")).toHaveLength(1);
    expect(registry.getAvailability(produced.id, undefined, 2_000)).toBe("in-cache");

    // Advance past lease TTL -> payload expires cleanly while metadata identity stays intact
    expect(registry.pruneExpiredPayloads(7_500)).toEqual([produced.payloadLeaseId]);
    expect(registry.hasPayload(produced.payloadLeaseId, 7_500)).toBe(false);
    expect(registry.get(produced.id)?.outputRevision).toBe(3);
    expect(registry.getAvailability(produced.id, undefined, 7_500)).toBe("evicted-unavailable");

    // Explicit acquire/releasePayloadLease(evictWhenUnused) clears buffer without dropping metadata
    const fresh = registry.register({
      cacheKey: "fft_inst_1_r4",
      label: "FFT Spectrum · Layer A (r4)",
      parentSourceId: "saved-run:run-1",
      parentSourceKind: "saved-run",
      producerInstanceId: "inst-fft-1",
      outputId: "spectrum",
      outputRevision: 4,
      datasetKind: "fmr_spectrum",
      recipe: { kind: "single-trajectory", spec: SPEC_3D },
      payload: new Float64Array(16),
      nowMs: 8_000,
    });
    expect(registry.acquirePayloadLease(fresh.payloadLeaseId, 8_100)).toBe(true);
    expect(registry.releasePayloadLease(fresh.payloadLeaseId, { evictWhenUnused: true })).toBe(true);
    expect(registry.hasPayload(fresh.payloadLeaseId, 8_200)).toBe(false);
    expect(registry.get(fresh.id)?.label).toBe("FFT Spectrum · Layer A (r4)");
  });
});
