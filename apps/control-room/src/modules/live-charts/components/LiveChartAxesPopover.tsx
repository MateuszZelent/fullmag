"use client";

import { SlidersHorizontal } from "lucide-react";
import { useState } from "react";

import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import { Popover, PopoverContent, PopoverTrigger } from "@/shared/ui/Popover";

import {
  liveChartsUiStore,
  useLiveChartsUiSelector,
  type LiveChartPaneKey,
} from "../liveChartsUiStore";

export interface LiveChartAxesPopoverProps {
  paneKey: LiveChartPaneKey;
  paneTitle: string;
  allowTwinY: boolean;
  defaultRightKeys?: readonly string[];
  xAxisId: string;
  xDomain: readonly [number, number] | null;
  xExtent: readonly [number, number] | null;
  y1CurrentBounds: readonly [number, number] | null;
  y2CurrentBounds: readonly [number, number] | null;
  onApplyXRange?: (fromSI: number, toSI: number) => void;
  onResetXRange?: () => void;
}

function formatInputNum(value: number | null | undefined): string {
  if (typeof value !== "number" || !Number.isFinite(value)) return "";
  return Number(value.toPrecision(5)).toString();
}

/**
 * Compact `Axes` popover for exact numeric X / Y1 / Y2 min/max entry,
 * Auto resets, and Twin Y toggle.
 */
export function LiveChartAxesPopover({
  allowTwinY,
  defaultRightKeys = [],
  onApplyXRange,
  onResetXRange,
  paneKey,
  paneTitle,
  xAxisId,
  xDomain,
  xExtent,
  y1CurrentBounds,
  y2CurrentBounds,
}: LiveChartAxesPopoverProps) {
  const [open, setOpen] = useState(false);
  const paneUi = useLiveChartsUiSelector((state) => state.panes[paneKey]);

  const [xMinDraft, setXMinDraft] = useState("");
  const [xMaxDraft, setXMaxDraft] = useState("");
  const [y1MinDraft, setY1MinDraft] = useState("");
  const [y1MaxDraft, setY1MaxDraft] = useState("");
  const [y2MinDraft, setY2MinDraft] = useState("");
  const [y2MaxDraft, setY2MaxDraft] = useState("");

  const syncDraftsFromCurrent = () => {
    const curX = xDomain ?? xExtent;
    const curY1 = paneUi.y1Domain ?? y1CurrentBounds;
    const curY2 = paneUi.y2Domain ?? y2CurrentBounds;
    setXMinDraft(formatInputNum(curX?.[0]));
    setXMaxDraft(formatInputNum(curX?.[1]));
    setY1MinDraft(formatInputNum(curY1?.[0]));
    setY1MaxDraft(formatInputNum(curY1?.[1]));
    setY2MinDraft(formatInputNum(curY2?.[0]));
    setY2MaxDraft(formatInputNum(curY2?.[1]));
  };

  const handleOpenChange = (nextOpen: boolean) => {
    if (nextOpen) syncDraftsFromCurrent();
    setOpen(nextOpen);
  };

  const handleApply = () => {
    const nx0 = Number(xMinDraft);
    const nx1 = Number(xMaxDraft);
    if (
      xMinDraft.trim() !== "" &&
      xMaxDraft.trim() !== "" &&
      Number.isFinite(nx0) &&
      Number.isFinite(nx1) &&
      nx1 > nx0
    ) {
      onApplyXRange?.(nx0, nx1);
    }

    const ny1Min = Number(y1MinDraft);
    const ny1Max = Number(y1MaxDraft);
    if (
      y1MinDraft.trim() !== "" &&
      y1MaxDraft.trim() !== "" &&
      Number.isFinite(ny1Min) &&
      Number.isFinite(ny1Max) &&
      ny1Max > ny1Min
    ) {
      liveChartsUiStore.updatePane(paneKey, () => ({
        y1Auto: false,
        y1Domain: [ny1Min, ny1Max],
      }));
    }

    if (allowTwinY && paneUi.twinY) {
      const ny2Min = Number(y2MinDraft);
      const ny2Max = Number(y2MaxDraft);
      if (
        y2MinDraft.trim() !== "" &&
        y2MaxDraft.trim() !== "" &&
        Number.isFinite(ny2Min) &&
        Number.isFinite(ny2Max) &&
        ny2Max > ny2Min
      ) {
        liveChartsUiStore.updatePane(paneKey, () => ({
          y2Auto: false,
          y2Domain: [ny2Min, ny2Max],
        }));
      }
    }
    setOpen(false);
  };

  const xLabel = xAxisId === "t" || xAxisId === "time" ? "s" : xAxisId;

  return (
    <Popover open={open} onOpenChange={handleOpenChange}>
      <PopoverTrigger asChild>
        <button
          aria-label={`Axis controls for ${paneTitle}`}
          className="fm-lc-mini-pill"
          title="Edit X / Y1 / Y2 axis limits"
          type="button"
        >
          <SlidersHorizontal aria-hidden="true" className="fm-lc-pane__axes-icon" data-icon="" size={11} />
          <span className="fm-lc-pane__axes-label">Axes</span>
        </button>
      </PopoverTrigger>
      <PopoverContent align="end" className="fm-lc-axes-popover">
        <div className="fm-lc-axes-popover__title">
          Axis Controls · {paneTitle}
        </div>

        <div className="fm-lc-axes-popover__section">
          <div className="fm-lc-axes-popover__row-head">
            <span>X Axis ({xLabel})</span>
            <button
              className="fm-lc-mini-pill"
              type="button"
              onClick={() => {
                onResetXRange?.();
                setXMinDraft(formatInputNum(xExtent?.[0]));
                setXMaxDraft(formatInputNum(xExtent?.[1]));
              }}
            >
              Auto X
            </button>
          </div>
          <div className="fm-lc-axes-popover__grid">
            <Input
              aria-label="X minimum"
              className="fm-lc-axis-input tabular-nums"
              placeholder="X min"
              step="any"
              type="number"
              value={xMinDraft}
              onChange={(event) => setXMinDraft(event.currentTarget.value)}
            />
            <Input
              aria-label="X maximum"
              className="fm-lc-axis-input tabular-nums"
              placeholder="X max"
              step="any"
              type="number"
              value={xMaxDraft}
              onChange={(event) => setXMaxDraft(event.currentTarget.value)}
            />
          </div>
        </div>

        <div className="fm-lc-axes-popover__section">
          <div className="fm-lc-axes-popover__row-head">
            <span>Left Y1 Axis</span>
            <button
              className="fm-lc-mini-pill"
              type="button"
              onClick={() => {
                liveChartsUiStore.updatePane(paneKey, () => ({
                  y1Auto: true,
                  y1Domain: null,
                }));
                setY1MinDraft(formatInputNum(y1CurrentBounds?.[0]));
                setY1MaxDraft(formatInputNum(y1CurrentBounds?.[1]));
              }}
            >
              Auto Y1
            </button>
          </div>
          <div className="fm-lc-axes-popover__grid">
            <Input
              aria-label="Y1 minimum"
              className="fm-lc-axis-input tabular-nums"
              placeholder="Y1 min"
              step="any"
              type="number"
              value={y1MinDraft}
              onChange={(event) => setY1MinDraft(event.currentTarget.value)}
            />
            <Input
              aria-label="Y1 maximum"
              className="fm-lc-axis-input tabular-nums"
              placeholder="Y1 max"
              step="any"
              type="number"
              value={y1MaxDraft}
              onChange={(event) => setY1MaxDraft(event.currentTarget.value)}
            />
          </div>
        </div>

        {allowTwinY ? (
          <div className="fm-lc-axes-popover__section">
            <div className="fm-lc-axes-popover__row-head">
              <span className="fm-lc-axes-popover__y2-title">
                Right Y2 (Twin Axis)
              </span>
              <div className="fm-lc-axes-popover__row-actions">
                <button
                  aria-pressed={paneUi.twinY}
                  className="fm-lc-mini-pill"
                  type="button"
                  onClick={() =>
                    liveChartsUiStore.togglePaneTwinY(paneKey, defaultRightKeys)
                  }
                >
                  {paneUi.twinY ? "Twin ON" : "Off"}
                </button>
                <button
                  className="fm-lc-mini-pill"
                  disabled={!paneUi.twinY}
                  type="button"
                  onClick={() => {
                    liveChartsUiStore.updatePane(paneKey, () => ({
                      y2Auto: true,
                      y2Domain: null,
                    }));
                    setY2MinDraft(formatInputNum(y2CurrentBounds?.[0]));
                    setY2MaxDraft(formatInputNum(y2CurrentBounds?.[1]));
                  }}
                >
                  Auto Y2
                </button>
              </div>
            </div>
            <div
              className="fm-lc-axes-popover__grid"
              data-disabled={!paneUi.twinY || undefined}
            >
              <Input
                aria-label="Y2 minimum"
                className="fm-lc-axis-input tabular-nums"
                disabled={!paneUi.twinY}
                placeholder="Y2 min"
                step="any"
                type="number"
                value={y2MinDraft}
                onChange={(event) => setY2MinDraft(event.currentTarget.value)}
              />
              <Input
                aria-label="Y2 maximum"
                className="fm-lc-axis-input tabular-nums"
                disabled={!paneUi.twinY}
                placeholder="Y2 max"
                step="any"
                type="number"
                value={y2MaxDraft}
                onChange={(event) => setY2MaxDraft(event.currentTarget.value)}
              />
            </div>
          </div>
        ) : null}

        <div className="fm-lc-axes-popover__footer">
          <span className="fm-lc-axes-popover__tip">
            Drag/wheel directly on axes
          </span>
          <Button size="sm" type="button" variant="secondary" onClick={handleApply}>
            Apply
          </Button>
        </div>
      </PopoverContent>
    </Popover>
  );
}
