import type { ModelReadinessResource, RemoteEnginePolicy, ReservedEngineLease } from "@/kernel/api/apiTypes";
import type { CommandContext, CommandResult } from "@/kernel/commands/commandTypes";
import { matchesAllocation, mpiComputeSettingsProblem } from "@/kernel/layout/compute-engine/allocationRules";
import { requestComputeEngineDialogOpen } from "@/kernel/layout/compute-engine/computeEngineDialogRequest";
import {
  extractStudyDagStages, extractStudySweepLoopsFromScene, forSession, studyTargets,
} from "@/kernel/layout/compute-engine/computeEngineModel";
import { microLabModule } from "@/kernel/remote/microLabModule";
import { remoteBackends } from "@/kernel/remote/remoteBackends";
import { getStoreEntry, isEngineRunActive, publishEngineRun, updateStoreEntry } from "@/kernel/resources/computeEngineStore";
import { getMicroLabSessionHandle } from "@/kernel/resources/useMicroLabSession";
import { PCSS_MINIMUM_MEMORY_GB, PCSS_MINIMUM_NUM_CPUS } from "@/shared/compute/pcssResourceLimits";

import { isRemoteBackend } from "./runtimeContext";

interface StudyInput {
  sessionId?: string;
  requireMpiMesh?: boolean;
  revision: number | null;
  scene: unknown;
  loadScene?: () => Promise<{ scene: unknown; revision: number | null }>;
}

const launches = new WeakMap<object, Map<string, Promise<CommandResult | null>>>();
type Submission = { key: string; id: string };
const lastIntents = new WeakMap<object, Map<string, Submission>>();

export function canRouteStudy(context: Pick<CommandContext, "runtimeContext">): boolean {
  const snapshot = context.runtimeContext?.getSnapshot();
  return microLabModule.getSnapshot() && !remoteBackends.getSnapshot().activeRemoteId &&
    (!snapshot || !isRemoteBackend(snapshot));
}

// The spatial MPI bridge materializes the FEM mesh from the committed
// scene. Other readiness checks, including a missing FDM grid, still apply.
export function mpiPreparesStudyMesh(
  context: CommandContext, sessionId: string | undefined, readiness: ModelReadinessResource,
): boolean {
  const microLab = context.api?.microLab;
  const api = microLab?.remoteEngine;
  if (!api || !sessionId || !canRouteStudy(context) || readiness.blockers.length !== 1) return false;
  const incomplete = (readiness.checks ?? []).filter(check => check.state !== "complete");
  if (incomplete.length !== 1 || incomplete[0].id !== "discretization" ||
      incomplete[0].target_resource !== "meshing/builds/current" ||
      incomplete[0].reason !== readiness.blockers[0]) return false;
  const { handle, state, loadError } = getStoreEntry(api).snapshot;
  if (!state?.auth_preflight.signed_in || loadError || !handle || getMicroLabSessionHandle(microLab) !== handle ||
      state.locked_sessions?.includes(sessionId)) return false;
  const policy = state.session_policies?.[sessionId] ?? forSession(state.policy, sessionId);
  return policy.default_target === "pcss_per_compute" && !!policy.pcss_defaults.cpu_mpi &&
    !mpiComputeSettingsProblem(policy.pcss_defaults, "pcss_per_compute");
}

export function eligibleReservations(
  policy: RemoteEnginePolicy, leases: readonly ReservedEngineLease[], sessionId?: string,
): ReservedEngineLease[] {
  const p = policy.pcss_defaults;
  const eligible = leases.filter(r =>
    (r.status === "ready" || r.status === "detached") &&
    r.task_id != null && r.ready_at_ms != null &&
    matchesAllocation(r, p, Date.now(), sessionId));
  const attached = eligible.filter(r => sessionId && r.attached_workspace_project_id === sessionId);
  return attached.length ? attached : eligible;
}

function settings(message: string): CommandResult {
  requestComputeEngineDialogOpen(message);
  return { status: "failed", message };
}

// null is exclusively the normal interactive local Compute path.
export async function routeStudyCompute(
  context: CommandContext, input: StudyInput,
): Promise<CommandResult | null> {
  const microLab = context.api?.microLab;
  const api = microLab?.remoteEngine;
  const unavailable = () => settings("The CPU MPI route changed. Review Compute Engine or build the local mesh.");
  if (!api || !canRouteStudy(context)) return input.requireMpiMesh ? unavailable() : null;
  const sessionId = input.sessionId || context.api?.getActiveSessionId?.() || "";
  const previous = launches.get(api) ?? new Map<string, Promise<CommandResult | null>>();
  const inflight = previous.get(sessionId);
  if (inflight) {
    const decision = await inflight;
    // The earlier click may have had a valid local mesh.
    return decision === null && input.requireMpiMesh ? unavailable() : decision;
  }
  const handle = getMicroLabSessionHandle(microLab);
  const stale = () =>
    context.signal?.aborted || context.isCurrentSessionScope?.() === false ||
    !canRouteStudy(context) || getMicroLabSessionHandle(microLab) !== handle;
  const launch = async (): Promise<CommandResult | null> => {
    try {
      if (stale()) return { status: "cancelled" };
      const state = await api.state(handle ?? undefined, context.signal);
      if (stale()) return { status: "cancelled" };
      updateStoreEntry(api, { state, handle });
      if (state.locked_sessions?.includes(sessionId)) {
        return settings("This session is attached to a shared runner under another or signed-out MicroLab account. Reconnect that account in HOME → Settings before computing.");
      }
      if (state.runs.some(run => run.workspace_project_id === sessionId && run.recovery)) {
        return settings("Resume or stop the previous MicroLab task before starting a new run.");
      }
      if (state.runs.some(run => run.workspace_project_id === sessionId && isEngineRunActive(run.status))) {
        return settings("This study is already running. Follow its progress in Compute Engine.");
      }
      const policy = state.session_policies?.[sessionId] ?? forSession(state.policy, sessionId);
      const allLocal = [policy.default_target, ...Object.values(policy.stage_kind_routes),
        ...Object.values(policy.stage_overrides)].every(t => t === "local");
      if (input.requireMpiMesh && (!policy.pcss_defaults.cpu_mpi || policy.default_target !== "pcss_per_compute")) {
        return unavailable();
      }
      if (allLocal) return null;
      // Toolbar and shortcut contexts carry session status but omit the full
      // scene. Read it only on a potentially remote Compute, using that scope.
      const current = input.scene == null && input.loadScene ? await input.loadScene() : input;
      if (stale()) return { status: "cancelled" };
      const revision = current.revision;
      if (!sessionId || revision == null) return settings("Wait for the current study to load.");
      const stages = extractStudyDagStages(current.scene);
      const targets = studyTargets(policy, stages);
      if (!targets.length) return settings("Load the current study before computing on MicroLab.");
      if (targets.every(target => target === "local")) return input.requireMpiMesh ? unavailable() : null;
      const remoteTargets = new Set(targets.filter(target => target !== "local"));
      if (remoteTargets.has("pcss_runner") && remoteTargets.size !== 1) {
        return settings("A study using a shared runner must route all MicroLab stages through that runner.");
      }
      const mpi = policy.pcss_defaults.cpu_mpi;
      if (mpi) {
        if (policy.default_target !== "pcss_per_compute" || policy.runner_id || policy.continue_run_id ||
            Object.keys(policy.stage_overrides).length || targets.some(target => target !== "pcss_per_compute"))
          return settings("CPU MPI requires the entire study to use its MicroLab MPI route.");
        const problem = mpiComputeSettingsProblem(policy.pcss_defaults, "pcss_per_compute");
        if (problem) return settings(problem);
        if (stages.length !== 1 || stages[0].stage_kind !== "run" || stages[0].grouped || stages[0].macro ||
            extractStudySweepLoopsFromScene(current.scene).length)
          return settings("CPU MPI currently requires one ungrouped Run stage. Multi-stage studies and sweeps need additional support.");
      }
      if (!mpi && remoteTargets.has("pcss_per_compute") &&
        (!Number.isInteger(policy.pcss_defaults.num_cpus) || policy.pcss_defaults.num_cpus < PCSS_MINIMUM_NUM_CPUS ||
          !Number.isInteger(policy.pcss_defaults.memory_gb) || policy.pcss_defaults.memory_gb < PCSS_MINIMUM_MEMORY_GB)) {
        return settings(`New on-demand MicroLab allocations require at least ${PCSS_MINIMUM_NUM_CPUS} CPU cores and ${PCSS_MINIMUM_MEMORY_GB} GB RAM. Update the resources in Compute Engine first.`);
      }
      if (!handle || !state.auth_preflight.signed_in) return settings("Sign in to MicroLab before starting a remote calculation.");
      const projectId = policy.pcss_defaults.project_id;
      if (projectId != null && (!Number.isSafeInteger(projectId) || projectId < 1)) {
        return settings("The saved MicroLab project is invalid. Review Compute Engine settings.");
      }
      let reservationId: string | undefined;
      if (remoteTargets.has("pcss_runner") && !policy.runner_id) {
        return settings("Choose an active shared runner in Compute Engine before computing.");
      }
      const continuation = policy.continue_run_id;
      if (continuation) {
        if (!policy.runner_id || !remoteTargets.has("pcss_runner")) {
          return settings("Select a shared runner before continuing a previous result.");
        }
        if (targets[0] !== "pcss_runner") {
          return settings("A previous result can be continued only when the first study stage uses the shared runner.");
        }
        const previous = state.runs.find(run => run.run_id === continuation);
        if (!previous || previous.status !== "completed" ||
            previous.workspace_project_id !== sessionId || previous.runner_id !== policy.runner_id) {
          return settings("The selected result is no longer available for this study and runner.");
        }
      }
      if (targets.includes("pcss_reserved")) {
        const leases = eligibleReservations(policy, state.reservations, sessionId);
        if (leases.length !== 1) return settings(leases.length
          ? "More than one reservation matches this study. Attach just one or use On demand."
          : "Wait for a matching reservation or choose On demand.");
        reservationId = leases[0].reservation_id;
      }

      const key = JSON.stringify([handle, sessionId, revision, policy, reservationId]);
      // A lost response in A must keep the original id even while B uses the same runner.
      const intents = lastIntents.get(api) ?? new Map<string, Submission>();
      const pending = intents.get(sessionId);
      const requestId = pending?.key === key && !state.runs.some(r => r.run_id === pending.id)
        ? pending.id : crypto.randomUUID();
      intents.set(sessionId, { key, id: requestId });
      lastIntents.set(api, intents);
      const detail = await api.createRun(handle, {
        name: "Study · revision " + revision,
        ...(projectId == null ? {} : { project_id: projectId }),
        workspace_project_id: sessionId,
        ...(reservationId ? { reservation_id: reservationId } : {}),
        current_study: { session_id: sessionId, scene_revision: revision, request_id: requestId },
        expected_policy: policy,
      }, context.signal);
      if (intents.get(sessionId)?.id === requestId) intents.delete(sessionId);
      if (stale()) return { status: "cancelled" };
      publishEngineRun(api, handle, state, detail);
      return { status: "completed", message: "Study submitted. Follow progress in Compute Engine." };
    } catch (error) {
      if (stale()) return { status: "cancelled" };
      return settings(error instanceof Error ? error.message : "Could not confirm submission. Check Compute Engine.");
    }
  };
  const submission = launch();
  launches.set(api, previous);
  previous.set(sessionId, submission);
  try { return await submission; }
  finally { previous.delete(sessionId); }
}
