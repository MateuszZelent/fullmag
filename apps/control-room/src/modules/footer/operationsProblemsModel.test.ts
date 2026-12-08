import { describe, expect, it } from "vitest";

import type {
  CommandQueueStatusResource,
  GeometryDiagnosticsResource,
  MeshActiveBuildResource,
  MeshLastSuccessfulBuildResource,
  SimulationPreparationResource,
  StageExecutionResource,
} from "@/kernel/api/apiTypes";
import type { SessionErrorEntry } from "@/kernel/diagnostics/sessionErrorStore";

import {
  buildProblemsProjection,
  filterProblemRows,
  serializeProblemRow,
  serializeProblemsReport,
} from "./operationsProblemsModel";

const commandQueue: CommandQueueStatusResource = {
  accepted_count: 0,
  can_accept_commands: true,
  commands: [
    {
      command_id: "grid-12",
      completed_at_unix_ms: 12,
      completion_status: "completed",
      created_at_unix_ms: 10,
      kind: "fdm_grid_refresh",
      reason: "explicit_build_grid",
      seq: 12,
      status: "completed",
    },
    {
      command_id: "mesh-13",
      completed_at_unix_ms: 14,
      completion_status: "failed",
      created_at_unix_ms: 13,
      error: "candidate quality certificate rejected",
      kind: "mesh_build",
      seq: 13,
      status: "failed",
    },
  ],
  completed_count: 1,
  dispatched_count: 0,
  failed_count: 1,
  pending_count: 0,
  rejected_count: 0,
  revision: 13,
  running_count: 0,
  runtime_controls: [],
};

const preparation: SimulationPreparationResource = {
  active_stage_id: "meshing",
  completed_at_unix_ms: null,
  failure: null,
  log_tail: [],
  preparation_id: "prep-12",
  receipt: null,
  requested_execution: { backend: "fem", device: "cpu" },
  resolved_execution: { backend: "fem", device: "cpu" },
  revision: 21,
  stages: [
    {
      completed_at_unix_ms: null,
      detail: "Building shared-domain mesh",
      duration_ms: null,
      id: "meshing",
      label: "Mesh",
      progress_label: "Gmsh pass 2",
      progress_percent: null,
      started_at_unix_ms: 20,
      status: "active",
    },
  ],
  started_at_unix_ms: 20,
  status: "running",
};

const meshBuild = {
  active_build: null,
  last_build_error: "candidate quality certificate rejected",
  last_build_summary: {
    build_id: "mesh-good-7",
    mesh_name: "shared-domain",
    status: "completed",
  },
  mesh_pipeline_status: null,
  revision: 22,
} as unknown as MeshActiveBuildResource;

const latestSuccessfulMesh = {
  last_build_error: "candidate quality certificate rejected",
  last_success: {
    build_id: "mesh-good-7",
    mesh_name: "shared-domain",
    source_scene_revision: 12,
    status: "completed",
  },
  revision: 22,
  source_scene_revision: 12,
} as unknown as MeshLastSuccessfulBuildResource;

const geometryDiagnostics: GeometryDiagnosticsResource = {
  backend_target: "fem",
  diagnostics: [
    {
      blocks: ["mesh"],
      code: "GEOMETRY_SELF_INTERSECTION",
      geometry_path: "features/union-1",
      id: "geometry-1",
      message: "Union produced a self-intersection.",
      object_id: "body",
      severity: "error",
    },
    {
      code: "THIN_FEATURE",
      id: "geometry-2",
      message: "Thin feature may require local refinement.",
      severity: "warning",
    },
  ],
  scene_revision: 12,
  status: "invalid",
};

describe("operationsProblemsModel", () => {
  it("projects source diagnostics and preserves last-good mesh identity", () => {
    const model = buildProblemsProjection({
      commandQueue,
      geometryDiagnostics,
      latestSuccessfulMesh,
      meshBuild,
      preparation,
    });

    expect(model).toMatchObject({ errorCount: 3, warningCount: 1 });
    expect(
      model.rows.find((row) => row.code === "MESH_BUILD_FAILED"),
    ).toMatchObject({
      detail: "Last good: mesh-good-7; scene revision 12",
      message: "candidate quality certificate rejected",
    });
    expect(model.rows.map((row) => row.code)).toContain(
      "GEOMETRY_SELF_INTERSECTION",
    );
    expect(model.rows.map((row) => row.code)).toContain("COMMAND_FAILED");
  });

  it("reports projection gaps separately from domain problems", () => {
    const model = buildProblemsProjection({
      commandQueue: null,
      geometryDiagnostics: null,
      latestSuccessfulMesh: null,
      meshBuild: null,
      preparation: null,
      resources: [
        {
          error: new Error("request failed"),
          label: "Geometry diagnostics",
          status: "error",
        },
      ],
    });

    expect(model.rows).toEqual([]);
    expect(model.gaps).toEqual(["Geometry diagnostics: request failed"]);
  });

  it("attaches jump target metadata, filters by severity/source/query, and serializes reports", () => {
    const model = buildProblemsProjection({
      commandQueue,
      geometryDiagnostics,
      latestSuccessfulMesh,
      meshBuild,
      preparation,
      resources: [
        {
          label: "Commands",
          status: "stale",
        },
      ],
    });

    const geometryRow = model.rows.find((row) => row.code === "GEOMETRY_SELF_INTERSECTION");
    expect(geometryRow).toMatchObject({
      geometryPath: "features/union-1",
      objectId: "body",
      targetAction: {
        kind: "focus-object",
        label: "Focus object",
        objectId: "body",
      },
    });

    const commandRow = model.rows.find((row) => row.code === "COMMAND_FAILED");
    expect(commandRow).toMatchObject({
      commandId: "mesh-13",
      commandKind: "mesh_build",
      targetAction: {
        kind: "open-operations",
        label: "View in Operations",
        reason: "mesh-13",
      },
    });

    expect(
      filterProblemRows(model.rows, { query: "", severity: "warning", source: "all" }),
    ).toHaveLength(1);
    expect(
      filterProblemRows(model.rows, { query: "", severity: "all", source: "Mesh" }),
    ).toHaveLength(1);
    expect(
      filterProblemRows(model.rows, { query: "union-1", severity: "error", source: "Geometry" }),
    ).toHaveLength(1);

    const singleReport = serializeProblemRow(geometryRow!);
    expect(singleReport).toContain("[ERROR] Geometry · GEOMETRY_SELF_INTERSECTION");
    expect(singleReport).toContain("Object: body");
    expect(singleReport).toContain("Geometry path: features/union-1");

    const fullReport = serializeProblemsReport(model.rows, model.gaps);
    expect(fullReport).toContain("Projection gaps:");
    expect(fullReport).toContain("Commands: showing stale published data");
    expect(fullReport).toContain("MESH_BUILD_FAILED");
  });

  it("includes session errors and failed stage executions so Problems never shows 0 when badge is non-zero", () => {
    const sessionErrors: SessionErrorEntry[] = [
      {
        id: "err-1",
        fingerprint: "fp-1",
        category: "api",
        severity: "error",
        source: "http-client",
        code: "HTTP_404",
        title: "API HTTP 404",
        message: "GET /v2/sessions/current/simulation/preparation failed",
        detail: "attempt 1",
        path: "/v2/sessions/current/simulation/preparation",
        requestId: "req-404",
        firstSeenMs: 1000,
        lastSeenMs: 2000,
        count: 2,
        sessionId: "sess-1",
      },
      {
        id: "warn-1",
        fingerprint: "fp-2",
        category: "frontend",
        severity: "warning",
        source: "viewport",
        code: null,
        title: "WebGL context warning",
        message: "Slow shader compile",
        detail: null,
        path: null,
        requestId: null,
        firstSeenMs: 1500,
        lastSeenMs: 1500,
        count: 1,
        sessionId: "sess-1",
      },
    ];

    const stageExecution: StageExecutionResource = {
      active_stage_index: null,
      active_stage_kind: null,
      completed_stage_indexes: [0],
      request_scope_epoch: "scope-1",
      revision: 9,
      run_id: "run-live-1",
      runtime_state: "failed",
      session_epoch: "sess-1@1",
      session_id: "sess-1",
      stage_statuses: ["completed", "failed"],
      stages: [
        {
          converged: true,
          index: 0,
          kind: "relax",
          label: "Relax 1",
          stage_id: "relax",
          status: "completed",
        },
        {
          command_id: "cmd-solve-2",
          converged: false,
          index: 1,
          kind: "eigenmodes",
          label: "Eigenmodes 2",
          progress_detail: "native FEM modal generation exceeds the accepted artifact budget",
          reason: "backend_error",
          stage_id: "eigenmodes",
          status: "failed",
        },
      ],
      total_stages: 2,
    };

    const model = buildProblemsProjection({
      commandQueue: null,
      geometryDiagnostics: null,
      latestSuccessfulMesh: null,
      meshBuild: null,
      preparation: null,
      sessionErrors,
      stageExecution,
    });

    expect(model.errorCount).toBe(2);
    expect(model.warningCount).toBe(1);
    expect(model.rows).toHaveLength(3);

    const apiRow = model.rows.find((row) => row.id === "session:err-1");
    expect(apiRow).toMatchObject({
      code: "HTTP_404",
      correlationId: "req-404",
      revision: "×2",
      severity: "error",
      source: "Session",
      targetAction: { kind: "open-logs", label: "Open Logs", reason: "HTTP_404" },
    });
    expect(apiRow?.detail).toContain("×2 occurrences");

    const stageRow = model.rows.find((row) => row.id === "stage:eigenmodes:1");
    expect(stageRow).toMatchObject({
      code: "STAGE_BACKEND_ERROR",
      commandId: "cmd-solve-2",
      revision: "9",
      severity: "error",
      source: "Stage",
      stageId: "eigenmodes",
      targetAction: { kind: "open-operations", label: "View in Operations", reason: "eigenmodes" },
    });
    expect(stageRow?.message).toContain("exceeds the accepted artifact budget");

    expect(
      filterProblemRows(model.rows, { query: "", severity: "all", source: "Session" }),
    ).toHaveLength(2);
    expect(
      filterProblemRows(model.rows, { query: "", severity: "all", source: "Stage" }),
    ).toHaveLength(1);
  });
});
