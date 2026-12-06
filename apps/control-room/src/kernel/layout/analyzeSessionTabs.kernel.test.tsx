import { act, useEffect } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";

import {
  buildActiveStudySourceId,
  buildDerivedDatasetOwnerKey,
  DEFAULT_ANALYSIS_CONTEXT_STATE,
} from "../analysis";
import { SESSIONS_PATH } from "../api/apiPaths";
import type { LiveStatusResource, SessionListResource } from "../api/apiTypes";
import { useKernel } from "../KernelContext";
import { KernelProvider } from "../KernelProvider";
import { sharedResourceRuntimeStore } from "../resources/ResourceRuntimeStore";
import { resourceRuntimeKeyForClientScope } from "../resources/resourceClientScope";
import { sessionRequestScopeKey } from "../resources/sessionResourceIdentity";
import { SESSION_STATUS_RESOURCE_KEY } from "../resources/useSessionStatus";
import type { KernelApi } from "../types";
import {
  ANALYZE_SESSION_TABS_STORAGE_KEY,
  analyzeSessionTabs,
  type AnalyzeSessionTab,
} from "./analyzeSessionTabs";
import { installSimulationPreparationTestDom } from "./simulationPreparationTestDom.test-support";

function makeSessionList(
  sessionId: string,
  sessionEpoch: string,
  requestScopeEpoch: string,
  numericEpoch: number,
): SessionListResource {
  const scope = sessionRequestScopeKey({
    sessionId,
    sessionEpoch,
    requestScopeEpoch,
  })!;
  return {
    schema_version: "2.0.0",
    sessions: [
      {
        current: true,
        name: `Session ${sessionId}`,
        session_id: sessionId,
        status: "ready",
        session_epoch: numericEpoch,
        session_scope: scope,
      },
    ],
  } as unknown as SessionListResource;
}

function makeStatus(
  sessionId: string,
  sessionEpoch: string,
  requestScopeEpoch: string,
): LiveStatusResource {
  return {
    session: {
      session_id: sessionId,
      session_epoch: sessionEpoch,
      request_scope_epoch: requestScopeEpoch,
    },
  } as unknown as LiveStatusResource;
}

describe("KernelProvider + analyzeSessionTabs live-session reconciliation", () => {
  afterEach(() => {
    analyzeSessionTabs.resetForTests();
    sharedResourceRuntimeStore.resetForTests();
  });

  it("preserves explicit saved-run (project-readonly) tabs across A@1 -> A@2 /v2/sessions transitions while pruning A@1 live-session datasets", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    let capturedKernel: KernelApi | null = null;
    function CaptureKernel() {
      const kernel = useKernel();
      useEffect(() => {
        capturedKernel = kernel;
        if (!kernel.analysisContext) return;
        return analyzeSessionTabs.bindAnalysisContext(kernel.analysisContext);
      }, [kernel]);
      return null;
    }

    try {
      await act(async () => {
        root.render(
          <KernelProvider sessionRuntimeEnabled={false}>
            <CaptureKernel />
          </KernelProvider>,
        );
      });
      expect(capturedKernel).not.toBeNull();
      const kernel = capturedKernel!;
      const sessionsKey = resourceRuntimeKeyForClientScope(
        SESSIONS_PATH,
        kernel.api.resourceCacheScope,
      );
      const statusKey = resourceRuntimeKeyForClientScope(
        SESSION_STATUS_RESOURCE_KEY,
        kernel.api.resourceCacheScope,
      );
      await act(async () => {
        sharedResourceRuntimeStore.updateData(
          sessionsKey,
          makeSessionList("session-a", "ep-a1", "inst-1:1", 1),
          "rev-a1",
        );
        sharedResourceRuntimeStore.updateData(
          statusKey,
          makeStatus("session-a", "ep-a1", "inst-1:1"),
          1,
        );
      });
      const scopeA1 = sessionRequestScopeKey({
        sessionId: "session-a",
        sessionEpoch: "ep-a1",
        requestScopeEpoch: "inst-1:1",
      })!;

      // Register a live-session derived dataset owned by A@1 to confirm it still gets pruned.
      kernel.derivedDatasets!.register({
        cacheKey: "live-a1-fft",
        label: "A@1 Live FFT",
        ownerKey: buildDerivedDatasetOwnerKey({ api: kernel.api, sessionScopeKey: scopeA1 }),
        parentSourceId: buildActiveStudySourceId({
          apiBaseUrl: kernel.api.getBaseUrl(),
          sessionId: "session-a",
          sessionScopeKey: scopeA1,
          runId: "run-1",
        }),
        parentSourceKind: "active-study",
        datasetKind: "fmr_spectrum",
        recipe: {
          kind: "single-trajectory",
          spec: {
            path: "/a1/m.zarr",
            baseline: "initial",
            roi_crop_absorber: false,
            window: "hann",
            zero_pad_factor: 1,
            component: "mz",
            operation: "temporal_fft",
            persist_to_results: false,
          },
        },
        payload: { freqsHz: [1e9], chiReal: [0], chiImag: [1] },
      });
      expect(kernel.derivedDatasets!.listAll()).toHaveLength(1);

      // Open an explicit saved-run (`project-readonly`) tab just like OpenSavedRunForm.
      const savedTab = analyzeSessionTabs.openNew({
        mode: "project-readonly",
        title: "r",
        initialAnalysisState: {
          activeSource: {
            kind: "saved-run",
            id: "saved-run:P:r",
            apiBaseUrl: kernel.api.getBaseUrl(),
            projectId: "P",
            runId: "r",
            label: "r",
          },
          activeModuleId: "analysis.runs",
        },
      });
      expect(analyzeSessionTabs.getTab(savedTab.id)?.mode).toBe("project-readonly");
      expect(kernel.analysisContext!.get().activeSource?.id).toBe("saved-run:P:r");

      // Advance /v2/sessions from A@1 to A@2.
      await act(async () => {
        sharedResourceRuntimeStore.updateData(
          sessionsKey,
          makeSessionList("session-a", "ep-a2", "inst-1:2", 2),
          "rev-a2",
        );
      });

      // Explicit saved-run (`project-readonly`) tab & source MUST stay intact!
      const afterTab = analyzeSessionTabs.getTab(savedTab.id);
      expect(afterTab?.mode).toBe("project-readonly");
      expect(afterTab?.analysisState.activeSource).toMatchObject({
        kind: "saved-run",
        id: "saved-run:P:r",
        projectId: "P",
        runId: "r",
      });
      expect(kernel.analysisContext!.get().activeSource?.id).toBe("saved-run:P:r");
      // Live-session A@1 derived dataset WAS still pruned.
      expect(kernel.derivedDatasets!.listAll()).toHaveLength(0);
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("purges stale A@1 active-study tabs restored from sessionStorage on first confirmed A@2 scope", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    const scopeA1 = sessionRequestScopeKey({
      sessionId: "session-a",
      sessionEpoch: "ep-a1",
      requestScopeEpoch: "inst-1:1",
    })!;
    const staleActiveStudyId = buildActiveStudySourceId({
      sessionId: "session-a",
      sessionScopeKey: scopeA1,
      runId: "run-1",
    });

    const persistedTab: AnalyzeSessionTab = {
      id: "analyze-1",
      title: "Active Study A@1",
      customTitle: false,
      mode: "standalone-folder",
      analysisState: {
        ...DEFAULT_ANALYSIS_CONTEXT_STATE,
        activeSource: {
          kind: "active-study",
          id: staleActiveStudyId,
          sessionId: "session-a",
          runId: "run-1",
          status: "completed",
          label: "Active Study A@1",
        },
        activeModuleId: "analysis.eigensolve",
      },
      leftDrawerView: "analyze-module",
      rightAnalyzeToolActive: false,
    };

    const seedSessionStorage = () => {
      const storage = new Map<string, string>();
      storage.set(
        ANALYZE_SESSION_TABS_STORAGE_KEY,
        JSON.stringify({ nextOrdinal: 2, tabs: [persistedTab] }),
      );
      Object.defineProperty(window, "sessionStorage", {
        configurable: true,
        writable: true,
        value: {
          getItem: (key: string) => storage.get(key) ?? null,
          setItem: (key: string, value: string) => {
            storage.set(key, value);
          },
          removeItem: (key: string) => {
            storage.delete(key);
          },
        },
      });
    };

    let capturedKernel: KernelApi | null = null;
    function CaptureKernel() {
      const kernel = useKernel();
      useEffect(() => {
        capturedKernel = kernel;
        if (!kernel.analysisContext) return;
        return analyzeSessionTabs.bindAnalysisContext(kernel.analysisContext);
      }, [kernel]);
      return null;
    }

    try {
      seedSessionStorage();
      // Activate restored stale A@1 tab BEFORE the mounted provider confirms its first scope (A@2).
      expect(analyzeSessionTabs.activate("analyze-1")).toBe(true);
      expect(analyzeSessionTabs.getTab("analyze-1")?.analysisState.activeSource?.id).toBe(
        staleActiveStudyId,
      );

      await act(async () => {
        root.render(
          <KernelProvider sessionRuntimeEnabled={false}>
            <CaptureKernel />
          </KernelProvider>,
        );
      });
      expect(capturedKernel).not.toBeNull();

      // Provider's FIRST confirmed scope is A@2 -> stale A@1 tab MUST be detached immediately!
      const sessionsKey1 = resourceRuntimeKeyForClientScope(
        SESSIONS_PATH,
        capturedKernel!.api.resourceCacheScope,
      );
      const statusKey1 = resourceRuntimeKeyForClientScope(
        SESSION_STATUS_RESOURCE_KEY,
        capturedKernel!.api.resourceCacheScope,
      );
      await act(async () => {
        sharedResourceRuntimeStore.updateData(
          sessionsKey1,
          makeSessionList("session-a", "ep-a2", "inst-1:2", 2),
          "rev-a2",
        );
        sharedResourceRuntimeStore.updateData(
          statusKey1,
          makeStatus("session-a", "ep-a2", "inst-1:2"),
          2,
        );
      });

      const detachedTab = analyzeSessionTabs.getTab("analyze-1");
      expect(detachedTab?.mode).toBe("empty-session");
      expect(detachedTab?.analysisState.activeSource).toBeNull();
      expect(capturedKernel!.analysisContext!.get().activeSource).toBeNull();

      // Also verify that if sessionStorage is restored AFTER A@2 is already confirmed,
      // activating the stale A@1 tab never exposes A@1 to analyzers.
      await act(async () => root.unmount());
      analyzeSessionTabs.resetForTests();
      sharedResourceRuntimeStore.resetForTests();
      seedSessionStorage();

      const container2 = dom.document.createElement("div");
      dom.document.body.appendChild(container2);
      const root2 = createRoot(container2 as unknown as Element);
      try {
        await act(async () => {
          root2.render(
            <KernelProvider sessionRuntimeEnabled={false}>
              <CaptureKernel />
            </KernelProvider>,
          );
        });
        const sessionsKey2 = resourceRuntimeKeyForClientScope(
          SESSIONS_PATH,
          capturedKernel!.api.resourceCacheScope,
        );
        await act(async () => {
          sharedResourceRuntimeStore.updateData(
            sessionsKey2,
            makeSessionList("session-a", "ep-a2", "inst-1:2", 2),
            "rev-a2-fresh",
          );
        });

        expect(analyzeSessionTabs.activate("analyze-1")).toBe(true);
        expect(analyzeSessionTabs.getTab("analyze-1")?.mode).toBe("empty-session");
        expect(analyzeSessionTabs.getTab("analyze-1")?.analysisState.activeSource).toBeNull();
        expect(capturedKernel!.analysisContext!.get().activeSource).toBeNull();
      } finally {
        await act(async () => root2.unmount());
      }
    } finally {
      dom.restore();
    }
  });
});
