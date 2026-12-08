import type {
  CommandQueueStatusResource,
  GeometryDiagnosticsResource,
  MeshActiveBuildResource,
  MeshLastSuccessfulBuildResource,
  SimulationPreparationResource,
  StageExecutionResource,
} from "@/kernel/api/apiTypes";
import type { SessionErrorEntry } from "@/kernel/diagnostics/sessionErrorStore";

export type ProblemTargetAction =
  | { kind: "focus-object"; label: string; objectId: string }
  | { kind: "open-operations"; label: string; reason: string }
  | { kind: "open-logs"; label: string; reason: string };

export interface ProblemProjectionRow {
  blocks?: readonly string[];
  code: string;
  commandId?: string | null;
  commandKind?: string | null;
  correlationId?: string | null;
  detail: string;
  geometryPath?: string | null;
  id: string;
  message: string;
  objectId?: string | null;
  revision: string;
  severity: "error" | "info" | "warning";
  source: "Command" | "Geometry" | "Mesh" | "Preparation" | "Session" | "Stage";
  stageId?: string | null;
  targetAction?: ProblemTargetAction | null;
}

export type ProblemSeverityFilter = "all" | "error" | "info" | "warning";
export type ProblemSourceFilter = "all" | ProblemProjectionRow["source"];

export interface ProblemsFilterState {
  query: string;
  severity: ProblemSeverityFilter;
  source: ProblemSourceFilter;
}

export interface ProblemsProjectionModel {
  errorCount: number;
  gaps: readonly string[];
  infoCount: number;
  rows: readonly ProblemProjectionRow[];
  warningCount: number;
}

interface ProjectionResourceState {
  error?: Error | null;
  label: string;
  status: string;
}

interface ProblemsProjectionInput {
  commandQueue: CommandQueueStatusResource | null;
  geometryDiagnostics: GeometryDiagnosticsResource | null;
  latestSuccessfulMesh: MeshLastSuccessfulBuildResource | null;
  meshBuild: MeshActiveBuildResource | null;
  preparation: SimulationPreparationResource | null;
  resources?: readonly ProjectionResourceState[];
  sessionErrors?: readonly SessionErrorEntry[];
  stageExecution?: StageExecutionResource | null;
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function display(value: unknown, fallback = "Unavailable"): string {
  if (typeof value === "string" && value.trim().length > 0) {
    return value.trim();
  }
  if (typeof value === "number" && Number.isFinite(value)) {
    return String(value);
  }
  return fallback;
}

function projectionGaps(
  resources: readonly ProjectionResourceState[] | undefined,
): string[] {
  return (resources ?? []).flatMap((resource) => {
    if (resource.status === "error") {
      return [
        `${resource.label}: ${resource.error?.message ?? "resource load failed"}`,
      ];
    }
    if (resource.status === "stale") {
      return [`${resource.label}: showing stale published data`];
    }
    return [];
  });
}

function lastGoodMeshDetail(
  latestSuccessfulMesh: MeshLastSuccessfulBuildResource | null,
): string {
  const lastSuccess = asRecord(latestSuccessfulMesh?.last_success);
  if (!lastSuccess) return "Last-good mesh identity unavailable";
  const buildId = display(
    lastSuccess.build_id ?? lastSuccess.mesh_name,
    "unknown build",
  );
  const sceneRevision = display(
    lastSuccess.source_scene_revision ?? latestSuccessfulMesh?.source_scene_revision,
    "unknown",
  );
  return `Last good: ${buildId}; scene revision ${sceneRevision}`;
}

export function buildProblemsProjection(
  input: ProblemsProjectionInput,
): ProblemsProjectionModel {
  const rows: ProblemProjectionRow[] = [];

  for (const diagnostic of input.geometryDiagnostics?.diagnostics ?? []) {
    rows.push({
      blocks: diagnostic.blocks ?? [],
      code: diagnostic.code,
      detail: [diagnostic.object_id, diagnostic.geometry_path]
        .filter((value): value is string => Boolean(value))
        .join(" · ") || "Scene-wide geometry diagnostic",
      geometryPath: diagnostic.geometry_path ?? null,
      id: `geometry:${diagnostic.id}`,
      message: diagnostic.message,
      objectId: diagnostic.object_id ?? null,
      revision: display(input.geometryDiagnostics?.scene_revision),
      severity: diagnostic.severity,
      source: "Geometry",
      targetAction: diagnostic.object_id
        ? {
            kind: "focus-object",
            label: "Focus object",
            objectId: diagnostic.object_id,
          }
        : null,
    });
  }

  if (input.preparation?.failure) {
    const failure = input.preparation.failure;
    rows.push({
      code: failure.error_code,
      correlationId: failure.diagnostics_correlation_id ?? null,
      detail: [
        `Stage ${failure.stage_id}`,
        failure.detail,
        failure.diagnostics_correlation_id
          ? `Correlation ${failure.diagnostics_correlation_id}`
          : null,
      ].filter((value): value is string => Boolean(value)).join(" · "),
      id: `preparation:${input.preparation.preparation_id}:${failure.error_code}`,
      message: failure.summary,
      revision: display(input.preparation.revision),
      severity: "error",
      source: "Preparation",
      stageId: failure.stage_id,
      targetAction: {
        kind: "open-operations",
        label: "View in Operations",
        reason: failure.stage_id || failure.error_code,
      },
    });
  }

  const meshError = input.meshBuild?.last_build_error ??
    input.latestSuccessfulMesh?.last_build_error;
  if (meshError) {
    rows.push({
      code: "MESH_BUILD_FAILED",
      detail: lastGoodMeshDetail(input.latestSuccessfulMesh),
      id: `mesh:${input.meshBuild?.revision ?? input.latestSuccessfulMesh?.revision ?? "unknown"}`,
      message: meshError,
      revision: display(
        input.meshBuild?.revision ?? input.latestSuccessfulMesh?.revision,
      ),
      severity: "error",
      source: "Mesh",
      targetAction: {
        kind: "open-operations",
        label: "View in Operations",
        reason: "MESH_BUILD_FAILED",
      },
    });
  }

  for (const command of input.commandQueue?.commands ?? []) {
    const normalized = command.status.trim().toLowerCase();
    if (!command.error && !["failed", "rejected"].includes(normalized)) continue;
    rows.push({
      code: `COMMAND_${normalized.toUpperCase()}`,
      commandId: command.command_id,
      commandKind: command.kind,
      detail: `${command.kind} · command ${command.command_id}`,
      id: `command:${command.command_id}`,
      message: command.error ?? command.reason ?? "Command failed without a published reason",
      revision: display(command.seq),
      severity: "error",
      source: "Command",
      targetAction: {
        kind: "open-operations",
        label: "View in Operations",
        reason: command.command_id,
      },
    });
  }

  for (const stage of input.stageExecution?.stages ?? []) {
    if (stage.status.trim().toLowerCase() !== "failed") continue;
    const stageName = display(stage.label ?? stage.stage_id, `Stage ${stage.index + 1}`);
    const code = stage.reason
      ? `STAGE_${stage.reason.trim().toUpperCase()}`
      : "STAGE_FAILED";
    rows.push({
      code,
      commandId: stage.command_id ?? null,
      detail: [
        stageName,
        stage.kind ? `kind ${stage.kind}` : null,
        stage.reason ? `reason ${stage.reason}` : null,
        input.stageExecution?.run_id ? `run ${input.stageExecution.run_id}` : null,
      ]
        .filter((value): value is string => Boolean(value))
        .join(" · "),
      id: `stage:${stage.stage_id}:${stage.index}`,
      message: display(
        stage.progress_detail ?? stage.progress_label,
        `Stage "${stageName}" failed without a published detail`,
      ),
      revision: display(input.stageExecution?.revision),
      severity: "error",
      source: "Stage",
      stageId: stage.stage_id,
      targetAction: {
        kind: "open-operations",
        label: "View in Operations",
        reason: stage.stage_id,
      },
    });
  }

  for (const entry of input.sessionErrors ?? []) {
    const code =
      entry.code && entry.code.trim().length > 0
        ? entry.code.trim()
        : `SESSION_${entry.category.toUpperCase()}_${entry.severity.toUpperCase()}`;
    const title = entry.title.trim();
    const body = entry.message.trim();
    const message =
      title && body && title !== body
        ? `${title}: ${body}`
        : body || title || "Session diagnostic error";
    const detail =
      [
        entry.category.toUpperCase(),
        entry.source.trim() || null,
        entry.path?.trim() || null,
        entry.count > 1 ? `×${entry.count} occurrences` : null,
        entry.detail?.trim() || null,
      ]
        .filter((value): value is string => Boolean(value))
        .join(" · ") || "Session diagnostic entry";
    rows.push({
      code,
      correlationId: entry.requestId ?? null,
      detail,
      id: `session:${entry.id}`,
      message,
      revision: entry.count > 1 ? `×${entry.count}` : "live",
      severity: entry.severity,
      source: "Session",
      targetAction:
        entry.category === "api" || entry.category === "backend"
          ? {
              kind: "open-logs",
              label: "Open Logs",
              reason: code,
            }
          : null,
    });
  }

  const severityOrder = { error: 0, warning: 1, info: 2 } as const;
  rows.sort((left, right) =>
    severityOrder[left.severity] - severityOrder[right.severity] ||
    left.source.localeCompare(right.source) ||
    left.id.localeCompare(right.id),
  );

  return {
    errorCount: rows.filter((row) => row.severity === "error").length,
    gaps: projectionGaps(input.resources),
    infoCount: rows.filter((row) => row.severity === "info").length,
    rows,
    warningCount: rows.filter((row) => row.severity === "warning").length,
  };
}

export function filterProblemRows(
  rows: readonly ProblemProjectionRow[],
  filters: ProblemsFilterState,
): ProblemProjectionRow[] {
  const query = filters.query.trim().toLowerCase();
  return rows.filter((row) => {
    if (filters.severity !== "all" && row.severity !== filters.severity) {
      return false;
    }
    if (filters.source !== "all" && row.source !== filters.source) {
      return false;
    }
    if (!query) return true;
    const haystack = [
      row.severity,
      row.source,
      row.code,
      row.message,
      row.detail,
      row.revision,
      row.objectId ?? "",
      row.geometryPath ?? "",
      row.stageId ?? "",
      row.commandId ?? "",
      row.commandKind ?? "",
      row.correlationId ?? "",
    ].join(" ").toLowerCase();
    return haystack.includes(query);
  });
}

export function serializeProblemRow(row: ProblemProjectionRow): string {
  const lines = [
    `[${row.severity.toUpperCase()}] ${row.source} · ${row.code}`,
    `Message: ${row.message}`,
    `Detail: ${row.detail}`,
    `Revision: ${row.revision}`,
  ];
  if (row.objectId) lines.push(`Object: ${row.objectId}`);
  if (row.geometryPath) lines.push(`Geometry path: ${row.geometryPath}`);
  if (row.stageId) lines.push(`Stage: ${row.stageId}`);
  if (row.commandId) lines.push(`Command: ${row.commandId}`);
  if (row.correlationId) lines.push(`Correlation: ${row.correlationId}`);
  if (row.blocks && row.blocks.length > 0) lines.push(`Blocks: ${row.blocks.join(", ")}`);
  return lines.join("\n");
}

export function serializeProblemsReport(
  rows: readonly ProblemProjectionRow[],
  gaps: readonly string[] = [],
): string {
  const sections: string[] = [];
  if (gaps.length > 0) {
    sections.push(`Projection gaps:\n${gaps.map((gap) => `- ${gap}`).join("\n")}`);
  }
  if (rows.length > 0) {
    sections.push(rows.map(serializeProblemRow).join("\n\n"));
  } else if (gaps.length === 0) {
    sections.push("No published problems.");
  }
  return sections.join("\n\n");
}
