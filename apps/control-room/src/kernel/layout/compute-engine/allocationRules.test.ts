import { describe, expect, it } from "vitest";

import type { PcssEngineDefaults } from "@/kernel/api/apiTypes";

import { allocationProblem } from "./allocationRules";
import { createDefaultRemoteEnginePolicy } from "./computeEngineModel";
import type { useEngineProjects } from "./useEngineProjects";

const catalog = {
  loading: false,
  error: null,
  projects: [{ id: 8, name: "Magnetics" }],
  partitions: ["standard"],
} as unknown as ReturnType<typeof useEngineProjects>;

const defaults: PcssEngineDefaults = {
  ...createDefaultRemoteEnginePolicy().pcss_defaults,
  project_id: 8,
  partition: "standard",
  requested_device: "cpu",
  num_cpus: 10,
  memory_gb: 24,
};

describe("PCSS allocation resources", () => {
  it.each(["pcss_per_compute", "pcss_reserved"] as const)(
    "requires at least 10 CPU cores and 24 GB RAM for a new %s allocation",
    target => {
      expect(allocationProblem({ ...defaults, num_cpus: 9 }, target, catalog)).toContain("10");
      expect(allocationProblem({ ...defaults, memory_gb: 23 }, target, catalog)).toContain("24 GB");
      expect(allocationProblem(defaults, target, catalog)).toBeNull();
    },
  );

  it("keeps an existing, exactly matching reservation usable below today's minimum", () => {
    const restored = { ...defaults, num_cpus: 8, memory_gb: 16 };
    expect(allocationProblem(restored, "pcss_reserved", catalog, true)).toBeNull();
    expect(allocationProblem(restored, "pcss_reserved", catalog)).not.toBeNull();
  });
});
