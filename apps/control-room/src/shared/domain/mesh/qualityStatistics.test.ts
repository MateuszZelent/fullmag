import { describe, expect, it } from "vitest";

import { normalizeMeshBuildHistory } from "./meshBuildHistory";
import { normalizeMeshGeometryDiagnostics, normalizeMeshQualityStatistics } from "./qualityStatistics";

describe("mesh quality statistics model", () => {
  it("uses the volume definition to distinguish Tet10 integrals from old corner reports", () => {
    const labels = (definition: string) => normalizeMeshQualityStatistics({
      geometry_diagnostics: { resolved_order: 2 },
      global: {
        volume: { min: 2e-24, definition },
        characteristic_size: { min: 2e-8 },
        edge_length: { min: 1e-8, definition: "corner_chords_per_cell" },
      },
    })?.sizeDistributions.map(({ label }) => label);
    expect(labels("quadratic_tet10_jacobian_integral"))
      .toEqual(["Volume-equivalent size", "Edge chord length", "Tet10 volume"]);
    expect(labels("absolute_canonical_tetrahedral_decomposition"))
      .toEqual(["Corner tetra size", "Edge chord length", "Corner tetra volume"]);
  });

  it("normalizes backend SICN/gamma histograms and worst elements", () => {
    const statistics = normalizeMeshQualityStatistics({
      global: {
        characteristic_size: {
          histogram: [
            { count: 2, hi: 3e-9, lo: 1e-9 },
            { count: 22, hi: 9e-9, lo: 3e-9 },
          ],
          max: 9e-9,
          mean: 5e-9,
          min: 1e-9,
          ratio: 9,
          std: 1e-9,
        },
        edge_length: {
          histogram: [
            { count: 6, hi: 2e-9, lo: 1e-9 },
            { count: 18, hi: 4e-9, lo: 2e-9 },
          ],
          max: 4e-9,
          mean: 2e-9,
          min: 1e-9,
          std: 0.5e-9,
        },
        element_count: 24,
        gamma: {
          below_threshold_count: 2,
          below_threshold_fraction: 0.08333333333333333,
          histogram: [
            { count: 1, hi: 0.05, lo: 0 },
            { count: 3, hi: 0.1, lo: 0.05 },
          ],
          mean: 0.64,
          min: 0.12,
          threshold: 0.08,
        },
        sicn: {
          below_threshold_count: 3,
          below_threshold_fraction: 0.125,
          histogram: [
            { count: 0, hi: -0.9, lo: -1 },
            { count: 8, hi: 1, lo: 0.9 },
          ],
          max: 1,
          mean: 0.82,
          min: 0.18,
          p05: 0.33,
          threshold: 0.1,
        },
        volume: {
          histogram: [
            { count: 4, hi: 2e-27, lo: 1e-27 },
            { count: 20, hi: 4e-27, lo: 2e-27 },
          ],
          ratio: 42,
        },
        warnings: ["worst 5% SICN below quality target"],
      },
      mesh_name: "shared-domain",
      quality_source: "gmsh",
      worst_elements: [
        {
          element_index: 7,
          gamma: 0.12,
          centroid: [1, 2, 3],
          scope_label: "Domain 1",
          sicn: 0.18,
          volume: 2.4e-27,
        },
      ],
      worst_elements_by_metric: {
        gamma: [
          {
            element_index: 7,
            gamma: 0.12,
            centroid: [1, 2, 3],
            scope_label: "Domain 1",
            sicn: 0.18,
            volume: 2.4e-27,
          },
        ],
        sicn: [
          {
            element_index: 9,
            gamma: 0.4,
            centroid: [4, 5, 6],
            scope_label: "Domain 2",
            sicn: 0.05,
            volume: 3.4e-27,
          },
        ],
      },
    });

    expect(statistics).toMatchObject({
      elementCount: 24,
      edgeLength: { max: 4e-9, mean: 2e-9, min: 1e-9 },
      meshName: "shared-domain",
      metrics: [
        {
          belowThresholdCount: 3,
          belowThresholdFraction: 0.125,
          id: "sicn",
          min: 0.18,
          p05: 0.33,
          threshold: 0.1,
        },
        {
          belowThresholdCount: 2,
          belowThresholdFraction: 0.08333333333333333,
          id: "gamma",
          min: 0.12,
          p05: null,
          threshold: 0.08,
        },
      ],
      qualitySource: "gmsh",
      sizeDistributions: [
        {
          id: "tetra_size",
          max: 9e-9,
          mean: 5e-9,
          min: 1e-9,
          ratio: 9,
        },
        {
          id: "edge_length",
          max: 4e-9,
          mean: 2e-9,
          min: 1e-9,
        },
        {
          id: "volume",
          ratio: 42,
        },
      ],
      volumeRatio: 42,
      warnings: ["worst 5% SICN below quality target"],
      worstElements: [{ centroid: [1, 2, 3], elementIndex: 7, gamma: 0.12, sicn: 0.18 }],
      worstElementsByMetric: {
        gamma: [{ centroid: [1, 2, 3], elementIndex: 7, gamma: 0.12, sicn: 0.18 }],
        sicn: [{ centroid: [4, 5, 6], elementIndex: 9, gamma: 0.4, sicn: 0.05 }],
      },
    });
    expect(statistics?.metrics[0]?.histogram[1]).toMatchObject({
      count: 8,
      fraction: 1,
      label: "0.900 to 1.000",
    });
    expect(statistics?.sizeDistributions[0]?.histogram[0]).toMatchObject({
      count: 2,
      label: "1.00e-9 to 3.00e-9",
    });
    expect(statistics?.sizeDistributions[1]?.histogram[0]).toMatchObject({
      count: 6,
      label: "1.00e-9 to 2.00e-9",
    });
  });

  it("normalizes skewness and aspect_ratio metrics alongside sicn and gamma", () => {
    const statistics = normalizeMeshQualityStatistics({
      global: {
        element_count: 100,
        sicn: { min: 0.2, mean: 0.7, max: 1.0, p05: 0.35, threshold: 0.1, histogram: [] },
        gamma: { min: 0.15, mean: 0.65, max: 0.99, p05: 0.3, threshold: 0.08, histogram: [] },
        skewness: {
          min: 0.28,
          mean: 0.72,
          max: 0.98,
          p05: 0.42,
          threshold: 0.25,
          below_threshold_count: 0,
          below_threshold_fraction: 0,
          histogram: [{ lo: 0.2, hi: 0.4, count: 10 }, { lo: 0.4, hi: 1.0, count: 90 }],
        },
        aspect_ratio: {
          min: 1.05,
          mean: 1.85,
          max: 6.4,
          p05: 1.12,
          threshold: 10.0,
          above_threshold_count: 0,
          above_threshold_fraction: 0,
          histogram: [{ lo: 1.0, hi: 2.0, count: 80 }, { lo: 2.0, hi: 7.0, count: 20 }],
        },
      },
    });

    expect(statistics?.metrics.map((m) => m.id)).toEqual([
      "sicn",
      "gamma",
      "skewness",
      "aspect_ratio",
    ]);
    expect(statistics?.metrics.find((m) => m.id === "skewness")).toMatchObject({
      label: "Skewness",
      min: 0.28,
      mean: 0.72,
      max: 0.98,
      p05: 0.42,
      threshold: 0.25,
    });
    expect(statistics?.metrics.find((m) => m.id === "aspect_ratio")).toMatchObject({
      label: "Aspect Ratio",
      min: 1.05,
      mean: 1.85,
      max: 6.4,
      threshold: 10.0,
    });
  });
});

describe("geometry statistics for the published mesh", () => {
  const diagnostics = {
    schema_version: "mesh_geometry_diagnostics.v1",
    resolved_order: 2, attempt_count: 2,
    min_det_j_m3: 1.2e-29, min_relative_det_j: 0.41,
    resolution_m: 1e-14,
    surface: { samples: 40, maximum_m: 1.1e-10, upper_estimate_m: 1.1001e-10 },
  };
  const stats = {
    generation_id: "g1", geometry_diagnostics: diagnostics, global: { element_count: 15 },
    scopes: [
      { marker: 0, element_count: 4 }, { marker: 7, element_count: 11 },
      { marker: null, element_count: 0, kind: "boundary" },
    ],
  };

  it("uses the original domain scopes once and keeps each historical generation", () => {
    const report = normalizeMeshGeometryDiagnostics(stats, "g1");
    expect(report).toMatchObject({
      order: 2, attempts: 2, minDetJ: 1.2e-29, minRelativeDetJ: 0.41,
      curve: null, surface: { samples: 40, upperEstimate: 1.1001e-10 },
      domains: [{ marker: 0, count: 4 }, { marker: 7, count: 11 }],
    });
    const [entry] = normalizeMeshBuildHistory([{ mesh_generation_id: "g1", mesh_statistics: stats }]);
    expect(entry?.geometry).toEqual(report);
    const [stale] = normalizeMeshBuildHistory([{ mesh_generation_id: "g2", mesh_statistics: stats }]);
    expect(stale?.geometry).toBeUndefined();
    expect(normalizeMeshGeometryDiagnostics(stats, "g2")).toBeNull();
    expect(normalizeMeshGeometryDiagnostics(stats, null)).toBeNull();
    expect(normalizeMeshGeometryDiagnostics({}, "g1")).toBeNull();
  });

  it("keeps integrated domain volumes with the original geometry and history only", () => {
    const volume = { unit: "m^3", definition: "quadratic_tet10_jacobian_integral", total: 4.804338e-18 };
    const withVolume = (v: unknown, order = 2) => ({
      ...stats, geometry_diagnostics: { ...diagnostics, resolved_order: order },
      scopes: [stats.scopes[0], { ...stats.scopes[1], volume: v }, stats.scopes[2]],
    });
    const data = withVolume(volume);
    const geometry = normalizeMeshGeometryDiagnostics(data, "g1");
    expect(geometry?.domains[1]?.volumeM3).toBe(volume.total);
    expect(geometry?.domains[0]?.volumeM3).toBeNull();
    expect(normalizeMeshBuildHistory([{ mesh_generation_id: "g1", mesh_statistics: data }])[0]?.geometry).toEqual(geometry);
    const flat = { ...volume, definition: "absolute_canonical_tetrahedral_decomposition" };
    expect(normalizeMeshGeometryDiagnostics(withVolume(flat, 1), "g1")?.domains[1]?.volumeM3).toBe(volume.total);
    for (const bad of [flat, undefined, { ...volume, unit: "nm^3" }, { total: 5 },
      ...[0, -1, NaN, Infinity, "3"].map(total => ({ ...volume, total }))]) {
      expect(normalizeMeshGeometryDiagnostics(withVolume(bad), "g1")?.domains[1]?.volumeM3).toBeNull();
    }
  });

  it("requires complete Tet10 bounds for exactly the current domains", () => {
    const air = { element_count: 4, min: 0.41, p05: 0.53, median: 0.86 };
    const ni = { element_count: 11, min: 0.6, p05: 0.72, median: 0.93 };
    const sample = (rows: unknown, order = 2) => normalizeMeshGeometryDiagnostics({
      ...stats, geometry_diagnostics: {
        ...diagnostics, resolved_order: order, relative_det_j_by_marker: rows,
      },
    }, "g1")?.domains;
    expect(sample({ 7: ni, 0: air })?.map(d => d.relativeDetJ?.p05)).toEqual([0.53, 0.72]);
    for (const bad of [undefined, { 0: air }, { 0: air, 7: ni, 9: ni },
      { 0: { ...air, min: 0.4 }, 7: ni },
      ...[{ element_count: 9 }, { min: 0 }, { min: 0.75 }, { median: Infinity }, { p05: 0.94 }]
        .map(change => ({ 0: air, 7: { ...ni, ...change } })),
    ]) {
      expect(sample(bad)?.map(d => d.relativeDetJ)).toEqual([null, null]);
    }
    expect(sample({ 7: ni, 0: air }, 1)?.map(d => d.relativeDetJ)).toEqual([null, null]);
  });

  it("avoids inferring missing samples or accepting inconsistent counts and bounds", () => {
    const missing = { ...stats, scopes: stats.scopes.slice(0, 1) };
    expect(normalizeMeshGeometryDiagnostics(missing, "g1")?.domains).toEqual([]);
    const diagnostic = (overrides: Record<string, unknown>) =>
      normalizeMeshGeometryDiagnostics({
        ...stats, geometry_diagnostics: { ...diagnostics, ...overrides },
      }, "g1");
    expect(diagnostic({ min_det_j_m3: -1 })?.minDetJ).toBeNull();
    expect(diagnostic({ resolved_order: 1 })?.surface).toBeNull();
    expect(diagnostic({ attempt_count: 2.5 })?.attempts).toBeNull();
    expect(diagnostic({ surface: { ...diagnostics.surface, upper_estimate_m: 0. } })?.surface).toBeNull();
    expect(diagnostic({ surface: { ...diagnostics.surface, samples: 0 } })?.surface).toBeNull();
  });
});
