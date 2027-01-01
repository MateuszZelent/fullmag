// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

import type {
  MicroLabPoolDetail,
  MicroLabPoolSummary,
  StudySweepDagRunResponse,
} from "@/kernel/api/apiTypes";
import { MicroLabPoolMonitor } from "@/modules/start/sections/MicroLabPoolMonitor";
import { buildAddStudyPipelineSweepMergePatch } from "@/shared/domain/study/sweepLoopPipelinePatch";

import { ComputeEngineDialog } from "./ComputeEngineDialog";
import {
  createDefaultRemoteEnginePolicy,
  FALLBACK_STAGE_CATALOG,
  isValidSlurmTimeLimit,
} from "./computeEngineModel";

let activeScene: Record<string, unknown> = {};
let activeSessionId: string | null = "session-sweep-1";
const mockRemoteEngine = vi.fn();
const mockRunners = vi.fn();
const mockQueue = vi.fn();
const mockPlanStudySweep = vi.fn();
const mockLaunchStudySweep = vi.fn();
const mockGetStudySweepRun = vi.fn();
const mockRetryStudySweepCases = vi.fn();
const mockCancelStudySweepRun = vi.fn();
const mockFmrMapResource = vi.fn((..._args: unknown[]) => ({ data: null, error: null }));

const mockKernel = {
  resources: { getRevision: () => null, subscribe: () => () => undefined },
  api: {
    microLab: {
      queue: mockQueue,
      planStudySweep: mockPlanStudySweep,
      launchStudySweep: mockLaunchStudySweep,
      getStudySweepRun: mockGetStudySweepRun,
      retryStudySweepCases: mockRetryStudySweepCases,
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
  useSceneResource: () => ({ data: activeScene }),
  useMeshSharedDomainManifestResource: () => ({ data: null }),
}));

vi.mock("@/kernel/resources/useSessionStatus", () => ({
  useSessionResourceIdentity: () => (activeSessionId ? { sessionId: activeSessionId } : null),
}));

vi.mock("@/kernel/resources/useStudySweepFmrMapResource", () => ({
  useStudySweepFmrMapResource: (...args: unknown[]) => mockFmrMapResource(...args),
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

function makeSweepScene(options: {
  readonly policyKind: "independent" | "continuation" | "pipelined_continuation";
  readonly count?: number;
  readonly maxWorkers?: number;
  readonly revision?: number;
}): Record<string, unknown> {
  const count = options.count ?? 30;
  const valuesSi = Array.from({ length: count }, (_, idx) => 7957.747154594767 * (idx + 1));
  const statePolicy =
    options.policyKind === "independent"
      ? { kind: "independent", seed: { kind: "authored_initial_state" } }
      : options.policyKind === "continuation"
        ? {
            kind: "continuation",
            carry_ports: [
              {
                from_stage_id: "eq",
                from_port: "final_state",
                to_stage_id: "eq",
                to_port: "initial_state",
              },
            ],
          }
        : {
            kind: "pipelined_continuation",
            carry_ports: [
              {
                from_stage_id: "eq",
                from_port: "final_state",
                to_stage_id: "eq",
                to_port: "initial_state",
              },
            ],
            sequential_prefix_until_stage_id: "eq",
          };

  const children =
    options.policyKind === "continuation"
      ? [
          {
            node_kind: "primitive",
            id: "set_field",
            label: "Set External Field",
            enabled: true,
            stage_kind: "set_field",
            payload: { h_ext_a_per_m_expr: ["$sw.B_ext_x", 0, 0] },
          },
          {
            node_kind: "primitive",
            id: "eq",
            label: "Relax Equilibrium",
            enabled: true,
            stage_kind: "relax",
            payload: {},
          },
        ]
      : [
          {
            node_kind: "primitive",
            id: "set_field",
            label: "Set External Field",
            enabled: true,
            stage_kind: "set_field",
            payload: { h_ext_a_per_m_expr: ["$sw.B_ext_x", 0, 0] },
          },
          {
            node_kind: "primitive",
            id: "eq",
            label: "Relax Equilibrium",
            enabled: true,
            stage_kind: "relax",
            payload: {},
          },
          {
            node_kind: "primitive",
            id: "eigen",
            label: "Eigenmodes",
            enabled: true,
            stage_kind: "eigenmodes",
            payload: { count: 12 },
          },
        ];

  return {
    revision: options.revision ?? 14,
    study: {
      requested_backend: "fem",
      requested_device: "gpu",
      requested_precision: "double",
      study_pipeline: {
        version: "study_pipeline.v3",
        nodes: [
          {
            node_kind: "sweep",
            id: "sweep_bias_field",
            label: "Bias Field B_x [10 -> 300 mT]",
            enabled: true,
            axes: [
              {
                name: "B_ext_x",
                target_path: "interactions.zeeman.field_a_per_m[0]",
                generator: {
                  kind: "linspace",
                  start_si: valuesSi[0]!,
                  stop_si: valuesSi[valuesSi.length - 1]!,
                  count,
                },
                si_unit: "A/m",
                display_unit: "mT",
                values_si: valuesSi,
              },
            ],
            combinator: "product",
            state_policy: statePolicy,
            invalidation_scope: "equilibrium_fixed_mesh",
            field_retention: {
              policy: "top_modes",
              top_k: 6,
              store_equilibrium_m: true,
            },
            compute_routing: {
              default: "pcss_per_compute",
              max_workers: options.maxWorkers ?? 20,
            },
            children,
          },
        ],
      },
    },
  };
}

function makePoolDetail(overrides: Partial<MicroLabPoolDetail> = {}): MicroLabPoolDetail {
  return {
    pool_id: "pool-sweep-123",
    name: "sweep-sweep_bias_field",
    status: "failed",
    project_id: 8,
    partition: "proxima",
    requested_device: "gpu",
    failure_policy: "continue_independent",
    max_workers: 20,
    num_cpus: 8,
    memory_gb: 32,
    time_limit: "02:00:00",
    total_tasks: 30,
    completed_tasks: 28,
    running_tasks: 0,
    failed_tasks: 2,
    queued_tasks: 0,
    output_directory: "/user-data/pools/pool-sweep-123",
    workers: [],
    shards: [
      {
        shard_id: "case_0000::eq",
        label: "Bias Field :: case_0000 (eq)",
        status: "completed",
        attempts: 1,
        output_files: [],
      },
      {
        shard_id: "case_0014::eigen",
        label: "Bias Field :: case_0014 (eigen)",
        status: "failed",
        attempts: 1,
        output_files: [],
        error_summary: "OUT_OF_MEMORY",
      },
    ],
    created_at_ms: 1_700_000_000_000,
    updated_at_ms: 1_700_000_020_000,
    ...overrides,
  };
}

describe("ComputeEngineDialog parametric study sweep PCSS pool integration", () => {
  let root: Root | null = null;
  let container: HTMLDivElement | null = null;

  afterEach(async () => {
    sessionStorage.clear();
    activeScene = {};
    activeSessionId = "session-sweep-1";
    mockPlanStudySweep.mockReset();
    mockLaunchStudySweep.mockReset();
    mockGetStudySweepRun.mockReset();
    mockRetryStudySweepCases.mockReset();
    mockCancelStudySweepRun.mockReset();
    mockFmrMapResource.mockClear();
    mockQueue.mockReset();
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

  function setupEngine(resources: { readonly numCpus?: number; readonly memoryGb?: number } = {}) {
    mockRunners.mockReturnValue({
      items: [],
      details: {},
      logs: {},
      readiness: null,
      loading: false,
      submitting: false,
      updatedAtMs: 1000,
      error: null,
      refresh: vi.fn(),
      loadDetail: vi.fn(),
      loadLog: vi.fn(),
      checkReadiness: vi.fn(),
      reserve: vi.fn(),
      control: vi.fn(),
    });
    const policy = createDefaultRemoteEnginePolicy(FALLBACK_STAGE_CATALOG);
    const configuredPolicy = {
      ...policy,
      pcss_defaults: {
        ...policy.pcss_defaults,
        project_id: 8,
        partition: "proxima" as const,
        requested_device: "gpu" as const,
        num_cpus: resources.numCpus ?? 8,
        memory_gb: resources.memoryGb ?? 32,
        per_compute_time_limit: "02:00:00",
        pool_max_workers: 20,
      },
    };
    mockQueue.mockResolvedValue({
      operation: "catalog",
      enabled: true,
      temporary_engine_protocol: 1,
      temporary_engine_partitions: ["proxima", "standard", "proxima-cpu"],
      partitions: ["proxima", "standard", "proxima-cpu"],
      projects: [{ id: 8, name: "Ångström" }],
    });
    mockRemoteEngine.mockReturnValue({
      microLabEnabled: true,
      sessionHandle: "microlab-handle-1",
      signedIn: true,
      reservations: [],
      runs: [],
      updatePolicy: vi.fn().mockResolvedValue({}),
      policy: configuredPolicy,
      createReservation: vi.fn().mockResolvedValue({ task_id: 1 }),
      planStudySweep: mockPlanStudySweep,
      launchStudySweep: mockLaunchStudySweep,
      getStudySweepRun: mockGetStudySweepRun,
      retryStudySweepCases: mockRetryStudySweepCases,
      cancelStudySweepRun: mockCancelStudySweepRun,
      getStudySweepFmrMap: vi.fn(),
      state: {
        policy: configuredPolicy,
        session_policies: {},
        locked_sessions: [],
        auth_preflight: { signed_in: true },
        runs: [],
      },
    });
  }

  it("raises saved defaults to the Fullmag minimum for new sweep allocations", async () => {
    activeScene = makeSweepScene({ policyKind: "independent", count: 4, maxWorkers: 2 });
    setupEngine({ numCpus: 8, memoryGb: 16 });
    await mountDialog();

    const cpuInput = document.querySelector<HTMLInputElement>('input[aria-label="Sweep CPUs per worker"]')!;
    const ramInput = document.querySelector<HTMLInputElement>('input[aria-label="Sweep RAM per worker"]')!;
    expect(cpuInput).toMatchObject({ value: "10", min: "10" });
    expect(ramInput).toMatchObject({ value: "24", min: "24" });

    await act(async () => findButtonByText("Run Pilot (#0)").click());
    expect(mockLaunchStudySweep).toHaveBeenCalledWith(expect.objectContaining({
      num_cpus: 10,
      memory_gb: 24,
    }));
  });

  async function mountDialog() {
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    await act(async () => {
      root?.render(
        <ComputeEngineDialog
          open={true}
          onOpenChange={vi.fn()}
          onNavigateToHomeSection={vi.fn()}
        />,
      );
    });
  }

  it("warns about unknown FMR mesh size and blocks a plan without frequency bands", async () => {
    vi.useFakeTimers();
    try {
      const preset = buildAddStudyPipelineSweepMergePatch(14, { study: { stages: [] } }, "fmr");
      activeScene = { revision: 14, study: preset.request.merge_patch.study };
      setupEngine();
      mockPlanStudySweep.mockResolvedValue({ sweep_node_id: preset.sweepId, fmr_frequency_bands: [] });
      await mountDialog();
      expect(document.body.textContent).toContain("Mesh size is unknown");
      await act(async () => { await vi.advanceTimersByTimeAsync(200); });
      expect(document.body.textContent).toContain("The server did not produce FMR frequency bands");
      expect(findButtonByText("Launch Sweep Pool").disabled).toBe(true);
      expect(findButtonByText("Run Pilot (#0)").disabled).toBe(true);
      expect(mockLaunchStudySweep).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it("allows an FMR plan without a mesh estimate after warning", async () => {
    vi.useFakeTimers();
    try {
      const preset = buildAddStudyPipelineSweepMergePatch(14, { study: { stages: [] } }, "fmr");
      activeScene = { revision: 14, study: preset.request.merge_patch.study };
      setupEngine();
      mockPlanStudySweep.mockResolvedValue({
        sweep_node_id: preset.sweepId,
        fmr_frequency_bands: [{ start_index: 0, end_index_exclusive: 151, total_count: 301, first_hz: 1e9, last_hz: 2.5e9 }],
      });
      await mountDialog();
      await act(async () => { await vi.advanceTimersByTimeAsync(200); });
      expect(document.body.textContent).toContain("Mesh size is unknown");
      const bandSize = document.querySelector<HTMLInputElement>('input[max="252"]');
      const hint = document.getElementById(bandSize?.getAttribute("aria-describedby") ?? "");
      expect(hint?.textContent).toContain("weak peaks");
      expect(hint?.textContent).toContain("solver tolerance");
      expect(mockLaunchStudySweep).not.toHaveBeenCalled();
      expect(findButtonByText("Launch Sweep Pool").disabled).toBe(false);
      expect(mockPlanStudySweep).toHaveBeenCalledTimes(1);
      expect(mockPlanStudySweep.mock.calls[0][0].fmr_mesh_nodes).toBeUndefined();
      await act(async () => findButtonByText("8 bands").click());
      await act(async () => { await vi.advanceTimersByTimeAsync(200); });
      expect(mockPlanStudySweep.mock.calls.at(-1)?.[0].fmr_max_band_size).toBe(38);
    } finally {
      vi.useRealTimers();
    }
  });

  it("keeps polling for delayed FMR release without resubmitting cancellation", async () => {
    vi.useFakeTimers();
    try {
      activeScene = makeSweepScene({ policyKind: "independent", count: 2 });
      setupEngine();
      const pool = makePoolDetail({
        status: "completed", total_tasks: 1, completed_tasks: 1, failed_tasks: 0,
        workers: [{ slot: 0, task_id: 42, status: "release_unconfirmed" }],
        shards: [{ shard_id: "one", label: "RF", status: "completed",
          worker_task_id: 42, elapsed_ms: 42000, attempts: 1, output_files: [] }],
      });
      const run = { pool_id: "auto-release", pool,
        plan: { sweep_node_id: "sweep_bias_field", fmr_frequency_bands: [{ start_index: 0 }] } };
      mockLaunchStudySweep.mockResolvedValue(run);
      mockGetStudySweepRun.mockResolvedValue({
        ...run, pool: { ...pool, workers: [{ slot: 0, task_id: 42, status: "released" }] },
      });
      await mountDialog();
      await act(async () => findButtonByText("Launch Sweep Pool").click());
      expect(document.body.textContent).toContain("Task 42");
      expect(document.body.textContent).toContain("1 completed");
      expect(document.body.textContent).toContain("42s");
      expect(document.body.textContent).toContain("Waiting for MicroLab");
      await act(async () => { await vi.advanceTimersByTimeAsync(15000); });
      expect(document.body.textContent).toContain("All workers released");
      await act(async () => { await vi.advanceTimersByTimeAsync(30000); });
      expect(mockGetStudySweepRun).toHaveBeenCalledTimes(1);
      expect(mockCancelStudySweepRun).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it("drains a cancelled FMR pool, retries release explicitly, then allows missing shards to retry", async () => {
    vi.useFakeTimers();
    try {
      activeScene = makeSweepScene({ policyKind: "independent", count: 2 });
      setupEngine();
      const pool = makePoolDetail({
        status: "cancelled", total_tasks: 2, completed_tasks: 0, failed_tasks: 0,
        workers: [{ slot: 0, task_id: 42, status: "running" }],
        shards: [
          { shard_id: "case_0000::rf", label: "RF", status: "cancelled", attempts: 0, output_files: [] },
          { shard_id: "case_0001::rf", label: "RF", status: "cancelled", attempts: 0, output_files: [] },
        ],
      });
      const run = {
        pool_id: "fmr-draining", pool,
        plan: { sweep_node_id: "sweep_bias_field", fmr_frequency_bands: [{ start_index: 0 }] },
      };
      mockLaunchStudySweep.mockResolvedValue(run);
      mockGetStudySweepRun.mockResolvedValue({
        ...run, pool: { ...pool, workers: [{ slot: 0, task_id: 42, status: "release_unconfirmed" }] },
      });
      mockCancelStudySweepRun.mockResolvedValue({
        ...run, pool: { ...pool, workers: [{ slot: 0, task_id: 42, status: "released" }] },
      });
      await mountDialog();
      await act(async () => findButtonByText("Launch Sweep Pool").click());
      expect(mockFmrMapResource).toHaveBeenLastCalledWith("fmr-draining", 0, false, expect.any(Function));
      expect(findButtonByText("Retry missing shards (2)").disabled).toBe(true);
      await act(async () => { await vi.advanceTimersByTimeAsync(3500); });
      expect(mockGetStudySweepRun).toHaveBeenCalledTimes(1);
      expect(document.body.textContent).toContain("Worker release is unconfirmed");
      await act(async () => { await vi.advanceTimersByTimeAsync(14000); });
      expect(mockGetStudySweepRun).toHaveBeenCalledTimes(1);
      expect(mockCancelStudySweepRun).not.toHaveBeenCalled();
      await act(async () => findButtonByText("Retry cancellation").click());
      expect(mockCancelStudySweepRun).toHaveBeenCalledWith("fmr-draining");
      expect(findButtonByText("Retry missing shards (2)").disabled).toBe(false);
      await act(async () => findButtonByText("Retry missing shards (2)").click());
      expect(mockRetryStudySweepCases).toHaveBeenCalledWith("fmr-draining", expect.objectContaining({ max_workers: expect.any(Number) }));
      expect(mockRetryStudySweepCases.mock.calls[0][1].case_ids).toBeUndefined();
    } finally {
      vi.useRealTimers();
    }
  });

  it("shows task IDs instead of offering cancellation for a recovered FMR snapshot", async () => {
    vi.useFakeTimers();
    try {
      activeScene = makeSweepScene({ policyKind: "independent", count: 2, revision: 19 });
      setupEngine();
      const key = 'fullmag:study-sweep-pool:["session-sweep-1",19,"sweep_bias_field"]';
      sessionStorage.setItem(key, JSON.stringify({ id: "stored-fmr", local: false }));
      mockGetStudySweepRun.mockResolvedValue({
        pool_id: "stored-fmr",
        plan: { sweep_node_id: "sweep_bias_field", fmr_frequency_bands: [{ start_index: 0 }] },
        pool: makePoolDetail({
          status: "cancelled", total_tasks: 1, completed_tasks: 0, failed_tasks: 0,
          workers: [
            { slot: 0, task_id: 225, status: "release_reconciliation_required" },
            { slot: 1, task_id: 683, status: "released" },
          ],
        }),
      });
      await mountDialog();
      expect(document.body.textContent).toContain("Check MicroLab task 225");
      expect(document.body.textContent).not.toContain("Check MicroLab task 683");
      expect(document.body.textContent).not.toContain("Retry cancellation");
      expect(document.body.textContent).not.toContain("Waiting for shards");
      expect(findButtonByText("Launch Sweep Pool").disabled).toBe(true);
      await act(async () => { await vi.advanceTimersByTimeAsync(14000); });
      expect(mockGetStudySweepRun).toHaveBeenCalledTimes(1);
      expect(mockCancelStudySweepRun).not.toHaveBeenCalled();
      expect(mockRetryStudySweepCases).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it("requires manual reconciliation for unconfirmed FMR submission", async () => {
    vi.useFakeTimers();
    try {
      activeScene = makeSweepScene({ policyKind: "independent", count: 2 });
      setupEngine();
      const pool = makePoolDetail({
        status: "provisioning", total_tasks: 1, completed_tasks: 0, failed_tasks: 0,
        workers: [{ slot: 0, status: "submission_unconfirmed" }],
      });
      const run = {
        pool_id: "fmr-unconfirmed", pool,
        plan: { sweep_node_id: "sweep_bias_field", fmr_frequency_bands: [{ start_index: 0 }] },
      };
      mockLaunchStudySweep.mockResolvedValue(run);
      mockGetStudySweepRun.mockResolvedValue(run);
      await mountDialog();
      await act(async () => findButtonByText("Launch Sweep Pool").click());
      expect(document.body.textContent).toContain("Reconcile the task with the queue");
      expect(findButtonByText("Launch Sweep Pool").disabled).toBe(true);
      expect(findButtonByText("Run Pilot (#0)").disabled).toBe(true);
      expect([...document.querySelectorAll("button")].some(b => b.textContent?.includes("Retry cancellation"))).toBe(false);
      expect([...document.querySelectorAll("button")].some(b => b.textContent?.includes("Retry missing shards"))).toBe(false);
      expect(mockFmrMapResource).toHaveBeenLastCalledWith(null, 0, false, expect.any(Function));
      await act(async () => { await vi.advanceTimersByTimeAsync(14000); });
      expect(mockGetStudySweepRun).not.toHaveBeenCalled();
      expect(mockCancelStudySweepRun).not.toHaveBeenCalled();
      await act(async () => findButtonByText("Refresh status").click());
      expect(mockGetStudySweepRun).toHaveBeenCalledWith("fmr-unconfirmed");
      expect(mockRetryStudySweepCases).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it("offers a local sweep without account controls or remote requests when MicroLab is disabled", async () => {
    activeScene = makeSweepScene({ policyKind: "independent", count: 2 });
    setupEngine();
    const engine = mockRemoteEngine();
    engine.microLabEnabled = false;
    await mountDialog();
    const location = document.querySelector<HTMLSelectElement>('select[aria-label="Sweep execution location"]');
    expect(location?.value).toBe("local");
    expect(location?.querySelector<HTMLOptionElement>('option[value="pcss"]')?.disabled).toBe(true);
    expect(document.querySelector('input[value="hybrid"]')).toBeNull();
    expect(mockQueue).not.toHaveBeenCalled();
    await act(async () => findButtonByText("Launch Sweep Pool").click());
    expect(mockLaunchStudySweep).toHaveBeenCalledWith(expect.objectContaining({ local: true, project_id: 0 }));
    expect(engine.createReservation).not.toHaveBeenCalled();
    expect(mockQueue).not.toHaveBeenCalled();
  });

  it("plans a local pool without a MicroLab sign-in", async () => {
    activeScene = makeSweepScene({ policyKind: "independent", count: 2 });
    setupEngine();
    const engine = mockRemoteEngine();
    engine.signedIn = false;
    engine.state.auth_preflight.signed_in = false;
    await mountDialog();
    const select = document.querySelector<HTMLSelectElement>('select[aria-label="Sweep execution location"]')!;
    const setter = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value")?.set;
    await act(async () => {
      setter?.call(select, "local");
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(document.querySelector('input[aria-label="Sweep CPUs per worker"]')).toBeNull();
    await act(async () => findButtonByText("Launch Sweep Pool").click());
    expect(mockLaunchStudySweep).toHaveBeenCalledWith(expect.objectContaining({
      local: true, project_id: 0, partition: "proxima", requested_device: "gpu",
    }));
  });

  it("shows output paths and cancels an active pool", async () => {
    activeScene = makeSweepScene({ policyKind: "independent", count: 2 });
    setupEngine();
    const run = {
      pool_id: "pool-active", plan: { sweep_node_id: "sweep_bias_field" },
      pool: makePoolDetail({ pool_id: "pool-active", status: "running" }),
      fmr_map_directory: "fmr-abc.zarr",
    };
    mockLaunchStudySweep.mockResolvedValueOnce(run);
    mockCancelStudySweepRun.mockResolvedValueOnce({ ...run, pool: { ...run.pool, status: "cancelled" } });
    await mountDialog();
    await act(async () => findButtonByText("Launch Sweep Pool").click());
    expect(document.body.textContent).toContain(run.pool.output_directory);
    expect(document.body.textContent).toContain("fmr-abc.zarr");
    await act(async () => findButtonByText("Cancel pool").click());
    expect(mockCancelStudySweepRun).toHaveBeenCalledWith("pool-active");
    expect(document.body.textContent).toContain("cancelled");
  });

  it("keeps a running pool reachable and prevents another launch or resume", async () => {
    activeScene = makeSweepScene({ policyKind: "independent", count: 2 });
    setupEngine();
    const run = {
      pool_id: "running-pool", plan: { sweep_node_id: "sweep_bias_field" },
      pool: makePoolDetail({ status: "running" }),
    };
    mockLaunchStudySweep.mockResolvedValue(run);
    await mountDialog();
    await act(async () => findButtonByText("Launch Sweep Pool").click());
    expect(findButtonByText("Launch Sweep Pool").disabled).toBe(true);
    expect(findButtonByText("Run Pilot (#0)").disabled).toBe(true);
    expect(findButtonByText("Resume").disabled).toBe(true);
    expect(document.body.textContent).toContain("running-pool");
  });

  it("labels manually opened pools as historical and preserves the current reference", async () => {
    activeScene = makeSweepScene({ policyKind: "independent", count: 2, revision: 14 });
    setupEngine();
    const current = {
      pool_id: "current-pool", plan: { sweep_node_id: "sweep_bias_field" },
      pool: makePoolDetail({ status: "completed" }),
    };
    const historical = {
      pool_id: "historical-pool", plan: { sweep_node_id: "another-sweep" },
      pool: makePoolDetail({ status: "running" }),
    };
    mockLaunchStudySweep.mockResolvedValue(current);
    mockGetStudySweepRun.mockResolvedValue(historical);
    mockCancelStudySweepRun.mockResolvedValue({ ...historical, pool: { ...historical.pool, status: "cancelled" } });
    await mountDialog();
    await act(async () => findButtonByText("Launch Sweep Pool").click());
    const key = 'fullmag:study-sweep-pool:["session-sweep-1",14,"sweep_bias_field"]';
    expect(JSON.parse(sessionStorage.getItem(key)!)).toMatchObject({ id: "current-pool", local: false });
    const input = document.querySelector<HTMLInputElement>('input[placeholder="Pool ID"]')!;
    const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
    await act(async () => {
      setValue?.call(input, "historical-pool");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => findButtonByText("Resume").click());
    expect(document.body.textContent).toContain("Historical pool");
    expect(document.body.textContent).toContain("historical-pool");
    expect(JSON.parse(sessionStorage.getItem(key)!)).toMatchObject({ id: "current-pool" });
    expect(findButtonByText("Launch Sweep Pool").disabled).toBe(true);
    await act(async () => findButtonByText("Cancel pool").click());
    expect(mockCancelStudySweepRun).toHaveBeenCalledWith("historical-pool");
  });

  it("blocks launch during automatic restoration and remembers a retry under the pinned revision", async () => {
    activeScene = makeSweepScene({ policyKind: "independent", count: 2, revision: 19 });
    setupEngine();
    const key = 'fullmag:study-sweep-pool:["session-sweep-1",19,"sweep_bias_field"]';
    sessionStorage.setItem(key, JSON.stringify({ id: "old-pool", local: false }));
    let finishRestore: (value: unknown) => void = () => undefined;
    mockGetStudySweepRun.mockReturnValue(new Promise(resolve => { finishRestore = resolve; }));
    const failed = {
      pool_id: "old-pool", plan: { sweep_node_id: "sweep_bias_field" },
      pool: makePoolDetail({ status: "failed", failed_tasks: 1 }),
    };
    mockRetryStudySweepCases.mockResolvedValue({ ...failed, pool_id: "retry-pool" });
    await mountDialog();
    expect(findButtonByText("Launch Sweep Pool").disabled).toBe(true);
    await act(async () => finishRestore(failed));
    await act(async () => findButtonByText("Retry Failed Cases").click());
    expect(JSON.parse(sessionStorage.getItem(key)!)).toMatchObject({ id: "retry-pool", local: false });
    expect(sessionStorage.getItem("fullmag:fmr-pool:session-sweep-1:sweep_bias_field")).toBeNull();
  });

  it("restores a historical pointer as historical without using it as the current result", async () => {
    activeScene = makeSweepScene({ policyKind: "independent", count: 2, revision: 23 });
    setupEngine();
    const key = 'fullmag:study-sweep-pool:["session-sweep-1",23,"sweep_bias_field"]';
    sessionStorage.setItem(key, JSON.stringify({ id: "current-pool", local: false }));
    sessionStorage.setItem(key + ":historical", JSON.stringify({ id: "other-pool", local: true }));
    mockGetStudySweepRun.mockResolvedValue({
      pool_id: "other-pool", plan: { sweep_node_id: "other-sweep" },
      pool: makePoolDetail({ status: "running" }),
    });
    await mountDialog();
    expect(mockGetStudySweepRun).toHaveBeenCalledWith("other-pool", expect.any(AbortSignal), true);
    expect(document.body.textContent).toContain("Historical pool");
    expect(findButtonByText("Launch Sweep Pool").disabled).toBe(true);
    expect(JSON.parse(sessionStorage.getItem(key)!)).toMatchObject({ id: "current-pool" });
    await act(async () => findButtonByText("Cancel pool").click());
    expect(mockCancelStudySweepRun).toHaveBeenCalledWith("other-pool", true);
  });

  it("can return to the pinned run if a historical pool can no longer be loaded", async () => {
    activeScene = makeSweepScene({ policyKind: "independent", count: 2, revision: 23 });
    setupEngine();
    const key = 'fullmag:study-sweep-pool:["session-sweep-1",23,"sweep_bias_field"]';
    sessionStorage.setItem(key, JSON.stringify({ id: "current-pool", local: false }));
    sessionStorage.setItem(key + ":historical", JSON.stringify({ id: "gone", local: true }));
    mockGetStudySweepRun.mockRejectedValueOnce(new Error("Missing historical run")).mockResolvedValue({
      pool_id: "current-pool", plan: { sweep_node_id: "sweep_bias_field" },
      pool: makePoolDetail({ status: "running" }),
    });
    await mountDialog();
    expect(document.body.textContent).toContain("Missing historical run");
    expect(findButtonByText("Launch Sweep Pool").disabled).toBe(true);
    await act(async () => findButtonByText("Return to current plan").click());
    expect(mockGetStudySweepRun).toHaveBeenLastCalledWith("current-pool", expect.any(AbortSignal), false);
    expect(document.body.textContent).not.toContain("Missing historical run");
    expect(findButtonByText("Launch Sweep Pool").disabled).toBe(true);
    expect(mockLaunchStudySweep).not.toHaveBeenCalled();
    expect(mockCancelStudySweepRun).not.toHaveBeenCalled();
  });

  it("opens a legacy pool without a revision as historical until it can be left", async () => {
    activeScene = makeSweepScene({ policyKind: "independent", count: 2, revision: 24 });
    setupEngine();
    const legacyKey = "fullmag:fmr-pool:session-sweep-1:sweep_bias_field";
    const key = 'fullmag:study-sweep-pool:["session-sweep-1",24,"sweep_bias_field"]';
    sessionStorage.setItem(legacyKey, JSON.stringify({ id: "legacy-pool", local: false }));
    const historical = {
      pool_id: "legacy-pool", plan: { sweep_node_id: "sweep_bias_field" },
      pool: makePoolDetail({ status: "running" }),
    };
    mockGetStudySweepRun.mockResolvedValue(historical);
    mockCancelStudySweepRun.mockResolvedValue({ ...historical, pool: { ...historical.pool, status: "cancelled" } });
    await mountDialog();
    expect(document.body.textContent).toContain("Historical pool");
    expect(sessionStorage.getItem(key)).toBeNull();
    expect(JSON.parse(sessionStorage.getItem(key + ":historical")!)).toMatchObject({ id: "legacy-pool" });
    expect(findButtonByText("Launch Sweep Pool").disabled).toBe(true);
    await act(async () => findButtonByText("Cancel pool").click());
    await act(async () => findButtonByText("Return to current plan").click());
    expect(sessionStorage.getItem(legacyKey)).toBeNull();
    expect(sessionStorage.getItem(key + ":historical")).toBeNull();
    expect(findButtonByText("Launch Sweep Pool").disabled).toBe(false);
  });

  it("waits for a failed worker's allocated task to be released before launching again", async () => {
    vi.useFakeTimers();
    try {
      activeScene = makeSweepScene({ policyKind: "independent", count: 2 });
      setupEngine();
      const failed = {
        pool_id: "failed-pool", plan: { sweep_node_id: "sweep_bias_field" },
        pool: makePoolDetail({ status: "failed", workers: [{ slot: 0, task_id: 42, status: "failed" }] }),
      };
      mockLaunchStudySweep.mockResolvedValue(failed);
      mockGetStudySweepRun.mockResolvedValue({ ...failed, pool: {
        ...failed.pool, workers: [{ slot: 0, task_id: 42, status: "released" }],
      } });
      await mountDialog();
      await act(async () => findButtonByText("Launch Sweep Pool").click());
      expect(findButtonByText("Launch Sweep Pool").disabled).toBe(true);
      await act(async () => { await vi.advanceTimersByTimeAsync(3500); });
      expect(findButtonByText("Launch Sweep Pool").disabled).toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });

  it("ignores an older poll after cancellation", async () => {
    vi.useFakeTimers();
    try {
      activeScene = makeSweepScene({ policyKind: "independent", count: 2 });
      setupEngine();
      const running = {
        pool_id: "running-pool", plan: { sweep_node_id: "sweep_bias_field" },
        pool: makePoolDetail({ status: "running" }),
      };
      let finishPoll: (value: unknown) => void = () => undefined;
      mockLaunchStudySweep.mockResolvedValue(running);
      mockGetStudySweepRun.mockReturnValue(new Promise(resolve => { finishPoll = resolve; }));
      mockCancelStudySweepRun.mockResolvedValue({ ...running, pool: { ...running.pool, status: "cancelled" } });
      await mountDialog();
      await act(async () => findButtonByText("Launch Sweep Pool").click());
      await act(async () => { await vi.advanceTimersByTimeAsync(3500); });
      await act(async () => findButtonByText("Cancel pool").click());
      await act(async () => finishPoll(running));
      expect(document.body.textContent).toContain("cancelled");
      expect(findButtonByText("Launch Sweep Pool").disabled).toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });

  function findButtonByText(text: string): HTMLButtonElement {
    const btn = [...document.querySelectorAll<HTMLButtonElement>("button")].find((b) =>
      b.textContent?.includes(text),
    );
    if (!btn) {
      throw new Error(`Button containing "${text}" not found in dialog`);
    }
    return btn;
  }

  it.each(["independent", "pipelined_continuation"] as const)(
    "displays 30 cases · effective 20 parallel workers on proxima GPU for %s sweeps",
    async (policyKind) => {
      activeScene = makeSweepScene({ policyKind, count: 30, maxWorkers: 20 });
      setupEngine();
      mockPlanStudySweep.mockResolvedValue({
        sweep_node_id: "sweep_bias_field",
        total_cases: 30,
        effective_max_workers: 20,
        requested_max_workers: 20,
        dag_effective_max_parallelism: 30,
        shared_mesh_pinned: true,
        invalidation_scope: "equilibrium_fixed_mesh",
        state_policy: policyKind,
        clamping_reason: null,
        stages_per_case: 2,
        total_dag_shards: 60,
        pilot_only: false,
        requested_device: "gpu",
        partition: "proxima",
        sequential_prefix_stage_ids: policyKind === "pipelined_continuation" ? ["eq"] : [],
      });

      await mountDialog();

      expect(document.body.textContent).toContain("Parametric Study Sweep — MicroLab Parallel Pool");
      expect(document.body.textContent).toContain(
        "30 cases · effective 20 parallel workers on proxima GPU",
      );
    },
  );

  it("automatically clamps pure Continuation hysteresis sweeps to 1 worker (sequential continuation) with explanation", async () => {
    activeScene = makeSweepScene({ policyKind: "continuation", count: 30, maxWorkers: 20 });
    setupEngine();
    mockPlanStudySweep.mockResolvedValue({
      sweep_node_id: "sweep_bias_field",
      total_cases: 30,
      effective_max_workers: 1,
      requested_max_workers: 20,
      dag_effective_max_parallelism: 1,
      shared_mesh_pinned: true,
      invalidation_scope: "equilibrium_fixed_mesh",
      state_policy: "continuation",
      clamping_reason: "pure_continuation_chain_serial",
      stages_per_case: 1,
      total_dag_shards: 30,
      pilot_only: false,
      requested_device: "gpu",
      partition: "proxima",
      sequential_prefix_stage_ids: [],
    });

    await mountDialog();

    expect(document.body.textContent).toContain("1 worker (sequential continuation)");
    expect(document.body.textContent).toMatch(/continuation|causality|hysteresis|serial/i);
  });

  it.each(["study", "allocation"])("blocks single-host sweep workers for an MPI %s", async source => {
    activeScene = makeSweepScene({ policyKind: "independent", count: 2 });
    setupEngine();
    const study = activeScene.study as Record<string, unknown>;
    study.requested_device = "cpu";
    if (source === "study") {
      study.compute_resources = {
        schema_version: "compute_resources.v1",
        target: { kind: "pool", id: "example" },
        parallelism: { kind: "distributed", ranks: 5, ranks_per_node: 1, threads_per_rank: 6 },
      };
    } else {
      Object.assign(mockRemoteEngine().policy.pcss_defaults, {
        requested_device: "cpu", partition: "standard", num_cpus: 6,
        cpu_mpi: { nodes: 5, ranks_per_node: 1, fabric: "infiniband_required" },
      });
    }
    await mountDialog();
    expect(document.body.textContent).toContain("Sweep workers cannot run MPI studies");
    expect(findButtonByText("Run Pilot (#0)").disabled).toBe(true);
    expect(findButtonByText("Launch Sweep Pool").disabled).toBe(true);
    expect(mockPlanStudySweep).not.toHaveBeenCalled();
    expect(mockLaunchStudySweep).not.toHaveBeenCalled();
  });

  it("launches the full sweep pool with pinned session_id, scene_revision, UUID request_id, and pilot_only=false", async () => {
    activeScene = makeSweepScene({
      policyKind: "pipelined_continuation",
      count: 30,
      maxWorkers: 20,
      revision: 17,
    });
    setupEngine();
    const runReply: StudySweepDagRunResponse = {
      pool_id: "pool-sweep-123",
      plan: {
        sweep_node_id: "sweep_bias_field",
        total_cases: 30,
        effective_max_workers: 20,
        requested_max_workers: 20,
        dag_effective_max_parallelism: 30,
        shared_mesh_pinned: true,
        invalidation_scope: "equilibrium_fixed_mesh",
        state_policy: "pipelined_continuation",
        clamping_reason: null,
        stages_per_case: 2,
        total_dag_shards: 60,
        pilot_only: false,
        requested_device: "gpu",
        partition: "proxima",
        sequential_prefix_stage_ids: ["eq"],
      },
      pool: makePoolDetail(),
      pilot_sizing: null,
    };
    mockLaunchStudySweep.mockResolvedValueOnce(runReply);
    mockRetryStudySweepCases.mockResolvedValueOnce({
      ...runReply,
      pool_id: "pool-sweep-123-retry",
    });

    await mountDialog();

    const launchBtn = findButtonByText("Launch Sweep Pool");
    expect(launchBtn.disabled).toBe(false);
    await act(async () => {
      launchBtn.click();
    });

    expect(mockLaunchStudySweep).toHaveBeenCalledTimes(1);
    expect(mockLaunchStudySweep).toHaveBeenCalledWith(
      expect.objectContaining({
        session_id: "session-sweep-1",
        scene_revision: 17,
        request_id: expect.stringMatching(/^[a-f0-9-]{36}$/),
        project_id: 8,
        partition: "proxima",
        requested_device: "gpu",
        max_workers: 20,
        pilot_only: false,
        sweep_node_id: "sweep_bias_field",
      }),
    );

    // Returned partial/failed run exposes Retry Failed Cases action directly.
    const retryBtn = findButtonByText("Retry Failed Cases");
    await act(async () => {
      retryBtn.click();
    });
    expect(mockRetryStudySweepCases).toHaveBeenCalledWith(
      "pool-sweep-123",
      expect.objectContaining({
        memory_gb: 32,
        time_limit: "02:00:00",
        max_workers: 20,
      }),
    );
  });

  it("runs Pilot (#0) with pilot_only=true and pinned session_id / scene_revision", async () => {
    activeScene = makeSweepScene({
      policyKind: "independent",
      count: 30,
      maxWorkers: 20,
      revision: 23,
    });
    setupEngine();
    mockLaunchStudySweep.mockResolvedValueOnce({
      pool_id: "pool-pilot-0",
      plan: {
        sweep_node_id: "sweep_bias_field",
        total_cases: 30,
        effective_max_workers: 1,
        requested_max_workers: 20,
        dag_effective_max_parallelism: 30,
        shared_mesh_pinned: true,
        invalidation_scope: "equilibrium_fixed_mesh",
        state_policy: "independent",
        clamping_reason: "pilot_only_single_case",
        stages_per_case: 2,
        total_dag_shards: 2,
        pilot_only: true,
        requested_device: "gpu",
        partition: "proxima",
        sequential_prefix_stage_ids: [],
      },
      pool: makePoolDetail({
        pool_id: "pool-pilot-0",
        status: "completed",
        total_tasks: 2,
        completed_tasks: 2,
        failed_tasks: 0,
      }),
      pilot_sizing: {
        pilot_case_id: "case_0000",
        measured_wall_ms: 42_000,
        recommended_memory_gb: 40,
        recommended_time_limit: "00:30:00",
        recommended_workers: 20,
        estimated_full_sweep_wall_s: 84,
      },
    });

    await mountDialog();

    const pilotBtn = findButtonByText("Run Pilot (#0)");
    expect(pilotBtn.disabled).toBe(false);
    await act(async () => {
      pilotBtn.click();
    });

    expect(mockLaunchStudySweep).toHaveBeenCalledTimes(1);
    expect(mockLaunchStudySweep).toHaveBeenCalledWith(
      expect.objectContaining({
        session_id: "session-sweep-1",
        scene_revision: 23,
        request_id: expect.stringMatching(/^[a-f0-9-]{36}$/),
        project_id: 8,
        partition: "proxima",
        requested_device: "gpu",
        pilot_only: true,
      }),
    );

    // Pilot sizing recommendation surfaces and can be applied directly to the pool form.
    expect(document.body.textContent).toContain("Pilot (#0) sizing recommendation");
    expect(document.body.textContent).toContain("40 GB RAM");
    await act(async () => {
      findButtonByText("Apply sizing").click();
    });
    const ramInput = document.querySelector<HTMLInputElement>('input[aria-label="Sweep RAM per worker"]')!;
    expect(ramInput.value).toBe("40");
  });

  it("enforces fail-closed GPU partition lock and computes 30-case client-side preview without server plan", async () => {
    activeScene = makeSweepScene({ policyKind: "independent", count: 30, maxWorkers: 20 });
    setupEngine();
    // Leave mockPlanStudySweep returning undefined to prove client-side preview calculates 30 cases cleanly.
    await mountDialog();

    expect(document.body.textContent).toContain(
      "30 cases · effective 20 parallel workers on proxima GPU",
    );

    // Switching partition to CPU-only 'standard' while GPU is requested must disable launch & show fail-closed alert.
    const partSelect = document.querySelector<HTMLSelectElement>(
      'select[aria-label="Sweep MicroLab partition"]',
    )!;
    const setter = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value")?.set;
    await act(async () => {
      setter?.call(partSelect, "standard");
      partSelect.dispatchEvent(new Event("change", { bubbles: true }));
    });

    expect(document.body.textContent).toContain("Forced GPU execution requires the 'proxima' GPU partition");
    expect(findButtonByText("Launch Sweep Pool").disabled).toBe(true);
    expect(findButtonByText("Run Pilot (#0)").disabled).toBe(true);
  });

  it("accepts D-HH:MM:SS after Pilot Apply sizing (1-06:00:00) and rejects 100:00:00 while gating Retry Failed Cases", async () => {
    expect(isValidSlurmTimeLimit("02:00:00")).toBe(true);
    expect(isValidSlurmTimeLimit("1-06:00:00")).toBe(true);
    expect(isValidSlurmTimeLimit("7-00:00:00")).toBe(true);
    expect(isValidSlurmTimeLimit("100:00:00")).toBe(false);
    expect(isValidSlurmTimeLimit("00:00:00")).toBe(false);
    expect(isValidSlurmTimeLimit("7-00:00:01")).toBe(false);

    activeScene = makeSweepScene({ policyKind: "independent", count: 30, maxWorkers: 20 });
    setupEngine();
    mockLaunchStudySweep.mockResolvedValueOnce({
      pool_id: "pool-pilot-long",
      plan: {
        sweep_node_id: "sweep_bias_field",
        total_cases: 30,
        effective_max_workers: 1,
        requested_max_workers: 20,
        dag_effective_max_parallelism: 30,
        shared_mesh_pinned: true,
        invalidation_scope: "equilibrium_fixed_mesh",
        state_policy: "independent",
        clamping_reason: "pilot_only_single_case",
        stages_per_case: 2,
        total_dag_shards: 2,
        pilot_only: true,
        requested_device: "gpu",
        partition: "proxima",
        sequential_prefix_stage_ids: [],
      },
      pool: makePoolDetail({
        pool_id: "pool-pilot-long",
        status: "failed",
        total_tasks: 2,
        completed_tasks: 1,
        failed_tasks: 1,
      }),
      pilot_sizing: {
        pilot_case_id: "case_0000",
        measured_wall_ms: 90_000_000,
        recommended_memory_gb: 64,
        recommended_time_limit: "1-06:00:00",
        recommended_workers: 16,
        estimated_full_sweep_wall_s: 108_000,
      },
    });

    await mountDialog();
    await act(async () => {
      findButtonByText("Run Pilot (#0)").click();
    });

    // Apply sizing writes D-HH:MM:SS ("1-06:00:00"), which must stay valid for Launch, Pilot, and Retry.
    await act(async () => {
      findButtonByText("Apply sizing").click();
    });
    const walltimeInput = document.querySelector<HTMLInputElement>(
      'input[aria-label="Sweep walltime"]',
    )!;
    expect(walltimeInput.value).toBe("1-06:00:00");
    expect(findButtonByText("Launch Sweep Pool").disabled).toBe(false);
    expect(findButtonByText("Retry Failed Cases").disabled).toBe(false);

    // Setting "100:00:00" (3-digit hours rejected by backend pools.rs) disables Launch, Pilot, and Retry.
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
    await act(async () => {
      setter?.call(walltimeInput, "100:00:00");
      walltimeInput.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(document.body.textContent).toContain("Use HH:MM:SS or D-HH:MM:SS");
    expect(findButtonByText("Launch Sweep Pool").disabled).toBe(true);
    expect(findButtonByText("Run Pilot (#0)").disabled).toBe(true);
    expect(findButtonByText("Retry Failed Cases").disabled).toBe(true);
    expect(mockRetryStudySweepCases).not.toHaveBeenCalled();

    // Restoring valid walltime re-enables Retry, while setting invalid RAM (0 GB) disables Retry again.
    await act(async () => {
      setter?.call(walltimeInput, "1-06:00:00");
      walltimeInput.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(findButtonByText("Retry Failed Cases").disabled).toBe(false);

    const ramInput = document.querySelector<HTMLInputElement>(
      'input[aria-label="Sweep RAM per worker"]',
    )!;
    await act(async () => {
      setter?.call(ramInput, "0");
      ramInput.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(findButtonByText("Retry Failed Cases").disabled).toBe(true);
  });

  it("invalidates stale serverPlan immediately when max_workers changes or when /plan fails", async () => {
    vi.useFakeTimers();
    try {
      activeScene = makeSweepScene({ policyKind: "independent", count: 30, maxWorkers: 20 });
      setupEngine();
      mockPlanStudySweep
        .mockResolvedValueOnce({
          sweep_node_id: "sweep_bias_field",
          total_cases: 30,
          effective_max_workers: 20,
          requested_max_workers: 20,
          dag_effective_max_parallelism: 30,
          shared_mesh_pinned: true,
          invalidation_scope: "equilibrium_fixed_mesh",
          state_policy: "independent",
          clamping_reason: null,
          stages_per_case: 2,
          total_dag_shards: 60,
          pilot_only: false,
          requested_device: "gpu",
          partition: "proxima",
          sequential_prefix_stage_ids: [],
        })
        .mockRejectedValueOnce(new Error("Stale scene revision"));

      await mountDialog();
      await act(async () => {
        await vi.advanceTimersByTimeAsync(200);
      });
      expect(mockPlanStudySweep).toHaveBeenCalledTimes(1);
      expect(document.body.textContent).toContain(
        "30 cases · effective 20 parallel workers on proxima GPU",
      );

      // Editing max_workers to 8 immediately drops the stale 20-worker server plan before /plan responds.
      const workersInput = document.querySelector<HTMLInputElement>(
        'input[aria-label="Sweep max workers"]',
      )!;
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
      await act(async () => {
        setter?.call(workersInput, "8");
        workersInput.dispatchEvent(new Event("input", { bubbles: true }));
      });
      expect(document.body.textContent).toContain(
        "30 cases · effective 8 parallel workers on proxima GPU",
      );

      // When the debounced /plan call rejects, the error is surfaced and stale plan stays cleared.
      await act(async () => {
        await vi.advanceTimersByTimeAsync(200);
      });
      expect(mockPlanStudySweep).toHaveBeenCalledTimes(2);
      expect(document.body.textContent).toContain("Stale scene revision");
      expect(document.body.textContent).toContain(
        "30 cases · effective 8 parallel workers on proxima GPU",
      );
    } finally {
      vi.useRealTimers();
    }
  });

  it("calls onRetryPool when clicking Retry failed shards in MicroLabPoolMonitor for pools with failed_tasks > 0", async () => {
    const failedPool: MicroLabPoolSummary = makePoolDetail({
      pool_id: "pool-failed-7",
      name: "Bias Sweep Pool",
      status: "failed",
      total_tasks: 30,
      completed_tasks: 27,
      failed_tasks: 3,
    });
    const okPool: MicroLabPoolSummary = makePoolDetail({
      pool_id: "pool-ok-8",
      name: "Clean Sweep Pool",
      status: "completed",
      total_tasks: 10,
      completed_tasks: 10,
      failed_tasks: 0,
    });
    const onRetryPool = vi.fn().mockResolvedValue(null);

    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    await act(async () => {
      root?.render(
        <MicroLabPoolMonitor
          onControlPool={vi.fn().mockResolvedValue(null)}
          onRequestCancelPool={vi.fn()}
          onRetryPool={onRetryPool}
          onSelectShard={vi.fn()}
          poolDetails={{ "pool-failed-7": makePoolDetail({ pool_id: "pool-failed-7", failed_tasks: 3 }) }}
          pools={[failedPool, okPool]}
          selectedShardKey={null}
        />,
      );
    });

    const retryButtons = [...container.querySelectorAll<HTMLButtonElement>("button")].filter((b) =>
      b.textContent?.includes("Retry failed shards"),
    );
    expect(retryButtons).toHaveLength(1);
    await act(async () => {
      retryButtons[0]!.click();
    });
    expect(onRetryPool).toHaveBeenCalledTimes(1);
    expect(onRetryPool).toHaveBeenCalledWith("pool-failed-7");
  });
});
