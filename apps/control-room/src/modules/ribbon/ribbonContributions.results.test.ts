import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  analysisContextStore,
  ANALYZE_VIEWPORT_MODULE_ID,
  OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
} from "@/kernel/analysis";
import { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import { CommandRegistry } from "@/kernel/commands/CommandRegistry";
import type { CommandContext, CommandContribution } from "@/kernel/commands/commandTypes";
import { EventBus } from "@/kernel/events/EventBus";
import type { KernelEventMap } from "@/kernel/events/eventTypes";
import { LayoutController } from "@/kernel/layout/LayoutController";
import { SESSION_STATUS_RESOURCE_KEY } from "@/kernel/resources/useSessionStatus";
import { STUDY_RUNTIME_COMMANDS } from "@/kernel/runtime/studyRuntimeCommandContributions";
import { EMPTY_SELECTION, type Selection } from "@/kernel/selection/selectionTypes";
import { SelectionController } from "@/kernel/selection/SelectionController";
import { ObjectVisualizationController } from "@/kernel/visualization/ObjectVisualizationController";

import {
  RIBBON_COMMANDS,
  RIBBON_RESULTS_COMPARE_MODES_AB_COMMAND,
  RIBBON_RESULTS_COMPARE_RUNS_COMMAND,
  RIBBON_RESULTS_COPY_PYTHON_COMMAND,
  RIBBON_RESULTS_EXPORT_DATA_COMMAND,
  RIBBON_RESULTS_EXPORT_FIGURE_COMMAND,
  RIBBON_RESULTS_LAYOUT_2D_COMMAND,
  RIBBON_RESULTS_LAYOUT_3D_COMMAND,
  RIBBON_RESULTS_LAYOUT_CHARTS_COMMAND,
  RIBBON_RESULTS_LAYOUT_SPLIT_2D_COMMAND,
  RIBBON_RESULTS_LAYOUT_SPLIT_3D_COMMAND,
  RIBBON_RESULTS_OPEN_ANALYZE_COMMAND,
  RIBBON_RESULTS_OPEN_FOLDER_BATCH_COMMAND,
  RIBBON_RESULTS_OPEN_POSTPROCESS_COMMAND,
} from "./ribbonCommands";
import {
  ALL_TAB_CONTENT,
  buildAnalysisContextTabContent,
  buildRibbonTabContent,
  type RibbonBuildContext,
} from "./ribbonContributions";

function createTestRegistry(): CommandRegistry {
  const registry = new CommandRegistry();
  for (const cmd of [...RIBBON_COMMANDS, ...STUDY_RUNTIME_COMMANDS]) {
    if (!registry.get(cmd.id)) registry.register(cmd);
  }
  return registry;
}

function createBaseRibbonContext(
  layout: LayoutController,
  registry: CommandRegistry,
  selection: Selection = EMPTY_SELECTION,
): RibbonBuildContext {
  const visualization = new ObjectVisualizationController();
  return {
    commands: registry,
    commandContext: {
      layout,
      source: "ribbon",
    },
    selection,
    visualization,
    visualizationSnapshot: visualization.getSnapshot(),
  };
}

describe("Modular Results Ribbon tab & re-enabled Study->Analyze commands", () => {
  beforeEach(() => {
    analysisContextStore.reset();
  });

  afterEach(() => {
    analysisContextStore.reset();
  });

  it("renders real Analyze, Compare, Layout, and Export groups on Results tab with zero preview placeholders and zero Live 3D quantity leakage", () => {
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    const registry = createTestRegistry();
    const content = buildRibbonTabContent(
      "results",
      createBaseRibbonContext(layout, registry),
    );

    expect(content).toBeDefined();
    expect(content?.groups.map((g) => g.title)).toEqual([
      "Analyze",
      "Compare",
      "Layout",
      "Export",
    ]);

    const actions = content?.groups.flatMap((g) => g.actions) ?? [];
    expect(actions.every((a) => !a.preview)).toBe(true);
    expect(actions.map((a) => a.label)).toEqual([
      "Open in Analyze",
      "Postprocess .zarr / .h5",
      "Open Folder / Batch",
      "Compare Runs",
      "Mode A vs B",
      "Charts",
      "Analyze 2D",
      "Analyze 3D",
      "Split +2D",
      "Split +3D",
      "Publication Figure",
      "Copy Python",
      "Export Data",
    ]);

    // Live 3D quantity controls belong under View, never duplicated in Results.
    expect(content?.groups.some((g) => g.id === "quantity")).toBe(false);
    const viewGroups = ALL_TAB_CONTENT.view?.groups ?? [];
    expect(
      viewGroups
        .flatMap((g) => g.actions)
        .some((a) => a.id === "view-quantity"),
    ).toBe(true);
  });

  it("surfaces active AnalyzeModulePlugin.commands dynamically when Analyze viewport is active", () => {
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    const registry = createTestRegistry();
    const pluginCommands: CommandContribution[] = [
      {
        id: "analysis.dispersion.fit-ks",
        title: "Fit Kalinikos–Slavin",
        group: "dispersion",
        scope: "workspace",
        run: () => ({ status: "completed" }),
      },
      {
        id: "analysis.dispersion.detect-caustics",
        title: "Detect Caustics",
        group: "dispersion",
        scope: "workspace",
        isActive: () => true,
        run: () => ({ status: "completed" }),
      },
    ];

    const resultsTab = buildRibbonTabContent("results", {
      ...createBaseRibbonContext(layout, registry),
      isAnalyzeViewportActive: true,
      activeAnalyzeModule: {
        id: "analysis.dispersion",
        label: "Dispersion",
        commands: pluginCommands,
      },
    });

    const pluginGroup = resultsTab?.groups.find(
      (g) => g.id === "results-module:analysis.dispersion",
    );
    expect(pluginGroup?.title).toBe("Dispersion");
    expect(pluginGroup?.actions.map((a) => a.label)).toEqual([
      "Fit Kalinikos–Slavin",
      "Detect Caustics",
    ]);
    expect(pluginGroup?.actions[1]?.active).toBe(true);

    const contextTab = buildAnalysisContextTabContent({
      ...createBaseRibbonContext(layout, registry),
      isAnalyzeViewportActive: true,
      activeAnalyzeModule: {
        id: "analysis.dispersion",
        label: "Dispersion",
        commands: pluginCommands,
      },
    });
    expect(
      contextTab.groups.some((g) => g.id === "results-module:analysis.dispersion"),
    ).toBe(true);
  });

  it("executes Results Ribbon commands via AnalysisContextStore without creating illegal Live/Analyze companion splits", async () => {
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    const registry = createTestRegistry();
    const ctx: CommandContext = { layout, source: "ribbon" };

    const openRes = await registry.execute(RIBBON_RESULTS_OPEN_ANALYZE_COMMAND, ctx);
    expect(openRes.status).toBe("completed");
    expect(layout.get().activeViewportMainModuleId).toBe(ANALYZE_VIEWPORT_MODULE_ID);

    await registry.execute(RIBBON_RESULTS_OPEN_POSTPROCESS_COMMAND, ctx);
    expect(analysisContextStore.get().activeModuleId).toBe("analysis.postprocess");

    await registry.execute(RIBBON_RESULTS_OPEN_FOLDER_BATCH_COMMAND, ctx);
    expect(analysisContextStore.get().activeModuleId).toBe("analysis.runs");

    await registry.execute(RIBBON_RESULTS_COMPARE_RUNS_COMMAND, ctx);
    expect(analysisContextStore.get().pinnedCompareSources.length).toBeGreaterThanOrEqual(1);

    await registry.execute(RIBBON_RESULTS_LAYOUT_2D_COMMAND, ctx);
    expect(analysisContextStore.get().viewSurface).toBe("analyze-2d");
    expect(analysisContextStore.get().splitMode).toBe("solo");

    await registry.execute(RIBBON_RESULTS_LAYOUT_3D_COMMAND, ctx);
    expect(analysisContextStore.get().viewSurface).toBe("analyze-3d");

    await registry.execute(RIBBON_RESULTS_LAYOUT_SPLIT_2D_COMMAND, ctx);
    expect(analysisContextStore.get().splitMode).toBe("split-2d");

    await registry.execute(RIBBON_RESULTS_LAYOUT_SPLIT_3D_COMMAND, ctx);
    expect(analysisContextStore.get().splitMode).toBe("split-3d");

    await registry.execute(RIBBON_RESULTS_COMPARE_MODES_AB_COMMAND, ctx);
    expect(analysisContextStore.get().splitMode).toBe("compare-ab");

    await registry.execute(RIBBON_RESULTS_LAYOUT_CHARTS_COMMAND, ctx);
    expect(analysisContextStore.get().viewSurface).toBe("charts");
    expect(analysisContextStore.get().splitMode).toBe("solo");

    expect(
      (await registry.execute(RIBBON_RESULTS_EXPORT_FIGURE_COMMAND, ctx)).status,
    ).toBe("completed");
    expect(
      (await registry.execute(RIBBON_RESULTS_COPY_PYTHON_COMMAND, ctx)).status,
    ).toBe("completed");
    expect(
      (await registry.execute(RIBBON_RESULTS_EXPORT_DATA_COMMAND, ctx)).status,
    ).toBe("completed");

    // Never created a viewport-3d companion beside analysis-plots!
    expect(layout.get().viewportCompanion).toBeNull();
  });

  it("re-enables all 6 study.* analysis commands with real capability gates and routes them through analyze.openForSource", async () => {
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    const selection = new SelectionController(bus);
    const registry = createTestRegistry();

    // 1. study.open-dynamics-workbench
    const workbenchCtx: CommandContext = {
      layout,
      resourceData: {
        [SESSION_STATUS_RESOURCE_KEY]: {
          capabilities: { eigen_modes: true, frequency_response: true, binary_fields: true },
          domain: { discretization: "fem" },
          run: { run_id: "run-77" },
          session: { session_id: "sess-1" },
        },
      },
      source: "ribbon",
    };
    expect(registry.isEnabled("study.open-dynamics-workbench", workbenchCtx)).toBe(true);
    const wbRes = await registry.execute("study.open-dynamics-workbench", workbenchCtx);
    expect(wbRes.status).toBe("completed");
    expect(wbRes.commandId).toBe(OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID);
    expect(layout.get().activeViewportMainModuleId).toBe(ANALYZE_VIEWPORT_MODULE_ID);

    // 2. study.plot-selected-mode (disabled when capability is false, enabled with eigenmode selection)
    selection.set(
      {
        kind: "results.resonance.modal.mode",
        label: "Mode 1 · 12.03 GHz",
        nodeId: "results:mode:1",
        objectId: null,
        ref: {
          analysisRunId: "run-77",
          analysisStageId: "eigen_1",
          fieldId: "analysis:eigen:sample-0000:mode-0000",
          frequencyHz: 12.03e9,
          kind: "results.resonance.modal.mode",
          modeId: "mode-0",
          modeIndex: 0,
          nodeId: "results:mode:1",
          studyProduct: "modal_eigen",
          type: "frequency-domain",
        },
      },
      "explorer",
    );
    const modeCtx: CommandContext = { ...workbenchCtx, selection };
    expect(
      registry.isEnabled("study.plot-selected-mode", {
        ...modeCtx,
        resourceData: {
          [SESSION_STATUS_RESOURCE_KEY]: { capabilities: { eigen_modes: false } },
        },
      }),
    ).toBe(false);
    expect(registry.isEnabled("study.plot-selected-mode", modeCtx)).toBe(true);
    const modeRes = await registry.execute("study.plot-selected-mode", modeCtx);
    expect(modeRes.status).toBe("completed");
    expect(analysisContextStore.get().activeModuleId).toBe("analysis.eigensolve");
    expect(analysisContextStore.get().activeResultFieldRef?.fieldId).toBe(
      "analysis:eigen:sample-0000:mode-0000",
    );

    // 3. study.animate-phase (enabled now that activeResultFieldRef is set)
    expect(registry.isEnabled("study.animate-phase", modeCtx)).toBe(true);
    const animRes = await registry.execute("study.animate-phase", modeCtx);
    expect(animRes.status).toBe("completed");

    // 4. study.plot-selected-response-field
    selection.set(
      {
        kind: "results.resonance.driven.field",
        label: "Response · 9.75 GHz",
        nodeId: "results:resp:1",
        objectId: null,
        ref: {
          analysisRunId: "run-77",
          analysisStageId: "fmr_1",
          fieldId: "analysis:frequency-response:field-0001",
          frequencyHz: 9.75e9,
          frequencyIndex: 1,
          kind: "results.resonance.driven.field",
          nodeId: "results:resp:1",
          studyProduct: "driven_response",
          type: "frequency-domain",
        },
      },
      "explorer",
    );
    const respCtx: CommandContext = { ...workbenchCtx, selection };
    expect(registry.isEnabled("study.plot-selected-response-field", respCtx)).toBe(true);
    const respRes = await registry.execute("study.plot-selected-response-field", respCtx);
    expect(respRes.status).toBe("completed");
    expect(analysisContextStore.get().activeModuleId).toBe("analysis.resonance");

    // 5. study.compare-selected-peak
    expect(registry.isEnabled("study.compare-selected-peak", respCtx)).toBe(true);
    const cmpRes = await registry.execute("study.compare-selected-peak", respCtx);
    expect(cmpRes.status).toBe("completed");
    expect(analysisContextStore.get().splitMode).toBe("compare-ab");

    // 6. study.export-selected-metadata
    expect(registry.isEnabled("study.export-selected-metadata", respCtx)).toBe(true);
    const expRes = await registry.execute("study.export-selected-metadata", respCtx);
    expect(expRes.status).toBe("completed");
  });

  it("forwards context.api to openAnalyzeForSource from ribbon and study commands when moduleId is inferred", async () => {
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    const registry = createTestRegistry();
    const globalFetchSpy = vi.fn(() => {
      throw new Error("Default local backend fetch must NOT be called when context.api is bound");
    });
    vi.stubGlobal("fetch", globalFetchSpy);

    const observed: Array<{ url: string; auth: string | null }> = [];
    const remoteApi = new ControlRoomApi({
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
      authToken: "remote-cmd-token",
      baseUrl: "https://proxy.example/team/backend",
      expectedApiInstance: null,
      sessionId: "B",
      fetchImpl: async (input, init) => {
        const url =
          typeof input === "string"
            ? input
            : input instanceof URL
              ? input.toString()
              : input.url;
        observed.push({
          url,
          auth: new Headers(init?.headers).get("authorization"),
        });
        if (url.endsWith("/trajectories/list")) {
          return new Response(
            JSON.stringify({
              trajectories: [
                {
                  path: "/remote/run-b/m_t.zarr",
                  name: "m_t.zarr",
                  format: "zarr_v3",
                  size_bytes: 1024,
                  source: "session",
                  run_id: "run-b",
                  session_id: "B",
                },
              ],
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }
        return new Response(
          JSON.stringify({
            items: [],
            revision: "1",
            run_id: "run-b",
            schema_version: "1",
            status: "ready",
            total_count: 0,
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      },
    });

    try {
      const ctx: CommandContext = {
        api: remoteApi,
        layout,
        resourceData: {
          [SESSION_STATUS_RESOURCE_KEY]: {
            capabilities: { eigen_modes: false, frequency_response: false, binary_fields: true },
            domain: { discretization: "fdm" },
            run: { run_id: "run-b" },
            session: { session_id: "B" },
          },
        },
        source: "ribbon",
      };

      const ribbonRes = await registry.execute(RIBBON_RESULTS_OPEN_ANALYZE_COMMAND, ctx);
      expect(ribbonRes.status).toBe("completed");
      expect(analysisContextStore.get().activeModuleId).toBe("analysis.postprocess");

      const beforeStudy = observed.length;
      const studyRes = await registry.execute("study.open-dynamics-workbench", ctx);
      expect(studyRes.status).toBe("completed");
      expect(observed.length).toBeGreaterThan(beforeStudy);

      expect(globalFetchSpy).not.toHaveBeenCalled();
      expect(observed.map((entry) => entry.url)).toContain(
        "https://proxy.example/team/backend/v2/sessions/B/analysis/postprocessing/trajectories/list",
      );
      expect(observed.some((entry) => entry.url.includes("/sessions/current/"))).toBe(false);
      for (const entry of observed) {
        expect(entry.auth).toBe("Bearer remote-cmd-token");
      }
    } finally {
      vi.unstubAllGlobals();
    }
  });
});
