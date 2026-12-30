import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";

import type {
  RunPerformanceResource,
  ScalarWindowResource,
  SceneResource,
  SolverStatusResource,
  StageExecutionResource,
} from "@/kernel/api/apiTypes";
import { EventBus } from "@/kernel/events/EventBus";
import type { KernelEventMap } from "@/kernel/events/eventTypes";
import {
  installSimulationPreparationTestDom,
  type TestElement,
} from "@/kernel/layout/simulationPreparationTestDom.test-support";

import { FooterTelemetry } from "./FooterTelemetry";
import { type FooterTelemetryStatus } from "./FooterTelemetry.model";

const hooks = vi.hoisted(() => ({
  copied: [] as string[],
  commands: [] as { kind: string; status: string }[],
  commandsRevision: 3,
  refreshing: false,
  scene: null as { data: unknown; status: string } | null,
  scalarColumns: [] as string[][],
  scalarLatest: null as ScalarWindowResource | null,
  history: null as ScalarWindowResource | null,
  performance: null as RunPerformanceResource | null,
  solverStatus: null as SolverStatusResource | null,
}));

vi.mock("@/shared/browser/copyTextToClipboard", () => ({
  copyTextToClipboard: vi.fn(async (text: string) => {
    hooks.copied.push(text);
  }),
}));

vi.mock("@/kernel/resources/geometryLifecycleResources", () => ({
  useSceneResource: () => hooks.scene,
}));

vi.mock("@/kernel/selection/useSelection", () => ({
  useSelectionSelector: () => null,
}));

vi.mock("@/kernel/resources/useSessionStatus", () => ({
  useSessionStatusSelector: () => hooks.commandsRevision,
}));

vi.mock("@/kernel/resources/studyRuntimeResources", () => {
  const emptyResource = () => ({
    data: null,
    error: null,
    refetch: () => {},
    revision: null,
    status: "idle",
  });

  return {
    useCommandQueueResource: ({ enabled }: { enabled: boolean }) => ({
      ...emptyResource(),
      data: enabled ? { revision: 3, commands: hooks.commands } : null,
      status: !enabled ? "idle" : hooks.refreshing ? "stale" : "ready",
    }),
    useCurrentRunResource: () => emptyResource(),
    useFrequencyDomainResponseProgressResource: () => emptyResource(),
    useFrequencyDomainResponseSweepResource: () => emptyResource(),
    useObjectMetricsResource: () => emptyResource(),
    useRunPerformanceResource: () => ({
      ...emptyResource(),
      data: hooks.performance,
      status: hooks.performance ? "ready" : "idle",
    }),
    useScalarWindowResource: (options: { columns: readonly string[]; limit: number }) => {
      hooks.scalarColumns.push([...options.columns]);
      if (options.limit > 1 && hooks.history) {
        return { ...emptyResource(), data: hooks.history, status: "ready" };
      }
      if (options.limit === 1 && hooks.scalarLatest) {
        return { ...emptyResource(), data: hooks.scalarLatest, status: "ready" };
      }
      return emptyResource();
    },
    useSolverStatusResource: () => ({
      ...emptyResource(),
      data: hooks.solverStatus,
      status: hooks.solverStatus ? "ready" : "idle",
    }),
  };
});

vi.mock("./antennaFieldEta", () => ({
  formatAntennaFieldEta: (seconds: number) => `${seconds}s`,
  useAntennaFieldEta: () => ({ state: "idle" }),
}));

function telemetryStatus(): FooterTelemetryStatus {
  return {
    energies: null,
    metrics: { steps_per_second: null, total_steps: 12 },
    run: {
      calibration_id: null,
      requested_device: "cpu",
      resolved_device: "cpu",
      run_id: "run-1",
      selection_confidence: null,
      selection_reason: "explicit_cpu",
      solver_steps: 12,
      solver_time: 1e-9,
    },
    sessionId: "session-1",
    sessionEpoch: "session-1@1",
    requestScopeEpoch: "scope-1",
    scalarsRevision: 1,
    solver: {
      converged: null,
      dt: 1e-12,
      max_torque_T: null,
      state: "running",
    },
  };
}

function cardLabels(container: TestElement): string[] {
  return container
    .querySelectorAll(".fm-footer-telemetry__metric-label")
    .map((element) => element.textContent.trim());
}

describe("FooterTelemetry scene refresh stability", () => {
  it("shows a pending Compute during submission, then the solver, without asking twice", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const bus = new EventBus<KernelEventMap>();
    const current = telemetryStatus();
    hooks.scene = { data: null, status: "idle" };
    const pendingExecution = {
      session_id: "session-1",
      session_epoch: "session-1@1",
      request_scope_epoch: "scope-1",
      run_id: "run-1",
      runtime_state: "running",
      active_stage_index: null,
      completed_stage_indexes: [],
      total_stages: 1,
      stage_statuses: ["pending"],
      stages: [{ index: 0, stage_id: "stage-1", status: "pending" }],
      revision: 36,
    } as StageExecutionResource;
    const render = async (state: string, execution: StageExecutionResource | null = null) => {
      await act(async () => root.render(
        <FooterTelemetry
          bus={bus}
          status={{ ...current, solver: { ...current.solver, state } }}
          stageExecution={{ data: execution, status: execution ? "ready" : "idle" }}
          view="overview"
        />,
      ));
      return container.querySelector(".fm-footer-telemetry__status-title")?.textContent;
    };
    try {
      expect(await render("waiting_for_compute")).toBe("Model ready — waiting for Compute");
      hooks.commands = [{ kind: "solve", status: "accepted" }];
      expect(await render("waiting_for_compute")).toBe("Compute accepted");
      expect(await render("waiting_for_compute", pendingExecution)).toBe("Compute accepted");
      expect(container.querySelector(".fm-footer-telemetry__status-online")?.textContent)
        .toBe("Session / Preparing");
      expect(await render("running")).toBe("Running");
      expect(await render("failed")).toBe("Failed");
      hooks.commands = [{ kind: "relax", status: "queued" }];
      expect(await render("waiting_for_compute")).toBe("Preparing model");
      hooks.commands = [{ kind: "run", status: "dispatched" }];
      expect(await render("waiting_for_compute")).toBe("Compute accepted");
      hooks.solverStatus = {
        runtime_state: "waiting_for_compute",
        run_id: "run-1",
        revision: 4,
      } as SolverStatusResource;
      expect(await render("waiting_for_compute")).toBe("Compute accepted");
      hooks.refreshing = true;
      expect(await render("waiting_for_compute")).toBe("Compute accepted");
      hooks.commandsRevision = 4;
      expect(await render("waiting_for_compute")).toBe("Checking Compute status");
      hooks.commandsRevision = 3;
      hooks.refreshing = false;
      hooks.solverStatus = null;
      hooks.commands = [{ kind: "solve", status: "completed" }, { kind: "remesh", status: "accepted" }];
      expect(await render("waiting_for_compute")).toBe("Model ready — waiting for Compute");
    } finally {
      await act(async () => root.unmount());
      hooks.commands = [];
      hooks.commandsRevision = 3;
      hooks.refreshing = false;
      hooks.solverStatus = null;
      dom.restore();
    }
  });

  it("keeps the exact run active and its physical clock through a stage handoff", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const bus = new EventBus<KernelEventMap>();
    const baseStatus = telemetryStatus();
    const status: FooterTelemetryStatus = {
      ...baseStatus,
      metrics: { ...baseStatus.metrics, total_steps: 48_508 },
      run: {
        ...baseStatus.run!,
        solver_steps: 48_508,
        solver_time: 20e-9,
        stage_count: 6,
        stage_index: 2,
        stage_label: "Stage 3",
      },
      solver: { ...baseStatus.solver, state: "completed" },
    };
    const execution = {
      session_id: "session-1",
      session_epoch: "session-1@1",
      request_scope_epoch: "scope-1",
      run_id: "run-1",
      runtime_state: "running",
      active_stage_index: null,
      completed_stage_indexes: [0, 1, 2],
      total_stages: 6,
      stage_statuses: ["completed", "completed", "completed", "pending", "pending", "pending"],
      stages: [
        { index: 0, stage_id: "stage-1", status: "completed", completed_step: 12_960 },
        { index: 1, stage_id: "stage-2", status: "completed", completed_step: 35_545 },
        { index: 2, stage_id: "stage-3", status: "completed", completed_step: 3 },
        { index: 3, stage_id: "stage-4", status: "pending" },
      ],
      revision: 6,
    } as StageExecutionResource;
    hooks.scene = { data: null, status: "idle" };
    hooks.performance = {
      state: "completed",
      run_id: "run-1",
      task_id: "task-3",
      step_id: "stage-3",
      attempt_id: "attempt-stage-3",
      ownership_epoch: 1,
      stage_index: 2,
      step_index: 3,
      first_step_index: 0,
      elapsed_monotonic_ns: 1_000_000_000,
      solver_clock: { step_index: 3, time_s: 1.17559e-12, dt_s: 1e-13 },
      sample_sequence: 4,
      unique_step_callback_records: 4,
      gpu_scope: "whole_device",
      points: [],
      rows_dropped: 0,
      revision: "performance-previous-stage",
    } as RunPerformanceResource;
    hooks.solverStatus = {
      run_id: "run-1",
      runtime_state: "completed",
      step_index: 3,
      sim_time_seconds: 1.17559e-12,
      pseudo_time_seconds: 1.17559e-12,
    } as SolverStatusResource;

    const metricValue = (label: string) => container
      .querySelectorAll(".fm-footer-telemetry__metric")
      .find((metric) => metric.querySelector(".fm-footer-telemetry__metric-label")?.textContent === label)
      ?.querySelector(".fm-footer-telemetry__metric-number")?.textContent;

    try {
      await act(async () =>
        root.render(
          <FooterTelemetry
            bus={bus}
            status={status}
            stageExecution={{ data: execution, status: "ready" }}
            view="overview"
          />,
        ),
      );

      expect(container.querySelector(".fm-footer-telemetry__stage-badge")?.textContent)
        .toBe("Stage 3 → 4");
      expect(container.querySelector(".fm-footer-telemetry__stage-label")?.textContent)
        .toBe("Between stages 3 and 4");
      expect(container.querySelector(".fm-footer-telemetry__stage-badge")?.textContent)
        .not.toContain("No active run");
      expect(container.querySelector(".fm-footer-telemetry__hero-value")?.textContent)
        .toBe("20");
      expect(container.querySelector(".fm-footer-telemetry__hero-unit")?.textContent)
        .toContain("ns");
      expect(container.querySelector(".fm-footer-telemetry__hero")?.textContent)
        .not.toContain("1.17559");
      expect(metricValue("Stage steps")).toBe("—");
      expect(metricValue("Run steps")).toBe("48,508");
      expect(cardLabels(container)).not.toContain("Solver step");
      expect(cardLabels(container)).not.toContain("Sample step");
      expect(cardLabels(container)).not.toContain("Stage rate");
    } finally {
      await act(async () => root.unmount());
      hooks.performance = null;
      hooks.solverStatus = null;
      dom.restore();
    }
  });

  it("uses the current run stage summary when the runtime does not publish stage execution", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const bus = new EventBus<KernelEventMap>();
    const baseStatus = telemetryStatus();
    const status = {
      ...baseStatus,
      run: {
        ...baseStatus.run!,
        stage_count: 6,
        stage_index: 1,
        stage_label: "Relax",
      },
    };
    hooks.scene = { data: null, status: "idle" };

    try {
      await act(async () =>
        root.render(
          <FooterTelemetry
            bus={bus}
            status={status}
            stageExecution={{ data: null, status: "ready" }}
            view="overview"
          />,
        ),
      );

      expect(container.querySelector(".fm-footer-telemetry__stage-badge")?.textContent)
        .toBe("Stage 2/6");
      expect(container.querySelector(".fm-footer-telemetry__stage-label")?.textContent)
        .toBe("Relax · progress not published");
      expect(container.querySelector(".fm-footer-telemetry__stage-bar")?.getAttribute("aria-valuenow"))
        .toBeNull();
      expect(container.querySelector(".fm-footer-telemetry__notice")?.textContent)
        .toBe("Stage progress not published by this runtime");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("uses only matching performance progress when stage execution is unpublished", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const bus = new EventBus<KernelEventMap>();
    const baseStatus = telemetryStatus();
    const status = {
      ...baseStatus,
      run: {
        ...baseStatus.run!,
        stage_count: 6,
        stage_index: 1,
        stage_label: "Relax",
      },
    };
    hooks.scene = { data: null, status: "idle" };
    hooks.performance = {
      state: "running",
      run_id: "run-1",
      task_id: "task-1",
      step_id: "stage-id-1",
      attempt_id: "attempt-1",
      ownership_epoch: 1,
      stage_index: 1,
      step_index: 9423,
      first_step_index: 0,
      elapsed_monotonic_ns: 120_000_000_000,
      solver_clock: { step_index: 9423, time_s: 7.488e-9, dt_s: 1e-12 },
      progress_fraction: 0.3744,
      sample_sequence: 9424,
      unique_step_callback_records: 9424,
      gpu_scope: "whole_device",
      points: [],
      rows_dropped: 0,
      revision: "performance-current",
    } as RunPerformanceResource;

    try {
      await act(async () =>
        root.render(
          <FooterTelemetry
            bus={bus}
            status={status}
            stageExecution={{ data: null, status: "ready" }}
            view="overview"
          />,
        ),
      );

      expect(container.querySelector(".fm-footer-telemetry__stage-badge")?.textContent)
        .toBe("Stage 2/6");
      expect(container.querySelector(".fm-footer-telemetry__stage-label")?.textContent)
        .toBe("Relax · 37%");
      expect(container.querySelector(".fm-footer-telemetry__stage-bar")?.getAttribute("aria-valuenow"))
        .toBe("37.44");
      expect(container.querySelector(".fm-footer-telemetry__notice"))
        .toBeNull();

      hooks.performance = { ...hooks.performance, stage_index: 0 } as RunPerformanceResource;
      await act(async () =>
        root.render(
          <FooterTelemetry
            bus={bus}
            status={status}
            stageExecution={{ data: null, status: "ready" }}
            view="overview"
          />,
        ),
      );
      expect(container.querySelector(".fm-footer-telemetry__stage-label")?.textContent)
        .toBe("Relax · progress not published");
      expect(container.querySelector(".fm-footer-telemetry__notice")?.textContent)
        .toBe("Stage progress not published by this runtime");
    } finally {
      await act(async () => root.unmount());
      hooks.performance = null;
      dom.restore();
    }
  });

  it("advances the single-stage simulation clock while performance data is still on an older step", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const bus = new EventBus<KernelEventMap>();
    const baseStatus = telemetryStatus();
    hooks.scene = { data: null, status: "idle" };
    hooks.performance = {
      state: "running",
      run_id: "run-1",
      task_id: "task-1",
      step_id: "dynamics",
      attempt_id: "attempt-1",
      ownership_epoch: 1,
      stage_index: 0,
      step_index: 105_988,
      solver_clock: { step_index: 105_988, time_s: 10.6801e-9, dt_s: 4.097842e-14 },
    } as RunPerformanceResource;
    const renderStatus = async (step: number, time: number) => {
      await act(async () => root.render(
        <FooterTelemetry
          bus={bus}
          status={{
            ...baseStatus,
            run: {
              ...baseStatus.run!,
              stage_count: 1,
              stage_index: 0,
              stage_label: "Dynamics",
              solver_steps: step,
              solver_time: time,
            },
          }}
          stageExecution={{ data: null, status: "ready" }}
          view="overview"
        />,
      ));
      return container.querySelector(".fm-footer-telemetry__hero-value")?.textContent;
    };

    try {
      expect(await renderStatus(105_980, 10.68e-9)).toBe("10.6801");
      hooks.solverStatus = {
        run_id: "run-1",
        runtime_state: "running",
        step_index: 113_842,
        sim_time_seconds: 13.599751040402472e-9,
      } as SolverStatusResource;
      expect(await renderStatus(113_842, 13.599751040402472e-9)).toBe("13.5998");
      expect(await renderStatus(113_870, 13.602228000110787e-9)).toBe("13.6022");
      hooks.solverStatus = { ...hooks.solverStatus, step_index: 113_900, sim_time_seconds: 13.605e-9 };
      expect(await renderStatus(113_870, 13.602228000110787e-9)).toBe("13.605");
    } finally {
      await act(async () => root.unmount());
      hooks.performance = null;
      hooks.solverStatus = null;
      dom.restore();
    }
  });

  it("keeps the accepted terminal stage fraction when the run completes", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const bus = new EventBus<KernelEventMap>();
    const baseStatus = telemetryStatus();
    const status: FooterTelemetryStatus = {
      ...baseStatus,
      run: {
        ...baseStatus.run!,
        stage_count: 1,
        stage_index: 0,
        stage_label: "Immediate pulse",
      },
      solver: { ...baseStatus.solver, state: "completed" },
    };
    hooks.scene = { data: null, status: "idle" };
    hooks.performance = {
      state: "completed",
      run_id: "run-1",
      task_id: "task-1",
      step_id: "pulse-stage-id",
      attempt_id: "attempt-1",
      ownership_epoch: 1,
      stage_index: 0,
      step_index: 28_070,
      first_step_index: 0,
      elapsed_monotonic_ns: 120_000_000_000,
      solver_clock: { step_index: 28_070, time_s: 8e-9, dt_s: 1e-13 },
      progress_fraction: 1,
      sample_sequence: 28_071,
      unique_step_callback_records: 28_071,
      gpu_scope: "whole_device",
      points: [],
      rows_dropped: 0,
      revision: "performance-completed",
    } as RunPerformanceResource;

    try {
      await act(async () =>
        root.render(
          <FooterTelemetry
            bus={bus}
            status={status}
            stageExecution={{ data: null, status: "ready" }}
            view="overview"
          />,
        ),
      );
      expect(container.querySelector(".fm-footer-telemetry__stage-badge")?.textContent)
        .toBe("Stage 1/1");
      expect(container.querySelector(".fm-footer-telemetry__stage-label")?.textContent)
        .toBe("Immediate pulse · 100%");
      expect(container.querySelector(".fm-footer-telemetry__stage-bar")?.getAttribute("aria-valuenow"))
        .toBe("100");
      expect(cardLabels(container)).toContain("Stage rate");
    } finally {
      await act(async () => root.unmount());
      hooks.performance = null;
      dom.restore();
    }
  });

  it("keeps the exact run integrator visible through a brief solver-status gap", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const bus = new EventBus<KernelEventMap>();
    const status = telemetryStatus();
    hooks.scene = { data: null, status: "idle" };
    hooks.solverStatus = {
      algorithm: "fdm",
      integrator: "rk45",
      run_id: "run-1",
    } as SolverStatusResource;
    const render = () => act(async () =>
      root.render(
        <FooterTelemetry
          bus={bus}
          status={status}
          stageExecution={{ data: null, status: "ready" }}
          view="overview"
        />,
      ),
    );
    const solverValue = () => container
      .querySelectorAll(".fm-footer-telemetry__metric")
      .find((metric) => metric.querySelector(".fm-footer-telemetry__metric-label")?.textContent === "Solver")
      ?.querySelector(".fm-footer-telemetry__metric-number")?.textContent;

    try {
      await render();
      expect(solverValue()).toBe("RK45");
      hooks.solverStatus = null;
      await render();
      expect(solverValue()).toBe("RK45");
    } finally {
      await act(async () => root.unmount());
      hooks.solverStatus = null;
      dom.restore();
    }
  });

  it("keeps a ready nonmagnetic scene's cards stable through stale refresh and ready", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const scene = {
      objects: [{ id: "wire", name: "Copper wire" }],
      revision: 1,
    } satisfies SceneResource;
    const status = telemetryStatus();
    const bus = new EventBus<KernelEventMap>();
    hooks.scene = { data: scene, status: "ready" };
    hooks.scalarColumns = [];

    const root = createRoot(container as unknown as Element);
    const render = () =>
      act(async () =>
        root.render(
          <FooterTelemetry
            bus={bus}
            status={status}
            stageExecution={{ data: null, status: "ready" }}
            view="overview"
          />,
        ),
      );
    const assertNoMagneticCards = (labels: string[]) => {
      for (const label of [
        "Max Torque",
        "avg mx",
        "avg my",
        "avg mz",
        "|avg m|",
        "Energy",
        "Exchange",
        "Demag",
        "Zeeman",
        "Anisotropy",
        "DMI",
      ]) {
        expect(labels).not.toContain(label);
      }
    };

    try {
      await render();
      const telemetryRoot = container.querySelector(".fm-footer-telemetry");
      expect(telemetryRoot).not.toBeNull();
      const initialLabels = cardLabels(container);
      expect(initialLabels.length).toBeGreaterThan(0);
      assertNoMagneticCards(initialLabels);

      hooks.scene = { data: scene, status: "stale" };
      await render();
      expect(container.querySelector(".fm-footer-telemetry")).toBe(telemetryRoot);
      expect(cardLabels(container)).toEqual(initialLabels);
      assertNoMagneticCards(cardLabels(container));

      hooks.scene = { data: scene, status: "ready" };
      await render();
      expect(container.querySelector(".fm-footer-telemetry")).toBe(telemetryRoot);
      expect(cardLabels(container)).toEqual(initialLabels);
      assertNoMagneticCards(cardLabels(container));

      const requestedColumns = hooks.scalarColumns.at(-1) ?? [];
      expect(requestedColumns).toEqual(
        expect.arrayContaining([
          "step",
          "time",
          "dt",
          "pseudo_time_s",
          "mx",
          "my",
          "mz",
          "e_total",
        ]),
      );
      expect(requestedColumns).not.toContain("active_runtime_s");
      expect(requestedColumns).toHaveLength(8);
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});

describe("FooterTelemetry accepted relaxation history", () => {
  it("renders and refreshes both charts when physical time is zero at every step", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const bus = new EventBus<KernelEventMap>();
    const status = {
      ...telemetryStatus(),
      solver: { ...telemetryStatus().solver, relaxation_algorithm: "projected_gradient_bb" as const },
    };
    const history = (rows: number[][]): ScalarWindowResource => ({
      columns: ["step", "e_total", "max_torque_T"],
      observation_frames: rows.map(([step]) => ({
        observation_frame_id: `frame-${step}`,
        session_epoch: "session-1@1",
        domain_generation_id: "mesh-1",
        topology_revision: "1",
        source_step: step,
        source_time_seconds: 0,
      })),
      revision: rows.length,
      returned_rows: rows.length,
      rows,
      series: { run_id: "run-1", step_id: "relax-1", task_id: "task-1", case_id: "case-1", attempt_id: "attempt-1", ownership_epoch: 1 },
      total_rows: rows.length,
    });
    const render = () => act(async () =>
      root.render(<FooterTelemetry bus={bus} status={status} stageExecution={{ data: null, status: "ready" }} view="overview" />),
    );
    const paths = () => container.querySelectorAll(".fm-footer-telemetry__spark-line").map((line) => line.getAttribute("d"));

    try {
      hooks.scene = { data: null, status: "idle" };
      hooks.history = history([[1, 2e-18, 9e-4], [2, 1e-18, 6e-4]]);
      await render();
      const initial = paths();
      expect(initial).toHaveLength(2);

      hooks.history = history([[1, 2e-18, 9e-4], [2, 1e-18, 6e-4], [3, 0.7e-18, 2e-4]]);
      await render();
      const updated = paths();
      expect(updated).toHaveLength(2);
      expect(updated[0]).not.toEqual(initial[0]);
      expect(updated[1]).not.toEqual(initial[1]);

      hooks.history = {
        ...hooks.history,
        observation_frames: hooks.history.observation_frames.map((frame) => ({ ...frame, session_epoch: "other-session@2" })),
      };
      await render();
      expect(paths()).toHaveLength(0);
    } finally {
      hooks.history = null;
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});

describe("FooterTelemetry authored antenna stage", () => {
  it("shows the canonical queued definition before a run and preserves it during refresh", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const status = { ...telemetryStatus(), run: null };
    const scene = {
      revision: 1,
      antenna_field_solve_stages: [{ id: "inspect_gsg", source_object_id: "antenna", current_transport_id: "gsg_charge" }],
      study: {
        stages: [{ kind: "antenna_field_solve", stage_id: "dormant" }],
        study_pipeline: { version: "study_pipeline.v1", nodes: [{
          id: "queue-1", label: "GSG inspection", node_kind: "primitive",
          stage_kind: "antenna_field_solve", enabled: true,
          payload: { kind: "antenna_field_solve", stage_id: "inspect_gsg" },
        }] },
      },
    } as SceneResource;
    hooks.scene = { data: scene, status: "ready" };
    const root = createRoot(container as unknown as Element);
    const render = () => act(async () => root.render(
      <FooterTelemetry bus={new EventBus<KernelEventMap>()} status={status}
        stageExecution={{ data: null, status: "ready" }} view="antenna" />,
    ));
    try {
      await render();
      expect(container.textContent).toContain("Antenna stage configured — not started");
      expect(container.textContent).toContain("inspect_gsg");
      expect(container.textContent).toContain("antenna");
      expect(container.textContent).toContain("gsg_charge");
      expect(container.textContent).not.toContain("dormant");
      expect(container.querySelector('[role="progressbar"]')).toBeNull();
      const panel = container.querySelector('[aria-label="Antenna telemetry"]');
      hooks.scene = { data: scene, status: "stale" };
      await render();
      expect(container.querySelector('[aria-label="Antenna telemetry"]')).toBe(panel);
      expect(container.textContent).toContain("not started");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});

describe("FooterTelemetry board polish and sub-views", () => {
  it("deduplicates single-stage step counters, collapses unpublished rates, formats energies cleanly, and supports click-to-copy", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const bus = new EventBus<KernelEventMap>();
    hooks.copied = [];
    hooks.scene = {
      data: { objects: [{ id: "film", name: "Film", magnetization_ref: "initial_m" }], revision: 1 } as SceneResource,
      status: "ready",
    };
    hooks.performance = {
      state: "running",
      run_id: "run-1",
      task_id: "task-1",
      step_id: "stage-1",
      attempt_id: "attempt-1",
      ownership_epoch: 1,
      stage_index: 0,
      step_index: 81_115,
      first_step_index: 0,
      elapsed_monotonic_ns: 0,
      sample_sequence: 81_116,
      unique_step_callback_records: 81_116,
      gpu_scope: "whole_device",
      points: [],
      rows_dropped: 0,
      revision: "perf-1",
    } as RunPerformanceResource;
    hooks.solverStatus = {
      integrator: "rk45",
      run_id: "run-1",
      runtime_state: "running",
      step_index: 81_115,
    } as SolverStatusResource;
    hooks.scalarLatest = {
      columns: ["step", "time", "mx", "my", "mz", "e_total"],
      current_observation: {
        request_scope_epoch: "scope-1",
        run_id: "run-1",
        scalar_revision: 5,
        session_id: "session-1",
        source_step: 81_115,
      },
      observation_frames: [],
      returned_rows: 1,
      revision: 5,
      rows: [[81_115, 5.27784e-9, 0.0411, 0.999, -1e-12, -2.653658e-17]],
      series: { run_id: "run-1", task_id: "task-1", step_id: "stage-1", case_id: "c1", attempt_id: "attempt-1", ownership_epoch: 1 },
      total_rows: 1,
    };
    hooks.history = {
      columns: ["step", "time", "e_total", "max_torque_T"],
      observation_frames: [
        { observation_frame_id: "f1", session_epoch: "session-1@1", domain_generation_id: "m1", topology_revision: "1", source_step: 81_100, source_time_seconds: 5.1e-9 },
        { observation_frame_id: "f2", session_epoch: "session-1@1", domain_generation_id: "m1", topology_revision: "1", source_step: 81_115, source_time_seconds: 5.27784e-9 },
      ],
      returned_rows: 2,
      revision: 5,
      rows: [
        [81_100, 5.1e-9, -2.9e-17, 9.2e-4],
        [81_115, 5.27784e-9, -2.653658e-17, 4.123456e-4],
      ],
      series: { run_id: "run-1", task_id: "task-1", step_id: "stage-1", case_id: "c1", attempt_id: "attempt-1", ownership_epoch: 1 },
      total_rows: 2,
    };
    const status: FooterTelemetryStatus = {
      ...telemetryStatus(),
      energies: {
        exchange: 2.289782e-17,
        demag: 1.798591e-17,
        zeeman: -2.833741e-17,
        anisotropy: -1.413425e-17,
        dmi: 0,
        total: -2.653658e-17,
      },
      metrics: { steps_per_second: null, total_steps: 81_115 },
      run: {
        ...telemetryStatus().run!,
        solver_steps: 81_115,
        solver_time: 5.27784e-9,
        stage_count: 1,
        stage_index: 0,
        stage_label: "Solver update",
      },
      solver: { ...telemetryStatus().solver, max_torque_T: null, state: "running" },
    };

    try {
      await act(async () =>
        root.render(
          <FooterTelemetry
            bus={bus}
            status={status}
            stageExecution={{ data: null, status: "ready" }}
            view="overview"
          />,
        ),
      );

      const runCard = container.querySelector('[data-card="run"]')!;
      const runLabels = runCard.querySelectorAll(".fm-footer-telemetry__metric-label").map((node) => node.textContent.trim());
      expect(runLabels).toEqual(["Steps", "dt", "Rate", "Solver"]);
      expect(runLabels).not.toContain("Stage steps");
      expect(runLabels).not.toContain("Run steps");
      expect(runLabels).not.toContain("End-to-end rate");
      expect(runLabels).not.toContain("Attempt rate");
      expect(
        runCard.querySelector('[data-unpublished="true"]')?.querySelector(".fm-footer-telemetry__metric-label")?.textContent,
      ).toBe("Rate");

      const energyCard = container.querySelector('[data-card="energy"]')!;
      const energyLabels = energyCard.querySelectorAll(".fm-footer-telemetry__metric-label").map((node) => node.textContent.trim());
      expect(energyLabels).toEqual(["Exchange", "Demag", "Zeeman", "Anisotropy", "DMI"]);
      const energyNumbers = energyCard.querySelectorAll(".fm-footer-telemetry__metric-number").map((node) => node.textContent.trim());
      expect(energyNumbers).toEqual(["2.2898e-17", "1.7986e-17", "-2.8337e-17", "-1.4134e-17", "0"]);

      const magCard = container.querySelector('[data-card="magnetization"]')!;
      const magNumbers = magCard.querySelectorAll(".fm-footer-telemetry__metric-number").map((node) => node.textContent.trim());
      expect(magNumbers[2]).toBe("0.000000");
      expect(magCard.querySelector(".fm-footer-telemetry__magnitude")).not.toBeNull();

      const copyVectorBtn = magCard.querySelector('[aria-label="Copy full-precision magnetization vector"]') as unknown as HTMLElement;
      expect(copyVectorBtn).not.toBeNull();
      expect(copyVectorBtn.getAttribute("aria-pressed")).toBeNull();
      await act(async () => {
        copyVectorBtn.click();
      });
      expect(hooks.copied.at(-1)).toContain("mx=0.0411");
      expect(hooks.copied.at(-1)).toContain("my=0.999");
      expect(container.querySelector(".fm-footer-telemetry__live-region")?.textContent).toContain("Copied Magnetization vector");

      const convCard = container.querySelector('[data-card="convergence"]')!;
      const convPill = convCard.querySelector(".fm-footer-telemetry__copy-pill");
      expect(convPill?.textContent).toBe("4.123e-4 T");
      const bounds = convCard.querySelectorAll(".fm-footer-telemetry__spark-bound").map((node) => node.textContent.trim());
      expect(bounds).toEqual(["9.20e-4 T", "4.12e-4 T"]);
      const sparkFrame = convCard.querySelector(".fm-footer-telemetry__spark-frame") as unknown as HTMLElement;
      expect(sparkFrame).not.toBeNull();
      await act(async () => {
        const keyEvent = Object.assign(new Event("keydown", { bubbles: true, cancelable: true }), { key: "ArrowLeft" });
        sparkFrame.dispatchEvent(keyEvent);
      });
      expect(convCard.querySelector(".fm-footer-telemetry__spark-readout")?.textContent).toContain("#81,100");
      expect(convCard.querySelector(".fm-footer-telemetry__copy-pill")?.textContent).toBe("9.200e-4 T");
    } finally {
      await act(async () => root.unmount());
      hooks.performance = null;
      hooks.solverStatus = null;
      hooks.scalarLatest = null;
      hooks.history = null;
      dom.restore();
    }
  });

  it("renders dedicated responsive boards for active antenna and eigensolve sub-views without LLG step counters", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const bus = new EventBus<KernelEventMap>();
    hooks.scene = { data: null, status: "idle" };

    const antennaExec = {
      session_id: "session-1",
      session_epoch: "session-1@1",
      request_scope_epoch: "scope-1",
      run_id: "run-1",
      runtime_state: "running",
      active_stage_index: 0,
      stages: [{
        index: 0,
        stage_id: "ant-1",
        antenna_solve_stage_id: "solve-1",
        status: "running",
        antenna_progress: {
          phase: "evaluating_field",
          completed_targets: 1_000,
          total_targets: 2_000,
          source_cells: 1_856,
          elapsed_seconds: 61,
        },
      }],
    } as unknown as StageExecutionResource;

    const eigenExec = {
      session_id: "session-1",
      session_epoch: "session-1@1",
      request_scope_epoch: "scope-1",
      run_id: "run-1",
      runtime_state: "running",
      active_stage_index: 0,
      active_stage_kind: "flat_eigenmodes",
      stages: [{
        index: 0,
        stage_id: "eig-1",
        kind: "flat_eigenmodes",
        label: "Eigenmodes",
        status: "running",
        progress_percent: 48,
        progress_label: "solving sparse LOBPCG",
      }],
    } as unknown as StageExecutionResource;

    try {
      await act(async () =>
        root.render(
          <FooterTelemetry
            bus={bus}
            status={telemetryStatus()}
            stageExecution={{ data: antennaExec, status: "ready" }}
            view="antenna"
          />,
        ),
      );
      expect(container.querySelector('[data-card="antenna-solve"]')).not.toBeNull();
      expect(container.querySelector('[data-card="antenna-workload"]')).not.toBeNull();
      expect(container.textContent).toContain("Evaluating Oersted field");
      expect(container.textContent).toContain("1,000 / 2,000");
      expect(container.textContent).toContain("1,856");
      expect(cardLabels(container)).not.toContain("Stage steps");

      await act(async () =>
        root.render(
          <FooterTelemetry
            bus={bus}
            status={telemetryStatus()}
            stageExecution={{ data: eigenExec, status: "ready" }}
            view="eigensolve"
          />,
        ),
      );
      expect(container.querySelector('[data-card="eigensolve-progress"]')).not.toBeNull();
      expect(container.querySelector('[data-card="eigensolve-solver"]')).not.toBeNull();
      expect(container.textContent).toContain("48%");
      expect(container.textContent).toContain("solving sparse LOBPCG");
      expect(container.textContent).toContain("Solving modes");
      expect(container.textContent).not.toContain("Not reported");
      expect(cardLabels(container)).not.toContain("Stage steps");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});
