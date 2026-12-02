/**
 * FullmagChartTokens — resolves design system CSS custom properties at chart
 * mount time and whenever the theme changes. Components and renderers MUST
 * consume these resolved values instead of raw hex literals or hard-coded
 * font strings.
 *
 * Contract:
 * - Call `resolveChartTokens(element)` once per mount and on theme change.
 * - Raw Catppuccin hex may appear ONLY in `src/design/styles/theme.css`.
 * - No polling / timer; the caller must observe `data-theme` attribute changes.
 */

"use client";

export const CHART_COLOR_NAMES = [
  "blue",
  "green",
  "yellow",
  "red",
  "mauve",
  "peach",
  "teal",
  "sky",
  "pink",
  "lavender",
  "flamingo",
  "rosewater",
] as const;

export type ChartColorName = (typeof CHART_COLOR_NAMES)[number];

/**
 * Pure shadcn/ui Catppuccin chart ordering matching inspector-redesign `--chart-1..5`:
 * 1: blue, 2: teal, 3: green, 4: peach, 5: mauve, followed by harmonious Catppuccin accents.
 */
export const SHADCN_CHART_COLOR_NAMES: readonly ChartColorName[] = [
  "blue",
  "teal",
  "green",
  "peach",
  "mauve",
  "sky",
  "yellow",
  "lavender",
  "pink",
  "red",
  "flamingo",
  "rosewater",
] as const;

export const CHART_COLOR_INDEX_BY_NAME: Readonly<Record<ChartColorName, number>> =
  Object.freeze({
    blue: 0,
    green: 1,
    yellow: 2,
    red: 3,
    mauve: 4,
    peach: 5,
    teal: 6,
    sky: 7,
    pink: 8,
    lavender: 9,
    flamingo: 10,
    rosewater: 11,
  });

export interface FullmagChartTokens {
  /** Ordered chart palette — 12 entries matching CHART_COLOR_NAMES, index-stable. */
  palette: readonly string[];
  /** Pure shadcn/ui Catppuccin palette ordered blue, teal, green, peach, mauve, ... */
  shadcnPalette: readonly string[];
  /** Named color map matching `--fm-chart-<name>` tokens from theme.css. */
  chartColors: Readonly<Record<ChartColorName, string>>;
  /** Active theme ("dark" = Catppuccin Mocha, "light" = Catppuccin Latte). */
  theme: ChartThemeName;
  /** Typography */
  fontFamily: string;
  fontMono: string;
  fontSymbol: string;
  fontSize: string;
  /** Structural colors */
  bgSurface: string;
  bgPanel: string;
  bgPopover: string;
  bgField: string;
  bgRaised: string;
  borderSubtle: string;
  borderStrong: string;
  textPrimary: string;
  textSecondary: string;
  textMuted: string;
  textInverse: string;
  accent: string;
  studyHue: string;
  warningHue: string;
  focusRing: string;
  /** DataZoom filler: first palette color at low opacity, for drag-range highlight */
  accentFill: string;
}

const DARK_FALLBACK_CHART_COLORS: Readonly<Record<ChartColorName, string>> = Object.freeze({
  blue: "rgba(137, 180, 250, 1)",
  green: "rgba(166, 227, 161, 1)",
  yellow: "rgba(249, 226, 175, 1)",
  red: "rgba(243, 139, 168, 1)",
  mauve: "rgba(203, 166, 247, 1)",
  peach: "rgba(250, 179, 135, 1)",
  teal: "rgba(148, 226, 213, 1)",
  sky: "rgba(137, 220, 235, 1)",
  pink: "rgba(245, 194, 231, 1)",
  lavender: "rgba(180, 190, 254, 1)",
  flamingo: "rgba(242, 205, 205, 1)",
  rosewater: "rgba(245, 224, 220, 1)",
});

const LIGHT_FALLBACK_CHART_COLORS: Readonly<Record<ChartColorName, string>> = Object.freeze({
  blue: "rgba(30, 102, 245, 1)",
  green: "rgba(64, 160, 43, 1)",
  yellow: "rgba(223, 142, 29, 1)",
  red: "rgba(210, 15, 57, 1)",
  mauve: "rgba(136, 57, 239, 1)",
  peach: "rgba(254, 100, 11, 1)",
  teal: "rgba(23, 146, 153, 1)",
  sky: "rgba(4, 165, 229, 1)",
  pink: "rgba(234, 118, 203, 1)",
  lavender: "rgba(114, 135, 253, 1)",
  flamingo: "rgba(221, 120, 120, 1)",
  rosewater: "rgba(220, 138, 120, 1)",
});

export const DEFAULT_CHART_TOKENS: FullmagChartTokens = {
  palette: CHART_COLOR_NAMES.map((name) => DARK_FALLBACK_CHART_COLORS[name]),
  shadcnPalette: SHADCN_CHART_COLOR_NAMES.map((name) => DARK_FALLBACK_CHART_COLORS[name]),
  chartColors: DARK_FALLBACK_CHART_COLORS,
  theme: "dark",
  fontFamily: '"Inter", system-ui, sans-serif',
  fontMono: '"JetBrains Mono", ui-monospace, monospace',
  fontSymbol: '"STIX Two Text", "Cambria Math", "Times New Roman", serif',
  fontSize: "11px",
  bgSurface: "rgba(27, 27, 42, 1)",
  bgPanel: "rgba(22, 22, 34, 1)",
  bgPopover: "rgba(36, 36, 56, 0.94)",
  bgField: "rgba(17, 17, 27, 1)",
  bgRaised: "rgba(36, 36, 58, 1)",
  borderSubtle: "rgba(205, 214, 244, 0.09)",
  borderStrong: "rgba(127, 132, 156, 1)",
  textPrimary: "rgba(205, 214, 244, 1)",
  textSecondary: "rgba(186, 194, 222, 1)",
  textMuted: "rgba(166, 173, 200, 1)",
  textInverse: "rgba(17, 17, 27, 1)",
  accent: "rgba(137, 180, 250, 1)",
  studyHue: "rgba(166, 227, 161, 1)",
  warningHue: "rgba(249, 226, 175, 1)",
  focusRing: "rgba(137, 180, 250, 1)",
  accentFill: "rgba(137, 180, 250, 0.14)",
};

/**
 * Light-theme (Latte) fallback used before CSS custom properties resolve, so a
 * first paint in the light theme is not drawn with dark (Mocha) colors.
 */
export const LIGHT_DEFAULT_CHART_TOKENS: FullmagChartTokens = {
  palette: CHART_COLOR_NAMES.map((name) => LIGHT_FALLBACK_CHART_COLORS[name]),
  shadcnPalette: SHADCN_CHART_COLOR_NAMES.map((name) => LIGHT_FALLBACK_CHART_COLORS[name]),
  chartColors: LIGHT_FALLBACK_CHART_COLORS,
  theme: "light",
  fontFamily: '"Inter", system-ui, sans-serif',
  fontMono: '"JetBrains Mono", ui-monospace, monospace',
  fontSymbol: '"STIX Two Text", "Cambria Math", "Times New Roman", serif',
  fontSize: "11px",
  bgSurface: "rgba(249, 250, 252, 1)",
  bgPanel: "rgba(245, 246, 250, 1)",
  bgPopover: "rgba(250, 251, 254, 0.95)",
  bgField: "rgba(223, 227, 236, 0.85)",
  bgRaised: "rgba(255, 255, 255, 1)",
  borderSubtle: "rgba(76, 79, 105, 0.12)",
  borderStrong: "rgba(108, 111, 133, 1)",
  textPrimary: "rgba(76, 79, 105, 1)",
  textSecondary: "rgba(82, 85, 112, 1)",
  textMuted: "rgba(88, 92, 113, 1)",
  textInverse: "rgba(239, 241, 245, 1)",
  accent: "rgba(30, 102, 245, 1)",
  studyHue: "rgba(52, 134, 34, 1)",
  warningHue: "rgba(168, 104, 8, 1)",
  focusRing: "rgba(30, 102, 245, 1)",
  accentFill: "rgba(30, 102, 245, 0.14)",
};

export type ChartThemeName = "dark" | "light";

/** Reads the active theme from the nearest `data-theme` (Mocha = dark, Latte = light). */
export function resolveChartThemeName(element?: Element | null): ChartThemeName {
  if (typeof document === "undefined") return "dark";
  const scoped =
    element && typeof element.closest === "function"
      ? element.closest("[data-theme]")?.getAttribute("data-theme")
      : null;
  const source = scoped ?? document.documentElement?.getAttribute("data-theme") ?? null;
  if (source === "light") return "light";
  if (source === "dark") return "dark";
  return typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-color-scheme: light)").matches
    ? "light"
    : "dark";
}

/** Theme-matched fallback tokens for renders that cannot read CSS yet. */
export function defaultChartTokensForTheme(theme: ChartThemeName): FullmagChartTokens {
  return theme === "light" ? LIGHT_DEFAULT_CHART_TOKENS : DEFAULT_CHART_TOKENS;
}

function css(element: Element, name: string, fallback: string): string {
  if (typeof window === "undefined" || typeof getComputedStyle !== "function") return fallback;
  const value = getComputedStyle(element).getPropertyValue(name).trim();
  return value.length > 0 ? value : fallback;
}

/**
 * Converts an rgb/rgba string or hex string resolved from CSS into rgba(r, g, b, alpha)
 * for canvas compatibility (ECharts canvas renderer does not support color-mix).
 */
export function rgbaWithAlpha(colorStr: string, alpha: number): string {
  if (!colorStr) return `rgba(137, 180, 250, ${alpha})`;
  if (colorStr.startsWith("rgb")) {
    const match = colorStr.match(/\d+/g);
    if (match && match.length >= 3) {
      return `rgba(${match[0]}, ${match[1]}, ${match[2]}, ${alpha})`;
    }
  }
  if (colorStr.startsWith("#")) {
    let hex = colorStr.slice(1);
    if (hex.length === 3) {
      hex = hex.split("").map((c) => c + c).join("");
    }
    if (hex.length === 6) {
      const r = parseInt(hex.slice(0, 2), 16);
      const g = parseInt(hex.slice(2, 4), 16);
      const b = parseInt(hex.slice(4, 6), 16);
      return `rgba(${r}, ${g}, ${b}, ${alpha})`;
    }
  }
  return colorStr;
}

/**
 * Resolves `--fm-*` custom properties from the DOM at call time.
 * Must be called in a browser context (after mount).
 */
export function resolveChartTokens(element: Element): FullmagChartTokens {
  // Fallbacks follow the active theme; a missing token never paints Mocha in Latte.
  const theme = resolveChartThemeName(element);
  const fallback = defaultChartTokensForTheme(theme);
  const chartColorsRecord = {} as Record<ChartColorName, string>;
  const palette = CHART_COLOR_NAMES.map((name) => {
    const resolved = css(element, `--fm-chart-${name}`, fallback.chartColors[name]);
    chartColorsRecord[name] = resolved;
    return resolved;
  });
  const shadcnPalette = SHADCN_CHART_COLOR_NAMES.map((name) => chartColorsRecord[name]);
  const accent = css(element, "--fm-accent", palette[0] || fallback.accent);

  return {
    palette,
    shadcnPalette,
    chartColors: Object.freeze(chartColorsRecord),
    theme,
    fontFamily: css(element, "--fm-font-ui", fallback.fontFamily),
    fontMono: css(element, "--fm-font-mono", fallback.fontMono),
    fontSymbol: css(element, "--fm-font-symbol", fallback.fontSymbol),
    fontSize: css(element, "--fm-font-size-xs", fallback.fontSize),
    bgSurface: css(element, "--fm-bg-surface", fallback.bgSurface),
    bgPanel: css(element, "--fm-bg-panel", fallback.bgPanel),
    bgPopover: css(element, "--fm-glass-strong", fallback.bgPopover),
    bgField: css(element, "--fm-field-bg", fallback.bgField),
    bgRaised: css(element, "--fm-raised-bg", fallback.bgRaised),
    borderSubtle: css(element, "--fm-border-subtle", fallback.borderSubtle),
    borderStrong: css(element, "--fm-border-strong", fallback.borderStrong),
    textPrimary: css(element, "--fm-text-primary", fallback.textPrimary),
    textSecondary: css(element, "--fm-text-secondary", fallback.textSecondary),
    textMuted: css(element, "--fm-text-muted", fallback.textMuted),
    textInverse: css(element, "--fm-text-inverse", fallback.textInverse),
    accent,
    studyHue: css(element, "--fm-hue-study", fallback.studyHue),
    warningHue: css(element, "--fm-warning", fallback.warningHue),
    focusRing: css(element, "--fm-focus-ring", fallback.focusRing),
    accentFill: rgbaWithAlpha(accent, 0.14),
  };
}

/**
 * Returns an ECharts-compatible color palette array from resolved tokens.
 */
export function paletteFromTokens(tokens: FullmagChartTokens): string[] {
  return [...tokens.palette];
}
