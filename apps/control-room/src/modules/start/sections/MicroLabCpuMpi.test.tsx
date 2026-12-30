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
  await click("3 nodes");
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
  await click("Release #17");
  expect(cpuMpiReservation.mock.calls[1][0]).toEqual({
    operation: "release_cpu_mpi", request_id: request.request_id, task_id: 17,
    expected_attempt_id: "abc", expected_slurm_job_id: "1234",
  });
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
  const absent = new ControlRoomApiError("Missing request", 404, null, "microlab_queue_error");
  const cpuMpiReservation = vi.fn()
    .mockRejectedValueOnce(absent)
    .mockRejectedValueOnce(new ControlRoomApiError("Unknown route", 404))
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
