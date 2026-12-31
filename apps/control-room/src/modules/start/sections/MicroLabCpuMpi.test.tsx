// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { ControlRoomApiError } from "@/kernel/api/ControlRoomApi";
import type { MicroLabQueue } from "@/kernel/resources/microLabQueue";
import { CpuMpiDraft } from "./MicroLabCpuMpi";

const element = document.createElement("div");
let root: ReturnType<typeof createRoot>;

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  document.body.appendChild(element);
  root = createRoot(element);
});

afterEach(async () => {
  await act(async () => root.unmount());
  element.remove();
  sessionStorage.clear();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

it("checks sizing without reserving, ignores stale plans and binds release to the allocation", async () => {
  type Plan = Awaited<ReturnType<MicroLabQueue["planCpuMpi"]>>;
  const resolve: Array<(plan: Plan) => void> = [];
  const planCpuMpi = vi.fn(() => new Promise<Plan>(done => resolve.push(done)));
  const row = { task_id: 17, attempt_id: "abc", slurm_job_id: "1234", status: "RUNNING",
    control_host: "n2", allocated_hosts: ["n1", "n2", "n3"] };
  const cpuMpiReservation = vi.fn(async command => ({
    ...command, spec: { mode: "pcss_runner", partition: "standard" }, duration_minutes: 10, reservations: [row],
  }));
  const queue = { planCpuMpi, cpuMpiReservation } as unknown as MicroLabQueue;
  const catalog = { operation: "catalog", enabled: true, cpu_mpi_max_nodes: 3,
    projects: [], workers: [] } as const;
  await act(async () => root.render(
    <CpuMpiDraft queue={queue} user={41} catalog={{ ...catalog, projects: [], workers: [] }} />,
  ));
  const click = async (label: string) => {
    const button = Array.from(element.querySelectorAll("button")).find(b => b.textContent === label);
    expect(button).toBeDefined();
    await act(async () => button?.click());
  };
  const nodes = element.querySelector<HTMLSelectElement>('select[aria-label="Nodes per worker"]')!;
  await act(async () => {
    nodes.value = "3";
    nodes.dispatchEvent(new Event("change", { bubbles: true }));
  });
  const reply = (n: number) => ({ budget: { solver_cpus: n*16, allocated_cpus: n*20,
    concurrent_nodes: n, ranks: n*2 } } as Plan);
  await act(async () => resolve[1](reply(3)));
  await act(async () => resolve[0](reply(2)));
  expect(element.textContent).toContain("48 solver CPUs");
  expect(cpuMpiReservation).not.toHaveBeenCalled();
  await click("Reserve 3 nodes");
  const request = cpuMpiReservation.mock.calls[0][0];
  expect(request).toMatchObject({ operation: "reserve_cpu_mpi",
    spec: { mode: "pcss_runner", project_id: null, allocation: { nodes: 3 } } });
  cpuMpiReservation.mockRejectedValueOnce(new Error("Lost release response"));
  await click("Release #17");
  expect(cpuMpiReservation.mock.calls[1][0]).toEqual({
    operation: "release_cpu_mpi", request_id: request.request_id, task_id: 17,
    expected_attempt_id: "abc", expected_slurm_job_id: "1234",
  });
  const release = () => Array.from(element.querySelectorAll("button")).find(b => b.textContent === "Release #17")!;
  expect(release().disabled).toBe(true);
  await click("Release #17");
  expect(cpuMpiReservation).toHaveBeenCalledTimes(2);
  await click("Check status");
  expect(release().disabled).toBe(false);
});

it("recovers an uncertain request by ID without reserving again, even while draining", async () => {
  const requestId = "9ed25cb0-eda3-45a1-88c9-eab60fa246b7";
  vi.useFakeTimers();
  sessionStorage.setItem("fullmag.cpu-mpi.41", requestId);
  const planCpuMpi = vi.fn();
  const cpuMpiReservation = vi.fn().mockRejectedValueOnce(new Error("offline")).mockResolvedValue({
    request_id: requestId, spec: { mode: "pool", partition: "standard" }, duration_minutes: 20,
    reservations: [
      { task_id: 8, status: "submission_unknown", allocated_hosts: [] },
      { task_id: 9, status: "cancellation_requested", allocated_hosts: [] },
    ],
  });
  const queue = { planCpuMpi, cpuMpiReservation } as unknown as MicroLabQueue;
  const catalog = { operation: "catalog" as const, enabled: true, cpu_mpi_max_nodes: 0,
    projects: [], workers: [] };
  await act(async () => root.render(<CpuMpiDraft queue={queue} user={41} catalog={catalog} />));
  const find = (label: string) => Array.from(element.querySelectorAll("button")).find(b => b.textContent === label);
  expect(element.textContent).toContain(requestId);
  expect(find("New request")?.disabled).toBe(true);
  expect(cpuMpiReservation).not.toHaveBeenCalled();
  await act(async () => { await vi.advanceTimersByTimeAsync(1); });
  expect(element.querySelector("[role=alert]")).toBeTruthy();
  await act(async () => find("New request")!.click());
  expect(sessionStorage.getItem("fullmag.cpu-mpi.41")).toBe(requestId);
  expect(find("New request")?.disabled).toBe(true);
  await act(async () => find("Check status")!.click());
  await act(async () => { await vi.advanceTimersByTimeAsync(30000); });
  expect(cpuMpiReservation.mock.calls.map(([command]) => command)).toEqual(
    Array(3).fill({ operation: "status_cpu_mpi", request_id: requestId }),
  );
  expect(find("Release #8")?.disabled).toBe(true);
  expect(find("Release #9")?.disabled).toBe(true);
  await act(async () => find("New request")!.click());
  expect(find("Reserve 2 nodes")?.disabled).toBe(true);
  await act(async () => { await vi.advanceTimersByTimeAsync(90000); });
  expect(cpuMpiReservation).toHaveBeenCalledTimes(3);
  await act(async () => find(requestId)!.click());
  expect(cpuMpiReservation.mock.calls[3][0]).toEqual({ operation: "status_cpu_mpi", request_id: requestId });
  expect(planCpuMpi).not.toHaveBeenCalled();
});

it("retains a failed submission until a status check confirms the ID is missing", async () => {
  const absent = new ControlRoomApiError("Missing request", 404, null, "microlab_mpi_reservation_not_found");
  const cpuMpiReservation = vi.fn()
    .mockRejectedValueOnce(absent)
    .mockRejectedValueOnce(new ControlRoomApiError("Unknown route", 404, null, "microlab_queue_error"))
    .mockRejectedValueOnce(absent);
  const planCpuMpi = vi.fn().mockResolvedValue({
    budget: { solver_cpus: 16, allocated_cpus: 20, concurrent_nodes: 2, ranks: 4 },
  });
  const queue = { cpuMpiReservation, planCpuMpi } as unknown as MicroLabQueue;
  const catalog = { operation: "catalog" as const, enabled: true, cpu_mpi_max_nodes: 2,
    projects: [], workers: [] };
  const button = (label: string) => Array.from(element.querySelectorAll("button")).find(b => b.textContent === label)!;
  await act(async () => root.render(<CpuMpiDraft queue={queue} user={41} catalog={catalog} />));
  await act(async () => button("Reserve 2 nodes").click());
  const id = sessionStorage.getItem("fullmag.cpu-mpi.41");
  expect(id).toBeTruthy();
  expect(button("New request").disabled).toBe(true);
  await act(async () => button("Check status").click());
  expect(button("New request").disabled).toBe(true);
  expect(sessionStorage.getItem("fullmag.cpu-mpi.41")).toBe(id);
  await act(async () => button("Check status").click());
  expect(button("New request").disabled).toBe(false);
  expect(element.querySelector("[role=alert]")?.textContent).toContain("not found");
  expect(cpuMpiReservation.mock.calls.map(([command]) => [command.operation, command.request_id])).toEqual([
    ["reserve_cpu_mpi", id], ["status_cpu_mpi", id], ["status_cpu_mpi", id],
  ]);
  await act(async () => button("New request").click());
  expect(button("Reserve 2 nodes").disabled).toBe(false);
  expect(cpuMpiReservation).toHaveBeenCalledTimes(3);
});

it("finds another active request from the owner's catalog after closing the tab", async () => {
  const requestId = "9ed25cb0-eda3-45a1-88c9-eab60fa246b7";
  const cpuMpiReservation = vi.fn(async () => ({
    request_id: requestId, spec: { mode: "headless", partition: "standard" }, duration_minutes: 20,
    reservations: [{ task_id: 18, status: "RUNNING", allocated_hosts: [] }],
  }));
  const queue = { cpuMpiReservation } as unknown as MicroLabQueue;
  const catalog = { operation: "catalog" as const, enabled: true, cpu_mpi_max_nodes: 0,
    projects: [], workers: [], cpu_mpi_open_requests: [requestId] };
  await act(async () => root.render(<CpuMpiDraft queue={queue} user={41} catalog={catalog} />));
  const open = Array.from(element.querySelectorAll("button")).find(b => b.textContent === requestId);
  await act(async () => open!.click());
  expect(cpuMpiReservation).toHaveBeenCalledWith({ operation: "status_cpu_mpi", request_id: requestId });
  expect(element.textContent).toContain("Release #18");
});

it("only offers CPU Solve for an authorized, confirmed running allocation", async () => {
  const requestId = "9ed25cb0-eda3-45a1-88c9-eab60fa246b7";
  const rows = [
    { task_id: 1, attempt_id: "a", slurm_job_id: "123", status: "RUNNING", control_host: "n1", allocated_hosts: ["n1", "n2"] },
    { task_id: 2, attempt_id: "b", slurm_job_id: "124", status: "RUNNING", control_host: "n1", allocated_hosts: [] },
    { task_id: 3, attempt_id: "c", slurm_job_id: "125", status: "COMPLETED", control_host: "n1", allocated_hosts: ["n1", "n2"] },
    { task_id: 4, attempt_id: "d", slurm_job_id: null, status: "RUNNING", control_host: "n1", allocated_hosts: ["n1", "n2"] },
  ];
  const cpuMpiReservation = vi.fn().mockResolvedValue({
    request_id: requestId, spec: { mode: "pool", partition: "standard", allocation: { nodes: 2, ranks_per_node: 2 } }, duration_minutes: 20, reservations: rows,
  });
  const cpuMpiSolve = vi.fn();
  const queue = { cpuMpiReservation, cpuMpiSolve } as unknown as MicroLabQueue;
  const catalog = { operation: "catalog" as const, enabled: true, cpu_mpi_max_nodes: 0,
    projects: [], workers: [], cpu_mpi_open_requests: [requestId], cpu_mpi_box_solve_enabled: false };
  const button = (label: string) => Array.from(document.body.querySelectorAll("button")).find(b => b.textContent === label);
  await act(async () => root.render(<CpuMpiDraft queue={queue} user={41} catalog={catalog} />));
  await act(async () => button(requestId)!.click());
  expect(button("Solve CPU #1")).toBeUndefined();
  expect(button("Release #1")).toBeDefined();
  await act(async () => root.render(<CpuMpiDraft queue={queue} user={41}
    catalog={{ ...catalog, cpu_mpi_box_solve_enabled: true }} />));
  expect(button("Solve CPU #1")).toBeDefined();
  expect(button("Solve CPU #2")).toBeUndefined();
  expect(button("Solve CPU #3")).toBeUndefined();
  expect(button("Solve CPU #4")).toBeUndefined();
  expect(cpuMpiSolve).not.toHaveBeenCalled();
});

it("previews a bounded SDK export, preserves an uncertain solve and checks it after reopening", async () => {
  const requestId = "9ed25cb0-eda3-45a1-88c9-eab60fa246b7";
  const model = { schema: "fullmag.cpu_mpi.box.v1", engine: "fdm", cells: [8, 8, 8],
    spacing_m: [1e-8, 1e-8, 1e-8], steps: 10, dt_s: 1e-15, ms_a_m: 8e5,
    aex_j_m: 1e-11, alpha: 0.1, gamma0_m_a_s: 2.2e5, m0: [1, 0, 0],
    field_a_m: [0, 0, 1e4], demag: false };
  const row = { task_id: 1, attempt_id: "attempt", slurm_job_id: "123", status: "RUNNING",
    control_host: "n1", allocated_hosts: ["n1", "n2"] };
  const cpuMpiReservation = vi.fn().mockResolvedValue({ request_id: requestId,
    spec: { mode: "pool", partition: "standard", allocation: { nodes: 2, ranks_per_node: 2 } }, duration_minutes: 20, reservations: [row] });
  const cpuMpiSolve = vi.fn().mockImplementation(async command => {
    if (command.operation === "solve_cpu_mpi") {
      const keys = Array.from({ length: sessionStorage.length }, (_, i) => sessionStorage.key(i));
      expect(keys.some(key => key?.includes(command.solve_id))).toBe(true);
      throw new Error("offline");
    }
    return { ...command, engine: "fdm", state: "succeeded", nodes: 2, ranks: 4,
      summary: { steps: 10, time_s: 1e-14, solve_seconds: 2, peak_rss_kib: 1234,
        energy_j: 0, mean_m: [1, 0, 0], max_unit_error: 0 } };
  });
  const queue = { cpuMpiReservation, cpuMpiSolve } as unknown as MicroLabQueue;
  const catalog = { operation: "catalog" as const, enabled: true, cpu_mpi_max_nodes: 0,
    projects: [], workers: [], cpu_mpi_open_requests: [requestId], cpu_mpi_box_solve_enabled: true };
  const button = (label: string) => Array.from(document.body.querySelectorAll("button")).find(b => b.textContent === label);
  const click = async (label: string) => { expect(button(label)).toBeDefined(); await act(async () => button(label)!.click()); };
  await act(async () => root.render(<CpuMpiDraft queue={queue} user={41} catalog={catalog} />));
  await click(requestId);
  await click("Solve CPU #1");
  const fileInput = () => document.body.querySelector<HTMLInputElement>('input[type="file"]')!;
  const select = async (file: File) => {
    Object.defineProperty(fileInput(), "files", { configurable: true, value: [file] });
    await act(async () => fileInput().dispatchEvent(new Event("change", { bubbles: true })));
  };
  const tooLarge = { size: 4097, text: vi.fn() } as unknown as File;
  await select(tooLarge);
  expect(tooLarge.text).not.toHaveBeenCalled();
  expect(document.body.textContent).toContain("at most 4096 bytes");
  for (const [engine, cells] of [["fdm", [3, 1, 2]], ["fem", [1, 1, 3]]] as const) {
    await select({ size: 500, text: async () => JSON.stringify({ ...model, engine, cells }) } as File);
    expect(document.body.textContent).toContain("cannot be partitioned across 4 MPI ranks");
    expect(button("Confirm Solve CPU")!.disabled).toBe(true);
    expect(cpuMpiSolve).not.toHaveBeenCalled();
  }
  const file = { size: 500, text: vi.fn().mockResolvedValue(JSON.stringify(model)) } as unknown as File;
  await select(file);
  expect(document.body.textContent).toContain("FDM · 8 × 8 × 8 cells · 10 steps");
  expect(cpuMpiSolve).not.toHaveBeenCalled();
  await click("Confirm Solve CPU");
  const first = cpuMpiSolve.mock.calls[0][0];
  expect(first).toMatchObject({ operation: "solve_cpu_mpi", request_id: requestId,
    task_id: 1, expected_attempt_id: "attempt", expected_slurm_job_id: "123", model });
  expect(document.body.textContent).toContain("confirmation unavailable");
  await click("Close");
  expect(button("Release #1")!.disabled).toBe(true);
  await click("Release #1");
  expect(cpuMpiReservation).toHaveBeenCalledTimes(1);
  await click("Solve CPU #1");
  expect(cpuMpiSolve).toHaveBeenCalledTimes(1);
  expect(document.body.textContent).toContain(first.solve_id);
  await click("Check solve");
  expect(cpuMpiSolve.mock.calls[1][0]).toEqual({ operation: "status_cpu_mpi_solve", request_id: requestId,
    task_id: 1, expected_attempt_id: "attempt", expected_slurm_job_id: "123", solve_id: first.solve_id });
  expect(document.body.textContent).toContain("1.21 MiB");
  expect(document.body.textContent).toContain("FDM · 2 nodes · 4 MPI ranks");
  expect(button("Confirm Solve CPU")!.disabled).toBe(true);
  await select(file);
  await click("Confirm Solve CPU");
  expect(cpuMpiSolve.mock.calls[2][0].solve_id).not.toBe(first.solve_id);
});

it("keeps a solve available for manual status checks after the allocation expires", async () => {
  const requestId = "9ed25cb0-eda3-45a1-88c9-eab60fa246b7";
  const solveId = "85ca2756-264b-4c8f-a775-7dfb4a3ab2c8";
  const record = { request_id: requestId, task_id: 1, expected_attempt_id: "attempt",
    expected_slurm_job_id: "123", solve_id: solveId, created_at: 1 };
  sessionStorage.setItem(`fullmag.cpu-mpi-solve.v1.41.${requestId}.1.attempt.123.${solveId}`, JSON.stringify(record));
  const cpuMpiSolve = vi.fn().mockResolvedValue({ ...record, operation: "status_cpu_mpi_solve",
    engine: "fem", state: "failed", nodes: 2, ranks: 4, summary: null });
  const queue = { cpuMpiSolve } as unknown as MicroLabQueue;
  const catalog = { operation: "catalog" as const, enabled: true, cpu_mpi_max_nodes: 0,
    projects: [], workers: [], cpu_mpi_box_solve_enabled: false };
  await act(async () => root.render(<CpuMpiDraft queue={queue} user={41} catalog={catalog} />));
  const button = (label: string) => Array.from(document.body.querySelectorAll("button")).find(b => b.textContent === label)!;
  await act(async () => button(`Open solve ${solveId}`).click());
  expect(cpuMpiSolve).not.toHaveBeenCalled();
  await act(async () => button("Check solve").click());
  expect(cpuMpiSolve).toHaveBeenCalledWith({ operation: "status_cpu_mpi_solve", request_id: requestId,
    task_id: 1, expected_attempt_id: "attempt", expected_slurm_job_id: "123", solve_id: solveId });
  expect(document.body.textContent).toContain("failed");
  expect(button("Confirm Solve CPU")).toBeUndefined();
});

it("explicitly retries the same model and ID only after an unsuccessful status check", async () => {
  const requestId = "9ed25cb0-eda3-45a1-88c9-eab60fa246b7";
  const model = { schema: "fullmag.cpu_mpi.box.v1", engine: "fem", cells: [4, 4, 4],
    spacing_m: [1e-8, 1e-8, 1e-8], steps: 10, dt_s: 1e-15, ms_a_m: 8e5,
    aex_j_m: 1e-11, alpha: 0.1, gamma0_m_a_s: 2.2e5, m0: [1, 0, 0],
    field_a_m: [0, 0, 1e4], demag: false };
  const row = { task_id: 1, attempt_id: "attempt", slurm_job_id: "123", status: "RUNNING",
    control_host: "n1", allocated_hosts: ["n1", "n2"] };
  const cpuMpiReservation = vi.fn().mockResolvedValue({ request_id: requestId,
    spec: { mode: "pool", partition: "standard", allocation: { nodes: 2, ranks_per_node: 2 } }, duration_minutes: 20, reservations: [row] });
  const cpuMpiSolve = vi.fn()
    .mockRejectedValueOnce(new Error("Admission unavailable"))
    .mockRejectedValueOnce(new Error("Placement unavailable"))
    .mockImplementationOnce(async command => ({ ...command, engine: "fem",
      state: "running", nodes: 2, ranks: 4, summary: null }));
  const queue = { cpuMpiReservation, cpuMpiSolve } as unknown as MicroLabQueue;
  const catalog = { operation: "catalog" as const, enabled: true, cpu_mpi_max_nodes: 0,
    projects: [], workers: [], cpu_mpi_open_requests: [requestId], cpu_mpi_box_solve_enabled: true };
  const button = (label: string) => Array.from(document.body.querySelectorAll("button")).find(b => b.textContent === label);
  const click = async (label: string) => { expect(button(label)).toBeDefined(); await act(async () => button(label)!.click()); };
  await act(async () => root.render(<CpuMpiDraft queue={queue} user={41} catalog={catalog} />));
  await click(requestId);
  await click("Solve CPU #1");
  const input = document.body.querySelector<HTMLInputElement>('input[type="file"]')!;
  const file = { size: 500, text: vi.fn().mockResolvedValue(JSON.stringify(model)) } as unknown as File;
  Object.defineProperty(input, "files", { configurable: true, value: [file] });
  await act(async () => input.dispatchEvent(new Event("change", { bubbles: true })));
  await click("Confirm Solve CPU");
  const first = cpuMpiSolve.mock.calls[0][0];
  expect(button("Retry same solve")).toBeUndefined();
  await click("Check solve");
  expect(cpuMpiSolve).toHaveBeenCalledTimes(2);
  expect(button("Retry same solve")).toBeDefined();
  await act(async () => root.render(<CpuMpiDraft queue={queue} user={41}
    catalog={{ ...catalog, cpu_mpi_box_solve_enabled: false }} />));
  expect(button("Retry same solve")).toBeUndefined();
  await act(async () => root.render(<CpuMpiDraft queue={queue} user={41} catalog={catalog} />));
  await click("Retry same solve");
  expect(cpuMpiSolve.mock.calls[1][0]).toEqual({ operation: "status_cpu_mpi_solve",
    request_id: requestId, task_id: 1, expected_attempt_id: "attempt", expected_slurm_job_id: "123",
    solve_id: first.solve_id });
  expect(cpuMpiSolve.mock.calls[2][0]).toEqual(first);
  expect(first.model).toEqual(model);
  expect(document.body.textContent).toContain("running");
  expect(button("Retry same solve")).toBeUndefined();
  await click("Close");
  expect(button("Release #1")!.disabled).toBe(true);
  await click("Solve CPU #1");
  const summary = { steps: 10, time_s: 1e-14, solve_seconds: 2, peak_rss_kib: 1234,
    energy_j: 0, mean_m: [1, 0, 0], max_unit_error: 0 };
  const success = { ...cpuMpiSolve.mock.calls[1][0], engine: "fem", nodes: 2, ranks: 4, state: "succeeded", summary };
  for (const mismatch of [{ engine: "fdm" }, { nodes: 3, ranks: 6 }, { ranks: 2 },
    { summary: { ...summary, steps: 11 } }, { summary: { ...summary, time_s: 1e-12 } }]) {
    cpuMpiSolve.mockResolvedValueOnce({ ...success, ...mismatch });
    await click("Check solve");
    expect(document.body.textContent).toContain("Solve status unavailable");
    expect(document.body.textContent).not.toContain("succeeded");
    expect(button("Release #1")!.disabled).toBe(true);
  }
  cpuMpiSolve.mockResolvedValueOnce(success);
  await click("Check solve");
  expect(document.body.textContent).toContain("succeeded");
  await click("Close");
  expect(button("Release #1")!.disabled).toBe(false);
});

it("does not offer retry after an authorization failure or in solve history", async () => {
  const requestId = "9ed25cb0-eda3-45a1-88c9-eab60fa246b7";
  const solveId = "85ca2756-264b-4c8f-a775-7dfb4a3ab2c8";
  const model = { schema: "fullmag.cpu_mpi.box.v1", engine: "fdm", cells: [4, 4, 4],
    spacing_m: [1e-8, 1e-8, 1e-8], steps: 10, dt_s: 1e-15, ms_a_m: 8e5,
    aex_j_m: 1e-11, alpha: 0.1, gamma0_m_a_s: 2.2e5, m0: [1, 0, 0],
    field_a_m: [0, 0, 1e4], demag: false };
  const record = { request_id: requestId, task_id: 1, expected_attempt_id: "attempt",
    expected_slurm_job_id: "123", solve_id: solveId, created_at: 1, model };
  sessionStorage.setItem(`fullmag.cpu-mpi-solve.v1.41.${requestId}.1.attempt.123.${solveId}`, JSON.stringify(record));
  const row = { task_id: 1, attempt_id: "attempt", slurm_job_id: "123", status: "RUNNING",
    control_host: "n1", allocated_hosts: ["n1", "n2"] };
  const cpuMpiReservation = vi.fn().mockResolvedValue({ request_id: requestId,
    spec: { mode: "pool", partition: "standard", allocation: { nodes: 2, ranks_per_node: 2 } }, duration_minutes: 20, reservations: [row] });
  const cpuMpiSolve = vi.fn().mockRejectedValueOnce(new ControlRoomApiError("Denied", 403))
    .mockRejectedValueOnce(new Error("Unavailable"));
  const queue = { cpuMpiReservation, cpuMpiSolve } as unknown as MicroLabQueue;
  const catalog = { operation: "catalog" as const, enabled: true, cpu_mpi_max_nodes: 0,
    projects: [], workers: [], cpu_mpi_open_requests: [requestId], cpu_mpi_box_solve_enabled: true };
  const button = (label: string) => Array.from(document.body.querySelectorAll("button")).find(b => b.textContent === label);
  const click = async (label: string) => { expect(button(label)).toBeDefined(); await act(async () => button(label)!.click()); };
  await act(async () => root.render(<CpuMpiDraft queue={queue} user={41} catalog={catalog} />));
  await click(requestId);
  await click("Solve CPU #1");
  await click("Check solve");
  expect(button("Retry same solve")).toBeUndefined();
  await click("Close");
  await click(`Open solve ${solveId}`);
  await click("Check solve");
  expect(button("Retry same solve")).toBeUndefined();
  expect(cpuMpiSolve).toHaveBeenCalledTimes(2);
});
