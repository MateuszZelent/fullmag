// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  buildSessionErrorScopeKey,
  sessionErrorStore,
} from "@/kernel/diagnostics/sessionErrorStore";

import { ExplorerErrorsPanel } from "./ExplorerErrorsPanel";

const sessionState = vi.hoisted(() => ({
  sessionId: "session-a" as string | null,
  sessionName: "IPv6 Session" as string | null,
}));

vi.mock("@/kernel/resources/useSessionStatus", () => ({
  useSessionStatusSelector: (
    selector: (resource: {
      data: {
        domain: { discretization: string };
        resources: { mesh_revision: number; scene_revision: number };
        session: { name: string | null; session_id: string | null };
      } | null;
    }) => unknown,
  ) =>
    selector({
      data: sessionState.sessionId
        ? {
            domain: { discretization: "fdm" },
            resources: { mesh_revision: 1, scene_revision: 1 },
            session: {
              name: sessionState.sessionName,
              session_id: sessionState.sessionId,
            },
          }
        : null,
    }),
}));

vi.mock("@/kernel/resources/studyRuntimeResources", () => ({
  useCommandQueueResource: () => ({ data: null }),
  useCurrentRunResource: () => ({ data: null }),
}));

vi.mock("@/kernel/resources/geometryLifecycleResources", () => ({
  useGeometryDiagnosticsResource: () => ({ data: null }),
  useMeshBuildCurrent: () => ({ data: null }),
  useMeshBuildLatestSuccessful: () => ({ data: null }),
}));

vi.mock("@/kernel/resources/useSimulationPreparation", () => ({
  useSimulationPreparation: () => ({ data: null }),
}));

vi.mock("@/modules/footer/public", () => ({
  buildProblemsProjection: () => ({ rows: [] }),
}));

const HISTORICAL_B7_IPV6_KEY =
  "fullmag:session-errors:outbox:v1:http://[::session-a";

const HISTORICAL_B7_PAYLOAD = JSON.stringify({
  version: 1,
  clearGeneration: 0,
  pendingClearGeneration: 1,
  clearRequested: true,
  occurrences: [
    {
      clearGeneration: 1,
      afterClearRequest: true,
      event: {
        category: "api",
        code: "HTTP_503",
        count: 1,
        detail: null,
        eventId: "b7-ui-recovery-1",
        firstSeenMs: 500,
        lastSeenMs: 500,
        message: "Historical IPv6 diagnostic preserved from b7fdc641b",
        path: "/v2/sessions/session-a/status",
        requestId: "req-b7-1",
        severity: "error",
        source: "http",
        title: "API HTTP 503",
      },
    },
  ],
});

function findButtonByText(container: HTMLElement, label: string): HTMLButtonElement {
  const buttons = Array.from(container.querySelectorAll("button"));
  const match = buttons.find((button) => button.textContent?.trim() === label);
  if (!match) {
    throw new Error(`Expected button "${label}", found: ${buttons.map((b) => b.textContent?.trim()).join(", ")}`);
  }
  return match;
}

describe("ExplorerErrorsPanel legacy outbox recovery UI", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    sessionState.sessionId = "session-a";
    sessionState.sessionName = "IPv6 Session";
    window.sessionStorage.clear();
    sessionErrorStore.resetForTests();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
    sessionErrorStore.resetForTests();
    window.sessionStorage.clear();
    vi.restoreAllMocks();
  });

  it("renders the recovery banner for an unverified historical IPv6 outbox and recovers events without auto-clearing", async () => {
    window.sessionStorage.setItem(HISTORICAL_B7_IPV6_KEY, HISTORICAL_B7_PAYLOAD);

    const ipv6Scope = buildSessionErrorScopeKey(
      "http://[::1]:3197",
      "session=session-a&epoch=e2&request_scope_epoch=r2",
    )!;
    sessionErrorStore.setSessionScope("session-a", ipv6Scope);
    sessionErrorStore.applyResource(ipv6Scope, {
      clearGeneration: 0,
      entries: [],
      revision: 0,
      sessionId: "session-a",
    });

    await act(async () => {
      root.render(createElement(ExplorerErrorsPanel));
    });

    const banner = container.querySelector('[data-testid="legacy-outbox-recovery-banner"]');
    expect(banner).not.toBeNull();
    expect(banner?.textContent).toContain("Preserved legacy diagnostics");
    expect(banner?.textContent).toContain("1 saved event");
    expect(banner?.textContent).toContain("pending clear");
    expect(banner?.textContent).toContain(
      "Historical IPv6 diagnostic preserved from b7fdc641b",
    );
    expect(sessionErrorStore.hasPendingClear(ipv6Scope)).toBe(false);

    const recoverButton = findButtonByText(container, "Recover events");
    const applyClearButton = findButtonByText(container, "Apply saved clear");
    const dismissButton = findButtonByText(container, "Dismiss");
    expect(recoverButton).toBeTruthy();
    expect(applyClearButton).toBeTruthy();
    expect(dismissButton).toBeTruthy();

    await act(async () => {
      recoverButton.click();
    });

    expect(
      container.querySelector('[data-testid="legacy-outbox-recovery-banner"]'),
    ).toBeNull();
    expect(window.sessionStorage.getItem(HISTORICAL_B7_IPV6_KEY)).toBeNull();
    expect(sessionErrorStore.hasPendingClear(ipv6Scope)).toBe(false);
    expect(sessionErrorStore.getAppendBatch(ipv6Scope)).toEqual({
      clearGeneration: 0,
      events: [
        expect.objectContaining({
          eventId: "b7-ui-recovery-1",
          message: "Historical IPv6 diagnostic preserved from b7fdc641b",
        }),
      ],
    });
    expect(container.textContent).toContain(
      "Historical IPv6 diagnostic preserved from b7fdc641b",
    );
  });

  it("dismisses an unverified historical legacy outbox without auto-clearing or uploading events", async () => {
    window.sessionStorage.setItem(HISTORICAL_B7_IPV6_KEY, HISTORICAL_B7_PAYLOAD);

    const ipv6Scope = buildSessionErrorScopeKey(
      "http://[::1]:3197",
      "session=session-a&epoch=e2&request_scope_epoch=r2",
    )!;
    sessionErrorStore.setSessionScope("session-a", ipv6Scope);
    sessionErrorStore.applyResource(ipv6Scope, {
      clearGeneration: 0,
      entries: [],
      revision: 0,
      sessionId: "session-a",
    });

    await act(async () => {
      root.render(createElement(ExplorerErrorsPanel));
    });

    expect(
      container.querySelector('[data-testid="legacy-outbox-recovery-banner"]'),
    ).not.toBeNull();

    const dismissButton = findButtonByText(container, "Dismiss");
    await act(async () => {
      dismissButton.click();
    });

    expect(
      container.querySelector('[data-testid="legacy-outbox-recovery-banner"]'),
    ).toBeNull();
    expect(window.sessionStorage.getItem(HISTORICAL_B7_IPV6_KEY)).toBeNull();
    expect(sessionErrorStore.hasPendingClear(ipv6Scope)).toBe(false);
    expect(sessionErrorStore.getAppendBatch(ipv6Scope)).toBeNull();
    expect(sessionErrorStore.getSnapshot().entries).toEqual([]);
  });

  it("applies a saved clear only when the user explicitly clicks Apply saved clear", async () => {
    window.sessionStorage.setItem(HISTORICAL_B7_IPV6_KEY, HISTORICAL_B7_PAYLOAD);

    const ipv6Scope = buildSessionErrorScopeKey(
      "http://[::1]:3197",
      "session=session-a&epoch=e2&request_scope_epoch=r2",
    )!;
    sessionErrorStore.setSessionScope("session-a", ipv6Scope);
    sessionErrorStore.applyResource(ipv6Scope, {
      clearGeneration: 0,
      entries: [],
      revision: 0,
      sessionId: "session-a",
    });

    await act(async () => {
      root.render(createElement(ExplorerErrorsPanel));
    });

    const applyClearButton = findButtonByText(container, "Apply saved clear");
    await act(async () => {
      applyClearButton.click();
    });

    expect(
      container.querySelector('[data-testid="legacy-outbox-recovery-banner"]'),
    ).toBeNull();
    expect(window.sessionStorage.getItem(HISTORICAL_B7_IPV6_KEY)).toBeNull();
    expect(sessionErrorStore.hasPendingClear(ipv6Scope)).toBe(true);
  });
});
