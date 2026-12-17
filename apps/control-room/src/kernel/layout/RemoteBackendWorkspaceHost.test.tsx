import { act, useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type {
  PlatformCapabilitiesResource,
  SessionErrorHistoryResource,
} from "../api/apiTypes";
import {
  getBridgedDesktopOrigin,
  resetBridgedDesktopOriginForTests,
} from "../api/apiRuntimeTarget";
import {
  buildActiveStudySourceId,
  useAnalysisContextSelector,
  useDerivedDatasetRegistry,
  type DerivedDatasetRegistry,
} from "../analysis";
import { toBase64UrlNoPad } from "../realtime/RealtimeClient";
import { useKernel } from "../KernelContext";
import {
  KernelProvider,
  useSetLocalActivitySuspended,
} from "../KernelProvider";
import { sessionErrorStore } from "../diagnostics/sessionErrorStore";
import { microLabModule } from "../remote/microLabModule";
import {
  remoteBackends,
  useRemoteBackends,
  type RemoteBackendConnection,
} from "../remote/remoteBackends";
import type { KernelApi } from "../types";
import {
  findElement,
  findElements,
  installSimulationPreparationTestDom,
  TestEvent,
} from "./simulationPreparationTestDom.test-support";
import {
  RemoteBackendWorkspaceHost,
  resolveRemoteLobbyExecutionOptions,
} from "./RemoteBackendWorkspaceHost";

const shellProbeState = vi.hoisted(() => ({
  capturedKernel: null as KernelApi | null,
}));

vi.mock("./WorkspaceShellClient", () => ({
  ActiveWorkspaceShell: function MockActiveWorkspaceShell() {
    const kernel = useKernel();
    useEffect(() => {
      shellProbeState.capturedKernel = kernel;
    }, [kernel]);
    return <div data-testid="mock-active-workspace-shell">active</div>;
  },
}));

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: {
      "content-type": "application/json",
      "x-api-contract-version": "1.0.0",
    },
  });
}

function makeEngine(
  backend: "fdm" | "fem",
  device: "cpu" | "gpu",
  precision: "double" | "single",
  status: "available" | "unavailable",
  status_reason?: string,
): PlatformCapabilitiesResource["engines"][number] {
  return {
    backend,
    device,
    mode: "strict",
    precision,
    public: true,
    runtime_family: device === "gpu" ? "cuda" : "cpu-reference",
    runtime_version: "1.0",
    stability: "stable",
    status,
    ...(status_reason ? { status_reason } : {}),
    worker: `${backend}-${device}`,
  };
}

function makeCapabilities(
  engines: PlatformCapabilitiesResource["engines"],
): PlatformCapabilitiesResource {
  return {
    engines,
    profile_version: "2.0.0",
  };
}

function makeLiveStatus(sessionId: string, epoch: string) {
  return {
    capabilities: {
      explicit_topology: false,
    },
    domain: {
      cell_count: 100,
      discretization: "fdm",
      generation_id: `gen-${epoch}`,
    },
    lifecycle: {
      session_resource: "active",
      solver: "ready",
    },
    resources: {
      domain_generation_id: 1,
      mesh_revision: 1,
      simulation_preparation_revision: 1,
    },
    run: null,
    session: {
      session_id: sessionId,
      session_epoch: epoch,
      request_scope_epoch: `req-${epoch}`,
    },
    solver: { state: "idle" },
  };
}

async function settleAsyncEffects(rounds = 3): Promise<void> {
  for (let i = 0; i < rounds; i += 1) {
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 15));
    });
  }
}

describe("RemoteBackendWorkspaceHost & remote session isolation", () => {
  beforeEach(() => {
    microLabModule.setEnabled(true);
  });

  afterEach(() => {
    resetBridgedDesktopOriginForTests();
    shellProbeState.capturedKernel = null;
    sessionErrorStore.resetForTests();
    remoteBackends.resetForTests();
    microLabModule.setEnabled(false);
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it("keeps SessionRuntimeConnectors suspended in lobby mode (no WS, no global shortcuts, no /current status)", async () => {
    const dom = installSimulationPreparationTestDom();
    const addedEvents: string[] = [];
    const origAdd = globalThis.window.addEventListener;
    globalThis.window.addEventListener = ((type: string, listener: EventListenerOrEventListenerObject) => {
      addedEvents.push(type);
      origAdd.call(globalThis.window, type, listener);
    }) as typeof window.addEventListener;
    Object.defineProperty(globalThis.window, "location", {
      configurable: true,
      value: { origin: "http://127.0.0.1:3000", pathname: "/workspace", search: "" },
    });

    const wsConstructor = vi.fn();
    vi.stubGlobal("WebSocket", wsConstructor);

    const requestedUrls: string[] = [];
    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const url = typeof input === "string" ? input : input instanceof Request ? input.url : String(input);
      requestedUrls.push(url);
      if (url.endsWith("/v2/sessions")) {
        return jsonResponse({
          schema_version: "2.0",
          sessions: [
            {
              current: true,
              name: "Preexisting Remote Sim",
              session_id: "remote-existing-1",
              status: "awaiting_command",
            },
          ],
        });
      }
      if (url.endsWith("/v2/platform/capabilities")) {
        return jsonResponse(
          makeCapabilities([makeEngine("fdm", "cpu", "double", "available")]),
        );
      }
      return jsonResponse({}, 404);
    });
    vi.stubGlobal("fetch", fetchMock);

    const connection: RemoteBackendConnection = {
      id: "remote-lobby-1",
      kind: "microlab",
      label: "HPC Lobby",
      baseUrl: "https://hpc.example.org/backend_1",
      useCredentials: true,
      activeSessionId: null,
    };

    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    try {
      await act(async () => {
        root.render(<RemoteBackendWorkspaceHost connection={connection} />);
      });
      await settleAsyncEffects();

      expect(wsConstructor).not.toHaveBeenCalled();
      expect(addedEvents.filter((name) => name === "keydown")).toHaveLength(0);
      expect(
        findElements(container, (el) => el.hasAttribute("data-remote-banner")),
      ).toHaveLength(0);
      expect(
        requestedUrls.some((url) => url.includes("/v2/sessions/current")),
      ).toBe(false);
      expect(requestedUrls).toEqual(
        expect.arrayContaining([
          expect.stringMatching(/\/v2\/sessions(\?|$)/),
          expect.stringMatching(/\/v2\/platform\/capabilities(\?|$)/),
        ]),
      );
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("syncs kernel.api.setActiveSessionId changes inside a remote workspace back into remoteBackends", async () => {
    const dom = installSimulationPreparationTestDom();
    Object.defineProperty(globalThis.window, "location", {
      configurable: true,
      value: { origin: "http://127.0.0.1:3000", pathname: "/workspace", search: "" },
    });
    vi.stubGlobal("WebSocket", undefined);

    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const url = typeof input === "string" ? input : input instanceof Request ? input.url : String(input);
      if (url.endsWith("/v2/sessions")) {
        return jsonResponse({
          schema_version: "2.0",
          sessions: [
            { current: true, name: "Old", session_id: "sess-old", status: "awaiting_command" },
            { current: false, name: "New", session_id: "sess-new", status: "awaiting_command" },
          ],
        });
      }
      if (url.includes("/v2/sessions/sess-old/status")) {
        return jsonResponse(makeLiveStatus("sess-old", "ep-old"));
      }
      if (url.includes("/v2/sessions/sess-new/status")) {
        return jsonResponse(makeLiveStatus("sess-new", "ep-new"));
      }
      if (url.includes("/simulation/preparation")) {
        return jsonResponse({
          log_tail: [],
          revision: 1,
          stages: [],
          status: "ready",
        });
      }
      if (url.includes("/diagnostics/session-errors")) {
        const sessionId = url.includes("sess-new") ? "sess-new" : "sess-old";
        return jsonResponse({
          clearGeneration: 0,
          entries: [],
          revision: 0,
          sessionId,
        } satisfies SessionErrorHistoryResource);
      }
      return jsonResponse({}, 404);
    });
    vi.stubGlobal("fetch", fetchMock);

    const conn = remoteBackends.connect({
      kind: "microlab",
      baseUrl: "https://hpc.example.org/backend_sync",
      useCredentials: true,
      activeSessionId: "sess-old",
    });

    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    try {
      await act(async () => {
        root.render(<RemoteBackendWorkspaceHost connection={conn} />);
      });
      await settleAsyncEffects();

      expect(shellProbeState.capturedKernel).not.toBeNull();
      expect(
        findElements(container, (el) => el.hasAttribute("data-remote-banner")),
      ).toHaveLength(0);
      // A flex utility overrides the shell grid and collapses the viewport to zero height.
      const shell = findElement(
        container,
        (el) => el.getAttribute("class")?.includes("fm-workspace-shell") === true,
        "Remote workspace grid",
      );
      expect(shell.getAttribute("class")?.split(/\s+/)).not.toContain("flex");
      expect(
        remoteBackends.getSnapshot().connections.find((c) => c.id === conn.id)?.activeSessionId,
      ).toBe("sess-old");

      // Simulate NewProblemDialog creating/replacing a session inside the remote workspace.
      await act(async () => {
        shellProbeState.capturedKernel!.api.setActiveSessionId("sess-new");
      });
      await settleAsyncEffects(1);

      expect(
        remoteBackends.getSnapshot().connections.find((c) => c.id === conn.id)?.activeSessionId,
      ).toBe("sess-new");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("sends ZERO DELETE/clear calls to the local API client when clearing error history on a remote backend while a local session is open", async () => {
    const dom = installSimulationPreparationTestDom();
    Object.defineProperty(globalThis.window, "location", {
      configurable: true,
      value: { origin: "http://127.0.0.1:3000", pathname: "/workspace", search: "" },
    });
    vi.stubGlobal("WebSocket", undefined);

    const localDeletes: string[] = [];
    const remoteDeletes: string[] = [];

    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = typeof input === "string" ? input : input instanceof Request ? input.url : String(input);
      const method = (
        init?.method ??
        (input instanceof Request ? input.method : "GET")
      ).toUpperCase();
      const isRemote = url.startsWith("https://hpc.example.org/backend_errors");
      const sessionId = isRemote ? "remote-sess" : "local-sess";

      if (url.endsWith("/v2/sessions")) {
        return jsonResponse({
          schema_version: "2.0",
          sessions: [
            { current: true, name: sessionId, session_id: sessionId, status: "awaiting_command" },
          ],
        });
      }
      if (url.endsWith(`/v2/sessions/${sessionId}/status`)) {
        return jsonResponse(makeLiveStatus(sessionId, `ep-${sessionId}`));
      }
      if (url.includes("/simulation/preparation")) {
        return jsonResponse({
          log_tail: [],
          revision: 1,
          stages: [],
          status: "ready",
        });
      }
      if (url.includes("/diagnostics/session-errors")) {
        if (method === "DELETE") {
          if (isRemote) remoteDeletes.push(url);
          else localDeletes.push(url);
          return jsonResponse({
            clearGeneration: 1,
            entries: [],
            revision: 2,
            sessionId,
          } satisfies SessionErrorHistoryResource);
        }
        return jsonResponse({
          clearGeneration: 0,
          entries: [
            {
              category: "backend",
              code: "ERR",
              count: 1,
              detail: null,
              fingerprint: `backend|src|err|${sessionId}||boom`,
              firstSeenMs: 100,
              id: `err-${sessionId}`,
              lastSeenMs: 100,
              message: "Boom",
              path: null,
              requestId: null,
              sessionId,
              severity: "error",
              source: "src",
              title: sessionId,
            },
          ],
          revision: 1,
          sessionId,
        } satisfies SessionErrorHistoryResource);
      }
      return jsonResponse({}, 404);
    });
    vi.stubGlobal("fetch", fetchMock);

    let setRemoteActiveExternal: ((active: boolean) => void) | null = null;

    function LocalWorkspaceWithRemoteSwitch() {
      const [remoteActive, setRemoteActive] = useState(false);
      const setLocalSuspended = useSetLocalActivitySuspended();
      useEffect(() => {
        setRemoteActiveExternal = setRemoteActive;
      }, []);
      useEffect(() => {
        setLocalSuspended?.(remoteActive);
      }, [remoteActive, setLocalSuspended]);

      if (!remoteActive) {
        return <div data-testid="local-active" />;
      }
      return (
        <KernelProvider
          connection={{
            baseUrl: "https://hpc.example.org/backend_errors",
            expectedApiInstance: null,
            sessionId: "remote-sess",
          }}
          sessionRuntimeEnabled={true}
        >
          <div data-testid="remote-active" />
        </KernelProvider>
      );
    }

    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    try {
      // 1. Open local session first and wait for local SessionErrorConnector to hydrate.
      await act(async () => {
        root.render(
          <KernelProvider
            connection={{
              baseUrl: "http://localhost:8081",
              expectedApiInstance: null,
              sessionId: "local-sess",
            }}
          >
            <LocalWorkspaceWithRemoteSwitch />
          </KernelProvider>,
        );
      });
      await settleAsyncEffects();
      expect(sessionErrorStore.getSnapshot().sessionId).toBe("local-sess");

      // 2. Activate remote tab (suspends local KernelProvider, mounts remote SessionErrorConnector).
      await act(async () => {
        setRemoteActiveExternal?.(true);
      });
      await settleAsyncEffects();
      expect(sessionErrorStore.getSnapshot().sessionId).toBe("remote-sess");

      // 3. Clear error history on the remote backend and wait past the 200ms sync debounce.
      await act(async () => {
        sessionErrorStore.clear();
      });
      await act(async () => {
        await new Promise((resolve) => setTimeout(resolve, 260));
      });
      await settleAsyncEffects();

      expect(remoteDeletes).toHaveLength(1);
      expect(remoteDeletes[0]).toContain(
        "https://hpc.example.org/backend_errors/v2/sessions/remote-sess/diagnostics/session-errors",
      );
      expect(localDeletes).toHaveLength(0);
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("derives remote lobby devices and precisions from PlatformCapabilitiesResource.engines", () => {
    // (a) Full GPU + CPU FDM server: GPU is default; switching to CPU forces Double and blocks Single.
    const cudaCapabilities = makeCapabilities([
      makeEngine("fdm", "cpu", "double", "available"),
      makeEngine("fdm", "gpu", "double", "available"),
      makeEngine("fdm", "gpu", "single", "available"),
      makeEngine("fem", "cpu", "double", "available"),
      makeEngine("fem", "gpu", "double", "unavailable", "FEM CUDA engine unavailable"),
    ]);

    const fdmDefault = resolveRemoteLobbyExecutionOptions({
      backend: "fdm",
      requestedDevice: null,
      requestedPrecision: "single",
      capabilities: cudaCapabilities,
    });
    expect(fdmDefault.defaultDevice).toBe("gpu");
    expect(fdmDefault.effectiveDevice).toBe("gpu");
    expect(fdmDefault.availablePrecisions).toEqual({ double: true, single: true });
    expect(fdmDefault.effectivePrecision).toBe("single");

    const fdmCpu = resolveRemoteLobbyExecutionOptions({
      backend: "fdm",
      requestedDevice: "cpu",
      requestedPrecision: "single",
      capabilities: cudaCapabilities,
    });
    expect(fdmCpu.effectiveDevice).toBe("cpu");
    expect(fdmCpu.availablePrecisions).toEqual({ double: true, single: false });
    expect(fdmCpu.effectivePrecision).toBe("double");
    expect(fdmCpu.precisionUnavailableReason).toMatch(/double/i);

    // FEM has no available GPU engine -> defaults to CPU, disables GPU and Single.
    const femDefault = resolveRemoteLobbyExecutionOptions({
      backend: "fem",
      requestedDevice: null,
      requestedPrecision: "single",
      capabilities: cudaCapabilities,
    });
    expect(femDefault.defaultDevice).toBe("cpu");
    expect(femDefault.effectiveDevice).toBe("cpu");
    expect(femDefault.availableDevices).toEqual({ cpu: true, gpu: false });
    expect(femDefault.availablePrecisions).toEqual({ double: true, single: false });
    expect(femDefault.effectivePrecision).toBe("double");
    expect(femDefault.gpuUnavailableReason).toBe("FEM CUDA engine unavailable");

    // (b) CPU-only remote backend: no available GPU engine -> defaults to CPU and disables GPU.
    const cpuOnlyCapabilities = makeCapabilities([
      makeEngine("fdm", "cpu", "double", "available"),
      makeEngine("fdm", "gpu", "double", "unavailable", "No CUDA GPU detected"),
      makeEngine("fdm", "gpu", "single", "unavailable", "No CUDA GPU detected"),
    ]);
    const cpuOnlyFdm = resolveRemoteLobbyExecutionOptions({
      backend: "fdm",
      requestedDevice: null,
      requestedPrecision: "single",
      capabilities: cpuOnlyCapabilities,
    });
    expect(cpuOnlyFdm.defaultDevice).toBe("cpu");
    expect(cpuOnlyFdm.effectiveDevice).toBe("cpu");
    expect(cpuOnlyFdm.availableDevices).toEqual({ cpu: true, gpu: false });
    expect(cpuOnlyFdm.availablePrecisions).toEqual({ double: true, single: false });
    expect(cpuOnlyFdm.effectivePrecision).toBe("double");
    expect(cpuOnlyFdm.gpuUnavailableReason).toBe("No CUDA GPU detected");
  });

  it("renders the remote lobby form with CPU default when no remote GPU engine is available and blocks fdm+cpu+single", async () => {
    const dom = installSimulationPreparationTestDom();
    Object.defineProperty(globalThis.window, "location", {
      configurable: true,
      value: { origin: "http://127.0.0.1:3000", pathname: "/workspace", search: "" },
    });
    vi.stubGlobal("WebSocket", undefined);

    const createdPayloads: unknown[] = [];
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = typeof input === "string" ? input : input instanceof Request ? input.url : String(input);
      const method = (
        init?.method ??
        (input instanceof Request ? input.method : "GET")
      ).toUpperCase();
      if (url.endsWith("/v2/sessions") && method === "GET") {
        return jsonResponse({ schema_version: "2.0", sessions: [] });
      }
      if (url.endsWith("/v2/sessions") && method === "POST") {
        const bodyText =
          init?.body !== undefined && init.body !== null
            ? await new Response(init.body).text()
            : input instanceof Request
              ? await input.clone().text()
              : "{}";
        createdPayloads.push(JSON.parse(bodyText));
        return jsonResponse({ session_id: "created-cpu-1" });
      }
      if (url.endsWith("/v2/platform/capabilities")) {
        return jsonResponse(
          makeCapabilities([
            makeEngine("fdm", "cpu", "double", "available"),
            makeEngine("fdm", "gpu", "double", "unavailable", "No CUDA GPU on remote host"),
          ]),
        );
      }
      return jsonResponse({});
    });
    vi.stubGlobal("fetch", fetchMock);

    const connection: RemoteBackendConnection = {
      id: "remote-cpu-only",
      kind: "direct",
      label: "CPU Node",
      baseUrl: "https://cpu-node.example.org/backend",
      useCredentials: false,
      activeSessionId: null,
    };

    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    try {
      await act(async () => {
        root.render(<RemoteBackendWorkspaceHost connection={connection} />);
      });
      await settleAsyncEffects();

      const gpuButton = findElement(
        container,
        (el) => el.tagName === "BUTTON" && el.textContent.trim() === "GPU",
        "GPU option button",
      );
      const cpuButton = findElement(
        container,
        (el) => el.tagName === "BUTTON" && el.textContent.trim() === "CPU",
        "CPU option button",
      );
      const singleButton = findElement(
        container,
        (el) => el.tagName === "BUTTON" && el.textContent.trim() === "Single (f32)",
        "Single precision button",
      );
      const doubleButton = findElement(
        container,
        (el) => el.tagName === "BUTTON" && el.textContent.trim() === "Double (f64)",
        "Double precision button",
      );

      expect(gpuButton.disabled).toBe(true);
      expect(cpuButton.disabled).toBe(false);
      expect(cpuButton.getAttribute("aria-checked")).toBe("true");
      expect(singleButton.disabled).toBe(true);
      expect(doubleButton.getAttribute("aria-checked")).toBe("true");
      expect(container.textContent).toContain("No CUDA GPU on remote host");

      // Submit creation and verify payload uses device: "cpu" and precision: "double".
      const submitButton = findElements(
        container,
        (el) => el.tagName === "BUTTON" && el.getAttribute("type") === "submit",
      )[0]!;
      expect(submitButton.disabled).toBe(false);
      const form = findElement(
        container,
        (el) => el.tagName === "FORM",
        "Remote lobby creation form",
      );
      await act(async () => {
        form.dispatchEvent(new TestEvent("submit", { bubbles: true }));
      });
      await settleAsyncEffects();

      expect(createdPayloads).toHaveLength(1);
      expect(createdPayloads[0]).toMatchObject({
        backend: "fdm",
        device: "cpu",
        precision: "double",
      });
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("forces precision back to double and blocks single when switching an FDM remote lobby from GPU to CPU", async () => {
    const dom = installSimulationPreparationTestDom();
    Object.defineProperty(globalThis.window, "location", {
      configurable: true,
      value: { origin: "http://127.0.0.1:3000", pathname: "/workspace", search: "" },
    });
    vi.stubGlobal("WebSocket", undefined);

    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const url = typeof input === "string" ? input : input instanceof Request ? input.url : String(input);
      if (url.endsWith("/v2/sessions")) {
        return jsonResponse({ schema_version: "2.0", sessions: [] });
      }
      if (url.endsWith("/v2/platform/capabilities")) {
        return jsonResponse(
          makeCapabilities([
            makeEngine("fdm", "gpu", "double", "available"),
            makeEngine("fdm", "gpu", "single", "available"),
            makeEngine("fdm", "cpu", "double", "available"),
          ]),
        );
      }
      return jsonResponse({});
    });
    vi.stubGlobal("fetch", fetchMock);

    const connection: RemoteBackendConnection = {
      id: "remote-gpu-node",
      kind: "direct",
      label: "GPU Node",
      baseUrl: "https://gpu-node.example.org/backend",
      useCredentials: false,
      activeSessionId: null,
    };

    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    try {
      await act(async () => {
        root.render(<RemoteBackendWorkspaceHost connection={connection} />);
      });
      await settleAsyncEffects();

      const gpuButton = findElement(
        container,
        (el) => el.tagName === "BUTTON" && el.textContent.trim() === "GPU",
        "GPU option button",
      );
      const cpuButton = findElement(
        container,
        (el) => el.tagName === "BUTTON" && el.textContent.trim() === "CPU",
        "CPU option button",
      );
      const singleButton = findElement(
        container,
        (el) => el.tagName === "BUTTON" && el.textContent.trim() === "Single (f32)",
        "Single precision button",
      );
      const doubleButton = findElement(
        container,
        (el) => el.tagName === "BUTTON" && el.textContent.trim() === "Double (f64)",
        "Double precision button",
      );

      // Defaults to GPU because (fdm, gpu, ...) is available, and single is enabled on GPU.
      expect(gpuButton.disabled).toBe(false);
      expect(gpuButton.getAttribute("aria-checked")).toBe("true");
      expect(singleButton.disabled).toBe(false);

      await act(async () => {
        singleButton.click();
      });
      expect(singleButton.getAttribute("aria-checked")).toBe("true");

      // Switching FDM to CPU immediately restricts precision to double and blocks single.
      await act(async () => {
        cpuButton.click();
      });
      expect(cpuButton.getAttribute("aria-checked")).toBe("true");
      expect(singleButton.disabled).toBe(true);
      expect(doubleButton.getAttribute("aria-checked")).toBe("true");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("disables diagnostic console/page capture and detaches active error scope when returning to remote lobby", async () => {
    const dom = installSimulationPreparationTestDom();
    const windowListeners = new Map<string, Set<EventListener>>();
    const mockConsoleError = vi.fn();
    const mockConsoleWarn = vi.fn();
    const testWindow = globalThis.window as unknown as {
      addEventListener: (type: string, listener: EventListener) => void;
      console: { error: (...args: unknown[]) => void; warn: (...args: unknown[]) => void };
      dispatchEvent: (event: Event) => boolean;
      location: { origin: string; pathname: string; search: string };
      removeEventListener: (type: string, listener: EventListener) => void;
    };
    testWindow.location = { origin: "http://127.0.0.1:3000", pathname: "/workspace", search: "" };
    testWindow.console = { error: mockConsoleError, warn: mockConsoleWarn };
    testWindow.addEventListener = (type, listener) => {
      let bucket = windowListeners.get(type);
      if (!bucket) {
        bucket = new Set();
        windowListeners.set(type, bucket);
      }
      bucket.add(listener);
    };
    testWindow.removeEventListener = (type, listener) => {
      windowListeners.get(type)?.delete(listener);
    };
    testWindow.dispatchEvent = (event) => {
      for (const listener of windowListeners.get(event.type) ?? []) {
        listener(event);
      }
      return true;
    };
    vi.stubGlobal("WebSocket", undefined);

    const postedSessionErrorUrls: string[] = [];
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = typeof input === "string" ? input : input instanceof Request ? input.url : String(input);
      const method = (
        init?.method ??
        (input instanceof Request ? input.method : "GET")
      ).toUpperCase();

      if (url.endsWith("/v2/sessions")) {
        return jsonResponse({
          schema_version: "2.0",
          sessions: [
            {
              current: true,
              name: "Remote Sim A",
              session_id: "remote-sess-lobby-iso",
              status: "awaiting_command",
            },
          ],
        });
      }
      if (url.endsWith("/v2/platform/capabilities")) {
        return jsonResponse(
          makeCapabilities([makeEngine("fdm", "cpu", "double", "available")]),
        );
      }
      if (url.includes("/v2/sessions/remote-sess-lobby-iso/status")) {
        return jsonResponse(makeLiveStatus("remote-sess-lobby-iso", "ep-lobby-1"));
      }
      if (url.includes("/simulation/preparation")) {
        return jsonResponse({
          log_tail: [],
          revision: 1,
          stages: [],
          status: "ready",
        });
      }
      if (url.includes("/diagnostics/session-errors")) {
        if (method === "POST") {
          postedSessionErrorUrls.push(url);
        }
        return jsonResponse({
          clearGeneration: 0,
          entries: [],
          revision: 0,
          sessionId: "remote-sess-lobby-iso",
        } satisfies SessionErrorHistoryResource);
      }
      return jsonResponse({ revision: 1 });
    });
    vi.stubGlobal("fetch", fetchMock);

    const initialConn = remoteBackends.connect({
      kind: "microlab",
      baseUrl: "https://hpc.example.org/backend_lobby_iso",
      useCredentials: true,
      activeSessionId: "remote-sess-lobby-iso",
    });

    function ReactiveRemoteHost() {
      const snapshot = useRemoteBackends();
      const active = snapshot.connections.find((item) => item.id === initialConn.id);
      if (!active) return null;
      return <RemoteBackendWorkspaceHost connection={active} />;
    }

    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    try {
      // 1. Mount remote host with an active remote session and wait for hydration.
      await act(async () => {
        root.render(<ReactiveRemoteHost />);
      });
      await settleAsyncEffects();

      const previousScopeKey = sessionErrorStore.getActiveScopeKey();
      expect(sessionErrorStore.getSnapshot().sessionId).toBe("remote-sess-lobby-iso");
      expect(previousScopeKey).toContain("remote-sess-lobby-iso");
      expect(windowListeners.get("error")?.size ?? 0).toBeGreaterThan(0);

      // 2. Navigate back to the remote lobby via remoteBackends.returnToLobby.
      await act(async () => {
        remoteBackends.returnToLobby(initialConn.id);
      });
      await settleAsyncEffects();

      // Active scope must be detached and window diagnostic capture uninstalled in lobby.
      expect(sessionErrorStore.getActiveScopeKey()).toBeNull();
      expect(sessionErrorStore.getSnapshot().sessionId).toBeNull();
      expect(windowListeners.get("error")?.size ?? 0).toBe(0);
      expect(testWindow.console.error).toBe(mockConsoleError);

      // 3. Emit both a console error and a page error while in the remote lobby.
      await act(async () => {
        testWindow.console.error("Lobby console failure");
        const pageError = Object.assign(new TestEvent("error"), {
          message: "Lobby uncaught page error",
        });
        testWindow.dispatchEvent(pageError as unknown as Event);
      });
      await act(async () => {
        await new Promise((resolve) => setTimeout(resolve, 260));
      });
      await settleAsyncEffects();

      expect(sessionErrorStore.getSnapshot().entries).toEqual([]);
      expect(sessionErrorStore.getSnapshot().pendingCount).toBe(0);
      expect(sessionErrorStore.getAppendBatch(previousScopeKey!)).toBeNull();
      expect(postedSessionErrorUrls).toHaveLength(0);

      // 4. Re-open the previous remote session and confirm its outbox received 0 lobby errors.
      const openButton = findElement(
        container,
        (el) => el.tagName === "BUTTON" && el.textContent.trim() === "Open",
        "Open remote session button",
      );
      await act(async () => {
        openButton.click();
      });
      await settleAsyncEffects();

      expect(sessionErrorStore.getSnapshot().sessionId).toBe("remote-sess-lobby-iso");
      expect(sessionErrorStore.getSnapshot().entries).toEqual([]);
      expect(sessionErrorStore.getSnapshot().pendingCount).toBe(0);
      expect(sessionErrorStore.getAppendBatch(previousScopeKey!)).toBeNull();
      expect(postedSessionErrorUrls).toHaveLength(0);
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("passes session_scope as x-fullmag-session-scope when closing a session from the remote lobby", async () => {
    const dom = installSimulationPreparationTestDom();
    Object.defineProperty(globalThis.window, "location", {
      configurable: true,
      value: { origin: "http://127.0.0.1:3000", pathname: "/workspace", search: "" },
    });
    vi.stubGlobal("WebSocket", undefined);

    const sessionScope =
      "session=remote-close-1&epoch=remote-close-1%402&request_scope_epoch=api%3A2";
    const deleteRequests: Array<{ url: string; scopeHeader: string | null }> = [];
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = typeof input === "string" ? input : input instanceof Request ? input.url : String(input);
      const method = (
        init?.method ??
        (input instanceof Request ? input.method : "GET")
      ).toUpperCase();
      if (url.endsWith("/v2/sessions") && method === "GET") {
        return jsonResponse({
          schema_version: "2.0",
          sessions: [
            {
              current: true,
              name: "Closable Remote Sim",
              session_epoch: 2,
              session_id: "remote-close-1",
              session_scope: sessionScope,
              status: "awaiting_command",
            },
          ],
        });
      }
      if (url.endsWith("/v2/platform/capabilities")) {
        return jsonResponse(
          makeCapabilities([makeEngine("fdm", "cpu", "double", "available")]),
        );
      }
      if (url.endsWith("/v2/sessions/remote-close-1") && method === "DELETE") {
        const headers = new Headers(
          init?.headers ?? (input instanceof Request ? input.headers : undefined),
        );
        deleteRequests.push({
          scopeHeader: headers.get("x-fullmag-session-scope"),
          url,
        });
        return new Response(null, {
          status: 204,
          headers: { "x-api-contract-version": "1.0.0" },
        });
      }
      return jsonResponse({}, 404);
    });
    vi.stubGlobal("fetch", fetchMock);

    const connection: RemoteBackendConnection = {
      id: "remote-lobby-close",
      kind: "microlab",
      label: "HPC Lobby Close",
      baseUrl: "https://hpc.example.org/backend_close",
      useCredentials: true,
      activeSessionId: null,
    };

    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    try {
      await act(async () => {
        root.render(<RemoteBackendWorkspaceHost connection={connection} />);
      });
      await settleAsyncEffects();

      const closeButton = findElement(
        container,
        (el) => el.tagName === "BUTTON" && el.textContent.trim() === "Close",
        "Close remote session button",
      );
      await act(async () => {
        closeButton.click();
      });
      await settleAsyncEffects();

      expect(deleteRequests).toEqual([
        {
          scopeHeader: sessionScope,
          url: "https://hpc.example.org/backend_close/v2/sessions/remote-close-1",
        },
      ]);
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("attaches local_window_bridge_capability on REST and WS only for the local bridged origin and never for a second remote backend on localhost", async () => {
    const dom = installSimulationPreparationTestDom();
    const bridgeOrigin = "http://127.0.0.1:41234";
    const remoteOrigin = "http://localhost:9999";
    const bridgeToken = "bridge-secret-token-778899";

    Object.defineProperty(globalThis.window, "location", {
      configurable: true,
      value: {
        hash: "",
        host: "127.0.0.1:41234",
        hostname: "127.0.0.1",
        href: `${bridgeOrigin}/workspace`,
        origin: bridgeOrigin,
        pathname: "/workspace",
        port: "41234",
        protocol: "http:",
        search: "",
      },
    });

    const tauriInvokeSpy = vi.fn(
      async (command: string, args?: Record<string, unknown>) => {
        if (
          command === "local_window_bridge_capability" &&
          args?.targetApiBase === bridgeOrigin
        ) {
          return bridgeToken;
        }
        return null;
      },
    );
    Object.defineProperty(globalThis.window, "__TAURI__", {
      configurable: true,
      writable: true,
      value: { core: { invoke: tauriInvokeSpy } },
    });

    const observedSockets: Array<{
      readonly url: string;
      readonly protocols: string | string[] | undefined;
    }> = [];
    class SpyWebSocket {
      readonly close = vi.fn();
      addEventListener() {}
      removeEventListener() {}
      constructor(url: string, protocols?: string | string[]) {
        observedSockets.push({ url, protocols });
      }
    }
    vi.stubGlobal("WebSocket", SpyWebSocket);

    const restCalls: Array<{
      readonly url: string;
      readonly authorization: string | null;
      readonly credentials: RequestCredentials | undefined;
    }> = [];
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = typeof input === "string" ? input : input instanceof Request ? input.url : String(input);
      const headers = new Headers(
        init?.headers ?? (input instanceof Request ? input.headers : undefined),
      );
      restCalls.push({
        url,
        authorization: headers.get("authorization"),
        credentials: init?.credentials,
      });
      if (url === `${bridgeOrigin}/v2/sessions`) {
        return jsonResponse({
          sessions: [
            {
              current: true,
              name: "Local Bridged",
              session_epoch: "local-1",
              session_id: "local-s1",
              status: "idle",
            },
          ],
        });
      }
      if (url === `${bridgeOrigin}/v2/sessions/current/status`) {
        return jsonResponse(makeLiveStatus("local-s1", "local-1"));
      }
      if (url === `${remoteOrigin}/v2/sessions`) {
        return jsonResponse({
          sessions: [
            {
              current: true,
              name: "Second Localhost Backend",
              session_epoch: "remote-1",
              session_id: "remote-s1",
              status: "idle",
            },
          ],
        });
      }
      if (url === `${remoteOrigin}/v2/sessions/remote-s1/status`) {
        return jsonResponse(makeLiveStatus("remote-s1", "remote-1"));
      }
      return jsonResponse({}, 404);
    });
    vi.stubGlobal("fetch", fetchMock);

    const remoteConnection: RemoteBackendConnection = {
      id: "remote-localhost-second",
      kind: "direct",
      label: "Second Localhost",
      baseUrl: remoteOrigin,
      useCredentials: true,
      activeSessionId: "remote-s1",
    };

    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    try {
      // 1. Mount local bridged workspace kernel and confirm REST + WS both carry the exact-origin bridge token.
      await act(async () => {
        root.render(
          <KernelProvider>
            <div data-testid="local-child" />
          </KernelProvider>,
        );
      });
      await settleAsyncEffects(5);

      const localRestCalls = restCalls.filter((call) => call.url.startsWith(bridgeOrigin));
      expect(localRestCalls.length).toBeGreaterThanOrEqual(2);
      for (const call of localRestCalls) {
        expect(call.authorization).toBe(`Bearer ${bridgeToken}`);
      }
      expect(tauriInvokeSpy).toHaveBeenCalledTimes(1);
      expect(tauriInvokeSpy).toHaveBeenCalledWith("local_window_bridge_capability", {
        targetApiBase: bridgeOrigin,
      });
      expect(getBridgedDesktopOrigin()).toBe(bridgeOrigin);

      const localWs = observedSockets.find((ws) =>
        ws.url.startsWith("ws://127.0.0.1:41234/v2/sessions/local-s1/events/ws"),
      );
      expect(localWs).toBeDefined();
      expect(localWs?.protocols).toEqual([
        "fullmag.live.v1",
        `fullmag.auth.b64.${toBase64UrlNoPad(bridgeToken)}`,
      ]);

      // 2. Mount second remote backend on http://localhost:9999 with credentials: "include".
      tauriInvokeSpy.mockClear();
      await act(async () => {
        root.render(<RemoteBackendWorkspaceHost connection={remoteConnection} />);
      });
      await settleAsyncEffects(5);

      // Remote host NEVER calls local_window_bridge_capability.
      expect(tauriInvokeSpy).not.toHaveBeenCalled();

      // Every REST call to localhost:9999 sends ZERO local bridge capability.
      const remoteRestCalls = restCalls.filter((call) => call.url.startsWith(remoteOrigin));
      expect(remoteRestCalls.length).toBeGreaterThanOrEqual(2);
      for (const call of remoteRestCalls) {
        expect(call.authorization).toBeNull();
        expect(call.credentials).toBe("include");
      }

      // WebSocket to localhost:9999 sends ONLY fullmag.live.v1 (ZERO bridge auth subprotocol).
      const remoteWs = observedSockets.find((ws) =>
        ws.url.startsWith("ws://localhost:9999/v2/sessions/remote-s1/events/ws"),
      );
      expect(remoteWs).toBeDefined();
      expect(remoteWs?.protocols).toBe("fullmag.live.v1");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("gives every KernelProvider isolated AnalysisContextStore + DerivedDatasetRegistry and resets analysisContext on same-API session switch", async () => {
    const dom = installSimulationPreparationTestDom();
    const captured: Record<string, KernelApi | null> = { a: null, b: null };
    const capturedRegistries: Record<string, DerivedDatasetRegistry | null> = {
      a: null,
      b: null,
    };
    const renderedSourceIds: Record<string, string | null> = { a: null, b: null };

    function KernelAnalysisProbe({ slot }: { readonly slot: "a" | "b" }) {
      const kernel = useKernel();
      const derivedRegistry = useDerivedDatasetRegistry();
      const activeSourceId = useAnalysisContextSelector((s) => s.activeSource?.id ?? null);
      useEffect(() => {
        captured[slot] = kernel;
        capturedRegistries[slot] = derivedRegistry;
      }, [derivedRegistry, kernel, slot]);
      renderedSourceIds[slot] = activeSourceId;
      return <div data-slot={slot}>{activeSourceId ?? "none"}</div>;
    }

    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () => {
        root.render(
          <div>
            <KernelProvider
              connection={{
                baseUrl: "https://workspace-a.example",
                expectedApiInstance: null,
                sessionId: "sess-a",
              }}
              sessionRuntimeEnabled={false}
            >
              <KernelAnalysisProbe slot="a" />
            </KernelProvider>
            <KernelProvider
              connection={{
                baseUrl: "https://workspace-b.example",
                expectedApiInstance: null,
                sessionId: "sess-b",
              }}
              sessionRuntimeEnabled={false}
            >
              <KernelAnalysisProbe slot="b" />
            </KernelProvider>
          </div>,
        );
      });

      expect(captured.a?.analysisContext).toBeDefined();
      expect(captured.b?.analysisContext).toBeDefined();
      expect(captured.a?.analysisContext).not.toBe(captured.b?.analysisContext);
      expect(captured.a?.derivedDatasets).toBeDefined();
      expect(captured.b?.derivedDatasets).toBeDefined();
      expect(captured.a?.derivedDatasets).not.toBe(captured.b?.derivedDatasets);
      expect(capturedRegistries.a).toBe(captured.a?.derivedDatasets);
      expect(capturedRegistries.b).toBe(captured.b?.derivedDatasets);

      const sourceAId = buildActiveStudySourceId({
        apiBaseUrl: "https://workspace-a.example",
        sessionId: "sess-a",
        runId: "run-1",
      });
      const sourceBId = buildActiveStudySourceId({
        apiBaseUrl: "https://workspace-b.example",
        sessionId: "sess-b",
        runId: "run-1",
      });
      expect(sourceAId).not.toBe(sourceBId);

      // Registering a derived dataset in workspace A MUST NOT be visible in workspace B.
      captured.a!.derivedDatasets!.register(
        {
          id: "derived-a-1",
          parentSourceId: sourceAId,
          datasetKind: "fmr_spectrum",
          label: "Workspace A Spectrum",
          cacheKey: "ws-a-spec",
          recipe: {
            kind: "single-trajectory",
            spec: { path: "/a/m.zarr", operation: "spectrum_fft" },
          },
          summary: {},
          hasSpatialModeSlice: false,
          createdAtIso: "2026-12-05T00:00:00.000Z",
        },
        { kind: "test-a" },
      );
      expect(captured.a!.derivedDatasets!.listAll()).toHaveLength(1);
      expect(captured.b!.derivedDatasets!.listAll()).toHaveLength(0);

      await act(async () => {
        captured.a!.analysisContext!.setActiveSource({
          kind: "active-study",
          id: sourceAId,
          sessionId: "sess-a",
          runId: "run-1",
          status: "completed",
          label: "Workspace A Study",
        });
        captured.b!.analysisContext!.setActiveSource({
          kind: "active-study",
          id: sourceBId,
          sessionId: "sess-b",
          runId: "run-1",
          status: "completed",
          label: "Workspace B Study",
        });
      });

      expect(renderedSourceIds.a).toBe(sourceAId);
      expect(renderedSourceIds.b).toBe(sourceBId);

      // Switching active session on workspace A's ControlRoomApi MUST reset workspace A's analysisContext
      // without touching workspace B!
      await act(async () => {
        captured.a!.api.setActiveSessionId("sess-a-next");
      });

      expect(renderedSourceIds.a).toBeNull();
      expect(captured.a!.analysisContext!.get().activeSource).toBeNull();
      expect(renderedSourceIds.b).toBe(sourceBId);
      expect(captured.b!.analysisContext!.get().activeSource?.id).toBe(sourceBId);

      // Reopening the SAME session ID on workspace B (sess-b@1 -> sess-b@2) via sessionScopeKey
      // MUST also reset workspace B's analysisContext!
      await act(async () => {
        captured.b!.api.setSessionScopeKey(
          "session=sess-b&epoch=ep-1&request_scope_epoch=inst-b%3A1",
        );
      });
      expect(captured.b!.analysisContext!.get().activeSource?.id).toBe(sourceBId);

      await act(async () => {
        captured.b!.api.setSessionScopeKey(
          "session=sess-b&epoch=ep-2&request_scope_epoch=inst-b%3A2",
        );
      });
      expect(renderedSourceIds.b).toBeNull();
      expect(captured.b!.analysisContext!.get().activeSource).toBeNull();
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});
