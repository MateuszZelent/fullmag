"use client";

import { useEffect, useMemo, useRef, useState } from "react";
import { Network } from "lucide-react";

import { ControlRoomApiError } from "@/kernel/api/ControlRoomApi";
import type { CpuMpiCommand, CpuMpiSpec, MicroLabQueue } from "@/kernel/resources/microLabQueue";
import { Button } from "@/shared/ui/Button";
import {
  Dialog, DialogClose, DialogContent, DialogDescription, DialogHeader, DialogTitle, DialogTrigger,
} from "@/shared/ui/Dialog";
import { Input } from "@/shared/ui/Input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/shared/ui/Select";
import { safeRandomUuid } from "@/shared/utils/safeRandomUuid";
import { MAX_CPU_MPI_NODES, maxRanksPerNode, validCpuMpiTopology } from "@/kernel/resources/cpuMpiTopology";

import type { Catalog } from "./microLabActivity";
import {
  hasPendingSolve, MicroLabCpuMpiSolve, MicroLabCpuMpiSolveHistory, solveHistory, type SolveSelection, type SolveTarget,
} from "./MicroLabCpuMpiSolve";

type Props = { catalog: Catalog; queue: MicroLabQueue; user: number };
type Receipt = Awaited<ReturnType<MicroLabQueue["cpuMpiReservation"]>>;
type Plan = Awaited<ReturnType<MicroLabQueue["planCpuMpi"]>>;
const modes = {
  pcss_runner: "Shared Runner", pcss_per_compute: "On demand", pcss_reserved: "Keep reserved",
  headless: "Headless", "remote-controlled": "Remote session", remote: "Interactive WebUI", pool: "Pool",
} satisfies Record<CpuMpiSpec["mode"], string>;

const settled = new Set(["COMPLETED", "FAILED", "CANCELLED", "TIMEOUT", "ERROR"]);
const releaseBlocked = new Set([
  ...settled, "submission_unknown", "cancellation_requested",
]);

export function MicroLabCpuMpi(props: Props) {
  return (
    <Dialog>
      <DialogTrigger asChild>
        <Button size="sm" type="button" variant="secondary">
          <Network aria-hidden="true" size={14} /> CPU nodes
        </Button>
      </DialogTrigger>
      <DialogContent className="fm-home-dialog fm-ml-launch-sheet fm-ml-reserve">
        <DialogHeader className="fm-ml-launch-sheet__head">
          <DialogTitle>Reserve CPU nodes</DialogTitle>
          <DialogDescription>
            This reservation uses your MicroLab quota until you release it or time runs out.
            Reserve nodes first, then select a confirmed worker to run a CPU MPI solve when available.
          </DialogDescription>
          <DialogClose asChild><Button className="fm-ml-launch-close" type="button" size="sm" variant="ghost">Close</Button></DialogClose>
        </DialogHeader>
        <div className="fm-ml-launch-sheet__body"><CpuMpiDraft {...props} /></div>
      </DialogContent>
    </Dialog>
  );
}

function lastId(key: string) {
  try { return sessionStorage.getItem(key) ?? ""; } catch { return ""; }
}

function reservationError(operation: CpuMpiCommand["operation"], cause: unknown) {
  return operation === "status_cpu_mpi" && cause instanceof ControlRoomApiError
    && cause.status === 404 && cause.code === "microlab_mpi_reservation_not_found" ? "missing" : "unconfirmed";
}

function solveTarget(requestId: string, row: Receipt["reservations"][number]): SolveTarget | undefined {
  if (row.status !== "RUNNING" || !row.control_host || !row.allocated_hosts.length
    || !row.slurm_job_id || !row.attempt_id) return;
  return { request_id: requestId, task_id: row.task_id, expected_attempt_id: row.attempt_id,
    expected_slurm_job_id: row.slurm_job_id };
}

export function CpuMpiDraft({ queue, user, catalog }: Props) {
  const key = "fullmag.cpu-mpi." + user;
  const [id, setId] = useState(() => lastId(key));
  const [receipt, setReceipt] = useState<Receipt>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<ReturnType<typeof reservationError> | null>(null);
  const sending = useRef(false);
  const [recent, setRecent] = useState<string[]>([]);
  const [solve, setSolve] = useState<SolveSelection>();
  const [, setSolveRevision] = useState(0);
  const finished = receipt?.reservations.every(row => settled.has(row.status)) ?? false;
  const restoring = !receipt && !error;

  useEffect(() => {
    if (!id || busy || finished) return;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let pending = false;
    const controller = new AbortController();
    const { signal } = controller;

    function schedule() {
      clearTimeout(timer);
      if (!signal.aborted && !document.hidden) timer = setTimeout(refresh, 30000);
    }
    async function refresh() {
      if (pending || signal.aborted || sending.current || document.hidden) return;
      pending = true;
      try {
        const update = await queue.cpuMpiReservation({ operation: "status_cpu_mpi", request_id: id }, signal);
        if (!signal.aborted && !sending.current) {
          setReceipt(update);
          setError(null);
        }
      } catch (cause) {
        if (!signal.aborted && !sending.current) setError(reservationError("status_cpu_mpi", cause));
      } finally {
        pending = false;
        schedule();
      }
    }
    function onVisibilityChange() {
      clearTimeout(timer);
      if (!document.hidden) void refresh();
    }
    document.addEventListener("visibilitychange", onVisibilityChange);
    if (restoring) timer = setTimeout(refresh, 0);
    else schedule();
    return () => {
      controller.abort();
      clearTimeout(timer);
      document.removeEventListener("visibilitychange", onVisibilityChange);
    };
  }, [busy, finished, id, queue, restoring]);

  function remember(value: string) {
    setId(value);
    try { sessionStorage.setItem(key, value); } catch { /* The UUID stays visible in the dialog. */ }
  }

  async function send(command: CpuMpiCommand) {
    if (sending.current) return;
    sending.current = true;
    setBusy(true);
    setError(null);
    remember(command.request_id);
    try {
      setReceipt(await queue.cpuMpiReservation(command));
    } catch (cause) {
      setError(reservationError(command.operation, cause));
    } finally {
      sending.current = false;
      setBusy(false);
    }
  }

  const history = solveHistory(user);
  const canSolve = catalog.cpu_mpi_box_solve_enabled === true;
  const allocation = receipt?.spec.allocation;
  const selectedActive = Boolean(canSolve && !error && !busy && receipt && solve && allocation && receipt.reservations.some(row => {
    const target = solveTarget(receipt.request_id, row);
    return target && row.allocated_hosts.length === allocation.nodes && target.request_id === solve.target.request_id && target.task_id === solve.target.task_id
      && target.expected_attempt_id === solve.target.expected_attempt_id
      && target.expected_slurm_job_id === solve.target.expected_slurm_job_id;
  }));
  const solveUi = <>
    <MicroLabCpuMpiSolveHistory records={history} open={setSolve} />
    {solve && <MicroLabCpuMpiSolve key={JSON.stringify(solve)} queue={queue} user={user} selection={solve}
      allocation={selectedActive && allocation ? {
        nodes: allocation.nodes, ranks: allocation.nodes * allocation.ranks_per_node,
      } : undefined}
      close={() => setSolve(undefined)}
      changed={() => setSolveRevision(value => value + 1)} />}
  </>;

  if (!id) {
    const ids = Array.from(new Set([...recent, ...(catalog.cpu_mpi_open_requests ?? [])]));
    return (
      <>
        {ids.length > 0 && (
          <details className="fm-ml-history">
            <summary>Resume a reservation ({ids.length})</summary>
            {ids.map(requestId => (
              <Button key={requestId} type="button" variant="ghost"
                onClick={() => void send({ operation: "status_cpu_mpi", request_id: requestId })}>
                {requestId}
              </Button>
            ))}
          </details>
        )}
        {solveUi}
        <Sizing queue={queue} catalog={catalog} reserve={send} />
      </>
    );
  }
  return (
    <>
    {solveUi}
    <div className="fm-queue-form" aria-busy={busy}>
      <fieldset disabled={busy}>
        <p className="fm-ml-note">Request ID <code>{id}</code></p>
        {error && <p role="alert">{error === "missing"
          ? "Request ID not found. Check the ID before requesting more nodes."
          : "No confirmation. Check this ID before requesting more nodes."}</p>}
        {receipt && <p>{modes[receipt.spec.mode]} · {receipt.spec.partition} · {receipt.duration_minutes} min</p>}
        {receipt?.reservations.map(row => {
          const pending = !!row.attempt_id && !!row.slurm_job_id && hasPendingSolve(history, {
            request_id: receipt.request_id, task_id: row.task_id, expected_attempt_id: row.attempt_id,
            expected_slurm_job_id: row.slurm_job_id,
          });
          return <section className="fm-ml-line" key={row.task_id}>
            <div>
              <strong>#{row.task_id} · {row.status}</strong>
              <p>{row.slurm_job_id ? "Slurm " + row.slurm_job_id : "Awaiting Slurm ID"}</p>
              <p>{row.control_host ? "Control host " + row.control_host + " · " + row.allocated_hosts.join(", ")
                : "Placement unconfirmed"}</p>
              {pending && <p>Check solve before releasing these nodes.</p>}
            </div>
            {canSolve && solveTarget(receipt.request_id, row) && <Button type="button" variant="primary"
              onClick={() => {
                const target = solveTarget(receipt.request_id, row);
                if (target) setSolve({ target });
              }}>Solve CPU #{row.task_id}</Button>}
            <Button type="button" variant="secondary" disabled={!!error || pending || releaseBlocked.has(row.status)}
              onClick={() => void send({ operation: "release_cpu_mpi", request_id: id,
                task_id: row.task_id, expected_attempt_id: row.attempt_id, expected_slurm_job_id: row.slurm_job_id })}>
              Release #{row.task_id}
            </Button>
          </section>;
        })}
        <div className="fm-prefs-actions">
          <Button type="button" variant="secondary"
            onClick={() => void send({ operation: "status_cpu_mpi", request_id: id })}>Check status</Button>
          <Button type="button" variant="ghost" disabled={error ? error !== "missing" : !receipt} onClick={() => {
            if (!finished) setRecent(old => [id, ...old.filter(other => other !== id)].slice(0, 100));
            remember("");
            setError(null);
            setReceipt(undefined);
          }}>
            New request
          </Button>
        </div>
        <p className="fm-ml-hint">Keep the ID for recovery. Closing this dialog leaves reservations active.</p>
      </fieldset>
    </div>
    </>
  );
}

function Sizing({ queue, catalog, reserve }: Pick<Props, "queue" | "catalog"> & {
  reserve: (command: CpuMpiCommand) => Promise<void>;
}) {
  const [mode, setMode] = useState<CpuMpiSpec["mode"]>("pcss_runner");
  const [project, setProject] = useState<number | null>(null);
  const [partition, setPartition] = useState<CpuMpiSpec["partition"]>("standard");
  const [nodes, setNodes] = useState(2);
  const [ranks, setRanks] = useState(2);
  const [threads, setThreads] = useState(8);
  const [ram, setRam] = useState(64);
  const [lookup, setLookup] = useState("");
  const [minutes, setMinutes] = useState(10);
  const [workers, setWorkers] = useState(1);
  const [check, setCheck] = useState<{ spec: CpuMpiSpec; plan?: Plan }>();
  const spec = useMemo<CpuMpiSpec>(() => ({
    mode, partition, num_gpus: 0, project_id: project, max_workers: mode === "pool" ? workers : 1,
    allocation: {
      schema: "fullmag.microlab.cpu_mpi.v1", fabric: "infiniband_required",
      nodes, ranks_per_node: ranks, threads_per_rank: threads, memory_mib_per_node: ram * 1024,
    },
  }), [mode, partition, project, nodes, ranks, threads, ram, workers]);
  const inScope = project == null ? mode === "pcss_runner" : catalog.projects.some(p => p.id === project);
  const limit = catalog.cpu_mpi_max_nodes ?? 0;
  const maxThreads = Math.floor((mode === "remote" ? 44 : 124) / Math.max(1, ranks));
  const minThreads = ranks === 2 ? 3 : 6;
  const maxRam = mode === "remote" ? 700 : 1024;
  const valid = [ranks, threads, ram, spec.max_workers].every(Number.isInteger)
    && validCpuMpiTopology(nodes, ranks) && threads >= minThreads && threads <= maxThreads
    && ram >= 24 && ram <= maxRam && (mode !== "pool" || (workers >= 1 && workers <= 32));
  useEffect(() => {
    if (!inScope || !valid || limit === 0) return;
    const controller = new AbortController();
    void queue.planCpuMpi(spec, controller.signal).then(
      plan => { if (!controller.signal.aborted) setCheck({ spec, plan }); },
      () => { if (!controller.signal.aborted) setCheck({ spec }); },
    );
    return () => controller.abort();
  }, [queue, inScope, spec, limit, valid]);
  const budget = valid && inScope && check?.spec === spec ? check.plan?.budget : undefined;
  const count = budget?.concurrent_nodes ?? 0;
  const enabled = count > 0 && count <= limit && Number.isInteger(minutes) && minutes > 0 && minutes <= 10080;
  return (
    <form className="fm-queue-form" onSubmit={event => {
      event.preventDefault();
      if (enabled) void reserve({ operation: "reserve_cpu_mpi", request_id: safeRandomUuid(),
        duration_minutes: minutes, spec });
    }}>
      <fieldset>
        <div className="fm-ml-line">
          <div className="fm-ml-field">Launch mode
            <Select value={mode} onValueChange={value => {
              const next = Object.keys(modes).find((m): m is CpuMpiSpec["mode"] => m === value);
              if (next) setMode(next);
            }}>
              <SelectTrigger aria-label="Launch mode"><SelectValue /></SelectTrigger>
              <SelectContent>{Object.entries(modes).map(([m, label]) =>
                <SelectItem key={m} value={m}>{label}</SelectItem>)}</SelectContent>
            </Select>
          </div>
          <div className="fm-ml-field">Project
            <Select value={project == null ? mode === "pcss_runner" ? "personal" : "" : String(project)}
              onValueChange={value => setProject(value === "personal" ? null : Number(value))}>
              <SelectTrigger aria-label="Project"><SelectValue placeholder="Choose project" /></SelectTrigger>
              <SelectContent>
                {mode === "pcss_runner" && <SelectItem value="personal">Personal</SelectItem>}
                {catalog.projects.map(p => <SelectItem key={p.id} value={String(p.id)}>{p.name}</SelectItem>)}
              </SelectContent>
            </Select>
          </div>
        </div>
        <div className="fm-ml-line">
          <div className="fm-ml-field">CPU partition
            <div className="fm-ml-sheet-modes fm-ml-cpu-options" role="group" aria-label="CPU partition">
              {(["standard", "proxima-cpu"] as const).map(p =>
                <Button key={p} type="button" variant="ghost" aria-pressed={p === partition}
                  onClick={() => setPartition(p)}>{p}</Button>)}
            </div>
          </div>
          <div className="fm-ml-field">Nodes per worker
            <select aria-label="Nodes per worker" value={nodes} onChange={event => {
              const n = Number(event.target.value);
              setNodes(n);
              setRanks(old => Math.min(old, maxRanksPerNode(n)));
            }}>
              {Array.from({ length: MAX_CPU_MPI_NODES }, (_, i) =>
                <option key={i} value={i + 1}>{i + 1} {i ? "nodes" : "node"}</option>)}
            </select>
          </div>
        </div>
        <div className="fm-ml-resources fm-ml-cpu-resources">
          <NumberField label="Ranks per node" value={ranks} change={setRanks} max={maxRanksPerNode(nodes)} />
          <NumberField label="Threads per rank" value={threads} change={setThreads} min={minThreads} max={maxThreads} />
          <NumberField label="GiB per node" value={ram} change={setRam} min={24} max={maxRam} />
          <NumberField label="Minutes" value={minutes} change={setMinutes} max={10080} />
          {mode === "pool" && <NumberField label="Workers" value={workers} change={setWorkers} max={32} />}
        </div>
      </fieldset>
      <footer>
        <p role="status">{!limit ? "New CPU reservations are disabled on this server."
          : !inScope ? "Select a project to check the allocation."
          : !valid ? "Use " + (maxRanksPerNode(nodes) === 1 ? "one rank" : "1 or 2 ranks") + ", " + minThreads + "–" + maxThreads + " threads per rank and 24–" + maxRam + " GiB per node."
          : !budget ? check?.spec === spec ? "Cannot confirm this allocation. Check resources and access." : "Checking resources…"
          : count > limit ? "Requested " + count + " nodes. Account limit " + limit + "."
          : [budget.ranks + " ranks", budget.solver_cpus + " solver CPUs", budget.allocated_cpus + " allocated CPUs per worker"].join(" · ")}</p>
        <Button type="submit" variant="primary" disabled={!enabled}>Reserve {count || nodes} {(count || nodes) === 1 ? "node" : "nodes"}</Button>
      </footer>
      <details className="fm-ml-history">
        <summary>Find a previous request</summary>
        <div className="fm-ml-line">
          <Input aria-label="Reservation request ID" placeholder="Request UUID" value={lookup}
            onChange={event => setLookup(event.target.value.trim())}
            onKeyDown={event => { if (event.key === "Enter") event.preventDefault(); }} />
          <Button type="button" variant="secondary" disabled={!/^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/.test(lookup)}
            onClick={() => void reserve({ operation: "status_cpu_mpi", request_id: lookup })}>Check status</Button>
        </div>
      </details>
    </form>
  );
}

function NumberField({ label, value, change, min = 1, max }: {
  label: string; value: number; change: (n: number) => void; min?: number; max: number;
}) {
  return <label className="fm-ml-field">{label}
    <Input type="number" value={value || ""} min={min} max={max} required
      onChange={event => change(Number(event.target.value))} />
  </label>;
}
