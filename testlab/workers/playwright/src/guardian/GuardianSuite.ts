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
  // Benign client visualization frame ACKs are explicitly exempted by Spec §4.1.
  if (pathname.includes("/client-acks") || pathname.endsWith("/visualization/ack")) {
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
          querySelector?: (s: string) => DomElementLike | null;
          querySelectorAll?: (s: string) => ArrayLike<DomElementLike>;
          elementsFromPoint?: (x: number, y: number) => DomElementLike[];
        };
      };

      const doc = win.document;
      if (!doc || !doc.documentElement || typeof win.getComputedStyle !== "function") {
        return null;
      }

      // Settle ResizeObserver + 2 animation frames and record frame delta samples.
      const frameDeltasMs: number[] = [];
      if (typeof win.requestAnimationFrame === "function") {
        await new Promise<void>((resolve) => {
          const t0 = win.performance?.now() ?? Date.now();
          win.requestAnimationFrame!((t1) => {
            const now1 = typeof t1 === "number" ? t1 : (win.performance?.now() ?? Date.now());
            frameDeltasMs.push(Math.max(0, now1 - t0));
            win.requestAnimationFrame!((t2) => {
              const now2 = typeof t2 === "number" ? t2 : (win.performance?.now() ?? Date.now());
              frameDeltasMs.push(Math.max(0, now2 - now1));
              resolve();
            });
          });
        });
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

      const isVisible = (el: DomElementLike): { visible: boolean; rect: DomRectLike; style: Record<string, string> } => {
        const style = win.getComputedStyle!(el);
        const rect = el.getBoundingClientRect();
        if (
          style.display === "none" ||
          style.visibility === "hidden" ||
          Number(style.opacity ?? "1") === 0 ||
          rect.width <= 0 ||
          rect.height <= 0
        ) {
          return { visible: false, rect, style };
        }
        return { visible: true, rect, style };
      };

      const isGlassSurface = (el: DomElementLike): boolean => {
        let cur: DomElementLike | null | undefined = el;
        let depth = 0;
        while (cur && depth < 8) {
          if (typeof cur.className === "string" && cur.className.includes("fm-glass")) {
            return true;
          }
          const st = win.getComputedStyle!(cur);
          const bf = st.backdropFilter || st["-webkit-backdrop-filter"] || "none";
          if (bf && bf !== "none") {
            return true;
          }
          const bg = parseRgb(st.backgroundColor);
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
          glassTextTargets.length < 24 &&
          rect.right > 0 &&
          rect.bottom > 0 &&
          rect.left < innerWidth &&
          rect.top < innerHeight &&
          isGlassSurface(el)
        ) {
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
              rect: box,
            });
          }
        }

        const overflowX = style.overflowX || style.overflow || "visible";
        const clientW = el.clientWidth ?? Math.round(rect.width);
        const scrollW = el.scrollWidth ?? clientW;
        if (
          (overflowX === "hidden" || overflowX === "clip") &&
          clientW > 0 &&
          scrollW > clientW + 1 &&
          (directText.length > 0 || (el.textContent?.trim().length ?? 0) > 0)
        ) {
          const overflowOwner =
            el.getAttribute?.("data-slot") === "overflow-text"
              ? el
              : (el.closest?.('[data-slot="overflow-text"]') ?? null);
          const isOverflowTextSlot = overflowOwner !== null;
          const hasFullAccessibleTitle = Boolean(
            el.getAttribute?.("title") ||
              el.getAttribute?.("aria-label") ||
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
        const collapsed =
          lm.getAttribute?.("aria-expanded") === "false" ||
          lm.getAttribute?.("data-collapsed") === "true" ||
          lm.getAttribute?.("data-state") === "collapsed";
        landmarks.push({
          selector: describeSelector(lm),
          rect: { x: rect.left, y: rect.top, width: rect.width, height: rect.height },
          collapsed,
        });
      }

      const hasNonScrollableClipAncestor = (el: DomElementLike): boolean => {
        let cur = el.parentElement;
        while (cur && cur !== doc.body) {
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
        return true;
      };

      const controlEls = Array.from(
        doc.querySelectorAll?.(
          'button, [role="button"], a[href], input:not([type="hidden"]), select, [role="tab"], [role="menuitem"], [role="switch"]',
        ) ?? [],
      );
      const controls: InteractiveControlLayoutEntry[] = [];
      for (const ctrl of controlEls.slice(0, 120)) {
        if (ctrl.closest?.("[data-testlab-overlay='true']")) continue;
        const { visible, rect } = isVisible(ctrl);
        if (!visible) continue;
        const inModalOrFooter = Boolean(
          ctrl.closest?.('[role="dialog"], [role="menu"], .fm-inspector-footer, footer'),
        );
        const isPrimary =
          inModalOrFooter ||
          Boolean(
            ctrl.getAttribute?.("data-action-id") ||
              /apply|run|save|close|submit/i.test(ctrl.getAttribute?.("data-testid") ?? ""),
          );

        let occludedBySelector: string | null = null;
        if (
          inModalOrFooter &&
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
          rect: { x: rect.left, y: rect.top, width: rect.width, height: rect.height },
          isPrimary,
          inNonScrollableOverflowHidden: hasNonScrollableClipAncestor(ctrl),
          occludedBySelector,
        });
      }

      // Engine 4: WebGL2 canvas + ECharts 2D health
      const canvas =
        doc.querySelector?.('[data-testid="viewport-3d"] canvas') ??
        doc.querySelector?.("canvas") ??
        null;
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
              webglHealth = {
                hasContext: true,
                isContextLost: Boolean(gl.isContextLost()),
                renderer: "",
                drawingBuffer: [gl.drawingBufferWidth || 0, gl.drawingBufferHeight || 0],
              };
            }
          }
        }
      }

      const hasNonEmptyScene =
        canvasRect !== null &&
        !doc.querySelector?.('[data-state="no-session"]') &&
        (doc.querySelectorAll?.("[data-node-id]").length ?? 0) > 0;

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

export class GuardianSuite {
  static async run(
    target: Page | Frame,
    options: GuardianSuiteRunOptions,
  ): Promise<GuardianReport> {
    const page: Page = isFrameTarget(target) ? target.page() : target;
    mkdirSync(options.artifactDir, { recursive: true });

    const initialViewport = page.viewportSize() ?? { width: 1440, height: 900 };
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
        viewportLabel: `${initialViewport.width}x${initialViewport.height}`,
        width: initialViewport.width,
        height: initialViewport.height,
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

    try {
      for (const cell of cells) {
        const passStartMs = Date.now();

        if (options.mode === "full_matrix") {
          const curVp = page.viewportSize();
          if (!curVp || curVp.width !== cell.width || curVp.height !== cell.height) {
            await page.setViewportSize({ width: cell.width, height: cell.height });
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

        if (mutationViolationError) {
          throw mutationViolationError;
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
        if (domAudit.hasNonEmptyScene && domAudit.canvasRect) {
          const rawCanvasClip = resolveTargetScreenshotClip(domAudit.canvasRect, iframeOffsetRect);
          const vp = page.viewportSize() ?? { width: cell.width, height: cell.height };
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

        const viewportFindings = evaluateViewportHealthSnapshot(
          {
            hasNonEmptyScene: domAudit.hasNonEmptyScene,
            webglContextLostCount: domAudit.webglContextLostCount,
            webglHealth: domAudit.webglHealth,
            canvasRect: domAudit.canvasRect,
            canvasPngBuffer,
            charts: domAudit.charts,
            frameDeltasMs: domAudit.frameDeltasMs,
          },
          {
            stageId: options.stageId,
            viewport: cell.viewportLabel,
            theme: cell.theme,
            reducedTransparency: cell.reducedTransparency,
            iframeOffsetRect,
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
            const fullPng = await page.screenshot();
            const heatmapPng = renderGuardianHeatmapPng(fullPng, annotatedPassFindings);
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
    } finally {
      if (options.mode === "full_matrix") {
        const remove = emitter.off?.bind(emitter) ?? emitter.removeListener?.bind(emitter);
        remove?.("request", onMatrixRequest);

        await page
          .setViewportSize({
            width: initialViewport.width,
            height: initialViewport.height,
          })
          .catch(() => {});
        await applyTargetState(page, target, initialState).catch(() => {});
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
