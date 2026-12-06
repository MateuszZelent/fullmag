import { act, useEffect } from "react";
import { createRoot } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { installSimulationPreparationTestDom } from "@/kernel/layout/simulationPreparationTestDom.test-support";
import { SESSIONS_PATH } from "@/kernel/api/apiPaths";
import type { LiveStatusResource, SessionListResource } from "@/kernel/api/apiTypes";
import { KernelContext } from "@/kernel/KernelContext";
import { resourceRuntimeKeyForClientScope } from "@/kernel/resources/resourceClientScope";
import { sharedResourceRuntimeStore } from "@/kernel/resources/ResourceRuntimeStore";
import { SESSION_STATUS_RESOURCE_KEY } from "@/kernel/resources/useSessionStatus";
import type { KernelApi } from "@/kernel/types";

import { ANALYSIS_VIEW_PREFERENCES_STORAGE_KEY, serializeAnalysisViewPreferences } from "./analysisViewPreferences";
import { useAnalysisViewPreferencesHydration } from "./useAnalysisViewPreferencesHydration";

function PreferencesProbe() {
  const { isHydrated, preferences } = useAnalysisViewPreferencesHydration();
  return <span>{`${preferences.activeSurface}:${isHydrated}`}</span>;
}

let mountedPreferences: ReturnType<typeof useAnalysisViewPreferencesHydration> | null = null;
function MountedPreferencesProbe() {
  const preferences = useAnalysisViewPreferencesHydration();
  useEffect(() => { mountedPreferences = preferences; }, [preferences]);
  return <span>{preferences.preferences.descriptorPreferences["artifact:frequency-response:artifact://response"]?.displayUnits.amplitude ?? "base"}</span>;
}

function MountedSubviewProbe() {
  const preferences = useAnalysisViewPreferencesHydration();
  useEffect(() => { mountedPreferences = preferences; }, [preferences]);
  return <span>{preferences.preferences.activeSubviews["resonance-fmr"]}</span>;
}

describe("analysis preference hydration", () => {
  it("uses the stable server snapshot during SSR", () => {
    expect(renderToStaticMarkup(<PreferencesProbe />)).toContain("dynamics:false");
  });

  it("hydrates an artifact display-unit preference from storage and retains it across remount", async () => {
    const dom = installSimulationPreparationTestDom();
    const values = new Map<string, string>();
    values.set(ANALYSIS_VIEW_PREFERENCES_STORAGE_KEY, serializeAnalysisViewPreferences({
      activeSurface: "resonance-fmr",
      descriptorPreferences: {
        "artifact:frequency-response:artifact://response": { displayUnits: { amplitude: "mJ" }, range: null, selectedSeriesIds: ["response"] },
      },
      schemaVersion: 2,
      selectedDatasetRef: null,
    })!);
    Object.defineProperty(globalThis.window, "localStorage", { configurable: true, value: { getItem: (key: string) => values.get(key) ?? null, setItem: (key: string, value: string) => values.set(key, value) } });
    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    try {
      await act(async () => root.render(<MountedPreferencesProbe />));
      expect(container.textContent).toBe("mJ");
      await act(async () => {
        mountedPreferences?.setDescriptorPreference("artifact:frequency-response:artifact://response", {
          displayUnits: { amplitude: "nJ" },
          range: null,
          selectedSeriesIds: ["response"],
        });
      });
      await act(async () => root.render(<MountedPreferencesProbe />));
      expect(container.textContent).toBe("nJ");
      expect(values.get(ANALYSIS_VIEW_PREFERENCES_STORAGE_KEY)).toContain("nJ");

      await act(async () => {
        (mountedPreferences?.setDescriptorPreference as unknown as ((id: string, value: unknown) => void))(
          "artifact:frequency-response:partial",
          { displayUnits: { amplitude: "J" } },
        );
      });
      await act(async () => root.render(<MountedPreferencesProbe />));
      expect(mountedPreferences?.preferences.descriptorPreferences["artifact:frequency-response:partial"]).toBeUndefined();
    } finally {
      mountedPreferences = null;
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("persists a canonical contextual subview change", async () => {
    const dom = installSimulationPreparationTestDom();
    const values = new Map<string, string>();
    Object.defineProperty(globalThis.window, "localStorage", { configurable: true, value: { getItem: (key: string) => values.get(key) ?? null, setItem: (key: string, value: string) => values.set(key, value) } });
    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    try {
      await act(async () => root.render(<MountedSubviewProbe />));
      await act(async () => mountedPreferences?.setActiveSubview("resonance-fmr", "resonance.modal-driven"));

      expect(container.textContent).toBe("resonance.modal-driven");
      expect(values.get(ANALYSIS_VIEW_PREFERENCES_STORAGE_KEY)).toContain('"resonance-fmr":"resonance.modal-driven"');
    } finally {
      mountedPreferences = null;
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("isolates selectedDatasetRef per (apiBaseUrl, sessionId) scope", async () => {
    const dom = installSimulationPreparationTestDom();
    const values = new Map<string, string>();
    Object.defineProperty(globalThis.window, "localStorage", {
      configurable: true,
      value: {
        getItem: (key: string) => values.get(key) ?? null,
        setItem: (key: string, value: string) => values.set(key, value),
      },
    });

    const listenersA = new Set<() => void>();
    let activeSession = "session-a";
    const kernel = {
      api: {
        getBaseUrl: () => "https://remote.example/backend_1",
        getActiveSessionId: () => activeSession,
        subscribeActiveSessionId: (listener: () => void) => {
          listenersA.add(listener);
          return () => listenersA.delete(listener);
        },
      },
    } as unknown as KernelApi;

    function DatasetProbe() {
      const prefs = useAnalysisViewPreferencesHydration();
      useEffect(() => {
        mountedPreferences = prefs;
      }, [prefs]);
      return <span>{prefs.preferences.selectedDatasetRef ?? "none"}</span>;
    }

    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    try {
      await act(async () =>
        root.render(
          <KernelContext.Provider value={kernel}>
            <DatasetProbe />
          </KernelContext.Provider>,
        ),
      );
      expect(container.textContent).toBe("none");

      await act(async () => {
        mountedPreferences?.setSelectedDatasetRef("dataset://session-a/run-1");
      });
      expect(container.textContent).toBe("dataset://session-a/run-1");

      // Switching to session-b must NOT leak session-a's selectedDatasetRef.
      await act(async () => {
        activeSession = "session-b";
        listenersA.forEach((listener) => listener());
      });
      expect(container.textContent).toBe("none");

      // Switching back to session-a restores session-a's selection.
      await act(async () => {
        activeSession = "session-a";
        listenersA.forEach((listener) => listener());
      });
      expect(container.textContent).toBe("dataset://session-a/run-1");
    } finally {
      mountedPreferences = null;
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("does not share selectedDatasetRef between successive /workspace sessions when api.getActiveSessionId() is null", async () => {
    const dom = installSimulationPreparationTestDom();
    const values = new Map<string, string>();
    Object.defineProperty(globalThis.window, "localStorage", {
      configurable: true,
      value: {
        getItem: (key: string) => values.get(key) ?? null,
        setItem: (key: string, value: string) => values.set(key, value),
      },
    });

    const clientScope = "workspace-regression-scope";
    const sessionsKey = resourceRuntimeKeyForClientScope(SESSIONS_PATH, clientScope);
    const statusKey = resourceRuntimeKeyForClientScope(SESSION_STATUS_RESOURCE_KEY, clientScope);

    const publishSession = (sessionId: string, epoch: string) => {
      sharedResourceRuntimeStore.updateData<SessionListResource>(
        sessionsKey,
        {
          schema_version: "2.0",
          sessions: [
            {
              current: true,
              name: `Sim ${sessionId}`,
              session_id: sessionId,
              status: "awaiting_command",
            },
          ],
        } as SessionListResource,
        `list:${sessionId}`,
      );
      sharedResourceRuntimeStore.updateData<LiveStatusResource>(
        statusKey,
        {
          session: {
            session_id: sessionId,
            session_epoch: epoch,
            request_scope_epoch: `req:${epoch}`,
          },
          resources: {},
          solver: { state: "idle" },
        } as unknown as LiveStatusResource,
        `status:${sessionId}`,
      );
    };

    const kernel = {
      api: {
        resourceCacheScope: clientScope,
        getBaseUrl: () => "http://localhost:8081",
        getActiveSessionId: () => null,
        subscribeActiveSessionId: () => () => undefined,
      },
    } as unknown as KernelApi;

    function DatasetProbe() {
      const prefs = useAnalysisViewPreferencesHydration();
      useEffect(() => {
        mountedPreferences = prefs;
      }, [prefs]);
      return <span>{prefs.preferences.selectedDatasetRef ?? "none"}</span>;
    }

    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    try {
      publishSession("workspace-session-a", "epoch-a");
      await act(async () =>
        root.render(
          <KernelContext.Provider value={kernel}>
            <DatasetProbe />
          </KernelContext.Provider>,
        ),
      );
      expect(container.textContent).toBe("none");

      await act(async () => {
        mountedPreferences?.setSelectedDatasetRef("dataset://workspace-a/run-1");
      });
      expect(container.textContent).toBe("dataset://workspace-a/run-1");
      expect(Array.from(values.keys()).some((key) => key.endsWith("::current"))).toBe(false);

      // Load a distinct session B on /workspace (api.getActiveSessionId() stays null).
      await act(async () => {
        publishSession("workspace-session-b", "epoch-b");
      });
      expect(container.textContent).toBe("none");

      // Returning to session A restores only session A's selection.
      await act(async () => {
        publishSession("workspace-session-a", "epoch-a");
      });
      expect(container.textContent).toBe("dataset://workspace-a/run-1");
    } finally {
      mountedPreferences = null;
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("inherits display preferences (but never selectedDatasetRef) from the base key when a scoped key is empty", async () => {
    const dom = installSimulationPreparationTestDom();
    const values = new Map<string, string>();
    values.set(
      ANALYSIS_VIEW_PREFERENCES_STORAGE_KEY,
      serializeAnalysisViewPreferences({
        activeSurface: "dispersion",
        descriptorPreferences: {},
        schemaVersion: 2,
        selectedDatasetRef: "dataset://legacy/should-not-leak",
      })!,
    );
    Object.defineProperty(globalThis.window, "localStorage", {
      configurable: true,
      value: {
        getItem: (key: string) => values.get(key) ?? null,
        setItem: (key: string, value: string) => values.set(key, value),
      },
    });

    const listeners = new Set<() => void>();
    let activeSession = "legacy-fallback-session-a";
    const kernel = {
      api: {
        getBaseUrl: () => "https://legacy-fallback.example/backend",
        getActiveSessionId: () => activeSession,
        subscribeActiveSessionId: (listener: () => void) => {
          listeners.add(listener);
          return () => listeners.delete(listener);
        },
      },
    } as unknown as KernelApi;

    function SurfaceAndDatasetProbe() {
      const prefs = useAnalysisViewPreferencesHydration();
      useEffect(() => {
        mountedPreferences = prefs;
      }, [prefs]);
      return (
        <span>{`${prefs.preferences.activeSurface}|${prefs.preferences.selectedDatasetRef ?? "none"}`}</span>
      );
    }

    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    try {
      await act(async () =>
        root.render(
          <KernelContext.Provider value={kernel}>
            <SurfaceAndDatasetProbe />
          </KernelContext.Provider>,
        ),
      );
      expect(container.textContent).toBe("dispersion|none");

      // Session-scoped mutation stays isolated to session A and never writes to the base key.
      await act(async () => {
        mountedPreferences?.setActiveSurface("resonance-fmr");
        mountedPreferences?.setSelectedDatasetRef("dataset://session-a/run-2");
      });
      expect(container.textContent).toBe("resonance-fmr|dataset://session-a/run-2");

      // Session B sees the base display preference ("dispersion") and never session A's dataset or surface.
      await act(async () => {
        activeSession = "legacy-fallback-session-b";
        listeners.forEach((listener) => listener());
      });
      expect(container.textContent).toBe("dispersion|none");
    } finally {
      mountedPreferences = null;
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});
