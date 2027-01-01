"use client";

import { microLabMessage } from "@/kernel/remote/microLabDisplay";
import { Check, ChevronRight, Monitor, Network, Server, X } from "lucide-react";
import { useEffect, useId, useRef, useState } from "react";

import type { HybridRunSummary, PcssEngineDefaults, RemoteEnginePolicy } from "@/kernel/api/apiTypes";
import { canAttachRunner, runnerImageIdentity, type RunnerSummary } from "@/kernel/api/microLabRunners";
import { useKernel } from "@/kernel/KernelContext";
import { useMicroLabRunners } from "@/kernel/resources/useMicroLabRunners";
import { useSceneResource } from "@/kernel/resources/geometryLifecycleResources";
import { useRemoteEngine } from "@/kernel/resources/useRemoteEngine";
import { useSessionResourceIdentity } from "@/kernel/resources/useSessionStatus";
import { Button } from "@/shared/ui/Button";
import {
  Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle,
} from "@/shared/ui/Dialog";

import { ComputeActivity, Reservations } from "./ComputeActivity";
import { allocationProblem, matchesAllocation, studyMpiProblem, studyResources, withStudyMpiDefaults } from "./allocationRules";
import { matchIdleRunner } from "./matchIdleRunner";
import { ComputeAllocation } from "./ComputeAllocation";
import {
  canSplitStudy, describeHandoff, extractActiveSweepLoopFromScene, extractStudyDagStages,
  forSession, runnerStudyProblem, setStudyRouting, studyMode, studyTargets, extractStudySweepLoopsFromScene,
  type ActiveStudySweepSummary, type ComputeMode, type RemoteTarget, type StudyDagStageItem,
} from "./computeEngineModel";
import { StudySweepPoolSection } from "./StudySweepPoolSection";
import { useEngineProjects, useStudyMpiPlan } from "./useEngineProjects";

export interface ComputeEngineDialogProps {
  readonly open: boolean;
  readonly message?: string;
  readonly initialSweepId?: string;
  readonly onOpenChange: (open: boolean) => void;
  readonly onNavigateToHomeSection?: (section: "settings" | "microlab") => void;
}

const modes = [
  { id: "local", icon: Monitor, title: "Local", hint: "This computer" },
  { id: "pcss", icon: Server, title: "MicroLab", hint: "Entire study" },
  { id: "hybrid", icon: Network, title: "Hybrid", hint: "Per stage" },
] as const;

interface Draft {
  policy: RemoteEnginePolicy;
  mode: ComputeMode;
  target: RemoteTarget;
  origin: string;
}

function StageAssignments({ stages, local, assign }: {
  stages: readonly StudyDagStageItem[];
  local: ReadonlySet<string>;
  assign: (stage: string, onLocal: boolean) => void;
}) {
  const group = useId();
  return (
    <section className="fm-ce__stages" aria-label="Stage assignment">
      {stages.map((s, index) => (
        <fieldset className="fm-ce__stage" key={s.stage_id}>
          <legend className="fm-ce__sr">{s.label}</legend>
          <span className="fm-ce__index" aria-hidden>{index + 1}</span>
          <span className="fm-ce__stage-label" title={s.label}>{s.label}</span>
          <div className="fm-ce__toggle">
            {[true, false].map(onLocal => (
              <label key={String(onLocal)}>
                <input type="radio" name={group + index} checked={local.has(s.stage_id) === onLocal}
                  onChange={() => assign(s.stage_id, onLocal)} />
                {onLocal ? "Local" : "MicroLab"}
              </label>
            ))}
          </div>
        </fieldset>
      ))}
    </section>
  );
}

function ModeOptions({ mode, locked, split, route, descriptionId }: {
  mode: ComputeMode;
  locked: boolean;
  split: boolean;
  route: (mode: ComputeMode) => void;
  descriptionId?: string;
}) {
  const id = useId();
  return (
    <fieldset disabled={locked} aria-describedby={descriptionId}>
      <legend className="fm-ce__sr">Run study on</legend>
      <div className="fm-ce__modes">
        {modes.map(({ id: value, title, icon: Icon, hint }) => (
          <label key={value}>
            <input type="radio" name={id} value={value}
              checked={mode === value} disabled={value === "hybrid" && !split}
              onChange={() => route(value)} />
            <Icon size={18} aria-hidden />
            <strong>{title}</strong>
            <span>{hint}</span>
            {mode === value && <Check size={14} className="fm-ce__check" aria-hidden />}
          </label>
        ))}
      </div>
      {!split && <p>Hybrid needs a linear study with at least two Run or Relax stages.</p>}
      {mode === "hybrid" && split && (
        <p>Each switch transfers magnetization and starts a new solver clock.</p>
      )}
    </fieldset>
  );
}

function AdvancedSettings({ p, target, change, stages, targets, snippet }: {
  p: PcssEngineDefaults;
  target: RemoteTarget;
  change: (patch: Partial<PcssEngineDefaults>) => void;
  stages: readonly StudyDagStageItem[];
  targets: ReturnType<typeof studyTargets>;
  snippet: string;
}) {
  return (
    <details className="fm-ce__advanced">
      <summary>Advanced settings</summary>
      {target === "pcss_reserved" && (
        <label className="fm-ce__field">Release after idle minutes (0 disables)
          <input type="number" min={0} max={p.reserved_duration_minutes} required
            value={Number.isFinite(p.idle_auto_release_minutes) ? p.idle_auto_release_minutes : ""}
            onChange={e => change({ idle_auto_release_minutes: e.currentTarget.valueAsNumber })} />
        </label>
      )}
      {target === "pcss_runner" && !p.cpu_mpi && (
        <p>Each submission joins the selected runner’s MicroLab queue. Closing this window leaves its allocation running.</p>
      )}
      <label className="fm-ce__field">Local results folder
        <input type="text" value={p.output_directory ?? ""} placeholder="Default Fullmag results folder"
          onChange={e => change({ output_directory: e.target.value || undefined })} />
      </label>
      {p.cpu_mpi && <p>CPU MPI stores results in the default Fullmag results folder. Clear any custom output directory before applying.</p>}
      {stages.length > 0 && (
        <ol>{stages.map((s,i) => <li key={s.stage_id}>{s.label} · {targets[i] === "local" ? "Local" : "MicroLab"}
          {i > 0 && targets[i - 1] !== targets[i] && " · " + describeHandoff(targets[i - 1], targets[i]).label}
        </li>)}</ol>
      )}
      {snippet &&
        <details><summary>Saved Python settings</summary><pre>{snippet}</pre></details>}
    </details>
  );
}

function withRunner(policy: RemoteEnginePolicy, runner: RunnerSummary): RemoteEnginePolicy {
  return {
    ...policy, runner_id: runner.runner_id, continue_run_id: undefined,
    pcss_defaults: {
      ...policy.pcss_defaults,
      project_id: runner.project_id ?? undefined,
      partition: runner.configuration.partition,
      requested_device: "auto",
      num_cpus: runner.configuration.num_cpus,
      memory_gb: runner.configuration.memory_gb,
      per_compute_time_limit: runner.configuration.time_limit,
    },
  };
}

function useRoutingDraft(
  source: RemoteEnginePolicy, stages: readonly StudyDagStageItem[],
  runners: ReturnType<typeof useMicroLabRunners>, scene: unknown, sessionId?: string, username?: string,
) {
  const [draft, setDraft] = useState<Draft | null>(null);
  const input = draft?.policy ?? forSession(source, sessionId);
  const [clock, setClock] = useState(Date.now);
  const matching = draft?.target === "pcss_runner" && draft.mode !== "local" &&
    !input.pcss_defaults.cpu_mpi && !input.runner_id && !input.continue_run_id && !runners.error;
  useEffect(() => {
    if (!matching) return;
    const timer = window.setInterval(() => setClock(Date.now()), 5000);
    return () => window.clearInterval(timer);
  }, [matching]);
  const automatic = matching
    ? matchIdleRunner(runners.items, input.pcss_defaults, scene, runners.updatedAtMs, Math.max(runners.updatedAtMs ?? 0, clock))
    : undefined;
  const policy = automatic ? withRunner(input, automatic) : input;
  const p = input.pcss_defaults;
  const mode = draft?.mode ?? studyMode(policy, stages);
  const targets = studyTargets(policy, stages);
  const local = new Set(stages.filter((_, i) => targets[i] === "local").map(s => s.stage_id));
  const resolvedTargets = stages.length ? targets : [policy.default_target];
  const target = draft?.target ?? (resolvedTargets.includes("pcss_runner") ? "pcss_runner"
    : resolvedTargets.includes("pcss_reserved") ? "pcss_reserved" : "pcss_per_compute");
  const origin = JSON.stringify([sessionId, username, source, stages]);
  const stale = draft && draft.origin !== origin;

  function edit(next: RemoteEnginePolicy, nextMode = mode, nextTarget = target) {
    setDraft({ policy: next, mode: nextMode, target: nextTarget,
      origin: draft?.origin ?? origin });
  }

  function route(nextMode: ComputeMode, nextTarget = target, selected?: ReadonlySet<string>) {
    const next = setStudyRouting(input, nextMode, nextTarget, stages, sessionId, selected);
    // Never submit unfinished, now hidden PCSS inputs when switching back to Local.
    const defaults = nextMode === "local" ? source.pcss_defaults
      : mode === "local" ? withStudyMpiDefaults(scene, next.pcss_defaults) : next.pcss_defaults;
    edit({ ...next, pcss_defaults: defaults }, nextMode, nextTarget);
  }

  function change(patch: Partial<PcssEngineDefaults>, nextTarget = target) {
    const routed = nextTarget === target ? input
      : setStudyRouting(input, mode, nextTarget, stages, sessionId, local);
    const defaults = { ...p, ...patch };
    if (nextTarget !== target) {
      if (nextTarget === "pcss_reserved") {
        defaults.per_compute_time_limit = source.pcss_defaults.per_compute_time_limit;
      } else {
        defaults.idle_auto_release_minutes = source.pcss_defaults.idle_auto_release_minutes;
        defaults.reserved_duration_minutes = source.pcss_defaults.reserved_duration_minutes;
      }
    }
    const runnerChanged = nextTarget !== "pcss_runner" ||
      (patch.project_id !== undefined && patch.project_id !== p.project_id) ||
      (patch.partition !== undefined && patch.partition !== p.partition);
    edit({
      ...routed,
      pcss_defaults: defaults,
      ...(runnerChanged ? { runner_id: undefined, continue_run_id: undefined } : {}),
    }, mode, nextTarget);
  }

  function chooseRunner(runner?: RunnerSummary) {
    const routed = setStudyRouting(input, mode, "pcss_runner", stages, sessionId, local);
    edit(runner ? withRunner(routed, runner) : {
      ...routed, runner_id: undefined, continue_run_id: undefined,
    }, mode, "pcss_runner");
  }

  function continueFrom(runId: string) {
    edit({ ...policy, continue_run_id: runId || undefined });
  }

  return {
    draft, policy, mode, target, targets, local, stale, route, change,
    automatic, requirements: p, chooseRunner, continueFrom, discard: () => setDraft(null),
  };
}

function routingProblem(
  routing: ReturnType<typeof useRoutingDraft>, split: boolean, stageCount: number,
  catalog: ReturnType<typeof useEngineProjects> | null,
  runnerLoading: boolean,
  runnerError: string | null,
  runnerChoices: readonly RunnerSummary[],
  selectedRunner: RunnerSummary | undefined,
  continuationRuns: readonly HybridRunSummary[],
  sessionId?: string,
  hasMatchingReservation = false,
) {
  const { stale, mode, local, policy, target } = routing;
  if (stale) return "The study, account or settings changed. Close this draft and review the current settings.";
  if (mode === "hybrid" && (!split || local.size === 0 || local.size === stageCount)) {
    return "Assign at least one stage to each engine.";
  }
  if (mode !== "local" && target === "pcss_runner") {
    if (policy.pcss_defaults.cpu_mpi) return "This runner does not advertise MPI study execution. Select an MPI-capable engine or turn off distribution.";
    if (!sessionId) return "Open a Fullmag session before attaching a shared runner.";
    if (routing.targets.some(item => item !== "local" && item !== "pcss_runner")) {
      return "Choose one shared runner for every MicroLab stage in this study.";
    }
    if (runnerLoading) return "Loading active shared runners…";
    if (runnerError) return "Could not load shared runners. Refresh and try again.";
    if (!runnerChoices.length) return "No active shared runner is available. Reserve one in HOME → MicroLab → Shared runners.";
    if (!policy.runner_id) return "No idle runner matches this project, partition, CPU, memory, time and study. Choose one manually to queue work.";
    if (!selectedRunner) return "This runner is no longer accepting work. Choose another runner or return to HOME.";
    if (policy.continue_run_id && (routing.targets[0] ?? policy.default_target) !== "pcss_runner") {
      return "A previous result can be continued only when the first study stage uses the shared runner.";
    }
    if (policy.continue_run_id && !continuationRuns.some(run => run.run_id === policy.continue_run_id)) {
      return "The selected previous result is no longer available for this runner and study.";
    }
    if (!runnerImageIdentity({ release: selectedRunner.release, sif_sha256: selectedRunner.sif_sha256 })) {
      return "MicroLab did not confirm this runner's active Shared Engine release and complete SIF SHA-256. Refresh the runner list before applying this route.";
    }
    return null;
  }
  return catalog ? allocationProblem(policy.pcss_defaults, target, catalog, hasMatchingReservation) : null;
}

function useComputeConfiguration(
  open: boolean,
  engine: ReturnType<typeof useRemoteEngine>,
  runnerResource: ReturnType<typeof useMicroLabRunners>,
  initialSweepId?: string,
) {
  const identity = useSessionResourceIdentity();
  const scene = useSceneResource({ enabled: open && identity !== null });
  const sessionId = identity?.sessionId;
  const stages = extractStudyDagStages(scene.data);
  const sweeps = extractStudySweepLoopsFromScene(scene.data);
  const [selectedSweepId, setSelectedSweepId] = useState<string | null>(initialSweepId ?? null);
  const activeSweep = sweeps.find(sweep => sweep.sweepNodeId === selectedSweepId) ??
    sweeps.find(sweep => sweep.isFmrFieldMap) ?? extractActiveSweepLoopFromScene(scene.data);
  const source = sessionId
    ? engine.state?.session_policies?.[sessionId] ?? engine.policy
    : engine.policy;
  const accountLocked = Boolean(sessionId && engine.state?.locked_sessions?.includes(sessionId));
  const routing = useRoutingDraft(source, stages, runnerResource, scene.data, sessionId, engine.state?.auth_preflight.username);
  const signedIn = engine.microLabEnabled && engine.signedIn && Boolean(engine.state?.auth_preflight.signed_in);
  const connected = routing.mode !== "local" && signedIn;
  const needsProjectCatalog = (connected && routing.target !== "pcss_runner") || (activeSweep !== null && signedIn);
  const catalog = useEngineProjects(open && needsProjectCatalog ? engine.sessionHandle : null);
  const config = { ...computeFormState({
    engine, routing, signedIn, stages, activeSweep, sessionId, catalog, runnerResource, accountLocked, scene: scene.data,
  }), sweeps, setSelectedSweepId };
  const mpiPlan = useStudyMpiPlan(engine.sessionHandle, routing.policy.pcss_defaults, routing.target,
    catalog, open && connected && !config.issue);
  return { ...config, mpiSummary: mpiPlan.message,
    issue: mpiPlan.issue ?? config.issue,
    mayApply: config.mayApply && !mpiPlan.issue,
    reserve: config.reserve && !routing.policy.pcss_defaults.cpu_mpi };

}

function computeFormState({ engine, routing, signedIn, stages, activeSweep, sessionId, catalog, runnerResource, accountLocked, scene }: {
  scene: unknown;
  engine: ReturnType<typeof useRemoteEngine>;
  routing: ReturnType<typeof useRoutingDraft>;
  signedIn: boolean;
  stages: readonly StudyDagStageItem[];
  activeSweep: ActiveStudySweepSummary | null;
  sessionId?: string;
  catalog: ReturnType<typeof useEngineProjects>;
  runnerResource: ReturnType<typeof useMicroLabRunners>;
  accountLocked: boolean;
}) {
  const { draft, policy, mode, target, stale } = routing;
  const p = policy.pcss_defaults;
  const remote = mode !== "local";
  const split = !!sessionId && canSplitStudy(stages);
  const locked = Boolean(engine.busyAction) || !engine.state || accountLocked;
  const runnerChoices = runnerResource.items.filter(canAttachRunner);
  const selectedRunner = runnerChoices.find(runner => runner.runner_id === policy.runner_id);
  const continuationRuns = engine.runs.filter(run =>
    target === "pcss_runner" && run.status === "completed" &&
    (routing.targets[0] ?? policy.default_target) === "pcss_runner" &&
    run.workspace_project_id === sessionId && run.runner_id === policy.runner_id);
  const runnerLoading = remote && signedIn && target === "pcss_runner" &&
    runnerResource.updatedAtMs == null && !runnerResource.error;
  const matchingLease = target === "pcss_reserved"
    ? engine.reservations.find(r => matchesAllocation(r, p, engine.receivedAt, sessionId))
    : undefined;
  const issue = accountLocked
    ? "This session is attached to a shared runner under a different or signed-out MicroLab account. Reconnect that account in HOME → Settings before computing."
    : stale
    ? "The study, account or settings changed. Close this draft and review the current settings."
    : mode === "hybrid" && p.cpu_mpi
      ? "CPU MPI requires the entire study to run on MicroLab. Select MicroLab or turn off distribution."
    : remote && p.cpu_mpi && catalog.mpiStudyEnabled &&
        (stages.length !== 1 || stages[0].stage_kind !== "run" || stages[0].grouped || stages[0].macro || activeSweep)
      ? "CPU MPI currently requires one ungrouped Run stage. Multi-stage studies and sweeps need additional support."
    : (remote && signedIn ? studyMpiProblem(scene, p) : null)
      ?? routingProblem(routing, split, stages.length, remote && signedIn ? catalog : null,
      runnerLoading, runnerResource.error, runnerChoices, selectedRunner, continuationRuns, sessionId,
      Boolean(matchingLease))
      ?? (remote && target === "pcss_runner" && selectedRunner ? runnerStudyProblem(scene, selectedRunner) : null);
  const reserve = remote && target === "pcss_reserved" && !matchingLease;
  const activity = engine.runs.find(r => r.workspace_project_id === sessionId);
  const checkingRunner = remote && target === "pcss_runner" && runnerResource.loading;
  const mayApply = !locked && !accountLocked && !checkingRunner && !issue && (!remote || signedIn) && (draft !== null || reserve);

  return {
    sessionId, stages, activeSweep, routing, signedIn, catalog, split, locked, accountLocked, issue, matchingLease,
    distributedStudy: studyResources(scene).distributed,
    reserve, activity, mayApply, runnerResource, runnerChoices, selectedRunner, continuationRuns, runnerLoading,
  };
}

function RoutingForm({ config, engine, connect, openMicroLab }: {
  config: ReturnType<typeof useComputeConfiguration>;
  engine: ReturnType<typeof useRemoteEngine>;
  connect: () => void;
  openMicroLab: () => void;
}) {
  const accountLockDescriptionId = useId();
  const { sessionId, stages, routing, signedIn, catalog, split, locked, accountLocked, issue, matchingLease } = config;
  const { policy, mode, target, targets, local, route, change, draft } = routing;
  const remote = mode !== "local";
  const p = policy.pcss_defaults;
  return (
    <>
      <ModeOptions mode={mode} locked={locked} split={split} route={route}
        descriptionId={accountLocked ? accountLockDescriptionId : undefined} />
      {mode === "hybrid" && split && <StageAssignments stages={stages} local={local}
        assign={(stageId, onLocal) => {
          const next = new Set(local);
          if (onLocal) next.add(stageId); else next.delete(stageId);
          route("hybrid", target, next);
        }} />}
      {accountLocked && (
        <div className="fm-ce__results" role="alert">
          <div><strong>MicroLab account needs attention</strong>
            <p id={accountLockDescriptionId}>This session’s shared runner belongs to another or signed-out account. Restore that account before changing its route or computing.</p>
          </div>
          <Button type="button" onClick={connect}>Open settings</Button>
        </div>
      )}
      {remote && !signedIn && !accountLocked && (
        <div className="fm-ce__results">
          <div><strong>Connect MicroLab</strong><p>Sign in to run remote calculations. No project selection is required.</p></div>
          <Button type="button" onClick={connect}>Open settings</Button>
        </div>
      )}
      {remote && signedIn && !accountLocked && <>
        <ComputeAllocation data={routing.requirements} target={target} catalog={catalog} change={change}
          hasMatchingReservation={Boolean(matchingLease)}
          runners={config.runnerChoices} selectedRunner={config.selectedRunner}
          selectedRunnerId={routing.automatic ? "" : policy.runner_id} selectRunner={runnerId => {
            const runner = config.runnerChoices.find(item => item.runner_id === runnerId);
            if (!runnerId || runner) routing.chooseRunner(runner);
          }} runnerLoading={config.runnerLoading}
          runnerError={config.runnerResource.error}
          loadOlderRunners={config.runnerResource.hasOlderRunners ? config.runnerResource.loadOlderRunners : undefined}
          refreshRunners={() => void config.runnerResource.refresh()}
          openMicroLab={openMicroLab} />
        {target === "pcss_runner" && config.continuationRuns.length > 0 && (
          <label className="fm-ce__field fm-ce__continuation">Continue from a previous result
            <select value={policy.continue_run_id ?? ""} onChange={event => routing.continueFrom(event.currentTarget.value)}>
              <option value="">Start from the current study state</option>
              {config.continuationRuns.map(run => (
                <option key={run.run_id} value={run.run_id}>{run.name} · {new Date(run.ended_at_ms ?? run.updated_at_ms).toLocaleString()}</option>
              ))}
            </select>
            <span>Continuation is explicit and can be consumed once by this session and runner.</span>
          </label>
        )}
        {matchingLease && matchingLease.status !== "releasing" && target === "pcss_reserved" &&
          <p role="status">Using reservation #{matchingLease.task_id} · {matchingLease.status}. Changing resources requires a new reservation.</p>}
        <AdvancedSettings p={p} target={p.cpu_mpi?.mode === "pcss_reserved" || p.cpu_mpi?.mode === "pcss_runner"
          ? p.cpu_mpi.mode : target} change={change}
          stages={mode === "hybrid" ? stages : []} targets={targets}
          snippet={draft ? "" : engine.canonicalPythonSnippet} />
      </>}
      {config.mpiSummary && !issue && <p className="fm-ce__notice" role="status">{config.mpiSummary}</p>}
      {issue && !accountLocked && <p className="fm-ce__notice" role="status">{issue}</p>}
      {signedIn && !accountLocked && <Reservations engine={engine} sessionId={sessionId} />}
    </>
  );
}

function useDialogActions(
  config: ReturnType<typeof useComputeConfiguration>, engine: ReturnType<typeof useRemoteEngine>,
  { onOpenChange, onNavigateToHomeSection }: ComputeEngineDialogProps,
) {
  const [confirm, setConfirm] = useState<"settings" | "microlab" | "close" | null>(null);
  const intent = useRef<{ key: string; id: string } | null>(null);
  const submitting = useRef(false);
  const { sessionId, reserve, mayApply } = config;
  const { draft, policy, discard: discardDraft } = config.routing;
  const p = policy.pcss_defaults;

  function close(destination: "settings" | "microlab" | "close", discard = false) {
    if (submitting.current) return;
    if (draft && !discard) { setConfirm(destination); return; }
    discardDraft();
    setConfirm(null);
    onOpenChange(false);
    if (destination === "settings" || destination === "microlab") {
      onNavigateToHomeSection?.(destination);
    }
  }

  async function apply() {
    if (!mayApply || submitting.current) return;
    submitting.current = true;
    try {
      if (draft && !await engine.updatePolicy(policy)) return;
      discardDraft();
      if (reserve) {
        const request = {
          name: "Fullmag " + (p.partition === "proxima" ? "GPU" : "CPU"),
          project_id: p.project_id, workspace_project_id: sessionId,
          partition: p.partition, requested_device: p.requested_device,
          num_cpus: p.num_cpus, memory_gb: p.memory_gb, duration_minutes: p.reserved_duration_minutes,
          idle_auto_release_minutes: p.idle_auto_release_minutes,
        };
        const key = JSON.stringify([engine.sessionHandle, request]);
        if (intent.current?.key !== key) intent.current = { key, id: crypto.randomUUID() };
        if (await engine.createReservation({ ...request, request_id: intent.current.id })) intent.current = null;
        return;
      }
      onOpenChange(false);
    } finally { submitting.current = false; }
  }

  return { confirm, keepEditing: () => setConfirm(null), close, apply };
}

function ComputeFeedback({ config, engine, message }: {
  config: ReturnType<typeof useComputeConfiguration>;
  engine: ReturnType<typeof useRemoteEngine>;
  message?: string;
}) {
  const { activity, signedIn, routing: { draft } } = config;
  return (
    <>
      {message && !draft && <p role="alert">{microLabMessage(message)}</p>}
      {signedIn && activity && (
        <ComputeActivity key={activity.run_id} run={activity} engine={engine} />
      )}
      {engine.error && <div role="alert" className="fm-ce__line">{microLabMessage(engine.error)}
        <Button type="button" size="sm" onClick={() => void engine.refresh()}>Refresh</Button>
      </div>}
    </>
  );
}

function ComputeFooter({ config, actions, saving }: {
  config: ReturnType<typeof useComputeConfiguration>;
  actions: ReturnType<typeof useDialogActions>;
  saving: boolean;
}) {
  const { confirm, keepEditing, close, apply } = actions;
  const { signedIn, reserve, mayApply, routing: { draft } } = config;
  const willReserve = reserve && signedIn;
  return (
    <DialogFooter>
      {confirm ? (
        <>
          <Button type="button" onClick={keepEditing}>Keep editing</Button>
          <Button type="button" variant="danger" onClick={() => close(confirm, true)}>Discard changes</Button>
        </>
      ) : (
        <>
          <span className="fm-ce__footnote">
            {willReserve ? "Queues one MicroLab reservation now." : "Applies to the next Compute."}
          </span>
          <Button type="button" variant="ghost" onClick={() => close("close")}>{draft ? "Cancel" : "Close"}</Button>
          <Button type="button" variant="primary" data-action="apply-compute-engine" disabled={!mayApply}
            onClick={() => void apply()}>
            {saving ? "Saving…" : willReserve ? "Apply & reserve" : "Apply"}
            {!saving && <ChevronRight size={14} aria-hidden />}
          </Button>
        </>
      )}
    </DialogFooter>
  );
}

export function ComputeEngineDialog(props: ComputeEngineDialogProps) {
  const { open, message } = props;
  const kernel = useKernel();
  const engine = useRemoteEngine({ enabled: open, pollActive: true });
  const runnerResource = useMicroLabRunners(kernel.api?.microLab ?? null, open && engine.microLabEnabled && engine.signedIn);
  const config = useComputeConfiguration(open, engine, runnerResource, props.initialSweepId);
  const actions = useDialogActions(config, engine, props);
  const { confirm, keepEditing, close } = actions;
  const saving = engine.busyAction === "policy" || engine.busyAction === "reserve";
  if (!open || (!engine.microLabEnabled && !config.activeSweep)) return null;
  return (
    <Dialog open={open} onOpenChange={next => { if (!next) close("close"); }}>
      <DialogContent className="fm-compute-engine-dialog fm-ce" data-action="compute-engine-dialog"
        onEscapeKeyDown={event => {
          if (confirm) { event.preventDefault(); keepEditing(); }
        }}>
        <DialogHeader>
          <div className="fm-ce__line">
            <DialogTitle>Compute Engine</DialogTitle>
            <Button className="fm-ce__close" type="button" size="icon" variant="ghost"
              aria-label="Close Compute Engine" onClick={() => close("close")}><X size={16} aria-hidden /></Button>
          </div>
          <DialogDescription>Choose where Fullmag runs your study.</DialogDescription>
        </DialogHeader>
        <div className="fm-dialog__body">
          {confirm ? (
            <div className="fm-ce__discard" role="alert">
              <strong>Discard unsaved settings?</strong>
              <p>Active calculations and reservations will keep running.</p>
            </div>
          ) : (
            <>
              <ComputeFeedback config={config} engine={engine} message={message} />
              {engine.microLabEnabled && engine.state ? (
                <RoutingForm config={config} engine={engine} connect={() => close("settings")}
                  openMicroLab={() => close("microlab")} />
              ) : engine.microLabEnabled && !engine.error && <p role="status">Loading settings…</p>}
              {config.sweeps.length > 1 && !config.accountLocked && (
                <label className="fm-ce__field">
                  Study sweep
                  <select aria-label="Study sweep" value={config.activeSweep?.sweepNodeId ?? ""}
                    onChange={event => config.setSelectedSweepId(event.target.value)}>
                    {config.sweeps.map(sweep => <option key={sweep.sweepNodeId} value={sweep.sweepNodeId}>{sweep.label}</option>)}
                  </select>
                </label>
              )}
              {config.activeSweep && !config.accountLocked && (
                <StudySweepPoolSection key={JSON.stringify([config.sessionId, config.activeSweep.sceneRevision, config.activeSweep.sweepNodeId, engine.microLabEnabled])}
                  sweep={config.activeSweep} sessionId={config.sessionId}
                  distributedStudy={config.distributedStudy}
                  signedIn={config.signedIn} defaults={config.routing.policy.pcss_defaults}
                  catalog={config.catalog} engine={engine} initialLocal={!engine.microLabEnabled}
                  onConnect={() => close("settings")} onOpenMicroLab={() => close("microlab")} />
              )}
            </>
          )}
        </div>
        {engine.microLabEnabled && engine.state && <ComputeFooter config={config} actions={actions} saving={saving} />}
      </DialogContent>
    </Dialog>
  );
}
