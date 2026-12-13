import { useEffect, useState, type RefObject } from "react";
import { axisTickIndices } from "./resultPresentation";
import { formatScientific } from "./v3Helpers";

export function useChartRedraw(container: RefObject<HTMLElement | null>) {
  const [revision, setRevision] = useState(0);
  useEffect(() => {
    let pending = 0;
    let width = container.current?.clientWidth;
    const schedule = () => {
      if (pending) return;
      pending = requestAnimationFrame(() => {
        pending = 0;
        setRevision(v => v + 1);
      });
    };
    const observer = new ResizeObserver(() => {
      if (width === container.current?.clientWidth) return;
      width = container.current?.clientWidth;
      schedule();
    });
    if (container.current) observer.observe(container.current);
    const theme = new MutationObserver(schedule);
    theme.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });
    window.addEventListener("resize", schedule);
    return () => {
      cancelAnimationFrame(pending);
      observer.disconnect();
      theme.disconnect();
      window.removeEventListener("resize", schedule);
    };
  }, [container]);
  return revision;
}

const SERIES = ["accent", "degraded", "live", "mauve", "danger", "info", "warning"] as const;
export function seriesColor(index: number, engine: string, styles?: CSSStyleDeclaration): string {
  const token = engine === "mumax3" ? "--fm-success-text" : `--fm-${SERIES[index % SERIES.length]}-text`;
  return styles ? styles.getPropertyValue(token).trim() : `var(${token})`;
}

export const chartPadding = { left: 86, right: 16, top: 18, bottom: 46 };

export function prepareChart(canvas: HTMLCanvasElement, axisTitle = true) {
  const cssW = canvas.clientWidth;
  const cssH = canvas.clientHeight;
  const ctx = canvas.getContext("2d");
  if (!ctx || !cssW || !cssH) return null;
  const dpr = Math.min(2, window.devicePixelRatio || 1);
  canvas.width = Math.round(cssW * dpr);
  canvas.height = Math.round(cssH * dpr);
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  const pad = axisTitle ? chartPadding : { ...chartPadding, bottom: 32 };
  const styles = getComputedStyle(canvas);
  const color = (token: string) => styles.getPropertyValue(token).trim();
  const palette = {
    axis: color("--fm-border-strong"),
    grid: color("--fm-border-subtle"),
    text: color("--fm-text-secondary"),
    okLine: color("--fm-success-text"),
  };
  ctx.fillStyle = color("--fm-bg-elevated");
  ctx.fillRect(0, 0, cssW, cssH);
  return {
    ctx, styles, palette, pad, cssW, cssH,
    plotW: Math.max(1, cssW - pad.left - pad.right),
    plotH: Math.max(1, cssH - pad.top - pad.bottom),
  };
}

export function tickLabels(min: number, max: number, log = false) {
  const values = Array.from({ length: 5 }, (_, i) => {
    const value = min + (max - min) * i / 4;
    return log ? 10 ** value : value;
  });
  // Small differences can be lost when an axis is far from zero.
  for (let digits = 2; digits <= 10; digits += 1) {
    const labels = values.map(value => formatScientific(value, digits));
    if (new Set(labels).size === values.length) return labels;
  }
  return values.map(value => formatScientific(value, 12));
}

export function drawChartAxes(
  board: NonNullable<ReturnType<typeof prepareChart>>,
  xLabels: readonly string[], yLabels: readonly string[], axisTitle?: string,
) {
  const { ctx, palette, pad, cssW, cssH, plotW, plotH } = board;
  ctx.strokeStyle = palette.grid;
  ctx.lineWidth = 1;
  ctx.fillStyle = palette.text;
  ctx.font = "12px monospace";
  ctx.textAlign = "right";
  ctx.textBaseline = "middle";
  yLabels.forEach((label, index) => {
    const y = pad.top + (1 - index / (yLabels.length - 1)) * plotH;
    ctx.beginPath();
    ctx.moveTo(pad.left, y);
    ctx.lineTo(pad.left + plotW, y);
    ctx.stroke();
    ctx.fillText(label, pad.left - 8, y, pad.left - 14);
  });

  ctx.textAlign = "center";
  ctx.textBaseline = "top";
  const widest = Math.max(0, ...xLabels.map(label => ctx.measureText(label).width));
  const spacing = widest + 10 + Math.max(0, widest / 2 + 5 - pad.right);
  for (const index of axisTickIndices(xLabels.length, plotW, spacing)) {
    const x = pad.left + (xLabels.length === 1 ? 0.5 : index / (xLabels.length - 1)) * plotW;
    ctx.beginPath();
    ctx.moveTo(x, pad.top);
    ctx.lineTo(x, pad.top + plotH);
    ctx.stroke();
    const label = xLabels[index]!;
    const half = ctx.measureText(label).width / 2 + 5;
    const center = Math.max(half, Math.min(cssW - half, x));
    ctx.fillText(label, center, pad.top + plotH + 7);
  }
  if (axisTitle) {
    ctx.font = "12px sans-serif";
    ctx.textBaseline = "bottom";
    ctx.fillText(axisTitle, pad.left + plotW / 2, cssH - 5, plotW);
  }
}
