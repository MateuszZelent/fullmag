"use client";

import { microLabMessage } from "@/kernel/remote/microLabDisplay";
import {
  AlertTriangle,
  ArrowUpRight,
  Boxes,
  Check,
  ChevronRight,
  Copy,
  FileCheck2,
  FolderDown,
  Laptop,
  Layers,
  Monitor,
  RefreshCw,
  RotateCcw,
  Square,
  X,
} from "lucide-react";
import { useEffect, useRef, useState } from "react";

import type { MicroLabLogReply } from "@/kernel/api/apiTypes";
import type { MicroLabQueue, MicroLabQueueSnapshot } from "@/kernel/resources/microLabQueue";
import type { MicroLabInspectTab } from "@/kernel/resources/useMicroLabSession";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/shared/ui/Tabs";
import { TooltipProvider } from "@/shared/ui/Tooltip";

import { JobTimeline } from "./MicroLabJobDetails";
import { formatDurationMs, phaseFromStatus, type Workload } from "./microLabActivity";

export interface MicroLabWorkloadInspectorProps {
  readonly workload: Workload;
  readonly queue: MicroLabQueue;
  readonly queueSnapshot: MicroLabQueueSnapshot;
  readonly initialTab?: MicroLabInspectTab;
  readonly embeddedInSheet?: boolean;
  readonly onClose: () => void;
  readonly onOpenWorkload: (workload: Workload) => void;
  readonly onPickSyncFolder?: (taskId: number, terminal: boolean) => void;
  readonly onCloneToLauncher?: (workload: Workload) => void;
  readonly onRequestCancel: (workload: Workload) => void;
}

const KIND_ICONS = {
  Remote: Laptop,
  WebUI: Monitor,
  Headless: Layers,
  "With UI": Boxes,
} as const;

type InspectorStateTone = "ok" | "info" | "warn" | "err";

function statePillTone(workload: Workload): InspectorStateTone | undefined {
  if (workload.isFailure) return "err";
  switch (workload.phase) {
    case "Running":
    case "Finishing":
      return "ok";
    case "Queued":
    case "Starting":
      return "info";
    case "Paused":
    case "Other":
      return "warn";
    case "Ended":
      return undefined;
  }
}

function PublishedFiles({ queue, taskId }: { queue: MicroLabQueue; taskId: number }) {
  const request = useRef<AbortController | null>(null);
  const [result, setResult] = useState<{ queue: MicroLabQueue; message: string | null } | null>(null);
  const current = result?.queue === queue ? result : null;
  const checking = current?.message === null;
  useEffect(() => () => request.current?.abort(), [queue, taskId]);

  async function check() {
    request.current?.abort();
    const controller = new AbortController();
    request.current = controller;
    const setMessage = (message: string | null) => setResult({ queue, message });
    setMessage(null);
    try {
      const { count, more } = await queue.publishedFiles(taskId, controller.signal);
      if (controller.signal.aborted) return;
      if (count === 0) {
        setMessage(more ? "The first page is empty. Later pages may contain files."
          : "No completed results are available to sync.");
        return;
      }
      setMessage(`${more ? "At least " : ""}${count} published ${count === 1 ? "file" : "files"} available to sync.`);
    } catch {
      if (!controller.signal.aborted) setMessage("Could not check published files. Try again.");
    }
  }

  return (
    <div className="fm-ml-log-empty">
      <Button disabled={checking} onClick={check} size="sm" type="button" variant="secondary">
        <RefreshCw aria-hidden="true" data-icon="inline-start" size={14} />
        Check published files
      </Button>
      <p role="status">
        {checking ? "Checking…" : current?.message ?? "Check for completed results without downloading files."}
      </p>
    </div>
  );
}

function exitCodeMeaning(exitCode: number | null | undefined): string | null {
  if (exitCode == null) return null;
  if (exitCode === 0) return "Allocation exit code 0";
  if (exitCode === 137) return "SIGKILL (137) — typically Slurm cgroup Out-Of-Memory or walltime kill";
  if (exitCode === 143) return "SIGTERM (143) — cancelled or Slurm job preemption";
  if (exitCode === 139) return "SIGSEGV (139) — native segmentation fault";
  return `Non-zero exit (${exitCode})`;
}

function formatTimestamp(ms: number | null | undefined): string {
  if (!ms || !Number.isFinite(ms)) return "—";
  return new Date(ms).toLocaleString(undefined, {
    dateStyle: "short",
    timeStyle: "medium",
  });
}

export function MicroLabWorkloadInspector({
  workload,
  queue,
  queueSnapshot,
  initialTab,
  embeddedInSheet = false,
  onClose,
  onOpenWorkload,
  onPickSyncFolder,
  onCloneToLauncher,
  onRequestCancel,
}: MicroLabWorkloadInspectorProps) {
  const [scrolled, setScrolled] = useState(false);
  const scopeKey = `${workload.key}:${initialTab ?? ""}`;
  const defaultTab: MicroLabInspectTab =
    initialTab ?? (workload.isFailure ? "diagnostics" : "overview");
  const [tabState, setTabState] = useState<{
    readonly scopeKey: string;
    readonly tab: MicroLabInspectTab;
  }>({ scopeKey, tab: defaultTab });
  const activeTab = tabState.scopeKey === scopeKey ? tabState.tab : defaultTab;
  const setActiveTab = (next: MicroLabInspectTab) => {
    setTabState({ scopeKey, tab: next });
  };
  const [copiedDiagnostics, setCopiedDiagnostics] = useState(false);
  const [clockMs, setClockMs] = useState(() => Date.now());
  const [pcssLogState, setPcssLogState] = useState<{
    readonly key: string;
    readonly value: MicroLabLogReply | "loading" | "error";
  } | null>(null);

  // Lazy-fetch task details / exception tails when inspecting a task workload.
  useEffect(() => {
    if (workload.sourceKind !== "task") return;
    const controller = new AbortController();
    void queue.fetchTaskDetails(workload.id, controller.signal);
    return () => controller.abort();
  }, [queue, workload.sourceKind, workload.id, workload.status, workload.slurm]);

  // Fetch a queue log only for a MicroLab activity record.
  const logScopeKey = `${workload.key}:${workload.slurm ?? ""}:${workload.status}`;
  useEffect(() => {
    if (!workload.record) return;
    let cancelled = false;
    const target = workload.kind === "WebUI" ? "session" : "task";
    queue
      .readLog(target, workload.id, workload.slurm)
      .then((reply) => {
        if (!cancelled) setPcssLogState({ key: logScopeKey, value: reply });
      })
      .catch(() => {
        if (!cancelled) setPcssLogState({ key: logScopeKey, value: "error" });
      });
    return () => {
      cancelled = true;
    };
  }, [queue, workload.record, workload.kind, workload.id, workload.slurm, logScopeKey]);

  const pcssLog =
    pcssLogState?.key === logScopeKey && typeof pcssLogState.value === "object"
      ? pcssLogState.value
      : null;
  const pcssLogLoading = Boolean(workload.record && pcssLogState?.key !== logScopeKey);

  const details =
    workload.sourceKind === "task" ? queueSnapshot.detailsByTaskId[workload.id] : undefined;
  const detailsLoading =
    (workload.sourceKind === "task" && queueSnapshot.detailsLoadingId === workload.id) ||
    pcssLogLoading;
  const transfer =
    workload.sourceKind === "task" ? queueSnapshot.transfers[workload.id] : undefined;

  const exitCode = details?.exit_code ?? workload.exitCode;
  const stateReason = details?.state_reason ?? workload.stateReason;
  const errorSummary = details?.error_summary ?? workload.errorSummary;
  const errorDetails = details?.error_details ?? workload.errorDetails;
  const pcssDiagnostic = pcssLog?.diagnostic || null;
  const stderrTail = pcssLog?.stderr || details?.stderr_tail || null;
  const stdoutTail = pcssLog?.stdout || details?.stdout_tail || null;
  const startedAtMs = details?.started_at_ms ?? workload.startedAtMs;
  const endedAtMs = details?.ended_at_ms ?? workload.endedAtMs;

  useEffect(() => {
    if (startedAtMs == null || endedAtMs != null) return;
    const id = window.setInterval(() => setClockMs(Date.now()), 1_000);
    return () => window.clearInterval(id);
  }, [startedAtMs, endedAtMs]);

  const elapsedMs =
    startedAtMs != null ? Math.max(0, (endedAtMs ?? clockMs) - startedAtMs) : null;

  const hasDiagnostics = Boolean(
    workload.isFailure || errorSummary || errorDetails || stderrTail || stateReason || pcssDiagnostic,
  );

  const terminal = workload.isTerminal;
  const status = terminal && details && phaseFromStatus(details.status) === "Ended"
    ? details.status : workload.status;
  const completed = workload.isCompleted && status.toUpperCase() === "COMPLETED"
    && (exitCode == null || exitCode === 0);
  const stopped = terminal && !completed;
  const canJoinWebUi =
    workload.kind === "WebUI" &&
    workload.phase === "Running" &&
    Boolean(workload.record && workload.slurm);
  const canOpenInteractive =
    !terminal &&
    (workload.kind === "Remote" ||
      canJoinWebUi ||
      (workload.kind === "WebUI" && Boolean(workload.accessUrl)));
  const isWaitingRemote =
    workload.kind === "Remote" && queueSnapshot.waiting.includes(workload.id);
  const isConnectedRemote =
    workload.kind === "Remote" && Boolean(queueSnapshot.activeConnections[workload.id]);

  const stepIndex = terminal
    ? transfer?.verified
      ? 4
      : 3
    : workload.phase === "Running" || workload.phase === "Finishing"
      ? 2
      : workload.phase === "Starting"
        ? 1
        : 0;

  const executionStarted = startedAtMs != null || completed;
  const finishedSteps = [
    stepIndex > 0,
    terminal ? Boolean(workload.slurm) || executionStarted : stepIndex > 1,
    terminal && executionStarted,
    completed,
    Boolean(transfer?.verified),
  ];
  const pipelineStages = [
    "Submitted to MicroLab queue",
    "Slurm allocation provisioned",
    workload.kind === "Headless" ? "Executing headless calculation" : "Interactive runtime active",
    stopped
      ? `Allocation ended (${status})`
      : completed
        ? "Allocation completed"
        : "Completion checkpoint",
    transfer?.verified
      ? `Verified SHA-256 in ${transfer.folderName}`
      : transfer?.active
        ? `Syncing to ${transfer.folderName}…`
        : "Local SHA-256 folder sync (optional)",
  ];

  async function handleCopyDiagnostics() {
    const reportLines = [
      `Workload: ${workload.name} (${workload.kind} #${workload.id})`,
      `Project: ${workload.project}`,
      `Status: ${status} (${terminal ? "Ended" : workload.phase})`,
      workload.slurm ? `Slurm Job ID: ${workload.slurm}` : null,
      workload.partition ? `Partition: ${workload.partition}` : null,
      workload.resources ? `Resources: ${workload.resources}` : null,
      exitCode != null ? `Exit Code: ${exitCode} (${exitCodeMeaning(exitCode)})` : null,
      stateReason ? `State Reason: ${stateReason}` : null,
      errorSummary ? `Error Summary: ${errorSummary}` : null,
      errorDetails ? `\n--- Exception Details ---\n${errorDetails}` : null,
      stderrTail ? `\n--- stderr (tail) ---\n${stderrTail}` : null,
      stdoutTail ? `\n--- stdout (tail) ---\n${stdoutTail}` : null,
    ].filter(Boolean);
    try {
      await navigator.clipboard?.writeText(reportLines.join("\n"));
      setCopiedDiagnostics(true);
      window.setTimeout(() => setCopiedDiagnostics(false), 2_000);
    } catch {
      // Clipboard API may be restricted in non-secure test environments.
    }
  }

  const KindIcon = KIND_ICONS[workload.kind];
  const domainAttr = workload.kind === "Headless" ? "study" : "visualization";
  const pillTone = stopped ? "err" : statePillTone(workload);
  const statusText = terminal || workload.phase === "Other" ? status : workload.phase;

  const resourceFact =
    [
      workload.numGpus ? `${workload.numGpus} GPU` : null,
      workload.numCpus ? `${workload.numCpus} CPU` : null,
      workload.memoryGb ? `${workload.memoryGb} GB` : null,
    ]
      .filter(Boolean)
      .join(" · ") || "Standard";

  return (
    <TooltipProvider delayDuration={250}>
      <aside
        aria-label={`Workload inspector for ${workload.name}`}
        className="fm-ml-inspector"
        data-kind={workload.kind}
      >
        <div
          className="fm-inspector !bg-transparent"
          data-domain={domainAttr}
          data-slot="inspector-root"
        >
          {/* Slots 1–4: Canonical Sticky Inspector Header */}
          <div
            className="fm-inspector__header"
            data-scrolled={scrolled ? "true" : "false"}
            data-slot="inspector-header"
          >
            {/* Slot 1 — Breadcrumb Path & Header Actions */}
            <div className="fm-inspector__path-bar" data-slot="inspector-path-bar">
              <nav aria-label="Workload breadcrumb" className="fm-inspector__breadcrumbs">
                <ol className="fm-inspector__breadcrumb-list">
                  {["MicroLab", workload.kind, `#${workload.id}`].map((crumb, index) => (
                    <li className="fm-inspector__breadcrumb-item" key={`${index}:${crumb}`}>
                      {index > 0 && (
                        <ChevronRight
                          aria-hidden="true"
                          className="fm-inspector__breadcrumb-separator"
                          size={12}
                        />
                      )}
                      <span
                        aria-current={index === 2 ? "page" : undefined}
                        className="fm-inspector__breadcrumb"
                      >
                        {crumb}
                      </span>
                    </li>
                  ))}
                </ol>
              </nav>
              <div className="fm-inspector__path-actions">
                {workload.sourceKind === "task" && (
                  <Button
                    aria-label="Refresh workload diagnostics"
                    disabled={detailsLoading}
                    onClick={() => void queue.fetchTaskDetails(workload.id)}
                    size="icon"
                    title="Refresh workload diagnostics"
                    type="button"
                    variant="ghost"
                  >
                    <RefreshCw aria-hidden="true" size={13} />
                  </Button>
                )}
                {!embeddedInSheet && (
                  <Button
                    aria-label="Close workload inspector"
                    onClick={onClose}
                    size="icon"
                    title="Close inspector"
                    type="button"
                    variant="ghost"
                  >
                    <X aria-hidden="true" size={14} />
                  </Button>
                )}
              </div>
            </div>

            {/* Slot 2 — Identity & Semantic Status Pill */}
            <div className="fm-inspector__identity" data-slot="inspector-identity">
              <span aria-hidden="true" className="fm-inspector__identity-icon">
                <KindIcon size={15} />
              </span>
              <div className="fm-inspector__identity-copy">
                <h2 className="fm-inspector__title" title={workload.name}>
                  {workload.name}
                </h2>
                <div className="fm-inspector__subtitle">
                  <span title={workload.project}>{workload.project}</span>
                </div>
              </div>
              <span
                className="fm-inspector-state-pill"
                data-slot="inspector-state-pill"
                data-tone={pillTone}
              >
                <span aria-hidden="true" className="fm-inspector-state-pill__dot" />
                <span>{statusText}</span>
              </span>
            </div>

            {/* Slot 3 — Key Facts Strip */}
            <div
              className="fm-inspector__facts-wrap"
              data-collapsed={scrolled ? "true" : "false"}
              data-slot="inspector-facts-wrap"
            >
              <div className="fm-inspector__facts-inner">
                <dl className="fm-inspector__facts" data-slot="inspector-facts">
                  <div className="fm-inspector__fact">
                    <dt className="fm-inspector__fact-label">Slurm ID</dt>
                    <dd className="fm-inspector__fact-value" data-tone="neutral">
                      {workload.slurm ?? "Pending"}
                    </dd>
                  </div>
                  <div className="fm-inspector__fact">
                    <dt className="fm-inspector__fact-label">Partition</dt>
                    <dd className="fm-inspector__fact-value" data-tone="neutral">
                      {workload.partition ?? "—"}
                    </dd>
                  </div>
                  <div className="fm-inspector__fact">
                    <dt className="fm-inspector__fact-label">Allocation</dt>
                    <dd className="fm-inspector__fact-value" data-tone="neutral">
                      {resourceFact}
                    </dd>
                  </div>
                  <div className="fm-inspector__fact">
                    <dt className="fm-inspector__fact-label">
                      {exitCode != null ? "Exit code" : "Walltime"}
                    </dt>
                    <dd className="fm-inspector__fact-value" data-tone="neutral">
                      {exitCode != null ? String(exitCode) : (workload.timeLimit ?? "—")}
                    </dd>
                  </div>
                </dl>
              </div>
            </div>

            {/* Slot 4 — Inspector Mode Tabs */}
            <div data-slot="inspector-mode-tabs">
              <Tabs
                onValueChange={(val) => setActiveTab(val as MicroLabInspectTab)}
                value={activeTab}
              >
                <TabsList
                  aria-label="Workload inspector views"
                  className="fm-ml-inspector__tabs"
                  presentation="segmented"
                >
                  <TabsTrigger value="overview">Overview</TabsTrigger>
                  <TabsTrigger value="diagnostics">
                    Diagnostics
                    {hasDiagnostics && (
                      <span
                        aria-hidden="true"
                        className="fm-ml-inspector__tab-dot"
                        data-danger={workload.isFailure || undefined}
                      />
                    )}
                  </TabsTrigger>
                  <TabsTrigger value="files">
                    Files{transfer?.files.length ? ` (${transfer.files.length})` : ""}
                  </TabsTrigger>
                </TabsList>
              </Tabs>
            </div>
          </div>

          {/* Slots 5–7 — Scrollable Body */}
          <div
            className="fm-inspector__scroll fm-ml-inspector__scroll"
            data-slot="inspector-scroll"
            onScroll={(event) => {
              const y = event.currentTarget.scrollTop;
              if (!scrolled && y > 40) setScrolled(true);
              else if (scrolled && y < 4) setScrolled(false);
            }}
          >
            {workload.isFailure && (
              <div
                className="fm-inspector__notices fm-ml-inspector__failure-banner"
                data-slot="inspector-notices"
                role="alert"
              >
                <AlertTriangle aria-hidden="true" size={15} />
                <div>
                  <strong>{microLabMessage(errorSummary ?? stateReason ?? `Workload failed (${status})`)}</strong>
                  {exitCode != null && <p>{exitCodeMeaning(exitCode)}</p>}
                </div>
              </div>
            )}

            <Tabs
              onValueChange={(val) => setActiveTab(val as MicroLabInspectTab)}
              value={activeTab}
            >
              <TabsContent value="overview">
                <div className="fm-ml-inspector__section">
                  <h3 className="fm-ml-inspector__section-title">Execution &amp; Sync Pipeline</h3>
                  <ol className="fm-ml-stepper">
                    {pipelineStages.map((label, idx) => {
                      const done = finishedSteps[idx];
                      const current = idx === stepIndex;
                      const failedStep = idx === 3 && stopped;
                      return (
                        <li
                          aria-current={current ? "step" : undefined}
                          className="fm-ml-stepper__item"
                          data-current={current || undefined}
                          data-done={done || undefined}
                          data-failed={failedStep || undefined}
                          key={label}
                        >
                          <span className="fm-ml-stepper__bullet" aria-hidden="true">
                            {done ? <Check size={11} /> : idx + 1}
                          </span>
                          <span>{label}</span>
                        </li>
                      );
                    })}
                  </ol>
                </div>

                <div className="fm-ml-inspector__section">
                  <h3 className="fm-ml-inspector__section-title">Telemetry &amp; Provenance</h3>
                  <JobTimeline job={workload} />
                  <dl className="fm-ml-kv-list">
                    <div>
                      <dt>Workload ID</dt>
                      <dd>#{workload.id}</dd>
                    </div>
                    <div>
                      <dt>Execution mode</dt>
                      <dd>{workload.temporaryEngine ? "Compute Engine · temporary scratch" : workload.kind}</dd>
                    </div>
                    {workload.scriptPath && (
                      <div>
                        <dt>Script path</dt>
                        <dd className="fm-ml-mono">{workload.scriptPath}</dd>
                      </div>
                    )}
                    {workload.progress != null && (
                      <div>
                        <dt>Progress</dt>
                        <dd>{workload.progress}%</dd>
                      </div>
                    )}
                    <div>
                      <dt>Started</dt>
                      <dd>{formatTimestamp(startedAtMs)}</dd>
                    </div>
                    {endedAtMs != null && (
                      <div>
                        <dt>Ended</dt>
                        <dd>{formatTimestamp(endedAtMs)}</dd>
                      </div>
                    )}
                    <div>
                      <dt>Elapsed</dt>
                      <dd>{formatDurationMs(elapsedMs)}</dd>
                    </div>
                  </dl>
                </div>
              </TabsContent>

              <TabsContent value="diagnostics">
                <div className="fm-ml-inspector__section">
                  <div className="fm-ml-inspector__section-head">
                    <h3 className="fm-ml-inspector__section-title">Exception &amp; Log Well</h3>
                    <Button
                      onClick={() => void handleCopyDiagnostics()}
                      size="sm"
                      type="button"
                      variant="ghost"
                    >
                      {copiedDiagnostics ? (
                        <>
                          <Check aria-hidden="true" data-icon="inline-start" size={13} />
                          Copied
                        </>
                      ) : (
                        <>
                          <Copy aria-hidden="true" data-icon="inline-start" size={13} />
                          Copy diagnostics
                        </>
                      )}
                    </Button>
                  </div>

                  {detailsLoading && !details && (
                    <p className="fm-ml-note" role="status">
                      Fetching task diagnostics and log tails…
                    </p>
                  )}

                  {exitCode != null || stateReason ? (
                    <div className="fm-ml-diag-meta">
                      {exitCode != null && (
                        <Badge variant={exitCode === 0 ? "secondary" : "danger"}>
                          {exitCodeMeaning(exitCode)}
                        </Badge>
                      )}
                      {stateReason && <Badge variant="secondary">Reason: {microLabMessage(stateReason)}</Badge>}
                    </div>
                  ) : null}

                  {pcssDiagnostic && (
                    <p className="fm-ml-note" role="status">
                      {microLabMessage(pcssDiagnostic)}
                    </p>
                  )}

                  {(errorDetails || errorSummary) && (
                    <details className="fm-ml-log-details" open>
                      <summary>Exception &amp; Traceback</summary>
                      <div className="fm-ml-log-details__body">
                        <pre className="fm-ml-log-well">
                          <code>{errorDetails ?? (errorSummary && microLabMessage(errorSummary))}</code>
                        </pre>
                      </div>
                    </details>
                  )}

                  {stderrTail && (
                    <details className="fm-ml-log-details" open={!errorDetails}>
                      <summary>Standard Error (stderr tail)</summary>
                      <div className="fm-ml-log-details__body">
                        <pre className="fm-ml-log-well">
                          <code>{stderrTail}</code>
                        </pre>
                      </div>
                    </details>
                  )}

                  {stdoutTail && (
                    <details className="fm-ml-log-details" open={!errorDetails && !stderrTail}>
                      <summary>Standard Output (stdout tail)</summary>
                      <div className="fm-ml-log-details__body">
                        <pre className="fm-ml-log-well">
                          <code>{stdoutTail}</code>
                        </pre>
                      </div>
                    </details>
                  )}

                  {!detailsLoading &&
                    !pcssDiagnostic &&
                    !errorDetails &&
                    !errorSummary &&
                    !stderrTail &&
                    !stdoutTail && (
                      <div className="fm-ml-log-empty" role="status">
                        <p>
                          {workload.sourceKind === "session"
                            ? "Interactive session logs are available in the MicroLab WebUI."
                            : "No exceptions or log tails reported for this task."}
                        </p>
                      </div>
                    )}
                </div>
              </TabsContent>

              <TabsContent value="files">
                <div className="fm-ml-inspector__section">
                  <h3 className="fm-ml-inspector__section-title">Result files</h3>
                  {workload.sourceKind === "task" && (
                    <PublishedFiles key={logScopeKey} queue={queue} taskId={workload.id} />
                  )}
                  {transfer ? (
                    <div className="fm-ml-sync-card">
                      <div className="fm-ml-sync-card__head">
                        <strong>Workload #{workload.id}</strong>
                        <Badge variant={transfer.verified ? "success" : "accent"}>
                          {transfer.verified ? "SHA-256 verified" : transfer.active ? "Watching / Syncing" : "No files copied"}
                        </Badge>
                      </div>
                      <p className="fm-ml-note">
                        Target directory: <code>{transfer.folderName}</code>
                      </p>
                      {transfer.error && (
                        <p className="fm-ml-auth-form__error" role="alert">
                          {transfer.error}
                        </p>
                      )}
                      {transfer.files.length > 0 ? (
                        <ul className="fm-ml-file-list">
                          {transfer.files.map((filePath) => (
                            <li className="fm-ml-file-list__item" key={filePath}>
                              <FileCheck2 aria-hidden="true" size={13} />
                              <span className="fm-ml-mono" title={filePath}>
                                {filePath}
                              </span>
                            </li>
                          ))}
                        </ul>
                      ) : (
                        <p className="fm-ml-note">
                          {transfer.active ? "Waiting for published files…" : "No completed results were available at the last sync."}
                        </p>
                      )}
                    </div>
                  ) : (
                    <div className="fm-ml-log-empty">
                      <p>
                        Only files from completed runs are available for sync. Fullmag verifies each downloaded block with SHA-256.
                      </p>
                      {workload.sourceKind === "task" && onPickSyncFolder && (
                        <Button
                          onClick={() => onPickSyncFolder(workload.id, terminal)}
                          size="sm"
                          type="button"
                          variant="secondary"
                        >
                          <FolderDown aria-hidden="true" data-icon="inline-start" size={14} />
                          Choose local sync folder…
                        </Button>
                      )}
                    </div>
                  )}
                </div>
              </TabsContent>
            </Tabs>
          </div>

          {/* Slot 8 — Sticky Action Footer */}
          <div className="fm-ml-inspector__footer" data-slot="inspector-commit-bar">
            {canOpenInteractive && (
              <Button
                onClick={() => onOpenWorkload(workload)}
                size="sm"
                type="button"
                variant="primary"
              >
                {workload.kind === "WebUI"
                  ? "Open WebUI"
                  : isConnectedRemote
                    ? "Switch to Remote tab"
                    : isWaitingRemote
                      ? "Watching tunnel…"
                      : workload.phase === "Running"
                        ? "Open Remote"
                        : "Open when ready"}
                <ArrowUpRight aria-hidden="true" data-icon="inline-end" size={13} />
              </Button>
            )}

            {workload.sourceKind === "task" && onPickSyncFolder && (
              <Button
                onClick={() => onPickSyncFolder(workload.id, terminal)}
                size="sm"
                type="button"
                variant="secondary"
              >
                <FolderDown aria-hidden="true" data-icon="inline-start" size={13} />
                Sync folder
              </Button>
            )}

            {onCloneToLauncher && !workload.temporaryEngine && (
              <Button
                onClick={() => onCloneToLauncher(workload)}
                size="sm"
                type="button"
                variant={terminal ? "primary" : "ghost"}
              >
                <RotateCcw aria-hidden="true" data-icon="inline-start" size={13} />
                {workload.isFailure ? "Retry in Launcher" : "Clone"}
              </Button>
            )}

            {!terminal && (
              <Button
                onClick={() => onRequestCancel(workload)}
                size="sm"
                type="button"
                variant="danger"
              >
                <Square aria-hidden="true" data-icon="inline-start" size={12} />
                Cancel
              </Button>
            )}
          </div>
        </div>
      </aside>
    </TooltipProvider>
  );
}
