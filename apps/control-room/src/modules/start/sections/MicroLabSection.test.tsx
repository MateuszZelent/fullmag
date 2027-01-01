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
  history_tasks: [
    {
      id: 90,
      name: "Eigenmode B_ext pool",
      mode: "headless",
      status: "FAILED",
      slurm_job_id: "8090",
      project_id: 4,
      progress: 72,
      exit_code: 137,
      error_summary: "Slurm stepd: oom_kill event",
      error_details: "RuntimeError: CUDA out of memory",
    },
  ],
};

function client() {
  return {
    resumeTarget: (): string | null => null,
    device: vi.fn(async () => ({ available: false, host_token_saved: false, can_resume: false })),
    configureDevice: vi.fn(async () => ({ available: false, host_token_saved: false, can_resume: false })),
    deviceLogin: vi.fn(async () => null),
    queue: vi.fn(),
    chunk: vi.fn(),
    available: () => true,
    signIn: vi.fn(async () => ({ ...identity(), session_handle: handle })),
    signOut: vi.fn(async () => undefined),
    check: vi.fn(async () => identity()),
    workspace: vi.fn(async () => workspace),
    listPools: vi.fn(async () => ({ pools: [] })),
    createPool: vi.fn(),
    getPool: vi.fn(),
    controlPool: vi.fn(),
    planStudySweep: vi.fn(),
    launchStudySweep: vi.fn(),
    getStudySweepRun: vi.fn(),
    retryStudySweepCases: vi.fn(),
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
  expect(button).toBeDefined();
  await act(async () => button.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, button: 0 })));
  expect(button.getAttribute("aria-selected")).toBe("true");
  return host.querySelector<HTMLElement>('[role="tabpanel"]:not([hidden])')!;
}

async function signIn() {
  await act(async () => root.render(<MicroLabAccountSettings client={api} />));
  const field = host.querySelector<HTMLInputElement>('input[type="password"]')!;
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  await act(async () => {
    setter?.call(field, "test-only-cli-credential");
    field.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await act(async () => host.querySelector("form")!.requestSubmit());
}

function findButton(label: string): HTMLButtonElement {
  const btn = Array.from(host.querySelectorAll<HTMLButtonElement>("button")).find(
    (el) => el.textContent?.includes(label) || el.getAttribute("aria-label") === label,
  );
  if (!btn) throw new Error(`Button "${label}" not found`);
  return btn;
}

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  microLabModule.setEnabled(true);
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  api = client();
  openSettings.mockReset();
});

afterEach(async () => {
  await act(async () => root.unmount());
  microLabModule.setEnabled(false);
  host.remove();
  localStorage.clear();
  vi.unstubAllGlobals();
});

it("renders inline onboarding when enabled & signed out, and gates everything behind a 1-click opt-in card when disabled", async () => {
  await act(async () => microLabModule.setEnabled(false));
  await show();
  expect(host.textContent).toContain("MicroLab integration is turned off");
  expect(host.querySelector("input, form, table")).toBeNull();
  expect(api.workspace).not.toHaveBeenCalled();

  // 1-click Enable MicroLab reveals the inline onboarding card directly on /home/microlab
  await act(async () => findButton("Enable MicroLab").click());
  expect(microLabModule.getSnapshot()).toBe(true);
  expect(host.querySelector('input[type="password"]')).not.toBeNull();
  expect(host.textContent).toContain("Sign in to MicroLab");
  expect(api.workspace).not.toHaveBeenCalled();
});

it("reviews the real connection without revealing the handle or ending remote work", async () => {
  await signIn();
  await show();
  expect(host.querySelector("h1")?.textContent).toBe("MicroLab");
  await act(async () => findButton("MicroLab connection").click());
  const dialog = document.querySelector('[role="dialog"]')!;
  expect(dialog.textContent).toContain("test-user");
  expect(dialog.textContent).toContain("Last sync");
  expect(dialog.textContent).not.toContain(handle);
  await act(async () => dialog.querySelector<HTMLButtonElement>("button")!.click());
  expect(api.signOut).not.toHaveBeenCalled();
});

it("splits Interactive Sessions, Headless & Sweeps, and History while preserving a zero progress reading", async () => {
  await signIn();
  await show();
  expect(api.workspace).toHaveBeenCalledTimes(1);
  expect(host.textContent).toContain("test-user");

  const sessions = await tab("Interactive Sessions");
  expect(sessions.textContent).toContain("Magnetic disk");
  expect(sessions.textContent).toContain("Thin films");
  expect(sessions.textContent).toContain("8100");
  expect(sessions.textContent).not.toContain("Relaxation");

  const tasks = await tab("Headless & Sweeps");
  expect(tasks.textContent).toContain("Headless");
  expect(tasks.textContent).toContain("With UI");
  expect(tasks.textContent).toContain("0%");
  expect(tasks.textContent).not.toContain("Magnetic disk");

  const historyTab = await tab("History");
  expect(historyTab.textContent).toContain("Eigenmode B_ext pool");
  expect(historyTab.textContent).toContain("FAILED");
  expect(host.innerHTML).not.toContain(handle);
});

it("distinguishes an unsupported task queue from an empty queue on refresh", async () => {
  await signIn();
  api.workspace.mockResolvedValueOnce({ sessions: [], tasks: [], tasks_available: false });
  await show();
  await tab("Interactive Sessions");
  expect(host.textContent).toContain("No active Fullmag sessions");
  await tab("Headless & Sweeps");
  expect(host.textContent).toContain("Fullmag task data is unavailable");
  expect(host.textContent).not.toContain("No active Fullmag tasks");
  api.workspace.mockResolvedValueOnce({ sessions: [], tasks: [], tasks_available: true });
  await act(async () => findButton("Refresh jobs").click());
  expect(host.textContent).toContain("No active Fullmag tasks");
});

it("keeps the session signed in while the disabled module pauses an in-flight refresh", async () => {
  await signIn();
  const late = Promise.withResolvers<MicroLabWorkspaceResource>();
  api.workspace.mockReturnValueOnce(late.promise);
  await show();
  expect(findButton("Refresh jobs").disabled).toBe(true);
  await act(async () => microLabModule.setEnabled(false));
  expect(api.signOut).not.toHaveBeenCalled();
  await act(async () => microLabModule.setEnabled(true));
  await act(async () => late.resolve(workspace));
  expect(api.check).toHaveBeenCalledWith(handle);
  expect(host.textContent).toContain("test-user");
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

it("retains last known workload rows on transient 503 outage and transitions to inline re-auth on 401 expiry", async () => {
  await signIn();
  await show();
  expect(host.textContent).toContain("Magnetic disk");

  // Transient 503 outage must NEVER wipe existing rows!
  api.workspace.mockRejectedValueOnce(new ControlRoomApiError(handle, 503));
  await act(async () => findButton("Refresh jobs").click());
  expect(host.querySelector('[role="alert"]')).not.toBeNull();
  expect(host.textContent).toContain("Magnetic disk");
  expect(host.textContent).toContain("Stale");
  expect(host.innerHTML).not.toContain(handle);

  // Reconnect now restores healthy state
  await act(async () => findButton("Reconnect now").click());
  expect(host.textContent).toContain("Connected");

  // 401 session expiry clears workload rows and transitions to inline re-auth
  api.workspace.mockRejectedValueOnce(new ControlRoomApiError(handle, 401, null, "microlab_session_expired"));
  await act(async () => findButton("Refresh jobs").click());
  expect(host.textContent).not.toContain("Magnetic disk");
  expect(host.textContent).not.toContain("test-user");
  expect(host.textContent).toContain("expired");
  expect(host.querySelector('input[type="password"]')).not.toBeNull();
});

it("supports Pause sync, accessible sortable table headers, 8-slot exception inspector, and AlertDialog cancel", async () => {
  await signIn();
  api.queue.mockImplementation(async (_h, cmd) => {
    if (cmd.operation === "details") {
      return {
        operation: "details" as const,
        task_id: cmd.task_id,
        status: "FAILED",
        exit_code: 137,
        state_reason: "OutOfMemory",
        error_summary: "Slurm stepd: oom_kill event",
        stderr_tail: "Traceback: cudaMalloc failed",
      };
    }
    if (cmd.operation === "cancel") {
      return { operation: "cancel" as const, cancelled: true, status: "CANCELLED" };
    }
    return {
      operation: "catalog" as const,
      enabled: true,
      projects: [{ id: 4, name: "Thin films" }],
      workers: [{ id: 17, name: "Pending session", project_id: 4, status: "PENDING" }],
    };
  });
  api.workspace.mockResolvedValue({
    ...workspace,
    tasks: [
      ...workspace.tasks,
      { id: 17, name: "Pending session", mode: "remote-controlled", project_id: 4, status: "PENDING", progress: null, slurm_job_id: "77" },
    ],
  });

  await show();
  expect(host.querySelector('[role="tab"][aria-selected="true"]')?.textContent).toContain("All Workloads");
  expect(host.querySelectorAll("[data-workload]")).toHaveLength(4);

  // Filter queued jobs without double-counting remote worker #17
  const status = host.querySelector<HTMLSelectElement>('select[aria-label="Filter by status"]')!;
  expect(status.textContent).toContain("Queued (2)");
  const changeStatus = (value: string) => act(async () => {
    status.value = value;
    status.dispatchEvent(new Event("change", { bubbles: true }));
  });
  await changeStatus("Queued");
  expect(host.querySelectorAll("[data-workload]")).toHaveLength(2);
  expect(host.textContent).toContain("Sweep");
  expect(host.textContent).toContain("Pending session");
  expect(host.textContent).toContain("Showing 2 of 2");
  await changeStatus("all");
  expect(host.querySelectorAll("[data-workload]")).toHaveLength(4);

  // Accessible sortable column header sets aria-sort only on active column
  const nameSortBtn = Array.from(host.querySelectorAll<HTMLButtonElement>(".fm-ml-sort-btn")).find(
    (b) => b.textContent?.includes("Workload"),
  )!;
  await act(async () => nameSortBtn.click());
  const sortedHeaders = host.querySelectorAll("th[aria-sort]");
  expect(sortedHeaders).toHaveLength(1);
  expect(sortedHeaders[0]?.getAttribute("aria-sort")).toBe("ascending");

  // Pause sync shows paused status banner
  await act(async () => findButton("Pause sync").click());
  expect(host.textContent).toContain("Live sync paused");
  await act(async () => findButton("Resume sync").click());

  // Cancel confirmation AlertDialog
  const cancelBtn = host.querySelector<HTMLButtonElement>('[aria-label="Cancel Sweep #2"]')!;
  await act(async () => cancelBtn.click());
  expect(document.body.textContent).toContain("Cancel Headless #2?");
  const confirmCancel = Array.from(document.body.querySelectorAll<HTMLButtonElement>("button")).find(
    (b) => b.textContent === "Cancel workload",
  )!;
  await act(async () => confirmCancel.click());
  expect(api.queue).toHaveBeenCalledWith(handle, { operation: "cancel", task_id: 2 }, expect.any(AbortSignal));

  // Switch to History and inspect failed task #90 in 8-slot MicroLabWorkloadInspector
  await tab("History");
  const inspectFailed = host.querySelector<HTMLButtonElement>('[aria-label="Inspect Eigenmode B_ext pool #90"]')!;
  await act(async () => inspectFailed.click());
  const inspector = host.querySelector('[data-slot="inspector-root"]')!;
  expect(inspector).not.toBeNull();
  expect(inspector.querySelector('.fm-inspector__identity > .fm-inspector__identity-icon')).not.toBeNull();
  expect(inspector.querySelector('.fm-inspector__identity > .fm-inspector-state-pill')?.getAttribute("data-tone")).toBe("err");
  expect(inspector.textContent).toContain("SIGKILL (137)");
  expect(inspector.textContent).toContain("Traceback: cudaMalloc failed");

  // Also inspect active RUNNING workload and check ok state pill + timeline structure
  await tab("All Workloads");
  const inspectRunning = host.querySelector<HTMLButtonElement>('[aria-label="Inspect Magnetic disk #1"]')!;
  await act(async () => inspectRunning.click());
  const runningInspector = host.querySelector('[data-slot="inspector-root"]')!;
  expect(runningInspector.querySelector('.fm-inspector__identity > .fm-inspector__identity-icon')).not.toBeNull();
  expect(runningInspector.querySelector('.fm-inspector__identity > .fm-inspector-state-pill')?.getAttribute("data-tone")).toBe("ok");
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

const launchCatalog = {
  operation: "catalog", enabled: true, workers: [], partitions: ["proxima"],
  projects: [{ id: 4, name: "Thin films" }],
};

it("blocks switching or closing while submitting and retries an unconfirmed enqueue with the original ID after reopening", async () => {
  await signIn();
  const response = Promise.withResolvers<never>();
  const commands: unknown[] = [];
  api.queue.mockImplementation(async (_handle, command) => {
    if (command.operation !== "enqueue") return launchCatalog;
    commands.push(command);
    if (commands.length === 1) return response.promise;
    return { operation: "enqueue", ids: [42] };
  });
  await show();
  const opener = findButton("New Session");
  await act(async () => { opener.focus(); opener.click(); });
  const dialog = () => document.querySelector<HTMLElement>('[role="dialog"].fm-ml-launch-sheet')!;
  const closeButton = () => dialog().querySelector<HTMLButtonElement>(".fm-ml-launch-close")!;
  await act(async () => dialog().querySelector("form")!.requestSubmit());
  expect(commands).toHaveLength(1);
  expect(closeButton().disabled).toBe(true);
  expect([...dialog().querySelectorAll<HTMLButtonElement>(".fm-ml-sheet-modes button")].every((button) => button.disabled)).toBe(true);
  await act(async () => { document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })); });
  expect(dialog()).not.toBeNull();
  await act(async () => { response.reject(new Error("Lost response")); });
  expect(dialog().textContent).toContain("Submission not confirmed");
  expect(dialog().textContent).not.toContain("Lost response");
  await act(async () => closeButton().click());
  expect(dialog()).toBeNull();
  await vi.waitFor(() => expect(document.activeElement).toBe(opener));
  await act(async () => findButton("New Session").click());
  const retry = Array.from(dialog().querySelectorAll("button")).find((button) => button.textContent === "Retry same request")!;
  expect(commands).toHaveLength(1);
  await act(async () => retry.click());
  expect(commands).toHaveLength(2);
  expect(commands[0]).toMatchObject({ request_id: expect.any(String), project_id: 4, partition: "proxima" });
  expect(commands[1]).toEqual(commands[0]);
});

it.each(["FAILED", "TIMEOUT"])("shows %s when a queued session ends before connecting and waits for an explicit new request", async (status) => {
  await signIn();
  let submitted = false;
  api.queue.mockImplementation(async (_handle, command) => {
    if (command.operation === "enqueue") {
      submitted = true;
      return { operation: "enqueue", ids: [42] };
    }
    return {
      ...launchCatalog,
      workers: submitted ? [{ id: 42, name: "Thin films", project_id: 4, status }] : [],
    };
  });
  await show();
  await act(async () => findButton("New Session").click());
  const dialog = document.querySelector<HTMLElement>('[role="dialog"].fm-ml-launch-sheet')!;
  await act(async () => dialog.querySelector("form")!.requestSubmit());
  expect(dialog.textContent).toContain("#42");
  expect(dialog.textContent).toContain(status);
  expect(dialog.textContent).not.toContain("Provisioning Remote Session");
  expect(dialog.querySelector("form")).toBeNull();
  const again = Array.from(dialog.querySelectorAll("button")).find((button) => button.textContent?.includes("New request"))!;
  await act(async () => again.click());
  expect(dialog.querySelector("form")).not.toBeNull();
  expect(dialog.querySelector('[aria-label="Launch mode"]')).not.toBeNull();
  expect(api.queue.mock.calls.filter(([, request]) => request.operation === "enqueue")).toHaveLength(1);
});

it("offers both ways to queue work only after a supported catalog reply", async () => {
  await signIn();
  api.queue.mockResolvedValue({
    operation: "catalog", enabled: true, workers: [], projects: [{ id: 8, name: "Thin films" }],
  });
  await launch();
  expect(host.textContent).toContain("Queue Remote session");
  const cpu = host.querySelector<HTMLInputElement>('input[name="num_cpus"]')!;
  const ram = host.querySelector<HTMLInputElement>('input[name="memory_gb"]')!;
  expect(cpu).toMatchObject({ value: "10", min: "10" });
  expect(ram).toMatchObject({ value: "24", min: "24" });
  expect(host.querySelector<HTMLAnchorElement>("a[target=_blank]")?.href).toBe(
    "https://amucontainers.orion.zfns.eu.org/dashboard/jobs/create?template=fullmag.template&project=8",
  );
  expect(host.textContent).toContain("MicroLab only");
  expect(host.textContent).not.toContain("PCSS");
  const headless = Array.from(host.querySelectorAll("button")).find(b => b.textContent?.includes("Headless tasks"));
  await act(async () => headless!.click());
  expect(host.querySelector("textarea")).not.toBeNull();
  expect(host.textContent).toContain("workspace/scratch/fullmag_scratch");
  expect(host.textContent).not.toContain("MicroLab only");
});

it("keeps the original script and asks for a new selection when a cloned task's project or GPU queue disappeared", async () => {
  await signIn();
  api.workspace.mockResolvedValueOnce({
    ...workspace,
    history_tasks: [{ ...workspace.history_tasks![0]!, partition: "proxima", script_path: "sweep/bias.py" }],
  });
  api.queue.mockResolvedValue({
    operation: "catalog", enabled: true, workers: [], partitions: ["proxima-cpu"],
    projects: [{ id: 8, name: "Another project" }],
  });
  await show();
  await tab("History");
  const clone = host.querySelector<HTMLButtonElement>('[aria-label="Retry or clone Eigenmode B_ext pool #90"]')!;
  await act(async () => clone.click());
  const form = document.querySelector<HTMLFormElement>('[role="dialog"] form.fm-queue-form')!;
  expect(form.querySelector("textarea")?.value).toBe("sweep/bias.py");
  expect(form.querySelector('[aria-label="MicroLab partition"] [aria-checked="true"]')).toBeNull();
  await act(async () => { form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
  expect(form.textContent).toContain("Choose a project");
  expect(api.queue.mock.calls.some(([, request]) => request?.operation === "enqueue")).toBe(false);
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
  expect(host.querySelector('[aria-label="MicroLab partition"]')).not.toBeNull();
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

it("hides all parallel sweep pool controls when disabled, locks CPU partitions under forced GPU, and launches & monitors pools", async () => {
  // 1. Strict #27 opt-in gating: zero parallelization controls when disabled
  await act(async () => microLabModule.setEnabled(false));
  await show();
  expect(host.textContent).not.toContain("Parallel Pool");
  expect(host.textContent).not.toContain("Parallel Sweep Pool");
  expect(api.listPools).not.toHaveBeenCalled();

  // 2. Enable + sign in, open Parallel Pool launcher in the dialog
  await act(async () => microLabModule.setEnabled(true));
  await signIn();
  api.queue.mockResolvedValue({
    operation: "catalog",
    enabled: true,
    partitions: ["proxima", "proxima-cpu", "standard"],
    projects: [{ id: 4, name: "Thin films" }],
    workers: [],
  });

  const createdPool = {
    pool_id: "pool-bext-1",
    name: "B_ext Eigenmode Pool",
    status: "running" as const,
    project_id: 4,
    partition: "proxima" as const,
    requested_device: "gpu" as const,
    failure_policy: "continue_independent" as const,
    max_workers: 3,
    num_cpus: 10,
    memory_gb: 24,
    time_limit: "02:00:00",
    total_tasks: 3,
    completed_tasks: 1,
    running_tasks: 1,
    failed_tasks: 1,
    queued_tasks: 0,
    output_directory: "/user-data/pools/pool-bext-1",
    workers: [{ slot: 0, task_id: 701, status: "running", current_shard_id: "shard_001" }],
    shards: [
      { shard_id: "shard_000", label: "B_ext = 0.0500 T", status: "completed" as const, attempts: 1, output_files: [] },
      { shard_id: "shard_001", label: "B_ext = 0.2750 T", status: "running" as const, attempts: 1, output_files: [] },
      {
        shard_id: "shard_002",
        label: "B_ext = 0.5000 T",
        status: "failed" as const,
        attempts: 1,
        output_files: [],
        error_summary: "RelaxHandoffBudgetExhausted",
        error_details: "Equilibrium handoff certificate failed strict convergence gate",
      },
    ],
    created_at_ms: 1_700_000_000_000,
    updated_at_ms: 1_700_000_010_000,
  };
  api.createPool.mockResolvedValueOnce(createdPool);
  api.controlPool.mockResolvedValueOnce({ ...createdPool, status: "cancelled" });

  await show();
  await act(async () => findButton("Parallel Pool").click());

  // The launch dialog renders in the body portal. Study Sweep DAG is promoted first while the
  // legacy {{B_EXT_T}} template lives under a collapsed <details>; verify GPU (forced) locks out CPU-only partitions.
  const sheet = document.body.querySelector(".fm-ml-launch-sheet")!;
  expect(sheet).not.toBeNull();
  expect(sheet.textContent).toContain("Study Sweep DAG");
  expect(sheet.textContent).toContain("Study → Compute Engine");
  const legacyDetails = sheet.querySelector<HTMLDetailsElement>("details.fm-ml-legacy-pool-details")!;
  expect(legacyDetails).not.toBeNull();
  expect(legacyDetails.open).toBe(false);
  expect(legacyDetails.querySelector("summary")?.textContent).toContain(
    "Advanced manual script template (legacy)",
  );
  const cpuTiles = Array.from(sheet.querySelectorAll<HTMLButtonElement>(".fm-ml-partition-tile")).filter(
    (b) => b.textContent?.includes("CPU only"),
  );
  expect(cpuTiles).toHaveLength(2);
  expect(cpuTiles.every((b) => b.disabled)).toBe(true);
  expect(sheet.textContent).toContain("silent GPU→CPU fallback is forbidden");

  // Set Points (M) = 3 and submit pool
  const pointsInput = sheet.querySelector<HTMLInputElement>('input[aria-label="Points (M)"]')!;
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  await act(async () => {
    setter?.call(pointsInput, "3");
    pointsInput.dispatchEvent(new Event("input", { bubbles: true }));
  });
  const close = sheet.querySelector<HTMLButtonElement>(".fm-ml-launch-close")!;
  await act(async () => close.click());
  const keepDraft = document.querySelector<HTMLButtonElement>('[role="alertdialog"] [data-slot="alert-dialog-cancel"]')!;
  await act(async () => keepDraft.click());
  expect(pointsInput.value).toBe("3");
  expect(api.createPool).not.toHaveBeenCalled();
  await act(async () => {
    sheet.querySelector("form.fm-ml-pool-form")!.dispatchEvent(
      new Event("submit", { bubbles: true, cancelable: true }),
    );
  });

  expect(api.createPool).toHaveBeenCalledTimes(1);
  const [, submittedReq] = api.createPool.mock.calls[0]!;
  expect(submittedReq).toMatchObject({
    name: "B_ext Eigenmode Pool",
    project_id: 4,
    partition: "proxima",
    requested_device: "gpu",
    max_workers: 3,
    num_cpus: 10,
    memory_gb: 24,
  });
  expect(submittedReq.tasks).toHaveLength(3);
  expect(submittedReq.tasks[1]?.script_source).toContain("0.275");

  // 3. Live Pool Monitor renders shard progress, inspects failed shard exception, and cancels pool via AlertDialog
  expect(host.textContent).toContain("Parallel Headless Sweep Pools");
  expect(host.textContent).toContain("1 / 3 shards completed");
  const failedChip = Array.from(host.querySelectorAll<HTMLButtonElement>(".fm-ml-shard-chip")).find(
    (b) => b.textContent?.includes("0.5000 T"),
  )!;
  await act(async () => failedChip.click());
  expect(host.querySelector('.fm-inspector__identity > .fm-inspector__identity-icon')).not.toBeNull();
  expect(host.querySelector('.fm-inspector__identity > .fm-inspector-state-pill')?.getAttribute("data-tone")).toBe("err");
  expect(host.textContent).toContain("RelaxHandoffBudgetExhausted");
  expect(host.textContent).toContain("Equilibrium handoff certificate failed strict convergence gate");

  const cancelPoolBtn = host.querySelector<HTMLButtonElement>('[aria-label="Cancel pool B_ext Eigenmode Pool"]')!;
  await act(async () => cancelPoolBtn.click());
  const confirmCancelPool = Array.from(document.body.querySelectorAll<HTMLButtonElement>("button")).find(
    (b) => b.textContent === "Cancel pool" && b.getAttribute("data-slot") === "alert-dialog-action",
  )!;
  await act(async () => confirmCancelPool.click());
  expect(api.controlPool).toHaveBeenCalledWith(handle, "pool-bext-1", "cancel");
});

it("shows a WebUI join action and failed PCSS submissions with distinct dates, diagnostics in inspector, and no enqueue", async () => {
  const record = {
    project_id: 4,
    partition: "proxima",
    time_limit: "24:00:00",
    retry_count: 1,
    created_at: "2026-12-15T12:05:01Z",
    submitted_at: null,
    started_at: null,
    finished_at: null,
    expires_at: null,
    next_retry_at: null,
    exit_code: null,
    slurm_job_id: null,
    status: "ERROR",
    mode: "remote-controlled" as const,
    error_code: "SUBMISSION_FAILED",
  };
  api.queue.mockImplementation(async (_handle, command) => {
    if (command.operation === "catalog") {
      return {
        operation: "catalog",
        projects: [],
        workers: [],
        enabled: true,
        activity: [
          {
            ...record,
            id: 1,
            mode: "remote" as const,
            status: "RUNNING",
            name: "Magnetic disk",
            slurm_job_id: "8100",
            started_at: "2026-12-15T12:19:00Z",
            expires_at: "2026-12-16T12:19:00Z",
            error_code: null,
          },
          { ...record, id: 17, name: "Run B", created_at: "2026-12-15T14:06:39Z" },
          { ...record, id: 16, name: "Run A" },
          { ...record, id: 15, name: "Batch", mode: "headless" as const },
        ],
      };
    }
    if (command.operation === "log") {
      return {
        ...command,
        diagnostic: "No PCSS log is available.",
        stdout: "",
        stderr: "",
        truncated: false,
      };
    }
    if (command.operation === "details") {
      return { operation: "details", task_id: command.task_id, status: "ERROR" };
    }
    throw new Error("offline");
  });
  await signIn();
  await show();
  const sessions = await tab("Interactive Sessions");
  const connectBtn = Array.from(sessions.querySelectorAll("button")).find((el) =>
    el.textContent?.includes("Connect"),
  )!;
  expect(connectBtn).toBeTruthy();
  expect(sessions.querySelector('time[datetime="2026-12-15T12:19:00Z"]')).toBeTruthy();
  expect(sessions.querySelector('.fm-ml-timeline > .fm-ml-timeline__icon')).not.toBeNull();
  expect(sessions.querySelector('.fm-ml-timeline > .fm-ml-timeline__items')).not.toBeNull();
  expect(sessions.textContent).not.toContain("Batch");
  await act(async () => connectBtn.click());
  expect(sessions.textContent).toContain("Could not connect");
  expect(api.queue.mock.calls.map(([, cmd]) => cmd)).toContainEqual({
    operation: "connect_session",
    job_id: 1,
    slurm_job_id: "8100",
  });
  expect(api.queue.mock.calls.some(([, cmd]) => cmd.operation === "enqueue")).toBe(false);

  const historyTab = await tab("History");
  expect(historyTab.textContent).toContain("Run B");
  expect(historyTab.textContent).toContain("Batch");
  expect(historyTab.textContent).toContain("MicroLab");
  expect(historyTab.textContent).not.toContain("PCSS");
  expect(historyTab.querySelector('time[datetime="2026-12-15T14:06:39Z"]')).toBeTruthy();
  const inspectRunB = historyTab.querySelector<HTMLButtonElement>('[aria-label="Inspect Run B #17"]')!;
  expect(api.queue.mock.calls.some(([, cmd]) => cmd.operation === "log")).toBe(false);
  await act(async () => inspectRunB.click());
  expect(host.textContent).toContain("No MicroLab log is available.");
  expect(host.textContent).not.toContain("No PCSS log");
  await tab("Overview");
  const steps = host.querySelectorAll(".fm-ml-stepper__item");
  expect(steps).toHaveLength(5);
  expect(steps[1]!.hasAttribute("data-done")).toBe(false);
  expect(steps[2]!.hasAttribute("data-done")).toBe(false);
});

it("explains that Retry failed shards requires a Study Sweep DAG pool when backend returns microlab_study_sweep_run_not_found", async () => {
  await signIn();
  const legacyFailedPool = {
    pool_id: "pool-legacy-manual-1",
    name: "Legacy Manual Template Pool",
    status: "failed" as const,
    project_id: 4,
    partition: "proxima" as const,
    requested_device: "gpu" as const,
    failure_policy: "continue_independent" as const,
    max_workers: 2,
    num_cpus: 8,
    memory_gb: 32,
    time_limit: "02:00:00",
    total_tasks: 3,
    completed_tasks: 2,
    running_tasks: 0,
    failed_tasks: 1,
    queued_tasks: 0,
    output_directory: "/user-data/pools/pool-legacy-manual-1",
    workers: [],
    shards: [
      {
        shard_id: "shard_002",
        label: "B_ext = 0.5000 T",
        status: "failed" as const,
        attempts: 1,
        output_files: [],
        error_summary: "SolverFailed",
      },
    ],
    created_at_ms: 1_700_000_000_000,
    updated_at_ms: 1_700_000_010_000,
  };
  api.listPools.mockResolvedValue({ pools: [legacyFailedPool] });
  api.getPool.mockResolvedValue(legacyFailedPool);
  api.retryStudySweepCases.mockRejectedValueOnce(
    new ControlRoomApiError(
      "Study sweep run not found",
      404,
      null,
      "microlab_study_sweep_run_not_found",
    ),
  );

  await show();
  const historyTab = await tab("History");
  const retryBtn = Array.from(historyTab.querySelectorAll<HTMLButtonElement>("button")).find(
    (b) => b.textContent?.includes("Retry failed shards"),
  )!;
  expect(retryBtn).toBeDefined();
  expect(retryBtn.disabled).toBe(false);

  await act(async () => retryBtn.click());
  expect(api.retryStudySweepCases).toHaveBeenCalledWith(handle, "pool-legacy-manual-1", {});
  expect(host.textContent).toContain(
    "Selective shard retry is available for pools launched from a Study Sweep DAG (Study → Compute Engine)",
  );
});

it("separates allocation exit from calculation success and checks files before picking a folder", async () => {
  await signIn();
  api.workspace.mockResolvedValue({
    ...workspace,
    history_tasks: [{
      ...workspace.history_tasks![0]!, status: "CANCELLED", exit_code: 0, error_summary: null, error_details: null,
    }],
  });
  let checks = 0;
  api.queue.mockImplementation(async (_h, cmd) => {
    if (cmd.operation === "details") return { operation: "details", task_id: 90, status: "CANCELLED", exit_code: 0 };
    if (cmd.operation === "results") {
      checks++;
      if (checks === 1) throw new Error("offline");
      if (checks === 2) return { operation: "results", files: [], next_cursor: null };
      if (checks === 3) return { operation: "results", files: [], next_cursor: 1 };
      return { operation: "results", files: [{ path: "x", size: 1, version: "a".repeat(64) }], next_cursor: 1 };
    }
    return { operation: "catalog", enabled: true, workers: [], projects: [] };
  });
  await show();
  await tab("History");
  await act(async () => findButton("Inspect Eigenmode B_ext pool #90").click());
  const inspector = host.querySelector('[data-slot="inspector-root"]')!;
  expect(inspector.textContent).toContain("Allocation ended (CANCELLED)");
  await tab("Diagnostics");
  expect(inspector.textContent).toContain("Allocation exit code 0");
  expect(inspector.textContent).not.toContain("Clean exit");
  await tab("Files");
  expect(checks).toBe(0);
  expect(inspector.textContent).not.toContain("Results remain stored");
  const check = () => act(async () => findButton("Check published files").click());
  await check();
  expect(inspector.textContent).toContain("Could not check published files");
  await check();
  expect(inspector.textContent).toContain("No completed results are available to sync");
  await check();
  expect(inspector.textContent).toContain("Later pages may contain files");
  await check();
  expect(inspector.textContent).toContain("At least 1 published file");
  expect(api.chunk).not.toHaveBeenCalled();
});
