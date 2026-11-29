import type { CommandContext, CommandContribution, CommandResult } from "@/kernel/commands/commandTypes";
import { assertCurrentSessionScope, obsoleteSessionResult } from "@/kernel/commands/commandSessionScope";
import {
  MODEL_PLANAR_MONITORS_PATH,
  VISUALIZATION_STATE_PATH,
} from "@/kernel/api/apiPaths";
import { runAuthoringMutationWithHistory } from "@/kernel/authoring/authoringHistoryMutation";
import type {
  PlanarFieldSource,
  RequestOptions,
  VisualizationStateResource,
} from "@/kernel/api/apiTypes";
import { planarMonitorFramePreviewStore } from "@/kernel/workspace/planarMonitorFramePreview";
import {
  beginPlanarMonitorDraft,
  type PlanarMonitorCreateIntent,
} from "@/kernel/workspace/crossSectionWorkspace";
import { planarWindowParams } from "@/kernel/resources/planarFieldResources";

import { downloadPlanarBlob, downloadPlanarPng, planarExportFilename } from "./fieldMapExport";
import { getRegisteredFieldMapCapture } from "./fieldMapCaptureRegistry";
import { resolveActivePlanarFieldSpec } from "./model/activePlanarLayer";
import { fieldMapDisplayStore } from "./model/fieldMapDisplayStore";
import { planarScopeQuery } from "./model/fieldMapDataPlan";
import { withStalePlanarCropCleared } from "./model/planarCropPatch";

const commandTitles = {
  "field-map.export-png": "Export 2D PNG",
  "field-map.open": "Open 2D View",
  "field-map.select-monitor": "Select Planar Monitor",
  "planar-monitor.create": "Create Planar Monitor",
  "planar-monitor.delete": "Delete Planar Monitor",
  "planar-monitor.duplicate": "Duplicate Planar Monitor",
  "planar-monitor.rename": "Rename Planar Monitor",
  "planar-monitor.show-frame-3d": "Show Monitor Frame in 3D",
} as const;

function queuePlanarSourceSelection(
  context: CommandContext,
  source: PlanarFieldSource,
  state: VisualizationStateResource | null = visualizationStateFromContext(context),
): boolean {
  if (!context.visualizationSync || !state?.planar) return false;
  context.visualizationSync.queuePatch({
    planar: withStalePlanarCropCleared(state.planar, {
      source:
        source.kind === "default"
          ? { kind: "default" }
          : { kind: "monitor", monitor_id: source.monitorId },
    }),
  });
  return true;
}

function planarSourceFromState(
  state: VisualizationStateResource,
): PlanarFieldSource | null {
  const source = state.planar?.source;
  if (!source) return null;
  return source.kind === "default"
    ? { kind: "default" }
    : { kind: "monitor", monitorId: source.monitor_id };
}

function defaultPlanarExportLabel(
  planar: NonNullable<VisualizationStateResource["planar"]>,
  originM: readonly number[],
): string {
  const normalIndex = planar.default_slice.plane === "xy"
    ? 2
    : planar.default_slice.plane === "xz"
      ? 1
      : 0;
  const coordinate = originM[normalIndex];
  return `default-${planar.default_slice.plane}-${Number.isFinite(coordinate)
    ? coordinate.toExponential(6)
    : "unresolved"}`;
}

function visualizationStateFromContext(
  context: CommandContext,
): VisualizationStateResource | null {
  const state = context.resourceData?.[VISUALIZATION_STATE_PATH];
  return state && typeof state === "object"
    ? (state as VisualizationStateResource)
    : null;
}

function sessionRequestOptions(
  sessionScopeKey: string | null | undefined,
): RequestOptions | undefined {
  return sessionScopeKey ? { sessionScopeKey } : undefined;
}

type PlanarMonitorCreateCommandInput = {
  capability?: { enabled: boolean; reason: string };
  intent?: PlanarMonitorCreateIntent;
};

function planarMonitorCreateInput(
  context: CommandContext,
): PlanarMonitorCreateCommandInput {
  const input = context.input;
  if (!input || typeof input !== "object" || Array.isArray(input)) {
    return { intent: { source: sourceForPlanarMonitorCreate(context.source) } };
  }
  const record = input as Record<string, unknown>;
  const intent = record.intent;
  const capability = record.capability;
  return {
    ...(intent && typeof intent === "object" && !Array.isArray(intent)
      ? { intent: intent as PlanarMonitorCreateIntent }
      : { intent: { source: sourceForPlanarMonitorCreate(context.source) } }),
    ...(capability && typeof capability === "object" && !Array.isArray(capability)
      ? { capability: capability as PlanarMonitorCreateCommandInput["capability"] }
      : {}),
  };
}

function sourceForPlanarMonitorCreate(
  source: CommandContext["source"],
): PlanarMonitorCreateIntent["source"] {
  if (source === "explorer") return "explorer";
  if (source === "inspector") return "inspector";
  if (source === "palette") return "palette";
  return "ribbon";
}

function planarMonitorCreateDisabledReason(context: CommandContext): string | null {
  if (!context.api) return "Domain bounds are unavailable for planar monitor placement.";
  const input = planarMonitorCreateInput(context);
  if (input.intent?.source === "clip" && !visualizationStateFromContext(context)?.clip.enabled) {
    return "Enable the clip plane before creating a planar monitor from it.";
  }
  const capability = input.capability;
  return capability && !capability.enabled ? capability.reason : null;
}

async function createPlanarMonitorDraftFromCommand(
  context: CommandContext,
  requestOptions: RequestOptions | undefined,
): Promise<CommandResult> {
  const disabledReason = planarMonitorCreateDisabledReason(context);
  if (disabledReason || !context.api) {
    return { message: disabledReason ?? "Planar monitor creation is unavailable.", status: "failed" };
  }
  const domain = await context.api.data.domain.meta(requestOptions);
  const obsolete = obsoleteSessionResult(context);
  if (obsolete) return obsolete;
  const { intent } = planarMonitorCreateInput(context);
  const draft = beginPlanarMonitorDraft(
    visualizationStateFromContext(context),
    {
      min: domain.bounds.min as [number, number, number],
      max: domain.bounds.max as [number, number, number],
    },
    intent,
  );
  context.selection?.set(
    {
      kind: "model.planar.monitor.draft",
      label: draft.monitor.name,
      nodeId: "model:definitions:planar-monitors:draft",
      objectId: null,
      ref: {
        draftId: "draft",
        kind: "model.planar.monitor.draft",
        nodeId: "model:definitions:planar-monitors:draft",
        type: "planar-monitor-draft",
        visualizationTargetId: "planar-monitor:draft",
      },
    },
    context.source,
  );
  context.layout?.setPanelVisible("left", true);
  context.layout?.setPanelVisible("right", true);
  context.layout?.setFocusedSlot("viewport-main");
  return { status: "completed" };
}

export const fieldMapCommands: CommandContribution[] = Object.entries(
  commandTitles,
).map(([id, title]) => ({
  category: "Viewport",
  group: "field-map",
  id,
  requiresInput:
    id === "field-map.select-monitor" ||
    id === "planar-monitor.show-frame-3d" ||
    id === "planar-monitor.delete" ||
    id === "planar-monitor.duplicate" ||
    id === "planar-monitor.rename",
  isEnabled: id === "planar-monitor.create"
    ? (context) => planarMonitorCreateDisabledReason(context) === null
    : undefined,
  disabledReason: id === "planar-monitor.create"
    ? planarMonitorCreateDisabledReason
    : undefined,
  run: async (context) => {
    // Opening an empty view is workspace navigation and needs no live session.
    if (id === "field-map.open") {
      context.layout?.setActiveViewportMainModule("field-map");
      context.layout?.setFocusedSlot("viewport-main");
      return { status: "completed" };
    }
    const obsolete = obsoleteSessionResult(context);
    if (obsolete) return obsolete;
    const sessionScopeKey = context.sessionScopeKey;
    const requestOptions = sessionRequestOptions(sessionScopeKey);
    const input =
      context.input && typeof context.input === "object"
        ? (context.input as { monitorId?: unknown; newName?: unknown })
        : null;
    if (id === "planar-monitor.create") {
      return createPlanarMonitorDraftFromCommand(context, requestOptions);
    }
    if (id === "field-map.select-monitor") {
      if (typeof input?.monitorId !== "string") {
        return {
          message: "A planar monitor id is required.",
          status: "failed",
        };
      }
      if (!queuePlanarSourceSelection(context, {
        kind: "monitor",
        monitorId: input.monitorId,
      })) {
        return {
          message: "Planar visualization state is unavailable.",
          status: "failed",
        };
      }
      context.layout?.setActiveViewportMainModule("field-map");
      context.layout?.setFocusedSlot("viewport-main");
    }
    if (id === "planar-monitor.show-frame-3d") {
      if (!context.api || typeof input?.monitorId !== "string") {
        return {
          message: "Planar field API or monitor id is missing.",
          status: "failed",
        };
      }
      const visualization = await context.api.visualization.state(requestOptions);
      const obsolete = obsoleteSessionResult(context);
      if (obsolete) return obsolete;
      const planar = visualization.planar;
      if (!planar) {
        return {
          message: "The server did not publish a planar visualization profile.",
          status: "failed",
        };
      }
      const source: PlanarFieldSource = {
        kind: "monitor",
        monitorId: input.monitorId,
      };
      const activeField = resolveActivePlanarFieldSpec(
        planar,
        fieldMapDisplayStore.getSnapshot().activeLayerId,
      );
      const meta = await context.api.data.fields.planar.meta(
        activeField.quantityId,
        source,
        {
          component: activeField.component,
          resolution_x: planar.resolution.width,
          resolution_y: planar.resolution.height,
          ...planarScopeQuery(activeField.viewScope),
        },
        requestOptions,
      );
      const obsoleteAfterMeta = obsoleteSessionResult(context);
      if (obsoleteAfterMeta) return obsoleteAfterMeta;
      planarMonitorFramePreviewStore.set({
        boundsUvM: meta.frame.bounds_uv_m as [number, number, number, number],
        monitorId: input.monitorId,
        normal: meta.frame.normal as [number, number, number],
        operator: null,
        originM: meta.frame.origin_m as [number, number, number],
        uAxis: meta.frame.u_axis as [number, number, number],
        vAxis: meta.frame.v_axis as [number, number, number],
      });
      if (!queuePlanarSourceSelection(context, source, visualization)) {
        return {
          message: "Planar visualization state is unavailable.",
          status: "failed",
        };
      }
      context.layout?.setActiveViewportMainModule("viewport-3d");
      context.layout?.setFocusedSlot("viewport-main");
    }
    if (id === "field-map.export-png") {
      const explicitMonitorExport = typeof input?.monitorId === "string";
      const visibleCapture = !explicitMonitorExport && sessionScopeKey
        ? getRegisteredFieldMapCapture(sessionScopeKey)
        : null;
      if (visibleCapture) {
        try {
          const captured = await visibleCapture();
          const obsoleteAfterCapture = obsoleteSessionResult(context);
          if (obsoleteAfterCapture) return obsoleteAfterCapture;
          downloadPlanarBlob(captured.blob, captured.filename);
          return {
            message: `Exported the current 2D view as ${captured.filename}.`,
            status: "completed",
          };
        } catch (error) {
          return {
            message: error instanceof Error
              ? error.message
              : "The current 2D view could not be captured as PNG.",
            status: "failed",
          };
        }
      }
      if (!context.api) {
        return { message: "Planar field API is unavailable.", status: "failed" };
      }
      const visualization = await context.api.visualization.state(requestOptions);
      const obsolete = obsoleteSessionResult(context);
      if (obsolete) return obsolete;
      const planar = visualization.planar;
      if (!planar) {
        return {
          message: "The server did not publish a planar visualization profile.",
          status: "failed",
        };
      }
      const visibleOverlays = planar.field_overlays?.filter(
        (overlay) => overlay.raster_visible || overlay.vectors_visible,
      ) ?? [];
      if (!explicitMonitorExport && visibleOverlays.length > 0) {
        return {
          message: "The current 2D view has visible field overlays. Open the 2D view to export the displayed composition.",
          status: "failed",
        };
      }
      const source =
        typeof input?.monitorId === "string"
          ? { kind: "monitor" as const, monitorId: input.monitorId }
          : planarSourceFromState(visualization);
      if (!source) {
        return { message: "Planar source is unavailable.", status: "failed" };
      }
      const activeField = resolveActivePlanarFieldSpec(
        planar,
        fieldMapDisplayStore.getSnapshot().activeLayerId,
      );
      const query = {
        component: activeField.component,
        include_mesh: planar.layers.mesh,
        quality: "export",
        resolution_x: planar.resolution.width,
        resolution_y: planar.resolution.height,
        ...planarScopeQuery(activeField.viewScope),
        vector_budget: planar.resolution.vector_budget,
        // The crop belongs to the current source's plane; another monitor exports in full.
        ...(explicitMonitorExport ? {} : planarWindowParams(planar.crop)),
      };
      const [meta, monitor, png] = await Promise.all([
        context.api.data.fields.planar.meta(
          activeField.quantityId,
          source,
          query,
          requestOptions,
        ),
        source.kind === "monitor"
          ? context.api.model.planarMonitors.get(source.monitorId, requestOptions)
          : Promise.resolve(null),
        context.api.data.fields.planar.renderPng(
          activeField.quantityId,
          source,
          query,
          requestOptions,
        ),
      ]);
      const obsoleteAfterExport = obsoleteSessionResult(context);
      if (obsoleteAfterExport) return obsoleteAfterExport;
      if (png.status !== "ready") {
        return {
          message: "The planar PNG is not available for this revision.",
          status: "failed",
        };
      }
      downloadPlanarPng(
        png.data,
        planarExportFilename({
          fieldRevision: meta.field_revision,
          monitorName:
            source.kind === "monitor"
              ? monitor?.monitor.name ?? source.monitorId
              : undefined,
          sourceLabel:
            source.kind === "default"
              ? defaultPlanarExportLabel(planar, meta.frame.origin_m)
              : undefined,
          quantityId: activeField.quantityId,
          unit: planar.display_unit ?? meta.canonical_unit,
        }),
      );
    }
    if (
      id === "planar-monitor.delete" ||
      id === "planar-monitor.duplicate" ||
      id === "planar-monitor.rename"
    ) {
      const monitorId = input?.monitorId;
      if (!context.api || typeof monitorId !== "string") {
        return {
          message: "Planar monitor API or monitor id is missing.",
          status: "failed",
        };
      }
      let revision: number;
      if (id === "planar-monitor.delete") {
        const visualization = await context.api.visualization.state(requestOptions);
        const obsolete = obsoleteSessionResult(context);
        if (obsolete) return obsolete;
        const response = await runAuthoringMutationWithHistory(
          { ...context, sessionScopeKey },
          "Delete planar monitor",
          async ({ baseRevision }) => {
            const collection = baseRevision === null
              ? await context.api!.model.planarMonitors.list(requestOptions)
              : null;
            assertCurrentSessionScope(context);
            return context.api!.model.planarMonitors.remove(
              monitorId,
              {
                expected_scene_revision:
                  baseRevision ?? collection!.scene_revision,
              },
              requestOptions,
            );
          },
        );
        const obsoleteAfterWrite = obsoleteSessionResult(context);
        if (obsoleteAfterWrite) return obsoleteAfterWrite;
        revision = response.scene_revision;
        if (
          visualization.planar?.source.kind === "monitor" &&
          visualization.planar.source.monitor_id === monitorId
        ) {
          if (!queuePlanarSourceSelection(context, { kind: "default" }, visualization)) {
            return {
              message: "Planar visualization state is unavailable.",
              status: "failed",
            };
          }
        }
      } else if (id === "planar-monitor.duplicate") {
        const visualization = await context.api.visualization.state(requestOptions);
        const obsolete = obsoleteSessionResult(context);
        if (obsolete) return obsolete;
        const response = await runAuthoringMutationWithHistory(
          { ...context, sessionScopeKey },
          "Duplicate planar monitor",
          async ({ baseRevision }) => {
            const collection = baseRevision === null
              ? await context.api!.model.planarMonitors.list(requestOptions)
              : null;
            assertCurrentSessionScope(context);
            return context.api!.model.planarMonitors.duplicate(
              monitorId,
              {
                expected_scene_revision:
                  baseRevision ?? collection!.scene_revision,
              },
              requestOptions,
            );
          },
        );
        const obsoleteAfterWrite = obsoleteSessionResult(context);
        if (obsoleteAfterWrite) return obsoleteAfterWrite;
        revision = response.scene_revision;
        if (!queuePlanarSourceSelection(context, {
          kind: "monitor",
          monitorId: response.monitor.id,
        }, visualization)) {
          return {
            message: "Planar visualization state is unavailable.",
            status: "failed",
          };
        }
      } else {
        const newName = input?.newName;
        if (typeof newName !== "string" || !newName.trim()) {
          context.layout?.setPanelVisible("right", true);
          return {
            message: "Edit the monitor name in the Inspector.",
            status: "completed",
          };
        }
        const response = await runAuthoringMutationWithHistory(
          { ...context, sessionScopeKey },
          "Rename planar monitor",
          async ({ baseRevision }) => {
            const collection = baseRevision === null
              ? await context.api!.model.planarMonitors.list(requestOptions)
              : null;
            const current = await context.api!.model.planarMonitors.get(
              monitorId,
              requestOptions,
            );
            assertCurrentSessionScope(context);
            return context.api!.model.planarMonitors.patch(
              monitorId,
              {
                expected_scene_revision:
                  baseRevision ?? collection!.scene_revision,
                monitor: { ...current.monitor, name: newName.trim() },
              },
              requestOptions,
            );
          },
        );
        const obsoleteAfterWrite = obsoleteSessionResult(context);
        if (obsoleteAfterWrite) return obsoleteAfterWrite;
        revision = response.scene_revision;
      }
      context.resources?.invalidate(MODEL_PLANAR_MONITORS_PATH, revision);
    }
    return { status: "completed" };
  },
  scope: "viewport",
  shortcut: id === "field-map.open" ? "2" : undefined,
  title,
}));
