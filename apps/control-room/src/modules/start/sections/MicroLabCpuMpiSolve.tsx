"use client";

import { useRef, useState } from "react";

import {
  parseCpuMpiBox, type CpuMpiBox, type CpuMpiSolveCommand, type CpuMpiSolveReply, type MicroLabQueue,
} from "@/kernel/resources/microLabQueue";
import { ControlRoomApiError } from "@/kernel/api/ControlRoomApi";
import { Button } from "@/shared/ui/Button";
import { Dialog, DialogClose, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/shared/ui/Dialog";
import { Input } from "@/shared/ui/Input";
import { safeRandomUuid } from "@/shared/utils/safeRandomUuid";

type StatusCommand = Extract<CpuMpiSolveCommand, { operation: "status_cpu_mpi_solve" }>;
export type SolveTarget = Pick<StatusCommand,
  "request_id" | "task_id" | "expected_attempt_id" | "expected_slurm_job_id">;
type SolveRecord = SolveTarget & {
  solve_id: string; created_at: number; model?: CpuMpiBox; reply?: CpuMpiSolveReply;
};
type SendAction = "start" | "check" | "retry";
export type SolveSelection = { target: SolveTarget; solveId?: string };

const prefix = (user: number) => `fullmag.cpu-mpi-solve.v1.${user}.`;
const uuid = /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/;
const attempt = /^[a-zA-Z0-9_-]{1,64}$/;
const job = /^[1-9][0-9]{0,18}$/;

function storageKey(user: number, record: SolveRecord) {
  return prefix(user) + [record.request_id, record.task_id, record.expected_attempt_id,
    record.expected_slurm_job_id, record.solve_id].join(".");
}

function sameTarget(a: SolveTarget, b: SolveTarget) {
  return a.request_id === b.request_id && a.task_id === b.task_id
    && a.expected_attempt_id === b.expected_attempt_id
    && a.expected_slurm_job_id === b.expected_slurm_job_id;
}

function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

function isReply(value: unknown, record: SolveRecord): value is CpuMpiSolveReply {
  if (!isObject(value) || value.request_id !== record.request_id || value.task_id !== record.task_id
    || value.expected_attempt_id !== record.expected_attempt_id
    || value.expected_slurm_job_id !== record.expected_slurm_job_id || value.solve_id !== record.solve_id
    || (value.operation !== "solve_cpu_mpi" && value.operation !== "status_cpu_mpi_solve")
    || (value.engine !== "fdm" && value.engine !== "fem")
    || !Number.isInteger(value.nodes) || !Number.isInteger(value.ranks)) return false;
  if (value.state === "running" || value.state === "failed") return value.summary === null;
  if (value.state !== "succeeded" || !isObject(value.summary)) return false;
  const summary = value.summary;
  return ["steps", "time_s", "solve_seconds", "peak_rss_kib", "energy_j", "max_unit_error"]
    .every(key => typeof summary[key] === "number" && Number.isFinite(summary[key]))
    && Array.isArray(summary.mean_m) && summary.mean_m.length === 3
    && summary.mean_m.every(n => typeof n === "number" && Number.isFinite(n));
}

function readRecords(user: number): SolveRecord[] {
  const records: SolveRecord[] = [];
  for (let i = 0; i < sessionStorage.length; i++) {
    const key = sessionStorage.key(i);
    if (!key?.startsWith(prefix(user))) continue;
    try {
      const value: unknown = JSON.parse(sessionStorage.getItem(key) ?? "null");
      if (!isObject(value) || typeof value.request_id !== "string" || !uuid.test(value.request_id)
        || !Number.isSafeInteger(value.task_id) || Number(value.task_id) <= 0
        || typeof value.expected_attempt_id !== "string" || !attempt.test(value.expected_attempt_id)
        || typeof value.expected_slurm_job_id !== "string" || !job.test(value.expected_slurm_job_id)
        || typeof value.solve_id !== "string" || !uuid.test(value.solve_id)
        || typeof value.created_at !== "number" || !Number.isFinite(value.created_at)) continue;
      const record = value as SolveRecord;
      if (key !== storageKey(user, record)) continue;
      if (record.reply && !isReply(record.reply, record)) delete record.reply;
      if (record.model) {
        try {
          record.model = parseCpuMpiBox(JSON.stringify(record.model));
        } catch { delete record.model; }
      }
      records.push(record);
    } catch { /* Ignore malformed entries. */ }
  }
  return records.sort((a, b) => b.created_at - a.created_at);
}

function saveRecord(user: number, record: SolveRecord) {
  const key = storageKey(user, record);
  const value = JSON.stringify(record);
  sessionStorage.setItem(key, value);
  if (sessionStorage.getItem(key) !== value) throw new Error("Cannot save solve identity");
}

export function MicroLabCpuMpiSolveHistory({ user, open }: {
  user: number; open: (selection: SolveSelection) => void;
}) {
  let records: SolveRecord[] = [];
  try { records = readRecords(user); } catch { /* Storage is unavailable. */ }
  if (!records.length) return null;
  return <details className="fm-ml-history">
    <summary>Previous CPU solves ({records.length})</summary>
    {records.map(record => <div className="fm-ml-line" key={record.solve_id}>
      <span>#{record.task_id} · Slurm {record.expected_slurm_job_id} · {record.reply?.state ?? "Unconfirmed"}</span>
      <Button type="button" variant="ghost" onClick={() => open({ target: record, solveId: record.solve_id })}>
        Open solve {record.solve_id}
      </Button>
    </div>)}
  </details>;
}

function fitsPartition(model: CpuMpiBox, ranks: number) {
  const [nx, ny, nz] = model.cells;
  if (model.engine === "fem") return nx * ny * nz >= ranks;
  // FDM partitions X and Y only. Each rank must own a nonempty tile.
  for (let x = 1; x <= Math.min(nx, ranks); x++) {
    if (ranks % x === 0 && ranks / x <= ny) return true;
  }
  return false;
}

export function MicroLabCpuMpiSolve({ queue, user, selection, ranks, close, changed }: {
  queue: MicroLabQueue; user: number; selection: SolveSelection; ranks?: number;
  close: () => void; changed: () => void;
}) {
  const { target, solveId } = selection;
  const [record, setRecord] = useState<SolveRecord | undefined>(() => {
    try {
      return readRecords(user).find(r => sameTarget(r, target) && (!solveId || r.solve_id === solveId));
    } catch { return undefined; }
  });
  const [model, setModel] = useState<CpuMpiBox>();
  const [error, setError] = useState<string>();
  const [busy, setBusy] = useState(false);
  const [checkedWithoutConfirmation, setCheckedWithoutConfirmation] = useState(false);
  const sending = useRef(false);
  const returnFocus = useRef<HTMLElement | null>(
    typeof document !== "undefined" && document.activeElement instanceof HTMLElement ? document.activeElement : null,
  );
  const fileVersion = useRef(0);
  const terminal = record?.reply?.state === "succeeded" || record?.reply?.state === "failed";
  const canSubmit = ranks !== undefined && [2, 3, 4, 6].includes(ranks);
  const fits = model && canSubmit && fitsPartition(model, ranks);
  const mayStart = canSubmit && !solveId && (!record || terminal);
  const mayRetry = canSubmit && !solveId && checkedWithoutConfirmation && !record?.reply && !!record?.model
    && fitsPartition(record.model, ranks);

  async function loadFile(file?: File) {
    const version = ++fileVersion.current;
    setModel(undefined);
    setError(undefined);
    if (!file) return;
    if (file.size > 4096) {
      setError("The exported JSON file must be at most 4096 bytes.");
      return;
    }
    try {
      const parsed = parseCpuMpiBox(await file.text());
      if (version === fileVersion.current) setModel(parsed);
    } catch {
      if (version === fileVersion.current) setError("Invalid CPU MPI box JSON. Export the model again from the SDK.");
    }
  }

  async function send(action: SendAction) {
    if (sending.current || (action === "start" && (!mayStart || !fits))
      || (action === "retry" && !mayRetry) || (action === "check" && !record)) return;
    sending.current = true;
    setBusy(true);
    setError(undefined);
    setCheckedWithoutConfirmation(false);
    let current = record;
    let checking = false;
    try {
      if (action === "start") {
        // Recheck storage before creating an identity, including after another dialog was opened.
        const latest = readRecords(user).find(r => sameTarget(r, target));
        if (latest && latest.reply?.state !== "succeeded" && latest.reply?.state !== "failed") {
          setRecord(latest);
          setError("Check the previous solve before starting another.");
          return;
        }
        if (!model) return;
        current = { ...target, solve_id: safeRandomUuid(), model,
          created_at: Math.max(Date.now(), (latest?.created_at ?? 0) + 1) };
        saveRecord(user, current);
        setRecord(current);
        setModel(undefined);
        changed();
      } else if (action === "retry") {
        // Retry only the latest unconfirmed identity with its validated, persisted model.
        const latest = readRecords(user).find(r => sameTarget(r, target));
        if (!latest || latest.solve_id !== record?.solve_id || latest.reply || !latest.model
          || JSON.stringify(latest.model) !== JSON.stringify(record?.model)) {
          if (latest) setRecord(latest);
          setError("The solve changed. Check its current status before continuing.");
          return;
        }
        current = latest;
      } else if (current) {
        const saved = readRecords(user).find(r => sameTarget(r, target) && r.solve_id === current?.solve_id);
        if (!saved) throw new Error("Solve identity unavailable");
        current = saved;
      }
      if (!current) return;
      const identity = {
        request_id: current.request_id, task_id: current.task_id,
        expected_attempt_id: current.expected_attempt_id, expected_slurm_job_id: current.expected_slurm_job_id,
        solve_id: current.solve_id,
      };
      const command: CpuMpiSolveCommand = action !== "check" && current.model
        ? { operation: "solve_cpu_mpi", ...identity, model: current.model }
        : { operation: "status_cpu_mpi_solve", ...identity };
      if (action !== "check" && command.operation !== "solve_cpu_mpi") throw new Error("Solve model unavailable");
      checking = action === "check";
      const reply = await queue.cpuMpiSolve(command);
      checking = false;
      if (!isReply(reply, current) || reply.operation !== command.operation) throw new Error("Solve identity changed");
      // A late response must never replace a terminal status checked in another dialog.
      const currentId = current.solve_id;
      const persisted = readRecords(user).find(r => r.solve_id === currentId && sameTarget(r, target));
      const updated: SolveRecord = persisted?.reply && persisted.reply.state !== "running"
        ? persisted : { ...identity, created_at: current.created_at, reply };
      setRecord(updated);
      saveRecord(user, updated);
      changed();
    } catch (cause) {
      if (checking && current && !current.reply && !(cause instanceof ControlRoomApiError
        && (cause.status === 401 || cause.status === 403))) {
        try {
          const latest = readRecords(user).find(r => sameTarget(r, target));
          if (latest && latest.solve_id === current.solve_id && !latest.reply && latest.model) {
            setRecord(latest);
            setCheckedWithoutConfirmation(true);
          }
        } catch { /* Storage is unavailable. */ }
      }
      setError(action === "check" ? "Solve status unavailable. Keep the solve ID and check again."
        : "Solve confirmation unavailable. Use Check solve before starting another.");
    } finally {
      sending.current = false;
      setBusy(false);
    }
  }

  return <Dialog open onOpenChange={open => { if (!open) close(); }}>
    <DialogContent className="fm-home-dialog fm-ml-launch-sheet" onCloseAutoFocus={event => {
      event.preventDefault();
      if (returnFocus.current?.isConnected) returnFocus.current.focus();
    }}>
      <DialogHeader className="fm-ml-launch-sheet__head">
        <DialogTitle>CPU MPI solve</DialogTitle>
        <DialogDescription>Task #{target.task_id} · Slurm {target.expected_slurm_job_id}</DialogDescription>
        <DialogClose asChild><Button className="fm-ml-launch-close" type="button" size="sm" variant="ghost">Close</Button></DialogClose>
      </DialogHeader>
      <div className="fm-ml-launch-sheet__body fm-ml-solve" aria-busy={busy}>
        {record && <div className="fm-ml-solve__record">
          <div className="fm-ml-solve__line">
            {record.reply && <strong>{record.reply.engine.toUpperCase()} · {record.reply.nodes} nodes · {record.reply.ranks} MPI ranks</strong>}
            <span className="fm-ml-status-pill" role="status" data-tone={
              record.reply?.state === "succeeded" ? "running" : record.reply?.state === "failed" ? "failed" : "queued"
            }><i aria-hidden="true" />{record.reply?.state ?? "Confirmation pending"}</span>
          </div>
          {record.reply?.summary && <dl className="fm-ml-solve__stats">
            <div><dt>Simulated time</dt><dd>{Number((record.reply.summary.time_s * 1e12).toPrecision(6))} ps</dd></div>
            <div><dt>Solver time</dt><dd>{Number(record.reply.summary.solve_seconds.toPrecision(5))} s</dd></div>
            <div><dt>Peak RSS</dt><dd title={`${record.reply.summary.peak_rss_kib} KiB`}>
              {(record.reply.summary.peak_rss_kib / 1024).toFixed(2)} MiB
            </dd></div>
            <div><dt>Total energy</dt><dd>{record.reply.summary.energy_j.toExponential(5)} J</dd></div>
            <div className="fm-ml-solve__mean"><dt>Mean magnetization m</dt>
              <dd>({record.reply.summary.mean_m.map(x => Number(x.toPrecision(8))).join(", ")})</dd>
            </div>
          </dl>}
          <div className="fm-ml-solve__line">
            <p className="fm-ml-solve__id">Solve ID <code>{record.solve_id}</code></p>
            <Button type="button" variant="secondary" disabled={busy} onClick={() => void send("check")}>Check solve</Button>
          </div>
          {mayRetry && record?.model && <>
            <p>Retry {record.model.engine.toUpperCase()} · {record.model.cells.join(" × ")} cells · {record.model.steps} steps · dt {record.model.dt_s} s</p>
            <Button type="button" variant="primary" disabled={busy}
              onClick={() => void send("retry")}>Retry same solve</Button>
          </>}
        </div>}
        {mayStart && <div className="fm-ml-solve__submit">
          <label className="fm-ml-field">{record ? "New solve" : "Model"} · SDK box JSON (up to 4096 bytes)
            <Input type="file" accept=".json,application/json" disabled={busy}
              onChange={event => void loadFile(event.target.files?.[0])} />
          </label>
          {model && <p>{model.engine.toUpperCase()} · {model.cells.join(" × ")} cells · {model.steps} steps · dt {model.dt_s} s</p>}
          {model && !fits && <p role="alert">This grid cannot be partitioned across {ranks} MPI ranks.</p>}
          <Button type="button" variant="primary" disabled={!fits || busy} onClick={() => void send("start")}>Confirm Solve CPU</Button>
        </div>}
        {error && <p role="alert">{error}</p>}
      </div>
    </DialogContent>
  </Dialog>;
}
