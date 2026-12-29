import test from "node:test";
import assert from "node:assert/strict";
import http from "node:http";
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";

import type { Frame, Page } from "@playwright/test";
import type { UiStageSpec } from "@testlab/contracts";

import { encodePngRgba } from "../dist/guardian/pngCodec.js";
import {
  buildLocatorDescriptor,
  normalizeScopeSelector,
  resolveSemanticLocator,
} from "../dist/stages/locators.js";
import {
  captureStageBaseline,
  checkSceneRevisionBarrier,
  DEFAULT_MESH_BUILD_BARRIER_TIMEOUT_MS,
  DEFAULT_SIMULATION_RUN_BARRIER_TIMEOUT_MS,
  resolveComputeBarrierTimeoutMs,
  resolveStageApiBaseUrl,
  waitForApiV2Barrier,
  type StageExecutionContext,
  type StageScopeTrackerLike,
  type StageSessionScopePin,
} from "../dist/stages/barriers.js";
import {
  commitInspectorStagedEdit,
  commitNumericDraftInput,
  evaluateUiStageAssertion,
  executeUiAction,
  executeUiStage,
  pickViewport3D,
  replaceCodeMirrorRange,
  setCodeMirrorContent,
  verifyInspectorDomRootIdentity,
} from "../dist/stages/actions.js";

// ---------------------------------------------------------------------------
// Minimal in-memory Fake DOM + Playwright Page/Frame harness for deterministic
// unit tests without requiring a downloaded Chromium binary.
// ---------------------------------------------------------------------------

interface FakeDomElement {
  tagName: string;
  id?: string;
  className?: string;
  textContent?: string;
  value?: string;
  checked?: boolean;
  attributes: Record<string, string>;
  rect: { x: number; y: number; width: number; height: number };
  visible: boolean;
  children: FakeDomElement[];
  onClick?: (opts?: Record<string, unknown>) => void | Promise<void>;
  onPress?: (key: string) => void | Promise<void>;
  onFill?: (val: string) => void | Promise<void>;
  onBlur?: () => void | Promise<void>;
  [key: symbol]: unknown;
}

function makeFakeElement(init: Partial<FakeDomElement> & { tagName: string }): FakeDomElement {
  return {
    tagName: init.tagName,
    id: init.id,
    className: init.className ?? "",
    textContent: init.textContent ?? "",
    value: init.value ?? "",
    checked: init.checked ?? false,
    attributes: { ...(init.attributes ?? {}) },
    rect: init.rect ?? { x: 10, y: 10, width: 120, height: 32 },
    visible: init.visible ?? true,
    children: init.children ? [...init.children] : [],
    onClick: init.onClick,
    onPress: init.onPress,
    onFill: init.onFill,
    onBlur: init.onBlur,
  };
}

function flattenElements(roots: readonly FakeDomElement[]): FakeDomElement[] {
  const out: FakeDomElement[] = [];
  const visit = (el: FakeDomElement): void => {
    out.push(el);
    for (const child of el.children) {
      visit(child);
    }
  };
  for (const r of roots) {
    visit(r);
  }
  return out;
}

function matchesSingleSelector(el: FakeDomElement, rawSel: string): boolean {
  const sel = rawSel.trim();
  if (!sel) return false;

  // Compound descendant selector like `[data-testid="viewport-3d"] canvas`
  if (sel.includes(" ")) {
    const parts = sel.split(/\s+/);
    const leaf = parts[parts.length - 1]!;
    return matchesSingleSelector(el, leaf);
  }

  if (sel.startsWith("#")) {
    return el.id === sel.slice(1);
  }
  if (sel.startsWith(".")) {
    const cls = sel.slice(1);
    return (el.className ?? "").split(/\s+/).includes(cls);
  }

  // Handle `:not([...])` attribute exclusions before positive `[...]` clauses
  const negatedSelectors: string[] = [];
  const strippedSel = sel.replace(/:not\((\[[^)\]]+\])\)/g, (_full, inner: string) => {
    negatedSelectors.push(inner);
    return "";
  });
  for (const neg of negatedSelectors) {
    if (matchesSingleSelector(el, neg)) {
      return false;
    }
  }

  // Attribute selectors (may be chained like `[role="option"][data-value="v"]`)
  const attrPattern = /\[([a-zA-Z0-9_-]+)([*^$]?=)?(?:"([^"]*)"|'([^']*)')?\]/g;
  if (strippedSel.includes("[")) {
    const tagPrefix = strippedSel.slice(0, strippedSel.indexOf("[")).trim();
    if (tagPrefix && el.tagName.toLowerCase() !== tagPrefix.toLowerCase()) {
      return false;
    }
    let matchedAny = false;
    let m: RegExpExecArray | null;
    while ((m = attrPattern.exec(strippedSel)) !== null) {
      matchedAny = true;
      const attrName = m[1]!;
      const op = m[2];
      const expected = m[3] ?? m[4] ?? "";
      const actual =
        attrName === "id"
          ? el.id
          : attrName === "class"
            ? el.className
            : el.attributes[attrName];
      if (actual === undefined) return false;
      if (!op) continue;
      if (op === "=" && actual !== expected) return false;
      if (op === "*=" && !actual.includes(expected)) return false;
      if (op === "^=" && !actual.startsWith(expected)) return false;
      if (op === "$=" && !actual.endsWith(expected)) return false;
    }
    return matchedAny;
  }

  return el.tagName.toLowerCase() === sel.toLowerCase();
}

function splitTopLevelCommas(selector: string): string[] {
  const out: string[] = [];
  let depth = 0;
  let quote: string | null = null;
  let start = 0;
  for (let i = 0; i < selector.length; i += 1) {
    const ch = selector[i]!;
    if (quote) {
      if (ch === "\\" && i + 1 < selector.length) {
        i += 1;
        continue;
      }
      if (ch === quote) quote = null;
      continue;
    }
    if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (ch === "(" || ch === "[") {
      depth += 1;
    } else if (ch === ")" || ch === "]") {
      depth = Math.max(0, depth - 1);
    } else if (ch === "," && depth === 0) {
      const part = selector.slice(start, i).trim();
      if (part) out.push(part);
      start = i + 1;
    }
  }
  const tail = selector.slice(start).trim();
  if (tail) out.push(tail);
  return out;
}

function queryElementsInScope(
  scopeEls: readonly FakeDomElement[],
  selector: string,
  allRoots: readonly FakeDomElement[] = scopeEls,
): FakeDomElement[] {
  const trimmed = selector.trim();
  const rootNotHasMatch = /^:root:not\(:has\((.+)\)\)$/.exec(trimmed);
  if (rootNotHasMatch) {
    const forbiddenSel = rootNotHasMatch[1]!.trim();
    const hits = queryElementsInScope(allRoots, forbiddenSel, allRoots);
    return hits.length === 0 ? [...allRoots] : [];
  }
  const scopedIsNotHasMatch = /^:is\((.+)\):not\(:has\((.+)\)\)$/.exec(trimmed);
  if (scopedIsNotHasMatch) {
    const innerScopeSel = scopedIsNotHasMatch[1]!.trim();
    const forbiddenSel = scopedIsNotHasMatch[2]!.trim();
    const scopedContainers = queryElementsInScope(scopeEls, innerScopeSel, allRoots);
    return scopedContainers.filter(
      (container) => queryElementsInScope([container], forbiddenSel, allRoots).length === 0,
    );
  }

  const branches = splitTopLevelCommas(selector);
  const all = flattenElements(scopeEls);
  return all.filter((el) => branches.some((b) => matchesSingleSelector(el, b)));
}

interface RecordedActionLog {
  op: string;
  detail?: unknown;
}

function createFakeLocator(
  resolveEls: () => FakeDomElement[],
  log: RecordedActionLog[],
  screenshotPng?: Buffer,
  getAllDocumentRoots: () => FakeDomElement[] = resolveEls,
): any {
  const build = (resolver: () => FakeDomElement[]): any => {
    const requireSingle = (opName: string): FakeDomElement => {
      const found = resolver();
      if (found.length === 0) {
        throw new Error(`Element not found for ${opName}()`);
      }
      if (found.length > 1) {
        throw new Error(
          `Playwright strict mode violation: locator resolved to ${found.length} elements in ${opName}()`,
        );
      }
      return found[0]!;
    };

    const loc: any = {
      first: () => build(() => {
        const found = resolver();
        return found.length > 0 ? [found[0]!] : [];
      }),
      last: () => build(() => {
        const found = resolver();
        return found.length > 0 ? [found[found.length - 1]!] : [];
      }),
      nth: (index: number) => build(() => {
        const found = resolver();
        return found[index] ? [found[index]!] : [];
      }),
      locator: (selector: string) =>
        build(() => {
          const roots = resolver();
          if (roots.length === 0) return [];
          const docRoots = getAllDocumentRoots();
          if (selector.trim().startsWith(":root")) {
            return queryElementsInScope(docRoots, selector, docRoots);
          }
          const descendants = roots.flatMap((r) => r.children);
          const matchedInChildren = queryElementsInScope(descendants, selector, docRoots);
          if (matchedInChildren.length > 0) return matchedInChildren;
          return queryElementsInScope(roots, selector, docRoots);
        }),
      getByTestId: (testId: string) =>
        loc.locator(`[data-testid="${testId}"]`),
      getByRole: (role: string, opts?: { name?: string | RegExp; exact?: boolean }) =>
        build(() => {
          const candidates = flattenElements(resolver()).filter((el) => {
            const explicitRole = el.attributes.role;
            const implicitRole =
              el.tagName.toLowerCase() === "button"
                ? "button"
                : el.tagName.toLowerCase() === "input" && el.attributes.type === "checkbox"
                  ? "checkbox"
                  : undefined;
            if ((explicitRole ?? implicitRole) !== role) return false;
            if (!opts?.name) return true;
            const accName = (el.attributes["aria-label"] ?? el.textContent ?? "").trim();
            if (opts.name instanceof RegExp) {
              return opts.name.test(accName);
            }
            return opts.exact ? accName === opts.name : accName.toLowerCase().includes(opts.name.toLowerCase());
          });
          return candidates;
        }),
      getByLabel: (label: string | RegExp, opts?: { exact?: boolean }) =>
        build(() => {
          const candidates = flattenElements(resolver()).filter((el) => {
            const ariaLabel = el.attributes["aria-label"] ?? el.attributes["data-label"] ?? "";
            if (label instanceof RegExp) return label.test(ariaLabel);
            return opts?.exact ? ariaLabel === label : ariaLabel.includes(label);
          });
          return candidates;
        }),
      filter: (opts: { hasText?: string | RegExp }) =>
        build(() =>
          resolver().filter((el) => {
            if (!opts.hasText) return true;
            const childText = flattenElements(el.children)
              .map((c) => c.textContent ?? "")
              .join("");
            const fullText = `${el.textContent ?? ""}${childText}`;
            if (opts.hasText instanceof RegExp) return opts.hasText.test(fullText);
            return fullText.includes(opts.hasText);
          }),
        ),
      or: (other: any) =>
        build(() => {
          // Match real Playwright Locator.or(): DOM-ordered deduplicated set union.
          const unionSet = new Set<FakeDomElement>([...resolver(), ...other.__resolve()]);
          if (unionSet.size === 0) return [];
          const domOrder = flattenElements(getAllDocumentRoots());
          const ordered = domOrder.filter((el) => unionSet.has(el));
          for (const extra of unionSet) {
            if (!ordered.includes(extra)) ordered.push(extra);
          }
          return ordered;
        }),
      __resolve: resolver,
      count: async () => resolver().length,
      isVisible: async () => {
        const found = resolver();
        if (found.length > 1) {
          throw new Error(
            `Playwright strict mode violation: locator resolved to ${found.length} elements in isVisible()`,
          );
        }
        const el = found[0];
        return Boolean(el && el.visible && el.rect.width > 0 && el.rect.height > 0);
      },
      boundingBox: async () => {
        const el = requireSingle("boundingBox");
        if (!el.visible) return null;
        return { ...el.rect };
      },
      textContent: async () => {
        const found = resolver();
        if (found.length === 0) return null;
        const el = requireSingle("textContent");
        const childText = flattenElements(el.children)
          .map((c) => c.textContent ?? "")
          .join("");
        return `${el.textContent ?? ""}${childText}`;
      },
      inputValue: async () => {
        const el = requireSingle("inputValue");
        return el.value ?? "";
      },
      getAttribute: async (name: string) => {
        const found = resolver();
        if (found.length === 0) return null;
        const el = requireSingle("getAttribute");
        if (name === "id") return el.id ?? null;
        if (name === "class") return el.className ?? null;
        return el.attributes[name] ?? null;
      },
      focus: async () => {
        const el = requireSingle("focus");
        log.push({ op: "focus", detail: el.attributes["data-testid"] ?? el.tagName });
      },
      blur: async () => {
        const el = requireSingle("blur");
        log.push({ op: "blur", detail: el.attributes["data-testid"] ?? el.tagName });
        await el.onBlur?.();
      },
      click: async (opts?: Record<string, unknown>) => {
        const el = requireSingle("click");
        log.push({
          op: "click",
          detail: {
            target: el.attributes["data-testid"] ?? el.attributes["data-action-id"] ?? el.attributes["data-node-id"] ?? el.tagName,
            opts,
          },
        });
        await el.onClick?.(opts);
      },
      dblclick: async (opts?: Record<string, unknown>) => {
        const el = requireSingle("dblclick");
        log.push({ op: "dblclick", detail: { target: el.tagName, opts } });
      },
      hover: async () => {
        const el = requireSingle("hover");
        log.push({ op: "hover", detail: el.tagName });
      },
      fill: async (val: string) => {
        const el = requireSingle("fill");
        el.value = val;
        if (el.attributes.contenteditable === "true") {
          el.textContent = val;
        }
        log.push({ op: "fill", detail: val });
        await el.onFill?.(val);
      },
      press: async (key: string) => {
        const el = requireSingle("press");
        log.push({ op: "press", detail: key });
        await el.onPress?.(key);
      },
      selectOption: async (arg: { label?: string; value?: string } | string) => {
        const el = resolver()[0];
        if (!el) throw new Error("Element not found for selectOption()");
        const chosen =
          typeof arg === "string" ? arg : arg.value ?? arg.label ?? "";
        el.value = chosen;
        log.push({ op: "selectOption", detail: arg });
        return [chosen];
      },
      setInputFiles: async (filePath: string) => {
        const el = resolver()[0];
        if (!el) throw new Error("Element not found for setInputFiles()");
        log.push({ op: "setInputFiles", detail: filePath });
      },
      screenshot: async () => {
        if (screenshotPng) return screenshotPng;
        return buildRichTestCanvasPng(32, 32);
      },
      evaluate: async (fn: (el: any, arg?: any) => unknown, arg?: unknown) => {
        const el = resolver()[0];
        if (!el) throw new Error("Element not found for evaluate()");
        return await fn(
          {
            tagName: el.tagName.toUpperCase(),
            checked: Boolean(el.checked),
            value: el.value ?? "",
            textContent: el.textContent ?? "",
            getAttribute: (n: string) => el.attributes[n] ?? null,
            getBoundingClientRect: () => ({
              left: el.rect.x,
              top: el.rect.y,
              width: el.rect.width,
              height: el.rect.height,
              right: el.rect.x + el.rect.width,
              bottom: el.rect.y + el.rect.height,
            }),
            querySelector: (s: string) => {
              const found = queryElementsInScope(el.children, s)[0];
              if (!found) return null;
              return {
                tagName: found.tagName.toUpperCase(),
                getAttribute: (n: string) => found.attributes[n] ?? null,
                getBoundingClientRect: () => ({
                  left: found.rect.x,
                  top: found.rect.y,
                  width: found.rect.width,
                  height: found.rect.height,
                }),
              };
            },
          },
          arg,
        );
      },
    };
    return loc;
  };
  return build(resolveEls);
}

function buildRichTestCanvasPng(width: number, height: number): Buffer {
  const rgba = new Uint8Array(width * height * 4);
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      const idx = (y * width + x) * 4;
      rgba[idx] = (x * 37 + y * 13) & 0xff;
      rgba[idx + 1] = (y * 53 + x * 7) & 0xff;
      rgba[idx + 2] = ((x ^ y) * 29) & 0xff;
      rgba[idx + 3] = 255;
    }
  }
  return encodePngRgba({ width, height, data: rgba });
}

interface FakePageHarness {
  page: Page;
  frame: Frame;
  roots: FakeDomElement[];
  log: RecordedActionLog[];
  rafCount: () => number;
  windowObj: Record<string, any>;
  emitEvent: (event: string, payload: unknown) => void;
  setScreenshotPng: (png: Buffer) => void;
}

function createFakePageHarness(
  initialRoots: FakeDomElement[],
  url = "http://127.0.0.1:8080/workspace",
): FakePageHarness {
  const log: RecordedActionLog[] = [];
  let rafCounter = 0;
  let currentPng = buildRichTestCanvasPng(40, 40);
  const listeners = new Map<string, Set<(...args: any[]) => void>>();

  const roots = [...initialRoots];

  const wrapDomNode = (el: FakeDomElement): any => {
    // Cache wrapper on the FakeDomElement itself via symbol so live JS object identity
    // matches real browser DOM behavior (same Element -> same object reference;
    // remounted FakeDomElement -> distinct object reference!).
    const wrapperSym = Symbol.for("__fake_dom_wrapper__");
    if (el[wrapperSym]) {
      return el[wrapperSym];
    }
    const wrapper: any = {
      get tagName() {
        return el.tagName.toUpperCase();
      },
      get id() {
        return el.id ?? "";
      },
      get className() {
        return el.className ?? "";
      },
      get textContent() {
        const childText = flattenElements(el.children)
          .map((c) => c.textContent ?? "")
          .join("");
        return `${el.textContent ?? ""}${childText}`;
      },
      getAttribute: (name: string) => {
        if (name === "id") return el.id ?? null;
        if (name === "class") return el.className ?? null;
        return el.attributes[name] ?? null;
      },
      getBoundingClientRect: () => ({
        left: el.rect.x,
        top: el.rect.y,
        width: el.rect.width,
        height: el.rect.height,
        right: el.rect.x + el.rect.width,
        bottom: el.rect.y + el.rect.height,
      }),
      querySelector: (sel: string) => {
        const found = queryElementsInScope(el.children, sel)[0];
        return found ? wrapDomNode(found) : null;
      },
      querySelectorAll: (sel: string) =>
        queryElementsInScope(el.children, sel).map(wrapDomNode),
    };
    el[wrapperSym] = wrapper;
    return wrapper;
  };

  const docObj = {
    documentElement: {
      getAttribute: () => "dark",
    },
    querySelector: (sel: string) => {
      const found = queryElementsInScope(roots, sel)[0];
      return found ? wrapDomNode(found) : null;
    },
    querySelectorAll: (sel: string) =>
      queryElementsInScope(roots, sel).map(wrapDomNode),
  };

  const windowObj: Record<string, any> = {
    document: docObj,
    requestAnimationFrame: (cb: (ts: number) => void) => {
      rafCounter += 1;
      setImmediate(() => cb(rafCounter * 16));
      return rafCounter;
    },
    getComputedStyle: () => ({
      display: "block",
      visibility: "visible",
      opacity: "1",
    }),
  };

  const evaluateInWindow = async (fn: any, arg?: any): Promise<any> => {
    const prevWin = (globalThis as any).window;
    const prevDoc = (globalThis as any).document;
    const prevHooks = (globalThis as any).__FULLMAG_TEST_HOOKS__;
    const prevRaf = (globalThis as any).requestAnimationFrame;
    (globalThis as any).window = windowObj;
    (globalThis as any).document = docObj;
    (globalThis as any).__FULLMAG_TEST_HOOKS__ = windowObj.__FULLMAG_TEST_HOOKS__;
    (globalThis as any).requestAnimationFrame = windowObj.requestAnimationFrame;
    try {
      return await fn(arg);
    } finally {
      (globalThis as any).window = prevWin;
      (globalThis as any).document = prevDoc;
      (globalThis as any).__FULLMAG_TEST_HOOKS__ = prevHooks;
      (globalThis as any).requestAnimationFrame = prevRaf;
    }
  };

  const rootLoc = () => createFakeLocator(() => roots, log, currentPng, () => roots);

  const pageObj: any = {
    url: () => url,
    locator: (sel: string) => rootLoc().locator(sel),
    getByTestId: (id: string) => rootLoc().getByTestId(id),
    getByRole: (role: string, opts?: any) => rootLoc().getByRole(role, opts),
    getByLabel: (label: string | RegExp, opts?: any) => rootLoc().getByLabel(label, opts),
    evaluate: evaluateInWindow,
    screenshot: async () => currentPng,
    keyboard: {
      press: async (key: string) => {
        log.push({ op: "keyboard.press", detail: key });
      },
      insertText: async (txt: string) => {
        log.push({ op: "keyboard.insertText", detail: txt });
      },
    },
    mouse: {
      click: async (x: number, y: number) => {
        log.push({ op: "mouse.click", detail: { x, y } });
      },
      move: async (x: number, y: number) => {
        log.push({ op: "mouse.move", detail: { x, y } });
      },
      down: async () => {
        log.push({ op: "mouse.down" });
      },
      up: async () => {
        log.push({ op: "mouse.up" });
      },
    },
    setViewportSize: async () => {},
    viewportSize: () => ({ width: 1440, height: 900 }),
    on: (ev: string, fn: (...args: any[]) => void) => {
      if (!listeners.has(ev)) listeners.set(ev, new Set());
      listeners.get(ev)!.add(fn);
    },
    off: (ev: string, fn: (...args: any[]) => void) => {
      listeners.get(ev)?.delete(fn);
    },
    removeListener: (ev: string, fn: (...args: any[]) => void) => {
      listeners.get(ev)?.delete(fn);
    },
    waitForEvent: (ev: string) =>
      new Promise((resolve) => {
        const handler = (payload: unknown) => {
          listeners.get(ev)?.delete(handler);
          resolve(payload);
        };
        if (!listeners.has(ev)) listeners.set(ev, new Set());
        listeners.get(ev)!.add(handler);
      }),
  };

  const frameObj: any = {
    url: () => url,
    page: () => pageObj,
    parentFrame: () => ({}) as Frame,
    frameElement: async () => ({
      boundingBox: async () => ({ x: 320, y: 0, width: 1440, height: 900 }),
      evaluate: async () => "fmv-target-frame",
    }),
    locator: pageObj.locator,
    getByTestId: pageObj.getByTestId,
    getByRole: pageObj.getByRole,
    getByLabel: pageObj.getByLabel,
    evaluate: evaluateInWindow,
  };

  return {
    page: pageObj as Page,
    frame: frameObj as Frame,
    roots,
    log,
    rafCount: () => rafCounter,
    windowObj,
    emitEvent: (ev: string, payload: unknown) => {
      for (const fn of [...(listeners.get(ev) ?? [])]) {
        fn(payload);
      }
    },
    setScreenshotPng: (png: Buffer) => {
      currentPng = png;
    },
  };
}

// ---------------------------------------------------------------------------
// 1. SemanticTargetLocator ladder & Radix menuitem shortcut stripping
// ---------------------------------------------------------------------------

test("buildLocatorDescriptor strips trailing Radix keyboard shortcut noise on aria_role menuitem", () => {
  const desc = buildLocatorDescriptor({
    strategy: "aria_role",
    role: "menuitem",
    name: "New Project",
  });
  assert.equal(desc.kind, "role");
  assert.ok(desc.namePattern instanceof RegExp);
  assert.equal((desc.namePattern as RegExp).test("New Project"), true);
  assert.equal((desc.namePattern as RegExp).test("New ProjectCtrl+Shift+N"), true);
  assert.equal((desc.namePattern as RegExp).test("Open ProjectCtrl+O"), false);

  // Explicit exact: true disables prefix regex so literal exact name is used.
  const exactDesc = buildLocatorDescriptor({
    strategy: "aria_role",
    role: "menuitem",
    name: "New Project",
    exact: true,
  });
  assert.equal(exactDesc.kind, "role");
  assert.equal(exactDesc.namePattern, "New Project");
  assert.equal(exactDesc.exact, true);
});

test("buildLocatorDescriptor and resolveSemanticLocator handle all 7 SemanticTargetLocator strategies on Page and Frame", async () => {
  assert.equal(normalizeScopeSelector("#fm-inspector"), "#fm-inspector, .fm-inspector");
  assert.equal(normalizeScopeSelector("[role='dialog']"), "[role='dialog']");

  const actionDesc = buildLocatorDescriptor({
    strategy: "action_id",
    action_id: "simulation.run",
  });
  assert.equal(actionDesc.kind, "css");
  assert.equal(actionDesc.selector, '[data-action-id="simulation.run"]');

  const cmdDesc = buildLocatorDescriptor({
    strategy: "command_id",
    command_id: "viewport-3d.fit",
    scope: '[data-testid="viewport-3d"]',
  });
  assert.equal(cmdDesc.kind, "css");
  assert.equal(cmdDesc.selector, '[data-command-id="viewport-3d.fit"]');
  assert.equal(cmdDesc.scope, '[data-testid="viewport-3d"]');

  const sceneDesc = buildLocatorDescriptor({
    strategy: "scene_node",
    label: "Waveguide",
    node_kind: "object",
  });
  assert.equal(sceneDesc.kind, "scene_node");
  assert.equal(sceneDesc.label, "Waveguide");

  const testidDesc = buildLocatorDescriptor({
    strategy: "scoped_testid",
    scope: "#fm-inspector",
    testid: "inspector-apply-button",
  });
  assert.equal(testidDesc.kind, "testid");
  assert.equal(testidDesc.testid, "inspector-apply-button");
  assert.equal(testidDesc.scope, "#fm-inspector, .fm-inspector");

  const labelDesc = buildLocatorDescriptor({
    strategy: "form_label",
    scope: "#fm-inspector",
    label: "Saturation magnetization Ms",
  });
  assert.equal(labelDesc.kind, "label");
  assert.equal(labelDesc.label, "Saturation magnetization Ms");

  const cssDesc = buildLocatorDescriptor({
    strategy: "css_fallback",
    selector: ".fm-custom-widget > button",
    warning_reason: "legacy control",
  });
  assert.equal(cssDesc.kind, "css");
  assert.equal(cssDesc.selector, ".fm-custom-widget > button");

  // Verify live resolution on both Page and Mode A Frame, including #fm-inspector matching class="fm-inspector"
  // and dynamic scene_node object_id fallback to stable label!
  const harness = createFakePageHarness([
    makeFakeElement({
      tagName: "button",
      attributes: { "data-action-id": "simulation.run" },
      textContent: "Run",
    }),
    makeFakeElement({
      tagName: "button",
      attributes: { "data-command-id": "viewport-3d.fit" },
      textContent: "Fit",
    }),
    makeFakeElement({
      tagName: "div",
      attributes: {
        "data-node-id": "model:object:regenerated_uuid_99",
        role: "treeitem",
        "aria-label": "Waveguide",
      },
      textContent: "Waveguide",
    }),
    makeFakeElement({
      tagName: "div",
      attributes: { role: "menu" },
      children: [
        makeFakeElement({
          tagName: "div",
          attributes: { role: "menuitem" },
          textContent: "New ProjectCtrl+Shift+N",
        }),
      ],
    }),
    makeFakeElement({
      tagName: "section",
      className: "fm-inspector",
      children: [
        makeFakeElement({
          tagName: "input",
          attributes: { "aria-label": "Saturation magnetization Ms" },
          value: "800e3",
        }),
        makeFakeElement({
          tagName: "button",
          attributes: { "data-testid": "inspector-apply-button" },
          textContent: "Apply",
        }),
      ],
    }),
    makeFakeElement({
      tagName: "div",
      className: "fm-custom-fallback",
      textContent: "FallbackBody",
    }),
  ]);

  for (const root of [harness.page, harness.frame]) {
    assert.equal(
      await resolveSemanticLocator(root, { strategy: "action_id", action_id: "simulation.run" }).textContent(),
      "Run",
    );
    assert.equal(
      await resolveSemanticLocator(root, { strategy: "command_id", command_id: "viewport-3d.fit" }).textContent(),
      "Fit",
    );
    // Dynamic node_id misses regenerated_uuid_99, falls back cleanly to label "Waveguide"
    assert.equal(
      await resolveSemanticLocator(root, {
        strategy: "scene_node",
        node_id: "model:object:old_recorded_uuid_1",
        label: "Waveguide",
        node_kind: "object",
      }).textContent(),
      "Waveguide",
    );
    assert.equal(
      await resolveSemanticLocator(root, {
        strategy: "scoped_testid",
        scope: "#fm-inspector",
        testid: "inspector-apply-button",
      }).textContent(),
      "Apply",
    );
    assert.equal(
      await resolveSemanticLocator(root, {
        strategy: "aria_role",
        role: "menuitem",
        name: "New Project",
      }).textContent(),
      "New ProjectCtrl+Shift+N",
    );
    assert.equal(
      await resolveSemanticLocator(root, {
        strategy: "form_label",
        scope: "#fm-inspector",
        label: "Saturation magnetization Ms",
      }).inputValue(),
      "800e3",
    );
    assert.equal(
      await resolveSemanticLocator(root, {
        strategy: "css_fallback",
        selector: ".fm-custom-fallback",
      }).textContent(),
      "FallbackBody",
    );
  }
});

// ---------------------------------------------------------------------------
// 2. Inspector DOM root identity invariant & staged edit helper
// ---------------------------------------------------------------------------

test("verifyInspectorDomRootIdentity fails closed when .fm-inspector remounts across staged Apply", () => {
  assert.throws(
    () => verifyInspectorDomRootIdentity("insp_token_before", "insp_token_after_remount"),
    /INSPECTOR_ROOT_REMOUNTED/,
  );
  assert.throws(
    () => verifyInspectorDomRootIdentity("", "insp_token_1"),
    /INSPECTOR_ROOT_REMOUNTED/,
  );
  assert.throws(
    () => verifyInspectorDomRootIdentity("insp_token_1", null),
    /INSPECTOR_ROOT_REMOUNTED/,
  );
  assert.doesNotThrow(() => verifyInspectorDomRootIdentity("insp_token_1", "insp_token_1"));
});

test("commitInspectorStagedEdit preserves live .fm-inspector reference and throws INSPECTOR_ROOT_REMOUNTED on DOM node replacement", async () => {
  const applyTarget = {
    strategy: "scoped_testid" as const,
    scope: "#fm-inspector",
    testid: "inspector-apply-button",
  };

  // Case 1: Same .fm-inspector DOM node survives Apply -> passes cleanly
  const stableApplyBtn = makeFakeElement({
    tagName: "button",
    attributes: { "data-testid": "inspector-apply-button" },
    textContent: "Apply",
  });
  const stableInspector = makeFakeElement({
    tagName: "section",
    className: "fm-inspector",
    children: [stableApplyBtn],
  });
  const stableHarness = createFakePageHarness([stableInspector]);
  await assert.doesNotReject(() =>
    commitInspectorStagedEdit(stableHarness.page, applyTarget, { assertDomRootPreserved: true }),
  );

  // Case 2: .fm-inspector unmounts and mounts a brand-new DOM node during Apply click -> fails closed!
  const recordedRemounts: string[] = [];
  let remountHarness!: FakePageHarness;
  const remountingApplyBtn = makeFakeElement({
    tagName: "button",
    attributes: { "data-testid": "inspector-apply-button" },
    textContent: "Apply",
    onClick: () => {
      // Simulate React key change remounting <section class="fm-inspector"> with a new Element instance!
      remountHarness.roots[0] = makeFakeElement({
        tagName: "section",
        className: "fm-inspector",
        children: [
          makeFakeElement({
            tagName: "button",
            attributes: { "data-testid": "inspector-apply-button" },
            textContent: "Apply",
          }),
        ],
      });
    },
  });
  remountHarness = createFakePageHarness([
    makeFakeElement({
      tagName: "section",
      className: "fm-inspector",
      children: [remountingApplyBtn],
    }),
  ]);

  await assert.rejects(
    () =>
      commitInspectorStagedEdit(remountHarness.page, applyTarget, {
        assertDomRootPreserved: true,
        runtimeCollector: {
          recordInspectorRootRemount: (sel = ".fm-inspector") => recordedRemounts.push(sel),
        },
      }),
    /INSPECTOR_ROOT_REMOUNTED/,
  );
  assert.deepEqual(recordedRemounts, [".fm-inspector"]);
});

// ---------------------------------------------------------------------------
// 3. Control Room specialized widgets: NumericDraftInput, CodeMirror 6, 3D Pick
// ---------------------------------------------------------------------------

test("commitNumericDraftInput focuses, clears, fills value, and commits via Enter or blur", async () => {
  const inputEl = makeFakeElement({
    tagName: "input",
    attributes: { "aria-label": "Ms" },
    value: "800e3",
  });
  const harness = createFakePageHarness([
    makeFakeElement({
      tagName: "section",
      className: "fm-inspector",
      children: [inputEl],
    }),
  ]);

  const loc = { strategy: "form_label" as const, scope: "#fm-inspector", label: "Ms" };
  await commitNumericDraftInput(harness.page, loc, "860e3", "Enter");
  assert.equal(inputEl.value, "860e3");
  assert.deepEqual(
    harness.log.map((e) => e.op),
    ["focus", "fill", "fill", "press"],
  );
  assert.equal(harness.log[3]!.detail, "Enter");

  harness.log.length = 0;
  await commitNumericDraftInput(harness.page, loc, "920e3", "blur");
  assert.equal(inputEl.value, "920e3");
  assert.deepEqual(
    harness.log.map((e) => e.op),
    ["focus", "fill", "fill", "blur"],
  );
});

test("setCodeMirrorContent and replaceCodeMirrorRange dispatch via __FULLMAG_TEST_HOOKS__ with .cm-content fallback", async () => {
  let docText = "import fullmag as fm\n";
  const cmContent = makeFakeElement({
    tagName: "div",
    className: "cm-content",
    attributes: { contenteditable: "true", role: "textbox" },
    textContent: docText,
  });
  const harness = createFakePageHarness([
    makeFakeElement({
      tagName: "div",
      className: "cm-editor",
      attributes: { "data-slot": "script-editor" },
      children: [cmContent],
    }),
  ]);

  harness.windowObj.__FULLMAG_TEST_HOOKS__ = {
    version: "1.0.0",
    getCodeMirrorView: (slotId?: string) => {
      if (slotId && slotId !== "script-editor") return null;
      return {
        state: {
          doc: {
            get length() {
              return docText.length;
            },
          },
        },
        dispatch: (tr: { changes: { from: number; to: number; insert: string } }) => {
          docText =
            docText.slice(0, tr.changes.from) +
            tr.changes.insert +
            docText.slice(tr.changes.to);
        },
      };
    },
  };

  await setCodeMirrorContent(harness.page, "script-editor", "study = fm.study()\n");
  assert.equal(docText, "study = fm.study()\n");

  await replaceCodeMirrorRange(harness.page, "script-editor", {
    from: 0,
    to: 5,
    insert: "s1",
  });
  assert.equal(docText, "s1 = fm.study()\n");

  // Fallback path when test hooks are disabled/absent:
  delete harness.windowObj.__FULLMAG_TEST_HOOKS__;
  await setCodeMirrorContent(harness.page, "script-editor", "fallback_script = 1\n");
  assert.equal(cmContent.textContent, "fallback_script = 1\n");
});

test("pickViewport3D applies cameraPose, computes pixel offset from normalized uv, clicks 3D canvas, and verifies selection", async () => {
  let selectedObjectId: string | null = null;
  let appliedPose: unknown = null;

  const srv = http.createServer((req, res) => {
    res.setHeader("content-type", "application/json");
    if (req.url === "/v2/sessions/current/workspace/selection") {
      res.writeHead(200);
      res.end(
        JSON.stringify({
          revision: selectedObjectId ? 2 : 1,
          selected_object_id: selectedObjectId,
          selected_node_id: selectedObjectId ? `model:object:${selectedObjectId}` : null,
        }),
      );
      return;
    }
    if (req.url === "/v2/sessions/current/model/scene") {
      res.writeHead(200);
      res.end(
        JSON.stringify({
          revision: 3,
          objects: [{ id: "obj_wg", name: "Waveguide" }],
        }),
      );
      return;
    }
    res.writeHead(404).end();
  });
  await new Promise<void>((r) => srv.listen(0, "127.0.0.1", r));
  const apiBaseUrl = `http://127.0.0.1:${(srv.address() as any).port}`;

  try {
    const canvasEl = makeFakeElement({
      tagName: "canvas",
      rect: { x: 100, y: 50, width: 800, height: 600 },
      onClick: () => {
        selectedObjectId = "obj_wg";
      },
    });
    const harness = createFakePageHarness(
      [
        makeFakeElement({
          tagName: "section",
          attributes: { "data-testid": "viewport-3d" },
          rect: { x: 100, y: 50, width: 800, height: 600 },
          children: [canvasEl],
        }),
      ],
      `${apiBaseUrl}/workspace`,
    );
    harness.windowObj.__FULLMAG_TEST_HOOKS__ = {
      version: "1.0.0",
      setViewport3DCamera: async (pose: unknown) => {
        appliedPose = pose;
      },
    };

    const pose = {
      position: [0, -100e-9, 80e-9] as const,
      target: [0, 0, 0] as const,
      up: [0, 0, 1] as const,
      zoom: 1.25,
      projection: "perspective" as const,
    };

    await pickViewport3D(
      harness.frame,
      {
        uv: [0.25, 0.5],
        cameraPose: pose,
        expectedSelectedNames: ["Waveguide"],
      },
      { apiBaseUrl, pollIntervalMs: 15, defaultBarrierTimeoutMs: 2000 },
    );

    assert.ok(appliedPose);
    const clickEntry = harness.log.find((e) => e.op === "click");
    assert.ok(clickEntry);
    const clickPos = (clickEntry.detail as any).opts?.position;
    assert.deepEqual(clickPos, { x: 200, y: 300 });
  } finally {
    srv.close();
  }
});

// ---------------------------------------------------------------------------
// 4. All 6 deterministic OpenAPI v2 barriers (zero waitForTimeout)
// ---------------------------------------------------------------------------

test("checkSceneRevisionBarrier resolves only when observed scene_revision >= baseline + min_delta", () => {
  assert.equal(
    checkSceneRevisionBarrier({ baselineRevision: 4, observedRevision: 4, minDelta: 1 }),
    false,
  );
  assert.equal(
    checkSceneRevisionBarrier({ baselineRevision: 4, observedRevision: 5, minDelta: 1 }),
    true,
  );
  assert.equal(
    checkSceneRevisionBarrier({ baselineRevision: 4, observedRevision: 5, minDelta: 2 }),
    false,
  );
  assert.equal(
    checkSceneRevisionBarrier({ baselineRevision: 4, observedRevision: 6, minDelta: 2 }),
    true,
  );
});

test("waitForApiV2Barrier handles all 6 OpenAPI v2 barriers against real backend JSON shapes", async () => {
  let sceneRevision = 4;
  let uiHookSceneRevision = 4;
  let meshPolls = 0;
  let meshBuildError: string | null = null;
  let cmdPolls = 0;
  let sessionErrorEntries: Array<{ id: string; severity: "error" | "warning"; message: string }> = [];
  let fieldRevision = 2;
  let sessionMode: "old" | "transitioned" | "closed" = "old";

  const srv = http.createServer((req, res) => {
    res.setHeader("content-type", "application/json");
    const url = req.url ?? "";

    if (url === "/v2/sessions/current/model/scene") {
      res.writeHead(200);
      res.end(JSON.stringify({ revision: sceneRevision, objects: [] }));
      return;
    }

    if (url === "/v2/sessions/current/meshing/builds/current") {
      meshPolls += 1;
      const isRunning = meshPolls < 2 && !meshBuildError;
      res.writeHead(200);
      res.end(
        JSON.stringify({
          revision: isRunning ? 1 : 2,
          active_build: isRunning ? { build_id: "mb_2", status: "running" } : null,
          last_build_error: meshBuildError,
        }),
      );
      return;
    }

    if (url === "/v2/sessions/current/meshing/builds/latest-successful") {
      res.writeHead(200);
      res.end(
        JSON.stringify({
          revision: meshPolls >= 2 && !meshBuildError ? 2 : 1,
          last_success:
            meshPolls >= 2 && !meshBuildError
              ? { build_id: "mb_2", element_count: 1024, source_scene_revision: 5 }
              : { build_id: "mb_1", element_count: 512, source_scene_revision: 4 },
          last_build_error: meshBuildError,
        }),
      );
      return;
    }

    if (url === "/v2/sessions/current/simulation/commands") {
      cmdPolls += 1;
      const done = cmdPolls >= 2;
      res.writeHead(200);
      res.end(
        JSON.stringify({
          revision: done ? 3 : 2,
          pending_count: 0,
          accepted_count: 0,
          dispatched_count: 0,
          running_count: done ? 0 : 1,
          completed_count: done ? 1 : 0,
          rejected_count: 0,
          failed_count: 0,
          commands: [
            {
              command_id: "cmd_solve_1",
              kind: "run",
              status: done ? "completed" : "running",
              run_id: "run_42",
            },
          ],
        }),
      );
      return;
    }

    if (url === "/v2/sessions/current/simulation/commands/cmd_solve_1") {
      const done = cmdPolls >= 2;
      res.writeHead(200);
      res.end(
        JSON.stringify({
          command_id: "cmd_solve_1",
          kind: "run",
          run_id: "run_42",
          status: done ? "completed" : "running",
          error: null,
        }),
      );
      return;
    }

    if (
      url === "/v2/sessions/current/simulation/runs/run_42" ||
      url === "/v2/sessions/current/simulation/runs/current"
    ) {
      const done = cmdPolls >= 2;
      res.writeHead(200);
      res.end(
        JSON.stringify({
          run_id: "run_42",
          session_id: "sess_1",
          revision: done ? 10 : 5,
          status: done ? "completed" : "running",
        }),
      );
      return;
    }

    if (url === "/v2/sessions/current/diagnostics/session-errors") {
      const scopeHdr = String(req.headers["x-fullmag-session-scope"] ?? "").trim();
      if (!scopeHdr) {
        res.writeHead(400);
        res.end(
          JSON.stringify({
            error: "session error history requires X-Fullmag-Session-Scope",
          }),
        );
        return;
      }
      res.writeHead(200);
      res.end(
        JSON.stringify({
          sessionId: "sess_1",
          revision: 1,
          clearGeneration: 0,
          entries: sessionErrorEntries,
        }),
      );
      return;
    }

    if (url === "/v2/sessions/current/workspace/selection") {
      res.writeHead(200);
      res.end(
        JSON.stringify({
          revision: 2,
          selected_node_id: "model:object:box_1",
          selected_object_id: "box_1",
        }),
      );
      return;
    }

    if (url === "/v2/sessions/current/status") {
      if (sessionMode === "closed") {
        res.writeHead(404);
        res.end(JSON.stringify({ error: "no active workspace" }));
        return;
      }
      const sess =
        sessionMode === "transitioned"
          ? {
              session_id: "sess_new_2",
              session_epoch: "2",
              request_scope_epoch: "scope:2",
            }
          : {
              session_id: "sess_1",
              session_epoch: "1",
              request_scope_epoch: "scope:1",
            };
      res.writeHead(200);
      res.end(
        JSON.stringify({
          session: sess,
          resources: {
            scene_revision: sceneRevision,
            field_revision: fieldRevision,
            fields_revision: fieldRevision,
            mesh_revision: 2,
            mesh_build_revision: 2,
            topology_revision: 2,
            workspace_revision: 2,
            visualization_state_revision: 1,
            display_revision: 1,
            commands_revision: 3,
          },
        }),
      );
      return;
    }

    res.writeHead(404).end();
  });

  await new Promise<void>((r) => srv.listen(0, "127.0.0.1", r));
  const apiBaseUrl = `http://127.0.0.1:${(srv.address() as any).port}`;

  try {
    const projectStateEl = makeFakeElement({
      tagName: "span",
      attributes: { "data-project-document-state": "Untitled project · unsaved" },
      textContent: "Untitled project · unsaved",
    });
    const selectedTreeRow = makeFakeElement({
      tagName: "div",
      attributes: {
        "data-node-id": "model:object:box_1",
        "aria-selected": "true",
      },
      textContent: "Box 1",
    });
    const viewportCanvas = makeFakeElement({
      tagName: "canvas",
      rect: { x: 0, y: 0, width: 640, height: 480 },
    });
    const harness = createFakePageHarness(
      [
        projectStateEl,
        selectedTreeRow,
        makeFakeElement({
          tagName: "section",
          attributes: { "data-testid": "viewport-3d" },
          rect: { x: 0, y: 0, width: 640, height: 480 },
          children: [viewportCanvas],
        }),
      ],
      `${apiBaseUrl}/workspace`,
    );

    harness.windowObj.__FULLMAG_TEST_HOOKS__ = {
      version: "1.0.0",
      getSceneRevision: () => uiHookSceneRevision,
      getWebGLHealth: () => ({
        hasContext: true,
        isContextLost: false,
        renderer: "ANGLE (SwiftShader)",
        drawingBuffer: [640, 480],
      }),
    };

    // Tracker double mimicking SessionScopeTracker.refreshFromStatus()
    let trackedPin: StageSessionScopePin | null = {
      session_id: "sess_1",
      session_epoch: "1",
      request_scope_epoch: "scope:1",
    };
    const scopeTracker: StageScopeTrackerLike = {
      getApiBaseUrl: () => apiBaseUrl,
      current: () => trackedPin,
      refreshFromStatus: async () => {
        const r = await fetch(`${apiBaseUrl}/v2/sessions/current/status`);
        if (r.status === 404) {
          trackedPin = null;
          return null;
        }
        const body = (await r.json()) as any;
        trackedPin = {
          session_id: body.session.session_id,
          session_epoch: String(body.session.session_epoch),
          request_scope_epoch: body.session.request_scope_epoch,
        };
        return trackedPin;
      },
    };

    const ctx: StageExecutionContext = {
      apiBaseUrl,
      scopeTracker,
      pollIntervalMs: 15,
      defaultBarrierTimeoutMs: 2000,
      baseline: {
        sceneRevision: 4,
        meshBuildRevision: 1,
        latestMeshSuccessKey: '1:{"build_id":"mb_1","element_count":512,"source_scene_revision":4}',
        activeRunId: null,
        activeRunStatus: null,
        completedCommandIds: new Set<string>(),
        commandsRevision: 1,
        fieldRevision: 2,
        workspaceRevision: 1,
        visualizationStateRevision: 1,
        displayRevision: 1,
        sessionId: "sess_1",
        sessionEpoch: "1",
      },
    };

    // (1) scene_revision_advance waits for BOTH backend /model/scene AND UI hook adoption
    setTimeout(() => {
      sceneRevision = 5;
    }, 25);
    setTimeout(() => {
      uiHookSceneRevision = 5;
    }, 45);
    await waitForApiV2Barrier(
      harness.page,
      { kind: "scene_revision_advance", min_delta: 1, timeout_ms: 1500 },
      ctx,
    );
    assert.equal(uiHookSceneRevision, 5);

    // (2) mesh_build_completed polls /meshing/builds/current & /latest-successful
    meshPolls = 0;
    await waitForApiV2Barrier(
      harness.page,
      { kind: "mesh_build_completed", timeout_ms: 1500 },
      ctx,
    );
    assert.ok(meshPolls >= 2);

    // Verify mesh_build_completed fails closed immediately on last_build_error
    meshBuildError = "Self-intersecting surface mesh on object Waveguide";
    await assert.rejects(
      () =>
        waitForApiV2Barrier(
          harness.page,
          { kind: "mesh_build_completed", timeout_ms: 500 },
          ctx,
        ),
      /MESH_BUILD_FAILED/,
    );
    meshBuildError = null;

    // (3) simulation_run_completed polls /simulation/commands/{id} & /simulation/runs/{run_id} + clean /diagnostics/session-errors
    cmdPolls = 0;
    sessionErrorEntries = [
      { id: "w1", severity: "warning", message: "Non-fatal adaptive step clamp" },
    ];
    await waitForApiV2Barrier(
      harness.page,
      { kind: "simulation_run_completed", command_kind: "run", timeout_ms: 1500 },
      ctx,
    );
    assert.ok(cmdPolls >= 2);

    // Verify simulation_run_completed fails closed when /diagnostics/session-errors contains an error entry
    sessionErrorEntries = [
      { id: "e1", severity: "error", message: "Solver diverged with NaN torque" },
    ];
    await assert.rejects(
      () =>
        waitForApiV2Barrier(
          harness.page,
          { kind: "simulation_run_completed", timeout_ms: 500 },
          ctx,
        ),
      /SESSION_ERRORS_PRESENT/,
    );
    sessionErrorEntries = [];

    // (4) field_revision_rendered waits for field_revision advance + >= 2 requestAnimationFrame ticks
    const rafBeforeField = harness.rafCount();
    setTimeout(() => {
      fieldRevision = 3;
    }, 25);
    await waitForApiV2Barrier(
      harness.page,
      { kind: "field_revision_rendered", min_frames: 2, timeout_ms: 1500 },
      ctx,
    );
    assert.ok(harness.rafCount() - rafBeforeField >= 2);

    // (5) workspace_state_settled waits for zero in-flight mutations + resource 200 + 2x rAF
    const inFlightReq = {
      method: () => "PUT",
      url: () => `${apiBaseUrl}/v2/sessions/current/workspace/selection`,
    };
    const rafBeforeWs = harness.rafCount();
    const settlePromise = waitForApiV2Barrier(
      harness.page,
      { kind: "workspace_state_settled", resource: "selection", timeout_ms: 1500 },
      ctx,
    );
    harness.emitEvent("request", inFlightReq);
    setTimeout(() => {
      harness.emitEvent("requestfinished", inFlightReq);
    }, 30);
    await settlePromise;
    assert.ok(harness.rafCount() - rafBeforeWs >= 2);

    // (6a) project_lifecycle_state refreshes scopeTracker on session/epoch transition
    sessionMode = "transitioned";
    await waitForApiV2Barrier(
      harness.page,
      {
        kind: "project_lifecycle_state",
        expected_state: "Untitled project · unsaved",
        timeout_ms: 1500,
      },
      ctx,
    );
    assert.deepEqual(scopeTracker.current(), {
      session_id: "sess_new_2",
      session_epoch: "2",
      request_scope_epoch: "scope:2",
    });

    // (6b) project_lifecycle_state handles 404 close and clears scopeTracker pin to null
    sessionMode = "closed";
    projectStateEl.attributes["data-project-document-state"] = "No project";
    projectStateEl.textContent = "No project";
    harness.roots.push(
      makeFakeElement({
        tagName: "div",
        attributes: { "data-state": "no-session" },
        textContent: "Welcome",
      }),
    );
    await waitForApiV2Barrier(
      harness.page,
      {
        kind: "project_lifecycle_state",
        expected_state: "No project",
        expect_no_session: true,
        timeout_ms: 1500,
      },
      ctx,
    );
    assert.equal(scopeTracker.current(), null);
  } finally {
    srv.close();
  }
});

// ---------------------------------------------------------------------------
// 5. executeUiStage end-to-end orchestration + assertions + action coverage
// ---------------------------------------------------------------------------

test("executeUiStage captures baseline, executes setup_actions + seal_action, awaits barriers, and verifies stage assertions", async () => {
  let sceneRevision = 7;

  const srv = http.createServer((req, res) => {
    res.setHeader("content-type", "application/json");
    if (req.url === "/v2/sessions/current/model/scene") {
      res.writeHead(200);
      res.end(JSON.stringify({ revision: sceneRevision, objects: [] }));
      return;
    }
    if (req.url === "/v2/sessions/current/status") {
      res.writeHead(200);
      res.end(
        JSON.stringify({
          session: {
            session_id: "sess_stage",
            session_epoch: "1",
            request_scope_epoch: "scope:1",
          },
          resources: {
            scene_revision: sceneRevision,
            field_revision: 1,
            fields_revision: 1,
            mesh_revision: 0,
            mesh_build_revision: 0,
            topology_revision: 0,
            workspace_revision: 1,
            visualization_state_revision: 1,
            display_revision: 1,
            commands_revision: 0,
          },
        }),
      );
      return;
    }
    res.writeHead(404).end();
  });
  await new Promise<void>((r) => srv.listen(0, "127.0.0.1", r));
  const apiBaseUrl = `http://127.0.0.1:${(srv.address() as any).port}`;

  try {
    const msInput = makeFakeElement({
      tagName: "input",
      attributes: { "aria-label": "Saturation magnetization Ms" },
      value: "800e3",
    });
    const dirtyBadge = makeFakeElement({
      tagName: "span",
      attributes: { "data-testid": "inspector-dirty-badge" },
      textContent: "Draft",
      visible: false,
    });
    const footerBar = makeFakeElement({
      tagName: "footer",
      className: "fm-inspector__action-bar",
      attributes: { "data-edit-mode": "staged", "data-tone": "draft" },
    });
    const applyBtn = makeFakeElement({
      tagName: "button",
      attributes: { "data-testid": "inspector-apply-button" },
      textContent: "Apply",
      onClick: () => {
        sceneRevision = 8;
        dirtyBadge.visible = false;
        dirtyBadge.textContent = "";
        footerBar.attributes["data-tone"] = "idle";
      },
    });
    const inspectorSection = makeFakeElement({
      tagName: "section",
      className: "fm-inspector",
      attributes: { "data-domain": "material" },
      children: [msInput, dirtyBadge, footerBar, applyBtn],
    });
    const chartSurface = makeFakeElement({
      tagName: "canvas",
      rect: { x: 20, y: 20, width: 320, height: 180 },
    });
    const chartContainer = makeFakeElement({
      tagName: "div",
      attributes: {
        "data-testid": "analysis-energy-chart",
        "data-slot": "scientific-chart",
        "data-has-series": "true",
      },
      rect: { x: 20, y: 20, width: 320, height: 180 },
      children: [chartSurface],
    });
    const viewportCanvas = makeFakeElement({
      tagName: "canvas",
      rect: { x: 0, y: 0, width: 640, height: 480 },
    });
    const viewportSection = makeFakeElement({
      tagName: "section",
      attributes: { "data-testid": "viewport-3d" },
      rect: { x: 0, y: 0, width: 640, height: 480 },
      children: [viewportCanvas],
    });
    const waveguideNode = makeFakeElement({
      tagName: "div",
      attributes: {
        "data-node-id": "model:object:waveguide",
        role: "treeitem",
        "aria-label": "Waveguide",
      },
      textContent: "Waveguide",
      onClick: () => {
        dirtyBadge.visible = true;
      },
    });

    const harness = createFakePageHarness(
      [waveguideNode, inspectorSection, chartContainer, viewportSection],
      `${apiBaseUrl}/workspace`,
    );
    harness.windowObj.__FULLMAG_TEST_HOOKS__ = {
      version: "1.0.0",
      getSceneRevision: () => sceneRevision,
      getWebGLHealth: () => ({
        hasContext: true,
        isContextLost: false,
        renderer: "ANGLE (SwiftShader)",
        drawingBuffer: [640, 480],
      }),
    };

    const stage: UiStageSpec = {
      stage_id: "stage_1",
      title: "Select Waveguide and commit Ms = 860e3 in staged Inspector",
      setup_actions: [
        {
          kind: "click",
          target: { strategy: "scene_node", label: "Waveguide", node_kind: "object" },
        },
        {
          kind: "numeric_commit",
          target: {
            strategy: "form_label",
            scope: "#fm-inspector",
            label: "Saturation magnetization Ms",
          },
          value: "860e3",
          commit_via: "Enter",
        },
      ],
      seal_action: {
        kind: "inspector_apply",
        target: {
          strategy: "scoped_testid",
          scope: "#fm-inspector",
          testid: "inspector-apply-button",
        },
        assert_dom_root_preserved: true,
      },
      barriers: [{ kind: "scene_revision_advance", min_delta: 1 }],
      assertions: [
        {
          kind: "dom_text_contains",
          target: {
            strategy: "scoped_testid",
            scope: "#fm-inspector",
            testid: "inspector-dirty-badge",
          },
          absent: true,
        },
        {
          kind: "dom_value_equals",
          target: {
            strategy: "form_label",
            scope: "#fm-inspector",
            label: "Saturation magnetization Ms",
          },
          expected: "860e3",
        },
        {
          kind: "dom_attribute_equals",
          target: { strategy: "css_fallback", selector: ".fm-inspector" },
          attribute: "data-domain",
          expected: "material",
        },
        {
          kind: "dom_visible",
          target: { strategy: "scoped_testid", testid: "viewport-3d" },
          expected: true,
        },
        {
          kind: "inspector_clean",
          scope: "#fm-inspector",
        },
        {
          kind: "echarts_non_empty",
          target: { strategy: "scoped_testid", testid: "analysis-energy-chart" },
        },
        {
          kind: "viewport_3d_healthy",
          min_pixel_entropy_bits: 0.45,
        },
      ],
      guardian_checkpoint: "quick",
    };

    const ctx: StageExecutionContext = {
      apiBaseUrl,
      pollIntervalMs: 15,
      defaultBarrierTimeoutMs: 1500,
      defaultAssertionTimeoutMs: 1000,
    };

    await executeUiStage(harness.page, stage, ctx);
    assert.equal(sceneRevision, 8);
    assert.equal(msInput.value, "860e3");

    // Also test remaining UiActionSpec variants (toggle_switch, select_option, file_upload, noop_seal)
    const pkgDir = mkdtempSync(path.join(tmpdir(), "fmv-stage-pkg-"));
    try {
      const fixtureFile = path.join(pkgDir, "sample.fms");
      writeFileSync(fixtureFile, "PK\x03\x04mock");

      const toggleBtn = makeFakeElement({
        tagName: "button",
        attributes: {
          "data-testid": "pbc-switch",
          role: "switch",
          "aria-checked": "false",
        },
        onClick: () => {
          toggleBtn.attributes["aria-checked"] =
            toggleBtn.attributes["aria-checked"] === "true" ? "false" : "true";
        },
      });
      const radixTrigger = makeFakeElement({
        tagName: "button",
        attributes: { "data-testid": "integrator-select", role: "combobox" },
      });
      let selectedIntegrator = "rk45";
      const radixOption = makeFakeElement({
        tagName: "div",
        attributes: { role: "option" },
        textContent: "Dormand-Prince RK45",
        onClick: () => {
          selectedIntegrator = "Dormand-Prince RK45";
        },
      });
      const fileInput = makeFakeElement({
        tagName: "input",
        attributes: { "data-testid": "fms-file-input", type: "file" },
      });

      harness.roots.push(toggleBtn, radixTrigger, radixOption, fileInput);

      await executeUiAction(
        harness.page,
        {
          kind: "toggle_switch",
          target: { strategy: "scoped_testid", testid: "pbc-switch" },
          expected_checked: true,
        },
        { packageDir: pkgDir },
      );
      assert.equal(toggleBtn.attributes["aria-checked"], "true");

      await executeUiAction(
        harness.page,
        {
          kind: "select_option",
          target: { strategy: "scoped_testid", testid: "integrator-select" },
          option_label: "Dormand-Prince RK45",
        },
        { packageDir: pkgDir },
      );
      assert.equal(selectedIntegrator, "Dormand-Prince RK45");

      await executeUiAction(
        harness.page,
        {
          kind: "file_upload",
          target: { strategy: "scoped_testid", testid: "fms-file-input" },
          fixture_path: "sample.fms",
        },
        { packageDir: pkgDir },
      );
      assert.ok(harness.log.some((e) => e.op === "setInputFiles" && e.detail === fixtureFile));

      // Path traversal in file_upload must fail closed
      await assert.rejects(
        () =>
          executeUiAction(
            harness.page,
            {
              kind: "file_upload",
              target: { strategy: "scoped_testid", testid: "fms-file-input" },
              fixture_path: "../escape.fms",
            },
            { packageDir: pkgDir },
          ),
        /path traversal|escapes/i,
      );

      await executeUiAction(harness.page, { kind: "noop_seal", reason: "manual close" });
    } finally {
      rmSync(pkgDir, { recursive: true, force: true });
    }

    // Verify negative assertion failure on uniform blank WebGL render
    const blankRgba = new Uint8Array(16 * 16 * 4);
    harness.setScreenshotPng(encodePngRgba({ width: 16, height: 16, data: blankRgba }));
    await assert.rejects(
      () =>
        evaluateUiStageAssertion(
          harness.page,
          { kind: "viewport_3d_healthy", min_pixel_entropy_bits: 0.2 },
          { defaultAssertionTimeoutMs: 120, pollIntervalMs: 20 },
        ),
      /VIEWPORT_3D_UNHEALTHY/,
    );
  } finally {
    srv.close();
  }
});

// ---------------------------------------------------------------------------
// 6. Hard architectural invariant: Zero waitForTimeout in src/stages/
// ---------------------------------------------------------------------------

test("waitForApiV2Barrier retries HTTP 409 via scopeTracker, detects client-ack / topology field renders, and guards unnamed lifecycle transitions", async () => {
  let activeEpoch = "1";
  let ackRevision = 3;
  let saw409Retry = false;

  const srv = http.createServer((req, res) => {
    res.setHeader("content-type", "application/json");
    const scopeHdr = String(req.headers["x-fullmag-session-scope"] ?? "");

    if (req.url === "/v2/sessions/current/status") {
      res.writeHead(200);
      res.end(
        JSON.stringify({
          session: {
            session_id: "sess_epoch_test",
            session_epoch: activeEpoch,
            request_scope_epoch: `scope:${activeEpoch}`,
          },
          resources: {
            scene_revision: 6,
            field_revision: 5,
            fields_revision: 5,
            mesh_revision: 1,
            mesh_build_revision: 1,
            topology_revision: 1,
            workspace_revision: 1,
            visualization_state_revision: 2,
            display_revision: 2,
            commands_revision: 0,
          },
        }),
      );
      return;
    }

    if (req.url === "/v2/sessions/current/model/scene") {
      if (!scopeHdr.includes(`epoch=${activeEpoch}`)) {
        saw409Retry = true;
        res.writeHead(409);
        res.end(JSON.stringify({ error: "stale session epoch" }));
        return;
      }
      res.writeHead(200);
      res.end(JSON.stringify({ revision: 6, objects: [] }));
      return;
    }

    if (req.url === "/v2/sessions/current/visualization/client-acks") {
      res.writeHead(200);
      res.end(JSON.stringify({ revision: ackRevision, entries: [] }));
      return;
    }

    res.writeHead(404).end();
  });
  await new Promise<void>((r) => srv.listen(0, "127.0.0.1", r));
  const apiBaseUrl = `http://127.0.0.1:${(srv.address() as any).port}`;

  try {
    const harness = createFakePageHarness([], `${apiBaseUrl}/workspace`);
    let pin: StageSessionScopePin | null = {
      session_id: "sess_epoch_test",
      session_epoch: "1",
      request_scope_epoch: "scope:1",
    };
    const scopeTracker: StageScopeTrackerLike = {
      getApiBaseUrl: () => apiBaseUrl,
      current: () => pin,
      refreshFromStatus: async () => {
        const r = await fetch(`${apiBaseUrl}/v2/sessions/current/status`);
        const body = (await r.json()) as any;
        pin = {
          session_id: body.session.session_id,
          session_epoch: String(body.session.session_epoch),
          request_scope_epoch: body.session.request_scope_epoch,
        };
        return pin;
      },
    };

    // Bump server epoch while tracker still holds stale epoch=1 -> 409 triggers refreshFromStatus() + retry!
    activeEpoch = "2";
    const ctx: StageExecutionContext = {
      apiBaseUrl,
      scopeTracker,
      pollIntervalMs: 15,
      defaultBarrierTimeoutMs: 1500,
      baseline: {
        sceneRevision: 5,
        meshBuildRevision: 1,
        topologyRevision: 1,
        latestMeshSuccessKey: null,
        activeRunId: null,
        activeRunStatus: null,
        completedCommandIds: new Set(),
        commandsRevision: 0,
        fieldRevision: 5,
        clientAckRevision: 3,
        workspaceRevision: 1,
        visualizationStateRevision: 1,
        displayRevision: 1,
        sessionId: "sess_epoch_test",
        sessionEpoch: "2",
      },
    };

    await waitForApiV2Barrier(
      harness.page,
      { kind: "scene_revision_advance", min_delta: 1, timeout_ms: 1000 },
      ctx,
    );
    assert.equal(saw409Retry, true);
    assert.equal(scopeTracker.current()?.session_epoch, "2");

    // Quantity switch: field_revision stays 5, but visualization/client-acks revision advances 3 -> 4!
    setTimeout(() => {
      ackRevision = 4;
    }, 25);
    await waitForApiV2Barrier(
      harness.page,
      { kind: "field_revision_rendered", min_frames: 2, timeout_ms: 1000 },
      ctx,
    );
    assert.equal(ackRevision, 4);

    // Unnamed project_lifecycle_state waits until session_epoch transitions 2 -> 3 rather than returning prematurely on epoch 2
    setTimeout(() => {
      activeEpoch = "3";
    }, 30);
    await waitForApiV2Barrier(
      harness.page,
      { kind: "project_lifecycle_state", timeout_ms: 1000 },
      ctx,
    );
    assert.equal(scopeTracker.current()?.session_epoch, "3");
  } finally {
    srv.close();
  }
});

test("Fix Round 1 (Critical & Minor): simulation_run_completed sends X-Fullmag-Session-Scope without scopeTracker, fails closed on 400/500, ignores mesh_build commands, and reads async mutationTracker command_id", async () => {
  let forceSessionErrorsStatus = 200;
  let seenSessionErrorsScopeHeader = "";

  const srv = http.createServer((req, res) => {
    res.setHeader("content-type", "application/json");
    const url = req.url ?? "";

    if (url === "/v2/sessions/current/status") {
      res.writeHead(200);
      res.end(
        JSON.stringify({
          session: {
            session_id: "sess_auto_scope",
            session_epoch: "4",
            request_scope_epoch: "scope:4",
          },
          resources: { scene_revision: 1, field_revision: 1 },
        }),
      );
      return;
    }

    if (url === "/v2/sessions/current/simulation/commands") {
      res.writeHead(200);
      res.end(
        JSON.stringify({
          revision: 3,
          pending_count: 0,
          accepted_count: 0,
          dispatched_count: 0,
          running_count: 0,
          completed_count: 2,
          rejected_count: 1,
          failed_count: 0,
          commands: [
            // Historical rejected command before stage
            { command_id: "cmd_old_rejected", kind: "run", status: "rejected", run_id: null },
            // Run command executed in this stage
            { command_id: "cmd_real_solve", kind: "solve", status: "completed", run_id: "run_99" },
            // Non-solver mesh_build command later in queue that must NOT shadow cmd_real_solve
            { command_id: "cmd_mesh_1", kind: "mesh_build", status: "failed", run_id: null },
          ],
        }),
      );
      return;
    }

    if (url === "/v2/sessions/current/simulation/commands/cmd_real_solve") {
      res.writeHead(200);
      res.end(
        JSON.stringify({
          command_id: "cmd_real_solve",
          kind: "solve",
          run_id: "run_99",
          status: "completed",
          error: null,
        }),
      );
      return;
    }

    if (url === "/v2/sessions/current/simulation/commands/cmd_mesh_1") {
      res.writeHead(200);
      res.end(
        JSON.stringify({
          command_id: "cmd_mesh_1",
          kind: "mesh_build",
          run_id: null,
          status: "failed",
          error: "should not be queried as simulation run",
        }),
      );
      return;
    }

    if (url === "/v2/sessions/current/simulation/runs/run_99") {
      res.writeHead(200);
      res.end(
        JSON.stringify({
          run_id: "run_99",
          session_id: "sess_auto_scope",
          revision: 7,
          status: "completed",
        }),
      );
      return;
    }

    if (url === "/v2/sessions/current/diagnostics/session-errors") {
      seenSessionErrorsScopeHeader = String(req.headers["x-fullmag-session-scope"] ?? "");
      if (forceSessionErrorsStatus !== 200) {
        res.writeHead(forceSessionErrorsStatus);
        res.end(JSON.stringify({ error: "forced session-errors failure" }));
        return;
      }
      if (!seenSessionErrorsScopeHeader.includes("session=sess_auto_scope")) {
        res.writeHead(400);
        res.end(
          JSON.stringify({
            error: "session error history requires X-Fullmag-Session-Scope",
          }),
        );
        return;
      }
      res.writeHead(200);
      res.end(
        JSON.stringify({
          sessionId: "sess_auto_scope",
          revision: 1,
          clearGeneration: 0,
          entries: [],
        }),
      );
      return;
    }

    res.writeHead(404).end();
  });

  await new Promise<void>((r) => srv.listen(0, "127.0.0.1", r));
  const apiBaseUrl = `http://127.0.0.1:${(srv.address() as any).port}`;

  try {
    const harness = createFakePageHarness([], `${apiBaseUrl}/workspace`);

    // 1. Without scopeTracker: resolves X-Fullmag-Session-Scope from /status, filters out mesh_build, succeeds!
    await waitForApiV2Barrier(
      harness.page,
      { kind: "simulation_run_completed", timeout_ms: 1000 },
      {
        apiBaseUrl,
        pollIntervalMs: 15,
        baseline: {
          sceneRevision: 1,
          meshBuildRevision: 0,
          latestMeshSuccessKey: null,
          activeRunId: null,
          activeRunStatus: null,
          completedCommandIds: new Set(["cmd_old_rejected"]),
          commandsRevision: 1,
          fieldRevision: 1,
          workspaceRevision: 1,
          visualizationStateRevision: 1,
          displayRevision: 1,
          sessionId: "sess_auto_scope",
          sessionEpoch: "4",
        },
      },
    );
    assert.ok(seenSessionErrorsScopeHeader.includes("session=sess_auto_scope"));
    assert.ok(seenSessionErrorsScopeHeader.includes("epoch=4"));

    // 2. captureStageBaseline captures ALL terminal command IDs (completed, rejected, failed)
    const captured = await captureStageBaseline(harness.page, { apiBaseUrl });
    assert.equal(captured.completedCommandIds.has("cmd_old_rejected"), true);
    assert.equal(captured.completedCommandIds.has("cmd_real_solve"), true);
    assert.equal(captured.completedCommandIds.has("cmd_mesh_1"), true);

    // 3. Async in-flight POST /simulation/commands completing AFTER waitForApiV2Barrier starts:
    // activeTracker delays polling while inFlightCount > 0 and picks up response command_id dynamically!
    const postCmdReq = {
      method: () => "POST",
      url: () => `${apiBaseUrl}/v2/sessions/current/simulation/commands`,
    };
    const asyncBarrierPromise = waitForApiV2Barrier(
      harness.page,
      { kind: "simulation_run_completed", timeout_ms: 1000 },
      {
        apiBaseUrl,
        pollIntervalMs: 15,
        baseline: captured,
      },
    );
    harness.emitEvent("request", postCmdReq);
    setTimeout(() => {
      harness.emitEvent("response", {
        url: () => `${apiBaseUrl}/v2/sessions/current/simulation/commands`,
        status: () => 202,
        request: () => ({ method: () => "POST" }),
        json: async () => ({ command_id: "cmd_real_solve", run_id: "run_99" }),
      });
      harness.emitEvent("requestfinished", postCmdReq);
    }, 25);
    await asyncBarrierPromise;

    // 4. When /diagnostics/session-errors returns HTTP 500 or HTTP 400, must FAIL CLOSED (never pass as clean!)
    forceSessionErrorsStatus = 500;
    await assert.rejects(
      () =>
        waitForApiV2Barrier(
          harness.page,
          { kind: "simulation_run_completed", timeout_ms: 400 },
          { apiBaseUrl, pollIntervalMs: 15 },
        ),
      /SESSION_ERRORS_CHECK_FAILED/,
    );
  } finally {
    srv.close();
  }
});

test("Fix Round 1 (Important #1): project_lifecycle_state matches real ProjectDocumentStatus.tsx (null on empty + dirty ' · unsaved' suffix)", async () => {
  let hasActiveSession = true;
  const srv = http.createServer((req, res) => {
    res.setHeader("content-type", "application/json");
    if (req.url === "/v2/sessions/current/status") {
      if (!hasActiveSession) {
        res.writeHead(404);
        res.end(JSON.stringify({ error: "no active workspace" }));
        return;
      }
      res.writeHead(200);
      res.end(
        JSON.stringify({
          session: {
            session_id: "sess_proj",
            session_epoch: "1",
            request_scope_epoch: "scope:1",
          },
          resources: {},
        }),
      );
      return;
    }
    res.writeHead(404).end();
  });
  await new Promise<void>((r) => srv.listen(0, "127.0.0.1", r));
  const apiBaseUrl = `http://127.0.0.1:${(srv.address() as any).port}`;

  try {
    // Real ProjectDocumentStatusLabel DOM for dirty "Untitled project":
    // data-project-document-state="ready", child .fm-header__project-status-name="Untitled project",
    // child .fm-header__project-status-dirty=" · unsaved"
    const dirtyProjectHeader = makeFakeElement({
      tagName: "span",
      className: "fm-header__project-status",
      attributes: { "data-project-document-state": "ready" },
      children: [
        makeFakeElement({
          tagName: "span",
          className: "fm-header__project-status-name",
          textContent: "Untitled project",
        }),
        makeFakeElement({
          tagName: "span",
          className: "fm-header__project-status-dirty",
          textContent: " · unsaved",
        }),
      ],
    });

    const harness = createFakePageHarness([dirtyProjectHeader], `${apiBaseUrl}/workspace`);

    // Spec §3.4 canonical expected_state: "Untitled project" must match dirty "Untitled project · unsaved"
    await waitForApiV2Barrier(
      harness.page,
      {
        kind: "project_lifecycle_state",
        expected_state: "Untitled project",
        timeout_ms: 800,
      },
      { apiBaseUrl, pollIntervalMs: 15 },
    );

    // Real ProjectDocumentStatus returns null on empty/closed project (zero [data-project-document-state] in DOM!),
    // leaving only [data-state="no-session"]. Both expected_state: "No project" + expect_no_session: true AND
    // expected_state: "no-session" must succeed!
    hasActiveSession = false;
    harness.roots.length = 0;
    harness.roots.push(
      makeFakeElement({
        tagName: "main",
        attributes: { "data-state": "no-session" },
        textContent: "Start screen",
      }),
    );

    await waitForApiV2Barrier(
      harness.page,
      {
        kind: "project_lifecycle_state",
        expected_state: "No project",
        expect_no_session: true,
        timeout_ms: 800,
      },
      { apiBaseUrl, pollIntervalMs: 15 },
    );

    await waitForApiV2Barrier(
      harness.page,
      {
        kind: "project_lifecycle_state",
        expected_state: "no-session",
        timeout_ms: 800,
      },
      { apiBaseUrl, pollIntervalMs: 15 },
    );
  } finally {
    srv.close();
  }
});

test("Fix Round 1 (Important #2): CommitBar.tsx support in commitInspectorStagedEdit/inspector_clean and post-barrier DOM root re-verification in executeUiStage", async () => {
  let sceneRevision = 10;
  const srv = http.createServer((req, res) => {
    res.setHeader("content-type", "application/json");
    if (req.url === "/v2/sessions/current/model/scene") {
      res.writeHead(200);
      res.end(JSON.stringify({ revision: sceneRevision, objects: [] }));
      return;
    }
    if (req.url === "/v2/sessions/current/status") {
      res.writeHead(200);
      res.end(
        JSON.stringify({
          session: { session_id: "s1", session_epoch: "1", request_scope_epoch: "sc:1" },
          resources: { scene_revision: sceneRevision },
        }),
      );
      return;
    }
    res.writeHead(404).end();
  });
  await new Promise<void>((r) => srv.listen(0, "127.0.0.1", r));
  const apiBaseUrl = `http://127.0.0.1:${(srv.address() as any).port}`;

  try {
    // 1. Unified CommitBar with data-tone="warn" / .fm-inspector__commit-status--conflict must FAIL inspector_clean
    const commitStatus = makeFakeElement({
      tagName: "div",
      className: "fm-inspector__commit-status fm-inspector__commit-status--conflict",
      textContent: "1 field conflict with server",
    });
    const commitBtn = makeFakeElement({
      tagName: "button",
      className: "fm-inspector__commit-btn",
      attributes: { "data-testid": "commit-apply" },
      textContent: "ApplyCtrl ↵",
    });
    const commitBar = makeFakeElement({
      tagName: "footer",
      className: "fm-inspector__commit-bar",
      attributes: {
        "data-mode": "staged",
        "data-slot": "inspector-commit-bar",
        "data-tone": "warn",
      },
      children: [commitStatus, commitBtn],
    });
    const inspector = makeFakeElement({
      tagName: "section",
      className: "fm-inspector",
      children: [commitBar],
    });

    const harness = createFakePageHarness([inspector], `${apiBaseUrl}/workspace`);

    await assert.rejects(
      () =>
        evaluateUiStageAssertion(
          harness.page,
          { kind: "inspector_clean", scope: "#fm-inspector" },
          { defaultAssertionTimeoutMs: 80, pollIntervalMs: 15 },
        ),
      /STAGE_ASSERTION_FAILED\(inspector_clean\)/,
    );

    // 2. Async remount of .fm-inspector occurring DURING scene_revision_advance barrier (after click already returned!)
    // must be caught by executeUiStage post-barrier DOM root identity re-check!
    commitBtn.onClick = () => {
      commitBar.attributes["data-tone"] = "neutral";
      commitStatus.className = "fm-inspector__commit-status";
      commitStatus.textContent = "Up to date";
      setTimeout(() => {
        // React receives WebSocket/HTTP scene_revision=11 and remounts .fm-inspector asynchronously!
        harness.roots[0] = makeFakeElement({
          tagName: "section",
          className: "fm-inspector",
          children: [commitBar],
        });
        sceneRevision = 11;
      }, 25);
    };

    const stage: UiStageSpec = {
      stage_id: "stage_post_barrier_remount",
      title: "Detect async post-barrier .fm-inspector remount",
      setup_actions: [],
      seal_action: {
        kind: "inspector_apply",
        target: { strategy: "scoped_testid", scope: "#fm-inspector", testid: "commit-apply" },
        assert_dom_root_preserved: true,
      },
      barriers: [{ kind: "scene_revision_advance", min_delta: 1, timeout_ms: 1000 }],
      assertions: [{ kind: "inspector_clean", scope: "#fm-inspector" }],
      guardian_checkpoint: "none",
    };

    await assert.rejects(
      () =>
        executeUiStage(harness.page, stage, {
          apiBaseUrl,
          pollIntervalMs: 10,
          defaultBarrierTimeoutMs: 1000,
        }),
      /INSPECTOR_ROOT_REMOUNTED/,
    );
  } finally {
    srv.close();
  }
});

test("Fix Round 1 (Important #3): scene_node locator avoids strict-mode prefix collisions ('Box' vs 'Box 1') and preserves node_id priority over earlier DOM siblings", async () => {
  const harness = createFakePageHarness([
    // Earlier sibling in DOM order with overlapping prefix "Box 1" and another "Layer" in a different group
    makeFakeElement({
      tagName: "div",
      attributes: {
        "data-node-id": "model:object:box_1",
        role: "treeitem",
        "aria-label": "Box 1",
      },
      textContent: "Box 1",
    }),
    makeFakeElement({
      tagName: "div",
      attributes: {
        "data-node-id": "model:object:box",
        role: "treeitem",
        "aria-label": "Box",
      },
      textContent: "Box",
    }),
    makeFakeElement({
      tagName: "div",
      attributes: {
        "data-node-id": "model:object:box:visualization",
        role: "treeitem",
        "aria-label": "Visualization",
      },
      textContent: "Visualization",
    }),
    makeFakeElement({
      tagName: "div",
      attributes: {
        "data-node-id": "model:region:layer_early",
        role: "treeitem",
        "aria-label": "Layer",
      },
      textContent: "EarlySibling",
    }),
    makeFakeElement({
      tagName: "div",
      attributes: {
        "data-node-id": "model:object:layer_target",
        role: "treeitem",
        "aria-label": "Layer",
      },
      textContent: "TargetLayer",
    }),
    makeFakeElement({
      tagName: "div",
      attributes: {
        "data-node-id": "model:object:vis_obj",
        role: "treeitem",
        "aria-label": "Visualization",
      },
      textContent: "Visualization",
    }),
    makeFakeElement({
      tagName: "div",
      attributes: {
        "data-node-id": "model:object:vis_obj:visualization",
        role: "treeitem",
        "aria-label": "Visualization",
      },
      textContent: "Visualization",
    }),
  ]);

  // 0. Even if an object is named "Visualization", node_kind: "object" excludes child ":visualization" rows
  const visObjLoc = resolveSemanticLocator(harness.page, {
    strategy: "scene_node",
    label: "Visualization",
    node_kind: "object",
  });
  assert.equal(await visObjLoc.count(), 1);
  assert.equal(await visObjLoc.getAttribute("data-node-id"), "model:object:vis_obj");

  // 1. Label "Box" without node_id must match ONLY "Box" (count === 1), never "Box 1" or ":visualization"
  const boxLoc = resolveSemanticLocator(harness.page, {
    strategy: "scene_node",
    label: "Box",
    node_kind: "object",
  });
  assert.equal(await boxLoc.count(), 1);
  assert.equal(await boxLoc.getAttribute("data-node-id"), "model:object:box");

  // 2. When node_id "model:object:layer_target" exists, it must win strictly over earlier DOM sibling with aria-label="Layer"!
  const layerByIdLoc = resolveSemanticLocator(harness.page, {
    strategy: "scene_node",
    node_id: "model:object:layer_target",
    label: "Layer",
    node_kind: "object",
  });
  assert.equal(await layerByIdLoc.count(), 1);
  assert.equal(await layerByIdLoc.textContent(), "TargetLayer");

  // 3. When node_id is stale/regenerated, it falls back cleanly to label="Layer" with node_kind="object"
  const layerFallbackLoc = resolveSemanticLocator(harness.page, {
    strategy: "scene_node",
    node_id: "model:object:stale_uuid_deleted",
    label: "Layer",
    node_kind: "object",
  });
  assert.equal(await layerFallbackLoc.count(), 1);
  assert.equal(await layerFallbackLoc.getAttribute("data-node-id"), "model:object:layer_target");
});

test("src/stages/ and all testlab/workers/*/src/ files contain zero waitForTimeout calls anywhere, and resolveStageApiBaseUrl prioritizes backend/observer env vars over TESTLAB_UI_TARGET_URL", () => {
  const stagesDir = path.resolve(import.meta.dirname, "../src/stages");
  assert.equal(existsSync(stagesDir), true, "src/stages directory must exist");
  const files = readdirSync(stagesDir).filter((f) => f.endsWith(".ts"));
  assert.ok(files.length >= 3, "Expected locators.ts, barriers.ts, actions.ts");
  for (const file of files) {
    const source = readFileSync(path.join(stagesDir, file), "utf8");
    assert.equal(
      source.includes("waitForTimeout"),
      false,
      `Forbidden waitForTimeout found in src/stages/${file}`,
    );
  }

  // Minor #6: Scan ALL worker packages under testlab/workers/*/src/**
  const workersRoot = path.resolve(import.meta.dirname, "../..");
  const walkWorkerSrc = (dir: string): string[] => {
    const acc: string[] = [];
    if (!existsSync(dir)) return acc;
    for (const ent of readdirSync(dir, { withFileTypes: true })) {
      const full = path.join(dir, ent.name);
      if (ent.isDirectory()) {
        acc.push(...walkWorkerSrc(full));
      } else if (ent.isFile() && (ent.name.endsWith(".ts") || ent.name.endsWith(".mjs"))) {
        acc.push(full);
      }
    }
    return acc;
  };
  for (const pkg of ["playwright", "ui", "common", "solver"]) {
    const srcFiles = walkWorkerSrc(path.join(workersRoot, pkg, "src"));
    assert.ok(srcFiles.length > 0, `Expected source files in workers/${pkg}/src`);
    for (const fullPath of srcFiles) {
      const src = readFileSync(fullPath, "utf8");
      assert.equal(
        src.includes("waitForTimeout"),
        false,
        `Forbidden waitForTimeout found in ${path.relative(workersRoot, fullPath)}`,
      );
    }
  }

  // Important #2: resolveStageApiBaseUrl prioritizes CONTROL_ROOM_API_BASE, CONTROL_ROOM_API_BASE_URL, and TESTLAB_TARGET_OBSERVER_URL ahead of TESTLAB_UI_TARGET_URL
  const savedEnv = {
    CONTROL_ROOM_API_BASE: process.env.CONTROL_ROOM_API_BASE,
    CONTROL_ROOM_API_BASE_URL: process.env.CONTROL_ROOM_API_BASE_URL,
    TESTLAB_TARGET_OBSERVER_URL: process.env.TESTLAB_TARGET_OBSERVER_URL,
    TESTLAB_UI_TARGET_URL: process.env.TESTLAB_UI_TARGET_URL,
  };
  const fakePage = { url: () => "http://frontend-fallback:3000/workspace" } as any;
  try {
    delete process.env.CONTROL_ROOM_API_BASE;
    delete process.env.CONTROL_ROOM_API_BASE_URL;
    process.env.TESTLAB_UI_TARGET_URL = "http://static-frontend:8080/";
    process.env.TESTLAB_TARGET_OBSERVER_URL = "http://backend-observer:8081/";
    assert.equal(resolveStageApiBaseUrl(fakePage), "http://backend-observer:8081");

    process.env.CONTROL_ROOM_API_BASE_URL = "http://cr-api-base-url:8082/";
    assert.equal(resolveStageApiBaseUrl(fakePage), "http://cr-api-base-url:8082");

    process.env.CONTROL_ROOM_API_BASE = "http://cr-api-base:8083/";
    assert.equal(resolveStageApiBaseUrl(fakePage), "http://cr-api-base:8083");
  } finally {
    for (const [k, v] of Object.entries(savedEnv)) {
      if (v === undefined) delete process.env[k];
      else process.env[k] = v;
    }
  }
});

test("resolveComputeBarrierTimeoutMs scales mesh/simulation barriers with scenario timeout_s while preserving explicit overrides", () => {
  assert.equal(DEFAULT_MESH_BUILD_BARRIER_TIMEOUT_MS, 10 * 60 * 1000);
  assert.equal(DEFAULT_SIMULATION_RUN_BARRIER_TIMEOUT_MS, 60 * 60 * 1000);

  // Explicit barrier timeout_ms wins over everything
  assert.equal(
    resolveComputeBarrierTimeoutMs(45_000, 1500, DEFAULT_SIMULATION_RUN_BARRIER_TIMEOUT_MS, {
      TESTLAB_SCENARIO_TIMEOUT_MS: "14400000",
    }),
    45_000,
  );
  // Explicit ctx.defaultBarrierTimeoutMs (unit tests) wins over env
  assert.equal(
    resolveComputeBarrierTimeoutMs(undefined, 1500, DEFAULT_SIMULATION_RUN_BARRIER_TIMEOUT_MS, {
      TESTLAB_SCENARIO_TIMEOUT_MS: "14400000",
    }),
    1500,
  );
  // Live Playwright runs inherit multi-hour TESTLAB_SCENARIO_TIMEOUT_MS
  assert.equal(
    resolveComputeBarrierTimeoutMs(undefined, undefined, DEFAULT_SIMULATION_RUN_BARRIER_TIMEOUT_MS, {
      TESTLAB_SCENARIO_TIMEOUT_MS: "14400000",
    }),
    14_400_000,
  );
  // Missing/invalid env falls back to realistic compute barrier defaults
  assert.equal(
    resolveComputeBarrierTimeoutMs(undefined, undefined, DEFAULT_MESH_BUILD_BARRIER_TIMEOUT_MS, {}),
    DEFAULT_MESH_BUILD_BARRIER_TIMEOUT_MS,
  );
  assert.equal(
    resolveComputeBarrierTimeoutMs(undefined, undefined, DEFAULT_SIMULATION_RUN_BARRIER_TIMEOUT_MS, {
      TESTLAB_SCENARIO_TIMEOUT_MS: "invalid",
    }),
    DEFAULT_SIMULATION_RUN_BARRIER_TIMEOUT_MS,
  );
});
