"use client";

import { microLabMessage } from "@/kernel/remote/microLabDisplay";
import {
  AlertTriangle,
  Check,
  Clock3,
  Cpu,
  FileText,
  HardDrive,
  LoaderCircle,
  Play,
  RefreshCw,
  Server,
  Square,
} from "lucide-react";
import { useEffect, useId, useMemo, useState, type FormEvent } from "react";

import { useSessionCollection } from "@/kernel/resources/useSessionCollection";
import {
  describeRunnerPartition,
  isRunnerActive,
  runnerImageIdentity,
  type RunnerReceipt,
  type RunnerSummary,
} from "@/kernel/api/microLabRunners";
import { isRunnerImageVerifying, type UseMicroLabRunnersResult } from "@/kernel/resources/useMicroLabRunners";
import { MicroLabProjectPicker } from "@/kernel/remote/MicroLabProjectPicker";
import { RunnerCapabilityGroups } from "@/shared/compute/RunnerCapabilityGroups";
import { RunnerImageIdentity } from "@/shared/compute/RunnerImageIdentity";
import { PCSS_MINIMUM_MEMORY_GB, PCSS_MINIMUM_NUM_CPUS } from "@/shared/compute/pcssResourceLimits";
import { AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle } from "@/shared/ui/AlertDialog";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import {
  Dialog, DialogClose, DialogContent, DialogDescription, DialogHeader, DialogTitle, DialogTrigger,
} from "@/shared/ui/Dialog";
import { Input } from "@/shared/ui/Input";
import { RadioGroup, RadioGroupItem } from "@/shared/ui/RadioGroup";
import { safeRandomUuid } from "@/shared/utils/safeRandomUuid";

import type { Catalog } from "./microLabActivity";
import {
  availableRunnerPartitions,
  readRunnerPreferences,
  runnerPreset,
  writeRunnerPreferences,
  type RunnerPreferences,
} from "./microLabRunnerPreferences";

interface Props {
  readonly accountId: number;
  readonly catalog: Catalog | null;
  readonly runners: UseMicroLabRunnersResult;
}

function formatTimeLimit(value: string): string {
  const [hours, minutes, seconds] = value.split(":").map(Number);
  const days = Math.floor(hours! / 24);
  const rest = hours! % 24;
  return `${days ? `${days}d ` : ""}${rest}h ${minutes}m` + (seconds ? ` ${seconds}s` : "");
}

function formatServerTimestamp(value: string): string {
  const timestamp = Date.parse(value);
  if (!Number.isFinite(timestamp)) return value;
  return `${new Intl.DateTimeFormat("en-GB", {
    dateStyle: "medium",
    timeStyle: "medium",
    timeZone: "UTC",
  }).format(timestamp)} UTC`;
}

function formatRemaining(seconds: number | null): string {
  if (seconds == null) return "No expiry set";
  if (seconds <= 0) return "Time limit reached";
  const days = Math.floor(seconds / 86400);
  const hours = Math.floor((seconds % 86400) / 3600);
  const minutes = Math.floor((seconds % 3600) / 60);
  return `${days ? `${days}d ` : ""}${hours}h ${minutes}m remaining`;
}

function statusVariant(state: string): "default" | "success" | "warning" | "danger" | "secondary" {
  if (["ready", "running", "accepting"].includes(state)) return "success";
  if (["queued", "starting", "held_before_submit", "draining"].includes(state)) return "warning";
  if (["failed", "revoked", "submission_unknown", "outcome_unknown"].includes(state)) return "danger";
  if (["closed", "released", "completed", "cancelled"].includes(state)) return "secondary";
  return "default";
}

function explainReadiness(reason: string): string {
  switch (reason) {
    case "RUNNER_IMAGE_VERIFYING":
      return "The MicroLab image check is still in progress. Availability will update automatically.";
    case "RUNNER_IMAGE_UNQUALIFIED_OR_UNAVAILABLE":
      return "No verified Fullmag runner image is available for this partition. Choose another partition or ask a MicroLab administrator to verify the image.";
    case "RUNNER_SUBMISSION_UNKNOWN":
      return "Slurm has not confirmed the previous submission. Check its status before reserving again.";
    case "RUNNER_PROFILE_IN_USE":
      return "A runner already exists for this account, project selection and hardware profile.";
    case "RUNNER_DISABLED":
      return "MicroLab is not accepting shared runner reservations.";
    case "RUNNER_WORKER_OR_STORAGE_UNAVAILABLE":
      return "MicroLab cannot reach the worker or storage. Retrying automatically.";
    case "RUNNER_SCRATCH_QUOTA":
      return "There is not enough free space in project scratch for a new runner.";
    case "RUNNER_SCRATCH_UNAVAILABLE":
    case "RUNNER_PRIVATE_STORAGE_UNAVAILABLE":
    case "RUNNER_STORAGE_UNAVAILABLE":
      return "MicroLab cannot access the temporary workspace for this project.";
    default:
      return reason.replaceAll("_", " ");
  }
}

function readableState(value: string): string {
  return value.replaceAll("_", " ").replace(/\b\w/g, (letter) => letter.toUpperCase());
}

function countdownSeconds(runner: RunnerSummary, updatedAtMs: number | null, nowMs: number): number | null {
  if (runner.remaining_seconds == null) return null;
  const elapsed = updatedAtMs == null ? 0 : Math.max(0, Math.floor((nowMs - updatedAtMs) / 1000));
  return Math.max(0, runner.remaining_seconds - elapsed);
}

function parseTimeLimit(value: string): boolean {
  if (!/^\d{2,3}:[0-5]\d:[0-5]\d$/.test(value)) return false;
  const seconds = value.split(":").reduce((total, part) => total * 60 + Number(part), 0);
  return seconds >= 1800 && seconds <= 7 * 86400;
}

export function MicroLabRunnerPanel({ accountId, catalog, runners }: Props) {
  const id = useId();
  const [preset] = useState(() => runnerPreset(typeof window === "undefined" ? "" : window.location.hash, catalog));
  const [reservationOpen, setReservationOpen] = useState(Boolean(preset && !runners.pendingReservation));
  const [preferences, setPreferences] = useState<RunnerPreferences>(() => ({
    ...readRunnerPreferences(accountId, catalog), ...preset,
  }));
  const [saved, setSaved] = useState<boolean | null>(null);
  const sessions = useSessionCollection().resource.data?.sessions;
  const sessionNames = useMemo(
    () => new Map(sessions?.map(session => [session.session_id, session.name] as const)),
    [sessions],
  );
  const [confirmation, setConfirmation] = useState<RunnerReceipt | null>(null);
  const [attempted, setAttempted] = useState(false);
  const [checking, setChecking] = useState(false);
  const [checked, setChecked] = useState<{ key: string; at: number } | null>(null);
  const [releaseTarget, setReleaseTarget] = useState<RunnerSummary | null>(null);
  const [openDetails, setOpenDetails] = useState<ReadonlySet<string>>(() => new Set());
  const [openLogs, setOpenLogs] = useState<ReadonlySet<string>>(() => new Set());
  const [nowMs, setNowMs] = useState(() => Date.now());

  const partitions = useMemo(() => availableRunnerPartitions(catalog), [catalog]);
  const projects = catalog?.projects ?? [];
  const activeCount = runners.items.filter(isRunnerActive).length;
  const selectedProject = projects.find((project) => project.id === preferences.project);
  const selectedPartition = preferences.partition && partitions.includes(preferences.partition)
    ? preferences.partition
    : null;
  const validProject = catalog != null && (preferences.project == null || selectedProject != null);
  const readinessKey = validProject && selectedPartition
    ? `${accountId}:${preferences.project ?? "personal"}:${selectedPartition}`
    : null;
  const reservationPending = runners.submitting || Boolean(runners.pendingReservation);
  const { checkReadiness } = runners;
  const verifyingImage = checking && runners.readiness?.project_id === preferences.project &&
    runners.readiness?.partition === selectedPartition && isRunnerImageVerifying(runners.readiness);
  const readyImage = runnerImageIdentity(runners.readiness);
  const readinessFresh = Boolean(
    reservationOpen && !reservationPending && readinessKey && checked?.key === readinessKey && Date.now() - checked.at < 90_000 &&
    runners.readiness?.project_id === preferences.project &&
    runners.readiness.partition === selectedPartition,
  );
  const sameProfile = runners.items.some(item => isRunnerActive(item) &&
    item.project_id === preferences.project && (item.configuration.partition === "proxima") === (selectedPartition === "proxima"));
  const existingRunner = runners.readiness?.existing_runner_id
    ? runners.items.find(item => item.runner_id === runners.readiness?.existing_runner_id)
    : undefined;
  const violations = {
    project: preferences.project != null && !selectedProject && "Choose an available project or no MicroLab project.",
    partition: !selectedPartition && "Choose a partition reported by MicroLab.",
    name: !preferences.name.trim() && "Enter a name for this shared runner.",
    cpus: (!Number.isInteger(preferences.cpus) || preferences.cpus < PCSS_MINIMUM_NUM_CPUS || preferences.cpus > 128) &&
      `Choose between ${PCSS_MINIMUM_NUM_CPUS} and 128 CPU cores for a new Fullmag allocation.`,
    memoryGb: (!Number.isInteger(preferences.memoryGb) || preferences.memoryGb < PCSS_MINIMUM_MEMORY_GB || preferences.memoryGb > 1024) &&
      `Choose between ${PCSS_MINIMUM_MEMORY_GB} and 1024 GB RAM for a new Fullmag allocation.`,
    timeLimit: !parseTimeLimit(preferences.timeLimit) && "Use HH:MM:SS between 00:30:00 and 168:00:00.",
    idleSeconds: (!Number.isInteger(preferences.idleSeconds) || preferences.idleSeconds < 0 || preferences.idleSeconds > 604800) &&
      "Enter 0 to keep the runner until wall time ends, or 1 to 604800 seconds to release it when idle.",
  };
  const validation = Object.values(violations).find(Boolean);
  function fieldStatus(field: keyof typeof violations, hint?: string) {
    const invalid = (attempted || readinessFresh) && Boolean(violations[field]);
    return {
      "aria-invalid": invalid,
      "aria-describedby": invalid && validation === violations[field] ? `${id}-validation` : hint,
    };
  }

  useEffect(() => {
    if (!activeCount) return;
    const timer = window.setInterval(() => setNowMs(Date.now()), 1_000);
    return () => window.clearInterval(timer);
  }, [activeCount]);

  useEffect(() => {
    if (!checked) return;
    const timer = window.setTimeout(() => setChecked(null), Math.max(0, checked.at + 90_000 - Date.now()));
    return () => window.clearTimeout(timer);
  }, [checked]);

  useEffect(() => {
    if (!reservationOpen || !readinessKey || !selectedPartition || reservationPending) {
      return;
    }
    const projectId = preferences.project;
    const partition = selectedPartition;
    const key = readinessKey;
    const controller = new AbortController();
    let retryTimer: number | undefined;
    async function check() {
      if (controller.signal.aborted) return;
      setChecking(true);
      const result = await checkReadiness(projectId, partition, controller.signal);
      if (controller.signal.aborted) return;
      setChecked(result ? { key, at: Date.now() } : null);
      setChecking(false);
      // Refresh qualified availability before expiry and retry transient failures.
      retryTimer = window.setTimeout(() => void check(), result?.can_reserve ? 60_000 : 15_000);
    }
    // Let a superseded selection cancel before starting a read-only probe.
    void Promise.resolve().then(() => {
      if (controller.signal.aborted) return;
      setChecked(null);
      return check();
    });
    return () => {
      controller.abort();
      window.clearTimeout(retryTimer);
    };
  }, [reservationOpen, readinessKey, preferences.project, selectedPartition, reservationPending, checkReadiness]);

  function showReservation(open: boolean) {
    if (!open) {
      setChecking(false);
      setChecked(null);
      setAttempted(false);
    }
    setReservationOpen(open);
  }

  function update(patch: Partial<RunnerPreferences>) {
    const next = { ...preferences, ...patch };
    setConfirmation(null);
    setPreferences(next);
    // Empty number inputs produce NaN. Preserve the last saved settings until
    // the user finishes editing, especially because 0 disables idle release.
    const incomplete = [next.cpus, next.memoryGb, next.idleSeconds].some(Number.isNaN);
    setSaved(incomplete ? null : writeRunnerPreferences(accountId, next));
    setAttempted(false);
  }

  async function reserve(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    setAttempted(true);
    const image = runnerImageIdentity(runners.readiness);
    if (validation || !readinessFresh || !runners.readiness?.can_reserve || !image ||
      runners.readiness.existing_runner_id || runners.submitting || runners.pendingReservation) return;
    const receipt = await runners.reserve({
      project_id: preferences.project,
      partition: selectedPartition!,
      name: preferences.name.trim(),
      num_cpus: preferences.cpus,
      memory_gb: preferences.memoryGb,
      time_limit: preferences.timeLimit,
      idle_seconds: preferences.idleSeconds,
      expected_release: image.release,
      expected_sif_sha256: image.sif_sha256,
    });
    confirmReservation(receipt);
  }

  function confirmReservation(receipt: RunnerReceipt | null) {
    if (!receipt) return;
    showReservation(false);
    setSaved(writeRunnerPreferences(accountId, preferences));
    setConfirmation(receipt);
  }

  function toggleDetails(runner: RunnerSummary) {
    const next = new Set(openDetails);
    if (next.has(runner.runner_id)) next.delete(runner.runner_id);
    else next.add(runner.runner_id);
    setOpenDetails(next);
  }

  function toggleLog(runner: RunnerSummary) {
    const next = new Set(openLogs);
    if (next.has(runner.runner_id)) next.delete(runner.runner_id);
    else {
      next.add(runner.runner_id);
      if (runner.slurm_job_id) {
        void runners.loadLog(runner.runner_id, runner.slurm_job_id);
      }
    }
    setOpenLogs(next);
  }

  async function confirmRelease() {
    if (!releaseTarget) return;
    await runners.control(releaseTarget.runner_id, {
      action: "release",
      request_id: safeRandomUuid(),
    });
    setReleaseTarget(null);
  }

  async function resume(runner: RunnerSummary) {
    await runners.control(runner.runner_id, {
      action: "resume",
      request_id: safeRandomUuid(),
    });
  }

  const reservationForm = (
    <Dialog open={reservationOpen} onOpenChange={showReservation}>
      <DialogTrigger asChild>
        <Button aria-label="Reserve a runner" disabled={runners.submitting || Boolean(runners.pendingReservation)} size="sm" type="button" variant="primary">
          <Server aria-hidden="true" size={14} /> Reserve a runner
        </Button>
      </DialogTrigger>
      <DialogContent className="fm-home-dialog fm-ml-launch-sheet fm-runner-dialog">
        <DialogHeader className="fm-ml-launch-sheet__head">
          <DialogTitle>Reserve a runner</DialogTitle>
          <DialogDescription>Choose resources and optionally a MicroLab project. Availability is checked automatically.</DialogDescription>
          <DialogClose asChild>
            <Button className="fm-ml-launch-close" aria-label="Close reservation" size="sm" type="button" variant="ghost">Close</Button>
          </DialogClose>
        </DialogHeader>
        <div className="fm-ml-launch-sheet__body">
          {runners.error && <p className="fm-runner-notice fm-runner-notice--error" role="alert">{microLabMessage(runners.error)}</p>}
          {!catalog ? (
            <div className="fm-runner-empty" role="status">Loading MicroLab projects and queues…</div>
          ) : runners.pendingReservation && !runners.submitting ? (
            <div className="fm-runner-empty" role="status">A reservation is awaiting confirmation. Close this form to review and retry the same request.</div>
          ) : !partitions.length ? (
            <div className="fm-runner-empty" role="status">MicroLab did not report any available partitions. A queue will not be guessed.</div>
          ) : (
            <form aria-busy={runners.submitting} className="fm-runner-form" noValidate onSubmit={reserve}>
              <fieldset disabled={runners.submitting || Boolean(runners.pendingReservation)}>
                <div className="fm-runner-form__row">
                  <MicroLabProjectPicker id={`${id}-project`} projects={projects} select={project => update({ project })} onClear={() => update({ project: null })} value={preferences.project} />
                  <label className="fm-ml-field">
                    Runner name
                    <Input {...fieldStatus("name")} autoComplete="off" maxLength={100} name="runner-name" onChange={event => update({ name: event.target.value })} required value={preferences.name} />
                  </label>
                </div>

                <fieldset className="fm-runner-partitions" disabled={runners.submitting || Boolean(runners.pendingReservation)}>
                  <legend>MicroLab partition</legend>
                  <RadioGroup {...fieldStatus("partition")} aria-label="MicroLab partition" className="fm-runner-partitions__options" onValueChange={value => {
                    const partition = partitions.find(item => item === value) ?? null;
                    if (partition) update({ partition });
                  }} value={selectedPartition ?? ""}>
                    {partitions.map(partition => (
                      <RadioGroupItem className="fm-runner-partition" id={`${id}-${partition}`} key={partition} value={partition}>
                        <span className="fm-runner-partition__icon">{partition === "proxima" ? <Server aria-hidden="true" size={17} /> : <Cpu aria-hidden="true" size={17} />}</span>
                        <span className="fm-runner-partition__label"><strong>{partition === "standard" ? "Standard CPU" : partition === "proxima-cpu" ? "Proxima CPU" : "Proxima"}</strong><small>{partition === "proxima" ? "CPU + 1 × H100" : "CPU only"}</small></span>
                      </RadioGroupItem>
                    ))}
                  </RadioGroup>
                  <span className="fm-runner-hint">Reserve the resources here. Choose the solver in each simulation.</span>
                </fieldset>

                <div className="fm-runner-form__resources">
                  <label className="fm-ml-field">
                    CPU cores
                    <Input {...fieldStatus("cpus")} max={128} min={PCSS_MINIMUM_NUM_CPUS} name="num-cpus" onChange={event => update({ cpus: event.target.valueAsNumber })} required type="number" value={Number.isNaN(preferences.cpus) ? "" : preferences.cpus} />
                  </label>
                  <label className="fm-ml-field">
                    Memory (GB)
                    <Input {...fieldStatus("memoryGb")} max={1024} min={PCSS_MINIMUM_MEMORY_GB} name="memory-gb" onChange={event => update({ memoryGb: event.target.valueAsNumber })} required type="number" value={Number.isNaN(preferences.memoryGb) ? "" : preferences.memoryGb} />
                  </label>
                  <label className="fm-ml-field">
                    Wall time
                    <Input {...fieldStatus("timeLimit", `${id}-time-hint`)} maxLength={9} name="time-limit" onChange={event => update({ timeLimit: event.target.value })} pattern="\d{2,3}:[0-5]\d:[0-5]\d" placeholder="HH:MM:SS" required value={preferences.timeLimit} />
                    <span className="fm-runner-hint" id={`${id}-time-hint`}>Between 00:30:00 and 168:00:00.</span>
                  </label>
                  <label className="fm-ml-field">
                    Release when idle (seconds)
                    <Input {...fieldStatus("idleSeconds", `${id}-idle-hint`)} max={604800} min={0} name="idle-seconds" onChange={event => update({ idleSeconds: event.target.valueAsNumber })} required type="number" value={Number.isNaN(preferences.idleSeconds) ? "" : preferences.idleSeconds} />
                    <span className="fm-runner-hint" id={`${id}-idle-hint`}>0 keeps it until wall time ends.</span>
                  </label>
                </div>

                <div
                  className="fm-runner-autosave"
                  data-saved={saved === false ? "false" : saved === true ? "true" : "idle"}
                  role={saved === false ? "alert" : undefined}
                >
                  {saved === false ? <AlertTriangle aria-hidden="true" size={13} /> : saved === true ? <Check aria-hidden="true" size={13} /> : null}
                  <span>{saved === false ? "Settings could not be saved on this device." : saved === true ? "Settings saved on this device." : preset ? "Resources from link. Check your project and idle limit before reserving." : "Settings auto-save as you edit."}</span>
                </div>

                {(attempted || readinessFresh) && validation && <p className="fm-runner-validation" id={`${id}-validation`} role="alert">{validation}</p>}
                {attempted && !readinessFresh && readinessKey && !validation && <p className="fm-runner-validation" role="alert">Check the current project selection and partition before reserving a node.</p>}
                {verifyingImage && (
                  <div className="fm-runner-readiness" role="status">
                    <LoaderCircle aria-hidden="true" className="fm-runner-spin" size={15} />
                    <div>
                      <strong>Verifying the Fullmag image on MicroLab</strong>
                      <p>This can take several minutes. Availability updates automatically. No resources are reserved yet.</p>
                    </div>
                  </div>
                )}
                {readinessFresh && !validation && runners.readiness && (
                  <div className={`fm-runner-readiness ${runners.readiness.can_reserve && readyImage ? "is-ready" : "is-blocked"}`} role="status">
                    {runners.readiness.can_reserve && readyImage ? <Check aria-hidden="true" size={15} /> : <AlertTriangle aria-hidden="true" size={15} />}
                    <div>
                      <strong>{runners.readiness.can_reserve
                        ? readyImage ? "Ready to reserve" : "Cannot verify Shared Engine image"
                        : "Reservation is not available"}</strong>
                      {runners.readiness.can_reserve && readyImage && (
                        <>
                          <p>Available solvers</p>
                          <RunnerCapabilityGroups
                            lanes={runners.readiness.lanes}
                            partition={runners.readiness.partition}
                          />
                          <p>Each simulation selects its solver, precision and device. Auto uses {runners.readiness.partition === "proxima" ? "GPU" : "CPU"}.</p>
                        </>
                      )}
                      {readinessFresh && readyImage && (
                        <>
                          <p>MicroLab will launch this verified image.</p>
                          <RunnerImageIdentity image={readyImage} />
                        </>
                      )}
                      {readinessFresh && runners.readiness.can_reserve && !readyImage && (
                        <RunnerImageIdentity image={runners.readiness} />
                      )}
                      {runners.readiness.reasons.length > 0 && (
                        <ul>
                          {runners.readiness.reasons.map(reason => <li key={reason} title={reason}>{explainReadiness(reason)}</li>)}
                        </ul>
                      )}
                      {runners.readiness.existing_runner_id && (
                        <p>
                          Use the existing allocation from Compute Engine.
                          {existingRunner && <> <DialogClose asChild><a href={`#runner-${existingRunner.runner_id}`}>View {existingRunner.name}</a></DialogClose>.</>}
                        </p>
                      )}
                    </div>
                  </div>
                )}

                <div className="fm-runner-form__actions">
                  <Button disabled={runners.submitting || Boolean(runners.pendingReservation) || Boolean(validation) || !readinessFresh || !runners.readiness?.can_reserve || !readyImage || Boolean(runners.readiness.existing_runner_id)} type="submit" variant="primary">
                    {runners.submitting ? <LoaderCircle aria-hidden="true" className="fm-runner-spin" size={14} /> : <Server aria-hidden="true" size={14} />}
                    {sameProfile && runners.readiness?.can_reserve ? "Reserve another runner" : "Reserve runner"}
                  </Button>
                </div>
              </fieldset>
            </form>
          )}
        </div>
      </DialogContent>
    </Dialog>
  );

  return (
    <section aria-labelledby={`${id}-title`} className="fm-runner-panel">
      <header className="fm-runner-panel__header">
        <div>
          <span className="fm-runner-panel__eyebrow">MicroLab · shared compute</span>
          <h2 id={`${id}-title`}>Shared runners</h2>
          <p>Share one MicroLab allocation across simulations. Calculations run one at a time.</p>
        </div>
        <div className="fm-runner-panel__header-actions">
          <Badge variant={activeCount ? "success" : "secondary"}>{activeCount} active</Badge>
          <Button aria-label="Refresh runner list" disabled={runners.loading} onClick={() => void runners.refresh()} size="sm" type="button" variant="secondary">
            {runners.loading ? <LoaderCircle aria-hidden="true" className="fm-runner-spin" size={14} /> : <RefreshCw aria-hidden="true" size={14} />}
            Refresh
          </Button>
          {reservationForm}
        </div>
      </header>

      {runners.error && <p className="fm-runner-notice fm-runner-notice--error" role="alert"><AlertTriangle aria-hidden="true" size={15} />{microLabMessage(runners.error)}</p>}

      {runners.pendingReservation && (
        <section className="fm-runner-pending" aria-labelledby={`${id}-pending-title`}>
          <div className="fm-runner-pending__copy">
            <Badge variant="warning">Awaiting confirmation</Badge>
            <h3 id={`${id}-pending-title`}>A reservation request may still be processing</h3>
            <p>
              {runners.pendingReservation.request.name} · {runners.pendingReservation.request.project_id == null ? "No MicroLab project" : `project #${runners.pendingReservation.request.project_id}`} · {runners.pendingReservation.request.partition}.
              The same request ID is saved on this device. It will not be sent again until you choose Retry.
            </p>
            <code>{runners.pendingReservation.request.request_id}</code>
          </div>
          <Button disabled={runners.submitting} onClick={() => void runners.retryPendingReservation().then(confirmReservation)} type="button" variant="primary">
            {runners.submitting ? <LoaderCircle aria-hidden="true" className="fm-runner-spin" size={14} /> : <RefreshCw aria-hidden="true" size={14} />}
            Retry same request
          </Button>
        </section>
      )}

      {confirmation && (
        <div className="fm-runner-notice fm-runner-notice--success" role="status">
          <Check aria-hidden="true" size={15} />
          <span>Reservation <a href={`#runner-${confirmation.runner_id}`}>#{confirmation.task_id}</a> accepted. In each simulation, open Compute Engine → MicroLab → Shared runner.</span>
        </div>
      )}

      <section className="fm-runner-list" aria-labelledby={`${id}-list-title`}>
        <div className="fm-runner-section-heading">
          <div><h3 id={`${id}-list-title`}>Your runners</h3><p>Closing this window leaves allocations running on MicroLab.</p></div>
        </div>
        {(runners.loading || (runners.updatedAtMs == null && !runners.error)) && runners.items.length === 0 ? (
          <div className="fm-runner-empty" role="status"><LoaderCircle aria-hidden="true" className="fm-runner-spin" size={16} /> Loading runner list…</div>
        ) : runners.items.length === 0 ? (
          <div className="fm-runner-empty"><Server aria-hidden="true" size={18} /><strong>No shared runners yet</strong><span>Choose a partition and optionally a project, then check availability.</span></div>
        ) : (
          <ul className="fm-runner-cards" aria-label="Shared MicroLab runners">
            {runners.items.map(runner => (
              <li className="fm-runner-card" id={`runner-${runner.runner_id}`} key={runner.runner_id}>
                <RunnerCard
                  detailsOpen={openDetails.has(runner.runner_id)}
                  logOpen={openLogs.has(runner.runner_id)}
                  nowMs={nowMs}
                  onDetails={() => void toggleDetails(runner)}
                  onLog={() => void toggleLog(runner)}
                  onRelease={() => setReleaseTarget(runner)}
                  onResume={() => void resume(runner)}
                  runners={runners}
                  runner={runner}
                  projectName={projects.find(project => project.id === runner.project_id)?.name}
                  sessionNames={sessionNames}
                />
              </li>
            ))}
          </ul>
        )}
        {runners.hasOlderRunners && (
          <Button type="button" disabled={runners.loading} size="sm" variant="secondary" onClick={() => void runners.loadOlderRunners()}>
            Show older runners
          </Button>
        )}
      </section>

      <AlertDialog onOpenChange={open => { if (!open) setReleaseTarget(null); }} open={Boolean(releaseTarget)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>Drain and release this runner?</AlertDialogTitle>
            <AlertDialogDescription>
              Running and ready calculations will finish. Calculations still uploading inputs will need another runner. All attached sessions will stop sending new work to this allocation. Downloaded results are kept.
            </AlertDialogDescription>
          </AlertDialogHeader>
          {releaseTarget && <p className="fm-runner-confirm-meta">{releaseTarget.name} · task #{releaseTarget.task_id} · {releaseTarget.configuration.partition}</p>}
          <AlertDialogFooter>
            <AlertDialogCancel disabled={runners.submitting} type="button">Keep runner</AlertDialogCancel>
            <AlertDialogAction disabled={runners.submitting} onClick={(event) => { event.preventDefault(); void confirmRelease(); }} type="button" variant="danger">
              Drain &amp; release
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </section>
  );
}

function RunnerCard({
  detailsOpen,
  logOpen,
  nowMs,
  onDetails,
  onLog,
  onRelease,
  onResume,
  runners,
  runner,
  projectName,
  sessionNames,
}: {
  detailsOpen: boolean;
  logOpen: boolean;
  nowMs: number;
  onDetails: () => void;
  onLog: () => void;
  onRelease: () => void;
  onResume: () => void;
  runners: UseMicroLabRunnersResult;
  runner: RunnerSummary;
  projectName?: string;
  sessionNames: ReadonlyMap<string, string>;
}) {
  const id = useId();
  const [loadingMore, setLoadingMore] = useState(false);
  const detail = runners.details[runner.runner_id];
  const log = runners.logs[runner.runner_id];
  const released = !isRunnerActive(runner);
  const { loadDetail, updatedAtMs } = runners;
  useEffect(() => {
    if (detailsOpen) void loadDetail(runner.runner_id);
  }, [detailsOpen, loadDetail, runner.runner_id, updatedAtMs]);
  const remaining = countdownSeconds(runner, runners.updatedAtMs, nowMs);

  async function loadMoreSteps() {
    if (!detail || detail.next_offset == null || loadingMore) return;
    setLoadingMore(true);
    try {
      await runners.loadDetail(runner.runner_id, detail.next_offset);
    } finally {
      setLoadingMore(false);
    }
  }

  return (
    <article>
      <header className="fm-runner-card__header">
        <div className="fm-runner-card__identity">
          <span className="fm-runner-card__mark"><Server aria-hidden="true" size={16} /></span>
          <div><h4>{runner.name}</h4><p>{projectName ?? (runner.project_id == null ? "No MicroLab project" : `Project #${runner.project_id}`)} · {describeRunnerPartition(runner.configuration.partition)}</p></div>
        </div>
        <Badge variant={statusVariant(runner.state)}>{runner.busy && runner.state === "ready" ? "Running" : readableState(runner.state)}</Badge>
      </header>
      <div className="fm-runner-card__metrics">
        <span><Cpu aria-hidden="true" size={13} />{runner.configuration.num_cpus} CPU · {runner.configuration.memory_gb} GB RAM</span>
        <span><Clock3 aria-hidden="true" size={13} />{released ? "Ended" : remaining == null ? "Starts after allocation" : formatRemaining(remaining)}</span>
        <span>
          <Clock3 aria-hidden="true" size={13} />
          {runner.started_at ? "Started " : "Queued "}
          <time dateTime={runner.started_at ?? runner.queued_at}>{formatServerTimestamp(runner.started_at ?? runner.queued_at)}</time>
        </span>
        <span><HardDrive aria-hidden="true" size={13} />{runner.accepting ? "Accepting work" : "Not accepting work"}</span>
      </div>
      <RunnerImageIdentity
        compact
        image={{ release: runner.release, sif_sha256: runner.sif_sha256 }}
      />
      <RunnerCapabilityGroups
        lanes={runner.lanes}
        partition={runner.configuration.partition}
      />
      <dl className="fm-runner-card__ids">
        <div><dt>MicroLab task</dt><dd>#{runner.task_id}</dd></div>
        <div><dt>Slurm job</dt><dd>{runner.slurm_job_id ? `#${runner.slurm_job_id}` : "Waiting for submission"}</dd></div>
      </dl>
      <p className="fm-runner-card__status">MicroLab task is <strong>{readableState(runner.task_status)}</strong>{runner.reason && runner.reason.toLowerCase() !== runner.task_status.toLowerCase() ? ` · ${runner.reason.replaceAll("_", " ")}` : ""}</p>

      <div className="fm-runner-card__queue" aria-label="Runner workload summary">
        <span><strong>{runner.busy ? 1 : 0}</strong> running</span>
        <span><strong>{runner.ready_count}</strong> waiting</span>
        <span><strong>{runner.staging_count}</strong> preparing</span>
        <span><strong>{runner.pending_deliveries}</strong> results to collect</span>
      </div>

      <div className="fm-runner-card__actions">
        <Button aria-controls={detailsOpen ? `${id}-details` : undefined} aria-expanded={detailsOpen} onClick={onDetails} size="sm" type="button" variant="secondary">{detailsOpen ? "Hide queue" : "Queue & details"}</Button>
        {runner.slurm_job_id && <Button aria-controls={logOpen ? `${id}-log` : undefined} aria-expanded={logOpen} onClick={onLog} size="sm" type="button" variant="ghost"><FileText aria-hidden="true" size={14} />{logOpen ? "Hide log" : "Slurm log"}</Button>}
        {runner.state === "held_before_submit" && <Button disabled={runners.submitting} onClick={onResume} size="sm" type="button" variant="secondary"><Play aria-hidden="true" size={14} />Resume submission</Button>}
        {!released && <Button disabled={runners.submitting || runner.state === "releasing" || runner.state === "draining"} onClick={onRelease} size="sm" type="button" variant="danger"><Square aria-hidden="true" size={13} />Drain &amp; release</Button>}
      </div>

      {detailsOpen && (
        <div className="fm-runner-card__detail" id={`${id}-details`}>
          <small className="fm-runner-card__identifier">Runner ID <code>{runner.runner_id}</code></small>
          {!detail ? <p role="status"><LoaderCircle aria-hidden="true" className="fm-runner-spin" size={14} /> Loading runner details…</p> : (
            <>
              <div className="fm-runner-card__detail-summary">
                <span>Active sessions <strong>{detail.bindings.length}</strong></span>
                <span>Waiting <strong>{detail.ready_count}</strong></span>
                <span>Running <strong>{detail.busy ? 1 : 0}</strong></span>
                <span>Preparing <strong>{detail.staging_count}</strong></span>
                <span>Wall time <strong>{formatTimeLimit(runner.configuration.time_limit)}</strong></span>
              </div>
              {detail.steps.length > 0 ? (
                <ol className="fm-runner-step-list" aria-label="Calculations on this runner">
                  {detail.steps.map(step => (
                    <li key={step.execution_id}>
                      <span className="fm-runner-step-list__position">{step.position ?? "·"}</span>
                      <span title={step.session_id}>
                        <strong>{sessionNames.get(step.session_id) ?? `Session ${step.session_id.replace(/^session-/, "").slice(0, 14)}…`}</strong>
                        <small>{step.state === "ready" ? "Queued" : readableState(step.state)} · revision {step.revision} · <time dateTime={step.created_at}>{formatServerTimestamp(step.created_at)}</time></small>
                        {(step.reason || step.cleanup_error) && <small>{[step.reason, step.cleanup_error].filter(Boolean).join(" · ").replaceAll("_", " ")}</small>}
                      </span>
                      <span className="fm-runner-step-list__receipt">
                        {step.delivery && <Badge variant={step.delivery === "available" ? "warning" : "secondary"}>{readableState(step.delivery)}</Badge>}
                        <code title={step.execution_id}>{step.execution_id.slice(0, 8)}</code>
                      </span>
                    </li>
                  ))}
                </ol>
              ) : <p className="fm-runner-hint">No calculations have been sent to this runner.</p>}
              {detail.next_offset != null && (
                <Button aria-label={`Load more calculations for ${runner.name}`} disabled={loadingMore} onClick={() => void loadMoreSteps()} size="sm" type="button" variant="secondary">
                  {loadingMore ? <LoaderCircle aria-hidden="true" className="fm-runner-spin" size={14} /> : null}
                  Load more calculations
                </Button>
              )}
            </>
          )}
        </div>
      )}

      {logOpen && (
        <div className="fm-runner-card__log" id={`${id}-log`}>
          {!log ? <p role="status"><LoaderCircle aria-hidden="true" className="fm-runner-spin" size={14} /> Loading Slurm log…</p> : (
            <>
              {log.reason && <p className="fm-runner-log-reason"><AlertTriangle aria-hidden="true" size={14} />{log.reason.replaceAll("_", " ")}</p>}
              {log.diagnostic && <p>{microLabMessage(log.diagnostic)}</p>}
              {log.stdout && <><h5>Standard output</h5><pre>{log.stdout}</pre></>}
              {log.stderr && <><h5>Standard error</h5><pre>{log.stderr}</pre></>}
              {log.truncated && <p className="fm-runner-hint">The log is truncated to the latest available output.</p>}
              {!log.stdout && !log.stderr && !log.reason && <p className="fm-runner-hint">No Slurm output is available yet.</p>}
            </>
          )}
        </div>
      )}
    </article>
  );
}
