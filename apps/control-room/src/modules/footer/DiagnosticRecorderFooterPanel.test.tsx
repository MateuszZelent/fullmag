import { readFileSync } from "node:fs";
import { join } from "node:path";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";

import { EventBus } from "@/kernel/events/EventBus";
import type { KernelEventMap } from "@/kernel/events/eventTypes";
import {
  findElements,
  installSimulationPreparationTestDom,
  TestEvent,
} from "@/kernel/layout/simulationPreparationTestDom.test-support";
import { DiagnosticRecorderController } from "@/kernel/performance/diagnostic-recorder/DiagnosticRecorderController";
import type { KernelApi } from "@/kernel/types";

import { DiagnosticRecorderFooterPanel } from "./DiagnosticRecorderFooterPanel";

const source = readFileSync(
  join(process.cwd(), "src/modules/footer/DiagnosticRecorderFooterPanel.tsx"),
  "utf8",
);

describe("DiagnosticRecorderFooterPanel", () => {
  it("uses the diagnostic recorder external store and export artifact", () => {
    expect(source).toContain("useDiagnosticRecorderSnapshot");
    expect(source).toContain("kernel.diagnosticRecorder.exportArtifact()");
    expect(source).toContain("serializeDiagnosticArtifactJson");
  });

  it("can request the full recorder dialog without owning dialog state", () => {
    expect(source).toContain("diagnostics:recorder-open-requested");
    expect(source).toContain("Open");
    expect(source).toContain("Export");
  });

  it("keeps export filename timestamp generation outside the JSX render path", () => {
    expect(source).toContain("handleExportClick");
    expect(source).not.toContain(
      "filename: `fullmag-diagnostics-${Date.now()}-${snapshot.scenario}.json`",
    );
  });

  it("handles start/stop/clear state transitions, profile changes, copy summary, and open dialog", async () => {
    const writeText = vi.fn(async () => undefined);
    const dom = installSimulationPreparationTestDom({
      clipboard: { writeText },
    });
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    let nowMs = 1_780_000_000_000;
    const recorder = new DiagnosticRecorderController({
      config: { enabled: false, profile: "session", scenario: "footer-test" },
      now: () => nowMs,
    });
    const bus = new EventBus<KernelEventMap>();
    const onOpenRequested = vi.fn();
    bus.subscribe("diagnostics:recorder-open-requested", onOpenRequested);

    const kernel = {
      bus,
      diagnosticRecorder: recorder,
    } as unknown as KernelApi;

    try {
      await act(async () => {
        root.render(<DiagnosticRecorderFooterPanel kernel={kernel} />);
      });

      expect(container.textContent).toContain("Idle");
      expect(container.textContent).toContain(
        "Press Start to capture a diagnostic bundle.",
      );
      expect(
        findElements(
          container,
          (el) => el.getAttribute("role") === "toolbar",
        ).length,
      ).toBe(1);
      expect(
        findElements(
          container,
          (el) => el.getAttribute("role") === "progressbar",
        ).length,
      ).toBe(2);

      // Select profile before starting
      const select = findElements(
        container,
        (el) => el.tagName === "SELECT",
      )[0];
      expect(select).toBeDefined();
      await act(async () => {
        if (select) {
          select.value = "viewport-3d";
          select.dispatchEvent(new TestEvent("change", { bubbles: true }));
        }
      });

      // Start recording
      const startBtn = findElements(
        container,
        (el) => el.tagName === "BUTTON" && el.textContent.trim() === "Start",
      )[0];
      expect(startBtn).toBeDefined();
      await act(async () => {
        startBtn?.click();
        await Promise.resolve();
      });

      expect(recorder.getSnapshot().recording).toBe(true);
      expect(recorder.getSnapshot().profile).toBe("viewport-3d");
      expect(container.textContent).toContain("Recording");

      // Capture a slow performance record + memory sample
      nowMs += 2_500;
      await act(async () => {
        recorder.record({
          byteLength: null,
          detail: {},
          droppedCount: 0,
          durationMs: 142.4,
          id: "slow-1",
          kind: "measure",
          lane: "main-thread",
          name: "viewport.rebuildMesh",
          severity: "critical",
          startTimeMs: nowMs - 142,
          timestampMs: nowMs,
        });
        await Promise.resolve();
      });

      expect(container.textContent).toContain("viewport.rebuildMesh");
      expect(container.textContent).toContain("142.4 ms");
      expect(container.textContent).toContain("Critical 1");

      // Copy summary report (one-shot button without aria-pressed)
      const copyBtn = findElements(
        container,
        (el) =>
          el.tagName === "BUTTON" && el.textContent.includes("Copy summary"),
      )[0];
      expect(copyBtn).toBeDefined();
      expect(copyBtn?.getAttribute("aria-pressed")).toBeNull();
      await act(async () => {
        copyBtn?.click();
      });
      expect(writeText).toHaveBeenCalledTimes(1);
      expect(writeText.mock.calls[0]?.[0]).toContain(
        "Fullmag Diagnostic Suspect Report",
      );

      // Open recorder dialog event
      const openBtn = findElements(
        container,
        (el) =>
          el.tagName === "BUTTON" && el.textContent.includes("Open recorder"),
      )[0];
      await act(async () => {
        openBtn?.click();
      });
      expect(onOpenRequested).toHaveBeenCalledWith({ source: "footer" });

      // Stop recording
      const stopBtn = findElements(
        container,
        (el) => el.tagName === "BUTTON" && el.textContent.trim() === "Stop",
      )[0];
      expect(stopBtn).toBeDefined();
      await act(async () => {
        stopBtn?.click();
        await Promise.resolve();
      });
      expect(recorder.getSnapshot().recording).toBe(false);
      expect(container.textContent).toContain("Idle");

      // Clear buffer
      const clearBtn = findElements(
        container,
        (el) =>
          el.tagName === "BUTTON" &&
          el.getAttribute("aria-label") === "Clear captured diagnostics",
      )[0];
      expect(clearBtn).toBeDefined();
      await act(async () => {
        clearBtn?.click();
        await Promise.resolve();
      });
      expect(recorder.getSnapshot().summary.recordCount).toBe(0);
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("enforces theme tokens and modern-web-guidance CSS in footer-recorder.css and diagnostic-recorder.css", () => {
    const footerCss = readFileSync(
      join(process.cwd(), "src/design/styles/footer-recorder.css"),
      "utf8",
    );
    const dialogCss = readFileSync(
      join(process.cwd(), "src/design/styles/diagnostic-recorder.css"),
      "utf8",
    );

    expect(footerCss).toContain("container: footer-recorder / size;");
    expect(footerCss).toContain("background: transparent;");
    expect(footerCss).toContain("background: var(--fm-section-bg);");
    expect(footerCss).toContain("border: 1px solid var(--fm-border-control);");
    expect(footerCss).toContain("@container footer-recorder (width >= 760px)");
    expect(footerCss).toContain("@container footer-recorder (height <= 210px)");
    expect(footerCss).toContain(
      "@container footer-recorder (height <= 175px) and (width >= 960px)",
    );
    expect(footerCss).toContain("@supports not (scrollbar-color: auto)");
    expect(footerCss).toContain("scrollbar-width: auto;");
    expect(footerCss).toContain("color-mix(in oklab,");
    expect(footerCss).toContain("@media (forced-colors: active)");
    expect(footerCss).not.toMatch(/#[\da-f]{3,8}\b|rgba?\(/i);

    expect(dialogCss).toContain("color: var(--fm-danger-text);");
    expect(dialogCss).toContain("color: var(--fm-warning-text);");
    expect(dialogCss).toContain("background: var(--fm-glass-strong);");
    expect(dialogCss).toContain("background: var(--fm-field-bg);");
    expect(dialogCss).toContain("border: 1px solid var(--fm-border-control);");
    expect(dialogCss).toContain("@container diagnostic-recorder-dialog (width < 760px)");
    expect(dialogCss).toContain("@supports not (scrollbar-color: auto)");
    expect(
      dialogCss.lastIndexOf("@supports not (scrollbar-color: auto)"),
    ).toBeGreaterThan(dialogCss.lastIndexOf("scrollbar-width: thin;"));
    expect(dialogCss).not.toMatch(/#[\da-f]{3,8}\b|rgba?\(/i);
  });
});
