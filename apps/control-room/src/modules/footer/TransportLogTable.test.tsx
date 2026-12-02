import { readFileSync } from "node:fs";
import { join } from "node:path";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { SESSION_STATUS_PATH } from "@/kernel/api/apiPaths";
import type { CommandDetailResource } from "@/kernel/api/apiTypes";
import type { RequestDiagnosticEntry } from "@/kernel/api/RequestDiagnosticsController";
import {
  findElements,
  installSimulationPreparationTestDom,
} from "@/kernel/layout/simulationPreparationTestDom.test-support";
import type { ResourceResult } from "@/kernel/resources/resourceTypes";

import {
  CommandCorrelationPanel,
  TransportLogTable,
} from "./TransportLogTable";

function makeTransportEntry(
  patch: Partial<RequestDiagnosticEntry>,
): RequestDiagnosticEntry {
  return {
    byteLength: 128,
    channel: "http",
    contentType: "application/json",
    detail: null,
    direction: "tx",
    durationMs: 8,
    id: "status-tx-1",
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

describe("TransportLogTable", () => {
  it("renders a compact traffic summary above transport rows", () => {
    const entries: RequestDiagnosticEntry[] = [
      makeTransportEntry({
        byteLength: 128,
        id: "status-tx-1",
        requestId: "req-1",
        timestampMs: 0,
      }),
      makeTransportEntry({
        byteLength: 256,
        durationMs: 9,
        id: "status-tx-2",
        requestId: "req-2",
        timestampMs: 10_000,
      }),
    ];

    const html = renderToStaticMarkup(<TransportLogTable entries={entries} />);

    expect(html).toContain("Transport traffic summary");
    expect(html).toContain("2x");
    expect(html).toContain(SESSION_STATUS_PATH);
    expect(html).toContain("384 B");
    expect(html).toContain('role="table"');
    expect(html).toContain('tabindex="0"');
  });

  it("renders default and filtered empty states with reset callback", async () => {
    const defaultHtml = renderToStaticMarkup(<TransportLogTable entries={[]} />);
    expect(defaultHtml).toContain("No transport events captured yet.");
    expect(defaultHtml).toContain('class="fm-footer-live-region"');

    const onResetFilters = vi.fn();
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () => {
        root.render(
          <TransportLogTable
            entries={[]}
            hasActiveFilters
            searchQuery="missing"
            onResetFilters={onResetFilters}
          />,
        );
      });

      expect(container.textContent).toContain(
        "No transport events match the active filters.",
      );
      const resetButton = findElements(
        container,
        (el) =>
          el.tagName === "BUTTON" && el.textContent.includes("Reset filters"),
      )[0];
      await act(async () => {
        resetButton?.click();
      });
      expect(onResetFilters).toHaveBeenCalledTimes(1);
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("supports column sorting, status badges, paused indicator, and one-click row copy", async () => {
    const writeText = vi.fn(async () => undefined);
    const dom = installSimulationPreparationTestDom({
      clipboard: { writeText },
    });
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    const entries: RequestDiagnosticEntry[] = [
      makeTransportEntry({
        channel: "http",
        direction: "rx",
        durationMs: 120,
        id: "err-1",
        outcome: "error",
        path: "/api/v2/simulation/run",
        requestId: "req-err",
        status: 500,
        timestampMs: 2_000,
      }),
      makeTransportEntry({
        channel: "websocket",
        direction: "rx",
        durationMs: 4,
        id: "ws-1",
        messageType: "resource.batch_changed",
        outcome: "ok",
        path: "/ws/events",
        requestId: "req-ws",
        status: null,
        timestampMs: 1_000,
      }),
    ];

    try {
      await act(async () => {
        root.render(
          <TransportLogTable entries={entries} paused totalCount={5} />,
        );
      });

      expect(container.textContent).toContain("1 err");
      expect(container.textContent).toContain("Paused");
      expect(container.textContent).toContain("2/5");
      expect(container.textContent).toContain("500 error");
      expect(container.textContent).toContain("RX WS resource.batch_changed");

      const latencySort = findElements(
        container,
        (el) => el.tagName === "BUTTON" && el.textContent.includes("Latency"),
      )[0];
      expect(latencySort).toBeDefined();
      await act(async () => {
        latencySort?.click();
      });
      expect(latencySort?.getAttribute("data-active")).toBe("true");

      const copyBtn = findElements(
        container,
        (el) =>
          el.tagName === "BUTTON" &&
          (el.getAttribute("aria-label") ?? "").startsWith("Copy RX GET"),
      )[0];
      expect(copyBtn).toBeDefined();
      expect(copyBtn?.getAttribute("aria-pressed")).toBeNull();
      await act(async () => {
        copyBtn?.click();
      });
      expect(writeText).toHaveBeenCalledTimes(1);
      expect(writeText.mock.calls[0]?.[0]).toContain('"/api/v2/simulation/run"');

      const liveRegion = findElements(
        container,
        (el) => el.getAttribute("role") === "status",
      )[0];
      expect(liveRegion?.textContent).toContain("Copied RX GET");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("renders correlated command detail in the transport log dialog", () => {
    const command: CommandDetailResource = {
      accepted_at_unix_ms: 1_778_780_000_000,
      checkpoint_ref: "checkpoint-1",
      command_id: "cmd-42",
      completion_status: "completed",
      created_at_unix_ms: 1,
      diagnostics: [
        {
          message: "Command produced stage artifacts.",
          resource_key: "data/artifacts",
          revision: 2,
          severity: "info",
        },
      ],
      kind: "compute_energies",
      reason: "user_requested",
      resource_invalidations: [
        {
          reason: "energy history",
          resource_key: "simulation/solver/energies/history",
          revision: 12,
          state: "observed",
        },
      ],
      requested_execution: {
        backend: "fem",
        device: "gpu",
        mode: "strict",
        precision: "double",
      },
      resolved_execution: {
        backend: "mfem",
        device: "gpu",
        mode: "strict",
        precision: "double",
        worker: "local-gpu-0",
      },
      resume_from_checkpoint_ref: "checkpoint-0",
      run_id: "run-1",
      seq: 42,
      stage_id: "stage-003",
      stage_index: 3,
      started_at_unix_ms: 1_778_780_000_500,
      state_transition: "restored",
      status: "completed",
      terminal_at_unix_ms: 1_778_780_001_000,
    } as CommandDetailResource;
    const detail: ResourceResult<CommandDetailResource | null> = {
      data: command,
      error: null,
      refetch: () => undefined,
      revision: 42,
      status: "ready",
    };

    const html = renderToStaticMarkup(
      <CommandCorrelationPanel commandId="cmd-42" detail={detail} />,
    );

    expect(html).toContain("Correlated command detail");
    expect(html).toContain("compute_energies");
    expect(html).toContain("run-1");
    expect(html).toContain("fem / gpu / double / strict");
    expect(html).toContain("mfem / gpu / double / strict / worker=local-gpu-0");
    expect(html).toContain("stage-003");
    expect(html).toContain("simulation/solver/energies/history@12 observed");
    expect(html).toContain("data/artifacts@2");
    expect(html).toContain("checkpoint-1");
    expect(html).toContain("restored");
  });

  it("follows modern-web-guidance CSS patterns in footer-transport-log.css", () => {
    const css = readFileSync(
      join(process.cwd(), "src/design/styles/footer-transport-log.css"),
      "utf8",
    );
    expect(css).toContain("container: transport-log / inline-size;");
    expect(css).toContain("@container transport-log (width < 760px)");
    expect(css).toContain("@container transport-log (width < 560px)");
    expect(css).toContain("@supports not (scrollbar-color: auto)");
    expect(css).toContain("scrollbar-width: auto;");
    expect(css.lastIndexOf("@supports not (scrollbar-color: auto)")).toBeGreaterThan(
      css.lastIndexOf("scrollbar-width: thin;"),
    );
    expect(css).toContain(".fm-footer-log-dialog__raw");
    expect(css).toContain(".fm-footer-traffic__top > li > span:is(:hover, :focus-visible)");
    expect(css).toContain("color-mix(in oklab,");
    expect(css).toContain("var(--fm-glass-strong)");
    expect(css).toContain("var(--fm-danger-text)");
    expect(css).toContain("var(--fm-warning-text)");
    expect(css).toContain("var(--fm-success-text)");
    expect(css).toContain("@media (forced-colors: active)");
    expect(css).toContain("@media (pointer: coarse)");
    expect(css).not.toMatch(/#[\da-f]{3,8}\b|rgba?\(/i);
  });
});
