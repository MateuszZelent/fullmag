import { describe, expect, it } from "vitest";

import type { PcssEngineDefaults } from "@/kernel/api/apiTypes";

import { allocationProblem, studyMpiProblem, withStudyMpiDefaults } from "./allocationRules";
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
  const mpi = { ...defaults, project_id: undefined, num_cpus: 6,
    cpu_mpi: { nodes: 5, ranks_per_node: 1, fabric: "infiniband_required" as const } };

  it.each(["fem", "fdm"])("loads the %s study's distributed request without editing the model", backend => {
    const scene = { study: { requested_backend: backend, requested_device: "auto", compute_resources: {
      schema_version: "compute_resources.v1", target: { kind: "pool", id: "cpu-test" },
      parallelism: { kind: "distributed", ranks: 5, ranks_per_node: 1, threads_per_rank: 6, gpus_per_rank: 0 },
      ram: { reservation_bytes: 120 * 1024 ** 3 },
    } } };
    const before = JSON.stringify(scene);
    const derived = withStudyMpiDefaults({ scene }, { ...defaults, memory_gb: 64 });
    expect(derived).toEqual(mpi);
    expect(studyMpiProblem(scene, derived)).toBeNull();
    expect(studyMpiProblem(scene, defaults)).toContain("distributed");
    expect(studyMpiProblem(scene, { ...mpi, num_cpus: 8 })).toContain("6");
    expect(studyMpiProblem(scene, { ...mpi, memory_gb: 23 })).toContain("memory");
    expect(studyMpiProblem({ study: { requested_device: "gpu" } }, mpi)).toContain("GPU");
    expect(JSON.stringify(scene)).toBe(before);
  });

  it("never rounds an uneven rank layout or switches a GPU study to CPU", () => {
    const compute_resources = { schema_version: "compute_resources.v1", target: { kind: "pool", id: "cpu-test" },
      parallelism: { kind: "distributed", ranks: 5, ranks_per_node: 2, threads_per_rank: 6, gpus_per_rank: 0 } };
    expect(withStudyMpiDefaults({ study: { compute_resources } }, defaults)).toBe(defaults);
    compute_resources.parallelism.ranks_per_node = 1;
    expect(withStudyMpiDefaults({ study: { requested_device: "gpu", compute_resources } }, defaults)).toBe(defaults);
  });

  it("uses the personal allocation with no projects while checking saved project IDs", () => {
    const personal = { ...catalog, projects: [] };
    const { project_id: _project, ...withoutProject } = defaults;
    for (const target of ["pcss_per_compute", "pcss_reserved"] as const) {
      expect(allocationProblem(withoutProject, target, personal)).toBeNull();
      expect(allocationProblem(defaults, target, personal)).toContain("unavailable");
      expect(allocationProblem({ ...defaults, project_id: 0 }, target, catalog)).toContain("unavailable");
    }
  });

  it("does not pass a saved project to a personal MPI reservation", () => {
    const saved = { ...mpi, project_id: 8 };
    expect(allocationProblem(saved, "pcss_per_compute", catalog)).toContain("personal");
    expect(allocationProblem({ ...saved, cpu_mpi: { ...mpi.cpu_mpi, mode: "pool" } },
      "pcss_per_compute", catalog)).toBeNull();
  });

  it("counts service cores separately from the six simulation cores on each host", () => {
    expect(allocationProblem(mpi, "pcss_per_compute", catalog)).toBeNull();
    expect(allocationProblem({ ...mpi, num_cpus: 5 }, "pcss_per_compute", catalog)).not.toBeNull();
    expect(allocationProblem({ ...mpi, num_cpus: 125 }, "pcss_per_compute", catalog)).not.toBeNull();
    expect(allocationProblem({ ...mpi, requested_device: "auto" }, "pcss_per_compute", catalog)).not.toBeNull();
    expect(allocationProblem({ ...mpi, memory_gb: 23 }, "pcss_per_compute", catalog, true)).not.toBeNull();
  });

  it.each([[0, 1], [1.5, 1], [16, 1], [5, 2], [3, 0]])("rejects unsupported placement %i × %i", (nodes, ranks_per_node) => {
    const request = { ...mpi, cpu_mpi: { ...mpi.cpu_mpi, nodes, ranks_per_node } };
    expect(allocationProblem(request, "pcss_per_compute", catalog)).not.toBeNull();
  });

  it("does not round uneven threads or count a legacy reservation as distributed", () => {
    const request = { ...mpi, cpu_mpi: { ...mpi.cpu_mpi, nodes: 3, ranks_per_node: 2 } };
    expect(allocationProblem(request, "pcss_per_compute", catalog)).toBeNull();
    expect(allocationProblem({ ...request, num_cpus: 7 }, "pcss_per_compute", catalog)).not.toBeNull();
  });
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
