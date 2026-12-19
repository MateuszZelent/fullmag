import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";

import { ThemeProvider } from "@/design/theme/ThemeProvider";
import {
  findElement,
  installSimulationPreparationTestDom,
} from "@/kernel/layout/simulationPreparationTestDom.test-support";

import { startScreenStore } from "../model/startScreenState";

import { DocsSection, resetDocsFocusTrackingForTests } from "./DocsSection";

afterEach(() => {
  startScreenStore.resetForTests();
  resetDocsFocusTrackingForTests();
  vi.restoreAllMocks();
});

describe("DocsSection", () => {
  it("renders the documentation search landmark, Contents button, Open online link, and loading skeleton without a duplicate Contents chip on index.html", () => {
    startScreenStore.requestDocs("python-api/index.html");
    const html = renderToStaticMarkup(
      createElement(ThemeProvider, null, createElement(DocsSection)),
    );

    expect(html).toContain("<search");
    expect(html).toContain('aria-label="Search the documentation"');
    expect(html).not.toContain("fm-start-docs__crumb");
    expect(html).toContain(">Search<");
    expect(html).toContain(">Contents<");
    expect(html).toContain(
      'href="https://docs.fullmag.mzelent.pl/index.html"',
    );
    expect(html).toContain('data-loading="true"');
    expect(html).toContain("fm-start-docs__skeleton");
    expect(startScreenStore.getSnapshot().docsRequest).toEqual({
      seq: 1,
      page: "python-api/index.html",
    });
  });

  it("never steals focus on ordinary Rail navigation, but focuses search on explicit F1 docsRequest", async () => {
    const dom = installSimulationPreparationTestDom();
    Object.assign(window, {
      location: { origin: "http://localhost:3241", search: "" },
    });
    vi.spyOn(globalThis, "fetch").mockResolvedValue({ ok: true } as Response);

    const railWrapper = dom.document.createElement("div");
    railWrapper.className = "fm-start__rail";
    const railItem = dom.document.createElement("a");
    railWrapper.appendChild(railItem);
    dom.document.body.appendChild(railWrapper);
    railItem.focus();

    const host = dom.document.createElement("div");
    dom.document.body.appendChild(host);
    const root = createRoot(host as unknown as HTMLElement);

    try {
      await act(async () => {
        root.render(createElement(ThemeProvider, null, createElement(DocsSection)));
      });

      const searchInput = findElement(
        host,
        (el) => el.tagName === "INPUT" && el.getAttribute("aria-label") === "Search the documentation",
        "Docs search input",
      );
      expect(dom.document.activeElement).toBe(railItem);

      const externalButton = dom.document.createElement("button");
      dom.document.body.appendChild(externalButton);
      externalButton.focus();

      await act(async () => {
        startScreenStore.requestDocs("index.html");
      });
      expect(dom.document.activeElement).toBe(searchInput);
    } finally {
      await act(async () => {
        root.unmount();
      });
      dom.restore();
    }
  });

  it("aborts the HEAD /docs/index.html probe cleanly on unmount and honors ?page= deep links", async () => {
    const dom = installSimulationPreparationTestDom();
    Object.assign(window, {
      location: {
        origin: "http://localhost:3241",
        search: "?page=getting-started/index.html",
      },
    });

    let capturedSignal: AbortSignal | undefined;
    let resolveProbe!: (response: Response) => void;
    vi.spyOn(globalThis, "fetch").mockImplementation((_input, init) => {
      capturedSignal = init?.signal ?? undefined;
      return new Promise<Response>((resolve) => {
        resolveProbe = resolve;
      });
    });

    const host = dom.document.createElement("div");
    dom.document.body.appendChild(host);
    const root = createRoot(host as unknown as HTMLElement);

    try {
      await act(async () => {
        root.render(createElement(ThemeProvider, null, createElement(DocsSection)));
      });

      const crumb = findElement(
        host,
        (el) => el.className === "fm-start-docs__crumb",
        "Docs breadcrumb chip",
      );
      expect(crumb.getAttribute("aria-label")).toBe(
        "Current documentation page: getting-started",
      );
      expect(capturedSignal?.aborted).toBe(false);

      await act(async () => {
        root.unmount();
      });
      expect(capturedSignal?.aborted).toBe(true);
      resolveProbe({ ok: true } as Response);
    } finally {
      dom.restore();
    }
  });
});
