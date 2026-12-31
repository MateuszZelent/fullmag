import { readFileSync } from "node:fs";
import path from "node:path";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import {
  ALL_TAB_CONTENT,
  buildAnalysisContextTabContent,
  buildRibbonTabContent,
  resolveRibbonVisualizationTarget,
  ribbonTabHasContent,
  stripRibbonPlaceholders,
} from "./ribbonContributions";
import {
  RIBBON_CROSS_SECTION_BEGIN_DRAFT_COMMAND,
  RIBBON_COMMANDS,
  RIBBON_PHYSICS_CREATE_FIELD_DRIVE_COMMAND,
  RIBBON_PHYSICS_CREATE_MASK_ANTENNA_COMMAND,
  RIBBON_PHYSICS_CREATE_FROZEN_SPINS_COMMAND,
  RIBBON_PHYSICS_SELECT_INTERACTION_COMMAND,
  RIBBON_VISUALIZATION_APPLY_GLOBAL_QUANTITY_COMMAND,
  RIBBON_VISUALIZATION_PATCH_AIRBOX_COMMAND,
  RIBBON_VISUALIZATION_PATCH_TARGET_COMMAND,
  RIBBON_VISUALIZATION_RESET_AIRBOX_COMMAND,
  RIBBON_SELECTION_FOCUS_AIRBOX_COMMAND,
  isVisualizationTargetKind,
  visualizationTargetCommandInput,
} from "./ribbonCommands";
import { RibbonGroupsRow } from "./RibbonGroupsRow";
import { resolveRibbonActionTriggerState, resolveRibbonIconColor } from "./RibbonGroupsRow.model";
import { RIBBON_TABS, type RibbonMenuNode, type RibbonTabContent } from "./ribbonTypes";
import { RibbonTabStrip } from "./RibbonTabStrip";
import { RibbonTargetBarControl } from "./RibbonTargetBarControl";
import {
  MESHING_CAPABILITIES_PATH,
  MODEL_GEOMETRY_VALIDATION_PATH,
  MODEL_SCENE_PATH,
  MODEL_READINESS_PATH,
  SIMULATION_COMMANDS_PATH,
  SIMULATION_PREPARATION_PATH,
  SIMULATION_SOLVER_STATUS_PATH,
  SIMULATION_STAGES_EXECUTION_PATH,
  VISUALIZATION_STATE_PATH,
} from "@/kernel/api/apiPaths";
import type {
  VisualizationStatePatch,
  VisualizationStateResource,
} from "@/kernel/api/apiTypes";
import { CommandRegistry } from "@/kernel/commands/CommandRegistry";
import { ObjectMoveToolController } from "@/kernel/authoring/ObjectMoveToolController";
import { EventBus } from "@/kernel/events/EventBus";
import type { KernelEventMap } from "@/kernel/events/eventTypes";
import { LayoutController } from "@/kernel/layout/LayoutController";
import { SelectionController } from "@/kernel/selection/SelectionController";
import { AnalysisFieldOverlayController } from "@/kernel/visualization/AnalysisFieldOverlayController";
import type { CommandContext } from "@/kernel/commands/commandTypes";
import { SESSION_STATUS_RESOURCE_KEY } from "@/kernel/resources/useSessionStatus";
import { activeLaneCapabilityFixture } from "@/kernel/resources/activeLaneCapabilityFixture.testSupport";
import { visualizationTargetIdForSceneObject } from "@/kernel/selection/selectionTypes";
import { STUDY_RUNTIME_COMMANDS } from "@/kernel/runtime/studyRuntimeCommandContributions";
import {
  AIRBOX_VISUALIZATION_TARGET,
  FDM_UNIVERSE_OUTSIDE_SUPPORT_TARGET,
  ObjectVisualizationController,
} from "@/kernel/visualization/ObjectVisualizationController";
import { VISUALIZATION_TARGET_COMMANDS } from "@/kernel/visualization/visualizationCommandContributions";
import {
  crossSectionWorkspaceStore,
  resetCrossSectionWorkspaceForTests,
} from "@/kernel/workspace/crossSectionWorkspace";

import { GEOMETRY_LIFECYCLE_COMMANDS } from "@/kernel/authoring/geometryLifecycleCommandContributions";
import { MAGNETIZATION_TEXTURE_COMMANDS } from "@/kernel/authoring/magnetization-texture/commands";
import { REGION_COMMANDS } from "@/kernel/authoring/regionCommandContributions";
import { SHELL_COMMANDS } from "@/kernel/layout/shellCommands";
import { ANALYSIS_FIELD_OVERLAY_COMMANDS } from "@/kernel/visualization/analysisFieldOverlayCommandContributions";
import { ALL_MODULES } from "@/modules/registry";

const READY_MODEL_READINESS = {
  blockers: [],
  checks: [],
  ready_to_export: true,
  ready_to_run: true,
  scene_revision: 1,
};

type DeepPartial<T> = {
  [K in keyof T]?: T[K] extends object ? DeepPartial<T[K]> : T[K];
};

function createRibbonCommandRegistry(): CommandRegistry {
  const registry = new CommandRegistry();
  for (const command of [...RIBBON_COMMANDS, ...VISUALIZATION_TARGET_COMMANDS]) {
    registry.register(command);
  }
  return registry;
}

function createControlRoomCommandRegistry(): CommandRegistry {
  const registry = new CommandRegistry();
  for (const command of [
    ...SHELL_COMMANDS,
    ...GEOMETRY_LIFECYCLE_COMMANDS,
    ...STUDY_RUNTIME_COMMANDS,
    ...MAGNETIZATION_TEXTURE_COMMANDS,
    ...REGION_COMMANDS,
    ...VISUALIZATION_TARGET_COMMANDS,
    ...ANALYSIS_FIELD_OVERLAY_COMMANDS,
    ...RIBBON_COMMANDS,
  ]) {
    if (!registry.get(command.id)) registry.register(command);
  }
  for (const manifest of ALL_MODULES) {
    for (const command of manifest.contributes?.commands ?? []) {
      if (!registry.get(command.id)) registry.register(command);
    }
  }
  return registry;
}

function selectedMeshObject() {
  return {
    kind: "object.mesh" as const,
    label: "Box mesh",
    moduleSource: "test",
    nodeId: "model:object:box:mesh",
    objectId: "box",
    ref: {
      kind: "object.mesh" as const,
      nodeId: "model:object:box:mesh",
      objectId: "box",
      type: "scene-object" as const,
      visualizationTargetId: visualizationTargetIdForSceneObject("box"),
    },
  };
}

function ribbonActiveLane(discretization: "fdm" | "fem"): ReturnType<typeof activeLaneCapabilityFixture> {
  const activeLane = activeLaneCapabilityFixture();
  return {
    ...activeLane,
    authored: { ...activeLane.authored, backend: discretization, discretization },
    requested: { ...activeLane.requested, backend: discretization, discretization },
    resolved: { ...activeLane.resolved!, backend: discretization, discretization },
    source: { ...activeLane.source, engine_id: `${discretization}_cpu_reference` },
    operations: {
      ...activeLane.operations,
      grid_build: {
        ...activeLane.operations.grid_build,
        state: discretization === "fdm" ? "supported" as const : "unsupported" as const,
        reason_code: discretization === "fdm" ? "capability_supported" : "capability_unsupported",
        reason: "Grid building follows the resolved planner lane.",
      },
      "interaction.frozen_spins": {
        state: discretization === "fdm" ? "supported" as const : "unsupported" as const,
        reason_code: discretization === "fdm" ? "capability_supported" : "capability_unsupported",
        reason: "Frozen spins are available on the resolved FDM lane only.",
        requires: ["discretization:fdm"],
      },
      shared_mesh_build: {
        state: discretization === "fem" ? "supported" as const : "unsupported" as const,
        reason_code: discretization === "fem" ? "capability_supported" : "capability_unsupported",
        reason: "Shared meshing follows the resolved planner lane.",
        requires: ["discretization:fem"],
      },
    },
  };
}

function femRibbonSessionStatus() {
  return {
    capabilities: { active_lane: ribbonActiveLane("fem") },
    domain: { discretization: "fem" as const },
    resources: { field_revision: 1, fields_revision: 1 },
  };
}

type RibbonNodeTestContext = Omit<
  Partial<CommandContext>,
  "api" | "resources" | "selection"
> & {
  api?: unknown;
  resources?: unknown;
  selection?: unknown;
  visualizationState?: VisualizationStateResource | null;
  commandContext?: Partial<CommandContext> & {
    visualizationState?: VisualizationStateResource | null;
  };
};

async function runRibbonNode(
  node: RibbonMenuNode,
  value: unknown,
  context: RibbonNodeTestContext,
) {
  const registry = createRibbonCommandRegistry();
  const commandContext =
    context.commandContext && typeof context.commandContext === "object"
      ? { ...context.commandContext, ...context }
      : context;
  const staticSelection =
    commandContext.selection &&
    typeof commandContext.selection === "object" &&
    !("get" in commandContext.selection) &&
    !("set" in commandContext.selection);
  const selection = staticSelection
    ? ({
        get: () => commandContext.selection,
      } as unknown as CommandContext["selection"])
    : (commandContext.selection as CommandContext["selection"]);
  const resourceData =
    commandContext.visualizationState &&
    !commandContext.resourceData?.[VISUALIZATION_STATE_PATH]
      ? {
          ...commandContext.resourceData,
          [VISUALIZATION_STATE_PATH]: commandContext.visualizationState,
        }
      : commandContext.resourceData;
  const commandId =
    "commandId" in node && typeof node.commandId === "string"
      ? node.commandId
      : node.id;
  const commandInput =
    "commandInput" in node && typeof node.commandInput === "function"
      ? node.commandInput(value as never)
      : "commandInput" in node && node.commandInput !== undefined
        ? node.commandInput
        : value;
  const result = await registry.execute(
    commandId,
    {
      source: "test",
      ...commandContext,
      resourceData,
      selection,
    } as CommandContext,
    commandInput,
  );
  expect(result, result.message).toMatchObject({ status: "completed" });
}

function clickableRibbonCommandGaps(content: NonNullable<ReturnType<typeof buildRibbonTabContent>>, commands: CommandRegistry): string[] {
  const gaps: string[] = [];

  for (const group of content.groups) {
    for (const action of group.actions) {
      const actionPath = `${content.tabId}/${group.id}/${action.id}`;
      const triggerState = resolveRibbonActionTriggerState({
        disabled: action.disabled,
        hasMenu: Boolean(action.menu?.length),
        splitButton: action.splitButton,
      });
      if (
        !triggerState.disabled &&
        (triggerState.runsActionFromButton ||
          triggerState.runsActionFromSplitBody)
      ) {
        const commandId = action.commandId ?? action.id;
        if (!commands.get(commandId)) {
          gaps.push(`${actionPath} -> ${commandId}`);
        }
      }
      for (const gap of clickableRibbonMenuCommandGaps(
        action.menu ?? [],
        commands,
        actionPath,
        triggerState.disabled,
      )) {
        gaps.push(gap);
      }
    }
  }

  return gaps;
}

function clickableRibbonMenuCommandGaps(
  nodes: readonly RibbonMenuNode[],
  commands: CommandRegistry,
  parentPath: string,
  parentDisabled: boolean,
): string[] {
  if (parentDisabled) return [];
  const gaps: string[] = [];

  for (const node of nodes) {
    const nodePath = `${parentPath}/${node.id}`;
    if (node.type === "label" || node.type === "separator" || node.type === "status") {
      continue;
    }
    if (node.type === "submenu") {
      gaps.push(
        ...clickableRibbonMenuCommandGaps(
          node.nodes,
          commands,
          nodePath,
          Boolean(node.disabled),
        ),
      );
      continue;
    }
    if (node.type === "radio-group") {
      if (node.disabled) continue;
      for (const item of node.items) {
        if (item.disabled) continue;
        const commandId = item.commandId ?? node.commandId ?? node.id;
        if (!commands.get(commandId)) {
          gaps.push(`${nodePath}:${item.value} -> ${commandId}`);
        }
      }
      continue;
    }
    if (node.disabled) continue;
    const commandId = node.commandId ?? node.id;
    if (!commands.get(commandId)) {
      gaps.push(`${nodePath} -> ${commandId}`);
    }
  }

  return gaps;
}

describe("ribbon structure", () => {
  it("accepts the FDM domain only as a viewport-local visualization target kind", () => {
    expect(isVisualizationTargetKind("fdm-domain")).toBe(true);
    expect(isVisualizationTargetKind("not-a-target")).toBe(false);
  });

  it("routes selected mesh parts through the canonical visualization target resolver", () => {
    const target = resolveRibbonVisualizationTarget({
      sceneObjectIds: new Set(),
      selectedMeshPart: {
        geometry_id: "projection-film",
        id: "part-film",
        object_id: null,
      },
      selection: {
        kind: "mesh-part",
        label: "Film mesh",
        moduleSource: "test",
        nodeId: "part-film",
        objectId: "projection-film",
        ref: {
          kind: "mesh-part",
          nodeId: "part-film",
          objectId: "projection-film",
          type: "mesh-part",
          visualizationTargetId: "mesh-part:part-film",
        },
      },
      visualizationState: {
        targets: {
          airbox: {},
          objects: [],
          parts: [{ scope: "part", scope_id: "part-film" }],
        },
      } as never,
    });

    expect(target).toMatchObject({ id: "part-film", kind: "part" });
    expect(target && `part:${target.id}`).toBe("part:part-film");
  });

  it("keeps a selected mesh part scoped to the part before its manifest arrives", () => {
    expect(
      resolveRibbonVisualizationTarget({
        sceneObjectIds: new Set(),
        selectedMeshPart: null,
        selection: {
          kind: "mesh-part",
          label: "Film mesh",
          moduleSource: "test",
          nodeId: "part-film",
          objectId: "projection-film",
          ref: {
            kind: "mesh-part",
            nodeId: "part-film",
            objectId: "projection-film",
            type: "mesh-part",
            visualizationTargetId: "mesh-part:part-film",
          },
        },
        visualizationState: null,
      }),
    ).toMatchObject({ id: "part-film", kind: "part" });
  });

  it("preserves canonical object ownership and scene-validated geometry aliases for selected mesh parts", () => {
    const selection = {
      kind: "mesh-part",
      label: "Film mesh",
      moduleSource: "test",
      nodeId: "part-film",
      objectId: "projection-film",
      ref: {
        kind: "mesh-part" as const,
        nodeId: "part-film",
        objectId: "projection-film",
        type: "mesh-part" as const,
        visualizationTargetId: "mesh-part:part-film" as const,
      },
    };

    expect(
      resolveRibbonVisualizationTarget({
        sceneObjectIds: new Set(["projection-film"]),
        selectedMeshPart: { id: "part-film", object_id: "projection-film" },
        selection,
        visualizationState: { targets: { airbox: {}, objects: [], parts: [] } } as never,
      }),
    ).toMatchObject({ id: "object:projection-film", kind: "object" });
    expect(
      resolveRibbonVisualizationTarget({
        sceneObjectIds: new Set(["projection-film"]),
        selectedMeshPart: { geometry_id: "projection-film", id: "part-film", object_id: null },
        selection,
        visualizationState: { targets: { airbox: {}, objects: [], parts: [] } } as never,
      }),
    ).toMatchObject({ id: "object:projection-film", kind: "object" });
  });

  it("defines visible content and dropdown structure for every ribbon tab", () => {
    for (const tab of RIBBON_TABS) {
      const content = ALL_TAB_CONTENT[tab.id];

      expect(content, tab.id).toBeDefined();
      expect(content.groups.length, tab.id).toBeGreaterThan(0);
      expect(
        content.groups.some((group) =>
          group.actions.some((action) => action.menu && action.menu.length > 0),
        ),
        tab.id,
      ).toBe(true);
    }
  });

  it("keeps field state save and load in the Home project group", () => {
    const homeProjectActions = ALL_TAB_CONTENT.home.groups
      .find((group) => group.id === "project")
      ?.actions.map((action) => action.id);
    const studyControlActions = ALL_TAB_CONTENT.study.groups
      .find((group) => group.id === "control")
      ?.actions.map((action) => action.id);

    expect(homeProjectActions).toEqual(
      expect.arrayContaining([
        "study.save-field-state",
        "study.load-field-state",
      ]),
    );
    expect(studyControlActions).not.toEqual(
      expect.arrayContaining([
        "study.save-field-state",
        "study.load-field-state",
      ]),
    );
  });

  it("keeps viewport surface selection out of Workspace while preserving its commands", () => {
    const commands = createControlRoomCommandRegistry();
    const layout = {
      get: () => ({
        activeViewportMainModuleId: "viewport-3d",
        panelVisible: {
          bottom: true,
          left: true,
          right: true,
        },
      }),
    } as unknown as CommandContext["layout"];
    const visualization = new ObjectVisualizationController();
    const selection = {
      kind: null,
      label: null,
      moduleSource: null,
      nodeId: null,
      objectId: null,
      ref: null,
    };
    const content = buildRibbonTabContent("home", {
      commands,
      commandContext: {
        layout,
        source: "test",
      },
      selection,
      visualization,
      visualizationSnapshot: visualization.getSnapshot(),
    });
    const workspaceGroup = content?.groups.find(
      (group) => group.id === "workspace",
    );
    const workspaceActionIds = workspaceGroup?.actions.map((action) => action.id) ?? [];
    const panelAction = workspaceGroup?.actions.find(
      (action) => action.id === "ws-panel",
    );

    for (const actionId of ["viewport-3d.open", "ws-2d", "ws-analyze", "ws-live-charts"]) {
      expect(workspaceActionIds).not.toContain(actionId);
    }
    for (const commandId of [
      "viewport-3d.open",
      "field-map.open",
      "analysis-plots.open",
      "live-charts.open",
    ]) {
      expect(commands.get(commandId), commandId).toBeDefined();
    }
    const viewVisualization = new ObjectVisualizationController();
    const view2dAction = buildRibbonTabContent("view", {
      commands,
      commandContext: { source: "test" },
      selection,
      visualization: viewVisualization,
      visualizationSnapshot: viewVisualization.getSnapshot(),
    })?.groups.flatMap((group) => group.actions)
      .find((action) => action.id === "field-map.open");
    expect(view2dAction).toMatchObject({
      id: "field-map.open",
      disabled: false,
      tooltip: "Open the active monitor in 2D View",
    });
    expect(panelAction).toMatchObject({
      disabled: false,
      menu: expect.arrayContaining([
        expect.objectContaining({
          commandId: "panels:explorer:toggle",
          id: "home-panels:explorer",
          type: "checkbox",
        }),
        expect.objectContaining({
          commandId: "panels:inspector:toggle",
          id: "home-panels:inspector",
          type: "checkbox",
        }),
        expect.objectContaining({
          commandId: "panels:footer:toggle",
          id: "home-panels:bottom-dock",
          type: "checkbox",
        }),
      ]),
    });
    expect(panelAction?.menu?.map((node) => node.id)).not.toContain("home-panels:reset-layout");
    expect(panelAction?.menu?.at(-1)?.type).not.toBe("separator");
  });

  it("keeps ribbon visual tokens theme-driven instead of hardcoded", () => {
    const source = readFileSync(
      path.join(process.cwd(), "src/modules/ribbon/ribbonContributions.tsx"),
      "utf8",
    );

    expect(source).not.toMatch(/#[0-9a-f]{3,8}/i);
    expect(source).toContain("var(--fm-accent)");
  });

  it("avoids legacy energy_density ids in ribbon quantity menus and keeps quantity controls on View", () => {
    const contributionsSource = readFileSync(
      path.join(process.cwd(), "src/modules/ribbon/ribbonContributions.tsx"),
      "utf8",
    );
    const tabViewsSource = readFileSync(
      path.join(process.cwd(), "src/modules/ribbon/ribbonTabViews.tsx"),
      "utf8",
    );

    expect(contributionsSource).not.toContain('"energy_density"');
    expect(tabViewsSource).not.toContain('"energy_density"');
    expect(tabViewsSource).toContain("quantityItemsForVisualizationTarget");
  });

  it("normalizes legacy utility icon colors to design tokens", () => {
    expect(resolveRibbonIconColor("text-emerald-400")).toBe("var(--fm-category-solver)");
    expect(resolveRibbonIconColor("text-sky-300")).toBe("var(--fm-category-runtime)");
    expect(resolveRibbonIconColor("text-muted-foreground")).toBe(
      "var(--fm-text-muted)",
    );
    expect(resolveRibbonIconColor("var(--fm-warning)")).toBe("var(--fm-warning)");
  });

  it("resolves every contributed action icon color", () => {
    const unresolved = Object.values(ALL_TAB_CONTENT).flatMap((content) =>
      content.groups.flatMap((group) =>
        group.actions.flatMap((action) =>
          action.iconColor && !resolveRibbonIconColor(action.iconColor)
            ? [`${content.tabId}/${group.id}/${action.id}`]
            : [],
        ),
      ),
    );

    expect(unresolved).toEqual([]);
  });

  it("keeps every clickable ribbon action command-backed", () => {
    const commands = createControlRoomCommandRegistry();
    const visualization = new ObjectVisualizationController();
    const context = {
      api: {} as never,
      commandContext: {
        api: {} as never,
        resourceData: {
          [MODEL_GEOMETRY_VALIDATION_PATH]: { diagnostics: [] },
          [SESSION_STATUS_RESOURCE_KEY]: {
            capabilities: {
              binary_fields: true,
              eigen_modes: true,
              explicit_topology: true,
            },
            domain: {
              discretization: "fem",
            },
            resources: {
              mesh_revision: 0,
              scene_revision: 1,
            },
          },
          [SIMULATION_COMMANDS_PATH]: { commands: [] },
          [SIMULATION_SOLVER_STATUS_PATH]: { runtime_state: "idle" },
          [SIMULATION_STAGES_EXECUTION_PATH]: {
            active_stage_index: null,
            revision: 1,
            runtime_state: "idle",
            stages: [],
          },
        },
        source: "test" as const,
      },
      commands,
      selection: {
        kind: null,
        label: null,
        moduleSource: null,
        nodeId: null,
        objectId: null,
        ref: null,
      },
      visualization,
      visualizationSnapshot: visualization.getSnapshot(),
      visualizationState: null,
    };
    const gaps = RIBBON_TABS.flatMap((tab) => {
      const content = buildRibbonTabContent(tab.id, context);
      return content ? clickableRibbonCommandGaps(content, commands) : [];
    });

    expect(gaps).toEqual([]);
  });

  it("starts an editable 2D cross-section draft from the View ribbon", async () => {
    resetCrossSectionWorkspaceForTests();
    const content = buildRibbonTabContent("view", {
      commands: createRibbonCommandRegistry(),
      selection: {
        kind: null,
        label: null,
        moduleSource: null,
        nodeId: null,
        objectId: null,
        ref: null,
      },
      visualization: new ObjectVisualizationController(),
      visualizationSnapshot: new ObjectVisualizationController().getSnapshot(),
      visualizationState: {
        clip: {
          axis: "z",
          enabled: true,
          flipped: false,
          position_percent: 62.5,
        },
        revision: 3,
        slice: {
          axis: "z",
          mesh_color_scale: "viridis",
          mesh_filter_expression: "quality < 0.3",
          mesh_quality_metric: "skewness",
          mesh_shrink_factor: 0.8,
          position_percent: 62.5,
          show_mesh: true,
        },
      } as VisualizationStateResource,
    });

    expect(
      content?.groups
        .find((group) => group.id === "view-slice-2d")
        ?.actions.map((action) => action.id),
    ).toContain(RIBBON_CROSS_SECTION_BEGIN_DRAFT_COMMAND);

    const { context, invalidations, patches } = createVisualizationRibbonContext({
      clip: {
        axis: "z",
        enabled: true,
        flipped: false,
        position_percent: 62.5,
      },
      revision: 3,
      slice: {
        axis: "z",
        mesh_color_scale: "viridis",
        mesh_filter_expression: "quality < 0.3",
        mesh_quality_metric: "skewness",
        mesh_shrink_factor: 0.8,
        position_percent: 62.5,
        show_mesh: true,
      },
    });
    const selectionSet = vi.fn();
    const setPanelVisible = vi.fn();
    const setFocusedSlot = vi.fn();
    const result = await context.commands.execute(
      RIBBON_CROSS_SECTION_BEGIN_DRAFT_COMMAND,
      {
        ...context.commandContext,
        layout: {
          setFocusedSlot,
          setPanelVisible,
        } as never,
        selection: {
          set: selectionSet,
        } as never,
      },
    );

    expect(result).toMatchObject({ status: "completed" });
    expect(
      crossSectionWorkspaceStore.getSnapshot().planarMonitorDraft,
    ).toEqual({
      monitor: {
        frame: {
          extent: { kind: "universe", padding_m: 0 },
          normal: [0, 0, 1],
          normalization_version: "planar_frame_v1",
          origin_m: [0, 0, 1.9999999999999997e-9],
          preset: "xy",
          u_axis: [1, 0, 0],
          v_axis: [0, 1, 0],
        },
        id: "planar_monitor_1",
        name: "Midplane",
        operator: { kind: "plane_sample" },
        target: { kind: "domain" },
      },
      ui: {
        displayLengthUnit: "nm",
      },
    });
    expect(crossSectionWorkspaceStore.getSnapshot().draft).toBeNull();
    expect(selectionSet).toHaveBeenCalledWith(
      expect.objectContaining({
        kind: "model.planar.monitor.draft",
        nodeId: "model:definitions:planar-monitors:draft",
      }),
      "test",
    );
    expect(selectionSet).toHaveBeenCalledTimes(1);
    expect(setPanelVisible).toHaveBeenCalledWith("left", true);
    expect(setPanelVisible).toHaveBeenCalledWith("right", true);
    expect(setFocusedSlot).toHaveBeenCalledWith("viewport-main");
    expect(patches).toEqual([]);
    expect(invalidations).toEqual([]);
    resetCrossSectionWorkspaceForTests();
  });

  it("keeps ribbon labels bounded inside fixed action geometry", () => {
    const source = readFileSync(
      path.join(process.cwd(), "src/design/styles/ribbon.css"),
      "utf8",
    );

    expect(source).toContain("--fm-ribbon-action-width");
    expect(source).toContain("-webkit-line-clamp: 2");
    expect(source).toContain("overflow-wrap: normal");
    expect(source).toContain(".fm-ribbon-group::before");
  });

  it("renders disabled ribbon action reasons on a hoverable shell", () => {
    const html = renderToStaticMarkup(
      createElement(RibbonGroupsRow, {
        groups: [
          {
            id: "control",
            title: "Control",
            actions: [
              {
                id: "study.run",
                icon: null,
                label: "Compute",
                disabled: true,
                tooltip:
                  "Build a shared-domain mesh before running FEM runtime commands.",
              },
            ],
          },
        ],
      }),
    );

    expect(html).toContain("fm-ribbon-action-shell");
    expect(html).toContain(
      'title="Build a shared-domain mesh before running FEM runtime commands."',
    );
  });

  it("does not execute pure-menu ribbon actions through the button body", () => {
    expect(
      resolveRibbonActionTriggerState({
        disabled: false,
        hasMenu: true,
        splitButton: false,
      }),
    ).toMatchObject({
      disabled: false,
      runsActionFromButton: false,
      runsActionFromSplitBody: false,
    });
  });

  it("keeps disabled menu ribbon actions non-clickable", () => {
    expect(
      resolveRibbonActionTriggerState({
        disabled: true,
        hasMenu: true,
        splitButton: false,
      }),
    ).toMatchObject({
      disabled: true,
      runsActionFromButton: false,
      runsActionFromSplitBody: false,
    });
  });

  it("links ribbon tabs to their tabpanel with aria-controls and aria-labelledby", () => {
    const tabHtml = renderToStaticMarkup(
      createElement(RibbonTabStrip, {
        tabs: RIBBON_TABS,
        activeTabId: "home",
        onTabClick: () => {},
      }),
    );
    expect(tabHtml).toContain('id="fm-ribbon-tab-home"');
    expect(tabHtml).toContain('aria-controls="fm-ribbon-tabpanel"');

    const panelHtml = renderToStaticMarkup(
      createElement(RibbonGroupsRow, {
        groups: [],
        activeTabId: "home",
      }),
    );
    expect(panelHtml).toContain('id="fm-ribbon-tabpanel"');
    expect(panelHtml).toContain('aria-labelledby="fm-ribbon-tab-home"');
  });

  it("keeps split-button bodies command-backed while the chevron opens the menu", () => {
    expect(
      resolveRibbonActionTriggerState({
        disabled: false,
        hasMenu: true,
        splitButton: true,
      }),
    ).toMatchObject({
      disabled: false,
      runsActionFromButton: false,
      runsActionFromSplitBody: true,
    });
  });

  it("enables selected display controls from the object visualization registry", async () => {
    const { context: sessionContext } = createVisualizationRibbonContext({
      overrides: [],
      revision: 1,
    });
    const visualization = sessionContext.visualization;
    const content = buildRibbonTabContent("view", {
      selection: {
        kind: "object.visualization",
        label: "Free layer",
        moduleSource: "test",
        nodeId: "model:object:free-layer:visualization",
        objectId: "free-layer",
        ref: null,
      },
      visualization,
      visualizationSnapshot: visualization.getSnapshot(),
    });
    const selectedGroup = content?.groups.find(
      (group) => group.id === "view-selected-display",
    );
    const textureAction = selectedGroup?.actions.find(
      (action) => action.id === "view-selected-texture",
    );
    const renderAction = selectedGroup?.actions.find(
      (action) => action.id === "view-selected-render",
    );
    const surfaceColoringNode = textureAction?.menu?.find(
      (node) =>
        node.type === "radio-group" &&
        node.id === "selected-texture:surface-coloring",
    );
    const solidColorNode = textureAction?.menu?.find(
      (node) => node.type === "color" && node.id === "selected-texture:solid-color",
    );
    const vectorAlphaNode = textureAction?.menu?.find(
      (node) => node.type === "slider" && node.id === "selected-texture:vector-alpha",
    );
    const visibilityNode = renderAction?.menu?.find(
      (node) => node.type === "checkbox" && node.id === "selected:visible",
    );
    const frameNode = renderAction?.menu?.find(
      (node) => node.type === "checkbox" && node.id === "selected:frame",
    );
    const wireframeOpacityNode = renderAction?.menu?.find(
      (node) => node.type === "slider" && node.id === "selected:wireframe-opacity",
    );

    expect(textureAction?.disabled).toBe(false);
    expect(renderAction?.disabled).toBe(false);
    expect(surfaceColoringNode).toMatchObject({
      disabled: false,
      value: "inherit",
    });
    expect(solidColorNode).toMatchObject({
      disabled: false,
      value: "var(--fm-surface-magnetic)",
    });
    expect(vectorAlphaNode).toMatchObject({ value: 100 });
    expect(visibilityNode).toMatchObject({
      checked: true,
      disabled: false,
    });
    expect(frameNode).toMatchObject({
      checked: false,
      disabled: false,
    });

    if (
      frameNode?.type !== "checkbox" ||
      surfaceColoringNode?.type !== "radio-group" ||
      solidColorNode?.type !== "color" ||
      vectorAlphaNode?.type !== "slider" ||
      wireframeOpacityNode?.type !== "slider"
    ) {
      throw new Error("Expected selected display style controls");
    }

    const commandContext = {
      ...sessionContext.commandContext,
      selection: {
        get: () => ({
          kind: "object.visualization",
          label: "Free layer",
          moduleSource: "test",
          nodeId: "model:object:free-layer:visualization",
          objectId: "free-layer",
          ref: null,
        }),
      } as never,
      visualization,
    };
    await runRibbonNode(frameNode, true, commandContext);
    await runRibbonNode(surfaceColoringNode, "solid", commandContext);
    await runRibbonNode(solidColorNode, "#ff0000", commandContext);
    await runRibbonNode(vectorAlphaNode, 48, commandContext);
    await runRibbonNode(wireframeOpacityNode, 64, commandContext);

    expect(visualization.getSettings({ id: "object:free-layer", kind: "object" }))
      .toMatchObject({
        boundsVisible: true,
        shaderColorMode: "monochrome",
        shaderMonoColor: "#ff0000",
        surfaceColorSource: "solid",
        vectorAlphaPercent: 48,
        wireframeOpacityPercent: 64,
      });
  });

  it("disables selected pass controls but keeps Visible and Clear available for a hidden target", () => {
    const visualization = new ObjectVisualizationController();
    visualization.patchTarget(
      { id: "object:free-layer", kind: "object" },
      { visible: false, wireframeVisible: true },
    );
    const content = buildRibbonTabContent("view", {
      selection: {
        kind: "object.visualization",
        label: "Free layer",
        moduleSource: "test",
        nodeId: "model:object:free-layer:visualization",
        objectId: "free-layer",
        ref: null,
      },
      visualization,
      visualizationSnapshot: visualization.getSnapshot(),
    });
    const renderAction = content?.groups
      .find((group) => group.id === "view-selected-display")
      ?.actions.find((action) => action.id === "view-selected-render");
    const node = (id: string) => renderAction?.menu?.find((entry) => entry.id === id);

    expect(node("selected:visible")).toMatchObject({ disabled: false, checked: false });
    expect(node("selected:wireframe")).toMatchObject({ disabled: true, checked: false });
    expect(node("selected:clear")).toMatchObject({ disabled: false });
  });

  it("lets the selected surface color picker switch the target to solid coloring", async () => {
    const { context: sessionContext } = createVisualizationRibbonContext({
      overrides: [],
      revision: 1,
    });
    const visualization = sessionContext.visualization;
    const content = buildRibbonTabContent("view", {
      selection: {
        kind: "object.visualization",
        label: "Free layer",
        moduleSource: "test",
        nodeId: "model:object:free-layer:visualization",
        objectId: "free-layer",
        ref: null,
      },
      visualization,
      visualizationSnapshot: visualization.getSnapshot(),
    });
    const selectedGroup = content?.groups.find(
      (group) => group.id === "view-selected-display",
    );
    const textureAction = selectedGroup?.actions.find(
      (action) => action.id === "view-selected-texture",
    );
    const solidColorNode = textureAction?.menu?.find(
      (node) => node.type === "color" && node.id === "selected-texture:solid-color",
    );

    expect(solidColorNode).toMatchObject({ disabled: false });
    if (solidColorNode?.type !== "color") {
      throw new Error("Expected selected surface color picker");
    }

    await runRibbonNode(solidColorNode, "#336699", {
      ...sessionContext.commandContext,
      selection: {
        get: () => ({
          kind: "object.visualization",
          label: "Free layer",
          moduleSource: "test",
          nodeId: "model:object:free-layer:visualization",
          objectId: "free-layer",
          ref: null,
        }),
      } as never,
      visualization,
    });

    expect(visualization.getSettings({ id: "object:free-layer", kind: "object" }))
      .toMatchObject({
        shaderColorMode: "monochrome",
        shaderMonoColor: "#336699",
        surfaceColorSource: "solid",
      });
  });

  it("resolves selected object vectors from the canonical global visualization state", async () => {
    const { context, invalidations, patches } = createVisualizationRibbonContext({
      layers: {
        vectors: {
          density: 512,
          domain: "full_domain",
          visible: true,
        },
      },
      vector_glyphs: true,
    });
    const selection = {
      kind: "object.visualization" as const,
      label: "Free layer",
      moduleSource: "test",
      nodeId: "model:object:free-layer:visualization",
      objectId: "free-layer",
      ref: null,
    };
    const content = buildRibbonTabContent("view", {
      ...context,
      selection,
    });
    const selectedGroup = content?.groups.find(
      (group) => group.id === "view-selected-display",
    );
    const textureAction = selectedGroup?.actions.find(
      (action) => action.id === "view-selected-texture",
    );
    const vectorNode = textureAction?.menu?.find(
      (node) => node.type === "checkbox" && node.id === "selected-texture:vectors",
    );
    const vectorScopeNode = textureAction?.menu?.find(
      (node) =>
        node.type === "radio-group" &&
        node.id === "selected-texture:vector-scope",
    );

    expect(vectorNode).toMatchObject({
      checked: true,
      commandId: "visualization.target.set-vectors-visible",
      disabled: false,
    });
    expect(vectorScopeNode).toMatchObject({
      disabled: false,
      value: "full",
    });
    if (vectorScopeNode?.type !== "radio-group") {
      throw new Error("Expected selected target vector scope control");
    }

    await runRibbonNode(vectorScopeNode, "surface", { ...context, selection });

    expect(patches).toEqual([
      {
        overrides: [
          {
            display: { geometry_scope: "surface" },
            scope: "object",
            scope_id: "free-layer",
          },
        ],
      },
    ]);
    await vi.waitFor(() =>
      expect(invalidations).toEqual([[VISUALIZATION_STATE_PATH, 41]]),
    );
  });

  it("patches selected target quantity through backend-owned overrides", async () => {
    const { context, invalidations, patches } =
      createVisualizationRibbonContext({
        active_quantity_id: "m",
        overrides: [],
        quantity: { active_quantity_id: "m" },
        revision: 7,
      });
    const selection = {
      kind: "object.visualization" as const,
      label: "Free layer",
      moduleSource: "test",
      nodeId: "model:object:free-layer:visualization",
      objectId: "free-layer",
      ref: null,
    };
    const content = buildRibbonTabContent("view", {
      ...context,
      selection,
    });
    const selectedGroup = content?.groups.find(
      (group) => group.id === "view-selected-display",
    );
    const textureAction = selectedGroup?.actions.find(
      (action) => action.id === "view-selected-texture",
    );
    const quantityNode = textureAction?.menu?.find(
      (node) =>
        node.type === "radio-group" && node.id === "selected-texture:quantity",
    );

    expect(quantityNode).toMatchObject({
      commandId: RIBBON_VISUALIZATION_PATCH_TARGET_COMMAND,
      value: "m",
    });
    if (quantityNode?.type !== "radio-group") {
      throw new Error("Expected selected target quantity control");
    }

    await runRibbonNode(quantityNode, "h_eff", { ...context, selection });

    expect(patches).toEqual([
      {
        overrides: [
          {
            quantity: { active_quantity_id: "H_eff" },
            scope: "object",
            scope_id: "free-layer",
          },
        ],
      },
    ]);
    await vi.waitFor(() =>
      expect(invalidations).toEqual([[VISUALIZATION_STATE_PATH, 41]]),
    );
  });

  it("switches selected scalar quantities to colormap surface coloring", async () => {
    const { context, invalidations, patches } =
      createVisualizationRibbonContext({
        active_quantity_id: "m",
        overrides: [],
        quantity: { active_quantity_id: "m" },
        revision: 7,
      });
    const selection = {
      kind: "object.visualization" as const,
      label: "Free layer",
      moduleSource: "test",
      nodeId: "model:object:free-layer:visualization",
      objectId: "free-layer",
      ref: null,
    };
    const content = buildRibbonTabContent("view", {
      ...context,
      selection,
      quantityCatalog: {
        schema_version: "v1",
        quantities: ["torque", "eden_total"].map((id) => ({
          domain: "magnetic_only",
          id,
          interactive_preview: true,
          label: id,
          location: "cell",
          materializable: true,
          renderable: true,
          requestable: true,
          solver_capability: "supported",
          supports_preview_3d: true,
          unit: id === "torque" ? "T" : "J/m³",
        })),
      } as never,
    });
    const selectedGroup = content?.groups.find(
      (group) => group.id === "view-selected-display",
    );
    const textureAction = selectedGroup?.actions.find(
      (action) => action.id === "view-selected-texture",
    );
    const quantityNode = textureAction?.menu?.find(
      (node) =>
        node.type === "radio-group" && node.id === "selected-texture:quantity",
    );

    expect(quantityNode?.type === "radio-group" ? quantityNode.items : []).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ value: "torque" }),
        expect.objectContaining({ value: "eden_total" }),
      ]),
    );
    if (quantityNode?.type !== "radio-group") {
      throw new Error("Expected selected target quantity control");
    }

    await runRibbonNode(quantityNode, "eden_total", { ...context, selection });

    expect(patches).toEqual([
      {
        overrides: [
          {
            quantity: { active_quantity_id: "eden_total" },
            scope: "object",
            scope_id: "free-layer",
            style: { surface_color_source: "colormap" },
          },
        ],
      },
    ]);
    await vi.waitFor(() =>
      expect(invalidations).toEqual([[VISUALIZATION_STATE_PATH, 41]]),
    );
  });

  it("patches selected airbox quantity through backend-owned overrides", async () => {
    const { context, invalidations, patches } =
      createVisualizationRibbonContext({
        active_quantity_id: "m",
        overrides: [],
        quantity: { active_quantity_id: "m" },
        revision: 7,
      });
    const selection = {
      kind: "airbox.visualization" as const,
      label: "Airbox",
      moduleSource: "test",
      nodeId: "model:airbox:visualization",
      objectId: null,
      ref: null,
    };
    const content = buildRibbonTabContent("view", {
      ...context,
      selection,
    });
    const selectedGroup = content?.groups.find(
      (group) => group.id === "view-selected-display",
    );
    const textureAction = selectedGroup?.actions.find(
      (action) => action.id === "view-selected-texture",
    );
    const quantityNode = textureAction?.menu?.find(
      (node) =>
        node.type === "radio-group" && node.id === "selected-texture:quantity",
    );

    expect(quantityNode).toMatchObject({
      commandId: RIBBON_VISUALIZATION_PATCH_TARGET_COMMAND,
      value: "H_demag",
    });
    if (quantityNode?.type !== "radio-group") {
      throw new Error("Expected selected airbox quantity control");
    }

    await runRibbonNode(quantityNode, "h_eff", { ...context, selection });

    expect(patches).toEqual([
      {
        overrides: [
          {
            quantity: { active_quantity_id: "H_eff" },
            scope: "airbox",
            scope_id: "airbox",
          },
        ],
      },
    ]);
    await vi.waitFor(() =>
      expect(invalidations).toEqual([[VISUALIZATION_STATE_PATH, 41]]),
    );
  });

  it("patches selected region display controls through region-scoped overrides", async () => {
    const { context, invalidations, patches } = createVisualizationRibbonContext({
      overrides: [],
      quantity: { active_quantity_id: "m" },
      revision: 7,
    });
    const selection = {
      kind: "object.region.visualization" as const,
      label: "Core",
      moduleSource: "test",
      nodeId: "model:object:free-layer:regions:core:visualization",
      objectId: "free-layer",
      ref: {
        kind: "object.region.visualization" as const,
        nodeId: "model:object:free-layer:regions:core:visualization",
        objectId: "free-layer",
        regionId: "region:core",
        type: "scene-object" as const,
        visualizationTargetId: visualizationTargetIdForSceneObject(
          "free-layer",
          "region:core",
        ),
      },
    };
    context.visualization.patchTarget(
      {
        id: visualizationTargetIdForSceneObject("free-layer", "region:core"),
        kind: "region",
      },
      { visible: true },
    );
    context.visualizationSnapshot = context.visualization.getSnapshot();
    const content = buildRibbonTabContent("view", {
      ...context,
      selection,
    });
    const selectedGroup = content?.groups.find(
      (group) => group.id === "view-selected-display",
    );
    const renderAction = selectedGroup?.actions.find(
      (action) => action.id === "view-selected-render",
    );
    const wireframeNode = renderAction?.menu?.find(
      (node) => node.type === "checkbox" && node.id === "selected:wireframe",
    );

    expect(wireframeNode).toMatchObject({
      checked: false,
      commandId: "visualization.target.set-wireframe-visible",
      disabled: false,
    });
    if (wireframeNode?.type !== "checkbox") {
      throw new Error("Expected selected region wireframe control");
    }

    await runRibbonNode(wireframeNode, false, { ...context, selection });

    expect(patches).toEqual([
      {
        overrides: [
          {
            display: { wireframe: { visible: false } },
            scope: "region",
            scope_id: "region:free-layer:region%3Acore",
          },
        ],
      },
    ]);
    await vi.waitFor(() =>
      expect(invalidations).toEqual([[VISUALIZATION_STATE_PATH, 41]]),
    );
  });

  it("resolves selected region coloring from owner object settings before region overrides", async () => {
    const { context, patches } = createVisualizationRibbonContext({
      overrides: [
        {
          scope: "object",
          scope_id: "free-layer",
          style: { surface_color_source: "component_y" },
        },
      ],
      quantity: { active_quantity_id: "m" },
      revision: 7,
    });
    const selection = {
      kind: "object.region.visualization" as const,
      label: "Core",
      moduleSource: "test",
      nodeId: "model:object:free-layer:regions:core:visualization",
      objectId: "free-layer",
      ref: {
        kind: "object.region.visualization" as const,
        nodeId: "model:object:free-layer:regions:core:visualization",
        objectId: "free-layer",
        regionId: "region:core",
        type: "scene-object" as const,
        visualizationTargetId: visualizationTargetIdForSceneObject(
          "free-layer",
          "region:core",
        ),
      },
    };
    context.visualization.patchTarget(
      {
        id: visualizationTargetIdForSceneObject("free-layer", "region:core"),
        kind: "region",
      },
      { visible: true },
    );
    context.visualizationSnapshot = context.visualization.getSnapshot();
    const content = buildRibbonTabContent("view", {
      ...context,
      selection,
    });
    const selectedGroup = content?.groups.find(
      (group) => group.id === "view-selected-display",
    );
    const textureAction = selectedGroup?.actions.find(
      (action) => action.id === "view-selected-texture",
    );
    const surfaceColoringNode = textureAction?.menu?.find(
      (node) =>
        node.type === "radio-group" &&
        node.id === "selected-texture:surface-coloring",
    );

    expect(surfaceColoringNode).toMatchObject({
      commandId: "visualization.target.set-surface-color-source",
      value: "inherit",
    });
    if (surfaceColoringNode?.type !== "radio-group") {
      throw new Error("Expected selected region surface color control");
    }

    await runRibbonNode(surfaceColoringNode, "component_x", {
      ...context,
      selection,
    });

    expect(patches).toEqual([
      {
        overrides: [
          {
            scope: "object",
            scope_id: "free-layer",
            style: {
              surface_color_source: "component_y",
            },
          },
          {
            scope: "region",
            scope_id: "region:free-layer:region%3Acore",
            style: {
              surface_color_source: "component_x",
            },
          },
        ],
      },
    ]);
  });

  it("patches selected region quantity through region-scoped overrides", async () => {
    const { context, invalidations, patches } = createVisualizationRibbonContext({
      overrides: [],
      quantity: { active_quantity_id: "m" },
      revision: 7,
    });
    const selection = {
      kind: "object.region.visualization" as const,
      label: "Core",
      moduleSource: "test",
      nodeId: "model:object:free-layer:regions:core:visualization",
      objectId: "free-layer",
      ref: {
        kind: "object.region.visualization" as const,
        nodeId: "model:object:free-layer:regions:core:visualization",
        objectId: "free-layer",
        regionId: "region:core",
        type: "scene-object" as const,
        visualizationTargetId: visualizationTargetIdForSceneObject(
          "free-layer",
          "region:core",
        ),
      },
    };
    const content = buildRibbonTabContent("view", {
      ...context,
      selection,
    });
    const selectedGroup = content?.groups.find(
      (group) => group.id === "view-selected-display",
    );
    const textureAction = selectedGroup?.actions.find(
      (action) => action.id === "view-selected-texture",
    );
    const quantityNode = textureAction?.menu?.find(
      (node) =>
        node.type === "radio-group" && node.id === "selected-texture:quantity",
    );

    expect(quantityNode).toMatchObject({
      commandId: RIBBON_VISUALIZATION_PATCH_TARGET_COMMAND,
      value: "m",
    });
    if (quantityNode?.type !== "radio-group") {
      throw new Error("Expected selected region quantity control");
    }

    await runRibbonNode(quantityNode, "h_demag", { ...context, selection });

    expect(patches).toEqual([
      {
        overrides: [
          {
            quantity: { active_quantity_id: "H_demag" },
            scope: "region",
            scope_id: "region:free-layer:region%3Acore",
          },
        ],
      },
    ]);
    await vi.waitFor(() =>
      expect(invalidations).toEqual([[VISUALIZATION_STATE_PATH, 41]]),
    );
  });

  it("keeps the explicit ribbon target command backed by visualization overrides", async () => {
    const { context, invalidations, patches } = createVisualizationRibbonContext({
      overrides: [],
      revision: 7,
    });

    const result = await context.commands.execute(
      RIBBON_VISUALIZATION_PATCH_TARGET_COMMAND,
      context.commandContext as CommandContext,
      visualizationTargetCommandInput(
        { id: "free-layer", kind: "object", label: "Free layer" },
        { vectorsVisible: false },
      ),
    );

    expect(result).toMatchObject({ status: "completed" });
    expect(patches).toEqual([
      {
        overrides: [
          {
            display: { vectors: { visible: false } },
            scope: "object",
            scope_id: "free-layer",
          },
        ],
      },
    ]);
    expect(invalidations).toEqual([[VISUALIZATION_STATE_PATH, 41]]);
  });

  it("routes FDM Airbox vector edits through the session visualization resource", async () => {
    const { context, invalidations, patches } = createVisualizationRibbonContext({
      overrides: [],
      revision: 7,
    });

    const result = await context.commands.execute(
      RIBBON_VISUALIZATION_PATCH_TARGET_COMMAND,
      context.commandContext as CommandContext,
      visualizationTargetCommandInput(FDM_UNIVERSE_OUTSIDE_SUPPORT_TARGET, {
        vectorsVisible: true,
      }),
    );

    expect(result).toMatchObject({ status: "completed" });
    expect(patches).toEqual([
      {
        layers: {
          airbox: {
            vectors: {
              domain: "airbox_only",
              visible: true,
            },
          },
        },
        overrides: [
          {
            display: { vectors: { visible: true } },
            scope: "airbox",
            scope_id: "airbox",
          },
        ],
      },
    ]);
    expect(invalidations).toEqual([[VISUALIZATION_STATE_PATH, 41]]);
    expect(context.visualization.getSnapshot().overrides).not.toHaveProperty(
      FDM_UNIVERSE_OUTSIDE_SUPPORT_TARGET.id,
    );
  });

  it("routes physics interaction choices through the command registry", async () => {
    const content = buildRibbonTabContent("physics", {
      commands: createRibbonCommandRegistry(),
      sessionStatus: {
        capabilities: { active_lane: ribbonActiveLane("fem") },
        domain: { discretization: "fem" },
        resources: { field_revision: 0, fields_revision: 0 },
      },
      selection: {
        kind: "object.physics",
        label: "Free layer physics",
        moduleSource: "test",
        nodeId: "model:object:free-layer:physics",
        objectId: "free-layer",
        ref: null,
      },
      visualization: new ObjectVisualizationController(),
      visualizationSnapshot: new ObjectVisualizationController().getSnapshot(),
    });
    const coreGroup = content?.groups.find((group) => group.id === "physics-core");
    const interactionAction = coreGroup?.actions.find(
      (action) => action.id === "physics-interactions",
    );
    const interactionItems = interactionAction?.menu?.filter(
      (node) => node.type === "item" && node.commandId === RIBBON_PHYSICS_SELECT_INTERACTION_COMMAND,
    );

    expect(interactionItems?.map((node) => node.type === "item" ? node.commandInput : null)).toEqual([
      { interactionId: "exchange" },
      { interactionId: "demag" },
      { interactionId: "zeeman" },
      { interactionId: "current_transport" },
      { interactionId: "spin_torque" },
      { interactionId: "interfacial_dmi" },
      { interactionId: "rotated_interfacial_dmi" },
      { interactionId: "bulk_dmi" },
      { interactionId: "uniaxial_anisotropy" },
      { interactionId: "cubic_anisotropy" },
      { interactionId: "oersted_field" },
      { interactionId: "elasticity" },
      { interactionId: "magnetoelastic" },
    ]);

    const registry = createRibbonCommandRegistry();
    const selections: unknown[] = [];
    const result = await registry.execute(
      RIBBON_PHYSICS_SELECT_INTERACTION_COMMAND,
      {
        resourceData: {
          [SESSION_STATUS_RESOURCE_KEY]: {
            capabilities: {
              active_lane: {
                ...activeLaneCapabilityFixture(),
                operations: {
                  "interaction.oersted_field": {
                    state: "supported",
                    reason: "Oersted authoring is supported.",
                    requires: [],
                  },
                },
              },
            },
            domain: { discretization: "fem" },
          },
        },
        selection: {
          get: () => ({
            kind: "object.physics",
            label: "Free layer physics",
            moduleSource: "test",
            nodeId: "model:object:free-layer:physics",
            objectId: "free-layer",
            ref: null,
          }),
          set: (selection: unknown) => selections.push(selection),
        } as never,
        source: "test",
      },
      { interactionId: "oersted_field" },
    );

    expect(result).toEqual({ status: "completed" });
    expect(selections).toEqual([
      expect.objectContaining({
        kind: "object.physics",
        label: "Oersted field",
        nodeId: "model:object:free-layer:physics:oersted_field",
        objectId: "free-layer",
      }),
    ]);
  });

  it.each([
    { scope: undefined, role: "magnet", nodeId: "model:object:waveguide:physics:exchange", status: "completed" },
    { scope: "global", role: "magnet", nodeId: "model:physics:exchange", status: "completed" },
    { scope: undefined, role: "conductor", nodeId: null, status: "failed" },
  ])("keeps explicit Exchange scope honest: $scope / $role", async ({ scope, role, nodeId, status }) => {
    const selections: unknown[] = [];
    const result = await createRibbonCommandRegistry().execute(
      RIBBON_PHYSICS_SELECT_INTERACTION_COMMAND,
      {
        resourceData: {
          [MODEL_SCENE_PATH]: { revision: 6, objects: [{ id: "waveguide", role }] },
          [SESSION_STATUS_RESOURCE_KEY]: {
            capabilities: {
              active_lane: {
                ...activeLaneCapabilityFixture(),
                operations: {
                  "interaction.exchange": {
                    state: "supported",
                    reason: "Exchange is supported.",
                    requires: [],
                  },
                },
              },
            },
            domain: { discretization: "fdm" },
          },
        },
        selection: {
          get: () => ({
            objectId: "waveguide",
            ref: { type: "scene-object", objectId: "waveguide", regionId: "core" },
          }),
          set: (selection: unknown) => selections.push(selection),
        } as never,
        source: "test",
      },
      { interactionId: "exchange", ...(scope ? { scope } : {}) },
    );
    expect(result.status).toBe(status);
    if (nodeId) {
      expect(selections).toEqual([expect.objectContaining({ nodeId })]);
      if (!scope) {
        expect(selections[0]).toMatchObject({
          objectId: "waveguide",
          ref: { objectId: "waveguide", type: "scene-object" },
        });
        expect((selections[0] as { ref: object }).ref).not.toHaveProperty("regionId");
      }
    } else {
      expect(selections).toEqual([]);
    }
  });

  it("requires an object or region before opening object-scoped spin torque", async () => {
    const selections: unknown[] = [];
    const result = await createRibbonCommandRegistry().execute(
      RIBBON_PHYSICS_SELECT_INTERACTION_COMMAND,
      {
        resourceData: {
          [SESSION_STATUS_RESOURCE_KEY]: {
            capabilities: {
              active_lane: {
                ...activeLaneCapabilityFixture(),
                operations: {
                  "interaction.spin_torque": {
                    state: "supported",
                    reason: "Spin torque authoring is supported.",
                    requires: [],
                  },
                },
              },
            },
            domain: { discretization: "fdm" },
          },
        },
        selection: {
          get: () => ({ objectId: null }),
          set: (selection: unknown) => selections.push(selection),
        } as never,
        source: "test",
      },
      { interactionId: "spin_torque" },
    );

    expect(result).toEqual({
      message: "Select an object or region before adding 'Spin torque'.",
      status: "failed",
    });
    expect(selections).toEqual([]);
  });

  it("keeps global interactions global even when an object is selected", async () => {
    const selections: unknown[] = [];
    const result = await createRibbonCommandRegistry().execute(
      RIBBON_PHYSICS_SELECT_INTERACTION_COMMAND,
      {
        resourceData: {
          [SESSION_STATUS_RESOURCE_KEY]: {
            capabilities: {
              active_lane: {
                ...activeLaneCapabilityFixture(),
                operations: {
                  "interaction.zeeman": {
                    state: "supported",
                    reason: "Zeeman authoring is supported.",
                    requires: [],
                  },
                },
              },
            },
            domain: { discretization: "fem" },
          },
        },
        selection: {
          get: () => ({ objectId: "free-layer" }),
          set: (selection: unknown) => selections.push(selection),
        } as never,
        source: "test",
      },
      { interactionId: "zeeman" },
    );

    expect(result).toEqual({ status: "completed" });
    expect(selections).toEqual([
      expect.objectContaining({
        kind: "object.physics",
        nodeId: "model:physics:zeeman",
        objectId: null,
        ref: null,
      }),
    ]);
  });

  it("keeps deferred interactions visible but disabled with planner reason", () => {
    const content = buildRibbonTabContent("physics", {
      commands: createRibbonCommandRegistry(),
      sessionStatus: {
        capabilities: {
          active_lane: {
            ...activeLaneCapabilityFixture(),
            operations: {
              "interaction.exchange": {
                state: "supported",
                reason_code: "capability_supported",
                reason: "Exchange is supported.",
                requires: [],
              },
              "interaction.demag": {
                state: "deferred",
                reason_code: "capability_deferred",
                reason: "Demag is deferred until the lane provides a realization.",
                requires: ["interaction:demag"],
              },
            },
          },
        },
        domain: { discretization: "fem" },
        resources: { field_revision: 0, fields_revision: 0 },
      },
      selection: {
        kind: "object.physics",
        label: "Free layer physics",
        moduleSource: "test",
        nodeId: "model:object:free-layer:physics",
        objectId: "free-layer",
        ref: null,
      },
      visualization: new ObjectVisualizationController(),
      visualizationSnapshot: new ObjectVisualizationController().getSnapshot(),
    });
    const nodes = content?.groups
      .find((group) => group.id === "physics-core")
      ?.actions.find((action) => action.id === "physics-interactions")?.menu;
    const exchange = nodes?.find((node) => node.id === "physics-interactions:exchange");
    const demag = nodes?.find((node) => node.id === "physics-interactions:demag");

    expect(exchange).toMatchObject({ disabled: false });
    expect(demag).toMatchObject({
      disabled: true,
      shortcut: "deferred",
      tooltip: "Demag is deferred until the lane provides a realization.",
    });
  });

  it("fails closed for unresolved physics and airbox lanes while exposing Airbox on resolved FDM", () => {
    const baseContext = {
      commands: createRibbonCommandRegistry(),
      sessionStatus: null,
      selection: {
        kind: null,
        label: null,
        moduleSource: "test" as const,
        nodeId: null,
        objectId: null,
        ref: null,
      },
      visualization: new ObjectVisualizationController(),
      visualizationSnapshot: new ObjectVisualizationController().getSnapshot(),
    };
    const unresolvedPhysics = buildRibbonTabContent("physics", baseContext);
    const unresolvedMenu = unresolvedPhysics?.groups
      .find((group) => group.id === "physics-core")
      ?.actions.find((action) => action.id === "physics-interactions")?.menu;
    expect(unresolvedMenu).toEqual([
      expect.objectContaining({ type: "label" }),
      expect.objectContaining({
        type: "status",
        value: expect.stringMatching(/unresolved/i),
      }),
    ]);

    const unresolvedView = buildRibbonTabContent("view", baseContext);
    expect(
      unresolvedView?.groups
        .find((group) => group.id === "view-global-display")
        ?.actions.some((action) => action.id === "view-airbox"),
    ).toBe(false);

    const fdmView = buildRibbonTabContent("view", {
      ...baseContext,
      sessionStatus: {
        capabilities: { active_lane: ribbonActiveLane("fdm") },
        domain: { discretization: "fdm" },
        resources: { field_revision: 0, fields_revision: 0 },
      },
    });
    expect(
      fdmView?.groups
        .find((group) => group.id === "view-global-display")
        ?.actions.some((action) => action.id === "view-airbox"),
    ).toBe(true);
  });

  it("rejects airbox commands only while discretization lane is unresolved", async () => {
    const visualization = new ObjectVisualizationController();
    const before = visualization.getSettings(AIRBOX_VISUALIZATION_TARGET);
    const patches: VisualizationStatePatch[] = [];
    const unresolvedContext = {
      api: {
        visualization: {
          patch: async (patch: VisualizationStatePatch) => {
            patches.push(patch);
            return { revision: 2 } as VisualizationStateResource;
          },
        },
      },
      resourceData: {
        [SESSION_STATUS_RESOURCE_KEY]: null,
      },
      selection: {
        get: () => ({ objectId: null }),
        set: vi.fn(),
      },
      source: "test" as const,
      visualization,
    } as unknown as CommandContext;
    const registry = createRibbonCommandRegistry();

    for (const [commandId, input] of [
      [RIBBON_VISUALIZATION_PATCH_AIRBOX_COMMAND, { visible: false }],
      [RIBBON_VISUALIZATION_RESET_AIRBOX_COMMAND, undefined],
      [RIBBON_SELECTION_FOCUS_AIRBOX_COMMAND, undefined],
    ] as const) {
      const result = await registry.execute(commandId, unresolvedContext, input);
      expect(result).toMatchObject({ status: "failed" });
      expect(result.message).toMatch(/unresolved/i);
    }

    expect(patches).toEqual([]);
    expect(visualization.getSettings(AIRBOX_VISUALIZATION_TARGET)).toEqual(before);
  });

  it("keeps unsupported Physics shell workflows disabled", () => {
    const unsupportedIds = new Set([
      "physics-add-dmi",
      "physics-add-ku",
      "manage-rf",
    ]);
    const matchedIds = new Set<string>();

    for (const group of ALL_TAB_CONTENT.physics.groups) {
      for (const action of group.actions) {
        if (unsupportedIds.has(action.id)) {
          matchedIds.add(action.id);
          expect(action.disabled, action.id).toBe(true);
        }
      }
    }
    expect(matchedIds).toEqual(unsupportedIds);
  });

  it("exposes only global interactions from the Global Physics action", () => {
    const content = buildRibbonTabContent("physics", {
      sessionStatus: {
        capabilities: {
          active_lane: ribbonActiveLane("fem"),
        },
        domain: { discretization: "fem" },
      },
    } as never);
    const core = content?.groups.find((group) => group.id === "physics-core");
    const globalPhysics = core?.actions.find(
      (action) => action.id === "physics-global",
    );
    const items = globalPhysics?.menu?.filter((node) => node.type === "item") ?? [];

    expect(globalPhysics?.disabled).toBe(false);
    expect(items.map((node) => node.id)).toEqual([
      "physics-global:exchange",
      "physics-global:demag",
      "physics-global:zeeman",
      "physics-global:rotated_interfacial_dmi",
      "physics-global:add-field-drive",
      "physics-global:add-mask-antenna",
    ]);
    expect(items.slice(0, 4).every(
      (node) => node.commandId === RIBBON_PHYSICS_SELECT_INTERACTION_COMMAND,
    )).toBe(true);
    expect(items.slice(0, 4).map((node) => node.commandInput)).toEqual([
      { interactionId: "exchange", scope: "global" },
      { interactionId: "demag", scope: "global" },
      { interactionId: "zeeman", scope: "global" },
      { interactionId: "rotated_interfacial_dmi", scope: "global" },
    ]);
    expect(items[4]).toMatchObject({
      commandId: RIBBON_PHYSICS_CREATE_FIELD_DRIVE_COMMAND,
      label: "Field Drive",
    });
    expect(items[5]).toMatchObject({
      commandId: RIBBON_PHYSICS_CREATE_MASK_ANTENNA_COMMAND,
      label: "Mask Antenna",
    });
    expect(items.some((node) => node.id.includes("current_transport"))).toBe(false);
  });

  it("opens global rotated interfacial DMI at the canonical ribbon node", async () => {
    const selections: unknown[] = [];
    const result = await createRibbonCommandRegistry().execute(
      RIBBON_PHYSICS_SELECT_INTERACTION_COMMAND,
      {
        resourceData: {
          [SESSION_STATUS_RESOURCE_KEY]: {
            capabilities: {
              active_lane: {
                ...activeLaneCapabilityFixture(),
                operations: {
                  "interaction.rotated_interfacial_dmi": {
                    state: "supported",
                    reason: "Rotated interfacial DMI is supported.",
                    requires: [],
                  },
                },
              },
            },
            domain: { discretization: "fem" },
          },
        },
        selection: {
          get: () => ({ objectId: "film" }),
          set: (selection: unknown) => selections.push(selection),
        } as never,
        source: "test",
      },
      { interactionId: "rotated_interfacial_dmi" },
    );

    expect(result).toEqual({ status: "completed" });
    expect(selections).toEqual([
      expect.objectContaining({
        kind: "object.physics",
        label: "Rotated interfacial DMI",
        nodeId: "model:physics:rotated_interfacial_dmi",
        objectId: null,
      }),
    ]);
  });

  it("opens a canonical global field-drive draft from the Ribbon", async () => {
    const selections: unknown[] = [];
    const result = await createRibbonCommandRegistry().execute(
      RIBBON_PHYSICS_CREATE_FIELD_DRIVE_COMMAND,
      {
        selection: {
          get: () => null,
          set: (selection: unknown) => selections.push(selection),
        } as never,
        source: "test",
      },
    );

    expect(result).toEqual({ status: "completed" });
    expect(selections).toEqual([{
      kind: "physics.field-drive",
      label: "New field drive",
      nodeId: "model:physics:field-drive:draft",
      objectId: null,
      ref: {
        draft: true,
        kind: "physics.field-drive",
        nodeId: "model:physics:field-drive:draft",
        type: "physics-field-drive",
      },
    }]);
  });

  it.each([
    ["object.root", null, { kind: "in_object", object_id: "film" }],
    [
      "object.region",
      "pinned_edge",
      { kind: "in_region", object_id: "film", region_id: "pinned_edge" },
    ],
  ] as const)(
    "creates a revision-safe frozen-spins definition for %s selection",
    async (kind, regionId, expectedSelector) => {
      const registry = createRibbonCommandRegistry();
      const created: unknown[] = [];
      const selections: unknown[] = [];
      const invalidations: unknown[] = [];
      const selection = {
        kind,
        label: regionId ?? "Film",
        moduleSource: "explorer",
        nodeId: regionId
          ? `model:object:film:regions:${regionId}`
          : "model:object:film",
        objectId: "film",
        ref: {
          kind,
          nodeId: "selected",
          objectId: "film",
          objectRole: "magnet",
          ...(regionId ? { regionId } : {}),
          type: "scene-object",
          visualizationTargetId: regionId
            ? `region:film:${regionId}`
            : "object:film",
        },
      };
      const context = {
        api: {
          model: {
            frozenSpins: {
              create: async (request: unknown) => {
                created.push(request);
                return { definition: (request as { definition: unknown }).definition, revision: 5 };
              },
              list: async () => ({ count: 0, definitions: [], revision: 4 }),
            },
          },
        },
        layout: { setPanelVisible: vi.fn() },
        resourceData: {
          [SESSION_STATUS_RESOURCE_KEY]: {
            capabilities: { active_lane: ribbonActiveLane("fdm") },
            domain: { discretization: "fdm" },
          },
        },
        resources: {
          invalidate: (...args: unknown[]) => invalidations.push(args),
        },
        selection: {
          get: () => selection,
          set: (value: unknown) => selections.push(value),
        },
        source: "test" as const,
      } as unknown as CommandContext;

      expect(registry.isEnabled(RIBBON_PHYSICS_CREATE_FROZEN_SPINS_COMMAND, context)).toBe(true);
      await expect(
        registry.execute(RIBBON_PHYSICS_CREATE_FROZEN_SPINS_COMMAND, context),
      ).resolves.toMatchObject({ status: "completed" });
      expect(created).toEqual([
        expect.objectContaining({
          expected_revision: 4,
          definition: expect.objectContaining({ selector: expectedSelector }),
        }),
      ]);
      expect(invalidations).toEqual(
        expect.arrayContaining([[expect.stringContaining("frozen-spins"), 5]]),
      );
      expect(selections[0]).toMatchObject({
        kind: "object.frozen-spins",
        objectId: "film",
        ref: { type: "frozen-spins" },
      });
    },
  );

  it("gates Frozen Spins to a selected ferromagnet or region and a resolved lane", () => {
    const registry = createRibbonCommandRegistry();
    const base = {
      api: {} as never,
      resourceData: {
        [SESSION_STATUS_RESOURCE_KEY]: { capabilities: { active_lane: ribbonActiveLane("fdm") }, domain: { discretization: "fdm" } },
      },
      source: "test" as const,
    };
    expect(
      registry.isEnabled(RIBBON_PHYSICS_CREATE_FROZEN_SPINS_COMMAND, {
        ...base,
        selection: { get: () => null } as never,
      }),
    ).toBe(false);
    expect(
      registry.isEnabled(RIBBON_PHYSICS_CREATE_FROZEN_SPINS_COMMAND, {
        ...base,
        resourceData: {
          [SESSION_STATUS_RESOURCE_KEY]: { domain: { discretization: "unknown" } },
        },
        selection: {
          get: () => ({
            kind: "object.root",
            objectId: "film",
            ref: { type: "scene-object", objectRole: "magnet" },
          }),
        } as never,
      }),
    ).toBe(false);
    const magnetSelection = {
      kind: "object.root",
      objectId: "film",
      ref: {
        kind: "object.root",
        nodeId: "model:object:film",
        objectId: "film",
        objectRole: "magnet",
        type: "scene-object",
        visualizationTargetId: "object:film",
      },
    };
    expect(
      registry.isEnabled(RIBBON_PHYSICS_CREATE_FROZEN_SPINS_COMMAND, {
        ...base,
        resourceData: {
          [SESSION_STATUS_RESOURCE_KEY]: { capabilities: { active_lane: ribbonActiveLane("fem") }, domain: { discretization: "fem" } },
        },
        selection: { get: () => magnetSelection } as never,
      }),
    ).toBe(false);
    expect(
      registry.isEnabled(RIBBON_PHYSICS_CREATE_FROZEN_SPINS_COMMAND, {
        ...base,
        selection: {
          get: () => ({
            ...magnetSelection,
            ref: { ...magnetSelection.ref, objectRole: "antenna" },
          }),
        } as never,
      }),
    ).toBe(false);
  });

  it("keeps Oersted and spin torque in the single capability-gated Add Physics menu", () => {
    const content = buildRibbonTabContent("physics", {
      sessionStatus: {
        capabilities: {
          active_lane: {
            ...activeLaneCapabilityFixture(),
            operations: {
              "interaction.oersted_field": {
                state: "supported",
                reason: "Oersted authoring is supported.",
                requires: [],
              },
              "interaction.spin_torque": {
                state: "unsupported",
                reason: "Spin torque is unavailable on this lane.",
                requires: [],
              },
            },
          },
        },
        domain: { discretization: "fem" },
      },
    } as never);
    const core = content?.groups.find((group) => group.id === "physics-core");
    const addPhysics = core?.actions.find((action) => action.id === "physics-interactions");
    const oersted = addPhysics?.menu?.find(
      (node) => node.id === "physics-interactions:oersted_field",
    );
    const torque = addPhysics?.menu?.find(
      (node) => node.id === "physics-interactions:spin_torque",
    );

    expect(oersted).toMatchObject({
      disabled: false,
      label: "Oersted field",
      commandId: RIBBON_PHYSICS_SELECT_INTERACTION_COMMAND,
      commandInput: { interactionId: "oersted_field" },
    });
    expect(torque).toMatchObject({
      disabled: true,
      commandId: RIBBON_PHYSICS_SELECT_INTERACTION_COMMAND,
      commandInput: { interactionId: "spin_torque" },
      tooltip: "Spin torque is unavailable on this lane.",
    });
    expect(content?.groups.some((group) => group.id === "physics-drive")).toBe(false);
    expect(addPhysics?.label).toBe("Add Physics");
  });

  it.each(["fdm", "fem"] as const)(
    "keeps typed spin transport and spin interface authoring in the %s Add Physics menu",
    (discretization) => {
      const content = buildRibbonTabContent("physics", {
        sessionStatus: {
          capabilities: {
            active_lane: ribbonActiveLane(discretization),
          },
          domain: { discretization },
        },
      } as never);
      const core = content?.groups.find((group) => group.id === "physics-core");
      const addPhysics = core?.actions.find(
        (action) => action.id === "physics-interactions",
      );

      expect(addPhysics?.menu?.find(
        (node) => node.id === "physics-resources:spin-transport",
      )).toMatchObject({
        commandId: "ribbon.physics.create-spin-transport",
        disabled: false,
        label: "Spin Transport / SHE",
      });
      expect(addPhysics?.menu?.find(
        (node) => node.id === "physics-resources:spin-interface",
      )).toMatchObject({
        commandId: "ribbon.physics.create-spin-interface",
        disabled: false,
        label: "Spin Interface",
      });
    },
  );

  it("opens a spin-transport draft with the exact selected region scope", async () => {
    const selections: unknown[] = [];
    const currentSelection = {
      kind: "object.region",
      label: "free-layer",
      moduleSource: "explorer",
      nodeId: "model:object:pillar:region:free-layer",
      objectId: "pillar",
      ref: {
        kind: "object.region",
        nodeId: "model:object:pillar:region:free-layer",
        objectId: "pillar",
        regionId: "free-layer",
        type: "scene-object",
        visualizationTargetId: "region:pillar:free-layer",
      },
    };
    const result = await createRibbonCommandRegistry().execute(
      "ribbon.physics.create-spin-transport",
      {
        selection: {
          get: () => currentSelection,
          set: (selection: unknown) => selections.push(selection),
        } as never,
        source: "test",
      },
    );

    expect(result).toEqual({ status: "completed" });
    expect(selections).toEqual([{
      kind: "physics.spin-transport",
      label: "New spin transport",
      nodeId: "model:physics:spin-transport:draft",
      objectId: "pillar",
      ref: {
        draft: true,
        kind: "physics.spin-transport",
        nodeId: "model:physics:spin-transport:draft",
        regionId: "free-layer",
        type: "spin-transport",
      },
    }]);
  });

  it("opens a spin-interface draft without inventing an owner", async () => {
    const selections: unknown[] = [];
    const result = await createRibbonCommandRegistry().execute(
      "ribbon.physics.create-spin-interface",
      {
        selection: {
          get: () => null,
          set: (selection: unknown) => selections.push(selection),
        } as never,
        source: "test",
      },
    );

    expect(result).toEqual({ status: "completed" });
    expect(selections).toEqual([{
      kind: "physics.spin-interface",
      label: "New spin interface",
      nodeId: "model:physics:spin-interface:draft",
      objectId: null,
      ref: {
        draft: true,
        kind: "physics.spin-interface",
        nodeId: "model:physics:spin-interface:draft",
        type: "spin-interface",
      },
    }]);
  });

  it("owns Microstrip and CPW once in Geometry while keeping their command IDs registered", () => {
    const commands = createControlRoomCommandRegistry();
    const geometryActions = ALL_TAB_CONTENT.geometry.groups.flatMap(
      (group) => group.actions,
    );
    const rfGroup = ALL_TAB_CONTENT.physics.groups.find(
      (group) => group.id === "rf-sources",
    );
    for (const commandId of [
      "geometry.add-microstrip-antenna",
      "geometry.add-cpw-antenna",
    ]) {
      expect(commands.get(commandId), commandId).toBeDefined();
      expect(
        geometryActions.filter((action) => action.id === commandId),
        commandId,
      ).toHaveLength(1);
      expect(geometryActions.find((action) => action.id === commandId)?.disabled).not.toBe(true);
      expect(
        rfGroup?.actions.some(
          (action) => action.id === commandId || action.commandId === commandId,
        ),
        commandId,
      ).toBe(false);
    }
  });

  it("wires global Surface and Texture ribbon menus to object and part display defaults", async () => {
    const visualization = new ObjectVisualizationController();
    const content = buildRibbonTabContent("view", {
      commandContext: { source: "test", visualization },
      commands: createRibbonCommandRegistry(),
      selection: {
        kind: null,
        label: null,
        moduleSource: null,
        nodeId: null,
        objectId: null,
        ref: null,
      },
      sessionStatus: {
        resources: { field_revision: 12, fields_revision: 12 },
      } as never,
      visualization,
      visualizationSnapshot: visualization.getSnapshot(),
    });
    const globalGroup = content?.groups.find(
      (group) => group.id === "view-global-display",
    );
    const surfaceAction = globalGroup?.actions.find(
      (action) => action.id === "view-surface",
    );
    const textureAction = globalGroup?.actions.find(
      (action) => action.id === "view-texture",
    );
    const surfaceVisibleNode = surfaceAction?.menu?.find(
      (node) => node.type === "checkbox" && node.id === "surface:visible",
    );
    const textureSourceNode = textureAction?.menu?.find(
      (node) => node.type === "radio-group" && node.id === "texture:source",
    );
    const textureStatusNode = textureAction?.menu?.find(
      (node) => node.type === "status" && node.id === "texture:field-status",
    );

    expect(surfaceVisibleNode).toMatchObject({ checked: true });
    expect(textureSourceNode).toMatchObject({ value: "orientation" });
    expect(textureStatusNode).toMatchObject({
      tone: "success",
      value: "available r12",
    });
    if (
      surfaceVisibleNode?.type !== "checkbox" ||
      textureSourceNode?.type !== "radio-group"
    ) {
      throw new Error("Expected global surface and texture controls");
    }

    const commandContext = { visualization };
    await runRibbonNode(surfaceVisibleNode, false, commandContext);
    await runRibbonNode(textureSourceNode, "component_y", commandContext);

    expect(visualization.getSettings({ id: "free-layer", kind: "object" }))
      .toMatchObject({
        shaderColorMode: "y",
        shaderVisible: false,
        surfaceColorSource: "component_y",
      });
    expect(visualization.getSettings({ id: "part-a", kind: "part" }))
      .toMatchObject({
        shaderColorMode: "y",
        shaderVisible: false,
        surfaceColorSource: "component_y",
      });
  });

  it("persists selected airbox vector style separately from display state", async () => {
    const { context, invalidations, patches } =
      createVisualizationRibbonContext({
        layers: {
          airbox: {
            opacity: 0.28,
            points: { opacity: 1, visible: true },
            surface: { opacity: 1, visible: false },
            vectors: { density: 128, domain: "airbox_only", visible: true },
            visible: true,
            wireframe: { opacity: 1, visible: true },
          },
        },
        revision: 7,
      });
    const selection = {
      kind: "airbox.visualization" as const,
      label: "Airbox Visualization",
      moduleSource: "test",
      nodeId: "model:airbox:visualization",
      objectId: null,
      ref: null,
    };
    const content = buildRibbonTabContent("view", {
      ...context,
      selection,
    });
    const selectedGroup = content?.groups.find(
      (group) => group.id === "view-selected-display",
    );
    const textureAction = selectedGroup?.actions.find(
      (action) => action.id === "view-selected-texture",
    );
    const renderAction = selectedGroup?.actions.find(
      (action) => action.id === "view-selected-render",
    );
    const surfaceColoringNode = textureAction?.menu?.find(
      (node) =>
        node.type === "radio-group" &&
        node.id === "selected-texture:surface-coloring",
    );
    const vectorThicknessNode = textureAction?.menu?.find(
      (node) =>
        node.type === "slider" &&
        node.id === "selected-texture:vector-thickness",
    );
    const wireframeColorNode = renderAction?.menu?.find(
      (node) => node.type === "color" && node.id === "selected:wireframe-color",
    );
    const pointColorNode = renderAction?.menu?.find(
      (node) => node.type === "color" && node.id === "selected:point-color",
    );
    const visibleNode = renderAction?.menu?.find(
      (node) => node.type === "checkbox" && node.id === "selected:visible",
    );

    expect(surfaceColoringNode).toBeUndefined();
    expect(vectorThicknessNode).toMatchObject({ disabled: false, value: 1 });
    expect(wireframeColorNode).toMatchObject({
      disabled: false,
      value: "var(--fm-airbox-wire)",
    });
    expect(pointColorNode).toMatchObject({
      disabled: false,
      value: "var(--fm-info)",
    });

    if (
      vectorThicknessNode?.type !== "slider" ||
      wireframeColorNode?.type !== "color" ||
      visibleNode?.type !== "checkbox"
    ) {
      throw new Error("Expected selected airbox style controls");
    }

    const commandContext = { ...context, selection };
    await runRibbonNode(vectorThicknessNode, 2.4, commandContext);
    await runRibbonNode(wireframeColorNode, "#ffffff", commandContext);
    await runRibbonNode(visibleNode, false, commandContext);

    expect(patches).toHaveLength(3);
    expect(patches).toMatchObject([
      { overrides: [{ style: { vector_thickness: 2.4 } }] },
      { overrides: [{ style: { wireframe_color: "#ffffff" } }] },
      { layers: { airbox: { visible: false } } },
    ]);
    await vi.waitFor(() =>
      expect(invalidations).toEqual([
        [VISUALIZATION_STATE_PATH, 41],
        [VISUALIZATION_STATE_PATH, 42],
        [VISUALIZATION_STATE_PATH, 43],
      ]),
    );
  });

  it("keeps mixed local airbox controls out of pending backend overlays", async () => {
    const { context, patches } = createVisualizationRibbonContext({ revision: 7 });
    const result = await context.commands.execute(
      RIBBON_VISUALIZATION_PATCH_TARGET_COMMAND,
      context.commandContext,
      visualizationTargetCommandInput(AIRBOX_VISUALIZATION_TARGET, {
        vectorCenteringEnabled: false,
        visible: false,
      }),
    );

    expect(result).toMatchObject({ status: "completed" });
    expect(context.visualization.getSnapshot()).toMatchObject({
      pendingOverrides: {
        airbox: { baseRevision: 7, patch: { visible: false } },
      },
      viewportPreferences: {
        airbox: { vectorCenteringEnabled: false },
      },
    });
    expect(patches).toMatchObject([{ layers: { airbox: { visible: false } } }]);
    expect(JSON.stringify(patches)).not.toContain("vectorCenteringEnabled");
  });

  it("wires the global Airbox ribbon menu to the airbox visualization target", async () => {
    const visualization = new ObjectVisualizationController();
    const content = buildRibbonTabContent("view", {
      commandContext: { source: "test", visualization },
      commands: createRibbonCommandRegistry(),
      selection: {
        kind: null,
        label: null,
        moduleSource: null,
        nodeId: null,
        objectId: null,
        ref: null,
      },
      visualization,
      visualizationSnapshot: visualization.getSnapshot(),
    });
    const airboxAction = content?.groups
      .find((group) => group.id === "view-global-display")
      ?.actions.find((action) => action.id === "view-airbox");
    const visibleNode = airboxAction?.menu?.find(
      (node) => node.type === "checkbox" && node.id === "airbox:visible",
    );
    const vectorsNode = airboxAction?.menu?.find(
      (node) => node.type === "checkbox" && node.id === "airbox:vectors",
    );

    expect(airboxAction?.disabled).toBe(false);
    expect(visibleNode).toMatchObject({
      checked: true,
      disabled: false,
    });
    expect(vectorsNode).toMatchObject({
      checked: false,
      disabled: false,
    });

    if (visibleNode?.type !== "checkbox" || vectorsNode?.type !== "checkbox") {
      throw new Error("Expected airbox checkbox controls");
    }

    await runRibbonNode(visibleNode, false, { visualization });
    await runRibbonNode(vectorsNode, true, { visualization });

    expect(visualization.getSettings(AIRBOX_VISUALIZATION_TARGET)).toMatchObject({
      vectorsVisible: true,
      visible: false,
    });
  });

  it("patches canonical visualization state from global Airbox controls", async () => {
    const { context, invalidations, patches } =
      createVisualizationRibbonContext({
        layers: {
          airbox: {
            points: { opacity: 1, visible: false },
            surface: { opacity: 0.28, visible: false },
            vectors: { density: 128, domain: "airbox_only", visible: false },
            visible: true,
            wireframe: { opacity: 1, visible: true },
          },
        },
        revision: 7,
      });
    const content = buildRibbonTabContent("view", context);
    const airboxAction = content?.groups
      .find((group) => group.id === "view-global-display")
      ?.actions.find((action) => action.id === "view-airbox");
    const visibleNode = airboxAction?.menu?.find(
      (node) => node.type === "checkbox" && node.id === "airbox:visible",
    );
    const vectorsNode = airboxAction?.menu?.find(
      (node) => node.type === "checkbox" && node.id === "airbox:vectors",
    );
    const extentNode = airboxAction?.menu?.find(
      (node) => node.type === "radio-group" && node.id === "airbox:extent",
    );
    const renderModeNode = airboxAction?.menu?.find(
      (node) => node.type === "radio-group" && node.id === "airbox:render-mode",
    );

    expect(visibleNode).toMatchObject({ checked: true });
    expect(vectorsNode).toMatchObject({ checked: false });
    expect(extentNode).toMatchObject({
      disabled: false,
      value: "full",
    });
    expect(renderModeNode).toMatchObject({
      disabled: false,
      value: "wireframe",
    });
    expect(airboxAction?.menu?.some((node) =>
      [
        "airbox:shaded",
        "airbox:wireframe",
        "airbox:frame",
        "airbox:points",
        "airbox:wireframe-scope",
        "airbox:points-scope",
        "airbox:vectors-scope",
      ].includes(node.id)
    )).toBe(false);
    if (
      visibleNode?.type !== "checkbox" ||
      vectorsNode?.type !== "checkbox" ||
      extentNode?.type !== "radio-group" ||
      renderModeNode?.type !== "radio-group"
    ) {
      throw new Error("Expected airbox display controls");
    }

    await runRibbonNode(extentNode, "surface", context);
    await runRibbonNode(visibleNode, false, context);
    await runRibbonNode(vectorsNode, true, context);

    expect(patches).toMatchObject([
      {
        overrides: [
          {
            display: {
              geometry_scope: "surface",
            },
            scope: "airbox",
            scope_id: "airbox",
          },
        ],
      },
      {
        layers: {
          airbox: {
            visible: false,
          },
        },
      },
      {
        layers: {
          airbox: {
            vectors: {
              domain: "airbox_only",
              visible: true,
            },
          },
        },
      },
    ]);
    await vi.waitFor(() =>
      expect(invalidations).toEqual([
        [VISUALIZATION_STATE_PATH, 41],
        [VISUALIZATION_STATE_PATH, 42],
        [VISUALIZATION_STATE_PATH, 43],
      ]),
    );
  });

  it("resets airbox layers and removes its override through the ribbon command", async () => {
    const { context, patches } = createVisualizationRibbonContext({
      overrides: [
        {
          scope: "airbox",
          scope_id: "airbox",
          quantity: { active_quantity_id: "H_eff" },
          style: { vector_alpha: 0.4 },
        },
        {
          scope: "object",
          scope_id: "film",
          quantity: { active_quantity_id: "m" },
        },
      ],
      revision: 7,
    });
    const content = buildRibbonTabContent("view", context);
    const airboxAction = content?.groups
      .find((group) => group.id === "view-global-display")
      ?.actions.find((action) => action.id === "view-airbox");
    const resetNode = airboxAction?.menu?.find(
      (node) => node.type === "item" && node.id === "airbox:reset",
    );

    expect(resetNode).toMatchObject({
      commandId: RIBBON_VISUALIZATION_RESET_AIRBOX_COMMAND,
    });
    if (resetNode?.type !== "item") {
      throw new Error("Expected airbox reset control");
    }

    await runRibbonNode(resetNode, undefined, context.commandContext);

    expect(patches).toEqual([
      {
        layers: {
          airbox: {
            bounds: { opacity: 1, visible: false },
            vectors: { density: 1200, domain: "airbox_only", visible: false },
            visible: true,
            wireframe: { opacity: 1, visible: false },
          },
        },
        overrides: [
          {
            scope: "object",
            scope_id: "film",
            quantity: { active_quantity_id: "m" },
          },
        ],
      },
    ]);
  });

  it("patches airbox vector controls through canonical visualization state", async () => {
    const { context, patches } = createVisualizationRibbonContext({
      layers: {
        airbox: {
          opacity: 0.28,
          points: { opacity: 1, visible: false },
          surface: { opacity: 1, visible: false },
          vectors: { density: 128, domain: "airbox_only", visible: true },
          visible: true,
          wireframe: { opacity: 1, visible: true },
        },
      },
      vector_style: {
        alpha: 0.9,
        color_mode: "orientation",
        length_scale: 1,
        thickness: 1,
      },
      overrides: [
        {
          scope: "airbox",
          scope_id: "airbox",
          style: {
            vector_length_scale: 1.8,
            vector_thickness: 1.2,
          },
        },
      ],
    });
    const content = buildRibbonTabContent("view", context);
    const airboxAction = content?.groups
      .find((group) => group.id === "view-global-display")
      ?.actions.find((action) => action.id === "view-airbox");
    const extentNode = airboxAction?.menu?.find(
      (node) => node.type === "radio-group" && node.id === "airbox:extent",
    );
    const vectorSizeNode = airboxAction?.menu?.find(
      (node) => node.type === "submenu" && node.id === "airbox:vectors-submenu",
    );
    const vectorColorsNode = airboxAction?.menu?.find(
      (node) => node.type === "submenu" && node.id === "airbox:vector-colors",
    );

    if (vectorSizeNode?.type !== "submenu" || vectorColorsNode?.type !== "submenu") {
      throw new Error("Expected airbox vector submenus");
    }

    const densityNode = vectorSizeNode.nodes.find(
      (node) => node.type === "slider" && node.id === "airbox:vectors-density",
    );
    const lengthNode = vectorSizeNode.nodes.find(
      (node) => node.type === "slider" && node.id === "airbox:vectors-length",
    );
    const thicknessNode = vectorSizeNode.nodes.find(
      (node) => node.type === "slider" && node.id === "airbox:vectors-thickness",
    );
    const coloringNode = vectorColorsNode.nodes.find(
      (node) => node.type === "radio-group" && node.id === "airbox:vector-coloring",
    );

    expect(densityNode).toMatchObject({ value: 128 });
    expect(extentNode).toMatchObject({ disabled: false, value: "full" });
    expect(lengthNode).toMatchObject({ value: 1.8 });
    expect(thicknessNode).toMatchObject({ value: 1.2 });
    expect(coloringNode).toMatchObject({ value: "orientation" });

    if (
      densityNode?.type !== "slider" ||
      lengthNode?.type !== "slider" ||
      extentNode?.type !== "radio-group" ||
      thicknessNode?.type !== "slider" ||
      coloringNode?.type !== "radio-group"
    ) {
      throw new Error("Expected airbox vector controls");
    }

    await runRibbonNode(extentNode, "surface", context);
    await runRibbonNode(densityNode, 256, context);
    await runRibbonNode(lengthNode, 2.4, context);
    await runRibbonNode(thicknessNode, 1.6, context);
    await runRibbonNode(coloringNode, "x", context);

    expect(patches).toHaveLength(5);
    expect(patches[0]).toMatchObject({
      overrides: [
        {
          display: {
            geometry_scope: "surface",
          },
          scope: "airbox",
          scope_id: "airbox",
        },
      ],
    });
    expect(patches[1]).toMatchObject({
      layers: {
        airbox: {
          vectors: {
            density: 256,
            domain: "airbox_only",
          },
        },
      },
    });
    expect(patches[2]).toMatchObject({
      overrides: [
        {
          scope: "airbox",
          scope_id: "airbox",
          style: {
            vector_length_scale: 2.4,
            vector_thickness: 1.2,
          },
        },
      ],
    });
    expect(patches[2]).not.toHaveProperty("vector_style");
    expect(patches[3]).toMatchObject({
      overrides: [
        {
          scope: "airbox",
          scope_id: "airbox",
          style: {
            vector_length_scale: 1.8,
            vector_thickness: 1.6,
          },
        },
      ],
    });
    expect(patches[3]).not.toHaveProperty("vector_style");
    expect(patches[4]).toMatchObject({
      overrides: [
        {
          scope: "airbox",
          scope_id: "airbox",
          style: { vector_color_mode: "x" },
        },
      ],
    });
  });

  it("keeps selected airbox display controls synchronized with canonical state", async () => {
    const { context, invalidations, patches } =
      createVisualizationRibbonContext({
        layers: {
          airbox: {
            opacity: 0.28,
            points: { opacity: 1, visible: false },
            surface: { opacity: 1, visible: false },
            vectors: { density: 128, domain: "airbox_only", visible: false },
            visible: false,
            wireframe: { opacity: 1, visible: true },
          },
        },
        revision: 7,
      });
    const selection = {
      kind: "airbox.visualization" as const,
      label: "Airbox Visualization",
      moduleSource: "test",
      nodeId: "model:airbox:visualization",
      objectId: null,
      ref: null,
    };
    const content = buildRibbonTabContent("view", {
      ...context,
      selection,
    });
    const selectedGroup = content?.groups.find(
      (group) => group.id === "view-selected-display",
    );
    const renderAction = selectedGroup?.actions.find(
      (action) => action.id === "view-selected-render",
    );
    const visibleNode = renderAction?.menu?.find(
      (node) => node.type === "checkbox" && node.id === "selected:visible",
    );
    const renderModeNode = renderAction?.menu?.find(
      (node) => node.type === "radio-group" && node.id === "selected:render-mode",
    );

    expect(visibleNode).toMatchObject({ checked: false });
    expect(renderModeNode).toMatchObject({
      value: "wireframe",
      disabled: true,
    });
    expect(renderAction?.menu?.some((node) =>
      ["selected:frame", "selected:wireframe", "selected:points"].includes(node.id)
    )).toBe(false);

    if (
      visibleNode?.type !== "checkbox" ||
      renderModeNode?.type !== "radio-group"
    ) {
      throw new Error("Expected selected airbox display controls");
    }

    const commandContext = { ...context, selection };
    await runRibbonNode(visibleNode, true, commandContext);

    expect(patches).toMatchObject([
      {
        layers: {
          airbox: {
            visible: true,
          },
        },
      },
    ]);
    expect(context.visualization.getSettings(AIRBOX_VISUALIZATION_TARGET))
      .toMatchObject({ boundsVisible: false });
    await vi.waitFor(() =>
      expect(invalidations).toEqual([[VISUALIZATION_STATE_PATH, 41]]),
    );
  });

  it("shows hidden airbox pass controls as inactive in the global View menu", () => {
    const { context } = createVisualizationRibbonContext({
      layers: {
        airbox: {
          opacity: 0.28,
          points: { opacity: 1, visible: true },
          surface: { opacity: 1, visible: true },
          vectors: { density: 128, domain: "airbox_only", visible: true },
          visible: false,
          wireframe: { opacity: 1, visible: true },
        },
      },
    });
    const content = buildRibbonTabContent("view", context);
    const airboxAction = content?.groups
      .find((group) => group.id === "view-global-display")
      ?.actions.find((action) => action.id === "view-airbox");
    const visibleNode = airboxAction?.menu?.find(
      (node) => node.type === "checkbox" && node.id === "airbox:visible",
    );
    const renderModeNode = airboxAction?.menu?.find(
      (node) => node.type === "radio-group" && node.id === "airbox:render-mode",
    );
    const vectorsNode = airboxAction?.menu?.find(
      (node) => node.type === "checkbox" && node.id === "airbox:vectors",
    );

    expect(visibleNode).toMatchObject({ checked: false, disabled: false });
    expect(renderModeNode).toMatchObject({ value: "points", disabled: true });
    expect(vectorsNode).toMatchObject({ checked: false, disabled: true });
  });

  it("wires the global Frame ribbon menu to object and part display defaults", async () => {
    const visualization = new ObjectVisualizationController();
    const content = buildRibbonTabContent("view", {
      commandContext: { source: "test", visualization },
      commands: createRibbonCommandRegistry(),
      selection: {
        kind: null,
        label: null,
        moduleSource: null,
        nodeId: null,
        objectId: null,
        ref: null,
      },
      visualization,
      visualizationSnapshot: visualization.getSnapshot(),
    });
    const frameAction = content?.groups
      .find((group) => group.id === "view-display")
      ?.actions.find((action) => action.id === "view-dimension-frame");
    const frameNode = frameAction?.menu?.find(
      (node) => node.type === "checkbox" && node.id === "frame:object-bounds",
    );
    const dimensionModeNode = frameAction?.menu?.find(
      (node) => node.type === "radio-group" && node.id === "frame:dimension-mode",
    );
    const gridDensityNode = frameAction?.menu?.find(
      (node) => node.type === "radio-group" && node.id === "frame:grid-density",
    );
    const scaleLabelsNode = frameAction?.menu?.find(
      (node) => node.type === "checkbox" && node.id === "frame:scale-labels",
    );
    const scaleUnitNode = frameAction?.menu?.find(
      (node) => node.type === "radio-group" && node.id === "frame:scale-unit",
    );

    expect(frameAction).toMatchObject({
      id: "view-dimension-frame",
      label: "Frame",
    });
    expect(dimensionModeNode).toMatchObject({
      value: "floor",
      items: [
        expect.objectContaining({
          commandId: "viewport-3d.dimension-frame-floor",
          value: "floor",
        }),
        expect.objectContaining({
          commandId: "viewport-3d.dimension-frame-cage",
          value: "cage",
        }),
        expect.objectContaining({
          commandId: "viewport-3d.dimension-frame-off",
          value: "off",
        }),
      ],
    });
    expect(gridDensityNode).toMatchObject({
      value: "auto",
      items: [
        expect.objectContaining({
          commandId: "viewport-3d.dimension-density-auto",
          value: "auto",
        }),
        expect.objectContaining({
          commandId: "viewport-3d.dimension-density-coarse",
          value: "coarse",
        }),
        expect.objectContaining({
          commandId: "viewport-3d.dimension-density-fine",
          value: "fine",
        }),
      ],
    });
    expect(scaleLabelsNode).toMatchObject({
      checked: true,
      commandId: "viewport-3d.scale-labels-toggle",
    });
    expect(scaleUnitNode).toMatchObject({
      value: "auto",
      items: [
        expect.objectContaining({
          commandId: "viewport-3d.scale-unit-auto",
          value: "auto",
        }),
        expect.objectContaining({
          commandId: "viewport-3d.scale-unit-nm",
          value: "nm",
        }),
        expect.objectContaining({
          commandId: "viewport-3d.scale-unit-um",
          value: "um",
        }),
        expect.objectContaining({
          commandId: "viewport-3d.scale-unit-mm",
          value: "mm",
        }),
        expect.objectContaining({
          commandId: "viewport-3d.scale-unit-m",
          value: "m",
        }),
      ],
    });

    expect(frameNode).toMatchObject({
      checked: false,
      disabled: false,
    });

    if (frameNode?.type !== "checkbox") {
      throw new Error("Expected object frame checkbox control");
    }

    await runRibbonNode(frameNode, true, { visualization });

    expect(visualization.getSettings({ id: "free-layer", kind: "object" }))
      .toMatchObject({ boundsVisible: true });
    expect(visualization.getSettings({ id: "part-a", kind: "part" }))
      .toMatchObject({ boundsVisible: true });
  });

  it("focuses the airbox ribbon action by selecting the airbox visualization node", async () => {
    const selectionSet = vi.fn();
    const content = buildRibbonTabContent("view", {
      commandContext: {
        selection: { set: selectionSet } as never,
        source: "ribbon",
      },
      commands: createRibbonCommandRegistry(),
      selection: {
        kind: null,
        label: null,
        moduleSource: null,
        nodeId: null,
        objectId: null,
        ref: null,
      },
      visualization: new ObjectVisualizationController(),
      visualizationSnapshot: new ObjectVisualizationController().getSnapshot(),
    });
    const airboxAction = content?.groups
      .find((group) => group.id === "view-global-display")
      ?.actions.find((action) => action.id === "view-airbox");
    const focusNode = airboxAction?.menu?.find(
      (node) => node.type === "item" && node.id === "airbox:focus",
    );

    expect(focusNode).toMatchObject({ disabled: false });
    if (focusNode?.type !== "item") {
      throw new Error("Expected airbox focus menu item");
    }

    await runRibbonNode(focusNode, undefined, {
      selection: { set: selectionSet } as never,
      source: "ribbon",
    });

    expect(selectionSet).toHaveBeenCalledWith(
      {
        kind: "airbox.visualization",
        label: "Airbox Visualization",
        nodeId: "model:airbox:visualization",
        objectId: null,
        ref: {
          kind: "airbox.visualization",
          nodeId: "model:airbox:visualization",
          type: "airbox",
          visualizationTargetId: "airbox",
        },
      },
      "ribbon",
    );
  });

  it("patches canonical visualization state from global Quantity controls", async () => {
    const { context, invalidations, patches } =
      createVisualizationRibbonContext({
        active_quantity_id: "m",
        layers: {
          quantity_overlay: { visible: true },
        },
        quantity: {
          active_quantity_id: "m",
          auto_contrast: true,
          colormap: "viridis",
          field_component: "magnitude",
        },
        revision: 7,
      });
    const content = buildRibbonTabContent("view", context);
    const quantityAction = content?.groups
      .find((group) => group.id === "view-global-display")
      ?.actions.find((action) => action.id === "view-quantity");
    const sourceNode = quantityAction?.menu?.find(
      (node) => node.type === "radio-group" && node.id === "quantity:source",
    );
    const overlayNode = quantityAction?.menu?.find(
      (node) => node.type === "checkbox" && node.id === "quantity:overlay-visible",
    );

    expect(sourceNode).toMatchObject({ value: "m" });
    expect(overlayNode).toMatchObject({ checked: true });
    if (sourceNode?.type !== "radio-group" || overlayNode?.type !== "checkbox") {
      throw new Error("Expected quantity source and overlay controls");
    }

    await runRibbonNode(sourceNode, "H_demag", context);
    await runRibbonNode(overlayNode, false, context);

    expect(patches).toEqual([
      {
        active_quantity_id: "H_demag",
        quantity: { active_quantity_id: "H_demag" },
      },
      {
        layers: { quantity_overlay: { visible: false } },
      },
    ]);
    await vi.waitFor(() =>
      expect(invalidations).toEqual([
        [VISUALIZATION_STATE_PATH, 41],
        [VISUALIZATION_STATE_PATH, 42],
      ]),
    );
  });

  it("restores modular Analyze, Compare, Layout, and Export groups on Results tab without Live 3D quantity leakage", () => {
    const { context } = createVisualizationRibbonContext({
      active_quantity_id: "m",
      quantity: { active_quantity_id: "m" },
      revision: 7,
    });
    const content = buildRibbonTabContent("results", context);
    expect(content?.groups.map((group) => group.title)).toEqual([
      "Analyze",
      "Compare",
      "Layout",
      "Export",
    ]);
    expect(content?.groups.some((group) => group.id === "quantity")).toBe(false);
  });

  it("offers only working commands on the analysis contextual tab", () => {
    const content = buildAnalysisContextTabContent();
    const commandIds = content.groups.flatMap((group) => group.actions.map((action) => action.commandId));

    expect(content.groups.map((group) => group.id)).toEqual(["analysis-view", "analysis-mode-field"]);
    expect(commandIds).toEqual([
      "ribbon.analysis.show-chart",
      "ribbon.results.layout-2d",
      "ribbon.analysis.show-field",
      "ribbon.analysis.show-chart-and-field",
      "ribbon.results.compare-modes-ab",
      "analysis.frequency-domain.stop-3d-animation",
      "analysis.frequency-domain.clear-3d-overlay",
    ]);
    const registered = new Set(RIBBON_COMMANDS.map((command) => command.id));
    expect(registered.has("ribbon.analysis.show-chart")).toBe(true);
    expect(registered.has("ribbon.analysis.show-field")).toBe(true);
    expect(registered.has("ribbon.results.open-analyze")).toBe(true);
  });

  it("leaves the mode visualization when another Live 3D quantity is chosen", async () => {
    const { context } = createVisualizationRibbonContext({
      active_quantity_id: "m",
      quantity: { active_quantity_id: "m" },
      revision: 7,
    });
    const analysisFieldOverlay = new AnalysisFieldOverlayController();
    analysisFieldOverlay.set({
      fieldId: "analysis:eigen:sample-0006:mode-0001",
      label: "Mode 1",
      query: { view: "phase_rotated_real" },
      source: "eigen-mode",
    } as never);

    await createRibbonCommandRegistry().execute(
      RIBBON_VISUALIZATION_APPLY_GLOBAL_QUANTITY_COMMAND,
      {
        ...context.commandContext,
        analysisFieldOverlay,
        input: { activeQuantityId: "H_eff", clearTargetQuantities: true },
        source: "ribbon",
      } as CommandContext,
    );

    expect(analysisFieldOverlay.getSnapshot()).toBeNull();
  });

  it("patches canonical visualization state from global quantity command", async () => {
    const { context, invalidations, patches } =
      createVisualizationRibbonContext({
        active_quantity_id: "m",
        quantity: { active_quantity_id: "m" },
        revision: 7,
      });

    await createRibbonCommandRegistry().execute(
      RIBBON_VISUALIZATION_APPLY_GLOBAL_QUANTITY_COMMAND,
      {
        ...context,
        input: { activeQuantityId: "H_eff", clearTargetQuantities: true },
        source: "ribbon",
      } as unknown as CommandContext,
    );
    await createRibbonCommandRegistry().execute(
      RIBBON_VISUALIZATION_APPLY_GLOBAL_QUANTITY_COMMAND,
      {
        ...context,
        input: { activeQuantityId: "eden_total", clearTargetQuantities: true },
        source: "ribbon",
      } as unknown as CommandContext,
    );
    await createRibbonCommandRegistry().execute(
      RIBBON_VISUALIZATION_APPLY_GLOBAL_QUANTITY_COMMAND,
      {
        ...context,
        input: { activeQuantityId: "H_demag", clearTargetQuantities: true },
        source: "ribbon",
      } as unknown as CommandContext,
    );

    expect(patches).toEqual([
      {
        active_quantity_id: "H_eff",
        overrides: [],
        quantity: { active_quantity_id: "H_eff" },
      },
      {
        active_quantity_id: "eden_total",
        overrides: [],
        quantity: { active_quantity_id: "eden_total" },
      },
      {
        active_quantity_id: "H_demag",
        overrides: [],
        quantity: { active_quantity_id: "H_demag" },
      },
    ]);
    await vi.waitFor(() =>
      expect(invalidations).toEqual([
        [VISUALIZATION_STATE_PATH, 41],
        [VISUALIZATION_STATE_PATH, 42],
        [VISUALIZATION_STATE_PATH, 43],
      ]),
    );
  });

  it("replaces local and remote target quantities from global quantity command", async () => {
    const target = { id: "object:film", kind: "object" as const, label: "film" };
    const { context, patches } = createVisualizationRibbonContext({
      active_quantity_id: "H_demag",
      quantity: { active_quantity_id: "H_demag" },
      overrides: [
        {
          scope: "object",
          scope_id: "film",
          display: { wireframe: { visible: true } },
          quantity: { active_quantity_id: "H_demag" },
        },
      ],
      revision: 7,
    });
    context.visualization.patchTarget(target, {
      activeQuantityId: "H_demag",
      wireframeVisible: true,
    });

    await createRibbonCommandRegistry().execute(
      RIBBON_VISUALIZATION_APPLY_GLOBAL_QUANTITY_COMMAND,
      {
        ...context.commandContext,
        input: { activeQuantityId: "H_eff", clearTargetQuantities: true },
        source: "ribbon",
      } as CommandContext,
    );

    expect(context.visualization.getSnapshot().overrides[target.id]).toEqual({
      wireframeVisible: true,
    });
    expect(patches).toEqual([
      {
        active_quantity_id: "H_eff",
        overrides: [
          {
            scope: "object",
            scope_id: "film",
            display: { wireframe: { visible: true } },
          },
        ],
        quantity: { active_quantity_id: "H_eff" },
      },
    ]);
  });

  it("flushes global Quantity changes immediately through visualization sync", async () => {
    const { context, patches } = createVisualizationRibbonContext({
      active_quantity_id: "m",
      quantity: {
        active_quantity_id: "m",
        auto_contrast: true,
        colormap: "viridis",
        field_component: "magnitude",
      },
      revision: 7,
    });
    const queuedPatches: VisualizationStatePatch[] = [];
    const flushNow = vi.fn(async () => undefined);
    const content = buildRibbonTabContent("view", context);
    const quantityAction = content?.groups
      .find((group) => group.id === "view-global-display")
      ?.actions.find((action) => action.id === "view-quantity");
    const sourceNode = quantityAction?.menu?.find(
      (node) => node.type === "radio-group" && node.id === "quantity:source",
    );

    if (sourceNode?.type !== "radio-group") {
      throw new Error("Expected quantity source control");
    }

    await runRibbonNode(sourceNode, "H_eff", {
      ...context,
      visualizationSync: {
        flushNow,
        queuePatch: (patch: VisualizationStatePatch) => {
          queuedPatches.push(patch);
        },
      } as never,
    });

    expect(queuedPatches).toEqual([
      {
        active_quantity_id: "H_eff",
        quantity: { active_quantity_id: "H_eff" },
      },
    ]);
    expect(flushNow).toHaveBeenCalledTimes(1);
    expect(patches).toEqual([]);
  });

  it("does not mark canonical-equivalent target quantities as mixed", () => {
    const { context } =
      createVisualizationRibbonContext({
        active_quantity_id: "H_eff",
        overrides: [
          {
            scope: "object",
            scope_id: "free-layer",
            quantity: { active_quantity_id: "h_eff" },
          },
        ],
        quantity: {
          active_quantity_id: "H_eff",
          auto_contrast: true,
          colormap: "viridis",
          field_component: "magnitude",
        },
        revision: 7,
      });
    const content = buildRibbonTabContent("view", context);
    const quantityAction = content?.groups
      .find((group) => group.id === "view-global-display")
      ?.actions.find((action) => action.id === "view-quantity");
    const mixedNode = quantityAction?.menu?.find(
      (node) => node.type === "status" && node.id === "quantity:mixed-targets",
    );

    expect(quantityAction?.iconColor).toBe("text-sky-300");
    expect(mixedNode).toBeUndefined();
  });

  it("canonicalizes selected target quantity radio values", () => {
    const { context } =
      createVisualizationRibbonContext({
        active_quantity_id: "H_eff",
        overrides: [
          {
            scope: "object",
            scope_id: "free-layer",
            quantity: { active_quantity_id: "h_eff" },
          },
        ],
        quantity: { active_quantity_id: "H_eff" },
        revision: 7,
      });
    const selection = {
      kind: "object.visualization" as const,
      label: "Free layer",
      moduleSource: "test",
      nodeId: "model:object:free-layer:visualization",
      objectId: "free-layer",
      ref: null,
    };
    const content = buildRibbonTabContent("view", {
      ...context,
      selection,
    });
    const selectedGroup = content?.groups.find(
      (group) => group.id === "view-selected-display",
    );
    const textureAction = selectedGroup?.actions.find(
      (action) => action.id === "view-selected-texture",
    );
    const quantityNode = textureAction?.menu?.find(
      (node) =>
        node.type === "radio-group" && node.id === "selected-texture:quantity",
    );

    expect(quantityNode).toMatchObject({
      value: "H_eff",
    });
  });

  it("marks global Quantity controls as mixed and can clear per-target quantities", async () => {
    const { context, invalidations, patches } =
      createVisualizationRibbonContext({
        active_quantity_id: "m",
        layers: {
          quantity_overlay: { visible: true },
        },
        overrides: [
          {
            scope: "airbox",
            scope_id: "airbox",
            quantity: { active_quantity_id: "h_eff" },
          },
          {
            scope: "object",
            scope_id: "free-layer",
            display: { visible: true },
            quantity: { active_quantity_id: "h_demag" },
          },
        ],
        quantity: {
          active_quantity_id: "m",
          auto_contrast: true,
          colormap: "viridis",
          field_component: "magnitude",
        },
        revision: 7,
      });
    const content = buildRibbonTabContent("view", context);
    const quantityAction = content?.groups
      .find((group) => group.id === "view-global-display")
      ?.actions.find((action) => action.id === "view-quantity");
    const sourceNode = quantityAction?.menu?.find(
      (node) => node.type === "radio-group" && node.id === "quantity:source",
    );
    const mixedNode = quantityAction?.menu?.find(
      (node) => node.type === "status" && node.id === "quantity:mixed-targets",
    );

    expect(quantityAction?.iconColor).toBe("text-amber-300");
    expect(mixedNode).toMatchObject({
      tone: "warning",
      value: "2 target overrides",
    });
    if (sourceNode?.type !== "radio-group") {
      throw new Error("Expected quantity source control");
    }
    expect(sourceNode.commandId).toBe(
      RIBBON_VISUALIZATION_APPLY_GLOBAL_QUANTITY_COMMAND,
    );

    await runRibbonNode(sourceNode, "h_ex", context);

    expect(patches).toEqual([
      {
        active_quantity_id: "H_ex",
        overrides: [
          {
            scope: "object",
            scope_id: "free-layer",
            display: { visible: true },
          },
        ],
        quantity: { active_quantity_id: "H_ex" },
      },
    ]);
    await vi.waitFor(() =>
      expect(invalidations).toEqual([[VISUALIZATION_STATE_PATH, 41]]),
    );
  });

  it("patches canonical visualization state from global Vectors controls", async () => {
    const { context, patches } = createVisualizationRibbonContext({
      field_component: "magnitude",
      layers: {
        vectors: {
          domain: "auto",
          visible: false,
        },
      },
      sampling: { max_glyphs: 58 },
      vector_style: {
        alpha: 0.9,
        color_mode: "orientation",
        length_scale: 1,
        thickness: 1,
      },
    });
    const content = buildRibbonTabContent("view", context);
    const vectorsAction = content?.groups
      .find((group) => group.id === "view-global-display")
      ?.actions.find((action) => action.id === "view-vectors");
    const visibleNode = vectorsAction?.menu?.find(
      (node) => node.type === "checkbox" && node.id === "vectors:visible",
    );
    const densityNode = vectorsAction?.menu?.find(
      (node) => node.type === "slider" && node.id === "vectors:density",
    );
    const scopeNode = vectorsAction?.menu?.find(
      (node) =>
        node.type === "radio-group" && node.id === "vectors:geometry-scope",
    );
    const placementNode = vectorsAction?.menu?.find(
      (node) => node.type === "submenu" && node.id === "vectors:placement",
    );
    const centeringNode = placementNode?.type === "submenu"
      ? placementNode.nodes.find(
          (node) =>
            node.type === "checkbox" && node.id === "vectors:centered-anchor",
        )
      : undefined;
    const surfaceOffsetNode = placementNode?.type === "submenu"
      ? placementNode.nodes.find(
          (node) =>
            node.type === "checkbox" && node.id === "vectors:surface-offset",
        )
      : undefined;

    expect(visibleNode).toMatchObject({ checked: false });
    expect(densityNode).toMatchObject({ value: 58 });
    expect(scopeNode).toMatchObject({ value: "full" });
    expect(centeringNode).toMatchObject({ checked: true });
    expect(surfaceOffsetNode).toMatchObject({ checked: false });
    if (
      visibleNode?.type !== "checkbox" ||
      densityNode?.type !== "slider" ||
      scopeNode?.type !== "radio-group" ||
      centeringNode?.type !== "checkbox" ||
      surfaceOffsetNode?.type !== "checkbox"
    ) {
      throw new Error("Expected vector visibility, density, scope and placement controls");
    }

    await runRibbonNode(visibleNode, true, context);
    await runRibbonNode(densityNode, 2048, context);
    await runRibbonNode(scopeNode, "surface", context);
    await runRibbonNode(centeringNode, false, context);
    await runRibbonNode(surfaceOffsetNode, true, context);

    expect(patches).toEqual([
      {
        layers: { vectors: { visible: true } },
        vector_glyphs: true,
      },
      {
        layers: { vectors: { density: 2048 } },
        vector_density: 2048,
      },
    ]);
    expect(context.visualization.getDefaultSettings("object")).toMatchObject({
      geometryScope: "surface",
      vectorBudget: 2048,
      vectorCenteringEnabled: false,
      vectorSurfaceOffsetEnabled: true,
    });
    expect(context.visualization.getDefaultSettings("part")).toMatchObject({
      geometryScope: "surface",
      vectorBudget: 2048,
      vectorCenteringEnabled: false,
      vectorSurfaceOffsetEnabled: true,
    });
    expect(context.visualization.getDefaultSettings("fdm-native-layer")).toMatchObject({
      geometryScope: "surface",
      vectorBudget: 2048,
      vectorCenteringEnabled: false,
      vectorSurfaceOffsetEnabled: true,
    });
    expect(context.visualization.getSnapshot().viewportPreferenceDefaults).toEqual({
      "fdm-native-layer": {
        vectorCenteringEnabled: false,
        vectorSurfaceOffsetEnabled: true,
      },
      object: {
        vectorCenteringEnabled: false,
        vectorSurfaceOffsetEnabled: true,
      },
      part: {
        vectorCenteringEnabled: false,
        vectorSurfaceOffsetEnabled: true,
      },
    });
  });

  it("patches canonical visualization state from global Mesh View controls", async () => {
    const { context, patches } = createVisualizationRibbonContext({
      layers: {
        points: { opacity: 1, visible: false },
        surface: { opacity: 1, visible: true },
        wireframe: { opacity: 1, visible: false },
      },
    });
    const content = buildRibbonTabContent("view", context);
    const meshAction = content?.groups
      .find((group) => group.id === "view-global-display")
      ?.actions.find((action) => action.id === "view-render-layers");
    const renderModeNode = meshAction?.menu?.find(
      (node) => node.type === "radio-group" && node.id === "layers:mesh-mode",
    );
    const opacityNode = meshAction?.menu?.find(
      (node) => node.type === "slider" && node.id === "layers:opacity",
    );

    expect(renderModeNode).toMatchObject({ value: "surface" });
    expect(opacityNode).toMatchObject({ value: 100 });
    if (renderModeNode?.type !== "radio-group" || opacityNode?.type !== "slider") {
      throw new Error("Expected mesh render-mode and opacity controls");
    }

    await runRibbonNode(renderModeNode, "points", context);
    await runRibbonNode(opacityNode, 45, context);

    expect(patches).toEqual([
      {
        layers: {
          points: { visible: true },
          surface: { visible: false },
          wireframe: { visible: false },
        },
      },
      {
        layers: {
          points: { opacity: 0.45 },
          surface: { opacity: 0.45 },
          wireframe: { opacity: 0.45 },
        },
      },
    ]);
  });

  it("patches canonical visualization clip state from the Clip ribbon controls", async () => {
    const { context, patches } = createVisualizationRibbonContext({
      clip: {
        axis: "z",
        enabled: false,
        flipped: false,
        position_percent: 50,
      },
    });
    const content = buildRibbonTabContent("view", context);
    const clipAction = content?.groups
      .find((group) => group.id === "view-selected-display")
      ?.actions.find((action) => action.id === "view-selected-clip");
    const enabledNode = clipAction?.menu?.find(
      (node) => node.type === "checkbox" && node.id === "selected-clip:enabled",
    );
    const axisNode = clipAction?.menu?.find(
      (node) => node.type === "radio-group" && node.id === "selected-clip:axis",
    );
    const positionNode = clipAction?.menu?.find(
      (node) => node.type === "slider" && node.id === "selected-clip:position",
    );
    const flippedNode = clipAction?.menu?.find(
      (node) => node.type === "checkbox" && node.id === "selected-clip:flipped",
    );

    expect(clipAction).toMatchObject({ active: false, disabled: false });
    expect(enabledNode).toMatchObject({ checked: false });
    expect(axisNode).toMatchObject({ value: "z" });
    expect(positionNode).toMatchObject({ value: 50 });
    if (
      enabledNode?.type !== "checkbox" ||
      axisNode?.type !== "radio-group" ||
      positionNode?.type !== "slider" ||
      flippedNode?.type !== "checkbox"
    ) {
      throw new Error("Expected active clip ribbon controls");
    }

    await runRibbonNode(enabledNode, true, context);
    await runRibbonNode(axisNode, "x", context);
    await runRibbonNode(positionNode, 62.5, context);
    await runRibbonNode(flippedNode, true, context);

    expect(patches).toEqual([
      { clip: { enabled: true } },
      { clip: { axis: "x", enabled: true } },
      { clip: { enabled: true, position_percent: 62.5 } },
      { clip: { enabled: true, flipped: true } },
    ]);
  });

  it("routes the View 2D group through the field-map command source", () => {
    const { context } = createVisualizationRibbonContext({});
    const content = buildRibbonTabContent("view", context);
    const sliceGroup = content?.groups.find((group) => group.id === "view-slice-2d");
    const actionIds = sliceGroup?.actions.map((action) => action.id);
    const menuNodeIds =
      sliceGroup?.actions.flatMap((action) =>
        (action.menu ?? []).map((node) => node.id),
      ) ?? [];

    expect(sliceGroup).toMatchObject({
      subtitle: "planar monitor",
      title: "2D View",
    });
    // The 2D view toolbar renders exactly these command ids (spec 12 §5.1).
    const toolbarCommandIds = [
      "field-map.tool.navigate",
      "field-map.tool.zoom-box",
      "field-map.tool.crop",
      "field-map.tool.inspect",
      "field-map.tool.profile",
      "field-map.tool.measure",
      "field-map.zoom-in",
      "field-map.zoom-out",
      "field-map.fit",
      "field-map.toggle-vectors",
      "field-map.toggle-points",
      "field-map.toggle-mesh",
      "field-map.toggle-streamlines",
      "field-map.toggle-contours",
      "field-map.toggle-multislice",
      "field-map.toggle-legend",
      "field-map.export-png",
      "field-map.export-data",
    ];
    expect(actionIds).toEqual([
      RIBBON_CROSS_SECTION_BEGIN_DRAFT_COMMAND,
      "field-map.open",
      ...toolbarCommandIds,
    ]);
    expect(menuNodeIds).not.toEqual(
      expect.arrayContaining([
        "slice:plane:axis",
        "slice:plane:position",
        "slice:quality:metric",
        "slice:quality:color-scale",
        "slice:quality:filter",
        "slice:quality:shrink",
      ]),
    );
    expect(content?.groups.map((group) => group.title)).not.toContain("2D Slice");
    expect(actionIds).not.toEqual(
      expect.arrayContaining([
        "view-slice-plane",
        "view-slice-layers",
        "view-slice-quality",
      ]),
    );
  });

  it("wires View orientation controls to command ids", () => {
    const commands = new CommandRegistry();
    commands.register({
      id: "viewport-3d.toggle-viewcube",
      title: "Toggle 3D Box",
      group: "viewport-3d",
      scope: "viewport",
      isActive: () => true,
      run: () => ({ status: "completed" }),
    });
    commands.register({
      id: "viewport-3d.hsl-reference-auto",
      title: "HSL Reference Auto",
      group: "viewport-3d",
      scope: "viewport",
      isActive: () => true,
      run: () => ({ status: "completed" }),
    });
    commands.register({
      id: "viewport-3d.hsl-reference-on",
      title: "HSL Reference On",
      group: "viewport-3d",
      scope: "viewport",
      isActive: () => false,
      run: () => ({ status: "completed" }),
    });
    commands.register({
      id: "viewport-3d.hsl-reference-off",
      title: "HSL Reference Off",
      group: "viewport-3d",
      scope: "viewport",
      isActive: () => false,
      run: () => ({ status: "completed" }),
    });
    commands.register({
      id: "viewport-3d.open-camera-dialog",
      title: "Open 3D Camera Controls",
      group: "viewport-3d",
      scope: "viewport",
      isActive: () => false,
      run: () => ({ status: "completed" }),
    });
    commands.register({
      id: "viewport-3d.rotation-camera",
      title: "Use Free Camera Rotation",
      group: "viewport-3d",
      scope: "viewport",
      isActive: () => true,
      run: () => ({ status: "completed" }),
    });
    commands.register({
      id: "viewport-3d.rotation-object",
      title: "Use Object Rotation",
      group: "viewport-3d",
      scope: "viewport",
      isActive: () => false,
      run: () => ({ status: "completed" }),
    });
    commands.register({
      id: "viewport-3d.inspect-toggle",
      title: "Inspect Field Value",
      group: "viewport-3d",
      scope: "viewport",
      isActive: () => true,
      run: () => ({ status: "completed" }),
    });
    commands.register({
      id: "viewport-3d.capture-frame",
      title: "Capture 3D Frame",
      group: "viewport-3d",
      scope: "viewport",
      isActive: () => false,
      run: () => ({ status: "completed" }),
    });
    commands.register({
      id: "viewport-3d.profile-interactive",
      title: "Use Standard quality profile",
      group: "viewport-3d",
      scope: "viewport",
      isActive: () => false,
      run: () => ({ status: "completed" }),
    });
    commands.register({
      id: "viewport-3d.profile-figure",
      title: "Use Figure quality profile",
      group: "viewport-3d",
      scope: "viewport",
      isActive: () => true,
      run: () => ({ status: "completed" }),
    });
    commands.register({
      id: "viewport-3d.profile-capture",
      title: "Capture 3D Profile",
      group: "viewport-3d",
      scope: "viewport",
      isActive: () => false,
      run: () => ({ status: "completed" }),
    });
    commands.register({
      id: "viewport-3d.profile-balanced",
      title: "Use Detailed quality profile",
      group: "viewport-3d",
      scope: "viewport",
      isActive: () => false,
      run: () => ({ status: "completed" }),
    });
    commands.register({
      id: "viewport-3d.profile-interactive-lite",
      title: "Use Fast quality profile",
      group: "viewport-3d",
      scope: "viewport",
      isActive: () => false,
      run: () => ({ status: "completed" }),
    });

    const content = buildRibbonTabContent("view", {
      commands,
      commandContext: { source: "test" },
      selection: {
        kind: null,
        label: null,
        moduleSource: null,
        nodeId: null,
        objectId: null,
        ref: null,
      },
      visualization: new ObjectVisualizationController(),
      visualizationSnapshot: new ObjectVisualizationController().getSnapshot(),
    });
    const homeContent = buildRibbonTabContent("home", {
      commands,
      commandContext: { source: "test" },
      selection: {
        kind: null,
        label: null,
        moduleSource: null,
        nodeId: null,
        objectId: null,
        ref: null,
      },
      visualization: new ObjectVisualizationController(),
      visualizationSnapshot: new ObjectVisualizationController().getSnapshot(),
    });
    const workspaceGroup = homeContent?.groups.find(
      (group) => group.id === "workspace",
    );
    const homeCameraAction = workspaceGroup?.actions.find(
      (action) => action.id === "home-camera-rotation",
    );
    const homeRotationNode = homeCameraAction?.menu?.find(
      (node) => node.type === "radio-group" && node.id === "home-camera:rotation-mode",
    );
    const orientationGroup = content?.groups.find(
      (group) => group.id === "view-orientation-tools",
    );
    const manipulateGroup = content?.groups.find(
      (group) => group.id === "view-manipulate",
    );
    const globalGroup = content?.groups.find(
      (group) => group.id === "view-global-display",
    );
    const qualityAction = globalGroup?.actions.find(
      (action) => action.id === "view-render-quality",
    );
    const qualityNode = qualityAction?.menu?.find(
      (node) => node.type === "radio-group" && node.id === "3d-quality:profile",
    );
    const captureNode = qualityAction?.menu?.find(
      (node) => node.type === "item" && node.id === "3d-quality:capture-frame",
    );
    const viewCubeAction = orientationGroup?.actions.find(
      (action) => action.id === "viewport-3d.toggle-viewcube",
    );
    const inspectAction = manipulateGroup?.actions.find(
      (action) => action.id === "viewport-3d.inspect-toggle",
    );
    const hslAction = orientationGroup?.actions.find(
      (action) => action.id === "view-hsl-reference",
    );
    const displayGroup = content?.groups.find(
      (group) => group.id === "view-display",
    );
    const cameraAction = displayGroup?.actions.find(
      (action) => action.id === "view-camera",
    );
    const topographyAction = displayGroup?.actions.find(
      (action) => action.id === "view-topography",
    );
    const cameraParametersNode = cameraAction?.menu?.find(
      (node) => node.type === "item" && node.id === "camera:parameters",
    );
    const topographyEnabledNode = topographyAction?.menu?.find(
      (node) => node.type === "checkbox" && node.id === "topography:enabled",
    );
    const topographyComponentNode = topographyAction?.menu?.find(
      (node) => node.type === "radio-group" && node.id === "topography:component",
    );
    const viewRotationNode = cameraAction?.menu?.find(
      (node) => node.type === "radio-group" && node.id === "view-camera:rotation-mode",
    );
    const hslNode = hslAction?.menu?.find(
      (node) => node.type === "radio-group" && node.id === "orientation:hsl-reference",
    );

    expect(viewCubeAction).toMatchObject({
      active: true,
      id: "viewport-3d.toggle-viewcube",
      label: "3D Box",
    });
    expect(inspectAction).toMatchObject({
      active: true,
      id: "viewport-3d.inspect-toggle",
      label: "Inspect",
    });
    expect(hslAction).toMatchObject({
      active: true,
      label: "HSL Sphere",
    });
    expect(hslNode).toMatchObject({
      value: "auto",
      items: [
        expect.objectContaining({
          commandId: "viewport-3d.hsl-reference-auto",
          value: "auto",
        }),
        expect.objectContaining({
          commandId: "viewport-3d.hsl-reference-on",
          value: "on",
        }),
        expect.objectContaining({
          commandId: "viewport-3d.hsl-reference-off",
          value: "off",
        }),
      ],
    });
    expect(hslNode).not.toHaveProperty("onValueChange");
    expect(qualityAction).toMatchObject({
      active: true,
      label: "Quality",
    });
    expect(qualityNode).toMatchObject({
      value: "figure",
      items: [
        expect.objectContaining({
          commandId: "viewport-3d.profile-interactive-lite",
          label: "Fast",
          value: "interactive-lite",
        }),
        expect.objectContaining({
          commandId: "viewport-3d.profile-interactive",
          label: "Standard",
          value: "interactive",
        }),
        expect.objectContaining({
          commandId: "viewport-3d.profile-balanced",
          label: "Detailed",
          value: "balanced",
        }),
        expect.objectContaining({
          commandId: "viewport-3d.profile-figure",
          label: "Figure",
          value: "figure",
        }),
        expect.objectContaining({
          commandId: "viewport-3d.profile-capture",
          value: "capture",
        }),
      ],
    });
    expect(captureNode).toMatchObject({
      commandId: "viewport-3d.capture-frame",
      label: "Capture current frame",
    });
    expect(cameraParametersNode).toMatchObject({
      commandId: "viewport-3d.open-camera-dialog",
      label: "Camera parameters",
    });
    expect(cameraAction).toMatchObject({
      label: "Camera settings",
    });
    expect(topographyAction).toMatchObject({
      disabled: true,
      label: "Topography",
      tooltip: "Voxel topography is unavailable for this session.",
    });
    expect(topographyEnabledNode).toMatchObject({
      commandId: "viewport-3d.fdm-topography-toggle",
      type: "checkbox",
    });
    expect(topographyComponentNode).toMatchObject({
      value: "z",
      items: expect.arrayContaining([
        expect.objectContaining({
          commandId: "viewport-3d.fdm-topography-component-magnitude",
          value: "magnitude",
        }),
      ]),
    });
    expect(viewRotationNode).toMatchObject({
      value: "camera",
      items: [
        expect.objectContaining({
          commandId: "viewport-3d.rotation-camera",
          value: "camera",
        }),
        expect.objectContaining({
          commandId: "viewport-3d.rotation-object",
          value: "object",
        }),
      ],
    });
    expect(homeCameraAction).toMatchObject({
      active: true,
      label: "Rotation mode",
    });
    expect(homeRotationNode).toMatchObject({
      value: "camera",
      items: [
        expect.objectContaining({
          commandId: "viewport-3d.rotation-camera",
          value: "camera",
        }),
        expect.objectContaining({
          commandId: "viewport-3d.rotation-object",
          value: "object",
        }),
      ],
    });
  });

  it("mirrors command registry disabled state into ribbon actions", () => {
    const commands = new CommandRegistry();
    commands.register({
      id: "mesh.build-selected",
      title: "Build Selected Mesh",
      group: "mesh",
      scope: "selection",
      disabledReason: () => "Select a scene object to build its mesh.",
      isEnabled: () => false,
      run: () => ({ status: "completed" }),
    });

    const content = buildRibbonTabContent("geometry", {
      commands,
      commandContext: { source: "test" },
      selection: {
        kind: null,
        label: null,
        moduleSource: null,
        nodeId: null,
        objectId: null,
        ref: null,
      },
      sessionStatus: femRibbonSessionStatus(),
      visualization: new ObjectVisualizationController(),
      visualizationSnapshot: new ObjectVisualizationController().getSnapshot(),
    });

    const buildAction = content?.groups
      .find((group) => group.id === "builder-lifecycle")
      ?.actions.find((action) => action.id === "mesh.build-selected");

    expect(buildAction).toMatchObject({
      disabled: true,
      tooltip: "Select a scene object to build its mesh.",
    });
  });

  it("removes placeholder Mesh policy controls while wiring 3D view navigation", () => {
    const commands = createControlRoomCommandRegistry();
    const visualization = new ObjectVisualizationController();
    const content = buildRibbonTabContent("mesh", {
      commands,
      commandContext: { source: "test" },
      selection: {
        kind: null,
        label: null,
        moduleSource: null,
        nodeId: null,
        objectId: null,
        ref: null,
      },
      sessionStatus: femRibbonSessionStatus(),
      visualization,
      visualizationSnapshot: visualization.getSnapshot(),
    });
    const transitionAction = content?.groups
      .find((group) => group.id === "size")
      ?.actions.find((action) => action.id === "transitions");
    const mesherAction = content?.groups
      .find((group) => group.id === "method")
      ?.actions.find((action) => action.id === "mesher");
    const mesh3dAction = content?.groups
      .find((group) => group.id === "mesh-view")
      ?.actions.find((action) => action.id === "mesh-3d");

    // Policy controls whose menus are all placeholders are removed, not shown disabled.
    expect(transitionAction).toBeUndefined();
    expect(mesherAction).toBeUndefined();
    expect(mesh3dAction).toMatchObject({
      commandId: "viewport-3d.open",
      disabled: false,
      label: "3D View",
    });
  });

  it("exposes Build Grid for a resolved FDM lane despite a retained FEM domain", () => {
    const visualization = new ObjectVisualizationController();
    const sessionStatus = {
      capabilities: { active_lane: ribbonActiveLane("fdm") },
      domain: { discretization: "fem" },
      resources: { field_revision: 1, fields_revision: 1 },
    } as const;
    const context = {
      commandContext: { source: "test" as const },
      selection: {
        kind: null,
        label: null,
        moduleSource: null,
        nodeId: null,
        objectId: null,
        ref: null,
      },
      sessionStatus,
      visualization,
      visualizationSnapshot: visualization.getSnapshot(),
    };

    const geometry = buildRibbonTabContent("geometry", context);
    const geometryBuildAction = geometry?.groups
      .find((group) => group.id === "builder-lifecycle")
      ?.actions.find((action) => action.id === "mesh.build-selected");
    expect(geometryBuildAction).toBeUndefined();

    const mesh = buildRibbonTabContent("mesh", {
      ...context,
      meshBuildCurrent: {
        active_build: { phase: "running" },
        mesh_pipeline_status: "running",
      } as never,
      meshBuildLatest: {
        last_success: { revision: 7 },
      } as never,
      meshSemantics: {
        solver_mesh: { mesh_name: "fem-mesh" },
        object_configs: [{ object_id: "obj-1" }],
      } as never,
      meshSummary: {
        mesh_summary: { node_count: 9, element_count: 8 },
      } as never,
    });
    expect(mesh?.groups.map((group) => group.id)).toEqual(["build", "mesh-view"]);
    expect(
      mesh?.groups
        .find((group) => group.id === "build")
        ?.actions.find((action) => action.id === "grid.build-fdm"),
    ).toMatchObject({ label: "Build Grid" });
    expect(mesh?.groups.find((group) => group.id === "method")).toBeUndefined();
    expect(mesh?.groups.find((group) => group.id === "size")).toBeUndefined();
    const inspectorAction = mesh?.groups
      .find((group) => group.id === "mesh-view")
      ?.actions.find((action) => action.id === "mesh.open-overview");
    expect(inspectorAction?.menu).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ label: "Open mesh overview" }),
      ]),
    );
    expect(inspectorAction?.menu).not.toEqual(
      expect.arrayContaining([
        expect.objectContaining({ label: "Shared-domain mesh" }),
        expect.objectContaining({ label: "Quality gates" }),
      ]),
    );
    const fdmCommandIds = mesh?.groups.flatMap((group) =>
      group.actions.flatMap((action) => [
        action.commandId,
        ...(action.menu ?? []).flatMap((node) =>
          node.type === "item" || node.type === "checkbox" || node.type === "radio-group"
            ? [node.commandId]
            : [],
        ),
      ]),
    );
    expect(fdmCommandIds).not.toContain("mesh.build-selected");
    expect(fdmCommandIds).not.toContain("mesh.build-shared-domain");
    expect(fdmCommandIds).not.toContain("mesh.open-builds");
    expect(mesh).not.toEqual(
      expect.objectContaining({
        groups: expect.arrayContaining([
          expect.objectContaining({
            actions: expect.arrayContaining([
              expect.objectContaining({ label: "Object policies" }),
              expect.objectContaining({ label: "Solver mesh" }),
            ]),
          }),
        ]),
      }),
    );
  });

  it("does not flash FEM mesh actions while the session lane is unresolved", () => {
    const visualization = new ObjectVisualizationController();
    const context = {
      commandContext: { source: "test" as const },
      selection: {
        kind: null,
        label: null,
        moduleSource: null,
        nodeId: null,
        objectId: null,
        ref: null,
      },
      sessionStatus: null,
      visualization,
      visualizationSnapshot: visualization.getSnapshot(),
    };

    const geometry = buildRibbonTabContent("geometry", context);
    expect(
      geometry?.groups
        .find((group) => group.id === "builder-lifecycle")
        ?.actions.find((action) => action.id === "mesh.build-selected"),
    ).toBeUndefined();
    const mesh = buildRibbonTabContent("mesh", context);
    expect(mesh?.groups.map((group) => group.id)).toEqual(["mesh-view"]);
    expect(
      mesh?.groups.flatMap((group) =>
        group.actions.flatMap((action) =>
          action.menu?.flatMap((node) =>
            node.type === "item" ? [node.commandId] : [],
          ) ?? [],
        ),
      ),
    ).toEqual(["mesh.open-overview"]);
  });

  it.each(["fem", "fdm"] as const)("offers geometry-only CAD selection only for authored %s while the planner is unresolved", (discretization) => {
    const activeLane = ribbonActiveLane(discretization);
    const visualization = new ObjectVisualizationController();
    const context = {
      commands: createControlRoomCommandRegistry(),
      selection: selectedMeshObject(),
      sessionStatus: {
        capabilities: { active_lane: { ...activeLane, resolved: null } },
        domain: { discretization: "fem" as const },
        resources: { field_revision: 0, fields_revision: 0, scene_revision: 1 },
      },
      visualization,
      visualizationSnapshot: visualization.getSnapshot(),
    };
    const geometry = buildRibbonTabContent("geometry", context);
    expect(geometry?.groups.find((group) => group.id === "builder-lifecycle")?.actions
      .some((action) => action.id === "mesh.build-selected")).not.toBe(true);
    const mesh = buildRibbonTabContent("mesh", context);
    expect(mesh?.groups.some((group) => group.id === "build")).toBe(false);
    const cadActions = mesh?.groups.find((group) => group.id === "size")?.actions;
    if (discretization === "fem") {
      expect(cadActions).toEqual([
        expect.objectContaining({ id: "mesh.edge", label: "Edge", disabled: false }),
      ]);
    } else {
      expect(cadActions).toBeUndefined();
    }
  });

  it("exposes FEM meshing before the initial FDM domain is replaced", () => {
    const visualization = new ObjectVisualizationController();
    const context = {
      commandContext: { source: "test" as const },
      selection: {
        kind: null,
        label: null,
        moduleSource: null,
        nodeId: null,
        objectId: null,
        ref: null,
      },
      sessionStatus: {
        capabilities: { active_lane: ribbonActiveLane("fem") },
        domain: { discretization: "fdm" },
        resources: { field_revision: 1, fields_revision: 1 },
      } as const,
      visualization,
      visualizationSnapshot: visualization.getSnapshot(),
    };

    const geometry = buildRibbonTabContent("geometry", context);
    const geometryBuildAction = geometry?.groups
      .find((group) => group.id === "builder-lifecycle")
      ?.actions.find((action) => action.id === "mesh.build-selected");
    expect(geometryBuildAction?.label).toBe("Mesh Domain");

    const mesh = buildRibbonTabContent("mesh", context);
    const buildGroup = mesh?.groups.find((group) => group.id === "build");
    expect(
      buildGroup?.actions.find((action) => action.id === "grid.build-fdm"),
    ).toBeUndefined();
    expect(
      buildGroup?.actions.find(
        (action) => action.id === "mesh.build-shared-domain",
      ),
    ).toMatchObject({ label: "Build All" });
    expect(mesh?.groups.find(group => group.id === "size")?.actions
      .find(action => action.id === "mesh.edge")).toMatchObject({ label: "Edge" });
    const methodGroup = mesh?.groups.find((group) => group.id === "method");
    expect(
      methodGroup?.actions.find((action) => action.id === "mesh.open-quality"),
    ).toBeDefined();
    const inspectorAction = mesh?.groups
      .find((group) => group.id === "mesh-view")
      ?.actions.find((action) => action.id === "mesh.open-overview");
    expect(inspectorAction?.menu).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ label: "Shared-domain mesh" }),
        expect.objectContaining({ label: "Quality gates" }),
      ]),
    );
  });

  it("shows the server capability reason on mesh build actions", () => {
    const commands = createControlRoomCommandRegistry();
    const visualization = new ObjectVisualizationController();
    const content = buildRibbonTabContent("mesh", {
      commands,
      commandContext: { source: "test" },
      meshCapabilities: {
        revision: 3,
        mesh_capabilities: {
          fem: {
            status: "unsupported",
            reason: "FEM mesh authoring is unavailable for this session.",
          },
        },
      },
      resources: { invalidate: vi.fn() },
      selection: {
        kind: null,
        label: null,
        moduleSource: null,
        nodeId: null,
        objectId: null,
        ref: null,
      },
      sessionStatus: femRibbonSessionStatus(),
      visualization,
      visualizationSnapshot: visualization.getSnapshot(),
    });

    const buildAction = content?.groups
      .find((group) => group.id === "build")
      ?.actions.find((action) => action.id === "mesh.build-selected");

    expect(buildAction).toMatchObject({
      disabled: true,
      tooltip: "FEM mesh authoring is unavailable for this session.",
    });
  });

  it("shows last-good mesh identity and source provenance in the mesh status menu", () => {
    const visualization = new ObjectVisualizationController();
    const content = buildRibbonTabContent("mesh", {
      meshBuildLatest: {
        revision: 12,
        source_scene_revision: 9,
        geometry_realization_revision: 11,
        last_success: {
          mesh_id: "mesh-12",
          generation_id: "generation-12",
        },
      } as never,
      meshSummary: { mesh_summary: { node_count: 4, element_count: 2 } } as never,
      sessionStatus: femRibbonSessionStatus(),
      selection: {
        kind: null,
        label: null,
        moduleSource: null,
        nodeId: null,
        objectId: null,
        ref: null,
      },
      visualization,
      visualizationSnapshot: visualization.getSnapshot(),
    });

    const menu = content?.groups
      .find((group) => group.id === "build")
      ?.actions.find((action) => action.id === "mesh.build-selected")?.menu;
    expect(menu).toEqual(expect.arrayContaining([
      expect.objectContaining({
        id: "mesh-build-status:last-good",
        label: "Last good artifact",
        value: "mesh-12",
        tone: "success",
      }),
      expect.objectContaining({
        id: "mesh-build-status:source-scene",
        value: "9",
      }),
      expect.objectContaining({
        id: "mesh-build-status:geometry-realization",
        value: "11",
      }),
    ]));
  });

  it("prefers explicit supported mesh capability data over an unsupported top-level fallback", () => {
    const commands = createControlRoomCommandRegistry();
    const visualization = new ObjectVisualizationController();
    const content = buildRibbonTabContent("mesh", {
      commands,
      commandContext: {
        resourceData: {
          [MESHING_CAPABILITIES_PATH]: {
            revision: 4,
            mesh_capabilities: { fem: { status: "supported" } },
          },
        },
        source: "test",
      },
      meshCapabilities: {
        revision: 3,
        mesh_capabilities: {
          fem: {
            status: "unsupported",
            reason: "Top-level fallback must not override explicit support.",
          },
        },
      },
      resources: { invalidate: vi.fn() },
      selection: selectedMeshObject(),
      sessionStatus: femRibbonSessionStatus(),
      visualization,
      visualizationSnapshot: visualization.getSnapshot(),
    });

    const buildAction = content?.groups
      .find((group) => group.id === "build")
      ?.actions.find((action) => action.id === "mesh.build-selected");

    expect(buildAction).toMatchObject({ disabled: false });
    expect(buildAction?.tooltip).not.toBe(
      "Top-level fallback must not override explicit support.",
    );
  });

  it("prefers explicit unsupported mesh capability data over a supported top-level fallback", () => {
    const commands = createControlRoomCommandRegistry();
    const visualization = new ObjectVisualizationController();
    const content = buildRibbonTabContent("mesh", {
      commands,
      commandContext: {
        resourceData: {
          [MESHING_CAPABILITIES_PATH]: {
            revision: 4,
            mesh_capabilities: {
              fem: {
                status: "unsupported",
                reason: "Explicit session capability blocks FEM meshing.",
              },
            },
          },
        },
        source: "test",
      },
      meshCapabilities: {
        revision: 3,
        mesh_capabilities: { fem: { status: "supported" } },
      },
      resources: { invalidate: vi.fn() },
      selection: selectedMeshObject(),
      sessionStatus: femRibbonSessionStatus(),
      visualization,
      visualizationSnapshot: visualization.getSnapshot(),
    });

    const buildAction = content?.groups
      .find((group) => group.id === "build")
      ?.actions.find((action) => action.id === "mesh.build-selected");

    expect(buildAction).toMatchObject({
      disabled: true,
      tooltip: "Explicit session capability blocks FEM meshing.",
    });
  });

  it("exposes Study script sync via declarative command ids", () => {
    const content = buildRibbonTabContent("study", {
      commands: createControlRoomCommandRegistry(),
      commandContext: { source: "test" },
      selection: {
        kind: null,
        label: null,
        moduleSource: null,
        nodeId: null,
        objectId: null,
        ref: null,
      },
      visualization: new ObjectVisualizationController(),
      visualizationSnapshot: new ObjectVisualizationController().getSnapshot(),
    });
    const syncAction = content?.groups
      .find((group) => group.id === "builder-sync")
      ?.actions.find((action) => action.id === "study-sync");
    const syncMenuItems =
      syncAction?.menu?.filter((node) => node.type === "item") ?? [];

    expect(syncAction).toMatchObject({
      id: "study-sync",
      label: "Sync Script",
      commandId: "workspace.script-view",
      splitButton: true,
    });
    expect(syncAction?.preview).toBeUndefined();
    expect(syncMenuItems.map((node) => node.commandId)).toEqual([
      "workspace.script-view",
      "script-editor.toggle-diff",
      "script-editor.apply",
      "script-editor.save",
      "workspace.export-python",
    ]);
  });

  it("exposes Automation script sync via declarative command ids", () => {
    const content = buildRibbonTabContent("automation", {
      commands: createControlRoomCommandRegistry(),
      commandContext: { source: "test" },
      selection: {
        kind: null,
        label: null,
        moduleSource: null,
        nodeId: null,
        objectId: null,
        ref: null,
      },
      visualization: new ObjectVisualizationController(),
      visualizationSnapshot: new ObjectVisualizationController().getSnapshot(),
    });
    const syncAction = content?.groups
      .find((group) => group.id === "automation-sync")
      ?.actions.find((action) => action.id === "automation-sync-script");
    const syncMenuItems =
      syncAction?.menu?.filter((node) => node.type === "item") ?? [];

    expect(syncAction).toMatchObject({
      id: "automation-sync-script",
      label: "Sync Script",
      commandId: "workspace.script-view",
      splitButton: true,
    });
    expect(syncAction?.preview).toBeUndefined();
    expect(syncMenuItems.map((node) => node.commandId)).toEqual([
      "workspace.script-view",
      "script-editor.toggle-diff",
      "script-editor.apply",
      "script-editor.save",
      "workspace.export-python",
    ]);
  });

  it("keeps unsupported Study composite workflows disabled", () => {
    const unsupportedIds = new Set([
      "study-sweep-relax",
      "study-sweep-snap",
      "study-relax-run",
      "study-param-sweep",
      "study-current-sweep",
    ]);
    const compositeActions =
      ALL_TAB_CONTENT.study.groups.find((group) => group.id === "study-composite")
        ?.actions ?? [];

    for (const action of compositeActions) {
      if (unsupportedIds.has(action.id)) {
        expect(action.disabled, action.id).toBe(true);
      }
    }
  });

  it("wires Study navigation buttons to local selection commands", () => {
    const content = buildRibbonTabContent("study", {
      commands: createControlRoomCommandRegistry(),
      commandContext: { source: "test" },
      selection: {
        kind: null,
        label: null,
        moduleSource: null,
        nodeId: null,
        objectId: null,
        ref: null,
      },
      visualization: new ObjectVisualizationController(),
      visualizationSnapshot: new ObjectVisualizationController().getSnapshot(),
    });
    const navigationGroup = content?.groups.find((group) => group.id === "navigate");

    expect(
      navigationGroup?.actions.find((action) => action.id === "study-overview"),
    ).toMatchObject({
      commandId: "study.open-overview",
      disabled: false,
    });
    expect(
      navigationGroup?.actions.find((action) => action.id === "study-stages"),
    ).toMatchObject({
      commandId: "study.open-stages",
      disabled: false,
    });
  });

  it("wires Results export buttons to concrete export commands", () => {
    const layout = new LayoutController(new EventBus<KernelEventMap>());
    const content = buildRibbonTabContent("results", {
      commands: createControlRoomCommandRegistry(),
      commandContext: {
        api: {
          commands: { submit: vi.fn() },
          persistence: { exports: { create: vi.fn() } },
        } as never,
        layout,
        resourceData: {
          [MODEL_GEOMETRY_VALIDATION_PATH]: { diagnostics: [] },
          [SIMULATION_COMMANDS_PATH]: { commands: [] },
          [SIMULATION_SOLVER_STATUS_PATH]: { runtime_state: "idle" },
          [SIMULATION_STAGES_EXECUTION_PATH]: {
            active_stage_index: 0,
            revision: 1,
            runtime_state: "idle",
            stages: [{ stage_id: "stage-000" }],
          },
        },
        source: "test",
      },
      selection: {
        kind: null,
        label: null,
        moduleSource: null,
        nodeId: null,
        objectId: null,
        ref: null,
      },
      visualization: new ObjectVisualizationController(),
      visualizationSnapshot: new ObjectVisualizationController().getSnapshot(),
      visualizationState: null,
    });
    const exportGroup = content?.groups.find(
      (group) => group.id === "results-export",
    );

    expect(
      exportGroup?.actions.find((action) => action.id === "results-export-figure"),
    ).toMatchObject({
      commandId: "ribbon.results.export-figure",
      label: "Publication Figure",
      disabled: false,
    });
    expect(
      exportGroup?.actions.find((action) => action.id === "results-copy-python"),
    ).toMatchObject({
      commandId: "ribbon.results.copy-python",
      label: "Copy Python",
      disabled: false,
    });
    expect(
      exportGroup?.actions.find((action) => action.id === "results-export-data"),
    ).toMatchObject({
      commandId: "ribbon.results.export-data",
      label: "Export Data",
      disabled: false,
    });
  });

  it("keeps Study Export State separate from the Results Export Data action", () => {
    const studyControl = ALL_TAB_CONTENT.study.groups.find(
      (group) => group.id === "control",
    );
    const studyExport = studyControl?.actions.find(
      (action) => action.id === "study.export-state",
    );
    const resultsExport = ALL_TAB_CONTENT.results.groups
      .find((group) => group.id === "results-export")
      ?.actions.find((action) => action.id === "results-export-data");

    expect(studyExport).toMatchObject({
      commandId: "study.export-state",
      label: "Export State",
    });
    expect(resultsExport).toMatchObject({
      commandId: "ribbon.results.export-data",
      label: "Export Data",
    });
  });

  it("wires Results Analyze group to active Analyze Studio workflows without preview placeholders", () => {
    const analyzeGroup = ALL_TAB_CONTENT.results.groups.find(
      (group) => group.id === "results-analyze",
    );
    expect(analyzeGroup?.actions.map((action) => action.id)).toEqual([
      "results-open-analyze",
      "results-add-analysis",
      "results-open-folder-batch",
    ]);
    for (const action of analyzeGroup?.actions ?? []) {
      expect(action.preview, action.id).not.toBe(true);
      expect(action.disabled, action.id).not.toBe(true);
      expect(action.commandId, action.id).toBeTruthy();
    }
  });

  it("wires Results Compare and Layout groups to Analyze Studio workspace modes", () => {
    const compareGroup = ALL_TAB_CONTENT.results.groups.find(
      (group) => group.id === "results-compare",
    );
    const layoutGroup = ALL_TAB_CONTENT.results.groups.find(
      (group) => group.id === "results-layout",
    );

    expect(compareGroup?.actions.map((action) => action.id)).toEqual([
      "results-compare-runs",
      "results-compare-modes-ab",
    ]);
    expect(layoutGroup?.actions.map((action) => action.id)).toEqual([
      "results-layout-charts",
      "results-layout-2d",
      "results-layout-3d",
      "results-layout-split-2d",
      "results-layout-split-3d",
    ]);
    for (const action of [
      ...(compareGroup?.actions ?? []),
      ...(layoutGroup?.actions ?? []),
    ]) {
      expect(action.preview, action.id).not.toBe(true);
      expect(action.disabled, action.id).not.toBe(true);
      expect(action.commandId, action.id).toBeTruthy();
    }
  });

  it("keeps Live 3D quantity controls under View instead of duplicating them in Results", () => {
    expect(
      ALL_TAB_CONTENT.results.groups.some((group) => group.id === "quantity"),
    ).toBe(false);
    expect(
      ALL_TAB_CONTENT.results.groups.every((group) =>
        group.actions.every((action) => !action.preview),
      ),
    ).toBe(true);
    expect(
      ALL_TAB_CONTENT.view.groups
        .flatMap((group) => group.actions)
        .some((action) => action.id === "view-quantity"),
    ).toBe(true);
  });

  it("keeps unsupported Materials edit workflows disabled while enabling Magnetic Texture Inspector, presets, and transform tools", () => {
    const unsupportedIds = new Set([
      "mat-params",
      "mat-dmi",
      "mat-ku",
    ]);
    const matchedIds = new Set<string>();

    for (const group of ALL_TAB_CONTENT.materials.groups) {
      for (const action of group.actions) {
        if (unsupportedIds.has(action.id)) {
          matchedIds.add(action.id);
          expect(action.disabled, action.id).toBe(true);
        }
      }
    }
    expect(matchedIds).toEqual(unsupportedIds);

    const magGroup = ALL_TAB_CONTENT.materials.groups.find(
      (group) => group.id === "materials-magnetization",
    );
    const inspectorAction = magGroup?.actions.find(
      (action) => action.id === "mat-texture-inspector",
    );
    expect(inspectorAction).toMatchObject({
      commandId: "ribbon.inspector.open-magnetic-texture",
      id: "mat-texture-inspector",
      label: "Inspector",
    });
    expect(inspectorAction?.disabled).not.toBe(true);
    expect(inspectorAction?.preview).not.toBe(true);
    const transformGroup = ALL_TAB_CONTENT.materials.groups.find(
      (group) => group.id === "materials-transform",
    );
    expect(magGroup?.actions.map((a) => a.id)).toContain(
      "magnetization-texture.assign-bloch-skyrmion",
    );
    expect(magGroup?.actions.map((a) => a.id)).toContain(
      "magnetization-texture.assign-neel-skyrmion",
    );
    expect(magGroup?.actions.map((a) => a.id)).toContain("mat-texture-more");
    for (const action of [...(magGroup?.actions ?? []), ...(transformGroup?.actions ?? [])]) {
      expect(action.iconColor, action.id).toBe("var(--fm-hue-material)");
    }
    expect(transformGroup?.actions.map((a) => a.id)).toEqual([
      "mat-transform-scope",
      "mat-transform-tool",
      "magnetization-texture.fit-characteristic-size",
      "magnetization-texture.reset-transform",
    ]);
  });

  it("exposes study compute commands through the Study control group", () => {
    const commands = new CommandRegistry();
    for (const command of STUDY_RUNTIME_COMMANDS) {
      commands.register(command);
    }

    const content = buildRibbonTabContent("study", {
      commands,
      commandContext: {
        api: { commands: { submit: vi.fn() } } as never,
        resourceData: {
          [MODEL_GEOMETRY_VALIDATION_PATH]: { diagnostics: [] },
          [MODEL_READINESS_PATH]: READY_MODEL_READINESS,
          [SIMULATION_PREPARATION_PATH]: { preparation_id: "prep-1", status: "ready" },
          [SESSION_STATUS_RESOURCE_KEY]: {
            capabilities: {
              binary_fields: true,
              explicit_topology: false,
            },
            domain: {
              discretization: "fdm",
            },
            resources: {
              mesh_revision: 0,
              scene_revision: 1,
            },
          },
          [SIMULATION_COMMANDS_PATH]: { commands: [] },
          [SIMULATION_SOLVER_STATUS_PATH]: { runtime_state: "idle" },
          [SIMULATION_STAGES_EXECUTION_PATH]: {
            active_stage_index: null,
            revision: 1,
            runtime_state: "idle",
            stages: [],
          },
        },
        source: "test" as const,
      },
      selection: {
        kind: null,
        label: null,
        moduleSource: null,
        nodeId: null,
        objectId: null,
        ref: null,
      },
      visualization: new ObjectVisualizationController(),
      visualizationSnapshot: new ObjectVisualizationController().getSnapshot(),
    });

    const computeFieldsAction = content?.groups
      .find((group) => group.id === "control")
      ?.actions.find((action) => action.id === "study.compute-fields");
    const computeEnergiesAction = content?.groups
      .find((group) => group.id === "control")
      ?.actions.find((action) => action.id === "study.compute-energies");
    const computeAction = content?.groups
      .find((group) => group.id === "control")
      ?.actions.find((action) => action.id === "study.run");
    const prepareAction = content?.groups
      .find((group) => group.id === "control")
      ?.actions.find((action) => action.id === "study.prepare-live");

    expect(computeFieldsAction).toMatchObject({
      disabled: false,
      label: "Compute Fields",
    });
    expect(computeEnergiesAction).toMatchObject({
      disabled: false,
      label: "Compute Energies",
    });
    expect(prepareAction).toMatchObject({
      disabled: false,
      label: "Prepare",
    });
    expect(computeAction).toMatchObject({
      disabled: false,
      label: "Compute",
    });
    expect(computeAction?.splitButton).toBeUndefined();
    expect(computeAction?.menu).toBeUndefined();
  });

  it("keeps Study transport commands in the Study control group", () => {
    const commands = new CommandRegistry();
    for (const command of STUDY_RUNTIME_COMMANDS) {
      commands.register(command);
    }

    const content = buildRibbonTabContent("study", {
      commands,
      commandContext: {
        api: { commands: { submit: vi.fn() } } as never,
        resourceData: {
          [MODEL_GEOMETRY_VALIDATION_PATH]: { diagnostics: [] },
          [MODEL_READINESS_PATH]: READY_MODEL_READINESS,
          [SESSION_STATUS_RESOURCE_KEY]: {
            capabilities: {
              binary_fields: true,
              explicit_topology: false,
            },
            domain: {
              discretization: "fdm",
            },
            resources: {
              mesh_revision: 0,
              scene_revision: 1,
            },
          },
          [SIMULATION_COMMANDS_PATH]: { commands: [] },
          [SIMULATION_SOLVER_STATUS_PATH]: { runtime_state: "idle" },
          [SIMULATION_STAGES_EXECUTION_PATH]: {
            active_stage_index: null,
            revision: 1,
            runtime_state: "idle",
            stages: [],
          },
        },
        source: "test" as const,
      },
      selection: {
        kind: null,
        label: null,
        moduleSource: null,
        nodeId: null,
        objectId: null,
        ref: null,
      },
      visualization: new ObjectVisualizationController(),
      visualizationSnapshot: new ObjectVisualizationController().getSnapshot(),
    });

    const controlGroup = content?.groups.find((group) => group.id === "control");
    const computeAction = controlGroup?.actions.find(
      (action) => action.id === "study.run",
    );
    const resumeAction = controlGroup?.actions.find(
      (action) => action.id === "study.resume",
    );
    const discardAction = controlGroup?.actions.find(
      (action) => action.id === "study.discard-paused-state",
    );

    expect(controlGroup?.actions.some((action) => action.id === "run")).toBe(
      false,
    );
    expect(computeAction).toMatchObject({
      disabled: false,
      label: "Compute",
    });
    expect(computeAction?.shortcut).toBeUndefined();
    expect(computeAction?.tooltip).not.toContain("F5");
    expect(computeAction?.splitButton).toBeUndefined();
    expect(computeAction?.menu).toBeUndefined();
    expect(resumeAction).toMatchObject({
      disabled: true,
      label: "Resume",
    });
    expect(discardAction).toMatchObject({
      disabled: true,
      label: "Discard",
    });
  });

  it("enables paused-state discard from the Study control group", () => {
    const commands = new CommandRegistry();
    for (const command of STUDY_RUNTIME_COMMANDS) {
      commands.register(command);
    }

    const content = buildRibbonTabContent("study", {
      commands,
      commandContext: {
        api: { commands: { submit: vi.fn() } } as never,
        resourceData: {
          [MODEL_GEOMETRY_VALIDATION_PATH]: { diagnostics: [] },
          [SESSION_STATUS_RESOURCE_KEY]: {
            capabilities: {
              binary_fields: true,
              explicit_topology: false,
            },
            domain: {
              discretization: "fdm",
            },
            resources: {
              mesh_revision: 0,
              scene_revision: 1,
            },
          },
          [SIMULATION_COMMANDS_PATH]: { commands: [] },
          [SIMULATION_SOLVER_STATUS_PATH]: { runtime_state: "paused" },
          [SIMULATION_STAGES_EXECUTION_PATH]: {
            active_stage_index: 0,
            revision: 2,
            runtime_state: "paused",
            stages: [{ status: "paused" }],
          },
        },
        source: "test" as const,
      },
      selection: {
        kind: null,
        label: null,
        moduleSource: null,
        nodeId: null,
        objectId: null,
        ref: null,
      },
      visualization: new ObjectVisualizationController(),
      visualizationSnapshot: new ObjectVisualizationController().getSnapshot(),
    });

    const discardAction = content?.groups
      .find((group) => group.id === "control")
      ?.actions.find((action) => action.id === "study.discard-paused-state");

    expect(discardAction).toMatchObject({
      disabled: false,
      label: "Discard",
    });
  });

  it("shows FEM mesh readiness reason on the Study Compute action without a duplicate Home group", () => {
    const commands = new CommandRegistry();
    for (const command of STUDY_RUNTIME_COMMANDS) {
      commands.register(command);
    }
    const commandContext = {
      api: { commands: { submit: vi.fn() } } as never,
      resourceData: {
        [MODEL_GEOMETRY_VALIDATION_PATH]: { diagnostics: [] },
        [MODEL_READINESS_PATH]: {
          ...READY_MODEL_READINESS,
          blockers: [
            "Build a current shared-domain mesh before running. Open Mesh Jobs or Build Shared-Domain Mesh.",
          ],
          ready_to_run: false,
        },
        [SESSION_STATUS_RESOURCE_KEY]: {
          capabilities: {
            binary_fields: true,
            explicit_topology: false,
          },
          domain: {
            discretization: "fem",
          },
          resources: {
            mesh_revision: 0,
            scene_revision: 1,
          },
        },
        [SIMULATION_COMMANDS_PATH]: { commands: [] },
        [SIMULATION_SOLVER_STATUS_PATH]: { runtime_state: "idle" },
        [SIMULATION_STAGES_EXECUTION_PATH]: {
          active_stage_index: null,
          revision: 1,
          runtime_state: "idle",
          stages: [],
        },
      },
      source: "test" as const,
    };
    const context = {
      commands,
      commandContext,
      selection: {
        kind: null,
        label: null,
        moduleSource: null,
        nodeId: null,
        objectId: null,
        ref: null,
      },
      visualization: new ObjectVisualizationController(),
      visualizationSnapshot: new ObjectVisualizationController().getSnapshot(),
    };

    const homeContent = buildRibbonTabContent("home", context);
    const studyContent = buildRibbonTabContent("study", context);
    const studyComputeAction = studyContent?.groups
      .find((group) => group.id === "control")
      ?.actions.find((action) => action.id === "study.run");

    expect(homeContent?.groups.some((group) => group.id === "compute")).toBe(false);
    expect(studyComputeAction).toMatchObject({
      disabled: true,
      tooltip:
        "Build a current shared-domain mesh before running. Open Mesh Jobs or Build Shared-Domain Mesh.",
    });
  });

  it("marks active study runtime commands in the Study control group", () => {
    const commands = new CommandRegistry();
    for (const command of STUDY_RUNTIME_COMMANDS) {
      commands.register(command);
    }

    const content = buildRibbonTabContent("study", {
      commands,
      commandContext: {
        api: { commands: { submit: vi.fn() } } as never,
        resourceData: {
          [MODEL_GEOMETRY_VALIDATION_PATH]: { diagnostics: [] },
          [SESSION_STATUS_RESOURCE_KEY]: {
            capabilities: {
              binary_fields: true,
              explicit_topology: false,
            },
            domain: {
              discretization: "fdm",
            },
            resources: {
              mesh_revision: 0,
              scene_revision: 1,
            },
          },
          [SIMULATION_COMMANDS_PATH]: {
            commands: [
              {
                command_id: "cmd-run",
                kind: "solve",
                status: "running",
              },
            ],
          },
          [SIMULATION_SOLVER_STATUS_PATH]: { runtime_state: "idle" },
          [SIMULATION_STAGES_EXECUTION_PATH]: {
            active_stage_index: null,
            revision: 1,
            runtime_state: "idle",
            stages: [],
          },
        },
        source: "test" as const,
      },
      selection: {
        kind: null,
        label: null,
        moduleSource: null,
        nodeId: null,
        objectId: null,
        ref: null,
      },
      visualization: new ObjectVisualizationController(),
      visualizationSnapshot: new ObjectVisualizationController().getSnapshot(),
    });

    const computeAction = content?.groups
      .find((group) => group.id === "control")
      ?.actions.find((action) => action.id === "study.run");

    expect(computeAction).toMatchObject({
      active: true,
      activeCommandId: "cmd-run",
      disabled: true,
      tooltip: "A runtime command is already active.",
    });
  });

  it("exposes .fms import through the Study control group command", () => {
    const commands = new CommandRegistry();
    for (const command of STUDY_RUNTIME_COMMANDS) {
      commands.register(command);
    }

    const content = buildRibbonTabContent("study", {
      commands,
      commandContext: {
        api: {
          persistence: {
            imports: {
              commit: vi.fn(),
              inspect: vi.fn(),
            },
          },
        } as never,
        source: "test" as const,
      },
      selection: {
        kind: null,
        label: null,
        moduleSource: null,
        nodeId: null,
        objectId: null,
        ref: null,
      },
      visualization: new ObjectVisualizationController(),
      visualizationSnapshot: new ObjectVisualizationController().getSnapshot(),
    });

    const importAction = content?.groups
      .find((group) => group.id === "control")
      ?.actions.find((action) => action.id === "study.import-state");
    const importCommand = commands.get("study.import-state");

    expect(importAction).toMatchObject({
      disabled: false,
      label: "Restore Runtime State",
    });
    expect(importCommand?.shortcut).toBe("Ctrl+Shift+O");
  });

  it("keeps Geometry lifecycle labels distinct and free of redundant Apply Draft", () => {
    const lifecycleGroup = ALL_TAB_CONTENT.geometry.groups.find(
      (group) => group.id === "builder-lifecycle",
    );

    expect(lifecycleGroup?.actions.map((action) => action.id)).toEqual([
      "builder-build-geometry",
      "mesh.build-selected",
      "builder-validate",
    ]);
    expect(lifecycleGroup?.actions.map((action) => action.label)).toEqual([
      "Realize Geometry",
      "Mesh Domain",
      "Validate",
    ]);
  });

  it("separates microstrip and CPW antennas into their dedicated AC/DC Antennas group in Geometry", () => {
    const createGroup = ALL_TAB_CONTENT.geometry.groups.find(
      (group) => group.id === "builder-create",
    );
    const acDcGroup = ALL_TAB_CONTENT.geometry.groups.find(
      (group) => group.id === "builder-acdc-antennas",
    );

    expect(createGroup?.actions.map((action) => action.id)).not.toEqual(
      expect.arrayContaining(["geometry.add-microstrip-antenna"]),
    );
    expect(acDcGroup?.actions.map((action) => action.id)).toEqual([
      "geometry.add-microstrip-antenna",
      "geometry.add-cpw-antenna",
    ]);
  });

  it("routes Thin Film to the enabled geometry command", () => {
    const thinFilmAction = ALL_TAB_CONTENT.geometry.groups
      .find((group) => group.id === "builder-create")
      ?.actions.find((action) => action.id === "geometry.add-thin-film");

    expect(thinFilmAction).toMatchObject({
      id: "geometry.add-thin-film",
      label: "Thin Film",
    });
    expect(thinFilmAction).not.toHaveProperty("disabled");
  });

  it("exposes enabled Etap B primitives, Boolean CSG, and Modify actions in Geometry tab", () => {
    const actions = ALL_TAB_CONTENT.geometry.groups.flatMap((group) => group.actions);
    const enabledIds = [
      "geometry.add-box",
      "geometry.add-thin-film",
      "geometry.add-cylinder",
      "geometry.add-sphere",
      "geometry.add-ellipsoid",
      "geometry.add-woodpile",
      "geometry.add-cone",
      "geometry.add-torus",
      "geometry.add-polygon-prism",
      "geometry.import-stl",
      "geometry.boolean-union",
      "geometry.boolean-subtract",
      "geometry.boolean-intersect",
      "geometry.boolean-imprint-regions",
      "geometry.duplicate-objects",
      "geometry.apply-array-3d",
      "geometry.split-by-plane",
      "geometry.extract-operand",
    ];
    for (const id of enabledIds) {
      const action = actions.find((item) => item.id === id);
      expect(action, id).toBeDefined();
      expect(action?.disabled, id).not.toBe(true);
      expect(action?.preview, id).not.toBe(true);
    }
  });

  it("keeps unsupported Geometry builder controls explicitly disabled", () => {
    const unsupportedIds = new Set([
      "builder-tool-rotate",
      "builder-tool-scale",
      "builder-mode-camera",
      "builder-mode-manipulate",
      "builder-toggle-snap",
      "builder-show-universe",
    ]);
    const actions = ALL_TAB_CONTENT.geometry.groups.flatMap(
      (group) => group.actions,
    );

    for (const action of actions) {
      if (unsupportedIds.has(action.id)) {
        expect(action.disabled, action.id).toBe(true);
      }
    }
    const transformActions = actions.filter((action) =>
      ["builder-tool-move", "builder-tool-rotate", "builder-tool-scale"].includes(action.id),
    );
    expect(transformActions).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ id: "builder-tool-move", commandId: "geometry.move-selected" }),
        expect.objectContaining({
          disabled: true,
          id: "builder-tool-rotate",
          tooltip: "Rotate and Scale require a canonical geometry contract newer than ProblemIR 0.3.",
        }),
        expect.objectContaining({
          disabled: true,
          id: "builder-tool-scale",
          tooltip: "Rotate and Scale require a canonical geometry contract newer than ProblemIR 0.3.",
        }),
      ]),
    );
    const frameAllAction = actions.find((action) => action.id === "builder-frame-all");

    expect(actions.find((action) => action.id === "builder-build-geometry")).toMatchObject({
      id: "builder-build-geometry",
      label: "Realize Geometry",
    });
    expect(actions.find((action) => action.id === "builder-validate")).toMatchObject({
      id: "builder-validate",
      label: "Validate",
    });

    expect(frameAllAction).toMatchObject({
      commandId: "viewport-3d.fit",
    });
    expect(frameAllAction).not.toHaveProperty("disabled");
  });

  it("executes Move by activating the selected magnetic object and focusing the 3D viewport", async () => {
    const bus = new EventBus<KernelEventMap>();
    const selection = new SelectionController(bus);
    const layout = new LayoutController(bus);
    const objectMoveTool = new ObjectMoveToolController();
    selection.set(selectedMeshObject(), "test");
    layout.setActiveViewportMainModule("analysis-plots");
    const registry = createRibbonCommandRegistry();
    const context = {
      api: {} as never,
      layout,
      objectMoveTool,
      resourceData: {
        [MODEL_SCENE_PATH]: {
          objects: [{ id: "box", role: "magnet" }],
          revision: 8,
        },
      },
      selection,
      source: "test" as const,
    };

    expect(registry.isEnabled("geometry.move-selected", context)).toBe(true);
    expect(objectMoveTool.getSnapshot()).toBeNull();

    expect(await registry.execute("geometry.move-selected", context)).toEqual({
      status: "completed",
    });
    expect(objectMoveTool.getSnapshot()).toEqual({
      activationId: 1,
      mode: "move",
      objectId: "box",
    });
    expect(layout.get().activeViewportMainModuleId).toBe("viewport-3d");
    expect(layout.get().focusedSlot).toBe("viewport-main");
    expect(registry.isActive("geometry.move-selected", context)).toBe(true);
  });

  it("fails Move closed while scene readiness is unavailable and leaves Rotate/Scale request-free", async () => {
    const bus = new EventBus<KernelEventMap>();
    const selection = new SelectionController(bus);
    selection.set(selectedMeshObject(), "test");
    const objectMoveTool = new ObjectMoveToolController();
    const registry = createRibbonCommandRegistry();
    const commitTransaction = vi.fn();
    const context = {
      api: { model: { commitTransaction } } as never,
      objectMoveTool,
      resourceData: { [MODEL_SCENE_PATH]: null },
      selection,
      source: "test" as const,
    };

    expect(registry.isEnabled("geometry.move-selected", context)).toBe(false);
    expect(registry.get("geometry.move-selected")?.disabledReason?.(context)).toBe(
      "The revisioned model scene is not ready.",
    );
    expect(await registry.execute("geometry.move-selected", context)).toEqual({
      message: "The revisioned model scene is not ready.",
      status: "failed",
    });
    const rotateAndScale = ALL_TAB_CONTENT.geometry.groups
      .flatMap((group) => group.actions)
      .filter((action) => ["builder-tool-rotate", "builder-tool-scale"].includes(action.id));
    expect(rotateAndScale).toHaveLength(2);
    for (const action of rotateAndScale) {
      expect(action).toMatchObject({
        disabled: true,
        tooltip: "Rotate and Scale require a canonical geometry contract newer than ProblemIR 0.3.",
      });
      expect(action).not.toHaveProperty("commandId");
    }
    expect(commitTransaction).not.toHaveBeenCalled();
  });

  it("exposes concrete study stage authoring commands in the Study ribbon", () => {
    const addStageGroup = ALL_TAB_CONTENT.study.groups.find(
      (group) => group.id === "add-stage",
    );
    const selectionGroup = ALL_TAB_CONTENT.study.groups.find(
      (group) => group.id === "study-selection",
    );

    expect(addStageGroup?.actions.map((action) => action.id)).toEqual(
      expect.arrayContaining([
        "study.add-relax-stage",
        "study.add-field-drive-stage",
        "study.add-table-autosave-stage",
        "study.add-autosave-stage",
        "study.add-fft-response-stage",
        "study.add-run-stage",
        "study.add-hysteresis-stage",
        "study.add-eigenmodes-stage",
        "study.add-frequency-response-stage",
        "study.add-save-state-stage",
        "study.add-sweep-loop-stage",
      ]),
    );
    expect(
      addStageGroup?.actions
        .filter((action) => action.menu?.length)
        .map((action) => action.splitButton),
    ).toEqual([true, true, true, true, true, true]);
    expect(selectionGroup?.actions.map((action) => action.id)).toEqual(
      expect.arrayContaining(["study.remove-selected-stage"]),
    );
  });
});

function createVisualizationRibbonContext(
  visualizationState: DeepPartial<VisualizationStateResource>,
) {
  const patches: VisualizationStatePatch[] = [];
  const invalidations: Array<[string, number | string]> = [];
  const api = {
    data: {
      domain: {
        meta: async () => ({ bounds: { min: [-4e-9, -6e-9, -8e-9], max: [4e-9, 6e-9, 8e-9] } }),
      },
    },
    visualization: {
      patch: async (patch: VisualizationStatePatch) => {
        patches.push(patch);
        return {
          ...visualizationState,
          revision: 40 + patches.length,
        } as VisualizationStateResource;
      },
    },
  };
  const resources = {
    invalidate: (resourceKey: string, revision: number | string) => {
      invalidations.push([resourceKey, revision]);
    },
  };
  const visualization = new ObjectVisualizationController();

  return {
    context: {
      api,
      commandContext: {
        api: api as never,
        resourceData: {
          [VISUALIZATION_STATE_PATH]: visualizationState,
        },
        resources: resources as never,
        source: "test" as const,
        visualization,
      },
      commands: createRibbonCommandRegistry(),
      resources,
      resourceData: {
        [VISUALIZATION_STATE_PATH]: visualizationState,
      },
      selection: {
        kind: null,
        label: null,
        moduleSource: null,
        nodeId: null,
        objectId: null,
        ref: null,
      },
      source: "test" as const,
      visualization,
      visualizationSnapshot: visualization.getSnapshot(),
      visualizationState: visualizationState as VisualizationStateResource,
    },
    invalidations,
    patches,
  };
}

describe("stripRibbonPlaceholders", () => {
  const commands = createControlRoomCommandRegistry();

  it("strips preview placeholders outside production builds", () => {
    expect(process.env.NODE_ENV).not.toBe("production");
    const visualization = new ObjectVisualizationController();
    const content = buildRibbonTabContent("home", {
      commands,
      commandContext: { source: "test" },
      selection: {
        kind: null,
        label: null,
        moduleSource: null,
        nodeId: null,
        objectId: null,
        ref: null,
      },
      visualization,
      visualizationSnapshot: visualization.getSnapshot(),
    });
    const actions = content?.groups.flatMap((group) => group.actions) ?? [];

    expect(actions.length).toBeGreaterThan(0);
    expect(actions.filter((action) => action.preview)).toEqual([]);
  });

  it("hides only the tabs left without working actions", () => {
    const hidden = RIBBON_TABS
      .filter((tab) => !ribbonTabHasContent(tab.id, commands))
      .map((tab) => tab.id);

    expect(hidden).toEqual(["definitions"]);
  });

  it("removes explicitly marked previews and keeps unmarked disabled actions", () => {
    const content: RibbonTabContent = {
      tabId: "home",
      groups: [
        {
          id: "g",
          title: "G",
          actions: [
            { id: "study.run", icon: null, label: "Compute" },
            {
              id: "builder-add-ellipsoid",
              icon: null,
              label: "Ellipsoid",
              preview: true,
              disabled: true,
            },
            {
              id: "builder-add-future",
              icon: null,
              label: "Unavailable future command",
              disabled: true,
            },
          ],
        },
      ],
    };

    const stripped = stripRibbonPlaceholders(content, commands);

    expect(stripped.groups).toHaveLength(1);
    expect(stripped.groups[0].actions.map((action) => action.id)).toEqual([
      "study.run",
      "builder-add-future",
    ]);
  });

  it("keeps a split-button command while dropping its placeholder menu items", () => {
    const content: RibbonTabContent = {
      tabId: "geometry",
      groups: [
        {
          id: "builder-create",
          title: "Create",
          actions: [
            {
              id: "geometry.add-box",
              icon: null,
              label: "Box",
              splitButton: true,
              commandId: "geometry.add-box",
              menu: [
                { type: "item", id: "geo:block", label: "Block", preview: true },
                { type: "label", id: "geo:label", label: "Primitive" },
              ],
            },
          ],
        },
      ],
    };

    const stripped = stripRibbonPlaceholders(content, commands);

    expect(stripped.groups[0].actions).toHaveLength(1);
    expect(stripped.groups[0].actions[0].menu).toEqual([]);
  });

  it("keeps informational status and label menus even without commands", () => {
    const content: RibbonTabContent = {
      tabId: "view",
      groups: [
        {
          id: "g",
          title: "G",
          actions: [
            {
              id: "view-3d-status",
              icon: null,
              label: "3D Active",
              menu: [
                {
                  type: "label",
                  id: "s:header",
                  label: "3D",
                  badge: "active",
                },
                {
                  type: "status",
                  id: "s:state",
                  label: "Status",
                  value: "rendering",
                  tone: "success",
                },
              ],
            },
          ],
        },
      ],
    };

    const stripped = stripRibbonPlaceholders(content, commands);

    expect(stripped.groups[0].actions).toHaveLength(1);
    expect(stripped.groups[0].actions[0].menu).toHaveLength(2);
  });

  it("strips only explicitly marked radio previews", () => {
    const content: RibbonTabContent = {
      tabId: "home",
      groups: [
        {
          id: "g",
          title: "G",
          actions: [
            {
              id: "panels",
              icon: null,
              label: "Panels",
              menu: [
                {
                  type: "radio-group",
                  id: "rg",
                  label: "Mode",
                  value: "x",
                  items: [
                    { value: "x", label: "X", commandId: "study.run" },
                    { value: "y", label: "Y", preview: true },
                    { value: "z", label: "Unavailable future option" },
                  ],
                },
              ],
            },
          ],
        },
      ],
    };

    const stripped = stripRibbonPlaceholders(content, commands);

    const radioGroup = stripped.groups[0].actions[0].menu?.[0];
    expect(radioGroup?.type).toBe("radio-group");
    if (radioGroup && radioGroup.type === "radio-group") {
      expect(radioGroup.items.map((item) => item.value)).toEqual(["x", "z"]);
    }
  });
});

describe("Ribbon explicit Target Context & routing", () => {
  const sampleScene = {
    objects: [
      { id: "BottomLayer", name: "BottomLayer", role: "magnet" },
      { id: "TopLayer", name: "TopLayer", role: "magnet" },
    ],
    revision: 5,
  };

  it("renders the top-bar Target selector across All Objects, Airbox, single object, and Boolean CSG multi-selection", () => {
    const sceneObjects = [
      { id: "BottomLayer", label: "BottomLayer", role: "magnet" as const },
      { id: "TopLayer", label: "TopLayer", role: "magnet" as const },
    ];
    const allHtml = renderToStaticMarkup(
      createElement(RibbonTargetBarControl, {
        activeTab: "view",
        discretization: "fdm",
        onAction: () => undefined,
        sceneObjects,
        selection: {
          kind: null,
          label: null,
          moduleSource: null,
          nodeId: null,
          objectId: null,
          ref: null,
        },
        visualizationTarget: null,
      }),
    );
    expect(allHtml).toContain("fm-ribbon-target");
    expect(allHtml).not.toContain("Target:");
    expect(allHtml).toContain("All Objects");
    expect(allHtml).toContain('data-target-kind="all"');

    const objectHtml = renderToStaticMarkup(
      createElement(RibbonTargetBarControl, {
        activeTab: "view",
        discretization: "fdm",
        onAction: () => undefined,
        sceneObjects,
        selection: {
          kind: "object.root",
          label: "BottomLayer",
          moduleSource: "explorer",
          nodeId: "model:object:BottomLayer",
          objectId: "BottomLayer",
          ref: {
            kind: "object.root",
            nodeId: "model:object:BottomLayer",
            objectId: "BottomLayer",
            objectRole: "magnet",
            type: "scene-object",
            visualizationTargetId: "object:BottomLayer",
          },
        },
        visualizationTarget: { id: "object:BottomLayer", kind: "object", label: "BottomLayer" },
      }),
    );
    expect(objectHtml).not.toContain("Target:");
    expect(objectHtml).toContain("BottomLayer");
    expect(objectHtml).toContain('data-target-kind="object"');

    const airboxHtml = renderToStaticMarkup(
      createElement(RibbonTargetBarControl, {
        activeTab: "view",
        discretization: "fdm",
        onAction: () => undefined,
        sceneObjects,
        selection: {
          kind: "airbox.visualization",
          label: "Airbox Visualization",
          moduleSource: "ribbon",
          nodeId: "model:airbox:visualization",
          objectId: null,
          ref: {
            kind: "airbox.visualization",
            nodeId: "model:airbox:visualization",
            type: "airbox",
            visualizationTargetId: "airbox",
          },
        },
        visualizationTarget: AIRBOX_VISUALIZATION_TARGET,
      }),
    );
    expect(airboxHtml).toContain("Airbox");
    expect(airboxHtml).toContain('data-target-kind="airbox"');

    const csgHtml = renderToStaticMarkup(
      createElement(RibbonTargetBarControl, {
        activeTab: "geometry",
        discretization: "fdm",
        onAction: () => undefined,
        sceneObjects,
        selection: {
          kind: "object.root",
          label: "TopLayer",
          moduleSource: "explorer",
          nodeId: "model:object:TopLayer",
          objectId: "TopLayer",
          ref: null,
          selectedObjectIds: ["TopLayer", "BottomLayer"],
        },
        visualizationTarget: { id: "object:TopLayer", kind: "object", label: "TopLayer" },
      }),
    );
    expect(csgHtml).toContain("TopLayer · BottomLayer");
    expect(csgHtml).toContain('data-target-kind="multi"');
  });

  it("routes View tab Vectors and Surface controls to Airbox and places compact Viz/Airbox Settings utilities inside Display without a duplicate Target group", () => {
    const visualization = new ObjectVisualizationController();
    const content = buildRibbonTabContent("view", {
      commands: createRibbonCommandRegistry(),
      fdmMultilayerLayout: {
        airbox: null,
        layers: [{ id: "layer-0", name: "BottomLayer" }],
      } as unknown as Parameters<typeof buildRibbonTabContent>[1] extends { fdmMultilayerLayout?: infer T } ? T : never,
      scene: sampleScene as unknown as Parameters<typeof buildRibbonTabContent>[1] extends { scene?: infer T } ? T : never,
      selection: {
        kind: "airbox.visualization",
        label: "Airbox Visualization",
        moduleSource: "ribbon",
        nodeId: "model:airbox:visualization",
        objectId: null,
        ref: {
          kind: "airbox.visualization",
          nodeId: "model:airbox:visualization",
          type: "airbox",
          visualizationTargetId: "airbox",
        },
      },
      sessionStatus: {
        capabilities: { active_lane: ribbonActiveLane("fdm") },
        domain: { discretization: "fdm" },
        resources: { field_revision: 0, fields_revision: 0 },
      },
      visualization,
      visualizationSnapshot: visualization.getSnapshot(),
    });

    expect(content?.groups.some((g) => g.id === "view-target-context")).toBe(false);
    expect(content?.groups[0]?.id).toBe("view-global-display");
    const displayGroup = content?.groups.find((g) => g.id === "view-global-display");
    expect(displayGroup?.subtitle).toBe("Airbox");
    expect(displayGroup?.actions.some((a) => a.id === "view-target-selector")).toBe(false);
    expect(displayGroup?.actions.some((a) => a.id === "view-target-airbox-shortcut")).toBe(false);
    expect(displayGroup?.actions.find((a) => a.id === "view-open-target-inspector")?.label).toBe(
      "Airbox Viz",
    );
    expect(displayGroup?.actions.find((a) => a.id === "view-open-airbox-settings")?.label).toBe(
      "Airbox Settings",
    );
    const vectorsAction = displayGroup?.actions.find((a) => a.id === "view-vectors");
    expect(vectorsAction?.splitButton).toBe(true);
    expect(vectorsAction?.commandId).toBe(RIBBON_VISUALIZATION_PATCH_TARGET_COMMAND);
    const surfaceAction = displayGroup?.actions.find((a) => a.id === "view-surface");
    const wireframeNode = surfaceAction?.menu?.find((n) => n.id === "surface:wireframe");
    expect(wireframeNode).toMatchObject({
      commandId: RIBBON_VISUALIZATION_PATCH_TARGET_COMMAND,
    });

    const objectView = buildRibbonTabContent("view", {
      commands: createRibbonCommandRegistry(),
      scene: sampleScene as unknown as Parameters<typeof buildRibbonTabContent>[1] extends { scene?: infer T } ? T : never,
      selection: {
        kind: "object.root",
        label: "BottomLayer",
        moduleSource: "explorer",
        nodeId: "model:object:BottomLayer",
        objectId: "BottomLayer",
        ref: {
          kind: "object.root",
          nodeId: "model:object:BottomLayer",
          objectId: "BottomLayer",
          objectRole: "magnet",
          type: "scene-object",
          visualizationTargetId: "object:BottomLayer",
        },
      },
      sessionStatus: {
        capabilities: { active_lane: ribbonActiveLane("fdm") },
        domain: { discretization: "fdm" },
        resources: { field_revision: 0, fields_revision: 0 },
      },
      visualization,
      visualizationSnapshot: visualization.getSnapshot(),
    });
    const objectDisplay = objectView?.groups.find((g) => g.id === "view-global-display");
    expect(objectDisplay?.subtitle).toBe("BottomLayer");
    expect(objectDisplay?.actions.find((a) => a.id === "view-open-target-inspector")?.label).toBe(
      "Object Viz",
    );
    expect(objectDisplay?.actions.some((a) => a.id === "view-open-airbox-settings")).toBe(false);
  });

  it("omits duplicate Target dropdown groups across View, Geometry, Materials, Physics, and Mesh while preserving target routing", () => {
    const visualization = new ObjectVisualizationController();
    const commands = createControlRoomCommandRegistry();
    const multiSelection = {
      kind: "object.root" as const,
      label: "TopLayer",
      moduleSource: "explorer" as const,
      nodeId: "model:object:TopLayer",
      objectId: "TopLayer",
      ref: {
        kind: "object.root" as const,
        nodeId: "model:object:TopLayer",
        objectId: "TopLayer",
        objectRole: "magnet" as const,
        type: "scene-object" as const,
        visualizationTargetId: "object:TopLayer" as const,
      },
      selectedObjectIds: ["TopLayer", "BottomLayer"],
    };
    const baseContext = {
      api: { visualization: { patch: vi.fn() } },
      commandContext: {
        api: {} as unknown as CommandContext["api"],
        resourceData: { [MODEL_SCENE_PATH]: sampleScene },
        selection: {
          get: () => multiSelection,
          set: vi.fn(),
        } as unknown as CommandContext["selection"],
        source: "ribbon" as const,
      },
      commands,
      scene: sampleScene as unknown as Parameters<typeof buildRibbonTabContent>[1] extends { scene?: infer T } ? T : never,
      selection: multiSelection,
      sessionStatus: {
        capabilities: { active_lane: ribbonActiveLane("fdm") },
        domain: { discretization: "fdm" as const },
        resources: { field_revision: 0, fields_revision: 0 },
      },
      visualization,
      visualizationSnapshot: visualization.getSnapshot(),
    };

    const duplicateTargetGroupIds = new Set([
      "view-target-context",
      "geometry-target-context",
      "materials-target-context",
      "physics-target-context",
      "mesh-target-context",
    ]);
    const duplicateTargetActionIds = new Set([
      "view-target-selector",
      "view-target-airbox-shortcut",
      "geometry-target-selector",
      "materials-target-selector",
      "physics-target-selector",
      "mesh-scope-selector",
    ]);

    for (const tabId of ["view", "geometry", "materials", "physics", "mesh"] as const) {
      const tab = buildRibbonTabContent(tabId, baseContext);
      expect(tab?.groups.some((g) => duplicateTargetGroupIds.has(g.id))).toBe(false);
      expect(
        tab?.groups.some((g) => g.actions.some((a) => duplicateTargetActionIds.has(a.id))),
      ).toBe(false);
    }

    const geometry = buildRibbonTabContent("geometry", baseContext);
    expect(geometry?.groups[0].id).toBe("builder-create");
    expect(
      geometry?.groups.find((g) => g.id === "builder-boolean")?.actions.map((a) => a.id),
    ).toEqual([
      "geometry.boolean-union",
      "geometry.boolean-subtract",
      "geometry.boolean-intersect",
      "geometry.boolean-imprint-regions",
    ]);

    const materials = buildRibbonTabContent("materials", baseContext);
    expect(materials?.groups[0].id).toBe("materials-magnetization");
    const matGroup = materials?.groups.find((g) => g.id === "materials-magnetization");
    expect(matGroup?.subtitle).toBe("applies to TopLayer");
    const matInspector = matGroup?.actions.find((a) => a.id === "mat-texture-inspector");
    expect(matInspector?.disabled).toBe(false);
    expect(matInspector?.commandId).toBe("ribbon.inspector.open-magnetic-texture");
    const uniformPreset = matGroup?.actions.find(
      (a) => a.id === "magnetization-texture.assign-uniform",
    );
    expect(uniformPreset?.tooltip).toContain("TopLayer");

    const physics = buildRibbonTabContent("physics", baseContext);
    expect(physics?.groups[0].id).toBe("physics-core");
    expect(physics?.groups[0].subtitle).toBe("TopLayer · Global: Demag");
    expect(
      physics?.groups[0].actions.find((a) => a.id === "physics-interactions")?.tooltip,
    ).toContain("TopLayer");

    const mesh = buildRibbonTabContent("mesh", baseContext);
    expect(mesh?.groups[0].id).toBe("build");
  });

  it("resolves FDM multilayer selected objects to canonical fdm-native-layer targets and clears fdm_native_layer + viewportPreferences on global Ribbon edits", async () => {
    const fdmMultilayerLayout = {
      available: true,
      domain_generation_id: "gen-1",
      layout_revision: 1,
      layers: [
        {
          active_cell_count: 5141,
          active_mask_present: true,
          inactive_cell_count: 484,
          layer_id: "layer:TopLayer",
          magnet_name: "TopLayer",
          native_cell_size: [4e-9, 4e-9, 15e-9],
          native_grid: [75, 75, 1],
          native_origin: [-150e-9, -150e-9, 32.5e-9],
          object_id: "toplayer-mwtopvuc",
          transfer_kind: "fft",
        },
      ],
    } as unknown as NonNullable<Parameters<typeof resolveRibbonVisualizationTarget>[0]["fdmMultilayerLayout"]>;

    const target = resolveRibbonVisualizationTarget({
      discretization: "fdm",
      fdmMultilayerLayout,
      sceneObjectIds: new Set(["toplayer-mwtopvuc"]),
      selectedMeshPart: null,
      selection: {
        kind: "object.visualization",
        label: "TopLayer",
        moduleSource: "explorer",
        nodeId: "model:object:toplayer-mwtopvuc:visualization",
        objectId: "toplayer-mwtopvuc",
        ref: {
          kind: "object.visualization",
          nodeId: "model:object:toplayer-mwtopvuc:visualization",
          objectId: "toplayer-mwtopvuc",
          objectRole: "magnet",
          type: "scene-object",
          visualizationTargetId: "object:toplayer-mwtopvuc",
        },
      },
      visualizationState: null,
    });
    expect(target).toEqual({
      id: "fdm-native-layer:layer%3ATopLayer",
      kind: "fdm-native-layer",
      label: "TopLayer",
    });

    const { context, patches } = createVisualizationRibbonContext({
      layers: { vectors: { density: 50, visible: true } },
      overrides: [
        {
          display: {
            geometry_scope: "surface",
            vectors: { visible: true },
          },
          scope: "fdm_native_layer",
          scope_id: "layer:TopLayer",
          style: {
            vector_budget: 5141,
          },
        },
      ],
      sampling: { max_glyphs: 16384 },
    });
    const nativeTarget = {
      id: "fdm-native-layer:layer%3ATopLayer",
      kind: "fdm-native-layer" as const,
      label: "TopLayer",
    };
    context.visualization.patchViewportPreferences(nativeTarget, {
      vectorSurfaceOffsetEnabled: true,
      vectorSurfaceOffsetScale: 0.4,
    });
    context.fdmMultilayerLayout = fdmMultilayerLayout;

    const content = buildRibbonTabContent("view", context);
    const vectorsAction = content?.groups
      .find((group) => group.id === "view-global-display")
      ?.actions.find((action) => action.id === "view-vectors");
    const densityNode = vectorsAction?.menu?.find(
      (node) => node.type === "slider" && node.id === "vectors:density",
    );
    const placementNode = vectorsAction?.menu?.find(
      (node) => node.type === "submenu" && node.id === "vectors:placement",
    );
    const surfaceOffsetNode = placementNode?.type === "submenu"
      ? placementNode.nodes.find(
          (node) =>
            node.type === "checkbox" && node.id === "vectors:surface-offset",
        )
      : undefined;

    expect(densityNode).toMatchObject({ max: 16384, step: 1, value: 50 });
    if (
      densityNode?.type !== "slider" ||
      surfaceOffsetNode?.type !== "checkbox"
    ) {
      throw new Error("Expected density slider and surface offset checkbox");
    }

    await runRibbonNode(densityNode, 5141, context);
    await runRibbonNode(surfaceOffsetNode, false, context);

    expect(patches[0]).toMatchObject({
      layers: { vectors: { density: 5141 } },
      vector_density: 5141,
    });
    expect(patches[0]?.overrides?.[0]?.style?.vector_budget).toBeUndefined();
    expect(
      context.visualization.getSnapshot().viewportPreferences?.[
        "fdm-native-layer:layer%3ATopLayer"
      ]?.vectorSurfaceOffsetEnabled,
    ).toBeUndefined();
  });

  it("wires the Ribbon 3D trim submenu live without preview stubs", () => {
    const { context } = createVisualizationRibbonContext({});
    const content = buildRibbonTabContent("view", context);
    const meshAction = content?.groups
      .find((group) => group.id === "view-global-display")
      ?.actions.find((action) => action.id === "view-render-layers");
    const trimSubmenu = meshAction?.menu?.find(
      (node) => node.type === "submenu" && node.id === "layers:trim",
    );
    expect(trimSubmenu).toBeDefined();
    if (trimSubmenu?.type !== "submenu") {
      throw new Error("Expected layers:trim submenu");
    }
    expect(trimSubmenu.preview).toBeUndefined();
    const enabledNode = trimSubmenu.nodes.find((n) => n.id === "trim:enabled");
    const peelNode = trimSubmenu.nodes.find((n) => n.id === "trim:camera-peel");
    const open2dNode = trimSubmenu.nodes.find((n) => n.id === "trim:open-in-2d");
    const xMinNode = trimSubmenu.nodes.find((n) => n.id === "trim:x:min");
    const resetAllNode = trimSubmenu.nodes.find((n) => n.id === "trim:reset-all");

    expect(enabledNode).toMatchObject({ commandId: "viewport-3d.trim-toggle" });
    expect(peelNode).toMatchObject({
      commandId: "viewport-3d.dynamic-camera-peel-toggle",
    });
    expect(open2dNode).toMatchObject({
      commandId: "viewport-3d.trim-open-in-2d",
    });
    expect(xMinNode).toMatchObject({
      commandId: "viewport-3d.trim-set-box-bound",
    });
    expect(resetAllNode).toMatchObject({ commandId: "viewport-3d.trim-reset" });
  });

  it("does not mark Ribbon Build Mesh actions stale when manifest.validated_for_scene_revision matches scene_revision (MO-11a)", () => {
    const baseContext = createVisualizationRibbonContext({}).context;
    const sharedStatus = {
      capabilities: {
        active_lane: {
          authored: { discretization: "fem" },
          resolved: { discretization: "fem" },
        },
      },
      discretization: "fem",
      resources: { mesh_revision: 12, scene_revision: 28 },
    } as never;

    const currentContent = buildRibbonTabContent("mesh", {
      ...baseContext,
      meshBuildLatest: { source_scene_revision: 25 } as never,
      meshManifest: {
        revision: 12,
        source_scene_revision: 25,
        validated_for_scene_revision: 28,
      } as never,
      sessionStatus: sharedStatus,
    });
    const buildSharedCurrent = currentContent?.groups
      .flatMap((group) => group.actions)
      .find((action) => action.commandId === "mesh.build-shared-domain");
    expect(buildSharedCurrent).toBeDefined();
    expect(buildSharedCurrent?.status).not.toBe("stale");

    const staleContent = buildRibbonTabContent("mesh", {
      ...baseContext,
      meshBuildLatest: { source_scene_revision: 25 } as never,
      meshManifest: {
        revision: 12,
        source_scene_revision: 25,
        validated_for_scene_revision: 25,
      } as never,
      sessionStatus: sharedStatus,
    });
    const buildSharedStale = staleContent?.groups
      .flatMap((group) => group.actions)
      .find((action) => action.commandId === "mesh.build-shared-domain");
    expect(buildSharedStale?.status).toBe("stale");
  });
});
