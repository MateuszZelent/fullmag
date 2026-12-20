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
    expect(host.querySelector("form")).toBeNull();
    const open = host.querySelector<HTMLButtonElement>('[aria-label="Reserve a runner"]')!;
    await act(async () => open.click());
    const form = document.querySelector<HTMLFormElement>('[role="dialog"] form.fm-runner-form')!;
    const check = form.querySelector<HTMLButtonElement>(".fm-runner-form__actions button[type=button]")!;
    const reserve = form.querySelector<HTMLButtonElement>("button[type=submit]")!;
    const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    async function edit(field: HTMLInputElement, text: string) {
      await act(async () => {
        setValue.call(field, text);
        field.dispatchEvent(new Event("input", { bubbles: true }));
      });
    }

    await act(async () => check.click());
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
    const close = document.querySelector<HTMLButtonElement>('[role="dialog"] [aria-label="Close reservation"]')!;
    await act(async () => close.click());
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    await act(async () => open.click());
    const secondForm = document.querySelector<HTMLFormElement>('[role="dialog"] form.fm-runner-form')!;
    expect(secondForm.querySelector<HTMLInputElement>('[name="idle-seconds"]')?.value).toBe("0");
    expect(secondForm.querySelector<HTMLButtonElement>('button[type="submit"]')?.disabled).toBe(true);
    expect(runners.reserve).toHaveBeenCalledTimes(1);
  } finally {
    await act(async () => root.unmount());
    host.remove();
    window.localStorage.removeItem("fullmag.microlab.runner.v1.21");
    vi.unstubAllGlobals();
  }
});
