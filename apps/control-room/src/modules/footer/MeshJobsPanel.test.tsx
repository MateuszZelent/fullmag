import { act } from "react";
import { createRoot } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { installSimulationPreparationTestDom } from "@/kernel/layout/simulationPreparationTestDom.test-support";

import type { MeshJobsModel } from "./meshJobsModel";
import { MeshJobsPanelView } from "./MeshJobsPanel";
import type {
  ProblemsProjectionModel,
  ProblemTargetAction,
} from "./operationsProblemsModel";
import { ProblemsPanelView } from "./OperationsProblemsPanel";
import type { RunProgressModel } from "./runProgressModel";
import { RunProgressView } from "./RunProgressPanel";

const sampleMeshModel: MeshJobsModel = {
  activeTitle: "Running study_domain mesh build",
  historyRows: [
    {
      id: "mesh-history-test-1",
      elements: "120",
      mesh: "mesh-2",
      nodes: "80",
      reason: "shared-domain",
      target: "study_domain",
    },
  ],
  latestRows: [{ label: "Scene revision", value: "7" }],
  logRows: [
    {
      level: "info",
      message: "Gmsh: generating 3D tetrahedral mesh",
      time: "00:00:02",
    },
  ],
  phaseRows: [
    {
      detail: "Gmsh",
      durationMs: null,
      id: "gmsh_meshing",
      label: "Gmsh Meshing",
      progressLabel: null,
      progressPercent: 50,
      status: "running",
    },
  ],
  publishedRows: [{ label: "Mesh revision", value: "42" }],
  viewportRows: [{ label: "Rendered mesh revision", value: "42" }],
};

const activeRunModel: RunProgressModel = {
  activity: [
    {
      atMs: 2_500,
      detail: "Airbox padding clipped",
      durationMs: null,
      id: "prep:warn",
      operationId: null,
      source: "Preparation",
      status: null,
      text: "Geometry padding warning",
      tone: "warning",
    },
    {
      atMs: 900,
      detail: "CUDA out of memory",
      durationMs: 1_200,
      id: "command:cmd-1",
      operationId: "command:cmd-1",
      source: "Command",
      status: "failed",
      text: "run_study",
      tone: "danger",
    },
  ],
  completedStages: 1,
  endedAtMs: null,
  failure: "CUDA out of memory",
  focus: "Stage 2 of 2: Relaxation",
  gaps: [],
  headline: "Failed",
  overallPercent: 50,
  phase: "failed",
  runId: "run-42",
  startedAtMs: 1_000,
  steps: [
    {
      children: [],
      durationMs: 2_000,
      endedAtMs: 3_000,
      id: "stage:s0",
      kind: "stage",
      message: "Converged: torque tolerance reached",
      messageTone: "success",
      metric: null,
      ordinal: 1,
      percent: 100,
      progressLabel: null,
      startedAtMs: 1_000,
      state: "completed",
      subtitle: "Relaxation",
      title: "Initial relax",
    },
    {
      children: [],
      durationMs: null,
      endedAtMs: null,
      id: "stage:s1",
      kind: "stage",
      message: "CUDA out of memory",
      messageTone: "danger",
      metric: { label: "Max torque", target: "1.00e-5 A/m", value: "3.20e-3 A/m" },
      ordinal: 2,
      percent: 40,
      progressLabel: "step 42",
      startedAtMs: 3_000,
      state: "failed",
      subtitle: null,
      title: "Relaxation",
    },
  ],
  totalStages: 2,
};

const sampleProblemsModel: ProblemsProjectionModel = {
  errorCount: 2,
  gaps: ["Commands: showing stale published data"],
  infoCount: 0,
  rows: [
    {
      blocks: ["mesh"],
      code: "GEOMETRY_SELF_INTERSECTION",
      detail: "body · features/union-1",
      geometryPath: "features/union-1",
      id: "geometry:g-1",
      message: "Union produced a self-intersection.",
      objectId: "body",
      revision: "12",
      severity: "error",
      source: "Geometry",
      targetAction: {
        kind: "focus-object",
        label: "Focus object",
        objectId: "body",
      },
    },
    {
      code: "MESH_BUILD_FAILED",
      detail: "Last good: mesh-good-7; scene revision 12",
      id: "mesh:22",
      message: "candidate quality certificate rejected",
      revision: "22",
      severity: "error",
      source: "Mesh",
      targetAction: {
        kind: "open-operations",
        label: "View in Operations",
        reason: "MESH_BUILD_FAILED",
      },
    },
    {
      code: "THIN_FEATURE",
      detail: "Scene-wide geometry diagnostic",
      id: "geometry:g-2",
      message: "Thin feature may require local refinement.",
      revision: "12",
      severity: "warning",
      source: "Geometry",
      targetAction: null,
    },
  ],
  warningCount: 1,
};

describe("MeshJobsPanel", () => {
  it("renders all production mesh job sections with unified glass-card classes", () => {
    const html = renderToStaticMarkup(
      <MeshJobsPanelView
        activeStatus="ready"
        historyCount={1}
        model={sampleMeshModel}
      />,
    );

    expect(html).toContain("Active Build");
    expect(html).toContain("Pipeline");
    expect(html).toContain("Published Output");
    expect(html).toContain("Latest Success");
    expect(html).toContain("Build History");
    expect(html).toContain("Viewport Delivery");
    expect(html).toContain("Build Log");
    expect(html).toContain("Mesh build log filters");
    expect(html).toContain("Copy visible log");
    expect(html).toContain("Gmsh: generating 3D tetrahedral mesh");
    expect(html).toContain("fm-footer-card");
    expect(html).not.toContain("fm-footer-diagnostics__");
  });

  it("collapses empty pipeline and history sections into compact empty strips and shows error jump", () => {
    const html = renderToStaticMarkup(
      <MeshJobsPanelView
        activeStatus="error"
        historyCount={0}
        onOpenProblems={() => {}}
        model={{
          ...sampleMeshModel,
          activeTitle: "No active mesh build",
          historyRows: [],
          lastBuildError: "Gmsh failed on self-intersecting face",
          phaseRows: [],
        }}
      />,
    );

    expect(html).toContain("No active mesh pipeline phases.");
    expect(html).toContain("No recorded mesh builds yet.");
    expect(html).toContain("Last build error");
    expect(html).toContain("Gmsh failed on self-intersecting face");
    expect(html).toContain("View in Problems");

    // R2-VISUAL-1: when activeStatus is HTTP "ready" alongside lastBuildError, badge must show "failed" instead of contradicting "ready"
    const failedWithReadyHttp = renderToStaticMarkup(
      <MeshJobsPanelView
        activeStatus="ready"
        historyCount={0}
        onOpenProblems={() => {}}
        model={{
          ...sampleMeshModel,
          activeTitle: "No active mesh build",
          historyRows: [],
          lastBuildError: "Gmsh failed on self-intersecting face",
          phaseRows: [],
        }}
      />,
    );
    expect(failedWithReadyHttp).toContain('data-tone="danger"');
    expect(failedWithReadyHttp).toContain(">failed<");
    expect(failedWithReadyHttp).not.toContain(">ready<");
  });

  it("renders a Cancel build action when an active build can be cancelled", async () => {
    const onCancelBuild = vi.fn();
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    try {
      await act(async () => {
        root.render(
          <MeshJobsPanelView
            activeStatus="running"
            historyCount={1}
            model={sampleMeshModel}
            onCancelBuild={onCancelBuild}
          />,
        );
      });
      const cancelBtn = Array.from(container.querySelectorAll("button")).find((btn) =>
        btn.textContent?.includes("Cancel build"),
      );
      expect(cancelBtn).toBeTruthy();
      await act(async () => {
        cancelBtn!.click();
      });
      expect(onCancelBuild).toHaveBeenCalledTimes(1);
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});

describe("RunProgressView", () => {
  it("renders a compact glass empty state when idle and switches cleanly to Mesh builds", async () => {
    const idleModel: RunProgressModel = {
      activity: [],
      completedStages: 0,
      endedAtMs: null,
      failure: null,
      focus: null,
      gaps: [],
      headline: "Not running",
      overallPercent: null,
      phase: "idle",
      runId: null,
      startedAtMs: null,
      steps: [],
      totalStages: 0,
    };

    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () => {
        root.render(
          <RunProgressView
            model={idleModel}
            renderMeshPanel={() => <div data-testid="mesh-stub">Mesh stub mounted</div>}
          />,
        );
      });

      expect(container.querySelector('[data-footer-panel="operations"]')?.className).toContain("fm-footer-pane");
      expect(container.textContent).toContain("No run in this session yet");
      expect(container.querySelector(".fm-run-progress__empty-card")).not.toBeNull();
      expect(container.textContent).not.toContain("Mesh stub mounted");

      const meshToggle = container.querySelector<HTMLButtonElement>(".fm-run-progress__mesh-toggle");
      expect(meshToggle?.getAttribute("aria-pressed")).toBe("false");
      await act(async () => meshToggle?.click());
      expect(meshToggle?.getAttribute("aria-pressed")).toBe("true");
      expect(container.textContent).toContain("Mesh stub mounted");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("supports activity filtering, follow toggle, copy summary, and jump to Problems on error", async () => {
    const onOpenProblems = vi.fn();
    const writeText = vi.fn().mockResolvedValue(undefined);
    const dom = installSimulationPreparationTestDom();
    Object.defineProperty(globalThis.navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () => {
        root.render(
          <RunProgressView
            model={activeRunModel}
            onOpenProblems={onOpenProblems}
          />,
        );
      });

      expect(container.querySelector('[data-operation-id="command:cmd-1"]')).not.toBeNull();
      expect(container.querySelector('[data-step-id="stage:s1"]')).not.toBeNull();
      // Activity filters live inside the single merged header row so compact docks show live rows immediately
      expect(
        container
          .querySelector(".fm-run-progress__activity-header")
          ?.querySelector('[aria-label="Activity filters"]'),
      ).not.toBeNull();

      // Quick jump to Problems works from toolbar and failure alert
      const problemsButton = container.querySelector<HTMLButtonElement>(".fm-run-progress__problems-jump");
      expect(problemsButton).not.toBeNull();
      await act(async () => problemsButton?.click());
      expect(onOpenProblems).toHaveBeenCalledTimes(1);

      // Copy summary is a one-shot action button (no aria-pressed)
      const copyBtn = container.querySelector<HTMLButtonElement>(".fm-run-progress__copy-summary");
      expect(copyBtn?.getAttribute("aria-pressed")).toBeNull();
      await act(async () => copyBtn?.click());
      expect(writeText).toHaveBeenCalledTimes(1);
      expect(writeText.mock.calls[0]?.[0]).toContain("Operations: Failed");
      expect(writeText.mock.calls[0]?.[0]).toContain("CUDA out of memory");

      // Filter activity by Warnings
      const warningsChip = Array.from(
        container.querySelectorAll<HTMLButtonElement>(".fm-run-progress__activity-chip"),
      ).find((button) => button.textContent?.includes("Warnings"));
      await act(async () => warningsChip?.click());
      expect(container.querySelectorAll(".fm-run-progress__event")).toHaveLength(1);
      expect(container.textContent).toContain("Geometry padding warning");

      // Follow toggle flips aria-pressed
      const followBtn = Array.from(
        container.querySelectorAll<HTMLButtonElement>(".fm-run-progress__activity-chip"),
      ).find((button) => button.textContent?.includes("Follow"));
      expect(followBtn?.getAttribute("aria-pressed")).toBe("true");
      await act(async () => followBtn?.click());
      expect(followBtn?.getAttribute("aria-pressed")).toBe("false");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("collapses empty activity pane into a compact tray when only steps exist", () => {
    const html = renderToStaticMarkup(
      <RunProgressView
        model={{ ...activeRunModel, activity: [], failure: null, phase: "running" }}
      />,
    );

    expect(html).toContain('data-layout="steps-only"');
    expect(html).toContain("fm-footer-tray");
    expect(html).toContain("0 entries");
  });
});

describe("ProblemsPanelView", () => {
  it("renders crisp healthy empty state when there are zero problems", () => {
    const html = renderToStaticMarkup(
      <ProblemsPanelView
        model={{ errorCount: 0, gaps: [], infoCount: 0, rows: [], warningCount: 0 }}
      />,
    );

    expect(html).toContain('data-footer-panel="problems"');
    expect(html).toContain("fm-footer-pane");
    expect(html).toContain("No published problems.");
    expect(html).toContain("Geometry, mesh, preparation, and command checks are clear.");
    expect(html).not.toContain("fm-footer-diagnostics__");
  });

  it("supports severity filter chips, search, expandable full details, copy report, and source jump", async () => {
    const onNavigate = vi.fn<(action: ProblemTargetAction) => void>();
    const writeText = vi.fn().mockResolvedValue(undefined);
    const dom = installSimulationPreparationTestDom();
    Object.defineProperty(globalThis.navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () => {
        root.render(
          <ProblemsPanelView model={sampleProblemsModel} onNavigate={onNavigate} />,
        );
      });

      expect(container.querySelectorAll(".fm-problems__item")).toHaveLength(3);
      expect(container.querySelector('[data-problem-id="geometry:g-1"]')).not.toBeNull();
      expect(container.textContent).toContain("Projection incomplete");

      // Expand first item to inspect full details without truncation
      const toggleBtn = container.querySelector<HTMLButtonElement>(".fm-problems__toggle");
      expect(toggleBtn?.getAttribute("aria-expanded")).toBe("false");
      await act(async () => toggleBtn?.click());
      expect(toggleBtn?.getAttribute("aria-expanded")).toBe("true");
      expect(container.querySelector(".fm-problems__detail")?.textContent).toContain("features/union-1");
      expect(container.querySelector(".fm-problems__detail")?.textContent).toContain("body");

      // Trigger jump action on geometry issue
      const jumpBtn = container.querySelector<HTMLButtonElement>(".fm-problems__jump");
      await act(async () => jumpBtn?.click());
      expect(onNavigate).toHaveBeenCalledWith({
        kind: "focus-object",
        label: "Focus object",
        objectId: "body",
      });

      // Filter by Warnings chip
      const warningsChip = Array.from(
        container.querySelectorAll<HTMLButtonElement>(".fm-problems__chip"),
      ).find((button) => button.textContent?.includes("Warnings"));
      expect(warningsChip?.getAttribute("aria-pressed")).toBe("false");
      await act(async () => warningsChip?.click());
      expect(warningsChip?.getAttribute("aria-pressed")).toBe("true");
      expect(container.querySelectorAll(".fm-problems__item")).toHaveLength(1);
      expect(container.textContent).toContain("THIN_FEATURE");

      // Copy report button has no aria-pressed and copies filtered report + gaps
      const copyReportBtn = container.querySelector<HTMLButtonElement>(".fm-problems__copy-report");
      expect(copyReportBtn?.getAttribute("aria-pressed")).toBeNull();
      await act(async () => copyReportBtn?.click());
      expect(writeText).toHaveBeenCalledTimes(1);
      expect(writeText.mock.calls[0]?.[0]).toContain("THIN_FEATURE");
      expect(writeText.mock.calls[0]?.[0]).toContain("Projection gaps:");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("hides Run-only elapsed clock and headline when Mesh builds view is active so narrow toolbars never clip left characters (R-UI-6)", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () => {
        root.render(
          <RunProgressView
            model={{ ...activeRunModel, endedAtMs: 5_000 }}
            renderMeshPanel={() => <div data-testid="mesh-stub">Mesh builds body</div>}
          />,
        );
      });

      // On Run view: headline, focus, progress, and elapsed clock are visible
      expect(container.querySelector(".fm-run-progress__headline")).not.toBeNull();
      expect(container.querySelector(".fm-run-progress__clock")).not.toBeNull();

      // Switch to Mesh builds view: Run-only left telemetry hides cleanly, Copy summary keeps aria-label
      const meshToggle = container.querySelector<HTMLButtonElement>(
        ".fm-run-progress__mesh-toggle",
      );
      await act(async () => meshToggle?.click());

      expect(container.querySelector(".fm-run-progress__headline")).toBeNull();
      expect(container.querySelector(".fm-run-progress__focus")).toBeNull();
      expect(container.querySelector(".fm-run-progress__overall")).toBeNull();
      expect(container.querySelector(".fm-run-progress__clock")).toBeNull();
      expect(
        container
          .querySelector(".fm-run-progress__copy-summary")
          ?.getAttribute("aria-label"),
      ).toBe("Copy summary");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});
