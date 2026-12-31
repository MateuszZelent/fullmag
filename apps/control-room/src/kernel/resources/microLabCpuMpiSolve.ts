import type { MicroLabCommand, MicroLabQueueReply } from "../api/apiTypes";

type SolveOperation = "solve_cpu_mpi" | "status_cpu_mpi_solve";
export type CpuMpiSolveCommand = Extract<MicroLabCommand, { operation: SolveOperation }>;
export type CpuMpiSolveReply = Extract<MicroLabQueueReply, { operation: SolveOperation }>;
export type CpuMpiBox = Extract<CpuMpiSolveCommand, { operation: "solve_cpu_mpi" }>["model"];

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

export function checkedSolve(command: CpuMpiSolveCommand, reply: MicroLabQueueReply): CpuMpiSolveReply {
  if (!("solve_id" in reply) || reply.operation !== command.operation
      || reply.solve_id !== command.solve_id || reply.request_id !== command.request_id
      || reply.expected_attempt_id !== command.expected_attempt_id || reply.task_id !== command.task_id
      || reply.expected_slurm_job_id !== command.expected_slurm_job_id
      || (reply.engine !== "fdm" && reply.engine !== "fem")
      || (reply.nodes !== 2 && reply.nodes !== 3)
      || (reply.ranks !== reply.nodes && reply.ranks !== 2 * reply.nodes)
      || !["running", "failed", "succeeded"].includes(reply.state))
    throw new Error("Unexpected CPU MPI solve receipt");
  const s = reply.summary;
  if (reply.state === "succeeded") {
    if (!s || !Number.isInteger(s.steps) || s.steps < 1 || s.steps > 100000
        || !bounded(s.time_s, Number.MIN_VALUE, Number.MAX_VALUE)
        || !bounded(s.solve_seconds, 0, Number.MAX_VALUE)
        || !Number.isSafeInteger(s.peak_rss_kib) || s.peak_rss_kib <= 0
        || !Number.isFinite(s.energy_j) || !triple(s.mean_m, -1.000001, 1.000001)
        || !bounded(s.max_unit_error, 0, Number.MAX_VALUE))
      throw new Error("Invalid CPU MPI solve summary");
  } else if (s !== null) throw new Error("Unexpected CPU MPI summary");
  if (command.operation === "solve_cpu_mpi") {
    const m = command.model;
    if (reply.engine !== m.engine || (s && (s.steps !== m.steps
        || Math.abs(s.time_s - m.steps * m.dt_s) > 1e-9 * s.time_s)))
      throw new Error("CPU MPI result does not match the model");
  }
  return reply;
}
