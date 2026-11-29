import { describe, expect, it } from "vitest";

import {
  SESSION_EVENTS_WS_PATH,
  SESSION_STATUS_PATH,
  SIMULATION_COMMAND_DETAIL_PATH,
  SIMULATION_COMMANDS_PATH,
} from "@/kernel/api/apiPaths";
import type { RequestDiagnosticEntry } from "@/kernel/api/RequestDiagnosticsController";

import {
  buildTransportTrafficSummary,
  buildTransportMessagePreview,
  countCommandErrorEntries,
  countTransportErrorEntries,
  filterCommandEntries,
  filterTransportEntries,
  formatTransportDuration,
  formatTransportByteSize,
  formatTransportRate,
  formatTransportTimestamp,
  formatTransportTimestampSignature,
  formatTransportWindow,
  isCommandErrorEntry,
  isTransportErrorEntry,
  resolveTransportCorrelation,
  serializeTransportEntry,
  sortTransportEntries,
  summarizeTransportPath,
} from "./footerModel";

function entry(
  patch: Partial<RequestDiagnosticEntry>,
): RequestDiagnosticEntry {
  return {
    byteLength: null,
    channel: "http",
    contentType: null,
    detail: null,
    direction: "rx",
    durationMs: null,
    id: "entry-1",
    messageType: null,
    method: "GET",
    outcome: "ok",
    path: SESSION_STATUS_PATH,
    requestId: "req-1",
    status: 200,
    timestampMs: 0,
    ...patch,
  };
}

describe("footerModel", () => {
  it("formats payload sizes for transport logs", () => {
    expect(formatTransportByteSize(null)).toBe("—");
    expect(formatTransportByteSize(42)).toBe("42 B");
    expect(formatTransportByteSize(250 * 1024 * 1024)).toBe("250.0 MB");
  });

  it("uses a deterministic timestamp format", () => {
    expect(formatTransportTimestamp(Date.UTC(2026, 4, 14, 12, 34, 56))).toBe(
      "12:34:56.000",
    );
    expect(
      formatTransportTimestampSignature(Date.UTC(2026, 4, 14, 12, 34, 56, 789)),
    ).toBe("2026-05-14T12:34:56.789Z");
  });

  it("formats nullable transport latency", () => {
    expect(formatTransportDuration(null)).toBe("—");
    expect(formatTransportDuration(12.6)).toBe("13 ms");
  });

  it("formats transport traffic summary values", () => {
    expect(formatTransportRate(null)).toBe("—");
    expect(formatTransportRate(24.3)).toBe("24/min");
    expect(formatTransportWindow(500)).toBe("<1 s");
    expect(formatTransportWindow(12_200)).toBe("12 s");
    expect(formatTransportWindow(125_000)).toBe("2 min");
  });

  it("counts aggregated transport occurrences instead of visible rows", () => {
    const summary = buildTransportTrafficSummary([
      entry({
        byteLength: 512,
        channel: "websocket",
        firstTimestampMs: 1_000,
        occurrenceCount: 4,
        timestampMs: 4_000,
      }),
    ]);

    expect(summary).toMatchObject({
      byteLength: 512,
      rxCount: 4,
      totalCount: 4,
      websocketCount: 4,
      windowMs: 3_000,
    });
    expect(summary.estimatedEventsPerMinute).toBe(80);
    expect(summary.topEndpoints[0]).toMatchObject({ count: 4, rxCount: 4 });
  });

  it("builds compact clickable message previews", () => {
    expect(buildTransportMessagePreview(entry({ direction: "tx" }))).toBe(
      `TX GET ${SESSION_STATUS_PATH}`,
    );
    expect(
      buildTransportMessagePreview(
        entry({
          channel: "websocket",
          messageType: "resource.batch_changed",
        }),
      ),
    ).toBe("RX WS resource.batch_changed");
    expect(
      buildTransportMessagePreview(
        entry({
          channel: "performance",
          durationMs: 12.7,
          method: "MEASURE",
          path: "fullmag.viewport3d.buildViewport3DTopologyRenderModel",
        }),
      ),
    ).toBe("RX PERF fullmag.viewport3d.buildViewport3DTopologyRenderModel");
  });

  it("serializes full entries for the details modal", () => {
    const commandDetailPath = SIMULATION_COMMAND_DETAIL_PATH.replace(
      "{command_id}",
      "cmd-42",
    );

    expect(
      JSON.parse(
        serializeTransportEntry(
          entry({
            byteLength: 262144000,
            path: commandDetailPath,
            timestampMs: Date.UTC(2026, 4, 14, 12, 34, 56),
          }),
        ),
      ),
    ).toMatchObject({
      byteLength: 262144000,
      commandId: "cmd-42",
      path: commandDetailPath,
      resourceKey: commandDetailPath,
      timestamp: "2026-05-14T12:34:56.000Z",
    });
  });

  it("resolves transport correlation details from request metadata", () => {
    const commandDetailPath = SIMULATION_COMMAND_DETAIL_PATH.replace(
      "{command_id}",
      "cmd-42",
    );

    expect(
      resolveTransportCorrelation(
        entry({
          detail: "stage_id=stage-003",
          path: commandDetailPath,
        }),
      ),
    ).toEqual({
      commandId: "cmd-42",
      resourceKey: commandDetailPath,
      stageId: "stage-003",
    });

    expect(
      resolveTransportCorrelation(
        entry({
          detail: "attempt 1; command_id=cmd-77; accepted=true",
          path: SIMULATION_COMMANDS_PATH,
        }),
      ),
    ).toMatchObject({
      commandId: "cmd-77",
    });
  });

  it("filters entries by direction and channel", () => {
    const entries = [
      entry({ direction: "rx", id: "http-rx" }),
      entry({ channel: "websocket", direction: "rx", id: "ws-rx" }),
      entry({ channel: "performance", direction: "rx", id: "perf-rx" }),
      entry({ direction: "tx", id: "http-tx" }),
    ];

    expect(
      filterTransportEntries(entries, { channel: "http", direction: "rx" }).map(
        (item) => item.id,
      ),
    ).toEqual(["http-rx"]);
    expect(
      filterTransportEntries(entries, {
        channel: "transport",
        direction: "rx",
      }).map((item) => item.id),
    ).toEqual(["http-rx", "ws-rx"]);
    expect(
      filterTransportEntries(entries, {
        channel: "performance",
        direction: "rx",
      }).map((item) => item.id),
    ).toEqual(["perf-rx"]);
  });

  it("excludes React render profiler samples from footer logs", () => {
    const entries = [
      entry({
        channel: "performance",
        id: "react-render",
        path: "fullmag.react.render.WorkspaceDockLayout.update",
      }),
      entry({
        channel: "performance",
        id: "viewport-work",
        path: "fullmag.viewport3d.buildTopology",
      }),
    ];

    expect(
      filterTransportEntries(entries, {
        channel: "performance",
        direction: "rx",
      }).map((item) => item.id),
    ).toEqual(["viewport-work"]);
  });

  it("shows websocket message types as row targets", () => {
    expect(
      summarizeTransportPath(
        entry({
          channel: "websocket",
          messageType: "resource.batch_changed",
          path: SESSION_EVENTS_WS_PATH,
        }),
      ),
    ).toBe("resource.batch_changed");
  });

  it("sorts entries by requested transport columns", () => {
    const entries = [
      entry({
        byteLength: 2048,
        channel: "http",
        direction: "rx",
        durationMs: 40,
        id: "b",
        status: 200,
        timestampMs: 20,
      }),
      entry({
        byteLength: null,
        channel: "websocket",
        direction: "tx",
        durationMs: null,
        id: "c",
        status: null,
        timestampMs: 30,
      }),
      entry({
        byteLength: 1024,
        channel: "http",
        direction: "tx",
        durationMs: 10,
        id: "a",
        outcome: "error",
        status: 500,
        timestampMs: 10,
      }),
    ];

    expect(
      sortTransportEntries(entries, { direction: "desc", key: "time" }).map(
        (item) => item.id,
      ),
    ).toEqual(["c", "b", "a"]);
    expect(
      sortTransportEntries(entries, { direction: "asc", key: "direction" }).map(
        (item) => item.id,
      ),
    ).toEqual(["b", "a", "c"]);
    expect(
      sortTransportEntries(entries, { direction: "asc", key: "channel" }).map(
        (item) => item.id,
      ),
    ).toEqual(["a", "b", "c"]);
    expect(
      sortTransportEntries(entries, { direction: "asc", key: "status" }).map(
        (item) => item.id,
      ),
    ).toEqual(["b", "a", "c"]);
    expect(
      sortTransportEntries(entries, { direction: "asc", key: "size" }).map(
        (item) => item.id,
      ),
    ).toEqual(["a", "b", "c"]);
    expect(
      sortTransportEntries(entries, { direction: "asc", key: "latency" }).map(
        (item) => item.id,
      ),
    ).toEqual(["a", "b", "c"]);
  });

  it("summarizes transport traffic and top targets", () => {
    const summary = buildTransportTrafficSummary([
      entry({
        byteLength: 100,
        direction: "tx",
        id: "status-tx-1",
        timestampMs: 0,
      }),
      entry({
        byteLength: 200,
        direction: "tx",
        id: "status-tx-2",
        timestampMs: 10_000,
      }),
      entry({
        byteLength: 50,
        channel: "websocket",
        direction: "rx",
        id: "ws-rx",
        messageType: "resource.batch_changed",
        path: SESSION_EVENTS_WS_PATH,
        timestampMs: 20_000,
      }),
    ]);

    expect(summary).toMatchObject({
      byteLength: 350,
      httpCount: 2,
      performanceCount: 0,
      rxCount: 1,
      totalCount: 3,
      txCount: 2,
      websocketCount: 1,
      windowMs: 20_000,
    });
    expect(Math.round(summary.estimatedEventsPerMinute ?? 0)).toBe(9);
    expect(summary.topEndpoints.map((item) => item.label)).toEqual([
      SESSION_STATUS_PATH,
      "resource.batch_changed",
    ]);
    expect(summary.topEndpoints[0]).toMatchObject({
      byteLength: 300,
      count: 2,
      txCount: 2,
    });
  });

  it("identifies, counts, and filters transport and command errors and search queries", () => {
    const entries = [
      entry({ id: "ok-status", path: SESSION_STATUS_PATH, status: 200, outcome: "ok" }),
      entry({
        id: "tx-sent",
        direction: "tx",
        path: SIMULATION_COMMANDS_PATH,
        method: "POST",
        status: null,
        outcome: "sent",
      }),
      entry({
        id: "http-500",
        path: SIMULATION_COMMANDS_PATH,
        method: "POST",
        status: 500,
        outcome: "error",
        detail: "mesh solver timeout",
      }),
      entry({
        id: "http-net-err",
        path: SESSION_STATUS_PATH,
        status: 0,
        outcome: "network-error",
      }),
      entry({
        id: "http-aborted",
        path: SESSION_STATUS_PATH,
        status: null,
        outcome: "aborted",
      }),
      entry({
        id: "ws-err",
        channel: "websocket",
        messageType: "mesh.build.failed",
        outcome: "error",
        status: null,
      }),
      entry({
        id: "react-render-err",
        channel: "performance",
        path: "fullmag.react.render.FooterModule",
        outcome: "error",
        status: null,
      }),
    ];

    expect(isTransportErrorEntry(entries[0]!)).toBe(false);
    expect(isTransportErrorEntry(entries[1]!)).toBe(false);
    expect(isTransportErrorEntry(entries[2]!)).toBe(true);
    expect(isTransportErrorEntry(entries[3]!)).toBe(true);
    expect(isTransportErrorEntry(entries[4]!)).toBe(true);
    expect(isTransportErrorEntry(entries[5]!)).toBe(true);
    expect(countTransportErrorEntries(entries)).toBe(4);

    expect(
      filterTransportEntries(entries, {
        channel: "transport",
        direction: "all",
        errorsOnly: true,
      }).map((item) => item.id),
    ).toEqual(["http-500", "http-net-err", "http-aborted", "ws-err"]);

    expect(
      filterTransportEntries(entries, {
        channel: "transport",
        direction: "all",
        searchQuery: "TIMEOUT",
      }).map((item) => item.id),
    ).toEqual(["http-500"]);

    const commands = [
      {
        commandId: "study.compute.start",
        id: "c1",
        source: "ribbon",
        status: "completed",
        timestampMs: 100,
      },
      {
        commandId: "mesh.build",
        id: "c2",
        message: "degenerate triangle",
        source: "inspector",
        status: "failed",
        timestampMs: 200,
      },
      {
        commandId: "study.pause",
        disabledReason: "not running",
        id: "c3",
        source: "toolbar",
        status: "disabled",
        timestampMs: 300,
      },
    ] as const;

    expect(isCommandErrorEntry(commands[0]!)).toBe(false);
    expect(isCommandErrorEntry(commands[1]!)).toBe(true);
    expect(countCommandErrorEntries(commands)).toBe(2);
    expect(
      filterCommandEntries(commands, { errorsOnly: true }).map((item) => item.id),
    ).toEqual(["c2", "c3"]);
    expect(
      filterCommandEntries(commands, { searchQuery: "degenerate" }).map((item) => item.id),
    ).toEqual(["c2"]);
  });
});
