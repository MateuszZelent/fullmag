"use client";

import type { LiveChartWindowId } from "../liveChartsUiStore";
import type {
  LiveChartSnapKind,
  LiveChartSnapTarget,
} from "./liveChartsSnapLayout";

export interface LiveChartSnapOverlayProps {
  draggingPaneId: LiveChartWindowId | null;
  activeSnap: LiveChartSnapTarget | null;
}

interface GlyphBox {
  x: number;
  y: number;
  w: number;
  h: number;
  hi?: boolean;
}

function glyphBoxesForKind(kind: LiveChartSnapKind): readonly GlyphBox[] {
  switch (kind) {
    case "split-left":
    case "card-left":
      return [
        { x: 2, y: 2, w: 13, h: 18, hi: true },
        { x: 17, y: 2, w: 13, h: 18 },
      ];
    case "split-right":
    case "card-right":
      return [
        { x: 2, y: 2, w: 13, h: 18 },
        { x: 17, y: 2, w: 13, h: 18, hi: true },
      ];
    case "hero-top":
    case "card-top":
      return [
        { x: 2, y: 2, w: 28, h: 8.5, hi: true },
        { x: 2, y: 12.5, w: 13, h: 7.5 },
        { x: 17, y: 12.5, w: 13, h: 7.5 },
      ];
    case "hero-bottom":
    case "card-bottom":
      return [
        { x: 2, y: 2, w: 13, h: 7.5 },
        { x: 17, y: 2, w: 13, h: 7.5 },
        { x: 2, y: 11.5, w: 28, h: 8.5, hi: true },
      ];
    case "fullscreen":
      return [{ x: 2, y: 2, w: 28, h: 18, hi: true }];
    case "corner-tl":
      return [
        { x: 2, y: 2, w: 13, h: 8.5, hi: true },
        { x: 17, y: 2, w: 13, h: 8.5 },
        { x: 2, y: 12, w: 13, h: 8 },
        { x: 17, y: 12, w: 13, h: 8 },
      ];
    case "corner-tr":
      return [
        { x: 2, y: 2, w: 13, h: 8.5 },
        { x: 17, y: 2, w: 13, h: 8.5, hi: true },
        { x: 2, y: 12, w: 13, h: 8 },
        { x: 17, y: 12, w: 13, h: 8 },
      ];
    case "corner-bl":
      return [
        { x: 2, y: 2, w: 13, h: 8.5 },
        { x: 17, y: 2, w: 13, h: 8.5 },
        { x: 2, y: 12, w: 13, h: 8, hi: true },
        { x: 17, y: 12, w: 13, h: 8 },
      ];
    case "corner-br":
      return [
        { x: 2, y: 2, w: 13, h: 8.5 },
        { x: 17, y: 2, w: 13, h: 8.5 },
        { x: 2, y: 12, w: 13, h: 8 },
        { x: 17, y: 12, w: 13, h: 8, hi: true },
      ];
    case "card-swap":
      return [{ x: 2, y: 2, w: 28, h: 18, hi: true }];
  }
}

function SnapLayoutGlyph({ kind }: { kind: LiveChartSnapKind }) {
  const boxes = glyphBoxesForKind(kind);
  return (
    <svg
      aria-hidden="true"
      className="fm-lc-snap-glyph__svg"
      height={22}
      viewBox="0 0 32 22"
      width={32}
    >
      {boxes.map((box, index) => (
        <rect
          key={`${kind}-${index}`}
          fill={box.hi ? "currentColor" : "none"}
          fillOpacity={box.hi ? 0.28 : 0}
          height={box.h}
          rx={2.5}
          stroke="currentColor"
          strokeOpacity={box.hi ? 1 : 0.45}
          strokeWidth={box.hi ? 1.8 : 1.1}
          width={box.w}
          x={box.x}
          y={box.y}
        />
      ))}
      {kind === "card-swap" ? (
        <path
          d="M11 11h10m-3-3 3 3-3 3M14 8l-3 3 3 3"
          fill="none"
          stroke="currentColor"
          strokeLinecap="round"
          strokeLinejoin="round"
          strokeWidth={1.6}
        />
      ) : null}
    </svg>
  );
}

/**
 * macOS Sequoia-style live translucent frosted-glass snap preview and magnetic
 * edge/corner beacons rendered inside `.fm-lc-stage` while dragging a chart pane.
 */
export function LiveChartSnapOverlay({
  activeSnap,
  draggingPaneId,
}: LiveChartSnapOverlayProps) {
  if (draggingPaneId === null) return null;

  const activeKind = activeSnap?.kind ?? null;
  const ghostVisible = activeSnap !== null;
  const ghostTone = activeSnap?.tone ?? "edge";
  const ghostStyle = activeSnap
    ? {
        left: `${Math.round(activeSnap.rect.left)}px`,
        top: `${Math.round(activeSnap.rect.top)}px`,
        width: `${Math.max(40, Math.round(activeSnap.rect.width))}px`,
        height: `${Math.max(40, Math.round(activeSnap.rect.height))}px`,
      }
    : undefined;

  return (
    <>
      <div
        aria-hidden="true"
        className="fm-lc-snap-guides"
        data-testid="live-chart-snap-guides"
      >
        <div className="fm-lc-snap-beacon" data-edge="top">
          <span
            className="fm-lc-snap-chip"
            data-active={activeKind === "hero-top" ? "true" : "false"}
            data-snap-chip="hero-top"
          >
            Top · Hero 2×1
          </span>
          <span
            className="fm-lc-snap-chip"
            data-active={activeKind === "fullscreen" ? "true" : "false"}
            data-snap-chip="fullscreen"
          >
            Fullscreen
          </span>
        </div>

        <div className="fm-lc-snap-beacon" data-edge="left">
          <span
            className="fm-lc-snap-chip"
            data-active={activeKind === "split-left" ? "true" : "false"}
            data-snap-chip="split-left"
          >
            Left 50% Split
          </span>
        </div>

        <div className="fm-lc-snap-beacon" data-edge="right">
          <span
            className="fm-lc-snap-chip"
            data-active={activeKind === "split-right" ? "true" : "false"}
            data-snap-chip="split-right"
          >
            Right 50% Split
          </span>
        </div>

        <div className="fm-lc-snap-beacon" data-edge="bottom">
          <span
            className="fm-lc-snap-chip"
            data-active={activeKind === "hero-bottom" ? "true" : "false"}
            data-snap-chip="hero-bottom"
          >
            Bottom · Wide 2×1
          </span>
        </div>

        <div
          className="fm-lc-snap-corner"
          data-active={activeKind === "corner-tl" ? "true" : "false"}
          data-corner="tl"
          data-snap-chip="corner-tl"
        />
        <div
          className="fm-lc-snap-corner"
          data-active={activeKind === "corner-tr" ? "true" : "false"}
          data-corner="tr"
          data-snap-chip="corner-tr"
        />
        <div
          className="fm-lc-snap-corner"
          data-active={activeKind === "corner-bl" ? "true" : "false"}
          data-corner="bl"
          data-snap-chip="corner-bl"
        />
        <div
          className="fm-lc-snap-corner"
          data-active={activeKind === "corner-br" ? "true" : "false"}
          data-corner="br"
          data-snap-chip="corner-br"
        />
      </div>

      <div
        aria-hidden="true"
        className="fm-lc-snap-ghost"
        data-snap-kind={activeKind ?? ""}
        data-testid="live-chart-snap-ghost"
        data-tone={ghostTone}
        data-visible={ghostVisible ? "true" : "false"}
        style={ghostStyle}
      >
        {activeSnap ? (
          <div className="fm-lc-snap-ghost__pill">
            <span className="fm-lc-snap-glyph">
              <SnapLayoutGlyph kind={activeSnap.kind} />
            </span>
            <div className="fm-lc-snap-ghost__copy">
              <span className="fm-lc-snap-ghost__title">{activeSnap.title}</span>
              <span className="fm-lc-snap-ghost__sub">{activeSnap.subtitle}</span>
            </div>
          </div>
        ) : null}
      </div>
    </>
  );
}
