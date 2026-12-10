import type {
  LiveChartPaneKey,
  LiveChartWindowId,
  LiveChartsGridCols,
  LiveChartsUiState,
} from "../liveChartsUiStore";

export type LiveChartSnapKind =
  | "corner-tl"
  | "corner-tr"
  | "corner-bl"
  | "corner-br"
  | "hero-top"
  | "fullscreen"
  | "split-left"
  | "split-right"
  | "hero-bottom"
  | "card-left"
  | "card-right"
  | "card-top"
  | "card-bottom"
  | "card-swap";

export type LiveChartSnapTone = "edge" | "card";

export interface LiveChartSnapRect {
  left: number;
  top: number;
  width: number;
  height: number;
}

export interface LiveChartSnapCardRect {
  paneId: LiveChartWindowId;
  label?: string;
  title?: string;
  rect: LiveChartSnapRect;
}

export interface LiveChartSnapPlacement {
  kind: LiveChartSnapKind;
  targetId?: LiveChartWindowId;
}

export interface LiveChartSnapTarget extends LiveChartSnapPlacement {
  tone: LiveChartSnapTone;
  rect: LiveChartSnapRect;
  title: string;
  subtitle: string;
}

export interface ComputeLiveChartSnapTargetInput {
  clientX: number;
  clientY: number;
  stageRect: LiveChartSnapRect;
  cardRects: readonly LiveChartSnapCardRect[];
  draggingPaneId: LiveChartWindowId;
  layout?: LiveChartSnapGeometry & { state: LiveChartsUiState };
}

export interface LiveChartSnapGeometry {
  stacked: boolean;
  availableWindows: readonly LiveChartWindowId[];
}

const BUILTIN_PANE_KEY_SET: ReadonlySet<string> = new Set<LiveChartPaneKey>([
  "mag",
  "energy",
  "conv",
  "dt",
  "hysteresis",
  "fmr",
]);

const CORNER_SLOT_MAP: Readonly<Record<string, number>> = {
  "corner-tl": 0,
  "corner-tr": 1,
  "corner-bl": 2,
  "corner-br": 3,
};

function isBuiltinPaneKey(id: LiveChartWindowId): id is LiveChartPaneKey {
  return BUILTIN_PANE_KEY_SET.has(id);
}

/**
 * Pure macOS Sequoia-style window tiling hit-test engine.
 * Priority order:
 * 1. Outer 4 corners (2x2 quarter tiling)
 * 2. Outer stage edges (top hero / fullscreen, left/right 50% split, bottom wide 2x1)
 * 3. Relative docking over another visible chart card (left/right/top/bottom/swap)
 */
export function computeLiveChartSnapTarget(input: ComputeLiveChartSnapTargetInput): LiveChartSnapTarget | null {
  const snap = hitTest(input);
  const layout = input.layout;
  if (!snap || !layout) return snap;
  return canApplyLiveChartSnapPlacement(layout.state, input.draggingPaneId, snap, layout) ? snap : null;
}

export function canApplyLiveChartSnapPlacement(
  state: LiveChartsUiState,
  paneId: LiveChartWindowId,
  snap: LiveChartSnapPlacement,
  geometry: LiveChartSnapGeometry | null,
): boolean {
  if (!geometry || !geometry.availableWindows.includes(paneId) || !state.paneOrder.includes(paneId)) return false;
  const available = new Set(geometry.availableWindows);
  if (snap.kind.startsWith("card-")) {
    if (!snap.targetId || snap.targetId === paneId || !available.has(snap.targetId) || !state.paneOrder.includes(snap.targetId)) {
      return false;
    }
  }
  if (snap.kind === "split-left" || snap.kind === "split-right") {
    return !geometry.stacked && available.size >= 2;
  }
  if (snap.kind === "fullscreen" || snap.kind === "hero-top" ||
      snap.kind === "hero-bottom" || snap.kind === "card-swap") return true;

  // Project the same visible order/spans used by the grid, including its responsive collapse.
  const next = applyLiveChartSnapToState(state, paneId, snap);
  const columns = geometry.stacked ? 1 : next.gridCols;
  const positions = new Map<LiveChartWindowId, { row: number; column: number; width: number }>();
  let slot = 0;
  for (const id of next.visiblePaneIds) {
    if (!available.has(id)) continue;
    const width = Math.min(next.paneSpans[id] ?? 1, columns);
    const space = columns - (slot % columns);
    if (space < width) slot += space;
    positions.set(id, { row: Math.floor(slot / columns), column: slot % columns, width });
    slot += width;
  }
  const from = positions.get(paneId);
  if (!from) return false;
  const corner = CORNER_SLOT_MAP[snap.kind];
  if (corner !== undefined) {
    return columns === 2 && positions.size >= 3 && positions.size <= 4
      && from.row * columns + from.column === corner;
  }
  const to = snap.targetId && positions.get(snap.targetId);
  if (!to) return false;
  if (snap.kind === "card-left" || snap.kind === "card-right") {
    const [left, right] = snap.kind === "card-left" ? [from, to] : [to, from];
    return left.row === right.row && left.column + left.width === right.column;
  }
  const [above, below] = snap.kind === "card-top" ? [from, to] : [to, from];
  const overlap = above.column < below.column + below.width && below.column < above.column + above.width;
  return above.row + 1 === below.row && overlap;
}

function hitTest({
  clientX,
  clientY,
  stageRect,
  cardRects,
  draggingPaneId,
}: ComputeLiveChartSnapTargetInput): LiveChartSnapTarget | null {
  const width = stageRect.width;
  const height = stageRect.height;
  if (!Number.isFinite(width) || !Number.isFinite(height) || width <= 0 || height <= 0) {
    return null;
  }

  const x = clientX - stageRect.left;
  const y = clientY - stageRect.top;
  if (x < -12 || y < -12 || x > width + 12 || y > height + 12) {
    return null;
  }

  const pad = 6;
  const gap = 10;
  const pxL = Math.max(0, x);
  const pxR = Math.max(0, width - x);
  const pxT = Math.max(0, y);
  const pxB = Math.max(0, height - y);

  const cornerX = Math.min(76, Math.max(46, width * 0.085));
  const cornerY = Math.min(68, Math.max(44, height * 0.12));
  const edgeX = Math.min(68, Math.max(42, width * 0.08));
  const edgeY = Math.min(54, Math.max(38, height * 0.1));

  const fullW = Math.max(40, width - pad * 2);
  const fullH = Math.max(40, height - pad * 2);
  const halfW = Math.max(40, (width - pad * 2 - gap) / 2);
  const halfH = Math.max(40, (height - pad * 2 - gap) / 2);

  // 1. Four-corner quarter tiling (2x2)
  if (pxL < cornerX && pxT < cornerY) {
    return {
      kind: "corner-tl",
      tone: "edge",
      rect: { left: pad, top: pad, width: halfW, height: halfH },
      title: "Quarter: Top Left",
      subtitle: "2×2 grid · Slot 1",
    };
  }
  if (pxR < cornerX && pxT < cornerY) {
    return {
      kind: "corner-tr",
      tone: "edge",
      rect: { left: pad + halfW + gap, top: pad, width: halfW, height: halfH },
      title: "Quarter: Top Right",
      subtitle: "2×2 grid · Slot 2",
    };
  }
  if (pxL < cornerX && pxB < cornerY) {
    return {
      kind: "corner-bl",
      tone: "edge",
      rect: { left: pad, top: pad + halfH + gap, width: halfW, height: halfH },
      title: "Quarter: Bottom Left",
      subtitle: "2×2 grid · Slot 3",
    };
  }
  if (pxR < cornerX && pxB < cornerY) {
    return {
      kind: "corner-br",
      tone: "edge",
      rect: {
        left: pad + halfW + gap,
        top: pad + halfH + gap,
        width: halfW,
        height: halfH,
      },
      title: "Quarter: Bottom Right",
      subtitle: "2×2 grid · Slot 4",
    };
  }

  // 2. Outer stage edges (Top Hero / Fullscreen, Left/Right 50% Split, Bottom Hero)
  if (pxT < edgeY) {
    if (x / width >= 0.54) {
      return {
        kind: "fullscreen",
        tone: "edge",
        rect: { left: pad, top: pad, width: fullW, height: fullH },
        title: "Fullscreen (Maximize)",
        subtitle: "Focus on a single chart window",
      };
    }
    return {
      kind: "hero-top",
      tone: "edge",
      rect: { left: pad, top: pad, width: fullW, height: halfH },
      title: "Pin to Top · Hero 2×1",
      subtitle: "Full width above remaining windows",
    };
  }
  if (pxL < edgeX) {
    return {
      kind: "split-left",
      tone: "edge",
      rect: { left: pad, top: pad, width: halfW, height: fullH },
      title: "Split Screen · Left 50%",
      subtitle: "Full height on left, remaining stacked right",
    };
  }
  if (pxR < edgeX) {
    return {
      kind: "split-right",
      tone: "edge",
      rect: { left: pad + halfW + gap, top: pad, width: halfW, height: fullH },
      title: "Split Screen · Right 50%",
      subtitle: "Full height on right, remaining stacked left",
    };
  }
  if (pxB < edgeY) {
    return {
      kind: "hero-bottom",
      tone: "edge",
      rect: { left: pad, top: pad + halfH + gap, width: fullW, height: halfH },
      title: "Pin to Bottom · Wide 2×1",
      subtitle: "Full width below remaining windows",
    };
  }

  // 3. Relative docking over another visible chart card
  for (const card of cardRects) {
    if (card.paneId === draggingPaneId) continue;
    const cr = card.rect;
    const crRight = cr.left + cr.width;
    const crBottom = cr.top + cr.height;
    if (
      clientX >= cr.left &&
      clientX <= crRight &&
      clientY >= cr.top &&
      clientY <= crBottom
    ) {
      const code = card.label ?? card.title ?? card.paneId;
      const rawL = cr.left - stageRect.left;
      const rawT = cr.top - stageRect.top;
      const clampedL = Math.max(4, rawL);
      const clampedT = Math.max(4, rawT);
      const clampedW = Math.max(48, Math.min(width - 4, rawL + cr.width) - clampedL);
      const clampedH = Math.max(48, Math.min(height - 4, rawT + cr.height) - clampedT);
      const nx = (clientX - cr.left) / Math.max(1, cr.width);
      const ny = (clientY - cr.top) / Math.max(1, cr.height);

      if (nx < 0.25) {
        return {
          kind: "card-left",
          tone: "card",
          targetId: card.paneId,
          rect: { left: clampedL, top: clampedT, width: clampedW * 0.48, height: clampedH },
          title: `Dock Left of ${code}`,
          subtitle: "Side-by-side grid placement",
        };
      }
      if (nx > 0.75) {
        return {
          kind: "card-right",
          tone: "card",
          targetId: card.paneId,
          rect: {
            left: clampedL + clampedW * 0.52,
            top: clampedT,
            width: clampedW * 0.48,
            height: clampedH,
          },
          title: `Dock Right of ${code}`,
          subtitle: "Side-by-side grid placement",
        };
      }
      if (ny < 0.24) {
        return {
          kind: "card-top",
          tone: "card",
          targetId: card.paneId,
          rect: { left: clampedL, top: clampedT, width: clampedW, height: clampedH * 0.48 },
          title: `Insert Above ${code}`,
          subtitle: "Place window directly above",
        };
      }
      if (ny > 0.76) {
        return {
          kind: "card-bottom",
          tone: "card",
          targetId: card.paneId,
          rect: {
            left: clampedL,
            top: clampedT + clampedH * 0.52,
            width: clampedW,
            height: clampedH * 0.48,
          },
          title: `Insert Below ${code}`,
          subtitle: "Place window directly below",
        };
      }
      return {
        kind: "card-swap",
        tone: "card",
        targetId: card.paneId,
        rect: { left: clampedL, top: clampedT, width: clampedW, height: clampedH },
        title: `Swap with ${code}`,
        subtitle: card.title ?? "Swap window positions",
      };
    }
  }

  return null;
}

function ensureVisibleOrder(
  paneOrder: readonly LiveChartWindowId[],
  visiblePaneIds: readonly LiveChartWindowId[],
  includeId: LiveChartWindowId,
): readonly LiveChartWindowId[] {
  const visibleSet = new Set(visiblePaneIds);
  visibleSet.add(includeId);
  return paneOrder.filter((id) => visibleSet.has(id));
}

/**
 * Pure state reducer committing a macOS Sequoia snap-tiling target onto LiveChartsUiState.
 */
export function applyLiveChartSnapToState(
  state: LiveChartsUiState,
  draggedId: LiveChartWindowId,
  snap: LiveChartSnapPlacement | null,
): LiveChartsUiState {
  if (!snap) return state;
  const fromIdx = state.paneOrder.indexOf(draggedId);
  if (fromIdx < 0) return state;

  const baseVisible = ensureVisibleOrder(state.paneOrder, state.visiblePaneIds, draggedId);

  if (snap.kind === "fullscreen") {
    return {
      ...state,
      viewTab: "overview",
      selectedPaneId: draggedId,
      focusedWindowId: draggedId,
      focusedPaneId: isBuiltinPaneKey(draggedId) ? draggedId : null,
      visiblePaneIds: baseVisible,
    };
  }

  if (snap.kind === "split-left" || snap.kind === "split-right") {
    let nextVisible = baseVisible;
    if (nextVisible.length < 2 && state.paneOrder.length >= 2) {
      const visibleSet = new Set(nextVisible);
      for (const candidate of state.paneOrder) {
        visibleSet.add(candidate);
        if (visibleSet.size >= 2) break;
      }
      nextVisible = state.paneOrder.filter((id) => visibleSet.has(id));
    }
    return {
      ...state,
      viewTab: "overview",
      layoutMode: snap.kind,
      splitPrimaryPaneId: draggedId,
      selectedPaneId: draggedId,
      focusedPaneId: null,
      focusedWindowId: null,
      paneSpans: {},
      visiblePaneIds: nextVisible,
    };
  }

  if (snap.kind === "hero-top") {
    const nextOrder = [
      draggedId,
      ...state.paneOrder.filter((id) => id !== draggedId),
    ];
    return {
      ...state,
      viewTab: "overview",
      layoutMode: "grid",
      gridCols: 2,
      splitPrimaryPaneId: null,
      selectedPaneId: draggedId,
      focusedPaneId: null,
      focusedWindowId: null,
      paneOrder: nextOrder,
      paneSpans: { [draggedId]: 2 },
      visiblePaneIds: ensureVisibleOrder(nextOrder, baseVisible, draggedId),
    };
  }

  if (snap.kind === "hero-bottom") {
    const nextOrder = [
      ...state.paneOrder.filter((id) => id !== draggedId),
      draggedId,
    ];
    return {
      ...state,
      viewTab: "overview",
      layoutMode: "grid",
      gridCols: 2,
      splitPrimaryPaneId: null,
      selectedPaneId: draggedId,
      focusedPaneId: null,
      focusedWindowId: null,
      paneOrder: nextOrder,
      paneSpans: { [draggedId]: 2 },
      visiblePaneIds: ensureVisibleOrder(nextOrder, baseVisible, draggedId),
    };
  }

  if (snap.kind in CORNER_SLOT_MAP) {
    const desiredVisibleSlot = CORNER_SLOT_MAP[snap.kind] ?? 0;
    const remaining = state.paneOrder.filter((id) => id !== draggedId);
    const visibleSet = new Set(baseVisible);
    const visibleOthers = remaining.filter((id) => visibleSet.has(id));
    const nextOrder = [...remaining];

    if (desiredVisibleSlot >= visibleOthers.length) {
      nextOrder.push(draggedId);
    } else {
      const anchorId = visibleOthers[desiredVisibleSlot]!;
      const anchorIdx = nextOrder.indexOf(anchorId);
      nextOrder.splice(anchorIdx >= 0 ? anchorIdx : nextOrder.length, 0, draggedId);
    }

    return {
      ...state,
      viewTab: "overview",
      layoutMode: "grid",
      gridCols: 2,
      splitPrimaryPaneId: null,
      selectedPaneId: draggedId,
      focusedPaneId: null,
      focusedWindowId: null,
      paneOrder: nextOrder,
      paneSpans: {},
      visiblePaneIds: ensureVisibleOrder(nextOrder, baseVisible, draggedId),
    };
  }

  const targetId = snap.targetId;
  if (!targetId || targetId === draggedId) return state;
  const targetIdx = state.paneOrder.indexOf(targetId);
  if (targetIdx < 0) return state;

  if (snap.kind === "card-swap") {
    const nextOrder = [...state.paneOrder];
    nextOrder[fromIdx] = targetId;
    nextOrder[targetIdx] = draggedId;

    const currentSpan = (id: LiveChartWindowId) =>
      state.paneSpans[id] ?? (state.layoutMode === "hero" && id === "mag" ? 2 : 1);
    const draggedSpan = currentSpan(draggedId);
    const targetSpan = currentSpan(targetId);
    const nextSpans: Record<string, 1 | 2> = { ...state.paneSpans };
    nextSpans[draggedId] = targetSpan;
    nextSpans[targetId] = draggedSpan;

    let nextSplitPrimary = state.splitPrimaryPaneId;
    if (state.splitPrimaryPaneId === targetId) nextSplitPrimary = draggedId;
    else if (state.splitPrimaryPaneId === draggedId) nextSplitPrimary = targetId;

    return {
      ...state,
      viewTab: "overview",
      selectedPaneId: draggedId,
      focusedPaneId: null,
      focusedWindowId: null,
      paneOrder: nextOrder,
      paneSpans: nextSpans,
      splitPrimaryPaneId: nextSplitPrimary,
      visiblePaneIds: ensureVisibleOrder(nextOrder, baseVisible, draggedId),
    };
  }

  // card-left | card-right | card-top | card-bottom
  const nextGridCols: LiveChartsGridCols =
    (snap.kind === "card-left" || snap.kind === "card-right") && state.gridCols === 1
      ? 2
      : state.gridCols;

  const nextSpans: Record<string, 1 | 2> = { ...state.paneSpans };
  if (snap.kind === "card-left" || snap.kind === "card-right") {
    nextSpans[draggedId] = 1;
    nextSpans[targetId] = 1;
  }

  const remaining = state.paneOrder.filter((id) => id !== draggedId);
  const newTargetIdx = remaining.indexOf(targetId);
  const insertAt =
    snap.kind === "card-right" || snap.kind === "card-bottom"
      ? newTargetIdx + 1
      : newTargetIdx;
  const nextOrder = [...remaining];
  nextOrder.splice(insertAt, 0, draggedId);

  return {
    ...state,
    viewTab: "overview",
    layoutMode: "grid",
    gridCols: nextGridCols,
    splitPrimaryPaneId: null,
    selectedPaneId: draggedId,
    focusedPaneId: null,
    focusedWindowId: null,
    paneOrder: nextOrder,
    paneSpans: nextSpans,
    visiblePaneIds: ensureVisibleOrder(nextOrder, baseVisible, draggedId),
  };
}
