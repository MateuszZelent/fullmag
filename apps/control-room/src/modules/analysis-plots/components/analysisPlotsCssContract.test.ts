import { readdirSync, readFileSync, statSync } from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";

const appRoot = process.cwd();
const stylesRoot = path.join(appRoot, "src/design/styles");
const locallyScopedCssVars = new Set([
  "--depth",
  "--fm-results-navigator-depth",
  "--fm-mesh-build-progress",
  "--fm-planar-aspect",
  "--fm-refresh-progress",
  "--pct",
  "--radix-accordion-content-height",
  "--radix-popover-content-available-height",
  "--radix-select-content-available-height",
  "--radix-select-trigger-width",
  "--scroll-width",
  "--truncated",
]);

function readStyle(name: string): string {
  return readFileSync(path.join(stylesRoot, name), "utf8").replace(/\r\n/g, "\n");
}

function stripComments(css: string): string {
  return css.replace(/\/\*[\s\S]*?\*\//g, "");
}

function extractThemeBlock(themeCss: string, selector: string): string {
  const start = themeCss.indexOf(`${selector} {`);
  expect(start, `Missing block ${selector} in theme.css`).toBeGreaterThanOrEqual(0);
  return themeCss.slice(start, themeCss.indexOf("\n}", start));
}

function parseTokenDeclarations(block: string): Map<string, string> {
  const tokens = new Map<string, string>();
  const stripped = stripComments(block);
  for (const match of stripped.matchAll(/^\s*(--fm-[a-zA-Z0-9_-]+)\s*:\s*([^;]+);/gm)) {
    const [, name, value] = match;
    if (name && value) tokens.set(name, value.trim());
  }
  return tokens;
}

function parseHexColor(hex: string): readonly [number, number, number] {
  const match = /^#([0-9a-f]{6})$/i.exec(hex);
  if (!match) throw new Error(`Expected 6-digit hex color, got: ${hex}`);
  const d = match[1]!;
  return [
    Number.parseInt(d.slice(0, 2), 16) / 255,
    Number.parseInt(d.slice(2, 4), 16) / 255,
    Number.parseInt(d.slice(4, 6), 16) / 255,
  ];
}

function resolveColor(tokens: Map<string, string>, name: string): readonly [number, number, number] {
  let current = tokens.get(name);
  let guard = 0;
  while (current && current.startsWith("var(") && guard < 10) {
    const m = /^var\(\s*(--fm-[a-zA-Z0-9_-]+)\s*\)$/.exec(current);
    if (!m?.[1]) break;
    current = tokens.get(m[1]);
    guard += 1;
  }
  if (!current) throw new Error(`Missing token ${name}`);
  return parseHexColor(current);
}

function contrastRatio(
  fg: readonly [number, number, number],
  bg: readonly [number, number, number],
): number {
  const lin = (c: number) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
  const lum = (rgb: readonly [number, number, number]) =>
    0.2126 * lin(rgb[0]) + 0.7152 * lin(rgb[1]) + 0.0722 * lin(rgb[2]);
  const l1 = lum(fg);
  const l2 = lum(bg);
  return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
}

function listCssFiles(directory: string): string[] {
  return readdirSync(directory)
    .flatMap((entry) => {
      const filePath = path.join(directory, entry);
      if (statSync(filePath).isDirectory()) return listCssFiles(filePath);
      return filePath.endsWith(".css") ? [filePath] : [];
    })
    .sort();
}

describe("Analyze Studio theme.css & analysis-plots.css design contracts (Review Focus #5)", () => {
  it("defines Mauve Analyze accent tokens and --fm-workspace-surface in Mocha & Latte with WCAG AA contrast", () => {
    const themeCss = readStyle("theme.css");
    const darkBlock = extractThemeBlock(themeCss, '[data-theme="dark"]');
    const lightBlock = extractThemeBlock(themeCss, '[data-theme="light"]');

    for (const block of [darkBlock, lightBlock]) {
      expect(block).toContain("--fm-analyze-accent: var(--fm-chart-mauve);");
      expect(block).toContain("--fm-analyze-accent-text: var(--fm-mauve-text);");
      expect(block).toContain("--fm-analyze-accent-soft:");
      expect(block).toContain("--fm-workspace-surface: live;");
    }

    for (const [name, block] of [
      ["mocha", darkBlock],
      ["latte", lightBlock],
    ] as const) {
      const tokens = parseTokenDeclarations(block);
      const mauveText = resolveColor(tokens, "--fm-analyze-accent-text");
      const panel = resolveColor(tokens, "--fm-bg-panel");
      const surface = resolveColor(tokens, "--fm-bg-surface");
      const soft = resolveColor(tokens, "--fm-analyze-accent-soft");

      expect(
        contrastRatio(mauveText, panel),
        `${name} --fm-analyze-accent-text on panel must pass WCAG AA (>= 4.5:1)`,
      ).toBeGreaterThanOrEqual(4.5);
      expect(
        contrastRatio(mauveText, surface),
        `${name} --fm-analyze-accent-text on surface must pass WCAG AA (>= 4.5:1)`,
      ).toBeGreaterThanOrEqual(4.5);
      expect(
        contrastRatio(mauveText, soft),
        `${name} --fm-analyze-accent-text on soft pill must pass WCAG AA (>= 4.5:1)`,
      ).toBeGreaterThanOrEqual(4.5);
    }
  });

  it("enforces pure shadcn/ui flat 1px cards, zero shadowBlur/shadowColor, zero [data-state=\"active\"], and zero raw hex/rgb literals", () => {
    const raw = readStyle("analysis-plots.css");
    const css = stripComments(raw);

    expect(css).not.toContain("shadowBlur");
    expect(css).not.toContain("shadowColor");
    expect(css).not.toContain('[data-state="active"]');
    expect(css).not.toMatch(/#[0-9a-f]{3,8}\b/i);
    expect(css).not.toMatch(/\brgba?\s*\(/i);

    expect(css).toContain("border: 1px solid var(--fm-border-default);");
    expect(css).toContain("box-shadow: none;");
    expect(css).toContain('[aria-pressed="true"]');
    expect(css).toContain('[aria-selected="true"]');
  });

  it("includes Modern Web Guidance container queries, style queries, :where fallback, overflow clip, min-inline-size, and scroll hygiene", () => {
    const css = stripComments(readStyle("analysis-plots.css"));

    expect(css).toContain("container: analyze-stage / inline-size;");
    expect(css).toContain("container-type: inline-size;");
    expect(css).toContain("@container analyze-stage (inline-size <= 1320px)");
    expect(css).toContain("@container analyze-stage (inline-size <= 1100px)");
    expect(css).toContain("@container analyze-stage (inline-size <= 560px)");
    expect(css).toContain("@container workspace-topbar (inline-size <= 1320px)");
    expect(css).toContain("min-inline-size: 0;");
    expect(css).toContain("overflow: clip;");
    expect(css).toContain("scrollbar-gutter: stable;");
    expect(css).toContain("overscroll-behavior: contain;");
    expect(css).toContain(':where([data-workspace-surface="analyze"])');
    expect(css).toContain("@container style(--fm-workspace-surface: analyze)");
    expect(css).toContain("aspect-ratio: 1 / 1;");
  });

  it("preserves legacy TableColumnList contract and keeps every var(--fm-*) defined across styles", () => {
    const analysisCss = readStyle("analysis-plots.css");
    expect(analysisCss).toMatch(
      /\.fm-analysis-plots__column-id\s*\{[^}]*margin-left:\s*var\(--fm-space-1\);[^}]*color:\s*var\(--fm-text-muted\);[^}]*font-family:\s*var\(--fm-font-mono\);[^}]*font-size:\s*var\(--fm-font-size-2xs\);[^}]*\}/,
    );

    const defined = new Set<string>();
    for (const filePath of listCssFiles(stylesRoot)) {
      const css = readFileSync(filePath, "utf8");
      for (const match of css.matchAll(/(--[a-zA-Z0-9_-]+)\s*:/g)) {
        defined.add(match[1]!);
      }
      for (const match of css.matchAll(/@property\s+(--[a-zA-Z0-9_-]+)/g)) {
        defined.add(match[1]!);
      }
    }

    const usedInOwned = new Set<string>();
    for (const ownedFile of ["theme.css", "analysis-plots.css"]) {
      const css = readStyle(ownedFile);
      for (const match of css.matchAll(/var\(\s*(--[a-zA-Z0-9_-]+)/g)) {
        usedInOwned.add(match[1]!);
      }
    }

    const missing = [...usedInOwned]
      .filter((name) => !defined.has(name) && !locallyScopedCssVars.has(name))
      .sort();
    expect(missing).toEqual([]);
  });
});
