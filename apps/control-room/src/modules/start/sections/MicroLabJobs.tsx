"use client";

import { useState, useSyncExternalStore } from "react";
import { ArrowUpRight, Boxes, FolderDown, Inbox, Layers, Laptop, Monitor, Search } from "lucide-react";

import { localCopyAvailable, selectCopyFolder } from "@/kernel/resources/microLabCopy";
import type { MicroLabQueue } from "@/kernel/resources/microLabQueue";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";

import { JobLog, JobTimeline } from "./MicroLabJobDetails";
import { matches, type Phase, type Workload } from "./microLabActivity";

const subscribe = () => () => {};
const noAccess = () => false;
const icons = { Remote: Laptop, WebUI: Monitor, Headless: Layers, "With UI": Boxes };

export function useCopyFolder(queue: MicroLabQueue) {
  const canCopy = useSyncExternalStore(subscribe, localCopyAvailable, noAccess);
  const [folder, setFolder] = useState<FileSystemDirectoryHandle | null>(null);
  const [pickerError, setPickerError] = useState(false);
  async function pick(taskId?: number) {
    try {
      const chosen = await selectCopyFolder();
      if (taskId) queue.attach(taskId, chosen, true);
      else setFolder(chosen);
      setPickerError(false);
    } catch (error) {
      if ((error as Error).name !== "AbortError") setPickerError(true);
    }
  }
  return { canCopy, folder, setFolder, pickerError, pick };
}

type JobActions = {
  queue: MicroLabQueue;
  waiting: readonly number[];
  view: (id: number) => void;
};

function Row({ job, waiting, view, pick, queue, snapshot }: JobActions & {
  snapshot: ReturnType<MicroLabQueue["snapshot"]>;
  job: Workload;
  pick?: (id: number) => void;
}) {
  const Icon = icons[job.kind];
  const web = job.kind === "WebUI" && job.phase === "Running" && job.record && job.slurm;
  const joining = !!web && snapshot.joining.includes(job.id);
  const error = web && snapshot.joinError?.jobId === job.id ? snapshot.joinError.message : null;
  const canOpen = job.kind === "Remote" && ["Running", "Queued", "Starting"].includes(job.phase);
  const action = waiting.includes(job.id) ? "View status" : job.phase === "Running" ? "Open Remote" : "Open when ready";
  return (
    <li className="fm-ml-row" data-workload={job.kind} data-phase={job.phase} data-failed={job.phase === "Ended" && !["COMPLETED", "CANCELLED"].includes(job.status)}>
      <span className="fm-ml-row__symbol"><Icon size={17} aria-hidden="true" /></span>
      <div className="fm-ml-row__name">
        <strong title={job.name}>{job.name}</strong>
        <span>{job.kind} · {job.project}</span>
        {job.resources && <span>{job.resources}</span>}
      </div>
      <div className="fm-ml-row__identity">
        <span>#{job.id}</span>
        {job.slurm && <span>Slurm {job.slurm}</span>}
      </div>
      <div className="fm-ml-row__state">
        <strong title={job.status}><i aria-hidden="true" />{job.record?.next_retry_at ? "Retry scheduled" : job.phase === "Ended" || job.phase === "Other" ? job.status :
          job.phase}</strong>
        {job.progress != null && <span className="fm-ml-progress">
          <progress value={job.progress} max={100} aria-label={`${job.name} progress`} />{job.progress}%
        </span>}
      </div>
      {web && <div className="fm-ml-row__actions">
        <Button size="sm" type="button" disabled={joining} onClick={() => void queue.join({
          jobId: job.id, slurmJobId: web, name: job.name,
        })}>
          {joining ? "Connecting…" : snapshot.joined.includes(job.id) ? "Open tab" : "Connect"}
          <ArrowUpRight size={13} aria-hidden="true" />
        </Button>
      </div>}
      {job.kind === "Remote" && (canOpen || (pick && job.slurm)) && (
        <div className="fm-ml-row__actions">
          {canOpen && <Button size="sm" type="button" onClick={() => view(job.id)}>
            {action}<ArrowUpRight size={13} aria-hidden="true" />
          </Button>}
          {pick && job.slurm && <Button size="icon" type="button" variant="ghost" title="Copy or resume results in a local folder"
            aria-label={`Copy or resume results for ${job.name} #${job.id}`} onClick={() => pick(job.id)}>
            <FolderDown size={15} aria-hidden="true" />
          </Button>}
        </div>
      )}
      {job.record && <JobLog job={job} queue={queue} />}
      <JobTimeline job={job} />
      {error && <p className="fm-ml-row__error" role="alert">{error}</p>}
    </li>
  );
}

const phases: Phase[] = ["Queued", "Starting", "Running", "Finishing", "Paused", "Other"];

export function MicroLabJobs({ jobs, empty, compact = false, ...actions }: JobActions & {
  jobs: Workload[];
  empty: string | null;
  compact?: boolean;
}) {
  const snapshot = useSyncExternalStore(actions.queue.subscribe, actions.queue.snapshot, actions.queue.snapshot);
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<Phase | null>(null);
  const size = compact ? 6 : 20;
  const [limit, setLimit] = useState(size);
  const { pick, canCopy, pickerError } = useCopyFolder(actions.queue);
  const visible = jobs.filter(row => (!filter || filter === row.phase) && matches(
    [row.name, row.kind, row.project, row.status, row.phase, "#" + row.id, row.slurm, row.resources].join(" "), query,
  ));
  if (!jobs.length) return empty ? (
    <div className="fm-ml-empty">
      <Inbox aria-hidden="true" size={26} strokeWidth={1.5} />
      <p>{empty}</p>
    </div>
  ) : null;
  return (
    <div className="fm-ml-jobs">
      <div className="fm-ml-tools">
        {jobs[0]?.phase !== "Ended" && <div role="group" aria-label="Filter by status" className="fm-ml-filters">
          {[null, ...phases].map(phase => {
            const count = phase ? jobs.filter(row => row.phase === phase).length : jobs.length;
            if (!count && phase !== filter && phase !== "Queued" && phase !== "Running") return null;
            const label = phase ?? "All";
            return (
              <Button key={label} type="button" variant="ghost" size="sm" aria-pressed={filter === phase}
                aria-label={`${label} (${count})`} onClick={() => { setFilter(phase); setLimit(size); }}>
                {label}<span>{count}</span>
              </Button>
            );
          })}
        </div>}
        {(!compact || jobs.length > size || query) && <label className="fm-ml-search">
          <Search size={14} aria-hidden="true" />
          <Input type="search" aria-label="Filter jobs" placeholder="Name, project, type or ID" value={query}
            onChange={event => { setQuery(event.target.value); setLimit(size); }} />
        </label>}
      </div>
      <ul className="fm-ml-list">
        {visible.slice(0, limit).map(job =>
          <Row key={job.key + ":" + job.slurm} job={job} {...actions} snapshot={snapshot} pick={canCopy ? pick : undefined} />)}
      </ul>
      {visible.length === 0 && <p className="fm-ml-note" role="status">No jobs match these filters.</p>}
      {visible.length > limit && <Button size="sm" type="button" onClick={() => setLimit(limit + size)}>
        Show more · {limit} of {visible.length}
      </Button>}
      {pickerError && <p role="alert">Folder access was denied. Select a writable local folder.</p>}
    </div>
  );
}
