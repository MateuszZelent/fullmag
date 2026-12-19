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

// Keep the dialog inline in the minimal DOM used by this test.
vi.mock("@/shared/ui/Dialog", () => ({
  Dialog: ({ children, open }: { children: React.ReactNode; open: boolean }) =>
    open ? children : null,
  DialogContent: "section",
  DialogHeader: "header",
  DialogTitle: "h2",
  DialogDescription: "p",
  DialogFooter: "footer",
}));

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

  it("keeps a failed close visible and refuses to retry it against a different epoch", async () => {
    const dom = installSimulationPreparationTestDom();
    const onClose = vi.fn(async () => {
      throw new Error("Session is busy");
    });
    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    const render = (sessionScope: string) =>
      root.render(
        <ActiveSessions onOpen={vi.fn()} onClose={onClose} sessions={[session({ sessionScope })]} />,
      );
    const button = (text: string) =>
      findElement(container, (el) => el.tagName === "BUTTON" && el.textContent.trim() === text, text);
    try {
      await act(async () => render("epoch-1"));
      await act(async () => button("Close").click());
      await act(async () => button("Close simulation").click());
      expect(container.textContent).toContain("Session is busy");
      await act(async () => render("epoch-2"));
      expect(container.textContent).toContain("This session changed or closed");
      await act(async () => button("Close simulation").click());
      expect(onClose).toHaveBeenCalledOnce();
      await act(async () => button("Cancel").click());
      expect(container.textContent).not.toContain("This session changed or closed");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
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

  it("requires confirmation before closing the selected session in its captured scope", async () => {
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
      expect(onClose).not.toHaveBeenCalled();
      const confirm = findElement(
        container,
        (el) => el.tagName === "BUTTON" && el.textContent.trim() === "Close simulation",
        "Confirm close",
      );
      await act(async () => confirm.click());
      expect(onClose).toHaveBeenCalledOnce();
      expect(onClose).toHaveBeenCalledWith("session-1", scope);
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});
