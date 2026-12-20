import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";

import type { Frame, Page } from "@playwright/test";
import type {
  GuardianBoundingBox,
  GuardianFinding,
  GuardianReport,
  GuardianStageMatrixEntry,
  GuardianTheme,
  UiGuardianPolicy,
  UiSeedSpec,
  VisualHygieneStatus,
} from "@testlab/contracts";

import {
  offsetClipByIframeRect,
  runContrastAndGlassEngine,
  type GlassTextAuditTarget,
} from "./contrastGlass.js";
import { renderGuardianHeatmapPng } from "./heatmapOverlay.js";
import {
  evaluateLayoutOcclusionSnapshot,
  type InteractiveControlLayoutEntry,
  type LandmarkGeometryEntry,
} from "./layoutOcclusion.js";
import { cropPngRgba, decodePngRgba, type DecodedPngImage } from "./pngCodec.js";
import { RuntimeHygieneCollector } from "./runtimeHygiene.js";
import {
  evaluateTextCollisionSnapshot,
  type CorruptedTextCandidate,
  type OverflowElementCandidate,
  type SiblingControlBox,
} from "./textCollision.js";
import {
  evaluateViewportHealthSnapshot,
  type ScientificChartHealthEntry,
  type WebGlHealthProbeSnapshot,
} from "./viewportHealth.js";

export const DEFAULT_GUARDIAN_MATRIX_VIEWPORTS: readonly string[] = [
  "1920x1080",
  "1440x900",
  "1280x800",
  "1024x768",
  "720x1000",
];

export const DEFAULT_GUARDIAN_MATRIX_THEMES: readonly GuardianTheme[] = ["dark", "light"];

const PAGE_SOFTWARE_WEBGL_CACHE = new WeakMap<Page, boolean>();

export interface GuardianSuiteRunOptions {
  readonly stageId: string;
  readonly mode: "quick" | "full_matrix";
  readonly policy?: UiGuardianPolicy;
  readonly artifactDir: string;
  readonly seedKind?: UiSeedSpec["kind"];
  readonly runtimeCollector?: RuntimeHygieneCollector;
  readonly skipAxeScan?: boolean;
}

interface CollectedDomAuditPayload {
  readonly innerWidth: number;
  readonly innerHeight: number;
  readonly scrollWidth: number;
  readonly isCoarsePointer: boolean;
  readonly theme: GuardianTheme;
  readonly reducedTransparency: boolean;
  readonly glassTextTargets: readonly GlassTextAuditTarget[];
  readonly corruptedTexts: readonly CorruptedTextCandidate[];
  readonly overflowCandidates: readonly OverflowElementCandidate[];
  readonly siblingGroups: ReadonlyArray<readonly SiblingControlBox[]>;
  readonly landmarks: readonly LandmarkGeometryEntry[];
  readonly controls: readonly InteractiveControlLayoutEntry[];
  readonly hasNonEmptyScene: boolean;
  readonly webglContextLostCount: number;
  readonly webglHealth: WebGlHealthProbeSnapshot | null;
  readonly canvasRect: GuardianBoundingBox | null;
  readonly charts: readonly ScientificChartHealthEntry[];
  readonly frameDeltasMs: readonly number[];
  readonly stuckLoadingSelectors: readonly string[];
}

interface TargetThemeAndTransparencyState {
  readonly theme: GuardianTheme;
  readonly reducedTransparency: boolean;
}

export function isFrameTarget(target: Page | Frame): target is Frame {
  return (
    typeof (target as Frame).frameElement === "function" &&
    typeof (target as Page).setViewportSize !== "function"
  );
}

/**
 * Offsets an element bounding box from `Frame`-local coordinates into `Page`-level screenshot clip
 * coordinates when `target` is a Mode A `<iframe>` (`RF-4`).
 */
export function resolveTargetScreenshotClip(
  elementRect: GuardianBoundingBox,
  iframeOffsetRect?: GuardianBoundingBox | null,
): GuardianBoundingBox {
  return offsetClipByIframeRect(elementRect, iframeOffsetRect);
}

export function parseViewportSpec(spec: string): { width: number; height: number } {
  const match = /^\s*(\d{2,5})\s*[x×]\s*(\d{2,5})\s*$/i.exec(spec);
  if (!match) {
    throw new Error(`Invalid Guardian viewport specification: '${spec}' (expected '<W>x<H>')`);
  }
  const width = Number(match[1]);
  const height = Number(match[2]);
  if (!Number.isFinite(width) || !Number.isFinite(height) || width <= 0 || height <= 0) {
    throw new Error(`Invalid Guardian viewport dimensions: '${spec}'`);
  }
  return { width, height };
}

function isAllowedMatrixReadOnlyMutationRequest(method: string, rawUrl: string): boolean {
  const upper = method.toUpperCase();
  if (upper !== "POST" && upper !== "PUT" && upper !== "PATCH" && upper !== "DELETE") {
    return true;
  }
  let pathname = rawUrl;
  try {
    if (rawUrl.startsWith("http://") || rawUrl.startsWith("https://")) {
      pathname = new URL(rawUrl).pathname;
    }
  } catch {
    // Keep raw string fallback.
  }
  // Benign client visualization frame ACKs and diagnostic error reports are read-only telemetry.
  if (
    pathname.includes("/client-acks") ||
    pathname.endsWith("/visualization/ack") ||
    (upper === "POST" && pathname.endsWith("/diagnostics/session-errors"))
  ) {
    return true;
  }
  return false;
}

async function resolveIframeContext(
  _page: Page,
  target: Page | Frame,
): Promise<{
  readonly iframeOffsetRect: GuardianBoundingBox | null;
  readonly iframeSelector: string | null;
}> {
  if (!isFrameTarget(target)) {
    return { iframeOffsetRect: null, iframeSelector: null };
  }
  const maybeParentFrameFn = (target as unknown as { parentFrame?: () => Frame | null }).parentFrame;
  if (typeof maybeParentFrameFn === "function" && maybeParentFrameFn.call(target) === null) {
    return { iframeOffsetRect: null, iframeSelector: null };
  }
  try {
    const handle = await target.frameElement();
    const box = await handle.boundingBox();
    const iframeOffsetRect: GuardianBoundingBox | null = box
      ? { x: box.x, y: box.y, width: box.width, height: box.height }
      : null;

    let iframeSelector: string | null = "iframe";
    const evaluable = handle as unknown as {
      evaluate?: (fn: (el: unknown) => string | null) => Promise<string | null>;
    };
    if (typeof evaluable.evaluate === "function") {
      try {
        const resolved = await evaluable.evaluate((rawEl) => {
          const el = rawEl as { id?: string; getAttribute?: (k: string) => string | null };
          if (el?.id) return `#${el.id}`;
          const name = el?.getAttribute?.("name");
          if (name) return `iframe[name="${name}"]`;
          return "iframe";
        });
        if (resolved) iframeSelector = resolved;
      } catch {
        iframeSelector = "iframe";
      }
    }
    return { iframeOffsetRect, iframeSelector };
  } catch {
    return { iframeOffsetRect: null, iframeSelector: null };
  }
}

async function readTargetState(target: Page | Frame): Promise<TargetThemeAndTransparencyState> {
  const res = await target.evaluate(
    (payload: { readonly guardianOp: "getState" }) => {
      if (payload.guardianOp !== "getState") {
        return { theme: "dark" as const, reducedTransparency: false };
      }
      const doc = (
        globalThis as unknown as {
          document?: {
            documentElement?: {
              getAttribute?: (name: string) => string | null;
              hasAttribute?: (name: string) => boolean;
            };
          };
        }
      ).document;
      const rawTheme = doc?.documentElement?.getAttribute?.("data-theme");
      const theme: "dark" | "light" = rawTheme === "light" ? "light" : "dark";
      const reducedTransparency =
        doc?.documentElement?.getAttribute?.("data-reduced-transparency") === "reduce";
      return { theme, reducedTransparency };
    },
    { guardianOp: "getState" as const },
  );
  if (res && typeof res === "object" && "theme" in res) {
    return {
      theme: res.theme === "light" ? "light" : "dark",
      reducedTransparency: Boolean(res.reducedTransparency),
    };
  }
  return { theme: "dark", reducedTransparency: false };
}

async function applyTargetState(
  page: Page,
  target: Page | Frame,
  next: TargetThemeAndTransparencyState,
): Promise<void> {
  await page
    .emulateMedia({
      reducedMotion: next.reducedTransparency ? "reduce" : "no-preference",
    })
    .catch(() => {});

  await target.evaluate(
    (payload: {
      readonly guardianOp: "setState";
      readonly theme: "dark" | "light";
      readonly reducedTransparency: boolean;
    }) => {
      const g = globalThis as unknown as {
        getComputedStyle?: (el: unknown) => { color?: string };
        requestAnimationFrame?: (cb: () => void) => number;
        cancelAnimationFrame?: (id: number) => void;
        __fmvGuardianThemeRestoreCancel?: (() => void) | null;
        document?: {
          documentElement?: {
            setAttribute?: (k: string, v: string) => void;
            removeAttribute?: (k: string) => void;
          };
          getElementById?: (id: string) => { remove?: () => void; textContent?: string } | null;
          createElement?: (tag: string) => {
            id?: string;
            textContent?: string;
            setAttribute?: (k: string, v: string) => void;
          };
          head?: { appendChild?: (node: unknown) => void };
        };
      };
      const root = g.document?.documentElement;
      if (!root) return { theme: payload.theme, reducedTransparency: payload.reducedTransparency };

      // Cancel any pending restore from an earlier matrix cell before flipping palettes.
      g.__fmvGuardianThemeRestoreCancel?.();
      g.__fmvGuardianThemeRestoreCancel = null;

      // Suspend CSS color/background transitions while flipping palettes (matching Control Room's
      // themeTransition.ts) so screenshots never capture low-contrast mid-transition frames.
      const switchStyleId = "__fmv_guardian_theme_switch";
      let switchStyleEl = g.document?.getElementById?.(switchStyleId);
      if (!switchStyleEl && g.document?.createElement && g.document.head?.appendChild) {
        const created = g.document.createElement("style");
        created.id = switchStyleId;
        created.setAttribute?.("data-testlab-overlay", "true");
        created.textContent =
          "[data-theme-switching],[data-theme-switching] *,[data-theme-switching] *::before,[data-theme-switching] *::after{transition:none!important;animation-duration:0s!important;}";
        g.document.head.appendChild(created);
        switchStyleEl = created as unknown as { remove?: () => void; textContent?: string };
      }
      root.setAttribute?.("data-theme-switching", "");
      root.setAttribute?.("data-theme", payload.theme);
      const styleId = "__fmv_guardian_reduced_transparency";
      const existingStyle = g.document?.getElementById?.(styleId);

      if (payload.reducedTransparency) {
        root.setAttribute?.("data-reduced-transparency", "reduce");
        if (!existingStyle && g.document?.createElement && g.document.head?.appendChild) {
          const styleEl = g.document.createElement("style");
          styleEl.id = styleId;
          styleEl.setAttribute?.("data-testlab-overlay", "true");
          styleEl.textContent =
            ":root,[data-theme='dark'],[data-theme='light']{--fm-glass-bg:var(--fm-bg-panel)!important;--fm-glass-strong:var(--fm-bg-panel)!important;--fm-glass-backdrop:none!important;}.fm-glass{backdrop-filter:none!important;-webkit-backdrop-filter:none!important;}";
          g.document.head.appendChild(styleEl);
        }
      } else {
        root.removeAttribute?.("data-reduced-transparency");
        existingStyle?.remove?.();
      }

      // Flush styles synchronously while transitions are suspended, then restore after two rAFs
      // (matching themeTransition.ts) so descendants have painted in the new palette first.
      void g.getComputedStyle?.(root)?.color;
      if (typeof g.requestAnimationFrame === "function") {
        let frameId = g.requestAnimationFrame(() => {
          frameId = g.requestAnimationFrame!(() => {
            g.__fmvGuardianThemeRestoreCancel = null;
            root.removeAttribute?.("data-theme-switching");
            switchStyleEl?.remove?.();
          });
        });
        g.__fmvGuardianThemeRestoreCancel = () => {
          g.cancelAnimationFrame?.(frameId);
        };
      } else {
        root.removeAttribute?.("data-theme-switching");
        switchStyleEl?.remove?.();
      }

      return { theme: payload.theme, reducedTransparency: payload.reducedTransparency };
    },
    {
      guardianOp: "setState" as const,
      theme: next.theme,
      reducedTransparency: next.reducedTransparency,
    },
  );
}

async function collectDomAuditFromTarget(
  target: Page | Frame,
  fallbackViewport: { readonly width: number; readonly height: number },
  fallbackState: TargetThemeAndTransparencyState,
): Promise<CollectedDomAuditPayload> {
  const evaluated = await target.evaluate(
    async (payload: { readonly guardianOp: "collectDomAudit" }) => {
      if (payload.guardianOp !== "collectDomAudit") {
        return null;
      }

      interface DomRectLike {
        readonly left: number;
        readonly top: number;
        readonly right: number;
        readonly bottom: number;
        readonly width: number;
        readonly height: number;
      }

      interface DomElementLike {
        readonly tagName: string;
        readonly id?: string;
        readonly className?: unknown;
        readonly textContent?: string | null;
        readonly value?: unknown;
        readonly children?: ArrayLike<DomElementLike>;
        readonly childNodes?: ArrayLike<{ readonly nodeType: number; readonly nodeValue?: string | null }>;
        readonly parentElement?: DomElementLike | null;
        readonly clientWidth?: number;
        readonly scrollWidth?: number;
        readonly clientHeight?: number;
        readonly scrollHeight?: number;
        __fmvBusySinceMs?: number;
        __fmvLostListenerAttached?: boolean;
        getAttribute?: (name: string) => string | null;
        hasAttribute?: (name: string) => boolean;
        getBoundingClientRect: () => DomRectLike;
        closest?: (selector: string) => DomElementLike | null;
        contains?: (other: unknown) => boolean;
        querySelector?: (selector: string) => DomElementLike | null;
        querySelectorAll?: (selector: string) => ArrayLike<DomElementLike>;
        addEventListener?: (ev: string, cb: () => void) => void;
        getContext?: (kind: string) => {
          readonly RENDERER: number;
          readonly drawingBufferWidth: number;
          readonly drawingBufferHeight: number;
          isContextLost: () => boolean;
          getExtension: (name: string) => { UNMASKED_RENDERER_WEBGL?: number } | null;
          getParameter: (pname: number) => unknown;
        } | null;
      }

      const win = globalThis as unknown as {
        innerWidth?: number;
        innerHeight?: number;
        __fmvWebglContextLostCount?: number;
        __FULLMAG_TEST_HOOKS__?: {
          getWebGLHealth?: () => {
            hasContext: boolean;
            isContextLost: boolean;
            renderer: string;
            drawingBuffer: [number, number];
          } | null;
        };
        performance?: { now: () => number };
        requestAnimationFrame?: (cb: (ts: number) => void) => number;
        matchMedia?: (q: string) => { matches: boolean };
        getComputedStyle?: (el: DomElementLike) => Record<string, string>;
        document?: {
          documentElement?: DomElementLike;
          body?: DomElementLike;
          getElementById?: (id: string) => { style?: { display?: string } } | null;
          querySelector?: (s: string) => DomElementLike | null;
          querySelectorAll?: (s: string) => ArrayLike<DomElementLike>;
          elementsFromPoint?: (x: number, y: number) => DomElementLike[];
        };
      };

      const doc = win.document;
      if (!doc || !doc.documentElement || typeof win.getComputedStyle !== "function") {
        return null;
      }

      // Hide transient TestLab action-highlight overlays before settling frames and taking
      // pixel screenshots so their tinted pass/fail fill never distorts glass contrast or entropy.
      const hlBox = doc.getElementById?.("__testlab_hl_box");
      if (hlBox?.style) {
        hlBox.style.display = "none";
      }

      // Settle ResizeObserver + 3 warm-up frames after any resize/theme flip so synthetic
      // Playwright setViewportSize / software WebGL reallocations finish before recording
      // 5 steady-state animation frame delta samples.
      const frameDeltasMs: number[] = [];
      if (typeof win.requestAnimationFrame === "function") {
        const nextFrame = () =>
          new Promise<number>((resolve) => {
            win.requestAnimationFrame!((ts) => {
              resolve(typeof ts === "number" ? ts : (win.performance?.now() ?? Date.now()));
            });
          });
        await nextFrame();
        await nextFrame();
        let prevTs = await nextFrame();
        for (let i = 0; i < 5; i += 1) {
          const curTs = await nextFrame();
          frameDeltasMs.push(Math.max(0, curTs - prevTs));
          prevTs = curTs;
        }
      }

      const innerWidth = win.innerWidth ?? doc.documentElement.clientWidth ?? 1440;
      const innerHeight = win.innerHeight ?? doc.documentElement.clientHeight ?? 900;
      const scrollWidth = doc.documentElement.scrollWidth ?? innerWidth;
      const isCoarsePointer = Boolean(win.matchMedia?.("(pointer: coarse)")?.matches);
      const rawTheme = doc.documentElement.getAttribute?.("data-theme");
      const theme: "dark" | "light" = rawTheme === "light" ? "light" : "dark";
      const reducedTransparency =
        doc.documentElement.getAttribute?.("data-reduced-transparency") === "reduce";

      const describeSelector = (el: DomElementLike): string => {
        const tid = el.getAttribute?.("data-testid");
        if (tid) return `[data-testid="${tid}"]`;
        const actionId = el.getAttribute?.("data-action-id");
        if (actionId) return `[data-action-id="${actionId}"]`;
        const slot = el.getAttribute?.("data-slot");
        if (slot) return `[data-slot="${slot}"]`;
        if (el.id) return `#${el.id}`;
        const tag = (el.tagName || "div").toLowerCase();
        const cls =
          typeof el.className === "string"
            ? el.className
                .trim()
                .split(/\s+/)
                .filter(Boolean)
                .slice(0, 2)
                .join(".")
            : "";
        return cls ? `${tag}.${cls}` : tag;
      };

      const parseRgb = (cssColor: string | undefined): [number, number, number, number] | null => {
        if (!cssColor) return null;
        const m = /rgba?\(\s*([\d.]+)[\s,]+([\d.]+)[\s,]+([\d.]+)(?:[\s,/]+([\d.]+))?\s*\)/i.exec(
          cssColor,
        );
        if (!m) return null;
        return [
          Math.round(Number(m[1])),
          Math.round(Number(m[2])),
          Math.round(Number(m[3])),
          m[4] !== undefined ? Number(m[4]) : 1,
        ];
      };

      const ancestorHiddenCache = new Map<DomElementLike, boolean>();
      const isAncestorVisuallyHidden = (el: DomElementLike | null | undefined): boolean => {
        if (!el || el === doc.body) return false;
        const cached = ancestorHiddenCache.get(el);
        if (cached !== undefined) return cached;
        const aStyle = win.getComputedStyle!(el);
        if (aStyle.display === "none" || Number(aStyle.opacity ?? "1") === 0) {
          ancestorHiddenCache.set(el, true);
          return true;
        }
        const aOx = aStyle.overflowX || aStyle.overflow;
        const aOy = aStyle.overflowY || aStyle.overflow;
        const clipsX = aOx === "hidden" || aOx === "clip";
        const clipsY = aOy === "hidden" || aOy === "clip";
        if (clipsX || clipsY) {
          const aRect = el.getBoundingClientRect();
          if ((clipsX && aRect.width <= 1) || (clipsY && aRect.height <= 1)) {
            ancestorHiddenCache.set(el, true);
            return true;
          }
        }
        const result = isAncestorVisuallyHidden(el.parentElement);
        ancestorHiddenCache.set(el, result);
        return result;
      };

      const isVisible = (el: DomElementLike): { visible: boolean; rect: DomRectLike; style: Record<string, string> } => {
        const style = win.getComputedStyle!(el);
        const rect = el.getBoundingClientRect();
        const cls = typeof el.className === "string" ? el.className : "";
        const isPositionedOutOfFlow = style.position === "absolute" || style.position === "fixed";
        const isSrOnly =
          /\bsr-only\b/.test(cls) ||
          style.clip === "rect(0px, 0px, 0px, 0px)" ||
          style.clipPath === "inset(50%)" ||
          (isPositionedOutOfFlow &&
            rect.width <= 2 &&
            rect.height <= 2 &&
            (style.overflow === "hidden" || style.overflowX === "hidden"));
        if (
          isSrOnly ||
          style.display === "none" ||
          style.visibility === "hidden" ||
          Number(style.opacity ?? "1") === 0 ||
          rect.width <= 0 ||
          rect.height <= 0
        ) {
          return { visible: false, rect, style };
        }
        // Check ancestor opacity / zero-sized overflow-hidden collapse (e.g. collapsed CommitBar actions),
        // skipping ancestor clipping checks for fixed-position elements attached to the viewport.
        if (style.position !== "fixed" && isAncestorVisuallyHidden(el.parentElement)) {
          return { visible: false, rect, style };
        }
        return { visible: true, rect, style };
      };

      const isGlassSurface = (el: DomElementLike): boolean => {
        let cur: DomElementLike | null | undefined = el;
        let depth = 0;
        while (cur && depth < 8) {
          const st = win.getComputedStyle!(cur);
          const bf = st.backdropFilter || st["-webkit-backdrop-filter"] || "none";
          const hasGlassClass =
            typeof cur.className === "string" && cur.className.includes("fm-glass");
          if (hasGlassClass || (bf && bf !== "none")) {
            return true;
          }
          const bg = parseRgb(st.backgroundColor);
          const elOpacity = Number(st.opacity ?? "1");
          if (bg && bg[3] >= 0.98 && elOpacity >= 0.98) {
            // Solid opaque surface (e.g. primary action button) shields text from glass backdrop.
            return false;
          }
          if (bg && bg[3] > 0.02 && bg[3] < 0.98) {
            return true;
          }
          cur = cur.parentElement;
          depth += 1;
        }
        return false;
      };

      const hasDirectTextNode = (el: DomElementLike): string => {
        if (!el.childNodes) return "";
        let acc = "";
        for (let i = 0; i < el.childNodes.length; i += 1) {
          const n = el.childNodes[i]!;
          if (n.nodeType === 3 && n.nodeValue) {
            acc += n.nodeValue;
          }
        }
        return acc.trim();
      };

      // Compute the visible intersection of an element's rect against both the viewport and
      // every ancestor scroll/clip container (`overflow: hidden | clip | auto | scroll`),
      // preventing scrolled-off rows (e.g. Explorer items beneath the bottom fold) from
      // overlapping and sampling pixels of sibling chrome such as the footer bar.
      const getVisibleClippedBox = (
        el: DomElementLike,
        rect: DomRectLike,
        style: Record<string, string>,
      ): GuardianBoundingBox | null => {
        let left = Math.max(0, rect.left);
        let top = Math.max(0, rect.top);
        let right = Math.min(innerWidth, rect.right);
        let bottom = Math.min(innerHeight, rect.bottom);
        if (style.position !== "fixed") {
          let cur = el.parentElement;
          while (cur && cur !== doc.body) {
            const st = win.getComputedStyle!(cur);
            const ox = st.overflowX || st.overflow || "visible";
            const oy = st.overflowY || st.overflow || "visible";
            const clipsX = ox === "hidden" || ox === "clip" || ox === "auto" || ox === "scroll";
            const clipsY = oy === "hidden" || oy === "clip" || oy === "auto" || oy === "scroll";
            if (clipsX || clipsY) {
              const cRect = cur.getBoundingClientRect();
              if (clipsX) {
                left = Math.max(left, cRect.left);
                right = Math.min(right, cRect.right);
              }
              if (clipsY) {
                top = Math.max(top, cRect.top);
                bottom = Math.min(bottom, cRect.bottom);
              }
              if (right <= left || bottom <= top) {
                return null;
              }
            }
            if (st.position === "fixed") {
              break;
            }
            cur = cur.parentElement;
          }
        }
        const width = right - left;
        const height = bottom - top;
        if (width <= 0 || height <= 0) {
          return null;
        }
        return { x: left, y: top, width, height };
      };

      const openModalDialogs = Array.from(
        doc.querySelectorAll?.('[role="dialog"][aria-modal="true"], [data-slot="dialog-overlay"]') ??
          [],
      ).filter((dlg) => isVisible(dlg).visible);
      const hasOpenModalDialog = openModalDialogs.length > 0;

      const glassTextTargets: GlassTextAuditTarget[] = [];
      const corruptedTexts: CorruptedTextCandidate[] = [];
      const overflowCandidates: OverflowElementCandidate[] = [];

      const allElements = Array.from(doc.body?.querySelectorAll?.("*") ?? []);
      for (const el of allElements) {
        if (
          el.closest?.("[data-testlab-overlay='true'], .cm-content, script, style, noscript, svg defs")
        ) {
          continue;
        }
        const { visible, rect, style } = isVisible(el);
        if (!visible) continue;

        const box: GuardianBoundingBox = {
          x: rect.left,
          y: rect.top,
          width: rect.width,
          height: rect.height,
        };
        let cachedVisibleBox: GuardianBoundingBox | null | undefined;
        const resolveVisibleBox = (): GuardianBoundingBox | null => {
          if (cachedVisibleBox === undefined) {
            cachedVisibleBox = getVisibleClippedBox(el, rect, style);
          }
          return cachedVisibleBox;
        };

        const directText = hasDirectTextNode(el);
        const tagLower = el.tagName.toLowerCase();
        const formVal =
          (tagLower === "input" || tagLower === "select" || tagLower === "textarea") &&
          typeof el.value === "string"
            ? el.value.trim()
            : "";

        if (directText) {
          corruptedTexts.push({ selector: describeSelector(el), text: directText, rect: box });
        }
        if (formVal) {
          corruptedTexts.push({ selector: describeSelector(el), text: formVal, rect: box });
        }

        if (
          directText.length > 0 &&
          glassTextTargets.length < 256 &&
          rect.width >= 8 &&
          rect.height >= 11 &&
          !(
            hasOpenModalDialog &&
            Boolean(el.closest?.('[aria-hidden="true"], [data-aria-hidden="true"], [inert]'))
          ) &&
          isGlassSurface(el)
        ) {
          const visibleBox = resolveVisibleBox();
          if (visibleBox !== null && visibleBox.width >= 8 && visibleBox.height >= 11) {
            const fgParsed = parseRgb(style.color);
            if (fgParsed) {
              const fontSizePx = Number.parseFloat(style.fontSize || "13") || 13;
              const fontWeight = Number.parseInt(style.fontWeight || "400", 10) || 400;
              const isLargeText = fontSizePx >= 18.66 || (fontSizePx >= 14 && fontWeight >= 700);
              glassTextTargets.push({
                selector: describeSelector(el),
                fgRgb: [fgParsed[0], fgParsed[1], fgParsed[2]],
                isLargeText,
                isSolidBackground: reducedTransparency,
                rect: visibleBox,
              });
            }
          }
        }

        const overflowX = style.overflowX || style.overflow || "visible";
        const clientW = el.clientWidth ?? Math.round(rect.width);
        const scrollW = el.scrollWidth ?? clientW;
        const isNonTextContainer =
          tagLower === "canvas" ||
          tagLower === "svg" ||
          el.getAttribute?.("role") === "tablist" ||
          el.getAttribute?.("data-slot") === "tabs-list" ||
          el.getAttribute?.("data-testid") === "viewport-3d" ||
          (typeof el.className === "string" && /\bfm-viewport-tabs__bar\b/.test(el.className)) ||
          (directText.length === 0 &&
            (el.children?.length ?? 0) >= 2 &&
            style.textOverflow !== "ellipsis" &&
            style.whiteSpace !== "nowrap" &&
            (style.display === "block" || style.display === "flex" || style.display === "grid"));
        if (
          !isNonTextContainer &&
          (overflowX === "hidden" || overflowX === "clip") &&
          clientW > 2 &&
          scrollW > clientW + 1 &&
          (directText.length > 0 || (el.textContent?.trim().length ?? 0) > 0) &&
          resolveVisibleBox() !== null
        ) {
          const overflowOwner =
            el.getAttribute?.("data-slot") === "overflow-text"
              ? el
              : (el.closest?.('[data-slot="overflow-text"]') ?? null);
          const hasExplicitEllipsis = style.textOverflow === "ellipsis";
          const parentButton = hasExplicitEllipsis ? (el.closest?.("button") ?? null) : null;
          const parentButtonTitle =
            parentButton?.getAttribute?.("title") || parentButton?.getAttribute?.("aria-label") || null;
          const isCompactMetadataTruncation =
            hasExplicitEllipsis &&
            Boolean(
              el.closest?.(
                '[role="treeitem"], .fm-inspector__breadcrumbs, .fm-inspector-section__header, .fm-inspector-section__trigger, [data-slot="inspector-section-summary"], [data-slot="select-trigger"], .fm-shortcut-list, .fm-inspector__commit-bar, .fm-ribbon-action',
              ) ||
                el.getAttribute?.("title") ||
                el.getAttribute?.("aria-label") ||
                parentButtonTitle,
            );
          const isOverflowTextSlot = overflowOwner !== null || isCompactMetadataTruncation;
          const hasFullAccessibleTitle = Boolean(
            isCompactMetadataTruncation ||
              el.getAttribute?.("title") ||
              el.getAttribute?.("aria-label") ||
              parentButtonTitle ||
              overflowOwner?.getAttribute?.("title") ||
              overflowOwner?.getAttribute?.("aria-label") ||
              overflowOwner?.getAttribute?.("data-truncated") === "true" ||
              overflowOwner?.hasAttribute?.("data-state"),
          );
          overflowCandidates.push({
            selector: describeSelector(el),
            isOverflowTextSlot,
            hasFullAccessibleTitle,
            clientWidth: clientW,
            scrollWidth: scrollW,
            rect: box,
          });
        }
      }

      const siblingContainers = Array.from(
        doc.querySelectorAll?.(
          '[role="toolbar"], header, footer, .fm-inspector-footer, [data-slot="inspector-row"], nav',
        ) ?? [],
      );
      const siblingGroups: Array<SiblingControlBox[]> = [];
      for (const container of siblingContainers) {
        const children = Array.from(container.children ?? []);
        if (children.length < 2) continue;
        const boxes: SiblingControlBox[] = [];
        for (const child of children) {
          const { visible, rect, style } = isVisible(child);
          if (!visible || style.position === "absolute" || style.position === "fixed") continue;
          boxes.push({
            selector: describeSelector(child),
            rect: { x: rect.left, y: rect.top, width: rect.width, height: rect.height },
          });
        }
        if (boxes.length >= 2) {
          siblingGroups.push(boxes);
        }
      }

      const hasDisplayNoneOrHiddenAncestor = (el: DomElementLike | null | undefined): boolean => {
        let cur = el;
        while (cur && cur !== doc.body) {
          if (cur.hasAttribute?.("hidden")) return true;
          const aStyle = win.getComputedStyle!(cur);
          if (aStyle.display === "none" || aStyle.visibility === "hidden") return true;
          cur = cur.parentElement;
        }
        return false;
      };

      const landmarkEls = Array.from(
        doc.querySelectorAll?.(
          'main, #fm-inspector, .fm-inspector, [data-testid="viewport-3d"], .tl-study-stage',
        ) ?? [],
      );
      const landmarks: LandmarkGeometryEntry[] = [];
      for (const lm of landmarkEls) {
        const style = win.getComputedStyle!(lm);
        if (style.display === "none" || style.visibility === "hidden") continue;
        const rect = lm.getBoundingClientRect();
        // Recognize intentional dock collapse (e.g. narrow-viewport PanelFrame[hidden] or explicit
        // collapsed state) without hiding genuine flex-collapse ZERO_SIZED_PANEL bugs.
        const collapsed =
          lm.hasAttribute?.("hidden") ||
          lm.getAttribute?.("aria-expanded") === "false" ||
          lm.getAttribute?.("data-collapsed") === "true" ||
          lm.getAttribute?.("data-state") === "collapsed" ||
          Boolean(
            lm.closest?.(
              '[hidden], [aria-expanded="false"], [data-collapsed="true"], [data-state="collapsed"]',
            ),
          ) ||
          hasDisplayNoneOrHiddenAncestor(lm.parentElement);
        landmarks.push({
          selector: describeSelector(lm),
          rect: { x: rect.left, y: rect.top, width: rect.width, height: rect.height },
          collapsed,
        });
      }

      // Axis-aware scrollability check: determines whether an out-of-viewport control can be
      // scrolled into view along the overflowed axis/axes (e.g. horizontal Ribbon strip or vertical
      // Inspector body) vs being trapped by a closer clipping container or non-scrollable viewport.
      const isAxisScrollable = (el: DomElementLike, rect: DomRectLike, axis: "x" | "y"): boolean => {
        let cur = el.parentElement;
        while (cur) {
          const st = win.getComputedStyle!(cur);
          const ov = axis === "x" ? (st.overflowX || st.overflow) : (st.overflowY || st.overflow);
          if (ov === "auto" || ov === "scroll") {
            return true;
          }
          if (ov === "hidden" || ov === "clip") {
            const cRect = cur.getBoundingClientRect();
            const clipsControl =
              axis === "x"
                ? cRect.right < rect.right - 1 || cRect.left > rect.left + 1
                : cRect.bottom < rect.bottom - 1 || cRect.top > rect.top + 1;
            if (clipsControl) {
              return false;
            }
          }
          cur = cur.parentElement;
        }
        return false;
      };

      const hasNonScrollableClipAncestor = (el: DomElementLike, rect: DomRectLike): boolean => {
        const outX = rect.left < -1 || rect.right > innerWidth + 1;
        const outY = rect.top < -1 || rect.bottom > innerHeight + 1;
        if (outX && !isAxisScrollable(el, rect, "x")) return true;
        if (outY && !isAxisScrollable(el, rect, "y")) return true;
        if (outX || outY) return false;
        let cur = el.parentElement;
        while (cur) {
          const st = win.getComputedStyle!(cur);
          const ox = st.overflowX || st.overflow;
          const oy = st.overflowY || st.overflow;
          if (ox === "auto" || ox === "scroll" || oy === "auto" || oy === "scroll") {
            return false;
          }
          if (ox === "hidden" || ox === "clip" || oy === "hidden" || oy === "clip") {
            return true;
          }
          cur = cur.parentElement;
        }
        return false;
      };

      const controlEls = Array.from(
        doc.querySelectorAll?.(
          'button, [role="button"], a[href], input:not([type="hidden"]), select, [role="tab"], [role="menuitem"], [role="switch"]',
        ) ?? [],
      );
      const controls: InteractiveControlLayoutEntry[] = [];
      for (const ctrl of controlEls.slice(0, 120)) {
        if (ctrl.closest?.("[data-testlab-overlay='true']")) continue;
        const ctrlTag = (ctrl.tagName || "").toLowerCase();
        const ctrlCls = typeof ctrl.className === "string" ? ctrl.className : "";
        // Skip intentionally off-screen keyboard skip-links (focused into view via Tab).
        if (/\bfm-skip-link\b/.test(ctrlCls)) continue;
        const { visible, rect } = isVisible(ctrl);
        if (!visible) continue;
        const outX = rect.left < -1 || rect.right > innerWidth + 1;
        const outY = rect.top < -1 || rect.bottom > innerHeight + 1;
        const scrollableOnOverflowAxis =
          (outX || outY) &&
          (!outX || isAxisScrollable(ctrl, rect, "x")) &&
          (!outY || isAxisScrollable(ctrl, rect, "y"));
        const inNonScrollableClip = hasNonScrollableClipAncestor(ctrl, rect);
        const inDialogOrMenu = Boolean(ctrl.closest?.('[role="dialog"], [role="menu"]'));
        const inModalOrFooter = Boolean(
          inDialogOrMenu || ctrl.closest?.(".fm-inspector-footer, footer"),
        );
        const shouldCheckOcclusion = hasOpenModalDialog ? inDialogOrMenu : inModalOrFooter;
        const isPrimary =
          inModalOrFooter ||
          (!scrollableOnOverflowAxis &&
            Boolean(
              ctrl.getAttribute?.("data-action-id") ||
                /apply|run|save|close|submit/i.test(ctrl.getAttribute?.("data-testid") ?? ""),
            ));

        let effectiveWidth = rect.width;
        let effectiveHeight = rect.height;
        // An enclosing <label> expands an <input>'s real interactive click/tap target area.
        if (
          ctrlTag === "input" &&
          ctrl.parentElement &&
          (ctrl.parentElement.tagName || "").toLowerCase() === "label"
        ) {
          const pRect = ctrl.parentElement.getBoundingClientRect();
          if (pRect.height > effectiveHeight && pRect.height <= 48) {
            effectiveHeight = pRect.height;
          }
          if (pRect.width > effectiveWidth && pRect.width <= 640) {
            effectiveWidth = pRect.width;
          }
        }

        let occludedBySelector: string | null = null;
        if (
          shouldCheckOcclusion &&
          typeof doc.elementsFromPoint === "function" &&
          rect.left >= 0 &&
          rect.top >= 0 &&
          rect.right <= innerWidth &&
          rect.bottom <= innerHeight
        ) {
          const cx = rect.left + rect.width / 2;
          const cy = rect.top + rect.height / 2;
          const hits = doc.elementsFromPoint(cx, cy).filter(
            (h) => !h.closest?.("[data-testlab-overlay='true']"),
          );
          const topHit = hits[0];
          if (
            topHit &&
            topHit !== ctrl &&
            !ctrl.contains?.(topHit) &&
            !topHit.contains?.(ctrl)
          ) {
            occludedBySelector = describeSelector(topHit);
          }
        }

        controls.push({
          selector: describeSelector(ctrl),
          rect: { x: rect.left, y: rect.top, width: effectiveWidth, height: effectiveHeight },
          isPrimary,
          inNonScrollableOverflowHidden: inNonScrollableClip,
          occludedBySelector,
        });
      }

      // Engine 4: WebGL2 canvas + ECharts 2D health
      // Strictly scope WebGL canvas probing to [data-testid="viewport-3d"] canvas so 2D ECharts /
      // Planar canvases are never probed with getContext("webgl2") (which returns null on "2d"
      // canvases or permanently locks uninitialized canvases away from "2d").
      const viewport3dEl = doc.querySelector?.('[data-testid="viewport-3d"]') ?? null;
      const canvas = doc.querySelector?.('[data-testid="viewport-3d"] canvas') ?? null;
      if (canvas && !canvas.__fmvLostListenerAttached && typeof canvas.addEventListener === "function") {
        canvas.__fmvLostListenerAttached = true;
        canvas.addEventListener("webglcontextlost", () => {
          win.__fmvWebglContextLostCount = (win.__fmvWebglContextLostCount ?? 0) + 1;
        });
      }

      let webglHealth: WebGlHealthProbeSnapshot | null =
        win.__FULLMAG_TEST_HOOKS__?.getWebGLHealth?.() ?? null;
      let canvasRect: GuardianBoundingBox | null = null;
      if (canvas) {
        const cVis = isVisible(canvas);
        if (cVis.visible) {
          canvasRect = {
            x: cVis.rect.left,
            y: cVis.rect.top,
            width: cVis.rect.width,
            height: cVis.rect.height,
          };
          if (!webglHealth && typeof canvas.getContext === "function") {
            const gl = canvas.getContext("webgl2") ?? canvas.getContext("webgl");
            if (!gl) {
              webglHealth = {
                hasContext: false,
                isContextLost: false,
                renderer: "",
                drawingBuffer: [0, 0],
              };
            } else {
              let renderer = "";
              try {
                const dbg = gl.getExtension?.("WEBGL_debug_renderer_info");
                const rawRenderer =
                  dbg && typeof dbg.UNMASKED_RENDERER_WEBGL === "number"
                    ? gl.getParameter?.(dbg.UNMASKED_RENDERER_WEBGL)
                    : gl.getParameter?.(gl.RENDERER ?? 0x1f01);
                if (typeof rawRenderer === "string") {
                  renderer = rawRenderer;
                }
              } catch {
                renderer = "";
              }
              webglHealth = {
                hasContext: true,
                isContextLost: Boolean(gl.isContextLost()),
                renderer,
                drawingBuffer: [gl.drawingBufferWidth || 0, gl.drawingBufferHeight || 0],
              };
            }
          }
        }
      }

      const primitiveObjCount = Number(
        viewport3dEl?.getAttribute?.("data-primitive-object-count") ?? "0",
      );
      const fdmModelCount = Number(
        viewport3dEl?.getAttribute?.("data-fdm-model-count") ?? "0",
      );
      const hasViewportBounds =
        Boolean((viewport3dEl?.getAttribute?.("data-viewport-bounds") ?? "").trim()) ||
        Boolean((viewport3dEl?.getAttribute?.("data-fdm-domain-bounds") ?? "").trim());
      const hasExplorerModelObjects =
        (doc.querySelectorAll?.('[data-node-id^="model:object:"]').length ?? 0) > 0;

      const hasNonEmptyScene =
        canvasRect !== null &&
        !doc.querySelector?.('[data-state="no-session"]') &&
        ((Number.isFinite(primitiveObjCount) && primitiveObjCount > 0) ||
          (Number.isFinite(fdmModelCount) && fdmModelCount > 0) ||
          hasViewportBounds ||
          hasExplorerModelObjects);

      const chartContainers = Array.from(
        doc.querySelectorAll?.(
          '[_echarts_instance_], [data-echarts="true"], [data-slot="scientific-chart"]',
        ) ?? [],
      );
      const charts: ScientificChartHealthEntry[] = [];
      for (const chartEl of chartContainers) {
        const { visible, rect } = isVisible(chartEl);
        if (!visible) continue;
        const hasDataAttr = chartEl.getAttribute?.("data-has-series") !== "false";
        const surface = chartEl.querySelector?.("canvas, svg");
        const sRect = surface ? surface.getBoundingClientRect() : null;
        charts.push({
          selector: describeSelector(chartEl),
          hasSeriesData: hasDataAttr,
          hasNonEmptySurface: Boolean(sRect && sRect.width > 8 && sRect.height > 8),
          rect: { x: rect.left, y: rect.top, width: rect.width, height: rect.height },
        });
      }

      // Engine 5: Stuck loading indicators (> 5 000 ms)
      const nowMs = Date.now();
      const busyEls = Array.from(
        doc.querySelectorAll?.('[aria-busy="true"], .fm-skeleton') ?? [],
      );
      const stuckLoadingSelectors: string[] = [];
      for (const busyEl of busyEls) {
        const { visible } = isVisible(busyEl);
        if (!visible) {
          delete busyEl.__fmvBusySinceMs;
          continue;
        }
        if (typeof busyEl.__fmvBusySinceMs !== "number") {
          busyEl.__fmvBusySinceMs = nowMs;
        } else if (nowMs - busyEl.__fmvBusySinceMs > 5000) {
          stuckLoadingSelectors.push(describeSelector(busyEl));
        }
      }

      return {
        innerWidth,
        innerHeight,
        scrollWidth,
        isCoarsePointer,
        theme,
        reducedTransparency,
        glassTextTargets,
        corruptedTexts,
        overflowCandidates,
        siblingGroups,
        landmarks,
        controls,
        hasNonEmptyScene,
        webglContextLostCount: win.__fmvWebglContextLostCount ?? 0,
        webglHealth,
        canvasRect,
        charts,
        frameDeltasMs,
        stuckLoadingSelectors,
      };
    },
    { guardianOp: "collectDomAudit" as const },
  );

  if (evaluated && typeof evaluated === "object" && "innerWidth" in evaluated) {
    return evaluated as CollectedDomAuditPayload;
  }

  return {
    innerWidth: fallbackViewport.width,
    innerHeight: fallbackViewport.height,
    scrollWidth: fallbackViewport.width,
    isCoarsePointer: fallbackViewport.width <= 1024,
    theme: fallbackState.theme,
    reducedTransparency: fallbackState.reducedTransparency,
    glassTextTargets: [],
    corruptedTexts: [],
    overflowCandidates: [],
    siblingGroups: [],
    landmarks: [],
    controls: [],
    hasNonEmptyScene: false,
    webglContextLostCount: 0,
    webglHealth: null,
    canvasRect: null,
    charts: [],
    frameDeltasMs: [],
    stuckLoadingSelectors: [],
  };
}

function summarizeVisualHygieneStatus(
  failedCount: number,
  warningCount: number,
): VisualHygieneStatus {
  if (failedCount > 0) return "failed";
  if (warningCount > 0) return "warning";
  return "clean";
}

function persistCumulativeGuardianReport(
  artifactDir: string,
  stageReport: GuardianReport,
): void {
  const reportPath = path.join(artifactDir, "guardian-report.json");
  let mergedReport: GuardianReport = stageReport;

  if (existsSync(reportPath)) {
    try {
      const prev = JSON.parse(readFileSync(reportPath, "utf8")) as GuardianReport;
      if (
        prev &&
        typeof prev === "object" &&
        Array.isArray(prev.findings) &&
        Array.isArray(prev.matrix)
      ) {
        const currentStageId = stageReport.stage_id;
        const retainedFindings = currentStageId
          ? prev.findings.filter((f) => f.stage_id !== currentStageId)
          : prev.findings;
        const retainedMatrix = currentStageId
          ? prev.matrix.filter((m) => m.stage_id !== currentStageId)
          : prev.matrix;
        const prevShots = Array.isArray(prev.annotated_screenshots)
          ? prev.annotated_screenshots
          : [];
        const allScreenshots = Array.from(
          new Set([...prevShots, ...(stageReport.annotated_screenshots ?? [])]),
        );

        const combinedFindings = [...retainedFindings, ...stageReport.findings];
        const combinedMatrix = [...retainedMatrix, ...stageReport.matrix];
        const failedCount = combinedFindings.filter((f) => f.severity === "failed").length;
        const warningCount = combinedFindings.filter((f) => f.severity === "warning").length;
        const status = summarizeVisualHygieneStatus(failedCount, warningCount);

        mergedReport = {
          schema_version: "fullmagvalid/guardian-report-v1",
          stage_id: stageReport.stage_id,
          mode: stageReport.mode,
          status,
          visual_hygiene: status,
          failed_count: failedCount,
          warning_count: warningCount,
          findings: combinedFindings,
          matrix: combinedMatrix,
          annotated_screenshots: allScreenshots,
          generated_at: stageReport.generated_at,
        };
      }
    } catch {
      mergedReport = stageReport;
    }
  }

  writeFileSync(reportPath, `${JSON.stringify(mergedReport, null, 2)}\n`, "utf8");
}

interface SavedFrameElementSizing {
  readonly width: number;
  readonly height: number;
  readonly attrWidth: string | null;
  readonly attrHeight: string | null;
  readonly styleWidth: string;
  readonly styleHeight: string;
  readonly styleMinWidth: string;
  readonly styleMaxWidth: string;
  readonly styleMinHeight: string;
  readonly styleMaxHeight: string;
}

async function captureFrameElementSizing(
  target: Page | Frame,
  fallback: { readonly width: number; readonly height: number },
): Promise<SavedFrameElementSizing | null> {
  if (!isFrameTarget(target)) return null;
  try {
    const handle = await target.frameElement();
    const evaluable = handle as unknown as {
      evaluate?: (
        fn: (el: unknown, arg: unknown) => SavedFrameElementSizing,
        arg: unknown,
      ) => Promise<SavedFrameElementSizing>;
    };
    if (typeof evaluable.evaluate !== "function") {
      return {
        width: fallback.width,
        height: fallback.height,
        attrWidth: String(fallback.width),
        attrHeight: String(fallback.height),
        styleWidth: "",
        styleHeight: "",
        styleMinWidth: "",
        styleMaxWidth: "",
        styleMinHeight: "",
        styleMaxHeight: "",
      };
    }
    const captured = await evaluable.evaluate(
      (rawEl) => {
        const el = rawEl as {
          getAttribute?: (k: string) => string | null;
          style?: Record<string, string>;
        };
        return {
          width: 0,
          height: 0,
          attrWidth: el?.getAttribute?.("width") ?? null,
          attrHeight: el?.getAttribute?.("height") ?? null,
          styleWidth: el?.style?.width ?? "",
          styleHeight: el?.style?.height ?? "",
          styleMinWidth: el?.style?.minWidth ?? "",
          styleMaxWidth: el?.style?.maxWidth ?? "",
          styleMinHeight: el?.style?.minHeight ?? "",
          styleMaxHeight: el?.style?.maxHeight ?? "",
        };
      },
      { guardianFrameResizeOp: "inspect" },
    );
    return {
      ...(captured ?? {
        attrWidth: null,
        attrHeight: null,
        styleWidth: "",
        styleHeight: "",
        styleMinWidth: "",
        styleMaxWidth: "",
        styleMinHeight: "",
        styleMaxHeight: "",
      }),
      width: fallback.width,
      height: fallback.height,
    };
  } catch {
    return null;
  }
}

async function resizeModeAFrameElement(
  target: Page | Frame,
  width: number,
  height: number,
): Promise<void> {
  if (!isFrameTarget(target)) return;
  try {
    const handle = await target.frameElement();
    const evaluable = handle as unknown as {
      evaluate?: (fn: (el: unknown, arg: { width: number; height: number }) => void, arg: unknown) => Promise<unknown>;
    };
    if (typeof evaluable.evaluate !== "function") return;
    await evaluable.evaluate(
      (rawEl, dims) => {
        const el = rawEl as {
          setAttribute?: (k: string, v: string) => void;
          style?: Record<string, string>;
        };
        el?.setAttribute?.("width", String(dims.width));
        el?.setAttribute?.("height", String(dims.height));
        if (el?.style) {
          el.style.width = `${dims.width}px`;
          el.style.height = `${dims.height}px`;
          el.style.minWidth = `${dims.width}px`;
          el.style.maxWidth = `${dims.width}px`;
          el.style.minHeight = `${dims.height}px`;
          el.style.maxHeight = `${dims.height}px`;
        }
      },
      { guardianFrameResizeOp: "resize", width, height },
    );
  } catch {
    // Non-fatal if frame detached.
  }
}

async function restoreModeAFrameElement(
  target: Page | Frame,
  snapshot: SavedFrameElementSizing | null,
): Promise<void> {
  if (!isFrameTarget(target) || !snapshot) return;
  try {
    const handle = await target.frameElement();
    const evaluable = handle as unknown as {
      evaluate?: (
        fn: (el: unknown, arg: { snapshot: SavedFrameElementSizing }) => void,
        arg: unknown,
      ) => Promise<unknown>;
    };
    if (typeof evaluable.evaluate !== "function") return;
    await evaluable.evaluate(
      (rawEl, payload) => {
        const snap = payload.snapshot;
        const el = rawEl as {
          setAttribute?: (k: string, v: string) => void;
          removeAttribute?: (k: string) => void;
          style?: Record<string, string>;
        };
        if (snap.attrWidth !== null) {
          el?.setAttribute?.("width", snap.attrWidth);
        } else {
          el?.removeAttribute?.("width");
        }
        if (snap.attrHeight !== null) {
          el?.setAttribute?.("height", snap.attrHeight);
        } else {
          el?.removeAttribute?.("height");
        }
        if (el?.style) {
          el.style.width = snap.styleWidth;
          el.style.height = snap.styleHeight;
          el.style.minWidth = snap.styleMinWidth;
          el.style.maxWidth = snap.styleMaxWidth;
          el.style.minHeight = snap.styleMinHeight;
          el.style.maxHeight = snap.styleMaxHeight;
        }
      },
      { guardianFrameResizeOp: "restore", snapshot },
    );
  } catch {
    // Non-fatal during teardown.
  }
}

export class GuardianSuite {
  static async run(
    target: Page | Frame,
    options: GuardianSuiteRunOptions,
  ): Promise<GuardianReport> {
    const page: Page = isFrameTarget(target) ? target.page() : target;
    mkdirSync(options.artifactDir, { recursive: true });

    const initialOuterViewport = page.viewportSize() ?? { width: 1440, height: 900 };
    const initialIframeCtx = await resolveIframeContext(page, target);
    const isChildFrame = isFrameTarget(target) && initialIframeCtx.iframeOffsetRect !== null;
    const initialTargetViewport =
      isChildFrame && initialIframeCtx.iframeOffsetRect
        ? {
            width: Math.max(1, Math.round(initialIframeCtx.iframeOffsetRect.width)),
            height: Math.max(1, Math.round(initialIframeCtx.iframeOffsetRect.height)),
          }
        : {
            width: initialOuterViewport.width,
            height: initialOuterViewport.height,
          };

    const extraChromeWidth = isChildFrame
      ? Math.max(0, initialOuterViewport.width - initialTargetViewport.width)
      : 0;
    const extraChromeHeight = isChildFrame
      ? Math.max(0, initialOuterViewport.height - initialTargetViewport.height)
      : 0;

    const savedFrameSizing =
      isChildFrame && options.mode === "full_matrix"
        ? await captureFrameElementSizing(target, initialTargetViewport)
        : null;

    const initialState = await readTargetState(target);

    let ephemeralCollector: RuntimeHygieneCollector | null = null;
    const runtimeCollector =
      options.runtimeCollector ??
      (() => {
        ephemeralCollector = RuntimeHygieneCollector.attach(page, {
          expectedConsoleErrors: options.policy?.expected_console_errors,
          expectedHttpErrors: options.policy?.expected_http_errors,
          seedKind: options.seedKind,
        });
        return ephemeralCollector;
      })();

    interface SweepCell {
      readonly viewportLabel: string;
      readonly width: number;
      readonly height: number;
      readonly theme: GuardianTheme;
      readonly reducedTransparency: boolean;
    }

    const cells: SweepCell[] = [];
    if (options.mode === "quick") {
      cells.push({
        viewportLabel: `${initialTargetViewport.width}x${initialTargetViewport.height}`,
        width: initialTargetViewport.width,
        height: initialTargetViewport.height,
        theme: initialState.theme,
        reducedTransparency: initialState.reducedTransparency,
      });
    } else {
      const viewports =
        options.policy?.viewports && options.policy.viewports.length > 0
          ? options.policy.viewports
          : DEFAULT_GUARDIAN_MATRIX_VIEWPORTS;
      const themes =
        options.policy?.themes && options.policy.themes.length > 0
          ? options.policy.themes
          : DEFAULT_GUARDIAN_MATRIX_THEMES;

      for (const vpSpec of viewports) {
        const { width, height } = parseViewportSpec(vpSpec);
        const viewportLabel = `${width}x${height}`;
        for (const theme of themes) {
          cells.push({
            viewportLabel,
            width,
            height,
            theme,
            reducedTransparency: false,
          });
        }
      }

      if (options.policy?.check_reduced_transparency) {
        const primarySpec = viewports[0]!;
        const { width, height } = parseViewportSpec(primarySpec);
        const viewportLabel = `${width}x${height}`;
        for (const theme of themes) {
          cells.push({
            viewportLabel,
            width,
            height,
            theme,
            reducedTransparency: true,
          });
        }
      }
    }

    let mutationViolationError: Error | null = null;
    const onMatrixRequest = (req: { method: () => string; url: () => string }) => {
      if (mutationViolationError) return;
      const method = req.method();
      const url = req.url();
      if (!isAllowedMatrixReadOnlyMutationRequest(method, url)) {
        mutationViolationError = new Error(
          `GUARDIAN_MATRIX_MUTATION_VIOLATION: Forbidden ${method.toUpperCase()} request to ${url} during read-only Guardian full_matrix sweep.`,
        );
      }
    };

    const emitter = page as unknown as {
      on?: (event: string, listener: (...args: any[]) => void) => void;
      off?: (event: string, listener: (...args: any[]) => void) => void;
      removeListener?: (event: string, listener: (...args: any[]) => void) => void;
    };

    if (options.mode === "full_matrix") {
      emitter.on?.("request", onMatrixRequest);
    }

    const allFindings: GuardianFinding[] = [];
    const matrixEntries: GuardianStageMatrixEntry[] = [];
    const annotatedScreenshots: string[] = [];
    const writtenHeatmapPaths = new Set<string>();
    let sawHealthyWebGlContext = false;
    let seenSoftwareWebGl = PAGE_SOFTWARE_WEBGL_CACHE.get(page) === true;
    let sweepCompletedWithoutThrow = false;
    let preRestoreLostCount = 0;
    let preRestoreIsContextLost = false;

    try {
      for (const cell of cells) {
        const passStartMs = Date.now();

        if (options.mode === "full_matrix") {
          const desiredOuterW = cell.width + extraChromeWidth;
          const desiredOuterH = cell.height + extraChromeHeight;
          const curVp = page.viewportSize();
          if (!curVp || curVp.width !== desiredOuterW || curVp.height !== desiredOuterH) {
            await page.setViewportSize({ width: desiredOuterW, height: desiredOuterH });
          }
          if (isChildFrame) {
            await resizeModeAFrameElement(target, cell.width, cell.height);
          }
          if (mutationViolationError) {
            throw mutationViolationError;
          }
          await applyTargetState(page, target, {
            theme: cell.theme,
            reducedTransparency: cell.reducedTransparency,
          });
          if (mutationViolationError) {
            throw mutationViolationError;
          }
        }

        const { iframeOffsetRect, iframeSelector } = await resolveIframeContext(page, target);
        const domAudit = await collectDomAuditFromTarget(
          target,
          { width: cell.width, height: cell.height },
          { theme: cell.theme, reducedTransparency: cell.reducedTransparency },
        );

        preRestoreLostCount = domAudit.webglContextLostCount;
        preRestoreIsContextLost = domAudit.webglHealth?.isContextLost === true;
        if (
          domAudit.webglHealth?.hasContext === true &&
          domAudit.webglHealth.isContextLost === false
        ) {
          sawHealthyWebGlContext = true;
        }
        const rendererName = domAudit.webglHealth?.renderer ?? "";
        if (/swiftshader|llvmpipe|software/i.test(rendererName)) {
          seenSoftwareWebGl = true;
          PAGE_SOFTWARE_WEBGL_CACHE.set(page, true);
        } else if (rendererName.trim().length > 0) {
          seenSoftwareWebGl = false;
          PAGE_SOFTWARE_WEBGL_CACHE.set(page, false);
        }

        if (mutationViolationError) {
          throw mutationViolationError;
        }

        // Capture a single target-scoped screenshot per pass when pixel sampling (glass contrast or
        // 3D canvas entropy) is needed, slicing regions in memory via cropPngRgba (`Minor #1`).
        const needsPixelSampling =
          domAudit.glassTextTargets.length > 0 ||
          (domAudit.hasNonEmptyScene && domAudit.canvasRect !== null);

        let passBasePng: Buffer | null = null;
        let passBaseOrigin: { readonly x: number; readonly y: number } | null = null;
        let preCapturedTargetImage: DecodedPngImage | null = null;

        if (needsPixelSampling) {
          const outerVp = page.viewportSize() ?? {
            width: cell.width + extraChromeWidth,
            height: cell.height + extraChromeHeight,
          };
          let targetShotClip: GuardianBoundingBox | undefined;
          if (iframeOffsetRect) {
            const clipX = Math.max(0, Math.round(iframeOffsetRect.x));
            const clipY = Math.max(0, Math.round(iframeOffsetRect.y));
            const clipW = Math.min(outerVp.width - clipX, Math.round(iframeOffsetRect.width));
            const clipH = Math.min(outerVp.height - clipY, Math.round(iframeOffsetRect.height));
            if (clipW >= 2 && clipH >= 2) {
              targetShotClip = { x: clipX, y: clipY, width: clipW, height: clipH };
              passBaseOrigin = { x: clipX, y: clipY };
            }
          }
          try {
            passBasePng = await page.screenshot(
              targetShotClip ? { clip: targetShotClip } : undefined,
            );
            const decoded = decodePngRgba(passBasePng);
            if (decoded.width >= cell.width && decoded.height >= cell.height) {
              preCapturedTargetImage = decoded;
            }
          } catch {
            passBasePng = null;
            preCapturedTargetImage = null;
          }
        }

        // Engine 1: WCAG 2.2 AA + Glass p10/p90 Contrast
        const contrastFindings = await runContrastAndGlassEngine(
          page,
          target,
          domAudit.glassTextTargets,
          {
            stageId: options.stageId,
            viewport: cell.viewportLabel,
            theme: cell.theme,
            reducedTransparency: cell.reducedTransparency,
            iframeOffsetRect,
            iframeSelector,
            skipAxeScan: options.skipAxeScan,
            preCapturedTargetImage,
            expectedTargetViewport: { width: cell.width, height: cell.height },
          },
        );

        // Engine 2: Text Corruption, OverflowText & Sibling AABB Collisions
        const textFindings = evaluateTextCollisionSnapshot(
          {
            corruptedTexts: domAudit.corruptedTexts,
            overflowCandidates: domAudit.overflowCandidates,
            siblingGroups: domAudit.siblingGroups,
          },
          {
            stageId: options.stageId,
            viewport: cell.viewportLabel,
            theme: cell.theme,
            reducedTransparency: cell.reducedTransparency,
            iframeOffsetRect,
          },
        );

        // Engine 3: Horizontal Overflow, Starved Landmarks, Occlusion & Tap Targets
        const layoutFindings = evaluateLayoutOcclusionSnapshot(
          {
            innerWidth: domAudit.innerWidth,
            innerHeight: domAudit.innerHeight,
            scrollWidth: domAudit.scrollWidth,
            isCoarsePointer: domAudit.isCoarsePointer,
            landmarks: domAudit.landmarks,
            controls: domAudit.controls,
          },
          {
            stageId: options.stageId,
            viewport: cell.viewportLabel,
            theme: cell.theme,
            reducedTransparency: cell.reducedTransparency,
            iframeOffsetRect,
          },
        );

        // Engine 4: WebGL2 Context/Buffer/Entropy, ECharts & Frame-Time Stall Budget
        let canvasPngBuffer: Buffer | null = null;
        let canvasDecodedImage: DecodedPngImage | null = null;
        if (domAudit.hasNonEmptyScene && domAudit.canvasRect) {
          if (preCapturedTargetImage && cell.width > 0 && cell.height > 0) {
            const scaleX = preCapturedTargetImage.width / cell.width;
            const scaleY = preCapturedTargetImage.height / cell.height;
            const cx = Math.max(0, Math.round(domAudit.canvasRect.x * scaleX));
            const cy = Math.max(0, Math.round(domAudit.canvasRect.y * scaleY));
            const cw = Math.min(
              preCapturedTargetImage.width - cx,
              Math.round(domAudit.canvasRect.width * scaleX),
            );
            const ch = Math.min(
              preCapturedTargetImage.height - cy,
              Math.round(domAudit.canvasRect.height * scaleY),
            );
            if (cw >= 2 && ch >= 2) {
              canvasDecodedImage = cropPngRgba(preCapturedTargetImage, {
                x: cx,
                y: cy,
                width: cw,
                height: ch,
              });
            }
          }

          if (!canvasDecodedImage) {
            const rawCanvasClip = resolveTargetScreenshotClip(domAudit.canvasRect, iframeOffsetRect);
            const vp = page.viewportSize() ?? {
              width: cell.width + extraChromeWidth,
              height: cell.height + extraChromeHeight,
            };
            const clipX = Math.max(0, Math.round(rawCanvasClip.x));
            const clipY = Math.max(0, Math.round(rawCanvasClip.y));
            const clipW = Math.min(vp.width - clipX, Math.round(rawCanvasClip.width));
            const clipH = Math.min(vp.height - clipY, Math.round(rawCanvasClip.height));
            if (clipW >= 2 && clipH >= 2) {
              try {
                canvasPngBuffer = await page.screenshot({
                  clip: { x: clipX, y: clipY, width: clipW, height: clipH },
                });
              } catch {
                canvasPngBuffer = null;
              }
            }
          }
        }

        const viewportFindings = evaluateViewportHealthSnapshot(
          {
            hasNonEmptyScene: domAudit.hasNonEmptyScene,
            webglContextLostCount: domAudit.webglContextLostCount,
            webglHealth: domAudit.webglHealth,
            canvasRect: domAudit.canvasRect,
            canvasPngBuffer,
            canvasDecodedImage,
            charts: domAudit.charts,
            frameDeltasMs: domAudit.frameDeltasMs,
          },
          {
            stageId: options.stageId,
            viewport: cell.viewportLabel,
            theme: cell.theme,
            reducedTransparency: cell.reducedTransparency,
            iframeOffsetRect,
            isSoftwareWebGl: seenSoftwareWebGl || undefined,
          },
        );

        // Engine 5: Runtime Console / PageError / HTTP 4xx-5xx Allowlist / Stuck Spinners / Inspector Root
        const runtimeFindings = runtimeCollector.consumeNewFindings({
          stageId: options.stageId,
          viewport: cell.viewportLabel,
          theme: cell.theme,
          reducedTransparency: cell.reducedTransparency,
          seedKind: options.seedKind,
          expectedConsoleErrors: options.policy?.expected_console_errors,
          expectedHttpErrors: options.policy?.expected_http_errors,
          stuckLoadingSelectors: domAudit.stuckLoadingSelectors,
          iframeOffsetRect,
        });

        if (mutationViolationError) {
          throw mutationViolationError;
        }

        const rawPassFindings = [
          ...contrastFindings,
          ...textFindings,
          ...layoutFindings,
          ...viewportFindings,
          ...runtimeFindings,
        ];

        const annotatedPassFindings: GuardianFinding[] = rawPassFindings.map((finding, idx) => ({
          ...finding,
          screenshot_annotation_id: `#${idx + 1}`,
        }));

        let heatmapRelName: string | null = null;
        if (annotatedPassFindings.length > 0) {
          const canonicalName = `guardian-${options.stageId}-${cell.viewportLabel}-${cell.theme}.png`;
          const fileName =
            cell.reducedTransparency && writtenHeatmapPaths.has(canonicalName)
              ? `guardian-${options.stageId}-${cell.viewportLabel}-${cell.theme}-reduced-transparency.png`
              : canonicalName;
          const outPath = path.join(options.artifactDir, fileName);

          try {
            let baseShotForHeatmap = passBasePng;
            let originForHeatmap = passBaseOrigin;
            if (!baseShotForHeatmap) {
              if (iframeOffsetRect) {
                const outerVp = page.viewportSize() ?? {
                  width: cell.width + extraChromeWidth,
                  height: cell.height + extraChromeHeight,
                };
                const clipX = Math.max(0, Math.round(iframeOffsetRect.x));
                const clipY = Math.max(0, Math.round(iframeOffsetRect.y));
                const clipW = Math.min(outerVp.width - clipX, Math.round(iframeOffsetRect.width));
                const clipH = Math.min(outerVp.height - clipY, Math.round(iframeOffsetRect.height));
                if (clipW >= 2 && clipH >= 2) {
                  baseShotForHeatmap = await page.screenshot({
                    clip: { x: clipX, y: clipY, width: clipW, height: clipH },
                  });
                  originForHeatmap = { x: clipX, y: clipY };
                }
              }
              if (!baseShotForHeatmap) {
                baseShotForHeatmap = await page.screenshot();
                originForHeatmap = null;
              }
            }
            const heatmapPng = renderGuardianHeatmapPng(
              baseShotForHeatmap,
              annotatedPassFindings,
              { coordinateOrigin: originForHeatmap },
            );
            writeFileSync(outPath, heatmapPng);
            writtenHeatmapPaths.add(fileName);
            annotatedScreenshots.push(fileName);
            heatmapRelName = fileName;
          } catch {
            heatmapRelName = null;
          }
        }

        allFindings.push(...annotatedPassFindings);

        const cellFailedCount = annotatedPassFindings.filter((f) => f.severity === "failed").length;
        const cellWarningCount = annotatedPassFindings.filter(
          (f) => f.severity === "warning",
        ).length;
        const cellStatus = summarizeVisualHygieneStatus(cellFailedCount, cellWarningCount);

        matrixEntries.push({
          stage_id: options.stageId,
          viewport: cell.viewportLabel,
          theme: cell.theme,
          reduced_transparency: cell.reducedTransparency,
          status: cellStatus,
          findings_count: annotatedPassFindings.length,
          failed_count: cellFailedCount,
          warning_count: cellWarningCount,
          duration_ms: Math.max(0, Date.now() - passStartMs),
          annotated_screenshot_path: heatmapRelName,
        });
      }
      sweepCompletedWithoutThrow = true;
    } finally {
      if (options.mode === "full_matrix") {
        const remove = emitter.off?.bind(emitter) ?? emitter.removeListener?.bind(emitter);
        remove?.("request", onMatrixRequest);

        if (isChildFrame) {
          await restoreModeAFrameElement(target, savedFrameSizing).catch(() => {});
        }
        await page
          .setViewportSize({
            width: initialOuterViewport.width,
            height: initialOuterViewport.height,
          })
          .catch(() => {});
        await applyTargetState(page, target, initialState).catch(() => {});

        if (sweepCompletedWithoutThrow && sawHealthyWebGlContext) {
          try {
            const restoredAudit = await collectDomAuditFromTarget(
              target,
              initialTargetViewport,
              initialState,
            );
            if (
              restoredAudit.webglContextLostCount > preRestoreLostCount ||
              (!preRestoreIsContextLost && restoredAudit.webglHealth?.isContextLost === true)
            ) {
              allFindings.push({
                engine: "viewport_health",
                code: "WEBGL_CONTEXT_LOST_AFTER_MATRIX_RESTORE",
                severity: "failed",
                viewport: `${initialTargetViewport.width}x${initialTargetViewport.height}`,
                theme: initialState.theme,
                reduced_transparency: initialState.reducedTransparency,
                stage_id: options.stageId,
                selector: "[data-testid='viewport-3d'] canvas",
                bounding_box: null,
                measured_value: "isContextLost=true",
                threshold_value: "isContextLost=false",
                message:
                  "WebGL2 context was lost when restoring original viewport and theme after Guardian full_matrix sweep",
                screenshot_annotation_id: null,
              });
            }
          } catch {
            // Ignore teardown probe error if page closed externally.
          }
        }
      }
      ephemeralCollector?.detach();
    }

    const failedCount = allFindings.filter((f) => f.severity === "failed").length;
    const warningCount = allFindings.filter((f) => f.severity === "warning").length;
    const status = summarizeVisualHygieneStatus(failedCount, warningCount);

    const report: GuardianReport = {
      schema_version: "fullmagvalid/guardian-report-v1",
      stage_id: options.stageId,
      mode: options.mode,
      status,
      visual_hygiene: status,
      failed_count: failedCount,
      warning_count: warningCount,
      findings: allFindings,
      matrix: matrixEntries,
      annotated_screenshots: annotatedScreenshots,
      generated_at: new Date().toISOString(),
    };

    persistCumulativeGuardianReport(options.artifactDir, report);
    return report;
  }
}
