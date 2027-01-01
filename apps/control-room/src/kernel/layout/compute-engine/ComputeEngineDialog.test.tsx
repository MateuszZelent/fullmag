// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  createDefaultRemoteEnginePolicy,
  FALLBACK_STAGE_CATALOG,
} from "./computeEngineModel";
import { ComputeEngineDialog } from "./ComputeEngineDialog";
import type { RunnerSummary } from "@/kernel/api/microLabRunners";

let measurementId = "two";
let studyResources: unknown;
let singleRun = false;
let linearRuns = false;
let activeSessionId: string | null = "session-1";
const mockRemoteEngine = vi.fn();
const mockRunners = vi.fn();
const mockRunnerRefresh = vi.fn();
const mockQueue = vi.fn().mockResolvedValue({ operation: "catalog", projects: [] });
const mockKernel = {
  api: {
    microLab: {
      queue: mockQueue,
    },
  },
};

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock("@/kernel/KernelContext", () => ({
  useKernel: () => mockKernel,
}));

vi.mock("@/kernel/persistence/ProjectDocumentStatus", () => ({
  useProjectDocumentSnapshot: () => ({ state: "idle" }),
}));

vi.mock("@/kernel/resources/geometryLifecycleResources", () => ({
  useSceneResource: () => ({ data: { study: {
    requested_backend: "fdm",
    requested_device: "auto",
    requested_precision: "double",
    compute_resources: studyResources,
    study_pipeline: { nodes: [
      ...(singleRun ? [] : [{ id: "one", stage_kind: linearRuns ? "run" : "relax", label: "Initial state" }]),
      { id: measurementId, stage_kind: "run", label: "Measurement" },
      { id: "hidden", enabled: false, stage_kind: singleRun || linearRuns ? "run" : "eigenmodes", label: "Disabled stage" },
    ] },
  } } }),
}));

vi.mock("@/kernel/resources/useSessionStatus", () => ({
  useSessionResourceIdentity: () => activeSessionId ? ({ sessionId: activeSessionId }) : null,
}));

vi.mock("@/kernel/resources/useRemoteEngine", () => ({
  useRemoteEngine: () => mockRemoteEngine(),
}));

vi.mock("@/kernel/resources/useMicroLabRunners", () => ({
  useMicroLabRunners: (...args: unknown[]) => mockRunners(...args),
}));

vi.mock("./ComputeActivity", async () => {
  const actual = await vi.importActual<typeof import("./ComputeActivity")>("./ComputeActivity");
  return {
    ...actual,
    ComputeActivity: ({ run }: { run: { name: string } }) => <div>{run.name}</div>,
  };
});

describe("ComputeEngineDialog", () => {
  let root: Root | null = null;
  let container: HTMLDivElement | null = null;

  afterEach(async () => {
    mockQueue.mockReset();
    measurementId = "two";
    studyResources = undefined;
    singleRun = false;
    linearRuns = false;
    activeSessionId = "session-1";
    if (root) {
      await act(async () => {
        root?.unmount();
      });
      root = null;
    }
    container?.remove();
    container = null;
    document.body.innerHTML = "";
  });

  const close = vi.fn();
  const navigateHome = vi.fn();
  async function mountDialog() {
    close.mockClear();
    navigateHome.mockClear();
    mockQueue.mockClear();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    await act(async () => {
      root?.render(<ComputeEngineDialog open={true} onOpenChange={close}
        onNavigateToHomeSection={navigateHome} />);
    });
  }

  function makeRunner(overrides: Partial<RunnerSummary> = {}): RunnerSummary {
    return {
      runner_id: "runner-a", task_id: 48, slurm_job_id: "9865", project_id: 8,
      profile: "fullmag", cluster: "pcss",
      configuration: { partition: "standard", num_cpus: 8, memory_gb: 32,
        time_limit: "01:00:00", idle_seconds: 900 },
      release: "5024469635cc-23e0d22e34717700d49f",
      sif_sha256: "cd8cda6cdcec029d071a920cfb0a3dc2dc2f82b436e251a7308f20ce9208c168",
      lanes: ["fdm:double"],
      state: "running", task_status: "RUNNING", accepting: true, reason: null,
      submitted_at: "2026-12-17T12:00:00Z", queued_at: "2026-12-17T11:59:00Z",
      started_at: "2026-12-17T12:00:00Z", ended_at: null,
      server_time: "2026-12-17T12:01:00Z", heartbeat: "2026-12-17T12:01:00Z",
      idle_since: null, expires_at: "2026-12-17T13:00:00Z", name: "My shared runner",
      remaining_seconds: 3540, busy: true, ready_count: 0, staging_count: 0,
      pending_deliveries: 2, active_execution_id: "execution-a", ...overrides,
    };
  }

  function setup({ runners = [], runs = [], locked_sessions = [], runnerUpdatedAtMs = 1000, sessionPolicies = {} }: {
    runners?: RunnerSummary[];
    runs?: Record<string, unknown>[];
    locked_sessions?: string[];
    runnerUpdatedAtMs?: number | null;
    sessionPolicies?: Record<string, ReturnType<typeof createDefaultRemoteEnginePolicy>>;
  } = {}) {
    mockRunners.mockReturnValue({ items: runners, details: {}, logs: {}, readiness: null,
      loading: false, submitting: false, updatedAtMs: runnerUpdatedAtMs, error: null, refresh: mockRunnerRefresh,
      loadDetail: vi.fn(), loadLog: vi.fn(), checkReadiness: vi.fn(), reserve: vi.fn(), control: vi.fn() });
    const policy = createDefaultRemoteEnginePolicy(FALLBACK_STAGE_CATALOG);
    const updatePolicy = vi.fn().mockResolvedValue({});
    const createReservation = vi.fn().mockResolvedValue({ task_id: 1 });
    mockQueue.mockResolvedValue({ operation: "catalog", enabled: true, temporary_engine_protocol: 1,
      temporary_engine_partitions: ["proxima", "standard", "proxima-cpu"],
      partitions: ["proxima", "standard", "proxima-cpu"], projects: [{ id: 8, name: "Ångström" }] });
    mockRemoteEngine.mockReturnValue({
      microLabEnabled: true, sessionHandle: "session-handle", signedIn: true,
      reservations: [], runs, updatePolicy, policy, createReservation,
      state: { policy, session_policies: sessionPolicies, locked_sessions, auth_preflight: { signed_in: true }, runs },
    });
    return { policy, updatePolicy, createReservation };
  }

  const radio = (value: string) => document.querySelector<HTMLInputElement>('input[value="' + value + '"]')!;
  const button = (text: string) => [...document.querySelectorAll("button")].find(b => b.textContent === text)!;

  it("renders no PCSS configuration or requests when MicroLab is disabled", async () => {
    setup();
    mockRemoteEngine.mockReturnValue({ ...mockRemoteEngine(), microLabEnabled: false, signedIn: false });
    await mountDialog();
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(mockQueue).not.toHaveBeenCalled();
  });

  it("shows actual study stages on demand using the personal allocation", async () => {
    const { updatePolicy, createReservation } = setup();
    await mountDialog();
    expect(radio("local").checked).toBe(true);
    expect(mockQueue).not.toHaveBeenCalled();
    expect(document.body.textContent).not.toContain("Allocation");
    await act(async () => radio("hybrid").click());
    expect(document.body.textContent).toContain("Initial state");
    expect(document.body.textContent).toContain("Measurement");
    expect(document.body.textContent).not.toContain("Disabled stage");
    expect(document.body.textContent).toContain("Personal MicroLab allocation");
    expect(document.body.textContent).not.toContain("Search projects");
    expect(document.body.textContent).toContain("temporary working directory");
    expect(document.body.textContent).not.toContain("project scratch");
    expect(button("Apply").disabled).toBe(false);
    expect(mockQueue).toHaveBeenCalledTimes(1);
    expect(createReservation).not.toHaveBeenCalled();
    expect(updatePolicy).not.toHaveBeenCalled();
    await act(async () => button("Cancel").click());
    expect(document.body.textContent).toContain("Discard unsaved settings?");
    expect(close).not.toHaveBeenCalled();
    await act(async () => button("Keep editing").click());
    expect(radio("hybrid").checked).toBe(true);
    await act(async () => button("Cancel").click());
    await act(async () => button("Discard changes").click());
    expect(close).toHaveBeenCalledWith(false);
  });

  it("keeps Local as the launch route even when a shared runner is already available", async () => {
    const { updatePolicy, createReservation } = setup({ runners: [makeRunner()] });
    await mountDialog();

    expect(radio("local").checked).toBe(true);
    expect(updatePolicy).not.toHaveBeenCalled();
    expect(createReservation).not.toHaveBeenCalled();
    expect(mockRunners).toHaveBeenCalledWith(mockKernel.api.microLab, true);
  });

  it.each([
    ["engine", 15, true, "not qualified MPI for full studies"],
    ["study", 15, true, "not qualified MPI for full studies"],
    ["study", 0, false, "Solve gateway is disabled"],
    ["engine", 3, true, "up to 3 nodes"],
    ["engine", 0, true, "not enabled CPU MPI reservations"],
    ["wrong budget", 15, true, "could not confirm"],
  ] as const)("checks five nodes from %s with limit %i and gateway %s", async (source, limit, gateway, message) => {
    const { policy, updatePolicy, createReservation } = setup();
    if (source === "study") studyResources = {
      schema_version: "compute_resources.v1", target: { kind: "pool", id: "cpu-test" },
      parallelism: { kind: "distributed", ranks: 5, ranks_per_node: 1, threads_per_rank: 6, gpus_per_rank: 0 },
      ram: { reservation_bytes: 120 * 1024 ** 3 },
    };
    mockRemoteEngine.mockReturnValue({ ...mockRemoteEngine(), policy: {
      ...policy, pcss_defaults: source === "study" ? { ...policy.pcss_defaults }
        : { ...policy.pcss_defaults, partition: "standard",
        requested_device: "cpu", num_cpus: 6, memory_gb: 24,
        cpu_mpi: { nodes: 5, ranks_per_node: 1, fabric: "infiniband_required" } },
    } });
    mockQueue.mockResolvedValueOnce({ operation: "catalog", enabled: true, temporary_engine_protocol: 1,
      temporary_engine_partitions: ["standard"], partitions: ["standard"], projects: [{ id: 8, name: "Test" }],
      cpu_mpi_max_nodes: limit, cpu_mpi_box_solve_enabled: gateway });
    const sizing = { operation: "plan_cpu_mpi", mode: "pcss_per_compute", partition: "standard", project_id: null,
      max_workers: 1, num_gpus: 0, allocation: { nodes: 5, ranks_per_node: 1, threads_per_rank: 6,
        schema: "fullmag.microlab.cpu_mpi.v1", memory_mib_per_node: 24576, fabric: "infiniband_required" } };
    mockQueue.mockResolvedValueOnce({ ...sizing, can_submit: false, reasons: ["MPI_RUNTIME_UNQUALIFIED"],
      budget: { solver_cpus: 30, allocated_cpus: 50, concurrent_nodes: 5, ranks: 5, memory_mib: 122880,
        allocated_cpus_per_node: 10, slurm_cpus_per_task: source === "wrong budget" ? 6 : 10 } });
    await mountDialog();
    await act(async () => radio("pcss").click());
    expect(mockQueue).toHaveBeenLastCalledWith("session-handle", sizing, expect.any(AbortSignal));
    const text = document.body.textContent ?? "";
    expect(text.includes("30 solver CPUs · 50 allocated CPUs · 120 GiB total")).toBe(source !== "wrong budget");
    expect(text).toContain(message);
    expect(mockQueue.mock.calls.map(([, request]) => request.operation)).toEqual(["catalog", "plan_cpu_mpi"]);
    expect(button("Apply").disabled).toBe(true);
    expect(createReservation).not.toHaveBeenCalled();
    expect(updatePolicy).not.toHaveBeenCalled();
  });

  it.each([
    ["pcss_per_compute", false], ["pcss_reserved", false], ["pcss_runner", false],
    ["headless", true], ["remote-controlled", true], ["remote", true], ["pool", true],
  ] as const)("applies qualified %s MPI routing to ordinary Compute", async (mode, needsProject) => {
    singleRun = true;
    const { policy, updatePolicy, createReservation } = setup();
    mockRemoteEngine.mockReturnValue({ ...mockRemoteEngine(), policy: {
      ...policy, pcss_defaults: { ...policy.pcss_defaults, partition: "standard", requested_device: "cpu",
        num_cpus: 6, memory_gb: 24, project_id: needsProject ? 8 : undefined,
        cpu_mpi: { mode, nodes: 5, ranks_per_node: 1, fabric: "infiniband_required" } },
    } });
    mockQueue.mockImplementation(async (_handle, request) => {
      if (request.operation === "catalog") return {
        operation: "catalog", enabled: true, temporary_engine_protocol: 1,
        temporary_engine_partitions: ["standard"], partitions: ["standard"], projects: [{ id: 8, name: "Test" }],
        cpu_mpi_max_nodes: 15, cpu_mpi_box_solve_enabled: true,
        cpu_mpi_model_v2_enabled: true, cpu_mpi_study_enabled: true,
      };
      if (request.operation !== "plan_cpu_mpi") throw new Error("Unexpected operation");
      return { ...request, can_submit: false, reasons: ["MPI_RUNTIME_UNQUALIFIED"], budget: {
        ranks: 5, solver_cpus: 30, allocated_cpus: 50, allocated_cpus_per_node: 10,
        slurm_cpus_per_task: 10, memory_mib: 122880, concurrent_nodes: 5,
      } };
    });
    await mountDialog();
    await act(async () => radio("pcss").click());
    const select = [...document.querySelectorAll("label")].find(label =>
      label.textContent?.startsWith("MicroLab mode"))?.querySelector("select");
    expect(select?.value).toBe(mode);
    expect([...select!.options].map(option => option.value)).toHaveLength(7);
    expect(document.body.textContent?.includes("MicroLab project")).toBe(needsProject);
    expect(document.body.textContent).toContain("30 solver CPUs");
    expect(button("Apply").disabled).toBe(false);
    await act(async () => button("Apply").click());
    expect(updatePolicy).toHaveBeenCalledWith(expect.objectContaining({
      default_target: "pcss_per_compute",
      pcss_defaults: expect.objectContaining({ cpu_mpi: expect.objectContaining({ mode }),
        project_id: needsProject ? 8 : undefined }),
    }));
    expect(createReservation).not.toHaveBeenCalled();
    expect(mockQueue.mock.calls.filter(([, request]) => request.operation !== "catalog")
      .every(([, request]) => request.operation === "plan_cpu_mpi" && request.mode === mode)).toBe(true);
  });

  it("requires a project only for project-scoped MPI modes", async () => {
    const { policy, updatePolicy } = setup();
    mockRemoteEngine.mockReturnValue({ ...mockRemoteEngine(), policy: {
      ...policy, pcss_defaults: { ...policy.pcss_defaults, partition: "standard", requested_device: "cpu",
        num_cpus: 6, memory_gb: 24,
        cpu_mpi: { mode: "headless", nodes: 5, ranks_per_node: 1, fabric: "infiniband_required" } },
    } });
    await mountDialog();
    await act(async () => radio("pcss").click());
    expect(document.body.textContent).toContain("Select a MicroLab project");
    expect(button("Apply").disabled).toBe(true);
    await act(async () => button("Apply").click());
    expect(updatePolicy).not.toHaveBeenCalled();
    expect(mockQueue.mock.calls.map(([, request]) => request.operation)).toEqual(["catalog"]);
  });

  it("blocks unsupported multi-stage MPI studies before requesting resources", async () => {
    const { policy, updatePolicy } = setup();
    mockRemoteEngine.mockReturnValue({ ...mockRemoteEngine(), policy: {
      ...policy, pcss_defaults: { ...policy.pcss_defaults, partition: "standard", requested_device: "cpu",
        num_cpus: 6, memory_gb: 24,
        cpu_mpi: { mode: "pcss_per_compute", nodes: 5, ranks_per_node: 1, fabric: "infiniband_required" } },
    } });
    mockQueue.mockResolvedValue({ operation: "catalog", enabled: true, temporary_engine_protocol: 1,
      temporary_engine_partitions: ["standard"], partitions: ["standard"], projects: [],
      cpu_mpi_max_nodes: 15, cpu_mpi_box_solve_enabled: true,
      cpu_mpi_model_v2_enabled: true, cpu_mpi_study_enabled: true });
    await mountDialog();
    await act(async () => radio("pcss").click());
    expect(document.body.textContent).toContain("linear sequence of Run stages");
    expect(button("Apply").disabled).toBe(true);
    expect(mockQueue.mock.calls.map(([, request]) => request.operation)).toEqual(["catalog"]);
    expect(updatePolicy).not.toHaveBeenCalled();
  });

  it("clears the project when changing from a project mode to a personal MPI mode", async () => {
    linearRuns = true;
    const { policy, updatePolicy } = setup();
    mockRemoteEngine.mockReturnValue({ ...mockRemoteEngine(), policy: {
      ...policy, pcss_defaults: { ...policy.pcss_defaults, partition: "standard", requested_device: "cpu",
        num_cpus: 6, memory_gb: 24, project_id: 8,
        cpu_mpi: { mode: "headless", nodes: 5, ranks_per_node: 1, fabric: "infiniband_required" } },
    } });
    mockQueue.mockImplementation(async (_handle, request) => request.operation === "catalog" ? {
      operation: "catalog", enabled: true, temporary_engine_protocol: 1,
      temporary_engine_partitions: ["standard"], partitions: ["standard"], projects: [{ id: 8, name: "Test" }],
      cpu_mpi_max_nodes: 15, cpu_mpi_box_solve_enabled: true,
      cpu_mpi_model_v2_enabled: true, cpu_mpi_study_enabled: true,
    } : { ...request, can_submit: false, reasons: ["MPI_RUNTIME_UNQUALIFIED"], budget: {
      ranks: 5, solver_cpus: 30, allocated_cpus: 50, allocated_cpus_per_node: 10,
      slurm_cpus_per_task: 10, memory_mib: 122880, concurrent_nodes: 5,
    } });
    await mountDialog();
    await act(async () => radio("pcss").click());
    const select = [...document.querySelectorAll("label")].find(label =>
      label.textContent?.startsWith("MicroLab mode"))!.querySelector("select")!;
    await act(async () => {
      select.value = "pcss_per_compute";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(document.body.textContent).not.toContain("MicroLab project");
    expect(button("Apply").disabled).toBe(false);
    await act(async () => button("Apply").click());
    expect(updatePolicy).toHaveBeenCalledWith(expect.objectContaining({
      pcss_defaults: expect.objectContaining({ project_id: undefined,
        cpu_mpi: expect.objectContaining({ mode: "pcss_per_compute" }) }),
    }));
  });

  it("blocks an older MicroLab before a reservation but keeps Local usable", async () => {
    const { policy, updatePolicy, createReservation } = setup();
    mockRemoteEngine.mockReturnValue({ ...mockRemoteEngine(), policy: {
      ...policy, pcss_defaults: { ...policy.pcss_defaults, project_id: 8 },
    } });
    mockQueue.mockResolvedValue({ operation: "catalog", enabled: true,
      partitions: ["proxima", "standard"], projects: [{ id: 8, name: "Ångström" }] });
    await mountDialog();
    await act(async () => radio("pcss").click());
    expect(document.body.textContent).toContain("MicroLab needs an update");
    expect(button("Apply").disabled).toBe(true);
    expect(createReservation).not.toHaveBeenCalled();
    await act(async () => radio("local").click());
    expect(button("Apply").disabled).toBe(false);
    await act(async () => button("Apply").click());
    expect(updatePolicy).toHaveBeenCalledOnce();
  });

  it("keeps local work available when no image is verified for temporary jobs", async () => {
    setup();
    mockQueue.mockResolvedValue({ operation: "catalog", enabled: true, temporary_engine_protocol: 1,
      temporary_engine_partitions: [], partitions: ["standard"], projects: [{ id: 8, name: "Ångström" }] });
    await mountDialog();
    await act(async () => radio("pcss").click());
    expect(document.body.textContent).toContain("No MicroLab image has passed Compute Engine verification");
    expect(button("Apply").disabled).toBe(true);
    await act(async () => radio("local").click());
    expect(button("Apply").disabled).toBe(false);
  });

  it("blocks a saved GPU profile when only the CPU image passed the engine test", async () => {
    const { policy } = setup();
    mockRemoteEngine.mockReturnValue({ ...mockRemoteEngine(), policy: {
      ...policy, pcss_defaults: { ...policy.pcss_defaults, project_id: 8, partition: "proxima" },
    } });
    mockQueue.mockResolvedValue({ operation: "catalog", enabled: true, temporary_engine_protocol: 1,
      temporary_engine_partitions: ["standard"],
      partitions: ["proxima", "standard"], projects: [{ id: 8, name: "Ångström" }] });
    await mountDialog();
    await act(async () => radio("pcss").click());
    expect(document.querySelector<HTMLOptionElement>('option[value="proxima"]')?.disabled).toBe(true);
    expect(button("Apply").disabled).toBe(true);
    expect(document.body.textContent).toContain("Select an available MicroLab partition.");
  });

  it("blocks an open routing draft when the same session changes stages", async () => {
    const { policy, updatePolicy, createReservation } = setup();
    mockRemoteEngine.mockReturnValue({ ...mockRemoteEngine(), policy: {
      ...policy, pcss_defaults: { ...policy.pcss_defaults, project_id: 8 },
    } });
    await mountDialog();
    await act(async () => radio("hybrid").click());
    expect(button("Apply").disabled).toBe(false);
    measurementId = "replacement";
    await act(async () => {
      root?.render(<ComputeEngineDialog open={true} onOpenChange={close} />);
    });
    expect(document.body.textContent).toContain("The study, account or settings changed");
    expect(button("Apply").disabled).toBe(true);
    expect(updatePolicy).not.toHaveBeenCalled();
    expect(createReservation).not.toHaveBeenCalled();
  });

  it("preserves a valid saved project and applies CPU settings without allocating", async () => {
    const { policy, updatePolicy, createReservation } = setup();
    mockRemoteEngine.mockReturnValue({ ...mockRemoteEngine(), policy: {
      ...policy, pcss_defaults: { ...policy.pcss_defaults, project_id: 8 },
    } });
    await mountDialog();
    await act(async () => radio("hybrid").click());
    const select = document.querySelector<HTMLSelectElement>("select")!;
    await act(async () => {
      select.value = "standard";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await act(async () => button("Apply").click());
    expect(updatePolicy).toHaveBeenCalledWith(expect.objectContaining({
      stage_override_session_id: "session-1",
      stage_overrides: { one: "local", two: "pcss_per_compute" },
      pcss_defaults: expect.objectContaining({ project_id: 8, partition: "standard", requested_device: "cpu" }),
    }));
    expect(createReservation).not.toHaveBeenCalled();
    expect(close).toHaveBeenCalledWith(false);
  });

  it("enforces 10 CPU cores and 24 GB RAM for new PCSS allocations", async () => {
    const { policy } = setup();
    mockRemoteEngine.mockReturnValue({ ...mockRemoteEngine(), policy: {
      ...policy, pcss_defaults: { ...policy.pcss_defaults, project_id: 8 },
    } });
    await mountDialog();
    await act(async () => radio("pcss").click());

    const resources = document.querySelectorAll<HTMLInputElement>(".fm-ce__resources input[type=number]");
    const [cpuInput, memoryInput] = resources;
    expect(cpuInput).toMatchObject({ value: "10", min: "10" });
    expect(memoryInput).toMatchObject({ value: "24", min: "24" });
    const apply = [...document.querySelectorAll<HTMLButtonElement>("button")]
      .find(button => button.textContent?.startsWith("Apply"))!;
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;

    await act(async () => {
      setter.call(cpuInput, "9");
      cpuInput.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(apply.disabled).toBe(true);
    expect(document.body.textContent).toContain("at least 10 CPU cores");
    await act(async () => {
      setter.call(cpuInput, "10");
      cpuInput.dispatchEvent(new Event("input", { bubbles: true }));
      setter.call(memoryInput, "23");
      memoryInput.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(apply.disabled).toBe(true);
    expect(document.body.textContent).toContain("at least 24 GB RAM");
  });

  it("keeps a matching legacy reservation usable below the new minimum", async () => {
    const { policy } = setup();
    const oldPolicy = {
      ...policy,
      pcss_defaults: { ...policy.pcss_defaults, project_id: 8, num_cpus: 8, memory_gb: 16 },
    };
    mockRemoteEngine.mockReturnValue({ ...mockRemoteEngine(), policy: oldPolicy,
      reservations: [{
        ...oldPolicy.pcss_defaults,
        reservation_id: "legacy-reservation",
        status: "active",
        attached_workspace_project_id: "session-1",
        task_id: 101,
        created_at_ms: 100,
        expires_at_ms: null,
      }],
    });
    await mountDialog();
    await act(async () => radio("pcss").click());
    await act(async () => document.querySelectorAll<HTMLInputElement>(".fm-ce__allocation-toggle input")[1]!.click());

    const [cpuInput, memoryInput] = document.querySelectorAll<HTMLInputElement>(".fm-ce__resources input[type=number]");
    const apply = button("Apply");
    expect(cpuInput).toMatchObject({ value: "8", min: "8" });
    expect(memoryInput).toMatchObject({ value: "16", min: "16" });
    expect(document.body.textContent).toContain("Using reservation #101");
    expect(apply.disabled).toBe(false);
  });

  it("requires an explicit reservation action and submits a UUID only once", async () => {
    const { policy, createReservation } = setup();
    mockRemoteEngine.mockReturnValue({ ...mockRemoteEngine(), policy: {
      ...policy, pcss_defaults: { ...policy.pcss_defaults, project_id: 8 },
    } });
    await mountDialog();
    await act(async () => radio("pcss").click());
    await act(async () => document.querySelectorAll<HTMLInputElement>('.fm-ce__toggle input')[1].click());
    expect(createReservation).not.toHaveBeenCalled();
    await act(async () => {
      const reserve = button("Apply & reserve");
      reserve.click();
      reserve.click();
    });
    expect(createReservation).toHaveBeenCalledTimes(1);
    expect(createReservation).toHaveBeenCalledWith(expect.objectContaining({
      request_id: expect.stringMatching(/^[a-f0-9-]{36}$/),
      project_id: 8, workspace_project_id: "session-1", requested_device: "gpu",
    }));
  });

  it("lets a user retry an unconfirmed release without creating a replacement", async () => {
    const { policy, createReservation } = setup();
    const controlReservation = vi.fn().mockResolvedValue({ status: "released" });
    mockRemoteEngine.mockReturnValue({ ...mockRemoteEngine(), controlReservation, receivedAt: 1000,
      policy: { ...policy, pcss_defaults: { ...policy.pcss_defaults, project_id: 8 } },
      reservations: [{
        ...policy.pcss_defaults, project_id: 8, reservation_id: "r1", status: "releasing",
        attached_workspace_project_id: "session-1", task_id: 99, created_at_ms: 500,
        last_error: "PCSS health check returned HTTP 503.",
      }],
    });
    await mountDialog();
    await act(async () => radio("pcss").click());
    await act(async () => document.querySelectorAll<HTMLInputElement>('.fm-ce__toggle input')[1].click());
    expect(document.body.textContent).not.toContain("Apply & reserve");
    expect(document.body.textContent).toContain("MicroLab health check returned HTTP 503.");
    expect(document.body.textContent).not.toContain("PCSS");
    expect(button("Retry release").disabled).toBe(false);
    await act(async () => button("Retry release").click());
    await act(async () => button("Confirm release").click());
    expect(controlReservation).toHaveBeenCalledWith("r1", { action: "release" });
    expect(createReservation).not.toHaveBeenCalled();
  });

  it("does not interpret a blank idle time as disabling automatic release", async () => {
    const { policy, updatePolicy } = setup();
    mockRemoteEngine.mockReturnValue({ ...mockRemoteEngine(), policy: {
      ...policy, pcss_defaults: { ...policy.pcss_defaults, project_id: 8 },
    } });
    await mountDialog();
    await act(async () => radio("pcss").click());
    await act(async () => document.querySelectorAll<HTMLInputElement>('.fm-ce__toggle input')[1].click());
    const idle = document.querySelector<HTMLInputElement>('.fm-ce__advanced input[type=number]')!;
    const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    await act(async () => {
      set.call(idle, "");
      idle.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(button("Apply & reserve").disabled).toBe(true);
    await act(async () => radio("local").click());
    await act(async () => button("Apply").click());
    expect(updatePolicy).toHaveBeenCalledWith(expect.objectContaining({
      pcss_defaults: { ...policy.pcss_defaults, project_id: 8 },
    }));
  });

  it("selects the smallest compatible idle runner without reserving or moving a session", async () => {
    const idle = makeRunner({
      state: "ready", busy: false, active_execution_id: null, project_id: null,
      idle_since: "2026-12-17T12:01:00Z", remaining_seconds: 9000,
      configuration: { partition: "proxima", num_cpus: 12, memory_gb: 48, time_limit: "04:00:00", idle_seconds: 0 },
    });
    const { updatePolicy, createReservation } = setup({ runnerUpdatedAtMs: Date.now(), runners: [
      { ...idle, runner_id: "busy", busy: true },
      { ...idle, runner_id: "waiting", ready_count: 1 },
      { ...idle, runner_id: "project", project_id: 8 },
      { ...idle, runner_id: "small", configuration: { ...idle.configuration, memory_gb: 4 } },
      { ...idle, runner_id: "short", remaining_seconds: 120 },
      { ...idle, runner_id: "stale", heartbeat: "2026-12-17T11:00:00Z" },
      { ...idle, runner_id: "solver", lanes: ["fem:double"] },
      { ...idle, runner_id: "large", configuration: { ...idle.configuration, num_cpus: 32 } },
      idle,
    ] });
    await mountDialog();
    await act(async () => radio("pcss").click());
    await act(async () => document.querySelectorAll<HTMLInputElement>(".fm-ce__toggle input")[2].click());
    expect(document.body.textContent).toContain("Automatic selection");
    expect(updatePolicy).not.toHaveBeenCalled();
    await act(async () => button("Apply").click());
    expect(updatePolicy).toHaveBeenCalledWith(expect.objectContaining({ runner_id: idle.runner_id }));
    expect(createReservation).not.toHaveBeenCalled();
  });

  it("attaches an existing shared runner for this session without reserving another node", async () => {
    const runner = makeRunner();
    const { updatePolicy, createReservation } = setup({ runners: [runner] });
    await mountDialog();
    await act(async () => radio("pcss").click());

    const sharedTarget = [...document.querySelectorAll<HTMLLabelElement>(".fm-ce__toggle label")]
      .find(label => label.textContent?.includes("Shared runner"))?.querySelector("input");
    expect(sharedTarget).toBeDefined();
    await act(async () => sharedTarget?.click());
    const runnerSelect = document.querySelector<HTMLSelectElement>('select[name="shared-runner"]')!;
    await act(async () => {
      runnerSelect.value = runner.runner_id;
      runnerSelect.dispatchEvent(new Event("change", { bubbles: true }));
    });

    expect(document.body.textContent).toContain("Processing queued work");
    expect(document.body.textContent).toContain("0 waiting");
    expect(document.body.textContent).toContain("2 results to collect");
    expect(document.body.textContent).toContain("CPU");
    expect(document.body.textContent).toContain("FDM · Double");
    expect(document.body.textContent).not.toContain("fdm:double");
    expect(button("Apply").disabled).toBe(false);
    await act(async () => button("Apply").click());
    expect(updatePolicy).toHaveBeenCalledWith(expect.objectContaining({
      stage_override_session_id: "session-1",
      default_target: "pcss_runner",
      runner_id: "runner-a",
      pcss_defaults: expect.objectContaining({
        project_id: 8, partition: "standard", requested_device: "auto",
        num_cpus: 8, memory_gb: 32, per_compute_time_limit: "01:00:00",
      }),
    }));
    expect(createReservation).not.toHaveBeenCalled();
    expect(close).toHaveBeenCalledWith(false);
  });

  it("scopes a Local choice to this session while another session keeps its shared runner", async () => {
    const policy = createDefaultRemoteEnginePolicy(FALLBACK_STAGE_CATALOG);
    const runnerRoutes = Object.fromEntries(Object.keys(policy.stage_kind_routes).map(kind => [kind, "pcss_runner"]));
    const firstSessionPolicy = {
      ...policy,
      default_target: "pcss_runner" as const,
      stage_kind_routes: runnerRoutes,
      stage_override_session_id: "session-1",
      runner_id: "runner-a",
      pcss_defaults: { ...policy.pcss_defaults, project_id: 8 },
    };
    const otherSessionPolicy = {
      ...firstSessionPolicy,
      stage_override_session_id: "session-2",
      runner_id: "runner-b",
    };
    const otherSessionSnapshot = structuredClone(otherSessionPolicy);
    const { updatePolicy, createReservation } = setup({ sessionPolicies: {
      "session-1": firstSessionPolicy,
      "session-2": otherSessionPolicy,
    } });
    await mountDialog();

    expect(radio("pcss").checked).toBe(true);
    await act(async () => radio("local").click());
    expect(button("Apply").disabled).toBe(false);
    await act(async () => button("Apply").click());

    expect(updatePolicy).toHaveBeenCalledWith(expect.objectContaining({
      default_target: "local",
      stage_override_session_id: "session-1",
      stage_overrides: {},
      stage_kind_routes: expect.objectContaining({ run: "local", relax: "local" }),
    }));
    const savedPolicy = updatePolicy.mock.calls[0][0];
    expect(savedPolicy).not.toHaveProperty("runner_id");
    expect(savedPolicy).not.toHaveProperty("continue_run_id");
    expect(otherSessionPolicy).toEqual(otherSessionSnapshot);
    expect(createReservation).not.toHaveBeenCalled();
    expect(close).toHaveBeenCalledWith(false);
  });

  it("does not show an empty runner state before the first runner list completes", async () => {
    setup({ runnerUpdatedAtMs: null });
    await mountDialog();
    await act(async () => radio("pcss").click());
    const sharedTarget = [...document.querySelectorAll<HTMLLabelElement>(".fm-ce__toggle label")]
      .find(label => label.textContent?.includes("Shared runner"))?.querySelector("input");
    await act(async () => sharedTarget?.click());

    expect(document.body.textContent).toContain("Loading active shared runners");
    expect(document.body.textContent).not.toContain("No available shared runner");
  });

  it("requires a live Fullmag session before attaching a shared runner", async () => {
    const runner = makeRunner();
    const { updatePolicy, createReservation } = setup({ runners: [runner] });
    activeSessionId = null;
    await mountDialog();
    await act(async () => radio("pcss").click());
    const sharedTarget = [...document.querySelectorAll<HTMLLabelElement>(".fm-ce__toggle label")]
      .find(label => label.textContent?.includes("Shared runner"))?.querySelector("input");
    await act(async () => sharedTarget?.click());
    const runnerSelect = document.querySelector<HTMLSelectElement>('select[name="shared-runner"]')!;
    await act(async () => {
      runnerSelect.value = runner.runner_id;
      runnerSelect.dispatchEvent(new Event("change", { bubbles: true }));
    });

    expect(document.body.textContent).toContain("Open a Fullmag session before attaching a shared runner");
    expect(button("Apply").disabled).toBe(true);
    await act(async () => button("Apply").click());
    expect(updatePolicy).not.toHaveBeenCalled();
    expect(createReservation).not.toHaveBeenCalled();
  });

  it("shows the selected runner's exact shared image release and full SIF digest", async () => {
    const runner = makeRunner();
    setup({ runners: [runner] });
    await mountDialog();
    await act(async () => radio("pcss").click());
    const sharedTarget = [...document.querySelectorAll<HTMLLabelElement>(".fm-ce__toggle label")]
      .find(label => label.textContent?.includes("Shared runner"))?.querySelector("input");
    await act(async () => sharedTarget?.click());
    const runnerSelect = document.querySelector<HTMLSelectElement>('select[name="shared-runner"]')!;
    await act(async () => {
      runnerSelect.value = runner.runner_id;
      runnerSelect.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(document.body.textContent).toContain("Shared Engine image");
    expect(document.body.textContent).toContain(runner.release);
    expect(document.body.textContent).toContain(runner.sif_sha256);
    expect(document.body.textContent).toContain("5024469635cc");
    expect(button("Apply").disabled).toBe(false);
  });

  it("blocks attaching to a runner when MicroLab did not report its full image pin", async () => {
    const { updatePolicy } = setup({ runners: [makeRunner({ sif_sha256: "broken" })] });
    await mountDialog();
    await act(async () => radio("pcss").click());
    const sharedTarget = [...document.querySelectorAll<HTMLLabelElement>(".fm-ce__toggle label")]
      .find(label => label.textContent?.includes("Shared runner"))?.querySelector("input");
    await act(async () => sharedTarget?.click());
    const runnerSelect = document.querySelector<HTMLSelectElement>('select[name="shared-runner"]')!;
    await act(async () => {
      runnerSelect.value = "runner-a";
      runnerSelect.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(document.body.textContent).toContain("did not confirm the active Shared Engine release");
    expect(button("Apply").disabled).toBe(true);
    await act(async () => button("Apply").click());
    expect(updatePolicy).not.toHaveBeenCalled();
  });

  it("offers continuation only for a completed run on this session and selected runner", async () => {
    const runs = [
      { run_id: "same-session", name: "Same session", status: "completed", workspace_project_id: "session-1", runner_id: "runner-a", updated_at_ms: 10 },
      { run_id: "other-session", name: "Other session", status: "completed", workspace_project_id: "session-2", runner_id: "runner-a", updated_at_ms: 20 },
      { run_id: "other-runner", name: "Other runner", status: "completed", workspace_project_id: "session-1", runner_id: "runner-b", updated_at_ms: 30 },
    ];
    const { updatePolicy } = setup({ runners: [makeRunner()], runs });
    await mountDialog();
    await act(async () => radio("pcss").click());
    const sharedTarget = [...document.querySelectorAll<HTMLLabelElement>(".fm-ce__toggle label")]
      .find(label => label.textContent?.includes("Shared runner"))?.querySelector("input");
    await act(async () => sharedTarget?.click());
    const runnerSelect = document.querySelector<HTMLSelectElement>('select[name="shared-runner"]')!;
    await act(async () => {
      runnerSelect.value = "runner-a";
      runnerSelect.dispatchEvent(new Event("change", { bubbles: true }));
    });

    const continuation = document.querySelector<HTMLSelectElement>(".fm-ce__continuation select")!;
    expect([...continuation.options].map(option => option.value)).toEqual(["", "same-session"]);
    await act(async () => {
      continuation.value = "same-session";
      continuation.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await act(async () => button("Apply").click());
    expect(updatePolicy).toHaveBeenCalledWith(expect.objectContaining({
      continue_run_id: "same-session",
      runner_id: "runner-a",
      stage_override_session_id: "session-1",
    }));
  });

  it("blocks routing and directs a locked session back to MicroLab settings", async () => {
    setup({ locked_sessions: ["session-1"] });
    await mountDialog();
    expect(document.body.textContent).toContain("belongs to another or signed-out account");
    expect(radio("local").matches(":disabled")).toBe(true);
    const routingGroup = radio("local").closest("fieldset");
    const reasonId = routingGroup?.getAttribute("aria-describedby");
    expect(reasonId).toBeTruthy();
    expect(document.getElementById(reasonId!)?.textContent).toContain("belongs to another or signed-out account");
    expect(button("Apply").disabled).toBe(true);
    await act(async () => button("Open settings").click());
    expect(navigateHome).toHaveBeenCalledWith("settings");
  });
});
