import type { Layout } from "react-resizable-panels";

const PANEL_LAYOUT_TOTAL = 100;

const PANEL_LAYOUT_TOTAL_TOLERANCE = 0.01;

export function makePanelLayoutPersistenceKey(
  autoSaveId: string | undefined,
  panelCount: number | undefined,
  panelIds?: readonly string[],
): string | null {
  if (!autoSaveId) return null;
  if (panelIds && panelIds.length > 0) {
    return `${autoSaveId}:${panelCount ?? panelIds.length}:${panelIds.join("|")}`;
  }
  return `${autoSaveId}:${panelCount ?? "any"}`;
}

export function shouldPersistPanelLayout(
  autoSaveId: string | undefined,
  panelCount: number | undefined,
  restoredKey: string | null,
  panelIds?: readonly string[],
): boolean {
  const key = makePanelLayoutPersistenceKey(autoSaveId, panelCount, panelIds);
  return key !== null && restoredKey === key;
}

export function areExpectedPanelsRegistered(
  currentLayout: Layout | undefined,
  panelCount: number | undefined,
  panelIds?: readonly string[],
): boolean {
  if (!currentLayout) return false;
  const keys = Object.keys(currentLayout);
  if (keys.length === 0) return false;

  if (panelIds && panelIds.length > 0) {
    return (
      keys.length === panelIds.length &&
      panelIds.every(
        (id) =>
          typeof currentLayout[id] === "number" &&
          Number.isFinite(currentLayout[id]),
      )
    );
  }

  if (
    typeof panelCount === "number" &&
    Number.isInteger(panelCount) &&
    panelCount > 0
  ) {
    return keys.length === panelCount;
  }

  return true;
}

export function normalizeStoredPanelLayout(
  storedLayout: unknown,
  panelCount: number | undefined,
): Layout | undefined {
  if (
    !storedLayout ||
    typeof storedLayout !== "object" ||
    Array.isArray(storedLayout)
  ) {
    return undefined;
  }

  const entries = Object.entries(storedLayout);
  if (entries.length === 0) {
    return undefined;
  }

  if (
    typeof panelCount === "number" &&
    Number.isInteger(panelCount) &&
    panelCount > 0 &&
    entries.length !== panelCount
  ) {
    return undefined;
  }

  const layout: Layout = {};
  for (const [panelId, value] of entries) {
    if (typeof value !== "number") {
      return undefined;
    }
    layout[panelId] = value;
  }

  const sizes = Object.values(layout);
  if (sizes.some((value) => !Number.isFinite(value) || value < 0)) {
    return undefined;
  }

  const total = sizes.reduce((sum, value) => sum + value, 0);
  if (Math.abs(total - PANEL_LAYOUT_TOTAL) > PANEL_LAYOUT_TOTAL_TOLERANCE) {
    return undefined;
  }

  return layout;
}

export interface ResolvedStoredPanelLayout {
  layout: Layout;
  migrated: boolean;
}

/**
 * Validates a persisted panel layout and, when all stored entries come from
 * legacy panel IDs (such as pre-split-redesign per-module IDs
 * `viewport-main:analysis-plots` / `viewport-main:viewport-3d` or
 * `viewport-main:primary` / `viewport-main:companion`), remaps their
 * positional percentages onto `targetPanelIds` without discarding the user's
 * saved split ratio.
 */
export function resolveStoredPanelLayoutForPanels(
  storedLayout: unknown,
  panelCount: number | undefined,
  targetPanelIds?: readonly string[],
): ResolvedStoredPanelLayout | undefined {
  const expectedCount =
    panelCount ?? (targetPanelIds && targetPanelIds.length > 0 ? targetPanelIds.length : undefined);
  const normalized = normalizeStoredPanelLayout(storedLayout, expectedCount);
  if (!normalized) {
    return undefined;
  }

  if (!targetPanelIds || targetPanelIds.length === 0) {
    return { layout: normalized, migrated: false };
  }

  const storedKeys = Object.keys(normalized);
  if (storedKeys.length !== targetPanelIds.length) {
    return undefined;
  }

  const exactMatch = targetPanelIds.every(
    (id) => typeof normalized[id] === "number",
  );
  if (exactMatch) {
    return { layout: normalized, migrated: false };
  }

  const values = Object.values(normalized);
  const migratedLayout: Layout = {};
  for (let index = 0; index < targetPanelIds.length; index += 1) {
    migratedLayout[targetPanelIds[index]!] = values[index]!;
  }
  return { layout: migratedLayout, migrated: true };
}
