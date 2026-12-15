// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { ControlRoomApiError, type ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import type { MicroLabWorkspaceResource } from "@/kernel/api/apiTypes";
import { microLabModule } from "@/kernel/remote/microLabModule";

import { MicroLabAccountSettings } from "./MicroLabAccountSettings";
import { MicroLabRemoteLauncher } from "./MicroLabQueuePanel";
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
    resumeTarget: () => null, deviceLogin: vi.fn(), queue: vi.fn(), chunk: vi.fn(),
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
const launch = () => act(async () => root.render(<MicroLabRemoteLauncher client={api} onBackground={() => {}} />));
async function tab(title: string) {
  const button = Array.from(host.querySelectorAll<HTMLButtonElement>('[role="tab"]')).find(el => el.textContent?.includes(title))!;
  await act(async () => button.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, button: 0 })));
  expect(button.getAttribute("aria-selected")).toBe("true");
  return host.querySelector<HTMLElement>('[role="tabpanel"]:not([hidden])')!;
}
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
  localStorage.clear();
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
  const sessions = await tab("Remote Sessions");
  expect(sessions.textContent).toContain("Magnetic disk");
  expect(sessions.textContent).toContain("Thin films");
  expect(sessions.textContent).toContain("8100");
  expect(sessions.textContent).not.toContain("Relaxation");
  const tasks = await tab("Remote Tasks");
  expect(tasks.textContent).toContain("Headless");
  expect(tasks.textContent).toContain("With UI");
  expect(tasks.textContent).toContain("0%");
  expect(tasks.textContent).not.toContain("Magnetic disk");
  expect(host.querySelector("form")).toBeNull();
  expect(host.innerHTML).not.toContain(handle);
  expect(host.textContent).not.toMatch(/create|new session|mumax/i);
});

it("distinguishes an unsupported task queue from an empty queue on refresh", async () => {
  await signIn();
  api.workspace.mockResolvedValueOnce({ sessions: [], tasks: [], tasks_available: false });
  await show();
  await tab("Remote Sessions");
  expect(host.textContent).toContain("No active Fullmag sessions");
  await tab("Remote Tasks");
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

it("opens the account queue first and filters queued jobs without counting the same worker twice", async () => {
  await signIn();
  api.queue.mockResolvedValue({
    operation: "catalog", enabled: true, projects: [{ id: 4, name: "Thin films" }],
    workers: [{ id: 17, name: "Pending session", project_id: 4, status: "PENDING" }],
  });
  api.workspace.mockResolvedValue({ ...workspace, tasks: [...workspace.tasks,
    { id: 17, name: "Pending session", mode: "remote-controlled", project_id: 4, status: "PENDING", progress: null, slurm_job_id: "77" },
  ] });
  await show();
  expect(host.querySelector('[role="tab"][aria-selected="true"]')?.textContent).toContain("Queue");
  expect(host.querySelectorAll("[data-workload]")).toHaveLength(4);
  const queued = host.querySelector<HTMLButtonElement>('[aria-label="Queued (2)"]')!;
  await act(async () => queued.click());
  expect(host.querySelectorAll("[data-workload]")).toHaveLength(2);
  expect(host.textContent).toContain("Sweep");
  expect(host.textContent).toContain("Pending session");
  expect(host.textContent).not.toContain("Magnetic disk");
  expect(api.workspace).toHaveBeenCalledTimes(1);
});

it("polls once per interval across Home and the dialog and pauses while hidden", async () => {
  vi.useFakeTimers();
  const visibility = vi.spyOn(document, "visibilityState", "get").mockReturnValue("visible");
  try {
    await signIn();
    await act(async () => root.render(<><MicroLabSection client={api} onSettings={openSettings} />
      <MicroLabRemoteLauncher client={api} onBackground={() => {}} /></>));
    expect(api.workspace).toHaveBeenCalledTimes(1);
    await act(async () => vi.advanceTimersByTimeAsync(15_000));
    expect(api.workspace).toHaveBeenCalledTimes(2);
    visibility.mockReturnValue("hidden");
    await act(async () => vi.advanceTimersByTimeAsync(30_000));
    expect(api.workspace).toHaveBeenCalledTimes(2);
    await act(async () => root.render(null));
    visibility.mockReturnValue("visible");
    await act(async () => vi.advanceTimersByTimeAsync(15_000));
    expect(api.workspace).toHaveBeenCalledTimes(2);
  } finally {
    visibility.mockRestore();
    vi.useRealTimers();
  }
});

it("offers both ways to queue work only after a supported catalog reply", async () => {
  await signIn();
  api.queue.mockResolvedValue({
    operation: "catalog", enabled: true, workers: [], projects: [{ id: 8, name: "Thin films" }],
  });
  await launch();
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
  await launch();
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
  await launch();
  const button = host.querySelector<HTMLButtonElement>('.fm-queue-form button[type="submit"]')!;
  expect(button.disabled).toBe(false);
  await act(async () => button.click());
  expect(host.querySelector('[role="alert"]')?.textContent).toContain("Choose a project");
  expect(api.queue.mock.calls.map((call) => call[1].operation)).toEqual(["catalog"]);
});

it("shows a WebUI join action and failed PCSS submissions with distinct dates, diagnostics and no enqueue", async () => {
  const record = { project_id: 4, partition: "proxima", time_limit: "24:00:00", retry_count: 1,
    created_at: "2026-12-15T12:05:01Z", slurm_job_id: null, status: "ERROR", mode: "remote-controlled",
    error_code: "SUBMISSION_FAILED" };
  api.queue.mockImplementation(async (_handle, command) => {
    if (command.operation === "catalog") return {
      operation: "catalog", projects: [], workers: [], enabled: true, activity: [
        { ...record, id: 1, mode: "remote", status: "RUNNING", name: "Magnetic disk", slurm_job_id: "8100",
          started_at: "2026-12-15T12:19:00Z", expires_at: "2026-12-16T12:19:00Z", error_code: null },
        { ...record, id: 17, name: "Run B", created_at: "2026-12-15T14:06:39Z" },
        { ...record, id: 16, name: "Run A" },
        { ...record, id: 15, name: "Batch", mode: "headless" },
      ],
    };
    if (command.operation === "log") return { ...command, diagnostic: "No PCSS log is available.", stdout: "", stderr: "", truncated: false };
    throw new Error("offline");
  });
  await signIn();
  await show();
  const sessions = await tab("Remote Sessions");
  const button = (text: string) => Array.from(sessions.querySelectorAll("button")).find(el => el.textContent === text)!;
  expect(button("Connect")).toBeTruthy();
  expect(sessions.querySelector('time[datetime="2026-12-15T12:19:00Z"]')).toBeTruthy();
  expect(sessions.textContent).toContain("Run B");
  expect(sessions.textContent).not.toContain("Batch");
  expect(sessions.textContent).toContain("PCSS");
  expect(sessions.querySelector('time[datetime="2026-12-15T14:06:39Z"]')).toBeTruthy();
  const log = sessions.querySelector<HTMLButtonElement>('[aria-label="Log for Run B #17"]')!;
  expect(api.queue.mock.calls.some(([, cmd]) => cmd.operation === "log")).toBe(false);
  await act(async () => log.click());
  expect(sessions.textContent).toContain("No PCSS log is available.");
  await act(async () => button("Connect").click());
  expect(sessions.textContent).toContain("Could not connect");
  expect(api.queue.mock.calls.map(([, cmd]) => cmd)).toContainEqual({ operation: "connect_session", job_id: 1, slurm_job_id: "8100" });
  expect(api.queue.mock.calls.some(([, cmd]) => cmd.operation === "enqueue")).toBe(false);
  expect((await tab("Remote Tasks")).textContent).toContain("Batch");
});
