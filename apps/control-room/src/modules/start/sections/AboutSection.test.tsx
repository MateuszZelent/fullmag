// @vitest-environment jsdom
// @vitest-environment-options {"url":"http://localhost/home/about"}
import { act } from "react";
import { createRoot } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";

import { AboutInspector } from "../inspector/AboutInspector";
import { FULLMAG_BIBTEX, FULLMAG_CITATION } from "../model/aboutFullmag";
import { startScreenStore } from "../model/startScreenState";

import { AboutSection } from "./AboutSection";

afterEach(() => {
  startScreenStore.resetForTests();
});

describe("FullMag attribution and structure in About", () => {
  it("links the original software, /home/docs, and its terms from both About views", () => {
    const section = renderToStaticMarkup(
      <AboutSection compute={null} index={{ kind: "unavailable" }} />,
    );
    const inspector = renderToStaticMarkup(<AboutInspector compute={null} />);
    const doi = "10.5281/zenodo.24697660";
    for (const html of [section, inspector]) {
      expect(html).toContain(`href="https://doi.org/${doi}"`);
      expect(html).toContain('href="https://github.com/MateuszZelent/fullmag/blob/master/NOTICE"');
      expect(html).toContain('href="/home/docs"');
    }
    expect(section).toContain('href="https://github.com/MateuszZelent/fullmag/blob/master/LICENSE"');
    expect(section).toContain("Gołębiewski");
    expect(section).toContain("section 7(b) and (c)");
    expect(FULLMAG_CITATION).toContain(`https://doi.org/${doi}`);
    expect(FULLMAG_BIBTEX).toContain(`{${doi}}`);
  });

  it("renders accessible line tabs with aria-selected and a keyboard-focusable BibTeX code region", () => {
    const section = renderToStaticMarkup(
      <AboutSection compute={null} index={{ kind: "unavailable" }} />,
    );

    expect(section).toContain('role="tablist"');
    expect(section).toContain("Project links");
    expect(section).toContain("Download BibTeX");
    expect(section).toContain("License &amp; attribution");
    expect(section).not.toContain("Active Research");
    expect(section).toContain('aria-label="About section categories"');
    expect(section).toContain('role="tab"');
    expect(section).toContain('aria-selected="true"');
    expect(section).toContain('aria-label="BibTeX citation"');
    expect(section).toContain('role="region"');
    expect(section).toContain('tabindex="0"');
    expect(section).toContain("<code>@software{fullmag_2026");
  });

  it("intercepts unmodified left-click on Explore Documentation to open bundled docs", async () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);

    try {
      await act(async () => {
        root.render(<AboutSection compute={null} index={{ kind: "unavailable" }} />);
      });

      const docsLink = host.querySelector<HTMLAnchorElement>('a[href="/home/docs"]')!;
      expect(docsLink).not.toBeNull();
      const click = new MouseEvent("click", { bubbles: true, button: 0, cancelable: true });
      await act(async () => {
        docsLink.dispatchEvent(click);
      });
      expect(click.defaultPrevented).toBe(true);
      expect(startScreenStore.getSnapshot().docsRequest).toEqual({
        seq: 1,
        page: "index.html",
      });
    } finally {
      await act(async () => {
        root.unmount();
      });
      host.remove();
      vi.unstubAllGlobals();
    }
  });
});
