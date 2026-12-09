import { describe, expect, it, vi } from "vitest";

import { fieldVectorResourceKey } from "@/kernel/api/fieldQueryIdentity";
import {
  buildBulkLoadRequestsFromModes,
  buildModeFieldRef,
  findEigenModeForFieldRef,
  loadNativeEigenModesForSource,
  parseNativeEigenModesPayload,
  type EigenModeEntry,
} from "./eigensolveModel";
import { createEigensolveModuleStore } from "./eigensolveStore";
import { buildEigenDispersionChartData } from "./eigensolveModel";

function makeMode(
  id: string,
  modeIndex: number,
  branchId: string,
  sampleIndex: number,
  pathS: number,
  frequencyGHz: number,
): EigenModeEntry {
  return {
    id,
    modeIndex,
    label: id,
    frequencyGHz,
    eta: Number.NaN,
    veffRatio: Number.NaN,
    ipr: Number.NaN,
    ellipticityFactor: Number.NaN,
    alphaEff: Number.NaN,
    linewidthFwhmGHz: Number.NaN,
    qualityFactor: Number.NaN,
    lifetimeNs: Number.NaN,
    decayLengthUm: null,
    serverStiffness: null,
    branchId,
    sampleId: `k-${sampleIndex}`,
    sampleIndex,
    pathS,
    runId: "run-1",
    stageId: "stage-1",
    discretization: "fem",
    hasSpatialVector: false,
  };
}

const source = {
  kind: "saved-run" as const,
  id: "saved-run:run-1",
  runId: "run-1",
  label: "Eigensolve #1",
  discretization: "fem" as const,
  status: "completed" as const,
};

describe("Eigensolve publication, loading and dispersion regressions", () => {
  it("reconciles an aliased mode only within the selected dataset, stage and Bloch sample", () => {
    const first = { ...makeMode("mode-a", 0, "a", 0, 0, 1), datasetId: "dataset-1" };
    const second = { ...makeMode("mode-b", 0, "a", 1, 1, 2), datasetId: "dataset-1" };
    const modes = [first, second];
    const ref = { ...buildModeFieldRef(second, source.id), modeId: "legacy-mode-b" };
    expect(findEigenModeForFieldRef(modes, ref)).toBe(second);
    expect(findEigenModeForFieldRef(modes, { ...ref, stageId: "stage-2" })).toBeUndefined();
    expect(findEigenModeForFieldRef(modes, { ...ref, datasetId: "dataset-2" })).toBeUndefined();
    expect(findEigenModeForFieldRef(modes, { ...ref, sampleIndex: undefined })).toBeUndefined();
  });

  it("retains previously loaded modes while refreshing the same source publication", () => {
    const store = createEigensolveModuleStore();
    const prior = makeMode("mode-a", 0, "branch-a", 0, 0, 1.2);
    store.patchState({
      nativeModes: {
        sourceId: "source-pinned",
        publicationKey: "pub-1",
        status: "ready",
        modes: [prior],
        error: null,
      },
    });

    store.startNativeModesLoad("source-pinned", "pub-2");

    expect(store.get().nativeModes.status).toBe("loading");
    expect(store.get().nativeModes.modes).toEqual([prior]);
    expect(store.get().nativeModes.publicationKey).toBe("pub-2");
  });

  it("uses the focused stage instead of the first eigen dataset and reads all guarded pages", async () => {
    const requestedDatasets: string[] = [];
    const totalCount = 4_001;
    const result = await loadNativeEigenModesForSource(source, {
      preferredStageId: "stage-focused",
      fetchDatasets: async () => ({
        items: [
          {
            dataset_id: "ds-unfocused",
            stage_id: "stage-other",
            product_kind: "modal_eigen",
            item_count: 1,
            title: "Other stage",
          },
          {
            dataset_id: "ds-focused",
            stage_id: "stage-focused",
            product_kind: "modal_eigen",
            item_count: totalCount,
            title: "Focused stage",
          },
        ],
      }) as never,
      fetchDatasetItems: async (_runId, datasetId, query) => {
        requestedDatasets.push(datasetId);
        const pageIndex = query?.cursor ? Number(query.cursor) : 0;
        const start = pageIndex * 200;
        const end = Math.min(totalCount, start + 200);
        return {
          dataset_id: datasetId,
          dataset_revision: "rev-1",
          total_count: totalCount,
          items: Array.from({ length: end - start }, (_, offset) => ({
            item_id: `mode-${start + offset}`,
            item_kind: "eigen_mode",
            mode_index: start + offset,
            frequency_hz: (start + offset + 1) * 1e9,
          })),
          next_cursor: end < totalCount ? String(pageIndex + 1) : null,
        } as never;
      },
    });

    expect(result.datasetId).toBe("ds-focused");
    expect(new Set(requestedDatasets)).toEqual(new Set(["ds-focused"]));
    expect(result.modes).toHaveLength(totalCount);
  });

  it("reports a short page as incomplete instead of publishing a partial mode list", async () => {
    await expect(
      loadNativeEigenModesForSource(source, {
        fetchDatasets: async () => ({
          items: [
            {
              dataset_id: "ds-1",
              stage_id: "stage-1",
              product_kind: "modal_eigen",
              item_count: 2,
              title: "Eigensolve",
            },
          ],
        }) as never,
        fetchDatasetItems: async () =>
          ({
            dataset_id: "ds-1",
            dataset_revision: "rev-1",
            total_count: 2,
            items: [],
            next_cursor: "cursor-1",
          }) as never,
      }),
    ).rejects.toThrow(/page with no new items/);
  });

  it("loads spatial Fourier projections from v2 before falling back to v1", async () => {
    const fetchV1 = vi.fn(async () => ({ status: "ready", payload: { schema_version: "v1" } }));
    const result = await loadNativeEigenModesForSource(source, {
      fetchDatasets: async () => ({
        items: [
          {
            dataset_id: "ds-1",
            stage_id: "stage-1",
            product_kind: "modal_eigen",
            item_count: 1,
            title: "Eigensolve",
          },
        ],
      }) as never,
      fetchDatasetItems: async () =>
        ({
          dataset_id: "ds-1",
          dataset_revision: "rev-1",
          total_count: 1,
          items: [
            {
              item_id: "sample-0000/mode-0000",
              item_kind: "eigen_mode",
              mode_index: 0,
              frequency_hz: 1e9,
            },
          ],
          next_cursor: null,
        }) as never,
      fetchFourierSpectrumV2: async () => ({
        status: "ready",
        payload: {
          schema_version: "eigen_fourier_spectrum.v2",
          weighting: "volume",
          components: ["x"],
          k_vectors_rad_per_m: [[0, 0, 0], [1e6, 0, 0]],
          modes: [
            {
              mode_index: 0,
              mode_id: "m0",
              frequency_hz: 1e9,
              intensity_total: [1, 0.5],
              intensity_by_component: { x: [1, 0.5] },
              field_available: true,
            },
          ],
        },
      }),
      fetchFourierSpectrumV1: fetchV1,
    });

    expect(fetchV1).not.toHaveBeenCalled();
    expect(result.modes[0]?.fourierPeak).toMatchObject({
      peakKRadPerUm: expect.any(Number),
    });
  });

  it("preserves field, quantity, snapshot, revision and canonical resource identity", () => {
    const fieldId = "analysis:eigen:sample-0000:mode-0002";
    const resourceKey = fieldVectorResourceKey(fieldId, {
      snapshot_id: "snapshot-9",
      stage_id: "stage-1",
      view: "complex",
    });
    const [mode] = parseNativeEigenModesPayload({
      items: [
        {
          item_id: "sample-0000/mode-0002",
          item_kind: "eigen_mode",
          frequency_hz: 2e9,
          snapshot_id: "snapshot-9",
          field_ref: {
            field_id: fieldId,
            field_revision: "field-rev-9",
            quantity_id: "m",
            resource_key: resourceKey,
            status: "ready",
          },
        },
      ],
    });

    expect(mode).toMatchObject({
      fieldId,
      fieldQuantityId: "m",
      fieldRevision: "field-rev-9",
      fieldResourceKey: resourceKey,
      quantityId: fieldId,
      snapshotId: "snapshot-9",
      hasSpatialVector: true,
    });
    const ref = buildModeFieldRef(mode!, "saved-run:run-1");
    expect(ref).toMatchObject({
      fieldId,
      fieldResourceKey: resourceKey,
      fieldRevision: "field-rev-9",
      quantityId: fieldId,
      snapshotId: "snapshot-9",
    });
    expect(buildBulkLoadRequestsFromModes([mode!])[0]).toMatchObject({
      fieldId,
      fieldResourceKey: resourceKey,
      fieldRevision: "field-rev-9",
      fieldQuantityId: "m",
      snapshotId: "snapshot-9",
    });
  });

  it("does not infer a stored spatial vector from a non-ready field reference", () => {
    const [mode] = parseNativeEigenModesPayload({
      items: [
        {
          item_id: "sample-0000/mode-0001",
          item_kind: "eigen_mode",
          frequency_hz: 1.1e9,
          field_ref: {
            field_id: "analysis:eigen:sample-0000:mode-0001",
            resource_key: "/v2/data/fields/analysis:eigen:sample-0000:mode-0001/samples/vector",
            status: "missing",
          },
        },
      ],
    });

    expect(mode?.hasSpatialVector).toBe(false);
  });

  it("groups dispersion by stable branch id and uses physical path coordinates", () => {
    const modes = [
      makeMode("acoustic-k0", 0, "acoustic", 0, 0, 1),
      makeMode("optical-k0", 1, "optical", 0, 0, 2),
      makeMode("acoustic-k1", 4, "acoustic", 1, 2e6, 1.5),
      makeMode("optical-k1", 2, "optical", 1, 2e6, 2.5),
    ];
    const chart = buildEigenDispersionChartData(modes, [
      {
        sampleId: "k-0",
        sampleIndex: 0,
        label: "Γ",
        kVector: [0, 0, 0],
        pathS: 0,
        hasPhysicalPathS: true,
      },
      {
        sampleId: "k-1",
        sampleIndex: 1,
        label: "X",
        kVector: [1e6, 0, 0],
        pathS: 2e6,
        hasPhysicalPathS: true,
      },
    ]);

    expect(chart.usesPhysicalPath).toBe(true);
    expect(chart.branches.map((branch) => branch.branchId)).toEqual(["acoustic", "optical"]);
    expect(chart.branches[0]!.points.map((point) => point.x)).toEqual([0, 2]);
    expect(chart.branches[0]!.points.map((point) => point.mode.id)).toEqual([
      "acoustic-k0",
      "acoustic-k1",
    ]);
    expect(chart.branches[0]!.points.map((point) => point.x)).toEqual([0, 2]);
  });
});
