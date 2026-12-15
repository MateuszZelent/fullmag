// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { ControlRoomApiError, type ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import type { MicroLabWorkspaceResource } from "@/kernel/api/apiTypes";
import { microLabModule } from "@/kernel/remote/microLabModule";

import { MicroLabAccountSettings } from "./MicroLabAccountSettings";
import { MicroLabSection } from "./MicroLabSection";

const identity = () => ({ user_id: 7, username: "test-user", expires_at_ms: Date.now() + 60_000 });
const handle = "test-handle";
const workspace: MicroLabWorkspaceResource = {
  sessions: [{
    id: 1, name: "Magnetic disk", slurm_job_id: "8100", status: "RUNNING", project_id: 4,
    project_name: "Thin films", partition: "proxima", num_cpus: 8, num_gpus: 1, memory_gb: 32, time_limit: "06:00:00",
  }],
  tasks: [
    { id: 2, name: "Sweep", mode: "headless", status: "PENDING", slurm_job_id: null, project_id: 4, progress: null },
    { id: 3, name: "Relaxation", mode: "ui", status: "RUNNING", slurm_job_id: "8200", project_id: null, progress: 0 },
  ],
  tasks_available: true,
};
function client() {
  return {
    resumeTarget: () => null, queue: vi.fn(), chunk: vi.fn(),
    available: () => true, signIn: vi.fn(async () => ({ ...identity(), session_handle: handle })),
    signOut: vi.fn(async () => undefined), check: vi.fn(async () => identity()),
    workspace: vi.fn(async () => workspace),
  } satisfies ControlRoomApi["microLab"];
}

let root: Root;
let host: HTMLDivElement;
let api: ReturnType<typeof client>;
const openSettings = vi.fn();
const show = () => act(async () => root.render(<MicroLabSection client={api} onSettings={openSettings} />));
async function signIn() {
  await act(async () => root.render(<MicroLabAccountSettings client={api} />));
  host.querySelector<HTMLInputElement>('input[type="password"]')!.value = "test-only-cli-credential";
  await act(async () => host.querySelector("form")!.requestSubmit());
}

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  microLabModule.setEnabled(true);
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  api = client();
});
afterEach(async () => {
  await act(async () => root.unmount());
  microLabModule.setEnabled(false);
  host.remove();
  vi.unstubAllGlobals();
});

it("opens Settings for sign-in and issues no request until signed in", async () => {
  await show();
  expect(host.querySelector("input,form")).toBeNull();
  host.querySelector("button")!.click();
  expect(openSettings).toHaveBeenCalledOnce();
  expect(api.workspace).not.toHaveBeenCalled();
  await act(async () => microLabModule.setEnabled(false));
  expect(host.textContent).toBe("");
});

it("splits sessions from headless and UI tasks, preserving a zero progress reading", async () => {
  await signIn();
  await show();
  expect(api.workspace).toHaveBeenCalledExactlyOnceWith(handle);
  expect(host.textContent).toContain("test-user");
  const sessions = host.querySelector('[aria-labelledby="fm-microlab-sessions"]')!;
  const tasks = host.querySelector('[aria-labelledby="fm-microlab-tasks"]')!;
  expect(sessions.textContent).toContain("Magnetic disk");
  expect(sessions.textContent).toContain("Thin films");
  expect(sessions.textContent).toContain("8100");
  expect(sessions.textContent).not.toContain("Relaxation");
  expect(tasks.textContent).toContain("Headless");
  expect(tasks.textContent).toContain("With UI");
  expect(tasks.textContent).toContain("0%");
  expect(tasks.textContent).not.toContain("Magnetic disk");
  expect(host.querySelector("form, input")).toBeNull();
  expect(host.innerHTML).not.toContain(handle);
  expect(host.textContent).not.toMatch(/create|new session|mumax/i);
});

it("distinguishes an unsupported task queue from an empty queue on refresh", async () => {
  await signIn();
  api.workspace.mockResolvedValueOnce({ sessions: [], tasks: [], tasks_available: false });
  await show();
  expect(host.textContent).toContain("No active Fullmag sessions");
  expect(host.textContent).toContain("Fullmag task data is unavailable");
  expect(host.textContent).not.toContain("No active Fullmag tasks");
  api.workspace.mockResolvedValueOnce({ sessions: [], tasks: [], tasks_available: true });
  await act(async () => host.querySelector("button")!.click());
  expect(host.textContent).toContain("No active Fullmag tasks");
});

it("does not resurrect a session from a previous login after disabling the module", async () => {
  await signIn();
  const late = Promise.withResolvers<MicroLabWorkspaceResource>();
  api.workspace.mockReturnValueOnce(late.promise);
  await show();
  expect(host.querySelector("button")!.disabled).toBe(true);
  await act(async () => microLabModule.setEnabled(false));
  expect(api.signOut).toHaveBeenCalledWith(handle);
  await act(async () => microLabModule.setEnabled(true));
  await act(async () => late.resolve(workspace));
  expect(host.textContent).not.toContain("Magnetic disk");
  expect(host.textContent).not.toContain("test-user");
  expect(host.textContent).toContain("Settings");
});

it("reports an unavailable workspace separately from account sign-in", async () => {
  await signIn();
  api.workspace.mockRejectedValueOnce(new ControlRoomApiError("missing", 404));
  await show();
  expect(host.querySelector('[role="alert"]')?.textContent).toContain("sessions and tasks");
  expect(host.textContent).toContain("test-user");
  expect(host.textContent).not.toContain("sign-in");
});

it("refreshes on return to a visible tab and stops reading when the view is closed", async () => {
  await signIn();
  await show();
  const visibility = vi.spyOn(document, "visibilityState", "get");
  const change = () => act(async () => { document.dispatchEvent(new Event("visibilitychange")); });
  try {
    visibility.mockReturnValue("hidden");
    await change();
    expect(api.workspace).toHaveBeenCalledTimes(1);
    visibility.mockReturnValue("visible");
    await change();
    expect(api.workspace).toHaveBeenCalledTimes(2);
    await act(async () => root.render(null));
    await change();
    expect(api.workspace).toHaveBeenCalledTimes(2);
  } finally {
    visibility.mockRestore();
  }
});

it("retries a transient failure and removes account and rows on expiry", async () => {
  await signIn();
  api.workspace.mockRejectedValueOnce(new ControlRoomApiError(handle, 503));
  await show();
  expect(host.querySelector('[role="alert"]')).not.toBeNull();
  expect(host.innerHTML).not.toContain(handle);
  expect(host.textContent).not.toContain("No active");
  await act(async () => host.querySelector("button")!.click());
  expect(host.textContent).toContain("Magnetic disk");
  api.workspace.mockRejectedValueOnce(new ControlRoomApiError(handle, 401, null, "microlab_session_expired"));
  await act(async () => host.querySelector("button")!.click());
  expect(host.textContent).not.toContain("Magnetic disk");
  expect(host.textContent).not.toContain("test-user");
  expect(host.textContent).toContain("expired");
  expect(host.textContent).toContain("Settings");
});

it("offers both ways to queue work only after a supported catalog reply", async () => {
  await signIn();
  api.queue.mockResolvedValue({
    operation: "catalog", enabled: true, workers: [], projects: [{ id: 8, name: "Thin films" }],
  });
  await show();
  expect(host.textContent).toContain("Queue Remote session");
  expect(host.querySelector<HTMLAnchorElement>("a[target=_blank]")?.href).toBe(
    "https://amucontainers.orion.zfns.eu.org/dashboard/jobs/create?template=fullmag.template&project=8",
  );
  expect(host.textContent).toContain("PCSS only");
  const headless = Array.from(host.querySelectorAll("button")).find(b => b.textContent?.includes("Headless tasks"));
  await act(async () => headless!.click());
  expect(host.querySelector("textarea")).not.toBeNull();
  expect(host.textContent).toContain("workspace/scratch/fullmag_scratch");
  expect(host.textContent).not.toContain("PCSS only");
});

it("keeps Proxima CPU in the WebUI link and the Remote submission", async () => {
  await signIn();
  api.queue.mockResolvedValue({
    operation: "catalog", enabled: true, workers: [], partitions: ["proxima-cpu", "standard"],
    projects: [{ id: 8, name: "Thin films" }],
  });
  await show();
  expect(host.querySelector<HTMLAnchorElement>("a[target=_blank]")?.href).toContain("partition=proxima-cpu");
  expect(host.textContent).not.toContain("H100");
  expect(host.querySelector('[aria-label="PCSS partition"]')).not.toBeNull();
  api.queue.mockResolvedValueOnce({ operation: "enqueue", ids: [17] });
  await act(async () => { host.querySelector("form.fm-queue-form")!.dispatchEvent(
    new Event("submit", { bubbles: true, cancelable: true }),
  ); });
  expect(api.queue.mock.calls.flat()).toContainEqual(
    expect.objectContaining({ operation: "enqueue", partition: "proxima-cpu", mode: "remote-controlled" }),
  );
});

it("explains a missing project without submitting an incomplete Remote request", async () => {
  await signIn();
  api.queue.mockResolvedValue({
    operation: "catalog", enabled: true, workers: [], partitions: ["standard"],
    projects: [{ id: 8, name: "Thin films" }, { id: 9, name: "Coils" }],
  });
  await show();
  const button = host.querySelector<HTMLButtonElement>('.fm-queue-form button[type="submit"]')!;
  expect(button.disabled).toBe(false);
  await act(async () => button.click());
  expect(host.querySelector('[role="alert"]')?.textContent).toContain("Choose a project");
  expect(api.queue.mock.calls.map((call) => call[1].operation)).toEqual(["catalog"]);
});
