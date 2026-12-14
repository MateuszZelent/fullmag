"use client";

import { ListChecks, Monitor, RefreshCw, Settings } from "lucide-react";
import { MicroLabQueuePanel } from "./MicroLabQueuePanel";
import type { ReactNode } from "react";

import type { MicroLabWorkspaceResource } from "@/kernel/api/apiTypes";
import { useMicroLabEnabled } from "@/kernel/remote/microLabModule";
import { useMicroLabWorkspace, type MicroLabClient } from "@/kernel/resources/useMicroLabSession";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";

interface MicroLabProps {
  readonly client: MicroLabClient;
  readonly onSettings: () => void;
}

export function MicroLabSection(props: MicroLabProps) {
  const enabled = useMicroLabEnabled();
  if (!enabled) return null;
  if (!props.client?.available()) {
    return <MicroLabHeader message="Open the local Fullmag workspace to access MicroLab." />;
  }
  return <Activity {...props} />;
}

function Activity({ client, onSettings }: MicroLabProps) {
  const { account, pending, workspace, error, refresh, queue } = useMicroLabWorkspace(client);
  if (!account) {
    return (
      <>
        <MicroLabHeader message="Sign in with your MicroLab account to see Fullmag sessions and tasks.">
          <Button onClick={onSettings} type="button" variant="primary">
            <Settings aria-hidden="true" data-icon="inline-start" size={15} /> Open Settings
          </Button>
        </MicroLabHeader>
        {error && <p role="alert">{error}</p>}
      </>
    );
  }

  return (
    <>
      <MicroLabHeader message={`Signed in as ${account.username}`}>
        <Button disabled={pending !== null} onClick={() => { void refresh(); void queue?.refresh(); }} type="button">
          <RefreshCw aria-hidden="true" data-icon="inline-start" size={15} />
          {pending ? "Refreshing…" : "Refresh"}
        </Button>
      </MicroLabHeader>
      {error && <p role="alert">{error}</p>}
      {queue && <MicroLabQueuePanel queue={queue} refresh={refresh} />}
      {workspace ? (
        <ActivityLists data={workspace} />
      ) : pending ? (
        <p className="fm-start-list-empty" role="status">Loading sessions and tasks…</p>
      ) : null}
    </>
  );
}

function MicroLabHeader({ message, children }: { readonly message: string; readonly children?: ReactNode }) {
  return (
    <header className="fm-start-page-head fm-start-microlab__head">
      <div className="fm-start-page-head__copy">
        <span className="fm-start-page-head__eyebrow">PCSS</span>
        <h1>MicroLab</h1>
        <p>{message}</p>
      </div>
      {children}
    </header>
  );
}

type Job = MicroLabWorkspaceResource["sessions"][number] | MicroLabWorkspaceResource["tasks"][number];

function JobRow({ job }: { readonly job: Job }) {
  const project = ("project_name" in job && job.project_name) || (job.project_id ? `Project #${job.project_id}` : null);
  const scope = [project, job.slurm_job_id ? `Slurm ${job.slurm_job_id}` : `MicroLab #${job.id}`];
  const facts = "mode" in job
    ? [job.mode === "headless" ? "Headless" : job.mode === "remote-controlled" ? "Remote" : "With UI", job.progress === null ? null : `${job.progress}%`]
    : [job.partition, `${job.num_cpus} CPU`, `${job.num_gpus} GPU`, `${job.memory_gb} GB`, `Limit ${job.time_limit}`];
  return (
    <li className="fm-start-microlab__row">
      <div>
        <strong>{job.name}</strong>
        <p>{scope.filter(Boolean).join(" · ")}</p>
      </div>
      <span>{facts.filter(Boolean).join(" · ")}</span>
      <Badge variant={job.status === "RUNNING" ? "success" : "secondary"}>{job.status}</Badge>
    </li>
  );
}

function ActivityLists({ data }: { readonly data: MicroLabWorkspaceResource }) {
  return (
    <div className="fm-start-microlab">
      <section aria-labelledby="fm-microlab-sessions" className="fm-start-section">
        <div className="fm-start-section__head">
          <Monitor aria-hidden="true" size={16} />
          <h2 className="fm-start-section__title" id="fm-microlab-sessions">Interactive sessions</h2>
          <Badge>{data.sessions.length}</Badge>
        </div>
        {data.sessions.length ? (
          <ul>{data.sessions.map((session) => <JobRow job={session} key={session.id} />)}</ul>
        ) : <p className="fm-start-list-empty">No active Fullmag sessions.</p>}
      </section>
      <section aria-labelledby="fm-microlab-tasks" className="fm-start-section">
        <div className="fm-start-section__head">
          <ListChecks aria-hidden="true" size={16} />
          <h2 className="fm-start-section__title" id="fm-microlab-tasks">Tasks</h2>
          {data.tasks_available && <Badge>{data.tasks.length}</Badge>}
        </div>
        <p className="fm-start-list-empty">Headless tasks end after the calculation. Remote workers remain available until stopped or timed out.</p>
        {!data.tasks_available ? (
          <p className="fm-start-list-empty">Fullmag task data is unavailable from MicroLab.</p>
        ) : data.tasks.length ? (
          <ul>{data.tasks.map((task) => <JobRow job={task} key={task.id} />)}</ul>
        ) : <p className="fm-start-list-empty">No active Fullmag tasks.</p>}
      </section>
    </div>
  );
}
