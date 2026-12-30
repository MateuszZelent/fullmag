import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

import { EventBus } from "@/kernel/events/EventBus";
import type { KernelEventMap } from "@/kernel/events/eventTypes";
import { installSimulationPreparationTestDom } from "@/kernel/layout/simulationPreparationTestDom.test-support";
import { DEFAULT_INSPECTOR, workspaceNavigation } from "@/kernel/layout/workspaceNavigation";
import { WorkspaceContentScopeProvider } from "@/kernel/layout/WorkspaceContentScope";
import { sessionRequestScopeKey } from "@/kernel/resources/sessionResourceIdentity";
import { SelectionController } from "@/kernel/selection/SelectionController";
import type { KernelApi } from "@/kernel/types";

import { buildModelTree } from "./builders/buildModelTree";
import { buildPhysicsFirstResultsTree } from "./builders/resultsExplorerNodes";
import {
  collapseExplorerNodes,
  explorerStore,
  resetExplorerStoreForTests,
  setExplorerActiveTab,
  setExplorerFilterText,
  toggleExplorerNode,
  useExplorerStoreSelector,
} from "./explorerStore";
import { useExplorerNavigation, useExplorerSelectionNavigation } from "./useExplorerNavigation";

const identity = { sessionId: "run", sessionEpoch: "A", requestScopeEpoch: "1" };
const scope = sessionRequestScopeKey(identity);
const model = buildModelTree({
  objects: [{ id: "disk", label: "Renamed disk" }, { id: "film", label: "Other disk" }],
  mechanicalBcs: [{ index: 0, label: "Fixed end", kind: "fixed", badge: "BC" }],
  study: { stages: [
    { index: 0, kind: "run", stageId: "stage-000" },
    { index: 1, kind: "run", stageId: "scene-stage-1" },
    { index: 2, kind: "run", stageId: "initial-relaxation" },
  ] },
});
const history = buildPhysicsFirstResultsTree({ entries: [], resultContextRunId: "archive" });
const geometry = "model:object:disk:geometry";
const boundary = "model:physics:mechanical-bcs:0";

function mount() {
  const dom = installSimulationPreparationTestDom();
  const root = createRoot(dom.document.createElement("div") as unknown as Element);
  const selection = new SelectionController(new EventBus<KernelEventMap>());
  const kernel = {
    api: { getActiveSessionId: () => identity.sessionId, getSessionScopeKey: () => scope },
    selection,
  } as unknown as KernelApi;
  const nav = workspaceNavigation(kernel);
  const publish = vi.spyOn(nav, "publishExplorer");

  function Probe({ ready, revision, confirmed }: { ready: boolean; revision: string; confirmed: boolean }) {
    const activeTab = useExplorerStoreSelector((state) => state.activeTab);
    const route = useExplorerNavigation(kernel, activeTab, confirmed ? identity : null, scope);
    useExplorerSelectionNavigation(route, {
      baseNodes: route.treeTab === "model" ? model : route.treeTab === "results" ? history : [],
      resultContextRunId: route.treeTab === "results" ? "archive" : null,
      resultsRunId: "archive",
      loading: !ready,
      sceneRevision: revision,
      selectedNodeId: selection.get().nodeId,
    });
    return null;
  }

  return {
    selection, nav, publish,
    request(nodeId: string | null, left = "model", revision: string | null = null, selected?: readonly string[]) {
      nav.restore("run", { inspector: DEFAULT_INSPECTOR, explorer: { left, tree: "model", revision }, nodeId, selected });
    },
    async render({ ready = true, confirmed = true, revision = "7", live = true } = {}) {
      await act(async () => root.render(
        <WorkspaceContentScopeProvider scope={live ? "session" : "project"}>
          <Probe ready={ready} confirmed={confirmed} revision={revision} />
        </WorkspaceContentScopeProvider>,
      ));
    },
    async dispose() {
      await act(async () => root.unmount());
      dom.restore();
    },
  };
}

afterEach(() => {
  resetExplorerStoreForTests();
  vi.restoreAllMocks();
});

describe("Explorer address restoration", () => {
  it("restores the filter and unrelated branches before resolving a link, without reopening a collapsed selection", async () => {
    const storage = new Map<string, string>();
    const mountWithStorage = () => {
      const probe = mount();
      Object.defineProperty(window, "sessionStorage", { value: {
        getItem: (key: string) => storage.get(key) ?? null,
        setItem: (key: string, value: string) => storage.set(key, value),
      } });
      return probe;
    };
    const first = mountWithStorage();
    try {
      first.request(geometry);
      await first.render();
      setExplorerFilterText("disk");
      toggleExplorerNode("model", "model:object:film");
      collapseExplorerNodes("model", ["model:object:disk"]);
    } finally {
      await first.dispose();
    }
    resetExplorerStoreForTests();
    const next = mountWithStorage();
    try {
      next.request(geometry);
      await next.render({ ready: false });
      expect(explorerStore.getSnapshot().filterText).toBe("disk");
      expect(explorerStore.getSnapshot().expandedIds.model.has("model:object:film")).toBe(true);
      await next.render();
      expect(next.selection.get().nodeId).toBe(geometry);
      expect(explorerStore.getSnapshot().expandedIds.model.has("model:object:disk")).toBe(false);
      await act(async () => next.request("model:object:disk:material"));
      await next.render();
      expect(explorerStore.getSnapshot().expandedIds.model.has("model:object:disk")).toBe(true);
    } finally {
      await next.dispose();
    }
  });

  it("waits for the confirmed live model, restores the exact node under a filter and reveals its path", async () => {
    const probe = mount();
    try {
      setExplorerFilterText("unrelated");
      collapseExplorerNodes("model", ["model:objects", "model:object:disk"]);
      probe.request(geometry);
      await probe.render({ live: false });
      await probe.render({ confirmed: false });
      await probe.render({ ready: false });
      expect(probe.selection.get().nodeId).toBeNull();
      expect(probe.publish).not.toHaveBeenCalled();
      await probe.render();
      expect(probe.selection.get()).toMatchObject({
        nodeId: geometry, objectId: "disk", ref: { type: "scene-object", kind: "object.geometry" },
      });
      const state = explorerStore.getSnapshot();
      expect(state.keyboardRow).toBe(geometry);
      expect(state.filterText).toBe("unrelated");
      expect([...state.expandedIds.model]).toEqual(expect.arrayContaining(["model:objects", "model:object:disk"]));
      expect(probe.nav.getSnapshot().restore).toBeNull();
    } finally { await probe.dispose(); }
  });

  it("keeps the selection's source tree while switching the left panel, without rebinding a positional ID", async () => {
    const probe = mount();
    try {
      setExplorerActiveTab("results");
      probe.request(boundary, "helper", "7");
      await probe.render();
      expect(probe.selection.get().nodeId).toBe(boundary);
      expect(explorerStore.getSnapshot().activeTab).toBe("helper");
      await probe.render({ revision: "8" });
      await act(async () => setExplorerActiveTab("resources"));
      expect(probe.publish).toHaveBeenLastCalledWith({ left: "resources", tree: "model", revision: "7" });
    } finally { await probe.dispose(); }
  });

  it.each([[boundary, null], [boundary, "6"], ["model:object:missing", null], [null, null]] as const)(
    "clears a missing or obsolete selection (%s, revision %s) only after loading",
    async (nodeId, revision) => {
      const probe = mount();
      try {
        probe.selection.set({ nodeId: geometry }, "explorer");
        probe.request(nodeId, "model", revision);
        await probe.render({ ready: false });
        if (nodeId) expect(probe.selection.get().nodeId).toBe(geometry);
        await probe.render();
        expect(probe.selection.get().nodeId).toBeNull();
        expect(probe.nav.getSnapshot().restore).toBeNull();
      } finally { await probe.dispose(); }
    },
  );

  it("guards generated stage indices while leaving stable authored IDs revision-independent", async () => {
    const probe = mount();
    const prefix = "model:study:stages:stage:";
    try {
      probe.request(prefix + "stage-000", "model", "7");
      await probe.render();
      expect(probe.selection.get().nodeId).toBe(prefix + "stage-000");
      await act(async () => probe.request(prefix + "stage-000", "model", "6"));
      expect(probe.selection.get().nodeId).toBeNull();
      await act(async () => probe.request(prefix + "scene-stage-1"));
      expect(probe.selection.get().nodeId).toBeNull();
      await act(async () => probe.request(prefix + "initial-relaxation"));
      expect(probe.selection.get().nodeId).toBe(prefix + "initial-relaxation");
    } finally { await probe.dispose(); }
  });

  it("preserves the ordered multi-selection only when every requested live object exists", async () => {
    const probe = mount();
    try {
      probe.request(geometry, "model", null, ["film", "disk"]);
      await probe.render();
      expect(probe.selection.get()).toMatchObject({ objectId: "disk", selectedObjectIds: ["film", "disk"] });
      await act(async () => probe.request(geometry, "model", null, ["deleted", "disk"]));
      expect(probe.selection.get().nodeId).toBeNull();
    } finally { await probe.dispose(); }
  });

  it("falls back to the exact surviving object root if only its child disappeared", async () => {
    const probe = mount();
    try {
      probe.request("model:object:disk:absorbing-boundary");
      await probe.render();
      expect(probe.selection.get()).toMatchObject({ nodeId: "model:object:disk", label: "Renamed disk" });
    } finally { await probe.dispose(); }
  });

  it("requires the result tree to belong to the requested run", async () => {
    const probe = mount();
    try {
      const restore = (run: string) => probe.nav.restore("run", {
        inspector: DEFAULT_INSPECTOR, explorer: { left: "results", tree: "results", revision: null, run },
        nodeId: "results:run:archive",
      });
      restore("archive");
      await probe.render();
      expect(probe.selection.get().nodeId).toBe("results:run:archive");
      await act(async () => restore("new-run"));
      expect(probe.selection.get().nodeId).toBeNull();
    } finally { await probe.dispose(); }
  });

  it("lets a later selection or tab change supersede a slow restore", async () => {
    const probe = mount();
    try {
      probe.request(geometry);
      await probe.render({ ready: false });
      await act(async () => probe.selection.set({ nodeId: "model:universe" }, "explorer"));
      expect(probe.nav.getSnapshot().restore).toBeNull();
      await act(async () => probe.request(geometry));
      await act(async () => setExplorerActiveTab("jobs"));
      await probe.render();
      expect(probe.selection.get().nodeId).toBe("model:universe");
      expect(explorerStore.getSnapshot().activeTab).toBe("jobs");
      expect(probe.nav.getSnapshot().restore).toBeNull();
    } finally { await probe.dispose(); }
  });
});
