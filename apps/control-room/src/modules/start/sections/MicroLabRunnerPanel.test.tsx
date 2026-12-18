// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";

import type { UseMicroLabRunnersResult } from "@/kernel/resources/useMicroLabRunners";
import { MicroLabRunnerPanel } from "./MicroLabRunnerPanel";
import { readRunnerPreferences } from "./microLabRunnerPreferences";

vi.mock("@/kernel/resources/useSessionCollection", () => ({
  useSessionCollection: () => ({ resource: { data: { sessions: [] } } }),
}));

it("requires an explicit zero to keep an idle runner until the end of its allocation", async () => {
  const catalog = {
    operation: "catalog" as const, enabled: true, workers: [], partitions: ["proxima" as const],
    projects: [{ id: 17, name: "Thin films" }],
  };
  const readiness = {
    protocol: 2 as const, project_id: 17, partition: "proxima" as const,
    can_reserve: true, existing_runner_id: null, reasons: [], lanes: ["fdm:double", "fdm:single", "fem:double", "cpu:fem:double", "cpu:fdm:double"],
  };
  const runners = {
    items: [], hasOlderRunners: false, details: {}, logs: {}, pendingReservation: null, readiness,
    loading: false, submitting: false, updatedAtMs: null, error: null,
    loadOlderRunners: vi.fn(), refresh: vi.fn(), loadDetail: vi.fn(), loadLog: vi.fn(),
    checkReadiness: vi.fn(async () => readiness), reserve: vi.fn(async () => null),
    retryPendingReservation: vi.fn(), control: vi.fn(),
  } satisfies UseMicroLabRunnersResult;
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  try {
    await act(async () => root.render(<MicroLabRunnerPanel accountId={21} catalog={catalog} runners={runners} />));
    const form = host.querySelector("form")!;
    const reserve = form.querySelector<HTMLButtonElement>("button[type=submit]")!;
    const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    async function edit(field: HTMLInputElement, text: string) {
      await act(async () => {
        setValue.call(field, text);
        field.dispatchEvent(new Event("input", { bubbles: true }));
      });
    }

    expect(form.querySelector(".fm-runner-form__actions button[type=button]")).toBeNull();
    expect(runners.checkReadiness).toHaveBeenCalledExactlyOnceWith(17, "proxima", expect.any(AbortSignal));
    expect(form.textContent).toContain("Available solvers");
    const groups = [...form.querySelectorAll(".fm-runner-capabilities__group")];
    expect(groups.map(group => group.querySelector("strong")?.textContent)).toEqual(["CPU", "GPU"]);
    expect(groups.map(group => [...group.querySelectorAll(".fm-runner-capabilities__items > span")]
      .map(item => item.textContent))).toEqual([
      ["FDM · Double", "FEM · Double"],
      ["FDM · Double", "FDM · Single", "FEM · Double"],
    ]);
    expect(form.textContent).toContain("GPU");
    expect(form.textContent).toContain("FDM · Double");
    expect(form.textContent).toContain("Each simulation selects its solver, precision and device");
    expect(form.textContent).not.toContain("fdm:double");
    expect(reserve.disabled).toBe(false);
    for (const name of ["num-cpus", "memory-gb", "idle-seconds"]) {
      const field = form.querySelector<HTMLInputElement>(`[name="${name}"]`)!;
      const previous = field.value;
      await edit(field, "");
      expect(field.value).toBe("");
      expect(reserve.disabled).toBe(true);
      await act(async () => form.requestSubmit());
      expect(runners.reserve).not.toHaveBeenCalled();
      expect(field.getAttribute("aria-invalid")).toBe("true");
      expect(document.getElementById(field.getAttribute("aria-describedby")!)?.textContent).toBeTruthy();
      expect(readRunnerPreferences(21, catalog).idleSeconds).toBe(1800);
      await edit(field, name === "idle-seconds" ? "0" : previous);
    }
    expect(readRunnerPreferences(21, catalog).idleSeconds).toBe(0);
    expect(reserve.disabled).toBe(false);
    await act(async () => reserve.click());
    expect(runners.reserve).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ idle_seconds: 0 }));
    expect(runners.checkReadiness).toHaveBeenCalledTimes(1);
  } finally {
    await act(async () => root.unmount());
    host.remove();
    window.localStorage.removeItem("fullmag.microlab.runner.v1.21");
    vi.unstubAllGlobals();
  }
});


it("rechecks a changed partition, ignores an aborted response and retries unavailable capacity", async () => {
  const catalog = {
    operation: "catalog" as const, enabled: true, workers: [], partitions: ["standard" as const, "proxima" as const],
    projects: [{ id: 17, name: "Thin films" }],
  };
  type Readiness = NonNullable<UseMicroLabRunnersResult["readiness"]>;
  type Probe = { signal: AbortSignal; resolve: (value: Readiness) => void; partition: Readiness["partition"] };
  const requests: Probe[] = [];
  const runners = {
    items: [], hasOlderRunners: false, details: {}, logs: {}, pendingReservation: null, readiness: null,
    loading: false, submitting: false, updatedAtMs: null, error: null,
    loadOlderRunners: vi.fn(), refresh: vi.fn(), loadDetail: vi.fn(), loadLog: vi.fn(),
    checkReadiness: vi.fn((_project: number, partition: Readiness["partition"], signal?: AbortSignal) =>
      new Promise<Readiness>(resolve => requests.push({ signal: signal!, resolve, partition })),
    ),
    reserve: vi.fn(async () => null), retryPendingReservation: vi.fn(), control: vi.fn(),
  } satisfies UseMicroLabRunnersResult;
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.useFakeTimers();
  const result = (partition: Readiness["partition"], allowed: boolean): Readiness => ({
    protocol: 2, project_id: 17, partition, can_reserve: allowed, existing_runner_id: null,
    reasons: allowed ? [] : ["RUNNER_WORKER_OR_STORAGE_UNAVAILABLE"], lanes: allowed ? ["fdm:double"] : [],
  });
  const render = (readiness: Readiness | null) => root.render(
    <MicroLabRunnerPanel accountId={22} catalog={catalog} runners={{ ...runners, readiness }} />,
  );
  try {
    await act(async () => render(null));
    const reserve = host.querySelector<HTMLButtonElement>("button[type=submit]")!;
    expect(requests.map(r => r.partition)).toEqual(["standard"]);
    expect(reserve.disabled).toBe(true);
    const gpu = Array.from(host.querySelectorAll<HTMLButtonElement>('[role="radio"]'))
      .find(button => button.textContent?.includes("H100"))!;
    await act(async () => gpu.click());
    expect(requests.map(r => r.partition)).toEqual(["standard", "proxima"]);
    expect(requests[0]!.signal.aborted).toBe(true);
    await act(async () => requests[0]!.resolve(result("standard", true)));
    expect(reserve.disabled).toBe(true);
    const unavailable = result("proxima", false);
    await act(async () => {
      render(unavailable);
      requests[1]!.resolve(unavailable);
    });
    expect(reserve.disabled).toBe(true);
    expect(host.textContent).toContain("Retrying automatically");
    await act(async () => vi.advanceTimersByTimeAsync(15_000));
    expect(requests.map(r => r.partition)).toEqual(["standard", "proxima", "proxima"]);
    const ready = result("proxima", true);
    await act(async () => {
      render(ready);
      requests[2]!.resolve(ready);
    });
    expect(reserve.disabled).toBe(false);
    expect(host.textContent).toContain("Ready to reserve");
    expect(runners.reserve).not.toHaveBeenCalled();
  } finally {
    await act(async () => root.unmount());
    expect(requests.at(-1)?.signal.aborted).toBe(true);
    vi.useRealTimers();
    host.remove();
    window.localStorage.removeItem("fullmag.microlab.runner.v1.22");
    vi.unstubAllGlobals();
  }
});
