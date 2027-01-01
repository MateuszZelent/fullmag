import { beforeEach, describe, expect, it, vi } from "vitest";

import { MESHING_BUILDS_CURRENT_PATH, MODEL_READINESS_PATH, MODEL_SCENE_PATH, SIMULATION_SOLVER_STATUS_PATH } from "@/kernel/api/apiPaths";
import { findShortcutCommand } from "@/kernel/commands/commandShortcuts";
import type { CommandContext } from "@/kernel/commands/commandTypes";
import { createDefaultRemoteEnginePolicy, setStudyRouting } from "@/kernel/layout/compute-engine/computeEngineModel";
import { updateStoreEntry } from "@/kernel/resources/computeEngineStore";
import { SESSION_STATUS_RESOURCE_KEY } from "@/kernel/resources/useSessionStatus";

import { eligibleReservations, routeStudyCompute } from "./computeEngineRun";
import { STUDY_RUNTIME_COMMANDS } from "./studyRuntimeCommandContributions";

const auth = vi.hoisted(() => ({ handle: "handle" as string | null, enabled: true, remote: false }));
vi.mock("@/kernel/remote/microLabModule", () => ({
  microLabModule: { getSnapshot: () => auth.enabled }, useMicroLabEnabled: () => auth.enabled,
}));
vi.mock("@/kernel/remote/remoteBackends", () => ({
  remoteBackends: { getSnapshot: () => ({ activeRemoteId: auth.remote ? "another" : null }) },
}));
vi.mock("@/kernel/resources/useMicroLabSession", () => ({
  getMicroLabSessionHandle: () => auth.handle,
}));

const sessionId = "session-a";
const scene = { revision: 12, study: { stages: [
  { kind: "relax", stage_id: "r1" }, { kind: "run", stage_id: "t1" },
] } };
const input = { sessionId, scene, revision: 12 };
function fixture() {
  const local = createDefaultRemoteEnginePolicy();
  const pc = setStudyRouting(local, "pcss", "pcss_per_compute", [], sessionId);
  const policy = { ...pc, pcss_defaults: { ...pc.pcss_defaults, project_id: 38 } };
  const state = vi.fn().mockResolvedValue({
    policy, auth_preflight: { signed_in: true }, reservations: [], runs: [],
  });
  const createRun = vi.fn().mockResolvedValue({
    run_id: "r", status: "running", workspace_project_id: sessionId, stages: [],
  });
  const submit = vi.fn();
  const context: CommandContext = {
    source: "menu",
    api: {
      microLab: { remoteEngine: { state, createRun } },
      simulation: { commands: { submit } },
    } as unknown as CommandContext["api"],
    resourceData: {
      [SESSION_STATUS_RESOURCE_KEY]: { session: { session_id: sessionId }, resources: { scene_revision: 12 } },
      [MODEL_SCENE_PATH]: scene,
    },
  };
  return { context, state, createRun, submit, policy, local };
}

describe("Compute Engine command dispatch", () => {
  beforeEach(() => {
    auth.enabled = true;
    auth.remote = false;
    auth.handle = "handle";
  });

  it("reserves F5 for browser reload and leaves Compute Study without a shortcut", () => {
    expect(findShortcutCommand(STUDY_RUNTIME_COMMANDS, { key: "F5" })).toBeNull();
    const compute = STUDY_RUNTIME_COMMANDS.find((command) => command.id === "study.run");
    expect(compute).toBeDefined();
    expect(compute?.shortcut).toBeUndefined();
  });

  it("loads the committed scene once for a toolbar context without the scene projection", async () => {
    const { context, createRun, submit } = fixture();
    const command = STUDY_RUNTIME_COMMANDS.find((c) => c.id === "study.run")!;
    const read = vi.fn().mockResolvedValue(scene);
    const toolbar = { ...context,
      resourceData: { [SESSION_STATUS_RESOURCE_KEY]: context.resourceData?.[SESSION_STATUS_RESOURCE_KEY] },
      api: { ...context.api, model: { scene: read } } as unknown as CommandContext["api"],
    };
    await Promise.all([command.run(toolbar), command.run(toolbar)]);
    expect(read).toHaveBeenCalledOnce();
    expect(createRun).toHaveBeenCalledOnce();
    expect(createRun.mock.calls[0][1].current_study).toMatchObject({ session_id: sessionId, scene_revision: 12 });
    expect(submit).not.toHaveBeenCalled();
  });

  it("uses the study.run command from the ribbon and menu, once for concurrent actions", async () => {
    const { context, createRun, submit, policy } = fixture();
    const command = STUDY_RUNTIME_COMMANDS.find(c => c.id === "study.run")!;
    const responses = await Promise.all([
      command.run(context), command.run({ ...context, source: "ribbon" }),
    ]);
    expect(responses).toMatchObject([{ status: "completed" }, { status: "completed" }]);
    expect(createRun).toHaveBeenCalledTimes(1);
    const [handle, payload] = createRun.mock.calls[0];
    expect(handle).toBe("handle");
    expect(payload).toMatchObject({
      workspace_project_id: sessionId, project_id: 38, expected_policy: policy,
      current_study: { session_id: sessionId, scene_revision: 12, request_id: expect.stringMatching(/^[a-f0-9-]{36}$/) },
    });
    expect(payload).not.toHaveProperty("stages");
    expect(submit).not.toHaveBeenCalled();
  });

  it("runs a shared allocation without a PCSS project", async () => {
    const { context, createRun, state, policy: globalPolicy } = fixture();
    const shared = { ...setStudyRouting(globalPolicy, "pcss", "pcss_runner", [], sessionId),
      runner_id: "runner-personal", pcss_defaults: { ...globalPolicy.pcss_defaults, project_id: undefined } };
    state.mockResolvedValue({ policy: globalPolicy, session_policies: { [sessionId]: shared },
      auth_preflight: { signed_in: true }, reservations: [], runs: [] });
    expect(await routeStudyCompute(context, input)).toMatchObject({ status: "completed" });
    const payload = createRun.mock.calls[0][1];
    expect(payload).not.toHaveProperty("project_id");
    expect(payload).not.toHaveProperty("reservation_id");
    expect(payload.expected_policy).toEqual(shared);
  });

  it("routes a session policy to its attached shared runner without creating a reservation", async () => {
    const { context, createRun, state, policy: globalPolicy } = fixture();
    const shared = {
      ...setStudyRouting(globalPolicy, "pcss", "pcss_runner", [], sessionId),
      runner_id: "runner-a",
      pcss_defaults: { ...globalPolicy.pcss_defaults, project_id: 38, num_cpus: 8, memory_gb: 16 },
    };
    state.mockResolvedValue({
      policy: globalPolicy,
      session_policies: { [sessionId]: shared },
      auth_preflight: { signed_in: true }, reservations: [], runs: [],
    });

    expect(await routeStudyCompute(context, input)).toMatchObject({ status: "completed" });
    expect(createRun).toHaveBeenCalledOnce();
    expect(createRun.mock.calls[0][1]).toMatchObject({
      project_id: 38,
      workspace_project_id: sessionId,
      expected_policy: shared,
    });
    expect(createRun.mock.calls[0][1]).not.toHaveProperty("reservation_id");
  });

  it.each([
    { num_cpus: 9, memory_gb: 24 },
    { num_cpus: 10, memory_gb: 23 },
  ])("blocks new on-demand PCSS compute below the resource minimum %#", async resources => {
    const { context, createRun, state, policy } = fixture();
    state.mockResolvedValueOnce({
      policy: { ...policy, pcss_defaults: { ...policy.pcss_defaults, ...resources } },
      auth_preflight: { signed_in: true },
      reservations: [],
      runs: [],
    });

    expect(await routeStudyCompute(context, input)).toMatchObject({
      status: "failed",
      message: expect.stringContaining("10 CPU cores and 24 GB RAM"),
    });
    expect(createRun).not.toHaveBeenCalled();
  });

  it("does not inherit a concurrent local decision when MPI must prepare the mesh", async () => {
    const { context, state, local, createRun } = fixture();
    state.mockResolvedValueOnce({ policy: local, auth_preflight: { signed_in: true }, reservations: [], runs: [] });
    const [normal, mpi] = await Promise.all([
      routeStudyCompute(context, input),
      routeStudyCompute(context, { ...input, requireMpiMesh: true }),
    ]);
    expect(normal).toBeNull();
    expect(mpi).toMatchObject({ status: "failed" });
    expect(state).toHaveBeenCalledOnce();
    expect(createRun).not.toHaveBeenCalled();
  });

  it("lets only authenticated CPU MPI prepare the missing FEM mesh and rechecks the route", async () => {
    const { context, createRun, state, policy, submit, local } = fixture();
    const command = STUDY_RUNTIME_COMMANDS.find((c) => c.id === "study.run")!;
    const mpi = { ...policy, pcss_defaults: { ...policy.pcss_defaults, project_id: undefined,
      partition: "standard" as const, requested_device: "cpu" as const, num_cpus: 6, memory_gb: 24,
      cpu_mpi: { mode: "pcss_per_compute" as const, nodes: 5, ranks_per_node: 1, fabric: "infiniband_required" as const } } };
    const reason = "Build a current shared-domain mesh before running.";
    const check = { id: "discretization", state: "blocked", target_resource: "meshing/builds/current", reason };
    const readiness = { scene_revision: 12, ready_to_run: false, blockers: [reason], checks: [check] };
    const pipeline = [{ id: "size", status: "failed" }, { id: "mesh", status: "pending" }];
    const scope = { ...context, resourceData: {
      ...context.resourceData,
      [MESHING_BUILDS_CURRENT_PATH]: { active_build: null, mesh_pipeline_status: pipeline },
      [SIMULATION_SOLVER_STATUS_PATH]: { runtime_state: "idle" },
      [MODEL_READINESS_PATH]: readiness,
      [MODEL_SCENE_PATH]: { revision: 12, study: { stages: [{ kind: "run", stage_id: "t1" }] } },
    } };
    expect(command.disabledReason?.(scope)).toBe(reason);
    const remote = { policy: mpi, auth_preflight: { signed_in: true }, reservations: [], runs: [] };
    const selectMpi = async () => {
      state.mockResolvedValueOnce(remote);
      updateStoreEntry(context.api!.microLab.remoteEngine, { handle: "handle", state: await state() });
    };
    await selectMpi();
    expect(command.disabledReason?.(scope)).toBeNull();
    pipeline[0].status = "running";
    expect(command.disabledReason?.(scope)).toBe("A mesh build is still running.");
    pipeline[0].status = "failed";
    auth.handle = "other";
    expect(command.disabledReason?.(scope)).toBe(reason);
    auth.handle = "handle";
    check.target_resource = "model/study";
    expect(command.disabledReason?.(scope)).toBe(reason);
    check.target_resource = "meshing/builds/current";
    readiness.blockers.push("Missing material");
    expect(command.isEnabled?.(scope)).toBe(false);
    readiness.blockers.pop();
    await selectMpi();
    state.mockResolvedValueOnce({ ...remote, policy: local });
    expect(await command.run(scope)).toMatchObject({ status: "failed" });
    await selectMpi();
    state.mockResolvedValueOnce({ ...remote, policy });
    expect(await command.run(scope)).toMatchObject({ status: "failed" });
    expect(createRun).not.toHaveBeenCalled();
    expect(submit).not.toHaveBeenCalled();
    await selectMpi();
    state.mockResolvedValueOnce(remote);
    expect(await command.run(scope)).toMatchObject({ status: "completed" });
    expect(createRun).toHaveBeenCalledOnce();
  });

  it("submits a six-CPU-per-node MPI study through current_study", async () => {
    const { context, createRun, state, policy, submit } = fixture();
    const mpi = { ...policy, pcss_defaults: { ...policy.pcss_defaults, project_id: undefined,
      partition: "standard" as const, requested_device: "cpu" as const, num_cpus: 6, memory_gb: 24,
      cpu_mpi: { mode: "pcss_per_compute" as const, nodes: 5, ranks_per_node: 1, fabric: "infiniband_required" as const } } };
    state.mockResolvedValueOnce({ policy: mpi, auth_preflight: { signed_in: true }, reservations: [], runs: [] });
    const single = { ...input, scene: { revision: 12, study: { stages: [{ kind: "run", stage_id: "t1" }] } } };
    expect(await routeStudyCompute(context, single)).toMatchObject({ status: "completed" });
    expect(createRun.mock.calls[0][1]).toMatchObject({
      current_study: { session_id: sessionId, scene_revision: 12 }, expected_policy: mpi,
    });
    expect(submit).not.toHaveBeenCalled();
  });

  it.each(["pcss_per_compute", "pcss_reserved", "pcss_runner", "headless", "remote-controlled", "remote", "pool"] as const)(
    "submits a linear Run sequence through %s MPI as one study", async mode => {
      const { context, createRun, state, policy, submit } = fixture();
      const projectId = ["headless", "remote-controlled", "remote", "pool"].includes(mode) ? 38 : undefined;
      const mpi = { ...policy, pcss_defaults: { ...policy.pcss_defaults, project_id: projectId,
        partition: "standard" as const, requested_device: "cpu" as const, num_cpus: 6, memory_gb: 24,
        cpu_mpi: { mode, nodes: 5, ranks_per_node: 1, fabric: "infiniband_required" as const } } };
      state.mockResolvedValueOnce({ policy: mpi, auth_preflight: { signed_in: true }, reservations: [], runs: [] });
      const linear = { ...input, scene: { revision: 12, study: { study_pipeline: { nodes: [
        { node_kind: "primitive", id: "first", stage_kind: "run", payload: { until_seconds: 1 } },
        { node_kind: "primitive", id: "second", stage_kind: "run", payload: { until_seconds: 2 } },
      ] } } } };
      expect(await routeStudyCompute(context, linear)).toMatchObject({ status: "completed" });
      expect(createRun).toHaveBeenCalledOnce();
      expect(createRun.mock.calls[0][1]).toMatchObject({ expected_policy: mpi,
        current_study: { session_id: sessionId, scene_revision: 12 } });
      expect(submit).not.toHaveBeenCalled();
    },
  );

  it("rejects a non-Run MPI study after a scene change", async () => {
    const { context, createRun, state, policy } = fixture();
    const mpi = { ...policy, pcss_defaults: { ...policy.pcss_defaults, project_id: undefined,
      partition: "standard" as const, requested_device: "cpu" as const, num_cpus: 6, memory_gb: 24,
      cpu_mpi: { mode: "pcss_per_compute" as const, nodes: 5, ranks_per_node: 1, fabric: "infiniband_required" as const } } };
    state.mockResolvedValueOnce({ policy: mpi, auth_preflight: { signed_in: true }, reservations: [], runs: [] });
    expect(await routeStudyCompute(context, input)).toMatchObject({
      status: "failed", message: expect.stringContaining("linear sequence of Run stages"),
    });
    expect(createRun).not.toHaveBeenCalled();
  });

  it.each([
    { per_compute_time_limit: "01:00:30" },
    { output_directory: "/custom/results" },
    { project_id: 38 },
  ])("rejects incompatible MPI settings before submission %#", async overrides => {
    const { context, createRun, state, policy } = fixture();
    const mpi = { ...policy, pcss_defaults: { ...policy.pcss_defaults, project_id: undefined,
      partition: "standard" as const, requested_device: "cpu" as const, num_cpus: 6, memory_gb: 24,
      cpu_mpi: { mode: "pcss_per_compute" as const, nodes: 5, ranks_per_node: 1, fabric: "infiniband_required" as const },
      ...overrides } };
    state.mockResolvedValueOnce({ policy: mpi, auth_preflight: { signed_in: true }, reservations: [], runs: [] });
    expect(await routeStudyCompute(context, input)).toMatchObject({ status: "failed" });
    expect(createRun).not.toHaveBeenCalled();
  });

  it("does not route without a selected shared runner or when PCSS stages mix targets", async () => {
    const { context, createRun, state, policy } = fixture();
    const shared = setStudyRouting(policy, "pcss", "pcss_runner", [], sessionId);
    state.mockResolvedValueOnce({
      policy, session_policies: { [sessionId]: shared }, auth_preflight: { signed_in: true },
      reservations: [], runs: [],
    });
    expect(await routeStudyCompute(context, input)).toMatchObject({ status: "failed" });
    expect(createRun).not.toHaveBeenCalled();

    const mixed = {
      ...shared,
      stage_overrides: { r1: "pcss_runner", t1: "pcss_per_compute" },
      stage_override_session_id: sessionId,
      runner_id: "runner-a",
    };
    state.mockResolvedValueOnce({
      policy, session_policies: { [sessionId]: mixed }, auth_preflight: { signed_in: true },
      reservations: [], runs: [],
    });
    expect(await routeStudyCompute(context, input)).toMatchObject({ status: "failed" });
    expect(createRun).not.toHaveBeenCalled();
  });

  it("accepts continuation only from a completed run on this session and runner", async () => {
    const { context, createRun, state, policy } = fixture();
    const shared = {
      ...setStudyRouting(policy, "pcss", "pcss_runner", [], sessionId),
      runner_id: "runner-a",
      continue_run_id: "previous-a",
      pcss_defaults: { ...policy.pcss_defaults, project_id: 38 },
    };
    const previous = {
      run_id: "previous-a", status: "completed", workspace_project_id: sessionId,
      runner_id: "runner-a",
    };
    state.mockResolvedValueOnce({
      policy, session_policies: { [sessionId]: shared }, auth_preflight: { signed_in: true },
      reservations: [], runs: [{ ...previous, runner_id: "another-runner" }],
    });
    expect(await routeStudyCompute(context, input)).toMatchObject({ status: "failed" });
    expect(createRun).not.toHaveBeenCalled();

    state.mockResolvedValueOnce({
      policy, session_policies: { [sessionId]: shared }, auth_preflight: { signed_in: true },
      reservations: [], runs: [previous],
    });
    expect(await routeStudyCompute(context, input)).toMatchObject({ status: "completed" });
    expect(createRun.mock.calls[0][1]).toMatchObject({ expected_policy: shared });
  });

  it("refuses dispatch while this session is locked to another MicroLab account", async () => {
    const { context, createRun, state, local } = fixture();
    state.mockResolvedValueOnce({
      policy: local,
      locked_sessions: [sessionId],
      auth_preflight: { signed_in: true },
      reservations: [],
      runs: [],
    });

    expect(await routeStudyCompute(context, input)).toMatchObject({
      status: "failed",
      message: expect.stringContaining("Reconnect that account"),
    });
    expect(createRun).not.toHaveBeenCalled();
  });

  it("requires continuation to start at a shared-runner stage", async () => {
    const { context, createRun, state, policy } = fixture();
    const shared = {
      ...setStudyRouting(policy, "hybrid", "pcss_runner", [
        { stage_id: "r1", label: "Relax", stage_kind: "relax", enabled: true, grouped: false, macro: false },
        { stage_id: "t1", label: "Run", stage_kind: "run", enabled: true, grouped: false, macro: false },
      ], sessionId, new Set(["r1"])),
      runner_id: "runner-a",
      continue_run_id: "previous-a",
      pcss_defaults: { ...policy.pcss_defaults, project_id: 38 },
    };
    const previous = {
      run_id: "previous-a", status: "completed", workspace_project_id: sessionId,
      runner_id: "runner-a",
    };
    state.mockResolvedValueOnce({
      policy,
      session_policies: { [sessionId]: shared },
      auth_preflight: { signed_in: true },
      reservations: [],
      runs: [previous],
    });

    expect(await routeStudyCompute(context, input)).toMatchObject({
      status: "failed",
      message: expect.stringContaining("first study stage"),
    });
    expect(createRun).not.toHaveBeenCalled();
  });

  it("does not nest remote sessions, contact a disabled module, or redirect local studies", async () => {
    const { context, createRun, state, local } = fixture();
    auth.enabled = false;
    expect(await routeStudyCompute(context,input)).toBeNull();
    auth.enabled = true;
    auth.remote = true;
    expect(await routeStudyCompute(context,input)).toBeNull();
    expect(state).not.toHaveBeenCalled();
    auth.remote = false;
    state.mockResolvedValue({ policy: local, runs: [] });
    expect(await routeStudyCompute(context,input)).toBeNull();
    expect(createRun).not.toHaveBeenCalled();
  });

  it.each(["resume_or_stop", "confirm_stop"])("blocks a second allocation while an earlier attempt needs %s", async recovery => {
    const { context, createRun, state, policy } = fixture();
    state.mockResolvedValueOnce({
      policy, auth_preflight: { signed_in: true },
      runs: [{ workspace_project_id: sessionId, status: "failed", recovery }],
    });
    expect(await routeStudyCompute(context, input)).toMatchObject({
      status: "failed", message: expect.stringContaining("previous MicroLab task"),
    });
    expect(createRun).not.toHaveBeenCalled();
  });

  it("requires login, a project, a unique compatible reservation and the original workspace", async () => {
    const { context, createRun, state, policy } = fixture();
    auth.handle = null;
    expect(await routeStudyCompute(context,input)).toMatchObject({ status: "failed" });
    auth.handle = "handle";
    const snapshot = { runs: [], reservations: [], auth_preflight: { signed_in: true } };
    state.mockResolvedValueOnce({ ...snapshot, policy: { ...policy, pcss_defaults: {} } });
    expect(await routeStudyCompute(context,input)).toMatchObject({ status: "failed" });
    state.mockResolvedValueOnce({ ...snapshot, policy: setStudyRouting(policy,"pcss","pcss_reserved",[]) });
    expect(await routeStudyCompute(context,input)).toMatchObject({ status: "failed" });
    const check = vi.fn().mockReturnValueOnce(true).mockReturnValue(false);
    expect(await routeStudyCompute({ ...context, isCurrentSessionScope: check }, input))
      .toMatchObject({ status: "cancelled" });
    expect(createRun).not.toHaveBeenCalled();
  });

  it("prefers an explicitly attached lease and never substitutes different resources", () => {
    const { policy } = fixture();
    const p = policy.pcss_defaults;
    const lease = {
      ...p, task_id: 47, reservation_id: "direct", status: "ready", ready_at_ms: 10,
      attached_workspace_project_id: sessionId,
    } as Parameters<typeof eligibleReservations>[1][number];
    const other = { ...lease, reservation_id: "shared", attached_workspace_project_id: "other" };
    const mismatch = { ...lease, memory_gb: p.memory_gb + 1 };
    const tooSmall = { ...lease, num_cpus: p.num_cpus - 1 };
    expect(eligibleReservations(policy, [mismatch, tooSmall], sessionId)).toEqual([]);
    expect(eligibleReservations(policy, [other, lease], sessionId)).toEqual([lease]);
  });

  it("reuses A's unconfirmed request after B submitted to the same runner", async () => {
    const { context, createRun, state, policy } = fixture();
    const runner = { ...policy, default_target: "pcss_runner", runner_id: "runner",
      stage_kind_routes: { relax: "pcss_runner", run: "pcss_runner" } };
    state.mockResolvedValue({
      policy, auth_preflight: { signed_in: true }, reservations: [], runs: [],
      session_policies: { [sessionId]: runner, "session-b": { ...runner, stage_override_session_id: "session-b" } },
    });
    createRun.mockRejectedValueOnce(new Error("lost reply"));
    expect(await routeStudyCompute(context, input)).toMatchObject({ status: "failed" });
    expect(await routeStudyCompute(context, { ...input, sessionId: "session-b" })).toMatchObject({ status: "completed" });
    expect(await routeStudyCompute(context, input)).toMatchObject({ status: "completed" });
    const [a, b, retry] = createRun.mock.calls.map(([, request]) => request.current_study.request_id);
    expect(b).not.toBe(a);
    expect(retry).toBe(a);
  });

  it("reconciles an unknown submission without changing the request ID", async () => {
    const { context, createRun, state, policy } = fixture();
    createRun.mockRejectedValueOnce(new Error("lost reply"));
    expect(await routeStudyCompute(context,input)).toMatchObject({ status: "failed" });
    expect(await routeStudyCompute(context,input)).toMatchObject({ status: "completed" });
    expect(createRun.mock.calls[1][1].current_study.request_id).toBe(createRun.mock.calls[0][1].current_study.request_id);
    state.mockResolvedValueOnce({ policy, runs: [{ workspace_project_id: sessionId, status: "cancelling" }] });
    expect(await routeStudyCompute(context,input)).toMatchObject({ status: "failed" });
    expect(createRun).toHaveBeenCalledTimes(2);
  });
});
