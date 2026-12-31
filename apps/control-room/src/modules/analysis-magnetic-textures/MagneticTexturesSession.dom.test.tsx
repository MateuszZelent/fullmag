// @vitest-environment jsdom
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { analysisContextStore } from "@/kernel/analysis";
import { KernelContext } from "@/kernel/KernelContext";
import { normalizeLiveTextureFrameWire } from "@/kernel/api/ControlRoomApi";
import { analyzeShellState } from "@/kernel/layout/analyzeShellState";
import { analyzeSessionTabs, useActiveAnalyzeSessionTab } from "@/kernel/layout/analyzeSessionTabs";
import { WorkspaceContentScopeProvider } from "@/kernel/layout/WorkspaceContentScope";
import { useSessionResourceIdentity } from "@/kernel/resources/useSessionStatus";
import { sessionRequestScopeKey } from "@/kernel/resources/sessionResourceIdentity";
import type { KernelApi } from "@/kernel/types";
import { EmptyAnalyzeSessionButton } from "@/modules/start/OpenSavedRunForm";

import { LiveTextureFrameSync, MagneticTexturesCenterWorkspace } from "./MagneticTexturesPlugin";
import { magneticTexturesStore } from "./magneticTexturesStore";

const fixture = vi.hoisted(() => ({
  collection: {
    state: "ready",
    resource: { data: { sessions: [{ session_id: "live-1", current: true, session_epoch: 7 }] } },
  },
  status: {
    session: { session_id: "live-1", session_epoch: "live-1@7", request_scope_epoch: "api:7" },
    resources: {},
  },
  live: { data: null as unknown, error: null as Error | null, refreshError: null as Error | null },
  refetch: vi.fn(),
}));

vi.mock("@/kernel/resources/useSessionCollection", async (importOriginal) => ({
  ...await importOriginal<typeof import("@/kernel/resources/useSessionCollection")>(),
  useSessionCollection: () => fixture.collection,
  useActiveSessionId: () => null,
}));

vi.mock("@/kernel/resources/useResource", async (importOriginal) => ({
  ...await importOriginal<typeof import("@/kernel/resources/useResource")>(),
  useResourceSelector: ({ enabled, selector }: {
    enabled: boolean;
    selector: (value: { data: unknown; status: string }) => unknown;
  }) => selector({ data: enabled ? fixture.status : null, status: enabled ? "ready" : "idle" }),
}));

vi.mock("@/kernel/resources/textureResources", async (importOriginal) => ({
  ...await importOriginal<typeof import("@/kernel/resources/textureResources")>(),
  useTextureLiveStatusResource: () => ({ ...fixture.live, refetch: fixture.refetch }),
}));
vi.mock("./components/CoreDomainView", () => ({ CoreDomainView: () => null }));
vi.mock("./components/LatticeDomainView", () => ({ LatticeDomainView: () => null }));
vi.mock("./components/WaveguideDomainView", () => ({ WaveguideDomainView: () => null }));
vi.mock("./components/ModesDomainView", () => ({ ModesDomainView: () => null }));
vi.mock("./components/ReportDomainView", () => ({ ReportDomainView: () => null }));
vi.mock("./components/MagneticTexturesLeftPanel", () => ({ MagneticTexturesLeftPanel: () => null }));
vi.mock("./components/MagneticTexturesRightToolPanels", () => ({ MAGNETIC_TEXTURES_RIGHT_TOOL_PANELS: [] }));

let root: Root | null = null;
let container: HTMLDivElement;
let kernel: KernelApi;
let layout: { setActiveViewportMainModule: ReturnType<typeof vi.fn>; setFocusedSlot: ReturnType<typeof vi.fn> };

function OrdinaryIdentity() {
  const identity = useSessionResourceIdentity();
  return <span data-testid="ordinary-identity">{identity?.sessionId ?? "none"}</span>;
}

// The Home button opens an independent empty Analyze tab. The shell uses the tab's
// mode until the user explicitly returns to the live workspace.
function ShellHarness() {
  const tab = useActiveAnalyzeSessionTab();
  const [opened, setOpened] = useState(false);
  return <>
    {!opened && <div onClickCapture={() => setOpened(true)}><EmptyAnalyzeSessionButton kernel={kernel} /></div>}
    {opened && <WorkspaceContentScopeProvider scope="session" sessionMode={tab?.mode ?? "live-session"}>
      <OrdinaryIdentity />
      <MagneticTexturesCenterWorkspace {...({} as Parameters<typeof MagneticTexturesCenterWorkspace>[0])} />
    </WorkspaceContentScopeProvider>}
  </>;
}

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  fixture.collection = {
    state: "ready",
    resource: { data: { sessions: [{ session_id: "live-1", current: true, session_epoch: 7 }] } },
  };
  fixture.status.session = { session_id: "live-1", session_epoch: "live-1@7", request_scope_epoch: "api:7" };
  analyzeSessionTabs.resetForTests();
  analysisContextStore.reset();
  magneticTexturesStore.resetToDefault();
  fixture.live = { data: null, error: null, refreshError: null };
  fixture.refetch.mockClear();
  layout = { setActiveViewportMainModule: vi.fn(), setFocusedSlot: vi.fn() };
  kernel = {
    api: { getBaseUrl: () => "http://127.0.0.1:3497" },
    analysisContext: analysisContextStore,
    layout,
    resources: { invalidate: vi.fn() },
  } as unknown as KernelApi;
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root?.unmount());
  container.remove();
  root = null;
  analyzeSessionTabs.resetForTests();
  analysisContextStore.reset();
});

function openFromHome() {
  act(() => root?.render(<KernelContext.Provider value={kernel}><ShellHarness /></KernelContext.Provider>));
  const home = container.querySelector<HTMLButtonElement>("[data-start-open-analyze-empty]")!;
  act(() => home.click());
}

function currentSessionButton(): HTMLButtonElement {
  return [...container.querySelectorAll("button")].find(button => button.textContent === "Use current session")!;
}

describe("Magnetic Textures from Home Analyze", () => {
  it("discovers the confirmed session in the empty tab and switches to live resources on selection", () => {
    openFromHome();
    expect(analyzeSessionTabs.getSnapshot().activeTabId).not.toBeNull();
    expect(container.querySelector("[data-testid=ordinary-identity]")?.textContent).toBe("none");
    act(() => analyzeShellState.setLeftDrawerView("analyze-catalog"));
    const button = currentSessionButton();
    expect(button.disabled).toBe(false);
    act(() => button.click());
    expect(analyzeSessionTabs.getSnapshot().activeTabId).toBeNull();
    expect(analyzeSessionTabs.getSnapshot().tabs).toHaveLength(1);
    expect(analysisContextStore.get().activeSource).toMatchObject({
      kind: "active-study", sessionId: "live-1", runId: "current",
    });
    expect(analysisContextStore.get().activeModuleId).toBe("analysis.magnetic-textures");
    expect(analyzeShellState.getSnapshot().leftDrawerView).toBe("analyze-tree");
    expect(container.querySelector("[data-testid=ordinary-identity]")?.textContent).toBe("live-1");
    expect(layout.setActiveViewportMainModule).toHaveBeenCalled();
    expect(layout.setFocusedSlot).toHaveBeenCalledWith("viewport-main");
  });

  it("refetches once for a new subscription and never consumes a cached prior subscription", async () => {
    const scope = sessionRequestScopeKey({
      sessionId: "live-1", sessionEpoch: "live-1@7", requestScopeEpoch: "api:7",
    })!;
    const frame = normalizeLiveTextureFrameWire({
      monitor_id: "mon", frame_id: "mon-f000000", sequence: 0, source_time_s: 1e-9,
      support: { plane: "xy" }, detections: [], events: [],
      track_samples: [{ track_id: "A", segment_id: "seg", frame_id: "mon-f000000",
        detection_id: "d", source_time_s: 1e-9, wrapped_m: [1e-9, 0],
        unwrapped_m: [1e-9, 0], quality_code: "ok" }],
    });
    const liveFrame = vi.fn(async () => frame);
    const api = {
      getBaseUrl: () => "http://127.0.0.1:3497",
      analysis: { textures: {
        createSubscription: vi.fn(async () => ({ subscription_id: "new-sub", monitor_id: "mon" })),
        deleteSubscription: vi.fn(async () => ({ deleted: true })),
        liveFrame,
      } },
    };
    const connection = { callback: undefined as ((event: {status: string}) => void) | undefined };
    const bus = { subscribe: (topic: string, callback: (event: {status: string}) => void) => {
      if (topic === "session:status-changed") connection.callback = callback;
      return () => { if (connection.callback === callback) connection.callback = undefined; };
    }};
    kernel = { ...kernel, api, bus } as unknown as KernelApi;
    magneticTexturesStore.syncSourceOwner({
      kind: "active-study", id: "live:1", sessionId: "live-1", runId: "current", label: "Live", status: "partial",
    });
    await magneticTexturesStore.startLive(kernel.api, "obj", "mon", undefined, scope);
    const status = (subscription_id: string, monitorStatus = "active") => ({
      revision: 1, session_id: "live-1", ownership_epoch: 7,
      monitors: [{ monitor_id: "mon", subscription_id, plane: "xy", latest_frame_id: "mon-f000000",
        latest_sequence: 0, status: monitorStatus, warnings: ["Detector failed"] }],
    });
    fixture.live.data = status("old-sub");
    const render = () => root?.render(<KernelContext.Provider value={kernel}>
      <WorkspaceContentScopeProvider scope="session" sessionMode="live-session">
        <LiveTextureFrameSync />
      </WorkspaceContentScopeProvider>
    </KernelContext.Provider>);
    await act(async () => { render(); });
    expect(fixture.refetch).toHaveBeenCalledTimes(1);
    expect(liveFrame).not.toHaveBeenCalled();
    fixture.live.data = status("new-sub");
    liveFrame.mockRejectedValueOnce(new Error("Disconnected during request"));
    await act(async () => { render(); });
    expect(liveFrame).toHaveBeenCalledTimes(1);
    expect(magneticTexturesStore.getSnapshot().statusMessage).toBe("Disconnected during request");
    await act(async () => { connection.callback?.({status: "connected"}); });
    expect(liveFrame).toHaveBeenCalledTimes(2);
    expect(liveFrame).toHaveBeenCalledWith("mon", "mon-f000000",
      expect.objectContaining({ sessionScopeKey: scope }));
    expect(magneticTexturesStore.getSnapshot().tracks).toHaveLength(1);
    fixture.live.data = status("new-sub", "faulted");
    await act(async () => { render(); });
    expect(magneticTexturesStore.getSnapshot().tracks).toHaveLength(0);
    expect(magneticTexturesStore.getSnapshot().statusMessage).toBe("Detector failed");
    expect(fixture.refetch).toHaveBeenCalledTimes(2);
    await act(async () => { await magneticTexturesStore.stopLive(kernel.api); });
  });

  it("does not enable the action for a status from a different session", () => {
    fixture.status.session = { session_id: "other", session_epoch: "other@7", request_scope_epoch: "api:7" };
    openFromHome();
    expect(currentSessionButton().disabled).toBe(true);
    expect(analysisContextStore.get().activeSource).toBeNull();
  });
});
