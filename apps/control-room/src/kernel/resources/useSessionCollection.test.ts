import { readFileSync } from "node:fs";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";

import { describe, expect, it, vi } from "vitest";

import { SESSIONS_PATH } from "../api/apiPaths";
import { ControlRoomApi } from "../api/ControlRoomApi";
import type { components } from "../api/generated/openapi-v2-types";
import { EventBus } from "../events/EventBus";
import type { KernelEventMap } from "../events/eventTypes";
import { KernelContext } from "../KernelContext";
import { installSimulationPreparationTestDom } from "../layout/simulationPreparationTestDom.test-support";
import type { KernelApi } from "../types";
import { ResourceInvalidationController } from "./ResourceInvalidationController";
import {
  resolveSessionCollectionResourceState,
  resolveSessionCollectionState,
  useSessionCollection,
} from "./useSessionCollection";

type SessionListResource = components["schemas"]["SessionListResource"];

describe("session collection facade", () => {
  it("keeps the confirmed collection during a refresh error", () => {
    const collection = {
      schema_version: "2.0.0",
      sessions: [{
        current: true,
        name: "session-1",
        session_id: "session-1",
        status: "active",
      }],
    } as SessionListResource;

    expect(resolveSessionCollectionState(collection)).toBe("ready");
    expect(
      resolveSessionCollectionResourceState({
        data: collection,
        status: "error",
      }),
    ).toBe("ready");
  });

  it("does not bootstrap the execution workspace from previews alone", () => {
    expect(resolveSessionCollectionState({
      schema_version: "2.0.0",
      sessions: [{ current: false, name: "Preview", session_id: "preview-1", status: "preview" }],
    })).toBe("no-session");
  });

  it("does not turn an initial collection error into an empty workspace", () => {
    expect(
      resolveSessionCollectionResourceState({ data: null, status: "error" }),
    ).toBe("error");
  });

  it("returns the generated GET /v2/sessions response type", async () => {
    const api = new ControlRoomApi({
      baseUrl: "http://localhost",
      fetchImpl: vi.fn(async () =>
        new Response(JSON.stringify({ schema_version: "2.0.0", sessions: [] }), {
          headers: {
            "content-type": "application/json",
            "x-api-contract-version": "1.0.0",
          },
        })),
    });

    const resource: SessionListResource = await api.sessions.list();

    expect(resource.sessions).toEqual([]);
  });

  it("does not maintain a handwritten session collection wire type", () => {
    const apiTypes = readFileSync(
      new URL("../api/apiTypes.ts", import.meta.url),
      "utf8",
    );

    expect(apiTypes).not.toContain("interface SessionCollectionResource");
  });

  it("refreshes peers on the same backend after an overlapping list request, without echo", async () => {
    vi.useFakeTimers();
    const dom = installSimulationPreparationTestDom();
    const channels = new Set<TestChannel>();
    class TestChannel {
      onmessage: (() => void) | null = null;
      constructor(readonly name: string) {
        channels.add(this);
      }
      postMessage() {
        for (const peer of channels) {
          if (peer !== this && peer.name === this.name) peer.onmessage?.();
        }
      }
      close() {
        channels.delete(this);
      }
    }
    Object.assign(window, { BroadcastChannel: TestChannel });
    const firstRead = Promise.withResolvers<void>();
    let ids = ["original"];
    function tab(port: number, wait?: Promise<void>) {
      const bus = new EventBus<KernelEventMap>();
      const resources = new ResourceInvalidationController(bus);
      const fetchImpl = vi.fn(async () => {
        const sessions = ids.map((id) => ({
          current: id === "original", name: id, session_id: id, status: "active",
        }));
        await wait;
        return Response.json({ schema_version: "2.0.0", sessions }, {
          headers: { "x-api-contract-version": "1.0.0" },
        });
      });
      const api = new ControlRoomApi({
        baseUrl: `http://localhost:${port}`, sessionId: "original", fetchImpl,
      });
      const kernel = {
        api, bus, resources, diagnosticRecorder: { record: vi.fn() },
      } as unknown as KernelApi;
      function Consumer() {
        const { resource } = useSessionCollection();
        return createElement("span", null, resource.data?.sessions.map((s) => s.name).join(","));
      }
      return {
        api, resources, fetchImpl,
        view: createElement(KernelContext.Provider, { value: kernel }, createElement(Consumer)),
      };
    }
    const writer = tab(8765);
    const reader = tab(8765, firstRead.promise);
    const other = tab(8766);
    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    const tick = async () => act(async () => { await vi.advanceTimersByTimeAsync(250); });
    try {
      await act(async () => root.render(createElement("div", null, writer.view, reader.view, other.view)));
      await tick();
      expect(reader.fetchImpl).toHaveBeenCalledTimes(1);
      ids = ["original", "parallel"];
      await act(async () => {
        writer.resources.invalidate(SESSIONS_PATH, "created");
        writer.resources.invalidate(SESSIONS_PATH, "thumbnail");
      });
      await tick();
      expect(reader.fetchImpl).toHaveBeenCalledTimes(1);
      await act(async () => firstRead.resolve());
      await tick();
      await tick();
      expect(reader.fetchImpl).toHaveBeenCalledTimes(2);
      expect(container.firstChild?.childNodes[1]?.textContent).toBe("original,parallel");
      expect(reader.api.getActiveSessionId()).toBe("original");
      expect(other.fetchImpl).toHaveBeenCalledTimes(1);
      expect(writer.fetchImpl).toHaveBeenCalledTimes(2);

      ids = ["original"];
      await act(async () => writer.resources.invalidate(SESSIONS_PATH, "closed"));
      await tick();
      await tick();
      expect(container.firstChild?.childNodes[1]?.textContent).toBe("original");
      expect(reader.fetchImpl).toHaveBeenCalledTimes(3);
    } finally {
      await act(async () => root.unmount());
      dom.restore();
      vi.useRealTimers();
    }
    expect(channels.size).toBe(0);
  });

  it("coalesces focus and visibilitychange across multiple consumers into one debounced refresh", async () => {
    vi.useFakeTimers();
    const dom = installSimulationPreparationTestDom();
    const windowListeners = new Map<string, Set<() => void>>();
    const docListeners = new Map<string, Set<() => void>>();
    const addWindowListener = vi.fn((type: string, cb: () => void) => {
      const set = windowListeners.get(type) ?? new Set();
      set.add(cb);
      windowListeners.set(type, set);
    });
    const removeWindowListener = vi.fn((type: string, cb: () => void) => {
      windowListeners.get(type)?.delete(cb);
    });
    const addDocListener = vi.fn((type: string, cb: () => void) => {
      const set = docListeners.get(type) ?? new Set();
      set.add(cb);
      docListeners.set(type, set);
    });
    const removeDocListener = vi.fn((type: string, cb: () => void) => {
      docListeners.get(type)?.delete(cb);
    });
    Object.assign(window, {
      addEventListener: addWindowListener,
      removeEventListener: removeWindowListener,
    });
    Object.assign(document, {
      addEventListener: addDocListener,
      removeEventListener: removeDocListener,
      visibilityState: "visible",
    });

    const fetchImpl = vi.fn(async () =>
      new Response(JSON.stringify({ schema_version: "2.0.0", sessions: [] }), {
        headers: {
          "content-type": "application/json",
          "x-api-contract-version": "1.0.0",
        },
      }),
    );
    const api = new ControlRoomApi({
      baseUrl: "http://localhost:8765",
      expectedApiInstance: null,
      fetchImpl: fetchImpl as unknown as typeof fetch,
      maxGetRetries: 0,
    });
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const kernel = {
      api,
      bus,
      diagnosticRecorder: { record: vi.fn() },
      resources,
    } as unknown as KernelApi;

    function Consumer() {
      const { state } = useSessionCollection();
      return createElement("span", null, state);
    }

    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    try {
      await act(async () => {
        root.render(
          createElement(
            KernelContext.Provider,
            { value: kernel },
            createElement(Consumer),
            createElement(Consumer),
            createElement(Consumer),
          ),
        );
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(0);
      });
      const initialCalls = fetchImpl.mock.calls.length;
      expect(initialCalls).toBe(1);
      // 3 mounted consumers attach only 1 focus + 1 visibilitychange listener.
      expect(windowListeners.get("focus")?.size).toBe(1);
      expect(docListeners.get("visibilitychange")?.size).toBe(1);

      // Fire both focus and visibilitychange rapidly — should coalesce into 1 refresh.
      await act(async () => {
        windowListeners.get("focus")?.forEach((cb) => cb());
        docListeners.get("visibilitychange")?.forEach((cb) => cb());
        windowListeners.get("focus")?.forEach((cb) => cb());
        await vi.advanceTimersByTimeAsync(200);
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(0);
      });

      expect(fetchImpl.mock.calls.length - initialCalls).toBe(1);
    } finally {
      await act(async () => root.unmount());
      dom.restore();
      vi.useRealTimers();
    }
  });
});
