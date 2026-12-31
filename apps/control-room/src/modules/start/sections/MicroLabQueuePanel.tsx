"use client";

import { useState, useSyncExternalStore } from "react";
import { Check, CircuitBoard, RefreshCw, Server } from "lucide-react";

import type { MicroLabWorkspaceResource } from "@/kernel/api/apiTypes";
import { remoteBackends } from "@/kernel/remote/remoteBackends";
import type { MicroLabQueue } from "@/kernel/resources/microLabQueue";
import { useMicroLabWorkspace, type MicroLabClient } from "@/kernel/resources/useMicroLabSession";
import { Button } from "@/shared/ui/Button";

import { MicroLabAccountPanel } from "./MicroLabAccountSettings";
import { activity, type Workload } from "./microLabActivity";
import { JobTimeline } from "./MicroLabJobDetails";
import { MicroLabJobs } from "./MicroLabJobs";
import { MicroLabLaunchForm } from "./MicroLabLaunchForm";
import type { Mode } from "./microLabPreferences";

export function MicroLabRemoteLauncher({ client, onBackground }: { client: MicroLabClient; onBackground: () => void }) {
  const { account, pending, queue, workspace, refresh, error } = useMicroLabWorkspace(client);
  if (!account || !queue) {
    return (
      <div className="fm-ml-login">
        {pending === "check" ? <p role="status">Checking MicroLab access…</p> : <MicroLabAccountPanel client={client} />}
      </div>
    );
  }
  return (
    <div className="fm-ml">
      {error && <p className="fm-ml-note" role="alert">{error}</p>}
      <Panel key={account.user_id} user={account.user_id} queue={queue} workspace={workspace}
        refresh={refresh} busy={pending === "workspace"} onBackground={onBackground} />
    </div>
  );
}

function Panel({ queue, user, workspace, refresh, busy, onBackground }: {
  queue: MicroLabQueue;
  user: number;
  workspace?: MicroLabWorkspaceResource;
  refresh: () => Promise<void>;
  busy: boolean;
  onBackground: () => void;
}) {
  const { catalog, status, pending, waiting, copying } = useSyncExternalStore(queue.subscribe, queue.snapshot, queue.snapshot);
  const [target, setTarget] = useState(() => remoteBackends.getSnapshot().launchTarget ?? waiting.at(-1));
  const [submitted, setSubmitted] = useState(false);
  const [mode, setMode] = useState<Mode>(target === "headless" ? "headless" : "remote-controlled");
  const { active, history } = activity(workspace, catalog);
  const ended = typeof target === "number" && history.find(row => row.kind === "Remote" && row.id === target);
  const focus = typeof target === "number" && waiting.includes(target) ? target : null;
  const job = active.find(row => row.kind === "Remote" && row.id === focus);
  function open(id: number) {
    setTarget(id);
    if (!waiting.includes(id)) void queue.attach(id, null);
  }
  return (
    <div className="fm-ml-split">
      <div className="fm-ml-config">
        {ended ? (
          <section className="fm-ml-ended">
            <h2>Remote #{ended.id} · {ended.status}</h2>
            <MicroLabJobs jobs={[ended]} queue={queue} waiting={waiting} view={open} compact empty={null} />
            <Button type="button" onClick={() => setTarget(undefined)}>New request</Button>
          </section>
        ) : focus ? (
          <Waiting job={job} id={focus} onBackground={onBackground} newRequest={() => setTarget(undefined)} />
        ) : !catalog ? (
          <p className="fm-ml-note" role="status">{status || "Loading projects and partitions…"}</p>
        ) : catalog.enabled && catalog.partitions?.length !== 0 ? (
          <MicroLabLaunchForm queue={queue} catalog={catalog} user={user} mode={mode} onMode={setMode}
            pending={pending} submitted={id => { setSubmitted(true); setTarget(id); void refresh(); }} />
        ) : (
          <p className="fm-ml-note">A verified Fullmag release is required to queue jobs on MicroLab.</p>
        )}
        {status && (catalog || focus) && (submitted || !status.startsWith("Queued ")) && !status.startsWith("Queued Remote #") && !status.endsWith("Waiting for the connection…") &&
          <p className="fm-ml-note" role="status">{status}</p>}
        {copying && <p className="fm-ml-note" role="status">{copying}</p>}
      </div>
      <section className="fm-ml-aside" aria-label="My queue">
        <div className="fm-ml-aside__head">
          <h2>My queue <span>{active.length || (workspace?.tasks_available ? 0 : "–")}</span></h2>
          <Button type="button" size="icon" variant="ghost" aria-label="Refresh jobs" title="Refresh jobs"
            disabled={busy} onClick={() => void refresh()}>
            <RefreshCw size={15} aria-hidden="true" />
          </Button>
        </div>
        <MicroLabJobs jobs={active} queue={queue} waiting={waiting} view={open} compact
          empty={workspace?.tasks_available ? "No active Fullmag jobs." : !workspace && busy ? "Loading your jobs…" : null} />
        {workspace?.tasks_available === false && <p className="fm-ml-note">No task data reported by MicroLab.</p>}
        {history.length > 0 && (
          <details className="fm-ml-history">
            <summary>Recent activity ({history.length})</summary>
            <MicroLabJobs jobs={history} queue={queue} waiting={waiting} view={open} compact empty={null} />
          </details>
        )}
        <p className="fm-ml-footnote">{mode === "headless" && !focus
          ? "Each task ends with its calculation. No interactive tab is required."
          : "Closing Fullmag keeps your session running. Stop it in MicroLab to release resources early."}</p>
      </section>
    </div>
  );
}

function Waiting({ id, job, onBackground, newRequest }: {
  id: number;
  job?: Workload;
  onBackground: () => void;
  newRequest: () => void;
}) {
  const connecting = job?.phase === "Running";
  const starting = job?.phase === "Starting";
  const paused = job?.phase === "Paused";
  const step = connecting ? 2 : starting ? 1 : 0;
  return (
    <section className="fm-ml-wait" aria-label="Remote session status">
      <div className="fm-ml-illustration" aria-hidden="true">
        <svg viewBox="0 0 300 102" fill="none" stroke="currentColor" strokeWidth="1.5">
          <path opacity=".36" d="M12 48h60l15-15h37M24 64h52l14 14h35M288 48h-60l-15-15h-37M276 64h-52l-14 14h-35" />
          <path className="fm-ml-pulse" strokeWidth="2.5" d="M12 48h60l15-15h37M176 78h34l14-14h52" />
          {[0, 1, 2].map(n => (
            <g key={n} transform={`translate(150 ${69 - 16 * n})`} strokeLinejoin="round">
              <path className="fm-ml-board" d="M-39 0v9l39 16 39-16V0L0-16Z" />
              <path d="M-39 0 0 16 39 0M0 16v9m8-8 9-4m3-1 3-1" />
              <circle fill="currentColor" cx="-29" cy="8" r="1" />
              <circle fill="currentColor" cx="-23" cy="10.5" r="1" />
            </g>
          ))}
        </svg>
        <CircuitBoard size={19} />
      </div>
      <div role="status" aria-atomic="true">
        <h2>{job?.record?.next_retry_at ? "Retry scheduled" : paused ? "Session paused" : connecting ? "Connecting to Fullmag" : starting ? "Starting your session" : "Waiting for MicroLab"}</h2>
        <p>{job?.name ?? "Remote session"} · #{id}</p>
        <p>{[job?.project, job?.resources, job?.slurm && `Slurm ${job.slurm}`].filter(Boolean).join(" · ")}</p>
      </div>
      {job && <JobTimeline job={job} />}
      <ol>
        {["Queued", "Starting", "Connecting"].map((stage, index) => (
          <li key={stage} aria-current={index === step ? "step" : undefined} data-done={index < step}>
            <span>{index < step ? <Check size={12} /> : index + 1}</span>{stage}
          </li>
        ))}
      </ol>
      <p>{paused ? "Check this job in MicroLab. Fullmag will keep watching it." :
        "The Remote tab opens automatically when the server is ready. You can keep working here."}</p>
      <div>
        <Button type="button" variant="primary" onClick={onBackground}>Continue in background</Button>
        <Button type="button" variant="ghost" onClick={newRequest}>
          <Server size={14} aria-hidden="true" /> New request
        </Button>
      </div>
    </section>
  );
}
