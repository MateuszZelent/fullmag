import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";

import { WorkspaceBootstrapGate } from "./WorkspaceBootstrapGate";
import { WorkspaceStartupScript } from "./WorkspaceStartupScript";

const inserted = vi.hoisted(() => ({ render: null as (() => React.ReactNode) | null }));

vi.mock("next/navigation", () => ({
  useServerInsertedHTML: (render: () => React.ReactNode) => {
    inserted.render = render;
  },
}));
vi.mock("@/kernel/layout/SessionAssembly", () => ({
  SessionAssembly: () => <dialog className="fm-assembly">Startup animation</dialog>,
}));
vi.mock("@/kernel/layout/instanceTabs", () => ({
  INSTANCE_TAB_FRAME_NAME: "fullmag-instance-tab",
  isEmbeddedInstanceTab: () => false,
  useEmbeddedInstanceTab: () => false,
}));
vi.mock("@/kernel/runtime/useDesktopWindow", () => ({
  revealDesktopWindow: vi.fn(),
}));

afterEach(() => {
  inserted.render = null;
  vi.unstubAllGlobals();
});

describe("workspace startup before hydration", () => {
  it("provides a desktop status even after the native splash closes or the page reloads", () => {
    const browserMarkup = renderToStaticMarkup(<WorkspaceBootstrapGate />);
    vi.stubGlobal("window", { __FULLMAG_DESKTOP_SPLASH__: true });
    const desktopMarkup = renderToStaticMarkup(<WorkspaceBootstrapGate />);

    // Both use the server snapshot. The early desktop marker selects the status
    // and hides the inline animation before hydration.
    expect(desktopMarkup).toBe(browserMarkup);
    expect(desktopMarkup).toContain('class="fm-desktop-startup-status" role="status"');
    expect(desktopMarkup).toContain("Loading Control Room…");
    expect(desktopMarkup).toContain('class="fm-assembly"');

    renderToStaticMarkup(<WorkspaceStartupScript />);
    const criticalMarkup = renderToStaticMarkup(<>{inserted.render?.()}</>);
    expect(criticalMarkup).toContain(".fm-desktop-startup-status{display:none}");
    expect(criticalMarkup).toContain("html[data-fullmag-desktop-splash] .fm-desktop-startup-status{");
    expect(criticalMarkup).toContain("html[data-fullmag-desktop-splash] dialog.fm-assembly{display:none}");
    expect(criticalMarkup).toContain("document.documentElement.dataset.fullmagDesktopSplash");
  });
});
