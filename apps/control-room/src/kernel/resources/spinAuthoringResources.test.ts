import { describe, expect, it, vi } from "vitest";

import {
  expectedSpinTopologyEtag,
  invalidateSpinAuthoringResources,
  transportMutationResourceKeys,
} from "./spinAuthoringResources";

describe("expectedSpinTopologyEtag", () => {
  it("pins the shared-domain generation, revision and FMMT representation", () => {
    const pin = { generation_id: "mesh", revision: 3, topology_fingerprint: "sha256:token" };
    const linear = { formatVersion: 2 as const };
    const curved = {
      formatVersion: 3 as const,
      quadraticGeometry: { edges: new Uint32Array(2), pointsM: new Float64Array(3) },
    };
    expect(expectedSpinTopologyEtag(pin, linear)).toBe('"mesh-shared-domain-topology:mesh:sha256:token:3"');
    expect(expectedSpinTopologyEtag({ ...pin, topology_schema_version: 3 }, curved))
      .toBe('"fmmt3:mesh-shared-domain-topology:mesh:sha256:token:3"');
    expect(() => expectedSpinTopologyEtag({ ...pin, topology_schema_version: 3 }, linear)).toThrow(/representation/);
    expect(() => expectedSpinTopologyEtag(pin, { formatVersion: 3 })).toThrow(/representation/);
  });
});

describe("invalidateSpinAuthoringResources", () => {
  it("uses the committed scene revision for every related resource", () => {
    const invalidate = vi.fn();

    invalidateSpinAuthoringResources(
      { invalidate },
      { scene_revision: 42 },
      ["model.spin-transports", "model.spin-interfaces"],
    );

    expect(invalidate.mock.calls).toEqual([
      ["model.spin-transports", 42],
      ["model.spin-interfaces", 42],
      ["model.physics-graph", 42],
    ]);
  });
});

describe("transportMutationResourceKeys", () => {
  it("invalidates the interface projection with its owning spin transports", () => {
    expect(transportMutationResourceKeys("spin_transport")).toEqual([
      "model.spin-transports",
      "model.spin-interfaces",
      "model.physics-graph",
    ]);
  });

  it("keeps current transport invalidation scoped to the current collection", () => {
    expect(transportMutationResourceKeys("current_transport")).toEqual([
      "model.current-transports",
      "model.physics-graph",
    ]);
  });
});
