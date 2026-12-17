import { beforeEach, describe, expect, it, vi } from "vitest";

import { MODEL_SCENE_PATH } from "@/kernel/api/apiPaths";
import { findShortcutCommand } from "@/kernel/commands/commandShortcuts";
import type { CommandContext } from "@/kernel/commands/commandTypes";
import { createDefaultRemoteEnginePolicy, setStudyRouting } from "@/kernel/layout/compute-engine/computeEngineModel";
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
    source: "shortcut",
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

  it("loads the committed scene once for a real toolbar or F5 context without the scene projection", async () => {
    const { context, createRun, submit } = fixture();
    const command = findShortcutCommand(STUDY_RUNTIME_COMMANDS, { key: "F5" });
    expect(command?.id).toBe("study.run");
    const read = vi.fn().mockResolvedValue(scene);
    const toolbar = { ...context,
      resourceData: { [SESSION_STATUS_RESOURCE_KEY]: context.resourceData?.[SESSION_STATUS_RESOURCE_KEY] },
      api: { ...context.api, model: { scene: read } } as unknown as CommandContext["api"],
    };
    await Promise.all([command!.run(toolbar), command!.run(toolbar)]);
    expect(read).toHaveBeenCalledOnce();
    expect(createRun).toHaveBeenCalledOnce();
    expect(createRun.mock.calls[0][1].current_study).toMatchObject({ session_id: sessionId, scene_revision: 12 });
    expect(submit).not.toHaveBeenCalled();
  });

  it("uses the study.run command from the ribbon and F5, once for concurrent actions", async () => {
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
      status: "failed", message: expect.stringContaining("previous PCSS task"),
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
