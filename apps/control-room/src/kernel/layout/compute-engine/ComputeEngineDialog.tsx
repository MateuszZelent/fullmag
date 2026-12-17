"use client";

import { Check, ChevronRight, Monitor, Network, Server, X } from "lucide-react";
import { useId, useRef, useState } from "react";

import type { PcssEngineDefaults, RemoteEnginePolicy } from "@/kernel/api/apiTypes";
import { useSceneResource } from "@/kernel/resources/geometryLifecycleResources";
import { useRemoteEngine } from "@/kernel/resources/useRemoteEngine";
import { useSessionResourceIdentity } from "@/kernel/resources/useSessionStatus";
import { Button } from "@/shared/ui/Button";
import {
  Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle,
} from "@/shared/ui/Dialog";

import { ComputeActivity, Reservations } from "./ComputeActivity";
import { allocationProblem, matchesAllocation } from "./allocationRules";
import { ComputeAllocation } from "./ComputeAllocation";
import {
  canSplitStudy, describeHandoff, extractStudyDagStages, forSession, setStudyRouting,
  studyMode, studyTargets, type ComputeMode, type RemoteTarget, type StudyDagStageItem,
} from "./computeEngineModel";
import { useEngineProjects } from "./useEngineProjects";

export interface ComputeEngineDialogProps {
  readonly open: boolean;
  readonly message?: string;
  readonly onOpenChange: (open: boolean) => void;
  readonly onNavigateToHomeSection?: (section: "settings" | "microlab") => void;
}

const modes = [
  { id: "local", icon: Monitor, title: "Local", hint: "This computer" },
  { id: "pcss", icon: Server, title: "PCSS", hint: "Entire study" },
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
                {onLocal ? "Local" : "PCSS"}
              </label>
            ))}
          </div>
        </fieldset>
      ))}
    </section>
  );
}

function ModeOptions({ mode, locked, split, route }: {
  mode: ComputeMode;
  locked: boolean;
  split: boolean;
  route: (mode: ComputeMode) => void;
}) {
  const id = useId();
  return (
    <fieldset disabled={locked}>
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
      <label className="fm-ce__field">Local results folder
        <input type="text" value={p.output_directory ?? ""} placeholder="Default Fullmag results folder"
          onChange={e => change({ output_directory: e.target.value || undefined })} />
      </label>
      {stages.length > 0 && (
        <ol>{stages.map((s,i) => <li key={s.stage_id}>{s.label} · {targets[i] === "local" ? "Local" : "PCSS"}
          {i > 0 && targets[i - 1] !== targets[i] && " · " + describeHandoff(targets[i - 1], targets[i]).label}
        </li>)}</ol>
      )}
      {snippet &&
        <details><summary>Saved Python settings</summary><pre>{snippet}</pre></details>}
    </details>
  );
}

function useRoutingDraft(
  source: RemoteEnginePolicy, stages: readonly StudyDagStageItem[], sessionId?: string, username?: string,
) {
  const [draft, setDraft] = useState<Draft | null>(null);
  const policy = draft?.policy ?? forSession(source, sessionId);
  const p = policy.pcss_defaults;
  const mode = draft?.mode ?? studyMode(policy, stages);
  const targets = studyTargets(policy, stages);
  const local = new Set(stages.filter((_, i) => targets[i] === "local").map(s => s.stage_id));
  const target = draft?.target ?? (targets.includes("pcss_reserved") ||
    (!stages.length && policy.default_target === "pcss_reserved") ? "pcss_reserved" : "pcss_per_compute");
  const origin = JSON.stringify([sessionId, username, source, stages]);
  const stale = draft && draft.origin !== origin;

  function edit(next: RemoteEnginePolicy, nextMode = mode, nextTarget = target) {
    setDraft({ policy: next, mode: nextMode, target: nextTarget,
      origin: draft?.origin ?? origin });
  }

  function route(nextMode: ComputeMode, nextTarget = target, selected?: ReadonlySet<string>) {
    const next = setStudyRouting(policy, nextMode, nextTarget, stages, sessionId, selected);
    // Never submit unfinished, now hidden PCSS inputs when switching back to Local.
    edit(nextMode === "local" ? { ...next, pcss_defaults: source.pcss_defaults } : next, nextMode, nextTarget);
  }

  function change(patch: Partial<PcssEngineDefaults>, nextTarget = target) {
    const routed = nextTarget === target ? policy
      : setStudyRouting(policy, mode, nextTarget, stages, sessionId, local);
    const defaults = { ...p, ...patch };
    if (nextTarget !== target) {
      if (nextTarget === "pcss_reserved") {
        defaults.per_compute_time_limit = source.pcss_defaults.per_compute_time_limit;
      } else {
        defaults.idle_auto_release_minutes = source.pcss_defaults.idle_auto_release_minutes;
        defaults.reserved_duration_minutes = source.pcss_defaults.reserved_duration_minutes;
      }
    }
    edit({ ...routed, pcss_defaults: defaults }, mode, nextTarget);
  }

  return { draft, policy, mode, target, targets, local, stale, route, change, discard: () => setDraft(null) };
}

function routingProblem(
  routing: ReturnType<typeof useRoutingDraft>, split: boolean, stageCount: number,
  catalog: ReturnType<typeof useEngineProjects> | null,
) {
  const { stale, mode, local, policy, target } = routing;
  if (stale) return "The study, account or settings changed. Close this draft and review the current settings.";
  if (mode === "hybrid" && (!split || local.size === 0 || local.size === stageCount)) {
    return "Assign at least one stage to each engine.";
  }
  return catalog ? allocationProblem(policy.pcss_defaults, target, catalog) : null;
}

function useComputeConfiguration(open: boolean, engine: ReturnType<typeof useRemoteEngine>) {
  const identity = useSessionResourceIdentity();
  const scene = useSceneResource({ enabled: open && identity !== null });
  const sessionId = identity?.sessionId;
  const stages = extractStudyDagStages(scene.data);
  const routing = useRoutingDraft(engine.policy, stages, sessionId, engine.state?.auth_preflight.username);
  const signedIn = engine.signedIn && Boolean(engine.state?.auth_preflight.signed_in);
  const connected = routing.mode !== "local" && signedIn;
  const catalog = useEngineProjects(open && connected ? engine.sessionHandle : null);
  return computeFormState({ engine, routing, signedIn, stages, sessionId, catalog });
}

function computeFormState({ engine, routing, signedIn, stages, sessionId, catalog }: {
  engine: ReturnType<typeof useRemoteEngine>;
  routing: ReturnType<typeof useRoutingDraft>;
  signedIn: boolean;
  stages: readonly StudyDagStageItem[];
  sessionId?: string;
  catalog: ReturnType<typeof useEngineProjects>;
}) {
  const { draft, policy, mode, target } = routing;
  const p = policy.pcss_defaults;
  const remote = mode !== "local";
  const split = !!sessionId && canSplitStudy(stages);
  const locked = Boolean(engine.busyAction) || !engine.state;
  const issue = routingProblem(routing, split, stages.length, remote && signedIn ? catalog : null);
  const matchingLease = engine.reservations.find(r => matchesAllocation(r, p, engine.receivedAt, sessionId));
  const reserve = remote && target === "pcss_reserved" && !matchingLease;
  const activity = engine.runs.find(r => r.workspace_project_id === sessionId);
  const mayApply = !locked && !issue && (!remote || signedIn) && (draft !== null || reserve);

  return {
    sessionId, stages, routing, signedIn, catalog, split, locked, issue, matchingLease, reserve, activity, mayApply,
  };
}

function RoutingForm({ config, engine, connect }: {
  config: ReturnType<typeof useComputeConfiguration>;
  engine: ReturnType<typeof useRemoteEngine>;
  connect: () => void;
}) {
  const { sessionId, stages, routing, signedIn, catalog, split, locked, issue, matchingLease } = config;
  const { policy, mode, target, targets, local, route, change, draft } = routing;
  const remote = mode !== "local";
  const p = policy.pcss_defaults;
  return (
    <>
      <ModeOptions mode={mode} locked={locked} split={split} route={route} />
      {mode === "hybrid" && split && <StageAssignments stages={stages} local={local}
        assign={(stageId, onLocal) => {
          const next = new Set(local);
          if (onLocal) next.add(stageId); else next.delete(stageId);
          route("hybrid", target, next);
        }} />}
      {remote && !signedIn && (
        <div className="fm-ce__results">
          <div><strong>Connect MicroLab</strong><p>Sign in to choose a project and use PCSS.</p></div>
          <Button type="button" onClick={connect}>Open settings</Button>
        </div>
      )}
      {remote && signedIn && <>
        <ComputeAllocation data={p} target={target} catalog={catalog} change={change} />
        {matchingLease && matchingLease.status !== "releasing" && target === "pcss_reserved" &&
          <p role="status">Using reservation #{matchingLease.task_id} · {matchingLease.status}. Changing resources requires a new reservation.</p>}
        <AdvancedSettings p={p} target={target} change={change}
          stages={mode === "hybrid" ? stages : []} targets={targets}
          snippet={draft ? "" : engine.canonicalPythonSnippet} />
      </>}
      {issue && <p className="fm-ce__notice" role="status">{issue}</p>}
      {signedIn && <Reservations engine={engine} sessionId={sessionId} />}
    </>
  );
}

function useDialogActions(
  config: ReturnType<typeof useComputeConfiguration>, engine: ReturnType<typeof useRemoteEngine>,
  { onOpenChange, onNavigateToHomeSection }: ComputeEngineDialogProps,
) {
  const [confirm, setConfirm] = useState<"settings" | "close" | null>(null);
  const intent = useRef<{ key: string; id: string } | null>(null);
  const submitting = useRef(false);
  const { sessionId, reserve, mayApply } = config;
  const { draft, policy, discard: discardDraft } = config.routing;
  const p = policy.pcss_defaults;

  function close(destination: "settings" | "close", discard = false) {
    if (submitting.current) return;
    if (draft && !discard) { setConfirm(destination); return; }
    discardDraft();
    setConfirm(null);
    onOpenChange(false);
    if (destination === "settings") onNavigateToHomeSection?.("settings");
  }

  async function apply() {
    if (!mayApply || submitting.current) return;
    submitting.current = true;
    try {
      if (draft && !await engine.updatePolicy(policy)) return;
      discardDraft();
      if (reserve && p.project_id) {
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
      {message && !draft && <p role="alert">{message}</p>}
      {signedIn && activity && (
        <ComputeActivity key={activity.run_id} run={activity} engine={engine} />
      )}
      {engine.error && <div role="alert" className="fm-ce__line">{engine.error}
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
            {willReserve ? "Queues one PCSS reservation now." : "Applies to the next Compute."}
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
  const engine = useRemoteEngine({ enabled: open });
  const config = useComputeConfiguration(open, engine);
  const actions = useDialogActions(config, engine, props);
  const { confirm, keepEditing, close } = actions;
  const saving = engine.busyAction === "policy" || engine.busyAction === "reserve";
  if (!open || !engine.microLabEnabled) return null;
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
              {engine.state ? (
                <RoutingForm config={config} engine={engine} connect={() => close("settings")} />
              ) : !engine.error && <p role="status">Loading settings…</p>}
            </>
          )}
        </div>
        <ComputeFooter config={config} actions={actions} saving={saving} />
      </DialogContent>
    </Dialog>
  );
}
