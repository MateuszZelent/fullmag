import { readFileSync } from "node:fs";
import { join } from "node:path";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import type { CommandDiagnosticEntry } from "@/kernel/commands/CommandDiagnosticsController";
import {
  findElements,
  installSimulationPreparationTestDom,
} from "@/kernel/layout/simulationPreparationTestDom.test-support";

vi.mock("@/kernel/resources/studyRuntimeResources", () => ({
  useCommandDetailResource: (commandId: string | null) => ({
    data: commandId
      ? {
          command_id: commandId,
          kind: "compute_fields",
          seq: 7,
          status: "completed",
        }
      : null,
    error: null,
    refetch: () => undefined,
    revision: 1,
    status: "ready",
  }),
}));

vi.mock("@/shared/runtime/CommandDetailDialog", () => ({
  CommandDetailDialog: ({
    commandId,
  }: {
    commandId: string | null;
  }) =>
    commandId ? (
      <div data-testid="command-detail-dialog">Command detail: {commandId}</div>
    ) : null,
}));

import { CommandAuditTable } from "./CommandAuditTable";

function makeEntry(
  patch: Partial<CommandDiagnosticEntry>,
): CommandDiagnosticEntry {
  return {
    backendCommandId: null,
    commandId: "study.compute-fields",
    disabledReason: null,
    id: "cmd-1",
    message: null,
    source: "ribbon",
    sourceDetail: "study",
    status: "completed",
    timestampMs: 1_779_000_000_000,
    ...patch,
  };
}

describe("CommandAuditTable", () => {
  it("renders command audit source, status, and disabled reason", () => {
    const entries: CommandDiagnosticEntry[] = [
      makeEntry({
        commandId: "study.compute-fields",
        disabledReason: "Field data plane is unavailable.",
        id: "1",
        message: "Field data plane is unavailable.",
        source: "ribbon",
        sourceDetail: "study",
        status: "disabled",
      }),
    ];

    const html = renderToStaticMarkup(<CommandAuditTable entries={entries} />);

    expect(html).toContain("Command audit");
    expect(html).toContain("study.compute-fields");
    expect(html).toContain('title="study.compute-fields"');
    expect(html).toContain("ribbon:study");
    expect(html).toContain("disabled");
    expect(html).toContain("Field data plane is unavailable.");
    expect(html).toContain('tabindex="0"');
    expect(html).toContain('role="region"');
    expect(html).not.toMatch(/<summary[^>]*>[\s\S]*<h[1-6]\b/i);
  });

  it("renders no markup when there are no command audit entries", () => {
    const html = renderToStaticMarkup(<CommandAuditTable entries={[]} />);

    expect(html).toBe("");
  });

  it("filters by status chips, resets filters, copies JSON, and opens CommandDetailDialog", async () => {
    const writeText = vi.fn(async () => undefined);
    const dom = installSimulationPreparationTestDom({
      clipboard: { writeText },
    });
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    const entries: CommandDiagnosticEntry[] = [
      makeEntry({
        backendCommandId: "backend-cmd-42",
        commandId: "study.run",
        id: "e1",
        message: "Accepted",
        status: "completed",
      }),
      makeEntry({
        commandId: "study.export",
        disabledReason: "No active run.",
        id: "e2",
        status: "disabled",
      }),
      makeEntry({
        commandId: "mesh.build",
        id: "e3",
        message: "Queued",
        status: "pending",
      }),
    ];

    try {
      await act(async () => {
        root.render(<CommandAuditTable entries={entries} />);
      });

      const buttons = findElements(container, (el) => el.tagName === "BUTTON");
      const errorsChip = buttons.find((btn) =>
        btn.textContent.includes("Errors"),
      );
      const pendingChip = buttons.find((btn) =>
        btn.textContent.includes("Pending"),
      );
      expect(errorsChip?.getAttribute("aria-pressed")).toBe("false");
      expect(pendingChip?.getAttribute("aria-pressed")).toBe("false");

      await act(async () => {
        errorsChip?.click();
      });
      expect(errorsChip?.getAttribute("aria-pressed")).toBe("true");
      expect(container.textContent).toContain("study.export");
      expect(container.textContent).not.toContain("study.run");

      await act(async () => {
        pendingChip?.click();
      });
      expect(pendingChip?.getAttribute("aria-pressed")).toBe("true");
      expect(container.textContent).toContain("mesh.build");
      expect(container.textContent).not.toContain("study.export");

      const resetBtn = findElements(
        container,
        (el) =>
          el.tagName === "BUTTON" &&
          el.getAttribute("aria-label") === "Reset command filters",
      )[0];
      expect(resetBtn).toBeDefined();
      await act(async () => {
        resetBtn?.click();
      });
      expect(container.textContent).toContain("study.run");
      expect(container.textContent).toContain("study.export");
      expect(container.textContent).toContain("mesh.build");

      const copyBtn = findElements(
        container,
        (el) =>
          el.tagName === "BUTTON" &&
          el.getAttribute("aria-label") === "Copy command study.run",
      )[0];
      expect(copyBtn).toBeDefined();
      expect(copyBtn?.getAttribute("aria-pressed")).toBeNull();
      await act(async () => {
        copyBtn?.click();
      });
      expect(writeText).toHaveBeenCalledTimes(1);
      expect(writeText.mock.calls[0]?.[0]).toContain('"commandId": "study.run"');

      const liveRegion = findElements(
        container,
        (el) => el.getAttribute("role") === "status",
      ).at(-1);
      expect(liveRegion?.textContent).toContain("Copied command study.run");

      const inspectBtn = findElements(
        container,
        (el) =>
          el.tagName === "BUTTON" &&
          el.getAttribute("aria-label") === "Inspect command study.run",
      )[0];
      expect(inspectBtn).toBeDefined();
      await act(async () => {
        inspectBtn?.click();
      });
      expect(container.textContent).toContain("Command detail: backend-cmd-42");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("shows a clean filtered empty state when searchQuery matches no commands", async () => {
    const onResetFilters = vi.fn();
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () => {
        root.render(
          <CommandAuditTable
            entries={[makeEntry({ commandId: "study.run" })]}
            searchQuery="nonexistent"
            onResetFilters={onResetFilters}
          />,
        );
      });
      expect(container.textContent).toContain(
        "No commands match the active filter.",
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

  it("follows modern-web-guidance CSS patterns in footer-command-audit.css", () => {
    const css = readFileSync(
      join(process.cwd(), "src/design/styles/footer-command-audit.css"),
      "utf8",
    );
    expect(css).toContain("container: command-audit / inline-size;");
    expect(css).toContain("@container command-audit (width < 520px)");
    expect(css).toContain("@supports not (scrollbar-color: auto)");
    expect(css).toContain("scrollbar-width: auto;");
    expect(css).toContain(".fm-footer-command-audit__row:is(:hover, :focus-within) .fm-footer-command-audit__cell-text");
    expect(css).toContain("color-mix(in oklab,");
    expect(css).toContain("var(--fm-danger-text)");
    expect(css).toContain("var(--fm-glass-strong)");
    expect(css).toContain("@media (forced-colors: active)");
    expect(css).toContain("@media (pointer: coarse)");
    expect(css).toContain("@media (hover: hover)");
    expect(css).not.toMatch(/#[\da-f]{3,8}\b|rgba?\(/i);
  });
});
