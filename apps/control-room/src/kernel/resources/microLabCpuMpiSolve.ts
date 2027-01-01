import type { MicroLabCommand, MicroLabQueueReply } from "../api/apiTypes";
import { validCpuMpiTopology } from "./cpuMpiTopology";

type SolveOperation = "solve_cpu_mpi" | "status_cpu_mpi_solve";
export type CpuMpiSolveCommand = Extract<MicroLabCommand, { operation: SolveOperation }>;
export type CpuMpiSolveReply = Extract<MicroLabQueueReply, { operation: SolveOperation }>;
type CpuMpiModel = Extract<CpuMpiSolveCommand, { operation: "solve_cpu_mpi" }>["model"];
export type CpuMpiBox = Extract<CpuMpiModel, { schema: "fullmag.cpu_mpi.box.v1" }>;

const boxKeys = [
  "schema", "engine", "cells", "spacing_m", "steps", "dt_s", "ms_a_m",
  "aex_j_m", "alpha", "gamma0_m_a_s", "m0", "field_a_m", "demag",
] satisfies (keyof CpuMpiBox)[];

function bounded(x: unknown, min: number, max: number): x is number {
  return typeof x === "number" && Number.isFinite(x) && x >= min && x <= max;
}

function triple(v: unknown, min: number, max: number): v is number[] {
  return Array.isArray(v) && v.length === 3 && v.every(x => bounded(x, min, max));
}

function isBox(data: unknown): data is CpuMpiBox {
  if (typeof data !== "object" || data == null || Array.isArray(data)) return false;
  const m = data as Record<string, unknown>;
  return Object.keys(m).length === boxKeys.length && boxKeys.every(k => Object.hasOwn(m, k))
    && m.schema === "fullmag.cpu_mpi.box.v1" && (m.engine === "fdm" || m.engine === "fem")
    && triple(m.cells, 1, 512) && m.cells.every(Number.isInteger)
    && m.cells.reduce((a, b) => a * b, 1) <= (m.engine === "fdm" ? 1048576 : 131072)
    && triple(m.spacing_m, 1e-12, 1e-3) && bounded(m.steps, 1, 100000) && Number.isInteger(m.steps)
    && bounded(m.dt_s, 1e-21, 1e-9) && bounded(m.ms_a_m, Number.MIN_VALUE, 1e8)
    && bounded(m.aex_j_m, 0, 1e-6) && bounded(m.alpha, 0, 10)
    && bounded(m.gamma0_m_a_s, Number.MIN_VALUE, 1e9) && typeof m.demag === "boolean"
    && triple(m.field_a_m, -1e9, 1e9) && triple(m.m0, -1.000000001, 1.000000001)
    && Math.abs(Math.hypot(...m.m0) - 1) <= 1e-10;
}

export function parseCpuMpiBox(text: string): CpuMpiBox {
  if (text.length > 4096 || new TextEncoder().encode(text).length > 4096)
    throw new Error("CPU MPI export exceeds 4096 bytes");
  const box: unknown = JSON.parse(text);
  if (!isBox(box)) throw new Error("Invalid Fullmag CPU MPI box");
  return box;
}

export type SolveExpectation = Pick<CpuMpiBox, "engine" | "steps" | "dt_s"> & {
  nodes: number; ranks: number;
};
type Identity = Pick<CpuMpiSolveCommand,
  "solve_id" | "request_id" | "task_id" | "expected_attempt_id" | "expected_slurm_job_id">;

// Stored records and live responses must satisfy the same contract, including after a lost reply.
export function matchesSolve(identity: Identity, value: unknown, expected?: SolveExpectation): value is CpuMpiSolveReply {
  if (typeof value !== "object" || !value) return false;
  const reply = value as CpuMpiSolveReply;
  if ((reply.operation !== "solve_cpu_mpi" && reply.operation !== "status_cpu_mpi_solve")
      || reply.solve_id !== identity.solve_id || reply.request_id !== identity.request_id
      || reply.expected_attempt_id !== identity.expected_attempt_id || reply.task_id !== identity.task_id
      || reply.expected_slurm_job_id !== identity.expected_slurm_job_id
      || (reply.engine !== "fdm" && reply.engine !== "fem")
      || !Number.isInteger(reply.ranks) || !validCpuMpiTopology(reply.nodes, reply.ranks / reply.nodes)
      || !["running", "failed", "succeeded"].includes(reply.state))
    return false;
  const s = reply.summary;
  if (reply.state === "succeeded") {
    if (!s || !Number.isInteger(s.steps) || s.steps < 1 || s.steps > 100000
        || !bounded(s.time_s, Number.MIN_VALUE, Number.MAX_VALUE)
        || !bounded(s.solve_seconds, 0, Number.MAX_VALUE)
        || !Number.isSafeInteger(s.peak_rss_kib) || s.peak_rss_kib <= 0
        || !Number.isFinite(s.energy_j) || !triple(s.mean_m, -1.000001, 1.000001)
        || !bounded(s.max_unit_error, 0, Number.MAX_VALUE))
      return false;
  } else if (s !== null) return false;
  return !expected || (reply.nodes === expected.nodes && reply.ranks === expected.ranks
    && matchesModel(reply, expected));
}

function matchesModel(reply: CpuMpiSolveReply, model: Pick<CpuMpiBox, "engine" | "steps" | "dt_s">) {
  const s = reply.summary;
  return reply.engine === model.engine && (!s || (s.steps === model.steps
    && Math.abs(s.time_s - model.steps * model.dt_s) <= 1e-9 * s.time_s));
}

export function checkedSolve(command: CpuMpiSolveCommand, reply: MicroLabQueueReply, expected?: SolveExpectation): CpuMpiSolveReply {
  if (!matchesSolve(command, reply, expected) || reply.operation !== command.operation
      || (command.operation === "solve_cpu_mpi" && !matchesModel(reply, command.model)))
    throw new Error("Unexpected CPU MPI solve receipt");
  return reply;
}
