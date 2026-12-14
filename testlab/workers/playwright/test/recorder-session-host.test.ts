import test from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readdirSync, readFileSync } from "node:fs";
import http from "node:http";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { validateUiStagesManifest } from "@testlab/contracts";
import type { RecorderWireEvent } from "../dist/recorder/protocol.js";
import { buildInjectedRecorderAgentScript } from "../dist/recorder/injectedAgent.js";
import {
  coalesceSetupActions,
  createOpenApiV2RecorderClient,
  FullmagRecorderSessionHost,
} from "../dist/recorder/sessionHost.js";

// ---------------------------------------------------------------------------
// Minimal Fake Browser DOM with capture -> target -> bubble event dispatch
// for testing the exact serialized script from `buildInjectedRecorderAgentScript`.
// ---------------------------------------------------------------------------

type FakeChildNode =
  | FakeBrowserElement
  | { readonly nodeType: 3; readonly nodeValue: string; readonly textContent: string };

interface FakeBrowserElement {
  nodeType: 1;
  tagName: string;
  id: string;
  className: string;
  textContent: string;
  value: string;
  checked: boolean;
  type: string;
  parentElement: FakeBrowserElement | null;
  children: FakeBrowserElement[];
  childNodes: FakeChildNode[];
  attributes: Record<string, string>;
  rect: { left: number; top: number; width: number; height: number; right: number; bottom: number };
  listeners: Map<string, Array<{ fn: (ev: any) => void; capture: boolean }>>;
  getAttribute(name: string): string | null;
  hasAttribute(name: string): boolean;
  setAttribute(name: string, val: string): void;
  getBoundingClientRect(): {
    left: number;
    top: number;
    width: number;
    height: number;
    right: number;
    bottom: number;
    x: number;
    y: number;
  };
  matches(selector: string): boolean;
  closest(selector: string): FakeBrowserElement | null;
  querySelector(selector: string): FakeBrowserElement | null;
  querySelectorAll(selector: string): FakeBrowserElement[];
  addEventListener(type: string, fn: (ev: any) => void, opts?: boolean | { capture?: boolean }): void;
}

function splitTopLevelSelectorList(selector: string): string[] {
  const parts: string[] = [];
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
    if (ch === '"' || ch === "'") quote = ch;
    else if (ch === "(" || ch === "[") depth += 1;
    else if (ch === ")" || ch === "]") depth = Math.max(0, depth - 1);
    else if (ch === "," && depth === 0) {
      const s = selector.slice(start, i).trim();
      if (s) parts.push(s);
      start = i + 1;
    }
  }
  const tail = selector.slice(start).trim();
  if (tail) parts.push(tail);
  return parts;
}

function matchSimpleAtomicSelector(el: FakeBrowserElement, rawAtom: string): boolean {
  let atom = rawAtom.trim();
  if (!atom || atom === "*") return Boolean(atom);

  // Strip `:nth-of-type(k)` check if present
  const nthMatch = /:nth-of-type\((\d+)\)$/.exec(atom);
  let requiredNth: number | null = null;
  if (nthMatch) {
    requiredNth = Number(nthMatch[1]);
    atom = atom.slice(0, nthMatch.index).trim();
  }

  // Extract attribute clauses `[attr]` or `[attr="val"]` or `[attr*="val"]`
  const attrClauses: Array<{ name: string; op?: string; val?: string }> = [];
  const stripped = atom.replace(
    /\[([a-zA-Z0-9_:-]+)(?:([*^$]?=)(?:"((?:\\.|[^"\\])*)"|'((?:\\.|[^'\\])*)'))?\]/g,
    (_m, name: string, op?: string, dq?: string, sq?: string) => {
      const rawVal = dq ?? sq;
      attrClauses.push({
        name,
        op,
        val: rawVal !== undefined ? rawVal.replace(/\\(["'\\])/g, "$1") : undefined,
      });
      return "";
    },
  );

  // Remaining tag, #id, .class
  let rest = stripped.trim();
  const idMatch = /#([a-zA-Z0-9_-]+)/.exec(rest);
  if (idMatch) {
    if (el.id !== idMatch[1]) return false;
    rest = rest.replace(idMatch[0], "");
  }
  const classMatches = [...rest.matchAll(/\.([a-zA-Z0-9_-]+)/g)];
  for (const cm of classMatches) {
    const tokens = el.className.split(/\s+/).filter(Boolean);
    if (!tokens.includes(cm[1]!)) return false;
    rest = rest.replace(cm[0], "");
  }
  const tag = rest.trim();
  if (tag && el.tagName.toLowerCase() !== tag.toLowerCase()) {
    return false;
  }

  for (const clause of attrClauses) {
    const actual = el.getAttribute(clause.name);
    if (actual === null) return false;
    if (!clause.op) continue;
    const expected = clause.val ?? "";
    if (clause.op === "=" && actual !== expected) return false;
    if (clause.op === "*=" && !actual.includes(expected)) return false;
    if (clause.op === "^=" && !actual.startsWith(expected)) return false;
    if (clause.op === "$=" && !actual.endsWith(expected)) return false;
  }

  if (requiredNth !== null && el.parentElement) {
    const sameTagSiblings = el.parentElement.children.filter(
      (c) => c.tagName.toLowerCase() === el.tagName.toLowerCase(),
    );
    if (sameTagSiblings.indexOf(el) + 1 !== requiredNth) return false;
  }

  return true;
}

function matchesSelectorOnFakeEl(el: FakeBrowserElement, selectorList: string): boolean {
  for (const single of splitTopLevelSelectorList(selectorList)) {
    // Support descendant (` `) and direct child (`>`) combinators
    const tokens = single
      .replace(/\s*>\s*/g, " > ")
      .trim()
      .split(/\s+/)
      .filter(Boolean);
    if (tokens.length === 0) continue;

    const matchChain = (node: FakeBrowserElement | null, idx: number): boolean => {
      if (!node) return false;
      const tok = tokens[idx]!;
      if (!matchSimpleAtomicSelector(node, tok)) return false;
      if (idx === 0) return true;
      const prev = tokens[idx - 1];
      if (prev === ">") {
        return matchChain(node.parentElement, idx - 2);
      }
      let anc = node.parentElement;
      while (anc) {
        if (matchChain(anc, idx - 1)) return true;
        anc = anc.parentElement;
      }
      return false;
    };

    if (matchChain(el, tokens.length - 1)) {
      return true;
    }
  }
  return false;
}

function createFakeDomEnvironment() {
  function makeEl(
    tagName: string,
    opts?: {
      id?: string;
      className?: string;
      textContent?: string;
      value?: string;
      checked?: boolean;
      type?: string;
      attrs?: Record<string, string>;
      rect?: { left: number; top: number; width: number; height: number };
      children?: FakeBrowserElement[];
      childNodes?: Array<FakeBrowserElement | string>;
    },
  ): FakeBrowserElement {
    const r = opts?.rect ?? { left: 10, top: 10, width: 120, height: 32 };
    const attrs: Record<string, string> = { ...(opts?.attrs ?? {}) };
    if (opts?.id) attrs.id = opts.id;
    if (opts?.className) attrs.class = opts.className;
    if (opts?.type) attrs.type = opts.type;

    const el: FakeBrowserElement = {
      nodeType: 1,
      tagName: tagName.toUpperCase(),
      id: opts?.id ?? "",
      className: opts?.className ?? "",
      textContent: opts?.textContent ?? "",
      value: opts?.value ?? "",
      checked: opts?.checked ?? false,
      type: opts?.type ?? "",
      parentElement: null,
      children: [],
      childNodes: [],
      attributes: attrs,
      rect: {
        ...r,
        right: r.left + r.width,
        bottom: r.top + r.height,
      },
      listeners: new Map(),
      getAttribute(name: string): string | null {
        if (name === "id") return el.id || null;
        if (name === "class") return el.className || null;
        return Object.prototype.hasOwnProperty.call(el.attributes, name)
          ? el.attributes[name]!
          : null;
      },
      hasAttribute(name: string): boolean {
        return el.getAttribute(name) !== null;
      },
      setAttribute(name: string, val: string): void {
        el.attributes[name] = val;
        if (name === "id") el.id = val;
        if (name === "class") el.className = val;
      },
      getBoundingClientRect() {
        return {
          ...el.rect,
          x: el.rect.left,
          y: el.rect.top,
        };
      },
      matches(sel: string): boolean {
        return matchesSelectorOnFakeEl(el, sel);
      },
      closest(sel: string): FakeBrowserElement | null {
        let cur: FakeBrowserElement | null = el;
        while (cur) {
          if (cur.matches(sel)) return cur;
          cur = cur.parentElement;
        }
        return null;
      },
      querySelector(sel: string): FakeBrowserElement | null {
        return el.querySelectorAll(sel)[0] ?? null;
      },
      querySelectorAll(sel: string): FakeBrowserElement[] {
        const out: FakeBrowserElement[] = [];
        const walk = (node: FakeBrowserElement) => {
          for (const child of node.children) {
            if (child.matches(sel)) out.push(child);
            walk(child);
          }
        };
        walk(el);
        return out;
      },
      addEventListener(type, fn, listenerOpts) {
        const capture =
          typeof listenerOpts === "boolean" ? listenerOpts : Boolean(listenerOpts?.capture);
        const list = el.listeners.get(type) ?? [];
        list.push({ fn, capture });
        el.listeners.set(type, list);
      },
    };

    if (opts?.childNodes) {
      for (const node of opts.childNodes) {
        if (typeof node === "string") {
          el.childNodes.push({ nodeType: 3, nodeValue: node, textContent: node });
        } else {
          node.parentElement = el;
          el.children.push(node);
          el.childNodes.push(node);
        }
      }
      if (!opts.textContent) {
        el.textContent = el.childNodes.map((n) => n.textContent).join("");
      }
    } else {
      for (const child of opts?.children ?? []) {
        child.parentElement = el;
        el.children.push(child);
        el.childNodes.push(child);
      }
      if (opts?.textContent && el.childNodes.length === 0) {
        el.childNodes.push({
          nodeType: 3,
          nodeValue: opts.textContent,
          textContent: opts.textContent,
        });
      } else if (!opts?.textContent && el.children.length > 0) {
        el.textContent = el.children.map((c) => c.textContent).join("");
      }
    }
    return el;
  }

  const rootHtml = makeEl("html");
  const body = makeEl("body");
  body.parentElement = rootHtml;
  rootHtml.children.push(body);

  const docListeners = new Map<string, Array<{ fn: (ev: any) => void; capture: boolean }>>();
  const winListeners = new Map<string, Array<{ fn: (ev: any) => void; capture: boolean }>>();
  const emittedEvents: RecorderWireEvent[] = [];

  const fakeDocument: any = {
    documentElement: rootHtml,
    body,
    activeElement: null as FakeBrowserElement | null,
    getElementById(id: string): FakeBrowserElement | null {
      return rootHtml.querySelector(`#${id}`);
    },
    querySelector(sel: string): FakeBrowserElement | null {
      if (rootHtml.matches(sel)) return rootHtml;
      return rootHtml.querySelector(sel);
    },
    querySelectorAll(sel: string): FakeBrowserElement[] {
      const res = rootHtml.querySelectorAll(sel);
      return rootHtml.matches(sel) ? [rootHtml, ...res] : res;
    },
    addEventListener(type: string, fn: (ev: any) => void, opts?: boolean | { capture?: boolean }) {
      const capture = typeof opts === "boolean" ? opts : Boolean(opts?.capture);
      const list = docListeners.get(type) ?? [];
      list.push({ fn, capture });
      docListeners.set(type, list);
    },
    removeEventListener(
      type: string,
      fn: (ev: any) => void,
      opts?: boolean | { capture?: boolean },
    ) {
      const capture = typeof opts === "boolean" ? opts : Boolean(opts?.capture);
      const list = docListeners.get(type) ?? [];
      docListeners.set(
        type,
        list.filter((entry) => !(entry.fn === fn && entry.capture === capture)),
      );
    },
  };

  const storageMap = new Map<string, string>([
    ["fullmag.theme", "dark"],
    ["fullmag.density", "compact"],
  ]);

  const fakeWindow: any = {
    document: fakeDocument,
    localStorage: {
      getItem: (k: string) => storageMap.get(k) ?? null,
      length: storageMap.size,
      key: (idx: number) => [...storageMap.keys()][idx] ?? null,
    },
    CSS: {
      escape: (v: string) => v.replace(/([^a-zA-Z0-9_-])/g, "\\$1"),
    },
    __fmvRecorderEmit: (ev: RecorderWireEvent) => {
      emittedEvents.push(ev);
    },
    addEventListener(type: string, fn: (ev: any) => void, opts?: boolean | { capture?: boolean }) {
      const capture = typeof opts === "boolean" ? opts : Boolean(opts?.capture);
      const list = winListeners.get(type) ?? [];
      list.push({ fn, capture });
      winListeners.set(type, list);
    },
    removeEventListener(
      type: string,
      fn: (ev: any) => void,
      opts?: boolean | { capture?: boolean },
    ) {
      const capture = typeof opts === "boolean" ? opts : Boolean(opts?.capture);
      const list = winListeners.get(type) ?? [];
      winListeners.set(
        type,
        list.filter((entry) => !(entry.fn === fn && entry.capture === capture)),
      );
    },
  };
  fakeWindow.window = fakeWindow;
  fakeWindow.globalThis = fakeWindow;

  function dispatchEventOnElement(
    target: FakeBrowserElement,
    type: string,
    init?: Record<string, unknown>,
  ) {
    let defaultPrevented = false;
    let propagationStopped = false;
    let immediateStopped = false;

    const event: any = {
      type,
      target,
      currentTarget: null,
      bubbles: true,
      cancelable: true,
      button: 0,
      ctrlKey: false,
      metaKey: false,
      altKey: false,
      shiftKey: false,
      clientX: target.rect.left + Math.floor(target.rect.width / 2),
      clientY: target.rect.top + Math.floor(target.rect.height / 2),
      isTrusted: true,
      ...init,
      get defaultPrevented() {
        return defaultPrevented;
      },
      preventDefault() {
        defaultPrevented = true;
      },
      stopPropagation() {
        propagationStopped = true;
      },
      stopImmediatePropagation() {
        propagationStopped = true;
        immediateStopped = true;
      },
    };

    const ancestors: FakeBrowserElement[] = [];
    let cur = target.parentElement;
    while (cur) {
      ancestors.unshift(cur);
      cur = cur.parentElement;
    }

    const runListeners = (
      holder: unknown,
      entries: Array<{ fn: (ev: any) => void; capture: boolean }> | undefined,
      capturePhase: boolean,
    ) => {
      if (!entries || propagationStopped) return;
      event.currentTarget = holder;
      for (const entry of [...entries]) {
        if (entry.capture !== capturePhase) continue;
        entry.fn(event);
        if (immediateStopped) break;
      }
    };

    // Capture phase: window -> document -> ancestors -> target (capture listeners)
    runListeners(fakeWindow, winListeners.get(type), true);
    runListeners(fakeDocument, docListeners.get(type), true);
    for (const anc of ancestors) {
      runListeners(anc, anc.listeners.get(type), true);
    }
    runListeners(target, target.listeners.get(type), true);

    // Target & bubble phase: target (bubble) -> ancestors reversed -> document -> window
    runListeners(target, target.listeners.get(type), false);
    for (let i = ancestors.length - 1; i >= 0; i -= 1) {
      runListeners(ancestors[i], ancestors[i]!.listeners.get(type), false);
    }
    runListeners(fakeDocument, docListeners.get(type), false);
    runListeners(fakeWindow, winListeners.get(type), false);

    return event;
  }

  return {
    fakeWindow,
    fakeDocument,
    body,
    emittedEvents,
    makeEl,
    dispatchEventOnElement,
  };
}

// ---------------------------------------------------------------------------
// 1. Plan Step 1 Core Tests (RF-1, Coalescing, ModelDriftGuard)
// ---------------------------------------------------------------------------

test("first Ctrl+Click on pre-solved session exports auto_seed.fms (resume) and replays one trusted click with modifiers=0 (RF-1)", async () => {
  const trustedClicks: Array<{ x: number; y: number; modifiers: number }> = [];
  let passthroughArmed = false;
  const rawFmsBytes = Buffer.from("PK\x03\x04mock-fms");

  const host = new FullmagRecorderSessionHost({
    apiClient: {
      getCurrentSession: async () => ({ session_id: "s1", current: true }),
      getLatestSuccessfulMeshBuild: async () => ({ build_id: "mesh_7", status: "completed" }),
      getCurrentRun: async () => ({ run_id: "run_3", status: "completed" }),
      exportSessionFmsBase64: async () => rawFmsBytes.toString("base64"),
      getModelScript: async () => "import fullmag as fm\n",
      getWorkspaceBundle: async () => ({
        layout: { preset: "authoring" },
        ribbon: { active_tab: "analyze" },
        selection: { object_ids: ["waveguide-1"] },
        visualization: { quantity: "m" },
      }),
    },
    armOneShotTrustedPointerPassthrough: async () => {
      passthroughArmed = true;
    },
    dispatchTrustedClick: async (x, y, modifiers) => {
      assert.equal(passthroughArmed, true, "Passthrough flag must be armed before trusted click");
      trustedClicks.push({ x, y, modifiers });
      passthroughArmed = false;
    },
  });

  await host.handleCapturedSealPointerDown({
    clientX: 612,
    clientY: 288,
    sealModifier: "ctrl",
    inspectorDirtyDraftActions: [],
    target: { strategy: "scoped_testid", testid: "analysis-slice-select" },
  });

  const autoSeed = host.getAutoSeed();
  assert.equal(autoSeed?.kind, "fms_archive");
  if (autoSeed?.kind === "fms_archive") {
    assert.equal(autoSeed.archive_path, "fixtures/auto_seed.fms");
    assert.equal(autoSeed.restore_mode, "resume");
    assert.equal(autoSeed.workspace_state_path, "fixtures/auto_seed.workspace.json");
  }
  // Ruling P3-R5: generated package fixture uses "base64:" prefix compatible with session-seeder
  const fixtures = host.getGeneratedFixtures();
  assert.equal(fixtures["fixtures/auto_seed.fms"], `base64:${rawFmsBytes.toString("base64")}`);
  assert.ok(fixtures["fixtures/auto_seed.workspace.json"]?.includes('"active_tab": "analyze"'));

  assert.deepEqual(trustedClicks, [{ x: 612, y: 288, modifiers: 0 }]);
  assert.equal(host.getStages().length, 1);
  assert.equal(host.getStages()[0]?.stage_id, "stage_1");
});

test("coalesceSetupActions collapses consecutive NumericDraftInput edits into one numeric_commit and CodeMirror edits into one codemirror_set", () => {
  const target = { strategy: "form_label" as const, scope: "#fm-inspector", label: "Ms" };
  const out = coalesceSetupActions([
    { kind: "numeric_draft_typing", target, partial: "8" },
    { kind: "numeric_draft_typing", target, partial: "860e3" },
    { kind: "numeric_commit", target, value: "860e3", commit_via: "Enter" },
    { kind: "codemirror_set", slot: "script-editor", text: "import fullmag as fm\n" },
    { kind: "codemirror_set_doc", slot: "script-editor", text: "import fullmag as fm\nstudy = fm.study()\n" },
    {
      kind: "viewport3d_orbit",
      camera_pose: { position: [1, 0, 0], target: [0, 0, 0], up: [0, 0, 1], zoom: 1 },
      delta_px: [12, -5],
    },
    {
      kind: "viewport3d_orbit",
      camera_pose: { position: [0, 2, 1], target: [0, 0, 0], up: [0, 0, 1], zoom: 1.2 },
      delta_px: [8, 3],
    },
  ]);

  assert.equal(out.length, 3);
  assert.equal(out[0]?.kind, "numeric_commit");
  assert.equal((out[0] as any).value, "860e3");
  assert.equal(out[1]?.kind, "codemirror_set");
  assert.equal((out[1] as any).text, "import fullmag as fm\nstudy = fm.study()\n");
  assert.equal(out[2]?.kind, "viewport3d_orbit");
  assert.deepEqual((out[2] as any).camera_pose.position, [0, 2, 1]);
  assert.deepEqual((out[2] as any).delta_px, [20, -2]);
});

test("ModelDriftGuard snapshot restores paired scene+script and stops stray run on revert", async () => {
  const calls: string[] = [];
  const host = new FullmagRecorderSessionHost({
    apiClient: {
      getModelScene: async () => ({ revision: 3, objects: [] }),
      getModelScript: async () => "study = fm.study()\n",
      createDriftCheckpoint: async () => "cp-0042",
      stopActiveRunIfAny: async () => {
        calls.push("stop_run");
      },
      restorePairedSceneAndScript: async (scene, script) => {
        calls.push(`restore:${scene.revision}:${script.trim()}`);
      },
      restoreDriftCheckpoint: async (cpId) => {
        calls.push(`restore_cp:${cpId}`);
      },
    } as any,
    armOneShotTrustedPointerPassthrough: async () => {},
    dispatchTrustedClick: async () => {},
  });

  await host.setBackgroundTracking("ignore_explore");
  await host.notifyObservedSceneRevision(4);
  assert.equal(host.hasUnresolvedExplorationDrift(), true);

  // Attempting to seal while unresolved drift is active must fail closed
  await assert.rejects(
    () => host.sealCurrentPendingStageNow("Should block"),
    /UNRESOLVED_EXPLORATION_DRIFT/,
  );

  await host.revertSessionDriftToSnapshot();
  assert.deepEqual(calls, ["stop_run", "restore:3:study = fm.study()", "restore_cp:cp-0042"]);
  assert.equal(host.hasUnresolvedExplorationDrift(), false);
});

test("ModelDriftGuard adoptDriftIntoSetupActions promotes exploration mutations into pendingSetupActions and clears drift", async () => {
  let currentRev = 5;
  let currentScript = "study = fm.study()\n";
  const host = new FullmagRecorderSessionHost({
    apiClient: {
      getModelScene: async () => ({ revision: currentRev, objects: [] }),
      getModelScript: async () => currentScript,
      stopActiveRunIfAny: async () => {},
      restorePairedSceneAndScript: async () => {},
    } as any,
    armOneShotTrustedPointerPassthrough: async () => {},
    dispatchTrustedClick: async () => {},
  });

  await host.setBackgroundTracking("ignore_explore");
  const target = { strategy: "form_label" as const, scope: "#fm-inspector", label: "Aex" };
  host.recordBackgroundSetupAction({
    kind: "numeric_commit",
    target,
    value: "1.3e-11",
    commit_via: "Enter",
  });
  // While in ignore_explore, pendingSetupActions remains untouched
  assert.equal(host.getPendingSetupActions().length, 0);

  currentRev = 6;
  currentScript = "study = fm.study() # Aex=1.3e-11\n";
  await host.notifyObservedSceneRevision(6);
  assert.equal(host.hasUnresolvedExplorationDrift(), true);

  await host.adoptDriftIntoSetupActions();
  assert.equal(host.hasUnresolvedExplorationDrift(), false);
  assert.equal(host.getPendingSetupActions().length, 1);
  assert.equal(host.getPendingSetupActions()[0]?.kind, "numeric_commit");
});

// ---------------------------------------------------------------------------
// 2. Remaining Stage 0 Auto-Seed Cases (1A python_script, 2 empty_workspace,
//    3 dirty staged Inspector draft) + Stage Operations & Barrier Inference
// ---------------------------------------------------------------------------

test("Stage 0 Auto-Seed captures python_script when unmeshed authoring session has revision=0 and folds dirty Inspector draft into Stage 1 setup_actions", async () => {
  let exportCalled = false;
  const host = new FullmagRecorderSessionHost({
    apiClient: {
      getCurrentSession: async () => ({ session_id: "s2", current: true }),
      // Matches real fullmag-api MeshLastSuccessfulBuildResource when no mesh build succeeded yet:
      getLatestSuccessfulMeshBuild: async () => ({ revision: 0, last_success: null }),
      getCurrentRun: async () => null,
      exportSessionFmsBase64: async () => {
        exportCalled = true;
        return "";
      },
      getModelScript: async () => "import fullmag as fm\nstudy = fm.study()\n",
      getWorkspaceBundle: async () => ({
        layout: { inspector_open: true },
        selection: { object_ids: ["obj-1"] },
      }),
    },
    armOneShotTrustedPointerPassthrough: async () => {},
    dispatchTrustedClick: async () => {},
  });

  const msTarget = {
    strategy: "form_label" as const,
    scope: "#fm-inspector",
    label: "Saturation magnetization Ms",
  };
  const applyTarget = {
    strategy: "scoped_testid" as const,
    scope: "#fm-inspector",
    testid: "inspector-apply-button",
  };

  await host.handleCapturedSealPointerDown({
    clientX: 1320,
    clientY: 840,
    sealModifier: "ctrl",
    inspectorDirtyDraftActions: [
      { kind: "numeric_draft_typing", target: msTarget, partial: "860" },
      { kind: "numeric_commit", target: msTarget, value: "860e3", commit_via: "Enter" },
    ],
    target: applyTarget,
  });

  assert.equal(exportCalled, false, "Must not export .fms when no mesh or run exists");
  const seed = host.getAutoSeed();
  assert.deepEqual(seed, {
    kind: "python_script",
    script_path: "fixtures/auto_seed.py",
    workspace_state_path: "fixtures/auto_seed.workspace.json",
  });
  assert.equal(
    host.getGeneratedFixtures()["fixtures/auto_seed.py"],
    "import fullmag as fm\nstudy = fm.study()\n",
  );

  const stage1 = host.getStages()[0]!;
  assert.equal(stage1.stage_id, "stage_1");
  assert.equal(stage1.setup_actions.length, 1);
  assert.equal(stage1.setup_actions[0]?.kind, "numeric_commit");
  assert.deepEqual(stage1.seal_action, {
    kind: "inspector_apply",
    target: applyTarget,
    assert_dom_root_preserved: true,
  });
  assert.ok(
    stage1.barriers.some((b) => b.kind === "scene_revision_advance"),
    "Inspector apply seal must infer scene_revision_advance barrier",
  );
});

test("Stage 0 Auto-Seed captures empty_workspace when getCurrentSession returns null and supports noop_seal, rename, reorder, and stable-ID delete", async () => {
  const host = new FullmagRecorderSessionHost({
    apiClient: {
      getCurrentSession: async () => null,
      getLatestSuccessfulMeshBuild: async () => null,
      getCurrentRun: async () => null,
      exportSessionFmsBase64: async () => "",
      getModelScript: async () => "",
      getWorkspaceBundle: async () => ({ localStorage: { "fullmag.theme": "dark" } }),
    },
    armOneShotTrustedPointerPassthrough: async () => {},
    dispatchTrustedClick: async () => {
      host.recordObservedHttpActivity({
        method: "POST",
        url: "/v2/sessions",
        status: 201,
        responseBody: { session_id: "s-new" },
      });
    },
  });

  await host.handleCapturedSealPointerDown({
    clientX: 400,
    clientY: 320,
    sealModifier: "ctrl",
    inspectorDirtyDraftActions: [],
    target: { strategy: "command_id", command_id: "start.new-fem" },
  });

  assert.equal(host.getAutoSeed()?.kind, "empty_workspace");
  assert.equal(host.getStages().length, 1);
  assert.ok(host.getStages()[0]?.barriers.some((b) => b.kind === "project_lifecycle_state"));

  // Record background camera orbit and seal manually via [+ Zamknij etap teraz]
  host.recordBackgroundSetupAction({
    kind: "viewport3d_orbit",
    camera_pose: { position: [2, 2, 2], target: [0, 0, 0], up: [0, 0, 1], zoom: 1 },
  });
  const stage2 = await host.sealCurrentPendingStageNow("Obrót kamery 3D");
  assert.equal(stage2.stage_id, "stage_2");
  assert.equal(stage2.title, "Obrót kamery 3D");
  assert.equal(stage2.seal_action.kind, "noop_seal");
  assert.equal(stage2.setup_actions.length, 1);

  // Rename, reorder, and delete preserve stage_id stability (protecting @testlab-custom-start:<stage_id>)
  host.renameStage("stage_1", "Utworzenie projektu FEM");
  assert.equal(host.getStages()[0]?.title, "Utworzenie projektu FEM");

  host.reorderStages(["stage_2", "stage_1"]);
  assert.deepEqual(
    host.getStages().map((s) => s.stage_id),
    ["stage_2", "stage_1"],
  );

  host.deleteStage("stage_1");
  assert.deepEqual(
    host.getStages().map((s) => s.stage_id),
    ["stage_2"],
  );

  const stage3 = await host.sealCurrentPendingStageNow("Etap trzeci");
  assert.equal(stage3.stage_id, "stage_3");
});

// ---------------------------------------------------------------------------
// 3. Injected Browser Agent Tests (Capture Interception, Passthrough Flag,
//    Alt+Click Multi-Select Release, and Ranks 1-6 Semantic Locator Ladder)
// ---------------------------------------------------------------------------

test("injectedAgent intercepts Ctrl+Click on <a href> without new-tab navigation and lets __FMV_PASSTHROUGH_NEXT_TRUSTED_POINTER__ click pass without Stage 2 recursion", async () => {
  const env = createFakeDomEnvironment();

  const inspector = env.makeEl("section", {
    id: "fm-inspector",
    className: "fm-inspector",
    children: [
      env.makeEl("label", {
        attrs: { for: "ms-input" },
        textContent: "Saturation magnetization Ms",
      }),
      env.makeEl("input", {
        id: "ms-input",
        attrs: { inputmode: "decimal" },
        value: "800e3",
      }),
      env.makeEl("footer", {
        className: "fm-inspector__commit-bar",
        attrs: { "data-slot": "inspector-commit-bar", "data-mode": "staged", "data-tone": "draft" },
        children: [
          env.makeEl("button", {
            className: "fm-inspector__commit-btn",
            children: [
              env.makeEl("span", { textContent: "Apply" }),
              env.makeEl("kbd", { className: "fm-inspector__commit-kbd", textContent: "Ctrl ↵" }),
            ],
          }),
        ],
      }),
    ],
  });

  const linkEl = env.makeEl("a", {
    attrs: { href: "https://example.com/docs", "data-testid": "help-docs-link" },
    textContent: "Docs",
    rect: { left: 200, top: 40, width: 80, height: 28 },
  });
  inspector.parentElement = env.body;
  linkEl.parentElement = env.body;
  env.body.children.push(inspector, linkEl);

  let targetSawPointerDown = 0;
  let targetSawClick = 0;
  let lastTargetPointerCtrlKey: boolean | null = null;
  linkEl.addEventListener("pointerdown", (ev) => {
    targetSawPointerDown += 1;
    lastTargetPointerCtrlKey = ev.ctrlKey;
  });
  linkEl.addEventListener("click", () => {
    targetSawClick += 1;
  });

  // Execute actual serialized script from buildInjectedRecorderAgentScript
  const script = buildInjectedRecorderAgentScript({
    sealModifier: "ctrl",
    backgroundTracking: "track",
  });
  new Function("window", "document", "globalThis", script)(
    env.fakeWindow,
    env.fakeDocument,
    env.fakeWindow,
  );

  // Edit NumericDraftInput inside staged dirty Inspector during Phase 0
  const msInput = env.fakeDocument.getElementById("ms-input")!;
  msInput.value = "860e3";
  env.fakeDocument.activeElement = msInput;
  env.dispatchEventOnElement(msInput, "input");
  env.dispatchEventOnElement(msInput, "keydown", { key: "Enter" });

  // Wire SessionHost to the fake browser window
  const host = new FullmagRecorderSessionHost({
    apiClient: {
      getCurrentSession: async () => ({ session_id: "s1", current: true }),
      getLatestSuccessfulMeshBuild: async () => null,
      getCurrentRun: async () => null,
      exportSessionFmsBase64: async () => "",
      getModelScript: async () => "study = fm.study()\n",
      getWorkspaceBundle: async () => ({}),
    },
    armOneShotTrustedPointerPassthrough: async () => {
      env.fakeWindow.__FMV_PASSTHROUGH_NEXT_TRUSTED_POINTER__ = true;
    },
    dispatchTrustedClick: async (x, y, modifiers) => {
      assert.equal(modifiers, 0);
      env.dispatchEventOnElement(linkEl, "pointerdown", {
        clientX: x,
        clientY: y,
        ctrlKey: false,
        metaKey: false,
        altKey: false,
      });
      env.dispatchEventOnElement(linkEl, "mousedown", {
        clientX: x,
        clientY: y,
        ctrlKey: false,
      });
      env.dispatchEventOnElement(linkEl, "click", {
        clientX: x,
        clientY: y,
        ctrlKey: false,
      });
    },
  });

  // User performs physical Ctrl+Click on <a href="...">
  const physicalDown = env.dispatchEventOnElement(linkEl, "pointerdown", {
    clientX: 224,
    clientY: 52,
    ctrlKey: true,
  });
  const physicalClick = env.dispatchEventOnElement(linkEl, "click", {
    clientX: 224,
    clientY: 52,
    ctrlKey: true,
  });

  assert.equal(physicalDown.defaultPrevented, true, "Physical Ctrl+pointerdown must be prevented");
  assert.equal(physicalClick.defaultPrevented, true, "Physical Ctrl+click on <a> must be prevented");
  assert.equal(targetSawPointerDown, 0, "Target must not receive raw ctrlKey:true pointerdown");
  assert.equal(targetSawClick, 0, "Target must not receive raw ctrlKey:true click");

  const capturedEvents = env.emittedEvents.filter((e) => e.type === "captured_seal_pointerdown");
  assert.equal(capturedEvents.length, 1);

  await host.handleCapturedSealPointerDown(capturedEvents[0]!.payload);

  // Passthrough flag was consumed immediately and trusted click reached target once with ctrlKey=false
  assert.equal(env.fakeWindow.__FMV_PASSTHROUGH_NEXT_TRUSTED_POINTER__, false);
  assert.equal(targetSawPointerDown, 1);
  assert.equal(targetSawClick, 1);
  assert.equal(lastTargetPointerCtrlKey, false);

  // Exactly 1 stage recorded (no Stage 2 recursion) and no spurious pendingSetupActions polluted Stage 2!
  assert.equal(host.getStages().length, 1);
  assert.equal(host.getPendingSetupActions().length, 0);
  assert.equal(host.getStages()[0]?.setup_actions.length, 1);
  assert.equal(host.getStages()[0]?.setup_actions[0]?.kind, "numeric_commit");
});

test("injectedAgent synthesizes Ranks 1-6 SemanticTargetLocators, strips Radix menuitem shortcuts, extracts WebGL uv+camera, and supports Alt+Click seal mode", () => {
  const env = createFakeDomEnvironment();
  env.fakeWindow.__FULLMAG_TEST_HOOKS__ = {
    version: "1.0.0",
    getViewport3DCamera: () => ({
      position: [0, -4, 2],
      target: [0, 0, 0],
      up: [0, 0, 1],
      zoom: 1.5,
      projection: "perspective",
    }),
  };

  const ribbonBtn = env.makeEl("button", {
    attrs: { "data-action-id": "simulation.run" },
    children: [env.makeEl("svg", { children: [env.makeEl("path")] })],
  });
  const treeNode = env.makeEl("div", {
    attrs: {
      "data-node-id": "model:object:waveguide-1",
      role: "treeitem",
      "aria-label": "Waveguide",
    },
    textContent: "Waveguide",
  });
  const menuItem = env.makeEl("div", {
    attrs: { role: "menuitem" },
    textContent: "New ProjectCtrl+Shift+N",
  });
  const viewportCanvas = env.makeEl("canvas", {
    rect: { left: 100, top: 50, width: 400, height: 200 },
  });
  const viewportWrap = env.makeEl("div", {
    attrs: { "data-testid": "viewport-3d" },
    rect: { left: 100, top: 50, width: 400, height: 200 },
    children: [viewportCanvas],
  });

  for (const child of [ribbonBtn, treeNode, menuItem, viewportWrap]) {
    child.parentElement = env.body;
    env.body.children.push(child);
  }

  const script = buildInjectedRecorderAgentScript({
    sealModifier: "alt",
    backgroundTracking: "track",
  });
  new Function("window", "document", "globalThis", script)(
    env.fakeWindow,
    env.fakeDocument,
    env.fakeWindow,
  );

  // In "alt" seal mode, Ctrl+Click passes through to multi-select and records setup_action with ControlOrMeta
  let treeNodeSawCtrlClick = false;
  treeNode.addEventListener("click", (ev) => {
    treeNodeSawCtrlClick = ev.ctrlKey === true;
  });
  env.dispatchEventOnElement(treeNode, "pointerdown", { ctrlKey: true });
  env.dispatchEventOnElement(treeNode, "click", { ctrlKey: true });
  assert.equal(treeNodeSawCtrlClick, true);

  const bgClick = env.emittedEvents.find((e) => e.type === "background_setup_action");
  assert.ok(bgClick && bgClick.type === "background_setup_action");
  assert.equal(bgClick.action.kind, "click");
  if (bgClick.action.kind === "click") {
    assert.deepEqual(bgClick.action.modifiers, ["ControlOrMeta"]);
    assert.deepEqual(bgClick.action.target, {
      strategy: "scene_node",
      node_id: "model:object:waveguide-1",
      label: "Waveguide",
      node_kind: "object",
    });
  }

  // Alt+Click on SVG <path> inside [data-action-id="simulation.run"] resolves Rank 1 action_id
  const svgPath = ribbonBtn.children[0]!.children[0]!;
  env.dispatchEventOnElement(svgPath, "pointerdown", { altKey: true });
  const seal1 = env.emittedEvents.filter((e) => e.type === "captured_seal_pointerdown")[0]!;
  assert.deepEqual(seal1.payload.target, {
    strategy: "action_id",
    action_id: "simulation.run",
  });

  // Alt+Click on Radix menuitem strips trailing "Ctrl+Shift+N" shortcut
  env.dispatchEventOnElement(menuItem, "pointerdown", { altKey: true });
  const seal2 = env.emittedEvents.filter((e) => e.type === "captured_seal_pointerdown")[1]!;
  assert.deepEqual(seal2.payload.target, {
    strategy: "aria_role",
    role: "menuitem",
    name: "New Project",
  });

  // Alt+Click on WebGL <canvas> captures normalized uv and camera_pose from __FULLMAG_TEST_HOOKS__
  env.dispatchEventOnElement(viewportCanvas, "pointerdown", {
    altKey: true,
    clientX: 100 + 100, // u = 0.25
    clientY: 50 + 150, // v = 0.75
  });
  const seal3 = env.emittedEvents.filter((e) => e.type === "captured_seal_pointerdown")[2]!;
  assert.equal(seal3.payload.sealActionKindHint, "viewport3d_pick");
  assert.deepEqual(seal3.payload.viewportPick?.uv, [0.25, 0.75]);
  assert.deepEqual(seal3.payload.viewportPick?.camera_pose?.position, [0, -4, 2]);
});

// ---------------------------------------------------------------------------
// 4. Default OpenAPI v2 HTTP Client Adapter (`createOpenApiV2RecorderClient`)
//    verifying real `fullmag-api` payloads & 3-part `x-fullmag-session-scope`
// ---------------------------------------------------------------------------

test("createOpenApiV2RecorderClient sends 3-part x-fullmag-session-scope, refreshes on 409, exports profile=resume, and sends SHA-256 verified /model/script/restore", async () => {
  let epoch = "1";
  let mockRunStatus = "running";
  const seenRequests: Array<{
    method: string;
    url: string;
    scope: string;
    body: any;
  }> = [];

  const savedScript = "import fullmag as fm\nstudy = fm.study()\n";
  const savedScriptSha = createHash("sha256").update(savedScript, "utf8").digest("hex");

  const srv = http.createServer(async (req, res) => {
    const chunks: Buffer[] = [];
    for await (const ch of req) chunks.push(ch as Buffer);
    const rawBody = Buffer.concat(chunks).toString("utf8");
    const parsedBody = rawBody.trim() ? JSON.parse(rawBody) : null;
    const scope = String(req.headers["x-fullmag-session-scope"] ?? "");
    const expectedScope = `session=sess_1&epoch=${epoch}&request_scope_epoch=local%3A${epoch}`;

    seenRequests.push({
      method: req.method ?? "GET",
      url: req.url ?? "",
      scope,
      body: parsedBody,
    });

    if (req.url === "/v2/sessions/current/status") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          session: {
            session_id: "sess_1",
            session_epoch: Number(epoch),
            request_scope_epoch: `local:${epoch}`,
          },
          resources: { scene_revision: 4 },
        }),
      );
      return;
    }

    if (req.url === "/v2/sessions/current") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ session_id: "sess_1", name: "fmv-rec" }));
      return;
    }

    if (scope !== expectedScope) {
      res.writeHead(409, { "content-type": "application/json" });
      res.end(JSON.stringify({ code: "request_scope_changed" }));
      return;
    }

    if (req.url === "/v2/sessions/current/persistence/exports" && req.method === "POST") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          session_id: "sess_1",
          profile: parsedBody?.profile,
          fms_base64: Buffer.from("fms-binary-bytes").toString("base64"),
          size_bytes: 16,
        }),
      );
      return;
    }

    if (req.url === "/v2/sessions/current/model/script" && req.method === "GET") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          script_path: "/tmp/study.py",
          source: savedScript,
          bytes: savedScript.length,
          script_revision: 7,
          scene_revision: 4,
          source_sha256: savedScriptSha,
        }),
      );
      return;
    }

    if (req.url === "/v2/sessions/current/model/scene" && req.method === "GET") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ revision: 4, objects: [] }));
      return;
    }

    if (req.url === "/v2/sessions/current/simulation/runs/current" && req.method === "GET") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ run_id: "run_9", status: mockRunStatus, revision: 2 }));
      return;
    }

    if (req.url === "/v2/sessions/current/simulation/commands" && req.method === "POST") {
      if (parsedBody?.kind === "stop") {
        mockRunStatus = "cancelled";
      }
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ accepted: true, command_id: "cmd_stop_1" }));
      return;
    }

    if (req.url === "/v2/sessions/current/model/script/restore" && req.method === "POST") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          scene_revision: 5,
          script_revision: 8,
          source_sha256: parsedBody.applied_source_sha256,
        }),
      );
      return;
    }

    res.writeHead(404).end();
  });

  await new Promise<void>((r) => srv.listen(0, "127.0.0.1", r));
  const port = (srv.address() as { port: number }).port;
  const apiBaseUrl = `http://127.0.0.1:${port}`;

  try {
    const client = createOpenApiV2RecorderClient({ apiBaseUrl });
    const fmsB64 = await client.exportSessionFmsBase64();
    assert.equal(Buffer.from(fmsB64, "base64").toString("utf8"), "fms-binary-bytes");

    const exportReq = seenRequests.find(
      (r) => r.url === "/v2/sessions/current/persistence/exports",
    );
    assert.deepEqual(exportReq?.body, { profile: "resume" });
    assert.equal(
      exportReq?.scope,
      "session=sess_1&epoch=1&request_scope_epoch=local%3A1",
    );

    // Rotate epoch on server to verify automatic 409 scope refresh + retry
    epoch = "2";
    const scriptText = await client.getModelScript();
    assert.equal(scriptText, savedScript);

    await client.stopActiveRunIfAny!();
    const stopReq = seenRequests.find(
      (r) => r.url === "/v2/sessions/current/simulation/commands" && r.method === "POST",
    );
    assert.equal(stopReq?.body?.kind, "stop");

    await client.restorePairedSceneAndScript!({ revision: 3, objects: [] }, savedScript);
    const restoreReq = seenRequests.find(
      (r) => r.url === "/v2/sessions/current/model/script/restore" && r.method === "POST",
    );
    assert.equal(restoreReq?.body?.expected_scene_revision, 4);
    assert.equal(restoreReq?.body?.expected_script_revision, 7);
    assert.equal(restoreReq?.body?.target_scene_revision, 3);
    assert.equal(restoreReq?.body?.applied_source, savedScript);
    assert.equal(restoreReq?.body?.applied_source_sha256, savedScriptSha);
  } finally {
    srv.close();
  }
});

test("viewport3d_pick seal resolves expected_selected_names from API v2 selection+scene, ModelDriftGuard flags stray solver commands, and output passes validateUiStagesManifest", async () => {
  let selectedObjectId: string | null = null;
  const host = new FullmagRecorderSessionHost({
    apiClient: {
      getCurrentSession: async () => ({ session_id: "s1", current: true }),
      getLatestSuccessfulMeshBuild: async () => null,
      getCurrentRun: async () => null,
      getModelScript: async () => "import fullmag as fm\nstudy = fm.study()\n",
      getModelScene: async () => ({
        revision: 2,
        objects: [{ object_id: "obj_wg_1", name: "Waveguide" }],
      }),
      getWorkspaceBundle: async () => ({
        selection: selectedObjectId ? { selected_object_id: selectedObjectId } : {},
      }),
    },
    armOneShotTrustedPointerPassthrough: async () => {},
    dispatchTrustedClick: async () => {
      // Simulated 3D pick updates workspace selection on click
      selectedObjectId = "obj_wg_1";
    },
  });

  const stage1 = await host.handleCapturedSealPointerDown({
    clientX: 300,
    clientY: 200,
    sealModifier: "ctrl",
    inspectorDirtyDraftActions: [],
    target: { strategy: "scoped_testid", testid: "viewport-3d" },
    sealActionKindHint: "viewport3d_pick",
    viewportPick: {
      uv: [0.5, 0.5],
      camera_pose: { position: [0, -3, 1], target: [0, 0, 0], up: [0, 0, 1], zoom: 1 },
    },
  });

  assert.equal(stage1.seal_action.kind, "viewport3d_pick");
  if (stage1.seal_action.kind === "viewport3d_pick") {
    assert.deepEqual(stage1.seal_action.expected_selected_names, ["Waveguide"]);
  }

  // Validate against @testlab/contracts validateUiStagesManifest
  const validation = validateUiStagesManifest({
    scenario_id: "cr-pick-test",
    mode: "ui",
    ui_scope: "interface_only",
    ui_seed: host.getAutoSeed()!,
    ui_stages: [...host.getStages()],
  } as any);
  assert.equal(validation.ok, true, JSON.stringify(validation.errors));

  // Stray solver command during ignore_explore must also trip ModelDriftGuard
  await host.setBackgroundTracking("ignore_explore");
  host.recordObservedHttpActivity({
    method: "POST",
    url: "/v2/sessions/current/simulation/commands",
    status: 200,
    requestBody: { kind: "run" },
    responseBody: { accepted: true, command_id: "cmd_stray_1" },
  });
  assert.equal(host.hasUnresolvedExplorationDrift(), true);
});

test("injectedAgent swallows delayed physical pointerup/mouseup/click released AFTER passthrough trusted click finished (even if Ctrl was lifted early) and src/recorder has zero waitForTimeout", async () => {
  const env = createFakeDomEnvironment();
  const btn = env.makeEl("a", {
    attrs: { href: "https://example.com/delayed", "data-testid": "delayed-release-link" },
    textContent: "Open",
  });
  btn.parentElement = env.body;
  env.body.children.push(btn);

  let targetPointerUpCount = 0;
  let targetClickCount = 0;
  btn.addEventListener("pointerup", () => {
    targetPointerUpCount += 1;
  });
  btn.addEventListener("click", () => {
    targetClickCount += 1;
  });

  const script = buildInjectedRecorderAgentScript({
    sealModifier: "ctrl",
    backgroundTracking: "track",
  });
  new Function("window", "document", "globalThis", script)(
    env.fakeWindow,
    env.fakeDocument,
    env.fakeWindow,
  );

  // t=0ms: user presses physical Ctrl+pointerdown (finger still holding mouse button down!)
  env.dispatchEventOnElement(btn, "pointerdown", { ctrlKey: true });

  // t=15ms: SessionHost replays trusted click BEFORE user releases physical mouse button
  env.fakeWindow.__FMV_PASSTHROUGH_NEXT_TRUSTED_POINTER__ = true;
  env.dispatchEventOnElement(btn, "pointerdown", { ctrlKey: false });
  env.dispatchEventOnElement(btn, "pointerup", { ctrlKey: false });
  env.dispatchEventOnElement(btn, "click", { ctrlKey: false });
  assert.equal(targetPointerUpCount, 1);
  assert.equal(targetClickCount, 1);

  // t=90ms: user lifts Ctrl first, then releases physical mouse button (ctrlKey is now false!)
  const lateUp = env.dispatchEventOnElement(btn, "pointerup", { ctrlKey: false });
  const lateClick = env.dispatchEventOnElement(btn, "click", { ctrlKey: false });
  assert.equal(lateClick.defaultPrevented, true, "Late physical click must still be prevented");
  assert.equal(lateUp.defaultPrevented, true, "Late physical pointerup must still be prevented");
  assert.equal(targetClickCount, 1, "Target must not receive duplicate late physical click");
  assert.equal(
    env.emittedEvents.filter((e) => e.type === "background_setup_action").length,
    0,
    "Late physical release must not emit a spurious background click",
  );

  // Zero waitForTimeout anywhere in src/recorder/*.ts
  const thisDir = path.dirname(fileURLToPath(import.meta.url));
  const recorderSrcDir = path.resolve(thisDir, "../src/recorder");
  for (const name of readdirSync(recorderSrcDir)) {
    if (!name.endsWith(".ts")) continue;
    const src = readFileSync(path.join(recorderSrcDir, name), "utf8");
    assert.equal(
      src.includes("waitForTimeout"),
      false,
      `Forbidden waitForTimeout found in src/recorder/${name}`,
    );
  }
});

// ---------------------------------------------------------------------------
// 5. Fix Round 1 Regression Tests (Critical #1, Critical #2, Important #1..#4, Minor)
// ---------------------------------------------------------------------------

test("Fix Round 1 (Critical #1 & Important #1): omitted last_success with mesh.revision > 0 selects python_script seed, and revertSessionDriftToSnapshot updates baseline to post-restore monotonic scene_revision", async () => {
  let fmsExportAttempted = false;
  let liveSceneRevision = 3;

  const host = new FullmagRecorderSessionHost({
    apiClient: {
      getCurrentSession: async () => ({ session_id: "s_unmeshed", current: true }),
      // Real fullmag-api omits `last_success` (`#[serde(skip_serializing_if = "Option::is_none")]`)
      // while bumping `revision` on domain-changing scene/script edits:
      getLatestSuccessfulMeshBuild: async () => ({
        revision: 2,
        source_scene_revision: 2,
      }),
      getCurrentRun: async () => null,
      exportSessionFmsBase64: async () => {
        fmsExportAttempted = true;
        return "";
      },
      getModelScript: async () => "import fullmag as fm\nstudy = fm.study()\n",
      getModelScene: async () => ({ revision: liveSceneRevision, objects: [] }),
      getWorkspaceBundle: async () => ({}),
      stopActiveRunIfAny: async () => {},
      restorePairedSceneAndScript: async () => {
        // Real fullmag-api commits a NEW monotonic scene_revision (e.g. 5 > 3) on restore!
        liveSceneRevision = 5;
      },
    },
    armOneShotTrustedPointerPassthrough: async () => {},
    dispatchTrustedClick: async () => {},
  });

  await host.handleCapturedSealPointerDown({
    clientX: 100,
    clientY: 100,
    sealModifier: "ctrl",
    inspectorDirtyDraftActions: [],
    target: { strategy: "action_id", action_id: "view.fit" },
  });

  assert.equal(fmsExportAttempted, false, "Omitted last_success with revision=2 must NOT export .fms");
  assert.equal(host.getAutoSeed()?.kind, "python_script");

  // Important #1: revertSessionDriftToSnapshot while remaining in ignore_explore
  await host.setBackgroundTracking("ignore_explore"); // baseline = 3
  liveSceneRevision = 4;
  await host.notifyObservedSceneRevision(4);
  assert.equal(host.hasUnresolvedExplorationDrift(), true);

  await host.revertSessionDriftToSnapshot(); // restores on server -> monotonic revision becomes 5
  assert.equal(host.hasUnresolvedExplorationDrift(), false);

  // Subsequent WS / HTTP observation of the restored revision 5 MUST NOT re-trip drift!
  await host.notifyObservedSceneRevision(5);
  assert.equal(
    host.hasUnresolvedExplorationDrift(),
    false,
    "Post-restore monotonic scene_revision=5 must not re-trip UNRESOLVED_EXPLORATION_DRIFT",
  );

  // Genuine new mutation to revision 6 still trips drift
  liveSceneRevision = 6;
  await host.notifyObservedSceneRevision(6);
  assert.equal(host.hasUnresolvedExplorationDrift(), true);
});

test("Fix Round 1 (Critical #2): passthrough trusted click survives async macrotask gap between pointerdown and pointerup/click without swallowing replay or polluting Stage 2", async () => {
  const env = createFakeDomEnvironment();
  const triggerBtn = env.makeEl("button", {
    attrs: { "data-testid": "radix-select-trigger" },
    textContent: "Slice Axis",
  });
  triggerBtn.parentElement = env.body;
  env.body.children.push(triggerBtn);

  let targetPointerDowns = 0;
  let targetPointerUps = 0;
  let targetClicks = 0;
  triggerBtn.addEventListener("pointerdown", () => {
    targetPointerDowns += 1;
  });
  triggerBtn.addEventListener("pointerup", () => {
    targetPointerUps += 1;
  });
  triggerBtn.addEventListener("click", () => {
    targetClicks += 1;
  });

  const script = buildInjectedRecorderAgentScript({
    sealModifier: "ctrl",
    backgroundTracking: "track",
  });
  new Function("window", "document", "globalThis", script)(
    env.fakeWindow,
    env.fakeDocument,
    env.fakeWindow,
  );

  const host = new FullmagRecorderSessionHost({
    apiClient: {
      getCurrentSession: async () => ({ session_id: "s1", current: true }),
      getLatestSuccessfulMeshBuild: async () => null,
      getCurrentRun: async () => null,
      getModelScript: async () => "study = fm.study()\n",
      getWorkspaceBundle: async () => ({}),
    },
    armOneShotTrustedPointerPassthrough: async () => {
      env.fakeWindow.__FMV_PASSTHROUGH_NEXT_TRUSTED_POINTER__ = true;
    },
    dispatchTrustedClick: async (x, y) => {
      // Simulate real CDP mousePressed -> async IPC macrotask gap -> mouseReleased!
      env.dispatchEventOnElement(triggerBtn, "pointerdown", { clientX: x, clientY: y, ctrlKey: false });
      env.dispatchEventOnElement(triggerBtn, "mousedown", { clientX: x, clientY: y, ctrlKey: false });
      await new Promise<void>((r) => setTimeout(r, 15));
      env.dispatchEventOnElement(triggerBtn, "pointerup", { clientX: x, clientY: y, ctrlKey: false });
      env.dispatchEventOnElement(triggerBtn, "mouseup", { clientX: x, clientY: y, ctrlKey: false });
      env.dispatchEventOnElement(triggerBtn, "click", { clientX: x, clientY: y, ctrlKey: false });
    },
  });

  env.fakeWindow.__fmvRecorderEmit = (ev: RecorderWireEvent) => {
    env.emittedEvents.push(ev);
    if (ev.type !== "captured_seal_pointerdown") {
      void host.handleWireEvent(ev);
    }
  };

  // User presses physical Ctrl+pointerdown and holds finger down across the async CDP click
  env.dispatchEventOnElement(triggerBtn, "pointerdown", { clientX: 40, clientY: 20, ctrlKey: true });
  const sealEv = env.emittedEvents.find((e) => e.type === "captured_seal_pointerdown")!;
  await host.handleCapturedSealPointerDown(sealEv.payload);

  // Trusted click MUST have reached target completely across the 15ms macrotask delay
  assert.equal(targetPointerDowns, 1);
  assert.equal(targetPointerUps, 1);
  assert.equal(targetClicks, 1);
  assert.equal(host.getStages().length, 1);
  assert.equal(
    host.getPendingSetupActions().length,
    0,
    "Trusted replay click across macrotask tick must not record spurious Stage 2 setup_action",
  );

  // User finally releases physical mouse button
  const latePhysicalClick = env.dispatchEventOnElement(triggerBtn, "click", { ctrlKey: false });
  assert.equal(latePhysicalClick.defaultPrevented, true);
  assert.equal(targetClicks, 1);
});

test("Fix Round 1 (Important #2 & #3): stopActiveRunIfAny checks accepted_count, retries 409 preparation stop, and polls until run lock clears; attachPlaywrightTarget wires __fmvRecorderEmit per-Page WeakMap", async () => {
  // Part A: stopActiveRunIfAny polling + 409 preparation retry + accepted_count
  let phase: "accepted_prep" | "running" | "stopped" = "accepted_prep";
  let stopAttempts = 0;

  const srv = http.createServer(async (req, res) => {
    if (req.url === "/v2/sessions/current/status") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          session: { session_id: "s_lock", session_epoch: 1, request_scope_epoch: "local:1" },
        }),
      );
      return;
    }
    if (req.url === "/v2/sessions/current/simulation/runs/current") {
      if (phase === "accepted_prep") {
        res.writeHead(404).end();
      } else if (phase === "running") {
        res.writeHead(200, { "content-type": "application/json" });
        res.end(JSON.stringify({ run_id: "run_active", status: "running" }));
      } else {
        res.writeHead(200, { "content-type": "application/json" });
        res.end(JSON.stringify({ run_id: "run_active", status: "cancelled" }));
      }
      return;
    }
    if (req.url === "/v2/sessions/current/simulation/commands" && req.method === "GET") {
      res.writeHead(200, { "content-type": "application/json" });
      if (phase === "accepted_prep") {
        // Only accepted_count > 0 while compute prepares!
        res.end(JSON.stringify({ accepted_count: 1, running_count: 0, pending_count: 0 }));
      } else if (phase === "running") {
        res.end(JSON.stringify({ accepted_count: 0, running_count: 1, pending_count: 0 }));
      } else {
        res.end(JSON.stringify({ accepted_count: 0, running_count: 0, pending_count: 0 }));
      }
      return;
    }
    if (req.url === "/v2/sessions/current/simulation/commands" && req.method === "POST") {
      stopAttempts += 1;
      if (phase === "accepted_prep") {
        // Preparation is non-cancellable (409), then transitions to running on next poll
        phase = "running";
        res.writeHead(409, { "content-type": "application/json" });
        res.end(JSON.stringify({ code: "accepted_compute_preparation_not_cancellable" }));
        return;
      }
      // Second stop while running is accepted; lock clears on next poll
      setTimeout(() => {
        phase = "stopped";
      }, 15);
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ accepted: true, command_id: "cmd_stop_ok" }));
      return;
    }
    res.writeHead(404).end();
  });

  await new Promise<void>((r) => srv.listen(0, "127.0.0.1", r));
  const apiBaseUrl = `http://127.0.0.1:${(srv.address() as { port: number }).port}`;
  try {
    const client = createOpenApiV2RecorderClient({ apiBaseUrl, stopPollIntervalMs: 10 });
    await client.stopActiveRunIfAny!();
    assert.equal(phase, "stopped", "stopActiveRunIfAny must wait until active run/command lock clears");
    assert.equal(stopAttempts, 2, "Must retry stop once 409 preparation transitions to running");
  } finally {
    srv.close();
  }

  // Part B: attachPlaywrightTarget registers __fmvRecorderEmit once per Page, filters Mode A Frame, and supports re-attach
  let registeredBindings = 0;
  let boundCallback: ((source: { frame?: any }, ev: unknown) => void) | null = null;
  const targetFrame: any = {
    frameElement: async () => ({ boundingBox: async () => ({ x: 0, y: 0, width: 1440, height: 900 }) }),
    evaluate: async () => {},
  };
  const otherFrame: any = {
    frameElement: async () => ({ boundingBox: async () => ({ x: 0, y: 0, width: 320, height: 900 }) }),
    evaluate: async () => {},
  };
  const fakePage: any = {
    addInitScript: async () => {},
    exposeBinding: async (name: string, fn: (source: { frame?: any }, ev: unknown) => void) => {
      assert.equal(name, "__fmvRecorderEmit");
      registeredBindings += 1;
      if (registeredBindings > 1) {
        throw new Error("Function '__fmvRecorderEmit' has been already registered");
      }
      boundCallback = fn;
    },
    on: () => {},
    off: () => {},
  };

  const makeHost = () =>
    new FullmagRecorderSessionHost({
      apiClient: {
        getCurrentSession: async () => null,
        getWorkspaceBundle: async () => ({}),
      },
      armOneShotTrustedPointerPassthrough: async () => {},
      dispatchTrustedClick: async () => {},
    });

  const hostA = makeHost();
  const subA = await hostA.attachPlaywrightTarget(fakePage, targetFrame);
  assert.equal(registeredBindings, 1);
  assert.ok(boundCallback);

  // Event from unrelated frame in Mode A is ignored
  boundCallback!({ frame: otherFrame }, {
    type: "captured_seal_pointerdown",
    payload: {
      clientX: 10,
      clientY: 10,
      sealModifier: "ctrl",
      inspectorDirtyDraftActions: [],
      target: { strategy: "action_id", action_id: "ignored.frame" },
    },
  });
  await new Promise<void>((r) => setTimeout(r, 10));
  assert.equal(hostA.getStages().length, 0);

  // Event from targetFrame is routed to hostA
  boundCallback!({ frame: targetFrame }, {
    type: "captured_seal_pointerdown",
    payload: {
      clientX: 25,
      clientY: 25,
      sealModifier: "ctrl",
      inspectorDirtyDraftActions: [],
      target: { strategy: "action_id", action_id: "accepted.frame" },
    },
  });
  await new Promise<void>((r) => setTimeout(r, 10));
  assert.equal(hostA.getStages().length, 1);

  // Detach hostA and attach hostB on the same Page without duplicate exposeBinding throw
  subA.detach();
  const hostB = makeHost();
  const subB = await hostB.attachPlaywrightTarget(fakePage, targetFrame);
  assert.equal(registeredBindings, 1);
  boundCallback!({ frame: targetFrame }, {
    type: "captured_seal_pointerdown",
    payload: {
      clientX: 30,
      clientY: 30,
      sealModifier: "ctrl",
      inspectorDirtyDraftActions: [],
      target: { strategy: "action_id", action_id: "hostB.stage" },
    },
  });
  await new Promise<void>((r) => setTimeout(r, 10));
  assert.equal(hostA.getStages().length, 1, "Detached hostA must not receive new events");
  assert.equal(hostB.getStages().length, 1, "Re-attached hostB must receive events");
  subB.detach();
});

test("Fix Round 1 (Important #4 & Minor): extractAccessibleElementText walks mixed Text+Element childNodes (CommitBar Apply + unit labels) and scoped_testid disambiguates same-element data-slot", () => {
  const env = createFakeDomEnvironment();

  // Real CommitBar.tsx DOM: <button><svg aria-hidden="true"/>Apply<kbd class="fm-inspector__commit-kbd">Ctrl ↵</kbd></button>
  const realApplyBtn = env.makeEl("button", {
    className: "fm-inspector__commit-btn",
    childNodes: [
      env.makeEl("svg", { attrs: { "aria-hidden": "true" }, textContent: "check-icon" }),
      "Apply",
      env.makeEl("kbd", { className: "fm-inspector__commit-kbd", textContent: "Ctrl ↵" }),
    ],
  });

  // Mixed Text + <span> unit label: <label for="mixed-ms">Saturation magnetization Ms <span>(A/m)</span></label>
  const mixedLabel = env.makeEl("label", {
    attrs: { for: "mixed-ms" },
    childNodes: [
      "Saturation magnetization Ms ",
      env.makeEl("span", { textContent: "(A/m)" }),
    ],
  });
  const mixedInput = env.makeEl("input", {
    id: "mixed-ms",
    attrs: { inputmode: "decimal" },
    value: "800e3",
  });

  const inspector = env.makeEl("section", {
    id: "fm-inspector",
    className: "fm-inspector",
    children: [
      mixedLabel,
      mixedInput,
      env.makeEl("footer", {
        className: "fm-inspector__commit-bar",
        attrs: { "data-slot": "inspector-commit-bar", "data-mode": "staged", "data-tone": "draft" },
        children: [realApplyBtn],
      }),
    ],
  });

  // Minor: two buttons sharing data-testid="slot-btn", disambiguated by data-slot on the SAME element
  const sameElSlotPrimary = env.makeEl("button", {
    attrs: { "data-testid": "slot-btn", "data-slot": "primary-slot" },
    textContent: "Action A",
  });
  const sameElSlotSecondary = env.makeEl("button", {
    attrs: { "data-testid": "slot-btn", "data-slot": "secondary-slot" },
    textContent: "Action B",
  });

  // Duplicate pair sharing BOTH data-testid and data-slot on the same element (must NOT falsely pass via 0 <= 1!)
  const dupSlot1 = env.makeEl("button", {
    attrs: { "data-testid": "dup-slot-btn", "data-slot": "shared-slot" },
    textContent: "Unique Alpha",
  });
  const dupSlot2 = env.makeEl("button", {
    attrs: { "data-testid": "dup-slot-btn", "data-slot": "shared-slot" },
    textContent: "Unique Beta",
  });

  for (const el of [inspector, sameElSlotPrimary, sameElSlotSecondary, dupSlot1, dupSlot2]) {
    el.parentElement = env.body;
    env.body.children.push(el);
  }

  const script = buildInjectedRecorderAgentScript({
    sealModifier: "ctrl",
    backgroundTracking: "track",
  });
  new Function("window", "document", "globalThis", script)(
    env.fakeWindow,
    env.fakeDocument,
    env.fakeWindow,
  );

  // 1. Mixed label on input
  assert.deepEqual(env.fakeWindow.__FMV_RECORDER_AGENT__.synthesizeLocator(mixedInput), {
    strategy: "form_label",
    scope: "#fm-inspector",
    label: "Saturation magnetization Ms (A/m)",
  });

  // 2. Real CommitBar Apply button with direct Text node + <svg aria-hidden> + <kbd>Ctrl ↵</kbd>
  env.dispatchEventOnElement(realApplyBtn, "pointerdown", { ctrlKey: true });
  const applySeal = env.emittedEvents.find((e) => e.type === "captured_seal_pointerdown")!;
  assert.equal(applySeal.payload.sealActionKindHint, "inspector_apply");
  assert.deepEqual(applySeal.payload.target, {
    strategy: "aria_role",
    scope: "#fm-inspector",
    role: "button",
    name: "Apply",
  });

  // 3. Same-element data-testid + data-slot disambiguation
  assert.deepEqual(env.fakeWindow.__FMV_RECORDER_AGENT__.synthesizeLocator(sameElSlotPrimary), {
    strategy: "scoped_testid",
    testid: "slot-btn",
    slot: "primary-slot",
  });

  // 4. Duplicate data-testid + same data-slot must NOT match scoped_testid (falls through to unique aria_role)
  assert.deepEqual(env.fakeWindow.__FMV_RECORDER_AGENT__.synthesizeLocator(dupSlot1), {
    strategy: "aria_role",
    role: "button",
    name: "Unique Alpha",
  });
});

test("Final Fix Wave (Minor #4): stopActiveRunIfAny waits on 'preparing' and 'stopping' transitional solver states, and unresolvedExplorationDrift clears only AFTER driftBaselineSnapshot refresh", async () => {
  const seenStopCommands: unknown[] = [];
  let runStatusSeq = ["preparing", "stopping", "completed"];
  let runPolls = 0;

  const client = createOpenApiV2RecorderClient({
    apiBaseUrl: "http://127.0.0.1:8081",
    fetchImpl: (async (input: string | URL | Request, init?: RequestInit) => {
      const url = String(input);
      const method = init?.method ?? "GET";
      if (url.endsWith("/v2/sessions/current/status")) {
        return new Response(
          JSON.stringify({
            session: { session_id: "s1", session_epoch: "1", request_scope_epoch: "1" },
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }
      if (url.endsWith("/v2/sessions/current/simulation/runs/current")) {
        const status = runStatusSeq[Math.min(runPolls, runStatusSeq.length - 1)]!;
        runPolls += 1;
        return new Response(JSON.stringify({ status }), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      }
      if (url.endsWith("/v2/sessions/current/simulation/commands") && method === "GET") {
        return new Response(JSON.stringify({ pending_count: 0, commands: [] }), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      }
      if (url.endsWith("/v2/sessions/current/simulation/commands") && method === "POST") {
        seenStopCommands.push(JSON.parse(String(init?.body ?? "{}")));
        return new Response(JSON.stringify({ command_id: "cmd_stop_1" }), {
          status: 202,
          headers: { "content-type": "application/json" },
        });
      }
      return new Response("{}", { status: 200 });
    }) as typeof fetch,
  });

  await client.stopActiveRunIfAny!(5000);
  assert.equal(seenStopCommands.length, 1, "Must issue stop when run status is 'preparing'");
  assert.ok(runPolls >= 3, "Must wait until 'stopping' also settles to 'completed'");

  // Verify unresolvedExplorationDrift stays true while getModelScene() is awaiting during adopt/revert
  let currentRev = 1;
  let driftFlagDuringBaselineRefresh: boolean | null = null;
  let inspectFlagNow = false;
  let hostRef: FullmagRecorderSessionHost | null = null;

  const host = new FullmagRecorderSessionHost({
    apiClient: {
      getCurrentSession: async () => ({ session_id: "s1", current: true }),
      getModelScene: async () => {
        if (inspectFlagNow && hostRef) {
          driftFlagDuringBaselineRefresh = hostRef.getSnapshot().unresolvedExplorationDrift;
        }
        return { revision: currentRev };
      },
      getModelScript: async () => "import fullmag as fm\n",
      createDriftCheckpoint: async () => `cp_${currentRev}`,
      restorePairedSceneAndScript: async () => {
        currentRev += 1;
      },
      restoreDriftCheckpoint: async () => {},
      stopActiveRunIfAny: async () => {},
    },
    armOneShotTrustedPointerPassthrough: async () => {},
    dispatchTrustedClick: async () => {},
  });
  hostRef = host;

  await host.handleWireCommand({ type: "set_background_tracking", mode: "ignore_explore" });
  currentRev = 2;
  await host.notifyObservedSceneRevision(2);
  assert.equal(host.getSnapshot().unresolvedExplorationDrift, true);

  inspectFlagNow = true;
  await host.handleWireCommand({ type: "revert_exploration_drift" });
  assert.equal(
    driftFlagDuringBaselineRefresh,
    true,
    "unresolvedExplorationDrift must remain true until driftBaselineSnapshot is refreshed",
  );
  assert.equal(host.getSnapshot().unresolvedExplorationDrift, false);
});
