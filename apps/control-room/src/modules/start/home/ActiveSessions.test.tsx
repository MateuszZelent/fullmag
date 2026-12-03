import { act } from "react";
import { createRoot } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import {
  findElement,
  installSimulationPreparationTestDom,
} from "../../../kernel/layout/simulationPreparationTestDom.test-support";
import { ActiveSessions, type ActiveSession } from "./ActiveSessions";
import { sessionPillStatus } from "./ActiveSessions.model";

const session = (over: Partial<ActiveSession> = {}): ActiveSession => ({
  sessionId: "session-1",
  name: "fullmag-python-live",
  status: "awaiting_command",
  current: true,
  ...over,
});

describe("ActiveSessions", () => {
  it("renders nothing without sessions", () => {
    expect(renderToStaticMarkup(<ActiveSessions onOpen={vi.fn()} sessions={[]} />)).toBe("");
  });

  it("offers to open the current session and shows its status word", () => {
    const html = renderToStaticMarkup(<ActiveSessions onOpen={vi.fn()} sessions={[session()]} />);
    expect(html).toContain("Active simulations");
    expect(html).toContain("fullmag-python-live");
    expect(html).toContain("awaiting_command");
    expect(html).toContain("Open simulation");
    expect(html).toContain('data-session-current="true"');
  });

  it("offers to open, open in new tab, and close non-current live sessions", () => {
    const html = renderToStaticMarkup(
      <ActiveSessions
        onClose={vi.fn()}
        onOpen={vi.fn()}
        sessions={[session({ current: false, name: "" })]}
      />,
    );
    expect(html).toContain("Untitled simulation");
    expect(html).toContain("Open simulation");
    expect(html).toContain("Open in new tab");
    expect(html).toContain("Close");
    expect(html).toContain('data-session-current="false"');
  });

  it("colours lifecycle words by meaning", () => {
    expect(sessionPillStatus("running")).toBe("running");
    expect(sessionPillStatus("failed")).toBe("failed");
    expect(sessionPillStatus("awaiting_command")).toBe("ready");
    expect(sessionPillStatus("waiting_for_compute")).toBe("ready");
    expect(sessionPillStatus("activating")).toBe("draft");
    expect(sessionPillStatus("materializing_script")).toBe("draft");
    expect(sessionPillStatus("closed")).toBe("readonly");
    expect(sessionPillStatus("something_new")).toBe("draft");
  });

  it("forwards sessionId and sessionScope when closing an active session", async () => {
    const dom = installSimulationPreparationTestDom();
    const onClose = vi.fn();
    const scope = "session=session-1&epoch=session-1%404&request_scope_epoch=api%3A4";
    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    try {
      await act(async () => {
        root.render(
          <ActiveSessions
            onClose={onClose}
            onOpen={vi.fn()}
            sessions={[session({ sessionScope: scope })]}
          />,
        );
      });
      const closeButton = findElement(
        container,
        (el) => el.tagName === "BUTTON" && el.textContent.trim() === "Close",
        "Close session button",
      );
      await act(async () => {
        closeButton.click();
      });
      expect(onClose).toHaveBeenCalledWith("session-1", scope);
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});
