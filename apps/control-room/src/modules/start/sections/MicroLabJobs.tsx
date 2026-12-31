"use client";

import { microLabMessage } from "@/kernel/remote/microLabDisplay";
import {
  ArrowDown,
  ArrowUp,
  ArrowUpDown,
  ArrowUpRight,
  Boxes,
  FileCheck2,
  FolderDown,
  Inbox,
  Laptop,
  Layers,
  Monitor,
  PanelRightOpen,
  RotateCcw,
  Search,
  Square,
  X,
} from "lucide-react";
import { useId, useRef, useState, useSyncExternalStore } from "react";

import { localCopyAvailable, selectCopyFolder } from "@/kernel/resources/microLabCopy";
import type { MicroLabQueue, MicroLabQueueSnapshot } from "@/kernel/resources/microLabQueue";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import {
  InputGroup,
  InputGroupAddon,
  InputGroupButton,
  InputGroupInput,
} from "@/shared/ui/InputGroup";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/shared/ui/Select";

import { JobLog, JobTimeline } from "./MicroLabJobDetails";
import {
  matches,
  sortWorkloads,
  type Phase,
  type SortDirection,
  type Workload,
  type WorkloadSortColumn,
} from "./microLabActivity";

const subscribeNoop = () => () => {};
const noAccess = () => false;
const KIND_ICONS = {
  Remote: Laptop,
  WebUI: Monitor,
  Headless: Layers,
  "With UI": Boxes,
} as const;

export function useCopyFolder(queue: MicroLabQueue) {
  const canCopy = useSyncExternalStore(subscribeNoop, localCopyAvailable, noAccess);
  const [folder, setFolder] = useState<FileSystemDirectoryHandle | null>(null);
  const [pickerError, setPickerError] = useState(false);

  async function pick(taskId?: number, terminal = false) {
    try {
      const chosen = await selectCopyFolder();
      if (taskId) queue.attach(taskId, chosen, { copyOnly: true, terminal });
      else setFolder(chosen);
      setPickerError(false);
    } catch (error) {
      if ((error as Error).name !== "AbortError") setPickerError(true);
    }
  }

  return { canCopy, folder, setFolder, pickerError, pick };
}

type StatusFilterId =
  | "all"
  | "Running"
  | "Queued"
  | "Starting"
  | "Syncing"
  | "Paused"
  | "Completed"
  | "Failed"
  | "Cancelled";

const SORT_LABELS: Record<WorkloadSortColumn, string> = {
  updated: "Updated",
  name: "Workload",
  kind: "Mode",
  project: "Project",
  resources: "Allocation",
  status: "Status",
  id: "ID",
};

const TABLE_COLUMNS: ReadonlyArray<{
  readonly id: WorkloadSortColumn;
  readonly label: string;
}> = [
  { id: "name", label: "Workload" },
  { id: "kind", label: "Mode" },
  { id: "project", label: "Project & Slurm" },
  { id: "resources", label: "Allocation" },
  { id: "status", label: "Status" },
];

export interface MicroLabJobsProps {
  readonly jobs: Workload[];
  readonly empty: string | null;
  readonly compact?: boolean;
  readonly queue: MicroLabQueue;
  readonly waiting: readonly number[];
  readonly view: (id: number) => void;
  readonly selectedKey?: string | null;
  readonly onSelectWorkload?: (workload: Workload) => void;
  readonly onOpenWorkload?: (workload: Workload) => void;
  readonly onCloneToLauncher?: (workload: Workload) => void;
  readonly onRequestCancel?: (workload: Workload) => void;
  readonly transfers?: MicroLabQueueSnapshot["transfers"];
  readonly activeConnections?: MicroLabQueueSnapshot["activeConnections"];
  readonly caption?: string;
  readonly isHistoryView?: boolean;
}

function matchesStatusFilter(
  row: Workload,
  filter: StatusFilterId,
  transfers?: MicroLabQueueSnapshot["transfers"],
): boolean {
  switch (filter) {
    case "all":
      return true;
    case "Running":
      return row.phase === "Running" || row.phase === "Finishing";
    case "Queued":
      return row.phase === "Queued";
    case "Starting":
      return row.phase === "Starting";
    case "Syncing":
      return Boolean(row.sourceKind === "task" && transfers?.[row.id]?.active);
    case "Paused":
      return row.phase === "Paused" || row.phase === "Other";
    case "Completed":
      return row.isCompleted;
    case "Failed":
      return row.isFailure;
    case "Cancelled":
      return row.isTerminal && !row.isCompleted && !row.isFailure;
  }
}

function statusPillTone(job: Workload): "running" | "queued" | "failed" | "paused" | "ended" {
  if (job.isFailure) return "failed";
  if (job.phase === "Running" || job.phase === "Finishing") return "running";
  if (job.phase === "Queued" || job.phase === "Starting") return "queued";
  if (job.phase === "Paused" || job.phase === "Other") return "paused";
  return "ended";
}

function CompactRow({
  job,
  waiting,
  view,
  pick,
  queue,
  snapshot,
}: {
  readonly job: Workload;
  readonly waiting: readonly number[];
  readonly view: (id: number) => void;
  readonly pick?: (id: number, terminal: boolean) => void;
  readonly queue: MicroLabQueue;
  readonly snapshot: MicroLabQueueSnapshot;
}) {
  const Icon = KIND_ICONS[job.kind];
  const web = job.kind === "WebUI" && job.phase === "Running" && job.record ? job.slurm : null;
  const joining = Boolean(web && snapshot.joining.includes(job.id));
  const error = web && snapshot.joinError?.jobId === job.id ? snapshot.joinError.message : null;
  const canOpen = job.kind === "Remote" && ["Running", "Queued", "Starting"].includes(job.phase);
  const actionLabel = waiting.includes(job.id)
    ? "View status"
    : job.phase === "Running"
      ? "Open Remote"
      : "Open when ready";

  return (
    <li
      className="fm-ml-row"
      data-failed={job.isFailure || undefined}
      data-phase={job.phase}
      data-workload={job.kind}
    >
      <span className="fm-ml-row__symbol">
        <Icon aria-hidden="true" size={16} />
      </span>
      <div className="fm-ml-row__name">
        <strong title={job.name}>{job.name}</strong>
        <span>
          {job.kind} · {job.project}
        </span>
        {job.resources && <span>{job.resources}</span>}
      </div>
      <div className="fm-ml-row__identity">
        <span>#{job.id}</span>
        {job.slurm && <span>Slurm {job.slurm}</span>}
      </div>
      <div className="fm-ml-row__state">
        <strong title={job.status}>
          <i aria-hidden="true" />
          {job.record?.next_retry_at
            ? "Retry scheduled"
            : job.phase === "Ended" || job.phase === "Other"
              ? job.status
              : job.phase}
        </strong>
        {job.progress != null && (
          <span className="fm-ml-progress">
            <progress aria-label={`${job.name} progress`} max={100} value={job.progress} />
            {job.progress}%
          </span>
        )}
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
          {canOpen && (
            <Button onClick={() => view(job.id)} size="sm" type="button">
              {actionLabel}
              <ArrowUpRight aria-hidden="true" size={13} />
            </Button>
          )}
          {pick && job.slurm && (
            <Button
              aria-label={`Copy or resume results for ${job.name} #${job.id}`}
              onClick={() => pick(job.id, job.isTerminal)}
              size="icon"
              title="Copy or resume results in a local folder"
              type="button"
              variant="ghost"
            >
              <FolderDown aria-hidden="true" size={15} />
            </Button>
          )}
        </div>
      )}
      {job.record && <JobLog job={job} queue={queue} />}
      <JobTimeline job={job} />
      {error && <p className="fm-ml-row__error" role="alert">{microLabMessage(error)}</p>}
    </li>
  );
}

const COMPACT_PHASES: readonly Phase[] = [
  "Queued",
  "Starting",
  "Running",
  "Finishing",
  "Paused",
  "Other",
];

export function MicroLabJobs({
  jobs,
  empty,
  compact = false,
  queue,
  waiting,
  view,
  selectedKey = null,
  onSelectWorkload,
  onOpenWorkload,
  onCloneToLauncher,
  onRequestCancel,
  transfers,
  activeConnections,
  caption,
  isHistoryView = false,
}: MicroLabJobsProps) {
  const snapshot = useSyncExternalStore(queue.subscribe, queue.snapshot, queue.snapshot);
  const captionId = useId();
  const sortableHintId = useId();
  const searchRef = useRef<HTMLInputElement>(null);
  const [query, setQuery] = useState("");
  const [compactPhase, setCompactPhase] = useState<Phase | null>(null);
  const [statusFilter, setStatusFilter] = useState<StatusFilterId>("all");
  const [kindFilter, setKindFilter] = useState<string>("all");
  const [sortCol, setSortCol] = useState<WorkloadSortColumn>("updated");
  const [sortDir, setSortDir] = useState<SortDirection>("desc");
  const [sortAnnouncement, setSortAnnouncement] = useState("");
  const pageSize = compact ? 6 : 8;
  const [limit, setLimit] = useState(pageSize);
  const { pick, canCopy, pickerError } = useCopyFolder(queue);

  if (!jobs.length) {
    return empty ? (
      <div className="fm-ml-empty">
        <Inbox aria-hidden="true" size={26} strokeWidth={1.5} />
        <p>{empty}</p>
      </div>
    ) : null;
  }

  // Compact launcher side-panel mode (used in ConnectRemoteBackendDialog)
  if (compact) {
    const compactVisible = jobs.filter(
      (row) =>
        (!compactPhase || compactPhase === row.phase) &&
        matches(
          [
            row.name,
            row.kind,
            row.project,
            row.status,
            row.phase,
            `#${row.id}`,
            row.slurm,
            row.resources,
          ].join(" "),
          query,
        ),
    );
    return (
      <div className="fm-ml-jobs fm-ml-jobs--compact">
        <div className="fm-ml-tools">
          {jobs[0]?.phase !== "Ended" && (
            <div aria-label="Filter by status" className="fm-ml-filters" role="group">
              {[null, ...COMPACT_PHASES].map((itemPhase) => {
                const count = itemPhase
                  ? jobs.filter((row) => row.phase === itemPhase).length
                  : jobs.length;
                if (!count && itemPhase !== compactPhase && itemPhase !== "Queued" && itemPhase !== "Running") {
                  return null;
                }
                const label = itemPhase ?? "All";
                return (
                  <Button
                    aria-label={`${label} (${count})`}
                    aria-pressed={compactPhase === itemPhase}
                    key={label}
                    onClick={() => {
                      setCompactPhase(itemPhase);
                      setLimit(pageSize);
                    }}
                    size="sm"
                    type="button"
                    variant="ghost"
                  >
                    {label}
                    <span>{count}</span>
                  </Button>
                );
              })}
            </div>
          )}
          {(jobs.length > pageSize || query) && (
            <label className="fm-ml-search">
              <Search aria-hidden="true" size={14} />
              <Input
                aria-label="Filter jobs"
                onChange={(event) => {
                  setQuery(event.target.value);
                  setLimit(pageSize);
                }}
                placeholder="Name, project, type or ID"
                type="search"
                value={query}
              />
            </label>
          )}
        </div>
        <ul className="fm-ml-list">
          {compactVisible.slice(0, limit).map((job) => (
            <CompactRow
              job={job}
              key={`${job.key}:${job.slurm ?? ""}`}
              pick={canCopy ? pick : undefined}
              queue={queue}
              snapshot={snapshot}
              view={view}
              waiting={waiting}
            />
          ))}
        </ul>
        {compactVisible.length === 0 && (
          <p className="fm-ml-note" role="status">
            No jobs match these filters.
          </p>
        )}
        {compactVisible.length > limit && (
          <Button onClick={() => setLimit(limit + pageSize)} size="sm" type="button">
            Show more · {limit} of {compactVisible.length}
          </Button>
        )}
        {pickerError && (
          <p role="alert">Folder access was denied. Select a writable local folder.</p>
        )}
      </div>
    );
  }

  // Full Compute Hub mode: toolbar (<search>) + MWG sortable responsive table/cards
  const distinctPartitions = Array.from(
    new Set(jobs.map((row) => row.partition).filter((p): p is string => Boolean(p))),
  );

  const filterPills: ReadonlyArray<{
    readonly id: StatusFilterId;
    readonly label: string;
    readonly alwaysShow?: boolean;
  }> = isHistoryView
    ? [
        { id: "all", label: "All", alwaysShow: true },
        { id: "Completed", label: "Completed", alwaysShow: true },
        { id: "Failed", label: "Failed", alwaysShow: true },
        { id: "Cancelled", label: "Cancelled" },
      ]
    : [
        { id: "all", label: "All", alwaysShow: true },
        { id: "Running", label: "Running", alwaysShow: true },
        { id: "Queued", label: "Queued", alwaysShow: true },
        { id: "Starting", label: "Starting" },
        { id: "Syncing", label: "Syncing" },
        { id: "Paused", label: "Paused" },
      ];

  const filtered = jobs.filter((row) => {
    if (!matchesStatusFilter(row, statusFilter, transfers)) return false;
    if (kindFilter !== "all") {
      if (kindFilter.startsWith("partition:")) {
        if (row.partition !== kindFilter.slice("partition:".length)) return false;
      } else if (row.kind !== kindFilter) {
        return false;
      }
    }
    return matches(
      [
        row.name,
        row.kind,
        row.project,
        row.status,
        row.phase,
        `#${row.id}`,
        row.slurm,
        row.partition,
        row.resources,
        row.scriptPath,
        row.errorSummary,
      ]
        .filter(Boolean)
        .join(" "),
      query,
    );
  });

  const sorted = sortWorkloads(filtered, sortCol, sortDir);

  function applySort(nextCol: WorkloadSortColumn, nextDir: SortDirection) {
    setSortCol(nextCol);
    setSortDir(nextDir);
    setSortAnnouncement(
      `Sorted by ${SORT_LABELS[nextCol]}, ${nextDir === "asc" ? "ascending" : "descending"}.`,
    );
  }

  function handleColumnHeaderClick(col: WorkloadSortColumn) {
    const nextDir: SortDirection =
      sortCol === col ? (sortDir === "asc" ? "desc" : "asc") : col === "name" || col === "kind" || col === "project" ? "asc" : "desc";
    applySort(col, nextDir);
  }

  return (
    <div className="fm-ml-jobs fm-ml-jobs--hub">
      <div aria-label="Filter and sort workloads" className="fm-ml-toolbar" role="search">
        <div className="fm-ml-toolbar__primary">
          <InputGroup className="fm-ml-search-group">
            <InputGroupAddon align="inline-start">
              <Search aria-hidden="true" size={14} />
            </InputGroupAddon>
            <InputGroupInput
              aria-label="Filter jobs"
              inputMode="search"
              onChange={(event) => {
                setQuery(event.target.value);
                setLimit(pageSize);
              }}
              onKeyDown={(event) => {
                if (event.nativeEvent.isComposing || event.keyCode === 229) return;
                if (event.key === "Escape" && query) {
                  event.preventDefault();
                  setQuery("");
                }
              }}
              placeholder="Search jobs, projects or IDs"
              ref={searchRef}
              spellCheck={false}
              type="text"
              value={query}
            />
            {query.length > 0 && (
              <InputGroupAddon align="inline-end">
                <InputGroupButton
                  aria-label="Clear search filter"
                  onClick={() => {
                    setQuery("");
                    setLimit(pageSize);
                    searchRef.current?.focus();
                  }}
                  title="Clear search filter"
                >
                  <X aria-hidden="true" size={13} />
                </InputGroupButton>
              </InputGroupAddon>
            )}
          </InputGroup>

          <select
            aria-label="Filter by status"
            className="fm-ml-status-select"
            onChange={(event) => {
              setStatusFilter(event.target.value as StatusFilterId);
              setLimit(pageSize);
            }}
            value={statusFilter}
          >
            {filterPills.map((pill) => {
              const count = jobs.filter((row) => matchesStatusFilter(row, pill.id, transfers)).length;
              if (!count && !pill.alwaysShow && statusFilter !== pill.id) return null;
              return (
                <option key={pill.id} value={pill.id}>
                  {pill.id === "all" ? "All statuses" : pill.label} ({count})
                </option>
              );
            })}
          </select>
        </div>

        <div className="fm-ml-toolbar__secondary">
          <div className="fm-ml-select-wrap">
            <Select
              onValueChange={(value) => {
                setKindFilter(value);
                setLimit(pageSize);
              }}
              value={kindFilter}
            >
              <SelectTrigger aria-label="Filter by mode or partition" density="compact">
                <SelectValue placeholder="All modes" />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="all">All modes</SelectItem>
                <SelectItem value="Remote">Remote Control Room</SelectItem>
                <SelectItem value="WebUI">MicroLab WebUI</SelectItem>
                <SelectItem value="Headless">Headless &amp; Sweeps</SelectItem>
                <SelectItem value="With UI">With UI</SelectItem>
                {distinctPartitions.map((part) => (
                  <SelectItem key={part} value={`partition:${part}`}>
                    Partition: {part}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>

          <div className="fm-ml-sort-controls">
            <div className="fm-ml-select-wrap">
              <Select
                onValueChange={(value) => applySort(value as WorkloadSortColumn, sortDir)}
                value={sortCol}
              >
                <SelectTrigger aria-label="Sort workloads by" density="compact">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {(Object.keys(SORT_LABELS) as WorkloadSortColumn[]).map((col) => (
                    <SelectItem key={col} value={col}>
                      Sort: {SORT_LABELS[col]}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
            <Button
              aria-label={sortDir === "asc" ? "Sort descending" : "Sort ascending"}
              onClick={() => applySort(sortCol, sortDir === "asc" ? "desc" : "asc")}
              size="icon"
              title={sortDir === "asc" ? "Ascending (click for descending)" : "Descending (click for ascending)"}
              type="button"
              variant="secondary"
            >
              {sortDir === "asc" ? (
                <ArrowUp aria-hidden="true" size={14} />
              ) : (
                <ArrowDown aria-hidden="true" size={14} />
              )}
            </Button>
          </div>
        </div>
      </div>

      <div aria-live="polite" className="sr-only" role="status">
        {sortAnnouncement}
      </div>
      <span className="sr-only" id={sortableHintId}>
        Sortable
      </span>

      {sorted.length === 0 ? (
        <div className="fm-ml-empty fm-ml-empty--filtered" role="status">
          <p>No workloads match the active search or status filters.</p>
          {(query || statusFilter !== "all" || kindFilter !== "all") && (
            <Button
              onClick={() => {
                setQuery("");
                setStatusFilter("all");
                setKindFilter("all");
              }}
              size="sm"
              type="button"
              variant="secondary"
            >
              Reset filters
            </Button>
          )}
        </div>
      ) : (
        <div
          aria-labelledby={captionId}
          className="fm-ml-table-region"
          role="region"
          tabIndex={0}
        >
          <table className="fm-ml-table">
            <caption className="sr-only" id={captionId}>
              {caption ?? "MicroLab workloads"}
            </caption>
            <thead>
              <tr>
                {TABLE_COLUMNS.map((col) => {
                  const isActive = sortCol === col.id;
                  return (
                    <th
                      aria-sort={
                        isActive
                          ? sortDir === "asc"
                            ? "ascending"
                            : "descending"
                          : undefined
                      }
                      key={col.id}
                      scope="col"
                    >
                      <button
                        aria-describedby={sortableHintId}
                        className="fm-ml-sort-btn"
                        data-active={isActive || undefined}
                        onClick={() => handleColumnHeaderClick(col.id)}
                        type="button"
                      >
                        <span>{col.label}</span>
                        {isActive ? (
                          sortDir === "asc" ? (
                            <ArrowUp aria-hidden="true" size={12} />
                          ) : (
                            <ArrowDown aria-hidden="true" size={12} />
                          )
                        ) : (
                          <ArrowUpDown aria-hidden="true" className="fm-ml-sort-btn__idle" size={12} />
                        )}
                      </button>
                    </th>
                  );
                })}
                <th className="fm-ml-table__actions-col" scope="col">
                  Actions
                </th>
              </tr>
            </thead>
            <tbody>
              {sorted.slice(0, limit).map((job) => {
                const Icon = KIND_ICONS[job.kind];
                const isSelected = selectedKey === job.key;
                const transfer =
                  job.sourceKind === "task" ? transfers?.[job.id] : undefined;
                const isConnectedRemote =
                  job.kind === "Remote" && Boolean(activeConnections?.[job.id]);
                const isWaitingRemote =
                  job.kind === "Remote" && waiting.includes(job.id);
                const canOpenRemote =
                  job.kind === "Remote" &&
                  ["Running", "Queued", "Starting"].includes(job.phase);
                const webSlurm =
                  job.kind === "WebUI" && job.phase === "Running" && job.record
                    ? job.slurm
                    : null;
                const isJoiningWebUi = Boolean(webSlurm && snapshot.joining.includes(job.id));
                const isJoinedWebUi = Boolean(webSlurm && snapshot.joined.includes(job.id));
                const joinError =
                  webSlurm && snapshot.joinError?.jobId === job.id
                    ? snapshot.joinError.message
                    : null;
                const canOpenWebUi =
                  job.kind === "WebUI" && !job.isTerminal && Boolean(job.accessUrl);
                const tone = statusPillTone(job);
                const domainKind =
                  job.kind === "Headless" ? "study" : "visualization";

                return (
                  <tr
                    className="fm-ml-tr"
                    data-failure={job.isFailure || undefined}
                    data-phase={job.phase}
                    data-selected={isSelected || undefined}
                    data-workload={job.kind}
                    key={`${job.key}:${job.slurm ?? ""}`}
                  >
                    <td className="fm-ml-td fm-ml-td--name" data-label="Workload">
                      <button
                        aria-expanded={isSelected}
                        className="fm-ml-tr__select-btn"
                        onClick={() => onSelectWorkload?.(job)}
                        type="button"
                      >
                        <span
                          aria-hidden="true"
                          className="fm-ml-tr__icon"
                          data-domain={domainKind}
                        >
                          <Icon size={15} />
                        </span>
                        <span className="fm-ml-tr__title-group">
                          <strong className="fm-ml-tr__title" title={job.name}>
                            {job.name}
                          </strong>
                          {(job.scriptPath || job.errorSummary) && (
                            <span className="fm-ml-tr__sub" title={job.errorSummary ? microLabMessage(job.errorSummary) : job.scriptPath ?? undefined}>
                              {job.isFailure && job.errorSummary
                                ? microLabMessage(job.errorSummary)
                                : job.scriptPath}
                            </span>
                          )}
                        </span>
                      </button>
                      <JobTimeline job={job} />
                      {joinError && (
                        <p className="fm-ml-row__error" role="alert">
                          {microLabMessage(joinError)}
                        </p>
                      )}
                    </td>

                    <td className="fm-ml-td fm-ml-td--kind" data-label="Mode">
                      <div className="fm-ml-kind-group">
                        <span className="fm-ml-kind-chip" data-domain={domainKind}>
                          {job.temporaryEngine ? "Compute Engine" : job.kind}
                        </span>
                        {job.partition && (
                          <span
                            className="fm-ml-partition-tag"
                            data-gpu={job.partition === "proxima" || undefined}
                          >
                            {job.partition}
                          </span>
                        )}
                      </div>
                    </td>

                    <td className="fm-ml-td fm-ml-td--project" data-label="Project & Slurm">
                      <div className="fm-ml-project-cell">
                        <span className="fm-ml-project-cell__name" title={job.project}>
                          {job.project}
                        </span>
                        <span className="fm-ml-project-cell__ids">
                          #{job.id}
                          {job.slurm ? ` · Slurm ${job.slurm}` : ""}
                        </span>
                      </div>
                    </td>

                    <td className="fm-ml-td fm-ml-td--resources" data-label="Allocation">
                      <span className="fm-ml-resources-text" title={job.resources ?? undefined}>
                        {job.resources ?? "Standard"}
                      </span>
                    </td>

                    <td className="fm-ml-td fm-ml-td--status" data-label="Status">
                      <div className="fm-ml-status-cell">
                        <span
                          className="fm-ml-status-pill"
                          data-tone={tone}
                          title={job.status}
                        >
                          <i aria-hidden="true" />
                          {job.record?.next_retry_at
                            ? "Retry scheduled"
                            : job.phase === "Ended" || job.phase === "Other"
                              ? job.status
                              : job.phase}
                        </span>
                        {job.progress != null && (
                          <span className="fm-ml-progress">
                            <progress
                              aria-label={`${job.name} progress`}
                              max={100}
                              value={job.progress}
                            />
                            <span>{job.progress}%</span>
                          </span>
                        )}
                        {transfer?.verified && (
                          <Badge variant="success">
                            <FileCheck2 aria-hidden="true" size={11} />
                            Synced
                          </Badge>
                        )}
                      </div>
                    </td>

                    <td className="fm-ml-td fm-ml-td--actions" data-label="Actions">
                      <div className="fm-ml-row-actions">
                        {webSlurm && (
                          <Button
                            disabled={isJoiningWebUi}
                            onClick={() =>
                              void queue.join({
                                jobId: job.id,
                                slurmJobId: webSlurm,
                                name: job.name,
                              })
                            }
                            size="sm"
                            type="button"
                            variant="primary"
                          >
                            {isJoiningWebUi
                              ? "Connecting…"
                              : isJoinedWebUi
                                ? "Open tab"
                                : "Connect"}
                            <ArrowUpRight aria-hidden="true" size={13} />
                          </Button>
                        )}

                        {canOpenRemote && (
                          <Button
                            onClick={() =>
                              onOpenWorkload ? onOpenWorkload(job) : view(job.id)
                            }
                            size="sm"
                            type="button"
                            variant={job.phase === "Running" ? "primary" : "secondary"}
                          >
                            {isConnectedRemote
                              ? "Open tab"
                              : isWaitingRemote
                                ? "Connecting…"
                                : job.phase === "Running"
                                  ? "Open"
                                  : "Watch"}
                            <ArrowUpRight aria-hidden="true" size={13} />
                          </Button>
                        )}

                        {!webSlurm && canOpenWebUi && onOpenWorkload && (
                          <Button
                            onClick={() => onOpenWorkload(job)}
                            size="sm"
                            type="button"
                            variant="secondary"
                          >
                            WebUI
                            <ArrowUpRight aria-hidden="true" size={13} />
                          </Button>
                        )}

                        {canCopy && job.sourceKind === "task" && (
                          <Button
                            aria-label={`Sync results folder for ${job.name} #${job.id}`}
                            onClick={() => void pick(job.id, job.isTerminal)}
                            size="icon"
                            title="Copy or resume SHA-256 verified results to a local folder"
                            type="button"
                            variant="ghost"
                          >
                            <FolderDown aria-hidden="true" size={14} />
                          </Button>
                        )}

                        {onSelectWorkload && (
                          <Button
                            aria-label={`Inspect ${job.name} #${job.id}`}
                            aria-pressed={isSelected}
                            onClick={() => onSelectWorkload(job)}
                            size="sm"
                            title="Inspect workload telemetry and logs"
                            type="button"
                            variant={isSelected ? "secondary" : "ghost"}
                          >
                            <PanelRightOpen aria-hidden="true" size={13} />
                            <span className="fm-ml-row-actions__label">Inspect</span>
                          </Button>
                        )}

                        {job.isTerminal && !job.temporaryEngine && onCloneToLauncher && (
                          <Button
                            aria-label={`Retry or clone ${job.name} #${job.id}`}
                            onClick={() => onCloneToLauncher(job)}
                            size="icon"
                            title="Clone or retry in launcher"
                            type="button"
                            variant="ghost"
                          >
                            <RotateCcw aria-hidden="true" size={14} />
                          </Button>
                        )}

                        {!job.isTerminal && onRequestCancel && (
                          <Button
                            aria-label={`Cancel ${job.name} #${job.id}`}
                            onClick={() => onRequestCancel(job)}
                            size="icon"
                            title="Cancel workload"
                            type="button"
                            variant="ghost"
                          >
                            <Square aria-hidden="true" size={13} />
                          </Button>
                        )}
                      </div>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}

      {sorted.length > 0 && (
        <div className="fm-ml-pagination">
          <span role="status">Showing {Math.min(limit, sorted.length)} of {sorted.length} {sorted.length === 1 ? "job" : "jobs"}</span>
          {sorted.length > limit && (
            <Button onClick={() => setLimit(limit + pageSize)} size="sm" type="button">Show more</Button>
          )}
        </div>
      )}

      {pickerError && (
        <p className="fm-ml-auth-form__error" role="alert">
          Folder access was denied. Select a writable local folder.
        </p>
      )}
    </div>
  );
}
