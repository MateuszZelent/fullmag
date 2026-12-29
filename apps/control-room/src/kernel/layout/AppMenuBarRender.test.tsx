import { readFileSync } from "node:fs";

import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { ThemeProvider } from "@/design/theme/ThemeProvider";
import { SESSION_STATUS_PATH } from "@/kernel/api/apiPaths";
import { KernelProvider } from "@/kernel/KernelProvider";

const appMenuBarSourceUrl = new URL("./AppMenuBar.tsx", import.meta.url);
const apiConnectionDialogSourceUrl = new URL(
  "./ApiConnectionErrorDialog.tsx",
  import.meta.url,
);
const statusBarModuleSourceUrl = new URL(
  "../../modules/status-bar/StatusBarModule.tsx",
  import.meta.url,
);
const themeSwitcherSourceUrl = new URL(
  "../../shared/ui/ThemeSwitcher.tsx",
  import.meta.url,
);

import { AppMenuBar } from "./AppMenuBar";
import {
  resolveApiConnectionErrorDetails,
  resolveHeaderSessionDisplay,
  resolveHydrationSafeHeaderSessionSource,
  resolveNoSessionSubtitle,
} from "./AppMenuBarHeaderModel";

describe("AppMenuBar", () => {
  it("keeps the Home header stable while session discovery retries", () => {
    expect(resolveNoSessionSubtitle("loading")).toBe("Home");
    expect(resolveNoSessionSubtitle("error")).toBe("Home");
    expect(resolveNoSessionSubtitle("no-session")).toBe("No active session");
  });

  it("keeps the header free of broad session-status subscriptions and Local API chrome", () => {
    const source = readFileSync(appMenuBarSourceUrl, "utf8");

    expect(source).not.toContain("const sessionStatus = useSessionStatus();");
    expect(source).not.toContain("fm-header__session-indicator");
    expect(source).not.toContain("<ThemeSwitcher");
  });

  it("keeps the new-simulation dialog mounted across session-header transitions", () => {
    const source = readFileSync(appMenuBarSourceUrl, "utf8");
    const appMenuBar = source.slice(
      source.indexOf("export function AppMenuBar()"),
      source.indexOf("function NoSessionAppMenuBar"),
    );

    expect(appMenuBar).toContain("useNewProblemRequest()");
    expect(appMenuBar).toContain("<NewProblemDialog");
    expect(source.match(/<NewProblemDialog/g)).toHaveLength(1);
  });

  it("renders streamlined header controls through shared shadcn-style button primitives", () => {
    const html = renderToStaticMarkup(
      <ThemeProvider>
        <KernelProvider>
          <AppMenuBar />
        </KernelProvider>
      </ThemeProvider>,
    );

    expect(html).toContain("fm-button");
    expect(html).toContain("fm-header__nav-item");
    expect(html).toContain('role="menubar"');
    expect(html).toContain('role="menuitem"');
    // Theme selection lives in View -> Color Theme instead of permanently occupying header space.
    expect(html).not.toContain('class="fm-theme-switcher"');
    // Brand renders concisely without duplicating the active tab/session name.
    expect(html).not.toContain("fm-header__subtitle");
    // Home leads the main menu; the brand no longer opens a menu of its own.
    expect(html).toContain('aria-current="page"');
    expect(html).not.toContain("fm-header__app-trigger");
    // At phone widths the label and shortcut are visually hidden.
    expect(html).toContain('aria-label="Command search"');
    expect(html).toContain('aria-keyshortcuts="Control+Shift+P"');
    // The no-session header sits over the start screen, which has no transport.
    expect(html).not.toContain("Runtime controls");
    expect(html).not.toContain("data-run-control");

    const themeSwitcherSource = readFileSync(themeSwitcherSourceUrl, "utf8");
    // Shared ThemeSwitcher remains available for settings surfaces with all three options.
    expect(themeSwitcherSource).toContain('role="radiogroup"');
    expect(themeSwitcherSource).toContain('{ icon: Sun, label: "Light", value: "light" }');
    expect(themeSwitcherSource).toContain('{ icon: Monitor, label: "System", value: "system" }');
    expect(themeSwitcherSource).toContain('{ icon: Moon, label: "Dark", value: "dark" }');
  });

  it("connects the API error dialog (mounted in StatusBarModule) to its accessible description", () => {
    const dialogSource = readFileSync(apiConnectionDialogSourceUrl, "utf8");
    const statusBarSource = readFileSync(statusBarModuleSourceUrl, "utf8");

    expect(dialogSource).toContain(
      'aria-describedby="fm-api-connection-error-description"',
    );
    expect(dialogSource).toContain(
      '<DialogDescription id="fm-api-connection-error-description">',
    );
    expect(statusBarSource).toContain("<ApiConnectionErrorDialog");
  });

  it("mounts the on-demand readiness helper in the header instead of permanently in the ribbon", () => {
    const source = readFileSync(appMenuBarSourceUrl, "utf8");
    const ribbonSource = readFileSync(
      new URL("../../modules/ribbon/RibbonModule.tsx", import.meta.url),
      "utf8",
    );

    expect(source).toContain("<ReadinessHelperHeaderControl");
    expect(source).toContain('"tools.readiness-helper"');
    expect(ribbonSource).not.toContain("<ScratchAuthoringGuide");
  });

  it("subscribes SessionAppMenuBar to kernel.commands so Apply Inspector stays reactive", () => {
    const source = readFileSync(appMenuBarSourceUrl, "utf8");
    const sessionMenuBar = source.slice(source.indexOf("function SessionAppMenuBar()"));
    expect(sessionMenuBar).toContain("kernel.commands.subscribe");
    expect(sessionMenuBar).toContain("kernel.commands.getVersion()");
  });

  it("derives the header title and runtime badge from session status", () => {
    expect(
      resolveHeaderSessionDisplay({
        data: {
          session: {
            name: "Spin-torque run",
          },
          solver: { state: "running" },
        },
        status: "ready",
      }),
    ).toEqual({
      connectionLabel: "Local API",
      indicatorLabel: "Session connected",
      indicatorStatus: "connected",
      sessionBadge: "Running",
      subtitle: "Spin-torque run",
    });
  });

  it("lets detailed solver runtime state override a thin running session badge", () => {
    expect(
      resolveHeaderSessionDisplay(
        {
          data: {
            session: {
              name: "Spin-torque run",
            },
            solver: { state: "running" },
          },
          status: "ready",
        },
        "waiting_for_compute",
      ),
    ).toMatchObject({
      connectionLabel: "Local API",
      sessionBadge: "Waiting for compute",
      subtitle: "Spin-torque run",
    });
  });

  it("keeps the API connection label stable while cached status is refreshing", () => {
    expect(
      resolveHeaderSessionDisplay({
        data: {
          session: {
            name: "Spin-torque run",
          },
          solver: { state: "running" },
        },
        status: "stale",
      }),
    ).toMatchObject({
      connectionLabel: "Local API",
      indicatorLabel: "Session connected",
      indicatorStatus: "connected",
      sessionBadge: "Running",
      subtitle: "Spin-torque run",
    });
  });

  it("keeps the API pending label before any session status has loaded", () => {
    expect(
      resolveHeaderSessionDisplay({
        data: null,
        status: "loading",
      }),
    ).toMatchObject({
      connectionLabel: "API pending",
      indicatorLabel: "Session connecting",
      indicatorStatus: "connecting",
      sessionBadge: "loading",
      subtitle: "Loading session",
    });
  });

  it("keeps the first client header render aligned with SSR session fallback", () => {
    const readyStatus = {
      data: {
        session: {
          name: "arch_waveguide_relax_50nm",
        },
        solver: { state: "relaxed" },
      },
      status: "ready" as const,
    };

    expect(
      resolveHeaderSessionDisplay(
        resolveHydrationSafeHeaderSessionSource(readyStatus, false),
      ),
    ).toMatchObject({
      sessionBadge: "loading",
      subtitle: "Loading session",
    });

    expect(
      resolveHeaderSessionDisplay(
        resolveHydrationSafeHeaderSessionSource(readyStatus, true),
      ),
    ).toMatchObject({
      sessionBadge: "Relaxed",
      subtitle: "arch_waveguide_relax_50nm",
    });
  });

  it("builds exact API error details for the status modal", () => {
    const error = Object.assign(
      new Error("API contract version mismatch: expected 1.0.0, got missing"),
      { status: 0 },
    );

    expect(
      resolveApiConnectionErrorDetails({
        apiBase: "http://localhost:8081",
        error,
        latestRequest: {
          byteLength: null,
          channel: "http",
          contentType: null,
          detail: null,
          direction: "rx",
          durationMs: 12,
          id: "fm-test-entry",
          messageType: null,
          method: "GET",
          outcome: "error",
          path: SESSION_STATUS_PATH,
          requestId: "fm-test",
          status: 200,
          timestampMs: 1,
        },
      }),
    ).toMatchObject({
      apiBase: "http://localhost:8081",
      errorMessage:
        "API contract version mismatch: expected 1.0.0, got missing",
      errorName: "Error",
      expectedContractVersion: "1.0.0",
      httpStatus: 0,
      requestUrl: `http://localhost:8081${SESSION_STATUS_PATH}`,
      resourceKey: "session:status",
    });
  });
});
