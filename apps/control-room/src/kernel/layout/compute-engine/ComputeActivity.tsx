"use client";

import { microLabMessage } from "@/kernel/remote/microLabDisplay";
import { CheckCircle2, CircleAlert, LoaderCircle, RotateCw, Square } from "lucide-react";
import { useEffect, useState } from "react";

import type { HybridRunDetail, HybridRunSummary, ReservedEngineLease } from "@/kernel/api/apiTypes";
import { useKernel } from "@/kernel/KernelContext";
import { isEngineRunActive } from "@/kernel/resources/computeEngineStore";
import type { useRemoteEngine } from "@/kernel/resources/useRemoteEngine";
import { Button } from "@/shared/ui/Button";

import { formatBytesCompact, unconfirmedRunLabel } from "./computeEngineModel";

type Engine = ReturnType<typeof useRemoteEngine>;

const time = new Intl.DateTimeFormat(undefined, {
  month: "short", day: "numeric", hour: "2-digit", minute: "2-digit",
}).format;

function lifetime(lease: ReservedEngineLease, receivedAt: number) {
  if (!lease.expires_at_ms) return "Requested " + time(lease.created_at_ms);
  const minutes = Math.ceil((lease.expires_at_ms - receivedAt) / 60_000);
  return minutes > 0
    ? Math.floor(minutes / 60) + "h " + (minutes % 60) + "m left · until " + time(lease.expires_at_ms)
    : "Time limit reached";
}

export function Reservations({ engine, sessionId }: { engine: Engine; sessionId?: string }) {
  const [confirm, setConfirm] = useState<string | null>(null);
  const leases = engine.reservations.filter(r => r.status !== "released");
  return <>{leases.map(lease => {
    const id = lease.reservation_id;
    const retryRelease = lease.status === "releasing" && !!lease.last_error;
    const busy = Boolean(engine.busyAction) || lease.status === "busy" ||
      (lease.status === "releasing" && !retryRelease);
    const attached = lease.attached_workspace_project_id;
    return (
      <div className="fm-ce__activity" key={id}>
        <div className="fm-ce__line">
          <strong>Reservation {lease.task_id ? "#" + lease.task_id : ""} · {lease.partition}</strong>
          <span className="fm-ce__status" data-state={lease.status}>{lease.status}</span>
        </div>
        <p>Project #{lease.project_id} · {lease.num_cpus} cores · {lease.memory_gb} GB · {lifetime(lease, engine.receivedAt)}</p>
        {lease.last_error && <p role="alert">{microLabMessage(lease.last_error)}</p>}
        <div className="fm-ce__line">
          {confirm === id ? (
            <>
              <span>End this allocation?</span>
              <Button type="button" size="sm" onClick={() => setConfirm(null)}>Keep</Button>
              <Button type="button" size="sm" variant="danger" disabled={busy}
                onClick={async () => {
                  if (await engine.controlReservation(id, { action: "release" })) setConfirm(null);
                }}>Confirm release</Button>
            </>
          ) : (
            <>
              {sessionId && (lease.status === "ready" || lease.status === "detached") && (
                <Button type="button" size="sm" disabled={busy}
                  onClick={() => void engine.controlReservation(id, attached === sessionId
                    ? { action: "detach" } : { action: "attach", workspace_project_id: sessionId })}>
                  {attached === sessionId ? "Detach" : "Use for this study"}
                </Button>
              )}
              {lease.task_id && lease.status !== "failed" && <Button type="button" size="sm" variant="ghost" disabled={busy}
                onClick={() => setConfirm(id)}>{retryRelease ? "Retry release" : "Release"}</Button>}
            </>
          )}
        </div>
      </div>
    );
  })}</>;
}

interface ActivityProps {
  engine: Pick<Engine, "sessionHandle" | "busyAction" | "controlRun">;
  run: HybridRunSummary;
}

function useRunDetail(handle: string | null, run: HybridRunSummary) {
  const { api } = useKernel();
  const [detail, setDetail] = useState<HybridRunDetail | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [revision, retry] = useState(0);
  useEffect(() => {
    if (!handle) return;
    const controller = new AbortController();
    const { signal } = controller;
    void api.microLab.remoteEngine.getRun(handle, run.run_id, signal).then(result => {
      if (signal.aborted) return;
      setDetail(result);
      setProblem(null);
    }).catch(error => {
      if (signal.aborted) return;
      setProblem(error instanceof Error ? error.message : "Could not read the latest run.");
    });
    return () => controller.abort();
  }, [api.microLab, handle, run.run_id, run.updated_at_ms, run.status, revision]);

  return { detail, problem, retry };
}

function RunActions({ engine, run }: ActivityProps) {
  const [confirm, setConfirm] = useState(false);
  const failed = run.status === "failed";
  const busy = Boolean(engine.busyAction) || run.status === "cancelling";
  return (
    <div className="fm-ce__line">
      {confirm ? (
        <>
          <span>Stop this run? Unverified files stay on MicroLab.</span>
          <Button size="sm" type="button" onClick={() => setConfirm(false)}>Back</Button>
          <Button size="sm" type="button" disabled={busy} variant="danger" onClick={async () => {
            await engine.controlRun(run.run_id, "cancel"); setConfirm(false);
          }}>Confirm stop</Button>
        </>
      ) : (
        <>
          {failed && run.recovery !== "confirm_stop" && <Button size="sm" type="button" disabled={busy}
            onClick={() => void engine.controlRun(run.run_id, "resume_from_failed_stage")}>
            <RotateCw aria-hidden size={13} />Resume</Button>}
          <Button size="sm" variant="ghost" type="button" disabled={busy} onClick={() => setConfirm(true)}>
            <Square aria-hidden size={11} />{run.recovery === "confirm_stop" ? "Retry stop" : run.status === "cancelling" ? "Stopping…" : "Stop"}</Button>
        </>
      )}
    </div>
  );
}

function RunStatus({ run, stage }: { run: HybridRunSummary; stage?: HybridRunDetail["stages"][number] }) {
  const active = isEngineRunActive(run.status);
  const label = run.status === "running" && stage?.status === "provisioning" ? "Waiting for MicroLab"
    : run.status === "running" && stage?.status === "syncing" ? "Transferring files" : unconfirmedRunLabel(run) ?? run.status;
  return (
    <div className="fm-ce__line" role="status">
      {active ? <LoaderCircle size={16} className="fm-ce__spin" aria-hidden />
        : run.status === "failed" ? <CircleAlert size={16} aria-hidden /> : <CheckCircle2 size={16} aria-hidden />}
      <strong>{run.name}</strong>
      <span className="fm-ce__status" data-state={run.status}>{label}</span>
    </div>
  );
}

export function ComputeActivity({ engine, run }: ActivityProps) {
  const { detail, problem, retry } = useRunDetail(engine.sessionHandle, run);
  const active = isEngineRunActive(run.status);
  const failed = run.status === "failed";
  const stage = detail?.stages.find(s => s.status !== "completed") ?? detail?.stages.at(-1);
  const message = failed ? stage?.error_summary : null;
  const downloaded = detail?.stages.reduce((n, s) => n + s.downloaded_bytes, 0) ?? 0;
  return (
    <section className="fm-ce__activity" aria-label="Study progress">
      <RunStatus run={run} stage={stage} />
      <p>{time(run.created_at_ms)} · {run.completed_stages}/{run.total_stages} completed
        {stage ? " · " + stage.label : ""}
        {stage?.worker_task_ids?.length ? " · " + stage.worker_task_ids.map(id => "#" + id).join(", ") : ""}
        {downloaded > 0 ? " · " + formatBytesCompact(downloaded) + " received" : ""}</p>
      {active && <progress aria-label="Completed study segments" max={run.total_stages} value={run.completed_stages} />}
      {run.recovery === "resume_or_stop" && <p>Use Resume to check the same task or retrieve its results. Stop requests cancellation if it is still running.</p>}
      {run.recovery === "confirm_stop" && <p>MicroLab has not confirmed the stop. Use Retry stop to check the same task.</p>}
      {message && <p role="alert">{microLabMessage(message)}</p>}
      {problem && <div role="alert">{microLabMessage(problem)} <Button size="sm" type="button" onClick={() => retry(v => v + 1)}>Retry</Button></div>}
      <details>
        <summary>Local results and execution details</summary>
        <code>{run.output_directory}</code>
        {detail?.stages.map(s => (
          <p key={s.stage_id}>{s.label} · {s.resolved_target === "local" ? "Local" : "MicroLab"} · {s.status === "failed" ? unconfirmedRunLabel(run) ?? s.status : s.status}
            {s.worker_task_ids?.length ? " · " + s.worker_task_ids.map(id => "#" + id).join(", ") : ""}</p>
        ))}
      </details>
      {(active || (failed && (!run.runner_id || run.recovery))) && <RunActions engine={engine} run={run} />}
    </section>
  );
}
