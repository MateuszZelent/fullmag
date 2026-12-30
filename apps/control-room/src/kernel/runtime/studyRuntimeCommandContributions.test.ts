import { describe, expect, it, vi } from "vitest";

import { analysisContextStore } from "@/kernel/analysis";

import {
  ANALYSIS_HYSTERESIS_BOOKMARKS_PATH,
  API_CONTRACT_VERSION_HEADER,
  DATA_FIELDS_PATH,
  DATA_FIELD_VECTOR_PATH,
  DATA_SCALARS_PATH,
  DIAGNOSTICS_ENGINE_LOG_PATH,
  DIAGNOSTICS_SOLVER_PROFILE_PATH,
  EXPECTED_API_CONTRACT_VERSION,
  MESHING_BUILDS_CURRENT_PATH,
  MESHING_SHARED_DOMAIN_MANIFEST_PATH,
  MODEL_GEOMETRY_VALIDATION_PATH,
  MODEL_READINESS_PATH,
  MODEL_SCENE_PATH,
  MODEL_STUDY_PATH,
  MODEL_REGION_DIAGNOSTICS_PATH,
  PERSISTENCE_CHECKPOINTS_PATH,
  PERSISTENCE_EXPORTS_PATH,
  PERSISTENCE_FIELD_STATE_EXPORTS_PATH,
  PERSISTENCE_FIELD_STATE_IMPORT_INSPECTIONS_PATH,
  PERSISTENCE_FIELD_STATE_IMPORTS_PATH,
  PERSISTENCE_IMPORTS_PATH,
  SESSIONS_PATH,
  SIMULATION_COMMANDS_PATH,
  SIMULATION_OBJECT_METRICS_PATH,
  SIMULATION_PREPARATION_PATH,
  SIMULATION_RUN_CURRENT_PATH,
  SIMULATION_SOLVER_ENERGIES_CURRENT_PATH,
  SIMULATION_SOLVER_STATUS_PATH,
  SIMULATION_STAGE_HYSTERESIS_EXECUTION_TREE_PATH,
  SIMULATION_STAGES_EXECUTION_PATH,
  VISUALIZATION_STATE_PATH,
} from "../api/apiPaths";
import { ControlRoomApi, ControlRoomApiError } from "../api/ControlRoomApi";
import { PendingFormRegistry } from "../authoring/PendingFormRegistry";
import { ObjectEditSessionController } from "../authoring/object-edit/ObjectEditSessionController";
import type { GeometryObjectDraft } from "../authoring/object-edit/objectEditTypes";
import type { CommandQueueStatusResource } from "../api/apiTypes";
import { CommandFeedbackController } from "../commands/CommandFeedbackController";
import { CommandRegistry } from "../commands/CommandRegistry";
import { EventBus } from "../events/EventBus";
import type { KernelEventMap } from "../events/eventTypes";
import { LayoutController } from "../layout/LayoutController";
import { analyzeSessionTabs } from "../layout/analyzeSessionTabs";
import { homeView } from "../layout/homeView";
import { instanceTabs } from "../layout/instanceTabs";
import { resetLocalViewStateForTests } from "../layout/localViewState";
import { sessionPreviewSelection } from "../layout/sessionPreviewSelection";
import {
  clearPendingTabSessionReplacement,
  consumePendingTabSessionReplacement,
} from "../layout/tabRoutes";
import { AuthoringHistoryController } from "../authoring/AuthoringHistoryController";
import { microLabModule } from "../remote/microLabModule";
import { remoteBackends } from "../remote/remoteBackends";
import { ResourceInvalidationController } from "../resources/ResourceInvalidationController";
import { SelectionController } from "../selection/SelectionController";
import { SESSION_STATUS_RESOURCE_KEY } from "../resources/useSessionStatus";
import { activeLaneCapabilityFixture } from "../resources/activeLaneCapabilityFixture.testSupport";
import {
  resolveViewport3DActiveQuantityId,
  resolveViewport3DPrimaryFieldQuery,
  resolveViewport3DSelectedSnapshotId,
  resolveViewport3DSelectedSnapshotQuery,
} from "@/modules/viewport-3d/hooks/useViewport3DSceneModel";
import {
  resolveViewport3DFieldVectorResourceKey,
} from "@/modules/viewport-3d/viewport3dResources";

import { setStageInitialStateChoice } from "./studyStageInitialState";

import {
  requiresExplicitMesh,
  STUDY_RUNTIME_COMMANDS,
} from "./studyRuntimeCommandContributions";


function registryWithStudyRuntimeCommands(): CommandRegistry {
  const registry = new CommandRegistry();
  registry.attach(new EventBus<KernelEventMap>());
  for (const command of STUDY_RUNTIME_COMMANDS) {
    registry.register(command);
  }
  return registry;
}

function expectPendingAcceptedRuntimeCommand(
  result: unknown,
  message: string,
  commandId: string,
): void {
  expect(result).toEqual({
    clientIntentId: expect.stringMatching(/^study:[a-z_]+:\d+:/),
    clientIntentKind: expect.any(String),
    commandId,
    message,
    observation: "waiting",
    status: "pending",
  });
}

function objectSelection(objectId = "body") {
  return {
    get: () => ({
      kind: "object.root",
      label: objectId,
      moduleSource: "explorer",
      nodeId: `object:${objectId}`,
      objectId,
      ref: {
        kind: "object.root",
        nodeId: `object:${objectId}`,
        objectId,
        type: "scene-object",
        visualizationTargetId: `object:${objectId}`,
      },
    }),
  };
}

function hysteresisCommandPoint() {
  return {
    branch_id: "descending",
    branch_ids: ["descending"],
    branch_index: 0,
    field_value_mT: 25,
    m_avg: [0.1, 0.2, 0.8],
    m_ip: 0.1,
    m_oop: 0.7,
    m_parallel: 0.8,
    minor_loop_id: null,
    parent_branch_id: null,
    point_id: 4,
    protocol_role: "descending",
    recoil_start_point_id: null,
    reversal_index: null,
    run_status: "completed",
    settle_status: "converged",
    snapshot_id: "hysteresis_point_005",
    snapshot_resource_ref: `${DATA_FIELD_VECTOR_PATH.replace("{quantity_id}", "m")}?snapshot_id=hysteresis_point_005`,
    status: "completed",
  };
}

function airboxSelection() {
  return {
    get: () => ({
      kind: "airbox.root",
      label: "Airbox",
      moduleSource: "explorer",
      nodeId: "airbox",
      objectId: null,
      ref: {
        kind: "airbox.root",
        nodeId: "airbox",
        type: "airbox",
      },
    }),
  };
}

function studyStageSelection(stageIndex = 1, stageId = "run-2") {
  return {
    get: () => ({
      kind: "study.stage.run",
      label: "Run 2",
      moduleSource: "explorer",
      nodeId: `model:study:stages:stage:${stageId}`,
      objectId: null,
      ref: {
        kind: "study.stage.run",
        nodeId: `model:study:stages:stage:${stageId}`,
        stageId,
        stageIndex,
        type: "study-stage",
      },
    }),
  };
}

function selectionController() {
  return new SelectionController(new EventBus<KernelEventMap>());
}

function runtimeResourceData({
  activeStageIndex = null,
  activeLaneOperations = {
    "study.relaxation": {
      state: "supported",
      reason: "Relaxation is supported.",
      requires: [],
    },
    "study.time_integration": {
      state: "supported",
      reason: "Time integration is supported.",
      requires: [],
    },
    "study.eigenmodes": {
      state: "supported",
      reason: "Eigenmodes are supported.",
      requires: [],
    },
    "study.frequency_response": {
      state: "supported",
      reason: "Frequency response is supported.",
      requires: [],
    },
    "study.fft": {
      state: "supported",
      reason: "FFT is supported.",
      requires: [],
    },
  },
  binaryFields = true,
  commands = null,
  commandCount = 0,
  commandsRevision = commandCount,
  discretization = "fdm",
  eigenModes = false,
  explicitTopology = false,
  geometryValidation = { diagnostics: [] },
  regionDiagnostics = { diagnostics: [], scene_revision: 0 },
  meshBuildCurrent = null,
  meshBuildStatus = "idle",
  meshPipelineStatus = null,
  meshSourceSceneRevision = null,
  meshRevision = 0,
  modelReadinessBlocker = null,
  runtimeState = "idle",
  runtimeControls = null,
  regionCoefficientsRevision,
  regionInitialStateRevision,
  regionMembershipRevision,
  regionTopologyRevision,
  sceneRevision = 3,
  solverProfile = null,
  stageRevision = 7,
}: {
  activeStageIndex?: number | null;
  activeLaneOperations?: Record<
    string,
    { reason: string; requires: string[]; state: string }
  >;
  binaryFields?: boolean;
  commands?: Array<{
    command_id?: string;
    kind: string;
    reason?: string;
    status: string;
  }> | null;
  commandCount?: number;
  commandsRevision?: number;
  discretization?: string;
  eigenModes?: boolean;
  explicitTopology?: boolean;
  geometryValidation?: unknown;
  regionDiagnostics?: unknown;
  meshBuildCurrent?: unknown;
  meshBuildStatus?: string;
  meshPipelineStatus?: Array<{
    id: string;
    label?: string;
    status: string;
  }> | null;
  meshRevision?: number;
  meshSourceSceneRevision?: number | null;
  modelReadinessBlocker?: string | null;
  runtimeState?: string;
  runtimeControls?: Array<{
    enabled: boolean;
    kind: string;
    reason?: string | null;
  }> | null;
  regionCoefficientsRevision?: number;
  regionInitialStateRevision?: number;
  regionMembershipRevision?: number;
  regionTopologyRevision?: number;
  sceneRevision?: number | null;
  solverProfile?: unknown;
  stageRevision?: number;
} = {}): Record<string, unknown> {
  return {
    [DIAGNOSTICS_SOLVER_PROFILE_PATH]: solverProfile,
    [MESHING_BUILDS_CURRENT_PATH]:
      meshBuildCurrent ??
      (meshPipelineStatus
        ? { mesh_pipeline_status: meshPipelineStatus }
        : { status: meshBuildStatus }),
    [MESHING_SHARED_DOMAIN_MANIFEST_PATH]:
      meshRevision > 0
        ? {
            revision: meshRevision,
            source_scene_revision: meshSourceSceneRevision ?? sceneRevision,
          }
        : null,
    [MODEL_GEOMETRY_VALIDATION_PATH]: geometryValidation,
    [MODEL_READINESS_PATH]: {
      blockers: modelReadinessBlocker ? [modelReadinessBlocker] : [],
      checks: [],
      ready_to_export: modelReadinessBlocker == null,
      ready_to_run: modelReadinessBlocker == null,
      scene_revision: sceneRevision ?? 0,
    },
    [MODEL_REGION_DIAGNOSTICS_PATH]: regionDiagnostics,
    [SESSION_STATUS_RESOURCE_KEY]: {
      capabilities: {
        active_lane: {
          ...activeLaneCapabilityFixture(),
          operations: activeLaneOperations,
          authored: { ...activeLaneCapabilityFixture().authored, backend: discretization, discretization },
          resolved: {
            backend: discretization,
            device: "cpu",
            discretization,
            mode: "strict",
            precision: "double",
          },
        },
        algorithms_available: [],
        binary_fields: binaryFields,
        cell_fields: true,
        eigen_modes: eigenModes,
        explicit_topology: explicitTopology,
        gpu_telemetry: true,
        node_fields: explicitTopology,
        preview_2d: true,
        preview_3d: true,
        scalar_history: true,
        structured_grid: !explicitTopology,
      },
      domain: {
        cell_count: 1,
        discretization,
        generation_id: 1,
      },
      resources: {
        commands_revision: commandsRevision,
        mesh_revision: meshRevision,
        ...(regionCoefficientsRevision === undefined
          ? {}
          : { region_coefficients_revision: regionCoefficientsRevision }),
        ...(regionInitialStateRevision === undefined
          ? {}
          : { region_initial_state_revision: regionInitialStateRevision }),
        ...(regionMembershipRevision === undefined
          ? {}
          : { region_membership_revision: regionMembershipRevision }),
        ...(regionTopologyRevision === undefined
          ? {}
          : { region_topology_revision: regionTopologyRevision }),
        scene_revision: sceneRevision,
      },
    },
    [SIMULATION_COMMANDS_PATH]: {
      accepted_count: 0,
      can_accept_commands: true,
      commands:
        commands ??
        Array.from({ length: commandCount }, (_, index) => ({
          command_id: `cmd-${index}`,
          kind: "solve",
          status: "completed",
        })),
      completed_count: 0,
      dispatched_count: 0,
      failed_count: 0,
      pending_count: 0,
      rejected_count: 0,
      revision: 1,
      running_count: 0,
      runtime_controls: runtimeControls ?? [],
    },
    [SIMULATION_SOLVER_STATUS_PATH]: { runtime_state: runtimeState },
    [SIMULATION_STAGES_EXECUTION_PATH]: {
      active_stage_index: activeStageIndex,
      revision: stageRevision,
      runtime_state: runtimeState,
      stages:
        activeStageIndex == null
          ? []
          : [
              { stage_id: "stage-000" },
              { stage_id: "stage-001" },
              { stage_id: "stage-002" },
            ],
    },
  };
}

describe("study runtime command contributions", () => {
  it.each(["run", "relax"] as const)("executes only the clicked authored %s stage", async (kind) => {
    const registry = registryWithStudyRuntimeCommands();
    const submit = vi.fn(async (_command: unknown) => ({
      accepted: true,
      command_id: "cmd-stage",
    }));
    const selection = selectionController();
    selection.set(studyStageSelection(0, "another-stage").get() as never, "explorer");
    const resources = runtimeResourceData({ sceneRevision: 9, meshRevision: 4 });
    const status = resources[SESSION_STATUS_RESOURCE_KEY] as { resources: object };
    const context = {
      api: { commands: { submit } } as never,
      input: { stageId: "clicked-stage" },
      resourceData: {
        ...resources,
        [SESSION_STATUS_RESOURCE_KEY]: {
          ...status,
          resources: { ...status.resources, domain_generation_id: "grid-a" },
        },
        [MODEL_SCENE_PATH]: {
          scene_revision: 9,
          study: {
            study_pipeline: { version: "study_pipeline.v2", nodes: [
              { node_kind: "group", id: "batch", children: [
                { node_kind: "primitive", id: "clicked-stage", stage_kind: kind },
              ] },
            ] },
          },
        },
      },
      selection,
      source: "explorer" as const,
    };

    expect(registry.isEnabled("study.execute-stage", context)).toBe(true);
    expectPendingAcceptedRuntimeCommand(
      await registry.execute("study.execute-stage", context),
      "Stage compute command accepted.",
      "cmd-stage",
    );
    expect(submit).toHaveBeenCalledTimes(1);
    expect(submit.mock.calls[0][0]).toMatchObject({
      kind,
      initial_state: { kind: "default_for_target" },
      precondition: { scene_revision: 9, mesh_revision: 4, domain_generation_id: "grid-a" },
      target: { kind: "stage_id", stage_id: "clicked-stage" },
    });
    expect(submit.mock.calls[0][0]).not.toHaveProperty("until_seconds");
    expect(selection.get()?.ref).toMatchObject({ stageId: "another-stage" });
  });

  it("uses the exact prepared publication and rejects its replacement before submission", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const submit = vi.fn(async () => ({ accepted: true, command_id: "cmd-stage" }));
    const api = { commands: { submit } } as unknown as ControlRoomApi;
    const sessionScopeKey = "session=A&epoch=A%401&request_scope_epoch=api%3A1";
    const choice = { kind: "prepared", scene_revision: 9, initial_state_revision: 7, publication_id: "preview-a" } as const;
    const base = runtimeResourceData({ sceneRevision: 9, meshRevision: 4 });
    const resources = (publicationId: string) => ({
      ...base,
      [MODEL_SCENE_PATH]: {
        revision: 9,
        study: { stages: [{ kind: "relax", stage_id: "clicked-stage" }] },
      },
      [MODEL_READINESS_PATH]: {
        ...(base[MODEL_READINESS_PATH] as object),
        prepared_initial_state: {
          ...choice, publication_id: publicationId, observation_frame_id: "frame-a",
          domain_generation_id: "domain-a", values_sha256: "a".repeat(64),
        },
      },
    });
    const context = {
      api, input: { stageId: "clicked-stage" }, sessionScopeKey, source: "explorer" as const,
      resourceData: resources("preview-a"),
    };
    setStageInitialStateChoice(api, sessionScopeKey, "clicked-stage", 9, choice);

    await expect(registry.execute("study.execute-stage", context)).resolves.toMatchObject({ status: "pending" });
    expect(submit).toHaveBeenCalledWith(expect.objectContaining({
      initial_state: { kind: "authored_initial_state", source: choice },
      target: { kind: "stage_id", stage_id: "clicked-stage" },
    }), expect.anything());

    const replaced = { ...context, resourceData: resources("preview-b") };
    expect(registry.isEnabled("study.execute-stage", replaced)).toBe(false);
    await expect(registry.execute("study.execute-stage", replaced)).resolves.toMatchObject({ status: "failed" });
    expect(submit).toHaveBeenCalledOnce();
  });

  it("uses the selected artifact for the clicked stage and rejects a stale source pin", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const submit = vi.fn(async () => ({ accepted: true, command_id: "cmd-stage" }));
    const api = { commands: { submit } } as unknown as ControlRoomApi;
    const sessionScopeKey = "session=A&epoch=A%401&request_scope_epoch=api%3A1";
    const initialState = {
      kind: "stage_result", run_id: "relax-a", step_id: "step-a", case_id: "nominal",
      artifact_id: "state-a", content_sha256: "a".repeat(64),
    } as const;
    const resources = (sceneRevision: number) => ({
      ...runtimeResourceData({ sceneRevision, meshRevision: 4 }),
      [MODEL_SCENE_PATH]: {
        revision: sceneRevision,
        study: { stages: [{ kind: "relax", stage_id: "clicked-stage" }] },
      },
    });
    const context = {
      api, input: { stageId: "clicked-stage" }, sessionScopeKey, source: "explorer" as const,
      resourceData: resources(9),
    };
    setStageInitialStateChoice(api, sessionScopeKey, "clicked-stage", 9, initialState);

    await expect(registry.execute("study.execute-stage", context)).resolves.toMatchObject({ status: "pending" });
    expect(submit).toHaveBeenCalledWith(
      expect.objectContaining({ initial_state: initialState, target: { kind: "stage_id", stage_id: "clicked-stage" } }),
      expect.anything(),
    );

    const newer = { ...context, resourceData: resources(10) };
    expect(registry.isEnabled("study.execute-stage", newer)).toBe(false);
    await expect(registry.execute("study.execute-stage", newer)).resolves.toMatchObject({ status: "failed" });
    expect(submit).toHaveBeenCalledOnce();

    await expect(registry.execute("study.execute-stage", newer, {
      stageId: "clicked-stage", initialState: { kind: "authored_study" },
    })).resolves.toMatchObject({ status: "pending" });
    expect(submit).toHaveBeenLastCalledWith(expect.objectContaining({
      initial_state: { kind: "authored_initial_state", source: { kind: "study", scene_revision: 10 } },
    }), expect.anything());
  });

  it.each([
    ["scene revision", { scene_revision: 10 }, "previous-run"],
    ["mesh revision", { mesh_revision: 5 }, "previous-run"],
    ["domain generation", { domain_generation_id: "grid-b" }, "previous-run"],
    ["region initial state revision", { region_initial_state_revision: 19 }, "previous-run"],
    ["current run", {}, "other-run"],
    ["current run", {}, null],
  ] as const)("stops a stage start when the %s changes during refresh", async (field, changed, runId) => {
    const registry = registryWithStudyRuntimeCommands();
    const resources = runtimeResourceData({
      sceneRevision: 9, meshRevision: 4, regionInitialStateRevision: 18,
    });
    const original = {
      ...(resources[SESSION_STATUS_RESOURCE_KEY] as object),
      run: { run_id: "previous-run" },
      resources: { scene_revision: 9, mesh_revision: 4, domain_generation_id: "grid-a", region_initial_state_revision: 18 },
    };
    const submit = vi.fn(async () => ({ accepted: true, command_id: "unexpected" }));

    const result = await registry.execute("study.execute-stage", {
      api: {
        commands: { submit },
        sessions: { current: { status: vi.fn(async () => ({
          ...original,
          resources: { ...original.resources, ...changed },
          run: runId ? { run_id: runId } : null,
        })) } },
      } as never,
      input: { stageId: "relax-b" },
      resourceData: {
        ...resources,
        [SESSION_STATUS_RESOURCE_KEY]: original,
        [MODEL_SCENE_PATH]: {
          scene_revision: 9,
          study: { stages: [{ kind: "relax", stage_id: "relax-b" }] },
        },
      },
      source: "explorer",
    });

    expect(result).toEqual({ status: "failed", message: expect.stringContaining(field) });
    expect(submit).not.toHaveBeenCalled();
  });

  it.each([
    ["run", true, 0],
    ["run", false, 0],
    ["relax", true, 0],
    ["relax", false, 0],
    ["run", true, 500],
    ["relax", true, 500],
    ["relax", false, 503],
    ["solve", true, 408],
    ["solve", false, 408],
    ["run", false, 408],
    ["relax", true, 408],
  ] as const)("reconciles a lost %s submission response without sending the command again (record found: %s, HTTP status: %s)", async (kind, published, status) => {
    const registry = registryWithStudyRuntimeCommands();
    const sessionScopeKey = "session=A&epoch=A%401&request_scope_epoch=api%3A1";
    const bus = new EventBus<KernelEventMap>();
    const observe = vi.fn();
    bus.on("study:compute-observation", observe);
    let entry: { client_intent_id: string; command_id: string; kind: string } | undefined;
    const submit = vi.fn(async (request: { client_intent_id: string; kind: string }) => {
      expect(observe).toHaveBeenCalledWith({
        clientIntentId: request.client_intent_id, kind, sessionScopeKey, state: "started",
      });
      if (published) {
        entry = {
          client_intent_id: request.client_intent_id,
          command_id: "accepted-stage",
          kind: request.kind,
        };
      }
      if (status === 408) {
        throw new ControlRoomApiError("Fullmag API request timed out", 408, "request-a", "REQUEST_TIMEOUT");
      }
      throw status === 0
        ? new ControlRoomApiError("Connection lost", 0, null, "API_UNAVAILABLE")
        : new ControlRoomApiError("Response publication failed", status, "request-a", "INTERNAL_ERROR");
    });
    const list = vi.fn(async () => ({ commands: entry ? [entry] : [] }));
    const detail = vi.fn(async () => entry);

    const wholeStudy = kind === "solve";
    const result = await registry.execute(wholeStudy ? "study.run" : "study.execute-stage", {
      api: { commands: { submit, list, detail } } as never,
      bus,
      input: wholeStudy ? undefined : { stageId: "chosen-stage" },
      resourceData: {
        ...runtimeResourceData({ sceneRevision: 9, meshRevision: 4 }),
        [MODEL_SCENE_PATH]: {
          scene_revision: 9,
          study: { stages: [{ kind: wholeStudy ? "relax" : kind, stage_id: "chosen-stage" }] },
        },
      },
      sessionScopeKey,
      source: wholeStudy ? "ribbon" : "explorer",
    });

    expect(submit).toHaveBeenCalledTimes(1);
    expect(observe).toHaveBeenCalledOnce();
    expect(list).toHaveBeenCalledOnce();
    expect(result).toMatchObject({
      clientIntentId: submit.mock.calls[0][0].client_intent_id,
      clientIntentKind: kind,
      observation: published ? "waiting" : "publication-unconfirmed",
      status: "pending",
    });
    if (published) {
      expect(detail).toHaveBeenCalledWith("accepted-stage", { sessionScopeKey });
      expect(result.commandId).toBe("accepted-stage");
    } else {
      expect(detail).not.toHaveBeenCalled();
      expect(result.commandId).toBeUndefined();
    }
  });

  it.each([
    [409, "command_current_run_changed"],
    [408, "command_precondition_expired"],
    [503, "accepted_preparation_pending"],
    [503, "accepted_execution_store_unavailable"],
    [503, "accepted_held_supersession_pending"],
  ] as const)("keeps a definitive admission response (%s, %s) separate from a lost Compute response", async (status, code) => {
    const registry = registryWithStudyRuntimeCommands();
    const submit = vi.fn(async () => {
      throw new ControlRoomApiError("Compute is not ready.", status, "request-a", code);
    });
    const list = vi.fn(async () => ({ commands: [] }));
    const detail = vi.fn();
    const bus = new EventBus<KernelEventMap>();
    const observe = vi.fn();
    bus.on("study:compute-observation", observe);
    const result = await registry.execute("study.execute-stage", {
      api: { commands: { submit, list, detail } } as never,
      bus,
      input: { stageId: "chosen-stage" },
      resourceData: {
        ...runtimeResourceData({ sceneRevision: 9, meshRevision: 4 }),
        [MODEL_SCENE_PATH]: {
          scene_revision: 9,
          study: { stages: [{ kind: "relax", stage_id: "chosen-stage" }] },
        },
      },
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
      source: "explorer",
    });

    expect(result).toEqual({ status: "failed", message: "Compute is not ready." });
    expect(observe.mock.calls.map(([event]) => event.state)).toEqual(["started", "rejected"]);
    expect(submit).toHaveBeenCalledOnce();
    expect(list).not.toHaveBeenCalled();
    expect(detail).not.toHaveBeenCalled();
  });

  it("reports a later stage failure after an Inspector submission times out", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    registry.attach(bus);
    const sessionScopeKey = "session=A&epoch=A%401&request_scope_epoch=api%3A1";
    const controller = new CommandFeedbackController(bus, {
      getSessionScopeKey: () => sessionScopeKey,
      subscribeSessionScope: () => vi.fn(),
    });
    const submit = vi.fn(async () => {
      throw new ControlRoomApiError("Fullmag API request timed out", 408, "request-a", "REQUEST_TIMEOUT");
    });

    try {
      const result = await registry.execute("study.execute-stage", {
        api: { commands: { submit, list: async () => ({ commands: [] }), detail: vi.fn() } } as never,
        bus,
        feedback: "foreground",
        input: { stageId: "chosen-stage" },
        resourceData: {
          ...runtimeResourceData({ sceneRevision: 9, meshRevision: 4 }),
          [MODEL_SCENE_PATH]: {
            scene_revision: 9,
            study: { stages: [{ kind: "relax", stage_id: "chosen-stage" }] },
          },
        },
        sessionScopeKey,
        source: "inspector",
      });
      expect(result.status).toBe("pending");
      expect(controller.getSnapshot()).toMatchObject([
        { status: "pending", clientIntentId: result.clientIntentId },
      ]);
      controller.observeCommandQueue({
        commands: [{
          client_intent_id: result.clientIntentId,
          command_id: "delayed-relax",
          kind: "relax",
          status: "failed",
          error: "Relaxation stopped.",
        }],
      } as CommandQueueStatusResource, sessionScopeKey);
      expect(controller.getSnapshot()).toMatchObject([
        { status: "failed", message: "Relaxation stopped." },
      ]);
      expect(submit).toHaveBeenCalledOnce();
    } finally {
      controller.dispose();
    }
  });

  it("retains the submitted intent when the pinned API instance changes", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const observe = vi.fn();
    bus.on("study:compute-observation", observe);
    const submit = vi.fn(async () => {
      throw new ControlRoomApiError("API instance changed; reopen Fullmag", 409, "request-a", "API_INSTANCE_MISMATCH");
    });
    const list = vi.fn(async () => ({ commands: [] }));
    const result = await registry.execute("study.execute-stage", {
      api: { commands: { submit, list } } as never,
      bus,
      input: { stageId: "chosen-stage" },
      resourceData: {
        ...runtimeResourceData({ sceneRevision: 9, meshRevision: 4 }),
        [MODEL_SCENE_PATH]: {
          scene_revision: 9,
          study: { stages: [{ kind: "relax", stage_id: "chosen-stage" }] },
        },
      },
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
      source: "explorer",
    });
    expect(result).toEqual({ status: "failed", message: "API instance changed; reopen Fullmag" });
    expect(observe.mock.calls.map(([event]) => event.state)).toEqual(["started"]);
    expect(submit).toHaveBeenCalledOnce();
    expect(list).not.toHaveBeenCalled();
  });

  it("waits for the displayed scene before starting the whole Study", () => {
    const registry = registryWithStudyRuntimeCommands();
    const context = {
      api: {} as never,
      resourceData: {
        ...runtimeResourceData({ sceneRevision: 10 }),
        [MODEL_SCENE_PATH]: { scene_revision: 9, study: { stages: [] } },
      },
      source: "explorer" as const,
    };

    expect(registry.isEnabled("study.run", context)).toBe(false);
    expect(registry.get("study.run")?.disabledReason?.(context)).toContain("displayed Study");
  });

  it.each(["study.run", "study.execute-stage"] as const)(
    "blocks %s while another Inspector draft is dirty without applying it",
    async (id) => {
      const registry = registryWithStudyRuntimeCommands();
      const pendingForms = new PendingFormRegistry();
      const apply = vi.fn(async () => true);
      const reset = vi.fn();
      const dirtyForm = { apply, applying: false, dirty: true, mode: "staged", reset, valid: true } as const;
      pendingForms.register(Symbol("material"), dirtyForm);
      pendingForms.register(Symbol("active-clean-form"), { ...dirtyForm, dirty: false });
      const submit = vi.fn();
      const context = {
        api: { commands: { submit } } as never,
        input: { stageId: "chosen-stage" },
        pendingForms,
        resourceData: {
          ...runtimeResourceData({ sceneRevision: 9, meshRevision: 4 }),
          [MODEL_SCENE_PATH]: {
            scene_revision: 9,
            study: { stages: [{ kind: "relax", stage_id: "chosen-stage" }] },
          },
        },
        source: "explorer" as const,
      };

      expect(registry.isEnabled(id, context)).toBe(false);
      expect(await registry.execute(id, context)).toMatchObject({
        message: expect.stringContaining("Apply or discard"),
        status: "failed",
      });
      expect(apply).not.toHaveBeenCalled();
      expect(reset).not.toHaveBeenCalled();
      expect(submit).not.toHaveBeenCalled();
    },
  );

  it("blocks Compute only for geometry writes in the current session", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const objectEditSession = new ObjectEditSessionController<GeometryObjectDraft>();
    const sessionScopeKey = "session=A&epoch=A%401&request_scope_epoch=api%3A1";
    objectEditSession.beginSceneMutation("another-session", "other-object");
    const submit = vi.fn();
    const context = {
      api: { commands: { submit } } as never,
      objectEditSession,
      resourceData: runtimeResourceData(),
      sessionScopeKey,
      source: "ribbon" as const,
    };

    expect(registry.isEnabled("study.run", context)).toBe(true);
    objectEditSession.beginSceneMutation(sessionScopeKey, "object");
    expect(await registry.execute("study.run", context)).toMatchObject({
      message: expect.stringContaining("pending geometry change"),
      status: "failed",
    });
    expect(submit).not.toHaveBeenCalled();
  });

  it("does not block Compute while a live viewport preference is being saved", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const pendingForms = new PendingFormRegistry();
    pendingForms.register(Symbol("visualization"), {
      apply: () => true,
      applying: true,
      dirty: true,
      mode: "liveViewport",
      reset: () => undefined,
      valid: true,
    });
    const submit = vi.fn(async () => ({
      accepted: true,
      command_id: "cmd-solve",
      error: null,
    }));
    const context = {
      api: { commands: { submit } } as never,
      pendingForms,
      resourceData: runtimeResourceData(),
      source: "ribbon" as const,
    };

    expect(registry.isEnabled("study.run", context)).toBe(true);
    expectPendingAcceptedRuntimeCommand(
      await registry.execute("study.run", context),
      "Study compute command accepted.",
      "cmd-solve",
    );
    expect(submit).toHaveBeenCalledOnce();
  });

  it("continues to block Compute while a staged Inspector save is applying", () => {
    const registry = registryWithStudyRuntimeCommands();
    const pendingForms = new PendingFormRegistry();
    pendingForms.register(Symbol("authoring"), {
      apply: () => true,
      applying: true,
      dirty: false,
      mode: "staged",
      reset: () => undefined,
      valid: true,
    });
    const context = {
      api: {} as never,
      pendingForms,
      resourceData: runtimeResourceData(),
      source: "ribbon" as const,
    };

    expect(registry.isEnabled("study.run", context)).toBe(false);
    expect(registry.get("study.run")?.disabledReason?.(context)).toBe(
      "Wait for the Inspector save to finish before starting Compute.",
    );
  });

  it("rechecks Inspector edits after refreshing Compute preconditions", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const pendingForms = new PendingFormRegistry();
    const owner = Symbol("texture");
    const submit = vi.fn();
    const status = vi.fn(async () => {
      pendingForms.register(owner, {
        apply: async () => false, applying: false, dirty: true, mode: "staged",
        reset: () => undefined, valid: true,
      });
      return runtimeResourceData()[SESSION_STATUS_RESOURCE_KEY];
    });

    const result = await registry.execute("study.run", {
      api: { commands: { submit }, sessions: { current: { status } } } as never,
      pendingForms,
      resourceData: runtimeResourceData(),
      source: "ribbon",
    });

    expect(status).toHaveBeenCalledOnce();
    expect(result).toMatchObject({ message: expect.stringContaining("Apply or discard"), status: "failed" });
    expect(pendingForms.getTransitionSnapshot().dirtyOwnerCount).toBe(1);
    expect(submit).not.toHaveBeenCalled();
  });

  it("honors ready terminal fields when the workspace is awaiting its next command", () => {
    const registry = registryWithStudyRuntimeCommands();
    const resources = runtimeResourceData({
      discretization: "fem",
      explicitTopology: true,
      meshRevision: 0,
      runtimeState: "awaiting_command",
      runtimeControls: [{ kind: "compute_fields", enabled: true }],
    });
    const resourceData = {
      ...resources,
      [SESSION_STATUS_RESOURCE_KEY]: {
        ...(resources[SESSION_STATUS_RESOURCE_KEY] as object),
        run: { run_id: "finished-run" },
      },
      [SIMULATION_STAGES_EXECUTION_PATH]: {
        run_id: "finished-run",
        runtime_state: "completed",
      },
    };
    expect(registry.isEnabled("study.compute-fields", {
      api: {} as never,
      resourceData,
      source: "explorer",
    })).toBe(true);
  });

  it("rejects skipping a clicked stage while another stage is active", () => {
    const registry = registryWithStudyRuntimeCommands();
    const context = {
      api: {} as never,
      input: { stageId: "stage-000" },
      resourceData: runtimeResourceData({ activeStageIndex: 1, runtimeState: "running" }),
      source: "explorer" as const,
    };
    expect(registry.isEnabled("study.skip", context)).toBe(false);
    expect(registry.get("study.skip")?.disabledReason?.(context))
      .toBe("Only the clicked active stage can be skipped.");
    expect(registry.isEnabled("study.skip", {
      ...context,
      input: { stageId: "stage-001" },
    })).toBe(true);
  });

  it("removes the clicked flat stage and keeps another stage selected", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const before = {
      scene_revision: 3,
      study: { stages: [
        { kind: "relax", stage_id: "clicked" },
        { kind: "run", stage_id: "selected" },
      ] },
    };
    const after = { scene_revision: 4, study: { stages: [before.study.stages[1]] } };
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const commitTransaction = vi.fn(async () => ({ scene_revision: 4 }));
    const api = {
      model: { scene: vi.fn().mockResolvedValueOnce(before).mockResolvedValueOnce(after), commitTransaction },
    };
    const history = new AuthoringHistoryController(api as never, resources);
    const selection = selectionController();
    selection.set(studyStageSelection(1, "selected").get() as never, "explorer");
    expect(await registry.execute("study.remove-selected-stage", {
      api: api as never,
      authoringHistory: history,
      input: { stageId: "clicked" },
      resourceData: { [MODEL_SCENE_PATH]: before },
      resources,
      selection,
      source: "explorer",
    })).toMatchObject({ status: "completed" });
    expect(commitTransaction).toHaveBeenCalledWith({
      base_revision: 3,
      kind: "merge_patch",
      merge_patch: { study: after.study },
    }, undefined);
    expect(selection.get()?.ref).toMatchObject({ stageId: "selected" });
  });

  it("uses active lane ahead of explicit-topology compatibility flags", () => {
    const activeFdm = {
      capabilities: {
        explicit_topology: true,
        active_lane: {
          ...activeLaneCapabilityFixture(),
          resolved: { discretization: "fdm" },
        },
      },
      domain: { discretization: "fem" },
    } as never;
    const unresolved = {
      capabilities: { explicit_topology: true, active_lane: null },
      domain: { discretization: "fem" },
    } as never;
    const legacy = {
      capabilities: { explicit_topology: true },
      domain: { discretization: "fdm" },
    } as never;

    expect(requiresExplicitMesh(activeFdm)).toBe(false);
    expect(requiresExplicitMesh(unresolved)).toBe(false);
    expect(requiresExplicitMesh(legacy)).toBe(true);
  });

  it("selects Study root and stages nodes from local navigation commands", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const selection = selectionController();

    await expect(
      registry.execute("study.open-overview", {
        selection,
        source: "test",
      }),
    ).resolves.toMatchObject({ status: "completed" });
    expect(selection.get()).toMatchObject({
      kind: "study.root",
      label: "Study",
      nodeId: "model:study",
      ref: {
        kind: "study.root",
        nodeId: "model:study",
        type: "study",
      },
    });

    await expect(
      registry.execute("study.open-stages", {
        selection,
        source: "test",
      }),
    ).resolves.toMatchObject({ status: "completed" });
    expect(selection.get()).toMatchObject({
      kind: "study.stages",
      label: "Stages",
      nodeId: "model:study:stages",
      ref: {
        kind: "study.stages",
        nodeId: "model:study:stages",
        type: "study",
      },
    });
  });

  it("adds relax stages with the Python default torque tolerance stored in A/m", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const scene = vi.fn(async () => ({ scene_revision: 3, study: { stages: [] } }));
    const commitTransaction = vi.fn(async () => ({ scene_revision: 4 }));

    const result = await registry.execute("study.add-relax-stage", {
      api: {
        model: { scene, commitTransaction },
      } as never,
      resourceData: runtimeResourceData(),
      resources,
      source: "test",
    });

    expect(result).toEqual({
      message: "Relax stage added.",
      status: "completed",
    });
    const [[request]] = commitTransaction.mock.calls as unknown as [[
      { merge_patch?: { study?: { stages?: Array<Record<string, unknown>> } } },
    ]];
    const stage = request.merge_patch?.study?.stages?.[0];
    expect(stage).toMatchObject({
      kind: "relax",
      torque_tolerance_apm: expect.any(Number),
    });
    expect(stage).not.toHaveProperty("torque_tolerance");
    expect(stage).not.toHaveProperty("energy_tolerance_j");
    expect(stage).not.toHaveProperty("fixed_timestep");
    expect(stage).not.toHaveProperty("max_relaxation_time_s");
    expect(stage?.torque_tolerance_apm).toBeCloseTo(0.7957747154594767, 12);
    expect(stage).toMatchObject({
      adaptive_timestep: {
        atol: 1e-5,
        dt_initial: 5e-14,
        dt_max: 1e-11,
        dt_min: 1e-16,
        rtol: 0,
        tolerance_mode: "max_error",
      },
      algorithm: "llg_overdamped",
      integrator: "rk23",
      max_steps: "50000",
    });
  });

  it("equips relax quick-add with fixed timestep on FDM GPU/single lanes and adaptive RK23 on FEM", async () => {
    const registry = registryWithStudyRuntimeCommands();

    const femCommit = vi.fn(async () => ({ scene_revision: 4 }));
    await registry.execute("study.add-relax-stage", {
      api: {
        model: {
          scene: vi.fn(async () => ({
            scene_revision: 3,
            study: {
              requested_backend: "fem",
              requested_device: "cpu",
              requested_precision: "double",
              stages: [],
            },
          })),
          commitTransaction: femCommit,
        },
      } as never,
      resourceData: runtimeResourceData({ discretization: "fem" }),
      source: "test",
    });
    const femStage = (
      femCommit.mock.calls as unknown as [[
        { merge_patch?: { study?: { stages?: Array<Record<string, unknown>> } } },
      ]]
    )[0]?.[0]?.merge_patch?.study?.stages?.[0];
    expect(femStage).toMatchObject({
      adaptive_timestep: {
        atol: 1e-5,
        dt_initial: 5e-14,
        dt_max: 1e-11,
        dt_min: 1e-16,
        rtol: 0,
        tolerance_mode: "max_error",
      },
      algorithm: "llg_overdamped",
      integrator: "rk23",
    });
    expect(femStage).not.toHaveProperty("fixed_timestep");

    const fdmGpuCommit = vi.fn(async () => ({ scene_revision: 4 }));
    await registry.execute("study.add-relax-stage", {
      api: {
        model: {
          scene: vi.fn(async () => ({
            scene_revision: 3,
            study: {
              requested_backend: "fdm",
              requested_device: "gpu",
              requested_precision: "single",
              stages: [],
            },
          })),
          commitTransaction: fdmGpuCommit,
        },
      } as never,
      resourceData: runtimeResourceData({ discretization: "fdm" }),
      source: "test",
    });
    const fdmGpuStage = (
      fdmGpuCommit.mock.calls as unknown as [[
        { merge_patch?: { study?: { stages?: Array<Record<string, unknown>> } } },
      ]]
    )[0]?.[0]?.merge_patch?.study?.stages?.[0];
    expect(fdmGpuStage).toMatchObject({
      algorithm: "llg_overdamped",
      fixed_timestep: "5e-14",
      integrator: "rk23",
    });
    expect(fdmGpuStage).not.toHaveProperty("adaptive_timestep");
  });

  it("fails closed when a stage mutation cannot obtain the scene revision", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const commitTransaction = vi.fn();

    const result = await registry.execute("study.add-relax-stage", {
      api: {
        model: {
          scene: vi.fn(async () => ({ study: { stages: [] } })),
          commitTransaction,
        },
      } as never,
      resourceData: runtimeResourceData(),
      source: "test",
    });

    expect(result).toEqual({
      message: "Scene revision is unavailable; refresh the scene and retry.",
      status: "failed",
    });
    expect(commitTransaction).not.toHaveBeenCalled();
  });

  it("adds each authored study stage kind through command registry merge patches", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const scene = vi.fn(async () => ({
      scene_revision: 3,
      study: { stages: [{ kind: "relax", stage_id: "relax-1" }] },
    }));
    const commitTransaction = vi.fn(async () => ({ scene_revision: 5 }));

    const commands = [
      ["study.add-field-drive-stage", "add_field_drive"],
      ["study.add-table-autosave-stage", "table_autosave"],
      ["study.add-autosave-stage", "autosave"],
      ["study.add-fft-response-stage", "fft_response"],
      ["study.add-run-stage", "run"],
      ["study.add-hysteresis-stage", "hysteresis"],
      ["study.add-eigenmodes-stage", "eigenmodes"],
      ["study.add-frequency-response-stage", "frequency_response"],
      ["study.add-save-state-stage", "save_state"],
    ] as const;

    await Promise.all(
      commands.map(([commandId]) =>
        registry.execute(commandId, {
          api: {
            model: { scene, commitTransaction },
          } as never,
          resourceData: runtimeResourceData({
            discretization: "fem",
            eigenModes: true,
          }),
          resources,
          source: "test",
        }),
      ),
    );

    const calls = commitTransaction.mock.calls as unknown as Array<
      [{ merge_patch: { study: { stages: Array<Record<string, unknown>> } } }]
    >;
    for (const [index, [request]] of calls.entries()) {
      const expectedKind = commands[index]?.[1];
      const stage = request.merge_patch.study.stages[1];
      expect(stage).toMatchObject({
        kind: expectedKind,
        stage_id: `${expectedKind.replace(/_/g, "-")}-2`,
      });
      if (expectedKind === "run") {
        expect(stage).not.toHaveProperty("sampling");
        expect(stage).not.toHaveProperty("spin_wave_response");
        expect(stage).not.toHaveProperty("fixed_timestep");
      }
    }
    expect(resources.getRevision(MODEL_SCENE_PATH)).toBe(5);
    expect(resources.getRevision(MODEL_STUDY_PATH)).toBe(5);
    expect(resources.getRevision(SIMULATION_STAGES_EXECUTION_PATH)).toBe(5);
  });

  it("uses distinct active-lane operations for frequency-analysis stage authoring", () => {
    const registry = registryWithStudyRuntimeCommands();
    const context = {
      api: {} as never,
      resourceData: runtimeResourceData({
        discretization: "fem",
        eigenModes: true,
        activeLaneOperations: {
          "study.eigenmodes": {
            state: "semantic_only",
            reason: "Eigenmode authoring is semantic-only on this lane.",
            requires: ["planner:eigenmodes"],
          },
          "study.frequency_response": {
            state: "unsupported",
            reason: "Frequency response is unavailable on this lane.",
            requires: ["planner:frequency_response"],
          },
          "study.fft": {
            state: "supported",
            reason: "FFT is supported from available field quantities.",
            requires: ["field_quantity"],
          },
        },
      }),
      source: "test" as const,
    };

    expect(registry.isEnabled("study.add-eigenmodes-stage", context)).toBe(false);
    expect(
      registry.get("study.add-eigenmodes-stage")?.disabledReason?.(context),
    ).toBe("Eigenmode authoring is semantic-only on this lane.");
    expect(registry.isEnabled("study.add-frequency-response-stage", context)).toBe(false);
    expect(
      registry.get("study.add-frequency-response-stage")?.disabledReason?.(context),
    ).toBe("Frequency response is unavailable on this lane.");
    expect(registry.isEnabled("study.add-fft-response-stage", context)).toBe(true);
  });

  it("fails closed for frequency-analysis commands without active-lane status", () => {
    const registry = registryWithStudyRuntimeCommands();
    const context = {
      api: {} as never,
      resourceData: runtimeResourceData({
        discretization: "fem",
        activeLaneOperations: {},
      }),
      source: "test" as const,
    };

    expect(registry.isEnabled("study.add-eigenmodes-stage", context)).toBe(false);
    expect(
      registry.get("study.add-eigenmodes-stage")?.disabledReason?.(context),
    ).toBe("Active-lane capability snapshot is unavailable.");
  });

  it.each([
    ["study.add-relax-stage", "study.relaxation"],
    ["study.add-run-stage", "study.time_integration"],
  ])(
    "gates %s with the planner-owned %s operation",
    (commandId, operationId) => {
      const registry = registryWithStudyRuntimeCommands();
      const unsupported = {
        api: {} as never,
        resourceData: runtimeResourceData({
          activeLaneOperations: {
            [operationId]: {
              state: "unsupported",
              reason: `${operationId} is unavailable for this resolved lane.`,
              requires: ["planner:resolved_lane"],
            },
          },
        }),
        source: "test" as const,
      };
      const supported = {
        api: {} as never,
        resourceData: runtimeResourceData({
          activeLaneOperations: {
            [operationId]: {
              state: "supported",
              reason: `${operationId} is supported for this resolved lane.`,
              requires: ["planner:resolved_lane"],
            },
          },
        }),
        source: "test" as const,
      };

      expect(registry.isEnabled(commandId, unsupported), commandId).toBe(false);
      expect(registry.get(commandId)?.disabledReason?.(unsupported)).toBe(
        `${operationId} is unavailable for this resolved lane.`,
      );
      expect(registry.isEnabled(commandId, supported), commandId).toBe(true);
      expect(registry.get(commandId)?.disabledReason?.(supported)).toBeNull();
    },
  );

  it.each(["study.add-relax-stage", "study.add-run-stage"])(
    "fails closed for %s without its active-lane operation",
    (commandId) => {
      const registry = registryWithStudyRuntimeCommands();
      const context = {
        api: {} as never,
        resourceData: runtimeResourceData({ activeLaneOperations: {} }),
        source: "test" as const,
      };

      expect(registry.isEnabled(commandId, context), commandId).toBe(false);
      expect(registry.get(commandId)?.disabledReason?.(context)).toBe(
        "Active-lane capability snapshot is unavailable.",
      );
    },
  );

  it("adds hysteresis stage visibly by selecting the new stage and opening Study", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const layout = new LayoutController(bus);
    const selection = new SelectionController(bus);
    layout.setActiveTab("home");
    const before = {
      scene_revision: 3,
      study: { stages: [{ kind: "relax", stage_id: "relax-1" }] },
    };
    const after = {
      scene_revision: 5,
      study: {
        stages: [
          { kind: "relax", stage_id: "relax-1" },
          { kind: "hysteresis", stage_id: "hysteresis-2" },
        ],
      },
    };
    const scene = vi.fn()
      .mockResolvedValueOnce(before)
      .mockResolvedValueOnce(after);
    const commitTransaction = vi.fn(async () => ({ scene_revision: 5 }));
    const api = { model: { scene, commitTransaction } };
    const history = new AuthoringHistoryController(api as never, resources);
    const sessionScopeKey = "session=A&epoch=A%401&request_scope_epoch=api%3A1";

    const result = await registry.execute("study.add-hysteresis-stage", {
      api: api as never,
      authoringHistory: history,
      layout,
      resources,
      selection,
      sessionScopeKey,
      source: "test",
    });

    expect(result).toEqual({
      message: "Hysteresis stage added.",
      status: "completed",
    });
    const [[request]] = commitTransaction.mock.calls as unknown as [[
      { merge_patch: { study: { stages: Array<Record<string, unknown>> } } },
    ]];
    const stage = request.merge_patch.study.stages[1];
    expect(stage).toMatchObject({
      branch_mode: "major_loop",
      field_max_mT: 100,
      field_min_mT: -100,
      field_step_mT: 10,
      kind: "hysteresis",
      orientation: { kind: "preset", preset_name: "oop_positive" },
      settle_pipeline: {
        kind: "sequence",
        steps: [
          {
            kind: "relax",
            method: "llg_overdamped",
          },
        ],
      },
      stage_id: "hysteresis-2",
    });
    expect(stage).not.toHaveProperty("start_field");
    expect(stage).not.toHaveProperty("field_steps");
    expect(layout.get().activeModuleTab).toBe("study");
    expect(layout.get().panelVisible.right).toBe(true);
    expect(selection.get()).toMatchObject({
      kind: "study.stage.hysteresis",
      label: "hysteresis stage",
      nodeId: "model:study:stages:stage:hysteresis-2",
      ref: {
        kind: "study.stage.hysteresis",
        stageId: "hysteresis-2",
        stageIndex: 1,
        type: "study-stage",
      },
    });
    expect(scene).toHaveBeenCalledTimes(2);
    expect(history.getSnapshot()).toMatchObject({
      canUndo: true,
      undoLabel: "Add Hysteresis Stage",
    });
    expect(scene).toHaveBeenNthCalledWith(1, { sessionScopeKey });
    expect(scene).toHaveBeenNthCalledWith(2, { sessionScopeKey });
    expect(commitTransaction).toHaveBeenCalledWith(
      expect.objectContaining({ base_revision: 3 }),
      { sessionScopeKey },
    );
  });

  it("does not publish a study-stage ACK after its session scope becomes obsolete", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const invalidate = vi.spyOn(resources, "invalidate");
    const selection = selectionController();
    let currentSession = true;
    const scene = vi.fn(async () => ({
      scene_revision: 3,
      study: { stages: [] },
    }));
    const commitTransaction = vi.fn(async () => {
      currentSession = false;
      return { scene_revision: 4 };
    });
    const api = { model: { scene, commitTransaction } };
    const history = new AuthoringHistoryController(api as never, resources);

    const result = await registry.execute("study.add-hysteresis-stage", {
      api: api as never,
      authoringHistory: history,
      resources,
      selection,
      isCurrentSessionScope: () => currentSession,
      source: "test",
    });

    expect(result).toMatchObject({ status: "cancelled" });
    expect(invalidate).not.toHaveBeenCalled();
    expect(selection.get()).toMatchObject({ kind: null, ref: null });
    expect(scene).toHaveBeenCalledOnce();
    expect(history.getSnapshot()).toMatchObject({ canUndo: false });
  });

  it("continues a completed hysteresis stage by adding an explicit next run stage", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const layout = new LayoutController(bus);
    const selection = new SelectionController(bus);
    const before = {
      scene_revision: 8,
      study: {
        stages: [
          {
            kind: "hysteresis",
            stage_id: "hysteresis-1",
          },
        ],
      },
    };
    const after = {
      scene_revision: 9,
      study: {
        stages: [
          { kind: "hysteresis", stage_id: "hysteresis-1" },
          { kind: "run", stage_id: "run-2" },
        ],
      },
    };
    const scene = vi.fn()
      .mockResolvedValueOnce(before)
      .mockResolvedValueOnce(after);
    const commitTransaction = vi.fn(async () => ({ scene_revision: 9 }));
    const api = { model: { scene, commitTransaction } };
    const history = new AuthoringHistoryController(api as never, resources);

    const result = await registry.execute("hysteresis.continue-to-next-stage", {
      api: api as never,
      authoringHistory: history,
      layout,
      resources,
      selection,
      source: "test",
    }, {
      stageId: "hysteresis-1",
    });

    expect(result).toEqual({
      message: "Continuation run stage added after hysteresis-1.",
      status: "completed",
    });
    const [[request]] = commitTransaction.mock.calls as unknown as [[
      { merge_patch: { study: { stages: Array<Record<string, unknown>> } } },
    ]];
    expect(request.merge_patch.study.stages).toHaveLength(2);
    expect(request.merge_patch.study.stages[1]).toMatchObject({
      kind: "run",
      stage_id: "run-2",
    });
    expect(resources.getRevision(MODEL_STUDY_PATH)).toBe(9);
    expect(resources.getRevision(SIMULATION_STAGES_EXECUTION_PATH)).toBe(9);
    expect(selection.get()).toMatchObject({
      kind: "study.stage.run",
      ref: {
        stageId: "run-2",
        stageIndex: 1,
      },
    });
    expect(layout.get().activeModuleTab).toBe("study");
    expect(scene).toHaveBeenCalledTimes(2);
    expect(history.getSnapshot()).toMatchObject({
      canUndo: true,
      undoLabel: "Continue after hysteresis stage hysteresis-1",
    });
  });

  it("loads a hysteresis point in 3D by publishing an analysis chart point selection", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    const selection = new SelectionController(bus);
    layout.setActiveViewportMainModule("analysis-plots");

    const result = await registry.execute("hysteresis.load-point-in-3d", {
      layout,
      selection,
      source: "test",
    }, {
      fieldVal: 25,
      mVal: 0.8,
      pointId: 4,
      snapshotId: "hysteresis_point_005",
      snapshotResourceRef: `${DATA_FIELD_VECTOR_PATH.replace("{quantity_id}", "m")}?snapshot_id=hysteresis_point_005&stage_id=hysteresis-1`,
      stageId: "hysteresis-1",
    });

    expect(result).toEqual({
      message: "Loaded point in 3D.",
      status: "completed",
    });
    expect(selection.get()).toMatchObject({
      kind: "analysis.chart-point",
      label: "Point 4 (25 mT)",
      moduleSource: "analysis-plots",
      nodeId: "analysis:hysteresis:hysteresis-1:point:4",
      objectId: null,
      ref: {
        chartId: "hysteresis:hysteresis-1",
        pointId: 4,
        quantity: "m",
        resourceRef: `${DATA_FIELD_VECTOR_PATH.replace("{quantity_id}", "m")}?snapshot_id=hysteresis_point_005&stage_id=hysteresis-1`,
        snapshotId: "hysteresis_point_005",
        stageId: "hysteresis-1",
        tableId: "hysteresis:hysteresis-1",
        targetId: "hysteresis-step:hysteresis-1:4",
        targetKind: "hysteresis-step",
        type: "analysis-chart-point",
        x: 25,
        y: 0.8,
      },
    });
    expect(layout.get().activeViewportMainModuleId).toBe("viewport-3d");
    expect(layout.get().focusedSlot).toBe("viewport-main");

    const selectedSnapshotId = resolveViewport3DSelectedSnapshotId(selection.get());
    const quantityId = resolveViewport3DActiveQuantityId({
      selectedSnapshotId,
      selection: selection.get(),
      visualizationState: { active_quantity_id: "H_eff" } as never,
    });
    const fieldQuery = resolveViewport3DPrimaryFieldQuery({
      fdmInstanceModelNeedsFieldVector: false,
      fdmSurfaceColorMode: null,
      fdmTopographyEnabled: false,
      fdmVectorsVisible: false,
      fieldRenderOptions: {
        fullVectorBudget: 0,
        partVectorBudgets: new Map(),
        scalarColorModes: new Set(),
        scalarColorsVisible: false,
      },
      snapshotId: selectedSnapshotId,
      snapshotQuery: resolveViewport3DSelectedSnapshotQuery(selection.get()),
    });

    expect(quantityId).toBe("m");
    expect(resolveViewport3DFieldVectorResourceKey(quantityId, fieldQuery)).toBe(
      `${DATA_FIELD_VECTOR_PATH.replace("{quantity_id}", "m")}?component=full&scope_kind=full&snapshot_id=hysteresis_point_005&stage_id=hysteresis-1`,
    );
  });

  it("returns from a loaded hysteresis point snapshot to the live field", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const selection = new SelectionController(bus);

    await registry.execute("hysteresis.load-point-in-3d", {
      selection,
      source: "test",
    }, {
      fieldVal: 25,
      mVal: 0.8,
      pointId: 4,
      snapshotId: "hysteresis_point_005",
      stageId: "hysteresis-1",
    });
    expect(selection.get().ref).toMatchObject({
      snapshotId: "hysteresis_point_005",
      type: "analysis-chart-point",
    });

    const result = await registry.execute("hysteresis.return-to-live", {
      selection,
      source: "test",
    });

    expect(result).toEqual({
      message: "Returned 3D viewport to the live magnetization field.",
      status: "completed",
    });
    expect(selection.get()).toEqual({
      kind: null,
      label: null,
      moduleSource: "analysis-plots",
      nodeId: null,
      objectId: null,
      ref: null,
    });
  });

  it("replaces the 3D hysteresis replay query when loading another saved point", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const selection = new SelectionController(bus);

    await registry.execute("hysteresis.load-point-in-3d", {
      selection,
      source: "test",
    }, {
      fieldVal: 25,
      mVal: 0.8,
      pointId: 4,
      snapshotId: "hysteresis_point_005",
      snapshotResourceRef: `${DATA_FIELD_VECTOR_PATH.replace("{quantity_id}", "m")}?snapshot_id=hysteresis_point_005&stage_id=hysteresis-1`,
      stageId: "hysteresis-1",
    });

    await registry.execute("hysteresis.load-point-in-3d", {
      selection,
      source: "test",
    }, {
      fieldVal: -15,
      mVal: -0.35,
      pointId: 8,
      snapshotId: "hysteresis_point_009",
      snapshotResourceRef: `${DATA_FIELD_VECTOR_PATH.replace("{quantity_id}", "m")}?snapshot_id=hysteresis_point_009&stage_id=hysteresis-1`,
      stageId: "hysteresis-1",
    });

    const selectedSnapshotId = resolveViewport3DSelectedSnapshotId(selection.get());
    const quantityId = resolveViewport3DActiveQuantityId({
      selectedSnapshotId,
      selection: selection.get(),
      visualizationState: { active_quantity_id: "H_eff" } as never,
    });
    const fieldQuery = resolveViewport3DPrimaryFieldQuery({
      fdmInstanceModelNeedsFieldVector: false,
      fdmSurfaceColorMode: null,
      fdmTopographyEnabled: false,
      fdmVectorsVisible: false,
      fieldRenderOptions: {
        fullVectorBudget: 0,
        partVectorBudgets: new Map(),
        scalarColorModes: new Set(),
        scalarColorsVisible: false,
      },
      snapshotId: selectedSnapshotId,
      snapshotQuery: resolveViewport3DSelectedSnapshotQuery(selection.get()),
    });

    expect(selection.get()).toMatchObject({
      nodeId: "analysis:hysteresis:hysteresis-1:point:8",
      ref: {
        pointId: 8,
        resourceRef: `${DATA_FIELD_VECTOR_PATH.replace("{quantity_id}", "m")}?snapshot_id=hysteresis_point_009&stage_id=hysteresis-1`,
        snapshotId: "hysteresis_point_009",
        stageId: "hysteresis-1",
        type: "analysis-chart-point",
      },
    });
    expect(quantityId).toBe("m");
    expect(fieldQuery).toEqual({
      component: "full",
      scope_kind: "full",
      snapshot_id: "hysteresis_point_009",
      stage_id: "hysteresis-1",
    });
    expect(resolveViewport3DFieldVectorResourceKey(quantityId, fieldQuery)).toBe(
      `${DATA_FIELD_VECTOR_PATH.replace("{quantity_id}", "m")}?component=full&scope_kind=full&snapshot_id=hysteresis_point_009&stage_id=hysteresis-1`,
    );
  });

  it("does not clear another hysteresis stage when returning one stage to live", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const selection = new SelectionController(bus);

    await registry.execute("hysteresis.load-point-in-3d", {
      selection,
      source: "test",
    }, {
      fieldVal: 25,
      mVal: 0.8,
      pointId: 4,
      snapshotId: "hysteresis_point_005",
      stageId: "hysteresis-2",
    });

    const result = await registry.execute("hysteresis.return-to-live", {
      selection,
      source: "test",
    }, {
      stageId: "hysteresis-1",
    });

    expect(result).toEqual({
      message: "Returned 3D viewport to the live magnetization field.",
      status: "completed",
    });
    expect(selection.get().ref).toMatchObject({
      snapshotId: "hysteresis_point_005",
      stageId: "hysteresis-2",
      type: "analysis-chart-point",
    });
  });

  it("selects a hysteresis point for comparison in the analysis chart", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    const selection = new SelectionController(bus);
    layout.setActiveViewportMainModule("viewport-3d");

    const result = await registry.execute("hysteresis.compare-point", {
      layout,
      selection,
      source: "test",
    }, {
      point: hysteresisCommandPoint(),
      stageId: "hysteresis-1",
    });

    expect(result).toEqual({
      message: "Selected hysteresis point 4 for comparison.",
      status: "completed",
    });
    expect(selection.get()).toMatchObject({
      kind: "analysis.chart-point",
      label: "Point 4 (25 mT)",
      moduleSource: "analysis-plots",
      ref: {
        pointId: 4,
        quantity: "m",
        snapshotId: "hysteresis_point_005",
        stageId: "hysteresis-1",
        type: "analysis-chart-point",
        x: 25,
        y: 0.8,
      },
    });
    expect(layout.get().activeViewportMainModuleId).toBe("analysis-plots");
    expect(layout.get().focusedSlot).toBe("viewport-main");
  });

  it("exports a hysteresis point as a local CSV action", async () => {
    const registry = registryWithStudyRuntimeCommands();

    const result = await registry.execute("hysteresis.export-point-csv", {
      source: "test",
    }, {
      point: hysteresisCommandPoint(),
      stageId: "hysteresis-1",
    });

    expect(result).toEqual({
      message: "Exported hysteresis point 4 as CSV.",
      status: "completed",
    });
  });

  it("exports a full hysteresis loop as a local CSV action", async () => {
    const registry = registryWithStudyRuntimeCommands();

    const result = await registry.execute("hysteresis.export-loop-csv", {
      source: "test",
    }, {
      points: [
        hysteresisCommandPoint(),
        {
          ...hysteresisCommandPoint(),
          field_value_mT: -25,
          m_parallel: -0.75,
          point_id: 5,
          snapshot_id: "hysteresis_point_006",
        },
      ],
      stageId: "hysteresis-1",
    });

    expect(result).toEqual({
      message: "Exported hysteresis loop with 2 points as CSV.",
      status: "completed",
    });
  });

  it("rejects full hysteresis loop CSV export without point data", async () => {
    const registry = registryWithStudyRuntimeCommands();

    const result = await registry.execute("hysteresis.export-loop-csv", {
      source: "test",
    }, {
      points: [],
      stageId: "hysteresis-1",
    });

    expect(result).toEqual({
      message: "No hysteresis points are available to export.",
      status: "failed",
    });
  });

  it("bookmarks a hysteresis point through the control-room resource", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bookmarkPoint = vi.fn(async () => ({
      bookmarks: [],
      revision: 42,
      stage_id: "hysteresis-1",
      stage_index: 0,
    }));
    const api = {
      analysis: {
        hysteresis: {
          bookmarkPoint,
        },
      },
    } as unknown as ControlRoomApi;

    const result = await registry.execute("hysteresis.bookmark-point", {
      api,
      resources,
      sessionScopeKey: "session-a@1",
      source: "test",
    }, {
      point: hysteresisCommandPoint(),
      stageId: "hysteresis-1",
    });

    expect(result).toEqual({
      message: "Bookmarked hysteresis point 4.",
      status: "completed",
    });
    expect(bookmarkPoint).toHaveBeenCalledWith("hysteresis-1", {
      point_id: 4,
    }, { sessionScopeKey: "session-a@1" });
    expect(
      resources.getRevision(
        ANALYSIS_HYSTERESIS_BOOKMARKS_PATH.replace(
          "{stage_id}",
          "hysteresis-1",
        ),
      ),
    ).toBe(42);
    expect(
      resources.getRevision(
        `${SIMULATION_STAGE_HYSTERESIS_EXECUTION_TREE_PATH.replace(
          "{stage_id}",
          "hysteresis-1",
        )}?window=active`,
      ),
    ).toBe(42);

    vi.unstubAllGlobals();
  });

  it("fails hysteresis point bookmarking without the control-room API", async () => {
    const registry = registryWithStudyRuntimeCommands();

    const result = await registry.execute("hysteresis.bookmark-point", {
      source: "test",
    }, {
      point: hysteresisCommandPoint(),
      stageId: "hysteresis-1",
    });

    expect(result).toEqual({
      message: "Control-room API is unavailable.",
      status: "failed",
    });
  });

  it("does not publish a late hysteresis bookmark into a newer session", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const resources = new ResourceInvalidationController(new EventBus<KernelEventMap>());
    let completeBookmark!: (value: { revision: number }) => void;
    const bookmarkPoint = vi.fn(() => new Promise<{ revision: number }>((resolve) => {
      completeBookmark = resolve;
    }));
    let current = true;
    const pending = registry.execute("hysteresis.bookmark-point", {
      api: { analysis: { hysteresis: { bookmarkPoint } } } as never,
      isCurrentSessionScope: () => current,
      resources,
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
      source: "test",
    }, {
      point: hysteresisCommandPoint(),
      stageId: "hysteresis-1",
    });

    current = false;
    completeBookmark({ revision: 42 });
    expect(await pending).toMatchObject({ status: "cancelled" });
    expect(resources.getRevision(ANALYSIS_HYSTERESIS_BOOKMARKS_PATH.replace(
      "{stage_id}", "hysteresis-1",
    ))).toBeNull();
  });

  it("clears a hysteresis snapshot explorer selection when returning that stage to live", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const selection = new SelectionController(bus);

    selection.set({
      kind: "study.stage.action",
      label: "Snapshot hysteresis_point_005",
      nodeId: "study:stage:0:field-point:4:snapshot:hysteresis_point_005",
      objectId: null,
      ref: {
        kind: "study.stage.action",
        nodeId: "study:stage:0:field-point:4:snapshot:hysteresis_point_005",
        pointId: 4,
        quantityId: "m",
        resourceRef: `${DATA_FIELD_VECTOR_PATH.replace("{quantity_id}", "m")}?snapshot_id=hysteresis_point_005`,
        snapshotId: "hysteresis_point_005",
        stageId: "hysteresis-1",
        stageIndex: 0,
        targetId: "hysteresis-step:hysteresis-1:4",
        type: "hysteresis-snapshot",
      },
    }, "explorer");

    const result = await registry.execute("hysteresis.return-to-live", {
      selection,
      source: "test",
    }, {
      stageId: "hysteresis-1",
    });

    expect(result).toEqual({
      message: "Returned 3D viewport to the live magnetization field.",
      status: "completed",
    });
    expect(selection.get()).toEqual({
      kind: null,
      label: null,
      moduleSource: "analysis-plots",
      nodeId: null,
      objectId: null,
      ref: null,
    });
  });

  it("does not claim a hysteresis point is loaded in 3D without a saved snapshot", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const selection = new SelectionController(bus);

    const result = await registry.execute("hysteresis.load-point-in-3d", {
      selection,
      source: "test",
    }, {
      fieldVal: 25,
      mVal: 0.8,
      pointId: 4,
      snapshotId: null,
      stageId: "hysteresis-1",
    });

    expect(result).toEqual({
      message: "This hysteresis point has no saved magnetization snapshot.",
      status: "failed",
    });
    expect(selection.get()).toEqual({
      kind: null,
      label: null,
      moduleSource: null,
      nodeId: null,
      objectId: null,
      ref: null,
    });
  });

  it("does not load a hysteresis point in 3D when the saved snapshot payload is missing", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const selection = new SelectionController(bus);

    const result = await registry.execute("hysteresis.load-point-in-3d", {
      selection,
      source: "test",
    }, {
      fieldVal: 25,
      mVal: 0.8,
      pointId: 4,
      snapshotId: "hysteresis_point_005",
      snapshotStorageReason: "snapshot payload not found in hysteresis.zarr or JSON fallback",
      snapshotStorageStatus: "missing",
      stageId: "hysteresis-1",
    });

    expect(result).toEqual({
      message:
        "Snapshot payload is missing for this hysteresis point: snapshot payload not found in hysteresis.zarr or JSON fallback",
      status: "failed",
    });
    expect(selection.get()).toEqual({
      kind: null,
      label: null,
      moduleSource: null,
      nodeId: null,
      objectId: null,
      ref: null,
    });
  });

  it("uses a hysteresis point snapshot as an object initial state", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const importFieldState = vi.fn(async () => ({
      applied_point_count: 2,
      artifact_ref: "hysteresis_snapshots/hysteresis_point_005/m.json",
      field_revision: 11,
      mode: "apply",
      quantity_id: "m",
      target: { id: "body", kind: "object" },
      warnings: [],
    }));

    const result = await registry.execute("hysteresis.use-point-as-initial-state", {
      api: {
        persistence: {
          fieldStates: { import: importFieldState },
        },
      } as never,
      resources,
      selection: objectSelection("body") as never,
      source: "test",
    }, {
      snapshotId: "hysteresis_point_005",
      stageId: "hysteresis-1",
    });

    expect(result).toEqual({
      message: "Hysteresis point hysteresis_point_005 applied as initial state.",
      status: "completed",
    });
    expect(importFieldState).toHaveBeenCalledWith({
      artifact_ref: "hysteresis_snapshots/hysteresis_point_005/m.json",
      mode: "apply",
      quantity_id: "m",
      target: { id: "body", kind: "object" },
    }, undefined);
    expect(resources.getRevision(DATA_FIELDS_PATH)).toBe(11);
    expect(resources.getRevision(PERSISTENCE_FIELD_STATE_IMPORTS_PATH)).toBe(11);
  });

  it("uses the hysteresis point snapshot artifact ref when applying an initial state", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const vectorResourceRef = `${DATA_FIELD_VECTOR_PATH.replace("{quantity_id}", "m")}?snapshot_id=hysteresis_point_005`;
    const importFieldState = vi.fn(async () => ({
      applied_point_count: 2,
      artifact_ref: "hysteresis_snapshots/hysteresis_point_005/m.json",
      field_revision: 12,
      mode: "apply",
      quantity_id: "m",
      target: { id: "body", kind: "object" },
      warnings: [],
    }));

    const result = await registry.execute(
      "hysteresis.use-point-as-initial-state",
      {
        api: {
          persistence: {
            fieldStates: { import: importFieldState },
          },
        } as never,
        selection: objectSelection("body") as never,
        source: "test",
      },
      {
        snapshotId: "hysteresis_point_005",
        snapshotArtifactRef: "hysteresis_snapshots/hysteresis_point_005/m.json",
        snapshotResourceRef: vectorResourceRef,
        stageId: "hysteresis-1",
      },
    );

    expect(result).toMatchObject({ status: "completed" });
    expect(importFieldState).toHaveBeenCalledWith({
      artifact_ref: "hysteresis_snapshots/hysteresis_point_005/m.json",
      mode: "apply",
      quantity_id: "m",
      target: { id: "body", kind: "object" },
    }, undefined);
  });

  it("ignores legacy data-plane snapshot resource refs when applying an initial state", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const vectorResourceRef = `${DATA_FIELD_VECTOR_PATH.replace("{quantity_id}", "m")}?snapshot_id=hysteresis_point_005`;
    const importFieldState = vi.fn(async () => ({
      applied_point_count: 2,
      artifact_ref: "hysteresis_snapshots/hysteresis_point_005/m.json",
      field_revision: 12,
      mode: "apply",
      quantity_id: "m",
      target: { id: "body", kind: "object" },
      warnings: [],
    }));

    const result = await registry.execute(
      "hysteresis.use-point-as-initial-state",
      {
        api: {
          persistence: {
            fieldStates: { import: importFieldState },
          },
        } as never,
        selection: objectSelection("body") as never,
        source: "test",
      },
      {
        snapshotId: "hysteresis_point_005",
        snapshotResourceRef: vectorResourceRef,
        stageId: "hysteresis-1",
      },
    );

    expect(result).toMatchObject({ status: "completed" });
    expect(importFieldState).toHaveBeenCalledWith({
      artifact_ref: "hysteresis_snapshots/hysteresis_point_005/m.json",
      mode: "apply",
      quantity_id: "m",
      target: { id: "body", kind: "object" },
    }, undefined);
  });

  it("removes the selected study stage from the authored pipeline", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const before = {
      scene_revision: 3,
      study: {
        stages: [
          { kind: "relax", stage_id: "relax-1" },
          { kind: "run", stage_id: "run-2" },
          { kind: "hysteresis", stage_id: "hysteresis-3" },
        ],
      },
    };
    const after = {
      scene_revision: 6,
      study: {
        stages: [
          { kind: "relax", stage_id: "relax-1" },
          { kind: "hysteresis", stage_id: "hysteresis-3" },
        ],
      },
    };
    const scene = vi.fn()
      .mockResolvedValueOnce(before)
      .mockResolvedValueOnce(after);
    const commitTransaction = vi.fn(async () => ({ scene_revision: 6 }));
    const api = { model: { scene, commitTransaction } };
    const history = new AuthoringHistoryController(api as never, resources);
    const selection = selectionController();
    selection.set(studyStageSelection(1).get() as never, "explorer");

    const result = await registry.execute("study.remove-selected-stage", {
      api: api as never,
      authoringHistory: history,
      resources,
      selection,
      source: "test",
    });

    expect(result).toEqual({
      message: "Study stage removed.",
      status: "completed",
    });
    expect(commitTransaction).toHaveBeenCalledWith({
      base_revision: 3,
      kind: "merge_patch",
      merge_patch: {
        study: {
          stages: [
            { kind: "relax", stage_id: "relax-1" },
            { kind: "hysteresis", stage_id: "hysteresis-3" },
          ],
        },
      },
    }, undefined);
    expect(resources.getRevision(MODEL_SCENE_PATH)).toBe(6);
    expect(resources.getRevision(MODEL_STUDY_PATH)).toBe(6);
    expect(resources.getRevision(SIMULATION_STAGES_EXECUTION_PATH)).toBe(6);
    expect(selection.get()).toMatchObject({ kind: null, ref: null });
    expect(scene).toHaveBeenCalledTimes(2);
    expect(history.getSnapshot()).toMatchObject({
      canUndo: true,
      undoLabel: "Remove study stage run-2",
    });
  });

  it("enables solver profiling through the runtime command queue and diagnostics resources", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const submit = vi.fn(async () => ({
      accepted: true,
      command_id: "cmd-profile-on",
      error: null,
    }));
    const profileListener = vi.fn();
    const engineLogListener = vi.fn();
    resources.subscribe(DIAGNOSTICS_SOLVER_PROFILE_PATH, profileListener);
    resources.subscribe(DIAGNOSTICS_ENGINE_LOG_PATH, engineLogListener);

    const result = await registry.execute("diagnostics.toggle-solver-profiler", {
      api: {
        commands: { submit },
      } as never,
      resourceData: runtimeResourceData({
        solverProfile: {
          config: {
            emit_engine_log: false,
            enabled: false,
            max_samples: 128,
            persist_artifact: false,
            sample_every: 1,
            sample_interval_wall_ms: 0,
          },
          state: "disabled",
        },
      }),
      resources,
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
      source: "test",
    });

    expect(result).toEqual({
      message: "Solver profiler enabled.",
      status: "completed",
    });
    expect(submit).toHaveBeenCalledWith({
      client_intent_id: expect.stringMatching(/^diagnostics:solver-profiler:/),
      kind: "set_solver_profile",
      profile: {
        emit_engine_log: false,
        enabled: true,
        max_samples: 128,
        persist_artifact: true,
        sample_every: 1,
        sample_interval_wall_ms: 5000,
      },
      reason: "enable_solver_profile",
      requested_at_unix_ms: expect.any(Number),
      target: { kind: "study" },
    }, { sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1" });
    expect(resources.getRevision(DIAGNOSTICS_SOLVER_PROFILE_PATH)).toBe(
      "cmd-profile-on",
    );
    expect(resources.getRevision(DIAGNOSTICS_ENGINE_LOG_PATH)).toBe(
      "cmd-profile-on",
    );
    expect(resources.getRevision(SIMULATION_COMMANDS_PATH)).toBe(
      "cmd-profile-on",
    );
    expect(profileListener).toHaveBeenCalledWith("cmd-profile-on");
    expect(engineLogListener).toHaveBeenCalledWith("cmd-profile-on");
  });

  it("marks the solver profiler command active and can disable it explicitly", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const submit = vi.fn(async () => ({
      accepted: true,
      command_id: "cmd-profile-off",
      error: null,
    }));
    const context = {
      api: {
        commands: { submit },
      } as never,
      resourceData: runtimeResourceData({
        solverProfile: {
          config: {
            emit_engine_log: true,
            enabled: true,
            max_samples: 4096,
            persist_artifact: true,
            sample_every: 1,
            sample_interval_wall_ms: 5000,
          },
          state: "active",
        },
      }),
      source: "test" as const,
    };

    expect(registry.isActive("diagnostics.toggle-solver-profiler", context)).toBe(
      true,
    );

    const result = await registry.execute(
      "diagnostics.toggle-solver-profiler",
      context,
      false,
    );

    expect(result).toEqual({
      message: "Solver profiler disabled.",
      status: "completed",
    });
    expect(submit).toHaveBeenCalledWith(
      expect.objectContaining({
        kind: "set_solver_profile",
        profile: expect.objectContaining({
          emit_engine_log: false,
          enabled: false,
          max_samples: 4096,
          persist_artifact: false,
          sample_every: 1,
          sample_interval_wall_ms: 5000,
        }),
        reason: "disable_solver_profile",
        target: { kind: "study" },
      }),
    );
  });

  it("submits compute fields without broad result invalidations on acceptance", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const submit = vi.fn(async () => ({
      accepted: true,
      command_id: "cmd-fields",
      error: null,
    }));
    const fieldVectorKey = `${DATA_FIELD_VECTOR_PATH.replace(
      "{quantity_id}",
      "m",
    )}?component=full`;
    const fieldVectorListener = vi.fn();
    const scalarWindowListener = vi.fn();
    resources.subscribe(fieldVectorKey, fieldVectorListener);
    resources.subscribe(`${DATA_SCALARS_PATH}?limit=100`, scalarWindowListener);

    const result = await registry.execute("study.compute-fields", {
      api: {
        commands: { submit },
      } as never,
      resourceData: runtimeResourceData(),
      resources,
      source: "test",
    });

    expectPendingAcceptedRuntimeCommand(
      result,
      "Compute fields command accepted.",
      "cmd-fields",
    );
    expect(submit).toHaveBeenCalledWith(
      expect.objectContaining({
        kind: "compute_fields",
        reason: "user_requested",
        target: { kind: "study" },
      }),
    );
    expect(resources.getRevision(SIMULATION_COMMANDS_PATH)).toBe("cmd-fields");
    expect(resources.getRevision(SIMULATION_STAGES_EXECUTION_PATH)).toBe(
      "cmd-fields",
    );
    expect(resources.getRevision(SIMULATION_SOLVER_STATUS_PATH)).toBe(
      "cmd-fields",
    );
    expect(resources.getRevision(SESSION_STATUS_RESOURCE_KEY)).toBeNull();
    expect(resources.getRevision(DATA_FIELDS_PATH)).toBeNull();
    expect(resources.getRevision(DATA_SCALARS_PATH)).toBeNull();
    expect(fieldVectorListener).not.toHaveBeenCalled();
    expect(scalarWindowListener).not.toHaveBeenCalled();
  });

  it("submits compute energies without broad result invalidations on acceptance", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const submit = vi.fn(async () => ({
      accepted: true,
      command_id: "cmd-energies",
      error: null,
    }));
    const objectMetricsKey = SIMULATION_OBJECT_METRICS_PATH.replace(
      "{object_id}",
      "arch_Waveguide",
    );
    const objectMetricsListener = vi.fn();
    const scalarWindowListener = vi.fn();
    resources.subscribe(objectMetricsKey, objectMetricsListener);
    resources.subscribe(`${DATA_SCALARS_PATH}?limit=100`, scalarWindowListener);

    const result = await registry.execute("study.compute-energies", {
      api: {
        commands: { submit },
      } as never,
      resourceData: runtimeResourceData(),
      resources,
      source: "test",
    });

    expectPendingAcceptedRuntimeCommand(
      result,
      "Compute energies command accepted.",
      "cmd-energies",
    );
    expect(submit).toHaveBeenCalledWith(
      expect.objectContaining({
        kind: "compute_energies",
        reason: "user_requested",
        target: { kind: "study" },
      }),
    );
    expect(resources.getRevision(SIMULATION_COMMANDS_PATH)).toBe("cmd-energies");
    expect(resources.getRevision(SIMULATION_STAGES_EXECUTION_PATH)).toBe(
      "cmd-energies",
    );
    expect(resources.getRevision(SIMULATION_SOLVER_STATUS_PATH)).toBe(
      "cmd-energies",
    );
    expect(resources.getRevision(SESSION_STATUS_RESOURCE_KEY)).toBeNull();
    expect(resources.getRevision(SIMULATION_SOLVER_ENERGIES_CURRENT_PATH)).toBeNull();
    expect(resources.getRevision(DATA_SCALARS_PATH)).toBeNull();
    expect(scalarWindowListener).not.toHaveBeenCalled();
    expect(objectMetricsListener).not.toHaveBeenCalled();
  });

  it("submits the Compute Study command without broad result invalidations on acceptance", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const submit = vi.fn(async () => ({
      accepted: true,
      command_id: "cmd-solve",
      error: null,
    }));
    const scalarWindowListener = vi.fn();
    const sessionStatusListener = vi.fn();
    const currentRunListener = vi.fn();
    resources.subscribe(`${DATA_SCALARS_PATH}?limit=100`, scalarWindowListener);
    resources.subscribe(SESSION_STATUS_RESOURCE_KEY, sessionStatusListener);
    resources.subscribe(SIMULATION_RUN_CURRENT_PATH, currentRunListener);

    const result = await registry.execute("study.run", {
      api: {
        commands: { submit },
      } as never,
      resourceData: runtimeResourceData(),
      resources,
      source: "test",
    });

    expectPendingAcceptedRuntimeCommand(
      result,
      "Study compute command accepted.",
      "cmd-solve",
    );
    expect(submit).toHaveBeenCalledWith(
      expect.objectContaining({
        kind: "solve",
        reason: "user_requested",
        target: { kind: "study" },
      }),
    );
    expect(resources.getRevision(SIMULATION_COMMANDS_PATH)).toBe("cmd-solve");
    expect(resources.getRevision(SIMULATION_STAGES_EXECUTION_PATH)).toBe(
      "cmd-solve",
    );
    expect(resources.getRevision(SIMULATION_SOLVER_STATUS_PATH)).toBe(
      "cmd-solve",
    );
    expect(resources.getRevision(SESSION_STATUS_RESOURCE_KEY)).toBeNull();
    expect(resources.getRevision(SIMULATION_RUN_CURRENT_PATH)).toBeNull();
    expect(resources.getRevision(DATA_SCALARS_PATH)).toBeNull();
    expect(sessionStatusListener).not.toHaveBeenCalled();
    expect(currentRunListener).not.toHaveBeenCalled();
    expect(scalarWindowListener).not.toHaveBeenCalled();
  });

  it("materializes the current Live preparation through the typed session-scoped API", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const resources = new ResourceInvalidationController(
      new EventBus<KernelEventMap>(),
    );
    const scope = "session=A&epoch=A%401&request_scope_epoch=api%3A1";
    const preparation = vi.fn(async () => ({
      preparation_id: "prep-current",
      status: "ready" as const,
    }));
    const scene = vi.fn(async () => ({ revision: 17 }));
    const materializePreparation = vi.fn(async () => ({
      disposition: "accepted" as const,
      preparation_id: "prep-current",
      scene_revision: 17,
      run_id: "run-current",
      plan_fingerprint: `sha256:${"a".repeat(64)}`,
      receipt_sha256: `sha256:${"b".repeat(64)}`,
    }));

    const result = await registry.execute("study.prepare-live", {
      api: {
        model: { scene },
        simulation: { preparation, materializePreparation },
      } as never,
      resourceData: {
        ...runtimeResourceData(),
        [SIMULATION_PREPARATION_PATH]: {
          preparation_id: "prep-current",
          status: "ready",
        },
      },
      resources,
      sessionScopeKey: scope,
      source: "test",
    });

    expect(result).toMatchObject({ status: "completed" });
    expect(preparation).toHaveBeenCalledWith({ sessionScopeKey: scope });
    expect(scene).toHaveBeenCalledWith({ sessionScopeKey: scope });
    expect(materializePreparation).toHaveBeenCalledWith(
      { preparation_id: "prep-current", scene_revision: 17 },
      { sessionScopeKey: scope },
    );
    expect(resources.getRevision(SIMULATION_PREPARATION_PATH)).toBe(
      `sha256:${"b".repeat(64)}`,
    );
  });

  it("materializes current FEM preparation before submitting Compute", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const order: string[] = [];
    const scope = "session=A&epoch=A%401&request_scope_epoch=api%3A1";
    const preparation = vi.fn(async () => {
      order.push("preparation");
      return { preparation_id: "prep-fem", status: "ready" as const };
    });
    const scene = vi.fn(async () => {
      order.push("scene");
      return { revision: 3 };
    });
    const sharedDomainManifest = vi.fn(async () => {
      order.push("mesh-manifest");
      return { source_scene_revision: 3 };
    });
    const materializePreparation = vi.fn(async () => {
      order.push("materialize");
      return {
        disposition: "accepted" as const,
        preparation_id: "prep-fem",
        scene_revision: 3,
        run_id: "run-fem",
        plan_fingerprint: `sha256:${"a".repeat(64)}`,
        receipt_sha256: `sha256:${"b".repeat(64)}`,
      };
    });
    const submit = vi.fn(async () => {
      order.push("compute");
      return { accepted: true, command_id: "cmd-fem-solve" };
    });

    const result = await registry.execute("study.run", {
      api: {
        commands: { submit },
        meshing: { sharedDomainManifest },
        model: { scene },
        simulation: { preparation, materializePreparation },
      } as never,
      resourceData: {
        ...runtimeResourceData({
          discretization: "fem",
          explicitTopology: true,
          meshRevision: 12,
          meshSourceSceneRevision: 3,
          sceneRevision: 3,
        }),
        [SIMULATION_PREPARATION_PATH]: {
          preparation_id: "prep-fem",
          status: "ready",
        },
      },
      sessionScopeKey: scope,
      source: "test",
    });

    expectPendingAcceptedRuntimeCommand(
      result,
      "Study compute command accepted.",
      "cmd-fem-solve",
    );
    expect(order).toEqual([
      "preparation",
      "scene",
      "mesh-manifest",
      "materialize",
      "compute",
    ]);
    expect(materializePreparation).toHaveBeenCalledWith(
      { preparation_id: "prep-fem", scene_revision: 3 },
      { sessionScopeKey: scope },
    );
  });

  it("does not submit FEM Compute when the session changes during receipt materialization", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const resources = new ResourceInvalidationController(
      new EventBus<KernelEventMap>(),
    );
    const scope = "session=A&epoch=A%401&request_scope_epoch=api%3A1";
    const materializedReceipt = {
      disposition: "accepted" as const,
      preparation_id: "prep-fem",
      scene_revision: 3,
      run_id: "run-fem",
      plan_fingerprint: `sha256:${"a".repeat(64)}`,
      receipt_sha256: `sha256:${"b".repeat(64)}`,
    };
    let resolveMaterialization!: (value: typeof materializedReceipt) => void;
    const materializePreparation = vi.fn(
      () =>
        new Promise<typeof materializedReceipt>((resolve) => {
          resolveMaterialization = resolve;
        }),
    );
    const submit = vi.fn(async () => ({
      accepted: true,
      command_id: "cmd-fem-solve",
    }));
    let current = true;
    const pending = registry.execute("study.run", {
      api: {
        commands: { submit },
        meshing: {
          sharedDomainManifest: async () => ({ source_scene_revision: 3 }),
        },
        model: { scene: async () => ({ revision: 3 }) },
        simulation: {
          materializePreparation,
          preparation: async () => ({
            preparation_id: "prep-fem",
            status: "ready" as const,
          }),
        },
      } as never,
      isCurrentSessionScope: () => current,
      resourceData: {
        ...runtimeResourceData({
          discretization: "fem",
          explicitTopology: true,
          meshRevision: 12,
          meshSourceSceneRevision: 3,
          sceneRevision: 3,
        }),
        [SIMULATION_PREPARATION_PATH]: {
          preparation_id: "prep-fem",
          status: "ready",
        },
      },
      resources,
      sessionScopeKey: scope,
      source: "test",
    });

    await vi.waitFor(() => expect(materializePreparation).toHaveBeenCalled());
    current = false;
    resolveMaterialization(materializedReceipt);

    expect(await pending).toMatchObject({ status: "cancelled" });
    expect(submit).not.toHaveBeenCalled();
    expect(resources.getRevision(SIMULATION_PREPARATION_PATH)).toBeNull();
  });

  it("does not submit a runtime command after its precondition refresh changes session", async () => {
    const registry = registryWithStudyRuntimeCommands();
    let completeStatus!: (value: { runtime_state: string }) => void;
    const status = vi.fn(() => new Promise<{ runtime_state: string }>((resolve) => {
      completeStatus = resolve;
    }));
    const submit = vi.fn(async () => ({ accepted: true, command_id: "cmd-stale" }));
    let current = true;
    const pending = registry.execute("study.pause", {
      api: { commands: { submit }, simulation: { solver: { status } } } as never,
      isCurrentSessionScope: () => current,
      resourceData: runtimeResourceData({ runtimeState: "running" }),
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
      source: "test",
    });

    expect(status).toHaveBeenCalledWith({
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
    });
    current = false;
    completeStatus({ runtime_state: "running" });
    expect(await pending).toMatchObject({ status: "cancelled" });
    expect(submit).not.toHaveBeenCalled();
  });

  it("does not invalidate runtime resources after a late command acknowledgement", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const resources = new ResourceInvalidationController(new EventBus<KernelEventMap>());
    let completeSubmit!: (value: { accepted: boolean; command_id: string }) => void;
    const submit = vi.fn(() => new Promise<{ accepted: boolean; command_id: string }>((resolve) => {
      completeSubmit = resolve;
    }));
    let current = true;
    const pending = registry.execute("study.run", {
      api: { commands: { submit } } as never,
      isCurrentSessionScope: () => current,
      resourceData: runtimeResourceData(),
      resources,
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
      source: "test",
    });

    await vi.waitFor(() => expect(submit).toHaveBeenCalled());
    expect(submit).toHaveBeenCalledWith(expect.objectContaining({ kind: "solve" }), {
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
    });
    current = false;
    completeSubmit({ accepted: true, command_id: "cmd-stale" });
    expect(await pending).toMatchObject({ status: "cancelled" });
    expect(resources.getRevision(SIMULATION_COMMANDS_PATH)).toBeNull();
  });

  it("reports a clear disabled reason when the API facade is unavailable", () => {
    const registry = registryWithStudyRuntimeCommands();
    const context = { source: "test" as const };

    expect(registry.isEnabled("study.compute-fields", context)).toBe(false);
    expect(registry.get("study.compute-fields")?.disabledReason?.(context)).toBe(
      "Control-room API is unavailable.",
    );
  });

  it("saves runtime checkpoints through the persistence facade", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const create = vi.fn(async () => ({
      checkpoint: {
        artifact_ref: "artifacts/checkpoints/cp-000042.fmstate",
        backend_family: "fdm_cpu",
        checkpoint_id: "cp-000042",
        checksum: "sha256:abc",
        coordinate_frame: "solver_domain",
        created_at: "2026-05-14T12:00:00Z",
        dt: 1e-13,
        field_revision: 7,
        format: "fmstate",
        mesh_revision: 5,
        resume_class: "logical_resume",
        run_id: "run-1",
        scene_revision: 3,
        source: "user_requested",
        step: 42,
        time_s: 2.5e-9,
        vector_count: 2,
      },
    }));
    const checkpointListener = vi.fn();
    resources.subscribe(PERSISTENCE_CHECKPOINTS_PATH, checkpointListener);

    const result = await registry.execute("study.save-checkpoint", {
      api: {
        persistence: {
          checkpoints: { create },
        },
      } as never,
      resourceData: {
        [SIMULATION_SOLVER_STATUS_PATH]: { runtime_state: "paused" },
      },
      resources,
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
      source: "test",
    });

    expect(result).toEqual({
      message: "Checkpoint saved.",
      status: "completed",
    });
    expect(create).toHaveBeenCalledWith({
      profile: "resume",
      reason: "user_requested",
    }, {
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
    });
    expect(resources.getRevision(PERSISTENCE_CHECKPOINTS_PATH)).toBe("cp-000042");
    expect(resources.getRevision(SESSION_STATUS_RESOURCE_KEY)).toBe("cp-000042");
    expect(checkpointListener).toHaveBeenCalledWith("cp-000042");
  });

  it("discards only the named checkpoint and invalidates the catalogue and stage link", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const remove = vi.fn(async () => undefined);
    const context = {
      api: { persistence: { checkpoints: { delete: remove } } } as never,
      resources,
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
      source: "test" as const,
    };

    // Nothing is deleted implicitly: no id, no request.
    expect(registry.isEnabled("study.discard-checkpoint", context)).toBe(false);
    expect(
      await registry.execute("study.discard-checkpoint", context),
    ).toMatchObject({ status: "failed" });
    expect(remove).not.toHaveBeenCalled();

    const result = await registry.execute("study.discard-checkpoint", {
      ...context,
      input: { checkpointId: "cp-000042" },
    });

    expect(result).toEqual({ message: "Checkpoint discarded.", status: "completed" });
    expect(remove).toHaveBeenCalledWith("cp-000042", {
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
    });
    expect(resources.getRevision(PERSISTENCE_CHECKPOINTS_PATH)).toBe("cp-000042:discarded");
    expect(resources.getRevision(SIMULATION_STAGES_EXECUTION_PATH)).toBe("cp-000042:discarded");
  });

  it("reports a refused discard as a failed command with the runtime's message", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const remove = vi.fn(async () => {
      throw new Error("checkpoint_delete_referenced: still the restore source");
    });

    const result = await registry.execute("study.discard-checkpoint", {
      api: { persistence: { checkpoints: { delete: remove } } } as never,
      input: { checkpointId: "cp-000042" },
      resources,
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
      source: "test",
    });

    expect(result).toMatchObject({
      message: expect.stringContaining("checkpoint_delete_referenced"),
      status: "failed",
    });
    expect(resources.getRevision(PERSISTENCE_CHECKPOINTS_PATH)).toBeNull();
  });

  it("restores checkpoints and invalidates field, scalar, energy, metric, and visualization resources", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const restore = vi.fn(async () => ({
      checkpoint: {
        artifact_ref: "artifacts/checkpoints/cp-000042.fmstate",
        backend_family: "fdm_cpu",
        checkpoint_id: "cp-000042",
        checksum: "sha256:abc",
        coordinate_frame: "solver_domain",
        created_at: "2026-05-14T12:00:00Z",
        dt: 1e-13,
        field_revision: 8,
        format: "fmstate",
        mesh_revision: 5,
        resume_class: "exact_resume",
        run_id: "run-1",
        scene_revision: 3,
        source: "user_requested",
        step: 42,
        time_s: 2.5e-9,
        vector_count: 2,
      },
      field_revision: 8,
      restore_class: "exact_resume",
      restored_vector_count: 2,
      warnings: [],
    }));
    const fieldVectorKey = `${DATA_FIELD_VECTOR_PATH.replace(
      "{quantity_id}",
      "m",
    )}?component=full`;
    const objectMetricsKey = SIMULATION_OBJECT_METRICS_PATH.replace(
      "{object_id}",
      "arch_Waveguide",
    );
    const fieldVectorListener = vi.fn();
    const objectMetricsListener = vi.fn();
    resources.subscribe(fieldVectorKey, fieldVectorListener);
    resources.subscribe(objectMetricsKey, objectMetricsListener);

    const result = await registry.execute("study.restore-checkpoint", {
      api: {
        persistence: {
          checkpoints: { restore },
        },
      } as never,
      resourceData: {
        [PERSISTENCE_CHECKPOINTS_PATH]: {
          checkpoints: [
            {
              checkpoint_id: "cp-000042",
              resume_class: "exact_resume",
            },
          ],
        },
      },
      resources,
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
      source: "test",
    });

    expect(result).toEqual({
      message: "Checkpoint restored.",
      status: "completed",
    });
    expect(restore).toHaveBeenCalledWith("cp-000042", {
      reason: "user_requested",
    }, {
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
    });
    expect(resources.getRevision(PERSISTENCE_CHECKPOINTS_PATH)).toBe(8);
    expect(resources.getRevision(SESSION_STATUS_RESOURCE_KEY)).toBe(8);
    expect(resources.getRevision(DATA_FIELDS_PATH)).toBe(8);
    expect(resources.getRevision(DATA_SCALARS_PATH)).toBe(8);
    expect(resources.getRevision(SIMULATION_SOLVER_ENERGIES_CURRENT_PATH)).toBe(8);
    expect(resources.getRevision(VISUALIZATION_STATE_PATH)).toBe(8);
    expect(fieldVectorListener).toHaveBeenCalledWith(8);
    expect(objectMetricsListener).toHaveBeenCalledWith(8);
  });

  it("exports state through the persistence facade", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    const resources = new ResourceInvalidationController(bus);
    const create = vi.fn(async () => ({
      fms_base64: "Zm1z",
      profile: "resume",
      session_id: "session-1",
      size_bytes: 3,
    }));

    const result = await registry.execute("study.export-state", {
      api: {
        persistence: {
          exports: { create },
        },
      } as never,
      layout,
      resources,
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
      source: "test",
    });

    expect(result).toEqual({
      message: "State export created.",
      status: "completed",
    });
    expect(create).toHaveBeenCalledWith({
      profile: "resume",
      ui_state: {
        kernel_layout: {
          activeBottomPanelTab: "telemetry",
          activeModuleTab: "home",
          activeViewportMainModuleId: "viewport-3d",
          focusedSlot: null,
          panelVisible: {
            bottom: true,
            left: true,
            right: true,
          },
        },
        version: 1,
        workspace_layout: null,
      },
    }, {
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
    });
    expect(resources.getRevision(PERSISTENCE_EXPORTS_PATH)).toBe("session-1");
  });

  it("saves state through the persistence facade without downloading a second copy", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    const resources = new ResourceInvalidationController(bus);
    const create = vi.fn(async () => ({
      filename: "permalloy_layer.fms",
      fms_base64: "",
      profile: "resume",
      saved_path: "/opt/fullmag/script-output/permalloy_layer.fms",
      session_id: "session-1",
      size_bytes: 3,
    }));

    const result = await registry.execute("study.save-state", {
      api: {
        persistence: {
          exports: { create },
        },
      } as never,
      layout,
      resources,
      input: { targetPath: "/opt/fullmag/script-output/custom.fms" },
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
      source: "test",
    });

    expect(result).toEqual({
      message: "State saved as permalloy_layer.fms.",
      status: "completed",
    });
    expect(create).toHaveBeenCalledWith({
      profile: "resume",
      target_path: "/opt/fullmag/script-output/custom.fms",
      save_to_source: true,
      ui_state: {
        kernel_layout: {
          activeBottomPanelTab: "telemetry",
          activeModuleTab: "home",
          activeViewportMainModuleId: "viewport-3d",
          focusedSlot: null,
          panelVisible: {
            bottom: true,
            left: true,
            right: true,
          },
        },
        version: 1,
        workspace_layout: null,
      },
    }, {
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
    });
    expect(resources.getRevision(PERSISTENCE_EXPORTS_PATH)).toBe("session-1");
  });

  it("fails source save when the API omits the publication path", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    const resources = new ResourceInvalidationController(bus);
    const create = vi.fn(async () => ({
      fms_base64: "Zm1z",
      profile: "resume",
      session_id: "session-1",
      size_bytes: 3,
    }));

    const result = await registry.execute("study.save-state", {
      api: {
        persistence: {
          exports: { create },
        },
      } as never,
      layout,
      resources,
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
      source: "test",
    });

    expect(result).toEqual({
      message: "State was not saved to the source directory.",
      status: "failed",
    });
    expect(create).toHaveBeenCalledWith(
      expect.objectContaining({
        profile: "resume",
        save_to_source: true,
      }),
      expect.anything(),
    );
  });

  it("does not publish an export response into a newer session", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    let completeExport!: (value: {
      fms_base64: string;
      profile: string;
      session_id: string;
      size_bytes: number;
    }) => void;
    const create = vi.fn(() => new Promise<{
      fms_base64: string;
      profile: string;
      session_id: string;
      size_bytes: number;
    }>((resolve) => { completeExport = resolve; }));
    let current = true;
    const pending = registry.execute("study.export-state", {
      api: { persistence: { exports: { create } } } as never,
      isCurrentSessionScope: () => current,
      resources,
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
      source: "test",
    });

    current = false;
    completeExport({
      fms_base64: "Zm1z",
      profile: "resume",
      session_id: "A",
      size_bytes: 3,
    });
    expect(await pending).toMatchObject({ status: "cancelled" });
    expect(resources.getRevision(PERSISTENCE_EXPORTS_PATH)).toBeNull();
  });

  it("submits VTK export through the runtime command facade", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const submit = vi.fn(async () => ({
      accepted: true,
      command_id: "cmd-vtk",
    }));

    const result = await registry.execute("study.save-vtk", {
      api: {
        commands: { submit },
      } as never,
      resourceData: runtimeResourceData({
        activeStageIndex: 1,
        runtimeState: "idle",
      }),
      source: "test",
    });

    expectPendingAcceptedRuntimeCommand(
      result,
      "VTK export command accepted.",
      "cmd-vtk",
    );
    expect(submit).toHaveBeenCalledWith(
      expect.objectContaining({
        kind: "save_vtk",
        target: {
          kind: "stage_id",
          stage_id: "stage-001",
        },
      }),
    );
  });

  it("exports selected object field state through the persistence facade", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const exportFieldState = vi.fn(async () => ({
      artifact_ref: "field-states/body-m.h5",
      component_count: 3,
      field_revision: 7,
      format: "h5",
      point_count: 2,
      quantity_id: "m",
      target: { id: "body", kind: "object" },
    }));
    const artifactBytes = vi.fn(async () => ({
      data: new ArrayBuffer(4),
      error: null,
      etag: null,
      status: "ready",
    }));

    const result = await registry.execute("study.save-field-state", {
      api: {
        data: {
          artifacts: { bytes: artifactBytes },
        },
        persistence: {
          fieldStates: { export: exportFieldState },
        },
      } as never,
      input: { fileName: "body-m.h5" },
      resources,
      selection: objectSelection("body") as never,
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
      source: "test",
    });

    expect(result).toEqual({
      message: "Field state saved as field-states/body-m.h5.",
      status: "completed",
    });
    expect(exportFieldState).toHaveBeenCalledWith({
      file_name: "body-m.h5",
      format: "h5",
      quantity_id: "m",
      target: { id: "body", kind: "object" },
    }, {
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
    });
    expect(artifactBytes).toHaveBeenCalledWith("field-states/body-m.h5", {
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
    });
    expect(resources.getRevision(PERSISTENCE_FIELD_STATE_EXPORTS_PATH)).toBe(
      "field-states/body-m.h5",
    );
  });

  it("loads selected object field state and invalidates live field resources", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const inspectImport = vi.fn(async () => ({
      artifact_ref: "field-states/body-m.field-state.json",
      compatibility: "compatible",
      component_count: 3,
      default_mode: "apply",
      format: "field_state_json",
      point_count: 2,
      quantity_id: "m",
      target: { id: "body", kind: "object" },
      warnings: [],
    }));
    const importFieldState = vi.fn(async () => ({
      applied_point_count: 2,
      artifact_ref: "field-states/body-m.field-state.json",
      field_revision: 9,
      mode: "apply",
      quantity_id: "m",
      target: { id: "body", kind: "object" },
      warnings: [],
    }));

    const result = await registry.execute("study.load-field-state", {
      api: {
        persistence: {
          fieldStates: {
            import: importFieldState,
            inspectImport,
          },
        },
      } as never,
      input: { artifactRef: "field-states/body-m.field-state.json" },
      resources,
      selection: objectSelection("body") as never,
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
      source: "test",
    });

    expect(result).toEqual({
      message: "Field state loaded from field-states/body-m.field-state.json.",
      status: "completed",
    });
    expect(inspectImport).toHaveBeenCalledWith({
      artifact_ref: "field-states/body-m.field-state.json",
      quantity_id: "m",
      target: { id: "body", kind: "object" },
    }, {
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
    });
    expect(importFieldState).toHaveBeenCalledWith({
      artifact_ref: "field-states/body-m.field-state.json",
      mode: "apply",
      quantity_id: "m",
      target: { id: "body", kind: "object" },
    }, {
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
    });
    expect(resources.getRevision(DATA_FIELDS_PATH)).toBe(9);
    expect(resources.getRevision(PERSISTENCE_FIELD_STATE_IMPORTS_PATH)).toBe(9);
    expect(
      resources.getRevision(PERSISTENCE_FIELD_STATE_IMPORT_INSPECTIONS_PATH),
    ).toBe(9);
  });

  it("cancels field-state import after inspection when the session changes", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    let completeInspection!: (value: {
      compatibility: string;
      warnings: string[];
    }) => void;
    const inspectImport = vi.fn(() => new Promise<{
      compatibility: string;
      warnings: string[];
    }>((resolve) => { completeInspection = resolve; }));
    const importFieldState = vi.fn();
    let current = true;
    const pending = registry.execute("study.load-field-state", {
      api: {
        persistence: {
          fieldStates: { import: importFieldState, inspectImport },
        },
      } as never,
      input: { artifactRef: "field-states/body-m.field-state.json" },
      isCurrentSessionScope: () => current,
      resources,
      selection: objectSelection("body") as never,
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
      source: "test",
    });

    current = false;
    completeInspection({ compatibility: "compatible", warnings: [] });
    expect(await pending).toMatchObject({ status: "cancelled" });
    expect(importFieldState).not.toHaveBeenCalled();
    expect(resources.getRevision(DATA_FIELDS_PATH)).toBeNull();
  });

  it("uploads a selected field-state file before loading it", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const importAsset = vi.fn(async () => ({
      asset_id: "body-m-h5",
      artifact_ref: "imports/body-m.h5",
      byte_length: 1024,
      summary: {
        kind: "field_state",
        label: "body-m.h5",
        notes: ["field-state import candidate"],
      },
    }));
    const inspectImport = vi.fn(async () => ({
      artifact_ref: "imports/body-m.h5",
      compatibility: "compatible",
      component_count: 3,
      default_mode: "apply",
      format: "h5",
      point_count: 2,
      quantity_id: "m",
      target: { id: "body", kind: "object" },
      warnings: [],
    }));
    const importFieldState = vi.fn(async () => ({
      applied_point_count: 2,
      artifact_ref: "imports/body-m.h5",
      field_revision: 10,
      mode: "apply",
      quantity_id: "m",
      target: { id: "body", kind: "object" },
      warnings: [],
    }));

    const result = await registry.execute("study.load-field-state", {
      api: {
        persistence: {
          assets: { import: importAsset },
          fieldStates: {
            import: importFieldState,
            inspectImport,
          },
        },
      } as never,
      input: {
        contentBase64: "aDVm",
        fileName: "body-m.h5",
      },
      resources,
      selection: objectSelection("body") as never,
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
      source: "test",
    });

    expect(result).toEqual({
      message: "Field state loaded from imports/body-m.h5.",
      status: "completed",
    });
    expect(importAsset).toHaveBeenCalledWith({
      content_base64: "aDVm",
      file_name: "body-m.h5",
      target_realization: "field_state",
    }, {
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
    });
    expect(inspectImport).toHaveBeenCalledWith({
      artifact_ref: "imports/body-m.h5",
      quantity_id: "m",
      target: { id: "body", kind: "object" },
    }, {
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
    });
    expect(importFieldState).toHaveBeenCalledWith({
      artifact_ref: "imports/body-m.h5",
      mode: "apply",
      quantity_id: "m",
      target: { id: "body", kind: "object" },
    }, {
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
    });
    expect(resources.getRevision(DATA_FIELDS_PATH)).toBe(10);
    expect(resources.getRevision(PERSISTENCE_FIELD_STATE_IMPORTS_PATH)).toBe(10);
  });

  it("loads selected airbox field state as an attached artifact", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const importAsset = vi.fn(async () => ({
      asset_id: "airbox-h-eff-h5",
      artifact_ref: "imports/airbox-h-eff.h5",
      byte_length: 1024,
      summary: {
        kind: "field_state",
        label: "airbox-h-eff.h5",
        notes: ["field-state import candidate"],
      },
    }));
    const inspectImport = vi.fn(async () => ({
      artifact_ref: "imports/airbox-h-eff.h5",
      compatibility: "compatible",
      component_count: 3,
      default_mode: "attach",
      format: "h5",
      point_count: 4,
      quantity_id: "H_eff",
      target: { id: "airbox", kind: "airbox" },
      warnings: [],
    }));
    const importFieldState = vi.fn(async () => ({
      applied_point_count: 0,
      artifact_ref: "imports/airbox-h-eff.h5",
      field_revision: 7,
      mode: "attach",
      quantity_id: "H_eff",
      target: { id: "airbox", kind: "airbox" },
      warnings: [],
    }));

    const result = await registry.execute("study.load-field-state", {
      api: {
        persistence: {
          assets: { import: importAsset },
          fieldStates: {
            import: importFieldState,
            inspectImport,
          },
        },
      } as never,
      input: {
        contentBase64: "aDVm",
        fileName: "airbox-h-eff.h5",
      },
      resources,
      selection: airboxSelection() as never,
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
      source: "test",
    });

    expect(result).toEqual({
      message: "Field state loaded from imports/airbox-h-eff.h5.",
      status: "completed",
    });
    expect(inspectImport).toHaveBeenCalledWith({
      artifact_ref: "imports/airbox-h-eff.h5",
      quantity_id: "H_eff",
      target: { id: "airbox", kind: "airbox" },
    }, {
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
    });
    expect(importFieldState).toHaveBeenCalledWith({
      artifact_ref: "imports/airbox-h-eff.h5",
      mode: "attach",
      quantity_id: "H_eff",
      target: { id: "airbox", kind: "airbox" },
    }, {
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
    });
    expect(resources.getRevision(PERSISTENCE_FIELD_STATE_IMPORTS_PATH)).toBe(7);
  });

  it("cancels an import before commit when its selected session became obsolete", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const commit = vi.fn();
    const result = await registry.execute("study.import-state", {
      api: { persistence: { imports: { commit } } } as never,
      input: { fmsBase64: "Zm1z", restoreMode: "read_only" },
      isCurrentSessionScope: () => false,
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
      source: "test",
    });

    expect(result.status).toBe("cancelled");
    expect(commit).not.toHaveBeenCalled();
  });

  it("does not publish an import ACK into a session that became obsolete while awaiting commit", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    const resources = new ResourceInvalidationController(bus);
    let resolveCommit: ((value: unknown) => void) | undefined;
    let isCurrent = true;
    const commit = vi.fn(() => new Promise((resolve) => {
      resolveCommit = resolve;
    }));
    const status = vi.fn(async () => ({
      session: {
        request_scope_epoch: "api:3",
        session_epoch: "other@3",
        session_id: "session-other",
      },
    }));
    const importListener = vi.fn();
    resources.subscribe(PERSISTENCE_IMPORTS_PATH, importListener);
    const initialLayout = layout.get();
    const operation = registry.execute("study.import-state", {
      api: {
        persistence: { imports: { commit } },
        sessions: { current: { status } },
      } as never,
      input: { fmsBase64: "Zm1z", restoreMode: "resume" },
      isCurrentSessionScope: () => isCurrent,
      layout,
      resources,
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
      source: "test",
    });

    await Promise.resolve();
    expect(commit).toHaveBeenCalledWith({
      fms_base64: "Zm1z",
      restore_mode: "resume",
    }, {
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
    });

    isCurrent = false;
    resolveCommit?.({
      restore_class: "logical_resume",
      session_id: "session-imported",
      ui_state: {
        kernel_layout: { activeModuleTab: "study" },
        version: 1,
        workspace_layout: null,
      },
      warnings: [],
    });
    const result = await operation;

    expect(result.status).toBe("cancelled");
    expect(layout.get()).toEqual(initialLayout);
    expect(importListener).not.toHaveBeenCalled();
    expect(resources.getRevision(PERSISTENCE_IMPORTS_PATH)).toBeNull();
  });

  it("imports state through the persistence facade and invalidates restored session resources", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    const resources = new ResourceInvalidationController(bus);
    const inspect = vi.fn(async () => ({
      inspection: {
        created_at: "2026-05-15T00:00:00Z",
        created_by_version: "test",
        format_version: "1",
        name: "Imported session",
        profile: "resume",
        restore_class: "logical_resume",
        run_count: 1,
        saved_at: "2026-05-15T00:00:00Z",
        session_id: "session-imported",
        total_size_bytes: 128,
        warnings: [],
      },
    }));
    let isCurrent = true;
    const commit = vi.fn(async () => {
      isCurrent = false;
      return {
      restore_class: "logical_resume",
      session_id: "session-imported",
      ui_state: {
        kernel_layout: {
          activeModuleTab: "study",
          activeViewportMainModuleId: "analysis-plots",
          focusedSlot: "panel-right",
          panelVisible: {
            bottom: false,
            left: false,
            right: true,
          },
        },
        version: 1,
        workspace_layout: null,
      },
      warnings: [],
      };
    });
    const status = vi.fn(async () => ({
      session: {
        request_scope_epoch: "api:2",
        session_epoch: "session-imported@2",
        session_id: "session-imported",
      },
    }));
    const fieldVectorKey = `${DATA_FIELD_VECTOR_PATH.replace(
      "{quantity_id}",
      "m",
    )}?component=full`;
    const fieldVectorListener = vi.fn();
    resources.subscribe(fieldVectorKey, fieldVectorListener);

    const result = await registry.execute("study.import-state", {
      api: {
        persistence: {
          imports: { commit, inspect },
        },
        sessions: { current: { status } },
      } as never,
      input: {
        fmsBase64: "Zm1z",
        restoreMode: "resume",
      },
      layout,
      resources,
      isCurrentSessionScope: () => isCurrent,
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
      source: "test",
    });

    expect(result).toEqual({
      message: "State imported from session-imported.",
      status: "completed",
    });
    expect(inspect).not.toHaveBeenCalled();
    expect(commit).toHaveBeenCalledWith({
      fms_base64: "Zm1z",
      restore_mode: "resume",
    }, {
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
    });
    expect(resources.getRevision(PERSISTENCE_IMPORTS_PATH)).toBe(
      "session-imported",
    );
    expect(resources.getRevision(SESSION_STATUS_RESOURCE_KEY)).toBe(
      "session-imported",
    );
    expect(resources.getRevision(DATA_FIELDS_PATH)).toBe("session-imported");
    expect(resources.getRevision(DATA_SCALARS_PATH)).toBe("session-imported");
    expect(resources.getRevision(VISUALIZATION_STATE_PATH)).toBe(
      "session-imported",
    );
    expect(fieldVectorListener).toHaveBeenCalledWith("session-imported");
    expect(layout.get()).toMatchObject({
      activeModuleTab: "study",
      activeViewportMainModuleId: "analysis-plots",
      focusedSlot: "panel-right",
      panelVisible: {
        bottom: false,
        left: false,
        right: true,
      },
    });
  });

  it("switches a real ControlRoomApi to the imported session before verifying status and applying UI state", async () => {
    clearPendingTabSessionReplacement();
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    const resources = new ResourceInvalidationController(bus);
    const requests: Array<{ method: string; url: string }> = [];

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      expectedApiInstance: null,
      fetchImpl: async (input, init) => {
        const url = input instanceof Request ? input.url : String(input);
        const method = init?.method ?? (input instanceof Request ? input.method : "GET");
        requests.push({ method, url });
        const headers = {
          "content-type": "application/json",
          [API_CONTRACT_VERSION_HEADER]: EXPECTED_API_CONTRACT_VERSION,
        };
        if (method === "POST" && url.endsWith("/v2/sessions/session-a/persistence/imports")) {
          return new Response(
            JSON.stringify({
              restore_class: "logical_resume",
              session_id: "session-b",
              ui_state: {
                kernel_layout: {
                  activeModuleTab: "study",
                  activeViewportMainModuleId: "analysis-plots",
                  focusedSlot: "panel-right",
                  panelVisible: {
                    bottom: false,
                    left: false,
                    right: true,
                  },
                },
                version: 1,
                workspace_layout: null,
              },
              warnings: [],
            }),
            { headers, status: 200 },
          );
        }
        if (method === "GET" && url.endsWith("/v2/sessions/session-b/status")) {
          return new Response(
            JSON.stringify({
              session: {
                request_scope_epoch: "api:2",
                session_epoch: "session-b@1",
                session_id: "session-b",
              },
            }),
            { headers, status: 200 },
          );
        }
        return new Response(
          JSON.stringify({ code: "session_not_found", message: `Unexpected request: ${method} ${url}` }),
          { headers, status: 404 },
        );
      },
      sessionId: "session-a",
    });

    try {
      const result = await registry.execute("study.import-state", {
        api,
        input: {
          fmsBase64: "Zm1z",
          restoreMode: "resume",
        },
        layout,
        resources,
        sessionScopeKey: "session=session-a&epoch=session-a%401&request_scope_epoch=api%3A1",
        source: "test",
      });

      expect(result).toEqual({
        message: "State imported from session-b.",
        status: "completed",
      });
      expect(api.getActiveSessionId()).toBe("session-b");
      expect(requests).toEqual([
        {
          method: "POST",
          url: "http://127.0.0.1:8765/v2/sessions/session-a/persistence/imports",
        },
        {
          method: "GET",
          url: "http://127.0.0.1:8765/v2/sessions/session-b/status",
        },
      ]);
      expect(
        requests.some((req) => req.url.includes("/v2/sessions/session-a/status")),
      ).toBe(false);
      expect(consumePendingTabSessionReplacement("session-a", "session-b")).toBe(true);
      expect(resources.getRevision(SESSIONS_PATH)).toBe("session-b");
      expect(resources.getRevision(SESSION_STATUS_RESOURCE_KEY)).toBe("session-b");
      expect(resources.getRevision(PERSISTENCE_IMPORTS_PATH)).toBe("session-b");
      expect(layout.get()).toMatchObject({
        activeModuleTab: "study",
        activeViewportMainModuleId: "analysis-plots",
        focusedSlot: "panel-right",
        panelVisible: {
          bottom: false,
          left: false,
          right: true,
        },
      });
    } finally {
      clearPendingTabSessionReplacement();
    }
  });

  it("does not hijack another active session when the user switches tabs while study.import-state is in flight", async () => {
    clearPendingTabSessionReplacement();
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    const initialLayout = layout.get();
    const resources = new ResourceInvalidationController(bus);
    const requests: Array<{ method: string; url: string }> = [];
    let resolveImportResponse: ((response: Response) => void) | undefined;

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      expectedApiInstance: null,
      fetchImpl: async (input, init) => {
        const url = input instanceof Request ? input.url : String(input);
        const method = init?.method ?? (input instanceof Request ? input.method : "GET");
        requests.push({ method, url });
        if (method === "POST" && url.endsWith("/v2/sessions/session-a/persistence/imports")) {
          return new Promise<Response>((resolve) => {
            resolveImportResponse = resolve;
          });
        }
        return new Response(
          JSON.stringify({ code: "unexpected", message: `Unexpected request: ${method} ${url}` }),
          {
            headers: {
              "content-type": "application/json",
              [API_CONTRACT_VERSION_HEADER]: EXPECTED_API_CONTRACT_VERSION,
            },
            status: 500,
          },
        );
      },
      sessionId: "session-a",
    });

    try {
      const pending = registry.execute("study.import-state", {
        api,
        input: {
          fmsBase64: "Zm1z",
          restoreMode: "resume",
        },
        layout,
        resources,
        sessionScopeKey: "session=session-a&epoch=session-a%401&request_scope_epoch=api%3A1",
        source: "test",
      });

      await vi.waitFor(() => {
        expect(resolveImportResponse).toBeDefined();
      });

      // User navigates to session-c while the import commit is still in flight.
      api.setActiveSessionId("session-c");

      resolveImportResponse?.(
        new Response(
          JSON.stringify({
            restore_class: "logical_resume",
            session_id: "session-b",
            ui_state: {
              kernel_layout: {
                activeModuleTab: "study",
                activeViewportMainModuleId: "analysis-plots",
                focusedSlot: "panel-right",
                panelVisible: { bottom: false, left: false, right: true },
              },
              version: 1,
              workspace_layout: null,
            },
            warnings: [],
          }),
          {
            headers: {
              "content-type": "application/json",
              [API_CONTRACT_VERSION_HEADER]: EXPECTED_API_CONTRACT_VERSION,
            },
            status: 200,
          },
        ),
      );

      const result = await pending;

      expect(result.status).toBe("cancelled");
      expect(api.getActiveSessionId()).toBe("session-c");
      expect(requests).toEqual([
        {
          method: "POST",
          url: "http://127.0.0.1:8765/v2/sessions/session-a/persistence/imports",
        },
      ]);
      expect(consumePendingTabSessionReplacement("session-a", "session-b")).toBe(false);
      expect(layout.get()).toEqual(initialLayout);
      expect(resources.getRevision(SESSIONS_PATH)).toBe("session-b");
      expect(resources.getRevision(PERSISTENCE_IMPORTS_PATH)).toBeNull();
    } finally {
      clearPendingTabSessionReplacement();
    }
  });

  it("cancels study.import-state and does not apply ui_state when returning to lobby during GET B/status", async () => {
    clearPendingTabSessionReplacement();
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    const initialLayout = layout.get();
    const resources = new ResourceInvalidationController(bus);
    let resolveStatusResponse: ((response: Response) => void) | undefined;
    const responseHeaders = {
      "content-type": "application/json",
      [API_CONTRACT_VERSION_HEADER]: EXPECTED_API_CONTRACT_VERSION,
    };

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      expectedApiInstance: null,
      fetchImpl: async (input, init) => {
        const url = input instanceof Request ? input.url : String(input);
        const method = init?.method ?? (input instanceof Request ? input.method : "GET");
        if (method === "POST" && url.endsWith("/v2/sessions/session-a/persistence/imports")) {
          return new Response(
            JSON.stringify({
              restore_class: "logical_resume",
              session_id: "session-b",
              ui_state: {
                kernel_layout: {
                  activeModuleTab: "study",
                  activeViewportMainModuleId: "analysis-plots",
                  focusedSlot: "panel-right",
                  panelVisible: { bottom: false, left: false, right: true },
                },
                version: 1,
                workspace_layout: null,
              },
              warnings: [],
            }),
            { headers: responseHeaders, status: 200 },
          );
        }
        if (method === "GET" && url.endsWith("/v2/sessions/session-b/status")) {
          return new Promise<Response>((resolve) => {
            resolveStatusResponse = resolve;
          });
        }
        return new Response(
          JSON.stringify({ code: "unexpected", message: `Unexpected request: ${method} ${url}` }),
          { headers: responseHeaders, status: 500 },
        );
      },
      sessionId: "session-a",
    });

    try {
      const pending = registry.execute("study.import-state", {
        api,
        input: {
          fmsBase64: "Zm1z",
          restoreMode: "resume",
        },
        layout,
        resources,
        sessionScopeKey: "session=session-a&epoch=session-a%401&request_scope_epoch=api%3A1",
        source: "test",
      });

      await vi.waitFor(() => {
        expect(resolveStatusResponse).toBeDefined();
      });

      // User returns to lobby (null active session) while GET /v2/sessions/session-b/status is in flight.
      api.setActiveSessionId(null);

      resolveStatusResponse?.(
        new Response(
          JSON.stringify({
            session: {
              request_scope_epoch: "api:2",
              session_epoch: "session-b@1",
              session_id: "session-b",
            },
          }),
          { headers: responseHeaders, status: 200 },
        ),
      );

      const result = await pending;

      expect(result.status).toBe("cancelled");
      expect(api.getActiveSessionId()).toBeNull();
      expect(layout.get()).toEqual(initialLayout);
      expect(resources.getRevision(SESSIONS_PATH)).toBe("session-b");
      expect(resources.getRevision(PERSISTENCE_IMPORTS_PATH)).toBeNull();
    } finally {
      clearPendingTabSessionReplacement();
    }
  });

  it("cancels study.import-state and does not apply ui_state when navigating B -> lobby -> B during GET B/status", async () => {
    clearPendingTabSessionReplacement();
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    const initialLayout = layout.get();
    const resources = new ResourceInvalidationController(bus);
    let resolveStatusResponse: ((response: Response) => void) | undefined;
    const responseHeaders = {
      "content-type": "application/json",
      [API_CONTRACT_VERSION_HEADER]: EXPECTED_API_CONTRACT_VERSION,
    };

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      expectedApiInstance: null,
      fetchImpl: async (input, init) => {
        const url = input instanceof Request ? input.url : String(input);
        const method = init?.method ?? (input instanceof Request ? input.method : "GET");
        if (method === "POST" && url.endsWith("/v2/sessions/session-a/persistence/imports")) {
          return new Response(
            JSON.stringify({
              restore_class: "logical_resume",
              session_id: "session-b",
              ui_state: {
                kernel_layout: {
                  activeModuleTab: "study",
                  activeViewportMainModuleId: "analysis-plots",
                  focusedSlot: "panel-right",
                  panelVisible: { bottom: false, left: false, right: true },
                },
                version: 1,
                workspace_layout: null,
              },
              warnings: [],
            }),
            { headers: responseHeaders, status: 200 },
          );
        }
        if (method === "GET" && url.endsWith("/v2/sessions/session-b/status")) {
          return new Promise<Response>((resolve) => {
            resolveStatusResponse = resolve;
          });
        }
        return new Response(
          JSON.stringify({ code: "unexpected", message: `Unexpected request: ${method} ${url}` }),
          { headers: responseHeaders, status: 500 },
        );
      },
      sessionId: "session-a",
    });

    try {
      const pending = registry.execute("study.import-state", {
        api,
        input: {
          fmsBase64: "Zm1z",
          restoreMode: "resume",
        },
        layout,
        resources,
        sessionScopeKey: "session=session-a&epoch=session-a%401&request_scope_epoch=api%3A1",
        source: "test",
      });

      await vi.waitFor(() => {
        expect(resolveStatusResponse).toBeDefined();
      });

      // User navigates B -> lobby (null) -> B while GET /v2/sessions/session-b/status is in flight.
      api.setActiveSessionId(null);
      api.setActiveSessionId("session-b");

      resolveStatusResponse?.(
        new Response(
          JSON.stringify({
            session: {
              request_scope_epoch: "api:2",
              session_epoch: "session-b@1",
              session_id: "session-b",
            },
          }),
          { headers: responseHeaders, status: 200 },
        ),
      );

      const result = await pending;

      expect(result.status).toBe("cancelled");
      expect(api.getActiveSessionId()).toBe("session-b");
      expect(layout.get()).toEqual(initialLayout);
      expect(resources.getRevision(SESSIONS_PATH)).toBe("session-b");
      expect(resources.getRevision(PERSISTENCE_IMPORTS_PATH)).toBeNull();
    } finally {
      clearPendingTabSessionReplacement();
    }
  });

  it("cancels study.import-state and does not apply ui_state when switching remote -> local -> same remote during GET B/status", async () => {
    clearPendingTabSessionReplacement();
    remoteBackends.resetForTests();
    microLabModule.setEnabled(true);
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    const initialLayout = layout.get();
    const resources = new ResourceInvalidationController(bus);
    let resolveStatusResponse: ((response: Response) => void) | undefined;
    const responseHeaders = {
      "content-type": "application/json",
      [API_CONTRACT_VERSION_HEADER]: EXPECTED_API_CONTRACT_VERSION,
    };

    const remoteConnection = remoteBackends.connect({
      activeSessionId: "session-a",
      baseUrl: "https://hpc.example.org/backend_1",
      kind: "microlab",
      useCredentials: true,
    });

    const api = new ControlRoomApi({
      baseUrl: remoteConnection.baseUrl,
      credentialsMode: "include",
      expectedApiInstance: null,
      fetchImpl: async (input, init) => {
        const url = input instanceof Request ? input.url : String(input);
        const method = init?.method ?? (input instanceof Request ? input.method : "GET");
        if (method === "POST" && url.endsWith("/v2/sessions/session-a/persistence/imports")) {
          return new Response(
            JSON.stringify({
              restore_class: "logical_resume",
              session_id: "session-b",
              ui_state: {
                kernel_layout: {
                  activeModuleTab: "study",
                  activeViewportMainModuleId: "analysis-plots",
                  focusedSlot: "panel-right",
                  panelVisible: { bottom: false, left: false, right: true },
                },
                version: 1,
                workspace_layout: null,
              },
              warnings: [],
            }),
            { headers: responseHeaders, status: 200 },
          );
        }
        if (method === "GET" && url.endsWith("/v2/sessions/session-b/status")) {
          return new Promise<Response>((resolve) => {
            resolveStatusResponse = resolve;
          });
        }
        return new Response(
          JSON.stringify({ code: "unexpected", message: `Unexpected request: ${method} ${url}` }),
          { headers: responseHeaders, status: 500 },
        );
      },
      sessionId: "session-a",
    });

    try {
      const pending = registry.execute("study.import-state", {
        api,
        input: {
          fmsBase64: "Zm1z",
          restoreMode: "resume",
        },
        layout,
        resources,
        sessionScopeKey: "session=session-a&epoch=session-a%401&request_scope_epoch=api%3A1",
        source: "test",
      });

      await vi.waitFor(() => {
        expect(resolveStatusResponse).toBeDefined();
      });

      // User switches remote -> local tab -> back to the same remote tab while GET B/status is in flight.
      remoteBackends.activate(null);
      remoteBackends.activate(remoteConnection.id);

      resolveStatusResponse?.(
        new Response(
          JSON.stringify({
            session: {
              request_scope_epoch: "api:2",
              session_epoch: "session-b@1",
              session_id: "session-b",
            },
          }),
          { headers: responseHeaders, status: 200 },
        ),
      );

      const result = await pending;

      expect(result.status).toBe("cancelled");
      expect(layout.get()).toEqual(initialLayout);
      expect(resources.getRevision(SESSIONS_PATH)).toBe("session-b");
      expect(resources.getRevision(PERSISTENCE_IMPORTS_PATH)).toBeNull();
    } finally {
      remoteBackends.resetForTests();
      microLabModule.setEnabled(false);
      clearPendingTabSessionReplacement();
    }
  });

  it("cancels study.import-state and does not apply ui_state when switching local -> remote -> local during GET B/status", async () => {
    clearPendingTabSessionReplacement();
    remoteBackends.resetForTests();
    microLabModule.setEnabled(true);
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    const initialLayout = layout.get();
    const resources = new ResourceInvalidationController(bus);
    let resolveStatusResponse: ((response: Response) => void) | undefined;
    const responseHeaders = {
      "content-type": "application/json",
      [API_CONTRACT_VERSION_HEADER]: EXPECTED_API_CONTRACT_VERSION,
    };

    const remoteConnection = remoteBackends.connect({
      activeSessionId: "remote-session-1",
      baseUrl: "https://hpc.example.org/backend_2",
      kind: "microlab",
      useCredentials: true,
    });
    // Start on the local tab.
    remoteBackends.activate(null);

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      expectedApiInstance: null,
      fetchImpl: async (input, init) => {
        const url = input instanceof Request ? input.url : String(input);
        const method = init?.method ?? (input instanceof Request ? input.method : "GET");
        if (method === "POST" && url.endsWith("/v2/sessions/session-a/persistence/imports")) {
          return new Response(
            JSON.stringify({
              restore_class: "logical_resume",
              session_id: "session-b",
              ui_state: {
                kernel_layout: {
                  activeModuleTab: "study",
                  activeViewportMainModuleId: "analysis-plots",
                  focusedSlot: "panel-right",
                  panelVisible: { bottom: false, left: false, right: true },
                },
                version: 1,
                workspace_layout: null,
              },
              warnings: [],
            }),
            { headers: responseHeaders, status: 200 },
          );
        }
        if (method === "GET" && url.endsWith("/v2/sessions/session-b/status")) {
          return new Promise<Response>((resolve) => {
            resolveStatusResponse = resolve;
          });
        }
        return new Response(
          JSON.stringify({ code: "unexpected", message: `Unexpected request: ${method} ${url}` }),
          { headers: responseHeaders, status: 500 },
        );
      },
      sessionId: "session-a",
    });

    try {
      const pending = registry.execute("study.import-state", {
        api,
        input: {
          fmsBase64: "Zm1z",
          restoreMode: "resume",
        },
        layout,
        resources,
        sessionScopeKey: "session=session-a&epoch=session-a%401&request_scope_epoch=api%3A1",
        source: "test",
      });

      await vi.waitFor(() => {
        expect(resolveStatusResponse).toBeDefined();
      });

      // User switches local -> remote tab -> back to local tab while GET B/status is in flight.
      remoteBackends.activate(remoteConnection.id);
      remoteBackends.activate(null);

      resolveStatusResponse?.(
        new Response(
          JSON.stringify({
            session: {
              request_scope_epoch: "api:2",
              session_epoch: "session-b@1",
              session_id: "session-b",
            },
          }),
          { headers: responseHeaders, status: 200 },
        ),
      );

      const result = await pending;

      expect(result.status).toBe("cancelled");
      expect(layout.get()).toEqual(initialLayout);
      expect(resources.getRevision(SESSIONS_PATH)).toBe("session-b");
      expect(resources.getRevision(PERSISTENCE_IMPORTS_PATH)).toBeNull();
    } finally {
      remoteBackends.resetForTests();
      microLabModule.setEnabled(false);
      clearPendingTabSessionReplacement();
    }
  });

  it("cancels study.import-state and does not apply ui_state when the owning workspace unmounts during GET B/status", async () => {
    clearPendingTabSessionReplacement();
    remoteBackends.resetForTests();
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    const initialLayout = layout.get();
    const resources = new ResourceInvalidationController(bus);
    const workspaceAbort = new AbortController();
    let statusStarted = false;
    const responseHeaders = {
      "content-type": "application/json",
      [API_CONTRACT_VERSION_HEADER]: EXPECTED_API_CONTRACT_VERSION,
    };

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      expectedApiInstance: null,
      fetchImpl: async (input, init) => {
        const url = input instanceof Request ? input.url : String(input);
        const method = init?.method ?? (input instanceof Request ? input.method : "GET");
        if (method === "POST" && url.endsWith("/v2/sessions/session-a/persistence/imports")) {
          return new Response(
            JSON.stringify({
              restore_class: "logical_resume",
              session_id: "session-b",
              ui_state: {
                kernel_layout: {
                  activeModuleTab: "study",
                  activeViewportMainModuleId: "analysis-plots",
                  focusedSlot: "panel-right",
                  panelVisible: { bottom: false, left: false, right: true },
                },
                version: 1,
                workspace_layout: null,
              },
              warnings: [],
            }),
            { headers: responseHeaders, status: 200 },
          );
        }
        if (method === "GET" && url.endsWith("/v2/sessions/session-b/status")) {
          statusStarted = true;
          return new Promise<Response>((_resolve, reject) => {
            init?.signal?.addEventListener("abort", () => {
              reject(new DOMException("Aborted", "AbortError"));
            });
          });
        }
        return new Response(
          JSON.stringify({ code: "unexpected", message: `Unexpected request: ${method} ${url}` }),
          { headers: responseHeaders, status: 500 },
        );
      },
      sessionId: "session-a",
    });

    try {
      const pending = registry.execute("study.import-state", {
        api,
        input: {
          fmsBase64: "Zm1z",
          restoreMode: "resume",
        },
        layout,
        resources,
        sessionScopeKey: "session=session-a&epoch=session-a%401&request_scope_epoch=api%3A1",
        signal: workspaceAbort.signal,
        source: "test",
      });

      await vi.waitFor(() => {
        expect(statusStarted).toBe(true);
      });

      workspaceAbort.abort();

      const result = await pending;

      expect(result.status).toBe("cancelled");
      expect(layout.get()).toEqual(initialLayout);
      expect(resources.getRevision(SESSIONS_PATH)).toBe("session-b");
      expect(resources.getRevision(PERSISTENCE_IMPORTS_PATH)).toBeNull();
    } finally {
      remoteBackends.resetForTests();
      clearPendingTabSessionReplacement();
    }
  });

  it("cancels study.import-state before switching active session when user opens Home while imports.commit is in flight", async () => {
    clearPendingTabSessionReplacement();
    remoteBackends.resetForTests();
    resetLocalViewStateForTests();
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    const initialLayout = layout.get();
    const resources = new ResourceInvalidationController(bus);
    let resolveCommitResponse: ((response: Response) => void) | undefined;
    let statusRequested = false;
    const responseHeaders = {
      "content-type": "application/json",
      [API_CONTRACT_VERSION_HEADER]: EXPECTED_API_CONTRACT_VERSION,
    };

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      expectedApiInstance: null,
      fetchImpl: async (input, init) => {
        const url = input instanceof Request ? input.url : String(input);
        const method = init?.method ?? (input instanceof Request ? input.method : "GET");
        if (method === "POST" && url.endsWith("/v2/sessions/session-a/persistence/imports")) {
          return new Promise<Response>((resolve) => {
            resolveCommitResponse = resolve;
          });
        }
        if (method === "GET" && url.includes("/status")) {
          statusRequested = true;
        }
        return new Response(
          JSON.stringify({ code: "unexpected", message: `Unexpected request: ${method} ${url}` }),
          { headers: responseHeaders, status: 500 },
        );
      },
      sessionId: "session-a",
    });

    try {
      const pending = registry.execute("study.import-state", {
        api,
        input: {
          fmsBase64: "Zm1z",
          restoreMode: "resume",
        },
        layout,
        resources,
        sessionScopeKey: "session=session-a&epoch=session-a%401&request_scope_epoch=api%3A1",
        source: "test",
      });

      await vi.waitFor(() => {
        expect(resolveCommitResponse).toBeDefined();
      });

      // User opens Home while POST imports.commit is still in flight.
      homeView.open();
      expect(homeView.getSnapshot().open).toBe(true);

      resolveCommitResponse?.(
        new Response(
          JSON.stringify({
            restore_class: "logical_resume",
            session_id: "session-b",
            ui_state: {
              kernel_layout: {
                activeModuleTab: "study",
                activeViewportMainModuleId: "analysis-plots",
                focusedSlot: "panel-right",
                panelVisible: { bottom: false, left: false, right: true },
              },
              version: 1,
              workspace_layout: null,
            },
            warnings: [],
          }),
          { headers: responseHeaders, status: 200 },
        ),
      );

      const result = await pending;

      expect(result.status).toBe("cancelled");
      expect(homeView.getSnapshot().open).toBe(true);
      expect(api.getActiveSessionId()).toBe("session-a");
      expect(statusRequested).toBe(false);
      expect(layout.get()).toEqual(initialLayout);
      expect(resources.getRevision(SESSIONS_PATH)).toBe("session-b");
      expect(resources.getRevision(PERSISTENCE_IMPORTS_PATH)).toBeNull();
    } finally {
      resetLocalViewStateForTests();
      remoteBackends.resetForTests();
      clearPendingTabSessionReplacement();
    }
  });

  it("cancels study.import-state and does not apply ui_state when user switches to Home, Preview, Analyze, Instance tab, or cycles Home during GET B/status", async () => {
    const scenarios: ReadonlyArray<{
      readonly name: string;
      readonly trigger: () => void;
      readonly verifyAfter: () => void;
    }> = [
      {
        name: "session -> Home",
        trigger: () => {
          homeView.open();
        },
        verifyAfter: () => {
          expect(homeView.getSnapshot().open).toBe(true);
        },
      },
      {
        name: "session -> Preview",
        trigger: () => {
          sessionPreviewSelection.select("prev-1");
        },
        verifyAfter: () => {
          expect(sessionPreviewSelection.getSnapshot()).toBe("prev-1");
        },
      },
      {
        name: "session -> Home -> session",
        trigger: () => {
          homeView.open();
          homeView.close();
        },
        verifyAfter: () => {
          expect(homeView.getSnapshot().open).toBe(false);
        },
      },
      {
        name: "session -> Analyze tab",
        trigger: () => {
          analyzeSessionTabs.openNew({ mode: "empty-session", title: "Analyze Check" });
        },
        verifyAfter: () => {
          expect(analyzeSessionTabs.getSnapshot().activeTabId).not.toBeNull();
        },
      },
      {
        name: "session -> peer Instance tab",
        trigger: () => {
          instanceTabs.open(3105);
        },
        verifyAfter: () => {
          expect(instanceTabs.getSnapshot().activePort).toBe(3105);
        },
      },
    ];

    const responseHeaders = {
      "content-type": "application/json",
      [API_CONTRACT_VERSION_HEADER]: EXPECTED_API_CONTRACT_VERSION,
    };

    for (const scenario of scenarios) {
      clearPendingTabSessionReplacement();
      remoteBackends.resetForTests();
      resetLocalViewStateForTests();
      const registry = registryWithStudyRuntimeCommands();
      const bus = new EventBus<KernelEventMap>();
      const layout = new LayoutController(bus);
      const initialLayout = layout.get();
      const resources = new ResourceInvalidationController(bus);
      let resolveStatusResponse: ((response: Response) => void) | undefined;

      const api = new ControlRoomApi({
        baseUrl: "http://127.0.0.1:8765",
        expectedApiInstance: null,
        fetchImpl: async (input, init) => {
          const url = input instanceof Request ? input.url : String(input);
          const method = init?.method ?? (input instanceof Request ? input.method : "GET");
          if (method === "POST" && url.endsWith("/v2/sessions/session-a/persistence/imports")) {
            return new Response(
              JSON.stringify({
                restore_class: "logical_resume",
                session_id: "session-b",
                ui_state: {
                  kernel_layout: {
                    activeModuleTab: "study",
                    activeViewportMainModuleId: "analysis-plots",
                    focusedSlot: "panel-right",
                    panelVisible: { bottom: false, left: false, right: true },
                  },
                  version: 1,
                  workspace_layout: null,
                },
                warnings: [],
              }),
              { headers: responseHeaders, status: 200 },
            );
          }
          if (method === "GET" && url.endsWith("/v2/sessions/session-b/status")) {
            return new Promise<Response>((resolve) => {
              resolveStatusResponse = resolve;
            });
          }
          return new Response(
            JSON.stringify({ code: "unexpected", message: `Unexpected request: ${method} ${url}` }),
            { headers: responseHeaders, status: 500 },
          );
        },
        sessionId: "session-a",
      });

      try {
        const pending = registry.execute("study.import-state", {
          api,
          input: {
            fmsBase64: "Zm1z",
            restoreMode: "resume",
          },
          layout,
          resources,
          sessionScopeKey: "session=session-a&epoch=session-a%401&request_scope_epoch=api%3A1",
          source: "test",
        });

        await vi.waitFor(() => {
          expect(resolveStatusResponse).toBeDefined();
        });

        scenario.trigger();

        resolveStatusResponse?.(
          new Response(
            JSON.stringify({
              session: {
                request_scope_epoch: "api:2",
                session_epoch: "session-b@1",
                session_id: "session-b",
              },
            }),
            { headers: responseHeaders, status: 200 },
          ),
        );

        const result = await pending;

        expect(result.status, scenario.name).toBe("cancelled");
        scenario.verifyAfter();
        expect(layout.get(), scenario.name).toEqual(initialLayout);
        expect(resources.getRevision(SESSIONS_PATH), scenario.name).toBe("session-b");
        expect(resources.getRevision(PERSISTENCE_IMPORTS_PATH), scenario.name).toBeNull();
      } finally {
        resetLocalViewStateForTests();
        remoteBackends.resetForTests();
        clearPendingTabSessionReplacement();
      }
    }
  });

  it("completes study.import-state and applies ui_state when started from Home and shell auto-closes Home on session B activation", async () => {
    clearPendingTabSessionReplacement();
    remoteBackends.resetForTests();
    resetLocalViewStateForTests();
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    const resources = new ResourceInvalidationController(bus);
    let resolveStatusResponse: ((response: Response) => void) | undefined;
    const responseHeaders = {
      "content-type": "application/json",
      [API_CONTRACT_VERSION_HEADER]: EXPECTED_API_CONTRACT_VERSION,
    };

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      expectedApiInstance: null,
      fetchImpl: async (input, init) => {
        const url = input instanceof Request ? input.url : String(input);
        const method = init?.method ?? (input instanceof Request ? input.method : "GET");
        if (method === "POST" && url.endsWith("/v2/sessions/session-a/persistence/imports")) {
          return new Response(
            JSON.stringify({
              restore_class: "logical_resume",
              session_id: "session-b",
              ui_state: {
                kernel_layout: {
                  activeModuleTab: "study",
                  activeViewportMainModuleId: "analysis-plots",
                  focusedSlot: "panel-right",
                  panelVisible: { bottom: false, left: false, right: true },
                },
                version: 1,
                workspace_layout: null,
              },
              warnings: [],
            }),
            { headers: responseHeaders, status: 200 },
          );
        }
        if (method === "GET" && url.endsWith("/v2/sessions/session-b/status")) {
          return new Promise<Response>((resolve) => {
            resolveStatusResponse = resolve;
          });
        }
        return new Response(
          JSON.stringify({ code: "unexpected", message: `Unexpected request: ${method} ${url}` }),
          { headers: responseHeaders, status: 500 },
        );
      },
      sessionId: "session-a",
    });

    // Mirror WorkspaceShellClient auto-closing Home when session B becomes active
    // before study.import-state's own GET B/status request resolves.
    const unsubscribeSession = api.subscribeActiveSessionId((nextSessionId) => {
      if (nextSessionId === "session-b") {
        homeView.closeForActiveSession();
      }
    });

    try {
      // User opens Home while session A is active, then runs Restore Runtime State.
      homeView.open();
      expect(homeView.getSnapshot().open).toBe(true);

      const pending = registry.execute("study.import-state", {
        api,
        input: {
          fmsBase64: "Zm1z",
          restoreMode: "resume",
        },
        layout,
        resources,
        sessionScopeKey: "session=session-a&epoch=session-a%401&request_scope_epoch=api%3A1",
        source: "test",
      });

      await vi.waitFor(() => {
        expect(resolveStatusResponse).toBeDefined();
      });

      // Shell already auto-closed Home when session B activated.
      expect(homeView.getSnapshot().open).toBe(false);
      expect(api.getActiveSessionId()).toBe("session-b");

      resolveStatusResponse?.(
        new Response(
          JSON.stringify({
            session: {
              request_scope_epoch: "api:2",
              session_epoch: "session-b@1",
              session_id: "session-b",
            },
          }),
          { headers: responseHeaders, status: 200 },
        ),
      );

      const result = await pending;

      expect(result.status).toBe("completed");
      expect(homeView.getSnapshot().open).toBe(false);
      expect(layout.get().activeModuleTab).toBe("study");
      expect(layout.get().activeViewportMainModuleId).toBe("analysis-plots");
      expect(layout.get().focusedSlot).toBe("panel-right");
      expect(layout.get().panelVisible).toEqual({ bottom: false, left: false, right: true });
      expect(resources.getRevision(PERSISTENCE_IMPORTS_PATH)).toBe("session-b");
    } finally {
      unsubscribeSession();
      resetLocalViewStateForTests();
      remoteBackends.resetForTests();
      clearPendingTabSessionReplacement();
    }
  });

  it("cancels study.import-state started from Home when the user explicitly closes Home during GET B/status", async () => {
    clearPendingTabSessionReplacement();
    remoteBackends.resetForTests();
    resetLocalViewStateForTests();
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    const initialLayout = layout.get();
    const resources = new ResourceInvalidationController(bus);
    let resolveStatusResponse: ((response: Response) => void) | undefined;
    const responseHeaders = {
      "content-type": "application/json",
      [API_CONTRACT_VERSION_HEADER]: EXPECTED_API_CONTRACT_VERSION,
    };

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      expectedApiInstance: null,
      fetchImpl: async (input, init) => {
        const url = input instanceof Request ? input.url : String(input);
        const method = init?.method ?? (input instanceof Request ? input.method : "GET");
        if (method === "POST" && url.endsWith("/v2/sessions/session-a/persistence/imports")) {
          return new Response(
            JSON.stringify({
              restore_class: "logical_resume",
              session_id: "session-b",
              ui_state: {
                kernel_layout: {
                  activeModuleTab: "study",
                  activeViewportMainModuleId: "analysis-plots",
                  focusedSlot: "panel-right",
                  panelVisible: { bottom: false, left: false, right: true },
                },
                version: 1,
                workspace_layout: null,
              },
              warnings: [],
            }),
            { headers: responseHeaders, status: 200 },
          );
        }
        if (method === "GET" && url.endsWith("/v2/sessions/session-b/status")) {
          return new Promise<Response>((resolve) => {
            resolveStatusResponse = resolve;
          });
        }
        return new Response(
          JSON.stringify({ code: "unexpected", message: `Unexpected request: ${method} ${url}` }),
          { headers: responseHeaders, status: 500 },
        );
      },
      sessionId: "session-a",
    });

    try {
      homeView.open();
      const pending = registry.execute("study.import-state", {
        api,
        input: {
          fmsBase64: "Zm1z",
          restoreMode: "resume",
        },
        layout,
        resources,
        sessionScopeKey: "session=session-a&epoch=session-a%401&request_scope_epoch=api%3A1",
        source: "test",
      });

      await vi.waitFor(() => {
        expect(resolveStatusResponse).toBeDefined();
      });

      // Explicit user action closing Home must still cancel the in-flight import.
      homeView.close();

      resolveStatusResponse?.(
        new Response(
          JSON.stringify({
            session: {
              request_scope_epoch: "api:2",
              session_epoch: "session-b@1",
              session_id: "session-b",
            },
          }),
          { headers: responseHeaders, status: 200 },
        ),
      );

      const result = await pending;

      expect(result.status).toBe("cancelled");
      expect(layout.get()).toEqual(initialLayout);
      expect(resources.getRevision(PERSISTENCE_IMPORTS_PATH)).toBeNull();
    } finally {
      resetLocalViewStateForTests();
      remoteBackends.resetForTests();
      clearPendingTabSessionReplacement();
    }
  });

  it("cancels study.import-state started from a live session when the user opens Home during GET B/status even if shell subsequently auto-closes Home", async () => {
    clearPendingTabSessionReplacement();
    remoteBackends.resetForTests();
    resetLocalViewStateForTests();
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    const initialLayout = layout.get();
    const resources = new ResourceInvalidationController(bus);
    let resolveStatusResponse: ((response: Response) => void) | undefined;
    const responseHeaders = {
      "content-type": "application/json",
      [API_CONTRACT_VERSION_HEADER]: EXPECTED_API_CONTRACT_VERSION,
    };

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      expectedApiInstance: null,
      fetchImpl: async (input, init) => {
        const url = input instanceof Request ? input.url : String(input);
        const method = init?.method ?? (input instanceof Request ? input.method : "GET");
        if (method === "POST" && url.endsWith("/v2/sessions/session-a/persistence/imports")) {
          return new Response(
            JSON.stringify({
              restore_class: "logical_resume",
              session_id: "session-b",
              ui_state: {
                kernel_layout: {
                  activeModuleTab: "study",
                  activeViewportMainModuleId: "analysis-plots",
                  focusedSlot: "panel-right",
                  panelVisible: { bottom: false, left: false, right: true },
                },
                version: 1,
                workspace_layout: null,
              },
              warnings: [],
            }),
            { headers: responseHeaders, status: 200 },
          );
        }
        if (method === "GET" && url.endsWith("/v2/sessions/session-b/status")) {
          return new Promise<Response>((resolve) => {
            resolveStatusResponse = resolve;
          });
        }
        return new Response(
          JSON.stringify({ code: "unexpected", message: `Unexpected request: ${method} ${url}` }),
          { headers: responseHeaders, status: 500 },
        );
      },
      sessionId: "session-a",
    });

    try {
      const pending = registry.execute("study.import-state", {
        api,
        input: {
          fmsBase64: "Zm1z",
          restoreMode: "resume",
        },
        layout,
        resources,
        sessionScopeKey: "session=session-a&epoch=session-a%401&request_scope_epoch=api%3A1",
        source: "test",
      });

      await vi.waitFor(() => {
        expect(resolveStatusResponse).toBeDefined();
      });

      // User explicitly opens Home, then shell auto-closes it when B's scope arrives.
      homeView.open();
      homeView.closeForActiveSession();

      resolveStatusResponse?.(
        new Response(
          JSON.stringify({
            session: {
              request_scope_epoch: "api:2",
              session_epoch: "session-b@1",
              session_id: "session-b",
            },
          }),
          { headers: responseHeaders, status: 200 },
        ),
      );

      const result = await pending;

      expect(result.status).toBe("cancelled");
      expect(layout.get()).toEqual(initialLayout);
      expect(resources.getRevision(PERSISTENCE_IMPORTS_PATH)).toBeNull();
    } finally {
      resetLocalViewStateForTests();
      remoteBackends.resetForTests();
      clearPendingTabSessionReplacement();
    }
  });

  it("gates runtime controls from resource-backed runtime state", () => {
    const registry = registryWithStudyRuntimeCommands();
    const api = {} as never;
    const runningContext = {
      api,
      resourceData: runtimeResourceData({
        activeStageIndex: 1,
        runtimeState: "running",
      }),
      source: "test" as const,
    };
    const pausedContext = {
      api,
      resourceData: runtimeResourceData({
        activeStageIndex: 1,
        runtimeState: "paused",
      }),
      source: "test" as const,
    };
    const idleContext = {
      api,
      resourceData: runtimeResourceData(),
      source: "test" as const,
    };

    expect(registry.isEnabled("study.pause", runningContext)).toBe(true);
    expect(registry.isEnabled("study.resume", runningContext)).toBe(false);
    expect(registry.get("study.resume")?.disabledReason?.(runningContext)).toBe(
      "Runtime is not paused.",
    );
    expect(registry.isEnabled("study.resume", pausedContext)).toBe(true);
    expect(registry.isEnabled("study.stop", pausedContext)).toBe(true);
    expect(registry.isEnabled("study.discard-paused-state", pausedContext)).toBe(
      true,
    );
    expect(registry.isEnabled("study.discard-paused-state", runningContext)).toBe(
      false,
    );
    expect(
      registry
        .get("study.discard-paused-state")
        ?.disabledReason?.(runningContext),
    ).toBe("Runtime is not paused.");
    expect(registry.isEnabled("study.skip", runningContext)).toBe(true);
    expect(registry.isEnabled("study.pause", idleContext)).toBe(false);
    expect(registry.get("study.pause")?.disabledReason?.(idleContext)).toBe(
      "Runtime is not running.",
    );
  });

  it("uses backend runtime control readback when command readiness is published", () => {
    const registry = registryWithStudyRuntimeCommands();
    const context = {
      api: {} as never,
      resourceData: runtimeResourceData({
        activeStageIndex: 1,
        runtimeControls: [
          {
            enabled: false,
            kind: "pause",
            reason: "Runtime backend is draining.",
          },
        ],
        runtimeState: "running",
      }),
      source: "test" as const,
    };

    expect(registry.isEnabled("study.pause", context)).toBe(false);
    expect(registry.get("study.pause")?.disabledReason?.(context)).toBe(
      "Runtime backend is draining.",
    );
  });

  it("does not let stale state-derived backend readiness override fresher solver state", () => {
    const registry = registryWithStudyRuntimeCommands();
    const context = {
      api: {} as never,
      resourceData: runtimeResourceData({
        activeStageIndex: 1,
        runtimeControls: [
          {
            enabled: false,
            kind: "pause",
            reason: "Runtime is not running.",
          },
        ],
        runtimeState: "running",
      }),
      source: "test" as const,
    };

    expect(registry.isEnabled("study.pause", context)).toBe(true);
    expect(registry.get("study.pause")?.disabledReason?.(context)).toBeNull();
  });

  it("marks study runtime commands active from the command queue", () => {
    const registry = registryWithStudyRuntimeCommands();
    const activeStatuses = [
      "accepted",
      "dispatched",
      "pending",
      "queued",
      "running",
    ];
    const inactiveStatuses = ["completed", "failed", "rejected"];
    const commandKinds = [
      ["study.run", "solve"],
      ["study.pause", "pause"],
      ["study.resume", "resume"],
      ["study.stop", "stop"],
      ["study.skip", "skip"],
      ["study.compute-fields", "compute_fields"],
      ["study.compute-energies", "compute_energies"],
    ] as const;

    for (const [commandId, kind] of commandKinds) {
      for (const status of activeStatuses) {
        expect(
          registry.isActive(commandId, {
            api: {} as never,
            resourceData: runtimeResourceData({
              commands: [{ command_id: "cmd-active", kind, status }],
            }),
            source: "test",
          }),
          `${commandId} ${status}`,
        ).toBe(true);
      }

      for (const status of inactiveStatuses) {
        expect(
          registry.isActive(commandId, {
            api: {} as never,
            resourceData: runtimeResourceData({
              commands: [{ command_id: "cmd-inactive", kind, status }],
            }),
            source: "test",
          }),
          `${commandId} ${status}`,
        ).toBe(false);
      }
    }
  });

  it("marks discard active only for explicit discard stop commands", () => {
    const registry = registryWithStudyRuntimeCommands();
    const baseContext = {
      api: {} as never,
      resourceData: runtimeResourceData({
        commands: [
          {
            command_id: "cmd-stop",
            kind: "stop",
            status: "running",
          },
        ],
      }),
      source: "test" as const,
    };
    const discardContext = {
      ...baseContext,
      resourceData: runtimeResourceData({
        commands: [
          {
            command_id: "cmd-discard",
            kind: "stop",
            reason: "discard_paused_state",
            status: "running",
          },
        ],
      }),
    };

    expect(registry.isActive("study.stop", baseContext)).toBe(true);
    expect(registry.isActive("study.discard-paused-state", baseContext)).toBe(
      false,
    );
    expect(registry.isActive("study.discard-paused-state", discardContext)).toBe(
      true,
    );
  });

  it("requires session status before starting compute commands", () => {
    const registry = registryWithStudyRuntimeCommands();
    const api = {} as never;
    const resourceData = { ...runtimeResourceData() };
    delete resourceData[SESSION_STATUS_RESOURCE_KEY];
    const context = {
      api,
      resourceData,
      source: "test" as const,
    };

    expect(registry.isEnabled("study.run", context)).toBe(false);
    expect(registry.get("study.run")?.disabledReason?.(context)).toBe(
      "Session status is unavailable.",
    );
  });

  it("gates compute fields on the active data-plane capability", () => {
    const registry = registryWithStudyRuntimeCommands();
    const context = {
      api: {} as never,
      resourceData: runtimeResourceData({ binaryFields: false }),
      source: "test" as const,
    };

    expect(registry.isEnabled("study.compute-fields", context)).toBe(false);
    expect(
      registry.get("study.compute-fields")?.disabledReason?.(context),
    ).toBe("Field data plane is unavailable.");
  });

  it("blocks runtime start commands while geometry validation has runtime blockers", () => {
    const registry = registryWithStudyRuntimeCommands();
    const context = {
      api: {} as never,
      resourceData: runtimeResourceData({
        geometryValidation: {
          diagnostics: [
            {
              message: "Geometry self-intersection",
              severity: "error",
            },
          ],
        },
        modelReadinessBlocker:
          "Resolve geometry validation blockers before running runtime commands.",
      }),
      source: "test" as const,
    };

    expect(registry.isEnabled("study.run", context)).toBe(false);
    expect(registry.get("study.run")?.disabledReason?.(context)).toBe(
      "Resolve geometry validation blockers before running runtime commands.",
    );
  });

  it("blocks runtime start commands while geometry validation is dirty", () => {
    const registry = registryWithStudyRuntimeCommands();
    const context = {
      api: {} as never,
      resourceData: runtimeResourceData({
        discretization: "fem",
        geometryValidation: { dirty: true, diagnostics: [] },
        meshPipelineStatus: [
          { id: "readiness", label: "Solver Readiness", status: "done" },
        ],
        meshRevision: 5,
      }),
      source: "test" as const,
    };

    expect(registry.isEnabled("study.compute-fields", context)).toBe(false);
    expect(
      registry.get("study.compute-fields")?.disabledReason?.(context),
    ).toBe(
      "Resolve geometry validation blockers before running runtime commands.",
    );
  });

  it("blocks runtime start commands while a mesh build is active", () => {
    const registry = registryWithStudyRuntimeCommands();
    const context = {
      api: {} as never,
      resourceData: runtimeResourceData({
        meshBuildStatus: "running",
        modelReadinessBlocker: "A mesh build is still running.",
      }),
      source: "test" as const,
    };

    expect(registry.isEnabled("study.run", context)).toBe(false);
    expect(registry.get("study.run")?.disabledReason?.(context)).toBe(
      "A mesh build is still running.",
    );

    const pipelineContext = {
      api: {} as never,
      resourceData: {
        ...runtimeResourceData({ modelReadinessBlocker: "A mesh build is still running." }),
        [MESHING_BUILDS_CURRENT_PATH]: {
          mesh_pipeline_status: [
            { id: "generate", label: "Generate", status: "running" },
          ],
        },
      },
      source: "test" as const,
    };

    expect(registry.isEnabled("study.run", pipelineContext)).toBe(false);
  });

  it("blocks runtime start commands for region-owned capability diagnostics", () => {
    const registry = registryWithStudyRuntimeCommands();
    const context = {
      api: {} as never,
      resourceData: runtimeResourceData({
        regionDiagnostics: {
          scene_revision: 3,
          diagnostics: [
            {
              capability_gate: "regions.realized_materialization",
              code: "region_world_frame_materialization_unsupported",
              diagnostic_id: "region:r1:world-frame-materialization",
              message:
                "World-frame authored regions require explicit materialization before execution.",
              owner_object_id: "obj1",
              realization_status: "authored",
              region_id: "r1",
              severity: "warning",
            },
          ],
        },
        modelReadinessBlocker:
          "Region materialization support blocker: World-frame authored regions require explicit materialization before execution.",
      }),
      source: "test" as const,
    };

    expect(registry.isEnabled("study.run", context)).toBe(false);
    expect(registry.get("study.run")?.disabledReason?.(context)).toBe(
      "Region materialization support blocker: World-frame authored regions require explicit materialization before execution.",
    );
  });

  it("does not block runtime start commands for informational region material realization notes", () => {
    const registry = registryWithStudyRuntimeCommands();
    const context = {
      api: {} as never,
      resourceData: runtimeResourceData({
        regionDiagnostics: {
          scene_revision: 3,
          diagnostics: [
            {
              capability_gate: "regions.material_override",
              code: "region_material_realization_required",
              diagnostic_id: "region:r1:material-required",
              message:
                "Region material override or material field is authored; execution planning must materialize it or block unsupported runtime paths.",
              owner_object_id: "obj1",
              realization_status: "authored",
              region_id: "r1",
              severity: "info",
            },
          ],
        },
      }),
      source: "test" as const,
    };

    expect(registry.isEnabled("study.run", context)).toBe(true);
    expect(registry.get("study.run")?.disabledReason?.(context)).toBeNull();
  });

  it("requires current shared-domain mesh provenance for FEM runtime start commands", () => {
    const registry = registryWithStudyRuntimeCommands();
    const api = {} as never;
    const noMeshContext = {
      api,
      resourceData: runtimeResourceData({
        discretization: "fem",
        modelReadinessBlocker:
          "Build a current shared-domain mesh before running. Open Mesh Jobs or Build Shared-Domain Mesh.",
      }),
      source: "test" as const,
    };
    const staleMeshContext = {
      api,
      resourceData: runtimeResourceData({
        discretization: "fem",
        meshRevision: 5,
        meshSourceSceneRevision: 2,
        modelReadinessBlocker:
          "Build a current shared-domain mesh before running. Open Mesh Jobs or Build Shared-Domain Mesh.",
        sceneRevision: 3,
      }),
      source: "test" as const,
    };
    const currentMeshContext = {
      api,
      resourceData: runtimeResourceData({
        discretization: "fem",
        meshRevision: 5,
        meshSourceSceneRevision: 3,
        sceneRevision: 3,
      }),
      source: "test" as const,
    };

    expect(registry.isEnabled("study.run", noMeshContext)).toBe(false);
    expect(registry.get("study.run")?.disabledReason?.(noMeshContext)).toBe(
      "Build a current shared-domain mesh before running. Open Mesh Jobs or Build Shared-Domain Mesh.",
    );
    expect(registry.isEnabled("study.run", staleMeshContext)).toBe(false);
    expect(registry.get("study.run")?.disabledReason?.(staleMeshContext)).toBe(
      "Build a current shared-domain mesh before running. Open Mesh Jobs or Build Shared-Domain Mesh.",
    );
    expect(registry.isEnabled("study.run", currentMeshContext)).toBe(true);
  });

  it("uses backend mesh readiness after a compatible scene edit", () => {
    const registry = registryWithStudyRuntimeCommands();
    const resourceData = runtimeResourceData({
      discretization: "fem",
      meshRevision: 5,
      meshSourceSceneRevision: 3,
      sceneRevision: 4,
      runtimeControls: [{ kind: "compute_fields", enabled: true }],
    });
    resourceData[MODEL_READINESS_PATH] = {
      ...(resourceData[MODEL_READINESS_PATH] as object),
      checks: [{ id: "discretization", label: "Discretization", state: "complete" }],
    };
    const context = { api: {} as never, resourceData, source: "test" as const };
    expect(registry.isEnabled("study.compute-fields", context)).toBe(true);
  });

  it("does not bypass local FEM mesh readiness when backend reports compute enabled", () => {
    const registry = registryWithStudyRuntimeCommands();
    const resourceData = runtimeResourceData({
      discretization: "fem",
      meshRevision: 5,
      modelReadinessBlocker:
        "Build a current shared-domain mesh before running. Open Mesh Jobs or Build Shared-Domain Mesh.",
      runtimeControls: [
        { kind: "compute_fields", enabled: true },
        { kind: "compute_energies", enabled: true },
        { kind: "solve", enabled: true },
      ],
    });
    const manifest = resourceData[MESHING_SHARED_DOMAIN_MANIFEST_PATH] as {
      source_scene_revision?: number | null;
    };
    manifest.source_scene_revision = null;
    const context = {
      api: {} as never,
      resourceData,
      source: "test" as const,
    };

    expect(registry.isEnabled("study.compute-fields", context)).toBe(false);
    expect(
      registry.get("study.compute-fields")?.disabledReason?.(context),
    ).toBe(
      "Build a current shared-domain mesh before running. Open Mesh Jobs or Build Shared-Domain Mesh.",
    );
    expect(registry.isEnabled("study.compute-energies", context)).toBe(false);
    expect(registry.isEnabled("study.run", context)).toBe(false);
  });

  it("accepts generated shared-domain meshes once the build pipeline is ready", () => {
    const registry = registryWithStudyRuntimeCommands();
    const resourceData = runtimeResourceData({
      discretization: "fem",
      meshPipelineStatus: [
        { id: "queued", label: "Queued", status: "done" },
        { id: "ready", label: "Ready", status: "active" },
      ],
      meshRevision: 5,
    });
    const manifest = resourceData[MESHING_SHARED_DOMAIN_MANIFEST_PATH] as {
      source_scene_revision?: number | null;
    };
    manifest.source_scene_revision = null;
    const context = {
      api: {} as never,
      resourceData,
      source: "test" as const,
    };

    expect(registry.isEnabled("study.compute-fields", context)).toBe(true);
    expect(
      registry.get("study.compute-fields")?.disabledReason?.(context),
    ).toBeNull();
    expect(registry.isEnabled("study.compute-energies", context)).toBe(true);
    expect(registry.isEnabled("study.run", context)).toBe(true);
  });

  it("accepts generated shared-domain meshes when solver readiness is done", () => {
    const registry = registryWithStudyRuntimeCommands();
    const resourceData = runtimeResourceData({
      discretization: "fem",
      meshPipelineStatus: [
        { id: "import", label: "Import", status: "done" },
        { id: "generate", label: "Generate", status: "done" },
        { id: "validation", label: "Validation", status: "done" },
        { id: "readiness", label: "Solver Readiness", status: "done" },
      ],
      meshRevision: 38,
    });
    const manifest = resourceData[MESHING_SHARED_DOMAIN_MANIFEST_PATH] as {
      source_scene_revision?: number | null;
    };
    manifest.source_scene_revision = null;
    const context = {
      api: {} as never,
      resourceData,
      source: "test" as const,
    };

    expect(registry.isEnabled("study.compute-fields", context)).toBe(true);
    expect(
      registry.get("study.compute-fields")?.disabledReason?.(context),
    ).toBeNull();
    expect(registry.isEnabled("study.compute-energies", context)).toBe(true);
    expect(registry.isEnabled("study.run", context)).toBe(true);
  });

  it("submits paused-state discard with the captured ledger revision", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const submit = vi.fn(async () => ({
      accepted: true,
      command_id: "cmd-discard",
      error: null,
    }));

    const result = await registry.execute("study.discard-paused-state", {
      api: {
        commands: { submit },
      } as never,
      resourceData: runtimeResourceData({
        activeStageIndex: 1,
        commandCount: 2,
        commandsRevision: 19,
        runtimeState: "paused",
        stageRevision: 9,
      }),
      resources,
      source: "test",
    });

    expectPendingAcceptedRuntimeCommand(
      result,
      "Paused state discard command accepted.",
      "cmd-discard",
    );
    expect(submit).toHaveBeenCalledWith(
      expect.objectContaining({
        kind: "stop",
        precondition: {
          command_revision: 19,
          runtime_state: "paused",
          stage_execution_revision: 9,
        },
        reason: "discard_paused_state",
        target: { kind: "stage_id", stage_id: "stage-001" },
      }),
    );
    expect(resources.getRevision(SIMULATION_COMMANDS_PATH)).toBe("cmd-discard");
    expect(resources.getRevision(SIMULATION_STAGES_EXECUTION_PATH)).toBe(
      "cmd-discard",
    );
    expect(resources.getRevision(SIMULATION_SOLVER_STATUS_PATH)).toBe(
      "cmd-discard",
    );
    expect(resources.getRevision(SESSION_STATUS_RESOURCE_KEY)).toBeNull();
  });

  it("submits runtime controls with active-stage target and revision preconditions", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const resources = new ResourceInvalidationController(new EventBus<KernelEventMap>());
    const submit = vi.fn(async () => ({
      accepted: true,
      command_id: "cmd-pause",
      error: null,
    }));

    const result = await registry.execute("study.pause", {
      api: {
        commands: { submit },
      } as never,
      resourceData: runtimeResourceData({
        activeStageIndex: 1,
        commandCount: 3,
        runtimeState: "running",
        stageRevision: 11,
      }),
      resources,
      source: "test",
    });

    expectPendingAcceptedRuntimeCommand(
      result,
      "Pause command accepted.",
      "cmd-pause",
    );
    expect(submit).toHaveBeenCalledWith(
      expect.objectContaining({
        kind: "pause",
        precondition: {
          command_revision: 3,
          runtime_state: "running",
          stage_execution_revision: 11,
        },
        target: { kind: "stage_id", stage_id: "stage-001" },
      }),
    );
  });

  it("refreshes pause, stop, and skip preconditions from the canonical ledger revision", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const cases = [
      ["study.pause", "pause"],
      ["study.stop", "stop"],
      ["study.skip", "skip"],
    ] as const;

    for (const [commandId, kind] of cases) {
      const submit = vi.fn(async () => ({
        accepted: true,
        command_id: `cmd-${kind}`,
        error: null,
      }));
      const list = vi.fn(async () => ({
        accepted_count: 0,
        can_accept_commands: true,
        commands: [
          {
            command_id: "cmd-existing",
            kind: "solve",
            status: "completed",
          },
        ],
        completed_count: 1,
        dispatched_count: 0,
        failed_count: 0,
        pending_count: 0,
        rejected_count: 0,
        revision: 99,
        running_count: 0,
        runtime_controls: [],
      }));
      const status = vi.fn(async () => ({
        revision: 31,
        runtime_state: "running",
      }));
      const execution = vi.fn(async () => ({
        active_stage_index: 1,
        revision: 22,
        runtime_state: "running",
        stages: [
          { stage_id: "stage-000" },
          { stage_id: "stage-001" },
          { stage_id: "stage-002" },
        ],
      }));

      const result = await registry.execute(commandId, {
        api: {
          commands: { list, submit },
          sessions: { current: { status: async () => ({ resources: { commands_revision: 83 } }) } },
          simulation: {
            solver: { status },
            stages: { execution },
          },
        } as never,
        resourceData: runtimeResourceData({
          activeStageIndex: 1,
          commandCount: 3,
          commandsRevision: 77,
          runtimeState: "running",
          stageRevision: 11,
        }),
        source: "test",
      });

      const message =
        kind === "pause"
          ? "Pause command accepted."
          : kind === "stop"
            ? "Stop command accepted."
            : "Skip stage command accepted.";
      expectPendingAcceptedRuntimeCommand(result, message, `cmd-${kind}`);
      expect(submit).toHaveBeenCalledWith(
        expect.objectContaining({
          kind,
          precondition: {
            command_revision: 83,
            runtime_state: "running",
            stage_execution_revision: 22,
          },
          target: { kind: "stage_id", stage_id: "stage-001" },
        }),
      );
    }
  });

  it("refreshes runtime command preconditions from the canonical ledger revision before Compute", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const submit = vi.fn(async () => ({
      accepted: true,
      command_id: "cmd-run",
      error: null,
    }));
    const list = vi.fn(async () => ({
      accepted_count: 0,
      can_accept_commands: true,
      commands: [],
      completed_count: 0,
      dispatched_count: 0,
      failed_count: 0,
      pending_count: 0,
      rejected_count: 0,
      revision: 12,
      running_count: 0,
      runtime_controls: [],
    }));
    const status = vi.fn(async () => ({
      revision: 31,
      runtime_state: "awaiting_command",
    }));
    const execution = vi.fn(async () => ({
      active_stage_index: 0,
      revision: 14,
      runtime_state: "awaiting_command",
      stages: [{ stage_id: "stage-000" }],
    }));

    const result = await registry.execute("study.run", {
      api: {
        commands: { list, submit },
        sessions: { current: { status: async () => ({
          resources: {
            commands_revision: 41,
            mesh_revision: 0,
            region_coefficients_revision: 17,
            region_initial_state_revision: 18,
            region_membership_revision: 16,
            region_topology_revision: 15,
            scene_revision: 3,
          },
        }) } },
        simulation: {
          solver: { status },
          stages: { execution },
        },
      } as never,
      resourceData: runtimeResourceData({
        commandCount: 3,
        regionCoefficientsRevision: 17,
        regionInitialStateRevision: 18,
        regionMembershipRevision: 16,
        regionTopologyRevision: 15,
        runtimeState: "cancelled",
        stageRevision: 9,
      }),
      source: "test",
    });

    expectPendingAcceptedRuntimeCommand(
      result,
      "Study compute command accepted.",
      "cmd-run",
    );
    expect(submit).toHaveBeenCalledWith(
      expect.objectContaining({
        kind: "solve",
        precondition: {
          command_revision: 41,
          current_run: { kind: "none" },
          mesh_revision: 0,
          region_coefficients_revision: 17,
          region_initial_state_revision: 18,
          region_membership_revision: 16,
          region_topology_revision: 15,
          runtime_state: "awaiting_command",
          scene_revision: 3,
        },
      }),
    );
  });

  it("does not attach stage revision preconditions to study-level compute commands", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const submit = vi.fn(async () => ({
      accepted: true,
      command_id: "cmd-energies",
      error: null,
    }));
    const list = vi.fn(async () => ({
      accepted_count: 0,
      can_accept_commands: true,
      commands: [],
      completed_count: 0,
      dispatched_count: 0,
      failed_count: 0,
      pending_count: 0,
      rejected_count: 0,
      revision: 8,
      running_count: 0,
      runtime_controls: [],
    }));
    const status = vi.fn(async () => ({
      revision: 19,
      runtime_state: "awaiting_command",
    }));
    const execution = vi.fn(async () => ({
      active_stage_index: null,
      revision: 22,
      runtime_state: "awaiting_command",
      stages: [],
    }));

    const result = await registry.execute("study.compute-energies", {
      api: {
        commands: { list, submit },
        simulation: {
          solver: { status },
          stages: { execution },
        },
      } as never,
      resourceData: runtimeResourceData({
        commandCount: 7,
        runtimeState: "awaiting_command",
        stageRevision: 18,
      }),
      source: "test",
    });

    expectPendingAcceptedRuntimeCommand(
      result,
      "Compute energies command accepted.",
      "cmd-energies",
    );
    expect(submit).toHaveBeenCalledTimes(1);
    const [request] = submit.mock.calls[0] as unknown as [
      { precondition?: Record<string, unknown> },
    ];
    expect(request.precondition).toEqual({
      command_revision: 7,
      runtime_state: "awaiting_command",
    });
  });

  it("gates checkpoint saving on resource-backed runtime state", () => {
    const registry = registryWithStudyRuntimeCommands();
    const api = {} as never;
    const pausedContext = {
      api,
      resourceData: runtimeResourceData({ runtimeState: "paused" }),
      source: "test" as const,
    };
    const idleContext = {
      api,
      resourceData: runtimeResourceData(),
      source: "test" as const,
    };

    expect(registry.isEnabled("study.save-checkpoint", pausedContext)).toBe(true);
    expect(registry.isEnabled("study.save-checkpoint", idleContext)).toBe(false);
    expect(
      registry.get("study.save-checkpoint")?.disabledReason?.(idleContext),
    ).toBe("No runtime magnetization state is available to checkpoint.");
  });

  it("requires a restorable checkpoint before enabling checkpoint restore", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const api = {} as never;
    const emptyContext = {
      api,
      resourceData: {
        [PERSISTENCE_CHECKPOINTS_PATH]: { checkpoints: [] },
      },
      source: "test" as const,
    };
    const configOnlyContext = {
      api,
      resourceData: {
        [PERSISTENCE_CHECKPOINTS_PATH]: {
          checkpoints: [
            {
              checkpoint_id: "cp-config",
              resume_class: "config_only",
            },
          ],
        },
      },
      source: "test" as const,
    };

    expect(registry.isEnabled("study.restore-checkpoint", emptyContext)).toBe(
      false,
    );
    expect(
      registry.get("study.restore-checkpoint")?.disabledReason?.(emptyContext),
    ).toBe("No checkpoint is selected.");
    expect(registry.isEnabled("study.restore-checkpoint", configOnlyContext)).toBe(
      false,
    );
    expect(
      registry
        .get("study.restore-checkpoint")
        ?.disabledReason?.(configOnlyContext),
    ).toBe("Selected checkpoint cannot be resumed exactly (config_only).");

    for (const resumeClass of ["logical_resume", "unsupported"]) {
      const restore = vi.fn();
      const context = {
        api: { persistence: { checkpoints: { restore } } } as never,
        resourceData: {
          [PERSISTENCE_CHECKPOINTS_PATH]: {
            checkpoints: [{ checkpoint_id: "cp-refused", resume_class: resumeClass }],
          },
        },
        source: "test" as const,
      };
      expect(registry.isEnabled("study.restore-checkpoint", context)).toBe(false);
      const result = await registry.execute("study.restore-checkpoint", context);
      expect(result).toEqual({
        status: "failed",
        message: `Selected checkpoint cannot be resumed exactly (${resumeClass}).`,
      });
      expect(restore).not.toHaveBeenCalled();
    }
  });

  it("prevents starting a study while a runtime command is active", () => {
    const registry = registryWithStudyRuntimeCommands();
    const context = {
      api: {} as never,
      resourceData: {
        ...runtimeResourceData(),
        [SIMULATION_COMMANDS_PATH]: {
          commands: [{ status: "running" }],
        },
      },
      source: "test" as const,
    };

    expect(registry.isEnabled("study.run", context)).toBe(false);
    expect(registry.get("study.run")?.disabledReason?.(context)).toBe(
      "A runtime command is already active.",
    );
  });

  it.each([
    ["materializing_script", "waiting_for_compute"],
    ["waiting_for_compute", "materializing_script"],
  ] as const)("waits for the initial script domain when session is %s and solver is %s", async (sessionState, solverState) => {
    const registry = registryWithStudyRuntimeCommands();
    const submit = vi.fn();
    const contextFor = (state: string, detail: string, revision: number) => {
      const resourceData = runtimeResourceData({
        meshRevision: revision,
        runtimeControls: [{ kind: "solve", enabled: true }],
        runtimeState: detail,
      });
      const status = resourceData[SESSION_STATUS_RESOURCE_KEY] as { resources: object };
      resourceData[SESSION_STATUS_RESOURCE_KEY] = {
        ...status,
        lifecycle: { solver: state },
        session: { script: { path: "example.py" } },
        solver: { state },
        resources: { ...status.resources, domain_generation_id: revision ? "grid-a" : "0" },
      };
      return { api: { commands: { submit } } as never, resourceData, source: "test" as const };
    };
    const pending = contextFor(sessionState, solverState, sessionState === "materializing_script" ? 0 : 1);
    expect(registry.isEnabled("study.run", pending)).toBe(false);
    await expect(registry.execute("study.run", pending)).resolves.toMatchObject({
      status: "failed",
      message: "Wait for the script model to finish loading.",
    });
    expect(submit).not.toHaveBeenCalled();
    const ready = contextFor("waiting_for_compute", "waiting_for_compute", 1);
    expect(registry.isEnabled("study.run", ready)).toBe(true);
  });

  it("gates study Run on the server-owned model readiness resource", () => {
    const registry = registryWithStudyRuntimeCommands();
    const resourceData = runtimeResourceData();
    resourceData[MODEL_READINESS_PATH] = {
      blockers: ["Assign initial magnetization to every magnetic object."],
      checks: [],
      ready_to_export: false,
      ready_to_run: false,
      scene_revision: 3,
    };
    const blockedContext = {
      api: {} as never,
      resourceData,
      source: "test" as const,
    };

    expect(registry.isEnabled("study.run", blockedContext)).toBe(false);
    expect(registry.get("study.run")?.disabledReason?.(blockedContext)).toBe(
      "Assign initial magnetization to every magnetic object.",
    );

    resourceData[MODEL_READINESS_PATH] = {
      blockers: [],
      checks: [],
      ready_to_export: true,
      ready_to_run: true,
      scene_revision: 3,
    };

    expect(registry.isEnabled("study.run", blockedContext)).toBe(true);
    expect(registry.get("study.run")?.disabledReason?.(blockedContext)).toBeNull();
  });

  it("fails study Run closed when model readiness is unavailable", () => {
    const registry = registryWithStudyRuntimeCommands();
    const resourceData = runtimeResourceData();
    delete resourceData[MODEL_READINESS_PATH];
    const context = {
      api: {} as never,
      resourceData,
      source: "test" as const,
    };

    expect(registry.isEnabled("study.run", context)).toBe(false);
    expect(registry.get("study.run")?.disabledReason?.(context)).toBe(
      "Model readiness is unavailable.",
    );
  });

  it("fails study Run closed when model readiness is from another scene revision", () => {
    const registry = registryWithStudyRuntimeCommands();
    const resourceData = runtimeResourceData({ sceneRevision: 4 });
    resourceData[MODEL_READINESS_PATH] = {
      blockers: [],
      checks: [],
      ready_to_export: true,
      ready_to_run: true,
      scene_revision: 3,
    };
    const context = {
      api: {} as never,
      resourceData,
      source: "test" as const,
    };

    expect(registry.isEnabled("study.run", context)).toBe(false);
    expect(registry.get("study.run")?.disabledReason?.(context)).toBe(
      "Model readiness is stale for the current scene.",
    );
  });

  it.each(["waiting_for_compute", "waiting_for_solve", "awaiting_command"])(
    "holds Compute while the session's command queue catches up in %s",
    (runtimeState) => {
      const registry = registryWithStudyRuntimeCommands();
      const resourceData = runtimeResourceData({
        commandsRevision: 2,
        commands: [{ command_id: "cmd-preparing", kind: "solve", status: "accepted" }],
        runtimeControls: [
          { enabled: false, kind: "solve", reason: "A runtime command is already active." },
        ],
        runtimeState,
        stageRevision: 36,
      });
      const context = { api: {} as never, resourceData, source: "test" as const };
      expect(registry.isEnabled("study.run", context)).toBe(false);
      expect(registry.get("study.run")?.disabledReason?.(context)).toBe("Checking Compute status.");
      resourceData[SIMULATION_COMMANDS_PATH] = null;
      expect(registry.isEnabled("study.run", context)).toBe(false);
      resourceData[SIMULATION_COMMANDS_PATH] = { revision: 2, commands: [], runtime_controls: [] };
      expect(registry.isEnabled("study.run", context)).toBe(true);
      const manual = runtimeResourceData({ commandsRevision: 0, runtimeState });
      manual[SIMULATION_COMMANDS_PATH] = null;
      expect(registry.isEnabled("study.run", { ...context, resourceData: manual })).toBe(true);
    },
  );

  it("keeps a current accepted Compute active when the solver revision advances separately", () => {
    const registry = registryWithStudyRuntimeCommands();
    const context = {
      api: {} as never,
      resourceData: runtimeResourceData({
        commandsRevision: 1,
        commands: [{ command_id: "cmd-preparing", kind: "solve", status: "accepted" }],
        runtimeState: "waiting_for_compute",
        stageRevision: 36,
      }),
      source: "test" as const,
    };
    expect(registry.isEnabled("study.run", context)).toBe(false);
    expect(registry.isActive("study.run", context)).toBe(true);
    expect(registry.get("study.run")?.disabledReason?.(context)).toBe("A runtime command is already active.");
  });

  it("does not let stale active command queue block a newer inactive lifecycle state", () => {
    const registry = registryWithStudyRuntimeCommands();
    const context = {
      api: {} as never,
      resourceData: runtimeResourceData({
        commands: [
          {
            command_id: "cmd-stale-solve",
            kind: "solve",
            status: "running",
          },
        ],
        runtimeControls: [
          {
            enabled: false,
            kind: "solve",
            reason: "A runtime command is already active.",
          },
        ],
        runtimeState: "awaiting_command",
        stageRevision: 36,
      }),
      source: "test" as const,
    };

    expect(registry.isEnabled("study.run", context)).toBe(true);
    expect(registry.isActive("study.run", context)).toBe(false);
    expect(registry.get("study.run")?.disabledReason?.(context)).toBeNull();
  });

  it("does not let stale active command queue block a backend reset to idle", () => {
    const registry = registryWithStudyRuntimeCommands();
    const context = {
      api: {} as never,
      resourceData: runtimeResourceData({
        commands: [
          {
            command_id: "cmd-before-reset",
            kind: "solve",
            status: "running",
          },
        ],
        runtimeControls: [
          {
            enabled: false,
            kind: "solve",
            reason: "A runtime command is already active.",
          },
        ],
        runtimeState: "idle",
        stageRevision: 42,
      }),
      source: "test" as const,
    };

    expect(registry.isEnabled("study.run", context)).toBe(true);
    expect(registry.isActive("study.run", context)).toBe(false);
    expect(registry.get("study.run")?.disabledReason?.(context)).toBeNull();
  });

  describe("dynamics command contributions", () => {
    it("gates the 6 Study->Analyze commands cleanly when context/selection is absent and enables them when matching context exists", async () => {
      analysisContextStore.reset();
      const registry = registryWithStudyRuntimeCommands();
      const emptyContext = {
        api: {} as never,
        source: "test" as const,
      };
      const ids = [
        "study.open-dynamics-workbench",
        "study.plot-selected-mode",
        "study.plot-selected-response-field",
        "study.animate-phase",
        "study.compare-selected-peak",
        "study.export-selected-metadata",
      ];

      for (const id of ids) {
        expect(registry.isEnabled(id, emptyContext), id).toBe(false);
        expect(registry.get(id)?.disabledReason?.(emptyContext), id).toBeTruthy();
        const res = await registry.get(id)?.run(emptyContext);
        expect(res?.status, id).toBe("failed");
      }

      const activeContext = {
        api: {} as never,
        input: {
          fieldId: "analysis:eigen:sample-0000:mode-0000",
          frequencyHz: 12.03e9,
          frequencyIndex: 0,
          modeId: "mode-0",
          modeIndex: 0,
          runId: "run-9",
          stageId: "eigen_1",
        },
        resourceData: {
          [SESSION_STATUS_RESOURCE_KEY]: {
            capabilities: {
              binary_fields: true,
              eigen_modes: true,
              frequency_response: true,
            },
            domain: { discretization: "fem" },
            run: { run_id: "run-9" },
            session: { session_id: "sess-9" },
          },
        },
        source: "test" as const,
      };

      for (const id of ids) {
        expect(registry.isEnabled(id, activeContext), id).toBe(true);
        expect(registry.get(id)?.disabledReason?.(activeContext), id).toBeNull();
        const res = await registry.get(id)?.run(activeContext);
        expect(res?.status, id).toBe("completed");
      }
      analysisContextStore.reset();
    });

    it("handles gated authoring/transaction actions", async () => {
      const registry = registryWithStudyRuntimeCommands();

      // Case 1: Session status unavailable
      const context1 = {
        api: {} as never,
        resourceData: {},
        source: "test" as const,
      };
      expect(registry.isEnabled("study.trigger-field-calculation", context1)).toBe(false);
      expect(registry.get("study.trigger-field-calculation")?.disabledReason?.(context1)).toBe("Session status is unavailable.");
      expect(registry.get("study.update-k-path")).toBeUndefined();

      // Case 2: Capabilities missing
      const context2 = {
        api: {} as never,
        resourceData: {
          [SESSION_STATUS_RESOURCE_KEY]: {
            capabilities: {
              binary_fields: false,
              eigen_modes: false,
            },
          },
        },
        source: "test" as const,
      };
      expect(registry.isEnabled("study.trigger-field-calculation", context2)).toBe(false);
      expect(registry.get("study.trigger-field-calculation")?.disabledReason?.(context2)).toContain("does not support binary_fields");

      // Case 3: Capabilities present
      const submit = vi.fn(async () => ({
        accepted: true,
        command_id: "cmd-fields",
        error: null,
      }));
      const context3ResourceData = runtimeResourceData();
      const status = context3ResourceData[SESSION_STATUS_RESOURCE_KEY] as {
        capabilities: Record<string, unknown>;
      };
      status.capabilities.eigen_modes = true;
      const context3 = {
        api: {
          commands: { submit },
        } as never,
        resourceData: context3ResourceData,
        source: "test" as const,
      };
      expect(registry.isEnabled("study.trigger-field-calculation", context3)).toBe(true);
      expect(registry.get("study.trigger-field-calculation")?.disabledReason?.(context3)).toBeNull();

      const res1 = await registry.get("study.trigger-field-calculation")?.run(context3);
      expectPendingAcceptedRuntimeCommand(
        res1,
        "Field calculation command accepted.",
        "cmd-fields",
      );
      expect(submit).toHaveBeenCalledWith(
        expect.objectContaining({
          kind: "compute_fields",
          reason: "user_requested",
          target: { kind: "study" },
        }),
      );
    });
  });
});

describe("Compute with backend-owned antenna mesh preparation", () => {
  function fixture({ meshRevision = 0, sceneRevision = 3 } = {}) {
    const preparation = vi.fn(async () => {
      throw new ControlRoomApiError("simulation preparation unavailable", 404);
    });
    const scene = vi.fn(async () => ({ revision: sceneRevision }));
    const sharedDomainManifest = vi.fn(async () => null);
    const materializePreparation = vi.fn();
    const submit = vi.fn(async () => ({ accepted: true, command_id: "cmd-antenna" }));
    const resourceData = runtimeResourceData({
      discretization: "fem", explicitTopology: true, sceneRevision: 3, meshRevision,
    });
    resourceData[MODEL_READINESS_PATH] = {
      ...(resourceData[MODEL_READINESS_PATH] as Record<string, unknown>),
      preparation_owns_mesh: true,
    };
    const context = {
      api: {
        commands: { submit }, model: { scene }, meshing: { sharedDomainManifest },
        simulation: { preparation, materializePreparation },
      } as never,
      resourceData,
      sessionScopeKey: "session=A&epoch=A%401&request_scope_epoch=api%3A1",
      source: "test" as const,
    };
    return { context, preparation, scene, sharedDomainManifest, materializePreparation, submit };
  }

  it("submits actual study.run without requesting a magnetic mesh when current readiness delegates preparation", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const test = fixture();
    expect(registry.isEnabled("study.run", test.context)).toBe(true);
    const result = await registry.execute("study.run", test.context);
    expectPendingAcceptedRuntimeCommand(result, "Study compute command accepted.", "cmd-antenna");
    expect(test.submit).toHaveBeenCalledWith(
      expect.objectContaining({kind: "solve"}),
      {sessionScopeKey: test.context.sessionScopeKey},
    );
    expect(test.preparation).toHaveBeenCalledWith({ sessionScopeKey: test.context.sessionScopeKey });
    expect(test.scene).toHaveBeenCalledWith({ sessionScopeKey: test.context.sessionScopeKey });
    expect(test.sharedDomainManifest).not.toHaveBeenCalled();
    expect(test.materializePreparation).not.toHaveBeenCalled();
  });

  it("preserves the magnetic mesh guard with a legacy readiness response", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const test = fixture();
    delete (test.context.resourceData[MODEL_READINESS_PATH] as Record<string, unknown>).preparation_owns_mesh;
    const result = await registry.execute("study.run", test.context);
    expect(result).toMatchObject({status: "failed"});
    expect(test.sharedDomainManifest).toHaveBeenCalled();
    expect(test.submit).not.toHaveBeenCalled();
  });

  it.each(["study.compute-fields", "study.compute-energies"])("does not delegate %s mesh validation to antenna Solve", async (command) => {
    const registry = registryWithStudyRuntimeCommands();
    const test = fixture();
    expect(registry.isEnabled(command, test.context)).toBe(false);
    const result = await registry.execute(command, test.context);
    expect(result).toMatchObject({status: "failed"});
    expect(test.sharedDomainManifest).not.toHaveBeenCalled();
    expect(test.submit).not.toHaveBeenCalled();
  });

  it("refuses Solve when the scene changes during delegated preparation", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const test = fixture({sceneRevision: 4});
    const result = await registry.execute("study.run", test.context);
    expect(result).toMatchObject({status: "failed"});
    expect(test.submit).not.toHaveBeenCalled();
    expect(test.sharedDomainManifest).not.toHaveBeenCalled();
  });

  it("refuses Solve when preparation is present but not ready", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const test = fixture();
    test.preparation.mockResolvedValueOnce({ preparation_id: "failed", status: "failed" } as never);
    const result = await registry.execute("study.run", test.context);
    expect(result).toMatchObject({status: "failed"});
    expect(test.submit).not.toHaveBeenCalled();
    expect(test.scene).not.toHaveBeenCalled();
  });

  it.each(["blocked", "stale"])("refuses actual study.run for %s readiness even with ownership", async (kind) => {
    const registry = registryWithStudyRuntimeCommands();
    const test = fixture();
    const readiness = test.context.resourceData[MODEL_READINESS_PATH] as Record<string, unknown>;
    if (kind === "blocked") { readiness.ready_to_run = false; readiness.blockers = ["Blocked"]; }
    else { readiness.scene_revision = 2; }
    expect(registry.isEnabled("study.run", test.context)).toBe(false);
    const result = await registry.execute("study.run", test.context);
    expect(result).toMatchObject({status: "failed"});
    expect(test.submit).not.toHaveBeenCalled();
    expect(test.preparation).not.toHaveBeenCalled();
  });

  it("adds a canonical study_pipeline.v3 sweep loop from flat stages, appends a second loop, and removes a selected loop", async () => {
    const registry = registryWithStudyRuntimeCommands();
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const setSelection = vi.fn();
    const clearSelection = vi.fn();
    const setActiveTab = vi.fn();
    const setPanelVisible = vi.fn();

    // 1. Flat study with an existing relax stage upgrades cleanly to study_pipeline.v3 without losing the relax stage
    const flatScene = {
      scene_revision: 5,
      study: {
        stages: [
          {
            kind: "relax",
            stage_id: "initial_relax",
            torque_tolerance_apm: 1e-4,
          },
        ],
      },
    };
    const commitFlat = vi.fn(async () => ({ scene_revision: 6 }));
    const addFirst = await registry.execute("study.add-sweep-loop-stage", {
      api: {
        model: {
          scene: vi.fn(async () => flatScene),
          commitTransaction: commitFlat,
        },
      } as never,
      layout: { setActiveTab, setPanelVisible } as never,
      resourceData: { [MODEL_SCENE_PATH]: flatScene },
      resources,
      selection: { set: setSelection, clear: clearSelection, get: () => null } as never,
      source: "test",
    });
    expect(addFirst).toEqual({
      message: "Sweep loop added (study_pipeline.v3).",
      status: "completed",
    });
    const [[firstReq]] = commitFlat.mock.calls as unknown as [
      [
        {
          base_revision: number;
          merge_patch: {
            study: {
              study_pipeline: {
                version: string;
                nodes: Array<Record<string, unknown>>;
              };
            };
          };
        },
      ],
    ];
    expect(firstReq.base_revision).toBe(5);
    expect(firstReq.merge_patch.study.study_pipeline.version).toBe("study_pipeline.v3");
    expect(firstReq.merge_patch.study.study_pipeline.nodes).toHaveLength(2);
    expect(firstReq.merge_patch.study.study_pipeline.nodes[0]).toMatchObject({
      node_kind: "primitive",
      id: "initial_relax",
      stage_kind: "relax",
    });
    expect(firstReq.merge_patch.study.study_pipeline.nodes[1]).toMatchObject({
      node_kind: "sweep",
      id: "sweep_loop_1",
      combinator: "product",
      invalidation_scope: "equilibrium_fixed_mesh",
    });
    expect(setSelection).toHaveBeenCalledWith(
      expect.objectContaining({
        kind: "study.stage.sweep_loop",
        nodeId: "model:study:stages:sweep:sweep_loop_1",
      }),
      "ribbon",
    );

    // 2. Existing study_pipeline.v3 appends a uniquely named sweep_loop_2
    const pipelineScene = {
      scene_revision: 6,
      study: {
        study_pipeline: firstReq.merge_patch.study.study_pipeline,
      },
    };
    const commitSecond = vi.fn(async () => ({ scene_revision: 7 }));
    const addSecond = await registry.execute("study.add-sweep-loop-stage", {
      api: {
        model: {
          scene: vi.fn(async () => pipelineScene),
          commitTransaction: commitSecond,
        },
      } as never,
      layout: { setActiveTab, setPanelVisible } as never,
      resourceData: { [MODEL_SCENE_PATH]: pipelineScene },
      resources,
      selection: { set: setSelection, clear: clearSelection, get: () => null } as never,
      source: "test",
    });
    expect(addSecond.status).toBe("completed");
    const [[secondReq]] = commitSecond.mock.calls as unknown as [
      [
        {
          merge_patch: {
            study: {
              study_pipeline: {
                nodes: Array<Record<string, unknown>>;
              };
            };
          };
        },
      ],
    ];
    expect(secondReq.merge_patch.study.study_pipeline.nodes.map((n) => n.id)).toEqual([
      "initial_relax",
      "sweep_loop_1",
      "sweep_loop_2",
    ]);

    // 3. Removing a selected study.stage.sweep_loop removes that sweep node from study_pipeline.v3
    const commitRemove = vi.fn(async () => ({ scene_revision: 8 }));
    const removeResult = await registry.execute("study.remove-selected-stage", {
      api: {
        model: {
          scene: vi.fn(async () => ({
            scene_revision: 7,
            study: { study_pipeline: secondReq.merge_patch.study.study_pipeline },
          })),
          commitTransaction: commitRemove,
        },
      } as never,
      resourceData: {
        [MODEL_SCENE_PATH]: {
          scene_revision: 7,
          study: { study_pipeline: secondReq.merge_patch.study.study_pipeline },
        },
      },
      resources,
      selection: {
        clear: clearSelection,
        get: () => ({
          kind: "study.stage.sweep_loop",
          label: "Sweep Loop 2",
          nodeId: "model:study:stages:sweep:sweep_loop_2",
          objectId: null,
          ref: {
            kind: "study.stage.sweep_loop",
            nodeId: "model:study:stages:sweep:sweep_loop_2",
            stageId: "sweep_loop_2",
            stageIndex: 2,
            type: "study-stage",
          },
        }),
      } as never,
      source: "test",
    });
    expect(removeResult).toEqual({
      message: "Sweep loop removed.",
      status: "completed",
    });
    const [[removeReq]] = commitRemove.mock.calls as unknown as [
      [
        {
          merge_patch: {
            study: {
              study_pipeline: {
                nodes: Array<Record<string, unknown>>;
              };
            };
          };
        },
      ],
    ];
    expect(removeReq.merge_patch.study.study_pipeline.nodes.map((n) => n.id)).toEqual([
      "initial_relax",
      "sweep_loop_1",
    ]);
    expect(clearSelection).toHaveBeenCalledWith("ribbon");
  });
});
