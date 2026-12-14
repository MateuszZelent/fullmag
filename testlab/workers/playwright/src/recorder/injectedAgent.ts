import type {
  SemanticTargetLocator,
  UiActionSpec,
  Viewport3DCameraSnapshot,
} from "@testlab/contracts";

import type {
  BackgroundTrackingMode,
  InjectedRecorderAgentConfig,
  RecorderWireEvent,
  SealActionKindHint,
  SealModifier,
} from "./protocol.js";

export interface InstalledRecorderAgentHandle {
  getConfig(): InjectedRecorderAgentConfig;
  setSealModifier(sealModifier: SealModifier): void;
  setBackgroundTracking(mode: BackgroundTrackingMode): void;
  armOneShotTrustedPointerPassthrough(): void;
  snapshotDirtyInspectorDraftActions(): UiActionSpec[];
  synthesizeLocator(el: unknown): SemanticTargetLocator;
  teardown(): void;
}

interface DomRectLike {
  readonly left: number;
  readonly top: number;
  readonly width: number;
  readonly height: number;
}

interface DomElementLike {
  readonly tagName?: string;
  readonly id?: string;
  readonly className?: string;
  readonly textContent?: string | null;
  readonly value?: string;
  readonly checked?: boolean;
  readonly type?: string;
  readonly inputMode?: string;
  readonly parentElement?: DomElementLike | null;
  readonly children?: ArrayLike<DomElementLike>;
  readonly childNodes?: ArrayLike<{
    readonly nodeType?: number;
    readonly nodeValue?: string | null;
    readonly textContent?: string | null;
    readonly tagName?: string;
  }>;
  readonly options?: ArrayLike<{ readonly value?: string; readonly text?: string; readonly textContent?: string | null; readonly selected?: boolean }>;
  readonly selectedIndex?: number;
  getAttribute?(name: string): string | null;
  hasAttribute?(name: string): boolean;
  getBoundingClientRect?(): DomRectLike;
  matches?(selector: string): boolean;
  closest?(selector: string): DomElementLike | null;
  querySelector?(selector: string): DomElementLike | null;
  querySelectorAll?(selector: string): ArrayLike<DomElementLike>;
}

interface DomDocumentLike {
  readonly documentElement?: DomElementLike | null;
  readonly body?: DomElementLike | null;
  readonly activeElement?: DomElementLike | null;
  getElementById?(id: string): DomElementLike | null;
  querySelector?(selector: string): DomElementLike | null;
  querySelectorAll?(selector: string): ArrayLike<DomElementLike>;
  addEventListener?(type: string, fn: (ev: DomEventLike) => void, capture?: boolean): void;
  removeEventListener?(type: string, fn: (ev: DomEventLike) => void, capture?: boolean): void;
}

interface DomEventLike {
  readonly type?: string;
  readonly target?: unknown;
  readonly button?: number;
  readonly ctrlKey?: boolean;
  readonly metaKey?: boolean;
  readonly altKey?: boolean;
  readonly shiftKey?: boolean;
  readonly key?: string;
  readonly clientX?: number;
  readonly clientY?: number;
  preventDefault?(): void;
  stopPropagation?(): void;
  stopImmediatePropagation?(): void;
}

interface BrowserWindowLike {
  document?: DomDocumentLike;
  parent?: BrowserWindowLike;
  location?: { readonly origin?: string };
  localStorage?: {
    readonly length?: number;
    key?(index: number): string | null;
    getItem?(key: string): string | null;
  };
  CSS?: {
    escape?(value: string): string;
  };
  __FMV_PASSTHROUGH_NEXT_TRUSTED_POINTER__?: boolean;
  __FMV_RECORDER_AGENT__?: InstalledRecorderAgentHandle;
  __fmvRecorderEmit?: (event: RecorderWireEvent) => void;
  __FULLMAG_TEST_HOOKS__?: {
    getViewport3DCamera?: () => Viewport3DCameraSnapshot | null;
    getCodeMirrorView?: (slotId?: string) => {
      readonly state?: { readonly doc?: { toString?(): string; readonly length?: number } };
    } | null;
  };
  __FULLMAG_READ_VIEWPORT_3D_CAMERA_CONTROLS__?: () => Viewport3DCameraSnapshot | null;
  postMessage?(message: unknown, targetOrigin: string): void;
  addEventListener?(type: string, fn: (ev: DomEventLike) => void, capture?: boolean): void;
  removeEventListener?(type: string, fn: (ev: DomEventLike) => void, capture?: boolean): void;
}

/**
 * Self-contained browser runtime installer for `FullmagRecorderAgent`.
 * IMPORTANT: All helpers live inside this function body so `.toString()` serialization
 * inside `buildInjectedRecorderAgentScript(...)` produces a 100% standalone ES2023 script
 * with zero external closure variables.
 */
export function installRecorderAgentOnWindow(
  rawWin: unknown,
  initialConfig: InjectedRecorderAgentConfig,
): InstalledRecorderAgentHandle {
  const win = rawWin as BrowserWindowLike;
  const normalizedInitial: InjectedRecorderAgentConfig = {
    sealModifier: initialConfig?.sealModifier === "alt" ? "alt" : "ctrl",
    backgroundTracking:
      initialConfig?.backgroundTracking === "ignore_explore" ? "ignore_explore" : "track",
  };

  if (win.__FMV_RECORDER_AGENT__) {
    win.__FMV_RECORDER_AGENT__.setSealModifier(normalizedInitial.sealModifier);
    win.__FMV_RECORDER_AGENT__.setBackgroundTracking(normalizedInitial.backgroundTracking);
    return win.__FMV_RECORDER_AGENT__;
  }

  if (typeof win.__FMV_PASSTHROUGH_NEXT_TRUSTED_POINTER__ !== "boolean") {
    win.__FMV_PASSTHROUGH_NEXT_TRUSTED_POINTER__ = false;
  }

  let sealModifier: SealModifier = normalizedInitial.sealModifier;
  let backgroundTracking: BackgroundTrackingMode = normalizedInitial.backgroundTracking;
  let passthroughActiveGesture = false;
  let passthroughClearTimer: ReturnType<typeof setTimeout> | null = null;
  let pendingSwallowedPhysicalClicks = 0;
  let swallowClearTimer: ReturnType<typeof setTimeout> | null = null;

  // Uncommitted staged Inspector field draft actions (preserved across Phase 0 until Apply/Revert)
  let stagedInspectorDraftBuffer: UiActionSpec[] = [];
  let lastEnterCommittedEl: DomElementLike | null = null;
  let lastEnterCommittedValue: string | null = null;
  let lastOpenedSelectTriggerLocator: SemanticTargetLocator | null = null;

  // Pointer drag tracking on 3D WebGL canvas for orbit vs pick classification
  let activeCanvasDown: {
    readonly startX: number;
    readonly startY: number;
    readonly startPose: Viewport3DCameraSnapshot | null;
  } | null = null;

  const doc = win.document;

  function emitWireEvent(event: RecorderWireEvent): void {
    try {
      if (typeof win.__fmvRecorderEmit === "function") {
        win.__fmvRecorderEmit(event);
      }
    } catch {
      // Never throw into host application capture phase.
    }
    try {
      if (win.parent && win.parent !== win && typeof win.parent.postMessage === "function") {
        const origin = win.location?.origin || "*";
        win.parent.postMessage({ __fmvRecorderWireEvent: true, event }, origin);
      }
    } catch {
      // Cross-origin frame parent fallback ignored.
    }
  }

  function isDomElement(candidate: unknown): candidate is DomElementLike {
    return (
      Boolean(candidate) &&
      typeof candidate === "object" &&
      typeof (candidate as DomElementLike).tagName === "string"
    );
  }

  function cssQuoteAttr(value: string): string {
    return `"${value.replace(/\\/g, "\\\\").replace(/"/g, '\\"')}"`;
  }

  function cssEscapeIdent(value: string): string {
    if (typeof win.CSS?.escape === "function") {
      return win.CSS.escape(value);
    }
    return value.replace(/([^a-zA-Z0-9_-])/g, "\\$1");
  }

  function queryCount(root: DomElementLike | DomDocumentLike | null | undefined, selector: string): number {
    if (!root || typeof root.querySelectorAll !== "function") {
      return 0;
    }
    try {
      return root.querySelectorAll(selector).length;
    } catch {
      return 0;
    }
  }

  function collapseWhitespace(raw: string): string {
    return raw.replace(/\s+/g, " ").trim();
  }

  function extractAccessibleElementText(el: DomElementLike): string {
    // Exclude <kbd> shortcut hints (e.g. CommitBar `<kbd>Ctrl ↵</kbd>`), menu shortcut badges, and aria-hidden elements
    const tag = (el.tagName || "").toLowerCase();
    if (tag === "kbd") {
      return "";
    }
    if (el.getAttribute?.("aria-hidden") === "true") {
      return "";
    }
    const slot = el.getAttribute?.("data-slot") || "";
    if (slot.includes("shortcut")) {
      return "";
    }
    const cls = typeof el.className === "string" ? el.className : "";
    if (cls.includes("commit-kbd") || cls.includes("menu-shortcut")) {
      return "";
    }

    const childNodes = el.childNodes;
    if (childNodes && childNodes.length > 0) {
      const parts: string[] = [];
      for (let i = 0; i < childNodes.length; i += 1) {
        const node = childNodes[i];
        if (!node) continue;
        if (node.nodeType === 3) {
          const textVal = collapseWhitespace(String(node.nodeValue ?? node.textContent ?? ""));
          if (textVal) parts.push(textVal);
        } else if (node.nodeType === 1 || isDomElement(node)) {
          const piece = extractAccessibleElementText(node as unknown as DomElementLike);
          if (piece) parts.push(piece);
        }
      }
      return collapseWhitespace(parts.join(" "));
    }

    const children = el.children;
    if (children && children.length > 0) {
      const parts: string[] = [];
      for (let i = 0; i < children.length; i += 1) {
        const child = children[i];
        if (child) {
          const piece = extractAccessibleElementText(child);
          if (piece) parts.push(piece);
        }
      }
      return collapseWhitespace(parts.join(" "));
    }
    return collapseWhitespace(String(el.textContent || ""));
  }

  function stripTrailingMenuShortcut(text: string): string {
    return text
      .replace(
        /\s*(?:(?:Ctrl|Cmd|Control|Alt|Shift|Meta|Option)\s*(?:\+|\s)\s*)+(?:[A-Za-z0-9↵]|Enter|Backspace|Delete|Escape|Space|Tab|F\d{1,2})\s*$/,
        "",
      )
      .replace(/[⌘⌥⇧⌃]+[A-Za-z0-9↵]+$/, "")
      .trim();
  }

  function readCameraSnapshot(): Viewport3DCameraSnapshot | null {
    try {
      const raw =
        win.__FULLMAG_TEST_HOOKS__?.getViewport3DCamera?.() ??
        win.__FULLMAG_READ_VIEWPORT_3D_CAMERA_CONTROLS__?.() ??
        null;
      if (
        raw &&
        Array.isArray(raw.position) &&
        raw.position.length === 3 &&
        Array.isArray(raw.target) &&
        raw.target.length === 3
      ) {
        const up: readonly [number, number, number] =
          Array.isArray(raw.up) && raw.up.length === 3
            ? [Number(raw.up[0]), Number(raw.up[1]), Number(raw.up[2])]
            : [0, 0, 1];
        return {
          position: [Number(raw.position[0]), Number(raw.position[1]), Number(raw.position[2])],
          target: [Number(raw.target[0]), Number(raw.target[1]), Number(raw.target[2])],
          up,
          ...(typeof raw.zoom === "number" && Number.isFinite(raw.zoom) && raw.zoom > 0
            ? { zoom: raw.zoom }
            : {}),
          ...(typeof raw.projection === "string" && raw.projection.trim().length > 0
            ? { projection: raw.projection.trim() }
            : {}),
        };
      }
    } catch {
      // Ignore hook access errors.
    }
    return null;
  }

  function readLocalStorageSnapshot(): Record<string, string> {
    const snap: Record<string, string> = {};
    try {
      const ls = win.localStorage;
      if (!ls) return snap;
      const len = typeof ls.length === "number" ? ls.length : 0;
      for (let i = 0; i < len; i += 1) {
        const k = ls.key?.(i);
        if (!k) continue;
        if (
          k === "theme" ||
          k === "density" ||
          k.startsWith("fullmag") ||
          k.startsWith("cr-")
        ) {
          const val = ls.getItem?.(k);
          if (typeof val === "string") {
            snap[k] = val;
          }
        }
      }
    } catch {
      // localStorage may be unavailable in restricted contexts.
    }
    return snap;
  }

  function resolveEnclosingLandmark(el: DomElementLike): {
    readonly scope?: string;
    readonly scopeRoot: DomElementLike | DomDocumentLike;
  } {
    const inspectorRoot = el.closest?.("#fm-inspector, .fm-inspector") ?? null;
    if (inspectorRoot && inspectorRoot !== el) {
      return { scope: "#fm-inspector", scopeRoot: inspectorRoot };
    }
    const viewportRoot = el.closest?.('[data-testid="viewport-3d"]') ?? null;
    if (viewportRoot && viewportRoot !== el) {
      return { scope: '[data-testid="viewport-3d"]', scopeRoot: viewportRoot };
    }
    const dialogRoot = el.closest?.('[role="dialog"]') ?? null;
    if (dialogRoot && dialogRoot !== el) {
      return { scope: '[role="dialog"]', scopeRoot: dialogRoot };
    }
    return { scopeRoot: doc ?? el };
  }

  function inferImplicitAriaRole(el: DomElementLike): string | null {
    const explicit = el.getAttribute?.("role")?.trim();
    if (explicit) return explicit;
    const tag = (el.tagName || "").toLowerCase();
    if (tag === "button" || tag === "summary") return "button";
    if (tag === "a" && el.hasAttribute?.("href")) return "link";
    if (tag === "select") return "combobox";
    if (tag === "textarea") return "textbox";
    if (tag === "input") {
      const inputType = (el.getAttribute?.("type") || el.type || "text").toLowerCase();
      if (inputType === "checkbox") return "checkbox";
      if (inputType === "radio") return "radio";
      if (inputType === "button" || inputType === "submit" || inputType === "reset") return "button";
      return "textbox";
    }
    return null;
  }

  function readAccessibleName(el: DomElementLike, role: string | null): string | undefined {
    const ariaLabel = el.getAttribute?.("aria-label")?.trim();
    if (ariaLabel) {
      return role === "menuitem" ? stripTrailingMenuShortcut(ariaLabel) : ariaLabel;
    }
    const labelledBy = el.getAttribute?.("aria-labelledby")?.trim();
    if (labelledBy && doc) {
      const parts: string[] = [];
      for (const refId of labelledBy.split(/\s+/)) {
        const refEl = doc.getElementById?.(refId) ?? doc.querySelector?.(`#${cssEscapeIdent(refId)}`);
        if (refEl) {
          const piece = extractAccessibleElementText(refEl);
          if (piece) parts.push(piece);
        }
      }
      if (parts.length > 0) {
        const joined = collapseWhitespace(parts.join(" "));
        return role === "menuitem" ? stripTrailingMenuShortcut(joined) : joined;
      }
    }
    const text = extractAccessibleElementText(el);
    if (!text) return undefined;
    const cleaned = role === "menuitem" ? stripTrailingMenuShortcut(text) : text;
    return cleaned || undefined;
  }

  function findFormControlLabel(
    el: DomElementLike,
    scopeRoot: DomElementLike | DomDocumentLike,
  ): string | null {
    const elId = el.getAttribute?.("id")?.trim() || el.id?.trim();
    if (elId) {
      const labelSel = `label[for=${cssQuoteAttr(elId)}]`;
      const explicitLabel =
        scopeRoot.querySelector?.(labelSel) ?? doc?.querySelector?.(labelSel) ?? null;
      if (explicitLabel) {
        const txt = extractAccessibleElementText(explicitLabel);
        if (txt) return txt;
      }
    }
    const wrappingLabel = el.closest?.("label") ?? null;
    if (wrappingLabel) {
      const txt = extractAccessibleElementText(wrappingLabel);
      if (txt) return txt;
    }
    const labelledBy = el.getAttribute?.("aria-labelledby")?.trim();
    if (labelledBy && doc) {
      for (const refId of labelledBy.split(/\s+/)) {
        const refEl = doc.getElementById?.(refId) ?? doc.querySelector?.(`#${cssEscapeIdent(refId)}`);
        if (refEl) {
          const txt = extractAccessibleElementText(refEl);
          if (txt) return txt;
        }
      }
    }
    return null;
  }

  function buildStructuralCssFallback(
    el: DomElementLike,
    scopeRoot: DomElementLike | DomDocumentLike,
  ): string {
    const segments: string[] = [];
    let cur: DomElementLike | null | undefined = el;
    while (cur && cur !== scopeRoot && isDomElement(cur)) {
      const tag = (cur.tagName || "div").toLowerCase();
      if (tag === "html" || tag === "body") break;
      const curId = cur.getAttribute?.("id")?.trim() || cur.id?.trim();
      if (curId) {
        segments.unshift(`#${cssEscapeIdent(curId)}`);
        break;
      }
      let seg = tag;
      const slot = cur.getAttribute?.("data-slot")?.trim();
      if (slot) {
        seg += `[data-slot=${cssQuoteAttr(slot)}]`;
      }
      const parent: DomElementLike | null | undefined = cur.parentElement;
      if (parent?.children) {
        const sameTag: DomElementLike[] = [];
        for (let i = 0; i < parent.children.length; i += 1) {
          const sib = parent.children[i];
          if (sib && (sib.tagName || "").toLowerCase() === tag) {
            sameTag.push(sib);
          }
        }
        if (sameTag.length > 1) {
          const idx = sameTag.indexOf(cur) + 1;
          if (idx > 0) {
            seg += `:nth-of-type(${idx})`;
          }
        }
      }
      segments.unshift(seg);
      cur = parent;
    }
    return segments.length > 0 ? segments.join(" > ") : (el.tagName || "div").toLowerCase();
  }

  /**
   * Spec §3.3 SemanticTargetLocator synthesis ladder (Ranks 1 -> 6).
   */
  function synthesizeSemanticLocator(rawEl: unknown): SemanticTargetLocator {
    if (!isDomElement(rawEl)) {
      return {
        strategy: "css_fallback",
        selector: "body",
        warning_reason: "Nie udało się zidentyfikować elementu DOM.",
      };
    }
    const el = rawEl;

    // Rank 1A: [data-action-id="..."]
    const actionEl = el.closest?.("[data-action-id]") ?? null;
    if (actionEl) {
      const actionId = actionEl.getAttribute?.("data-action-id")?.trim();
      if (actionId) {
        const { scope, scopeRoot } = resolveEnclosingLandmark(actionEl);
        const sel = `[data-action-id=${cssQuoteAttr(actionId)}]`;
        if (queryCount(scopeRoot, sel) <= 1) {
          return {
            strategy: "action_id",
            action_id: actionId,
            ...(scope ? { scope } : {}),
          };
        }
      }
    }

    // Rank 1B: [data-command-id="..."]
    const commandEl = el.closest?.("[data-command-id]") ?? null;
    if (commandEl) {
      const commandId = commandEl.getAttribute?.("data-command-id")?.trim();
      if (commandId) {
        const { scope, scopeRoot } = resolveEnclosingLandmark(commandEl);
        const sel = `[data-command-id=${cssQuoteAttr(commandId)}]`;
        if (queryCount(scopeRoot, sel) <= 1) {
          return {
            strategy: "command_id",
            command_id: commandId,
            ...(scope ? { scope } : {}),
          };
        }
      }
    }

    // Rank 2: [data-node-id="..."] (Explorer / ResultsNavigator scene tree)
    const nodeEl = el.closest?.("[data-node-id]") ?? null;
    if (nodeEl) {
      const nodeId = nodeEl.getAttribute?.("data-node-id")?.trim();
      const label =
        nodeEl.getAttribute?.("aria-label")?.trim() || extractAccessibleElementText(nodeEl) || undefined;
      const explicitKind = nodeEl.getAttribute?.("data-node-kind")?.trim();
      const inferredKind =
        explicitKind ||
        (nodeId && /^model:object:[^:]+$/.test(nodeId) ? "object" : undefined);
      if (nodeId || label) {
        return {
          strategy: "scene_node",
          ...(nodeId ? { node_id: nodeId } : {}),
          ...(label ? { label } : {}),
          ...(inferredKind ? { node_kind: inferredKind } : {}),
        };
      }
    }

    // Rank 3: [data-testid="..."] scoped to enclosing landmark
    const testIdEl = el.closest?.("[data-testid]") ?? null;
    if (testIdEl) {
      const testid = testIdEl.getAttribute?.("data-testid")?.trim();
      if (testid) {
        const { scope, scopeRoot } = resolveEnclosingLandmark(testIdEl);
        const bareSel = `[data-testid=${cssQuoteAttr(testid)}]`;
        const countBare = queryCount(scopeRoot, bareSel);
        if (countBare <= 1) {
          return {
            strategy: "scoped_testid",
            testid,
            ...(scope ? { scope } : {}),
          };
        }
        const slot =
          testIdEl.getAttribute?.("data-slot")?.trim() ||
          testIdEl.closest?.("[data-slot]")?.getAttribute?.("data-slot")?.trim();
        if (slot) {
          const quotedSlot = cssQuoteAttr(slot);
          const slotSel = `[data-slot=${quotedSlot}] ${bareSel}, ${bareSel}[data-slot=${quotedSlot}]`;
          if (queryCount(scopeRoot, slotSel) === 1) {
            return {
              strategy: "scoped_testid",
              testid,
              slot,
              ...(scope ? { scope } : {}),
            };
          }
        }
      }
    }

    // Rank 5 before Rank 4 specifically for labeled form inputs (Ms, Aex, etc. inside Inspector)
    const formControlEl =
      el.closest?.("input, textarea, select") ??
      (inferImplicitAriaRole(el) === "spinbutton" ? el : null);
    if (formControlEl) {
      const { scope, scopeRoot } = resolveEnclosingLandmark(formControlEl);
      const formLabel = findFormControlLabel(formControlEl, scopeRoot);
      if (formLabel) {
        return {
          strategy: "form_label",
          label: formLabel,
          ...(scope ? { scope } : {}),
        };
      }
    }

    // Rank 4: WAI-ARIA role + accessible name
    const interactiveEl =
      el.closest?.(
        'button, a[href], summary, select, input, textarea, [role="button"], [role="menuitem"], [role="tab"], [role="option"], [role="combobox"], [role="switch"], [role="checkbox"], [role="treeitem"], [role="link"]',
      ) ?? el;
    const role = inferImplicitAriaRole(interactiveEl);
    if (role) {
      const { scope, scopeRoot } = resolveEnclosingLandmark(interactiveEl);
      const name = readAccessibleName(interactiveEl, role);
      if (name) {
        // Verify uniqueness among matching role candidates within scopeRoot
        const candidates =
          scopeRoot.querySelectorAll?.(
            `button, a[href], summary, select, input, textarea, [role=${cssQuoteAttr(role)}]`,
          ) ?? [];
        let matchingRoleAndName = 0;
        for (let i = 0; i < candidates.length; i += 1) {
          const cand = candidates[i];
          if (!cand) continue;
          const candRole = inferImplicitAriaRole(cand);
          if (candRole !== role) continue;
          if (readAccessibleName(cand, candRole) === name) {
            matchingRoleAndName += 1;
          }
        }
        if (matchingRoleAndName <= 1) {
          return {
            strategy: "aria_role",
            role,
            name,
            ...(scope ? { scope } : {}),
          };
        }
      }
    }

    // Rank 6: Structural CSS fallback with explicit warning
    const { scope, scopeRoot } = resolveEnclosingLandmark(el);
    return {
      strategy: "css_fallback",
      selector: buildStructuralCssFallback(el, scopeRoot),
      ...(scope ? { scope } : {}),
      warning_reason:
        "Rangi 1–5 nie były unikalne; rozważ dodanie data-testid lub dostępnej roli ARIA.",
    };
  }

  function isInspectorCurrentlyStagedMode(el: DomElementLike): boolean {
    const inspector = el.closest?.("#fm-inspector, .fm-inspector");
    if (!inspector) return false;
    if (inspector.getAttribute?.("data-inspector-dirty") === "true") return true;
    if (inspector.querySelector?.('[data-inspector-dirty="true"]')) return true;
    const bar =
      inspector.querySelector?.(
        '[data-slot="inspector-commit-bar"], .fm-inspector__commit-bar, .fm-inspector__action-bar',
      ) ?? null;
    if (!bar) return false;
    const mode = bar.getAttribute?.("data-mode") || bar.getAttribute?.("data-edit-mode") || "";
    const tone = bar.getAttribute?.("data-tone") || "";
    return mode === "staged" || tone === "draft";
  }

  function isInspectorDirtyNow(): boolean {
    if (!doc) return stagedInspectorDraftBuffer.length > 0;
    const inspector = doc.querySelector?.("#fm-inspector, .fm-inspector");
    if (!inspector) return false;
    if (
      inspector.getAttribute?.("data-inspector-dirty") === "true" ||
      inspector.querySelector?.('[data-inspector-dirty="true"]') ||
      inspector.querySelector?.(".fm-inspector__commit-status--dirty")
    ) {
      return true;
    }
    const bar =
      inspector.querySelector?.(
        '[data-slot="inspector-commit-bar"], .fm-inspector__commit-bar, .fm-inspector__action-bar',
      ) ?? null;
    if (bar && bar.getAttribute?.("data-tone") === "draft") {
      return true;
    }
    return false;
  }

  function isNumericDraftElement(el: DomElementLike): boolean {
    const tag = (el.tagName || "").toLowerCase();
    if (tag !== "input") return false;
    const inputMode = (el.getAttribute?.("inputmode") || el.inputMode || "").toLowerCase();
    const type = (el.getAttribute?.("type") || el.type || "text").toLowerCase();
    return (
      inputMode === "decimal" ||
      inputMode === "numeric" ||
      type === "number" ||
      Boolean(el.hasAttribute?.("data-numeric-draft"))
    );
  }

  function isInspectorApplyButton(el: DomElementLike): boolean {
    const btn = el.closest?.("button, [role='button']") ?? el;
    const inspector = btn.closest?.("#fm-inspector, .fm-inspector");
    if (!inspector) return false;
    const testid = btn.getAttribute?.("data-testid") || "";
    if (/^(?:inspector-)?apply(?:-btn|-button)?$/i.test(testid)) {
      return true;
    }
    const cls = typeof btn.className === "string" ? btn.className : "";
    if (cls.includes("fm-inspector__action-btn--apply")) {
      return true;
    }
    const inCommitBar = Boolean(
      btn.closest?.(
        '[data-slot="inspector-commit-bar"], .fm-inspector__commit-bar, .fm-inspector__action-bar',
      ),
    );
    if (inCommitBar) {
      const cleanName = extractAccessibleElementText(btn);
      if (/^apply\b/i.test(cleanName)) {
        return true;
      }
    }
    return false;
  }

  function isInspectorRevertButton(el: DomElementLike): boolean {
    const btn = el.closest?.("button, [role='button']") ?? el;
    const inspector = btn.closest?.("#fm-inspector, .fm-inspector");
    if (!inspector) return false;
    const inCommitBar = Boolean(
      btn.closest?.(
        '[data-slot="inspector-commit-bar"], .fm-inspector__commit-bar, .fm-inspector__action-bar',
      ),
    );
    if (!inCommitBar) return false;
    const cleanName = extractAccessibleElementText(btn);
    return /^revert\b|^reset\b/i.test(cleanName);
  }

  function snapshotDirtyInspectorDraftActions(): UiActionSpec[] {
    // Also flush currently focused uncommitted numeric draft input inside staged Inspector if any
    const active = doc?.activeElement;
    if (active && isDomElement(active) && isInspectorCurrentlyStagedMode(active)) {
      if (isNumericDraftElement(active) && typeof active.value === "string" && active.value.trim()) {
        const last = stagedInspectorDraftBuffer[stagedInspectorDraftBuffer.length - 1];
        if (!last || last.kind === "numeric_draft_typing") {
          stagedInspectorDraftBuffer.push({
            kind: "numeric_commit",
            target: synthesizeSemanticLocator(active),
            value: active.value.trim(),
            commit_via: "Enter",
          });
        }
      }
    }
    if (!isInspectorDirtyNow() && stagedInspectorDraftBuffer.length === 0) {
      return [];
    }
    return [...stagedInspectorDraftBuffer];
  }

  function clampNormalized(val: number): number {
    if (!Number.isFinite(val)) return 0.5;
    const clamped = Math.max(0, Math.min(1, val));
    return Math.round(clamped * 1_000_000) / 1_000_000;
  }

  function computeCanvasUv(canvasEl: DomElementLike, clientX: number, clientY: number): [number, number] {
    const rect = canvasEl.getBoundingClientRect?.();
    if (!rect || rect.width <= 0 || rect.height <= 0) {
      return [0.5, 0.5];
    }
    return [
      clampNormalized((clientX - rect.left) / rect.width),
      clampNormalized((clientY - rect.top) / rect.height),
    ];
  }

  function detectSealDetails(
    targetEl: DomElementLike,
    clientX: number,
    clientY: number,
  ): {
    readonly sealActionKindHint: SealActionKindHint;
    readonly viewportPick?: {
      readonly uv: readonly [number, number];
      readonly camera_pose?: Viewport3DCameraSnapshot;
    };
    readonly expectedChecked?: boolean;
  } {
    const viewportRoot = targetEl.closest?.('[data-testid="viewport-3d"]');
    const canvasEl =
      (targetEl.tagName || "").toLowerCase() === "canvas"
        ? targetEl
        : targetEl.closest?.("canvas") ?? null;
    if (viewportRoot && canvasEl) {
      const uv = computeCanvasUv(canvasEl, clientX, clientY);
      const pose = readCameraSnapshot();
      return {
        sealActionKindHint: "viewport3d_pick",
        viewportPick: {
          uv,
          ...(pose ? { camera_pose: pose } : {}),
        },
      };
    }

    if (isInspectorApplyButton(targetEl)) {
      return { sealActionKindHint: "inspector_apply" };
    }

    const switchEl = targetEl.closest?.('[role="switch"], input[type="checkbox"]') ?? null;
    if (switchEl) {
      const ariaChecked = switchEl.getAttribute?.("aria-checked");
      const currentChecked =
        ariaChecked === "true"
          ? true
          : ariaChecked === "false"
            ? false
            : Boolean(switchEl.checked);
      return {
        sealActionKindHint: "toggle_switch",
        expectedChecked: !currentChecked,
      };
    }

    return { sealActionKindHint: "click" };
  }

  function isPrimaryLeftButton(ev: DomEventLike): boolean {
    return ev.button === undefined || ev.button === 0;
  }

  function hasSealModifier(ev: DomEventLike): boolean {
    if (sealModifier === "ctrl") {
      return Boolean(ev.ctrlKey || ev.metaKey) && !ev.altKey;
    }
    return Boolean(ev.altKey) && !ev.ctrlKey && !ev.metaKey;
  }

  function blockEvent(ev: DomEventLike): void {
    ev.preventDefault?.();
    ev.stopPropagation?.();
    ev.stopImmediatePropagation?.();
  }

  function clearPassthroughGestureSoon(): void {
    if (passthroughClearTimer !== null) {
      clearTimeout(passthroughClearTimer);
    }
    // Keep a generous 1000ms safety fallback so real async CDP mousePressed -> mouseReleased
    // across macrotask ticks never prematurely clears passthroughActiveGesture mid-click;
    // normal clicks clear synchronously in onClickCapture / onPointerCancelCapture.
    passthroughClearTimer = setTimeout(() => {
      passthroughActiveGesture = false;
      passthroughClearTimer = null;
    }, 1_000);
    (passthroughClearTimer as unknown as { unref?: () => void })?.unref?.();
  }

  function armSwallowClearFallback(): void {
    if (swallowClearTimer !== null) {
      clearTimeout(swallowClearTimer);
    }
    swallowClearTimer = setTimeout(() => {
      pendingSwallowedPhysicalClicks = 0;
      swallowClearTimer = null;
    }, 800);
    (swallowClearTimer as unknown as { unref?: () => void })?.unref?.();
  }

  const onPointerDownCapture = (ev: DomEventLike): void => {
    // 1. One-shot trusted replay passthrough (Review Focus #1):
    // Keep pendingSwallowedPhysicalClicks intact so the human's delayed physical
    // pointerup/mouseup/click (even if Ctrl was lifted early) is still swallowed!
    if (win.__FMV_PASSTHROUGH_NEXT_TRUSTED_POINTER__ === true) {
      win.__FMV_PASSTHROUGH_NEXT_TRUSTED_POINTER__ = false;
      passthroughActiveGesture = true;
      clearPassthroughGestureSoon();
      return;
    }
    if (passthroughActiveGesture) {
      return;
    }

    const targetEl = isDomElement(ev.target) ? ev.target : null;
    if (!targetEl) return;
    if (targetEl.closest?.("[data-testlab-overlay], [data-fmv-recorder-ignore]")) {
      return;
    }

    // 2. Stage-sealing Ctrl+Click / Cmd+Click (or Alt+Click):
    if (isPrimaryLeftButton(ev) && hasSealModifier(ev)) {
      blockEvent(ev);
      pendingSwallowedPhysicalClicks += 1;
      armSwallowClearFallback();

      const clientX = typeof ev.clientX === "number" ? ev.clientX : 0;
      const clientY = typeof ev.clientY === "number" ? ev.clientY : 0;
      const details = detectSealDetails(targetEl, clientX, clientY);
      const target =
        details.sealActionKindHint === "viewport3d_pick"
          ? ({ strategy: "scoped_testid", testid: "viewport-3d" } as const)
          : synthesizeSemanticLocator(targetEl);
      const dirtyActions = snapshotDirtyInspectorDraftActions();

      if (details.sealActionKindHint === "inspector_apply") {
        stagedInspectorDraftBuffer = [];
      }

      emitWireEvent({
        type: "captured_seal_pointerdown",
        payload: {
          clientX,
          clientY,
          sealModifier,
          inspectorDirtyDraftActions: dirtyActions,
          target,
          sealActionKindHint: details.sealActionKindHint,
          ...(details.viewportPick ? { viewportPick: details.viewportPick } : {}),
          ...(typeof details.expectedChecked === "boolean"
            ? { expectedChecked: details.expectedChecked }
            : {}),
          localStorageSnapshot: readLocalStorageSnapshot(),
          cameraSnapshot: readCameraSnapshot(),
          timestampIso: new Date().toISOString(),
        },
      });
      return;
    }

    // 3. Regular pointerdown (track WebGL canvas drag start or Radix Select combobox trigger)
    pendingSwallowedPhysicalClicks = 0;
    const viewportRoot = targetEl.closest?.('[data-testid="viewport-3d"]');
    const canvasEl =
      (targetEl.tagName || "").toLowerCase() === "canvas"
        ? targetEl
        : targetEl.closest?.("canvas") ?? null;
    if (viewportRoot && canvasEl && isPrimaryLeftButton(ev)) {
      activeCanvasDown = {
        startX: typeof ev.clientX === "number" ? ev.clientX : 0,
        startY: typeof ev.clientY === "number" ? ev.clientY : 0,
        startPose: readCameraSnapshot(),
      };
    } else {
      activeCanvasDown = null;
    }

    const comboboxTrigger = targetEl.closest?.('[role="combobox"]') ?? null;
    if (comboboxTrigger && (comboboxTrigger.tagName || "").toLowerCase() !== "select") {
      lastOpenedSelectTriggerLocator = synthesizeSemanticLocator(comboboxTrigger);
    }
  };

  const onMouseDownCapture = (ev: DomEventLike): void => {
    if (passthroughActiveGesture) return;
    if (pendingSwallowedPhysicalClicks > 0 || (isPrimaryLeftButton(ev) && hasSealModifier(ev))) {
      blockEvent(ev);
    }
  };

  const onPointerUpCapture = (ev: DomEventLike): void => {
    if (passthroughActiveGesture) return;
    if (pendingSwallowedPhysicalClicks > 0 || (isPrimaryLeftButton(ev) && hasSealModifier(ev))) {
      blockEvent(ev);
    }
  };

  const onMouseUpCapture = (ev: DomEventLike): void => {
    if (passthroughActiveGesture) return;
    if (pendingSwallowedPhysicalClicks > 0 || (isPrimaryLeftButton(ev) && hasSealModifier(ev))) {
      blockEvent(ev);
    }
  };

  const onPointerCancelCapture = (_ev: DomEventLike): void => {
    if (passthroughActiveGesture) {
      passthroughActiveGesture = false;
      if (passthroughClearTimer !== null) {
        clearTimeout(passthroughClearTimer);
        passthroughClearTimer = null;
      }
      return;
    }
    if (pendingSwallowedPhysicalClicks > 0) {
      pendingSwallowedPhysicalClicks -= 1;
      if (pendingSwallowedPhysicalClicks === 0 && swallowClearTimer !== null) {
        clearTimeout(swallowClearTimer);
        swallowClearTimer = null;
      }
    }
  };

  const onAuxClickCapture = (ev: DomEventLike): void => {
    if (passthroughActiveGesture) return;
    if (pendingSwallowedPhysicalClicks > 0 || hasSealModifier(ev)) {
      blockEvent(ev);
    }
  };

  const onClickCapture = (ev: DomEventLike): void => {
    if (passthroughActiveGesture) {
      passthroughActiveGesture = false;
      if (passthroughClearTimer !== null) {
        clearTimeout(passthroughClearTimer);
        passthroughClearTimer = null;
      }
      return;
    }

    if (pendingSwallowedPhysicalClicks > 0 || (isPrimaryLeftButton(ev) && hasSealModifier(ev))) {
      if (pendingSwallowedPhysicalClicks > 0) {
        pendingSwallowedPhysicalClicks -= 1;
      }
      if (pendingSwallowedPhysicalClicks === 0 && swallowClearTimer !== null) {
        clearTimeout(swallowClearTimer);
        swallowClearTimer = null;
      }
      blockEvent(ev);
      return;
    }

    const targetEl = isDomElement(ev.target) ? ev.target : null;
    if (!targetEl) return;
    if (targetEl.closest?.("[data-testlab-overlay], [data-fmv-recorder-ignore]")) {
      return;
    }

    if (isInspectorApplyButton(targetEl) || isInspectorRevertButton(targetEl)) {
      stagedInspectorDraftBuffer = [];
    }

    // Radix Select option selection
    const optionEl = targetEl.closest?.('[role="option"]') ?? null;
    if (optionEl && lastOpenedSelectTriggerLocator) {
      const optionLabel = extractAccessibleElementText(optionEl);
      const optionValue = optionEl.getAttribute?.("data-value") ?? undefined;
      const triggerLocator = lastOpenedSelectTriggerLocator;
      lastOpenedSelectTriggerLocator = null;
      if (backgroundTracking === "track" && (optionLabel || optionValue)) {
        emitWireEvent({
          type: "background_setup_action",
          action: {
            kind: "select_option",
            target: triggerLocator,
            ...(optionLabel ? { option_label: optionLabel } : {}),
            ...(optionValue !== undefined ? { option_value: optionValue } : {}),
          },
        });
      }
      return;
    }

    // Radix combobox trigger opening (wait for [role="option"] selection instead of emitting raw click)
    const comboboxEl = targetEl.closest?.('[role="combobox"]') ?? null;
    if (comboboxEl && (comboboxEl.tagName || "").toLowerCase() !== "select") {
      lastOpenedSelectTriggerLocator = synthesizeSemanticLocator(comboboxEl);
      return;
    }

    // 3D WebGL canvas orbit vs pick
    const viewportRoot = targetEl.closest?.('[data-testid="viewport-3d"]');
    const canvasEl =
      (targetEl.tagName || "").toLowerCase() === "canvas"
        ? targetEl
        : targetEl.closest?.("canvas") ?? null;
    if (viewportRoot && canvasEl) {
      const endX = typeof ev.clientX === "number" ? ev.clientX : 0;
      const endY = typeof ev.clientY === "number" ? ev.clientY : 0;
      const dx = activeCanvasDown ? endX - activeCanvasDown.startX : 0;
      const dy = activeCanvasDown ? endY - activeCanvasDown.startY : 0;
      const dist = Math.hypot(dx, dy);
      activeCanvasDown = null;
      const pose = readCameraSnapshot();

      if (backgroundTracking === "track") {
        if (dist >= 5 && pose) {
          emitWireEvent({
            type: "background_setup_action",
            action: {
              kind: "viewport3d_orbit",
              camera_pose: pose,
              delta_px: [Math.round(dx), Math.round(dy)],
            },
          });
        } else {
          const uv = computeCanvasUv(canvasEl, endX, endY);
          emitWireEvent({
            type: "background_setup_action",
            action: {
              kind: "viewport3d_pick",
              target: { strategy: "scoped_testid", testid: "viewport-3d" },
              uv,
              ...(pose ? { camera_pose: pose } : {}),
            },
          });
        }
      }
      return;
    }

    // Skip plain focus clicks on text-entry controls (handled via input/change/keydown)
    const textControl = targetEl.closest?.("input, textarea, select, .cm-editor, .cm-content");
    if (textControl) {
      const tag = (textControl.tagName || "").toLowerCase();
      const inputType = (textControl.getAttribute?.("type") || textControl.type || "text").toLowerCase();
      const isToggleInput = tag === "input" && (inputType === "checkbox" || inputType === "radio");
      const isButtonInput =
        tag === "input" &&
        (inputType === "button" || inputType === "submit" || inputType === "reset");
      if (!isToggleInput && !isButtonInput) {
        return;
      }
    }

    if (backgroundTracking !== "track") {
      return;
    }

    const modifiers: Array<"Alt" | "ControlOrMeta" | "Shift"> = [];
    if (ev.ctrlKey || ev.metaKey) modifiers.push("ControlOrMeta");
    if (ev.altKey) modifiers.push("Alt");
    if (ev.shiftKey) modifiers.push("Shift");

    const target = synthesizeSemanticLocator(targetEl);
    emitWireEvent({
      type: "background_setup_action",
      action: {
        kind: "click",
        target,
        ...(modifiers.length > 0 ? { modifiers } : {}),
      },
    });
  };

  const onInputCapture = (ev: DomEventLike): void => {
    if (passthroughActiveGesture) return;
    const targetEl = isDomElement(ev.target) ? ev.target : null;
    if (!targetEl) return;

    // CodeMirror 6 document edit
    const cmRoot = targetEl.closest?.(".cm-editor, .cm-content") ?? null;
    if (cmRoot) {
      const slotHost = cmRoot.closest?.("[data-slot]") ?? null;
      const slotId = slotHost?.getAttribute?.("data-slot")?.trim() || "script-editor";
      const hookText =
        win.__FULLMAG_TEST_HOOKS__?.getCodeMirrorView?.(slotId)?.state?.doc?.toString?.();
      const domText =
        (cmRoot.matches?.(".cm-content") ? cmRoot.textContent : cmRoot.querySelector?.(".cm-content")?.textContent) ??
        "";
      const text = typeof hookText === "string" ? hookText : String(domText);
      if (backgroundTracking === "track") {
        emitWireEvent({
          type: "background_setup_action",
          action: {
            kind: "codemirror_set",
            slot: slotId,
            text,
          },
        });
      }
      return;
    }

    const tag = (targetEl.tagName || "").toLowerCase();
    if (tag !== "input" && tag !== "textarea") return;
    const inputType = (targetEl.getAttribute?.("type") || targetEl.type || "text").toLowerCase();
    if (inputType === "checkbox" || inputType === "radio" || inputType === "file") return;

    const locator = synthesizeSemanticLocator(targetEl);
    const currentValue = String(targetEl.value ?? "");

    if (isNumericDraftElement(targetEl)) {
      const action: UiActionSpec = {
        kind: "numeric_draft_typing",
        target: locator,
        partial: currentValue,
      };
      if (isInspectorCurrentlyStagedMode(targetEl)) {
        stagedInspectorDraftBuffer.push(action);
      }
      if (backgroundTracking === "track") {
        emitWireEvent({ type: "background_setup_action", action });
      }
      return;
    }

    const fillAction: UiActionSpec = {
      kind: "fill_text",
      target: locator,
      value: currentValue,
    };
    if (isInspectorCurrentlyStagedMode(targetEl)) {
      stagedInspectorDraftBuffer.push(fillAction);
    }
    if (backgroundTracking === "track") {
      emitWireEvent({ type: "background_setup_action", action: fillAction });
    }
  };

  const onChangeCapture = (ev: DomEventLike): void => {
    if (passthroughActiveGesture) return;
    const targetEl = isDomElement(ev.target) ? ev.target : null;
    if (!targetEl) return;
    const tag = (targetEl.tagName || "").toLowerCase();

    if (tag === "select") {
      const locator = synthesizeSemanticLocator(targetEl);
      const optionValue = String(targetEl.value ?? "");
      let optionLabel: string | undefined;
      if (targetEl.options && typeof targetEl.selectedIndex === "number" && targetEl.selectedIndex >= 0) {
        const opt = targetEl.options[targetEl.selectedIndex];
        const rawText = opt?.text ?? opt?.textContent ?? "";
        if (rawText.trim()) optionLabel = rawText.trim();
      }
      const selectAction: UiActionSpec = {
        kind: "select_option",
        target: locator,
        ...(optionLabel ? { option_label: optionLabel } : {}),
        option_value: optionValue,
      };
      if (isInspectorCurrentlyStagedMode(targetEl)) {
        stagedInspectorDraftBuffer.push(selectAction);
      }
      if (backgroundTracking === "track") {
        emitWireEvent({ type: "background_setup_action", action: selectAction });
      }
      return;
    }

    if (isNumericDraftElement(targetEl)) {
      const currentValue = String(targetEl.value ?? "");
      if (lastEnterCommittedEl === targetEl && lastEnterCommittedValue === currentValue) {
        lastEnterCommittedEl = null;
        lastEnterCommittedValue = null;
        return;
      }
      const commitAction: UiActionSpec = {
        kind: "numeric_commit",
        target: synthesizeSemanticLocator(targetEl),
        value: currentValue,
        commit_via: "blur",
      };
      if (isInspectorCurrentlyStagedMode(targetEl)) {
        stagedInspectorDraftBuffer.push(commitAction);
      }
      if (backgroundTracking === "track") {
        emitWireEvent({ type: "background_setup_action", action: commitAction });
      }
    }
  };

  const onKeyDownCapture = (ev: DomEventLike): void => {
    const key = String(ev.key || "");

    // Spec §3.2.C: Ctrl+Shift+M toggles seal modifier between Ctrl/Cmd+Click and Alt+Click
    if ((ev.ctrlKey || ev.metaKey) && ev.shiftKey && !ev.altKey && key.toLowerCase() === "m") {
      blockEvent(ev);
      sealModifier = sealModifier === "ctrl" ? "alt" : "ctrl";
      emitWireEvent({
        type: "toggle_seal_modifier_shortcut",
        nextSealModifier: sealModifier,
      });
      return;
    }

    const targetEl = isDomElement(ev.target) ? ev.target : null;
    if (!targetEl) return;

    if (key === "Enter" && !ev.ctrlKey && !ev.metaKey && isNumericDraftElement(targetEl)) {
      const currentValue = String(targetEl.value ?? "");
      lastEnterCommittedEl = targetEl;
      lastEnterCommittedValue = currentValue;
      const commitAction: UiActionSpec = {
        kind: "numeric_commit",
        target: synthesizeSemanticLocator(targetEl),
        value: currentValue,
        commit_via: "Enter",
      };
      if (isInspectorCurrentlyStagedMode(targetEl)) {
        stagedInspectorDraftBuffer.push(commitAction);
      }
      if (backgroundTracking === "track") {
        emitWireEvent({ type: "background_setup_action", action: commitAction });
      }
    }
  };

  const eventTarget = doc?.addEventListener ? doc : win;
  eventTarget.addEventListener?.("pointerdown", onPointerDownCapture, true);
  eventTarget.addEventListener?.("mousedown", onMouseDownCapture, true);
  eventTarget.addEventListener?.("pointerup", onPointerUpCapture, true);
  eventTarget.addEventListener?.("mouseup", onMouseUpCapture, true);
  eventTarget.addEventListener?.("pointercancel", onPointerCancelCapture, true);
  eventTarget.addEventListener?.("click", onClickCapture, true);
  eventTarget.addEventListener?.("auxclick", onAuxClickCapture, true);
  eventTarget.addEventListener?.("input", onInputCapture, true);
  eventTarget.addEventListener?.("change", onChangeCapture, true);
  eventTarget.addEventListener?.("keydown", onKeyDownCapture, true);

  const handle: InstalledRecorderAgentHandle = {
    getConfig: () => ({ sealModifier, backgroundTracking }),
    setSealModifier: (next: SealModifier) => {
      sealModifier = next === "alt" ? "alt" : "ctrl";
    },
    setBackgroundTracking: (next: BackgroundTrackingMode) => {
      backgroundTracking = next === "ignore_explore" ? "ignore_explore" : "track";
    },
    armOneShotTrustedPointerPassthrough: () => {
      win.__FMV_PASSTHROUGH_NEXT_TRUSTED_POINTER__ = true;
    },
    snapshotDirtyInspectorDraftActions,
    synthesizeLocator: (el: unknown) => synthesizeSemanticLocator(el),
    teardown: () => {
      eventTarget.removeEventListener?.("pointerdown", onPointerDownCapture, true);
      eventTarget.removeEventListener?.("mousedown", onMouseDownCapture, true);
      eventTarget.removeEventListener?.("pointerup", onPointerUpCapture, true);
      eventTarget.removeEventListener?.("mouseup", onMouseUpCapture, true);
      eventTarget.removeEventListener?.("pointercancel", onPointerCancelCapture, true);
      eventTarget.removeEventListener?.("click", onClickCapture, true);
      eventTarget.removeEventListener?.("auxclick", onAuxClickCapture, true);
      eventTarget.removeEventListener?.("input", onInputCapture, true);
      eventTarget.removeEventListener?.("change", onChangeCapture, true);
      eventTarget.removeEventListener?.("keydown", onKeyDownCapture, true);
      if (win.__FMV_RECORDER_AGENT__ === handle) {
        delete win.__FMV_RECORDER_AGENT__;
      }
    },
  };

  win.__FMV_RECORDER_AGENT__ = handle;
  return handle;
}

/**
 * Generates a self-contained browser initialization script (`page.addInitScript` / `frame.evaluate`)
 * installing `FullmagRecorderAgent` with document-level `capture`-phase interception.
 */
export function buildInjectedRecorderAgentScript(
  initialConfig: InjectedRecorderAgentConfig,
): string {
  const safeConfig: InjectedRecorderAgentConfig = {
    sealModifier: initialConfig?.sealModifier === "alt" ? "alt" : "ctrl",
    backgroundTracking:
      initialConfig?.backgroundTracking === "ignore_explore" ? "ignore_explore" : "track",
  };
  return `(() => {\n  const install = ${installRecorderAgentOnWindow.toString()};\n  install(typeof window !== "undefined" ? window : globalThis, ${JSON.stringify(safeConfig)});\n})();\n`;
}
