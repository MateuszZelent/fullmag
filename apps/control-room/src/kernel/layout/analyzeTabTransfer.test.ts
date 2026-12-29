import { afterEach, describe, expect, it, vi } from "vitest";

import { analysisContextStore } from "../analysis/analysisContextStore";
import { analyzeSessionTabs } from "./analyzeSessionTabs";
import { offerAnalyzeTab, requestAnalyzeTab } from "./analyzeTabTransfer";
import { homeView } from "./homeView";

afterEach(() => {
  analyzeSessionTabs.resetForTests();
  analysisContextStore.reset();
  homeView.resetForTests();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("independent Analyze addresses", () => {
  it("never reuses an ordinal in a fresh browser tab", () => {
    const first = analyzeSessionTabs.openNew();
    analyzeSessionTabs.resetForTests();
    const other = analyzeSessionTabs.openNew();
    expect(other.id).not.toBe(first.id);
    expect(other.id).toMatch(/^analyze-[0-9a-f]{32}$/);
  });
});

describe("same-origin Analyze handoff", () => {
  const scope = { base: "http://localhost:3197", pin: null, instance: "self" };
  const signal = () => new AbortController().signal;

  it("copies the requested module, drawers and source without aliasing the original", async () => {
    const source = analyzeSessionTabs.openNew({
      initialAnalysisState: {
        activeModuleId: "analysis.resonance",
        activeSource: { kind: "saved-run", id: "run", label: "Disk", runId: "disk", folderPath: "/data/disk" },
      },
      leftDrawerView: "explorer",
      rightAnalyzeToolActive: true,
    });
    const close = offerAnalyzeTab(source.id, scope, () => source);
    try {
      const received = await requestAnalyzeTab(source.id, scope, signal());
      expect(received).toEqual(source);
      const id = analyzeSessionTabs.importCopy(received!);
      expect(id).not.toBe(source.id);
      expect(analyzeSessionTabs.activate(id!)).toBe(true);
      expect(analyzeSessionTabs.getTab(id)).toEqual({ ...source, id });
      expect(id).not.toContain("disk");
    } finally {
      close();
    }
  });

  it("does not export ordinal IDs or require browser messaging for local refresh", async () => {
    vi.stubGlobal("BroadcastChannel", vi.fn(function () { throw Error("offline"); }));
    await expect(requestAnalyzeTab("analyze-1", scope, signal())).resolves.toBeNull();
    expect(BroadcastChannel).not.toHaveBeenCalled();
    const { id } = analyzeSessionTabs.openNew();
    await expect(requestAnalyzeTab(id, scope, signal())).resolves.toBeNull();
    expect(analyzeSessionTabs.activate(id)).toBe(true);
  });

  it("rejects conflicting responses from duplicated owners, even offline", async () => {
    const tab = analyzeSessionTabs.openNew();
    const offline = { ...scope, instance: null };
    const close = offerAnalyzeTab(tab.id, offline, () => tab);
    const duplicate = offerAnalyzeTab(tab.id, offline, () => ({ ...tab, title: "Different" }));
    try {
      await expect(requestAnalyzeTab(tab.id, offline, signal())).resolves.toBeNull();
      duplicate();
      await expect(requestAnalyzeTab(tab.id, offline, signal())).resolves.toEqual(tab);
    } finally {
      duplicate();
      close();
    }
  });

  it("bounds unanswered requests and releases pending listeners", async () => {
    vi.useFakeTimers();
    const tab = analyzeSessionTabs.openNew({
      initialAnalysisState: {
        activeSource: { kind: "saved-run", id: "data", label: "Local", runId: "run" },
      },
    });
    const close = offerAnalyzeTab(tab.id, scope, () => tab);
    try {
      const abort = new AbortController();
      const cancelled = requestAnalyzeTab(tab.id, scope, abort.signal);
      abort.abort();
      await expect(cancelled).resolves.toBeNull();
      const other = requestAnalyzeTab(tab.id, { ...scope, pin: "other" }, signal());
      const remote = requestAnalyzeTab(tab.id, { ...scope, instance: "restarted" }, signal());
      await vi.advanceTimersByTimeAsync(2000);
      await expect(Promise.all([other, remote])).resolves.toEqual([null, null]);
      expect(vi.getTimerCount()).toBe(0);
    } finally {
      close();
    }
  });

  it("never exports a cross-backend or malformed source", async () => {
    const tab = analyzeSessionTabs.openNew();
    for (const activeSource of [
      { kind: "saved-run", id: "data", label: "Remote", runId: "run", apiBaseUrl: "https://remote.test" },
      { kind: "saved-run", id: "data", label: "Invalid", runId: "run", folderPath: 7 },
    ]) {
      const bad = { ...tab, analysisState: { ...tab.analysisState, activeSource } };
      const close = offerAnalyzeTab(tab.id, scope, () => bad as typeof tab);
      const valid = offerAnalyzeTab(tab.id, scope, () => tab);
      try {
        await expect(requestAnalyzeTab(tab.id, scope, signal())).resolves.toEqual(tab);
      } finally {
        close();
        valid();
      }
    }
  });
});
