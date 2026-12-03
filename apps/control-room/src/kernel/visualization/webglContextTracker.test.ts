import { readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";

import {
  acquireWebglContextLease,
  getActiveWebglContextCount,
  resetWebglContextCountForTests,
  subscribeWebglContextCount,
} from "./webglContextTracker";

function hexToRgb(hex: string): readonly [number, number, number] {
  const clean = hex.replace("#", "").trim();
  return [
    Number.parseInt(clean.slice(0, 2), 16),
    Number.parseInt(clean.slice(2, 4), 16),
    Number.parseInt(clean.slice(4, 6), 16),
  ];
}

function relativeLuminance([r, g, b]: readonly [number, number, number]): number {
  const lin = [r, g, b].map((c) => {
    const s = c / 255;
    return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
  });
  return 0.2126 * lin[0]! + 0.7152 * lin[1]! + 0.0722 * lin[2]!;
}

function blendRgb(
  fg: readonly [number, number, number],
  bg: readonly [number, number, number],
  alpha: number,
): readonly [number, number, number] {
  return [
    fg[0] * alpha + bg[0] * (1 - alpha),
    fg[1] * alpha + bg[1] * (1 - alpha),
    fg[2] * alpha + bg[2] * (1 - alpha),
  ];
}

function contrastRatio(
  a: readonly [number, number, number],
  b: readonly [number, number, number],
): number {
  const la = relativeLuminance(a);
  const lb = relativeLuminance(b);
  const hi = Math.max(la, lb);
  const lo = Math.min(la, lb);
  return (hi + 0.05) / (lo + 0.05);
}

describe("webglContextTracker & Analyze Studio WCAG warning contrast", () => {
  it("tracks active WebGL context leases accurately across 20 mount/unmount cycles with zero leaks", () => {
    resetWebglContextCountForTests();
    const observed: number[] = [];
    const unsubscribe = subscribeWebglContextCount(() => {
      observed.push(getActiveWebglContextCount());
    });

    expect(getActiveWebglContextCount()).toBe(0);
    for (let cycle = 0; cycle < 20; cycle += 1) {
      const release = acquireWebglContextLease();
      expect(getActiveWebglContextCount()).toBe(1);
      // Calling release twice is strictly idempotent
      release();
      release();
      expect(getActiveWebglContextCount()).toBe(0);
    }

    unsubscribe();
    expect(observed).toHaveLength(40);
    expect(getActiveWebglContextCount()).toBe(0);
  });

  it("enforces WCAG 1.4.3 (>= 4.5:1) contrast for PointsTableDialog warning text in both Light and Dark themes", () => {
    const stylesDir = path.resolve(__dirname, "../../design/styles");
    const plotsCss = readFileSync(path.join(stylesDir, "analysis-plots.css"), "utf8");
    const themeCss = readFileSync(path.join(stylesDir, "theme.css"), "utf8");

    // Trust warning and truncation rules must use semantic --fm-warning-text, never series --fm-chart-yellow
    const trustBlock = plotsCss.match(/\.fm-points-table-dialog__trust-warning\s*\{[^}]*\}/)?.[0] ?? "";
    const truncBlock = plotsCss.match(/\.fm-points-table-dialog__truncation\s*\{[^}]*\}/)?.[0] ?? "";
    expect(trustBlock).toContain("color: var(--fm-warning-text);");
    expect(trustBlock).not.toContain("--fm-chart-yellow");
    expect(truncBlock).toContain("color: var(--fm-warning-text);");

    // Extract Light and Dark resolved hex tokens from theme.css and verify real WCAG contrast >= 4.5:1
    const lightSection = themeCss.split('[data-theme="light"]')[1] ?? "";
    const darkSection = themeCss.split('[data-theme="light"]')[0] ?? "";

    const readHex = (section: string, varName: string) => {
      const m = section.match(new RegExp(`${varName}:\\s*(#[0-9a-fA-F]{6})`));
      expect(m, `expected ${varName} hex token`).not.toBeNull();
      return hexToRgb(m![1]!);
    };

    const lightText = readHex(lightSection, "--fm-warning-text");
    const lightTint = readHex(lightSection, "--fm-warning");
    const lightPanel = readHex(lightSection, "--fm-bg-panel");
    const lightBg = blendRgb(lightTint, lightPanel, 0.12);
    expect(contrastRatio(lightText, lightBg)).toBeGreaterThanOrEqual(4.5);
    expect(contrastRatio(lightText, lightPanel)).toBeGreaterThanOrEqual(4.5);

    const darkText = readHex(darkSection, "--fm-warning-text");
    const darkTint = readHex(darkSection, "--fm-warning");
    const darkPanel = readHex(darkSection, "--fm-bg-panel");
    const darkBg = blendRgb(darkTint, darkPanel, 0.12);
    expect(contrastRatio(darkText, darkBg)).toBeGreaterThanOrEqual(4.5);
    expect(contrastRatio(darkText, darkPanel)).toBeGreaterThanOrEqual(4.5);
  });
});
