import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import {
  createAnalysisContextStore,
  DEFAULT_ANALYTIC_ONLY_NOTICE_MESSAGE,
  MAX_PINNED_COMPARE_SOURCES,
  useAnalysisContextSelector,
} from "./analysisContextStore";
import type { ActiveResultFieldRef, AnalysisSource } from "./analysisContextTypes";

const makeSavedRun = (index: number): AnalysisSource => ({
  kind: "saved-run",
  id: `saved-run:run-${index}`,
  runId: `run-${index}`,
  folderPath: `/data/runs/run-${index}`,
  label: `Run ${index}`,
  discretization: "fem",
});

const makeFieldRef = (id: string, sourceId: string): ActiveResultFieldRef => ({
  id,
  sourceId,
  sourceKind: "eigen-mode",
  discretization: "fem",
  label: `Mode ${id}`,
  runId: "run-1",
  quantityId: "m",
  representation: "amplitude",
  showNodes: true,
  showArrows: false,
  plane: "xy",
  sliceFraction: 0.5,
});

describe("AnalysisContextStore", () => {
  it("defaults analyticOverlayEnabled to false (Spec 36 §6 — zero auto analytical overlays) and starts on analysis.runs", () => {
    const store = createAnalysisContextStore();
    const state = store.get();
    expect(state.activeModuleId).toBe("analysis.runs");
    expect(state.viewSurface).toBe("charts");
    expect(state.splitMode).toBe("solo");
    expect(state.analyticOverlayEnabled).toBe(false);
    expect(state.analyticOnlyNotice).toBe(false);
    expect(state.pinnedCompareSources).toEqual([]);
  });

  it("pins up to 4 compare sources, deduplicates by id, and rejects a 5th source", () => {
    const store = createAnalysisContextStore();
    for (let i = 1; i <= MAX_PINNED_COMPARE_SOURCES; i++) {
      expect(store.pinCompareSource(makeSavedRun(i))).toBe(true);
    }
    expect(store.get().pinnedCompareSources).toHaveLength(4);

    // Re-pinning an existing id updates in place without exceeding cap
    expect(store.pinCompareSource({ ...makeSavedRun(2), label: "Run 2 Updated" })).toBe(true);
    expect(store.get().pinnedCompareSources).toHaveLength(4);
    expect(store.get().pinnedCompareSources[1]?.label).toBe("Run 2 Updated");

    // 5th distinct source is rejected cleanly
    expect(store.pinCompareSource(makeSavedRun(5))).toBe(false);
    expect(store.get().pinnedCompareSources).toHaveLength(4);

    store.unpinCompareSource("saved-run:run-2");
    expect(store.get().pinnedCompareSources).toHaveLength(3);
    expect(store.pinCompareSource(makeSavedRun(5))).toBe(true);
    expect(store.get().pinnedCompareSources).toHaveLength(4);
  });

  it("updates primary/secondary field refs, analyticOnlyNotice, and clears stale fields when activeSource changes", () => {
    const store = createAnalysisContextStore();
    const run1 = makeSavedRun(1);
    const run2 = makeSavedRun(2);
    store.setActiveSource(run1);

    store.setAnalyticOnlyNotice(true);
    expect(store.get().analyticOnlyNotice).toBe(true);
    expect(store.get().analyticOnlyNoticeMessage).toBe(DEFAULT_ANALYTIC_ONLY_NOTICE_MESSAGE);
    expect(store.get().activeResultFieldRef).toBeNull();

    // Setting a simulated field ref automatically clears analyticOnlyNotice
    const fA = makeFieldRef("mode-1", run1.id);
    const fB = makeFieldRef("mode-2", run1.id);
    store.setComparisonFieldRefs(fA, fB, { activateCompareAB: true });
    expect(store.get().activeResultFieldRef?.id).toBe("mode-1");
    expect(store.get().secondaryResultFieldRef?.id).toBe("mode-2");
    expect(store.get().splitMode).toBe("compare-ab");
    expect(store.get().analyticOnlyNotice).toBe(false);

    // Changing to a different source clears stale field refs & derived dataset id
    store.setActiveDerivedDatasetId("derived:abc");
    store.setActiveSource(run2);
    expect(store.get().activeSource?.id).toBe(run2.id);
    expect(store.get().activeResultFieldRef).toBeNull();
    expect(store.get().secondaryResultFieldRef).toBeNull();
    expect(store.get().activeDerivedDatasetId).toBeNull();
  });

  it("preserves per-module activeRightToolIdByModule across activeModuleId switches", () => {
    const store = createAnalysisContextStore();
    store.setActiveModuleId("analysis.dispersion");
    store.setActiveRightToolId("analysis.dispersion", "ifc-caustics");

    store.setActiveModuleId("analysis.resonance");
    store.setActiveRightToolId("analysis.resonance", "antenna");

    store.setActiveModuleId("analysis.eigensolve");
    store.setActiveRightToolId("analysis.eigensolve", "overlap-ab");

    store.setActiveModuleId("analysis.dispersion");
    expect(store.getActiveRightToolId("analysis.dispersion")).toBe("ifc-caustics");
    expect(store.getActiveRightToolId("analysis.resonance")).toBe("antenna");
    expect(store.getActiveRightToolId("analysis.eigensolve")).toBe("overlap-ab");
  });

  it("notifies subscribers once on atomic applyOpenTarget and supports useAnalysisContextSelector", () => {
    const store = createAnalysisContextStore();
    const listener = vi.fn();
    const unsub = store.subscribe(listener);

    store.applyOpenTarget({
      source: makeSavedRun(1),
      moduleId: "analysis.dispersion",
      derivedDatasetId: "derived:dsf3d",
      viewSurface: "charts",
      splitMode: "split-2d",
      rightToolId: "dispersion-ks",
      focus: { frequencyHz: 14.5e9 },
    });

    expect(listener).toHaveBeenCalledTimes(1);
    expect(store.get().activeModuleId).toBe("analysis.dispersion");
    expect(store.get().activeDerivedDatasetId).toBe("derived:dsf3d");
    expect(store.get().splitMode).toBe("split-2d");
    expect(store.get().focus?.frequencyHz).toBe(14.5e9);
    expect(store.getActiveRightToolId("analysis.dispersion")).toBe("dispersion-ks");

    let selected: string | null = null;
    function Probe() {
      selected = useAnalysisContextSelector((s) => s.activeModuleId, { store });
      return createElement("span", null, selected);
    }
    const html = renderToStaticMarkup(createElement(Probe));
    expect(selected).toBe("analysis.dispersion");
    expect(html).toContain("analysis.dispersion");

    unsub();
  });
});
