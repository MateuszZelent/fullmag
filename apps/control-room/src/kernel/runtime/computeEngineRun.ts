import type { RemoteEnginePolicy, ReservedEngineLease } from "@/kernel/api/apiTypes";
import type { CommandContext, CommandResult } from "@/kernel/commands/commandTypes";
import { requestComputeEngineDialogOpen } from "@/kernel/layout/compute-engine/computeEngineDialogRequest";
import {
  extractStudyDagStages, forSession, studyTargets,
} from "@/kernel/layout/compute-engine/computeEngineModel";
import { microLabModule } from "@/kernel/remote/microLabModule";
import { remoteBackends } from "@/kernel/remote/remoteBackends";
import { isEngineRunActive, publishEngineRun, updateStoreEntry } from "@/kernel/resources/computeEngineStore";
import { getMicroLabSessionHandle } from "@/kernel/resources/useMicroLabSession";

import { isRemoteBackend } from "./runtimeContext";

interface StudyInput {
  sessionId?: string;
  revision: number | null;
  scene: unknown;
  loadScene?: () => Promise<{ scene: unknown; revision: number | null }>;
}

const launches = new WeakMap<object, Map<string, Promise<CommandResult | null>>>();
const lastIntents = new WeakMap<object, { key: string; id: string }>();

export function canRouteStudy(context: Pick<CommandContext, "runtimeContext">): boolean {
  const snapshot = context.runtimeContext?.getSnapshot();
  return microLabModule.getSnapshot() && !remoteBackends.getSnapshot().activeRemoteId &&
    (!snapshot || !isRemoteBackend(snapshot));
}

export function eligibleReservations(
  policy: RemoteEnginePolicy, leases: readonly ReservedEngineLease[], sessionId?: string,
): ReservedEngineLease[] {
  const p = policy.pcss_defaults;
  const eligible = leases.filter(r =>
    (r.status === "ready" || r.status === "detached") &&
    r.task_id != null && r.ready_at_ms != null &&
    r.project_id === p.project_id && r.partition === p.partition &&
    r.requested_device === p.requested_device &&
    r.num_cpus === p.num_cpus && r.memory_gb === p.memory_gb &&
    (r.expires_at_ms == null || r.expires_at_ms > Date.now()) &&
    (p.share_reservation_across_projects || r.attached_workspace_project_id === sessionId));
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
  if (!api || !canRouteStudy(context)) return null;
  const sessionId = input.sessionId || context.api?.getActiveSessionId?.() || "";
  const previous = launches.get(api) ?? new Map<string, Promise<CommandResult | null>>();
  const inflight = previous.get(sessionId);
  if (inflight) return inflight;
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
      if (state.runs.some(run => run.workspace_project_id === sessionId && isEngineRunActive(run.status))) {
        return settings("This study is already running. Follow its progress in Compute Engine.");
      }
      const policy = forSession(state.policy, sessionId);
      const allLocal = [policy.default_target, ...Object.values(policy.stage_kind_routes),
        ...Object.values(policy.stage_overrides)].every(t => t === "local");
      if (allLocal) return null;
      // Toolbar and shortcut contexts carry session status but omit the full
      // scene. Read it only on a potentially remote Compute, using that scope.
      const current = input.scene == null && input.loadScene ? await input.loadScene() : input;
      if (stale()) return { status: "cancelled" };
      const revision = current.revision;
      if (!sessionId || revision == null) return settings("Wait for the current study to load.");
      const stages = extractStudyDagStages(current.scene);
      const targets = studyTargets(policy, stages);
      if (!targets.length) return settings("Load the current study before computing on PCSS.");
      if (targets.every(target => target === "local")) return null;
      if (!handle || !state.auth_preflight.signed_in) return settings("Sign in to MicroLab before computing on PCSS.");
      const projectId = policy.pcss_defaults.project_id;
      if (!projectId) return settings("Choose a MicroLab project in Compute Engine.");
      let reservationId: string | undefined;
      if (targets.includes("pcss_reserved")) {
        const leases = eligibleReservations(policy, state.reservations, sessionId);
        if (leases.length !== 1) return settings(leases.length
          ? "More than one reservation matches this study. Attach just one or use On demand."
          : "Wait for a matching reservation or choose On demand.");
        reservationId = leases[0].reservation_id;
      }

      const key = JSON.stringify([handle, sessionId, revision, policy, reservationId]);
      const pending = lastIntents.get(api);
      const requestId = pending?.key === key && !state.runs.some(r => r.run_id === pending.id)
        ? pending.id : crypto.randomUUID();
      lastIntents.set(api, { key, id: requestId });
      const detail = await api.createRun(handle, {
        name: "Study · revision " + revision,
        project_id: projectId,
        workspace_project_id: sessionId,
        reservation_id: reservationId,
        current_study: { session_id: sessionId, scene_revision: revision, request_id: requestId },
        expected_policy: state.policy,
      }, context.signal);
      if (lastIntents.get(api)?.id === requestId) lastIntents.delete(api);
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
