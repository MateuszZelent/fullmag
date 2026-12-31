import type { CadAction, CadCatalog, CadTarget } from "@/shared/domain/mesh/cadSelection";
import type { ShellZones } from "@/shared/domain/mesh/woodpileShell";
import type { LocalMeshEdit, LocalMeshRule, MeshVector } from "@/shared/domain/mesh/localRules";
import type {
  RuntimeCommandPrecondition,
  StructuredCommandRequest,
} from "../api/apiTypes";
import type {
  CommandContext,
  CommandFeedbackOwner,
  CommandOutcomeStatus,
} from "../commands/commandTypes";
import type { MeshBuildConfirmCommandId } from "../authoring/meshBuildConfirmation";
import type { StudyComputeObservation } from "../commands/studyComputeObservations";
import type { ModuleId, SlotId } from "../types";
import type { LayoutState } from "../layout/layoutTypes";

export type MeshSizeHistogramDistributionId =
  | "edge_length"
  | "tetra_size"
  | "volume";

export type MeshHistogramMetric =
  | "characteristic_size"
  | "edge_length"
  | "gamma"
  | "sicn"
  | "volume";

interface MeshHistogramHover {
  binIndex: number;
  meshId: string;
  metric: MeshHistogramMetric;
  partId: string;
}

export type MeshSizeHistogramHighlightScope =
  | { kind: "airbox" }
  | { kind: "all" }
  | { kind: "object"; objectId: string }
  | {
      kind: "region";
      meshPartIds: readonly string[];
      objectId: string;
      regionId: string;
    };

export interface MeshSizeHistogramHighlight {
  binLabel: string;
  count: number;
  distributionId: MeshSizeHistogramDistributionId;
  distributionLabel: string;
  hi: number | null;
  lo: number | null;
  resource: MeshHistogramHover | null;
  scope: MeshSizeHistogramHighlightScope;
}

export interface CadPreview {
  objectId: string; ruleId: string; catalog: CadCatalog; target: CadTarget;
  action: CadAction; selected: ReadonlySet<string>; ramp: number | null;
}

export interface KernelEventMap {
  "session:status-changed": {
    status: "idle" | "connecting" | "connected" | "disconnected" | "error";
  };
  "workspace:module-activated": {
    moduleId: ModuleId;
    slotId: SlotId;
  };
  "workspace:selection-changed": {
    selectionId: string | null;
    source: ModuleId;
  };
  "workspace:layout-changed": {
    state: LayoutState;
  };
  "workspace:focus-changed": {
    state: LayoutState;
  };
  "workspace:new-problem-requested": {
    source: "menu" | "shortcut" | "workspace";
    /** Preselects the discretization; absent keeps the dialog default. */
    solver?: "FDM" | "FEM";
  };
  "explorer:texture-load-node-requested": {
    objectId: string;
    source: ModuleId;
  };
  "explorer:tab-requested": {
    source: ModuleId;
    tab:
      | "diagnostics"
      | "jobs"
      | "live-charts"
      | "model"
      | "resources"
      | "results"
      | "script-outline"
      | "session-files";
  };
  "footer:tab-requested": {
    reason?: string;
    tab: "diagnostics" | "engine" | "logs" | "operations" | "problems" | "quick-chart" | "telemetry";
  };
  "diagnostics:recorder-open-requested": {
    source: string;
  };
  "mesh:build-confirm-requested": {
    commandId: MeshBuildConfirmCommandId;
    requestId?: string;
    input?: unknown;
    source: CommandContext["source"];
    sourceDetail?: string;
  };
  "mesh:build-confirm-resolved": {
    requestId: string;
    confirmed: boolean;
    precondition?: RuntimeCommandPrecondition;
  };
  "mesh:build-observation-requested": {
    commandId: string;
    requestId: string;
    objectId?: string;
    targetKind: "object_mesh" | "study_domain";
  };
  "mesh:build-observed": {
    commandId?: string;
    requestId?: string;
    status: "completed" | "failed" | "cancelled" | "pending";
    observation?: "waiting" | "disconnected" | "publication-unconfirmed";
    message?: string;
    meshRevision?: number;
  };
  "mesh:local-weak-group": {
    generationId: string;
    objectId: string;
    center: MeshVector;
    size: MeshVector;
  } | null;
  "mesh:cad-preview-requested": { session: string };
  "mesh:cad-preview": { session: string; preview: CadPreview | null };
  "mesh:cad-pick": {
    objectId: string; ruleId: string; revision: number; entityId: string; action: CadAction; ambiguous?: boolean;
  };
  "mesh:local-rule-preview-requested": { session: string };
  "mesh:local-rule-preview": {
    session?: string; objectId: string; rule: LocalMeshRule | null; editing?: boolean; rules?: LocalMeshRule[];
    background?: number | null;
    /** Null keeps shell measurements available without a region preview. */
    shellZones?: ShellZones | null;
  };
  "mesh:local-rule-edit": LocalMeshEdit & { objectId: string };
  "mesh:local-rule-editor-ready": { objectId: string };
  "mesh:build-history-editor-ready": { target: string };
  "mesh:build-history-restore-requested": {
    buildId?: string;
    commandId?: string;
    entryId: string;
    meshTarget: string | null;
    snapshot: Record<string, unknown>;
  };
  "mesh:build-submitted": {
    requestId?: string;
    commandId: string;
    objectId?: string;
    reason: string;
    targetKind: "object_mesh" | "study_domain";
  };
  "mesh:topology-rendered": {
    meshRevision: number | string;
    rendererId: string;
  };
  "study:compute-observation": StudyComputeObservation & {
    state: "started" | "rejected";
  };
  "command:submitted": {
    commandId: string;
  };
  "command:completed": {
    commandId: string;
    status: "completed" | "failed" | "cancelled" | "pending";
  };
  /**
   * Emitted exactly once per `CommandRegistry.execute` invocation, including
   * admission failures (missing/disabled) that never reach `command:submitted`.
   * `pending` is an ACK/unconfirmed state, never a completion.
   */
  "command:outcome": {
    backendCommandId: string | null;
    clientIntentId: string | null;
    clientIntentKind: string | null;
    commandId: string;
    feedback: CommandFeedbackOwner;
    invocationId: string;
    message: string | null;
    observation: "waiting" | "disconnected" | "publication-unconfirmed" | null;
    phase: "admission" | "run";
    sessionScopeKey: string | null;
    source: CommandContext["source"];
    sourceDetail: string | null;
    status: CommandOutcomeStatus;
    title: string | null;
  };
  "resource:invalidated": {
    resourceKey: string;
    revision: string | number;
  };
  "resource:load-failed": {
    cause: string;
    errorCode?: string;
    errorName: string;
    resourceKey: string;
    revision: string | number | null;
    situation: string;
    source: "resource-hook";
    status: number | null;
  };
  "telemetry:scalar-sample": {
    /** Scope accepted by the producing connection; null for an unscoped producer. */
    requestScopeEpoch: string | null;
    revision: string | number;
    row: Record<string, number>;
    runId: string | null;
    sessionId: string;
    step: number;
    time: number;
  };
  "analysis-plots:export-requested": {
    chartId: string;
    format: "csv" | "tsv" | "png";
    requestId?: string;
    source: ModuleId;
  };
  "analysis-plots:add-series-requested": {
    columnId: string;
    source: ModuleId;
    tableId: string;
  };
  "analysis-plots:series-selected": {
    chartId: string;
    quantity: string;
    resourceKey: string;
    seriesId: string;
    source: ModuleId;
    tableId: string;
  };
  "analysis-plots:range-selected": {
    chartId: string;
    range: { fromValue: number; toValue: number } | null;
    source: ModuleId;
    tableId: string;
    xAxisId: string;
  };
  "viewport:mesh-size-bin-hovered": {
    highlight: MeshSizeHistogramHighlight | null;
    source: ModuleId;
  };
  /** Thin notification emitted when WS reports `resource: "script", resource_id: "disk_changed"` (zero script body). */
  "script:disk-changed": {
    revision: string | number;
    sessionId: string | null;
  };
  /** Emitted when Compute hits 409 `script_scene_unpatched_conflict` so the workspace can prompt explicit resolution. */
  "script:unpatched-compute-conflict": {
    command: StructuredCommandRequest;
    errorMessage: string;
    sessionScopeKey: string | null;
  };
}
