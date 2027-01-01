import { describe, expect, it } from "vitest";
import { buildAddStudyPipelineSweepMergePatch } from "@/shared/domain/study/sweepLoopPipelinePatch";

import {
  canSplitStudy,
  cpuMpiStudyStagesProblem,
  forSession,
  setStudyRouting,
  runnerStudyProblem,
  studyMode,
  studyTargets,
  applyGroupRouting,
  applyRoutingPreset,
  createDefaultRemoteEnginePolicy,
  describeHandoff,
  detectActivePreset,
  extractStudyDagStages,
  extractActiveSweepLoopFromScene,
  FALLBACK_STAGE_CATALOG,
  formatMinutesAsLabel,
  groupCatalogStages,
  RESERVED_DURATION_PRESETS,
  resolveEffectiveTarget,
  summarizeActiveComputeChip,
  validateGpuPartitionChoice,
} from "./computeEngineModel";

describe("computeEngineModel", () => {
  it("handles the Python scene's empty wave vector and rejects nonzero or invalid aliases", () => {
    const { request, sweepNode } = buildAddStudyPipelineSweepMergePatch(1, { study: { stages: [] } }, "fmr");
    const isMap = (wave: Record<string, unknown>) => {
      const children = (sweepNode.children as Array<Record<string, unknown>>).map(child =>
        child.stage_kind === "frequency_response"
          ? { ...child, payload: { ...(child.payload as Record<string, unknown>), ...wave } }
          : child);
      return extractActiveSweepLoopFromScene({
        revision: 1,
        study: { ...request.merge_patch.study, study_pipeline: {
          version: "study_pipeline.v3", nodes: [{ ...sweepNode, children }],
        } },
      })?.isFmrFieldMap;
    };
    for (const vector of ["", "  ", "0, 0, 0", "0e0,-0,0.0", [0, 0, 0]]) {
      expect(isMap({ frequency_k_vector: vector })).toBe(true);
    }
    for (const vector of ["0,1,0", "0,,0", "0,0", "0,0,0x0", ["", 0, 0], [false, 0, 0]]) {
      expect(isMap({ frequency_k_vector: vector })).toBe(false);
    }
    expect(isMap({ frequency_k_vector: "", k_vector: [1, 0, 0] })).toBe(false);
    expect(isMap({ frequency_k_vector: [0, 0, 0], k_vector: [1, 0, 0] })).toBe(false);
  });

  it("recognizes only direct Zeeman Relax then RF sweeps as field maps", () => {
    const { request, sweepNode } = buildAddStudyPipelineSweepMergePatch(1, { study: { stages: [] } }, "fmr");
    const study = request.merge_patch.study;
    const sceneWith = (node: unknown) => ({
      revision: 1, study: { ...study, study_pipeline: { version: "study_pipeline.v3", nodes: [node] } },
    });
    expect(extractActiveSweepLoopFromScene(sceneWith(sweepNode))?.isFmrFieldMap).toBe(true);
    const children = sweepNode.children as Array<Record<string, unknown>>;
    expect(extractActiveSweepLoopFromScene(sceneWith({
      ...sweepNode, children: [...children, {
        node_kind: "primitive", id: "extra", stage_kind: "relax", payload: {},
      }],
    }))?.isFmrFieldMap).toBe(false);
    expect(extractActiveSweepLoopFromScene(sceneWith({
      ...sweepNode, children: [...children].reverse(),
    }))?.isFmrFieldMap).toBe(false);
    const axes = sweepNode.axes as Array<Record<string, unknown>>;
    expect(extractActiveSweepLoopFromScene(sceneWith({
      ...sweepNode, axes: [{ ...axes[0], target_path: "materials[0].Ms" }],
    }))?.isFmrFieldMap).toBe(false);
  });

  it("uses the Fullmag PCSS minimums as defaults for new allocations", () => {
    expect(createDefaultRemoteEnginePolicy().pcss_defaults).toMatchObject({
      num_cpus: 10,
      memory_gb: 24,
    });
  });

  it("explains incompatible solver choices before applying the shared runner", () => {
    const study = { requested_backend: "fdm", requested_precision: "double", requested_device: "auto" };
    const runner = { configuration: { partition: "standard" as const }, lanes: ["fdm:double"] };
    expect(runnerStudyProblem({ study }, runner)).toBeNull();
    expect(runnerStudyProblem({ study: { ...study, requested_device: "gpu" } }, runner)).toContain("CPU-only");
    expect(runnerStudyProblem({ scene: { study: { ...study, requested_backend: "fem" } } }, runner)).toContain("FEM");
    expect(runnerStudyProblem({ study: { ...study, requested_precision: "single" } }, runner)).toContain("Single");
    expect(runnerStudyProblem({ study: { ...study, requested_mode: "preview" } }, runner)).toContain("strict");
  });

  it("does not limit shared-runner preflight to Relax and Run", () => {
    const runner = { configuration: { partition: "standard" as const }, lanes: ["fdm:double"] };
    const execution = { requested_backend: "fdm", requested_precision: "double", requested_device: "auto" };

    for (const { stage_kind } of FALLBACK_STAGE_CATALOG.compute_stages) {
      expect(runnerStudyProblem({ study: {
        ...execution,
        stages: [{ kind: stage_kind, stage_id: `stage-${stage_kind}` }],
      } }, runner), stage_kind).toBeNull();
    }
  });

  it("allows primitive stages inside groups and reports unsupported macro nodes", () => {
    const runner = { configuration: { partition: "standard" as const }, lanes: ["fdm:double"] };
    const execution = { requested_backend: "fdm", requested_precision: "double", requested_device: "auto" };
    const groupedStudy = { study: { ...execution, study_pipeline: { version: "study_pipeline.v1", nodes: [
      { id: "group", node_kind: "group", children: [
        { id: "mode", node_kind: "primitive", stage_kind: "eigenmodes" },
      ] },
    ] } } };
    expect(runnerStudyProblem(groupedStudy, runner)).toBeNull();

    const macroStudy = { study: { ...execution, study_pipeline: { version: "study_pipeline.v1", nodes: [
      { id: "macro", node_kind: "macro", macro_kind: "relax_run" },
    ] } } };
    expect(runnerStudyProblem(macroStudy, runner)).toContain("macro stages");
  });

  it.each(["change_device", "save_state", "load_state", "export"])(
    "reports unsupported shared-runner control directive %s",
    (stageKind) => {
      const runner = { configuration: { partition: "standard" as const }, lanes: ["fdm:double"] };
      expect(runnerStudyProblem({ study: {
        requested_backend: "fdm",
        requested_precision: "double",
        requested_device: "auto",
        study_pipeline: { version: "study_pipeline.v1", nodes: [
          { id: "directive", node_kind: "primitive", stage_kind: stageKind },
        ] },
      } }, runner)).toContain("state I/O");
    },
  );

  it("keeps supported input and output directives in a shared-runner study", () => {
    const runner = { configuration: { partition: "standard" as const }, lanes: ["fdm:double"] };
    expect(runnerStudyProblem({ study: {
      requested_backend: "fdm",
      requested_precision: "double",
      requested_device: "auto",
      study_pipeline: { version: "study_pipeline.v1", nodes: [
        { id: "field", node_kind: "primitive", stage_kind: "set_field" },
        { id: "current", node_kind: "primitive", stage_kind: "set_current" },
        { id: "drive", node_kind: "primitive", stage_kind: "add_field_drive" },
        { id: "table", node_kind: "primitive", stage_kind: "table_autosave" },
        { id: "solve", node_kind: "primitive", stage_kind: "relax" },
      ] },
    } }, runner)).toBeNull();
  });

  it("keeps file-backed FEM meshes eligible for shared-runner preflight", () => {
    const runner = { configuration: { partition: "standard" as const }, lanes: ["fem:double"] };
    expect(runnerStudyProblem({ study: {
      requested_backend: "fem",
      requested_precision: "double",
      requested_device: "auto",
      fem_domain_mesh: {
        source: "assets/domain.fullmag-mesh",
        sha256: "a".repeat(64),
        build_requested: false,
      },
      stages: [{ kind: "relax", stage_id: "relax-file-mesh" }],
    } }, runner)).toBeNull();
  });

  it("uses legacy lanes on the allocation's primary device and admits explicitly qualified CPU work on Proxima", () => {
    const gpuRunner = {
      configuration: { partition: "proxima" as const },
      lanes: ["fdm:double", "cpu:fem:double"],
    };
    const study = { requested_backend: "fdm", requested_precision: "double", requested_device: "auto" };
    expect(runnerStudyProblem({ study }, gpuRunner)).toBeNull();
    expect(runnerStudyProblem({
      study: { ...study, requested_backend: "fem", requested_precision: "double", requested_device: "cpu" },
    }, gpuRunner)).toBeNull();
    expect(runnerStudyProblem({
      study: { ...study, requested_backend: "fem", requested_precision: "single", requested_device: "cpu" },
    }, gpuRunner)).toContain("CPU FEM Single");
    expect(runnerStudyProblem({ study: { ...study, requested_device: "cpu" } }, gpuRunner)).toContain("CPU FDM Double");
    expect(runnerStudyProblem({
      study: { ...study, requested_backend: "fem", requested_precision: "single", requested_device: "auto" },
    }, gpuRunner)).toContain("GPU FEM Single");
  });

  it("rejects CPU-only GPU requests and does not infer a known lane from unknown strings", () => {
    const cpuRunner = { configuration: { partition: "proxima-cpu" as const }, lanes: ["fdm:double"] };
    const study = { requested_backend: "fdm", requested_precision: "double", requested_device: "gpu" };
    expect(runnerStudyProblem({ study }, cpuRunner)).toContain("CPU-only");
    expect(runnerStudyProblem({
      study: { ...study, requested_device: "auto" },
    }, { configuration: { partition: "proxima" as const }, lanes: ["cuda:double"] })).toContain("GPU FDM Double");
  });

  it.each(["cpu", "gpu"] as const)("keeps a legacy shared-runner device policy of %s readable", (device) => {
    const legacyPolicy = {
      ...createDefaultRemoteEnginePolicy(),
      default_target: "pcss_runner" as const,
      runner_id: "runner-old-client",
      stage_override_session_id: "session-A",
      pcss_defaults: { ...createDefaultRemoteEnginePolicy().pcss_defaults, requested_device: device },
    };
    expect(forSession(legacyPolicy, "session-A").pcss_defaults.requested_device).toBe(device);
  });

  it("exposes all 19 canonical compute stage types and 14 pipeline config nodes", () => {
    expect(FALLBACK_STAGE_CATALOG.compute_stages).toHaveLength(19);
    expect(FALLBACK_STAGE_CATALOG.pipeline_input_nodes).toHaveLength(14);
    expect(FALLBACK_STAGE_CATALOG.groups).toHaveLength(4);
    const kinds = new Set(FALLBACK_STAGE_CATALOG.compute_stages.map((s) => s.stage_kind));
    expect(kinds.size).toBe(19);
  });

  it("applies presets, group bulk updates, and per-stage overrides cleanly", () => {
    const initial = createDefaultRemoteEnginePolicy();
    expect(detectActivePreset(initial, FALLBACK_STAGE_CATALOG)).toBe("all-local");

    const hybrid = applyRoutingPreset(initial, "hybrid-spectral", FALLBACK_STAGE_CATALOG);
    expect(detectActivePreset(hybrid, FALLBACK_STAGE_CATALOG)).toBe("hybrid-spectral");
    expect(hybrid.stage_kind_routes.mesh).toBe("local");
    expect(hybrid.stage_kind_routes.relax).toBe("local");
    expect(hybrid.stage_kind_routes.run).toBe("pcss_reserved");
    expect(hybrid.stage_kind_routes.eigenmodes).toBe("pcss_per_compute");

    const groupUpdated = applyGroupRouting(
      initial,
      "spectral_modal_nonlinear",
      "pcss_reserved",
      FALLBACK_STAGE_CATALOG,
    );
    expect(groupUpdated.stage_kind_routes.eigenmodes).toBe("pcss_reserved");
    expect(groupUpdated.stage_kind_routes.floquet_stability).toBe("pcss_reserved");
    expect(groupUpdated.stage_kind_routes.mesh).toBe("local");

    const overridden = {
      ...hybrid,
      stage_overrides: { "stage-eig-1": "local" as const },
    };
    expect(resolveEffectiveTarget(overridden, "stage-eig-1", "eigenmodes")).toEqual({
      target: "local",
      overridden: true,
    });
    expect(resolveEffectiveTarget(overridden, "stage-eig-2", "eigenmodes")).toEqual({
      target: "pcss_per_compute",
      overridden: false,
    });
  });

  it("enforces forced GPU fail-closed partition rule", () => {
    expect(validateGpuPartitionChoice("gpu", "proxima")).toBeNull();
    expect(validateGpuPartitionChoice("gpu", "proxima-cpu")).toMatch(/proxima/i);
    expect(validateGpuPartitionChoice("gpu", "standard")).toMatch(/proxima/i);
    expect(validateGpuPartitionChoice("cpu", "standard")).toBeNull();
    expect(validateGpuPartitionChoice("auto", "proxima-cpu")).toBeNull();
  });

  it("covers 30m to 7d (168:00:00) reserved duration presets", () => {
    expect(RESERVED_DURATION_PRESETS[0]?.minutes).toBe(30);
    expect(RESERVED_DURATION_PRESETS[RESERVED_DURATION_PRESETS.length - 1]?.minutes).toBe(10080);
    expect(formatMinutesAsLabel(30)).toBe("30m (00:30:00)");
    expect(formatMinutesAsLabel(10080)).toBe("7d (168:00:00)");
  });

  it("describes the real local mirror on each remote boundary", () => {
    expect(describeHandoff("local", "pcss_reserved").direction).toBe("local_to_remote");
    expect(describeHandoff("pcss_reserved", "pcss_reserved").zeroBounce).toBe(false);
    expect(describeHandoff("pcss_reserved", "pcss_per_compute").direction).toBe("remote_to_remote_via_local");
    expect(describeHandoff("pcss_per_compute", "local").label).toMatch(/local/i);
  });

  it("accepts only a linear sequence of Run stages with default continuation for MPI", () => {
    const run = (id: string, payload: Record<string, unknown> = {}) =>
      ({ node_kind: "primitive", id, stage_kind: "run", payload });
    const scene = (...nodes: unknown[]) => ({ study: { study_pipeline: { nodes } } });
    expect(cpuMpiStudyStagesProblem(scene(run("a")))).toBeNull();
    expect(cpuMpiStudyStagesProblem(scene(run("a"), run("b")))).toBeNull();
    expect(cpuMpiStudyStagesProblem(scene(run("a"), { node_kind: "group", enabled: false }))).not.toBeNull();
    expect(cpuMpiStudyStagesProblem(scene(run("a"), { ...run("b"), enabled: false }))).toBeNull();
    const pair = scene(run("a"), run("b"));
    expect(cpuMpiStudyStagesProblem({ study: { ...pair.study, initial_state: { source_path: "old.zarr" } } })).not.toBeNull();
    expect(cpuMpiStudyStagesProblem(scene(run("a", { initial_state_ref: "old" })))).not.toBeNull();
    expect(cpuMpiStudyStagesProblem(scene(run("a", { wait_for_solve: false })))).toBeNull();
    expect(cpuMpiStudyStagesProblem({ study: { stages: [{ kind: "run" }, { kind: "time_evolution" }] } })).toBeNull();
    for (const node of [
      { node_kind: "group", children: [run("b")] },
      { node_kind: "macro", macro_kind: "relax_run" },
      { node_kind: "sweep", enabled: true },
      { node_kind: "primitive", id: "b", stage_kind: "relax" },
      { node_kind: "primitive", id: "b", enabled: false, stage_kind: "eigenmodes" },
      { node_kind: "primitive", id: "b", stage_kind: "set_field" },
    ]) expect(cpuMpiStudyStagesProblem(scene(run("a"), node))).not.toBeNull();
    for (const payload of [
      { initial_state_ref: "saved-m" }, { initial_state: { kind: "authored_initial_state" } },
      { initial_state_overlay: { kind: "override" } }, { inputs: [{ port_id: "m" }] },
    ]) expect(cpuMpiStudyStagesProblem(scene(run("a"), run("b", payload)))).not.toBeNull();
    expect(cpuMpiStudyStagesProblem(scene(run("a"), run("a")))).not.toBeNull();
    expect(cpuMpiStudyStagesProblem(scene())).not.toBeNull();
  });

  it("routes actual enabled stages only and scopes hybrid overrides to one study", () => {
    const stages = extractStudyDagStages({ study: { study_pipeline: { nodes: [
      { id: "one", stage_kind: "relax", label: "Initial" },
      { id: "off", enabled: false, stage_kind: "eigenmodes" },
      { id: "two", stage_kind: "run", label: "Dynamics" },
    ] } } });
    expect(canSplitStudy(stages)).toBe(true);
    const policy = setStudyRouting(createDefaultRemoteEnginePolicy(), "hybrid", "pcss_per_compute", stages, "session-A");
    expect(studyMode(policy, stages)).toBe("hybrid");
    expect(studyTargets(policy, stages)).toEqual(["local", "pcss_per_compute"]);
    expect(studyMode(forSession(policy, "session-B"), stages)).toBe("local");
    expect(extractStudyDagStages(null)).toEqual([]);
    const grouped = extractStudyDagStages({ study: { study_pipeline: { nodes: [{ children: [
      { id: "one", stage_kind: "run" }, { id: "two", stage_kind: "relax" },
    ] }] } } });
    expect(canSplitStudy(grouped)).toBe(false);
    const legacy = extractStudyDagStages({ study: { stages: [{ kind: "relax" }, { kind: "run" }] } });
    expect(legacy.map(s => s.stage_id)).toEqual(["scene-stage-0", "scene-stage-1"]);
  });

  it("scopes a shared PCSS runner to the selected study and never leaks it to another session", () => {
    const stages = extractStudyDagStages({ study: { stages: [
      { kind: "relax", stage_id: "relax-a" },
      { kind: "run", stage_id: "run-a" },
    ] } });
    const policy = setStudyRouting(
      createDefaultRemoteEnginePolicy(), "pcss", "pcss_runner", stages, "session-A",
    );
    const withRunner = { ...policy, runner_id: "runner-a" };

    expect(withRunner.default_target).toBe("pcss_runner");
    expect(withRunner.stage_override_session_id).toBe("session-A");
    expect(studyTargets(withRunner, stages)).toEqual(["pcss_runner", "pcss_runner"]);

    const otherSession = forSession(withRunner, "session-B");
    expect(studyMode(otherSession, stages)).toBe("local");
    expect(otherSession.runner_id).toBeUndefined();
    expect(forSession({ ...withRunner, stage_override_session_id: undefined }, "session-A").runner_id).toBeUndefined();
  });

  it("retains a shared runner for hybrid routing while keeping its remote stages scoped", () => {
    const stages = extractStudyDagStages({ study: { stages: [
      { kind: "relax", stage_id: "relax-a" },
      { kind: "run", stage_id: "run-a" },
    ] } });
    const policy = {
      ...setStudyRouting(createDefaultRemoteEnginePolicy(), "hybrid", "pcss_runner", stages, "session-A",
        new Set(["relax-a"])),
      runner_id: "runner-a",
    };

    expect(policy.default_target).toBe("local");
    expect(policy.runner_id).toBe("runner-a");
    expect(studyTargets(policy, stages)).toEqual(["local", "pcss_runner"]);
  });

  it("extracts compute stages from scene study_pipeline and filters out pipeline input config nodes", () => {
    const stages = extractStudyDagStages({
      study_pipeline: {
        nodes: [
          { id: "set-b", stage_kind: "set_field", label: "Set B_ext" },
          { id: "rel-1", stage_kind: "relax", label: "Relax 1" },
          { id: "eig-1", stage_kind: "eigenmodes", label: "Eigenmodes" },
        ],
      },
    });
    expect(stages.map((s) => s.stage_kind)).toEqual(["relax", "eigenmodes"]);
  });

  it("keeps header chip purely local when MicroLab is disabled", () => {
    const hybrid = applyRoutingPreset(
      createDefaultRemoteEnginePolicy(),
      "hybrid-spectral",
      FALLBACK_STAGE_CATALOG,
    );
    expect(summarizeActiveComputeChip(false, false, hybrid, null)).toEqual({
      label: "Local · Auto",
      tone: "local",
    });
    expect(summarizeActiveComputeChip(true, false, hybrid, null)).toEqual({
      label: "MicroLab · Sign in",
      tone: "warn",
    });
    expect(summarizeActiveComputeChip(true, true, hybrid, "PCSS 4h")).toEqual({
      label: "Hybrid · PCSS 4h",
      tone: "hybrid",
    });
  });

  it("filters canonical catalog across all 4 stage families", () => {
    const filtered = groupCatalogStages(FALLBACK_STAGE_CATALOG, "floquet");
    const matching = filtered.flatMap((g) => g.stages.map((s) => s.stage_kind));
    expect(matching).toEqual(["floquet_stability"]);
  });
});
