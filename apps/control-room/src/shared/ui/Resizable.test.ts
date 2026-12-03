import { describe, expect, it } from "vitest";

import {
  areExpectedPanelsRegistered,
  makePanelLayoutPersistenceKey,
  normalizeStoredPanelLayout,
  resolveStoredPanelLayoutForPanels,
  shouldPersistPanelLayout,
} from "./Resizable.model";

describe("ResizablePanelGroup storage", () => {
  it("rejects a stored one-panel layout map for a two-panel group", () => {
    expect(normalizeStoredPanelLayout({ left: 100 }, 2)).toBeUndefined();
  });

  it("accepts a stored layout only when panel count and total size match", () => {
    expect(
      normalizeStoredPanelLayout({ left: 24, main: 52, right: 24 }, 3),
    ).toEqual({ left: 24, main: 52, right: 24 });
    expect(normalizeStoredPanelLayout({ left: 30, right: 30 }, 2))
      .toBeUndefined();
  });

  it("gates persistence until the current autoSaveId and panelCount have restored", () => {
    const besideKey = makePanelLayoutPersistenceKey(
      "fullmag.viewport-main.split.beside",
      2,
    );
    const belowKey = makePanelLayoutPersistenceKey(
      "fullmag.viewport-main.split.below",
      2,
    );

    expect(besideKey).toBe("fullmag.viewport-main.split.beside:2");
    expect(makePanelLayoutPersistenceKey(undefined, 1)).toBeNull();

    // Before restore completes (e.g. panelCount 1 -> 2 transition), persistence is blocked.
    expect(
      shouldPersistPanelLayout("fullmag.viewport-main.split.beside", 2, null),
    ).toBe(false);
    // Switching beside -> below blocks persistence until below restores.
    expect(
      shouldPersistPanelLayout(
        "fullmag.viewport-main.split.below",
        2,
        besideKey,
      ),
    ).toBe(false);
    // Once restoredKey matches the active autoSaveId:panelCount, persistence is allowed.
    expect(
      shouldPersistPanelLayout(
        "fullmag.viewport-main.split.below",
        2,
        belowKey,
      ),
    ).toBe(true);
  });

  it("migrates legacy per-module and primary/companion panel IDs onto current slot IDs", () => {
    const legacyModuleIds = {
      "viewport-main:analysis-plots": 38,
      "viewport-main:viewport-3d": 62,
    };
    const slotIds = ["viewport-main:slot-0", "viewport-main:slot-1"] as const;

    expect(
      resolveStoredPanelLayoutForPanels(legacyModuleIds, 2, slotIds),
    ).toEqual({
      layout: {
        "viewport-main:slot-0": 38,
        "viewport-main:slot-1": 62,
      },
      migrated: true,
    });

    expect(
      resolveStoredPanelLayoutForPanels(
        { "viewport-main:primary": 30, "viewport-main:companion": 70 },
        2,
        slotIds,
      ),
    ).toEqual({
      layout: {
        "viewport-main:slot-0": 30,
        "viewport-main:slot-1": 70,
      },
      migrated: true,
    });

    // Exact current IDs pass through with migrated: false.
    expect(
      resolveStoredPanelLayoutForPanels(
        { "viewport-main:slot-0": 45, "viewport-main:slot-1": 55 },
        2,
        slotIds,
      ),
    ).toEqual({
      layout: {
        "viewport-main:slot-0": 45,
        "viewport-main:slot-1": 55,
      },
      migrated: false,
    });
  });

  it("requires all expected panels to be registered before restoring", () => {
    const slotIds = ["viewport-main:slot-0", "viewport-main:slot-1"] as const;

    expect(areExpectedPanelsRegistered({}, 2, slotIds)).toBe(false);
    expect(
      areExpectedPanelsRegistered({ "viewport-main:slot-0": 100 }, 2, slotIds),
    ).toBe(false);
    expect(
      areExpectedPanelsRegistered(
        { "viewport-main:slot-0": 50, "viewport-main:slot-1": 50 },
        2,
        slotIds,
      ),
    ).toBe(true);
  });
});
