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
    release: "5024469635cc-23e0d22e34717700d49f",
    sif_sha256: "cd8cda6cdcec029d071a920cfb0a3dc2dc2f82b436e251a7308f20ce9208c168",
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
    expect(host.querySelector("form")).toBeNull();
    const open = host.querySelector<HTMLButtonElement>('[aria-label="Reserve a runner"]')!;
    await act(async () => open.click());
    const form = document.querySelector<HTMLFormElement>('[role="dialog"] form.fm-runner-form')!;
    expect(runners.checkReadiness).toHaveBeenCalledExactlyOnceWith(17, "proxima", expect.any(AbortSignal));
    expect(runners.reserve).not.toHaveBeenCalled();
    const reserve = form.querySelector<HTMLButtonElement>("button[type=submit]")!;
    const cpuInput = form.querySelector<HTMLInputElement>('[name="num-cpus"]')!;
    const ramInput = form.querySelector<HTMLInputElement>('[name="memory-gb"]')!;
    expect(cpuInput).toMatchObject({ value: "10", min: "10" });
    expect(ramInput).toMatchObject({ value: "24", min: "24" });
    const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    async function edit(field: HTMLInputElement, text: string) {
      await act(async () => {
        setValue.call(field, text);
        field.dispatchEvent(new Event("input", { bubbles: true }));
      });
    }

    await edit(cpuInput, "9");
    expect(reserve.disabled).toBe(true);
    await edit(cpuInput, "10");
    await edit(ramInput, "23");
    expect(reserve.disabled).toBe(true);
    await edit(ramInput, "24");

    expect(form.textContent).toContain("Available solvers");
    expect(form.textContent).toContain("MicroLab will launch this verified image.");
    expect(form.textContent).toContain(readiness.release);
    expect(form.textContent).toContain(readiness.sif_sha256);
    expect(form.textContent).toContain("5024469635cc");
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
    expect(runners.reserve).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
      idle_seconds: 0,
      expected_release: readiness.release,
      expected_sif_sha256: readiness.sif_sha256,
    }));
    const close = document.querySelector<HTMLButtonElement>('[role="dialog"] [aria-label="Close reservation"]')!;
    await act(async () => close.click());
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    await act(async () => open.click());
    const secondForm = document.querySelector<HTMLFormElement>('[role="dialog"] form.fm-runner-form')!;
    expect(secondForm.querySelector<HTMLInputElement>('[name="idle-seconds"]')?.value).toBe("0");
    expect(secondForm.querySelector<HTMLButtonElement>('button[type="submit"]')?.disabled).toBe(false);
    expect(runners.checkReadiness).toHaveBeenCalledTimes(2);
    expect(runners.reserve).toHaveBeenCalledTimes(1);
  } finally {
    await act(async () => root.unmount());
    host.remove();
    window.localStorage.removeItem("fullmag.microlab.runner.v1.21");
    vi.unstubAllGlobals();
  }
});

it("blocks a ready reservation when MicroLab omits either image pin", async () => {
  const readiness = {
    protocol: 2 as const, project_id: 17, partition: "standard" as const,
    can_reserve: true, existing_runner_id: null, reasons: [], lanes: ["fdm:double"],
    release: "5024469635cc-23e0d22e34717700d49f",
    sif_sha256: null,
  };
  const runners = {
    items: [], hasOlderRunners: false, details: {}, logs: {}, pendingReservation: null, readiness,
    loading: false, submitting: false, updatedAtMs: null, error: null,
    loadOlderRunners: vi.fn(), refresh: vi.fn(), loadDetail: vi.fn(), loadLog: vi.fn(),
    checkReadiness: vi.fn(async () => readiness), reserve: vi.fn(async () => null),
    retryPendingReservation: vi.fn(), control: vi.fn(),
  } satisfies UseMicroLabRunnersResult;
  const catalog = {
    operation: "catalog" as const, enabled: true, workers: [], partitions: ["standard" as const],
    projects: [{ id: 17, name: "Thin films" }],
  };
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  try {
    await act(async () => root.render(<MicroLabRunnerPanel accountId={21} catalog={catalog} runners={runners} />));
    await act(async () => host.querySelector<HTMLButtonElement>('[aria-label="Reserve a runner"]')!.click());
    const form = document.querySelector<HTMLFormElement>('[role="dialog"] form.fm-runner-form')!;
    const reserve = form.querySelector<HTMLButtonElement>('button[type="submit"]')!;
    expect(reserve.disabled).toBe(true);
    expect(form.textContent).toContain("did not confirm the active Shared Engine release");
    await act(async () => form.requestSubmit());
    expect(runners.reserve).not.toHaveBeenCalled();
  } finally {
    await act(async () => root.unmount());
    host.remove();
    window.localStorage.removeItem("fullmag.microlab.runner.v1.21");
    vi.unstubAllGlobals();
  }
});


it("checks a personal runner automatically when the account has no projects", async () => {
  const catalog = { operation: "catalog" as const, enabled: true, workers: [],
    partitions: ["standard" as const], projects: [] };
  const readiness = { protocol: 2 as const, project_id: null, partition: "standard" as const,
    can_reserve: true, existing_runner_id: null, reasons: [], lanes: ["fdm:double"],
    release: "5024469635cc-23e0d22e34717700d49f",
    sif_sha256: "cd8cda6cdcec029d071a920cfb0a3dc2dc2f82b436e251a7308f20ce9208c168" };
  const runners = { items: [], hasOlderRunners: false, details: {}, logs: {}, pendingReservation: null,
    loading: false, submitting: false, updatedAtMs: null, error: null, readiness,
    loadOlderRunners: vi.fn(), refresh: vi.fn(), loadDetail: vi.fn(), loadLog: vi.fn(),
    checkReadiness: vi.fn(async () => readiness), reserve: vi.fn(async () => null),
    retryPendingReservation: vi.fn(), control: vi.fn() } satisfies UseMicroLabRunnersResult;
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  try {
    await act(async () => root.render(<MicroLabRunnerPanel accountId={22} catalog={catalog} runners={runners} />));
    await act(async () => host.querySelector<HTMLButtonElement>('[aria-label="Reserve a runner"]')!.click());
    const form = document.querySelector<HTMLFormElement>('[role="dialog"] form.fm-runner-form')!;
    expect(form.textContent).toContain("No MicroLab project");
    expect(runners.checkReadiness).toHaveBeenCalledExactlyOnceWith(null, "standard", expect.any(AbortSignal));
    expect(runners.reserve).not.toHaveBeenCalled();
    await act(async () => form.querySelector<HTMLButtonElement>("button[type=submit]")!.click());
    expect(runners.reserve).toHaveBeenCalledWith(expect.objectContaining({ project_id: null,
      expected_release: readiness.release, expected_sif_sha256: readiness.sif_sha256 }));
  } finally {
    await act(async () => root.unmount());
    host.remove();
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
    checkReadiness: vi.fn((_project: number | null, partition: Readiness["partition"], signal?: AbortSignal) =>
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
    release: allowed ? "5024469635cc-23e0d22e34717700d49f" : null,
    sif_sha256: allowed ? "cd8cda6cdcec029d071a920cfb0a3dc2dc2f82b436e251a7308f20ce9208c168" : null,
  });
  const render = (readiness: Readiness | null) => root.render(
    <MicroLabRunnerPanel accountId={22} catalog={catalog} runners={{ ...runners, readiness }} />,
  );
  try {
    await act(async () => render(null));
    expect(requests).toHaveLength(0);
    await act(async () => host.querySelector<HTMLButtonElement>('[aria-label="Reserve a runner"]')!.click());
    const dialog = document.querySelector<HTMLElement>('[role="dialog"]')!;
    const reserve = dialog.querySelector<HTMLButtonElement>("button[type=submit]")!;
    expect(requests.map(r => r.partition)).toEqual(["standard"]);
    expect(reserve.disabled).toBe(true);
    const gpu = Array.from(dialog.querySelectorAll<HTMLButtonElement>('[role="radio"]'))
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
    expect(dialog.textContent).toContain("Retrying automatically");
    await act(async () => vi.advanceTimersByTimeAsync(15_000));
    expect(requests.map(r => r.partition)).toEqual(["standard", "proxima", "proxima"]);
    const ready = result("proxima", true);
    await act(async () => {
      render(ready);
      requests[2]!.resolve(ready);
    });
    expect(reserve.disabled).toBe(false);
    expect(dialog.textContent).toContain("Ready to reserve");
    expect(runners.reserve).not.toHaveBeenCalled();
    const close = dialog.querySelector<HTMLButtonElement>('[aria-label="Close reservation"]')!;
    await act(async () => close.click());
    expect(requests[2]!.signal.aborted).toBe(true);
    await act(async () => vi.advanceTimersByTimeAsync(120_000));
    expect(requests).toHaveLength(3);
  } finally {
    await act(async () => root.unmount());
    expect(requests.at(-1)?.signal.aborted).toBe(true);
    vi.useRealTimers();
    host.remove();
    window.localStorage.removeItem("fullmag.microlab.runner.v1.22");
    vi.unstubAllGlobals();
  }
});
