import { describe, expect, it, vi } from "vitest";

import { DATA_FIELD_VECTOR_PATH } from "@/kernel/api/apiPaths";
import { RequestDiagnosticsController } from "@/kernel/api/RequestDiagnosticsController";

import { DiagnosticRecorderController } from "./DiagnosticRecorderController";
import { DIAGNOSTIC_EVENT_NAMES, type DiagnosticRecord } from "./diagnosticRecorderTypes";

const MAGNETIZATION_FIELD_VECTOR_PATH = DATA_FIELD_VECTOR_PATH.replace(
  "{quantity_id}",
  "m",
);
const MAGNETIZATION_FIELD_VECTOR_QUERY_PATH = `${MAGNETIZATION_FIELD_VECTOR_PATH}?component=full`;

function record(patch: Partial<DiagnosticRecord> = {}): DiagnosticRecord {
  return {
    byteLength: null,
    detail: {},
    droppedCount: 0,
    durationMs: null,
    id: "record-1",
    kind: "mark",
    lane: "startup",
    name: DIAGNOSTIC_EVENT_NAMES.instrumentationLoaded,
    severity: "info",
    startTimeMs: null,
    timestampMs: 1_000,
    ...patch,
  };
}

describe("DiagnosticRecorderController", () => {
  it("drains early records once into the timeline stream", () => {
    const earlyDrain = vi.fn(() => [
      record({ id: "early-1", name: DIAGNOSTIC_EVENT_NAMES.kernelCreated }),
    ]);
    const controller = new DiagnosticRecorderController({
      config: { enabled: true },
      earlyRecorder: {
        drain: earlyDrain,
        exportArtifact: () => ({ droppedCount: 0, records: [], url: null }),
        mark: vi.fn(),
        record: vi.fn(),
        snapshot: () => ({
          droppedCount: 0,
          maxRecords: 512,
          records: [],
          stopped: false,
        }),
        stop: vi.fn(),
      },
    });

    expect(controller.drainEarlyRecorder()).toBe(1);
    expect(controller.getSnapshot().streams.timeline).toEqual([
      expect.objectContaining({ id: "early-1" }),
    ]);
    expect(earlyDrain).toHaveBeenCalledTimes(1);
  });

  it("records critical events while disabled and mirrors them to legacy diagnostics", () => {
    const legacyRecords: unknown[] = [];
    const controller = new DiagnosticRecorderController({
      config: { enabled: false },
      diagnostics: {
        record: (entry: unknown) => legacyRecords.push(entry),
      } as never,
    });

    controller.record(
      record({
        durationMs: 140,
        lane: "main-thread",
        name: DIAGNOSTIC_EVENT_NAMES.longTask,
        severity: "critical",
      }),
    );

    expect(controller.getSnapshot().summary.criticalCount).toBe(1);
    expect(legacyRecords).toEqual([
      expect.objectContaining({
        channel: "performance",
        durationMs: 140,
        path: "fullmag.diagnostic.browser.longtask",
      }),
    ]);
  });

  it("returns a stable snapshot reference until the recorder changes", () => {
    const controller = new DiagnosticRecorderController({
      config: { enabled: true },
    });

    const firstSnapshot = controller.getSnapshot();

    expect(controller.getSnapshot()).toBe(firstSnapshot);

    controller.mark("workspace.settled");
    const changedSnapshot = controller.getSnapshot();

    expect(changedSnapshot).not.toBe(firstSnapshot);
    expect(controller.getSnapshot()).toBe(changedSnapshot);
  });

  it("evicts low-severity records before critical records", () => {
    const controller = new DiagnosticRecorderController({
      config: { enabled: true, maxRecords: 2 },
    });

    controller.record(record({ id: "low-1", name: "low-1" }));
    controller.record(
      record({
        id: "critical-1",
        name: "critical-1",
        severity: "critical",
      }),
    );
    controller.record(record({ id: "low-2", name: "low-2" }));

    const snapshot = controller.getSnapshot();
    expect(snapshot.droppedCount).toBe(1);
    expect(snapshot.streams.timeline.map((entry) => entry.id)).toEqual([
      "critical-1",
      "low-2",
    ]);
  });

  it("exports a v1 artifact with summary data", () => {
    const controller = new DiagnosticRecorderController({
      config: { enabled: true, profile: "forensic", scenario: "boot" },
      now: () => 1_000,
    });
    controller.mark("workspace.settled");

    const artifact = controller.exportArtifact();

    expect(artifact.artifactVersion).toBe(1);
    expect(artifact.manifest.profile).toBe("forensic");
    expect(artifact.summary.recordCount).toBe(1);
    expect(artifact.streams.timeline[0]).toEqual(
      expect.objectContaining({ name: "workspace.settled" }),
    );
  });

  it("bridges request diagnostics into the request stream without response bodies", () => {
    const diagnostics = new RequestDiagnosticsController();
    const controller = new DiagnosticRecorderController({
      config: { enabled: true },
      diagnostics,
      now: () => 5_000,
    });

    diagnostics.record({
      byteLength: 256,
      channel: "http",
      contentType: "application/json",
      detail: "responseBody=secret-body",
      direction: "rx",
      durationMs: 40,
      etag: "\"field-1\"",
      method: "GET",
      outcome: "ok",
      path: MAGNETIZATION_FIELD_VECTOR_QUERY_PATH,
      requestId: "req-1",
      resourceKey: MAGNETIZATION_FIELD_VECTOR_QUERY_PATH,
      status: 200,
      timestampMs: 1_040,
    });

    expect(controller.getSnapshot().streams.requests).toEqual([
      expect.objectContaining({
        byteLength: 256,
        detail: expect.objectContaining({ detail: "[redacted]" }),
        durationMs: 40,
        etag: "\"field-1\"",
        method: "GET",
        name: DIAGNOSTIC_EVENT_NAMES.requestFinished,
        path: MAGNETIZATION_FIELD_VECTOR_PATH,
        query: "component=full",
        requestId: "req-1",
        resourceKey: MAGNETIZATION_FIELD_VECTOR_QUERY_PATH,
        status: 200,
      }),
    ]);
    expect(JSON.stringify(controller.exportArtifact())).not.toContain(
      "secret-body",
    );
  });

  it("bridges fullmag performance diagnostics into structured performance streams", () => {
    const diagnostics = new RequestDiagnosticsController();
    const controller = new DiagnosticRecorderController({
      config: { enabled: true },
      diagnostics,
    });

    diagnostics.record({
      channel: "performance",
      contentType: null,
      detail:
        "performance measure;bucket=viewport-build;source=topology;suppressedSinceLast=0",
      direction: "rx",
      durationMs: 500,
      method: "MEASURE",
      outcome: "ok",
      path: "fullmag.viewport3d.buildViewport3DTopologyRenderModel",
      requestId: "performance-measure",
      status: null,
      timestampMs: 2_000,
    });

    expect(controller.getSnapshot().streams.performance).toEqual([
      expect.objectContaining({
        detail: expect.objectContaining({
          bucket: "viewport-build",
          source: "topology",
          suppressedSinceLast: 0,
        }),
        durationMs: 500,
        lane: "viewport-3d",
        name: "fullmag.viewport3d.buildViewport3DTopologyRenderModel",
        severity: "critical",
      }),
    ]);
  });

  it("keeps viewport frame diagnostics in the viewport stream without marking idle windows critical", () => {
    const idleDiagnostics = new RequestDiagnosticsController();
    const idleController = new DiagnosticRecorderController({
      config: { enabled: false },
      diagnostics: idleDiagnostics,
    });
    idleDiagnostics.record({
      channel: "performance",
      contentType: null,
      detail: "frames=1;windowMs=189024.8;fps=0.0",
      direction: "rx",
      durationMs: 189_024.8,
      messageType: "viewport-frame-window",
      method: "SAMPLE",
      outcome: "ok",
      path: "fullmag.viewport3d.frame-window",
      requestId: "viewport3d-frame-window",
      status: null,
      timestampMs: 200_000,
    });
    expect(idleController.getSnapshot().summary.criticalCount).toBe(0);
    expect(idleController.getSnapshot().summary.recordCount).toBe(0);

    const activeDiagnostics = new RequestDiagnosticsController();
    const controller = new DiagnosticRecorderController({
      config: { enabled: true },
      diagnostics: activeDiagnostics,
    });
    activeDiagnostics.record({
      channel: "performance",
      contentType: null,
      detail: "frames=1;windowMs=189024.8;fps=0.0",
      direction: "rx",
      durationMs: 189_024.8,
      messageType: "viewport-frame-window",
      method: "SAMPLE",
      outcome: "ok",
      path: "fullmag.viewport3d.frame-window",
      requestId: "viewport3d-frame-window",
      status: null,
      timestampMs: 200_000,
    });

    const snapshot = controller.getSnapshot();
    expect(snapshot.streams.viewport3d).toEqual([
      expect.objectContaining({
        detail: expect.objectContaining({ frames: 1, windowMs: 189_024.8 }),
        durationMs: null,
        kind: "viewport-frame-window",
        lane: "viewport-3d",
        name: "fullmag.viewport3d.frame-window",
        severity: "info",
      }),
    ]);
    expect(snapshot.summary.criticalCount).toBe(0);
    expect(snapshot.summary.slowestRecord).toBeNull();
    expect(snapshot.streams.timeline).toEqual([]);
  });

  it("classifies bridged browser longtasks and long animation frames as warning under 1000ms and critical at 1000ms+", () => {
    const diagnostics = new RequestDiagnosticsController();
    const controller = new DiagnosticRecorderController({
      config: { enabled: true },
      diagnostics,
    });

    diagnostics.record({
      channel: "performance",
      contentType: null,
      detail: "name=long-animation-frame;source=/_next/static/chunks/app.js",
      direction: "rx",
      durationMs: 600,
      messageType: "long-animation-frame",
      method: "LOAF",
      outcome: "ok",
      path: "fullmag.browser.long-animation-frame",
      requestId: "browser-long-animation-frame",
      status: null,
      timestampMs: 3_000,
    });
    diagnostics.record({
      channel: "performance",
      contentType: null,
      detail: "name=self;source=self",
      direction: "rx",
      durationMs: 1_100,
      messageType: "longtask",
      method: "LONGTASK",
      outcome: "ok",
      path: "fullmag.browser.longtask",
      requestId: "browser-longtask",
      status: null,
      timestampMs: 5_000,
    });

    const snapshot = controller.getSnapshot();
    expect(snapshot.summary.warningCount).toBe(1);
    expect(snapshot.summary.criticalCount).toBe(1);
  });

  it("keeps viewport 3D build-engine records in a typed artifact stream", () => {
    const controller = new DiagnosticRecorderController({
      config: { enabled: true },
    });

    controller.record({
      byteLength: 4096,
      buildKey: "vector-glyph:key",
      buildLane: "vector-glyph",
      buildState: "ready",
      detail: {
        buildLane: "vector-glyph",
        state: "ready",
      },
      displayedRevision: null,
      droppedBecauseObsolete: false,
      droppedCount: 0,
      durationMs: 360,
      fallbackReason: null,
      id: "build-vector",
      inputBytes: 2048,
      itemCount: 1200,
      kind: "viewport-3d-build-job",
      lane: "viewport-3d",
      mainAdoptMs: 8,
      mainUploadMs: 12,
      name: "fullmag.viewport3d.build-engine.vector-glyph",
      outputBytes: 4096,
      queueWaitMs: 240,
      revisionSummary: "topology=1 field=2",
      severity: "warning",
      startTimeMs: 10,
      targetRevision: null,
      timestampMs: 370,
      transferMs: 20,
      visibleState: null,
      workerComputeMs: 80,
    });

    expect(controller.getSnapshot().streams.viewport3dBuild).toEqual([
      expect.objectContaining({
        buildLane: "vector-glyph",
        buildState: "ready",
        queueWaitMs: 240,
        workerComputeMs: 80,
      }),
    ]);
    expect(controller.getSnapshot().streams.performance).toEqual([]);
  });

  it("keeps viewport 3D worker-pool status in a typed artifact stream", () => {
    const controller = new DiagnosticRecorderController({
      config: { enabled: true },
    });

    controller.record({
      activeJobs: 2,
      byteLength: null,
      detail: {
        poolId: "vector-glyph",
      },
      droppedCount: 0,
      durationMs: null,
      id: "pool-vector",
      kind: "viewport-3d-worker-pool",
      lane: "worker",
      maxWorkers: 2,
      name: "fullmag.viewport3d.worker-pool.vector-glyph",
      poolId: "vector-glyph",
      severity: "info",
      startTimeMs: null,
      timestampMs: 370,
      workerCount: 2,
    });

    expect(controller.getSnapshot().streams.viewport3dWorkerPools).toEqual([
      expect.objectContaining({
        activeJobs: 2,
        maxWorkers: 2,
        poolId: "vector-glyph",
        workerCount: 2,
      }),
    ]);
    expect(controller.getSnapshot().streams.timeline).toEqual([]);
  });
});
